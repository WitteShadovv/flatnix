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

use std::collections::HashMap;
use std::os::fd::OwnedFd;

use super::bwrap::{Bwrap, FdSource};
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
}

impl ExportError {
    pub fn msg(&self) -> &str {
        match self {
            ExportError::NotFound(m) | ExportError::NotMountable(m) | ExportError::Other(m) => m,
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

/// `check_if_autofs_works`: open the directory in a child with a 200 ms
/// timeout, so a hanging automount cannot block the launch.
fn check_if_autofs_works(path: &str) -> bool {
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
        let res = libc::poll(&mut pfd, 1, 200);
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
                    bw.add_fd_arg(if ro { "--ro-bind-fd" } else { "--bind-fd" }, &role, src, Some(path));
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
            if self.host_root == FsMode::ReadWrite as i32 {
                let mut pins: Vec<String> = hidden.iter().flat_map(|h| parent_dirs(h)).collect();
                pins.sort();
                pins.dedup();
                for p in pins {
                    bw.add(&["--bind", &p, &format!("/run/host/root{}", p)]);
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

    /// `_exports_path_expose`.
    fn expose(&mut self, mode: i32, path: &str, level: u32) -> Result<(), ExportError> {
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
        if sfs.f_type as i64 == AUTOFS_SUPER_MAGIC && !check_if_autofs_works(path) {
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
                    self.expose(mode, &new_target, level + 1)?;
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
        self.do_export_path(&canonical, mode);
        Ok(())
    }

    pub fn add_path_expose(&mut self, mode: FsMode, path: &str) -> Result<(), ExportError> {
        self.expose(mode as i32, path, 0)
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
    /// is hidden, and its parents pinned, the same way. Call it after the
    /// grants: the parents are pinned by what the grants make writable.
    pub fn add_path_hidden(&mut self, path: &str) -> Result<(), ExportError> {
        self.add_path_tmpfs(path)?;
        let Some(real) = util::realpath(path).filter(|r| path_is_dir_nofollow(r)) else {
            return Ok(());
        };
        for parent in parent_dirs(&real) {
            if !self.hash.contains_key(&parent)
                && self.path_get_mode(&parent) == FsMode::ReadWrite
                && path_is_dir_nofollow(&parent)
            {
                self.expose(FsMode::ReadWrite as i32, &parent, 0)?;
            }
        }
        if !self.hidden.contains(&real) {
            self.hidden.push(real);
        }
        Ok(())
    }

    /// [+] Hide `path` below /run/host/root only (where the sandbox does
    /// not see it at its own path).
    pub fn hide_below_host_root(&mut self, path: &str) {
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
        let a = args(&mut e).join(" ");
        assert!(a.contains(&format!("--bind {0}/flatnix {0}/flatnix", share)), "{}", a);
        assert!(!a.contains(&format!("--bind {0}/.local {0}/.local ", home)), "{}", a);
        // read-only parents cannot be renamed: nothing to pin; a read-only
        // grant below a writable one is left alone
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadOnly, &home).unwrap();
        e.add_path_hidden(&ov).unwrap();
        let a = args(&mut e).join(" ");
        assert!(!a.contains("--bind "), "{}", a);
        let mut e = Exports::new(vec![]);
        e.add_path_expose(FsMode::ReadWrite, &home).unwrap();
        e.add_path_expose(FsMode::ReadOnly, &format!("{}/.local", home))
            .unwrap();
        e.add_path_hidden(&ov).unwrap();
        let a = args(&mut e).join(" ");
        assert!(a.contains(&format!("--ro-bind {0}/.local {0}/.local", home)), "{}", a);
        assert!(!a.contains(&format!("--bind {0} {0}", share)), "{}", a);
        // not visible at all: nothing pinned
        let mut e = Exports::new(vec![]);
        e.add_path_hidden(&ov).unwrap();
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
