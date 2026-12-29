// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Whom a symbolic link on a granted path can be trusted to come from
//! (docs/security-tradeoffs/06-host-exposure.md 6.11).
//!
//! A link on a granted path is shared with its target. The user decides what
//! an app sees, so the link must be the user's; but it carries no record of
//! its author, and one that an app made looks the same (both belong to the
//! user). What is known is where the sandbox can write, so a link is
//! followed only when this launch cannot have made it: no directory on the way to it is both writable in the
//! sandbox and changeable by this user.

use std::ffi::CString;

use crate::util;

/// One mount of /proc/self/mountinfo: device, root in that filesystem, and
/// mount point.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mount {
    dev: String,
    root: String,
    point: String,
}

/// Where a directory is, whichever mount shows it: a bind mount (an
/// impermanence setup's, say) gives one directory two paths.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    dev: String,
    path: String,
}

pub fn unescape(f: &str) -> String {
    let b = f.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let oct = (b[i] == b'\\')
            .then(|| b.get(i + 1..i + 4))
            .flatten()
            .filter(|o| o.iter().all(|c| (b'0'..=b'7').contains(c)))
            .and_then(|o| std::str::from_utf8(o).ok())
            .and_then(|o| u8::from_str_radix(o, 8).ok());
        match oct {
            Some(c) => {
                out.push(c);
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_mounts(data: &str) -> Vec<Mount> {
    data.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(' ').take(5).collect();
            (f.len() == 5).then(|| Mount {
                dev: f[2].to_string(),
                root: unescape(f[3]),
                point: unescape(f[4]),
            })
        })
        .collect()
}

/// What is below `dir` in `path`, without the leading `/`.
fn below<'a>(path: &'a str, dir: &str) -> &'a str {
    path[dir.trim_end_matches('/').len()..].trim_start_matches('/')
}

/// /tmp and /var/tmp are exported as themselves where they are links
/// (`never_export_as_symlink`): the path without such a link.
pub fn real_tmp(path: &str) -> String {
    for t in ["/var/tmp", "/tmp"] {
        if util::has_path_prefix(path, t) {
            if let Some(r) = util::readlink(t).and_then(|_| util::realpath(t)) {
                return util::build_filename(&r, below(path, t));
            }
        }
    }
    path.to_string()
}

/// Whether this user could add an entry to `dir`, now or after a chmod.
fn changeable(dir: &str) -> bool {
    let Some(st) = util::stat(dir) else { return true };
    let Ok(c) = CString::new(dir) else { return true };
    // SAFETY: geteuid has no preconditions; c is a valid C string.
    st.st_uid == unsafe { libc::geteuid() }
        || unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::W_OK, libc::AT_EACCESS) } == 0
}

/// Whether `path` is, or is below, one of the directories `ids` (device and
/// inode).
fn below_any(path: &str, ids: &[(u64, u64)]) -> bool {
    let mut dir = path.to_string();
    loop {
        if util::stat(&dir).is_some_and(|s| ids.contains(&(s.st_dev, s.st_ino))) {
            return true;
        }
        if dir == "/" {
            return false;
        }
        dir = util::dirname(&dir);
    }
}

/// The host directories a sandbox can write.
#[derive(Debug, Default)]
pub struct Writable {
    mounts: Vec<Mount>,
    /// Real paths of directories or files writable with everything below.
    dirs: Vec<String>,
    /// Their device and inode: a directory that ignores case (casefold) has
    /// more names than the one it was added by.
    ids: Vec<(u64, u64)>,
    /// The same as places (and those of the mounts below them).
    places: Vec<Place>,
    /// Directories whose subdirectories each belong to one sandbox (the
    /// apps' data): below them some app can write, in them none can. A
    /// writable grant of a parent does not reach in: they are masked.
    per_app: Vec<String>,
    per_app_places: Vec<Place>,
}

impl Writable {
    /// Read the mount table, once.
    pub fn mounts(&mut self) {
        if self.mounts.is_empty() {
            match std::fs::read("/proc/self/mountinfo") {
                Ok(d) => self.mounts = parse_mounts(&String::from_utf8_lossy(&d)),
                Err(e) => crate::debug(&format!("/proc/self/mountinfo: {}", e)),
            }
        }
    }

    fn place(&self, path: &str) -> Option<Place> {
        // the longest mount point, and of two mounts there the later one
        let m = self
            .mounts
            .iter()
            .filter(|m| util::has_path_prefix(path, &m.point))
            .max_by_key(|m| m.point.trim_end_matches('/').len())?;
        Some(Place {
            dev: m.dev.clone(),
            path: util::build_filename(&m.root, below(path, &m.point)),
        })
    }

    /// Where `dir` is, and what the mounts below it show.
    fn places_of(&self, dir: &str) -> Vec<Place> {
        let below = self
            .mounts
            .iter()
            .filter(|m| m.point != dir && util::has_path_prefix(&m.point, dir))
            .map(|m| Place {
                dev: m.dev.clone(),
                path: m.root.clone(),
            });
        self.place(dir).into_iter().chain(below).collect()
    }

    /// Whether the real path `path` is, or is below, the directory `dir`
    /// or a mount below it, by whatever path.
    pub fn within(&self, path: &str, dir: &str) -> bool {
        if util::has_path_prefix(path, dir) {
            return true;
        }
        if let Some(id) = util::stat(dir).map(|s| (s.st_dev, s.st_ino)) {
            if below_any(path, &[id]) {
                return true;
            }
        }
        self.place(path).is_some_and(|at| {
            self.places_of(dir)
                .iter()
                .any(|p| p.dev == at.dev && util::has_path_prefix(&at.path, &p.path))
        })
    }

    /// Whether `path` shows the directory `dir`, or a part of it that is
    /// mounted there, below another path than `dir`: a mask on `dir` does
    /// not cover it.
    pub fn shows_elsewhere(&self, path: &str, dir: &str) -> bool {
        if util::has_path_prefix(dir, path) {
            return false;
        }
        self.within(dir, path)
            || self.place(path).is_some_and(|at| {
                self.places_of(dir)
                    .iter()
                    .any(|p| p.dev == at.dev && util::has_path_prefix(&p.path, &at.path))
            })
    }

    #[cfg(test)]
    pub fn set_mounts(&mut self, mountinfo: &str) {
        self.mounts = parse_mounts(mountinfo);
    }

    /// Add the writable real path `real`; false if it was already covered.
    pub fn add(&mut self, real: &str) -> bool {
        self.mounts();
        let real = real_tmp(real);
        if self.dirs.contains(&real) {
            return false;
        }
        self.places.extend(self.places_of(&real));
        self.ids.extend(util::stat(&real).map(|s| (s.st_dev, s.st_ino)));
        self.dirs.push(real);
        true
    }

    pub fn add_per_app(&mut self, dir: &str) {
        self.mounts();
        for d in util::realpath(dir)
            .into_iter()
            .chain([util::canonicalize_filename(dir)])
        {
            if !self.per_app.contains(&d) {
                self.per_app_places.extend(self.place(&d));
                self.per_app.push(d);
            }
        }
    }

    /// Whether the sandbox can write at `path` (a real path).
    pub fn covers(&self, path: &str) -> bool {
        let path = real_tmp(path);
        if let Some(p) = self.per_app.iter().find(|p| util::has_path_prefix(&path, p)) {
            return path != *p
                || self
                    .dirs
                    .iter()
                    .any(|d| util::has_path_prefix(d, p) && util::has_path_prefix(&path, d));
        }
        if self.dirs.iter().any(|d| util::has_path_prefix(&path, d)) || below_any(&path, &self.ids) {
            return true;
        }
        let Some(at) = self.place(&path) else { return false };
        if self
            .per_app_places
            .iter()
            .any(|p| p.dev == at.dev && p.path != at.path && util::has_path_prefix(&at.path, &p.path))
        {
            return true;
        }
        self.places
            .iter()
            .any(|w| w.dev == at.dev && util::has_path_prefix(&at.path, &w.path))
    }

    /// Whether the sandbox may have created or replaced what is at `path`
    /// (a link met while resolving, so its directory is a real path), or
    /// moved a directory with another such entry into its place.
    pub fn may_have_made(&self, path: &str) -> bool {
        if util::store_root(path).is_some() {
            return false;
        }
        let mut dir = util::dirname(path);
        loop {
            if self.covers(&dir) && changeable(&dir) {
                return true;
            }
            // nothing above a masked directory can move it (it is pinned)
            if dir == "/" || self.per_app.contains(&dir) {
                return false;
            }
            dir = util::dirname(&dir);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(mountinfo: &str) -> Writable {
        Writable {
            mounts: parse_mounts(mountinfo),
            ..Default::default()
        }
    }

    const TABLE: &str = "\
22 1 0:20 / / rw - btrfs /dev/a rw
23 22 0:20 /@home /home rw - btrfs /dev/a rw
24 22 0:30 / /persist rw - ext4 /dev/b rw
25 23 0:30 /u/.vmgrant /home/u/.vmgrant rw - ext4 /dev/b rw
26 23 0:40 / /home/u/D/my\\040disk rw - ext4 /dev/c rw
27 22 0:40 / /mnt/c rw - ext4 /dev/c rw
";

    #[test]
    fn directories_by_any_path() {
        let a = w(TABLE);
        // /home/u/.vmgrant is /persist/u/.vmgrant, D/my disk is /mnt/c
        assert!(a.within("/persist/u/.vmgrant/x", "/home/u/.vmgrant"));
        assert!(a.within("/persist/u/.vmgrant/x", "/home/u"));
        assert!(a.within("/mnt/c/x", "/home/u/D"));
        assert!(!a.within("/persist/u", "/home/u/.vmgrant"));
        assert!(!a.within("/persist/v", "/home/u"));
        assert!(a.shows_elsewhere("/persist/u", "/home/u/.vmgrant"));
        assert!(a.shows_elsewhere("/persist", "/home/u"));
        assert!(!a.shows_elsewhere("/home", "/home/u/.vmgrant"));
        assert!(!a.shows_elsewhere("/persist/v", "/home/u/.vmgrant"));
    }

    #[test]
    fn one_directory_at_two_mounts() {
        let mut a = w(TABLE);
        assert!(a.add("/home/u/.vmgrant"));
        assert!(!a.add("/home/u/.vmgrant"));
        assert!(a.covers("/home/u/.vmgrant/x"));
        assert!(a.covers("/persist/u/.vmgrant/x"), "the bind mount's source");
        assert!(!a.covers("/persist/u"));
        assert!(!a.covers("/home/u"));
        // the other way round: a parent of the source is writable
        let mut b = w(TABLE);
        b.add("/persist/u");
        assert!(b.covers("/home/u/.vmgrant"));
        assert!(!b.covers("/home/u/D"));
        // a filesystem mounted below a writable directory, and elsewhere
        let mut c = w(TABLE);
        c.add("/home/u/D");
        assert!(c.covers("/home/u/D/my disk/x"));
        assert!(c.covers("/mnt/c/x"));
        assert!(!c.covers("/persist"));
        // one device, two subvolumes
        assert!(!c.covers("/D"));
    }

    #[test]
    fn below_the_per_app_directories() {
        let mut a = w(TABLE);
        a.per_app.push("/home/u/.var/app".into());
        assert!(a.covers("/home/u/.var/app/org.x/config"));
        assert!(!a.covers("/home/u/.var/app"));
        // masked below a writable home, so still not writable
        a.add("/home/u");
        assert!(!a.covers("/home/u/.var/app"));
        // unless it is granted itself
        a.add("/home/u/.var/app");
        assert!(a.covers("/home/u/.var/app"));
    }

    #[test]
    fn one_directory_by_two_names() {
        // a hard link of a directory cannot be made: a path of /proc stands
        // for the second name that casefold gives
        let d = std::env::temp_dir().join(format!("flatnix-linktrust-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let real = d.canonicalize().unwrap();
        let mut a = Writable::default();
        a.add(real.to_str().unwrap());
        let other = format!("/proc/self/root{}", real.display());
        assert!(a.covers(&format!("{}/sub/new", other)));
        assert!(!a.covers("/proc/self"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn links_in_system_directories_are_not_the_apps() {
        // SAFETY: no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            crate::test_skip("root can change every directory");
            return;
        }
        let mut a = w(TABLE);
        a.add("/");
        assert!(!a.may_have_made("/home"), "/home -> /var/home with a host grant");
        assert!(a.may_have_made(&format!("{}/x", std::env::temp_dir().display())));
        assert!(!a.may_have_made("/nix/store/0123456789abcdfghijklmnpqrsvwxyz-x/link"));
    }
}
