// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Small syscall helpers for flatnix-spawn: openat2 with RESOLVE_* flags,
//! pidfds, fd inspection and bounded reads (docs/spawn.md 3.1, 5.7).

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

/// `openat2(dirfd, path, {flags, 0, resolve})`.
pub fn openat2(dirfd: RawFd, path: &str, flags: i32, resolve: u64) -> io::Result<OwnedFd> {
    let c = CString::new(path).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: zeroed open_how is valid; fields set below.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.mode = 0;
    how.resolve = resolve;
    // SAFETY: valid pointers; size matches the struct.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dirfd,
            c.as_ptr(),
            &how as *const libc::open_how,
            std::mem::size_of::<libc::open_how>(),
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fresh fd we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// Resolve flags used for every lookup of a caller-supplied path inside a
/// caller's root: never leave the root, never follow a link of any kind.
pub const RESOLVE_CONFINED: u64 = libc::RESOLVE_IN_ROOT | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;

/// Resolve flags for walking flatnix's own host directories.
pub const RESOLVE_BENEATH_NOLINKS: u64 =
    libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;

pub fn pidfd_open(pid: libc::pid_t) -> io::Result<OwnedFd> {
    // SAFETY: plain syscall.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fresh fd we own.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// `pidfd_send_signal(pidfd, 0)`: Ok while the process the pidfd refers to
/// is alive (and has not been replaced by a reused pid).
pub fn pidfd_alive(pidfd: &OwnedFd) -> bool {
    // SAFETY: plain syscall on our fd; signal 0 only checks.
    unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            pidfd.as_raw_fd(),
            0,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        ) == 0
    }
}

pub fn fstat(fd: RawFd) -> io::Result<libc::stat> {
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer.
    if unsafe { libc::fstat(fd, &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

/// Whether the mount `fd` lies on is read-only (`fstatvfs` `ST_RDONLY`,
/// from the kernel's statfs flags; works on O_PATH fds).
pub fn fd_on_readonly_mount(fd: RawFd) -> io::Result<bool> {
    // SAFETY: zeroed statvfs is a valid out-parameter.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointer.
    if unsafe { libc::fstatvfs(fd, &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st.f_flag & libc::ST_RDONLY != 0)
}

/// Whether `fd` is an open file descriptor.
pub fn fd_is_open(fd: RawFd) -> bool {
    // SAFETY: plain fcntl query.
    fd >= 0 && unsafe { libc::fcntl(fd, libc::F_GETFD) } >= 0
}

/// Whether `fd` is open and has FD_CLOEXEC clear (would be inherited).
pub fn fd_is_inherited(fd: RawFd) -> bool {
    // SAFETY: plain fcntl query.
    let fl = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    fl >= 0 && fl & libc::FD_CLOEXEC == 0
}

/// `F_GETFL` of `fd`.
pub fn fd_status_flags(fd: RawFd) -> io::Result<i32> {
    // SAFETY: plain fcntl query.
    let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if fl < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(fl)
}

/// `readlink /proc/self/fd/N` as raw bytes.
pub fn fd_path(fd: RawFd) -> io::Result<Vec<u8>> {
    use std::os::unix::ffi::OsStringExt;
    std::fs::read_link(format!("/proc/self/fd/{}", fd)).map(|p| p.into_os_string().into_vec())
}

/// Read at most `max` bytes from `fd` (from its current offset); error if
/// there is more.
pub fn read_bounded(fd: RawFd, max: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        // SAFETY: valid buffer.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n as usize]);
        if out.len() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "too large"));
        }
    }
}

/// `pread` the whole of `fd` from offset 0 (bounded), without moving the
/// offset the caller may share.
pub fn pread_bounded(fd: RawFd, max: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        // SAFETY: valid buffer.
        let n = unsafe {
            libc::pread(
                fd,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
                out.len() as libc::off_t,
            )
        };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n as usize]);
        if out.len() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "too large"));
        }
    }
}

/// Every fd of this process that would be inherited across execve.
pub fn inherited_fds() -> Vec<RawFd> {
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/proc/self/fd") {
        for e in rd.flatten() {
            if let Some(n) = e.file_name().to_str().and_then(|s| s.parse::<RawFd>().ok()) {
                v.push(n);
            }
        }
    }
    v.sort();
    // the read_dir fd itself is closed (and CLOEXEC) by now
    v.into_iter().filter(|fd| fd_is_inherited(*fd)).collect()
}

/// `dup` with O_CLOEXEC set on the copy.
pub fn dup_cloexec(fd: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: plain fcntl.
    let n = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fresh fd we own.
    Ok(unsafe { OwnedFd::from_raw_fd(n) })
}

/// Close `fd` (an fd the portal handed to us that we do not keep).
pub fn close(fd: RawFd) {
    // SAFETY: closing an fd number we were given and no longer use.
    unsafe { libc::close(fd) };
}

/// Some process holds a lock on the file behind `fd` (F_GETLK with a write
/// lock request; our own process holds none).
pub fn is_locked(fd: RawFd) -> bool {
    // SAFETY: zeroed flock is valid; fields set below.
    let mut l: libc::flock = unsafe { std::mem::zeroed() };
    l.l_type = libc::F_WRLCK as i16;
    l.l_whence = libc::SEEK_SET as i16;
    // SAFETY: valid pointer.
    unsafe { libc::fcntl(fd, libc::F_GETLK, &mut l) == 0 && l.l_type != libc::F_UNLCK as i16 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openat2_confines_to_root() {
        let d = std::env::temp_dir().join(format!("flatnix-sys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("root/a")).unwrap();
        std::fs::write(d.join("outside"), b"x").unwrap();
        std::os::unix::fs::symlink("/etc", d.join("root/link")).unwrap();
        let root = crate::util::open_fd(
            d.join("root").to_str().unwrap(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap();
        assert!(openat2(root.as_raw_fd(), "/a", libc::O_PATH, RESOLVE_CONFINED).is_ok());
        // ".." is clamped at the root, so the outside file is not reachable
        assert!(openat2(root.as_raw_fd(), "/../outside", libc::O_PATH, RESOLVE_CONFINED).is_err());
        // no symlinks at all
        assert!(openat2(root.as_raw_fd(), "/link", libc::O_PATH, RESOLVE_CONFINED).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pidfd_of_self_is_alive() {
        // SAFETY: getpid has no preconditions.
        let fd = pidfd_open(unsafe { libc::getpid() }).unwrap();
        assert!(pidfd_alive(&fd));
    }
}
