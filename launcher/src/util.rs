// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Path and fd helpers. Several functions are ports of Flatpak's
//! common/flatpak-utils{,-base}.c and common/flatpak-exports.c:
//   Copyright © 2014-2019 Red Hat, Inc
//   Authors: Alexander Larsson <alexl@redhat.com>

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// Error type shared by the launcher: a message plus the exit code that
/// `flatnix-run` should use (interfaces.md 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: i32,
    pub msg: String,
}

pub const EXIT_USAGE: i32 = 125;
pub const EXIT_SETUP: i32 = 126;
pub const EXIT_NOTFOUND: i32 = 127;

impl Error {
    pub fn usage(msg: impl Into<String>) -> Self {
        Error {
            code: EXIT_USAGE,
            msg: msg.into(),
        }
    }
    pub fn setup(msg: impl Into<String>) -> Self {
        Error {
            code: EXIT_SETUP,
            msg: msg.into(),
        }
    }
    pub fn notfound(msg: impl Into<String>) -> Self {
        Error {
            code: EXIT_NOTFOUND,
            msg: msg.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// `flatpak_has_path_prefix`: `/a/prefix` matches `/a/prefix/foo` but not
/// `/a/prefixfoo`; runs of slashes are equivalent to one.
pub fn has_path_prefix(s: &str, prefix: &str) -> bool {
    let s = s.as_bytes();
    let p = prefix.as_bytes();
    let (mut i, mut j) = (0usize, 0usize);
    loop {
        while i < s.len() && s[i] == b'/' {
            i += 1;
        }
        while j < p.len() && p[j] == b'/' {
            j += 1;
        }
        if j == p.len() {
            return true;
        }
        while j < p.len() && p[j] != b'/' {
            if i >= s.len() || s[i] != p[j] {
                return false;
            }
            i += 1;
            j += 1;
        }
        if i < s.len() && s[i] != b'/' {
            return false;
        }
    }
}

/// `g_canonicalize_filename` for absolute paths (what
/// `flatpak_canonicalize_filename` boils down to): purely syntactic removal
/// of `.`, `..` and repeated slashes. Never touches the filesystem.
pub fn canonicalize_filename(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        match comp {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    let mut s = String::with_capacity(path.len());
    for c in &out {
        s.push('/');
        s.push_str(c);
    }
    if s.is_empty() {
        s.push('/');
    }
    s
}

/// `g_build_filename` with two elements (the only way it is used here):
/// join with exactly one separator between them.
pub fn build_filename(a: &str, b: &str) -> String {
    if b.is_empty() {
        return a.to_string();
    }
    if a.is_empty() {
        return b.to_string();
    }
    let a2 = a.trim_end_matches('/');
    let b2 = b.trim_start_matches('/');
    if a2.is_empty() {
        format!("/{}", b2)
    } else if b2.is_empty() {
        a2.to_string()
    } else {
        format!("{}/{}", a2, b2)
    }
}

/// `g_path_get_dirname`.
pub fn dirname(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        None => ".".to_string(),
        Some(0) => "/".to_string(),
        Some(i) => {
            let d = trimmed[..i].trim_end_matches('/');
            if d.is_empty() {
                "/".to_string()
            } else {
                d.to_string()
            }
        }
    }
}

/// `g_path_get_basename`.
pub fn basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return if path.is_empty() { ".".into() } else { "/".into() };
    }
    match trimmed.rfind('/') {
        None => trimmed.to_string(),
        Some(i) => trimmed[i + 1..].to_string(),
    }
}

/// `flatpak_readlink`.
pub fn readlink(path: &str) -> Option<String> {
    std::fs::read_link(path)
        .ok()
        .and_then(|p| p.to_str().map(|s| s.to_string()))
}

/// `readlinkat(dirfd, name)`: the target of the symlink `name` below
/// `dirfd` (never followed), if it is one and the target is UTF-8.
pub fn readlink_at(dirfd: RawFd, name: &str) -> Option<String> {
    let c = CString::new(name).ok()?;
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: valid pointers; the length is the buffer's.
    let n = unsafe { libc::readlinkat(dirfd, c.as_ptr(), buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if n < 0 || n as usize >= buf.len() {
        return None;
    }
    buf.truncate(n as usize);
    String::from_utf8(buf).ok()
}

/// `flatpak_resolve_link`: one level of symlink, relative targets are
/// interpreted relative to the link's directory (not canonicalized).
pub fn resolve_link(path: &str) -> Option<String> {
    let link = readlink(path)?;
    if link.starts_with('/') {
        return Some(link);
    }
    Some(build_filename(&dirname(path), &link))
}

/// `make_relative` from flatpak-exports.c.
pub fn make_relative(base: &str, path: &str) -> String {
    let mut s = String::new();
    let b = base.as_bytes();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && b[i] == b'/' {
            i += 1;
        }
        if i < b.len() {
            s.push_str("../");
        }
        while i < b.len() && b[i] != b'/' {
            i += 1;
        }
    }
    s.push_str(path.trim_start_matches('/'));
    s
}

/// `flatpak_strip_trailing_slashes`.
pub fn strip_trailing_slashes(path: &str) -> Option<String> {
    let t = path.trim_end_matches('/');
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// `flatpak_validate_path_characters`: valid UTF-8 (guaranteed by &str) and
/// only characters for which `g_unichar_isgraph` is true, or spaces. That
/// refuses controls, but also format characters (soft hyphen, zero-width
/// and bidirectional controls), other space separators (no-break,
/// ideographic) and unassigned code points (`unichar`, from GLib's tables).
pub fn validate_path_characters(path: &str) -> std::result::Result<(), String> {
    for c in path.chars() {
        if c != ' ' && !crate::unichar::is_graph(c) {
            return Err(format!("Non-graphical character U+{:04X} in path {:?}", c as u32, path));
        }
    }
    Ok(())
}

/// realpath(3) returning a String.
pub fn realpath(path: &str) -> Option<String> {
    std::fs::canonicalize(path)
        .ok()
        .and_then(|p| p.to_str().map(|s| s.to_string()))
}

/// Store root `/nix/store/<hash>-<name>` of an absolute store path.
pub fn store_root(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/nix/store/")?;
    let first = rest.split('/').next()?;
    if is_store_basename(first) {
        Some(format!("/nix/store/{}", first))
    } else {
        None
    }
}

/// `^[0-9a-df-np-sv-z]{32}-[^/]+$` (nix base32 hash + name).
pub fn is_store_basename(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 34 || b[32] != b'-' {
        return false;
    }
    for &c in &b[..32] {
        let ok = c.is_ascii_digit() || (c.is_ascii_lowercase() && !matches!(c, b'e' | b'o' | b'u' | b't'));
        if !ok {
            return false;
        }
    }
    !s[33..].contains('/') && !s[33..].contains('\0') && !s[33..].contains('\n')
}

/// True for an exact store root `/nix/store/<hash>-<name>`.
pub fn is_store_root(path: &str) -> bool {
    match path.strip_prefix("/nix/store/") {
        Some(rest) => is_store_basename(rest),
        None => false,
    }
}

pub fn cstr(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| Error::usage(format!("string contains NUL: {:?}", s)))
}

pub fn cpath(p: &Path) -> Result<CString> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| Error::usage(format!("path contains NUL: {:?}", p)))
}

pub fn errno() -> i32 {
    io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

pub fn strerror(e: i32) -> String {
    io::Error::from_raw_os_error(e).to_string()
}

/// [+] The limit of open files a launch was started with, while a higher one
/// is in force. Each path a sandbox protects is an open file until bwrap has
/// mounted it, so a launch can need more than the usual 1024.
pub struct FileLimit(libc::rlimit);

impl FileLimit {
    /// More than bwrap takes arguments for.
    const ENOUGH: libc::rlim_t = 16384;

    /// Raise the soft limit as far as a launch can need it. `None` if it is
    /// that high or cannot be raised.
    pub fn raise() -> Option<FileLimit> {
        // SAFETY: plain syscalls on a local struct.
        unsafe {
            let mut old: libc::rlimit = std::mem::zeroed();
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut old) != 0 {
                return None;
            }
            let new = libc::rlimit {
                rlim_cur: old.rlim_max.min(Self::ENOUGH),
                rlim_max: old.rlim_max,
            };
            (new.rlim_cur > old.rlim_cur && libc::setrlimit(libc::RLIMIT_NOFILE, &new) == 0).then(|| FileLimit(old))
        }
    }

    /// The program that inherits `fds` opens files of its own, below the
    /// limit it gets back: when they would leave it few numbers there, move
    /// them above it.
    pub fn make_room(&self, fds: &mut [OwnedFd]) -> io::Result<()> {
        const ROOM: libc::rlim_t = 128;
        if fds.len() as libc::rlim_t + ROOM <= self.0.rlim_cur {
            return Ok(());
        }
        for fd in fds {
            // SAFETY: a new descriptor, owned here. The old one is closed.
            *fd = unsafe {
                match libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, self.0.rlim_cur as libc::c_int) {
                    n if n >= 0 => OwnedFd::from_raw_fd(n),
                    _ => return Err(io::Error::last_os_error()),
                }
            };
        }
        Ok(())
    }
}

/// Puts the old limit back. Files above it stay open.
impl Drop for FileLimit {
    fn drop(&mut self) {
        // SAFETY: plain syscall on a local struct.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &self.0) };
    }
}

/// Write `data` into a sealed memfd (`flatpak_buffer_to_sealed_memfd_or_tmpfile`).
/// The fd is O_CLOEXEC; callers clear that flag for fds that bwrap needs.
pub fn sealed_memfd(name: &str, data: &[u8]) -> io::Result<OwnedFd> {
    let cname = CString::new(name).unwrap_or_else(|_| CString::new("flatnix").unwrap());
    // SAFETY: valid C string, flags are constants.
    let fd = unsafe { libc::memfd_create(cname.as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd was just returned by memfd_create and is owned by us.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: plain syscalls on an fd we own.
    unsafe {
        if libc::ftruncate(fd, data.len() as libc::off_t) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    write_all(fd, data)?;
    // SAFETY: as above.
    unsafe {
        if libc::lseek(fd, 0, libc::SEEK_SET) < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(
            fd,
            libc::F_ADD_SEALS,
            libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL,
        ) < 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(owned)
}

pub fn write_all(fd: RawFd, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        // SAFETY: data points to valid memory of the given length.
        let n = unsafe { libc::write(fd, data.as_ptr() as *const libc::c_void, data.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        data = &data[n as usize..];
    }
    Ok(())
}

pub fn set_cloexec(fd: RawFd, on: bool) -> io::Result<()> {
    // SAFETY: fcntl on an fd; flags are constants.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        let nf = if on {
            flags | libc::FD_CLOEXEC
        } else {
            flags & !libc::FD_CLOEXEC
        };
        if libc::fcntl(fd, libc::F_SETFD, nf) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// open(2) wrapper returning an OwnedFd. `flags` should include O_CLOEXEC.
pub fn open_fd(path: &str, flags: i32, mode: u32) -> io::Result<OwnedFd> {
    let c = CString::new(path).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: valid C string.
    let fd = unsafe { libc::open(c.as_ptr(), flags, mode as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fresh fd we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub fn openat_fd(dirfd: RawFd, path: &str, flags: i32, mode: u32) -> io::Result<OwnedFd> {
    let c = CString::new(path).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: valid C string, dirfd provided by caller.
    let fd = unsafe { libc::openat(dirfd, c.as_ptr(), flags, mode as libc::c_uint) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fresh fd we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Open the absolute path `path` without following a symlink in any of its
/// components: each directory is opened with O_NOFOLLOW below the one
/// before, and the last component with `flags | O_NOFOLLOW | O_CLOEXEC`
/// (with O_PATH a final symlink is opened itself; the caller fstat()s the
/// result). `.`, `..` and empty components are refused, so the fd refers to
/// the file that is at `path` now, whatever `path` resolved to earlier
/// (the check-then-mount race of a path bind).
pub fn open_no_symlinks(path: &str, flags: i32) -> io::Result<OwnedFd> {
    let rest = path
        .strip_prefix('/')
        .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
    let comps: Vec<&str> = rest.split('/').collect();
    if comps.iter().any(|c| c.is_empty() || *c == "." || *c == "..") {
        return Err(io::Error::from_raw_os_error(libc::EINVAL));
    }
    let mut cur = open_fd("/", libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)?;
    let last = comps.len() - 1;
    for (i, c) in comps.iter().enumerate() {
        let f = if i == last {
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC
        } else {
            libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC
        };
        cur = openat_fd(cur.as_raw_fd(), c, f, 0)?;
    }
    Ok(cur)
}

/// fstat(2).
pub fn fstat(fd: RawFd) -> Option<libc::stat> {
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer; an invalid fd only makes fstat fail.
    if unsafe { libc::fstat(fd, &mut st) } == 0 {
        Some(st)
    } else {
        None
    }
}

/// lstat-like file type query.
pub fn lstat(path: &str) -> Option<libc::stat> {
    let c = CString::new(path).ok()?;
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointers.
    if unsafe { libc::lstat(c.as_ptr(), &mut st) } == 0 {
        Some(st)
    } else {
        None
    }
}

/// lstat, with the errno on failure (`lstat` maps every failure to None).
pub fn lstat_errno(path: &str) -> std::result::Result<libc::stat, i32> {
    let c = CString::new(path).map_err(|_| libc::EINVAL)?;
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointers.
    if unsafe { libc::lstat(c.as_ptr(), &mut st) } == 0 {
        Ok(st)
    } else {
        Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO))
    }
}

pub fn stat(path: &str) -> Option<libc::stat> {
    let c = CString::new(path).ok()?;
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointers.
    if unsafe { libc::stat(c.as_ptr(), &mut st) } == 0 {
        Some(st)
    } else {
        None
    }
}

/// fstatat(AT_SYMLINK_NOFOLLOW) says `name` below `dirfd` is a symlink.
pub fn lstat_at_is_symlink(dirfd: RawFd, name: &str) -> bool {
    let Ok(c) = CString::new(name) else { return false };
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointers.
    unsafe {
        libc::fstatat(dirfd, c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) == 0
            && (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
    }
}

pub fn is_type(st: &libc::stat, t: libc::mode_t) -> bool {
    (st.st_mode & libc::S_IFMT) == t
}

/// `g_file_test (path, G_FILE_TEST_EXISTS)`.
pub fn exists(path: &str) -> bool {
    stat(path).is_some()
}

/// `g_file_test (path, G_FILE_TEST_IS_DIR)` (follows symlinks).
pub fn is_dir(path: &str) -> bool {
    stat(path).map(|s| is_type(&s, libc::S_IFDIR)).unwrap_or(false)
}

/// A pipe, both ends O_CLOEXEC: (read, write).
pub fn pipe_cloexec() -> std::io::Result<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)> {
    use std::os::fd::FromRawFd;
    let mut p = [0 as libc::c_int; 2];
    // SAFETY: p is a valid 2-element array.
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: fresh fds from pipe2.
    Ok(unsafe {
        (
            std::os::fd::OwnedFd::from_raw_fd(p[0]),
            std::os::fd::OwnedFd::from_raw_fd(p[1]),
        )
    })
}

pub fn is_regular(path: &str) -> bool {
    stat(path).map(|s| is_type(&s, libc::S_IFREG)).unwrap_or(false)
}

pub fn is_socket(path: &str) -> bool {
    stat(path).map(|s| is_type(&s, libc::S_IFSOCK)).unwrap_or(false)
}

/// Whether `path` is a file with an execute permission.
pub fn is_executable(path: &str) -> bool {
    stat(path).is_some_and(|s| is_type(&s, libc::S_IFREG) && s.st_mode & 0o111 != 0)
}

/// Whether this process may read `path`.
pub fn may_read(path: &str) -> bool {
    // SAFETY: valid C string.
    CString::new(path).is_ok_and(|c| unsafe { libc::access(c.as_ptr(), libc::R_OK) == 0 })
}

pub fn access_rx(path: &str) -> bool {
    match CString::new(path) {
        // SAFETY: valid C string.
        Ok(c) => unsafe { libc::access(c.as_ptr(), libc::R_OK | libc::X_OK) == 0 },
        Err(_) => false,
    }
}

/// Whether this process may create or rename entries in directory `path`,
/// or why not.
pub fn may_write(path: &str) -> io::Result<()> {
    let c = CString::new(path)?;
    // SAFETY: valid C string.
    match unsafe { libc::access(c.as_ptr(), libc::W_OK) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// [+] True if this user can write `path`, or owns it and so can allow it
/// with chmod. On a read-only mount chmod fails too.
pub fn can_become_writable(path: &str) -> bool {
    if may_write(path).is_ok() {
        return true;
    }
    let Ok(fd) = open_fd(path, libc::O_PATH | libc::O_CLOEXEC, 0) else {
        return false;
    };
    // SAFETY: geteuid has no preconditions.
    fstat(fd.as_raw_fd()).is_some_and(|s| s.st_uid == unsafe { libc::geteuid() })
        && !crate::spawn::sys::fd_on_readonly_mount(fd.as_raw_fd()).unwrap_or(false)
}

/// [+] Whether something is mounted at `path`. A mount point cannot be
/// renamed or removed, whoever can write the directory above it.
pub fn is_mount_point(path: &str) -> bool {
    let Ok(c) = CString::new(path) else { return false };
    let flags = libc::AT_SYMLINK_NOFOLLOW | libc::AT_NO_AUTOMOUNT;
    // SAFETY: zeroed statx is a valid out-parameter.
    let mut st: libc::statx = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointers.
    let r = unsafe { libc::statx(libc::AT_FDCWD, c.as_ptr(), flags, 0, &mut st) };
    r == 0 && st.stx_attributes & libc::STATX_ATTR_MOUNT_ROOT as u64 != 0
}

/// mkdir -p with mode for newly created components.
pub fn mkdir_p(path: &str, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(mode).create(path)
}

pub fn os(s: &str) -> &OsStr {
    OsStr::new(s)
}

/// Read a NUL-free text file.
pub fn read_to_string(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Whether `c` could hide or forge text on a terminal: a control character
/// (escape sequences start with one) or one that changes the direction of
/// the text around it.
pub fn hides_text(c: char) -> bool {
    c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `msg` for one line of output, with such characters escaped (`\u{1b}`,
/// `\n`): paths and link targets in it may be an app's choice.
pub fn one_line(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    for c in msg.chars() {
        if hides_text(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

/// The number of characters to add, drop or change to get from `a` to `b`.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Shell-style quoting used for debug output only.
pub fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_./:=@%+,{}".contains(&c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Random u32 from getrandom(2).
pub fn random_u32() -> u32 {
    let mut buf = [0u8; 4];
    loop {
        // SAFETY: buf is valid for 4 bytes.
        let n = unsafe { libc::getrandom(buf.as_mut_ptr() as *mut libc::c_void, 4, 0) };
        if n == 4 {
            break;
        }
        if n < 0 && errno() == libc::EINTR {
            continue;
        }
        // Fall back to time-based entropy (never expected on Linux >= 3.17).
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32))
            .unwrap_or(0);
        // SAFETY: getpid has no preconditions.
        return t ^ (unsafe { libc::getpid() } as u32).rotate_left(16);
    }
    u32::from_ne_bytes(buf)
}

/// Whether `path` is a unix socket that accepts a connection now: a
/// server (a compositor, the D-Bus proxy) listens on it. The connect is
/// non-blocking, so a listener that accepts nothing cannot hang the
/// caller. A socket file whose listener is gone (ECONNREFUSED), a missing
/// path or a file of another type is not live. Nothing is sent; the
/// connection is closed at once.
pub fn accepts_connect(path: &str) -> bool {
    if path.len() > UNIX_PATH_MAX || !is_socket(path) {
        return false;
    }
    // SAFETY: socket(2).
    let raw = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if raw < 0 {
        return false;
    }
    // SAFETY: a fresh fd we own; closed when dropped.
    let _fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: an all-zero sockaddr_un is valid.
    let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (i, c) in path.bytes().enumerate() {
        sa.sun_path[i] = c as libc::c_char;
    }
    // SAFETY: valid sockaddr of the given size.
    let r = unsafe {
        libc::connect(
            raw,
            &sa as *const _ as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
        )
    };
    if r == 0 {
        return true;
    }
    // A full backlog: someone listens.
    matches!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EAGAIN) | Some(libc::EINPROGRESS)
    )
}

/// Longest filesystem path usable as an `AF_UNIX` address: `sun_path`
/// (108 bytes on Linux) minus the terminating NUL.
pub const UNIX_PATH_MAX: usize = {
    // SAFETY: an all-zero sockaddr_un is valid; only its size is used.
    let sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    sa.sun_path.len() - 1
};

/// Fail with a setup error (exit 126) if `path` does not fit in
/// `sun_path`. Without this check xdg-dbus-proxy silently truncates the
/// address and bwrap later fails with "Can't find source path".
/// `what` names the socket in the message.
pub fn check_unix_socket_path(what: &str, path: &str) -> Result<()> {
    if path.len() <= UNIX_PATH_MAX {
        return Ok(());
    }
    Err(Error::setup(format!(
        "{} path {} is {} bytes, longer than the {}-byte limit for unix socket \
         addresses (sun_path). Use a shorter XDG_RUNTIME_DIR",
        what,
        path,
        path.len(),
        UNIX_PATH_MAX
    )))
}

/// Remove a directory tree, best effort. When a plain removal fails
/// (a directory in it lacks write or search permission for its owner, as
/// a Go module cache does, or the app chmod-ed it), give every directory
/// in the tree u+rwx and try again. Modes are changed without following
/// symlinks (fchmodat with AT_SYMLINK_NOFOLLOW, then openat with
/// O_NOFOLLOW), so nothing outside the tree changes.
pub fn remove_tree(path: &str) {
    if std::fs::remove_dir_all(path).is_ok() {
        return;
    }
    if let Ok(p) = cstr(path) {
        make_tree_removable(libc::AT_FDCWD, &p, 0);
    }
    let _ = std::fs::remove_dir_all(path);
}

/// The depth past which make_tree_removable stops descending (each level
/// holds a file descriptor and a stack frame).
const REMOVABLE_MAX_DEPTH: u32 = 256;

fn make_tree_removable(parent: RawFd, name: &CStr, depth: u32) {
    // SAFETY: plain syscalls on a valid C string and a dirfd we own.
    if unsafe { libc::fchmodat(parent, name.as_ptr(), 0o700, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return;
    }
    let fd = unsafe {
        libc::openat(
            parent,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return;
    }
    // SAFETY: fd is a fresh descriptor owned here.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if depth >= REMOVABLE_MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(format!("/proc/self/fd/{}", fd.as_raw_fd())) else {
        return;
    };
    for e in entries.flatten() {
        // file_type does not follow symlinks
        if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            if let Ok(n) = CString::new(e.file_name().as_bytes()) {
                make_tree_removable(fd.as_raw_fd(), &n, depth + 1);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Characters real Flatpak refuses in a path ("Non-graphical character"):
    /// g_unichar_isgraph() is false for them. The first seven were
    /// accepted before the check used GLib's tables (launcher/fuzz
    /// tests/replay.rs compares every code point with libglib).
    pub(crate) const NOT_GRAPH: &[char] = &[
        '\u{a0}',    // no-break space (Zs)
        '\u{ad}',    // soft hyphen (Cf)
        '\u{200b}',  // zero-width space (Cf)
        '\u{202e}',  // right-to-left override (Cf)
        '\u{feff}',  // zero-width no-break space (Cf)
        '\u{3000}',  // ideographic space (Zs)
        '\u{378}',   // unassigned
        '\u{e0001}', // language tag (Cf)
        '\u{1}',     // controls (Cc)
        '\u{1f}',
        '\u{7f}',
        '\u{85}',
        '\u{9f}',
    ];

    /// Files that leave the next program few numbers below its limit move
    /// above it, and the others stay where they are.
    #[test]
    fn make_room_moves_files_above_the_old_limit() {
        let limit = |n: libc::rlim_t| {
            // never dropped: that would set the limit of the whole test process
            std::mem::ManuallyDrop::new(FileLimit(libc::rlimit {
                rlim_cur: n,
                rlim_max: n,
            }))
        };
        let numbers = |fds: &[OwnedFd]| fds.iter().map(|f| f.as_raw_fd()).collect::<Vec<_>>();
        let mut fds: Vec<OwnedFd> = (0..4)
            .map(|_| OwnedFd::from(std::fs::File::open("/dev/null").unwrap()))
            .collect();
        let before = numbers(&fds);
        limit(132).make_room(&mut fds).unwrap();
        assert_eq!(numbers(&fds), before);
        limit(131).make_room(&mut fds).unwrap();
        for fd in &fds {
            assert!(fd.as_raw_fd() >= 131, "{:?}", numbers(&fds));
            // SAFETY: plain syscall on an open descriptor.
            let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
            assert_eq!(flags, libc::FD_CLOEXEC);
        }
    }

    #[test]
    fn mount_points() {
        assert!(is_mount_point("/proc"));
        assert!(!is_mount_point("/proc/self"));
        assert!(!is_mount_point("/does/not/exist"));
    }

    #[test]
    fn path_characters_like_flatpak() {
        for c in NOT_GRAPH {
            let p = format!("/home/u/a{}b", c);
            let e = validate_path_characters(&p).unwrap_err();
            assert!(e.starts_with("Non-graphical character"), "{:?}: {}", c, e);
        }
        // graphic characters and the plain space pass, also outside ASCII
        for ok in [
            "/a b",
            "~/Dokumente/Übung",
            "/srv/日本語",
            "/x/\u{1f600}",
            "/\u{2028}",
            "/\u{e000}",
        ] {
            assert_eq!(validate_path_characters(ok), Ok(()), "{:?}", ok);
        }
    }

    #[test]
    fn unix_socket_path_limit() {
        assert_eq!(UNIX_PATH_MAX, 107);
        let ok = format!("/{}", "a".repeat(UNIX_PATH_MAX - 1));
        assert!(check_unix_socket_path("x", &ok).is_ok());
        let long = format!("{}b", ok);
        let e = check_unix_socket_path("D-Bus proxy socket", &long).unwrap_err();
        assert_eq!(e.code, EXIT_SETUP);
        assert!(e.msg.contains(&long), "{}", e.msg);
        assert!(e.msg.contains("108 bytes") && e.msg.contains("107-byte"), "{}", e.msg);
        assert!(e.msg.starts_with("D-Bus proxy socket path "), "{}", e.msg);
    }

    #[test]
    fn path_prefix() {
        assert!(has_path_prefix("/a/prefix/foo", "/a/prefix"));
        assert!(has_path_prefix("/a/prefix", "/a/prefix"));
        assert!(has_path_prefix("//a//prefix/", "/a/prefix"));
        assert!(!has_path_prefix("/a/prefixfoo", "/a/prefix"));
        assert!(has_path_prefix("/anything", "/"));
        assert!(!has_path_prefix("/usr", "/usr/lib"));
    }

    #[test]
    fn canonicalize() {
        assert_eq!(canonicalize_filename("/a//b/./c/"), "/a/b/c");
        assert_eq!(canonicalize_filename("/a/b/../c"), "/a/c");
        assert_eq!(canonicalize_filename("/.."), "/");
        assert_eq!(canonicalize_filename("/"), "/");
    }

    #[test]
    fn relative() {
        assert_eq!(make_relative("/home/u", "/mnt/data"), "../../mnt/data");
        assert_eq!(make_relative("/", "/mnt"), "mnt");
    }

    #[test]
    fn names() {
        assert_eq!(dirname("/a/b/c"), "/a/b");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(basename("/a/b/c/"), "c");
        assert_eq!(build_filename("/a/", "/b"), "/a/b");
        assert_eq!(build_filename("/", "b"), "/b");
    }

    #[test]
    fn store_paths() {
        assert!(is_store_root(
            "/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0"
        ));
        assert!(!is_store_root("/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome/x"));
        assert!(!is_store_root("/nix/store/eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee-x"));
        assert_eq!(
            store_root("/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gte/bin/x").as_deref(),
            Some("/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gte")
        );
        assert_eq!(store_root("/usr/bin"), None);
    }

    /// A tree the app made read-only (a Go module cache is 0555, or a
    /// deliberate chmod) is still removed: an ephemeral run's data must not
    /// outlive the instance. Symlinks are not followed while fixing modes.
    #[test]
    fn remove_tree_removes_read_only_directories() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("flatnix-rmtree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("app-data");
        let outside = base.join("outside");
        std::fs::create_dir_all(root.join("ro/deeper/locked")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("ro/deeper/locked/f"), b"x").unwrap();
        std::fs::write(root.join("ro/f"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("ro/link")).unwrap();
        let mode =
            |p: &std::path::Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        mode(&outside, 0o500);
        mode(&root.join("ro/deeper/locked"), 0o000);
        mode(&root.join("ro/deeper"), 0o555);
        mode(&root.join("ro"), 0o500);
        mode(&root, 0o500);
        remove_tree(root.to_str().unwrap());
        let gone = !root.exists();
        // the link target keeps its mode
        let outside_mode = std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
        mode(&outside, 0o700);
        if root.exists() {
            // leave nothing behind for the next run
            let _ = std::process::Command::new("chmod")
                .arg("-R")
                .arg("u+rwx")
                .arg(&base)
                .status();
        }
        let _ = std::fs::remove_dir_all(&base);
        assert!(gone, "a read-only tree survived remove_tree");
        assert_eq!(outside_mode, 0o500, "remove_tree followed a symlink");
    }
}
