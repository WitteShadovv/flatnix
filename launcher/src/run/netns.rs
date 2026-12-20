// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Per-app network control (`options.network`; docs/configuration.md,
//! "Network control"; docs/security-tradeoffs.md 6.5). Not in Flatpak.
//!
//! An app with the network shares the host's network namespace under
//! Flatpak: it reaches every service on the host's loopback, the LAN, and
//! every abstract Unix socket of the host. With `options.network` such an
//! app gets its own network namespace instead (`bwrap --unshare-net`), and
//! `pasta` (passt) connects it to the outside through ordinary sockets of
//! the host. The launcher always starts pasta so that:
//!
//! * the host's loopback is not mapped into the namespace
//!   (`--map-host-loopback none`; pasta maps the gateway address to it by
//!   default);
//! * no port is forwarded in either direction (`-t none -u none -T none
//!   -U none`; pasta forwards the ports bound in the namespace to the host,
//!   on all its addresses, and the host's loopback ports into the namespace
//!   by default);
//! * DNS sent to `DNS4` or `DNS6` (port 53 only) goes to the host's first
//!   resolver, which may listen on the host's loopback (systemd-resolved,
//!   a local dnsmasq). The sandbox's `/etc/resolv.conf` names those
//!   addresses.
//!
//! `pasta_args` builds that argv, and a test checks these arguments as an
//! invariant. `no-lan` adds policy-routing rules in the namespace that
//! refuse (EACCES) every private, link-local, shared-address and multicast
//! destination (`LAN4`, `LAN6`) before any route is looked up, except the
//! DNS addresses. The rules are written by a short-lived child of the
//! launcher that joins the namespace's owning user namespace (where it
//! holds every capability, as that namespace's creator); the app holds no
//! capability there, so it cannot remove them.
//!
//! Sequence (supervise.rs): bwrap gets `--block-fd` and `--json-status-fd`.
//! Once bwrap reports its child's pid, the launcher opens that process's
//! network namespace, finds the user namespace that owns it
//! (`NS_GET_USERNS`; with `--disable-userns` the sandbox runs in a nested
//! one by the time the app starts), runs pasta, which configures the
//! interface and stays in the background, adds the `no-lan` rules, and
//! only then lets bwrap go on to start the app. Any failure kills the
//! sandbox before the app has run: an app that was asked to be kept off the
//! LAN never starts with it. pasta exits by itself within about a second
//! of the sandbox's pid 1.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use crate::util;

/// The modes of `options.network` (profile::NETWORK_MODES).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Own namespace: the internet and the LAN, not the host's loopback
    /// nor its abstract sockets.
    NoLoopback,
    /// As `NoLoopback`, and no private, link-local or multicast
    /// destinations.
    NoLan,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "no-loopback" => Some(Mode::NoLoopback),
            "no-lan" => Some(Mode::NoLan),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::NoLoopback => "no-loopback",
            Mode::NoLan => "no-lan",
        }
    }
}

/// The resolver addresses of the sandbox's `/etc/resolv.conf`. pasta
/// forwards DNS (port 53) sent there to the host's first resolver. Inside
/// the link-local and unique-local ranges, so they never name a public
/// host; `no-lan` exempts them from its rules.
pub const DNS4: [u8; 4] = [169, 254, 0, 53];
pub const DNS6: [u8; 16] = [0xfd, 0, 0xf1, 0xa7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x53];

/// IPv4 destinations `no-lan` refuses: private (RFC 1918), shared address
/// space (RFC 6598; carrier-grade NAT and some mesh VPNs), link-local,
/// multicast and the limited broadcast.
pub const LAN4: &[([u8; 4], u8)] = &[
    ([10, 0, 0, 0], 8),
    ([100, 64, 0, 0], 10),
    ([169, 254, 0, 0], 16),
    ([172, 16, 0, 0], 12),
    ([192, 168, 0, 0], 16),
    ([224, 0, 0, 0], 4),
    ([255, 255, 255, 255], 32),
];

/// IPv6 destinations `no-lan` refuses: unique local, link-local, the
/// deprecated site-local and multicast.
pub const LAN6: &[([u8; 16], u8)] = &[
    ([0xfc, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 7),
    ([0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 10),
    ([0xfe, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 10),
    ([0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 8),
];

/// Priorities of the `no-lan` rules: below the `local` table's rule (0),
/// so the namespace's own addresses stay local, and above `main` (32766).
pub const RULE_PREF_DNS: u32 = 100;
pub const RULE_PREF_LAN: u32 = 101;

fn ip4(a: &[u8; 4]) -> String {
    std::net::Ipv4Addr::from(*a).to_string()
}

fn ip6(a: &[u8; 16]) -> String {
    std::net::Ipv6Addr::from(*a).to_string()
}

/// The sandbox's `/etc/resolv.conf`.
pub fn resolv_conf() -> String {
    format!(
        "# flatnix: private network namespace; pasta forwards these to the host's resolver\n\
         nameserver {}\nnameserver {}\n",
        ip4(&DNS4),
        ip6(&DNS6)
    )
}

/// pasta's argv (after the program). `userns` and `netns` are paths of the
/// namespaces to join.
pub fn pasta_args(userns: &str, netns: &str) -> Vec<String> {
    let mut v: Vec<String> = [
        "--quiet",
        "--config-net",
        "--userns",
        userns,
        "--netns",
        netns,
        // the host's loopback stays out of reach (pasta maps the gateway
        // address to it by default)
        "--map-host-loopback",
        "none",
        // no port forwarding in either direction (pasta's default `auto`
        // exposes the ports bound in the namespace on the host and the
        // host's loopback ports in the namespace)
        "--tcp-ports",
        "none",
        "--udp-ports",
        "none",
        "--tcp-ns",
        "none",
        "--udp-ns",
        "none",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for d in [ip4(&DNS4), ip6(&DNS6)] {
        v.push("--dns-forward".into());
        v.push(d);
    }
    v
}

/// What the launcher keeps for a launch with a private network namespace:
/// the write end of bwrap's `--block-fd` and the read end of its
/// `--json-status-fd`.
pub struct Pending {
    pub mode: Mode,
    pub pasta: String,
    pub block: OwnedFd,
    pub status: OwnedFd,
}

/// pasta's argv for a dry run (namespace paths as placeholders).
pub fn dry_argv(pasta: &str) -> Vec<String> {
    let mut v = vec![pasta.to_string()];
    v.extend(pasta_args("{userns-of-netns}", "/proc/{child-pid}/ns/net"));
    v
}

/// The `child-pid` of bwrap's first `--json-status-fd` line.
pub fn parse_child_pid(line: &[u8]) -> Option<libc::pid_t> {
    let v: serde_json::Value = serde_json::from_slice(line).ok()?;
    let p = v.get("child-pid")?.as_i64()?;
    (p > 1 && p <= libc::pid_t::MAX as i64).then_some(p as libc::pid_t)
}

/// Read bwrap's first status line (up to the newline).
fn read_status_line(fd: RawFd) -> Result<Vec<u8>, String> {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    loop {
        // SAFETY: one byte into a valid buffer.
        let n = unsafe { libc::read(fd, b.as_mut_ptr() as *mut libc::c_void, 1) };
        if n < 0 {
            if util::errno() == libc::EINTR {
                continue;
            }
            return Err(format!("reading bwrap's status: {}", std::io::Error::last_os_error()));
        }
        if n == 0 {
            return Err("bwrap exited before it reported the sandbox's pid".into());
        }
        if b[0] == b'\n' {
            return Ok(line);
        }
        line.push(b[0]);
        if line.len() > 4096 {
            return Err("bwrap's status line is too long".into());
        }
    }
}

fn open_ro(path: &str) -> Result<OwnedFd, String> {
    let c = std::ffi::CString::new(path).map_err(|_| format!("{}: NUL in path", path))?;
    // SAFETY: valid C string.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(format!("{}: {}", path, std::io::Error::last_os_error()));
    }
    // SAFETY: fresh fd.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// `NS_GET_USERNS` (linux/nsfs.h: _IO(0xb7, 0x1)).
const NS_GET_USERNS: libc::c_ulong = 0xb701;

fn owning_userns(netns: &OwnedFd) -> Result<OwnedFd, String> {
    // SAFETY: plain ioctl on our fd; returns a new O_CLOEXEC fd.
    let fd = unsafe { libc::ioctl(netns.as_raw_fd(), NS_GET_USERNS as _) };
    if fd < 0 {
        return Err(format!(
            "NS_GET_USERNS of the sandbox's network namespace: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: fresh fd.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn ns_ino(fd: RawFd) -> Option<u64> {
    // SAFETY: zeroed stat is valid; plain fstat.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    (unsafe { libc::fstat(fd, &mut st) } == 0).then_some(st.st_ino)
}

/// Connect the sandbox to the outside, then let bwrap start the app.
/// Called by the supervisor after it started bwrap; on an error the caller
/// kills the sandbox (the app has not run). Returns the status pipe, which
/// the caller keeps open while the sandbox runs: bwrap writes its exit
/// status there as well, and a closed pipe would kill it with SIGPIPE.
pub fn attach(p: Pending) -> Result<OwnedFd, String> {
    let line = read_status_line(p.status.as_raw_fd())?;
    let child = parse_child_pid(&line)
        .ok_or_else(|| format!("bwrap's status has no child pid: {}", String::from_utf8_lossy(&line)))?;
    let netns_path = format!("/proc/{}/ns/net", child);
    let netns = open_ro(&netns_path)?;
    // bwrap made a new one (--unshare-net); never configure our own
    let own = open_ro("/proc/self/ns/net")?;
    if ns_ino(netns.as_raw_fd()).is_none() || ns_ino(netns.as_raw_fd()) == ns_ino(own.as_raw_fd()) {
        return Err("the sandbox has no network namespace of its own".into());
    }
    drop(own);
    let userns = owning_userns(&netns)?;
    // ... owned by the sandbox's user namespace, not ours
    let own_user = open_ro("/proc/self/ns/user")?;
    if ns_ino(userns.as_raw_fd()) == ns_ino(own_user.as_raw_fd()) {
        return Err("the sandbox's network namespace belongs to the launcher's user namespace".into());
    }
    drop(own_user);
    // pasta closes inherited fds before it opens the paths, so the user
    // namespace is named through this process, which keeps the fd open
    // until pasta has finished its set-up and gone to the background
    // SAFETY: getpid has no preconditions.
    let userns_path = format!("/proc/{}/fd/{}", unsafe { libc::getpid() }, userns.as_raw_fd());
    let args = pasta_args(&userns_path, &netns_path);
    crate::debug(&format!(
        "network {}: {} {}",
        p.mode.name(),
        p.pasta,
        args.iter().map(|a| util::quote(a)).collect::<Vec<_>>().join(" ")
    ));
    let st = std::process::Command::new(&p.pasta)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("{}: {}", p.pasta, e))?;
    if !st.success() {
        return Err(format!(
            "pasta could not connect the sandbox's network namespace ({})",
            st
        ));
    }
    if p.mode == Mode::NoLan {
        add_lan_rules(&userns, &netns)?;
    }
    drop(userns);
    drop(netns);
    // SAFETY: one byte from a valid buffer to our pipe.
    let n = unsafe { libc::write(p.block.as_raw_fd(), b"n".as_ptr() as *const libc::c_void, 1) };
    if n != 1 {
        return Err(format!("releasing bwrap: {}", std::io::Error::last_os_error()));
    }
    Ok(p.status)
}

// ---- netlink: FIB rules (linux/fib_rules.h, linux/netlink.h) ----

const RTM_NEWRULE: u16 = 32;
const NLM_F_REQUEST: u16 = 0x1;
const NLM_F_ACK: u16 = 0x4;
const NLM_F_EXCL: u16 = 0x200;
const NLM_F_CREATE: u16 = 0x400;
const NLMSG_ERROR: u16 = 2;
const FRA_DST: u16 = 1;
const FRA_PRIORITY: u16 = 6;
const FRA_TABLE: u16 = 15;
const FR_ACT_TO_TBL: u8 = 1;
const FR_ACT_PROHIBIT: u8 = 8;
const RT_TABLE_MAIN: u8 = 254;

fn attr(out: &mut Vec<u8>, kind: u16, payload: &[u8]) {
    let len = 4 + payload.len();
    out.extend_from_slice(&(len as u16).to_ne_bytes());
    out.extend_from_slice(&kind.to_ne_bytes());
    out.extend_from_slice(payload);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

/// One RTM_NEWRULE request: `to <dst>/<len>` with `action` (lookup main or
/// prohibit) at priority `pref`.
pub fn rule_message(seq: u32, family: u8, dst: &[u8], dst_len: u8, action: u8, pref: u32) -> Vec<u8> {
    let mut m = vec![0u8; 16];
    // struct fib_rule_hdr
    let table = if action == FR_ACT_TO_TBL { RT_TABLE_MAIN } else { 0 };
    m.extend_from_slice(&[family, dst_len, 0, 0, table, 0, 0, action]);
    m.extend_from_slice(&0u32.to_ne_bytes());
    attr(&mut m, FRA_DST, dst);
    attr(&mut m, FRA_PRIORITY, &pref.to_ne_bytes());
    if action == FR_ACT_TO_TBL {
        attr(&mut m, FRA_TABLE, &(RT_TABLE_MAIN as u32).to_ne_bytes());
    }
    let len = m.len() as u32;
    m[0..4].copy_from_slice(&len.to_ne_bytes());
    m[4..6].copy_from_slice(&RTM_NEWRULE.to_ne_bytes());
    m[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_EXCL).to_ne_bytes());
    m[8..12].copy_from_slice(&seq.to_ne_bytes());
    m
}

/// The `no-lan` requests: the DNS exemptions, then one prohibit rule per
/// range. Each with its address family (IPv6 ones may fail with
/// EAFNOSUPPORT on a kernel without IPv6, which then needs no rule).
pub fn lan_rule_messages() -> Vec<(i32, Vec<u8>)> {
    let mut v = Vec::new();
    let mut seq = 1;
    let mut push = |fam: i32, dst: &[u8], len: u8, action: u8, pref: u32| {
        v.push((fam, rule_message(seq, fam as u8, dst, len, action, pref)));
        seq += 1;
    };
    push(libc::AF_INET, &DNS4, 32, FR_ACT_TO_TBL, RULE_PREF_DNS);
    push(libc::AF_INET6, &DNS6, 128, FR_ACT_TO_TBL, RULE_PREF_DNS);
    for (a, l) in LAN4 {
        push(libc::AF_INET, a, *l, FR_ACT_PROHIBIT, RULE_PREF_LAN);
    }
    for (a, l) in LAN6 {
        push(libc::AF_INET6, a, *l, FR_ACT_PROHIBIT, RULE_PREF_LAN);
    }
    v
}

/// Send the requests on a NETLINK_ROUTE socket of the current network
/// namespace and check each acknowledgement. Only syscalls on memory
/// prepared by the caller: safe in a child forked from a threaded process.
/// Returns 0 or the errno of the first failure.
fn send_rules(msgs: &[(i32, Vec<u8>)], buf: &mut [u8]) -> i32 {
    // SAFETY: plain syscalls on valid buffers.
    unsafe {
        let s = libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        );
        if s < 0 {
            return *libc::__errno_location();
        }
        for (fam, m) in msgs {
            if libc::send(s, m.as_ptr() as *const libc::c_void, m.len(), 0) != m.len() as isize {
                let e = *libc::__errno_location();
                libc::close(s);
                return e;
            }
            let n = libc::recv(s, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0);
            if n < 20 {
                libc::close(s);
                return libc::EPROTO;
            }
            let kind = u16::from_ne_bytes([buf[4], buf[5]]);
            if kind != NLMSG_ERROR {
                libc::close(s);
                return libc::EPROTO;
            }
            let err = -i32::from_ne_bytes([buf[16], buf[17], buf[18], buf[19]]);
            if err != 0 && !(err == libc::EAFNOSUPPORT && *fam == libc::AF_INET6) {
                libc::close(s);
                return err;
            }
        }
        libc::close(s);
    }
    0
}

/// Add the `no-lan` rules in the sandbox's namespace, from a child that
/// joins its owning user namespace and then the network namespace.
fn add_lan_rules(userns: &OwnedFd, netns: &OwnedFd) -> Result<(), String> {
    let msgs = lan_rule_messages();
    let mut buf = vec![0u8; 8192];
    let (u, n) = (userns.as_raw_fd(), netns.as_raw_fd());
    // SAFETY: the child only makes syscalls on memory prepared above, then
    // _exits.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!("fork: {}", std::io::Error::last_os_error()));
    }
    if pid == 0 {
        // SAFETY: see above.
        unsafe {
            if libc::setns(u, libc::CLONE_NEWUSER) != 0 {
                libc::_exit(100);
            }
            if libc::setns(n, libc::CLONE_NEWNET) != 0 {
                libc::_exit(101);
            }
            let e = send_rules(&msgs, &mut buf);
            libc::_exit(if e == 0 { 0 } else { e.clamp(1, 99) });
        }
    }
    let mut st = 0;
    loop {
        // SAFETY: plain syscall on our child.
        let r = unsafe { libc::waitpid(pid, &mut st, 0) };
        if r < 0 && util::errno() == libc::EINTR {
            continue;
        }
        break;
    }
    if libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0 {
        return Ok(());
    }
    let why = match (libc::WIFEXITED(st), libc::WEXITSTATUS(st)) {
        (true, 100) => "joining the sandbox's user namespace failed".to_string(),
        (true, 101) => "joining the sandbox's network namespace failed".to_string(),
        (true, e) => std::io::Error::from_raw_os_error(e).to_string(),
        _ => format!("status {:#x}", st),
    };
    Err(format!("no-lan: adding the routing rules failed: {}", why))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(args: &[String], k: &str) -> Vec<String> {
        args.windows(2).filter(|w| w[0] == k).map(|w| w[1].clone()).collect()
    }

    /// The invariant of every private namespace: the host's loopback is not
    /// mapped, no port is forwarded either way, and DNS goes only to the
    /// two resolver addresses.
    #[test]
    fn pasta_never_maps_the_host_loopback_nor_forwards_ports() {
        let a = pasta_args("/proc/1/fd/3", "/proc/2/ns/net");
        assert_eq!(pair(&a, "--map-host-loopback"), ["none"]);
        for k in ["--tcp-ports", "--udp-ports", "--tcp-ns", "--udp-ns"] {
            assert_eq!(pair(&a, k), ["none"], "{}", k);
        }
        assert_eq!(pair(&a, "--dns-forward"), ["169.254.0.53", "fd00:f1a7::53"]);
        assert_eq!(pair(&a, "--userns"), ["/proc/1/fd/3"]);
        assert_eq!(pair(&a, "--netns"), ["/proc/2/ns/net"]);
        assert!(a.contains(&"--config-net".to_string()));
        // nothing that would undo the above
        for bad in [
            "-t",
            "-u",
            "-T",
            "-U",
            "--host-lo-to-ns-lo",
            "--map-guest-addr",
            "--no-netns-quit",
            "auto",
            "all",
        ] {
            assert!(!a.iter().any(|x| x == bad), "{}", bad);
        }
        let d = dry_argv("/nix/store/x-passt/bin/pasta");
        assert_eq!(d[0], "/nix/store/x-passt/bin/pasta");
        assert_eq!(pair(&d, "--map-host-loopback"), ["none"]);
    }

    #[test]
    fn resolv_conf_names_the_forwarded_addresses() {
        let r = resolv_conf();
        let ns: Vec<&str> = r.lines().filter_map(|l| l.strip_prefix("nameserver ")).collect();
        assert_eq!(ns, ["169.254.0.53", "fd00:f1a7::53"]);
    }

    #[test]
    fn modes() {
        for m in crate::profile::NETWORK_MODES {
            assert_eq!(Mode::parse(m).map(Mode::name), Some(m));
        }
        assert_eq!(Mode::parse("host"), None);
        assert_eq!(Mode::parse(""), None);
    }

    #[test]
    fn child_pid_from_bwrap_status() {
        assert_eq!(
            parse_child_pid(br#"{ "child-pid": 4242, "cgroup-namespace": 1 }"#),
            Some(4242)
        );
        assert_eq!(parse_child_pid(br#"{ "child-pid": 1 }"#), None);
        assert_eq!(parse_child_pid(br#"{ "exit-code": 0 }"#), None);
        assert_eq!(parse_child_pid(b"garbage"), None);
    }

    fn in4(a: [u8; 4]) -> bool {
        LAN4.iter().any(|(p, l)| {
            let m = if *l == 0 { 0 } else { u32::MAX << (32 - *l as u32) };
            u32::from_be_bytes(*p) & m == u32::from_be_bytes(a) & m
        })
    }

    fn in6(a: [u8; 16]) -> bool {
        LAN6.iter().any(|(p, l)| {
            let m = if *l == 0 { 0 } else { u128::MAX << (128 - *l as u32) };
            u128::from_be_bytes(*p) & m == u128::from_be_bytes(a) & m
        })
    }

    #[test]
    fn lan_ranges() {
        // prefixes are canonical (no host bits)
        for (p, l) in LAN4 {
            let m = if *l == 0 { 0 } else { u32::MAX << (32 - *l as u32) };
            assert_eq!(u32::from_be_bytes(*p) & !m, 0, "{:?}/{}", p, l);
        }
        for (p, l) in LAN6 {
            let m = u128::MAX << (128 - *l as u32);
            assert_eq!(u128::from_be_bytes(*p) & !m, 0, "{:?}/{}", p, l);
        }
        for a in [
            [10, 1, 2, 3],
            [172, 31, 255, 1],
            [192, 168, 1, 1],
            [169, 254, 1, 1],
            [100, 100, 0, 1],
            [224, 0, 0, 251],
            [239, 255, 255, 250],
            [255, 255, 255, 255],
        ] {
            assert!(in4(a), "{:?}", a);
        }
        for a in [
            [1, 1, 1, 1],
            [8, 8, 8, 8],
            [172, 32, 0, 1],
            [192, 169, 0, 1],
            [127, 0, 0, 1],
            [203, 0, 113, 2],
        ] {
            assert!(!in4(a), "{:?}", a);
        }
        let v6 = |s: &str| s.parse::<std::net::Ipv6Addr>().unwrap().octets();
        for a in ["fd12::1", "fc00::1", "fe80::1", "fec0::1", "ff02::fb"] {
            assert!(in6(v6(a)), "{}", a);
        }
        for a in ["2001:db8::1", "2a00::1", "::1"] {
            assert!(!in6(v6(a)), "{}", a);
        }
        // the DNS addresses are in the ranges, hence their exemption
        assert!(in4(DNS4) && in6(DNS6));
    }

    #[test]
    fn rule_message_layout() {
        let m = rule_message(
            7,
            libc::AF_INET as u8,
            &[10, 0, 0, 0],
            8,
            FR_ACT_PROHIBIT,
            RULE_PREF_LAN,
        );
        assert_eq!(u32::from_ne_bytes(m[0..4].try_into().unwrap()) as usize, m.len());
        assert_eq!(u16::from_ne_bytes([m[4], m[5]]), RTM_NEWRULE);
        assert_eq!(u32::from_ne_bytes(m[8..12].try_into().unwrap()), 7);
        // fib_rule_hdr: family, dst_len, src_len, tos, table, res1, res2, action
        assert_eq!(&m[16..24], &[libc::AF_INET as u8, 8, 0, 0, 0, 0, 0, FR_ACT_PROHIBIT]);
        // FRA_DST 10.0.0.0, then FRA_PRIORITY
        assert_eq!(u16::from_ne_bytes([m[28], m[29]]), 8);
        assert_eq!(u16::from_ne_bytes([m[30], m[31]]), FRA_DST);
        assert_eq!(&m[32..36], &[10, 0, 0, 0]);
        assert_eq!(u16::from_ne_bytes([m[38], m[39]]), FRA_PRIORITY);
        assert_eq!(u32::from_ne_bytes(m[40..44].try_into().unwrap()), RULE_PREF_LAN);
        assert_eq!(m.len(), 44);
        let t = rule_message(1, libc::AF_INET6 as u8, &DNS6, 128, FR_ACT_TO_TBL, RULE_PREF_DNS);
        assert_eq!(
            &t[16..24],
            &[libc::AF_INET6 as u8, 128, 0, 0, RT_TABLE_MAIN, 0, 0, FR_ACT_TO_TBL]
        );
        assert_eq!(t.len() % 4, 0);
        // every range and both exemptions, exemptions first
        let all = lan_rule_messages();
        assert_eq!(all.len(), 2 + LAN4.len() + LAN6.len());
        assert!(all[..2].iter().all(|(_, m)| m[23] == FR_ACT_TO_TBL));
        assert!(all[2..].iter().all(|(_, m)| m[23] == FR_ACT_PROHIBIT));
    }

    /// The rules in a real network namespace: a private destination is
    /// refused (EACCES) before any route is looked up, the DNS address and a
    /// public one are not. Needs unprivileged user namespaces; skipped
    /// where they are not available (some CI runners).
    #[test]
    fn lan_rules_refuse_private_destinations_in_a_namespace() {
        // prepared before the fork: the test harness is threaded. First an
        // `unreachable default` route in main (RTM_NEWROUTE, struct rtmsg),
        // standing in for pasta's default route: a destination that main
        // resolves gets EHOSTUNREACH from it, one the rules refuse EACCES.
        let mut route = vec![0u8; 16];
        route.extend_from_slice(&[libc::AF_INET as u8, 0, 0, 0, RT_TABLE_MAIN, 3, 0, 7]);
        route.extend_from_slice(&0u32.to_ne_bytes());
        let len = route.len() as u32;
        route[0..4].copy_from_slice(&len.to_ne_bytes());
        route[4..6].copy_from_slice(&24u16.to_ne_bytes());
        route[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_EXCL).to_ne_bytes());
        let mut msgs = vec![(libc::AF_INET, route)];
        msgs.extend(lan_rule_messages());
        let mut buf = vec![0u8; 8192];
        // SAFETY: the child only makes syscalls and _exits.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
                    libc::_exit(77);
                }
                if send_rules(&msgs, &mut buf) != 0 {
                    libc::_exit(2);
                }
                // connect() on a UDP socket only does the route lookup
                let probe = |a: [u8; 4]| -> i32 {
                    let s = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
                    let sa = libc::sockaddr_in {
                        sin_family: libc::AF_INET as u16,
                        sin_port: 53u16.to_be(),
                        sin_addr: libc::in_addr {
                            s_addr: u32::from_ne_bytes(a),
                        },
                        sin_zero: [0; 8],
                    };
                    let r = libc::connect(
                        s,
                        &sa as *const _ as *const libc::sockaddr,
                        std::mem::size_of::<libc::sockaddr_in>() as u32,
                    );
                    let e = if r == 0 { 0 } else { *libc::__errno_location() };
                    libc::close(s);
                    e
                };
                // private ranges are refused by a rule before main is
                // looked up; public and the DNS address reach main's route
                if probe([192, 168, 1, 1]) != libc::EACCES || probe([10, 0, 0, 1]) != libc::EACCES {
                    libc::_exit(3);
                }
                if probe([1, 1, 1, 1]) != libc::EHOSTUNREACH || probe(DNS4) != libc::EHOSTUNREACH {
                    libc::_exit(4);
                }
                libc::_exit(0);
            }
        }
        let mut st = 0;
        unsafe { libc::waitpid(pid, &mut st, 0) };
        assert!(libc::WIFEXITED(st), "{:#x}", st);
        match libc::WEXITSTATUS(st) {
            0 => {}
            77 => eprintln!("skipped: no unprivileged user namespaces"),
            c => panic!("child failed at step {}", c),
        }
    }

    /// End to end with a real bwrap and pasta, as the supervisor does it
    /// (no app, no display: a shell that prints the namespace's interfaces
    /// and rules). Runs only when FLATNIX_TEST_BWRAP and FLATNIX_TEST_PASTA
    /// name the programs, e.g.
    /// `FLATNIX_TEST_BWRAP=$(command -v bwrap) FLATNIX_TEST_PASTA=$(command -v pasta) cargo test attach_`.
    #[test]
    fn attach_connects_a_bwrap_sandbox() {
        use std::os::unix::process::CommandExt;
        let (Ok(bwrap), Ok(pasta)) = (std::env::var("FLATNIX_TEST_BWRAP"), std::env::var("FLATNIX_TEST_PASTA")) else {
            eprintln!("skipped: FLATNIX_TEST_BWRAP / FLATNIX_TEST_PASTA not set");
            return;
        };
        for mode in [Mode::NoLoopback, Mode::NoLan] {
            let (block_r, block_w) = util::pipe_cloexec().unwrap();
            let (status_r, status_w) = util::pipe_cloexec().unwrap();
            let (br, sw) = (block_r.as_raw_fd(), status_w.as_raw_fd());
            let script = "cat /proc/net/dev; command -v ip >/dev/null && ip rule";
            let mut cmd = std::process::Command::new(&bwrap);
            cmd.args(["--unshare-user", "--disable-userns", "--unshare-net", "--unshare-pid"])
                .args([
                    "--ro-bind",
                    "/",
                    "/",
                    "--dev",
                    "/dev",
                    "--proc",
                    "/proc",
                    "--die-with-parent",
                ])
                .args(["--block-fd", &br.to_string(), "--json-status-fd", &sw.to_string()])
                .args(["--", "sh", "-c", script])
                .stdout(std::process::Stdio::piped());
            // SAFETY: fcntl on fds that exist in the child.
            unsafe {
                cmd.pre_exec(move || {
                    for fd in [br, sw] {
                        libc::fcntl(fd, libc::F_SETFD, 0);
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn().expect("bwrap");
            drop(block_r);
            drop(status_w);
            let keep = attach(Pending {
                mode,
                pasta: pasta.clone(),
                block: block_w,
                status: status_r,
            })
            .unwrap_or_else(|e| panic!("{}: {}", mode.name(), e));
            let out = child.wait_with_output().unwrap();
            drop(keep);
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{}: {}", mode.name(), text);
            let ifaces: Vec<&str> = text
                .lines()
                .filter_map(|l| l.split_once(':').map(|(n, _)| n.trim()))
                .filter(|n| !n.is_empty() && !n.contains('|') && *n != "lo")
                .collect();
            assert!(!ifaces.is_empty(), "{}: no interface but lo:\n{}", mode.name(), text);
            if text.contains("lookup local") {
                assert_eq!(
                    text.contains("prohibit"),
                    mode == Mode::NoLan,
                    "{}: rules:\n{}",
                    mode.name(),
                    text
                );
            }
        }
    }
}
