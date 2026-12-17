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

fn read_lines(path: &str) -> Option<Vec<String>> {
    util::read_to_string(path).map(|s| s.lines().map(|l| l.to_string()).collect())
}

/// `flatpak_run_get_pulseaudio_server_user_config`.
fn pulse_server_from_config(path: &str, depth: u32) -> Option<String> {
    if depth > 10 {
        return None;
    }
    for line in read_lines(path)? {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(inc) = line.strip_prefix(".include ") {
            if let Some(f) = pulse_server_from_config(inc.trim(), depth + 1) {
                return Some(f);
            }
        } else if line.starts_with('[') {
            return None;
        } else {
            let mut it = line.splitn(2, '=');
            if let (Some(k), Some(v)) = (it.next(), it.next()) {
                if k.trim_end() == "default-server" {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

fn pulse_server(h: &HostDirs) -> Option<String> {
    if let Ok(s) = std::env::var("PULSE_SERVER") {
        return Some(s);
    }
    if let Ok(c) = std::env::var("PULSE_CLIENTCONFIG") {
        return pulse_server_from_config(&c, 0);
    }
    pulse_server_from_config(&format!("{}/pulse/client.conf", h.config_home), 0)
        .or_else(|| pulse_server_from_config("/etc/pulse/client.conf", 0))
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

fn pulse_runtime_dir(h: &HostDirs) -> Option<String> {
    if let Ok(v) = std::env::var("PULSE_RUNTIME_PATH") {
        return util::realpath(&v);
    }
    let d = format!("{}/pulse", h.runtime_dir);
    if util::is_dir(&d) {
        return util::realpath(&d);
    }
    let home = [format!("{}/.pulse", h.home), format!("{}/pulse", h.config_home)]
        .into_iter()
        .find(|p| util::is_dir(p))?;
    let d = format!("{}/{}-runtime", home, pulse_machine_id());
    if util::is_dir(&d) {
        util::realpath(&d)
    } else {
        None
    }
}

/// `flatpak_run_add_pulseaudio_args`.
pub fn add_pulseaudio_args(bw: &mut Bwrap, shares: u32, h: &HostDirs) {
    let server = pulse_server(h);
    let runtime = pulse_runtime_dir(h);
    let mut remote = false;
    let mut socket = None;
    if let Some(s) = &server {
        let (sock, r) = parse_pulse_server(s);
        socket = sock;
        remote = r;
    }
    if socket.is_none() && !remote {
        if let Some(rt) = &runtime {
            let p = format!("{}/native", rt);
            if util::exists(&p) {
                socket = Some(p);
            }
        }
    }
    if socket.is_none() && !remote {
        socket = util::realpath("/var/run/pulse/native").filter(|p| util::exists(p));
    }
    bw.unset_env("PULSE_SERVER");
    if remote {
        if shares & SHARED_NETWORK == 0 {
            crate::warn("Remote PulseAudio server configured.");
            crate::warn("PulseAudio access will require --share=network permission.");
        }
        if let Some(s) = &server {
            bw.set_env("PULSE_SERVER", s);
        }
    } else if let Some(sock) = socket.filter(|s| util::exists(s)) {
        bw.add_data("pulse-config", b"enable-shm=no\n", "/run/flatpak/pulse/config");
        bw.add(&["--ro-bind", &sock, "/run/flatpak/pulse/native"]);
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

fn cups_is_socket(s: &str) -> bool {
    s.starts_with('/') && !s.contains(':')
}

fn cups_server_from_config(path: &str) -> Option<String> {
    for line in read_lines(path)? {
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.splitn(2, ' ');
        if let (Some("ServerName"), Some(v)) = (it.next(), it.next()) {
            let v = v.trim_start();
            if cups_is_socket(v) {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// `flatpak_run_add_cups_args`.
pub fn add_cups_args(bw: &mut Bwrap, h: &HostDirs) {
    let server = std::env::var("CUPS_SERVER")
        .ok()
        .filter(|s| cups_is_socket(s))
        .or_else(|| cups_server_from_config(&format!("{}/.cups/client.conf", h.home)))
        .or_else(|| cups_server_from_config("/etc/cups/client.conf"))
        .unwrap_or_else(|| "/var/run/cups/cups.sock".to_string());
    if !util::exists(&server) {
        crate::debug("Could not find CUPS server");
        return;
    }
    bw.add(&["--ro-bind", &server, "/var/run/cups/cups.sock"]);
}

fn add_ssh_args(bw: &mut Bwrap) {
    let Ok(sock) = std::env::var("SSH_AUTH_SOCK") else {
        return;
    };
    if !util::exists(&sock) {
        bw.unset_env("SSH_AUTH_SOCK");
        return;
    }
    bw.add(&["--ro-bind", &sock, "/run/flatpak/ssh-auth"]);
    bw.set_env("SSH_AUTH_SOCK", "/run/flatpak/ssh-auth");
}

fn add_pcsc_args(bw: &mut Bwrap) {
    let sandbox = "/run/pcscd/pcscd.comm";
    let sock = match std::env::var("PCSCLITE_CSOCK_NAME") {
        Ok(s) => {
            if !util::exists(&s) {
                bw.unset_env("PCSCLITE_CSOCK_NAME");
                return;
            }
            s
        }
        Err(_) => {
            if !util::exists(sandbox) {
                return;
            }
            sandbox.to_string()
        }
    };
    bw.add(&["--ro-bind", &sock, sandbox]);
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
    bw.add(&["--ro-bind-try", &agent, &dest]);
}

/// `flatpak_run_add_socket_args_environment` minus Wayland (handled by the
/// caller because it needs the instance id and the sync fd).
pub fn add_socket_args_environment(bw: &mut Bwrap, shares: u32, sockets: u32, h: &HostDirs, gpgconf: Option<&str>) {
    super::x11::add_x11_args(bw, sockets & SOCKET_X11 != 0, shares, h.home);
    if sockets & SOCKET_SSH_AUTH != 0 {
        add_ssh_args(bw);
    }
    if sockets & SOCKET_PULSEAUDIO != 0 {
        crate::debug("Allowing pulseaudio access");
        add_pulseaudio_args(bw, shares, h);
    }
    if sockets & SOCKET_PCSC != 0 {
        add_pcsc_args(bw);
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
}
