// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Who is calling (docs/spawn.md 3.1). flatpak-portal resolved the caller
//! from its D-Bus connection (proxy pid -> /.flatpak-info -> instance id)
//! and started us with that instance's `run-environ` as our environment, so
//! `FLATNIX_INSTANCE_ID` names the instance the portal resolved. Everything
//! is re-checked here, from files only the launcher writes and from the
//! sandbox's own pid 1 (pidfd-verified), before anything is built:
//!
//!   * the runtime dir is the user's own `/run/user/<uid>` (0700);
//!   * `.flatpak/<id>/` exists, its `.ref` is locked (the instance is alive)
//!     and its `info` is a flatnix instance of the app in the ref;
//!   * the instance record exists and agrees;
//!   * bwrapinfo.json's child pid -> pidfd -> `/proc/<pid>/root/.flatpak-info`
//!     names the same instance, and the pidfd is still alive afterwards;
//!   * `--parent-pid`, if given, is that child pid.

use std::os::fd::{AsRawFd, OwnedFd};

use super::record::{self, Record};
use super::request::{Request, FLATNIX_RUNTIME};
use super::sys;
use crate::keyfile::KeyFile;
use crate::util::{self, Error, Result};

const MAX_INFO: usize = 1 << 20;
/// A sandbox has a few thousand mounts at most (one per store path).
const MAX_MOUNTINFO: usize = 16 << 20;

pub struct Caller {
    pub id: String,
    /// realpath of `$XDG_RUNTIME_DIR` (= `/run/user/<uid>`).
    pub real_rt: String,
    pub record: Record,
    pub info: KeyFile,
    /// The sandbox's pid 1 (bwrap's child), as seen from the host.
    pub child_pid: libc::pid_t,
    pub pidfd: OwnedFd,
    /// O_PATH directory fd of `/proc/<child_pid>/root`.
    pub root: OwnedFd,
    /// Mount points of the caller's mount namespace (relative to its root),
    /// read before the final pidfd check.
    pub mounts: Vec<String>,
}

fn refuse(msg: impl Into<String>) -> Error {
    Error::usage(msg)
}

/// The instance id from the environment: all digits, short.
pub fn instance_id_from_env(v: Option<&str>) -> Result<String> {
    let id = v.ok_or_else(|| refuse("FLATNIX_INSTANCE_ID is not set"))?;
    if id.is_empty() || id.len() > 10 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refuse("FLATNIX_INSTANCE_ID is malformed"));
    }
    Ok(id.to_string())
}

/// Where `identify` looks: the directory of the per-user runtime
/// directories, procfs, and the calling user. Always `/run/user`, `/proc`
/// and getuid() outside of tests (`identify`).
pub struct Host<'a> {
    pub run_user: &'a str,
    pub proc: &'a str,
    pub uid: u32,
}

impl Host<'static> {
    /// /run/user, /proc and the real user.
    pub fn system() -> Host<'static> {
        Host {
            run_user: "/run/user",
            proc: "/proc",
            // SAFETY: getuid has no preconditions.
            uid: unsafe { libc::getuid() },
        }
    }
}

/// `XDG_RUNTIME_DIR` must resolve to `<run_user>/<uid>` (`/run/user/<uid>`),
/// owned by the user, mode 0700.
pub fn check_runtime_dir(run_user: &str, rt: Option<&str>, uid: u32) -> Result<String> {
    let rt = rt
        .filter(|r| r.starts_with('/'))
        .ok_or_else(|| refuse("XDG_RUNTIME_DIR is not set"))?;
    let real = util::realpath(rt).ok_or_else(|| refuse("XDG_RUNTIME_DIR does not exist"))?;
    if real != format!("{}/{}", run_user, uid) {
        return Err(refuse(format!("XDG_RUNTIME_DIR {} is not {}/{}", real, run_user, uid)));
    }
    let st = util::lstat(&real).ok_or_else(|| refuse("XDG_RUNTIME_DIR vanished"))?;
    if !util::is_type(&st, libc::S_IFDIR) || st.st_uid != uid || st.st_mode & 0o777 != 0o700 {
        return Err(refuse("XDG_RUNTIME_DIR must be the user's own 0700 directory"));
    }
    Ok(real)
}

/// Open `name` below `dir` without following any link. Files are opened
/// O_NONBLOCK: a FIFO put in place of a file is opened (and then refused by
/// its type) instead of blocking the open; regular files ignore the flag
/// (and openat2 refuses it with O_PATH).
fn open_beneath(dir: &OwnedFd, name: &str, flags: i32) -> std::io::Result<OwnedFd> {
    let nonblock = if flags & libc::O_PATH == 0 { libc::O_NONBLOCK } else { 0 };
    sys::openat2(
        dir.as_raw_fd(),
        name,
        flags | libc::O_NOFOLLOW | nonblock,
        sys::RESOLVE_BENEATH_NOLINKS,
    )
}

/// An open regular file of `uid`, read whole (at most `max` bytes).
fn read_own_file(fd: &OwnedFd, what: &str, uid: Option<u32>, max: usize) -> Result<Vec<u8>> {
    let st = sys::fstat(fd.as_raw_fd()).map_err(|e| refuse(format!("{}: {}", what, e)))?;
    if !util::is_type(&st, libc::S_IFREG) || uid.is_some_and(|u| st.st_uid != u) {
        let whose = if uid.is_some() { "the user's" } else { "a" };
        return Err(refuse(format!("{} is not {} regular file", what, whose)));
    }
    sys::read_bounded(fd.as_raw_fd(), max).map_err(|e| refuse(format!("{}: {}", what, e)))
}

/// Check the parsed `info` keyfile against the instance id and the ref.
pub fn check_info(kf: &KeyFile, id: &str, req: &Request) -> Result<()> {
    let get = |g: &str, k: &str| kf.get_string(g, k).unwrap_or_default();
    if kf.get_string("Instance", "flatnix-version").is_none() {
        return Err(refuse("caller instance is not a flatnix instance"));
    }
    if get("Instance", "instance-id") != id {
        return Err(refuse("instance info names another instance"));
    }
    if get("Application", "name") != req.app_id {
        return Err(refuse(format!("ref app id {} is not the caller's", req.app_id)));
    }
    if get("Instance", "arch") != req.arch || get("Instance", "branch") != req.branch {
        return Err(refuse("ref arch/branch differ from the caller's"));
    }
    let rt = get("Application", "runtime");
    let parts: Vec<&str> = rt.split('/').collect();
    if parts.len() != 4 || parts[1] != FLATNIX_RUNTIME {
        return Err(refuse("caller runtime is not org.flatnix.Platform"));
    }
    if req.runtime.as_deref() != Some(FLATNIX_RUNTIME) {
        return Err(refuse("--runtime is not org.flatnix.Platform"));
    }
    if let Some(v) = &req.runtime_version {
        if v != parts[3] {
            return Err(refuse("--runtime-version differs from the caller's"));
        }
    }
    // Bus options the portal derives from [Instance]; they must agree.
    let truthy = |k: &str| get("Instance", k) == "true";
    if req.no_session_bus && !truthy("no-session-bus") {
        return Err(refuse("--no-session-bus without [Instance] no-session-bus"));
    }
    if req.no_a11y_bus && !truthy("no-a11y-bus") {
        return Err(refuse("--no-a11y-bus without [Instance] no-a11y-bus"));
    }
    Ok(())
}

/// The `child-pid` of what bwrap writes for `--info-fd`.
pub fn parse_child_pid(json: &[u8]) -> Result<libc::pid_t> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| refuse(format!("bwrapinfo.json: {}", e)))?;
    let p = v
        .get("child-pid")
        .and_then(|p| p.as_i64())
        .ok_or_else(|| refuse("bwrapinfo.json has no child-pid"))?;
    if p <= 1 || p > i32::MAX as i64 {
        return Err(refuse("bwrapinfo.json child-pid out of range"));
    }
    Ok(p as libc::pid_t)
}

/// Run every check of docs/spawn.md 3.1 for the instance named in the
/// environment.
pub fn identify(req: &Request, env_id: Option<&str>, env_rt: Option<&str>) -> Result<Caller> {
    identify_in(&Host::system(), req, env_id, env_rt)
}

/// The instance directory's part of the checks: `.ref` is locked (the
/// instance is alive) and `info` is the user's regular file naming a
/// flatnix instance of the app in the ref.
pub fn instance_info(inst: &OwnedFd, id: &str, uid: u32, req: &Request) -> Result<KeyFile> {
    let lock =
        open_beneath(inst, ".ref", libc::O_RDONLY).map_err(|e| refuse(format!("instance {} .ref: {}", id, e)))?;
    if !sys::is_locked(lock.as_raw_fd()) {
        return Err(refuse(format!("instance {} is not running", id)));
    }
    drop(lock);
    let info_fd = open_beneath(inst, "info", libc::O_RDONLY).map_err(|e| refuse(format!("instance info: {}", e)))?;
    let info_data = read_own_file(&info_fd, "instance info", Some(uid), MAX_INFO)?;
    let info = KeyFile::parse(&String::from_utf8(info_data).map_err(|_| refuse("instance info is not UTF-8"))?);
    check_info(&info, id, req)?;
    Ok(info)
}

/// `identify` with the host's directories and user given.
pub fn identify_in(host: &Host, req: &Request, env_id: Option<&str>, env_rt: Option<&str>) -> Result<Caller> {
    let uid = host.uid;
    let id = instance_id_from_env(env_id)?;
    let real_rt = check_runtime_dir(host.run_user, env_rt, uid)?;

    let rt = util::open_fd(&real_rt, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
        .map_err(|e| refuse(format!("{}: {}", real_rt, e)))?;
    let flatpak = open_beneath(&rt, ".flatpak", libc::O_PATH | libc::O_DIRECTORY)
        .map_err(|e| refuse(format!("{}/.flatpak: {}", real_rt, e)))?;
    let inst = open_beneath(&flatpak, &id, libc::O_PATH | libc::O_DIRECTORY)
        .map_err(|e| refuse(format!("instance {}: {}", id, e)))?;
    let info = instance_info(&inst, &id, uid, req)?;

    let record = record::read(&real_rt, &id)?;
    if record.app_id != req.app_id {
        return Err(refuse("instance record is for another app"));
    }

    // bwrapinfo.json -> pidfd -> /proc/<pid>/root/.flatpak-info
    let bi =
        open_beneath(&inst, "bwrapinfo.json", libc::O_RDONLY).map_err(|e| refuse(format!("bwrapinfo.json: {}", e)))?;
    let bi_data = read_own_file(&bi, "bwrapinfo.json", Some(uid), 64 << 10)?;
    let child_pid = parse_child_pid(&bi_data)?;
    if let Some(pp) = req.parent_pid {
        if pp != child_pid {
            return Err(refuse("--parent-pid is not the caller's sandbox"));
        }
    }
    let pidfd = sys::pidfd_open(child_pid).map_err(|e| refuse(format!("pidfd_open({}): {}", child_pid, e)))?;
    let root = util::open_fd(
        &format!("{}/{}/root", host.proc, child_pid),
        libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        0,
    )
    .map_err(|e| refuse(format!("/proc/{}/root: {}", child_pid, e)))?;
    let fi = sys::openat2(
        root.as_raw_fd(),
        "/.flatpak-info",
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        sys::RESOLVE_CONFINED,
    )
    .map_err(|e| refuse(format!("caller /.flatpak-info: {}", e)))?;
    let fi_data = read_own_file(&fi, "caller /.flatpak-info", None, MAX_INFO)?;
    let fi_kf = KeyFile::parse(&String::from_utf8(fi_data).map_err(|_| refuse("/.flatpak-info is not UTF-8"))?);
    if fi_kf.get_string("Instance", "instance-id").as_deref() != Some(id.as_str())
        || fi_kf.get_string("Application", "name").as_deref() != Some(req.app_id.as_str())
    {
        return Err(refuse("the caller sandbox's /.flatpak-info names another instance"));
    }
    // The caller's mounts (expose rule 6), read from the sandbox's first
    // process. The sandbox cannot change this mount table: it has no
    // capabilities in the user namespace that owns it, and the mount
    // syscalls are filtered. With allowUserNamespaces a process can create
    // a mount namespace of its own (cli sandboxes can also mount there;
    // GUI apps' `nsnomount` filter still blocks mounting), but that never
    // changes the first process's mounts.
    let mi = util::open_fd(
        &format!("{}/{}/mountinfo", host.proc, child_pid),
        libc::O_RDONLY | libc::O_CLOEXEC,
        0,
    )
    .map_err(|e| refuse(format!("/proc/{}/mountinfo: {}", child_pid, e)))?;
    let mi_data =
        sys::read_bounded(mi.as_raw_fd(), MAX_MOUNTINFO).map_err(|e| refuse(format!("caller mountinfo: {}", e)))?;
    let mounts = super::expose::parse_mountinfo(&mi_data)?;
    if !sys::pidfd_alive(&pidfd) {
        return Err(refuse("the caller sandbox exited during the checks"));
    }
    Ok(Caller {
        id,
        real_rt,
        record,
        info,
        child_pid,
        pidfd,
        root,
        mounts,
    })
}

#[cfg(test)]
pub mod tests_support {
    //! A fake host for `identify_in` (and `spawn::handle_in`).
    use super::*;

    pub const INFO: &str = "[Application]\nname=org.example.App\nruntime=runtime/org.flatnix.Platform/x86_64/26.11\n\n\
[Instance]\ninstance-id=42\nbranch=stable\narch=x86_64\nflatnix-version=0.1.0\n";

    pub fn uid() -> u32 {
        // SAFETY: getuid has no preconditions.
        unsafe { libc::getuid() }
    }

    pub fn chmod(p: &std::path::Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    pub fn mkfifo(p: &std::path::Path) {
        let c = crate::util::cstr(p.to_str().unwrap()).unwrap();
        // SAFETY: valid path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    }

    /// Run `f`, which opens the FIFO `fifo`, and fail if that open blocks:
    /// after 10 s a writer is opened to release it, and the test fails
    /// instead of hanging.
    pub fn without_blocking_on<R>(fifo: &std::path::Path, f: impl FnOnce() -> R) -> R {
        use std::os::unix::fs::OpenOptionsExt;
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let p = fifo.to_path_buf();
        let dog = std::thread::spawn(move || {
            if wait.recv_timeout(std::time::Duration::from_secs(10)).is_ok() {
                return false;
            }
            // a writer opens without blocking only if a reader is waiting
            std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&p)
                .is_ok()
        });
        let r = f();
        let _ = done.send(());
        assert!(!dog.join().unwrap(), "opening the FIFO {} blocked", fifo.display());
        r
    }

    /// An OFD read lock on `f`, as flatpak holds on a running instance's
    /// `.ref` (F_GETLK reports OFD locks also to the process holding them).
    pub fn ofd_lock(f: &std::fs::File) {
        ofd(f, libc::F_RDLCK);
    }

    /// Release it explicitly: a forked child of another test may hold a
    /// copy of the fd, which would keep the lock past a close here.
    pub fn ofd_unlock(f: &std::fs::File) {
        ofd(f, libc::F_UNLCK);
    }

    fn ofd(f: &std::fs::File, kind: i32) {
        // SAFETY: zeroed flock is valid; fields set below.
        let mut l: libc::flock = unsafe { std::mem::zeroed() };
        l.l_type = kind as i16;
        l.l_whence = libc::SEEK_SET as i16;
        // SAFETY: valid fd and pointer.
        assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_OFD_SETLK, &l) }, 0);
    }

    /// A fake host for `identify_in`: `<base>/run/<uid>` as the runtime dir
    /// with instance 42 (locked `.ref`, `info`, `bwrapinfo.json`, record)
    /// and `<base>/proc/<pid>/{root/.flatpak-info,mountinfo}`.
    pub struct Fake {
        pub base: std::path::PathBuf,
        pub run_user: String,
        pub rt: String,
        pub proc: String,
        pub pid: libc::pid_t,
        pub lock: Option<std::fs::File>,
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    impl Fake {
        pub fn new(name: &str, pid: libc::pid_t) -> Fake {
            let base = std::env::temp_dir().join(format!("flatnix-ident-{}-{}", name, std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).unwrap();
            let base = base.canonicalize().unwrap();
            let run_user = base.join("run");
            let rt = run_user.join(uid().to_string());
            let inst = rt.join(".flatpak/42");
            std::fs::create_dir_all(&inst).unwrap();
            chmod(&rt, 0o700);
            std::fs::write(inst.join(".ref"), b"").unwrap();
            std::fs::write(inst.join("info"), INFO).unwrap();
            std::fs::write(inst.join("bwrapinfo.json"), format!(r#"{{"child-pid": {}}}"#, pid)).unwrap();
            let lock = std::fs::File::open(inst.join(".ref")).unwrap();
            ofd_lock(&lock);
            let proc = base.join("proc");
            std::fs::create_dir_all(proc.join(format!("{}/root", pid))).unwrap();
            std::fs::write(proc.join(format!("{}/root/.flatpak-info", pid)), INFO).unwrap();
            std::fs::write(
                proc.join(format!("{}/mountinfo", pid)),
                "1 0 0:1 / / rw - tmpfs tmpfs rw\n2 1 0:2 / /a\\040b rw - tmpfs tmpfs rw\n",
            )
            .unwrap();
            let f = Fake {
                base: base.clone(),
                run_user: run_user.to_str().unwrap().into(),
                rt: rt.to_str().unwrap().into(),
                proc: proc.to_str().unwrap().into(),
                pid,
                lock: Some(lock),
            };
            f.record(|_| {});
            f
        }

        pub fn inst(&self, name: &str) -> std::path::PathBuf {
            std::path::Path::new(&self.rt).join(".flatpak/42").join(name)
        }

        pub fn flatpak_info(&self) -> std::path::PathBuf {
            std::path::Path::new(&self.proc).join(format!("{}/root/.flatpak-info", self.pid))
        }

        pub fn record(&self, f: impl FnOnce(&mut record::Record)) {
            let mut r = record::tests_support::sample("42");
            f(&mut r);
            let _ = std::fs::remove_file(format!("{}/42.json", record::dir(&self.rt)));
            record::write(&self.rt, &r).unwrap();
        }

        pub fn identify(&self, r: &Request) -> Result<Caller> {
            identify_in(&self.host(), r, Some("42"), Some(&self.rt))
        }

        /// The host `identify_in` sees.
        pub fn host(&self) -> Host<'_> {
            Host {
                run_user: &self.run_user,
                proc: &self.proc,
                uid: uid(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::*;
    use crate::spawn::request::parse;
    use std::os::unix::fs::OpenOptionsExt;

    fn req() -> Request {
        parse(
            &[
                "--sandbox",
                "--unshare=network",
                "--runtime=org.flatnix.Platform",
                "--runtime-version=26.11",
                "org.example.App/x86_64/stable",
            ]
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn env_ids() {
        assert_eq!(instance_id_from_env(Some("42")).unwrap(), "42");
        for bad in [
            None,
            Some(""),
            Some("4 2"),
            Some("../42"),
            Some("12345678901"),
            Some("-1"),
        ] {
            assert!(instance_id_from_env(bad).is_err(), "{:?}", bad);
        }
    }

    #[test]
    fn info_must_match() {
        let r = req();
        assert!(check_info(&KeyFile::parse(INFO), "42", &r).is_ok());
        // another instance id
        assert!(check_info(&KeyFile::parse(INFO), "43", &r).is_err());
        // a real Flatpak instance (no flatnix-version)
        let real = INFO.replace("flatnix-version=0.1.0\n", "");
        assert!(check_info(&KeyFile::parse(&real), "42", &r).is_err());
        // another app
        let other = INFO.replace("name=org.example.App", "name=org.example.Other");
        assert!(check_info(&KeyFile::parse(&other), "42", &r).is_err());
        // another runtime
        let rt = INFO.replace("org.flatnix.Platform", "org.freedesktop.Platform");
        assert!(check_info(&KeyFile::parse(&rt), "42", &r).is_err());
        // runtime version mismatch
        let mut r2 = r.clone();
        r2.runtime_version = Some("1".into());
        assert!(check_info(&KeyFile::parse(INFO), "42", &r2).is_err());
        // bus flags must agree with the info file
        let mut r3 = r.clone();
        r3.no_a11y_bus = true;
        assert!(check_info(&KeyFile::parse(INFO), "42", &r3).is_err());
        let with = INFO.to_string() + "no-a11y-bus=true\n";
        assert!(check_info(&KeyFile::parse(&with), "42", &r3).is_ok());
    }

    #[test]
    fn runtime_dir_rules() {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        assert!(check_runtime_dir("/run/user", None, uid).is_err());
        assert!(check_runtime_dir("/run/user", Some("relative"), uid).is_err());
        assert!(check_runtime_dir("/run/user", Some("/tmp"), uid).is_err());
    }

    #[test]
    fn child_pid_parsing() {
        assert_eq!(
            parse_child_pid(br#"{"child-pid": 1234, "cgroup-namespace": 1}"#).unwrap(),
            1234
        );
        for bad in [
            &br#"{}"#[..],
            br#"{"child-pid": 1}"#,
            br#"{"child-pid": -5}"#,
            br#"{"child-pid": "12"}"#,
            b"x",
        ] {
            assert!(parse_child_pid(bad).is_err());
        }
    }

    fn err<T>(r: Result<T>) -> String {
        match r {
            Ok(_) => panic!("accepted"),
            Err(e) => {
                assert_eq!(e.code, crate::util::EXIT_USAGE, "{}", e.msg);
                e.msg
            }
        }
    }

    fn self_pid() -> libc::pid_t {
        // SAFETY: getpid has no preconditions.
        unsafe { libc::getpid() }
    }

    /// The positive control for every refusal below: the fake host passes.
    #[test]
    fn identify_accepts_a_matching_instance() {
        let f = Fake::new("ok", self_pid());
        let c = f.identify(&req()).unwrap();
        assert_eq!(c.id, "42");
        assert_eq!(c.real_rt, f.rt);
        assert_eq!(c.child_pid, self_pid());
        assert_eq!(c.record.app_id, "org.example.App");
        assert_eq!(c.mounts, ["/", "/a b"]);
        // --parent-pid naming the sandbox's pid 1 is accepted too
        let pp = format!("--parent-pid={}", self_pid());
        let r = parse(&v(&[
            "--sandbox",
            "--unshare=network",
            &pp,
            "--parent-expose-pids",
            "--runtime=org.flatnix.Platform",
            "org.example.App/x86_64/stable",
        ]))
        .unwrap();
        assert!(f.identify(&r).is_ok());
    }

    fn v(a: &[&str]) -> Vec<Vec<u8>> {
        a.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    #[test]
    fn identify_refuses_an_unlocked_ref() {
        let mut f = Fake::new("unlocked", self_pid());
        ofd_unlock(f.lock.as_ref().unwrap());
        f.lock = None;
        assert_eq!(err(f.identify(&req())), "instance 42 is not running");
    }

    #[test]
    fn identify_refuses_a_symlinked_info() {
        let f = Fake::new("infolink", self_pid());
        // a valid info file elsewhere: following the link would pass
        let elsewhere = f.base.join("info-elsewhere");
        std::fs::write(&elsewhere, INFO).unwrap();
        std::fs::remove_file(f.inst("info")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, f.inst("info")).unwrap();
        let m = err(f.identify(&req()));
        assert!(m.starts_with("instance info: ") && m.contains("os error 40"), "{}", m);
    }

    /// A FIFO in place of `info` is refused by its type (it used to block
    /// the open).
    #[test]
    fn identify_refuses_a_fifo_info() {
        let f = Fake::new("infofifo", self_pid());
        std::fs::remove_file(f.inst("info")).unwrap();
        mkfifo(&f.inst("info"));
        let r = without_blocking_on(&f.inst("info"), || f.identify(&req()));
        assert_eq!(err(r), "instance info is not the user's regular file");
    }

    #[test]
    fn identify_refuses_a_fifo_bwrapinfo() {
        let f = Fake::new("bififo", self_pid());
        std::fs::remove_file(f.inst("bwrapinfo.json")).unwrap();
        mkfifo(&f.inst("bwrapinfo.json"));
        let r = without_blocking_on(&f.inst("bwrapinfo.json"), || f.identify(&req()));
        assert_eq!(err(r), "bwrapinfo.json is not the user's regular file");
    }

    /// `info` owned by another user (seen from that user's uid: the file
    /// is ours, the caller is someone else) is refused.
    #[test]
    fn instance_info_must_be_the_users() {
        let f = Fake::new("infoowner", self_pid());
        let inst = util::open_fd(
            f.inst("").to_str().unwrap(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap();
        assert!(instance_info(&inst, "42", uid(), &req()).is_ok());
        assert_eq!(
            err(instance_info(&inst, "42", uid() + 1, &req())),
            "instance info is not the user's regular file"
        );
    }

    #[test]
    fn identify_refuses_a_record_of_another_app() {
        let f = Fake::new("recapp", self_pid());
        f.record(|r| r.app_id = "org.example.Other".into());
        assert_eq!(err(f.identify(&req())), "instance record is for another app");
    }

    #[test]
    fn identify_refuses_a_sandbox_of_another_instance_or_app() {
        let f = Fake::new("fpinfo", self_pid());
        std::fs::write(f.flatpak_info(), INFO.replace("instance-id=42", "instance-id=43")).unwrap();
        assert_eq!(
            err(f.identify(&req())),
            "the caller sandbox's /.flatpak-info names another instance"
        );
        std::fs::write(
            f.flatpak_info(),
            INFO.replace("name=org.example.App", "name=org.example.Other"),
        )
        .unwrap();
        assert_eq!(
            err(f.identify(&req())),
            "the caller sandbox's /.flatpak-info names another instance"
        );
        // missing altogether, or a link to a matching file
        std::fs::remove_file(f.flatpak_info()).unwrap();
        let m = err(f.identify(&req()));
        assert!(
            m.starts_with("caller /.flatpak-info: ") && m.contains("os error 2"),
            "{}",
            m
        );
        let elsewhere = f.base.join("fpi");
        std::fs::write(&elsewhere, INFO).unwrap();
        std::os::unix::fs::symlink(&elsewhere, f.flatpak_info()).unwrap();
        let m = err(f.identify(&req()));
        assert!(
            m.starts_with("caller /.flatpak-info: ") && m.contains("os error 40"),
            "{}",
            m
        );
    }

    #[test]
    fn identify_refuses_another_parent_pid() {
        let f = Fake::new("ppid", self_pid());
        let r = parse(&v(&[
            "--sandbox",
            "--unshare=network",
            "--parent-pid=2",
            "--parent-expose-pids",
            "--runtime=org.flatnix.Platform",
            "org.example.App/x86_64/stable",
        ]))
        .unwrap();
        assert_eq!(err(f.identify(&r)), "--parent-pid is not the caller's sandbox");
    }

    /// The caller's sandbox exits while it is checked: the final pidfd
    /// check refuses. The fake mountinfo is a FIFO, so the read waits until
    /// the writer has killed and reaped the sandbox's pid 1, then sees EOF.
    #[test]
    fn identify_refuses_a_sandbox_that_exited_during_the_checks() {
        // SAFETY: the child only calls pause (async-signal-safe) until killed.
        let child = unsafe { libc::fork() };
        assert!(child >= 0);
        if child == 0 {
            // SAFETY: plain syscall; keeps no copies of the tests' fds.
            unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) };
            loop {
                // SAFETY: plain syscall.
                unsafe { libc::pause() };
            }
        }
        let f = Fake::new("dead", child);
        let mi = std::path::Path::new(&f.proc).join(format!("{}/mountinfo", child));
        std::fs::remove_file(&mi).unwrap();
        mkfifo(&mi);
        let mi2 = mi.clone();
        let killer = std::thread::spawn(move || {
            // blocks until identify opens the FIFO for reading
            let w = std::fs::OpenOptions::new().write(true).open(&mi2).unwrap();
            // SAFETY: our child.
            unsafe {
                libc::kill(child, libc::SIGKILL);
                libc::waitpid(child, std::ptr::null_mut(), 0);
            }
            drop(w);
        });
        let res = f.identify(&req());
        // should identify have stopped before the FIFO, release the writer
        let _unblock = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&mi);
        killer.join().unwrap();
        assert_eq!(err(res), "the caller sandbox exited during the checks");
    }

    #[test]
    fn info_mismatches() {
        let r = req();
        let ok = |s: &str| check_info(&KeyFile::parse(s), "42", &r);
        let e = |s: &str| err(check_info(&KeyFile::parse(s), "42", &r));
        assert!(ok(INFO).is_ok());
        // the arch matches, the branch does not
        assert_eq!(
            e(&INFO.replace("branch=stable", "branch=beta")),
            "ref arch/branch differ from the caller's"
        );
        assert_eq!(
            e(&INFO.replace("arch=x86_64", "arch=aarch64")),
            "ref arch/branch differ from the caller's"
        );
        // another runtime name with the right shape
        assert_eq!(
            e(&INFO.replace("org.flatnix.Platform", "org.other.Platform")),
            "caller runtime is not org.flatnix.Platform"
        );
        assert_eq!(
            e(&INFO.replace("runtime/org.flatnix.Platform/x86_64/26.11", "org.flatnix.Platform")),
            "caller runtime is not org.flatnix.Platform"
        );
        // --runtime must name the flatnix runtime too
        let mut r2 = r.clone();
        r2.runtime = Some("org.other.Platform".into());
        assert_eq!(
            err(check_info(&KeyFile::parse(INFO), "42", &r2)),
            "--runtime is not org.flatnix.Platform"
        );
        assert_eq!(
            err(check_info(&KeyFile::parse(INFO), "43", &r)),
            "instance info names another instance"
        );
        // bus options need the [Instance] flag set to "true"
        for (flag, key) in [("session", "no-session-bus"), ("a11y", "no-a11y-bus")] {
            let mut rb = r.clone();
            if flag == "session" {
                rb.no_session_bus = true;
            } else {
                rb.no_a11y_bus = true;
            }
            let want = format!("--{} without [Instance] {}", key, key);
            for info in [INFO.to_string(), format!("{}{}=false\n", INFO, key)] {
                assert_eq!(err(check_info(&KeyFile::parse(&info), "42", &rb)), want);
            }
            assert!(check_info(&KeyFile::parse(&format!("{}{}=true\n", INFO, key)), "42", &rb).is_ok());
        }
    }

    #[test]
    fn runtime_dir_in_a_fake_run_user() {
        let base = std::env::temp_dir().join(format!("flatnix-ident-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let ru = base.to_str().unwrap().to_string();
        let own = base.join(uid().to_string());
        std::fs::create_dir(&own).unwrap();
        chmod(&own, 0o700);
        let own_s = own.to_str().unwrap();
        assert_eq!(check_runtime_dir(&ru, Some(own_s), uid()).unwrap(), own_s);
        // group/other access
        chmod(&own, 0o755);
        assert_eq!(
            err(check_runtime_dir(&ru, Some(own_s), uid())),
            "XDG_RUNTIME_DIR must be the user's own 0700 directory"
        );
        chmod(&own, 0o700);
        // another user's directory (ours, seen from another uid)
        let other = base.join((uid() + 1).to_string());
        std::fs::create_dir(&other).unwrap();
        chmod(&other, 0o700);
        assert_eq!(
            err(check_runtime_dir(&ru, Some(other.to_str().unwrap()), uid() + 1)),
            "XDG_RUNTIME_DIR must be the user's own 0700 directory"
        );
        // a link to another directory resolves elsewhere
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        chmod(&elsewhere, 0o700);
        std::fs::remove_dir(&own).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &own).unwrap();
        assert_eq!(
            err(check_runtime_dir(&ru, Some(own_s), uid())),
            format!("XDG_RUNTIME_DIR {} is not {}/{}", elsewhere.display(), ru, uid())
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn id_and_pid_bounds() {
        assert_eq!(instance_id_from_env(Some("1234567890")).unwrap(), "1234567890");
        assert_eq!(
            err(instance_id_from_env(Some("12345678901"))),
            "FLATNIX_INSTANCE_ID is malformed"
        );
        assert_eq!(err(instance_id_from_env(None)), "FLATNIX_INSTANCE_ID is not set");
        let max = format!(r#"{{"child-pid": {}}}"#, i32::MAX);
        assert_eq!(parse_child_pid(max.as_bytes()).unwrap(), i32::MAX);
        let over = format!(r#"{{"child-pid": {}}}"#, i32::MAX as i64 + 1);
        assert_eq!(
            err(parse_child_pid(over.as_bytes())),
            "bwrapinfo.json child-pid out of range"
        );
        assert_eq!(parse_child_pid(br#"{"child-pid": 2}"#).unwrap(), 2);
        assert_eq!(
            err(parse_child_pid(br#"{"child-pid": 1}"#)),
            "bwrapinfo.json child-pid out of range"
        );
    }
}
