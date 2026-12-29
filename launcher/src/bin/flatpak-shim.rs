// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The `flatpak` shim (docs/architecture.md 6.15, docs/roadmap-v2.md 0-2).
//! Installed as `bin/flatpak` by the modules: a compiled wrapper that runs
//!
//! ```text
//! flatpak-shim --flatnix-config=<store json> -- <the caller's argv>
//! ```
//!
//! `flatpak run <flatnix app id>` execs flatnix-run with that app's profile
//! (if the desktop entry the process was started from, if any, is for that
//! app); everything else execs the real flatpak with the caller's argv
//! unchanged. An invocation started from a desktop entry that names an app
//! may only be `run` of that app, whoever would handle it; without such an
//! entry, a `run --command=…` line must be one the portals wrote for the
//! requested app. An app id that is also an installed Flatpak goes to the
//! real flatpak.
//! `flatpak info <flatnix app id>` is answered here (inspect.rs), as `run`
//! would be run here. An app that a launcher sandboxes at its first start
//! (deferred.rs) counts as installed while its sandbox is there, and only
//! then: a caller must be able to `run` what the shim says is installed.
//! Without a real flatpak, `list` (the flatnix apps), and
//! `ps` and `kill` of flatnix instances are answered here too, and the rest
//! exits 127.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use flatnix::deferred;
use flatnix::inspect;
use flatnix::shim::{self, Config, Invocation, Lookup, EXIT_NOT_FOUND, EXIT_REFUSED};

const ME: &str = "flatpak (flatnix shim)";

fn die(code: i32, msg: &str) -> ! {
    eprintln!("{}: {}", ME, msg);
    std::process::exit(code);
}

// Whether SIGPIPE was ignored when the process started: recorded before
// Rust's runtime (which ignores it for itself) runs main, and restored for
// the program the shim execs (Command resets it to the default), so that a
// caller's SIG_IGN (systemd units have IgnoreSIGPIPE=yes) reaches it as it
// would without the shim.
static SIGPIPE_IGNORED: AtomicBool = AtomicBool::new(false);

extern "C" fn record_sigpipe() {
    // SAFETY: sigaction(2) only reads the current disposition.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(libc::SIGPIPE, std::ptr::null(), &mut old) == 0 {
            SIGPIPE_IGNORED.store(old.sa_sigaction == libc::SIG_IGN, Ordering::Relaxed);
        }
    }
}

#[used]
#[link_section = ".init_array"]
static RECORD_SIGPIPE: extern "C" fn() = record_sigpipe;

/// Write what the shim answers itself to stdout. A closed pipe ends the
/// shim as it would end flatpak: by SIGPIPE, unless the caller ignored it
/// (then quietly).
fn emit(s: &str) {
    match flatnix::out::write_stdout(s) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
            if !SIGPIPE_IGNORED.load(Ordering::Relaxed) {
                // SAFETY: signal(2) and raise(3) with a valid signal.
                unsafe {
                    libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                    libc::raise(libc::SIGPIPE);
                }
            }
            std::process::exit(0);
        }
        Err(e) => flatnix::out::exit_on_error(&e),
    }
}

/// Exec `prog` with `args` (and `arg0` as `argv[0]` instead of `prog`).
fn exec(prog: &str, arg0: Option<&str>, args: &[OsString]) -> ! {
    let mut cmd = Command::new(prog);
    if let Some(a) = arg0 {
        cmd.arg0(a);
    }
    cmd.args(args);
    if SIGPIPE_IGNORED.load(Ordering::Relaxed) {
        // SAFETY: signal(2) is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                Ok(())
            });
        }
    }
    let e = cmd.exec();
    die(EXIT_NOT_FOUND, &format!("cannot execute {}: {}", prog, e));
}

/// `app_id` in the indexes, else among the apps that a launcher sandboxes
/// at their first start, and what to say if it is in neither. The second
/// lookup runs Nix, so not for an app that the real flatpak answers for
/// (`theirs`).
fn lookup(cfg: &Config, app_id: &str, theirs: bool) -> (Lookup, String) {
    let user = shim::user_name();
    let mut warn = |m: String| eprintln!("{}: warning: {}", ME, m);
    let none = format!("{} is not an installed flatnix app", app_id);
    match shim::lookup(cfg, app_id, user.as_deref(), &mut warn) {
        Lookup::NotFlatnix if !theirs => {
            let apps = deferred::Apps::load(&cfg.deferred(), user.as_deref(), &mut warn);
            let waiting = apps.waiting.iter().find(|w| w.app_id.as_deref() == Some(app_id));
            (
                apps.lookup(&cfg.store_dir, app_id),
                waiting.map_or(none, |w| w.message()),
            )
        }
        l => (l, none),
    }
}

fn runtime_dir() -> String {
    std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|d| d.starts_with('/'))
        // SAFETY: getuid cannot fail.
        .unwrap_or_else(|| format!("/run/user/{}", unsafe { libc::getuid() }))
}

fn main() {
    if std::env::var("FLATNIX_DEBUG").map(|v| v == "1").unwrap_or(false) {
        flatnix::set_debug(true);
    }
    let all: Vec<OsString> = std::env::args_os().skip(1).collect();
    let cfg_path = match (
        all.first().and_then(|a| a.to_str()),
        all.get(1).and_then(|a| a.to_str()),
    ) {
        (Some(a), Some("--")) if a.starts_with("--flatnix-config=") => a["--flatnix-config=".len()..].to_string(),
        _ => die(
            EXIT_REFUSED,
            "usage: flatpak-shim --flatnix-config=<config.json> -- <flatpak arguments> \
             (the modules install it as `flatpak` with its configuration)",
        ),
    };
    let cfg = match Config::load(&cfg_path) {
        Ok(c) => c,
        Err(e) => die(EXIT_REFUSED, &e),
    };
    let argv = &all[2..];
    let self_exe = std::fs::canonicalize("/proc/self/exe")
        .ok()
        .and_then(|p| p.to_str().map(str::to_string));
    let real = shim::real_flatpak(&cfg, std::env::var_os("PATH").as_deref(), self_exe.as_deref());
    flatnix::debug(&format!("shim: real flatpak {:?}", real));
    let pass = |why: &str| -> ! {
        match &real {
            // argv[0] as callers of flatpak give it (the shim's own is the
            // flatpak-shim binary its wrapper runs)
            Some(r) => exec(r, Some("flatpak"), argv),
            None => die(EXIT_NOT_FOUND, &format!("{}, and no real flatpak is installed", why)),
        }
    };
    let inv = shim::classify(argv);
    // the entry a portal-written line came from decides, before anything is
    // run; with no entry that names an app, the line must be one the portals
    // wrote for the requested app
    let dirs = shim::EntryDirs::from_env();
    let origins = shim::launch_origins(&dirs);
    for entry in &origins {
        flatnix::debug(&format!("shim: started from {}", entry));
    }
    match shim::check_launch(&origins, argv, &inv) {
        Ok(true) => {}
        Ok(false) => {
            if let Err(e) = shim::check_portal_line(argv, &inv, &dirs) {
                die(EXIT_REFUSED, &e);
            }
        }
        Err(e) => die(EXIT_REFUSED, &e),
    }
    if cfg.host_flatpak == "yield" && real.is_some() {
        flatnix::debug("shim: hostFlatpak = yield and a real flatpak exists: passing everything through");
        pass("unreachable");
    }
    match inv {
        Invocation::Run(req) => {
            // the same app id installed as a real Flatpak: `flatpak run`
            // means that one (its exported entries and exports/bin call
            // `flatpak run`; flatnix's own entries call flatnix-run)
            let theirs = real
                .as_ref()
                .and_then(|_| shim::installed_flatpak(&req.app_id, dirs.data_home.as_deref()));
            match lookup(&cfg, &req.app_id, theirs.is_some()) {
                (Lookup::Found(path, profile), _) => {
                    if let Some(dir) = theirs {
                        flatnix::debug(&format!(
                            "shim: {} is also a Flatpak installed in {}: the real flatpak runs it",
                            req.app_id, dir
                        ));
                        pass("unreachable");
                    }
                    let opts = match shim::parse_run_options(&req, &profile) {
                        Ok(o) => o,
                        Err(e) => die(EXIT_REFUSED, &e),
                    };
                    let args = shim::flatnix_run_argv(&path, &opts, &req.args, &profile);
                    flatnix::debug(&format!("shim: {} -> {} {:?}", req.app_id, cfg.flatnix_run, args));
                    exec(&cfg.flatnix_run, None, &args);
                }
                (Lookup::Refused(e), _) => die(EXIT_REFUSED, &e),
                (Lookup::NotFlatnix, why) => pass(&why),
            }
        }
        Invocation::Info(args) => {
            let Some(app_id) = inspect::info_app_id(&args) else {
                pass("`info` without a flatnix app id is not handled");
            };
            // as for `run`: an installed Flatpak of the same id is the real
            // flatpak's
            let theirs = real.is_some() && shim::installed_flatpak(&app_id, dirs.data_home.as_deref()).is_some();
            match lookup(&cfg, &app_id, theirs) {
                (Lookup::Found(path, profile), _) => {
                    if theirs {
                        pass("unreachable");
                    }
                    let req = match inspect::parse_info("flatpak", &args) {
                        Ok(r) => r,
                        Err(e) => die(1, &e),
                    };
                    match inspect::info(&req, &path, &profile) {
                        Ok(out) => emit(&out),
                        Err(e) => die(e.code, &e.msg),
                    }
                }
                (Lookup::Refused(e), _) => die(EXIT_REFUSED, &e),
                (Lookup::NotFlatnix, why) => pass(&why),
            }
        }
        Invocation::List(args) if real.is_none() => {
            let cols = match inspect::parse_list("flatpak", &args) {
                Ok(c) => c,
                Err(e) => die(1, &e),
            };
            if cols.is_empty() {
                return;
            }
            let user = shim::user_name();
            let mut warn = |m: String| eprintln!("{}: warning: {}", ME, m);
            // callers take a row for an app that they can `run`
            let mut deferred = deferred::Apps::load(&cfg.deferred(), user.as_deref(), &mut warn);
            deferred.waiting.clear();
            let out = inspect::list(
                &cfg.indexes,
                &cfg.store_dir,
                user.as_deref(),
                &deferred,
                &cols,
                std::io::stdout().is_terminal(),
                &mut warn,
            );
            emit(&out);
        }
        Invocation::Ps(args) if real.is_none() => {
            match inspect::ps(&args, &runtime_dir(), std::io::stdout().is_terminal()) {
                Ok(out) => emit(&out),
                Err(e) => die(1, &e),
            }
        }
        Invocation::Kill(args) if real.is_none() => {
            let mut warn = |m: String| eprintln!("{}: warning: {}", ME, m);
            if let Err(e) = shim::kill(&args, &runtime_dir(), &mut warn) {
                die(1, &e);
            }
        }
        _ => pass("only `run` and `info` of flatnix apps, `list`, `ps` and `kill` are handled without one"),
    }
}
