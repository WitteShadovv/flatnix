// SPDX-License-Identifier: GPL-3.0-or-later
//
// `flatnix` as a program, as a new user calls it: by package or program
// name instead of the app ID, with a mistyped name, with `--help` after a
// subcommand, and with no arguments. Two indexed profiles in a fake store
// and a throwaway HOME; nothing is started.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_flatnix");
const EXAMPLE: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
const APP: &str = "org.gnome.TextEditor";
const OTHER: &str = "org.example.Other";

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("flatnix-names-cli-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for s in ["home", "rt", "data"] {
        std::fs::create_dir_all(d.join(s)).unwrap();
    }
    Dir(std::fs::canonicalize(&d).unwrap())
}

/// The example profile (package gnome-text-editor, program
/// gnome-text-editor) and a second app, changed by `other`; the command's
/// configuration.
fn setup(d: &Path, mut other: impl FnMut(&mut serde_json::Value)) -> String {
    let store = d.join("store");
    let mut entries = vec![];
    for (i, id) in [APP, OTHER].iter().enumerate() {
        let pdir = store.join(format!("000000000000000000000000000000{}a-app/share/flatnix", i));
        std::fs::create_dir_all(&pdir).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        if *id == OTHER {
            v["appId"] = serde_json::json!(OTHER);
            v["match"]["dbRef"] = serde_json::json!(format!("app/{}/x86_64/stable", OTHER));
            v["match"]["desktopFiles"] = serde_json::json!([format!("{}.desktop", OTHER)]);
            v["match"]["layers"] = serde_json::json!([format!("flathub:{}", OTHER)]);
            v["match"]["package"]["pname"] = serde_json::json!("other-app");
            v["match"]["package"]["name"] = serde_json::json!("other-app-1.0");
            v["command"]["binaries"] =
                serde_json::json!({ "other": "/nix/store/00000000000000000000000000000000-other/bin/other" });
            other(&mut v);
        }
        let prof = pdir.join(format!("{}.profile.json", id));
        std::fs::write(&prof, v.to_string()).unwrap();
        entries.push(format!(r#""{}":"{}""#, id, prof.display()));
    }
    let idir = store.join("0000000000000000000000000000000b-index");
    std::fs::create_dir_all(&idir).unwrap();
    let idx = idir.join("apps.json");
    std::fs::write(
        &idx,
        format!(r#"{{"schemaVersion":1,"apps":{{{}}}}}"#, entries.join(",")),
    )
    .unwrap();
    let cfg = d.join("config.json");
    std::fs::write(
        &cfg,
        format!(
            r#"{{"schemaVersion":1,"indexes":["{}"],"storeDir":"{}"}}"#,
            idx.display(),
            store.display()
        ),
    )
    .unwrap();
    cfg.to_str().unwrap().to_string()
}

fn run(d: &Path, cfg: Option<&str>, args: &[&str]) -> Output {
    let mut c = Command::new(BIN);
    if let Some(cfg) = cfg {
        c.arg(format!("--flatnix-config={}", cfg)).arg("--");
    }
    c.args(args)
        .env_clear()
        .env("PATH", "")
        .env("HOME", d.join("home"))
        .env("XDG_RUNTIME_DIR", d.join("rt"))
        .env("XDG_DATA_HOME", d.join("data"))
        .env("XDG_CONFIG_HOME", d.join("home/.config"))
        .env("XDG_DATA_DIRS", d.join("share"))
        .env("FLATPAK_USER_DIR", d.join("fp-user"))
        .env("FLATPAK_SYSTEM_DIR", d.join("fp-sys"))
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn package_and_program_names_resolve_to_the_app_id() {
    let d = tmp("resolve");
    let cfg = setup(&d.0, |_| {});
    let by_id = run(&d.0, Some(&cfg), &["permissions", APP]);
    assert!(by_id.status.success(), "{}", stderr(&by_id));
    // the package's pname and the program's name
    for name in ["gnome-text-editor", "gnome-text-editor-51.0"] {
        let o = run(&d.0, Some(&cfg), &["permissions", name]);
        assert!(o.status.success(), "{}: {}", name, stderr(&o));
        assert_eq!(stdout(&o), stdout(&by_id), "{}", name);
        let o = run(&d.0, Some(&cfg), &["info", name]);
        assert!(o.status.success(), "{}: {}", name, stderr(&o));
        assert_eq!(stdout(&o), stdout(&run(&d.0, Some(&cfg), &["info", APP])), "{}", name);
        let o = run(&d.0, Some(&cfg), &["info", "-r", name]);
        assert_eq!(stdout(&o), format!("app/{}/x86_64/stable\n", APP), "{}", stderr(&o));
        let o = run(&d.0, Some(&cfg), &["info", "--arch=riscv64", name]);
        assert!(stderr(&o).contains(&format!("{} is built for", APP)), "{}", stderr(&o));
    }
    let o = run(&d.0, Some(&cfg), &["info", "--show-permissions", "other"]);
    assert!(o.status.success(), "{}", stderr(&o));
    // the hidden wrapped program is no name of the app
    let o = run(&d.0, Some(&cfg), &["info", ".gnome-text-editor-wrapped"]);
    assert_ne!(o.status.code(), Some(0), "{}", stdout(&o));
}

#[test]
fn a_mistyped_name_gets_did_you_mean() {
    let d = tmp("mean");
    let cfg = setup(&d.0, |_| {});
    for (args, code) in [
        (&["info", "gnome-text-edit"][..], 1),
        (&["permissions", "gnome-texteditor"][..], 1),
        (&["permissions", "org.gnome.TextEdit"][..], 1),
        (&["info", "TextEditor"][..], 1),
        (&["permissions", "texteditor"][..], 1),
    ] {
        let o = run(&d.0, Some(&cfg), args);
        assert_eq!(o.status.code(), Some(code), "{:?}: {}", args, stderr(&o));
        let err = stderr(&o);
        assert!(err.contains(&format!("did you mean {}?", APP)), "{:?}: {}", args, err);
        // not a bare usage error
        assert!(!err.contains("usage:"), "{:?}: {}", args, err);
    }
    // nothing close: no guess, but the way to list the apps
    let o = run(&d.0, Some(&cfg), &["info", "zzzzqqq"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!stderr(&o).contains("did you mean"), "{}", stderr(&o));
    assert!(stderr(&o).contains("flatnix list"), "{}", stderr(&o));
}

/// With onlyListedApps an installed app can be unknown because nobody listed it.
#[test]
fn an_unknown_name_may_be_an_app_that_is_not_listed() {
    let d = tmp("listed");
    let cfg = setup(&d.0, |_| {});
    let rep = d.0.join("store/0000000000000000000000000000000c-report");
    std::fs::create_dir_all(&rep).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    v["reportDirs"] = serde_json::json!([rep]);
    std::fs::write(&cfg, v.to_string()).unwrap();
    for (mode, says) in [("null", false), (r#"{"leftAlone":3}"#, true)] {
        std::fs::write(rep.join("report.json"), format!(r#"{{"onlyListedApps":{}}}"#, mode)).unwrap();
        for args in [
            ["info", "zzzzqqq"],
            ["permissions", "gnome-text-edit"],
            ["info", "org.example.None"],
        ] {
            let o = run(&d.0, Some(&cfg), &args);
            assert_eq!(o.status.code(), Some(1), "{:?}", args);
            assert_eq!(
                stderr(&o).contains("onlyListedApps"),
                says,
                "{:?}: {}",
                args,
                stderr(&o)
            );
        }
    }
}

#[test]
fn a_name_of_two_apps_is_refused_with_both_ids() {
    let d = tmp("ambiguous");
    let cfg = setup(&d.0, |v| {
        v["command"]["binaries"] = serde_json::json!({ "gnome-text-editor": "/nix/store/00000000000000000000000000000000-other/bin/gnome-text-editor" });
    });
    let o = run(&d.0, Some(&cfg), &["permissions", "gnome-text-editor"]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains(APP) && err.contains(OTHER), "{}", err);
    assert!(err.contains("Give the app ID"), "{}", err);
}

#[test]
fn an_app_id_is_never_taken_by_a_program_of_that_name() {
    let d = tmp("idfirst");
    // the other app ships a program named like the first app's ID
    let cfg = setup(&d.0, |v| {
        v["command"]["binaries"] =
            serde_json::json!({ APP: "/nix/store/00000000000000000000000000000000-other/bin/x" });
    });
    let o = run(&d.0, Some(&cfg), &["info", APP]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stdout(&o).contains(APP) && !stdout(&o).contains(OTHER),
        "{}",
        stdout(&o)
    );
    // a resolved name says which app it is
    let o = run(&d.0, Some(&cfg), &["info", "other-app"]);
    assert!(
        stderr(&o).contains(&format!("other-app is {}", OTHER)),
        "{}",
        stderr(&o)
    );
}

#[test]
fn cves_takes_names_too() {
    let d = tmp("cves");
    let cfg = setup(&d.0, |_| {});
    // not enabled in this configuration: the name must pass the parser and
    // reach the "not enabled" message, not a usage error about the name
    let o = run(&d.0, Some(&cfg), &["cves", "gnome-text-editor"]);
    assert!(!stderr(&o).contains("not an app ID"), "{}", stderr(&o));
}

#[test]
fn subcommand_help_and_bare_flatnix() {
    let d = tmp("help");
    let cfg = setup(&d.0, |_| {});
    let full = run(&d.0, Some(&cfg), &["--help"]);
    assert!(full.status.success());
    for sub in [
        "info",
        "permissions",
        "list",
        "report",
        "check",
        "doctor",
        "cves",
        "run",
    ] {
        for h in ["--help", "-h"] {
            let o = run(&d.0, Some(&cfg), &[sub, h]);
            assert_eq!(o.status.code(), Some(0), "{} {}: {}", sub, h, stderr(&o));
            assert!(stdout(&o).starts_with("usage:"), "{} {}: {}", sub, h, stdout(&o));
        }
    }
    // --help as an option's value, and after an unknown command, is no
    // request for the help
    for args in [
        &["info", "--file-access", "-h", APP][..],
        &["list", "--columns", "--help"][..],
        &["bogus", "--help"][..],
    ] {
        let o = run(&d.0, Some(&cfg), args);
        assert!(!stdout(&o).starts_with("usage:"), "{:?}: {}", args, stdout(&o));
    }
    // after `--`, --help is an argument of the program `run` starts
    let o = run(&d.0, Some(&cfg), &["run", "nixpkgs#hello", "--", "--help"]);
    assert!(!stdout(&o).starts_with("usage:"), "{}", stdout(&o));
    // bare `flatnix`: the help, not an error
    for c in [Some(cfg.as_str()), None] {
        let o = run(&d.0, c, &[]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(stdout(&o), stdout(&full));
    }
}
