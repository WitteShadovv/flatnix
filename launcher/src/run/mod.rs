// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
// flatnix-run: assemble and exec the bwrap sandbox for one profile, in the
// order of Flatpak's flatpak_run_app() (common/flatpak-run.c,
// Copyright © 2014-2019 Red Hat, Inc) as adapted by
// docs/architecture.md 6.3 (sections A-P below).

pub mod bwrap;
pub mod cli;
pub mod env;
pub mod exports;
pub mod host;
pub mod instance;
pub mod portal;
pub mod proxy;
pub mod sockets;
pub mod supervise;
pub mod wayland;
pub mod x11;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CString, OsStr, OsString};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use crate::context::*;
use crate::keyfile::KeyFile;
use crate::profile::Profile;
use crate::util::{self, Error, Result};

use self::bwrap::{Bwrap, FdSource};
use self::exports::{ExportError, Exports};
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
    home: String,
    /// `$XDG_RUNTIME_DIR` as given.
    runtime_dir: String,
    /// realpath of it (Flatpak's flatpak_get_real_xdg_runtime_dir).
    real_rt: String,
    config_home: String,
    cache_home: String,
    data_home: String,
}

fn getpw(uid: u32) -> (String, String, String) {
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
        .unwrap_or(pw_home);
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
    Ok((resolved.clone(), with_extra_args(p, &resolved, args)))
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

fn read_store_closure(p: &Profile) -> Result<BTreeSet<String>> {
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
    for (what, path) in [("fhs.binSh", &p.fhs.bin_sh), ("fhs.usrBinEnv", &p.fhs.usr_bin_env)] {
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
    let src_real = util::realpath(src).unwrap_or_else(|| util::canonicalize_filename(src));
    for g in [".flatpak", ".flatpak-helper", ".dbus-proxy", ".flatnix"] {
        let gp = format!("{}/{}", h.real_rt, g);
        if util::has_path_prefix(&src_real, &gp) || util::has_path_prefix(&gp, &src_real) {
            return Err(Error::usage(format!("extraBinds: source {} is forbidden", src)));
        }
    }
    Ok(())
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
    let home_real = util::realpath(&h.home).unwrap_or_else(|| h.home.clone());
    // opened once: the checks and bwrap's mount see the same directory
    let root_fd = cli::open_root(&project.root).map_err(Error::usage)?;
    let refused = cli::refuse_root(&project.root, &home_real, &h.real_rt)
        .or_else(|| cli::refuse_shared_root(&root_fd, &project.root));
    if let Some(why) = refused {
        let hint = if project.root == home_real && !c.project.root_markers.is_empty() {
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
    if let Some(n) = &project.notice {
        eprintln!("flatnix-run: {}", n);
    }
    let home_rel = cli::private_home_rel(&c.name, c.home.per_project, &project.root);
    let home = format!("{}/{}", h.home.trim_end_matches('/'), home_rel);
    // fail closed: a path the user wants read-only that cannot be protected
    // refuses the launch
    let mounts = cli::project_read_only(&project.root, &c.project.read_only, &c.project.read_only_if_present)
        .map_err(Error::usage)?;
    if let Some(n) = cli::unprotected_below(&project.root, &c.project.read_only_if_present) {
        eprintln!("flatnix-run: {}", n);
    }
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
        terminfo,
        terminfo_dir,
    })
}

pub struct Launch {
    pub argv: Vec<Vec<u8>>,
    pub inherit: Vec<OwnedFd>,
    pub noinherit: Vec<OwnedFd>,
    pub pid_file: Option<String>,
}

/// Output of a dry run.
pub struct DryRun {
    pub bwrap: Vec<String>,
    pub proxy: Option<Vec<String>>,
    pub env: BTreeMap<String, String>,
}

pub enum Outcome {
    Exec(Launch),
    Printed(DryRun),
}

/// Build everything. In dry runs nothing is created on the host.
pub fn prepare(opts: &Options) -> Result<Outcome> {
    let dry = opts.print.is_some();
    let profile = Profile::load(&opts.profile).map_err(Error::usage)?;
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
    if cli_cfg.is_none() && opts.project.is_some() {
        return Err(Error::usage("--project is only accepted for cli profiles"));
    }
    let h = host_info()?;
    // [+] cli mode (docs/cli-sandbox.md): project root (C1), private home.
    let cli_st = match &cli_cfg {
        Some(c) => Some(prepare_cli(c, opts, &h)?),
        None => None,
    };
    let is_cli = cli_st.is_some();
    // [+] Runtime overrides (docs/roadmap-v2.md section 5), merged like
    // `flatpak override` (admin, then user; global, then app) when the
    // profile enables them. A bad override file aborts the launch. The
    // user directory is masked in every sandbox either way
    // (export_context).
    if profile.options.runtime_overrides {
        let files = crate::overrides::apply(&mut ctx, &app_id, &crate::overrides::default_dirs(&h.data_home), h.uid)
            .map_err(|e| Error::usage(format!("permission overrides: {}", e)))?;
        for f in &files {
            crate::debug(&format!("applied override {}", f));
        }
    }

    // [+] An app ID that only the package claims (no corroborated Flathub
    // match, no explicit appId) must not take over an installed Flatpak's
    // identity: ~/.var/app/<id>, $XDG_RUNTIME_DIR/app/<id> and its portal
    // permission-store entries (escape review D5).
    if profile.match_.source != "flathub" && profile.match_.method != "override" {
        if let Some(dir) = installed_flatpak(&app_id, &flatpak_installations(&h.data_home)) {
            return Err(Error::setup(format!(
                "app ID {} belongs to the Flatpak installed in {}; refusing to share its data \
                 (~/.var/app/{}) and permissions with package {} (match {}/{}). Set \
                 security.flatnix.apps.<name>.appId to use another ID",
                app_id, dir, app_id, profile.match_.package.name, profile.match_.source, profile.match_.method
            )));
        }
    }
    // [+] Restrictions the user made with `flatpak override` (or Flatseal)
    // apply to the same app ID here too; their grants never do.
    let notes = apply_flatpak_overrides(&mut ctx, &flatpak_override_files(&app_id, &h.data_home));
    if !notes.is_empty() {
        crate::warn(&format!(
            "Flatpak overrides for {} restrict: {}",
            app_id,
            notes.join(", ")
        ));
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

    let closure = read_store_closure(&profile)?;
    let (command0, command_args) = resolve_command(&profile, &opts.command, &closure)?;

    let bwrap_path = profile.tools.bwrap.clone();
    let bwrap_st = util::stat(&bwrap_path).ok_or_else(|| Error::setup(format!("bwrap {} not found", bwrap_path)))?;
    let bwrap_unprivileged = bwrap_st.st_mode & libc::S_ISUID == 0;

    let mut session = portal::Session::default();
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

    // [+] Desktop integration (fonts, icons, GPU host closures) only for
    // GUI apps, or for a cli profile that is granted a display or the GPU.
    let gui = !is_cli
        || sockets & (SOCKET_WAYLAND | SOCKET_X11 | SOCKET_FALLBACK_X11) != 0
        || devices & (DEVICE_DRI | DEVICE_ALL) != 0;
    let userns = cli_cfg.as_ref().is_some_and(|c| c.user_namespaces);
    let seccomp_path = format!(
        "{}/{}.bpf",
        profile.seccomp.filters_dir,
        seccomp_filter_name_userns(features, userns)
    );
    let seccomp_fd = util::open_fd(&seccomp_path, libc::O_RDONLY | libc::O_CLOEXEC, 0)
        .map_err(|e| Error::setup(format!("seccomp filter {}: {}", seccomp_path, e)))?;

    let app_id_dir = match &cli_st {
        Some(c) => c.home.clone(),
        None => format!("{}/.var/app/{}", h.home, app_id),
    };
    let base = instance::instances_dir(&h.real_rt);
    let opts_p = &profile.options;

    // ---- environment (architecture.md 6.6) ----
    let mut bw = Bwrap::new(dry);
    let mut passthrough = opts_p.extra_env_passthrough.clone();
    if is_cli {
        passthrough.extend(cli::TERMINAL_ENV.iter().map(|s| s.to_string()));
    }
    bw.env = env::filter_host_env(&env::host_env(), &passthrough, probe.is_some());
    if let Some(la) = bw.env.get("LOCALE_ARCHIVE").cloned() {
        match env::sandbox_locale_archive(&la, util::realpath) {
            Some(r) => {
                bw.env.insert("LOCALE_ARCHIVE".into(), r);
            }
            None => {
                bw.env.remove("LOCALE_ARCHIVE");
            }
        }
    }
    // 2. Flatpak defaults (adapted)
    let inherited_path = match (&cli_cfg, std::env::var("PATH")) {
        (Some(c), Ok(p)) if c.inherit_path => cli::inherited_path(&p),
        _ => Vec::new(),
    };
    let mut sandbox_path = profile.command.path.clone();
    sandbox_path.extend(inherited_path.iter().cloned());
    bw.set_env("PATH", &sandbox_path.join(":"));
    let mut xcd = profile.command.xdg_config_dirs.clone();
    xcd.push("/etc/xdg".into());
    bw.set_env("XDG_CONFIG_DIRS", &xcd.join(":"));
    let user_profiles = user_profile_icon_dirs(&h);
    let mut xdd = profile.command.xdg_data_dirs.clone();
    xdd.push("/run/host/user-share".into());
    for (i, _) in user_profiles.iter().enumerate() {
        xdd.push(format!("/run/host/profile-share/{}", i));
    }
    xdd.push("/run/host/share".into());
    bw.set_env("XDG_DATA_DIRS", &xdd.join(":"));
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

    // Data dir (flatpak_ensure_data_dir).
    let app_dir_fd = if dry {
        None
    } else if let Some(c) = &cli_st {
        // [+] The private home: created below the real home without
        // following a symlink in any component (~/.var/cli/<name>[/...]).
        let home_fd = util::open_fd(&h.home, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
            .map_err(|e| Error::setup(format!("{}: {}", h.home, e)))?;
        let fd = mkdir_open_beneath(home_fd.as_raw_fd(), &c.home_rel, 0o700)
            .map_err(|e| Error::setup(format!("{}: {}", c.home, e)))?;
        for sub in [".config", ".local/share", ".cache", ".local/state"] {
            mkdir_open_beneath(fd.as_raw_fd(), sub, 0o700)
                .map_err(|e| Error::setup(format!("{}/{}: {}", c.home, sub, e)))?;
        }
        // Only the launcher creates it; the GUI path below binds /var/*.
        drop(fd);
        None
    } else {
        util::mkdir_p(&app_id_dir, 0o755).map_err(|e| Error::setup(format!("{}: {}", app_id_dir, e)))?;
        let fd = util::open_fd(&app_id_dir, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
            .map_err(|e| Error::setup(format!("{}: {}", app_id_dir, e)))?;
        for sub in [
            "data",
            "cache",
            "cache/fontconfig",
            "cache/tmp",
            "config",
            ".local/state",
        ] {
            mkdir_open_beneath(fd.as_raw_fd(), sub, 0o755)
                .map_err(|e| Error::setup(format!("{}/{}: {}", app_id_dir, sub, e)))?;
        }
        Some(fd)
    };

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
    if let Ok(la) = std::env::var("LOCALE_ARCHIVE") {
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
    let whole_store = cli_cfg.as_ref().is_some_and(|c| c.nix_store == "all");
    if whole_store {
        // [+] cli nixStore = "all" (I5 exception, docs/cli-sandbox.md 5.8)
        bw.add(&["--ro-bind", "/nix/store", "/nix/store"]);
    } else {
        for p in &binds {
            add_store_bind(&mut bw, p, &binds);
        }
    }
    crate::debug(&format!("store binds: {} paths", binds.len()));
    bw.add(&["--symlink", &profile.fhs.bin_sh, "/bin/sh"]);
    bw.add(&["--symlink", &profile.fhs.usr_bin_env, "/usr/bin/env"]);

    // ---- B: flatpak_run_setup_base_argv ----
    if bwrap_unprivileged {
        if userns {
            // [+] cli allowUserNamespaces (I4 exception, docs/cli-sandbox.md 5.10)
            bw.add(&["--unshare-user"]);
        } else {
            bw.add(&["--unshare-user", "--disable-userns"]);
        }
    }
    let run_dir = format!("/run/user/{}", h.uid);
    bw.add(&["--proc", "/proc", "--unshare-pid"]);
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
    bw.add_data("group", group.as_bytes(), "/etc/group");
    bw.add_data("pkcs11-conf", PKCS11_CONF.as_bytes(), "/etc/pkcs11/pkcs11.conf");
    if util::exists("/etc/machine-id") {
        bw.add(&["--ro-bind", "/etc/machine-id", "/etc/machine-id"]);
    } else if util::exists("/var/lib/dbus/machine-id") {
        bw.add(&["--ro-bind", "/var/lib/dbus/machine-id", "/etc/machine-id"]);
    }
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
        bw.add_fd_arg("--bind-fd", &role, fd, Some(dst));
    }
    // tzdata
    let tz = host_timezone();
    if let Some(tzdir) = host_tzdir() {
        bw.add(&["--ro-bind", &tzdir, "/usr/share/zoneinfo"]);
        bw.add(&["--symlink", &format!("../usr/share/zoneinfo/{}", tz), "/etc/localtime"]);
        bw.add(&["--symlink", "../usr/share/zoneinfo", "/etc/zoneinfo"]);
    }
    bw.add_data("timezone", format!("{}\n", tz).as_bytes(), "/etc/timezone");
    bw.add_fd_arg("--seccomp", "seccomp", FdSource::Owned(seccomp_fd), None);
    // monitor
    match portal::request_session(&mut session) {
        Some(sd) => {
            if let Some(mp) = &sd.monitor_path {
                bw.add(&["--ro-bind", mp, "/run/host/monitor"]);
                for f in ["resolv.conf", "host.conf", "hosts", "gai.conf"] {
                    bw.add(&["--symlink", &format!("/run/host/monitor/{}", f), &format!("/etc/{}", f)]);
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
                if util::exists(f) {
                    bw.add(&["--ro-bind", f, f]);
                }
            }
        }
    }

    // ---- D: flatpak_run_add_app_info_args ----
    let inst = if dry { None } else { Some(instance::allocate(&base)?) };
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

    let mut kf = KeyFile::new();
    kf.set_string("Application", "name", &app_id);
    kf.set_string("Application", "runtime", &profile.flatpak_info.runtime);
    kf.set_string("Instance", "instance-id", &instance_id);
    kf.set_string("Instance", "instance-path", &app_id_dir);
    kf.set_string("Instance", "branch", &profile.flatpak_info.branch);
    kf.set_string("Instance", "arch", &profile.flatpak_info.arch);
    kf.set_string("Instance", "flatpak-version", &profile.flatpak_info.flatpak_version);
    let session_bus = cli_cfg.as_ref().map_or(true, |c| c.session_bus);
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
        let mut environ = Vec::new();
        for (k, v) in std::env::vars_os() {
            use std::os::unix::ffi::OsStrExt;
            environ.extend_from_slice(k.as_bytes());
            environ.push(b'=');
            environ.extend_from_slice(v.as_bytes());
            environ.push(0);
        }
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
    if let Some(l) = owned_inst_lock {
        bw.add_noinherit(l);
    }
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

    // ---- G: document portal ----
    let mut doc_portal_available = false;
    if opts_p.document_portal {
        if let Some(mp) = portal::documents_mount_point(&mut session) {
            bw.add(&["--bind", &format!("{}/by-app/{}", mp, app_id), "/run/flatpak/doc"]);
            bw.add_runtime_dir_member("doc");
            doc_portal_available = true;
        }
    }

    // ---- H: flatpak_run_add_environment_args ----
    if shares & SHARED_IPC == 0 {
        bw.add(&["--unshare-ipc"]);
    }
    if shares & SHARED_NETWORK == 0 {
        bw.add(&["--unshare-net"]);
    }
    let per_app_dev_shm = |bw: &mut Bwrap, dest: &str| -> Result<()> {
        let p = match &per_app {
            Some(pa) => instance::ensure_per_app_dev_shm(pa, &app_id)?,
            None => "{per-app-dev-shm}".to_string(),
        };
        bw.add(&["--bind", &p, dest]);
        Ok(())
    };
    if devices & DEVICE_ALL != 0 {
        bw.add(&["--dev-bind", "/dev", "/dev"]);
        if util::lstat("/dev/shm")
            .map(|s| util::is_type(&s, libc::S_IFDIR))
            .unwrap_or(false)
        {
            if devices & DEVICE_SHM != 0 {
            } else if features & FEATURE_PER_APP_DEV_SHM != 0 {
                per_app_dev_shm(&mut bw, "/dev/shm")?;
            } else {
                bw.add(&["--tmpfs", "/dev/shm"]);
            }
        } else if util::readlink("/dev/shm").as_deref() == Some("/run/shm") {
            if devices & DEVICE_SHM != 0 && util::is_dir("/run/shm") {
                bw.add(&["--bind", "/run/shm", "/run/shm"]);
            } else if features & FEATURE_PER_APP_DEV_SHM != 0 {
                per_app_dev_shm(&mut bw, "/run/shm")?;
            } else {
                bw.add(&["--dir", "/run/shm"]);
            }
        }
    } else {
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
        } else if features & FEATURE_PER_APP_DEV_SHM != 0 {
            per_app_dev_shm(&mut bw, "/dev/shm")?;
        }
    }

    // exports (flatpak_context_get_exports_full)
    let guard: Vec<String> = [".flatpak", ".flatpak-helper", ".dbus-proxy", ".flatnix"]
        .iter()
        .flat_map(|g| [format!("{}/{}", h.real_rt, g), format!("{}/{}", h.runtime_dir, g)])
        .collect();
    let mut ex = Exports::new(guard);
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let (xdg_dirs_conf, home_access) = export_context(&ctx, &mut ex, &h, &special, &app_id_dir, is_cli, !dry);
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
    }
    // [+] Granted paths that are symlinks into the store (Home Manager's
    // dotfiles): Flatpak exports the target; flatnix binds the target's store
    // closure read-only (never the whole store) and recreates the link.
    let mut extra_store: BTreeSet<String> = BTreeSet::new();
    for root in &ex.store_roots {
        extra_store.extend(hc.closure_of(root).into_iter().filter(|p| !binds.contains(p)));
    }
    let all_store: BTreeSet<String> = binds.union(&extra_store).cloned().collect();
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
            let dest = util::build_filename(&h.home, persist);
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
            // flatpak_bwrap_add_bind_arg: realpath of the destination's parent
            let parent = util::dirname(&dest);
            let dest_real = match util::realpath(&parent) {
                Some(r) => util::build_filename(&r, &util::basename(&dest)),
                None if dry => dest.clone(),
                None => {
                    crate::warn(&format!(
                        "Unable to resolve bind mount destination parent directory {}, skipping mount",
                        parent
                    ));
                    continue;
                }
            };
            bw.add_fd_arg("--bind-fd", &format!("persist:{}", persist), src, Some(&dest_real));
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
            add_bind_arg(&mut bw, opt, &xdg_path, &in_app);
        }
    }
    let config_sub = if is_cli { ".config" } else { "config" };
    if home_access {
        let src = format!("{}/user-dirs.dirs", h.config_home);
        if util::exists(&src) {
            add_bind_arg(
                &mut bw,
                "--ro-bind",
                &src,
                &format!("{}/{}/user-dirs.dirs", app_id_dir, config_sub),
            );
        }
    } else if !xdg_dirs_conf.is_empty() {
        bw.add_data(
            "user-dirs",
            xdg_dirs_conf.as_bytes(),
            &format!("{}/{}/user-dirs.dirs", app_id_dir, config_sub),
        );
    }

    // sockets
    wayland::add_wayland_args(
        &mut bw,
        &h.real_rt,
        &app_id,
        &instance_id,
        sockets & SOCKET_WAYLAND != 0,
        sockets & SOCKET_INHERIT_WAYLAND_SOCKET != 0,
        &opts_p.wayland_security_context,
    )
    .map_err(Error::setup)?;
    let hd = sockets::HostDirs {
        home: &h.home,
        config_home: &h.config_home,
        runtime_dir: &h.real_rt,
        uid: h.uid,
    };
    sockets::add_socket_args_environment(&mut bw, shares, sockets, &hd, profile.tools.gpgconf.as_deref());

    // buses
    let log = std::env::var("FLATNIX_LOG_DBUS").unwrap_or_default();
    let log_bus = |b: &str| log.split(',').any(|x| x.trim() == b);
    let mut px = proxy::ProxyArgs::new(dry, &h.real_rt);
    // [+] cli mode: no session bus unless granted (C2)
    if session_bus {
        proxy::add_session_dbus_args(&mut bw, &mut px, sockets, &ctx, &app_id, log_bus("session"))?;
    }
    proxy::add_system_dbus_args(&mut bw, &mut px, sockets, &ctx, log_bus("system"))?;
    if opts_p.a11y_bus && !is_cli {
        let addr = portal::a11y_address(&mut session);
        proxy::add_a11y_dbus_args(&mut bw, &mut px, &ctx, &app_id, addr, log_bus("a11y"))?;
    }

    // systemd scope (before the proxy so it lands in the same cgroup)
    if !dry && opts_p.systemd_scope {
        if portal::in_service_cgroup() {
            crate::debug("already in a .service cgroup; not creating a scope");
        } else if let Err(e) = portal::run_in_transient_unit(h.uid, &app_id, &instance_id) {
            crate::debug(&format!("Failed to run in transient scope: {}", e));
        }
    }

    // proxy
    let mut proxy_dry: Option<Vec<String>> = None;
    if !px.is_empty() {
        let mut pw = Bwrap::new(dry);
        proxy::wrapper_args(&mut pw, &h.real_rt, info_fd3)?;
        let sync = bw.add_sync_fd()?;
        if dry {
            proxy_dry = Some(proxy::render_dry(&pw, &bwrap_path, &profile.tools.xdg_dbus_proxy, &px));
        } else {
            let write = bw.take_sync_write().ok_or_else(|| Error::setup("no sync pipe"))?;
            let _ = sync;
            let read = bw.sync_read_fd().ok_or_else(|| Error::setup("no sync pipe"))?;
            if let Err(e) = proxy::start(pw, &bwrap_path, &profile.tools.xdg_dbus_proxy, &px, write, read) {
                for s in &px.created {
                    let _ = std::fs::remove_file(s);
                }
                return Err(e);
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

    // ---- J: late sockets ----
    sockets::add_socket_args_late(&mut bw, shares, &h.real_rt);

    // ---- K: fonts, icons, GPU ----
    if gui {
        add_font_args(&mut bw, &h);
    }
    if let Some(r) = &sys_icons_real {
        bw.add(&["--ro-bind", r, "/run/host/share/icons"]);
    }
    if gui && util::exists(&user_icons) {
        bw.add(&["--ro-bind", &user_icons, "/run/host/user-share/icons"]);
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
    for b in &profile.permissions.extra_binds {
        let src = expand_bind_path(&b.src, &h, false);
        let dest = expand_bind_path(b.dest.as_deref().unwrap_or(&b.src), &h, true);
        check_extra_bind(&src, &dest, &b.mode, &h, &closure)?;
        if b.create && !dry {
            let _ = util::mkdir_p(&src, 0o755);
        }
        let opt = match (b.mode.as_str(), b.optional) {
            ("ro", false) => "--ro-bind",
            ("ro", true) => "--ro-bind-try",
            ("rw", false) => "--bind",
            ("rw", true) => "--bind-try",
            ("dev", false) => "--dev-bind",
            _ => "--dev-bind-try",
        };
        bw.add(&[opt, &src, &dest]);
    }
    if let Some(pd) = &probe {
        bw.add(&["--ro-bind", pd, pd]);
    }
    // [+] cli mode: read-only project paths, the user's binds, the Nix
    // daemon, the terminal database, and the working directory
    // (docs/cli-sandbox.md 5.3-5.9).
    if let (Some(c), Some(cfg)) = (&cli_st, &cli_cfg) {
        // Bind sources are fds opened below the project root without
        // following a link, so a link swapped in after the check cannot
        // redirect a bind (security review, low finding).
        let root_fd = if dry { None } else { Some(&c.root_fd) };
        for (i, m) in c.mounts.iter().enumerate() {
            match m {
                cli::Mount::At { rel, path, ro } => {
                    let fd = match &root_fd {
                        Some(r) => FdSource::Owned(open_beneath(r.as_raw_fd(), rel, !ro).map_err(|e| {
                            Error::usage(format!("read-only project path {}: {}; refusing to start", path, e))
                        })?),
                        None => FdSource::Dry,
                    };
                    let opt = if *ro { "--ro-bind-fd" } else { "--bind-fd" };
                    bw.add_fd_arg(opt, &format!("project-ro-{}", i), fd, Some(path));
                }
                cli::Mount::EmptyRo { path } => bw.add(&["--tmpfs", path, "--remount-ro", path]),
            }
        }
        for b in &cfg.binds {
            match cli::user_bind(b, &h.home, &c.home, &h.real_rt).map_err(Error::usage)? {
                Some((opt, src, dest)) => {
                    check_extra_bind(&src, &dest, if opt.contains("ro") { "ro" } else { "rw" }, &h, &closure)?;
                    bw.add(&[&opt, &src, &dest]);
                }
                None => crate::debug(&format!("optional bind {} does not exist", b.src)),
            }
        }
        if cfg.nix_daemon {
            let sock_dir = "/nix/var/nix/daemon-socket";
            if util::is_dir(sock_dir) {
                bw.add(&["--ro-bind", sock_dir, sock_dir]);
                bw.set_env("NIX_REMOTE", "daemon");
            } else {
                crate::warn("allowNixDaemon: /nix/var/nix/daemon-socket does not exist");
            }
            if let Some(r) = util::realpath("/etc/nix").filter(|r| util::is_dir(r)) {
                bw.add(&["--ro-bind", &r, "/etc/nix"]);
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

    // ---- N: runtime dir members (on the host, in the shared xdg-run) ----
    if !dry {
        instance::expect_symlink(&format!("{}/flatpak-info", xdg_run), "../../../.flatpak-info");
        for m in &bw.runtime_dir_members.clone() {
            instance::expect_symlink(&format!("{}/{}", xdg_run, m), &format!("../../flatpak/{}", m));
        }
    }

    // ---- O ----
    if opts_p.read_only_root {
        bw.add(&["--remount-ro", "/"]);
    }

    // ---- P ----
    let env_snapshot = bw.env.clone();
    bw.envp_to_args();

    // command + file forwarding (add_rest_args). Arguments are kept as raw
    // bytes: filenames from `@@ %F @@` need not be UTF-8.
    let mut rest: Vec<Vec<u8>> = Vec::new();
    {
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
        return Ok(Outcome::Printed(DryRun {
            bwrap: v,
            proxy: proxy_dry,
            env: env_snapshot,
        }));
    }

    let mut noinherit_extra = Vec::new();
    if let Some(pa) = per_app {
        noinherit_extra.push(pa.lock);
    }
    let fin = bw.finish(&bwrap_path)?;
    let mut argv: Vec<Vec<u8>> = fin.argv.into_iter().map(String::into_bytes).collect();
    argv.push(b"--".to_vec());
    argv.push(command0.into_bytes());
    argv.extend(rest);
    let mut noinherit = fin.noinherit;
    noinherit.extend(noinherit_extra);
    if let Some(fd) = app_dir_fd {
        drop(fd);
    }
    crate::debug(&format!(
        "exec {}",
        argv.iter()
            .map(|a| util::quote(&String::from_utf8_lossy(a)))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    Ok(Outcome::Exec(Launch {
        argv,
        inherit: fin.inherit,
        noinherit,
        pid_file: Some(format!("{}/pid", instance_dir)),
    }))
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

/// `flatpak_bwrap_add_bind_arg`: resolve the destination's parent on the host.
fn add_bind_arg(bw: &mut Bwrap, opt: &str, src: &str, dest: &str) {
    let parent = util::dirname(dest);
    match util::realpath(&parent) {
        Some(r) => {
            let d = util::build_filename(&r, &util::basename(dest));
            bw.add(&[opt, src, &d]);
        }
        None if bw.dry => bw.add(&[opt, src, dest]),
        None => crate::warn(&format!(
            "Unable to resolve bind mount destination parent directory {}, skipping mount",
            parent
        )),
    }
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

/// Other Nix profiles whose `share/icons` are exposed under
/// /run/host/profile-share/<n> (architecture.md 6.3 K). Returned as real
/// paths, and only when those are in the store: `~/.nix-profile` is a
/// user-writable link and must not steer a host directory into sandboxes.
fn user_profile_icon_dirs(h: &Host) -> Vec<String> {
    let mut v = Vec::new();
    for p in [
        format!("/etc/profiles/per-user/{}/share", h.user),
        format!("{}/.nix-profile/share", h.home),
    ] {
        let Some(r) = util::realpath(&p) else { continue };
        if util::store_root(&r).is_none() {
            crate::debug(&format!("{} does not resolve into the store; ignored", p));
            continue;
        }
        if util::is_dir(&format!("{}/icons", r)) && !v.contains(&r) {
            v.push(r);
        }
    }
    v
}

/// Flatpak installation directories: the user's (`$FLATPAK_USER_DIR` or
/// `$XDG_DATA_HOME/flatpak`), the system's (`$FLATPAK_SYSTEM_DIR` or
/// /var/lib/flatpak) and the `Path=` of /etc/flatpak/installations.d/*.conf.
fn flatpak_installations(data_home: &str) -> Vec<String> {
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

/// The first installation in `dirs` that has app `app_id` deployed.
fn installed_flatpak(app_id: &str, dirs: &[String]) -> Option<String> {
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

/// Narrow `ctx` by the override files that exist (Context::restrict_to).
fn apply_flatpak_overrides(ctx: &mut Context, files: &[String]) -> Vec<String> {
    let mut f = ctx.clone();
    let mut any = false;
    for file in files {
        let Ok(data) = std::fs::read_to_string(file) else {
            continue;
        };
        let mut o = Context::new();
        let mut dropped = Vec::new();
        match o.load_metadata(&KeyFile::parse(&data), &mut dropped) {
            Ok(()) => {
                f.merge(&o);
                any = true;
            }
            Err(e) => crate::warn(&format!("ignoring Flatpak override file {}: {}", file, e)),
        }
    }
    if any {
        ctx.restrict_to(&f)
    } else {
        Vec::new()
    }
}

/// [+] Icon themes of a Nix profile's `share` dir (`d`, a real store path):
/// `(name, realpath)` of every `icons/<name>` with an `index.theme` whose
/// realpath is a directory of one package (not hicolor/locolor, where every
/// app installs its icons, and not a directory the profile merged from
/// several packages). Mounted under /run/host/profile-share, so that themes
/// installed with Home Manager or `nix profile` apply in the sandbox without
/// exposing the profile's package list (parity review D1 / probe F1).
fn profile_icon_themes(d: &str) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(format!("{}/icons", d)) else {
        return v;
    };
    let profile_root = util::store_root(d);
    let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    names.sort();
    for name in names {
        if name.starts_with('.') || name == "hicolor" || name == "locolor" {
            continue;
        }
        let Some(real) = util::realpath(&format!("{}/icons/{}", d, name)) else {
            continue;
        };
        let root = util::store_root(&real);
        if root.is_none() || root == profile_root || !util::is_dir(&real) {
            continue;
        }
        if util::is_regular(&format!("{}/index.theme", real)) {
            v.push((name, real));
        }
    }
    v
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
        crate::debug(&format!("store path {} is missing; not bound", p));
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

/// `add_font_path_args`, adapted: NixOS fontconfig via /etc/fonts plus the
/// user font dirs at Flatpak's paths, and a fonts.conf tying them together.
fn add_font_args(bw: &mut Bwrap, h: &Host) {
    let mut xml = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n<fontconfig>\n",
    );
    bw.add(&[
        "--tmpfs",
        "/run/host/fonts-cache",
        "--remount-ro",
        "/run/host/fonts-cache",
    ]);
    let f1 = format!("{}/fonts", h.data_home);
    let f2 = format!("{}/.fonts", h.home);
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    if util::exists(&f1) {
        bw.add(&["--ro-bind", &f1, "/run/host/user-fonts"]);
        xml.push_str(&format!(
            "\t<remap-dir as-path=\"{}\">/run/host/user-fonts</remap-dir>\n",
            esc(&f1)
        ));
    }
    if util::exists(&f2) {
        let dest = if util::exists(&f1) {
            "/run/host/user-fonts-legacy"
        } else {
            "/run/host/user-fonts"
        };
        bw.add(&["--ro-bind", &f2, dest]);
        xml.push_str(&format!("\t<remap-dir as-path=\"{}\">{}</remap-dir>\n", esc(&f2), dest));
    }
    let fc = format!("{}/fontconfig", h.cache_home);
    if util::exists(&fc) {
        bw.add(&["--ro-bind", &fc, "/run/host/user-fonts-cache"]);
    } else {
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

/// `realpath` of the longest existing ancestor of `path`, with the
/// remaining components appended (and `.`/`..` folded lexically). For a path
/// that exists this is its `realpath`.
fn realpath_existing_prefix(path: &str) -> String {
    if let Some(r) = util::realpath(path) {
        return r;
    }
    let c = util::canonicalize_filename(path);
    let mut parent = c.clone();
    let mut rest: Vec<String> = Vec::new();
    while parent != "/" {
        rest.push(util::basename(&parent));
        parent = util::dirname(&parent);
        if let Some(r) = util::realpath(&parent) {
            let mut out = r;
            for x in rest.iter().rev() {
                out = util::build_filename(&out, x);
            }
            return util::canonicalize_filename(&out);
        }
    }
    c
}

/// `flatpak_context_export` + the default dirs of
/// `flatpak_context_get_exports_full`. Returns (xdg_dirs_conf, home_access).
fn export_context(
    ctx: &Context,
    ex: &mut Exports,
    h: &Host,
    special: &BTreeMap<String, String>,
    app_id_dir: &str,
    is_cli: bool,
    do_create: bool,
) -> (String, bool) {
    let mut home_access = false;
    let mut xdg_conf = String::new();
    let log = |mode: FsMode, path: &str, e: &ExportError| {
        let msg = match mode {
            FsMode::None => format!("Not replacing \"{}\" with tmpfs: {}", path, e.msg()),
            _ => format!("Not sharing \"{}\" with sandbox: {}", path, e.msg()),
        };
        match e {
            ExportError::NotFound(_) => crate::debug(&msg),
            _ => crate::warn(&msg),
        }
    };
    // [+] The runtime override dir (docs/roadmap-v2.md section 5) is masked
    // below; a grant of it or of anything inside it would undo the mask
    // (the more specific export wins), so such grants are refused.
    let user_overrides = format!("{}/flatnix/overrides", h.data_home);
    if do_create && util::mkdir_p(&user_overrides, 0o700).is_err() {
        crate::debug(&format!("Unable to create directory {}", user_overrides));
    }
    let overrides_real =
        util::realpath(&user_overrides).unwrap_or_else(|| util::canonicalize_filename(&user_overrides));
    let reaches_overrides = |mode: FsMode, path: &str| {
        if mode == FsMode::None {
            return false;
        }
        // Resolve through the nearest existing ancestor, so that a path
        // which does not exist yet (`:create`) is judged by where it would
        // be created, before anything is created.
        let c = realpath_existing_prefix(path);
        if util::has_path_prefix(&c, &overrides_real) {
            crate::warn(&format!(
                "Not sharing \"{}\" with sandbox: the permission override directory {} is never exported",
                path, user_overrides
            ));
            return true;
        }
        false
    };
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
        if SPECIAL_FILESYSTEMS.contains(&fs.as_str()) {
            continue;
        }
        if fs.starts_with("xdg-") {
            let Some((prefix, rest)) = xdg_user_dir_prefix(fs) else {
                crate::warn(&format!("Unsupported xdg dir {}", fs));
                continue;
            };
            let (path, config_key): (Option<String>, Option<&str>) = match prefix {
                "xdg-desktop" => (special.get("XDG_DESKTOP_DIR").cloned(), Some("XDG_DESKTOP_DIR")),
                "xdg-documents" => (special.get("XDG_DOCUMENTS_DIR").cloned(), Some("XDG_DOCUMENTS_DIR")),
                "xdg-download" => (special.get("XDG_DOWNLOAD_DIR").cloned(), Some("XDG_DOWNLOAD_DIR")),
                "xdg-music" => (special.get("XDG_MUSIC_DIR").cloned(), Some("XDG_MUSIC_DIR")),
                "xdg-pictures" => (special.get("XDG_PICTURES_DIR").cloned(), Some("XDG_PICTURES_DIR")),
                "xdg-public-share" => (special.get("XDG_PUBLICSHARE_DIR").cloned(), Some("XDG_PUBLICSHARE_DIR")),
                "xdg-templates" => (special.get("XDG_TEMPLATES_DIR").cloned(), Some("XDG_TEMPLATES_DIR")),
                "xdg-videos" => (special.get("XDG_VIDEOS_DIR").cloned(), Some("XDG_VIDEOS_DIR")),
                "xdg-data" => (Some(h.data_home.clone()), None),
                "xdg-cache" => (Some(h.cache_home.clone()), None),
                "xdg-config" => (Some(h.config_home.clone()), None),
                "xdg-run" => (Some(h.real_rt.clone()), None),
                _ => (None, None),
            };
            let Some(path) = path else { continue };
            if util::canonicalize_filename(&path) == util::canonicalize_filename(&h.home) {
                crate::debug(&format!("Xdg dir {} is $HOME (i.e. disabled), ignoring", fs));
                continue;
            }
            let subpath = util::build_filename(&path, rest);
            if reaches_overrides(mode, &subpath) {
                continue;
            }
            if mode == FsMode::Create && do_create && util::mkdir_p(&subpath, 0o755).is_err() {
                crate::debug(&format!("Unable to create directory {}", subpath));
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
            if mode == FsMode::Create && do_create && util::mkdir_p(&path, 0o755).is_err() {
                crate::debug(&format!("Unable to create directory {}", path));
            }
            if let Err(e) = ex.add_path_expose_or_hide(mode, &path) {
                log(mode, &path, &e);
            }
        } else if fs.starts_with('/') {
            if reaches_overrides(mode, fs) {
                continue;
            }
            if mode == FsMode::Create && do_create && util::mkdir_p(fs, 0o755).is_err() {
                crate::debug(&format!("Unable to create directory {}", fs));
            }
            if let Err(e) = ex.add_path_expose_or_hide(mode, fs) {
                log(mode, fs, &e);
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
    if let Err(e) = ex.add_path_tmpfs(always) {
        log(FsMode::None, always, &e);
    }
    if ex.path_is_visible(if_visible) {
        if let Err(e) = ex.add_path_tmpfs(if_visible) {
            log(FsMode::None, if_visible, &e);
        }
    }
    if !do_create && !util::exists(app_id_dir) {
        // dry run: the real launch creates it before exporting
        ex.add_path_assumed(FsMode::ReadWrite, app_id_dir);
    } else if let Err(e) = ex.add_path_expose(FsMode::ReadWrite, app_id_dir) {
        log(FsMode::ReadWrite, app_id_dir, &e);
    }
    // include_default_dirs
    let user_flatpak = std::env::var("FLATPAK_USER_DIR").unwrap_or_else(|_| format!("{}/flatpak", h.data_home));
    if let Err(e) = ex.add_path_tmpfs(&user_flatpak) {
        log(FsMode::None, &user_flatpak, &e);
    }
    // [+] Hide the runtime override dir as Flatpak hides its own user dir,
    // else an app with home/xdg-data could grant itself (or, via `global`,
    // every app) more on the next launch. Always, not only when the profile
    // enables runtime overrides: a file planted while they are off would
    // apply once they are turned on. Created above so the tmpfs applies.
    // Only when an export makes it visible: a tmpfs on a hidden path would
    // add the path to an otherwise empty (tmpfs) $HOME.
    if ex.path_is_visible(&user_overrides) {
        if let Err(e) = ex.add_path_tmpfs(&user_overrides) {
            log(FsMode::None, &user_overrides, &e);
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
        let notes = apply_flatpak_overrides(&mut ctx, &files);
        assert_eq!(notes.len(), 2, "{:?}", notes);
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
    fn file_uris() {
        assert_eq!(file_uri_to_path(b"///a/b%20c").unwrap(), b"/a/b c");
        assert_eq!(file_uri_to_path(b"//localhost/a").unwrap(), b"/a");
        assert_eq!(file_uri_to_path(b"/a/%E9.txt").unwrap(), b"/a/\xe9.txt");
        assert!(file_uri_to_path(b"//host/a").is_none());
        assert!(file_uri_to_path(b"/a%2Fb").is_none());
        assert!(file_uri_to_path(b"a").is_none());
    }
}
