// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Relaunch mode (Spawn without SANDBOX; docs/spawn.md 5.3): the caller's
//! own profile launched again by flatnix-spawn, exactly as a new
//! `flatnix-run --profile <P>` would (runtime overrides re-applied, own
//! instance, own D-Bus proxy with the same policy, own Wayland security
//! context), plus the request's modifiers:
//!
//!   * NO_NETWORK removes network; CLEAR_ENV, the caller's environment and
//!     cwd as in sandbox mode; fixed variables win, except that the caller's
//!     DISPLAY and WAYLAND_DISPLAY replace the session's for sockets the
//!     relaunch is granted (a nested compositor's display; docs/spawn.md
//!     5.12 B);
//!   * exposes (verified by spawn::expose) at the caller's paths;
//!   * pid namespace: new, a child of the caller's, or the caller's own
//!     (SHARE_PIDS, pressure-vessel);
//!   * `usr-fd` (pressure-vessel's runtime): mounted read-only at /usr with
//!     Flatpak's usr-merge links (flatpak_run_setup_usr_links), its `etc`
//!     entries linked into /etc except the names flatnix synthesizes, and
//!     the caller's own root at /run/parent (Flatpak's "original runtime");
//!     a loader-cache directory the tree's etc/ld.so.cache or ld.so.conf
//!     points to in the runtime dir is a private copy, with bubblewrap 0.12
//!     or later (docs/spawn.md 5.12 A);
//!   * `app-fd` at /app, or an empty /app (EMPTY_APP);
//!   * always --die-with-parent and an own systemd scope; record kind
//!     `relaunch`.
//!
//! A relaunch is never wider than a fresh launch of the caller's profile
//! (I9): every grant comes from that profile; the request can only remove
//! network, add objects the caller already sees (exposes, usr/app trees,
//! checked by spawn::expose) and choose the pid namespace.

use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, OwnedFd};

use super::bwrap::{Bwrap, FdSource};
use super::fhs;
use crate::profile::Fhs;
use crate::spawn::expose::{self, Exposed};
use crate::spawn::sys;
use crate::util::{self, Error, Result};

pub use super::sub::PidMode;

/// Most `<usr>/etc` entries linked into /etc.
pub const MAX_USR_ETC: usize = 4096;
/// Largest caller ld.so.cache reused by an FHS relaunch.
pub const MAX_LD_CACHE: i64 = 16 << 20;

/// `/usr` merge links (Flatpak's flatpak_abs_usrmerged_dirs).
pub const USRMERGED: &[&str] = &["bin", "lib", "lib32", "lib64", "libx32", "sbin"];

/// `<usr>/etc` names that are always flatnix's own in a relaunch with a
/// custom /usr: the synthesized set of FHS mode minus the ld.so files,
/// which belong to the custom /usr (Flatpak uses no ld.so cache of its own
/// with a custom /usr; pressure-vessel ships one in the runtime copy).
pub fn usr_etc_reserved(name: &str) -> bool {
    name != "ld.so.cache" && name != "ld.so.conf" && fhs::RESERVED_ETC.contains(&name)
}

pub enum App {
    /// No /app (a flatnix launch has none).
    None,
    /// EMPTY_APP: an empty /app.
    Empty,
    /// `app-fd`: this tree read-only at /app.
    Tree(Exposed),
}

pub struct Relaunch<'a> {
    pub caller_id: &'a str,
    pub caller_root_id: &'a str,
    /// O_PATH dir fd of the caller's `/proc/<pid>/root`, and that pid.
    pub caller_proc_root: &'a OwnedFd,
    pub caller_pid: libc::pid_t,
    /// pidfd of `caller_pid` (checked again after the namespace fds).
    pub caller_pidfd: &'a OwnedFd,
    pub clear_env: bool,
    pub env: Vec<(String, String)>,
    pub unset_env: Vec<String>,
    pub no_network: bool,
    pub exposes: Vec<Exposed>,
    pub pid_mode: PidMode,
    pub cwd: Option<String>,
    pub command: Vec<u8>,
    pub args: Vec<Vec<u8>>,
    pub notify_fd: Option<OwnedFd>,
    pub usr: Option<Exposed>,
    pub app: App,
}

/// Variables a caller can never set in a relaunch: they are set by bwrap
/// arguments that the envp would otherwise override, or describe buses the
/// launcher sets up itself. The caller's `DISPLAY` and `WAYLAND_DISPLAY`
/// may still win later, through [`apply_caller_display`].
pub const FIXED_ENV: &[&str] = &[
    "XDG_RUNTIME_DIR",
    "container",
    "FLATPAK_ID",
    "FLATPAK_SANDBOX_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "DBUS_SYSTEM_BUS_ADDRESS",
    "AT_SPI_BUS_ADDRESS",
    "WAYLAND_DISPLAY",
    "WAYLAND_SOCKET",
    "DISPLAY",
    "XAUTHORITY",
    "PULSE_SERVER",
    "PULSE_CLIENTCONFIG",
];

/// The caller's variables (`--env-fd`), then its `--unset-env` names,
/// except for the fixed set: those keep the value they had before (the
/// host allowlist and the profile's `[Environment]`, as in a fresh launch)
/// and the launcher sets them after this. Keeping, not dropping, matters
/// for `WAYLAND_DISPLAY`: like Flatpak, the Wayland set-up leaves a usual
/// name (`wayland-1`) to the inherited value.
pub fn apply_caller_env(bw: &mut Bwrap, env: &[(String, String)], unset: &[String]) {
    let before: Vec<(&str, Option<String>)> = FIXED_ENV.iter().map(|k| (*k, bw.env.get(*k).cloned())).collect();
    for (k, v) in env {
        bw.set_env(k, v);
    }
    for k in unset {
        bw.unset_env(k);
    }
    for (k, v) in before {
        match v {
            Some(v) => bw.set_env(k, &v),
            None => bw.unset_env(k),
        }
    }
}

/// The caller's display, from its `--env-fd` variables (docs/spawn.md 5.6):
/// a caller that runs its own display server (a nested compositor such as
/// gamescope, with its own Xwayland) hands its children `DISPLAY` and
/// `WAYLAND_DISPLAY` naming that server. The last value of each wins, as
/// in the env block; a name the caller also unsets (`--unset-env`, which
/// is applied after the variables) is not taken.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CallerDisplay {
    pub x11: Option<String>,
    pub wayland: Option<String>,
}

pub fn caller_display(env: &[(String, String)], unset: &[String]) -> CallerDisplay {
    let mut d = CallerDisplay::default();
    for (k, v) in env {
        match k.as_str() {
            "DISPLAY" => d.x11 = Some(v.clone()),
            "WAYLAND_DISPLAY" => d.wayland = Some(v.clone()),
            _ => {}
        }
    }
    for k in unset {
        match k.as_str() {
            "DISPLAY" => d.x11 = None,
            "WAYLAND_DISPLAY" => d.wayland = None,
            _ => {}
        }
    }
    d
}

/// A `WAYLAND_DISPLAY` the relaunch takes from its caller: a socket name
/// in `$XDG_RUNTIME_DIR`, the per-app directory it shares with the caller
/// (no `/`, no hidden name, which covers flatnix's and Flatpak's own
/// members, and short enough for `sun_path`). Absolute paths are not
/// taken: a nested compositor puts its socket in the runtime dir.
pub fn caller_wayland_name_ok(name: &str, run_dir: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\0'])
        && run_dir.len() + 1 + name.len() < util::UNIX_PATH_MAX
}

/// The caller's display wins over the session's (applied after the socket
/// set-up, which sets the session's values). Only for a socket the
/// relaunch itself is granted: `DISPLAY` iff X11 is allowed,
/// `WAYLAND_DISPLAY` iff Wayland is (as in Flatpak, also when the session
/// has no Wayland socket: the caller's is in the shared runtime dir, and
/// without the grant Flatpak unsets it too). Nothing is mounted
/// or shared for it: the caller's server is reachable only the way the
/// caller reaches it, through what the relaunch already shares with it
/// (the per-app `$XDG_RUNTIME_DIR`; the host network namespace, and with
/// it an X server's abstract socket, iff both have `shared=network`).
/// `XAUTHORITY` stays flatnix's filtered file and `WAYLAND_SOCKET` is
/// never taken (an fd number of the caller).
pub fn apply_caller_display(
    bw: &mut Bwrap,
    d: &CallerDisplay,
    x11_allowed: bool,
    wayland_allowed: bool,
    run_dir: &str,
) -> bool {
    let mut wayland_kept = false;
    if let Some(v) = &d.x11 {
        if !x11_allowed {
            crate::debug(&format!("caller DISPLAY={} ignored: X11 is not granted", v));
        } else if let Err(e) = super::x11::parse_display(v) {
            crate::debug(&format!("caller DISPLAY ignored: {}", e));
        } else {
            crate::debug(&format!("caller DISPLAY={} kept", v));
            bw.set_env("DISPLAY", v);
        }
    }
    if let Some(v) = &d.wayland {
        if !wayland_allowed {
            crate::debug(&format!("caller WAYLAND_DISPLAY={} ignored: Wayland is not granted", v));
        } else if !caller_wayland_name_ok(v, run_dir) {
            crate::debug(&format!("caller WAYLAND_DISPLAY={:?} ignored: not a socket name", v));
        } else {
            crate::debug(&format!("caller WAYLAND_DISPLAY={} kept", v));
            bw.set_env("WAYLAND_DISPLAY", v);
            wayland_kept = true;
        }
    }
    wayland_kept
}

/// Loader-cache entries of a custom /usr (`<usr>/etc/<name>`).
const LD_SO_FILES: &[&str] = &["ld.so.cache", "ld.so.conf"];
/// Most entries of a loader-cache directory copied into a relaunch.
pub const MAX_LD_CACHE_DIR_ENTRIES: usize = 64;
/// Most copies of a loader-cache directory taken while it changes.
pub const LD_CACHE_COPY_TRIES: usize = 3;
/// First bubblewrap release that resolves mount destinations inside the
/// new root and refuses to mount on a symlink (bubblewrap NEWS 0.12.0,
/// GHSA-pxhw-h44j-8pfx).
pub const BWRAP_IN_ROOT_DEST: (u32, u32) = (0, 12);

/// The directory that holds `target`, relative to `run_dir`, if `target`
/// is an absolute path strictly below a subdirectory of `run_dir` without
/// empty, `.`, `..` or hidden components (which also keeps out flatnix's
/// and Flatpak's own members: `.flatpak`, `.flatnix`, `.dbus-proxy`, ...).
pub fn runtime_subdir_of(target: &str, run_dir: &str) -> Option<String> {
    let rest = target.strip_prefix(run_dir)?.strip_prefix('/')?;
    let comps: Vec<&str> = rest.split('/').collect();
    if comps.len() < 2 || comps.iter().any(|c| c.is_empty() || c.starts_with('.')) {
        return None;
    }
    Some(comps[..comps.len() - 1].join("/"))
}

/// A loader-cache directory of a custom /usr in the runtime dir: `rel`
/// below the runtime dir, and the entries of it that the tree's links name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LdCacheDir {
    pub rel: String,
    pub names: Vec<String>,
}

/// Directories below the runtime dir that a custom /usr keeps its loader
/// cache in: `<usr>/etc/ld.so.cache` and `ld.so.conf` that are symlinks to
/// absolute paths there. pressure-vessel does this in Flatpak mode
/// (`$XDG_RUNTIME_DIR/pressure-vessel/ldso`, runtime.c bind_runtime_ld_so),
/// because the relaunch shares the caller's runtime dir and its pv-adverb
/// regenerates the cache there after start.
pub fn usr_ld_cache_dirs(usr: &Exposed, run_dir: &str) -> Vec<LdCacheDir> {
    let Ok(etc) = sys::openat2(
        usr.fd.as_raw_fd(),
        "etc",
        libc::O_PATH | libc::O_DIRECTORY,
        sys::RESOLVE_BENEATH_NOLINKS,
    ) else {
        return Vec::new();
    };
    let mut out: Vec<LdCacheDir> = Vec::new();
    for name in LD_SO_FILES {
        let Some(t) = util::readlink_at(etc.as_raw_fd(), name) else {
            continue;
        };
        let Some(rel) = runtime_subdir_of(&t, run_dir) else {
            continue;
        };
        let entry = t.rsplit('/').next().unwrap_or_default().to_string();
        match out.iter_mut().find(|d| d.rel == rel) {
            Some(d) if d.names.contains(&entry) => {}
            Some(d) => d.names.push(entry),
            None => out.push(LdCacheDir {
                rel,
                names: vec![entry],
            }),
        }
    }
    out
}

/// `(major, minor)` of `bwrap --version` output (`bubblewrap 0.13.1`).
pub fn parse_bwrap_version(out: &str) -> Option<(u32, u32)> {
    let v = out.lines().next()?.trim().strip_prefix("bubblewrap ")?;
    let mut it = v.split('.');
    let major = it.next()?.parse().ok()?;
    let minor: String = it.next()?.chars().take_while(|c| c.is_ascii_digit()).collect();
    Some((major, minor.parse().ok()?))
}

/// Whether `bwrap` resolves a mount destination inside the new root and
/// refuses a symlink there (bubblewrap 0.12 or later, not setuid; a
/// setuid bwrap is older than 0.12). The private loader-cache bind is the
/// only mount whose destination lies in a directory the caller can write
/// (the shared runtime dir): an older bwrap follows a link the caller puts
/// there with the setup root's view and mounts the copy over a host path
/// (docs/spawn.md 5.12 A). Runs `bwrap --version`; the reason when the
/// bind must not be used, also when the version cannot be read.
pub fn bwrap_mounts_in_root(bwrap: &str, setuid: bool) -> std::result::Result<(), String> {
    if setuid {
        return Err("bwrap is setuid".into());
    }
    let out = std::process::Command::new(bwrap)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{} --version: {}", bwrap, e))?;
    let text = String::from_utf8_lossy(&out.stdout);
    match parse_bwrap_version(&text) {
        Some(v) if v >= BWRAP_IN_ROOT_DEST => Ok(()),
        Some((a, b)) => Err(format!(
            "bubblewrap {}.{} is older than {}.{}",
            a, b, BWRAP_IN_ROOT_DEST.0, BWRAP_IN_ROOT_DEST.1
        )),
        None => Err(format!("{} --version: unknown output {:?}", bwrap, text.trim())),
    }
}

/// One copy of `src` (entries `names`) into `dst`. Returns false when an
/// entry changed between the listing and the copy (removed, or replaced by
/// another type), which is what a concurrent `pv_runtime_symlinkat`
/// (`rm -rf`, then `symlinkat`) does.
fn copy_dir_once(src: &OwnedFd, src_path: &str, names: &[String], dst: &OwnedFd) -> Result<bool> {
    let mut stable = true;
    let mut total = 0usize;
    for n in names {
        let fail = |e: String| Error::setup(format!("{}/{}: {}", src_path, n, e));
        if util::lstat_at_is_symlink(src.as_raw_fd(), n) {
            let Some(t) = util::readlink_at(src.as_raw_fd(), n) else {
                stable = false;
                continue;
            };
            let (ct, cn) = (util::cstr(&t)?, util::cstr(n)?);
            // SAFETY: valid C strings and dirfd.
            if unsafe { libc::symlinkat(ct.as_ptr(), dst.as_raw_fd(), cn.as_ptr()) } != 0 {
                return Err(fail(util::strerror(util::errno())));
            }
            continue;
        }
        let f = match sys::openat2(
            src.as_raw_fd(),
            n,
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY,
            sys::RESOLVE_BENEATH_NOLINKS,
        ) {
            Ok(f) => f,
            Err(e) => {
                // gone, or a link now
                if matches!(e.raw_os_error(), Some(libc::ENOENT) | Some(libc::ELOOP)) {
                    stable = false;
                }
                continue;
            }
        };
        let st = sys::fstat(f.as_raw_fd()).map_err(|e| fail(e.to_string()))?;
        if !util::is_type(&st, libc::S_IFREG) {
            crate::debug(&format!("{}/{}: not a file or symlink, not copied", src_path, n));
            continue;
        }
        let data = sys::read_bounded(f.as_raw_fd(), MAX_LD_CACHE as usize).map_err(|e| fail(e.to_string()))?;
        total += data.len();
        if total > MAX_LD_CACHE as usize {
            return Err(fail(format!("more than {} bytes in the directory", MAX_LD_CACHE)));
        }
        let out = util::openat_fd(
            dst.as_raw_fd(),
            n,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o644,
        )
        .map_err(|e| fail(e.to_string()))?;
        util::write_all(out.as_raw_fd(), &data).map_err(|e| fail(e.to_string()))?;
    }
    Ok(stable)
}

/// Whether every name in `want` is present in the copy at `dir`, following
/// links between entries of the directory (`ld.so.cache ->
/// runtime-ld.so.cache`) up to a target outside it.
fn copy_has(dir: &str, want: &[String]) -> bool {
    want.iter().all(|w| {
        let mut name = w.clone();
        for _ in 0..8 {
            let p = format!("{}/{}", dir, name);
            match std::fs::read_link(&p) {
                Ok(t) => match t.to_str() {
                    Some(t) if !t.is_empty() && !t.contains('/') && t != "." && t != ".." => name = t.to_string(),
                    _ => return true,
                },
                Err(_) => return std::fs::symlink_metadata(&p).is_ok(),
            }
        }
        false
    })
}

/// A private copy of the caller's `<run_dir>/<d.rel>` (as the caller sees
/// it, looked up confined to its root without following links) in the new
/// host directory `host_dir`: its symlinks and its regular files (at most
/// [`MAX_LD_CACHE`] bytes each and in all, [`MAX_LD_CACHE_DIR_ENTRIES`]
/// entries; anything else is skipped). The relaunch gets it at the same
/// path over the shared runtime dir, so the cache its own pv-adverb
/// regenerates stays its own: the next relaunch for another runtime
/// cannot replace it, and nor can the caller (docs/spawn.md 5.3).
///
/// A copy taken while another pressure-vessel resets the directory (its
/// `rm -rf`, then `symlinkat`) can lack an entry; it is taken again, at
/// most [`LD_CACHE_COPY_TRIES`] times, while an entry vanished during the
/// copy or an entry the tree's links name (`d.names`, through links
/// between entries) is missing. The last copy is kept, with a warning.
/// Returns false (nothing created) when the caller has no such directory.
pub fn copy_caller_runtime_subdir(
    caller_root: &OwnedFd,
    run_dir: &str,
    d: &LdCacheDir,
    host_dir: &str,
) -> Result<bool> {
    let src_path = format!("{}/{}", run_dir.trim_start_matches('/'), d.rel);
    let Ok(src) = sys::openat2(
        caller_root.as_raw_fd(),
        &src_path,
        libc::O_PATH | libc::O_DIRECTORY,
        sys::RESOLVE_CONFINED,
    ) else {
        return Ok(false);
    };
    let c = util::cstr(host_dir)?;
    let mut attempt = 1;
    loop {
        let names = expose::list_dir(&src, MAX_LD_CACHE_DIR_ENTRIES)?;
        // SAFETY: valid C string.
        if unsafe { libc::mkdir(c.as_ptr(), 0o700) } != 0 {
            return Err(Error::setup(format!("{}: {}", host_dir, util::strerror(util::errno()))));
        }
        let dst = util::open_fd(
            host_dir,
            libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )
        .map_err(|e| Error::setup(format!("{}: {}", host_dir, e)))?;
        let stable = copy_dir_once(&src, &src_path, &names, &dst)?;
        let complete = copy_has(host_dir, &d.names);
        if stable && complete {
            return Ok(true);
        }
        if attempt == LD_CACHE_COPY_TRIES {
            crate::warn(&format!(
                "/{}: still changing or lacking {} after {} copies for the relaunch. Using the last copy",
                src_path,
                d.names.join(", "),
                LD_CACHE_COPY_TRIES
            ));
            return Ok(true);
        }
        crate::debug(&format!(
            "/{}: changed while it was copied (stable={}, complete={}), copying again",
            src_path, stable, complete
        ));
        drop(dst);
        std::fs::remove_dir_all(host_dir).map_err(|e| Error::setup(format!("{}: {}", host_dir, e)))?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        attempt += 1;
    }
}

/// Section A with a custom /usr: the verified tree at /usr, the usr-merge
/// links, `<usr>/etc` entries at /etc (through a read-only bind at
/// /run/flatnix/usr-etc), the caller's own root at /run/parent and, for an
/// FHS caller, the `<glibc>/etc` links to this /etc (fhs::add_glibc_etc_args).
/// Not the `fhs.launcherInits` links: this sandbox runs the caller's
/// runtime, not the package's launchers (architecture.md 6.14).
pub fn add_usr_args(
    bw: &mut Bwrap,
    usr: Exposed,
    parent_fhs: Option<&Fhs>,
    closure: &BTreeSet<String>,
    gpu: &[(String, String)],
) -> Result<()> {
    let dry = bw.dry;
    // links for the usr-merged directories the tree has (any type, no
    // following: flatpak_run_setup_usr_links uses glnx_chaseat NOFOLLOW)
    for name in USRMERGED {
        let present = sys::openat2(
            usr.fd.as_raw_fd(),
            name,
            libc::O_PATH | libc::O_NOFOLLOW,
            sys::RESOLVE_BENEATH_NOLINKS,
        )
        .is_ok()
            || util::lstat_at_is_symlink(usr.fd.as_raw_fd(), name);
        if present {
            bw.add(&["--symlink", &format!("usr/{}", name), &format!("/{}", name)]);
        }
    }
    let etc = sys::openat2(
        usr.fd.as_raw_fd(),
        "etc",
        libc::O_PATH | libc::O_DIRECTORY,
        sys::RESOLVE_BENEATH_NOLINKS,
    )
    .ok();
    let etc_names = match &etc {
        Some(e) => expose::list_dir(e, MAX_USR_ETC)?,
        None => Vec::new(),
    };
    bw.add_fd_arg(
        "--ro-bind-fd",
        "usr",
        if dry { FdSource::Dry } else { FdSource::Owned(usr.fd) },
        Some("/usr"),
    );
    if let Some(e) = etc {
        bw.add_fd_arg(
            "--ro-bind-fd",
            "usr-etc",
            if dry { FdSource::Dry } else { FdSource::Owned(e) },
            Some("/run/flatnix/usr-etc"),
        );
        for n in etc_names.iter().filter(|n| !usr_etc_reserved(n)) {
            bw.add(&[
                "--symlink",
                &format!("/run/flatnix/usr-etc/{}", n),
                &format!("/etc/{}", n),
            ]);
        }
    }
    add_parent_args(bw, parent_fhs, closure, gpu)?;
    // The FHS root's glibc (pressure-vessel takes it over from the graphics
    // provider, /run/parent) reads <glibc>/etc/ld.so.cache: the same links
    // to /etc as in FHS mode, so it finds the runtime's libraries through
    // the runtime's cache, never through a copy of the caller's.
    if let Some(f) = parent_fhs {
        fhs::add_glibc_etc_args(bw, f, closure)?;
    }
    Ok(())
}

/// `/run/parent` (flatpak-run.c "Put the real Flatpak runtime in
/// /run/parent"): the caller's /usr (the FHS root's for FHS apps, else an
/// empty directory), its /etc for FHS apps, the usr-merge links, and on
/// NixOS the store and the graphics drivers the caller's libraries resolve
/// to. Whether this is enough for pressure-vessel's graphics-driver
/// translation is not tested.
pub fn add_parent_args(
    bw: &mut Bwrap,
    parent_fhs: Option<&Fhs>,
    closure: &BTreeSet<String>,
    gpu: &[(String, String)],
) -> Result<()> {
    match parent_fhs.and_then(|f| f.rootfs.as_deref()) {
        Some(rootfs) => {
            if !closure.contains(rootfs) {
                return Err(Error::usage(format!("fhs.rootfs {} is not in storeClosure", rootfs)));
            }
            for name in fhs::TOP_LEVEL.iter().chain(["etc"].iter()) {
                let src = format!("{}/{}", rootfs, name);
                let dest = format!("/run/parent/{}", name);
                let Some(st) = util::lstat(&src) else { continue };
                if st.st_mode & libc::S_IFMT == libc::S_IFLNK {
                    // the root's links are absolute (/usr/lib); under
                    // /run/parent they must stay inside it
                    if let Some(t) = util::readlink(&src) {
                        if let Some(rest) = t.strip_prefix("/usr/") {
                            bw.add(&["--symlink", &format!("usr/{}", rest), &dest]);
                        }
                    }
                } else if util::is_type(&st, libc::S_IFDIR) {
                    bw.add(&["--ro-bind", &src, &dest]);
                }
            }
        }
        None => bw.add(&["--dir", "/run/parent/usr"]),
    }
    bw.add(&["--symlink", "/nix", "/run/parent/nix"]);
    for (host_path, _) in gpu {
        bw.add(&["--symlink", host_path, &format!("/run/parent{}", host_path)]);
    }
    Ok(())
}

/// The app directory of every Flatpak sandbox.
pub const APP_DIR: &str = "/app";

/// Every Flatpak sandbox has `/app`, so callers ask for it as the working
/// directory without looking (Chromium's own Flatpak sandbox code does).
/// flatnix apps have none, and bwrap would fail: an empty one is made.
pub fn add_app_cwd(bw: &mut Bwrap, cwd: Option<&str>) {
    if cwd == Some(APP_DIR) {
        bw.add(&["--dir", APP_DIR]);
    }
}

/// /app and /run/parent/app (flatnix apps have no /app of their own).
pub fn add_app_args(bw: &mut Bwrap, app: App, cwd: Option<&str>) {
    match app {
        App::None => add_app_cwd(bw, cwd),
        App::Empty => {
            bw.add(&["--dir", "/app", "--dir", "/run/parent/app"]);
        }
        App::Tree(t) => {
            let dry = bw.dry;
            bw.add_fd_arg(
                "--ro-bind-fd",
                "app",
                if dry { FdSource::Dry } else { FdSource::Owned(t.fd) },
                Some("/app"),
            );
            bw.add(&["--dir", "/run/parent/app"]);
        }
    }
}

/// An FHS relaunch without a custom /usr runs its command directly (not
/// the init script), so it reuses the caller's ld.so cache: the content of
/// the caller's `/run/flatnix/fhs/ld.so.cache`, looked up confined to its
/// root (regular file, no links, at most 16 MiB) and passed as data (the
/// same app wrote it; it only steers that app's own library lookup). Not
/// bound by fd: bwrap resolves `/proc/self/fd/N` of a bind source on the
/// host, where the caller's private tmpfs does not exist.
pub fn caller_ld_cache(caller_root: &OwnedFd) -> Option<Vec<u8>> {
    let fd = sys::openat2(
        caller_root.as_raw_fd(),
        fhs::CACHE_FILE,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        sys::RESOLVE_CONFINED,
    )
    .ok()?;
    let st = sys::fstat(fd.as_raw_fd()).ok()?;
    if !util::is_type(&st, libc::S_IFREG) || st.st_size > MAX_LD_CACHE {
        return None;
    }
    sys::read_bounded(fd.as_raw_fd(), MAX_LD_CACHE as usize).ok()
}

/// Namespace fds for EXPOSE_PIDS/SHARE_PIDS (docs/spawn.md 5.8), opened
/// from the pidfd-verified caller pid; shared with sandbox mode.
pub fn add_pidns_args(bw: &mut Bwrap, mode: PidMode, caller_root: &OwnedFd, caller_pid: libc::pid_t) -> Result<()> {
    super::sub::add_pidns_args(bw, mode, caller_root, caller_pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_etc_in_relaunch() {
        // the custom /usr's own loader cache is used
        assert!(!usr_etc_reserved("ld.so.cache") && !usr_etc_reserved("ld.so.conf"));
        for n in [
            "passwd",
            "group",
            "machine-id",
            "resolv.conf",
            "ssl",
            "fonts",
            "localtime",
        ] {
            assert!(usr_etc_reserved(n), "{}", n);
        }
        assert!(!usr_etc_reserved("os-release-x") && !usr_etc_reserved("vulkan"));
    }

    #[test]
    fn a_working_directory_of_app_exists() {
        for (cwd, dir) in [
            (Some(APP_DIR), true),
            (Some("/"), false),
            (Some("/app/x"), false),
            (None, false),
        ] {
            let mut bw = Bwrap::new(true);
            add_app_args(&mut bw, App::None, cwd);
            assert_eq!(bw.render_dry() == ["--dir", APP_DIR], dir, "{:?}", cwd);
        }
    }

    #[test]
    fn caller_env_cannot_set_fixed() {
        let mut bw = Bwrap::new(true);
        bw.set_env("PATH", "/usr/bin");
        apply_caller_env(
            &mut bw,
            &[
                ("XDG_RUNTIME_DIR".into(), "/tmp/x".into()),
                ("FLATPAK_ID".into(), "org.evil".into()),
                ("LD_PRELOAD".into(), "/x.so".into()),
                ("DBUS_SESSION_BUS_ADDRESS".into(), "unix:path=/x".into()),
            ],
            &["PATH".into()],
        );
        assert_eq!(bw.env.get("LD_PRELOAD").map(|s| s.as_str()), Some("/x.so"));
        assert!(!bw.env.contains_key("XDG_RUNTIME_DIR"));
        assert!(!bw.env.contains_key("FLATPAK_ID"));
        assert!(!bw.env.contains_key("DBUS_SESSION_BUS_ADDRESS"));
        assert!(!bw.env.contains_key("PATH"));
        // a fixed variable the launch already had keeps its value, whatever
        // the caller sends or unsets
        let mut bw = Bwrap::new(true);
        bw.set_env("WAYLAND_DISPLAY", "wayland-1");
        bw.set_env("DISPLAY", ":0");
        apply_caller_env(
            &mut bw,
            &[("WAYLAND_DISPLAY".into(), "gamescope-0".into())],
            &["DISPLAY".into()],
        );
        assert_eq!(bw.env.get("WAYLAND_DISPLAY").map(|s| s.as_str()), Some("wayland-1"));
        assert_eq!(bw.env.get("DISPLAY").map(|s| s.as_str()), Some(":0"));
    }

    #[test]
    fn caller_display_wins_only_for_granted_sockets() {
        let env: Vec<(String, String)> = [
            ("DISPLAY", ":7"),
            ("DISPLAY", ":1"),
            ("WAYLAND_DISPLAY", "gamescope-0"),
            ("XAUTHORITY", "/tmp/evil"),
            ("WAYLAND_SOCKET", "3"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let d = caller_display(&env, &[]);
        assert_eq!(d.x11.as_deref(), Some(":1"));
        assert_eq!(d.wayland.as_deref(), Some("gamescope-0"));
        // a variable the caller also unsets is not taken
        let u = caller_display(&env, &["DISPLAY".into(), "PATH".into()]);
        assert_eq!(u.x11, None);
        assert_eq!(u.wayland.as_deref(), Some("gamescope-0"));
        assert_eq!(caller_display(&env, &["WAYLAND_DISPLAY".into()]).wayland, None);
        let session = || {
            let mut bw = Bwrap::new(true);
            apply_caller_env(&mut bw, &env, &[]);
            // what the socket set-up gives a launch in this session
            bw.set_env("DISPLAY", ":0");
            bw.set_env("WAYLAND_DISPLAY", "wayland-1");
            bw.set_env("XAUTHORITY", "/run/flatpak/Xauthority");
            bw
        };
        let get = |bw: &Bwrap, k: &str| bw.env.get(k).cloned();
        let mut bw = session();
        assert!(apply_caller_display(&mut bw, &d, true, true, "/run/user/1000"));
        assert_eq!(get(&bw, "DISPLAY").as_deref(), Some(":1"));
        assert_eq!(get(&bw, "WAYLAND_DISPLAY").as_deref(), Some("gamescope-0"));
        assert_eq!(get(&bw, "XAUTHORITY").as_deref(), Some("/run/flatpak/Xauthority"));
        assert!(!bw.env.contains_key("WAYLAND_SOCKET"));
        // no X11 grant: a caller-supplied DISPLAY never appears
        let mut bw = Bwrap::new(true);
        apply_caller_env(&mut bw, &env, &[]);
        assert!(!apply_caller_display(&mut bw, &d, false, false, "/run/user/1000"));
        assert!(!bw.env.contains_key("DISPLAY") && !bw.env.contains_key("WAYLAND_DISPLAY"));
        // no Wayland grant: the session's stays
        let mut bw = session();
        assert!(!apply_caller_display(&mut bw, &d, true, false, "/run/user/1000"));
        assert_eq!(get(&bw, "WAYLAND_DISPLAY").as_deref(), Some("wayland-1"));
        // Wayland granted, but the session has no Wayland socket (an X11
        // session): the caller's nested compositor is taken, as in Flatpak
        let mut bw = Bwrap::new(true);
        apply_caller_env(&mut bw, &env, &[]);
        bw.set_env("DISPLAY", ":0");
        assert!(apply_caller_display(&mut bw, &d, true, true, "/run/user/1000"));
        assert_eq!(get(&bw, "WAYLAND_DISPLAY").as_deref(), Some("gamescope-0"));
        // unusable values are not taken
        for (x, w) in [
            ("nocolon", "../wayland-0"),
            (":x", "/run/user/1000/wayland-0"),
            (":1", ".flatpak"),
            (":1", ""),
        ] {
            let mut bw = session();
            let bad = CallerDisplay {
                x11: Some(x.into()),
                wayland: Some(w.into()),
            };
            assert!(!apply_caller_display(&mut bw, &bad, true, true, "/run/user/1000"));
            assert_eq!(get(&bw, "WAYLAND_DISPLAY").as_deref(), Some("wayland-1"), "{:?}", bad);
            if x != ":1" {
                assert_eq!(get(&bw, "DISPLAY").as_deref(), Some(":0"), "{:?}", bad);
            }
        }
        assert!(!caller_wayland_name_ok(&"w".repeat(200), "/run/user/1000"));
    }

    #[test]
    fn loader_cache_dirs_in_the_runtime_dir() {
        let r = "/run/user/1000";
        assert_eq!(
            runtime_subdir_of("/run/user/1000/pressure-vessel/ldso/ld.so.cache", r).as_deref(),
            Some("pressure-vessel/ldso")
        );
        for bad in [
            "/run/user/1000/ld.so.cache",
            "/run/user/10000/x/ld.so.cache",
            "/run/user/1000/.flatpak/1/ld.so.cache",
            "/run/user/1000/x/../ld.so.cache",
            "/run/user/1000/x//ld.so.cache",
            "/run/user/1000/x/./ld.so.cache",
            "runtime-ld.so.cache",
            "/etc/ld.so.cache",
        ] {
            assert_eq!(runtime_subdir_of(bad, r), None, "{}", bad);
        }
        let base = std::env::temp_dir().join(format!("flatnix-relaunch-ldso-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let usr = base.join("usr");
        std::fs::create_dir_all(usr.join("etc")).unwrap();
        std::os::unix::fs::symlink(format!("{}/pv/ldso/ld.so.cache", r), usr.join("etc/ld.so.cache")).unwrap();
        std::os::unix::fs::symlink(format!("{}/pv/ldso/ld.so.conf", r), usr.join("etc/ld.so.conf")).unwrap();
        let ex = Exposed {
            fd: util::open_fd(
                usr.to_str().unwrap(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
                0,
            )
            .unwrap(),
            dest: usr.to_str().unwrap().into(),
            writable: false,
        };
        let want = LdCacheDir {
            rel: "pv/ldso".into(),
            names: vec!["ld.so.cache".into(), "ld.so.conf".into()],
        };
        assert_eq!(usr_ld_cache_dirs(&ex, r), vec![want.clone()]);
        // a tree whose cache is a plain file keeps the shared runtime dir
        std::fs::remove_file(usr.join("etc/ld.so.cache")).unwrap();
        std::fs::remove_file(usr.join("etc/ld.so.conf")).unwrap();
        std::fs::write(usr.join("etc/ld.so.cache"), b"x").unwrap();
        assert!(usr_ld_cache_dirs(&ex, r).is_empty());

        // the copy: the caller's view (here: this process's root), links
        // and files, nothing else, and nothing when the directory is missing
        let rd = base.join("run");
        let src = rd.join("pv/ldso");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("ld.so.cache"), b"client cache").unwrap();
        std::os::unix::fs::symlink("/etc/runtime-ld.so.conf", src.join("runtime-ld.so.conf")).unwrap();
        std::os::unix::fs::symlink("runtime-ld.so.conf", src.join("ld.so.conf")).unwrap();
        std::fs::create_dir(src.join("subdir")).unwrap();
        let root = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let rds = rd.to_str().unwrap();
        let dst = base.join("private-ldso-0");
        let dsts = dst.to_str().unwrap();
        assert!(copy_caller_runtime_subdir(&root, rds, &want, dsts).unwrap());
        assert_eq!(std::fs::read(dst.join("ld.so.cache")).unwrap(), b"client cache");
        assert_eq!(
            std::fs::read_link(dst.join("ld.so.conf")).unwrap().to_str(),
            Some("runtime-ld.so.conf")
        );
        assert_eq!(
            std::fs::read_link(dst.join("runtime-ld.so.conf")).unwrap().to_str(),
            Some("/etc/runtime-ld.so.conf")
        );
        assert!(!dst.join("subdir").exists());
        // the copy is independent of later changes to the shared directory
        std::fs::write(src.join("ld.so.cache"), b"game cache").unwrap();
        assert_eq!(std::fs::read(dst.join("ld.so.cache")).unwrap(), b"client cache");
        let other = |rel: &str| LdCacheDir {
            rel: rel.into(),
            names: want.names.clone(),
        };
        let missing = base.join("private-ldso-1");
        let ms = missing.to_str().unwrap();
        assert!(!copy_caller_runtime_subdir(&root, rds, &other("nope/ldso"), ms).unwrap());
        assert!(!missing.exists());
        // a link on the way in the caller's view is not followed
        std::os::unix::fs::symlink(&src, rd.join("linked")).unwrap();
        assert!(!copy_caller_runtime_subdir(&root, rds, &other("linked"), ms).unwrap());

        // a copy that lacks an entry the tree names (a concurrent
        // `rm -rf` + `symlinkat`) is taken again and, when it stays
        // incomplete, kept
        assert!(copy_has(dsts, &want.names));
        let mut lacking = want.clone();
        lacking.names.push("gone".into());
        assert!(!copy_has(dsts, &lacking.names));
        let again = base.join("private-ldso-2");
        assert!(copy_caller_runtime_subdir(&root, rds, &lacking, again.to_str().unwrap()).unwrap());
        assert_eq!(std::fs::read(again.join("ld.so.cache")).unwrap(), b"game cache");
        // links between entries are followed in the copy, up to a target
        // outside it; a dangling one or a loop is incomplete
        std::os::unix::fs::symlink("runtime-gone", dst.join("dangling")).unwrap();
        std::os::unix::fs::symlink("loop", dst.join("loop")).unwrap();
        assert!(!copy_has(dsts, &["dangling".into()]));
        assert!(!copy_has(dsts, &["loop".into()]));
        // an entry listed but removed before it is copied: not stable
        let srcfd = util::open_fd(
            src.to_str().unwrap(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap();
        let once = base.join("private-ldso-3");
        std::fs::create_dir(&once).unwrap();
        let oncefd = util::open_fd(
            once.to_str().unwrap(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap();
        let names = vec!["ld.so.cache".to_string(), "vanished".to_string()];
        assert!(!copy_dir_once(&srcfd, "pv/ldso", &names, &oncefd).unwrap());
        assert!(once.join("ld.so.cache").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn bwrap_version_gate() {
        assert_eq!(parse_bwrap_version("bubblewrap 0.13.1\n"), Some((0, 13)));
        assert_eq!(parse_bwrap_version("bubblewrap 0.12.0"), Some((0, 12)));
        assert_eq!(parse_bwrap_version("bubblewrap 0.11.2-1ubuntu1"), Some((0, 11)));
        assert_eq!(parse_bwrap_version("bubblewrap 1.0"), Some((1, 0)));
        for bad in ["", "bwrap 0.13.1", "bubblewrap x.y", "bubblewrap 0"] {
            assert_eq!(parse_bwrap_version(bad), None, "{:?}", bad);
        }
        assert!(parse_bwrap_version("bubblewrap 0.11.2").unwrap() < BWRAP_IN_ROOT_DEST);
        assert!(bwrap_mounts_in_root("/nonexistent/bwrap", false).is_err());
        assert!(bwrap_mounts_in_root("/bin/sh", true).is_err());
    }

    #[test]
    fn usr_tree_args() {
        let base = std::env::temp_dir().join(format!("flatnix-relaunch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let usr = base.join("usr");
        std::fs::create_dir_all(usr.join("lib32")).unwrap();
        std::fs::create_dir_all(usr.join("bin")).unwrap();
        std::fs::create_dir_all(usr.join("etc")).unwrap();
        std::fs::write(usr.join("etc/ld.so.cache"), b"x").unwrap();
        std::fs::write(usr.join("etc/passwd"), b"evil").unwrap();
        std::fs::write(usr.join("etc/vulkan"), b"x").unwrap();
        std::fs::write(usr.join("etc/a\nb"), b"x").unwrap();
        let fd = util::open_fd(
            usr.to_str().unwrap(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap();
        let ex = Exposed {
            fd,
            dest: usr.to_str().unwrap().into(),
            writable: false,
        };
        let mut bw = Bwrap::new(true);
        add_usr_args(
            &mut bw,
            ex,
            None,
            &BTreeSet::new(),
            &[("/run/opengl-driver".into(), "/nix/store/x".into())],
        )
        .unwrap();
        let a = bw.render_dry().join(" ");
        assert!(a.contains("--symlink usr/bin /bin"), "{}", a);
        assert!(a.contains("--symlink usr/lib32 /lib32"), "{}", a);
        assert!(!a.contains("/lib64"), "{}", a);
        assert!(a.contains("--ro-bind-fd {fd:usr} /usr"), "{}", a);
        assert!(a.contains("--ro-bind-fd {fd:usr-etc} /run/flatnix/usr-etc"), "{}", a);
        assert!(
            a.contains("--symlink /run/flatnix/usr-etc/ld.so.cache /etc/ld.so.cache"),
            "{}",
            a
        );
        assert!(a.contains("--symlink /run/flatnix/usr-etc/vulkan /etc/vulkan"), "{}", a);
        assert!(!a.contains("/etc/passwd") && !a.contains("a\nb"), "{}", a);
        assert!(a.contains("--dir /run/parent/usr"), "{}", a);
        assert!(a.contains("--symlink /nix /run/parent/nix"), "{}", a);
        assert!(
            a.contains("--symlink /run/opengl-driver /run/parent/run/opengl-driver"),
            "{}",
            a
        );
        // a non-FHS caller has no glibc of its own to redirect
        assert!(!a.contains("--tmpfs"), "{}", a);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `<glibc>/etc` of the glibc this test program runs with, if it is a
    /// Nix one (`/proc/self/maps`); `None` elsewhere.
    fn own_glibc_etc() -> Option<String> {
        let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
        maps.lines()
            .filter_map(|l| l.split_whitespace().nth(5))
            .filter(|p| p.ends_with("/lib/libc.so.6"))
            .filter_map(util::store_root)
            .map(|r| format!("{}/etc", r))
            .find(|g| std::path::Path::new(g).is_dir())
    }

    #[test]
    fn usr_tree_args_fhs_caller_links_glibc_etc() {
        // pressure-vessel in a relaunch of an FHS app runs the FHS root's
        // glibc: its <glibc>/etc/ld.so.{cache,conf} must lead to this /etc
        // (the runtime's), never to a copy of the caller's cache
        let base = std::env::temp_dir().join(format!("flatnix-relaunch-fhs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let usr = base.join("usr");
        std::fs::create_dir_all(usr.join("lib/x86_64-linux-gnu")).unwrap();
        std::fs::create_dir_all(usr.join("etc")).unwrap();
        std::fs::write(usr.join("etc/ld.so.cache"), b"x").unwrap();
        std::os::unix::fs::symlink(
            "/run/user/1000/pressure-vessel/ldso/ld.so.conf",
            usr.join("etc/ld.so.conf"),
        )
        .unwrap();
        let root = base.join("0000000000000000000000000000000a-x-fhsenv-rootfs");
        std::fs::create_dir_all(root.join("usr/lib64")).unwrap();
        std::fs::create_dir_all(root.join("etc")).unwrap();
        let r = root.to_str().unwrap().to_string();
        let open = || Exposed {
            fd: util::open_fd(
                usr.to_str().unwrap(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
                0,
            )
            .unwrap(),
            dest: usr.to_str().unwrap().into(),
            writable: false,
        };
        let mut fhs = Fhs {
            bin_sh: String::new(),
            usr_bin_env: String::new(),
            rootfs: Some(r.clone()),
            init: Some(r.clone()),
            ld_so_conf: vec!["/usr/lib64".into()],
            glibc_etc: vec![],
            launcher_inits: Default::default(),
            multi_arch: true,
            dropped: vec![],
        };
        let mut closure = BTreeSet::new();
        closure.insert(r.clone());
        // a glibcEtc outside the closure is refused, as in FHS mode
        fhs.glibc_etc = vec!["/nix/store/0000000000000000000000000000000b-glibc-x/etc".into()];
        let mut bw = Bwrap::new(true);
        assert!(add_usr_args(&mut bw, open(), Some(&fhs), &closure, &[]).is_err());
        let Some(g) = own_glibc_etc() else {
            crate::test_skip("no Nix glibc in this process; the <glibc>/etc mounts");
            let _ = std::fs::remove_dir_all(&base);
            return;
        };
        // 64- and 32-bit glibc (a missing directory is skipped)
        let g32 = "/nix/store/0000000000000000000000000000000c-glibc-multi-x/etc".to_string();
        closure.insert(util::store_root(&g).unwrap());
        closure.insert(util::store_root(&g32).unwrap());
        fhs.glibc_etc = vec![g.clone(), g32.clone()];
        let mut bw = Bwrap::new(true);
        add_usr_args(&mut bw, open(), Some(&fhs), &closure, &[]).unwrap();
        let a = bw.render_dry().join(" ");
        assert!(a.contains("--ro-bind-fd {fd:usr} /usr"), "{}", a);
        assert!(
            a.contains("--symlink /run/flatnix/usr-etc/ld.so.cache /etc/ld.so.cache"),
            "{}",
            a
        );
        assert!(
            a.contains("--symlink /run/flatnix/usr-etc/ld.so.conf /etc/ld.so.conf"),
            "{}",
            a
        );
        assert!(
            a.contains(&format!(
                "--tmpfs {g} --symlink /etc/ld.so.conf {g}/ld.so.conf --symlink /etc/ld.so.cache {g}/ld.so.cache"
            )),
            "{}",
            a
        );
        assert!(a.contains(&format!("--remount-ro {}", g)), "{}", a);
        assert!(!a.contains(&g32), "{}", a);
        // no copy of the caller's cache, no FHS-mode cache directory
        assert!(!a.contains("/run/flatnix/fhs"), "{}", a);
        let _ = std::fs::remove_dir_all(&base);
    }
}
