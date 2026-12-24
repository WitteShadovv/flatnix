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
//! invariant. Both modes add policy-routing rules in the namespace that
//! refuse (EACCES) every address the host's interfaces have at launch: pasta
//! connects from the host, so a connection to one of them would reach the
//! host over its loopback, past its inbound firewall. `no-lan` also refuses
//! every private, link-local, shared-address and multicast destination
//! (`LAN4`, `LAN6`) and every network the host's interfaces are on at
//! launch (a global IPv6 /64, a public IPv4 subnet: `Host`) before any
//! route is looked up, except DNS (port 53) to the resolver addresses. The rules are written by a short-lived child of
//! the launcher that joins the namespace's owning user namespace (where it
//! holds every capability, as that namespace's creator); the app holds no
//! capability there, so it cannot remove them.
//!
//! Sequence (supervise.rs): bwrap gets `--block-fd` and `--json-status-fd`.
//! Once bwrap reports its child's pid, the launcher starts a guard that
//! kills the sandbox should the launcher die during the set-up, opens the
//! child's network namespace, finds the user namespace that owns it
//! (`NS_GET_USERNS`; with `--disable-userns` the sandbox runs in a nested
//! one by the time the app starts), adds the DNS rules (which change
//! nothing on their own and show whether the kernel takes IPv6 rules: if it
//! has IPv6 but refuses them, pasta leaves IPv6 unconnected), runs pasta,
//! which configures the interface and stays in the background, adds the
//! prohibit rules, and only then lets bwrap go on to start the app. Any
//! failure kills the sandbox before bwrap's block pipe closes, so the app
//! never runs: an app that was asked to be kept off the LAN never starts
//! with it. pasta exits by itself within about a second of the sandbox's
//! pid 1 (it follows `/proc/<pid>/ns/net`; a pid reused within that second
//! would keep it until the next check, connected to nothing).

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use crate::util;

/// The modes of `options.network` (profile::NETWORK_MODES).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Own namespace: the internet and the LAN, not the host's loopback
    /// nor its abstract sockets.
    NoLoopback,
    /// As `NoLoopback`, and no private, link-local or multicast
    /// destinations, nor the networks the host's interfaces are on.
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

/// Priorities of the rules: below the `local` table's rule (0), so the
/// namespace's own addresses stay local, and above `main` (32766).
pub const RULE_PREF_DNS: u32 = 100;
pub const RULE_PREF_LAN: u32 = 101;

fn ip4(a: &[u8; 4]) -> String {
    std::net::Ipv4Addr::from(*a).to_string()
}

fn ip6(a: &[u8; 16]) -> String {
    std::net::Ipv6Addr::from(*a).to_string()
}

/// The sandbox's `/etc/resolv.conf`: the two forwarded resolvers, and the
/// host's search list and resolver options (`search`, `domain`,
/// `options` lines of `host`, the host's own file), so that short names
/// resolve as they do on the host.
pub fn resolv_conf(host: &str) -> String {
    let mut s = format!(
        "# flatnix: private network namespace. pasta forwards these to the host's resolver\n\
         nameserver {}\nnameserver {}\n",
        ip4(&DNS4),
        ip6(&DNS6)
    );
    for l in host.lines() {
        let l = l.trim();
        if matches!(l.split_whitespace().next(), Some("search" | "domain" | "options")) {
            s.push_str(l);
            s.push('\n');
        }
    }
    s
}

/// pasta's argv (after the program). `userns` and `netns` are paths of the
/// namespaces to join. `ipv4_only`: IPv6 is left unconnected (V6::Ipv4Only).
pub fn pasta_args(userns: &str, netns: &str, ipv4_only: bool) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    if ipv4_only {
        v.push("--ipv4-only".into());
    }
    v.extend(
        [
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
        .map(|s| s.to_string()),
    );
    v.push("--dns-forward".into());
    v.push(ip4(&DNS4));
    if !ipv4_only {
        v.push("--dns-forward".into());
        v.push(ip6(&DNS6));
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
    v.extend(pasta_args("{userns-of-netns}", "/proc/{child-pid}/ns/net", false));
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

/// A namespace's identity: (st_dev, st_ino) of its nsfs file.
fn ns_id(fd: RawFd) -> Option<(u64, u64)> {
    // SAFETY: zeroed stat is valid; plain fstat.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    (unsafe { libc::fstat(fd, &mut st) } == 0).then_some((st.st_dev, st.st_ino))
}

/// The shortest on-link prefixes `no-lan` takes from the host's interfaces
/// (`Host::from_addrs`): a shorter one is no local network but a
/// misconfiguration, and refusing it would cut the sandbox off a large part
/// of the internet.
pub const MIN_NET4: u8 = 8;
pub const MIN_NET6: u8 = 32;

/// The host's interfaces at launch, loopback aside: their addresses and
/// the networks they are on.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Host {
    /// The addresses. The app reaches a host address that is not its own
    /// through pasta, which connects from the host: the host delivers that
    /// connection over its loopback, past an inbound firewall. Both modes
    /// refuse them (`rule_messages`).
    pub v4: Vec<[u8; 4]>,
    pub v6: Vec<[u8; 16]>,
    /// The on-link networks (address and prefix of each interface address,
    /// host bits cleared) not already inside `LAN4`/`LAN6`: a public
    /// IPv4 subnet or a global IPv6 prefix (a /64 from the router's
    /// advertisements) holds the home network's devices as well, with
    /// addresses no fixed range names. `no-lan` refuses them.
    pub nets4: Vec<([u8; 4], u8)>,
    pub nets6: Vec<([u8; 16], u8)>,
}

fn net4(a: [u8; 4], len: u8) -> [u8; 4] {
    let m = if len == 0 {
        0
    } else {
        u32::MAX << (32 - len.min(32) as u32)
    };
    (u32::from_be_bytes(a) & m).to_be_bytes()
}

fn net6(a: [u8; 16], len: u8) -> [u8; 16] {
    let m = if len == 0 {
        0
    } else {
        u128::MAX << (128 - len.min(128) as u32)
    };
    (u128::from_be_bytes(a) & m).to_be_bytes()
}

fn in_lan4(a: [u8; 4], len: u8) -> bool {
    LAN4.iter().any(|(p, l)| len >= *l && net4(a, *l) == *p)
}

fn in_lan6(a: [u8; 16], len: u8) -> bool {
    LAN6.iter().any(|(p, l)| len >= *l && net6(a, *l) == *p)
}

impl Host {
    /// From the kernel's address list: each address with its prefix length
    /// (`None` without a netmask). Loopback addresses are left out; so are
    /// networks shorter than `MIN_NET4`/`MIN_NET6`, single-address ones
    /// (the address rule covers them) and those inside a `LAN4`/`LAN6`
    /// range.
    pub fn from_addrs(addrs: &[(std::net::IpAddr, Option<u8>)]) -> Host {
        let mut h = Host::default();
        for (a, len) in addrs {
            match a {
                std::net::IpAddr::V4(a) => {
                    let o = a.octets();
                    if o[0] == 127 {
                        continue;
                    }
                    if !h.v4.contains(&o) {
                        h.v4.push(o);
                    }
                    if let Some(l) = *len {
                        let n = (net4(o, l), l);
                        if (MIN_NET4..32).contains(&l) && !in_lan4(o, l) && !h.nets4.contains(&n) {
                            h.nets4.push(n);
                        }
                    }
                }
                std::net::IpAddr::V6(a) => {
                    let o = a.octets();
                    if *a == std::net::Ipv6Addr::LOCALHOST {
                        continue;
                    }
                    if !h.v6.contains(&o) {
                        h.v6.push(o);
                    }
                    if let Some(l) = *len {
                        let n = (net6(o, l), l);
                        if (MIN_NET6..128).contains(&l) && !in_lan6(o, l) && !h.nets6.contains(&n) {
                            h.nets6.push(n);
                        }
                    }
                }
            }
        }
        h
    }
}

/// The prefix length of a netmask (its leading one bits).
fn prefix_len(mask: &[u8]) -> u8 {
    let mut n = 0u8;
    for b in mask {
        n += b.leading_ones() as u8;
        if *b != 0xff {
            break;
        }
    }
    n
}

/// The host's interfaces at launch (`getifaddrs`): `Host::from_addrs` of
/// every IPv4 and IPv6 address with its netmask. Addresses added later (a
/// VPN that connects after the launch) are not covered.
pub fn host_addrs() -> Result<Host, String> {
    let mut v: Vec<(std::net::IpAddr, Option<u8>)> = Vec::new();
    let mut ifa: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list we walk read-only and free once.
    unsafe {
        if libc::getifaddrs(&mut ifa) != 0 {
            return Err(format!("getifaddrs: {}", std::io::Error::last_os_error()));
        }
        let mut p = ifa;
        while !p.is_null() {
            let a = (*p).ifa_addr;
            let m = (*p).ifa_netmask;
            if !a.is_null() {
                match (*a).sa_family as i32 {
                    libc::AF_INET => {
                        let o = (*(a as *const libc::sockaddr_in)).sin_addr.s_addr.to_ne_bytes();
                        let len = (!m.is_null() && (*m).sa_family as i32 == libc::AF_INET)
                            .then(|| prefix_len(&(*(m as *const libc::sockaddr_in)).sin_addr.s_addr.to_ne_bytes()));
                        v.push((std::net::Ipv4Addr::from(o).into(), len));
                    }
                    libc::AF_INET6 => {
                        let o = (*(a as *const libc::sockaddr_in6)).sin6_addr.s6_addr;
                        let len = (!m.is_null() && (*m).sa_family as i32 == libc::AF_INET6)
                            .then(|| prefix_len(&(*(m as *const libc::sockaddr_in6)).sin6_addr.s6_addr));
                        v.push((std::net::Ipv6Addr::from(o).into(), len));
                    }
                    _ => {}
                }
            }
            p = (*p).ifa_next;
        }
        libc::freeifaddrs(ifa);
    }
    Ok(Host::from_addrs(&v))
}

/// Connect the sandbox to the outside, then let bwrap start the app.
/// Called by the supervisor right after it started bwrap in process group
/// `pgid`. Returns the status pipe, which the caller keeps open while the
/// sandbox runs: bwrap writes its exit status there as well, and a closed
/// pipe would kill it with SIGPIPE.
///
/// On an error the sandbox is killed before the `--block-fd` pipe closes:
/// bwrap reads that pipe right before it execs the app and goes on at EOF,
/// so closing it first would release the app without its network set-up.
/// A launcher that dies during the set-up closes the pipe as well; a guard
/// process kills the sandbox first then (`Guard`).
pub fn attach(p: Pending, pgid: libc::pid_t) -> Result<OwnedFd, String> {
    let mut child = None;
    match connect(&p, pgid, &mut child) {
        Ok(()) => {
            let Pending { status, block, .. } = p;
            drop(block);
            Ok(status)
        }
        Err(e) => {
            // SAFETY: plain syscalls; SIGKILL cannot be caught, so no process
            // of the sandbox returns to user space (and to execve) after this.
            unsafe {
                if let Some(c) = child {
                    libc::kill(c, libc::SIGKILL);
                }
                libc::kill(-pgid, libc::SIGKILL);
            }
            drop(p);
            Err(e)
        }
    }
}

fn connect(p: &Pending, pgid: libc::pid_t, child_out: &mut Option<libc::pid_t>) -> Result<(), String> {
    let line = read_status_line(p.status.as_raw_fd())?;
    let child = parse_child_pid(&line)
        .ok_or_else(|| format!("bwrap's status has no child pid: {}", String::from_utf8_lossy(&line)))?;
    *child_out = Some(child);
    // stopped (dropped) once the set-up is over, either way
    let _guard = Guard::start(pgid, child)?;
    let netns_path = format!("/proc/{}/ns/net", child);
    let netns = open_ro(&netns_path)?;
    // bwrap made a new one (--unshare-net); never configure our own
    let own = open_ro("/proc/self/ns/net")?;
    if ns_id(netns.as_raw_fd()).is_none() || ns_id(netns.as_raw_fd()) == ns_id(own.as_raw_fd()) {
        return Err("the sandbox has no network namespace of its own".into());
    }
    drop(own);
    let userns = owning_userns(&netns)?;
    // ... owned by the sandbox's user namespace, not ours
    let own_user = open_ro("/proc/self/ns/user")?;
    if ns_id(userns.as_raw_fd()).is_none() || ns_id(userns.as_raw_fd()) == ns_id(own_user.as_raw_fd()) {
        return Err("the sandbox's network namespace belongs to the launcher's user namespace".into());
    }
    drop(own_user);
    // the rules that change nothing first: they show whether the kernel
    // has policy routing and takes IPv6 rules before anything is connected.
    // The prohibit rules can only follow pasta: the kernel checks the
    // gateway of each route pasta adds with a lookup that they would refuse.
    let host = host_addrs()?;
    let (before, after) = rule_messages(p.mode, &host);
    let v6 = add_rules(&userns, &netns, &before)?;
    // pasta closes inherited fds before it opens the paths, so the user
    // namespace is named through this process, which keeps the fd open
    // until pasta has finished its set-up and gone to the background
    // SAFETY: getpid has no preconditions.
    let userns_path = format!("/proc/{}/fd/{}", unsafe { libc::getpid() }, userns.as_raw_fd());
    let args = pasta_args(&userns_path, &netns_path, v6 == V6::Ipv4Only);
    crate::debug(&format!(
        "network {} ({:?}): {} {}",
        p.mode.name(),
        v6,
        p.pasta,
        args.iter().map(|a| util::quote(a)).collect::<Vec<_>>().join(" ")
    ));
    // pasta forks into the background; the launcher (a subreaper) inherits
    // it and leaves it a zombie once it quits, until the launcher exits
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
    if !after.is_empty() {
        let v6_after = add_rules(&userns, &netns, &after)?;
        if v6 == V6::Ruled && v6_after != V6::Ruled {
            return Err("adding the routing rules failed: the kernel refused the IPv6 ones".into());
        }
    }
    drop(userns);
    drop(netns);
    // SAFETY: one byte from a valid buffer to our pipe.
    let n = unsafe { libc::write(p.block.as_raw_fd(), b"n".as_ptr() as *const libc::c_void, 1) };
    if n != 1 {
        return Err(format!("releasing bwrap: {}", std::io::Error::last_os_error()));
    }
    Ok(())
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
const FRA_IP_PROTO: u16 = 22;
const FRA_DPORT_RANGE: u16 = 24;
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
/// prohibit) at priority `pref`; with `port`, only for that IP protocol and
/// destination port (`ipproto`, `dport`).
pub fn rule_message(
    seq: u32,
    family: u8,
    dst: &[u8],
    dst_len: u8,
    action: u8,
    pref: u32,
    port: Option<(u8, u16)>,
) -> Vec<u8> {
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
    if let Some((proto, p)) = port {
        attr(&mut m, FRA_IP_PROTO, &[proto]);
        // struct fib_rule_port_range { __u16 start, end; }
        let mut r = p.to_ne_bytes().to_vec();
        r.extend_from_slice(&p.to_ne_bytes());
        attr(&mut m, FRA_DPORT_RANGE, &r);
    }
    let len = m.len() as u32;
    m[0..4].copy_from_slice(&len.to_ne_bytes());
    m[4..6].copy_from_slice(&RTM_NEWRULE.to_ne_bytes());
    m[6..8].copy_from_slice(&(NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_EXCL).to_ne_bytes());
    m[8..12].copy_from_slice(&seq.to_ne_bytes());
    m
}

/// The rules of a private namespace, each with its address family:
/// (added before pasta, added after it). Before: the DNS exemptions (port
/// 53 over UDP and TCP only, `lookup main`, which changes nothing on its
/// own). After: under `no-lan` one prohibit rule per range and per
/// on-link network of the host (`Host::nets4`, `Host::nets6`); in both
/// modes one per host address (`host_addrs`).
pub fn rule_messages(mode: Mode, host: &Host) -> (RuleSet, RuleSet) {
    let mut before = Vec::new();
    let mut v = Vec::new();
    let mut seq = 1;
    let mut push = |v: &mut RuleSet, fam: i32, dst: &[u8], len: u8, action: u8, pref: u32, port: Option<(u8, u16)>| {
        v.push((fam, rule_message(seq, fam as u8, dst, len, action, pref, port)));
        seq += 1;
    };
    for proto in [libc::IPPROTO_UDP as u8, libc::IPPROTO_TCP as u8] {
        push(
            &mut before,
            libc::AF_INET,
            &DNS4,
            32,
            FR_ACT_TO_TBL,
            RULE_PREF_DNS,
            Some((proto, 53)),
        );
        push(
            &mut before,
            libc::AF_INET6,
            &DNS6,
            128,
            FR_ACT_TO_TBL,
            RULE_PREF_DNS,
            Some((proto, 53)),
        );
    }
    if mode == Mode::NoLan {
        for (a, l) in LAN4 {
            push(&mut v, libc::AF_INET, a, *l, FR_ACT_PROHIBIT, RULE_PREF_LAN, None);
        }
        for (a, l) in LAN6 {
            push(&mut v, libc::AF_INET6, a, *l, FR_ACT_PROHIBIT, RULE_PREF_LAN, None);
        }
        for (a, l) in &host.nets4 {
            push(&mut v, libc::AF_INET, a, *l, FR_ACT_PROHIBIT, RULE_PREF_LAN, None);
        }
        for (a, l) in &host.nets6 {
            push(&mut v, libc::AF_INET6, a, *l, FR_ACT_PROHIBIT, RULE_PREF_LAN, None);
        }
    }
    for a in &host.v4 {
        push(&mut v, libc::AF_INET, a, 32, FR_ACT_PROHIBIT, RULE_PREF_LAN, None);
    }
    for a in &host.v6 {
        push(&mut v, libc::AF_INET6, a, 128, FR_ACT_PROHIBIT, RULE_PREF_LAN, None);
    }
    (before, v)
}

/// Netlink requests, each with its address family.
pub type RuleSet = Vec<(i32, Vec<u8>)>;

/// Kills the sandbox if the launcher dies during the set-up: a child of the
/// launcher that holds copies of its fds (bwrap's --block-fd among them, so
/// the pipe does not reach EOF before the kill) and gets a signal when the
/// launcher dies (PR_SET_PDEATHSIG). Dropping it ends it without a kill.
pub struct Guard(libc::pid_t);

impl Guard {
    /// Only syscalls between fork and _exit (async-signal-safe).
    pub fn start(pgid: libc::pid_t, child: libc::pid_t) -> Result<Guard, String> {
        // SAFETY: plain syscalls on a sigset prepared before the fork.
        unsafe {
            let parent = libc::getpid();
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, libc::SIGTERM);
            libc::sigaddset(&mut set, libc::SIGUSR1);
            let pid = libc::fork();
            if pid < 0 {
                return Err(format!("fork: {}", std::io::Error::last_os_error()));
            }
            if pid == 0 {
                libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGUSR1 as libc::c_ulong, 0, 0, 0);
                let mut sig = if libc::getppid() != parent { libc::SIGUSR1 } else { 0 };
                while sig != libc::SIGUSR1 && sig != libc::SIGTERM {
                    sig = libc::sigwaitinfo(&set, std::ptr::null_mut());
                }
                if sig == libc::SIGUSR1 {
                    libc::kill(child, libc::SIGKILL);
                    libc::kill(-pgid, libc::SIGKILL);
                }
                libc::_exit(0);
            }
            Ok(Guard(pid))
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // SAFETY: plain syscalls on our child.
        unsafe {
            libc::kill(self.0, libc::SIGTERM);
            while libc::waitpid(self.0, std::ptr::null_mut(), 0) < 0 && util::errno() == libc::EINTR {}
        }
    }
}

/// What becomes of IPv6 in the namespace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V6 {
    /// The IPv6 rules are in place.
    Ruled,
    /// The kernel has no IPv6: nothing to rule.
    Absent,
    /// The kernel has IPv6 but refused IPv6 rules (EAFNOSUPPORT: no
    /// CONFIG_IPV6_MULTIPLE_TABLES): pasta leaves IPv6 unconnected.
    Ipv4Only,
}

/// The decision for IPv6: `v6_refused`, the kernel answered EAFNOSUPPORT
/// to the IPv6 rules; `has_ipv6`, an IPv6 socket can be made in the
/// namespace. EAFNOSUPPORT alone does not mean "no IPv6".
pub fn v6_plan(v6_refused: bool, has_ipv6: bool) -> V6 {
    match (v6_refused, has_ipv6) {
        (false, _) => V6::Ruled,
        (true, false) => V6::Absent,
        (true, true) => V6::Ipv4Only,
    }
}

/// Send the requests on a NETLINK_ROUTE socket of the current network
/// namespace and check each acknowledgement. Only syscalls on memory
/// prepared by the caller: safe in a child forked from a threaded process.
/// Ok(true): the kernel refused the IPv6 rules with EAFNOSUPPORT (see
/// v6_plan); Err: the errno of the first other failure.
fn send_rules(msgs: &[(i32, Vec<u8>)], buf: &mut [u8]) -> Result<bool, i32> {
    let mut v6_refused = false;
    // SAFETY: plain syscalls on valid buffers.
    unsafe {
        let s = libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        );
        if s < 0 {
            return Err(*libc::__errno_location());
        }
        for (fam, m) in msgs {
            if libc::send(s, m.as_ptr() as *const libc::c_void, m.len(), 0) != m.len() as isize {
                let e = *libc::__errno_location();
                libc::close(s);
                return Err(e);
            }
            let n = libc::recv(s, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), 0);
            if n < 20 {
                libc::close(s);
                return Err(libc::EPROTO);
            }
            let kind = u16::from_ne_bytes([buf[4], buf[5]]);
            if kind != NLMSG_ERROR {
                libc::close(s);
                return Err(libc::EPROTO);
            }
            let err = -i32::from_ne_bytes([buf[16], buf[17], buf[18], buf[19]]);
            if err == libc::EAFNOSUPPORT && *fam == libc::AF_INET6 {
                v6_refused = true;
            } else if err != 0 {
                libc::close(s);
                return Err(err);
            }
        }
        libc::close(s);
    }
    Ok(v6_refused)
}

/// Whether an IPv6 socket can be made in the current network namespace.
fn has_ipv6() -> bool {
    // SAFETY: plain syscalls.
    unsafe {
        let s = libc::socket(libc::AF_INET6, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if s < 0 {
            return false;
        }
        libc::close(s);
    }
    true
}

/// Add the rules in the sandbox's namespace, from a child that joins its
/// owning user namespace and then the network namespace.
fn add_rules(userns: &OwnedFd, netns: &OwnedFd, msgs: &[(i32, Vec<u8>)]) -> Result<V6, String> {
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
            libc::_exit(match send_rules(msgs, &mut buf) {
                Ok(refused) => match v6_plan(refused, refused && has_ipv6()) {
                    V6::Ruled => 0,
                    V6::Absent => 102,
                    V6::Ipv4Only => 103,
                },
                Err(e) => e.clamp(1, 99),
            });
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
    let why = match (libc::WIFEXITED(st), libc::WEXITSTATUS(st)) {
        (true, 0) => return Ok(V6::Ruled),
        (true, 102) => return Ok(V6::Absent),
        (true, 103) => return Ok(V6::Ipv4Only),
        (true, 100) => "joining the sandbox's user namespace failed".to_string(),
        (true, 101) => "joining the sandbox's network namespace failed".to_string(),
        (true, e) => std::io::Error::from_raw_os_error(e).to_string(),
        _ => format!("status {:#x}", st),
    };
    Err(format!("adding the routing rules failed: {}", why))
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
        let a = pasta_args("/proc/1/fd/3", "/proc/2/ns/net", false);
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
        assert!(!a.iter().any(|x| x == "--ipv4-only" || x == "-4"));
        let d = dry_argv("/nix/store/x-passt/bin/pasta");
        assert_eq!(d[0], "/nix/store/x-passt/bin/pasta");
        assert_eq!(pair(&d, "--map-host-loopback"), ["none"]);
        // IPv4 only: the same invariant, no IPv6 resolver
        let f = pasta_args("/proc/1/fd/3", "/proc/2/ns/net", true);
        assert_eq!(f[0], "--ipv4-only");
        assert_eq!(&f[1..], &a[..a.len() - 2]);
        assert_eq!(pair(&f, "--dns-forward"), ["169.254.0.53"]);
    }

    /// IPv6 is ruled or left unconnected, never connected without its
    /// rules: EAFNOSUPPORT on the IPv6 rules means "no IPv6" only where no
    /// IPv6 socket can be made (a kernel with IPv6 but without
    /// CONFIG_IPV6_MULTIPLE_TABLES answers EAFNOSUPPORT as well).
    #[test]
    fn ipv6_without_rules_is_never_connected() {
        assert_eq!(v6_plan(false, false), V6::Ruled);
        assert_eq!(v6_plan(false, true), V6::Ruled);
        assert_eq!(v6_plan(true, false), V6::Absent);
        assert_eq!(v6_plan(true, true), V6::Ipv4Only);
    }

    #[test]
    fn resolv_conf_names_the_forwarded_addresses() {
        let host = "# generated\nnameserver 127.0.0.53\nnameserver 192.168.1.1\n\
                    search lan example.org\n  options edns0 trust-ad ndots:2\ndomain lan\nsortlist 10.0.0.0\n";
        let r = resolv_conf(host);
        let ns: Vec<&str> = r.lines().filter_map(|l| l.strip_prefix("nameserver ")).collect();
        assert_eq!(ns, ["169.254.0.53", "fd00:f1a7::53"]);
        // the host's search list and options are kept, nothing else
        let rest: Vec<&str> = r
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("nameserver "))
            .collect();
        assert_eq!(
            rest,
            ["search lan example.org", "options edns0 trust-ad ndots:2", "domain lan"]
        );
        assert_eq!(resolv_conf("").lines().count(), 3);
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
            None,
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
        let t = rule_message(
            1,
            libc::AF_INET6 as u8,
            &DNS6,
            128,
            FR_ACT_TO_TBL,
            RULE_PREF_DNS,
            Some((libc::IPPROTO_UDP as u8, 53)),
        );
        assert_eq!(
            &t[16..24],
            &[libc::AF_INET6 as u8, 128, 0, 0, RT_TABLE_MAIN, 0, 0, FR_ACT_TO_TBL]
        );
        assert_eq!(t.len() % 4, 0);
        // ... FRA_TABLE, then FRA_IP_PROTO udp and FRA_DPORT_RANGE 53-53
        let tail = &t[t.len() - 16..];
        assert_eq!(u16::from_ne_bytes([tail[2], tail[3]]), FRA_IP_PROTO);
        assert_eq!(tail[4], libc::IPPROTO_UDP as u8);
        assert_eq!(u16::from_ne_bytes([tail[10], tail[11]]), FRA_DPORT_RANGE);
        assert_eq!(&tail[12..16], &[53u16.to_ne_bytes(), 53u16.to_ne_bytes()].concat()[..]);
        // before pasta, in both modes: only the DNS exemptions over UDP and
        // TCP, which change nothing on their own (lookup main) and so cannot
        // open anything
        let h4 = [[203, 0, 113, 7]];
        let h6 = ["2001:db8::7".parse::<std::net::Ipv6Addr>().unwrap().octets()];
        let host = Host {
            v4: h4.to_vec(),
            v6: h6.to_vec(),
            ..Host::default()
        };
        for mode in [Mode::NoLan, Mode::NoLoopback] {
            let (before, _) = rule_messages(mode, &host);
            assert_eq!(before.len(), 4);
            assert!(before
                .iter()
                .all(|(_, m)| m[23] == FR_ACT_TO_TBL && m[20] == RT_TABLE_MAIN));
            assert_eq!(before.iter().filter(|(f, _)| *f == libc::AF_INET6).count(), 2);
        }
        // after it, no-lan: every range, then the host's addresses
        let (_, after) = rule_messages(Mode::NoLan, &host);
        assert_eq!(after.len(), LAN4.len() + LAN6.len() + 2);
        assert!(after.iter().all(|(_, m)| m[23] == FR_ACT_PROHIBIT));
        // no-loopback: only the host's addresses
        let (_, nl) = rule_messages(Mode::NoLoopback, &host);
        assert_eq!(nl.len(), 2);
        assert_eq!(
            (nl[0].0, nl[0].1[17], &nl[0].1[32..36]),
            (libc::AF_INET, 32, &h4[0][..])
        );
        assert_eq!((nl[1].0, nl[1].1[17]), (libc::AF_INET6, 128));
        assert!(rule_messages(Mode::NoLoopback, &Host::default()).1.is_empty());
        // the host's addresses never include its loopback
        let real = host_addrs().unwrap();
        assert!(real.v4.iter().all(|a| a[0] != 127));
        assert!(!real.v6.contains(&std::net::Ipv6Addr::LOCALHOST.octets()));
        assert!(real.nets4.iter().all(|(a, _)| a[0] != 127));
    }

    /// `no-lan` refuses the networks the host's interfaces are on, from a
    /// fake address list: a global IPv6 /64 and a public IPv4 subnet (home
    /// devices with addresses no fixed range names), not loopback, not
    /// ranges `LAN4`/`LAN6` cover already, not implausibly short prefixes.
    #[test]
    fn no_lan_refuses_the_hosts_own_networks() {
        let a = |s: &str, l: Option<u8>| (s.parse::<std::net::IpAddr>().unwrap(), l);
        let v6 = |s: &str| s.parse::<std::net::Ipv6Addr>().unwrap().octets();
        let h = Host::from_addrs(&[
            a("127.0.0.1", Some(8)),
            a("::1", Some(128)),
            a("192.168.1.20", Some(24)),
            a("198.51.100.77", Some(24)),
            a("203.0.113.9", Some(32)),
            a("11.1.2.3", Some(4)),
            a("2001:db8:1:2:aaaa::5", Some(64)),
            a("2001:db8:1:2::6", Some(64)),
            a("2001:db8:ffff::1", Some(128)),
            a("2a00::1", Some(16)),
            a("fe80::1", Some(64)),
            a("fd00::1", Some(64)),
            a("192.0.2.1", None),
        ]);
        assert_eq!(
            h.v4,
            vec![
                [192, 168, 1, 20],
                [198, 51, 100, 77],
                [203, 0, 113, 9],
                [11, 1, 2, 3],
                [192, 0, 2, 1]
            ]
        );
        assert_eq!(h.v6.len(), 6);
        assert!(!h.v6.contains(&v6("::1")));
        // 192.168.1.0/24 is in LAN4, /32 is the address itself, /4 is too
        // short, no netmask means no network
        assert_eq!(h.nets4, vec![([198, 51, 100, 0], 24)]);
        // the /64 once, host bits cleared; /128 is the address, /16 too
        // short, link-local and unique-local are in LAN6
        assert_eq!(h.nets6, vec![(v6("2001:db8:1:2::"), 64)]);
        // no-lan: a rule per range, per network and per address
        let (_, after) = rule_messages(Mode::NoLan, &h);
        assert_eq!(after.len(), LAN4.len() + LAN6.len() + 2 + h.v4.len() + h.v6.len());
        let net_rules: Vec<_> = after
            .iter()
            .filter(|(f, m)| *f == libc::AF_INET6 && m[17] == 64)
            .map(|(_, m)| m[32..48].to_vec())
            .collect();
        assert_eq!(net_rules, vec![v6("2001:db8:1:2::").to_vec()]);
        assert!(after
            .iter()
            .any(|(f, m)| *f == libc::AF_INET && m[17] == 24 && m[32..36] == [198, 51, 100, 0]));
        // no-loopback keeps the LAN, the host's own networks included
        let (_, nl) = rule_messages(Mode::NoLoopback, &h);
        assert_eq!(nl.len(), h.v4.len() + h.v6.len());
        assert_eq!(prefix_len(&[255, 255, 255, 0]), 24);
        assert_eq!(prefix_len(&[255, 255, 254, 0]), 23);
        assert_eq!(prefix_len(&[0xff; 16]), 128);
        assert_eq!(prefix_len(&[0; 4]), 0);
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
        let host = Host {
            v4: vec![[203, 0, 113, 7]],
            nets4: vec![([198, 51, 100, 0], 24)],
            ..Host::default()
        };
        let (before, after) = rule_messages(Mode::NoLan, &host);
        msgs.extend(before);
        msgs.extend(after);
        let mut buf = vec![0u8; 8192];
        // SAFETY: the child only makes syscalls and _exits.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
                    libc::_exit(77);
                }
                match send_rules(&msgs, &mut buf) {
                    Ok(_) => {}
                    // a user namespace without capabilities (some CI
                    // runners restrict unprivileged ones)
                    Err(libc::EPERM | libc::EACCES) => libc::_exit(78),
                    Err(_) => libc::_exit(2),
                }
                // connect() on a UDP socket only does the route lookup
                let probe_port = |a: [u8; 4], port: u16| -> i32 {
                    let s = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
                    let sa = libc::sockaddr_in {
                        sin_family: libc::AF_INET as u16,
                        sin_port: port.to_be(),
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
                let probe = |a: [u8; 4]| probe_port(a, 53);
                // private ranges are refused by a rule before main is
                // looked up; public and the DNS address reach main's route
                if probe([192, 168, 1, 1]) != libc::EACCES || probe([10, 0, 0, 1]) != libc::EACCES {
                    libc::_exit(3);
                }
                if probe([1, 1, 1, 1]) != libc::EHOSTUNREACH || probe(DNS4) != libc::EHOSTUNREACH {
                    libc::_exit(4);
                }
                // the DNS exemption is port 53 only; a host address is refused
                if probe_port(DNS4, 80) != libc::EACCES || probe([203, 0, 113, 7]) != libc::EACCES {
                    libc::_exit(5);
                }
                // a device on the host's own (public) network is refused
                if probe([198, 51, 100, 9]) != libc::EACCES {
                    libc::_exit(6);
                }
                libc::_exit(0);
            }
        }
        let mut st = 0;
        unsafe { libc::waitpid(pid, &mut st, 0) };
        assert!(libc::WIFEXITED(st), "{:#x}", st);
        match libc::WEXITSTATUS(st) {
            0 => {}
            77 => crate::test_skip("no unprivileged user namespaces"),
            78 => crate::test_skip("netlink refused in an unprivileged user namespace"),
            c => panic!("child failed at step {}", c),
        }
    }

    /// A launcher that dies during the set-up never lets the sandbox run
    /// its payload: the guard kills the sandbox before the --block-fd pipe
    /// reaches EOF. A forked stand-in for the launcher starts a stand-in
    /// sandbox (waits on the block pipe, then "runs" by writing to a pipe)
    /// and the guard, then dies without releasing it.
    #[test]
    fn a_dying_launcher_never_releases_the_sandbox() {
        let (block_r, block_w) = util::pipe_cloexec().unwrap();
        let (ran_r, ran_w) = util::pipe_cloexec().unwrap();
        let (br, bw, rw) = (block_r.as_raw_fd(), block_w.as_raw_fd(), ran_w.as_raw_fd());
        // SAFETY: the children only make syscalls, then _exit.
        let launcher = unsafe { libc::fork() };
        assert!(launcher >= 0);
        if launcher == 0 {
            unsafe {
                let sandbox = libc::fork();
                if sandbox == 0 {
                    // as bwrap's child: no copy of the block pipe's write end
                    libc::close(bw);
                    libc::setpgid(0, 0);
                    let mut b = [0u8; 1];
                    libc::read(br, b.as_mut_ptr() as *mut libc::c_void, 1);
                    libc::write(rw, b"R".as_ptr() as *const libc::c_void, 1);
                    libc::_exit(0);
                }
                libc::setpgid(sandbox, sandbox);
                match Guard::start(sandbox, sandbox) {
                    // the launcher dies mid-set-up, the guard still running
                    Ok(g) => {
                        std::mem::forget(g);
                        libc::_exit(0)
                    }
                    Err(_) => libc::_exit(1),
                }
            }
        }
        drop((block_r, block_w, ran_w));
        let mut st = 0;
        unsafe { libc::waitpid(launcher, &mut st, 0) };
        assert!(libc::WIFEXITED(st) && libc::WEXITSTATUS(st) == 0, "{:#x}", st);
        // EOF once the sandbox, the launcher and the guard are gone
        let mut b = [0u8; 1];
        let n = unsafe { libc::read(ran_r.as_raw_fd(), b.as_mut_ptr() as *mut libc::c_void, 1) };
        assert_eq!(n, 0, "the sandbox ran after its launcher died");
    }

    /// A failed set-up never lets the sandbox run its payload: the sandbox
    /// is killed before bwrap's --block-fd closes (bwrap goes on at EOF).
    /// A stand-in for bwrap's child: it makes its own user and network
    /// namespaces, waits on the block pipe as bwrap does, then would "run"
    /// by writing to a pipe. pasta is missing or fails, or (on a runner
    /// that refuses netlink there) the rules step fails.
    #[test]
    fn a_failed_attach_never_releases_the_sandbox() {
        for (mode, pasta) in [
            (Mode::NoLoopback, "/nonexistent/flatnix-test-pasta"),
            (Mode::NoLan, "/nonexistent/flatnix-test-pasta"),
            (Mode::NoLoopback, "false"),
            (Mode::NoLan, "false"),
        ] {
            let (block_r, block_w) = util::pipe_cloexec().unwrap();
            let (status_r, status_w) = util::pipe_cloexec().unwrap();
            let (sync_r, sync_w) = util::pipe_cloexec().unwrap();
            let (ran_r, ran_w) = util::pipe_cloexec().unwrap();
            let (br, bw, sw, rw) = (
                block_r.as_raw_fd(),
                block_w.as_raw_fd(),
                sync_w.as_raw_fd(),
                ran_w.as_raw_fd(),
            );
            // SAFETY: the child only makes syscalls, then _exits.
            let pid = unsafe { libc::fork() };
            assert!(pid >= 0);
            if pid == 0 {
                unsafe {
                    libc::close(bw);
                    libc::setpgid(0, 0);
                    if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
                        libc::write(sw, b"x".as_ptr() as *const libc::c_void, 1);
                        libc::_exit(77);
                    }
                    libc::write(sw, b"k".as_ptr() as *const libc::c_void, 1);
                    let mut b = [0u8; 1];
                    libc::read(br, b.as_mut_ptr() as *mut libc::c_void, 1);
                    libc::write(rw, b"R".as_ptr() as *const libc::c_void, 1);
                    libc::_exit(0);
                }
            }
            unsafe { libc::setpgid(pid, pid) };
            drop((block_r, sync_w, ran_w));
            let mut b = [0u8; 1];
            let n = unsafe { libc::read(sync_r.as_raw_fd(), b.as_mut_ptr() as *mut libc::c_void, 1) };
            if n != 1 || b[0] != b'k' {
                unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
                crate::test_skip("no unprivileged user namespaces");
                return;
            }
            util::write_all(
                status_w.as_raw_fd(),
                format!("{{ \"child-pid\": {} }}\n", pid).as_bytes(),
            )
            .unwrap();
            let r = attach(
                Pending {
                    mode,
                    pasta: pasta.into(),
                    block: block_w,
                    status: status_r,
                },
                pid,
            );
            assert!(r.is_err(), "{} {}: attach succeeded", mode.name(), pasta);
            let mut st = 0;
            unsafe { libc::waitpid(pid, &mut st, 0) };
            let n = unsafe { libc::read(ran_r.as_raw_fd(), b.as_mut_ptr() as *mut libc::c_void, 1) };
            assert_eq!(n, 0, "{} {}: the sandbox ran after a failed set-up", mode.name(), pasta);
            assert!(
                libc::WIFSIGNALED(st) && libc::WTERMSIG(st) == libc::SIGKILL,
                "{} {}: {:#x}",
                mode.name(),
                pasta,
                st
            );
            drop(status_w);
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
            crate::test_skip("FLATNIX_TEST_BWRAP / FLATNIX_TEST_PASTA not set");
            return;
        };
        for mode in [Mode::NoLoopback, Mode::NoLan] {
            let (block_r, block_w) = util::pipe_cloexec().unwrap();
            let (status_r, status_w) = util::pipe_cloexec().unwrap();
            let (br, sw) = (block_r.as_raw_fd(), status_w.as_raw_fd());
            let script = "cat /proc/net/dev; command -v ip >/dev/null && ip rule";
            let mut cmd = std::process::Command::new(&bwrap);
            cmd.process_group(0)
                .args(["--unshare-user", "--disable-userns", "--unshare-net", "--unshare-pid"])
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
            let keep = attach(
                Pending {
                    mode,
                    pasta: pasta.clone(),
                    block: block_w,
                    status: status_r,
                },
                child.id() as libc::pid_t,
            )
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
                // the host's addresses are refused in both modes, the LAN
                // ranges only under no-lan
                assert_eq!(
                    text.contains("to 10.0.0.0/8 prohibit"),
                    mode == Mode::NoLan,
                    "{}: rules:\n{}",
                    mode.name(),
                    text
                );
            }
        }
    }
}
