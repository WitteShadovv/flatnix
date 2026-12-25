// SPDX-License-Identifier: GPL-3.0-or-later
//
//! flatnix-run: start a command in a bubblewrap sandbox built like Flatpak's
//! described by a flatnix profile (docs/interfaces.md 2).

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;

use flatnix::run::messages::{render_dry, HELP_EXTRA, USAGE};
use flatnix::run::{self, Options, Outcome, PrintFormat};
use flatnix::util::{Error, EXIT_USAGE};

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
            flatnix::out::print(&format!("{}{}", USAGE, HELP_EXTRA));
            return Ok(Mode::Exit(0));
        }
        if !raw.as_bytes().starts_with(b"--") {
            o.command = args[i..].to_vec();
            break;
        }
        let a = utf8(raw)?;
        match a.as_str() {
            "--help" => {
                flatnix::out::print(&format!("{}{}", USAGE, HELP_EXTRA));
                return Ok(Mode::Exit(0));
            }
            "--version" => {
                flatnix::out::println(&format!("flatnix-run {}", flatnix::VERSION));
                return Ok(Mode::Exit(0));
            }
            "--check-profile" => {
                let files: Vec<String> = args[i + 1..].iter().map(utf8).collect::<Result<_, _>>()?;
                if files.is_empty() {
                    return Err(Error::usage(format!(
                        "--check-profile needs at least one profile.json\n{}",
                        USAGE
                    )));
                }
                return Ok(Mode::Check(files));
            }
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
            "--ephemeral" => o.ephemeral = true,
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
        if o.print.is_some() || o.with_proxy || o.file_forwarding || o.project.is_some() || o.ephemeral {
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
    if !have_profile && o.ephemeral {
        // `flatnix-run --ephemeral <appId> [<arg>...]`: the installed
        // profile of that app, its default command with these arguments
        let Some((app, args)) = o.command.split_first() else {
            return Err(Error::usage(format!(
                "--ephemeral needs --profile or an app ID\n{}",
                USAGE
            )));
        };
        let app = utf8(app)?;
        let dirs = run::info::profile_dirs(std::env::var("XDG_DATA_DIRS").ok().as_deref());
        o.profile = run::info::find_profile(&app, &dirs, &|p| flatnix::util::store_root(p).is_some())?;
        o.default_command_args = Some(args.to_vec());
        o.command = Vec::new();
        have_profile = true;
    }
    if !have_profile {
        return Err(Error::usage(format!("--profile is required\n{}", USAGE)));
    }
    if o.with_proxy && o.print.is_none() {
        return Err(Error::usage("--with-proxy only makes sense with --print-bwrap-args"));
    }
    Ok(Mode::Run(o))
}

/// Report a launcher error and exit with its status.
fn fail(e: &Error) -> ! {
    flatnix::error(&e.to_string());
    std::process::exit(e.code);
}

fn main() {
    flatnix::set_program("flatnix-run");
    flatnix::set_debug_from_env();
    // args_os: non-UTF-8 filenames (e.g. from `@@ %F @@`) must not abort.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mode = parse(&args).unwrap_or_else(|e| fail(&e));
    let opts = match mode {
        Mode::Exit(c) => std::process::exit(c),
        Mode::Check(files) => {
            let mut bad = 0;
            for f in &files {
                match flatnix::profile::Profile::load(f) {
                    Ok(_) => flatnix::out::println(&format!("{}: ok", f)),
                    Err(e) => {
                        flatnix::error(&e);
                        bad += 1;
                    }
                }
            }
            std::process::exit(if bad > 0 { EXIT_USAGE } else { 0 });
        }
        Mode::Info {
            profile,
            show,
            file_access,
        } => match run::info::info(&profile, show, file_access.as_deref()) {
            Ok(out) => {
                flatnix::out::print(&out);
                std::process::exit(0);
            }
            Err(e) => fail(&e),
        },
        Mode::Run(o) => o,
    };
    // [+] keep the launcher's messages for the log of a failed start
    // (run/advice.rs); a dry run starts nothing
    if opts.print.is_none() {
        flatnix::record_messages();
    }
    match run::prepare(&opts) {
        Ok(Outcome::Printed(d)) => {
            flatnix::out::print(&render_dry(&d, opts.print, opts.with_proxy));
            std::process::exit(0);
        }
        Ok(Outcome::Exec(l)) => fail(&run::supervise::run(*l)),
        Err(e) => fail(&e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[test]
    fn ephemeral_option() {
        let Ok(Mode::Run(o)) = parse(&args(&["--profile", "/p.json", "--ephemeral", "--", "app", "x"])) else {
            panic!("not a run");
        };
        assert!(o.ephemeral);
        assert_eq!(o.command, args(&["app", "x"]));
        assert_eq!(o.default_command_args, None);
        let Ok(Mode::Run(o)) = parse(&args(&["--profile", "/p.json", "app"])) else {
            panic!("not a run");
        };
        assert!(!o.ephemeral);
        // an app ID needs --ephemeral (or --show-permissions) to be looked up
        for bad in [
            &["--ephemeral"][..],
            &["--ephemeral", "--", "not an id"],
            &["--ephemeral", "--show-permissions", "org.example.App"],
            &["--ephemeral", "--file-access", "/x", "org.example.App"],
        ] {
            let e = parse(&args(bad)).err().unwrap_or_else(|| panic!("{:?} accepted", bad));
            assert_eq!(e.code, flatnix::util::EXIT_USAGE, "{:?}", bad);
        }
    }
}
