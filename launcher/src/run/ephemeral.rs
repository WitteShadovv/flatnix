// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Ephemeral runs (`flatnix-run --ephemeral`, `apps.<name>.ephemeral`;
//! docs/configuration.md, "Ephemeral runs").
//!
//! The app's data directory `~/.var/app/<appId>` is, for one instance, a
//! fresh directory in the instance's private directory
//! (`$XDG_RUNTIME_DIR/.flatpak/<id>-private/app-data`), bound at the usual
//! path in the sandbox. The host's `~/.var/app/<appId>` is neither created
//! nor shown. The runtime directory must be a tmpfs, so nothing the app
//! writes there reaches a disk. The launcher removes the directory when the
//! instance exits; if the launcher itself is killed, the next launch's
//! instance garbage collection removes it with the rest of the instance
//! directory (instance.rs, `gc`), as soon as nothing holds the instance's
//! lock any more.

use std::os::fd::OwnedFd;

use crate::util::{self, Error, Result};

/// The name of the data directory inside the instance's private directory.
pub const DIR_NAME: &str = "app-data";

/// `TMPFS_MAGIC` (linux/magic.h).
const TMPFS_MAGIC: i64 = 0x0102_1994;

/// Whether `path` is on a tmpfs.
pub fn on_tmpfs(path: &str) -> bool {
    let Ok(c) = util::cstr(path) else { return false };
    // SAFETY: zeroed statfs is a valid out-parameter.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid C string and buffer.
    if unsafe { libc::statfs(c.as_ptr(), &mut st) } != 0 {
        return false;
    }
    st.f_type as i64 == TMPFS_MAGIC
}

/// Create the data directory `<private_dir>/app-data` (0700, must not
/// exist yet) and return its path and an `O_PATH` fd of it. With
/// `require_tmpfs` (every launch; false in tests only) a `private_dir` that
/// is not on a tmpfs is refused.
pub fn create(private_dir: &str, require_tmpfs: bool) -> Result<(String, OwnedFd)> {
    if require_tmpfs && !on_tmpfs(private_dir) {
        return Err(Error::setup(format!(
            "--ephemeral: {} is not on a tmpfs; refusing to keep the app's data on a disk \
             (the user's runtime directory, $XDG_RUNTIME_DIR, must be a tmpfs)",
            private_dir
        )));
    }
    let dir = format!("{}/{}", private_dir, DIR_NAME);
    let c = util::cstr(&dir)?;
    // SAFETY: valid C string.
    if unsafe { libc::mkdir(c.as_ptr(), 0o700) } != 0 {
        return Err(Error::setup(format!("{}: {}", dir, std::io::Error::last_os_error())));
    }
    let fd = util::open_fd(
        &dir,
        libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0,
    )
    .map_err(|e| Error::setup(format!("{}: {}", dir, e)))?;
    Ok((dir, fd))
}

/// Where the data directory `app_id_dir` (`~/.var/app/<appId>`) is mounted
/// in the sandbox: its path with the host's symlinks of `~/.var/app` (or of
/// the home directory) resolved, as the exports key paths.
pub fn sandbox_dest(app_id_dir: &str, home: &str, realpath: &dyn Fn(&str) -> Option<String>) -> String {
    let parent = util::dirname(app_id_dir);
    let base = util::basename(app_id_dir);
    if let Some(r) = realpath(&parent) {
        return util::build_filename(&r, &base);
    }
    let rel = app_id_dir
        .strip_prefix(home)
        .map(|r| r.trim_start_matches('/').to_string())
        .unwrap_or_else(|| app_id_dir.trim_start_matches('/').to_string());
    match realpath(home) {
        Some(h) => util::build_filename(&h, &rel),
        None => app_id_dir.to_string(),
    }
}

/// The ephemeral data directory of one launch.
pub struct Dir {
    /// `~/.var/app/<appId>` as the sandbox sees it (sandbox_dest).
    pub dest: String,
    /// The host directory behind it.
    pub backing: String,
    /// The app's data directory as the launch names it (`~/.var/app/<appId>`).
    pub app_id_dir: String,
}

impl Dir {
    /// The bind destination for `dest` when it lies in the app's data
    /// directory: the host has no `~/.var/app/<appId>` to resolve the
    /// destination's parent in (`add_bind_arg`), so the parent is looked up
    /// in the backing directory instead and must exist there. `None` when
    /// `dest` is elsewhere; `Some(None)` when its parent does not exist.
    pub fn map(&self, dest: &str) -> Option<Option<String>> {
        let rel = dest.strip_prefix(&self.app_id_dir)?;
        if !(rel.is_empty() || rel.starts_with('/')) {
            return None;
        }
        let rel = rel.trim_start_matches('/');
        let parent_rel = util::dirname(&format!("/{}", rel));
        let parent_rel = parent_rel.trim_start_matches('/');
        let parent = util::build_filename(&self.backing, parent_rel);
        // the backing directory is fresh: only the launcher's own
        // directories are in it, no symlink
        if !util::is_dir(&parent) || rel.split('/').any(|c| c == "..") {
            return Some(None);
        }
        Some(Some(util::build_filename(&self.dest, rel)))
    }
}

/// Removes the data directory when dropped, unless disarmed: a launch that
/// fails between creating the directory and starting the sandbox leaves
/// nothing behind. A started launch disarms it and passes the directory
/// to the exit cleanup (supervise.rs).
pub struct Guard(Option<String>);

impl Guard {
    pub fn new(dir: Option<String>) -> Self {
        Guard(dir)
    }

    pub fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(d) = self.0.take() {
            util::remove_tree(&d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> String {
        let d = std::env::temp_dir().join(format!("flatnix-eph-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.to_str().unwrap().to_string()
    }

    /// A launch that fails after the directory was made (a scope that
    /// cannot be created, a Wayland setup error) removes it at once; a
    /// launch that starts hands it to the exit cleanup instead.
    #[test]
    fn a_failed_launch_removes_the_directory() {
        let d = tmp("guard");
        let (dir, _fd) = create(&d, false).unwrap();
        std::fs::write(format!("{}/f", dir), b"x").unwrap();
        drop(Guard::new(Some(dir.clone())));
        assert!(!std::path::Path::new(&dir).exists(), "a failed launch left its data");
        let (dir, _fd) = create(&d, false).unwrap();
        let mut g = Guard::new(Some(dir.clone()));
        g.disarm();
        drop(g);
        assert!(std::path::Path::new(&dir).exists(), "a started launch lost its data");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn create_is_fresh_and_private() {
        let d = tmp("create");
        let (dir, _fd) = create(&d, false).unwrap();
        assert_eq!(dir, format!("{}/app-data", d));
        let st = util::stat(&dir).unwrap();
        assert_eq!(st.st_mode & 0o777, 0o700);
        // never reuses a directory that is already there
        assert!(create(&d, false).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn create_refuses_a_disk() {
        let d = tmp("disk");
        if on_tmpfs(&d) {
            let _ = std::fs::remove_dir_all(&d);
            crate::test_skip("the temporary directory is a tmpfs: nothing to refuse");
            return;
        }
        let e = create(&d, true).err().unwrap();
        assert!(e.msg.contains("not on a tmpfs"), "{}", e.msg);
        assert!(!util::exists(&format!("{}/app-data", d)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sandbox_destination_resolves_symlinks() {
        let rp = |p: &str| -> Option<String> {
            match p {
                "/home/u/.var/app" => Some("/var/home/u/.var/app".into()),
                "/home/u" => Some("/var/home/u".into()),
                _ => None,
            }
        };
        assert_eq!(
            sandbox_dest("/home/u/.var/app/org.example.App", "/home/u", &rp),
            "/var/home/u/.var/app/org.example.App"
        );
        // no ~/.var/app on the host (the ephemeral run creates none)
        let rp2 = |p: &str| -> Option<String> { (p == "/home/u").then(|| "/var/home/u".into()) };
        assert_eq!(
            sandbox_dest("/home/u/.var/app/org.example.App", "/home/u", &rp2),
            "/var/home/u/.var/app/org.example.App"
        );
        let none = |_: &str| -> Option<String> { None };
        assert_eq!(
            sandbox_dest("/home/u/.var/app/org.example.App", "/home/u", &none),
            "/home/u/.var/app/org.example.App"
        );
    }

    #[test]
    fn bind_destinations_in_the_data_directory() {
        let d = tmp("map");
        std::fs::create_dir_all(format!("{}/config", d)).unwrap();
        let e = Dir {
            dest: "/var/home/u/.var/app/a.b".into(),
            backing: d.clone(),
            app_id_dir: "/home/u/.var/app/a.b".into(),
        };
        assert_eq!(
            e.map("/home/u/.var/app/a.b/config/user-dirs.dirs"),
            Some(Some("/var/home/u/.var/app/a.b/config/user-dirs.dirs".into()))
        );
        assert_eq!(
            e.map("/home/u/.var/app/a.b/config"),
            Some(Some("/var/home/u/.var/app/a.b/config".into()))
        );
        // the parent does not exist in the fresh directory
        assert_eq!(e.map("/home/u/.var/app/a.b/config/x/y"), Some(None));
        assert_eq!(e.map("/home/u/.var/app/a.b/../c/x"), Some(None));
        // elsewhere, or another app whose ID starts the same
        assert_eq!(e.map("/home/u/.config/x"), None);
        assert_eq!(e.map("/home/u/.var/app/a.bc/config/x"), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
