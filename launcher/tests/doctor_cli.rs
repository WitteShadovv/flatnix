// SPDX-License-Identifier: GPL-3.0-or-later
//
// `flatnix doctor` as a command: its arguments, its output and its exit
// status. The probes themselves are unit-tested against a faked host
// (src/doctor_tests.rs); here the command runs with an empty environment,
// a throwaway HOME and runtime directory and a configuration whose index
// and report directory are in a test directory, so there is no session
// bus and no Wayland session, and no flatnix configuration of the machine
// running the tests is read. It starts nothing.

use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_flatnix");

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("flatnix-doctor-cli-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(std::fs::canonicalize(&d).unwrap())
}

fn doctor(d: &Dir, args: &[&str]) -> std::process::Output {
    let cfg = d.0.join("config.json");
    std::fs::write(
        &cfg,
        serde_json::json!({
            "schemaVersion": 1,
            "indexes": [d.0.join("apps.json")],
            "reportDirs": [d.0.join("report")],
            "storeDir": d.0.join("store"),
        })
        .to_string(),
    )
    .unwrap();
    Command::new(BIN)
        .arg(format!("--flatnix-config={}", cfg.display()))
        .arg("--")
        .arg("doctor")
        .args(args)
        .env_clear()
        .env("HOME", &d.0)
        .env("XDG_RUNTIME_DIR", &d.0)
        .env("XDG_DATA_DIRS", d.0.join("share"))
        .env("PATH", d.0.join("bin"))
        .output()
        .unwrap()
}

#[test]
fn takes_no_arguments() {
    let d = tmp("args");
    let o = doctor(&d, &["--json"]);
    assert_eq!(o.status.code(), Some(125));
    assert!(String::from_utf8_lossy(&o.stderr).contains("flatnix doctor: takes no arguments"));
}

#[test]
fn one_line_per_item_and_fails_without_a_session_bus() {
    let d = tmp("run");
    let o = doctor(&d, &[]);
    let out = String::from_utf8_lossy(&o.stdout);
    let status: Vec<&str> = out
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with("      fix: ") && !l.contains(" passed, "))
        .collect();
    for (l, name) in status.iter().zip([
        "user namespaces",
        "Landlock",
        "Linux security modules",
        "xdg-desktop-portal",
        "portal backend",
        "Wayland security context",
        "PipeWire socket",
        "PulseAudio socket",
        "X server on TCP",
        "Flathub database",
        "Spawn portal",
        "desktop components",
        "unsandboxed copies",
        "runtime override files",
        "user directories",
    ]) {
        let (label, rest) = l.split_once("  ").unwrap();
        assert!(["PASS", "WARN", "FAIL", "SKIP"].contains(&label), "{}", l);
        assert!(rest.starts_with(&format!("{}: ", name)), "{}", l);
    }
    assert_eq!(status.len(), 15, "{}", out);
    // no session bus and no portal backend: FAIL, exit 1
    assert!(
        out.contains("FAIL  xdg-desktop-portal: cannot reach the session bus"),
        "{}",
        out
    );
    assert!(out.contains("FAIL  portal backend: "), "{}", out);
    assert!(out.contains("SKIP  Wayland security context: "), "{}", out);
    // the Flathub database line is not pinned: it reads the user's Home
    // Manager profile, which a developer machine may have
    assert!(out.contains("PASS  unsandboxed copies: "), "{}", out);
    assert!(out.contains("\n      fix: "), "{}", out);
    assert_eq!(o.status.code(), Some(1));
}

/// The user directories of the installed apps: an app may have written the file
/// that names them, and the warnings of a launch stay out.
#[test]
fn a_lost_user_directory_is_shown_as_text() {
    let d = tmp("user-dirs");
    let mut apps = serde_json::Map::new();
    std::fs::create_dir_all(d.0.join("store")).unwrap();
    for id in ["org.example.A", "org.example.B"] {
        let mut v: serde_json::Value =
            serde_json::from_str(include_str!("../../docs/examples/org.gnome.TextEditor.profile.json")).unwrap();
        v["appId"] = id.into();
        v["permissions"]["context"]["filesystems"] = serde_json::json!(["xdg-download"]);
        let p = d.0.join("store").join(id);
        std::fs::write(&p, v.to_string()).unwrap();
        apps.insert(id.into(), p.to_str().unwrap().into());
    }
    let index = d.0.join("store/apps.json");
    let text = serde_json::json!({ "schemaVersion": 1, "apps": apps, "users": {} });
    std::fs::write(&index, text.to_string()).unwrap();
    std::os::unix::fs::symlink(&index, d.0.join("apps.json")).unwrap();
    for (file, text) in [
        (
            ".config/user-dirs.dirs",
            "XDG_DOWNLOAD_DIR=\"/none. Run \x1b]0;x\x07\"\n",
        ),
        (
            ".local/share/flatpak/overrides/global",
            "[Context]\nfilesystems=teleport;\n",
        ),
    ] {
        let p = d.0.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let o = doctor(&d, &[]);
    let (out, err) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let want = "WARN  user directories: files saved in xdg-download are lost when the app closes \
                (org.example.A, org.example.B): there is no \"/none. Run \\u{1b}]0;x\\u{7}\"\n";
    assert!(out.contains(want), "{}", out);
    assert!(!err.contains("teleport"), "{}", err);
}
