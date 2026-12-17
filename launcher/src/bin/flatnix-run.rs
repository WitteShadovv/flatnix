// SPDX-License-Identifier: GPL-3.0-or-later
//
//! flatnix-run: start a command in a Flatpak-equivalent bubblewrap sandbox
//! described by a flatnix profile (docs/interfaces.md 2).

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;

use flatnix::run::{self, Options, Outcome, PrintFormat};
use flatnix::util::{Error, EXIT_USAGE};

const USAGE: &str = "usage:
  flatnix-run --profile <profile.json> [--file-forwarding] [--project <dir>] [--] [<cmd> [<arg>...]]
  flatnix-run --profile <profile.json> --print-bwrap-args[=lines|json] [--with-proxy] [--] [<cmd> [<arg>...]]
  flatnix-run --show-permissions [--file-access <path>] (--profile <profile.json> | <appId>)
  flatnix-run --file-access <path> (--profile <profile.json> | <appId>)
  flatnix-run --check-profile <profile.json>...
  flatnix-run --version | --help
";

// --help only: USAGE plus what a user debugging an app needs
// (docs/troubleshooting.md, "Debugging commands").
const HELP_EXTRA: &str = "
environment:
  FLATNIX_DEBUG=1                         log every launcher decision to stderr
  FLATNIX_LOG_DBUS=session,system,a11y    log the D-Bus traffic the proxy filters

exit status:
  125  bad profile, bad command line or refused command
  126  sandbox setup failed (D-Bus proxy, instance directory, bwrap)
  127  command not found
  otherwise the app's own exit status (128+N when it died of signal N)
";

enum Mode {
    Run(Options),
    Check(Vec<String>),
    /// `--show-permissions` / `--file-access` (run/info.rs): the profile
    /// (or the app ID to look it up by), and what to print.
    Info {
        profile: String,
        show: bool,
        file_access: Option<String>,
    },
    Exit(i32),
}

fn parse(args: &[OsString]) -> Result<Mode, Error> {
    let mut o = Options::default();
    let mut have_profile = false;
    let mut show = false;
    let mut file_access: Option<String> = None;
    let mut i = 0;
    let utf8 = |a: &OsString| -> Result<String, Error> {
        a.to_str()
            .map(str::to_string)
            .ok_or_else(|| Error::usage(format!("option {:?} is not valid UTF-8", a)))
    };
    while i < args.len() {
        let raw = &args[i];
        if raw == "--" {
            o.command = args[i + 1..].to_vec();
            break;
        }
        if raw == "-h" {
            print!("{}{}", USAGE, HELP_EXTRA);
            return Ok(Mode::Exit(0));
        }
        if !raw.as_bytes().starts_with(b"--") {
            o.command = args[i..].to_vec();
            break;
        }
        let a = utf8(raw)?;
        match a.as_str() {
            "--help" => {
                print!("{}{}", USAGE, HELP_EXTRA);
                return Ok(Mode::Exit(0));
            }
            "--version" => {
                println!("flatnix-run {}", flatnix::VERSION);
                return Ok(Mode::Exit(0));
            }
            "--check-profile" => return Ok(Mode::Check(args[i + 1..].iter().map(utf8).collect::<Result<_, _>>()?)),
            "--file-forwarding" => o.file_forwarding = true,
            "--show-permissions" => show = true,
            "--file-access" => {
                i += 1;
                file_access = Some(utf8(
                    args.get(i)
                        .ok_or_else(|| Error::usage("--file-access needs an argument"))?,
                )?);
            }
            s if s.starts_with("--file-access=") => file_access = Some(s["--file-access=".len()..].to_string()),
            "--with-proxy" => o.with_proxy = true,
            "--print-bwrap-args" | "--print-bwrap-args=lines" => o.print = Some(PrintFormat::Lines),
            "--print-bwrap-args=json" => o.print = Some(PrintFormat::Json),
            "--profile" => {
                i += 1;
                o.profile = utf8(args.get(i).ok_or_else(|| Error::usage("--profile needs an argument"))?)?;
                have_profile = true;
            }
            "--project" => {
                i += 1;
                o.project = Some(utf8(
                    args.get(i).ok_or_else(|| Error::usage("--project needs an argument"))?,
                )?);
            }
            s if s.starts_with("--project=") => o.project = Some(s["--project=".len()..].to_string()),
            s if s.starts_with("--profile=") => {
                o.profile = s["--profile=".len()..].to_string();
                have_profile = true;
            }
            s => return Err(Error::usage(format!("unknown option {}\n{}", s, USAGE))),
        }
        i += 1;
    }
    if show || file_access.is_some() {
        if o.print.is_some() || o.with_proxy || o.file_forwarding || o.project.is_some() {
            return Err(Error::usage(
                "--show-permissions and --file-access take only --profile or an app ID",
            ));
        }
        let profile = match (have_profile, o.command.as_slice()) {
            (true, []) => o.profile,
            (false, [app]) => {
                let app = utf8(app)?;
                let dirs = run::info::profile_dirs(std::env::var("XDG_DATA_DIRS").ok().as_deref());
                run::info::find_profile(&app, &dirs, &|p| flatnix::util::store_root(p).is_some())?
            }
            _ => {
                return Err(Error::usage(format!(
                    "--show-permissions and --file-access need either --profile or one app ID\n{}",
                    USAGE
                )))
            }
        };
        return Ok(Mode::Info {
            profile,
            show,
            file_access,
        });
    }
    if !have_profile {
        return Err(Error::usage(format!("--profile is required\n{}", USAGE)));
    }
    if o.with_proxy && o.print.is_none() {
        return Err(Error::usage("--with-proxy only makes sense with --print-bwrap-args"));
    }
    Ok(Mode::Run(o))
}

fn json_str(v: &[String]) -> serde_json::Value {
    serde_json::Value::Array(v.iter().map(|s| serde_json::Value::String(s.clone())).collect())
}

fn main() {
    if std::env::var("FLATNIX_DEBUG").map(|v| v == "1").unwrap_or(false) {
        flatnix::set_debug(true);
    }
    // args_os: non-UTF-8 filenames (e.g. from `@@ %F @@`) must not abort.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mode = match parse(&args) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("flatnix-run: {}", e);
            std::process::exit(e.code);
        }
    };
    let opts = match mode {
        Mode::Exit(c) => std::process::exit(c),
        Mode::Check(files) => {
            let mut bad = 0;
            for f in &files {
                match flatnix::profile::Profile::load(f) {
                    Ok(_) => println!("{}: ok", f),
                    Err(e) => {
                        eprintln!("flatnix-run: {}", e);
                        bad += 1;
                    }
                }
            }
            std::process::exit(if bad > 0 || files.is_empty() { EXIT_USAGE } else { 0 });
        }
        Mode::Info {
            profile,
            show,
            file_access,
        } => match run::info::info(&profile, show, file_access.as_deref()) {
            Ok(out) => {
                print!("{}", out);
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("flatnix-run: {}", e);
                std::process::exit(e.code);
            }
        },
        Mode::Run(o) => o,
    };
    match run::prepare(&opts) {
        Ok(Outcome::Printed(d)) => {
            match opts.print {
                Some(PrintFormat::Json) => {
                    let env: serde_json::Map<String, serde_json::Value> = d
                        .env
                        .iter()
                        .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                        .collect();
                    let landlock = match &d.landlock {
                        Some(p) => serde_json::json!({
                            "abi": p.abi,
                            "scoped": run::landlock::scope_names(p.scoped),
                        }),
                        None => serde_json::Value::Null,
                    };
                    let j = serde_json::json!({
                        "bwrap": json_str(&d.bwrap),
                        "proxy": d.proxy.as_ref().map(|p| json_str(p)).unwrap_or(serde_json::Value::Null),
                        "env": env,
                        "landlock": landlock,
                    });
                    println!("{}", serde_json::to_string_pretty(&j).unwrap_or_default());
                }
                _ => {
                    for a in &d.bwrap {
                        println!("{}", a);
                    }
                    if opts.with_proxy {
                        println!("----proxy----");
                        for a in d.proxy.iter().flatten() {
                            println!("{}", a);
                        }
                    }
                }
            }
            std::process::exit(0);
        }
        Ok(Outcome::Exec(l)) => {
            let e = run::supervise::run(l);
            eprintln!("flatnix-run: {}", e);
            std::process::exit(e.code);
        }
        Err(e) => {
            eprintln!("flatnix-run: {}", e);
            std::process::exit(e.code);
        }
    }
}
