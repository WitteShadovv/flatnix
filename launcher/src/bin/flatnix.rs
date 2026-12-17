// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix: inspect the installed flatnix apps (inspect.rs). The modules
// install it with its configuration (modules/app-index.nix `command`):
//
//   flatnix --flatnix-config=<store json> -- <arguments>
//
// Without a configuration it reads the system's: /etc/flatnix/apps.json and
// /etc/flatnix/report.txt. It only reads; it never starts an app.

use std::ffi::OsString;
use std::io::IsTerminal;

use flatnix::inspect::{self, CommandConfig};
use flatnix::run;
use flatnix::shim::{self, Lookup};
use flatnix::util::{Error, EXIT_USAGE};

const USAGE: &str = "usage:
  flatnix list [--columns=COLUMN,...]
  flatnix info [--show-permissions] [--file-access PATH] [-r|--show-ref] [-l|--show-location]
               [--show-runtime] <appId>
  flatnix report [--json]
  flatnix --version | --help
";

const HELP_EXTRA: &str = "
  list     the flatnix apps installed for you (from the app indexes);
           columns: name,application,version,branch,arch,runtime,ref,installation,profile
  info     an app's summary; --show-permissions prints the permissions a
           launch applies (as `flatpak info --show-permissions`), and
           --file-access PATH whether the app sees PATH: hidden, read-only
           or read-write (as `flatpak info --file-access`)
  report   the flatnix report of the installed configuration (which
           packages are sandboxed, how and why); --json: report.json

exit status: 0 on success, 1 when an app or report is not found, 125 on a
bad command line or profile.
";

fn die(code: i32, msg: &str) -> ! {
    eprintln!("flatnix: {}", msg);
    std::process::exit(code);
}

/// A command-line error of inspect.rs (its messages name the command).
fn usage_error(msg: &str) -> ! {
    eprint!("{}\n{}", msg, USAGE);
    std::process::exit(EXIT_USAGE);
}

fn emit(s: &str) {
    match inspect::write_stdout(s) {
        Ok(()) => {}
        // a reader that went away (`flatnix list | head -1`)
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => die(1, &format!("cannot write to stdout: {}", e)),
    }
}

fn warn(m: String) {
    eprintln!("flatnix: warning: {}", m);
}

/// The profile of `app_id`: from the app indexes (as the flatpak shim
/// finds it), else from `$XDG_DATA_DIRS` (as `flatnix-run
/// --show-permissions` does; a wrapper installed in a profile the indexes
/// do not cover). Either way it must resolve into the store.
fn find(cfg: &CommandConfig, app_id: &str) -> Result<(String, flatnix::profile::Profile), Error> {
    let user = shim::user_name();
    match shim::lookup_in(&cfg.indexes, &cfg.store_dir, app_id, user.as_deref(), &mut warn) {
        Lookup::Found(path, p) => return Ok((path, *p)),
        Lookup::Refused(e) => return Err(Error::usage(e)),
        Lookup::NotFlatnix => {}
    }
    let dirs = run::info::profile_dirs(std::env::var("XDG_DATA_DIRS").ok().as_deref());
    let path =
        run::info::find_profile(app_id, &dirs, &|p: &str| shim::in_store_dir(&cfg.store_dir, p)).map_err(|e| {
            Error {
                code: 1,
                msg: if e.msg.starts_with("no flatnix app") {
                    format!(
                        "no flatnix app {} is installed for you (not in {}, nor as flatnix/{}.profile.json in {})",
                        app_id,
                        cfg.indexes.join(", "),
                        app_id,
                        dirs.join(":")
                    )
                } else {
                    e.msg
                },
            }
        })?;
    let p = flatnix::profile::Profile::load(&path).map_err(Error::usage)?;
    if p.app_id != app_id {
        return Err(Error::usage(format!(
            "the profile {} is for {}, not {}",
            path, p.app_id, app_id
        )));
    }
    Ok((path, p))
}

fn main() {
    if std::env::var("FLATNIX_DEBUG").map(|v| v == "1").unwrap_or(false) {
        flatnix::set_debug(true);
    }
    let all: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (cfg, args) = match (
        all.first().and_then(|a| a.to_str()),
        all.get(1).and_then(|a| a.to_str()),
    ) {
        (Some(a), Some("--")) if a.starts_with("--flatnix-config=") => {
            match CommandConfig::load(&a["--flatnix-config=".len()..]) {
                Ok(c) => (c, &all[2..]),
                Err(e) => die(EXIT_USAGE, &e),
            }
        }
        _ => (CommandConfig::default(), &all[..]),
    };
    let Some(cmd) = args.first().and_then(|a| a.to_str()) else {
        eprint!("{}", USAGE);
        std::process::exit(EXIT_USAGE);
    };
    let rest = &args[1..];
    match cmd {
        "--version" | "-V" => emit(&format!("flatnix {}\n", flatnix::VERSION)),
        "--help" | "-h" | "help" => emit(&format!("{}{}", USAGE, HELP_EXTRA)),
        "list" => {
            let cols = match inspect::parse_list("flatnix", rest) {
                Ok(c) => c,
                Err(e) => usage_error(&e),
            };
            let user = shim::user_name();
            let out = inspect::list(
                &cfg.indexes,
                &cfg.store_dir,
                user.as_deref(),
                &cols,
                std::io::stdout().is_terminal(),
                &mut warn,
            );
            emit(&out);
        }
        "info" => {
            let req = match inspect::parse_info("flatnix", rest) {
                Ok(r) => r,
                Err(e) => usage_error(&e),
            };
            let (path, profile) = match find(&cfg, &req.app_id) {
                Ok(f) => f,
                Err(e) => die(e.code, &e.msg),
            };
            match inspect::info(&req, &path, &profile) {
                Ok(out) => emit(&out),
                Err(e) => die(e.code, &e.msg),
            }
        }
        "report" => {
            let json = match rest.iter().map(|a| a.to_str()).collect::<Vec<_>>().as_slice() {
                [] => false,
                [Some("--json")] => true,
                _ => die(EXIT_USAGE, &format!("report takes only --json\n{}", USAGE)),
            };
            let found = inspect::reports(&cfg.report_dirs, &cfg.store_dir, json, &mut warn);
            if found.is_empty() {
                die(
                    1,
                    &format!(
                        "no flatnix report installed (looked in {}); the modules install it with \
                         security.flatnix.enable",
                        cfg.report_dirs.join(", ")
                    ),
                );
            }
            // JSON: the first report (one document); text: every one,
            // each under its path when there are several
            if json {
                emit(&found[0].1);
                return;
            }
            let many = found.len() > 1;
            let mut out = String::new();
            for (path, text) in found {
                if many {
                    out.push_str(&format!("==> {} <==\n", path));
                }
                out.push_str(&text);
            }
            emit(&out);
        }
        s => die(EXIT_USAGE, &format!("unknown command {}\n{}", s, USAGE)),
    }
}
