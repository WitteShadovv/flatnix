// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] TCP X displays (docs/security-tradeoffs.md 2.2). Not in Flatpak.
//!
//! An X server that listens on TCP (Xorg or Xwayland `-listen tcp`, or sshd
//! X11 forwarding on 127.0.0.1:6010 and up) is reachable from every sandbox
//! that shares the host network, whatever the x11 policy: Landlock scopes
//! abstract sockets, not TCP, and nothing else in the sandbox can filter a
//! connect() by port. The build cannot see the host, so the launcher looks
//! once at start: it reads the host's TCP tables (/proc/net/tcp and tcp6, in
//! the host network namespace, before the sandbox exists) for a listener on
//! an X11 port, 6000 + n for display n (n = 0..63), and warns when the app
//! shares the network but is not granted X11. It never refuses: the listener
//! may be another user's forwarded session whose cookie the app cannot read.
//!
//! The port alone is weak evidence (TensorBoard listens on 6006, Go pprof
//! often on 6060), so a listener counts as an X server only when display n
//! also has a local socket `/tmp/.X11-unix/X<n>`, or $DISPLAY names display n
//! on this host over TCP (`ssh -X` sets localhost:10). Other listeners get a
//! softer "If it is an X server" warning. cli profiles warn once per login
//! session for the same listeners.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::ops::RangeInclusive;

/// Display n listens on 6000 + n. Only the IANA-registered X11 range is
/// scanned: sshd hands out displays up to 999 (ports up to 6999), but a
/// wider range would mostly catch other services.
pub const X11_TCP_PORTS: RangeInclusive<u16> = 6000..=6063;
/// `TCP_LISTEN` in the `st` column (include/net/tcp_states.h).
const TCP_LISTEN: &str = "0A";

/// The display number of an X11 TCP port.
pub fn display_of(port: u16) -> u16 {
    port - X11_TCP_PORTS.start()
}

/// `local_address` of a /proc/net/tcp{,6} row: the address as the kernel
/// stores it, printed as host-order 32-bit words (`%08X` per word), and
/// the port in network order.
fn parse_addr(s: &str) -> Option<SocketAddr> {
    let (ip, port) = s.split_once(':')?;
    if port.len() != 4 || !port.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let port = u16::from_str_radix(port, 16).ok()?;
    // hex digits only, before the words are sliced by byte offset
    if !ip.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let word = |w: &str| -> Option<[u8; 4]> {
        if !w.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        // the word was printed from a host-order u32 of network-order bytes
        Some(u32::from_str_radix(w, 16).ok()?.to_ne_bytes())
    };
    let ip = match ip.len() {
        8 => IpAddr::V4(Ipv4Addr::from(word(ip)?)),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                b[i * 4..i * 4 + 4].copy_from_slice(&word(&ip[i * 8..i * 8 + 8])?);
            }
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// Listening sockets on an X11 port in a /proc/net/tcp or tcp6 table.
/// The header line and malformed rows are skipped.
pub fn listeners(table: &str) -> Vec<SocketAddr> {
    table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.get(3) != Some(&TCP_LISTEN) {
                return None;
            }
            parse_addr(f.get(1)?).filter(|a| X11_TCP_PORTS.contains(&a.port()))
        })
        .collect()
}

/// The X11-port listeners of the current network namespace. An unreadable
/// table (a hardened /proc) is logged at debug level and yields nothing.
pub fn host_listeners() -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for p in ["/proc/net/tcp", "/proc/net/tcp6"] {
        match std::fs::read_to_string(p) {
            Ok(t) => {
                for a in listeners(&t) {
                    if !out.contains(&a) {
                        out.push(a);
                    }
                }
            }
            Err(e) => crate::debug(&format!("x11 tcp: cannot read {}: {}", p, e)),
        }
    }
    out
}

/// The display number of `$DISPLAY` when it names a TCP display on this
/// host (`localhost:10` from `ssh -X`, `127.0.0.1:0`, `<hostname>:0`).
pub fn local_tcp_display(display: Option<&str>, nodename: &str) -> Option<u16> {
    let pd = super::x11::parse_display(display?).ok()?;
    if pd.x11_socket.is_some() {
        return None;
    }
    let host = pd.remote_host?;
    let local = host == "localhost"
        || (!nodename.is_empty() && host == nodename)
        || host.parse::<IpAddr>().is_ok_and(|ip| match ip {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback()),
        });
    let nr: u16 = pd.display_nr.parse().ok()?;
    (local && nr <= display_of(*X11_TCP_PORTS.end())).then_some(nr)
}

/// TCP X11 listeners an app can reach, by strength of evidence.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Exposure {
    /// Display n has a local socket, or `$DISPLAY` is display n over TCP.
    pub strong: Vec<SocketAddr>,
    /// Only the port matches.
    pub weak: Vec<SocketAddr>,
}

/// Whether to warn: X11 not granted, the host network shared, and a
/// listener on an X11 port. `has_socket(n)`: `/tmp/.X11-unix/X<n>` exists;
/// `tcp_display`: [`local_tcp_display`].
pub fn assess(
    x11_allowed: bool,
    network: bool,
    listeners: &[SocketAddr],
    has_socket: impl Fn(u16) -> bool,
    tcp_display: Option<u16>,
) -> Option<Exposure> {
    if x11_allowed || !network || listeners.is_empty() {
        return None;
    }
    let mut e = Exposure::default();
    for a in listeners {
        let n = display_of(a.port());
        if has_socket(n) || tcp_display == Some(n) {
            e.strong.push(*a);
        } else {
            e.weak.push(*a);
        }
    }
    Some(e)
}

/// cli profiles run often (git, curl, ...), so they warn once per login
/// session for the same text: whether `msg` is new, recorded under `dir`
/// (`$XDG_RUNTIME_DIR/.flatnix/x11tcp`, cleared at logout). When nothing
/// can be recorded there, every launch warns.
pub fn first_in_session(dir: &str, msg: &str) -> bool {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    msg.hash(&mut h);
    if crate::util::mkdir_p(dir, 0o700).is_err() {
        return true;
    }
    let mark = format!("{}/{:016x}", dir, h.finish());
    !matches!(
        std::fs::OpenOptions::new().write(true).create_new(true).open(&mark),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists
    )
}

/// "A, B (display :6) and C (display :40)": addresses grouped by display.
fn list(addrs: &[SocketAddr]) -> String {
    let mut groups: Vec<(u16, Vec<String>)> = Vec::new();
    for a in addrs {
        let n = display_of(a.port());
        match groups.iter_mut().find(|(d, _)| *d == n) {
            Some((_, v)) => v.push(a.to_string()),
            None => groups.push((n, vec![a.to_string()])),
        }
    }
    groups
        .iter()
        .map(|(n, v)| format!("{} (display :{})", v.join(", "), n))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// The one-line warning.
pub fn message(policy: &str, e: &Exposure) -> String {
    const REACH: &str = "this app shares the host network and can reach it, and with home access \
                         it can read the X authority cookie (docs/security-tradeoffs.md 2.2)";
    let head = format!("X11 is not granted (x11 = {})", policy);
    if e.strong.is_empty() {
        format!(
            "{}, but a service listens on TCP {}, the port of an X display (for example ssh -X \
             forwarding). If it is an X server, {}",
            head,
            list(&e.weak),
            REACH
        )
    } else {
        let also = if e.weak.is_empty() {
            String::new()
        } else {
            format!(", and a service that may be one on TCP {}", list(&e.weak))
        };
        format!(
            "{}, but an X server listens on TCP {}{}, {}",
            head,
            list(&e.strong),
            also,
            REACH
        )
    }
}

/// The launcher's check, for an app that shares the host network and is
/// not granted X11: look at the host's listeners and warn under any
/// `policy`; cli profiles (`cli`) once per login session for the same
/// listeners, recorded under `real_rt`, except in a dry run.
pub fn warn_listeners(policy: &str, cli: bool, dry: bool, real_rt: &str) {
    let tcp = host_listeners();
    crate::debug(&format!("x11 tcp: listeners on X11 ports {:?}", tcp));
    let display = std::env::var("DISPLAY").ok();
    if let Some(e) = assess(
        false,
        true,
        &tcp,
        |n| crate::util::exists(&format!("/tmp/.X11-unix/X{}", n)),
        local_tcp_display(display.as_deref(), &super::x11::nodename()),
    ) {
        let m = message(policy, &e);
        if !cli || dry || first_in_session(&format!("{}/.flatnix/x11tcp", real_rt), &m) {
            crate::warn(&m);
        } else {
            crate::debug(&format!("already warned in this session: {}", m));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HDR: &str =
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    fn row(local: &str, st: &str) -> String {
        format!(
            "   0: {} 00000000:0000 {} 00000000:00000000 00:00000000 00000000  1000        0 1 1 0 100 0 0 10 0\n",
            local, st
        )
    }

    fn strs(v: &[SocketAddr]) -> Vec<String> {
        v.iter().map(|a| a.to_string()).collect()
    }

    /// A non-ASCII character in a 32-byte IPv6 address split by the word
    /// slicing panicked (found by fuzzing launcher/fuzz, target x11_tcp).
    #[test]
    fn non_ascii_address_is_skipped() {
        let t = [
            HDR.to_string(),
            row("000000000000000\u{4b9}FFF00000100007F:17AF", "0A"),
            row("0000000000000000FFFF00000100007F:17AF", "0A"),
        ]
        .concat();
        assert_eq!(strs(&listeners(&t)), ["[::ffff:127.0.0.1]:6063"]);
    }

    #[test]
    fn ipv4_rows() {
        let t = [
            HDR.to_string(),
            row("0100007F:1770", "0A"), // 127.0.0.1:6000, LISTEN
            row("00000000:17AF", "0A"), // 0.0.0.0:6063
            row("0100007F:17B0", "0A"), // 6064: not an X11 port
            row("0100007F:176F", "0A"), // 5999
            row("0100007F:177A", "01"), // 6010 ESTABLISHED
            row("0100007F:177B", "06"), // 6011 TIME_WAIT
            row("0101A8C0:1776", "0A"), // 192.168.1.1:6006
        ]
        .concat();
        assert_eq!(
            strs(&listeners(&t)),
            ["127.0.0.1:6000", "0.0.0.0:6063", "192.168.1.1:6006"]
        );
    }

    #[test]
    fn ipv6_rows() {
        let t = [
            HDR.to_string(),
            row("00000000000000000000000001000000:177A", "0A"), // [::1]:6010
            row("00000000000000000000000000000000:1776", "0A"), // [::]:6006
            row("0000000000000000FFFF00000100007F:1770", "0A"), // [::ffff:127.0.0.1]:6000
            row("00000000000000000000000001000000:17B0", "0A"), // [::1]:6064
            row("00000000000000000000000001000000:1770", "01"), // ESTABLISHED
        ]
        .concat();
        assert_eq!(
            strs(&listeners(&t)),
            ["[::1]:6010", "[::]:6006", "[::ffff:127.0.0.1]:6000"]
        );
    }

    #[test]
    fn malformed_tables() {
        assert!(listeners("").is_empty());
        assert!(listeners(HDR).is_empty());
        // a row without a header is the header
        assert!(listeners(&row("0100007F:1770", "0A")).is_empty());
        let junk = [
            HDR,
            "   0: zz:1770 x 0A\n",
            "   1: 0100007F\n",
            "   2: 0100007F:1770\n",
            "   3: 0100007F:17 00000000:0000 0A\n",
            "   4: 0100007F:+770 00000000:0000 0A\n",
            "   5: +100007F:1770 00000000:0000 0A\n",
            "   6: 00000000000000000000000001000000F:1770 00000000:0000 0A\n",
            "   7: 0100007F:1770:00 00000000:0000 0A\n",
            "\n",
        ]
        .concat();
        assert!(listeners(&junk).is_empty(), "{:?}", listeners(&junk));
    }

    /// The real tables of the test host parse without panicking.
    #[test]
    fn live_tables() {
        for a in host_listeners() {
            assert!(X11_TCP_PORTS.contains(&a.port()));
        }
    }

    #[test]
    fn tcp_display() {
        let f = |d: &str| local_tcp_display(Some(d), "myhost");
        assert_eq!(f("localhost:10.0"), Some(10));
        assert_eq!(f("127.0.0.1:6"), Some(6));
        assert_eq!(f("127.1.2.3:6"), Some(6));
        assert_eq!(f("[::1]:3"), Some(3));
        assert_eq!(f("[::ffff:127.0.0.1]:3"), Some(3));
        assert_eq!(f("myhost:0"), Some(0));
        // local sockets, remote hosts, out-of-range or no display
        assert_eq!(f(":0"), None);
        assert_eq!(f("unix:0"), None);
        assert_eq!(f("otherhost:10"), None);
        assert_eq!(f("192.168.1.2:0"), None);
        assert_eq!(f("localhost:64"), None);
        assert_eq!(f("localhost:99999"), None);
        assert_eq!(f("garbage"), None);
        assert_eq!(local_tcp_display(None, "myhost"), None);
        assert_eq!(local_tcp_display(Some(":0"), ""), None);
        // uname failed (empty nodename): an empty host ("[]:0") is not this host
        assert_eq!(local_tcp_display(Some("[]:0"), ""), None);
        assert_eq!(local_tcp_display(Some("[]:0"), "myhost"), None);
    }

    /// cli profiles: one warning per login session for the same listeners.
    #[test]
    fn once_per_session() {
        let d = std::env::temp_dir().join(format!("flatnix-x11tcp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let dir = d.join("sub").to_string_lossy().into_owned();
        assert!(first_in_session(&dir, "a"));
        assert!(!first_in_session(&dir, "a"));
        assert!(!first_in_session(&dir, "a"));
        // other listeners or another policy: a new warning
        assert!(first_in_session(&dir, "b"));
        assert!(!first_in_session(&dir, "b"));
        // nowhere to record it: warn every time
        let file = d.join("file").to_string_lossy().into_owned();
        std::fs::write(&file, "").unwrap();
        let below = format!("{}/x", file);
        assert!(first_in_session(&below, "a"));
        assert!(first_in_session(&below, "a"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn decision_table() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        let l6 = [a("0.0.0.0:6006"), a("[::]:6006")];
        let none = |_: u16| false;
        let x6 = |n: u16| n == 6;
        // X11 granted, no network, no listener: nothing to say
        assert_eq!(assess(true, true, &l6, x6, None), None);
        assert_eq!(assess(false, false, &l6, x6, None), None);
        assert_eq!(assess(false, true, &[], x6, Some(6)), None);
        // an X socket for the display: strong
        let e = assess(false, true, &l6, x6, None).unwrap();
        assert_eq!((e.strong.len(), e.weak.len()), (2, 0));
        // the port only: weak (TensorBoard on 6006, pprof on 6060)
        let e = assess(false, true, &l6, none, None).unwrap();
        assert_eq!((e.strong.len(), e.weak.len()), (0, 2));
        // DISPLAY=localhost:10 (ssh -X) names the listener on 6010
        let l10 = [a("127.0.0.1:6010"), a("127.0.0.1:6040")];
        let e = assess(false, true, &l10, none, Some(10)).unwrap();
        assert_eq!(e.strong, [a("127.0.0.1:6010")]);
        assert_eq!(e.weak, [a("127.0.0.1:6040")]);
        // another display over TCP does not vouch for 6006
        let e = assess(false, true, &l6, none, Some(10)).unwrap();
        assert!(e.strong.is_empty());
    }

    #[test]
    fn messages() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        let strong = Exposure {
            strong: vec![a("0.0.0.0:6006"), a("[::]:6006")],
            weak: vec![],
        };
        let m = message("deny", &strong);
        assert_eq!(
            m,
            "X11 is not granted (x11 = deny), but an X server listens on TCP 0.0.0.0:6006, [::]:6006 \
             (display :6), this app shares the host network and can reach it, and with home access it \
             can read the X authority cookie (docs/security-tradeoffs.md 2.2)"
        );
        let weak = Exposure {
            strong: vec![],
            weak: vec![a("127.0.0.1:6040")],
        };
        let m = message("wayland-preferred", &weak);
        assert!(m.starts_with("X11 is not granted (x11 = wayland-preferred), but a service listens on TCP 127.0.0.1:6040 (display :40)"), "{}", m);
        assert!(
            m.contains("If it is an X server, this app shares the host network"),
            "{}",
            m
        );
        let both = Exposure {
            strong: vec![a("127.0.0.1:6010")],
            weak: vec![a("127.0.0.1:6040"), a("127.0.0.1:6006")],
        };
        let m = message("deny", &both);
        assert!(m.contains("an X server listens on TCP 127.0.0.1:6010 (display :10), and a service that may be one on TCP 127.0.0.1:6040 (display :40) and 127.0.0.1:6006 (display :6), "), "{}", m);
        assert!(!m.contains("If it is an X server"), "{}", m);
    }
}
