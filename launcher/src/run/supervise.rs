// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Start bwrap as a child in its own process group and supervise it
//! (architecture.md 6.12).
//!
//! Flatpak 1.18.4+ puts bwrap in a new process group before it execs it, so
//! that `kill(0, sig)` from inside the sandbox cannot reach processes outside
//! it (CVE-2026-97029). Done in a process that then execs bwrap, that move
//! takes the sandbox out of its caller's process group: `timeout`, a shell
//! without job control or a terminal's ^C signal the caller's group and miss
//! the sandbox; the outer bwrap (the caller's only child) dies of a direct
//! signal while the app inside keeps running; and a terminal program is no
//! longer in the terminal's foreground group, so reading stdin stops it
//! (SIGTTIN). flatnix-run therefore stays in the caller's process group as a
//! small supervisor:
//!
//! * the child execs bwrap in a new process group (the CVE mitigation is
//!   kept: the launcher is outside the sandbox's group) and, if the launcher
//!   was in the terminal's foreground group, makes that group the
//!   foreground group;
//! * signals sent to the launcher (SIGTERM, SIGINT, SIGHUP, SIGQUIT,
//!   SIGUSR1/2, SIGALRM, SIGWINCH, SIGTSTP, SIGCONT) are forwarded to the
//!   sandbox's process group; signals the caller ignored stay ignored and are
//!   inherited, as with exec;
//! * bwrap does not forward signals, so a signal that kills the outer bwrap
//!   leaves the app running in its pid namespace. The launcher is a child
//!   subreaper: the sandbox's pid 1 is then reparented to it, and the
//!   launcher returns only when that has exited, with its status (the app's
//!   status, as bwrap would have reported it);
//! * job control: when the sandbox is stopped (^Z, SIGTTIN) the launcher
//!   takes the terminal back and stops itself, so the shell sees a stopped
//!   job; on SIGCONT it hands the terminal back (if it is in the foreground)
//!   and continues the sandbox;
//! * exit status: bwrap's exit code; if bwrap was killed by a signal, the
//!   status of the reparented sandbox pid 1 or, failing that, the same
//!   signal raised on the launcher.

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use super::advice::End;
use super::Launch;
use crate::util::{self, Error};

/// Error-pipe step of a failed execve (Landlock steps: landlock::Step).
const STEP_EXEC: i32 = 0;

/// Signals forwarded to the sandbox's process group.
const FORWARD: &[libc::c_int] = &[
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGUSR1,
    libc::SIGUSR2,
    libc::SIGALRM,
    libc::SIGWINCH,
    libc::SIGTSTP,
];

fn sig_ignored(sig: libc::c_int) -> bool {
    // SAFETY: query only (act == NULL).
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}

/// The controlling terminal, if any, and whether we are in its foreground
/// process group.
fn controlling_tty() -> (Option<OwnedFd>, bool) {
    // SAFETY: plain open of a constant path.
    let fd = unsafe { libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if fd < 0 {
        return (None, false);
    }
    // SAFETY: fd was just opened and is owned here.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: plain syscalls.
    let fg = unsafe { libc::tcgetpgrp(fd.as_raw_fd()) == libc::getpgrp() };
    (Some(fd), fg)
}

struct Tty {
    fd: Option<OwnedFd>,
}

impl Tty {
    fn foreground(&self) -> Option<libc::pid_t> {
        let fd = self.fd.as_ref()?;
        // SAFETY: plain syscall.
        let p = unsafe { libc::tcgetpgrp(fd.as_raw_fd()) };
        (p > 0).then_some(p)
    }

    /// tcsetpgrp; SIGTTOU is blocked in the supervisor, so this also works
    /// from a background group.
    fn set_foreground(&self, pgrp: libc::pid_t) {
        if let Some(fd) = &self.fd {
            // SAFETY: plain syscall.
            unsafe { libc::tcsetpgrp(fd.as_raw_fd(), pgrp) };
        }
    }
}

/// Remove a cleanup path: a file, or a directory with everything in it
/// (an ephemeral run's data directory). Symlinks are removed, never
/// followed.
pub(crate) fn remove_path(p: &str) {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => crate::util::remove_tree(p),
        Ok(_) => {
            let _ = std::fs::remove_file(p);
        }
        Err(_) => {}
    }
}

/// Paths to remove before the launcher exits (the instance record, an
/// ephemeral run's data directory).
static CLEANUP: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// The untrusted Nix daemon proxy, killed before the launcher exits
/// (`std::process::exit` runs no destructors).
static NIX_PROXY: std::sync::Mutex<Option<Box<super::nixdaemon::Proxy>>> = std::sync::Mutex::new(None);

/// cli mode: the paths to check when the sandbox has exited
/// (docs/cli-sandbox.md 5.4).
static WATCH: std::sync::Mutex<Option<crate::run::cli::SessionWatch>> = std::sync::Mutex::new(None);

/// Signals whose forwarding means the sandbox was asked to stop: its end
/// is then not a failed start (advice.rs).
const STOP: &[libc::c_int] = &[
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGUSR1,
    libc::SIGUSR2,
    libc::SIGALRM,
];

/// Runs once the sandbox has exited, on both ways out (an exit code, or
/// the signal that killed it, die_of).
fn run_cleanup() {
    if let Ok(mut v) = CLEANUP.lock() {
        for p in v.drain(..) {
            remove_path(&p);
        }
    }
    if let Ok(mut p) = NIX_PROXY.lock() {
        if let Some(mut p) = p.take() {
            p.stop();
        }
    }
    if let Some(w) = WATCH.lock().ok().and_then(|mut w| w.take()) {
        let notices = w.notices();
        // SAFETY: isatty has no preconditions.
        if !notices.is_empty() && unsafe { libc::isatty(2) } == 1 {
            // the tool may have left the terminal concealing text (SGR 8)
            // or in another colour: reset the attributes first
            use std::io::Write;
            let _ = std::io::stderr().lock().write_all(b"\x1b[0m");
        }
        for n in notices {
            crate::error(&n);
        }
    }
}

/// Raise `sig` on ourselves with the default action (no core dump), so the
/// caller sees the same wait status as if it had waited for bwrap itself.
fn die_of(sig: libc::c_int) -> ! {
    run_cleanup();
    // SAFETY: plain syscalls on our own process.
    unsafe {
        let rl = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        libc::setrlimit(libc::RLIMIT_CORE, &rl);
        libc::signal(sig, libc::SIG_DFL);
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, sig);
        libc::kill(libc::getpid(), sig);
        libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
    }
    std::process::exit(128 + sig);
}

/// Start bwrap and supervise it. Returns only on failure to start; otherwise
/// exits with the sandbox's status.
pub fn run(l: Launch) -> Error {
    let cargv: Vec<CString> = match l
        .argv
        .iter()
        .map(|a| {
            CString::new(a.as_slice())
                .map_err(|_| Error::usage(format!("argument contains NUL: {:?}", String::from_utf8_lossy(a))))
        })
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(v) => v,
        Err(e) => return e,
    };
    let mut ptrs: Vec<*const libc::c_char> = cargv.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    let envp: [*const libc::c_char; 1] = [std::ptr::null()];
    let inherit: Vec<RawFd> = l.inherit.iter().map(|f| f.as_raw_fd()).collect();
    // Landlock (docs/wayland-only.md 3.2): the ruleset fd (O_CLOEXEC) and
    // flags, applied by the child only, so the launcher stays outside the
    // domain and can keep forwarding signals into it.
    let landlock: Option<(RawFd, u32)> = l.landlock.as_ref().map(|r| (r.raw(), r.flags));

    let (tty_fd, fg) = controlling_tty();
    let tty = Tty { fd: tty_fd };
    let tty_raw: RawFd = tty.fd.as_ref().map(|f| f.as_raw_fd()).unwrap_or(-1);

    // Signals the caller ignored stay ignored (and are inherited by bwrap
    // and the app across fork + execve, as with a plain exec).
    let forward: Vec<libc::c_int> = FORWARD.iter().copied().filter(|s| !sig_ignored(*s)).collect();
    // An ignored SIGCHLD (inherited across exec) makes the kernel reap our
    // children itself, and their status would be lost: restore the default
    // here and the caller's disposition in the child, as a plain exec would
    // have left it to bwrap.
    let chld_ignored = sig_ignored(libc::SIGCHLD);
    if chld_ignored {
        // SAFETY: plain syscall.
        unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
    }

    // Error pipe: the child writes (step, errno) if Landlock or execve
    // fails; EOF means exec'd.
    let mut p = [0 as RawFd; 2];
    // SAFETY: valid array of two ints.
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Error::setup(format!("pipe: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: both fds were just created and are owned here.
    let (err_r, err_w) = unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) };

    // SAFETY: plain syscalls on prepared memory.
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe {
        libc::sigemptyset(&mut set);
        for s in FORWARD
            .iter()
            .chain(&[libc::SIGCHLD, libc::SIGCONT, libc::SIGTTIN, libc::SIGTTOU])
        {
            libc::sigaddset(&mut set, *s);
        }
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        // Orphans of the sandbox (its pid 1 if the outer bwrap dies) are
        // reparented to us, so we can wait for them.
        libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0);
    }

    // SAFETY: fork; the child only uses async-signal-safe calls on memory
    // prepared before the fork, then execve or _exit.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Error::setup(format!("fork: {}", std::io::Error::last_os_error()));
    }
    if pid == 0 {
        // SAFETY: see above.
        unsafe {
            // New process group (flatpak_bwrap_child_setup): kill(0, ...) in
            // the sandbox must not reach the launcher or its callers.
            libc::setpgid(0, 0);
            if fg && tty_raw >= 0 {
                libc::tcsetpgrp(tty_raw, libc::getpid());
            }
            libc::personality(0 /* PER_LINUX */);
            // The Rust runtime sets SIGPIPE to SIG_IGN, which would survive
            // execve into bwrap and the app; flatpak run leaves it at default.
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            if chld_ignored {
                libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            }
            let mut empty: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut empty);
            libc::sigprocmask(libc::SIG_SETMASK, &empty, std::ptr::null_mut());
            for fd in &inherit {
                libc::lseek(*fd, 0, libc::SEEK_SET);
                let fl = libc::fcntl(*fd, libc::F_GETFD);
                libc::fcntl(*fd, libc::F_SETFD, fl & !libc::FD_CLOEXEC);
            }
            // Last, so that nothing above runs restricted: no_new_privs,
            // then the Landlock domain that bwrap and the app inherit.
            if let Some((fd, flags)) = landlock {
                if let Err((step, e)) = super::landlock::restrict_self(fd, flags) {
                    let msg: [i32; 2] = [step as i32, e];
                    libc::write(err_w.as_raw_fd(), msg.as_ptr() as *const libc::c_void, 8);
                    libc::_exit(126);
                }
            }
            libc::execve(ptrs[0], ptrs.as_ptr(), envp.as_ptr());
            let msg: [i32; 2] = [STEP_EXEC, *libc::__errno_location()];
            libc::write(err_w.as_raw_fd(), msg.as_ptr() as *const libc::c_void, 8);
            libc::_exit(127);
        }
    }

    // SAFETY: plain syscalls (racing the child's own setpgid/tcsetpgrp, as
    // shells do; whichever runs first wins, the other is a no-op or EACCES).
    unsafe { libc::setpgid(pid, pid) };
    if fg {
        tty.set_foreground(pid);
    }
    if let Some(pf) = &l.pid_file {
        if let Err(e) = std::fs::write(pf, pid.to_string()) {
            crate::warn(&format!("Failed to write pid file: {}", e));
        }
    }
    drop(err_w);
    let mut e = [0i32; 2];
    let n = loop {
        // SAFETY: valid buffer, our read end.
        let n = unsafe { libc::read(err_r.as_raw_fd(), e.as_mut_ptr() as *mut libc::c_void, 8) };
        if n < 0 && util::errno() == libc::EINTR {
            continue;
        }
        break n;
    };
    drop(err_r);
    if n == 8 {
        for p in &l.cleanup {
            remove_path(p);
        }
        // SAFETY: reap the failed child.
        unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
        if fg {
            // SAFETY: plain syscall.
            tty.set_foreground(unsafe { libc::getpgrp() });
        }
        let err = std::io::Error::from_raw_os_error(e[1]);
        return Error::setup(match e[0] {
            STEP_EXEC => format!(
                "Unable to start app: execve {}: {}",
                String::from_utf8_lossy(&l.argv[0]),
                err
            ),
            s if s == super::landlock::Step::NoNewPrivs as i32 => {
                format!("Unable to start app: PR_SET_NO_NEW_PRIVS: {}", err)
            }
            _ => format!("Unable to start app: landlock_restrict_self: {}", err),
        });
    }
    // [+] NOTIFY_START (docs/spawn.md 5.9): the instance id after the pid
    // file, then close the fd (finalize_instance_dir).
    let mut l = l;
    let spare_outer = l.spare_outer;
    if let Some((fd, id)) = l.notify.take() {
        if let Err(e) = util::write_all(fd.as_raw_fd(), id.as_bytes()) {
            crate::warn(&format!("Failed to write to instance id fd: {}", e));
        }
        drop(fd);
    }
    if let Ok(mut c) = CLEANUP.lock() {
        c.extend(std::mem::take(&mut l.cleanup));
    }
    if let Ok(mut p) = NIX_PROXY.lock() {
        *p = l.nix_proxy.take();
    }
    if let Ok(mut w) = WATCH.lock() {
        *w = l.watch.take();
    }
    let advice = l.advice.take();
    // bwrap runs: drop our copies of everything passed to it (the proxy's
    // sync fd must close when the sandbox exits) and the per-app lock.
    drop(l);
    drop(cargv);

    let started = std::time::Instant::now();
    let (end, forwarded) = supervise(pid, &tty, &forward, &set, spare_outer);
    // [+] a failed start: the likely cause and the launcher's log
    // (advice.rs)
    if let Some(f) = &advice {
        super::advice::after_exit(f, end, started.elapsed(), forwarded);
    }
    match end {
        End::Exited(code) => {
            run_cleanup();
            std::process::exit(code);
        }
        End::Signaled(sig) => die_of(sig),
    }
}

/// Wait for the sandbox, forwarding signals. Returns how it ended (see
/// final_status) and whether a stop signal was forwarded to it.
fn supervise(
    pid: libc::pid_t,
    tty: &Tty,
    forward: &[libc::c_int],
    set: &libc::sigset_t,
    spare_outer: bool,
) -> (End, bool) {
    // SAFETY: getpgrp has no preconditions.
    let own_pgrp = unsafe { libc::getpgrp() };
    let mut outer: Option<libc::c_int> = None;
    let mut inner: Option<libc::c_int> = None;
    let mut forwarded = false;

    // Hand the terminal to the sandbox if we are (again) in the foreground,
    // then continue it.
    let resume = || {
        if tty.foreground() == Some(own_pgrp) {
            tty.set_foreground(pid);
        }
        // SAFETY: plain syscall.
        unsafe { libc::kill(-pid, libc::SIGCONT) };
    };

    loop {
        // Reap members of the sandbox's process group only: the outer bwrap
        // and, if it was killed, the reparented sandbox pid 1 (it keeps the
        // group: bwrap runs without --new-session). Children the launcher
        // inherited from its caller across exec are not ours to wait for.
        loop {
            let mut st = 0;
            // SAFETY: plain syscall.
            let r = unsafe { libc::waitpid(-pid, &mut st, libc::WNOHANG | libc::WUNTRACED) };
            if r == 0 {
                break;
            }
            if r < 0 {
                if util::errno() == libc::EINTR {
                    continue;
                }
                // ECHILD: bwrap and the reparented sandbox pid 1 are gone.
                // Take the terminal back if the sandbox still has it.
                if tty.foreground() == Some(pid) {
                    tty.set_foreground(own_pgrp);
                }
                return match outer {
                    Some(o) => (final_status(o, inner), forwarded),
                    None => {
                        crate::warn("lost track of the sandbox process");
                        (End::Exited(1), true)
                    }
                };
            }
            if libc::WIFSTOPPED(st) {
                // Mirror job-control stops only. A SIGSTOP of the sandbox's
                // group (a debugger, a freezer script) is not a stop of our
                // caller's job: stopping ourselves then would leave the
                // launcher stopped when that tool continues only the sandbox.
                if r == pid && is_job_stop(libc::WSTOPSIG(st)) {
                    crate::debug(&format!("sandbox stopped (signal {})", libc::WSTOPSIG(st)));
                    if tty.foreground() == Some(pid) {
                        tty.set_foreground(own_pgrp);
                    }
                    // Stop like the job we belong to; we continue here.
                    // SAFETY: plain syscalls.
                    unsafe { libc::kill(libc::getpid(), libc::SIGSTOP) };
                    resume();
                }
                continue;
            }
            if r == pid {
                outer = Some(st);
            } else {
                crate::debug(&format!("reaped sandbox process {} status {:#x}", r, st));
                inner = Some(st);
            }
        }

        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: valid set and info.
        let sig = unsafe { libc::sigwaitinfo(set, &mut info) };
        if sig < 0 {
            continue;
        }
        match sig {
            libc::SIGCHLD | libc::SIGTTIN | libc::SIGTTOU => {}
            libc::SIGCONT => resume(),
            s if forward.contains(&s) => {
                crate::debug(&format!("forwarding signal {} to the sandbox", s));
                forwarded |= STOP.contains(&s);
                if spare_outer {
                    // [+] Sub-instances run with --die-with-parent: a signal
                    // that kills the outer bwrap would SIGKILL the payload
                    // before its handler ran. Signal every other member of
                    // the group instead (the sandbox's pid 1 ignores signals
                    // it has no handler for; the payload gets it).
                    kill_group_except_leader(pid, s);
                } else {
                    // SAFETY: plain syscall; the group exists while any
                    // member does, and its id is not reused before.
                    unsafe { libc::kill(-pid, s) };
                }
            }
            _ => {}
        }
    }
}

/// `kill(p, sig)` for every process in process group `pgid` except the
/// group leader (the outer bwrap). The group's members are the sandbox's
/// processes as seen from the host.
fn kill_group_except_leader(pgid: libc::pid_t, sig: libc::c_int) {
    let Ok(rd) = std::fs::read_dir("/proc") else {
        return;
    };
    for e in rd.flatten() {
        let Some(p) = e.file_name().to_str().and_then(|s| s.parse::<libc::pid_t>().ok()) else {
            continue;
        };
        if p == pgid {
            continue;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{}/stat", p)) else {
            continue;
        };
        if stat_pgrp(&stat) == Some(pgid) {
            // SAFETY: plain syscall.
            unsafe { libc::kill(p, sig) };
        }
    }
}

/// The process group (field 5) of a `/proc/<pid>/stat` line; the command
/// name (field 2) may contain spaces and parentheses.
fn stat_pgrp(stat: &str) -> Option<libc::pid_t> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(2)?.parse().ok()
}

fn is_job_stop(sig: libc::c_int) -> bool {
    matches!(sig, libc::SIGTSTP | libc::SIGTTIN | libc::SIGTTOU)
}

/// bwrap's own exit code; if it was killed, the exit code of the sandbox's
/// pid 1 (which bwrap would have reported), else the same signal (which
/// the launcher then dies of, die_of).
fn final_status(outer: libc::c_int, inner: Option<libc::c_int>) -> End {
    if libc::WIFEXITED(outer) {
        return End::Exited(libc::WEXITSTATUS(outer));
    }
    match inner {
        Some(i) if libc::WIFEXITED(i) => End::Exited(libc::WEXITSTATUS(i)),
        Some(i) if libc::WIFSIGNALED(i) => End::Signaled(libc::WTERMSIG(i)),
        _ if libc::WIFSIGNALED(outer) => End::Signaled(libc::WTERMSIG(outer)),
        _ => End::Exited(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exited(c: i32) -> i32 {
        (c & 0xff) << 8
    }

    #[test]
    fn stat_pgrp_parsing() {
        assert_eq!(stat_pgrp("12 (a b) c) S 1 34 34 0"), Some(34));
        assert_eq!(stat_pgrp("12 (bwrap) S 1 12 12"), Some(12));
        assert_eq!(stat_pgrp("garbage"), None);
    }

    #[test]
    fn status_of_bwrap_wins_when_it_exited() {
        assert_eq!(final_status(exited(3), None), End::Exited(3));
        assert_eq!(final_status(exited(0), Some(exited(9))), End::Exited(0));
    }

    #[test]
    fn cleanup_stops_the_nix_daemon_proxy() {
        use super::super::nixdaemon::{tests as nd, Proxy};
        let d = nd::tmpdir("cleanup");
        let (path, t) = nd::fake_daemon(&d, nd::daemon_reply(38, "2.35.6", 2));
        let p = Proxy::start(&nd::sleeper(), &path, std::time::Duration::from_secs(10)).unwrap();
        t.join().unwrap();
        let pid = p.pid().unwrap();
        *NIX_PROXY.lock().unwrap() = Some(Box::new(p));
        run_cleanup();
        assert!(!nd::alive(pid), "run_cleanup left the proxy running");
        assert!(
            !std::path::Path::new(&path).exists(),
            "run_cleanup left the proxy's socket"
        );
        assert!(NIX_PROXY.lock().unwrap().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn status_of_reparented_pid1_when_bwrap_was_killed() {
        // bwrap killed by SIGTERM (status = signal number), pid 1 exited 115
        assert_eq!(final_status(libc::SIGTERM, Some(exited(115))), End::Exited(115));
    }

    #[test]
    fn signal_deaths_are_reported_not_raised() {
        // pid 1 died of SIGSYS after bwrap was killed; bwrap killed alone
        assert_eq!(
            final_status(libc::SIGKILL, Some(libc::SIGSYS)),
            End::Signaled(libc::SIGSYS)
        );
        assert_eq!(final_status(libc::SIGKILL, None), End::Signaled(libc::SIGKILL));
    }
}
