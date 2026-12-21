// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Expose fds (`--bind-fd`, `--ro-bind-fd`; docs/spawn.md 5.7). An expose
//! makes an object the caller can already reach visible in the sub-instance
//! at the same path. The fd comes from the caller (or from flatpak-portal's
//! lookup of a caller-supplied path), so every property is checked here:
//!
//!   1. O_PATH, and a directory or regular file (no symlink, socket, FIFO,
//!      device);
//!   2. its path D (readlink of the fd) is absolute and normalised;
//!   3. D resolves in the caller's root (RESOLVE_IN_ROOT, no links) to the
//!      same (st_dev, st_ino);
//!   4. read-write only where the most specific entry of the caller's record
//!      covering D is read-write (or below the caller's own
//!      `~/.var/app/<appId>`), and not on a read-only mount;
//!   5. D is not a reserved destination;
//!   6. for a directory: the caller's view below D is the host's. bwrap
//!      mounts `--bind-fd` by the path of the fd and recursively, so the
//!      sub-instance gets the host's tree below D, not the caller's. D is
//!      refused when the caller's record has a hidden path below it (or,
//!      for read-write, a path that is not read-write), and when any mount
//!      of the caller's mount namespace lies below it (a tmpfs hiding a
//!      path, a read-only sub-grant, any bind).
//!
//! Accepted fds are mounted object-based (bwrap --bind-fd/--ro-bind-fd of the
//! verified fd) at D.

use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use super::record::{Record, MODE_HIDDEN, MODE_RW};
use super::sys;
use crate::util::{self, Error, Result};

/// Destinations that can never be exposed (at, under, or above).
pub const RESERVED: &[&str] = &[
    "/.flatpak-info",
    "/proc",
    "/sys",
    "/dev",
    "/etc",
    "/usr",
    "/app",
    "/bin",
    "/sbin",
    "/lib",
    "/lib32",
    "/lib64",
    "/run/flatpak",
    "/run/host",
    "/run/parent",
    "/run/flatnix",
    "/run/user",
    "/tmp/.X11-unix",
    "/nix",
];

#[derive(Debug)]
pub struct Exposed {
    /// The verified fd (CLOEXEC copy owned by us).
    pub fd: OwnedFd,
    pub dest: String,
    pub writable: bool,
}

fn refuse(msg: impl Into<String>) -> Error {
    Error::usage(msg)
}

/// Absolute, no empty/`.`/`..` components, no trailing slash, not "/".
pub fn is_normalised(p: &str) -> bool {
    p.starts_with('/')
        && p.len() > 1
        && !p.ends_with('/')
        && p[1..].split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

/// Rule 5 (lexical): `d` must not be at, under or above a reserved path.
pub fn reserved_destination(d: &str, home: &str, uid: u32) -> Option<String> {
    let mut list: Vec<String> = RESERVED.iter().map(|s| s.to_string()).collect();
    list.push(format!("/run/user/{}", uid));
    for r in &list {
        if util::has_path_prefix(d, r) || util::has_path_prefix(r, d) {
            return Some(r.clone());
        }
    }
    // The home directory (a tmpfs in the sub-sandbox) and ~/.var/app may
    // not be replaced, nor anything above them; below them is fine.
    let home = home.trim_end_matches('/');
    [home.to_string(), format!("{}/.var/app", home)]
        .into_iter()
        .find(|r| util::has_path_prefix(r, d))
}

/// The caller's own data directory, `~/.var/app/<appId>`.
fn own_dir(rec: &Record) -> String {
    format!("{}/.var/app/{}", rec.home.trim_end_matches('/'), rec.app_id)
}

/// The mode of the most specific record entry at or above `d` (the caller's
/// own data directory counts as a read-write entry); None if no entry
/// covers `d`.
pub fn mode_at<'a>(d: &str, rec: &'a Record) -> Option<&'a str> {
    let own = own_dir(rec);
    let mut best: Option<(usize, &str)> = None;
    if util::has_path_prefix(d, &own) {
        best = Some((own.len(), MODE_RW));
    }
    for e in &rec.exports {
        if util::has_path_prefix(d, &e.path) && best.map_or(true, |(l, _)| e.path.len() >= l) {
            best = Some((e.path.len(), e.mode.as_str()));
        }
    }
    best.map(|(_, m)| m)
}

/// Rule 4 (record part): may `d` be exposed read-write for this caller?
/// Decided by the most specific entry, so a `:ro` or hidden path below an
/// rw grant stays what it is.
pub fn rw_allowed(d: &str, rec: &Record) -> bool {
    mode_at(d, rec) == Some(MODE_RW)
}

/// Rule 6 (record part): an entry strictly below `d` that the sub-instance
/// would see differently from the caller if `d` were mounted from the host
/// recursively: a hidden path, or (for read-write) any path that is not
/// read-write.
pub fn differs_below<'a>(d: &str, writable: bool, rec: &'a Record) -> Option<&'a str> {
    rec.exports
        .iter()
        .find(|e| {
            e.path != d
                && util::has_path_prefix(&e.path, d)
                && (e.mode == MODE_HIDDEN || (writable && e.mode != MODE_RW))
        })
        .map(|e| e.path.as_str())
}

/// Rule 6 (mount part): a mount point of the caller strictly below `d`.
pub fn mount_below<'a>(d: &str, mounts: &'a [String]) -> Option<&'a str> {
    mounts
        .iter()
        .find(|m| m.as_str() != d && util::has_path_prefix(m, d))
        .map(|m| m.as_str())
}

/// Mount points of a `/proc/<pid>/mountinfo` (field 5, relative to that
/// process's root; octal escapes decoded). Malformed lines are an error.
pub fn parse_mountinfo(data: &[u8]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for line in data.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
        let f = line
            .split(|b| *b == b' ')
            .nth(4)
            .ok_or_else(|| refuse("caller mountinfo: malformed line"))?;
        let mut p = Vec::with_capacity(f.len());
        let mut i = 0;
        while i < f.len() {
            if f[i] == b'\\' {
                // exactly three octal digits (from_str_radix alone would
                // also take a sign, as in `\+77`)
                let oct = f
                    .get(i + 1..i + 4)
                    .filter(|o| o.iter().all(|b| (b'0'..=b'7').contains(b)))
                    .and_then(|o| std::str::from_utf8(o).ok())
                    .and_then(|o| u8::from_str_radix(o, 8).ok())
                    .ok_or_else(|| refuse("caller mountinfo: bad escape"))?;
                p.push(oct);
                i += 4;
            } else {
                p.push(f[i]);
                i += 1;
            }
        }
        // Non-UTF-8 mount points cannot equal a UTF-8 D, but one could lie
        // below it: keep a lossy form (prefix checks stay meaningful).
        out.push(String::from_utf8_lossy(&p).into_owned());
    }
    Ok(out)
}

/// Check one expose fd against the caller (root fd of its sandbox, its
/// record and the mount points of its mount namespace). `fd` is the number
/// the portal passed; we keep a CLOEXEC dup.
pub fn check(
    fd: RawFd,
    writable: bool,
    caller_root: &OwnedFd,
    rec: &Record,
    mounts: &[String],
    uid: u32,
) -> Result<Exposed> {
    let fl = sys::fd_status_flags(fd).map_err(|e| refuse(format!("expose fd {}: {}", fd, e)))?;
    if fl & libc::O_PATH != libc::O_PATH {
        return Err(refuse(format!("expose fd {} is not O_PATH", fd)));
    }
    let st = sys::fstat(fd).map_err(|e| refuse(format!("expose fd {}: {}", fd, e)))?;
    let t = st.st_mode & libc::S_IFMT;
    if t != libc::S_IFDIR && t != libc::S_IFREG {
        return Err(refuse(format!("expose fd {} is not a directory or regular file", fd)));
    }
    let raw = sys::fd_path(fd).map_err(|e| refuse(format!("expose fd {}: {}", fd, e)))?;
    let d = String::from_utf8(raw).map_err(|_| refuse(format!("expose fd {}: path is not UTF-8", fd)))?;
    if !is_normalised(&d) || d.contains('\n') {
        return Err(refuse(format!(
            "expose fd {}: path {:?} is not a normalised absolute path",
            fd, d
        )));
    }
    if let Some(r) = reserved_destination(&d, &rec.home, uid) {
        return Err(refuse(format!("expose {}: reserved destination ({})", d, r)));
    }
    // 3: the same object at the same path in the caller's sandbox
    let inside = sys::openat2(
        caller_root.as_raw_fd(),
        &d,
        libc::O_PATH | libc::O_NOFOLLOW,
        sys::RESOLVE_CONFINED,
    )
    .map_err(|e| refuse(format!("expose {}: not visible in the caller: {}", d, e)))?;
    let st2 = sys::fstat(inside.as_raw_fd()).map_err(|e| refuse(e.to_string()))?;
    if st2.st_dev != st.st_dev || st2.st_ino != st.st_ino {
        return Err(refuse(format!("expose {}: a different object in the caller", d)));
    }
    if mode_at(&d, rec) == Some(MODE_HIDDEN) {
        return Err(refuse(format!("expose {}: hidden from the caller", d)));
    }
    if writable && !rw_allowed(&d, rec) {
        return Err(refuse(format!(
            "expose {}: read-write outside the caller's read-write exports",
            d
        )));
    }
    if writable && sys::fd_on_readonly_mount(fd).map_err(|e| refuse(format!("expose {}: {}", d, e)))? {
        return Err(refuse(format!("expose {}: read-write of a read-only mount", d)));
    }
    // 6: below a directory, the caller must see exactly the host's tree
    if t == libc::S_IFDIR {
        if let Some(p) = differs_below(&d, writable, rec) {
            return Err(refuse(format!(
                "expose {}: the caller sees {} below it differently (hidden or read-only)",
                d, p
            )));
        }
        if let Some(m) = mount_below(&d, mounts) {
            return Err(refuse(format!("expose {}: the caller has a mount below it ({})", d, m)));
        }
    }
    let dup = sys::dup_cloexec(fd).map_err(|e| refuse(e.to_string()))?;
    Ok(Exposed {
        fd: dup,
        dest: d,
        writable,
    })
}

/// `--usr-fd`/`--app-fd` of a relaunch (docs/spawn.md 5.3, 5.7): rules 1-3,
/// 5 and 6 of `check`, with a directory required; always mounted
/// read-only (`<usr>/etc` lies below the checked tree). Returns the
/// verified fd and the caller-side path.
pub fn check_tree(
    fd: RawFd,
    what: &str,
    caller_root: &OwnedFd,
    rec: &Record,
    mounts: &[String],
    uid: u32,
) -> Result<Exposed> {
    let st = sys::fstat(fd).map_err(|e| refuse(format!("{} fd {}: {}", what, fd, e)))?;
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(refuse(format!("{} fd {} is not a directory", what, fd)));
    }
    let e = check(fd, false, caller_root, rec, mounts, uid).map_err(|e| refuse(format!("{}: {}", what, e.msg)))?;
    Ok(e)
}

/// Bounded listing of a directory reached through an O_PATH fd: plain
/// UTF-8 names only (no `/`, NUL, newline, `.`/`..`), sorted, at most
/// `max` of them (more is an error: the request is refused rather than
/// silently truncated).
pub fn list_dir(dirfd: &OwnedFd, max: usize) -> Result<Vec<String>> {
    let fd = sys::openat2(
        dirfd.as_raw_fd(),
        ".",
        libc::O_RDONLY | libc::O_DIRECTORY,
        sys::RESOLVE_BENEATH_NOLINKS,
    )
    .map_err(|e| refuse(format!("listing a directory: {}", e)))?;
    let path = format!("/proc/self/fd/{}", fd.as_raw_fd());
    let rd = std::fs::read_dir(&path).map_err(|e| refuse(format!("listing a directory: {}", e)))?;
    let mut out = Vec::new();
    for e in rd {
        let e = e.map_err(|e| refuse(format!("listing a directory: {}", e)))?;
        let Ok(n) = e.file_name().into_string() else {
            continue;
        };
        if n.is_empty() || n == "." || n == ".." || n.contains(['/', '\0', '\n']) {
            continue;
        }
        if out.len() >= max {
            return Err(refuse(format!("directory has more than {} entries", max)));
        }
        out.push(n);
    }
    out.sort();
    Ok(out)
}

/// The path of `fd` if it lies in the Nix store (`/nix/store/<x>/...` or a
/// store path itself).
pub fn store_path_of(fd: RawFd) -> Option<String> {
    let raw = sys::fd_path(fd).ok()?;
    let d = String::from_utf8(raw).ok()?;
    util::store_root(&d).map(|_| d)
}

/// The path part of `check_store`: a normalised store path (no newline)
/// whose store root is in the caller's closure.
pub fn check_store_dest(d: &str, closure: &std::collections::BTreeSet<String>) -> Result<()> {
    if !is_normalised(d) || d.contains('\n') {
        return Err(refuse(format!("expose {:?}: not a normalised absolute path", d)));
    }
    let root = util::store_root(d).ok_or_else(|| refuse(format!("expose {}: not a store path", d)))?;
    if !closure.contains(&root) {
        return Err(refuse(format!("expose {}: store path outside the caller's closure", d)));
    }
    Ok(())
}

/// A read-only expose of a store path: allowed only for objects of the
/// caller's own store closure (which the sub-sandbox mounts anyway), with
/// rules 1-3 of `check`; the fd itself is not mounted.
pub fn check_store(fd: RawFd, caller_root: &OwnedFd, closure: &std::collections::BTreeSet<String>) -> Result<()> {
    let fl = sys::fd_status_flags(fd).map_err(|e| refuse(format!("expose fd {}: {}", fd, e)))?;
    if fl & libc::O_PATH != libc::O_PATH {
        return Err(refuse(format!("expose fd {} is not O_PATH", fd)));
    }
    let st = sys::fstat(fd).map_err(|e| refuse(format!("expose fd {}: {}", fd, e)))?;
    let t = st.st_mode & libc::S_IFMT;
    if t != libc::S_IFDIR && t != libc::S_IFREG {
        return Err(refuse(format!("expose fd {} is not a directory or regular file", fd)));
    }
    let d = store_path_of(fd).ok_or_else(|| refuse(format!("expose fd {}: not a store path", fd)))?;
    check_store_dest(&d, closure)?;
    let inside = sys::openat2(
        caller_root.as_raw_fd(),
        &d,
        libc::O_PATH | libc::O_NOFOLLOW,
        sys::RESOLVE_CONFINED,
    )
    .map_err(|e| refuse(format!("expose {}: not visible in the caller: {}", d, e)))?;
    let st2 = sys::fstat(inside.as_raw_fd()).map_err(|e| refuse(e.to_string()))?;
    if st2.st_dev != st.st_dev || st2.st_ino != st.st_ino {
        return Err(refuse(format!("expose {}: a different object in the caller", d)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn::record::{Export, Kind};

    fn rec(home: &str, exports: Vec<Export>) -> Record {
        let mut r = crate::spawn::record::tests_support::sample("1");
        r.home = home.into();
        r.exports = exports;
        r.kind = Kind::App;
        r
    }

    #[test]
    fn normalised() {
        assert!(is_normalised("/a/b"));
        for bad in ["/", "a", "/a/", "/a//b", "/a/./b", "/a/../b", ""] {
            assert!(!is_normalised(bad), "{}", bad);
        }
    }

    #[test]
    fn reserved() {
        let h = "/home/u";
        for d in [
            "/.flatpak-info",
            "/etc",
            "/etc/passwd",
            "/run",
            "/run/user/1000",
            "/run/user/1000/bus",
            "/nix/store/x",
            "/proc/1/root",
            "/home/u",
            "/home",
            "/home/u/.var/app",
            "/home/u/.var",
            "/tmp/.X11-unix/X0",
            "/usr/lib",
        ] {
            assert!(reserved_destination(d, h, 1000).is_some(), "{}", d);
        }
        for d in [
            "/home/u/Downloads",
            "/home/u/.var/app/org.example.App/x",
            "/tmp/x",
            "/mnt/data",
        ] {
            assert!(reserved_destination(d, h, 1000).is_none(), "{}", d);
        }
    }

    #[test]
    fn rw_rules() {
        let r = rec(
            "/home/u",
            vec![
                Export {
                    path: "/home/u/Downloads".into(),
                    mode: "rw".into(),
                },
                Export {
                    path: "/home/u/Music".into(),
                    mode: "ro".into(),
                },
            ],
        );
        assert!(rw_allowed("/home/u/Downloads/x", &r));
        assert!(rw_allowed("/home/u/.var/app/org.example.App/data/f", &r));
        assert!(!rw_allowed("/home/u/Music/x", &r));
        assert!(!rw_allowed("/home/u/.var/app/org.example.Other/x", &r));
        assert!(!rw_allowed("/home/u/Downloadsx", &r));
    }

    fn ex(path: &str, mode: &str) -> Export {
        Export {
            path: path.into(),
            mode: mode.into(),
        }
    }

    /// The most specific entry decides (a `:ro` or hidden path below an rw
    /// grant), and a directory with a hidden or (for rw) non-rw entry below
    /// it is refused: otherwise an expose would show the host's tree.
    #[test]
    fn nested_entries() {
        let r = rec(
            "/home/u",
            vec![
                ex("/home/u/proj", "rw"),
                ex("/home/u/proj/secret", "hidden"),
                ex("/home/u/proj/keep", "ro"),
                ex("/home/u/.local/share", "rw"),
                ex("/home/u/.local/share/flatpak", "hidden"),
                ex("/home/u/.var/app", "hidden"),
                ex("/home/u/.var/app/org.example.App", "rw"),
            ],
        );
        assert_eq!(mode_at("/home/u/proj/x", &r), Some("rw"));
        assert_eq!(mode_at("/home/u/proj/keep/f", &r), Some("ro"));
        assert_eq!(mode_at("/home/u/proj/secret/k", &r), Some("hidden"));
        assert_eq!(mode_at("/home/u/.var/app/org.example.Other", &r), Some("hidden"));
        assert_eq!(mode_at("/elsewhere", &r), None);
        assert!(rw_allowed("/home/u/proj/x", &r));
        assert!(!rw_allowed("/home/u/proj/keep", &r));
        assert!(!rw_allowed("/home/u/proj/keep/f", &r));
        assert!(!rw_allowed("/home/u/proj/secret/k", &r));
        assert!(rw_allowed("/home/u/.var/app/org.example.App/x", &r));
        // below a directory
        assert_eq!(differs_below("/home/u/proj", false, &r), Some("/home/u/proj/secret"));
        assert!(differs_below("/home/u/proj", true, &r).is_some());
        assert_eq!(differs_below("/home/u/proj/keep", false, &r), None);
        assert_eq!(differs_below("/home/u/proj/x", true, &r), None);
        assert_eq!(
            differs_below("/home/u/.local/share", true, &r),
            Some("/home/u/.local/share/flatpak")
        );
        assert_eq!(differs_below("/home/u/.local/share/Steam", true, &r), None);
        // an rw entry below an ro expose is narrowed, not hidden
        let r2 = rec("/home/u", vec![ex("/data", "ro"), ex("/data/w", "rw")]);
        assert_eq!(differs_below("/data", false, &r2), None);
        assert_eq!(differs_below("/data", true, &r2), None);
        let r3 = rec("/home/u", vec![ex("/data", "rw"), ex("/data/r", "ro")]);
        assert_eq!(differs_below("/data", false, &r3), None);
        assert_eq!(differs_below("/data", true, &r3), Some("/data/r"));
    }

    #[test]
    fn mounts_below() {
        let m: Vec<String> = ["/", "/home/u/proj", "/home/u/proj/secret", "/home/u/projx"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(mount_below("/home/u/proj", &m), Some("/home/u/proj/secret"));
        assert_eq!(mount_below("/home/u/proj/secret", &m), None);
        assert_eq!(mount_below("/home/u/proj/other", &m), None);
        assert_eq!(mount_below("/home/u/pro", &m), None);
        assert_eq!(mount_below("/home", &m), Some("/home/u/proj"));
    }

    #[test]
    fn mountinfo_parsing() {
        let data = b"22 1 0:20 / / rw,relatime - tmpfs tmpfs rw\n\
23 22 0:21 /home/u/proj /home/u/proj rw - ext4 /dev/x rw\n\
24 23 0:22 / /home/u/proj/with\\040space\\134x rw - tmpfs tmpfs rw\n";
        assert_eq!(
            parse_mountinfo(data).unwrap(),
            vec!["/", "/home/u/proj", "/home/u/proj/with space\\x"]
        );
        assert!(parse_mountinfo(b"1 2 3\n").is_err());
        assert!(parse_mountinfo(b"1 2 0:1 / /a\\04 rw - t t rw\n").is_err());
        // our own mountinfo parses
        let own = std::fs::read("/proc/self/mountinfo").unwrap();
        assert!(parse_mountinfo(&own).unwrap().iter().any(|m| m == "/"));
    }

    /// Rule 6 with a fake root: a directory with a mount (or a record entry)
    /// below it is refused, a file or a directory without is accepted.
    #[test]
    fn directory_with_something_below() {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let base = std::env::temp_dir().join(format!("flatnix-expose6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("d/sub")).unwrap();
        std::fs::write(base.join("d/f"), b"x").unwrap();
        let base = base.canonicalize().unwrap().to_str().unwrap().to_string();
        let root = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let o = |p: &str| util::open_fd(p, libc::O_PATH | libc::O_CLOEXEC, 0).unwrap();
        let d = format!("{}/d", base);
        let r = rec("/nonexistent-home", vec![ex(&base, "rw")]);
        let none: Vec<String> = vec![];
        let below = vec![format!("{}/sub", d)];
        assert!(check(o(&d).as_raw_fd(), true, &root, &r, &none, uid).is_ok());
        assert!(check(o(&d).as_raw_fd(), false, &root, &r, &below, uid).is_err());
        assert!(check(o(&d).as_raw_fd(), true, &root, &r, &below, uid).is_err());
        // a file: nothing can be below it
        assert!(check(o(&format!("{}/f", d)).as_raw_fd(), true, &root, &r, &below, uid).is_ok());
        let rh = rec(
            "/nonexistent-home",
            vec![ex(&base, "rw"), ex(&format!("{}/sub", d), "hidden")],
        );
        assert!(check(o(&d).as_raw_fd(), false, &root, &rh, &none, uid).is_err());
        assert!(check(o(&format!("{}/sub", d)).as_raw_fd(), false, &root, &rh, &none, uid).is_err());
        assert!(check(o(&format!("{}/f", d)).as_raw_fd(), true, &root, &rh, &none, uid).is_ok());
        let ro = rec(
            "/nonexistent-home",
            vec![ex(&base, "rw"), ex(&format!("{}/sub", d), "ro")],
        );
        assert!(check(o(&d).as_raw_fd(), false, &root, &ro, &none, uid).is_ok());
        assert!(check(o(&d).as_raw_fd(), true, &root, &ro, &none, uid).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The fd checks against a fake caller root (a directory standing in for
    /// /proc/<pid>/root): only O_PATH dirs/files visible at the same path
    /// in that root pass.
    #[test]
    fn fd_checks_with_fake_root() {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let base = std::env::temp_dir().join(format!("flatnix-expose-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap().to_str().unwrap().to_string();
        // The "caller root" is "/", so host paths equal caller paths; an
        // object outside a second, narrower root is used for rule 3.
        let root = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let r = rec("/nonexistent-home", vec![]);
        std::fs::write(format!("{}/file", base), b"x").unwrap();
        std::fs::create_dir_all(format!("{}/dir", base)).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", format!("{}/link", base)).unwrap();
        let o = |p: &str, fl: i32| util::open_fd(p, fl | libc::O_CLOEXEC, 0).unwrap();
        let f = o(&format!("{}/file", base), libc::O_PATH);
        let e = check(f.as_raw_fd(), false, &root, &r, &[], uid).unwrap();
        assert_eq!(e.dest, format!("{}/file", base));
        assert!(check(
            o(&format!("{}/dir", base), libc::O_PATH).as_raw_fd(),
            false,
            &root,
            &r,
            &[],
            uid
        )
        .is_ok());
        // not O_PATH
        assert!(check(
            o(&format!("{}/file", base), libc::O_RDONLY).as_raw_fd(),
            false,
            &root,
            &r,
            &[],
            uid
        )
        .is_err());
        // a symlink itself (O_PATH|O_NOFOLLOW)
        let l = o(&format!("{}/link", base), libc::O_PATH | libc::O_NOFOLLOW);
        assert!(check(l.as_raw_fd(), false, &root, &r, &[], uid).is_err());
        // a FIFO
        let fifo = util::cstr(&format!("{}/fifo", base)).unwrap();
        // SAFETY: valid path.
        unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) };
        assert!(check(
            o(&format!("{}/fifo", base), libc::O_PATH).as_raw_fd(),
            false,
            &root,
            &r,
            &[],
            uid
        )
        .is_err());
        // rw without an rw export
        assert!(check(f.as_raw_fd(), true, &root, &r, &[], uid).is_err());
        let r_rw = rec(
            "/nonexistent-home",
            vec![Export {
                path: base.clone(),
                mode: "rw".into(),
            }],
        );
        assert!(check(f.as_raw_fd(), true, &root, &r_rw, &[], uid).is_ok());
        // not visible in a narrower caller root
        let narrow = o(&format!("{}/dir", base), libc::O_PATH | libc::O_DIRECTORY);
        assert!(check(f.as_raw_fd(), false, &narrow, &r, &[], uid).is_err());
        // reserved: /etc, /proc
        assert!(check(o("/etc", libc::O_PATH).as_raw_fd(), false, &root, &r, &[], uid).is_err());
        assert!(check(o("/proc/self", libc::O_PATH).as_raw_fd(), false, &root, &r, &[], uid).is_err());
        // a deleted file has a "(deleted)" path that is not visible
        let gone = format!("{}/gone", base);
        std::fs::write(&gone, b"x").unwrap();
        let g = o(&gone, libc::O_PATH);
        std::fs::remove_file(&gone).unwrap();
        assert!(check(g.as_raw_fd(), false, &root, &r, &[], uid).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Store-path exposes: only objects of the caller's closure, O_PATH,
    /// visible at the same path in the caller.
    /// Any store path of the test environment (the test binary's
    /// interpreter or libc lives in the store under Nix builds).
    /// A store path that is a directory or a regular file itself: a store
    /// path can also be a symlink (to another store path), which an expose
    /// refuses, so the first entry of /nix/store will not do.
    fn any_store_path() -> Option<String> {
        let plain = |p: &str| {
            std::fs::symlink_metadata(p)
                .map(|m| m.is_dir() || m.is_file())
                .unwrap_or(false)
        };
        ["/proc/self/exe"]
            .iter()
            .filter_map(|l| std::fs::read_link(l).ok())
            .map(|p| p.to_string_lossy().into_owned())
            .chain(std::env::var("NIX_STORE_TEST_PATH").ok())
            .chain(std::fs::read_dir("/nix/store").ok().and_then(|d| {
                d.flatten()
                    .map(|e| e.path().to_string_lossy().into_owned())
                    .find(|p| util::store_root(p).is_some() && plain(p))
            }))
            .find(|p| util::store_root(p).is_some() && plain(p))
    }

    #[test]
    fn store_exposes() {
        let Some(p) = any_store_path() else {
            crate::test_skip("no store path available");
            return;
        };
        let root = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let fd = util::open_fd(&p, libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0).unwrap();
        assert_eq!(store_path_of(fd.as_raw_fd()).as_deref(), Some(p.as_str()));
        let mut closure = std::collections::BTreeSet::new();
        assert!(check_store(fd.as_raw_fd(), &root, &closure).is_err());
        closure.insert(util::store_root(&p).unwrap());
        assert!(check_store(fd.as_raw_fd(), &root, &closure).is_ok());
        let rd = util::open_fd(&p, libc::O_RDONLY | libc::O_CLOEXEC, 0).unwrap();
        assert!(check_store(rd.as_raw_fd(), &root, &closure).is_err());
        let tmp = util::open_fd("/tmp", libc::O_PATH | libc::O_CLOEXEC, 0).unwrap();
        assert!(store_path_of(tmp.as_raw_fd()).is_none());
    }

    fn err<T: std::fmt::Debug>(r: Result<T>) -> String {
        let e = r.unwrap_err();
        assert_eq!(e.code, util::EXIT_USAGE, "{}", e.msg);
        e.msg
    }

    fn uid() -> u32 {
        // SAFETY: getuid has no preconditions.
        unsafe { libc::getuid() }
    }

    fn opath(p: &str) -> OwnedFd {
        util::open_fd(p, libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0).unwrap()
    }

    fn tmpdir(name: &str) -> String {
        let b = std::env::temp_dir().join(format!("flatnix-expose-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&b);
        std::fs::create_dir_all(&b).unwrap();
        b.canonicalize().unwrap().to_str().unwrap().to_string()
    }

    /// Rule 3: the object at D in the caller's root must be the fd's object
    /// (same st_dev and st_ino), not merely something at the same path.
    #[test]
    fn same_object_rule() {
        let base = tmpdir("same");
        let host = format!("{}/host/a", base);
        let fake_root = format!("{}/root", base);
        std::fs::create_dir_all(&host).unwrap();
        std::fs::write(format!("{}/file1", host), b"host").unwrap();
        // the caller's root has another file (same filesystem) at that path
        let mirror = format!("{}{}", fake_root, host);
        std::fs::create_dir_all(&mirror).unwrap();
        std::fs::write(format!("{}/file1", mirror), b"other").unwrap();
        std::fs::create_dir_all(format!("{}/dir", host)).unwrap();
        std::fs::create_dir_all(format!("{}/dir", mirror)).unwrap();
        let root = util::open_fd(&fake_root, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let r = rec("/nonexistent-home", vec![ex(&base, "rw")]);
        let d = format!("{}/file1", host);
        let fd = opath(&d);
        let st_a = util::lstat(&d).unwrap();
        let st_b = util::lstat(&format!("{}/file1", mirror)).unwrap();
        assert_eq!(st_a.st_dev, st_b.st_dev);
        assert_eq!(
            err(check(fd.as_raw_fd(), false, &root, &r, &[], uid())),
            format!("expose {}: a different object in the caller", d)
        );
        assert_eq!(
            err(check(
                opath(&format!("{}/dir", host)).as_raw_fd(),
                true,
                &root,
                &r,
                &[],
                uid()
            )),
            format!("expose {}/dir: a different object in the caller", host)
        );
        // the same object (a hard link) is accepted
        std::fs::remove_file(format!("{}/file1", mirror)).unwrap();
        std::fs::hard_link(&d, format!("{}/file1", mirror)).unwrap();
        assert!(check(fd.as_raw_fd(), false, &root, &r, &[], uid()).is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// check_store's rule 3 against a fake root mirroring a store path
    /// with another object. The fake root is put on the store's filesystem
    /// when a writable directory there is known (the test binary's), so
    /// that st_dev agrees and only st_ino tells the objects apart.
    #[test]
    fn same_object_rule_for_store_paths() {
        let Some(p) = any_store_path() else {
            crate::test_skip("no store path available");
            return;
        };
        let fd = opath(&p);
        let st = sys::fstat(fd.as_raw_fd()).unwrap();
        let near_exe = std::env::current_exe()
            .ok()
            .and_then(|e| {
                e.parent()
                    .map(|d| d.join(format!("flatnix-expose-storesame-{}", std::process::id())))
            })
            .filter(|d| std::fs::create_dir_all(d).is_ok())
            .and_then(|d| d.canonicalize().ok())
            .map(|d| d.to_str().unwrap().to_string());
        let base = match near_exe {
            Some(d) if util::lstat(&d).is_some_and(|s| s.st_dev == st.st_dev) => d,
            other => {
                if let Some(d) = other {
                    let _ = std::fs::remove_dir_all(d);
                }
                crate::test_skip("no writable directory on the store's filesystem; the same-st_dev case");
                tmpdir("storesame")
            }
        };
        let mirror = format!("{}{}", base, p);
        std::fs::create_dir_all(std::path::Path::new(&mirror).parent().unwrap()).unwrap();
        if st.st_mode & libc::S_IFMT == libc::S_IFDIR {
            std::fs::create_dir(&mirror).unwrap();
        } else {
            std::fs::write(&mirror, b"other").unwrap();
        }
        let root = util::open_fd(&base, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let closure: std::collections::BTreeSet<String> = [util::store_root(&p).unwrap()].into();
        let m = err(check_store(fd.as_raw_fd(), &root, &closure));
        assert_eq!(m, format!("expose {}: a different object in the caller", p));
        // not there at all
        std::fs::remove_dir_all(format!("{}/nix", base)).unwrap();
        let m = err(check_store(fd.as_raw_fd(), &root, &closure));
        assert!(
            m.starts_with(&format!("expose {}: not visible in the caller: ", p)),
            "{}",
            m
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Paths with a newline are refused (they would break line-based
    /// consumers such as mountinfo and the debug log).
    #[test]
    fn newline_paths() {
        let base = tmpdir("nl");
        let d = format!("{}/x\ny", base);
        std::fs::create_dir_all(&d).unwrap();
        let root = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let r = rec("/nonexistent-home", vec![ex(&base, "rw")]);
        let fd = opath(&d);
        assert_eq!(
            err(check(fd.as_raw_fd(), false, &root, &r, &[], uid())),
            format!(
                "expose fd {}: path {:?} is not a normalised absolute path",
                fd.as_raw_fd(),
                d
            )
        );
        // check_store: the fd is not a store path at all; the path rule
        // itself refuses a store path with a newline below its root
        let closure: std::collections::BTreeSet<String> =
            ["/nix/store/00000000000000000000000000000000-x".to_string()].into();
        assert_eq!(
            err(check_store(fd.as_raw_fd(), &root, &closure)),
            format!("expose fd {}: not a store path", fd.as_raw_fd())
        );
        let nl = "/nix/store/00000000000000000000000000000000-x/a\nb";
        assert_eq!(
            err(check_store_dest(nl, &closure)),
            format!("expose {:?}: not a normalised absolute path", nl)
        );
        assert!(check_store_dest("/nix/store/00000000000000000000000000000000-x/ab", &closure).is_ok());
        assert_eq!(
            err(check_store_dest(
                "/nix/store/00000000000000000000000000000000-x/../y",
                &closure
            )),
            format!(
                "expose {:?}: not a normalised absolute path",
                "/nix/store/00000000000000000000000000000000-x/../y"
            )
        );
        assert_eq!(
            err(check_store_dest(
                "/nix/store/11111111111111111111111111111111-y/f",
                &closure
            )),
            "expose /nix/store/11111111111111111111111111111111-y/f: store path outside the caller's closure"
        );
        assert_eq!(
            err(check_store_dest("/nix/store/short", &closure)),
            "expose /nix/store/short: not a store path"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// check_store's type rule: only directories and regular files.
    #[test]
    fn store_type_rule() {
        let base = tmpdir("storetype");
        let l = format!("{}/link", base);
        std::os::unix::fs::symlink("/nix/store", &l).unwrap();
        let root = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let fd = opath(&l);
        assert_eq!(
            err(check_store(fd.as_raw_fd(), &root, &Default::default())),
            format!("expose fd {} is not a directory or regular file", fd.as_raw_fd())
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn list_dir_names() {
        let base = tmpdir("list");
        for n in ["b", "a", "x\ny", "c d"] {
            std::fs::create_dir_all(format!("{}/d/{}", base, n)).unwrap();
        }
        let fd = util::open_fd(
            &format!("{}/d", base),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap();
        assert_eq!(list_dir(&fd, 3).unwrap(), ["a", "b", "c d"]);
        assert_eq!(err(list_dir(&fd, 2)), "directory has more than 2 entries");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `--usr-fd`/`--app-fd`: a directory passing `check`, never writable.
    #[test]
    fn tree_fds() {
        let base = tmpdir("tree");
        std::fs::create_dir_all(format!("{}/usr/sub", base)).unwrap();
        std::fs::write(format!("{}/f", base), b"x").unwrap();
        let root = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let r = rec("/nonexistent-home", vec![ex(&base, "rw")]);
        let usr = format!("{}/usr", base);
        let e = check_tree(opath(&usr).as_raw_fd(), "usr-fd", &root, &r, &[], uid()).unwrap();
        assert_eq!(e.dest, usr);
        assert!(!e.writable);
        let f = opath(&format!("{}/f", base));
        assert_eq!(
            err(check_tree(f.as_raw_fd(), "usr-fd", &root, &r, &[], uid())),
            format!("usr-fd fd {} is not a directory", f.as_raw_fd())
        );
        // a check refusal carries the option's name
        let below = vec![format!("{}/sub", usr)];
        assert_eq!(
            err(check_tree(opath(&usr).as_raw_fd(), "app-fd", &root, &r, &below, uid())),
            format!("app-fd: expose {}: the caller has a mount below it ({}/sub)", usr, usr)
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Rule 4: read-write is refused on a read-only mount even where the
    /// record allows it. The read-only mount is made in a forked child's
    /// own user and mount namespace (skipped where that is not possible).
    #[test]
    fn rw_of_a_readonly_mount() {
        let base = tmpdir("romount");
        let d = format!("{}/ro", base);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(format!("{}/f", d), b"x").unwrap();
        let r = rec("/nonexistent-home", vec![ex(&base, "rw")]);
        let want = format!("expose {}/f: read-write of a read-only mount", d);
        let uid = uid();
        // SAFETY: getgid has no preconditions.
        let gid = unsafe { libc::getgid() };
        // SAFETY: the child is single-threaded; it only makes syscalls,
        // allocates (glibc's malloc is fork-safe) and leaves with _exit.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            // SAFETY: plain syscall; keeps no copies of the tests' fds.
            unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) };
            let code = (|| -> i32 {
                // SAFETY: plain syscalls in the child.
                unsafe {
                    if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0 {
                        return 77;
                    }
                }
                for (f, s) in [
                    ("/proc/self/setgroups", "deny".to_string()),
                    ("/proc/self/uid_map", format!("{} {} 1", uid, uid)),
                    ("/proc/self/gid_map", format!("{} {} 1", gid, gid)),
                ] {
                    if std::fs::write(f, s).is_err() {
                        return 77;
                    }
                }
                let c = util::cstr(&d).unwrap();
                // SAFETY: valid C strings; our own mount namespace.
                unsafe {
                    if libc::mount(
                        c.as_ptr(),
                        c.as_ptr(),
                        std::ptr::null(),
                        libc::MS_BIND,
                        std::ptr::null(),
                    ) != 0
                        || libc::mount(
                            std::ptr::null(),
                            c.as_ptr(),
                            std::ptr::null(),
                            libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY,
                            std::ptr::null(),
                        ) != 0
                    {
                        return 77;
                    }
                }
                let Ok(root) = util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0) else {
                    return 2;
                };
                let Ok(fd) = util::open_fd(&format!("{}/f", d), libc::O_PATH | libc::O_CLOEXEC, 0) else {
                    return 3;
                };
                if sys::fd_on_readonly_mount(fd.as_raw_fd()).ok() != Some(true) {
                    return 4;
                }
                // read-only is fine, read-write is not
                if check(fd.as_raw_fd(), false, &root, &r, &[], uid).is_err() {
                    return 5;
                }
                match check(fd.as_raw_fd(), true, &root, &r, &[], uid) {
                    Err(e) if e.msg == want => 0,
                    _ => 6,
                }
            })();
            // SAFETY: leave the forked child without running destructors.
            unsafe { libc::_exit(code) };
        }
        let mut status = 0;
        // SAFETY: our child.
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
        assert!(libc::WIFEXITED(status), "{:#x}", status);
        match libc::WEXITSTATUS(status) {
            0 => {}
            77 => crate::test_skip("no user namespaces here"),
            n => panic!("read-only mount check failed in the child (step {})", n),
        }
        // the same expose on the (writable) host mount is accepted
        let fd = opath(&format!("{}/f", d));
        assert!(check(
            fd.as_raw_fd(),
            true,
            &util::open_fd("/", libc::O_PATH | libc::O_CLOEXEC, 0).unwrap(),
            &r,
            &[],
            uid
        )
        .is_ok());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Escapes are exactly three octal digits; the kernel's escaped bytes
    /// (space, tab, newline, backslash) round-trip.
    #[test]
    fn mountinfo_escapes() {
        let line = |p: &str| format!("1 0 0:1 / {} rw - tmpfs tmpfs rw\n", p);
        assert_eq!(
            parse_mountinfo(line("/a\\040b\\011c\\012d\\134e").as_bytes()).unwrap(),
            ["/a b\tc\nd\\e"]
        );
        for bad in [
            "/a\\+77", "/a\\-77", "/a\\0 7", "/a\\08x", "/a\\9", "/a\\", "/a\\04", "/a\\ab1",
        ] {
            assert_eq!(
                err(parse_mountinfo(line(bad).as_bytes())),
                "caller mountinfo: bad escape",
                "{:?}",
                bad
            );
        }
        // "\\400" does not fit a byte
        assert_eq!(
            err(parse_mountinfo(line("/a\\400").as_bytes())),
            "caller mountinfo: bad escape"
        );
        assert_eq!(err(parse_mountinfo(b"1 2 3\n")), "caller mountinfo: malformed line");
    }
}
