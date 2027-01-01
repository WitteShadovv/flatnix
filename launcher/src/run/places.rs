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
//! So bwrap waits before it starts the app (gate.rs), and the launcher looks
//! at these places. No other program can change what a mount shows once it is
//! made. Two things make the look complete:
//!
//! * bwrap makes no mount that a later one covers (`settle`), so none of them
//!   is out of sight.
//! * Each of these mounts gets an empty mount of its own right below it, the
//!   layer. A bind can bring mounts of the host along, also two that lie on
//!   each other. A layer is told from those by what no app can change
//!   (`Host`).
//!
//! So a mount with a layer is one of bwrap. Each counts for one place only,
//! and bwrap makes one for each place. If all places are right, none of the
//! binds shows a directory of the host elsewhere. A program that renames
//! directories during the look can only make it fail.
//!
//! Without a source on the host there is nothing to get wrong but the place.
//! Every sandbox that could move a hidden directory has it hidden as well,
//! so masks alone are no reason to wait.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::Path;

use super::bwrap::{Bwrap, MountArg, MountSrc};
use super::linktrust::unescape;
use crate::spawn::sys;
use crate::util;

/// A place to look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    dest: String,
    /// The file or directory of the host that is there (device and inode).
    /// `None`: something that bwrap makes.
    shows: Option<(u64, u64)>,
    ro: bool,
}

/// Leave out the mounts that a later one covers, and say which of the others
/// the launcher has to look at before the app runs. Empty: bwrap need not
/// wait.
pub fn settle(bw: &mut Bwrap) -> Vec<Place> {
    // a mount that is left out may be what makes the target of a link
    for (i, dest) in resolved(&bw.mount_args()).0 {
        bw.set(i, dest);
    }
    bw.replace(covered(&bw.mount_args(), bw.dry));
    let mut places: Vec<Place> = Vec::new();
    // where a layer goes: the index of the argument, the place, a directory?
    let mut layers: Vec<(usize, String, bool)> = Vec::new();
    let mut hosts: HashSet<&Path> = HashSet::new();
    for m in bw.mount_args() {
        let (shows, dir) = match m.src {
            MountSrc::None if m.opt == "--remount-ro" => {
                if let Some(p) = places.iter_mut().find(|p| p.dest == m.dest) {
                    p.ro = true;
                }
                continue;
            }
            MountSrc::Link(_) | MountSrc::Node => continue,
            // no app can change what is there, but a link in it can lead to a
            // host directory
            MountSrc::Path(p) if util::has_path_prefix(p, "/nix/store") => {
                hosts.insert(Path::new(m.dest));
                continue;
            }
            MountSrc::None => (None, true),
            MountSrc::Data => (None, false),
            MountSrc::Path(p) => of_host(util::stat(p)),
            MountSrc::Fd(fd) => of_host(util::fstat(fd)),
        };
        let nested = Path::new(m.dest).ancestors().skip(1).any(|a| hosts.contains(a));
        // bwrap does not compare the source of a `--dev-bind`
        let unseen = m.opt.starts_with("--dev-bind") && matches!(m.src, MountSrc::Fd(_));
        if nested || unseen {
            places.push(Place {
                dest: m.dest.to_string(),
                shows,
                ro: m.opt.starts_with("--ro-"),
            });
            layers.push((m.at.start, m.dest.to_string(), dir));
        }
        if shows.is_some() {
            hosts.insert(Path::new(m.dest));
        }
    }
    if places.iter().all(|p| p.shows.is_none()) {
        return Vec::new();
    }
    for (to, dest, dir) in layers.into_iter().rev() {
        let from = bw.len();
        if dir {
            bw.add(&["--tmpfs", &dest]);
        } else {
            // bwrap cannot mount on what it makes of `--ro-bind-data`
            bw.add(&["--ro-bind", "/dev/null", &dest]);
        }
        bw.move_back(from, to);
    }
    places
}

/// What a bind with a source of this status shows, and whether that is a
/// directory. bwrap fails without a status, and says why.
fn of_host(st: Option<libc::stat>) -> (Option<(u64, u64)>, bool) {
    let dir = st.map_or(true, |st| util::is_type(&st, libc::S_IFDIR));
    (Some(id(st)), dir)
}

/// The arguments of what a later mount covers. That mount comes in the place
/// of the first one, which makes the directories above it: after a
/// `--remount-ro` bwrap could not make them any more.
fn covered(mounts: &[MountArg], dry: bool) -> Vec<(Range<usize>, Option<Range<usize>>)> {
    let mut covers: HashMap<&Path, usize> = HashMap::new();
    // where a mount goes, what is left out, and what else is at its place
    let mut first: HashMap<usize, usize> = HashMap::new();
    let mut cut: BTreeMap<usize, Option<usize>> = BTreeMap::new();
    let mut nodes = Vec::new();
    for (i, m) in mounts.iter().enumerate().rev() {
        let dest = Path::new(m.dest);
        let made = !matches!(m.src, MountSrc::Link(_) | MountSrc::Node);
        // bwrap leaves it out if it is still missing then
        let missing = is_missing(m);
        let makes = !missing && m.opt != "--remount-ro";
        // the next one of those that cover it
        let by = dest.ancestors().skip(!made as usize).filter_map(|a| covers.get(a));
        if let Some(by) = by.min() {
            cut.insert(i, None);
            if makes {
                first.insert(*by, i);
            }
        } else if missing && !dry {
            cut.insert(i, None);
        } else if made && makes {
            covers.insert(dest, i);
        } else if let Some(by) = covers.get(dest) {
            nodes.push((i, *by));
        }
    }
    // the file below a mount stays if it makes the place: the app would see it
    // without the mount
    cut.extend(
        nodes
            .iter()
            .filter(|(i, by)| first.get(by) < Some(i) && first.contains_key(by))
            .map(|(i, _)| (*i, None)),
    );
    cut.extend(first.iter().map(|(by, i)| (*i, Some(*by))));
    let at = |i: usize| mounts[i].at.clone();
    cut.into_iter().map(|(i, by)| (at(i), by.map(at))).collect()
}

fn is_missing(m: &MountArg) -> bool {
    m.opt.ends_with("-try") && matches!(m.src, MountSrc::Path(p) if !util::exists(p))
}

fn id(st: Option<libc::stat>) -> (u64, u64) {
    st.map_or((0, 0), |st| (st.st_dev, st.st_ino))
}

/// The links that the launcher makes: where one is, and where it leads.
type Links<'a> = Vec<(String, &'a str)>;

/// `path` as the sandbox with these mounts resolves it, but for its last part.
pub(super) fn resolve(mounts: &[MountArg], path: &str) -> String {
    let (dir, name) = (util::dirname(path), util::basename(path));
    util::canonicalize_filename(&format!("{}/{}", inside(&dir, &resolved(mounts).1), name))
}

/// The destinations of `mounts` as the sandbox resolves them through the
/// links the launcher makes, with the index of the argument, and these links.
/// Not the last part of the path: bwrap refuses to mount on a link.
fn resolved<'a>(mounts: &[MountArg<'a>]) -> (Vec<(usize, String)>, Links<'a>) {
    let mut links = Links::new();
    let mut out = Vec::new();
    for m in mounts {
        let dest = util::canonicalize_filename(m.dest);
        let (dir, name) = (util::dirname(&dest), util::basename(&dest));
        let dest = util::canonicalize_filename(&format!("{}/{}", inside(&dir, &links), name));
        match m.src {
            MountSrc::Link(to) => links.push((dest.clone(), to)),
            MountSrc::Node => {}
            _ if is_missing(m) || m.opt == "--remount-ro" => {}
            // this mount covers the links below it
            _ => links.retain(|(at, _)| !util::has_path_prefix(at, &dest)),
        }
        out.push((m.at.end - 1, dest));
    }
    (out, links)
}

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

/// The mount table of the process `pid`.
pub fn table(pid: &str) -> Result<Vec<u8>, String> {
    let path = format!("/proc/{}/mountinfo", pid);
    std::fs::read(&path).map_err(|e| format!("{}: {}", path, e))
}

/// Compare the places below `root`, the root directory of the sandbox of
/// bwrap's child `child`, once bwrap has mounted everything. `before` is the
/// launcher's mount table from before bwrap started.
pub fn check(child: libc::pid_t, root: &OwnedFd, places: &[Place], before: &[u8]) -> Result<(), String> {
    if places.is_empty() {
        return Ok(());
    }
    let (theirs, now) = (table(&child.to_string())?, table("self")?);
    let null =
        util::open_fd("/dev/null", libc::O_PATH | libc::O_CLOEXEC, 0).map_err(|e| format!("/dev/null: {}", e))?;
    let null = mount_of(null.as_raw_fd()).map_or(0, |(id, _)| id);
    let (theirs, before, now) = (mounts(&theirs), mounts(before), mounts(&now));
    let host = Host::new([&before, &now], null);
    // one mount can stand for one place only
    let mut seen = BTreeSet::new();
    for p in places {
        let id = p.look(root);
        if id.is_some_and(|id| host.made_by_bwrap(&theirs, id) && seen.insert(id)) {
            continue;
        }
        return Err(match id.and_then(|id| host.in_the_way(&theirs, id)) {
            Some(at) => format!(
                "{} is in another shared directory and cannot be checked, because something is mounted on a mount \
                 of /dev/null at {}. Unmount that, or remove the grant or bind for {}",
                p.dest, at, p.dest
            ),
            None => format!("{} changed while the app was starting. Start the app again", p.dest),
        });
    }
    crate::debug(&format!("mounts in host directories compared: {}", places.len()));
    Ok(())
}

/// A line of `/proc/<pid>/mountinfo`.
struct Mount<'a> {
    parent: &'a [u8],
    device: &'a [u8],
    root: &'a [u8],
    at: &'a [u8],
}

/// The lines of `/proc/<pid>/mountinfo` by their mount ID.
type Mounts<'a> = BTreeMap<&'a [u8], Mount<'a>>;

fn mounts(table: &[u8]) -> Mounts<'_> {
    let line = |l| {
        let mut f = <[u8]>::split(l, |b| *b == b' ');
        let id = f.next()?;
        let m = Mount {
            parent: f.next()?,
            device: f.next()?,
            root: f.next()?,
            at: f.next()?,
        };
        Some((id, m))
    };
    table.split(|b| *b == b'\n').filter_map(line).collect()
}

fn by_id<'t, 'a>(all: &'t Mounts<'a>, id: u64) -> Option<&'t Mount<'a>> {
    all.get(id.to_string().as_bytes())
}

/// The mount right below the mount `id`, at the same place.
fn below<'t, 'a>(all: &'t Mounts<'a>, id: u64) -> Option<&'t Mount<'a>> {
    let m = by_id(all, id)?;
    all.get(m.parent).filter(|l| l.at == m.at)
}

/// What tells a layer from the mounts of the host. The name of a directory
/// does not: an app can rename it.
///
/// * The layer of a directory is a tmpfs of its own, so the host has nothing
///   with its device. A mount of the host has the device of the host, whatever
///   it shows.
/// * The layer of a file shows `/dev/null`, which no app can rename. It counts
///   only if the host has no mount on a `/dev/null` anywhere.
struct Host<'a> {
    devices: BTreeSet<&'a [u8]>,
    /// The device of `/dev/null`, and its name there.
    null: Option<(&'a [u8], String)>,
    /// Where the host has a mount on a `/dev/null`, before the start and now.
    on_null: [Option<&'a [u8]>; 2],
}

impl<'a> Host<'a> {
    /// From the launcher's mounts before the start and now: a mount can have
    /// gone away or come since then, and be in the sandbox. `null` is the ID of
    /// the mount that shows `/dev/null` now.
    fn new(tables: [&Mounts<'a>; 2], null: u64) -> Host<'a> {
        let devices = tables.iter().flat_map(|t| t.values().map(|m| m.device)).collect();
        let null = by_id(tables[1], null).and_then(|m| {
            // it can be a mount itself, as in a container
            let name = "/dev/null".strip_prefix(std::str::from_utf8(m.at).ok()?)?;
            let root = std::str::from_utf8(m.root).ok()?;
            Some((m.device, util::canonicalize_filename(&format!("{}/{}", root, name))))
        });
        let mut host = Host {
            devices,
            null,
            on_null: [None; 2],
        };
        host.on_null = tables.map(|t| {
            let mut all = t.values();
            all.find(|m| t.get(m.parent).is_some_and(|l| host.is_null(l)))
                .map(|m| m.at)
        });
        host
    }

    fn is_null(&self, m: &Mount) -> bool {
        let null = self.null.as_ref();
        null.is_some_and(|(device, name)| m.device == *device && m.root == name.as_bytes())
    }

    /// Whether the mount `id` of the sandbox lies right on a layer. The places
    /// in the table are paths, so an app that renames a directory between two
    /// lines can make them differ or agree. The device decides: what lies in a
    /// tmpfs of bwrap is a mount of bwrap too.
    fn made_by_bwrap(&self, theirs: &Mounts, id: u64) -> bool {
        let null = |l| self.is_null(l) && self.on_null == [None; 2];
        below(theirs, id).is_some_and(|l| !self.devices.contains(l.device) || null(l))
    }

    /// The mount of the host that keeps the file at the mount `id` from being
    /// told apart. It is still there, so another start would end the same way.
    fn in_the_way(&self, theirs: &Mounts, id: u64) -> Option<String> {
        let at = self.on_null[1].filter(|_| below(theirs, id).is_some_and(|l| self.is_null(l)))?;
        Some(util::one_line(&unescape(&String::from_utf8_lossy(at))))
    }
}

impl Place {
    /// The ID of the mount at this place, if it shows the right thing.
    fn look(&self, root: &OwnedFd) -> Option<u64> {
        let flags = libc::O_PATH | libc::O_NOFOLLOW;
        let fd = sys::openat2(root.as_raw_fd(), &self.dest, flags, libc::RESOLVE_IN_ROOT).ok()?;
        let right = self.shows.map_or(true, |s| s == id(util::fstat(fd.as_raw_fd())));
        let ro = !self.ro || sys::fd_on_readonly_mount(fd.as_raw_fd()).unwrap_or(false);
        // a directory in a mount is not enough: the mount would show more than it
        mount_of(fd.as_raw_fd()).and_then(|(id, whole)| (whole && right && ro).then_some(id))
    }
}

/// The ID of the mount of `fd`, and whether `fd` is all that it shows.
fn mount_of(fd: RawFd) -> Option<(u64, bool)> {
    // SAFETY: zeroed statx is a valid out-parameter.
    let mut st: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: an open file, an empty path and a valid buffer.
    let r = unsafe { libc::statx(fd, c"".as_ptr(), libc::AT_EMPTY_PATH, libc::STATX_MNT_ID, &mut st) };
    (r == 0).then_some((
        st.stx_mnt_id,
        st.stx_attributes & libc::STATX_ATTR_MOUNT_ROOT as u64 != 0,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::gate::tests_support::{real_bwrap, start};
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
    type Change<'a> = &'a dyn Fn(&mut Vec<String>);

    /// The places, and what bwrap gets for `add`.
    fn plan(add: Args) -> (Vec<Place>, Vec<String>) {
        let mut bw = Bwrap::new(false);
        add(&mut bw);
        let places = settle(&mut bw);
        (places, bw.render_dry())
    }

    #[test]
    fn only_places_in_a_host_directory_are_compared() {
        let t = Tmp::new("plan", &["out/in/sub", "x"]);
        std::fs::write(t.p("out/file"), "").unwrap();
        let (out, inner, x, file) = (t.p("out"), t.p("out/in"), t.p("x"), t.p("out/file"));
        // and whether it is read-only
        let dests = |add: Args| {
            let p = plan(add).0.into_iter();
            p.map(|p| (p.dest, p.ro)).collect::<Vec<_>>()
        };
        let at = |d: &str, ro| (d.to_string(), ro);
        // side by side, below a tmpfs, a source that is not there
        let beside = |bw: &mut Bwrap| {
            bw.add(&["--tmpfs", "/t", "--bind", &x, "/t/x", "--bind", &out, "/o"]);
            bw.add(&["--bind-try", "/no/such/dir", "/o/y", "--proc", "/proc"]);
        };
        assert_eq!(dests(&beside), []);
        // what no app can change, and what has no source on the host
        let harmless = |bw: &mut Bwrap| {
            bw.add(&["--bind", &out, "/o", "--ro-bind", "/nix/store/x", "/o/s"]);
            bw.add(&["--tmpfs", "/o/t"]);
            bw.add_data("d", b"", "/o/d");
        };
        assert_eq!(dests(&harmless), []);
        // then these count as well
        let nested = |bw: &mut Bwrap| {
            harmless(bw);
            bw.add(&["--bind", &inner, "/o/./in", "--bind", &x, "/x", "--remount-ro", "/o/in"]);
            bw.add(&["--perms", "0700", "--ro-bind", &file, "/o/file"]);
        };
        assert_eq!(
            dests(&nested),
            [
                at("/o/t", false),
                at("/o/d", true),
                at("/o/in", true),
                at("/o/file", true)
            ]
        );
        // each of them gets a layer below it
        let args = plan(&nested).1.join(" ");
        for layer in [
            format!("--tmpfs /o/in --bind {} /o/in", inner),
            format!("--ro-bind /dev/null /o/file --perms 0700 --ro-bind {} /o/file", file),
            "--tmpfs /o/t --tmpfs /o/t --ro-bind /dev/null /o/d --ro-bind-data {fd:d} /o/d".into(),
        ] {
            assert!(args.contains(&layer), "{} in {}", layer, args);
        }
        // through a link of the launcher
        let linked = |bw: &mut Bwrap| {
            bw.add(&["--symlink", "var/home", "/home", "--bind", &out, "/var/home/o"]);
            bw.add(&["--ro-bind", &inner, "/home/o/in"]);
        };
        assert_eq!(dests(&linked), [at("/var/home/o/in", true)]);
        // also when the directory with the link is read-only by then
        let ro = |bw: &mut Bwrap| {
            bw.add(&["--bind", &out, "/o", "--tmpfs", "/t", "--symlink", "/o", "/t/l"]);
            bw.add(&["--remount-ro", "/t", "--ro-bind", &inner, "/t/l/in"]);
        };
        assert_eq!(dests(&ro), [at("/o/in", true)]);
        // through a link in the store, as Home Manager can make one
        let store = |bw: &mut Bwrap| {
            bw.add(&["--bind", &out, "/o", "--symlink", "/nix/store/x/o", "/h"]);
            bw.add(&["--ro-bind", "/nix/store/x", "/nix/store/x", "--bind", &inner, "/h/in"]);
        };
        assert_eq!(dests(&store), [at("/nix/store/x/o/in", false)]);
        // bwrap does not compare the source of this one itself
        let dev = |bw: &mut Bwrap| {
            let fd = std::fs::File::open(&x).unwrap();
            bw.add(&["--dev-bind", "/dev", "/dev"]);
            bw.add_opened_path("--dev-bind", &x, fd.into(), "/x");
        };
        assert_eq!(dests(&dev), [at("/x", false)]);
    }

    #[test]
    fn bwrap_does_not_mount_what_a_later_mount_covers() {
        let t = Tmp::new("covered", &["out/in", "x"]);
        let (out, inner, x) = (t.p("out"), t.p("out/in"), t.p("x"));
        let args = |add: Args| {
            let (places, args) = plan(add);
            let args: Vec<_> = args.iter().map(|a| a.replace(&t.0, "T")).collect();
            (places.len(), args.join(" "))
        };
        let same = |bw: &mut Bwrap| {
            bw.add(&["--bind", &out, "/o", "--perms", "0700", "--tmpfs", "/o/in"]);
            bw.add(&["--symlink", "a", "/o/in/l", "--dir", "/o/in/d", "--remount-ro", "/o/in"]);
            bw.add(&["--dir", "/o/in", "--bind", &inner, "/o/in", "--setenv", "A", "b"]);
        };
        let kept = "--bind T/out /o --tmpfs /o/in --bind T/out/in /o/in --setenv A b";
        assert_eq!(args(&same), (1, kept.into()));
        let above = |bw: &mut Bwrap| {
            bw.add(&["--symlink", "o", "/l", "--bind", &out, "/l/a"]);
            bw.add(&["--bind", &inner, "/l/a/in"]);
            // this one is not made
            bw.add(&["--bind-try", "/no/such/dir", "/"]);
            bw.add(&["--ro-bind", &x, "/o"]);
        };
        assert_eq!(args(&above), (0, "--symlink o /l --ro-bind T/x /o".into()));
        // a link that is covered leads nowhere
        let link = |bw: &mut Bwrap| {
            bw.add(&["--symlink", "/x", "/a/l", "--tmpfs", "/a", "--bind", &out, "/a/l"]);
            bw.add(&["--bind", &inner, "/a/l/in"]);
        };
        assert_eq!(plan(&link).0[0].dest, "/a/l/in");
        // what is left out made the target of the link, or is the link
        let target = |bw: &mut Bwrap| {
            bw.add(&["--bind", &inner, "/o/in", "--symlink", "o", "/l"]);
            bw.add(&["--bind", &x, "/l/in", "--dir", "/l/d"]);
        };
        assert_eq!(args(&target), (0, "--bind T/x /o/in --symlink o /l --dir /o/d".into()));
        let link = |bw: &mut Bwrap| {
            bw.add(&["--symlink", "/o", "/a/l", "--bind", &x, "/a/l/in", "--tmpfs", "/a"]);
        };
        assert_eq!(args(&link), (0, "--tmpfs /a --bind T/x /o/in".into()));
        // bwrap sees that this one is on a link, and refuses it
        let on_link = |bw: &mut Bwrap| bw.add(&["--dir", "/o", "--symlink", "o", "/l", "--bind", &x, "/l"]);
        assert_eq!(args(&on_link), (0, "--dir /o --symlink o /l --bind T/x /l".into()));
    }

    /// Every order of a few mounts gives the same files with `settle` as
    /// without it. (As the Qt settings: a file, its directory read-only, and
    /// another file in its place.)
    #[test]
    fn an_app_sees_the_same_without_the_covered_mounts() {
        // skip-ok: real_bwrap reports the skip
        let Some(bwrap) = real_bwrap() else { return };
        let t = Tmp::new("orders", &["one/d", "two"]);
        for f in ["one/f", "one/d/f", "two/f"] {
            std::fs::write(t.p(f), f).unwrap();
        }
        let (one, two, file) = (t.p("one"), t.p("two"), t.p("two/f"));
        let ops: [&[&str]; 8] = [
            &["--ro-bind", &one, "/t"],
            &["--tmpfs", "/t/d"],
            &["--perms", "0700", "--ro-bind", &two, "/t/d"],
            &["--dir", "/t/d"],
            &["--remount-ro", "/t"],
            &["--remount-ro", "/t/d"],
            &["--ro-bind", &file, "/t/d/f"],
            &["--ro-bind", &t.p("one/d/f"), "/t/d/f"],
        ];
        let see = "for f in /t /t/* /t/*/*; do l=; w=ro; [ -w $f ] && w=rw; [ -f $f ] && read -r l < $f; \
                   echo $f $w $l; done";
        let run = |bw: &Bwrap| {
            let mut cmd = std::process::Command::new(&bwrap);
            cmd.args(["--unshare-user", "--ro-bind", "/nix", "/nix"]);
            for d in ["/usr", "/bin", "/lib", "/lib64"] {
                cmd.args(["--ro-bind-try", d, d]);
            }
            let o = cmd
                .args(bw.render_dry())
                .args(["--", "/bin/sh", "-c", see])
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&o.stderr).into_owned();
            if o.status.success() {
                Ok(String::from_utf8(o.stdout).unwrap())
            } else {
                Err(err)
            }
        };
        let mut compared = 0;
        for n in 0..ops.len().pow(4) {
            let order: Vec<_> = (0..4).map(|i| ops[n / ops.len().pow(i) % ops.len()]).collect();
            let build = || {
                let mut bw = Bwrap::new(false);
                bw.add(&["--tmpfs", "/t"]);
                order.iter().for_each(|op| bw.add(op));
                bw
            };
            let (before, mut after) = (build(), build());
            let ro = order.iter().any(|op| op[0] == "--remount-ro");
            if !ro || covered(&before.mount_args(), false).is_empty() {
                continue;
            }
            settle(&mut after);
            // bwrap may refuse the order itself
            if let Ok(seen) = run(&before) {
                assert_eq!(
                    run(&after).as_ref(),
                    Ok(&seen),
                    "{:?} as {:?}",
                    order,
                    after.render_dry()
                );
                compared += 1;
            }
        }
        assert!(compared > 100, "{}", compared);
    }

    #[test]
    fn a_mount_that_is_not_where_it_should_be_ends_the_start() {
        // skip-ok: real_bwrap reports the skip
        let Some(bwrap) = real_bwrap() else { return };
        let t = Tmp::new("check", &["out/in/sub", "out/mask", "out/other/sub", "x/sub"]);
        for f in ["out/file", "out/data", "out/empty"] {
            std::fs::write(t.p(f), "").unwrap();
        }
        std::os::unix::fs::symlink("other", t.p("out/last")).unwrap();
        std::os::unix::fs::symlink("/x", t.p("out/link")).unwrap();
        let (out, inner, sub, x) = (t.p("out"), t.p("out/in"), t.p("out/in/sub"), t.p("x"));
        let add = |bw: &mut Bwrap| {
            bw.add(&["--bind", &sub, "/x/sub", "--bind", &out, "/o"]);
            bw.add(&["--ro-bind", &inner, "/o/in", "--tmpfs", "/o/mask"]);
            bw.add(&["--ro-bind", &t.p("out/file"), "/o/file"]);
            bw.add_data("data", b"", "/o/data");
        };
        let run = |change: Change| start(&bwrap, None, &add, change, "echo started");
        assert_eq!(run(&|_| {}).unwrap(), "started\n");
        // the argument `n` after the mount number `nth` with the destination
        // `dest`, where 0 is the layer
        let set = |dest: &'static str, nth: usize, n: usize, to: &str| {
            let to = to.to_string();
            move |args: &mut Vec<String>| {
                let mut at = 0..args.len();
                let opt = |a: &str| a.starts_with("--tmpfs") || a.starts_with("--ro-bind");
                let i = at
                    .by_ref()
                    .filter(|i| opt(&args[*i]) && args[*i + 1..].iter().take(2).any(|a| a == dest));
                let i = i.collect::<Vec<_>>()[nth];
                args[i + n] = to.clone();
            }
        };
        let bad: [(&str, Change); 11] = [
            // another place, for a mount or its layer
            ("/o/in", &set("/o/in", 0, 1, "/o/other")),
            ("/o/in", &set("/o/in", 1, 2, "/o/other")),
            ("/o/mask", &set("/o/mask", 0, 1, "/o/other")),
            ("/o/mask", &set("/o/mask", 1, 1, "/o/other")),
            ("/o/file", &set("/o/file", 0, 2, "/o/empty")),
            ("/o/file", &set("/o/file", 1, 2, "/o/empty")),
            ("/o/data", &set("/o/data", 0, 2, "/o/empty")),
            ("/o/data", &set("/o/data", 1, 2, "/o/empty")),
            // another directory or file, or not read-only
            ("/o/in", &set("/o/in", 1, 1, &x)),
            ("/o/file", &set("/o/file", 1, 1, &t.p("out/empty"))),
            ("/o/in", &set("/o/in", 1, 0, "--bind")),
        ];
        for (i, (place, change)) in bad.into_iter().enumerate() {
            let e = run(change).unwrap_err();
            assert!(e.starts_with(&format!("{} changed", place)), "{}: {}", i, e);
            assert!(e.contains("Start the app again"), "{}", e);
        }
        // bwrap fails: the launcher leaves the message to it
        let missing = set("/o/in", 1, 1, "/no/such/dir");
        assert_eq!(run(&missing).unwrap(), "");
        let refuses = |place: &str, add: Args, change: Change| {
            let e = start(&bwrap, None, add, change, "echo started").unwrap_err();
            assert!(e.starts_with(&format!("{} changed", place)), "{}", e);
        };
        // two mounts at one of two places, which show the same
        let add = |bw: &mut Bwrap| {
            bw.add(&["--bind", &out, "/o", "--bind", &sub, "/o/last/sub"]);
            bw.add(&["--bind", &sub, "/o/other/sub"]);
        };
        refuses("/o/other/sub", &add, &|args| {
            for a in args.iter_mut().filter(|a| *a == "/o/last/sub") {
                *a = "/o/other/sub".into();
            }
        });
        // a mount above its place, which shows the right directory and more
        let add = |bw: &mut Bwrap| bw.add(&["--bind", &out, "/o", "--bind", &sub, "/o/in/sub"]);
        refuses("/o/in/sub", &add, &|args| {
            for a in args.iter_mut() {
                match a.as_str() {
                    "/o/in/sub" => *a = "/o/in".into(),
                    s if s == sub => *a = inner.clone(),
                    _ => {}
                }
            }
        });
        // a link in the place of a directory, or above it
        for (dest, to) in [("/o/last", "/o/other"), ("/o/link/sub", "/o/other/sub")] {
            let add = |bw: &mut Bwrap| {
                bw.add(&["--bind", &sub, "/x/sub", "--bind", &out, "/o", "--bind", &sub, dest]);
            };
            let change = |args: &mut Vec<String>| {
                for a in args.iter_mut().filter(|a| *a == dest) {
                    *a = to.into();
                }
            };
            refuses(dest, &add, &change);
        }
    }

    /// Two mounts of the host at one place are not taken for a mount of bwrap
    /// and its layer, whatever happens to them during the start.
    #[test]
    fn a_layer_is_told_from_the_mounts_of_the_host() {
        // the ID, the parent, the device, the root and the place of each mount
        let sandbox = "10 9 8:1 /out /o
            11 10 0:60 / /o/dir\n12 11 8:1 /x /o/dir
            13 10 0:5 /null /o/file\n14 13 8:1 /f /o/file
            15 10 8:1 /new /o/in\n16 15 8:2 / /o/in
            17 10 0:50 / /o/tmp\n18 17 8:2 / /o/tmp
            19 10 0:5 /zero /o/zero\n20 19 8:1 /f /o/zero
            21 11 8:1 /x /o/dir/sub";
        let table = |t: &str| t.replace("            ", "").into_bytes();
        let sandbox = table(sandbox);
        // which of the upper ones count, with these tables of the host
        let made = |before: &str, now: &str, null: u64| {
            let (before, now) = (table(before), table(now));
            let (before, now, sandbox) = (mounts(&before), mounts(&now), mounts(&sandbox));
            let host = Host::new([&before, &now], null);
            let upper = [12, 14, 16, 18, 20, 21].into_iter();
            upper
                .filter(|id| host.made_by_bwrap(&sandbox, *id))
                .collect::<Vec<u64>>()
        };
        let host = "1 0 8:1 / /\n2 1 0:5 / /dev\n3 1 8:2 / /disk\n";
        let tmp = "6 1 0:50 / /out/tmp\n7 6 8:2 / /out/tmp\n";
        let all = format!("{}{}", host, tmp);
        // the lower one at /o/in had another name in both tables
        assert_eq!(made(&all, &all, 2), [12, 14]);
        // one that went away, and one that came
        assert_eq!(made(&all, host, 2), [12, 14]);
        assert_eq!(made(host, &all, 2), [12, 14]);
        // /dev/null is a mount, or in a /dev without one
        let bound = all.replace("2 1 0:5 / /dev", "2 1 0:57 / /dev\n4 2 0:5 /null /dev/null");
        assert_eq!(made(&bound, &bound, 4), [12, 14]);
        let plain = all.replace("2 1 0:5 / /dev", "2 1 0:5 / /");
        assert_eq!(made(&plain, &plain, 2), [12]);
        // the host has a mount on it, in a directory that was just renamed
        let on_null = format!("{}8 1 0:5 /null /out/a\n9 8 8:1 /f /out/b\n", all);
        assert_eq!(made(&on_null, &all, 2), [12]);
        assert_eq!(made(&all, &on_null, 2), [12]);
        // the message names it for a file, if it is still there
        let in_the_way = |before: &str, now: &str, id: u64| {
            let (before, now) = (table(before), table(now));
            let (before, now) = (mounts(&before), mounts(&now));
            Host::new([&before, &now], 2).in_the_way(&mounts(&sandbox), id)
        };
        let on_null = on_null.replace("/out/b", "/out/a\\012\\040b");
        assert_eq!(in_the_way(&all, &on_null, 14).as_deref(), Some("/out/a\\n b"));
        assert_eq!(in_the_way(&on_null, &all, 14), None);
        assert_eq!(in_the_way(&on_null, &on_null, 16), None);
    }
}
