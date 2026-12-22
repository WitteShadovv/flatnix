// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Ports of Flatpak's common/flatpak-run-sockets.c, flatpak-run-pulseaudio.c
//! and flatpak-run-cups.c:
//   Copyright © 2014-2019 Red Hat, Inc
//   Copyright © 2024 GNOME Foundation, Inc.

use super::bwrap::Bwrap;
use crate::context::*;
use crate::util;

pub struct HostDirs<'a> {
    pub home: &'a str,
    pub config_home: &'a str,
    pub runtime_dir: &'a str,
    pub uid: u32,
}

/// Largest client configuration file read (`client.conf` and its includes).
const MAX_CONFIG_SIZE: u64 = 64 * 1024;

/// Deepest `.include` chain followed in a PulseAudio client configuration.
const MAX_INCLUDE_DEPTH: u32 = 4;

/// System socket directories (below root-owned `/run`): a socket in one of
/// them may belong to a system service account (`pulse` for a system-wide
/// PulseAudio), not only to the user or root.
const SYSTEM_SOCKET_DIRS: &[&str] = &["/run/pulse", "/run/cups", "/run/pcscd"];

/// The `client.conf` file `path` as text: a regular file (opened without
/// blocking, so a FIFO cannot hang the launch) owned by the user or root,
/// at most [`MAX_CONFIG_SIZE`] bytes. Symlinks are followed: the files are
/// often links into the Nix store (root-owned).
fn read_config(path: &str, uid: u32) -> Option<(String, u32)> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY)
        .open(path)
        .ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || (m.uid() != uid && m.uid() != 0) || m.len() > MAX_CONFIG_SIZE {
        crate::warn(&format!(
            "ignoring {}: not a regular file of at most {} bytes owned by the user or root",
            path, MAX_CONFIG_SIZE
        ));
        return None;
    }
    let mut s = String::new();
    f.by_ref().take(MAX_CONFIG_SIZE).read_to_string(&mut s).ok()?;
    Some((s, m.uid()))
}

/// Whether the client configuration `path`, owned by `owner`, is the
/// system's own (root's, at its fixed place in /etc): the socket it names
/// is trusted like a session variable's. Not its `.include`s.
fn trusted_system_config(path: &str, owner: u32, depth: u32) -> bool {
    depth == 0 && owner == 0 && ["/etc/pulse/client.conf", "/etc/cups/client.conf"].contains(&path)
}

/// Directories an `.include` of a PulseAudio client configuration is not
/// followed into: the apps' own writable data (`~/.var/app`, the per-app
/// runtime directories).
fn include_denied(real: &str, h: &HostDirs) -> bool {
    [
        format!("{}/.var", h.home),
        format!("{}/app", h.runtime_dir),
        format!("{}/.flatpak", h.runtime_dir),
    ]
    .iter()
    .any(|d| util::has_path_prefix(real, d))
}

/// `flatpak_run_get_pulseaudio_server_user_config`, bounded: at most
/// [`MAX_INCLUDE_DEPTH`] levels of `.include`, each an absolute path to a
/// regular file owned by the user or root and outside the apps' data
/// directories (`include_denied`). Flatpak follows any path ten levels
/// deep.
/// The value is paired with whether the file is the system's own
/// configuration (`trusted_system_config`).
fn pulse_server_from_config(path: &str, depth: u32, h: &HostDirs) -> Option<(String, bool)> {
    if depth > MAX_INCLUDE_DEPTH {
        crate::warn(&format!("{}: .include nested too deeply; ignored", path));
        return None;
    }
    let (text, owner) = read_config(path, h.uid)?;
    let trusted = trusted_system_config(path, owner, depth);
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(inc) = line.strip_prefix(".include ") {
            let inc = inc.trim();
            let ok = inc.starts_with('/') && util::realpath(inc).is_some_and(|r| !include_denied(&r, h));
            if !ok {
                crate::warn(&format!("{}: not following .include {}", path, inc));
                continue;
            }
            if let Some(f) = pulse_server_from_config(inc, depth + 1, h) {
                return Some(f);
            }
        } else if line.starts_with('[') {
            return None;
        } else {
            let mut it = line.splitn(2, '=');
            if let (Some(k), Some(v)) = (it.next(), it.next()) {
                if k.trim_end() == "default-server" {
                    return Some((v.trim().to_string(), trusted));
                }
            }
        }
    }
    None
}

/// Where a socket path came from: the launcher's environment (the user's
/// session; any location) or a file an app may be able to write (a
/// client configuration, the legacy `~/.pulse` runtime link; only the
/// documented socket directories).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Origin {
    Env,
    Config,
}

/// The PulseAudio server setting and its origin: `PULSE_SERVER`, else the
/// client configuration (`PULSE_CLIENTCONFIG`, the user's, the system's).
fn pulse_server(h: &HostDirs) -> Option<(String, Origin)> {
    if let Ok(s) = std::env::var("PULSE_SERVER") {
        return Some((s, Origin::Env));
    }
    let conf = if let Ok(c) = std::env::var("PULSE_CLIENTCONFIG") {
        pulse_server_from_config(&c, 0, h)
    } else {
        pulse_server_from_config(&format!("{}/pulse/client.conf", h.config_home), 0, h)
            .or_else(|| pulse_server_from_config("/etc/pulse/client.conf", 0, h))
    };
    conf.map(|(s, trusted)| (s, if trusted { Origin::Env } else { Origin::Config }))
}

/// `flatpak_run_parse_pulse_server`: (socket, remote).
pub fn parse_pulse_server(value: &str) -> (Option<String>, bool) {
    for server in value.split(' ') {
        let mut server = server;
        if server.starts_with('{') {
            match server.find('}') {
                Some(i) => server = &server[i + 1..],
                None => continue,
            }
        }
        if let Some(p) = server.strip_prefix("unix:") {
            return (Some(p.to_string()), false);
        }
        if server.starts_with('/') {
            return (Some(server.to_string()), false);
        }
        if server.starts_with("tcp:") {
            return (None, true);
        }
    }
    (None, false)
}

fn pulse_machine_id() -> String {
    for p in ["/etc/machine-id", "/var/lib/dbus/machine-id"] {
        if let Some(s) = util::read_to_string(p) {
            let s = s.trim();
            if !s.is_empty() && s.bytes().all(|c| c.is_ascii_hexdigit()) {
                return s.to_string();
            }
        }
    }
    super::x11::nodename()
}

/// PulseAudio's runtime directory and its origin: `PULSE_RUNTIME_PATH`,
/// `$XDG_RUNTIME_DIR/pulse`, else the legacy `<machine-id>-runtime` link
/// in `~/.pulse` or `~/.config/pulse`. Only `PULSE_RUNTIME_PATH` is Env.
fn pulse_runtime_dir(h: &HostDirs) -> Option<(String, Origin)> {
    if let Ok(v) = std::env::var("PULSE_RUNTIME_PATH") {
        return util::realpath(&v).map(|d| (d, Origin::Env));
    }
    let d = format!("{}/pulse", h.runtime_dir);
    if util::is_dir(&d) {
        // apps may get this directory writable (xdg-run/pulse): what is
        // in it gets the directory check
        return util::realpath(&d).map(|d| (d, Origin::Config));
    }
    let home = [format!("{}/.pulse", h.home), format!("{}/pulse", h.config_home)]
        .into_iter()
        .find(|p| util::is_dir(p))?;
    let d = format!("{}/{}-runtime", home, pulse_machine_id());
    if util::is_dir(&d) {
        util::realpath(&d).map(|d| (d, Origin::Config))
    } else {
        None
    }
}

/// Canonical forms of `dirs` that exist.
fn canonical_dirs(dirs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in dirs {
        if let Some(r) = util::realpath(d) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

/// The directories a PulseAudio socket named by a configuration may be
/// in: `$XDG_RUNTIME_DIR/pulse` and the system-wide `/run/pulse`.
fn pulse_socket_dirs(h: &HostDirs) -> Vec<String> {
    canonical_dirs(&[
        format!("{}/pulse", h.runtime_dir),
        "/run/pulse".into(),
        "/var/run/pulse".into(),
    ])
}

/// The directories a CUPS socket named by a configuration may be in.
fn cups_socket_dirs() -> Vec<String> {
    canonical_dirs(&["/run/cups".into(), "/var/run/cups".into()])
}

/// A host socket checked for binding: its real path and an `O_PATH` fd of
/// that very socket.
pub struct HostSocket {
    pub real: String,
    fd: std::os::fd::OwnedFd,
}

/// Why a socket path was refused; `Missing` is the ordinary "no server".
#[derive(Debug, PartialEq)]
enum Refused {
    Missing,
    Bad(String),
}

/// Check the socket at `path` for a bind. The directory part is resolved
/// (`/var/run` is `/run`); the last component is taken as it is, never
/// followed if it is a symlink (an app that may write the directory, such
/// as `xdg-run/keyring`, could otherwise plant a link to any socket).
/// When `dirs` is given (a path from a file an app may write), that
/// directory must be one of them. The socket is opened with `O_PATH` and
/// `O_NOFOLLOW` component by component from `/` along the resolved path,
/// so a component swapped for a symlink after the check makes the open
/// fail instead of reaching another file. The file opened must be a unix
/// socket owned by the user or root (any owner in a
/// [`SYSTEM_SOCKET_DIRS`] directory). The fd is bound with
/// `--ro-bind-fd`, so bwrap mounts the checked socket.
fn open_host_socket(path: &str, dirs: Option<&[String]>, uid: u32) -> Result<HostSocket, Refused> {
    use std::os::fd::AsRawFd;
    let bad = |m: String| Refused::Bad(m);
    if !path.starts_with('/') {
        return Err(bad(format!("{} is not an absolute path", path)));
    }
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if name.is_empty() || name == "." || name == ".." {
        return Err(bad(format!("{} names no file", path)));
    }
    let parent = util::realpath(&util::dirname(path.trim_end_matches('/'))).ok_or(Refused::Missing)?;
    let real = format!("{}/{}", parent.trim_end_matches('/'), name);
    if let Some(dirs) = dirs {
        if !dirs.contains(&parent) {
            return Err(bad(format!(
                "{} is outside the socket directories {}",
                real,
                dirs.join(", ")
            )));
        }
    }
    let fd = util::open_no_symlinks(&real, libc::O_PATH).map_err(|e| match e.raw_os_error() {
        Some(libc::ENOENT) => Refused::Missing,
        _ => bad(format!("{}: {}", real, e)),
    })?;
    let st = util::fstat(fd.as_raw_fd()).ok_or_else(|| bad(format!("{}: fstat failed", real)))?;
    if util::is_type(&st, libc::S_IFLNK) {
        return Err(bad(format!("{} is a symlink, not the socket itself", real)));
    }
    if !util::is_type(&st, libc::S_IFSOCK) {
        return Err(bad(format!("{} is not a unix socket", real)));
    }
    let system = SYSTEM_SOCKET_DIRS.iter().any(|d| *d == parent);
    if st.st_uid != uid && st.st_uid != 0 && !system {
        return Err(bad(format!(
            "{} belongs to uid {}, neither the user nor root",
            real, st.st_uid
        )));
    }
    Ok(HostSocket { real, fd })
}

/// `open_host_socket`, with a warning for a refused socket that exists.
fn checked_socket(what: &str, path: &str, dirs: Option<&[String]>, uid: u32) -> Option<HostSocket> {
    match open_host_socket(path, dirs, uid) {
        Ok(s) => Some(s),
        Err(Refused::Missing) => {
            crate::debug(&format!("{} socket {} does not exist", what, path));
            None
        }
        Err(Refused::Bad(why)) => {
            crate::warn(&format!("not binding the {} socket {}: {}", what, path, why));
            None
        }
    }
}

/// `--ro-bind-fd` of a checked socket at `dest`; the dry-run placeholder
/// names its real path (`{fd:socket:<path>}`).
fn bind_host_socket(bw: &mut Bwrap, s: HostSocket, dest: &str) {
    bw.add_fd_arg(
        "--ro-bind-fd",
        &format!("socket:{}", s.real),
        super::bwrap::FdSource::Owned(s.fd),
        Some(dest),
    );
}

/// `flatpak_run_add_pulseaudio_args`. Unlike Flatpak, a socket named by a
/// configuration file (which an app granted the file may have written) is
/// bound only if it is the user's (or root's) socket in
/// `$XDG_RUNTIME_DIR/pulse` or `/run/pulse`; otherwise the launcher warns
/// and falls back to the default socket (docs/security-tradeoffs.md 6.9).
pub fn add_pulseaudio_args(bw: &mut Bwrap, shares: u32, h: &HostDirs) {
    let server = pulse_server(h);
    let dirs = pulse_socket_dirs(h);
    let dirs_for = |o: Origin| if o == Origin::Env { None } else { Some(dirs.as_slice()) };
    let mut remote = false;
    let mut socket: Option<HostSocket> = None;
    if let Some((s, origin)) = &server {
        let (sock, r) = parse_pulse_server(s);
        remote = r;
        if let Some(p) = sock {
            socket = checked_socket("PulseAudio", &p, dirs_for(*origin), h.uid);
        }
    }
    if socket.is_none() && !remote {
        if let Some((rt, origin)) = pulse_runtime_dir(h) {
            let p = format!("{}/native", rt);
            socket = checked_socket("PulseAudio", &p, dirs_for(origin), h.uid);
        }
    }
    if socket.is_none() && !remote {
        socket = checked_socket("PulseAudio", "/var/run/pulse/native", Some(&dirs), h.uid);
    }
    bw.unset_env("PULSE_SERVER");
    if remote {
        if shares & SHARED_NETWORK == 0 {
            crate::warn("Remote PulseAudio server configured.");
            crate::warn("PulseAudio access will require --share=network permission.");
        }
        if let Some((s, _)) = &server {
            bw.set_env("PULSE_SERVER", s);
        }
    } else if let Some(sock) = socket {
        bw.add_data("pulse-config", b"enable-shm=no\n", "/run/flatpak/pulse/config");
        bind_host_socket(bw, sock, "/run/flatpak/pulse/native");
        bw.set_env("PULSE_SERVER", "unix:/run/flatpak/pulse/native");
        bw.set_env("PULSE_CLIENTCONFIG", "/run/flatpak/pulse/config");
        bw.add_runtime_dir_member("pulse");
    } else {
        crate::debug("Could not find pulseaudio socket");
    }
    if !remote && util::is_dir("/dev/snd") {
        bw.add(&["--dev-bind", "/dev/snd", "/dev/snd"]);
    }
}

/// [+] The socket of flatnix's playback-only PulseAudio server, relative to
/// the runtime directory (`apps.<name>.audio = "playback-only"`,
/// docs/configuration.md "Audio: playback only"; the NixOS module's
/// modules/audio-playback.nix listens there).
pub const PLAYBACK_ONLY_SOCKET: &str = "flatnix-pulse-playback/native";
const PLAYBACK_ONLY_DIR: &str = "flatnix-pulse-playback";

/// [+] `add_pulseaudio_args` for `options.audio = "playback-only"`: the
/// playback-only server's socket in place of the session's, at the same
/// place and with the same variables, whatever `PULSE_SERVER` or a client
/// configuration names (never a remote server), and never `/dev/snd`.
/// Without that socket the app gets no sound server at all: never the
/// session's socket instead. The socket is checked as the others
/// (`open_host_socket`): the user's socket itself, in the real
/// `$XDG_RUNTIME_DIR/flatnix-pulse-playback`, never a symlink in place of
/// it or of its directory.
pub fn add_playback_only_pulseaudio_args(bw: &mut Bwrap, h: &HostDirs) {
    let sock = format!("{}/{}", h.runtime_dir, PLAYBACK_ONLY_SOCKET);
    bw.unset_env("PULSE_SERVER");
    let dir = util::realpath(h.runtime_dir).map(|rt| format!("{}/{}", rt.trim_end_matches('/'), PLAYBACK_ONLY_DIR));
    let checked =
        dir.and_then(|d| checked_socket("playback-only PulseAudio", &sock, Some(std::slice::from_ref(&d)), h.uid));
    let Some(checked) = checked else {
        crate::warn(&format!(
            "audio = \"playback-only\": no playback-only sound server at {}; the app has no sound \
             (security.flatnix.audio.playbackOnlyServer.enable in the NixOS configuration)",
            sock
        ));
        return;
    };
    bw.add_data("pulse-config", b"enable-shm=no\n", "/run/flatpak/pulse/config");
    bind_host_socket(bw, checked, "/run/flatpak/pulse/native");
    bw.set_env("PULSE_SERVER", "unix:/run/flatpak/pulse/native");
    bw.set_env("PULSE_CLIENTCONFIG", "/run/flatpak/pulse/config");
    bw.add_runtime_dir_member("pulse");
}

/// [+] `options.audio = "playback-only"` with `devices=all`: an empty
/// tmpfs over the host's `/dev/snd`, so that the app cannot open a sound
/// card's capture or mixer devices past the sound server. Called after the
/// device binds.
pub fn mask_sound_devices(bw: &mut Bwrap, devices: u32) {
    if devices & DEVICE_ALL != 0 && util::is_dir("/dev/snd") {
        bw.add(&["--tmpfs", "/dev/snd"]);
    }
}

fn cups_is_socket(s: &str) -> bool {
    s.starts_with('/') && !s.contains(':')
}

/// `ServerName` of a CUPS client configuration, and whether the file is
/// the system's own (`trusted_system_config`).
fn cups_server_from_config(path: &str, uid: u32) -> Option<(String, bool)> {
    let (text, owner) = read_config(path, uid)?;
    let trusted = trusted_system_config(path, owner, 0);
    for line in text.lines() {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.splitn(2, ' ');
        if let (Some("ServerName"), Some(v)) = (it.next(), it.next()) {
            let v = v.trim_start();
            if cups_is_socket(v) {
                return Some((v.to_string(), trusted));
            }
        }
    }
    None
}

/// `flatpak_run_add_cups_args`. A socket named by `~/.cups/client.conf`
/// is bound only if it is in `/run/cups`; otherwise the launcher warns
/// and binds the default socket (docs/security-tradeoffs.md 6.9).
/// `CUPS_SERVER` and root's `/etc/cups/client.conf` may name a socket
/// anywhere; it still gets the checks of `open_host_socket`.
pub fn add_cups_args(bw: &mut Bwrap, h: &HostDirs) {
    const DEFAULT: &str = "/var/run/cups/cups.sock";
    let dirs = cups_socket_dirs();
    let named = match std::env::var("CUPS_SERVER").ok().filter(|s| cups_is_socket(s)) {
        Some(s) => Some((s, true)),
        None => cups_server_from_config(&format!("{}/.cups/client.conf", h.home), h.uid)
            .or_else(|| cups_server_from_config("/etc/cups/client.conf", h.uid)),
    };
    let sock = named
        .and_then(|(s, trusted)| checked_socket("CUPS", &s, (!trusted).then_some(dirs.as_slice()), h.uid))
        .or_else(|| checked_socket("CUPS", DEFAULT, Some(&dirs), h.uid));
    let Some(sock) = sock else {
        crate::debug("Could not find CUPS server");
        return;
    };
    bind_host_socket(bw, sock, DEFAULT);
}

fn add_ssh_args(bw: &mut Bwrap, uid: u32) {
    let Ok(sock) = std::env::var("SSH_AUTH_SOCK") else {
        return;
    };
    let Some(s) = checked_socket("SSH agent", &sock, None, uid) else {
        bw.unset_env("SSH_AUTH_SOCK");
        return;
    };
    bind_host_socket(bw, s, "/run/flatpak/ssh-auth");
    bw.set_env("SSH_AUTH_SOCK", "/run/flatpak/ssh-auth");
}

fn add_pcsc_args(bw: &mut Bwrap, uid: u32) {
    let sandbox = "/run/pcscd/pcscd.comm";
    let s = match std::env::var("PCSCLITE_CSOCK_NAME") {
        Ok(s) => match checked_socket("pcscd", &s, None, uid) {
            Some(s) => s,
            None => {
                bw.unset_env("PCSCLITE_CSOCK_NAME");
                return;
            }
        },
        Err(_) => match checked_socket("pcscd", sandbox, None, uid) {
            Some(s) => s,
            None => return,
        },
    };
    bind_host_socket(bw, s, sandbox);
    bw.set_env("PCSCLITE_CSOCK_NAME", sandbox);
}

/// `gpgconf --list-dir agent-socket`; `gpgconf` comes from the profile
/// (never looked up in PATH). Dry runs do not spawn processes.
fn add_gpg_agent_args(bw: &mut Bwrap, gpgconf: Option<&str>, uid: u32) {
    let Some(g) = gpgconf.filter(|g| util::exists(g)) else {
        crate::debug("GPG-Agent: no gpgconf");
        return;
    };
    let agent = if bw.dry {
        "{gpg-agent-socket}".to_string()
    } else {
        match std::process::Command::new(g)
            .args(["--list-dir", "agent-socket"])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
        {
            Ok(o) => match String::from_utf8_lossy(&o.stdout).lines().next() {
                Some(l) if !l.is_empty() => l.to_string(),
                _ => {
                    crate::debug("GPG-Agent: No agent socket returned by gpgconf");
                    return;
                }
            },
            Err(e) => {
                crate::debug(&format!("GPG-Agent directories: {}", e));
                return;
            }
        }
    };
    let dest = format!("/run/user/{}/gnupg/S.gpg-agent", uid);
    if bw.dry {
        bw.add_fd_arg(
            "--ro-bind-fd",
            &format!("socket:{}", agent),
            super::bwrap::FdSource::Dry,
            Some(&dest),
        );
        return;
    }
    // a missing socket binds nothing (Flatpak: --ro-bind-try)
    if let Some(s) = checked_socket("gpg-agent", &agent, None, uid) {
        bind_host_socket(bw, s, &dest);
    }
}

/// `flatpak_run_add_socket_args_environment` minus Wayland (handled by the
/// caller because it needs the instance id and the sync fd). [+]
/// `playback_only` (`options.audio = "playback-only"`): the playback-only
/// server's socket for `pulseaudio`, and `/dev/snd` masked when `devices`
/// has `all` (the device binds come before).
pub fn add_socket_args_environment(
    bw: &mut Bwrap,
    shares: u32,
    sockets: u32,
    h: &HostDirs,
    gpgconf: Option<&str>,
    devices: u32,
    playback_only: bool,
) {
    super::x11::add_x11_args(bw, sockets & SOCKET_X11 != 0, shares, h.home);
    if sockets & SOCKET_SSH_AUTH != 0 {
        add_ssh_args(bw, h.uid);
    }
    if sockets & SOCKET_PULSEAUDIO != 0 {
        crate::debug("Allowing pulseaudio access");
        if playback_only {
            add_playback_only_pulseaudio_args(bw, h);
        } else {
            add_pulseaudio_args(bw, shares, h);
        }
    }
    if playback_only {
        mask_sound_devices(bw, devices);
    }
    if sockets & SOCKET_PCSC != 0 {
        add_pcsc_args(bw, h.uid);
    }
    if sockets & SOCKET_CUPS != 0 {
        add_cups_args(bw, h);
    }
    if sockets & SOCKET_GPG_AGENT != 0 {
        add_gpg_agent_args(bw, gpgconf, h.uid);
    }
}

/// `flatpak_run_add_socket_args_late`.
pub fn add_socket_args_late(bw: &mut Bwrap, shares: u32, runtime_dir: &str) {
    if shares & SHARED_NETWORK != 0 {
        let gss = format!("{}/gssproxy", runtime_dir);
        if util::exists(&gss) {
            bw.add(&["--ro-bind", &gss, "/run/flatpak/gssproxy/"]);
        }
        let resolved = "/run/systemd/resolve/io.systemd.Resolve";
        if util::exists(resolved) {
            bw.add(&["--bind", resolved, resolved]);
        }
    }
    for j in ["/run/systemd/journal/socket", "/run/systemd/journal/stdout"] {
        if util::exists(j) {
            bw.add(&["--ro-bind", j, j]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::os::unix::net::UnixListener;
    use std::sync::Mutex;

    /// The tests here set and unset the socket variables of the process.
    static ENV: Mutex<()> = Mutex::new(());
    const VARS: &[&str] = &[
        "SSH_AUTH_SOCK",
        "PCSCLITE_CSOCK_NAME",
        "CUPS_SERVER",
        "PULSE_SERVER",
        "PULSE_CLIENTCONFIG",
        "PULSE_RUNTIME_PATH",
        "DISPLAY",
        "XAUTHORITY",
    ];

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        let g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        for k in VARS {
            std::env::remove_var(k);
        }
        g
    }

    fn uid() -> u32 {
        // SAFETY: getuid(2) cannot fail.
        unsafe { libc::getuid() }
    }

    /// A fresh canonical temporary directory for test `name`.
    fn tmp(name: &str) -> String {
        let d = std::env::temp_dir().join(format!("flatnix-sockets-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap().to_str().unwrap().to_string()
    }

    /// A listening unix socket at `path` (kept open by the caller).
    fn listen(path: &str) -> UnixListener {
        if let Some(parent) = std::path::Path::new(path).parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        UnixListener::bind(path).unwrap()
    }

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn fd_bind(src: &str, dest: &str) -> Vec<String> {
        strs(&["--ro-bind-fd", &format!("{{fd:socket:{}}}", src), dest])
    }

    /// Each socket permission adds its own binds and variables and nothing
    /// else; without it, none of them (a sandbox without `ssh-auth` never
    /// sees the agent socket, and so on). The network-only binds need the
    /// network share.
    #[test]
    fn each_socket_bit_adds_only_its_own_binds() {
        let _g = env_lock();
        let d = tmp("bits");
        std::fs::create_dir_all(format!("{}/rt", d)).unwrap();
        let _l: Vec<UnixListener> = ["ssh", "pcsc", "cups", "pulse"]
            .iter()
            .map(|f| listen(&format!("{}/{}", d, f)))
            .collect();
        for f in ["gpgconf", "rt/gssproxy"] {
            std::fs::write(format!("{}/{}", d, f), "").unwrap();
        }
        std::env::set_var("SSH_AUTH_SOCK", format!("{}/ssh", d));
        std::env::set_var("PCSCLITE_CSOCK_NAME", format!("{}/pcsc", d));
        std::env::set_var("CUPS_SERVER", format!("{}/cups", d));
        std::env::set_var("PULSE_SERVER", format!("unix:{}/pulse", d));
        std::env::set_var("DISPLAY", ":4242");
        std::env::set_var("XAUTHORITY", format!("{}/xauth", d));
        let home = format!("{}/home", d);
        let config_home = format!("{}/home/.config", d);
        let rt = format!("{}/rt", d);
        let h = HostDirs {
            home: &home,
            config_home: &config_home,
            runtime_dir: &rt,
            uid: uid(),
        };
        let gpgconf = format!("{}/gpgconf", d);
        let run = |sockets: u32, shares: u32| -> (Vec<String>, BTreeMap<String, String>) {
            let mut bw = Bwrap::new(true);
            add_socket_args_environment(&mut bw, shares, sockets, &h, Some(&gpgconf), 0, false);
            (bw.render_dry(), bw.env.clone())
        };
        let x11_tmpfs = || vec!["--tmpfs".to_string(), "/tmp/.X11-unix".into()];
        let env = |v: &[(&str, &str)]| {
            v.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>()
        };
        for shares in [0, SHARED_NETWORK] {
            assert_eq!(run(0, shares), (x11_tmpfs(), BTreeMap::new()), "shares {}", shares);
        }
        let snd = if util::is_dir("/dev/snd") {
            strs(&["--dev-bind", "/dev/snd", "/dev/snd"])
        } else {
            vec![]
        };
        let ssh = format!("{}/ssh", d);
        let pcsc = format!("{}/pcsc", d);
        let cups = format!("{}/cups", d);
        let pulse = format!("{}/pulse", d);
        let gpg_dest = format!("/run/user/{}/gnupg/S.gpg-agent", uid());
        for (bit, args, vars) in [
            (
                SOCKET_SSH_AUTH,
                fd_bind(&ssh, "/run/flatpak/ssh-auth"),
                env(&[("SSH_AUTH_SOCK", "/run/flatpak/ssh-auth")]),
            ),
            (
                SOCKET_PCSC,
                fd_bind(&pcsc, "/run/pcscd/pcscd.comm"),
                env(&[("PCSCLITE_CSOCK_NAME", "/run/pcscd/pcscd.comm")]),
            ),
            (SOCKET_CUPS, fd_bind(&cups, "/var/run/cups/cups.sock"), BTreeMap::new()),
            (
                SOCKET_GPG_AGENT,
                fd_bind("{gpg-agent-socket}", &gpg_dest),
                BTreeMap::new(),
            ),
            (
                SOCKET_PULSEAUDIO,
                [
                    strs(&["--ro-bind-data", "{fd:pulse-config}", "/run/flatpak/pulse/config"]),
                    fd_bind(&pulse, "/run/flatpak/pulse/native"),
                    snd.clone(),
                ]
                .concat(),
                env(&[
                    ("PULSE_CLIENTCONFIG", "/run/flatpak/pulse/config"),
                    ("PULSE_SERVER", "unix:/run/flatpak/pulse/native"),
                ]),
            ),
            (
                SOCKET_X11,
                strs(&["--ro-bind-data", "{fd:xauthority}", "/run/flatpak/Xauthority"]),
                env(&[("XAUTHORITY", "/run/flatpak/Xauthority")]),
            ),
        ] {
            assert_eq!(
                run(bit, 0),
                ([x11_tmpfs(), args].concat(), vars),
                "socket bit {:#x}",
                bit
            );
        }
        // an agent socket that does not exist is not bound, and the
        // variable is dropped; nor is a variable naming a file that is no
        // socket
        std::env::set_var("SSH_AUTH_SOCK", format!("{}/missing", d));
        assert_eq!(run(SOCKET_SSH_AUTH, 0), (x11_tmpfs(), BTreeMap::new()));
        std::env::set_var("SSH_AUTH_SOCK", &gpgconf);
        assert_eq!(run(SOCKET_SSH_AUTH, 0), (x11_tmpfs(), BTreeMap::new()));
        // the late binds: gssproxy (and resolved) only with the network
        let late = |shares: u32| {
            let mut bw = Bwrap::new(true);
            add_socket_args_late(&mut bw, shares, &rt);
            bw.render_dry()
        };
        let gss = format!("{}/gssproxy", rt);
        assert!(!late(0)
            .iter()
            .any(|a| a.contains("gssproxy") || a.contains("io.systemd.Resolve")));
        let net = late(SHARED_NETWORK).join(" ");
        assert!(
            net.contains(&format!("--ro-bind {} /run/flatpak/gssproxy/", gss)),
            "{}",
            net
        );
        for k in VARS {
            std::env::remove_var(k);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A host tree for the configuration tests: a home directory, a
    /// runtime directory with the user's PulseAudio socket, and another
    /// socket of the user's outside the socket directories (standing in
    /// for the session bus).
    struct Tree {
        d: String,
        home: String,
        config_home: String,
        rt: String,
        _l: Vec<UnixListener>,
    }

    impl Tree {
        fn new(name: &str) -> Tree {
            let d = tmp(name);
            let home = format!("{}/home", d);
            let config_home = format!("{}/.config", home);
            let rt = format!("{}/rt", d);
            std::fs::create_dir_all(format!("{}/pulse", config_home)).unwrap();
            let l = vec![listen(&format!("{}/pulse/native", rt)), listen(&format!("{}/bus", rt))];
            Tree {
                d,
                home,
                config_home,
                rt,
                _l: l,
            }
        }

        fn h(&self) -> HostDirs<'_> {
            HostDirs {
                home: &self.home,
                config_home: &self.config_home,
                runtime_dir: &self.rt,
                uid: uid(),
            }
        }

        fn client_conf(&self, text: &str) {
            std::fs::write(format!("{}/pulse/client.conf", self.config_home), text).unwrap();
        }

        /// The PulseAudio socket bound (its real path), if any.
        fn pulse_bound(&self) -> Option<String> {
            let mut bw = Bwrap::new(true);
            add_pulseaudio_args(&mut bw, 0, &self.h());
            let a = bw.render_dry();
            let i = a.iter().position(|x| x == "/run/flatpak/pulse/native")?;
            assert_eq!(a[i - 2], "--ro-bind-fd", "{:?}", a);
            Some(a[i - 1].strip_prefix("{fd:socket:")?.strip_suffix('}')?.to_string())
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.d);
        }
    }

    /// A `default-server` from a client configuration (which an app
    /// granted the file may have written) names a socket of the user's
    /// outside `$XDG_RUNTIME_DIR/pulse` and `/run/pulse`: the launcher
    /// binds the default socket instead, never the named one. The same
    /// path from `PULSE_SERVER` (the user's session) is bound.
    #[test]
    fn pulse_config_cannot_name_another_socket() {
        let _g = env_lock();
        let t = Tree::new("pulse-conf");
        let native = format!("{}/pulse/native", t.rt);
        let bus = format!("{}/bus", t.rt);
        // no configuration: the default socket
        assert_eq!(t.pulse_bound().as_deref(), Some(native.as_str()));
        // the configuration names the default socket: bound
        t.client_conf(&format!("default-server = unix:{}\n", native));
        assert_eq!(t.pulse_bound().as_deref(), Some(native.as_str()));
        // ... another socket of the user's: the default is bound instead
        for v in [format!("unix:{}", bus), bus.clone(), format!("{{x}}unix:{}", bus)] {
            t.client_conf(&format!("default-server = {}\n", v));
            assert_eq!(t.pulse_bound().as_deref(), Some(native.as_str()), "{}", v);
        }
        // ... a symlink in the socket directory to that socket: refused
        // (the real path counts)
        let link = format!("{}/pulse/link", t.rt);
        std::os::unix::fs::symlink(&bus, &link).unwrap();
        t.client_conf(&format!("default-server = unix:{}\n", link));
        assert_eq!(t.pulse_bound().as_deref(), Some(native.as_str()));
        // ... the same through PULSE_CLIENTCONFIG
        let other = format!("{}/other.conf", t.d);
        std::fs::write(&other, format!("default-server = {}\n", bus)).unwrap();
        std::env::set_var("PULSE_CLIENTCONFIG", &other);
        assert_eq!(t.pulse_bound().as_deref(), Some(native.as_str()));
        std::env::remove_var("PULSE_CLIENTCONFIG");
        // without the default socket, nothing is bound (no fallback to
        // the named one)
        std::fs::remove_file(&native).unwrap();
        t.client_conf(&format!("default-server = {}\n", bus));
        assert_eq!(t.pulse_bound(), system_pulse());
        // the environment is the user's: PULSE_SERVER may name any socket
        std::env::set_var("PULSE_SERVER", format!("unix:{}", bus));
        assert_eq!(t.pulse_bound().as_deref(), Some(bus.as_str()));
        std::env::remove_var("PULSE_SERVER");
    }

    /// The legacy `<machine-id>-runtime` link in `~/.pulse` (in the home
    /// directory, so writable by an app with a home grant) cannot point
    /// the bind at another socket either.
    #[test]
    fn pulse_legacy_runtime_link_is_checked() {
        let _g = env_lock();
        let t = Tree::new("pulse-legacy");
        std::fs::remove_dir_all(format!("{}/pulse", t.rt)).unwrap();
        let legacy = format!("{}/.pulse", t.home);
        std::fs::create_dir_all(&legacy).unwrap();
        std::os::unix::fs::symlink(&t.rt, format!("{}/{}-runtime", legacy, pulse_machine_id())).unwrap();
        let planted = format!("{}/native", t.rt);
        std::fs::rename(format!("{}/bus", t.rt), &planted).unwrap();
        assert_eq!(t.pulse_bound(), system_pulse());
    }

    /// `.include` is followed to a bounded depth, only to absolute paths,
    /// and never into the apps' data directories.
    #[test]
    fn pulse_include_is_bounded() {
        let _g = env_lock();
        let t = Tree::new("pulse-include");
        let h = t.h();
        let native = format!("{}/pulse/native", t.rt);
        let leaf = format!("{}/leaf.conf", t.d);
        std::fs::write(&leaf, format!("default-server = unix:{}\n", native)).unwrap();
        // a chain of includes ending in the leaf, `n` levels deep
        let chain = |n: u32| -> String {
            let mut prev = leaf.clone();
            for i in 0..n {
                let f = format!("{}/inc{}.conf", t.d, i);
                std::fs::write(&f, format!("; level {}\n.include {}\n", i, prev)).unwrap();
                prev = f;
            }
            prev
        };
        let top = format!("{}/pulse/client.conf", t.config_home);
        let want = Some((format!("unix:{}", native), false));
        // the client configuration includes the chain: n + 1 levels
        for n in 0..MAX_INCLUDE_DEPTH {
            std::fs::write(&top, format!(".include {}\n", chain(n))).unwrap();
            assert_eq!(pulse_server_from_config(&top, 0, &h), want, "depth {}", n);
        }
        std::fs::write(&top, format!(".include {}\n", chain(MAX_INCLUDE_DEPTH))).unwrap();
        assert_eq!(pulse_server_from_config(&top, 0, &h), None);
        // relative includes and includes from an app's data are skipped
        let app = format!("{}/.var/app/org.example.App/config", t.home);
        std::fs::create_dir_all(&app).unwrap();
        std::fs::copy(&leaf, format!("{}/leaf.conf", app)).unwrap();
        std::fs::write(&top, format!(".include {}/leaf.conf\n", app)).unwrap();
        assert_eq!(pulse_server_from_config(&top, 0, &h), None);
        std::fs::write(&top, ".include leaf.conf\n").unwrap();
        assert_eq!(pulse_server_from_config(&top, 0, &h), None);
    }

    /// A client configuration that is not a regular file (a FIFO an app
    /// left there) is ignored without blocking the launch.
    #[test]
    fn config_fifo_does_not_block() {
        let _g = env_lock();
        let t = Tree::new("pulse-fifo");
        let top = format!("{}/pulse/client.conf", t.config_home);
        let c = std::ffi::CString::new(top.clone()).unwrap();
        // SAFETY: valid C string.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert_eq!(read_config(&top, uid()), None);
        assert_eq!(
            t.pulse_bound().as_deref(),
            Some(format!("{}/pulse/native", t.rt).as_str())
        );
    }

    /// `~/.cups/client.conf` cannot name a socket outside `/run/cups`
    /// either; `CUPS_SERVER` can.
    #[test]
    fn cups_config_cannot_name_another_socket() {
        let _g = env_lock();
        let t = Tree::new("cups-conf");
        let bus = format!("{}/bus", t.rt);
        std::fs::create_dir_all(format!("{}/.cups", t.home)).unwrap();
        std::fs::write(format!("{}/.cups/client.conf", t.home), format!("ServerName {}\n", bus)).unwrap();
        let bound = || {
            let mut bw = Bwrap::new(true);
            add_cups_args(&mut bw, &t.h());
            bw.render_dry()
        };
        let a = bound();
        assert!(!a.iter().any(|x| x.contains(&bus)), "{:?}", a);
        // the default socket, if the host has CUPS, is bound instead
        if let Some(s) = util::realpath("/var/run/cups/cups.sock").filter(|p| util::is_socket(p)) {
            assert_eq!(a, fd_bind(&s, "/var/run/cups/cups.sock"));
        }
        std::env::set_var("CUPS_SERVER", &bus);
        assert_eq!(bound(), fd_bind(&bus, "/var/run/cups/cups.sock"));
        std::env::remove_var("CUPS_SERVER");
    }

    /// The checks of a socket to bind: a socket, the user's or root's,
    /// in one of the given directories (by real path).
    #[test]
    fn open_host_socket_checks() {
        let t = Tree::new("open");
        let native = format!("{}/pulse/native", t.rt);
        let dirs = vec![format!("{}/pulse", t.rt)];
        assert_eq!(open_host_socket(&native, Some(&dirs), uid()).unwrap().real, native);
        assert_eq!(open_host_socket(&native, None, uid()).unwrap().real, native);
        let missing = format!("{}/pulse/none", t.rt);
        assert_eq!(open_host_socket(&missing, None, uid()).err(), Some(Refused::Missing));
        let bus = format!("{}/bus", t.rt);
        assert!(matches!(
            open_host_socket(&bus, Some(&dirs), uid()),
            Err(Refused::Bad(_))
        ));
        // a regular file is no socket
        let f = format!("{}/pulse/file", t.rt);
        std::fs::write(&f, "").unwrap();
        assert!(matches!(open_host_socket(&f, None, uid()), Err(Refused::Bad(_))));
        // another user's socket (unless the test runs as root, which owns
        // everything acceptable)
        if uid() != 0 {
            assert!(matches!(
                open_host_socket(&native, None, uid() + 1),
                Err(Refused::Bad(_))
            ));
        }
    }

    /// The system-wide sound socket the fallback may bind on this host
    /// (the test machine's own `/run/pulse/native`), if any.
    fn system_pulse() -> Option<String> {
        let p = "/run/pulse/native";
        (util::realpath("/run/pulse").as_deref() == Some("/run/pulse")
            && util::is_socket(p)
            && util::lstat(p).is_some_and(|st| util::is_type(&st, libc::S_IFSOCK)))
        .then(|| p.to_string())
    }

    /// B1: a symlink planted at `$XDG_RUNTIME_DIR/pulse/native` (an app
    /// with a writable `xdg-run/pulse` grant can) pointing at another
    /// socket of the user's is not followed: the bind is never the
    /// session bus.
    #[test]
    fn pulse_runtime_symlink_is_not_followed() {
        let _g = env_lock();
        let t = Tree::new("pulse-rt-link");
        let native = format!("{}/pulse/native", t.rt);
        let bus = format!("{}/bus", t.rt);
        std::fs::remove_file(&native).unwrap();
        std::os::unix::fs::symlink(&bus, &native).unwrap();
        assert_eq!(t.pulse_bound(), system_pulse());
        // nor through a configuration naming the default path
        t.client_conf(&format!("default-server = unix:{}\n", native));
        assert_eq!(t.pulse_bound(), system_pulse());
    }

    /// B2: a socket named by a session variable is the file at that path,
    /// not where a symlink planted there points (an app with a writable
    /// `xdg-run/keyring` or `xdg-run/gnupg` can replace the agent socket
    /// with a link to the session bus).
    #[test]
    fn session_variable_symlink_is_not_followed() {
        let _g = env_lock();
        let t = Tree::new("env-link");
        let bus = format!("{}/bus", t.rt);
        let link = format!("{}/keyring/ssh", t.rt);
        std::fs::create_dir_all(format!("{}/keyring", t.rt)).unwrap();
        std::os::unix::fs::symlink(&bus, &link).unwrap();
        let run = |bit: u32| {
            let mut bw = Bwrap::new(true);
            add_socket_args_environment(&mut bw, 0, bit, &t.h(), None, 0, false);
            (bw.render_dry().join(" "), bw.env.clone())
        };
        std::env::set_var("SSH_AUTH_SOCK", &link);
        let (a, env) = run(SOCKET_SSH_AUTH);
        assert!(
            !a.contains("ssh-auth") && !env.contains_key("SSH_AUTH_SOCK"),
            "{} {:?}",
            a,
            env
        );
        std::env::remove_var("SSH_AUTH_SOCK");
        std::env::set_var("PCSCLITE_CSOCK_NAME", &link);
        let (a, _) = run(SOCKET_PCSC);
        assert!(!a.contains("pcscd.comm"), "{}", a);
        std::env::remove_var("PCSCLITE_CSOCK_NAME");
        std::env::set_var("CUPS_SERVER", &link);
        let (a, _) = run(SOCKET_CUPS);
        assert!(!a.contains(&bus) && !a.contains(&link), "{}", a);
        std::env::remove_var("CUPS_SERVER");
        std::env::set_var("PULSE_SERVER", format!("unix:{}", link));
        assert_eq!(
            t.pulse_bound().as_deref(),
            Some(format!("{}/pulse/native", t.rt).as_str())
        );
        std::env::remove_var("PULSE_SERVER");
        // the real socket at the named path is bound
        std::fs::remove_file(&link).unwrap();
        let _l = listen(&link);
        std::env::set_var("SSH_AUTH_SOCK", &link);
        assert!(run(SOCKET_SSH_AUTH).0.contains(&format!("{{fd:socket:{}}}", link)));
        std::env::remove_var("SSH_AUTH_SOCK");
    }

    /// B2: the gpg-agent socket `gpgconf` reports gets the same checks
    /// and is bound by descriptor.
    #[test]
    fn gpg_agent_socket_is_checked() {
        let _g = env_lock();
        let t = Tree::new("gpg");
        let agent = format!("{}/gnupg/S.gpg-agent", t.rt);
        std::fs::create_dir_all(format!("{}/gnupg", t.rt)).unwrap();
        let gpgconf = format!("{}/gpgconf", t.d);
        std::fs::write(&gpgconf, format!("#!/bin/sh\necho {}\n", agent)).unwrap();
        std::fs::set_permissions(&gpgconf, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let dest = format!("/run/user/{}/gnupg/S.gpg-agent", uid());
        let run = || {
            let mut bw = Bwrap::new(false);
            add_gpg_agent_args(&mut bw, Some(&gpgconf), uid());
            bw.render_dry()
        };
        // missing: nothing (as --ro-bind-try)
        assert_eq!(run(), Vec::<String>::new());
        // a symlink to the session bus: refused
        std::os::unix::fs::symlink(format!("{}/bus", t.rt), &agent).unwrap();
        assert_eq!(run(), Vec::<String>::new());
        // the agent's own socket: bound by descriptor
        std::fs::remove_file(&agent).unwrap();
        let _l = listen(&agent);
        assert_eq!(run(), fd_bind(&agent, &dest));
    }

    /// A relative `.include` is not followed, even where it would resolve
    /// (from the launcher's working directory) to a file that names a
    /// socket.
    #[test]
    fn pulse_relative_include_is_not_followed() {
        let _g = env_lock();
        let t = Tree::new("pulse-rel");
        let h = t.h();
        let leaf = format!("{}/leaf.conf", t.d);
        std::fs::write(&leaf, format!("default-server = unix:{}/pulse/native\n", t.rt)).unwrap();
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        let up = "../".repeat(cwd.components().count() - 1);
        let rel = format!("{}{}", up, &leaf[1..]);
        assert!(util::realpath(&rel).is_some(), "{}", rel);
        let top = format!("{}/pulse/client.conf", t.config_home);
        std::fs::write(&top, format!(".include {}\n", rel)).unwrap();
        assert_eq!(pulse_server_from_config(&top, 0, &h), None);
    }

    /// The system's own client configuration (root's, in /etc) may name a
    /// socket anywhere; an `.include` from it may not.
    #[test]
    fn system_config_is_trusted() {
        assert!(trusted_system_config("/etc/pulse/client.conf", 0, 0));
        assert!(trusted_system_config("/etc/cups/client.conf", 0, 0));
        assert!(!trusted_system_config("/etc/pulse/client.conf", 1000, 0));
        assert!(!trusted_system_config("/etc/pulse/client.conf", 0, 1));
        assert!(!trusted_system_config("/home/u/.config/pulse/client.conf", 0, 0));
    }

    #[test]
    fn pulse_servers() {
        assert_eq!(
            parse_pulse_server("unix:/run/pulse/native"),
            (Some("/run/pulse/native".into()), false)
        );
        assert_eq!(parse_pulse_server("{abc}unix:/x tcp:host"), (Some("/x".into()), false));
        assert_eq!(parse_pulse_server("tcp:host:4713"), (None, true));
        assert_eq!(parse_pulse_server("bogus"), (None, false));
    }

    /// [+] `options.audio = "playback-only"` (docs/configuration.md, "Audio:
    /// playback only"): the playback-only server's socket in place of the
    /// session's, whatever PULSE_SERVER names, no `/dev/snd` bind, and
    /// `/dev/snd` masked under `devices=all`; without the socket, no server
    /// at all. Without the option, unchanged (the test above).
    #[test]
    fn playback_only_binds_its_own_socket_and_no_sound_devices() {
        let d = std::env::temp_dir().join(format!("flatnix-playback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("rt/flatnix-pulse-playback")).unwrap();
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        let rt = format!("{}/rt", d);
        let home = format!("{}/home", d);
        let h = HostDirs {
            home: &home,
            config_home: &home,
            runtime_dir: &rt,
            uid: unsafe { libc::getuid() },
        };
        let sock = format!("{}/{}", rt, PLAYBACK_ONLY_SOCKET);
        let run = |devices: u32, dry: bool| -> (Vec<String>, BTreeMap<String, String>) {
            let mut bw = Bwrap::new(dry);
            add_playback_only_pulseaudio_args(&mut bw, &h);
            mask_sound_devices(&mut bw, devices);
            (bw.render_dry(), bw.env.clone())
        };
        let mask = if util::is_dir("/dev/snd") {
            vec!["--tmpfs".to_string(), "/dev/snd".into()]
        } else {
            vec![]
        };
        // no socket yet: nothing bound, PULSE_SERVER unset (not dry: the
        // launcher checks the socket)
        let (args, env) = run(0, false);
        assert!(args.is_empty(), "{:?}", args);
        assert!(!env.contains_key("PULSE_SERVER") && !env.contains_key("PULSE_CLIENTCONFIG"));
        let _l = listen(&sock);
        for devices in [0, DEVICE_DRI, DEVICE_ALL] {
            let (args, env) = run(devices, false);
            let mut want: Vec<String> = ["--ro-bind-data", "{fd:pulse-config}", "/run/flatpak/pulse/config"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            want.extend(fd_bind(&sock, "/run/flatpak/pulse/native"));
            if devices & DEVICE_ALL != 0 {
                want.extend(mask.clone());
            }
            assert_eq!(args, want, "devices {:#x}", devices);
            assert!(!args.iter().any(|a| a == "--dev-bind"), "{:?}", args);
            assert_eq!(
                env.get("PULSE_SERVER").map(String::as_str),
                Some("unix:/run/flatpak/pulse/native")
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// [+] The playback-only socket is checked as the others
    /// (docs/security-tradeoffs.md 6.9): a symlink in its place, or in place
    /// of its directory, to another socket (such as the session's, by an
    /// app granted the runtime directory) is refused, and so is a file that
    /// is no socket; the app then gets no sound server.
    #[test]
    fn playback_only_refuses_a_link_in_place_of_its_socket() {
        let d = std::env::temp_dir().join(format!("flatnix-playback-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("rt/pulse")).unwrap();
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        let rt = format!("{}/rt", d);
        let h = HostDirs {
            home: &d,
            config_home: &d,
            runtime_dir: &rt,
            uid: unsafe { libc::getuid() },
        };
        let session = format!("{}/pulse/native", rt);
        let _l = listen(&session);
        let run = || {
            let mut bw = Bwrap::new(false);
            add_playback_only_pulseaudio_args(&mut bw, &h);
            (bw.render_dry(), bw.env.clone())
        };
        let dir = format!("{}/flatnix-pulse-playback", rt);
        // the directory is a link to the session's
        std::os::unix::fs::symlink(format!("{}/pulse", rt), &dir).unwrap();
        let (args, env) = run();
        assert!(args.is_empty(), "linked directory: {:?}", args);
        assert!(!env.contains_key("PULSE_SERVER"));
        std::fs::remove_file(&dir).unwrap();
        std::fs::create_dir(&dir).unwrap();
        let sock = format!("{}/{}", rt, PLAYBACK_ONLY_SOCKET);
        // the socket is a link to the session's
        std::os::unix::fs::symlink(&session, &sock).unwrap();
        let (args, env) = run();
        assert!(args.is_empty(), "linked socket: {:?}", args);
        assert!(!env.contains_key("PULSE_SERVER"));
        std::fs::remove_file(&sock).unwrap();
        // a regular file
        std::fs::write(&sock, "").unwrap();
        let (args, _) = run();
        assert!(args.is_empty(), "regular file: {:?}", args);
        std::fs::remove_file(&sock).unwrap();
        // the real socket is bound
        let _p = listen(&sock);
        let (args, _) = run();
        assert!(
            args.windows(3)
                .any(|w| w == fd_bind(&sock, "/run/flatpak/pulse/native").as_slice()),
            "{:?}",
            args
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
