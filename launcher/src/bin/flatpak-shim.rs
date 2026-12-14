// SPDX-License-Identifier: GPL-3.0-or-later
//
// The `flatpak` shim (docs/architecture.md 6.15, docs/roadmap-v2.md 0-2).
// Installed as `bin/flatpak` by the modules: a compiled wrapper that runs
//
//   flatpak-shim --flatnix-config=<store json> -- <the caller's argv>
//
// `flatpak run <flatnix app id>` execs flatnix-run with that app's profile
// (if the desktop entry the process was started from, if any, is for that
// app); everything else execs the real flatpak with the caller's argv
// unchanged.
// Without a real flatpak, `ps` and `kill` of flatnix instances are answered
// here and the rest exits 127.

use std::ffi::OsString;
use std::io::IsTerminal;
use std::os::unix::process::CommandExt;
use std::process::Command;

use flatnix::shim::{self, Config, Invocation, Lookup, EXIT_NOT_FOUND, EXIT_REFUSED};

const ME: &str = "flatpak (flatnix shim)";

fn die(code: i32, msg: &str) -> ! {
    eprintln!("{}: {}", ME, msg);
    std::process::exit(code);
}

fn exec(prog: &str, args: &[OsString]) -> ! {
    let e = Command::new(prog).args(args).exec();
    die(EXIT_NOT_FOUND, &format!("cannot execute {}: {}", prog, e));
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
            Some(r) => exec(r, argv),
            None => die(EXIT_NOT_FOUND, &format!("{}, and no real flatpak is installed", why)),
        }
    };
    if cfg.host_flatpak == "yield" && real.is_some() {
        flatnix::debug("shim: hostFlatpak = yield and a real flatpak exists: passing everything through");
        pass("unreachable");
    }
    match shim::classify(argv) {
        Invocation::Run(req) => {
            let user = shim::user_name();
            let mut warn = |m: String| eprintln!("{}: warning: {}", ME, m);
            match shim::lookup(&cfg, &req.app_id, user.as_deref(), &mut warn) {
                Lookup::Found(path, profile) => {
                    let opts = match shim::parse_run_options(&req, &profile) {
                        Ok(o) => o,
                        Err(e) => die(EXIT_REFUSED, &e),
                    };
                    // a portal-written line may carry another app's id in
                    // front of the caller's: the entry it came from decides
                    for entry in shim::launch_origins() {
                        flatnix::debug(&format!("shim: started from {}", entry));
                        if let Err(e) = shim::check_origin(&entry, &req.app_id) {
                            die(EXIT_REFUSED, &e);
                        }
                    }
                    let args = shim::flatnix_run_argv(&path, &opts, &req.args, &profile);
                    flatnix::debug(&format!("shim: {} -> {} {:?}", req.app_id, cfg.flatnix_run, args));
                    exec(&cfg.flatnix_run, &args);
                }
                Lookup::Refused(e) => die(EXIT_REFUSED, &e),
                Lookup::NotFlatnix => pass(&format!("{} is not an installed flatnix app", req.app_id)),
            }
        }
        Invocation::Ps(args) if real.is_none() => {
            match shim::ps(&args, &runtime_dir(), std::io::stdout().is_terminal()) {
                Ok(out) => print!("{}", out),
                Err(e) => die(1, &e),
            }
        }
        Invocation::Kill(args) if real.is_none() => {
            if let Err(e) = shim::kill(&args, &runtime_dir()) {
                die(1, &e);
            }
        }
        _ => pass("only `run` of flatnix apps, `ps` and `kill` are handled without one"),
    }
}
