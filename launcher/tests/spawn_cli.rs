// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix-spawn as a program (docs/spawn.md 4.1, 10.1): the pass-through
// for non-flatnix callers is byte-identical (argv, environment, fds), and
// calls that carry only one flatnix marker, or that name an instance that
// does not exist, are refused with 125 without running anything.

use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

mod common;

const BIN: &str = env!("CARGO_BIN_EXE_flatnix-spawn");

/// Tests run in parallel threads. A thread that forks while another thread
/// still holds a stub open for writing leaks that write fd into its child
/// until the child execs, and an exec of the stub meanwhile fails with
/// ETXTBSY. Writing a stub takes this lock exclusively; running a command
/// (fork and exec) takes it shared.
static FORK: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn forking<T>(f: impl FnOnce() -> T) -> T {
    let _g = FORK.read().unwrap_or_else(|e| e.into_inner());
    f()
}

struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("flatnix-spawn-cli-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

/// A recording stub: writes its argv (one per line), its environment and
/// the fds it holds into $dir, and a marker file.
fn stub(d: &std::path::Path) -> String {
    let p = d.join("flatpak");
    let _g = FORK.write().unwrap_or_else(|e| e.into_inner());
    let mut f = std::fs::File::create(&p).unwrap();
    writeln!(
        f,
        "#!/bin/sh\nfor a in \"$0\" \"$@\"; do printf '%s\\n' \"$a\"; done > {d}/argv\nexport -p > {d}/env\nfor x in /proc/self/fd/*; do echo \"${{x##*/}}\"; done > {d}/fds\n: > {d}/ran\n",
        d = d.display()
    )
    .unwrap();
    drop(f);
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p.to_str().unwrap().to_string()
}

fn config(d: &std::path::Path, real: Option<&str>) -> String {
    let p = d.join("config.json");
    let real = real.map(|r| format!("\"{}\"", r)).unwrap_or_else(|| "null".into());
    std::fs::write(
        &p,
        format!(r#"{{"schemaVersion":1,"realFlatpak":{},"maxInstances":4}}"#, real),
    )
    .unwrap();
    p.to_str().unwrap().to_string()
}

fn have_sh() -> bool {
    std::path::Path::new("/bin/sh").exists()
}

#[test]
fn pass_through_is_unchanged() {
    if !have_sh() {
        common::skip("no /bin/sh");
        return;
    }
    let d = tmp("pt");
    let real = stub(&d.0);
    let cfg = config(&d.0, Some(&real));
    // An extra inherited fd (what the portal's fd map leaves open).
    let extra = std::fs::File::open("/dev/null").unwrap();
    let raw = extra.as_raw_fd();
    // SAFETY: clear CLOEXEC so the child inherits it.
    unsafe {
        let fl = libc::fcntl(raw, libc::F_GETFD);
        libc::fcntl(raw, libc::F_SETFD, fl & !libc::FD_CLOEXEC);
    }
    let args = [
        "run",
        "--sandbox",
        "--env-fd=9",
        "--runtime=org.freedesktop.Platform",
        "--command=--bind=/ /",
        "org.example.Real/x86_64/stable",
        "--runtime=org.flatnix.Platform",
        "$(touch pwned)",
        "@@",
    ];
    let mut out = Command::new(BIN);
    out.arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .args(args)
        .env_clear()
        .env("PATH", "/bin")
        .env("LD_PRELOAD", "")
        .env("WEIRD", "a\tb");
    let out = forking(|| out.status()).unwrap();
    assert!(out.success(), "{:?}", out);
    let argv = std::fs::read_to_string(d.0.join("argv")).unwrap();
    let mut want = vec![real.clone()];
    want.extend(args.iter().map(|s| s.to_string()));
    assert_eq!(argv.lines().collect::<Vec<_>>(), want);
    let env = std::fs::read_to_string(d.0.join("env")).unwrap();
    assert!(env.contains("WEIRD="), "{}", env);
    assert!(env.contains("LD_PRELOAD="), "{}", env);
    assert!(!env.contains("FLATNIX_INSTANCE_ID"), "{}", env);
    let fds = std::fs::read_to_string(d.0.join("fds")).unwrap();
    assert!(
        fds.lines().any(|l| l == raw.to_string()),
        "fd {} not inherited: {}",
        raw,
        fds
    );
    assert!(!d.0.join("pwned").exists());
}

#[test]
fn refusals() {
    let d = tmp("refuse");
    let real = if have_sh() { stub(&d.0) } else { "/nonexistent".into() };
    let cfg = config(&d.0, Some(&real));
    let run = |env_id: Option<&str>, args: &[&str]| {
        let mut c = Command::new(BIN);
        c.arg(format!("--flatnix-config={}", cfg))
            .arg("--")
            .args(args)
            .env_clear();
        c.env("XDG_RUNTIME_DIR", "/nonexistent");
        if let Some(i) = env_id {
            c.env("FLATNIX_INSTANCE_ID", i);
        }
        forking(|| c.output()).unwrap()
    };
    let flatnix = [
        "run",
        "--sandbox",
        "--unshare=network",
        "--runtime=org.flatnix.Platform",
        "org.example.App/x86_64/stable",
    ];
    // only the runtime marker
    let o = run(None, &flatnix);
    assert_eq!(o.status.code(), Some(125), "{:?}", o);
    // only the environment marker (a real Flatpak runtime)
    let o = run(
        Some("42"),
        &[
            "run",
            "--runtime=org.freedesktop.Platform",
            "--unshare=network",
            "org.example.App/x86_64/stable",
        ],
    );
    assert_eq!(o.status.code(), Some(125));
    // both markers, but no such instance: refused, never passed through
    let o = run(Some("42"), &flatnix);
    assert_eq!(o.status.code(), Some(125));
    // both markers, hostile command
    let mut hostile = flatnix.to_vec();
    hostile.insert(1, "--command=--bind=/ /");
    let o = run(Some("42"), &hostile);
    assert_eq!(o.status.code(), Some(125));
    // unknown option
    let mut unknown = flatnix.to_vec();
    unknown.insert(1, "--filesystem=host");
    let o = run(Some("42"), &unknown);
    assert_eq!(o.status.code(), Some(125));
    assert!(
        !d.0.join("ran").exists(),
        "the real flatpak ran for a flatnix-marked call"
    );
    // malformed own command line
    let o = forking(|| Command::new(BIN).args(["--", "run"]).output()).unwrap();
    assert_eq!(o.status.code(), Some(125));
}

#[test]
fn no_real_flatpak_refuses_foreign_callers() {
    let d = tmp("noreal");
    let cfg = config(&d.0, None);
    let o = forking(|| {
        Command::new(BIN)
            .arg(format!("--flatnix-config={}", cfg))
            .args(["--", "run", "--unshare=network", "org.example.Real/x86_64/stable"])
            .env_clear()
            .output()
    })
    .unwrap();
    assert_eq!(o.status.code(), Some(125));
}

#[test]
fn help_and_version() {
    for (arg, want) in [
        ("--help", "usage:\n  flatnix-spawn "),
        ("-h", "usage:\n  flatnix-spawn "),
    ] {
        let o = forking(|| Command::new(BIN).arg(arg).output().unwrap());
        assert_eq!(o.status.code(), Some(0), "{}", arg);
        assert!(String::from_utf8_lossy(&o.stdout).starts_with(want), "{}", arg);
        assert!(o.stderr.is_empty(), "{}", arg);
    }
    let o = forking(|| Command::new(BIN).arg("--version").output().unwrap());
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        format!("flatnix-spawn {}\n", env!("CARGO_PKG_VERSION"))
    );
    // only as the first argument: after `--` it belongs to the request
    let d = tmp("help-late");
    let cfg = config(&d.0, None);
    let o = forking(|| {
        Command::new(BIN)
            .arg(format!("--flatnix-config={}", cfg))
            .args(["--", "run", "--help"])
            .output()
            .unwrap()
    });
    assert!(!String::from_utf8_lossy(&o.stdout).starts_with("usage:"));
}
