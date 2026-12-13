// SPDX-License-Identifier: LGPL-2.1-or-later
//
// `flatpak` shim: dispatch logic (docs/roadmap-v2.md section 0). PROTOTYPE.
//
// xdg-desktop-portal (Background, DynamicLauncher) writes Exec lines that
// start with `flatpak run [--command=CMD] <appId> [args...]`. This module
// parses exactly that subset and decides between flatnix-run and the real
// flatpak. Anything it does not understand for a flatnix app is refused
// (never silently dropped: `--sandbox` or `--filesystem=...` ignored would
// widen the sandbox).

use crate::util;

#[derive(Debug, PartialEq, Eq)]
pub struct RunArgs {
    pub app_id: String,
    pub command: Option<String>,
    pub file_forwarding: bool,
    pub args: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// Not `run` at all: caller should hand over to the real flatpak.
    NotRun,
    /// An option flatnix cannot honour (name given).
    Unsupported(String),
    NoApp,
}

/// Parse `argv` (without argv[0]). Options come before the app id (flatpak
/// uses strict POSIX option parsing for `run`); everything after it is the
/// application's own arguments.
pub fn parse_run(argv: &[String]) -> Result<RunArgs, ParseError> {
    let mut it = argv.iter();
    match it.next().map(|s| s.as_str()) {
        Some("run") => {}
        _ => return Err(ParseError::NotRun),
    }
    let mut r = RunArgs {
        app_id: String::new(),
        command: None,
        file_forwarding: false,
        args: vec![],
    };
    let mut rest: Vec<String> = it.cloned().collect();
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].clone();
        if a == "--" {
            i += 1;
            break;
        }
        if !a.starts_with('-') || a == "-" {
            break;
        }
        match a.as_str() {
            "--file-forwarding" => r.file_forwarding = true,
            // accepted and meaningless for flatnix (single installation)
            "--user" | "--system" | "-v" | "--verbose" | "--no-a11y-bus" | "--no-documents-portal" => {
                if a == "--no-a11y-bus" || a == "--no-documents-portal" {
                    return Err(ParseError::Unsupported(a));
                }
            }
            _ => {
                if let Some(c) = a.strip_prefix("--command=") {
                    r.command = Some(c.to_string());
                } else if a == "--command" && i + 1 < rest.len() {
                    i += 1;
                    r.command = Some(rest[i].clone());
                } else if a.starts_with("--branch=") || a.starts_with("--arch=") || a.starts_with("--installation=") {
                    // flatnix has exactly one build of an app
                } else {
                    return Err(ParseError::Unsupported(a));
                }
            }
        }
        i += 1;
    }
    if i >= rest.len() {
        return Err(ParseError::NoApp);
    }
    // APP may be `id/arch/branch`
    let app = rest[i].clone();
    r.app_id = app.split('/').next().unwrap_or("").to_string();
    if !crate::context::is_valid_app_id(&r.app_id) {
        return Err(ParseError::NoApp);
    }
    r.args = rest.drain(i + 1..).collect();
    Ok(r)
}

/// Find `<dir>/flatnix/<appId>.profile.json` in the trusted data dirs
/// (the XDG_DATA_DIRS of the caller, which for a systemd user session is the
/// NixOS/HM profile list). `$XDG_DATA_HOME` is deliberately not searched:
/// it is writable by every sandbox that was granted xdg-data, so a profile
/// planted there would be a way to choose one's own permissions.
pub fn find_profile(app_id: &str, data_dirs: &[String]) -> Option<String> {
    for d in data_dirs {
        let p = format!("{}/flatnix/{}.profile.json", d.trim_end_matches('/'), app_id);
        if util::is_regular(&p) {
            return Some(p);
        }
    }
    None
}

pub fn data_dirs_from_env(xdg_data_dirs: Option<&str>) -> Vec<String> {
    let mut v: Vec<String> = xdg_data_dirs
        .unwrap_or("")
        .split(':')
        .filter(|s| s.starts_with('/'))
        .map(|s| s.to_string())
        .collect();
    let system = "/run/current-system/sw/share";
    if !v.iter().any(|x| x == system) {
        v.push(system.to_string());
    }
    v
}

/// Build the flatnix-run argv (after argv[0]). flatnix-run treats the first
/// word after `--` as the command, so without `--command` the profile's
/// `command.default` must come first (Flatpak: app args go to the default
/// command).
pub fn flatnix_run_argv(r: &RunArgs, profile: &str, default_cmd: &[String]) -> Vec<String> {
    let mut v = vec!["--profile".to_string(), profile.to_string()];
    if r.file_forwarding {
        v.push("--file-forwarding".into());
    }
    v.push("--".into());
    match &r.command {
        Some(c) => v.push(c.clone()),
        None if r.args.is_empty() => {}
        None => v.extend(default_cmd.iter().cloned()),
    }
    v.extend(r.args.iter().cloned());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn portal_autostart_line() {
        // what Background.RequestBackground writes
        let r = parse_run(&s(&["run", "--command=myapp", "org.example.App", "--background"])).unwrap();
        assert_eq!(r.app_id, "org.example.App");
        assert_eq!(r.command.as_deref(), Some("myapp"));
        assert_eq!(r.args, s(&["--background"]));
    }

    #[test]
    fn dynamic_launcher_line() {
        // `flatpak run --branch=stable --arch=x86_64 --command=x --file-forwarding app @@ %f @@`
        let r = parse_run(&s(&[
            "run",
            "--branch=stable",
            "--arch=x86_64",
            "--file-forwarding",
            "org.example.App/x86_64/stable",
            "@@",
            "a",
            "@@",
        ]))
        .unwrap();
        assert!(r.file_forwarding);
        assert_eq!(r.args, s(&["@@", "a", "@@"]));
        let v = flatnix_run_argv(&r, "/p.json", &s(&["/nix/store/x-app/bin/app"]));
        assert_eq!(
            v,
            s(&[
                "--profile",
                "/p.json",
                "--file-forwarding",
                "--",
                "/nix/store/x-app/bin/app",
                "@@",
                "a",
                "@@"
            ])
        );
        // no args, no --command: flatnix-run uses command.default itself
        let r = parse_run(&s(&["run", "org.example.App"])).unwrap();
        assert_eq!(
            flatnix_run_argv(&r, "/p.json", &s(&["/d"])),
            s(&["--profile", "/p.json", "--"])
        );
    }

    #[test]
    fn app_args_that_look_like_options_belong_to_app() {
        let r = parse_run(&s(&["run", "org.example.App", "--sandbox", "--command=x"])).unwrap();
        assert_eq!(r.args, s(&["--sandbox", "--command=x"]));
        assert!(r.command.is_none());
    }

    #[test]
    fn refuses_what_it_cannot_honour() {
        assert_eq!(
            parse_run(&s(&["run", "--sandbox", "org.example.App"])),
            Err(ParseError::Unsupported("--sandbox".into()))
        );
        assert_eq!(
            parse_run(&s(&["run", "--filesystem=home", "org.example.App"])),
            Err(ParseError::Unsupported("--filesystem=home".into()))
        );
        assert_eq!(
            parse_run(&s(&["run", "--devel", "org.example.App"])),
            Err(ParseError::Unsupported("--devel".into()))
        );
    }

    #[test]
    fn other_subcommands_pass_through() {
        assert_eq!(parse_run(&s(&["ps"])), Err(ParseError::NotRun));
        assert_eq!(parse_run(&s(&["kill", "org.example.App"])), Err(ParseError::NotRun));
        assert_eq!(parse_run(&s(&["run"])), Err(ParseError::NoApp));
        assert_eq!(parse_run(&s(&["run", "not-an-id"])), Err(ParseError::NoApp));
    }
}
