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
            ID.to_string(),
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

/// A user's own entry that sets variables with `env` first.
#[test]
fn an_entry_that_starts_the_program_through_env_is_not_reported() {
    let t = tmp("env-entry");
    let d = &t.0;
    let (store, wrapped, orig) = store(d);
    let sys = d.join("sw");
    profile(&sys, &wrapped);
    let cfg = config(d, &store, &[]);
    let launch = std::fs::read_to_string(wrapped.join(format!("share/applications/{}.desktop", ID))).unwrap();
    let launch = launch.split_once("Exec=").unwrap().1.trim_end().to_string();
    let unsandboxed = format!("env A=1 {}/bin/app", orig.display());
    let own_env = format!("{}/env A=1 app", d.display());
    for (exec, sandboxed) in [
        ("env GDK_BACKEND=x11 app %U", true),
        ("/usr/bin/env A=1 B=2 app %U", true),
        ("env app", true),
        (&format!("env A=1 {}", launch), true),
        (&unsandboxed, false),
        // another PATH may find another program
        ("env PATH=/opt/bin app", false),
        ("env A=1", false),
        // code of its own: a program that is only called env, and variables
        // that load something
        (&own_env, false),
        ("env LD_PRELOAD=/tmp/x.so app", false),
        ("env A=1 BASH_ENV=/tmp/x app", false),
        ("/run/current-system/sw/bin/env A=1 app", true),
        ("A=1 app", false),
    ] {
        write(
            &d.join(format!("home/.local/share/applications/{}.desktop", ID)),
            &format!("[Desktop Entry]\nType=Application\nName=App\nExec={}\n", exec),
            0o644,
        );
        let (code, out, err) = check(d, &cfg, &[&sys.join("bin")], &[&sys.join("share")]);
        assert_eq!(
            code,
            i32::from(!sandboxed),
            "{}\nstdout: {}\nstderr: {}",
            exec,
            out,
            err
        );
    }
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

/// Copies that look like launch scripts but are not flatnix's: a
/// flatnix-run outside the store, a script without `#!`, a flag other
/// than `--profile`. Each comes first and is reported.
#[test]
fn lookalike_launch_scripts_are_not_sandboxed() {
    let t = tmp("lookalike");
    let d = &t.0;
    let (store, wrapped, orig) = store(d);
    let sys = d.join("sw");
    profile(&sys, &wrapped);
    let prof = wrapped.join(format!("share/flatnix/{}.profile.json", ID));
    let fake = d.join("home/.local/opt/bin/flatnix-run");
    write(&fake, "#!/bin/sh\nexec \"$@\"\n", 0o755);
    let real = store.join("00000000000000000000000000000001-flatnix-run-0.1/bin/flatnix-run");
    let app = orig.join("bin/app");
    let cfg = config(d, &store, &[]);
    for (what, script) in [
        (
            "flatnix-run outside the store",
            format!(
                "#!/bin/sh\nexec {} --profile {} -- {} \"$@\"\n",
                fake.display(),
                prof.display(),
                app.display()
            ),
        ),
        (
            "no #! line",
            format!(
                "exec {} --profile {} -- {} \"$@\"\n",
                real.display(),
                prof.display(),
                app.display()
            ),
        ),
        (
            "no --profile",
            format!(
                "#!/bin/sh\nexec {} --prefix {} -- {} \"$@\"\n",
                real.display(),
                prof.display(),
                app.display()
            ),
        ),
    ] {
        let bin = d.join("home/.local/bin");
        let _ = std::fs::remove_dir_all(&bin);
        write(&bin.join("app"), &script, 0o755);
        let (code, out, err) = check(d, &cfg, &[&bin, &sys.join("bin")], &[&sys.join("share")]);
        assert_eq!(code, 1, "{}: stdout: {}\nstderr: {}", what, out, err);
        assert!(
            out.lines()
                .any(|l| l.starts_with("program app: ") && l.contains(&bin.display().to_string())),
            "{}: not reported:\n{}",
            what,
            out
        );
    }
}

/// A hidden desktop entry or one that is not an application starts
/// nothing: it is not a copy that wins, whatever its Exec says.
#[test]
fn hidden_and_non_application_entries_are_not_reported() {
    let t = tmp("hidden");
    let d = &t.0;
    let (store, wrapped, orig) = store(d);
    let sys = d.join("sw");
    profile(&sys, &wrapped);
    let cfg = config(d, &store, &[]);
    for extra in ["Hidden=true\n", "Type=Link\nURL=https://example.org\n"] {
        let typ = if extra.starts_with("Type=") {
            ""
        } else {
            "Type=Application\n"
        };
        write(
            &d.join(format!("home/.local/share/applications/{}.desktop", ID)),
            &format!(
                "[Desktop Entry]\n{}Name=App\nExec={}/bin/app %U\n{}",
                typ,
                orig.display(),
                extra
            ),
            0o644,
        );
        let (code, out, err) = check(d, &cfg, &[&sys.join("bin")], &[&sys.join("share")]);
        assert_eq!(code, 0, "{}: stdout: {}\nstderr: {}", extra, out, err);
    }
}

/// A sandboxed app found only through its profile in a `flatnix`
/// directory of XDG_DATA_DIRS (no app index, its program not on PATH).
#[test]
fn a_profile_in_the_data_dirs_names_the_sandboxed_app() {
    let t = tmp("profile-dir");
    let d = &t.0;
    let (store, wrapped, orig) = store(d);
    let user = d.join("nix-profile");
    profile(&user, &orig);
    let sys = d.join("sw");
    let rel = format!("share/flatnix/{}.profile.json", ID);
    link(&wrapped.join(&rel), &sys.join(&rel));
    let cfg = config(d, &store, &[]);
    let (code, out, err) = check(
        d,
        &cfg,
        &[&user.join("bin")],
        &[&user.join("share"), &sys.join("share")],
    );
    assert_eq!(code, 1, "stdout: {}\nstderr: {}", out, err);
    assert!(out.lines().any(|l| l.starts_with("program app: ")), "{}", out);
}

/// The session bus finds a service by its `Name=`, not by its file name:
/// an unsandboxed service under another file name that comes first wins.
#[test]
fn a_dbus_service_is_matched_by_its_name() {
    let t = tmp("dbus-name");
    let d = &t.0;
    let (store, wrapped, orig) = store(d);
    let sys = d.join("sw");
    profile(&sys, &wrapped);
    write(
        &d.join("home/.local/share/dbus-1/services/other-file-name.service"),
        &format!(
            "[D-BUS Service]\nName={}\nExec={}/bin/app --gapplication-service\n",
            ID,
            orig.display()
        ),
        0o644,
    );
    let cfg = config(d, &store, &[]);
    let (code, out, err) = check(d, &cfg, &[&sys.join("bin")], &[&sys.join("share")]);
    assert_eq!(code, 1, "stdout: {}\nstderr: {}", out, err);
    assert!(
        out.lines()
            .any(|l| l.starts_with(&format!("D-Bus service {}: ", ID)) && l.contains("other-file-name.service")),
        "{}",
        out
    );
}

/// An `Exec` that names a FIFO is not opened for reading: `check` would
/// block on it.
#[test]
fn an_exec_naming_a_fifo_does_not_block() {
    let t = tmp("fifo");
    let d = &t.0;
    let (store, wrapped, _orig) = store(d);
    let sys = d.join("sw");
    profile(&sys, &wrapped);
    let fifo = d.join("home/fifo");
    std::fs::create_dir_all(fifo.parent().unwrap()).unwrap();
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
    write(
        &d.join(format!("home/.local/share/applications/{}.desktop", ID)),
        &format!(
            "[Desktop Entry]\nType=Application\nName=App\nExec={} %U\n",
            fifo.display()
        ),
        0o644,
    );
    let cfg = config(d, &store, &[]);
    let mut child = Command::new(BIN)
        .arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .arg("check")
        .env_clear()
        .env("HOME", d.join("home"))
        .env("XDG_DATA_HOME", d.join("home/.local/share"))
        .env("PATH", sys.join("bin"))
        .env("XDG_DATA_DIRS", sys.join("share"))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if start.elapsed() > std::time::Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("flatnix check blocks on a FIFO named by Exec");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    // the entry comes first and does not start through flatnix-run
    assert_eq!(status.code(), Some(1));
}
