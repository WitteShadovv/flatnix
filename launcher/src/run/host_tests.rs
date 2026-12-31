// SPDX-License-Identifier: GPL-3.0-or-later
//
//! A host for unit tests. A test makes the files that the host shall have and
//! runs one of the ignored tests of this program in a process whose root
//! directory they are. So /etc, /dev, /run and the store are the same on every
//! machine.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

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
