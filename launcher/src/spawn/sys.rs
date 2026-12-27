// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Small syscall helpers for flatnix-spawn: openat2 with RESOLVE_* flags,
//! pidfds, fd inspection and bounded reads (docs/spawn.md 3.1, 5.7).

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

/// How often openat2 is tried in all while it answers EAGAIN.
const EAGAIN_TRIES: u32 = 128;

/// `openat2(dirfd, path, {flags, 0, resolve})`. With RESOLVE_BENEATH or
/// RESOLVE_IN_ROOT the kernel answers EAGAIN if it cannot be sure about a
/// `..` because something was renamed or mounted meanwhile, anywhere on the
/// system. Each new try is checked in full again.
pub fn openat2(dirfd: RawFd, path: &str, flags: i32, resolve: u64) -> io::Result<OwnedFd> {
    let c = CString::new(path).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    // SAFETY: zeroed open_how is valid; fields set below.
    let mut how: libc::open_how = unsafe { std::mem::zeroed() };
    how.flags = (flags | libc::O_CLOEXEC) as u64;
    how.mode = 0;
    how.resolve = resolve;
    let mut tries = 0;
    loop {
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
        if fd >= 0 {
            // SAFETY: fresh fd we own.
            return Ok(unsafe { OwnedFd::from_raw_fd(fd as RawFd) });
        }
        let e = io::Error::last_os_error();
        tries += 1;
        if e.raw_os_error() != Some(libc::EAGAIN) || tries == EAGAIN_TRIES {
            return Err(e);
        }
    }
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

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("flatnix-sys-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn errno(r: io::Result<OwnedFd>) -> i32 {
        r.err().and_then(|e| e.raw_os_error()).unwrap_or(0)
    }

    fn dirfd(p: &std::path::Path) -> OwnedFd {
        crate::util::open_fd(
            p.to_str().unwrap(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap()
    }

    /// RESOLVE_BENEATH_NOLINKS: no symlink (ELOOP), no escape (EXDEV),
    /// plain names below the directory resolve.
    #[test]
    fn beneath_nolinks() {
        assert_ne!(RESOLVE_BENEATH_NOLINKS & libc::RESOLVE_BENEATH, 0);
        assert_ne!(RESOLVE_BENEATH_NOLINKS & libc::RESOLVE_NO_SYMLINKS, 0);
        assert_ne!(RESOLVE_BENEATH_NOLINKS & libc::RESOLVE_NO_MAGICLINKS, 0);
        let d = tmp("beneath");
        std::fs::create_dir_all(d.join("dir/sub")).unwrap();
        std::fs::write(d.join("x"), b"x").unwrap();
        std::os::unix::fs::symlink("/etc", d.join("dir/l")).unwrap();
        std::os::unix::fs::symlink("sub", d.join("dir/rel")).unwrap();
        let fd = dirfd(&d.join("dir"));
        let at = |p: &str| openat2(fd.as_raw_fd(), p, libc::O_PATH, RESOLVE_BENEATH_NOLINKS);
        assert_eq!(errno(at("l/passwd")), libc::ELOOP);
        assert_eq!(errno(at("rel")), libc::ELOOP);
        assert_eq!(errno(at("../x")), libc::EXDEV);
        assert_eq!(errno(at("/etc")), libc::EXDEV);
        assert_eq!(errno(at("/proc/self/root")), libc::EXDEV);
        assert!(at("sub").is_ok());
        assert!(at("sub/../sub").is_ok());
        // magic links are not followed even below the directory
        let proc = dirfd(std::path::Path::new("/proc/self"));
        assert_eq!(
            errno(openat2(proc.as_raw_fd(), "root", libc::O_PATH, RESOLVE_BENEATH_NOLINKS)),
            libc::ELOOP
        );
        assert_eq!(
            errno(openat2(proc.as_raw_fd(), "root", libc::O_PATH, RESOLVE_CONFINED)),
            libc::ELOOP
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The kernel answers EAGAIN for a path with `..` when anything on the
    /// system is renamed at that moment. That is no refusal.
    #[test]
    fn dotdot_resolves_while_others_rename() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let d = tmp("rename-race");
        std::fs::create_dir_all(d.join("dir/sub")).unwrap();
        std::fs::write(d.join("a"), b"").unwrap();
        let fd = dirfd(&d.join("dir"));
        let stop = AtomicBool::new(false);
        let failed = std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let _ = std::fs::rename(d.join("a"), d.join("b"));
                    let _ = std::fs::rename(d.join("b"), d.join("a"));
                }
            });
            let failed: Vec<_> = (0..20_000)
                .filter_map(|_| {
                    openat2(fd.as_raw_fd(), "sub/../sub", libc::O_PATH, RESOLVE_BENEATH_NOLINKS)
                        .err()
                        .and_then(|e| e.raw_os_error())
                })
                .collect();
            stop.store(true, Ordering::Relaxed);
            failed
        });
        let _ = std::fs::remove_dir_all(&d);
        assert!(
            failed.is_empty(),
            "{} of 20000 failed, first errno {}",
            failed.len(),
            failed[0]
        );
    }

    /// Every fd openat2 returns is close-on-exec, whatever the caller's
    /// flags.
    #[test]
    fn openat2_fds_are_cloexec() {
        let d = tmp("cloexec");
        std::fs::write(d.join("f"), b"x").unwrap();
        let fd = dirfd(&d);
        for (p, fl) in [
            ("f", libc::O_RDONLY),
            ("f", libc::O_PATH),
            (".", libc::O_RDONLY | libc::O_DIRECTORY),
            ("f", libc::O_RDONLY | libc::O_CLOEXEC),
        ] {
            let o = openat2(fd.as_raw_fd(), p, fl, RESOLVE_BENEATH_NOLINKS).unwrap();
            // SAFETY: plain fcntl query.
            let fdfl = unsafe { libc::fcntl(o.as_raw_fd(), libc::F_GETFD) };
            assert_eq!(fdfl & libc::FD_CLOEXEC, libc::FD_CLOEXEC, "{} {:#x}", p, fl);
            assert!(!fd_is_inherited(o.as_raw_fd()));
        }
        // a path with a NUL is EINVAL, not a truncated lookup
        assert_eq!(
            errno(openat2(fd.as_raw_fd(), "f\0x", libc::O_RDONLY, RESOLVE_BENEATH_NOLINKS)),
            libc::EINVAL
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A child that exited and was reaped is no longer alive through its
    /// pidfd.
    #[test]
    fn pidfd_of_a_reaped_child_is_dead() {
        // SAFETY: the child only calls _exit.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            // SAFETY: async-signal-safe exit in the forked child.
            unsafe { libc::_exit(0) };
        }
        let fd = pidfd_open(pid).unwrap();
        let mut status = 0;
        // SAFETY: our child.
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
        assert!(!pidfd_alive(&fd));
        // and a reaped pid cannot be opened again
        assert_eq!(errno(pidfd_open(pid)), libc::ESRCH);
    }

    /// The first read-only mount of this process's mount namespace (from
    /// mountinfo's per-mount options), if any.
    fn some_readonly_mount() -> Option<String> {
        let mi = std::fs::read("/proc/self/mountinfo").ok()?;
        let mounts = crate::spawn::expose::parse_mountinfo(&mi).ok()?;
        let lines: Vec<&[u8]> = mi.split(|b| *b == b'\n').filter(|l| !l.is_empty()).collect();
        lines.iter().zip(mounts).find_map(|(l, m)| {
            let opts = l.split(|b| *b == b' ').nth(5)?;
            let ro = opts.split(|b| *b == b',').any(|o| o == b"ro");
            (ro && std::fs::metadata(&m).is_ok()).then_some(m)
        })
    }

    #[test]
    fn readonly_mounts() {
        let d = tmp("rw");
        let fd = dirfd(&d);
        assert!(!fd_on_readonly_mount(fd.as_raw_fd()).unwrap());
        let cands: Vec<String> = ["/nix/store", "/proc/sys"]
            .iter()
            .map(|s| s.to_string())
            .chain(some_readonly_mount())
            .collect();
        let mut seen = false;
        for p in cands {
            let Ok(fd) = crate::util::open_fd(&p, libc::O_PATH | libc::O_CLOEXEC, 0) else {
                continue;
            };
            // SAFETY: zeroed statvfs is a valid out-parameter.
            let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
            // SAFETY: valid path.
            let c = crate::util::cstr(&p).unwrap();
            assert_eq!(unsafe { libc::statvfs(c.as_ptr(), &mut st) }, 0);
            let ro = st.f_flag & libc::ST_RDONLY != 0;
            assert_eq!(fd_on_readonly_mount(fd.as_raw_fd()).unwrap(), ro, "{}", p);
            seen |= ro;
        }
        // and one made here, so that the read-only half runs where the
        // host has none (some CI runners): a read-only tmpfs in a child's
        // own user and mount namespace
        match readonly_mount_in_child(&d) {
            Some(ro) => assert!(ro, "a read-only tmpfs is not reported read-only"),
            None if !seen => crate::test_skip("no read-only mount here and no user namespace to make one"),
            None => {}
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// In a forked child with its own user and mount namespace: a
    /// read-only tmpfs on `dir`, and `fd_on_readonly_mount` of it. None if
    /// the namespace or the mount could not be made.
    fn readonly_mount_in_child(dir: &std::path::Path) -> Option<bool> {
        let c = crate::util::cstr(dir.to_str()?).ok()?;
        let tmpfs = c"tmpfs";
        // SAFETY: the child calls only async-signal-safe syscalls on memory
        // prepared before the fork, then _exit.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0);
        if pid == 0 {
            // SAFETY: see above; every pointer is a valid C string.
            unsafe {
                if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0
                    || libc::mount(
                        tmpfs.as_ptr(),
                        c.as_ptr(),
                        tmpfs.as_ptr(),
                        libc::MS_RDONLY,
                        std::ptr::null(),
                    ) != 0
                {
                    libc::_exit(2);
                }
                let fd = libc::open(c.as_ptr(), libc::O_PATH | libc::O_CLOEXEC);
                libc::_exit(match (fd >= 0).then(|| fd_on_readonly_mount(fd)) {
                    Some(Ok(true)) => 0,
                    Some(Ok(false)) => 1,
                    _ => 3,
                });
            }
        }
        let mut status = 0;
        // SAFETY: our child.
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
        assert!(libc::WIFEXITED(status), "child: {}", status);
        match libc::WEXITSTATUS(status) {
            0 => Some(true),
            1 => Some(false),
            2 => None,
            n => panic!("child: exit {}", n),
        }
    }

    #[test]
    fn inherited_fds_and_flags() {
        let mut p = [0; 2];
        // SAFETY: valid array; plain pipe without O_CLOEXEC.
        assert_eq!(unsafe { libc::pipe(p.as_mut_ptr()) }, 0);
        assert!(fd_is_open(p[0]) && fd_is_inherited(p[0]));
        assert!(inherited_fds().contains(&p[0]));
        let c = dup_cloexec(p[0]).unwrap();
        assert!(fd_is_open(c.as_raw_fd()) && !fd_is_inherited(c.as_raw_fd()));
        assert!(c.as_raw_fd() >= 3);
        assert!(!inherited_fds().contains(&c.as_raw_fd()));
        assert_eq!(fd_status_flags(p[1]).unwrap() & libc::O_ACCMODE, libc::O_WRONLY);
        close(p[0]);
        close(p[1]);
        // (a closed number may be reused by another test thread at once)
        assert!(!fd_is_open(-1) && !fd_is_inherited(-1));
        assert!(fd_status_flags(-1).is_err());
    }

    /// is_locked sees a lock held through another open file description
    /// (an OFD lock here; flatpak's `.ref` lock is another process's), and
    /// nothing when the file is unlocked or the lock is released.
    #[test]
    fn locks() {
        let d = tmp("lock");
        std::fs::write(d.join(".ref"), b"").unwrap();
        let probe = std::fs::File::open(d.join(".ref")).unwrap();
        assert!(!is_locked(probe.as_raw_fd()));
        let holder = std::fs::File::open(d.join(".ref")).unwrap();
        // SAFETY: zeroed flock is valid; fields set below.
        let mut l: libc::flock = unsafe { std::mem::zeroed() };
        l.l_type = libc::F_RDLCK as i16;
        l.l_whence = libc::SEEK_SET as i16;
        // SAFETY: valid fd and pointer.
        assert_eq!(unsafe { libc::fcntl(holder.as_raw_fd(), libc::F_OFD_SETLK, &l) }, 0);
        assert!(is_locked(probe.as_raw_fd()));
        // explicitly: a forked child of another test may share `holder`
        l.l_type = libc::F_UNLCK as i16;
        // SAFETY: valid fd and pointer.
        assert_eq!(unsafe { libc::fcntl(holder.as_raw_fd(), libc::F_OFD_SETLK, &l) }, 0);
        drop(holder);
        assert!(!is_locked(probe.as_raw_fd()));
        // not a file: no lock can be tested
        assert!(!is_locked(-1));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bounded_reads() {
        let fd = crate::util::sealed_memfd("t", &[7u8; 10000]).unwrap();
        assert_eq!(pread_bounded(fd.as_raw_fd(), 10000).unwrap().len(), 10000);
        assert!(pread_bounded(fd.as_raw_fd(), 9999).is_err());
        assert_eq!(read_bounded(fd.as_raw_fd(), 10000).unwrap().len(), 10000);
        // read_bounded moved the offset to the end; pread did not care
        assert_eq!(read_bounded(fd.as_raw_fd(), 0).unwrap().len(), 0);
        assert_eq!(pread_bounded(fd.as_raw_fd(), 10000).unwrap().len(), 10000);
    }
}
