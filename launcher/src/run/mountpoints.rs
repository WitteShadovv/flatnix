// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] The mount points of a sandbox that lie in a writable host directory
//! (docs/cli-sandbox.md 9.4).
//!
//! bwrap needs a file or directory to mount on. Where the sandbox shows a
//! writable directory of the host, such as the private home of a cli entry or
//! an app's `~/.var/app/<appId>`, bwrap creates a missing one on the host. A
//! file gets mode 0444. When the bind is gone from the configuration that
//! empty file is still there, and the tool can neither write it nor, often,
//! read it as its settings. So:
//!
//! * the launcher creates a missing file itself before bwrap does, as an
//!   ordinary file of the user (0600).
//! * it notes what it created in the sandbox's own directory, and removes it
//!   at a later launch that does not need it any more.
//!
//! It removes only what is certain to be its own and unused: the same inode
//! with the change time it had when it was created (writing, renaming or
//! replacing the file changes one of them), empty, and while no other
//! instance of the app runs. On Linux, removing a mount point detaches the
//! mount in every other mount namespace. Below other writable directories,
//! such as the project, nothing is removed: other sandboxes may use them.
//!
//! All of it is best effort. Where the launcher cannot create a file, bwrap
//! still does.

use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use super::bwrap::{MountArg, MountSrc};
use crate::util;

/// Below `$XDG_STATE_HOME`, each 0700. One file per app ID.
const DIR: [&str; 2] = ["flatnix", "mount-points"];

/// The sandbox's own directory on the host, and where its mount points are
/// noted.
pub struct Own<'a> {
    /// `~/.var/cli/<name>` or `~/.var/app/<appId>`.
    pub dir: &'a str,
    pub state_home: &'a str,
    pub app_id: &'a str,
    /// Whether another instance of the app runs. Asked once this launch's
    /// own instance is visible to others, with the notes locked.
    pub others_run: &'a dyn Fn() -> bool,
}

/// A mount point in a writable host directory.
#[derive(Debug, PartialEq, Eq)]
struct Wanted {
    /// The host directory that is mounted above it: its real path, and what
    /// bwrap mounts.
    base: String,
    fd: Option<RawFd>,
    /// Below `base`.
    rel: String,
    dir: bool,
}

/// The mount points of `mounts` that lie in writable host directories.
fn wanted(mounts: &[MountArg]) -> Vec<Wanted> {
    // bwrap makes these links itself, and fails if something is there
    let links: Vec<String> = mounts
        .iter()
        .filter(|m| m.opt == "--symlink")
        .map(|m| util::canonicalize_filename(m.dest))
        .collect();
    /// A mount so far: where, and the writable host directory it shows.
    type Shown = (String, Option<(String, Option<RawFd>)>);
    let mut shown: Vec<Shown> = Vec::new();
    let mut out = Vec::new();
    for m in mounts {
        let dest = util::canonicalize_filename(m.dest);
        if matches!(m.src, MountSrc::Link(_) | MountSrc::Node) || links.iter().any(|l| util::has_path_prefix(&dest, l))
        {
            continue;
        }
        if m.opt == "--remount-ro" {
            if let Some((_, host)) = shown.iter_mut().rev().find(|(d, _)| *d == dest) {
                *host = None;
            }
            continue;
        }
        // (a directory?, its path on the host)
        let (dir, host) = match m.src {
            MountSrc::None | MountSrc::Link(_) | MountSrc::Node => (true, None),
            MountSrc::Data => (false, None),
            MountSrc::Path(p) => match util::stat(p) {
                Some(st) => (util::is_type(&st, libc::S_IFDIR), util::realpath(p).map(|r| (r, None))),
                // an optional bind without its source
                None => continue,
            },
            MountSrc::Fd(fd) => {
                let at = format!("/proc/self/fd/{}", fd);
                match util::stat(&at) {
                    Some(st) => (
                        util::is_type(&st, libc::S_IFDIR),
                        util::readlink(&at).map(|r| (r, Some(fd))),
                    ),
                    None => continue,
                }
            }
        };
        // a later mount covers the earlier ones at and below it
        let above = shown.iter().rev().find(|(d, _)| util::has_path_prefix(&dest, d));
        if let Some((d, Some((base, fd)))) = above {
            if let Some(rel) = super::relative_below(&dest, d) {
                out.push(Wanted {
                    base: base.clone(),
                    fd: *fd,
                    rel: rel.to_string(),
                    dir,
                });
            }
        }
        let writable = dir && !m.opt.starts_with("--ro-");
        shown.push((dest, host.filter(|_| writable)));
    }
    out
}

fn fstatat(dir: RawFd, name: &str) -> Option<libc::stat> {
    let c = util::cstr(name).ok()?;
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid dirfd, C string and buffer.
    let r = unsafe { libc::fstatat(dir, c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
    (r == 0).then_some(st)
}

fn open_dir(path: &str) -> Option<OwnedFd> {
    util::open_fd(
        path,
        libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        0,
    )
    .ok()
}

/// The directory that holds `rel` below `dir`, and its last component. No
/// link is followed.
fn parent_of(dir: RawFd, rel: &str) -> Option<(OwnedFd, &str)> {
    match rel.rsplit_once('/') {
        Some((above, name)) => super::open_beneath(dir, above, true).ok().map(|fd| (fd, name)),
        // SAFETY: the duplicate is owned here alone.
        None => match unsafe { libc::fcntl(dir, libc::F_DUPFD_CLOEXEC, 0) } {
            -1 => None,
            fd => Some((unsafe { OwnedFd::from_raw_fd(fd) }, rel)),
        },
    }
}

/// Create the mount point `rel` below `base` where it is missing. Returns
/// what was created, from the outside in, relative to `base`.
fn create(base: RawFd, rel: &str, dir: bool) -> Vec<String> {
    let mut made = Vec::new();
    let ends = rel.match_indices('/').map(|(i, _)| i).chain([rel.len()]);
    for end in ends {
        let at = &rel[..end];
        // a link on the way, or no permission: left to bwrap
        let Some((parent, name)) = parent_of(base, at) else {
            break;
        };
        let Ok(c) = util::cstr(name) else { break };
        let last = end == rel.len();
        let new = if last && !dir {
            let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            util::openat_fd(parent.as_raw_fd(), name, flags, 0o600).is_ok()
        } else {
            // the modes bwrap uses
            let mode = if last { 0o755 } else { 0o700 };
            // SAFETY: valid dirfd and C string.
            unsafe { libc::mkdirat(parent.as_raw_fd(), c.as_ptr(), mode) == 0 }
        };
        if new {
            made.push(at.to_string());
        }
    }
    made
}

/// Make `rel` below `dir` writable for the user if it is what bwrap leaves:
/// an empty file of mode 0444. (Before flatnix created these files itself.)
fn repair(dir: RawFd, rel: &str) {
    let Some((parent, name)) = parent_of(dir, rel) else {
        return;
    };
    let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    // not a device or a FIFO, before it is opened
    if !fstatat(parent.as_raw_fd(), name).is_some_and(|st| is_left_by_bwrap(&st)) {
        return;
    }
    let Ok(fd) = util::openat_fd(parent.as_raw_fd(), name, flags, 0) else {
        return;
    };
    // SAFETY: zeroed stat is a valid out-parameter, fd is open.
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::fstat(fd.as_raw_fd(), &mut st) == 0 && is_left_by_bwrap(&st) {
            libc::fchmod(fd.as_raw_fd(), 0o600);
        }
    }
}

fn is_left_by_bwrap(st: &libc::stat) -> bool {
    // SAFETY: geteuid cannot fail.
    let uid = unsafe { libc::geteuid() };
    util::is_type(st, libc::S_IFREG)
        && st.st_mode & 0o7777 == 0o444
        && st.st_size == 0
        && st.st_nlink == 1
        && st.st_uid == uid
}

/// A mount point the launcher created, as noted: which file it was.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Note {
    dir: bool,
    ino: u64,
    ctime: (i64, i64),
    /// The own directory it is in.
    own: String,
    rel: String,
}

impl Note {
    fn of(own: &str, fd: RawFd, rel: &str) -> Option<Note> {
        let (parent, name) = parent_of(fd, rel)?;
        let st = fstatat(parent.as_raw_fd(), name)?;
        let dir = util::is_type(&st, libc::S_IFDIR);
        (dir || util::is_type(&st, libc::S_IFREG) && st.st_size == 0).then(|| Note {
            dir,
            ino: st.st_ino,
            ctime: (st.st_ctime, st.st_ctime_nsec),
            own: own.to_string(),
            rel: rel.to_string(),
        })
    }

    /// `<f|d> <inode> <seconds> <nanoseconds> <own directory>\t<path>`.
    fn line(&self) -> String {
        let kind = if self.dir { "d" } else { "f" };
        let (s, ns) = self.ctime;
        format!("{} {} {} {} {}\t{}\n", kind, self.ino, s, ns, self.own, self.rel)
    }

    fn parse(line: &str) -> Option<Note> {
        let (head, rel) = line.split_once('\t')?;
        let mut w = head.splitn(5, ' ');
        let dir = match w.next()? {
            "d" => true,
            "f" => false,
            _ => return None,
        };
        let ino = w.next()?.parse().ok()?;
        let ctime = (w.next()?.parse().ok()?, w.next()?.parse().ok()?);
        Some(Note {
            dir,
            ino,
            ctime,
            own: w.next()?.to_string(),
            rel: rel.to_string(),
        })
    }

    /// Remove it. A directory with something in it stays.
    fn remove(&self, fd: RawFd) -> bool {
        let Some((parent, name)) = parent_of(fd, &self.rel) else {
            return false;
        };
        let Ok(c) = util::cstr(name) else { return false };
        let flags = if self.dir { libc::AT_REMOVEDIR } else { 0 };
        // SAFETY: valid dirfd and C string.
        unsafe { libc::unlinkat(parent.as_raw_fd(), c.as_ptr(), flags) == 0 }
    }
}

/// The notes of an app, locked against its other launches.
struct Notes {
    dir: OwnedFd,
    name: String,
    text: String,
}

impl Notes {
    /// `make`: also when there are none yet.
    fn open(own: &Own, make: bool) -> Option<Notes> {
        if !crate::context::is_valid_app_id(own.app_id) {
            return None;
        }
        if make {
            util::mkdir_p(own.state_home, 0o700).ok()?;
        } else if util::lstat(&format!("{}/{}/{}", own.state_home, DIR.join("/"), own.app_id)).is_none() {
            return None;
        }
        let path = match crate::spawn::record::open_private_dir(own.state_home, &DIR, make) {
            Ok(d) => d,
            Err(e) => {
                crate::debug(&format!("mount points: {}", e.msg));
                return None;
            }
        };
        let dir = util::openat_fd(
            path.as_raw_fd(),
            ".",
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .ok()?;
        // Released with the fd. Others hold it for a moment only. A launch
        // does not hang if one does not let go: it notes and removes nothing.
        let mut tries = 0;
        // SAFETY: valid fd.
        while unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            tries += 1;
            if tries > 100 {
                crate::debug("mount points: the notes are locked");
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let at = format!("/proc/self/fd/{}/{}", dir.as_raw_fd(), own.app_id);
        let text = match util::lstat(&at) {
            Some(st) if util::is_type(&st, libc::S_IFREG) => std::fs::read_to_string(&at).ok()?,
            Some(_) => return None,
            None => String::new(),
        };
        Some(Notes {
            dir,
            name: own.app_id.to_string(),
            text,
        })
    }

    fn write(&self, notes: &[Note]) -> std::io::Result<()> {
        let text: String = notes.iter().map(Note::line).collect();
        if text == self.text {
            return Ok(());
        }
        let at = |n: &str| format!("/proc/self/fd/{}/{}", self.dir.as_raw_fd(), n);
        if text.is_empty() {
            return std::fs::remove_file(at(&self.name));
        }
        // one name for all: the directory is locked
        let tmp = at(".new");
        let _ = std::fs::remove_file(&tmp);
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let fd = util::open_fd(&tmp, flags, 0o600)?;
        util::write_all(fd.as_raw_fd(), text.as_bytes())?;
        std::fs::rename(&tmp, at(&self.name))
    }
}

/// Create the mount points that `mounts` needs in writable host directories,
/// and remove those of earlier launches in the sandbox's own directory that
/// nothing needs any more. The last step before bwrap starts. `own`: None for
/// a throwaway directory. What lies in the runtime directory `rt` is left to
/// bwrap: it goes away with the session, and Flatpak shares it.
pub fn prepare(mounts: &[MountArg], own: Option<&Own>, rt: &str) {
    let wanted: Vec<Wanted> = wanted(mounts)
        .into_iter()
        .filter(|w| !util::has_path_prefix(&w.base, rt))
        .collect();
    let own = own.and_then(|o| Some((o, util::realpath(o.dir)?)));
    // below the own directory: also through another mount of a part of it
    let in_own = |w: &Wanted| {
        let (_, dir) = own.as_ref()?;
        let path = util::build_filename(&w.base, &w.rel);
        super::relative_below(&path, dir).map(str::to_string)
    };
    let mut mine: Vec<(String, bool)> = Vec::new();
    for w in &wanted {
        if let Some(rel) = in_own(w) {
            mine.push((rel, w.dir));
        } else if !w.dir {
            let opened = match w.fd {
                Some(_) => None,
                None => open_dir(&w.base),
            };
            if let Some(fd) = w.fd.or(opened.as_ref().map(|f| f.as_raw_fd())) {
                create(fd, &w.rel, false);
            }
        }
    }
    if let Some((own, dir)) = own {
        if let Some(fd) = open_dir(&dir) {
            in_own_directory(own, &dir, fd.as_raw_fd(), &mine);
        }
    }
}

fn in_own_directory(own: &Own, dir: &str, fd: RawFd, wanted: &[(String, bool)]) {
    let missing = wanted.iter().any(|(rel, _)| {
        parent_of(fd, rel)
            .and_then(|(p, n)| fstatat(p.as_raw_fd(), n))
            .is_none()
    });
    let notes = Notes::open(own, missing);
    // what is still as it was created; the rest is no longer the launcher's
    let (mut kept, mut others): (Vec<Note>, Vec<Note>) = (Vec::new(), Vec::new());
    for n in notes.iter().flat_map(|n| n.text.lines()).filter_map(Note::parse) {
        if n.own != dir {
            // another project's home, unless that is gone
            if util::is_dir(&n.own) {
                others.push(n);
            }
        } else if Note::of(dir, fd, &n.rel).as_ref() == Some(&n) {
            kept.push(n);
        }
    }
    let needed = |n: &Note| {
        wanted.iter().any(|(rel, is_dir)| match *rel == n.rel {
            true => *is_dir == n.dir,
            false => n.dir && util::has_path_prefix(rel, &n.rel),
        })
    };
    if kept.iter().any(|n| !needed(n)) && !(own.others_run)() {
        // from the inside out
        kept.sort_by(|a, b| b.rel.cmp(&a.rel));
        kept.retain(|n| {
            if needed(n) {
                return true;
            }
            let gone = n.remove(fd);
            if gone {
                crate::debug(&format!("removed the unused mount point {}/{}", dir, n.rel));
            }
            // one that has something in it is the tool's from now on
            false
        });
    }
    let mut paths: BTreeSet<String> = kept.into_iter().map(|n| n.rel).collect();
    for (rel, is_dir) in wanted {
        paths.extend(create(fd, rel, *is_dir));
        if !is_dir {
            repair(fd, rel);
        }
    }
    if let Some(notes) = notes {
        // creating or removing something in a directory has changed it
        others.extend(paths.iter().filter_map(|p| Note::of(dir, fd, p)));
        if let Err(e) = notes.write(&others) {
            crate::debug(&format!("mount points of {} are not noted: {}", own.app_id, e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::bwrap::{Bwrap, FdSource};
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    struct Tmp(String);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// `home` (the own directory), `other` (another writable one), a file
    /// `src` and a directory `srcdir` to bind.
    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-mountpoints-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in ["home", "other", "srcdir", "state"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        std::fs::write(d.join("src"), "x").unwrap();
        Tmp(d.canonicalize().unwrap().to_str().unwrap().to_string())
    }

    impl Tmp {
        fn p(&self, rel: &str) -> String {
            format!("{}/{}", self.0, rel)
        }
        fn exists(&self, rel: &str) -> bool {
            util::lstat(&self.p(rel)).is_some()
        }
        fn mode(&self, rel: &str) -> u32 {
            std::fs::symlink_metadata(self.p(rel)).unwrap().mode() & 0o7777
        }
        /// A launch with binds of (source, destination), both below here.
        fn launch(&self, binds: &[(&str, &str)], others: bool) {
            let mut bw = Bwrap::new(false);
            for d in ["home", "other"] {
                bw.add(&["--bind", &self.p(d), &self.p(d)]);
            }
            for (s, d) in binds {
                bw.add(&["--ro-bind", &self.p(s), &self.p(d)]);
            }
            self.prepare(&bw, others);
        }
        fn prepare(&self, bw: &Bwrap, others: bool) {
            let own = Own {
                dir: &self.p("home"),
                state_home: &self.p("state"),
                app_id: "org.flatnix.cli.t",
                others_run: &|| others,
            };
            prepare(&bw.mount_args(), Some(&own), "/nonexistent-rt");
        }
        /// Until a change gives a file another time than `rel` has now (a
        /// file system may count time in steps).
        fn tick(&self, rel: &str) {
            let ctime = |p: String| {
                let md = std::fs::symlink_metadata(p).unwrap();
                (md.ctime(), md.ctime_nsec())
            };
            loop {
                std::fs::write(self.p("tick"), "").unwrap();
                let now = ctime(self.p("tick"));
                std::fs::remove_file(self.p("tick")).unwrap();
                if now > ctime(self.p(rel)) {
                    break;
                }
                std::thread::yield_now();
            }
        }
        fn notes(&self) -> String {
            std::fs::read_to_string(self.p("state/flatnix/mount-points/org.flatnix.cli.t")).unwrap_or_default()
        }
    }

    #[test]
    fn a_file_is_writable_and_goes_with_its_bind() {
        let t = tmp("file");
        t.launch(&[("src", "home/.tool.json"), ("src", "home/a/b/c")], false);
        assert_eq!((t.mode("home/.tool.json"), t.mode("home/a/b/c")), (0o600, 0o600));
        let ino = |p: &str| std::fs::metadata(t.p(p)).unwrap().ino();
        let before = ino("home/.tool.json");
        // still bound: the same file
        t.launch(&[("src", "home/.tool.json")], false);
        assert_eq!(ino("home/.tool.json"), before);
        // the other one went, with the directories made for it
        assert!(!t.exists("home/a"));
        t.launch(&[], false);
        assert!(!t.exists("home/.tool.json"));
        assert_eq!(t.notes(), "");
        assert!(!t.exists("state/flatnix/mount-points/org.flatnix.cli.t"));
    }

    #[test]
    fn directories_go_too() {
        let t = tmp("dir");
        t.launch(&[("srcdir", "home/x/d")], false);
        assert!(t.exists("home/x/d"));
        t.launch(&[], false);
        assert!(!t.exists("home/x"));
        // one that the tool has used since stays, with what is in it
        t.launch(&[("srcdir", "home/x/d"), ("src", "home/x/f")], false);
        t.tick("home/x");
        std::fs::write(t.p("home/x/own"), "").unwrap();
        t.launch(&[], false);
        assert!(t.exists("home/x/own") && !t.exists("home/x/d"));
        // from a file to a directory at the same place
        t.launch(&[("src", "home/y")], false);
        t.launch(&[("srcdir", "home/y")], false);
        assert!(util::is_dir(&t.p("home/y")));
    }

    #[test]
    fn nothing_of_the_user_is_removed() {
        type Change<'a> = &'a dyn Fn(&str);
        let cases: [(&str, Change); 5] = [
            ("content", &|p| std::fs::write(p, "data").unwrap()),
            // written and emptied again
            ("emptied", &|p| {
                std::fs::write(p, "data").unwrap();
                std::fs::write(p, "").unwrap();
            }),
            ("a file of its own", &|p| {
                std::fs::write(format!("{}.new", p), "").unwrap();
                std::fs::rename(format!("{}.new", p), p).unwrap();
            }),
            ("another mode", &|p| {
                std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o400)).unwrap()
            }),
            ("a link", &|p| {
                std::fs::remove_file(p).unwrap();
                symlink("/etc/hostname", p).unwrap();
            }),
        ];
        for (what, change) in cases {
            let t = tmp("user");
            t.launch(&[("src", "home/f")], false);
            t.tick("home/f");
            change(&t.p("home/f"));
            t.launch(&[], false);
            assert!(t.exists("home/f"), "{}", what);
            assert_eq!(t.notes(), "", "{}", what);
        }
        // there before the bind, empty or not
        let t = tmp("before");
        std::fs::write(t.p("home/empty"), "").unwrap();
        std::fs::create_dir(t.p("home/dir")).unwrap();
        t.launch(&[("src", "home/empty"), ("srcdir", "home/dir")], false);
        t.launch(&[], false);
        assert!(t.exists("home/empty") && t.exists("home/dir"));
    }

    #[test]
    fn a_running_sandbox_keeps_its_mount_points() {
        let t = tmp("running");
        t.launch(&[("src", "home/f"), ("srcdir", "home/d")], false);
        t.launch(&[("src", "home/g")], true);
        assert!(t.exists("home/f") && t.exists("home/d") && t.exists("home/g"));
        // and the next launch without it removes them
        t.launch(&[("src", "home/g")], false);
        assert!(!t.exists("home/f") && !t.exists("home/d") && t.exists("home/g"));
    }

    #[test]
    fn other_directories_are_only_kept_usable() {
        let t = tmp("other");
        t.launch(&[("src", "other/f")], false);
        assert_eq!(t.mode("other/f"), 0o600);
        assert_eq!(t.notes(), "");
        t.launch(&[], false);
        assert!(t.exists("other/f"));
        // a directory in one is bwrap's
        t.launch(&[("srcdir", "other/d")], false);
        assert!(!t.exists("other/d"));
    }

    #[test]
    fn what_bwrap_left_before_becomes_writable() {
        let t = tmp("old");
        let put = |rel: &str, body: &str, mode: u32| {
            std::fs::write(t.p(rel), body).unwrap();
            std::fs::set_permissions(t.p(rel), std::fs::Permissions::from_mode(mode)).unwrap();
        };
        put("home/old", "", 0o444);
        put("home/full", "x", 0o444);
        put("home/unbound", "", 0o444);
        t.launch(&[("src", "home/old"), ("src", "home/full")], false);
        assert_eq!(
            (t.mode("home/old"), t.mode("home/full"), t.mode("home/unbound")),
            (0o600, 0o444, 0o444)
        );
        // who made it is not certain, so it stays
        t.launch(&[], false);
        assert!(t.exists("home/old"));
    }

    #[test]
    fn only_in_what_the_sandbox_can_write() {
        let t = tmp("where");
        std::fs::create_dir(t.p("home/ro")).unwrap();
        symlink(t.p("other"), t.p("home/link")).unwrap();
        let mut bw = Bwrap::new(false);
        let home = util::open_fd(&t.p("home"), libc::O_PATH | libc::O_CLOEXEC, 0).unwrap();
        bw.add_fd_arg("--bind-fd", "home", FdSource::Owned(home), Some("/h"));
        // read-only, covered by a tmpfs, a link bwrap makes, a link in the
        // directory, and a source that is not there
        bw.add(&[
            "--ro-bind",
            &t.p("home/ro"),
            "/h/ro",
            "--ro-bind",
            &t.p("src"),
            "/h/ro/f",
        ]);
        bw.add(&["--tmpfs", "/h/tmp", "--ro-bind", &t.p("src"), "/h/tmp/f"]);
        bw.add(&["--symlink", "/x", "/h/made", "--ro-bind", &t.p("src"), "/h/made/f"]);
        bw.add(&["--ro-bind", &t.p("src"), "/h/link/f"]);
        bw.add(&["--ro-bind-try", &t.p("missing"), "/h/missing"]);
        bw.add(&["--setenv", "--bind", "x", "--perms", "0700"]);
        // and one through the fd
        bw.add_data("data", b"x", "/h/./data");
        t.prepare(&bw, false);
        assert_eq!(std::fs::read_dir(t.p("other")).unwrap().count(), 0);
        let mut names: Vec<String> = std::fs::read_dir(t.p("home"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["data", "link", "ro", "tmp"]);
        assert_eq!(std::fs::read_dir(t.p("home/ro")).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(t.p("home/tmp")).unwrap().count(), 0);
    }

    #[test]
    fn notes_are_read_as_written() {
        let n = Note {
            dir: true,
            ino: 7,
            ctime: (1, 2),
            own: "/home/u/.var/cli/a b".into(),
            rel: "x y\tz".into(),
        };
        assert_eq!(Note::parse(n.line().trim_end_matches('\n')), Some(n));
        for bad in ["", "f 1 2 3\tx", "x 1 2 3 /a\tb", "f 1 2 3 /a"] {
            assert_eq!(Note::parse(bad), None, "{:?}", bad);
        }
    }
}
