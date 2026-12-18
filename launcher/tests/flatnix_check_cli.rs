// SPDX-License-Identifier: GPL-3.0-or-later
//
// `flatnix check` (docs/security-tradeoffs.md 5.5, 8.4): a desktop entry,
// a session D-Bus service and a program of a sandboxed app that an
// unsandboxed copy earlier in XDG_DATA_DIRS and on PATH shadows are
// reported; with the sandboxed ones first nothing is. Everything is in a
// test directory with a fake store, a throwaway HOME and an explicit PATH,
// XDG_DATA_HOME and XDG_DATA_DIRS: nothing of the machine running the tests
// is read, and no program is started.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_flatnix");

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("flatnix-check-cli-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(std::fs::canonicalize(&d).unwrap())
}

fn write(p: &Path, text: &str, mode: u32) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn link(target: &Path, at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    symlink(target, at).unwrap();
}

const ID: &str = "org.example.App";

/// The fake store: flatnix-run, the app's sandbox wrapper (launch script,
/// desktop entry and D-Bus service through flatnix-run, the profile) and
/// the unwrapped app. Returns (store, wrapper root, original root).
fn store(d: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let store = d.join("store");
    let run = store.join("00000000000000000000000000000001-flatnix-run-0.1/bin/flatnix-run");
    write(&run, "#!/bin/sh\nexit 0\n", 0o555);
    let orig = store.join("00000000000000000000000000000002-app-1.0");
    write(&orig.join("bin/app"), "#!/bin/sh\necho unsandboxed\n", 0o555);
    write(
        &orig.join(format!("share/applications/{}.desktop", ID)),
        "[Desktop Entry]\nType=Application\nName=App\nExec=app %U\n",
        0o444,
    );
    write(
        &orig.join(format!("share/dbus-1/services/{}.service", ID)),
        &format!(
            "[D-BUS Service]\nName={}\nExec={}/bin/app --gapplication-service\n",
            ID,
            orig.display()
        ),
        0o444,
    );

    let wrapped = store.join("00000000000000000000000000000003-app-1.0");
    let prof = wrapped.join(format!("share/flatnix/{}.profile.json", ID));
    let mut v: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/examples/org.gnome.TextEditor.profile.json"
        ))
        .unwrap(),
    )
    .unwrap();
    v["appId"] = serde_json::json!(ID);
    write(&prof, &v.to_string(), 0o444);
    let launch = format!(
        "{run} --profile {prof} -- {orig}/bin/app",
        run = run.display(),
        prof = prof.display(),
        orig = orig.display()
    );
    write(
        &wrapped.join("bin/app"),
        &format!("#!/bin/sh\nexec {} \"$@\"\n", launch),
        0o555,
    );
    write(
        &wrapped.join(format!("share/applications/{}.desktop", ID)),
        &format!("[Desktop Entry]\nType=Application\nName=App\nExec={} %U\n", launch),
        0o444,
    );
    write(
        &wrapped.join(format!("share/dbus-1/services/{}.service", ID)),
        &format!("[D-BUS Service]\nName={}\nExec={} --gapplication-service\n", ID, launch),
        0o444,
    );
    (store, wrapped, orig)
}

/// A profile directory (as /run/current-system/sw or ~/.nix-profile):
/// links to the package's bin/app, desktop entry, D-Bus service and, if
/// it has one, profile.
fn profile(at: &Path, pkg: &Path) {
    link(&pkg.join("bin/app"), &at.join("bin/app"));
    for rel in [
        format!("share/applications/{}.desktop", ID),
        format!("share/dbus-1/services/{}.service", ID),
        format!("share/flatnix/{}.profile.json", ID),
    ] {
        if pkg.join(&rel).exists() {
            link(&pkg.join(&rel), &at.join(&rel));
        }
    }
}

/// The command's configuration: the fake store and `indexes`.
fn config(d: &Path, store: &Path, indexes: &[PathBuf]) -> String {
    let cfg = d.join("config.json");
    let idx: Vec<String> = indexes.iter().map(|i| format!("\"{}\"", i.display())).collect();
    std::fs::write(
        &cfg,
        format!(
            r#"{{"schemaVersion":1,"indexes":[{}],"storeDir":"{}","reportDirs":[]}}"#,
            idx.join(","),
            store.display()
        ),
    )
    .unwrap();
    cfg.to_str().unwrap().to_string()
}

/// Run `flatnix check` with PATH = `bins` and XDG_DATA_DIRS = `data`.
fn check(d: &Path, cfg: &str, bins: &[&Path], data: &[&Path]) -> (i32, String, String) {
    let join = |v: &[&Path]| v.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(":");
    let out = Command::new(BIN)
        .arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .arg("check")
        .env_clear()
        .env("HOME", d.join("home"))
        .env("XDG_DATA_HOME", d.join("home/.local/share"))
        .env("PATH", join(bins))
        .env("XDG_DATA_DIRS", join(data))
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn unsandboxed_copies_first_are_reported() {
    let t = tmp("shadow");
    let d = &t.0;
    let (store, wrapped, orig) = store(d);
    let sys = d.join("sw");
    let user = d.join("nix-profile");
    profile(&sys, &wrapped);
    profile(&user, &orig);
    let cfg = config(d, &store, &[]);

    // the unwrapped copy first (~/.nix-profile before the system profile)
    let (code, out, err) = check(
        d,
        &cfg,
        &[&user.join("bin"), &sys.join("bin")],
        &[&user.join("share"), &sys.join("share")],
    );
    assert_eq!(code, 1, "stdout: {}\nstderr: {}", out, err);
    let first = |rel: &str| format!("{}/{}", user.display(), rel);
    for (kind, name, rel) in [
        ("program", "app".to_string(), "bin/app".to_string()),
        (
            "desktop entry",
            format!("{}.desktop", ID),
            format!("share/applications/{}.desktop", ID),
        ),
        (
            "D-Bus service",
            format!("{}.service", ID),
            format!("share/dbus-1/services/{}.service", ID),
        ),
    ] {
        let line = out
            .lines()
            .find(|l| l.starts_with(&format!("{} {}: ", kind, name)))
            .unwrap_or_else(|| panic!("{} {} not reported:\n{}", kind, name, out));
        assert!(line.contains(&first(&rel)), "{}", line);
    }

    // the sandboxed ones first: nothing to report
    let (code, out, err) = check(
        d,
        &cfg,
        &[&sys.join("bin"), &user.join("bin")],
        &[&sys.join("share"), &user.join("share")],
    );
    assert_eq!(code, 0, "stdout: {}\nstderr: {}", out, err);
    assert!(!out.contains(ID) && !out.contains("program app"), "{}", out);
}

/// A desktop environment's menu editor writes its own copy of an entry to
/// XDG_DATA_HOME: it comes first, but it starts the sandboxed program.
#[test]
fn an_entry_that_starts_the_sandboxed_program_is_not_reported() {
    let t = tmp("menu-editor");
    let d = &t.0;
    let (store, wrapped, _orig) = store(d);
    let sys = d.join("sw");
    profile(&sys, &wrapped);
    write(
        &d.join(format!("home/.local/share/applications/{}.desktop", ID)),
        "[Desktop Entry]\nType=Application\nName=App\nExec=app %U\nNoDisplay=true\n",
        0o644,
    );
    let cfg = config(d, &store, &[]);
    let (code, out, err) = check(d, &cfg, &[&sys.join("bin")], &[&sys.join("share")]);
    assert_eq!(code, 0, "stdout: {}\nstderr: {}", out, err);
}

/// The app indexes name the sandboxed app even when its own profile is in
/// neither PATH nor XDG_DATA_DIRS.
#[test]
fn an_indexed_app_shadowed_by_the_only_copy_found_is_reported() {
    let t = tmp("index");
    let d = &t.0;
    let (store, wrapped, orig) = store(d);
    let user = d.join("nix-profile");
    profile(&user, &orig);
    let idx = store.join("00000000000000000000000000000004-index/apps.json");
    write(
        &idx,
        &format!(
            r#"{{"schemaVersion":1,"apps":{{"{id}":"{p}"}}}}"#,
            id = ID,
            p = wrapped.join(format!("share/flatnix/{}.profile.json", ID)).display()
        ),
        0o444,
    );
    let cfg = config(d, &store, &[idx]);
    let (code, out, err) = check(d, &cfg, &[&user.join("bin")], &[&user.join("share")]);
    assert_eq!(code, 1, "stdout: {}\nstderr: {}", out, err);
    for kind in ["program app: ", "desktop entry ", "D-Bus service "] {
        assert!(
            out.lines().any(|l| l.starts_with(kind)),
            "{} not reported:\n{}",
            kind,
            out
        );
    }
}
