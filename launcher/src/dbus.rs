// SPDX-License-Identifier: GPL-3.0-or-later
//
//! A minimal, blocking D-Bus client: SASL EXTERNAL authentication, unix fd
//! passing, and the marshalling needed for the handful of method calls the
//! launcher makes (portal Documents, a11y bus address, Flatpak session
//! helper, systemd StartTransientUnit, property reads). No GLib, no async.

use std::collections::VecDeque;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    Double(f64),
    Str(String),
    Path(String),
    Sig(String),
    /// Index into the message's unix fd list.
    Fd(u32),
    /// Element signature + elements.
    Array(String, Vec<Value>),
    Struct(Vec<Value>),
    DictEntry(Box<Value>, Box<Value>),
    Variant(Box<Value>),
}

impl Value {
    pub fn signature(&self) -> String {
        match self {
            Value::Byte(_) => "y".into(),
            Value::Bool(_) => "b".into(),
            Value::I16(_) => "n".into(),
            Value::U16(_) => "q".into(),
            Value::I32(_) => "i".into(),
            Value::U32(_) => "u".into(),
            Value::I64(_) => "x".into(),
            Value::U64(_) => "t".into(),
            Value::Double(_) => "d".into(),
            Value::Str(_) => "s".into(),
            Value::Path(_) => "o".into(),
            Value::Sig(_) => "g".into(),
            Value::Fd(_) => "h".into(),
            Value::Array(e, _) => format!("a{}", e),
            Value::Struct(v) => format!("({})", v.iter().map(|x| x.signature()).collect::<String>()),
            Value::DictEntry(k, v) => format!("{{{}{}}}", k.signature(), v.signature()),
            Value::Variant(_) => "v".into(),
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Path(s) | Value::Sig(s) => Some(s),
            Value::Variant(v) => v.as_str(),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        match self {
            Value::U32(x) => Some(*x),
            Value::Variant(v) => v.as_u32(),
            _ => None,
        }
    }

    /// `ay` as bytes (trailing NUL stripped, like `^&ay`).
    pub fn as_bytestring(&self) -> Option<Vec<u8>> {
        match self {
            Value::Array(e, v) if e == "y" => {
                let mut out: Vec<u8> = v
                    .iter()
                    .filter_map(|b| if let Value::Byte(b) = b { Some(*b) } else { None })
                    .collect();
                if out.last() == Some(&0) {
                    out.pop();
                }
                Some(out)
            }
            _ => None,
        }
    }

    /// Look up a key in an `a{sv}` dictionary.
    pub fn dict_lookup(&self, key: &str) -> Option<&Value> {
        if let Value::Array(_, entries) = self {
            for e in entries {
                if let Value::DictEntry(k, v) = e {
                    if k.as_str() == Some(key) {
                        return Some(match &**v {
                            Value::Variant(inner) => inner,
                            other => other,
                        });
                    }
                }
            }
        }
        None
    }

    pub fn str_array(items: &[&str]) -> Value {
        Value::Array("s".into(), items.iter().map(|s| Value::Str(s.to_string())).collect())
    }
}

/// Deepest container nesting (arrays, structs, dict entries, variants)
/// read or written: the D-Bus specification's limit of 32 arrays plus 32
/// structs, applied to the total. Bounds the recursion of the marshalling
/// code.
pub const MAX_DEPTH: u32 = 64;

/// Longest signature (its length is one byte on the wire).
pub const MAX_SIGNATURE: usize = 255;

/// Split a signature into single complete types.
pub fn split_signature(sig: &str) -> Result<Vec<String>, String> {
    if sig.len() > MAX_SIGNATURE {
        return Err("signature too long".into());
    }
    let b = sig.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let end = complete_type_end(b, i, 0)?;
        out.push(sig[i..end].to_string());
        i = end;
    }
    Ok(out)
}

fn complete_type_end(b: &[u8], i: usize, depth: u32) -> Result<usize, String> {
    if i >= b.len() {
        return Err("truncated signature".into());
    }
    if depth > MAX_DEPTH {
        return Err("signature nested too deeply".into());
    }
    match b[i] {
        b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g' | b'h' | b'v' => Ok(i + 1),
        b'a' => complete_type_end(b, i + 1, depth + 1),
        b'(' => {
            let mut j = i + 1;
            if b.get(j) == Some(&b')') {
                return Err("empty struct".into());
            }
            while j < b.len() && b[j] != b')' {
                j = complete_type_end(b, j, depth + 1)?;
            }
            if j >= b.len() {
                return Err("unterminated struct".into());
            }
            Ok(j + 1)
        }
        b'{' => {
            let j = complete_type_end(b, i + 1, depth + 1)?;
            let j = complete_type_end(b, j, depth + 1)?;
            if j >= b.len() || b[j] != b'}' {
                return Err("bad dict entry".into());
            }
            Ok(j + 1)
        }
        c => Err(format!("unknown type code {:?}", c as char)),
    }
}

/// What `Writer::value` can put on the wire as the type it claims: every
/// signature (of a `g` value, a variant's content and an array's elements)
/// a single valid one within the limits, every element of the array's
/// type, a string's length a u32.
fn check_value(v: &Value, depth: u32) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err("value nested too deeply".into());
    }
    match v {
        Value::Str(s) | Value::Path(s) if u32::try_from(s.len()).is_err() => Err("string too long".into()),
        Value::Sig(s) => split_signature(s).map(|_| ()),
        Value::Array(e, items) => {
            if split_signature(e)?.len() != 1 || e.len() + 1 > MAX_SIGNATURE {
                return Err(format!("bad array element signature {:?}", e));
            }
            for it in items {
                if it.signature() != *e {
                    return Err(format!("array of {:?} holds a {:?}", e, it.signature()));
                }
                check_value(it, depth + 1)?;
            }
            Ok(())
        }
        Value::Struct(items) => {
            if items.is_empty() {
                return Err("empty struct".into());
            }
            items.iter().try_for_each(|it| check_value(it, depth + 1))
        }
        Value::DictEntry(k, v) => {
            check_value(k, depth + 1)?;
            check_value(v, depth + 1)
        }
        Value::Variant(inner) => {
            if split_signature(&inner.signature())?.len() != 1 {
                return Err("bad variant content".into());
            }
            check_value(inner, depth + 1)
        }
        _ => Ok(()),
    }
}

fn alignment(t: u8) -> usize {
    match t {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b's' | b'o' | b'a' | b'h' => 4,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => 1,
    }
}

struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn pad(&mut self, a: usize) {
        while self.buf.len() % a != 0 {
            self.buf.push(0);
        }
    }
    fn u32(&mut self, x: u32) {
        self.pad(4);
        self.buf.extend_from_slice(&x.to_le_bytes());
    }
    fn string(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }
    fn sig(&mut self, s: &str) {
        self.buf.push(s.len() as u8);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }
    fn value(&mut self, v: &Value) {
        match v {
            Value::Byte(x) => self.buf.push(*x),
            Value::Bool(x) => self.u32(*x as u32),
            Value::I16(x) => {
                self.pad(2);
                self.buf.extend_from_slice(&x.to_le_bytes())
            }
            Value::U16(x) => {
                self.pad(2);
                self.buf.extend_from_slice(&x.to_le_bytes())
            }
            Value::I32(x) => {
                self.pad(4);
                self.buf.extend_from_slice(&x.to_le_bytes())
            }
            Value::U32(x) | Value::Fd(x) => self.u32(*x),
            Value::I64(x) => {
                self.pad(8);
                self.buf.extend_from_slice(&x.to_le_bytes())
            }
            Value::U64(x) => {
                self.pad(8);
                self.buf.extend_from_slice(&x.to_le_bytes())
            }
            Value::Double(x) => {
                self.pad(8);
                self.buf.extend_from_slice(&x.to_le_bytes())
            }
            Value::Str(s) | Value::Path(s) => self.string(s),
            Value::Sig(s) => self.sig(s),
            Value::Array(esig, items) => {
                self.pad(4);
                let len_pos = self.buf.len();
                self.buf.extend_from_slice(&[0, 0, 0, 0]);
                self.pad(alignment(esig.as_bytes().first().copied().unwrap_or(b'y')));
                let start = self.buf.len();
                for it in items {
                    self.value(it);
                }
                let len = (self.buf.len() - start) as u32;
                self.buf[len_pos..len_pos + 4].copy_from_slice(&len.to_le_bytes());
            }
            Value::Struct(items) => {
                self.pad(8);
                for it in items {
                    self.value(it);
                }
            }
            Value::DictEntry(k, v) => {
                self.pad(8);
                self.value(k);
                self.value(v);
            }
            Value::Variant(inner) => {
                self.sig(&inner.signature());
                self.value(inner);
            }
        }
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    big: bool,
    /// Containers entered (MAX_DEPTH).
    depth: u32,
}

impl<'a> Reader<'a> {
    fn align(&mut self, a: usize) -> Result<(), String> {
        while self.pos % a != 0 {
            self.pos += 1;
        }
        if self.pos > self.buf.len() {
            return Err("truncated".into());
        }
        Ok(())
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.buf.len() {
            return Err("truncated message".into());
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u16(&mut self) -> Result<u16, String> {
        self.align(2)?;
        let b = self.take(2)?;
        let a = [b[0], b[1]];
        Ok(if self.big {
            u16::from_be_bytes(a)
        } else {
            u16::from_le_bytes(a)
        })
    }
    fn u32(&mut self) -> Result<u32, String> {
        self.align(4)?;
        let b = self.take(4)?;
        let a = [b[0], b[1], b[2], b[3]];
        Ok(if self.big {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        })
    }
    fn u64(&mut self) -> Result<u64, String> {
        self.align(8)?;
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(if self.big {
            u64::from_be_bytes(a)
        } else {
            u64::from_le_bytes(a)
        })
    }
    fn string(&mut self) -> Result<String, String> {
        let n = self.u32()? as usize;
        let b = self.take(n + 1)?;
        String::from_utf8(b[..n].to_vec()).map_err(|_| "invalid utf-8".to_string())
    }
    fn sig(&mut self) -> Result<String, String> {
        let n = self.take(1)?[0] as usize;
        let b = self.take(n + 1)?;
        String::from_utf8(b[..n].to_vec()).map_err(|_| "invalid signature".to_string())
    }
    fn value(&mut self, t: &str) -> Result<Value, String> {
        let b = t.as_bytes();
        let container = matches!(b[0], b'a' | b'(' | b'{' | b'v');
        if container {
            if self.depth >= MAX_DEPTH {
                return Err("message nested too deeply".into());
            }
            self.depth += 1;
        }
        let v = self.value_inner(t);
        if container {
            self.depth -= 1;
        }
        v
    }

    fn value_inner(&mut self, t: &str) -> Result<Value, String> {
        let b = t.as_bytes();
        Ok(match b[0] {
            b'y' => Value::Byte(self.take(1)?[0]),
            b'b' => Value::Bool(self.u32()? != 0),
            b'n' => Value::I16(self.u16()? as i16),
            b'q' => Value::U16(self.u16()?),
            b'i' => Value::I32(self.u32()? as i32),
            b'u' => Value::U32(self.u32()?),
            b'h' => Value::Fd(self.u32()?),
            b'x' => Value::I64(self.u64()? as i64),
            b't' => Value::U64(self.u64()?),
            b'd' => Value::Double(f64::from_bits(self.u64()?)),
            b's' => Value::Str(self.string()?),
            b'o' => Value::Path(self.string()?),
            b'g' => Value::Sig(self.sig()?),
            b'v' => {
                let s = self.sig()?;
                let parts = split_signature(&s)?;
                if parts.len() != 1 {
                    return Err("bad variant signature".into());
                }
                Value::Variant(Box::new(self.value(&parts[0])?))
            }
            b'a' => {
                let esig = &t[1..];
                let n = self.u32()? as usize;
                self.align(alignment(esig.as_bytes()[0]))?;
                let end = self.pos + n;
                if end > self.buf.len() {
                    return Err("array too long".into());
                }
                let mut items = Vec::new();
                while self.pos < end {
                    items.push(self.value(esig)?);
                }
                Value::Array(esig.to_string(), items)
            }
            b'(' => {
                self.align(8)?;
                let inner = &t[1..t.len() - 1];
                let mut items = Vec::new();
                for p in split_signature(inner)? {
                    items.push(self.value(&p)?);
                }
                Value::Struct(items)
            }
            b'{' => {
                self.align(8)?;
                let inner = &t[1..t.len() - 1];
                let parts = split_signature(inner)?;
                let k = self.value(&parts[0])?;
                let v = self.value(&parts[1])?;
                Value::DictEntry(Box::new(k), Box::new(v))
            }
            c => return Err(format!("unsupported type {:?}", c as char)),
        })
    }
}

pub const METHOD_CALL: u8 = 1;
pub const METHOD_RETURN: u8 = 2;
pub const ERROR: u8 = 3;
pub const SIGNAL: u8 = 4;

#[derive(Debug, Default)]
pub struct Message {
    pub msg_type: u8,
    pub flags: u8,
    pub serial: u32,
    pub reply_serial: Option<u32>,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub signature: String,
    pub body: Vec<Value>,
    pub fds: Vec<OwnedFd>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbusError {
    /// D-Bus error name, or `org.flatnix.Error.IO` / `...Timeout` for local errors.
    pub name: String,
    pub message: String,
}

impl std::fmt::Display for DbusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.name, self.message)
    }
}

impl DbusError {
    fn io(e: impl std::fmt::Display) -> Self {
        DbusError {
            name: "org.flatnix.Error.IO".into(),
            message: e.to_string(),
        }
    }
    pub fn is_service_unknown(&self) -> bool {
        self.name == "org.freedesktop.DBus.Error.ServiceUnknown"
            || self.name == "org.freedesktop.DBus.Error.NameHasNoOwner"
    }
}

pub type DResult<T> = std::result::Result<T, DbusError>;

/// [+] The error name of `Connection::open`/`session` when there is no bus
/// to connect to: no address, no socket at the address, or nothing
/// listening on it. Any other failure means a bus may be there.
pub const NO_BUS: &str = "org.flatnix.Error.NoBus";

fn no_bus(e: impl std::fmt::Display) -> DbusError {
    DbusError {
        name: NO_BUS.into(),
        message: e.to_string(),
    }
}

/// Marshal a little-endian method call (header and body) with serial
/// `serial`; `nfds` is the number of unix fds sent with it.
#[allow(clippy::too_many_arguments)]
pub fn marshal_call(
    serial: u32,
    dest: Option<&str>,
    path: &str,
    iface: Option<&str>,
    member: &str,
    body: &[Value],
    nfds: u32,
) -> Result<Vec<u8>, String> {
    let mut bw = Writer { buf: Vec::new() };
    let mut sig = String::new();
    for v in body {
        check_value(v, 0)?;
        sig.push_str(&v.signature());
        bw.value(v);
    }
    if sig.len() > MAX_SIGNATURE {
        return Err("body signature too long".into());
    }
    for s in [Some(path), iface, Some(member), dest].into_iter().flatten() {
        if u32::try_from(s.len()).is_err() {
            return Err("header string too long".into());
        }
    }
    let mut fields: Vec<Value> = Vec::new();
    let field = |code: u8, v: Value| Value::Struct(vec![Value::Byte(code), Value::Variant(Box::new(v))]);
    fields.push(field(1, Value::Path(path.to_string())));
    if let Some(i) = iface {
        fields.push(field(2, Value::Str(i.to_string())));
    }
    fields.push(field(3, Value::Str(member.to_string())));
    if let Some(d) = dest {
        fields.push(field(6, Value::Str(d.to_string())));
    }
    if !sig.is_empty() {
        fields.push(field(8, Value::Sig(sig)));
    }
    if nfds > 0 {
        fields.push(field(9, Value::U32(nfds)));
    }
    let mut hw = Writer {
        buf: vec![b'l', METHOD_CALL, 0, 1],
    };
    hw.buf.extend_from_slice(&(bw.buf.len() as u32).to_le_bytes());
    hw.buf.extend_from_slice(&serial.to_le_bytes());
    hw.value(&Value::Array("(yv)".into(), fields));
    hw.pad(8);
    hw.buf.extend_from_slice(&bw.buf);
    Ok(hw.buf)
}

/// Parse the message at the start of `buf`: `Ok(None)` while it is
/// incomplete, else the message (without its fds), the number of bytes it
/// takes and the number of unix fds it carries (header field 9).
pub fn parse_message(buf: &[u8]) -> Result<Option<(Message, usize, u32)>, String> {
    if buf.len() < 16 {
        return Ok(None);
    }
    let big = match buf[0] {
        b'l' => false,
        b'B' => true,
        _ => return Err("bad endianness".into()),
    };
    let rd32 = |b: &[u8]| {
        let a = [b[0], b[1], b[2], b[3]];
        if big {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        }
    };
    let body_len = rd32(&buf[4..8]) as usize;
    let fields_len = rd32(&buf[12..16]) as usize;
    let hdr_end = 16 + fields_len;
    let body_start = (hdr_end + 7) & !7;
    let total = body_start + body_len;
    if total > 128 * 1024 * 1024 {
        return Err("message too large".into());
    }
    if buf.len() < total {
        return Ok(None);
    }
    let data = &buf[..total];
    let mut m = Message {
        msg_type: data[1],
        flags: data[2],
        serial: rd32(&data[8..12]),
        ..Default::default()
    };
    let mut r = Reader {
        buf: &data[..hdr_end],
        pos: 12,
        big,
        depth: 0,
    };
    let fields = r.value("a(yv)")?;
    let mut nfds = 0u32;
    if let Value::Array(_, items) = fields {
        for it in items {
            if let Value::Struct(f) = it {
                if let (Some(Value::Byte(code)), Some(Value::Variant(v))) = (f.first(), f.get(1)) {
                    match code {
                        1 => m.path = v.as_str().map(|s| s.to_string()),
                        2 => m.interface = v.as_str().map(|s| s.to_string()),
                        3 => m.member = v.as_str().map(|s| s.to_string()),
                        4 => m.error_name = v.as_str().map(|s| s.to_string()),
                        5 => m.reply_serial = v.as_u32(),
                        6 => m.destination = v.as_str().map(|s| s.to_string()),
                        7 => m.sender = v.as_str().map(|s| s.to_string()),
                        8 => match &**v {
                            Value::Sig(sig) => m.signature = sig.clone(),
                            _ => return Err("SIGNATURE header field is not a signature".into()),
                        },
                        9 => nfds = v.as_u32().unwrap_or(0),
                        _ => {}
                    }
                }
            }
        }
    }
    let mut br = Reader {
        buf: &data[body_start..],
        pos: 0,
        big,
        depth: 0,
    };
    for p in split_signature(&m.signature)? {
        m.body.push(br.value(&p)?);
    }
    Ok(Some((m, total, nfds)))
}

pub struct Connection {
    fd: OwnedFd,
    serial: u32,
    inbuf: Vec<u8>,
    infds: VecDeque<OwnedFd>,
    pub unix_fd: bool,
    pending: VecDeque<Message>,
}

/// Parse the first usable `unix:path=` / `unix:abstract=` address.
pub fn parse_address(address: &str) -> Option<(bool, Vec<u8>)> {
    for a in address.split(';') {
        let Some(rest) = a.strip_prefix("unix:") else { continue };
        for kv in rest.split(',') {
            if let Some(p) = kv.strip_prefix("path=") {
                return Some((false, unescape_addr(p)));
            }
            if let Some(p) = kv.strip_prefix("abstract=") {
                return Some((true, unescape_addr(p)));
            }
        }
    }
    None
}

fn unescape_addr(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        // bytes, not &s[..]: a multibyte character after `%` is no hex
        // digit and must not be sliced through
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn poll_fd(fd: RawFd, events: i16, timeout: Option<Duration>) -> io::Result<bool> {
    let mut p = libc::pollfd { fd, events, revents: 0 };
    let ms = timeout
        .map(|d| d.as_millis().min(i32::MAX as u128) as i32)
        .unwrap_or(-1);
    loop {
        // SAFETY: one valid pollfd.
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        return Ok(r > 0);
    }
}

impl Connection {
    /// Connect and authenticate. `bus` sends Hello (false for peer-to-peer
    /// connections such as systemd's private socket).
    pub fn open(address: &str, bus: bool, negotiate_fds: bool) -> DResult<Connection> {
        let (abs, path) =
            parse_address(address).ok_or_else(|| DbusError::io(format!("unsupported D-Bus address {:?}", address)))?;
        // SAFETY: plain socket(2).
        let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        if raw < 0 {
            return Err(DbusError::io(io::Error::last_os_error()));
        }
        // SAFETY: fresh fd.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        // SAFETY: zeroed sockaddr_un is valid.
        let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let off = if abs { 1 } else { 0 };
        if path.len() + off >= sa.sun_path.len() {
            return Err(DbusError::io("socket path too long"));
        }
        for (i, c) in path.iter().enumerate() {
            sa.sun_path[i + off] = *c as libc::c_char;
        }
        let len = std::mem::size_of::<libc::sa_family_t>() + off + path.len() + if abs { 0 } else { 1 };
        // SAFETY: sa is a valid sockaddr_un and len is within it.
        let r = unsafe { libc::connect(raw, &sa as *const _ as *const libc::sockaddr, len as libc::socklen_t) };
        if r < 0 {
            let e = io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                Some(libc::ENOENT) | Some(libc::ECONNREFUSED) => no_bus(e),
                _ => DbusError::io(e),
            });
        }
        Connection::handshake(fd, bus, negotiate_fds)
    }

    /// Authenticate on the connected socket `fd`, and send Hello if `bus`.
    fn handshake(fd: OwnedFd, bus: bool, negotiate_fds: bool) -> DResult<Connection> {
        let mut c = Connection {
            fd,
            serial: 0,
            inbuf: Vec::new(),
            infds: VecDeque::new(),
            unix_fd: false,
            pending: VecDeque::new(),
        };
        c.auth(negotiate_fds)?;
        if bus {
            c.call(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "Hello",
                vec![],
                vec![],
                Duration::from_secs(5),
            )?;
        }
        Ok(c)
    }

    pub fn session(negotiate_fds: bool) -> DResult<Connection> {
        let addr = match std::env::var("DBUS_SESSION_BUS_ADDRESS") {
            Ok(a) if !a.is_empty() => a,
            _ => {
                let rt = std::env::var("XDG_RUNTIME_DIR").map_err(|_| no_bus("no session bus address"))?;
                format!("unix:path={}/bus", rt)
            }
        };
        Connection::open(&addr, true, negotiate_fds)
    }

    fn write_raw(&self, data: &[u8]) -> DResult<()> {
        crate::util::write_all(self.fd.as_raw_fd(), data).map_err(DbusError::io)
    }

    fn read_line(&mut self) -> DResult<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(i) = self.inbuf.windows(2).position(|w| w == b"\r\n") {
                let line: Vec<u8> = self.inbuf.drain(..i + 2).collect();
                return Ok(String::from_utf8_lossy(&line[..i]).into_owned());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !poll_fd(self.fd.as_raw_fd(), libc::POLLIN, Some(left)).map_err(DbusError::io)? {
                return Err(DbusError {
                    name: "org.flatnix.Error.Timeout".into(),
                    message: "auth timeout".into(),
                });
            }
            let mut buf = [0u8; 256];
            // SAFETY: buf valid.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n <= 0 {
                return Err(DbusError::io("connection closed during auth"));
            }
            self.inbuf.extend_from_slice(&buf[..n as usize]);
        }
    }

    fn auth(&mut self, negotiate_fds: bool) -> DResult<()> {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() }.to_string();
        let hex: String = uid.bytes().map(|b| format!("{:02x}", b)).collect();
        self.write_raw(format!("\0AUTH EXTERNAL {}\r\n", hex).as_bytes())?;
        let l = self.read_line()?;
        if !l.starts_with("OK ") {
            return Err(DbusError::io(format!("authentication rejected: {}", l)));
        }
        if negotiate_fds {
            self.write_raw(b"NEGOTIATE_UNIX_FD\r\n")?;
            let l = self.read_line()?;
            self.unix_fd = l.starts_with("AGREE_UNIX_FD");
        }
        self.write_raw(b"BEGIN\r\n")
    }

    fn next_serial(&mut self) -> u32 {
        self.serial += 1;
        self.serial
    }

    /// Send a method call; returns its serial.
    #[allow(clippy::too_many_arguments)]
    pub fn send_call(
        &mut self,
        dest: Option<&str>,
        path: &str,
        iface: Option<&str>,
        member: &str,
        body: Vec<Value>,
        fds: Vec<RawFd>,
    ) -> DResult<u32> {
        if !fds.is_empty() && !self.unix_fd {
            return Err(DbusError::io("unix fd passing not negotiated"));
        }
        let serial = self.next_serial();
        let data = marshal_call(serial, dest, path, iface, member, &body, fds.len() as u32).map_err(DbusError::io)?;
        self.send_with_fds(&data, &fds)?;
        Ok(serial)
    }

    fn send_with_fds(&self, data: &[u8], fds: &[RawFd]) -> DResult<()> {
        if fds.is_empty() {
            return self.write_raw(data);
        }
        let mut iov = libc::iovec {
            iov_base: data.as_ptr() as *mut libc::c_void,
            iov_len: data.len(),
        };
        let fdbytes = std::mem::size_of_val(fds);
        // SAFETY: CMSG_SPACE is a pure computation.
        let space = unsafe { libc::CMSG_SPACE(fdbytes as u32) } as usize;
        let mut cbuf = vec![0u8; space];
        // SAFETY: zeroed msghdr is valid; we fill the fields below.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = space as _;
        // SAFETY: msg has a control buffer of `space` bytes.
        unsafe {
            let cmsg = libc::CMSG_FIRSTHDR(&msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(fdbytes as u32) as _;
            std::ptr::copy_nonoverlapping(fds.as_ptr() as *const u8, libc::CMSG_DATA(cmsg), fdbytes);
        }
        // SAFETY: msg is fully initialized.
        let n = unsafe { libc::sendmsg(self.fd.as_raw_fd(), &msg, libc::MSG_NOSIGNAL) };
        if n < 0 {
            return Err(DbusError::io(io::Error::last_os_error()));
        }
        if (n as usize) < data.len() {
            self.write_raw(&data[n as usize..])?;
        }
        Ok(())
    }

    fn fill(&mut self, deadline: Instant) -> DResult<()> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || !poll_fd(self.fd.as_raw_fd(), libc::POLLIN, Some(left)).map_err(DbusError::io)? {
            return Err(DbusError {
                name: "org.flatnix.Error.Timeout".into(),
                message: "timed out waiting for reply".into(),
            });
        }
        let mut buf = vec![0u8; 65536];
        let mut iov = libc::iovec {
            iov_base: buf.as_mut_ptr() as *mut libc::c_void,
            iov_len: buf.len(),
        };
        let mut cbuf = vec![0u8; 1024];
        // SAFETY: zeroed msghdr is valid.
        let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        msg.msg_control = cbuf.as_mut_ptr() as *mut libc::c_void;
        msg.msg_controllen = cbuf.len() as _;
        // SAFETY: msg points at valid buffers.
        let n = unsafe { libc::recvmsg(self.fd.as_raw_fd(), &mut msg, libc::MSG_CMSG_CLOEXEC) };
        if n < 0 {
            return Err(DbusError::io(io::Error::last_os_error()));
        }
        if n == 0 {
            return Err(DbusError::io("connection closed"));
        }
        // SAFETY: iterate control messages written by the kernel.
        unsafe {
            let mut cmsg = libc::CMSG_FIRSTHDR(&msg);
            while !cmsg.is_null() {
                if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                    let data = libc::CMSG_DATA(cmsg);
                    let len = (*cmsg).cmsg_len as usize - libc::CMSG_LEN(0) as usize;
                    let count = len / std::mem::size_of::<RawFd>();
                    for i in 0..count {
                        let mut fd: RawFd = 0;
                        std::ptr::copy_nonoverlapping(
                            data.add(i * std::mem::size_of::<RawFd>()),
                            &mut fd as *mut RawFd as *mut u8,
                            std::mem::size_of::<RawFd>(),
                        );
                        self.infds.push_back(OwnedFd::from_raw_fd(fd));
                    }
                }
                cmsg = libc::CMSG_NXTHDR(&msg, cmsg);
            }
        }
        self.inbuf.extend_from_slice(&buf[..n as usize]);
        Ok(())
    }

    fn try_parse(&mut self) -> DResult<Option<Message>> {
        let Some((mut m, total, nfds)) = parse_message(&self.inbuf).map_err(DbusError::io)? else {
            return Ok(None);
        };
        self.inbuf.drain(..total);
        for _ in 0..nfds {
            if let Some(fd) = self.infds.pop_front() {
                m.fds.push(fd);
            }
        }
        Ok(Some(m))
    }

    /// Read the next message (any type) within `timeout`.
    pub fn read_message(&mut self, timeout: Duration) -> DResult<Message> {
        if let Some(m) = self.pending.pop_front() {
            return Ok(m);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(m) = self.try_parse()? {
                return Ok(m);
            }
            self.fill(deadline)?;
        }
    }

    /// Wait for the reply to `serial`; other messages are queued. A reply
    /// queued while waiting for another serial is taken from the queue.
    pub fn wait_reply(&mut self, serial: u32, timeout: Duration) -> DResult<Message> {
        let is_reply =
            |m: &Message| (m.msg_type == METHOD_RETURN || m.msg_type == ERROR) && m.reply_serial == Some(serial);
        if let Some(i) = self.pending.iter().position(is_reply) {
            return Self::reply_result(self.pending.remove(i).expect("index from position"));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let m = loop {
                if let Some(m) = self.try_parse()? {
                    break m;
                }
                self.fill(deadline)?;
            };
            if is_reply(&m) {
                return Self::reply_result(m);
            }
            self.pending.push_back(m);
        }
    }

    /// A METHOD_RETURN as is, an ERROR as its name and first string.
    fn reply_result(m: Message) -> DResult<Message> {
        if m.msg_type == ERROR {
            let msg = m.body.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
            return Err(DbusError {
                name: m.error_name.unwrap_or_default(),
                message: msg,
            });
        }
        Ok(m)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn call(
        &mut self,
        dest: Option<&str>,
        path: &str,
        iface: Option<&str>,
        member: &str,
        body: Vec<Value>,
        fds: Vec<RawFd>,
        timeout: Duration,
    ) -> DResult<Message> {
        let s = self.send_call(dest, path, iface, member, body, fds)?;
        self.wait_reply(s, timeout)
    }

    /// `org.freedesktop.DBus.Properties.Get`.
    pub fn get_property(&mut self, dest: &str, path: &str, iface: &str, prop: &str) -> DResult<Value> {
        let r = self.call(
            Some(dest),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            vec![Value::Str(iface.into()), Value::Str(prop.into())],
            vec![],
            Duration::from_secs(25),
        )?;
        match r.body.into_iter().next() {
            Some(Value::Variant(v)) => Ok(*v),
            Some(v) => Ok(v),
            None => Err(DbusError::io("empty property reply")),
        }
    }
}

#[cfg(test)]
#[path = "dbus_wire_tests.rs"]
mod wire_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures() {
        assert_eq!(
            split_signature("ssa(sv)a(sa(sv))").unwrap(),
            vec!["s", "s", "a(sv)", "a(sa(sv))"]
        );
        assert_eq!(split_signature("a{sv}u").unwrap(), vec!["a{sv}", "u"]);
        assert!(split_signature("a(").is_err());
    }

    #[test]
    fn marshal_roundtrip() {
        let v = Value::Struct(vec![
            Value::Str("PIDs".into()),
            Value::Variant(Box::new(Value::Array("u".into(), vec![Value::U32(42)]))),
        ]);
        let arr = Value::Array("(sv)".into(), vec![v.clone()]);
        let dict = Value::Array(
            "{sv}".into(),
            vec![Value::DictEntry(
                Box::new(Value::Str("path".into())),
                Box::new(Value::Variant(Box::new(Value::Str("/x".into())))),
            )],
        );
        let mut w = Writer { buf: Vec::new() };
        w.value(&Value::Byte(1));
        w.value(&arr);
        w.value(&dict);
        w.value(&Value::U64(7));
        let mut r = Reader {
            buf: &w.buf,
            pos: 0,
            big: false,
            depth: 0,
        };
        assert_eq!(r.value("y").unwrap(), Value::Byte(1));
        assert_eq!(r.value("a(sv)").unwrap(), arr);
        let d = r.value("a{sv}").unwrap();
        assert_eq!(d.dict_lookup("path").and_then(|v| v.as_str()), Some("/x"));
        assert_eq!(r.value("t").unwrap(), Value::U64(7));
        assert_eq!(arr.signature(), "a(sv)");
    }

    #[test]
    fn addresses() {
        assert_eq!(
            parse_address("unix:path=/run/user/1000/bus"),
            Some((false, b"/run/user/1000/bus".to_vec()))
        );
        assert_eq!(
            parse_address("tcp:host=x;unix:abstract=/tmp/dbus-%41"),
            Some((true, b"/tmp/dbus-A".to_vec()))
        );
        assert_eq!(parse_address("tcp:host=x"), None);
    }

    // Regression tests for the bugs found with launcher/fuzz (target in
    // brackets; README.md there).

    /// A method return whose SIGNATURE field is `sig` and body `body`.
    fn reply(sig: &str, body: &[u8]) -> Vec<u8> {
        let mut f = vec![8u8, 1, b'g', 0, sig.len() as u8];
        f.extend_from_slice(sig.as_bytes());
        f.push(0);
        let mut m = vec![b'l', METHOD_RETURN, 0, 1];
        m.extend_from_slice(&(body.len() as u32).to_le_bytes());
        m.extend_from_slice(&1u32.to_le_bytes());
        m.extend_from_slice(&(f.len() as u32).to_le_bytes());
        m.extend_from_slice(&f);
        while m.len() % 8 != 0 {
            m.push(0);
        }
        m.extend_from_slice(body);
        m
    }

    /// [dbus_address] A multibyte character after `%` panicked (a str
    /// slice through it).
    #[test]
    fn address_escape_next_to_multibyte() {
        assert_eq!(
            parse_address("unix:path=/tmp/%a\u{e9}"),
            Some((false, "/tmp/%a\u{e9}".as_bytes().to_vec()))
        );
        assert_eq!(parse_address("unix:path=%2f%2"), Some((false, b"/%2".to_vec())));
    }

    /// [dbus_message] Nested variants recursed without bound (a stack
    /// overflow); an array of empty structs never ended.
    #[test]
    fn hostile_messages_are_refused() {
        let mut body = Vec::new();
        for _ in 0..100_000 {
            body.extend_from_slice(&[1, b'v', 0]);
        }
        body.extend_from_slice(&[1, b'y', 0, 7]);
        assert!(parse_message(&reply("v", &body)).is_err());
        let mut body = 8u32.to_le_bytes().to_vec();
        body.extend_from_slice(&[0; 12]);
        assert!(parse_message(&reply("a()", &body)).is_err());
        assert!(split_signature(&format!("{}y", "a".repeat(100))).is_err());
        assert!(split_signature(&format!("{}y", "a".repeat(64))).is_ok());
        // nesting within the limit still parses
        let mut body = Vec::new();
        for _ in 0..(MAX_DEPTH - 1) {
            body.extend_from_slice(&[1, b'v', 0]);
        }
        body.extend_from_slice(&[1, b'y', 0, 7]);
        assert!(parse_message(&reply("v", &body)).unwrap().is_some());
    }

    /// [dbus_roundtrip] A body signature over 255 bytes was written with a
    /// truncated length byte; values that do not match their type are not
    /// marshalled either.
    #[test]
    fn marshal_refuses_what_it_cannot_write() {
        let body: Vec<Value> = (0..300).map(|_| Value::Byte(1)).collect();
        assert!(marshal_call(1, None, "/a", None, "m", &body, 0).is_err());
        let bad = Value::Array("s".into(), vec![Value::U32(1)]);
        assert!(marshal_call(1, None, "/a", None, "m", &[bad], 0).is_err());
        let ok = vec![Value::Variant(Box::new(Value::Struct(vec![Value::Str("x".into())])))];
        let d = marshal_call(7, Some("a.b"), "/a", Some("a.b"), "m", &ok, 0).unwrap();
        let (m, n, _) = parse_message(&d).unwrap().unwrap();
        assert_eq!((m.serial, n, m.body), (7, d.len(), ok));
    }
}
