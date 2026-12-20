// SPDX-License-Identifier: GPL-3.0-or-later
//
//! flatnix: inspect the installed flatnix apps (inspect.rs). The modules
//! install it with its configuration (modules/app-index.nix `command`):
//!
//! ```text
//! flatnix --flatnix-config=<store json> -- <arguments>
//! ```
//!
//! Without a configuration it reads the system's: /etc/flatnix/apps.json and
//! /etc/flatnix/report.txt. It only reads; it never starts an app (`check`
//! reads the user's PATH and XDG directories as well; `doctor` the host's
//! settings, doctor.rs; `cves` runs vulnix over the apps' package
//! closures, cves.rs).

use std::ffi::OsString;
use std::io::IsTerminal;
use std::os::unix::fs::DirBuilderExt;

use flatnix::cves;
use flatnix::doctor;
use flatnix::inspect::{self, CommandConfig};
use flatnix::run;
use flatnix::shim::{self, Lookup};
use flatnix::util::{Error, EXIT_USAGE};

const USAGE: &str = "usage:
  flatnix list [--columns=COLUMN,...]
  flatnix info [--show-permissions] [--file-access PATH] [-r|--show-ref] [-l|--show-location]
               [--show-runtime] <appId>
  flatnix report [--json]
  flatnix check
  flatnix doctor
  flatnix cves [--json] [--mirror URL] [appId...]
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
  check    unsandboxed copies of sandboxed apps and cli tools that come
           first: programs earlier on PATH, desktop entries and session
           D-Bus services earlier in XDG_DATA_HOME and XDG_DATA_DIRS (an
           imperative install in ~/.nix-profile, a per-user package). It
           only reads files; it starts nothing.
  doctor   checks the host for what flatnix needs: user namespaces,
           Landlock, xdg-desktop-portal and its backend, the Wayland
           security context, the PipeWire and PulseAudio sockets, an X
           server on TCP, the Flathub database's age, Spawn next to a
           system Flatpak, and `check`. One PASS, WARN, FAIL or SKIP line
           per item, with the fix. It changes nothing and starts no app.
  cves     known vulnerabilities (CVEs) in each app's package closure,
           next to the app's broad grants; vulnix matches them locally
           against the NVD feed, which it downloads (--mirror: from
           URL). Needs security.flatnix.cves.enable = true. Matching by
           name and version gives false positives and misses bundled
           code (docs/cves.md).

exit status: 0 on success, 1 when an app or report is not found, `check`
finds an unsandboxed copy or `doctor` a failed item, 125 on a bad command
line or profile; `cves`: 2 when an app has a known CVE, 1 when a scan
failed.
";

fn die(code: i32, msg: &str) -> ! {
    flatnix::error(msg);
    std::process::exit(code);
}

/// A command-line error of inspect.rs (its messages name the command).
fn usage_error(msg: &str) -> ! {
    eprint!("{}\n{}", msg, USAGE);
    std::process::exit(EXIT_USAGE);
}

/// Write `s` to stdout; a closed pipe (`flatnix list | head -1`) ends the
/// command with 141, as the launcher's other tools (`flatnix::out`).
fn emit(s: &str) {
    flatnix::out::print(s);
}

fn warn(m: String) {
    flatnix::warn(&m);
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
                        "no flatnix app {} is installed for you (not in {}, nor in $XDG_DATA_DIRS); \
                         `flatnix list` shows the installed ones",
                        app_id,
                        cfg.indexes.join(", ")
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
    flatnix::set_program("flatnix");
    flatnix::set_debug_from_env();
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
                _ => usage_error("flatnix report: the only option is --json"),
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
        "check" => {
            if !rest.is_empty() {
                usage_error("flatnix check: takes no arguments");
            }
            let search = inspect::SearchPath::from_env(&|k| std::env::var(k).ok());
            let user = shim::user_name();
            let found = inspect::check(&search, &cfg.indexes, &cfg.store_dir, user.as_deref(), &mut warn);
            emit(&inspect::format_check(&found));
            if !found.is_empty() {
                std::process::exit(1);
            }
        }
        "doctor" => {
            if !rest.is_empty() {
                usage_error("flatnix doctor: takes no arguments");
            }
            let items = doctor::run(&doctor::System::new(&cfg));
            emit(&doctor::format(&items));
            if doctor::failed(&items) {
                std::process::exit(1);
            }
        }
        "cves" => {
            let req = match cves::parse_args(rest) {
                Ok(r) => r,
                Err(e) => usage_error(&e),
            };
            let Some(vulnix) = cfg.vulnix.as_deref() else {
                die(
                    EXIT_USAGE,
                    "flatnix cves is not enabled: set security.flatnix.cves.enable = true \
                     (it installs vulnix; docs/cves.md)",
                );
            };
            // every installed app: the ones scanned, and the ones whose
            // reach decides where vulnix's cache may be
            let user = shim::user_name();
            let mut installed: Vec<(String, String, flatnix::profile::Profile)> = Vec::new();
            for (id, p) in shim::indexed_apps(&cfg.indexes, &cfg.store_dir, user.as_deref(), &mut warn) {
                let Some(p) = p else {
                    warn(format!(
                        "{} is provided by more than one installed package; not scanned",
                        id
                    ));
                    continue;
                };
                match shim::check_profile(&cfg.store_dir, &id, &p) {
                    Lookup::Found(path, prof) => installed.push((id, path, *prof)),
                    Lookup::Refused(e) => warn(format!("{}; not scanned", e)),
                    Lookup::NotFlatnix => {}
                }
            }
            let apps: Vec<cves::App> = if req.app_ids.is_empty() {
                installed.iter().map(|(id, _, p)| cves::App::of(id, p)).collect()
            } else {
                let mut apps = Vec::new();
                for id in &req.app_ids {
                    match find(&cfg, id) {
                        Ok((path, prof)) => {
                            apps.push(cves::App::of(id, &prof));
                            if !installed.iter().any(|(i, p, _)| i == id && *p == path) {
                                installed.push((id.clone(), path, prof));
                            }
                        }
                        Err(e) => die(e.code, &e.msg),
                    }
                }
                apps
            };
            if apps.is_empty() {
                die(
                    1,
                    "no flatnix apps are installed for you; `flatnix list` shows the installed ones",
                );
            }
            let profiles: Vec<(String, String)> = installed.into_iter().map(|(i, p, _)| (i, p)).collect();
            let access = |path: &str, target: &str| run::info::file_access_of(path, target).map_err(|e| e.msg);
            // what an app can write is told for paths that exist (a launch
            // binds existing paths only), so each candidate is created first
            let make = |t: &str| std::fs::DirBuilder::new().recursive(true).mode(0o700).create(t);
            let writers_of = |t: &str| match make(t) {
                Ok(()) => cves::cache_writers(&profiles, t, &access),
                Err(e) => die(1, &format!("cannot create the cache directory {}: {}", t, e)),
            };
            let env = |k: &str| std::env::var(k).ok();
            let persistent = cves::default_cache_dir(&env);
            let fresh = env("XDG_RUNTIME_DIR").filter(|r| r.starts_with('/')).map(|r| {
                let nanos = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.subsec_nanos());
                format!(
                    "{}/flatnix-cves-{}-{}",
                    r.trim_end_matches('/'),
                    std::process::id(),
                    nanos
                )
            });
            let (cache_dir, temporary) = match cves::plan_cache(persistent.as_deref(), fresh.as_deref(), &writers_of) {
                cves::CachePlan::Persistent(d) => (d, false),
                cves::CachePlan::Fresh { dir, writers } => {
                    if !writers.is_empty() {
                        warn(format!(
                            "{} can write {}: vulnix's cache runs code when it is loaded, so this run \
                             uses a new cache in {} and downloads the feed again (docs/cves.md)",
                            writers.join(", "),
                            persistent.as_deref().unwrap_or("the cache directory"),
                            dir
                        ));
                    }
                    (dir, true)
                }
                cves::CachePlan::Refused(writers) => {
                    if let Some(f) = &fresh {
                        let _ = std::fs::remove_dir(f);
                    }
                    die(
                        1,
                        &format!(
                            "every place for vulnix's cache is writable by an app ({}): vulnix's cache \
                         runs code when it is loaded; nothing was scanned (docs/cves.md)",
                            writers.join(", ")
                        ),
                    )
                }
            };
            let total = apps.len();
            let tty = std::io::stderr().is_terminal();
            let mut n = 0;
            let mut scanner = cves::Vulnix {
                program: vulnix,
                mirror: req.mirror.as_deref(),
                cache_dir: &cache_dir,
            };
            let rows = cves::scan_all(apps, &mut scanner, &mut |a| {
                n += 1;
                if tty {
                    eprintln!("flatnix cves: scanning {} ({}/{})", a.app_id, n, total);
                }
            });
            if temporary {
                let _ = std::fs::remove_dir_all(&cache_dir);
            }
            emit(&if req.json {
                cves::format_json(&rows)
            } else {
                cves::format_text(&rows)
            });
            std::process::exit(cves::exit_code(&rows));
        }
        s => usage_error(&format!("flatnix: unknown command {}", s)),
    }
}
