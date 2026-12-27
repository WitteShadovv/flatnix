// SPDX-License-Identifier: GPL-3.0-or-later
//
// The `flatpak` shim as a program (docs/architecture.md 6.15): a flatnix
// app id goes to flatnix-run with exactly the indexed profile and the app's
// arguments after `--`; everything else reaches the real flatpak with its
// argv unchanged; refused runs and runs without a real flatpak start
// nothing. The configurations search no directory besides PATH (empty),
// so a flatpak installed on the machine running the tests is never run.

mod common;

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_flatpak-shim");

/// Tests run in parallel threads. A thread that forks while another thread
/// still holds a stub open for writing leaks that write fd into its child
/// until the child execs, and an exec of the stub meanwhile fails with
/// ETXTBSY (as in spawn_cli.rs). Writing a stub takes this lock
/// exclusively; running a command (fork and exec) takes it shared.
static FORK: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// `c.output()` under the shared fork lock.
fn output(c: &mut Command) -> std::process::Output {
    let _g = FORK.read().unwrap_or_else(|e| e.into_inner());
    c.output().unwrap()
}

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
    let _g = FORK.write().unwrap_or_else(|e| e.into_inner());
    let mut f = std::fs::File::create(&p).unwrap();
    writeln!(
        f,
        "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > {d}/{n}.argv\n",
        d = d.display(),
        n = name
    )
    .unwrap();
    drop(f);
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

/// The test's home: HOME, the XDG directories and the Flatpak
/// installations are in the test directory (the one of `cfg`), so no entry
/// or installation of the machine running the tests is read.
fn test_env(c: &mut Command, cfg: &str) {
    let d = Path::new(cfg).parent().unwrap();
    c.env("HOME", d.join("home"))
        .env("XDG_CONFIG_HOME", d.join("home/.config"))
        .env("XDG_DATA_HOME", d.join("home/.local/share"))
        .env("XDG_CONFIG_DIRS", d.join("etc-xdg"))
        .env("FLATPAK_USER_DIR", d.join("home/.local/share/flatpak"))
        .env("FLATPAK_SYSTEM_DIR", d.join("var-lib-flatpak"))
        .env("XDG_RUNTIME_DIR", d);
}

fn shim(cfg: &str, args: &[&str]) -> std::process::Output {
    let mut c = Command::new(BIN);
    test_env(&mut c, cfg);
    c.arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .args(args)
        .env("PATH", "")
        .env_remove("GIO_LAUNCHED_DESKTOP_FILE")
        .env_remove("GIO_LAUNCHED_DESKTOP_FILE_PID");
    output(&mut c)
}

/// Write `body` to `<test home>/<rel>` (a portal-written entry).
fn home_file(cfg: &str, rel: &str, body: &str) -> PathBuf {
    let p = Path::new(cfg).parent().unwrap().join("home").join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, body).unwrap();
    p
}

/// The shim as GLib launches a desktop entry: GIO_LAUNCHED_DESKTOP_FILE,
/// and GIO_LAUNCHED_DESKTOP_FILE_PID = the shim's pid (`same_pid`) or an
/// ancestor's (a descendant of the launched process, e.g. a terminal's).
fn shim_from_entry(cfg: &str, entry: &Path, same_pid: bool, args: &[&str]) -> std::process::Output {
    let pid = if same_pid { "$$" } else { "1" };
    let mut c = Command::new("/bin/sh");
    test_env(&mut c, cfg);
    c.arg("-c")
        .arg(format!("GIO_LAUNCHED_DESKTOP_FILE_PID={} exec \"$0\" \"$@\"", pid))
        .arg(BIN)
        .arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .args(args)
        .env("PATH", "")
        .env("GIO_LAUNCHED_DESKTOP_FILE", entry);
    output(&mut c)
}

fn lines(p: &Path) -> Option<Vec<String>> {
    std::fs::read_to_string(p)
        .ok()
        .map(|s| s.lines().map(str::to_string).collect())
}

/// Whether /bin/sh exists; reports the skip (common::skip) when not.
fn have_sh() -> bool {
    let ok = Path::new("/bin/sh").exists();
    if !ok {
        common::skip("no /bin/sh");
    }
    ok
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
        &[
            "run",
            "--user",
            "--command=app",
            "org.example.App",
            "--profile=/other",
            "@@",
            "x",
        ],
    );
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(
        lines(&d.0.join("flatnix-run.argv")).unwrap(),
        ["--profile", &prof, "--", "app", "--profile=/other", "@@", "x"]
    );
    assert!(lines(&d.0.join("flatpak.argv")).is_none(), "the real flatpak ran");
    let _ = std::fs::remove_file(d.0.join("flatnix-run.argv"));
    let o = shim(&cfg, &["run", "org.example.App", "a"]);
    assert!(o.status.success(), "{:?}", o);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_some());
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
        // --file-forwarding, which no portal writes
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
    let o = output(
        Command::new(BIN)
            .arg(format!("--flatnix-config={}", cfg))
            .args(["--", "ps", "--columns=instance,application"])
            .env("PATH", "")
            .env("XDG_RUNTIME_DIR", &d.0),
    );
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
        let o = output(Command::new(BIN).args(args));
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
    // started from a DynamicLauncher entry of another app, the request
    // names org.example.App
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
    // GLib's variables bind in a descendant of the launched process too
    // (an entry with Terminal=true: the terminal runs the line in a child)
    let o = shim_from_entry(&cfg, &other, false, &args);
    assert_eq!(o.status.code(), Some(125), "{:?}", o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("org.other.App"), "{:?}", o);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_none());
    // ... while an inherited entry that names no app (a terminal's own)
    // binds nothing: the line must then be one the portals wrote for the
    // app, or not have their form
    let term = d.0.join("terminal.desktop");
    std::fs::write(&term, "[Desktop Entry]\nName=t\nExec=xterm\n").unwrap();
    let o = shim_from_entry(&cfg, &term, false, &args);
    assert_eq!(o.status.code(), Some(125), "{:?}", o);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_none());
    let user_args = ["run", "--user", "--command=x", "org.example.App", "a", "org.other.App"];
    let o = shim_from_entry(&cfg, &term, false, &user_args);
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(
        lines(&d.0.join("flatnix-run.argv")).unwrap(),
        ["--profile", &prof, "--", "x", "a", "org.other.App"]
    );
    // the app's own entry runs it; a missing entry refuses the line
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

#[test]
fn the_launching_entry_binds_every_invocation() {
    if !have_sh() {
        return;
    }
    // org.example.App's autostart entry; the invocations below name other
    // apps or subcommands
    for (real, mode) in [(true, "dispatch"), (true, "yield"), (false, "dispatch")] {
        let d = tmp(&format!("bind-{}-{}", real, mode));
        let real = real.then(|| stub(&d.0, "flatpak"));
        let (cfg, _) = setup(&d.0, real.as_deref(), mode);
        let own = d.0.join("org.example.App.desktop");
        std::fs::write(
            &own,
            "[Desktop Entry]\nName=a\nX-XDP-Autostart=org.example.App\nX-Flatpak=org.example.App\n",
        )
        .unwrap();
        for args in [
            // a non-flatnix app id: the real flatpak would run a shell in it
            &[
                "run",
                "--command=sh",
                "--filesystem=host",
                "org.other.App",
                "-c",
                "x",
                "org.example.App",
            ][..],
            &[
                "run",
                "--command=sh",
                "--file-forwarding",
                "org.other.App",
                "@@",
                "/etc/shadow",
                "@@",
                "org.example.App",
            ],
            // what the shim leaves to the real flatpak as not a run
            &[
                "run",
                "--command=sh",
                "org.other.App/x86_64/stable/x",
                "org.example.App",
            ],
            &["install", "--user", "x", "org.example.App"],
            &["ps"],
            &["kill", "org.example.App"],
        ] {
            for same_pid in [true, false] {
                let o = shim_from_entry(&cfg, &own, same_pid, args);
                assert_eq!(o.status.code(), Some(125), "{} {:?}: {:?}", mode, args, o);
                assert!(
                    String::from_utf8_lossy(&o.stderr).contains("org.example.App"),
                    "{:?}",
                    o
                );
                assert!(lines(&d.0.join("flatpak.argv")).is_none(), "{} {:?}", mode, args);
                assert!(lines(&d.0.join("flatnix-run.argv")).is_none(), "{} {:?}", mode, args);
            }
        }
        // the app's own line still runs (in yield mode: by the real flatpak)
        let o = shim_from_entry(&cfg, &own, false, &["run", "--command=x", "org.example.App", "a"]);
        assert!(o.status.success(), "{} {:?}", mode, o);
        let ran = if mode == "yield" {
            "flatpak.argv"
        } else {
            "flatnix-run.argv"
        };
        assert!(lines(&d.0.join(ran)).is_some(), "{}", mode);
        // an entry naming two apps is refused
        let two = d.0.join("two.desktop");
        std::fs::write(
            &two,
            "[Desktop Entry]\nX-XDP-Autostart=org.example.App\nX-Flatpak=org.other.App\n",
        )
        .unwrap();
        let o = shim_from_entry(&cfg, &two, true, &["run", "org.example.App"]);
        assert_eq!(o.status.code(), Some(125), "{:?}", o);
    }
}

#[test]
fn a_removed_launching_entry_leaves_other_commands() {
    if !have_sh() {
        return;
    }
    // a terminal's entry was removed while the terminal is open
    for mode in ["dispatch", "yield"] {
        let d = tmp(&format!("removed-{}", mode));
        let real = stub(&d.0, "flatpak");
        let (cfg, _) = setup(&d.0, Some(&real), mode);
        let gone = d.0.join("terminal.desktop");
        for args in [&["list"][..], &["update", "-y"], &["run", "org.other.App"]] {
            let o = shim_from_entry(&cfg, &gone, false, args);
            assert!(o.status.success(), "{} {:?}: {:?}", mode, args, o);
            assert_eq!(lines(&d.0.join("flatpak.argv")).unwrap(), args);
            let _ = std::fs::remove_file(d.0.join("flatpak.argv"));
        }
        // a line of the portals' form is still refused
        let o = shim_from_entry(&cfg, &gone, false, &["run", "--command=x", "org.other.App"]);
        assert_eq!(o.status.code(), Some(125), "{:?}", o);
        assert!(lines(&d.0.join("flatpak.argv")).is_none());
    }
}

/// A real flatpak that is bash (from PATH; /bin/sh may be a multi-call
/// binary that dispatches on argv[0]): `flatpak -c <script>` runs the
/// script with $0 = the argv[0] it was given.
fn sh_as_real_flatpak(d: &Path) -> Option<String> {
    let bash = std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|p| Path::new(p).join("bash"))
        .find(|p| p.is_file())?;
    let link = d.join("flatpak");
    std::os::unix::fs::symlink(std::fs::canonicalize(bash).ok()?, &link).ok()?;
    Some(link.to_str()?.to_string())
}

#[test]
fn pass_through_keeps_argv0_and_sigpipe() {
    if !have_sh() {
        return;
    }
    let d = tmp("fidelity");
    let Some(real) = sh_as_real_flatpak(&d.0) else {
        common::skip("no bash on PATH to stand in for the real flatpak");
        return;
    };
    let (cfg, _) = setup(&d.0, Some(&real), "dispatch");
    let out = d.0.join("out");
    let script = format!(
        "printf '%s\\n' \"$0\" > {o}; while read -r k v; do [ \"$k\" = SigIgn: ] && echo \"$v\"; done < /proc/$$/status >> {o}; true",
        o = out.display()
    );
    let sigpipe_ignored = |ignore: bool| -> (String, bool) {
        let mut c = Command::new(BIN);
        c.arg(format!("--flatnix-config={}", cfg))
            .args(["--", "-c", &script])
            .env("PATH", "")
            .env_remove("GIO_LAUNCHED_DESKTOP_FILE");
        if ignore {
            use std::os::unix::process::CommandExt;
            // SAFETY: signal(2) is async-signal-safe.
            unsafe {
                c.pre_exec(|| {
                    libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                    Ok(())
                });
            }
        }
        let o = output(&mut c);
        assert!(o.status.success(), "{:?}", o);
        let l = lines(&out).unwrap();
        let mask = u64::from_str_radix(l[1].trim(), 16).unwrap();
        (l[0].clone(), mask & (1 << (libc::SIGPIPE - 1)) != 0)
    };
    // a caller's SIG_IGN reaches the real flatpak, and so does SIG_DFL
    assert_eq!(sigpipe_ignored(true), ("flatpak".to_string(), true));
    assert_eq!(sigpipe_ignored(false), ("flatpak".to_string(), false));
}

/// A launcher that gives no signal (no GIO_LAUNCHED_DESKTOP_FILE, no
/// autostart unit) runs what it made of an app's portal-written line.
/// (Quickshell's parser, rofi's launch from a key file, dex): only the line
/// of an entry the portals wrote for the requested app runs.
#[test]
fn launchers_without_a_signal() {
    if !have_sh() {
        return;
    }
    for (with_real, mode) in [(true, "dispatch"), (true, "yield"), (false, "dispatch")] {
        let d = tmp(&format!("nosignal-{}-{}", with_real, mode));
        let real = with_real.then(|| stub(&d.0, "flatpak"));
        let (cfg, prof) = setup(&d.0, real.as_deref(), mode);
        let entry = |app: &str, exec: &str| {
            format!(
                "[Desktop Entry]\nType=Application\nName=x\nExec={}\nX-Flatpak={}\n",
                exec, app
            )
        };
        let dl = ".local/share/xdg-desktop-portal/applications";
        // the target app's own launcher; the caller's, as the portal wrote them
        home_file(
            &cfg,
            &format!("{}/org.example.App.web.desktop", dl),
            &entry(
                "org.example.App",
                "flatpak run --command=app 'org.example.App' --app=https://example.org/ '%u'",
            ),
        );
        home_file(
            &cfg,
            &format!("{}/org.example.Caller.qs.desktop", dl),
            &entry(
                "org.example.Caller",
                r#"flatpak run --command='sh" org.example.App -c "echo done' 'org.example.Caller' arg"#,
            ),
        );
        home_file(
            &cfg,
            ".config/autostart/org.example.Caller.desktop",
            &format!(
                "{}X-XDP-Autostart=org.example.Caller\n",
                entry(
                    "org.example.Caller",
                    "flatpak run --command=sh --filesystem=host org.flathub.Other -c id org.example.Caller"
                )
            ),
        );
        for args in [
            // Quickshell
            &[
                "run",
                "--command=sh",
                "org.example.App",
                "-c",
                "echo done",
                "org.example.Caller",
                "arg",
            ][..],
            // rofi
            &[
                "run",
                "--command=sh",
                "org.example.App",
                "-c",
                "done",
                "org.example.Caller",
            ],
            // dex, and the same through the real flatpak
            &[
                "run",
                "--command=sh",
                "--filesystem=host",
                "org.flathub.Other",
                "-c",
                "id",
                "org.example.Caller",
            ],
            // the target app's own launcher with other words
            &[
                "run",
                "--command=app",
                "org.example.App",
                "--app=https://other.example/",
                "",
            ],
            &[
                "run",
                "--command=app",
                "org.example.App",
                "--app=https://example.org/",
                "--remote-debugging-port=1",
            ],
        ] {
            let o = shim(&cfg, args);
            assert_eq!(o.status.code(), Some(125), "{} {:?}: {:?}", mode, args, o);
            assert!(String::from_utf8_lossy(&o.stderr).contains("Refused"), "{:?}", o);
            assert!(lines(&d.0.join("flatpak.argv")).is_none(), "{} {:?}", mode, args);
            assert!(lines(&d.0.join("flatnix-run.argv")).is_none(), "{} {:?}", mode, args);
        }
        // the target app's launcher as launchers make of it
        for tail in [&[""][..], &["%u"], &[]] {
            let mut args = vec!["run", "--command=app", "org.example.App", "--app=https://example.org/"];
            args.extend_from_slice(tail);
            let o = shim(&cfg, &args);
            assert!(o.status.success(), "{} {:?}: {:?}", mode, args, o);
            if mode == "yield" {
                assert_eq!(lines(&d.0.join("flatpak.argv")).unwrap()[..2], ["run", "--command=app"]);
            } else {
                let mut want = vec!["--profile", prof.as_str(), "--", "app", "--app=https://example.org/"];
                want.extend_from_slice(tail);
                assert_eq!(lines(&d.0.join("flatnix-run.argv")).unwrap(), want, "{:?}", args);
            }
            let _ = std::fs::remove_file(d.0.join("flatnix-run.argv"));
            let _ = std::fs::remove_file(d.0.join("flatpak.argv"));
        }
    }
}

/// xdg-desktop-portal keeps an app's own lines in a DynamicLauncher entry
/// and adds `X-Flatpak` at the end or in place. GLib strips only ASCII
/// blanks: `\u{a0}[x]=1` is a key, not a group that would hide X-Flatpak,
/// and `X-Flatpak\u{a0}` is not X-Flatpak.
#[test]
fn unicode_spaces_in_a_launching_entry() {
    if !have_sh() {
        return;
    }
    let d = tmp("nbsp");
    let real = stub(&d.0, "flatpak");
    let (cfg, _) = setup(&d.0, Some(&real), "dispatch");
    let exec = "Exec=flatpak run --command='%c' 'org.example.Caller'";
    for (n, body) in [
        (
            "hide",
            format!(
                "[Desktop Entry]\nName=x\n\u{a0}[x]=1\n{}\nX-Flatpak=org.example.Caller\n",
                exec
            ),
        ),
        (
            "hide3000",
            format!(
                "[Desktop Entry]\nName=x\n\u{3000}[x]=1\n{}\nX-Flatpak=org.example.Caller\n",
                exec
            ),
        ),
        (
            "forge",
            format!(
                "[Desktop Entry]\nName=x\nX-Flatpak=org.example.Caller\nX-Flatpak\u{a0}=org.example.App\n{}\n",
                exec
            ),
        ),
        (
            "forge85",
            format!(
                "[Desktop Entry]\nName=x\nX-Flatpak=org.example.Caller\nX-Flatpak\u{85}=org.flathub.Other\n{}\n",
                exec
            ),
        ),
    ] {
        let e = home_file(
            &cfg,
            &format!(
                ".local/share/xdg-desktop-portal/applications/org.example.Caller.{}.desktop",
                n
            ),
            &body,
        );
        for args in [
            &["run", "--command=x", "org.example.App", "--other", "org.example.Caller"][..],
            &[
                "run",
                "--command=sh",
                "--filesystem=host",
                "org.flathub.Other",
                "-c",
                "id",
                "org.example.Caller",
            ],
        ] {
            let o = shim_from_entry(&cfg, &e, true, args);
            assert_eq!(o.status.code(), Some(125), "{} {:?}: {:?}", n, args, o);
            assert!(lines(&d.0.join("flatnix-run.argv")).is_none(), "{}", n);
            assert!(lines(&d.0.join("flatpak.argv")).is_none(), "{}", n);
        }
    }
}

/// A real Flatpak of the same app id: `flatpak run <id>` (its exported
/// entries, exports/bin) is that one; flatnix's own entries call
/// flatnix-run directly.
#[test]
fn an_installed_flatpak_of_the_same_id_is_run_by_the_real_flatpak() {
    if !have_sh() {
        return;
    }
    let d = tmp("sameid");
    let real = stub(&d.0, "flatpak");
    let (cfg, _) = setup(&d.0, Some(&real), "dispatch");
    std::fs::create_dir_all(d.0.join("var-lib-flatpak/app/org.example.App")).unwrap();
    let args = [
        "run",
        "--branch=stable",
        "--arch=x86_64",
        "--command=app",
        "--file-forwarding",
        "org.example.App",
        "@@",
        "/tmp/a.txt",
        "@@",
    ];
    let o = shim(&cfg, &args);
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(lines(&d.0.join("flatpak.argv")).unwrap(), args);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_none());
    // without a real flatpak to run it, the flatnix app
    let d = tmp("sameid-noreal");
    let (cfg, _) = setup(&d.0, None, "dispatch");
    std::fs::create_dir_all(d.0.join("var-lib-flatpak/app/org.example.App")).unwrap();
    let o = shim(&cfg, &["run", "org.example.App"]);
    assert!(o.status.success(), "{:?}", o);
    assert!(lines(&d.0.join("flatnix-run.argv")).is_some());
}

/// `flatpak info` of a flatnix app is answered by the shim, with the
/// permissions a launch would apply (run/info.rs), whether or not there is
/// a real flatpak; every other `info` reaches the real flatpak. Nothing is
/// started either way.
#[test]
fn info_of_a_flatnix_app_is_answered_here() {
    if !have_sh() {
        return;
    }
    let d = tmp("info");
    let real = stub(&d.0, "flatpak");
    let (cfg, prof) = setup(&d.0, Some(&real), "dispatch");
    let home = d.0.join("home");
    for args in [
        &["info", "--show-permissions", "org.example.App"][..],
        &["info", "-M", "org.example.App"],
        &["--verbose", "info", "--user", "-M", "org.example.App", "stable"],
    ] {
        let o = shim(&cfg, args);
        assert!(o.status.success(), "{:?}: {:?}", args, o);
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.starts_with("[Context]\n"), "{:?}: {}", args, out);
        assert!(out.contains("\nsockets=fallback-x11;wayland;\n"), "{:?}: {}", args, out);
    }
    let app_dir = format!("{}/.var/app/org.example.App", home.display());
    let o = shim(
        &cfg,
        &["info", &format!("--file-access={}", app_dir), "org.example.App"],
    );
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(o.stdout, b"read-write\n");
    // the same answers as flatnix-run's
    for (path, show) in [("/etc/shadow", false), ("/usr/share", true), (app_dir.as_str(), true)] {
        let mut args = vec!["info", "--file-access", path];
        let mut run_args = vec!["--file-access", path, "--profile", &prof];
        if show {
            args.push("-M");
            run_args.push("--show-permissions");
        }
        args.push("org.example.App");
        let o = shim(&cfg, &args);
        let mut c = Command::new(env!("CARGO_BIN_EXE_flatnix-run"));
        test_env(&mut c, &cfg);
        let want = output(c.args(&run_args).env("PATH", ""));
        assert!(o.status.success() && want.status.success(), "{:?} {:?}", o, want);
        assert_eq!(o.stdout, want.stdout, "{}", path);
    }
    let o = shim(&cfg, &["info", "-r", "org.example.App"]);
    assert_eq!(o.stdout, b"app/org.example.App/x86_64/stable\n", "{:?}", o);
    let o = shim(&cfg, &["info", "org.example.App"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("          ID: org.example.App\n"), "{}", out);
    assert!(out.contains(&format!("     Profile: {}\n", prof)), "{}", out);
    // options without a flatnix meaning are refused, not passed on
    let o = shim(&cfg, &["info", "--show-metadata", "org.example.App"]);
    assert_eq!(o.status.code(), Some(1), "{:?}", o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("not supported for flatnix apps"));
    let o = shim(&cfg, &["info", "--arch=aarch64", "-M", "org.example.App"]);
    assert_eq!(o.status.code(), Some(125), "{:?}", o);
    assert!(lines(&d.0.join("flatpak.argv")).is_none(), "the real flatpak ran");
    assert!(lines(&d.0.join("flatnix-run.argv")).is_none(), "flatnix-run ran");
    // other apps, and `info` without an app id, are the real flatpak's
    for args in [
        &["info", "--show-permissions", "org.other.App"][..],
        &["info", "--show-permissions"],
        &["info", "../org.example.App"],
    ] {
        let _ = std::fs::remove_file(d.0.join("flatpak.argv"));
        let o = shim(&cfg, args);
        assert!(o.status.success(), "{:?}: {:?}", args, o);
        let want: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert_eq!(lines(&d.0.join("flatpak.argv")).unwrap(), want, "{:?}", args);
    }
    // an installed Flatpak of the same id: the real flatpak answers
    std::fs::create_dir_all(d.0.join("var-lib-flatpak/app/org.example.App")).unwrap();
    let _ = std::fs::remove_file(d.0.join("flatpak.argv"));
    let o = shim(&cfg, &["info", "-M", "org.example.App"]);
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(
        lines(&d.0.join("flatpak.argv")).unwrap(),
        ["info", "-M", "org.example.App"]
    );
    // without a real flatpak: answered here too
    let d = tmp("info-noreal");
    let (cfg, _) = setup(&d.0, None, "dispatch");
    let o = shim(&cfg, &["info", "--show-permissions", "org.example.App"]);
    assert!(o.status.success(), "{:?}", o);
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("[Context]\n"));
    let o = shim(&cfg, &["info", "org.other.App"]);
    assert_eq!(o.status.code(), Some(127), "{:?}", o);
}

/// Without a real flatpak, `flatpak list` lists the flatnix apps of the
/// index; with one, it is the real flatpak's.
#[test]
fn list_without_a_real_flatpak() {
    if !have_sh() {
        return;
    }
    let d = tmp("list");
    let (cfg, prof) = setup(&d.0, None, "dispatch");
    let o = shim(&cfg, &["list", "--app", "--columns=application"]);
    assert!(o.status.success(), "{:?}", o);
    assert_eq!(o.stdout, b"org.example.App\n");
    let o = shim(&cfg, &["list", "--columns=application,ref,profile"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!("org.example.App\tapp/org.example.App/x86_64/stable\t{}\n", prof)
    );
    let o = shim(&cfg, &["list"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "gnome-text-editor\torg.example.App\t51.0\tstable\tflatnix\n"
    );
    // runtimes: flatnix installs none
    let o = shim(&cfg, &["list", "--runtime"]);
    assert!(o.status.success() && o.stdout.is_empty(), "{:?}", o);
    let o = shim(&cfg, &["list", "--columns=size"]);
    assert_eq!(o.status.code(), Some(1), "{:?}", o);
    // with a real flatpak, it lists its own installations
    let d = tmp("list-real");
    let real = stub(&d.0, "flatpak");
    let (cfg, _) = setup(&d.0, Some(&real), "dispatch");
    let o = shim(&cfg, &["list", "--app"]);
    assert!(o.status.success(), "{:?}", o);
    assert!(o.stdout.is_empty());
    assert_eq!(lines(&d.0.join("flatpak.argv")).unwrap(), ["list", "--app"]);
}

/// Output the shim writes itself to a closed pipe ends it without a panic:
/// by SIGPIPE (the caller's default disposition, as flatpak would end).
#[test]
fn answers_to_a_closed_pipe() {
    use std::os::fd::FromRawFd;
    use std::os::unix::process::ExitStatusExt;
    if !have_sh() {
        return;
    }
    let d = tmp("epipe");
    let (cfg, _) = setup(&d.0, None, "dispatch");
    // a live instance (the test process stands in for its sandbox), so
    // that `ps` has a row to write
    let inst = d.0.join(".flatpak/4242");
    std::fs::create_dir_all(&inst).unwrap();
    std::fs::write(
        inst.join("info"),
        "[Application]\nname=org.example.App\n\n[Instance]\ninstance-id=4242\nflatnix-version=1\n",
    )
    .unwrap();
    std::fs::write(
        inst.join("bwrapinfo.json"),
        format!("{{\"child-pid\": {}}}", std::process::id()),
    )
    .unwrap();
    let o = shim(&cfg, &["ps", "--columns=instance,application"]);
    assert_eq!(o.stdout, b"4242\torg.example.App\n", "{:?}", o);
    for args in [
        &["ps", "--columns=instance,application"][..],
        &["list", "--app", "--columns=application"],
        &["info", "-M", "org.example.App"],
    ] {
        let mut fds = [0; 2];
        // SAFETY: pipe(2) fills two fds, owned below.
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        // SAFETY: fresh fds from pipe2.
        let (r, w) = unsafe { (std::fs::File::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) };
        drop(r);
        let mut c = Command::new(BIN);
        test_env(&mut c, &cfg);
        c.arg(format!("--flatnix-config={}", cfg))
            .arg("--")
            .args(args)
            .env("PATH", "")
            .stdout(w);
        let o = output(&mut c);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!err.contains("panicked"), "{:?}: {}", args, err);
        assert!(
            o.status.signal() == Some(libc::SIGPIPE) || o.status.success(),
            "{:?}: {:?}",
            args,
            o
        );
    }
}

/// `info` of a flatnix app whose Flathub ID is also an installed Flatpak's
/// (no real flatpak to pass it to): the answer says on stderr that the two
/// share the ID's data and permissions; stdout is unchanged. `flatnix info`
/// prints the same (inspect::info).
#[test]
fn info_reports_an_installed_flatpak_of_the_same_id() {
    if !have_sh() {
        return;
    }
    let d = tmp("info-sameid");
    let (cfg, _prof) = setup(&d.0, None, "dispatch");
    let before: Vec<_> = [&["info", "org.example.App"][..], &["info", "-M", "org.example.App"]]
        .iter()
        .map(|a| shim(&cfg, a))
        .collect();
    for o in &before {
        assert!(o.status.success(), "{:?}", o);
        assert!(
            !String::from_utf8_lossy(&o.stderr).contains("Flatpak installed in"),
            "{:?}",
            o
        );
    }
    let inst = d.0.join("home/.local/share/flatpak");
    std::fs::create_dir_all(inst.join("app/org.example.App/current")).unwrap();
    for (args, b) in [&["info", "org.example.App"][..], &["info", "-M", "org.example.App"]]
        .iter()
        .zip(&before)
    {
        let o = shim(&cfg, args);
        assert!(o.status.success(), "{:?}: {:?}", args, o);
        assert_eq!(o.stdout, b.stdout, "{:?}", args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            err.contains(&format!(
                "app ID org.example.App is also the ID of the Flatpak installed in {}",
                inst.display()
            )),
            "{:?}: {}",
            args,
            err
        );
        assert_eq!(err.matches("Flatpak installed in").count(), 1, "{}", err);
    }
}
