// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] The mounts whose place lies in a host directory, compared with what
//! the launcher opened before the app runs (architecture.md 6.3).
//!
//! bwrap mounts by path. It turns the open file of `--bind-fd` back into its
//! path and looks up the place of each mount below the mounts before it. If a
//! place lies in a host directory, a program that can write there can change
//! what bwrap finds at both paths. bwrap compares the two files at the end,
//! but it looks up the place once more for that. What it finds then can be
//! the directory as the mount above shows it.
//!
//! So bwrap waits before it starts the app (`netns::Pending`), and the
//! launcher looks at these places. No other program can change what a mount
//! shows once it is made.
//!
//! Without a source on the host there is nothing to get wrong but the place.
//! Every sandbox that could move a hidden directory has it hidden as well,
//! so masks alone are no reason to wait.

use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

use super::bwrap::{MountArg, MountSrc};
use crate::spawn::sys;
use crate::util;

/// Every sandbox has it.
const INFO: &str = "/.flatpak-info";

/// How long the launcher waits for access to bwrap's child. The kernel can
/// refuse it while bwrap still changes its privileges.
const DENIED: Duration = Duration::from_secs(5);

/// What must be at a place.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shows {
    /// This file or directory of the host (device and inode).
    Host(u64, u64),
    Tmpfs,
    /// A file with content of the launcher.
    Data,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    dest: String,
    shows: Shows,
    ro: bool,
    /// The mount above brings a mount of the same directory along: the
    /// directory has a mount of its own on the host.
    over: bool,
    /// Whether it lies in a host directory. One that does not is here because
    /// it shows the same directory as one that does.
    nested: bool,
}

/// The places to look at before the app runs. Empty: bwrap need not wait.
pub fn of(mounts: &[MountArg]) -> Vec<Place> {
    let mut links: Vec<(String, &str)> = Vec::new();
    // the mounts so far: where, and which host path a bind shows
    let mut shown: Vec<(String, Option<String>)> = Vec::new();
    let mut places: Vec<Place> = Vec::new();
    for m in mounts {
        let dest = inside(m.dest, &links);
        let (shows, path) = match m.src {
            MountSrc::Link(to) => {
                links.push((dest, to));
                continue;
            }
            MountSrc::None if m.opt == "--remount-ro" => {
                if let Some(p) = places.iter_mut().find(|p| p.dest == dest) {
                    p.ro = true;
                }
                continue;
            }
            MountSrc::None => ((m.opt == "--tmpfs").then_some(Shows::Tmpfs), None),
            MountSrc::Data => (Some(Shows::Data), None),
            // no app can change what is there
            MountSrc::Path(p) if util::has_path_prefix(p, "/nix/store") => (None, None),
            // bwrap leaves it out
            MountSrc::Path(p) if m.opt.ends_with("-try") && !util::exists(p) => continue,
            MountSrc::Path(p) => (Some(host(util::stat(p))), util::realpath(p)),
            MountSrc::Fd(fd) => (
                Some(host(util::fstat(fd))),
                util::readlink(&format!("/proc/self/fd/{}", fd)),
            ),
        };
        let above = shown.iter().rev().find(|(d, _)| util::has_path_prefix(&dest, d));
        let over = match above {
            Some((d, Some(path))) => {
                let at = format!("{}/{}", path, dest[d.len()..].trim_start_matches('/'));
                util::is_mount_point(&at) && shows == Some(host(util::stat(&at)))
            }
            _ => false,
        };
        let nested = shown
            .iter()
            .any(|(d, host)| host.is_some() && *d != dest && util::has_path_prefix(&dest, d));
        // this mount covers what is at and below its place
        shown.retain(|(d, _)| !util::has_path_prefix(d, &dest));
        places.retain(|p| !util::has_path_prefix(&p.dest, &dest));
        shown.push((dest.clone(), path));
        places.extend(shows.map(|shows| Place {
            dest,
            shows,
            ro: m.opt.starts_with("--ro-"),
            over,
            nested,
        }));
    }
    let hosts: Vec<Shows> = places
        .iter()
        .filter(|p| p.nested && matches!(p.shows, Shows::Host(..)))
        .map(|p| p.shows.clone())
        .collect();
    places.retain(|p| !hosts.is_empty() && p.nested || hosts.contains(&p.shows));
    places
}

/// What a bind of the file with the status `st` shows. Without one bwrap
/// fails, and nothing else is right either.
fn host(st: Option<libc::stat>) -> Shows {
    st.map_or(Shows::Host(0, 0), |st| Shows::Host(st.st_dev, st.st_ino))
}

/// `path` as the sandbox resolves it through the links the launcher makes.
fn inside(path: &str, links: &[(String, &str)]) -> String {
    let mut path = util::canonicalize_filename(path);
    for _ in 0..40 {
        let Some((at, to)) = links.iter().find(|(at, _)| util::has_path_prefix(&path, at)) else {
            break;
        };
        let dir = if to.starts_with('/') {
            "/".into()
        } else {
            util::dirname(at)
        };
        path = util::canonicalize_filename(&format!("{}/{}{}", dir, to, &path[at.len()..]));
    }
    path
}

/// The ID of the mount whose root is `fd`.
fn mount_of(fd: RawFd) -> Option<u64> {
    // SAFETY: zeroed statx is a valid out-parameter.
    let mut st: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: an open file, an empty path and a valid buffer.
    let r = unsafe { libc::statx(fd, c"".as_ptr(), libc::AT_EMPTY_PATH, libc::STATX_MNT_ID, &mut st) };
    (r == 0 && st.stx_attributes & libc::STATX_ATTR_MOUNT_ROOT as u64 != 0).then_some(st.stx_mnt_id)
}

/// Wait until bwrap has mounted everything for its child `child`, and compare
/// the places. Also `Ok` if bwrap has failed: it says why itself.
pub fn check(child: libc::pid_t, places: &[Place]) -> Result<(), String> {
    if places.is_empty() {
        return Ok(());
    }
    let Some(root) = sandbox_root(child)? else {
        return Ok(());
    };
    // One mount can stand for one place only. The others that show the same
    // directory come first.
    let mut seen = BTreeSet::new();
    for p in places.iter().filter(|p| !p.nested) {
        seen.extend(p.look(&root, child));
    }
    for p in places.iter().filter(|p| p.nested) {
        if !p.look(&root, child).is_some_and(|id| seen.insert(id)) {
            return Err(format!(
                "{} changed while the app was starting. Start the app again",
                p.dest
            ));
        }
    }
    crate::debug(&format!("mounts in host directories compared: {}", places.len()));
    Ok(())
}

impl Place {
    /// The ID of the mount at this place, if it is the right one.
    fn look(&self, root: &OwnedFd, child: libc::pid_t) -> Option<u64> {
        let flags = libc::O_PATH | libc::O_NOFOLLOW;
        let fd = sys::openat2(root.as_raw_fd(), &self.dest, flags, libc::RESOLVE_IN_ROOT).ok()?;
        let id = mount_of(fd.as_raw_fd())?;
        let right = match self.shows {
            Shows::Host(..) => host(util::fstat(fd.as_raw_fd())) == self.shows,
            Shows::Tmpfs => is_tmpfs(fd.as_raw_fd()),
            Shows::Data => true,
        };
        let ro = !self.ro || sys::fd_on_readonly_mount(fd.as_raw_fd()).unwrap_or(false);
        (right && ro && (!self.over || lies_on_another(child, id))).then_some(id)
    }
}

fn is_tmpfs(fd: RawFd) -> bool {
    // SAFETY: zeroed statfs is a valid out-parameter.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: an open file and a valid buffer.
    unsafe { libc::fstatfs(fd, &mut st) == 0 && st.f_type as i64 == libc::TMPFS_MAGIC }
}

/// The root directory of the sandbox, once everything is mounted: bwrap goes
/// there after its last mount. `None` if the process has ended.
fn sandbox_root(child: libc::pid_t) -> Result<Option<OwnedFd>, String> {
    let pidfd = match sys::pidfd_open(child) {
        Ok(fd) => fd,
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => return Ok(None),
        Err(e) => return Err(format!("pidfd_open: {}", e)),
    };
    let path = format!("/proc/{}/root", child);
    let own = host(util::stat("/"));
    let start = Instant::now();
    loop {
        match util::open_fd(&path, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0) {
            Ok(root) => {
                let info = |r: &OwnedFd| sys::openat2(r.as_raw_fd(), INFO, libc::O_PATH, libc::RESOLVE_IN_ROOT).is_ok();
                if host(util::fstat(root.as_raw_fd())) != own && info(&root) {
                    return Ok(Some(root));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && start.elapsed() > DENIED => {
                return Err(format!("{}: {}", path, e));
            }
            Err(_) => {}
        }
        let mut p = libc::pollfd {
            fd: pidfd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // nothing tells when bwrap is ready, so look often
        let wait = (start.elapsed() / 64).clamp(Duration::from_micros(100), Duration::from_millis(10));
        let t = libc::timespec {
            tv_sec: 0,
            tv_nsec: wait.subsec_nanos() as _,
        };
        // SAFETY: one valid pollfd and timespec.
        if unsafe { libc::ppoll(&mut p, 1, &t, std::ptr::null()) } > 0 {
            return Ok(None);
        }
    }
}

/// Whether the mount `id` of `child` is mounted on the root of another one.
fn lies_on_another(child: libc::pid_t, id: u64) -> bool {
    let table = std::fs::read(format!("/proc/{}/mountinfo", child)).unwrap_or_default();
    // its parent and its mount point
    let line = |id: &[u8]| {
        table.split(|b| *b == b'\n').find_map(|l| {
            let f: Vec<&[u8]> = l.split(|b| *b == b' ').take(5).collect();
            (f.len() == 5 && f[0] == id).then(|| (f[1], f[4]))
        })
    };
    let this = line(id.to_string().as_bytes());
    this.is_some_and(|(parent, at)| line(parent).is_some_and(|(_, below)| below == at))
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt;

    use super::super::bwrap::Bwrap;
    use super::super::netns::{attach, Pending};
    use super::*;

    struct Tmp(String);

    impl Tmp {
        /// Directories below a new one.
        fn new(name: &str, dirs: &[&str]) -> Tmp {
            let d = std::env::temp_dir().join(format!("flatnix-places-{}-{}", name, std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            for s in dirs {
                std::fs::create_dir_all(d.join(s)).unwrap();
            }
            Tmp(d.canonicalize().unwrap().to_str().unwrap().to_string())
        }

        fn p(&self, rel: &str) -> String {
            format!("{}/{}", self.0, rel)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    type Args<'a> = &'a dyn Fn(&mut Bwrap);

    fn plan(f: Args) -> Vec<Place> {
        let mut bw = Bwrap::new(false);
        f(&mut bw);
        of(&bw.mount_args())
    }

    #[test]
    fn only_places_in_a_host_directory_are_compared() {
        let t = Tmp::new("plan", &["out/in/sub", "x"]);
        let (out, inner, x) = (t.p("out"), t.p("out/in"), t.p("x"));
        let dests = |f: Args| plan(f).into_iter().map(|p| p.dest).collect::<Vec<_>>();
        let none: [&str; 0] = [];
        // side by side, below a tmpfs, a source that is not there
        let beside = |bw: &mut Bwrap| {
            bw.add(&["--tmpfs", "/t", "--bind", &x, "/t/x", "--bind", &out, "/o"]);
            bw.add(&["--bind-try", "/no/such/dir", "/o/y", "--proc", "/proc"]);
        };
        assert_eq!(dests(&beside), none);
        // what no app can change, and what has no source on the host
        let harmless = |bw: &mut Bwrap| {
            bw.add(&[
                "--bind",
                &out,
                "/o",
                "--ro-bind",
                "/nix/store/x",
                "/o/s",
                "--tmpfs",
                "/o/t",
            ]);
            bw.add_data("d", b"", "/o/d");
        };
        assert_eq!(dests(&harmless), none);
        // then these count as well, and the same directory elsewhere
        let nested = |bw: &mut Bwrap| {
            bw.add(&["--bind", &inner, "/before"]);
            harmless(bw);
            bw.add(&["--bind", &inner, "/o/./in", "--bind", &x, "/x", "--remount-ro", "/o/in"]);
        };
        assert_eq!(dests(&nested), ["/before", "/o/t", "/o/d", "/o/in"]);
        assert_eq!(
            plan(&nested).iter().map(|p| p.ro).collect::<Vec<_>>(),
            [false, false, true, true]
        );
        // through a link of the launcher
        let linked = |bw: &mut Bwrap| {
            bw.add(&["--symlink", "var/home", "/home", "--bind", &out, "/var/home/o"]);
            bw.add(&["--ro-bind", &inner, "/home/o/in"]);
        };
        assert_eq!(dests(&linked), ["/var/home/o/in"]);
        // covered by a later mount
        let covered = |bw: &mut Bwrap| {
            bw.add(&["--bind", &out, "/o", "--bind", &inner, "/o/in", "--tmpfs", "/o"]);
        };
        assert_eq!(dests(&covered), none);
    }

    fn real_bwrap() -> Option<String> {
        let bwrap = std::env::var("FLATNIX_TEST_BWRAP").ok();
        if bwrap.is_none() {
            crate::test_skip("FLATNIX_TEST_BWRAP not set");
        }
        bwrap
    }

    /// Start `bwrap` with the mounts `got` where the launcher asked for
    /// `wanted`: what the app printed, or why it did not start.
    fn start(bwrap: &str, wanted: Vec<Place>, got: Args) -> Result<String, String> {
        let mut bw = Bwrap::new(false);
        bw.add(&[
            "--unshare-user",
            "--unshare-pid",
            "--disable-userns",
            "--die-with-parent",
        ]);
        for d in ["/nix", "/usr", "/bin", "/lib", "/lib64"] {
            bw.add(&["--ro-bind-try", d, d]);
        }
        bw.add(&["--proc", "/proc"]);
        bw.add_data("info", b"", INFO);
        got(&mut bw);
        let mut pending = Pending::new(&mut bw, None).unwrap().expect("bwrap does not wait");
        pending.places = wanted;
        let fin = bw.finish(bwrap, None).unwrap();
        let mut cmd = std::process::Command::new(&fin.argv[0]);
        cmd.args(&fin.argv[1..])
            .args(["--", "/bin/sh", "-c", "echo started"])
            .process_group(0)
            .stdout(std::process::Stdio::piped());
        let fds: Vec<RawFd> = fin.inherit.iter().map(|f| f.as_raw_fd()).collect();
        // SAFETY: fcntl on fds that exist in the child.
        unsafe {
            cmd.pre_exec(move || {
                for fd in &fds {
                    libc::fcntl(*fd, libc::F_SETFD, 0);
                }
                Ok(())
            });
        }
        let child = cmd.spawn().unwrap();
        drop(fin);
        let r = attach(*pending, child.id() as libc::pid_t);
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        if let Err(e) = &r {
            assert_eq!(text, "", "the app ran: {}", e);
        }
        r.map(|_| text)
    }

    #[test]
    fn a_mount_that_is_not_where_it_should_be_ends_the_start() {
        let Some(bwrap) = real_bwrap() else { return };
        let t = Tmp::new("check", &["out/in/sub", "out/mask", "out/other/sub", "x/sub"]);
        std::os::unix::fs::symlink("/x", t.p("out/link")).unwrap();
        let (out, inner, sub, x) = (t.p("out"), t.p("out/in"), t.p("out/in/sub"), t.p("x"));
        let wanted = |bw: &mut Bwrap| {
            bw.add(&["--dir", "/x", "--bind", &out, "/o", "--ro-bind", &inner, "/o/in"]);
            bw.add(&["--tmpfs", "/o/mask"]);
        };
        let run = |got: &[&[&str]]| {
            start(&bwrap, plan(&wanted), &|bw: &mut Bwrap| {
                bw.add(&["--dir", "/x", "--bind", &out, "/o"]);
                got.iter().for_each(|a| bw.add(a));
            })
        };
        let right: &[&str] = &["--ro-bind", &inner, "/o/in"];
        let mask: &[&str] = &["--tmpfs", "/o/mask"];
        assert_eq!(run(&[right, mask]).unwrap(), "started\n");
        let bad: [(&str, &[&[&str]]); 5] = [
            ("/o/in", &[&["--ro-bind", &inner, "/o/other"], mask]),
            ("/o/in", &[&["--ro-bind", &x, "/o/in"], mask]),
            ("/o/in", &[&["--bind", &inner, "/o/in"], mask]),
            ("/o/mask", &[right]),
            ("/o/mask", &[right, &["--proc", "/o/mask"]]),
        ];
        for (place, got) in bad {
            let e = run(got).unwrap_err();
            assert!(e.starts_with(&format!("{} changed", place)), "{:?}: {}", got, e);
            assert!(e.contains("Start the app again"), "{}", e);
        }
        // one mount for two places, seen through a link in the host directory
        let twice = |bw: &mut Bwrap| {
            bw.add(&[
                "--bind",
                &sub,
                "/x/sub",
                "--bind",
                &out,
                "/o",
                "--bind",
                &sub,
                "/o/link/sub",
            ]);
        };
        let once = |bw: &mut Bwrap| {
            bw.add(&[
                "--bind", &sub, "/x/sub", "--bind", &out, "/o", "--bind", &inner, "/o/other",
            ]);
        };
        assert!(start(&bwrap, plan(&twice), &once).is_err());
        // bwrap fails: the launcher leaves the message to it
        let missing: &[&str] = &["--bind", "/no/such/dir", "/z"];
        assert_eq!(run(&[right, mask, missing]).unwrap(), "");
    }

    /// The directory has a mount of its own on the host. The bind above it
    /// shows that one too, so the right directory is there either way.
    #[test]
    fn a_mount_of_the_host_does_not_count_as_the_one_of_bwrap() {
        let Some(bwrap) = real_bwrap() else { return };
        let t = Tmp::new("over", &["out/in"]);
        let (out, inner) = (t.p("out"), t.p("out/in"));
        let one = |bw: &mut Bwrap| bw.add(&["--bind", &out, "/o", "--bind", &inner, "/o/in"]);
        let two = |bw: &mut Bwrap| {
            one(bw);
            bw.add(&["--bind", &inner, "/o/in"]);
        };
        let mut wanted = plan(&one);
        assert!(!wanted[0].over);
        wanted[0].over = true;
        assert!(start(&bwrap, wanted.clone(), &one).is_err());
        assert_eq!(start(&bwrap, wanted, &two).unwrap(), "started\n");
    }
}
