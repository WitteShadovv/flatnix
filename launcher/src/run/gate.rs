// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] bwrap waits after its last mount until the launcher has compared the
//! mounts (places.rs) and connected the network (netns.rs), and starts the
//! app only if the launcher says so (architecture.md 6.3).
//!
//! The last step of bwrap is `--file`, which copies a file into the sandbox.
//! It reads from one end of a socket pair. In the launcher's end lies a byte
//! that nobody has read:
//!
//! * If the launcher closes its end while the byte is there, the kernel
//!   resets the connection. bwrap fails to read and ends. This is also what
//!   happens when the launcher dies, whenever and however that happens. No
//!   process has to live on to stop the app.
//! * To let the app start the launcher takes the byte and then closes its end.
//!   bwrap reads the end of an empty file and goes on.
//!
//! bwrap creates the file before it reads, which tells the launcher that all
//! mounts are made. bwrap's child has not entered the user namespace of the
//! app yet, so no app can look into it, even one that shares its PID
//! namespace (--block-fd comes after that).

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use super::bwrap::{Bwrap, FdSource};
use super::netns::{self, Mode};
use super::places::{self, Place};
use super::supervise;
use crate::spawn::{identity, sys};
use crate::util::{self, Error};

/// The file that bwrap creates. It stays in the sandbox, empty.
const READY: &str = "/.flatnix-ready";

/// How long the launcher tries to look into a sandbox that it has no access
/// to. The kernel can refuse it for a moment while bwrap still changes its
/// privileges.
const DENIED: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 5000 });

/// What the launcher does before bwrap starts the app.
pub struct Pending {
    places: Vec<Place>,
    /// `options.network` and pasta.
    net: Option<(Mode, String)>,
    /// The launcher's end of the socket pair, with the byte in it.
    gate: UnixStream,
    /// What bwrap writes for `--info-fd`.
    info: std::fs::File,
    /// The launcher's mount table from before the start.
    mounts: Vec<u8>,
}

impl Pending {
    /// Let bwrap wait at the end of the mounts so far. `None` if there is
    /// nothing to do, and in a dry run.
    pub fn new(bw: &mut Bwrap, places: Vec<Place>, net: Option<(Mode, String)>) -> util::Result<Option<Box<Pending>>> {
        if places.is_empty() && net.is_none() {
            return Ok(None);
        }
        let failed = |e| Error::setup(format!("socketpair: {}", e));
        let (gate, mut theirs) = UnixStream::pair().map_err(failed)?;
        theirs.write_all(b"n").map_err(failed)?;
        bw.add_fd_arg("--file", "gate", FdSource::Owned(theirs.into()), Some(READY));
        if bw.dry {
            return Ok(None);
        }
        let info = bw.fd_of("info").ok_or_else(|| Error::setup("bwrap has no --info-fd"))?;
        let info = info
            .try_clone_to_owned()
            .map_err(|e| Error::setup(e.to_string()))?
            .into();
        Ok(Some(Box::new(Pending {
            places,
            net,
            gate,
            info,
            mounts: places::table("self").map_err(Error::setup)?,
        })))
    }

    /// Do it, for the sandbox of `bwrap`, which leads its process group. `Ok`
    /// also if bwrap has failed: it says why itself. After an error nothing
    /// of the sandbox is left. `stopped` is called with the signal that has
    /// stopped bwrap. If a signal asks for the end, bwrap waits on until the
    /// result is dropped.
    pub fn finish(mut self, bwrap: libc::pid_t, stopped: &dyn Fn(libc::c_int)) -> Result<Option<Pending>, String> {
        let r = self.pass(bwrap, stopped);
        if r.is_err() {
            // bwrap would end by itself, but with a message of its own
            // SAFETY: plain syscall.
            unsafe { libc::kill(-bwrap, libc::SIGKILL) };
        }
        r.map(|started| (!started).then_some(self))
    }

    /// Whether the app starts.
    fn pass(&mut self, bwrap: libc::pid_t, stopped: &dyn Fn(libc::c_int)) -> Result<bool, String> {
        let Some((child, root)) = self.wait(bwrap, stopped)? else {
            return Ok(false);
        };
        places::check(child, &root, &self.places, &self.mounts)?;
        if let Some((mode, pasta)) = &self.net {
            netns::connect(*mode, pasta, child)
                .map_err(|e| format!("options.network: {} (docs/troubleshooting.md, \"Network control\")", e))?;
        }
        // the app starts once `gate` is closed after this
        let r = self.gate.read_exact(&mut [0]);
        r.map(|()| true).map_err(|e| format!("releasing bwrap: {}", e))
    }

    /// Wait until bwrap has made its last mount: its child, and the root
    /// directory of the sandbox. `None` if bwrap or that child has ended, or
    /// if a signal asks for that. The supervisor sees to it.
    fn wait(
        &self,
        bwrap: libc::pid_t,
        stopped: &dyn Fn(libc::c_int),
    ) -> Result<Option<(libc::pid_t, OwnedFd)>, String> {
        let pidfd = sys::pidfd_open(bwrap).map_err(|e| format!("pidfd_open: {}", e))?;
        let start = Instant::now();
        let mut refused: Option<Instant> = None;
        loop {
            match self.sandbox() {
                Ok(s) => return Ok(Some(s)),
                Err(e) if e.kind() == ErrorKind::NotFound => refused = None,
                // the sandbox has ended
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) => return Ok(None),
                Err(e) if refused.get_or_insert_with(Instant::now).elapsed() > DENIED => {
                    return Err(format!("the launcher cannot look into the sandbox: {}", e));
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
            if unsafe { libc::ppoll(&mut p, 1, &t, std::ptr::null()) } > 0 || supervise::asked_to_stop() {
                return Ok(None);
            }
            // SAFETY: zeroed siginfo is a valid out-parameter, bwrap is our
            // child. Its end is left for the supervisor.
            let (pid, sig) = unsafe {
                let mut stop: libc::siginfo_t = std::mem::zeroed();
                libc::waitid(
                    libc::P_PID,
                    bwrap as libc::id_t,
                    &mut stop,
                    libc::WSTOPPED | libc::WNOHANG,
                );
                (stop.si_pid(), stop.si_status())
            };
            if pid == bwrap {
                stopped(sig);
            }
        }
    }

    /// `NotFound` as long as bwrap is not ready.
    fn sandbox(&self) -> std::io::Result<(libc::pid_t, OwnedFd)> {
        let mut info = [0; 4096];
        let n = self.info.read_at(&mut info, 0)?;
        // nothing yet, or not all of it
        let child = identity::parse_child_pid(&info[..n]).map_err(|_| ErrorKind::NotFound)?;
        // SAFETY: signal 0 only asks whether the process exists.
        if unsafe { libc::kill(child, 0) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // bwrap keeps the new root there until all is mounted
        let dir = format!("/proc/{}/root/newroot", child);
        let root = util::open_fd(&dir, libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC, 0)?;
        sys::openat2(root.as_raw_fd(), READY, libc::O_PATH, libc::RESOLVE_IN_ROOT)?;
        Ok((child, root))
    }
}

/// Starts of a real bwrap, for the tests here and in places.rs.
#[cfg(test)]
pub mod tests_support {
    use std::os::fd::RawFd;
    use std::os::unix::process::CommandExt;

    use super::*;

    pub fn real_bwrap() -> Option<String> {
        let bwrap = std::env::var("FLATNIX_TEST_BWRAP").ok();
        if bwrap.is_none() {
            crate::test_skip("FLATNIX_TEST_BWRAP not set");
        }
        bwrap
    }

    /// Run `script` in a sandbox with the mounts `add` as a launch does. bwrap
    /// gets what `change` makes of its arguments. What the script printed, or
    /// why it did not run.
    pub fn start(
        bwrap: &str,
        net: Option<(Mode, String)>,
        add: &dyn Fn(&mut Bwrap),
        change: &dyn Fn(&mut Vec<String>),
        script: &str,
    ) -> Result<String, String> {
        let mut bw = Bwrap::new(false);
        bw.add(&["--unshare-user", "--unshare-pid", "--unshare-net", "--disable-userns"]);
        for d in ["/nix", "/usr", "/bin", "/lib", "/lib64"] {
            bw.add(&["--ro-bind-try", d, d]);
        }
        bw.add(&["--proc", "/proc"]);
        bw.add_fd_arg("--info-fd", "info", FdSource::Owned(memfd().unwrap()), None);
        add(&mut bw);
        let places = places::settle(&mut bw);
        let pending = Pending::new(&mut bw, places, net)
            .unwrap()
            .expect("bwrap does not wait");
        let mut fin = bw.finish(bwrap, None).unwrap();
        let args = std::fs::read(format!("/proc/self/fd/{}", fin.argv[2])).unwrap();
        let args = String::from_utf8(args).unwrap();
        let mut args: Vec<String> = args.split_terminator('\0').map(String::from).collect();
        change(&mut args);
        let args = args.iter().map(|a| format!("{}\0", a)).collect::<String>();
        let args = util::sealed_memfd("args", args.as_bytes()).unwrap();
        fin.argv[2] = args.as_raw_fd().to_string();
        fin.inherit.push(args);
        let mut cmd = std::process::Command::new(&fin.argv[0]);
        cmd.args(&fin.argv[1..])
            .args(["--", "/bin/sh", "-c", script])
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
        let r = pending.finish(child.id() as libc::pid_t, &|_| {});
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        if let Err(e) = &r {
            assert_eq!(text, "", "the app ran: {}", e);
        }
        r.map(|_| text)
    }

    pub fn memfd() -> std::io::Result<OwnedFd> {
        use std::os::fd::FromRawFd;
        // SAFETY: a valid name, and a fresh fd.
        unsafe {
            match libc::memfd_create(c"info".as_ptr(), libc::MFD_CLOEXEC) {
                -1 => Err(std::io::Error::last_os_error()),
                fd => Ok(OwnedFd::from_raw_fd(fd)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::{memfd, real_bwrap, start};
    use super::*;

    const ECHO: &str = "echo started";

    /// An app that has to be kept off some of the network never runs without
    /// that.
    #[test]
    fn no_app_without_its_network() {
        let Some(bwrap) = real_bwrap() else { return };
        for mode in [Mode::NoLoopback, Mode::NoLan] {
            for pasta in ["/nonexistent/flatnix-test-pasta", "false"] {
                let net = Some((mode, pasta.to_string()));
                let e = start(&bwrap, net, &|_| {}, &|_| {}, ECHO).unwrap_err();
                assert!(e.starts_with("options.network: "), "{}", e);
                assert!(e.contains("docs/troubleshooting.md"), "{}", e);
            }
        }
    }

    /// bwrap waits even if nobody tells it why, and ends when the launcher
    /// closes its end.
    #[test]
    fn bwrap_ends_without_a_word_of_the_launcher() {
        let mut bw = Bwrap::new(false);
        let net = Some((Mode::NoLan, String::new()));
        let info = std::fs::File::open("/dev/null").unwrap();
        bw.add_fd_arg("--info-fd", "info", FdSource::Owned(info.into()), None);
        let p = Pending::new(&mut bw, Vec::new(), net).unwrap().unwrap();
        assert!(!p.mounts.is_empty(), "no mount table from before the start");
        // what bwrap has
        let theirs = bw.fd_of("gate").unwrap().try_clone_to_owned().unwrap();
        let mut theirs = UnixStream::from(theirs);
        theirs.set_nonblocking(true).unwrap();
        let e = theirs.read(&mut [0; 8]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::WouldBlock);
        drop(p);
        // a child that another test has forked can have a copy for a moment
        theirs.set_nonblocking(false).unwrap();
        theirs.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let e = theirs.read(&mut [0; 8]).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::ConnectionReset);
    }

    /// The start ends if the launcher is refused a look into the sandbox. The
    /// time for that begins with the first refusal, however long bwrap took.
    #[test]
    fn a_slow_bwrap_does_not_use_up_the_time_for_a_refusal() {
        // SAFETY: the child makes only plain syscalls.
        let bwrap = unsafe {
            let pid = libc::fork();
            if pid == 0 {
                // the kernel lets nobody look into it then
                libc::prctl(libc::PR_SET_DUMPABLE, 0);
                libc::poll(std::ptr::null_mut(), 0, 20_000);
                libc::_exit(0);
            }
            pid
        };
        let (gate, _theirs) = UnixStream::pair().unwrap();
        let info: std::fs::File = memfd().unwrap().into();
        let writer = info.try_clone().unwrap();
        let p = Pending {
            places: Vec::new(),
            net: None,
            gate,
            info,
            mounts: Vec::new(),
        };
        let start = Instant::now();
        let slow = std::thread::spawn(move || {
            std::thread::sleep(DENIED + DENIED / 2);
            writer
                .write_all_at(format!("{{ \"child-pid\": {} }}", bwrap).as_bytes(), 0)
                .unwrap();
        });
        let e = p.wait(bwrap, &|_| {}).unwrap_err();
        let time = start.elapsed();
        slow.join().unwrap();
        // SAFETY: our child.
        unsafe {
            libc::kill(bwrap, libc::SIGKILL);
            libc::waitpid(bwrap, std::ptr::null_mut(), 0);
        }
        assert!(e.contains("cannot look into the sandbox"), "{}", e);
        assert!(time > DENIED * 2, "{:?}", time);
    }

    /// End to end with a real pasta: a shell prints the namespace's
    /// interfaces and rules. `FLATNIX_TEST_PASTA=$(command -v pasta)`.
    #[test]
    fn the_network_is_connected_before_the_app_runs() {
        let Some(bwrap) = real_bwrap() else { return };
        let Ok(pasta) = std::env::var("FLATNIX_TEST_PASTA") else {
            crate::test_skip("FLATNIX_TEST_PASTA not set");
            return;
        };
        for mode in [Mode::NoLoopback, Mode::NoLan] {
            let script = format!(
                "PATH={}; cat /proc/net/dev; command -v ip >/dev/null && ip rule",
                std::env::var("PATH").unwrap()
            );
            let net = Some((mode, pasta.clone()));
            let text = start(&bwrap, net, &|_| {}, &|_| {}, &script).unwrap();
            let ifaces: Vec<&str> = text
                .lines()
                .filter_map(|l| l.split_once(':').map(|(n, _)| n.trim()))
                .filter(|n| !n.is_empty() && !n.contains('|') && *n != "lo")
                .collect();
            assert!(!ifaces.is_empty(), "{}: no interface but lo:\n{}", mode.name(), text);
            if text.contains("lookup local") {
                // the host's addresses are refused in both modes, the LAN
                // ranges only under no-lan
                assert_eq!(
                    text.contains("to 10.0.0.0/8 prohibit"),
                    mode == Mode::NoLan,
                    "{}: rules:\n{}",
                    mode.name(),
                    text
                );
            }
        }
    }
}
