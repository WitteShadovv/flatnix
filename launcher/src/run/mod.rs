// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! flatnix-run: assemble and exec the bwrap sandbox for one profile, in the
//! order of Flatpak's flatpak_run_app() (common/flatpak-run.c,
//! Copyright © 2014-2019 Red Hat, Inc) as adapted by
//! docs/architecture.md 6.3 (sections A-P below).

pub mod advice;
pub mod appdata;
pub mod audit;
pub mod busconf;
pub mod bwrap;
pub mod cli;
pub mod env;
pub mod ephemeral;
pub mod etcfiles;
pub mod exports;
pub mod fallback_x11;
pub mod fhs;
pub mod fonts;
pub mod gate;
pub mod host;
pub mod info;
pub mod instance;
pub mod landlock;
pub mod linktrust;
pub mod messages;
pub mod monitor;
pub mod mountpoints;
pub mod netns;
pub mod nixdaemon;
pub mod notice;
pub mod notify;
pub mod places;
pub mod portal;
pub mod proxy;
pub mod qttheme;
pub mod relaunch;
pub mod sockets;
pub mod storelinks;
pub mod sub;
pub mod supervise;
pub mod theming;
pub mod userdirs;
pub mod wayland;
pub mod x11;
pub mod x11tcp;

#[cfg(test)]
mod host_tests;
#[cfg(test)]
mod refusal_tests;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CString, OsStr, OsString};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use crate::context::*;
use crate::keyfile::KeyFile;
use crate::profile::Profile;
use crate::util::{self, Error, Result};

use self::bwrap::{Bwrap, FdSource};
use self::exports::{ExportError, Exports, Source};
use self::host::HostClosures;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrintFormat {
    Lines,
    Json,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub profile: String,
    pub file_forwarding: bool,
    pub print: Option<PrintFormat>,
    pub with_proxy: bool,
    /// `--project DIR` (cli profiles only, docs/cli-sandbox.md 6.3).
    pub project: Option<String>,
    /// Command and arguments as raw bytes (arguments need not be UTF-8).
    pub command: Vec<OsString>,
    /// [+] `--ephemeral` (run/ephemeral.rs): a fresh data directory for this
    /// launch only, whatever the profile says.
    pub ephemeral: bool,
    /// [+] `flatnix-run --ephemeral <appId> [<arg>...]`: run the profile's
    /// `command.default` with these arguments (`command` is then empty).
    pub default_command_args: Option<Vec<OsString>>,
}

const NSSWITCH: &str = "passwd: files\ngroup: files\nshadow: files\nhosts: files dns\nnetworks: files\nprotocols: files\nservices: files\nethers: files\nrpc: files\n";
const PKCS11_CONF: &str =
    "# Disable user pkcs11 config, because the host modules don't work in the runtime\nuser-config: none\n";
const DEFAULT_SHELL: &str = "/bin/sh";
const SYSFS_DIRS: &[&str] = &["/sys/block", "/sys/bus", "/sys/class", "/sys/dev", "/sys/devices"];
const DRI_DEVICES: &[&str] = &[
    "/dev/dri",
    "/dev/udmabuf",
    "/dev/mali",
    "/dev/mali0",
    "/dev/umplock",
    "/dev/nvidiactl",
    "/dev/nvidia-modeset",
    "/dev/nvidia-uvm",
    "/dev/nvidia-uvm-tools",
    "/dev/kfd",
];
const CA_BUNDLES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/ssl/certs/ca-bundle.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
];

/// User identity and host directories.
struct Host {
    uid: u32,
    gid: u32,
    user: String,
    real_name: String,
    /// `$HOME` when it is absolute, else the passwd home.
    home: String,
    /// [+] The home directory from the user database (getpwuid), whatever
    /// the environment says; empty when there is no entry. The paths whose
    /// files grant or that host services read are below it, so that a
    /// launch whose `$HOME` or `$XDG_DATA_HOME` differs (a terminal with
    /// its own shell rc) cannot leave them unmasked for an app to plant
    /// files the next launch reads.
    pw_home: String,
    /// `$XDG_RUNTIME_DIR` as given.
    runtime_dir: String,
    /// realpath of it (Flatpak's flatpak_get_real_xdg_runtime_dir).
    real_rt: String,
    config_home: String,
    cache_home: String,
    data_home: String,
}

/// The user name, real name and home directory of `uid` in the user
/// database; the home is empty without an entry.
pub(crate) fn getpw(uid: u32) -> (String, String, String) {
    let mut buf = vec![0u8; 16384];
    // SAFETY: zeroed passwd is a valid out-parameter.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: valid buffers.
    let r = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut res) };
    if r != 0 || res.is_null() {
        return (uid.to_string(), "Unknown".into(), String::new());
    }
    // SAFETY: pointers into buf set by getpwuid_r.
    let cs = |p: *const libc::c_char| unsafe {
        if p.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
        }
    };
    let name = cs(pw.pw_name);
    // GLib's g_get_real_name: first gecos field, '&' -> capitalized user name.
    let gecos = cs(pw.pw_gecos);
    let first = gecos.split(',').next().unwrap_or("").to_string();
    let mut cap = name.clone();
    if let Some(f) = cap.get_mut(0..1) {
        f.make_ascii_uppercase();
    }
    let mut real = first.replace('&', &cap);
    if real.is_empty() {
        real = "Unknown".into();
    }
    (name, real, cs(pw.pw_dir))
}

fn group_name(gid: u32) -> Option<String> {
    let mut buf = vec![0u8; 16384];
    // SAFETY: zeroed group is a valid out-parameter.
    let mut gr: libc::group = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::group = std::ptr::null_mut();
    // SAFETY: valid buffers.
    let r = unsafe { libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut res) };
    if r != 0 || res.is_null() {
        return None;
    }
    // SAFETY: gr_name points into buf.
    Some(
        unsafe { std::ffi::CStr::from_ptr(gr.gr_name) }
            .to_string_lossy()
            .into_owned(),
    )
}

fn host_info() -> Result<Host> {
    // SAFETY: trivial syscalls.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let (user, real_name, pw_home) = getpw(uid);
    let home = std::env::var("HOME")
        .ok()
        .filter(|h| h.starts_with('/'))
        .unwrap_or_else(|| pw_home.clone());
    if home.is_empty() {
        return Err(Error::setup("cannot determine the home directory"));
    }
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|r| r.starts_with('/'))
        .ok_or_else(|| Error::setup("XDG_RUNTIME_DIR is not set"))?;
    let real_rt = util::realpath(&runtime_dir)
        .ok_or_else(|| Error::setup(format!("XDG_RUNTIME_DIR {} does not exist", runtime_dir)))?;
    let xdg = |var: &str, def: &str| {
        std::env::var(var)
            .ok()
            .filter(|v| v.starts_with('/'))
            .unwrap_or_else(|| format!("{}/{}", home, def))
    };
    Ok(Host {
        uid,
        gid,
        user,
        real_name,
        config_home: xdg("XDG_CONFIG_HOME", ".config"),
        cache_home: xdg("XDG_CACHE_HOME", ".cache"),
        data_home: xdg("XDG_DATA_HOME", ".local/share"),
        home,
        pw_home,
        runtime_dir,
        real_rt,
    })
}

/// mkdir + open each component with O_NOFOLLOW below `dirfd`
/// (`mkdir_p_open_nofollow_at` / `glnx_chase_and_mkdirat` RESOLVE_BENEATH).
fn mkdir_open_beneath(dirfd: i32, rel: &str, mode: u32) -> std::result::Result<OwnedFd, String> {
    let rel = rel.trim_start_matches('/');
    let mut cur: Option<OwnedFd> = None;
    let comps: Vec<&str> = rel.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    if comps.is_empty() {
        return util::openat_fd(dirfd, ".", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
            .map_err(|e| e.to_string());
    }
    for c in comps {
        if c == ".." {
            return Err("'..' not supported in --persist paths".into());
        }
        let base = cur.as_ref().map(|f| f.as_raw_fd()).unwrap_or(dirfd);
        let cc = CString::new(c).map_err(|_| "NUL in path".to_string())?;
        // SAFETY: valid dirfd and C string.
        if unsafe { libc::mkdirat(base, cc.as_ptr(), mode) } != 0 && util::errno() != libc::EEXIST {
            return Err(format!("mkdir {}: {}", c, std::io::Error::last_os_error()));
        }
        let fd = util::openat_fd(
            base,
            c,
            libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )
        .map_err(|e| {
            if util::lstat_at_is_symlink(base, c) {
                format!("Symbolic link \"{}\" not allowed to avoid sandbox escape", c)
            } else {
                format!("openat({}): {}", c, e)
            }
        })?;
        cur = Some(fd);
    }
    Ok(cur.unwrap())
}

/// Create the directory `path` (a real path) and those above it. No link is
/// followed that appears meanwhile.
fn mkdir_real(path: &str, mode: u32) -> std::result::Result<(), String> {
    let root = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).map_err(|e| e.to_string())?;
    mkdir_open_beneath(root.as_raw_fd(), path, mode).map(|_| ())
}

/// Open `rel` below `dirfd` without following a symbolic link in any
/// component (O_PATH). `want_dir`: the last component must be a directory
/// too. Used for the bind sources of `projectReadOnly`.
fn open_beneath(dirfd: i32, rel: &str, want_dir: bool) -> std::result::Result<OwnedFd, String> {
    let comps: Vec<&str> = rel.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    if comps.is_empty() || comps.contains(&"..") {
        return Err(format!("invalid path {:?}", rel));
    }
    let mut cur: Option<OwnedFd> = None;
    for (i, c) in comps.iter().enumerate() {
        let last = i + 1 == comps.len();
        let base = cur.as_ref().map(|f| f.as_raw_fd()).unwrap_or(dirfd);
        let mut flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        if !last || want_dir {
            flags |= libc::O_DIRECTORY;
        }
        let fd = util::openat_fd(base, c, flags, 0).map_err(|e| {
            if util::lstat_at_is_symlink(base, c) {
                format!("{} is a symbolic link", c)
            } else {
                format!("{}: {}", c, e)
            }
        })?;
        // O_PATH|O_NOFOLLOW opens a link itself instead of failing
        // SAFETY: zeroed stat is a valid out-parameter.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: fd is open, st is a valid out-parameter.
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 || util::is_type(&st, libc::S_IFLNK) {
            return Err(format!("{} is a symbolic link", c));
        }
        cur = Some(fd);
    }
    cur.ok_or_else(|| "empty path".to_string())
}

/// `flatpak_run_add_dconf_args` (dconf.rs): the host's dconf defaults and
/// locks for the app at `/etc/glib-2.0/settings`, and on the first start
/// the user's values under its `migrate-path` into its keyfile. `app_dir`:
/// the app's data directory (`~/.var/app/<appId>`, or the ephemeral one),
/// `None` in a dry run. Nothing here fails the launch: a problem is a
/// warning, and the app starts without the files.
fn add_dconf_args(bw: &mut Bwrap, ctx: &Context, app_id: &str, h: &Host, app_dir: Option<&OwnedFd>) {
    let paths = ctx
        .dconf
        .get("paths")
        .map(|p| crate::dconf::paths_list(p))
        .unwrap_or_default();
    let migrate = ctx.dconf.get("migrate-path").map(String::as_str);
    let env = crate::dconf::Env::from_env(h.uid, &h.config_home, &h.runtime_dir);
    let mut warnings = Vec::new();
    let engine = crate::dconf::Engine::open(&env, &mut warnings);
    let data = crate::dconf::data_for_app(&engine, app_id, &paths, migrate);
    for w in &warnings {
        crate::warn(w);
    }
    let d = match data {
        Ok(d) => d,
        Err(e) => {
            crate::warn(&format!(
                "dconf: {}. The app gets no dconf defaults, locks or settings",
                e
            ));
            return;
        }
    };
    // the entry's own oddities (a migrate-path of another app, a path that
    // is neither a key nor a directory): nothing the user can fix
    for w in &d.warnings {
        crate::debug(w);
    }
    if !d.defaults.is_empty() {
        bw.add_data(
            "dconf-defaults",
            d.defaults.as_bytes(),
            "/etc/glib-2.0/settings/defaults",
        );
    }
    if !d.locks.is_empty() {
        bw.add_data("dconf-locks", d.locks.as_bytes(), "/etc/glib-2.0/settings/locks");
    }
    if let (Some(_), Some(dir), false) = (migrate, app_dir, d.values.is_empty()) {
        match write_dconf_keyfile(dir.as_raw_fd(), d.values.as_bytes()) {
            Ok(true) => crate::debug("dconf: wrote the user's settings to config/glib-2.0/settings/keyfile"),
            Ok(false) => {}
            Err(e) => crate::warn(&format!("dconf: not writing the app's settings keyfile: {}", e)),
        }
    }
}

/// Write `config/glib-2.0/settings/keyfile` below the app's data directory
/// unless something (a file, a link, anything) is there already:
/// `Ok(false)`. Without following a symlink the app could have planted:
/// each directory is opened with O_NOFOLLOW, and the file is created
/// under a temporary name and renamed into place without replacing.
fn write_dconf_keyfile(app_dir: i32, data: &[u8]) -> std::result::Result<bool, String> {
    const REL: &str = "config/glib-2.0/settings";
    let dir = mkdir_open_beneath(app_dir, REL, 0o700)?;
    let dfd = dir.as_raw_fd();
    let name = CString::new("keyfile").map_err(|e| e.to_string())?;
    // SAFETY: zeroed stat is a valid out-parameter; dfd and name are valid.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dfd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } == 0 {
        return Ok(false);
    }
    if util::errno() != libc::ENOENT {
        return Err(format!("{}/keyfile: {}", REL, std::io::Error::last_os_error()));
    }
    let tmp_name = format!(".keyfile.flatnix-{}-{:08x}", std::process::id(), util::random_u32());
    let tmp = CString::new(tmp_name.as_str()).map_err(|e| e.to_string())?;
    let fd = util::openat_fd(
        dfd,
        &tmp_name,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0o600,
    )
    .map_err(|e| format!("{}/{}: {}", REL, tmp_name, e))?;
    let unlink_tmp = || {
        // SAFETY: valid dirfd and C string.
        unsafe { libc::unlinkat(dfd, tmp.as_ptr(), 0) };
    };
    if let Err(e) = util::write_all(fd.as_raw_fd(), data) {
        unlink_tmp();
        return Err(format!("{}/{}: {}", REL, tmp_name, e));
    }
    drop(fd);
    // SAFETY: valid dirfds and C strings; renameat2 with RENAME_NOREPLACE.
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            dfd,
            tmp.as_ptr(),
            dfd,
            name.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r != 0 {
        let e = util::errno();
        unlink_tmp();
        return if e == libc::EEXIST {
            Ok(false)
        } else {
            Err(format!("{}/keyfile: {}", REL, util::strerror(e)))
        };
    }
    Ok(true)
}

/// `flatpak_get_timezone`.
fn host_timezone() -> String {
    if let Some(link) = util::resolve_link("/etc/localtime") {
        let canonical = util::canonicalize_filename(&link);
        let mut tzdirs: Vec<String> = Vec::new();
        if let Ok(t) = std::env::var("TZDIR") {
            tzdirs.push(t);
        }
        tzdirs.push("/usr/share/zoneinfo".into());
        tzdirs.push("/etc/zoneinfo".into());
        for tzdir in tzdirs {
            if let Some(rest) = canonical.strip_prefix(&tzdir) {
                let rest = rest.trim_start_matches('/');
                if !rest.is_empty() {
                    return rest.to_string();
                }
            }
        }
        // NixOS: /etc/localtime -> /etc/zoneinfo/Area/City (chain)
        if let Some(i) = canonical.find("/zoneinfo/") {
            return canonical[i + 10..].to_string();
        }
    }
    if let Some(s) = util::read_to_string("/etc/timezone") {
        return s.trim_end().to_string();
    }
    "UTC".into()
}

fn host_tzdir() -> Option<String> {
    let cands = [
        std::env::var("TZDIR").ok(),
        Some("/etc/zoneinfo".into()),
        Some("/usr/share/zoneinfo".into()),
    ];
    cands
        .into_iter()
        .flatten()
        .find_map(|d| util::realpath(&d).filter(|r| util::is_dir(r)))
}

/// [+] Open a seccomp filter of the profile's `seccomp.filtersDir`. A
/// missing, unreadable, empty or truncated filter is a hard error: a launch
/// never falls back to another filter or to none (bwrap would reject an
/// empty program only at run time, and `--print-bwrap-args` not at all).
pub(crate) fn open_seccomp_filter(path: &str) -> Result<OwnedFd> {
    let fd = util::open_fd(path, libc::O_RDONLY | libc::O_CLOEXEC, 0)
        .map_err(|e| Error::setup(format!("seccomp filter {}: {}", path, e)))?;
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: fd is open, st is a valid out-parameter.
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return Err(Error::setup(format!(
            "seccomp filter {}: {}",
            path,
            std::io::Error::last_os_error()
        )));
    }
    // a BPF program is a non-empty array of 8-byte `struct sock_filter`
    let size = st.st_size;
    if !util::is_type(&st, libc::S_IFREG) || size <= 0 || size % 8 != 0 {
        return Err(Error::setup(format!(
            "seccomp filter {}: not a BPF program (a regular file of a non-zero multiple of 8 bytes, {} bytes)",
            path, size
        )));
    }
    Ok(fd)
}

/// [+] The flatnix-only filter that `options.ioUring = "deny"` stacks on
/// top of Flatpak's (seccomp/filters.nix), relative to `seccomp.filtersDir`.
pub(crate) const NO_IO_URING_FILTER: &str = "stacked/no-io-uring.bpf";

/// [+] The seccomp filter files of a sandbox: Flatpak's
/// `<filtersDir>/<name>.bpf`, and with `options.ioUring = "deny"` the
/// stacked `<filtersDir>/stacked/no-io-uring.bpf` (docs/security-tradeoffs.md
/// 1.5). Spawn sub-sandboxes get the same stacked filter as their caller,
/// because they are built from the caller's profile.
pub(crate) fn seccomp_filter_paths(profile: &Profile, name: &str) -> (String, Option<String>) {
    let dir = &profile.seccomp.filters_dir;
    (
        format!("{}/{}.bpf", dir, name),
        profile
            .io_uring_denied()
            .then(|| format!("{}/{}", dir, NO_IO_URING_FILTER)),
    )
}

/// [+] The opened filters of `seccomp_filter_paths`: a missing stacked
/// filter stops the launch like a missing Flatpak one.
pub(crate) struct SeccompFilters {
    flatpak: OwnedFd,
    stacked: Option<OwnedFd>,
}

pub(crate) fn open_seccomp_filters(profile: &Profile, name: &str) -> Result<SeccompFilters> {
    let (flatpak, stacked) = seccomp_filter_paths(profile, name);
    crate::debug(&format!(
        "seccomp filter {}{}",
        flatpak,
        stacked.as_deref().map(|s| format!(" + {}", s)).unwrap_or_default()
    ));
    Ok(SeccompFilters {
        flatpak: open_seccomp_filter(&flatpak)?,
        stacked: stacked.as_deref().map(open_seccomp_filter).transpose()?,
    })
}

impl SeccompFilters {
    /// Add the filters to the bwrap argv. Flatpak's alone goes through
    /// `--seccomp`, as in Flatpak. bwrap refuses `--seccomp` together with
    /// `--add-seccomp-fd`, so with a stacked filter both go through
    /// `--add-seccomp-fd`, Flatpak's first. The kernel runs every loaded
    /// filter and the strictest result wins, so Flatpak's rules apply
    /// unchanged either way.
    pub(crate) fn add_to(self, bw: &mut Bwrap) {
        add_seccomp_args(bw, FdSource::Owned(self.flatpak), self.stacked.map(FdSource::Owned));
    }
}

fn add_seccomp_args(bw: &mut Bwrap, flatpak: FdSource, stacked: Option<FdSource>) {
    match stacked {
        None => bw.add_fd_arg("--seccomp", "seccomp", flatpak, None),
        Some(s) => {
            bw.add_fd_arg("--add-seccomp-fd", "seccomp", flatpak, None);
            bw.add_fd_arg("--add-seccomp-fd", "seccomp-no-io-uring", s, None);
        }
    }
}

/// Resolve the command (profile-schema.md 2, acceptance rule).
/// Returns the resolved executable and the remaining (raw) arguments.
fn resolve_command(p: &Profile, argv: &[OsString], closure: &BTreeSet<String>) -> Result<(String, Vec<OsString>)> {
    let cmd: Vec<OsString> = if argv.is_empty() {
        p.command.default.iter().map(OsString::from).collect()
    } else {
        argv.to_vec()
    };
    let Some(first) = cmd.first() else {
        return Err(Error::usage("no command given and command.default is empty"));
    };
    let c0 = first
        .to_str()
        .ok_or_else(|| Error::usage(format!("command {:?} is not valid UTF-8", first)))?
        .to_string();
    let args = cmd[1..].to_vec();
    #[cfg(feature = "probe-hook")]
    {
        if let Ok(probe) = std::env::var("FLATNIX_PROBE") {
            if c0 == probe {
                return Ok((c0, args));
            }
        }
    }
    let resolved = if c0.contains('/') {
        if !c0.starts_with('/') {
            return Err(Error::usage(format!(
                "command {:?} must be absolute or a bare name",
                c0
            )));
        }
        // Normalize `..` first, so the closure check sees the real target.
        util::canonicalize_filename(&c0)
    } else {
        p.command
            .path
            .iter()
            .map(|d| format!("{}/{}", d, c0))
            .find(|f| util::is_regular(f))
            .ok_or_else(|| Error::notfound(format!("{}: command not found in command.path", c0)))?
    };
    let root = util::store_root(&resolved)
        .ok_or_else(|| Error::usage(format!("refusing command {} (not a store path)", resolved)))?;
    if !closure.contains(&root) {
        return Err(Error::usage(format!(
            "refusing command {} (store root {} not in storeClosure)",
            resolved, root
        )));
    }
    if !util::exists(&resolved) {
        return Err(Error::notfound(format!("{}: no such file", resolved)));
    }
    let args = with_extra_args(p, &resolved, args);
    with_wrapper(p, resolved, args, closure)
}

/// `command.wrapper` (docs/spawn.md 6.2): when the command is one of the
/// group's own programs, the wrapper programs go in front of it
/// (`wrapper[0] wrapper[1..] <command> <extraArgs> <args>`). Every entry must
/// be in the store closure, like the command itself.
fn with_wrapper(
    p: &Profile,
    resolved: String,
    args: Vec<OsString>,
    closure: &BTreeSet<String>,
) -> Result<(String, Vec<OsString>)> {
    let c = &p.command;
    if c.wrapper.is_empty() || !c.binaries.values().any(|b| *b == resolved) {
        return Ok((resolved, args));
    }
    for w in &c.wrapper {
        let in_closure = util::store_root(w).is_some_and(|r| closure.contains(&r));
        if !in_closure {
            return Err(Error::usage(format!(
                "refusing command.wrapper {} (not in storeClosure)",
                w
            )));
        }
    }
    let mut out: Vec<OsString> = c.wrapper[1..].iter().map(OsString::from).collect();
    out.push(OsString::from(resolved));
    out.extend(args);
    Ok((c.wrapper[0].clone(), out))
}

/// `command.extraArgs` go right after the command, before the caller's
/// arguments, but only when the command is one of the group's own programs
/// (`command.binaries`): a shell or helper started in the same sandbox gets
/// the caller's arguments unchanged (profile-schema.md 2).
fn with_extra_args(p: &Profile, resolved: &str, args: Vec<OsString>) -> Vec<OsString> {
    let c = &p.command;
    if c.extra_args.is_empty() || !c.binaries.values().any(|b| b == resolved) {
        return args;
    }
    c.extra_args.iter().map(OsString::from).chain(args).collect()
}

pub(crate) fn read_store_closure(p: &Profile) -> Result<BTreeSet<String>> {
    let data = std::fs::read_to_string(&p.store_closure)
        .map_err(|e| Error::usage(format!("cannot read storeClosure {}: {}", p.store_closure, e)))?;
    let mut set = BTreeSet::new();
    for line in data.lines() {
        if line.is_empty() {
            continue;
        }
        if !util::is_store_root(line) {
            return Err(Error::usage(format!(
                "storeClosure {}: invalid line {:?}",
                p.store_closure, line
            )));
        }
        if util::lstat(line).is_none() {
            return Err(Error::usage(format!(
                "storeClosure path {} is missing (garbage-collected?)",
                line
            )));
        }
        set.insert(line.to_string());
    }
    let f = &p.fhs;
    let mut need: Vec<(&str, &str)> = vec![("fhs.binSh", &f.bin_sh), ("fhs.usrBinEnv", &f.usr_bin_env)];
    if let (Some(r), Some(i)) = (&f.rootfs, &f.init) {
        need.push(("fhs.rootfs", r));
        need.push(("fhs.init", i));
    }
    for (what, path) in need {
        let r = util::store_root(path).unwrap_or_default();
        if !set.contains(&r) {
            return Err(Error::usage(format!("{} {} is not in storeClosure", what, path)));
        }
    }
    Ok(set)
}

/// extraBinds expansion (`~/`, `$XDG_RUNTIME_DIR/`).
fn expand_bind_path(s: &str, h: &Host, sandbox: bool) -> String {
    if let Some(r) = s.strip_prefix("~/") {
        format!("{}/{}", h.home, r)
    } else if let Some(r) = s.strip_prefix("$XDG_RUNTIME_DIR/") {
        if sandbox {
            format!("/run/user/{}/{}", h.uid, r)
        } else {
            format!("{}/{}", h.real_rt, r)
        }
    } else {
        s.to_string()
    }
}

/// Entries of the runtime directory an extraBinds source may not be at or
/// under (`bindRules.runtimeSecret` and `runtimeSecretPrefixes` of
/// modules/common-options.nix): instance data, other apps' data and the raw
/// sockets the launcher only exposes filtered.
const RUNTIME_SECRETS: &[&str] = &[
    ".flatpak",
    ".flatpak-helper",
    ".dbus-proxy",
    ".flatnix",
    "bus",
    "systemd",
    "at-spi",
    "doc",
    "app",
];
const RUNTIME_SECRET_PREFIXES: &[&str] = &["wayland-"];
/// Host paths an extraBinds source may not be at, under or above
/// (`bindRules.sysSecret`).
const SYSTEM_SECRETS: &[&str] = &[
    "/run/dbus",
    "/run/systemd",
    "/run/flatpak",
    "/proc",
    "/nix/var",
    "/tmp/.X11-unix",
];

/// [+] The launch-time half of the modules' extraBinds source rules
/// (`bindRules`; the evaluation-time check is lexical and cannot see
/// symbolic links or an absolute spelling of `$HOME` or
/// `$XDG_RUNTIME_DIR`). `src_real` is the source's realpath. Returns the
/// protected path it reaches: one of the paths above or `~/.var/app`, by
/// being at or under it, or by being above it (a bind of a parent shows
/// everything below).
fn secret_bind_source(src_real: &str, h: &Host) -> Option<String> {
    // /var/run is /run (also where /var/run does not exist)
    let src_real = &match src_real.strip_prefix("/var/run") {
        Some(r) if r.is_empty() || r.starts_with('/') => format!("/run{}", r),
        _ => src_real.to_string(),
    };
    let reaches = |p: &str| util::has_path_prefix(src_real, p) || util::has_path_prefix(p, src_real);
    // the whole runtime directory, or above it
    let rts: Vec<String> = [h.real_rt.clone(), h.runtime_dir.clone()]
        .into_iter()
        .chain(util::realpath(&h.runtime_dir))
        .collect();
    for rt in &rts {
        if util::has_path_prefix(rt, src_real) {
            return Some(rt.clone());
        }
        let Some(rest) = src_real.strip_prefix(rt.trim_end_matches('/')) else {
            continue;
        };
        let Some(first) = rest
            .strip_prefix('/')
            .and_then(|r| r.split('/').find(|c| !c.is_empty()))
        else {
            continue;
        };
        if RUNTIME_SECRETS.contains(&first) || RUNTIME_SECRET_PREFIXES.iter().any(|p| first.starts_with(p)) {
            return Some(format!("{}/{}", rt, first));
        }
    }
    for s in SYSTEM_SECRETS {
        for p in std::iter::once(s.to_string()).chain(util::realpath(s)) {
            if reaches(&p) {
                return Some(p);
            }
        }
    }
    // ~/.var/app (other apps' data): at or above ~/.var, or under ~/.var/app
    for home in std::iter::once(h.home.clone()).chain(homes_real(h)) {
        let var = format!("{}/.var", home.trim_end_matches('/'));
        if util::has_path_prefix(&var, src_real) || util::has_path_prefix(src_real, &format!("{}/app", var)) {
            return Some(format!("{}/app", var));
        }
    }
    None
}

/// [+] The user's home directories, resolved: `$HOME` and, when a launch's
/// environment names another one, the home of the user database. The other
/// launches keep their data below that one, so export_context hides it there
/// too, and no bind or project may show it.
fn homes_real(h: &Host) -> Vec<String> {
    let mut v = vec![util::realpath(&h.home).unwrap_or_else(|| h.home.clone())];
    if h.pw_home.starts_with('/') {
        let pw = realpath_existing_prefix(&h.pw_home);
        if !v.contains(&pw) {
            v.push(pw);
        }
    }
    v
}

/// architecture.md 6.11: forbidden extraBinds destinations / sources.
fn check_extra_bind(src: &str, dest: &str, mode: &str, h: &Host, closure: &BTreeSet<String>) -> Result<()> {
    let dest_c = util::canonicalize_filename(dest);
    let fl_rt = format!("/run/user/{}/.flatpak", h.uid);
    if dest_c == "/" {
        return Err(Error::usage("extraBinds: destination / is forbidden"));
    }
    for f in ["/.flatpak-info", "/proc", "/run/flatpak", "/run/host", fl_rt.as_str()] {
        if util::has_path_prefix(&dest_c, f) {
            return Err(Error::usage(format!("extraBinds: destination {} is forbidden", dest)));
        }
    }
    if util::has_path_prefix(&dest_c, "/nix") {
        let ok = mode == "ro"
            && util::store_root(&dest_c)
                .map(|r| closure.contains(&r) || dest_c == src)
                .unwrap_or(false);
        if !ok {
            return Err(Error::usage(format!(
                "extraBinds: destination {} under /nix is forbidden",
                dest
            )));
        }
    }
    if mode == "dev" && !util::has_path_prefix(&dest_c, "/dev") {
        return Err(Error::usage("extraBinds: mode dev is only allowed for /dev/*"));
    }
    // A source that does not exist yet (`create`) is judged by where it
    // would be created: through the links of its existing ancestors.
    check_bind_source(src, &realpath_existing_prefix(src), h).map_err(Error::usage)
}

/// The source rules of `check_extra_bind`, for source `src` at the real path
/// `src_real`.
fn check_bind_source(src: &str, src_real: &str, h: &Host) -> std::result::Result<(), String> {
    if let Some(what) = secret_bind_source(src_real, h) {
        return Err(format!(
            "extraBinds: source {} (resolved to {}) is at, under or above {}, which is never bound",
            src, src_real, what
        ));
    }
    if let Some(ov) = user_overrides_real(h) {
        if util::has_path_prefix(src_real, &ov) {
            return Err(format!(
                "extraBinds: source {} is in the permission override directory {}, which is never exported",
                src, ov
            ));
        }
    }
    Ok(())
}

/// The opened source of an extraBinds or cli `binds` entry
/// (`Exports::source`). In a dry run a source that does not exist is shown
/// as given.
fn bind_source(
    ex: &Exports,
    src: &str,
    mode: FsMode,
    dry: bool,
    check: &dyn Fn(&str, bool) -> std::result::Result<(), String>,
) -> std::result::Result<Source, ExportError> {
    match ex.source(src, mode, dry, check) {
        Ok(s) if dry => Ok(Source {
            path: src.to_string(),
            ..s
        }),
        Err(ExportError::NotFound(_)) if dry => Ok(Source {
            path: src.to_string(),
            fd: None,
        }),
        r => r,
    }
}

/// Tell the exports which host paths the profile's binds and the devices of
/// `ctx` make writable. And which paths later read-only mounts cover
/// (`Exports::shows_all`).
fn writable_binds(ctx: &Context, p: &Profile, h: &Host, ex: &mut Exports) {
    // whatever their conditions say now: they may have held in an earlier launch
    let devices = |met: bool| ctx.compute_allowed(&mut |_| met).devices;
    if (devices(true) | devices(false)) & (DEVICE_SHM | DEVICE_ALL) != 0 {
        ex.also_writable("/dev/shm");
    }
    // a bind shows something else than an export of its destination would,
    // unless it is a writable one of the same path
    let mut overlay = |dest: &Option<String>, src: &str, same: bool| {
        let src = expand_bind_path(src, h, false);
        let dest = dest.as_deref().map_or(src.clone(), |d| expand_bind_path(d, h, false));
        if !same || util::canonicalize_filename(&dest) != util::canonicalize_filename(&src) {
            ex.add_overlaid(&dest);
        }
    };
    for b in &p.permissions.extra_binds {
        overlay(&b.dest, &b.src, b.mode != "ro");
    }
    for b in p.cli.iter().flat_map(|c| &c.binds) {
        overlay(&b.dest, &b.src, b.mode == "rw" && b.read_only.is_empty());
    }
    for b in p.permissions.extra_binds.iter().filter(|b| b.mode != "ro") {
        ex.also_writable(&expand_bind_path(&b.src, h, false));
    }
    for b in p.cli.iter().flat_map(|c| &c.binds).filter(|b| b.mode == "rw") {
        ex.also_writable(&expand_bind_path(&b.src, h, false));
    }
}

/// [+] The host's D-Bus interface directories, where xdg-desktop-portal
/// installs its interface files: `$XDG_DATA_DIRS` and the NixOS system
/// profile, each with `dbus-1/interfaces` (proxy::host_portal_interfaces).
fn portal_interface_dirs() -> Vec<String> {
    let xdd = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut dirs: Vec<String> = Vec::new();
    for d in xdd.split(':').chain(std::iter::once("/run/current-system/sw/share")) {
        let s = format!("{}/dbus-1/interfaces", d.trim_end_matches('/'));
        if d.starts_with('/') && !dirs.contains(&s) {
            dirs.push(s);
        }
    }
    dirs
}

/// [+] The user's runtime override directory:
/// `.local/share/flatnix/overrides` below the passwd home, not below the
/// launch's `$XDG_DATA_HOME` or `$HOME`. Every launch masks this one
/// place, so a launch whose environment differs (a terminal whose shell
/// start-up file sets `$XDG_DATA_HOME`) cannot leave the directory that
/// another launch reads writable. `None` without an absolute passwd home:
/// then only /etc/flatnix/overrides is read.
fn user_overrides_dir(h: &Host) -> Option<String> {
    h.pw_home
        .starts_with('/')
        .then(|| format!("{}/.local/share/flatnix/overrides", h.pw_home.trim_end_matches('/')))
}

/// [+] The user override directory every launch masks: the one
/// [`user_overrides_dir`] reads, or without a passwd home the one below
/// `$XDG_DATA_HOME` (nothing is read then, but a later launch whose user
/// database answers may read the same place).
fn masked_overrides_dir(h: &Host) -> String {
    user_overrides_dir(h).unwrap_or_else(|| format!("{}/flatnix/overrides", h.data_home))
}

/// [+] Hide `path` where an export shows it, in either spelling: as given,
/// or resolved (the passwd home and `$HOME` may name one directory through
/// different links). Elsewhere only below /run/host/root.
fn hide_where_visible(ex: &mut Exports, path: &str) -> Option<(String, ExportError)> {
    let real = realpath_existing_prefix(path);
    let shown = [path, real.as_str()].into_iter().find(|p| ex.path_is_visible(p));
    match shown {
        Some(p) => {
            let p = p.to_string();
            ex.add_path_hidden(&p).err().map(|e| (p, e))
        }
        None => {
            ex.hide_below_host_root(path);
            None
        }
    }
}

/// [+] The runtime override directories in application order
/// (overrides::apply).
fn user_override_dirs(h: &Host) -> Vec<String> {
    crate::overrides::default_dirs(user_overrides_dir(h).as_deref())
}

/// [+] Flatpak's user directories that host services read. The permission
/// store's database is always in `$XDG_DATA_HOME/flatpak`, Flatpak's override
/// files and installation in `$FLATPAK_USER_DIR` when it is set. A session
/// with another environment uses the default below the passwd home. Each is
/// hidden in every launch (export_context).
fn user_flatpak_dirs(h: &Host) -> Vec<String> {
    let mut v = vec![format!("{}/flatpak", h.data_home)];
    let named = std::env::var("FLATPAK_USER_DIR").ok();
    let default = format!("{}/.local/share/flatpak", h.pw_home.trim_end_matches('/'));
    for d in named.into_iter().chain([default]) {
        if d.starts_with('/') && !v.iter().any(|x| same_path(x, &d)) {
            v.push(d);
        }
    }
    v
}

/// Whether `a` and `b` name one directory: by realpath when both exist.
fn same_path(a: &str, b: &str) -> bool {
    match (util::realpath(a), util::realpath(b)) {
        (Some(x), Some(y)) => x == y,
        _ => util::canonicalize_filename(a) == util::canonicalize_filename(b),
    }
}

/// [+] Override files for `app_id` (or `global`) in
/// `$XDG_DATA_HOME/flatnix/overrides` when that is not the directory
/// [`user_overrides_dir`] reads: named once per launch, with where they
/// belong, rather than ignored in silence. flatnix up to 0.3.1 read them
/// there; whoever wrote them may have been a sandboxed app.
fn ignored_overrides_notice(h: &Host, app_id: &str) -> Option<String> {
    let old = format!("{}/flatnix/overrides", h.data_home);
    let new = user_overrides_dir(h);
    if new.as_deref().is_some_and(|n| same_path(n, &old)) {
        return None;
    }
    let found: Vec<String> = ["global", app_id]
        .iter()
        .map(|n| format!("{}/{}", old, n))
        .filter(|p| util::lstat(p).is_some())
        .collect();
    if found.is_empty() {
        return None;
    }
    let to = match &new {
        Some(n) => format!("only from {}", n),
        None => "only from /etc/flatnix/overrides here (the user database has no home directory)".into(),
    };
    Some(format!(
        "runtime overrides: not applying {}: flatnix reads the user's override files {}, \
         whatever $XDG_DATA_HOME is (here {}). Check that you wrote them (an app that could write \
         this directory may have), then move them there",
        found.join(", "),
        to,
        h.data_home
    ))
}

/// [+] realpath of the user's runtime override directory, if it exists.
fn user_overrides_real(h: &Host) -> Option<String> {
    util::realpath(&masked_overrides_dir(h))
}

/// The directories that every launch creates in an app's data directory
/// (flatpak_ensure_data_dir).
const DATA_SUBDIRS: &[&str] = &[
    "data",
    "cache",
    "cache/fontconfig",
    "cache/tmp",
    "config",
    ".local/state",
];

/// [+] A directory that every launch hides (export_context), and the mode to
/// create it with.
type Hidden = (String, u32);

/// [+] Those that a bind may hold: the runtime override directory and
/// Flatpak's user directories.
fn hidden_config(h: &Host) -> Vec<Hidden> {
    std::iter::once((masked_overrides_dir(h), 0o700))
        .chain(user_flatpak_dirs(h).into_iter().map(|d| (d, 0o755)))
        .collect()
}

/// [+] All of them: also the data of the apps and tools. A bind is refused
/// at its usual place (secret_bind_source, cli::refused_bind_source).
fn hidden_all(h: &Host) -> Vec<Hidden> {
    let data = [&h.home, &h.pw_home]
        .into_iter()
        .filter(|home| home.starts_with('/'))
        .flat_map(|home| [(".var/app", 0o755), (".var/cli", 0o700)].map(|(d, m)| (util::build_filename(home, d), m)));
    hidden_config(h).into_iter().chain(data).collect()
}

/// [+] Where the directories `hidden` are or would be created.
fn places(hidden: &[Hidden]) -> Vec<String> {
    let mut v: Vec<String> = hidden.iter().map(|(p, _)| realpath_existing_prefix(p)).collect();
    v.sort();
    v.dedup();
    v
}

/// [+] Why the directories `hidden` cannot all be hidden from a sandbox that
/// can write below `dir` (a real path), or `None` when they can. A mask
/// covers a directory. A link on the way to it stays a link, which the
/// sandbox could rename, and a missing directory is one it could create,
/// each with its own content for the host to read. A missing one is created
/// here, unless `dry`. `created`: what the launch creates later.
fn cannot_hide(hidden: &[Hidden], dir: &str, created: &[String], dry: bool) -> Option<String> {
    hidden
        .iter()
        .find_map(|(path, mode)| cannot_hide_path(path, *mode, dir, created, dry))
}

/// [`cannot_hide`] for one directory `path`, created with `mode`.
fn cannot_hide_path(path: &str, mode: u32, dir: &str, created: &[String], dry: bool) -> Option<String> {
    // the path as the kernel walks it, last part first
    let parts = |p: &str| -> Vec<String> { p.split('/').rev().map(str::to_string).collect() };
    let path = util::canonicalize_filename(path);
    let say = |at: &str, why: &str| Some(format!("flatnix hides {} from apps, but {} {}", path, at, why));
    let dotdot = "is on the way there and the app could put a link in its place. Use a link without \"..\"";
    let mut todo = parts(&path);
    let mut done = "/".to_string();
    // whether the app could put something else in the place of `done`, and
    // so of everything in it, whoever owns that
    let mut theirs = false;
    let mut links = 0;
    while let Some(part) = todo.pop() {
        match part.as_str() {
            "" | "." => continue,
            ".." if theirs => return say(&done, dotdot),
            ".." => {
                done = util::dirname(&done);
                continue;
            }
            _ => {}
        }
        let at = util::build_filename(&done, &part);
        theirs = theirs
            || (util::has_path_prefix(&done, dir) && util::can_become_writable(&done) && !util::is_mount_point(&at));
        let why = match std::fs::symlink_metadata(&at) {
            Ok(m) if m.is_dir() => {
                done = at;
                continue;
            }
            Ok(m) if m.file_type().is_symlink() => {
                links += 1;
                let Some(to) = util::readlink(&at) else {
                    return say(&at, "is a symbolic link to a name that is not UTF-8. Rename its target");
                };
                if !theirs && links <= 40 {
                    if to.starts_with('/') {
                        done = "/".to_string();
                    }
                    todo.extend(parts(&to));
                    continue;
                }
                match util::realpath(&at) {
                    Some(to) => format!(
                        "is a symbolic link. Make it a directory and show {} there with a bind mount",
                        to
                    ),
                    None => "is a symbolic link that leads nowhere. Remove it".to_string(),
                }
            }
            Ok(_) => "is not a directory. Move it away".to_string(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let rest: Vec<&str> = todo.iter().rev().map(String::as_str).collect();
                let all = util::build_filename(&at, &rest.join("/"));
                // a missing `dir` is created for the app later
                let in_dir = util::has_path_prefix(dir, &at) && util::has_path_prefix(&all, dir);
                if !theirs && !in_dir {
                    return None;
                }
                if rest.contains(&"..") {
                    return say(&at, dotdot);
                }
                let made = match dry {
                    true => util::may_write(&done).map_err(|e| format!("mkdir {}: {}", part, e)),
                    // a directory that also holds what a grant creates gets
                    // the mode that the grant would give it
                    false => created
                        .iter()
                        .try_for_each(|c| mkdir_real(&common_dir(c, &all), 0o755))
                        .and_then(|()| mkdir_real(&all, mode)),
                };
                let e = made.err()?;
                return say(
                    &all,
                    &format!("does not exist and cannot be created ({}). Create it", e),
                );
            }
            Err(e) => format!("cannot be read ({}). Give yourself access to {}", e, done),
        };
        // what the app cannot replace, it cannot add to either
        return if theirs { say(&at, &why) } else { None };
    }
    None
}

/// [+] Whether a mount at `path` would cover something the sandbox needs:
/// its home, another mount, or a place reserved for the launcher.
fn holds_mounts(bw: &Bwrap, ex: &Exports, h: &Host, path: &str) -> bool {
    let home = realpath_existing_prefix(&h.home);
    ex.path_is_reserved(path)
        || util::has_path_prefix(&home, path)
        || bw.mounts().iter().any(|m| util::has_path_prefix(&m.dest, path))
}

/// The deepest directory that `a` and `b` are both in or at.
fn common_dir(a: &str, b: &str) -> String {
    let mut p = util::canonicalize_filename(a);
    while !util::has_path_prefix(b, &p) {
        p = util::dirname(&p);
    }
    p
}

/// [+] What a launch lets the app write besides the grants and binds.
struct Own<'a> {
    /// The app's data directory. None in an ephemeral run.
    dir: Option<&'a str>,
    /// Those of the IDs it had before.
    previous: &'a [String],
    /// Other paths, such as the project of a tool.
    also: &'a [String],
}

/// [+] Exports to ask what a launch shares, before it exports anything.
struct Trial<'a> {
    ex: Exports,
    h: &'a Host,
    special: &'a BTreeMap<String, String>,
}

impl<'a> Trial<'a> {
    fn new(
        ctx: &Context,
        profile: &Profile,
        h: &'a Host,
        special: &'a BTreeMap<String, String>,
        own: &Own,
    ) -> Trial<'a> {
        let mut ex = Exports::new(export_guard(h));
        writable_binds(ctx, profile, h, &mut ex);
        own.also.iter().for_each(|p| ex.also_writable(p));
        settle_exports(ctx, &mut ex, h, special, own.dir, own.previous);
        Trial { ex, h, special }
    }

    /// Whether the exports let the app write all of `dir` (a real path) with
    /// the read-write grant `fs`, which was found to hold it. They refuse a
    /// link that the app can have made, for one. They may also end at another
    /// directory, for the app can change the path at any time.
    fn shares(&mut self, fs: &str, dir: &str) -> bool {
        if matches!(fs, "host" | "host-root") {
            return true;
        }
        let Some(path) = grant_path(fs, self.h, self.special, true) else {
            return false;
        };
        match self.ex.add_path_expose(FsMode::ReadWrite, &path) {
            // the launch would create it
            Err(ExportError::NotFound(_)) => !util::exists(dir),
            shared => shared.is_ok() && self.ex.exports_writable(dir),
        }
    }
}

/// [+] Read-write filesystem grants that hold a directory flatnix cannot
/// hide (cannot_hide) become read-only. One of the whole home directory
/// stays, with a warning: an app with that access can already change what
/// runs outside the sandbox (docs/security-tradeoffs.md 6.3), and many apps
/// do not start without it. Grants inside such a one stay too,
/// those beside it do not. It counts only if the launch shares it (Trial).
/// Returns the warnings.
fn limit_grants(
    ctx: &mut Context,
    profile: &Profile,
    h: &Host,
    special: &BTreeMap<String, String>,
    own: &Own,
    dry: bool,
) -> Vec<String> {
    let hidden = hidden_all(h);
    // where the exports share it
    let real = |p: &str| realpath_existing_prefix(&exports::follow(p));
    // what the launch creates, and shares with a grant of a parent too
    let created: Vec<String> = ctx
        .filesystems
        .iter()
        .filter(|(_, m)| *m == FsMode::Create)
        .filter_map(|(fs, _)| Some(real(&grant_path(fs, h, special, true)?)))
        .collect();
    let held: Vec<(usize, String, String)> = ctx
        .filesystems
        .iter()
        .enumerate()
        .filter(|(_, (_, m))| *m >= FsMode::ReadWrite)
        .filter_map(|(i, (fs, _))| {
            let dir = real(&grant_path(fs, h, special, true)?);
            if !util::exists(&dir) && !created.iter().any(|c| util::has_path_prefix(c, &dir)) {
                return None;
            }
            let why = cannot_hide(&hidden, &dir, &created, dry)?;
            Some((i, dir, why))
        })
        .collect();
    if held.is_empty() {
        return Vec::new();
    }
    let mut trial = Trial::new(ctx, profile, h, special, own);
    let shared: Vec<bool> = held
        .iter()
        .map(|(i, dir, _)| trial.shares(&ctx.filesystems[*i].0, dir))
        .collect();
    let home = real(&h.home);
    // an xdg-* grant never counts: a file that the app may write names it
    let whole: Vec<&(usize, String, String)> = held
        .iter()
        .zip(&shared)
        .filter(|((i, dir, _), shared)| {
            **shared && !ctx.filesystems[*i].0.starts_with("xdg-") && util::has_path_prefix(&home, dir)
        })
        .map(|(grant, _)| grant)
        .collect();
    let mut warnings: Vec<String> = whole
        .first()
        .map(|(i, _, why)| {
            format!(
                "{}. Until then this app could put its own directory there, because it can write \"{}\"",
                why, ctx.filesystems[*i].0
            )
        })
        .into_iter()
        .collect();
    for ((i, dir, why), shared) in held.iter().zip(shared) {
        if whole.iter().any(|(_, w, _)| util::has_path_prefix(dir, w)) {
            continue;
        }
        let (fs, mode) = &mut ctx.filesystems[*i];
        *mode = FsMode::ReadOnly;
        // export_context says why it leaves out the others
        if shared {
            warnings.push(format!("Sharing \"{}\" read-only: {}", fs, why));
        }
    }
    warnings
}

/// Whether the launch shares the whole home read-write. An xdg-* grant never
/// counts, as in limit_grants.
fn shares_whole_home(
    ctx: &Context,
    profile: &Profile,
    h: &Host,
    special: &BTreeMap<String, String>,
    own: &Own,
) -> bool {
    let real = |p: &str| realpath_existing_prefix(&exports::follow(p));
    let home = real(&h.home);
    let holds_home =
        |fs: &str| grant_path(fs, h, special, true).is_some_and(|p| util::has_path_prefix(&home, &real(&p)));
    let whole: Vec<&String> = ctx
        .filesystems
        .iter()
        .filter(|(fs, m)| *m >= FsMode::ReadWrite && !fs.starts_with("xdg-") && holds_home(fs))
        .map(|(fs, _)| fs)
        .collect();
    if whole.is_empty() {
        return false;
    }
    let mut trial = Trial::new(ctx, profile, h, special, own);
    whole.into_iter().any(|fs| trial.shares(fs, &home))
}

/// The data directory of the ID that Flathub renamed the app from, which a
/// launch shares with the app (run/appdata.rs). With `modify` it is moved to
/// the new ID if that has none.
/// [+] Nothing in an ephemeral run: it neither moves nor shows the real data.
fn previous_dirs(profile: &Profile, h: &Host, ephemeral: bool, modify: bool) -> appdata::Outcome {
    match &profile.match_.eol_rebased_from {
        Some(old) if !ephemeral && profile.cli.is_none() => {
            let installs = flatpak_installations(&h.data_home);
            appdata::migrate(
                &format!("{}/.var/app", h.home),
                &profile.app_id,
                std::slice::from_ref(old),
                modify,
                &|id| installed_flatpak(id, &installs).is_some(),
            )
        }
        _ => appdata::Outcome::default(),
    }
}

/// The directories that an app keeps its data in, relative to its data
/// directory: those that every launch creates, and the persistent ones.
fn used_dirs(ctx: &Context, is_cli: bool) -> Vec<&str> {
    let made = if is_cli { cli::HOME_SUBDIRS } else { DATA_SUBDIRS };
    let persistent = ctx.persistent.iter().map(String::as_str);
    made.iter().copied().chain(persistent).collect()
}

/// [+] The hidden directories in the app's own directories `own` that hold
/// one of `used` (used_dirs): where a link leads there, and why a mask would
/// be wrong.
fn over_own_data(h: &Host, own: &[String], used: &[&str]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for dir in own.iter().map(|d| realpath_existing_prefix(d)) {
        for (p, _) in hidden_all(h) {
            let real = realpath_existing_prefix(&p);
            let holds =
                |u: &&str| util::has_path_prefix(&util::canonicalize_filename(&util::build_filename(&dir, u)), &real);
            if util::has_path_prefix(&real, &dir) && used.iter().any(holds) {
                let why = format!(
                    "flatnix hides {} from apps, but it is a link to {}, where this app keeps its data. Remove \
                     the link",
                    p, real
                );
                // one directory can have two names in hidden_all
                if !out.iter().any(|(_, w)| *w == why) {
                    out.push((real, why));
                }
            }
        }
    }
    out
}

/// [+] The app's own directories `own` stay writable, so a hidden directory
/// that a link leads into one of them must be one that a mask can cover
/// (hide_in_mounts). A missing one is created. The launch is refused when
/// the app could replace a link on the way there, or when the mask would
/// cover its data (`over`, from over_own_data). It is not refused with
/// `whole_home`: such an app can change the link itself (limit_grants), and
/// it sees what is in `over`. Returns the warnings.
fn check_own_dirs(
    h: &Host,
    own: &[String],
    over: &[(String, String)],
    whole_home: bool,
    dry: bool,
) -> Result<Vec<String>> {
    let refuse = |why: &str| Err(Error::usage(format!("{}. Refusing to start", why)));
    if let Some((_, why)) = over.first().filter(|_| !whole_home) {
        return refuse(why);
    }
    let mut warnings: Vec<String> = over
        .iter()
        .map(|(_, why)| format!("{}. Until then this app can use that directory", why))
        .collect();
    let hidden = hidden_all(h);
    let home = realpath_existing_prefix(&h.home);
    for dir in own.iter().map(|d| realpath_existing_prefix(d)) {
        let Some(why) = cannot_hide(&hidden, &dir, &[], dry) else {
            continue;
        };
        if !whole_home {
            return refuse(&why);
        }
        // limit_grants has warned about a link in the home
        if !util::has_path_prefix(&dir, &home) {
            warnings.push(why);
        }
    }
    Ok(warnings)
}

/// [+] Where the directories are that a launch hides, as far as they exist
/// (`look`).
#[derive(Default)]
struct HiddenPlaces {
    all: Vec<String>,
    /// Those of hidden_config.
    config: Vec<String>,
    /// The app's own directories: as given, and the real path.
    own: Vec<(String, String)>,
    /// Those that stay visible (over_own_data).
    kept: Vec<String>,
}

impl HiddenPlaces {
    fn new(own: &[String], kept: Vec<String>) -> Self {
        HiddenPlaces {
            own: own.iter().map(|d| (d.clone(), realpath_existing_prefix(d))).collect(),
            kept,
            ..Default::default()
        }
    }

    /// Add those that exist now, in a dry run also those that
    /// check_own_dirs creates in a launch. One that was found stays, even if
    /// an app that already runs has changed a directory on the way since.
    fn look(&mut self, h: &Host, dry: bool) {
        let HiddenPlaces { all, config, own, kept } = self;
        let made = |d: &str| dry && !util::exists(d) && own.iter().any(|(_, o)| util::has_path_prefix(d, o));
        for (list, now) in [(all, hidden_all(h)), (config, hidden_config(h))] {
            list.extend(places(&now).into_iter().filter(|d| util::is_dir(d) || made(d)));
            list.retain(|d| !kept.contains(d));
            list.sort();
            list.dedup();
        }
    }

    /// The real path of the mount source `src`: when it was opened (the
    /// launcher follows no link in the app's own directory), and now.
    fn real_source(&self, src: &str) -> [String; 2] {
        let opened = self.own.iter().find_map(|(d, real)| match relative_below(src, d) {
            Some(rel) => Some(util::build_filename(real, rel)),
            None => (src == d).then(|| real.clone()),
        });
        [
            opened.unwrap_or_else(|| util::canonicalize_filename(src)),
            realpath_existing_prefix(src),
        ]
    }
}

/// [+] The last step before the sandbox starts: whatever the mounts are for,
/// none of them shows a hidden directory that lies below its source. A mask
/// goes right after the mount, so a later one can still show what a grant
/// names. The mounts from argument `binds` on are the user's own binds, for
/// which only hidden_config counts.
fn hide_in_mounts(bw: &mut Bwrap, hide: &HiddenPlaces, binds: usize) -> Result<()> {
    let mounts = bw.mounts();
    let mut masks: Vec<(&bwrap::Mount, String, Vec<String>)> = Vec::new();
    for (i, m) in mounts.iter().enumerate() {
        let Some(src) = m.src.as_deref().filter(|s| util::store_root(s).is_none()) else {
            continue;
        };
        for src in hide.real_source(src) {
            let hidden: Vec<String> = if m.end > binds { &hide.config } else { &hide.all }
                .iter()
                .filter_map(|d| relative_below(d, &src))
                .filter(|rel| {
                    let at = util::build_filename(&m.dest, rel);
                    let shows = mounts.iter().rposition(|m| util::has_path_prefix(&at, &m.dest));
                    shows == Some(i)
                })
                .map(str::to_string)
                .collect();
            if !hidden.is_empty() {
                masks.push((m, src, hidden));
                break;
            }
        }
    }
    for (m, src, hidden) in masks.iter().rev() {
        let from = bw.len();
        mask_mount(bw, m, src, hidden).map_err(|e| Error::usage(format!("{}. Refusing to start", e)))?;
        bw.move_back(from, m.end);
    }
    Ok(())
}

/// `path` relative to `dir`, when it is below it (both real paths).
fn relative_below<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    let rel = path.strip_prefix(dir.trim_end_matches('/'))?.strip_prefix('/')?;
    Some(rel).filter(|r| !r.is_empty())
}

/// The directories between `dir` and `path` below it, relative to `dir`,
/// outermost first.
fn dirs_between(dir: &str, path: &str) -> Vec<String> {
    let rel = relative_below(path, dir).unwrap_or_default();
    rel.match_indices('/').map(|(i, _)| rel[..i].to_string()).collect()
}

/// [+] The hidden directories (hidden_config) below `src`, the source of an
/// extraBinds or a cli `binds` entry, relative to it. A bind of
/// `~/.local/share` must not show them. Below a writable bind a missing one
/// is created, and the bind is refused when one cannot be hidden
/// (cannot_hide): the app could otherwise create it with its own content.
/// Those in `kept` stay visible (over_own_data).
fn hidden_below(
    h: &Host,
    src: &str,
    writable: bool,
    dry: bool,
    kept: &[String],
) -> std::result::Result<Vec<String>, String> {
    let Some(src_real) = util::realpath(src) else {
        return Ok(Vec::new());
    };
    let hidden = hidden_config(h);
    // only a writable bind may create a missing one
    if let Some(why) = writable.then(|| cannot_hide(&hidden, &src_real, &[], dry)).flatten() {
        return Err(format!("{}. A read-only bind (mode = \"ro\") works as it is", why));
    }
    // in a dry run also a missing one that the launch has created above
    let created = |dir: &str| writable && dry && !util::exists(dir) && util::may_write(&existing_parent(dir)).is_ok();
    let mut out = Vec::new();
    for dir in places(&hidden).into_iter().filter(|d| !kept.contains(d)) {
        let Some(rel) = relative_below(&dir, &src_real) else {
            continue;
        };
        if util::is_dir(&dir) || created(&dir) {
            out.push(rel.to_string());
        }
    }
    Ok(out)
}

/// [+] After a bind of `src` at `dest` (an extraBinds entry): when `src`
/// holds a hidden directory, mask it there, as export_context does below a
/// filesystem grant.
fn mask_hidden_below(
    bw: &mut Bwrap,
    h: &Host,
    src: &str,
    dest: &str,
    writable: bool,
    kept: &[String],
) -> std::result::Result<(), String> {
    let hidden = hidden_below(h, src, writable, bw.dry, kept)?;
    mask_bind(bw, src, dest, &hidden)
}

/// [+] Mask the directories `hidden` (relative to it) in the bind of `src` at
/// `dest` that the last arguments made.
fn mask_bind(bw: &mut Bwrap, src: &str, dest: &str, hidden: &[String]) -> std::result::Result<(), String> {
    let at = util::canonicalize_filename(dest);
    let bind = bw.mounts().pop().filter(|m| m.end == bw.len() && m.dest == at);
    match bind {
        Some(m) if !hidden.is_empty() => {
            let src = util::realpath(src).unwrap_or_else(|| src.to_string());
            mask_mount(bw, &m, &src, hidden)
        }
        // made again entry by entry (storelinks.rs): a pin would cover the
        // links in it
        _ => {
            mask_dirs(bw, hidden, dest);
            Ok(())
        }
    }
}

/// [+] Mask the directories `hidden` (relative to it) in the mount `m` of
/// `base` (a real path). The directories above each are pinned first, each
/// mounted over itself (Exports::add_path_hidden): else the app could rename
/// one of them and create a fresh directory on the host. An app that already
/// runs may be able to put a link in the place of one at any time, also below
/// a read-only mount. So each is opened below the source of the mount without
/// following a link, and bwrap refuses to mount it over a link.
fn mask_mount(bw: &mut Bwrap, m: &bwrap::Mount, base: &str, hidden: &[String]) -> std::result::Result<(), String> {
    let at = |dir: &str, rel: &str| format!("{}/{}", dir.trim_end_matches('/'), rel);
    // every pin before the first mask, a parent before what is below
    // it: a pin bound later would show a masked directory again
    let pins: BTreeSet<String> = hidden
        .iter()
        .flat_map(|rel| dirs_between(base, &at(base, rel)))
        .collect();
    let changed = |path: &str, e: String| {
        format!(
            "flatnix hides a directory in {} from apps, but {} changed while flatnix-run was starting ({})",
            base, path, e
        )
    };
    // a mount by path: opened where it was checked
    let opened = match bw.source_fd(m) {
        None if !bw.dry && !pins.is_empty() => {
            Some(exports::open_real(base, exports::AUTOFS_BIND_MS).map_err(|e| changed(base, e.to_string()))?)
        }
        _ => None,
    };
    let dir = opened.as_ref().map(|f| f.as_raw_fd()).or(bw.source_fd(m));
    for rel in &pins {
        let path = at(base, rel);
        let src = match dir {
            Some(d) => FdSource::Owned(open_beneath(d, rel, true).map_err(|e| changed(&path, e))?),
            None => FdSource::Dry,
        };
        let opt = if m.writable { "--bind-fd" } else { "--ro-bind-fd" };
        bw.add_host_fd(opt, &format!("pin:{}", path), src, &path, &at(&m.dest, rel));
    }
    mask_dirs(bw, hidden, &m.dest);
    Ok(())
}

/// A tmpfs over each of `hidden` (relative to `dest`).
fn mask_dirs(bw: &mut Bwrap, hidden: &[String], dest: &str) {
    for rel in hidden {
        bw.add(&["--tmpfs", &format!("{}/{}", dest.trim_end_matches('/'), rel)]);
    }
}

/// [+] The sources of `mounts`, opened below `dir` without following a link
/// (nothing in a dry run). `what` names the option in the error.
fn open_mounts(dir: Option<&OwnedFd>, mounts: &[cli::Mount], what: &str) -> Result<Vec<FdSource>> {
    mounts
        .iter()
        .map(|m| match (m, dir) {
            (cli::Mount::At { rel, path, ro }, Some(d)) => open_beneath(d.as_raw_fd(), rel, !ro)
                .map(FdSource::Owned)
                .map_err(|e| Error::usage(format!("{}: read-only path {}: {}. Refusing to start", what, path, e))),
            _ => Ok(FdSource::Dry),
        })
        .collect()
}

/// [+] A cli `binds` entry below `/etc` (etcfiles.rs): its mounts, and the
/// store paths to bind for it. `src` is the source `shown` of the profile,
/// with `~/` expanded.
fn add_etc_bind(
    bw: &mut Bwrap,
    shown: &str,
    src: &str,
    dest: &str,
    trust: &storelinks::Trust,
    store: &storelinks::Store,
) -> Result<BTreeSet<String>> {
    let found =
        etcfiles::collect(src, dest, trust).map_err(|e| Error::usage(format!("binds: source {}: {}", shown, e)))?;
    for op in &found.ops {
        // no -try: a file that went away since is a rule that is missing
        match op {
            storelinks::Op::Bind(real, d) => bw.add(&["--ro-bind", real, d]),
            op => bw.add(&op.args()),
        }
    }
    for (p, why) in &found.left {
        // the user reads it on the host, so the tool may expect it
        if *why == etcfiles::Left::Private && util::may_read(p) {
            crate::warn(&format!(
                "binds: {} is left out of {} in the sandbox: not every user can read it",
                p, dest
            ));
        } else {
            crate::debug(&format!("binds: {} is left out of {} ({:?})", p, dest, why));
        }
    }
    let (paths, refused) = storelinks::closures(&found.roots, trust, store);
    if !refused.is_empty() {
        crate::warn(&format!(
            "binds: {} is bound without the store paths it names, because they hold a host profile or \
             the system: {}",
            shown,
            refused.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(paths)
}

/// [+] Mounts `mounts` from their opened sources `fds`, one for each.
fn add_mounts(bw: &mut Bwrap, role: &str, mounts: &[cli::Mount], fds: Vec<FdSource>) {
    for (j, (m, fd)) in mounts.iter().zip(fds).enumerate() {
        match m {
            cli::Mount::At { path, ro, .. } => {
                let opt = if *ro { "--ro-bind-fd" } else { "--bind-fd" };
                bw.add_fd_arg(opt, &format!("{}-{}", role, j), fd, Some(path));
            }
            cli::Mount::EmptyRo { path } => bw.add(&["--tmpfs", path, "--remount-ro", path]),
        }
    }
}

/// What cli mode computed before the sandbox is assembled.
struct CliState {
    project: cli::Project,
    /// The private home (`$HOME` inside), below the real home path.
    home: String,
    /// The same, relative to the real home.
    home_rel: String,
    /// The project root, opened once (`cli::open_root`): bound by fd, and
    /// the directory the `projectReadOnly` sources are opened below.
    root_fd: OwnedFd,
    /// `projectReadOnly` (step M), below the project root.
    mounts: Vec<cli::Mount>,
    /// `protectHostExecuted` paths missing at launch, checked at exit.
    watch: Option<cli::SessionWatch>,
    /// `TERMINFO_DIRS` inside (read-only store directories).
    terminfo: Vec<String>,
    /// `TERMINFO` inside (a store directory, bound read-only).
    terminfo_dir: Option<String>,
}

/// cli mode, part 1 (docs/cli-sandbox.md 5.2-5.6): project root and C1,
/// private home, read-only project paths. Notices go to stderr.
fn prepare_cli(c: &crate::profile::Cli, opts: &Options, h: &Host) -> Result<CliState> {
    let cwd = std::env::current_dir()
        .ok()
        .and_then(|p| p.to_str().map(str::to_string))
        .ok_or_else(|| Error::usage("cannot determine the working directory"))?;
    let pwd = std::env::var("PWD").ok();
    let project = cli::resolve_project(c, opts.project.as_deref(), &cwd, pwd.as_deref()).map_err(Error::usage)?;
    let homes = homes_real(h);
    // opened once: the checks and bwrap's mount see the same directory
    let root_fd = cli::open_root(&project.root).map_err(Error::usage)?;
    // [+] judged by where they are or would be created
    let hidden = hidden_all(h);
    let refused = cli::refuse_root(&project.root, &homes, &h.real_rt, &places(&hidden))
        .or_else(|| cli::refuse_shared_root(&root_fd, &project.root));
    if let Some(why) = refused {
        let hint = if homes.contains(&project.root) && !c.project.root_markers.is_empty() {
            " (your home directory has one of the projectRootMarkers: change projectRootMarkers or \
             projectDir, or name the project with flatnix-shell DIR)"
        } else {
            " (choose another directory, or set projectDir)"
        };
        return Err(Error::usage(format!(
            "refusing project root {}: it is {}{}",
            project.root, why, hint
        )));
    }
    // a directory that would be created there is refused above
    if let Some(why) = cannot_hide(&hidden, &project.root, &[], true) {
        return Err(Error::usage(format!("refusing project root {}: {}", project.root, why)));
    }
    if let Some(n) = &project.notice {
        crate::error(n);
    }
    let home_rel = cli::private_home_rel(&c.name, c.home.per_project, &project.root);
    let home = format!("{}/{}", h.home.trim_end_matches('/'), home_rel);
    // fail closed: a path the user wants read-only that cannot be protected
    // refuses the launch
    // protectHostExecuted also below the root, one level (cli.rs below_root)
    let host_executed = &c.project.read_only_if_present;
    let below = cli::below_root(&project.root, host_executed).map_err(Error::usage)?;
    let if_present: Vec<String> = host_executed.iter().cloned().chain(below.entries).collect();
    let ro = cli::project_read_only(&project.root, &c.project.read_only, &if_present, "projectReadOnly")
        .map_err(Error::usage)?;
    if let Some(n) = below.notice {
        crate::error(&n);
    }
    // what was missing, checked again when the sandbox has exited; the
    // paths below the root from the scan that chose what to protect
    let watch = (!host_executed.is_empty())
        .then(|| cli::SessionWatch::new(&project.root, host_executed, ro.missing, below.present));
    let mounts = ro.mounts;
    let terminfo = std::env::var("TERMINFO_DIRS")
        .map(|v| cli::terminfo_dirs(&v))
        .unwrap_or_default();
    // only a directory in the store: the caller's TERMINFO is the
    // environment's, but a directory elsewhere could be one the tool writes
    let terminfo_dir = std::env::var("TERMINFO")
        .ok()
        .filter(|t| t.starts_with('/'))
        .and_then(|t| util::realpath(&t))
        .filter(|r| util::is_dir(r) && util::store_root(r).is_some());
    crate::debug(&format!(
        "cli: project {} (chdir {}), home {}, {} read-only project mounts",
        project.root,
        project.chdir,
        home,
        mounts.len()
    ));
    Ok(CliState {
        project,
        root_fd,
        home,
        home_rel,
        mounts,
        watch,
        terminfo,
        terminfo_dir,
    })
}

pub struct Launch {
    pub argv: Vec<Vec<u8>>,
    pub inherit: Vec<OwnedFd>,
    pub noinherit: Vec<OwnedFd>,
    /// [+] What bwrap writes for `--info-fd`: the sandbox's pid 1, which waits
    /// until bwrap has done that.
    pub info: std::fs::File,
    /// [+] Tells when the sandbox's pid 1 is gone (`Bwrap::watch_pid1`), for
    /// a sandbox in a PID namespace below the caller's. That pid 1 is the child
    /// of another process there, and bwrap does not hear of its end.
    pub pid1: Option<OwnedFd>,
    /// The locks on the instance's and the app's `.ref`, held until the
    /// sandbox has exited: bwrap takes its own only once it has mounted
    /// everything.
    pub locks: Vec<OwnedFd>,
    /// [+] The sandbox's copy of `/etc/resolv.conf`, kept up to date while
    /// it runs (monitor.rs).
    pub monitor: Option<monitor::Monitor>,
    pub pid_file: Option<String>,
    /// `--instance-id-fd` (Spawn's NOTIFY_START): the instance id is
    /// written to this fd, which is then closed, right after the pid file
    /// (Flatpak's finalize_instance_dir).
    pub notify: Option<(OwnedFd, String)>,
    /// Paths removed when the launcher exits (the instance record; [+] an
    /// ephemeral run's data directory, with everything in it).
    pub cleanup: Vec<String>,
    /// Forward signals to the sandbox's processes but not to the outer
    /// bwrap (sub-instances, which run with --die-with-parent).
    pub spare_outer: bool,
    /// [+] cli mode: end what the tool leaves running in the sandbox, so that
    /// the terminal does not wait for it.
    pub stop_leftovers: bool,
    /// Landlock ruleset the child applies before it execs bwrap.
    pub landlock: Option<landlock::Ruleset>,
    /// [+] What to do before bwrap starts the app (gate.rs).
    pub pending: Option<Box<gate::Pending>>,
    /// The untrusted Nix daemon proxy (`allowNixDaemon`): killed when the
    /// launcher exits.
    pub nix_proxy: Option<Box<nixdaemon::Proxy>>,
    /// The D-Bus proxy, watched while the sandbox runs (architecture.md 6.7,
    /// 6.12).
    pub bus_proxy: Option<Box<proxy::Watch>>,
    /// [+] Audit mode (`FLATNIX_AUDIT=1`): the proxy's log, read while the
    /// sandbox runs and reported when it has exited (audit.rs).
    pub audit: Option<Box<audit::Pending>>,
    /// cli mode: what to check when the sandbox has exited.
    pub watch: Option<cli::SessionWatch>,
    /// [+] What a failed start is checked against (advice.rs); None for
    /// relaunches and sub-sandboxes, whose commands come from the app.
    pub advice: Option<Box<advice::Facts>>,
}

/// Output of a dry run.
pub struct DryRun {
    pub bwrap: Vec<String>,
    pub proxy: Option<Vec<String>>,
    pub env: BTreeMap<String, String>,
    /// What a real launch would apply (None: no Landlock).
    pub landlock: Option<landlock::Plan>,
    /// [+] pasta's argv for `options.network` (None: no private network
    /// namespace through pasta).
    pub network: Option<Vec<String>>,
}

pub enum Outcome {
    Exec(Box<Launch>),
    Printed(DryRun),
}

/// Build everything. In dry runs nothing is created on the host.
pub fn prepare(opts: &Options) -> Result<Outcome> {
    prepare_full(opts, None).map(|(o, _)| o)
}

/// A relaunch (docs/spawn.md 5.3; run/relaunch.rs): the caller's profile
/// `profile` launched again with the request's modifiers. Returns the
/// launch and the instance record, which the caller writes.
pub fn prepare_relaunch(
    profile: &str,
    dry: bool,
    rl: relaunch::Relaunch,
) -> Result<(Outcome, Option<crate::spawn::record::Record>)> {
    let opts = Options {
        profile: profile.to_string(),
        print: dry.then_some(PrintFormat::Lines),
        ..Default::default()
    };
    prepare_full(&opts, Some(rl))
}

fn prepare_full(
    opts: &Options,
    mut rl: Option<relaunch::Relaunch>,
) -> Result<(Outcome, Option<crate::spawn::record::Record>)> {
    let dry = opts.print.is_some();
    // bwrap and the app get the old limit back (Bwrap::finish)
    let files = util::FileLimit::raise();
    let relaunching = rl.is_some();
    let profile = Profile::load(&opts.profile).map_err(Error::usage)?;
    crate::set_app_id(&profile.app_id);
    // [+] a launch from a menu, a portal or autostart: its downgrade
    // warnings go to the journal too, where `journalctl` finds them
    if !dry && crate::stderr_unread() {
        crate::set_journal_warnings(true);
    }
    if let Some(r) = &rl {
        sub::check_pid_mode(&profile, r.pid_mode)?;
    }
    let mut ctx = Context::from_profile(&profile.permissions).map_err(Error::usage)?;
    let app_id = profile.app_id.clone();
    crate::debug(&format!(
        "profile {} appId={} source={} method={}",
        opts.profile, app_id, profile.match_.source, profile.match_.method
    ));

    if util::lstat("/.flatpak-info").is_some() {
        return Err(Error::usage(
            "refusing to run inside a Flatpak/flatnix sandbox (/.flatpak-info exists)",
        ));
    }
    let cli_cfg = profile.cli.clone();
    if cli_cfg.is_some() && opts.ephemeral {
        return Err(Error::usage(
            "--ephemeral is for apps. A cli sandbox keeps its own private home",
        ));
    }
    if cli_cfg.is_none() && opts.project.is_some() {
        return Err(Error::usage("--project is only accepted for cli profiles"));
    }
    let h = host_info()?;
    // [+] cli mode (docs/cli-sandbox.md): project root (C1), private home.
    let mut cli_st = match &cli_cfg {
        Some(c) => Some(prepare_cli(c, opts, &h)?),
        None => None,
    };
    let is_cli = cli_st.is_some();
    // [+] Ephemeral runs (run/ephemeral.rs): per launch or per profile
    let ephemeral = !is_cli && (opts.ephemeral || profile.options.ephemeral);
    // [+] An app ID that only the package claims (no corroborated Flathub
    // match, no explicit appId) must not take over an installed Flatpak's
    // identity: ~/.var/app/<id>, $XDG_RUNTIME_DIR/app/<id> and its portal
    // permission-store entries.
    let installs = flatpak_installations(&h.data_home);
    if profile.match_.source != "flathub" && profile.match_.method != "override" {
        if let Some(dir) = installed_flatpak(&app_id, &installs) {
            return Err(Error::setup(format!(
                "app ID {} belongs to the Flatpak installed in {}. Refusing to share its data \
                 (~/.var/app/{}) and permissions with package {} (match {}/{}). Set \
                 security.flatnix.apps.<name>.appId to use another ID",
                app_id, dir, app_id, profile.match_.package.name, profile.match_.source, profile.match_.method
            )));
        }
    } else if !relaunching {
        // [+] A Flathub match or an explicit appId shares the Flatpak's
        // identity by design (security-tradeoffs.md 4.5): said once per
        // launch (a relaunch is part of the same one).
        if let Some(n) = messages::same_id_flatpak_notice(&profile, &installs) {
            crate::warn(&n);
        }
    }
    apply_overrides(&mut ctx, &profile, &h)?;
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let app_id_dir = match &cli_st {
        Some(c) => c.home.clone(),
        None => format!("{}/.var/app/{}", h.home, app_id),
    };
    // a relaunch shares what the caller exposes too
    let exposed = rl.iter().flat_map(|r| &r.exposes).filter(|e| e.writable);
    let project = cli_st.iter().map(|c| c.project.root.clone());
    let also: Vec<String> = project.chain(exposed.map(|e| e.dest.clone())).collect();
    // they are moved only later, when the app is about to start
    let previous = previous_dirs(&profile, &h, ephemeral, false).expose;
    let own_paths = Own {
        dir: (!ephemeral).then_some(app_id_dir.as_str()),
        previous: &previous,
        also: &also,
    };
    for w in limit_grants(&mut ctx, &profile, &h, &special, &own_paths, dry) {
        crate::warn(&w);
    }

    #[cfg(feature = "probe-hook")]
    let probe = {
        match (std::env::var("FLATNIX_PROBE"), std::env::var("FLATNIX_PROBE_DIR")) {
            (Ok(p), Ok(d)) => {
                let ok = p.starts_with('/') && util::is_regular(&p) && util::access_rx(&p) && util::dirname(&p) == d;
                if !ok {
                    return Err(Error::usage(
                        "FLATNIX_PROBE must be an executable file directly inside FLATNIX_PROBE_DIR",
                    ));
                }
                Some(d)
            }
            (Ok(_), Err(_)) => return Err(Error::usage("FLATNIX_PROBE set without FLATNIX_PROBE_DIR")),
            _ => None,
        }
    };
    #[cfg(not(feature = "probe-hook"))]
    let probe: Option<String> = None;
    // never in a relaunch: flatnix-spawn's environment is the caller's
    // run-environ
    let probe = if relaunching { None } else { probe };

    let closure = read_store_closure(&profile)?;
    // A relaunch's command is resolved by execvp inside the new instance,
    // whose filesystem is that of a fresh launch of the same profile
    // (docs/spawn.md 5.5); it always follows `--`.
    let (command0, command_args) = match &rl {
        Some(r) => (String::from_utf8_lossy(&r.command).into_owned(), Vec::new()),
        None => match &opts.default_command_args {
            Some(args) if opts.command.is_empty() => {
                let mut argv: Vec<OsString> = profile.command.default.iter().map(OsString::from).collect();
                if argv.is_empty() {
                    return Err(Error::usage("no command given and command.default is empty"));
                }
                argv.extend(args.iter().cloned());
                resolve_command(&profile, &argv, &closure)?
            }
            _ => resolve_command(&profile, &opts.command, &closure)?,
        },
    };
    // [+] the advice after a failed start (advice.rs) is about the app's
    // main program: a command line naming another program
    // (`flatpak run --command=…`, a relaunch) keeps its own status
    let chosen_command = {
        let given: Option<String> = match &rl {
            Some(r) => Some(String::from_utf8_lossy(&r.command).into_owned()),
            None if opts.default_command_args.is_some() && opts.command.is_empty() => None,
            None => opts.command.first().map(|c| c.to_string_lossy().into_owned()),
        };
        given.is_some_and(|g| {
            let resolve = |c: &str| -> Option<String> {
                let f = if c.starts_with('/') {
                    util::canonicalize_filename(c)
                } else if c.contains('/') {
                    return None;
                } else {
                    profile
                        .command
                        .path
                        .iter()
                        .map(|d| format!("{}/{}", d, c))
                        .find(|f| util::is_regular(f))?
                };
                Some(util::realpath(&f).unwrap_or(f))
            };
            !advice::names_main_program(&g, profile.command.default.first().map(String::as_str), resolve)
        })
    };
    if rl.as_ref().map(|r| r.no_network).unwrap_or(false) {
        ctx.shares.set_not_allowed("network");
    }

    let bwrap_path = profile.tools.bwrap.clone();
    let bwrap_st = util::stat(&bwrap_path).ok_or_else(|| Error::setup(format!("bwrap {} not found", bwrap_path)))?;
    let bwrap_unprivileged = bwrap_st.st_mode & libc::S_ISUID == 0;

    let mut session = portal::Session::default();
    // [+] The session proxy lets the app own `<appId>.*`. For an ID only
    // the package chose, nobody else may own a name there now, nor may the
    // bus start a host program for one: that would let the app talk to (or
    // replace) a host service or another app. Reserved namespaces are
    // refused when the profile is loaded. The checks fail closed; with no
    // session bus to connect to, the launch gets none either.
    let mut bus_checked = true;
    if !dry && profile.match_.source != "flathub" && profile.match_.method != "override" {
        let who = format!(
            "package {} (match {}/{})",
            profile.match_.package.name, profile.match_.source, profile.match_.method
        );
        // The bus's service directories in its own search order
        // (busconf.rs): /etc/dbus-1/session.conf and what it includes.
        let dirs = busconf::session_service_dirs(
            busconf::SESSION_CONFS,
            &busconf::StandardDirs::from_env(&h.real_rt, &h.data_home),
        );
        crate::debug(&format!("session bus service directories: {}", dirs.join(":")));
        bus_checked = portal::own_id_bus_checks(&mut session, &app_id, &who, &dirs)?;
    }
    let real_rt = h.real_rt.clone();
    let mut usb_portal: Option<bool> = None;
    let mut evaluator = |cond: u32| -> bool {
        if cond & CONDITION_HAS_WAYLAND != 0 {
            wayland::has_wayland(&real_rt)
        } else if cond & CONDITION_HAS_USB_PORTAL != 0 {
            *usb_portal.get_or_insert_with(|| portal::has_usb_portal(&mut session))
        } else {
            false
        }
    };
    let allowed = ctx.compute_allowed(&mut evaluator);
    drop(evaluator);
    let (shares, sockets, devices, features) = (allowed.shares, allowed.sockets, allowed.devices, allowed.features);
    crate::debug(&format!(
        "allowed shares={:#x} sockets={:#x} devices={:#x} features={:#x}",
        shares, sockets, devices, features
    ));
    // [+] X11 granted by fallback-x11 while a compositor listens on a
    // socket the launch environment does not name (docs/security-tradeoffs.md
    // 2.1): reported, not blocked (run/fallback_x11.rs).
    fallback_x11::report(
        &profile.options.x11,
        ctx.sockets.allows_unconditionally("fallback-x11"),
        sockets & SOCKET_X11 != 0,
        &h.real_rt,
    );

    // [+] Landlock IPC scoping (docs/wayland-only.md 3), decided before
    // anything is set up so that `require` refuses cleanly.
    let display_local = landlock::display_local(std::env::var("DISPLAY").ok().as_deref());
    let x11_allowed = sockets & SOCKET_X11 != 0;
    // [+] options.network (netns.rs): an app with the network gets its own
    // network namespace through pasta; only `network` (the host's
    // namespace, with its abstract sockets and loopback) matters below
    let private_net = shares & SHARED_NETWORK != 0 && profile.private_network();
    let network = shares & SHARED_NETWORK != 0 && !private_net;
    let mut net_dry: Option<Vec<String>> = None;
    let release = landlock::kernel_release();
    let landlock_facts = landlock::Facts {
        mode: &profile.options.landlock,
        abi: landlock::abi_version(),
        bwrap_setuid: !bwrap_unprivileged,
        local_x11: x11_allowed && display_local,
        network,
        x11_deny: profile.options.x11 == "deny",
        debug: crate::debug_enabled(),
        release: release.as_deref(),
    };
    let (landlock_plan, why) = landlock::decide(&landlock_facts).map_err(Error::setup)?;
    match &landlock_plan {
        Some(p) => crate::debug(&format!(
            "landlock: ABI {}, scoped {} ({})",
            p.abi,
            landlock::scope_names(p.scoped).join(","),
            why
        )),
        // a warning on a 6.12+ kernel without it (or a setuid bwrap)
        None => match landlock::unused_notice(&landlock_facts, &why) {
            landlock::Notice::Warn(m) => crate::warn(&m),
            landlock::Notice::Debug(m) => crate::debug(&m),
        },
    }
    let reach = landlock::Reach {
        cli: is_cli,
        policy: &profile.options.x11,
        mode: &profile.options.landlock,
        x11_allowed,
        display_local,
        network,
    };
    if let Some(m) = landlock::reachable_warning(&reach, landlock_plan.as_ref(), &why) {
        crate::warn(&m);
    }
    // [+] TCP X displays (docs/security-tradeoffs.md 2.2): a host fact the
    // build cannot see, so the launcher looks before the sandbox exists
    // (still in the host network namespace). Warns only (run/x11tcp.rs).
    if !x11_allowed && network {
        x11tcp::warn_listeners(&profile.options.x11, is_cli, dry, &h.real_rt);
    }

    // [+] Desktop integration (fonts, icons, GPU host closures) only for
    // GUI apps, or for a cli profile that is granted a display or the GPU.
    let gui = !is_cli
        || sockets & (SOCKET_WAYLAND | SOCKET_X11 | SOCKET_FALLBACK_X11) != 0
        || devices & (DEVICE_DRI | DEVICE_ALL) != 0;
    // [+] cli `allowUserNamespaces` (`userns` filter) or a GUI app's
    // `options.userNamespaces` (`nsnomount` filter: no mount syscalls)
    let userns = profile.user_namespaces();
    // [+] with `options.ioUring = "deny"` also the stacked no-io-uring.bpf
    let seccomp = open_seccomp_filters(
        &profile,
        &seccomp_filter_name_userns(features, profile.userns_seccomp_flag()),
    )?;

    let base = instance::instances_dir(&h.real_rt);
    let opts_p = &profile.options;
    // [+] A cli sandbox never sees the host's toolkit configuration or
    // theme directories (docs/cli-sandbox.md), whatever the profile says.
    let host_theming = opts_p.host_theming && !is_cli;
    crate::debug(&format!("host theming: {}", if host_theming { "on" } else { "off" }));

    // ---- environment (architecture.md 6.6) ----
    let mut bw = Bwrap::new(dry);
    let clear_env = rl.as_ref().map(|r| r.clear_env).unwrap_or(false);
    if !clear_env {
        let mut passthrough = opts_p.extra_env_passthrough.clone();
        if is_cli {
            passthrough.extend(cli::TERMINAL_ENV.iter().map(|s| s.to_string()));
        }
        bw.env = env::filter_host_env(&env::host_env(), &passthrough, probe.is_some());
    }
    env::sandbox_locale_archives(&mut bw.env, util::realpath);
    // 2. Flatpak defaults (adapted)
    let inherited_path = match (&cli_cfg, std::env::var("PATH")) {
        (Some(c), Ok(p)) if c.inherit_path => cli::inherited_path(&p),
        _ => Vec::new(),
    };
    let mut sandbox_path = profile.command.path.clone();
    sandbox_path.extend(inherited_path.iter().cloned());
    bw.set_env("PATH", &sandbox_path.join(":"));
    // [+] Host theming (architecture.md 6.13): only host reads here; the
    // mounts follow in step K and after the exports.
    // The Qt plugins first: their keys name more theme data directories.
    let mut theming_plan = HostThemingPlan::default();
    if host_theming {
        // The host's values (bw.env is the filtered host environment), only
        // narrowed by the app's own.
        let var = |k: &str| bw.env.get(k).map(String::as_str);
        let app = |k: &str| ctx.env.get(k).map(Option::as_deref);
        let sel = qttheme::Selection::from_host(
            var("QT_QPA_PLATFORMTHEME"),
            var("QT_STYLE_OVERRIDE"),
            app("QT_QPA_PLATFORMTHEME"),
            app("QT_STYLE_OVERRIDE"),
        );
        theming_plan.qt = host_qt(&h, sel, &closure);
    }
    let user_profiles = user_profile_share_dirs(&h, host_theming, &theming_plan.qt.keys);
    let data_dirs = theme_data_dirs(&h, &user_profiles, &theming_plan.qt.keys);
    let themes = if host_theming {
        host_themes(&h, &user_profiles, &data_dirs)
    } else {
        HostThemes::default()
    };
    let mut xcd = Vec::new();
    if themes.user_config {
        xcd.push(USER_CONFIG.to_string());
    }
    xcd.extend(profile.command.xdg_config_dirs.iter().cloned());
    xcd.push("/etc/xdg".into());
    bw.set_env("XDG_CONFIG_DIRS", &xcd.join(":"));
    let mut xdd = profile.command.xdg_data_dirs.clone();
    xdd.push("/run/host/user-share".into());
    if themes.home_share {
        xdd.push(USER_HOME_SHARE.into());
    }
    for (i, _) in user_profiles.iter().enumerate() {
        xdd.push(format!("/run/host/profile-share/{}", i));
    }
    xdd.push("/run/host/share".into());
    bw.set_env("XDG_DATA_DIRS", &xdd.join(":"));
    if host_theming {
        // libXcursor / libwayland-cursor do not search $XDG_DATA_DIRS (clients
        // without cursor-shape-v1 load the cursor theme themselves).
        let xcp: Vec<String> = xdd.iter().map(|d| format!("{}/icons", d)).collect();
        bw.set_env("XCURSOR_PATH", &xcp.join(":"));
    }
    match &cli_cfg {
        Some(c) => bw.set_env("SHELL", &c.shell),
        None => bw.set_env("SHELL", "/bin/sh"),
    }
    // 3. context [Environment]
    for (k, v) in &ctx.env {
        match v {
            Some(v) => bw.set_env(k, v),
            None => bw.unset_env(k),
        }
    }
    // [+] relaunch: the caller's variables (docs/spawn.md 5.6)
    if let Some(r) = &rl {
        relaunch::apply_caller_env(&mut bw, &r.env, &r.unset_env);
    }
    // 4. FLATPAK_ID, PS1, FLATPAK_SANDBOX_DIR
    bw.set_env("FLATPAK_ID", &app_id);
    bw.set_env_if_unset("PS1", env::PS1);
    if !is_cli {
        bw.set_env("FLATPAK_SANDBOX_DIR", &format!("{}/sandbox", app_id_dir));
    }
    if gui {
        bw.set_env("FONTCONFIG_FILE", "/run/flatnix/fonts.conf");
    }
    if let Some(c) = &cli_st {
        bw.set_env("HOME", &c.home);
        bw.unset_env("TERMINFO_DIRS");
        bw.unset_env("TERMINFO");
        if !c.terminfo.is_empty() {
            bw.set_env("TERMINFO_DIRS", &c.terminfo.join(":"));
        }
        if let Some(t) = &c.terminfo_dir {
            bw.set_env("TERMINFO", t);
        }
    }

    // eol-rebase data migration (run/appdata.rs, Flatpak's previous_ids):
    // before the data dir is created, so an app that Flathub renamed finds
    // the data it kept under its old ID.
    // [+] Not in an ephemeral run: it neither moves nor shows the real data.
    let previous_app_id_dirs = match (&cli_st, &profile.match_.eol_rebased_from) {
        (None, Some(old)) if !ephemeral => {
            let o = previous_dirs(&profile, &h, ephemeral, !dry);
            for w in &o.warnings {
                crate::warn(w);
            }
            if let Some((from, to)) = &o.moved {
                crate::warn(&format!(
                    "{} was renamed {} on Flathub (end-of-life rebase): moved its data {} to {} and left a symlink",
                    old, app_id, from, to
                ));
            }
            for id in &o.skipped_foreign {
                crate::debug(&format!(
                    "eol-rebase: {} is installed as a Flatpak. Its ~/.var/app/{} is neither moved nor shared",
                    id, id
                ));
            }
            o.expose
        }
        _ => Vec::new(),
    };

    // [+] An ephemeral run never starts next to a persistent instance of
    // the same app, nor a normal run next to an ephemeral one
    // (instance::mode_conflict). Checked before this launch's own instance
    // exists; two launches at the same moment are not serialised.
    // A relaunch (Spawn) of an instance started with `--ephemeral` is
    // refused by the same check: it would run with the persistent data.
    if !dry && !is_cli {
        let running = instance::running_app_instances(&base, &app_id);
        if let Some(why) = instance::mode_conflict(&app_id, ephemeral, &running) {
            return Err(Error::usage(why));
        }
    }
    // [+] Ephemeral runs: the data directory is a fresh one in the
    // instance's private directory (run/ephemeral.rs), never the host's, so
    // the instance is allocated here, before it; otherwise in step D.
    let mut early_inst = if !dry && ephemeral {
        Some(instance::allocate(&base)?)
    } else {
        None
    };
    let eph_dir: Option<ephemeral::Dir> = ephemeral.then(|| ephemeral::Dir {
        dest: ephemeral::sandbox_dest(&app_id_dir, &h.home, &util::realpath),
        backing: match &early_inst {
            Some(i) => format!("{}/{}", i.private_dir, ephemeral::DIR_NAME),
            None => format!("{}/{{instance-id}}-private/{}", base, ephemeral::DIR_NAME),
        },
        app_id_dir: app_id_dir.clone(),
    });
    if let Some(e) = &eph_dir {
        crate::debug(&format!("ephemeral: {} is {} for this run", app_id_dir, e.backing));
    }
    // removes the directory if the launch fails before the sandbox starts
    let mut eph_guard = ephemeral::Guard::new(
        eph_dir
            .as_ref()
            .filter(|_| early_inst.is_some())
            .map(|e| e.backing.clone()),
    );

    // Data dir (flatpak_ensure_data_dir).
    let mut first_start = false;
    let app_dir_fd = if dry {
        None
    } else if let Some(i) = &early_inst {
        let (dir, fd) = ephemeral::create(&i.private_dir, true)?;
        for sub in DATA_SUBDIRS {
            mkdir_open_beneath(fd.as_raw_fd(), sub, 0o755)
                .map_err(|e| Error::setup(format!("{}/{}: {}", dir, sub, e)))?;
        }
        Some(fd)
    } else if let Some(c) = &cli_st {
        // [+] The private home: created below the real home without
        // following a symlink in any component (~/.var/cli/<name>[/...]).
        let home_fd = util::open_fd(&h.home, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
            .map_err(|e| Error::setup(format!("{}: {}", h.home, e)))?;
        let fd = mkdir_open_beneath(home_fd.as_raw_fd(), &c.home_rel, 0o700)
            .map_err(|e| Error::setup(format!("{}: {}", c.home, e)))?;
        for sub in cli::HOME_SUBDIRS {
            mkdir_open_beneath(fd.as_raw_fd(), sub, 0o700)
                .map_err(|e| Error::setup(format!("{}/{}: {}", c.home, sub, e)))?;
        }
        // Only the launcher creates it; the GUI path below binds /var/*.
        drop(fd);
        None
    } else {
        // [+] the first start (notice.rs): this launch creates the app's
        // data directory, so the app begins with empty settings
        first_start = util::lstat(&app_id_dir).is_none();
        util::mkdir_p(&app_id_dir, 0o755).map_err(|e| Error::setup(format!("{}: {}", app_id_dir, e)))?;
        let fd = util::open_fd(&app_id_dir, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
            .map_err(|e| Error::setup(format!("{}: {}", app_id_dir, e)))?;
        for sub in DATA_SUBDIRS {
            mkdir_open_beneath(fd.as_raw_fd(), sub, 0o755)
                .map_err(|e| Error::setup(format!("{}/{}: {}", app_id_dir, sub, e)))?;
        }
        Some(fd)
    };

    // where the app's data is: the source of the mounts that show it
    let app_dir = match &eph_dir {
        Some(e) => e.backing.clone(),
        None => app_id_dir.clone(),
    };
    let own: Vec<String> = std::iter::once(&app_id_dir)
        .chain(&previous_app_id_dirs)
        .filter(|_| !ephemeral)
        .cloned()
        .collect();
    let over = over_own_data(&h, &own, &used_dirs(&ctx, is_cli));
    let whole_home = shares_whole_home(&ctx, &profile, &h, &special, &own_paths);
    for w in check_own_dirs(&h, &own, &over, whole_home, dry)? {
        crate::warn(&w);
    }
    // only an app that can write the whole home gets this far with one
    let kept: Vec<String> = over.into_iter().map(|(d, _)| d).collect();
    let mut hide = HiddenPlaces::new(&own, kept.clone());
    hide.look(&h, dry);

    // [+] Host theming (architecture.md 6.13): the toolkit configuration
    // and the Qt plugins the host selects; mounted below.
    if host_theming {
        let base = host_config_base(&app_id_dir, eph_dir.as_ref(), &util::realpath);
        let (config, roots) = plan_host_config(&h, &ctx, &base, &theming_plan.qt.keys, &data_dirs);
        theming_plan.config = config;
        theming_plan.store_roots = roots;
    }

    // ---- A: store closure, host closures, FHS shims ----
    bw.add(&["--clearenv"]);
    let hc = HostClosures::new(
        &profile,
        dry,
        &h.home,
        &format!("{}/.flatnix/cache/v{}", h.real_rt, host::CACHE_FORMAT),
    );
    let mut binds: BTreeSet<String> = closure.clone();
    let mut gpu: Vec<(String, String)> = Vec::new();
    let want_alsa = wants_alsa(
        sockets,
        devices,
        !profile.permissions.extra_binds.is_empty() || fs_may_reach_sound_server(&ctx.filesystems),
    );
    if !want_alsa {
        crate::debug("no sound access (pulseaudio socket, devices=all, run-dir filesystem, extra binds): not binding ALSA configuration");
    }
    for (host_path, is_gpu) in [
        ("/run/opengl-driver", true),
        ("/run/opengl-driver-32", true),
        ("/etc/fonts", false),
        ("/etc/asound.conf", false),
    ] {
        if host_path == "/etc/asound.conf" && !want_alsa {
            continue;
        }
        if !gui && host_path != "/etc/asound.conf" {
            continue;
        }
        if let Some(root) = HostClosures::root_of(host_path) {
            binds.extend(hc.closure_of(&root));
            if is_gpu {
                gpu.push((host_path.to_string(), util::realpath(host_path).unwrap_or(root)));
            }
        }
    }
    // [+] /etc/alsa on NixOS is a real directory of links into /etc/static
    // and the store: each entry is bound at its own name (step C) and the
    // closures of the store roots behind them are bound here.
    let alsa = if want_alsa { alsa_entries() } else { Vec::new() };
    for (_, real) in &alsa {
        if let Some(root) = util::store_root(real) {
            binds.extend(hc.closure_of(&root));
        }
    }
    let host_fonts = if gui {
        host_fonts(&h, &hc, &mut binds)
    } else {
        fonts::HostFonts::default()
    };
    for la in env::LOCALE_ARCHIVE_VARS.iter().filter_map(|k| std::env::var(k).ok()) {
        if let Some(root) = util::realpath(&la).and_then(|r| util::store_root(&r)) {
            binds.insert(root);
        }
    }
    let sys_icons = "/run/current-system/sw/share/icons";
    let sys_icons_real = util::realpath(sys_icons).filter(|r| gui && util::is_dir(r));
    if sys_icons_real.is_some() {
        binds.extend(hc.farm_dirs(sys_icons));
    }
    // $XDG_DATA_HOME/icons is app-writable: it is mounted (step K) but never
    // walked, so its store links resolve only into what is bound anyway.
    // [+] The user's Nix profiles are not walked either: binding the targets
    // of their icon farms would list the user's installed packages under
    // /nix/store (and in mountinfo). Only their icon themes are mounted, at
    // /run/host/profile-share/<n>/icons/<theme> (step K).
    let user_icons = format!("{}/icons", h.data_home);
    // [+] cli inheritPath: closures of the caller's store PATH entries.
    for e in &inherited_path {
        if let Some(root) = util::store_root(e) {
            binds.extend(hc.closure_of(&root));
        }
    }
    // [+] Host theming: Qt plugins with their closures (a plugin whose
    // closure is unknown is not used: it would fail to load), and the store
    // files the toolkit configuration names.
    theming_plan.qt.plugins.retain(|p| {
        let c = hc.closure_of(&p.root);
        if !dry && c.len() < 2 {
            crate::debug(&format!("host theming: Qt plugin {} skipped: closure unknown", p.real));
            return false;
        }
        binds.extend(c);
        true
    });
    for root in &theming_plan.store_roots {
        binds.extend(hc.closure_of(root));
    }
    let whole_store = cli_cfg.as_ref().is_some_and(|c| c.nix_store == "all");
    if whole_store {
        // [+] cli nixStore = "all" (I5 exception, docs/cli-sandbox.md 5.8)
        bw.add(&["--ro-bind", "/nix/store", "/nix/store"]);
    } else {
        for p in &binds {
            add_store_bind(&mut bw, p, &binds);
        }
        add_font_links(&mut bw, &host_fonts.links, &binds);
    }
    crate::debug(&format!("store binds: {} paths", binds.len()));
    let fhs_mode = profile.fhs.rootfs.is_some();
    let custom_usr = rl.as_mut().and_then(|r| r.usr.take());
    let has_custom_usr = custom_usr.is_some();
    // [+] the custom /usr's loader-cache directories in the runtime dir,
    // made private to the relaunch below (docs/spawn.md 5.3)
    let mut usr_ld_dirs = custom_usr
        .as_ref()
        .map(|u| relaunch::usr_ld_cache_dirs(u, &format!("/run/user/{}", h.uid)))
        .unwrap_or_default();
    // its destination is in the caller-writable shared runtime dir: only
    // with a bwrap that resolves it in the new root (docs/spawn.md 5.12 A)
    if !usr_ld_dirs.is_empty() && !dry {
        if let Err(why) = relaunch::bwrap_mounts_in_root(&bwrap_path, !bwrap_unprivileged) {
            crate::warn(&format!(
                "the relaunch shares its loader-cache directory with its caller ({}). \
                 bubblewrap 0.12 or later is needed to make it private",
                why
            ));
            usr_ld_dirs.clear();
        }
    }
    if let Some(usr) = custom_usr {
        // relaunch with usr-fd (pressure-vessel): that tree at /usr, the
        // caller's root at /run/parent (docs/spawn.md 5.3)
        relaunch::add_usr_args(&mut bw, usr, fhs_mode.then_some(&profile.fhs), &closure, &gpu)?;
    } else if fhs_mode {
        // FHS mode (architecture.md 6.14): the package's FHS root instead of
        // the two shims; it has its own /bin/sh and /usr/bin/env.
        fhs::add_root_args(&mut bw, &profile.fhs, &closure)?;
        if let Some(r) = &rl {
            if let Some(data) = relaunch::caller_ld_cache(r.caller_proc_root) {
                bw.add_data("fhs-ld-cache", &data, fhs::CACHE_FILE);
            }
        }
    } else {
        bw.add(&["--symlink", &profile.fhs.bin_sh, "/bin/sh"]);
        bw.add(&["--symlink", &profile.fhs.usr_bin_env, "/usr/bin/env"]);
    }

    // ---- B: flatpak_run_setup_base_argv ----
    let pid_mode = rl.as_ref().map(|r| r.pid_mode).unwrap_or(relaunch::PidMode::New);
    if pid_mode != relaunch::PidMode::New {
        if !bwrap_unprivileged {
            return Err(Error::setup("refusing a setuid bwrap for sub-instances"));
        }
        // joining the caller's user namespace, which already has nested
        // user namespaces disabled
        bw.add(&["--assert-userns-disabled"]);
    } else if bwrap_unprivileged {
        if userns {
            // [+] cli allowUserNamespaces (I4 exception, docs/cli-sandbox.md 5.10),
            // or a GUI app's options.userNamespaces (docs/apps.md, "Firefox-based browsers")
            bw.add(&["--unshare-user"]);
        } else {
            bw.add(&["--unshare-user", "--disable-userns"]);
        }
    }
    let run_dir = format!("/run/user/{}", h.uid);
    bw.add(&["--proc", "/proc"]);
    if pid_mode != relaunch::PidMode::Share {
        bw.add(&["--unshare-pid"]);
    }
    if relaunching {
        // docs/spawn.md 5.8: the portal tracks flatnix-spawn's pid and may
        // SIGKILL it; the kernel then ends the sandbox
        bw.add(&["--die-with-parent"]);
    }
    bw.add(&["--dir", "/tmp", "--dir", "/var/tmp", "--dir", "/run/host"]);
    bw.add(&[
        "--perms",
        "0700",
        "--dir",
        &run_dir,
        "--setenv",
        "XDG_RUNTIME_DIR",
        &run_dir,
    ]);
    bw.add(&[
        "--symlink",
        "../run",
        "/var/run",
        "--ro-bind-try",
        "/proc/self/ns/user",
        "/run/.userns",
    ]);
    bw.add(&["--symlink", "/etc/timezone", "/var/db/zoneinfo"]);
    for d in SYSFS_DIRS {
        if util::access_rx(d) {
            bw.add(&["--ro-bind", d, d]);
        }
    }
    let passwd_home = cli_st.as_ref().map(|c| c.home.as_str()).unwrap_or(&h.home);
    let passwd = format!(
        "{}:x:{}:{}:{}:{}:{}\nnfsnobody:x:65534:65534:Unmapped user:/:/sbin/nologin\n",
        h.user, h.uid, h.gid, h.real_name, passwd_home, DEFAULT_SHELL
    );
    let mut group = String::new();
    if let Some(g) = group_name(h.gid) {
        group.push_str(&format!("{}:x:{}:{}\n", g, h.gid, h.user));
    }
    group.push_str("nfsnobody:x:65534:\n");
    bw.add_data("passwd", passwd.as_bytes(), "/etc/passwd");
    if is_cli {
        // [+] cli mode: the host name, which uname() shows anyway (the UTS
        // namespace is shared, as in Flatpak); tools that read the file
        // (prompts, logs) otherwise fail (docs/cli-sandbox.md 5.5)
        let node = x11::nodename();
        if !node.is_empty() && !node.contains(['\n', '\0']) {
            bw.add_data("hostname", format!("{}\n", node).as_bytes(), "/etc/hostname");
        }
    }
    bw.add_data("group", group.as_bytes(), "/etc/group");
    bw.add_data("pkcs11-conf", PKCS11_CONF.as_bytes(), "/etc/pkcs11/pkcs11.conf");
    add_machine_id(&mut bw);
    // flatnix /etc set (replaces the runtime's /etc)
    bw.add_data("nsswitch", NSSWITCH.as_bytes(), "/etc/nsswitch.conf");
    if let Some(r) = util::realpath("/etc/fonts").filter(|r| gui && util::is_dir(r)) {
        bw.add(&["--ro-bind", &r, "/etc/fonts"]);
    }
    for f in CA_BUNDLES {
        if let Some(r) = util::realpath(f) {
            bw.add(&["--ro-bind", &r, f]);
        }
    }
    if let Some(r) = util::realpath("/etc/asound.conf").filter(|_| want_alsa) {
        bw.add(&["--ro-bind", &r, "/etc/asound.conf"]);
    }
    for (dest, real) in &alsa {
        bw.add(&["--ro-bind", real, dest]);
    }
    bw.add(&["--symlink", "../run/host/os-release", "/etc/os-release"]);
    for (src, dst) in [
        ("cache", "/var/cache"),
        ("data", "/var/data"),
        ("config", "/var/config"),
        ("cache/tmp", "/var/tmp"),
    ] {
        if is_cli {
            // Flatpak app conventions; a cli sandbox has its private home only
            break;
        }
        let role = format!("var-{}", util::basename(dst));
        let fd = match &app_dir_fd {
            Some(dfd) => FdSource::Owned(
                mkdir_open_beneath(dfd.as_raw_fd(), src, 0o755)
                    .map_err(|e| Error::setup(format!("{}/{}: {}", app_id_dir, src, e)))?,
            ),
            None => FdSource::Dry,
        };
        bw.add_host_fd("--bind-fd", &role, fd, &util::build_filename(&app_dir, src), dst);
    }
    // tzdata
    let tz = host_timezone();
    if let Some(tzdir) = host_tzdir().filter(|_| fhs_mode || has_custom_usr) {
        fhs::add_tz_args(&mut bw, &tzdir, &tz);
    } else if let Some(tzdir) = host_tzdir() {
        bw.add(&["--ro-bind", &tzdir, "/usr/share/zoneinfo"]);
        bw.add(&["--symlink", &format!("../usr/share/zoneinfo/{}", tz), "/etc/localtime"]);
        bw.add(&["--symlink", "../usr/share/zoneinfo", "/etc/zoneinfo"]);
    }
    bw.add_data("timezone", format!("{}\n", tz).as_bytes(), "/etc/timezone");
    seccomp.add_to(&mut bw);
    // monitor
    // A file the profile binds itself is no link here: bwrap cannot mount
    // over one. An optional bind without its source is not mounted.
    let bound = |f: &str| {
        profile.permissions.extra_binds.iter().any(|b| {
            let dest = expand_bind_path(b.dest.as_deref().unwrap_or(&b.src), &h, true);
            let skipped = b.optional && !util::exists(&expand_bind_path(&b.src, &h, false));
            !skipped && util::canonicalize_filename(&dest) == f
        })
    };
    let mut follow_resolv_conf = false;
    match portal::request_session(&mut session).map(|sd| portal::checked_session_data(sd, &h.real_rt, h.uid)) {
        Some(sd) => {
            if let Some(mp) = &sd.monitor_path {
                bw.add(&["--ro-bind", mp, "/run/host/monitor"]);
                for f in ["resolv.conf", "host.conf", "hosts", "gai.conf"] {
                    let dest = format!("/etc/{}", f);
                    if (f == "resolv.conf" && private_net) || bound(&dest) {
                        continue;
                    }
                    bw.add(&["--symlink", &format!("/run/host/monitor/{}", f), &dest]);
                }
            }
            if let Some(p11) = &sd.pkcs11_socket {
                bw.add_data(
                    "p11-kit-trust",
                    b"# This overrides the runtime p11-kit-trusted module with a client one talking to the trust module on the host\nmodule: p11-kit-client.so\n",
                    "/etc/pkcs11/modules/p11-kit-trust.module",
                );
                bw.add(&["--ro-bind", p11, "/run/flatpak/p11-kit/pkcs11"]);
                bw.unset_env("P11_KIT_SERVER_ADDRESS");
                bw.add_runtime_dir_member("p11-kit");
            }
        }
        None => {
            for f in ["/etc/resolv.conf", "/etc/host.conf", "/etc/hosts", "/etc/gai.conf"] {
                if f == monitor::RESOLV_CONF && (private_net || !bound(f)) {
                    // [+] followed while the sandbox runs (step D)
                    follow_resolv_conf = !private_net;
                    continue;
                }
                if util::exists(f) {
                    bw.add(&["--ro-bind", f, f]);
                }
            }
        }
    }
    // [+] options.network: the resolvers pasta forwards (netns.rs)
    if private_net {
        bw.add_data(
            "resolv-conf",
            netns::resolv_conf(&std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default()).as_bytes(),
            "/etc/resolv.conf",
        );
    }

    // ---- D: flatpak_run_add_app_info_args ----
    let inst = match early_inst.take() {
        Some(i) => Some(i),
        None if dry => None,
        None => Some(instance::allocate(&base)?),
    };
    if !dry {
        crate::spawn::record::gc(&h.real_rt);
    }
    let instance_id = inst
        .as_ref()
        .map(|i| i.id.clone())
        .unwrap_or_else(|| "{instance-id}".into());
    let instance_dir = format!("{}/{}", base, instance_id);
    let sandbox_inst = format!("/run/flatpak/.flatpak/{}", instance_id);
    bw.add(&[
        "--ro-bind",
        &instance_dir,
        &sandbox_inst,
        "--lock-file",
        &format!("{}/.ref", sandbox_inst),
    ]);
    bw.add_runtime_dir_member(".flatpak");
    let resolv_monitor = if follow_resolv_conf {
        add_resolv_conf(&mut bw, &instance_dir)
    } else {
        None
    };

    let mut kf = KeyFile::new();
    kf.set_string("Application", "name", &app_id);
    kf.set_string("Application", "runtime", &profile.flatpak_info.runtime);
    kf.set_string("Instance", "instance-id", &instance_id);
    kf.set_string("Instance", "instance-path", &app_id_dir);
    kf.set_string("Instance", "branch", &profile.flatpak_info.branch);
    kf.set_string("Instance", "arch", &profile.flatpak_info.arch);
    kf.set_string("Instance", "flatpak-version", &profile.flatpak_info.flatpak_version);
    let session_bus = cli_cfg.as_ref().map_or(true, |c| c.session_bus) && bus_checked;
    if sockets & SOCKET_SESSION_BUS == 0 && session_bus {
        kf.set_boolean("Instance", "session-bus-proxy", true);
    }
    if sockets & SOCKET_SYSTEM_BUS == 0 {
        kf.set_boolean("Instance", "system-bus-proxy", true);
    }
    if !opts_p.a11y_bus {
        kf.set_boolean("Instance", "no-a11y-bus", true);
    }
    kf.set_string("Instance", "flatnix-version", crate::VERSION);
    if ephemeral {
        kf.set_boolean("Instance", instance::EPHEMERAL_KEY, true);
    }
    ctx.save_metadata(true, &mut kf);
    let info_data = kf.to_data();
    let info_path = format!("{}/info", instance_dir);

    let mut owned_inst_lock = None;
    let (info_fd1, info_fd2, info_fd3, bwrapinfo_fd) = if let Some(i) = inst {
        let tmp = format!("{}/.info.tmp", instance_dir);
        std::fs::write(&tmp, &info_data).map_err(|e| Error::setup(format!("{}: {}", tmp, e)))?;
        std::fs::rename(&tmp, &info_path).map_err(|e| Error::setup(format!("{}: {}", info_path, e)))?;
        let o = |p: &str, fl: i32| {
            util::open_fd(p, fl, 0o644).map_err(|e| Error::setup(format!("Failed to open {}: {}", p, e)))
        };
        let f1 = o(&info_path, libc::O_RDONLY | libc::O_CLOEXEC)?;
        let f2 = o(&info_path, libc::O_RDONLY | libc::O_CLOEXEC)?;
        let f3 = o(&info_path, libc::O_RDONLY | libc::O_CLOEXEC)?;
        let bi = o(
            &format!("{}/bwrapinfo.json", instance_dir),
            libc::O_RDWR | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC,
        )?;
        // run-environ (flatpak_run_save_environ)
        // [+] FLATNIX_INSTANCE_ID names this instance to flatnix-spawn,
        // which flatpak-portal starts with this file as its environment
        // (docs/spawn.md 3.1); an inherited value is dropped first.
        let mut environ = Vec::new();
        for (k, v) in std::env::vars_os() {
            use std::os::unix::ffi::OsStrExt;
            if k == "FLATNIX_INSTANCE_ID" {
                continue;
            }
            environ.extend_from_slice(k.as_bytes());
            environ.push(b'=');
            environ.extend_from_slice(v.as_bytes());
            environ.push(0);
        }
        environ.extend_from_slice(format!("FLATNIX_INSTANCE_ID={}", i.id).as_bytes());
        environ.push(0);
        let re = format!("{}/run-environ", i.private_dir);
        let fd = util::open_fd(
            &re,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
            0o400,
        )
        .map_err(|e| Error::setup(format!("{}: {}", re, e)))?;
        util::write_all(fd.as_raw_fd(), &environ).map_err(|e| Error::setup(format!("{}: {}", re, e)))?;
        owned_inst_lock = Some(i.lock);
        (
            FdSource::Owned(f1),
            FdSource::Owned(f2),
            FdSource::Owned(f3),
            FdSource::Owned(bi),
        )
    } else {
        (FdSource::Dry, FdSource::Dry, FdSource::Dry, FdSource::Dry)
    };
    bw.add(&["--perms", "0600"]);
    bw.add_fd_arg("--file", "flatpak-info-file", info_fd1, Some("/.flatpak-info"));
    bw.add_fd_arg("--ro-bind-data", "flatpak-info-data", info_fd2, Some("/.flatpak-info"));
    bw.add(&["--setenv", "container", "flatpak"]);
    bw.add_data("container-manager", b"flatpak\n", "/run/host/container-manager");
    bw.add_fd_arg("--info-fd", "info", bwrapinfo_fd, None);

    // ---- E: per-app shared xdg runtime dir ----
    let per_app = if dry {
        None
    } else {
        Some(instance::ensure_per_app_dir(&base, &app_id)?)
    };
    let xdg_run = match &per_app {
        Some(pa) => instance::ensure_per_app_subdir(pa, "xdg-run")?,
        None => format!("{}/{}/xdg-run", base, app_id),
    };
    bw.add(&["--bind", &xdg_run, &run_dir]);
    // [+] relaunch with a custom /usr whose loader cache lives in the
    // shared runtime dir: a private copy of that directory, taken from the
    // caller's view now, over the shared one (docs/spawn.md 5.3)
    if let Some(r) = &rl {
        for (n, d) in usr_ld_dirs.iter().enumerate() {
            let dest = format!("{}/{}", run_dir, d.rel);
            let src = format!("{}-private/ldso-{}", instance_dir, n);
            if dry {
                bw.add(&["--bind", &src, &dest]);
            } else if relaunch::copy_caller_runtime_subdir(r.caller_proc_root, &run_dir, d, &src)? {
                crate::debug(&format!("private loader-cache directory {} for {}", src, dest));
                bw.add(&["--bind", &src, &dest]);
            }
        }
    }

    // ---- F: flatpak_run_add_dconf_args ----
    // [+] Only with options.dconf (security.flatnix.dconf.enable; dconf.rs,
    // security-tradeoffs.md 4.17), and not for cli profiles (no app data
    // directory).
    if opts_p.dconf && !is_cli {
        add_dconf_args(&mut bw, &ctx, &app_id, &h, app_dir_fd.as_ref().filter(|_| !dry));
    }

    // ---- G: document portal ----
    let mut doc_portal_available = false;
    if opts_p.document_portal {
        // [+] bound only if the user's own FUSE mount (portal::document_mount)
        if let Some(mp) = portal::document_mount(&mut session, &[&h.runtime_dir, &h.real_rt], h.uid, dry) {
            bw.add(&["--bind", &format!("{}/by-app/{}", mp, app_id), "/run/flatpak/doc"]);
            bw.add_runtime_dir_member("doc");
            doc_portal_available = true;
        }
    }

    // ---- H: flatpak_run_add_environment_args ----
    if shares & SHARED_IPC == 0 {
        bw.add(&["--unshare-ipc"]);
    }
    if shares & SHARED_NETWORK == 0 || private_net {
        bw.add(&["--unshare-net"]);
    }
    // [+] options.network (netns.rs): bwrap waits until the launcher has
    // connected its namespace (gate.rs)
    let net = if private_net {
        let mode = profile
            .options
            .network
            .as_deref()
            .and_then(netns::Mode::parse)
            .ok_or_else(|| Error::usage("invalid options.network"))?;
        let pasta = profile
            .tools
            .pasta
            .clone()
            .ok_or_else(|| Error::usage("options.network needs tools.pasta"))?;
        // the namespace must belong to the sandbox's own user namespace,
        // which a setuid bwrap does not create
        if !bwrap_unprivileged {
            return Err(Error::setup("options.network needs a bwrap that is not setuid"));
        }
        if !dry && !util::is_regular(&pasta) {
            return Err(Error::setup(format!("pasta {} not found (options.network)", pasta)));
        }
        if dry {
            net_dry = Some(netns::dry_argv(&pasta));
        }
        Some((mode, pasta))
    } else {
        None
    };
    let per_app_dev_shm = || match &per_app {
        Some(pa) => instance::ensure_per_app_dev_shm(pa, &app_id),
        None => Ok("{per-app-dev-shm}".to_string()),
    };
    let shared_shm = features & FEATURE_PER_APP_DEV_SHM != 0;
    add_devices(&mut bw, devices, shared_shm.then_some(&per_app_dev_shm))?;

    // exports (flatpak_context_get_exports_full)
    let mut ex = Exports::new(export_guard(&h));
    // what the sandbox can write other than through an export
    writable_binds(&ctx, &profile, &h, &mut ex);
    also.iter().for_each(|p| ex.also_writable(p));
    if let Some(c) = &cli_st {
        // projectReadOnly and protectHostExecuted
        ex.add_overlaid(&c.project.root);
    }
    ex.keep_visible(kept.clone());
    let (xdg_dirs_conf, home_access) = export_context(
        &ctx,
        &mut ex,
        &h,
        &special,
        (!ephemeral).then_some(app_id_dir.as_str()),
        &previous_app_id_dirs,
        is_cli,
        !dry,
    );
    // a relaunch is part of a launch that has said it
    let lost = match &rl {
        None => userdirs::lost(&ctx, &profile, &h, &special, &ex, home_access, dry),
        Some(_) => Vec::new(),
    };
    if let Some(m) = userdirs::message(&lost) {
        crate::warn(&m);
    }
    if let Some(e) = ex.not_pinned.take() {
        return Err(Error::usage(format!(
            "This app could move a directory that flatnix hides: {}. Refusing to start",
            e
        )));
    }
    if let Some(c) = &cli_st {
        // [+] The project root, read-write at its real path (C1 checked),
        // bound from the fd the checks ran on.
        let fd = if dry {
            None
        } else {
            Some(
                c.root_fd
                    .try_clone()
                    .map_err(|e| Error::setup(format!("{}: {}", c.project.root, e)))?,
            )
        };
        ex.add_path_expose_fd(FsMode::ReadWrite, &c.project.root, "project-root", fd)
            .map_err(|e| Error::usage(format!("cannot share the project {}: {}", c.project.root, e.msg())))?;
        // below a read-write grant the tool could move the project aside,
        // with its protected paths, and put a directory of its own there
        if !c.mounts.is_empty() {
            ex.pin_parents(&c.project.root)
                .map_err(|e| Error::usage(format!("cannot share the project {}: {}", c.project.root, e.msg())))?;
        }
    }
    // [+] Granted paths that are symlinks into the store (Home Manager's
    // dotfiles): Flatpak exports the target; flatnix binds the target's store
    // closure read-only (never the whole store) and recreates the link.
    let mut extra_store: BTreeSet<String> = BTreeSet::new();
    // Not the host's system or profiles (as for host theming and
    // read-only extraBinds): their closures list its packages and hold its
    // configuration, and an app may have made the link.
    let deny_roots: std::cell::OnceCell<(BTreeSet<String>, BTreeSet<String>)> = std::cell::OnceCell::new();
    let denied = || deny_roots.get_or_init(|| (nix_profile_store_roots(&h), system_store_roots()));
    let deny = |root: &str| denied().0.contains(root) || is_profile_store_path(root);
    // a user's own dotfiles may name the user's profile (Home Manager's font
    // configuration does), but not the system
    let store_closure = |root: &str| {
        Some(root)
            .filter(|r| !deny(r))
            .map(|r| hc.closure_of(r))
            .filter(|c| !c.iter().any(|p| denied().1.contains(p)))
    };
    // the same for a bind whose links end in the store
    let store_ok = |real: &str| match util::store_root(real) {
        Some(r) if !whole_store && store_closure(&r).is_none() => Err(format!(
            "it leads to {}, which is or holds the host's system configuration or a Nix profile",
            real
        )),
        _ => Ok(()),
    };
    for root in ex.store_roots.iter().filter(|_| !whole_store) {
        let Some(closure) = store_closure(root) else {
            crate::warn(&format!(
                "Not sharing {} with sandbox: a granted path links to it, and it is or holds the host's \
                 system configuration or a Nix profile, which is never bound",
                root
            ));
            continue;
        };
        extra_store.extend(closure.into_iter().filter(|p| !binds.contains(p)));
    }
    let mut all_store: BTreeSet<String> = binds.union(&extra_store).cloned().collect();
    for p in extra_store.iter().filter(|_| !whole_store) {
        add_store_bind(&mut bw, p, &all_store);
    }

    if ex.path_is_visible("/tmp") {
        // shared with the host already
    } else {
        let tmp = match &per_app {
            Some(pa) => instance::ensure_per_app_subdir(pa, "tmp")?,
            None => format!("{}/{}/tmp", base, app_id),
        };
        bw.add(&["--bind", &tmp, "/tmp"]);
    }

    // flatpak_context_append_bwrap_filesystem
    // [+] cli mode: the XDG defaults below the private home (a fresh
    // home), and no HOST_XDG_* (they name the real home).
    let xdg_subs: [(&str, &str); 4] = if is_cli {
        [
            ("XDG_DATA_HOME", ".local/share"),
            ("XDG_CONFIG_HOME", ".config"),
            ("XDG_CACHE_HOME", ".cache"),
            ("XDG_STATE_HOME", ".local/state"),
        ]
    } else {
        [
            ("XDG_DATA_HOME", "data"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_STATE_HOME", ".local/state"),
        ]
    };
    for (k, sub) in xdg_subs {
        bw.set_env(k, &format!("{}/{}", app_id_dir, sub));
    }
    for k in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"] {
        if let Some(v) = std::env::var(k).ok().filter(|_| !is_cli) {
            bw.set_env(&format!("HOST_{}", k), &v);
        }
    }
    // [+] readOnlyRoot: $HOME is an ephemeral tmpfs instead of --dir, mounted
    // before anything that lands below it.
    // At the real path: exports re-create symlinked components (e.g.
    // /home -> var/home) and key $HOME by its real path.
    let home_tmpfs = if opts_p.read_only_root && !ex.path_is_visible(&h.home) {
        let home_real = util::realpath(&h.home).unwrap_or_else(|| h.home.clone());
        bw.add(&["--tmpfs", &home_real]);
        Some(home_real)
    } else {
        None
    };
    if !home_access && !is_cli {
        for persist in &ctx.persistent {
            // checked before the dry-run shortcut, so that a dry run shows
            // what a launch binds (mkdir_open_beneath refuses the same)
            if persist.split('/').any(|c| c == "..") {
                crate::warn(&format!(
                    "Failed to create persist path {}: '..' not supported in --persist paths",
                    persist
                ));
                continue;
            }
            let dest = util::build_filename(&h.home, persist);
            let path = util::build_filename(&app_dir, persist);
            let src = match &app_dir_fd {
                Some(dfd) => match mkdir_open_beneath(dfd.as_raw_fd(), persist, 0o755) {
                    Ok(fd) => FdSource::Owned(fd),
                    Err(e) => {
                        crate::warn(&format!("Failed to create persist path {}: {}", persist, e));
                        continue;
                    }
                },
                None => FdSource::Dry,
            };
            // flatpak_bwrap_add_bind_arg: realpath of the destination's
            // parent. [+] As the sandbox resolves it: a link that only the
            // host's home has does not lead there. bwrap creates a missing
            // directory in the sandbox's own home.
            let at = util::build_filename(&ex.follow_inside(&util::dirname(&dest)), &util::basename(&dest));
            // [+] A grant can bring a link along that stands there. The
            // app finds the directory where the link leads.
            let dest_real = match ex.makes_link(&at).then(|| ex.follow_inside(&at)) {
                Some(to) if holds_mounts(&bw, &ex, &h, &to) => {
                    crate::warn(&format!(
                        "{} is a symbolic link to {}, where nothing else can be mounted. This app keeps its own \
                         {} and does not see the link",
                        at, to, persist
                    ));
                    ex.leave_out_link(&at);
                    at
                }
                Some(to) => to,
                None => at,
            };
            bw.add_host_fd("--bind-fd", &format!("persist:{}", persist), src, &path, &dest_real);
        }
    }
    {
        let src = format!("{}/app/{}", h.real_rt, app_id);
        let ok = dry || util::mkdir_p(&src, 0o700).is_ok();
        if ok {
            bw.add(&["--bind", &src, &format!("/run/flatpak/app/{}", app_id)]);
        }
        bw.add_runtime_dir_member("app");
    }
    ex.append_bwrap_args(&mut bw, home_tmpfs.as_deref());
    // [+] Ephemeral run: the fresh data directory at ~/.var/app/<appId>,
    // after the exports' tmpfs on ~/.var/app and before anything that is
    // mounted below it.
    if let Some(e) = &eph_dir {
        let src = match &app_dir_fd {
            Some(fd) => FdSource::Owned(
                fd.try_clone()
                    .map_err(|err| Error::setup(format!("{}: {}", e.backing, err)))?,
            ),
            None => FdSource::Dry,
        };
        bw.add_host_fd("--bind-fd", "ephemeral-app-data", src, &e.backing, &e.dest);
    }
    // [+] Host paths the exports hide (export_context): the permission
    // override directory and Flatpak's user directory. The mirror binds
    // below show xdg-* subpaths a second time, at the app's own XDG
    // directories, so they get the same refusal and mask there. The data of
    // the apps is only masked: $XDG_DATA_HOME may be in it.
    let existing =
        |hidden: Vec<Hidden>| -> Vec<String> { places(&hidden).into_iter().filter(|d| util::is_dir(d)).collect() };
    let (never, mut hidden) = (existing(hidden_config(&h)), existing(hidden_all(&h)));
    hidden.retain(|d| !kept.contains(d));
    let rt_guard = [h.real_rt.clone(), h.runtime_dir.clone()];
    // the read-write ones: (source, destination, what is masked in it)
    let mut mirrors: Vec<(String, String, Vec<String>)> = Vec::new();
    for (fs, mode) in &ctx.filesystems {
        let Some((prefix, rest)) = xdg_user_dir_prefix(fs) else {
            continue;
        };
        let (base_dir, where_) = match (prefix, is_cli) {
            ("xdg-data", false) => (&h.data_home, "data"),
            ("xdg-cache", false) => (&h.cache_home, "cache"),
            ("xdg-config", false) => (&h.config_home, "config"),
            ("xdg-data", true) => (&h.data_home, ".local/share"),
            ("xdg-cache", true) => (&h.cache_home, ".cache"),
            ("xdg-config", true) => (&h.config_home, ".config"),
            _ => continue,
        };
        if rest.is_empty() || *mode < FsMode::ReadOnly {
            continue;
        }
        let xdg_path = util::build_filename(base_dir, rest);
        if util::is_dir(&xdg_path) || util::is_regular(&xdg_path) {
            let in_app = format!("{}/{}/{}", app_id_dir, where_, rest);
            let opt = if *mode == FsMode::ReadOnly {
                "--ro-bind"
            } else {
                "--bind"
            };
            // opened where it was judged to lead, under the rules for
            // links of the export above
            let src = ex.source(&xdg_path, *mode, dry, &|real, _| match mirror_refusal(
                real, base_dir, &never, &rt_guard,
            ) {
                Some(why) => Err(why),
                None => store_ok(real),
            });
            let src = match src {
                Ok(s) => s,
                Err(e) => {
                    let msg = format!("Not sharing \"{}\" with sandbox: {}", xdg_path, e.msg());
                    match e {
                        // the export has said so
                        ExportError::Link(..) | ExportError::NotFound(_) => crate::debug(&msg),
                        _ => crate::warn(&msg),
                    }
                    continue;
                }
            };
            let real = src.path.clone();
            if add_app_bind_arg(&mut bw, opt, src, &in_app, eph_dir.as_ref()) {
                let dest = util::build_filename(
                    &util::realpath(&util::dirname(&in_app)).unwrap_or_else(|| util::dirname(&in_app)),
                    &util::basename(&in_app),
                );
                let masked: Vec<String> = hidden
                    .iter()
                    .filter_map(|d| relative_below(d, &real).map(str::to_string))
                    .collect();
                mask_dirs(&mut bw, &masked, &dest);
                if *mode != FsMode::ReadOnly {
                    mirrors.push((real, dest, masked));
                }
            }
        }
    }
    let config_sub = if is_cli { ".config" } else { "config" };
    if home_access {
        let src = format!("{}/user-dirs.dirs", h.config_home);
        if util::exists(&src) {
            let check = |real: &str, app_made: bool| {
                if !util::is_regular(real) {
                    return Err("it is not a regular file".to_string());
                }
                if app_made {
                    store_ok(real)
                } else {
                    Ok(())
                }
            };
            match ex.source(&src, FsMode::ReadOnly, dry, &check) {
                Ok(s) => {
                    let dest = format!("{}/{}/user-dirs.dirs", app_id_dir, config_sub);
                    add_app_bind_arg(&mut bw, "--ro-bind", s, &dest, eph_dir.as_ref());
                }
                Err(e) => crate::warn(&format!("Not sharing \"{}\" with sandbox: {}", src, e.msg())),
            }
        }
    } else if !xdg_dirs_conf.is_empty() {
        bw.add_data(
            "user-dirs",
            xdg_dirs_conf.as_bytes(),
            &format!("{}/{}/user-dirs.dirs", app_id_dir, config_sub),
        );
    }
    // [+] Host theming: the host's toolkit configuration directories over
    // the app's own, read-only (architecture.md 6.13).
    let mut theme_binds = ThemeBinds::of_host(&h);
    add_host_config_args(
        &mut bw,
        &mut theme_binds,
        &theming_plan.config,
        &app_id_dir,
        app_dir_fd.as_ref(),
    );

    // sockets
    let mut wayland_context_failure: Option<String> = None;
    let mut wayland_socket = wayland::add_wayland_args(
        &mut bw,
        &h.real_rt,
        &app_id,
        &instance_id,
        sockets & SOCKET_WAYLAND != 0,
        sockets & SOCKET_INHERIT_WAYLAND_SOCKET != 0,
        &opts_p.wayland_security_context,
        userns,
        &mut wayland_context_failure,
    )
    .map_err(Error::setup)?;
    let hd = sockets::HostDirs {
        home: &h.home,
        config_home: &h.config_home,
        runtime_dir: &h.real_rt,
        uid: h.uid,
    };
    sockets::add_socket_args_environment(
        &mut bw,
        shares,
        sockets,
        &hd,
        profile.tools.gpgconf.as_deref(),
        devices,
        opts_p.audio.as_deref() == Some(crate::profile::AUDIO_PLAYBACK_ONLY),
    );
    // [+] relaunch: the caller's own display (a nested compositor's) wins
    // over the session's, for the sockets the relaunch is granted
    // (docs/spawn.md 5.6)
    if let Some(r) = &rl {
        wayland_socket |= relaunch::apply_caller_display(
            &mut bw,
            &relaunch::caller_display(&r.env, &r.unset_env),
            sockets & SOCKET_X11 != 0,
            sockets & SOCKET_WAYLAND != 0,
            &run_dir,
        );
    }
    // [+] the session type names the display the sandbox has (6.6 step 6);
    // the app's own value, or one a relaunch caller passes explicitly, wins
    let explicit = ctx.env.contains_key("XDG_SESSION_TYPE")
        || rl
            .as_ref()
            .is_some_and(|r| env::caller_names(&r.env, &r.unset_env, "XDG_SESSION_TYPE"));
    if let Some(old) = env::match_session_type(&mut bw.env, wayland_socket, explicit) {
        // {:?}: on a relaunch the old value can come from the caller
        crate::debug(&format!(
            "session type: XDG_SESSION_TYPE={} -> {:?} (the only display in the sandbox)",
            old.map_or_else(|| "unset".to_string(), |v| format!("{:?}", v)),
            bw.env["XDG_SESSION_TYPE"]
        ));
    }

    // buses
    let log = std::env::var("FLATNIX_LOG_DBUS").unwrap_or_default();
    let log_bus = |b: &str| log.split(',').any(|x| x.trim() == b);
    // [+] audit mode (audit.rs): the session bus proxy logs into a pipe the
    // launcher reads; not for a relaunch (flatnix-spawn starts it)
    let auditing = audit::requested() && rl.is_none();
    let echo_session = log_bus("session");
    if auditing && (log_bus("system") || log_bus("a11y")) {
        crate::warn(
            "FLATNIX_AUDIT: FLATNIX_LOG_DBUS=system/a11y ignored (the proxy writes one log for every bus, \
             and audit mode reads the session bus's)",
        );
    }
    // [+] notifyBlocked (run/notify.rs): the session bus proxy logs into a
    // pipe the launcher reads. The log does not name the bus of a line, so
    // not while FLATNIX_LOG_DBUS sends the log of any bus to stdout, and not
    // while audit mode reads the log.
    let notify_blocked = opts_p.notify_blocked && session_bus && !is_cli;
    if notify_blocked && !log.trim().is_empty() {
        crate::debug("notifyBlocked: off for this launch (FLATNIX_LOG_DBUS is set)");
    } else if notify_blocked && auditing {
        crate::debug("notifyBlocked: off for this launch (FLATNIX_AUDIT is set)");
    }
    let notify_dbus = notify_blocked && log.trim().is_empty() && !auditing;
    let log_bus = |b: &str| if auditing { b == "session" } else { log_bus(b) };
    let mut audit_pending: Option<Box<audit::Pending>> = None;
    let mut px = proxy::ProxyArgs::new(dry, &h.real_rt);
    px.portal_interface_dirs = portal_interface_dirs();
    // [+] the same `options.spawn` the instance record carries
    // (sub::app_record), so the proxy and flatnix-spawn agree
    let portal_access = proxy::PortalAccess::of_profile(&profile);
    // [+] cli mode: no session bus unless granted (C2)
    if session_bus {
        crate::debug(&format!(
            "DynamicLauncher portal: {}",
            if portal_access.dynamic_launcher {
                "allowed"
            } else {
                "not reachable"
            }
        ));
        crate::debug(&format!(
            "Spawn portal: {}",
            if portal_access.spawn {
                "reachable"
            } else {
                "not reachable (spawn = none)"
            }
        ));
        proxy::add_session_dbus_args(
            &mut bw,
            &mut px,
            sockets,
            &ctx,
            &app_id,
            portal_access,
            log_bus("session") || notify_dbus,
        )?;
    }
    // the session bus is the first one added: its `--log` is the only one
    // (no other bus gets --log here, see above, so every line of the log is
    // the session bus's); no --log: the bus is not filtered
    let session_logged = px.args.iter().any(|a| a == "--log");
    if auditing && !session_logged {
        crate::warn(
            "FLATNIX_AUDIT: the app has no filtered session bus (none, or the whole bus is granted). \
             Nothing to audit",
        );
    }
    let notify_dbus = notify_dbus && session_logged;
    proxy::add_system_dbus_args(&mut bw, &mut px, sockets, &ctx, log_bus("system"))?;
    if opts_p.a11y_bus && !is_cli {
        let addr = portal::a11y_address(&mut session, &[&h.runtime_dir, &h.real_rt]);
        proxy::add_a11y_dbus_args(&mut bw, &mut px, &ctx, &app_id, addr, log_bus("a11y"))?;
    }

    // systemd scope (before the proxy so it lands in the same cgroup)
    if !dry && opts_p.systemd_scope {
        // [+] a relaunch always gets its own scope (docs/spawn.md 5.8): it
        // would otherwise run in the portal service's cgroup; so does an
        // app with limits, which need the scope (portal::enter_scope)
        portal::enter_scope(h.uid, &app_id, &instance_id, opts_p.limits.as_ref(), !relaunching)?;
    } else if !dry && opts_p.limits.is_some() {
        return Err(Error::usage(
            "options.limits needs options.systemdScope (security.flatnix.systemdScope = true)",
        ));
    }

    // proxy
    let mut proxy_dry: Option<Vec<String>> = None;
    let mut bus_proxy: Option<Box<proxy::Watch>> = None;
    if !px.is_empty() {
        let mut pw = Bwrap::new(dry);
        proxy::wrapper_args(&mut pw, &h.real_rt, info_fd3)?;
        let sync = bw.add_sync_fd()?;
        if dry {
            proxy_dry = Some(proxy::render_dry(&pw, &bwrap_path, &profile.tools.xdg_dbus_proxy, &px));
        } else {
            let write = bw.take_sync_write().ok_or_else(|| Error::setup("no sync pipe"))?;
            let _ = sync;
            let read = bw.fd_of("sync").ok_or_else(|| Error::setup("no sync pipe"))?;
            let (log_read, log_write) = if notify_dbus {
                let (r, w) = notify::log_pipe()?;
                (Some(r), Some(w))
            } else {
                (None, None)
            };
            // audit mode: a blocking pipe, read by a thread from the start
            // of the sandbox on (audit.rs); the proxy holds the only write
            // end, so the log ends when it exits
            let log_write = match log_write {
                Some(w) => Some(w),
                None if auditing && session_logged => {
                    let (r, w) = proxy::cloexec_pipe()?;
                    audit_pending = Some(Box::new(audit::Pending {
                        app_id: app_id.clone(),
                        log: r,
                        echo: echo_session,
                    }));
                    Some(w)
                }
                None => None,
            };
            match proxy::start(
                pw,
                &bwrap_path,
                &profile.tools.xdg_dbus_proxy,
                &px,
                write,
                read.as_raw_fd(),
                log_write,
            ) {
                Ok(pidfd) => {
                    bus_proxy = pidfd.map(|pidfd| {
                        Box::new(proxy::Watch {
                            pidfd,
                            sockets: px.created.clone(),
                            // without a watch the read end closes here: the
                            // proxy's log writes then fail, and nothing waits
                            log: log_read.map(|r| {
                                crate::debug("notifyBlocked: reading the session bus proxy's log");
                                notify::LogWatch::new(r, &app_id, portal_access, notify::Desktop::default())
                            }),
                        })
                    })
                }
                Err(e) => {
                    for s in &px.created {
                        let _ = std::fs::remove_file(s);
                    }
                    return Err(e);
                }
            }
        }
    }

    // ---- I: per-app-dirs-ref ----
    let per_app_lock_path = match &per_app {
        Some(pa) => pa.lock_path.clone(),
        None => format!("{}/{}/.ref", base, app_id),
    };
    bw.add(&[
        "--ro-bind",
        &per_app_lock_path,
        "/run/flatpak/per-app-dirs-ref",
        "--lock-file",
        "/run/flatpak/per-app-dirs-ref",
    ]);

    // [+] relaunch: pid namespace of / below the caller (docs/spawn.md 5.8)
    let mut pid1 = None;
    if let Some(r) = &rl {
        pid1 = sub::add_pidns_args(&mut bw, pid_mode, r.caller_proc_root, r.caller_pid)?;
        // the namespace fds were opened by pid: the caller must still be the
        // process its pidfd refers to
        if !dry && !crate::spawn::sys::pidfd_alive(r.caller_pidfd) {
            return Err(Error::usage("the caller sandbox exited"));
        }
    }

    // ---- J: late sockets ----
    sockets::add_socket_args_late(&mut bw, shares, &h.real_rt);

    // ---- K: fonts, icons, GPU ----
    if gui {
        add_font_args(&mut bw, &h, &host_fonts);
    }
    if let Some(r) = &sys_icons_real {
        bw.add(&["--ro-bind", r, "/run/host/share/icons"]);
    }
    if gui && util::exists(&user_icons) {
        bind_user_dir(&mut bw, &mut theme_binds, &user_icons, "/run/host/user-share/icons");
    }
    for (i, d) in user_profiles.iter().enumerate().filter(|_| gui) {
        for (name, real) in profile_icon_themes(d) {
            bw.add(&[
                "--ro-bind",
                &real,
                &format!("/run/host/profile-share/{}/icons/{}", i, name),
            ]);
        }
    }
    for (real, dest) in &themes.binds {
        theme_binds.bind(&mut bw, real, dest);
    }
    add_host_qt_args(&mut bw, &theming_plan.qt.plugins);
    for (host_path, real) in &gpu {
        bw.add(&["--symlink", real, host_path]);
    }

    // ---- L ----
    bw.add(&[
        "--symlink",
        "/app/lib/debug/source",
        "/run/build",
        "--symlink",
        "/usr/lib/debug/source",
        "/run/build-runtime",
    ]);

    // ---- M: extraBinds (+ probe) ----
    let own_binds = bw.len();
    // [+] Read-only binds whose links lead into the store (storelinks.rs);
    // the deny list is read once, and only when a bind needs it. A store
    // root is refused when its closure holds a denied path, not only when
    // it is one (an /etc entry can name the system's package set).
    let closure_of = |root: &str| hc.closure_of(root);
    let store = storelinks::Store {
        closure: &closure_of,
        deny: &deny,
    };
    let mut add_paths = |bw: &mut Bwrap, paths: BTreeSet<String>| {
        let new: Vec<String> = paths
            .into_iter()
            .filter(|p| !whole_store && !all_store.contains(p))
            .collect();
        all_store.extend(new.iter().cloned());
        for p in &new {
            add_store_bind(bw, p, &all_store);
        }
    };
    let ro_bind = |bw: &mut Bwrap, opt: &str, src: &str, source: Source, dest: &str| -> BTreeSet<String> {
        let plan = storelinks::plan(src, dest, &storelinks::Trust::system(), &store);
        match plan.ops {
            Some(ops) => {
                crate::debug(&format!("bind {}: re-created with its links into the store", src));
                for op in &ops {
                    bw.add(&op.args());
                }
            }
            None => source.bind(bw, opt, dest),
        }
        plan.store_paths
    };
    for b in &profile.permissions.extra_binds {
        let src = expand_bind_path(&b.src, &h, false);
        let dest = expand_bind_path(b.dest.as_deref().unwrap_or(&b.src), &h, true);
        check_extra_bind(&src, &dest, &b.mode, &h, &closure)?;
        if b.create && !dry {
            if let Err(e) = ex.create_dir(&src, 0o755) {
                crate::debug(&format!("Unable to create directory {}: {}", src, e));
            }
        }
        let opt = match (b.mode.as_str(), b.optional) {
            ("ro", false) => "--ro-bind",
            ("ro", true) => "--ro-bind-try",
            ("rw", false) => "--bind",
            ("rw", true) => "--bind-try",
            ("dev", false) => "--dev-bind",
            _ => "--dev-bind-try",
        };
        let mode = if b.mode == "ro" {
            FsMode::ReadOnly
        } else {
            FsMode::ReadWrite
        };
        // opened where the checks found it to lead (bwrap would resolve
        // the path again)
        let check = |r: &str, app_made: bool| {
            check_bind_source(&src, r, &h)?;
            if app_made {
                store_ok(r)
            } else {
                Ok(())
            }
        };
        let source = match bind_source(&ex, &src, mode, dry, &check) {
            Ok(s) => s,
            Err(ExportError::NotFound(_)) if b.optional => continue,
            Err(e) => {
                return Err(Error::usage(format!(
                    "extraBinds: source {}: {}",
                    src,
                    bind_refusal(&e, &h)
                )))
            }
        };
        let real = source.path.clone();
        if b.mode == "ro" {
            let paths = ro_bind(&mut bw, opt, &src, source, &dest);
            add_paths(&mut bw, paths);
        } else {
            source.bind(&mut bw, opt, &dest);
        }
        mask_hidden_below(&mut bw, &h, &real, &dest, b.mode != "ro", &kept)
            .map_err(|e| Error::usage(format!("extraBinds: source {}: {}", src, e)))?;
    }
    if let Some(pd) = &probe {
        bw.add(&["--ro-bind", pd, pd]);
    }
    // [+] relaunch: /app and the verified exposes (docs/spawn.md 5.3, 5.7)
    let mut expose_entries: Vec<(String, i32)> = Vec::new();
    if let Some(r) = rl.as_mut() {
        let app = std::mem::replace(&mut r.app, relaunch::App::None);
        relaunch::add_app_args(&mut bw, app, r.cwd.as_deref());
        for (i, e) in std::mem::take(&mut r.exposes).into_iter().enumerate() {
            let opt = if e.writable { "--bind-fd" } else { "--ro-bind-fd" };
            expose_entries.push((
                e.dest.clone(),
                if e.writable {
                    FsMode::ReadWrite as i32
                } else {
                    FsMode::ReadOnly as i32
                },
            ));
            let src = if dry { FdSource::Dry } else { FdSource::Owned(e.fd) };
            bw.add_fd_arg(opt, &format!("expose:{}", i), src, Some(&e.dest));
        }
    }
    // [+] cli mode: read-only project paths, the user's binds, the Nix
    // daemon, the terminal database, and the working directory
    // (docs/cli-sandbox.md 5.3-5.9).
    // the untrusted Nix daemon proxy (allowNixDaemon), killed with the launch
    let mut nix_proxy: Option<Box<nixdaemon::Proxy>> = None;
    if let (Some(c), Some(cfg)) = (&cli_st, &cli_cfg) {
        // Bind sources are fds opened below the project root without
        // following a link, so a link swapped in after the check cannot
        // redirect a bind.
        let root_fd = if dry { None } else { Some(&c.root_fd) };
        for (i, m) in c.mounts.iter().enumerate() {
            match m {
                cli::Mount::At { rel, path, ro } => {
                    let fd = match &root_fd {
                        Some(r) => FdSource::Owned(open_beneath(r.as_raw_fd(), rel, !ro).map_err(|e| {
                            Error::usage(format!("read-only project path {}: {}. Refusing to start", path, e))
                        })?),
                        None => FdSource::Dry,
                    };
                    let opt = if *ro { "--ro-bind-fd" } else { "--bind-fd" };
                    bw.add_fd_arg(opt, &format!("project-ro-{}", i), fd, Some(path));
                }
                cli::Mount::EmptyRo { path } => bw.add(&["--tmpfs", path, "--remount-ro", path]),
            }
        }
        // and where a read-write grant shows the project a second time
        for (i, (real, dest, masked)) in mirrors.iter().enumerate() {
            let mounts = cli::bind_mounts(vec![], &c.mounts, &c.project.root, &[], real, dest);
            if mounts.is_empty() {
                continue;
            }
            let dir = if dry {
                None
            } else {
                Some(cli::open_bind_source(real).map_err(Error::usage)?)
            };
            let fds = open_mounts(dir.as_ref(), &mounts, "filesystem grant")?;
            add_mounts(&mut bw, &format!("mirror-{}", i), &mounts, fds);
            // the directories above the project show them again
            mask_dirs(&mut bw, masked, dest);
        }
        let mut resolved = Vec::new();
        let homes = homes_real(&h);
        for b in &cfg.binds {
            // before `create` makes a directory through a link
            let src = expand_bind_path(&b.src, &h, false);
            let mode = if b.mode == "rw" {
                FsMode::ReadWrite
            } else {
                FsMode::ReadOnly
            };
            let check = |r: &str, app_made: bool| {
                if let Some(why) = cli::refused_bind_source(r, &homes, &h.real_rt) {
                    return Err(format!("it is {}", why));
                }
                if app_made {
                    store_ok(r)
                } else {
                    Ok(())
                }
            };
            let follow = || match ex.source(&src, mode, true, &check) {
                Ok(s) => Ok(Some(s.path)),
                Err(ExportError::NotFound(_)) => Ok(None),
                Err(e) => Err(Error::usage(format!(
                    "binds: source {}: {}",
                    b.src,
                    bind_refusal(&e, &h)
                ))),
            };
            let create = |s: &str| {
                if let Err(e) = ex.create_dir(s, 0o700) {
                    crate::debug(&format!("Unable to create directory {}: {}", s, e));
                }
            };
            match cli::user_bind(b, &h.home, &homes, &c.home, &h.real_rt, &create).map_err(Error::usage)? {
                // bound where the checked links lead
                Some((opt, _, dest)) => match follow()? {
                    Some(path) => resolved.push((b, (opt, path, dest))),
                    None if b.optional => {}
                    None => return Err(Error::usage(format!("binds: source {} does not exist", b.src))),
                },
                None => crate::debug(&format!("optional bind {} does not exist", b.src)),
            }
        }
        // Every host directory the sandbox can write, other than through a
        // bind itself: readOnly is refused below one (5.5).
        let real = |p: &str| util::realpath(p).unwrap_or_else(|| p.to_string());
        let mut writable: Vec<(String, String)> = Vec::new();
        for (p, m) in ex.entries() {
            if m >= FsMode::ReadWrite as i32 {
                let what = if p == c.project.root {
                    "the project root"
                } else {
                    "a read-write filesystem grant"
                };
                writable.push((real(&p), what.into()));
            }
        }
        for (p, m) in &expose_entries {
            if *m >= FsMode::ReadWrite as i32 {
                writable.push((real(p), "a read-write expose".into()));
            }
        }
        for b in profile.permissions.extra_binds.iter().filter(|b| b.mode != "ro") {
            writable.push((
                real(&expand_bind_path(&b.src, &h, false)),
                "a read-write extra bind".into(),
            ));
        }
        for (i, (b, (opt, src, dest))) in resolved.iter().enumerate() {
            let ro = opt.starts_with("--ro-bind");
            check_extra_bind(src, dest, if ro { "ro" } else { "rw" }, &h, &closure)?;
            // what the launcher hides in it, its readOnly paths and the
            // project's protected paths where it shows them again
            let hidden = hidden_below(&h, src, !ro, dry, &kept)
                .map_err(|e| Error::usage(format!("binds: source {}: {}", b.src, e)))?;
            let mut mounts = cli::bind_read_only(b, src, dest).map_err(Error::usage)?;
            if !ro {
                mounts = cli::bind_mounts(mounts, &c.mounts, &c.project.root, &hidden, src, dest);
            }
            if mounts.is_empty() {
                // a read-only bind's links into the store are re-created
                // (storelinks.rs); readOnly needs mode "rw", so a bind with
                // readOnly paths is never one
                // `src` is a real path by now: opened there, or refused
                // when a link has replaced it
                let mode = if ro { FsMode::ReadOnly } else { FsMode::ReadWrite };
                let source = bind_source(&ex, src, mode, dry, &|r, _| {
                    if r == src {
                        Ok(())
                    } else {
                        Err(format!(
                            "it was replaced while flatnix-run was starting (it now leads to {})",
                            r
                        ))
                    }
                });
                let source = match source {
                    Ok(s) => s,
                    Err(ExportError::NotFound(_)) if b.optional => continue,
                    Err(e) => {
                        return Err(Error::usage(format!(
                            "binds: source {}: {}",
                            b.src,
                            bind_refusal(&e, &h)
                        )))
                    }
                };
                if etcfiles::is_below(dest) {
                    // file by file from where the links lead, as the Nix
                    // configuration below (etcfiles.rs)
                    let src = expand_bind_path(&b.src, &h, false);
                    let paths = add_etc_bind(&mut bw, &b.src, &src, dest, &storelinks::Trust::system(), &store)?;
                    add_paths(&mut bw, paths);
                    continue;
                }
                if ro {
                    let paths = ro_bind(&mut bw, opt, src, source, dest);
                    add_paths(&mut bw, paths);
                } else {
                    source.bind(&mut bw, opt, dest);
                }
                mask_bind(&mut bw, src, dest, &hidden)
                    .map_err(|e| Error::usage(format!("binds: source {}: {}", b.src, e)))?;
                continue;
            }
            // readOnly (docs/cli-sandbox.md 5.5): the walk of
            // projectReadOnly below the bind's source. The source is opened
            // once and bound by fd, and the read-only paths are opened
            // below that fd without following a link, so the bind and its
            // protection are the same directory.
            // ... and below this destination only: refused when the same
            // host directory is writable through another mount
            let others: Vec<(String, String)> = resolved
                .iter()
                .enumerate()
                .filter(|(j, (o, _))| *j != i && o.mode == "rw")
                .map(|(_, (o, (_, s, _)))| (s.clone(), format!("the read-write bind {}", o.src)))
                .chain(writable.iter().cloned())
                .collect();
            let protected: Vec<String> = b.read_only.iter().map(|r| util::build_filename(src, r)).collect();
            cli::bind_read_only_overlap(&b.src, &protected, &others).map_err(Error::usage)?;
            let src_fd = if dry {
                None
            } else {
                Some(cli::open_bind_source(src).map_err(Error::usage)?)
            };
            // opened before the source fd moves into the argv
            let fds = open_mounts(src_fd.as_ref(), &mounts, &format!("binds {}", b.src))?;
            let fd = src_fd.map(FdSource::Owned).unwrap_or(FdSource::Dry);
            bw.add_host_fd("--bind-fd", &format!("bind-{}", i), fd, src, dest);
            add_mounts(&mut bw, &format!("bind-{}-ro", i), &mounts, fds);
            // last: a mount above a hidden directory would show it again
            mask_dirs(&mut bw, &hidden, dest);
        }
        if cfg.nix_daemon {
            let sock_dir = nixdaemon::HOST_SOCKET_DIR;
            if !util::is_dir(sock_dir) {
                crate::warn("allowNixDaemon: /nix/var/nix/daemon-socket does not exist");
            } else {
                // With a proxy the tool reaches the daemon as an untrusted
                // client, through a per-instance `nix daemon
                // --force-untrusted` (docs/cli-sandbox.md 5.9). A proxy
                // that does not start or does not answer "untrusted"
                // refuses the launch: it never falls back to the socket
                // with the user's trust.
                let socket = nixdaemon::choose(
                    cfg.nix_daemon_proxy.as_deref(),
                    cfg.nix_daemon_trust.as_deref(),
                    &format!("{}-private/nix-daemon", instance_dir),
                    |nix, dir| {
                        if dry {
                            return Ok(None);
                        }
                        util::mkdir_p(dir, 0o700).map_err(|e| format!("{}: {}", dir, e))?;
                        let conf = etcfiles::nix_config("/etc/nix", "/").files();
                        let argv = nixdaemon::proxy_argv(&bwrap_path, nix, dir, &conf);
                        crate::debug(&format!(
                            "allowNixDaemon: starting the untrusted daemon proxy: {}",
                            argv.join(" ")
                        ));
                        let sock = format!("{}/socket", dir);
                        nixdaemon::Proxy::start(&argv, &sock, nixdaemon::START_TIMEOUT).map(Some)
                    },
                )
                .map_err(|e| Error::setup(nixdaemon::refusal(&cfg.name, &e)))?;
                bw.add(&["--ro-bind", socket.source(), sock_dir]);
                bw.set_env("NIX_REMOTE", "daemon");
                match socket {
                    nixdaemon::Socket::Proxy { proxy, .. } => nix_proxy = proxy.map(Box::new),
                    nixdaemon::Socket::Direct { why } => {
                        if !dry {
                            nixdaemon::warn_if_trusted(&format!("{}/socket", sock_dir), why);
                        }
                    }
                }
            }
            // the host's Nix configuration, file by file at its resolved
            // target: on NixOS /etc/nix/* are links into /etc/static, which
            // the sandbox does not have (docs/cli-sandbox.md 5.9)
            let conf = etcfiles::nix_config("/etc/nix", "/");
            let files = conf.files();
            for (real, dest) in &files {
                bw.add(&["--ro-bind", real, dest]);
            }
            for w in etcfiles::nix_config_warnings(&conf, "/", &util::may_read) {
                crate::warn(&format!("allowNixDaemon: {}", w));
            }
            if !conf.left.is_empty() {
                let left: Vec<&str> = conf.left.iter().map(|(p, _)| p.as_str()).collect();
                crate::debug(&format!(
                    "allowNixDaemon: not bound (not a file every user can read): {}",
                    left.join(" ")
                ));
            }
            // the search path of nix-shell and <nixpkgs>, unless the user
            // set or unset it (env, envPassthrough)
            if !bw.env.contains_key("NIX_PATH") && !ctx.env.contains_key("NIX_PATH") {
                let host = match std::env::var("NIX_PATH") {
                    Ok(v) => Some(v),
                    Err(std::env::VarError::NotPresent) => None,
                    // nothing of it is kept
                    Err(std::env::VarError::NotUnicode(_)) => Some(":".into()),
                };
                let (value, dropped) = cli::nix_path(host.as_deref(), cli::nix_conf_sets_path(&files), &util::realpath);
                if let Some(v) = value {
                    bw.set_env("NIX_PATH", &v);
                }
                if !dropped.is_empty() {
                    crate::debug(&format!(
                        "allowNixDaemon: left out of NIX_PATH (not in the store or the flake registry): {}",
                        cli::nix_path_names(&dropped)
                    ));
                }
            }
        }
        if !whole_store {
            for d in &c.terminfo {
                bw.add(&["--ro-bind", d, d]);
            }
        }
        if let Some(t) = &c.terminfo_dir {
            bw.add(&["--ro-bind", t, t]);
        }
        bw.add(&["--chdir", &c.project.chdir]);
    }

    hide.look(&h, dry);
    hide_in_mounts(&mut bw, &hide, own_binds)?;

    // ---- N: runtime dir members (on the host, in the shared xdg-run) ----
    if !dry {
        instance::expect_symlink(&format!("{}/flatpak-info", xdg_run), "../../../.flatpak-info");
        for m in &bw.runtime_dir_members.clone() {
            instance::expect_symlink(&format!("{}/{}", xdg_run, m), &format!("../../flatpak/{}", m));
        }
    }

    // [+] what bwrap mounts is complete: it waits here if the launcher has to
    // look at some of it, or to connect the network
    let places = places::settle(&mut bw);
    let pending = if bwrap_unprivileged {
        gate::Pending::new(&mut bw, places, net)?
    } else {
        // of a setuid bwrap the launcher sees nothing in /proc
        None
    };

    // ---- O ----
    if opts_p.read_only_root {
        bw.add(&["--remount-ro", "/"]);
    }
    if let Some(cwd) = rl.as_ref().and_then(|r| r.cwd.clone()) {
        bw.add(&["--chdir", &cwd]);
    }

    // ---- P ----
    let env_snapshot = bw.env.clone();
    // for advice.rs. envp_to_args empties bw.env.
    let (wayland, x11) = env::displays(&bw.env, wayland_socket);
    bw.envp_to_args();

    // [+] A host file named on the command line that the sandbox will not
    // see (a terminal launch: the bin wrappers pass no --file-forwarding):
    // say so and how to grant it. Never blocks the launch; not for cli
    // profiles (the project directory decides) or relaunches.
    if rl.is_none() && !opts.file_forwarding && !is_cli {
        let cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "/".into());
        let hidden = info::file_argument_hints(
            opts.command.get(1..).unwrap_or_default(),
            &cwd,
            &h.home,
            &|p| info::exposed_mode(&ex, &profile, &h, p),
            &|p| ex.path_is_reserved(p) || util::store_root(p).is_some(),
        );
        for x in &hidden {
            crate::error(&info::file_argument_hint_text(x));
        }
    }

    // command + file forwarding (add_rest_args). Arguments are kept as raw
    // bytes: filenames from `@@ %F @@` need not be UTF-8.
    let mut rest: Vec<Vec<u8>> = Vec::new();
    if let Some(r) = &rl {
        // never file forwarding for sub-instances (CVE-2021-21381 class)
        rest = r.args.clone();
    } else {
        let mut forwarding = false;
        let mut forwarding_uri = false;
        let can_forward = opts.file_forwarding && doc_portal_available;
        if opts.file_forwarding && !doc_portal_available {
            crate::warn("Can't get document portal mount path");
        }
        for a in &command_args {
            let ab = a.as_bytes();
            if opts.file_forwarding && (ab == b"@@" || ab == b"@@u") {
                forwarding_uri = ab == b"@@u";
                forwarding = !forwarding;
                continue;
            }
            let mut file: Option<Vec<u8>> = None;
            if can_forward && forwarding {
                if forwarding_uri {
                    if let Some(p) = ab.strip_prefix(b"file:") {
                        file =
                            Some(file_uri_to_path(p).ok_or_else(|| {
                                Error::usage(format!("Invalid path ‘{}’", String::from_utf8_lossy(ab)))
                            })?);
                    } else if ab.starts_with(b"/") {
                        file = Some(ab.to_vec());
                    }
                } else {
                    let p = if ab.starts_with(b"/") {
                        ab.to_vec()
                    } else {
                        let mut cwd = std::env::current_dir()
                            .map(|p| p.into_os_string().into_vec())
                            .unwrap_or_else(|_| b"/".to_vec());
                        cwd.push(b'/');
                        cwd.extend_from_slice(ab);
                        cwd
                    };
                    file = Some(canonicalize_bytes(&p));
                }
            }
            // Visibility is decided on the lossy form: a wrong answer either
            // forwards a visible file (harmless) or passes an invisible
            // path unchanged (the app cannot open it).
            match file {
                Some(f) if !ex.path_is_visible(&String::from_utf8_lossy(&f)) => {
                    let doc_id = if dry {
                        "{doc-id}".to_string()
                    } else {
                        portal::forward_file(&mut session, &app_id, std::path::Path::new(OsStr::from_bytes(&f)))
                            .map_err(Error::setup)?
                    };
                    let mut doc_path = format!("/run/flatpak/doc/{}/", doc_id).into_bytes();
                    doc_path.extend_from_slice(basename_bytes(&f));
                    rest.push(if forwarding_uri {
                        path_to_file_uri(&doc_path).into_bytes()
                    } else {
                        doc_path
                    });
                }
                _ => rest.push(ab.to_vec()),
            }
        }
    }

    if dry {
        let mut v = vec![bwrap_path.clone()];
        v.extend(bw.render_dry());
        v.push("--".into());
        v.push(command0.clone());
        v.extend(rest.iter().map(|r| String::from_utf8_lossy(r).into_owned()));
        return Ok((
            Outcome::Printed(DryRun {
                bwrap: v,
                proxy: proxy_dry,
                env: env_snapshot,
                landlock: landlock_plan,
                network: net_dry,
            }),
            None,
        ));
    }

    // The ruleset is created here; the child restricts itself with it
    // right before it execs bwrap (supervise.rs).
    let landlock = match &landlock_plan {
        Some(p) => Some(landlock::Ruleset {
            fd: landlock::create_ruleset(p.scoped)
                .map_err(|e| Error::setup(format!("Landlock ruleset: {}", std::io::Error::from_raw_os_error(e))))?,
            flags: p.flags,
        }),
        None => None,
    };
    let locks: Vec<OwnedFd> = owned_inst_lock.into_iter().chain(per_app.map(|pa| pa.lock)).collect();
    // [+] for the advice after a failed start (advice.rs)
    let advice_facts = advice::Facts {
        app_id: app_id.clone(),
        real_rt: h.real_rt.clone(),
        cli: is_cli,
        chosen_command,
        fhs: fhs_mode,
        multiarch: features & FEATURE_MULTIARCH != 0,
        x11,
        wayland,
        x11_policy: profile.options.x11.clone(),
        fallback_x11: ctx.sockets.allows_unconditionally("fallback-x11"),
        own_fallback_x11: profile.permissions.context.sockets.iter().any(|s| s == "fallback-x11")
            && !profile.match_.layers.iter().any(|l| l.starts_with("policy:x11=")),
        host_display: ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"]
            .iter()
            .any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty())),
        command: command0.clone(),
        first_start,
        wayland_context_failure,
    };
    // [+] the mount points on the host, once this instance is visible to
    // the app's other launches (mountpoints.rs)
    let state = state_home(&h);
    let others_run = || {
        instance::running_app_instances(&base, &app_id)
            .iter()
            .any(|(id, _)| *id != instance_id)
    };
    let own = mountpoints::Own {
        dir: &app_id_dir,
        state_home: &state,
        app_id: &app_id,
        others_run: &others_run,
    };
    mountpoints::prepare(&bw.mount_args(), (!ephemeral).then_some(&own), &h.real_rt);
    let info = bw.info()?;
    let fin = bw.finish(&bwrap_path, files)?;
    let mut argv: Vec<Vec<u8>> = fin.argv.into_iter().map(String::into_bytes).collect();
    argv.push(b"--".to_vec());
    match &rl {
        Some(r) => argv.push(r.command.clone()),
        None => argv.push(command0.into_bytes()),
    }
    argv.extend(rest);
    check_arg_count(fin.n_args, &argv, (!whole_store).then_some(closure.len()), is_cli)?;
    if let Some(fd) = app_dir_fd {
        drop(fd);
    }
    // [+] The instance record (docs/spawn.md 3.2), read by flatnix-spawn.
    // A launch does not fail without it; Spawn then refuses the instance.
    let profile_path = util::realpath(&opts.profile).unwrap_or_else(|| opts.profile.clone());
    let mut entries = ex.entries();
    entries.extend(expose_entries);
    // [+] options.network: Spawn sub-sandboxes would get the host's
    // network namespace; the record withholds the network from them
    // (sub.rs refuses it as well)
    let rec_shares = if private_net { shares & !SHARED_NETWORK } else { shares };
    let mut rec = sub::app_record(
        &instance_id,
        &app_id,
        &profile_path,
        &profile,
        (rec_shares, sockets, devices, features),
        &entries,
        &h.home,
    );
    if let Some(mut r) = rl {
        rec.kind = crate::spawn::record::Kind::Relaunch;
        rec.parent = Some(r.caller_id.to_string());
        rec.root = r.caller_root_id.to_string();
        crate::debug(&messages::exec_line(&argv));
        eph_guard.disarm();
        return Ok((
            Outcome::Exec(Box::new(Launch {
                argv,
                inherit: fin.inherit,
                noinherit: fin.noinherit,
                info,
                pid1,
                locks,
                monitor: resolv_monitor,
                pid_file: Some(format!("{}/pid", instance_dir)),
                notify: r.notify_fd.take().map(|fd| (fd, instance_id.clone())),
                cleanup: eph_dir.iter().map(|e| e.backing.clone()).collect(),
                spare_outer: true,
                stop_leftovers: profile.cli.is_some(),
                // flatnix-spawn runs outside the caller's Landlock domain:
                // the relaunch gets the profile's own decision, as a normal
                // launch of it would (sub.rs does the same)
                landlock,
                pending,
                nix_proxy,
                bus_proxy,
                audit: None,
                // a relaunched cli profile is checked at exit as well
                watch: cli_st.as_mut().and_then(|c| c.watch.take()),
                advice: None,
            })),
            Some(rec),
        ));
    }
    eph_guard.disarm();
    let mut cleanup: Vec<String> = eph_dir.iter().map(|e| e.backing.clone()).collect();
    match crate::spawn::record::write(&h.real_rt, &rec) {
        Ok(p) => cleanup.push(p),
        Err(e) => crate::warn(&format!(
            "instance record not written (Spawn will refuse this instance): {}",
            e
        )),
    }
    crate::debug(&messages::exec_line(&argv));
    if !lost.is_empty() {
        notice::lost_files(&h.real_rt, &app_id, &lost);
    }
    Ok((
        Outcome::Exec(Box::new(Launch {
            argv,
            inherit: fin.inherit,
            noinherit: fin.noinherit,
            info,
            pid1: None,
            locks,
            monitor: resolv_monitor,
            pid_file: Some(format!("{}/pid", instance_dir)),
            notify: None,
            cleanup,
            spare_outer: false,
            stop_leftovers: profile.cli.is_some(),
            landlock,
            pending,
            nix_proxy,
            bus_proxy,
            audit: audit_pending,
            watch: cli_st.as_mut().and_then(|c| c.watch.take()),
            advice: Some(Box::new(advice_facts)),
        })),
        None,
    ))
}

/// `g_canonicalize_filename` on raw bytes (absolute input).
fn canonicalize_bytes(path: &[u8]) -> Vec<u8> {
    let mut out: Vec<&[u8]> = Vec::new();
    for comp in path.split(|b| *b == b'/') {
        match comp {
            b"" | b"." => {}
            b".." => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    if out.is_empty() {
        return b"/".to_vec();
    }
    let mut v = Vec::new();
    for c in out {
        v.push(b'/');
        v.extend_from_slice(c);
    }
    v
}

fn basename_bytes(path: &[u8]) -> &[u8] {
    let mut end = path.len();
    while end > 1 && path[end - 1] == b'/' {
        end -= 1;
    }
    let t = &path[..end];
    match t.iter().rposition(|b| *b == b'/') {
        Some(i) if t.len() > 1 => &t[i + 1..],
        _ => t,
    }
}

/// `flatpak_bwrap_add_bind_arg`: resolve the destination's parent on the
/// host. Returns whether the bind was added.
/// [+] `add_bind_arg` for a destination that may lie in the app's data
/// directory, which an ephemeral run does not have on the host
/// (ephemeral::Dir::map).
fn add_app_bind_arg(bw: &mut Bwrap, opt: &str, src: Source, dest: &str, eph: Option<&ephemeral::Dir>) -> bool {
    match eph.and_then(|e| e.map(dest)) {
        None => add_bind_arg(bw, opt, src, dest),
        Some(Some(d)) => {
            src.bind(bw, opt, &d);
            true
        }
        Some(None) if bw.dry => {
            src.bind(bw, opt, dest);
            true
        }
        Some(None) => {
            crate::warn(&format!(
                "Unable to resolve bind mount destination parent directory {}, skipping mount",
                util::dirname(dest)
            ));
            false
        }
    }
}

fn add_bind_arg(bw: &mut Bwrap, opt: &str, src: Source, dest: &str) -> bool {
    let parent = util::dirname(dest);
    match util::realpath(&parent) {
        Some(r) => {
            let d = util::build_filename(&r, &util::basename(dest));
            // the app can write here: bwrap refuses a link in the place
            // of the mount, and prints the path as it is
            let is_link = util::lstat(&d).is_some_and(|s| util::is_type(&s, libc::S_IFLNK));
            if is_link || d.chars().any(util::hides_text) {
                crate::warn(&format!(
                    "Not mounting {}: a symbolic link or an unusual name is in the way",
                    d
                ));
                return false;
            }
            src.bind(bw, opt, &d);
            true
        }
        None if bw.dry => {
            src.bind(bw, opt, dest);
            true
        }
        None => {
            crate::warn(&format!(
                "Unable to resolve bind mount destination parent directory {}, skipping mount",
                parent
            ));
            false
        }
    }
}

/// [+] Why the Flatpak-compatible mirror of an `xdg-data/<sub>` (config,
/// cache) grant at the app's own XDG directory must not bind `real` (the
/// source's realpath), or None. The source must stay inside its XDG base
/// directory (or lead into the store), must not be in or around the
/// runtime directory, and must not be a path the exports hide or lie
/// inside one (`hidden`, realpaths; a hidden path *below* the source gets a
/// tmpfs at the mirrored destination instead).
fn mirror_refusal(real: &str, base_dir: &str, hidden: &[String], rt_guard: &[String]) -> Option<String> {
    let base = util::realpath(base_dir).unwrap_or_else(|| base_dir.to_string());
    if util::store_root(real).is_none() && !util::has_path_prefix(real, &base) {
        return Some(format!("it leads to {}, outside {}", real, base));
    }
    if theming::guarded(real, rt_guard) {
        return Some(format!("it leads to {}, in or around the runtime directory", real));
    }
    if let Some(hp) = hidden.iter().find(|hp| util::has_path_prefix(real, hp)) {
        return Some(format!("{} is never exported", hp));
    }
    None
}

/// `file:` URI (after the scheme) to raw path bytes. Accepts the forms
/// GLib accepts: `file:///p`, `file://localhost/p` and `file:/p`.
fn file_uri_to_path(rest: &[u8]) -> Option<Vec<u8>> {
    let p: &[u8] = if let Some(r) = rest.strip_prefix(b"//") {
        if r.starts_with(b"/") {
            r
        } else {
            r.strip_prefix(b"localhost")?
        }
    } else if rest.starts_with(b"/") {
        rest
    } else {
        return None;
    };
    if !p.starts_with(b"/") {
        return None;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < p.len() {
        if p[i] == b'%' {
            let h = std::str::from_utf8(p.get(i + 1..i + 3)?).ok()?;
            let v = u8::from_str_radix(h, 16).ok()?;
            if v == 0 || v == b'/' {
                return None;
            }
            out.push(v);
            i += 3;
        } else {
            out.push(p[i]);
            i += 1;
        }
    }
    Some(out)
}

fn path_to_file_uri(p: &[u8]) -> String {
    let mut s = String::from("file://");
    for &b in p {
        if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&b) {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{:02X}", b));
        }
    }
    s
}

/// Other Nix profiles whose `share/icons` (and, with host theming,
/// `share/themes`) are exposed under `/run/host/profile-share/<n>`
/// (architecture.md 6.3 K). Returned as real paths, and only when those are
/// in the store: `~/.nix-profile` is a user-writable link and must not steer
/// a host directory into sandboxes.
fn user_profile_share_dirs(h: &Host, themes: bool, keys: &BTreeSet<String>) -> Vec<String> {
    let mut v = Vec::new();
    for p in [
        format!("/etc/profiles/per-user/{}/share", h.user),
        format!("{}/.nix-profile/share", h.home),
    ] {
        let Some(r) = util::realpath(&p) else { continue };
        if util::store_root(&r).is_none() {
            crate::debug(&format!("{} does not resolve into the store. Ignored", p));
            continue;
        }
        let used = util::is_dir(&format!("{}/icons", r))
            || (themes
                && (theming::THEME_DATA_DIRS
                    .iter()
                    .any(|(sub, _)| util::is_dir(&format!("{}/{}", r, sub)))
                    || !qttheme::key_named_entries(&r, keys).is_empty()));
        if used && !v.contains(&r) {
            v.push(r);
        }
    }
    v
}

/// [+] XDG_DATA_DIRS entry for `~/.themes` and `~/.icons` (host theming).
const USER_HOME_SHARE: &str = "/run/host/user-home-share";
/// [+] XDG_CONFIG_DIRS entry for single host configuration files (host theming).
const USER_CONFIG: &str = "/run/host/user-config";

/// [+] What host theming mounts outside the app's `$XDG_CONFIG_HOME`
/// (architecture.md 6.13).
#[derive(Default)]
struct HostThemes {
    /// `(realpath, sandbox path)`, each `--ro-bind` in step K.
    binds: Vec<(String, String)>,
    /// Something is mounted below `USER_HOME_SHARE`.
    home_share: bool,
    /// Something is mounted below `USER_CONFIG`.
    user_config: bool,
}

/// Real paths of the user's theme directories: symlinks in theme and
/// configuration directories may lead there (or into the store), nowhere
/// else.
fn theme_roots(h: &Host, data_dirs: &[String]) -> Vec<String> {
    theming::THEME_DATA_DIRS
        .iter()
        .map(|(sub, _)| format!("{}/{}", h.data_home, sub))
        .chain(data_dirs.iter().map(|sub| format!("{}/{}", h.data_home, sub)))
        .chain([
            format!("{}/.themes", h.home),
            format!("{}/icons", h.data_home),
            format!("{}/.icons", h.home),
        ])
        .collect::<Vec<_>>()
        .iter()
        .filter_map(|p| util::realpath(p))
        .filter(|r| util::is_dir(r))
        .collect()
}

/// [+] Theme data directories of the selected Qt plugins: subdirectories
/// of the system profile's, the user's profiles' and `$XDG_DATA_HOME`'s
/// share directories named like one of the plugins' keys (a style that
/// searches `$XDG_DATA_DIRS/<key>` for its themes). Names, sorted; none
/// that `theming::THEME_DATA_DIRS` already has.
fn theme_data_dirs(h: &Host, user_profiles: &[String], keys: &BTreeSet<String>) -> Vec<String> {
    let mut v: BTreeSet<String> = BTreeSet::new();
    let shares = util::realpath("/run/current-system/sw/share")
        .into_iter()
        .chain(user_profiles.iter().cloned())
        .chain([h.data_home.clone()]);
    for d in shares {
        v.extend(qttheme::key_named_entries(&d, keys));
    }
    v.retain(|n| n != "icons" && !theming::THEME_DATA_DIRS.iter().any(|(s, _)| s == n));
    v.into_iter().collect()
}

/// [+] Theme data (`theming::THEME_DATA_DIRS`: GTK themes, KDE colour
/// schemes; `data_dirs`: those of the selected Qt plugins) of the system
/// profile and the user's profiles (one package directory or file each,
/// never the profile) and of `$XDG_DATA_HOME`, `~/.themes` and `~/.icons`
/// entry by entry (links resolved and checked), and the
/// single configuration files of `theming::CONFIG_FILES`.
fn host_themes(h: &Host, user_profiles: &[String], data_dirs: &[String]) -> HostThemes {
    use theming::LinkPolicy;
    let mut t = HostThemes::default();
    let store_only = LinkPolicy::new(Vec::new());
    let subs: Vec<(&str, theming::Entry)> = theming::THEME_DATA_DIRS
        .iter()
        .map(|(s, k)| (*s, *k))
        .chain(data_dirs.iter().map(|s| (s.as_str(), theming::Entry::Dir)))
        .collect();
    for (sub, kind) in &subs {
        let want = |name: &str, real: &str| kind.matches(name, real);
        if let Some(share) = util::realpath("/run/current-system/sw/share") {
            for (name, real) in theming::profile_entries(&share, sub, &store_only, want) {
                t.binds.push((real, format!("/run/host/share/{}/{}", sub, name)));
            }
        }
        for (i, d) in user_profiles.iter().enumerate() {
            for (name, real) in theming::profile_entries(d, sub, &store_only, want) {
                t.binds
                    .push((real, format!("/run/host/profile-share/{}/{}/{}", i, sub, name)));
            }
        }
    }
    let home_pol = LinkPolicy::new(theme_roots(h, data_dirs));
    for (sub, kind) in &subs {
        for (name, real) in theming::home_entries(&format!("{}/{}", h.data_home, sub), &home_pol, *kind) {
            t.binds.push((real, format!("/run/host/user-share/{}/{}", sub, name)));
        }
    }
    for (src, sub) in [(".themes", "themes"), (".icons", "icons")] {
        for (name, real) in theming::home_entries(&format!("{}/{}", h.home, src), &home_pol, theming::Entry::Dir) {
            t.binds.push((real, format!("{}/{}/{}", USER_HOME_SHARE, sub, name)));
            t.home_share = true;
        }
    }
    let cfg_pol = LinkPolicy::new(util::realpath(&h.config_home).into_iter().collect());
    for f in theming::CONFIG_FILES {
        if let Some(real) = theming::config_file(&format!("{}/{}", h.config_home, f), &cfg_pol) {
            t.binds.push((real, format!("{}/{}", USER_CONFIG, f)));
            t.user_config = true;
        }
    }
    for (real, dest) in &t.binds {
        crate::debug(&format!("host theming: {} -> {}", real, dest));
    }
    t
}

/// [+] One host configuration directory shown at the app's
/// `$XDG_CONFIG_HOME/<name>` (host theming).
struct ConfigMount {
    name: String,
    /// Sandbox path (the app's real `config/<name>`).
    dest: String,
    ops: Vec<theming::Op>,
    /// Files replaced in the sandbox (`--ro-bind-data` over the bound file):
    /// a plugin's configuration file with its paths rewritten.
    data: Vec<(String, Vec<u8>)>,
}

/// [+] Host theming for Qt: what the host selects and the plugins exposed
/// at `qttheme::QT_PLUGINS` (architecture.md 6.13).
#[derive(Default)]
struct HostQt {
    /// Every key of the chosen plugins (from their metadata in the store):
    /// their configuration and data directories are found by these.
    keys: BTreeSet<String>,
    plugins: Vec<qttheme::Plugin>,
}

/// [+] Everything host theming decides before the mounts: the toolkit
/// configuration directories and the Qt plugins, with the store roots they
/// need (bound with their closures in step A).
#[derive(Default)]
struct HostThemingPlan {
    config: Vec<ConfigMount>,
    qt: HostQt,
    /// Store roots named by the configuration (e.g. a colour scheme in
    /// the store).
    store_roots: BTreeSet<String>,
}

/// `$XDG_STATE_HOME`, or its default.
fn state_home(h: &Host) -> String {
    std::env::var("XDG_STATE_HOME")
        .ok()
        .filter(|s| s.starts_with('/'))
        .unwrap_or_else(|| format!("{}/.local/state", h.home))
}

/// [+] Host fonts beyond the user's font directories (fonts.rs), for a
/// graphical sandbox. The `share/fonts` directories of the packages that
/// the font farms of the user's profiles link to go into `binds` (bound at
/// their store paths); the farms themselves are mounted in step K.
fn host_fonts(h: &Host, hc: &HostClosures, binds: &mut BTreeSet<String>) -> fonts::HostFonts {
    let mut f = fonts::HostFonts::of_host(&h.user, &h.home, &state_home(h));
    let mut links = BTreeSet::new();
    for d in f.farms() {
        let (dirs, l) = hc.font_farm(&d.src);
        binds.extend(dirs);
        links.extend(l);
    }
    f.links = links.into_iter().collect();
    for d in &f.dirs {
        crate::debug(&format!("host fonts: {} -> {} (as {})", d.src, d.dest, d.as_path));
    }
    f
}

/// [+] The links of wrapper packages that font farms lead through
/// (`HostClosures::font_farm`), as `--symlink`, after the store binds: none
/// that a bound store path already holds.
fn add_font_links(bw: &mut Bwrap, links: &[(String, String)], binds: &BTreeSet<String>) {
    let mut done: BTreeSet<&str> = BTreeSet::new();
    for (link, target) in links {
        if binds.iter().any(|b| util::has_path_prefix(link, b)) || !done.insert(link) {
            continue;
        }
        bw.add(&["--symlink", target, link]);
    }
}

/// [+] The host's Nix profiles (real paths in the store): system, per-user,
/// `~/.nix-profile`. Qt plugins are only taken from these (and from store
/// entries of the host's `QT_PLUGIN_PATH`).
fn host_profile_roots(h: &Host) -> Vec<String> {
    let mut v = Vec::new();
    for p in [
        "/run/current-system/sw".to_string(),
        format!("/etc/profiles/per-user/{}", h.user),
        format!("{}/.nix-profile", h.home),
    ] {
        match util::realpath(&p) {
            Some(r) if util::store_root(&r).is_some() => {
                if !v.contains(&r) {
                    v.push(r);
                }
            }
            Some(_) => crate::debug(&format!("{} does not resolve into the store. Ignored", p)),
            None => {}
        }
    }
    v
}

/// [+] Store paths that a toolkit configuration may not bring into a sandbox:
/// those of the host's Nix profiles (every generation link in the profile
/// directories, the system's, the user's), of the running and booted system and
/// of its /etc tree (`/etc/static`), and any store path that is a profile (has
/// a profile manifest). Their closures list the host's packages and
/// configuration.
fn nix_profile_store_roots(h: &Host) -> BTreeSet<String> {
    let state_home = state_home(h);
    let mut links = vec![
        "/run/current-system".to_string(),
        "/run/current-system/sw".to_string(),
        "/run/booted-system".to_string(),
        "/etc/static".to_string(),
        format!("/etc/profiles/per-user/{}", h.user),
        format!("{}/.nix-profile", h.home),
    ];
    for dir in [
        "/nix/var/nix/profiles".to_string(),
        format!("/nix/var/nix/profiles/per-user/{}", h.user),
        format!("{}/nix/profiles", state_home),
    ] {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten().take(4096) {
            if e.file_type().map(|t| t.is_symlink()).unwrap_or(false) {
                links.push(e.path().to_string_lossy().into_owned());
            }
        }
    }
    links
        .iter()
        .filter_map(|l| util::realpath(l))
        .filter_map(|r| util::store_root(&r))
        .collect()
}

/// The store paths of the running and booted system and its /etc tree.
fn system_store_roots() -> BTreeSet<String> {
    [
        "/run/current-system",
        "/run/current-system/sw",
        "/run/booted-system",
        "/run/booted-system/sw",
        "/etc/static",
    ]
    .iter()
    .filter_map(|l| util::realpath(l))
    .filter_map(|r| util::store_root(&r))
    .collect()
}

/// [+] A store path that is a Nix profile: a `buildEnv` with a manifest.
fn is_profile_store_path(root: &str) -> bool {
    ["manifest.json", "manifest.nix"]
        .iter()
        .any(|m| util::lstat(&format!("{}/{}", root, m)).is_some())
}

/// [+] Files of a plugin's configuration read for the style it selects.
const MAX_QT_CONF_FILES: usize = 64;

/// [+] The values of the configuration a platform theme reads: the
/// top-level files of the `$XDG_CONFIG_HOME/<key>` directories of its keys
/// and the toolkit's single configuration files (`theming::CONFIG_FILES`).
fn qt_config_values(h: &Host, keys: &BTreeSet<String>) -> Vec<String> {
    let cfg_pol = theming::LinkPolicy::new(util::realpath(&h.config_home).into_iter().collect());
    let mut files: Vec<String> = theming::CONFIG_FILES
        .iter()
        .map(|f| format!("{}/{}", h.config_home, f))
        .collect();
    for name in qttheme::key_named_entries(&h.config_home, keys) {
        let dir = format!("{}/{}", h.config_home, name);
        let Some(real) = util::realpath(&dir).filter(|r| util::is_dir(r)) else {
            continue;
        };
        if !cfg_pol.allows(&real) {
            continue;
        }
        let mut names: Vec<String> = std::fs::read_dir(&real)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| theming::valid_name(n))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        files.extend(names.into_iter().map(|n| format!("{}/{}", dir, n)));
    }
    let pol = cfg_pol;
    let mut values = Vec::new();
    for f in files.iter().take(MAX_QT_CONF_FILES) {
        let real = util::realpath(f).filter(|r| util::is_regular(r) && pol.allows(r));
        if let Some(text) = real.and_then(|r| qttheme::read_conf(&r)) {
            values.extend(qttheme::ini_values(&text));
        }
    }
    values
}

/// [+] The platform-theme and style plugins the host selects that the
/// host's profiles (and store entries of its `QT_PLUGIN_PATH`) have and
/// that fit the app's Qt (by its store closure). The selection `sel` is the
/// host's `QT_QPA_PLATFORMTHEME` / `QT_STYLE_OVERRIDE`, narrowed by the
/// app's own environment (`qttheme::Selection::from_host`); when a
/// platform theme is used, a value of its
/// configuration that is the key of a style plugin on the host selects that
/// style too (the platform theme applies it).
fn host_qt(h: &Host, mut sel: qttheme::Selection, closure: &BTreeSet<String>) -> HostQt {
    let app = qttheme::app_qtbase(closure);
    if sel.is_empty() || app.is_empty() {
        return HostQt::default();
    }
    let profiles = host_profile_roots(h);
    let farms: Vec<String> = profiles.iter().filter_map(|p| util::store_root(p)).collect();
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(qpp) = std::env::var("QT_PLUGIN_PATH") {
        dirs.extend(qpp.split(':').filter(|d| d.starts_with('/')).map(String::from));
    }
    for p in &profiles {
        dirs.extend(qttheme::profile_plugin_dirs(p));
    }
    let policy = theming::LinkPolicy::new(Vec::new());
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    for d in dirs {
        let Some(r) = util::realpath(&d) else { continue };
        if seen.insert(r.clone()) {
            found.extend(qttheme::scan_plugin_dir(&r, &farms, &policy));
        }
    }
    let mut plugins = qttheme::choose(&found, &sel, &app);
    if plugins.iter().any(|p| p.meta.kind == qttheme::Kind::PlatformTheme) {
        let style_keys: BTreeSet<&String> = found
            .iter()
            .filter(|p| p.meta.kind == qttheme::Kind::Style)
            .flat_map(|p| p.meta.keys.iter())
            .collect();
        let keys = qttheme::plugin_keys(&plugins);
        let before = sel.styles.len();
        for v in qt_config_values(h, &keys) {
            for k in qttheme::keys_of(&v) {
                if style_keys.contains(&k) {
                    sel.add_style(&k);
                }
            }
        }
        if sel.styles.len() != before {
            plugins = qttheme::choose(&found, &sel, &app);
        }
    }
    crate::debug(&format!(
        "host theming: Qt selection {:?}, app Qt {:?}, {} plugin(s) found, {} used",
        sel,
        app.values().flatten().map(|v| util::basename(v)).collect::<Vec<_>>(),
        found.len(),
        plugins.len()
    ));
    HostQt {
        keys: qttheme::plugin_keys(&plugins),
        plugins,
    }
}

/// [+] The sandbox path of the app's `$XDG_CONFIG_HOME`
/// (`~/.var/app/<appId>/config`) that host theming mounts below: its
/// realpath on the host, as Flatpak's binds resolve it. An ephemeral run's
/// data directory is not the host's `~/.var/app/<appId>`, which must not
/// be looked at (it may not exist, or be a link to anywhere): its
/// destination already has the host's links of the parents resolved
/// (`ephemeral::sandbox_dest`), and the fresh backing directory holds no
/// link, so `config` is taken as it is.
fn host_config_base(
    app_id_dir: &str,
    eph: Option<&ephemeral::Dir>,
    realpath: &dyn Fn(&str) -> Option<String>,
) -> String {
    if let Some(e) = eph {
        return format!("{}/config", e.dest);
    }
    let config = format!("{}/config", app_id_dir);
    realpath(&config).unwrap_or(config)
}

/// [+] Host theming: the host's `$XDG_CONFIG_HOME/{gtk-3.0,gtk-4.0}` and
/// the directories `$XDG_CONFIG_HOME/<key>` of the selected Qt plugins'
/// keys (`qttheme::key_named_entries`) shown read-only at the app's
/// `$XDG_CONFIG_HOME/<name>`, hiding the app's own copy for as long as host
/// theming is on. A directory that an `xdg-config/<name>` grant already
/// brings in is left to the grant. Absolute paths in the top-level files of
/// a plugin's directory are rewritten to where the same files are in the
/// sandbox (store targets resolved, nothing else).
fn plan_host_config(
    h: &Host,
    ctx: &Context,
    base: &str,
    keys: &BTreeSet<String>,
    data_dirs: &[String],
) -> (Vec<ConfigMount>, BTreeSet<String>) {
    use theming::LinkPolicy;
    let roots = theme_roots(h, data_dirs);
    let config_real = util::realpath(&h.config_home);
    let dir_policy = LinkPolicy::new(config_real.iter().cloned().chain(roots.clone()).collect());
    let entry_policy = LinkPolicy::new(roots);
    let grants: Vec<(String, bool)> = ctx
        .filesystems
        .iter()
        .map(|(f, m)| (f.clone(), *m != FsMode::None))
        .collect();
    let mut mounts = Vec::new();
    let mut store_roots = BTreeSet::new();
    let store_policy = LinkPolicy::new(Vec::new());
    // read once, and only when a configuration names a store path
    let mut deny: Option<BTreeSet<String>> = None;
    let plugin_dirs: Vec<String> = qttheme::key_named_entries(&h.config_home, keys)
        .into_iter()
        .filter(|n| !theming::GTK_CONFIG_DIRS.contains(&n.as_str()))
        .collect();
    let names = theming::GTK_CONFIG_DIRS.iter().map(|n| (n.to_string(), false));
    for (name, rewrite) in names.chain(plugin_dirs.into_iter().map(|n| (n, true))) {
        let name = name.as_str();
        if theming::granted_config_dir(&grants, name) {
            crate::debug(&format!("host theming: config/{} comes from a filesystem grant", name));
            continue;
        }
        let dest = format!("{}/{}", base, name);
        let host_dir = format!("{}/{}", h.config_home, name);
        let ops = match theming::config_dir_ops(&host_dir, &dest, &dir_policy, &entry_policy) {
            Ok(ops) if ops.is_empty() => continue,
            Ok(ops) => ops,
            Err(e) => {
                crate::warn(&format!("host theming: not mounting {}: {}", name, e));
                continue;
            }
        };
        let mut data = Vec::new();
        let real_dir = util::realpath(&host_dir);
        let files: Vec<String> = match (rewrite, &real_dir) {
            (true, Some(r)) => {
                let mut v: Vec<String> = std::fs::read_dir(r)
                    .map(|rd| {
                        rd.flatten()
                            .filter_map(|e| e.file_name().into_string().ok())
                            .filter(|n| theming::valid_name(n))
                            .collect()
                    })
                    .unwrap_or_default();
                v.sort();
                v.truncate(MAX_QT_CONF_FILES);
                v
            }
            _ => Vec::new(),
        };
        for f in files {
            let file = format!("{}/{}", dest, f);
            // A source in the store may be a link (within the store, which
            // is immutable); any other was checked as it is and is read
            // without following links.
            let src = theming::source_of(&ops, &file).and_then(|src| match util::store_root(&src) {
                Some(_) => util::realpath(&src).filter(|r| util::store_root(r).is_some()),
                None => Some(src),
            });
            let Some(text) = src.and_then(|src| qttheme::read_conf(&src)) else {
                continue;
            };
            let mut resolve = |p: &str| -> Option<String> {
                let deny = deny.get_or_insert_with(|| nix_profile_store_roots(h));
                match theming::store_file(p, &store_policy, &|root: &str| {
                    deny.contains(root) || is_profile_store_path(root)
                }) {
                    Some((root, r)) => {
                        store_roots.insert(root);
                        Some(r)
                    }
                    None => {
                        crate::debug(&format!(
                            "host theming: {}/{} names {}, which is not a file in the store (outside the host's \
                             profiles and system) or in {}. Left as is",
                            host_dir, f, p, host_dir
                        ));
                        None
                    }
                }
            };
            // the configuration may name the directory by any of its paths
            let mut cur = text.clone();
            let mut host_dirs = vec![host_dir.clone()];
            host_dirs.extend(config_real.as_ref().map(|c| format!("{}/{}", c, name)));
            host_dirs.extend(real_dir.iter().cloned());
            host_dirs.dedup();
            for hd in &host_dirs {
                if let Some(t) = qttheme::rewrite_conf_paths(&cur, hd, &dest, &mut resolve) {
                    cur = t;
                }
            }
            if cur != text {
                data.push((file, cur.into_bytes()));
            }
        }
        mounts.push(ConfigMount {
            name: name.to_string(),
            dest,
            ops,
            data,
        });
    }
    (mounts, store_roots)
}

/// [+] Most host-theming mounts from outside the store (theme and
/// configuration entries) in one sandbox: each takes one fd until exec.
const MAX_THEME_FDS: usize = 512;

/// [+] Host theming's read-only binds (architecture.md 6.13). A store path
/// is bound by path (the store is immutable). Anything else lies in a
/// directory of the user's that an app may be allowed to write: it is
/// opened now, without following symlinks (`theming::open_source`), and
/// bound with `--ro-bind-fd`, so bwrap mounts the checked file and not
/// whatever the path leads to later. Nothing in, below or above the
/// runtime directory is ever mounted.
struct ThemeBinds {
    guard: Vec<String>,
    /// Directories that every launch hides (real paths).
    hidden: Vec<String>,
    fds_left: usize,
}

impl ThemeBinds {
    fn of_host(h: &Host) -> Self {
        // $XDG_DATA_HOME can be in one, and its fonts and themes with it
        let bases: Vec<String> = [&h.home, &h.data_home, &h.config_home, &h.cache_home]
            .into_iter()
            .filter_map(|d| util::realpath(d))
            .collect();
        let mut hidden = places(&hidden_all(h));
        hidden.retain(|d| !bases.iter().any(|b| util::has_path_prefix(b, d)));
        ThemeBinds::new(vec![h.real_rt.clone(), h.runtime_dir.clone()], hidden)
    }

    /// `guard`: the runtime directory, as given and its realpath.
    fn new(guard: Vec<String>, hidden: Vec<String>) -> Self {
        ThemeBinds {
            hidden,
            guard: guard.into_iter().filter(|g| g.starts_with('/') && g != "/").collect(),
            fds_left: MAX_THEME_FDS,
        }
    }

    /// Returns whether the bind was added.
    fn bind(&mut self, bw: &mut Bwrap, src: &str, dest: &str) -> bool {
        if util::store_root(src).is_some() && store_dir_is_real() {
            bw.add(&["--ro-bind", src, dest]);
            return true;
        }
        if theming::guarded(src, &self.guard) {
            crate::warn(&format!(
                "host theming: not mounting {}: it is in or above the runtime directory",
                src
            ));
            return false;
        }
        if let Some(d) = self.hidden.iter().find(|d| util::has_path_prefix(src, d)) {
            crate::warn(&format!(
                "host theming: not mounting {}: flatnix hides {} from apps, because a link in your home leads there",
                src, d
            ));
            return false;
        }
        if self.fds_left == 0 {
            crate::warn(&format!(
                "host theming: more than {} mounts from outside the store. Not mounting {}",
                MAX_THEME_FDS, src
            ));
            return false;
        }
        match theming::open_source(src) {
            Ok(fd) => {
                self.fds_left -= 1;
                bw.add_host_fd(
                    "--ro-bind-fd",
                    &format!("theme:{}", src),
                    FdSource::Owned(fd),
                    src,
                    dest,
                );
                true
            }
            Err(e) => {
                crate::warn(&format!("host theming: not mounting {}: {}", dest, e));
                false
            }
        }
    }
}

/// [+] Emit the planned configuration mounts. Only inside the sandbox: the
/// one host-side effect is the empty mount point
/// `~/.var/app/<id>/config/<name>`, created (without following symlinks)
/// when the host has something to show there.
fn add_host_config_args(
    bw: &mut Bwrap,
    binds: &mut ThemeBinds,
    mounts: &[ConfigMount],
    app_id_dir: &str,
    app_dir_fd: Option<&OwnedFd>,
) {
    use theming::Op;
    for m in mounts {
        if let Some(fd) = app_dir_fd {
            if let Err(e) = mkdir_open_beneath(fd.as_raw_fd(), &format!("config/{}", m.name), 0o755) {
                crate::warn(&format!(
                    "host theming: not mounting {}: {}/config/{}: {}",
                    m.name, app_id_dir, m.name, e
                ));
                continue;
            }
        }
        for op in &m.ops {
            match op {
                Op::Dir(d) => bw.add(&["--dir", d]),
                Op::Tmpfs(d) => bw.add(&["--tmpfs", d]),
                Op::Bind(s, d) => {
                    binds.bind(bw, s, d);
                }
                Op::RemountRo(d) => bw.add(&["--remount-ro", d]),
            }
        }
        for (dest, data) in &m.data {
            bw.add_data(&format!("host-theming:{}", m.name), data, dest);
        }
        crate::debug(&format!("host theming: config/{} -> {}", m.name, m.dest));
    }
}

/// [+] Expose the chosen Qt plugins at `<QT_PLUGINS>/<major>/<kind>/<file>`
/// (symlinks to the plugin files, whose closures step A binds) and put
/// those directories on `QT_PLUGIN_PATH`, after anything the profile sets
/// (the app's Qt wrapper prepends its own).
fn add_host_qt_args(bw: &mut Bwrap, plugins: &[qttheme::Plugin]) {
    let mut dirs: BTreeSet<String> = BTreeSet::new();
    let mut majors: Vec<u32> = Vec::new();
    for p in plugins {
        let base = format!("{}/{}", qttheme::QT_PLUGINS, p.meta.major);
        let dir = format!("{}/{}", base, p.meta.kind.subdir());
        if dirs.insert(dir.clone()) {
            bw.add(&["--dir", &dir]);
        }
        bw.add(&["--symlink", &p.real, &format!("{}/{}", dir, p.name)]);
        if !majors.contains(&p.meta.major) {
            majors.push(p.meta.major);
        }
        crate::debug(&format!("host theming: Qt plugin {} -> {}/{}", p.real, dir, p.name));
    }
    if majors.is_empty() {
        return;
    }
    majors.sort_unstable_by(|a, b| b.cmp(a));
    let mut path: Vec<String> = bw
        .env
        .get("QT_PLUGIN_PATH")
        .map(|v| v.split(':').filter(|s| !s.is_empty()).map(String::from).collect())
        .unwrap_or_default();
    path.extend(majors.iter().map(|m| format!("{}/{}", qttheme::QT_PLUGINS, m)));
    bw.set_env("QT_PLUGIN_PATH", &path.join(":"));
}

/// Flatpak installation directories: the user's (`$FLATPAK_USER_DIR` or
/// `$XDG_DATA_HOME/flatpak`), the system's (`$FLATPAK_SYSTEM_DIR` or
/// /var/lib/flatpak) and the `Path=` of /etc/flatpak/installations.d/*.conf.
pub fn flatpak_installations(data_home: &str) -> Vec<String> {
    let mut v = vec![
        std::env::var("FLATPAK_USER_DIR").unwrap_or_else(|_| format!("{}/flatpak", data_home)),
        std::env::var("FLATPAK_SYSTEM_DIR").unwrap_or_else(|_| "/var/lib/flatpak".into()),
    ];
    if let Ok(rd) = std::fs::read_dir("/etc/flatpak/installations.d") {
        let mut confs: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        confs.sort();
        for c in confs {
            if let Ok(t) = std::fs::read_to_string(&c) {
                for line in t.lines() {
                    if let Some(p) = line.trim().strip_prefix("Path=") {
                        v.push(p.trim().to_string());
                    }
                }
            }
        }
    }
    v
}

/// The runtime-directory paths no export may reach (the runtime-directory
/// guard, docs/flatpak-comparison.md, "Different from Flatpak"), under both
/// the real and the logical `$XDG_RUNTIME_DIR`. Shared with `--file-access`
/// (run/info.rs).
fn export_guard(h: &Host) -> Vec<String> {
    [".flatpak", ".flatpak-helper", ".dbus-proxy", ".flatnix"]
        .iter()
        .flat_map(|g| [format!("{}/{}", h.real_rt, g), format!("{}/{}", h.runtime_dir, g)])
        .collect()
}

/// Everything a launch applies over the profile's merged permissions, in
/// order. Shared with `--show-permissions` (run/info.rs), so that what it
/// prints is what a launch gets. Returns the grants of Flatpak's override
/// files that were not applied (Context::ignored_grants).
fn apply_overrides(ctx: &mut Context, profile: &Profile, h: &Host) -> Result<Vec<String>> {
    let app_id = &profile.app_id;
    // [+] Runtime overrides (docs/roadmap-v2.md section 5), merged like
    // `flatpak override` (admin, then user; global, then app) when the
    // profile enables them. A bad override file aborts the launch. The
    // user directory is masked in every sandbox either way
    // (export_context).
    if profile.options.runtime_overrides {
        if let Some(n) = ignored_overrides_notice(h, app_id) {
            crate::warn(&n);
        }
        let files = crate::overrides::apply(ctx, app_id, &user_override_dirs(h), h.uid)
            .map_err(|e| Error::usage(format!("permission overrides: {}", e)))?;
        for f in &files {
            crate::debug(&format!("applied override {}", f));
        }
    }
    // [+] X11 policy before the Flatpak overrides as well: they may only
    // narrow what a launch would get without them, which is the context
    // after the policy. Applied only after them, a restriction could undo
    // the policy: `!wayland` would leave the unconditional `x11` of a
    // runtime override, which the policy makes `fallback-x11` while
    // `wayland` is there (security-tradeoffs.md 4.6). A no-op without
    // runtime overrides (the profile was checked against the policy).
    if ctx.apply_x11_policy(&profile.options.x11) {
        crate::debug(&format!(
            "x11 policy {}: rewrote the X11 grant of the runtime overrides",
            profile.options.x11
        ));
    }
    // [+] Restrictions the user made with `flatpak override` (or Flatseal)
    // apply to the same app ID here too; their grants never do. A broken
    // override file aborts the launch, as in Flatpak.
    let files = flatpak_override_files(app_id, &h.data_home);
    let fo = apply_flatpak_overrides(ctx, &files).map_err(|(i, e)| {
        // the files are the system's global and app one, then the user's
        let reset = format!(
            "flatpak override {} --reset{}",
            if i < 2 { "--system" } else { "--user" },
            if i % 2 == 0 {
                String::new()
            } else {
                format!(" {}", app_id)
            }
        );
        Error::usage(format!(
            "Flatpak permission overrides: {}. Fix or remove the file ({}) to start {}",
            e, reset, app_id
        ))
    })?;
    if !fo.restricted.is_empty() {
        crate::warn(&format!(
            "Flatpak overrides for {} restrict: {}",
            app_id,
            fo.restricted.join(", ")
        ));
    }
    // [+] Their grants are not applied, but named, so that a grant made in
    // Flatseal does not vanish without a word. The files may have been
    // written by an app (security-tradeoffs.md 4.6): the text says where to
    // grant on purpose, not to copy them.
    if !fo.ignored.is_empty() {
        crate::warn(&format!(
            "Flatpak overrides for {} grant {}. flatnix applies only restrictions from these files, \
             which an app that can write them may have changed: to grant on purpose, use \
             apps.<name>.permissions",
            app_id,
            messages::capped_list(&fo.ignored, 10)
        ));
    }
    // [+] X11 policy (docs/wayland-only.md 2.4): the profile was checked
    // against it when it was loaded; runtime overrides (which can grant)
    // must not bring X11 back either. Applied again after the Flatpak
    // overrides, whose restrictions can leave a conditional `x11`; on a
    // context the policy already made, that never widens X11.
    if ctx.apply_x11_policy(&profile.options.x11) {
        crate::debug(&format!(
            "x11 policy {}: rewrote the X11 grant of the permission overrides",
            profile.options.x11
        ));
    }
    Ok(fo.ignored)
}

/// The first installation in `dirs` that has app `app_id` deployed.
pub fn installed_flatpak(app_id: &str, dirs: &[String]) -> Option<String> {
    dirs.iter()
        .find(|d| util::is_dir(&format!("{}/app/{}", d, app_id)))
        .cloned()
}

/// Flatpak's override files for `app_id`, in its merge order
/// (flatpak_deploy_get_overrides): system global, system app, user global,
/// user app.
fn flatpak_override_files(app_id: &str, data_home: &str) -> Vec<String> {
    let user = std::env::var("FLATPAK_USER_DIR").unwrap_or_else(|_| format!("{}/flatpak", data_home));
    let system = std::env::var("FLATPAK_SYSTEM_DIR").unwrap_or_else(|_| "/var/lib/flatpak".into());
    vec![
        format!("{}/overrides/global", system),
        format!("{}/overrides/{}", system, app_id),
        format!("{}/overrides/global", user),
        format!("{}/overrides/{}", user, app_id),
    ]
}

/// What the Flatpak override files did to a context.
#[derive(Debug, Default)]
struct FlatpakOverrides {
    /// One note per restriction applied (Context::restrict_to).
    restricted: Vec<String>,
    /// The grants they ask for, not applied (Context::ignored_grants).
    ignored: Vec<String>,
}

/// Narrow `ctx` by the override files that exist (Context::restrict_to).
/// Fails closed: a file that exists but cannot be read, is not UTF-8, is not
/// a valid keyfile or holds an invalid permission is an error, so that a
/// restriction in it (`!network`) is never silently lost. Flatpak also
/// aborts `flatpak run` on the last two; it treats an unreadable file as
/// absent, flatnix does not (docs/architecture.md 6.11). The error has the
/// index of its file.
fn apply_flatpak_overrides(
    ctx: &mut Context,
    files: &[String],
) -> std::result::Result<FlatpakOverrides, (usize, String)> {
    let mut f = ctx.clone();
    let mut any = false;
    for (i, file) in files.iter().enumerate() {
        let data = match std::fs::read(file) {
            Ok(d) => d,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue
            }
            Err(e) => return Err((i, format!("cannot read {}: {}", file, e))),
        };
        let data = String::from_utf8(data).map_err(|_| (i, format!("{}: not valid UTF-8", file)))?;
        let mut dropped = Vec::new();
        let o = crate::overrides::load_layer(file, &data, &mut dropped).map_err(|e| (i, e))?;
        for x in dropped {
            crate::warn(&format!("Flatpak override file {}: ignoring unknown entry {}", file, x));
        }
        f.merge(&o);
        any = true;
    }
    if !any {
        return Ok(FlatpakOverrides::default());
    }
    let ignored = ctx.ignored_grants(&f);
    Ok(FlatpakOverrides {
        restricted: ctx.restrict_to(&f),
        ignored,
    })
}

/// [+] Icon themes of a Nix profile's `share` dir (`d`, a real store path):
/// `(name, realpath)` of every `icons/<name>` with an `index.theme` whose
/// realpath is a directory of one package (not hicolor/locolor, where every
/// app installs its icons, and not a directory the profile merged from
/// several packages). Mounted under /run/host/profile-share, so that themes
/// installed with Home Manager or `nix profile` apply in the sandbox without
/// exposing the profile's package list (tests/probe/PARITY.md, F1).
fn profile_icon_themes(d: &str) -> Vec<(String, String)> {
    theming::profile_entries(d, "icons", &theming::LinkPolicy::new(Vec::new()), |name, real| {
        name != "hicolor" && name != "locolor" && util::is_regular(&format!("{}/index.theme", real))
    })
}

/// [+] Bind one store path at itself without following a symlink into the
/// host: a store root that is a symlink becomes `--symlink`, and a path
/// whose realpath differs (a symlinked component) is skipped. A path below
/// a root that is bound whole anyway is skipped.
fn add_store_bind(bw: &mut Bwrap, p: &str, all: &BTreeSet<String>) {
    if let Some(root) = util::store_root(p) {
        if root != p && all.contains(&root) {
            return;
        }
    }
    let Some(st) = util::lstat(p) else {
        crate::debug(&format!("store path {} is missing. Not bound", p));
        return;
    };
    if st.st_mode & libc::S_IFMT == libc::S_IFLNK {
        match util::readlink(p) {
            Some(t) if util::is_store_root(p) => bw.add(&["--symlink", &t, p]),
            _ => crate::warn(&format!("refusing symlinked store path {}", p)),
        }
        return;
    }
    // A store root that is not a symlink resolves to itself when the store
    // directory does (checked once): this skips a realpath() (one readlink
    // per component) for each of the hundreds of closure paths.
    let real_root = util::is_store_root(p) && store_dir_is_real();
    if !real_root && util::realpath(p).as_deref() != Some(p) {
        crate::warn(&format!("refusing store path {} (resolves elsewhere)", p));
        return;
    }
    bw.add(&["--ro-bind", p, p]);
}

/// The host's machine ID, which may only be D-Bus's own. For a launch and a
/// sub-sandbox.
fn add_machine_id(bw: &mut Bwrap) {
    let files = ["/etc/machine-id", "/var/lib/dbus/machine-id"];
    if let Some(f) = files.into_iter().find(|f| util::exists(f)) {
        bw.add(&["--ro-bind", f, "/etc/machine-id"]);
    }
}

/// What to say about the host's /dev/shm if it is a `link` that add_devices does
/// not know: with `--dev-bind /dev` the app gets the link alone. Flatpak warns too.
fn shm_link_warning(link: Option<String>) -> Option<String> {
    let to = link.filter(|to| to != "/run/shm")?;
    Some(format!(
        "/dev/shm is a link to {:?} on this host, not to /run/shm. This app may get no shared memory",
        to
    ))
}

/// `/dev` with the devices of the permissions `devices`
/// (`flatpak_run_add_environment_args`), for a launch and a sub-sandbox.
/// `per_app_shm` gives the directory for /dev/shm that the instances of an app
/// share (`per-app-dev-shm`).
fn add_devices(bw: &mut Bwrap, devices: u32, per_app_shm: Option<&dyn Fn() -> Result<String>>) -> Result<()> {
    if devices & DEVICE_ALL != 0 {
        bw.add(&["--dev-bind", "/dev", "/dev"]);
        if let Some(m) = shm_link_warning(util::readlink("/dev/shm")) {
            crate::warn(&m);
        }
        if util::lstat("/dev/shm")
            .map(|s| util::is_type(&s, libc::S_IFDIR))
            .unwrap_or(false)
        {
            if devices & DEVICE_SHM != 0 {
            } else if let Some(shm) = per_app_shm {
                bw.add(&["--bind", &shm()?, "/dev/shm"]);
            } else {
                bw.add(&["--tmpfs", "/dev/shm"]);
            }
        } else if util::readlink("/dev/shm").as_deref() == Some("/run/shm") {
            if devices & DEVICE_SHM != 0 && util::is_dir("/run/shm") {
                bw.add(&["--bind", "/run/shm", "/run/shm"]);
            } else if let Some(shm) = per_app_shm {
                bw.add(&["--bind", &shm()?, "/run/shm"]);
            } else {
                // [+] Flatpak's --dir would be read-only with readOnlyRoot
                bw.add(&["--tmpfs", "/run/shm"]);
            }
        }
        return Ok(());
    }
    bw.add(&["--dev", "/dev"]);
    bw.add(&["--dev-bind-try", "/dev/ntsync", "/dev/ntsync"]);
    if devices & DEVICE_USB != 0 && util::is_dir("/dev/bus/usb") {
        bw.add(&["--dev-bind", "/dev/bus/usb", "/dev/bus/usb"]);
    }
    if devices & DEVICE_DRI != 0 {
        for d in DRI_DEVICES {
            if util::exists(d) {
                bw.add(&["--dev-bind", d, d]);
            }
        }
        for i in 0..20 {
            let d = format!("/dev/nvidia{}", i);
            if util::exists(&d) {
                bw.add(&["--dev-bind", &d, &d]);
            }
        }
    }
    if devices & DEVICE_INPUT != 0 && util::is_dir("/dev/input") {
        bw.add(&["--dev-bind", "/dev/input", "/dev/input"]);
    }
    if devices & DEVICE_KVM != 0 && util::exists("/dev/kvm") {
        bw.add(&["--dev-bind", "/dev/kvm", "/dev/kvm"]);
    }
    if devices & DEVICE_SHM != 0 {
        if let Some(r) = util::realpath("/dev/shm") {
            bw.add(&["--bind", &r, "/dev/shm"]);
        }
    } else if let Some(shm) = per_app_shm {
        bw.add(&["--bind", &shm()?, "/dev/shm"]);
    }
    Ok(())
}

/// [+] `/etc/resolv.conf` without flatpak-session-helper: a link to a copy
/// that the launcher updates while the sandbox runs (monitor.rs). Without
/// the monitor it is the file itself.
fn add_resolv_conf(bw: &mut Bwrap, instance_dir: &str) -> Option<monitor::Monitor> {
    let dir = format!("{}-private/{}", instance_dir, monitor::DIR_NAME);
    let m = (!bw.dry).then(|| monitor::Monitor::new(monitor::RESOLV_CONF, &dir));
    let m = match m.transpose() {
        Ok(m) => m,
        Err(e) => {
            crate::warn(&format!(
                "the app will not see later changes of {}: {}: {}",
                monitor::RESOLV_CONF,
                dir,
                e
            ));
            if util::exists(monitor::RESOLV_CONF) {
                bw.add(&["--ro-bind", monitor::RESOLV_CONF, monitor::RESOLV_CONF]);
            }
            return None;
        }
    };
    bw.add(&["--ro-bind", &dir, "/run/host/monitor"]);
    bw.add(&["--symlink", "/run/host/monitor/resolv.conf", monitor::RESOLV_CONF]);
    m
}

/// Refuse a command line that bwrap would refuse (bwrap::MAX_ARGS), and
/// name what makes it long. `n` arguments are in the `--args` file; `argv` is
/// bwrap's own command line with the app's. `closure` is the number of store
/// paths, or None when the whole store is bound.
fn check_arg_count(n: usize, argv: &[Vec<u8>], closure: Option<usize>, is_cli: bool) -> Result<()> {
    let total = n + argv.len() - 1;
    if total <= bwrap::MAX_ARGS {
        return Ok(());
    }
    let mut msg = format!(
        "Unable to start app: its sandbox needs {} bwrap arguments and bwrap takes at most {}. \
         The command line has {} arguments",
        total,
        bwrap::MAX_ARGS,
        argv.len()
    );
    if let Some(c) = closure {
        msg += &format!(", the package's closure {} store paths of 3 arguments each", c);
    }
    msg += match (closure, is_cli) {
        (Some(_), true) => ". For a large closure set nixStore = \"all\" for this tool. Otherwise pass fewer arguments",
        (Some(_), false) => ". Use a package with fewer dependencies or pass fewer arguments",
        (None, _) => ". Pass fewer arguments",
    };
    Err(Error::setup(msg))
}

/// `realpath("/nix/store") == "/nix/store"`, computed once.
fn store_dir_is_real() -> bool {
    static REAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REAL.get_or_init(|| util::realpath("/nix/store").as_deref() == Some("/nix/store"))
}

/// [+] ALSA configuration (and the closures behind it) only for apps that
/// can reach a sound device or server: the PipeWire ALSA plugin's closure is
/// ~200 store paths (a third of a typical sandbox's mounts, each one adding
/// to bwrap's set-up time) and is useless without the pulseaudio socket,
/// /dev/snd (devices=all), a filesystem grant that may expose a sound
/// server socket (e.g. `xdg-run/pipewire-0`, used by ~20 Flathub apps
/// without `sockets=pulseaudio`) or an extra bind.
fn wants_alsa(sockets: u32, devices: u32, other_sound_path: bool) -> bool {
    sockets & SOCKET_PULSEAUDIO != 0 || devices & DEVICE_ALL != 0 || other_sound_path
}

/// Granted filesystems that may contain a sound server socket
/// (`$XDG_RUNTIME_DIR/{pipewire-0,pulse/native}`): `host`, `xdg-run[/...]`
/// and absolute paths below `/run`. Conservative: any match keeps ALSA.
fn fs_may_reach_sound_server(filesystems: &[(String, FsMode)]) -> bool {
    filesystems.iter().any(|(fs, mode)| {
        *mode != FsMode::None
            && (fs == "host"
                || fs == "xdg-run"
                || fs.starts_with("xdg-run/")
                || fs == "/run"
                || fs.starts_with("/run/"))
    })
}

/// [+] Files below /etc/alsa (depth <= 3) with their real paths.
fn alsa_entries() -> Vec<(String, String)> {
    fn rec(dir: &str, depth: u32, out: &mut Vec<(String, String)>) {
        if depth > 3 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.path().to_str().map(str::to_string))
            .collect();
        names.sort();
        for p in names {
            let Some(r) = util::realpath(&p) else { continue };
            if util::is_dir(&r) {
                rec(&p, depth + 1, out);
            } else if util::is_regular(&r) {
                out.push((p, r));
            }
        }
    }
    let mut v = Vec::new();
    if util::is_dir("/etc/alsa") {
        rec("/etc/alsa", 0, &mut v);
    }
    v
}

/// [+] Bind a directory of the user's that a sandboxed app may be allowed
/// to write (the font directories, the fontconfig cache, the icon
/// directory) read-only at `dest`. As with host theming (ThemeBinds), the
/// path itself may be a symlink only into the store; the target is opened
/// without following symlinks and bound by fd, must be a directory, and
/// nothing in, below or above the runtime directory is mounted. So a link
/// an app planted there cannot choose what the next sandbox mounts.
fn bind_user_dir(bw: &mut Bwrap, binds: &mut ThemeBinds, src: &str, dest: &str) -> bool {
    let (Some(st), Some(real)) = (util::lstat(src), util::realpath(src)) else {
        return false;
    };
    if util::is_type(&st, libc::S_IFLNK) && util::store_root(&real).is_none() {
        crate::warn(&format!(
            "not mounting {}: it is a symlink to {}, outside the store",
            src, real
        ));
        return false;
    }
    if !util::is_dir(&real) {
        crate::warn(&format!("not mounting {}: not a directory", src));
        return false;
    }
    binds.bind(bw, &real, dest)
}

/// `add_font_path_args`, adapted: NixOS fontconfig via /etc/fonts, the
/// host's system font directories and font cache at Flatpak's paths, the
/// font directories of the user's Nix profiles (bound in step A), the user
/// font dirs at Flatpak's paths, and a fonts.conf tying them together.
fn add_font_args(bw: &mut Bwrap, h: &Host, host_fonts: &fonts::HostFonts) {
    let mut xml = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>\n",
    );
    match &host_fonts.cache {
        Some(c) => bw.add(&["--ro-bind", c, "/run/host/fonts-cache"]),
        None => bw.add(&[
            "--tmpfs",
            "/run/host/fonts-cache",
            "--remount-ro",
            "/run/host/fonts-cache",
        ]),
    }
    for d in &host_fonts.dirs {
        bw.add(&["--ro-bind", &d.src, &d.dest]);
    }
    xml.push_str(&host_fonts.remap_dirs());
    let f1 = format!("{}/fonts", h.data_home);
    let f2 = format!("{}/.fonts", h.home);
    let esc = |s: &str| fonts::xml_escape(s);
    // [+] bound like host theming's sources (bind_user_dir): an app that
    // may write ~/.local/share or ~/.cache must not turn one of these into
    // a link to another host path for the next sandbox.
    let mut binds = ThemeBinds::of_host(h);
    let has_f1 = util::exists(&f1) && bind_user_dir(bw, &mut binds, &f1, "/run/host/user-fonts");
    if has_f1 {
        xml.push_str(&format!(
            "\t<remap-dir as-path=\"{}\">/run/host/user-fonts</remap-dir>\n",
            esc(&f1)
        ));
    }
    if util::exists(&f2) {
        let dest = if has_f1 {
            "/run/host/user-fonts-legacy"
        } else {
            "/run/host/user-fonts"
        };
        if bind_user_dir(bw, &mut binds, &f2, dest) {
            xml.push_str(&format!("\t<remap-dir as-path=\"{}\">{}</remap-dir>\n", esc(&f2), dest));
        }
    }
    let fc = format!("{}/fontconfig", h.cache_home);
    if !(util::exists(&fc) && bind_user_dir(bw, &mut binds, &fc, "/run/host/user-fonts-cache")) {
        bw.add(&[
            "--tmpfs",
            "/run/host/user-fonts-cache",
            "--remount-ro",
            "/run/host/user-fonts-cache",
        ]);
    }
    xml.push_str("</fontconfig>\n");
    bw.add_data("font-dirs", xml.as_bytes(), "/run/host/font-dirs.xml");
    let conf = "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>\n\
\t<include ignore_missing=\"yes\">/etc/fonts/fonts.conf</include>\n\
\t<include ignore_missing=\"yes\">/run/host/font-dirs.xml</include>\n\
\t<cachedir>/run/host/user-fonts-cache</cachedir>\n\
\t<cachedir>/run/host/fonts-cache</cachedir>\n\
</fontconfig>\n";
    bw.add_data("fonts-conf", conf.as_bytes(), "/run/flatnix/fonts.conf");
}

/// [+] Whether a sandbox with these exports could create the missing
/// `path` on the host: its nearest existing parent is writable inside, at
/// its own path or below a writable /run/host/root.
fn can_create_on_host(ex: &Exports, path: &str) -> bool {
    if ex.host_root == FsMode::ReadWrite as i32 {
        return true;
    }
    ex.path_get_mode(&existing_parent(path)) == FsMode::ReadWrite
}

/// `path` or the nearest directory above it that exists.
fn existing_parent(path: &str) -> String {
    let mut p = util::canonicalize_filename(path);
    while p != "/" && !util::exists(&p) {
        p = util::dirname(&p);
    }
    p
}

/// Where `path` is or would be created: `realpath` of its longest existing
/// ancestor, with the remaining components appended (and `.`/`..` folded
/// lexically). A link that leads nowhere is followed too. For a path that
/// exists this is its `realpath`.
fn realpath_existing_prefix(path: &str) -> String {
    util::realpath(path).unwrap_or_else(|| missing_realpath(&util::canonicalize_filename(path), 40))
}

/// [`realpath_existing_prefix`] of a missing `path`, through at most `links`
/// links that lead nowhere.
fn missing_realpath(path: &str, links: u32) -> String {
    let mut parent = path.to_string();
    let mut rest = String::new();
    while parent != "/" {
        let name = util::basename(&parent);
        parent = util::dirname(&parent);
        if let Some(real) = util::realpath(&parent) {
            let at = util::build_filename(&real, &name);
            return match util::resolve_link(&at).filter(|_| links > 0) {
                Some(to) => missing_realpath(&util::build_filename(&to, &rest), links - 1),
                None => util::canonicalize_filename(&util::build_filename(&at, &rest)),
            };
        }
        rest = util::build_filename(&name, &rest);
    }
    path.to_string()
}

/// The host directory of an `xdg-*` filesystem prefix and, for a directory
/// that user-dirs.dirs names, its key there.
fn xdg_base(prefix: &str, h: &Host, special: &BTreeMap<String, String>) -> (Option<String>, Option<&'static str>) {
    let key = match prefix {
        "xdg-desktop" => "XDG_DESKTOP_DIR",
        "xdg-documents" => "XDG_DOCUMENTS_DIR",
        "xdg-download" => "XDG_DOWNLOAD_DIR",
        "xdg-music" => "XDG_MUSIC_DIR",
        "xdg-pictures" => "XDG_PICTURES_DIR",
        "xdg-public-share" => "XDG_PUBLICSHARE_DIR",
        "xdg-templates" => "XDG_TEMPLATES_DIR",
        "xdg-videos" => "XDG_VIDEOS_DIR",
        "xdg-data" => return (Some(h.data_home.clone()), None),
        "xdg-cache" => return (Some(h.cache_home.clone()), None),
        "xdg-config" => return (Some(h.config_home.clone()), None),
        "xdg-run" => return (Some(h.real_rt.clone()), None),
        _ => return (None, None),
    };
    (special.get(key).cloned(), Some(key))
}

/// Whether the user directory `path` is `$HOME`: xdg-user-dirs marks a
/// disabled one that way, and it is not shared.
fn is_disabled_user_dir(path: &str, h: &Host) -> bool {
    util::canonicalize_filename(path) == util::canonicalize_filename(&h.home)
}

/// Why a bind source is refused; for a link, what to do if it is right.
fn bind_refusal(e: &ExportError, h: &Host) -> String {
    match e {
        ExportError::Link(m, target, true) if can_suggest(target, h) => {
            format!("{}. If you did, use {} as the source", m, info::nix_string(target))
        }
        _ => e.msg().to_string(),
    }
}

/// Whether a message may suggest to share `target`: not the home
/// directory or one above it, and not a name that cannot be printed as it
/// is.
fn can_suggest(target: &str, h: &Host) -> bool {
    let home = util::realpath(&h.home).unwrap_or_else(|| h.home.clone());
    !util::has_path_prefix(&home, target) && !target.chars().any(util::hides_text)
}

/// What to set when a link that was not followed is the user's: the
/// permission that grants its target, if that `can_suggest`.
fn link_grant_hint(target: &str, mode: FsMode, h: &Host, is_cli: bool) -> String {
    let home = util::realpath(&h.home).unwrap_or_else(|| h.home.clone());
    if mode == FsMode::None || !can_suggest(target, h) {
        return String::new();
    }
    let location = if util::has_path_prefix(target, &home) {
        format!("~{}", &target[home.trim_end_matches('/').len()..])
    } else {
        target.to_string()
    };
    let grant = crate::context::unparse_filesystem_flags(&location, mode.min(FsMode::ReadWrite));
    format!(
        ". If you did, set {}.<name>.{}",
        if is_cli { "cli" } else { "apps" },
        info::filesystem_permission(&grant)
    )
}

/// The standard place of the user directory `key`.
fn default_user_dir(key: &str, h: &Host) -> String {
    let name = match key {
        "XDG_DESKTOP_DIR" => "Desktop",
        "XDG_DOCUMENTS_DIR" => "Documents",
        "XDG_DOWNLOAD_DIR" => "Downloads",
        "XDG_MUSIC_DIR" => "Music",
        "XDG_PICTURES_DIR" => "Pictures",
        "XDG_PUBLICSHARE_DIR" => "Public",
        "XDG_TEMPLATES_DIR" => "Templates",
        _ => "Videos",
    };
    util::build_filename(&h.home, name)
}

/// The host paths the read-write filesystem permissions name, as
/// spelled (`Exports::settle`). `user_dirs`: also those that user-dirs.dirs
/// names.
fn writable_grants(ctx: &Context, h: &Host, special: &BTreeMap<String, String>, user_dirs: bool) -> Vec<String> {
    ctx.filesystems
        .iter()
        .filter(|(_, m)| *m >= FsMode::ReadWrite)
        .filter_map(|(fs, _)| grant_path(fs, h, special, user_dirs))
        .collect()
}

/// The host path of filesystem grant `fs`, `None` for a disabled user
/// directory. `user_dirs` as in [`writable_grants`].
fn grant_path(fs: &str, h: &Host, special: &BTreeMap<String, String>, user_dirs: bool) -> Option<String> {
    match fs {
        // host-root is a bind of /, and host implies it
        "host" | "host-root" => Some("/".to_string()),
        "host-etc" => Some("/etc".to_string()),
        "home" => Some(h.home.clone()),
        f if SPECIAL_FILESYSTEMS.contains(&f) => None,
        f if f.starts_with("xdg-") => {
            let (prefix, rest) = xdg_user_dir_prefix(f)?;
            let (base, key) = xdg_base(prefix, h, special);
            base.filter(|b| !is_disabled_user_dir(b, h))
                .filter(|b| {
                    user_dirs || !key.is_some_and(|k| *b != util::canonicalize_filename(&default_user_dir(k, h)))
                })
                .map(|b| util::build_filename(&b, rest))
        }
        f => match f.strip_prefix("~/") {
            Some(r) => Some(util::build_filename(&h.home, r)),
            None => f.starts_with('/').then(|| f.to_string()),
        },
    }
}

/// The file that names the user directories.
fn user_dirs_file(h: &Host) -> String {
    format!("{}/user-dirs.dirs", h.config_home)
}

/// [+] What the sandbox can write, before any link is followed
/// (linktrust.rs): the apps' and tools' own directories, and the grants.
/// Returns whether the app cannot have written user_dirs_file.
fn settle_exports(
    ctx: &Context,
    ex: &mut Exports,
    h: &Host,
    special: &BTreeMap<String, String>,
    app_id_dir: Option<&str>,
    previous_app_id_dirs: &[String],
) -> bool {
    let homes: BTreeSet<&str> = [h.home.as_str(), h.pw_home.as_str()]
        .into_iter()
        .filter(|p| p.starts_with('/'))
        .collect();
    for home in homes {
        for d in [".var/app", ".var/cli"] {
            let d = util::build_filename(home, d);
            ex.add_per_app_dir(&d);
            ex.add_private(&d);
        }
    }
    ex.add_per_app_dir(&format!("{}/app", h.real_rt));
    for d in std::iter::once(masked_overrides_dir(h)).chain(user_flatpak_dirs(h)) {
        ex.add_private(&d);
    }
    if let Some(d) = app_id_dir {
        ex.add_own(d);
        ex.also_writable(d);
    }
    for d in previous_app_id_dirs {
        ex.also_writable(d);
    }
    ex.settle(&writable_grants(ctx, h, special, false));
    // the user directories are named by a file: one the app may have
    // written is as good as a link it made
    let user_dirs = user_dirs_file(h);
    let user_dirs_trusted = !ex.may_have_written(&user_dirs) && {
        ex.settle(&writable_grants(ctx, h, special, true));
        !ex.may_have_written(&user_dirs)
    };
    for d in previous_app_id_dirs {
        ex.add_previous(d);
    }
    user_dirs_trusted
}

/// `flatpak_context_export` + the default dirs of
/// `flatpak_context_get_exports_full`. Returns (xdg_dirs_conf, home_access).
// flatpak_context_export's arguments, plus the cli and dry-run switches
#[allow(clippy::too_many_arguments)]
fn export_context(
    ctx: &Context,
    ex: &mut Exports,
    h: &Host,
    special: &BTreeMap<String, String>,
    app_id_dir: Option<&str>,
    previous_app_id_dirs: &[String],
    is_cli: bool,
    do_create: bool,
) -> (String, bool) {
    let mut home_access = false;
    let mut xdg_conf = String::new();
    // grants not followed through a link: reported at the end, when it is
    // known whether another grant shows the target anyway
    let not_followed = std::cell::RefCell::new(Vec::<(FsMode, String, String)>::new());
    let log = |mode: FsMode, path: &str, e: &ExportError| {
        let msg = match mode {
            FsMode::None => format!("Not replacing \"{}\" with tmpfs: {}", path, e.msg()),
            _ => format!("Not sharing \"{}\" with sandbox: {}", path, e.msg()),
        };
        let msg = match e {
            ExportError::Link(_, target, true) => msg + &link_grant_hint(target, mode, h, is_cli),
            _ => msg,
        };
        match e {
            ExportError::NotFound(_) => crate::debug(&msg),
            ExportError::Link(_, target, _) => not_followed.borrow_mut().push((mode, target.clone(), msg)),
            _ => crate::warn(&msg),
        }
    };
    // [+] The runtime override dir (docs/roadmap-v2.md section 5) is masked
    // below; a grant of it or of anything inside it would undo the mask
    // (the more specific export wins), so such grants are refused.
    // It is below the passwd home, not $XDG_DATA_HOME (user_overrides_dir).
    let user_overrides = Some(masked_overrides_dir(h));
    if let Some(ov) = &user_overrides {
        if do_create && util::mkdir_p(ov, 0o700).is_err() {
            crate::debug(&format!("Unable to create directory {}", ov));
        }
    }
    let overrides_real = user_overrides
        .as_deref()
        .map(|ov| util::realpath(ov).unwrap_or_else(|| util::canonicalize_filename(ov)));
    let reaches_overrides = |mode: FsMode, path: &str| {
        let (Some(user_overrides), Some(overrides_real)) = (&user_overrides, &overrides_real) else {
            return false;
        };
        if mode == FsMode::None {
            return false;
        }
        // Resolve through the nearest existing ancestor, so that a path
        // which does not exist yet (`:create`) is judged by where it would
        // be created, before anything is created.
        // `..` is folded first, as the export does.
        let c = realpath_existing_prefix(&util::canonicalize_filename(path));
        if util::has_path_prefix(&c, overrides_real) {
            crate::warn(&format!(
                "Not sharing \"{}\" with sandbox: the permission override directory {} is never exported",
                path, user_overrides
            ));
            return true;
        }
        false
    };
    let user_dirs = user_dirs_file(h);
    let user_dirs_trusted = settle_exports(ctx, ex, h, special, app_id_dir, previous_app_id_dirs);
    let fs_mode = ctx.filesystem_mode("host").unwrap_or(FsMode::None);
    if fs_mode != FsMode::None {
        home_access = true;
        const DONT_MOUNT_IN_ROOT: &[&str] = &[
            ".", "..", "app", "bin", "boot", "dev", "efi", "etc", "lib", "lib32", "lib64", "proc", "root", "run",
            "sbin", "sys", "tmp", "usr", "var",
        ];
        if let Ok(rd) = std::fs::read_dir("/") {
            let mut names: Vec<String> = rd
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            for n in names {
                if DONT_MOUNT_IN_ROOT.contains(&n.as_str()) {
                    continue;
                }
                let p = format!("/{}", n);
                if let Err(e) = ex.add_path_expose(fs_mode, &p) {
                    if !matches!(e, ExportError::NotMountable(_)) {
                        log(fs_mode, &p, &e);
                    } else {
                        crate::debug(&format!("Not sharing {}: {}", p, e.msg()));
                    }
                }
            }
        }
        if let Err(e) = ex.add_path_expose(fs_mode, "/run/media") {
            log(fs_mode, "/run/media", &e);
        }
    }
    let os_mode = ctx.filesystem_mode("host-os").unwrap_or(FsMode::None).max(fs_mode);
    if os_mode != FsMode::None {
        ex.host_os = os_mode as i32;
    }
    let etc_mode = ctx.filesystem_mode("host-etc").unwrap_or(FsMode::None).max(fs_mode);
    if etc_mode != FsMode::None {
        ex.host_etc = etc_mode as i32;
    }
    let root_mode = ctx.filesystem_mode("host-root").unwrap_or(FsMode::None).max(fs_mode);
    if root_mode != FsMode::None {
        ex.host_root = root_mode as i32;
    }
    let home_mode = ctx.filesystem_mode("home").unwrap_or(FsMode::None);
    if home_mode != FsMode::None {
        home_access = true;
        if let Err(e) = ex.add_path_expose(home_mode.max(fs_mode), &h.home) {
            crate::warn(&format!("Not allowing home directory access: {}", e.msg()));
        }
    }
    for (fs, mode) in &ctx.filesystems {
        let mode = *mode;
        let create = |mode: FsMode, path: &str| match mode {
            FsMode::Create if do_create => ex.create_dir(path, 0o755).err(),
            _ => None,
        };
        // [+] said, unlike in Flatpak: the app saves to a home that is deleted
        // when it closes
        let not_created = |path: &str, why: &str| {
            crate::warn(&format!(
                "Not sharing \"{}\" with sandbox: flatnix cannot create it: {}",
                path, why
            ));
        };
        // the export refuses a link with a message of its own
        let not_shared = |path: &str, e: &ExportError, failed: Option<String>| match (e, failed) {
            (ExportError::NotFound(_), Some(why)) => not_created(path, &why),
            _ => log(mode, path, e),
        };
        if SPECIAL_FILESYSTEMS.contains(&fs.as_str()) {
            continue;
        }
        if fs.starts_with("xdg-") {
            let Some((prefix, rest)) = xdg_user_dir_prefix(fs) else {
                crate::warn(&format!("Unsupported xdg dir {}", fs));
                continue;
            };
            let (path, config_key) = xdg_base(prefix, h, special);
            let Some(path) = path else { continue };
            if is_disabled_user_dir(&path, h) {
                crate::debug(&format!("Xdg dir {} is $HOME (i.e. disabled), ignoring", fs));
                continue;
            }
            let subpath = util::build_filename(&path, rest);
            if reaches_overrides(mode, &subpath) {
                continue;
            }
            // judged as a link from the file to the directory
            // (the standard name is what the grant says anyway)
            let standard = config_key.is_some_and(|k| path == util::canonicalize_filename(&default_user_dir(k, h)));
            if config_key.is_some() && !standard && mode != FsMode::None {
                let real = realpath_existing_prefix(&util::canonicalize_filename(&subpath));
                let refused = if user_dirs_trusted {
                    // another app may have written it
                    ex.refuse_named_by(&user_dirs, &real)
                } else {
                    let suggest = ex.private_dir(&real).is_none();
                    Err(ExportError::Link(
                        format!(
                            "{} says that it is {}, and this app can write that file. If you did not set this \
                             up, undo it",
                            user_dirs, real
                        ),
                        real.clone(),
                        suggest,
                    ))
                };
                if let Err(e) = refused {
                    log(mode, &subpath, &e);
                    ex.refused_user_dirs.insert(subpath, real);
                    continue;
                }
            }
            if let Some(why) = create(mode, &subpath) {
                not_created(&subpath, &why);
            }
            if util::exists(&subpath) {
                if let Some(k) = config_key {
                    xdg_conf.push_str(&format!("{}=\"{}\"\n", k, path));
                }
                if let Err(e) = ex.add_path_expose_or_hide(mode, &subpath) {
                    log(mode, &subpath, &e);
                }
            }
        } else if let Some(r) = fs.strip_prefix("~/") {
            let path = util::build_filename(&h.home, r);
            if reaches_overrides(mode, &path) {
                continue;
            }
            let failed = create(mode, &path);
            if let Err(e) = ex.add_path_expose_or_hide(mode, &path) {
                not_shared(&path, &e, failed);
            }
        } else if fs.starts_with('/') {
            if reaches_overrides(mode, fs) {
                continue;
            }
            let failed = create(mode, fs);
            if let Err(e) = ex.add_path_expose_or_hide(mode, fs) {
                not_shared(fs, &e, failed);
            }
        } else {
            crate::warn(&format!("Unexpected filesystem arg {}", fs));
        }
    }
    // app_id_dir: hide ~/.var/app, expose ours
    // [+] ~/.var/cli (the private homes of cli sandboxes, C3) is hidden in
    // every sandbox that can see it; in a cli sandbox it is hidden always,
    // and ~/.var/app whenever it is visible.
    let apps_dir = format!("{}/.var/app", h.home);
    let cli_dir = format!("{}/.var/cli", h.home);
    let (always, if_visible) = if is_cli {
        (&cli_dir, &apps_dir)
    } else {
        (&apps_dir, &cli_dir)
    };
    // [+] Created when the sandbox could create them: a missing directory
    // gets no mask, so an app could create ~/.var/cli/<name> before the
    // first cli launch, seed that private home and read what the tool
    // later stores there (C3); ~/.var/app the same for other apps.
    for d in [always, if_visible] {
        if do_create && !util::exists(d) && can_create_on_host(ex, d) && util::mkdir_p(d, 0o700).is_err() {
            crate::debug(&format!("Unable to create directory {}", d));
        }
    }
    if let Err(e) = ex.add_path_hidden(always) {
        log(FsMode::None, always, &e);
    }
    if let Some((p, e)) = hide_where_visible(ex, if_visible) {
        log(FsMode::None, &p, &e);
    }
    // [+] The same below the passwd home when $HOME points elsewhere: the
    // other launches keep the apps' data and the cli homes there.
    // Created when the sandbox could create them, as those above.
    if h.pw_home.starts_with('/') && !same_path(&h.pw_home, &h.home) {
        for d in [".var/app", ".var/cli"].map(|r| util::build_filename(&h.pw_home, r)) {
            if do_create && !util::exists(&d) && can_create_on_host(ex, &d) && util::mkdir_p(&d, 0o700).is_err() {
                crate::debug(&format!("Unable to create directory {}", d));
            }
            if let Some((p, e)) = hide_where_visible(ex, &d) {
                log(FsMode::None, &p, &e);
            }
        }
    }
    let own_dirs: Vec<String> = app_id_dir
        .into_iter()
        .chain(previous_app_id_dirs.iter().map(String::as_str))
        .map(realpath_existing_prefix)
        .collect();
    // ([+] None in an ephemeral run: the launcher binds its fresh
    // directory there after the exports)
    if let Some(app_id_dir) = app_id_dir {
        if !do_create && !util::exists(app_id_dir) {
            // dry run: the real launch creates it before exporting
            ex.add_path_assumed(FsMode::ReadWrite, app_id_dir);
        } else if let Err(e) = ex.add_path_expose_own(FsMode::ReadWrite, app_id_dir) {
            log(FsMode::ReadWrite, app_id_dir, &e);
        }
    }
    // the directories of the IDs the app was rebased from (run/appdata.rs;
    // flatpak_context_export's extra_app_id_dirs)
    for d in previous_app_id_dirs {
        if let Err(e) = ex.add_path_expose(FsMode::ReadWrite, d) {
            log(FsMode::ReadWrite, d, &e);
        }
    }
    // [+] A link can lead from one of the directories above into the app's own
    // ones, which are shared only now.
    for home in [&h.home, &h.pw_home] {
        for d in [".var/app", ".var/cli"].map(|r| util::build_filename(home, r)) {
            let real = realpath_existing_prefix(&d);
            let in_own = own_dirs.iter().any(|o| util::has_path_prefix(&real, o) && real != *o);
            if let Some(e) = in_own.then(|| ex.add_path_hidden(&real).err()).flatten() {
                log(FsMode::None, &d, &e);
            }
        }
    }
    // include_default_dirs
    // [+] Also the default below the passwd home when this launch's
    // $XDG_DATA_HOME or $FLATPAK_USER_DIR points elsewhere: the session's
    // host services may read that one (user_flatpak_dirs).
    for (i, user_flatpak) in user_flatpak_dirs(h).iter().enumerate() {
        // [+] Created when the sandbox could create it: host services read
        // it (the permission store's database, Flatpak's override files),
        // and a missing directory gets no mask, so the app could create it
        // with its own content (as the runtime override directory above).
        if do_create
            && !util::exists(user_flatpak)
            && can_create_on_host(ex, user_flatpak)
            && util::mkdir_p(user_flatpak, 0o755).is_err()
        {
            crate::debug(&format!("Unable to create directory {}", user_flatpak));
        }
        // The extra one only where an export shows it, as the override
        // directory below.
        if i > 0 {
            if let Some((p, e)) = hide_where_visible(ex, user_flatpak) {
                log(FsMode::None, &p, &e);
            }
        } else if let Err(e) = ex.add_path_hidden(user_flatpak) {
            log(FsMode::None, user_flatpak, &e);
        }
    }
    // [+] Hide the runtime override dir as Flatpak hides its own user dir,
    // else an app with home/xdg-data could grant itself (or, via `global`,
    // every app) more on the next launch. Always, not only when the profile
    // enables runtime overrides: a file planted while they are off would
    // apply once they are turned on. Created above so the tmpfs applies.
    // Only when an export makes it visible: a tmpfs on a hidden path would
    // add the path to an otherwise empty (tmpfs) $HOME.
    if let Some(user_overrides) = &user_overrides {
        if let Some((p, e)) = hide_where_visible(ex, user_overrides) {
            log(FsMode::None, &p, &e);
        }
    }
    if let Err(e) = ex.pin_hidden() {
        ex.not_pinned = Some(e.msg().to_string());
    }
    for (mode, target, msg) in not_followed.into_inner() {
        if ex.shows_all(&target, mode) {
            crate::debug(&format!("{} (another grant shows the target)", msg));
        } else {
            crate::warn(&msg);
        }
    }
    if let Err(e) = ex.add_path_dir(&h.home) {
        crate::warn(&format!(
            "Unable to provide a temporary home directory in the sandbox: {}",
            e.msg()
        ));
    }
    (xdg_conf, home_access)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_seq(args: &[String], seq: &[&str]) -> bool {
        args.windows(seq.len()).any(|w| w.iter().zip(seq).all(|(a, b)| a == b))
    }

    /// The /dev/shm that the instances of an app share is not made next to
    /// the host's.
    #[test]
    fn the_hosts_dev_shm_wins_over_a_shared_one() {
        let shm = |devices: u32| {
            let made = std::cell::Cell::new(false);
            let make = || {
                made.set(true);
                Ok("/shared".to_string())
            };
            let mut bw = Bwrap::new(true);
            add_devices(&mut bw, devices, Some(&make)).unwrap();
            (
                made.get(),
                has_seq(&bw.render_dry(), &["--bind", "/shared", "/dev/shm"]),
            )
        };
        assert_eq!(shm(0), (true, true));
        assert_eq!(shm(DEVICE_SHM), (false, false));
        assert_eq!(shm(DEVICE_ALL | DEVICE_SHM), (false, false));
    }

    /// [+] Host fonts: a non-NixOS host's system fonts at Flatpak's
    /// /run/host/fonts and its font cache at /run/host/fonts-cache, a
    /// profile's font directory at `/run/host/profile-fonts/<n>`, all
    /// read-only.
    #[test]
    fn host_fonts_are_mounted_read_only() {
        let d = std::env::temp_dir().join(format!("flatnix-hostfonts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in ["usr-fonts", "fc-cache", "home", "rt"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        let h = Host {
            uid: 1000,
            gid: 100,
            user: "u".into(),
            real_name: "U".into(),
            home: format!("{}/home", d),
            pw_home: format!("{}/home", d),
            runtime_dir: format!("{}/rt", d),
            real_rt: format!("{}/rt", d),
            config_home: format!("{}/home/.config", d),
            cache_home: format!("{}/home/.cache", d),
            data_home: format!("{}/home/.local/share", d),
        };
        let store = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-home-manager-path/share/fonts".to_string();
        let usr = format!("{}/usr-fonts", d);
        let cache = format!("{}/fc-cache", d);
        let hf = fonts::HostFonts {
            dirs: vec![
                fonts::FontDir {
                    src: usr.clone(),
                    dest: "/run/host/fonts".into(),
                    as_path: "/usr/share/fonts".into(),
                    farm: false,
                },
                fonts::FontDir {
                    src: store.clone(),
                    dest: "/run/host/profile-fonts/0".into(),
                    as_path: "/home/u/.nix-profile/share/fonts".into(),
                    farm: true,
                },
            ],
            cache: Some(cache.clone()),
            links: Vec::new(),
        };
        let mut bw = Bwrap::new(true);
        add_font_args(&mut bw, &h, &hf);
        let a = bw.render_dry();
        assert!(has_seq(&a, &["--ro-bind", &usr, "/run/host/fonts"]), "{:?}", a);
        assert!(has_seq(&a, &["--ro-bind", &cache, "/run/host/fonts-cache"]), "{:?}", a);
        assert!(!has_seq(&a, &["--tmpfs", "/run/host/fonts-cache"]), "{:?}", a);
        // a profile's font farm: at /run/host, never at its store path
        assert!(
            has_seq(&a, &["--ro-bind", &store, "/run/host/profile-fonts/0"]),
            "{:?}",
            a
        );
        assert_eq!(a.iter().filter(|x| **x == store).count(), 1, "{:?}", a);
        // without a host cache: Flatpak's empty, read-only one
        let mut bw = Bwrap::new(true);
        add_font_args(&mut bw, &h, &fonts::HostFonts::default());
        let a = bw.render_dry();
        assert!(has_seq(
            &a,
            &[
                "--tmpfs",
                "/run/host/fonts-cache",
                "--remount-ro",
                "/run/host/fonts-cache"
            ]
        ));
        assert!(!a.iter().any(|x| x == "/run/host/fonts"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The migrated keyfile (dconf.rs): written once, below the app's data
    /// directory, never through a symlink the app could have planted, and
    /// never over anything already there.
    #[test]
    fn dconf_keyfile_is_written_once_and_never_through_a_link() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let d = std::env::temp_dir().join(format!("flatnix-dconf-kf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let app = d.join("app");
        let outside = d.join("outside");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let open = |p: &std::path::Path| {
            util::open_fd(
                p.to_str().unwrap(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
                0,
            )
            .unwrap()
        };
        let kf = app.join("config/glib-2.0/settings/keyfile");
        let fd = open(&app);
        assert_eq!(write_dconf_keyfile(fd.as_raw_fd(), b"[a]\nk=1\n"), Ok(true));
        assert_eq!(std::fs::read(&kf).unwrap(), b"[a]\nk=1\n");
        assert_eq!(std::fs::metadata(&kf).unwrap().permissions().mode() & 0o777, 0o600);
        // the second start: the app's own file stays
        std::fs::write(&kf, "mine").unwrap();
        assert_eq!(write_dconf_keyfile(fd.as_raw_fd(), b"new"), Ok(false));
        assert_eq!(std::fs::read_to_string(&kf).unwrap(), "mine");
        // a link at the file's name, even a dangling one, is left alone
        std::fs::remove_file(&kf).unwrap();
        symlink(outside.join("planted"), &kf).unwrap();
        assert_eq!(write_dconf_keyfile(fd.as_raw_fd(), b"new"), Ok(false));
        assert!(!outside.join("planted").exists());
        // a link in place of a directory: refused
        let app2 = d.join("app2");
        std::fs::create_dir_all(app2.join("config/glib-2.0")).unwrap();
        symlink(&outside, app2.join("config/glib-2.0/settings")).unwrap();
        let fd2 = open(&app2);
        assert!(write_dconf_keyfile(fd2.as_raw_fd(), b"x").is_err());
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        // no temporary file is left behind
        let names: Vec<_> = std::fs::read_dir(kf.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("keyfile")]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Host theming's base in an ephemeral run is the launch's own
    /// `config`, never the realpath of the host's `~/.var/app/<id>/config`.
    #[test]
    fn host_config_base_of_an_ephemeral_run_is_not_resolved() {
        let rp =
            |p: &str| -> Option<String> { (p == "/home/u/.var/app/a.b/config").then(|| "/home/u/elsewhere".into()) };
        assert_eq!(host_config_base("/home/u/.var/app/a.b", None, &rp), "/home/u/elsewhere");
        let e = ephemeral::Dir {
            dest: "/var/home/u/.var/app/a.b".into(),
            backing: "/run/user/1/.flatpak/1-private/app-data".into(),
            app_id_dir: "/home/u/.var/app/a.b".into(),
        };
        assert_eq!(
            host_config_base("/home/u/.var/app/a.b", Some(&e), &rp),
            "/var/home/u/.var/app/a.b/config"
        );
        let none = |_: &str| -> Option<String> { None };
        assert_eq!(
            host_config_base("/home/u/.var/app/a.b", None, &none),
            "/home/u/.var/app/a.b/config"
        );
    }

    /// `options.ioUring = "deny"` (docs/security-tradeoffs.md 1.5): the
    /// stacked filter's path, and the argv: Flatpak's filter alone through
    /// `--seccomp`; with the stacked one both through `--add-seccomp-fd`,
    /// Flatpak's first (bwrap refuses the two options together).
    #[test]
    fn io_uring_deny_stacks_a_second_filter() {
        const EX1: &str = include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json");
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        let p = Profile::from_json(&v.to_string()).unwrap();
        let dir = p.seccomp.filters_dir.clone();
        assert_eq!(seccomp_filter_paths(&p, "devel"), (format!("{}/devel.bpf", dir), None));
        v["options"]["ioUring"] = serde_json::json!("deny");
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert_eq!(
            seccomp_filter_paths(&p, "devel"),
            (
                format!("{}/devel.bpf", dir),
                Some(format!("{}/stacked/no-io-uring.bpf", dir))
            )
        );
        let mut bw = Bwrap::new(true);
        add_seccomp_args(&mut bw, FdSource::Dry, None);
        assert_eq!(bw.render_dry(), ["--seccomp", "{fd:seccomp}"]);
        let mut bw = Bwrap::new(true);
        add_seccomp_args(&mut bw, FdSource::Dry, Some(FdSource::Dry));
        assert_eq!(
            bw.render_dry(),
            [
                "--add-seccomp-fd",
                "{fd:seccomp}",
                "--add-seccomp-fd",
                "{fd:seccomp-no-io-uring}"
            ]
        );
    }

    /// A filters directory without stacked/no-io-uring.bpf (an older or
    /// user-supplied `security.flatnix.seccompFilters`): a deny profile is
    /// refused with the missing file named, never launched with Flatpak's
    /// filter alone; an allow profile does not need the file.
    #[test]
    fn missing_stacked_filter_fails_closed() {
        const EX1: &str = include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json");
        let dir = std::env::temp_dir().join(format!("flatnix-stacked-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("base.bpf"), [0u8; 8]).unwrap();
        let d = dir.to_str().unwrap().to_string();
        let profile = |io_uring: &str| {
            let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
            v["options"]["ioUring"] = serde_json::json!(io_uring);
            let mut p = Profile::from_json(&v.to_string()).unwrap();
            p.seccomp.filters_dir = d.clone();
            p
        };
        let e = open_seccomp_filters(&profile("deny"), "base")
            .err()
            .expect("launched without the stacked filter");
        assert_eq!(e.code, crate::util::EXIT_SETUP);
        assert!(
            e.msg
                .starts_with(&format!("seccomp filter {}/stacked/no-io-uring.bpf: ", d)),
            "{}",
            e.msg
        );
        let f = open_seccomp_filters(&profile("allow"), "base")
            .map_err(|e| e.msg)
            .unwrap();
        assert!(f.stacked.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A theme entry checked as a real directory and swapped for a symlink (to
    /// the runtime directory) before the mount is not mounted; the checked one
    /// is bound by fd, never by path. The user font, font cache and icon
    /// directories are bound by fd, never through a link out of the store.
    #[test]
    fn user_dir_binds_refuse_planted_links() {
        let d = std::env::temp_dir().join(format!("flatnix-udir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        let rt = format!("{}/run/user/1000", d);
        std::fs::create_dir_all(&rt).unwrap();
        std::fs::create_dir_all(format!("{}/cache/fontconfig", d)).unwrap();
        std::fs::create_dir_all(format!("{}/home", d)).unwrap();
        let mut binds = ThemeBinds::new(vec![rt.clone()], Vec::new());
        let mut bw = Bwrap::new(true);
        assert!(bind_user_dir(
            &mut bw,
            &mut binds,
            &format!("{}/cache/fontconfig", d),
            "/x"
        ));
        assert_eq!(bw.render_dry()[0], "--ro-bind-fd");
        for target in [rt.clone(), format!("{}/home", d)] {
            let link = format!("{}/cache/link", d);
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let mut bw = Bwrap::new(true);
            assert!(!bind_user_dir(&mut bw, &mut binds, &link, "/x"), "{}", target);
            assert!(bw.is_empty());
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The mirror of an xdg-* subpath grant at the app's own XDG directory
    /// follows the exports' rules.
    #[test]
    fn xdg_mirror_refusals() {
        let base = "/home/u/.local/share";
        let hidden = vec![format!("{}/flatnix/overrides", base), format!("{}/flatpak", base)];
        let rt = vec!["/run/user/1000".to_string()];
        let r = |p: &str| mirror_refusal(p, base, &hidden, &rt);
        assert!(r("/home/u/.local/share/foo").is_none());
        // a parent of a hidden path: bound, with a tmpfs at the mirror
        assert!(r("/home/u/.local/share/flatnix").is_none());
        assert!(r("/home/u/.local/share/flatnix/overrides").is_some());
        assert!(r("/home/u/.local/share/flatnix/overrides/x").is_some());
        assert!(r("/home/u/.local/share/flatpak/exports").is_some());
        assert!(r("/home/u").is_some());
        assert!(r("/run/user/1000/bus").is_some());
        assert!(r("/run").is_some());
    }

    #[test]
    fn theme_binds_survive_a_swapped_entry() {
        let d = std::env::temp_dir().join(format!("flatnix-tbind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        let themes = format!("{}/home/.themes", d);
        let rt = format!("{}/run/user/1000", d);
        std::fs::create_dir_all(format!("{}/X/gtk-3.0", themes)).unwrap();
        std::fs::create_dir_all(format!("{}/Y", themes)).unwrap();
        std::fs::create_dir_all(format!("{}/systemd", rt)).unwrap();
        let pol = theming::LinkPolicy::new(vec![themes.clone()]);
        let planned = theming::home_entries(&themes, &pol, theming::Entry::Dir);
        assert_eq!(planned.len(), 2);
        // the app swaps X for a link to the runtime directory after the check
        std::fs::rename(format!("{}/X", themes), format!("{}/X.old", themes)).unwrap();
        std::os::unix::fs::symlink(&rt, format!("{}/X", themes)).unwrap();
        let mut bw = Bwrap::new(true);
        let mut binds = ThemeBinds::new(vec![rt.clone()], Vec::new());
        let added: Vec<bool> = planned
            .iter()
            .map(|(name, real)| binds.bind(&mut bw, real, &format!("/run/host/user-home-share/themes/{}", name)))
            .collect();
        assert_eq!(added, vec![false, true]);
        let args = bw.render_dry();
        assert_eq!(
            args,
            vec![
                "--ro-bind-fd".to_string(),
                format!("{{fd:theme:{}/Y}}", themes),
                "/run/host/user-home-share/themes/Y".into(),
            ]
        );
        assert!(!args.iter().any(|a| a == "--ro-bind" || a.contains("/run/user")));
        // a source in, below or above the runtime directory: never
        let mut bw = Bwrap::new(true);
        assert!(!binds.bind(&mut bw, &format!("{}/systemd", rt), "/x"));
        assert!(!binds.bind(&mut bw, &format!("{}/run", d), "/x"));
        assert!(bw.is_empty());
        // the store is bound by path
        let store = format!("/nix/store/{}-theme", "0123456789abcdfghijklmnpqrsvwxyz"); // pragma: allowlist secret
        if store_dir_is_real() {
            assert!(binds.bind(&mut bw, &store, "/y"));
            assert_eq!(bw.render_dry(), vec!["--ro-bind".to_string(), store, "/y".into()]);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn realpath_existing_prefix_resolves_missing_tails() {
        let d = std::env::temp_dir().join(format!("flatnix-rpep-{}", std::process::id()));
        let d = d.to_str().unwrap().to_string();
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(format!("{}/real/overrides", d)).unwrap();
        std::os::unix::fs::symlink(format!("{}/real/overrides", d), format!("{}/link", d)).unwrap();
        let real = util::realpath(&format!("{}/real/overrides", d)).unwrap();
        // existing: plain realpath
        assert_eq!(realpath_existing_prefix(&format!("{}/link", d)), real);
        // missing tail below a symlink: judged by where it would be created
        assert_eq!(
            realpath_existing_prefix(&format!("{}/link/a/b", d)),
            format!("{}/a/b", real)
        );
        assert_eq!(
            realpath_existing_prefix(&format!("{}/link/a/../b", d)),
            format!("{}/b", real)
        );
        // a link that leads nowhere: followed as the kernel does, so `..`
        // leaves the directory that `link` leads to
        for (name, to, at) in [
            ("absolute", format!("{}/link/new", d), format!("{}/new", real)),
            (
                "relative",
                "link/../new".into(),
                format!("{}/new", util::dirname(&real)),
            ),
            ("twice", "absolute/x".into(), format!("{}/new/x", real)),
        ] {
            std::os::unix::fs::symlink(to, format!("{}/{}", d, name)).unwrap();
            assert_eq!(realpath_existing_prefix(&format!("{}/{}", d, name)), at);
            assert_eq!(
                realpath_existing_prefix(&format!("{}/{}/a", d, name)),
                format!("{}/a", at)
            );
        }
        // and one that leads to itself ends somewhere
        std::os::unix::fs::symlink("loop", format!("{}/loop", d)).unwrap();
        assert!(realpath_existing_prefix(&format!("{}/loop/a", d)).ends_with("/loop/a"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn installed_flatpaks_and_overrides() {
        let d = std::env::temp_dir().join(format!("flatnix-fpinst-{}", std::process::id()));
        let d = d.to_str().unwrap().to_string();
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(format!("{}/user/app/com.example.Real/current", d)).unwrap();
        std::fs::create_dir_all(format!("{}/user/overrides", d)).unwrap();
        let dirs = vec![format!("{}/user", d), format!("{}/system", d)];
        assert_eq!(installed_flatpak("com.example.Real", &dirs), Some(dirs[0].clone()));
        assert_eq!(installed_flatpak("com.example.Other", &dirs), None);
        std::fs::write(
            format!("{}/user/overrides/global", d),
            "[Context]\nshared=!network;\nfilesystems=~/.themes:ro;\n",
        )
        .unwrap();
        std::fs::write(
            format!("{}/user/overrides/com.example.Real", d),
            "[Context]\nsockets=!x11;\n",
        )
        .unwrap();
        let files = vec![
            format!("{}/user/overrides/global", d),
            format!("{}/user/overrides/com.example.Real", d),
            format!("{}/user/overrides/missing", d),
        ];
        let mut ctx = Context::new();
        let mut dropped = Vec::new();
        ctx.load_metadata(
            &KeyFile::parse("[Context]\nshared=network;ipc;\nsockets=x11;wayland;\n"),
            &mut dropped,
        )
        .unwrap();
        let fo = apply_flatpak_overrides(&mut ctx, &files).unwrap();
        assert_eq!(fo.restricted.len(), 2, "{:?}", fo);
        assert_eq!(fo.ignored, vec!["filesystem ~/.themes:ro"], "{:?}", fo);
        assert!(!ctx.shares.allows_unconditionally("network"));
        assert!(!ctx.sockets.allows_unconditionally("x11"));
        assert!(ctx.sockets.allows_unconditionally("wayland"));
        assert_eq!(ctx.filesystem_mode("~/.themes"), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn alsa_only_with_sound_access() {
        assert!(!wants_alsa(SOCKET_WAYLAND | SOCKET_FALLBACK_X11, DEVICE_DRI, false));
        assert!(wants_alsa(SOCKET_WAYLAND | SOCKET_PULSEAUDIO, DEVICE_DRI, false));
        assert!(wants_alsa(SOCKET_WAYLAND, DEVICE_ALL, false));
        assert!(wants_alsa(0, 0, true));
        let fs = |v: &[(&str, FsMode)]| v.iter().map(|(f, m)| (f.to_string(), *m)).collect::<Vec<_>>();
        assert!(fs_may_reach_sound_server(&fs(&[(
            "xdg-run/pipewire-0",
            FsMode::ReadOnly
        )])));
        assert!(fs_may_reach_sound_server(&fs(&[("host", FsMode::ReadWrite)])));
        assert!(!fs_may_reach_sound_server(&fs(&[("xdg-run/pipewire-0", FsMode::None)])));
        assert!(!fs_may_reach_sound_server(&fs(&[
            ("xdg-download", FsMode::ReadWrite),
            ("xdg-runner", FsMode::ReadOnly)
        ])));
    }

    #[test]
    fn store_bind_never_follows_links() {
        let d = std::env::temp_dir().join(format!("flatnix-sb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        std::os::unix::fs::symlink("/etc", d.join("link")).unwrap();
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        let mut bw = Bwrap::new(true);
        let all = BTreeSet::new();
        add_store_bind(&mut bw, &format!("{}/real", d), &all);
        add_store_bind(&mut bw, &format!("{}/link", d), &all);
        add_store_bind(&mut bw, &format!("{}/link/passwd", d), &all);
        add_store_bind(&mut bw, &format!("{}/missing", d), &all);
        let s = bw.render_dry().join(" ");
        assert!(s.contains(&format!("--ro-bind {}/real {}/real", d, d)), "{}", s);
        assert!(!s.contains("link"), "{}", s);
        assert!(!s.contains("missing"), "{}", s);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn extra_args_only_for_own_programs() {
        let mut p =
            Profile::from_json(include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json")).unwrap();
        let own = p.command.binaries.values().next().unwrap().clone();
        let args = || vec![OsString::from("--new-window"), OsString::from("x")];
        assert_eq!(with_extra_args(&p, &own, args()), args());
        p.command.extra_args = vec!["--no-sandbox".into()];
        assert_eq!(
            with_extra_args(&p, &own, args()),
            vec![
                OsString::from("--no-sandbox"),
                OsString::from("--new-window"),
                OsString::from("x")
            ]
        );
        // another program of the closure (a shell, a helper) is left alone
        assert_eq!(with_extra_args(&p, &p.fhs.bin_sh.clone(), args()), args());
    }

    #[test]
    fn wrapper_only_for_own_programs() {
        let mut p =
            Profile::from_json(include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json")).unwrap();
        let own = p.command.binaries.values().next().unwrap().clone();
        let wrap = "/nix/store/00000000000000000000000000000000-zypak/bin/flatnix-zypak-launch".to_string();
        let args = || vec![OsString::from("--new-window")];
        let mut closure: BTreeSet<String> = BTreeSet::new();
        // no wrapper: unchanged
        assert_eq!(
            with_wrapper(&p, own.clone(), args(), &closure).unwrap(),
            (own.clone(), args())
        );
        p.command.wrapper = vec![wrap.clone()];
        // a wrapper outside the closure is refused
        assert!(with_wrapper(&p, own.clone(), args(), &closure).is_err());
        closure.insert(util::store_root(&wrap).unwrap());
        assert_eq!(
            with_wrapper(&p, own.clone(), args(), &closure).unwrap(),
            (wrap.clone(), vec![OsString::from(&own), OsString::from("--new-window")])
        );
        // another program of the closure is left alone
        let sh = p.fhs.bin_sh.clone();
        assert_eq!(with_wrapper(&p, sh.clone(), args(), &closure).unwrap(), (sh, args()));
    }

    #[test]
    fn file_uris() {
        assert_eq!(file_uri_to_path(b"///a/b%20c").unwrap(), b"/a/b c");
        assert_eq!(file_uri_to_path(b"//localhost/a").unwrap(), b"/a");
        assert_eq!(file_uri_to_path(b"/a/%E9.txt").unwrap(), b"/a/\xe9.txt");
        assert!(file_uri_to_path(b"//host/a").is_none());
        assert!(file_uri_to_path(b"/a%2Fb").is_none());
        assert!(file_uri_to_path(b"a").is_none());
    }
}
