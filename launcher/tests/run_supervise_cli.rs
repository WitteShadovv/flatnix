// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix-run as the supervisor of a started sandbox (architecture.md
// 6.12), through real launches whose `tools.bwrap` is a shell script.
// Everything runs against a throwaway HOME and XDG_RUNTIME_DIR, and every
// launch has a session of its own, never the terminal of whoever runs the
// tests.
//
// Needs what run_refusals_cli.rs needs ($FLATNIX_TEST_SECCOMP_FILTERS and
// $FLATNIX_TEST_NSS_WRAPPER).

mod common;

use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_flatnix-run");
const EXAMPLE: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
const APP: &str = "org.gnome.TextEditor";

/// An executable of the store, found through PATH.
fn store_exe() -> (String, String) {
    let path = std::env::var("PATH").unwrap_or_default();
    for d in path.split(':') {
        for n in ["sh", "bash", "cargo", "rustc"] {
            let Ok(real) = std::fs::canonicalize(format!("{}/{}", d, n)) else {
                continue;
            };
            let real = real.to_str().unwrap().to_string();
            if let Some(rest) = real.strip_prefix("/nix/store/") {
                return (format!("/nix/store/{}", rest.split('/').next().unwrap()), real);
            }
        }
    }
    panic!("no store path with programs in PATH");
}

/// The scripts run without an environment, as bwrap does.
fn which(n: &str) -> String {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':')
        .map(|d| format!("{}/{}", d, n))
        .find(|p| std::path::Path::new(p).is_file())
        .unwrap_or_else(|| panic!("no {} in PATH", n))
}

struct Env {
    root: PathBuf,
    /// The program of the profile. The scripts in place of bwrap never run it.
    exe: String,
    children: Vec<Child>,
}

impl Drop for Env {
    fn drop(&mut self) {
        // ends every script that still waits
        let _ = std::fs::write(self.root.join("go"), "");
        for c in &mut self.children {
            let end = Instant::now() + Duration::from_secs(10);
            while matches!(c.try_wait(), Ok(None)) && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Env {
    fn new(name: &str) -> Option<Env> {
        let filters = common::seccomp_filters("a launch")?;
        common::nss_wrapper("a launch")?;
        let root = std::env::temp_dir().join(format!("flatnix-supervise-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "rt"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::set_permissions(root.join("rt"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = root.canonicalize().unwrap();
        let (store, exe) = store_exe();
        let e = Env {
            root,
            exe: exe.clone(),
            children: Vec::new(),
        };
        std::fs::write(e.p("closure"), format!("{}\n", store)).unwrap();
        let mut v: Value = serde_json::from_str(EXAMPLE).unwrap();
        v["command"]["default"] = json!([exe]);
        v["command"]["binaries"] = json!({ "x": exe });
        v["command"]["path"] = json!([format!("{}/bin", store)]);
        v["command"]["xdgDataDirs"] = json!([]);
        v["command"]["xdgConfigDirs"] = json!([]);
        v["storeClosure"] = json!(e.p("closure"));
        v["hostClosures"] = json!({ "index": [], "fallback": "none" });
        v["seccomp"]["filtersDir"] = json!(filters);
        v["tools"]["bwrap"] = json!(e.p("bwrap"));
        v["tools"]["xdgDbusProxy"] = json!(exe);
        v["tools"]["nixStore"] = Value::Null;
        v["tools"]["gpgconf"] = Value::Null;
        v["fhs"]["binSh"] = json!(exe);
        v["fhs"]["usrBinEnv"] = json!(exe);
        v["permissions"]["context"] = json!({
            "shared": [], "sockets": [], "devices": [], "features": [],
            "filesystems": [], "persistent": []
        });
        v["permissions"]["sessionBus"] = json!({});
        for o in ["hostTheming", "documentPortal", "a11yBus", "systemdScope"] {
            v["options"][o] = json!(false);
        }
        std::fs::write(e.p("profile.json"), v.to_string()).unwrap();
        Some(e)
    }

    fn p(&self, rel: &str) -> String {
        self.root.join(rel).to_str().unwrap().to_string()
    }

    /// The script that stands in for bwrap; it says when it runs. In bash,
    /// whatever /bin/sh is: `read` of busybox polls the terminal first, so the
    /// kernel stops it only once a key is there.
    fn bwrap(&self, body: &str) {
        let p = self.p("bwrap");
        // a new file: the old one may still be executed
        let _ = std::fs::remove_file(&p);
        let script = format!("#!{}\necho >{}\n{}\n", which("bash"), self.p("started"), body);
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// The arguments a launch passes to bwrap.
    fn bwrap_args(&self) -> Vec<String> {
        // bwrap --args <fd> -- ...
        self.bwrap(&format!("{} /proc/self/fd/$2 >{}", which("cat"), self.p("args")));
        let o = self.launch().output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let args = std::fs::read(self.p("args")).unwrap();
        args.split(|b| *b == 0)
            .map(|a| String::from_utf8(a.to_vec()).unwrap())
            .collect()
    }

    /// Shell text that waits until the test (or its end) writes `go`.
    fn wait_go(&self) -> String {
        format!("while [ ! -e {} ]; do {} 0.02; done", self.p("go"), which("sleep"))
    }

    fn cmd(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .current_dir(self.p("home"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.p("home"))
            .env("XDG_RUNTIME_DIR", self.p("rt"))
            .env("FLATPAK_USER_DIR", self.p("fp-user"))
            .env("FLATPAK_SYSTEM_DIR", self.p("fp-sys"))
            .stdin(Stdio::null());
        common::passwd_home(&mut c, &self.root, &self.p("home"));
        c
    }

    /// The launcher in a session without a terminal.
    fn launch(&self) -> Command {
        let mut c = self.cmd(BIN, &["--profile", &self.p("profile.json")]);
        // SAFETY: async-signal-safe call only.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        c
    }
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !f() {
        assert!(Instant::now() < end, "{}", what);
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn exists(p: &str) -> bool {
    std::path::Path::new(p).exists()
}

/// Whether another process holds a lock on `path`.
fn locked(path: &str) -> bool {
    let f = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
    // SAFETY: zeroed flock is valid.
    let mut l: libc::flock = unsafe { std::mem::zeroed() };
    l.l_type = libc::F_WRLCK as i16;
    // SAFETY: valid fd and flock.
    assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_GETLK, &mut l) }, 0);
    l.l_type != libc::F_UNLCK as i16
}

/// While bwrap still mounts (it takes its own locks after that) another
/// launch must not collect the instance, however old it is.
#[test]
fn a_slow_start_keeps_its_instance_directory() {
    let Some(mut e) = Env::new("slow") else { return };
    e.bwrap(&e.wait_go());
    let c = e.launch().stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    e.children.push(c);
    wait_until("bwrap did not start", || exists(&e.p("started")));
    let base = e.p("rt/.flatpak");
    let id = std::fs::read_dir(&base)
        .unwrap()
        .flatten()
        .map(|d| d.file_name().into_string().unwrap())
        .find(|n| n.bytes().all(|b| b.is_ascii_digit()))
        .expect("no instance directory");
    // past the collector's grace period of 3 s
    let old = std::time::SystemTime::now() - Duration::from_secs(60);
    for r in [format!("{}/{}/.ref", base, id), format!("{}/{}/.ref", base, APP)] {
        std::fs::File::options()
            .write(true)
            .open(&r)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    e.bwrap("exit 0");
    let o = e.launch().output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(
        exists(&format!("{}/{}/info", base, id)),
        "the instance directory is gone"
    );
    assert!(
        exists(&format!("{}/{}-private/run-environ", base, id)),
        "the private directory is gone"
    );
    assert!(locked(&format!("{}/{}/.ref", base, id)), "no lock on the instance");
    assert!(
        locked(&format!("{}/{}/.ref", base, APP)),
        "no lock on the app's directory"
    );
}

/// More arguments than bwrap takes: refused with the reason, before bwrap.
#[test]
fn too_many_arguments_are_refused_with_the_reason() {
    let Some(e) = Env::new("args") else { return };
    e.bwrap("exit 0");
    let many = vec!["a"; 9000];
    let o = e.launch().arg("--").arg(&e.exe).args(&many).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && err.contains("bwrap takes at most 9000"),
        "{}",
        err
    );
    assert!(!exists(&e.p("started")), "bwrap was started");
    let o = e.launch().arg("--").arg(&e.exe).args(&many[..8000]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

/// Two levels of a persistent directory without the first one in the real
/// home are bound where the app expects them.
#[test]
fn nested_persist_is_mounted() {
    let Some(e) = Env::new("persist") else { return };
    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(e.p("profile.json")).unwrap()).unwrap();
    v["permissions"]["context"]["persistent"] = json!([".java/.userPrefs"]);
    std::fs::write(e.p("profile.json"), v.to_string()).unwrap();
    let args = e.bwrap_args();
    let dest = e.p("home/.java/.userPrefs");
    assert!(
        args.windows(3).any(|w| w[0] == "--bind-fd" && w[2] == dest),
        "{:?}",
        args
    );
    assert!(!exists(&e.p("home/.java")), "created in the real home");
}
