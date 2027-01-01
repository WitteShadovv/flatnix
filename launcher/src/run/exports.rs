// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Port of Flatpak's common/flatpak-exports.c (FlatpakExports):
//   Copyright © 2014-2019 Red Hat, Inc
//   Authors: Alexander Larsson <alexl@redhat.com>
//!
//! flatnix differences (marked [+]):
//!  * `/nix` is reserved like `/usr` (architecture.md I5: never expose the
//!    whole store; store paths reach the sandbox only through the closure).
//!  * export guard: anything resolving to, under, or above
//!    `$XDG_RUNTIME_DIR/{.flatpak,.flatpak-helper,.dbus-proxy}` is refused
//!    (architecture.md 5.3 / 6.3 H).
//!  * an export may be bound from an fd the caller opened and checked
//!    (`add_path_expose_fd`), so that the path cannot be swapped for a
//!    symbolic link between the check and bwrap's mount.

use std::collections::{BTreeMap, HashMap};
use std::os::fd::OwnedFd;

use super::bwrap::{Bwrap, FdSource};
use super::linktrust::{real_tmp, Writable};
use crate::context::FsMode;
use crate::util;

pub const FAKE_MODE_DIR: i32 = -1;
pub const FAKE_MODE_TMPFS: i32 = 0;
pub const FAKE_MODE_SYMLINK: i32 = i32::MAX;

const DONT_EXPORT_IN: &[&str] = &[
    "/.flatpak-info",
    "/app",
    "/dev",
    "/etc",
    "/proc",
    "/run/flatpak",
    "/run/host",
    "/usr",
    "/nix", // [+]
];

pub const ABS_USRMERGED_DIRS: &[&str] = &["/bin", "/lib", "/lib32", "/lib64", "/sbin"];

const AUTOFS_SUPER_MAGIC: i64 = 0x0187;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportError {
    NotFound(String),
    NotMountable(String),
    Other(String),
    /// A symbolic link on the path that is not followed: why, the real
    /// path it leads to, and whether a message may suggest to share that.
    Link(String, String, bool),
}

impl ExportError {
    pub fn msg(&self) -> &str {
        match self {
            ExportError::NotFound(m)
            | ExportError::NotMountable(m)
            | ExportError::Other(m)
            | ExportError::Link(m, ..) => m,
        }
    }
}

/// A path whose links were followed as the exports follow them.
#[derive(Debug, Default)]
struct Trace {
    /// The links met, each below real directories, with what each leads to.
    links: Vec<(String, String)>,
    /// Where the path leads (it need not exist).
    real: String,
}

/// Follow the links of `path` to the end, also those in the store
/// (where an export stops).
fn trace(path: &str) -> Option<Trace> {
    trace_links(path, &|_| true)
}

/// The same through the links that `counts` accepts.
fn trace_links(path: &str, counts: &dyn Fn(&str) -> bool) -> Option<Trace> {
    let mut t = Trace {
        real: util::canonicalize_filename(path),
        ..Default::default()
    };
    'again: while t.links.len() <= 40 {
        let ends: Vec<usize> = t.real.match_indices('/').map(|(i, _)| i).skip(1).collect();
        for end in ends.into_iter().chain([t.real.len()]) {
            let prefix = t.real[..end].to_string();
            if !path_is_symlink(&prefix) || never_export_as_symlink(&prefix) || !counts(&prefix) {
                continue;
            }
            let to = util::canonicalize_filename(&util::resolve_link(&prefix)?);
            t.real = util::canonicalize_filename(&util::build_filename(&to, &t.real[end..]));
            t.links.push((prefix, to));
            continue 'again;
        }
        return Some(t);
    }
    None
}

/// Where an export of `path` ends up. A link to `a/../b` is followed as
/// text, unlike `realpath`.
pub fn follow(path: &str) -> String {
    trace(path).map_or_else(|| util::canonicalize_filename(path), |t| t.real)
}

/// The source of a bind outside the exports (`Exports::source`).
#[derive(Debug)]
pub struct Source {
    /// The real path, for a dry run and for options without an fd form.
    pub path: String,
    /// The opened source (`None` in a dry run).
    pub fd: Option<OwnedFd>,
}

impl Source {
    /// `opt` (`--bind`, `--ro-bind`, or their `-try` forms) of this source
    /// at `dest`: from its fd when it was opened.
    pub fn bind(self, bw: &mut Bwrap, opt: &str, dest: &str) {
        match self.fd {
            Some(fd) if !bw.dry && opt.starts_with("--dev-bind") => {
                bw.add_opened_path(opt, &self.path, fd, dest);
            }
            Some(fd) if !bw.dry => {
                let opt = if opt.starts_with("--ro-bind") {
                    "--ro-bind-fd"
                } else {
                    "--bind-fd"
                };
                bw.add_host_fd(
                    opt,
                    &format!("source:{}", self.path),
                    FdSource::Owned(fd),
                    &self.path,
                    dest,
                );
            }
            _ => bw.add(&[opt, &self.path, dest]),
        }
    }
}

#[derive(Debug, Default)]
pub struct Exports {
    hash: HashMap<String, i32>,
    pub host_etc: i32,
    pub host_os: i32,
    pub host_root: i32,
    /// [+] prefixes that may never be exported (realpath'd runtime dir members).
    pub guard: Vec<String>,
    /// [+] store roots reached through a granted symlink (`~/.config/foo ->
    /// /nix/store/...`): the caller binds their closures read-only.
    pub store_roots: Vec<String>,
    /// [+] exports bound from an fd instead of their path: path -> (fd role,
    /// fd; `None` in a dry run).
    bind_fds: HashMap<String, (String, Option<OwnedFd>)>,
    /// [+] real paths of the directories [`Exports::add_path_hidden`] hid:
    /// also hidden below /run/host/root.
    hidden: Vec<String>,
    /// [+] real paths of the directories that stay visible (`keep_visible`).
    kept: Vec<String>,
    /// [+] the directories to pin below /run/host/root, opened by
    /// `pin_hidden`: path -> fd.
    root_pins: BTreeMap<String, OwnedFd>,
    /// [+] user directories that are not shared because of who may have
    /// written user-dirs.dirs, as it names them -> where each leads.
    pub refused_user_dirs: BTreeMap<String, String>,
    /// [+] why `pin_hidden` failed.
    pub not_pinned: Option<String>,
    /// the fd of each exported path, opened when it was checked.
    opened: HashMap<String, OwnedFd>,
    /// what the sandbox can write (`settle`).
    writable: Writable,
    /// writable paths that are not exports (`also_writable`).
    other_writable: Vec<String>,
    /// directories every launch hides (real path, known spellings): a
    /// link does not lead into them (a grant that names them does).
    private: Vec<(String, Vec<String>)>,
    /// paths that later mounts of the launcher cover, read-only or
    /// empty: what an export shows there is not what the sandbox sees.
    overlaid: Vec<String>,
    /// the app's own directories below those.
    own: Vec<String>,
}

fn path_is_dir_nofollow(path: &str) -> bool {
    util::lstat(path)
        .map(|s| util::is_type(&s, libc::S_IFDIR))
        .unwrap_or(false)
}

/// [+] The parent directories of absolute path `path`, outermost first,
/// without `/` and without `path` itself.
fn parent_dirs(path: &str) -> Vec<String> {
    let comps: Vec<&str> = path.split('/').filter(|c| !c.is_empty()).collect();
    (1..comps.len()).map(|n| format!("/{}", comps[..n].join("/"))).collect()
}

fn path_is_symlink(path: &str) -> bool {
    util::lstat(path)
        .map(|s| util::is_type(&s, libc::S_IFLNK))
        .unwrap_or(false)
}

fn never_export_as_symlink(path: &str) -> bool {
    path == "/tmp" || path == "/var/tmp"
}

/// Open `path`, a path without links (other than /tmp and /var/tmp
/// themselves), without following any: O_PATH, the source of a mount.
/// `wait_ms`: how long an automount may take.
pub fn open_real(path: &str, wait_ms: i32) -> std::io::Result<OwnedFd> {
    use std::os::fd::AsRawFd;
    let real = real_tmp(path);
    let open = || {
        if real == "/" {
            util::open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)
        } else {
            util::open_no_symlinks(&real, libc::O_PATH)
        }
    };
    let fd = open()?;
    // SAFETY: zeroed statfs is a valid out-parameter, fd is open.
    let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let autofs = unsafe { libc::fstatfs(fd.as_raw_fd(), &mut sfs) } == 0 && sfs.f_type as i64 == AUTOFS_SUPER_MAGIC;
    // O_PATH does not mount an automount point: mount it, then open what is
    // there now
    let fd = if autofs {
        if !check_if_autofs_works(&real, wait_ms) {
            return Err(std::io::Error::other("the automount did not answer in time"));
        }
        open()?
    } else {
        fd
    };
    match util::fstat(fd.as_raw_fd()) {
        Some(st) if !util::is_type(&st, libc::S_IFLNK) => Ok(fd),
        _ => Err(std::io::Error::from_raw_os_error(libc::ELOOP)),
    }
}

fn changed(path: &str, why: &str) -> ExportError {
    ExportError::Other(format!("\"{}\" changed while it was checked: {}", path, why))
}

/// Open the directory `path` (a real path) to mount it over itself.
fn open_pin(path: &str) -> Result<OwnedFd, ExportError> {
    open_real(path, AUTOFS_GRANT_MS).map_err(|e| changed(path, &e.to_string()))
}

/// How long a grant's automount may take (Flatpak's limit: the grant is
/// left out then), and that of a bind the user asked for.
const AUTOFS_GRANT_MS: i32 = 200;
pub const AUTOFS_BIND_MS: i32 = 60_000;

/// `check_if_autofs_works`: open the directory in a child with a
/// timeout, so a hanging automount cannot block the launch.
fn check_if_autofs_works(path: &str, wait_ms: i32) -> bool {
    let Ok(c) = util::cstr(path) else { return false };
    let mut p = [0i32; 2];
    // SAFETY: valid array.
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } < 0 {
        return false;
    }
    // SAFETY: fork; the child only calls async-signal-safe functions.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        // SAFETY: closing our pipe fds.
        unsafe {
            libc::close(p[0]);
            libc::close(p[1]);
        }
        return false;
    }
    if pid == 0 {
        // SAFETY: child: open/close/_exit only.
        unsafe {
            libc::close(p[0]);
            let fd = libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_DIRECTORY | libc::O_CLOEXEC,
            );
            libc::_exit(if fd == -1 { 1 } else { 0 });
        }
    }
    // SAFETY: parent side.
    unsafe {
        libc::close(p[1]);
        let mut pfd = libc::pollfd {
            fd: p[0],
            events: libc::POLLIN,
            revents: 0,
        };
        let res = libc::poll(&mut pfd, 1, wait_ms);
        libc::close(p[0]);
        if res <= 0 {
            libc::kill(pid, libc::SIGKILL);
        }
        let mut status = 0;
        if libc::waitpid(pid, &mut status, 0) != pid {
            return false;
        }
        if res <= 0 {
            return false;
        }
        libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0
    }
}

impl Exports {
    pub fn new(guard: Vec<String>) -> Self {
        Exports {
            guard,
            ..Default::default()
        }
    }

    fn sorted_keys(&self) -> Vec<&String> {
        let mut k: Vec<&String> = self.hash.keys().collect();
        k.sort();
        k
    }

    fn path_parent_is_mapped(&self, keys: &[&String], path: &str) -> bool {
        let mut is_mapped = false;
        for mounted in keys {
            let mode = self.hash[*mounted];
            if util::has_path_prefix(path, mounted) && path != mounted.as_str() {
                if mode == FAKE_MODE_DIR {
                    continue;
                }
                is_mapped = mode != FAKE_MODE_TMPFS;
            }
        }
        is_mapped
    }

    fn path_is_mapped(&self, keys: &[&String], path: &str) -> (bool, bool) {
        let mut is_mapped = false;
        let mut is_readonly = false;
        for mounted in keys {
            let mode = self.hash[*mounted];
            if util::has_path_prefix(path, mounted) {
                if mode == FAKE_MODE_DIR {
                    continue;
                }
                if mode == FAKE_MODE_SYMLINK {
                    is_mapped = path == mounted.as_str();
                } else {
                    is_mapped = mode != FAKE_MODE_TMPFS;
                }
                is_readonly = is_mapped && mode == FsMode::ReadOnly as i32;
            }
        }
        (is_mapped, is_readonly)
    }

    /// `flatpak_exports_append_bwrap_args`. `home_tmpfs`: [+] path whose
    /// FAKE_MODE_DIR entry is skipped because the caller already mounted a
    /// tmpfs there (readOnlyRoot).
    pub fn append_bwrap_args(&mut self, bw: &mut Bwrap, home_tmpfs: Option<&str>) {
        let mut bind_fds = std::mem::take(&mut self.bind_fds);
        let mut opened = std::mem::take(&mut self.opened);
        let keys = self.sorted_keys();
        for path in &keys {
            let mode = self.hash[*path];
            let path = path.as_str();
            if mode == FAKE_MODE_SYMLINK {
                if !self.path_parent_is_mapped(&keys, path) {
                    if let Some(resolved) = util::resolve_link(path) {
                        let parent = util::dirname(path);
                        let relative = util::make_relative(&parent, &resolved);
                        bw.add(&["--symlink", &relative, path]);
                    }
                }
            } else if mode == FAKE_MODE_TMPFS {
                if path_is_dir_nofollow(path) {
                    if !self.path_parent_is_mapped(&keys, path) {
                        bw.add(&["--dir", path]);
                    } else {
                        bw.add(&["--tmpfs", path]);
                    }
                }
            } else if mode == FAKE_MODE_DIR {
                if home_tmpfs == Some(path) {
                    continue;
                }
                if path_is_dir_nofollow(path) {
                    bw.add(&["--dir", path]);
                }
            } else {
                let ro = mode == FsMode::ReadOnly as i32;
                // [+] bound from the fd the caller checked
                if let Some((role, fd)) = bind_fds.remove(path) {
                    let src = fd.map(FdSource::Owned).unwrap_or(FdSource::Dry);
                    bw.add_host_fd(if ro { "--ro-bind-fd" } else { "--bind-fd" }, &role, src, path, path);
                    continue;
                }
                // and any other export from the fd opened with its checks
                // (a dry run names the path)
                if let Some(fd) = opened.remove(path).filter(|_| !bw.dry) {
                    let opt = if ro { "--ro-bind-fd" } else { "--bind-fd" };
                    bw.add_host_fd(opt, &format!("export:{}", path), FdSource::Owned(fd), path, path);
                    continue;
                }
                bw.add(&[if ro { "--ro-bind" } else { "--bind" }, path, path]);
            }
        }

        if self.host_os != 0 {
            let m = if self.host_os == FsMode::ReadOnly as i32 {
                "--ro-bind"
            } else {
                "--bind"
            };
            if util::is_dir("/usr") {
                bw.add(&[m, "/usr", "/run/host/usr"]);
            }
            if util::is_dir("/var/usrlocal") {
                bw.add(&[m, "/var/usrlocal", "/run/host/var/usrlocal"]);
            }
            for sub in ABS_USRMERGED_DIRS {
                let run_host_sub = format!("/run/host{}", sub);
                let target = util::readlink(sub);
                match target {
                    Some(t) if t.starts_with("usr/") => bw.add(&["--symlink", &t, &run_host_sub]),
                    Some(t) if t.starts_with("/usr/") => bw.add(&["--symlink", &t[1..], &run_host_sub]),
                    _ => {
                        if util::is_dir(sub) {
                            bw.add(&[m, sub, &run_host_sub]);
                        }
                    }
                }
            }
            if self.host_etc == 0 {
                if util::is_regular("/etc/ld.so.cache") {
                    bw.add(&[m, "/etc/ld.so.cache", "/run/host/etc/ld.so.cache"]);
                }
                if util::is_dir("/etc/alternatives") {
                    bw.add(&[m, "/etc/alternatives", "/run/host/etc/alternatives"]);
                }
            }
        }
        if self.host_etc != 0 {
            let m = if self.host_etc == FsMode::ReadOnly as i32 {
                "--ro-bind"
            } else {
                "--bind"
            };
            if util::is_dir("/etc") {
                bw.add(&[m, "/etc", "/run/host/etc"]);
            }
        }
        if self.host_root != 0 {
            let m = if self.host_root == FsMode::ReadOnly as i32 {
                "--ro-bind"
            } else {
                "--bind"
            };
            bw.add(&[m, "/", "/run/host/root"]);
            // [+] I5: the store stays closure-only even through host-root.
            if util::is_dir("/nix") {
                bw.add(&["--tmpfs", "/run/host/root/nix"]);
            }
            // [+] What add_path_hidden hid stays hidden here too, its
            // parents pinned (bound over themselves) where the bind is
            // writable: all pins first, parents before children, so that
            // no pin covers a mask.
            let hidden: Vec<&String> = self.hidden.iter().filter(|h| path_is_dir_nofollow(h)).collect();
            for (p, fd) in std::mem::take(&mut self.root_pins) {
                let dest = format!("/run/host/root{}", p);
                if bw.dry {
                    bw.add(&["--bind", &p, &dest]);
                } else {
                    bw.add_host_fd("--bind-fd", &format!("pin:{}", p), FdSource::Owned(fd), &p, &dest);
                }
            }
            for h in hidden {
                bw.add(&["--tmpfs", &format!("/run/host/root{}", h)]);
            }
            // [+] I3: the recursive bind carries $XDG_RUNTIME_DIR along;
            // the guarded dirs (other instances' info files, D-Bus proxy
            // sockets, the flatnix cache) are masked. Only existing
            // directories: a tmpfs on a missing path would mkdir on the host.
            let mut masked: Vec<&str> = Vec::new();
            for g in &self.guard {
                if path_is_dir_nofollow(g)
                    && util::realpath(g).as_deref() == Some(g.as_str())
                    && !masked.contains(&g.as_str())
                {
                    masked.push(g);
                    bw.add(&["--tmpfs", &format!("/run/host/root{}", g)]);
                }
            }
        }
        if util::exists("/etc/os-release") {
            bw.add(&["--ro-bind", "/etc/os-release", "/run/host/os-release"]);
        } else if util::exists("/usr/lib/os-release") {
            bw.add(&["--ro-bind", "/usr/lib/os-release", "/run/host/os-release"]);
        }
    }

    fn path_get_mode_full(&self, path: &str, level: u32) -> FsMode {
        if level > 40 {
            return FsMode::None;
        }
        let keys = self.sorted_keys();
        let canonical = util::canonicalize_filename(path);
        let parts: Vec<&str> = canonical.trim_start_matches('/').split('/').collect();
        let mut builder = String::new();
        let mut is_readonly = false;
        for (i, part) in parts.iter().enumerate() {
            builder.push('/');
            builder.push_str(part);
            let (mapped, ro) = self.path_is_mapped(&keys, &builder);
            is_readonly = ro;
            let last = i + 1 == parts.len();
            if mapped {
                match util::lstat(&builder) {
                    None => {
                        // Last element mapped but missing: fine if writable
                        // (the app can create it there).
                        if last && !is_readonly {
                            break;
                        }
                        return FsMode::None;
                    }
                    Some(st) => {
                        if util::is_type(&st, libc::S_IFLNK) {
                            let Some(resolved) = util::resolve_link(&builder) else {
                                return FsMode::None;
                            };
                            let mut p2 = resolved;
                            for rest in &parts[i + 1..] {
                                p2.push('/');
                                p2.push_str(rest);
                            }
                            return self.path_get_mode_full(&p2, level + 1);
                        }
                    }
                }
            } else if last {
                return FsMode::None;
            }
        }
        if is_readonly {
            FsMode::ReadOnly
        } else {
            FsMode::ReadWrite
        }
    }

    /// `flatpak_exports_path_get_mode`.
    pub fn path_get_mode(&self, path: &str) -> FsMode {
        self.path_get_mode_full(path, 0)
    }

    pub fn path_is_visible(&self, path: &str) -> bool {
        self.path_get_mode(path) > FsMode::None
    }

    fn do_export_path(&mut self, path: &str, mode: i32) {
        let e = self.hash.entry(path.to_string()).or_insert(mode);
        if *e < mode {
            *e = mode;
        }
    }

    /// Whether no filesystem permission can expose canonical path `path`:
    /// it is in (or above) a reserved directory or the export guard, as
    /// `expose` refuses.
    pub fn path_is_reserved(&self, path: &str) -> bool {
        DONT_EXPORT_IN
            .iter()
            .any(|d| util::has_path_prefix(path, d) || util::has_path_prefix(d, path))
            || ABS_USRMERGED_DIRS.iter().any(|d| util::has_path_prefix(path, d))
            || self.guarded(path).is_some()
    }

    fn guarded(&self, path: &str) -> Option<&str> {
        self.guard
            .iter()
            .find(|g| util::has_path_prefix(path, g) || util::has_path_prefix(g, path))
            .map(|g| g.as_str())
    }

    /// A path that the sandbox can write other than through an export
    /// (a read-write `extraBinds` source, a project root). Before `settle`.
    pub fn also_writable(&mut self, path: &str) {
        self.other_writable.push(path.to_string());
    }

    /// A directory whose subdirectories each belong to one sandbox.
    pub fn add_per_app_dir(&mut self, path: &str) {
        self.writable.add_per_app(path);
    }

    /// A directory that every launch hides, so that no link leads into
    /// it.
    pub fn add_private(&mut self, path: &str) {
        self.writable.mounts();
        // it may not exist yet
        let r = super::realpath_existing_prefix(path);
        let c = util::canonicalize_filename(path);
        let mut spelled = vec![r.clone(), c.clone()];
        // with the links of its parents followed (/home -> /var/home)
        for d in parent_dirs(&c) {
            spelled.extend(util::realpath(&d).map(|p| util::build_filename(&p, &c[d.len()..])));
        }
        self.private.push((r, spelled));
    }

    /// A path below which the launcher mounts more after the exports
    /// (a project's read-only paths, a read-only bind).
    pub fn add_overlaid(&mut self, path: &str) {
        self.overlaid.push(util::canonicalize_filename(path));
        self.overlaid.extend(util::realpath(path));
    }

    /// Whether the exports show all of `real` (a real path) with at
    /// least `mode`: nothing at or below it is hidden, has a lower mode, or
    /// is mounted over later.
    pub fn shows_all(&self, real: &str, mode: FsMode) -> bool {
        let need = mode.min(FsMode::ReadWrite);
        self.path_get_mode(real) >= need
            && !self
                .hash
                .iter()
                .any(|(p, m)| *m != FAKE_MODE_DIR && *m < need as i32 && util::has_path_prefix(p, real))
            && !self
                .overlaid
                .iter()
                .any(|p| util::has_path_prefix(p, real) || util::has_path_prefix(real, p))
    }

    /// Whether the exports so far let the sandbox write all of `real` (a real
    /// path): a writable one ends at it or above it. An export that is only a
    /// link does not count. /tmp and /var/tmp count for where they lead.
    pub fn exports_writable(&self, real: &str) -> bool {
        let writable = [FsMode::ReadWrite as i32, FsMode::Create as i32];
        self.hash
            .iter()
            .any(|(p, m)| writable.contains(m) && util::has_path_prefix(real, &real_tmp(p)))
    }

    /// A directory of this app below a private one.
    pub fn add_own(&mut self, path: &str) {
        self.own.extend(util::realpath(path));
    }

    /// The data directory of an ID the app had before: the app's own,
    /// unless a link the sandbox may have made stands there. After `settle`.
    pub fn add_previous(&mut self, path: &str) {
        let Some(t) = trace(path) else { return };
        if !t.links.iter().any(|(l, _)| self.writable.may_have_made(l)) {
            self.own.push(t.real);
        }
    }

    /// Where `path` leads inside the sandbox. Of the links on the way it has
    /// those that the exports show or create again.
    pub fn follow_inside(&self, path: &str) -> String {
        let keys = self.sorted_keys();
        trace_links(path, &|link| self.path_is_mapped(&keys, link).0)
            .map_or_else(|| util::canonicalize_filename(path), |t| t.real)
    }

    /// Whether the exports make a symbolic link at `path` in the sandbox.
    /// Nothing can be mounted there then.
    pub fn makes_link(&self, path: &str) -> bool {
        self.hash.get(path) == Some(&FAKE_MODE_SYMLINK) && !self.path_parent_is_mapped(&self.sorted_keys(), path)
    }

    /// Leave out the link that `makes_link` found.
    pub fn leave_out_link(&mut self, path: &str) {
        self.hash.remove(path);
    }

    /// Work out what the sandbox can write, before anything is exported:
    /// the writable `grants`, and where their links lead unless the sandbox
    /// can have made one of those. A grant that counted once stays
    /// counted: an earlier launch may have had it.
    pub fn settle(&mut self, grants: &[String]) {
        // binds reach places that are reserved for exports (/etc)
        let binds = self.other_writable.clone();
        let all: Vec<(&String, bool)> = grants
            .iter()
            .map(|g| (g, false))
            .chain(binds.iter().map(|b| (b, true)))
            .collect();
        loop {
            let mut grew = false;
            for (g, bind) in &all {
                // through the store (Home Manager's mkOutOfStoreSymlink): an
                // export ends there, but binds and the second mount of an
                // xdg grant, at the app's own directory, follow the link on
                let Some(t) = trace(g) else { continue };
                let links: Vec<String> = t.links.iter().map(|(l, _)| l.clone()).collect();
                if util::store_root(&t.real).is_some()
                    || t.links.iter().any(|(l, _)| self.writable.may_have_made(l))
                    || self.refuse_target(g, &links, &t.real).is_err()
                    || (!bind && t.real != "/" && self.path_is_reserved(&t.real))
                {
                    continue;
                }
                grew |= self.writable.add(&t.real);
            }
            if !grew {
                return;
            }
        }
    }

    /// Whether the sandbox may have written the file `path` or put it
    /// there.
    pub fn may_have_written(&self, path: &str) -> bool {
        match trace(path) {
            Some(t) => {
                self.writable.covers(&t.real)
                    || self.writable.may_have_made(&t.real)
                    || t.links.iter().any(|(l, _)| self.writable.may_have_made(l))
            }
            None => true,
        }
    }

    /// Why the link `link` to `to` is not followed: the sandbox may have
    /// made it. A link straight into the store is followed all the same
    /// (Home Manager's, in a directory the app can write): the app can only
    /// name a store path it knows, and the caller refuses the system's.
    fn refuse_app_made(&self, link: &str, to: &str) -> Result<(), ExportError> {
        // ... and so is one into the app's own data (a renamed app's old
        // directory), which it can write anyway
        if !self.writable.may_have_made(link)
            || util::store_root(to).is_some()
            || self.own.iter().any(|o| util::has_path_prefix(to, o))
        {
            return Ok(());
        }
        let real = util::realpath(to).unwrap_or_else(|| to.to_string());
        let suggest = self.private_dir(&real).is_none();
        Err(ExportError::Link(
            format!(
                "{} is a symbolic link in a place this app can write, so the app may have created it. It \
                 leads to {}. If you did not make the link, delete it",
                link, real
            ),
            real,
            suggest,
        ))
    }

    /// Why the links `links` of the grant `origin` may not lead to
    /// `real`, whoever made them: another sandbox can have made them, and
    /// what this launch cannot write says nothing about that.
    fn refuse_target(&self, origin: &str, links: &[String], real: &str) -> Result<(), ExportError> {
        self.refuse_lead(origin, links, real, "is a symbolic link that leads to")
    }

    /// The same for a directory `real` that the file `file` names (the
    /// user directories): another app may have written it.
    pub fn refuse_named_by(&self, file: &str, real: &str) -> Result<(), ExportError> {
        let mut files = vec![file.to_string()];
        files.extend(util::realpath(&util::dirname(file)).map(|d| util::build_filename(&d, &util::basename(file))));
        self.refuse_lead(file, &files, real, "names a user directory that is")
    }

    fn refuse_lead(&self, origin: &str, links: &[String], real: &str, how: &str) -> Result<(), ExportError> {
        let Some(link) = links.last() else { return Ok(()) };
        let refuse = |why: String| {
            Err(ExportError::Link(
                format!(
                    "{} {} {}, {}. If you did not set this up, undo it",
                    link, how, real, why
                ),
                real.to_string(),
                false,
            ))
        };
        if links
            .iter()
            .any(|l| util::has_path_prefix(l, real) || self.writable.within(&util::dirname(l), real))
        {
            return refuse("a directory that contains it".into());
        }
        let Some(p) = self.private_dir(real) else { return Ok(()) };
        // the grant names the directory itself, in a spelling the launcher
        // knows (one that it finds by resolving the grant may go through
        // another sandbox's link)
        let origin = util::canonicalize_filename(origin);
        let named = self
            .private
            .iter()
            .filter(|(p, _)| self.writable.within(real, p))
            .any(|(_, spelled)| spelled.iter().any(|s| util::has_path_prefix(&origin, s)));
        if named {
            return Ok(());
        }
        refuse(format!(
            "inside {0} or a directory that shows it, and {0} belongs to other sandboxes or to the launcher",
            p
        ))
    }

    /// The private directory that the real path `real` is in, by
    /// whatever path, or that it shows where no mask covers it. `None` for
    /// the app's own.
    pub fn private_dir(&self, real: &str) -> Option<&str> {
        if self.own.iter().any(|o| self.writable.within(real, o)) {
            return None;
        }
        self.private
            .iter()
            .map(|(p, _)| p.as_str())
            .find(|p| self.writable.within(real, p) || self.writable.shows_elsewhere(real, p))
    }

    #[cfg(test)]
    pub fn set_mounts(&mut self, mountinfo: &str) {
        self.writable.set_mounts(mountinfo);
    }

    /// The source of a bind of host path `path` that is not an export,
    /// under the same rules: its links are followed unless the sandbox may
    /// have made one (and the exports do not show all of the target anyway), and
    /// it is opened at the path `check` accepted (it is also told whether
    /// the sandbox may have made one of the links: one into the store is
    /// left to it). `NotFound` when it does not exist.
    pub fn source(
        &self,
        path: &str,
        mode: FsMode,
        dry: bool,
        check: &dyn Fn(&str, bool) -> Result<(), String>,
    ) -> Result<Source, ExportError> {
        let t = trace(path).ok_or_else(|| ExportError::Other(format!("Unable to resolve \"{}\"", path)))?;
        let app_made = t.links.iter().any(|(l, _)| self.writable.may_have_made(l));
        if !self.shows_all(&t.real, mode) {
            self.refuse_trace(path, &t)?;
        }
        check(&t.real, app_made).map_err(ExportError::Other)?;
        let fd = match open_real(&t.real, AUTOFS_BIND_MS) {
            Ok(fd) => (!dry).then_some(fd),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ExportError::NotFound(format!("\"{}\" does not exist", path)))
            }
            Err(e) => return Err(ExportError::Other(format!("Unable to open \"{}\": {}", t.real, e))),
        };
        Ok(Source {
            path: real_tmp(&t.real),
            fd,
        })
    }

    /// `refuse_app_made` and `refuse_target` for every link of `t`.
    fn refuse_trace(&self, origin: &str, t: &Trace) -> Result<(), ExportError> {
        let in_store = util::store_root(&t.real).is_some();
        for (l, to) in &t.links {
            self.refuse_app_made(l, if in_store { to } else { &t.real })?;
        }
        let links: Vec<String> = t.links.iter().map(|(l, _)| l.clone()).collect();
        self.refuse_target(origin, &links, &t.real)
    }

    /// Create the directory `path` of a `:create` grant or bind, unless
    /// that would go through a link the sandbox may have made. No link is
    /// followed that appears meanwhile.
    pub fn create_dir(&self, path: &str, mode: u32) -> Result<(), String> {
        let t = trace(path).ok_or("too many symbolic links")?;
        if util::exists(&t.real) {
            return Ok(());
        }
        self.refuse_trace(path, &t).map_err(|e| e.msg().to_string())?;
        super::mkdir_real(&real_tmp(&t.real), mode)
    }

    /// `_exports_path_expose`.
    fn expose(&mut self, mode: i32, path: &str, level: u32) -> Result<(), ExportError> {
        self.expose_from(mode, path, level, &mut Vec::new(), Some(path))
    }

    /// `links`: the links followed so far. `origin`: the grant, whose
    /// links are checked (`None`: a path of the launcher's own).
    fn expose_from(
        &mut self,
        mode: i32,
        path: &str,
        level: u32,
        links: &mut Vec<String>,
        origin: Option<&str>,
    ) -> Result<(), ExportError> {
        // hiding a path shows nothing, so any link may lead to what is hidden
        let origin = origin.filter(|_| mode >= FsMode::ReadOnly as i32);
        if level > 40 {
            return Err(ExportError::Other("Too many levels of symbolic links".into()));
        }
        if !path.starts_with('/') {
            return Err(ExportError::Other("An absolute path is required".into()));
        }
        let fd = match util::open_fd(path, libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0) {
            Ok(fd) => fd,
            Err(e) => {
                return Err(ExportError::NotFound(format!(
                    "Unable to open path \"{}\": {}",
                    path, e
                )))
            }
        };
        use std::os::fd::AsRawFd;
        // SAFETY: zeroed stat buffers are valid out-parameters.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: fd valid.
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
            return Err(ExportError::Other(format!("Unable to get file type of \"{}\"", path)));
        }
        let t = st.st_mode & libc::S_IFMT;
        if !(t == libc::S_IFDIR || t == libc::S_IFREG || t == libc::S_IFLNK || t == libc::S_IFSOCK) {
            return Err(ExportError::Other(format!(
                "File \"{}\" has unsupported type 0o{:o}",
                path, t
            )));
        }
        // SAFETY: zeroed statfs is a valid out-parameter.
        let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: fd valid.
        if unsafe { libc::fstatfs(fd.as_raw_fd(), &mut sfs) } != 0 {
            return Err(ExportError::Other(format!(
                "Unable to get filesystem information for \"{}\"",
                path
            )));
        }
        drop(fd);
        if sfs.f_type as i64 == AUTOFS_SUPER_MAGIC && !check_if_autofs_works(path, AUTOFS_GRANT_MS) {
            return Err(ExportError::Other(format!(
                "Ignoring blocking autofs path \"{}\"",
                path
            )));
        }

        let canonical = util::canonicalize_filename(path);
        // [+] A symlink (level > 0) that leads into the store: its store root
        // is recorded and the link recreated by the caller; the store itself
        // stays reserved for direct grants.
        if level > 0 && mode >= FsMode::ReadOnly as i32 && mode != FAKE_MODE_SYMLINK {
            if let Some(root) = util::store_root(&canonical) {
                if util::is_store_root(&root) && !self.store_roots.contains(&root) {
                    self.store_roots.push(root);
                }
                return Ok(());
            }
        }
        for d in DONT_EXPORT_IN {
            if util::has_path_prefix(&canonical, d) || util::has_path_prefix(d, &canonical) {
                return Err(ExportError::NotMountable(format!(
                    "Path \"{}\" is reserved by {}",
                    d,
                    if *d == "/nix" { "flatnix" } else { "Flatpak" }
                )));
            }
        }
        for d in ABS_USRMERGED_DIRS {
            if util::has_path_prefix(&canonical, d) {
                return Err(ExportError::NotMountable(format!(
                    "Path \"{}\" is reserved by Flatpak",
                    d
                )));
            }
        }
        if let Some(g) = self.guarded(&canonical) {
            return Err(ExportError::NotMountable(format!(
                "Path \"{}\" is reserved by flatnix (instance and proxy state: {})",
                canonical, g
            )));
        }

        // Handle symlinks on the path, including the path itself.
        let bytes: Vec<usize> = canonical.match_indices('/').map(|(i, _)| i).skip(1).collect();
        let mut prefixes: Vec<(String, Option<String>)> = Vec::new();
        for i in &bytes {
            prefixes.push((canonical[..*i].to_string(), Some(canonical[*i + 1..].to_string())));
        }
        prefixes.push((canonical.clone(), None));
        for (prefix, rest) in prefixes {
            if !path_is_symlink(&prefix) || never_export_as_symlink(&prefix) {
                continue;
            }
            match util::resolve_link(&prefix) {
                Some(resolved) => {
                    let new_target = match &rest {
                        Some(r) => util::build_filename(&resolved, r),
                        None => resolved,
                    };
                    if origin.is_some() {
                        self.refuse_app_made(&prefix, &util::canonicalize_filename(&new_target))?;
                    }
                    links.push(prefix.clone());
                    self.expose_from(mode, &new_target, level + 1, links, origin)?;
                    self.do_export_path(&prefix, FAKE_MODE_SYMLINK);
                    return Ok(());
                }
                None => {
                    return Err(ExportError::NotFound(format!(
                        "Unable to resolve symbolic link \"{}\"",
                        prefix
                    )));
                }
            }
        }
        if let Some(origin) = origin {
            self.refuse_target(origin, links, &canonical)?;
        }
        // what is mounted is what is at the checked path now, or nothing
        if mode >= FsMode::ReadOnly as i32 {
            let fd = open_real(&canonical, AUTOFS_GRANT_MS).map_err(|e| changed(&canonical, &e.to_string()))?;
            self.opened.insert(canonical.clone(), fd);
        }
        self.do_export_path(&canonical, mode);
        Ok(())
    }

    pub fn add_path_expose(&mut self, mode: FsMode, path: &str) -> Result<(), ExportError> {
        self.expose(mode as i32, path, 0)
    }

    /// `add_path_expose` for the app's own data directory, whose path
    /// the launcher chose: a link in it is the user's (`~/.var` on another
    /// disk).
    pub fn add_path_expose_own(&mut self, mode: FsMode, path: &str) -> Result<(), ExportError> {
        self.expose_from(mode as i32, path, 0, &mut Vec::new(), None)
    }

    /// [+] `add_path_expose` for a path the caller has opened (`fd`, an
    /// O_PATH fd of exactly `path`; `None` in a dry run): the mount's source
    /// is the fd, not the path. Refused unless `path` is exported as itself
    /// with `mode` (not through a symbolic link that appeared meanwhile).
    pub fn add_path_expose_fd(
        &mut self,
        mode: FsMode,
        path: &str,
        role: &str,
        fd: Option<OwnedFd>,
    ) -> Result<(), ExportError> {
        self.expose(mode as i32, path, 0)?;
        let canonical = util::canonicalize_filename(path);
        if self.hash.get(&canonical) != Some(&(mode as i32)) {
            return Err(ExportError::Other(format!(
                "{} changed while it was being exported",
                path
            )));
        }
        self.bind_fds.insert(canonical, (role.to_string(), fd));
        Ok(())
    }

    pub fn add_path_tmpfs(&mut self, path: &str) -> Result<(), ExportError> {
        self.expose(FAKE_MODE_TMPFS, path, 0)
    }

    /// [+] Hide `path` (as [`Exports::add_path_tmpfs`]) so that it stays
    /// hidden. A tmpfs only covers the directory it is mounted on: a
    /// sandbox that can write one of its parent directories could rename
    /// that parent (a parent of a mount point is not busy) and create a
    /// fresh directory at `path` on the host, below the mask, where the
    /// launcher later reads it. So every parent the sandbox can write is
    /// bound over itself: a mount point cannot be renamed or removed
    /// (EBUSY), and inside the sandbox's user namespace it cannot be
    /// unmounted either. Below /run/host/root (`host-root`) the directory
    /// is hidden, and its parents pinned, the same way. Call `pin_hidden`
    /// after the last one.
    pub fn add_path_hidden(&mut self, path: &str) -> Result<(), ExportError> {
        if self.keeps(path) {
            return Ok(());
        }
        let spelled = self.add_path_tmpfs(path);
        let Some(real) = util::realpath(path).filter(|r| path_is_dir_nofollow(r)) else {
            return spelled;
        };
        if !self.hidden.contains(&real) {
            self.hidden.push(real.clone());
        }
        // exports follow a link to `a/../b` as text, so they end elsewhere
        // when `a` is a link
        if self.path_is_visible(&real) {
            self.add_path_tmpfs(&real)?;
        }
        spelled
    }

    /// [+] Pin the parents of every hidden directory. Call it after the
    /// grants, which say what the sandbox can write, and after every
    /// `add_path_hidden`: a pin of a directory that is hidden itself would
    /// show it.
    pub fn pin_hidden(&mut self) -> Result<(), ExportError> {
        for real in self.hidden.clone() {
            self.pin_parents(&real)?;
            if self.host_root == FsMode::ReadWrite as i32 {
                for parent in parent_dirs(&real) {
                    let fd = open_pin(&parent)?;
                    self.root_pins.insert(parent, fd);
                }
            }
        }
        Ok(())
    }

    /// [+] The directories `dirs` (real paths) stay visible, whatever hides
    /// them: the app keeps its data there. Before the first
    /// `add_path_hidden`.
    pub fn keep_visible(&mut self, dirs: Vec<String>) {
        self.kept = dirs;
    }

    /// Whether `keep_visible` named the directory `path`.
    pub fn keeps(&self, path: &str) -> bool {
        !self.kept.is_empty() && self.kept.contains(&super::realpath_existing_prefix(path))
    }

    /// [+] Bind every parent of `real` (a real path) that the sandbox can
    /// write over itself, so that it cannot be renamed and replaced. An app
    /// that already runs may put a link there: that is an error, for the
    /// link must not be followed.
    pub fn pin_parents(&mut self, real: &str) -> Result<(), ExportError> {
        for parent in parent_dirs(real) {
            if path_is_symlink(&parent) {
                if never_export_as_symlink(&parent) {
                    continue;
                }
                return Err(changed(&parent, "it is a symbolic link now"));
            }
            if !self.hash.contains_key(&parent) && self.path_get_mode(&parent) == FsMode::ReadWrite {
                let fd = open_pin(&parent)?;
                self.opened.insert(parent.clone(), fd);
                self.do_export_path(&parent, FsMode::ReadWrite as i32);
            }
        }
        Ok(())
    }

    /// [+] Hide `path` below /run/host/root only (where the sandbox does
    /// not see it at its own path).
    pub fn hide_below_host_root(&mut self, path: &str) {
        if self.keeps(path) {
            return;
        }
        if let Some(real) = util::realpath(path).filter(|r| path_is_dir_nofollow(r)) {
            if !self.hidden.contains(&real) {
                self.hidden.push(real);
            }
        }
    }

    pub fn add_path_expose_or_hide(&mut self, mode: FsMode, path: &str) -> Result<(), ExportError> {
        if mode == FsMode::None {
            self.add_path_tmpfs(path)
        } else {
            self.add_path_expose(mode, path)
        }
    }

    /// Dry runs: record an export for a path that the real run would have
    /// created first (the per-app data dir).
    pub fn add_path_assumed(&mut self, mode: FsMode, path: &str) {
        self.do_export_path(&util::canonicalize_filename(path), mode as i32);
    }

    pub fn add_path_dir(&mut self, path: &str) -> Result<(), ExportError> {
        self.expose(FAKE_MODE_DIR, path, 0)
    }

    /// Test hook: every recorded export, sorted.
    pub fn entries(&self) -> Vec<(String, i32)> {
        let mut v: Vec<(String, i32)> = self.hash.iter().map(|(k, m)| (k.clone(), *m)).collect();
        v.sort();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("flatnix-exports-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap().to_str().unwrap().to_string()
    }

    #[test]
    fn reserved_paths() {
        let mut e = Exports::new(vec![]);
        assert!(matches!(
            e.add_path_expose(FsMode::ReadWrite, "/etc"),
            Err(ExportError::NotMountable(_))
        ));
        assert!(matches!(
            e.add_path_expose(FsMode::ReadWrite, "/dev"),
            Err(ExportError::NotMountable(_))
        ));
        assert!(matches!(
            e.add_path_expose(FsMode::ReadWrite, "/nix/store"),
            Err(ExportError::NotMountable(_))
        ));
        assert!(matches!(
            e.add_path_expose(FsMode::ReadWrite, "/proc/self"),
            Err(ExportError::NotMountable(_))
        ));
        assert!(matches!(
            e.add_path_expose(FsMode::ReadWrite, "/does/not/exist"),
            Err(ExportError::NotFound(_))
        ));
    }

    #[test]
    fn guard_refuses_under_and_above() {
        let d = tmpdir("guard");
        std::fs::create_dir_all(format!("{}/.flatpak/123", d)).unwrap();
        std::fs::create_dir_all(format!("{}/ok", d)).unwrap();
        std::os::unix::fs::symlink(format!("{}/.flatpak/123", d), format!("{}/sneaky", d)).unwrap();
        let mut e = Exports::new(vec![format!("{}/.flatpak", d)]);
        assert!(e
            .add_path_expose(FsMode::ReadOnly, &format!("{}/.flatpak/123", d))
            .is_err());
        assert!(
            e.add_path_expose(FsMode::ReadOnly, &d).is_err(),
            "parent of a guarded dir"
        );
        assert!(
            e.add_path_expose(FsMode::ReadOnly, &format!("{}/sneaky", d)).is_err(),
            "symlink into guard"
        );
        e.add_path_expose(FsMode::ReadOnly, &format!("{}/ok", d)).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn symlinks_and_order() {
        let d = tmpdir("sym");
        std::fs::create_dir_all(format!("{}/real/sub", d)).unwrap();
        std::fs::create_dir_all(format!("{}/home", d)).unwrap();
        std::os::unix::fs::symlink("real", format!("{}/link", d)).unwrap();
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadOnly, &format!("{}/link/sub", d)).unwrap();
        e.add_path_dir(&format!("{}/home", d)).unwrap();
        e.add_path_expose(FsMode::ReadWrite, &format!("{}/real/sub", d))
            .unwrap();
        let mut bw = Bwrap::new(true);
        e.append_bwrap_args(&mut bw, None);
        let args = bw.render_dry();
        let s = args.join(" ");
        assert!(s.contains(&format!("--dir {}/home", d)));
        let rel = util::make_relative(&d, &format!("{}/real", d));
        assert!(s.contains(&format!("--symlink {} {}/link", rel, d)), "{}", s);
        // highest mode wins
        assert!(s.contains(&format!("--bind {0}/real/sub {0}/real/sub", d)));
        assert_eq!(e.path_get_mode(&format!("{}/link/sub", d)), FsMode::ReadWrite);
        assert_eq!(e.path_get_mode(&format!("{}/real", d)), FsMode::None);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Some existing store directory (cargo test in the Nix sandbox sees
    /// its inputs; a dev shell sees the whole store).
    fn some_store_dir() -> Option<String> {
        let mut v: Vec<String> = std::fs::read_dir("/nix/store")
            .ok()?
            .flatten()
            .map(|e| format!("/nix/store/{}", e.file_name().to_string_lossy()))
            .filter(|p| util::is_store_root(p) && path_is_dir_nofollow(p))
            .collect();
        v.sort();
        v.into_iter().next()
    }

    #[test]
    fn symlink_into_store_binds_its_root() {
        let Some(root) = some_store_dir() else {
            crate::test_skip("no directory in /nix/store");
            return;
        };
        let d = tmpdir("storelink");
        std::os::unix::fs::symlink(&root, format!("{}/hm", d)).unwrap();
        let mut e = Exports::new(vec![]);
        // a direct grant of the store stays refused, naming flatnix
        match e.add_path_expose(FsMode::ReadOnly, &root) {
            Err(ExportError::NotMountable(m)) => assert!(m.contains("reserved by flatnix"), "{}", m),
            r => panic!("{:?}", r),
        }
        // a granted link into it records the root and keeps the link
        e.add_path_expose(FsMode::ReadWrite, &format!("{}/hm", d)).unwrap();
        assert_eq!(e.store_roots, vec![root.clone()]);
        let mut bw = Bwrap::new(true);
        e.append_bwrap_args(&mut bw, None);
        let s = bw.render_dry().join(" ");
        let rel = util::make_relative(&d, &root);
        assert!(s.contains(&format!("--symlink {} {}/hm", rel, d)), "{}", s);
        assert!(!s.contains(&format!("--bind {}", root)), "{}", s);
        // hiding never pulls the store in
        let mut e2 = Exports::new(vec![]);
        let _ = e2.add_path_tmpfs(&format!("{}/hm", d));
        assert!(e2.store_roots.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn expose_from_fd() {
        let d = tmpdir("fd");
        std::fs::create_dir_all(format!("{}/p/sub", d)).unwrap();
        std::fs::create_dir_all(format!("{}/other", d)).unwrap();
        std::os::unix::fs::symlink(format!("{}/other", d), format!("{}/swapped", d)).unwrap();
        let p = format!("{}/p", d);
        let fd = util::open_fd(&p, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0).unwrap();
        let mut e = Exports::new(vec![]);
        e.add_path_expose_fd(FsMode::ReadWrite, &p, "project-root", Some(fd))
            .unwrap();
        e.add_path_expose(FsMode::ReadOnly, &format!("{}/sub", p)).unwrap();
        let mut bw = Bwrap::new(true);
        e.append_bwrap_args(&mut bw, None);
        let s = bw.render_dry().join(" ");
        // the source is the fd, in the export's place (before what is below it)
        let at = s.find(&format!("--bind-fd {{fd:project-root}} {}", p)).expect(&s);
        assert!(
            at < s.find(&format!("--ro-bind {0}/sub {0}/sub", p)).expect(&s),
            "{}",
            s
        );
        assert!(!s.contains(&format!("--bind {0} {0}", p)), "{}", s);
        // a path that is a symbolic link by now is refused
        let mut e = Exports::new(vec![]);
        assert!(e
            .add_path_expose_fd(FsMode::ReadWrite, &format!("{}/swapped", d), "project-root", None)
            .is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn hide_uses_dir_or_tmpfs() {
        let d = tmpdir("hide");
        std::fs::create_dir_all(format!("{}/a/b", d)).unwrap();
        std::fs::create_dir_all(format!("{}/c", d)).unwrap();
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadWrite, &format!("{}/a", d)).unwrap();
        e.add_path_tmpfs(&format!("{}/a/b", d)).unwrap();
        e.add_path_tmpfs(&format!("{}/c", d)).unwrap();
        let mut bw = Bwrap::new(true);
        e.append_bwrap_args(&mut bw, None);
        let s = bw.render_dry().join(" ");
        assert!(s.contains(&format!("--tmpfs {}/a/b", d)), "{}", s);
        assert!(s.contains(&format!("--dir {}/c", d)), "{}", s);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn host_root_masks_guarded_runtime_dirs() {
        let d = tmpdir("hostroot");
        std::fs::create_dir_all(format!("{}/.flatpak", d)).unwrap();
        std::fs::create_dir_all(format!("{}/.dbus-proxy", d)).unwrap();
        let guard = vec![
            format!("{}/.flatpak", d),
            format!("{}/.dbus-proxy", d),
            format!("{}/.flatpak-helper", d), // missing: never created via tmpfs
        ];
        let mut e = Exports::new(guard);
        e.host_root = FsMode::ReadWrite as i32;
        let mut bw = Bwrap::new(true);
        e.append_bwrap_args(&mut bw, None);
        let s = bw.render_dry().join(" ");
        assert!(s.contains("--bind / /run/host/root"), "{}", s);
        assert!(s.contains(&format!("--tmpfs /run/host/root{}/.flatpak", d)), "{}", s);
        assert!(s.contains(&format!("--tmpfs /run/host/root{}/.dbus-proxy", d)), "{}", s);
        assert!(!s.contains(".flatpak-helper"), "{}", s);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What the launch hides depends on what the exports make visible: the
    /// runtime override directory (and ~/.var/cli, ~/.var/app) are masked
    /// exactly when a grant reaches them (run/mod.rs export_context).
    #[test]
    fn visibility_follows_the_grants() {
        let d = tmpdir("visible");
        let home = format!("{}/home", d);
        let ov = format!("{}/.local/share/flatnix/overrides", home);
        std::fs::create_dir_all(&ov).unwrap();
        std::fs::create_dir_all(format!("{}/Downloads", home)).unwrap();
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadWrite, &home).unwrap();
        assert!(e.path_is_visible(&ov));
        e.add_path_tmpfs(&ov).unwrap();
        assert!(!e.path_is_visible(&ov));
        assert!(!e.path_is_visible(&format!("{}/x", ov)));
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadWrite, &format!("{}/Downloads", home))
            .unwrap();
        assert!(e.path_is_visible(&format!("{}/Downloads", home)));
        assert!(!e.path_is_visible(&ov));
        assert!(!e.path_is_visible(&home));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A hidden directory stays hidden: every parent the sandbox can
    /// write is bound over itself before the mask, so that it cannot be
    /// renamed to plant a fresh directory at the hidden path on the host
    /// (a parent of a mount point is not busy, the mount point is).
    #[test]
    fn hidden_dirs_pin_their_writable_parents() {
        let d = tmpdir("pin");
        let home = format!("{}/home", d);
        let share = format!("{}/.local/share", home);
        let ov = format!("{}/flatnix/overrides", share);
        std::fs::create_dir_all(&ov).unwrap();
        let args = |e: &mut Exports| {
            let mut bw = Bwrap::new(true);
            e.append_bwrap_args(&mut bw, None);
            bw.render_dry()
        };
        let pos = |a: &[String], op: &str, p: &str| {
            a.windows(3)
                .position(|w| w[0] == op && w[1] == p && w[2] == p)
                .or_else(|| a.windows(2).position(|w| w[0] == op && w[1] == p))
        };
        // home writable: .local, .local/share and flatnix pinned, then the mask
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadWrite, &home).unwrap();
        e.add_path_hidden(&ov).unwrap();
        e.pin_hidden().unwrap();
        let a = args(&mut e);
        let mask = pos(&a, "--tmpfs", &ov).unwrap_or_else(|| panic!("{:?}", a));
        let mut last = pos(&a, "--bind", &home).unwrap();
        for p in [format!("{}/.local", home), share.clone(), format!("{}/flatnix", share)] {
            let i = pos(&a, "--bind", &p).unwrap_or_else(|| panic!("{} not pinned: {:?}", p, a));
            assert!(last < i && i < mask, "{} out of order: {:?}", p, a);
            last = i;
        }
        // the effective modes did not change
        assert_eq!(e.path_get_mode(&share), FsMode::ReadWrite);
        assert!(!e.path_is_visible(&ov));
        // a grant of the data directory itself: only what is below it
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadWrite, &share).unwrap();
        e.add_path_hidden(&ov).unwrap();
        e.pin_hidden().unwrap();
        let a = args(&mut e).join(" ");
        assert!(a.contains(&format!("--bind {0}/flatnix {0}/flatnix", share)), "{}", a);
        assert!(!a.contains(&format!("--bind {0}/.local {0}/.local ", home)), "{}", a);
        // read-only parents cannot be renamed: nothing to pin; a read-only
        // grant below a writable one is left alone
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadOnly, &home).unwrap();
        e.add_path_hidden(&ov).unwrap();
        e.pin_hidden().unwrap();
        let a = args(&mut e).join(" ");
        assert!(!a.contains("--bind "), "{}", a);
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadWrite, &home).unwrap();
        e.add_path_expose(FsMode::ReadOnly, &format!("{}/.local", home))
            .unwrap();
        e.add_path_hidden(&ov).unwrap();
        e.pin_hidden().unwrap();
        let a = args(&mut e).join(" ");
        assert!(a.contains(&format!("--ro-bind {0}/.local {0}/.local", home)), "{}", a);
        assert!(!a.contains(&format!("--bind {0} {0}", share)), "{}", a);
        // not visible at all: nothing pinned
        let mut e = Exports::new(vec![]);
        e.add_path_hidden(&ov).unwrap();
        e.pin_hidden().unwrap();
        let a = args(&mut e).join(" ");
        assert!(!a.contains("--bind "), "{}", a);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Below a host-root grant the hidden directories are masked as well,
    /// and where it is writable their parents are pinned (all pins before
    /// any mask).
    #[test]
    fn hidden_dirs_stay_hidden_below_host_root() {
        let d = tmpdir("pinroot");
        let ov = format!("{}/home/.local/share/flatnix/overrides", d);
        let other = format!("{}/home/.var/app", d);
        std::fs::create_dir_all(&ov).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        for mode in [FsMode::ReadWrite, FsMode::ReadOnly] {
            let mut e = Exports::new(vec![]);
            e.host_root = mode as i32;
            e.add_path_hidden(&other).unwrap();
            e.hide_below_host_root(&ov);
            e.hide_below_host_root(&format!("{}/missing", d));
            e.pin_hidden().unwrap();
            let mut bw = Bwrap::new(true);
            e.append_bwrap_args(&mut bw, None);
            let a = bw.render_dry();
            let s = a.join(" ");
            let tmpfs: Vec<usize> = a
                .iter()
                .enumerate()
                .filter(|(_, x)| *x == "--tmpfs")
                .map(|(i, _)| i)
                .collect();
            for h in [&ov, &other] {
                assert!(s.contains(&format!("--tmpfs /run/host/root{}", h)), "{}", s);
            }
            assert!(!s.contains("missing"), "{}", s);
            let pin = |p: &str| format!("--bind {0} /run/host/root{0}", p);
            if mode == FsMode::ReadWrite {
                let mut prev = 0;
                for p in [
                    format!("{}/home", d),
                    format!("{}/home/.local", d),
                    format!("{}/home/.local/share/flatnix", d),
                    format!("{}/home/.var", d),
                ] {
                    let i = s.find(&pin(&p)).unwrap_or_else(|| panic!("{} not pinned: {}", p, s));
                    assert!(i > prev, "{}", s);
                    prev = i;
                }
                let last_pin = a.iter().rposition(|x| x == "--bind").unwrap();
                assert!(
                    tmpfs
                        .iter()
                        .filter(|i| a[*i + 1].contains("/home/"))
                        .all(|i| *i > last_pin),
                    "{}",
                    s
                );
            } else {
                assert!(!s.contains(&pin(&format!("{}/home", d))), "{}", s);
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A missing path below a grant is visible only where the app could
    /// create it (Flatpak's flatpak_exports_path_get_mode).
    #[test]
    fn missing_paths_only_below_writable_grants() {
        let d = tmpdir("missing");
        let home = format!("{}/home", d);
        std::fs::create_dir_all(&home).unwrap();
        let missing = format!("{}/missing", home);
        let mut ro = Exports::new(vec![]);
        ro.add_path_expose(FsMode::ReadOnly, &home).unwrap();
        assert_eq!(ro.path_get_mode(&home), FsMode::ReadOnly);
        assert_eq!(ro.path_get_mode(&missing), FsMode::None);
        assert_eq!(ro.path_get_mode(&format!("{}/a/b", missing)), FsMode::None);
        let mut rw = Exports::new(vec![]);
        rw.add_path_expose(FsMode::ReadWrite, &home).unwrap();
        assert_eq!(rw.path_get_mode(&missing), FsMode::ReadWrite);
        // only the last component may be missing
        assert_eq!(rw.path_get_mode(&format!("{}/a/b", missing)), FsMode::None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tmp_dirs_never_exported_as_symlinks() {
        assert!(never_export_as_symlink("/tmp"));
        assert!(never_export_as_symlink("/var/tmp"));
        assert!(!never_export_as_symlink("/tmp/x"));
        assert!(!never_export_as_symlink("/var"));
        assert!(!never_export_as_symlink("/home/u/tmp"));
    }

    /// The mode lookup follows at most 40 links (ELOOP), like Flatpak's.
    #[test]
    fn symlink_chains_end_after_40_links() {
        let d = tmpdir("chain");
        let c = format!("{}/c", d);
        std::fs::create_dir_all(format!("{}/real", c)).unwrap();
        // l0 -> l1 -> ... -> l40 -> real
        for i in 0..=40 {
            let next = if i == 40 {
                format!("{}/real", c)
            } else {
                format!("{}/l{}", c, i + 1)
            };
            std::os::unix::fs::symlink(next, format!("{}/l{}", c, i)).unwrap();
        }
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadWrite, &c).unwrap();
        assert_eq!(e.path_get_mode(&format!("{}/real", c)), FsMode::ReadWrite);
        // 40 links: still resolved
        assert_eq!(e.path_get_mode(&format!("{}/l1", c)), FsMode::ReadWrite);
        // 41 links: not
        assert_eq!(e.path_get_mode(&format!("{}/l0", c)), FsMode::None);
        assert!(!e.path_is_visible(&format!("{}/l0", c)));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The runtime-directory guard: flatnix's own .flatnix (the proxies'
    /// sockets, instance data) is masked below a host-root grant, and no
    /// grant reaches it, as Flatpak's .flatpak.
    #[test]
    fn guard_covers_the_flatnix_runtime_dir() {
        let d = tmpdir("flatnixguard");
        std::fs::create_dir_all(format!("{}/.flatnix/proxy", d)).unwrap();
        let guard = vec![format!("{}/.flatnix", d)];
        let mut e = Exports::new(guard.clone());
        e.host_root = FsMode::ReadOnly as i32;
        let mut bw = Bwrap::new(true);
        e.append_bwrap_args(&mut bw, None);
        let s = bw.render_dry().join(" ");
        assert!(s.contains(&format!("--tmpfs /run/host/root{}/.flatnix", d)), "{}", s);
        let mut e = Exports::new(guard);
        assert!(e
            .add_path_expose(FsMode::ReadOnly, &format!("{}/.flatnix/proxy", d))
            .is_err());
        assert!(e.add_path_expose(FsMode::ReadOnly, &d).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
