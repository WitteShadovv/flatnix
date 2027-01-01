// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix-run as the supervisor of a started sandbox (architecture.md
// 6.12), through real launches whose `tools.bwrap` is a shell script: who
// has the terminal, and which locks are held while bwrap still mounts.
// vm-process checks a part of it with the real bwrap. Everything runs
// against a throwaway HOME and XDG_RUNTIME_DIR, and every launch has a
// session of its own: on a new terminal (`on_tty`) or without one
// (`launch`), never on the terminal of whoever runs the tests.
//
// Needs what run_refusals_cli.rs needs ($FLATNIX_TEST_SECCOMP_FILTERS and
// $FLATNIX_TEST_NSS_WRAPPER).

mod common;

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_flatnix-run");
const EXAMPLE: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
const CLI_EXAMPLE: &str = include_str!("../../docs/examples/org.flatnix.cli.my-agent.profile.json");
const APP: &str = "org.gnome.TextEditor";
/// A PID namespace whose first process is in a process group from outside:
/// getpgrp() is 0 there.
const PID_NS: &str = "unshare --map-current-user --pid --fork --mount-proc --kill-child";
/// Interactive bash runs `$(...)` like this.
const BASH_SUBSTITUTION: &str = "trap '' TSTP TTIN TTOU;";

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
    /// `$XDG_RUNTIME_DIR`. The path of a socket in it must not be long.
    rt: PathBuf,
    /// The program of the profile. The scripts in place of bwrap never run it.
    exe: String,
    /// Its store path.
    store: String,
    filters: String,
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
        let _ = std::fs::remove_dir_all(&self.rt);
    }
}

impl Env {
    fn new(name: &str) -> Option<Env> {
        let filters = common::seccomp_filters("a launch")?;
        common::nss_wrapper("a launch")?;
        // /tmp in the sandbox is a directory of the host, so the launcher would
        // wait for a real bwrap to mount something in it (gate.rs)
        let tmp = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/tmp");
        assert!(!tmp.starts_with("/tmp"), "these tests cannot run in a checkout in /tmp");
        let root = tmp.join(format!("flatnix-supervise-{}-{}", name, std::process::id()));
        let rt = std::env::temp_dir().join(format!("flatnix-rt-{}-{}", name, std::process::id()));
        for d in [&root, &rt] {
            let _ = std::fs::remove_dir_all(d);
        }
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(&rt).unwrap();
        std::fs::set_permissions(&rt, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (root, rt) = (root.canonicalize().unwrap(), rt.canonicalize().unwrap());
        let (store, exe) = store_exe();
        let e = Env {
            root,
            rt,
            exe,
            store,
            filters,
            children: Vec::new(),
        };
        std::fs::write(e.p("closure"), format!("{}\n", e.store)).unwrap();
        let mut v: Value = serde_json::from_str(EXAMPLE).unwrap();
        e.common(&mut v);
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

    /// What every profile gets from this harness.
    fn common(&self, v: &mut Value) {
        v["command"]["default"] = json!([self.exe]);
        v["command"]["binaries"] = json!({ "x": self.exe });
        v["command"]["path"] = json!([format!("{}/bin", self.store)]);
        v["command"]["xdgDataDirs"] = json!([]);
        v["command"]["xdgConfigDirs"] = json!([]);
        v["storeClosure"] = json!(self.p("closure"));
        v["hostClosures"] = json!({ "index": [], "fallback": "none" });
        v["seccomp"]["filtersDir"] = json!(self.filters);
        v["tools"]["bwrap"] = json!(self.p("bwrap"));
        v["tools"]["xdgDbusProxy"] = json!(self.exe);
        v["tools"]["nixStore"] = Value::Null;
        v["tools"]["gpgconf"] = Value::Null;
        v["fhs"]["binSh"] = json!(self.exe);
        v["fhs"]["usrBinEnv"] = json!(self.exe);
    }

    /// Makes `profile.json` that of a cli tool, with a project to start in.
    fn cli(&self) {
        let mut v: Value = serde_json::from_str(CLI_EXAMPLE).unwrap();
        self.common(&mut v);
        v["cli"]["shell"] = json!(self.exe);
        v["options"]["systemdScope"] = json!(false);
        std::fs::write(self.p("profile.json"), v.to_string()).unwrap();
        std::fs::create_dir_all(self.p("home/proj/.git")).unwrap();
    }

    /// Makes the launcher wait until bwrap has mounted everything (gate.rs).
    fn nested_grants(&self) {
        let p = self.p("profile.json");
        let mut v: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        v["permissions"]["context"]["filesystems"] = json!(["~/proj", "~/proj/in"]);
        std::fs::write(&p, v.to_string()).unwrap();
        std::fs::create_dir_all(self.p("home/proj/in")).unwrap();
    }

    /// bwrap and the sandbox's first process: a PID namespace in bwrap's
    /// process group whose first process runs `inside` and then waits. bwrap
    /// tells its PID as for `--info-fd` and goes on with `outside` once `inside`
    /// is done.
    fn sandbox(&self, inside: &str, outside: &str) {
        std::fs::write(self.p("inside"), format!("{}\necho >{}\nwait", inside, self.p("ready"))).unwrap();
        let tell = r#"fd=$(tr '\0' '\n' </proc/self/fd/$2 | grep -xA1 -- --info-fd | tail -n1)
            read first </proc/$!/task/$!/children; echo "{\"child-pid\": $first}" >&$fd"#;
        self.bwrap(&format!(
            "export PATH={}; {} {} {} & while [ ! -e {} ]; do sleep 0.02; done\n{}\n{}",
            std::env::var("PATH").unwrap(),
            PID_NS,
            which("bash"),
            self.p("inside"),
            self.p("ready"),
            tell,
            outside
        ));
    }

    /// Starts the tool of `cli` in its project, with stderr in `err`.
    fn start_tool(&mut self) -> usize {
        let err = std::fs::File::create(self.p("err")).unwrap();
        let c = self
            .launch()
            .current_dir(self.p("home/proj"))
            .stdout(Stdio::null())
            .stderr(err)
            .spawn()
            .unwrap();
        self.children.push(c);
        self.children.len() - 1
    }

    /// The exit code of a child that has to end within `seconds`.
    fn code_within(&mut self, child: usize, seconds: u64) -> Option<i32> {
        let end = Instant::now() + Duration::from_secs(seconds);
        loop {
            if let Some(st) = self.children[child].try_wait().unwrap() {
                return st.code();
            }
            let err = std::fs::read_to_string(self.p("err")).unwrap_or_default();
            assert!(Instant::now() < end, "the launcher still waits: {}", err);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn p(&self, rel: &str) -> String {
        assert!(!rel.starts_with("rt/"), "use `rt`");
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
            .env("XDG_RUNTIME_DIR", &self.rt)
            .env("FLATPAK_USER_DIR", self.p("fp-user"))
            .env("FLATPAK_SYSTEM_DIR", self.p("fp-sys"))
            .stdin(Stdio::null());
        common::passwd_home(&mut c, &self.root, &self.p("home"));
        // A shell starts `cargo test &` with SIGINT and SIGQUIT ignored, and
        // `nohup` ignores SIGHUP. That goes on to every program below: ^C then
        // does nothing, and the launcher takes `app <file` for a background job.
        // SAFETY: async-signal-safe calls only.
        unsafe {
            c.pre_exec(|| {
                for sig in 1..32 {
                    libc::signal(sig, libc::SIG_DFL);
                }
                Ok(())
            });
        }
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

    /// `script` as the leader of a session on a new terminal. `$RUN` starts
    /// the launcher, `$NS $RUN` in a PID namespace.
    fn on_tty(&mut self, script: &str) -> (OwnedFd, libc::pid_t) {
        let (mut m, mut s) = (-1, -1);
        // SAFETY: valid out-parameters, no name, default settings.
        let r = unsafe {
            libc::openpty(
                &mut m,
                &mut s,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(r, 0);
        // SAFETY: both were just opened and are owned here.
        let (m, s) = unsafe { (OwnedFd::from_raw_fd(m), OwnedFd::from_raw_fd(s)) };
        for f in [&m, &s] {
            // SAFETY: plain syscall on our fd.
            unsafe { libc::fcntl(f.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        // not /bin/sh: nss_wrapper is preloaded into it, and a shell of another
        // distribution may have an older glibc than that needs
        let mut c = self.cmd(&which("bash"), &["--posix", "-c", script]);
        c.env("RUN", format!("{} --profile {}", BIN, self.p("profile.json")))
            .env("NS", PID_NS)
            .stdin(s.try_clone().unwrap())
            .stdout(s.try_clone().unwrap())
            .stderr(s);
        // SAFETY: async-signal-safe calls only.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = c.spawn().unwrap();
        let pid = child.id() as libc::pid_t;
        self.children.push(child);
        (m, pid)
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

/// Whether the file has this content.
fn has(p: &str, content: &str) -> bool {
    std::fs::read_to_string(p).is_ok_and(|s| s == content)
}

/// Types `text` on the terminal.
fn type_in(m: &OwnedFd, text: &str) {
    // SAFETY: valid buffer, our fd.
    let n = unsafe { libc::write(m.as_raw_fd(), text.as_ptr().cast(), text.len()) };
    assert_eq!(n, text.len() as isize);
}

/// The CPU time that a process has used, in clock ticks.
fn cpu_ticks(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid)).unwrap();
    let after = stat[stat.rfind(')').unwrap() + 1..].to_string();
    after
        .split_whitespace()
        .skip(11)
        .take(2)
        .map(|n| n.parse::<u64>().unwrap())
        .sum()
}

/// Whether PID_NS works here.
fn pid_namespace() -> bool {
    let mut words = PID_NS.split(' ');
    let ok = Command::new(words.next().unwrap())
        .args(words)
        .arg("true")
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        common::skip("no unprivileged PID namespace");
    }
    ok
}

/// The terminal's foreground process group, asked through its master end.
fn foreground(m: &OwnedFd) -> libc::pid_t {
    let mut p: libc::pid_t = 0;
    // SAFETY: valid out-parameter, our fd.
    assert_eq!(unsafe { libc::ioctl(m.as_raw_fd(), libc::TIOCGPGRP as _, &mut p) }, 0);
    p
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

/// `app`: the sandbox has the terminal from the start.
#[test]
fn the_terminal_goes_to_the_sandbox() {
    let Some(mut e) = Env::new("tty") else { return };
    e.bwrap(&e.wait_go());
    let (m, leader) = e.on_tty("$RUN; read z");
    wait_until("the sandbox did not get the terminal", || {
        exists(&e.p("started")) && foreground(&m) != leader
    });
    std::fs::write(e.p("go"), "").unwrap();
    wait_until("the caller did not get the terminal back", || foreground(&m) == leader);
    type_in(&m, "end\n");
}

/// `app <in >out`: the app has the terminal from the start. It could not ask
/// for it later if it does not stop on SIGTTIN, as a password prompt of
/// openssl.
#[test]
fn an_app_with_a_file_on_stdin_gets_the_terminal() {
    let Some(mut e) = Env::new("file") else { return };
    e.bwrap("trap '' TTIN; read x </dev/tty; read y; echo \"$x $y\"");
    std::fs::write(e.p("in"), "text\n").unwrap();
    let (m, leader) = e.on_tty(&format!("$RUN <{} >{}; read z", e.p("in"), e.p("out")));
    wait_until("the sandbox did not get the terminal", || foreground(&m) != leader);
    type_in(&m, "key\n");
    wait_until("the app got no key", || has(&e.p("out"), "key text\n"));
    wait_until("the caller did not get the terminal back", || foreground(&m) == leader);
    type_in(&m, "end\n");
}

/// `app | pager`: the pager has the terminal while the app runs.
#[test]
fn a_pager_keeps_the_terminal() {
    for (name, stdin) in [("pager", ""), ("pager-file", "<file")] {
        let Some(mut e) = Env::new(name) else { return };
        e.bwrap(&e.wait_go());
        std::fs::write(e.p("home/file"), "").unwrap();
        // the reader asks for the terminal as a pager does
        let script = format!(
            "$RUN {} | {{ read x </dev/tty; echo \"$x\" >{}; cat; }}",
            stdin,
            e.p("read")
        );
        let (m, leader) = e.on_tty(&script);
        wait_until("bwrap did not start", || exists(&e.p("started")));
        assert_eq!(foreground(&m), leader, "the sandbox took the pager's terminal");
        type_in(&m, "key\n");
        wait_until("the pager got no key", || has(&e.p("read"), "key\n"));
    }
}

/// `x=$(app)`, a chooser that reads the terminal itself: it gets the
/// terminal, and the caller has it back afterwards. In interactive bash the
/// launcher starts with the terminal's stop signals ignored.
#[test]
fn a_chooser_in_a_substitution_gets_the_terminal() {
    for (name, ignored) in [("chooser", ""), ("chooser-bash", BASH_SUBSTITUTION)] {
        let Some(mut e) = Env::new(name) else { return };
        e.bwrap("read x </dev/tty; echo \"$x\"");
        let script = format!("{} x=$($RUN); echo \"$x\" >{}; read z", ignored, e.p("read"));
        let (m, leader) = e.on_tty(&script);
        wait_until("the app did not get the terminal", || foreground(&m) != leader);
        type_in(&m, "key\n");
        wait_until("the app got no key", || has(&e.p("read"), "key\n"));
        assert_eq!(foreground(&m), leader, "the caller did not get the terminal back");
        type_in(&m, "end\n");
    }
}

/// `x=$(app | chooser)`: the chooser has the terminal while the app runs.
#[test]
fn a_chooser_after_the_app_keeps_the_terminal() {
    for (name, ignored) in [("after", ""), ("after-bash", BASH_SUBSTITUTION)] {
        let Some(mut e) = Env::new(name) else { return };
        e.bwrap(&format!("echo item; {}", e.wait_go()));
        let script = format!(
            "{} x=$($RUN | {{ read y; read k </dev/tty; echo \"$y $k\" >{}; }}); read z",
            ignored,
            e.p("read")
        );
        let (m, _) = e.on_tty(&script);
        type_in(&m, "key\n");
        wait_until("the chooser got no key", || has(&e.p("read"), "item key\n"));
        std::fs::write(e.p("go"), "").unwrap();
        type_in(&m, "end\n");
    }
}

/// `app1 | app2`, both sandboxed: each gets the terminal when it asks.
#[test]
fn two_sandboxed_apps_share_the_terminal() {
    let Some(mut e) = Env::new("two") else { return };
    // the first asks once the second runs, the second once the first is done
    let wait = |f: &str| format!("while [ ! -e {} ]; do {} 0.02; done", e.p(f), which("sleep"));
    e.bwrap(&format!(
        "if [ -t 0 ]; then {}; read x </dev/tty; echo \"$x\"
         else echo >{}; read y; {}; read x </dev/tty; echo \"$y $x\" >{}; fi",
        wait("second"),
        e.p("second"),
        wait("go"),
        e.p("read")
    ));
    let (m, leader) = e.on_tty("$RUN | $RUN; read z");
    wait_until("the first app did not get the terminal", || foreground(&m) != leader);
    type_in(&m, "one\n");
    wait_until("the first app got no key", || foreground(&m) == leader);
    std::fs::write(e.p("go"), "").unwrap();
    wait_until("the second app did not get the terminal", || foreground(&m) != leader);
    type_in(&m, "two\n");
    wait_until("the second app got no key", || has(&e.p("read"), "one two\n"));
    wait_until("the caller did not get the terminal back", || foreground(&m) == leader);
    type_in(&m, "end\n");
}

/// `app | cat &` and then `fg`: the shell keeps the terminal until then, and
/// the app gets it when it asks.
#[test]
fn a_background_pipeline_gets_the_terminal_after_fg() {
    let Some(mut e) = Env::new("fg") else { return };
    e.bwrap(&format!("{}; read x </dev/tty; echo \"$x\"", e.wait_go()));
    let script = format!("set -m; $RUN | cat >{} & read a; fg; read z", e.p("read"));
    let (m, leader) = e.on_tty(&script);
    wait_until("bwrap did not start", || exists(&e.p("started")));
    assert_eq!(foreground(&m), leader, "a background job took the terminal");
    type_in(&m, "a\n");
    wait_until("fg did not give the job the terminal", || foreground(&m) != leader);
    std::fs::write(e.p("go"), "").unwrap();
    type_in(&m, "key\n");
    wait_until("the app got no key", || has(&e.p("read"), "key\n"));
    wait_until("the shell did not get the terminal back", || foreground(&m) == leader);
    type_in(&m, "end\n");
}

/// `app &` in a script without job control: the script keeps the terminal.
/// Such a shell connects stdin to /dev/null, or to the file if there is one,
/// and ignores SIGINT.
#[test]
fn a_script_keeps_the_terminal_next_to_an_app() {
    for (name, stdin) in [("script", ""), ("script-file", "<file")] {
        let Some(mut e) = Env::new(name) else { return };
        e.bwrap(&e.wait_go());
        std::fs::write(e.p("home/file"), "").unwrap();
        let script = format!(
            "$RUN {} & while [ ! -e {} ]; do {} 0.02; done; read x; echo \"$x\" >{}; read z",
            stdin,
            e.p("started"),
            which("sleep"),
            e.p("read")
        );
        let (m, _) = e.on_tty(&script);
        type_in(&m, "key\n");
        wait_until("the script got no key", || has(&e.p("read"), "key\n"));
        type_in(&m, "end\n");
    }
}

/// An app may catch SIGTTIN, clean up and then stop only itself. It has to be
/// continued after that, also when the cleaning up takes a while.
#[test]
fn an_app_that_stops_itself_is_continued() {
    for (name, seconds) in [("self-stop", "0.005"), ("self-stop-late", "0.4")] {
        let Some(mut e) = Env::new(name) else { return };
        let app = format!(
            "trap 'trap - TTIN; {} {}; kill -TTIN $$' TTIN
            read x </dev/tty || read x </dev/tty
            echo \"$x\"",
            which("sleep"),
            seconds
        );
        std::fs::write(e.p("app"), app).unwrap();
        e.bwrap(&format!("{} {}; {}", which("bash"), e.p("app"), e.wait_go()));
        let (m, leader) = e.on_tty(&format!("$RUN | cat >{}; read z", e.p("read")));
        wait_until("the app did not get the terminal", || foreground(&m) != leader);
        type_in(&m, "key\n");
        wait_until("the app got no key", || has(&e.p("read"), "key\n"));
        std::fs::write(e.p("go"), "").unwrap();
        type_in(&m, "end\n");
    }
}

/// In a PID namespace the launcher cannot see its own process group. In the
/// background it still leaves the terminal alone.
#[test]
fn a_background_app_in_a_pid_namespace_leaves_the_terminal() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("ns-bg") else { return };
    e.bwrap(&e.wait_go());
    let (m, leader) = e.on_tty("set -m; $NS $RUN & read z");
    wait_until("bwrap did not start", || exists(&e.p("started")));
    assert_eq!(foreground(&m), leader, "a background app took the terminal");
    std::fs::write(e.p("go"), "").unwrap();
    type_in(&m, "end\n");
}

/// In the foreground it gets the terminal, at once or when it asks.
#[test]
fn an_app_in_a_pid_namespace_gets_the_terminal() {
    if !pid_namespace() {
        return;
    }
    for (name, reader) in [("ns", ""), ("ns-pipe", "| cat")] {
        let Some(mut e) = Env::new(name) else { return };
        e.bwrap(&format!("read x </dev/tty; echo \"$x\" >{}", e.p("read")));
        let (m, leader) = e.on_tty(&format!("$NS $RUN {}", reader));
        wait_until("the app did not get the terminal", || foreground(&m) != leader);
        type_in(&m, "key\n");
        wait_until("the app got no key", || has(&e.p("read"), "key\n"));
    }
}

/// A signal ends a start whose bwrap does not get done with its mounts.
#[test]
fn a_start_can_be_ended() {
    let Some(mut e) = Env::new("end-start") else { return };
    e.nested_grants();
    e.bwrap(&e.wait_go());
    let c = e.launch().spawn().unwrap();
    let pid = c.id() as libc::pid_t;
    e.children.push(c);
    wait_until("bwrap did not start", || exists(&e.p("started")));
    // SAFETY: the launcher that this test has started.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    assert_eq!(e.code_within(0, 20), None, "not ended by the signal");
}

/// ^Z while the launcher still waits for bwrap to mount everything (gate.rs).
#[test]
fn a_start_can_be_stopped() {
    let Some(mut e) = Env::new("stop-start") else { return };
    e.nested_grants();
    e.bwrap(&e.wait_go());
    let script = format!(
        "set -m; $RUN; echo $? >{}; read a; fg; echo $? >{}; read z",
        e.p("stopped"),
        e.p("code")
    );
    let (m, leader) = e.on_tty(&script);
    wait_until("bwrap did not start", || {
        exists(&e.p("started")) && foreground(&m) != leader
    });
    type_in(&m, "\x1a");
    let stopped = (128 + libc::SIGSTOP).to_string() + "\n";
    wait_until("^Z did not stop the job", || has(&e.p("stopped"), &stopped));
    type_in(&m, "a\n");
    wait_until("fg did not give bwrap the terminal", || foreground(&m) != leader);
    std::fs::write(e.p("go"), "").unwrap();
    wait_until("bwrap did not go on", || has(&e.p("code"), "0\n"));
    type_in(&m, "end\n");
}

/// ^C ends bwrap, also if the app handles it and goes on. ^Z has to give the
/// terminal back after that too.
#[test]
fn an_app_that_handled_ctrl_c_can_be_stopped() {
    if !pid_namespace() {
        return;
    }
    for name in ["stop-app", "stop-tool"] {
        let Some(mut e) = Env::new(name) else { return };
        if name == "stop-tool" {
            e.cli();
        }
        std::fs::create_dir_all(e.p("home/proj")).unwrap();
        let app = format!(
            "trap 'echo >{}' INT; echo >{}; {}",
            e.p("int"),
            e.p("armed"),
            e.wait_go()
        );
        std::fs::write(e.p("app"), app).unwrap();
        // a shell starts background processes with SIGINT ignored
        e.sandbox(
            &format!("env --default-signal=INT bash {} &", e.p("app")),
            // this shell may ignore a ^C while it waits for a command
            &format!("echo >{}; exec sleep 300", e.p("outer")),
        );
        let script = format!(
            "set -m; cd {}; $RUN; echo $? >{}; read a; fg; echo $? >{}; read z",
            e.p("home/proj"),
            e.p("stopped"),
            e.p("code")
        );
        let (m, leader) = e.on_tty(&script);
        wait_until("the app did not start", || {
            exists(&e.p("armed")) && exists(&e.p("outer")) && foreground(&m) != leader
        });
        type_in(&m, "\x03");
        wait_until("the app got no ^C", || exists(&e.p("int")));
        type_in(&m, "\x1a");
        let stopped = (128 + libc::SIGSTOP).to_string() + "\n";
        wait_until("^Z did not stop the job", || has(&e.p("stopped"), &stopped));
        assert_eq!(foreground(&m), leader, "the app still has the terminal");
        type_in(&m, "a\n");
        wait_until("fg did not give the app the terminal", || foreground(&m) != leader);
        std::fs::write(e.p("go"), "").unwrap();
        wait_until("the app did not go on", || has(&e.p("code"), "0\n"));
        type_in(&m, "end\n");
    }
}

/// The same with the output in a pipe. The launcher's job has the terminal
/// there, and the app gets it when it reads from it.
#[test]
fn an_app_in_a_pipe_gets_the_terminal_after_ctrl_c_and_fg() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("stop-pipe") else { return };
    let app = format!(
        "trap 'echo >{}' INT; echo >{}; {}; read x </dev/tty; echo \"$x\" >{}",
        e.p("int"),
        e.p("armed"),
        e.wait_go(),
        e.p("read")
    );
    std::fs::write(e.p("app"), app).unwrap();
    e.sandbox(
        &format!("env --default-signal=INT bash {} &", e.p("app")),
        &format!("echo >{}; exec sleep 300", e.p("outer")),
    );
    let script = format!(
        "set -m; $RUN | (trap '' INT; cat); echo >{}; read a; fg; read z",
        e.p("stopped")
    );
    let (m, leader) = e.on_tty(&script);
    wait_until("the app did not start", || {
        exists(&e.p("armed")) && exists(&e.p("outer")) && foreground(&m) != leader
    });
    type_in(&m, "\x03");
    wait_until("the app got no ^C", || exists(&e.p("int")));
    type_in(&m, "\x1a");
    wait_until("^Z did not stop the job", || exists(&e.p("stopped")));
    type_in(&m, "a\n");
    wait_until("fg did not continue the job", || foreground(&m) != leader);
    std::fs::write(e.p("go"), "").unwrap();
    // time for a wrong stop of the job
    std::thread::sleep(Duration::from_millis(600));
    assert_ne!(foreground(&m), leader, "the job stopped when the app read the terminal");
    type_in(&m, "key\n");
    wait_until("the app got no key", || has(&e.p("read"), "key\n"));
}

/// Without a terminal nobody would continue the launcher: it does not stop
/// with a tool that something else stops and continues.
#[test]
fn a_stopped_tool_without_a_terminal_does_not_stop_the_launcher() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("stop-no-tty") else { return };
    e.cli();
    e.sandbox(
        "bash -c '(sleep 0.6; kill -CONT $$) & kill -STOP $$; exit 7' & tool=$!",
        "kill -INT $BASHPID; sleep 300",
    );
    let inside = std::fs::read_to_string(e.p("inside")).unwrap();
    std::fs::write(e.p("inside"), inside.replace("\nwait", "\nwait $tool; exit $?")).unwrap();
    let c = e.start_tool();
    assert_eq!(e.code_within(c, 20), Some(7));
}

/// A process that a cli tool left behind, in a session of its own, does not
/// keep the terminal: it is asked to exit, and the launcher names it.
#[test]
fn what_a_cli_tool_leaves_running_is_stopped() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left") else { return };
    e.cli();
    let left = format!(
        "trap 'echo bye >{}; exit' TERM; echo >{}; sleep 300 & wait",
        e.p("bye"),
        e.p("armed")
    );
    e.sandbox(
        &format!(
            "setsid bash -c \"{}\" & while [ ! -e {} ]; do sleep 0.02; done",
            left,
            e.p("armed")
        ),
        "exit 7",
    );
    let c = e.start_tool();
    assert_eq!(e.code_within(c, 20), Some(7));
    assert!(has(&e.p("bye"), "bye\n"), "it was not asked to exit");
    let err = std::fs::read_to_string(e.p("err")).unwrap();
    assert!(err.contains("stopping 2 processes") && err.contains("bash"), "{}", err);
}

/// One that is stopped gets the request too.
#[test]
fn a_stopped_leftover_is_asked_to_exit() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-stopped") else { return };
    e.cli();
    let left = format!(
        "trap 'echo bye >{}; exit' TERM; echo \\$\\$ >{}; kill -STOP \\$\\$",
        e.p("bye"),
        e.p("armed")
    );
    e.sandbox(
        &format!(
            "setsid bash -c \"{}\" & until grep -q 'State:.T' /proc/$(cat {} || echo 1)/status; do sleep 0.02; done",
            left,
            e.p("armed")
        ),
        "exit 0",
    );
    let c = e.start_tool();
    assert_eq!(e.code_within(c, 20), Some(0));
    assert!(has(&e.p("bye"), "bye\n"), "it did not get the request");
}

/// Work that a tool finishes in the background, such as the clean-up of a
/// repository, is not cut off.
#[test]
fn a_leftover_that_works_may_finish() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-busy") else { return };
    e.cli();
    let work = format!(
        "e=$((SECONDS + 2)); while [ $SECONDS -lt $e ]; do :; done; echo >{}",
        e.p("done")
    );
    std::fs::write(e.p("work"), work).unwrap();
    e.sandbox(&format!("setsid bash {} &", e.p("work")), "exit 4");
    let c = e.start_tool();
    assert_eq!(e.code_within(c, 20), Some(4));
    assert!(exists(&e.p("done")), "its work was cut off");
    let err = std::fs::read_to_string(e.p("err")).unwrap();
    assert!(!err.contains("stopping"), "{}", err);
}

/// But only for a while, and the caller learns what the launcher waits for.
#[test]
fn a_leftover_that_works_on_and_on_is_stopped() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-endless") else { return };
    e.cli();
    e.sandbox("setsid bash -c 'while :; do :; done' &", "exit 0");
    let c = e.start_tool();
    assert_eq!(e.code_within(c, 20), Some(0));
    let err = std::fs::read_to_string(e.p("err")).unwrap();
    let (wait, stop) = (err.find("waiting for a process"), err.find("stopping a process"));
    assert!(wait.is_some() && wait < stop, "{}", err);
}

/// One that ignores the request is killed.
#[test]
fn a_leftover_that_ignores_sigterm_is_killed() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-deaf") else { return };
    e.cli();
    e.sandbox("trap '' TERM; setsid sleep 300 &", "exit 0");
    let c = e.start_tool();
    assert_eq!(e.code_within(c, 20), Some(0));
}

/// The terminal is the caller's again while the launcher waits, and ^C ends
/// the waiting.
#[test]
fn ctrl_c_ends_the_wait_for_leftovers() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-hurry") else { return };
    e.cli();
    e.sandbox("trap '' TERM INT; setsid sleep 300 &", "exit 6");
    let (m, leader) = e.on_tty(&format!(
        "trap : INT; cd {}; $RUN 2>{}; echo $? >{}; read z",
        e.p("home/proj"),
        e.p("err"),
        e.p("code")
    ));
    wait_until("the leftover was not named", || {
        std::fs::read_to_string(e.p("err")).is_ok_and(|s| s.contains("stopping"))
    });
    assert_eq!(foreground(&m), leader, "the sandbox still has the terminal");
    let start = Instant::now();
    type_in(&m, "\x03");
    wait_until("the launcher still waits", || has(&e.p("code"), "6\n"));
    assert!(start.elapsed() < Duration::from_millis(1500), "^C did not end the wait");
    type_in(&m, "end\n");
}

/// The exit status is the tool's, also if bwrap was killed and the leftover
/// has to be.
#[test]
fn a_killed_leftover_does_not_change_the_exit_status() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-status") else { return };
    e.cli();
    // process 2 is the tool
    e.sandbox(
        "trap 'exit 8' EXIT; trap '' TERM; sleep 0; setsid sleep 300 &",
        "kill -KILL $$",
    );
    let c = e.start_tool();
    assert_eq!(e.code_within(c, 20), Some(8));
}

/// Processes that end by themselves right after the tool are not worth a line.
#[test]
fn a_leftover_that_ends_at_once_is_not_named() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-short") else { return };
    e.cli();
    e.sandbox("setsid sleep 0.05 &", "exit 3");
    let c = e.start_tool();
    assert_eq!(e.code_within(c, 20), Some(3));
    let err = std::fs::read_to_string(e.p("err")).unwrap();
    assert!(!err.contains("left running"), "{}", err);
}

/// A signal can kill bwrap while the tool handles it and goes on. The tool is
/// the namespace's process 2. Only its end starts the clean-up.
#[test]
fn a_tool_that_outlives_bwrap_is_not_stopped() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-alive") else { return };
    e.cli();
    std::fs::write(e.p("tool"), format!("{}; echo >{}", e.wait_go(), e.p("done"))).unwrap();
    e.sandbox(&format!("bash {} & setsid sleep 300 &", e.p("tool")), "kill -KILL $$");
    let c = e.start_tool();
    wait_until("the sandbox did not start", || exists(&e.p("ready")));
    // looking for the tool reads all of /proc, so it must not go on
    let many: Vec<Child> = (0..300)
        .map(|_| Command::new(which("sleep")).arg("30").spawn().unwrap())
        .collect();
    std::thread::sleep(Duration::from_secs(1));
    let before = cpu_ticks(e.children[c].id());
    std::thread::sleep(Duration::from_secs(4));
    let used = cpu_ticks(e.children[c].id()) - before;
    for mut p in many {
        let _ = p.kill();
        let _ = p.wait();
    }
    assert!(e.children[c].try_wait().unwrap().is_none(), "the tool was stopped");
    assert!(used <= 3, "the launcher used {} clock ticks in 4 seconds", used);
    std::fs::write(e.p("go"), "").unwrap();
    e.code_within(c, 20);
    assert!(exists(&e.p("done")), "the tool did not finish");
}

/// The first process of a graphical app may start the real one and exit.
#[test]
fn an_app_may_go_on_after_its_first_process() {
    if !pid_namespace() {
        return;
    }
    let Some(mut e) = Env::new("left-app") else { return };
    std::fs::create_dir_all(e.p("home/proj")).unwrap();
    std::fs::write(e.p("app"), format!("{}; echo >{}", e.wait_go(), e.p("done"))).unwrap();
    e.sandbox(&format!("setsid bash {} &", e.p("app")), "exit 0");
    let c = e.start_tool();
    wait_until("the sandbox did not start", || exists(&e.p("ready")));
    std::thread::sleep(Duration::from_secs(4));
    assert!(e.children[c].try_wait().unwrap().is_none(), "the app was stopped");
    std::fs::write(e.p("go"), "").unwrap();
    assert_eq!(e.code_within(c, 20), Some(0));
    assert!(exists(&e.p("done")), "the app did not finish");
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
    let base = format!("{}/.flatpak", e.rt.display());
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

/// Without flatpak-session-helper `/etc/resolv.conf` is a link into a
/// directory that holds the launcher's copy.
#[test]
fn resolv_conf_is_a_link_to_a_copy() {
    let Some(e) = Env::new("resolv") else { return };
    let args = e.bwrap_args();
    let link = ["--symlink", "/run/host/monitor/resolv.conf", "/etc/resolv.conf"];
    assert!(args.windows(3).any(|w| w == link), "{:?}", args);
    let dir = &args
        .windows(3)
        .find(|w| w[0] == "--ro-bind" && w[2] == "/run/host/monitor")
        .expect("no monitor directory")[1];
    assert!(
        dir.starts_with(&format!("{}/.flatpak/", e.rt.display())) && dir.ends_with("-private/monitor"),
        "{}",
        dir
    );
    assert_eq!(
        std::fs::read(format!("{}/resolv.conf", dir)).ok(),
        std::fs::read("/etc/resolv.conf").ok()
    );
}

/// The hint after a failed start knows which display the sandbox had, and
/// names a setting that gives the app another one.
#[test]
fn the_display_hint_knows_the_display() {
    let Some(e) = Env::new("display-hint") else { return };
    e.bwrap("exit 1");
    let _compositor = std::os::unix::net::UnixListener::bind(e.rt.join("wayland-0")).unwrap();
    let start = |sockets: Value| {
        let mut v: Value = serde_json::from_slice(&std::fs::read(e.p("profile.json")).unwrap()).unwrap();
        v["permissions"]["context"]["shared"] = json!(["network"]);
        v["permissions"]["context"]["sockets"] = sockets;
        v["options"]["waylandSecurityContext"] = json!("off");
        v["match"]["layers"] = json!(["strict"]);
        std::fs::write(e.p("profile.json"), v.to_string()).unwrap();
        let mut c = e.launch();
        c.env("DISPLAY", ":77").env("WAYLAND_DISPLAY", "wayland-0");
        let err = String::from_utf8_lossy(&c.output().unwrap().stderr).into_owned();
        assert!(err.contains("exited with status 1"), "{}", err);
        err
    };
    // it had the X11 display it is granted
    let err = start(json!(["x11"]));
    assert!(!err.contains("no display"), "{}", err);
    // the grant is the app's own: `x11 = "flatpak"` alone changes nothing
    let err = start(json!(["fallback-x11", "wayland"]));
    assert!(err.contains("--nosocket=fallback-x11"), "{}", err);
}

/// The library alone does not install `flatnix-migrate`, so the first start
/// names it only where the user has it.
#[test]
fn the_first_start_names_only_commands_that_exist() {
    let Some(e) = Env::new("first-start") else { return };
    e.bwrap("");
    let bin = e.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let said = || {
        for d in [e.root.join("home/.var"), e.rt.join(".flatnix")] {
            let _ = std::fs::remove_dir_all(d);
        }
        let o = e.launch().env("PATH", &bin).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let err = said();
    assert!(err.contains("live in ~/.var/app/org.gnome.TextEditor"), "{}", err);
    assert!(!err.contains("flatnix-migrate"), "{}", err);
    // the page that says how to copy them by hand
    assert!(
        err.contains("(docs/configuration.md, \"Using the library without the modules\")"),
        "{}",
        err
    );
    std::fs::write(bin.join("flatnix-migrate"), "").unwrap();
    assert!(!said().contains("flatnix-migrate"), "it is not executable");
    std::fs::set_permissions(bin.join("flatnix-migrate"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let err = said();
    assert!(err.contains("`flatnix-migrate org.gnome.TextEditor`"), "{}", err);
}
