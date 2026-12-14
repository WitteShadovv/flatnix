// SPDX-License-Identifier: GPL-3.0-or-later
//
// The `flatpak` shim as a program (docs/architecture.md 6.15): a flatnix
// app id goes to flatnix-run with exactly the indexed profile and the app's
// arguments after `--`; everything else reaches the real flatpak with its
// argv unchanged; refused runs and runs without a real flatpak start
// nothing. The configurations search no directory besides PATH (empty),
// so a flatpak installed on the machine running the tests is never run.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_flatpak-shim");

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("flatnix-shim-cli-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(std::fs::canonicalize(&d).unwrap())
}

/// A recording stub: its argv, one per line, in `<dir>/<name>.argv`.
fn stub(d: &Path, name: &str) -> String {
    let p = d.join(name);
    let mut f = std::fs::File::create(&p).unwrap();
    writeln!(
        f,
        "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > {d}/{n}.argv\n",
        d = d.display(),
        n = name
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_str().unwrap().to_string()
}

/// A fake store holding one profile for `org.example.App` and an index.
fn setup(d: &Path, real: Option<&str>, host_flatpak: &str) -> (String, String) {
    let store = d.join("store");
    let pdir = store.join("0000000000000000000000000000000a-app/share/flatnix");
    std::fs::create_dir_all(&pdir).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/examples/org.gnome.TextEditor.profile.json"
        ))
        .unwrap(),
    )
    .unwrap();
    v["appId"] = serde_json::json!("org.example.App");
    let prof = pdir.join("org.example.App.profile.json");
    std::fs::write(&prof, v.to_string()).unwrap();
    let idir = store.join("0000000000000000000000000000000b-index");
    std::fs::create_dir_all(&idir).unwrap();
    let idx = idir.join("apps.json");
    std::fs::write(
        &idx,
        format!(
            r#"{{"schemaVersion":1,"apps":{{"org.example.App":"{}"}}}}"#,
            prof.display()
        ),
    )
    .unwrap();
    let cfg = d.join("config.json");
    let real = real.map(|r| format!("\"{}\"", r)).unwrap_or_else(|| "null".into());
    std::fs::write(
        &cfg,
        format!(
            r#"{{"schemaVersion":1,"flatnixRun":"{run}","realFlatpak":{real},"indexes":["{idx}"],"storeDir":"{store}","hostFlatpak":"{hf}","fallbackDirs":[]}}"#,
            run = stub(d, "flatnix-run"),
            real = real,
            idx = idx.display(),
            store = store.display(),
            hf = host_flatpak,
        ),
    )
    .unwrap();
    (cfg.to_str().unwrap().to_string(), prof.to_str().unwrap().to_string())
}

fn shim(cfg: &str, args: &[&str]) -> std::process::Output {
    Command::new(BIN)
        .arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .args(args)
        .env("PATH", "")
        .env_remove("GIO_LAUNCHED_DESKTOP_FILE")
        .env_remove("GIO_LAUNCHED_DESKTOP_FILE_PID")
        .output()
        .unwrap()
}

/// The shim as GLib launches a desktop entry: GIO_LAUNCHED_DESKTOP_FILE,
/// and GIO_LAUNCHED_DESKTOP_FILE_PID = the shim's pid (`same_pid`) or not.
fn shim_from_entry(cfg: &str, entry: &Path, same_pid: bool, args: &[&str]) -> std::process::Output {
    let pid = if same_pid { "$$" } else { "1" };
    Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("GIO_LAUNCHED_DESKTOP_FILE_PID={} exec \"$0\" \"$@\"", pid))
        .arg(BIN)
        .arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .args(args)
        .env("PATH", "")
        .env("GIO_LAUNCHED_DESKTOP_FILE", entry)
        .output()
        .unwrap()
}

fn lines(p: &Path) -> Option<Vec<String>> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.lines().map(str::to_string).collect())
}

fn have_sh() -> bool {
    Path::new("/bin/sh").exists()
}

#[test]
fn flatnix_app_goes_to_flatnix_run() {
    if !have_sh() {
        return;
    }
    let d = tmp("run");
    let real = stub(&d.0, "flatpak");
    let (cfg, prof) = setup(&d.0, Some(&real), "dispatch");
    let o = shim(
        &cfg,
        &["run", "--command=app", "org.example.App", "--profile=/evil", "@@", "x"],
    );
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(
        lines(&d.0.join("flatnix-run.argv")).unwrap(),
        ["--profile", &prof, "--", "app", "--profile=/evil", "@@", "x"]
    );
    assert!(lines(&d.0.join("flatpak.argv")).is_none(), "the real flatpak ran");
}

#[test]
fn everything_else_reaches_the_real_flatpak_unchanged() {
    if !have_sh() {
        return;
    }
    let d = tmp("pass");
    let real = stub(&d.0, "flatpak");
    let (cfg, _) = setup(&d.0, Some(&real), "dispatch");
    for args in [
        &["run", "--sandbox", "--command=x", "org.other.App", "a b", ""][..],
        &["install", "--user", "flathub", "org.example.App"],
        &["--verbose", "ps", "--columns=instance"],
        &["kill", "org.example.App"],
        &["--user", "run", "org.example.App"],
        &["run", "../../org.example.App"],
        &[],
    ] {
        let _ = std::fs::remove_file(d.0.join("flatpak.argv"));
        let o = shim(&cfg, args);
        assert!(o.status.success(), "{:?}: {:?}", args, o);
        let want: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert_eq!(lines(&d.0.join("flatpak.argv")).unwrap(), want, "{:?}", args);
        assert!(lines(&d.0.join("flatnix-run.argv")).is_none());
    }
}

#[test]
fn refused_runs_start_nothing() {
    if !have_sh() {
        return;
    }
    let d = tmp("refuse");
    let real = stub(&d.0, "flatpak");
    let (cfg, _) = setup(&d.0, Some(&real), "dispatch");
    for args in [
        &["run", "--sandbox", "org.example.App"][..],
        &["run", "--filesystem=host", "org.example.App"],
        &["run", "--command=../../bin/sh", "org.example.App"],
        &["run", "--command=-c", "org.example.App"],
        &["run", "--arch=notanarch", "org.example.App"],
        // what an app can inject into its portal-written line
        &[
            "run",
            "--command=x",
            "--file-forwarding",
            "org.example.App",
            "@@",
            "/etc/shadow",
            "@@",
        ],
    ] {
        let o = shim(&cfg, args);
        assert_eq!(o.status.code(), Some(125), "{:?}: {:?}", args, o);
        assert!(lines(&d.0.join("flatnix-run.argv")).is_none(), "{:?}", args);
        assert!(lines(&d.0.join("flatpak.argv")).is_none(), "{:?}", args);
    }
}

#[test]
fn without_a_real_flatpak() {
    if !have_sh() {
        return;
    }
    let d = tmp("noreal");
    let (cfg, prof) = setup(&d.0, None, "dispatch");
    for args in [&["run", "org.other.App"][..], &["install", "x"], &["--version"]] {
        let o = shim(&cfg, args);
        assert_eq!(o.status.code(), Some(127), "{:?}: {:?}", args, o);
        assert!(String::from_utf8_lossy(&o.stderr).contains("no real flatpak"));
    }
    assert!(lines(&d.0.join("flatnix-run.argv")).is_none());
    // native ps of an empty runtime dir
    let o = Command::new(BIN)
        .arg(format!("--flatnix-config={}", cfg))
        .args(["--", "ps", "--columns=instance,application"])
        .env("PATH", "")
        .env("XDG_RUNTIME_DIR", &d.0)
        .output()
        .unwrap();
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(o.stdout, b"");
    // flatnix apps still run
    let o = shim(&cfg, &["run", "org.example.App"]);
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(
        lines(&d.0.join("flatnix-run.argv")).unwrap(),
        ["--profile", &prof, "--"]
    );
}

#[test]
fn yield_mode_passes_everything_through() {
    if !have_sh() {
        return;
    }
    let d = tmp("yield");
    let real = stub(&d.0, "flatpak");
    let (cfg, _) = setup(&d.0, Some(&real), "yield");
    let o = shim(&cfg, &["run", "org.example.App"]);
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(lines(&d.0.join("flatpak.argv")).unwrap(), ["run", "org.example.App"]);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_none());
}

#[test]
fn needs_its_configuration() {
    for args in [
        &[][..],
        &["run", "org.example.App"],
        &["--flatnix-config=/nonexistent", "--", "ps"],
    ] {
        let o = Command::new(BIN).args(args).output().unwrap();
        assert_eq!(o.status.code(), Some(125), "{:?}: {:?}", args, o);
    }
}

#[test]
fn the_launching_entry_must_be_for_the_app() {
    if !have_sh() {
        return;
    }
    let d = tmp("origin");
    let real = stub(&d.0, "flatpak");
    let (cfg, prof) = setup(&d.0, Some(&real), "dispatch");
    // a DynamicLauncher entry of another app whose %c expanded to
    // `x org.example.App`: the request names org.example.App
    let other = d.0.join("org.other.App.l.desktop");
    std::fs::write(
        &other,
        "[Desktop Entry]\nName=l\nExec=flatpak run --command='%c' 'org.other.App'\nX-Flatpak=org.other.App\n",
    )
    .unwrap();
    let args = ["run", "--command=x", "org.example.App", "a", "org.other.App"];
    let o = shim_from_entry(&cfg, &other, true, &args);
    assert_eq!(o.status.code(), Some(125), "{:?}", o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("org.other.App"), "{:?}", o);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_none());
    assert!(lines(&d.0.join("flatpak.argv")).is_none());
    // the variables of an ancestor's launch (another pid) bind nothing
    let o = shim_from_entry(&cfg, &other, false, &args);
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(
        lines(&d.0.join("flatnix-run.argv")).unwrap(),
        ["--profile", &prof, "--", "x", "a", "org.other.App"]
    );
    // the app's own entry runs it; a missing entry is refused
    let _ = std::fs::remove_file(d.0.join("flatnix-run.argv"));
    let own = d.0.join("org.example.App.l.desktop");
    std::fs::write(&own, "[Desktop Entry]\nName=l\nX-Flatpak=org.example.App\n").unwrap();
    let o = shim_from_entry(&cfg, &own, true, &args);
    assert!(o.status.success(), "{:?}", o);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_some());
    let _ = std::fs::remove_file(d.0.join("flatnix-run.argv"));
    let o = shim_from_entry(&cfg, &d.0.join("gone.desktop"), true, &args);
    assert_eq!(o.status.code(), Some(125), "{:?}", o);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_none());
}
