// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] `/etc/resolv.conf` without flatpak-session-helper (architecture.md
//! 6.3 B). A bind of the file itself stays on the inode it had at launch,
//! so an app would keep the old name servers once a network manager
//! renames a new file over it. As the helper does, the sandbox gets a
//! directory with a copy instead, which the supervising launcher updates.
//! It stops following a file whose directory is removed and made again.

use std::ffi::OsStr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;

use crate::util;

pub const RESOLV_CONF: &str = "/etc/resolv.conf";
/// The copy's directory, below the instance's private directory.
pub const DIR_NAME: &str = "monitor";

/// Keeps `<dir>/resolv.conf` a copy of `src`.
pub struct Monitor {
    src: String,
    dir: String,
    inotify: OwnedFd,
}

impl Monitor {
    /// Creates `dir` with the first copy. A missing `src`, or a link to a
    /// missing file, is no error: the copy appears with the file. The file's
    /// directory has to exist already, a new one is not noticed.
    pub fn new(src: &str, dir: &str) -> std::io::Result<Monitor> {
        std::fs::create_dir(dir)?;
        // SAFETY: plain syscall; the fd is checked and owned here.
        let inotify = unsafe {
            let fd = libc::inotify_init1(libc::IN_CLOEXEC);
            if fd < 0 {
                return Err(std::io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(fd)
        };
        let m = Monitor {
            src: src.into(),
            dir: dir.into(),
            inotify,
        };
        m.watch()?;
        m.copy()?;
        Ok(m)
    }

    /// Updates the copy until the launcher exits. Called after the fork,
    /// with the supervisor's signals blocked.
    pub fn start(self) {
        let spawned = std::thread::Builder::new().name("monitor".into()).spawn(move || {
            // watched before the copy: a change after it is an event
            while let Ok(names) = self.watch() {
                if let Err(e) = self.copy() {
                    crate::debug(&format!("not updating the sandbox's {}: {}", self.src, e));
                }
                if !self.wait(&names) {
                    break;
                }
            }
        });
        if let Err(e) = spawned {
            crate::warn(&format!("not following changes of {}: {}", RESOLV_CONF, e));
        }
    }

    /// The file and, while it is a link, what it leads to: the real
    /// directory and the name of each (systemd-resolved and others make it
    /// a link). The last file need not exist. A network manager may remove it
    /// and create it again.
    fn chain(&self) -> Vec<(String, String)> {
        let mut chain = Vec::new();
        let mut path = self.src.clone();
        // the kernel follows at most 40 links
        while chain.len() <= 40 {
            let Some(dir) = util::realpath(&util::dirname(&path)) else {
                break;
            };
            let name = util::basename(&path);
            let target = util::readlink(&util::build_filename(&dir, &name));
            chain.push((dir.clone(), name));
            match target {
                Some(t) if t.starts_with('/') => path = t,
                Some(t) => path = util::build_filename(&dir, &t),
                None => break,
            }
        }
        chain
    }

    /// Watch the directories of the chain and return its names. Watching a
    /// directory again changes nothing.
    fn watch(&self) -> std::io::Result<Vec<String>> {
        let mask = libc::IN_CLOSE_WRITE | libc::IN_MOVED_TO | libc::IN_CREATE | libc::IN_DELETE | libc::IN_ONLYDIR;
        let chain = self.chain();
        for (i, (dir, _)) in chain.iter().enumerate() {
            let c = std::ffi::CString::new(dir.as_str())?;
            // SAFETY: our fd and a valid C string.
            if unsafe { libc::inotify_add_watch(self.inotify.as_raw_fd(), c.as_ptr(), mask) } < 0 && i == 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(chain.into_iter().map(|(_, name)| name).collect())
    }

    /// Copy the file if it differs, by rename: a reader never sees half a
    /// file.
    fn copy(&self) -> std::io::Result<()> {
        let dest = format!("{}/resolv.conf", self.dir);
        let new = match std::fs::read(&self.src) {
            Ok(b) => b,
            // between two files of a manager that removes the old one first
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if std::fs::read(&dest).is_ok_and(|old| old == new) {
            return Ok(());
        }
        let tmp = format!("{}/.resolv.conf.tmp", self.dir);
        std::fs::write(&tmp, &new)?;
        std::fs::rename(&tmp, &dest)
    }

    /// Wait until something happened to a file with one of the names in a
    /// watched directory. False when the watch cannot be read any more.
    fn wait(&self, names: &[String]) -> bool {
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: valid buffer, our fd.
            let n = unsafe { libc::read(self.inotify.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 && util::errno() == libc::EINTR {
                continue;
            }
            if n <= 0 {
                return false;
            }
            if events(&buf[..n as usize]).any(|e| e.map_or(true, |e| names.iter().any(|n| OsStr::new(n) == e))) {
                return true;
            }
        }
    }
}

/// The file names in a buffer of `struct inotify_event`s; None for an event
/// without one (a queue overflow, a watch that ended).
fn events(buf: &[u8]) -> impl Iterator<Item = Option<&OsStr>> {
    const HEAD: usize = std::mem::size_of::<libc::inotify_event>();
    let mut rest = buf;
    std::iter::from_fn(move || {
        let len = u32::from_ne_bytes(rest.get(HEAD - 4..HEAD)?.try_into().ok()?) as usize;
        let name = rest.get(HEAD..HEAD + len)?;
        rest = &rest[HEAD + len..];
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        Some((!name.is_empty()).then(|| OsStr::from_bytes(name)))
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn wait_for(p: &str, want: &str) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::fs::read_to_string(p).ok().as_deref() != Some(want) {
            assert!(std::time::Instant::now() < end, "{} is not {:?}", p, want);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// The copy follows the file: replaced by rename, written in place,
    /// removed and created again, and behind a link into another directory.
    #[test]
    fn copy_follows_the_file() {
        let d = std::env::temp_dir().join(format!("flatnix-monitor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for s in ["etc", "run"] {
            std::fs::create_dir_all(d.join(s)).unwrap();
        }
        let p = |r: &str| d.join(r).to_str().unwrap().to_string();
        std::fs::write(p("etc/resolv.conf"), "one").unwrap();
        let m = Monitor::new(&p("etc/resolv.conf"), &p("mon")).unwrap();
        let copy = p("mon/resolv.conf");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "one");
        m.start();
        std::fs::write(p("etc/new"), "two").unwrap();
        std::fs::rename(p("etc/new"), p("etc/resolv.conf")).unwrap();
        wait_for(&copy, "two");
        std::fs::write(p("etc/resolv.conf"), "three").unwrap();
        wait_for(&copy, "three");
        std::fs::remove_file(p("etc/resolv.conf")).unwrap();
        std::fs::write(p("run/stub.conf"), "four").unwrap();
        std::os::unix::fs::symlink("../run/stub.conf", p("etc/resolv.conf")).unwrap();
        wait_for(&copy, "four");
        std::fs::write(p("run/new"), "five").unwrap();
        std::fs::rename(p("run/new"), p("run/stub.conf")).unwrap();
        wait_for(&copy, "five");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Without the file the directory is empty and the copy comes later.
    #[test]
    fn a_missing_file_is_picked_up() {
        let d = std::env::temp_dir().join(format!("flatnix-monitor-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("etc")).unwrap();
        let p = |r: &str| d.join(r).to_str().unwrap().to_string();
        let m = Monitor::new(&p("etc/resolv.conf"), &p("mon")).unwrap();
        assert!(!Path::new(&p("mon/resolv.conf")).exists());
        m.start();
        std::fs::write(p("etc/resolv.conf"), "x").unwrap();
        wait_for(&p("mon/resolv.conf"), "x");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The link stays and the file behind it comes and goes, under a name
    /// of its own: missing at first, then removed and created again.
    #[test]
    fn a_link_to_a_missing_file_is_followed() {
        let d = std::env::temp_dir().join(format!("flatnix-monitor-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for s in ["etc", "run"] {
            std::fs::create_dir_all(d.join(s)).unwrap();
        }
        let p = |r: &str| d.join(r).to_str().unwrap().to_string();
        // two links, one relative and one absolute
        std::os::unix::fs::symlink("../run/link.conf", p("etc/resolv.conf")).unwrap();
        std::os::unix::fs::symlink(p("run/stub.conf"), p("run/link.conf")).unwrap();
        let m = Monitor::new(&p("etc/resolv.conf"), &p("mon")).unwrap();
        let copy = p("mon/resolv.conf");
        assert!(!Path::new(&copy).exists());
        m.start();
        std::fs::write(p("run/stub.conf"), "one").unwrap();
        wait_for(&copy, "one");
        std::fs::remove_file(p("run/stub.conf")).unwrap();
        // time for the monitor to see that the file is gone
        std::thread::sleep(std::time::Duration::from_millis(100));
        std::fs::write(p("run/stub.conf"), "two").unwrap();
        wait_for(&copy, "two");
        let _ = std::fs::remove_dir_all(&d);
    }
}
