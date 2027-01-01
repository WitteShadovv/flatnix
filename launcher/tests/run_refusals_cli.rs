// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix-run's refusals as a program, through whole dry-run launches
// (`--print-bwrap-args=json`): the extraBinds rules (architecture.md 6.11),
// the command acceptance rule (profile-schema.md 2), the persist paths of
// override files, what the exports hide (~/.var/cli, ~/.var/app, the
// runtime override directory), the seccomp filter that must exist, and
// the Spawn and DynamicLauncher rules of the session-bus proxy
// (architecture.md 6.7). Everything runs against a throwaway HOME and XDG_RUNTIME_DIR.
//
// A dry run opens the profile's seccomp filter, so these tests need a real
// filters directory in the store: $FLATNIX_TEST_SECCOMP_FILTERS (set by the
// flake's launcher build and by `just unit-launcher`). Without it each test
// prints `SKIPPED <test>: ...` and passes, except under CI or with
// FLATNIX_TEST_REQUIRE_SECCOMP_FILTERS set, where it fails (tests/common);
// with it, a missing fixture is a failure.

mod common;

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_flatnix-run");
const EXAMPLE: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
const CLI_EXAMPLE: &str = include_str!("../../docs/examples/org.flatnix.cli.my-agent.profile.json");
const APP: &str = "org.gnome.TextEditor";

/// Store paths the dry runs use: a filters directory, a store root `a` in
/// the profile's closure with an executable `a_exe`, and another root `b`
/// outside it with an executable `b_exe`.
struct Store {
    filters: String,
    a: String,
    a_exe: String,
    b: String,
    b_exe: String,
}

fn store_root(p: &str) -> Option<String> {
    let rest = p.strip_prefix("/nix/store/")?;
    let first = rest.split('/').next()?;
    (first.len() > 33 && first.as_bytes()[32] == b'-').then(|| format!("/nix/store/{}", first))
}

/// An executable regular file in `<root>/bin`, preferring `sh`.
fn exe_in(root: &str) -> Option<String> {
    let bin = format!("{}/bin", root);
    let mut names: Vec<String> = std::fs::read_dir(&bin)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|n| (n != "sh", n.clone()));
    names.into_iter().map(|n| format!("{}/{}", bin, n)).find(|p| {
        std::fs::metadata(p)
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    })
}

fn store() -> Option<Store> {
    let filters = common::seccomp_filters("a whole dry-run launch")?;
    assert!(
        PathBuf::from(&filters).join("base.bpf").is_file(),
        "{}: no base.bpf",
        filters
    );
    // the store roots of the programs this test can see
    let mut cands: Vec<String> = Vec::new();
    let path = std::env::var("PATH").unwrap_or_default();
    for p in path.split(':') {
        let Ok(real) = std::fs::canonicalize(p) else { continue };
        if let Some(r) = real.to_str().and_then(store_root) {
            if !cands.contains(&r) && r != filters {
                cands.push(r);
            }
        }
    }
    let mut roots: Vec<_> = cands.into_iter().filter_map(|r| exe_in(&r).map(|e| (r, e))).collect();
    // `a_exe` runs scripts (`real_bwrap`)
    roots.sort_by_key(|(_, exe)| !exe.ends_with("/sh"));
    let mut roots = roots.into_iter();
    let (a, a_exe) = roots.next().expect("no store path with programs in PATH");
    let (b, b_exe) = roots.next().expect("no second store path with programs in PATH");
    Some(Store {
        filters,
        a,
        a_exe,
        b,
        b_exe,
    })
}

struct Env {
    root: PathBuf,
    s: Store,
}

impl Drop for Env {
    /// No process of a start outlives its test.
    fn drop(&mut self) {
        let left = || processes_with(self.root.to_str().unwrap());
        let ended = std::thread::panicking() || soon(|| left().is_empty());
        for p in left() {
            // SAFETY: processes of this test.
            unsafe { libc::kill(p, libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(&self.root);
        assert!(ended, "a process of a start is left");
    }
}

impl Env {
    fn new(name: &str) -> Option<Env> {
        let s = store()?;
        // the user database's home is the test's (`cmd`): the runtime
        // override directory the launch masks and reads is below it
        common::nss_wrapper("a whole dry-run launch")?;
        let root = std::env::temp_dir().join(format!("flatnix-refusals-cli-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in [
            "home/.local/share/flatnix/overrides",
            "home/.var/app",
            "home/.var/cli",
            "home/Documents",
            "rt",
            "fp-user/overrides",
            "fp-sys/overrides",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::set_permissions(root.join("rt"), std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = root.canonicalize().unwrap();
        std::fs::write(root.join("closure"), format!("{}\n", s.a)).unwrap();
        let e = Env { root, s };
        e.profile(|_| {});
        Some(e)
    }

    fn p(&self, rel: &str) -> String {
        self.root.join(rel).to_str().unwrap().to_string()
    }

    fn home(&self) -> String {
        self.p("home")
    }

    fn rt(&self) -> String {
        self.p("rt")
    }

    /// The fields every dry-run profile shares: the store paths of this
    /// machine, nothing from the host's session.
    fn common(&self, v: &mut Value) {
        let s = &self.s;
        v["command"]["default"] = json!([s.a_exe]);
        v["command"]["path"] = json!([format!("{}/bin", s.a)]);
        v["command"]["xdgDataDirs"] = json!([]);
        v["command"]["xdgConfigDirs"] = json!([]);
        v["storeClosure"] = json!(self.p("closure"));
        v["hostClosures"] = json!({ "index": [], "fallback": "none" });
        v["seccomp"]["filtersDir"] = json!(s.filters);
        v["tools"]["bwrap"] = json!(s.a_exe);
        v["tools"]["xdgDbusProxy"] = json!(s.a_exe);
        v["tools"]["nixStore"] = Value::Null;
        v["tools"]["gpgconf"] = Value::Null;
        v["fhs"]["binSh"] = json!(s.a_exe);
        v["fhs"]["usrBinEnv"] = json!(s.a_exe);
    }

    /// Write `profile.json`: a GUI profile without sockets, devices or
    /// filesystems, changed by `f`.
    fn profile(&self, f: impl FnOnce(&mut Value)) {
        let mut v: Value = serde_json::from_str(EXAMPLE).unwrap();
        self.common(&mut v);
        v["command"]["binaries"] = json!({ "x": self.s.a_exe });
        v["permissions"]["context"] = json!({
            "shared": [], "sockets": [], "devices": [], "features": [],
            "filesystems": [], "persistent": []
        });
        v["permissions"]["sessionBus"] = json!({});
        v["options"]["hostTheming"] = json!(false);
        v["options"]["documentPortal"] = json!(false);
        v["options"]["a11yBus"] = json!(false);
        v["options"]["systemdScope"] = json!(false);
        f(&mut v);
        std::fs::write(self.p("profile.json"), v.to_string()).unwrap();
    }

    /// The same for a cli profile (docs/cli-sandbox.md).
    fn cli_profile(&self, f: impl FnOnce(&mut Value)) {
        let mut v: Value = serde_json::from_str(CLI_EXAMPLE).unwrap();
        self.common(&mut v);
        v["command"]["binaries"] = json!({ "x": self.s.a_exe });
        v["cli"]["shell"] = json!(self.s.a_exe);
        f(&mut v);
        std::fs::write(self.p("profile.json"), v.to_string()).unwrap();
    }

    fn put(&self, rel: &str, body: &str) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, body).unwrap();
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .current_dir(self.home())
            .env_clear()
            .env("PATH", "/run/current-system/sw/bin:/usr/bin:/bin")
            .env("HOME", self.home())
            .env("XDG_RUNTIME_DIR", self.rt())
            .env("XDG_DATA_HOME", self.p("home/.local/share"))
            .env("XDG_CONFIG_HOME", self.p("home/.config"))
            .env("XDG_CACHE_HOME", self.p("home/.cache"))
            .env("XDG_DATA_DIRS", self.p("share"))
            .env("FLATPAK_USER_DIR", self.p("fp-user"))
            .env("FLATPAK_SYSTEM_DIR", self.p("fp-sys"));
        common::passwd_home(&mut c, &self.root, &self.home());
        c
    }

    /// A dry run of `profile.json` with `cmd` after `--`.
    fn dry(&self, cmd: &[&str]) -> Output {
        let prof = self.p("profile.json");
        let mut args = vec!["--profile", prof.as_str(), "--print-bwrap-args=json"];
        if !cmd.is_empty() {
            args.push("--");
            args.extend_from_slice(cmd);
        }
        self.cmd(&args).output().unwrap()
    }

    /// The bwrap arguments of a dry run that must succeed.
    fn args(&self, cmd: &[&str]) -> Vec<String> {
        bwrap_args(&self.dry(cmd))
    }

    fn access(&self, target: &str) -> String {
        let prof = self.p("profile.json");
        let o = self
            .cmd(&["--profile", &prof, "--file-access", target])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
        stdout(&o).trim_end().to_string()
    }
}

/// The bwrap arguments that the dry run `o` printed.
fn bwrap_args(o: &Output) -> Vec<String> {
    assert!(o.status.success(), "{:?}: {}", o.status, stderr(o));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    v["bwrap"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The index of the argument triple `a b c` (or pair `a b`).
fn find(args: &[String], want: &[&str]) -> Option<usize> {
    args.windows(want.len())
        .position(|w| w.iter().zip(want).all(|(x, y)| x == y))
}

/// The mounts of `args`, in order: (option, destination).
fn mounts(args: &[String]) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let operands = match args[i].as_str() {
            "--bind" | "--bind-try" | "--ro-bind" | "--ro-bind-try" | "--dev-bind" | "--dev-bind-try" | "--bind-fd"
            | "--ro-bind-fd" => 2,
            "--tmpfs" | "--remount-ro" => 1,
            _ => 0,
        };
        if operands > 0 {
            out.push((args[i].as_str(), args[i + operands].as_str()));
        }
        i += operands + 1;
    }
    out
}

/// The mount that decides what the sandbox sees at `path`: the last one at
/// or above it, for a later mount covers an earlier one. (`--remount-ro`
/// changes only the mount at its own path.)
fn seen<'a>(args: &'a [String], path: &str) -> (&'a str, &'a str) {
    let at_or_above = |d: &str| {
        path.strip_prefix(d.trim_end_matches('/'))
            .is_some_and(|r| r.is_empty() || r.starts_with('/'))
    };
    mounts(args)
        .into_iter()
        .rev()
        .find(|(o, d)| {
            if *o == "--remount-ro" {
                *d == path
            } else {
                at_or_above(d)
            }
        })
        .unwrap_or_else(|| panic!("nothing is mounted at or above {}: {:?}", path, args))
}

/// `p` is hidden: a tmpfs over it where an export shows it, else an empty
/// directory on the sandbox's own (tmpfs) home.
fn hides(args: &[String], p: &str) -> bool {
    find(args, &["--tmpfs", p]).is_some() || find(args, &["--dir", p]).is_some()
}

/// The launch fails with `code` and `msg` on stderr, before bwrap.
fn refused(o: &Output, code: i32, msg: &str, what: &str) {
    assert_eq!(o.status.code(), Some(code), "{}: {}", what, stderr(o));
    assert!(stderr(o).contains(msg), "{}: wanted {:?} in {}", what, msg, stderr(o));
    assert!(o.stdout.is_empty(), "{}: printed {}", what, stdout(o));
}

/// Without flatpak-session-helper `/etc/resolv.conf` is a link to the
/// launcher's copy. bwrap cannot mount over a link, so a profile that binds
/// that path itself gets no link.
#[test]
fn extra_bind_over_resolv_conf() {
    let Some(e) = Env::new("resolv") else { return };
    let link = ["--symlink", "/run/host/monitor/resolv.conf", "/etc/resolv.conf"];
    e.profile(|_| {});
    let a = e.args(&[]);
    assert!(find(&a, &link).is_some(), "{:?}", a);
    let src = e.p("home/resolv.conf");
    std::fs::write(&src, "nameserver 192.0.2.1\n").unwrap();
    for dest in ["/etc/resolv.conf", "/etc/./resolv.conf"] {
        e.profile(|v| {
            v["permissions"]["extraBinds"] = json!([{ "src": src, "dest": dest, "mode": "ro" }]);
        });
        let a = e.args(&[]);
        assert!(find(&a, &link).is_none(), "{:?}", a);
        assert!(find(&a, &["--ro-bind", &src, "/etc/resolv.conf"]).is_some(), "{:?}", a);
    }
    // an optional entry without its source binds nothing
    let src = e.p("home/none");
    e.profile(|v| {
        v["permissions"]["extraBinds"] =
            json!([{ "src": src, "dest": "/etc/resolv.conf", "mode": "ro", "optional": true }]);
    });
    let a = e.args(&[]);
    assert!(find(&a, &link).is_some(), "{:?}", a);
}

/// An extraBinds entry of a parent of the runtime override directory gets
/// a tmpfs over it after the bind, so the app cannot write its own
/// permissions; --file-access says so.
#[test]
fn extra_bind_of_a_parent_masks_the_override_dir() {
    let Some(e) = Env::new("mask") else { return };
    let share = e.p("home/.local/share");
    let ov = format!("{}/flatnix/overrides", share);
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.local/share", "dest": "~/.local/share", "mode": "rw" }]);
    });
    let a = e.args(&[]);
    let bind = find(&a, &["--bind", &share, &share]).expect("the bind");
    let mask = find(&a, &["--tmpfs", &ov]).expect("the mask");
    assert!(mask > bind, "the tmpfs must come after the bind: {:?}", a);
    assert_eq!(e.access(&format!("{}/x", share)), "read-write");
    assert_eq!(e.access(&ov), "hidden");
    assert_eq!(e.access(&format!("{}/{}", ov, APP)), "hidden");
    // a read-write bind further up: the directories between it and the
    // override directory are pinned (each bound over itself) after the
    // bind and before the mask, so the app cannot rename one of them away
    let local = e.p("home/.local");
    let flatnix = format!("{}/flatnix", share);
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.local", "dest": "~/.local", "mode": "rw" }]);
    });
    let a = e.args(&[]);
    let bind = find(&a, &["--bind", &local, &local]).expect("the bind");
    let pin = |p: &str| format!("{{fd:pin:{}}}", p);
    let pin1 = find(&a, &["--bind-fd", &pin(&share), &share]).expect("the pin of share");
    let pin2 = find(&a, &["--bind-fd", &pin(&flatnix), &flatnix]).expect("the pin of flatnix");
    let mask = find(&a, &["--tmpfs", &ov]).expect("the mask");
    assert!(bind < pin1 && pin1 < pin2 && pin2 < mask, "{:?}", a);
    // the pins of a read-only one are read-only: another app may be able to
    // write there and put a link in the place of one
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.local", "dest": "~/.local", "mode": "ro" }]);
    });
    let a = e.args(&[]);
    assert!(find(&a, &["--tmpfs", &ov]).is_some(), "{:?}", a);
    let pin = find(&a, &["--ro-bind-fd", &pin(&share), &share]).expect("the pin of share");
    assert!(pin < find(&a, &["--tmpfs", &ov]).unwrap(), "{:?}", a);
    // bound elsewhere: masked at the destination
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.local/share", "dest": "/srv/share", "mode": "ro" }]);
    });
    let a = e.args(&[]);
    assert!(
        find(&a, &["--tmpfs", "/srv/share/flatnix/overrides"]).is_some(),
        "{:?}",
        a
    );
}

/// Flatpak's user directory below a bind of a parent is hidden as below a
/// filesystem grant, for an extraBinds and a cli `binds` entry: else the app
/// could change the portal permissions of every app. The directories above
/// it cannot be renamed.
#[test]
fn a_bind_of_a_parent_masks_flatpaks_user_directory() {
    let Some(e) = Env::new("mask-flatpak") else { return };
    let share = e.p("home/.local/share");
    let fp = format!("{}/flatpak", share);
    std::fs::create_dir_all(format!("{}/db", fp)).unwrap();
    let masked = |a: &[String], what: &str| {
        for hidden in ["/srv/l/share/flatpak", "/srv/l/share/flatnix/overrides"] {
            assert_eq!(seen(a, hidden), ("--tmpfs", hidden), "{}: {:?}", what, a);
        }
        for pin in ["/srv/l/share", "/srv/l/share/flatnix"] {
            assert_eq!(seen(a, pin).1, pin, "{}: {:?}", what, a);
        }
    };
    let bind = json!([{ "src": "~/.local", "dest": "/srv/l", "mode": "rw" }]);
    e.profile(|v| v["permissions"]["extraBinds"] = bind.clone());
    masked(&e.args(&[]), "extraBinds");
    // a missing one is created and masked: the app must not create it
    std::fs::remove_dir_all(&fp).unwrap();
    masked(&e.args(&[]), "extraBinds, missing");
    // read-only: the app cannot create it, and there is nothing to hide
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.local", "dest": "/srv/l", "mode": "ro" }]);
    });
    assert!(find(&e.args(&[]), &["--tmpfs", "/srv/l/share/flatpak"]).is_none());
    std::fs::create_dir_all(format!("{}/db", fp)).unwrap();
    assert!(find(&e.args(&[]), &["--tmpfs", "/srv/l/share/flatpak"]).is_some());
    // --file-access says the same
    for (src, access) in [("~/.local", "hidden"), ("~/.local/share/flatpak", "read-write")] {
        e.profile(|v| {
            v["permissions"]["extraBinds"] = json!([{ "src": src, "dest": src, "mode": "rw" }]);
        });
        assert_eq!(e.access(&format!("{}/db/devices", fp)), access, "{}", src);
    }
    // a filesystem grant follows the same rule: only one that names it
    for (grants, access) in [
        (json!(["home"]), "hidden"),
        (json!(["home", "~/.local/share/flatpak:ro"]), "read-only"),
        (json!(["~/.local/share/flatpak"]), "read-write"),
    ] {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = grants.clone());
        assert_eq!(e.access(&format!("{}/db", fp)), access, "{}", grants);
        let a = e.args(&[]);
        let (option, at) = seen(&a, &format!("{}/db", fp));
        assert_eq!(at, fp, "{}: {:?}", grants, a);
        assert_eq!(option == "--tmpfs", access == "hidden", "{}: {:?}", grants, a);
        assert_eq!(
            option.starts_with("--ro-bind"),
            access == "read-only",
            "{}: {:?}",
            grants,
            a
        );
    }
    let project = e.p("home/Documents");
    e.cli_profile(|v| v["cli"]["binds"] = bind.clone());
    masked(
        &cli_dry(&e, &project).unwrap_or_else(|o| panic!("cli: {}", stderr(&o))),
        "cli binds",
    );
}

/// Only a directory can be hidden. A link on the way to one that flatnix
/// hides stays a link, which a sandbox that can write next to it could
/// rename to put its own directory there. So a writable bind that holds the
/// link is refused, a filesystem grant becomes read-only, and only one of
/// the whole home directory keeps its access, with a warning.
#[test]
fn a_linked_hidden_directory_is_not_left_to_the_app() {
    let Some(e) = Env::new("hidden-link") else { return };
    let share = e.p("home/.local/share");
    let data = e.p("home/data");
    let project = e.p("home/Documents");
    // `path` becomes a link to `to` (what it held moves there), a file, or a
    // directory again
    let link = |path: &str, to: &str| {
        if std::path::Path::new(path).is_dir() {
            std::fs::rename(path, to).unwrap();
        }
        std::os::unix::fs::symlink(to, path).unwrap();
    };
    let dir = |path: &str, from: &str| {
        std::fs::remove_file(path).unwrap();
        if std::path::Path::new(from).is_dir() {
            std::fs::rename(from, path).unwrap();
        }
    };
    let binds = |src: &str, mode: &str| {
        let bind = json!([{ "src": src, "dest": "/srv/x", "mode": mode }]);
        e.profile(|v| v["permissions"]["extraBinds"] = bind.clone());
        let extra = e.dry(&[]);
        e.cli_profile(|v| v["cli"]["binds"] = bind);
        [extra, cli_dry(&e, &project).err().unwrap_or(extra_ok())]
    };
    let grant = |fs: &str| {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([fs]));
        let o = e.dry(&[]);
        assert!(o.status.success(), "{}: {}", fs, stderr(&o));
        (stderr(&o), e.access(&format!("{}/other", share)))
    };
    let refused = |src: &str, at: &str, why: &str| {
        for o in binds(src, "rw") {
            let err = stderr(&o);
            assert_eq!(o.status.code(), Some(125), "{}: {}", src, err);
            assert!(
                err.contains(&format!("source {}", src)) || err.contains(&share),
                "{}",
                err
            );
            assert!(err.contains(&format!("{} {}", at, why)), "{}: {}", src, err);
        }
        for o in binds(src, "ro") {
            assert!(o.status.success(), "{} read-only: {}", src, stderr(&o));
        }
    };
    std::fs::create_dir_all(format!("{}/other", share)).unwrap();
    for hidden in ["flatpak", "flatnix"] {
        let at = format!("{}/{}", share, hidden);
        std::fs::create_dir_all(&at).unwrap();
        for target in [data.clone(), e.p("home/missing/dir")] {
            if target != data {
                std::fs::remove_dir_all(&at).unwrap();
            }
            link(&at, &target);
            refused("~/.local/share", &at, "is a symbolic link");
            for fs in ["xdg-data", "~/.local"] {
                let (err, access) = grant(fs);
                assert_eq!(access, "read-only", "{} {}: {}", hidden, fs, err);
                assert!(err.contains(&format!("{} is a symbolic link", at)), "{}", err);
                assert!(err.contains("bind mount") == (target == data), "{}", err);
            }
            let (err, access) = grant("home");
            assert_eq!(access, "read-write", "{}", err);
            assert!(err.contains(&format!("{} is a symbolic link", at)), "{}", err);
            // a grant that does not hold the link has nothing to protect
            assert!(!grant("~/Documents").0.contains("symbolic link"));
            dir(&at, &target);
            std::fs::create_dir_all(&at).unwrap();
        }
        // a file in its place
        std::fs::remove_dir_all(&at).unwrap();
        std::fs::write(&at, "").unwrap();
        refused("~/.local/share", &at, "is not a directory");
        assert_eq!(grant("xdg-data").1, "read-only");
        std::fs::remove_file(&at).unwrap();
        std::fs::create_dir_all(&at).unwrap();
    }
    // the directory above is the link: only what holds the link is limited
    link(&share, &data);
    refused("~/.local", &share, "is a symbolic link");
    assert_eq!(grant("~/.local").1, "hidden");
    for src in ["~/.local/share", "~/data"] {
        for o in binds(src, "rw") {
            assert!(o.status.success(), "{}: {}", src, stderr(&o));
        }
    }
    let (err, access) = grant("xdg-data");
    assert_eq!(access, "read-write", "{}", err);
    assert_eq!(e.access(&format!("{}/flatpak/x", share)), "hidden");
    // the project of a cli sandbox is writable too
    e.cli_profile(|_| {});
    let o = cli_dry(&e, &e.p("home/.local")).expect_err("project");
    assert!(stderr(&o).contains("is a symbolic link"), "{}", stderr(&o));
    dir(&share, &data);
}

/// A directory the user owns counts as writable whatever its mode: the app
/// could change the mode and then replace the link.
#[test]
fn a_link_in_a_directory_without_write_permission_is_not_left_to_the_app() {
    let Some(e) = Env::new("hidden-link-mode") else { return };
    let share = e.p("home/.local/share");
    std::fs::create_dir_all(format!("{}/other", share)).unwrap();
    std::fs::create_dir_all(e.p("home/data")).unwrap();
    std::os::unix::fs::symlink(e.p("home/data"), format!("{}/flatpak", share)).unwrap();
    std::fs::create_dir_all(format!("{}/flatnix/overrides", share)).unwrap();
    let mode = |m: u32| std::fs::set_permissions(&share, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.local/share", "dest": "/srv/x", "mode": "rw" }]);
    });
    let bind = e.dry(&[]);
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!(["xdg-data"]));
    let grant = e.dry(&[]);
    let access = e.access(&format!("{}/other", share));
    mode(0o755);
    assert_eq!(bind.status.code(), Some(125), "{}", stderr(&bind));
    assert!(stderr(&bind).contains("is a symbolic link"), "{}", stderr(&bind));
    assert!(grant.status.success(), "{}", stderr(&grant));
    assert!(stderr(&grant).contains("read-only"), "{}", stderr(&grant));
    assert_eq!(access, "read-only", "{}", stderr(&grant));
}

/// The whole home stays read-write next to a link in it. A second grant
/// beside the home that holds a link of its own does not.
#[test]
fn a_whole_home_grant_does_not_keep_the_others_writable() {
    let Some(e) = Env::new("hidden-link-beside") else {
        return;
    };
    for d in [
        "home/data",
        "home/.local/share/flatnix/overrides",
        "disk/xdg",
        "disk/real",
    ] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    std::os::unix::fs::symlink(e.p("disk/real"), e.p("disk/xdg/flatpak")).unwrap();
    let disk = e.p("disk/xdg");
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!(["home", "~/.local", disk]));
    let shared = |e: &Env| {
        let o = e
            .cmd(&["--profile", &e.p("profile.json"), "--print-bwrap-args=json"])
            .env("XDG_DATA_HOME", &disk)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let a: Vec<String> = v["bwrap"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        let of = |p: &str| seen(&a, p).0.to_string();
        (
            of(&format!("{}/other", disk)),
            of(&e.p("home/.local/other")),
            stderr(&o),
        )
    };
    // only the disk holds a link
    let (on_disk, in_home, err) = shared(&e);
    assert!(on_disk.starts_with("--ro-bind"), "{}: {}", on_disk, err);
    assert!(in_home.starts_with("--bind"), "{}: {}", in_home, err);
    // the home holds one too
    std::os::unix::fs::symlink(e.p("home/data"), e.p("home/.local/share/flatpak")).unwrap();
    let (on_disk, in_home, err) = shared(&e);
    assert!(on_disk.starts_with("--ro-bind"), "{}: {}", on_disk, err);
    assert!(in_home.starts_with("--bind"), "{}: {}", in_home, err);
    assert!(err.contains("because it can write \"home\""), "{}", err);
    assert!(err.contains(&format!("Sharing \"{}\" read-only", disk)), "{}", err);
}

/// A mount in the namespace of `mounted`.
enum Mount {
    /// A directory over itself.
    Rw(String),
    ReadOnly(String),
    /// The user's directory `.1` over the store path `.0`, whose
    /// subdirectories belong to another user.
    Over(String, String),
}

/// Give `c` a user and mount namespace of its own with `mounts`. A test
/// calls `can_mount` first.
fn mounted(c: &mut Command, mounts: &[Mount]) {
    use std::ffi::CString;
    use std::os::unix::process::CommandExt;
    let text = |s: &str| CString::new(s).unwrap();
    // SAFETY: no preconditions.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let ids = [
        (text("/proc/self/setgroups"), "deny".to_string()),
        (text("/proc/self/uid_map"), format!("{0} {0} 1", uid)),
        (text("/proc/self/gid_map"), format!("{0} {0} 1", gid)),
    ];
    // (directory, overlay options, read-only)
    let mounts: Vec<(CString, Option<CString>, bool)> = mounts
        .iter()
        .map(|m| match m {
            Mount::Rw(d) => (text(d), None, false),
            Mount::ReadOnly(d) => (text(d), None, true),
            Mount::Over(lower, d) => {
                let work = format!("{}-work", d);
                std::fs::create_dir_all(&work).unwrap();
                let options = format!("lowerdir={},upperdir={},workdir={}", lower, d, work);
                (text(d), Some(text(&options)), false)
            }
        })
        .collect();
    let check = |failed: bool| match failed {
        true => Err(std::io::Error::last_os_error()),
        false => Ok(()),
    };
    // SAFETY: only async-signal-safe calls between fork and exec, on memory
    // prepared before it.
    unsafe {
        c.pre_exec(move || {
            check(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0)?;
            for (file, line) in &ids {
                let fd = libc::open(file.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
                check(libc::write(fd, line.as_ptr().cast(), line.len()) < 0)?;
                libc::close(fd);
            }
            for (dir, overlay, read_only) in &mounts {
                let (dir, none) = (dir.as_ptr(), std::ptr::null());
                check(
                    match overlay {
                        Some(o) => libc::mount(c"overlay".as_ptr(), dir, c"overlay".as_ptr(), 0, o.as_ptr().cast()),
                        None => libc::mount(dir, dir, none, libc::MS_BIND | libc::MS_REC, none.cast()),
                    } != 0,
                )?;
                if *read_only {
                    // a struct mount_attr that sets MOUNT_ATTR_RDONLY, and
                    // not on the mounts below
                    let attr = [1u64, 0, 0, 0];
                    let size = std::mem::size_of_val(&attr);
                    let set = libc::SYS_mount_setattr;
                    check(libc::syscall(set, libc::AT_FDCWD, dir, 0, attr.as_ptr(), size) != 0)?;
                }
            }
            Ok(())
        });
    }
}

/// Whether `mounted` works here, reported as a skip if not.
fn can_mount() -> bool {
    let probe = flatnix::doctor::probe_userns();
    if let Err(why) = &probe {
        common::skip(&format!("mounts need a user namespace: {}", why));
    }
    probe.is_ok()
}

/// The lines of `o` about a directory that flatnix cannot hide.
fn cannot_hide(o: &Output) -> Vec<String> {
    let err = stderr(o);
    err.lines()
        .filter(|l| l.contains("flatnix hides"))
        .map(str::to_string)
        .collect()
}

/// What a test changes in a profile (`Env::profile`).
type Change<'a> = &'a dyn Fn(&mut Value);

/// A launch of `profile.json` as `f` sets it, with a bwrap that does nothing.
fn launch(e: &Env, mounts: &[Mount], f: Change) -> Output {
    let stub = e.p("bwrap");
    std::fs::write(&stub, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    e.profile(|v| {
        f(v);
        v["tools"]["bwrap"] = json!(stub);
    });
    let mut c = e.cmd(&["--profile", &e.p("profile.json")]);
    if !mounts.is_empty() {
        mounted(&mut c, mounts);
    }
    c.output().unwrap()
}

/// Only a grant that shares the home keeps the grants inside it read-write.
/// The launch leaves out a user directory that is $HOME and a link that the
/// app can have made, so these do not count.
#[test]
fn a_grant_that_does_not_share_the_home_keeps_nothing_writable() {
    let Some(e) = Env::new("not-the-home") else { return };
    let share = e.p("home/.local/share");
    let other = format!("{}/other", share);
    for d in [&other, &e.p("home/data"), &e.p("home/.config"), &e.p("disk")] {
        std::fs::create_dir_all(d).unwrap();
    }
    symlink(e.p("home/data"), format!("{}/flatpak", share)).unwrap();
    symlink(e.home(), e.p("home/.config/foo")).unwrap();
    let (disk, link) = (e.p("disk"), e.p("disk/link"));
    symlink(e.home(), &link).unwrap();
    let run = |user_dirs: &str, grants: Value| {
        e.put("home/.config/user-dirs.dirs", user_dirs);
        e.profile(|v| v["permissions"]["context"]["filesystems"] = grants);
        let o = e.dry(&[]);
        assert!(o.status.success(), "{}", stderr(&o));
        (e.access(&other), cannot_hide(&o).join("\n"), stderr(&o))
    };
    for (user_dirs, grants) in [
        ("XDG_MUSIC_DIR=\"$HOME/\"\n", json!(["xdg-data", "xdg-music"])),
        // what the app can arrange itself for its next start
        (
            "XDG_DOWNLOAD_DIR=\"$HOME\"\n",
            json!(["xdg-data", "xdg-config", "xdg-download"]),
        ),
        ("", json!(["xdg-data", "xdg-config", "xdg-config/foo"])),
        ("", json!(["xdg-data", disk, link])),
    ] {
        let (access, said, err) = run(user_dirs, grants.clone());
        assert_eq!(access, "read-only", "{}: {}", grants, err);
        assert!(said.contains("Sharing \"xdg-data\" read-only"), "{}: {}", grants, err);
        assert_eq!(said.lines().count(), 1, "{}: {}", grants, err);
    }
    let whole = |grant: &str| {
        let (access, said, err) = run("", json!(["xdg-data", grant]));
        assert_eq!(access, "read-write", "{}: {}", grant, err);
        let why = format!("because it can write \"{}\"", grant);
        assert!(said.contains(&why), "{}: {}", grant, err);
        assert_eq!(said.lines().count(), 1, "{}: {}", grant, err);
    };
    // the link is the user's when the app cannot write next to it
    for grant in ["home", "host", &e.home(), &link] {
        whole(grant);
    }
    // the home is a link
    std::fs::create_dir(e.p("above")).unwrap();
    std::fs::rename(e.home(), e.p("above/u")).unwrap();
    symlink(e.p("above/u"), e.home()).unwrap();
    for grant in ["home", &e.home(), &e.p("above/u"), &e.p("above")] {
        whole(grant);
    }
    let named = format!("XDG_MUSIC_DIR=\"{}\"\n", e.p("above"));
    let (access, _, err) = run(&named, json!(["xdg-data", "xdg-music"]));
    assert_eq!(access, "read-only", "{}", err);
}

/// What `o` says about files that are lost in a user directory.
fn lost_files(o: &Output) -> Vec<String> {
    assert!(o.status.success(), "{}", stderr(o));
    let err = stderr(o);
    err.lines()
        .filter(|l| l.contains("is lost when it closes"))
        .map(str::to_string)
        .collect()
}

/// Every user directory that an app may write to is shared with it, is turned
/// off, or the launch says that files in it are lost.
#[test]
fn a_user_directory_that_is_not_shared_is_named() {
    let Some(e) = Env::new("user-dirs") else { return };
    let run = |grant: &str| {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([grant]));
        lost_files(&e.dry(&[])).join("\n")
    };
    for (grant, key, name) in [
        ("xdg-desktop", "DESKTOP", "Desktop"),
        ("xdg-documents", "DOCUMENTS", "Documents"),
        ("xdg-download", "DOWNLOAD", "Downloads"),
        ("xdg-music", "MUSIC", "Music"),
        ("xdg-pictures", "PICTURES", "Pictures"),
        ("xdg-public-share", "PUBLICSHARE", "Public"),
        ("xdg-templates", "TEMPLATES", "Templates"),
        ("xdg-videos", "VIDEOS", "Videos"),
    ] {
        let dir = e.p(&format!("home/{}", name));
        let file = e.p("home/.config/user-dirs.dirs");
        let _ = std::fs::remove_file(&file);
        std::fs::create_dir_all(&dir).unwrap();
        // GLib knows the desktop without the file
        let said = run(grant);
        assert_eq!(e.access(&dir) == "read-write", grant == "xdg-desktop", "{}", grant);
        assert_eq!(said.is_empty(), grant == "xdg-desktop", "{}: {}", grant, said);
        if !said.is_empty() {
            assert!(said.contains(&format!("{} does not name {}.", file, grant)), "{}", said);
            assert!(said.contains("xdg-user-dirs-update"), "{}", said);
        }
        e.put(
            "home/.config/user-dirs.dirs",
            &format!("XDG_{}_DIR=\"$HOME/{}\"\n", key, name),
        );
        assert_eq!(run(grant), "");
        assert_eq!(e.access(&dir), "read-write");
        // xdg-user-dirs-update would turn a missing directory off
        std::fs::remove_dir(&dir).unwrap();
        let said = run(grant);
        assert!(
            said.contains(&format!("there is no {:?}. To fix this, create it,", dir)),
            "{}",
            said
        );
        assert!(!said.contains("xdg-user-dirs-update"), "{}", said);
        e.put("home/.config/user-dirs.dirs", &format!("XDG_{}_DIR=\"$HOME/\"\n", key));
        assert_eq!(run(grant), "", "turned off");
    }
}

/// No message where the app loses nothing, and one for all grants.
#[test]
fn only_lost_files_are_named() {
    let Some(e) = Env::new("lost-files") else { return };
    let downloads = e.p("home/Downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    let run = |grants: &[&str], f: Change| {
        e.profile(|v| {
            v["permissions"]["context"]["filesystems"] = json!(grants);
            f(v);
        });
        lost_files(&e.dry(&[]))
    };
    let nothing: &[&str] = &[];
    // it cannot write, or it writes to the host's directory
    for grants in [
        &["xdg-download:ro"][..],
        &["xdg-download", "home"],
        &["xdg-download/Sub", "~/Downloads"],
        &["xdg-download", &downloads],
    ] {
        assert_eq!(run(grants, &|_| {}), nothing, "{:?}", grants);
    }
    // host leaves out some directories, such as /var with this home in it
    let said = run(&["xdg-download", "host"], &|_| {});
    assert_eq!(said.is_empty(), e.access(&downloads) == "read-write", "{:?}", said);
    for persist in [".", "Downloads"] {
        let kept: Change = &|v| v["permissions"]["context"]["persistent"] = json!([persist]);
        assert_eq!(run(&["xdg-download"], kept), nothing, "{}", persist);
    }
    let bind: Change = &|v| v["permissions"]["extraBinds"] = json!([{ "src": "~/Downloads", "mode": "rw" }]);
    assert_eq!(run(&["xdg-download"], bind), nothing);
    // these share something else
    let other: Change = &|v| v["permissions"]["context"]["persistent"] = json!([".app"]);
    for grants in [
        &["xdg-download:create"][..],
        &["xdg-download/Sub"],
        &["xdg-download", "~/Downloads/Sub", "~/Music"],
        &["xdg-download", "host-root"],
    ] {
        assert_eq!(run(grants, other).len(), 1, "{:?}", grants);
    }

    e.put(
        "home/.config/user-dirs.dirs",
        "XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_MUSIC_DIR=\"$HOME/Music\"\n",
    );
    // the launch creates it
    assert_eq!(run(&["xdg-download/Sub:create"], &|_| {}), nothing);
    let said = run(
        &["xdg-videos", "xdg-download/Sub", "xdg-music", "xdg-pictures:ro"],
        &|_| {},
    );
    assert_eq!(said.len(), 1, "{:?}", said);
    let want = format!(
        "What the app saves in xdg-videos, xdg-download/Sub, xdg-music is lost when it closes: there is no \
         {:?} and no {:?}, and {} does not name xdg-videos. To fix this, create them, then run ",
        e.p("home/Downloads/Sub"),
        e.p("home/Music"),
        e.p("home/.config/user-dirs.dirs")
    );
    assert!(said[0].contains(&want), "{}", said[0]);
    // the same without a launch
    let o = e
        .cmd(&["--profile", &e.p("profile.json"), "--show-permissions"])
        .output()
        .unwrap();
    assert_eq!(lost_files(&o), said);

    // the home of a tool is kept
    e.cli_profile(|v| v["permissions"]["context"]["filesystems"] = json!(["xdg-videos"]));
    std::fs::create_dir_all(e.p("home/proj/.git")).unwrap();
    let o = e
        .cmd(&["--profile", &e.p("profile.json"), "--print-bwrap-args"])
        .current_dir(e.p("home/proj"))
        .output()
        .unwrap();
    assert_eq!(lost_files(&o), nothing);
}

/// What counts is what the sandbox has where the app looks, not what another
/// permission seems to share.
#[test]
fn a_directory_that_only_seems_to_be_shared_is_named() {
    let Some(e) = Env::new("seems-shared") else { return };
    let run = |grants: &[&str], f: Change| {
        e.profile(|v| {
            v["permissions"]["context"]["filesystems"] = json!(grants);
            f(v);
        });
        lost_files(&e.dry(&[])).len()
    };
    let bind = |optional: bool| {
        move |v: &mut Value| {
            v["permissions"]["extraBinds"] = json!([{ "src": "~/Downloads", "mode": "rw", "optional": optional }]);
        }
    };
    // an optional bind without its source is not mounted
    assert_eq!(run(&["xdg-download"], &bind(true)), 1);
    let kept: Change = &|v| v["permissions"]["context"]["persistent"] = json!(["."]);
    let (disk, downloads) = (e.p("disk/Downloads"), e.p("home/Downloads"));
    // a link that leads nowhere is not in the sandbox, and neither is one that
    // no grant names
    symlink(&disk, &downloads).unwrap();
    assert_eq!(run(&["xdg-download"], kept), 0);
    std::fs::create_dir_all(&disk).unwrap();
    assert_eq!(run(&["xdg-download", &e.p("disk")], &|_| {}), 1);
    assert_eq!(run(&["xdg-download", "~/Downloads"], &|_| {}), 0);
    assert_eq!(run(&["xdg-download"], &bind(true)), 0);
    assert_eq!(run(&["xdg-download"], kept), 0);
    // the directory that the file names is missing, so the app does not know of
    // it and uses ~/Downloads
    e.put(
        "home/.config/user-dirs.dirs",
        &format!("XDG_DOWNLOAD_DIR=\"{}/none\"\n", e.p("disk")),
    );
    assert_eq!(run(&["xdg-download", &e.p("disk")], &|_| {}), 1);
    // with home access it reads the user's own file. --persist does nothing then
    let persist = |read_only_root: bool| {
        move |v: &mut Value| {
            v["permissions"]["context"]["persistent"] = json!(["."]);
            v["options"]["readOnlyRoot"] = json!(read_only_root);
        }
    };
    assert_eq!(run(&["xdg-download", "home"], &persist(false)), 1);
    // it cannot create this directory, so it cannot save anything there
    e.put(
        "home/.config/user-dirs.dirs",
        "XDG_DOWNLOAD_DIR=\"/flatnix-none/Downloads\"\n",
    );
    assert_eq!(run(&["xdg-download", "home"], &persist(true)), 0);
    // a launch creates this one
    std::fs::remove_file(&downloads).unwrap();
    assert_eq!(run(&["xdg-download", "~/Downloads:create"], &|_| {}), 0);
}

/// A directory that the launch refuses is not shared either, and creating it
/// does not help.
#[test]
fn a_refused_user_directory_is_named() {
    let Some(e) = Env::new("refused-user-dir") else { return };
    let dir = e.p("home/Descargas");
    e.put("home/.config/user-dirs.dirs", "XDG_DOWNLOAD_DIR=\"$HOME/Descargas\"\n");
    let run = |grants: &[&str]| {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = json!(grants));
        let launch = lost_files(&e.dry(&[]));
        let o = e
            .cmd(&["--profile", &e.p("profile.json"), "--show-permissions"])
            .output()
            .unwrap();
        assert_eq!(lost_files(&o), launch);
        launch.join("\n")
    };
    for exists in [false, true] {
        if exists {
            std::fs::create_dir(&dir).unwrap();
        }
        for grant in ["xdg-download", "xdg-download:create"] {
            let said = run(&[grant, "xdg-config"]);
            assert!(said.contains(&format!("flatnix does not share {:?}", dir)), "{}", said);
            assert!(said.contains("\"Not sharing\""), "{}", said);
            assert!(!said.contains("create it"), "{}", said);
        }
    }
    // the permission that the warning names
    assert_eq!(run(&["xdg-download", "xdg-config", "~/Descargas"]), "");
    // of several, a missing one comes first: the fix says "create it"
    e.put(
        "home/.config/user-dirs.dirs",
        "XDG_DOWNLOAD_DIR=\"$HOME/Descargas\"\nXDG_MUSIC_DIR=\"$HOME/Music\"\n",
    );
    let said = run(&["xdg-download", "xdg-music", "xdg-config"]);
    let want = format!(
        "there is no {:?}, and flatnix does not share {:?}. To fix this, create it, ",
        e.p("home/Music"),
        dir
    );
    assert!(said.contains(&want), "{}", said);
}

/// Who keeps user-dirs.dirs by hand or with Home Manager turns a directory off
/// by leaving it out: xdg-user-dirs-update does not add it then.
#[test]
fn a_directory_left_out_by_hand_is_turned_off() {
    let Some(e) = Env::new("by-hand") else { return };
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["xdg-desktop", "xdg-download", "xdg-templates"]);
    });
    std::fs::create_dir(e.p("home/Downloads")).unwrap();
    let file = "home/.config/user-dirs.dirs";
    e.put(file, "XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n");
    let said = |conf: &str| {
        e.put("home/.config/user-dirs.conf", conf);
        lost_files(&e.dry(&[])).join("\n")
    };
    for on in ["", "enabled=True\n", "#enabled=False\n", "enabled=False\nenabled=1\n"] {
        let said = said(on);
        assert!(said.contains("does not name xdg-templates"), "{:?}: {}", on, said);
        assert!(
            said.contains("saves in xdg-desktop, xdg-templates is"),
            "{:?}: {}",
            on,
            said
        );
    }
    for off in ["enabled=False", "# x\nenabled=True\nenabled=0\n"] {
        assert_eq!(said(off), "", "{:?}", off);
    }
    // a line that is there and says nothing is a mistake
    e.put(file, "XDG_DOWNLOAD_DIR=$HOME/Downloads\n");
    let err = said("enabled=False");
    assert!(err.contains("does not name xdg-download."), "{}", err);
    // and so is a file that is missing
    std::fs::remove_file(e.p(file)).unwrap();
    assert!(said("enabled=False").contains("xdg-download or xdg-templates."));
}

/// On a read-only mount the owner of a directory cannot make it writable, so
/// nothing there has to be limited.
#[test]
fn a_read_only_mount_needs_no_limit() {
    let Some(e) = Env::new("read-only-mount") else { return };
    if !can_mount() {
        return; // skip-ok: can_mount says so
    }
    let share = e.p("home/.local/share");
    std::fs::create_dir_all(format!("{}/mine", share)).unwrap();
    std::fs::create_dir_all(e.p("home/data")).unwrap();
    let grants: [Change; 3] = [
        &|v| v["permissions"]["context"]["filesystems"] = json!(["xdg-data"]),
        &|v| v["permissions"]["extraBinds"] = json!([{ "src": "~/.local/share", "dest": "/srv/x", "mode": "rw" }]),
        &|v| v["permissions"]["context"]["filesystems"] = json!(["home"]),
    ];
    let free = |what: &str, mounts: &[Mount], grants: &[Change]| {
        for (i, grant) in grants.iter().enumerate() {
            let o = launch(&e, mounts, grant);
            assert_eq!(o.status.code(), Some(0), "{} {}: {}", what, i, stderr(&o));
            assert_eq!(cannot_hide(&o), [""; 0], "{} {}", what, i);
        }
    };
    // all of the home but some directories in it
    let home = [
        Mount::Rw(e.p("home/.var")),
        Mount::Rw(format!("{}/mine", share)),
        Mount::ReadOnly(e.home()),
    ];
    free("missing", &home, &grants);
    symlink(e.p("home/data"), format!("{}/flatpak", share)).unwrap();
    free("link", &home, &grants);
    // one directory in a writable one
    std::fs::remove_file(format!("{}/flatpak", share)).unwrap();
    std::fs::remove_dir(format!("{}/flatnix/overrides", share)).unwrap();
    let flatnix = [Mount::ReadOnly(format!("{}/flatnix", share))];
    free("one directory", &flatnix, &grants[..2]);
}

/// The app can replace everything in a directory that it can remove or
/// rename. It does not matter who owns what is inside.
#[test]
fn a_directory_of_another_user_in_a_writable_one_is_not_left_to_the_app() {
    let Some(e) = Env::new("replaceable-owner") else { return };
    if !can_mount() {
        return; // skip-ok: can_mount says so
    }
    // `bin` of a store path, and no flatpak in it
    let disk = e.p("disk");
    let data = e.p("disk/bin");
    std::fs::create_dir_all(&disk).unwrap();
    let mounts = [Mount::Over(e.s.a.clone(), disk.clone())];
    let run = |args: &[&str]| {
        let mut c = e.cmd(args);
        c.env("XDG_DATA_HOME", &data);
        mounted(&mut c, &mounts);
        let o = c.output();
        // the kernel makes a directory of mode 0 there, which `Env` could
        // not remove
        let work = format!("{}-work/work", disk);
        let _ = std::fs::set_permissions(work, std::fs::Permissions::from_mode(0o755));
        o
    };
    let prof = e.p("profile.json");
    let dry = ["--profile", &prof, "--print-bwrap-args=json"];
    let probe = run(&dry);
    if let Err(why) = probe {
        common::skip(&format!("no overlay mount in a user namespace: {}", why));
        return;
    }
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([disk]));
    let o = run(&dry).unwrap();
    let said = cannot_hide(&o).join("\n");
    assert!(
        said.contains(&format!("Sharing \"{}\" read-only", disk)),
        "{}",
        stderr(&o)
    );
    assert!(said.contains(&format!("{}/flatpak", data)), "{}", said);
    let o = run(&["--profile", &prof, "--file-access", &data]).unwrap();
    assert_eq!(stdout(&o).trim_end(), "read-only", "{}", stderr(&o));
    // a grant of the directory itself gives nothing away
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([data]));
    let o = run(&dry).unwrap();
    assert_eq!(cannot_hide(&o), [""; 0]);
}

/// A link to `dir/../flatpak` leads elsewhere once the app has put a link in
/// the place of `dir`.
#[test]
fn a_link_through_a_directory_of_the_app_is_not_left_to_the_app() {
    let Some(e) = Env::new("replaceable-dotdot") else {
        return;
    };
    let (disk, own) = (e.p("disk"), e.p("own"));
    for d in ["disk/setup", "disk/flatpak", "disk/x", "own/setup"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    let at = e.p("home/.local/share/flatpak");
    symlink(format!("{}/setup/../flatpak", disk), &at).unwrap();
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([disk]));
    let o = e.dry(&[]);
    let said = cannot_hide(&o).join("\n");
    assert!(said.contains(&format!("{}/setup is ", disk)), "{}", stderr(&o));
    assert_eq!(e.access(&format!("{}/x", disk)), "read-only", "{}", said);
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": disk, "dest": "/srv/x", "mode": "rw" }]);
    });
    refused(&e.dry(&[]), 125, &format!("{}/setup is ", disk), "bind");
    // the same if the launch would have to create the directory first
    std::fs::remove_dir(e.p("disk/setup")).unwrap();
    let grant: Change = &|v| v["permissions"]["context"]["filesystems"] = json!([disk]);
    let o = launch(&e, &[], grant);
    let said = cannot_hide(&o).join("\n");
    assert!(said.contains(&format!("{}/setup is ", disk)), "{}", stderr(&o));
    assert!(!std::path::Path::new(&e.p("disk/setup")).exists());
    std::fs::create_dir(e.p("disk/setup")).unwrap();
    // a directory that the app cannot reach may be on the way
    std::fs::remove_file(&at).unwrap();
    symlink(format!("{}/setup/../../disk/flatpak", own), &at).unwrap();
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([disk]));
    assert_eq!(cannot_hide(&e.dry(&[])), [""; 0]);
    assert_eq!(e.access(&format!("{}/x", disk)), "read-write");
    assert_eq!(e.access(&format!("{}/flatpak", disk)), "hidden");
}

/// A directory that the launcher cannot look into says nothing about what
/// is in it. The app can change its mode.
#[test]
fn a_directory_without_search_permission_is_not_left_to_the_app() {
    let Some(e) = Env::new("replaceable-search") else {
        return;
    };
    let share = e.p("home/.local/share");
    let flatnix = format!("{}/flatnix", share);
    std::fs::create_dir_all(format!("{}/other", share)).unwrap();
    let mode = |m: u32| std::fs::set_permissions(&flatnix, std::fs::Permissions::from_mode(m)).unwrap();
    for m in [0o000, 0o600] {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = json!(["xdg-data"]));
        mode(m);
        let grant = e.dry(&[]);
        let access = e.access(&format!("{}/other", share));
        mode(0o755);
        let said = cannot_hide(&grant).join("\n");
        assert!(said.contains("cannot be read"), "{:o}: {}", m, stderr(&grant));
        assert_eq!(access, "read-only", "{:o}: {}", m, said);
        e.profile(|v| {
            v["permissions"]["extraBinds"] = json!([{ "src": "~/.local/share", "dest": "/srv/x", "mode": "rw" }]);
        });
        mode(m);
        let bind = e.dry(&[]);
        mode(0o755);
        refused(&bind, 125, "cannot be read", "bind");
    }
}

/// The mask is on the directory that the kernel finds. A link to
/// `dir/../flatpak` leads elsewhere than its text says if `dir` is a link.
#[test]
fn a_mask_is_where_the_link_leads() {
    let Some(e) = Env::new("mask-real") else { return };
    for d in [
        "disk/flatpak",
        "disk/overrides",
        "there/v1",
        "there/flatpak",
        "there/overrides",
    ] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    let share = e.p("home/.local/share");
    std::fs::remove_dir(format!("{}/flatnix/overrides", share)).unwrap();
    symlink(e.p("there/v1"), e.p("disk/cur")).unwrap();
    for (at, to) in [("flatpak", "flatpak"), ("flatnix/overrides", "overrides")] {
        symlink(e.p(&format!("disk/cur/../{}", to)), format!("{}/{}", share, at)).unwrap();
    }
    let hidden = ["there/flatpak", "there/overrides"].map(|d| e.p(d));
    let missing = e.p("disk/flatpak");
    for (grants, below) in [
        (json!([e.p("there"), e.p("disk")]), ""),
        (json!([e.p("there")]), ""),
        (json!(["host"]), "/run/host/root"),
    ] {
        // the directory that the text names may not exist
        for gone in [false, true] {
            if gone {
                std::fs::remove_dir(&missing).unwrap();
            }
            e.profile(|v| v["permissions"]["context"]["filesystems"] = grants.clone());
            let a = e.args(&[]);
            for h in &hidden {
                let h = format!("{}{}", below, h);
                assert_eq!(seen(&a, &h), ("--tmpfs", h.as_str()), "{} {}: {:?}", grants, gone, a);
            }
        }
        std::fs::create_dir(&missing).unwrap();
    }
}

/// A dry run and `--file-access` answer what the launch does when it cannot
/// create a missing directory, and the message says what to do.
#[test]
fn a_dry_run_says_what_the_launch_cannot_create() {
    let Some(e) = Env::new("dry-create") else { return };
    let share = e.p("home/.local/share");
    std::fs::create_dir_all(format!("{}/other", share)).unwrap();
    let mode = |m: u32| std::fs::set_permissions(&share, std::fs::Permissions::from_mode(m)).unwrap();
    let grants: [(i32, &str, Change); 3] = [
        (0, "read-only", &|v| {
            v["permissions"]["context"]["filesystems"] = json!(["xdg-data"])
        }),
        (0, "read-write", &|v| {
            v["permissions"]["context"]["filesystems"] = json!(["home"])
        }),
        (125, "", &|v| {
            v["permissions"]["extraBinds"] = json!([{ "src": "~/.local/share", "dest": "/srv/x", "mode": "rw" }])
        }),
    ];
    for (code, access, grant) in grants {
        mode(0o555);
        let launched = launch(&e, &[], grant);
        let dry = e.dry(&[]);
        let shown = (code == 0).then(|| e.access(&format!("{}/other", share)));
        mode(0o755);
        for o in [&launched, &dry] {
            assert_eq!(o.status.code(), Some(code), "{}", stderr(o));
        }
        let said = cannot_hide(&launched);
        assert_eq!(cannot_hide(&dry), said);
        assert_eq!(said.len(), 1, "{}", stderr(&launched));
        let why = format!(
            "{}/flatpak does not exist and cannot be created (mkdir flatpak: Permission denied",
            share
        );
        assert!(said[0].contains(&why), "{}", said[0]);
        assert!(said[0].contains("Create it"), "{}", said[0]);
        assert_eq!(shown.unwrap_or_default(), access);
        assert!(!std::path::Path::new(&share).join("flatpak").exists());
    }
}

/// A dry run shows a mask on a missing directory only if the launch would
/// create the directory.
#[test]
fn a_dry_run_masks_only_what_the_launch_creates() {
    let Some(e) = Env::new("dry-mask") else { return };
    if !can_mount() {
        return; // skip-ok: can_mount says so
    }
    let flatnix = e.p("home/.local/share/flatnix");
    std::fs::remove_dir(format!("{}/overrides", flatnix)).unwrap();
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.local/share", "dest": "/srv/x", "mode": "rw" }]);
    });
    for (mounts, masked) in [(vec![], true), (vec![Mount::ReadOnly(flatnix)], false)] {
        let mut c = e.cmd(&["--profile", &e.p("profile.json"), "--print-bwrap-args=json"]);
        mounted(&mut c, &mounts);
        let a = bwrap_args(&c.output().unwrap());
        let mask = find(&a, &["--tmpfs", "/srv/x/flatnix/overrides"]);
        assert_eq!(mask.is_some(), masked, "{:?}", a);
    }
}

/// The project is refused if a hidden directory would be created in it. A
/// link leads there, and the tool could create the directory.
#[test]
fn a_project_that_a_link_leads_into_is_refused() {
    let Some(e) = Env::new("dangling-project") else { return };
    let share = e.p("home/.local/share");
    let (proj, beside) = (e.p("home/proj"), e.p("home/beside"));
    for d in [&proj, &beside] {
        std::fs::create_dir(d).unwrap();
    }
    std::fs::remove_dir(format!("{}/flatnix/overrides", share)).unwrap();
    e.cli_profile(|_| {});
    for at in ["flatpak", "flatnix/overrides"] {
        let at = format!("{}/{}", share, at);
        symlink("../proj/new", format!("{}/.local/hop", e.home())).unwrap();
        for to in [format!("{}/new", proj), format!("{}/.local/hop/dir", e.home())] {
            symlink(&to, &at).unwrap();
            let o = cli_dry(&e, &proj).expect_err(&at);
            refused(&o, 125, "refusing project root", &at);
            assert!(cli_dry(&e, &beside).is_ok());
            std::fs::remove_file(&at).unwrap();
        }
        std::fs::remove_file(format!("{}/.local/hop", e.home())).unwrap();
    }
    // the data of the apps, there already or not
    let apps = e.p("home/.var/app");
    std::fs::remove_dir(&apps).unwrap();
    std::fs::create_dir_all(format!("{}/data/org.example.Other", proj)).unwrap();
    std::fs::create_dir(format!("{}/v1", proj)).unwrap();
    symlink("v1", format!("{}/cur", proj)).unwrap();
    symlink("../../beside", format!("{}/v1/apps", proj)).unwrap();
    // the last one leads out again, but the tool could replace proj/cur
    for to in ["data", "new", "cur/apps"] {
        symlink(format!("{}/{}", proj, to), &apps).unwrap();
        let o = cli_dry(&e, &proj).expect_err(to);
        refused(&o, 125, "refusing project root", to);
        if to != "cur/apps" {
            assert!(cli_dry(&e, &beside).is_ok(), "{}", to);
        }
        std::fs::remove_file(&apps).unwrap();
    }
}

/// The permission bits of the directory `path`.
fn mode_of(path: &str) -> u32 {
    let m = std::fs::metadata(path).unwrap_or_else(|e| panic!("{}: {}", path, e));
    assert!(m.is_dir(), "{}", path);
    m.permissions().mode() & 0o777
}

/// A `:create` grant makes the directory in which a hidden one is missing.
/// The launcher creates and hides that one too.
#[test]
fn a_directory_that_a_grant_creates_is_checked_too() {
    let Some(e) = Env::new("create-hidden") else { return };
    let share = e.p("home/.local/share");
    let new = e.p("disk/new");
    std::fs::create_dir(e.p("disk")).unwrap();
    std::fs::remove_dir(format!("{}/flatnix/overrides", share)).unwrap();
    let link = |to: &str| {
        let _ = std::fs::remove_dir_all(&new);
        for (at, name) in [("flatpak", "flatpak"), ("flatnix/overrides", "ov")] {
            let at = format!("{}/{}", share, at);
            let _ = std::fs::remove_file(&at);
            symlink(format!("{}/{}", to, name), &at).unwrap();
        }
    };
    let (create, below) = (format!("{}:create", new), format!("{}/x:create", new));
    // also when it creates only a directory in the one that another shares
    for grants in [json!([create]), json!([below, new])] {
        link(&new);
        let o = launch(&e, &[], &|v| {
            v["permissions"]["context"]["filesystems"] = grants.clone()
        });
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(cannot_hide(&o), [""; 0]);
        let a = e.args(&[]);
        for name in ["flatpak", "ov"] {
            let d = format!("{}/{}", new, name);
            assert_eq!(
                mode_of(&d),
                if name == "ov" { 0o700 } else { 0o755 },
                "{}: {}",
                grants,
                d
            );
            assert_eq!(seen(&a, &d), ("--tmpfs", d.as_str()), "{}: {:?}", grants, a);
        }
        // only the hidden directory is private
        assert_eq!(mode_of(&new), 0o755, "{}", grants);
    }
    // also between the shared directory and the created one
    let up = format!("{}/up", new);
    link(&up);
    let o = launch(&e, &[], &|v| {
        v["permissions"]["context"]["filesystems"] = json!([format!("{}/x:create", up), new])
    });
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let modes = ["", "/up", "/up/x", "/up/ov"].map(|d| mode_of(&format!("{}{}", new, d)));
    assert_eq!(modes, [0o755, 0o755, 0o755, 0o700]);
    // the directory is not created if a hidden one cannot be hidden in it
    link(&format!("{}/a/..", new));
    let o = launch(&e, &[], &|v| {
        v["permissions"]["context"]["filesystems"] = json!([create])
    });
    let said = cannot_hide(&o).join("\n");
    assert!(
        said.contains(&format!("Sharing \"{}\" read-only", new)),
        "{}",
        stderr(&o)
    );
    assert!(!std::path::Path::new(&new).exists());
    // a missing directory that nobody creates is left alone
    link(&new);
    let o = launch(&e, &[], &|v| v["permissions"]["context"]["filesystems"] = json!([new]));
    assert_eq!(cannot_hide(&o), [""; 0]);
    assert!(!std::path::Path::new(&new).exists());
    // the first start of an app gives its directory the usual mode
    for at in ["flatpak", "flatnix/overrides"] {
        std::fs::remove_file(format!("{}/{}", share, at)).unwrap();
    }
    let var = e.p("home/.var");
    std::fs::remove_dir_all(&var).unwrap();
    let o = launch(&e, &[], &|v| {
        v["permissions"]["context"]["filesystems"] = json!(["home"])
    });
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let modes = ["", "/app", "/cli"].map(|d| mode_of(&format!("{}{}", var, d)));
    assert_eq!(modes, [0o755, 0o755, 0o700]);
}

/// The data of the other apps and tools is not left to the app either: no
/// link on the way to it can be replaced, and a missing directory is
/// created and hidden.
#[test]
fn links_to_the_data_of_other_apps_are_checked() {
    let Some(e) = Env::new("hidden-var") else { return };
    let disk = e.p("disk");
    for d in ["disk/v1/app", "disk/a", "disk/vapp", "disk/x"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    symlink(e.p("disk/v1"), e.p("disk/cur")).unwrap();
    let grant: Change = &|v| v["permissions"]["context"]["filesystems"] = json!([disk]);
    for at in ["app", "cli"] {
        let at = e.p(&format!("home/.var/{}", at));
        std::fs::remove_dir(&at).unwrap();
        for (to, access) in [
            ("cur/app", "read-only"),
            ("a/../vapp", "read-only"),
            ("vapp", "read-write"),
            ("new", "read-write"),
        ] {
            let to = format!("{}/{}", disk, to);
            symlink(&to, &at).unwrap();
            let o = launch(&e, &[], grant);
            assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
            let limits = usize::from(access == "read-only");
            assert_eq!(cannot_hide(&o).len(), limits, "{} {}: {}", at, to, stderr(&o));
            assert_eq!(e.access(&format!("{}/x", disk)), access, "{} {}", at, to);
            if limits == 0 {
                let a = e.args(&[]);
                assert_eq!(seen(&a, &to), ("--tmpfs", to.as_str()), "{}: {:?}", at, a);
            }
            std::fs::remove_file(&at).unwrap();
        }
        std::fs::remove_dir_all(format!("{}/new", disk)).unwrap();
        std::fs::create_dir(&at).unwrap();
    }
}

/// A grant below an XDG directory is mounted a second time in the app's own
/// one. What a link leads to in it is hidden there too.
#[test]
fn the_second_mount_of_a_grant_hides_the_same_directories() {
    let Some(e) = Env::new("hidden-mirror") else { return };
    let own = e.p("home/.var");
    // (the grant, its directory, that of the second mount for an app and
    // for a tool)
    let grants = [
        ("xdg-data/foo", "home/.local/share/foo", "data/foo", ".local/share/foo"),
        ("xdg-config/foo:ro", "home/.config/foo", "config/foo", ".config/foo"),
    ];
    for (grant, dir, for_app, for_tool) in grants {
        let real = e.p(&format!("{}/sub/d", dir));
        // a project next to it: its parents become mount points again
        let proj = e.p(&format!("{}/sub/proj", dir));
        for d in [&real, &proj] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(format!("{}/.envrc", proj), "x\n").unwrap();
        for (at, cli) in [
            (".var/app", false),
            (".var/cli", false),
            (".var/app", true),
            (".local/share/flatpak", true),
        ] {
            let at = e.p(&format!("home/{}", at));
            let _ = std::fs::remove_dir_all(&at);
            symlink(&real, &at).unwrap();
            let set = |v: &mut Value| v["permissions"]["context"]["filesystems"] = json!([grant]);
            let (a, mirror) = if cli {
                e.cli_profile(set);
                let a = cli_dry(&e, &proj).unwrap_or_else(|o| panic!("{} {}: {}", grant, at, stderr(&o)));
                (a, format!("{}/cli/my-agent/{}", own, for_tool))
            } else {
                e.profile(set);
                let o = launch(&e, &[], &set);
                assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
                // the app's own directory is where the link leads
                let own = std::fs::canonicalize(e.p("home/.var/app")).unwrap();
                (e.args(&[]), format!("{}/{}/{}", own.display(), APP, for_app))
            };
            let what = format!("{} {} {}", grant, at, cli);
            assert!(seen(&a, &mirror).1 == mirror, "{}: not mounted: {:?}", what, a);
            for d in [real.clone(), format!("{}/sub/d", mirror)] {
                assert_eq!(seen(&a, &d), ("--tmpfs", d.as_str()), "{}: {:?}", what, a);
            }
            std::fs::remove_file(&at).unwrap();
            std::fs::create_dir(&at).unwrap();
        }
    }
}

/// A grant through a link with ".." is checked where the launch shares it.
#[test]
fn a_grant_through_a_link_is_checked_where_it_is_shared() {
    let Some(e) = Env::new("grant-dotdot") else { return };
    for d in ["disk/b/v/flatpak", "other/a", "other/b"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    symlink("a/../b", e.p("disk/g")).unwrap();
    symlink(e.p("other/a"), e.p("disk/a")).unwrap();
    symlink("v", e.p("disk/b/cur")).unwrap();
    symlink(e.p("disk/b/cur/flatpak"), e.p("home/.local/share/flatpak")).unwrap();
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([e.p("disk/g")]));
    let o = e.dry(&[]);
    let a = bwrap_args(&o);
    let shared = e.p("disk/b");
    assert_eq!(seen(&a, &shared), ("--ro-bind", shared.as_str()), "{:?}", a);
    let said = cannot_hide(&o).join("\n");
    assert!(said.contains(&e.p("disk/b/cur")), "{}", stderr(&o));
}

/// A hidden directory inside another one: the outer one stays hidden, and
/// the app cannot rename a directory above it.
#[test]
fn a_hidden_directory_in_another_one_hides_both() {
    let Some(e) = Env::new("hidden-nested") else { return };
    let (disk, above, outer) = (e.p("disk"), e.p("disk/up"), e.p("disk/up/fp"));
    let inner = format!("{}/data/flatpak", outer);
    for d in [&inner, &e.p("disk/x")] {
        std::fs::create_dir_all(d).unwrap();
    }
    symlink(&inner, e.p("home/.local/share/flatpak")).unwrap();
    let prof = e.p("profile.json");
    for (grant, below) in [(disk.as_str(), ""), ("host", "/run/host/root")] {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([grant]));
        for data in [e.p("home/.local/share"), format!("{}/data", outer), outer.clone()] {
            let o = e
                .cmd(&["--profile", &prof, "--print-bwrap-args=json"])
                .env("FLATPAK_USER_DIR", &outer)
                .env("XDG_DATA_HOME", &data)
                .output()
                .unwrap();
            let a = bwrap_args(&o);
            for d in ["", "/overrides", "/data", "/data/x"] {
                let d = format!("{}{}{}", below, outer, d);
                let by = seen(&a, &d);
                assert_eq!(by.0, "--tmpfs", "{} {} by {:?}: {:?}", data, d, by, a);
            }
            let x = format!("{}{}/x", below, disk);
            assert_eq!(seen(&a, &x).0, "--bind", "{:?}", a);
            let pin = format!("{}{}", below, above);
            assert_eq!(seen(&a, &pin), ("--bind", pin.as_str()), "{:?}", a);
        }
    }
}

/// flatnix cannot hide a directory whose name is not UTF-8, so the app does
/// not get write access to it.
#[test]
fn a_link_to_a_name_that_is_not_utf8_is_not_left_to_the_app() {
    use std::os::unix::ffi::OsStringExt;
    let Some(e) = Env::new("hidden-bytes") else { return };
    let disk = e.p("disk");
    let mut odd = format!("{}/", disk).into_bytes();
    odd.push(0xff);
    let odd = std::ffi::OsString::from_vec(odd);
    std::fs::create_dir_all(PathBuf::from(&odd).join("flatpak")).unwrap();
    std::fs::create_dir(e.p("disk/x")).unwrap();
    symlink(PathBuf::from(&odd).join("flatpak"), e.p("home/.local/share/flatpak")).unwrap();
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!([disk]));
    let said = cannot_hide(&e.dry(&[])).join("\n");
    assert!(said.contains("not UTF-8"), "{}", said);
    assert_eq!(e.access(&format!("{}/x", disk)), "read-only");
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": disk, "dest": "/srv/x", "mode": "rw" }]);
    });
    refused(&e.dry(&[]), 125, "not UTF-8", "bind");
}

/// An output of a launch that starts, for the cases above.
fn extra_ok() -> Output {
    Command::new("true").output().unwrap()
}

/// Flatpak's directory below $XDG_DATA_HOME is hidden when $FLATPAK_USER_DIR
/// names another one: the permission store is always in the first.
#[test]
fn both_flatpak_directories_are_hidden() {
    let Some(e) = Env::new("two-flatpak-dirs") else { return };
    let dirs = ["home/d/data/flatpak", "home/d/fp", "home/.local/share/flatpak"].map(|d| e.p(d));
    for d in &dirs {
        std::fs::create_dir_all(d).unwrap();
    }
    let binds = |mode: &str| json!([{ "src": "~/d", "dest": "/srv/h", "mode": mode }]);
    for (binds, grants) in [
        (binds("rw"), json!([])),
        (binds("ro"), json!([])),
        (json!([]), json!(["home"])),
    ] {
        e.profile(|v| {
            v["permissions"]["extraBinds"] = binds.clone();
            v["permissions"]["context"]["filesystems"] = grants.clone();
        });
        let o = e
            .cmd(&["--profile", &e.p("profile.json"), "--print-bwrap-args=json"])
            .env("XDG_DATA_HOME", e.p("home/d/data"))
            .env("FLATPAK_USER_DIR", &dirs[1])
            .output()
            .unwrap();
        assert!(o.status.success(), "{} {}: {}", binds, grants, stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let a: Vec<String> = v["bwrap"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        let home = binds == json!([]);
        for d in dirs.iter().filter(|d| home || d.contains("/d/")) {
            let at = if home {
                d.clone()
            } else {
                d.replacen(&e.p("home/d"), "/srv/h", 1)
            };
            assert_eq!(seen(&a, &at), ("--tmpfs", at.as_str()), "{} {}: {:?}", binds, grants, a);
        }
    }
}

/// The bwrap arguments of a cli dry run from `dir`, or its output when it
/// fails.
fn cli_dry(e: &Env, dir: &str) -> Result<Vec<String>, Output> {
    let prof = e.p("profile.json");
    let o = e
        .cmd(&["--profile", &prof, "--print-bwrap-args=json"])
        .current_dir(dir)
        .output()
        .unwrap();
    if !o.status.success() {
        return Err(o);
    }
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    Ok(v["bwrap"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect())
}

/// A cli `binds` entry of a parent of the runtime override directory gets
/// the same pins and mask as an extraBinds entry: else the tool could
/// write `flatnix/overrides/global`, which every app reads on its next
/// launch. With and without readOnly paths, read-write and read-only.
#[test]
fn cli_bind_of_a_parent_masks_the_override_dir() {
    let Some(e) = Env::new("climask") else { return };
    let proj = e.p("home/proj");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(e.p("home/.local/share/keep")).unwrap();
    for bind in [
        json!({ "src": "~/.local/share", "dest": "/srv/share", "mode": "rw" }),
        json!({ "src": "~/.local/share", "dest": "/srv/share", "mode": "rw", "readOnly": ["keep"] }),
        json!({ "src": "~/.local/share", "dest": "/srv/share", "mode": "ro" }),
    ] {
        e.cli_profile(|v| v["cli"]["binds"] = json!([bind.clone()]));
        let a = cli_dry(&e, &proj).unwrap_or_else(|o| panic!("{}: {}", bind, stderr(&o)));
        let ov = "/srv/share/flatnix/overrides";
        assert_eq!(seen(&a, ov), ("--tmpfs", ov), "{}: {:?}", bind, a);
        let pin = "/srv/share/flatnix";
        let opt = if bind["mode"] == "ro" {
            "--ro-bind-fd"
        } else {
            "--bind-fd"
        };
        assert_eq!(seen(&a, pin), (opt, pin), "{}: {:?}", bind, a);
        if bind["readOnly"].is_array() {
            let keep = "/srv/share/keep";
            assert_eq!(seen(&a, keep), ("--ro-bind-fd", keep), "{}: {:?}", bind, a);
        }
    }
}

/// The directories pinned above a hidden one are writable binds. They come
/// before the bind's readOnly paths: a pin over one of these would make it
/// writable again.
#[test]
fn cli_bind_pins_do_not_cover_read_only_paths() {
    let Some(e) = Env::new("clipins") else { return };
    let proj = e.p("home/proj");
    for d in ["home/proj", "home/.local/share/keep", "home/.local/share/flatnix/keep"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    for (keep, pins) in [
        ("share/keep", vec!["share", "share/flatnix"]),
        ("share/flatnix/keep", vec!["share", "share/flatnix"]),
        // the read-only path holds the hidden directory: nothing to pin in it
        ("share", vec!["share"]),
    ] {
        let bind = json!({ "src": "~/.local", "dest": "/srv/l", "mode": "rw", "readOnly": [keep] });
        e.cli_profile(|v| v["cli"]["binds"] = json!([bind.clone()]));
        let a = cli_dry(&e, &proj).unwrap_or_else(|o| panic!("{}: {}", bind, stderr(&o)));
        let keep = format!("/srv/l/{}", keep);
        assert_eq!(seen(&a, &keep), ("--ro-bind-fd", keep.as_str()), "{:?}", a);
        for p in pins {
            let p = format!("/srv/l/{}", p);
            assert_eq!(seen(&a, &p).1, p, "{} can be renamed: {:?}", p, a);
        }
        for hidden in ["flatnix/overrides", "flatpak"] {
            let hidden = format!("/srv/l/share/{}", hidden);
            assert_eq!(seen(&a, &hidden), ("--tmpfs", hidden.as_str()), "{:?}", a);
        }
    }
}

/// The project's protected paths stay read-only wherever a read-write
/// `binds` entry or filesystem grant shows the project again, and the
/// directories above them cannot be renamed.
#[test]
fn cli_project_stays_protected_in_every_writable_mount() {
    let Some(e) = Env::new("cliparent") else { return };
    // in a plain directory, next to a hidden one, and in ~/.config, whose
    // grants are mounted a second time in the private home
    let plain = "src/g/proj";
    let beside = ".local/share/g/proj";
    let config = ".config/g/proj";
    for p in [plain, beside, config] {
        e.put(&format!("home/{}/.git/config", p), "[core]\n");
        e.put(&format!("home/{}/.envrc", p), "x\n");
    }
    let private = e.p("home/.var/cli/my-agent");
    let bind = |src: &str, dest: &str| json!({ "binds": [{ "src": src, "dest": dest, "mode": "rw" }] });
    let grant = |fs: &str| json!({ "grant": fs });
    // the setting, the project, where it is shown, and the directories
    // above it that the setting makes writable
    let cases = [
        (
            bind(&e.p("home/src"), &e.p("home/src")),
            plain,
            e.p("home/src/g/proj"),
            vec![e.p("home/src/g")],
        ),
        (
            bind("~/src", "/srv/x"),
            plain,
            "/srv/x/g/proj".into(),
            vec!["/srv/x/g".into()],
        ),
        (bind("~/src/g/proj", "/srv/x"), plain, "/srv/x".into(), vec![]),
        (
            bind("~/.local", "/srv/x"),
            beside,
            "/srv/x/share/g/proj".into(),
            ["share", "share/g", "share/flatnix"]
                .map(|d| format!("/srv/x/{}", d))
                .to_vec(),
        ),
        (grant("~/src"), plain, e.p("home/src/g/proj"), vec![e.p("home/src/g")]),
        (
            grant("home"),
            plain,
            e.p("home/src/g/proj"),
            vec![e.p("home/src"), e.p("home/src/g")],
        ),
        (grant("xdg-config/g"), config, e.p("home/.config/g/proj"), vec![]),
        (
            grant("xdg-config/g"),
            config,
            format!("{}/.config/g/proj", private),
            vec![],
        ),
    ];
    for (set, project, shown, above) in cases {
        e.cli_profile(|v| {
            v["cli"]["project"]["readOnly"] = json!(["masked"]);
            if let Some(b) = set.get("binds") {
                v["cli"]["binds"] = b.clone();
            }
            if let Some(g) = set.get("grant") {
                v["permissions"]["context"]["filesystems"] = json!([g]);
            }
        });
        let a = cli_dry(&e, &e.p(&format!("home/{}", project))).unwrap_or_else(|o| panic!("{}: {}", set, stderr(&o)));
        for (rel, opt) in [
            (".envrc", "--ro-bind-fd"),
            (".git/config", "--ro-bind-fd"),
            ("masked", "--remount-ro"),
        ] {
            let p = format!("{}/{}", shown, rel);
            assert_eq!(seen(&a, &p), (opt, p.as_str()), "{} in {}: {:?}", rel, set, a);
        }
        // mount points, so that they cannot be renamed
        for d in above.into_iter().chain([format!("{}/.git", shown), shown]) {
            assert_eq!(seen(&a, &d).1, d, "{} can be renamed in {}: {:?}", d, set, a);
        }
    }
    // read-only, or beside the project: bound as before
    std::fs::create_dir_all(e.p("home/other")).unwrap();
    for (from, mode) in [("~/src", "ro"), ("~/other", "rw")] {
        e.cli_profile(|v| v["cli"]["binds"] = json!([{ "src": from, "dest": "/srv/src", "mode": mode }]));
        let a = cli_dry(&e, &e.p("home/src/g/proj")).unwrap_or_else(|o| panic!("{}", stderr(&o)));
        assert!(!a.iter().any(|x| x.starts_with("/srv/src/")), "{:?}", a);
    }
}

/// When `$HOME` is not the home of the user database, the rules for the home
/// directory and the sandboxes' data hold for both: the other launches keep
/// their data below the second. For an extraBinds entry, a cli `binds` entry
/// and the project.
#[test]
fn the_passwd_home_is_a_home_too() {
    let Some(e) = Env::new("pwhome") else { return };
    let home2 = e.p("home2");
    for d in ["home2", "home/proj", "home/.var/cli/x"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    let prof = e.p("profile.json");
    let run = |dir: &str| {
        e.cmd(&["--profile", &prof, "--print-bwrap-args=json"])
            .env("HOME", &home2)
            .env("XDG_DATA_HOME", format!("{}/.local/share", home2))
            .env("XDG_CONFIG_HOME", format!("{}/.config", home2))
            .env("XDG_CACHE_HOME", format!("{}/.cache", home2))
            .current_dir(dir)
            .output()
            .unwrap()
    };
    let bind = |src: &str| json!([{ "src": e.p(src), "dest": "/srv/x", "mode": "rw" }]);
    for (src, ok) in [
        ("home", false),
        ("home/.var", false),
        ("home/.var/app", false),
        ("home/Documents", true),
    ] {
        e.profile(|v| v["permissions"]["extraBinds"] = bind(src));
        let o = run(&home2);
        if ok {
            assert!(o.status.success(), "{}: {}", src, stderr(&o));
        } else {
            refused(&o, 125, "never bound", src);
        }
    }
    for (src, why) in [
        ("home", Some("your home directory")),
        ("home/.var/cli/x", Some("sandbox data")),
        ("home/Documents", None),
    ] {
        e.cli_profile(|v| v["cli"]["binds"] = bind(src));
        let o = run(&e.p("home/proj"));
        match why {
            Some(why) => refused(&o, 125, why, src),
            None => assert!(o.status.success(), "{}: {}", src, stderr(&o)),
        }
    }
    e.cli_profile(|_| {});
    refused(&run(&e.home()), 125, "refusing project root", "the passwd home");
    refused(&run(&e.p("home/.var/cli/x")), 125, "sandbox data", "its sandbox data");
}

/// The apps' data and the cli homes below the passwd home are hidden below
/// /run/host/root too, also when no grant shows them at their own path.
#[test]
fn host_root_hides_the_data_below_the_passwd_home() {
    let Some(e) = Env::new("pwhome-root") else { return };
    let home2 = e.p("home2");
    for d in ["home2", "home/.var/app/org.example.Other", "home/.var/cli/tool"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    for grants in [json!(["host-root"]), json!(["host-root:ro"])] {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = grants.clone());
        let o = e
            .cmd(&["--profile", &e.p("profile.json"), "--print-bwrap-args=json"])
            .env("HOME", &home2)
            .env("XDG_DATA_HOME", format!("{}/.local/share", home2))
            .output()
            .unwrap();
        let a = bwrap_args(&o);
        for d in ["app", "cli"] {
            let h = format!("/run/host/root{}/{}", e.p("home/.var"), d);
            assert_eq!(seen(&a, &h), ("--tmpfs", h.as_str()), "{}: {:?}", grants, a);
        }
    }
}

/// A cli project root at, in or above a directory every sandbox hides
/// (the runtime override directory, Flatpak's user directory) is refused:
/// the root is bound read-write below the exports that hide them.
#[test]
fn cli_project_root_never_shows_a_hidden_dir() {
    let Some(e) = Env::new("cliroot") else { return };
    e.cli_profile(|_| {});
    for rel in [
        "home/.local",
        "home/.local/share",
        "home/.local/share/flatnix",
        "home/.local/share/flatnix/overrides",
        "fp-user",
        "fp-user/overrides",
    ] {
        let dir = e.p(rel);
        let o = cli_dry(&e, &dir).expect_err(rel);
        refused(&o, 125, "refusing project root", rel);
    }
    let ok = e.p("home/.local/share/proj");
    std::fs::create_dir_all(&ok).unwrap();
    assert!(cli_dry(&e, &ok).is_ok());
}

/// Every extraBinds rule refuses the launch with 125 and says why; an
/// ordinary bind passes.
#[test]
fn extra_bind_refusals() {
    let Some(e) = Env::new("binds") else { return };
    let home = e.home();
    let rt = e.rt();
    std::fs::create_dir_all(format!("{}/.flatpak/1", rt)).unwrap();
    std::fs::write(format!("{}/bus", rt), "").unwrap();
    std::fs::create_dir_all(format!("{}/.var/app/org.example.Other", home)).unwrap();
    for (name, target) in [
        ("fp", format!("{}/.flatpak", rt)),
        ("bus", format!("{}/bus", rt)),
        ("rt", rt.clone()),
        ("proc", "/proc/self".to_string()),
        ("other", format!("{}/.var/app/org.example.Other", home)),
    ] {
        symlink(&target, format!("{}/link-{}", home, name)).unwrap();
    }
    let not_in_closure = format!("{}/bin", e.s.b);
    let uid = uid();
    let fp_rt = format!("/run/user/{}/.flatpak", uid);
    let cases: Vec<(Value, &str)> = vec![
        (
            json!({ "src": "~/Documents", "dest": "/", "mode": "ro" }),
            "destination / is forbidden",
        ),
        (
            json!({ "src": "~/Documents", "dest": "/proc/x", "mode": "ro" }),
            "destination /proc/x is forbidden",
        ),
        (
            json!({ "src": "~/Documents", "dest": "/run/host/x", "mode": "ro" }),
            "destination /run/host/x is forbidden",
        ),
        (
            json!({ "src": "~/Documents", "dest": "/.flatpak-info", "mode": "ro" }),
            "destination /.flatpak-info is forbidden",
        ),
        (
            json!({ "src": "~/Documents", "dest": "$XDG_RUNTIME_DIR/.flatpak", "mode": "ro" }),
            &fp_rt,
        ),
        (
            json!({ "src": "~/Documents", "dest": not_in_closure, "mode": "ro" }),
            "under /nix is forbidden",
        ),
        (
            json!({ "src": "/dev/null", "dest": "/tmp/null", "mode": "dev" }),
            "mode dev is only allowed for /dev/*",
        ),
        (json!({ "src": "~/link-fp", "mode": "ro" }), "never bound"),
        (
            json!({ "src": "~/link-bus", "dest": "/srv/bus", "mode": "rw" }),
            "never bound",
        ),
        (
            json!({ "src": "~/link-rt", "dest": "/srv/rt", "mode": "ro" }),
            "never bound",
        ),
        (
            json!({ "src": "~/link-proc", "dest": "/srv/p", "mode": "ro" }),
            "never bound",
        ),
        (
            json!({ "src": "~/link-other", "dest": "/srv/o", "mode": "ro" }),
            "never bound",
        ),
        (
            json!({ "src": "~/.local/share/flatnix/overrides", "dest": "/srv/ov", "mode": "ro" }),
            "permission override directory",
        ),
    ];
    for (bind, msg) in cases {
        e.profile(|v| v["permissions"]["extraBinds"] = json!([bind.clone()]));
        refused(&e.dry(&[]), 125, msg, &bind.to_string());
    }
    // the positive control
    e.profile(|v| v["permissions"]["extraBinds"] = json!([{ "src": "~/Documents", "mode": "ro" }]));
    let docs = format!("{}/Documents", home);
    let a = e.args(&[]);
    assert!(find(&a, &["--ro-bind", &docs, &docs]).is_some(), "{:?}", a);
}

fn uid() -> u32 {
    // SAFETY: trivial syscall.
    unsafe { libc::getuid() }
}

/// The command must resolve into the store closure (profile-schema.md 2):
/// relative names, host paths, `..` out of a closure path, paths outside
/// the closure and a wrapper outside it are refused (125); a missing
/// program is 127.
#[test]
fn command_resolution_refusals() {
    let Some(e) = Env::new("command") else { return };
    let (a, a_exe, b, b_exe) = (&e.s.a, &e.s.a_exe, &e.s.b, &e.s.b_exe);
    let a_name = a_exe.rsplit('/').next().unwrap();
    let b_base = b.strip_prefix("/nix/store/").unwrap();
    let b_rel = b_exe.strip_prefix(b.as_str()).unwrap();
    let escape = format!("{}/../{}{}", a, b_base, b_rel);
    for (cmd, code, msg) in [
        ("rel/bin/x", 125, "must be absolute or a bare name"),
        ("/usr/bin/env", 125, "not a store path"),
        (escape.as_str(), 125, "not in storeClosure"),
        (b_exe.as_str(), 125, "not in storeClosure"),
        ("no-such-program", 127, "command not found in command.path"),
    ] {
        refused(&e.dry(&[cmd]), code, msg, cmd);
    }
    let missing = format!("{}/bin/no-such-program", a);
    refused(&e.dry(&[&missing]), 127, "no such file", &missing);
    // accepted: a bare name found in command.path, and the absolute path
    for cmd in [a_name, a_exe.as_str()] {
        let args = e.args(&[cmd, "--flag"]);
        assert_eq!(&args[args.len() - 2..], [a_exe.as_str(), "--flag"], "{}", cmd);
    }
    // the default command
    let args = e.args(&[]);
    assert_eq!(args.last().unwrap(), a_exe);
    // command.wrapper goes in front of the group's own programs, and must
    // be in the closure too
    e.profile(|v| v["command"]["wrapper"] = json!([b_exe]));
    refused(&e.dry(&[a_exe]), 125, "refusing command.wrapper", "wrapper outside");
    let w1 = format!("{}/share/w", a);
    e.profile(|v| v["command"]["wrapper"] = json!([a_exe, w1]));
    let args = e.args(&[a_exe, "--flag"]);
    assert_eq!(&args[args.len() - 4..], [a_exe.as_str(), &w1, a_exe.as_str(), "--flag"]);
}

/// Persist paths from a (runtime) override file never leave the app's
/// data directory: `..` entries are skipped with a warning, the launch
/// goes on, and nothing at ~/.ssh or /etc is bound.
#[test]
fn persist_paths_never_leave_the_app_dir() {
    let Some(e) = Env::new("persist") else { return };
    e.profile(|v| v["options"]["runtimeOverrides"] = json!(true));
    e.put(
        &format!("home/.local/share/flatnix/overrides/{}", APP),
        "[Context]\npersistent=../.ssh;../../etc;a/../../b;.mozilla;\n",
    );
    let o = e.dry(&[]);
    assert!(o.status.success(), "{}", stderr(&o));
    let err = stderr(&o);
    assert!(err.contains("'..' not supported"), "{}", err);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let a: Vec<&str> = v["bwrap"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    let persist: Vec<String> = a
        .windows(3)
        .filter(|w| w[0] == "--bind-fd" && w[1].starts_with("{fd:persist:"))
        .map(|w| format!("{} {}", w[1], w[2]))
        .collect();
    assert_eq!(
        persist,
        vec![format!("{{fd:persist:.mozilla}} {}/.mozilla", e.home())],
        "{:?}",
        a
    );
    let parent = e.root.to_str().unwrap();
    for bad in [format!("{}/.ssh", parent), "/etc".into(), format!("{}/b", parent)] {
        assert!(!a.contains(&bad.as_str()), "{} bound: {:?}", bad, a);
    }
}

/// A persistent directory is mounted where the app finds it. A link of the
/// real home on the way there counts only if the sandbox has it too.
#[test]
fn a_persistent_directory_is_where_the_app_looks() {
    let Some(e) = Env::new("persist-link") else { return };
    for d in ["home/dotfiles/config/foo", "disk/moz"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    let links = [
        ("home/.config", ".config/x"),
        ("home/.mozilla", ".mozilla/firefox"),
        ("home/.a", ".a/b/c"),
    ];
    let at = |grants: Value, persist: &str| {
        e.profile(|v| {
            v["permissions"]["context"]["filesystems"] = grants.clone();
            v["permissions"]["context"]["persistent"] = json!([persist]);
        });
        let a = e.args(&[]);
        let fd = format!("{{fd:persist:{}}}", persist);
        let i = a.iter().position(|x| *x == fd).unwrap_or_else(|| panic!("{:?}", a));
        (a[i + 1].clone(), a)
    };
    for to in [
        "home/dotfiles/config",
        "disk/moz",
        "home/dotfiles/missing",
        "disk/missing/b",
    ] {
        for (link, persist) in links {
            symlink(e.p(to), e.p(link)).unwrap();
            let want = format!("{}/{}", e.home(), persist);
            for grants in [json!([]), json!([e.p("disk")]), json!(["~/dotfiles"])] {
                assert_eq!(at(grants.clone(), persist).0, want, "{} -> {}, {}", link, to, grants);
            }
            std::fs::remove_file(e.p(link)).unwrap();
        }
    }
    // a grant brings the link along, and the app follows it
    symlink("dotfiles/config", e.p("home/.config")).unwrap();
    let (dest, a) = at(json!(["~/.config/foo"]), ".config/x");
    let link = e.p("home/.config");
    assert!(a.windows(3).any(|w| w[0] == "--symlink" && w[2] == link), "{:?}", a);
    assert_eq!(dest, e.p("home/dotfiles/config/x"));
    // so does a grant of the directory that holds the link
    std::fs::create_dir(e.p("home/dir")).unwrap();
    symlink(e.p("disk/moz"), e.p("home/dir/l")).unwrap();
    assert_eq!(at(json!(["~/dir"]), "dir/l/x").0, e.p("disk/moz/x"));
    // the home is a link: mounted at its real path, as the home is
    std::fs::rename(e.home(), e.p("real")).unwrap();
    symlink("real", e.home()).unwrap();
    assert_eq!(at(json!([]), ".config/x").0, e.p("real/.config/x"));
    assert_eq!(at(json!([]), ".y").0, e.p("real/.y"));
}

/// The persistent directory itself is a link in the real home and a grant
/// brings the link along. bwrap cannot make the link where the directory is
/// mounted, so it is mounted where the link leads.
#[test]
fn a_persistent_directory_that_is_a_link_is_where_it_leads() {
    let Some(e) = Env::new("persist-is-link") else { return };
    let link = e.p("home/.config");
    let set = |v: &mut Value| {
        v["permissions"]["context"]["filesystems"] = json!(["~/.config/foo"]);
        v["permissions"]["context"]["persistent"] = json!([".config"]);
    };
    for d in ["home/dotfiles/config/foo", "disk/config/foo", "home/foo"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    symlink("dotfiles/config", e.p("home/second")).unwrap();
    let dest = |a: &[String]| {
        let i = a.iter().position(|x| x == "{fd:persist:.config}").unwrap();
        a[i + 1].clone()
    };
    for (to, real) in [
        ("dotfiles/config", "home/dotfiles/config"),
        ("../disk/config", "disk/config"),
        ("second", "home/dotfiles/config"),
    ] {
        symlink(to, &link).unwrap();
        let o = launch(&e, &[], &set);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(!stderr(&o).contains("symbolic link"), "{}", stderr(&o));
        let a = e.args(&[]);
        assert!(a.windows(3).any(|w| w[0] == "--symlink" && w[2] == link), "{:?}", a);
        assert_eq!(dest(&a), e.p(real), "{}", to);
        // the grant is on top of it
        let foo = e.p(&format!("{}/foo", real));
        assert_eq!(seen(&a, &foo).1, foo, "{}: {:?}", to, a);
        std::fs::remove_file(&link).unwrap();
    }
    // the directory would cover the home there: the app gets it without the
    // link
    symlink(".", &link).unwrap();
    let o = launch(&e, &[], &set);
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    assert!(stderr(&o).contains("does not see the link"), "{}", stderr(&o));
    let a = e.args(&[]);
    assert!(!a.windows(3).any(|w| w[0] == "--symlink" && w[2] == link), "{:?}", a);
    assert_eq!(dest(&a), link);
    assert_eq!(seen(&a, &e.p("home/foo")).1, e.p("home/foo"), "{:?}", a);
}

/// The app always gets its own data directory, at more than one place. What
/// a link to a hidden directory leads to in it is hidden at each.
#[test]
fn a_link_into_the_apps_own_directory_is_hidden() {
    let Some(e) = Env::new("hidden-own") else { return };
    let set = |v: &mut Value| v["permissions"]["context"]["persistent"] = json!([".keep"]);
    let own = e.p(&format!("home/.var/app/{}", APP));
    let tool = e.p("home/.var/cli/my-agent");
    std::fs::create_dir(e.p("home/.local/share/flatpak")).unwrap();
    let plain = {
        launch(&e, &[], &set);
        e.args(&[])
    };
    for at in [".local/share/flatpak", ".local/share/flatnix/overrides", ".var/cli"] {
        let at = e.p(&format!("home/{}", at));
        let _ = std::fs::remove_dir_all(&at);
        for (to, also) in [
            ("data/sub/d", "/var/data/sub/d".to_string()),
            ("config/d", "/var/config/d".to_string()),
            ("cache/tmp/d", "/var/tmp/d".to_string()),
            (".keep/sub/d", e.p("home/.keep/sub/d")),
        ] {
            let real = format!("{}/{}", own, to);
            for exists in [true, false] {
                let _ = std::fs::remove_dir_all(&real);
                if exists {
                    std::fs::create_dir_all(&real).unwrap();
                }
                symlink(&real, &at).unwrap();
                let what = format!("{} -> {} ({})", at, to, exists);
                let o = launch(&e, &[], &set);
                assert_eq!(o.status.code(), Some(0), "{}: {}", what, stderr(&o));
                assert!(std::path::Path::new(&real).is_dir(), "{}: not created", what);
                let a = e.args(&[]);
                for place in [&real, &also] {
                    assert_eq!(seen(&a, place), ("--tmpfs", place.as_str()), "{}: {:?}", what, a);
                    // the app cannot move the directory above it away
                    let above = place.strip_suffix("/d").unwrap();
                    let mount = seen(&a, above);
                    assert!(mount.1 == above && mount.0 != "--tmpfs", "{}: {:?}", what, a);
                }
                std::fs::remove_file(&at).unwrap();
            }
        }
        // the app could replace a link on the way there
        symlink(e.p("disk"), format!("{}/data/l", own)).unwrap();
        std::fs::create_dir_all(e.p("disk/d")).unwrap();
        symlink(format!("{}/data/l/d", own), &at).unwrap();
        refused(&launch(&e, &[], &set), 125, "data/l is a symbolic link", &at);
        // with the whole home it could do that anyway (6.3)
        let o = launch(&e, &[], &|v| {
            v["permissions"]["context"]["filesystems"] = json!(["home"])
        });
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(cannot_hide(&o).len(), 1, "{}", stderr(&o));
        std::fs::remove_file(&at).unwrap();
        // a mask would hide the app's data
        for to in ["", "/data", "/.keep", "/cache"] {
            symlink(format!("{}{}", own, to), &at).unwrap();
            refused(&launch(&e, &[], &set), 125, "where this app keeps its data", &at);
            std::fs::remove_file(&at).unwrap();
        }
        std::fs::remove_file(format!("{}/data/l", own)).unwrap();
        std::fs::create_dir(&at).unwrap();
    }
    // one in the other: what keeps the inner one in its place does not show
    // the outer one
    let (outer, inner) = (e.p("home/.var/cli"), e.p("home/.local/share/flatpak"));
    let real = format!("{}/data/sub/d", own);
    std::fs::create_dir_all(format!("{}/x/fp", real)).unwrap();
    for (to, at) in [(real.clone(), &outer), (format!("{}/x/fp", real), &inner)] {
        std::fs::remove_dir(at).unwrap();
        symlink(to, at).unwrap();
    }
    e.profile(set);
    let a = e.args(&[]);
    for place in [real.as_str(), "/var/data/sub/d"] {
        for place in [place.to_string(), format!("{}/x/fp", place)] {
            assert_eq!(seen(&a, &place).0, "--tmpfs", "{}: {:?}", place, a);
        }
    }
    for at in [&outer, &inner] {
        std::fs::remove_file(at).unwrap();
        std::fs::create_dir(at).unwrap();
    }
    // other links in it change nothing
    std::fs::remove_dir_all(format!("{}/data", own)).unwrap();
    symlink(e.p("disk"), e.p("home/.local/share/other")).unwrap();
    std::fs::create_dir_all(format!("{}/data", own)).unwrap();
    symlink(e.p("disk"), format!("{}/data/l", own)).unwrap();
    launch(&e, &[], &set);
    assert_eq!(e.args(&[]), plain);

    // the same for a tool
    e.cli_profile(|_| {});
    for at in [".local/share/flatpak", ".var/app"] {
        let at = e.p(&format!("home/{}", at));
        let real = format!("{}/.config/sub/d", tool);
        std::fs::create_dir_all(&real).unwrap();
        std::fs::remove_dir_all(&at).unwrap();
        symlink(&real, &at).unwrap();
        let a = cli_dry(&e, &e.p("disk")).unwrap_or_else(|o| panic!("{}", stderr(&o)));
        assert_eq!(seen(&a, &real), ("--tmpfs", real.as_str()), "{}: {:?}", at, a);
        std::fs::remove_file(&at).unwrap();
        symlink(&tool, &at).unwrap();
        refused(
            &cli_dry(&e, &e.p("disk")).unwrap_err(),
            125,
            "where this app keeps its data",
            &at,
        );
        std::fs::remove_file(&at).unwrap();
        std::fs::create_dir(&at).unwrap();
    }
}

/// What a program in place of bwrap got.
struct Got {
    out: Output,
    args: Vec<String>,
    /// What each of its file descriptors is.
    fds: std::collections::HashMap<String, String>,
}

/// A launch of `profile.json` in which each of `dirs` becomes a link to the
/// directory `keys` after the launcher's checks and before bwrap mounts
/// anything, as an app that already runs could do it. The directory itself is
/// at `<dir>.old` then. `bwrap` runs after that.
fn launch_swapped(e: &Env, dirs: &[&str], bwrap: Option<&str>, args: &[&str], cwd: &str) -> Got {
    let stub = e.p("swap");
    let prof = e.p("profile.json");
    let mut script = format!("#!/bin/sh\nPATH={}\n", std::env::var("PATH").unwrap());
    for d in dirs {
        script += &format!("mv {0} {0}.old\nln -s {1} {0}\n", d, e.p("keys"));
    }
    script += &format!(
        "cat /proc/self/fd/$2 > {0}/args\n\
         for f in /proc/$$/fd/*; do echo \"${{f##*/}} $(readlink $f)\"; done > {0}/fds\n",
        e.p("")
    );
    script += &bwrap.map(|b| format!("exec {} \"$@\"\n", b)).unwrap_or_default();
    std::fs::write(&stub, script).unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut v: Value = serde_json::from_slice(&std::fs::read(&prof).unwrap()).unwrap();
    v["tools"]["bwrap"] = json!(stub);
    v["options"]["systemdScope"] = json!(false);
    std::fs::write(&prof, v.to_string()).unwrap();
    let out = e
        .cmd(&[&["--profile", prof.as_str()], args].concat())
        .current_dir(cwd)
        .output()
        .unwrap();
    for d in dirs {
        assert!(std::fs::read_link(d).is_ok(), "{} was not swapped: {}", d, stderr(&out));
        std::fs::remove_file(d).unwrap();
        std::fs::rename(format!("{}.old", d), d).unwrap();
    }
    let args = std::fs::read_to_string(e.p("args")).unwrap();
    let fds = std::fs::read_to_string(e.p("fds")).unwrap();
    Got {
        out,
        args: args.split_terminator('\0').map(str::to_string).collect(),
        fds: fds
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(n, to)| (n.to_string(), to.to_string()))
            .collect(),
    }
}

/// The directories above a hidden one are mounted over themselves. The app
/// that owns them may run already and put a link in the place of one after
/// the checks. So bwrap gets each as an open file and never as a path.
#[test]
fn a_directory_above_a_hidden_one_is_mounted_as_it_was_checked() {
    let Some(e) = Env::new("pins-by-fd") else { return };
    let own = e.p(&format!("home/.var/app/{}", APP));
    let share = e.p("home/.local/share");
    let (above, fonts) = (format!("{}/data/s", own), format!("{}/fonts/s", share));
    let flatnix = format!("{}/flatnix", share);
    for d in [
        &above,
        &fonts,
        &e.p("keys"),
        &e.p("home/proj"),
        &e.p("home/.local/share/keep"),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    // the mount of `dir` at `dest` is of the directory that was checked
    let check = |g: &Got, dir: &str, dest: &str, opt: &str| {
        let i = g
            .args
            .windows(3)
            .rposition(|w| w[0].contains("bind") && w[2] == dest)
            .unwrap_or_else(|| panic!("nothing at {}: {:?}", dest, g.args));
        assert_eq!(g.args[i], opt, "{} is bound by path: {:?}", dest, &g.args[i..i + 3]);
        assert_eq!(g.fds.get(&g.args[i + 1]), Some(&format!("{}.old", dir)), "{}", dest);
        assert!(!g.args.windows(2).any(|w| w[0].contains("bind") && w[1] == dir));
    };
    // the app's own data
    for at in [".local/share/flatpak", ".var/cli"] {
        let at = e.p(&format!("home/{}", at));
        let _ = std::fs::remove_dir_all(&at);
        symlink(format!("{}/d", above), &at).unwrap();
        for grants in [json!([]), json!(["home"]), json!(["host-root"])] {
            e.profile(|v| v["permissions"]["context"]["filesystems"] = grants.clone());
            let g = launch_swapped(&e, &[&above], None, &[], &e.home());
            assert_eq!(g.out.status.code(), Some(0), "{}", stderr(&g.out));
            check(&g, &above, "/var/data/s", "--bind-fd");
            check(&g, &above, &above, "--bind-fd");
            if grants == json!(["host-root"]) {
                // all data of apps is hidden there
                let there = format!("/run/host/root{}", above);
                let dir = format!("/run/host/root{}", e.p("home/.var/app"));
                assert_eq!(seen(&g.args, &there), ("--tmpfs", dir.as_str()), "{:?}", g.args);
            }
        }
        std::fs::remove_file(&at).unwrap();
        std::fs::create_dir(&at).unwrap();
    }
    // the fonts, which another app may be able to write
    let at = format!("{}/flatpak", share);
    std::fs::remove_dir(&at).unwrap();
    symlink(format!("{}/d", fonts), &at).unwrap();
    std::fs::create_dir(format!("{}/d", fonts)).unwrap();
    e.profile(|_| {});
    let g = launch_swapped(&e, &[&fonts], None, &[], &e.home());
    check(&g, &fonts, "/run/host/user-fonts/s", "--ro-bind-fd");
    std::fs::remove_file(&at).unwrap();
    // extraBinds and cli binds
    for (mode, opt) in [("rw", "--bind-fd"), ("ro", "--ro-bind-fd")] {
        e.profile(|v| {
            v["permissions"]["extraBinds"] = json!([{ "src": "~/.local", "dest": "/srv/l", "mode": mode }]);
        });
        let g = launch_swapped(&e, &[&flatnix], None, &[], &e.home());
        check(&g, &flatnix, "/srv/l/share/flatnix", opt);
    }
    for (mode, opt) in [("rw", "--bind-fd"), ("ro", "--ro-bind-fd")] {
        e.cli_profile(|v| {
            v["cli"]["binds"] = json!([{ "src": "~/.local", "dest": "/srv/l", "mode": mode }]);
        });
        let g = launch_swapped(&e, &[&flatnix], None, &[], &e.p("home/proj"));
        check(&g, &flatnix, "/srv/l/share/flatnix", opt);
    }
}

/// Every directory above a hidden one is opened before it is mounted over
/// itself. The app does not start if one cannot be opened: it could move that
/// one away. Here the launch may not open as many files as there are
/// directories.
#[test]
fn a_directory_above_a_hidden_one_that_cannot_be_opened_refuses_the_start() {
    let Some(e) = Env::new("pin-fails") else { return };
    let own = e.p(&format!("home/.var/app/{}", APP));
    let deep = format!("{}/data{}", own, "/s".repeat(200));
    std::fs::create_dir_all(&deep).unwrap();
    symlink(&deep, e.p("home/.local/share/flatpak")).unwrap();
    let o = launch(&e, &[], &|_| {});
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let mut c = e.cmd(&["--profile", &e.p("profile.json")]);
    limit_files(&mut c, 128, true);
    refused(
        &c.output().unwrap(),
        125,
        "This app could move a directory that flatnix hides",
        "",
    );
}

/// The real bwrap for a launch that starts the app, whose closure the profile
/// gets.
fn real_bwrap(e: &Env) -> Option<String> {
    let Ok(bwrap) = std::env::var("FLATNIX_TEST_BWRAP") else {
        common::skip("FLATNIX_TEST_BWRAP not set");
        return None;
    };
    assert!(e.s.a_exe.ends_with("/sh"), "no shell from the store in PATH");
    let o = Command::new("nix-store").args(["-qR", &e.s.a]).output().unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    std::fs::write(e.p("closure"), &o.stdout).unwrap();
    Some(bwrap)
}

/// The same with a real bwrap: the app does not get the directory that the
/// link leads to.
#[test]
fn a_link_that_appears_above_a_hidden_directory_is_not_followed() {
    let Some(e) = Env::new("swapped") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    e.put("keys/share/id", "secret\n");
    e.put("keys/id", "secret\n");
    e.put("home/.local/share/id", "mine\n");
    std::fs::create_dir_all(e.p("keys/share/flatnix/overrides")).unwrap();
    let app = |script: &str, dirs: &[&str]| {
        launch_swapped(
            &e,
            dirs,
            Some(&bwrap),
            &["--", e.s.a_exe.as_str(), "-c", script],
            &e.home(),
        )
        .out
    };
    let unchanged = || {
        for id in ["keys/share/id", "keys/id"] {
            assert_eq!(std::fs::read_to_string(e.p(id)).unwrap(), "secret\n");
        }
    };
    // above the source of a bind: the app gets the directory that was there
    let script = "read -r l < /srv/l/share/id; echo \"$l\"; echo x > /srv/l/share/new";
    for mode in ["rw", "ro"] {
        e.profile(|v| {
            v["permissions"]["extraBinds"] = json!([{ "src": "~/.local", "dest": "/srv/l", "mode": mode }]);
        });
        let o = app(script, &[&e.p("home/.local")]);
        assert_eq!(stdout(&o), "mine\n", "{}", stderr(&o));
        assert!(!std::path::Path::new(&e.p("keys/share/new")).exists());
        unchanged();
    }
    // bwrap takes the source of this one by its path
    e.profile(|v| {
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.local", "dest": "/dev/l", "mode": "dev" }]);
    });
    let script = "read -r l < /dev/l/share/id; echo \"$l\"";
    let o = app(script, &[]);
    assert_eq!(stdout(&o), "mine\n", "{}", stderr(&o));
    let o = app(script, &[&e.p("home/.local")]);
    refused(&o, 126, "/dev/l changed while the app was starting", "dev");
    unchanged();
    // in the app's own data: it does not start
    let above = e.p(&format!("home/.var/app/{}/data/s", APP));
    std::fs::create_dir_all(format!("{}/d", above)).unwrap();
    // the bind has created it
    std::fs::remove_dir(e.p("home/.local/share/flatpak")).unwrap();
    symlink(format!("{}/d", above), e.p("home/.local/share/flatpak")).unwrap();
    e.profile(|_| {});
    let script = "echo started; echo x >> /var/data/s/id";
    let o = app(script, &[]);
    assert_eq!(stdout(&o), "started\n", "{}", stderr(&o));
    let o = app(script, &[&above]);
    assert_eq!(stdout(&o), "", "{}", stderr(&o));
    assert!(!o.status.success());
    unchanged();
}

/// bwrap looks up the place of a mount by its path. Another program that can
/// write the directory above may change where that leads while bwrap runs. The
/// app does not start then. Here one mount after the other gets another place
/// on bwrap's command line instead.
#[test]
fn a_mount_that_lands_elsewhere_ends_the_start() {
    let Some(e) = Env::new("elsewhere") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    let (inner, other) = (e.p("home/proj/in"), e.p("home/proj/other"));
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let wrapper = e.p("other-place");
    let app = |to: &str, nth: usize| {
        common::bwrap_with(&wrapper, &bwrap, "", (&inner, to, nth));
        let args = ["--", e.s.a_exe.as_str(), "-c", "echo started"];
        launch_swapped(&e, &[], Some(&wrapper), &args, &e.p("home/proj"))
    };
    let check = |what: &str| {
        let got = app(&inner, 1);
        assert_eq!(stdout(&got.out), "started\n", "{}: {}", what, stderr(&got.out));
        let times = got.args.iter().filter(|a| **a == inner).count();
        assert!(times > 0, "{}: {:?}", what, got.args);
        for nth in 1..=times {
            let o = app(&other, nth).out;
            refused(&o, 126, &format!("{} changed while the app was starting", inner), what);
            assert!(stderr(&o).contains("Start the app again"), "{}", stderr(&o));
        }
    };
    let grants = json!(["~/proj", "~/proj/in:ro"]);
    let binds = json!([
        { "src": "~/proj", "mode": "rw" },
        { "src": "~/proj/other", "dest": "~/proj/in", "mode": "rw" },
    ]);
    e.profile(|v| v["permissions"]["context"]["filesystems"] = grants.clone());
    check("two grants");
    e.profile(|v| v["permissions"]["extraBinds"] = binds.clone());
    check("extraBinds");
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = grants;
        v["permissions"]["extraBinds"] = json!([binds[1]]);
    });
    check("extraBinds over a grant");
    // the directory of the link's target is there only for the mounts in it
    std::os::unix::fs::symlink("proj", e.p("home/link")).unwrap();
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["~/link/in"]);
        v["permissions"]["extraBinds"] = json!([{ "src": "~/proj/other", "dest": "~/link/in", "mode": "rw" }]);
    });
    let o = app(&inner, 1).out;
    assert_eq!(stdout(&o), "started\n", "over a grant behind a link: {}", stderr(&o));
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["~/link/in"]);
        v["permissions"]["extraBinds"] = json!([{ "src": "~/proj/other", "dest": "~/link", "mode": "rw" }]);
    });
    let o = app(&inner, 1).out;
    assert_eq!(stdout(&o), "", "on a link");
    assert!(stderr(&o).contains("on symlink destination"), "{}", stderr(&o));
    e.cli_profile(|v| v["cli"]["project"]["readOnly"] = json!(["in"]));
    check("a read-only path of the project");
}

/// bwrap's last mount, if it waits for the launcher after that (gate.rs).
const GATE: [&str; 3] = ["--file", "{fd:gate}", "/.flatnix-ready"];

/// bwrap waits when it has nothing left to mount.
#[test]
fn bwrap_waits_after_its_last_mount() {
    let Some(e) = Env::new("waits") else { return };
    std::fs::create_dir_all(e.p("home/proj/in")).unwrap();
    e.cli_profile(|v| {
        v["cli"]["project"]["readOnly"] = json!(["in"]);
        v["options"]["readOnlyRoot"] = json!(true);
    });
    let prof = e.p("profile.json");
    let mut c = e.cmd(&["--profile", &prof, "--print-bwrap-args=json"]);
    let a = bwrap_args(&c.current_dir(e.p("home/proj")).output().unwrap());
    let at = find(&a, &[&GATE[..], &["--remount-ro", "/"]].concat()).expect("bwrap does not wait");
    assert!(
        !a[at..].iter().any(|x| x.starts_with("--tmpfs") || x.contains("-bind")),
        "{:?}",
        a
    );
}

/// The processes whose command line or working directory has `text`.
fn processes_with(text: &str) -> Vec<libc::pid_t> {
    let pid = |p: std::fs::DirEntry| p.file_name().to_str()?.parse().ok();
    let pids = std::fs::read_dir("/proc").unwrap().flatten().filter_map(pid);
    let has = |pid: &libc::pid_t| {
        let args = std::fs::read(format!("/proc/{}/cmdline", pid)).unwrap_or_default();
        let dir = std::fs::read_link(format!("/proc/{}/cwd", pid)).unwrap_or_default();
        String::from_utf8_lossy(&args).contains(text) || dir.to_string_lossy().contains(text)
    };
    pids.filter(has).collect()
}

/// Whether it becomes true within 20 seconds.
fn soon(mut f: impl FnMut() -> bool) -> bool {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
    // no second look: what was seen need not stay so
    while !f() {
        if std::time::Instant::now() > end {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    true
}

/// A launch that has to wait for its mounts, and a bwrap that writes its PID to
/// the second path and does not begin before the third one exists. The first is
/// for the app.
fn waiting(e: &Env, bwrap: &str) -> (String, String, String) {
    std::fs::create_dir_all(e.p("home/proj/in")).unwrap();
    let (wrapper, ran, here, go) = (e.p("waiting"), e.p("home/proj/ran"), e.p("here"), e.p("go"));
    let wait = format!("echo $$ > {}\nwhile [ ! -e {} ]; do sleep 0.01; done", here, go);
    common::bwrap_with(&wrapper, bwrap, &wait, ("", "", 1));
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["~/proj", "~/proj/in"]);
        v["tools"]["bwrap"] = json!(wrapper);
    });
    (ran, here, go)
}

/// A signal ends a start that waits, but not one that the caller ignores.
#[test]
fn nohup_holds_for_a_start_that_waits() {
    use std::os::unix::process::CommandExt;
    let Some(e) = Env::new("nohup") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    let (ran, here, go) = waiting(&e, &bwrap);
    let script = format!("echo > {}", ran);
    let mut c = e.cmd(&["--profile", &e.p("profile.json"), "--", &e.s.a_exe, "-c", &script]);
    // SAFETY: async-signal-safe call only.
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            Ok(())
        });
    }
    let mut c = c.spawn().unwrap();
    assert!(soon(|| exists(&here)), "bwrap did not begin");
    // SAFETY: the launcher that this test has started.
    unsafe { libc::kill(c.id() as libc::pid_t, libc::SIGHUP) };
    // the launcher looks about 100 times in the meantime
    std::thread::sleep(std::time::Duration::from_millis(500));
    std::fs::write(&go, "").unwrap();
    assert_eq!(c.wait().unwrap().code(), Some(0));
    assert!(exists(&ran), "the app did not run");
}

/// The app runs only after the launcher has looked at the mounts. So it does
/// not run if the launcher is killed before that, alone or with its process
/// group, and bwrap ends too.
#[test]
fn no_app_without_the_launcher_that_checks_it() {
    use std::os::unix::process::CommandExt;
    let Some(e) = Env::new("killed") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    let (ran, here, go) = waiting(&e, &bwrap);
    for (early, group) in [(true, true), (true, false), (false, true), (false, false)] {
        let what = format!("before bwrap has begun: {}, the group: {}", early, group);
        let script = format!("echo > {}", ran);
        let args = ["--profile", &e.p("profile.json"), "--", &e.s.a_exe, "-c", &script];
        let mut c = e.cmd(&args).process_group(0).spawn().unwrap();
        let pid = c.id() as libc::pid_t;
        let bwrap = || std::fs::read_to_string(&here).ok()?.trim().parse::<u32>().ok();
        assert!(soon(|| bwrap().is_some()), "{}: bwrap did not begin", what);
        // a process has no command line while it starts another program, so the
        // end of bwrap is seen by its PID. A zombie has no working directory.
        let dir = format!("/proc/{}/cwd", bwrap().unwrap());
        let over = || std::fs::read_link(&dir).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !early {
            // the launcher does not go on, so bwrap waits for it
            // SAFETY: the launcher that this test has started.
            unsafe { libc::kill(pid, libc::SIGSTOP) };
            std::fs::write(&go, "").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(500));
            assert!(!exists(&ran), "{}: bwrap did not wait", what);
        }
        // SAFETY: as above, alone in its group.
        unsafe { libc::kill(if group { -pid } else { pid }, libc::SIGKILL) };
        c.wait().unwrap();
        std::fs::write(&go, "").unwrap();
        let ended = soon(|| over() && processes_with(&ran).is_empty());
        for p in processes_with(&ran) {
            // SAFETY: bwrap processes of this test.
            unsafe { libc::kill(p, libc::SIGKILL) };
        }
        assert!(!exists(&ran), "{}: the app ran", what);
        assert!(ended, "{}: bwrap still waits", what);
        std::fs::remove_file(&here).unwrap();
        std::fs::remove_file(&go).unwrap();
    }
}

/// A signal can come when bwrap already waits for the launcher, which has not
/// seen that yet. bwrap then ends without a message of its own.
#[test]
fn a_signal_before_the_check_of_the_mounts_ends_the_start() {
    use std::os::unix::process::ExitStatusExt;
    let Some(e) = Env::new("unchecked") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    let (ran, here, go) = waiting(&e, &bwrap);
    let script = format!("echo > {}", ran);
    let mut c = e.cmd(&["--profile", &e.p("profile.json"), "--", &e.s.a_exe, "-c", &script]);
    let mut c = c.stderr(std::process::Stdio::piped()).spawn().unwrap();
    let pid = c.id() as libc::pid_t;
    assert!(soon(|| exists(&here)), "bwrap did not begin");
    // the longer the launcher waits, the less it looks: it sleeps now
    std::thread::sleep(std::time::Duration::from_millis(800));
    // SAFETY: the launcher that this test has started.
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    std::fs::write(&go, "").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    for s in [libc::SIGTERM, libc::SIGCONT] {
        // SAFETY: as above.
        unsafe { libc::kill(pid, s) };
    }
    assert!(soon(|| c.try_wait().unwrap().is_some()), "the launcher hangs");
    let o = c.wait_with_output().unwrap();
    assert_eq!(o.status.signal(), Some(libc::SIGTERM), "{}", stderr(&o));
    assert!(!stderr(&o).contains("reset by peer"), "{}", stderr(&o));
    assert!(!exists(&ran), "the app ran");
}

fn exists(p: &str) -> bool {
    std::path::Path::new(p).exists()
}

/// The directories that the caller of `relaunch` exposes, one per line.
const EXPOSES: &str = "FLATNIX_TEST_EXPOSES";
/// The first process of the app whose PID namespace is above that of the
/// sandbox, which waits for its input then. Otherwise the caller has none.
const ABOVE: &str = "FLATNIX_TEST_ABOVE";
/// The directory to begin in.
const CWD: &str = "FLATNIX_TEST_CWD";
/// Only print the arguments of bwrap and of the proxy.
const DRY: &str = "FLATNIX_TEST_DRY";

/// Not a test on its own: a relaunch of `profile.json` in the working
/// directory, as a separate process (`relaunch`).
#[test]
#[ignore]
fn relaunch_helper() {
    use flatnix::run::{self, relaunch, sub::PidMode, Outcome};
    use flatnix::spawn::{expose::Exposed, sys};
    let Ok(exposes) = std::env::var(EXPOSES) else {
        // skip-ok: a helper process, run only by the test that spawns it
        return;
    };
    // the launcher waits for signals, which another thread of the test's process
    // could get
    // SAFETY: that thread only waits. The status is a valid out-parameter.
    unsafe {
        let pid = libc::fork();
        if pid != 0 {
            let mut st = 0;
            libc::waitpid(pid, &mut st, 0);
            let signaled = libc::WIFSIGNALED(st);
            libc::_exit(if signaled {
                128 + libc::WTERMSIG(st)
            } else {
                libc::WEXITSTATUS(st)
            });
        }
    }
    let open = |p: &str| std::os::fd::OwnedFd::from(std::fs::File::open(p).unwrap());
    let above = std::env::var(ABOVE).ok().map(|p| p.parse::<libc::pid_t>().unwrap());
    let caller = above.unwrap_or(std::process::id() as libc::pid_t);
    let script = above.map_or("echo started >&2", |_| {
        "trap 'read -t 0.3 y; echo saved >&2; exit 5' TERM; echo started >&2; read x"
    });
    let r = relaunch::Relaunch {
        caller_id: "1",
        caller_root_id: "1",
        caller_proc_root: &open(&above.map_or("/".into(), |p| format!("/proc/{}/root", p))),
        caller_pid: caller,
        caller_pidfd: &sys::pidfd_open(caller).unwrap(),
        clear_env: false,
        env: Vec::new(),
        unset_env: Vec::new(),
        no_network: false,
        exposes: exposes
            .lines()
            .map(|d| Exposed {
                fd: open(d),
                dest: d.into(),
                writable: true,
            })
            .collect(),
        pid_mode: above.map_or(PidMode::New, |_| PidMode::Expose),
        cwd: std::env::var(CWD).ok(),
        command: b"/bin/sh".to_vec(),
        args: vec![b"-c".to_vec(), script.into()],
        notify_fd: None,
        usr: None,
        app: relaunch::App::None,
    };
    let e = match run::prepare_relaunch("../profile.json", std::env::var(DRY).is_ok(), r) {
        Ok((Outcome::Exec(l), _)) => run::supervise::run(*l),
        Ok((Outcome::Printed(d), _)) => {
            // skip-ok: as below
            eprintln!("{}", json!([d.bwrap, d.proxy]));
            std::process::exit(0);
        }
        Err(e) => e,
    };
    // skip-ok: a helper process whose caller reads it
    eprintln!("{}", e);
    std::process::exit(e.code);
}

/// A launch of `relaunch_helper`.
fn relaunch(e: &Env, exposes: &[&str]) -> Command {
    let launcher = e.cmd(&[]);
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", "relaunch_helper", "--ignored", "--nocapture"])
        .env_clear()
        .envs(launcher.get_envs().filter_map(|(k, v)| Some((k, v?))))
        .env(EXPOSES, exposes.join("\n"))
        .current_dir(e.home());
    c
}

/// The same for a sandbox that an app starts with directories of its choice.
#[test]
fn a_relaunch_compares_its_mounts_as_well() {
    let Some(e) = Env::new("relaunch") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    let (outer, inner, other) = (e.p("home/proj"), e.p("home/proj/in"), e.p("home/proj/other"));
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let wrapper = e.p("other-place");
    e.profile(|v| v["tools"]["bwrap"] = json!(wrapper));
    let relaunch = |exposes: &[&str], to: &str, nth: usize| {
        common::bwrap_with(&wrapper, &bwrap, "", (&inner, to, nth));
        relaunch(&e, exposes).output().unwrap()
    };
    let binds = |at: &str| {
        let args = std::fs::read_to_string(format!("{}.args", wrapper)).unwrap();
        let args: Vec<&str> = args.split('\0').collect();
        args.windows(3).filter(|w| w[0] == "--bind-fd" && w[2] == at).count()
    };
    let o = relaunch(&[&outer, &inner], &inner, 1);
    assert!(stderr(&o).contains("started"), "{}", stderr(&o));
    let o = relaunch(&[&outer, &inner], &other, 1);
    assert!(!stderr(&o).contains("started"), "{}", stderr(&o));
    let why = format!("{} changed while the app was starting", inner);
    assert!(stderr(&o).contains(&why), "{}", stderr(&o));
    assert_eq!(o.status.code(), Some(126));
    // each place gets one mount, whatever the caller asks for
    relaunch(&[&outer, &inner, &inner], &inner, 1);
    assert_eq!((binds(&outer), binds(&inner)), (1, 1));
    relaunch(&[&inner, &outer], &inner, 1);
    assert_eq!((binds(&outer), binds(&inner)), (1, 0));
}

/// The first processes of all sandboxes that bwrap has told of so far.
fn sandboxes(e: &Env) -> Vec<String> {
    let dirs = std::fs::read_dir(e.p("rt/.flatpak")).into_iter().flatten().flatten();
    let infos = dirs.filter_map(|d| std::fs::read(d.path().join("bwrapinfo.json")).ok());
    infos
        .filter_map(|i| Some(serde_json::from_slice::<Value>(&i).ok()?["child-pid"].to_string()))
        .collect()
}

/// Wait for the first process of a sandbox that is not one of `before`. One that
/// was killed can still be there for a moment when the next start begins.
fn first_process(e: &Env, before: &[String]) -> String {
    let mut first = None;
    let look = || {
        let mut pids = sandboxes(e).into_iter();
        first = pids.find(|p| !before.contains(p) && exists(&format!("/proc/{}", p)));
        first.is_some()
    };
    assert!(soon(look), "bwrap has started nothing");
    first.unwrap()
}

/// The only child of a process.
fn child_of(pid: libc::pid_t) -> libc::pid_t {
    let parent = |p: &str| {
        let s = std::fs::read_to_string(format!("/proc/{}/stat", p)).ok()?;
        s.rsplit(") ").next()?.split(' ').nth(1)?.parse().ok()
    };
    let dirs = std::fs::read_dir("/proc").unwrap().flatten();
    let mut pids = dirs.filter_map(|d| d.file_name().into_string().ok());
    let child = pids.find(|p| parent(p) == Some(pid));
    child.expect("no child").parse().unwrap()
}

/// A bwrap at `path` that waits right before it starts the app, until the
/// result is written to.
fn waiting_bwrap(path: &str, bwrap: &str) -> std::fs::File {
    let fifo = format!("{}.fifo", path);
    let o = Command::new("mkfifo").arg(&fifo).output().unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    let f = std::fs::OpenOptions::new().read(true).write(true).open(&fifo).unwrap();
    let slow = format!("{} --block-fd $fd", bwrap);
    common::bwrap_with(path, &slow, &format!("exec {{fd}}<>{}", fifo), ("", "", 1));
    f
}

/// It waits and keeps the launcher's files, whatever numbers these have.
#[test]
fn a_bwrap_that_waits_keeps_the_files_of_the_launcher() {
    use std::io::Write;
    use std::os::{fd::AsRawFd, unix::process::CommandExt};
    let Some(e) = Env::new("waits") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    let mut go = waiting_bwrap(&e.p("bwrap"), &bwrap);
    let mounts = ["--ro-bind", "/nix", "/nix", "--unshare-pid"].map(String::from);
    let dirs = (3..10).flat_map(|n| ["--bind-fd".to_string(), n.to_string(), format!("/{}", n)]);
    let args: String = mounts.into_iter().chain(dirs).map(|a| a + "\0").collect();
    std::fs::write(e.p("args"), args).unwrap();
    let args = std::fs::File::open(e.p("args")).unwrap();
    let dir = std::fs::File::open(&e.root).unwrap();
    let script = "for n in 3 4 5 6 7 8 9; do [ -d /$n ] || exit $n; done; echo started";
    let mut c = Command::new(e.p("bwrap"));
    c.args(["--args", "200", "--", &e.s.a_exe, "-c", script]);
    let (args, dir) = (args.as_raw_fd(), dir.as_raw_fd());
    // SAFETY: only system calls, on numbers that are the child's own. 3 to 9
    // come last, the two files may have one of them.
    unsafe {
        c.pre_exec(move || {
            libc::dup2(args, 200);
            libc::dup2(dir, 201);
            for n in 3..10 {
                libc::dup2(201, n);
            }
            libc::close(201);
            Ok(())
        });
    }
    let c = c.stdout(std::process::Stdio::piped()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let mut ready = libc::pollfd {
        fd: c.stdout.as_ref().unwrap().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd.
    assert_eq!(unsafe { libc::poll(&mut ready, 1, 0) }, 0, "bwrap did not wait");
    go.write_all(b"x").unwrap();
    let o = c.wait_with_output().unwrap();
    assert_eq!((o.status.code(), &o.stdout[..]), (Some(0), &b"started\n"[..]));
}

/// bwrap hears nothing of the end of a sandbox in a PID namespace below the
/// app's: its first process is a child of a process there. The launcher has to
/// end all the same if that sandbox cannot start, or if the app is killed. If
/// bwrap is killed, the launcher ends the sandbox.
#[test]
fn a_sandbox_below_the_app_leaves_no_launcher() {
    use std::io::{BufRead, BufReader, Read};
    use std::os::fd::AsRawFd;
    use std::process::Stdio;
    let Some(e) = Env::new("below") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    let (outer, inner) = (e.p("home/proj"), e.p("home/proj/in"));
    let (wrapper, waiting) = (e.p("below"), e.p("waiting"));
    std::fs::create_dir_all(&inner).unwrap();
    common::bwrap_with(&wrapper, &bwrap, "", (&inner, "/proc/none/in", 1));
    e.profile(|v| v["tools"]["bwrap"] = json!(bwrap));
    let (profile, script) = (e.p("profile.json"), "echo up; read x");
    let mut app = e.cmd(&["--profile", &profile, "--", &e.s.a_exe, "-c", script]);
    let mut app = app.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    let mut out = BufReader::new(app.stdout.take().unwrap());
    out.read_line(&mut line).unwrap();
    assert_eq!(line, "up\n");
    let above = first_process(&e, &[]);
    // with these directories the launcher waits for bwrap's mounts
    let start = |cwd: &str, bwrap: &str| {
        e.profile(|v| v["tools"]["bwrap"] = json!(bwrap));
        let mut c = relaunch(&e, &[&outer, &inner]);
        c.env(ABOVE, &above).env(CWD, cwd);
        c.stdin(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    };
    let end = |mut c: std::process::Child, what: &str, code: i32| {
        let ended = soon(|| c.try_wait().unwrap().is_some());
        assert!(ended, "{}: the launcher hangs", what);
        // the app reads from the pipe that `c` still has, and holds this one
        let mut pipe = c.stderr.take().unwrap();
        let mut p = libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: 0,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        let left = unsafe { libc::poll(&mut p, 1, 20_000) } == 0;
        assert!(!left, "{}: the sandbox runs on", what);
        let mut err = String::new();
        pipe.read_to_string(&mut err).unwrap();
        assert_eq!(c.wait().unwrap().code(), Some(code), "{}: {}", what, err);
        err
    };
    let err = end(start("/", &wrapper), "a mount that fails", 1);
    assert!(err.contains("/proc/none"), "{}", err);
    let err = end(start("/nowhere", &bwrap), "a directory that does not exist", 1);
    assert!(err.contains("Can't chdir to /nowhere"), "{}", err);
    // SAFETY: a process of this test each time.
    let kill = |pid: libc::pid_t, s| assert_eq!(unsafe { libc::kill(pid, s) }, 0);
    let launcher = |c: &std::process::Child| child_of(c.id() as libc::pid_t);
    let _waits = waiting_bwrap(&waiting, &bwrap);
    let before = sandboxes(&e);
    let c = start("/", &waiting);
    first_process(&e, &before);
    kill(launcher(&c), libc::SIGTERM);
    end(c, "a signal during the start", 128 + libc::SIGTERM);
    let before = sandboxes(&e);
    let c = start("/", &waiting);
    first_process(&e, &before);
    kill(child_of(launcher(&c)), libc::SIGKILL);
    end(c, "bwrap was killed during the start", 128 + libc::SIGKILL);
    let started = || {
        let mut c = start("/", &bwrap);
        let mut err = BufReader::new(c.stderr.take().unwrap());
        let mut line = String::new();
        while !line.contains("started") {
            line.clear();
            assert!(err.read_line(&mut line).unwrap() > 0, "it did not start");
        }
        c.stderr = Some(err.into_inner());
        c
    };
    let c = started();
    kill(child_of(launcher(&c)), libc::SIGKILL);
    end(c, "bwrap was killed", 128 + libc::SIGKILL);
    // as when the app calls `kill 0`, or its scope is stopped
    let c = started();
    kill(-child_of(launcher(&c)), libc::SIGTERM);
    let err = end(c, "a signal to all of it", 128 + libc::SIGTERM);
    assert!(err.contains("saved"), "the app could not handle the signal: {}", err);
    let c = started();
    // all below it go too
    kill(above.parse().unwrap(), libc::SIGKILL);
    app.wait().unwrap();
    end(c, "the app was killed", 1);
}

/// Before 0.13.1 bubblewrap uses only the last `--sync-fd` and leaves the other
/// pipes to the app. So the proxy and the launcher have one together.
#[test]
fn a_sandbox_below_the_app_has_one_sync_pipe() {
    let Some(e) = Env::new("sync") else { return };
    e.profile(|_| {});
    let rt = ShortDir::new(&e.rt());
    let mut c = relaunch(&e, &[]);
    c.env(ABOVE, std::process::id().to_string()).env(DRY, "1");
    c.env("XDG_RUNTIME_DIR", &rt.0);
    c.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/bus", rt.0.display()));
    let o = c.output().unwrap();
    let err = stderr(&o);
    let args = err
        .lines()
        .find_map(|l| serde_json::from_str::<Value>(l).ok())
        .expect(&err);
    let count = |i: usize, arg: &str| args[i].as_array().unwrap().iter().filter(|a| *a == arg).count();
    assert!(count(1, "--") > 0, "no proxy: {}", err);
    assert_eq!((count(0, "--pidns"), count(0, "--sync-fd")), (1, 1), "{}", err);
}

/// The sandbox's first process waits for bwrap before it mounts anything. If a
/// signal ends bwrap before that, the launcher ends too. So it does if bwrap
/// fails there.
#[test]
fn a_signal_right_after_bwrap_has_begun_ends_the_start() {
    use std::io::Write;
    use std::os::unix::{fs::OpenOptionsExt, process::ExitStatusExt};
    let Some(e) = Env::new("early") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    // bwrap stops in between: it writes to a pipe that is full
    let (wrapper, fifo) = (e.p("early"), e.p("fifo"));
    let o = Command::new("mkfifo").arg(&fifo).output().unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    let mut open = std::fs::OpenOptions::new();
    let mut full = open
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&fifo)
        .unwrap();
    while full.write(&[0; 4096]).is_ok() {}
    let slow = format!("{} --json-status-fd $fd", bwrap);
    common::bwrap_with(&wrapper, &slow, &format!("exec {{fd}}<>{}", fifo), ("", "", 1));
    e.profile(|v| v["tools"]["bwrap"] = json!(wrapper));
    let args = ["--profile", &e.p("profile.json"), "--", &e.s.a_exe, "-c", ":"];
    let mut c = e.cmd(&args).spawn().unwrap();
    first_process(&e, &[]);
    // SAFETY: the launcher that this test has started.
    unsafe { libc::kill(c.id() as libc::pid_t, libc::SIGTERM) };
    assert!(soon(|| c.try_wait().unwrap().is_some()), "the launcher hangs");
    assert_eq!(c.wait().unwrap().signal(), Some(libc::SIGTERM));
    common::bwrap_with(&wrapper, &slow, "exec {fd}>/dev/full", ("", "", 1));
    let mut c = e.cmd(&args).spawn().unwrap();
    assert!(soon(|| c.try_wait().unwrap().is_some()), "the launcher hangs");
    assert_eq!(c.wait().unwrap().code(), Some(1));
}

/// The sandbox's first process ignores a signal. If only bwrap hears it, the app
/// starts after that. A ^C goes to the sandbox's group and not to the launcher.
#[test]
fn a_signal_right_before_the_app_starts_ends_the_start() {
    use std::io::Write;
    use std::os::unix::process::ExitStatusExt;
    let Some(e) = Env::new("late") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    let args = [
        "--profile",
        &e.p("profile.json"),
        "--",
        &e.s.a_exe,
        "-c",
        "echo started",
    ];
    // often, because it depends on when each process gets its turn
    for i in 0..40 {
        let group = i % 2 == 1;
        let wrapper = e.p(&format!("bwrap-{}", i));
        let mut go = waiting_bwrap(&wrapper, &bwrap);
        e.profile(|v| v["tools"]["bwrap"] = json!(wrapper));
        let before = sandboxes(&e);
        let mut c = e.cmd(&args);
        c.env("FLATNIX_DEBUG", "1")
            .stderr(std::fs::File::create(e.p("log")).unwrap());
        let mut c = c.stdout(std::process::Stdio::piped()).spawn().unwrap();
        first_process(&e, &before);
        let pid = child_of(c.id() as libc::pid_t);
        let to = if group { -pid } else { c.id() as libc::pid_t };
        // SAFETY: the launcher that this test has started, or its sandbox.
        unsafe { libc::kill(to, libc::SIGTERM) };
        assert!(soon(|| c.try_wait().unwrap().is_some()), "the launcher hangs");
        // Not before: once bwrap is gone the launcher looks whether the app has
        // started. If it is late, this line would be what has started it.
        go.write_all(b"x").unwrap();
        // also waits for a sandbox that is left, whose app would start now
        let o = c.wait_with_output().unwrap();
        let end = (o.status.signal(), &o.stdout[..]);
        let log = std::fs::read_to_string(e.p("log")).unwrap();
        assert_eq!(
            end,
            (Some(libc::SIGTERM), &b""[..]),
            "start {}: {}\n{}",
            i,
            o.status,
            log
        );
    }
}

/// An app that handles a signal keeps its exit status, however long it takes to
/// end and however many processes there are.
#[test]
fn an_app_that_handles_a_signal_keeps_its_status() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let Some(e) = Env::new("handled") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    e.profile(|v| v["tools"]["bwrap"] = json!(bwrap));
    let idle = || {
        let mut c = Command::new("sleep");
        c.arg("300").current_dir(&e.root).spawn().unwrap()
    };
    let many: Vec<_> = (0..400).map(|_| idle()).collect();
    let mut codes = Vec::new();
    for ms in 0..20 {
        let script = format!("trap 'read -t 0.{:03} y; exit 7' TERM; echo up; read x", ms);
        let mut c = e.cmd(&["--profile", &e.p("profile.json"), "--", &e.s.a_exe, "-c", &script]);
        let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut out = BufReader::new(c.stdout.take().unwrap());
        out.read_line(&mut String::new()).unwrap();
        // as a ^C does
        // SAFETY: the sandbox that this test has started.
        unsafe { libc::kill(-child_of(c.id() as libc::pid_t), libc::SIGTERM) };
        assert!(soon(|| c.try_wait().unwrap().is_some()), "the launcher hangs");
        codes.push(c.wait().unwrap().code());
    }
    for mut p in many {
        let _ = p.kill();
        let _ = p.wait();
    }
    assert_eq!(codes, [Some(7); 20]);
}

/// bwrap can be killed when the app has ended and bwrap has not told that yet.
#[test]
fn an_app_that_ended_before_bwrap_was_killed_keeps_its_status() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let Some(e) = Env::new("ended") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    e.profile(|v| v["tools"]["bwrap"] = json!(bwrap));
    let (profile, script) = (e.p("profile.json"), "echo up; read x; exit 7");
    let mut c = e.cmd(&["--profile", &profile, "--", &e.s.a_exe, "-c", script]);
    let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut out = BufReader::new(c.stdout.take().unwrap());
    out.read_line(&mut String::new()).unwrap();
    let stat = format!("/proc/{}/stat", first_process(&e, &[]));
    let bwrap = child_of(c.id() as libc::pid_t);
    // SAFETY: the bwrap that this test has started.
    unsafe { libc::kill(bwrap, libc::SIGSTOP) };
    drop(c.stdin.take());
    let ended = || std::fs::read_to_string(&stat).is_ok_and(|s| s.contains(") Z "));
    assert!(soon(ended), "the app goes on");
    // SAFETY: as above.
    unsafe { libc::kill(bwrap, libc::SIGKILL) };
    assert!(soon(|| c.try_wait().unwrap().is_some()), "the launcher hangs");
    assert_eq!(c.wait().unwrap().code(), Some(7));
}

/// A grant inside another one can have a mount of its own on the host. The
/// outer grant brings that one along, so the right directory can be in the
/// right place although bwrap has mounted something else elsewhere.
#[test]
fn a_mount_of_the_host_is_not_taken_for_one_of_bwrap() {
    let Some(e) = Env::new("host-mount") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    for d in ["home/proj/a/in", "home/proj/b/in", "home/proj/other", "disk"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    let (inner, other) = (e.p("home/proj/a/in"), e.p("home/proj/other"));
    let (wrapper, prof) = (e.p("other-place"), e.p("profile.json"));
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["~/proj", "~/proj/a/in"]);
        v["tools"]["bwrap"] = json!(wrapper);
    });
    // `mounts`: what the host has there. `first` runs right before bwrap.
    let app = |mounts: &[(&str, &str)], first: &str, to: &str, nth: usize| {
        common::bwrap_with(&wrapper, &bwrap, first, (&inner, to, nth));
        let inside = e.cmd(&["--profile", &prof, "--", &e.s.a_exe, "-c", "echo started"]);
        let mut c = Command::new(&bwrap);
        c.arg("--unshare-pid");
        for d in ["/nix", "/usr", "/bin", "/lib", "/lib64", "/etc"] {
            c.args(["--ro-bind-try", d, d]);
        }
        c.args([
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
            BIN,
            BIN,
        ]);
        c.args(["--bind", &e.p(""), &e.p("")]);
        for (from, to) in mounts {
            c.args(["--bind", &e.p(from), &e.p(to)]);
        }
        c.args(["--chdir", &e.home(), "--"]).arg(BIN).args(inside.get_args());
        c.env_clear().envs(inside.get_envs().filter_map(|(k, v)| Some((k, v?))));
        c.output().unwrap()
    };
    let swap = "cd \"$HOME/proj\"\nmv a c\nmv b a\nmv c b";
    let its_own: &[_] = &[("disk", "home/proj/a/in")];
    let elsewhere: &[_] = &[("home/proj/a/in", "home/proj/b/in")];
    for (what, mounts, first) in [
        ("a mount of its own", its_own, ""),
        ("mounted twice", &[its_own[0], its_own[0]], ""),
        ("mounted elsewhere too, under the same name", elsewhere, swap),
    ] {
        let o = app(mounts, "", &inner, 1);
        assert_eq!(stdout(&o), "started\n", "{}: {}", what, stderr(&o));
        // the second mount there is the grant. 0: its layer is elsewhere as well
        for nth in [2, 0] {
            let o = app(mounts, &format!("HOME={}\n{}", e.home(), first), &other, nth);
            refused(&o, 126, &format!("{} changed while the app was starting", inner), what);
        }
    }
    // a file is not told from a mount of the host on a /dev/null. Another start
    // does not help, so the message says what does.
    let (file, on_null) = (e.p("home/proj/a/file"), e.p("home/proj/on null"));
    for f in [&file, &on_null] {
        std::fs::write(f, "").unwrap();
    }
    let mounts = &[
        ("/dev/null", "home/proj/on null"),
        ("home/proj/a/file", "home/proj/on null"),
    ];
    let o = app(mounts, "", &inner, 1);
    assert_eq!(stdout(&o), "started\n", "a directory: {}", stderr(&o));
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["~/proj", "~/proj/a/file"]);
        v["tools"]["bwrap"] = json!(wrapper);
    });
    let o = app(&[], "", &inner, 1);
    assert_eq!(stdout(&o), "started\n", "a file: {}", stderr(&o));
    let o = app(mounts, "", &inner, 1);
    refused(
        &o,
        126,
        &format!("mounted on a mount of /dev/null at {}. Unmount", on_null),
        "a file",
    );
    assert!(
        stderr(&o).contains(&format!("{} is in another", file)),
        "{}",
        stderr(&o)
    );
    assert!(!stderr(&o).contains("Start the app again"), "{}", stderr(&o));
}

/// Where the app sees its own directory, and the part of it that is there.
const OWN_PLACES: &[(&str, &str)] = &[
    ("data", "/var/data"),
    ("config", "/var/config"),
    ("cache", "/var/cache"),
    ("cache/tmp", "/var/tmp"),
];

/// An app that can write the whole home starts even if a link to a hidden
/// directory leads to where the app keeps its data. A mask there would throw
/// away what the app saves, so there is none.
#[test]
fn an_app_with_the_whole_home_keeps_its_data() {
    let Some(e) = Env::new("home-keeps") else { return };
    let own = e.p(&format!("home/.var/app/{}", APP));
    std::fs::create_dir(e.p("home/.local/share/flatpak")).unwrap();
    for at in [".local/share/flatpak", ".local/share/flatnix/overrides", ".var/cli"] {
        let at = e.p(&format!("home/{}", at));
        std::fs::remove_dir_all(&at).unwrap();
        for to in ["", "/data", "/config", "/cache", "/.local", "/.local/state", "/.keep"] {
            let real = format!("{}{}", own, to);
            symlink(&real, &at).unwrap();
            for grant in ["home", "host"] {
                let what = format!("{} -> {} ({})", at, real, grant);
                let set = |v: &mut Value| {
                    v["permissions"]["context"]["filesystems"] = json!([grant]);
                    v["permissions"]["context"]["persistent"] = json!([".keep"]);
                };
                let o = launch(&e, &[], &set);
                assert_eq!(o.status.code(), Some(0), "{}: {}", what, stderr(&o));
                let warned = cannot_hide(&o)
                    .iter()
                    .filter(|l| l.contains("where this app keeps its data"))
                    .count();
                assert_eq!(warned, 1, "{}: {}", what, stderr(&o));
                let a = e.args(&[]);
                for (sub, place) in OWN_PLACES {
                    assert_ne!(seen(&a, place).0, "--tmpfs", "{}: {:?}", what, a);
                    let home = format!("{}/{}", own, sub);
                    assert_ne!(seen(&a, &home).0, "--tmpfs", "{}: {:?}", what, a);
                }
                for sub in [".local/state", ".keep"] {
                    let home = format!("{}/{}", own, sub);
                    assert_ne!(seen(&a, &home).0, "--tmpfs", "{}: {:?}", what, a);
                }
                assert_eq!(e.access(&format!("{}/data/f", own)), "read-write", "{}", what);
            }
            // without it the app does not start
            for grants in [json!([]), json!(["home:ro"]), json!(["xdg-documents"])] {
                let set = |v: &mut Value| {
                    v["permissions"]["context"]["filesystems"] = grants.clone();
                    v["permissions"]["context"]["persistent"] = json!([".keep"]);
                };
                refused(&launch(&e, &[], &set), 125, "where this app keeps its data", &at);
            }
            std::fs::remove_file(&at).unwrap();
        }
        std::fs::create_dir(&at).unwrap();
    }
    // a bind that shows the data a second time, at its real path
    std::fs::create_dir_all(e.p("disk")).unwrap();
    std::fs::rename(e.p("home/.var"), e.p("var")).unwrap();
    symlink(e.p("var"), e.p("home/.var")).unwrap();
    let data = e.p(&format!("var/app/{}/data", APP));
    std::fs::remove_dir(e.p("home/.local/share/flatpak")).unwrap();
    symlink(&data, e.p("home/.local/share/flatpak")).unwrap();
    let o = launch(&e, &[], &|v| {
        v["permissions"]["context"]["filesystems"] = json!(["home"]);
        v["permissions"]["extraBinds"] = json!([{ "src": e.p("var"), "dest": e.p("var"), "mode": "rw" }]);
    });
    assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
    let a = e.args(&[]);
    for place in [data.as_str(), "/var/data"] {
        assert_ne!(seen(&a, place).0, "--tmpfs", "{}: {:?}", place, a);
    }
    // a tool
    let tool = e.p("var/cli/my-agent");
    std::fs::create_dir_all(format!("{}/.config", tool)).unwrap();
    e.cli_profile(|v| v["permissions"]["context"]["filesystems"] = json!(["home"]));
    for to in ["", "/.config", "/.local/share"] {
        std::fs::remove_file(e.p("home/.local/share/flatpak")).unwrap();
        symlink(format!("{}{}", tool, to), e.p("home/.local/share/flatpak")).unwrap();
        let a = cli_dry(&e, &e.p("disk")).unwrap_or_else(|o| panic!("{}", stderr(&o)));
        for sub in [".config", ".local/share"] {
            let place = format!("{}/{}", tool, sub);
            assert_ne!(seen(&a, &place).0, "--tmpfs", "{}: {:?}", to, a);
        }
    }
}

/// A home whose `.var` is at `var`, with a link `l` to the home in the app's
/// data, in the tool's home, in the documents and in `disk`. Returns these
/// directories.
fn links_to_the_home(e: &Env, var: &str) -> [String; 4] {
    let dirs = [
        e.p(&format!("{}/app/{}/data", var, APP)),
        e.p(&format!("{}/cli/my-agent", var)),
        e.p("home/Documents"),
        e.p("disk"),
    ];
    std::fs::create_dir(e.p("home/.local/share/flatpak")).unwrap();
    std::fs::create_dir(e.p("other")).unwrap();
    if var != "home/.var" {
        std::fs::rename(e.p("home/.var"), e.p(var)).unwrap();
        symlink(e.p(var), e.p("home/.var")).unwrap();
    }
    for d in &dirs {
        std::fs::create_dir_all(d).unwrap();
        symlink(e.home(), format!("{}/l", d)).unwrap();
    }
    dirs
}

/// A cli dry run in `project` with the filesystem grants `grants`.
fn tool_in(e: &Env, project: &str, grants: Value) -> Result<Vec<String>, Output> {
    e.cli_profile(|v| v["permissions"]["context"]["filesystems"] = grants);
    cli_dry(e, project)
}

/// A grant that the launch does not share gives the app nothing. So a link to
/// the home that the app can have made does not count as the whole home.
#[test]
fn a_grant_that_is_not_shared_is_not_the_whole_home() {
    for var in ["home/.var", "var"] {
        let Some(e) = Env::new("not-shared") else { return };
        let [data, _, docs, disk] = links_to_the_home(&e, var);
        let link = |dir: &str| format!("{}/l", dir);
        // it is not in the home
        std::fs::remove_dir_all(e.p("fp-user")).unwrap();
        symlink(&data, e.p("fp-user")).unwrap();
        let start = |grants: Value| {
            let o = launch(&e, &[], &|v| {
                v["permissions"]["context"]["filesystems"] = grants.clone()
            });
            (o, e.access(&format!("{}/f", data)))
        };
        for grants in [json!([docs, link(&docs)]), json!([link(&data)])] {
            let (o, access) = start(grants.clone());
            assert_eq!(access, "hidden", "{}", grants);
            refused(&o, 125, "where this app keeps its data", &grants.to_string());
        }
        // the link is the user's
        let (o, access) = start(json!([link(&disk)]));
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(access, "read-write");
    }
}

/// The same for a tool, which can also write its project.
#[test]
fn a_grant_that_is_not_shared_is_not_the_whole_home_of_a_tool() {
    let Some(e) = Env::new("not-shared-cli") else { return };
    let [_, tool, _, disk] = links_to_the_home(&e, "var");
    let config = format!("{}/.config", tool);
    std::fs::create_dir(&config).unwrap();
    std::fs::remove_dir_all(e.p("fp-user")).unwrap();
    symlink(&config, e.p("fp-user")).unwrap();
    for from in [&disk, &tool] {
        match tool_in(&e, &disk, json!([format!("{}/l", from)])) {
            Err(o) => refused(&o, 125, "where this app keeps its data", from),
            Ok(a) => panic!("{}: {:?}", from, a),
        }
    }
    // in another project the link in `disk` is the user's
    let a = tool_in(&e, &e.p("other"), json!([format!("{}/l", disk)])).unwrap_or_else(|o| panic!("{}", stderr(&o)));
    assert_ne!(seen(&a, &config).0, "--tmpfs", "{:?}", a);
}

/// Nor does such a grant keep the grants inside the home read-write.
#[test]
fn a_grant_that_is_not_shared_keeps_no_other_writable() {
    let Some(e) = Env::new("not-shared-ro") else { return };
    let [data, tool, _, disk] = links_to_the_home(&e, "var");
    let share = e.p("home/.local/share");
    std::fs::remove_dir(format!("{}/flatpak", share)).unwrap();
    std::fs::create_dir(format!("{}/other", share)).unwrap();
    std::fs::create_dir(e.p("flatpak")).unwrap();
    symlink(e.p("flatpak"), format!("{}/flatpak", share)).unwrap();
    let grants = |dir: &str| json!(["xdg-data", format!("{}/l", dir)]);
    for (dir, access) in [(&data, "read-only"), (&disk, "read-write")] {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = grants(dir));
        assert_eq!(e.access(&format!("{}/other", share)), access, "{}", dir);
    }
    // a bind lets the app write next to the link too
    for (mode, access) in [("rw", "read-only"), ("ro", "read-write")] {
        let bind = json!([{ "src": disk, "dest": "/srv/x", "mode": mode }]);
        e.profile(|v| {
            v["permissions"]["context"]["filesystems"] = grants(&disk);
            v["permissions"]["extraBinds"] = bind.clone();
        });
        assert_eq!(e.access(&format!("{}/other", share)), access, "{}", mode);
        e.cli_profile(|v| {
            v["permissions"]["context"]["filesystems"] = grants(&disk);
            v["cli"]["binds"] = bind;
        });
        let a = cli_dry(&e, &e.p("other")).unwrap_or_else(|o| panic!("{}", stderr(&o)));
        let opt = if mode == "rw" { "--ro-bind" } else { "--bind" };
        assert_eq!(
            seen(&a, &format!("{}/other", share)),
            (opt, share.as_str()),
            "{}: {:?}",
            mode,
            a
        );
    }
    for (project, dir, opt) in [
        (&disk, &tool, "--ro-bind"),
        (&disk, &disk, "--ro-bind"),
        (&e.p("other"), &disk, "--bind"),
    ] {
        let a = tool_in(&e, project, grants(dir)).unwrap_or_else(|o| panic!("{}", stderr(&o)));
        assert_eq!(
            seen(&a, &format!("{}/other", share)),
            (opt, share.as_str()),
            "{}: {:?}",
            dir,
            a
        );
    }
}

/// `links_to_the_home`, but the links in the app's data and in the documents
/// lead there through a directory whose name is not UTF-8.
fn odd_links_to_the_home(e: &Env) -> [String; 4] {
    use std::os::unix::ffi::OsStringExt;
    let dirs = links_to_the_home(e, "home/.var");
    let mut odd = e.p("odd").into_bytes();
    odd.push(0xff);
    let odd = PathBuf::from(std::ffi::OsString::from_vec(odd));
    std::fs::create_dir(&odd).unwrap();
    for dir in [&dirs[0], &dirs[2]] {
        let link = format!("{}/l", dir);
        std::fs::remove_file(&link).unwrap();
        symlink(odd.join("../home"), &link).unwrap();
        assert_eq!(std::fs::canonicalize(&link).unwrap(), PathBuf::from(e.home()));
    }
    dirs
}

/// The exports do not follow a link to a name that is not UTF-8. So a grant
/// through one shares nothing, although the link leads to the home.
#[test]
fn a_grant_through_a_name_that_is_not_utf8_is_not_the_whole_home() {
    let Some(e) = Env::new("not-shared-bytes") else { return };
    let [data, _, docs, disk] = odd_links_to_the_home(&e);
    std::fs::remove_dir_all(e.p("fp-user")).unwrap();
    symlink(&data, e.p("fp-user")).unwrap();
    let start = |grants: &Value| {
        launch(&e, &[], &|v| {
            v["permissions"]["context"]["filesystems"] = grants.clone()
        })
    };
    let file = format!("{}/f", data);
    let link = |dir: &str| format!("{}/l", dir);
    for grants in [json!([docs, link(&docs)]), json!([link(&data)])] {
        let o = start(&grants);
        refused(&o, 125, "where this app keeps its data", &grants.to_string());
        assert_eq!(e.access(&file), "hidden", "{}", grants);
    }
    // the home itself, and a link that the user made
    for grants in [json!(["home"]), json!([link(&disk)])] {
        let o = start(&grants);
        assert_eq!(o.status.code(), Some(0), "{}: {}", grants, stderr(&o));
        assert_eq!(e.access(&file), "read-write", "{}", grants);
    }
}

/// Nor does such a grant keep the grants inside the home read-write.
#[test]
fn a_grant_through_a_name_that_is_not_utf8_keeps_no_other_writable() {
    let Some(e) = Env::new("not-shared-bytes-ro") else {
        return;
    };
    let [data, _, docs, disk] = odd_links_to_the_home(&e);
    let share = e.p("home/.local/share");
    let other = format!("{}/other", share);
    std::fs::create_dir(&other).unwrap();
    std::fs::remove_dir(format!("{}/flatpak", share)).unwrap();
    std::fs::create_dir(e.p("flatpak")).unwrap();
    symlink(e.p("flatpak"), format!("{}/flatpak", share)).unwrap();
    let link = |dir: &str| format!("{}/l", dir);
    for (grants, opt, access) in [
        (json!(["xdg-data", docs, link(&docs)]), "--ro-bind", "read-only"),
        (json!(["xdg-data", link(&data)]), "--ro-bind", "read-only"),
        (json!(["xdg-data", "home"]), "--bind", "read-write"),
        (json!(["xdg-data", link(&disk)]), "--bind", "read-write"),
    ] {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = grants.clone());
        let a = e.args(&[]);
        assert_eq!(seen(&a, &other), (opt, share.as_str()), "{}: {:?}", grants, a);
        assert_eq!(e.access(&other), access, "{}", grants);
    }
}

/// The app can also write the data of the ID that Flathub renamed it from,
/// and its own where that is on another disk. A link there is not the user's,
/// at a launch and for --file-access.
#[test]
fn a_grant_through_the_data_of_a_former_id_is_not_the_whole_home() {
    let Some(e) = Env::new("not-shared-former") else { return };
    let (share, disk) = (e.p("home/.local/share"), e.p("disk"));
    let other = format!("{}/other", share);
    for d in [&other, &e.p("flatpak"), &disk, &e.p("beside")] {
        std::fs::create_dir_all(d).unwrap();
    }
    symlink(e.p("flatpak"), format!("{}/flatpak", share)).unwrap();
    for d in [&disk, &e.p("beside")] {
        symlink(e.home(), format!("{}/l", d)).unwrap();
    }
    let (new, old) = (APP, "org.example.Old");
    let app = |id: &str| e.p(&format!("home/.var/app/{}", id));
    // (the link to the disk, the app's new directory, the link in the grant,
    // what the app gets)
    for (id, exists, dir, access) in [
        (old, true, "disk", "read-only"),
        // the launch moves it
        (old, false, "disk", "read-only"),
        (new, true, "disk", "read-only"),
        (old, true, "beside", "read-write"),
    ] {
        let what = format!("{} {} {}", id, exists, dir);
        for id in [new, old] {
            let _ = std::fs::remove_file(app(id)).or_else(|_| std::fs::remove_dir_all(app(id)));
        }
        symlink(&disk, app(id)).unwrap();
        if id == old && exists {
            std::fs::create_dir(app(new)).unwrap();
        }
        e.profile(|v| {
            v["match"]["eolRebasedFrom"] = json!(old);
            v["permissions"]["context"]["filesystems"] = json!(["xdg-data", e.p(&format!("{}/l", dir))]);
        });
        assert_eq!(e.access(&other), access, "{}", what);
        let g = launch_swapped(&e, &[], None, &[], &e.home());
        assert_eq!(g.out.status.code(), Some(0), "{}: {}", what, stderr(&g.out));
        assert_eq!(std::fs::read_link(app(new)).is_ok(), id == new || !exists, "{}", what);
        let opt = match access {
            "read-only" => "--ro-bind-fd",
            _ => "--bind-fd",
        };
        assert_eq!(seen(&g.args, &other), (opt, share.as_str()), "{}: {:?}", what, g.args);
        // the next start finds what this one left
        assert_eq!(e.access(&other), access, "{}", what);
    }
}

/// The same with a real bwrap: what the app saves is there at the next start.
#[test]
fn what_an_app_with_the_whole_home_saves_is_there_at_the_next_start() {
    let Some(e) = Env::new("home-saves") else { return };
    let Some(bwrap) = real_bwrap(&e) else { return };
    std::fs::create_dir(e.p("home/.local/share/flatpak")).unwrap();
    let script = "for d in \"$XDG_DATA_HOME\" \"$XDG_CONFIG_HOME\" \"$XDG_CACHE_HOME\" \"$XDG_STATE_HOME\"; do \
                  n=none; [ -e \"$d/f\" ] && read -r n < \"$d/f\"; echo \"$n\"; echo saved > \"$d/f\"; done";
    for at in [".local/share/flatpak", ".local/share/flatnix/overrides", ".var/cli"] {
        let at = e.p(&format!("home/{}", at));
        std::fs::remove_dir_all(&at).unwrap();
        for to in ["", "/data", "/config", "/cache", "/.local/state"] {
            let own = e.p(&format!("home/.var/app/{}", APP));
            let _ = std::fs::remove_dir_all(&own);
            std::fs::create_dir_all(format!("{}{}", own, to)).unwrap();
            symlink(format!("{}{}", own, to), &at).unwrap();
            for grant in ["home", "host"] {
                e.profile(|v| {
                    v["permissions"]["context"]["filesystems"] = json!([grant]);
                    v["tools"]["bwrap"] = json!(bwrap);
                });
                let prof = e.p("profile.json");
                let start = || {
                    let o = e
                        .cmd(&["--profile", &prof, "--", &e.s.a_exe, "-c", script])
                        .output()
                        .unwrap();
                    assert!(o.status.success(), "{} -> {}: {}", at, to, stderr(&o));
                    stdout(&o)
                };
                start();
                assert_eq!(start(), "saved\n".repeat(4), "{} -> {} ({})", at, to, grant);
                for sub in ["data", "config", "cache", ".local/state"] {
                    std::fs::remove_file(format!("{}/{}/f", own, sub)).unwrap();
                }
            }
            std::fs::remove_file(&at).unwrap();
        }
        std::fs::create_dir(&at).unwrap();
    }
}

/// Every app can read the fonts, icons and themes of the user. What a link
/// to a hidden directory leads to there is hidden.
#[test]
fn a_link_into_fonts_icons_or_themes_is_hidden() {
    let Some(e) = Env::new("hidden-themes") else { return };
    let set = |v: &mut Value| v["options"]["hostTheming"] = json!(true);
    std::fs::create_dir(e.p("home/.local/share/flatpak")).unwrap();
    let config = e.p(&format!("home/.var/app/{}/config/gtk-3.0/x", APP));
    let dirs = [
        (".local/share/fonts", "/run/host/user-fonts"),
        (".fonts", "/run/host/user-fonts-legacy"),
        (".cache/fontconfig", "/run/host/user-fonts-cache"),
        (".local/share/icons", "/run/host/user-share/icons"),
        (".icons/A", "/run/host/user-home-share/icons/A"),
        (".local/share/themes/A", "/run/host/user-share/themes/A"),
        (".themes/A", "/run/host/user-home-share/themes/A"),
        (".config/gtk-3.0/x", config.as_str()),
    ];
    for (d, _) in dirs {
        std::fs::create_dir_all(e.p(&format!("home/{}/sub/d", d))).unwrap();
        e.put(&format!("home/{}/sub/f", d), "x");
        // a link that leads to nothing hidden (a configuration directory with
        // links is made again entry by entry)
        if !d.starts_with(".config") {
            symlink(e.p("home/Documents"), e.p(&format!("home/{}/l", d))).unwrap();
        }
    }
    let start = || {
        let o = launch(&e, &[], &set);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        (e.args(&[]), stderr(&o))
    };
    let (plain, _) = start();
    for (_, dest) in dirs {
        assert_eq!(seen(&plain, &format!("{}/sub/d", dest)).1, dest, "{:?}", plain);
    }
    for at in [
        ".local/share/flatpak",
        ".local/share/flatnix/overrides",
        ".var/app",
        ".var/cli",
    ] {
        let at = e.p(&format!("home/{}", at));
        for (d, dest) in dirs {
            if d.starts_with(".config") && at.ends_with(".var/app") {
                // the mount is in ~/.var/app then
                continue;
            }
            let what = format!("{} -> {}", at, d);
            let inside = e.p(&format!("home/{}/sub/d", d));
            let _ = std::fs::remove_dir_all(&at);
            symlink(&inside, &at).unwrap();
            let (a, _) = start();
            let place = format!("{}/sub/d", dest);
            assert_eq!(seen(&a, &place), ("--tmpfs", place.as_str()), "{}: {:?}", what, a);
            // what lies next to it is not
            let sub = format!("{}/sub", dest);
            assert_eq!(
                seen(&a, &format!("{}/f", sub)),
                ("--ro-bind-fd", sub.as_str()),
                "{}: {:?}",
                what,
                a
            );
            std::fs::remove_file(&at).unwrap();
            // the directory itself: the app does not get it
            symlink(e.p(&format!("home/{}/sub", d)), &at).unwrap();
            let (a, _) = start();
            let place = format!("{}/sub", dest);
            assert_eq!(seen(&a, &place), ("--tmpfs", place.as_str()), "{}: {:?}", what, a);
            std::fs::remove_file(&at).unwrap();
            symlink(e.p(&format!("home/{}", d)), &at).unwrap();
            let (a, err) = start();
            assert!(err.contains("not mounting"), "{}: {}", what, err);
            let source = format!("{{fd:theme:{}}}", e.p(&format!("home/{}", d)));
            assert!(!a.contains(&source), "{}: {:?}", what, a);
            std::fs::remove_file(&at).unwrap();
            // what a launch with ~/.var/app there left
            let _ = std::fs::remove_dir_all(e.p(&format!("home/{}/{}", d, APP)));
            let _ = std::fs::remove_dir_all(e.p(&format!("home/{}/sub/{}", d, APP)));
            let _ = std::fs::remove_dir_all(format!("{}/{}", inside, APP));
            std::fs::create_dir(&at).unwrap();
        }
    }
    assert_eq!(start().0, plain);
}

/// A launch creates the override directory if it is missing. A link above it
/// can lead into the fonts. The directory is hidden there at this start too.
#[test]
fn a_directory_that_the_launch_creates_in_the_fonts_is_hidden() {
    let Some(e) = Env::new("hidden-created") else { return };
    let above = e.p("home/.local/share/flatnix");
    let fonts = e.p("home/.local/share/fonts/s");
    std::fs::remove_dir_all(&above).unwrap();
    std::fs::create_dir_all(&fonts).unwrap();
    symlink(&fonts, &above).unwrap();
    e.profile(|_| {});
    let g = launch_swapped(&e, &[], None, &[], &e.home());
    assert_eq!(g.out.status.code(), Some(0), "{}", stderr(&g.out));
    assert!(PathBuf::from(&fonts).join("overrides").is_dir(), "not created");
    let place = "/run/host/user-fonts/s/overrides";
    assert_eq!(seen(&g.args, place), ("--tmpfs", place), "{:?}", g.args);
}

/// Runtime overrides can grant, but never the runtime directory's
/// instance data: the guard hides it whatever the grant.
#[test]
fn override_grants_never_reach_the_instance_dirs() {
    let Some(e) = Env::new("guard") else { return };
    let rt = e.rt();
    std::fs::create_dir_all(format!("{}/.flatpak/1", rt)).unwrap();
    std::fs::create_dir_all(format!("{}/.flatnix", rt)).unwrap();
    e.profile(|v| v["options"]["runtimeOverrides"] = json!(true));
    e.put(
        &format!("home/.local/share/flatnix/overrides/{}", APP),
        &format!(
            "[Context]\nfilesystems=xdg-run/.flatpak;xdg-run/.flatnix;{};/run/user:ro;\n",
            rt
        ),
    );
    for p in [".flatpak/x", ".flatpak/1", ".flatnix", ".flatnix/x"] {
        assert_eq!(e.access(&format!("{}/{}", rt, p)), "hidden", "{}", p);
    }
    let a = e.args(&[]);
    let granted = [
        rt.clone(),
        format!("{}/.flatpak", rt),
        format!("{}/.flatpak/1", rt),
        format!("{}/.flatnix", rt),
    ];
    for x in &a {
        assert!(
            !granted.contains(x) && !x.starts_with(&format!("{}/.flatpak/1/", rt)),
            "{} in {:?}",
            x,
            a
        );
    }
}

/// ~/.var/app (other apps' data) and ~/.var/cli (the cli sandboxes' homes,
/// C3) are hidden whenever an export would show them, and only then.
#[test]
fn var_dirs_hidden_when_visible() {
    let Some(e) = Env::new("var") else { return };
    let home = e.home();
    let apps = format!("{}/.var/app", home);
    let cli = format!("{}/.var/cli", home);
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!(["home"]));
    let a = e.args(&[]);
    assert!(find(&a, &["--tmpfs", &apps]).is_some(), "{:?}", a);
    assert!(find(&a, &["--tmpfs", &cli]).is_some(), "{:?}", a);
    assert!(
        find(&a, &["--tmpfs", &format!("{}/.local/share/flatnix/overrides", home)]).is_some(),
        "{:?}",
        a
    );
    // without the home grant, ~/.var/cli is not visible: nothing to hide
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!(["~/Documents"]));
    let a = e.args(&[]);
    assert!(!hides(&a, &cli), "{:?}", a);
    assert!(!a.iter().any(|x| x.contains("/flatnix/overrides")), "{:?}", a);
    // a cli sandbox always hides ~/.var/cli, and ~/.var/app once visible
    let proj = format!("{}/proj", home);
    std::fs::create_dir_all(&proj).unwrap();
    for (fs, apps_hidden) in [(json!([]), false), (json!(["home:ro"]), true)] {
        e.cli_profile(|v| v["permissions"]["context"]["filesystems"] = fs.clone());
        let prof = e.p("profile.json");
        let o = e
            .cmd(&["--profile", &prof, "--print-bwrap-args=json"])
            .current_dir(&proj)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}: {}", fs, stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let a: Vec<String> = v["bwrap"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        assert!(hides(&a, &cli), "{}: {:?}", fs, a);
        assert_eq!(hides(&a, &apps), apps_hidden, "{}: {:?}", fs, a);
    }
}

/// Flatpak's own user installation (~/.local/share/flatpak, or
/// $FLATPAK_USER_DIR) is hidden whenever a grant shows it, as Flatpak's
/// include_default_dirs hides it: it holds every installed app's
/// overrides and exported files.
#[test]
fn flatpak_user_dir_hidden_when_visible() {
    let Some(e) = Env::new("fpuser") else { return };
    let home = e.home();
    let default_dir = format!("{}/.local/share/flatpak", home);
    let custom_dir = format!("{}/fp-custom", home);
    std::fs::create_dir_all(&default_dir).unwrap();
    std::fs::create_dir_all(&custom_dir).unwrap();
    for fs in [json!(["home"]), json!(["home:ro"]), json!(["xdg-data"])] {
        e.profile(|v| v["permissions"]["context"]["filesystems"] = fs.clone());
        // the default location: $XDG_DATA_HOME/flatpak
        let o = e
            .cmd(&["--profile", &e.p("profile.json"), "--print-bwrap-args=json"])
            .env_remove("FLATPAK_USER_DIR")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}: {}", fs, stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let a: Vec<String> = v["bwrap"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        assert!(find(&a, &["--tmpfs", &default_dir]).is_some(), "{}: {:?}", fs, a);
        assert_eq!(e.access(&format!("{}/overrides/x", default_dir)), "hidden", "{}", fs);
    }
    // $FLATPAK_USER_DIR moves it, and the hiding with it
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!(["home"]));
    let o = e
        .cmd(&["--profile", &e.p("profile.json"), "--print-bwrap-args=json"])
        .env("FLATPAK_USER_DIR", &custom_dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let a: Vec<String> = v["bwrap"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().to_string())
        .collect();
    assert!(find(&a, &["--tmpfs", &custom_dir]).is_some(), "{:?}", a);
}

/// The base of every GUI sandbox (architecture.md 6.1, 6.2): its own user
/// namespace with nested ones refused, its own PID namespace, its own IPC
/// namespace unless shared=ipc, and /.flatpak-info as read-only data.
#[test]
fn base_argv_of_a_default_profile() {
    let Some(e) = Env::new("base") else { return };
    let a = e.args(&[]);
    assert!(find(&a, &["--unshare-user", "--disable-userns"]).is_some(), "{:?}", a);
    assert!(
        a.iter().filter(|x| *x == "--unshare-user").count() == 1,
        "--unshare-user without --disable-userns: {:?}",
        a
    );
    assert!(find(&a, &["--unshare-pid"]).is_some(), "{:?}", a);
    assert!(find(&a, &["--unshare-ipc"]).is_some(), "{:?}", a);
    assert!(find(&a, &["--unshare-net"]).is_some(), "{:?}", a);
    assert!(
        a.windows(3)
            .any(|w| w[0] == "--ro-bind-data" && w[2] == "/.flatpak-info"),
        "/.flatpak-info is not read-only data: {:?}",
        a
    );
    // nothing binds anything else over it afterwards
    let last = a.iter().rposition(|x| x == "/.flatpak-info").unwrap();
    assert_eq!(a[last - 2], "--ro-bind-data", "{:?}", a);
    // shared=ipc and shared=network keep the host's namespaces, and only those
    e.profile(|v| v["permissions"]["context"]["shared"] = json!(["ipc", "network"]));
    let a = e.args(&[]);
    assert!(find(&a, &["--unshare-ipc"]).is_none(), "{:?}", a);
    assert!(find(&a, &["--unshare-net"]).is_none(), "{:?}", a);
    assert!(find(&a, &["--unshare-user", "--disable-userns"]).is_some(), "{:?}", a);
    assert!(find(&a, &["--unshare-pid"]).is_some(), "{:?}", a);
}

/// A missing or broken seccomp filter stops the launch (126) before bwrap;
/// the launcher never falls back to another filter.
#[test]
fn missing_seccomp_filter_fails_closed() {
    let Some(e) = Env::new("seccomp") else { return };
    // a store directory with programs but no filters at all
    let a = e.s.a.clone();
    e.profile(|v| v["seccomp"]["filtersDir"] = json!(a));
    refused(
        &e.dry(&[]),
        126,
        &format!("seccomp filter {}/base.bpf", a),
        "no base.bpf",
    );
    // the devel feature needs devel.bpf, never base.bpf
    let filters = e.s.filters.clone();
    e.profile(|v| v["permissions"]["context"]["features"] = json!(["devel"]));
    let a = e.args(&[]);
    assert!(!a.is_empty());
    e.profile(|v| {
        v["permissions"]["context"]["features"] = json!(["devel"]);
        v["seccomp"]["filtersDir"] = json!(e.s.b);
    });
    let o = e.dry(&[]);
    refused(&o, 126, &format!("seccomp filter {}/devel.bpf", e.s.b), "devel");
    assert!(!stderr(&o).contains("base.bpf"), "{}", stderr(&o));
    // the real filters directory has both
    assert!(PathBuf::from(&filters).join("devel.bpf").is_file());
}

/// A Flathub-matched app next to an installed Flatpak of the same ID: the
/// launch goes ahead with the shared data directory, and says once what is
/// shared (security-tradeoffs.md 4.5). An ID that only the package claims
/// is still refused.
#[test]
fn same_id_as_an_installed_flatpak_warns_and_starts() {
    let Some(e) = Env::new("sameid") else { return };
    let quiet = e.dry(&[]);
    assert!(quiet.status.success(), "{}", stderr(&quiet));
    assert!(!stderr(&quiet).contains("Flatpak installed in"), "{}", stderr(&quiet));
    std::fs::create_dir_all(e.p("fp-sys/app/org.gnome.TextEditor/current")).unwrap();
    let o = e.dry(&[]);
    assert!(o.status.success(), "{:?}: {}", o.status, stderr(&o));
    let err = stderr(&o);
    assert!(
        err.contains(&format!(
            "app ID {} is also the ID of the Flatpak installed in {}",
            APP,
            e.p("fp-sys")
        )),
        "{}",
        err
    );
    assert_eq!(err.matches("Flatpak installed in").count(), 1, "{}", err);
    // the package's own claim is refused, as before
    e.profile(|v| {
        v["match"]["source"] = json!("strict");
        v["match"]["method"] = json!("own-id");
    });
    refused(
        &e.dry(&[]),
        126,
        "belongs to the Flatpak installed in",
        "own-id next to the Flatpak",
    );
}

/// `options.ioUring = "deny"` (docs/security-tradeoffs.md 1.5): bwrap
/// refuses `--seccomp` together with `--add-seccomp-fd`, so Flatpak's
/// filter moves to `--add-seccomp-fd` as well, first, and the flatnix-only
/// stacked/no-io-uring.bpf follows it. Without it (the default) the argv
/// keeps Flatpak's single `--seccomp`. GUI and cli profiles alike.
#[test]
fn io_uring_deny_stacks_the_seccomp_filters() {
    let Some(e) = Env::new("io-uring") else { return };
    let seccomp_opts = |a: &[String]| -> Vec<String> {
        a.windows(2)
            .filter(|w| w[0] == "--seccomp" || w[0] == "--add-seccomp-fd")
            .map(|w| format!("{} {}", w[0], w[1]))
            .collect()
    };
    let flatpak = vec!["--seccomp {fd:seccomp}".to_string()];
    let stacked = vec![
        "--add-seccomp-fd {fd:seccomp}".to_string(),
        "--add-seccomp-fd {fd:seccomp-no-io-uring}".to_string(),
    ];
    // the default: absent, and an explicit "allow"
    e.profile(|_| {});
    assert_eq!(seccomp_opts(&e.args(&[])), flatpak);
    e.profile(|v| v["options"]["ioUring"] = json!("allow"));
    assert_eq!(seccomp_opts(&e.args(&[])), flatpak);
    // deny: both through --add-seccomp-fd, Flatpak's first
    e.profile(|v| v["options"]["ioUring"] = json!("deny"));
    assert_eq!(seccomp_opts(&e.args(&[])), stacked);
    // with another Flatpak variant, too (devel.bpf below the stacked one)
    e.profile(|v| {
        v["options"]["ioUring"] = json!("deny");
        v["permissions"]["context"]["features"] = json!(["devel"]);
    });
    assert_eq!(seccomp_opts(&e.args(&[])), stacked);
    // a cli sandbox (run from a project directory below the home)
    let proj = e.p("home/proj");
    std::fs::create_dir_all(&proj).unwrap();
    let cli_args = |e: &Env| -> Vec<String> {
        let prof = e.p("profile.json");
        let o = e
            .cmd(&["--profile", &prof, "--print-bwrap-args=json"])
            .current_dir(&proj)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        v["bwrap"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect()
    };
    e.cli_profile(|v| v["options"]["ioUring"] = json!("deny"));
    assert_eq!(seccomp_opts(&cli_args(&e)), stacked);
    e.cli_profile(|_| {});
    assert_eq!(seccomp_opts(&cli_args(&e)), flatpak);
    // anything else is refused with the profile
    e.profile(|v| v["options"]["ioUring"] = json!("off"));
    let o = e.dry(&[]);
    assert!(!o.status.success() && stderr(&o).contains("ioUring"), "{}", stderr(&o));
    // the real filters directory has the stacked filter
    assert!(PathBuf::from(&e.s.filters).join("stacked/no-io-uring.bpf").is_file());
}

/// What stays refused below /etc (docs/cli-sandbox.md 5.5): a writable bind,
/// a file that the user can change, and the places that flatnix fills or that
/// hold secrets. What is bound is tested in etcfiles.rs and `vm-cli-grants`.
#[test]
fn cli_binds_below_etc_refused() {
    let Some(e) = Env::new("etcrefused") else { return };
    let proj = e.p("home/proj");
    std::fs::create_dir_all(&proj).unwrap();
    e.put("home/rules.json", "{}");
    let refuse = |dest: &str, mode: &str, msg: &str| {
        let bind = json!({ "src": "~/rules.json", "dest": dest, "mode": mode });
        e.cli_profile(|v| v["cli"]["binds"] = json!([bind.clone()]));
        let o = cli_dry(&e, &proj).expect_err(&bind.to_string());
        refused(&o, 125, msg, &bind.to_string());
    };
    refuse("/etc/tool/rules.json", "ro", "somebody other than root can change");
    refuse("/etc/tool/rules.json", "rw", "read-only");
    for d in ["/etc/passwd", "/etc/shadow", "/etc/ssl/certs/ca-bundle.crt", "/etc"] {
        refuse(d, "ro", "is reserved");
    }
}

/// The file that a bind needs in the private home or in ~/.var/app/<appId>
/// is an ordinary one, and it goes when the bind does (docs/cli-sandbox.md
/// 9.4). bwrap's own has mode 0444, so the tool could not write it later.
#[test]
fn the_file_below_a_bind_goes_with_it() {
    let Some(e) = Env::new("mountpoint") else { return };
    let proj = e.p("home/proj");
    std::fs::create_dir_all(&proj).unwrap();
    e.put("home/settings.json", "{}");
    let stub = e.p("bwrap");
    std::fs::write(&stub, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    let start = || {
        let prof = e.p("profile.json");
        let o = e.cmd(&["--profile", &prof]).current_dir(&proj).output().unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
    };
    let cli = |binds: Value| {
        e.cli_profile(|v| {
            v["cli"]["binds"] = binds;
            v["tools"]["bwrap"] = json!(stub);
        });
        start();
    };
    let app = |binds: Value| {
        e.profile(|v| {
            v["permissions"]["extraBinds"] = binds;
            v["tools"]["bwrap"] = json!(stub);
        });
        start();
    };
    let name = serde_json::from_str::<Value>(CLI_EXAMPLE).unwrap()["cli"]["name"].clone();
    let in_cli = e.p(&format!("home/.var/cli/{}/.tool.json", name.as_str().unwrap()));
    cli(json!([{ "src": "~/settings.json", "dest": "~/.tool.json", "mode": "rw" }]));
    let mode = |p: &str| std::fs::metadata(p).map(|m| m.permissions().mode() & 0o7777).ok();
    assert_eq!(mode(&in_cli), Some(0o600), "{}", in_cli);
    cli(json!([]));
    assert!(std::fs::symlink_metadata(&in_cli).is_err(), "{} is still there", in_cli);

    let in_app = e.p(&format!("home/.var/app/{}/config/tool.json", APP));
    let dest = format!("~/.var/app/{}/config/tool.json", APP);
    app(json!([{ "src": e.p("home/settings.json"), "dest": dest, "mode": "ro" }]));
    assert_eq!(mode(&in_app), Some(0o600), "{}", in_app);
    app(json!([]));
    assert!(std::fs::symlink_metadata(&in_app).is_err(), "{} is still there", in_app);
}

/// allowNixDaemon (docs/cli-sandbox.md 5.9): with the untrusted proxy in
/// the profile the sandbox's daemon socket directory is the proxy's (in
/// the instance's private directory), never the host's; without it, the
/// host's. A dry run starts no proxy. Skipped where the host has no Nix
/// daemon socket (the launcher then binds none).
#[test]
fn nix_daemon_socket_is_the_proxy_s_when_there_is_one() {
    const SOCK: &str = "/nix/var/nix/daemon-socket";
    if !std::path::Path::new(SOCK).is_dir() {
        common::skip(&format!("no {} on this host", SOCK));
        return;
    }
    let Some(e) = Env::new("nixdaemon") else { return };
    let proj = format!("{}/proj", e.home());
    std::fs::create_dir_all(&proj).unwrap();
    let nix = e.s.a_exe.clone();
    for proxy in [true, false] {
        let nix = nix.clone();
        e.cli_profile(move |v| {
            v["cli"]["nixStore"] = json!("all");
            v["cli"]["nixDaemon"] = json!(true);
            v["cli"]["nixDaemonTrust"] = json!("untrusted");
            if proxy {
                v["cli"]["nixDaemonProxy"] = json!(nix);
            }
        });
        let prof = e.p("profile.json");
        let o = e
            .cmd(&["--profile", &prof, "--print-bwrap-args=json"])
            .current_dir(&proj)
            .output()
            .unwrap();
        assert!(o.status.success(), "proxy {}: {}", proxy, stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let a: Vec<String> = v["bwrap"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        let srcs: Vec<&String> = a
            .windows(3)
            .filter(|w| w[0] == "--ro-bind" && w[2] == SOCK)
            .map(|w| &w[1])
            .collect();
        assert_eq!(srcs.len(), 1, "proxy {}: {:?}", proxy, a);
        if proxy {
            assert!(
                srcs[0].ends_with("-private/nix-daemon") && srcs[0].starts_with(&e.rt()),
                "proxy: the sandbox gets {}",
                srcs[0]
            );
        } else {
            assert_eq!(srcs[0], SOCK);
        }
        assert_eq!(v["env"]["NIX_REMOTE"], json!("daemon"), "proxy {}", proxy);
    }
}

/// allowNixDaemon sets NIX_PATH (docs/cli-sandbox.md 5.9), so that
/// `nix-shell -p` finds nixpkgs: from the host's value without what names a
/// private path. The user's own `env` and `envPassthrough` win, and a
/// sandbox without the daemon gets nothing. No value adds a mount.
#[test]
fn nix_daemon_sets_the_search_path() {
    let Some(e) = Env::new("nixpath") else { return };
    let proj = format!("{}/proj", e.home());
    std::fs::create_dir_all(&proj).unwrap();
    let store = e.s.a.clone();
    symlink(&store, e.p("home/channel")).unwrap();
    let run = |host: Option<&str>, daemon: bool, f: &dyn Fn(&mut Value)| -> (Value, Vec<String>) {
        e.cli_profile(|v| {
            v["cli"]["nixStore"] = json!("all");
            v["cli"]["nixDaemon"] = json!(daemon);
            if daemon {
                v["cli"]["nixDaemonTrust"] = json!("inherit");
            }
            f(v);
        });
        let prof = e.p("profile.json");
        let mut c = e.cmd(&["--profile", &prof, "--print-bwrap-args=json"]);
        if let Some(h) = host {
            c.env("NIX_PATH", h);
        }
        let o = c.current_dir(&proj).output().unwrap();
        assert!(o.status.success(), "{:?}: {}", host, stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let mounts = v["bwrap"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        (v["env"]["NIX_PATH"].clone(), mounts)
    };
    let plain = |_: &mut Value| {};
    let flake = json!("nixpkgs=flake:nixpkgs");
    assert_eq!(run(Some("nixpkgs=flake:nixpkgs"), true, &plain).0, flake);
    // a channel's link in the home directory: the store path it leads to
    let chan = format!("nixpkgs={}", e.p("home/channel"));
    assert_eq!(run(Some(&chan), true, &plain).0, json!(format!("nixpkgs={}", store)));
    // private paths and URLs stay out, and mount nothing
    let private = format!("nixpkgs={}:x=https://example.org/x?key=1", e.p("home/Documents"));
    let (got, args) = run(Some(&private), true, &plain);
    assert_eq!(got, flake);
    assert!(
        !args
            .iter()
            .any(|a| a.contains("Documents") || a.contains("example.org")),
        "{:?}",
        args
    );
    // nor does the debug line show a part of a URL, which can hold a token
    run(None, true, &plain); // writes the profile
    let prof = e.p("profile.json");
    let mut c = e.cmd(&["--profile", &prof, "--print-bwrap-args=json"]);
    // pragma: allowlist nextline secret
    c.env(
        "NIX_PATH",
        "nixpkgs=https://user:SECRETTOKEN@example.org/x.tar.gz?key=1",
    );
    let o = c.env("FLATNIX_DEBUG", "1").current_dir(&proj).output().unwrap();
    let err = stderr(&o);
    let line = err
        .lines()
        .find(|l| l.contains("left out of NIX_PATH"))
        .expect("a debug line");
    assert!(line.ends_with(": nixpkgs, 1 without a name"), "{}", line);
    assert!(!err.contains("SECRETTOKEN") && !err.contains("example.org"), "{}", err);
    assert_eq!(run(Some(""), true, &plain).0, json!(""));
    // the user's choice wins
    for (value, want) in [(json!("x=/y"), json!("x=/y")), (Value::Null, Value::Null)] {
        let set = |v: &mut Value| v["permissions"]["environment"] = json!({ "NIX_PATH": value.clone() });
        assert_eq!(run(Some(&chan), true, &set).0, want);
    }
    let pass = |v: &mut Value| v["options"]["extraEnvPassthrough"] = json!(["NIX_PATH"]);
    assert_eq!(run(Some(&private), true, &pass).0, json!(private));
    assert_eq!(run(Some(&chan), false, &plain).0, Value::Null);
}

const FLATPAK_PORTAL: &str = "org.freedesktop.portal.Flatpak";

/// A runtime directory whose `.dbus-proxy/session-bus-proxy-XXXXXX` fits
/// in `sun_path` (107 bytes): `rt` itself when short enough, else a fresh
/// 0700 directory under /tmp, removed on drop.
struct ShortDir(PathBuf, bool);

impl ShortDir {
    fn new(rt: &str) -> ShortDir {
        const SUFFIX: usize = "/.dbus-proxy/session-bus-proxy-XXXXXX".len();
        if rt.len() + SUFFIX <= 107 {
            return ShortDir(PathBuf::from(rt), false);
        }
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = PathBuf::from(format!("/tmp/fnx-rt-{}-{}", std::process::id(), n));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
        ShortDir(d, true)
    }
}

impl Drop for ShortDir {
    fn drop(&mut self) {
        if self.1 {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

impl Env {
    /// A dry run of `profile.json` with a session bus: its proxy arguments
    /// and stderr.
    ///
    /// The proxy's socket path has to fit in a unix socket address, so the
    /// run gets a short XDG_RUNTIME_DIR when the test's own is too long
    /// (a nix-shell TMPDIR).
    fn proxy(&self) -> (Vec<String>, String) {
        let prof = self.p("profile.json");
        let rt = ShortDir::new(&self.rt());
        let bus = format!("unix:path={}/bus", rt.0.display());
        let o = self
            .cmd(&["--profile", &prof, "--print-bwrap-args=json"])
            .env("XDG_RUNTIME_DIR", &rt.0)
            .env("DBUS_SESSION_BUS_ADDRESS", &bus)
            .output()
            .unwrap();
        assert!(o.status.success(), "{:?}: {}", o.status, stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let a = v["proxy"]
            .as_array()
            .expect("a session-bus proxy")
            .iter()
            .map(|a| a.as_str().unwrap().to_string())
            .collect();
        (a, stderr(&o))
    }
}

/// The session-bus proxy takes Spawn access from the profile's
/// `options.spawn` (absent is `none`, as in the instance record): without
/// access it lets only CreateUpdateMonitor through to the Flatpak portal
/// (architecture.md 6.7, spawn.md 5.1).
#[test]
fn spawn_access_reaches_the_proxy() {
    let Some(e) = Env::new("spawn-proxy") else { return };
    let all = format!("--call={}=*", FLATPAK_PORTAL);
    let monitor = format!("--call={0}={0}.CreateUpdateMonitor", FLATPAK_PORTAL);
    for (spawn, reachable) in [
        (None, false),
        (Some("none"), false),
        (Some("sandbox"), true),
        (Some("all"), true),
    ] {
        for dl in [false, true] {
            e.profile(|v| {
                v["options"]["dynamicLauncher"] = json!(dl);
                if let Some(s) = spawn {
                    v["options"]["spawn"] = json!(s);
                }
            });
            let (a, _) = e.proxy();
            let what = format!("spawn={:?} dynamicLauncher={}", spawn, dl);
            if reachable {
                assert!(
                    a.contains(&all) || (dl && a.contains(&"--call=org.freedesktop.portal.*=*".to_string())),
                    "{}: {:?}",
                    what,
                    a
                );
            } else {
                assert!(a.contains(&monitor), "{}: {:?}", what, a);
                assert!(!a.contains(&all), "{}: {:?}", what, a);
                assert!(
                    !a.contains(&"--call=org.freedesktop.portal.*=*".to_string()),
                    "{}: {:?}",
                    what,
                    a
                );
            }
            assert_eq!(
                a.contains(&"--call=org.freedesktop.portal.Desktop=*".to_string())
                    || a.contains(&"--call=org.freedesktop.portal.*=*".to_string()),
                dl,
                "{}: {:?}",
                what,
                a
            );
        }
    }
}

/// A grant that covers both the desktop portal and the Flatpak portal,
/// with neither option, is lowered with a warning that names both
/// options; an app ID that covers both is refused naming both.
#[test]
fn portal_grant_warning_names_every_option() {
    let Some(e) = Env::new("portal-warning") else { return };
    e.profile(|v| v["permissions"]["sessionBus"] = json!({ "org.freedesktop.portal.*": "talk" }));
    let (a, err) = e.proxy();
    assert!(a.contains(&"--see=org.freedesktop.portal.*".to_string()), "{:?}", a);
    for want in ["dynamicLauncher = true", "spawn = \"sandbox\" or \"all\""] {
        assert!(err.contains(want), "wanted {:?} in {}", want, err);
    }
    // one option set: the warning names only the other
    e.profile(|v| {
        v["permissions"]["sessionBus"] = json!({ "org.freedesktop.portal.*": "talk" });
        v["options"]["dynamicLauncher"] = json!(true);
    });
    let (_, err) = e.proxy();
    assert!(err.contains("spawn = \"sandbox\" or \"all\""), "{}", err);
    assert!(!err.contains("dynamicLauncher = true"), "{}", err);
}

/// An ephemeral run (`options.ephemeral` or `--ephemeral`): the data
/// directory is the launch's own, bound at ~/.var/app/<appId> after the
/// tmpfs on ~/.var/app; the host's directory is neither exported nor
/// created, and the eol-rebase migration does not run. A cli profile
/// refuses `--ephemeral`.
#[test]
fn ephemeral_data_directory() {
    let Some(e) = Env::new("ephemeral") else { return };
    let apps = format!("{}/.var/app", e.home());
    let own = format!("{}/{}", apps, APP);
    let bind = |a: &[String]| find(a, &["--bind-fd", "{fd:ephemeral-app-data}", &own]);
    // a normal dry run exports the real directory
    let a = e.args(&[]);
    assert!(bind(&a).is_none(), "{:?}", a);
    for (how, args) in [("profile", false), ("flag", true)] {
        e.profile(|v| {
            if !args {
                v["options"]["ephemeral"] = json!(true);
            }
            v["match"]["eolRebasedFrom"] = json!("org.example.Old");
        });
        std::fs::create_dir_all(format!("{}/org.example.Old", apps)).unwrap();
        let prof = e.p("profile.json");
        let mut argv = vec!["--profile", prof.as_str(), "--print-bwrap-args=json"];
        if args {
            argv.push("--ephemeral");
        }
        let o = e.cmd(&argv).output().unwrap();
        assert!(o.status.success(), "{}: {}", how, stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        let a: Vec<String> = v["bwrap"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap().to_string())
            .collect();
        let at = bind(&a).unwrap_or_else(|| panic!("{}: no ephemeral bind: {:?}", how, a));
        let hide = find(&a, &["--tmpfs", &apps])
            .or_else(|| find(&a, &["--dir", &apps]))
            .unwrap_or_else(|| panic!("{}: ~/.var/app not hidden: {:?}", how, a));
        assert!(hide < at, "{}: the bind must come after the tmpfs: {:?}", how, a);
        // the real directory (and the old ID's) is not shown
        for p in [own.as_str(), &format!("{}/org.example.Old", apps)] {
            assert!(
                find(&a, &["--bind", p, p]).is_none(),
                "{}: {} exported: {:?}",
                how,
                p,
                a
            );
        }
        assert!(!std::path::Path::new(&own).exists(), "{}: {} created", how, own);
        assert!(std::path::Path::new(&format!("{}/org.example.Old", apps)).is_dir());
        // the app's XDG directories are still where Flatpak puts them
        assert_eq!(v["env"]["XDG_DATA_HOME"], json!(format!("{}/data", own)), "{}", how);
    }
    e.cli_profile(|_| {});
    let prof = e.p("profile.json");
    let o = e
        .cmd(&["--profile", &prof, "--print-bwrap-args=json", "--ephemeral"])
        .output()
        .unwrap();
    refused(&o, 125, "--ephemeral is for apps", "cli --ephemeral");
}

/// options.dconf (security-tradeoffs.md 4.17): off, no file under /etc/glib-2.0/settings; on, the defaults and
/// locks of the app's own path are bound there, and a dry run writes no
/// keyfile into the app's data directory.
#[test]
fn dconf_defaults_and_locks_only_when_enabled() {
    use flatnix::gvariant::{Type, Value as V};
    use flatnix::gvdb::writer::dconf_db;
    let Some(e) = Env::new("dconf") else { return };
    let s = |x: &str| V::Str(x.into());
    let st = Type::Basic(b's');
    let site = dconf_db(
        &[
            ("/org/gnome/TextEditor/style", st.clone(), s("system")),
            ("/org/other/App/k", st.clone(), s("other")),
        ],
        &["/org/gnome/TextEditor/style"],
    );
    std::fs::write(e.p("site.db"), site).unwrap();
    let user = dconf_db(&[("/org/gnome/TextEditor/style", st, s("mine"))], &[]);
    e.put("home/.config/dconf/user", "");
    std::fs::write(e.p("home/.config/dconf/user"), user).unwrap();
    e.put(
        "rt/dconf/profile",
        &format!("user-db:user\nfile-db:{}\n", e.p("site.db")),
    );
    let defaults = [
        "--ro-bind-data",
        "{fd:dconf-defaults}",
        "/etc/glib-2.0/settings/defaults",
    ];
    let locks = ["--ro-bind-data", "{fd:dconf-locks}", "/etc/glib-2.0/settings/locks"];
    let set = |on: bool| {
        e.profile(|v| {
            v["permissions"]["dconf"] = json!({ "migrate-path": "/org/gnome/TextEditor/" });
            if on {
                v["options"]["dconf"] = json!(true);
            }
        })
    };
    set(false);
    let a = e.args(&[]);
    assert!(!a.iter().any(|x| x.contains("glib-2.0/settings")), "{:?}", a);
    set(true);
    let a = e.args(&[]);
    assert!(find(&a, &defaults).is_some(), "{:?}", a);
    assert!(find(&a, &locks).is_some(), "{:?}", a);
    let kf = format!("{}/.var/app/{}/config/glib-2.0/settings/keyfile", e.home(), APP);
    assert!(!std::path::Path::new(&kf).exists(), "a dry run wrote {}", kf);
}

/// [+] Audit mode (`FLATNIX_AUDIT=1`, launcher/src/run/audit.rs) changes
/// only the proxy's arguments: `--log` for the session bus, nothing in the
/// app's bwrap arguments. A dry run shows both.
#[test]
fn audit_mode_adds_only_the_session_log_to_the_proxy() {
    let Some(e) = Env::new("audit") else { return };
    e.profile(|_| {});
    let prof = e.p("profile.json");
    let rt = ShortDir::new(&e.rt());
    let bus = format!("unix:path={}/bus", rt.0.display());
    let dry = |env: &[(&str, &str)]| {
        let mut c = e.cmd(&["--profile", &prof, "--print-bwrap-args=json", "--with-proxy"]);
        c.env("XDG_RUNTIME_DIR", &rt.0).env("DBUS_SESSION_BUS_ADDRESS", &bus);
        for (k, v) in env {
            c.env(k, v);
        }
        let o = c.output().unwrap();
        assert!(o.status.success(), "{:?}: {}", o.status, stderr(&o));
        let v: Value = serde_json::from_slice(&o.stdout).unwrap();
        (v["bwrap"].clone(), v["proxy"].clone(), stderr(&o))
    };
    let (bw, px, _) = dry(&[]);
    let (bw_a, px_a, err_a) = dry(&[("FLATNIX_AUDIT", "1")]);
    assert_eq!(bw, bw_a, "audit mode changed the app's bwrap arguments");
    let logs = |p: &Value| p.as_array().unwrap().iter().filter(|a| *a == "--log").count();
    assert_eq!(logs(&px), 0, "{:?}", px);
    assert_eq!(logs(&px_a), 1, "{:?}", px_a);
    // the rest of the proxy's arguments are the same
    let without = |p: &Value| -> Vec<Value> {
        p.as_array()
            .unwrap()
            .iter()
            .filter(|a| *a != "--log")
            .cloned()
            .collect()
    };
    assert_eq!(without(&px), without(&px_a));
    assert!(!err_a.contains("FLATNIX_AUDIT"), "{}", err_a);
    // any value but 1 is off
    let (_, px_0, _) = dry(&[("FLATNIX_AUDIT", "0")]);
    assert_eq!(logs(&px_0), 0, "{:?}", px_0);
    // the proxy writes one log for every bus: audit mode reads the session
    // bus's, so another bus's log request is dropped with a warning
    let (_, px_s, err_s) = dry(&[("FLATNIX_AUDIT", "1"), ("FLATNIX_LOG_DBUS", "session,system,a11y")]);
    assert_eq!(logs(&px_s), 1, "{:?}", px_s);
    assert!(err_s.contains("FLATNIX_LOG_DBUS=system/a11y ignored"), "{}", err_s);
}

/// [+] Without a filtered session bus there is nothing to audit; the launch
/// says so and goes on unchanged.
#[test]
fn audit_mode_without_a_session_bus_proxy_says_so() {
    let Some(e) = Env::new("audit-nobus") else { return };
    e.profile(|v| {
        v["permissions"]["context"]["sockets"] = json!(["session-bus"]);
    });
    let prof = e.p("profile.json");
    let rt = ShortDir::new(&e.rt());
    let o = e
        .cmd(&["--profile", &prof, "--print-bwrap-args=json"])
        .env("XDG_RUNTIME_DIR", &rt.0)
        .env("FLATNIX_AUDIT", "1")
        .output()
        .unwrap();
    assert!(o.status.success(), "{:?}: {}", o.status, stderr(&o));
    assert!(
        stderr(&o).contains("FLATNIX_AUDIT: the app has no filtered session bus"),
        "{}",
        stderr(&o)
    );
}

/// [+] `options.network` (docs/configuration.md, "Network control"): with
/// the network, a private namespace that bwrap holds until pasta has
/// connected it (gate.rs), and the synthesised resolv.conf; pasta's argv
/// in the dry run's `network`. Without the network, or without the option,
/// the launch is as before: no pasta, no extra bwrap options.
#[test]
fn network_option_private_namespace() {
    let Some(e) = Env::new("network") else { return };
    let pasta = e.s.b_exe.clone();
    let run = |shared: Value, network: Option<&str>| -> Value {
        let pasta = pasta.clone();
        let network = network.map(str::to_string);
        e.profile(move |v| {
            v["permissions"]["context"]["shared"] = shared;
            if let Some(n) = network {
                v["options"]["network"] = json!(n);
                v["tools"]["pasta"] = json!(pasta);
            }
        });
        let o = e.dry(&[]);
        assert!(o.status.success(), "{:?}: {}", o.status, stderr(&o));
        serde_json::from_slice(&o.stdout).unwrap()
    };
    let strs = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect())
            .unwrap_or_default()
    };
    // the default: the host's namespace
    let host = run(json!(["network"]), None);
    let a = strs(&host["bwrap"]);
    assert!(host["network"].is_null());
    assert!(!a.contains(&"--unshare-net".to_string()));
    for mode in ["no-loopback", "no-lan"] {
        let d = run(json!(["network"]), Some(mode));
        let a = strs(&d["bwrap"]);
        assert!(a.contains(&"--unshare-net".to_string()), "{}", mode);
        assert!(find(&a, &GATE).is_some(), "{}: {:?}", mode, a);
        assert!(
            find(&a, &["--ro-bind-data", "{fd:resolv-conf}", "/etc/resolv.conf"]).is_some(),
            "{}: {:?}",
            mode,
            a
        );
        assert!(find(&a, &["--ro-bind", "/etc/resolv.conf", "/etc/resolv.conf"]).is_none());
        let p = strs(&d["network"]);
        assert_eq!(p.first(), Some(&pasta), "{}", mode);
        assert!(
            find(&p, &["--map-host-loopback", "none"]).is_some(),
            "{}: {:?}",
            mode,
            p
        );
        for k in ["--tcp-ports", "--udp-ports", "--tcp-ns", "--udp-ns"] {
            assert!(find(&p, &[k, "none"]).is_some(), "{}: {}", mode, k);
        }
        // the host's abstract sockets are not in the namespace: Landlock
        // decides as for an app without the host network
        let ll = &d["landlock"];
        if !ll.is_null() {
            assert!(
                strs(&ll["scoped"]).contains(&"abstract-unix-socket".to_string()),
                "{}: {}",
                mode,
                ll
            );
        }
    }
    // the option without the network: an empty namespace as before, no pasta
    let d = run(json!([]), Some("no-lan"));
    let a = strs(&d["bwrap"]);
    assert!(d["network"].is_null());
    assert!(a.contains(&"--unshare-net".to_string()));
}

/// [+] `cli.<name>.networkMode` (docs/cli-sandbox.md 5.7): a cli profile
/// with the network and `options.network` takes the code path of apps: a
/// private namespace held until pasta has connected it, the synthesised
/// resolv.conf, pasta's argv in the dry run. Without the option, the
/// host's namespace as before.
#[test]
fn cli_network_mode_private_namespace() {
    let Some(e) = Env::new("cli-network") else { return };
    let pasta = e.s.b_exe.clone();
    let proj = e.p("home/proj");
    std::fs::create_dir_all(&proj).unwrap();
    let run = |network: Option<&str>| -> Value {
        let pasta = pasta.clone();
        let network = network.map(str::to_string);
        e.cli_profile(move |v| {
            v["permissions"]["context"]["shared"] = json!(["network"]);
            if let Some(n) = network {
                v["options"]["network"] = json!(n);
                v["tools"]["pasta"] = json!(pasta);
            }
        });
        let prof = e.p("profile.json");
        let o = e
            .cmd(&["--profile", &prof, "--print-bwrap-args=json"])
            .current_dir(&proj)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
        serde_json::from_slice(&o.stdout).unwrap()
    };
    let strs = |v: &Value| -> Vec<String> {
        v.as_array()
            .map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect())
            .unwrap_or_default()
    };
    let host = run(None);
    assert!(host["network"].is_null());
    assert!(!strs(&host["bwrap"]).contains(&"--unshare-net".to_string()));
    for mode in ["no-loopback", "no-lan"] {
        let d = run(Some(mode));
        let a = strs(&d["bwrap"]);
        assert!(a.contains(&"--unshare-net".to_string()), "{}", mode);
        assert!(find(&a, &GATE).is_some(), "{}: {:?}", mode, a);
        assert!(
            find(&a, &["--ro-bind-data", "{fd:resolv-conf}", "/etc/resolv.conf"]).is_some(),
            "{}: {:?}",
            mode,
            a
        );
        let p = strs(&d["network"]);
        assert_eq!(p.first(), Some(&pasta), "{}", mode);
        assert!(
            find(&p, &["--map-host-loopback", "none"]).is_some(),
            "{}: {:?}",
            mode,
            p
        );
    }
}

/// Host theming in an ephemeral run mounts the host's toolkit configuration
/// over the launch's own data directory: the host's `~/.var/app/<appId>`
/// (here its `config`, a link to a directory elsewhere) is never resolved,
/// so nothing of it reaches the bind destinations.
#[test]
fn ephemeral_host_theming_ignores_the_real_data_directory() {
    let Some(e) = Env::new("ephemeral-theming") else { return };
    let own = format!("{}/.var/app/{}", e.home(), APP);
    e.put(
        "home/.config/gtk-3.0/settings.ini",
        "[Settings]\ngtk-theme-name=Adwaita\n",
    );
    std::fs::create_dir_all(e.p("home/elsewhere")).unwrap();
    std::fs::create_dir_all(&own).unwrap();
    symlink(e.p("home/elsewhere"), format!("{}/config", own)).unwrap();
    e.profile(|v| {
        v["options"]["hostTheming"] = json!(true);
        v["options"]["ephemeral"] = json!(true);
    });
    let a = e.args(&[]);
    let dest = format!("{}/config/gtk-3.0", own);
    assert!(
        a.iter().any(|x| x == &dest || x.starts_with(&format!("{}/", dest))),
        "no host theming mount at {}: {:?}",
        dest,
        a
    );
    assert!(
        !a.iter().any(|x| x.contains("/elsewhere")),
        "the host's ~/.var/app/{}/config was resolved: {:?}",
        APP,
        a
    );
    // a normal run still follows the link, as before
    e.profile(|v| v["options"]["hostTheming"] = json!(true));
    let a = e.args(&[]);
    assert!(a.iter().any(|x| x.contains("/elsewhere/gtk-3.0")), "{:?}", a);
}

/// Set the filesystem permissions of `profile.json`.
fn grant(e: &Env, fs: &[&str]) {
    e.profile(|v| v["permissions"]["context"]["filesystems"] = json!(fs));
}

/// An app that may write a directory replaces a second grant below it with a
/// link: the next launch neither binds the target nor stays silent.
#[test]
fn link_grants_are_dropped_with_a_warning() {
    let Some(e) = Env::new("link-grants") else { return };
    let home = e.home();
    let link = e.p("home/.vmgrant/sub");
    std::fs::create_dir_all(e.p("home/.vmgrant")).unwrap();
    std::fs::create_dir_all(e.p("home/.ssh")).unwrap();
    std::fs::create_dir_all(e.p("home/.config")).unwrap();
    std::fs::create_dir_all(e.p("home/.var/app/org.example.Other")).unwrap();
    grant(&e, &["~/.vmgrant:create", "~/.vmgrant/sub"]);
    for target in [
        home.clone(),
        e.p("home/.ssh"),
        e.p("home/.var/app/org.example.Other"),
        e.p("home/.var/app"),
    ] {
        symlink(&target, &link).unwrap();
        let o = e.dry(&[]);
        let err = stderr(&o);
        assert!(o.status.success(), "{}", err);
        assert!(
            err.contains(&format!("{} is a symbolic link", link)) && err.contains(&format!("It leads to {}", target)),
            "{}",
            err
        );
        // the setting that shares the target, but never the whole home
        let hint = err.contains(". If you did, set apps.<name>.permissions = [ \"--filesystem=");
        // nor other sandboxes' data
        assert_eq!(hint, target.ends_with("/.ssh"), "{}", err);
        if let Some(r) = target.strip_prefix(&format!("{}/", home)).filter(|_| hint) {
            assert!(err.contains(&format!("\"--filesystem=~/{}\" ]", r)), "{}", err);
        }
        let a = e.args(&[]);
        assert!(find(&a, &["--bind", &target, &target]).is_none(), "{:?}", a);
        assert!(find(&a, &["--bind", &e.p("home/.vmgrant"), &e.p("home/.vmgrant")]).is_some());
        assert_eq!(e.access(&e.p("home/.ssh")), "hidden");
        std::fs::remove_file(&link).unwrap();
    }
    std::fs::create_dir(&link).unwrap();
    let a = e.args(&[]);
    assert!(find(&a, &["--bind", &link, &link]).is_some(), "{:?}", a);
    // the second bind of an xdg-config grant, at the app's own directory
    symlink(e.p("home/.config/secret"), e.p("home/.config/foo")).unwrap();
    std::fs::create_dir(e.p("home/.config/secret")).unwrap();
    grant(&e, &["xdg-config/foo"]);
    let secret = e.p("home/.config/secret");
    let mirrored = |a: &[String]| a.windows(2).any(|w| w[0] == "--bind" && w[1] == secret);
    assert!(mirrored(&e.args(&[])), "the user's link is followed");
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["xdg-config/foo"]);
        v["permissions"]["extraBinds"] = json!([{ "src": "~/.config", "dest": "/srv/c", "mode": "rw" }]);
    });
    assert!(!mirrored(&e.args(&[])), "one the app may have made is not");
}

/// An extraBinds source, or a cli bind, that the app may have replaced with
/// a link refuses the launch.
#[test]
fn link_bind_sources_are_refused() {
    let Some(e) = Env::new("link-binds") else { return };
    std::fs::create_dir_all(e.p("home/.ssh")).unwrap();
    std::fs::create_dir_all(e.p("home/Documents/real")).unwrap();
    let notes = e.p("home/Documents/notes");
    let with = |docs: bool, mode: &str| {
        e.profile(|v| {
            if docs {
                v["permissions"]["context"]["filesystems"] = json!(["~/Documents"]);
            }
            v["permissions"]["extraBinds"] = json!([{ "src": "~/Documents/notes", "dest": "/notes", "mode": mode }]);
        });
    };
    symlink(e.p("home/.ssh"), &notes).unwrap();
    for mode in ["ro", "rw"] {
        with(true, mode);
        refused(
            &e.dry(&[]),
            125,
            "is a symbolic link in a place this app can write",
            mode,
        );
        // no grant makes the directory writable: the user's link
        with(false, mode);
        assert!(e.args(&[]).iter().any(|a| a == "/notes"));
    }
    // the message names the target as the source, but not the home or the data
    // of other sandboxes
    std::fs::create_dir_all(e.p("home/.var/cli/tool")).unwrap();
    for (target, hint, why) in [
        (e.p("home/.ssh"), true, "is a symbolic link"),
        (e.p("home/.var/cli/tool"), false, "is a symbolic link"),
        (e.home(), false, "which is never bound"),
        (e.p("home/.var/app"), false, "which is never bound"),
    ] {
        std::fs::remove_file(&notes).unwrap();
        symlink(&target, &notes).unwrap();
        with(true, "ro");
        let err = stderr(&e.dry(&[]));
        assert_eq!(
            err.contains(&format!("If you did, use \"{}\" as the source", target)),
            hint,
            "{}",
            err
        );
        assert!(err.contains(why), "{}", err);
    }
    // a link to what the app can write anyway
    std::fs::remove_file(&notes).unwrap();
    symlink("real", &notes).unwrap();
    with(true, "rw");
    assert!(e.args(&[]).iter().any(|a| a == "/notes"));
}

/// A tool that can write ~/Documents gets no bind of the link `notes` in it.
fn refused_cli_link(e: &Env, mode: &str) {
    let proj = e.p("home/proj");
    std::fs::create_dir_all(&proj).unwrap();
    e.cli_profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["~/Documents"]);
        v["cli"]["binds"] = json!([{ "src": "~/Documents/notes", "dest": "/notes", "mode": mode }]);
    });
    let o = cli_dry(e, &proj).expect_err(mode);
    refused(&o, 125, "binds: source ~/Documents/notes: it leads to", mode);
    refused(&o, 125, "the host's system configuration or a Nix profile", mode);
}

/// The same for the user's Nix profile, which every host can have.
#[test]
fn a_tools_link_to_a_nix_profile_is_not_bound() {
    let Some(e) = Env::new("profile-link") else { return };
    std::fs::create_dir_all(e.p("home/Documents")).unwrap();
    for at in ["home/.nix-profile", "home/Documents/notes"] {
        symlink(&e.s.a, e.p(at)).unwrap();
    }
    for mode in ["ro", "rw"] {
        refused_cli_link(&e, mode);
    }
}

/// A granted link into the store does not bring the host's system in.
#[test]
fn granted_link_to_the_system_is_not_bound() {
    let Some(e) = Env::new("system-link") else { return };
    let Some(sys) = std::fs::canonicalize("/run/current-system").ok() else {
        common::skip("no /run/current-system on this host");
        return;
    };
    let sys = sys.to_str().unwrap();
    std::fs::create_dir_all(e.p("home/.config")).unwrap();
    // the system's store path is no secret (/proc/cmdline names it): a link
    // the app made straight to it is refused as a bind source as well
    std::fs::create_dir_all(e.p("home/Documents")).unwrap();
    symlink(sys, e.p("home/Documents/notes")).unwrap();
    for mode in ["ro", "rw"] {
        e.profile(|v| {
            v["permissions"]["context"]["filesystems"] = json!(["~/Documents"]);
            v["permissions"]["extraBinds"] = json!([{ "src": "~/Documents/notes", "dest": "/notes", "mode": mode }]);
        });
        refused(&e.dry(&[]), 125, "the host's system configuration", mode);
        // nor in a tool's sandbox
        refused_cli_link(&e, mode);
    }
    // and is not shown as the user directories' file
    symlink(sys, e.p("home/.config/user-dirs.dirs")).unwrap();
    grant(&e, &["home:ro", "xdg-config"]);
    let a = e.args(&[]);
    assert!(!a.iter().any(|x| x == sys), "{:?}", a);
    std::fs::remove_file(e.p("home/.config/user-dirs.dirs")).unwrap();
    // the second bind of an xdg-config grant, through a link that no export
    // records
    if let Ok(p) = std::fs::canonicalize("/nix/var/nix/profiles/system") {
        symlink("/nix/var/nix/profiles/system", e.p("home/.config/foo")).unwrap();
        grant(&e, &["xdg-config/foo:ro"]);
        let a = e.args(&[]);
        assert!(!a.iter().any(|x| x == p.to_str().unwrap()), "{:?}", a);
        std::fs::remove_file(e.p("home/.config/foo")).unwrap();
    }
    symlink("/run/current-system", e.p("home/.config/foo")).unwrap();
    grant(&e, &["xdg-config/foo:ro"]);
    let o = e.dry(&[]);
    assert!(stderr(&o).contains("which is never bound"), "{}", stderr(&o));
    let a = e.args(&[]);
    assert!(
        !a.windows(2).any(|w| w[0].starts_with("--ro-bind") && w[1] == sys),
        "{:?}",
        a
    );
}

/// Names an app chose reach the terminal with control characters escaped.
#[test]
fn warnings_escape_control_characters() {
    let Some(e) = Env::new("escape") else { return };
    std::fs::create_dir_all(e.p("home/.vmgrant")).unwrap();
    let target = e.p("home/x\u{1b}]0;owned\u{7}");
    std::fs::create_dir(&target).unwrap();
    symlink(&target, e.p("home/.vmgrant/a")).unwrap();
    grant(&e, &["~/.vmgrant", "~/.vmgrant/a"]);
    let err = stderr(&e.dry(&[]));
    assert!(err.contains("x\\u{1b}]0;owned\\u{7}"), "{:?}", err);
    assert!(!err.contains('\u{1b}'), "{:?}", err);
}

/// A link to a directory that another grant shows is followed only if that
/// grant shows all of it: not what a denial hides or a later mount covers.
#[test]
fn links_to_partly_hidden_directories_are_refused() {
    let Some(e) = Env::new("partly-hidden") else { return };
    for d in ["home/.config/private", "home/.local/share/flatpak/overrides"] {
        std::fs::create_dir_all(e.p(d)).unwrap();
    }
    let config = e.p("home/.config");
    let mirrored = |a: &[String], name: &str| {
        a.windows(3)
            .any(|w| w[1] == config && w[2].ends_with(&format!("/config/{}", name)))
    };
    for (name, grants) in [
        ("foo", ["home", "!xdg-config/private", "xdg-config/foo"]),
        (
            "kdeglobals",
            ["home", "!xdg-config/private", "xdg-config/kdeglobals:ro"],
        ),
    ] {
        symlink(".", e.p(&format!("home/.config/{}", name))).unwrap();
        grant(&e, &grants);
        assert!(!mirrored(&e.args(&[]), name), "{}", name);
        std::fs::remove_file(e.p(&format!("home/.config/{}", name))).unwrap();
    }
    // Flatpak's directory below xdg-data
    symlink(".", e.p("home/.local/share/notes")).unwrap();
    for mode in ["rw", "ro"] {
        e.profile(|v| {
            v["permissions"]["context"]["filesystems"] = json!(["xdg-data"]);
            v["permissions"]["extraBinds"] = json!([{ "src": "~/.local/share/notes", "dest": "/notes", "mode": mode }]);
        });
        refused(&e.dry(&[]), 125, "is a symbolic link", mode);
    }
    // a read-only bind over a part of the home directory
    std::fs::create_dir_all(e.p("home/ro/sub")).unwrap();
    symlink("ro/sub", e.p("home/l")).unwrap();
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["home"]);
        v["permissions"]["extraBinds"] = json!([
            { "src": "~/ro", "dest": "~/ro", "mode": "ro" },
            { "src": "~/l", "dest": "/l", "mode": "rw" },
        ]);
    });
    refused(&e.dry(&[]), 125, "is a symbolic link", "read-only bind");
    // another directory bound over a part of it
    std::fs::create_dir_all(e.p("home/other")).unwrap();
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["home"]);
        v["permissions"]["extraBinds"] = json!([
            { "src": "~/other", "dest": "~/ro", "mode": "rw" },
            { "src": "~/l", "dest": "/l", "mode": "rw" },
        ]);
    });
    refused(&e.dry(&[]), 125, "is a symbolic link", "bind of another directory");
    // all of it is shown: followed
    e.profile(|v| {
        v["permissions"]["context"]["filesystems"] = json!(["home"]);
        v["permissions"]["extraBinds"] = json!([{ "src": "~/l", "dest": "/l", "mode": "rw" }]);
    });
    assert!(e.args(&[]).iter().any(|a| a == "/l"));
}

/// A cli bind through a link in the project does not reach the paths that
/// are read-only there.
#[test]
fn cli_binds_through_project_links_are_refused() {
    let Some(e) = Env::new("project-links") else { return };
    std::fs::create_dir_all(e.p("home/proj/.git/hooks")).unwrap();
    std::fs::create_dir_all(e.p("home/proj/cache")).unwrap();
    e.put("home/proj/.git/config", "");
    let prof = e.p("profile.json");
    let run = |src: &str| {
        e.cli_profile(|v| {
            v["cli"]["binds"] =
                json!([{ "src": src, "dest": "/srv/b", "mode": "rw", "optional": false, "create": false, "readOnly": [] }]);
        });
        e.cmd(&["--profile", &prof, "--print-bwrap-args=json"])
            .current_dir(e.p("home/proj"))
            .output()
            .unwrap()
    };
    for target in [".git/hooks", ".git", "cache", "."] {
        symlink(target, e.p("home/proj/link")).unwrap();
        refused(&run("~/proj/link"), 125, "is a symbolic link", target);
        std::fs::remove_file(e.p("home/proj/link")).unwrap();
    }
    // a link the project cannot have made is the user's
    std::fs::create_dir_all(e.p("home/shared")).unwrap();
    symlink("shared", e.p("home/link")).unwrap();
    let o = run("~/link");
    assert!(o.status.success(), "{}", stderr(&o));
}

/// `c` starts with a limit of `n` open files. `hard`: it cannot raise it.
fn limit_files(c: &mut Command, n: libc::rlim_t, hard: bool) {
    use std::os::unix::process::CommandExt;
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        c.pre_exec(move || {
            let mut l: libc::rlimit = std::mem::zeroed();
            libc::getrlimit(libc::RLIMIT_NOFILE, &mut l);
            l.rlim_cur = n;
            if hard {
                l.rlim_max = n;
            }
            match libc::setrlimit(libc::RLIMIT_NOFILE, &l) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            }
        })
    };
}

/// Each protected path is an open file until bwrap has mounted it. A launch
/// can need more of them than the soft limit allows. bwrap, and so the app,
/// still gets the limit that the launch was started with, and numbers below
/// it for its own files.
#[test]
fn many_protected_paths_leave_the_app_its_file_limit() {
    let Some(e) = Env::new("file-limit") else { return };
    for i in 0..30 {
        e.put(&format!("home/src/r{}/.git/config", i), "[core]\n");
    }
    // in place of bwrap: opens a file, as bwrap does, and shows its limits
    let stub = e.p("bwrap");
    std::fs::write(
        &stub,
        "#!/bin/sh\nwhile read -r l; do echo \"$l\"; done < /proc/self/limits\n",
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    // the real one runs an app that shows them
    for bwrap in std::iter::once(stub).chain(real_bwrap(&e)) {
        e.cli_profile(|v| {
            v["options"]["systemdScope"] = json!(false);
            v["tools"]["bwrap"] = json!(bwrap);
            v["cli"]["binds"] = ["/srv/x", "/srv/y", "/srv/z"]
                .iter()
                .map(|d| json!({ "src": "~/src", "dest": d, "mode": "rw" }))
                .collect();
        });
        let limits = "while read -r l; do echo \"$l\"; done < /proc/self/limits";
        let mut c = e.cmd(&["--profile", &e.p("profile.json"), "--", &e.s.a_exe, "-c", limits]);
        c.current_dir(e.p("home/src"));
        limit_files(&mut c, 128, false);
        let o = c.output().unwrap();
        assert!(o.status.success(), "{}: {:?}: {}", bwrap, o.status, stderr(&o));
        let limits = stdout(&o);
        let line = limits.lines().find(|l| l.starts_with("Max open files"));
        let soft = line.and_then(|l| l.split_whitespace().nth(3));
        assert_eq!(soft, Some("128"), "{}: {}", bwrap, limits);
    }
}
