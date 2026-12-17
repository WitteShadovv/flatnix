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

/// `XDG_RUNTIME_DIR` must resolve to `/run/user/<uid>`, owned by the user,
/// mode 0700.
pub fn check_runtime_dir(rt: Option<&str>, uid: u32) -> Result<String> {
    let rt = rt
        .filter(|r| r.starts_with('/'))
        .ok_or_else(|| refuse("XDG_RUNTIME_DIR is not set"))?;
    let real = util::realpath(rt).ok_or_else(|| refuse("XDG_RUNTIME_DIR does not exist"))?;
    if real != format!("/run/user/{}", uid) {
        return Err(refuse(format!("XDG_RUNTIME_DIR {} is not /run/user/{}", real, uid)));
    }
    let st = util::lstat(&real).ok_or_else(|| refuse("XDG_RUNTIME_DIR vanished"))?;
    if !util::is_type(&st, libc::S_IFDIR) || st.st_uid != uid || st.st_mode & 0o777 != 0o700 {
        return Err(refuse("XDG_RUNTIME_DIR must be the user's own 0700 directory"));
    }
    Ok(real)
}

fn open_beneath(dir: &OwnedFd, name: &str, flags: i32) -> std::io::Result<OwnedFd> {
    sys::openat2(
        dir.as_raw_fd(),
        name,
        flags | libc::O_NOFOLLOW,
        sys::RESOLVE_BENEATH_NOLINKS,
    )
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

fn parse_child_pid(json: &[u8]) -> Result<libc::pid_t> {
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
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let id = instance_id_from_env(env_id)?;
    let real_rt = check_runtime_dir(env_rt, uid)?;

    let rt = util::open_fd(&real_rt, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
        .map_err(|e| refuse(format!("{}: {}", real_rt, e)))?;
    let flatpak = open_beneath(&rt, ".flatpak", libc::O_PATH | libc::O_DIRECTORY)
        .map_err(|e| refuse(format!("{}/.flatpak: {}", real_rt, e)))?;
    let inst = open_beneath(&flatpak, &id, libc::O_PATH | libc::O_DIRECTORY)
        .map_err(|e| refuse(format!("instance {}: {}", id, e)))?;
    let lock =
        open_beneath(&inst, ".ref", libc::O_RDONLY).map_err(|e| refuse(format!("instance {} .ref: {}", id, e)))?;
    if !sys::is_locked(lock.as_raw_fd()) {
        return Err(refuse(format!("instance {} is not running", id)));
    }
    drop(lock);
    let info_fd = open_beneath(&inst, "info", libc::O_RDONLY).map_err(|e| refuse(format!("instance info: {}", e)))?;
    let st = sys::fstat(info_fd.as_raw_fd()).map_err(|e| refuse(e.to_string()))?;
    if !util::is_type(&st, libc::S_IFREG) || st.st_uid != uid {
        return Err(refuse("instance info is not the user's regular file"));
    }
    let info_data = sys::read_bounded(info_fd.as_raw_fd(), MAX_INFO).map_err(|e| refuse(e.to_string()))?;
    let info = KeyFile::parse(&String::from_utf8(info_data).map_err(|_| refuse("instance info is not UTF-8"))?);
    check_info(&info, &id, req)?;

    let record = record::read(&real_rt, &id)?;
    if record.app_id != req.app_id {
        return Err(refuse("instance record is for another app"));
    }

    // bwrapinfo.json -> pidfd -> /proc/<pid>/root/.flatpak-info
    let bi =
        open_beneath(&inst, "bwrapinfo.json", libc::O_RDONLY).map_err(|e| refuse(format!("bwrapinfo.json: {}", e)))?;
    let bi_data = sys::read_bounded(bi.as_raw_fd(), 64 << 10).map_err(|e| refuse(e.to_string()))?;
    let child_pid = parse_child_pid(&bi_data)?;
    if let Some(pp) = req.parent_pid {
        if pp != child_pid {
            return Err(refuse("--parent-pid is not the caller's sandbox"));
        }
    }
    let pidfd = sys::pidfd_open(child_pid).map_err(|e| refuse(format!("pidfd_open({}): {}", child_pid, e)))?;
    let root = util::open_fd(
        &format!("/proc/{}/root", child_pid),
        libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        0,
    )
    .map_err(|e| refuse(format!("/proc/{}/root: {}", child_pid, e)))?;
    let fi = sys::openat2(
        root.as_raw_fd(),
        "/.flatpak-info",
        libc::O_RDONLY | libc::O_NOFOLLOW,
        sys::RESOLVE_CONFINED,
    )
    .map_err(|e| refuse(format!("caller /.flatpak-info: {}", e)))?;
    let st = sys::fstat(fi.as_raw_fd()).map_err(|e| refuse(e.to_string()))?;
    if !util::is_type(&st, libc::S_IFREG) {
        return Err(refuse("caller /.flatpak-info is not a regular file"));
    }
    let fi_data = sys::read_bounded(fi.as_raw_fd(), MAX_INFO).map_err(|e| refuse(e.to_string()))?;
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
        &format!("/proc/{}/mountinfo", child_pid),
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
mod tests {
    use super::*;
    use crate::spawn::request::parse;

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

    const INFO: &str = "[Application]\nname=org.example.App\nruntime=runtime/org.flatnix.Platform/x86_64/26.11\n\n\
[Instance]\ninstance-id=42\nbranch=stable\narch=x86_64\nflatnix-version=0.1.0\n";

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
        assert!(check_runtime_dir(None, uid).is_err());
        assert!(check_runtime_dir(Some("relative"), uid).is_err());
        assert!(check_runtime_dir(Some("/tmp"), uid).is_err());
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
}
