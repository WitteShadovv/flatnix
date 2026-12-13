// SPDX-License-Identifier: GPL-3.0-or-later
//
// Expose fds (`--bind-fd`, `--ro-bind-fd`; docs/spawn.md 5.7). An expose
// makes an object the caller can already reach visible in the sub-instance
// at the same path. The fd comes from the caller (or from flatpak-portal's
// lookup of a caller-supplied path), so every property is checked here:
//
//   1. O_PATH, and a directory or regular file (no symlink, socket, FIFO,
//      device);
//   2. its path D (readlink of the fd) is absolute and normalised;
//   3. D resolves in the caller's root (RESOLVE_IN_ROOT, no links) to the
//      same (st_dev, st_ino);
//   4. read-write only below an export the caller has read-write, or below
//      the caller's own ~/.var/app/<appId>;
//   5. D is not a reserved destination.
//
// Accepted fds are mounted object-based (bwrap --bind-fd/--ro-bind-fd of the
// verified fd) at D.

use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use super::record::Record;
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

/// Rule 4: may `d` be exposed read-write for this caller?
pub fn rw_allowed(d: &str, rec: &Record) -> bool {
    let own = format!("{}/.var/app/{}", rec.home.trim_end_matches('/'), rec.app_id);
    if util::has_path_prefix(d, &own) {
        return true;
    }
    rec.exports
        .iter()
        .any(|e| e.mode == "rw" && util::has_path_prefix(d, &e.path))
}

/// Check one expose fd against the caller (root fd of its sandbox and its
/// record). `fd` is the number the portal passed; we keep a CLOEXEC dup.
pub fn check(fd: RawFd, writable: bool, caller_root: &OwnedFd, rec: &Record, uid: u32) -> Result<Exposed> {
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
    if writable && !rw_allowed(&d, rec) {
        return Err(refuse(format!(
            "expose {}: read-write outside the caller's read-write exports",
            d
        )));
    }
    let dup = sys::dup_cloexec(fd).map_err(|e| refuse(e.to_string()))?;
    Ok(Exposed {
        fd: dup,
        dest: d,
        writable,
    })
}

/// `--usr-fd`/`--app-fd` of a relaunch (docs/spawn.md 5.3, 5.7): rules 1-3
/// and 5 of `check`, with a directory required; always mounted read-only.
/// Returns the verified fd and the caller-side path.
pub fn check_tree(fd: RawFd, what: &str, caller_root: &OwnedFd, rec: &Record, uid: u32) -> Result<Exposed> {
    let st = sys::fstat(fd).map_err(|e| refuse(format!("{} fd {}: {}", what, fd, e)))?;
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(refuse(format!("{} fd {} is not a directory", what, fd)));
    }
    let e = check(fd, false, caller_root, rec, uid).map_err(|e| refuse(format!("{}: {}", what, e.msg)))?;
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
        let e = check(f.as_raw_fd(), false, &root, &r, uid).unwrap();
        assert_eq!(e.dest, format!("{}/file", base));
        assert!(check(
            o(&format!("{}/dir", base), libc::O_PATH).as_raw_fd(),
            false,
            &root,
            &r,
            uid
        )
        .is_ok());
        // not O_PATH
        assert!(check(
            o(&format!("{}/file", base), libc::O_RDONLY).as_raw_fd(),
            false,
            &root,
            &r,
            uid
        )
        .is_err());
        // a symlink itself (O_PATH|O_NOFOLLOW)
        let l = o(&format!("{}/link", base), libc::O_PATH | libc::O_NOFOLLOW);
        assert!(check(l.as_raw_fd(), false, &root, &r, uid).is_err());
        // a FIFO
        let fifo = util::cstr(&format!("{}/fifo", base)).unwrap();
        // SAFETY: valid path.
        unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) };
        assert!(check(
            o(&format!("{}/fifo", base), libc::O_PATH).as_raw_fd(),
            false,
            &root,
            &r,
            uid
        )
        .is_err());
        // rw without an rw export
        assert!(check(f.as_raw_fd(), true, &root, &r, uid).is_err());
        let r_rw = rec(
            "/nonexistent-home",
            vec![Export {
                path: base.clone(),
                mode: "rw".into(),
            }],
        );
        assert!(check(f.as_raw_fd(), true, &root, &r_rw, uid).is_ok());
        // not visible in a narrower caller root
        let narrow = o(&format!("{}/dir", base), libc::O_PATH | libc::O_DIRECTORY);
        assert!(check(f.as_raw_fd(), false, &narrow, &r, uid).is_err());
        // reserved: /etc, /proc
        assert!(check(o("/etc", libc::O_PATH).as_raw_fd(), false, &root, &r, uid).is_err());
        assert!(check(o("/proc/self", libc::O_PATH).as_raw_fd(), false, &root, &r, uid).is_err());
        // a deleted file has a "(deleted)" path that is not visible
        let gone = format!("{}/gone", base);
        std::fs::write(&gone, b"x").unwrap();
        let g = o(&gone, libc::O_PATH);
        std::fs::remove_file(&gone).unwrap();
        assert!(check(g.as_raw_fd(), false, &root, &r, uid).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
