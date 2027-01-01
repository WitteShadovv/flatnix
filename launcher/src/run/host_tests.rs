// SPDX-License-Identifier: GPL-3.0-or-later
//
//! A host for unit tests. A test makes the files that the host shall have and
//! runs one of the ignored tests of this program in a process whose root
//! directory they are. So /etc, /dev, /run and the store are the same on every
//! machine.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use serde_json::json;

use super::*;

/// The user in there. The user namespace maps no ID, so all files are theirs.
pub(super) const UID: u32 = 65534;
/// What the process gets as input. It is JSON.
const INPUT: &str = "FLATNIX_TEST_HOST_INPUT";
/// Marks its answer among the lines of the test harness.
const ANSWER: &str = "FLATNIX_TEST_HOST_ANSWER";

/// `/nix/store/<hash>-<name>`, the same hash for all.
pub(super) fn store(name: &str) -> String {
    format!("/nix/store/{}-{}", "0".repeat(32), name)
}

pub(super) struct TestHost {
    base: PathBuf,
    root: PathBuf,
    /// The store paths of this program's libraries, and their directories.
    program: BTreeSet<String>,
    libraries: BTreeSet<String>,
}

impl Drop for TestHost {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl TestHost {
    /// An empty host with a home and a runtime directory. None where a process
    /// cannot have a root directory of its own.
    pub(super) fn new(name: &str) -> Option<TestHost> {
        let base = std::env::temp_dir().join(format!("flatnix-host-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let mapped: BTreeSet<&str> = maps
            .lines()
            .filter_map(|l| l.find("/nix/store/").map(|i| &l[i..]))
            .collect();
        let host = TestHost {
            root: base.join("host"),
            base,
            program: mapped.iter().filter_map(|f| util::store_root(f)).collect(),
            libraries: mapped.iter().map(|f| util::dirname(f)).collect(),
        };
        host.dir("/home/user");
        host.dir(&format!("/run/user/{}", UID));
        let rt = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(host.at(&format!("/run/user/{}", UID)), rt).unwrap();
        if host.program.is_empty() {
            crate::test_skip("the libraries of this program are not in the Nix store");
            return None;
        }
        if let Err(e) = host.command("no such test", &[]).and_then(|mut c| c.output()) {
            crate::test_skip(&format!("no root directory of its own for a process: {}", e));
            return None;
        }
        Some(host)
    }

    /// Where `path` of the host is for the test.
    pub(super) fn at(&self, path: &str) -> PathBuf {
        self.root.join(path.strip_prefix('/').unwrap())
    }

    pub(super) fn dir(&self, path: &str) {
        std::fs::create_dir_all(self.at(path)).unwrap();
    }

    pub(super) fn file(&self, path: &str, content: impl AsRef<[u8]>) {
        self.dir(&util::dirname(path));
        std::fs::write(self.at(path), content).unwrap();
    }

    /// `path` becomes a link to `target`.
    pub(super) fn link(&self, path: &str, target: &str) {
        self.dir(&util::dirname(path));
        symlink(target, self.at(path)).unwrap();
    }

    /// A socket on which nobody listens.
    pub(super) fn socket(&self, path: &str) {
        self.dir(&util::dirname(path));
        let at = util::cstr(self.at(path).to_str().unwrap()).unwrap();
        // SAFETY: valid C string.
        assert_eq!(unsafe { libc::mknod(at.as_ptr(), libc::S_IFSOCK | 0o600, 0) }, 0);
    }

    /// Runs the ignored test `test` of this program there. It gets `input` with
    /// `input()` and gives its answer with `answer()`.
    pub(super) fn run<T: serde::de::DeserializeOwned>(
        &self,
        test: &str,
        env: &[(&str, &str)],
        input: &impl serde::Serialize,
    ) -> T {
        let input = serde_json::to_string(input).unwrap();
        let env: Vec<_> = env.iter().copied().chain([(INPUT, input.as_str())]).collect();
        let o = self.command(test, &env).and_then(|mut c| c.output()).unwrap();
        let out = String::from_utf8_lossy(&o.stdout);
        let got = out.lines().find_map(|l| l.strip_prefix(ANSWER));
        let got = got.unwrap_or_else(|| panic!("{}{}", out, String::from_utf8_lossy(&o.stderr)));
        serde_json::from_str(got).unwrap()
    }

    /// This program with the root directory of the host. It sees the files of
    /// the host, /proc, itself and its libraries.
    fn command(&self, test: &str, env: &[(&str, &str)]) -> std::io::Result<std::process::Command> {
        let program = std::env::current_exe()?;
        let mut binds = Vec::new();
        let own = self.program.iter().map(Path::new);
        for dir in own.chain([Path::new("/proc"), program.parent().unwrap()]) {
            let at = self.at(dir.to_str().unwrap());
            std::fs::create_dir_all(&at)?;
            binds.push([dir, &at].map(|p| util::cstr(p.to_str().unwrap()).unwrap()));
        }
        let root = util::cstr(self.root.to_str().unwrap()).unwrap();
        let mut c = std::process::Command::new(&program);
        c.args(["--exact", test, "--ignored", "--nocapture", "--test-threads=1"])
            .env_clear()
            .env("LD_LIBRARY_PATH", Vec::from_iter(self.libraries.clone()).join(":"))
            .env("HOME", "/home/user")
            .env("XDG_RUNTIME_DIR", format!("/run/user/{}", UID))
            .envs(env.iter().copied());
        let enter = move || {
            let done = |r: libc::c_int| match r {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            };
            let none = std::ptr::null();
            // SAFETY: only syscalls, on strings made before the fork.
            unsafe {
                done(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS))?;
                for [dir, at] in &binds {
                    let flags = libc::MS_BIND | libc::MS_REC;
                    done(libc::mount(dir.as_ptr(), at.as_ptr(), none, flags, none.cast()))?;
                }
                done(libc::chroot(root.as_ptr()))?;
                done(libc::chdir(c"/".as_ptr()))
            }
        };
        // SAFETY: `enter` allocates nothing and takes no lock.
        unsafe { c.pre_exec(enter) };
        Ok(c)
    }
}

/// The input of a process that `TestHost::run` started, None in another one.
pub(super) fn input<T: serde::de::DeserializeOwned>() -> Option<T> {
    let v = std::env::var(INPUT).ok()?;
    Some(serde_json::from_str(&v).unwrap())
}

pub(super) fn answer(a: &impl serde::Serialize) {
    println!("\n{}{}", ANSWER, serde_json::to_string(a).unwrap());
}

const EXAMPLE: &str = include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json");

/// The environment of the launcher there.
pub(super) const ENV: [(&str, &str); 3] = [
    ("DISPLAY", ":7"),
    ("LANG", "de_CH.UTF-8"),
    ("LOCALE_ARCHIVE", "/run/current-system/sw/lib/locale/locale-archive"),
];

/// A host with the two apps of `profile`.
pub(super) fn app_host(name: &str) -> Option<TestHost> {
    let h = TestHost::new(name)?;
    for f in ["app/bin/app", "app/bin/env", "app/bin/sh", "bwrap/bin/bwrap"] {
        h.file(&store(f), "");
    }
    // one sock_filter each: open_seccomp_filter checks the size only
    for f in ["base", "multiarch"] {
        h.file(&store(&format!("filters/{}.bpf", f)), [0; 8]);
    }
    h.file(&store("closure/closure"), store("app"));
    // one has an FHS root, with a cache of its libraries in the caller
    h.dir(&store("fhs/usr/lib64"));
    h.link(&store("fhs/lib64"), "/usr/lib64");
    h.file(&store("fhs/etc/profile"), "");
    h.file(&store("closure/fhs"), [store("app"), store("fhs")].join("\n"));
    h.file("/caller/run/flatnix/fhs/ld.so.cache", "cache");
    // the user namespaces of a caller, which is the test's own process here
    h.file("/caller/run/.userns", "");
    h.file("/run/.userns", "");
    Some(h)
}

/// The same with everything that a sub-sandbox may get.
pub(super) fn full_host(name: &str) -> Option<TestHost> {
    let h = app_host(name)?;
    let rt = format!("/run/user/{}", UID);
    for d in ["block", "bus", "class", "dev", "devices"] {
        h.dir(&format!("/sys/{}", d));
    }
    for d in ["bus/usb", "dri", "input", "shm"] {
        h.dir(&format!("/dev/{}", d));
    }
    for f in ["kvm", "nvidia0", "nvidiactl", "udmabuf"] {
        h.file(&format!("/dev/{}", f), "");
    }
    for f in ["gai.conf", "host.conf", "hosts", "machine-id", "resolv.conf"] {
        h.file(&format!("/etc/{}", f), f);
    }
    h.file("/etc/group", format!("people:x:{}:\n", UID));
    h.file(
        "/etc/passwd",
        format!("user:x:{0}:{0}:A User:/home/user:/bin/sh\n", UID),
    );
    // the host's own store paths, and what leads to them
    for f in ["driver/lib/libGL.so", "driver-32/lib/libGL.so", "fontconfig/fonts.conf"] {
        h.file(&store(f), "");
    }
    for (path, target) in [
        ("/etc/alsa/conf.d/50-pipewire.conf", "pipewire/alsa.conf"),
        ("/etc/asound.conf", "alsa/asound.conf"),
        ("/etc/ssl/certs/ca-bundle.crt", "cacert/ca.crt"),
        ("/etc/ssl/certs/ca-certificates.crt", "cacert/ca.crt"),
        (ENV[2].1, "locales/lib/locale/locale-archive"),
    ] {
        h.file(&store(target), "");
        h.link(path, &store(target));
    }
    h.link("/etc/fonts", &store("fontconfig"));
    h.link("/run/opengl-driver", &store("driver"));
    h.link("/run/opengl-driver-32", &store("driver-32"));
    h.file(&store("tzdata/share/zoneinfo/Europe/Zurich"), "");
    h.link("/etc/zoneinfo", &store("tzdata/share/zoneinfo"));
    h.link("/etc/localtime", "/etc/zoneinfo/Europe/Zurich");
    h.dir(&store("mesa"));
    h.file("/etc/flatnix/driver", [store("driver"), store("mesa")].join("\n"));
    let index = json!({ "schemaVersion": 1, "closures": { store("driver"): "/etc/flatnix/driver" } });
    h.file("/etc/flatnix/host.json", index.to_string());
    // the user's fonts and sockets
    h.file(&store("font/share/fonts/mono.ttf"), "");
    h.link(
        &store("profile/share/fonts/mono.ttf"),
        &store("font/share/fonts/mono.ttf"),
    );
    h.link("/home/user/.nix-profile", &store("profile"));
    h.dir("/home/user/.local/share/fonts");
    h.dir("/srv/ro");
    h.dir("/srv/rw");
    h.socket("/tmp/.X11-unix/X7");
    h.socket(&format!("{}/pulse/native", rt));
    h.socket(&format!("{}/wayland-0", rt));
    Some(h)
}

/// The profile of an app of `app_host`. `fhs`: the one with an FHS root.
pub(super) fn profile(fhs: bool) -> serde_json::Value {
    let mut v: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    v["command"] = json!({
        "default": [store("app/bin/app")],
        "path": [store("app/bin")],
        "xdgDataDirs": [store("app/share")],
        "xdgConfigDirs": [store("app/etc/xdg")],
        "binaries": {},
    });
    v["storeClosure"] = json!(store(if fhs { "closure/fhs" } else { "closure/closure" }));
    v["hostClosures"]["fallback"] = json!("none");
    v["seccomp"]["filtersDir"] = json!(store("filters"));
    v["tools"]["bwrap"] = json!(store("bwrap/bin/bwrap"));
    v["fhs"] = json!({ "binSh": store("app/bin/sh"), "usrBinEnv": store("app/bin/env") });
    if fhs {
        v["fhs"]["rootfs"] = json!(store("fhs"));
        v["fhs"]["init"] = json!(store("app/bin/sh"));
    }
    v["options"]["waylandSecurityContext"] = json!("off");
    v["options"]["systemdScope"] = json!(false);
    v
}

/// An option of bwrap with its values per line. The test's store paths are
/// `@<name>`.
pub(super) fn options(args: Vec<String>) -> Vec<String> {
    let mut each: Vec<String> = Vec::new();
    for a in args {
        let a = a.replace(&store(""), "@");
        match each.last_mut().filter(|_| !a.starts_with("--")) {
            Some(option) => *option += &format!(" {}", a),
            None => each.push(a),
        }
    }
    each.iter().map(|o| o.trim_end().to_string()).collect()
}

/// The options of `table` that `on` has, in their order. A line can start with
/// what it needs, as `dri|all !clear: `. `!` is for what must not be there.
pub(super) fn expected(table: &str, on: &[&str]) -> Vec<String> {
    let one = |need: &str| match need.strip_prefix('!') {
        Some(name) => !on.contains(&name),
        None => on.contains(&need),
    };
    let has = |needs: &str| needs.split('|').any(one);
    let rows = table.trim().lines().map(|l| l.split_once(": ").unwrap_or(("", l)));
    rows.filter(|(needs, _)| needs.split_whitespace().all(has))
        .map(|(_, option)| option.to_string())
        .collect()
}

/// What differs between two lists of options, None if nothing does.
pub(super) fn difference(got: &[String], want: &[String]) -> Option<String> {
    let not_in = |a: &[String], b: &[String]| Vec::from_iter(a.iter().filter(|o| !b.contains(o)).cloned());
    let (new, gone) = (not_in(got, want), not_in(want, got));
    (got != want).then(|| format!("new {:?}, gone {:?}, or another order", new, gone))
}

/// The user of `TestHost`.
pub(super) fn test_user() -> Host {
    let dir = |name: &str| format!("/home/user/{}", name);
    let rt = format!("/run/user/{}", UID);
    Host {
        uid: UID,
        gid: UID,
        user: "user".into(),
        real_name: "A User".into(),
        home: "/home/user".into(),
        pw_home: "/home/user".into(),
        runtime_dir: rt.clone(),
        real_rt: rt,
        config_home: dir(".config"),
        cache_home: dir(".cache"),
        data_home: dir(".local/share"),
    }
}
