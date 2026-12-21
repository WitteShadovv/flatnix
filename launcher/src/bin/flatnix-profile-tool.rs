// SPDX-License-Identifier: GPL-3.0-or-later
//
//! flatnix-profile-tool: `parse-finish-args` through the launcher's port of
//! flatpak-context.c (a cross-check of the Python builder's parser) and a
//! semantic `check-profile` (store closure, command, seccomp variants, tools).
//! Profiles are generated only by the Python `flatnix-mkprofile` in
//! lib/mkprofile (docs/interfaces.md 3); this binary never writes one.

use flatnix::context::parse_finish_args;
use flatnix::profile::Profile;

const USAGE: &str = "usage:
  flatnix-profile-tool parse-finish-args [--] <arg>...
  flatnix-profile-tool check-profile <profile.json>...
  flatnix-profile-tool --version | --help

  parse-finish-args  print the profile permissions the finish-args parse to (JSON)
  check-profile      validate profiles, their store closure, seccomp filters and tools

Profiles are built by flatnix-mkprofile (lib/mkprofile), not by this tool.
";

fn check_profile(files: &[String]) -> i32 {
    let mut bad = 0;
    for f in files {
        let p = match Profile::load(f) {
            Ok(p) => p,
            Err(e) => {
                flatnix::error(&e);
                bad += 1;
                continue;
            }
        };
        // semantic checks that need the filesystem
        let mut errs: Vec<String> = Vec::new();
        match std::fs::read_to_string(&p.store_closure) {
            Ok(s) => {
                let roots: std::collections::BTreeSet<&str> = s.lines().filter(|l| !l.is_empty()).collect();
                for l in &roots {
                    if !flatnix::util::is_store_root(l) {
                        errs.push(format!("storeClosure: invalid line {:?}", l));
                    } else if flatnix::util::lstat(l).is_none() {
                        errs.push(format!("storeClosure: {} missing", l));
                    }
                }
                let mut need = vec![
                    ("command.default[0]", p.command.default[0].as_str()),
                    ("fhs.binSh", p.fhs.bin_sh.as_str()),
                    ("fhs.usrBinEnv", p.fhs.usr_bin_env.as_str()),
                ];
                need.extend(p.fhs.rootfs.as_deref().map(|r| ("fhs.rootfs", r)));
                need.extend(p.fhs.init.as_deref().map(|i| ("fhs.init", i)));
                need.extend(p.fhs.glibc_etc.iter().map(|g| ("fhs.glibcEtc", g.as_str())));
                need.extend(p.fhs.launcher_inits.values().map(|i| ("fhs.launcherInits", i.as_str())));
                for (what, path) in need {
                    let r = flatnix::util::store_root(path).unwrap_or_default();
                    if !roots.contains(r.as_str()) {
                        errs.push(format!("{} {} is not in storeClosure", what, path));
                    }
                }
                // the bubblewrap scripts the launcher links are never in the sandbox
                for script in p.fhs.launcher_inits.keys() {
                    let r = flatnix::util::store_root(script).unwrap_or_default();
                    if roots.contains(r.as_str()) {
                        errs.push(format!("fhs.launcherInits {} is in storeClosure", script));
                    }
                }
            }
            Err(e) => errs.push(format!("cannot read storeClosure {}: {}", p.store_closure, e)),
        }
        if let Ok(s) = std::fs::read_to_string(&p.store_closure) {
            let roots: std::collections::BTreeSet<&str> = s.lines().filter(|l| !l.is_empty()).collect();
            for d in &p.command.path {
                let r = flatnix::util::store_root(&flatnix::util::canonicalize_filename(d)).unwrap_or_default();
                if !roots.contains(r.as_str()) {
                    errs.push(format!("command.path entry {} is not in storeClosure", d));
                }
            }
        }
        // Every seccomp variant the profile can select at run time (the
        // conditions evaluated both ways) must exist.
        match flatnix::context::Context::from_profile(&p.permissions) {
            Ok(ctx) => {
                for v in [false, true] {
                    let features = ctx.compute_allowed(&mut |_| v).features;
                    let bpf = format!(
                        "{}/{}.bpf",
                        p.seccomp.filters_dir,
                        flatnix::context::seccomp_filter_name(features)
                    );
                    if !flatnix::util::is_regular(&bpf) && !errs.iter().any(|e| e.contains(&bpf)) {
                        errs.push(format!("seccomp filter {} does not exist", bpf));
                    }
                }
            }
            Err(e) => errs.push(format!("permissions: {}", e)),
        }
        // [+] options.ioUring = "deny": the stacked filter as well
        if p.io_uring_denied() {
            let bpf = format!("{}/stacked/no-io-uring.bpf", p.seccomp.filters_dir);
            if !flatnix::util::is_regular(&bpf) {
                errs.push(format!("seccomp filter {} does not exist", bpf));
            }
        }
        for (what, path) in [
            ("seccomp.filtersDir", &p.seccomp.filters_dir),
            ("tools.bwrap", &p.tools.bwrap),
            ("tools.xdgDbusProxy", &p.tools.xdg_dbus_proxy),
        ] {
            if flatnix::util::lstat(path).is_none() {
                errs.push(format!("{} {} does not exist", what, path));
            }
        }
        if errs.is_empty() {
            flatnix::out::println(&format!("{}: ok", f));
        } else {
            for e in errs {
                flatnix::error(&format!("{}: {}", f, e));
            }
            bad += 1;
        }
    }
    if bad > 0 || files.is_empty() {
        1
    } else {
        0
    }
}

fn main() {
    flatnix::set_program("flatnix-profile-tool");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(|s| s.as_str()) {
        Some("parse-finish-args") => {
            let rest: Vec<String> = args[1..].iter().filter(|a| a.as_str() != "--").cloned().collect();
            match parse_finish_args(&rest) {
                Ok(c) => {
                    flatnix::out::println(&serde_json::to_string_pretty(&c.to_profile()).unwrap_or_default());
                    0
                }
                Err(e) => {
                    flatnix::error(&format!("invalid finish-arg {}", e));
                    2
                }
            }
        }
        Some("check-profile") if args.len() < 2 => {
            flatnix::error(&format!("check-profile needs at least one profile.json\n{}", USAGE));
            2
        }
        Some("check-profile") => check_profile(&args[1..]),
        Some("--version") => {
            flatnix::out::println(&format!("flatnix-profile-tool {}", flatnix::VERSION));
            0
        }
        Some("--help" | "-h") => {
            flatnix::out::print(USAGE);
            0
        }
        Some(cmd) => {
            flatnix::error(&format!(
                "unknown subcommand {:?}; wrappers and profiles are built by flatnix-mkprofile (lib/mkprofile)\n{}",
                cmd, USAGE
            ));
            2
        }
        None => {
            flatnix::error(USAGE.trim_end());
            2
        }
    };
    std::process::exit(code);
}
