// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Start bwrap as a child in its own process group and supervise it
//! (architecture.md 6.12).
//!
//! Flatpak 1.18.4+ puts bwrap in a new process group before it execs it, so
//! that `kill(0, sig)` from inside the sandbox cannot reach processes outside
//! it (CVE-2026-97029, GHSA-f3p8-vr7v-gxf2). Done in a process that then execs bwrap, that move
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
//!   foreground group. In a pipe (`app | less`) the sandbox gets the
//!   terminal only when the app uses it (Tty);
//! * signals sent to the launcher (SIGTERM, SIGINT, SIGHUP, SIGQUIT,
//!   SIGUSR1/2, SIGALRM, SIGWINCH, SIGTSTP, SIGCONT) are forwarded to the
//!   sandbox's process group; signals the caller ignored stay ignored and are
//!   inherited, as with exec (except SIGTTIN and SIGTTOU, see `run`);
//! * bwrap does not forward signals, so a signal that kills the outer bwrap
//!   leaves the app running in its pid namespace. The launcher is a child
//!   subreaper: the sandbox's pid 1 is then reparented to it, and the
//!   launcher returns only when that has exited, with its status (the app's
//!   status, as bwrap would have reported it);
//! * job control: when the sandbox is stopped (^Z, or SIGTTIN in a
//!   background job) the launcher takes the terminal back and stops itself,
//!   so the shell sees a stopped job; on SIGCONT it continues the sandbox,
//!   which gets the terminal as it did at the start;
//! * exit status: bwrap's exit code; if bwrap was killed by a signal, the
//!   status of the reparented sandbox pid 1 or, failing that, the same
//!   signal raised on the launcher;
//! * the D-Bus proxy: if it dies while the sandbox runs, the app keeps
//!   running without bus access (its bus sockets lead nowhere; it never
//!   gets the real bus), and the launcher says so on stderr and in the
//!   journal and removes the sockets the proxy left behind.

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

use super::advice::End;
use super::Launch;
use crate::util::{self, Error};

/// Error-pipe step of a failed execve (Landlock steps: landlock::Step).
const STEP_EXEC: i32 = 0;

/// How long the sandbox may take to exit after its D-Bus proxy did before
/// the proxy counts as having died under it. A sandbox that exits closes
/// the proxy's sync pipe as it goes (its files close before it becomes a
/// zombie), so the proxy may exit a moment before `bwrap` can be reaped.
const PROXY_EXIT_GRACE: Duration = Duration::from_secs(1);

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

/// What a cli tool leaves running (`Leftovers`). Most tools leave nothing, and
/// then all is over before the first look, which reads all of `/proc`.
const LEFTOVER_FIRST: Duration = Duration::from_millis(20);
/// Between two looks: what did nothing since the last one only waits, as a
/// server does.
const LEFTOVER_LOOK: Duration = Duration::from_millis(300);
/// How long it may go on if it still works, such as a repository's clean-up.
const LEFTOVER_WORK: Duration = Duration::from_secs(5);
/// After this long the launcher says what it waits for.
const LEFTOVER_TELL: Duration = Duration::from_secs(1);
/// How long it may take to exit once it was asked to.
const LEFTOVER_GRACE: Duration = Duration::from_secs(2);
/// How long the sandbox's pid 1 may take to exit once it is alone.
const LEFTOVER_LAST: Duration = Duration::from_millis(500);
/// How often a tool that outlived `bwrap` is looked for.
const TOOL_POLL: Duration = Duration::from_millis(200);
/// How long `bwrap` may sleep alone once the sandbox's pid 1 is gone, and the
/// time between two looks.
const STUCK: Duration = Duration::from_millis(50);

fn sig_ignored(sig: libc::c_int) -> bool {
    // SAFETY: query only (act == NULL).
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}

/// An app may catch SIGTTIN or SIGTTOU, restore the terminal's settings and
/// then stop itself. SIGCONT has to come after that. The launcher looks this
/// often whether everything in the sandbox has stopped, and goes on after
/// SELF_STOP_TRIES: some processes never stop.
const SELF_STOP: Duration = Duration::from_millis(100);
const SELF_STOP_TRIES: usize = 10;

/// The controlling terminal and who gets it (architecture.md 6.12):
///
/// 1. While the launcher's process group has the terminal, the sandbox gets
///    it at the start and on SIGCONT, if stdin is a terminal or a file and
///    stdout is not a pipe. Otherwise something else in that group may need
///    it: a pager, a chooser or the script that started the app with `&`.
/// 2. The sandbox also gets it when the app uses it. The kernel then stops
///    the sandbox with SIGTTIN or SIGTTOU, and the launcher continues it.
///
/// The launcher takes it back when the sandbox stops or exits.
///
/// All of this needs SIGTTIN and SIGTTOU blocked.
struct Tty {
    fd: Option<OwnedFd>,
    /// Rule 1: what stdin and stdout are.
    at_once: bool,
}

impl Tty {
    fn open() -> Tty {
        let flags = libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: plain open of a constant path; the fd is owned here.
        let fd = unsafe {
            let fd = libc::open(c"/dev/tty".as_ptr(), flags);
            (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
        };
        // A shell without job control starts `app <file &` with SIGINT
        // ignored. The script may read the terminal next to it.
        let file = file_type(0) == libc::S_IFREG && !sig_ignored(libc::SIGINT);
        // Some shells use socket pairs as pipes.
        let pipe = matches!(file_type(1), libc::S_IFIFO | libc::S_IFSOCK);
        Tty {
            fd,
            // SAFETY: isatty has no preconditions.
            at_once: (file || unsafe { libc::isatty(0) } == 1) && !pipe,
        }
    }

    /// Whether the launcher's process group has the terminal. Comparing
    /// tcgetpgrp with getpgrp does not tell: in a PID namespace both are 0
    /// for a group from outside, whichever has it. So the kernel is asked:
    /// with SIGTTIN blocked, a read from the background fails with EIO, even
    /// one of 0 bytes.
    fn ours(&self) -> bool {
        let Some(fd) = &self.fd else { return false };
        let mut buf = [0u8; 1];
        // SAFETY: valid buffer, our fd.
        let r = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), 0) };
        r >= 0 || util::errno() != libc::EIO
    }

    /// tcsetpgrp to the sandbox's group.
    fn give(&self, pid: libc::pid_t) {
        if let Some(fd) = &self.fd {
            // SAFETY: plain syscall.
            unsafe { libc::tcsetpgrp(fd.as_raw_fd(), pid) };
        }
    }

    /// Back to the launcher's group, if the sandbox's group has it. A group
    /// from outside the PID namespace has no number here and cannot get it
    /// back. A shell with job control takes the terminal itself.
    fn take_back(&self, pid: libc::pid_t) {
        if let Some(fd) = &self.fd {
            // SAFETY: plain syscalls.
            unsafe {
                if libc::tcgetpgrp(fd.as_raw_fd()) == pid {
                    libc::tcsetpgrp(fd.as_raw_fd(), libc::getpgrp());
                }
            }
        }
    }

    /// Continue the sandbox of group `pid`, with the terminal if `give` and it
    /// is ours.
    fn resume(&self, pid: libc::pid_t, give: bool) {
        if give && self.ours() {
            self.give(pid);
        }
        // SAFETY: plain syscall.
        unsafe { libc::kill(-pid, libc::SIGCONT) };
    }

    /// Stop like the job we belong to. The launcher continues here.
    fn stop(&self, pid: libc::pid_t) {
        self.take_back(pid);
        // SAFETY: plain syscalls.
        unsafe { libc::kill(libc::getpid(), libc::SIGSTOP) };
        self.resume(pid, self.at_once);
    }

    /// `sig` has stopped bwrap, which leads the group `pid`.
    fn stopped(&self, pid: libc::pid_t, sig: libc::c_int) {
        // Mirror job-control stops only. A SIGSTOP of the sandbox's
        // group (a debugger, a freezer script) is not a stop of our
        // caller's job: stopping ourselves then would leave the
        // launcher stopped when that tool continues only the sandbox.
        if !is_job_stop(sig) {
            return;
        }
        crate::debug(&format!("sandbox stopped (signal {})", sig));
        if sig != libc::SIGTSTP {
            // the app uses the terminal (rule 2)
            for _ in 0..SELF_STOP_TRIES {
                std::thread::sleep(SELF_STOP);
                if !members(pid).any(|p| may_stop(p, sig)) {
                    break;
                }
            }
            if self.ours() {
                self.resume(pid, true);
                return;
            }
        }
        self.stop(pid);
    }
}

/// The type bits (S_IFMT) of an open file, 0 if it is closed.
fn file_type(fd: RawFd) -> libc::mode_t {
    // SAFETY: zeroed stat is a valid out-parameter.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: valid out-parameter.
    let ok = unsafe { libc::fstat(fd, &mut st) } == 0;
    if ok {
        st.st_mode & libc::S_IFMT
    } else {
        0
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

/// Whether one of them waits to be forwarded. A blocked signal waits also if it
/// is ignored, as SIGHUP is with nohup. That one does not count.
pub fn asked_to_stop() -> bool {
    // SAFETY: a zeroed set is a valid out-parameter.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigpending(&mut set);
        STOP.iter()
            .any(|s| libc::sigismember(&set, *s) == 1 && !sig_ignored(*s))
    }
}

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
    // SAFETY: valid set.
    let sfd = unsafe { libc::signalfd(-1, &set, libc::SFD_CLOEXEC) };
    if sfd < 0 {
        return Error::setup(format!("signalfd: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: a fresh fd we own.
    let sfd = unsafe { OwnedFd::from_raw_fd(sfd) };

    let tty = Tty::open();
    let ours = tty.ours();
    let give = ours && tty.at_once;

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
            if give {
                tty.give(libc::getpid());
            }
            libc::personality(0 /* PER_LINUX */);
            // The Rust runtime sets SIGPIPE to SIG_IGN, which would survive
            // execve into bwrap and the app; flatpak run leaves it at default.
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            if chld_ignored {
                libc::signal(libc::SIGCHLD, libc::SIG_IGN);
            }
            // Interactive bash runs `$(...)` with these two ignored. The app
            // would then get EIO from the terminal and the launcher no sign
            // that it wants it.
            if ours && !give {
                libc::signal(libc::SIGTTIN, libc::SIG_DFL);
                libc::signal(libc::SIGTTOU, libc::SIG_DFL);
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
    if give {
        tty.give(pid);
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
        tty.take_back(pid);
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
    let mut l = l;
    // [+] bwrap waits until the launcher has compared the mounts and connected
    // the network (gate.rs). After a failure the app has not run.
    let finish = |p: Box<super::gate::Pending>| p.finish(pid, &|sig| tty.stopped(pid, sig));
    let _waits = match l.pending.take().map(finish).transpose() {
        Ok(waits) => waits,
        Err(e) => {
            loop {
                // SAFETY: plain syscall.
                let r = unsafe { libc::waitpid(-pid, std::ptr::null_mut(), 0) };
                if r < 0 && util::errno() != libc::EINTR {
                    break;
                }
            }
            for p in &l.cleanup {
                remove_path(p);
            }
            tty.take_back(pid);
            return Error::setup(format!("Unable to start app: {}", e));
        }
    };
    // [+] NOTIFY_START (docs/spawn.md 5.9): the instance id after the pid
    // file, then close the fd (finalize_instance_dir).
    let spare_outer = l.spare_outer;
    let leftovers = l.stop_leftovers.then(Leftovers::default);
    let bus_proxy = l.bus_proxy.take();
    let pid1 = l.pid1.take();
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
    // [+] the first start's notice (notice.rs), now that the sandbox runs:
    // its notification is sent from a thread and never delays the app
    if let Some(f) = advice.as_ref().filter(|f| f.first_start && !f.cli) {
        super::notice::spawn_first_start(f.real_rt.clone(), f.app_id.clone());
    }
    // [+] audit mode: read the proxy's log from now on (after the fork:
    // no fork happens while the reader thread runs)
    let audit = l.audit.take().map(|a| a.start());
    if let Some(m) = l.monitor.take() {
        m.start();
    }
    // Held until the launcher exits: bwrap takes its own locks after its
    // mounts, and until then another launch would collect the instance.
    let _locks = std::mem::take(&mut l.locks);
    // bwrap runs: drop our copies of everything passed to it (the sync fds
    // must close when the sandbox exits).
    drop((l.inherit, l.noinherit, l.landlock));
    drop(cargv);

    let started = Instant::now();
    let (end, forwarded) = supervise(
        pid,
        &l.info,
        &tty,
        &forward,
        &sfd,
        spare_outer,
        bus_proxy,
        pid1,
        leftovers,
    );
    // [+] a failed start: the likely cause and the launcher's log
    // (advice.rs)
    if let Some(f) = &advice {
        super::advice::after_exit(f, end, started.elapsed(), forwarded);
    }
    if let Some(a) = audit {
        a.finish();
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
#[allow(clippy::too_many_arguments)]
fn supervise(
    pid: libc::pid_t,
    info: &std::fs::File,
    tty: &Tty,
    forward: &[libc::c_int],
    sfd: &OwnedFd,
    spare_outer: bool,
    mut bus_proxy: Option<Box<super::proxy::Watch>>,
    mut pid1: Option<OwnedFd>,
    mut leftovers: Option<Leftovers>,
) -> (End, bool) {
    let mut proxy_exited: Option<Instant> = None;
    let mut outer: Option<libc::c_int> = None;
    let mut inner: Option<libc::c_int> = None;
    let mut forwarded = false;
    let mut tool = Tool::default();
    let mut asked_to_stop = false;
    // How the sandbox ended if the launcher has ended it
    let mut ended: Option<End> = None;
    let exposed = pid1.is_some();
    let mut pid1_gone = false;
    let mut asleep: Option<Instant> = None;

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
                tty.take_back(pid);
                // [+] notifyBlocked: the proxy logs a refusal before the app
                // gets its reply, so what the app was refused is already in
                // the pipe; read it before the launcher exits
                if let Some(l) = bus_proxy.as_mut().and_then(|w| w.log.as_mut()) {
                    l.on_readable();
                }
                if leftovers.as_ref().is_some_and(|l| l.killed) {
                    inner = None;
                }
                return match outer {
                    Some(o) => (final_status(o, inner, ended), forwarded),
                    None => {
                        crate::warn("lost track of the sandbox process");
                        (End::Exited(1), true)
                    }
                };
            }
            if libc::WIFSTOPPED(st) {
                if r == pid {
                    tty.stopped(pid, libc::WSTOPSIG(st));
                }
                continue;
            }
            if r == pid {
                outer = Some(st);
                let sig = libc::WTERMSIG(st);
                // --die-with-parent does not reach a pid 1 that is not bwrap's
                // child, nor what the app has started with SHARE_PIDS. The app
                // may have got a stop signal as well, and handle it.
                let killed = libc::WIFSIGNALED(st) && !STOP.contains(&sig);
                if spare_outer && killed || !begun(info, pid) {
                    end_group(pid);
                    ended = ended.or(Some(End::Signaled(sig)));
                }
            } else {
                crate::debug(&format!("reaped sandbox process {} status {:#x}", r, st));
                // that pid 1 is not ours: it was a process of the start
                inner = (!exposed).then_some(st);
            }
        }

        // `bwrap` exits when the tool does. If a signal killed it, the tool may
        // handle that signal and go on. A stop of the tool is not reported then.
        let killed = outer.is_some_and(|o| !libc::WIFEXITED(o));
        let alone = killed && (leftovers.is_some() || tty.fd.is_some()) && tool.runs(pid);
        // Without a terminal nobody would continue the launcher.
        if alone && tty.fd.is_some() && tool.stopped() {
            if tty.ours() && !asked_to_stop {
                // the app uses the terminal (rule 2)
                tty.resume(pid, true);
            } else {
                tty.stop(pid);
            }
            asked_to_stop = false;
            continue;
        }
        // [+] cli mode: the terminal does not wait for what the tool left
        let look = match &mut leftovers {
            _ if alone => Some(TOOL_POLL),
            Some(l) if outer.is_some() => Some(l.step(pid, tty)),
            _ => None,
        };

        // bwrap does not hear of the end of a pid 1 that was not its child
        // (`Launch::pid1`). If that did not live to tell how the app ended,
        // bwrap sleeps for ever.
        let look = match pid1_gone {
            true => Some(STUCK).into_iter().chain(look).min(),
            false => look,
        };
        if !pid1_gone || members(pid).next().is_some() || state(pid) != Some('S') {
            asleep = None;
        } else if asleep.get_or_insert_with(Instant::now).elapsed() >= STUCK {
            crate::debug("bwrap waits for a process that is gone");
            ended = Some(End::Exited(1));
            end_group(pid);
        }

        let sig = match wait(sfd, pid1.as_ref(), bus_proxy.as_deref_mut(), proxy_exited, look) {
            Wake::Signal(s) => s,
            Wake::Pid1Gone => {
                pid1 = None;
                pid1_gone = true;
                continue;
            }
            Wake::ProxyExited => {
                // reap the sandbox first if that is what ended the proxy
                proxy_exited = Some(Instant::now());
                continue;
            }
            Wake::GraceOver => {
                // the sandbox outlived its proxy by PROXY_EXIT_GRACE
                proxy_exited = None;
                if let Some(w) = bus_proxy.take() {
                    proxy_died(&w);
                }
                continue;
            }
            Wake::Again => continue,
        };
        match sig {
            libc::SIGCHLD | libc::SIGTTIN | libc::SIGTTOU => {}
            libc::SIGCONT => tty.resume(pid, tty.at_once),
            s if forward.contains(&s) => {
                crate::debug(&format!("forwarding signal {} to the sandbox", s));
                forwarded |= STOP.contains(&s);
                asked_to_stop |= s == libc::SIGTSTP;
                if STOP.contains(&s) {
                    if let Some(l) = &mut leftovers {
                        l.hurry();
                    }
                }
                if STOP.contains(&s) && !begun(info, pid) {
                    ended = Some(End::Signaled(s));
                    end_group(pid);
                } else if spare_outer {
                    // [+] Sub-instances run with --die-with-parent: a signal
                    // that kills the outer bwrap would SIGKILL the payload
                    // before its handler ran. Signal every other member of
                    // the group instead (the sandbox's pid 1 ignores signals
                    // it has no handler for; the payload gets it).
                    for p in members(pid) {
                        // SAFETY: plain syscall.
                        unsafe { libc::kill(p, s) };
                    }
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

enum Wake {
    Signal(libc::c_int),
    /// The sandbox's pid 1 has ended (`Launch::pid1`).
    Pid1Gone,
    /// The proxy's `bwrap` has exited.
    ProxyExited,
    /// PROXY_EXIT_GRACE has passed since then and the sandbox still runs.
    GraceOver,
    Again,
}

/// The next signal from `sfd`, the end of the sandbox's pid 1, or the proxy's
/// exit (once: after that, only the grace period is waited for). [+] Lines of
/// the proxy's log (`notifyBlocked`) are handled on the way; the log ends with
/// the proxy. Returns `Again` after `look`.
fn wait(
    sfd: &OwnedFd,
    pid1: Option<&OwnedFd>,
    mut w: Option<&mut super::proxy::Watch>,
    exited: Option<Instant>,
    look: Option<Duration>,
) -> Wake {
    let grace = exited.map(|t| PROXY_EXIT_GRACE.saturating_sub(t.elapsed()));
    let timeout = match grace.into_iter().chain(look).min() {
        None => -1,
        Some(d) => d.as_millis() as libc::c_int,
    };
    let log = w.as_ref().and_then(|w| w.log.as_ref()).map(|l| l.raw_fd());
    let proxy = w.as_ref().filter(|_| exited.is_none()).map(|w| w.pidfd.as_raw_fd());
    // a negative fd is skipped by poll
    let mut fds = [Some(sfd.as_raw_fd()), proxy, log, pid1.map(|f| f.as_raw_fd())].map(|fd| libc::pollfd {
        fd: fd.unwrap_or(-1),
        events: libc::POLLIN,
        revents: 0,
    });
    // SAFETY: valid array of pollfds.
    let r = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
    if r < 0 {
        return Wake::Again;
    }
    if r == 0 {
        return match grace {
            Some(g) if !look.is_some_and(|l| l < g) => Wake::GraceOver,
            _ => Wake::Again,
        };
    }
    if fds[2].revents != 0 {
        if let Some(w) = w.as_mut() {
            if !w.log.as_mut().is_some_and(|l| l.on_readable()) {
                w.log = None;
            }
        }
    }
    if fds[0].revents & libc::POLLIN != 0 {
        // SAFETY: zeroed signalfd_siginfo is valid; read into it.
        let mut si: libc::signalfd_siginfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::signalfd_siginfo>();
        // SAFETY: valid buffer of `size` bytes, our fd.
        let n = unsafe { libc::read(sfd.as_raw_fd(), &mut si as *mut _ as *mut libc::c_void, size) };
        return if n == size as isize {
            Wake::Signal(si.ssi_signo as libc::c_int)
        } else {
            Wake::Again
        };
    }
    if fds[3].revents != 0 {
        return Wake::Pid1Gone;
    }
    if fds[1].revents != 0 {
        return Wake::ProxyExited;
    }
    Wake::Again
}

/// The proxy is gone and the sandbox runs on: say so (stderr and the
/// journal) and remove its stale sockets. The app keeps running; its bus
/// sockets lead to no listener, and nothing gives it another bus.
fn proxy_died(w: &super::proxy::Watch) {
    if !w.proxy_gone() {
        // only its bwrap was killed; the proxy itself still serves
        crate::debug("the D-Bus proxy's bwrap exited, but the proxy still listens");
        return;
    }
    crate::warn_journal(&super::messages::proxy_died_message(&w.sockets));
    w.remove_stale_sockets();
}

/// Every process in process group `pgid` except the group leader (the outer
/// bwrap): the sandbox's processes as seen from the host.
fn members(pgid: libc::pid_t) -> impl Iterator<Item = libc::pid_t> {
    processes().filter(move |p| *p != pgid && stat_line(*p).is_some_and(|s| stat_pgrp(&s) == Some(pgid)))
}

/// Every process of the host that `/proc` shows.
fn processes() -> impl Iterator<Item = libc::pid_t> {
    let dirs = std::fs::read_dir("/proc").into_iter().flatten().flatten();
    dirs.filter_map(|e| e.file_name().to_str()?.parse().ok())
}

/// `/proc/<pid>/stat`. A name that is not UTF-8 is no reason to miss it.
fn stat_line(p: libc::pid_t) -> Option<String> {
    let b = std::fs::read(format!("/proc/{}/stat", p)).ok()?;
    Some(String::from_utf8_lossy(&b).into_owned())
}

fn ppid(p: libc::pid_t) -> Option<libc::pid_t> {
    stat_field(&stat_line(p)?, 1)
}

fn state(p: libc::pid_t) -> Option<char> {
    stat_state(&stat_line(p)?)
}

/// Whether bwrap has started the app. Before that a signal ends nothing: the
/// sandbox's pid 1 ignores it, and goes on or waits for ever if the outer bwrap
/// is gone. `info`: `Launch::info`, `pgid`: the sandbox's group. A look at all
/// of `/proc` would take as long as the start itself.
fn begun(info: &std::fs::File, pgid: libc::pid_t) -> bool {
    let Ok(pid1) = super::gate::child_pid(info) else {
        return false;
    };
    // The stat line is read last, for an app that ends in between.
    let children = std::fs::read(format!("/proc/{}/task/{}/children", pid1, pid1));
    let stat = stat_line(pid1);
    // a pid 1 that is gone starts nothing
    !(children.is_ok_and(|c| c.is_empty()) && stat.is_some_and(|s| never_had_a_child(&s, pgid)))
}

/// Whether this `stat` line is of a process in group `pgid` that has no page
/// faults of children that ended. In a `/proc` of another PID namespace the
/// sandbox's number can be any process, such as an idle one of the kernel.
fn never_had_a_child(stat: &str, pgid: libc::pid_t) -> bool {
    stat_pgrp(stat) == Some(pgid) && stat_field(stat, 8) == Some(0u64)
}

/// Kill all that is left of the sandbox of group `pgid`.
fn end_group(pgid: libc::pid_t) {
    // SAFETY: plain syscall. The id is not used again while a member is there.
    unsafe { libc::kill(-pgid, libc::SIGKILL) };
}

/// The tool or app itself, once `bwrap` was killed. It is searched for once:
/// that reads all of `/proc`, and a tool that handled a ^C may go on for hours.
#[derive(Default)]
struct Tool {
    found: Option<(libc::pid_t, OwnedFd)>,
    gone: bool,
}

impl Tool {
    fn runs(&mut self, pgid: libc::pid_t) -> bool {
        if let Some((_, fd)) = &self.found {
            return crate::spawn::sys::pidfd_alive(fd);
        }
        let p = if self.gone { None } else { tool(pgid) };
        let Some(p) = p else {
            self.gone = true;
            return false;
        };
        // the number may be another process's by the time the pidfd is open
        let fd = crate::spawn::sys::pidfd_open(p).ok().filter(|_| tool(pgid) == Some(p));
        self.found = fd.map(|fd| (p, fd));
        true
    }

    fn stopped(&self) -> bool {
        let stat = self.found.as_ref().and_then(|(p, _)| stat_line(*p));
        stat.and_then(|s| stat_state(&s)) == Some('T')
    }
}

/// What still runs in the sandbox of a cli tool that has exited: servers and
/// shells it started in the background, often in sessions of their own. The
/// launcher waits for the sandbox's pid 1, which waits for all of them, and a
/// ^C does not reach them. So they may finish what they are at, are then asked
/// to exit and at last killed (architecture.md 6.12).
#[derive(Default)]
struct Leftovers {
    /// When the tool was seen to have exited.
    since: Option<Instant>,
    /// The last look at what the processes do.
    seen: Option<(Instant, Vec<Work>)>,
    /// The caller knows what the launcher waits for.
    told: bool,
    /// When they were asked to exit.
    asked: Option<Instant>,
    /// When they were killed.
    ended: Option<Instant>,
    /// The caller wants to stop: no more waiting.
    hurry: bool,
    /// The sandbox's pid 1 was killed here. How it ended says nothing about
    /// the tool.
    killed: bool,
}

impl Leftovers {
    fn hurry(&mut self) {
        self.hurry = self.since.is_some();
    }

    /// The next step for the sandbox of group `pgid` whose tool has exited.
    /// Returns when to look again.
    fn step(&mut self, pgid: libc::pid_t, tty: &Tty) -> Duration {
        let since = match self.since {
            Some(t) => t,
            None => {
                // ^C is the caller's again
                tty.take_back(pgid);
                *self.since.insert(Instant::now())
            }
        };
        if !self.hurry {
            let asked = match self.asked {
                Some(t) => t,
                None => {
                    if let Some(d) = self.working(pgid, since) {
                        return d;
                    }
                    let names = signal_all(pgid, &[libc::SIGTERM, libc::SIGCONT]);
                    if !names.is_empty() {
                        crate::error(&format!("stopping {}", left_running(&names)));
                    }
                    *self.asked.insert(Instant::now())
                }
            };
            if let Some(d) = left_of(asked, LEFTOVER_GRACE) {
                return d;
            }
        }
        // First all but pid 1: once it is alone it exits with the tool's status.
        let ended = *self.ended.get_or_insert_with(|| {
            signal_all(pgid, &[libc::SIGKILL]);
            Instant::now()
        });
        if let Some(d) = left_of(ended, LEFTOVER_LAST) {
            return d;
        }
        // pid 1 takes the whole PID namespace with it
        self.killed = true;
        for p in first_processes(pgid) {
            // SAFETY: plain syscall on our own child, which is not reaped.
            unsafe { libc::kill(p, libc::SIGKILL) };
        }
        LEFTOVER_GRACE
    }

    /// When to look again at processes that still work and have time left.
    fn working(&mut self, pgid: libc::pid_t, since: Instant) -> Option<Duration> {
        let Some((at, before)) = &self.seen else {
            if let Some(d) = left_of(since, LEFTOVER_FIRST) {
                return Some(d);
            }
            self.seen = Some((Instant::now(), work(pgid)));
            return Some(LEFTOVER_LOOK);
        };
        if let Some(d) = left_of(*at, LEFTOVER_LOOK) {
            return Some(d);
        }
        let now = work(pgid);
        let idle = now == *before && !now.iter().any(|w| w.disk);
        if idle || left_of(since, LEFTOVER_WORK).is_none() {
            return None;
        }
        if !self.told && left_of(since, LEFTOVER_TELL).is_none() {
            self.told = true;
            let names: Vec<String> = now.iter().map(|w| w.name.clone()).collect();
            if !names.is_empty() {
                crate::error(&format!("waiting for {} (^C stops it)", left_running(&names)));
            }
        }
        self.seen = Some((Instant::now(), now));
        Some(LEFTOVER_LOOK)
    }
}

/// What is left of `time` that began at `start`.
fn left_of(start: Instant, time: Duration) -> Option<Duration> {
    time.checked_sub(start.elapsed()).filter(|d| !d.is_zero())
}

/// `names` of processes, for a message.
fn left_running(names: &[String]) -> String {
    let mut shown: Vec<&str> = names.iter().map(String::as_str).collect();
    shown.sort_unstable();
    shown.dedup();
    let more = shown.len() > 3;
    shown.truncate(3);
    format!(
        "{} that the tool left running in the sandbox: {}{}",
        match names.len() {
            1 => "a process".to_string(),
            n => format!("{} processes", n),
        },
        shown.join(", "),
        if more { ", ..." } else { "" }
    )
}

/// What one process has done so far.
#[derive(Debug, PartialEq)]
struct Work {
    pid: libc::pid_t,
    name: String,
    /// CPU time in clock ticks, with that of its children that have ended.
    cpu: u64,
    /// It waits for a disk.
    disk: bool,
}

/// The processes below the sandbox's pid 1 that have not ended.
fn work(pgid: libc::pid_t) -> Vec<Work> {
    let mut v: Vec<Work> = below(pgid)
        .into_iter()
        .filter_map(|p| work_of(p, &stat_line(p)?))
        .collect();
    v.sort_unstable_by_key(|w| w.pid);
    v
}

/// The same for one line of `/proc/<pid>/stat`.
fn work_of(pid: libc::pid_t, stat: &str) -> Option<Work> {
    let state = stat_state(stat)?;
    let cpu = (11..=14).filter_map(|n| stat_field::<u64>(stat, n)).sum();
    (state != 'Z').then_some(Work {
        pid,
        name: stat_name(stat)?,
        cpu,
        disk: state == 'D',
    })
}

/// The members of the sandbox's group that are the launcher's own children:
/// the sandbox's pid 1, reparented when `bwrap` ended.
fn first_processes(pgid: libc::pid_t) -> Vec<libc::pid_t> {
    let me = std::process::id() as libc::pid_t;
    members(pgid).filter(|p| ppid(*p) == Some(me)).collect()
}

/// `first_processes`, and every process below them.
fn in_sandbox(pgid: libc::pid_t) -> (Vec<libc::pid_t>, Vec<libc::pid_t>) {
    let all: Vec<(libc::pid_t, libc::pid_t)> = processes().filter_map(|p| Some((p, ppid(p)?))).collect();
    let mut found = first_processes(pgid);
    let own = found.len();
    let mut i = 0;
    while i < found.len() {
        let parent = found[i];
        found.extend(all.iter().filter(|(_, pp)| *pp == parent).map(|(p, _)| *p));
        i += 1;
    }
    let below = found.split_off(own);
    (found, below)
}

/// The processes of the sandbox without its pid 1.
fn below(pgid: libc::pid_t) -> Vec<libc::pid_t> {
    let mut v = in_sandbox(pgid).1;
    v.retain(|p| number_in_sandbox(*p) != Some(1));
    v
}

/// The tool itself: `bwrap`'s pid 1 starts it as process 2 of the sandbox's
/// PID namespace.
fn tool(pgid: libc::pid_t) -> Option<libc::pid_t> {
    let mut all = in_sandbox(pgid).1.into_iter();
    all.find(|p| nspids(*p).len() == sandbox_level() + 1 && number_in_sandbox(*p) == Some(2))
}

/// The place of the sandbox's PID namespace in `nspids`.
fn sandbox_level() -> usize {
    nspids(std::process::id() as libc::pid_t).len()
}

fn number_in_sandbox(p: libc::pid_t) -> Option<libc::pid_t> {
    nspids(p).get(sandbox_level()).copied()
}

/// The numbers of a process in each PID namespace, from the outside in.
fn nspids(p: libc::pid_t) -> Vec<libc::pid_t> {
    let status = std::fs::read_to_string(format!("/proc/{}/status", p)).unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix("NSpid:")).unwrap_or("");
    line.split_whitespace().filter_map(|n| n.parse().ok()).collect()
}

/// `signals` to every process below the sandbox's pid 1. Returns the names of
/// those that got them.
fn signal_all(pgid: libc::pid_t, signals: &[libc::c_int]) -> Vec<String> {
    let (first, left) = in_sandbox(pgid);
    let all = [first, left].concat();
    below(pgid).iter().filter_map(|p| signal(*p, &all, signals)).collect()
}

/// `signals` to a leftover. Returns its name, made safe for the terminal. None
/// if it is gone or a zombie. `sandbox`: the processes found in the sandbox.
fn signal(p: libc::pid_t, sandbox: &[libc::pid_t], signals: &[libc::c_int]) -> Option<String> {
    let fd = crate::spawn::sys::pidfd_open(p).ok()?;
    // the pidfd may be of another process that got the number since: one of
    // the sandbox has its parent there too
    let stat = stat_line(p)?;
    if !sandbox.contains(&stat_field(&stat, 1)?) || stat_state(&stat) == Some('Z') {
        return None;
    }
    let name = stat_name(&stat)?;
    for s in signals {
        // SAFETY: plain syscall on our pidfd.
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                *s,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            )
        };
    }
    Some(name)
}

/// Whether process `p` is still running after the stop signal `sig` and may
/// stop later.
fn may_stop(p: libc::pid_t, sig: libc::c_int) -> bool {
    std::fs::read_to_string(format!("/proc/{}/status", p)).is_ok_and(|s| status_may_stop(&s, sig))
}

/// The same for the text of `/proc/<pid>/status`. A process that ignores the
/// signal does not stop, nor does the first one of a PID namespace.
fn status_may_stop(status: &str, sig: libc::c_int) -> bool {
    let field = |name: &str| status.lines().find_map(|l| l.strip_prefix(name)).unwrap_or("").trim();
    let stopped = field("State:").starts_with(['T', 't', 'Z', 'X']);
    let ignored = u64::from_str_radix(field("SigIgn:"), 16).is_ok_and(|m| m >> (sig - 1) & 1 == 1);
    // its number in each namespace, from the outside in
    let first = field("NSpid:").split_whitespace().skip(1).last() == Some("1");
    !(stopped || ignored || first)
}

/// The process group (field 5) of a `/proc/<pid>/stat` line.
fn stat_pgrp(stat: &str) -> Option<libc::pid_t> {
    stat_field(stat, 2)
}

/// Field `n` after the command name, which may contain spaces and
/// parentheses: 0 is the state, 1 the parent, 2 the process group.
fn stat_field<T: std::str::FromStr>(stat: &str, n: usize) -> Option<T> {
    stat[stat.rfind(')')? + 1..].split_whitespace().nth(n)?.parse().ok()
}

/// The command name, made safe for the terminal.
fn stat_name(stat: &str) -> Option<String> {
    let name = stat.get(stat.find('(')? + 1..stat.rfind(')')?)?;
    Some(super::cli::shown(name.as_ref()))
}

fn stat_state(stat: &str) -> Option<char> {
    stat[stat.rfind(')')? + 1..].trim_start().chars().next()
}

fn is_job_stop(sig: libc::c_int) -> bool {
    matches!(sig, libc::SIGTSTP | libc::SIGTTIN | libc::SIGTTOU)
}

/// bwrap's own exit code; if it was killed, the exit code of the sandbox's
/// pid 1 (which bwrap would have reported), else the same signal (which
/// the launcher then dies of, die_of). `ended`: how, if the launcher has killed
/// both.
fn final_status(outer: libc::c_int, inner: Option<libc::c_int>, ended: Option<End>) -> End {
    if libc::WIFEXITED(outer) {
        return End::Exited(libc::WEXITSTATUS(outer));
    }
    if let Some(e) = ended {
        return e;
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
    fn a_process_of_another_group_says_nothing_about_the_start() {
        let line = |pgrp: i32, faults: u64| format!("7 (bwrap) S 1 {pgrp} {pgrp} 0 -1 64 120 {faults} 0 0 0");
        assert!(never_had_a_child(&line(34, 0), 34));
        assert!(!never_had_a_child(&line(34, 9), 34));
        assert!(!never_had_a_child(&line(0, 0), 34));
    }

    #[test]
    fn names_of_leftovers_are_few() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            left_running(&names(&["node"])),
            "a process that the tool left running in the sandbox: node"
        );
        assert_eq!(
            left_running(&names(&["node", "e", "node", "d", "c"])),
            "5 processes that the tool left running in the sandbox: c, d, e, ..."
        );
    }

    #[test]
    fn a_tool_that_leaves_nothing_costs_no_look() {
        let mut l = Leftovers::default();
        let d = l.working(libc::pid_t::MAX, Instant::now()).unwrap();
        assert!(d <= LEFTOVER_FIRST && l.seen.is_none());
        std::thread::sleep(d);
        let start = Instant::now().checked_sub(LEFTOVER_FIRST).unwrap();
        assert_eq!(l.working(libc::pid_t::MAX, start), Some(LEFTOVER_LOOK));
        assert!(l.seen.is_some());
    }

    #[test]
    fn what_a_process_has_done() {
        let stat = |state: &str, times: &str| format!("7 (a b) c) {} 1 34 34 0 -1 0 0 0 0 0 {} 20 0 1 0", state, times);
        let w = work_of(7, &stat("S", "1 20 300 4000")).unwrap();
        assert_eq!((w.cpu, w.disk, w.name.as_str()), (4321, false, "a b) c"));
        assert_ne!(Some(w), work_of(7, &stat("S", "1 21 300 4000")));
        assert!(work_of(7, &stat("D", "0 0 0 0")).unwrap().disk);
        assert_eq!(work_of(7, &stat("Z", "0 0 0 0")), None);
    }

    #[test]
    fn who_may_still_stop() {
        let status = |state: &str, pids: &str, ignored: u64| {
            format!(
                "Name:\tx\nState:\t{}\nNSpid:\t{}\nSigIgn:\t{:016x}\n",
                state, pids, ignored
            )
        };
        let may = |s: String| status_may_stop(&s, libc::SIGTTIN);
        assert!(may(status("S (sleeping)", "40\t2", 0)));
        assert!(may(status("R (running)", "1", 1 << (libc::SIGTTOU - 1))));
        assert!(!may(status("T (stopped)", "40\t2", 0)));
        assert!(!may(status("S (sleeping)", "40\t2", 1 << (libc::SIGTTIN - 1))));
        assert!(!may(status("S (sleeping)", "39\t1", 0)));
    }

    #[test]
    fn status_of_bwrap_wins_when_it_exited() {
        assert_eq!(final_status(exited(3), None, None), End::Exited(3));
        assert_eq!(final_status(exited(0), Some(exited(9)), None), End::Exited(0));
    }

    #[test]
    fn status_of_a_sandbox_that_the_launcher_has_ended() {
        let ended = Some(End::Exited(1));
        assert_eq!(final_status(libc::SIGKILL, None, ended), End::Exited(1));
        assert_eq!(final_status(libc::SIGKILL, Some(0), ended), End::Exited(1));
        // bwrap ended by itself just before the kill
        assert_eq!(final_status(exited(3), None, ended), End::Exited(3));
    }

    #[test]
    fn cleanup_stops_the_nix_daemon_proxy() {
        use super::super::nixdaemon::{tests as nd, Proxy};
        let d = nd::tmpdir("cleanup");
        let (path, t) = nd::fake_daemon(&d, nd::daemon_reply(38, "2.35.6", 2));
        let p = Proxy::start(&nd::sleeper(), &path, Duration::from_secs(10)).unwrap();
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
    fn proxy_watch_tells_a_dead_proxy_from_a_live_one() {
        use super::super::proxy::Watch;
        let d = std::env::temp_dir().join(format!("flatnix-proxywatch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let live = d.join("session-bus-proxy-live").to_string_lossy().into_owned();
        let dead = d.join("system-bus-proxy-dead").to_string_lossy().into_owned();
        let listener = std::os::unix::net::UnixListener::bind(&live).unwrap();
        // a socket whose listener is gone, as a killed proxy leaves it
        drop(std::os::unix::net::UnixListener::bind(&dead).unwrap());
        // a process that another test starts right now holds a copy of the
        // listener until it runs its program
        let wait_closed = |path: &str| {
            let end = Instant::now() + Duration::from_secs(10);
            while std::os::unix::net::UnixStream::connect(path).is_ok() {
                assert!(Instant::now() < end, "{} still listens", path);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_closed(&dead);
        let pidfd = || {
            // SAFETY: plain syscall; a fresh fd we own.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, libc::getpid(), 0) };
            assert!(fd >= 0);
            unsafe { OwnedFd::from_raw_fd(fd as RawFd) }
        };
        let both = Watch {
            pidfd: pidfd(),
            sockets: vec![live.clone(), dead.clone()],
            log: None,
        };
        assert!(!both.proxy_gone(), "a proxy with a listening socket is alive");
        both.remove_stale_sockets();
        assert!(std::path::Path::new(&live).exists(), "removed a listening socket");
        assert!(!std::path::Path::new(&dead).exists(), "left a stale socket");
        drop(listener);
        wait_closed(&live);
        let gone = Watch {
            pidfd: pidfd(),
            sockets: vec![live.clone()],
            log: None,
        };
        assert!(gone.proxy_gone());
        gone.remove_stale_sockets();
        assert!(!std::path::Path::new(&live).exists());
        // no sockets: nothing to tell from
        assert!(!Watch {
            pidfd: pidfd(),
            sockets: vec![],
            log: None,
        }
        .proxy_gone());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// With a proxy to watch, too, the launcher wakes up to look at what a
    /// tool left running.
    #[test]
    fn a_wait_next_to_the_proxy_ends_for_a_look() {
        // SAFETY: valid set; fresh fds we own.
        let (sfd, pidfd) = unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            let s = libc::signalfd(-1, &set, libc::SFD_CLOEXEC);
            let p = libc::syscall(libc::SYS_pidfd_open, libc::getpid(), 0) as RawFd;
            assert!(s >= 0 && p >= 0);
            (OwnedFd::from_raw_fd(s), OwnedFd::from_raw_fd(p))
        };
        let mut w = super::super::proxy::Watch {
            pidfd,
            sockets: vec![],
            log: None,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let look = Some(Duration::from_millis(50));
            tx.send(matches!(wait(&sfd, None, Some(&mut w), None, look), Wake::Again))
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(true));
    }

    /// [+] A proxy that still listens but accepts nothing (stopped or hung,
    /// its listen backlog full) counts as alive, and telling so does not
    /// block the supervisor: a blocking connect(2) would wait forever.
    #[test]
    fn proxy_watch_does_not_block_on_a_full_backlog() {
        use super::super::proxy::Watch;
        let d = std::env::temp_dir().join(format!("flatnix-proxybacklog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("session-bus-proxy-hung").to_string_lossy().into_owned();
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        // SAFETY: listen(2) on our socket; backlog 0 fills at once.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
        // fill the backlog with connections nobody accepts
        let mut held = Vec::new();
        for _ in 0..64 {
            // SAFETY: socket(2)/connect(2) on a fresh fd we own.
            let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_NONBLOCK, 0) };
            assert!(fd >= 0);
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
            sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
            for (i, c) in path.bytes().enumerate() {
                sa.sun_path[i] = c as libc::c_char;
            }
            let r = unsafe {
                libc::connect(
                    fd.as_raw_fd(),
                    &sa as *const _ as *const libc::sockaddr,
                    std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
                )
            };
            if r != 0 {
                break;
            }
            held.push(fd);
        }
        let p = path.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            // SAFETY: plain syscall; a fresh fd we own.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, libc::getpid(), 0) };
            assert!(fd >= 0);
            let w = Watch {
                pidfd: unsafe { OwnedFd::from_raw_fd(fd as RawFd) },
                sockets: vec![p],
                log: None,
            };
            let _ = tx.send((w.proxy_gone(), {
                w.remove_stale_sockets();
                true
            }));
        });
        let got = rx.recv_timeout(Duration::from_secs(5));
        assert_eq!(got, Ok((false, true)), "blocked on, or misjudged, a full backlog");
        assert!(std::path::Path::new(&path).exists(), "removed a listening socket");
        drop(held);
        drop(listener);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn status_of_reparented_pid1_when_bwrap_was_killed() {
        // bwrap killed by SIGTERM (status = signal number), pid 1 exited 115
        assert_eq!(final_status(libc::SIGTERM, Some(exited(115)), None), End::Exited(115));
    }

    #[test]
    fn signal_deaths_are_reported_not_raised() {
        // pid 1 died of SIGSYS after bwrap was killed; bwrap killed alone
        assert_eq!(
            final_status(libc::SIGKILL, Some(libc::SIGSYS), None),
            End::Signaled(libc::SIGSYS)
        );
        assert_eq!(final_status(libc::SIGKILL, None, None), End::Signaled(libc::SIGKILL));
    }
}
