// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Port of Flatpak's common/flatpak-instance.c (instance id allocation, the
//! `.ref` locking scheme, per-app directories and garbage collection):
//   Copyright © 2018 Red Hat, Inc
//   Authors: Matthias Clasen <mclasen@redhat.com>
//!
//! The directories are shared with a real Flatpak installation on purpose
//! (architecture.md 6.1): numeric ids, same layout, same GC rules.

use std::os::fd::{AsRawFd, OwnedFd};

use crate::keyfile::KeyFile;
use crate::util::{self, Error, Result};

fn flock(t: i16) -> libc::flock {
    // SAFETY: zeroed flock is valid; fields set below.
    let mut l: libc::flock = unsafe { std::mem::zeroed() };
    l.l_type = t;
    l.l_whence = libc::SEEK_SET as i16;
    l.l_start = 0;
    l.l_len = 0;
    l
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn is_integer(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

pub struct Instance {
    pub id: String,
    pub dir: String,
    pub private_dir: String,
    /// Read lock on `<dir>/.ref`, O_CLOEXEC; released at execve, bwrap
    /// re-takes it via `--lock-file`.
    pub lock: OwnedFd,
}

pub struct PerApp {
    pub dir: String,
    pub lock_path: String,
    pub lock: OwnedFd,
}

/// `flatpak_instance_get_instances_directory`.
pub fn instances_dir(real_runtime_dir: &str) -> String {
    format!("{}/.flatpak", real_runtime_dir)
}

fn rm_rf(path: &str) {
    let _ = std::fs::remove_dir_all(path);
}

/// `flatpak_instance_gc_per_app_dirs`.
fn gc_per_app_dirs(base: &str, instance_id: &str) -> std::result::Result<(), String> {
    let info = std::fs::read_to_string(format!("{}/{}/info", base, instance_id)).map_err(|e| e.to_string())?;
    let kf = KeyFile::parse(&info);
    let app_id = if kf.has_group("Application") {
        kf.get_string("Application", "name")
    } else {
        kf.get_string("Runtime", "runtime")
    }
    .ok_or("no app id in info")?;
    if app_id.contains('/') || app_id.is_empty() || app_id.starts_with('.') {
        return Err("unexpected app id".into());
    }
    let per_app = format!("{}/{}", base, app_id);
    let dirfd =
        util::open_fd(&per_app, libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).map_err(|e| e.to_string())?;
    let lock = util::openat_fd(
        dirfd.as_raw_fd(),
        ".ref",
        libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC,
        0o600,
    )
    .map_err(|e| e.to_string())?;
    let l = flock(libc::F_WRLCK as i16);
    // SAFETY: valid fd and flock struct.
    if unsafe { libc::fcntl(lock.as_raw_fd(), libc::F_SETLK, &l) } < 0 {
        return Err("per-app dir in use".into());
    }
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid fd.
    if unsafe { libc::fstat(lock.as_raw_fd(), &mut st) } < 0 {
        return Err("fstat".into());
    }
    if st.st_mtime + 3 >= now() {
        return Err("lock file too recent, avoiding race condition".into());
    }
    // dev-shm: only remove a symlink to /dev/shm/flatpak-<app>-XXXXXX that
    // we own and that carries the .flatpak-tmpdir flag file.
    let link = format!("{}/dev-shm", per_app);
    if let Some(target) = util::readlink(&link) {
        if claim_temp_dir(&app_id, &target) {
            let _ = std::fs::remove_file(&link);
            rm_rf(&target);
        } else {
            let _ = std::fs::remove_file(&link);
        }
    }
    let tmp = format!("{}/tmp", per_app);
    if util::lstat(&tmp)
        .map(|s| util::is_type(&s, libc::S_IFLNK))
        .unwrap_or(false)
    {
        let _ = std::fs::remove_file(&tmp);
    } else {
        rm_rf(&tmp);
    }
    Ok(())
}

const DEV_SHM: &str = "/dev/shm";

/// `flatpak_instance_claim_per_app_temp_directory` for /dev/shm.
fn claim_temp_dir(app_id: &str, path: &str) -> bool {
    // SAFETY: trivial syscall.
    claim_temp_dir_in(DEV_SHM, app_id, path, unsafe { libc::geteuid() })
}

/// `claim_temp_dir` with the /dev/shm directory and the owner it requires
/// as parameters (tests).
fn claim_temp_dir_in(shm: &str, app_id: &str, path: &str, uid: libc::uid_t) -> bool {
    let Some(rest) = path.strip_prefix(shm).and_then(|r| r.strip_prefix('/')) else {
        return false;
    };
    if rest.contains('/') {
        return false;
    }
    let Some(r2) = rest.strip_prefix("flatpak-") else {
        return false;
    };
    let Some(r3) = r2.strip_prefix(app_id) else {
        return false;
    };
    if !r3.starts_with('-') {
        return false;
    }
    let Ok(dfd) = util::open_fd(
        path,
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0,
    ) else {
        return false;
    };
    // SAFETY: zeroed stat is valid.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid fd.
    if unsafe { libc::fstat(dfd.as_raw_fd(), &mut st) } < 0 || st.st_uid != uid {
        return false;
    }
    util::openat_fd(
        dfd.as_raw_fd(),
        ".flatpak-tmpdir",
        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NOCTTY,
        0,
    )
    .is_ok()
}

/// `flatpak_instance_iterate_all_and_gc`: remove all-digit instance
/// directories whose `.ref` is older than 3 s and not locked.
pub fn gc(base: &str) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if !is_integer(&name) {
            continue;
        }
        if !ent.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let ref_path = format!("{}/{}/.ref", base, name);
        let Ok(fd) = util::open_fd(&ref_path, libc::O_RDWR | libc::O_CLOEXEC, 0) else {
            continue;
        };
        // SAFETY: zeroed stat is valid.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: valid fd.
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
            continue;
        }
        if st.st_mtime + 3 >= now() {
            continue;
        }
        let mut l = flock(libc::F_WRLCK as i16);
        // SAFETY: valid fd and flock.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETLK, &mut l) } != 0 || l.l_type != libc::F_UNLCK as i16 {
            continue;
        }
        crate::debug(&format!("Cleaning up unused container id {}", name));
        if let Err(e) = gc_per_app_dirs(base, &name) {
            crate::debug(&format!("Not cleaning up per-app dir: {}", e));
        }
        rm_rf(&format!("{}/{}-private", base, name));
        rm_rf(&format!("{}/{}", base, name));
    }
}

/// [+] The `[Instance]` key that marks an ephemeral instance
/// (docs/configuration.md, "Ephemeral runs").
pub const EPHEMERAL_KEY: &str = "flatnix-ephemeral";

/// Whether another process holds a lock on `<base>/<id>/.ref` (the instance
/// runs: bwrap keeps it read-locked).
fn ref_locked(base: &str, id: &str) -> bool {
    let Ok(fd) = util::open_fd(&format!("{}/{}/.ref", base, id), libc::O_RDWR | libc::O_CLOEXEC, 0) else {
        return false;
    };
    let mut l = flock(libc::F_WRLCK as i16);
    // SAFETY: valid fd and flock.
    unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETLK, &mut l) == 0 && l.l_type != libc::F_UNLCK as i16 }
}

/// [+] The running app instances of `app_id` in `base`, as (instance id,
/// ephemeral). Spawn sub-sandboxes (`sandbox=true`, no `instance-path`) do
/// not count: they have no data directory. Instances started by Flatpak, or
/// by a flatnix without the key, count as not ephemeral.
pub fn running_app_instances(base: &str, app_id: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(base) else { return out };
    for ent in rd.flatten() {
        let name = ent.file_name().to_string_lossy().into_owned();
        if !is_integer(&name) {
            continue;
        }
        let Ok(info) = std::fs::read_to_string(format!("{}/{}/info", base, name)) else {
            continue;
        };
        let kf = KeyFile::parse(&info);
        if kf.get_string("Application", "name").as_deref() != Some(app_id)
            || kf.get_string("Instance", "sandbox").as_deref() == Some("true")
            || !kf.has_key("Instance", "instance-path")
        {
            continue;
        }
        if !ref_locked(base, &name) {
            continue;
        }
        let eph = kf.get_string("Instance", EPHEMERAL_KEY).as_deref() == Some("true");
        out.push((name, eph));
    }
    out.sort();
    out
}

/// [+] Why a launch with `ephemeral` must not start next to the running
/// instances `running` of the same app, or None. Instances of one app share
/// `$XDG_RUNTIME_DIR/app/<appId>`, `/tmp` and their D-Bus names: a
/// single-instance app hands a second launch over to the one that runs, so
/// an ephemeral launch would open in the persistent instance (and write to
/// the real data directory), or a normal launch would open in the ephemeral
/// one (and lose what it writes).
pub fn mode_conflict(app_id: &str, ephemeral: bool, running: &[(String, bool)]) -> Option<String> {
    let other: Vec<&str> = running
        .iter()
        .filter(|(_, e)| *e != ephemeral)
        .map(|(id, _)| id.as_str())
        .collect();
    if other.is_empty() {
        return None;
    }
    Some(if ephemeral {
        format!(
            "{} is running with its persistent data (instance {}); an ephemeral run would share \
             its runtime directory and D-Bus names. Quit it first",
            app_id,
            other.join(", ")
        )
    } else {
        format!(
            "{} is running as an ephemeral instance (instance {}); a normal run would share its \
             runtime directory and D-Bus names and could open in it, where nothing is kept. Quit it first",
            app_id,
            other.join(", ")
        )
    })
}

fn create_lock_file(instance_dir: &str) -> Option<OwnedFd> {
    let fd = util::open_fd(
        &format!("{}/.ref", instance_dir),
        libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC,
        0o644,
    )
    .ok()?;
    let l = flock(libc::F_RDLCK as i16);
    // SAFETY: valid fd and flock.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETLK, &l) } != 0 {
        return None;
    }
    Some(fd)
}

/// `flatpak_instance_allocate_id`: GC first, then atomic mkdir of a random
/// u32, `.ref` read-locked, `<id>-private` (0700).
pub fn allocate(base: &str) -> Result<Instance> {
    util::mkdir_p(base, 0o755).map_err(|e| Error::setup(format!("Unable to create {}: {}", base, e)))?;
    gc(base);
    for _ in 0..1000 {
        let id = util::random_u32().to_string();
        let dir = format!("{}/{}", base, id);
        let private_dir = format!("{}-private", dir);
        let c = util::cstr(&dir)?;
        // SAFETY: valid C string.
        if unsafe { libc::mkdir(c.as_ptr(), 0o755) } != 0 {
            let e = util::errno();
            if e == libc::EEXIST {
                continue;
            }
            return Err(Error::setup(format!("Unable to create {}: {}", dir, util::strerror(e))));
        }
        let Some(lock) = create_lock_file(&dir) else { continue };
        let cp = util::cstr(&private_dir)?;
        // SAFETY: valid C string.
        if unsafe { libc::mkdir(cp.as_ptr(), 0o700) } != 0 {
            crate::warn(&format!(
                "Could not create private instance directory '{}': {}",
                private_dir,
                util::strerror(util::errno())
            ));
            continue;
        }
        crate::debug(&format!("Allocated instance id {}", id));
        return Ok(Instance {
            id,
            dir,
            private_dir,
            lock,
        });
    }
    Err(Error::setup("Unable to allocate instance id"))
}

/// `flatpak_instance_ensure_per_app_dir`.
pub fn ensure_per_app_dir(base: &str, app_id: &str) -> Result<PerApp> {
    let dir = format!("{}/{}", base, app_id);
    let lock_path = format!("{}/.ref", dir);
    util::mkdir_p(&dir, 0o700).map_err(|e| Error::setup(format!("Unable to create directory {}: {}", dir, e)))?;
    let lock = util::open_fd(&lock_path, libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC, 0o600)
        .map_err(|e| Error::setup(format!("Unable to lock {}: {}", lock_path, e)))?;
    let l = flock(libc::F_RDLCK as i16);
    // SAFETY: valid fd and flock.
    if unsafe { libc::fcntl(lock.as_raw_fd(), libc::F_SETLKW, &l) } != 0 {
        return Err(Error::setup(format!(
            "Unable to lock {}: {}",
            lock_path,
            std::io::Error::last_os_error()
        )));
    }
    Ok(PerApp { dir, lock_path, lock })
}

/// `flatpak_instance_ensure_per_app_tmp` / `_xdg_runtime_dir`.
pub fn ensure_per_app_subdir(per_app: &PerApp, name: &str) -> Result<String> {
    let p = format!("{}/{}", per_app.dir, name);
    util::mkdir_p(&p, 0o700).map_err(|e| Error::setup(format!("Unable to create directory {}: {}", p, e)))?;
    Ok(p)
}

/// `flatpak_instance_ensure_per_app_dev_shm`.
pub fn ensure_per_app_dev_shm(per_app: &PerApp, app_id: &str) -> Result<String> {
    ensure_per_app_dev_shm_in(per_app, app_id, DEV_SHM)
}

fn ensure_per_app_dev_shm_in(per_app: &PerApp, app_id: &str, shm: &str) -> Result<String> {
    let link = format!("{}/dev-shm", per_app.dir);
    if let Some(target) = util::readlink(&link) {
        // SAFETY: trivial syscall.
        if claim_temp_dir_in(shm, app_id, &target, unsafe { libc::geteuid() }) {
            return Ok(target);
        }
    }
    let template = format!("{}/flatpak-{}-XXXXXX", shm, app_id);
    let mut buf = template.into_bytes();
    buf.push(0);
    // SAFETY: buf is a NUL-terminated mutable template.
    let r = unsafe { libc::mkdtemp(buf.as_mut_ptr() as *mut libc::c_char) };
    if r.is_null() {
        return Err(Error::setup(format!(
            "Unable to create temporary directory in {}: {}",
            shm,
            std::io::Error::last_os_error()
        )));
    }
    buf.pop();
    let path = String::from_utf8(buf).map_err(|_| Error::setup("bad mkdtemp result"))?;
    util::open_fd(
        &format!("{}/.flatpak-tmpdir", path),
        libc::O_RDONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NOCTTY,
        0o600,
    )
    .map_err(|e| Error::setup(format!("Unable to create file {}: {}", path, e)))?;
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(&path, &link)
        .map_err(|e| Error::setup(format!("Unable to update symbolic link {}: {}", link, e)))?;
    Ok(path)
}

/// `expect_symlink` (flatpak-bwrap.c): create a runtime-dir member link in
/// the per-app xdg-run directory on the host.
pub fn expect_symlink(host_path: &str, target: &str) {
    if let Err(e) = std::os::unix::fs::symlink(target, host_path) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            crate::warn(&format!("Unable to create symlink at {}: {}", host_path, e));
            return;
        }
    }
    match util::readlink(host_path) {
        Some(got) if got == target => {}
        Some(got) => crate::warn(&format!(
            "{} is a symlink to \"{}\", not \"{}\" as expected",
            host_path, got, target
        )),
        None => crate::warn(&format!("{} is not a symlink to \"{}\" as expected", host_path, target)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpbase(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("flatnix-inst-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.to_str().unwrap().to_string()
    }

    fn lock_state(path: &str) -> i16 {
        let fd = util::open_fd(path, libc::O_RDWR | libc::O_CLOEXEC, 0).unwrap();
        let mut l = flock(libc::F_WRLCK as i16);
        // SAFETY: valid fd.
        assert_eq!(unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETLK, &mut l) }, 0);
        l.l_type
    }

    #[test]
    fn allocate_creates_locked_numeric_dir() {
        let base = tmpbase("alloc");
        let inst = allocate(&base).unwrap();
        assert!(is_integer(&inst.id));
        assert!(util::is_dir(&inst.dir));
        let st = util::stat(&inst.private_dir).unwrap();
        assert_eq!(st.st_mode & 0o777, 0o700);
        // F_GETLK from the same process never reports our own lock, so
        // check from a child process.
        // SAFETY: fork; child only does syscalls then _exit.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            let t = lock_state(&format!("{}/.ref", inst.dir));
            // SAFETY: _exit in child.
            unsafe { libc::_exit(if t == libc::F_RDLCK as i16 { 0 } else { 1 }) };
        }
        let mut status = 0;
        // SAFETY: waiting for our child.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        assert!(
            libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0,
            "instance .ref must be read-locked"
        );
        let id2 = allocate(&base).unwrap();
        assert_ne!(id2.id, inst.id);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn gc_removes_only_old_unlocked() {
        let base = tmpbase("gc");
        // stale: old mtime, no lock
        let stale = format!("{}/42", base);
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::create_dir_all(format!("{}-private", stale)).unwrap();
        std::fs::write(format!("{}/.ref", stale), b"").unwrap();
        std::fs::write(format!("{}/info", stale), b"[Application]\nname=org.example.App\n").unwrap();
        let c = util::cstr(&format!("{}/.ref", stale)).unwrap();
        let times = [
            libc::timespec {
                tv_sec: 1000,
                tv_nsec: 0,
            },
            libc::timespec {
                tv_sec: 1000,
                tv_nsec: 0,
            },
        ];
        // SAFETY: valid path and times.
        unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), times.as_ptr(), 0) };
        // fresh: recent mtime, unlocked -> kept (3 s grace)
        let fresh = format!("{}/43", base);
        std::fs::create_dir_all(&fresh).unwrap();
        std::fs::write(format!("{}/.ref", fresh), b"").unwrap();
        // no .ref -> never collected
        std::fs::create_dir_all(format!("{}/44", base)).unwrap();
        // per-app dir of the stale instance
        std::fs::create_dir_all(format!("{}/org.example.App/tmp/x", base)).unwrap();
        std::fs::write(format!("{}/org.example.App/.ref", base), b"").unwrap();
        let c2 = util::cstr(&format!("{}/org.example.App/.ref", base)).unwrap();
        // SAFETY: as above.
        unsafe { libc::utimensat(libc::AT_FDCWD, c2.as_ptr(), times.as_ptr(), 0) };
        // a live instance: old but locked by another process
        let live = format!("{}/45", base);
        std::fs::create_dir_all(&live).unwrap();
        std::fs::write(format!("{}/.ref", live), b"").unwrap();
        let c3 = util::cstr(&format!("{}/.ref", live)).unwrap();
        // SAFETY: as above.
        unsafe { libc::utimensat(libc::AT_FDCWD, c3.as_ptr(), times.as_ptr(), 0) };
        let mut p = [0i32; 2];
        // SAFETY: pipe for child sync.
        unsafe { libc::pipe(p.as_mut_ptr()) };
        // SAFETY: fork; the child takes a read lock and waits.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            let _l = create_lock_file(&live).unwrap();
            // SAFETY: child signals readiness, then sleeps until killed.
            unsafe {
                libc::write(p[1], b"x".as_ptr() as *const libc::c_void, 1);
                libc::sleep(30);
                libc::_exit(0);
            }
        }
        let mut b = [0u8; 1];
        // SAFETY: wait for the child.
        unsafe { libc::read(p[0], b.as_mut_ptr() as *mut libc::c_void, 1) };
        gc(&base);
        // SAFETY: cleanup child.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
            libc::waitpid(pid, std::ptr::null_mut(), 0);
        }
        assert!(!util::exists(&stale));
        assert!(!util::exists(&format!("{}-private", stale)));
        assert!(!util::exists(&format!("{}/org.example.App/tmp", base)));
        assert!(util::exists(&format!("{}/org.example.App/.ref", base)));
        assert!(util::exists(&fresh));
        assert!(util::exists(&format!("{}/44", base)));
        assert!(util::exists(&live));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn running_instances_and_mode_conflicts() {
        let base = tmpbase("running");
        let mk = |id: &str, info: &str| {
            let d = format!("{}/{}", base, id);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(format!("{}/.ref", d), b"").unwrap();
            std::fs::write(format!("{}/info", d), info).unwrap();
            d
        };
        let app = "org.example.App";
        let normal = mk(
            "10",
            "[Application]\nname=org.example.App\n[Instance]\ninstance-path=/h/.var/app/org.example.App\n",
        );
        let eph = mk(
            "11",
            "[Application]\nname=org.example.App\n[Instance]\ninstance-path=/h/.var/app/org.example.App\nflatnix-ephemeral=true\n",
        );
        // a sub-sandbox of the app, another app, and a stopped instance
        let sub = mk("12", "[Application]\nname=org.example.App\n[Instance]\nsandbox=true\n");
        let other = mk(
            "13",
            "[Application]\nname=org.example.Other\n[Instance]\ninstance-path=/h/.var/app/org.example.Other\n",
        );
        mk(
            "14",
            "[Application]\nname=org.example.App\n[Instance]\ninstance-path=/h/.var/app/org.example.App\n",
        );
        let mut p = [0i32; 2];
        // SAFETY: pipe for child sync.
        unsafe { libc::pipe(p.as_mut_ptr()) };
        // SAFETY: fork; the child read-locks the running instances and waits.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            let _l: Vec<_> = [&normal, &eph, &sub, &other]
                .iter()
                .map(|d| create_lock_file(d).unwrap())
                .collect();
            // SAFETY: child signals readiness, then sleeps until killed.
            unsafe {
                libc::write(p[1], b"x".as_ptr() as *const libc::c_void, 1);
                libc::sleep(30);
                libc::_exit(0);
            }
        }
        let mut b = [0u8; 1];
        // SAFETY: wait for the child.
        unsafe { libc::read(p[0], b.as_mut_ptr() as *mut libc::c_void, 1) };
        let running = running_app_instances(&base, app);
        // SAFETY: cleanup child.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
            libc::waitpid(pid, std::ptr::null_mut(), 0);
        }
        assert_eq!(running, [("10".to_string(), false), ("11".to_string(), true)]);
        // the other mode refuses, the same mode does not
        let e = mode_conflict(app, true, &running[..1]).unwrap();
        assert!(e.contains("instance 10") && e.contains("persistent"), "{}", e);
        assert_eq!(mode_conflict(app, false, &running[..1]), None);
        let e = mode_conflict(app, false, &running[1..]).unwrap();
        assert!(e.contains("instance 11") && e.contains("ephemeral"), "{}", e);
        assert_eq!(mode_conflict(app, true, &running[1..]), None);
        assert_eq!(mode_conflict(app, true, &[]), None);
        // once nothing holds the locks, nothing runs
        assert_eq!(running_app_instances(&base, app), []);
        let _ = std::fs::remove_dir_all(&base);
    }

    fn set_old_mtime(path: &str) {
        let c = util::cstr(path).unwrap();
        let t = libc::timespec {
            tv_sec: 1000,
            tv_nsec: 0,
        };
        // SAFETY: valid path and times.
        assert_eq!(
            unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), [t, t].as_ptr(), 0) },
            0
        );
    }

    /// A per-app /dev/shm directory is ours only when it is a real directory
    /// directly in /dev/shm, named for exactly this app, owned by us and
    /// marked with a regular `.flatpak-tmpdir`: GC deletes what it claims,
    /// and a launch reuses it.
    #[test]
    fn claim_temp_dir_only_marked_own_dirs() {
        let d = tmpbase("claim");
        let d = util::realpath(&d).unwrap();
        let shm = format!("{}/shm", d);
        let app = "org.example.A";
        let mk = |name: &str, marker: bool| {
            let p = format!("{}/{}", shm, name);
            std::fs::create_dir_all(&p).unwrap();
            if marker {
                std::fs::write(format!("{}/.flatpak-tmpdir", p), "").unwrap();
            }
            p
        };
        // SAFETY: trivial syscall.
        let uid = unsafe { libc::geteuid() };
        let claim = |p: &str| claim_temp_dir_in(&shm, app, p, uid);
        let good = mk("flatpak-org.example.A-abc123", true);
        assert!(claim(&good));
        assert!(!claim_temp_dir_in(&shm, app, &good, uid + 1), "owned by another user");
        assert!(!claim(&mk("flatpak-org.example.A-nomark", false)));
        // the marker must be a file, not a link to one
        let ml = mk("flatpak-org.example.A-mlink", false);
        std::os::unix::fs::symlink(format!("{}/.flatpak-tmpdir", good), format!("{}/.flatpak-tmpdir", ml)).unwrap();
        assert!(!claim(&ml));
        // the directory must not be a link
        let link = format!("{}/flatpak-org.example.A-link", shm);
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert!(!claim(&link));
        // another app's, whose ID starts with ours
        assert!(!claim(&mk("flatpak-org.example.A.b-1", true)));
        assert!(!claim(&mk("flatpak-org.example.AB-1", true)));
        assert!(!claim(&mk("flatpak-org.example.A", true)));
        // not directly in /dev/shm
        assert!(!claim(&mk("x/flatpak-org.example.A-1", true)));
        let elsewhere = format!("{}/elsewhere/flatpak-org.example.A-1", d);
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(format!("{}/.flatpak-tmpdir", elsewhere), "").unwrap();
        assert!(!claim(&elsewhere));
        assert!(!claim(&format!("{}x/flatpak-org.example.A-1", shm)));
        // nor below one of ours, nor back out of it
        let nested = mk("flatpak-org.example.A-abc123/flatpak-org.example.A-2", true);
        assert!(!claim(&nested));
        assert!(!claim(&format!("{}/../../elsewhere/flatpak-org.example.A-1", good)));
        assert!(!claim(&format!("{}/../shm/flatpak-org.example.A-abc123", shm)));
        // the real one only claims below /dev/shm
        assert!(!claim_temp_dir(app, &good));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An instance's `info` names the per-app directory GC cleans up; a
    /// forged name never makes it leave the instances directory.
    #[test]
    fn gc_refuses_forged_app_ids() {
        let d = tmpbase("gcforged");
        let base = format!("{}/base", d);
        // a victim next to the instances directory, set up so that GC
        // would empty it if it got there
        let victim = format!("{}/victim", d);
        std::fs::create_dir_all(format!("{}/tmp/precious", victim)).unwrap();
        std::fs::write(format!("{}/.ref", victim), "").unwrap();
        set_old_mtime(&format!("{}/.ref", victim));
        for (i, info) in [
            "[Application]\nname=../victim\n",
            "[Application]\nname=.hidden\n",
            "[Application]\nname=..\n",
            "[Application]\nname=\n",
            "[Application]\nruntime=x\n",
            "[Runtime]\nruntime=../victim\n",
            "[Runtime]\nruntime=runtime/../../victim\n",
        ]
        .iter()
        .enumerate()
        {
            let id = format!("{}", 100 + i);
            std::fs::create_dir_all(format!("{}/{}", base, id)).unwrap();
            std::fs::write(format!("{}/{}/info", base, id), info).unwrap();
            assert!(gc_per_app_dirs(&base, &id).is_err(), "{:?}", info);
            // and through the instance GC itself
            std::fs::write(format!("{}/{}/.ref", base, id), "").unwrap();
            set_old_mtime(&format!("{}/{}/.ref", base, id));
        }
        gc(&base);
        assert!(util::is_dir(&format!("{}/tmp/precious", victim)));
        assert!(
            !util::exists(&format!("{}/100", base)),
            "the instance itself is collected"
        );
        // control: the app's own per-app directory is cleaned
        std::fs::create_dir_all(format!("{}/org.example.App/tmp/x", base)).unwrap();
        std::fs::write(format!("{}/org.example.App/.ref", base), "").unwrap();
        set_old_mtime(&format!("{}/org.example.App/.ref", base));
        std::fs::create_dir_all(format!("{}/200", base)).unwrap();
        std::fs::write(format!("{}/200/info", base), "[Application]\nname=org.example.App\n").unwrap();
        assert_eq!(gc_per_app_dirs(&base, "200"), Ok(()));
        assert!(!util::exists(&format!("{}/org.example.App/tmp", base)));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The per-app dev-shm link is reused only when it points to a directory
    /// this app may claim; anything else gets a fresh directory, and the old
    /// target is left alone.
    #[test]
    fn dev_shm_link_to_foreign_dir_is_replaced() {
        let d = tmpbase("devshm");
        let d = util::realpath(&d).unwrap();
        let shm = format!("{}/shm", d);
        std::fs::create_dir_all(&shm).unwrap();
        let app = "org.example.A";
        let per_app = ensure_per_app_dir(&format!("{}/base", d), app).unwrap();
        let link = format!("{}/dev-shm", per_app.dir);
        let first = ensure_per_app_dev_shm_in(&per_app, app, &shm).unwrap();
        assert!(first.starts_with(&format!("{}/flatpak-{}-", shm, app)), "{}", first);
        assert!(util::is_regular(&format!("{}/.flatpak-tmpdir", first)));
        assert_eq!(util::readlink(&link).as_deref(), Some(first.as_str()));
        // reused while it is ours
        assert_eq!(ensure_per_app_dev_shm_in(&per_app, app, &shm).unwrap(), first);
        let foreign = format!("{}/flatpak-org.example.B-xyz", shm);
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(format!("{}/.flatpak-tmpdir", foreign), "").unwrap();
        let unmarked = format!("{}/flatpak-{}-unmarked", shm, app);
        std::fs::create_dir_all(&unmarked).unwrap();
        let outside = format!("{}/outside", d);
        std::fs::create_dir_all(&outside).unwrap();
        for target in [&foreign, &unmarked, &outside] {
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(target, &link).unwrap();
            let got = ensure_per_app_dev_shm_in(&per_app, app, &shm).unwrap();
            assert_ne!(&got, target);
            assert!(got.starts_with(&format!("{}/flatpak-{}-", shm, app)), "{}", got);
            assert_eq!(util::readlink(&link).as_deref(), Some(got.as_str()));
            assert!(util::is_dir(target), "the old target is left alone");
        }
        assert!(util::exists(&format!("{}/.flatpak-tmpdir", foreign)));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// expect_symlink never replaces what is already there.
    #[test]
    fn expect_symlink_keeps_existing_entries() {
        let d = tmpbase("expect");
        let l = format!("{}/l", d);
        expect_symlink(&l, "../a");
        assert_eq!(util::readlink(&l).as_deref(), Some("../a"));
        expect_symlink(&l, "../b");
        assert_eq!(util::readlink(&l).as_deref(), Some("../a"));
        let f = format!("{}/f", d);
        std::fs::write(&f, "x").unwrap();
        expect_symlink(&f, "../b");
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "x");
        let _ = std::fs::remove_dir_all(&d);
    }
}
