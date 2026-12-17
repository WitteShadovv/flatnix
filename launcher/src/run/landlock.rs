// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Landlock IPC scoping (docs/wayland-only.md 3). Stricter than Flatpak.
//!
//! Before it execs bwrap, the launcher's child restricts itself with a
//! Landlock ruleset that handles no filesystem or network access right and
//! only the scopes of ABI 6 (Linux 6.12, Documentation/userspace-api/
//! landlock.rst):
//!
//! * LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET: connecting (or sending an
//!   unconnected datagram) to an abstract unix socket is only allowed when a
//!   process of the same or a nested domain created it. With
//!   `--share=network` the sandbox shares the host's network namespace and
//!   with it every abstract socket on the host (the X server's
//!   `@/tmp/.X11-unix/X0`, legacy abstract buses, other sandboxes' sockets);
//!   these are refused with EPERM. Path sockets are not affected.
//! * LANDLOCK_SCOPE_SIGNAL: signals may only be sent to processes of the
//!   same or a nested domain.
//!
//! The domain holds bwrap, the app and everything it starts. The launcher
//! (which forwards signals into the sandbox) and the D-Bus proxy (whose
//! upstream bus address may be abstract) stay outside. A ruleset without
//! handled access rights does not restrict mounts, pivot_root or user
//! namespaces, so bwrap's set-up is unaffected (vm-landlock checks it).
//!
//! Raw syscalls (no crate): the child that calls them must stay
//! async-signal-safe after fork.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

pub const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
pub const SCOPE_SIGNAL: u64 = 1 << 1;
/// `LANDLOCK_CREATE_RULESET_VERSION`.
const CREATE_RULESET_VERSION: libc::c_uint = 1 << 0;
/// `LANDLOCK_RESTRICT_SELF_LOG_NEW_EXEC_ON` (ABI 7): also audit-log denials
/// after execve (by default only those of the restricting executable,
/// i.e. never the app's).
pub const RESTRICT_SELF_LOG_NEW_EXEC_ON: u32 = 1 << 1;
/// The first ABI with `scoped`.
pub const MIN_ABI: i32 = 6;

/// `struct landlock_ruleset_attr` of ABI 6 (24 bytes).
#[repr(C)]
#[derive(Debug, Default)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// The kernel's Landlock ABI version, or the errno of the probe (ENOSYS:
/// no Landlock syscalls; EOPNOTSUPP: Landlock built in but not enabled,
/// e.g. missing from `lsm=`).
pub fn abi_version() -> Result<i32, i32> {
    // SAFETY: the documented version query (NULL attribute, size 0).
    let r = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<RulesetAttr>(),
            0usize,
            CREATE_RULESET_VERSION,
        )
    };
    if r < 0 {
        Err(errno())
    } else {
        Ok(r as i32)
    }
}

/// A ruleset fd (O_CLOEXEC) with only the given scopes.
pub fn create_ruleset(scoped: u64) -> Result<OwnedFd, i32> {
    let attr = RulesetAttr {
        scoped,
        ..Default::default()
    };
    // SAFETY: valid attribute of the size passed.
    let r = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &attr as *const RulesetAttr,
            std::mem::size_of::<RulesetAttr>(),
            0 as libc::c_uint,
        )
    };
    if r < 0 {
        return Err(errno());
    }
    // SAFETY: the kernel returned a new fd that we own (it is O_CLOEXEC).
    Ok(unsafe { OwnedFd::from_raw_fd(r as RawFd) })
}

/// Which step of [`restrict_self`] failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    NoNewPrivs = 1,
    RestrictSelf = 2,
}

/// `PR_SET_NO_NEW_PRIVS` and `landlock_restrict_self` on the calling
/// thread. Async-signal-safe (plain syscalls): called in the forked child.
///
/// # Safety
/// `fd` must be a Landlock ruleset fd.
pub unsafe fn restrict_self(fd: RawFd, flags: u32) -> Result<(), (Step, i32)> {
    if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
        return Err((Step::NoNewPrivs, *libc::__errno_location()));
    }
    if libc::syscall(libc::SYS_landlock_restrict_self, fd, flags) != 0 {
        return Err((Step::RestrictSelf, *libc::__errno_location()));
    }
    Ok(())
}

pub fn scope_names(scoped: u64) -> Vec<&'static str> {
    let mut v = Vec::new();
    if scoped & SCOPE_ABSTRACT_UNIX_SOCKET != 0 {
        v.push("abstract-unix-socket");
    }
    if scoped & SCOPE_SIGNAL != 0 {
        v.push("signal");
    }
    v
}

/// What the launch will apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub abi: i32,
    pub scoped: u64,
    pub flags: u32,
}

/// The ruleset a launch hands to its child.
pub struct Ruleset {
    pub fd: OwnedFd,
    pub flags: u32,
}

impl Ruleset {
    pub fn raw(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

/// Facts the decision depends on (all known before the fork).
#[derive(Debug, Clone)]
pub struct Facts<'a> {
    /// `options.landlock`: auto | require | off.
    pub mode: &'a str,
    /// [`abi_version`].
    pub abi: Result<i32, i32>,
    pub bwrap_setuid: bool,
    /// X11 is allowed at this launch and `$DISPLAY` names a local display
    /// (one that libxcb reaches through `@/tmp/.X11-unix/X<n>` first).
    pub local_x11: bool,
    /// `shared=network` (the host's abstract socket namespace is visible).
    pub network: bool,
    /// `options.x11 = "deny"`: no X11 on any session. With the network only
    /// the abstract-socket scope keeps the app off the X server's
    /// `@/tmp/.X11-unix/X<n>`, so `auto` fails closed like `require`.
    pub x11_deny: bool,
    /// `FLATNIX_DEBUG=1`: ask for audit logging of denials inside the app.
    pub debug: bool,
}

/// The decision: `Ok((Some(plan), why))` to restrict, `Ok((None, why))` to
/// run without Landlock, `Err` to refuse the launch (`require`, or `auto`
/// for an `x11 = "deny"` app with the network).
pub fn decide(f: &Facts) -> Result<(Option<Plan>, String), String> {
    if f.mode == "off" {
        return Ok((None, "landlock = off".into()));
    }
    let required = if f.mode == "require" {
        Some("landlock = require")
    } else if f.x11_deny && f.network {
        Some("x11 = deny with the host network needs Landlock (the X server's abstract socket)")
    } else {
        None
    };
    let without = |why: String| match required {
        Some(r) if f.mode == "require" => Err(format!("{}, but {}", r, why)),
        // an older kernel: say how to accept the risk explicitly
        Some(r) => Err(format!(
            "{}, but {}; apps.<name>.landlock = \"off\" runs it without (the X server's \
             abstract socket then stays reachable), x11 = \"wayland-preferred\" only warns",
            r, why
        )),
        None => Ok((None, why)),
    };
    if f.bwrap_setuid {
        // no_new_privs would break a setuid bwrap (the modules refuse one)
        return without("bwrap is setuid; Landlock needs no_new_privs before exec".into());
    }
    let abi = match f.abi {
        Ok(a) if a >= MIN_ABI => a,
        Ok(a) => {
            return without(format!("Landlock ABI {} < {} (Linux 6.12): no IPC scopes", a, MIN_ABI));
        }
        Err(e) => {
            return without(format!(
                "Landlock unavailable: {}",
                std::io::Error::from_raw_os_error(e)
            ));
        }
    };
    let mut scoped = SCOPE_SIGNAL;
    let why = if f.local_x11 && f.network {
        // libxcb tries @/tmp/.X11-unix/X<n> first and falls back to the
        // path only on ENOENT/ECONNREFUSED: EPERM would cut the app off
        // from the X server it is granted (wayland-only.md 3.3)
        "X11 granted with the host network: signal scope only".to_string()
    } else {
        scoped |= SCOPE_ABSTRACT_UNIX_SOCKET;
        "abstract unix sockets and signals scoped".to_string()
    };
    let flags = if f.debug && abi >= 7 {
        RESTRICT_SELF_LOG_NEW_EXEC_ON
    } else {
        0
    };
    Ok((Some(Plan { abi, scoped, flags }), why))
}

/// Whether an X11 policy withheld X11 from an app that shares the host
/// network while no abstract-socket scope applies (Landlock off or
/// unavailable): the local X server's `@/tmp/.X11-unix/X<n>` then stays
/// reachable from the sandbox, as under Flatpak, and the launcher warns.
/// `display_local`: the host's `$DISPLAY` names a local display.
pub fn x11_withheld_but_reachable(
    policy: &str,
    x11_allowed: bool,
    display_local: bool,
    network: bool,
    plan: Option<&Plan>,
) -> bool {
    policy != "flatpak"
        && !x11_allowed
        && display_local
        && network
        && !plan.is_some_and(|p| p.scoped & SCOPE_ABSTRACT_UNIX_SOCKET != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(mode: &str, abi: Result<i32, i32>) -> Facts<'_> {
        Facts {
            mode,
            abi,
            bwrap_setuid: false,
            local_x11: false,
            network: false,
            x11_deny: false,
            debug: false,
        }
    }

    #[test]
    fn attribute_layout() {
        assert_eq!(std::mem::size_of::<RulesetAttr>(), 24);
    }

    #[test]
    fn abi_gating() {
        let both = SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL;
        // no Landlock syscalls / not enabled / too old: auto runs without
        for abi in [Err(libc::ENOSYS), Err(libc::EOPNOTSUPP), Ok(1), Ok(5)] {
            let (p, why) = decide(&facts("auto", abi)).unwrap();
            assert!(p.is_none(), "{:?}", abi);
            assert!(why.contains("Landlock"), "{}", why);
            assert!(decide(&facts("require", abi)).unwrap_err().contains("require"));
            assert!(decide(&facts("off", abi)).unwrap().0.is_none());
        }
        for abi in [6, 7, 8] {
            let p = decide(&facts("auto", Ok(abi))).unwrap().0.unwrap();
            assert_eq!((p.abi, p.scoped, p.flags), (abi, both, 0));
            assert_eq!(decide(&facts("require", Ok(abi))).unwrap().0.unwrap().scoped, both);
            assert!(decide(&facts("off", Ok(abi))).unwrap().0.is_none());
        }
        // debug asks for audit logging after exec only where it exists (ABI 7)
        let mut f = facts("auto", Ok(6));
        f.debug = true;
        assert_eq!(decide(&f).unwrap().0.unwrap().flags, 0);
        f.abi = Ok(7);
        assert_eq!(decide(&f).unwrap().0.unwrap().flags, RESTRICT_SELF_LOG_NEW_EXEC_ON);
    }

    #[test]
    fn scope_decision() {
        let both = SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL;
        for (local_x11, network, scoped) in [
            (false, false, both),
            (false, true, both),
            (true, false, both),
            // the X11 exception (wayland-only.md 3.3)
            (true, true, SCOPE_SIGNAL),
        ] {
            let mut f = facts("auto", Ok(7));
            f.local_x11 = local_x11;
            f.network = network;
            assert_eq!(decide(&f).unwrap().0.unwrap().scoped, scoped, "{:?}", f);
        }
        let mut f = facts("auto", Ok(7));
        f.bwrap_setuid = true;
        assert!(decide(&f).unwrap().0.is_none());
        f.mode = "require";
        assert!(decide(&f).is_err());
        assert_eq!(scope_names(both), ["abstract-unix-socket", "signal"]);
        assert_eq!(scope_names(SCOPE_SIGNAL), ["signal"]);
    }

    /// x11 = deny with the network: `auto` fails closed (the abstract-socket
    /// scope is what keeps such an app off the X server); `off` is the
    /// user's explicit choice and without the network nothing is at stake.
    #[test]
    fn x11_deny_with_network_fails_closed() {
        for abi in [Err(libc::ENOSYS), Err(libc::EOPNOTSUPP), Ok(5)] {
            let mut f = facts("auto", abi);
            f.x11_deny = true;
            f.network = true;
            let e = decide(&f).unwrap_err();
            assert!(e.contains("x11 = deny"), "{}", e);
            assert!(e.contains("landlock = \"off\""), "{}", e);
            f.network = false;
            assert!(decide(&f).unwrap().0.is_none());
            f.network = true;
            f.mode = "off";
            assert!(decide(&f).unwrap().0.is_none());
            f.mode = "require";
            assert!(decide(&f).unwrap_err().contains("landlock = require"));
        }
        let mut f = facts("auto", Ok(6));
        f.x11_deny = true;
        f.network = true;
        f.bwrap_setuid = true;
        assert!(decide(&f).is_err());
        f.bwrap_setuid = false;
        let p = decide(&f).unwrap().0.unwrap();
        assert_ne!(p.scoped & SCOPE_ABSTRACT_UNIX_SOCKET, 0);
    }

    #[test]
    fn withheld_x11_reachable() {
        let both = Plan {
            abi: 7,
            scoped: SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL,
            flags: 0,
        };
        let sig = Plan {
            abi: 7,
            scoped: SCOPE_SIGNAL,
            flags: 0,
        };
        let f = x11_withheld_but_reachable;
        for policy in ["wayland-preferred", "deny"] {
            assert!(f(policy, false, true, true, None));
            assert!(f(policy, false, true, true, Some(&sig)));
            assert!(!f(policy, false, true, true, Some(&both)));
            // granted X11, no local display, no network: nothing withheld or reachable
            assert!(!f(policy, true, true, true, None));
            assert!(!f(policy, false, false, true, None));
            assert!(!f(policy, false, true, false, None));
        }
        // flatpak: no policy promise
        assert!(!f("flatpak", false, true, true, None));
    }

    /// The real kernel, in a forked child only (the test process itself is
    /// never restricted): an abstract socket of the parent is refused with
    /// EPERM and kill(parent, 0) too; one created inside the domain works.
    /// Skipped where the kernel has no ABI 6.
    #[test]
    fn kernel_scopes_in_a_child() {
        match abi_version() {
            Ok(a) if a >= MIN_ABI => {}
            other => {
                eprintln!("skipping: Landlock ABI {:?}", other);
                return;
            }
        }
        let name = format!("flatnix-landlock-test-{}", std::process::id());
        use std::os::linux::net::SocketAddrExt;
        let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        let listener = std::os::unix::net::UnixListener::bind_addr(&addr).unwrap();
        let rs = create_ruleset(SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL).unwrap();
        // SAFETY: the child only makes syscalls and _exits.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            // SAFETY: plain syscalls in the child.
            unsafe {
                let ppid = libc::getppid();
                let code = (|| -> i32 {
                    if restrict_self(rs.as_raw_fd(), 0).is_err() {
                        return 10;
                    }
                    let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                    let mut sa: libc::sockaddr_un = std::mem::zeroed();
                    sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
                    for (i, b) in name.bytes().enumerate() {
                        sa.sun_path[i + 1] = b as libc::c_char;
                    }
                    let len = (std::mem::size_of::<libc::sa_family_t>() + 1 + name.len()) as libc::socklen_t;
                    let r = libc::connect(fd, &sa as *const _ as *const libc::sockaddr, len);
                    if r == 0 || *libc::__errno_location() != libc::EPERM {
                        return 11;
                    }
                    if libc::kill(ppid, 0) == 0 || *libc::__errno_location() != libc::EPERM {
                        return 12;
                    }
                    // an abstract socket created inside the domain is reachable
                    let s = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                    sa.sun_path[1] = b'i' as libc::c_char;
                    if libc::bind(s, &sa as *const _ as *const libc::sockaddr, len) != 0 || libc::listen(s, 1) != 0 {
                        return 13;
                    }
                    let c = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                    if libc::connect(c, &sa as *const _ as *const libc::sockaddr, len) != 0 {
                        return 14;
                    }
                    // and so is the own process
                    if libc::kill(libc::getpid(), 0) != 0 {
                        return 15;
                    }
                    0
                })();
                libc::_exit(code);
            }
        }
        let mut st = 0;
        // SAFETY: our child.
        unsafe { libc::waitpid(pid, &mut st, 0) };
        drop(listener);
        assert!(libc::WIFEXITED(st), "status {:#x}", st);
        assert_eq!(libc::WEXITSTATUS(st), 0, "child check failed");
    }
}
