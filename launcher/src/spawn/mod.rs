// SPDX-License-Identifier: GPL-3.0-or-later
//
//! flatnix-spawn: the `FLATPAK` program of flatpak-portal
//! (org.freedesktop.portal.Flatpak; docs/spawn.md). flatpak-portal resolves
//! the caller, validates its fds, renders the Spawn call as a
//! `flatpak run …` command line and starts `$FLATPAK` with the caller
//! instance's `run-environ` as environment. This program then:
//!
//!   * for callers that are not flatnix instances (no FLATNIX_INSTANCE_ID
//!     and no --runtime=org.flatnix.Platform): execs the configured real
//!     `flatpak` with argv, environment and fds unchanged, or exits 125;
//!   * for a call with only one of the two markers: exits 125;
//!   * for flatnix callers: parses the request as data (request.rs),
//!     re-identifies the caller (identity.rs), applies the caller's spawn
//!     access and narrows its permissions (policy.rs), checks every expose
//!     fd (expose.rs) and builds the sub-sandbox in-process with the
//!     launcher's code (run::sub), then supervises it like flatnix-run.
//!
//! It never runs a program the caller names on the host (I10), never puts
//! caller data into a host process environment or an option position
//! (I11), and fails closed with exit 125/126 (I12).

pub mod envfd;
pub mod expose;
pub mod identity;
pub mod policy;
pub mod record;
pub mod request;
pub mod sys;

use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;

use serde::Deserialize;

use crate::profile::Profile;
use crate::run::sub::{self, PidMode, SubSandbox};
use crate::run::Outcome;
use crate::util::{self, Error, Result};

/// Most fds the payload may inherit from the caller (the Spawn fd map).
pub const MAX_INHERITED_FDS: usize = 256;

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    pub schema_version: u32,
    /// The real `flatpak` for non-flatnix callers, or null.
    pub real_flatpak: Option<String>,
    /// Live sub-instances per top-level instance.
    pub max_instances: usize,
}

impl Config {
    pub fn load(path: &str) -> Result<Config> {
        if !path.starts_with('/') {
            return Err(Error::usage("--flatnix-config must be an absolute path"));
        }
        let data = std::fs::read_to_string(path).map_err(|e| Error::usage(format!("{}: {}", path, e)))?;
        let c: Config = serde_json::from_str(&data).map_err(|e| Error::usage(format!("{}: {}", path, e)))?;
        if c.schema_version != 1 {
            return Err(Error::usage(format!("{}: unsupported schemaVersion", path)));
        }
        if let Some(f) = &c.real_flatpak {
            if !f.starts_with('/') || f.contains('\0') {
                return Err(Error::usage(format!("{}: realFlatpak must be absolute", path)));
            }
        }
        if c.max_instances == 0 {
            return Err(Error::usage(format!("{}: maxInstances must be positive", path)));
        }
        Ok(c)
    }
}

/// The command line flatnix-spawn itself understands, before `--`.
#[derive(Debug, Clone, PartialEq)]
pub struct Cli {
    pub config: String,
    pub print: bool,
    /// Everything after `--` (what flatpak-portal passed: `run …`).
    pub rest: Vec<Vec<u8>>,
}

/// `--flatnix-config=<path> [--print-bwrap-args] -- <rest>`; nothing else.
pub fn parse_cli(args: &[OsString]) -> Result<Cli> {
    let mut config = None;
    let mut print = false;
    for (i, a) in args.iter().enumerate() {
        let b = a.as_bytes();
        if b == b"--" {
            let config = config.ok_or_else(|| Error::usage("--flatnix-config is required"))?;
            return Ok(Cli {
                config,
                print,
                rest: args[i + 1..].iter().map(|a| a.as_bytes().to_vec()).collect(),
            });
        }
        if let Some(p) = b.strip_prefix(b"--flatnix-config=") {
            if config.is_some() {
                return Err(Error::usage("--flatnix-config given twice"));
            }
            config = Some(String::from_utf8(p.to_vec()).map_err(|_| Error::usage("config path is not UTF-8"))?);
        } else if b == b"--print-bwrap-args" {
            print = true;
        } else {
            return Err(Error::usage(format!("unexpected argument {:?}", a)));
        }
    }
    Err(Error::usage("missing --"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Not a flatnix caller: exec the real flatpak.
    PassThrough,
    /// A flatnix caller.
    Flatnix,
    /// Exactly one marker: refused.
    Mixed,
}

/// The pass-through decision (docs/spawn.md 4.1). The runtime marker counts
/// only among the options before the ref, where flatpak-portal puts it.
pub fn route(env_has_id: bool, rest: &[Vec<u8>]) -> Route {
    let mut rt = false;
    if rest.first().map(|a| a.as_slice()) == Some(b"run") {
        for a in &rest[1..] {
            if !a.starts_with(b"--") {
                break;
            }
            if a.as_slice() == format!("--runtime={}", request::FLATNIX_RUNTIME).as_bytes() {
                rt = true;
            }
        }
    }
    match (env_has_id, rt) {
        (false, false) => Route::PassThrough,
        (true, true) => Route::Flatnix,
        _ => Route::Mixed,
    }
}

/// execv the real flatpak with `[flatpak, rest…]`; environment and fds are
/// inherited unchanged. Returns only on failure.
pub fn pass_through(real: &str, rest: &[Vec<u8>]) -> Error {
    let mut cargs: Vec<CString> = Vec::with_capacity(rest.len() + 1);
    match CString::new(real) {
        Ok(c) => cargs.push(c),
        Err(_) => return Error::usage("realFlatpak contains NUL"),
    }
    for a in rest {
        match CString::new(a.clone()) {
            Ok(c) => cargs.push(c),
            Err(_) => return Error::usage("argument contains NUL"),
        }
    }
    let mut ptrs: Vec<*const libc::c_char> = cargs.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    // SAFETY: valid NUL-terminated argv; environ is the process's own.
    unsafe { libc::execv(ptrs[0], ptrs.as_ptr()) };
    Error::setup(format!("execv {}: {}", real, std::io::Error::last_os_error()))
}

fn utf8(what: &str, v: Vec<u8>) -> Result<String> {
    String::from_utf8(v).map_err(|_| Error::usage(format!("{} is not valid UTF-8", what)))
}

/// The pid namespace a request's sub-instance gets.
fn pid_mode(req: &request::Request) -> PidMode {
    if req.parent_share_pids {
        PidMode::Share
    } else if req.parent_expose_pids {
        PidMode::Expose
    } else {
        PidMode::New
    }
}

/// The rules on a request that depend only on the caller's record: its
/// `spawn` access, no relaunch from a sub-sandbox, and
/// `--parent-share-pids` for relaunches only.
pub fn admit(req: &request::Request, rec: &record::Record) -> Result<()> {
    if !policy::access_allows(rec.spawn, req) {
        let hint = if req.is_relaunch() {
            ". Relaunches (Spawn without SANDBOX, e.g. pressure-vessel) need security.flatnix.apps.<name>.spawn = \"all\""
        } else {
            " (security.flatnix.apps.<name>.spawn)"
        };
        return Err(Error::usage(format!(
            "{}: spawn access {:?} does not allow this request{}",
            rec.app_id, rec.spawn, hint
        )));
    }
    if req.is_relaunch() && rec.kind == record::Kind::SubSandbox {
        return Err(Error::usage("a sub-sandbox cannot relaunch its app"));
    }
    if req.parent_share_pids && !req.is_relaunch() {
        return Err(Error::usage("--parent-share-pids is not accepted for sub-sandboxes"));
    }
    Ok(())
}

/// The rules on a request that depend on the caller's profile (the one
/// its record names): a sub-instance cannot join the pid namespace of an
/// app that allows user namespaces (I4; `run::sub::check_pid_mode`, which
/// the builders check again). Returns the pid namespace mode.
pub fn admit_profile(req: &request::Request, profile: &Profile) -> Result<PidMode> {
    let mode = pid_mode(req);
    sub::check_pid_mode(profile, mode)?;
    Ok(mode)
}

/// Run a flatnix caller's request. Returns the outcome to execute (or the
/// dry-run output); the new instance's record is written before.
pub fn handle(cfg: &Config, rest: &[Vec<u8>], dry: bool) -> Result<Outcome> {
    let env_id = std::env::var("FLATNIX_INSTANCE_ID").ok();
    let env_rt = std::env::var("XDG_RUNTIME_DIR").ok();
    handle_in(
        &identity::Host::system(),
        cfg,
        rest,
        dry,
        env_id.as_deref(),
        env_rt.as_deref(),
    )
}

/// `handle` with the host's directories and the environment given.
fn handle_in(
    host: &identity::Host,
    cfg: &Config,
    rest: &[Vec<u8>],
    dry: bool,
    env_id: Option<&str>,
    env_rt: Option<&str>,
) -> Result<Outcome> {
    if rest.first().map(|a| a.as_slice()) != Some(b"run") {
        return Err(Error::usage("expected `run`"));
    }
    let req = request::parse(&rest[1..])?;
    crate::debug(&format!(
        "request: app={} sandbox={} sockets={:?} devices={:?} network={:?} exposes={}+{}",
        req.app_id,
        req.sandbox,
        req.sockets,
        req.devices,
        req.network,
        req.bind_fds.len(),
        req.ro_bind_fds.len()
    ));
    for fd in req.option_fds() {
        if !sys::fd_is_open(fd) {
            return Err(Error::usage(format!("option fd {} is not open", fd)));
        }
    }
    let caller = identity::identify_in(host, &req, env_id, env_rt)?;
    let rec = &caller.record;
    admit(&req, rec)?;
    // the profile the caller was started from
    let profile = caller_profile(rec)?;
    let pid_mode = admit_profile(&req, &profile)?;
    // Counting the live sub-instances and writing the new one's record is
    // one step under an exclusive lock, held until `commit` (or an error)
    // returns: concurrent requests cannot all see the old count.
    let _count_lock = if dry {
        None
    } else {
        Some(record::lock(&caller.real_rt)?)
    };
    if !dry {
        // stale instances of killed launchers (as flatnix-run does)
        crate::run::instance::gc(&crate::run::instance::instances_dir(&caller.real_rt));
        record::gc(&caller.real_rt);
    }
    let n = record::count_children(&caller.real_rt, &rec.root, cfg.max_instances);
    if n >= cfg.max_instances {
        return Err(Error::usage(format!(
            "{} live sub-instances of instance {}: limit {} reached",
            n, rec.root, cfg.max_instances
        )));
    }

    if req.is_relaunch() {
        return commit(handle_relaunch(&req, &caller, &profile, pid_mode, dry), &caller.real_rt);
    }

    // permissions
    let (cs, ck, cd, cf) = rec.allowed.masks()?;
    let callerg = policy::Grants {
        shares: cs,
        sockets: ck,
        devices: cd,
        features: cf,
    };
    let grants = policy::sandbox_grants(&req, &callerg);
    if !policy::narrower(&grants, &callerg) || !policy::seccomp_subset(&policy::sub_seccomp(&grants), &rec.seccomp) {
        return Err(Error::setup(
            "internal: sub-sandbox would not be narrower than its caller",
        ));
    }

    // environment
    let mut env = Vec::new();
    if let Some(fd) = req.env_fd {
        for (k, v) in envfd::read(fd)? {
            env.push((utf8("--env-fd name", k)?, utf8("--env-fd value", v)?));
        }
    }

    // exposes
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let closure = crate::run::read_store_closure(&profile)?;
    let mut exposes = Vec::new();
    for (fds, writable) in [(&req.bind_fds, true), (&req.ro_bind_fds, false)] {
        for fd in fds {
            // Read-only exposes of store paths in the caller's closure (zypak
            // exposes its ZYPAK_LD_PRELOAD libraries) are already mounted in
            // the sub-sandbox: checked, then skipped (docs/spawn.md 5.7).
            if !writable && expose::store_path_of(*fd).is_some() {
                expose::check_store(*fd, &caller.root, &closure)?;
                continue;
            }
            exposes.push(expose::check(*fd, writable, &caller.root, rec, &caller.mounts, uid)?);
        }
    }

    // command and cwd (after `--`; argv[0] never starts with '-')
    let (command, args) = command_and_args(&req, &profile)?;
    let cwd = match &req.cwd {
        Some(c) => Some(utf8("--cwd", c.clone())?),
        None => None,
    };

    let notify_fd = match req.instance_id_fd {
        Some(fd) => Some(sys::dup_cloexec(fd).map_err(|e| Error::usage(e.to_string()))?),
        None => None,
    };
    // Option fds are consumed here: they must not reach the payload.
    for fd in req.option_fds() {
        sys::close(fd);
    }
    let inherited = sys::inherited_fds();
    if inherited.len() > MAX_INHERITED_FDS {
        return Err(Error::usage(format!("more than {} inherited fds", MAX_INHERITED_FDS)));
    }
    crate::debug(&format!("payload inherits fds {:?}", inherited));

    if !dry && !sys::pidfd_alive(&caller.pidfd) {
        return Err(Error::usage("the caller sandbox exited"));
    }
    let res = sub::prepare_sandbox(SubSandbox {
        dry,
        profile: &profile,
        caller_id: &caller.id,
        caller_root_id: &rec.root,
        caller_proc_root: &caller.root,
        caller_pid: caller.child_pid,
        caller_pidfd: &caller.pidfd,
        grants,
        clear_env: req.clear_env,
        env,
        unset_env: req.unset_env.clone(),
        exposes,
        caller_exports: &rec.exports,
        pid_mode,
        cwd,
        command,
        args,
        notify_fd,
    });
    commit(res, &caller.real_rt)
}

/// Write the record of a sub-instance that is about to start (it then
/// counts for `maxInstances`) and have the supervisor remove it at exit.
fn commit(res: Result<(Outcome, Option<record::Record>)>, real_rt: &str) -> Result<Outcome> {
    match res? {
        (Outcome::Exec(mut l), Some(r)) => {
            l.cleanup.push(record::write(real_rt, &r)?);
            Ok(Outcome::Exec(l))
        }
        (o, _) => Ok(o),
    }
}

/// The caller's profile (a store path named by its record) and its command.
fn caller_profile(rec: &record::Record) -> Result<Profile> {
    if util::store_root(&rec.profile).is_none() {
        return Err(Error::usage("the caller's profile is not a store path"));
    }
    let profile = Profile::load(&rec.profile).map_err(Error::usage)?;
    if profile.app_id != rec.app_id {
        return Err(Error::usage("the caller's profile is for another app"));
    }
    Ok(profile)
}

/// `argv[0]` and the arguments: `--command=` (never starting with '-') or the
/// profile's `command.default`, then the request's arguments.
fn command_and_args(req: &request::Request, profile: &Profile) -> Result<(Vec<u8>, Vec<Vec<u8>>)> {
    let (command, mut args) = match &req.command {
        Some(c) => (c.clone(), Vec::new()),
        None => {
            let d = &profile.command.default;
            let Some(first) = d.first() else {
                return Err(Error::usage("no --command and the profile has no command.default"));
            };
            (
                first.as_bytes().to_vec(),
                d[1..].iter().map(|s| s.as_bytes().to_vec()).collect(),
            )
        }
    };
    if command.is_empty() || command[0] == b'-' {
        return Err(Error::usage("the command must not be empty or start with '-'"));
    }
    args.extend(req.args.iter().cloned());
    Ok((command, args))
}

/// Relaunch mode (docs/spawn.md 5.3): the caller's profile launched again
/// by the launcher's normal code, with the request's modifiers.
fn handle_relaunch(
    req: &request::Request,
    caller: &identity::Caller,
    profile: &Profile,
    pid_mode: PidMode,
    dry: bool,
) -> Result<(Outcome, Option<record::Record>)> {
    let rec = &caller.record;
    let mut env = Vec::new();
    if let Some(fd) = req.env_fd {
        for (k, v) in envfd::read(fd)? {
            env.push((utf8("--env-fd name", k)?, utf8("--env-fd value", v)?));
        }
    }
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let mut exposes = Vec::new();
    for (fds, writable) in [(&req.bind_fds, true), (&req.ro_bind_fds, false)] {
        for fd in fds {
            exposes.push(expose::check(*fd, writable, &caller.root, rec, &caller.mounts, uid)?);
        }
    }
    let usr = match req.usr_fd {
        Some(fd) => Some(expose::check_tree(
            fd,
            "usr-fd",
            &caller.root,
            rec,
            &caller.mounts,
            uid,
        )?),
        None => None,
    };
    let app = match (req.app_fd, req.empty_app) {
        (Some(fd), _) => crate::run::relaunch::App::Tree(expose::check_tree(
            fd,
            "app-fd",
            &caller.root,
            rec,
            &caller.mounts,
            uid,
        )?),
        (None, true) => crate::run::relaunch::App::Empty,
        (None, false) => crate::run::relaunch::App::None,
    };
    let (command, args) = command_and_args(req, profile)?;
    let cwd = match &req.cwd {
        Some(c) => Some(utf8("--cwd", c.clone())?),
        None => None,
    };
    let notify_fd = match req.instance_id_fd {
        Some(fd) => Some(sys::dup_cloexec(fd).map_err(|e| Error::usage(e.to_string()))?),
        None => None,
    };
    for fd in req.option_fds() {
        sys::close(fd);
    }
    let inherited = sys::inherited_fds();
    if inherited.len() > MAX_INHERITED_FDS {
        return Err(Error::usage(format!("more than {} inherited fds", MAX_INHERITED_FDS)));
    }
    if !dry && !sys::pidfd_alive(&caller.pidfd) {
        return Err(Error::usage("the caller sandbox exited"));
    }
    crate::run::prepare_relaunch(
        &rec.profile,
        dry,
        crate::run::relaunch::Relaunch {
            caller_id: &caller.id,
            caller_root_id: &rec.root,
            caller_proc_root: &caller.root,
            caller_pid: caller.child_pid,
            caller_pidfd: &caller.pidfd,
            clear_env: req.clear_env,
            env,
            unset_env: req.unset_env.clone(),
            no_network: req.network == Some(false),
            exposes,
            pid_mode,
            cwd,
            command,
            args,
            notify_fd,
            usr,
            app,
        },
    )
}

/// `flatnix-spawn --help`.
pub const USAGE: &str = "usage:
  flatnix-spawn --flatnix-config=<config.json> [--print-bwrap-args] -- run [<options>...] <ref> [<args>...]
  flatnix-spawn --version | --help

flatpak-portal's FLATPAK program (docs/spawn.md): it starts the sub-sandboxes
that sandboxed apps request with org.freedesktop.portal.Flatpak.Spawn. Not for
direct use.
";

/// The whole program; returns an exit code (or does not return).
pub fn main(args: Vec<OsString>) -> i32 {
    crate::set_program("flatnix-spawn");
    // only as the first argument: everything after `--` is the request's
    match args.first().and_then(|a| a.to_str()) {
        Some("--help" | "-h") => {
            crate::out::print(USAGE);
            return 0;
        }
        Some("--version") => {
            crate::out::println(&format!("flatnix-spawn {}", crate::VERSION));
            return 0;
        }
        _ => {}
    }
    let fail = |e: Error| {
        crate::error(&e.to_string());
        e.code
    };
    let cli = match parse_cli(&args) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let cfg = match Config::load(&cli.config) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let env_has_id = std::env::var_os("FLATNIX_INSTANCE_ID").is_some();
    match route(env_has_id, &cli.rest) {
        Route::PassThrough => {
            return match &cfg.real_flatpak {
                Some(real) => fail(pass_through(real, &cli.rest)),
                None => fail(Error::usage(
                    "Spawn from a caller that is not a flatnix instance, and no real flatpak is configured",
                )),
            };
        }
        Route::Mixed => {
            return fail(Error::usage(
                "refusing a request with only one of the flatnix markers (FLATNIX_INSTANCE_ID, --runtime=org.flatnix.Platform)",
            ))
        }
        Route::Flatnix => {}
    }
    crate::set_debug_from_env();
    match handle(&cfg, &cli.rest, cli.print) {
        Ok(Outcome::Printed(d)) => {
            let mut out = String::new();
            for a in &d.bwrap {
                out.push_str(a);
                out.push('\n');
            }
            crate::out::print(&out);
            0
        }
        Ok(Outcome::Exec(l)) => fail(crate::run::supervise::run(*l)),
        Err(e) => fail(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }
    fn b(v: &[&str]) -> Vec<Vec<u8>> {
        v.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    #[test]
    fn cli_prefix() {
        let c = parse_cli(&os(&["--flatnix-config=/c.json", "--", "run", "--sandbox"])).unwrap();
        assert_eq!(c.config, "/c.json");
        assert_eq!(c.rest, b(&["run", "--sandbox"]));
        assert!(parse_cli(&os(&["--", "run"])).is_err());
        assert!(parse_cli(&os(&["--flatnix-config=/c.json", "run"])).is_err());
        assert!(parse_cli(&os(&["--flatnix-config=/c.json", "--bogus", "--", "run"])).is_err());
        assert!(parse_cli(&os(&["--flatnix-config=/a", "--flatnix-config=/b", "--"])).is_err());
        // whatever follows `--` is not ours, even `--flatnix-config`
        let c = parse_cli(&os(&["--flatnix-config=/c.json", "--", "--flatnix-config=/x"])).unwrap();
        assert_eq!(c.rest, b(&["--flatnix-config=/x"]));
    }

    #[test]
    fn routing_table() {
        let flatnix = b(&[
            "run",
            "--sandbox",
            "--runtime=org.flatnix.Platform",
            "org.example.App/x86_64/stable",
        ]);
        let real = b(&[
            "run",
            "--sandbox",
            "--runtime=org.freedesktop.Platform",
            "org.example.App/x86_64/stable",
        ]);
        // marker as a payload argument (after the ref) does not count
        let smuggled = b(&[
            "run",
            "--runtime=org.freedesktop.Platform",
            "org.example.App/x86_64/stable",
            "--runtime=org.flatnix.Platform",
        ]);
        assert_eq!(route(true, &flatnix), Route::Flatnix);
        assert_eq!(route(false, &real), Route::PassThrough);
        assert_eq!(route(false, &smuggled), Route::PassThrough);
        assert_eq!(route(false, &flatnix), Route::Mixed);
        assert_eq!(route(true, &real), Route::Mixed);
        assert_eq!(route(true, &smuggled), Route::Mixed);
        assert_eq!(route(false, &b(&["update"])), Route::PassThrough);
    }

    #[test]
    fn config_rules() {
        let d = std::env::temp_dir().join(format!("flatnix-spawncfg-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let w = |name: &str, s: &str| {
            let p = d.join(name);
            std::fs::write(&p, s).unwrap();
            p.to_str().unwrap().to_string()
        };
        assert!(Config::load(&w("ok", r#"{"schemaVersion":1,"realFlatpak":null,"maxInstances":256}"#)).is_ok());
        assert!(Config::load(&w(
            "rel",
            r#"{"schemaVersion":1,"realFlatpak":"flatpak","maxInstances":1}"#
        ))
        .is_err());
        assert!(Config::load(&w("zero", r#"{"schemaVersion":1,"realFlatpak":null,"maxInstances":0}"#)).is_err());
        assert!(Config::load(&w(
            "extra",
            r#"{"schemaVersion":1,"realFlatpak":null,"maxInstances":1,"x":1}"#
        ))
        .is_err());
        assert!(Config::load("relative.json").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    fn req(a: &[&str]) -> request::Request {
        let mut v = b(a);
        v.push(b"org.example.App/x86_64/stable".to_vec());
        request::parse(&v).unwrap()
    }

    fn rec(kind: record::Kind, spawn: record::Access) -> record::Record {
        let mut r = record::tests_support::sample("42");
        r.kind = kind;
        r.spawn = spawn;
        r
    }

    fn err<T>(r: Result<T>) -> String {
        let Err(e) = r else { panic!("accepted") };
        assert_eq!(e.code, util::EXIT_USAGE, "{}", e.msg);
        e.msg
    }

    const RELAUNCH: &[&str] = &["--unshare=network", "--app-path="];
    const SHARE: &[&str] = &["--unshare=network", "--parent-pid=9", "--parent-share-pids"];
    const SANDBOX_SHARE: &[&str] = &[
        "--sandbox",
        "--unshare=network",
        "--parent-pid=9",
        "--parent-share-pids",
    ];

    /// A sub-sandbox may not relaunch its app (that would leave its
    /// narrowed permissions for the app's), and `--parent-share-pids` is
    /// for relaunches only; the same requests from a top-level instance
    /// are admitted.
    #[test]
    fn admit_by_kind() {
        use record::{Access, Kind};
        let sub = rec(Kind::SubSandbox, Access::All);
        let app = rec(Kind::App, Access::All);
        for r in [RELAUNCH, SHARE] {
            assert_eq!(err(admit(&req(r), &sub)), "a sub-sandbox cannot relaunch its app");
            assert!(admit(&req(r), &app).is_ok());
            assert!(admit(&req(r), &rec(Kind::Relaunch, Access::All)).is_ok());
        }
        for r in [&sub, &app] {
            assert_eq!(
                err(admit(&req(SANDBOX_SHARE), r)),
                "--parent-share-pids is not accepted for sub-sandboxes"
            );
        }
        assert!(admit(&req(&["--sandbox", "--unshare=network"]), &sub).is_ok());
        assert!(admit(
            &req(&[
                "--sandbox",
                "--unshare=network",
                "--parent-pid=9",
                "--parent-expose-pids"
            ]),
            &sub
        )
        .is_ok());
    }

    #[test]
    fn admit_by_access() {
        use record::{Access, Kind};
        let sb = req(&["--sandbox", "--unshare=network"]);
        assert_eq!(
            err(admit(&sb, &rec(Kind::App, Access::None))),
            "org.example.App: spawn access None does not allow this request (security.flatnix.apps.<name>.spawn)"
        );
        let m = err(admit(&req(RELAUNCH), &rec(Kind::App, Access::Sandbox)));
        assert!(
            m.starts_with("org.example.App: spawn access Sandbox does not allow this request. Relaunches"),
            "{}",
            m
        );
        assert!(admit(&sb, &rec(Kind::App, Access::Sandbox)).is_ok());
    }

    /// I4: a request that joins the caller's pid namespace is refused for
    /// an app whose profile allows user namespaces.
    #[test]
    fn admit_profile_userns() {
        const EX1: &str = include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json");
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        let plain = Profile::from_json(&v.to_string()).unwrap();
        v["options"]["userNamespaces"] = serde_json::json!(true);
        let userns = Profile::from_json(&v.to_string()).unwrap();
        let expose = req(&[
            "--sandbox",
            "--unshare=network",
            "--parent-pid=9",
            "--parent-expose-pids",
        ]);
        let share = req(SHARE);
        let new = req(&["--sandbox", "--unshare=network"]);
        for r in [&expose, &share] {
            let m = err(admit_profile(r, &userns));
            assert!(m.contains("allowUserNamespaces") && m.contains("Refused"), "{}", m);
        }
        assert_eq!(admit_profile(&expose, &plain).unwrap(), PidMode::Expose);
        assert_eq!(admit_profile(&share, &plain).unwrap(), PidMode::Share);
        assert_eq!(admit_profile(&new, &userns).unwrap(), PidMode::New);
        assert_eq!(admit_profile(&req(RELAUNCH), &userns).unwrap(), PidMode::New);
    }

    /// `handle` applies `admit` to the record identify found: a relaunch
    /// request from a sub-sandbox's instance is refused there, the same
    /// request from a top-level instance gets past it (to the profile,
    /// which the fake record names but the store does not have).
    #[test]
    fn handle_refuses_a_relaunch_from_a_sub_sandbox() {
        use record::{Access, Kind};
        // SAFETY: getpid has no preconditions.
        let f = identity::tests_support::Fake::new("handle", unsafe { libc::getpid() });
        let cfg = Config {
            schema_version: 1,
            real_flatpak: None,
            max_instances: 4,
        };
        let run = |opts: &[&str]| {
            let mut a = vec!["run", "--runtime=org.flatnix.Platform"];
            a.extend_from_slice(opts);
            a.push("org.example.App/x86_64/stable");
            handle_in(&f.host(), &cfg, &b(&a), true, Some("42"), Some(&f.rt))
        };
        f.record(|r| {
            r.kind = Kind::SubSandbox;
            r.spawn = Access::All;
        });
        assert_eq!(err(run(RELAUNCH)), "a sub-sandbox cannot relaunch its app");
        f.record(|r| r.spawn = Access::All);
        let m = err(run(RELAUNCH));
        assert!(
            m.starts_with("cannot read profile /nix/store/00000000000000000000000000000000-x/p.json"),
            "{}",
            m
        );
        f.record(|r| r.spawn = Access::Sandbox);
        assert!(err(run(RELAUNCH)).contains("does not allow this request"));
    }
}
