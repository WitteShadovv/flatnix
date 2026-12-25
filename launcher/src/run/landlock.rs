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
/// The first Linux release with [`MIN_ABI`].
pub const MIN_KERNEL: (u32, u32) = (6, 12);
/// The end of the warning [`unused_notice`] prints when Landlock is
/// missing on a kernel that should have it.
pub const MISSING_SUFFIX: &str = "IPC scoping (abstract sockets, signals) is off. \
     apps.<name>.landlock = \"off\" (or the global security.flatnix.landlock) silences this";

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

/// The running kernel's release (`uname -r`), e.g. `6.12.7`.
pub fn kernel_release() -> Option<String> {
    // SAFETY: utsname is plain data; uname fills it.
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer to a utsname.
    if unsafe { libc::uname(&mut u) } != 0 {
        return None;
    }
    // SAFETY: the kernel NUL-terminates `release`.
    let r = unsafe { std::ffi::CStr::from_ptr(u.release.as_ptr()) };
    Some(r.to_string_lossy().into_owned())
}

/// The leading `major.minor` of a kernel release (`6.12.0-rc1`,
/// `6.12-rc1`, `5.15.0-91-generic`); `None` if it does not start so.
fn major_minor(release: &str) -> Option<(u32, u32)> {
    let mut it = release.trim().splitn(3, '.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?;
    let end = minor.find(|c: char| !c.is_ascii_digit()).unwrap_or(minor.len());
    Some((major, minor[..end].parse().ok()?))
}

/// Why Landlock ABI [`MIN_ABI`] is missing on a kernel that has it
/// upstream (Linux 6.12 or later). `None` on older kernels (there running
/// without it is the normal case, Flatpak's behaviour), when the ABI is
/// there, and when the release cannot be parsed. The errno of the probe
/// tells the causes apart: `EOPNOTSUPP` is Landlock built in but not
/// initialised (not in `lsm=`), `ENOSYS` no Landlock syscalls (not
/// compiled in, or a seccomp filter returns ENOSYS for them).
pub fn missing_cause(release: &str, abi: Result<i32, i32>) -> Option<String> {
    if major_minor(release)? < MIN_KERNEL {
        return None;
    }
    let rel = release.trim();
    Some(match abi {
        Ok(a) if a >= MIN_ABI => return None,
        Ok(a) => format!(
            "Linux {} reports Landlock ABI {}, below the {} this release has",
            rel, a, MIN_ABI
        ),
        Err(e) if e == libc::EOPNOTSUPP => format!(
            "Landlock is built into Linux {} but not enabled at boot: add landlock to the lsm= kernel \
             parameter (NixOS: keep it in security.lsm)",
            rel
        ),
        Err(e) if e == libc::ENOSYS => format!(
            "Linux {} has no Landlock syscalls: the kernel is built without CONFIG_SECURITY_LANDLOCK, \
             or a seccomp filter (container, outer sandbox) blocks them",
            rel
        ),
        Err(e) => format!(
            "Linux {} should have Landlock ABI {}, but the probe failed: {}",
            rel,
            MIN_ABI,
            std::io::Error::from_raw_os_error(e)
        ),
    })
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
    /// [`kernel_release`]: names the cause in refusals and warnings
    /// ([`missing_cause`]).
    pub release: Option<&'a str>,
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
    // a refusal also names why a 6.12+ kernel lacks it (not for a
    // setuid bwrap, where the kernel is not the reason)
    let cause = |why: String| match f.release.and_then(|r| missing_cause(r, f.abi)) {
        Some(c) => format!("{} ({})", why, c),
        None => why,
    };
    let without = |why: String, kernel: bool| match required {
        Some(r) if f.mode == "require" => Err(format!("{}, but {}", r, if kernel { cause(why) } else { why })),
        // say how to accept the risk explicitly
        Some(r) => Err(format!(
            "{}, but {}. apps.<name>.landlock = \"off\" runs it without (the X server's \
             abstract socket then stays reachable), x11 = \"wayland-preferred\" only warns",
            r,
            if kernel { cause(why) } else { why }
        )),
        None => Ok((None, why)),
    };
    if f.bwrap_setuid {
        // no_new_privs would break a setuid bwrap (the modules refuse one)
        return without("bwrap is setuid. Landlock needs no_new_privs before exec".into(), false);
    }
    let abi = match f.abi {
        Ok(a) if a >= MIN_ABI => a,
        Ok(a) => {
            return without(
                format!("Landlock ABI {} < {} (Linux 6.12): no IPC scopes", a, MIN_ABI),
                true,
            );
        }
        Err(e) => {
            return without(
                format!("Landlock unavailable: {}", std::io::Error::from_raw_os_error(e)),
                true,
            );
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

/// How a launch without Landlock (`decide` returned `Ok((None, why))`) is
/// reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// `FLATNIX_DEBUG=1` only.
    Debug(String),
    /// Always, on stderr.
    Warn(String),
}

/// A setuid bwrap warns (even with `off`). Otherwise `off` and kernels
/// where missing Landlock is normal (older than 6.12) log at debug level,
/// and a 6.12+ kernel without ABI 6 warns and names the cause
/// ([`missing_cause`]): something left Landlock out that the kernel has.
pub fn unused_notice(f: &Facts, why: &str) -> Notice {
    if f.bwrap_setuid {
        return Notice::Warn(format!("not using Landlock: {}", why));
    }
    let cause = match f.mode {
        "off" => None,
        _ => f.release.and_then(|r| missing_cause(r, f.abi)),
    };
    match cause {
        Some(c) => Notice::Warn(format!("not using Landlock ({}): {}, {}", why, c, MISSING_SUFFIX)),
        None => Notice::Debug(format!("landlock: not used ({})", why)),
    }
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

/// Whether `$DISPLAY` names a local display: one that libxcb reaches
/// through `@/tmp/.X11-unix/X<n>` first.
pub fn display_local(display: Option<&str>) -> bool {
    display
        .and_then(|d| super::x11::parse_display(d).ok())
        .is_some_and(|pd| pd.x11_socket.is_some())
}

/// The facts of [`reachable_warning`], all known before the fork.
#[derive(Debug, Clone)]
pub struct Reach<'a> {
    /// A cli profile (docs/cli-sandbox.md): it carries no X11 policy.
    pub cli: bool,
    /// `options.x11`.
    pub policy: &'a str,
    /// `options.landlock`: auto | require | off.
    pub mode: &'a str,
    pub x11_allowed: bool,
    /// [`display_local`] of the host's `$DISPLAY`.
    pub display_local: bool,
    /// `shared=network`.
    pub network: bool,
}

/// The warning of a launch whose sandbox shares the host network while no
/// abstract-socket scope applies, so that the local X server's
/// `@/tmp/.X11-unix/X<n>` stays reachable without an X11 grant, or None.
/// `why`: why Landlock is not used ([`decide`]). A cli profile has no X11
/// policy to name: it warns whenever it was not granted X11, except with
/// an explicit `landlock = "off"` (the entry's choice, which the report
/// marks).
pub fn reachable_warning(r: &Reach, plan: Option<&Plan>, why: &str) -> Option<String> {
    if r.cli {
        return (r.mode != "off" && x11_withheld_but_reachable("cli", r.x11_allowed, r.display_local, r.network, plan))
            .then(|| {
                format!(
                    "the sandbox shares the host network and Landlock is not used ({}): \
                 host abstract sockets, including the X server's, are reachable",
                    why
                )
            });
    }
    x11_withheld_but_reachable(r.policy, r.x11_allowed, r.display_local, r.network, plan).then(|| {
        format!(
            "x11 = {} withholds X11, but the sandbox shares the host network and Landlock is not used ({}): \
             the X server's abstract socket stays reachable",
            r.policy, why
        )
    })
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
            release: None,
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

    /// A cli profile carries no X11 policy (the default "flatpak"), so the
    /// GUI check above never fires for it. With the network, no
    /// abstract-socket scope and a local `$DISPLAY`, the host's abstract
    /// sockets, the X server's among them, are reachable: it warns, except
    /// with an explicit `landlock = "off"`. Without the network, with a
    /// remote display or with the scope applied it does not.
    #[test]
    fn cli_networked_without_landlock_warns() {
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
        let why = "Landlock unavailable: Operation not supported";
        let cli = |mode, display: &str, network| Reach {
            cli: true,
            policy: "flatpak",
            mode,
            x11_allowed: false,
            display_local: display_local(Some(display)),
            network,
        };
        assert!(display_local(Some(":0")) && display_local(Some("unix:0")));
        assert!(!display_local(Some("remote:0")) && !display_local(Some("[::1]:0")));
        assert!(!display_local(Some("garbage")) && !display_local(None));
        for mode in ["auto", "require"] {
            let m = reachable_warning(&cli(mode, ":0", true), None, why).expect(mode);
            assert!(
                m.contains("the sandbox shares the host network and Landlock is not used")
                    && m.contains(why)
                    && m.contains("host abstract sockets, including the X server's, are reachable"),
                "{}",
                m
            );
            assert!(!m.contains("x11 = "), "{}", m);
            assert!(reachable_warning(&cli(mode, ":0", true), Some(&sig), why).is_some());
            assert!(reachable_warning(&cli(mode, ":0", true), Some(&both), why).is_none());
            // no network, or a remote display: nothing local is reachable
            assert!(reachable_warning(&cli(mode, ":0", false), None, why).is_none());
            assert!(reachable_warning(&cli(mode, "remote:0", true), None, why).is_none());
        }
        // landlock = "off" for the entry: the user's choice, no warning
        assert!(reachable_warning(&cli("off", ":0", true), None, "landlock = off").is_none());
        // X11 granted to the cli entry: nothing is withheld
        let mut r = cli("auto", ":0", true);
        r.x11_allowed = true;
        assert!(reachable_warning(&r, None, why).is_none());
        // a cli profile that carries a policy all the same: the cli wording
        r.x11_allowed = false;
        r.policy = "wayland-preferred";
        let m = reachable_warning(&r, None, why).unwrap();
        assert!(!m.contains("x11 = ") && m.contains("host abstract sockets"), "{}", m);
        // GUI profiles keep their policy-worded warning
        r.cli = false;
        let m = reachable_warning(&r, None, why).unwrap();
        assert!(m.starts_with("x11 = wayland-preferred withholds X11"), "{}", m);
        r.policy = "flatpak";
        assert!(reachable_warning(&r, None, why).is_none());
    }

    /// A 6.12+ kernel without ABI 6 is unexpected: the note names the
    /// cause by the probe's errno. Older kernels and unparsable releases
    /// stay silent.
    #[test]
    fn missing_cause_by_release_and_errno() {
        use libc::{ENOSYS, EOPNOTSUPP, EPERM};
        for (release, abi) in [
            ("6.11.9", Err(EOPNOTSUPP)),
            ("5.15.0-91-generic", Err(ENOSYS)),
            ("6.11", Ok(5)),
            ("6.12.0", Ok(6)),
            ("7.3.7", Ok(8)),
            ("garbage", Err(ENOSYS)),
            ("", Err(ENOSYS)),
            ("6", Err(ENOSYS)),
            ("6.x", Err(ENOSYS)),
        ] {
            assert_eq!(missing_cause(release, abi), None, "{} {:?}", release, abi);
        }
        for release in ["6.12.0", "6.12.0-rc1", "6.12-rc1", "6.18.3-cachyos", "7.3.7"] {
            let c = missing_cause(release, Err(EOPNOTSUPP)).unwrap();
            assert!(c.contains("lsm=") && c.contains("security.lsm"), "{}", c);
            assert!(c.contains(release), "{}", c);
        }
        let c = missing_cause("7.3.7", Err(ENOSYS)).unwrap();
        assert!(c.contains("CONFIG_SECURITY_LANDLOCK") && c.contains("seccomp"), "{}", c);
        assert!(!c.contains("lsm="), "{}", c);
        let c = missing_cause("6.13.1", Ok(5)).unwrap();
        assert!(c.contains("ABI 5"), "{}", c);
        let c = missing_cause("6.12", Err(EPERM)).unwrap();
        assert!(
            c.contains(&std::io::Error::from_raw_os_error(EPERM).to_string()),
            "{}",
            c
        );
        assert!(!c.contains("lsm=") && !c.contains("seccomp"), "{}", c);
        assert_eq!(major_minor(" 6.12.0\n"), Some((6, 12)));
        // the running kernel's release parses
        let r = kernel_release().unwrap();
        assert!(major_minor(&r).is_some(), "{}", r);
    }

    /// Warn vs debug for a launch without Landlock, and the cause in a
    /// refusal.
    #[test]
    fn unused_notice_and_refusal_cause() {
        let warn = |f: &Facts| match decide(f) {
            Ok((None, why)) => unused_notice(f, &why),
            other => panic!("{:?}: {:?}", f, other),
        };
        // 6.12+ without ABI 6, auto: one warning naming the cause
        let mut f = facts("auto", Err(libc::EOPNOTSUPP));
        f.release = Some("6.12.0");
        match warn(&f) {
            Notice::Warn(m) => {
                assert!(m.starts_with("not using Landlock (Landlock unavailable: "), "{}", m);
                assert!(m.contains("lsm="), "{}", m);
                assert!(m.ends_with(MISSING_SUFFIX), "{}", m);
            }
            n => panic!("{:?}", n),
        }
        // an older kernel or no release: the debug line as before
        for release in [Some("6.6.30"), None, Some("garbage")] {
            f.release = release;
            match warn(&f) {
                Notice::Debug(m) => assert!(m.contains("Landlock unavailable"), "{}", m),
                n => panic!("{:?}: {:?}", release, n),
            }
        }
        // off: silent on any kernel
        let mut f = facts("off", Err(libc::EOPNOTSUPP));
        f.release = Some("6.12.0");
        assert_eq!(warn(&f), Notice::Debug("landlock: not used (landlock = off)".into()));
        // setuid bwrap: the existing warning, once, without the kernel note
        for mode in ["auto", "off"] {
            let mut f = facts(mode, Err(libc::EOPNOTSUPP));
            f.release = Some("6.12.0");
            f.bwrap_setuid = true;
            match warn(&f) {
                Notice::Warn(m) => assert!(!m.contains("lsm=") && !m.contains(MISSING_SUFFIX), "{}", m),
                n => panic!("{:?}", n),
            }
        }
        // ABI 6 present: no notice needed (decide returns a plan)
        let mut f = facts("auto", Ok(6));
        f.release = Some("6.12.0");
        assert!(decide(&f).unwrap().0.is_some());
        // require and x11 = deny with the network: the cause is in the error
        let mut f = facts("require", Err(libc::ENOSYS));
        f.release = Some("7.3.7");
        let e = decide(&f).unwrap_err();
        assert!(
            e.starts_with("landlock = require") && e.contains("CONFIG_SECURITY_LANDLOCK"),
            "{}",
            e
        );
        f.mode = "auto";
        f.x11_deny = true;
        f.network = true;
        let e = decide(&f).unwrap_err();
        assert!(
            e.contains("x11 = deny") && e.contains("seccomp") && e.contains("landlock = \"off\""),
            "{}",
            e
        );
        // ... but not on an older kernel, nor for a setuid bwrap
        f.release = Some("6.6.30");
        assert!(!decide(&f).unwrap_err().contains("seccomp"));
        f.release = Some("7.3.7");
        f.mode = "require";
        f.bwrap_setuid = true;
        let e = decide(&f).unwrap_err();
        assert!(e.contains("setuid") && !e.contains("seccomp"), "{}", e);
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
                crate::test_skip(&format!("Landlock ABI {:?}", other));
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
