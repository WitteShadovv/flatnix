// SPDX-License-Identifier: GPL-3.0-or-later
//
// D-Bus wire limits (message framing, nesting depth, signature length),
// header fields, and a Connection against a fake bus on a socketpair:
// authentication, replies matched by serial, errors, unix fds.

use super::*;

/// A little-endian message of `msg_type` with header `fields` (code,
/// value) and `body`; the SIGNATURE field is added for a body.
fn message(msg_type: u8, serial: u32, fields: &[(u8, Value)], body: &[Value]) -> Vec<u8> {
    let mut bw = Writer { buf: Vec::new() };
    let mut sig = String::new();
    for v in body {
        sig.push_str(&v.signature());
        bw.value(v);
    }
    let mut f: Vec<Value> = fields
        .iter()
        .map(|(c, v)| Value::Struct(vec![Value::Byte(*c), Value::Variant(Box::new(v.clone()))]))
        .collect();
    if !sig.is_empty() {
        f.push(Value::Struct(vec![
            Value::Byte(8),
            Value::Variant(Box::new(Value::Sig(sig))),
        ]));
    }
    let mut hw = Writer {
        buf: vec![b'l', msg_type, 0, 1],
    };
    hw.buf.extend_from_slice(&(bw.buf.len() as u32).to_le_bytes());
    hw.buf.extend_from_slice(&serial.to_le_bytes());
    hw.value(&Value::Array("(yv)".into(), f));
    hw.pad(8);
    hw.buf.extend_from_slice(&bw.buf);
    hw.buf
}

fn reply_to(serial: u32, reply_serial: u32, body: &[Value]) -> Vec<u8> {
    message(METHOD_RETURN, serial, &[(5, Value::U32(reply_serial))], body)
}

/// `n` variants, one inside the other, around a byte.
fn nested_variants(n: usize) -> Value {
    let mut v = Value::Byte(7);
    for _ in 0..n {
        v = Value::Variant(Box::new(v));
    }
    v
}

fn read_value(buf: &[u8], sig: &str) -> Result<Value, String> {
    let mut r = Reader {
        buf,
        pos: 0,
        big: false,
        depth: 0,
    };
    r.value(sig)
}

fn write_value(v: &Value) -> Vec<u8> {
    let mut w = Writer { buf: Vec::new() };
    w.value(v);
    w.buf
}

#[test]
fn framing() {
    let m = marshal_call(
        3,
        Some("org.example.Dest"),
        "/org/example/Obj",
        Some("org.example.Iface"),
        "Member",
        &[Value::Str("x".into()), Value::U32(9)],
        2,
    )
    .unwrap();
    let total = m.len();
    for n in [0, 1, 15, 16, total - 1] {
        assert!(parse_message(&m[..n]).unwrap().is_none(), "{} of {}", n, total);
    }
    // the message and the start of the next one: only the message is taken
    let mut more = m.clone();
    more.extend_from_slice(&m[..20]);
    let (msg, used, nfds) = parse_message(&more).unwrap().unwrap();
    assert_eq!((used, nfds), (total, 2));
    assert_eq!(msg.msg_type, METHOD_CALL);
    assert_eq!(msg.serial, 3);
    assert_eq!(msg.path.as_deref(), Some("/org/example/Obj"));
    assert_eq!(msg.interface.as_deref(), Some("org.example.Iface"));
    assert_eq!(msg.member.as_deref(), Some("Member"));
    assert_eq!(msg.destination.as_deref(), Some("org.example.Dest"));
    assert_eq!(msg.signature, "su");
    assert_eq!(msg.body, [Value::Str("x".into()), Value::U32(9)]);
    assert_eq!((msg.sender, msg.error_name, msg.reply_serial), (None, None, None));
    // the other header fields
    let e = message(
        ERROR,
        4,
        &[
            (4, Value::Str("org.example.Error.X".into())),
            (5, Value::U32(3)),
            (7, Value::Str(":1.7".into())),
        ],
        &[Value::Str("why".into())],
    );
    let (msg, _, nfds) = parse_message(&e).unwrap().unwrap();
    assert_eq!(nfds, 0);
    assert_eq!(msg.error_name.as_deref(), Some("org.example.Error.X"));
    assert_eq!(msg.reply_serial, Some(3));
    assert_eq!(msg.sender.as_deref(), Some(":1.7"));
}

/// A header that announces more than 128 MiB is refused before anything is
/// buffered; exactly 128 MiB is only incomplete.
#[test]
fn message_size_limit() {
    let header = |body_len: u32| {
        let mut h = vec![b'l', METHOD_RETURN, 0, 1];
        h.extend_from_slice(&body_len.to_le_bytes());
        h.extend_from_slice(&1u32.to_le_bytes());
        h.extend_from_slice(&0u32.to_le_bytes());
        h
    };
    const MAX: u32 = 128 * 1024 * 1024;
    assert!(parse_message(&header(MAX - 16)).unwrap().is_none());
    assert_eq!(parse_message(&header(MAX - 15)).unwrap_err(), "message too large");
    assert_eq!(parse_message(&header(u32::MAX)).unwrap_err(), "message too large");
    let mut h = header(0);
    h[12..16].copy_from_slice(&MAX.to_le_bytes());
    assert_eq!(parse_message(&h).unwrap_err(), "message too large");
    let mut h = header(0);
    h[0] = b'x';
    assert_eq!(parse_message(&h).unwrap_err(), "bad endianness");
}

#[test]
fn nesting_limit() {
    let depth = MAX_DEPTH as usize;
    // marshalling
    assert_eq!(check_value(&nested_variants(depth), 0), Ok(()));
    assert_eq!(
        check_value(&nested_variants(depth + 1), 0),
        Err("value nested too deeply".to_string())
    );
    assert!(marshal_call(1, None, "/a", None, "m", &[nested_variants(depth)], 0).is_ok());
    assert_eq!(
        marshal_call(1, None, "/a", None, "m", &[nested_variants(depth + 1)], 0).unwrap_err(),
        "value nested too deeply"
    );
    // reading
    let ok = write_value(&nested_variants(depth));
    assert_eq!(read_value(&ok, "v").unwrap(), nested_variants(depth));
    let deep = write_value(&nested_variants(depth + 1));
    assert_eq!(read_value(&deep, "v").unwrap_err(), "message nested too deeply");
    // in a message body as well
    let m = reply_to(1, 1, &[nested_variants(depth)]);
    assert!(parse_message(&m).unwrap().is_some());
    let m = reply_to(1, 1, &[nested_variants(depth + 1)]);
    assert_eq!(parse_message(&m).unwrap_err(), "message nested too deeply");
    // signatures: MAX_DEPTH arrays around a byte, and one more
    let sig = format!("{}y", "a".repeat(depth));
    assert_eq!(split_signature(&sig), Ok(vec![sig.clone()]));
    assert_eq!(
        split_signature(&format!("a{}", sig)).unwrap_err(),
        "signature nested too deeply"
    );
    let sig = format!("{}y{}", "(".repeat(depth), ")".repeat(depth));
    assert_eq!(split_signature(&sig), Ok(vec![sig.clone()]));
    assert_eq!(
        split_signature(&format!("({})", sig)).unwrap_err(),
        "signature nested too deeply"
    );
}

/// Depth counts nesting, not containers read: many siblings are fine.
#[test]
fn siblings_do_not_add_up() {
    let arrays = Value::Array(
        "ay".into(),
        (0..100)
            .map(|i| Value::Array("y".into(), vec![Value::Byte(i)]))
            .collect(),
    );
    assert_eq!(read_value(&write_value(&arrays), "aay").unwrap(), arrays);
    let structs = Value::Array(
        "(yv)".into(),
        (0..100)
            .map(|i| Value::Struct(vec![Value::Byte(i), Value::Variant(Box::new(Value::U32(i as u32)))]))
            .collect(),
    );
    assert_eq!(read_value(&write_value(&structs), "a(yv)").unwrap(), structs);
    // and next to a value nested to the limit
    let m = reply_to(
        1,
        1,
        &[arrays.clone(), nested_variants(MAX_DEPTH as usize), arrays.clone()],
    );
    let (msg, _, _) = parse_message(&m).unwrap().unwrap();
    assert_eq!(msg.body.len(), 3);
}

#[test]
fn signature_length_limit() {
    let max = "y".repeat(MAX_SIGNATURE);
    assert_eq!(split_signature(&max).unwrap().len(), MAX_SIGNATURE);
    assert_eq!(split_signature(&format!("{}y", max)).unwrap_err(), "signature too long");
    assert_eq!(check_value(&Value::Sig(max.clone()), 0), Ok(()));
    assert_eq!(
        check_value(&Value::Sig(format!("{}y", max)), 0),
        Err("signature too long".to_string())
    );
    let body: Vec<Value> = (0..MAX_SIGNATURE).map(|_| Value::Byte(1)).collect();
    let m = marshal_call(1, None, "/a", None, "m", &body, 0).unwrap();
    assert_eq!(parse_message(&m).unwrap().unwrap().0.signature, max);
    let body: Vec<Value> = (0..=MAX_SIGNATURE).map(|_| Value::Byte(1)).collect();
    assert_eq!(
        marshal_call(1, None, "/a", None, "m", &body, 0).unwrap_err(),
        "body signature too long"
    );
    // an array's element signature leaves room for its `a`
    let e = format!("({})", "y".repeat(MAX_SIGNATURE - 3));
    assert_eq!(check_value(&Value::Array(e, vec![]), 0), Ok(()));
    let e = format!("({})", "y".repeat(MAX_SIGNATURE - 2));
    assert_eq!(
        check_value(&Value::Array(e.clone(), vec![]), 0),
        Err(format!("bad array element signature {:?}", e))
    );
}

fn socketpair() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    // SAFETY: fds has room for two descriptors.
    let r = unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        )
    };
    assert_eq!(r, 0);
    // SAFETY: fresh descriptors we own.
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

/// Everything readable on `fd` now.
fn drain(fd: &OwnedFd) -> Vec<u8> {
    let mut out = Vec::new();
    while poll_fd(fd.as_raw_fd(), libc::POLLIN, Some(Duration::ZERO)).unwrap() {
        let mut b = [0u8; 4096];
        // SAFETY: b is valid for its length.
        let n = unsafe { libc::read(fd.as_raw_fd(), b.as_mut_ptr() as *mut libc::c_void, b.len()) };
        if n <= 0 {
            break;
        }
        out.extend_from_slice(&b[..n as usize]);
    }
    out
}

/// The bus side: a Connection on the other end, used to write raw bytes
/// and fds.
fn bus_end(fd: OwnedFd) -> Connection {
    Connection {
        fd,
        serial: 0,
        inbuf: Vec::new(),
        infds: VecDeque::new(),
        unix_fd: true,
        pending: VecDeque::new(),
    }
}

/// A client connected to a fake bus that has already answered AUTH,
/// NEGOTIATE_UNIX_FD and Hello (serial 1).
fn connected() -> (Connection, Connection) {
    let (client, bus) = socketpair();
    let bus = bus_end(bus);
    let mut answers = b"OK 0123456789abcdef0123456789abcdef\r\nAGREE_UNIX_FD\r\n".to_vec();
    answers.extend(reply_to(1, 1, &[Value::Str(":1.5".into())]));
    bus.write_raw(&answers).unwrap();
    let c = Connection::handshake(client, true, true).unwrap();
    assert!(c.unix_fd);
    // what the client sent: AUTH EXTERNAL with its uid, then Hello
    let sent = drain(&bus.fd);
    // SAFETY: getuid has no preconditions.
    let uid: String = unsafe { libc::getuid() }
        .to_string()
        .bytes()
        .map(|b| format!("{:02x}", b))
        .collect();
    let head = format!("\0AUTH EXTERNAL {}\r\nNEGOTIATE_UNIX_FD\r\nBEGIN\r\n", uid);
    assert!(
        sent.starts_with(head.as_bytes()),
        "{:?}",
        String::from_utf8_lossy(&sent)
    );
    let (hello, used, _) = parse_message(&sent[head.len()..]).unwrap().unwrap();
    assert_eq!(used, sent.len() - head.len());
    assert_eq!(hello.member.as_deref(), Some("Hello"));
    assert_eq!(hello.destination.as_deref(), Some("org.freedesktop.DBus"));
    assert_eq!(hello.serial, 1);
    (c, bus)
}

#[test]
fn auth_rejected_and_hello_error() {
    let (client, bus) = socketpair();
    let bus = bus_end(bus);
    bus.write_raw(b"REJECTED EXTERNAL\r\n").unwrap();
    let e = Connection::handshake(client, true, false).err().unwrap();
    assert_eq!(e.name, "org.flatnix.Error.IO");
    assert_eq!(e.message, "authentication rejected: REJECTED EXTERNAL");
    // fd passing not agreed: the connection works without it
    let (client, bus) = socketpair();
    let bus = bus_end(bus);
    let mut answers = b"OK 1\r\nERROR\r\n".to_vec();
    answers.extend(reply_to(1, 1, &[]));
    bus.write_raw(&answers).unwrap();
    let mut c = Connection::handshake(client, true, true).unwrap();
    assert!(!c.unix_fd);
    let e = c.send_call(None, "/a", None, "m", vec![], vec![0]).unwrap_err();
    assert_eq!(e.message, "unix fd passing not negotiated");
}

/// wait_reply returns the reply to its serial; other messages (replies to
/// other serials, signals) are kept, in order, for read_message.
#[test]
fn replies_are_matched_by_serial() {
    let (mut c, bus) = connected();
    let s = c
        .send_call(Some("org.example.S"), "/o", Some("org.example.I"), "M", vec![], vec![])
        .unwrap();
    assert_eq!(s, 2);
    let mut answers = reply_to(10, 99, &[Value::Str("not yours".into())]);
    answers.extend(message(
        SIGNAL,
        11,
        &[
            (1, Value::Path("/o".into())),
            (2, Value::Str("org.example.I".into())),
            (3, Value::Str("Changed".into())),
        ],
        &[],
    ));
    // an error from someone else for our serial would be a METHOD_CALL: not a reply
    answers.extend(message(
        METHOD_CALL,
        12,
        &[(5, Value::U32(s)), (3, Value::Str("X".into()))],
        &[],
    ));
    answers.extend(message(
        ERROR,
        13,
        &[(4, Value::Str("org.example.Error.Nope".into())), (5, Value::U32(s))],
        &[Value::Str("no way".into()), Value::U32(1)],
    ));
    bus.write_raw(&answers).unwrap();
    let e = c.wait_reply(s, Duration::from_secs(5)).unwrap_err();
    assert_eq!(
        e,
        DbusError {
            name: "org.example.Error.Nope".into(),
            message: "no way".into()
        }
    );
    let m = c.read_message(Duration::from_secs(5)).unwrap();
    assert_eq!((m.msg_type, m.reply_serial, m.serial), (METHOD_RETURN, Some(99), 10));
    assert_eq!(m.body, [Value::Str("not yours".into())]);
    let m = c.read_message(Duration::from_secs(5)).unwrap();
    assert_eq!((m.msg_type, m.member.as_deref()), (SIGNAL, Some("Changed")));
    let m = c.read_message(Duration::from_secs(5)).unwrap();
    assert_eq!((m.msg_type, m.serial), (METHOD_CALL, 12));
    // a successful reply, and an error without a message
    let s = c.send_call(None, "/o", None, "M", vec![], vec![]).unwrap();
    let t = c.send_call(None, "/o", None, "M", vec![], vec![]).unwrap();
    let mut answers = message(
        ERROR,
        14,
        &[(4, Value::Str("org.example.E".into())), (5, Value::U32(t))],
        &[],
    );
    answers.extend(reply_to(15, s, &[Value::U32(5)]));
    bus.write_raw(&answers).unwrap();
    assert_eq!(c.wait_reply(s, Duration::from_secs(5)).unwrap().body, [Value::U32(5)]);
    let e = c.wait_reply(t, Duration::from_secs(5)).unwrap_err();
    assert_eq!((e.name.as_str(), e.message.as_str()), ("org.example.E", ""));
    // nothing more: a timeout, not a hang
    let e = c.wait_reply(t, Duration::from_millis(1)).unwrap_err();
    assert_eq!(e.name, "org.flatnix.Error.Timeout");
    // the bus goes away (with our calls unread: a reset, not an EOF)
    drop(bus);
    let e = c.read_message(Duration::from_secs(5)).unwrap_err();
    assert!(
        ["connection closed", "Connection reset by peer (os error 104)"].contains(&e.message.as_str()),
        "{:?}",
        e
    );
}

/// Fds sent with a message go to the message whose unix-fds field counts
/// them, not to one before it in the same read.
#[test]
fn fds_follow_their_message() {
    let (mut c, bus) = connected();
    let mut p = [0; 2];
    // SAFETY: p has room for two descriptors.
    assert_eq!(unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    // SAFETY: fresh descriptors we own.
    let (rd, wr) = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };
    let mut both = message(SIGNAL, 20, &[(3, Value::Str("A".into()))], &[]);
    both.extend(message(
        SIGNAL,
        21,
        &[(3, Value::Str("B".into())), (9, Value::U32(1))],
        &[Value::Fd(0)],
    ));
    bus.send_with_fds(&both, &[rd.as_raw_fd()]).unwrap();
    let a = c.read_message(Duration::from_secs(5)).unwrap();
    assert_eq!(a.member.as_deref(), Some("A"));
    assert!(a.fds.is_empty(), "{:?}", a.fds);
    let b = c.read_message(Duration::from_secs(5)).unwrap();
    assert_eq!(b.member.as_deref(), Some("B"));
    assert_eq!(b.fds.len(), 1);
    // it is the pipe that was sent
    crate::util::write_all(wr.as_raw_fd(), b"x").unwrap();
    let mut buf = [0u8; 1];
    // SAFETY: buf is valid for one byte.
    let n = unsafe { libc::read(b.fds[0].as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, 1) };
    assert_eq!((n, buf[0]), (1, b'x'));
}
