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

/// [+] The socket of flatnix's playback-only PulseAudio server, relative to
/// the runtime directory (`apps.<name>.audio = "playback-only"`,
/// docs/configuration.md "Audio: playback only"; the NixOS module's
/// modules/audio-playback.nix listens there).
pub const PLAYBACK_ONLY_SOCKET: &str = "flatnix-pulse-playback/native";

/// [+] `add_pulseaudio_args` for `options.audio = "playback-only"`: the
/// playback-only server's socket in place of the session's, at the same
/// place and with the same variables, whatever `PULSE_SERVER` or a client
/// configuration names (never a remote server), and never `/dev/snd`.
/// Without that socket the app gets no sound server at all: never the
/// session's socket instead.
pub fn add_playback_only_pulseaudio_args(bw: &mut Bwrap, h: &HostDirs) {
    let sock = format!("{}/{}", h.runtime_dir, PLAYBACK_ONLY_SOCKET);
    bw.unset_env("PULSE_SERVER");
    if !bw.dry && !util::exists(&sock) {
        crate::warn(&format!(
            "audio = \"playback-only\": no playback-only sound server at {}; the app has no sound \
             (security.flatnix.audio.playbackOnlyServer.enable in the NixOS configuration)",
            sock
        ));
        return;
    }
    bw.add_data("pulse-config", b"enable-shm=no\n", "/run/flatpak/pulse/config");
    bw.add(&["--ro-bind", &sock, "/run/flatpak/pulse/native"]);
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
        add_ssh_args(bw);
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
    use std::collections::BTreeMap;

    /// Each socket permission adds its own binds and variables and nothing
    /// else; without it, none of them (a sandbox without `ssh-auth` never
    /// sees the agent socket, and so on). The network-only binds need the
    /// network share. The only test here that sets these variables.
    #[test]
    fn each_socket_bit_adds_only_its_own_binds() {
        let d = std::env::temp_dir().join(format!("flatnix-sockets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("rt")).unwrap();
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        for f in ["ssh", "pcsc", "cups", "pulse", "gpgconf", "rt/gssproxy"] {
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
            uid: 1000,
        };
        let gpgconf = format!("{}/gpgconf", d);
        let run = |sockets: u32, shares: u32| -> (Vec<String>, BTreeMap<String, String>) {
            let mut bw = Bwrap::new(true);
            add_socket_args_environment(&mut bw, shares, sockets, &h, Some(&gpgconf), 0, false);
            (bw.render_dry(), bw.env.clone())
        };
        let x11_tmpfs = || vec!["--tmpfs".to_string(), "/tmp/.X11-unix".into()];
        let strs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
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
        for (bit, args, vars) in [
            (
                SOCKET_SSH_AUTH,
                strs(&["--ro-bind", &ssh, "/run/flatpak/ssh-auth"]),
                env(&[("SSH_AUTH_SOCK", "/run/flatpak/ssh-auth")]),
            ),
            (
                SOCKET_PCSC,
                strs(&["--ro-bind", &pcsc, "/run/pcscd/pcscd.comm"]),
                env(&[("PCSCLITE_CSOCK_NAME", "/run/pcscd/pcscd.comm")]),
            ),
            (
                SOCKET_CUPS,
                strs(&["--ro-bind", &cups, "/var/run/cups/cups.sock"]),
                BTreeMap::new(),
            ),
            (
                SOCKET_GPG_AGENT,
                strs(&[
                    "--ro-bind-try",
                    "{gpg-agent-socket}",
                    "/run/user/1000/gnupg/S.gpg-agent",
                ]),
                BTreeMap::new(),
            ),
            (
                SOCKET_PULSEAUDIO,
                [
                    strs(&[
                        "--ro-bind-data",
                        "{fd:pulse-config}",
                        "/run/flatpak/pulse/config",
                        "--ro-bind",
                        &pulse,
                        "/run/flatpak/pulse/native",
                    ]),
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
        // variable is dropped
        std::env::set_var("SSH_AUTH_SOCK", format!("{}/missing", d));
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
        for k in [
            "SSH_AUTH_SOCK",
            "PCSCLITE_CSOCK_NAME",
            "CUPS_SERVER",
            "PULSE_SERVER",
            "DISPLAY",
            "XAUTHORITY",
        ] {
            std::env::remove_var(k);
        }
        let _ = std::fs::remove_dir_all(&d);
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
            uid: 1000,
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
        std::fs::write(&sock, "").unwrap();
        for devices in [0, DEVICE_DRI, DEVICE_ALL] {
            let (args, env) = run(devices, false);
            let mut want: Vec<String> = [
                "--ro-bind-data",
                "{fd:pulse-config}",
                "/run/flatpak/pulse/config",
                "--ro-bind",
                &sock,
                "/run/flatpak/pulse/native",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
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
}
