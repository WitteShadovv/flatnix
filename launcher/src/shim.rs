// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The `flatpak` shim (docs/roadmap-v2.md section 0, docs/architecture.md
//! 6.15): a program named `flatpak` in front of the real one.
//!
//! xdg-desktop-portal's Background and DynamicLauncher portals write Exec
//! lines of the form `flatpak run [--command=CMD] <appId> [args...]`
//! (`rewrite_commandline`, xdg-desktop-portal src/xdp-app-info-flatpak.c),
//! and whatever runs them later (the session, systemd-xdg-autostart-
//! generator, the portal's own Launch) resolves the bare word `flatpak`
//! through PATH. For an app id of an installed flatnix app the shim execs
//! flatnix-run with that app's profile; every other invocation goes to the
//! real flatpak with its argv unchanged.
//!
//! Trust: the app id is the only thing that selects a profile, and it is
//! looked up in store-backed indexes named by the shim's own configuration
//! (a store file baked into the wrapper). A profile whose realpath is not in
//! the store is refused; no index or profile is ever read from a writable
//! directory. Everything after the app id is the sandboxed command's argv,
//! after flatnix-run's `--`; `--command` must name a program in the app's
//! closure (flatnix-run's command acceptance rule).
//!
//! Defence in depth, the shim takes from a portal-written line only what
//! the entry it belongs to says: `--file-forwarding` is refused for flatnix
//! apps (no portal writes it); when the process was started from a desktop
//! entry (`launch_origins`) whose `X-Flatpak` or `X-XDP-Autostart` names an
//! app, the requested app id must be that one; without such a signal, a
//! line of the portals' form (`run --command=…`) runs only if it is the
//! line of an entry the portals wrote for the requested app
//! (`check_portal_line`), however the launcher split it into words.
//! Desktop entries are read exactly as GLib reads them
//! (`KeyFile::parse_strict`, `gshell::parse_argv`).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

use serde::Deserialize;

use crate::context;
use crate::deferred;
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
    /// Lists of the apps that a launcher sandboxes at their first start, in
    /// order (deferred.rs), under the same rules.
    #[serde(default)]
    pub deferred: Vec<String>,
    /// nix-instantiate, which evaluates where their sandboxes are. Needed
    /// with `deferred`.
    #[serde(default)]
    pub nix_instantiate: String,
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
        c.deferred().check().map_err(|e| format!("{}: {}", path, e))?;
        match c.host_flatpak.as_str() {
            "dispatch" | "yield" => {}
            s => return Err(format!("{}: invalid hostFlatpak {:?}", path, s)),
        }
        Ok(c)
    }

    /// Where the apps that a launcher sandboxes at their first start are.
    pub fn deferred(&self) -> deferred::Source<'_> {
        deferred::Source {
            lists: &self.deferred,
            store_dir: &self.store_dir,
            nix_instantiate: &self.nix_instantiate,
        }
    }

    /// Whether `path` (already resolved) is inside the store.
    pub fn in_store(&self, real: &str) -> bool {
        in_store_dir(&self.store_dir, real)
    }
}

/// Whether `real` (already resolved) is inside the store `store_dir`.
pub fn in_store_dir(store_dir: &str, real: &str) -> bool {
    let store = store_dir.trim_end_matches('/');
    real.len() > store.len() + 1
        && real.starts_with(store)
        && real.as_bytes()[store.len()] == b'/'
        && !real.contains("/../")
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
    /// `list [options]` (inspect.rs)
    List(Vec<OsString>),
    /// `info [options] <app> [<branch>]` (inspect.rs)
    Info(Vec<OsString>),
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

pub(crate) fn is_global_flag(a: &OsStr) -> bool {
    let b = a.as_bytes();
    b == b"--verbose" || b == b"--ostree-verbose" || (b.len() >= 2 && b[0] == b'-' && b[1..].iter().all(|c| *c == b'v'))
}

/// Split an argv (without `argv[0]`) into what it asks for. Like flatpak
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
        b"list" => return Invocation::List(rest.to_vec()),
        b"info" => return Invocation::Info(rest.to_vec()),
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
/// * `--command=CMD`;
/// * `--arch=ARCH` (and the arch of `APP/ARCH/BRANCH`) only if it is the
///   arch the app was built for;
/// * `--branch=BRANCH`, `--user`, `--system`, `--installation=NAME`,
///   `-v`, `--verbose`, `--ostree-verbose`: accepted and ignored. flatnix has
///   exactly one build of an app, from the system or user configuration
///   that installed it, so they select nothing;
/// * `--no-a11y-bus`, `--a11y-bus`, `--no-documents-portal`: only when the
///   profile already says the same (a no-op), else refused.
///
/// `--file-forwarding` is refused: no portal writes it, and flatnix's own
/// desktop entries forward files through flatnix-run (see the top of this
/// file).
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
            "--file-forwarding" => {
                return Err(format!(
                    "--file-forwarding is refused for flatnix app {} (no portal writes it, use the app's own \
                     desktop entry to open files)",
                    req.app_id
                ));
            }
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

/// flatnix-run's argv (without `argv[0]`). The profile is the only sandbox
/// input; the app's arguments come after `--` and the command, so they are
/// never options of flatnix-run. Without `--command`, the app's arguments go
/// to `command.default` (Flatpak: to the app's `command`); with neither,
/// flatnix-run runs `command.default` itself.
pub fn flatnix_run_argv(profile_path: &str, opts: &RunOptions, args: &[OsString], profile: &Profile) -> Vec<OsString> {
    let mut v: Vec<OsString> = vec!["--profile".into(), profile_path.into(), "--".into()];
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

/// Read the file `path` (`what` in messages) if it is store-backed
/// (`None`: absent or ignored).
pub(crate) fn read_store_file(store_dir: &str, what: &str, path: &str, warn: &mut dyn FnMut(String)) -> Option<String> {
    util::lstat(path)?;
    let Some(real) = util::realpath(path) else {
        warn(format!("{} {} does not resolve. Ignored", what, path));
        return None;
    };
    if !in_store_dir(store_dir, &real) {
        warn(format!("{} {} is not in {} ({}). Ignored", what, path, store_dir, real));
        return None;
    }
    let size_ok = std::fs::metadata(&real).map(|m| m.is_file() && m.len() <= MAX_INDEX_SIZE);
    if !matches!(size_ok, Ok(true)) {
        warn(format!(
            "{} {} is not a regular file of at most 16 MiB. Ignored",
            what, path
        ));
        return None;
    }
    std::fs::read_to_string(&real)
        .map_err(|e| warn(format!("cannot read {} {}: {}. Ignored", what, path, e)))
        .ok()
}

/// Read an index if it is store-backed (`None`: absent or ignored).
fn load_index(store_dir: &str, path: &str, warn: &mut dyn FnMut(String)) -> Option<Index> {
    let data = read_store_file(store_dir, "app index", path, warn)?;
    match serde_json::from_str::<Index>(&data) {
        Ok(i) if i.schema_version == 1 => Some(i),
        Ok(i) => {
            warn(format!(
                "app index {}: unsupported schemaVersion {}. Ignored",
                path, i.schema_version
            ));
            None
        }
        Err(e) => {
            warn(format!("app index {} is invalid: {}. Ignored", path, e));
            None
        }
    }
}

/// Look up `app_id` for `user`: in each index in order, the user's own
/// section first, then `apps`. The profile must resolve into the store, be
/// a regular file, parse, carry the same app id, and not be a cli sandbox.
pub fn lookup(cfg: &Config, app_id: &str, user: Option<&str>, warn: &mut dyn FnMut(String)) -> Lookup {
    lookup_in(&cfg.indexes, &cfg.store_dir, app_id, user, warn)
}

/// `lookup` in the indexes `indexes` of the store `store_dir`.
pub fn lookup_in(
    indexes: &[String],
    store_dir: &str,
    app_id: &str,
    user: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> Lookup {
    if !context::is_valid_app_id(app_id) {
        return Lookup::NotFlatnix;
    }
    for path in indexes {
        let Some(idx) = load_index(store_dir, path, warn) else {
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
                "{} has more than one sandbox in the app index {} (launcher entries whose sandboxes differ). Refusing to choose",
                app_id, path
            ));
        };
        return check_profile(store_dir, app_id, p);
    }
    Lookup::NotFlatnix
}

/// Every app id `user` has in `indexes`, with the profile `lookup_in`
/// would check for it (`None`: more than one package provides it), in app
/// id order: in each index the user's own section, then `apps`; the first
/// index that has an app id decides, as for `lookup_in`.
pub fn indexed_apps(
    indexes: &[String],
    store_dir: &str,
    user: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> BTreeMap<String, Option<String>> {
    let mut found: BTreeMap<String, Option<String>> = BTreeMap::new();
    for path in indexes {
        let Some(idx) = load_index(store_dir, path, warn) else {
            continue;
        };
        let own = user.and_then(|u| idx.users.get(u));
        for (id, p) in own.into_iter().flatten().chain(&idx.apps) {
            if context::is_valid_app_id(id) && !found.contains_key(id) {
                found.insert(id.clone(), p.clone());
            }
        }
    }
    found
}

/// Check the indexed profile `p` of `app_id`: it must resolve into the
/// store, be a regular file, parse, carry the same app id and not be a cli
/// sandbox.
pub fn check_profile(store_dir: &str, app_id: &str, p: &str) -> Lookup {
    let Some(real) = util::realpath(p) else {
        return Lookup::Refused(format!("the profile of {} ({}) does not exist", app_id, p));
    };
    if !in_store_dir(store_dir, &real) || !util::is_regular(&real) {
        return Lookup::Refused(format!(
            "the profile of {} ({} -> {}) is not a file in {}",
            app_id, p, real, store_dir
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
// the desktop entry that started this process

const MAX_ENTRY_SIZE: u64 = 1024 * 1024;

/// The desktop entry GLib started this process or one of its ancestors
/// from: `GIO_LAUNCHED_DESKTOP_FILE`, if absolute. GLib sets it with
/// `GIO_LAUNCHED_DESKTOP_FILE_PID` for the process it launches, and the
/// descendants inherit both; the pid is not required to be this process
/// (an entry with `Terminal=true` puts a terminal in front, which runs the
/// command in a child). An inherited entry that names no app binds nothing,
/// and flatnix-run unsets both variables in its sandboxes.
pub fn gio_origin(file: Option<&OsStr>) -> Option<String> {
    let f = file?.to_str()?;
    f.starts_with('/').then(|| f.to_string())
}

/// systemd's unit-name unescaping (`\xNN`).
fn unit_unescape(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            // exactly two hex digits (from_str_radix alone takes `+f`)
            if b.get(i + 1) != Some(&b'x') || i + 4 > b.len() || !b[i + 2..i + 4].iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let h = std::str::from_utf8(&b[i + 2..i + 4]).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The desktop file id (without `.desktop`) of the
/// systemd-xdg-autostart-generator unit (`app-<escaped id>@autostart.service`)
/// this process runs in, from the text of `/proc/self/cgroup`.
pub fn autostart_unit_id(cgroup: &str) -> Option<String> {
    cgroup.lines().find_map(|l| {
        let path = l.splitn(3, ':').nth(2)?;
        let unit = path.rsplit('/').next()?;
        let esc = unit.strip_prefix("app-")?.strip_suffix("@autostart.service")?;
        let id = unit_unescape(esc)?;
        (!id.is_empty() && !id.starts_with('.') && !id.contains(['/', '\0'])).then_some(id)
    })
}

/// The autostart entry `<id>.desktop` the generator made the unit from: the
/// first that exists in `<config home>/autostart`, then `<dir>/autostart`
/// for each of the config dirs (the generator's order).
pub fn autostart_entry(id: &str, config_home: Option<&str>, config_dirs: &[String]) -> Option<String> {
    config_home
        .into_iter()
        .chain(config_dirs.iter().map(String::as_str))
        .filter(|d| d.starts_with('/'))
        .map(|d| format!("{}/autostart/{}.desktop", d.trim_end_matches('/'), id))
        .find(|p| util::lstat(p).is_some())
}

/// Where the portals write desktop entries, and where
/// systemd-xdg-autostart-generator reads autostart entries: absolute
/// `$XDG_CONFIG_HOME` (else `$HOME/.config`), `$XDG_CONFIG_DIRS` (else
/// `/etc/xdg`), absolute `$XDG_DATA_HOME` (else `$HOME/.local/share`).
#[derive(Debug, Clone, Default)]
pub struct EntryDirs {
    pub config_home: Option<String>,
    pub config_dirs: Vec<String>,
    pub data_home: Option<String>,
}

impl EntryDirs {
    pub fn from_env() -> Self {
        let abs = |k: &str| std::env::var(k).ok().filter(|d| d.starts_with('/'));
        let home = abs("HOME");
        EntryDirs {
            config_home: abs("XDG_CONFIG_HOME").or_else(|| home.as_ref().map(|h| format!("{}/.config", h))),
            config_dirs: std::env::var("XDG_CONFIG_DIRS")
                .ok()
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| "/etc/xdg".into())
                .split(':')
                .map(str::to_string)
                .collect(),
            data_home: abs("XDG_DATA_HOME").or_else(|| home.as_ref().map(|h| format!("{}/.local/share", h))),
        }
    }
}

/// The desktop entries this process was started from (GLib's launch, an
/// autostart unit), from the process's environment and cgroup.
pub fn launch_origins(dirs: &EntryDirs) -> Vec<String> {
    let mut v = vec![];
    if let Some(f) = gio_origin(std::env::var_os("GIO_LAUNCHED_DESKTOP_FILE").as_deref()) {
        v.push(f);
    }
    let cgroup = read_small("/proc/self/cgroup", MAX_INFO_SIZE).unwrap_or_default();
    if let Some(id) = autostart_unit_id(&cgroup) {
        // a unit whose entry cannot be found: the entry is checked as
        // missing (check_launch), not skipped
        v.push(
            autostart_entry(&id, dirs.config_home.as_deref(), &dirs.config_dirs).unwrap_or_else(|| {
                format!(
                    "{}/autostart/{}.desktop",
                    dirs.config_home.as_deref().unwrap_or("$XDG_CONFIG_HOME"),
                    id
                )
            }),
        );
    }
    v
}

/// The keys that name the app an entry is for (the portals write both).
const APP_KEYS: [&str; 2] = ["X-Flatpak", "X-XDP-Autostart"];

/// A desktop entry as GLib reads it (`KeyFile::parse_strict`): a regular
/// file of at most 1 MiB, UTF-8, that GLib would load.
fn read_entry(entry: &str) -> Result<KeyFile, String> {
    let data = match std::fs::metadata(entry) {
        Ok(m) if m.is_file() && m.len() <= MAX_ENTRY_SIZE => std::fs::read(entry).ok(),
        _ => None,
    }
    .ok_or("cannot be read")?;
    let text = String::from_utf8(data).map_err(|_| "is not UTF-8")?;
    KeyFile::parse_strict(&text).map_err(|e| format!("is not a valid key file ({})", e))
}

/// The app the keys of an entry name (`APP_KEYS` in `[Desktop Entry]`,
/// exactly as GLib reads them), with the key; None if it names none. An
/// entry whose keys name two apps, or that has a key only similar to one
/// of them (in another group, with a locale, in other case, with Unicode
/// spaces: a parser that differs from GLib could take it for the key), is
/// an error.
fn entry_app(kf: &KeyFile) -> Result<Option<(String, &'static str)>, String> {
    let mut app: Option<(String, &'static str)> = None;
    for g in kf.groups() {
        for k in kf.keys(g) {
            let base = k.split('[').next().unwrap_or(k).trim_matches(char::is_whitespace);
            let Some(key) = APP_KEYS.iter().find(|a| a.eq_ignore_ascii_case(base)) else {
                continue;
            };
            if g != "Desktop Entry" || k != *key {
                return Err(format!("has a key {:?} in [{}] that looks like {}", k, g, key));
            }
            let v = kf.get_string(g, k).unwrap_or_default();
            match &app {
                Some((a, k0)) if *a != v => {
                    return Err(format!("names two apps ({} {}, {} {})", k0, a, key, v));
                }
                Some(_) => {}
                None => app = Some((v, key)),
            }
        }
    }
    Ok(app)
}

/// The app a desktop entry is for (`X-Flatpak`, `X-XDP-Autostart`), with
/// the key that names it; None for an entry that names no app. An entry
/// that cannot be read, that GLib would not load, or whose keys name
/// different apps or only look like these keys, is an error.
pub fn origin_app(entry: &str) -> Result<Option<(String, &'static str)>, String> {
    read_entry(entry)
        .and_then(|kf| entry_app(&kf))
        .map_err(|e| format!("started from the desktop entry {}, which {}. Refused", entry, e))
}

/// Whether nothing is at `entry` (a link to nothing counts as nothing).
fn entry_missing(entry: &str) -> bool {
    std::fs::metadata(entry).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// An invocation started from desktop entries (`launch_origins`): each
/// entry that names an app allows only `run` of that app, whatever the
/// shim would do with it next (a flatnix app, the real flatpak, another
/// subcommand, `hostFlatpak = "yield"`). Returns whether an entry named
/// the app; if none did, `check_portal_line` decides.
///
/// A terminal's children keep the origin after its entry was removed, so a
/// missing entry refuses only a line of the portals' form (`argv`,
/// `portal_shaped`): no portal writes the others.
pub fn check_launch(origins: &[String], argv: &[OsString], inv: &Invocation) -> Result<bool, String> {
    let mut bound = false;
    for entry in origins {
        if !portal_shaped(argv) && entry_missing(entry) {
            continue;
        }
        let app = origin_app(entry)?;
        match (inv, app) {
            (_, None) => {}
            (Invocation::Run(req), Some((a, key))) => {
                if a != req.app_id {
                    return Err(format!(
                        "started from the desktop entry {} of {} ({}), not of {}: its command line names another app. Refused",
                        entry, a, key, req.app_id
                    ));
                }
                bound = true;
            }
            (_, Some((a, key))) => {
                return Err(format!(
                    "started from the desktop entry {} of {} ({}), but its command line is not `flatpak run {}`. Refused",
                    entry, a, key, a
                ));
            }
        }
    }
    Ok(bound)
}

// ---------------------------------------------------------------------------
// lines without a launching entry: the portals' own entries decide

/// Whether `argv` (without `argv[0]`) has the form of a line a portal wrote
/// with an app's command in it: `run --command=…`. `rewrite_commandline`
/// writes `flatpak run --command=<argv0> <appId> <args…>` for every app
/// command line with words, starting with `--command=`; every launcher's
/// parser keeps that word at the start of the second argument, however it
/// splits the rest. A line without `--command=` (`flatpak run <appId>`)
/// has no word of the app's.
pub fn portal_shaped(argv: &[OsString]) -> bool {
    argv.len() >= 2 && argv[0] == "run" && argv[1].as_bytes().starts_with(b"--command=")
}

/// At most this many DynamicLauncher entries of one app are compared.
const MAX_APP_ENTRIES: usize = 256;

/// The entries the portals wrote for `app_id` whose keys name it: the
/// autostart entry the generator would use (`<id>.desktop`) and the
/// DynamicLauncher entries (`<data home>/xdg-desktop-portal/applications/
/// <id>.*.desktop`, the portal's own directory). The file name alone does
/// not bind (app `org.a` may name a launcher `org.a.B.x`): `X-Flatpak` or
/// `X-XDP-Autostart` must be `app_id`.
pub fn portal_entries(app_id: &str, dirs: &EntryDirs) -> Vec<(String, KeyFile)> {
    let mut files: Vec<String> = autostart_entry(app_id, dirs.config_home.as_deref(), &dirs.config_dirs)
        .into_iter()
        .collect();
    if let Some(d) = dirs.data_home.as_deref().filter(|d| d.starts_with('/')) {
        let dir = format!("{}/xdg-desktop-portal/applications", d.trim_end_matches('/'));
        let prefix = format!("{}.", app_id);
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .map(|rd| {
                rd.flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .filter(|n| n.starts_with(&prefix) && n.ends_with(".desktop") && n.len() > prefix.len() + 8)
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        files.extend(
            names
                .into_iter()
                .take(MAX_APP_ENTRIES)
                .map(|n| format!("{}/{}", dir, n)),
        );
    }
    files
        .into_iter()
        .filter_map(|f| {
            let kf = read_entry(&f).ok()?;
            matches!(entry_app(&kf), Ok(Some((a, _))) if a == app_id).then_some((f, kf))
        })
        .collect()
}

/// A field code that is a whole word (`%u`; `%%` is a `%`).
fn is_code_word(w: &str) -> bool {
    let b = w.as_bytes();
    b.len() == 2 && b[0] == b'%' && b[1].is_ascii_alphabetic()
}

/// Whether `got` is what a launcher makes of the entry word `w`: the word
/// itself, or, with field codes inside, each code expanded to nothing and
/// `%%` to `%` or to nothing.
fn word_matches(w: &str, got: &OsStr) -> bool {
    let Some(g) = got.to_str() else {
        return false;
    };
    if g == w {
        return true;
    }
    if !w.contains('%') {
        return false;
    }
    let expand = |pct: &str| {
        let mut out = String::new();
        let mut it = w.chars().peekable();
        while let Some(c) = it.next() {
            match (c, it.peek()) {
                ('%', Some('%')) => {
                    it.next();
                    out.push_str(pct);
                }
                ('%', Some(n)) if n.is_ascii_alphabetic() => {
                    it.next();
                }
                _ => out.push(c),
            }
        }
        out
    };
    g == expand("%") || g == expand("")
}

/// Whether the words `got` are what a launcher makes of the entry words
/// `want` (after the app id). A whole-word field code is nothing (a
/// launcher that drops it, or GLib without files), one empty word (GLib on
/// the portal's quoted `'%u'`) or the code itself (a launcher that keeps
/// quoted codes). Files, URIs, a name or an icon filled in do not match:
/// without a launching entry the shim cannot tell them from an app's words.
fn words_match(want: &[String], got: &[OsString]) -> bool {
    let (n, m) = (want.len(), got.len());
    // ok[i][j]: want[i..] matches got[j..]
    let mut ok = vec![vec![false; m + 1]; n + 1];
    ok[n][m] = true;
    for i in (0..n).rev() {
        for j in (0..=m).rev() {
            let w = &want[i];
            let one = j < m && ok[i + 1][j + 1];
            ok[i][j] = if is_code_word(w) {
                ok[i + 1][j] || (one && (got[j].is_empty() || got[j] == w.as_str()))
            } else {
                one && word_matches(w, &got[j])
            };
        }
    }
    ok[0][0]
}

/// Whether `argv` (without `argv[0]`) is what a launcher makes of the
/// desktop entry `Exec` value `exec` (keyfile-unescaped). The entry's words
/// (`g_shell_parse_argv`, the inverse of the portal's quoting) must be
/// `flatpak run`, options and the app id `app_id`, without field codes so
/// far, then the app's words; argv must have the same options and app id
/// word for word, and the app's words as `words_match` allows.
pub fn exec_matches(exec: &str, app_id: &str, argv: &[OsString]) -> bool {
    let Ok(want) = crate::gshell::parse_argv(exec) else {
        return false;
    };
    if want.len() < 3 || want[0] != "flatpak" || want[1] != "run" {
        return false;
    }
    let Some(pos) = want[2..].iter().position(|w| !w.starts_with('-')).map(|p| p + 2) else {
        return false;
    };
    if want[pos].split('/').next() != Some(app_id) || want[1..=pos].iter().any(|w| w.contains('%')) {
        return false;
    }
    argv.len() >= pos
        && argv[..pos].iter().zip(&want[1..=pos]).all(|(a, w)| a == w.as_str())
        && words_match(&want[pos + 1..], &argv[pos..])
}

/// A portal-shaped line (`portal_shaped`) that no launching entry binds
/// (`check_launch`): a launcher that gives no signal (an autostart
/// implementation other than the systemd generator, a launcher that does
/// not launch through GLib with the file name) may split a line into
/// words differently from GLib. It runs only if it is the line of an entry
/// the portals wrote for the requested app (`portal_entries`,
/// `exec_matches`). Lines of other forms pass: no portal writes them.
pub fn check_portal_line(argv: &[OsString], inv: &Invocation, dirs: &EntryDirs) -> Result<(), String> {
    if !portal_shaped(argv) {
        return Ok(());
    }
    let Invocation::Run(req) = inv else {
        return Err(
            "`flatpak run --command=…` without a valid app id has the form of a line the portals write. Refused".into(),
        );
    };
    for (entry, kf) in portal_entries(&req.app_id, dirs) {
        if let Some(exec) = kf.get_string("Desktop Entry", "Exec") {
            if exec_matches(&exec, &req.app_id, argv) {
                crate::debug(&format!("shim: the line of {}", entry));
                return Ok(());
            }
        }
    }
    Err(format!(
        "`flatpak run --command=… {id}` has the form of a line the portals write for apps, and neither \
         the desktop entry it was started from (none, or one that names no app) nor an autostart entry \
         or launcher the portals wrote for {id} has this line. Refused. \
         To run it yourself, put another option first: `flatpak run --user --command=…` (or `--system`)",
        id = req.app_id
    ))
}

// ---------------------------------------------------------------------------
// the real flatpak

/// The real Flatpak installation that has `app_id` deployed (flatnix-run's
/// `installed_flatpak`, over `$FLATPAK_USER_DIR` or `<data home>/flatpak`,
/// `$FLATPAK_SYSTEM_DIR` or /var/lib/flatpak and installations.d).
pub fn installed_flatpak(app_id: &str, data_home: Option<&str>) -> Option<String> {
    let dirs = crate::run::flatpak_installations(data_home.unwrap_or("/nonexistent"));
    crate::run::installed_flatpak(app_id, &dirs)
}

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

/// Whether `child_pid` really is the sandbox of instance `id`: its root
/// carries a `/.flatpak-info` with that instance id and app. An instance
/// directory is the user's to write (a forged one could name any of the
/// user's processes); the sandbox's root is not.
pub fn verify_child(child_pid: i32, id: &str, app: &str) -> bool {
    read_small(&format!("/proc/{}/root/.flatpak-info", child_pid), MAX_INFO_SIZE)
        .is_some_and(|info| info_names(&info, id, app))
}

/// Whether the `/.flatpak-info` text `info` names instance `id` of `app`.
fn info_names(info: &str, id: &str, app: &str) -> bool {
    let kf = KeyFile::parse(info);
    kf.get_string("Instance", "instance-id").as_deref() == Some(id)
        && kf.get_string("Application", "name").as_deref() == Some(app)
}

/// `flatpak kill <instance|app>`: SIGKILL the sandbox of every matching
/// running flatnix instance (Flatpak kills the child pid the same way).
/// Returns the instance ids that were killed.
pub fn kill(args: &[OsString], runtime_dir: &str, warn: &mut dyn FnMut(String)) -> Result<Vec<String>, String> {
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
            warn(format!(
                "instance {}: pid {} is not that instance's sandbox. Not killed",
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
#[path = "shim_limits_tests.rs"]
mod limits_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// What `check_launch` decides for `flatpak run <app_id>` started from
    /// the one desktop entry `entry`: the app it is for (`X-Flatpak`,
    /// `X-XDP-Autostart`) must be `app_id`; an entry that names no app
    /// binds nothing; an entry that is there but cannot be read is refused.
    fn check_origin(entry: &str, app_id: &str) -> Result<(), String> {
        let argv = os(&["run", app_id]);
        let inv = classify(&argv);
        assert!(matches!(inv, Invocation::Run(_)), "not a run: {}", app_id);
        check_launch(&[entry.to_string()], &argv, &inv).map(|_| ())
    }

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
        let r = run(&["run", &br, &ar, &refs, "a b"]);
        assert_eq!(r.ref_arch.as_deref(), Some(arch.as_str()));
        let o = parse_run_options(&r, &p).unwrap();
        let mut want = os(&["--profile", "/p.json", "--"]);
        want.extend(p.command.default.iter().map(OsString::from));
        want.extend(os(&["a b"]));
        assert_eq!(flatnix_run_argv("/p.json", &o, &r.args, &p), want);
        // --file-forwarding (Flatpak's own exports) is refused: no portal
        // writes it
        let r = run(&["run", &br, &ar, "--file-forwarding", &refs, "@@", "a b", "@@"]);
        let e = parse_run_options(&r, &p).unwrap_err();
        assert!(e.contains("--file-forwarding"), "{}", e);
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
            "--profile=/tmp/other.json",
            "--",
            "org.other.App",
            "@@",
        ]);
        assert!(r.options.is_empty());
        let o = parse_run_options(&r, &profile()).unwrap();
        assert!(o.command.is_none());
        let v = flatnix_run_argv("/p.json", &o, &r.args, &profile());
        let dd = v.iter().position(|a| a == "--").unwrap();
        assert_eq!(&v[..dd], &os(&["--profile", "/p.json"])[..]);
        assert!(v[dd + 1..].ends_with(&os(&[
            "--sandbox",
            "--command=/bin/sh",
            "--profile=/tmp/other.json",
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
            "--file-forwarding",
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
        assert_eq!(
            classify(&os(&["list", "--app", "--columns=application"])),
            Invocation::List(os(&["--app", "--columns=application"]))
        );
        assert_eq!(
            classify(&os(&["--verbose", "info", "-M", "org.example.App"])),
            Invocation::Info(os(&["-M", "org.example.App"]))
        );
        assert_eq!(classify(&os(&["--user", "run", "org.example.App"])), Invocation::Other);
        assert_eq!(classify(&os(&[])), Invocation::Other);
        assert_eq!(run(&["--verbose", "run", "org.example.App"]).app_id, "org.example.App");
    }

    /// The Background portal's autostart Exec (`rewrite_commandline` with
    /// quote_escape = FALSE, joined with spaces) as the desktop-entry
    /// consumers split it (whitespace; quotes honoured).
    fn portal_autostart_argv(app_id: &str, cmdline: &[&str]) -> Vec<OsString> {
        let mut line = format!("run --command={} {}", cmdline[0], app_id);
        for a in &cmdline[1..] {
            line.push(' ');
            line.push_str(a);
        }
        let mut out = vec![];
        let (mut cur, mut have, mut q) = (String::new(), false, None);
        for c in line.chars() {
            match (q, c) {
                (None, '"' | '\'') => {
                    q = Some(c);
                    have = true;
                }
                (Some(x), c) if c == x => q = None,
                (None, c) if c.is_whitespace() => {
                    if have {
                        out.push(OsString::from(std::mem::take(&mut cur)));
                        have = false;
                    }
                }
                (_, c) => {
                    cur.push(c);
                    have = true;
                }
            }
        }
        if have {
            out.push(OsString::from(cur));
        }
        out
    }

    #[test]
    fn autostart_lines_bound_to_their_entry() {
        // --file-forwarding before the app id is refused
        let a = portal_autostart_argv(
            "org.example.Caller",
            &["tool --file-forwarding", "@@", "/home/u/secret", "@@"],
        );
        let r = run(&a.iter().map(|s| s.to_str().unwrap()).collect::<Vec<_>>());
        assert_eq!(r.app_id, "org.example.Caller");
        assert!(parse_run_options(&r, &profile()).is_err(), "--file-forwarding accepted");
        // ... or another app's id: the request names the target app, so only
        // the entry the line came from can tell (check_origin)
        let a = portal_autostart_argv("org.example.Caller", &[r#"sh org.example.Target -c "x""#]);
        let r = run(&a.iter().map(|s| s.to_str().unwrap()).collect::<Vec<_>>());
        assert_eq!(r.app_id, "org.example.Target");
        let t = tmp("bound");
        let entry = t.0.join("org.example.Caller.desktop");
        std::fs::write(
            &entry,
            "[Desktop Entry]\nType=Application\nName=x\nX-XDP-Autostart=org.example.Caller\n\
             Exec=flatpak run --command=sh org.example.Target -c \"x\" org.example.Caller\nX-Flatpak=org.example.Caller\n",
        )
        .unwrap();
        let e = entry.to_str().unwrap();
        assert!(check_origin(e, "org.example.Target").is_err());
        assert!(check_origin(e, "org.example.Caller").is_ok());
    }

    #[test]
    fn launch_origin_signals() {
        let some = |s: &str| Some(OsString::from(s));
        // GLib's entry, also inherited (whatever GIO_LAUNCHED_DESKTOP_FILE_PID
        // says: a Terminal=true entry runs the line in the terminal's child)
        assert_eq!(
            gio_origin(some("/h/a.desktop").as_deref()).as_deref(),
            Some("/h/a.desktop")
        );
        assert_eq!(gio_origin(some("a.desktop").as_deref()), None);
        assert_eq!(gio_origin(some("").as_deref()), None);
        assert_eq!(gio_origin(None), None);
        // systemd-xdg-autostart-generator units (cgroup v2 and v1 lines)
        let u = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.flatnix.Vm@autostart.service\n";
        assert_eq!(autostart_unit_id(u).as_deref(), Some("org.flatnix.Vm"));
        let v1 = "12:pids:/user.slice\n1:name=systemd:/user.slice/user@1000.service/app.slice/app-my\\x2dapp@autostart.service\n";
        assert_eq!(autostart_unit_id(v1).as_deref(), Some("my-app"));
        for not in [
            "0::/user.slice/user@1000.service/app.slice/app-gnome-org.x.App-123.scope\n",
            "0::/user.slice/user@1000.service/app.slice/app-x@other.service\n",
            "0::/system.slice/sshd.service\n",
            "0::/x/app-@autostart.service\n",
            "0::/x/app-\\x2e\\x2e@autostart.service\n",
            "0::/x/app-a\\x2fb@autostart.service\n",
            "0::/x/app-a\\x2@autostart.service\n",
            "",
        ] {
            assert_eq!(autostart_unit_id(not), None, "{:?}", not);
        }
        // the generator's order: config home, then the config dirs
        let t = tmp("autostart");
        let home = t.0.join("home");
        let sys = t.0.join("sys");
        std::fs::create_dir_all(home.join("autostart")).unwrap();
        std::fs::create_dir_all(sys.join("autostart")).unwrap();
        std::fs::write(sys.join("autostart/a.b.C.desktop"), "").unwrap();
        let (h, d) = (home.to_str().unwrap(), vec![sys.to_str().unwrap().to_string()]);
        let want_sys = format!("{}/autostart/a.b.C.desktop", d[0]);
        assert_eq!(autostart_entry("a.b.C", Some(h), &d), Some(want_sys));
        std::fs::write(home.join("autostart/a.b.C.desktop"), "").unwrap();
        let want_home = format!("{}/autostart/a.b.C.desktop", h);
        assert_eq!(autostart_entry("a.b.C", Some(h), &d), Some(want_home));
        assert_eq!(autostart_entry("x.y.Z", Some(h), &d), None);
    }

    #[test]
    fn origin_entries() {
        let t = tmp("origin");
        let w = |name: &str, body: &str| {
            let p = t.0.join(name);
            std::fs::write(&p, body).unwrap();
            p.to_str().unwrap().to_string()
        };
        // a DynamicLauncher entry (X-Flatpak) of the same app
        let dl = w(
            "org.a.App.l1.desktop",
            "[Desktop Entry]\nName=l\nName[en_US]=x org.b.App\nExec=flatpak run --command='%c' 'org.a.App'\nX-Flatpak=org.a.App\n",
        );
        assert!(check_origin(&dl, "org.a.App").is_ok());
        let e = check_origin(&dl, "org.b.App").unwrap_err();
        assert!(e.contains("org.a.App") && e.contains("org.b.App"), "{}", e);
        // X-XDP-Autostart alone binds as well
        let au = w("au.desktop", "[Desktop Entry]\nX-XDP-Autostart=org.a.App\n");
        assert!(check_origin(&au, "org.b.App").is_err());
        // an entry naming no app binds nothing
        let none = w(
            "none.desktop",
            "[Desktop Entry]\nExec=flatpak run org.b.App\n\n[Desktop Action x]\nExec=y\n",
        );
        assert!(check_origin(&none, "org.b.App").is_ok());
        // ... but one with the key in another group, or something like it,
        // is refused (a parser other than GLib's might read it as the key)
        for (n, body) in [
            (
                "group",
                "[Desktop Entry]\nExec=x\n\n[Desktop Action x]\nX-Flatpak=org.a.App\n",
            ),
            ("locale", "[Desktop Entry]\nX-Flatpak[de]=org.a.App\n"),
            ("case", "[Desktop Entry]\nx-flatpak=org.a.App\n"),
            ("nbsp-key", "[Desktop Entry]\nX-Flatpak\u{a0}=org.a.App\n"),
            ("ideo-key", "[Desktop Entry]\nX-XDP-Autostart\u{3000}=org.a.App\n"),
        ] {
            let e = w(&format!("{}.desktop", n), body);
            let err = check_origin(&e, "org.b.App").unwrap_err();
            assert!(err.contains("looks like"), "{}: {}", n, err);
            assert!(check_origin(&e, "org.a.App").is_err(), "{}", n);
        }
        // what GLib would not load is refused
        for (n, body) in [
            ("nogroup", "X-Flatpak=org.a.App\n[Desktop Entry]\n"),
            ("badline", "[Desktop Entry]\nX-Flatpak=org.a.App\njunk\n"),
            ("badkey", "[Desktop Entry]\n[x]y=1\nX-Flatpak=org.a.App\n"),
            ("badgroup", "[Desktop Entry]\nX-Flatpak=org.a.App\n[a]b]\n"),
        ] {
            let e = w(&format!("{}.desktop", n), body);
            assert!(check_origin(&e, "org.a.App").is_err(), "{}", n);
        }
        let latin1 = t.0.join("latin1.desktop");
        std::fs::write(&latin1, b"[Desktop Entry]\nName=\xe9\nX-Flatpak=org.a.App\n").unwrap();
        assert!(check_origin(latin1.to_str().unwrap(), "org.a.App").is_err());
        // through a symlink (~/.local/share/applications -> the portal's dir)
        let link = t.0.join("link.desktop");
        std::os::unix::fs::symlink(&dl, &link).unwrap();
        assert!(check_origin(link.to_str().unwrap(), "org.b.App").is_err());
        assert!(check_origin(link.to_str().unwrap(), "org.a.App").is_ok());
        // missing: no portal writes this line, so it binds nothing (launch_checks)
        assert!(check_origin(t.0.join("missing.desktop").to_str().unwrap(), "org.a.App").is_ok());
        // a directory, too large: refused
        assert!(check_origin(t.0.to_str().unwrap(), "org.a.App").is_err());
        let big = w("big.desktop", &"#".repeat(MAX_ENTRY_SIZE as usize + 1));
        assert!(check_origin(&big, "org.a.App").is_err());
    }

    #[test]
    fn launch_checks() {
        let t = tmp("launch");
        let w = |name: &str, body: &str| {
            let p = t.0.join(name);
            std::fs::write(&p, body).unwrap();
            p.to_str().unwrap().to_string()
        };
        let own = w(
            "caller.desktop",
            "[Desktop Entry]\nX-XDP-Autostart=org.example.Caller\nX-Flatpak=org.example.Caller\n",
        );
        let term = w("term.desktop", "[Desktop Entry]\nExec=xterm\nTerminal=false\n");
        let inv = |a: &[&str]| classify(&os(a));
        let ok = |o: &[&String], a: &[&str]| {
            check_launch(&o.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &os(a), &inv(a))
        };
        // no origin, or one naming no app: anything
        for a in [&["run", "org.example.Target"][..], &["install", "x"], &["ps"]] {
            assert!(ok(&[], a).is_ok());
            assert!(ok(&[&term], a).is_ok());
        }
        // the app's own run
        assert_eq!(check_origin(&own, "org.example.Caller"), Ok(()));
        assert!(ok(&[&own], &["run", "--command=x", "org.example.Caller", "a"]).is_ok());
        assert!(ok(&[&term, &own], &["run", "org.example.Caller"]).is_ok());
        // a run of another app, flatnix or not, or what is not a run at all
        for a in [
            &[
                "run",
                "--command=sh",
                "org.example.Target",
                "-c",
                "x",
                "org.example.Caller",
            ][..],
            &[
                "run",
                "--command=sh",
                "--filesystem=host",
                "org.flathub.Some",
                "-c",
                "x",
                "org.example.Caller",
            ],
            &[
                "run",
                "--command=sh",
                "org.example.Target/x86_64/stable/x",
                "org.example.Caller",
            ],
            &["install", "org.example.Caller"],
            &["ps"],
            &["kill", "org.example.Caller"],
        ] {
            let e = ok(&[&own], a).unwrap_err();
            assert!(
                e.contains("org.example.Caller") && e.contains("Refused"),
                "{:?}: {}",
                a,
                e
            );
            assert!(ok(&[&term, &own], a).is_err(), "{:?}", a);
        }
        // an entry naming two apps, or one that cannot be read
        let two = w(
            "two.desktop",
            "[Desktop Entry]\nX-XDP-Autostart=org.example.Caller\nX-Flatpak=org.example.Target\n",
        );
        assert!(origin_app(&two).is_err());
        assert!(ok(&[&two], &["run", "org.example.Caller"]).is_err());
        assert!(ok(&[&two], &["run", "org.example.Target"]).is_err());
        let gone = t.0.join("gone.desktop").to_str().unwrap().to_string();
        // a missing one refuses only a line that has the portals' form
        for a in [&["ps"][..], &["list"], &["run", "org.example.Target"]] {
            assert_eq!(ok(&[&gone], a), Ok(false), "{:?}", a);
            // ... an entry that is there but no regular file, any line
            assert!(ok(&[&t.0.to_str().unwrap().to_string()], a).is_err(), "{:?}", a);
            // ... and another entry still binds
            assert!(ok(&[&gone, &two], a).is_err(), "{:?}", a);
        }
        assert!(ok(&[&gone, &own], &["ps"]).is_err());
        for a in [
            &["run", "--command=x", "org.example.Target"][..],
            &["run", "--command=x"],
        ] {
            let e = ok(&[&gone], a).unwrap_err();
            assert!(e.contains("gone.desktop") && e.contains("Refused"), "{}", e);
        }
        assert_eq!(origin_app(&own).unwrap().unwrap().0, "org.example.Caller");
        // whether an entry named the app (else the line itself is checked)
        assert_eq!(ok(&[&own], &["run", "org.example.Caller"]), Ok(true));
        assert_eq!(ok(&[&term], &["run", "org.example.Caller"]), Ok(false));
        assert_eq!(ok(&[], &["run", "org.example.Caller"]), Ok(false));
        assert_eq!(origin_app(&term).unwrap(), None);
    }

    /// What xdg-desktop-portal 1.22's DynamicLauncher.Install writes: the
    /// app's own lines, then `Exec` and `X-Flatpak` set in place or added
    /// at the end (GLib keeps the app's other lines byte for byte).
    fn portal_install(app_lines: &str, exec: &str, app: &str) -> String {
        let mut out = String::new();
        let (mut have_exec, mut have_xf) = (false, false);
        for l in app_lines.lines() {
            if l.starts_with("Exec=") {
                out.push_str(&format!("Exec={}\n", exec));
                have_exec = true;
            } else if l.starts_with("X-Flatpak=") {
                out.push_str(&format!("X-Flatpak={}\n", app));
                have_xf = true;
            } else {
                out.push_str(l);
                out.push('\n');
            }
        }
        if !have_exec {
            out.push_str(&format!("Exec={}\n", exec));
        }
        if !have_xf {
            out.push_str(&format!("X-Flatpak={}\n", app));
        }
        out
    }

    #[test]
    fn unicode_spaces_in_app_keys() {
        // GLib strips only ASCII whitespace: `\u{a0}[x]=1` is a key (U+00A0,
        // locale x) in [Desktop Entry], not a group header, and
        // `X-Flatpak\u{a0}` is another key than X-Flatpak
        let t = tmp("nbsp");
        let exec = "flatpak run --command='%c' 'org.example.Caller'";
        let w = |n: &str, body: String| {
            let p = t.0.join(n);
            std::fs::write(&p, body).unwrap();
            p.to_str().unwrap().to_string()
        };
        for sp in ['\u{a0}', '\u{85}', '\u{2003}', '\u{3000}'] {
            // a header-like line: X-Flatpak (added at the end) stays in
            // [Desktop Entry] for GLib and for the shim
            let hide = w(
                "hide.desktop",
                portal_install(
                    &format!("[Desktop Entry]\nName=x\n{}[x]=1\nIcon=y", sp),
                    exec,
                    "org.example.Caller",
                ),
            );
            let kf = KeyFile::parse_strict(&std::fs::read_to_string(&hide).unwrap()).unwrap();
            assert_eq!(kf.groups().collect::<Vec<_>>(), ["Desktop Entry"]);
            assert_eq!(
                origin_app(&hide).unwrap(),
                Some(("org.example.Caller".to_string(), "X-Flatpak"))
            );
            let e = check_origin(&hide, "org.example.Target").unwrap_err();
            assert!(e.contains("org.example.Caller"), "{}", e);
            // a second X-Flatpak with a Unicode space: refused, never the target app
            let forge = w(
                "forge.desktop",
                portal_install(
                    &format!(
                        "[Desktop Entry]\nName=x\nX-Flatpak=placeholder\nX-Flatpak{}=org.example.Target",
                        sp
                    ),
                    exec,
                    "org.example.Caller",
                ),
            );
            assert!(check_origin(&forge, "org.example.Target").is_err());
            let argv = os(&["run", "--command=x", "org.example.Target"]);
            assert!(check_launch(std::slice::from_ref(&forge), &argv, &classify(&argv)).is_err());
        }
    }

    fn entry_dirs(t: &Tmp) -> EntryDirs {
        EntryDirs {
            config_home: Some(t.0.join("config").to_str().unwrap().to_string()),
            config_dirs: vec![t.0.join("xdg").to_str().unwrap().to_string()],
            data_home: Some(t.0.join("data").to_str().unwrap().to_string()),
        }
    }

    #[test]
    fn portal_shape() {
        for yes in [
            &["run", "--command=x", "org.a.App"][..],
            &["run", "--command=", "x"],
            &["run", "--command=bash\" org.v.App -c \"x", "org.a.App"],
        ] {
            assert!(portal_shaped(&os(yes)), "{:?}", yes);
        }
        for no in [
            &["run", "org.a.App", "--command=x"][..],
            &["run", "--user", "--command=x", "org.a.App"],
            &["-v", "run", "--command=x", "org.a.App"],
            &["run", "--command", "x", "org.a.App"],
            &["run"],
            &["ps"],
        ] {
            assert!(!portal_shaped(&os(no)), "{:?}", no);
        }
    }

    /// Exec lines of xdg-desktop-portal 1.22 (DynamicLauncher and
    /// Background) and what launchers made of them
    /// (GLib with the file, GLib from a key file as rofi does, Quickshell's
    /// parser, Noctalia 5's), from a replay of the portal and the launchers.
    #[test]
    fn exec_lines_and_launchers() {
        let m = |exec: &str, app: &str, a: &[&str]| exec_matches(exec, app, &os(a));
        let web = "flatpak run --command=browser 'org.v.App' --app=https://example.org/ '%u'";
        for a in [
            &[
                "run",
                "--command=browser",
                "org.v.App",
                "--app=https://example.org/",
                "",
            ][..],
            &[
                "run",
                "--command=browser",
                "org.v.App",
                "--app=https://example.org/",
                "%u",
            ],
            &["run", "--command=browser", "org.v.App", "--app=https://example.org/"],
        ] {
            assert!(m(web, "org.v.App", a), "{:?}", a);
        }
        for a in [
            // a file or URI filled in, extra or missing words
            &[
                "run",
                "--command=browser",
                "org.v.App",
                "--app=https://example.org/",
                "/tmp/a.txt",
            ][..],
            &[
                "run",
                "--command=browser",
                "org.v.App",
                "--app=https://example.org/",
                "",
                "x",
            ],
            &["run", "--command=browser", "org.v.App"],
            &[
                "run",
                "--command=browser",
                "org.v.App",
                "--app=https://example.org/",
                "--remote-debugging-port=1",
            ],
            // options or another app id
            &[
                "run",
                "--command=browser",
                "--filesystem=host",
                "org.v.App",
                "--app=https://example.org/",
            ],
            &["run", "--command=sh", "org.v.App", "--app=https://example.org/"],
            &["run", "--command=browser", "org.w.App", "--app=https://example.org/"],
        ] {
            assert!(!m(web, "org.v.App", a), "{:?}", a);
        }
        assert!(!m(
            web,
            "org.w.App",
            &["run", "--command=browser", "org.v.App", "--app=https://example.org/"]
        ));
        // codes inside a word: expanded to nothing, or kept
        let q = "flatpak run --command=tool 'org.v.App' 'a b' '--title=%c' '--x=%k' '100%%'";
        assert!(m(
            q,
            "org.v.App",
            &["run", "--command=tool", "org.v.App", "a b", "--title=", "--x=", "100%"]
        ));
        assert!(m(
            q,
            "org.v.App",
            &[
                "run",
                "--command=tool",
                "org.v.App",
                "a b",
                "--title=%c",
                "--x=%k",
                "100%%"
            ]
        ));
        assert!(m(
            q,
            "org.v.App",
            &["run", "--command=tool", "org.v.App", "a b", "--title=", "--x=", "100"]
        ));
        assert!(!m(
            q,
            "org.v.App",
            &[
                "run",
                "--command=tool",
                "org.v.App",
                "a b",
                "--title=Web",
                "App",
                "--x=",
                "100%"
            ]
        ));
        assert!(!m(
            q,
            "org.v.App",
            &[
                "run",
                "--command=tool",
                "org.v.App",
                "a b",
                "--title=other",
                "--x=",
                "100%"
            ]
        ));
        // Background
        let bg = "flatpak run --command=target-bin org.v.App --background";
        assert!(m(
            bg,
            "org.v.App",
            &["run", "--command=target-bin", "org.v.App", "--background"]
        ));
        assert!(!m(
            bg,
            "org.v.App",
            &["run", "--command=target-bin", "org.v.App", "--remote-debugging-port=1"]
        ));
        // a field code before the app id: never a binding (GLib expands it)
        let pc = "flatpak run --command='%c' 'org.v.App' arg";
        for a in [
            &["run", "--command=%c", "org.v.App", "arg"][..],
            &["run", "--command=", "org.v.App", "arg"],
        ] {
            assert!(!m(pc, "org.v.App", a), "{:?}", a);
        }
        // not a flatpak run line, or one GLib cannot split
        for ex in [
            "sh -c 'flatpak run org.v.App'",
            "flatpak install org.v.App",
            "flatpak run 'org.v.App",
            "",
        ] {
            assert!(!m(ex, "org.v.App", &["run", "org.v.App"]), "{:?}", ex);
        }
    }

    #[test]
    fn lines_without_a_launching_entry() {
        let t = tmp("unbound");
        let dirs = entry_dirs(&t);
        let dl = t.0.join("data/xdg-desktop-portal/applications");
        let au = t.0.join("config/autostart");
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::create_dir_all(&au).unwrap();
        let entry = |app: &str, exec: &str, extra: &str| {
            format!(
                "[Desktop Entry]\nType=Application\nName=x\n{}Exec={}\nX-Flatpak={}\n",
                extra, exec, app
            )
        };
        // the target app's own launcher and autostart entry
        std::fs::write(
            dl.join("org.example.Target.webapp.desktop"),
            entry(
                "org.example.Target",
                "flatpak run --command=browser 'org.example.Target' --app=https://example.org/ '%u'",
                "",
            ),
        )
        .unwrap();
        std::fs::write(
            au.join("org.example.Target.desktop"),
            entry(
                "org.example.Target",
                "flatpak run --command=target-bin org.example.Target --background",
                "X-XDP-Autostart=org.example.Target\n",
            ),
        )
        .unwrap();
        // the caller's entries, as the portal wrote them
        let lines = [
            (
                "qs_quote",
                r#"flatpak run --command='bash" org.example.Target -c "echo done' 'org.example.Caller' arg"#,
            ),
            (
                "qs_merge",
                r#"flatpak run --command='bash" org.example.Target -c done "' 'org.example.Caller' arg"#,
            ),
            (
                "target_prefix",
                r#"flatpak run --command='browser" org.example.Target --app=https://example.org/ --remote-debugging-port=9222 "' 'org.example.Caller' x"#,
            ),
            ("pct_c", "flatpak run --command='%c' 'org.example.Caller' arg"),
        ];
        for (n, ex) in lines {
            std::fs::write(
                dl.join(format!("org.example.Caller.{}.desktop", n)),
                entry("org.example.Caller", ex, ""),
            )
            .unwrap();
        }
        // a launcher named like the target app's but written for the caller
        std::fs::write(
            dl.join("org.example.Target.x.desktop"),
            entry(
                "org.example.Caller",
                "flatpak run --command=bash 'org.example.Target' -c done",
                "",
            ),
        )
        .unwrap();
        std::fs::write(
            au.join("org.example.Caller.desktop"),
            entry(
                "org.example.Caller",
                "flatpak run --command=bash --filesystem=host com.real.FlatpakApp -c done org.example.Caller",
                "X-XDP-Autostart=org.example.Caller\n",
            ),
        )
        .unwrap();
        let check = |a: &[&str]| check_portal_line(&os(a), &classify(&os(a)), &dirs);
        // what launchers without a signal made of the caller's lines
        // (Quickshell, rofi's GLib launch from a key file, dex)
        for a in [
            &[
                "run",
                "--command=bash",
                "org.example.Target",
                "-c",
                "echo done",
                "org.example.Caller",
                "arg",
            ][..],
            &[
                "run",
                "--command=bash",
                "org.example.Target",
                "-c",
                "done",
                "org.example.Caller",
                "arg",
            ],
            &[
                "run",
                "--command=browser",
                "org.example.Target",
                "--app=https://example.org/",
                "--remote-debugging-port=9222",
                "org.example.Caller",
                "x",
            ],
            &[
                "run",
                "--command=bash",
                "org.example.Target",
                "-c",
                "done",
                "org.example.Caller",
                "arg",
            ],
            &[
                "run",
                "--command=bash",
                "--filesystem=host",
                "com.real.FlatpakApp",
                "-c",
                "done",
                "org.example.Caller",
            ],
            &["run", "--command=bash", "org.example.Target", "-c", "done"],
            &["run", "--command=x", "not-an-app"],
            // the target app's own lines with something else
            &[
                "run",
                "--command=target-bin",
                "org.example.Target",
                "--remote-debugging-port=1",
            ],
            &[
                "run",
                "--command=browser",
                "org.example.Target",
                "--app=https://other.example/",
                "",
            ],
        ] {
            let e = check(a).unwrap_err();
            assert!(e.contains("Refused"), "{:?}: {}", a, e);
        }
        // lines the portals wrote run, through any launcher
        for a in [
            &["run", "--command=target-bin", "org.example.Target", "--background"][..],
            &[
                "run",
                "--command=browser",
                "org.example.Target",
                "--app=https://example.org/",
                "",
            ],
            &[
                "run",
                "--command=browser",
                "org.example.Target",
                "--app=https://example.org/",
                "%u",
            ],
            &[
                "run",
                "--command=browser",
                "org.example.Target",
                "--app=https://example.org/",
            ],
            // ... and the caller's own, as GLib or Noctalia split them
            &[
                "run",
                r#"--command=bash" org.example.Target -c "echo done"#,
                "org.example.Caller",
                "arg",
            ],
            // lines no portal writes, and what is not a run
            &["run", "--user", "--command=bash", "org.example.Target", "-c", "x"],
            &["run", "org.example.Target", "x"],
            &["install", "org.example.Target"],
        ] {
            assert_eq!(check(a), Ok(()), "{:?}", a);
        }
        // the autostart entry the generator would use: config home first
        std::fs::create_dir_all(t.0.join("xdg/autostart")).unwrap();
        std::fs::write(
            t.0.join("xdg/autostart/org.other.App.desktop"),
            entry(
                "org.other.App",
                "flatpak run --command=o org.other.App",
                "X-XDP-Autostart=org.other.App\n",
            ),
        )
        .unwrap();
        assert_eq!(check(&["run", "--command=o", "org.other.App"]), Ok(()));
        std::fs::write(
            au.join("org.other.App.desktop"),
            entry(
                "org.other.App",
                "flatpak run --command=p org.other.App",
                "X-XDP-Autostart=org.other.App\n",
            ),
        )
        .unwrap();
        assert!(check(&["run", "--command=o", "org.other.App"]).is_err());
        assert_eq!(check(&["run", "--command=p", "org.other.App"]), Ok(()));
        // no directories: nothing matches
        let none = EntryDirs::default();
        let a = os(&["run", "--command=target-bin", "org.example.Target", "--background"]);
        assert!(check_portal_line(&a, &classify(&a), &none).is_err());
    }

    fn cfg(store: &str, indexes: Vec<String>) -> Config {
        Config {
            schema_version: 1,
            flatnix_run: "/x/flatnix-run".into(),
            real_flatpak: None,
            indexes,
            deferred: vec![],
            nix_instantiate: String::new(),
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
        // the listing has what lookup finds for that user, in id order
        let listed = |u| indexed_apps(&c.indexes, &store, u, &mut |_| {});
        let ids = |m: BTreeMap<String, Option<String>>| m.into_keys().collect::<Vec<_>>();
        assert_eq!(ids(listed(None)), ["org.example.App", "org.example.Dup"]);
        assert_eq!(
            ids(listed(Some("bob"))),
            ["org.example.App", "org.example.Bob", "org.example.Dup"]
        );
        assert_eq!(listed(None)["org.example.Dup"], None);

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
            crate::test_skip("no sleep(1) in this build environment");
            return;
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
        let out = crate::inspect::ps(&os(&["--columns=instance,application,child-pid"]), rt, false).unwrap();
        assert_eq!(out, format!("17\torg.example.App\t{}\n", pid));
        assert!(crate::inspect::ps(&os(&["--columns=instance,bogus"]), rt, false).is_err());
        // a forged instance naming a non-sandbox process is not killed
        assert!(kill(&os(&["org.example.App"]), rt, &mut |_| {}).is_err());
        assert!(alive(pid));
        assert!(kill(&os(&["org.example.Nope"]), rt, &mut |_| {}).is_err());
        assert!(kill(&os(&[]), rt, &mut |_| {}).is_err());
        let _ = child.kill();
        let _ = child.wait();
    }
}
