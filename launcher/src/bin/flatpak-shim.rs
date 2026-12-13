// SPDX-License-Identifier: LGPL-2.1-or-later
//
// PROTOTYPE `flatpak` shim (docs/roadmap-v2.md). Installed as `flatpak` in
// front of the real one: `flatpak run <flatnix app id>` goes to flatnix-run,
// everything else is exec'd on the real flatpak.
//
//   FLATNIX_REAL_FLATPAK  absolute path of the real flatpak (module sets it)

use flatnix::shim::{self, ParseError};
use std::os::unix::process::CommandExt;
use std::process::Command;

fn real_flatpak() -> Option<String> {
    if let Ok(p) = std::env::var("FLATNIX_REAL_FLATPAK") {
        return Some(p);
    }
    let me = std::fs::canonicalize("/proc/self/exe").ok();
    for d in std::env::var("PATH").unwrap_or_default().split(':') {
        let c = format!("{}/flatpak", d);
        if let Ok(rc) = std::fs::canonicalize(&c) {
            if Some(&rc) != me.as_ref() {
                return Some(c);
            }
        }
    }
    None
}

fn exec(prog: &str, args: &[String]) -> ! {
    let e = Command::new(prog).args(args).exec();
    eprintln!("flatpak (flatnix shim): cannot exec {}: {}", prog, e);
    std::process::exit(127);
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let dirs = shim::data_dirs_from_env(std::env::var("XDG_DATA_DIRS").ok().as_deref());
    match shim::parse_run(&argv) {
        Ok(r) => match shim::find_profile(&r.app_id, &dirs) {
            Some(p) => {
                let me = std::env::current_exe().ok();
                let run = me
                    .and_then(|m| m.parent().map(|d| d.join("flatnix-run")))
                    .filter(|p| p.exists())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "flatnix-run".into());
                let default_cmd = match flatnix::profile::Profile::load(&p) {
                    Ok(prof) => prof.command.default,
                    Err(e) => {
                        eprintln!("flatpak (flatnix shim): {}", e);
                        std::process::exit(125);
                    }
                };
                exec(&run, &shim::flatnix_run_argv(&r, &p, &default_cmd));
            }
            None => match real_flatpak() {
                Some(f) => exec(&f, &argv),
                None => {
                    eprintln!(
                        "flatpak (flatnix shim): {} is not a flatnix app and no real flatpak found",
                        r.app_id
                    );
                    std::process::exit(1);
                }
            },
        },
        Err(ParseError::Unsupported(o)) => {
            // Only refuse for flatnix apps; real Flatpak apps keep working.
            // (skip the value of a separate `--command X`)
            let app = argv
                .iter()
                .skip(1)
                .scan(false, |skip, a| {
                    let s = std::mem::replace(skip, a == "--command");
                    Some((s, a))
                })
                .find(|(s, a)| !s && !a.starts_with('-'))
                .map(|(_, a)| a.clone())
                .unwrap_or_default();
            let id = app.split('/').next().unwrap_or("").to_string();
            if shim::find_profile(&id, &dirs).is_some() {
                eprintln!(
                    "flatpak (flatnix shim): option {} is not supported for flatnix app {}",
                    o, id
                );
                std::process::exit(125);
            }
            match real_flatpak() {
                Some(f) => exec(&f, &argv),
                None => std::process::exit(1),
            }
        }
        Err(_) => match real_flatpak() {
            Some(f) => exec(&f, &argv),
            None => {
                eprintln!("flatpak (flatnix shim): no real flatpak installed; only `run` of flatnix apps is supported");
                std::process::exit(1);
            }
        },
    }
}
