// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The Nix daemon of a cli sandbox with `allowNixDaemon`
//! (docs/cli-sandbox.md 5.9).
//!
//! * The untrusted proxy: `nix daemon --force-untrusted` (experimental
//!   feature `daemon-trust-override`) from the entry's Nix package, started
//!   per instance in a bubblewrap sandbox of its own with a clean
//!   environment and the host's Nix configuration only. It listens on a socket in the
//!   instance's private directory, which the app's sandbox gets at
//!   /nix/var/nix/daemon-socket/socket. Nix applies every trusted-only check
//!   (restricted settings, unsigned imports, input-addressed
//!   `buildDerivation`) in the proxy before it forwards the connection to
//!   the host's daemon, so the tool is an untrusted client even when the
//!   user is in `trusted-users`. The launcher keeps it for the sandbox's
//!   lifetime and kills it on exit; it dies with the launcher.
//! * The handshake: the first messages of the daemon protocol, up to the
//!   daemon's answer whether the client is trusted. It checks that the
//!   proxy answers "not trusted" before the sandbox starts, and on the
//!   direct socket (`nixDaemonTrust = "inherit"`, or a Nix without the
//!   feature) it tells the user that the tool has root-equivalent access.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use super::bwrap::Bwrap;
use super::{cli, etcfiles};
use crate::context::Context;
use crate::profile::Cli;
use crate::util::{self, Error};

/// `WORKER_MAGIC_1`, sent by the client.
pub const MAGIC_CLIENT: u64 = 0x6e69_7863;
/// `WORKER_MAGIC_2`, the daemon's answer.
pub const MAGIC_DAEMON: u64 = 0x6478_696f;
/// The protocol version the handshake announces: 1.37, the last before
/// feature negotiation (1.38), so the exchange is the same for every
/// daemon that knows the trust word (1.35+).
pub const CLIENT_VERSION: u64 = (1 << 8) | 37;
/// close_range(2) flag: mark the fds close-on-exec instead of closing them.
const CLOSE_RANGE_CLOEXEC: libc::c_uint = 1 << 2;
/// Upper bound of the daemon's version string.
const MAX_VERSION_LEN: u64 = 256;
/// The daemon's log messages: the end of a work phase, and a log line.
const STDERR_LAST: u64 = 0x616c_7473;
const STDERR_NEXT: u64 = 0x6f6c_6d67;

/// Where the proxy's socket directory is inside the proxy's own sandbox.
pub const PROXY_DIR_INSIDE: &str = "/run/flatnix-nix-proxy";
/// The host daemon's socket directory.
pub const HOST_SOCKET_DIR: &str = "/nix/var/nix/daemon-socket";

/// The daemon's answer whether this client is trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Trusted,
    NotTrusted,
    /// Trust word 0, or a daemon older than protocol 1.35.
    Unknown,
}

/// What the handshake learned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    /// The daemon's Nix version (protocol 1.33+).
    pub version: Option<String>,
    pub trust: Trust,
}

fn read_u64<S: Read>(s: &mut S) -> Result<u64, String> {
    let mut b = [0u8; 8];
    s.read_exact(&mut b)
        .map_err(|e| format!("reading from the daemon: {}", e))?;
    Ok(u64::from_le_bytes(b))
}

fn write_u64<S: Write>(s: &mut S, v: u64) -> Result<(), String> {
    s.write_all(&v.to_le_bytes())
        .map_err(|e| format!("writing to the daemon: {}", e))
}

/// The client side of the daemon handshake on `s`, up to the trust word:
/// magic, the daemon's version, our version (1.37), no CPU affinity, no
/// reserved space, then the daemon's version string and trust word where
/// the negotiated protocol has them.
pub fn handshake<S: Read + Write>(s: &mut S) -> Result<Hello, String> {
    write_u64(s, MAGIC_CLIENT)?;
    let magic = read_u64(s)?;
    if magic != MAGIC_DAEMON {
        return Err(format!("not a Nix daemon (magic {:#x})", magic));
    }
    let daemon = read_u64(s)?;
    if daemon >> 8 != 1 {
        return Err(format!("unsupported daemon protocol {:#x}", daemon));
    }
    let minor = (daemon & 0xff).min(CLIENT_VERSION & 0xff);
    write_u64(s, CLIENT_VERSION)?;
    if minor >= 14 {
        // CPU affinity: none
        write_u64(s, 0)?;
    }
    if minor >= 11 {
        // reserveSpace: no
        write_u64(s, 0)?;
    }
    let version = if minor >= 33 {
        let n = read_u64(s)?;
        if n > MAX_VERSION_LEN {
            return Err(format!("daemon version string of {} bytes", n));
        }
        let padded = (n as usize).div_ceil(8) * 8;
        let mut b = vec![0u8; padded];
        s.read_exact(&mut b)
            .map_err(|e| format!("reading from the daemon: {}", e))?;
        b.truncate(n as usize);
        Some(String::from_utf8_lossy(&b).into_owned())
    } else {
        None
    };
    let trust = if minor >= 35 {
        match read_u64(s)? {
            0 => Trust::Unknown,
            1 => Trust::Trusted,
            2 => Trust::NotTrusted,
            t => return Err(format!("unknown trust word {}", t)),
        }
    } else {
        Trust::Unknown
    };
    Ok(Hello { version, trust })
}

/// Read on `s`, after [`handshake`], up to the end of the daemon's first
/// work phase (`STDERR_LAST`, skipping log lines). A client that hangs up
/// before then interrupts the daemon, which logs "unexpected Nix daemon
/// error" (for the proxy: the host's daemon, which the proxy forwards
/// to). Best effort: anything else ends the reading, and the trust word
/// stands.
pub fn finish_handshake<S: Read>(s: &mut S) {
    for _ in 0..64 {
        match read_u64(s) {
            Ok(STDERR_LAST) => return,
            Ok(STDERR_NEXT) => {
                let n = match read_u64(s) {
                    Ok(n) if n <= 65536 => n,
                    _ => return,
                };
                let padded = n.div_ceil(8) * 8;
                if std::io::copy(&mut s.take(padded), &mut std::io::sink()).ok() != Some(padded) {
                    return;
                }
            }
            _ => return,
        }
    }
}

/// Connect to the daemon socket at `path` (`timeout` for every read and
/// write).
pub fn connect(path: &str, timeout: Duration) -> std::io::Result<UnixStream> {
    let s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    Ok(s)
}

/// The handshake with the daemon listening at `path`.
pub fn query(path: &str, timeout: Duration) -> Result<Hello, String> {
    let mut s = connect(path, timeout).map_err(|e| format!("{}: {}", path, e))?;
    let h = handshake(&mut s)?;
    finish_handshake(&mut s);
    Ok(h)
}

/// How long the launcher waits for the proxy's answer.
pub const START_TIMEOUT: Duration = Duration::from_secs(20);

/// The launch error when the proxy of cli entry `name` failed. It names
/// what to check, never `nixDaemonTrust = "inherit"`: for a user in
/// `trusted-users` that setting is root-equivalent, and a launch error is
/// no place to suggest it (docs/cli-sandbox.md 5.9 has it with its warning).
pub fn refusal(name: &str, why: &str) -> String {
    format!(
        "allowNixDaemon: {}. Refusing to start cli.{} without its untrusted Nix daemon proxy: \
         check that the host's nix-daemon is running (systemctl status nix-daemon.socket), that \
         bubblewrap can create user and network namespaces here, and see FLATNIX_DEBUG=1 for the \
         proxy's command line and errors (docs/cli-sandbox.md 5.9)",
        why, name
    )
}

/// The message printed at each launch when the sandbox reaches the daemon
/// as a trusted client.
pub const TRUSTED_WARNING: &str =
    "allowNixDaemon: you are a trusted Nix user. This tool has root-equivalent access through the daemon";

/// What the sandbox gets at /nix/var/nix/daemon-socket.
#[derive(Debug, PartialEq, Eq)]
pub enum Socket<P> {
    /// The proxy's socket directory `dir`, with the running proxy.
    Proxy { dir: String, proxy: P },
    /// The host daemon's socket directory, with the user's own trust;
    /// `why` for the trusted-user warning.
    Direct { why: &'static str },
}

impl<P> Socket<P> {
    /// The host directory bound at /nix/var/nix/daemon-socket.
    pub fn source(&self) -> &str {
        match self {
            Socket::Proxy { dir, .. } => dir,
            Socket::Direct { .. } => HOST_SOCKET_DIR,
        }
    }
}

/// The socket of a cli sandbox with `allowNixDaemon`: with a proxy
/// (`proxy_nix`, the profile's `nixDaemonProxy`) the directory `dir` once
/// `start(nix, dir)` has the proxy running; without one the host's socket.
/// A proxy that does not start is the error: it never falls back to the
/// host's socket, which has the user's own trust.
pub fn choose<P>(
    proxy_nix: Option<&str>,
    trust: Option<&str>,
    dir: &str,
    start: impl FnOnce(&str, &str) -> Result<P, String>,
) -> Result<Socket<P>, String> {
    match proxy_nix {
        Some(nix) => Ok(Socket::Proxy {
            dir: dir.to_string(),
            proxy: start(nix, dir)?,
        }),
        None if trust == Some("untrusted") => Ok(Socket::Direct {
            why: "the entry's Nix cannot run the untrusted proxy",
        }),
        None => Ok(Socket::Direct {
            why: "nixDaemonTrust = \"inherit\"",
        }),
    }
}

/// The warning for the daemon's answer `h` on the direct socket: only
/// when it trusts us.
pub fn trusted_warning(h: &Hello, why: &str) -> Option<String> {
    (h.trust == Trust::Trusted).then(|| format!("{} ({})", TRUSTED_WARNING, why))
}

/// The direct socket (no proxy): ask the daemon at `socket` whether we are
/// trusted and say so when we are. A daemon that does not answer is only
/// a debug message: the sandbox starts as before.
pub fn warn_if_trusted(socket: &str, why: &str) {
    match query(socket, Duration::from_secs(2)) {
        Ok(h) => match trusted_warning(&h, why) {
            Some(w) => crate::warn(&w),
            None => crate::debug(&format!("allowNixDaemon: the daemon reports trust {:?}", h.trust)),
        },
        Err(e) => crate::debug(&format!("allowNixDaemon: no handshake with the daemon: {}", e)),
    }
}

/// Gives the cli sandbox of `cfg` the Nix daemon: the socket, the host's Nix
/// configuration and `NIX_PATH`. Returns the proxy if there is one. It has to
/// live as long as the sandbox.
pub(super) fn add_daemon(
    bw: &mut Bwrap,
    cfg: &Cli,
    ctx: &Context,
    bwrap_path: &str,
    instance_dir: &str,
) -> util::Result<Option<Box<Proxy>>> {
    let mut running = None;
    let sock_dir = HOST_SOCKET_DIR;
    if !util::is_dir(sock_dir) {
        crate::warn("allowNixDaemon: /nix/var/nix/daemon-socket does not exist");
    } else {
        // With a proxy the tool reaches the daemon as an untrusted
        // client, through a per-instance `nix daemon
        // --force-untrusted` (docs/cli-sandbox.md 5.9). A proxy
        // that does not start or does not answer "untrusted"
        // refuses the launch: it never falls back to the socket
        // with the user's trust.
        let socket = choose(
            cfg.nix_daemon_proxy.as_deref(),
            cfg.nix_daemon_trust.as_deref(),
            &format!("{}-private/nix-daemon", instance_dir),
            |nix, dir| {
                if bw.dry {
                    return Ok(None);
                }
                util::mkdir_p(dir, 0o700).map_err(|e| format!("{}: {}", dir, e))?;
                let conf = etcfiles::nix_config("/etc/nix", "/").files();
                let argv = proxy_argv(bwrap_path, nix, dir, &conf);
                crate::debug(&format!(
                    "allowNixDaemon: starting the untrusted daemon proxy: {}",
                    argv.join(" ")
                ));
                let sock = format!("{}/socket", dir);
                Proxy::start(&argv, &sock, START_TIMEOUT).map(Some)
            },
        )
        .map_err(|e| Error::setup(refusal(&cfg.name, &e)))?;
        bw.add(&["--ro-bind", socket.source(), sock_dir]);
        bw.set_env("NIX_REMOTE", "daemon");
        match socket {
            Socket::Proxy { proxy, .. } => running = proxy.map(Box::new),
            Socket::Direct { why } => {
                if !bw.dry {
                    warn_if_trusted(&format!("{}/socket", sock_dir), why);
                }
            }
        }
    }
    // the host's Nix configuration, file by file at its resolved
    // target: on NixOS /etc/nix/* are links into /etc/static, which
    // the sandbox does not have (docs/cli-sandbox.md 5.9)
    let conf = etcfiles::nix_config("/etc/nix", "/");
    let files = conf.files();
    for (real, dest) in &files {
        bw.add(&["--ro-bind", real, dest]);
    }
    for w in etcfiles::nix_config_warnings(&conf, "/", &util::may_read) {
        crate::warn(&format!("allowNixDaemon: {}", w));
    }
    if !conf.left.is_empty() {
        let left: Vec<&str> = conf.left.iter().map(|(p, _)| p.as_str()).collect();
        crate::debug(&format!(
            "allowNixDaemon: not bound (not a file every user can read): {}",
            left.join(" ")
        ));
    }
    // the search path of nix-shell and <nixpkgs>, unless the user
    // set or unset it (env, envPassthrough)
    if !bw.env.contains_key("NIX_PATH") && !ctx.env.contains_key("NIX_PATH") {
        let host = match std::env::var("NIX_PATH") {
            Ok(v) => Some(v),
            Err(std::env::VarError::NotPresent) => None,
            // nothing of it is kept
            Err(std::env::VarError::NotUnicode(_)) => Some(":".into()),
        };
        let (value, dropped) = cli::nix_path(host.as_deref(), cli::nix_conf_sets_path(&files), &util::realpath);
        if let Some(v) = value {
            bw.set_env("NIX_PATH", &v);
        }
        if !dropped.is_empty() {
            crate::debug(&format!(
                "allowNixDaemon: left out of NIX_PATH (not in the store or the flake registry): {}",
                cli::nix_path_names(&dropped)
            ));
        }
    }
    Ok(running)
}

/// The proxy's command line: bwrap with the store and the host daemon's
/// socket directory read-only, `dir` (the proxy's socket directory) at
/// [`PROXY_DIR_INSIDE`], every namespace unshared (and no further user
/// namespace inside) and a clean environment, then `nix daemon
/// --force-untrusted` forwarding to the host's daemon.
///
/// Its Nix configuration is the host's only: `conf` (target, `/etc/nix/<name>`)
/// as the sandbox gets it, never the user's (`NIX_USER_CONF_FILES` empty, no
/// `NIX_CONFIG`). The proxy forwards its own settings to the daemon as a
/// trusted client, so a user setting such as `sandbox = false` must not
/// reach it; the host's are the daemon's own. They also decide which of the
/// tool's substituters the proxy accepts, as the daemon would for an
/// untrusted client.
pub fn proxy_argv(bwrap: &str, nix: &str, dir: &str, conf: &[(String, String)]) -> Vec<String> {
    let sock_inside = format!("{}/socket", PROXY_DIR_INSIDE);
    let upstream = format!("unix://{}/socket", HOST_SOCKET_DIR);
    let mut v: Vec<String> = [
        bwrap,
        "--unshare-all",
        // a user namespace for certain, and no further one inside: the
        // daemon only forwards, it needs none
        "--unshare-user",
        "--disable-userns",
        "--die-with-parent",
        "--new-session",
        "--ro-bind",
        "/nix/store",
        "/nix/store",
        "--ro-bind",
        HOST_SOCKET_DIR,
        HOST_SOCKET_DIR,
        "--bind",
        dir,
        PROXY_DIR_INSIDE,
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for (real, dest) in conf {
        v.extend(["--ro-bind".to_string(), real.clone(), dest.clone()]);
    }
    v.extend(
        [
            "--clearenv",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "NIX_USER_CONF_FILES",
            "",
            "--setenv",
            "NIX_STATE_DIR",
            "/tmp",
            "--setenv",
            "NIX_DAEMON_SOCKET_PATH",
            &sock_inside,
            "--",
            nix,
            "--extra-experimental-features",
            "nix-command daemon-trust-override",
            "daemon",
            "--force-untrusted",
            "--store",
            &upstream,
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    v
}

/// A running proxy: killed (with its whole sandbox) when dropped.
#[derive(Debug)]
pub struct Proxy {
    child: Option<std::process::Child>,
    socket: String,
}

impl Proxy {
    /// Run `argv` (the proxy, [`proxy_argv`]) in its own process group,
    /// killed if the launcher dies, and wait until `socket` answers the
    /// handshake, within `timeout`. Refused unless the answer is "not
    /// trusted".
    pub fn start(argv: &[String], socket: &str, timeout: Duration) -> Result<Proxy, String> {
        use std::os::unix::process::CommandExt;
        let (prog, args) = argv.split_first().ok_or("no proxy command")?;
        // SAFETY: getpid has no preconditions.
        let parent = unsafe { libc::getpid() };
        let mut cmd = std::process::Command::new(prog);
        cmd.args(args)
            .env_clear()
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        if !crate::debug_enabled() {
            // `nix daemon` logs every connection
            cmd.stderr(std::process::Stdio::null());
        }
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                // its own process group: a signal to the launcher's group
                // (the terminal's ^C, `timeout`) is forwarded to the
                // sandbox and must not end the daemon under it
                libc::setpgid(0, 0);
                // dies with the launcher (bwrap --die-with-parent takes
                // the proxy's own sandbox with it)
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0);
                if libc::getppid() != parent {
                    libc::_exit(1);
                }
                // no fd of the launcher's stays open in the proxy (as for
                // the D-Bus proxy: flatnix-spawn holds a caller's fds,
                // inheritable for the payload, while it starts a relaunch)
                if libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, CLOSE_RANGE_CLOEXEC) != 0 {
                    let max = match libc::sysconf(libc::_SC_OPEN_MAX) {
                        n if n > 0 => n.min(65536) as libc::c_int,
                        _ => 4096,
                    };
                    for fd in 3..max {
                        let fl = libc::fcntl(fd, libc::F_GETFD);
                        if fl >= 0 {
                            libc::fcntl(fd, libc::F_SETFD, fl | libc::FD_CLOEXEC);
                        }
                    }
                }
                Ok(())
            });
        }
        let child = cmd.spawn().map_err(|e| format!("{}: {}", prog, e))?;
        let mut p = Proxy {
            child: Some(child),
            socket: socket.to_string(),
        };
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(c) = p.child.as_mut() {
                if let Ok(Some(st)) = c.try_wait() {
                    p.child = None;
                    return Err(format!("the daemon proxy exited ({})", st));
                }
            }
            match connect(socket, Duration::from_secs(5)) {
                Ok(mut s) => {
                    let h = handshake(&mut s)?;
                    finish_handshake(&mut s);
                    if h.trust != Trust::NotTrusted {
                        return Err(format!("the daemon proxy reports trust {:?}, not untrusted", h.trust));
                    }
                    crate::debug(&format!(
                        "allowNixDaemon: untrusted daemon proxy (Nix {}) at {}",
                        h.version.as_deref().unwrap_or("?"),
                        socket
                    ));
                    return Ok(p);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                    ) => {}
                Err(e) => return Err(format!("{}: {}", socket, e)),
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "the daemon proxy did not answer on {} within {:?}",
                    socket, timeout
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(|c| c.id())
    }

    pub fn socket(&self) -> &str {
        &self.socket
    }

    /// Kill the proxy and reap it. bwrap's `--die-with-parent` ends the
    /// proxy's sandbox (the daemon and its per-connection workers, in a
    /// pid namespace) with it.
    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
            let _ = std::fs::remove_file(&self.socket);
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    pub(crate) fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("flatnix-nixd-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn le(v: &[u64]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    /// A daemon's side of the handshake: protocol `minor`, version string,
    /// trust word (what a daemon of that protocol sends).
    pub(crate) fn daemon_reply(minor: u64, version: &str, trust: u64) -> Vec<u8> {
        let mut out = le(&[MAGIC_DAEMON, (1 << 8) | minor]);
        if minor >= 33 {
            out.extend(le(&[version.len() as u64]));
            let mut b = version.as_bytes().to_vec();
            b.resize(version.len().div_ceil(8) * 8, 0);
            out.extend(b);
        }
        if minor >= 35 {
            out.extend(le(&[trust]));
        }
        out.extend(le(&[STDERR_LAST]));
        out
    }

    /// A fake daemon on a socket in `dir`: answers one connection with
    /// `reply` and returns what the client sent.
    pub(crate) fn fake_daemon(dir: &std::path::Path, reply: Vec<u8>) -> (String, std::thread::JoinHandle<Vec<u8>>) {
        let path = dir.join("socket");
        let l = UnixListener::bind(&path).unwrap();
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut got = vec![0u8; 8];
            c.read_exact(&mut got).unwrap();
            c.write_all(&reply).unwrap();
            let mut rest = Vec::new();
            let _ = c.read_to_end(&mut rest);
            got.extend(rest);
            got
        });
        (path.to_str().unwrap().to_string(), t)
    }

    #[test]
    fn handshake_trusted_untrusted_unknown() {
        for (minor, trust, want) in [
            (38, 1, Trust::Trusted),
            (38, 2, Trust::NotTrusted),
            (37, 0, Trust::Unknown),
            // a daemon older than the trust word
            (34, 9, Trust::Unknown),
        ] {
            let d = tmpdir(&format!("hs-{}-{}", minor, trust));
            let (path, t) = fake_daemon(&d, daemon_reply(minor, "2.35.6", trust));
            let h = query(&path, Duration::from_secs(5)).unwrap();
            assert_eq!(h.trust, want, "minor {} trust {}", minor, trust);
            assert_eq!(h.version.as_deref(), Some("2.35.6"));
            let sent = t.join().unwrap();
            // magic, our version 1.37 (no feature negotiation), CPU
            // affinity and reserveSpace off
            assert_eq!(sent, le(&[MAGIC_CLIENT, CLIENT_VERSION, 0, 0]), "minor {}", minor);
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn handshake_refuses_garbage() {
        let mut ok = daemon_reply(38, "2.35.6", 2);
        assert!(handshake(&mut Duplex::new(ok.clone())).is_ok());
        // wrong magic
        ok[0] ^= 1;
        assert!(handshake(&mut Duplex::new(ok))
            .unwrap_err()
            .contains("not a Nix daemon"));
        // protocol 2.x
        let mut r = le(&[MAGIC_DAEMON, 2 << 8]);
        assert!(handshake(&mut Duplex::new(r.clone())).unwrap_err().contains("protocol"));
        // an unknown trust word
        r = daemon_reply(38, "x", 7);
        assert!(handshake(&mut Duplex::new(r)).unwrap_err().contains("trust word"));
        // an oversized version string
        r = le(&[MAGIC_DAEMON, (1 << 8) | 38, 1 << 40]);
        assert!(handshake(&mut Duplex::new(r)).unwrap_err().contains("bytes"));
        // the daemon hangs up
        r = le(&[MAGIC_DAEMON]);
        assert!(handshake(&mut Duplex::new(r)).is_err());
    }

    /// Reads from a canned reply, accepts any write.
    struct Duplex {
        r: std::io::Cursor<Vec<u8>>,
    }
    impl Duplex {
        fn new(v: Vec<u8>) -> Duplex {
            Duplex {
                r: std::io::Cursor::new(v),
            }
        }
    }
    impl Read for Duplex {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            self.r.read(b)
        }
    }
    impl Write for Duplex {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn proxy_argv_isolates_and_forces_untrusted() {
        let conf = vec![("/nix/store/x-nix.conf".to_string(), "/etc/nix/nix.conf".to_string())];
        let a = proxy_argv(
            "/b/bwrap",
            "/n/bin/nix",
            "/run/user/1/.flatpak/1-private/nix-daemon",
            &conf,
        );
        let s = a.join(" ");
        assert_eq!(a[0], "/b/bwrap");
        for want in [
            "--unshare-all",
            "--unshare-user --disable-userns",
            "--die-with-parent",
            "--clearenv",
            "--ro-bind /nix/store /nix/store",
            "--ro-bind /nix/var/nix/daemon-socket /nix/var/nix/daemon-socket",
            "--bind /run/user/1/.flatpak/1-private/nix-daemon /run/flatnix-nix-proxy",
            "--ro-bind /nix/store/x-nix.conf /etc/nix/nix.conf",
            "--setenv NIX_DAEMON_SOCKET_PATH /run/flatnix-nix-proxy/socket",
            "-- /n/bin/nix --extra-experimental-features nix-command daemon-trust-override daemon --force-untrusted --store unix:///nix/var/nix/daemon-socket/socket",
        ] {
            assert!(s.contains(want), "{} not in {}", want, s);
        }
        // the host's configuration only: no user configuration, no
        // NIX_CONFIG, nothing of the home
        let i = a.iter().position(|x| x == "NIX_USER_CONF_FILES").unwrap();
        assert_eq!(a[i + 1], "");
        assert!(!s.contains("NIX_CONFIG") && !s.contains("NIX_CONF_DIR"), "{}", s);
        assert!(!a.iter().any(|x| x.starts_with("/home")), "{}", s);
        // the environment is cleared before anything is set
        let clear = a.iter().position(|x| x == "--clearenv").unwrap();
        assert!(a.iter().position(|x| x == "--setenv").unwrap() > clear);
    }

    /// Whether `pid` runs (a zombie not yet reaped by whoever adopted it
    /// does not).
    pub(crate) fn alive(pid: u32) -> bool {
        match std::fs::read_to_string(format!("/proc/{}/stat", pid)) {
            Ok(st) => st
                .rsplit_once(") ")
                .is_some_and(|(_, rest)| !rest.starts_with('Z') && !rest.starts_with('X')),
            Err(_) => false,
        }
    }

    /// `name` on the test's PATH (the proxy runs with a clean environment).
    fn bin(name: &str) -> String {
        std::env::var("PATH")
            .unwrap_or_default()
            .split(':')
            .map(|d| format!("{}/{}", d, name))
            .find(|p| std::path::Path::new(p).is_file())
            .unwrap_or_else(|| panic!("{} is not on PATH", name))
    }

    /// A stand-in proxy: a process that runs until killed, with the fake
    /// daemon answering on its socket.
    pub(crate) fn sleeper() -> Vec<String> {
        vec!["/bin/sh".into(), "-c".into(), format!("exec {} 600", bin("sleep"))]
    }

    #[test]
    fn proxy_started_answers_untrusted_and_is_killed() {
        let d = tmpdir("life");
        let (path, t) = fake_daemon(&d, daemon_reply(38, "2.35.6", 2));
        let mut p = Proxy::start(&sleeper(), &path, Duration::from_secs(10)).unwrap();
        let pid = p.pid().unwrap();
        assert!(alive(pid), "the proxy is not running");
        assert_eq!(p.socket(), path);
        // its own process group: a signal to the launcher's group (the
        // terminal's ^C) does not end it under the sandbox
        // SAFETY: plain syscall.
        assert_eq!(unsafe { libc::getpgid(pid as libc::pid_t) }, pid as libc::pid_t);
        t.join().unwrap();
        p.stop();
        assert!(!alive(pid), "the proxy survived stop()");
        assert!(p.pid().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn proxy_inherits_no_fd_of_the_launcher() {
        let d = tmpdir("fds");
        let (path, t) = fake_daemon(&d, daemon_reply(38, "2.35.6", 2));
        // an inheritable fd, as flatnix-spawn holds for a relaunch's payload
        let mut p = [0 as libc::c_int; 2];
        // SAFETY: valid array of two ints.
        assert_eq!(unsafe { libc::pipe(p.as_mut_ptr()) }, 0);
        // the pipe by identity: the shell has fds of its own, whose
        // numbers may be the same as ours
        // SAFETY: zeroed stat is a valid out-parameter; our own fd.
        let ino = unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            assert_eq!(libc::fstat(p[0], &mut st), 0);
            st.st_ino
        };
        let out = d.join("fds");
        let argv = vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            format!(
                "for f in /proc/$$/fd/*; do {readlink} \"$f\"; done > {o}.tmp; {mv} {o}.tmp {o}; exec {sleep} 600",
                readlink = bin("readlink"),
                mv = bin("mv"),
                sleep = bin("sleep"),
                o = out.display()
            ),
        ];
        let proxy = Proxy::start(&argv, &path, Duration::from_secs(10)).unwrap();
        t.join().unwrap();
        let t0 = std::time::Instant::now();
        while !out.exists() && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let fds = std::fs::read_to_string(&out).unwrap();
        let pipe = format!("pipe:[{}]", ino);
        assert!(!fds.lines().any(|l| l == pipe), "{} reached the proxy: {:?}", pipe, fds);
        for fd in p {
            // SAFETY: our own fds.
            unsafe { libc::close(fd) };
        }
        drop(proxy);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn proxy_killed_when_dropped() {
        let d = tmpdir("drop");
        let (path, t) = fake_daemon(&d, daemon_reply(38, "2.35.6", 2));
        let p = Proxy::start(&sleeper(), &path, Duration::from_secs(10)).unwrap();
        let pid = p.pid().unwrap();
        t.join().unwrap();
        drop(p);
        assert!(!alive(pid), "the proxy survived its handle");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn proxy_that_is_trusted_is_refused_and_killed() {
        // trusted, trust word 0, a daemon older than the trust word: only
        // "not trusted" is accepted
        for (minor, trust) in [(38, 1), (38, 0), (34, 2)] {
            let d = tmpdir(&format!("trusted-{}-{}", minor, trust));
            let (path, t) = fake_daemon(&d, daemon_reply(minor, "2.35.6", trust));
            let e = Proxy::start(&sleeper(), &path, Duration::from_secs(10)).unwrap_err();
            assert!(e.contains("not untrusted"), "minor {} trust {}: {}", minor, trust, e);
            t.join().unwrap();
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// The refusal says what to check and never suggests the
    /// root-equivalent `nixDaemonTrust = "inherit"`.
    #[test]
    fn the_refusal_suggests_no_root_equivalent_setting() {
        let m = refusal("dev", "the proxy did not start within 20 s");
        assert!(m.contains("the proxy did not start within 20 s"), "{}", m);
        assert!(m.contains("Refusing to start cli.dev"), "{}", m);
        assert!(m.contains("nix-daemon") && m.contains("FLATNIX_DEBUG=1"), "{}", m);
        assert!(!m.contains("inherit") && !m.contains("nixDaemonTrust"), "{}", m);
    }

    #[test]
    fn a_proxy_that_fails_refuses_the_launch() {
        let dir = "/run/user/1/.flatpak/1-private/nix-daemon";
        // the proxy fails to start: the error, never the host's socket
        let e = choose::<()>(Some("/n/bin/nix"), Some("untrusted"), dir, |_, _| Err("boom".into())).unwrap_err();
        assert_eq!(e, "boom");
        // the proxy runs: the sandbox gets its directory, not the host's
        let mut got = None;
        let s = choose(Some("/n/bin/nix"), Some("untrusted"), dir, |nix, d| {
            got = Some((nix.to_string(), d.to_string()));
            Ok(7)
        })
        .unwrap();
        assert_eq!(got, Some(("/n/bin/nix".to_string(), dir.to_string())));
        assert_eq!(s.source(), dir);
        assert_ne!(s.source(), HOST_SOCKET_DIR);
        assert_eq!(
            s,
            Socket::Proxy {
                dir: dir.to_string(),
                proxy: 7
            }
        );
        // no proxy in the profile: the host's socket, and no start
        for (trust, why) in [
            (Some("untrusted"), "cannot run the untrusted proxy"),
            (Some("inherit"), "inherit"),
            (None, "inherit"),
        ] {
            let s = choose::<()>(None, trust, dir, |_, _| panic!("started without a proxy")).unwrap();
            assert_eq!(s.source(), HOST_SOCKET_DIR);
            match s {
                Socket::Direct { why: w } => assert!(w.contains(why), "{:?}: {}", trust, w),
                _ => panic!("{:?}", trust),
            }
        }
    }

    #[test]
    fn the_direct_socket_warns_only_when_trusted() {
        let h = |trust| Hello {
            version: Some("2.35.6".into()),
            trust,
        };
        let w = trusted_warning(&h(Trust::Trusted), "why").unwrap();
        assert!(w.starts_with(TRUSTED_WARNING) && w.ends_with("(why)"), "{}", w);
        assert_eq!(trusted_warning(&h(Trust::NotTrusted), "why"), None);
        assert_eq!(trusted_warning(&h(Trust::Unknown), "why"), None);
    }

    #[test]
    fn proxy_that_exits_or_never_listens_fails() {
        let d = tmpdir("dead");
        let sock = d.join("socket").to_str().unwrap().to_string();
        let e = Proxy::start(
            &["/bin/sh".into(), "-c".into(), "exit 3".into()],
            &sock,
            Duration::from_secs(10),
        )
        .unwrap_err();
        assert!(e.contains("exited"), "{}", e);
        let t0 = std::time::Instant::now();
        let e = Proxy::start(&sleeper(), &sock, Duration::from_millis(300)).unwrap_err();
        assert!(e.contains("did not answer"), "{}", e);
        assert!(t0.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A fake daemon that sends `head` (the handshake up to the trust
    /// word), waits, and only then `tail` (the end of its first work
    /// phase). Returns whether the client hung up before the tail.
    fn slow_daemon(dir: &std::path::Path, head: Vec<u8>, tail: Vec<u8>) -> (String, std::thread::JoinHandle<bool>) {
        let path = dir.join("socket");
        let l = UnixListener::bind(&path).unwrap();
        let t = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut got = [0u8; 8];
            c.read_exact(&mut got).unwrap();
            c.write_all(&head).unwrap();
            // the client's version, CPU affinity and reserveSpace, then
            // nothing until it has the tail: a hang-up (0) is early
            c.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
            let mut early = false;
            let mut b = [0u8; 64];
            loop {
                match c.read(&mut b) {
                    Ok(0) => {
                        early = true;
                        break;
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            let _ = c.write_all(&tail);
            c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let _ = c.read_to_end(&mut Vec::new());
            early
        });
        (path.to_str().unwrap().to_string(), t)
    }

    #[test]
    fn the_client_hangs_up_only_after_the_daemon_s_first_work_phase() {
        // The daemon ends the handshake with STDERR_LAST, after the trust
        // word. A client that hangs up before it interrupts the daemon,
        // which logs "unexpected Nix daemon error" at every launch.
        let full = daemon_reply(38, "2.35.6", 1);
        let (head, tail) = full.split_at(full.len() - 8);
        // a log line before it
        let mut logged = le(&[STDERR_NEXT, 5]);
        logged.extend(b"hello\0\0\0");
        logged.extend(tail);
        let d = tmpdir("lastq");
        let (path, t) = slow_daemon(&d, head.to_vec(), logged);
        assert_eq!(query(&path, Duration::from_secs(5)).unwrap().trust, Trust::Trusted);
        assert!(!t.join().unwrap(), "query hung up before STDERR_LAST");
        let _ = std::fs::remove_dir_all(&d);
        // the proxy's check at start, too (the proxy forwards the
        // connection to the host's daemon)
        let full = daemon_reply(38, "2.35.6", 2);
        let (head, tail) = full.split_at(full.len() - 8);
        let d = tmpdir("lastp");
        let (path, t) = slow_daemon(&d, head.to_vec(), tail.to_vec());
        let p = Proxy::start(&sleeper(), &path, Duration::from_secs(10)).unwrap();
        assert!(!t.join().unwrap(), "the proxy check hung up before STDERR_LAST");
        drop(p);
        let _ = std::fs::remove_dir_all(&d);
        // a daemon that never sends it, or sends something else, still
        // gives its trust word (the warning must not depend on it)
        let d = tmpdir("lastn");
        let (path, t) = fake_daemon(&d, head.to_vec());
        assert_eq!(
            query(&path, Duration::from_millis(300)).unwrap().trust,
            Trust::NotTrusted
        );
        t.join().unwrap();
        let _ = std::fs::remove_dir_all(&d);
        let mut odd = head.to_vec();
        odd.extend(le(&[0x6378_7470]));
        let d = tmpdir("lasto");
        let (path, t) = fake_daemon(&d, odd);
        assert_eq!(query(&path, Duration::from_secs(5)).unwrap().trust, Trust::NotTrusted);
        t.join().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The environment variable that turns [`proxy_parent_helper`] into
    /// the launcher of [`proxy_dies_with_the_launcher`]: the directory of
    /// its fake daemon.
    const HELPER_ENV: &str = "FLATNIX_TEST_PROXY_PARENT";

    /// Not a test on its own: run by [`proxy_dies_with_the_launcher`] as
    /// a separate process, which starts a proxy, writes its pid and waits
    /// to be killed.
    #[test]
    #[ignore]
    fn proxy_parent_helper() {
        let Some(d) = std::env::var_os(HELPER_ENV) else {
            // skip-ok: a helper process, run only by the test that spawns it
            return;
        };
        let d = PathBuf::from(d);
        let (path, t) = fake_daemon(&d, daemon_reply(38, "2.35.6", 2));
        let p = Proxy::start(&sleeper(), &path, Duration::from_secs(10)).unwrap();
        t.join().unwrap();
        std::fs::write(d.join("pid.tmp"), p.pid().unwrap().to_string()).unwrap();
        std::fs::rename(d.join("pid.tmp"), d.join("pid")).unwrap();
        std::thread::sleep(Duration::from_secs(600));
        drop(p);
    }

    #[test]
    fn proxy_dies_with_the_launcher() {
        // A launcher killed by SIGKILL runs no cleanup: the parent-death
        // signal ends the proxy, which would otherwise keep serving the
        // daemon to nobody
        let d = tmpdir("pdeath");
        let mut helper = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "run::nixdaemon::tests::proxy_parent_helper",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(HELPER_ENV, &d)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pidf = d.join("pid");
        let t0 = std::time::Instant::now();
        while !pidf.exists() && t0.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let pid: u32 = std::fs::read_to_string(&pidf).unwrap().trim().parse().unwrap();
        assert!(alive(pid), "the proxy is not running");
        helper.kill().unwrap();
        helper.wait().unwrap();
        let t0 = std::time::Instant::now();
        while alive(pid) && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let survived = alive(pid);
        if survived {
            // SAFETY: plain syscall on the stray proxy.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
        }
        assert!(!survived, "the proxy outlived its launcher");
        let _ = std::fs::remove_dir_all(&d);
    }
}
