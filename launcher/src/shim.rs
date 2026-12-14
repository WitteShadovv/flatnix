// SPDX-License-Identifier: GPL-3.0-or-later
//
// The `flatpak` shim (docs/roadmap-v2.md section 0, docs/architecture.md
// 6.15): a program named `flatpak` in front of the real one.
//
// xdg-desktop-portal's Background and DynamicLauncher portals write Exec
// lines of the form `flatpak run [--command=CMD] <appId> [args...]`
// (`rewrite_commandline`, xdg-desktop-portal src/xdp-app-info-flatpak.c),
// and whatever runs them later (the session, systemd-xdg-autostart-
// generator, the portal's own Launch) resolves the bare word `flatpak`
// through PATH. For an app id of an installed flatnix app the shim execs
// flatnix-run with that app's profile; every other invocation goes to the
// real flatpak with its argv unchanged.
//
// Trust: the app id is the only thing that selects a profile, and it is
// looked up in store-backed indexes named by the shim's own configuration
// (a store file baked into the wrapper). A profile whose realpath is not in
// the store is refused; nothing is ever read from a writable directory.
// Everything after the app id is the sandboxed command's argv, after
// flatnix-run's `--`, so the Exec line's arguments can choose neither
// another app, another profile nor a host program; `--command` must name a
// program in the app's closure (flatnix-run's command acceptance rule).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

use serde::Deserialize;

use crate::context;
use crate::keyfile::KeyFile;
use crate::profile::Profile;
use crate::util;

/// Refused: an option or profile the shim will not run (flatnix-run's code).
pub const EXIT_REFUSED: i32 = 125;
/// No program to run: no real flatpak for a non-flatnix invocation.
pub const EXIT_NOT_FOUND: i32 = 127;

const MAX_INDEX_SIZE: u64 = 16 * 1024 * 1024;
const MAX_INFO_SIZE: u64 = 1024 * 1024;

// ---------------------------------------------------------------------------
// configuration

/// The shim's configuration (a store file; modules/flatpak-shim.nix).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    pub schema_version: u32,
    /// Absolute path of flatnix-run (the launcher the app wrappers use).
    pub flatnix_run: String,
    /// The real flatpak. `null`: search PATH for one that is not a flatnix
    /// shim (none found: `ps`/`kill` are answered natively, the rest exits
    /// 127).
    #[serde(default)]
    pub real_flatpak: Option<String>,
    /// App indexes, in order (the first that has the app id decides).
    /// Missing files are skipped; an index that is not store-backed is
    /// ignored with a warning.
    pub indexes: Vec<String>,
    /// The Nix store (`builtins.storeDir`).
    #[serde(default = "default_store")]
    pub store_dir: String,
    /// `dispatch`: flatnix app ids go to flatnix-run. `yield`: if a real
    /// flatpak is found, every invocation goes to it unchanged (the shim is
    /// inert; standalone Home Manager's default next to a host Flatpak).
    #[serde(default = "default_host_flatpak")]
    pub host_flatpak: String,
    /// Directories searched after PATH for a real flatpak when
    /// `realFlatpak` is `null`.
    #[serde(default = "default_fallback_dirs")]
    pub fallback_dirs: Vec<String>,
}

fn default_store() -> String {
    "/nix/store".into()
}

fn default_host_flatpak() -> String {
    "dispatch".into()
}

/// Where a host's flatpak usually is when it is not in PATH (the system
/// profile of a NixOS host, a distribution's directories).
pub const FALLBACK_DIRS: &[&str] = &["/run/current-system/sw/bin", "/usr/local/bin", "/usr/bin", "/bin"];

fn default_fallback_dirs() -> Vec<String> {
    FALLBACK_DIRS.iter().map(|d| d.to_string()).collect()
}

impl Config {
    pub fn load(path: &str) -> Result<Config, String> {
        let data = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {}", path, e))?;
        let c: Config = serde_json::from_str(&data).map_err(|e| format!("{}: invalid configuration: {}", path, e))?;
        if c.schema_version != 1 {
            return Err(format!("{}: unsupported schemaVersion {}", path, c.schema_version));
        }
        if !c.flatnix_run.starts_with('/') {
            return Err(format!("{}: flatnixRun must be absolute", path));
        }
        if c.real_flatpak.as_deref().is_some_and(|r| !r.starts_with('/')) {
            return Err(format!("{}: realFlatpak must be absolute", path));
        }
        if !c.store_dir.starts_with('/') || c.store_dir.len() < 2 {
            return Err(format!("{}: storeDir must be absolute", path));
        }
        if c.indexes.iter().chain(&c.fallback_dirs).any(|i| !i.starts_with('/')) {
            return Err(format!("{}: indexes and fallbackDirs must be absolute", path));
        }
        match c.host_flatpak.as_str() {
            "dispatch" | "yield" => {}
            s => return Err(format!("{}: invalid hostFlatpak {:?}", path, s)),
        }
        Ok(c)
    }

    /// Whether `path` (already resolved) is inside the store.
    pub fn in_store(&self, real: &str) -> bool {
        let store = self.store_dir.trim_end_matches('/');
        real.len() > store.len() + 1
            && real.starts_with(store)
            && real.as_bytes()[store.len()] == b'/'
            && !real.contains("/../")
    }
}

// ---------------------------------------------------------------------------
// command line

/// What an invocation asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Invocation {
    /// `run` with a well-formed app ref.
    Run(RunRequest),
    /// `ps [options]`
    Ps(Vec<OsString>),
    /// `kill [options] <instance|app>`
    Kill(Vec<OsString>),
    /// Anything else (other subcommands, `run` without a valid app ref,
    /// global options the shim does not know): the real flatpak's business.
    Other,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RunRequest {
    /// The options between `run` and the app ref, verbatim. Only parsed
    /// (and restricted) when the app id is a flatnix app.
    pub options: Vec<OsString>,
    pub app_id: String,
    /// `<id>/<arch>/<branch>`: the arch and branch parts, if given.
    pub ref_arch: Option<String>,
    pub ref_branch: Option<String>,
    /// Everything after the app ref: the application's own arguments.
    pub args: Vec<OsString>,
}

fn is_global_flag(a: &OsStr) -> bool {
    let b = a.as_bytes();
    b == b"--verbose" || b == b"--ostree-verbose" || (b.len() >= 2 && b[0] == b'-' && b[1..].iter().all(|c| *c == b'v'))
}

/// Split an argv (without argv[0]) into what it asks for. Like flatpak
/// (`flatpak_builtin_run`), the first argument after `run` that does not
/// start with `-` is the app ref; everything after it belongs to the app,
/// whatever it looks like.
pub fn classify(argv: &[OsString]) -> Invocation {
    let mut i = 0;
    while i < argv.len() && is_global_flag(&argv[i]) {
        i += 1;
    }
    let Some(cmd) = argv.get(i) else {
        return Invocation::Other;
    };
    let rest = &argv[i + 1..];
    match cmd.as_bytes() {
        b"ps" => return Invocation::Ps(rest.to_vec()),
        b"kill" => return Invocation::Kill(rest.to_vec()),
        b"run" => {}
        _ => return Invocation::Other,
    }
    let Some(pos) = rest.iter().position(|a| !a.as_bytes().starts_with(b"-")) else {
        return Invocation::Other;
    };
    let Some(app_ref) = rest[pos].to_str() else {
        return Invocation::Other;
    };
    let parts: Vec<&str> = app_ref.split('/').collect();
    if parts.len() > 3 || !context::is_valid_app_id(parts[0]) {
        return Invocation::Other;
    }
    let part = |n: usize| parts.get(n).filter(|s| !s.is_empty()).map(|s| s.to_string());
    Invocation::Run(RunRequest {
        options: rest[..pos].to_vec(),
        app_id: parts[0].to_string(),
        ref_arch: part(1),
        ref_branch: part(2),
        args: rest[pos + 1..].to_vec(),
    })
}

/// The `run` options honoured for a flatnix app.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RunOptions {
    pub command: Option<String>,
    pub file_forwarding: bool,
}

/// `--command` must be a program name or an absolute path without `.`/`..`
/// components; flatnix-run then requires it to be in the app's closure.
pub fn check_command(c: &str) -> Result<(), String> {
    if c.is_empty() || c.len() > 4096 || c.contains(['\0', '\n']) {
        return Err(format!("invalid --command {:?}", c));
    }
    if c.starts_with('-') {
        return Err(format!("--command {:?} looks like an option", c));
    }
    if c.contains('/') {
        if !c.starts_with('/') {
            return Err(format!("--command {:?} must be a program name or an absolute path", c));
        }
        if c.split('/').any(|p| p == "." || p == "..") {
            return Err(format!("--command {:?} has a . or .. component", c));
        }
    }
    Ok(())
}

/// Parse the options of `run` for a flatnix app. Only options with an exact
/// flatnix meaning are accepted; everything else is refused rather than
/// dropped (dropping `--sandbox` or `--nofilesystem=` would widen the
/// sandbox, dropping `--filesystem=` would surprise the caller):
///
/// * `--command=CMD`, `--file-forwarding`;
/// * `--arch=ARCH` (and the arch of `APP/ARCH/BRANCH`) only if it is the
///   arch the app was built for;
/// * `--branch=BRANCH`, `--user`, `--system`, `--installation=NAME`,
///   `-v`, `--verbose`, `--ostree-verbose`: accepted and ignored. flatnix has
///   exactly one build of an app, from the system or user configuration
///   that installed it, so they select nothing;
/// * `--no-a11y-bus`, `--a11y-bus`, `--no-documents-portal`: only when the
///   profile already says the same (a no-op), else refused.
pub fn parse_run_options(req: &RunRequest, profile: &Profile) -> Result<RunOptions, String> {
    let mut o = RunOptions::default();
    let arch = &profile.flatpak_info.arch;
    if let Some(a) = &req.ref_arch {
        if a != arch {
            return Err(format!("{} is built for {} only, not {}", req.app_id, arch, a));
        }
    }
    for raw in &req.options {
        let a = raw
            .to_str()
            .ok_or_else(|| format!("option {:?} is not valid UTF-8", raw))?;
        match a {
            "--" => {}
            "--file-forwarding" => o.file_forwarding = true,
            "--user" | "-u" | "--system" | "--verbose" | "--ostree-verbose" => {}
            "--no-a11y-bus" if !profile.options.a11y_bus => {}
            "--a11y-bus" if profile.options.a11y_bus => {}
            "--no-documents-portal" if !profile.options.document_portal => {}
            "--command" | "--arch" | "--branch" | "--installation" => {
                return Err(format!("{} needs a value ({}=VALUE)", a, a));
            }
            _ if is_global_flag(raw) => {}
            _ => {
                if let Some(c) = a.strip_prefix("--command=") {
                    if o.command.is_some() {
                        return Err("--command is given more than once".into());
                    }
                    check_command(c)?;
                    o.command = Some(c.to_string());
                } else if let Some(v) = a.strip_prefix("--arch=") {
                    if v != arch {
                        return Err(format!("{} is built for {} only, not {}", req.app_id, arch, v));
                    }
                } else if a.starts_with("--branch=") || a.starts_with("--installation=") {
                } else {
                    return Err(format!(
                        "option {} is not supported for flatnix app {} (flatnix cannot honour it, and ignoring it could widen the sandbox)",
                        a, req.app_id
                    ));
                }
            }
        }
    }
    Ok(o)
}

/// flatnix-run's argv (without argv[0]). The profile is the only sandbox
/// input; the app's arguments come after `--` and the command, so they are
/// never options of flatnix-run. Without `--command`, the app's arguments go
/// to `command.default` (Flatpak: to the app's `command`); with neither,
/// flatnix-run runs `command.default` itself.
pub fn flatnix_run_argv(profile_path: &str, opts: &RunOptions, args: &[OsString], profile: &Profile) -> Vec<OsString> {
    let mut v: Vec<OsString> = vec!["--profile".into(), profile_path.into()];
    if opts.file_forwarding {
        v.push("--file-forwarding".into());
    }
    v.push("--".into());
    match &opts.command {
        Some(c) => v.push(c.into()),
        None if args.is_empty() => {}
        None => v.extend(profile.command.default.iter().map(OsString::from)),
    }
    v.extend(args.iter().cloned());
    v
}

// ---------------------------------------------------------------------------
// app index

/// An app index (modules/flatpak-shim-index.py): app id -> profile, for
/// every user (`apps`) and per user name (`users`). `null` marks an app id
/// that more than one package provides: refused, never guessed.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Index {
    pub schema_version: u32,
    #[serde(default)]
    pub apps: BTreeMap<String, Option<String>>,
    #[serde(default)]
    pub users: BTreeMap<String, BTreeMap<String, Option<String>>>,
}

#[derive(Debug)]
pub enum Lookup {
    /// A flatnix app: the profile's realpath and the profile.
    Found(String, Box<Profile>),
    /// Not a flatnix app (for this user).
    NotFlatnix,
    /// A flatnix app id that must not run (and must not fall through to the
    /// real flatpak either).
    Refused(String),
}

/// Read an index if it is store-backed (`None`: absent or ignored).
fn load_index(cfg: &Config, path: &str, warn: &mut dyn FnMut(String)) -> Option<Index> {
    util::lstat(path)?;
    let Some(real) = util::realpath(path) else {
        warn(format!("app index {} does not resolve; ignored", path));
        return None;
    };
    if !cfg.in_store(&real) {
        warn(format!(
            "app index {} is not in {} ({}); ignored",
            path, cfg.store_dir, real
        ));
        return None;
    }
    let size_ok = std::fs::metadata(&real).map(|m| m.is_file() && m.len() <= MAX_INDEX_SIZE);
    if !matches!(size_ok, Ok(true)) {
        warn(format!(
            "app index {} is not a regular file of at most 16 MiB; ignored",
            path
        ));
        return None;
    }
    let data = match std::fs::read_to_string(&real) {
        Ok(d) => d,
        Err(e) => {
            warn(format!("cannot read app index {}: {}; ignored", path, e));
            return None;
        }
    };
    match serde_json::from_str::<Index>(&data) {
        Ok(i) if i.schema_version == 1 => Some(i),
        Ok(i) => {
            warn(format!(
                "app index {}: unsupported schemaVersion {}; ignored",
                path, i.schema_version
            ));
            None
        }
        Err(e) => {
            warn(format!("app index {} is invalid: {}; ignored", path, e));
            None
        }
    }
}

/// Look up `app_id` for `user`: in each index in order, the user's own
/// section first, then `apps`. The profile must resolve into the store, be
/// a regular file, parse, carry the same app id, and not be a cli sandbox.
pub fn lookup(cfg: &Config, app_id: &str, user: Option<&str>, warn: &mut dyn FnMut(String)) -> Lookup {
    if !context::is_valid_app_id(app_id) {
        return Lookup::NotFlatnix;
    }
    for path in &cfg.indexes {
        let Some(idx) = load_index(cfg, path, warn) else {
            continue;
        };
        let entry = user
            .and_then(|u| idx.users.get(u))
            .and_then(|s| s.get(app_id))
            .or_else(|| idx.apps.get(app_id));
        let Some(entry) = entry else {
            continue;
        };
        let Some(p) = entry else {
            return Lookup::Refused(format!(
                "{} is provided by more than one installed package ({}); refusing to choose",
                app_id, path
            ));
        };
        return check_profile(cfg, app_id, p);
    }
    Lookup::NotFlatnix
}

fn check_profile(cfg: &Config, app_id: &str, p: &str) -> Lookup {
    let Some(real) = util::realpath(p) else {
        return Lookup::Refused(format!("the profile of {} ({}) does not exist", app_id, p));
    };
    if !cfg.in_store(&real) || !util::is_regular(&real) {
        return Lookup::Refused(format!(
            "the profile of {} ({} -> {}) is not a file in {}",
            app_id, p, real, cfg.store_dir
        ));
    }
    let prof = match Profile::load(&real) {
        Ok(pr) => pr,
        Err(e) => return Lookup::Refused(e),
    };
    if prof.app_id != app_id {
        return Lookup::Refused(format!("the profile {} is for {}, not {}", real, prof.app_id, app_id));
    }
    if prof.cli.is_some() {
        return Lookup::Refused(format!("{} is a command-line sandbox, not an app", app_id));
    }
    Lookup::Found(real, Box::new(prof))
}

/// The name of the calling user (getpwuid of the real uid).
pub fn user_name() -> Option<String> {
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut buf = vec![0u8; 16384];
    // SAFETY: zeroed passwd is a valid out-parameter.
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: buffers are valid for the given sizes; res is checked below.
    let r = unsafe { libc::getpwuid_r(uid, &mut pw, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut res) };
    if r != 0 || res.is_null() || pw.pw_name.is_null() {
        return None;
    }
    // SAFETY: pw_name points into buf, NUL-terminated.
    let name = unsafe { std::ffi::CStr::from_ptr(pw.pw_name) };
    name.to_str().ok().map(str::to_string)
}

// ---------------------------------------------------------------------------
// the real flatpak

/// Whether the program at `canonical` is a flatnix shim (its package has
/// `share/flatnix-shim/config.json`).
pub fn is_shim(canonical: &str) -> bool {
    let bin = util::dirname(canonical);
    util::exists(&format!("{}/../share/flatnix-shim/config.json", bin))
}

fn executable(path: &str) -> bool {
    util::is_regular(path)
        && match std::ffi::CString::new(path) {
            // SAFETY: valid C string.
            Ok(c) => unsafe { libc::access(c.as_ptr(), libc::X_OK) == 0 },
            Err(_) => false,
        }
}

/// The real flatpak: the configured one, else the first `flatpak` in PATH
/// (then `fallbackDirs`) that is not a flatnix shim and not this program.
pub fn real_flatpak(cfg: &Config, path_env: Option<&OsStr>, self_exe: Option<&str>) -> Option<String> {
    if let Some(r) = &cfg.real_flatpak {
        return Some(r.clone());
    }
    let path = path_env.and_then(|p| p.to_str()).unwrap_or("");
    let dirs = path
        .split(':')
        .filter(|d| d.starts_with('/'))
        .chain(cfg.fallback_dirs.iter().map(String::as_str));
    for d in dirs {
        let c = format!("{}/flatpak", d.trim_end_matches('/'));
        if !executable(&c) {
            continue;
        }
        let Some(real) = util::realpath(&c) else {
            continue;
        };
        if Some(real.as_str()) == self_exe || is_shim(&real) {
            continue;
        }
        return Some(c);
    }
    None
}

// ---------------------------------------------------------------------------
// ps / kill without a real flatpak (Flatpak's instance directories,
// docs/architecture.md 6.1)

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceInfo {
    pub id: String,
    pub pid: Option<i32>,
    pub child_pid: i32,
    pub app: String,
    pub arch: String,
    pub branch: String,
    pub runtime: String,
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks for existence.
    pid > 0 && (unsafe { libc::kill(pid, 0) } == 0 || util::errno() == libc::EPERM)
}

fn read_small(path: &str, max: u64) -> Option<String> {
    let m = std::fs::symlink_metadata(path).ok()?;
    if !m.is_file() || m.len() > max {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// The running flatnix instances under `<runtime_dir>/.flatpak` (an
/// instance is flatnix's if its `info` has `[Instance] flatnix-version`).
pub fn list_instances(runtime_dir: &str) -> Vec<InstanceInfo> {
    let base = format!("{}/.flatpak", runtime_dir);
    let Ok(rd) = std::fs::read_dir(&base) else {
        return vec![];
    };
    let mut v = vec![];
    for e in rd.flatten() {
        let Some(id) = e.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let dir = format!("{}/{}", base, id);
        let Some(info) = read_small(&format!("{}/info", dir), MAX_INFO_SIZE) else {
            continue;
        };
        let kf = KeyFile::parse(&info);
        if kf.get_string("Instance", "flatnix-version").is_none()
            || kf.get_string("Instance", "instance-id").as_deref() != Some(id.as_str())
        {
            continue;
        }
        let Some(app) = kf.get_string("Application", "name") else {
            continue;
        };
        let bi = read_small(&format!("{}/bwrapinfo.json", dir), MAX_INFO_SIZE)
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
        let Some(child_pid) = bi
            .as_ref()
            .and_then(|b| b.get("child-pid"))
            .and_then(|p| p.as_i64())
            .and_then(|p| i32::try_from(p).ok())
        else {
            continue;
        };
        if !alive(child_pid) {
            continue;
        }
        let pid = read_small(&format!("{}/pid", dir), 64).and_then(|s| s.trim().parse::<i32>().ok());
        v.push(InstanceInfo {
            id,
            pid,
            child_pid,
            app,
            arch: kf.get_string("Instance", "arch").unwrap_or_default(),
            branch: kf.get_string("Instance", "branch").unwrap_or_default(),
            runtime: kf.get_string("Application", "runtime").unwrap_or_default(),
        });
    }
    v.sort_by_key(|i| i.id.parse::<u64>().unwrap_or(u64::MAX));
    v
}

/// The columns `flatpak ps` knows that the shim can answer.
const PS_COLUMNS: &[&str] = &[
    "instance",
    "pid",
    "child-pid",
    "application",
    "arch",
    "branch",
    "runtime",
];

/// `flatpak ps [--columns=FIELD,...]`: one tab-separated line per instance.
pub fn ps(args: &[OsString], runtime_dir: &str, header: bool) -> Result<String, String> {
    let mut cols: Vec<String> = ["instance", "pid", "application", "runtime"].map(String::from).to_vec();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].to_str().ok_or("invalid argument")?;
        let spec = if let Some(s) = a.strip_prefix("--columns=") {
            Some(s.to_string())
        } else if a == "--columns" {
            i += 1;
            Some(
                args.get(i)
                    .and_then(|s| s.to_str())
                    .ok_or("--columns needs a value")?
                    .to_string(),
            )
        } else if is_global_flag(&args[i]) {
            None
        } else {
            return Err(format!("ps: unsupported argument {} (no real flatpak installed)", a));
        };
        if let Some(s) = spec {
            cols = s.split(',').filter(|c| !c.is_empty()).map(str::to_string).collect();
            if let Some(bad) = cols.iter().find(|c| !PS_COLUMNS.contains(&c.as_str())) {
                return Err(format!("ps: unknown column {} (known: {})", bad, PS_COLUMNS.join(",")));
            }
        }
        i += 1;
    }
    let mut out = String::new();
    if header {
        out.push_str(&cols.join("\t"));
        out.push('\n');
    }
    for inst in list_instances(runtime_dir) {
        let row: Vec<String> = cols
            .iter()
            .map(|c| match c.as_str() {
                "instance" => inst.id.clone(),
                "pid" => inst.pid.map(|p| p.to_string()).unwrap_or_default(),
                "child-pid" => inst.child_pid.to_string(),
                "application" => inst.app.clone(),
                "arch" => inst.arch.clone(),
                "branch" => inst.branch.clone(),
                _ => inst.runtime.clone(),
            })
            .collect();
        out.push_str(&row.join("\t"));
        out.push('\n');
    }
    Ok(out)
}

/// Whether `child_pid` really is the sandbox of instance `id`: its root
/// carries a `/.flatpak-info` with that instance id and app. An instance
/// directory is the user's to write (a forged one could name any of the
/// user's processes); the sandbox's root is not.
pub fn verify_child(child_pid: i32, id: &str, app: &str) -> bool {
    let Some(info) = read_small(&format!("/proc/{}/root/.flatpak-info", child_pid), MAX_INFO_SIZE) else {
        return false;
    };
    let kf = KeyFile::parse(&info);
    kf.get_string("Instance", "instance-id").as_deref() == Some(id)
        && kf.get_string("Application", "name").as_deref() == Some(app)
}

/// `flatpak kill <instance|app>`: SIGKILL the sandbox of every matching
/// running flatnix instance (Flatpak kills the child pid the same way).
/// Returns the instance ids that were killed.
pub fn kill(args: &[OsString], runtime_dir: &str) -> Result<Vec<String>, String> {
    let mut target: Option<String> = None;
    for a in args {
        if is_global_flag(a) {
            continue;
        }
        let s = a.to_str().ok_or("invalid argument")?;
        if s.starts_with('-') {
            return Err(format!("kill: unsupported option {} (no real flatpak installed)", s));
        }
        if target.is_some() {
            return Err("kill: too many arguments".into());
        }
        target = Some(s.to_string());
    }
    let target = target.ok_or("kill: must specify the app to kill")?;
    let matches: Vec<InstanceInfo> = list_instances(runtime_dir)
        .into_iter()
        .filter(|i| i.app == target || i.id == target)
        .collect();
    if matches.is_empty() {
        return Err(format!("{} is not running", target));
    }
    let mut killed = vec![];
    for inst in matches {
        if !verify_child(inst.child_pid, &inst.id, &inst.app) {
            crate::warn(&format!(
                "instance {}: pid {} is not that instance's sandbox; not killed",
                inst.id, inst.child_pid
            ));
            continue;
        }
        for _ in 0..5 {
            // SAFETY: plain kill(2) of a verified pid.
            unsafe { libc::kill(inst.child_pid, libc::SIGKILL) };
            std::thread::sleep(std::time::Duration::from_millis(100));
            if !alive(inst.child_pid) || !verify_child(inst.child_pid, &inst.id, &inst.app) {
                break;
            }
        }
        killed.push(inst.id);
    }
    if killed.is_empty() {
        return Err(format!("{}: no instance could be verified", target));
    }
    Ok(killed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    fn profile() -> Profile {
        Profile::load(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/examples/org.gnome.TextEditor.profile.json"
        ))
        .unwrap()
    }

    fn run(a: &[&str]) -> RunRequest {
        match classify(&os(a)) {
            Invocation::Run(r) => r,
            other => panic!("not a run: {:?}", other),
        }
    }

    struct Tmp(std::path::PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-shim-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(std::fs::canonicalize(&d).unwrap())
    }

    #[test]
    fn portal_autostart_line() {
        // Background.RequestBackground (quote_escape = FALSE)
        let r = run(&["run", "--command=myapp", "org.example.App", "--background"]);
        assert_eq!(r.app_id, "org.example.App");
        assert_eq!(r.options, os(&["--command=myapp"]));
        assert_eq!(r.args, os(&["--background"]));
        let o = parse_run_options(&r, &profile()).unwrap();
        assert_eq!(o.command.as_deref(), Some("myapp"));
        assert_eq!(
            flatnix_run_argv("/p.json", &o, &r.args, &profile()),
            os(&["--profile", "/p.json", "--", "myapp", "--background"])
        );
    }

    #[test]
    fn dynamic_launcher_and_desktop_lines() {
        // Flatpak's own exports: --branch/--arch, the ref form, @@ markers
        let p = profile();
        let arch = p.flatpak_info.arch.clone();
        let refs = format!("org.example.App/{}/stable", arch);
        let br = "--branch=stable".to_string();
        let ar = format!("--arch={}", arch);
        let r = run(&["run", &br, &ar, "--file-forwarding", &refs, "@@", "a b", "@@"]);
        assert_eq!(r.ref_arch.as_deref(), Some(arch.as_str()));
        let o = parse_run_options(&r, &p).unwrap();
        assert!(o.file_forwarding);
        let mut want = os(&["--profile", "/p.json", "--file-forwarding", "--"]);
        want.extend(p.command.default.iter().map(OsString::from));
        want.extend(os(&["@@", "a b", "@@"]));
        assert_eq!(flatnix_run_argv("/p.json", &o, &r.args, &p), want);
        // no args, no --command: flatnix-run runs command.default itself
        let r = run(&["run", "org.example.App"]);
        let o = parse_run_options(&r, &p).unwrap();
        assert_eq!(
            flatnix_run_argv("/p.json", &o, &r.args, &p),
            os(&["--profile", "/p.json", "--"])
        );
    }

    #[test]
    fn app_args_are_never_options() {
        // everything after the app id belongs to the app, also look-alikes
        // of shim and flatnix-run options and @@ markers
        let r = run(&[
            "run",
            "org.example.App",
            "--sandbox",
            "--command=/bin/sh",
            "--profile=/tmp/evil.json",
            "--",
            "org.other.App",
            "@@",
        ]);
        assert!(r.options.is_empty());
        let o = parse_run_options(&r, &profile()).unwrap();
        assert!(o.command.is_none() && !o.file_forwarding);
        let v = flatnix_run_argv("/p.json", &o, &r.args, &profile());
        let dd = v.iter().position(|a| a == "--").unwrap();
        assert_eq!(&v[..dd], &os(&["--profile", "/p.json"])[..]);
        assert!(v[dd + 1..].ends_with(&os(&[
            "--sandbox",
            "--command=/bin/sh",
            "--profile=/tmp/evil.json",
            "--",
            "org.other.App",
            "@@"
        ])));
    }

    #[test]
    fn refuses_what_it_cannot_honour() {
        let p = profile();
        for opt in [
            "--sandbox",
            "--filesystem=home",
            "--nofilesystem=home",
            "--devel",
            "-d",
            "--socket=x11",
            "--env=LD_PRELOAD=/x.so",
            "--cwd=/",
            "--runtime=org.x.Platform",
            "--app-path=/tmp",
            "--usr-fd=3",
            "--parent-pid=1",
            "--no-session-bus",
            "--die-with-parent",
            "--clear-env",
            "--unknown",
            "--command",
            "--arch=i386x",
        ] {
            let r = run(&["run", opt, "org.example.App"]);
            assert!(parse_run_options(&r, &p).is_err(), "{} accepted", opt);
        }
        // the trivially mappable --no-* only when the profile agrees
        let r = run(&["run", "--no-a11y-bus", "org.example.App"]);
        assert_eq!(parse_run_options(&r, &p).is_ok(), !p.options.a11y_bus);
        let r = run(&["run", "--no-documents-portal", "org.example.App"]);
        assert_eq!(parse_run_options(&r, &p).is_ok(), !p.options.document_portal);
        // a foreign arch in the ref
        let r = run(&["run", "org.example.App/notanarch/stable"]);
        assert!(parse_run_options(&r, &p).is_err());
        // --command twice
        let r = run(&["run", "--command=a", "--command=b", "org.example.App"]);
        assert!(parse_run_options(&r, &p).is_err());
        // accepted no-ops
        let r = run(&[
            "run",
            "-v",
            "--user",
            "--system",
            "--installation=x",
            "--branch=beta",
            "--",
            "org.example.App",
        ]);
        assert_eq!(parse_run_options(&r, &p).unwrap(), RunOptions::default());
    }

    #[test]
    fn command_checks() {
        for ok in ["app", "/nix/store/x-app/bin/app", ".app-wrapped"] {
            assert!(check_command(ok).is_ok(), "{}", ok);
        }
        for bad in [
            "",
            "-x",
            "--profile=/x",
            "bin/app",
            "../../bin/sh",
            "/nix/store/x-app/../../../bin/sh",
            "/nix/store/x-app/./bin/sh",
            "a\nb",
        ] {
            assert!(check_command(bad).is_err(), "{:?}", bad);
        }
        let r = run(&["run", "--command=../../../bin/sh", "org.example.App"]);
        assert!(parse_run_options(&r, &profile()).is_err());
    }

    #[test]
    fn app_id_must_be_an_app_id() {
        for a in [
            &["run", "../../etc/passwd"][..],
            &["run", "/nix/store/x/bin/sh"],
            &["run", "org.example"],
            &["run", "org..example.App"],
            &["run", "org.example.App/x86_64/stable/extra"],
            &["run", "--command=x"],
            &["run"],
        ] {
            assert_eq!(classify(&os(a)), Invocation::Other, "{:?}", a);
        }
        // the first non-option is the app, as in flatpak: a separate
        // `--command X` makes X the app ref
        assert_eq!(
            run(&["run", "--command", "org.x.Cmd", "org.example.App"]).app_id,
            "org.x.Cmd"
        );
    }

    #[test]
    fn other_subcommands() {
        assert_eq!(classify(&os(&["ps"])), Invocation::Ps(vec![]));
        assert_eq!(
            classify(&os(&["-v", "kill", "org.example.App"])),
            Invocation::Kill(os(&["org.example.App"]))
        );
        assert_eq!(
            classify(&os(&["install", "flathub", "org.example.App"])),
            Invocation::Other
        );
        assert_eq!(classify(&os(&["--user", "run", "org.example.App"])), Invocation::Other);
        assert_eq!(classify(&os(&[])), Invocation::Other);
        assert_eq!(run(&["--verbose", "run", "org.example.App"]).app_id, "org.example.App");
    }

    fn cfg(store: &str, indexes: Vec<String>) -> Config {
        Config {
            schema_version: 1,
            flatnix_run: "/x/flatnix-run".into(),
            real_flatpak: None,
            indexes,
            store_dir: store.into(),
            host_flatpak: "dispatch".into(),
            fallback_dirs: vec![],
        }
    }

    /// A fake store with the example profile under app id `id`.
    fn store_with_profile(t: &Tmp, id: &str) -> String {
        let store = t.0.join("store");
        let pkg = store.join("0000000000000000000000000000000a-app/share/flatnix");
        std::fs::create_dir_all(&pkg).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../docs/examples/org.gnome.TextEditor.profile.json"
            ))
            .unwrap(),
        )
        .unwrap();
        v["appId"] = serde_json::json!(id);
        let p = pkg.join(format!("{}.profile.json", id));
        std::fs::write(&p, v.to_string()).unwrap();
        p.to_str().unwrap().to_string()
    }

    fn write_index(path: &std::path::Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    #[test]
    fn lookup_is_store_backed() {
        let t = tmp("lookup");
        let store = t.0.join("store").to_str().unwrap().to_string();
        let prof = store_with_profile(&t, "org.example.App");
        let idx = t.0.join("store/0000000000000000000000000000000b-index/apps.json");
        write_index(
            &idx,
            &format!(
                r#"{{"schemaVersion":1,"apps":{{"org.example.App":"{p}","org.example.Dup":null}},"users":{{"bob":{{"org.example.Bob":"{p}"}}}}}}"#,
                p = prof
            ),
        );
        // /etc-style symlink to the store index
        let etc = t.0.join("etc-apps.json");
        std::os::unix::fs::symlink(&idx, &etc).unwrap();
        let c = cfg(&store, vec![etc.to_str().unwrap().into()]);
        let mut warns = vec![];
        let mut w = |m: String| warns.push(m);
        assert!(matches!(lookup(&c, "org.example.App", None, &mut w), Lookup::Found(..)));
        assert!(matches!(
            lookup(&c, "org.example.Other", None, &mut w),
            Lookup::NotFlatnix
        ));
        // a duplicate app id is refused, never guessed or passed through
        assert!(matches!(
            lookup(&c, "org.example.Dup", None, &mut w),
            Lookup::Refused(_)
        ));
        // per-user sections only for that user (and the app id must match
        // the profile's)
        assert!(matches!(
            lookup(&c, "org.example.Bob", Some("alice"), &mut w),
            Lookup::NotFlatnix
        ));
        assert!(matches!(
            lookup(&c, "org.example.Bob", Some("bob"), &mut w),
            Lookup::Refused(_)
        ));
        // invalid ids never reach the index
        assert!(matches!(lookup(&c, "../x", None, &mut w), Lookup::NotFlatnix));

        // an index outside the store is ignored (with a warning)
        let writable = t.0.join("home-apps.json");
        write_index(
            &writable,
            &format!(r#"{{"schemaVersion":1,"apps":{{"org.example.App":"{}"}}}}"#, prof),
        );
        let c2 = cfg(&store, vec![writable.to_str().unwrap().into()]);
        let mut warns2 = vec![];
        assert!(matches!(
            lookup(&c2, "org.example.App", None, &mut |m| warns2.push(m)),
            Lookup::NotFlatnix
        ));
        assert!(warns2.iter().any(|m| m.contains("not in")), "{:?}", warns2);

        // a store index naming a profile outside the store (or a store
        // symlink leading out of it) is refused
        let outside = t.0.join("planted.profile.json");
        std::fs::copy(&prof, &outside).unwrap();
        let link = t.0.join("store/0000000000000000000000000000000c-link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        for p in [outside.to_str().unwrap(), link.to_str().unwrap()] {
            let idx3 = t.0.join("store/0000000000000000000000000000000d-index/apps.json");
            write_index(
                &idx3,
                &format!(r#"{{"schemaVersion":1,"apps":{{"org.example.App":"{}"}}}}"#, p),
            );
            let c3 = cfg(&store, vec![idx3.to_str().unwrap().into()]);
            match lookup(&c3, "org.example.App", None, &mut |_| {}) {
                Lookup::Refused(m) => assert!(m.contains("is not a file in"), "{}", m),
                other => panic!("{} accepted: {:?}", p, other),
            }
        }
        // a profile of another app id under this id is refused
        let other = store_with_profile(&t, "org.example.Other");
        let idx4 = t.0.join("store/0000000000000000000000000000000e-index/apps.json");
        write_index(
            &idx4,
            &format!(r#"{{"schemaVersion":1,"apps":{{"org.example.App":"{}"}}}}"#, other),
        );
        let c4 = cfg(&store, vec![idx4.to_str().unwrap().into()]);
        assert!(matches!(
            lookup(&c4, "org.example.App", None, &mut |_| {}),
            Lookup::Refused(_)
        ));
        // missing indexes are skipped; the next one decides
        let c5 = cfg(
            &store,
            vec!["/nonexistent/apps.json".into(), etc.to_str().unwrap().into()],
        );
        assert!(matches!(
            lookup(&c5, "org.example.App", None, &mut |_| {}),
            Lookup::Found(..)
        ));
    }

    #[test]
    fn store_prefix() {
        let c = cfg("/nix/store", vec![]);
        assert!(c.in_store("/nix/store/abc-x/share/flatnix/a.json"));
        assert!(!c.in_store("/nix/store"));
        assert!(!c.in_store("/nix/storex/a"));
        assert!(!c.in_store("/home/u/.nix-profile/share/flatnix/a.json"));
        assert!(!c.in_store("/nix/store/../../etc/passwd"));
    }

    #[test]
    fn real_flatpak_skips_shims() {
        let t = tmp("real");
        let mk = |dir: &str, shim: bool| {
            let bin = t.0.join(dir).join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let f = bin.join("flatpak");
            std::fs::write(&f, "#!/bin/sh\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
            if shim {
                let s = t.0.join(dir).join("share/flatnix-shim");
                std::fs::create_dir_all(&s).unwrap();
                std::fs::write(s.join("config.json"), "{}").unwrap();
            }
            bin.to_str().unwrap().to_string()
        };
        let a = mk("a", true);
        let b = mk("b", false);
        let c = cfg("/nix/store", vec![]);
        let path = OsString::from(format!("relative:{}:{}", a, b));
        assert_eq!(real_flatpak(&c, Some(&path), None), Some(format!("{}/flatpak", b)));
        // this program itself is skipped too
        let selfp = format!("{}/flatpak", b);
        let only = OsString::from(b.clone());
        let found = real_flatpak(&c, Some(&only), Some(&selfp));
        assert_ne!(found, Some(selfp));
        let mut c2 = c.clone();
        c2.real_flatpak = Some("/opt/flatpak".into());
        assert_eq!(real_flatpak(&c2, Some(&path), None).as_deref(), Some("/opt/flatpak"));
    }

    #[test]
    fn native_ps_and_kill() {
        let t = tmp("ps");
        let rt = t.0.to_str().unwrap();
        // a live process that is not a sandbox
        let mut child = std::process::Command::new("sleep").arg("30").spawn();
        let Ok(ref mut child) = child else {
            return; // no sleep(1) in this build environment
        };
        let pid = child.id() as i32;
        let inst = |id: &str, app: &str, flatnix: bool| {
            let d = t.0.join(".flatpak").join(id);
            std::fs::create_dir_all(&d).unwrap();
            let mut info = format!("[Application]\nname={}\nruntime=runtime/x/x86_64/1\n\n[Instance]\ninstance-id={}\narch=x86_64\nbranch=stable\n", app, id);
            if flatnix {
                info.push_str("flatnix-version=0.1.0\n");
            }
            std::fs::write(d.join("info"), info).unwrap();
            std::fs::write(d.join("bwrapinfo.json"), format!("{{\"child-pid\": {}}}", pid)).unwrap();
            std::fs::write(d.join("pid"), format!("{}\n", pid)).unwrap();
        };
        inst("17", "org.example.App", true);
        inst("18", "org.example.Real", false);
        inst("19", "org.example.Dead", true);
        std::fs::write(t.0.join(".flatpak/19/bwrapinfo.json"), "{\"child-pid\": 2147483000}").unwrap();
        let out = ps(&os(&["--columns=instance,application,child-pid"]), rt, false).unwrap();
        assert_eq!(out, format!("17\torg.example.App\t{}\n", pid));
        assert!(ps(&os(&["--columns=instance,bogus"]), rt, false).is_err());
        // a forged instance naming a non-sandbox process is not killed
        assert!(kill(&os(&["org.example.App"]), rt).is_err());
        assert!(alive(pid));
        assert!(kill(&os(&["org.example.Nope"]), rt).is_err());
        assert!(kill(&os(&[]), rt).is_err());
        let _ = child.kill();
        let _ = child.wait();
    }
}
