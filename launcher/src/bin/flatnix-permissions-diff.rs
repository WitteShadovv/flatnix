// SPDX-License-Identifier: GPL-3.0-or-later
//
//! flatnix-permissions-diff: which sandboxed apps gained or lost permissions
//! between two generations (docs/updates.md 2). Read-only; needs no network
//! and no evaluation. Also writes the manifests at build time (modules).

use flatnix::permdiff;

const USAGE: &str = "usage:
  flatnix-permissions-diff [--json] [--exit-code] OLD [NEW]
  flatnix-permissions-diff --activation OLD NEW
  flatnix-permissions-diff --write-manifest OUT --roots FILE [--installed FILE] [--db FILE --arch ARCH] [--db-generated DATE]
  flatnix-permissions-diff --version | --help

OLD and NEW are permission manifests, NixOS systems (etc/flatnix/permissions.json,
e.g. /run/current-system, /nix/var/nix/profiles/system-42-link, ./result) or
Home Manager generations (flatnix-permissions.json). NEW defaults to
/run/current-system.

  --json        machine-readable output
  --exit-code   exit 1 when an app was added, widened its permissions or
                lost its sandbox (still installed, now unsandboxed)
  --activation  for activation scripts: silent when OLD has no manifest or
                nothing changed. Never fails
";

fn die(msg: &str) -> ! {
    flatnix::error(msg);
    std::process::exit(2);
}

fn die_usage(msg: Option<&str>) -> ! {
    flatnix::usage_error(msg, USAGE);
    std::process::exit(2);
}

fn write_manifest(args: &[String]) -> i32 {
    let mut out = None;
    let mut roots = None;
    let mut db = None;
    let mut arch = None;
    let mut generated = None;
    let mut installed = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || {
            it.next()
                .cloned()
                .unwrap_or_else(|| die(&format!("{} needs a value", a)))
        };
        match a.as_str() {
            "--write-manifest" => out = Some(val()),
            "--roots" => roots = Some(val()),
            "--db" => db = Some(val()),
            "--arch" => arch = Some(val()),
            "--db-generated" => generated = Some(val()),
            "--installed" => installed = Some(val()),
            _ => die_usage(Some(&format!("unknown argument {}", a))),
        }
    }
    let (Some(out), Some(roots)) = (out, roots) else {
        die_usage(None)
    };
    let roots: Vec<String> = std::fs::read_to_string(&roots)
        .unwrap_or_else(|e| die(&format!("{}: {}", roots, e)))
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    let db_value = db.map(|f| {
        let text = std::fs::read_to_string(&f).unwrap_or_else(|e| die(&format!("{}: {}", f, e)));
        serde_json::from_str::<serde_json::Value>(&text).unwrap_or_else(|e| die(&format!("{}: {}", f, e)))
    });
    let arch = arch.unwrap_or_else(|| "x86_64".into());
    let m = permdiff::build_manifest(
        &roots,
        db_value.as_ref().map(|v| (v, arch.as_str())),
        generated.as_deref(),
        installed.as_deref(),
    )
    .unwrap_or_else(|e| die(&e));
    let text = serde_json::to_string_pretty(&m).unwrap_or_else(|e| die(&e.to_string()));
    std::fs::write(&out, text + "\n").unwrap_or_else(|e| die(&format!("{}: {}", out, e)));
    0
}

fn main() {
    flatnix::set_program("flatnix-permissions-diff");
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        flatnix::out::print(USAGE);
        return;
    }
    if args.first().map(String::as_str) == Some("--version") {
        flatnix::out::println(&format!("flatnix-permissions-diff {}", flatnix::VERSION));
        return;
    }
    if args.first().map(String::as_str) == Some("--write-manifest") {
        std::process::exit(write_manifest(&args));
    }
    let (mut json, mut exit_code, mut activation) = (false, false, false);
    let mut paths = Vec::new();
    for a in &args {
        match a.as_str() {
            "--json" => json = true,
            "--exit-code" => exit_code = true,
            "--activation" => activation = true,
            s if s.starts_with('-') => die_usage(Some(&format!("unknown option {}", s))),
            _ => paths.push(a.clone()),
        }
    }
    if paths.is_empty() || paths.len() > 2 || (activation && paths.len() != 2) {
        die_usage(None);
    }
    let old_path = paths[0].clone();
    let new_path = paths.get(1).cloned().unwrap_or_else(|| "/run/current-system".into());
    let load = |p: &str| match permdiff::load(p) {
        Ok(m) => m,
        // no previous system yet (first boot, first activation)
        Err(_) if activation && !std::path::Path::new(p).exists() => None,
        Err(e) if activation => {
            // best effort: a failed write must not fail the activation
            let _ = std::io::Write::write_all(
                &mut std::io::stderr(),
                format!("flatnix: cannot compare sandbox permissions: {}\n", e).as_bytes(),
            );
            std::process::exit(0);
        }
        Err(e) => die(&e),
    };
    let (old, new) = (load(&old_path), load(&new_path));
    let (Some((old_file, old)), Some((new_file, new))) = (old, new) else {
        if activation {
            return;
        }
        die(&format!(
            "no flatnix permissions manifest in {} (built before flatnix wrote one, or without flatnix)",
            if permdiff::load(&old_path).ok().flatten().is_none() {
                &old_path
            } else {
                &new_path
            }
        ));
    };
    let diffs = permdiff::diff(&old, &new);
    let mut out = String::new();
    if json {
        out = serde_json::to_string_pretty(&permdiff::to_json(&diffs)).unwrap_or_default() + "\n";
    } else if diffs.is_empty() {
        if !activation {
            out = format!(
                "flatnix: no sandbox permission changes ({} -> {})\n",
                old_file, new_file
            );
        }
    } else {
        out = format!(
            "flatnix: sandbox permission changes ({} -> {}):\n",
            if activation {
                old_path.as_str()
            } else {
                old_file.as_str()
            },
            if activation {
                "this generation"
            } else {
                new_file.as_str()
            }
        );
        out.push_str(&permdiff::format(&diffs));
        if activation {
            out.push_str("  (flatnix-permissions-diff --help; security.flatnix.permissionChanges)\n");
        }
    }
    if let Err(e) = flatnix::out::write_stdout(&out) {
        // activation output is informational: never fail the switch over it
        if activation {
            std::process::exit(0);
        }
        flatnix::out::exit_on_error(&e);
    }
    if exit_code
        && diffs
            .iter()
            .any(|d| d.kind == permdiff::Kind::Added || (d.kind != permdiff::Kind::Removed && d.widened()))
    {
        std::process::exit(1);
    }
}
