// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix-profile-tool and flatnix-permissions-diff as programs: usage,
// --help and --version, and output to a closed pipe or a full disk, which
// must end in an exit status, never in a panic (SIGABRT and a core dump
// under the release profile's panic = "abort").

use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Output, Stdio};

mod common;

const TOOL: &str = env!("CARGO_BIN_EXE_flatnix-profile-tool");
const DIFF: &str = env!("CARGO_BIN_EXE_flatnix-permissions-diff");
const SPAWN: &str = env!("CARGO_BIN_EXE_flatnix-spawn");
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// See run_info_cli.rs: making a closed pipe excludes concurrent forks.
static FORK: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn run(mut c: Command) -> Output {
    let _g = FORK.read().unwrap_or_else(|e| e.into_inner());
    c.env_clear().output().unwrap()
}

fn closed_pipe() -> OwnedFd {
    let _g = FORK.write().unwrap_or_else(|e| e.into_inner());
    let mut fds = [0; 2];
    // SAFETY: pipe2 fills fds.
    assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
    // SAFETY: both fds are fresh and owned here.
    unsafe {
        libc::close(fds[0]);
        OwnedFd::from_raw_fd(fds[1])
    }
}

fn cmd(bin: &str, args: &[&str]) -> Command {
    let mut c = Command::new(bin);
    c.args(args);
    c
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn help_and_version_go_to_stdout() {
    for (bin, name) in [
        (TOOL, "flatnix-profile-tool"),
        (DIFF, "flatnix-permissions-diff"),
        (SPAWN, "flatnix-spawn"),
    ] {
        for h in ["--help", "-h"] {
            let o = run(cmd(bin, &[h]));
            assert_eq!(o.status.code(), Some(0), "{} {}: {}", name, h, err(&o));
            assert!(out(&o).starts_with("usage:\n"), "{} {}: {}", name, h, out(&o));
            assert!(err(&o).is_empty(), "{} {}: {}", name, h, err(&o));
        }
        let o = run(cmd(bin, &["--version"]));
        assert_eq!(o.status.code(), Some(0), "{}", name);
        assert_eq!(out(&o), format!("{} {}\n", name, VERSION));
    }
}

#[test]
fn usage_errors() {
    // the usage text as `--help` prints it, after the message
    for bin in [TOOL, DIFF] {
        let help = out(&run(cmd(bin, &["--help"])));
        let o = run(cmd(bin, &[]));
        assert_eq!((o.status.code(), err(&o)), (Some(2), help.clone()));
        let o = run(cmd(bin, &["--bogus\nusage: x"]));
        assert_eq!(o.status.code(), Some(2));
        let e = err(&o);
        let (msg, usage) = e.split_once('\n').unwrap();
        assert!(msg.contains("--bogus\\nusage: x"), "{}", e);
        assert_eq!(usage, help);
    }
    let o = run(cmd(DIFF, &["a", "b", "c"]));
    assert_eq!(err(&o), out(&run(cmd(DIFF, &["--help"]))));
    let o = run(cmd(TOOL, &["check-profile"]));
    assert_eq!(o.status.code(), Some(2));
    assert!(
        err(&o).starts_with("flatnix-profile-tool: check-profile needs at least one profile.json"),
        "{}",
        err(&o)
    );
    let o = run(cmd(TOOL, &["bogus"]));
    assert_eq!(o.status.code(), Some(2));
    assert!(err(&o).contains("unknown subcommand \"bogus\""), "{}", err(&o));
    // flatnix-spawn: --help only as the first argument; after `--` it is
    // the request's
    let o = run(cmd(SPAWN, &["--flatnix-config=/nonexistent.json", "--", "--help"]));
    assert_eq!(o.status.code(), Some(125));
    assert!(out(&o).is_empty());
    assert!(err(&o).starts_with("flatnix-spawn: "), "{}", err(&o));
}

#[test]
fn closed_or_full_stdout_never_aborts() {
    let cases: [(&str, &[&str]); 6] = [
        (TOOL, &["--help"]),
        (
            TOOL,
            &["parse-finish-args", "--", "--share=network", "--socket=wayland"],
        ),
        (DIFF, &["--help"]),
        (DIFF, &["--version"]),
        (SPAWN, &["--help"]),
        (SPAWN, &["--version"]),
    ];
    for (bin, args) in cases {
        let what = format!("{} {:?}", bin.rsplit('/').next().unwrap(), args);
        let mut c = cmd(bin, args);
        c.stdout(Stdio::from(closed_pipe())).stderr(Stdio::piped());
        let o = run(c);
        assert_eq!(o.status.signal(), None, "{}: {}", what, err(&o));
        assert!(!err(&o).contains("panicked"), "{}: {}", what, err(&o));
        // 128 + SIGPIPE, quietly
        assert_eq!(o.status.code(), Some(141), "{}: {}", what, err(&o));
        assert!(err(&o).is_empty(), "{}: {}", what, err(&o));
        let Ok(full) = std::fs::OpenOptions::new().write(true).open("/dev/full") else {
            continue;
        };
        let mut c = cmd(bin, args);
        c.stdout(Stdio::from(full)).stderr(Stdio::piped());
        let o = run(c);
        assert_eq!(o.status.signal(), None, "{}: {}", what, err(&o));
        assert!(!err(&o).contains("panicked"), "{}: {}", what, err(&o));
        assert_eq!(o.status.code(), Some(1), "{}: {}", what, err(&o));
        assert!(err(&o).contains(": stdout: "), "{}: {}", what, err(&o));
    }
}

/// check-profile: with `options.ioUring = "deny"` the stacked
/// `stacked/no-io-uring.bpf` must exist in `seccomp.filtersDir` as well
/// (docs/security-tradeoffs.md 1.5); with the default it is not needed.
#[test]
fn check_profile_needs_the_stacked_filter_for_io_uring_deny() {
    const EXAMPLE: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
    let dir = std::env::temp_dir().join(format!("flatnix-profile-tool-io-uring-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("profile.json");
    let f = file.to_str().unwrap();
    let check = |io_uring: &str, filters: Option<&str>| -> String {
        let mut v: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
        v["options"]["ioUring"] = serde_json::json!(io_uring);
        if let Some(d) = filters {
            v["seccomp"]["filtersDir"] = serde_json::json!(d);
        }
        std::fs::write(&file, v.to_string()).unwrap();
        let o = run(cmd(TOOL, &["check-profile", f]));
        // the example's store paths do not exist here: never "ok"
        assert_eq!(o.status.code(), Some(1), "{}", err(&o));
        err(&o)
    };
    let v: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    let stacked = format!(
        "seccomp filter {}/stacked/no-io-uring.bpf does not exist",
        v["seccomp"]["filtersDir"].as_str().unwrap()
    );
    let e = check("deny", None);
    assert!(e.contains(&stacked), "{}", e);
    let e = check("allow", None);
    assert!(!e.contains("no-io-uring"), "{}", e);
    // the real filters have it (set by the flake's launcher build)
    if let Some(filters) = common::seccomp_filters("the case with the real filters") {
        let e = check("deny", Some(&filters));
        assert!(!e.contains("no-io-uring") && !e.contains("seccomp filter"), "{}", e);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
