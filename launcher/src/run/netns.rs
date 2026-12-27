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
//! route is looked up, except DNS (port 53) to the resolver addresses.
//!
//! The routing rules give a clear error, but are no barrier on their own:
//! when a socket names its output interface (SO_BINDTODEVICE, IP_PKTINFO,
//! IP_UNICAST_IF; none needs a capability), Linux ignores a failed IPv4
//! route lookup, a prohibit rule included, and takes the destination for
//! on-link; for multicast a bound source address is enough. An nf_tables
//! output chain (`filter_batches`) therefore drops the same destinations
//! after routing, whatever the socket asked for. It sees only what the
//! namespace itself sends; the rules also refuse a packet forwarded in the
//! namespace, so neither replaces the other.
//!
//! Rules and filter are written over netlink by a short-lived child of the
//! launcher that joins the namespace's owning user namespace (where it
//! holds every capability, as that namespace's creator); the app holds no
//! capability there, nor through a user namespace nested in it, so it
//! cannot remove them.
//!
//! Sequence (supervise.rs): bwrap gets `--block-fd` and `--json-status-fd`.
//! Once bwrap reports its child's pid, the launcher starts a guard that
//! kills the sandbox should the launcher die during the set-up, opens the
//! child's network namespace, finds the user namespace that owns it
//! (`NS_GET_USERNS`; with `--disable-userns` the sandbox runs in a nested
//! one by the time the app starts), adds the DNS rules (which change
//! nothing on their own and show whether the kernel takes IPv6 rules: if it
//! has IPv6 but refuses them, pasta leaves IPv6 unconnected) and the packet
//! filter, runs pasta, which configures the interface and stays in the
//! background, adds the prohibit rules, and only then lets bwrap go on to
//! start the app. The namespace is never connected without the filter. Any
//! failure kills the sandbox before bwrap's block pipe closes, so the app
//! never runs: an app that was asked to be kept off the LAN never starts
//! with it. pasta exits by itself within about a second of the sandbox's
//! pid 1 (it follows `/proc/<pid>/ns/net`; a pid reused within that second
//! would keep it until the next check, connected to nothing).

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use super::bwrap::{Bwrap, FdSource};
use super::places::{self, Place};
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

/// What the launcher does before bwrap starts the app: compare the mounts
/// that lie in a host directory (places.rs), and connect a private network
/// namespace. With the write end of bwrap's `--block-fd` and the read end of
/// its `--json-status-fd`.
pub struct Pending {
    pub places: Vec<Place>,
    /// The mode and pasta.
    pub net: Option<(Mode, String)>,
    pub block: OwnedFd,
    pub status: OwnedFd,
}

impl Pending {
    /// Let bwrap wait. `None` if there is nothing to do.
    pub fn new(bw: &mut Bwrap, net: Option<(Mode, String)>) -> crate::util::Result<Option<Box<Pending>>> {
        let places = places::of(&bw.mount_args());
        if places.is_empty() && net.is_none() {
            return Ok(None);
        }
        let pipe = || util::pipe_cloexec().map_err(|e| util::Error::setup(format!("pipe: {}", e)));
        let ((block_r, block), (status, status_w)) = (pipe()?, pipe()?);
        bw.add_fd_arg("--block-fd", "block", FdSource::Owned(block_r), None);
        bw.add_fd_arg("--json-status-fd", "status", FdSource::Owned(status_w), None);
        Ok(Some(Box::new(Pending {
            places,
            net,
            block,
            status,
        })))
    }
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

/// Read bwrap's first status line (up to the newline). `None`: bwrap has
/// exited without one.
fn read_status_line(fd: RawFd) -> Result<Option<Vec<u8>>, String> {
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
            return Ok(None);
        }
        if b[0] == b'\n' {
            return Ok(Some(line));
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
                    // the subnet-router anycast address (RFC 4291 2.6.1),
                    // the host's as well while it forwards IPv6; the address
                    // list does not name it. Linux has none from /127 on.
                    if let Some(l) = len.filter(|l| (1..127).contains(l)) {
                        let router = net6(o, l);
                        if !h.v6.contains(&router) {
                            h.v6.push(router);
                        }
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

/// Do what is `Pending`, then let bwrap start the app.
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
    match prepare(&p, pgid, &mut child) {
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

fn prepare(p: &Pending, pgid: libc::pid_t, child_out: &mut Option<libc::pid_t>) -> Result<(), String> {
    let for_net = |e: String| format!("options.network: {} (docs/troubleshooting.md, \"Network control\")", e);
    let Some(line) = read_status_line(p.status.as_raw_fd())? else {
        // bwrap says why, and the launcher takes its exit status
        return match &p.net {
            None => Ok(()),
            Some(_) => Err(for_net("bwrap exited before it reported the sandbox's pid".into())),
        };
    };
    let child = parse_child_pid(&line)
        .ok_or_else(|| format!("bwrap's status has no child pid: {}", String::from_utf8_lossy(&line)))?;
    *child_out = Some(child);
    // stopped (dropped) once the set-up is over, either way
    let _guard = Guard::start(pgid, child)?;
    places::check(child, &p.places)?;
    if let Some((mode, pasta)) = &p.net {
        connect(*mode, pasta, child).map_err(for_net)?;
    }
    // SAFETY: one byte from a valid buffer to our pipe.
    let n = unsafe { libc::write(p.block.as_raw_fd(), b"n".as_ptr() as *const libc::c_void, 1) };
    // without a reader bwrap has failed, as above
    if n != 1 && (p.net.is_some() || util::errno() != libc::EPIPE) {
        return Err(format!("releasing bwrap: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

/// Connect the sandbox of bwrap's child `child` to the outside.
fn connect(mode: Mode, pasta: &str, child: libc::pid_t) -> Result<(), String> {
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
    let (before, after) = rule_messages(mode, &host);
    let v6 = add_rules(&userns, &netns, &before)?;
    // the filter as well: pasta needs nothing it refuses. Without IPv6 rules
    // there is no IPv6, or pasta leaves it unconnected.
    add_filter(&userns, &netns, &filter_batches(mode, &host, v6 == V6::Ruled))?;
    // pasta closes inherited fds before it opens the paths, so the user
    // namespace is named through this process, which keeps the fd open
    // until pasta has finished its set-up and gone to the background
    // SAFETY: getpid has no preconditions.
    let userns_path = format!("/proc/{}/fd/{}", unsafe { libc::getpid() }, userns.as_raw_fd());
    let args = pasta_args(&userns_path, &netns_path, v6 == V6::Ipv4Only);
    crate::debug(&format!(
        "network {} ({:?}): {} {}",
        mode.name(),
        v6,
        pasta,
        args.iter().map(|a| util::quote(a)).collect::<Vec<_>>().join(" ")
    ));
    // pasta forks into the background; the launcher (a subreaper) inherits
    // it and leaves it a zombie once it quits, until the launcher exits
    let st = std::process::Command::new(pasta)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("{}: {}", pasta, e))?;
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

/// IPv4 and IPv6 destinations, each an address and a prefix length.
type Destinations = (Vec<([u8; 4], u8)>, Vec<([u8; 16], u8)>);

/// The destinations a mode refuses, for the routing rules and the packet
/// filter alike: under `no-lan` the fixed ranges and the on-link networks
/// of the host, in both modes the host's addresses and the resolver
/// addresses (but for DNS, which is exempt before them).
fn refused(mode: Mode, host: &Host) -> Destinations {
    let (mut v4, mut v6) = (Vec::new(), Vec::new());
    // pasta forwards more ports of the resolver addresses to the host's
    // resolver than 53 (853); the DNS exemptions come first, the rest is
    // refused. LAN4 and LAN6 hold both addresses.
    if mode == Mode::NoLoopback {
        v4.push((DNS4, 32));
        v6.push((DNS6, 128));
    }
    if mode == Mode::NoLan {
        v4.extend_from_slice(LAN4);
        v4.extend_from_slice(&host.nets4);
        v6.extend_from_slice(LAN6);
        v6.extend_from_slice(&host.nets6);
    }
    v4.extend(host.v4.iter().map(|a| (*a, 32)));
    v6.extend(host.v6.iter().map(|a| (*a, 128)));
    (v4, v6)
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
    let (r4, r6) = refused(mode, host);
    for (a, l) in &r4 {
        push(&mut v, libc::AF_INET, a, *l, FR_ACT_PROHIBIT, RULE_PREF_LAN, None);
    }
    for (a, l) in &r6 {
        push(&mut v, libc::AF_INET6, a, *l, FR_ACT_PROHIBIT, RULE_PREF_LAN, None);
    }
    (before, v)
}

// ---- netlink: nf_tables (linux/netfilter/nfnetlink.h, nf_tables.h) ----
// Numbers inside nf_tables attributes are big-endian; register contents are
// as the kernel holds them (addresses and ports big-endian, the interface
// index and one-byte values native).

const NFNL_SUBSYS_NFTABLES: u16 = 10;
const NFNL_MSG_BATCH_BEGIN: u16 = 16;
const NFNL_MSG_BATCH_END: u16 = 17;
const NFT_MSG_NEWTABLE: u16 = 0;
const NFT_MSG_NEWCHAIN: u16 = 3;
const NFT_MSG_NEWRULE: u16 = 6;
const NLM_F_APPEND: u16 = 0x800;
const NLA_F_NESTED: u16 = 0x8000;
const NF_INET_LOCAL_OUT: u32 = 3;
const NF_DROP: u32 = 0;
const NF_ACCEPT: u32 = 1;
const NFT_REG_VERDICT: u32 = 0;
const NFT_REG_1: u32 = 1;
const NFT_META_OIF: u32 = 5;
const NFT_META_L4PROTO: u32 = 16;
const NFT_PAYLOAD_NETWORK_HEADER: u32 = 1;
const NFT_PAYLOAD_TRANSPORT_HEADER: u32 = 2;
const NFT_CMP_EQ: u32 = 0;
/// The loopback device's index in every network namespace.
const LOOPBACK_IFINDEX: u32 = 1;
/// The ICMPv6 messages of neighbour discovery the kernel sends: router
/// solicitation, neighbour solicitation and advertisement.
const ND_TYPES: [u8; 3] = [133, 135, 136];

const FILTER_NAME: &[u8] = b"flatnix\0";
/// Rules per batch: a batch is one datagram and has to fit the socket's
/// send buffer (about 200 KiB by default), a rule takes some 300 bytes.
const RULES_PER_BATCH: usize = 64;

/// Destinations both modes drop on any interface but the loopback, on top
/// of `refused`: loopback addresses (a bound socket sends those to pasta as
/// well, which ignores them today), IPv4-mapped ones in an IPv6 header, and
/// the unspecified IPv6 address, which names the host's loopback where pasta
/// sends it on (an ICMPv6 echo; other sockets never put it on the wire).
const NEVER4: &[([u8; 4], u8)] = &[([127, 0, 0, 0], 8)];
const NEVER6: &[([u8; 16], u8)] = &[
    ([0; 16], 128),
    ([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], 128),
    ([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 0, 0], 96),
];

/// One request of an nf_tables batch: nlmsghdr, nfgenmsg, attributes.
fn nft_message(kind: u16, flags: u16, family: u8, res_id: u16, attrs: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(20 + attrs.len());
    m.extend_from_slice(&((20 + attrs.len()) as u32).to_ne_bytes());
    m.extend_from_slice(&kind.to_ne_bytes());
    m.extend_from_slice(&(NLM_F_REQUEST | flags).to_ne_bytes());
    m.extend_from_slice(&[0u8; 8]);
    m.extend_from_slice(&[family, 0]);
    m.extend_from_slice(&res_id.to_be_bytes());
    m.extend_from_slice(attrs);
    m
}

fn nested(out: &mut Vec<u8>, kind: u16, fill: impl FnOnce(&mut Vec<u8>)) {
    let mut inner = Vec::new();
    fill(&mut inner);
    attr(out, kind | NLA_F_NESTED, &inner);
}

fn attr_be32(out: &mut Vec<u8>, kind: u16, v: u32) {
    attr(out, kind, &v.to_be_bytes());
}

/// One expression of a rule (NFTA_LIST_ELEM: NFTA_EXPR_NAME, _DATA).
fn expr(out: &mut Vec<u8>, name: &str, fill: impl FnOnce(&mut Vec<u8>)) {
    nested(out, 1, |e| {
        let mut n = name.as_bytes().to_vec();
        n.push(0);
        attr(e, 1, &n);
        nested(e, 2, fill);
    });
}

fn load_meta(out: &mut Vec<u8>, key: u32) {
    expr(out, "meta", |d| {
        attr_be32(d, 1, NFT_REG_1);
        attr_be32(d, 2, key);
    });
}

fn load_payload(out: &mut Vec<u8>, base: u32, offset: u32, len: u32) {
    expr(out, "payload", |d| {
        attr_be32(d, 1, NFT_REG_1);
        attr_be32(d, 2, base);
        attr_be32(d, 3, offset);
        attr_be32(d, 4, len);
    });
}

/// Go on with the rule only if the register holds `want`.
fn equals(out: &mut Vec<u8>, want: &[u8]) {
    expr(out, "cmp", |d| {
        attr_be32(d, 1, NFT_REG_1);
        attr_be32(d, 2, NFT_CMP_EQ);
        nested(d, 3, |v| attr(v, 1, want));
    });
}

fn verdict(out: &mut Vec<u8>, code: u32) {
    expr(out, "immediate", |d| {
        attr_be32(d, 1, NFT_REG_VERDICT);
        nested(d, 2, |v| nested(v, 2, |c| attr_be32(c, 1, code)));
    });
}

/// Match the packet's destination address against `dst`/`len`: the bytes
/// the prefix covers, the last one masked if it covers it partly.
fn match_dst(out: &mut Vec<u8>, dst: &[u8], len: u8) {
    let n = len.div_ceil(8) as usize;
    let offset = if dst.len() == 4 { 16 } else { 24 };
    load_payload(out, NFT_PAYLOAD_NETWORK_HEADER, offset, n as u32);
    if len % 8 != 0 {
        let mut mask = vec![0xffu8; n];
        mask[n - 1] = 0xff << (8 - len % 8);
        expr(out, "bitwise", |d| {
            attr_be32(d, 1, NFT_REG_1);
            attr_be32(d, 2, NFT_REG_1);
            attr_be32(d, 3, n as u32);
            nested(d, 4, |v| attr(v, 1, &mask));
            nested(d, 5, |v| attr(v, 1, &vec![0u8; n]));
        });
    }
    equals(out, &dst[..n]);
}

/// The expressions of each rule of one family's chain, in order. What stays
/// on the loopback device (the namespace's own addresses) passes, then DNS
/// to the resolver address, then neighbour discovery, without which IPv6
/// has no gateway (the app cannot send it: its ICMPv6 sockets take echo
/// requests only). The refused destinations are dropped, all else passes.
fn filter_rules<const N: usize>(dns: &[u8; N], drop: &[([u8; N], u8)]) -> Vec<Vec<u8>> {
    let rule = |fill: &dyn Fn(&mut Vec<u8>), code: u32| {
        let mut e = Vec::new();
        fill(&mut e);
        verdict(&mut e, code);
        e
    };
    let mut v = vec![rule(
        &|e| {
            load_meta(e, NFT_META_OIF);
            equals(e, &LOOPBACK_IFINDEX.to_ne_bytes());
        },
        NF_ACCEPT,
    )];
    for proto in [libc::IPPROTO_UDP as u8, libc::IPPROTO_TCP as u8] {
        v.push(rule(
            &|e| {
                match_dst(e, dns, 8 * N as u8);
                // the protocol field of the IP header itself: with IPv6
                // extension headers in between, pasta may read other ports
                // than the filter does
                load_payload(e, NFT_PAYLOAD_NETWORK_HEADER, if N == 4 { 9 } else { 6 }, 1);
                equals(e, &[proto]);
                load_payload(e, NFT_PAYLOAD_TRANSPORT_HEADER, 2, 2);
                equals(e, &53u16.to_be_bytes());
            },
            NF_ACCEPT,
        ));
    }
    if N == 16 {
        for t in ND_TYPES {
            v.push(rule(
                &|e| {
                    load_meta(e, NFT_META_L4PROTO);
                    equals(e, &[libc::IPPROTO_ICMPV6 as u8]);
                    load_payload(e, NFT_PAYLOAD_TRANSPORT_HEADER, 0, 1);
                    equals(e, &[t]);
                },
                NF_ACCEPT,
            ));
        }
    }
    for (a, l) in drop {
        v.push(rule(&|e| match_dst(e, a, *l), NF_DROP));
    }
    v
}

/// A batch of nf_tables requests (one datagram, applied whole or not at
/// all) and the number of requests in it, each of which is acknowledged.
pub struct Batch {
    bytes: Vec<u8>,
    acks: usize,
}

impl Batch {
    fn new(requests: &[Vec<u8>]) -> Batch {
        let mark = |kind| nft_message(kind, 0, 0, NFNL_SUBSYS_NFTABLES, &[]);
        let mut bytes = mark(NFNL_MSG_BATCH_BEGIN);
        bytes.extend(requests.iter().flatten());
        bytes.extend(mark(NFNL_MSG_BATCH_END));
        Batch {
            bytes,
            acks: requests.len(),
        }
    }
}

/// The packet filter of a private namespace: for IPv4, and with `v6` for
/// IPv6, a table with one chain on the output hook that drops what the
/// mode refuses (`refused`), also from sockets the routing rules do not
/// stop (see the top of this file).
pub fn filter_batches(mode: Mode, host: &Host, v6: bool) -> Vec<Batch> {
    let (mut r4, mut r6) = refused(mode, host);
    r4.extend_from_slice(NEVER4);
    r6.extend_from_slice(NEVER6);
    let mut families = vec![(libc::AF_INET as u8, filter_rules(&DNS4, &r4))];
    if v6 {
        families.push((libc::AF_INET6 as u8, filter_rules(&DNS6, &r6)));
    }
    let mut out = Vec::new();
    // the address families' numbers are nf_tables' NFPROTO_IPV4 and _IPV6
    for (family, rules) in families {
        let request = |msg: u16, flags: u16, attrs: &[u8]| {
            nft_message(
                NFNL_SUBSYS_NFTABLES << 8 | msg,
                NLM_F_ACK | NLM_F_CREATE | flags,
                family,
                0,
                attrs,
            )
        };
        let mut table = Vec::new();
        attr(&mut table, 1, FILTER_NAME);
        let mut chain = Vec::new();
        attr(&mut chain, 1, FILTER_NAME);
        attr(&mut chain, 3, FILTER_NAME);
        nested(&mut chain, 4, |h| {
            attr_be32(h, 1, NF_INET_LOCAL_OUT);
            attr_be32(h, 2, 0);
        });
        attr_be32(&mut chain, 5, NF_ACCEPT);
        attr(&mut chain, 7, b"filter\0");
        let mut requests = vec![
            request(NFT_MSG_NEWTABLE, NLM_F_EXCL, &table),
            request(NFT_MSG_NEWCHAIN, NLM_F_EXCL, &chain),
        ];
        for r in rules {
            let mut a = Vec::new();
            attr(&mut a, 1, FILTER_NAME);
            attr(&mut a, 2, FILTER_NAME);
            attr(&mut a, 4 | NLA_F_NESTED, &r);
            requests.push(request(NFT_MSG_NEWRULE, NLM_F_APPEND, &a));
        }
        out.extend(requests.chunks(RULES_PER_BATCH).map(Batch::new));
    }
    out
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

/// Send the batches on a NETLINK_NETFILTER socket of the current network
/// namespace. Ok only if the kernel acknowledged every request: a batch it
/// refuses, or fails to commit, is answered with an error first. Err: the
/// errno. Only syscalls, as `send_rules`.
fn send_filter(batches: &[Batch], buf: &mut [u8]) -> Result<(), i32> {
    // SAFETY: plain syscalls on valid buffers.
    unsafe {
        let s = libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_NETFILTER,
        );
        if s < 0 {
            return Err(*libc::__errno_location());
        }
        for b in batches {
            if libc::send(s, b.bytes.as_ptr() as *const libc::c_void, b.bytes.len(), 0) != b.bytes.len() as isize {
                let e = *libc::__errno_location();
                libc::close(s);
                return Err(e);
            }
            for _ in 0..b.acks {
                // the kernel has queued every answer before send returns: a
                // missing one is an error, not a wait
                let n = libc::recv(s, buf.as_mut_ptr() as *mut libc::c_void, buf.len(), libc::MSG_DONTWAIT);
                let err = if n < 20 || u16::from_ne_bytes([buf[4], buf[5]]) != NLMSG_ERROR {
                    libc::EPROTO
                } else {
                    -i32::from_ne_bytes([buf[16], buf[17], buf[18], buf[19]])
                };
                if err != 0 {
                    libc::close(s);
                    return Err(err);
                }
            }
        }
        libc::close(s);
    }
    Ok(())
}

/// Exit statuses of `in_namespace`'s child besides 0: below `EXIT_UNNAMED`
/// an errno (Linux's end at 133), then that for a larger one, which the
/// status cannot hold, and the child's own codes.
const EXIT_UNNAMED: i32 = 199;
const EXIT_NO_USERNS: i32 = 200;
const EXIT_NO_NETNS: i32 = 201;
const EXIT_V6_ABSENT: i32 = 202;
const EXIT_V6_IPV4_ONLY: i32 = 203;

/// The exit status that reports an errno.
fn errno_exit(e: i32) -> i32 {
    if (1..EXIT_UNNAMED).contains(&e) {
        e
    } else {
        EXIT_UNNAMED
    }
}

/// What the exit status of `in_namespace`'s child says.
fn child_exit(code: i32) -> Result<i32, String> {
    match code {
        EXIT_NO_USERNS => Err("joining the sandbox's user namespace failed".to_string()),
        EXIT_NO_NETNS => Err("joining the sandbox's network namespace failed".to_string()),
        EXIT_UNNAMED => Err("the kernel gave an error without a name".to_string()),
        1..EXIT_UNNAMED => Err(std::io::Error::from_raw_os_error(code).to_string()),
        c => Ok(c),
    }
}

/// Run `f` in the sandbox's namespace, from a child that joins its owning
/// user namespace and then the network namespace. `f` may only make
/// syscalls on memory prepared before. It returns the child's exit status:
/// 0 or a code of its own (returned), or `errno_exit` (an error).
fn in_namespace(userns: &OwnedFd, netns: &OwnedFd, f: impl FnOnce() -> i32) -> Result<i32, String> {
    let (u, n) = (userns.as_raw_fd(), netns.as_raw_fd());
    // SAFETY: the child only makes syscalls on memory prepared before, then
    // _exits.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!("fork: {}", std::io::Error::last_os_error()));
    }
    if pid == 0 {
        // SAFETY: see above.
        unsafe {
            if libc::setns(u, libc::CLONE_NEWUSER) != 0 {
                libc::_exit(EXIT_NO_USERNS);
            }
            if libc::setns(n, libc::CLONE_NEWNET) != 0 {
                libc::_exit(EXIT_NO_NETNS);
            }
            libc::_exit(f());
        }
    }
    let mut st = 0;
    loop {
        // SAFETY: plain syscall on our child.
        let r = unsafe { libc::waitpid(pid, &mut st, 0) };
        if r < 0 && util::errno() == libc::EINTR {
            continue;
        }
        if r != pid {
            return Err(format!("waitpid: {}", std::io::Error::last_os_error()));
        }
        break;
    }
    if libc::WIFEXITED(st) {
        child_exit(libc::WEXITSTATUS(st))
    } else {
        Err(format!("status {:#x}", st))
    }
}

/// Add the routing rules in the sandbox's namespace.
fn add_rules(userns: &OwnedFd, netns: &OwnedFd, msgs: &[(i32, Vec<u8>)]) -> Result<V6, String> {
    let mut buf = vec![0u8; 8192];
    let r = in_namespace(userns, netns, || match send_rules(msgs, &mut buf) {
        Ok(refused) => match v6_plan(refused, refused && has_ipv6()) {
            V6::Ruled => 0,
            V6::Absent => EXIT_V6_ABSENT,
            V6::Ipv4Only => EXIT_V6_IPV4_ONLY,
        },
        Err(e) => errno_exit(e),
    });
    match r {
        Ok(0) => Ok(V6::Ruled),
        Ok(EXIT_V6_ABSENT) => Ok(V6::Absent),
        Ok(EXIT_V6_IPV4_ONLY) => Ok(V6::Ipv4Only),
        Ok(c) => Err(format!("adding the routing rules failed: status {}", c)),
        Err(e) => Err(format!("adding the routing rules failed: {}", e)),
    }
}

/// Add the packet filter in the sandbox's namespace. There is no fallback:
/// without it the routing rules alone would not hold.
fn add_filter(userns: &OwnedFd, netns: &OwnedFd, batches: &[Batch]) -> Result<(), String> {
    let mut buf = vec![0u8; 8192];
    let r = in_namespace(userns, netns, || match send_filter(batches, &mut buf) {
        Ok(()) => 0,
        Err(e) => errno_exit(e),
    });
    match r {
        Ok(0) => Ok(()),
        Ok(c) => Err(format!("status {}", c)),
        Err(e) => Err(e),
    }
    .map_err(|e| {
        format!(
            "adding the packet filter failed: {}. Both modes need nf_tables in the kernel",
            e
        )
    })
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

    /// The helper's errors name the errno the kernel gave, also above 99.
    #[test]
    fn helper_errors_name_the_errno() {
        for e in [libc::EPERM, libc::EOPNOTSUPP, libc::ENOBUFS, libc::ETIMEDOUT] {
            let want = std::io::Error::from_raw_os_error(e).to_string();
            assert_eq!(child_exit(errno_exit(e)), Err(want), "{}", e);
        }
        // the kernel's own ENOTSUPP does not fit an exit status, and no
        // error is ever a success
        for e in [524, 256, 199, 200, 203, 0, -1] {
            assert_eq!(errno_exit(e), EXIT_UNNAMED, "{}", e);
        }
        assert!(child_exit(EXIT_UNNAMED).is_err());
        assert!(child_exit(EXIT_NO_USERNS).is_err() && child_exit(EXIT_NO_NETNS).is_err());
        for c in [0, EXIT_V6_ABSENT, EXIT_V6_IPV4_ONLY] {
            assert_eq!(child_exit(c), Ok(c));
        }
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
        // no-loopback: only the resolver and the host's addresses
        let (_, nl) = rule_messages(Mode::NoLoopback, &host);
        let dst: Vec<_> = nl
            .iter()
            .map(|(f, m)| (*f, m[17], m[32..32 + m[17] as usize / 8].to_vec()))
            .collect();
        assert_eq!(
            dst,
            [
                (libc::AF_INET, 32, DNS4.to_vec()),
                (libc::AF_INET, 32, h4[0].to_vec()),
                (libc::AF_INET6, 128, DNS6.to_vec()),
                (libc::AF_INET6, 128, h6[0].to_vec()),
            ]
        );
        assert_eq!(rule_messages(Mode::NoLoopback, &Host::default()).1.len(), 2);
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
        // six addresses, and the subnet-router anycast address of each
        // prefix but the /128
        let mut want: Vec<_> = [
            "2001:db8:1:2:aaaa::5",
            "2001:db8:1:2::",
            "2001:db8:1:2::6",
            "2001:db8:ffff::1",
            "2a00::1",
            "2a00::",
            "fe80::1",
            "fe80::",
            "fd00::1",
            "fd00::",
        ]
        .iter()
        .map(|s| v6(s))
        .collect();
        let mut got = h.v6.clone();
        want.sort();
        got.sort();
        assert_eq!(got, want);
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
        assert_eq!(nl.len(), 2 + h.v4.len() + h.v6.len());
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

    /// The attributes of a netlink message or nest: (type without the
    /// nested flag, payload).
    fn attrs(mut b: &[u8]) -> Vec<(u16, &[u8])> {
        let mut v = Vec::new();
        while !b.is_empty() {
            let len = u16::from_ne_bytes([b[0], b[1]]) as usize;
            v.push((u16::from_ne_bytes([b[2], b[3]]) & !NLA_F_NESTED, &b[4..len]));
            b = &b[len.next_multiple_of(4).min(b.len())..];
        }
        v
    }

    fn get<'a>(a: &[(u16, &'a [u8])], kind: u16) -> &'a [u8] {
        a.iter().find(|(k, _)| *k == kind).expect("attribute").1
    }

    fn be32(b: &[u8]) -> u32 {
        u32::from_be_bytes(b.try_into().unwrap())
    }

    /// The requests of the batches: (type, flags, family, attributes).
    /// Checks each batch's frame and its number of acknowledgements.
    fn requests(batches: &[Batch]) -> Vec<(u16, u16, u8, &[u8])> {
        let mut v = Vec::new();
        for b in batches {
            let mut rest = &b.bytes[..];
            let mut in_batch = Vec::new();
            while !rest.is_empty() {
                let len = u32::from_ne_bytes(rest[..4].try_into().unwrap()) as usize;
                let m = &rest[..len];
                in_batch.push((
                    u16::from_ne_bytes([m[4], m[5]]),
                    u16::from_ne_bytes([m[6], m[7]]),
                    m[16],
                    &m[20..],
                ));
                // nfgenmsg: the marks name the subsystem, big-endian
                assert_eq!(m[18..20], if m[4] >= 16 && m[5] == 0 { [0, 10] } else { [0, 0] });
                assert_eq!(len % 4, 0);
                rest = &rest[len..];
            }
            assert_eq!(in_batch.first().unwrap().0, NFNL_MSG_BATCH_BEGIN);
            assert_eq!(in_batch.last().unwrap().0, NFNL_MSG_BATCH_END);
            let inner = &in_batch[1..in_batch.len() - 1];
            assert!(inner.iter().all(|r| r.1 & NLM_F_ACK != 0));
            assert_eq!(inner.len(), b.acks);
            v.extend_from_slice(inner);
        }
        v
    }

    /// A packet as the output hook sees it.
    #[derive(Clone, Copy)]
    struct Packet {
        dst: std::net::IpAddr,
        proto: i32,
        /// The start of the transport header (ports, or ICMP type).
        transport: [u8; 4],
        /// An IPv6 routing header before the transport header.
        extended: bool,
        oif: u32,
    }

    fn packet(dst: &str, proto: i32, port: u16, oif: u32) -> Packet {
        let p = port.to_be_bytes();
        Packet {
            dst: dst.parse().unwrap(),
            proto,
            transport: [0x80, 0x01, p[0], p[1]],
            extended: false,
            oif,
        }
    }

    /// Whether the filter lets the packet pass, by running the rules'
    /// expressions as the kernel does.
    fn passes(batches: &[Batch], p: Packet) -> bool {
        let (family, offset, dst) = match p.dst {
            std::net::IpAddr::V4(a) => (libc::AF_INET as u8, 16, a.octets().to_vec()),
            std::net::IpAddr::V6(a) => (libc::AF_INET6 as u8, 24, a.octets().to_vec()),
        };
        let mut header = vec![0u8; offset];
        header[if offset == 16 { 9 } else { 6 }] = if p.extended { 43 } else { p.proto as u8 };
        header.extend(dst);
        'rules: for (kind, _, fam, body) in requests(batches) {
            if kind != NFNL_SUBSYS_NFTABLES << 8 | NFT_MSG_NEWRULE || fam != family {
                continue;
            }
            let mut reg: Vec<u8> = Vec::new();
            for (_, e) in attrs(get(&attrs(body), 4)) {
                let e = attrs(e);
                let d = attrs(get(&e, 2));
                match get(&e, 1) {
                    b"meta\0" => {
                        reg = match be32(get(&d, 2)) {
                            NFT_META_OIF => p.oif.to_ne_bytes().to_vec(),
                            NFT_META_L4PROTO => vec![p.proto as u8],
                            k => panic!("meta key {}", k),
                        }
                    }
                    b"payload\0" => {
                        let from = match be32(get(&d, 2)) {
                            NFT_PAYLOAD_NETWORK_HEADER => &header[..],
                            NFT_PAYLOAD_TRANSPORT_HEADER => &p.transport[..],
                            b => panic!("payload base {}", b),
                        };
                        let (o, l) = (be32(get(&d, 3)) as usize, be32(get(&d, 4)) as usize);
                        reg = from[o..o + l].to_vec();
                    }
                    b"bitwise\0" => {
                        let mask = get(&attrs(get(&d, 4)), 1);
                        assert_eq!((mask.len(), be32(get(&d, 3)) as usize), (reg.len(), reg.len()));
                        reg.iter_mut().zip(mask).for_each(|(r, m)| *r &= m);
                    }
                    b"cmp\0" => {
                        assert_eq!(be32(get(&d, 2)), NFT_CMP_EQ);
                        let want = get(&attrs(get(&d, 3)), 1);
                        assert_eq!(want.len(), reg.len());
                        if reg != want {
                            continue 'rules;
                        }
                    }
                    b"immediate\0" => {
                        assert_eq!(be32(get(&d, 1)), NFT_REG_VERDICT);
                        let v = attrs(get(&attrs(get(&d, 2)), 2));
                        return be32(get(&v, 1)) == NF_ACCEPT;
                    }
                    n => panic!("expression {:?}", n),
                }
            }
        }
        true
    }

    fn test_host() -> Host {
        let a = |s: &str, l: u8| (s.parse::<std::net::IpAddr>().unwrap(), Some(l));
        Host::from_addrs(&[
            a("192.168.1.20", 24),
            a("198.51.100.77", 24),
            a("2001:db8:1:2::5", 64),
            a("2001:db8:ffff::1", 128),
        ])
    }

    /// The packet filter refuses by itself, without the routing rules, every
    /// destination a mode refuses, for every protocol, and lets the rest
    /// pass: DNS to the resolver addresses, neighbour discovery, the
    /// namespace's own addresses and the internet.
    #[test]
    fn filter_verdicts() {
        let (udp, tcp, icmp6) = (libc::IPPROTO_UDP, libc::IPPROTO_TCP, libc::IPPROTO_ICMPV6);
        let host = test_host();
        let lan = filter_batches(Mode::NoLan, &host, true);
        let nolo = filter_batches(Mode::NoLoopback, &host, true);
        // the LAN, multicast and broadcast included: no-lan only
        for a in [
            "10.0.0.1",
            "10.255.255.255",
            "100.64.0.1",
            "100.127.255.255",
            "169.254.1.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "224.0.0.251",
            "239.255.255.250",
            "255.255.255.255",
            "198.51.100.9",
            "fd12::1",
            "fc00::1",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "ff02::fb",
            "2001:db8:1:2:3::4",
        ] {
            for proto in [udp, tcp, icmp6, libc::IPPROTO_ICMP, libc::IPPROTO_SCTP] {
                assert!(!passes(&lan, packet(a, proto, 53, 2)), "no-lan: {} {}", a, proto);
                assert!(passes(&nolo, packet(a, proto, 53, 2)), "no-loopback: {} {}", a, proto);
            }
        }
        for (mode, f) in [("no-lan", &lan), ("no-loopback", &nolo)] {
            // the host's addresses and loopback addresses, in both modes
            for a in [
                "192.168.1.20",
                "198.51.100.77",
                "2001:db8:1:2::5",
                "2001:db8:ffff::1",
                "127.0.0.1",
                "127.0.0.53",
                "::1",
                "::",
                "::ffff:127.0.0.1",
                "::ffff:192.168.1.1",
            ] {
                assert!(!passes(f, packet(a, tcp, 443, 2)), "{}: {}", mode, a);
                assert!(!passes(f, packet(a, udp, 53, 2)), "{}: {}", mode, a);
                // ... unless they stay in the namespace
                assert!(passes(f, packet(a, tcp, 443, 1)), "{}: {} on lo", mode, a);
            }
            for a in [
                "1.1.1.1",
                "9.255.255.255",
                "11.0.0.1",
                "100.63.255.255",
                "100.128.0.1",
                "172.15.255.255",
                "172.32.0.1",
                "192.169.0.1",
                "198.51.101.1",
                "223.255.255.255",
                "240.0.0.1",
                "2a00::1",
                "2001:db8:1:3::1",
                "2001:db8:ffff::2",
            ] {
                assert!(passes(f, packet(a, tcp, 443, 2)), "{}: {}", mode, a);
                assert!(passes(f, packet(a, udp, 443, 2)), "{}: {}", mode, a);
            }
            for a in ["169.254.0.53", "fd00:f1a7::53"] {
                for proto in [udp, tcp] {
                    assert!(passes(f, packet(a, proto, 53, 2)), "{}: DNS to {}", mode, a);
                }
            }
            // neighbour discovery: multicast and link-local destinations
            for t in ND_TYPES {
                for a in ["ff02::1:ff00:1", "fe80::1", "ff02::2"] {
                    let mut p = packet(a, icmp6, 0, 2);
                    p.transport[0] = t;
                    assert!(passes(f, p), "{}: ICMPv6 {} to {}", mode, t, a);
                    // by protocol as well, not by the first byte alone
                    p.proto = udp;
                    assert_eq!(passes(f, p), mode == "no-loopback");
                }
            }
        }
        // the exemption is port 53 over UDP and TCP, to the exact address,
        // and no extension header in between
        for f in [&lan, &nolo] {
            for a in ["169.254.0.53", "fd00:f1a7::53"] {
                assert!(!passes(f, packet(a, udp, 80, 2)));
                assert!(!passes(f, packet(a, udp, 853, 2)));
                assert!(!passes(f, packet(a, tcp, 853, 2)));
                assert!(!passes(f, packet(a, icmp6, 53, 2)));
            }
            let mut p = packet("fd00:f1a7::53", udp, 53, 2);
            p.extended = true;
            assert!(!passes(f, p));
            // the host's subnet-router anycast address
            assert!(!passes(f, packet("2001:db8:1:2::", udp, 9000, 2)));
        }
        assert!(!passes(&lan, packet("169.254.0.54", udp, 53, 2)));
        assert!(!passes(&lan, packet("fd00:f1a7::54", udp, 53, 2)));
    }

    /// The tables and chains, and the split into batches that fit a socket's
    /// send buffer: no rule is lost for a host with many addresses.
    #[test]
    fn filter_batch_layout() {
        let mut host = test_host();
        host.v4 = (0..1000u32).map(|i| (0x0b00_0000 + i).to_be_bytes()).collect();
        for v6 in [false, true] {
            let b = filter_batches(Mode::NoLan, &host, v6);
            assert!(b.iter().all(|b| b.bytes.len() < 64 * 1024 && b.acks <= RULES_PER_BATCH));
            let r = requests(&b);
            let mut families = vec![libc::AF_INET as u8];
            if v6 {
                families.push(libc::AF_INET6 as u8);
            }
            for f in [libc::AF_INET as u8, libc::AF_INET6 as u8] {
                let of: Vec<_> = r.iter().filter(|r| r.2 == f).collect();
                if !families.contains(&f) {
                    assert!(of.is_empty());
                    continue;
                }
                let sub = NFNL_SUBSYS_NFTABLES << 8;
                assert_eq!((of[0].0, of[1].0), (sub | NFT_MSG_NEWTABLE, sub | NFT_MSG_NEWCHAIN));
                assert!(of[2..].iter().all(|r| r.0 == sub | NFT_MSG_NEWRULE));
                assert!(of[2..].iter().all(|r| r.1 & NLM_F_APPEND != 0));
                let chain = attrs(of[1].3);
                let hook = attrs(get(&chain, 4));
                assert_eq!(be32(get(&hook, 1)), NF_INET_LOCAL_OUT);
                assert_eq!(get(&chain, 7), b"filter\0");
                assert_eq!(be32(get(&chain, 5)), NF_ACCEPT);
            }
            let last = u32::from_be_bytes(host.v4[999]);
            let last = std::net::Ipv4Addr::from(last).to_string();
            assert!(!passes(&b, packet(&last, libc::IPPROTO_TCP, 80, 2)));
            assert!(passes(&b, packet("11.0.3.232", libc::IPPROTO_TCP, 80, 2)));
        }
    }

    /// The filter in a real network namespace, against sockets the routing
    /// rules do not stop: bound to an interface (SO_BINDTODEVICE), with the
    /// interface named per packet (IP_PKTINFO), and to multicast with a
    /// bound source address. Each reaches the interface with the routing
    /// rules alone (the control) and gets EPERM with the filter. A user
    /// namespace nested in it cannot remove the filter, and a batch the
    /// kernel does not take is an error. The interface is a dummy one:
    /// nothing leaves the namespace.
    #[test]
    fn filter_stops_sockets_bound_to_the_interface() {
        // `ip link add d0 up type dummy` (RTM_NEWLINK; ifinfomsg with
        // IFF_UP; IFLA_IFNAME, IFLA_LINKINFO), `ip addr add 192.0.2.1/24`
        // on it (RTM_NEWADDR), prepared before the fork
        let request = |kind: u16, body: &[u8]| {
            let mut m = ((16 + body.len()) as u32).to_ne_bytes().to_vec();
            m.extend_from_slice(&kind.to_ne_bytes());
            m.extend_from_slice(&(NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_EXCL).to_ne_bytes());
            m.extend_from_slice(&[0u8; 8]);
            m.extend_from_slice(body);
            (libc::AF_INET, m)
        };
        const IFINDEX: u32 = 7;
        let mut link = vec![0u8; 4];
        link.extend_from_slice(&IFINDEX.to_ne_bytes());
        link.extend_from_slice(&1u32.to_ne_bytes());
        link.extend_from_slice(&1u32.to_ne_bytes());
        attr(&mut link, 3, b"d0\0");
        nested(&mut link, 18, |l| attr(l, 1, b"dummy\0"));
        let mut addr = vec![libc::AF_INET as u8, 24, 0, 0];
        addr.extend_from_slice(&IFINDEX.to_ne_bytes());
        attr(&mut addr, 2, &[192, 0, 2, 1]);
        attr(&mut addr, 1, &[192, 0, 2, 1]);
        let interface = [request(16, &link), request(20, &addr)];
        let host = Host {
            v4: vec![[203, 0, 113, 7]],
            ..Host::default()
        };
        let (before, after) = rule_messages(Mode::NoLan, &host);
        let filter = filter_batches(Mode::NoLan, &host, true);
        let filter4 = filter_batches(Mode::NoLan, &host, false);
        // refused for a chain that does not exist
        let mut bad = Vec::new();
        attr(&mut bad, 1, FILTER_NAME);
        attr(&mut bad, 2, b"nonesuch\0");
        let sub = NFNL_SUBSYS_NFTABLES << 8;
        let bad = [Batch::new(&[nft_message(
            sub | NFT_MSG_NEWRULE,
            NLM_F_ACK | NLM_F_CREATE | NLM_F_APPEND,
            libc::AF_INET as u8,
            0,
            &bad,
        )])];
        // `nft delete table ip flatnix` (NFT_MSG_DELTABLE)
        let mut table = Vec::new();
        attr(&mut table, 1, FILTER_NAME);
        let delete = [libc::AF_INET, libc::AF_INET6]
            .map(|f| [Batch::new(&[nft_message(sub | 2, NLM_F_ACK, f as u8, 0, &table)])]);
        let mut buf = vec![0u8; 8192];
        // SAFETY: the child only makes syscalls on memory prepared above and
        // _exits.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            unsafe {
                if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0 {
                    libc::_exit(77);
                }
                match send_rules(&interface, &mut buf) {
                    Ok(_) => {}
                    Err(libc::EPERM | libc::EACCES) => libc::_exit(78),
                    // no dummy driver
                    Err(libc::EOPNOTSUPP) => libc::_exit(79),
                    Err(_) => libc::_exit(2),
                }
                if send_rules(&before, &mut buf).is_err() || send_rules(&after, &mut buf).is_err() {
                    libc::_exit(3);
                }
                #[derive(Clone, Copy, PartialEq)]
                enum How {
                    Plain,
                    Device,
                    PktInfo,
                    Source,
                }
                let sockaddr = |a: [u8; 4], port: u16| libc::sockaddr_in {
                    sin_family: libc::AF_INET as u16,
                    sin_port: port.to_be(),
                    sin_addr: libc::in_addr {
                        s_addr: u32::from_ne_bytes(a),
                    },
                    sin_zero: [0; 8],
                };
                let send = |how: How, a: [u8; 4], port: u16| -> i32 {
                    let s = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
                    let len = std::mem::size_of::<libc::sockaddr_in>() as u32;
                    if how == How::Device {
                        let name = b"d0\0";
                        let r = libc::setsockopt(
                            s,
                            libc::SOL_SOCKET,
                            libc::SO_BINDTODEVICE,
                            name.as_ptr() as *const libc::c_void,
                            3,
                        );
                        if r != 0 {
                            return -1;
                        }
                    }
                    if how == How::Source {
                        let own = sockaddr([192, 0, 2, 1], 0);
                        if libc::bind(s, &own as *const _ as *const libc::sockaddr, len) != 0 {
                            return -1;
                        }
                    }
                    let mut to = sockaddr(a, port);
                    let mut iov = libc::iovec {
                        iov_base: b"x".as_ptr() as *mut libc::c_void,
                        iov_len: 1,
                    };
                    // cmsghdr and in_pktinfo, aligned
                    let mut control = [0u64; 4];
                    let mut m: libc::msghdr = std::mem::zeroed();
                    m.msg_name = &mut to as *mut _ as *mut libc::c_void;
                    m.msg_namelen = len;
                    m.msg_iov = &mut iov;
                    m.msg_iovlen = 1;
                    if how == How::PktInfo {
                        let size = std::mem::size_of::<libc::in_pktinfo>() as u32;
                        m.msg_control = control.as_mut_ptr() as *mut libc::c_void;
                        m.msg_controllen = libc::CMSG_SPACE(size) as _;
                        let c = libc::CMSG_FIRSTHDR(&m);
                        (*c).cmsg_level = libc::IPPROTO_IP;
                        (*c).cmsg_type = libc::IP_PKTINFO;
                        (*c).cmsg_len = libc::CMSG_LEN(size) as _;
                        (*(libc::CMSG_DATA(c) as *mut libc::in_pktinfo)).ipi_ifindex = IFINDEX as _;
                    }
                    let r = libc::sendmsg(s, &m, 0);
                    let e = if r == 1 { 0 } else { *libc::__errno_location() };
                    libc::close(s);
                    e
                };
                let lan = [
                    (How::Device, [192, 168, 1, 1]),
                    (How::PktInfo, [192, 168, 1, 1]),
                    (How::Device, [203, 0, 113, 7]),
                    (How::PktInfo, [203, 0, 113, 7]),
                    (How::Source, [224, 0, 0, 251]),
                    (How::Device, [239, 255, 255, 250]),
                ];
                // mDNS over IPv6 (ff02::fb), which no routing rule stops: the
                // interface's own multicast route comes first
                let send6 = || -> i32 {
                    let s = libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0);
                    let mut to: libc::sockaddr_in6 = std::mem::zeroed();
                    to.sin6_family = libc::AF_INET6 as u16;
                    to.sin6_port = 5353u16.to_be();
                    to.sin6_addr.s6_addr = [0xff, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xfb];
                    to.sin6_scope_id = IFINDEX;
                    let r = libc::sendto(
                        s,
                        b"x".as_ptr() as *const libc::c_void,
                        1,
                        0,
                        &to as *const _ as *const libc::sockaddr,
                        std::mem::size_of::<libc::sockaddr_in6>() as u32,
                    );
                    let e = if r == 1 { 0 } else { *libc::__errno_location() };
                    libc::close(s);
                    e
                };
                let v6 = has_ipv6();
                if v6 {
                    // the interface gets its link-local address in the
                    // background; without one there is no source address
                    let mut tries = 0;
                    while send6() != 0 {
                        tries += 1;
                        if tries > 500 {
                            libc::_exit(14);
                        }
                        libc::usleep(10_000);
                    }
                }
                let filter = if v6 { &filter } else { &filter4 };
                // the control: the routing rules hold only for a plain socket
                if send(How::Plain, [192, 168, 1, 1], 9) != libc::EACCES {
                    libc::_exit(4);
                }
                if lan.iter().any(|(how, a)| send(*how, *a, 9) != 0) {
                    libc::_exit(5);
                }
                if send_filter(filter, &mut buf).is_err() {
                    libc::_exit(6);
                }
                if v6 && send6() != libc::EPERM {
                    libc::_exit(15);
                }
                if lan.iter().any(|(how, a)| send(*how, *a, 9) != libc::EPERM) {
                    libc::_exit(7);
                }
                if send(How::Plain, [192, 168, 1, 1], 9) != libc::EACCES {
                    libc::_exit(8);
                }
                // DNS and the internet still pass
                if send(How::Device, DNS4, 53) != 0 || send(How::Device, DNS4, 80) != libc::EPERM {
                    libc::_exit(9);
                }
                if send(How::Device, [1, 1, 1, 1], 443) != 0 {
                    libc::_exit(10);
                }
                // adding it twice, or to a chain that is not there, fails
                if send_filter(filter, &mut buf) != Err(libc::EEXIST) || send_filter(&bad, &mut buf).is_ok() {
                    libc::_exit(11);
                }
                // all capabilities in a nested user namespace give none here
                if libc::unshare(libc::CLONE_NEWUSER) == 0 {
                    if delete.iter().any(|d| send_filter(d, &mut buf) != Err(libc::EPERM)) {
                        libc::_exit(12);
                    }
                    if send(How::Device, [192, 168, 1, 1], 9) != libc::EPERM {
                        libc::_exit(13);
                    }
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
            79 => crate::test_skip("no dummy network driver"),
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
                    places: Vec::new(),
                    net: Some((mode, pasta.into())),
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
                    places: Vec::new(),
                    net: Some((mode, pasta.clone())),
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
