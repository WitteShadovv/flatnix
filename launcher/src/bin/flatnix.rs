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
//! /etc/flatnix/report.txt. The inspection commands only read; they never
//! start an app (`check` reads the user's PATH and XDG directories as well;
//! `doctor` the host's settings, doctor.rs; `cves` runs vulnix over the apps'
//! package closures, cves.rs). `run` (imperative.rs, off unless the
//! configuration enables it) builds a sandboxed wrapper of a flake's package
//! with `nix` and runs it.

use std::ffi::OsString;
use std::io::IsTerminal;

use flatnix::cves;
use flatnix::deferred;
use flatnix::doctor;
use flatnix::imperative;
use flatnix::inspect::{self, CommandConfig, Found};
use flatnix::permview;
use flatnix::profile::Profile;
use flatnix::run;
use flatnix::shim::{self, Lookup};
use flatnix::util::{Error, EXIT_USAGE};

const USAGE: &str = "usage:
  flatnix list [--columns=COLUMN,...]
  flatnix info [--show-permissions] [--file-access PATH] [-r|--show-ref] [-l|--show-location]
               [--show-runtime] <app>
  flatnix permissions [--nix] <app>
  flatnix report [--json]
  flatnix check
  flatnix doctor
  flatnix cves [--json] [--mirror URL] [app...]
  flatnix run [--app-id ID] [--print-wrapper] <installable> [-- ARGS...]
  flatnix --version | --help

<app>: an app ID (org.gnome.TextEditor), or the package or program name
of an installed app (gnome-text-editor). `flatnix list` shows them.
";

const HELP_EXTRA: &str = "
  list     the flatnix apps installed for you (from the app indexes). Its
           columns: name,application,version,branch,arch,runtime,ref,installation,profile
           An app that a launcher sandboxes at its first start has
           not-started as its installation until then, and - for what
           only the sandbox tells
  info     an app's summary. --show-permissions prints the permissions a
           launch applies (as `flatpak info --show-permissions`), and
           --file-access PATH whether the app sees PATH: hidden, read-only
           or read-write (as `flatpak info --file-access`)
  permissions
           an app's effective permissions, one finish-arg per line, each
           with where it comes from: Flathub, flatnix (its base, its
           overrides, the X11 policy), your apps.<name> entries, or an
           override file at launch. The sources are recorded at build
           time with security.flatnix.permissionOrigins = true. --nix
           prints the apps.<name>.permissions list to paste into your
           configuration: your current entries, and commented out, the
           line that revokes each other grant. It changes nothing.
  report   the flatnix report of the installed configuration (which
           packages are sandboxed, how and why). --json: report.json
  check    unsandboxed copies of sandboxed apps and cli tools that come
           first: programs earlier on PATH, desktop entries and session
           D-Bus services earlier in XDG_DATA_HOME and XDG_DATA_DIRS (an
           imperative install in ~/.nix-profile, a per-user package). It
           only reads files and starts nothing.
  doctor   checks the host for what flatnix needs: user namespaces,
           Landlock, xdg-desktop-portal and its backend, the Wayland
           security context, the PipeWire and PulseAudio sockets, an X
           server on TCP, the Flathub database's age, Spawn next to a
           system Flatpak, and `check`. One PASS, WARN, FAIL or SKIP line
           per item, with the fix. Then the apps that failed to start
           recently, each with the launcher's advice and its log. It
           changes nothing and starts no app.
  cves     known vulnerabilities (CVEs) in each app's package closure,
           next to the app's broad grants. Vulnix matches them locally
           against the NVD feed, which it downloads (--mirror: from
           URL). Needs security.flatnix.cves.enable = true. Matching by
           name and version gives false positives and misses bundled
           code (docs/cves.md).
  run      builds a flake's package (nixpkgs#hello, .#app) with this
           configuration's flatnix builder and global settings, and runs
           it sandboxed where `nix run` would run it unsandboxed: the
           strict profile, app ID org.flatnix.run.<pname>. --app-id names
           the app ID (a Flathub entry's permissions with it). It refuses
           to run a program the wrapper does not sandbox. Off unless
           security.flatnix.imperativeRun.enable is set. Evaluating the
           flake runs its Nix code in pure mode, as `nix run` does.
           --print-wrapper: print the sandboxed program's path, do not run it

exit status: 0 on success, 1 when an app or report is not found, `check`
finds an unsandboxed copy or `doctor` a failed item, 125 on a bad command
line or profile. `cves`: 2 when an app has a known CVE, 1 when a scan
failed. `run` exits with the program's status, 1 when it cannot build or
will not run it.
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
///
/// `name` may be a package or program name of an installed app as well
/// (inspect::resolve). A name of no installed app is looked up among the
/// apps that a launcher sandboxes at their first start (deferred.rs), and
/// a name of no app gets the closest app ID as "did you mean".
fn find(cfg: &CommandConfig, name: &str) -> Result<Found, Error> {
    // an app ID is looked up as such first (indexes, then $XDG_DATA_DIRS):
    // a program that happens to carry an installed app's ID as its name
    // never takes its place
    let mut not_found = None;
    if flatnix::context::is_valid_app_id(name) {
        match find_id(cfg, name) {
            Err(e) if e.code == 1 && e.msg.starts_with("no flatnix app") => not_found = Some(e.msg),
            r => return r.map(|(path, p)| Found::App(path, Box::new(p))),
        }
    }
    let user = shim::user_name();
    // the indexes' warnings come once, from find_id's lookup
    let mut apps = inspect::installed_names(&cfg.indexes, &cfg.store_dir, user.as_deref(), &mut |_| {});
    match inspect::resolve(name, &apps) {
        inspect::Resolved::App(id) => {
            if id != name {
                eprintln!("flatnix: {} is {}", name, id);
            }
            return find_id(cfg, &id).map(|(path, p)| Found::App(path, Box::new(p)));
        }
        inspect::Resolved::Ambiguous(ids) => {
            return Err(Error {
                code: 1,
                msg: format!(
                    "{} is a name of more than one installed app ({}). Give the app ID",
                    name,
                    ids.join(", ")
                ),
            })
        }
        inspect::Resolved::Unknown(_) => {}
    }
    let deferred = deferred::Apps::load(&cfg.deferred(), user.as_deref(), &mut warn);
    if let Some(found) = inspect::find_deferred(name, &deferred, &cfg.store_dir)? {
        match &found {
            Found::App(_, p) if p.app_id != name => eprintln!("flatnix: {} is {}", name, p.app_id),
            _ => {}
        }
        return Ok(found);
    }
    apps.extend(
        deferred
            .ready
            .into_iter()
            .map(|(id, r)| (id, r.names.into_iter().collect())),
    );
    let not_started = deferred
        .waiting
        .iter()
        .any(|w| w.missing == deferred::Missing::NotStarted);
    apps.extend(
        deferred
            .waiting
            .into_iter()
            .map(|w| (w.app_id.unwrap_or(w.label), w.names.into_iter().collect())),
    );
    let hint = inspect::suggest(name, &apps)
        .map(|id| format!("did you mean {}? ", id))
        .unwrap_or_default();
    let mut msg = match not_found {
        // the app ID's own message, which names where it looked
        Some(m) => m.replacen(". `flatnix list`", &format!(". {}`flatnix list`", hint), 1),
        None => format!(
            "no flatnix app installed for you is called {} (by app ID, package or program name). \
             {}`flatnix list` shows the installed ones",
            name, hint
        ),
    };
    if not_started {
        msg.push_str(
            ". An app marked not-started there gets its app ID at its first start: \
             if you mean one of them, start it once and try again",
        );
    }
    Err(Error { code: 1, msg })
}

/// `find` for a command that needs the app's sandbox.
fn find_sandbox(cfg: &CommandConfig, name: &str) -> Result<(String, Box<Profile>), Error> {
    match find(cfg, name)? {
        Found::App(path, p) => Ok((path, p)),
        Found::Waiting(w) => Err(Error {
            code: 1,
            msg: w.message(),
        }),
    }
}

/// `find` for an app ID.
fn find_id(cfg: &CommandConfig, app_id: &str) -> Result<(String, flatnix::profile::Profile), Error> {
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
                        "no flatnix app {} is installed for you (not in {}, nor in $XDG_DATA_DIRS). \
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

/// `nix` with `argv`, its stdout captured (stderr goes to the terminal:
/// build logs and evaluation errors).
fn nix(argv: &[String]) -> Result<String, Error> {
    let out = std::process::Command::new("nix")
        .args(argv)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| Error {
            code: 1,
            msg: format!("flatnix run: cannot start nix: {}", e),
        })?;
    if !out.status.success() {
        return Err(Error {
            code: 1,
            msg: format!(
                "flatnix run: nix {} failed ({})",
                argv.iter()
                    .skip(2)
                    .take_while(|a| !a.starts_with('-'))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" "),
                out.status
            ),
        });
    }
    String::from_utf8(out.stdout).map_err(|_| Error {
        code: 1,
        msg: "flatnix run: nix printed invalid UTF-8".into(),
    })
}

fn realpath(p: &str) -> Option<String> {
    std::fs::canonicalize(p)
        .ok()
        .and_then(|r| r.to_str().map(str::to_string))
}

/// `flatnix run` (imperative.rs).
fn run_imperative(cfg: &CommandConfig, rest: &[OsString]) -> ! {
    let req = match imperative::parse(rest) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{}", e.msg);
            std::process::exit(e.code);
        }
    };
    let result = (|| -> Result<(String, String), Error> {
        let file = imperative::wrap_file(cfg.imperative_run.as_deref(), &cfg.store_dir, &realpath)?;
        let cwd = std::env::current_dir().map_err(|e| Error {
            code: 1,
            msg: format!("flatnix run: no current directory: {}", e),
        })?;
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let target = imperative::split_installable(&req.installable, &cwd, home.as_deref())?;
        eprintln!(
            "flatnix run: evaluating {}{}{} with this configuration's settings",
            target.flake_ref,
            if target.attr_path.is_empty() { "" } else { "#" },
            target.attr_path
        );
        let infos = nix(&imperative::path_info_argv(&file))?;
        let hashes = imperative::nar_hashes(&infos, &file, &cfg.store_dir)?;
        let request = imperative::request_json(&file, hashes, &target, req.app_id.as_deref());
        let installable = imperative::installable_arg(&target, &cfg.store_dir);
        let out = nix(&imperative::eval_argv(&request, &installable))?;
        let ev = imperative::parse_evaluated(&out, &cfg.store_dir)?;
        let built = nix(&imperative::build_argv(&ev.drv_path))?;
        let outs = imperative::parse_out_paths(&built, &cfg.store_dir)?;
        let read = |p: &str| {
            realpath(p)
                .filter(|r| shim::in_store_dir(&cfg.store_dir, r))
                .and_then(|r| std::fs::read_to_string(r).ok())
        };
        imperative::find_program(&outs, &ev.program, &read, &realpath)
    })();
    let (bin, app_id) = match result {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{}", e.msg);
            std::process::exit(e.code);
        }
    };
    if req.print_only {
        emit(&format!("{}\n", bin));
        std::process::exit(0);
    }
    eprintln!("flatnix run: running {} sandboxed as {}", bin, app_id);
    use std::os::unix::process::CommandExt;
    let err = std::process::Command::new(&bin).args(&req.args).exec();
    eprintln!("flatnix run: cannot run {}: {}", bin, err);
    std::process::exit(1);
}

/// Whether `flatnix <cmd> <rest>` asks for the help: `--help` or `-h`
/// among a known command's options, before a `--` and not as the value of
/// an option that takes one (`--file-access -h`).
fn wants_help(cmd: &str, rest: &[OsString]) -> bool {
    const COMMANDS: &[&str] = &[
        "list",
        "info",
        "permissions",
        "report",
        "check",
        "doctor",
        "cves",
        "run",
    ];
    const VALUED: &[&str] = &[
        "--file-access",
        "--arch",
        "--installation",
        "--columns",
        "--mirror",
        "--app-id",
    ];
    if !COMMANDS.contains(&cmd) {
        return false;
    }
    let mut prev: Option<&str> = None;
    for a in rest {
        let a = a.to_str();
        if a == Some("--") {
            return false;
        }
        if matches!(a, Some("--help" | "-h")) && !prev.is_some_and(|p| VALUED.contains(&p)) {
            return true;
        }
        prev = a;
    }
    false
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
    // bare `flatnix`, and `--help` or `-h` after a subcommand (before a
    // `--` that ends its options): the help, exit status 0
    let Some(cmd) = args.first().and_then(|a| a.to_str()) else {
        emit(&format!("{}{}", USAGE, HELP_EXTRA));
        return;
    };
    let rest = &args[1..];
    if wants_help(cmd, rest) {
        emit(&format!("{}{}", USAGE, HELP_EXTRA));
        return;
    }
    match cmd {
        "--version" | "-V" => emit(&format!("flatnix {}\n", flatnix::VERSION)),
        "--help" | "-h" | "help" => emit(&format!("{}{}", USAGE, HELP_EXTRA)),
        "list" => {
            let cols = match inspect::parse_list("flatnix", rest) {
                Ok(c) => c,
                Err(e) => usage_error(&e),
            };
            if cols.is_empty() {
                return;
            }
            let user = shim::user_name();
            let deferred = deferred::Apps::load(&cfg.deferred(), user.as_deref(), &mut warn);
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
        "info" => {
            let req = match inspect::parse_info_named("flatnix", rest) {
                Ok(r) => r,
                Err(e) => usage_error(&e),
            };
            let out = match find(&cfg, &req.app_id) {
                Ok(Found::App(path, profile)) => inspect::info(&req, &path, &profile),
                Ok(Found::Waiting(w)) => {
                    let out = inspect::info_waiting(&req, &w);
                    if out.is_ok() {
                        eprintln!(
                            "flatnix: {}. Its real app ID, ref, runtime, location, profile and permissions \
                             are known from its sandbox",
                            w.message()
                        );
                    }
                    out
                }
                Err(e) => Err(e),
            };
            match out {
                Ok(out) => emit(&out),
                Err(e) => die(e.code, &e.msg),
            }
        }
        "permissions" => {
            let req = match permview::parse_args(rest) {
                Ok(r) => r,
                Err(e) => usage_error(&e),
            };
            let (path, profile) = match find_sandbox(&cfg, &req.app_id) {
                Ok(f) => f,
                Err(e) => die(e.code, &e.msg),
            };
            // what a launch applies: the profile after the override files
            let launch = match run::info::launch_context(&path) {
                Ok(c) => c,
                Err(e) => die(e.code, &e.msg),
            };
            let v = match permview::view(&profile, Some(&launch)) {
                Ok(v) => v,
                Err(e) => die(EXIT_USAGE, &format!("{}: {}", path, e)),
            };
            emit(&if req.nix {
                permview::format_nix(&v)
            } else {
                permview::format_text(&v)
            });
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
                        "no flatnix report installed (looked in {}). The modules install it with \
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
            let sys = doctor::System::new(&cfg);
            let items = doctor::run(&sys);
            emit(&format!(
                "{}{}",
                doctor::format(&items),
                doctor::format_failed_starts(&doctor::failed_starts(&sys))
            ));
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
                     (it installs vulnix, see docs/cves.md)",
                );
            };
            let apps: Vec<cves::App> = if req.app_ids.is_empty() {
                let user = shim::user_name();
                let mut apps = Vec::new();
                for (id, p) in shim::indexed_apps(&cfg.indexes, &cfg.store_dir, user.as_deref(), &mut warn) {
                    let Some(p) = p else {
                        warn(format!(
                            "{} has more than one sandbox in the app index (launcher entries whose sandboxes differ) and was not scanned",
                            id
                        ));
                        continue;
                    };
                    match shim::check_profile(&cfg.store_dir, &id, &p) {
                        Lookup::Found(_, prof) => apps.push(cves::App::of(&id, &prof)),
                        Lookup::Refused(e) => warn(format!("{}, not scanned", e)),
                        Lookup::NotFlatnix => {}
                    }
                }
                apps
            } else {
                let mut apps = Vec::new();
                for id in &req.app_ids {
                    match find_sandbox(&cfg, id) {
                        // a name and the app ID of one app: scanned once
                        Ok((_, prof)) if apps.iter().any(|a: &cves::App| a.app_id == prof.app_id) => {}
                        Ok((_, prof)) => apps.push(cves::App::of(&prof.app_id, &prof)),
                        Err(e) => die(e.code, &e.msg),
                    }
                }
                apps
            };
            if apps.is_empty() {
                die(
                    1,
                    "no flatnix apps are installed for you. `flatnix list` shows the installed ones",
                );
            }
            if let Some(m) = req.mirror.as_deref().filter(|m| cves::insecure_mirror(m)) {
                warn(format!(
                    "the mirror {} is plain http: a feed altered on the way can hide findings (docs/cves.md)",
                    m
                ));
            }
            let cache_dir = match cves::open_cache(std::env::var("XDG_RUNTIME_DIR").ok().as_deref()) {
                Ok(c) => c,
                Err(e) => die(1, &format!("{}. Nothing was scanned (see docs/cves.md)", e)),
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
            emit(&if req.json {
                cves::format_json(&rows)
            } else {
                cves::format_text(&rows)
            });
            std::process::exit(cves::exit_code(&rows));
        }
        "run" => run_imperative(&cfg, rest),
        s => usage_error(&format!("flatnix: unknown command {}", s)),
    }
}
