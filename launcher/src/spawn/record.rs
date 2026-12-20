// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Instance records (docs/spawn.md 3.2):
//! `$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`, written by the launcher
//! for every instance before bwrap is exec'ed and removed when it exits. The
//! record is what flatnix-spawn knows about a caller: its effective
//! permissions after overrides and conditions, its profile and its `spawn`
//! access. The whole `.flatnix` tree is hidden from every sandbox.

use std::os::fd::{AsRawFd, OwnedFd};

use serde::{Deserialize, Serialize};

use super::sys;
use crate::context::*;
use crate::util::{self, Error, Result};

pub const SCHEMA_VERSION: u32 = 1;
/// Records are small; anything bigger is not ours.
const MAX_RECORD: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    None,
    Sandbox,
    All,
}

impl Access {
    pub fn parse(s: &str) -> Option<Access> {
        match s {
            "none" => Some(Access::None),
            "sandbox" => Some(Access::Sandbox),
            "all" => Some(Access::All),
            _ => None,
        }
    }

    /// The profile's `options.spawn`; absent means `none`
    /// (profile-schema.md). The instance record and the session-bus
    /// proxy both take it from here.
    pub fn of_profile(p: &crate::profile::Profile) -> Access {
        p.options
            .spawn
            .as_deref()
            .and_then(Access::parse)
            .unwrap_or(Access::None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    App,
    SubSandbox,
    Relaunch,
}

/// The effective (computed, condition-evaluated) permissions, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allowed {
    pub shared: Vec<String>,
    pub sockets: Vec<String>,
    pub devices: Vec<String>,
    pub features: Vec<String>,
}

fn names(mask: u32, all: &[&str]) -> Vec<String> {
    all.iter()
        .enumerate()
        .filter(|(i, _)| mask & (1 << i) != 0)
        .map(|(_, n)| n.to_string())
        .collect()
}

fn mask(v: &[String], all: &[&str]) -> Result<u32> {
    let mut m = 0;
    for n in v {
        let b = bitmask_from_string(n, all);
        if b == 0 {
            return Err(Error::usage(format!("instance record: unknown permission {:?}", n)));
        }
        m |= b;
    }
    Ok(m)
}

impl Allowed {
    pub fn from_masks(shares: u32, sockets: u32, devices: u32, features: u32) -> Allowed {
        Allowed {
            shared: names(shares, SHARES),
            sockets: names(sockets, SOCKETS),
            devices: names(devices, DEVICES),
            features: names(features, FEATURES),
        }
    }

    /// (shares, sockets, devices, features)
    pub fn masks(&self) -> Result<(u32, u32, u32, u32)> {
        Ok((
            mask(&self.shared, SHARES)?,
            mask(&self.sockets, SOCKETS)?,
            mask(&self.devices, DEVICES)?,
            mask(&self.features, FEATURES)?,
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    /// Host path (realpath at launch).
    pub path: String,
    /// `MODE_RO`, `MODE_RW` or `MODE_HIDDEN`.
    pub mode: String,
}

/// Export modes: visible read-only, visible read-write, or hidden from the
/// instance (a tmpfs over the host path: `--nofilesystem`, `~/.var/app`,
/// the Flatpak user directory, the runtime override directory).
pub const MODE_RO: &str = "ro";
pub const MODE_RW: &str = "rw";
pub const MODE_HIDDEN: &str = "hidden";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Record {
    pub schema_version: u32,
    pub instance_id: String,
    pub app_id: String,
    pub kind: Kind,
    pub parent: Option<String>,
    pub root: String,
    /// The profile the instance was started from (a store path).
    pub profile: String,
    pub spawn: Access,
    pub allowed: Allowed,
    /// Host paths visible in the instance (filesystem grants and the app's
    /// data directory), with their modes.
    pub exports: Vec<Export>,
    pub seccomp: String,
    /// The instance's home directory (host path, as in its passwd entry).
    pub home: String,
}

/// `<real_rt>/.flatnix/instances`.
pub fn dir(real_rt: &str) -> String {
    format!("{}/.flatnix/instances", real_rt)
}

fn is_instance_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Create `<real_rt>/.flatnix/instances` (0700 each) and return an fd of
/// it, refusing symlinks and directories that are not the user's own 0700.
pub fn open_dir(real_rt: &str, create: bool) -> Result<OwnedFd> {
    open_private_dir(real_rt, &[".flatnix", "instances"], create)
}

/// Create `<real_rt>/<comps...>` (0700 each) and return an fd of the last,
/// refusing symlinks and directories that are not the user's own 0700.
pub fn open_private_dir(real_rt: &str, comps: &[&str], create: bool) -> Result<OwnedFd> {
    let rt = util::open_fd(real_rt, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
        .map_err(|e| Error::setup(format!("{}: {}", real_rt, e)))?;
    let mut cur = rt;
    for &comp in comps {
        if create {
            let c = util::cstr(comp)?;
            // SAFETY: valid dirfd and C string.
            if unsafe { libc::mkdirat(cur.as_raw_fd(), c.as_ptr(), 0o700) } != 0 && util::errno() != libc::EEXIST {
                return Err(Error::setup(format!(
                    "{}/{}: {}",
                    real_rt,
                    comp,
                    std::io::Error::last_os_error()
                )));
            }
        }
        let fd = util::openat_fd(
            cur.as_raw_fd(),
            comp,
            libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0,
        )
        .map_err(|e| Error::setup(format!("{}/{}: {}", real_rt, comp, e)))?;
        let st = sys::fstat(fd.as_raw_fd()).map_err(|e| Error::setup(format!("{}: {}", comp, e)))?;
        // SAFETY: getuid has no preconditions.
        if st.st_uid != unsafe { libc::getuid() } || st.st_mode & 0o077 != 0 {
            return Err(Error::setup(format!(
                "{}/{} must be owned by the user with mode 0700",
                real_rt, comp
            )));
        }
        cur = fd;
    }
    Ok(cur)
}

/// Write the record atomically (O_EXCL temp file, rename). Returns its path.
pub fn write(real_rt: &str, r: &Record) -> Result<String> {
    let d = open_dir(real_rt, true)?;
    let data = serde_json::to_vec_pretty(r).map_err(|e| Error::setup(format!("instance record: {}", e)))?;
    let name = format!("{}.json", r.instance_id);
    let tmp = format!(".{}.tmp", r.instance_id);
    let fd = util::openat_fd(
        d.as_raw_fd(),
        &tmp,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0o600,
    )
    .map_err(|e| Error::setup(format!("instance record {}: {}", tmp, e)))?;
    util::write_all(fd.as_raw_fd(), &data).map_err(|e| Error::setup(format!("instance record: {}", e)))?;
    drop(fd);
    let (ct, cn) = (util::cstr(&tmp)?, util::cstr(&name)?);
    // SAFETY: valid dirfd and C strings.
    if unsafe { libc::renameat(d.as_raw_fd(), ct.as_ptr(), d.as_raw_fd(), cn.as_ptr()) } != 0 {
        return Err(Error::setup(format!(
            "instance record {}: {}",
            name,
            std::io::Error::last_os_error()
        )));
    }
    Ok(format!("{}/{}", dir(real_rt), name))
}

/// Read and check the record of `id`: a regular 0600 file of the user in
/// the user's 0700 directory, opened without following links.
pub fn read(real_rt: &str, id: &str) -> Result<Record> {
    if !is_instance_id(id) {
        return Err(Error::usage(format!("invalid instance id {:?}", id)));
    }
    let d = open_dir(real_rt, false).map_err(|e| Error::usage(format!("no instance records: {}", e)))?;
    // O_NONBLOCK: a FIFO in place of the record is refused by its type
    // below instead of blocking the open.
    let fd = sys::openat2(
        d.as_raw_fd(),
        &format!("{}.json", id),
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        sys::RESOLVE_BENEATH_NOLINKS,
    )
    .map_err(|e| Error::usage(format!("instance {} has no record: {}", id, e)))?;
    let st = sys::fstat(fd.as_raw_fd()).map_err(|e| Error::usage(e.to_string()))?;
    // SAFETY: getuid has no preconditions.
    if !util::is_type(&st, libc::S_IFREG) || st.st_uid != unsafe { libc::getuid() } || st.st_mode & 0o777 != 0o600 {
        return Err(Error::usage(format!(
            "instance record {} is not a 0600 regular file of the user",
            id
        )));
    }
    let data = sys::read_bounded(fd.as_raw_fd(), MAX_RECORD).map_err(|e| Error::usage(e.to_string()))?;
    let r: Record =
        serde_json::from_slice(&data).map_err(|e| Error::usage(format!("instance record {}: {}", id, e)))?;
    if r.schema_version != SCHEMA_VERSION || r.instance_id != id || !is_instance_id(&r.root) {
        return Err(Error::usage(format!("instance record {} is inconsistent", id)));
    }
    if r.exports
        .iter()
        .any(|e| ![MODE_RO, MODE_RW, MODE_HIDDEN].contains(&e.mode.as_str()) || !e.path.starts_with('/'))
    {
        return Err(Error::usage(format!("instance record {}: invalid export", id)));
    }
    r.allowed.masks()?;
    Ok(r)
}

/// Take the exclusive lock that serialises "count the live sub-instances"
/// with "write the new sub-instance's record" (`spawn.maxInstances`):
/// `flock` on `<real_rt>/.flatnix/instances/.lock`. Held until the returned
/// fd is closed.
pub fn lock(real_rt: &str) -> Result<OwnedFd> {
    let d = open_dir(real_rt, true)?;
    let fd = util::openat_fd(
        d.as_raw_fd(),
        ".lock",
        libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0o600,
    )
    .map_err(|e| Error::setup(format!("instance record lock: {}", e)))?;
    let st = sys::fstat(fd.as_raw_fd()).map_err(|e| Error::setup(format!("instance record lock: {}", e)))?;
    if !util::is_type(&st, libc::S_IFREG) {
        return Err(Error::setup("instance record lock is not a regular file"));
    }
    loop {
        // SAFETY: valid fd.
        if unsafe { libc::flock(fd.as_raw_fd(), libc::LOCK_EX) } == 0 {
            return Ok(fd);
        }
        if util::errno() != libc::EINTR {
            return Err(Error::setup(format!(
                "instance record lock: {}",
                std::io::Error::last_os_error()
            )));
        }
    }
}

/// Remove the record of `id` (launcher exit).
pub fn remove(real_rt: &str, id: &str) {
    if is_instance_id(id) {
        let _ = std::fs::remove_file(format!("{}/{}.json", dir(real_rt), id));
    }
}

/// Remove records whose instance directory is gone (after the instance GC).
pub fn gc(real_rt: &str) {
    let base = crate::run::instance::instances_dir(real_rt);
    let Ok(rd) = std::fs::read_dir(dir(real_rt)) else {
        return;
    };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Some(id) = n.strip_suffix(".json") else {
            continue;
        };
        if is_instance_id(id) && !util::exists(&format!("{}/{}", base, id)) {
            crate::debug(&format!("removing stale instance record {}", id));
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Live sub-instances (sub-sandbox or relaunch) whose top-level instance is
/// `root`: records with that root whose instance directory exists.
pub fn count_children(real_rt: &str, root: &str, limit: usize) -> usize {
    let base = crate::run::instance::instances_dir(real_rt);
    let Ok(rd) = std::fs::read_dir(dir(real_rt)) else {
        return 0;
    };
    let mut n = 0;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if !is_instance_id(id) || !util::exists(&format!("{}/{}", base, id)) {
            continue;
        }
        if let Ok(r) = read(real_rt, id) {
            if r.root == root && r.kind != Kind::App {
                n += 1;
                if n > limit {
                    break;
                }
            }
        }
    }
    n
}

#[cfg(test)]
pub mod tests_support {
    use super::*;

    pub fn sample(id: &str) -> Record {
        Record {
            schema_version: 1,
            instance_id: id.into(),
            app_id: "org.example.App".into(),
            kind: Kind::App,
            parent: None,
            root: id.into(),
            profile: "/nix/store/00000000000000000000000000000000-x/p.json".into(),
            spawn: Access::Sandbox,
            allowed: Allowed::from_masks(SHARED_NETWORK, SOCKET_WAYLAND, DEVICE_DRI, FEATURE_MULTIARCH),
            exports: vec![],
            seccomp: "multiarch".into(),
            home: "/home/u".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::sample;
    use super::*;

    fn rt(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("flatnix-rec-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap().to_str().unwrap().to_string()
    }

    #[test]
    fn roundtrip_and_permissions() {
        let rt = rt("rt");
        let p = write(&rt, &sample("123")).unwrap();
        let st = util::lstat(&p).unwrap();
        assert_eq!(st.st_mode & 0o777, 0o600);
        assert_eq!(util::stat(&dir(&rt)).unwrap().st_mode & 0o777, 0o700);
        let r = read(&rt, "123").unwrap();
        assert_eq!(r, sample("123"));
        assert_eq!(
            r.allowed.masks().unwrap(),
            (SHARED_NETWORK, SOCKET_WAYLAND, DEVICE_DRI, FEATURE_MULTIARCH)
        );
        // bad ids
        assert!(read(&rt, "../123").is_err());
        assert!(read(&rt, "12a").is_err());
        assert!(read(&rt, "").is_err());
        // a symlinked record is refused
        std::os::unix::fs::symlink(&p, format!("{}/124.json", dir(&rt))).unwrap();
        assert!(read(&rt, "124").is_err());
        // wrong mode is refused
        std::fs::write(
            format!("{}/125.json", dir(&rt)),
            serde_json::to_vec(&sample("125")).unwrap(),
        )
        .unwrap();
        crate::util::cstr(&format!("{}/125.json", dir(&rt)))
            .map(|c| unsafe { libc::chmod(c.as_ptr(), 0o644) })
            .unwrap();
        assert!(read(&rt, "125").is_err());
        // a record that names another instance is refused
        let mut other = sample("126");
        other.instance_id = "127".into();
        let path = format!("{}/126.json", dir(&rt));
        std::fs::write(&path, serde_json::to_vec(&other).unwrap()).unwrap();
        crate::util::cstr(&path)
            .map(|c| unsafe { libc::chmod(c.as_ptr(), 0o600) })
            .unwrap();
        assert!(read(&rt, "126").is_err());
        // unknown fields are refused
        let path = format!("{}/128.json", dir(&rt));
        let mut v = serde_json::to_value(sample("128")).unwrap();
        v["extra"] = serde_json::json!(1);
        std::fs::write(&path, v.to_string()).unwrap();
        crate::util::cstr(&path)
            .map(|c| unsafe { libc::chmod(c.as_ptr(), 0o600) })
            .unwrap();
        assert!(read(&rt, "128").is_err());
        let _ = std::fs::remove_dir_all(&rt);
    }

    #[test]
    fn export_modes_are_checked() {
        let rt = rt("modes");
        let mut r = sample("130");
        r.exports = vec![
            Export {
                path: "/home/u/a".into(),
                mode: MODE_RW.into(),
            },
            Export {
                path: "/home/u/a/b".into(),
                mode: MODE_HIDDEN.into(),
            },
        ];
        write(&rt, &r).unwrap();
        assert_eq!(read(&rt, "130").unwrap(), r);
        for (path, mode) in [("/home/u/x", "rwx"), ("relative", MODE_RO)] {
            let mut bad = sample("131");
            bad.exports = vec![Export {
                path: path.into(),
                mode: mode.into(),
            }];
            let _ = std::fs::remove_file(format!("{}/131.json", dir(&rt)));
            write(&rt, &bad).unwrap();
            assert!(read(&rt, "131").is_err(), "{} {}", path, mode);
        }
        let _ = std::fs::remove_dir_all(&rt);
    }

    /// The count-and-reserve lock is exclusive (flock is per open file
    /// description, so a second open in this process conflicts).
    #[test]
    fn lock_is_exclusive() {
        let rt = rt("lock");
        let held = lock(&rt).unwrap();
        let other = util::open_fd(&format!("{}/.lock", dir(&rt)), libc::O_RDWR | libc::O_CLOEXEC, 0).unwrap();
        // SAFETY: valid fd.
        assert_ne!(
            unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert_eq!(util::errno(), libc::EWOULDBLOCK);
        drop(held);
        // SAFETY: valid fd.
        assert_eq!(
            unsafe { libc::flock(other.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        // the lock file is not a record
        gc(&rt);
        assert_eq!(count_children(&rt, "1", 10), 0);
        let _ = std::fs::remove_dir_all(&rt);
    }

    #[test]
    fn symlinked_record_dir_is_refused() {
        let rt = rt("link");
        let elsewhere = format!("{}/elsewhere", rt);
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, format!("{}/.flatnix", rt)).unwrap();
        assert!(write(&rt, &sample("1")).is_err());
        assert!(read(&rt, "1").is_err());
        let _ = std::fs::remove_dir_all(&rt);
    }

    #[test]
    fn gc_and_count() {
        let rt = rt("gc");
        let base = crate::run::instance::instances_dir(&rt);
        std::fs::create_dir_all(format!("{}/1", base)).unwrap();
        std::fs::create_dir_all(format!("{}/2", base)).unwrap();
        write(&rt, &sample("1")).unwrap();
        let mut c = sample("2");
        c.kind = Kind::SubSandbox;
        c.root = "1".into();
        c.parent = Some("1".into());
        write(&rt, &c).unwrap();
        let mut stale = sample("3");
        stale.kind = Kind::SubSandbox;
        stale.root = "1".into();
        write(&rt, &stale).unwrap();
        assert_eq!(count_children(&rt, "1", 10), 1);
        gc(&rt);
        assert!(!util::exists(&format!("{}/3.json", dir(&rt))));
        assert!(util::exists(&format!("{}/2.json", dir(&rt))));
        let _ = std::fs::remove_dir_all(&rt);
    }

    fn err<T: std::fmt::Debug>(r: Result<T>) -> String {
        r.unwrap_err().msg
    }

    fn chmod(p: &str, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Write `r` as `<id>.json` without `write` (any content and mode).
    fn put(rt: &str, id: &str, r: &Record, mode: u32) -> String {
        let p = format!("{}/{}.json", dir(rt), id);
        let _ = std::fs::remove_file(&p);
        std::fs::write(&p, serde_json::to_vec(r).unwrap()).unwrap();
        chmod(&p, mode);
        p
    }

    #[test]
    fn instance_ids() {
        for ok in ["1", "42", "1234567890"] {
            assert!(is_instance_id(ok), "{}", ok);
        }
        for bad in ["", "12345678901", "1a", "../x", "-1", "+1", " 1", "1/2", "١"] {
            assert!(!is_instance_id(bad), "{:?}", bad);
        }
        let rt = rt("ids");
        write(&rt, &sample("1")).unwrap();
        for bad in ["", "12345678901", "1a", "../x"] {
            assert_eq!(err(read(&rt, bad)), format!("invalid instance id {:?}", bad));
        }
        let _ = std::fs::remove_dir_all(&rt);
    }

    /// The directory and file rules, each against a positive control.
    #[test]
    fn modes_and_links() {
        let rt = rt("modes2");
        write(&rt, &sample("1")).unwrap();
        assert!(read(&rt, "1").is_ok());
        // the instances directory open to others
        chmod(&dir(&rt), 0o755);
        assert_eq!(
            err(open_dir(&rt, false)),
            format!("{}/instances must be owned by the user with mode 0700", rt)
        );
        assert!(err(read(&rt, "1")).starts_with("no instance records: "));
        chmod(&dir(&rt), 0o700);
        chmod(&format!("{}/.flatnix", rt), 0o750);
        assert_eq!(
            err(open_dir(&rt, true)),
            format!("{}/.flatnix must be owned by the user with mode 0700", rt)
        );
        chmod(&format!("{}/.flatnix", rt), 0o700);
        assert!(open_dir(&rt, false).is_ok());
        // a record readable by others, or executable
        for mode in [0o644, 0o640, 0o700, 0o400] {
            put(&rt, "2", &sample("2"), mode);
            assert_eq!(
                err(read(&rt, "2")),
                "instance record 2 is not a 0600 regular file of the user",
                "{:o}",
                mode
            );
        }
        put(&rt, "2", &sample("2"), 0o600);
        assert!(read(&rt, "2").is_ok());
        // a link to a valid record (also a relative one)
        std::os::unix::fs::symlink(format!("{}/2.json", dir(&rt)), format!("{}/3.json", dir(&rt))).unwrap();
        std::os::unix::fs::symlink("2.json", format!("{}/4.json", dir(&rt))).unwrap();
        for id in ["3", "4"] {
            let m = err(read(&rt, id));
            assert!(
                m.starts_with(&format!("instance {} has no record: ", id)) && m.contains("os error 40"),
                "{}",
                m
            );
        }
        // a FIFO (used to block the open)
        let c = util::cstr(&format!("{}/6.json", dir(&rt))).unwrap();
        // SAFETY: valid path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let fifo = std::path::PathBuf::from(format!("{}/6.json", dir(&rt)));
        let r = crate::spawn::identity::tests_support::without_blocking_on(&fifo, || read(&rt, "6"));
        assert_eq!(err(r), "instance record 6 is not a 0600 regular file of the user");
        // a directory named like a record
        std::fs::create_dir(format!("{}/5.json", dir(&rt))).unwrap();
        chmod(&format!("{}/5.json", dir(&rt)), 0o600);
        assert_eq!(
            err(read(&rt, "5")),
            "instance record 5 is not a 0600 regular file of the user"
        );
        let _ = std::fs::remove_dir_all(&rt);
    }

    #[test]
    fn consistency() {
        let rt = rt("consist");
        write(&rt, &sample("1")).unwrap();
        for (id, f) in [
            ("6", (|r: &mut Record| r.root = "../1".into()) as fn(&mut Record)),
            ("7", |r: &mut Record| r.root = String::new()),
            ("8", |r: &mut Record| r.schema_version = 2),
        ] {
            let mut r = sample(id);
            f(&mut r);
            put(&rt, id, &r, 0o600);
            assert_eq!(err(read(&rt, id)), format!("instance record {} is inconsistent", id));
        }
        let mut r = sample("9");
        r.allowed.devices = vec!["bogus".into()];
        put(&rt, "9", &r, 0o600);
        assert_eq!(err(read(&rt, "9")), "instance record: unknown permission \"bogus\"");
        let _ = std::fs::remove_dir_all(&rt);
    }

    /// `remove` only ever removes `<id>.json` of a valid id in the records
    /// directory.
    #[test]
    fn remove_is_confined() {
        let rt = rt("remove");
        write(&rt, &sample("1")).unwrap();
        let outside = format!("{}/.flatnix/x.json", rt);
        std::fs::write(&outside, b"{}").unwrap();
        remove(&rt, "../x");
        assert!(util::exists(&outside));
        remove(&rt, "1");
        assert!(!util::exists(&format!("{}/1.json", dir(&rt))));
        let _ = std::fs::remove_dir_all(&rt);
    }

    #[test]
    fn access_names() {
        assert_eq!(Access::parse("none"), Some(Access::None));
        assert_eq!(Access::parse("sandbox"), Some(Access::Sandbox));
        assert_eq!(Access::parse("all"), Some(Access::All));
        for bad in ["", "All", "ALL", "sandbox ", "true", "1"] {
            assert_eq!(Access::parse(bad), None, "{:?}", bad);
        }
        assert!(Access::None < Access::Sandbox && Access::Sandbox < Access::All);
    }

    /// The lock file is created 0600 and must be a regular file.
    #[test]
    fn lock_file_rules() {
        let rt = rt("lockrules");
        drop(lock(&rt).unwrap());
        let p = format!("{}/.lock", dir(&rt));
        assert_eq!(util::lstat(&p).unwrap().st_mode & 0o777, 0o600);
        std::fs::remove_file(&p).unwrap();
        std::fs::create_dir(&p).unwrap();
        let m = err(lock(&rt));
        assert!(m.starts_with("instance record lock: "), "{}", m);
        std::fs::remove_dir(&p).unwrap();
        std::os::unix::fs::symlink("/dev/null", &p).unwrap();
        let m = err(lock(&rt));
        assert!(
            m.starts_with("instance record lock: ") && m.contains("os error 40"),
            "{}",
            m
        );
        std::fs::remove_file(&p).unwrap();
        // a FIFO is refused by its type
        let c = util::cstr(&p).unwrap();
        // SAFETY: valid path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert_eq!(err(lock(&rt)), "instance record lock is not a regular file");
        let _ = std::fs::remove_dir_all(&rt);
    }
}
