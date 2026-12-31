// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Tests of whole launches on a host of their own (host_tests.rs).

use serde_json::json;

use super::host_tests::{answer, difference, expected, full_host, input, options, profile, store, TestHost, ENV};
use super::*;

const PROFILE: &str = "/etc/flatnix/app.profile.json";
const PROJECT: &str = "/home/user/project";

/// Not a test on its own: the options of a launch, or the /etc/passwd of a real
/// start (`true`).
#[test]
#[ignore]
fn launched_there() {
    let Some((project, start)) = input::<(Option<String>, bool)>() else {
        // skip-ok: a helper process, run only by the test that starts it
        return;
    };
    let opts = Options {
        profile: PROFILE.into(),
        print: (!start).then_some(PrintFormat::Lines),
        project,
        command: vec![store("app/bin/app").into()],
        ..Options::default()
    };
    match prepare(&opts).map_err(|e| e.msg).unwrap() {
        Outcome::Printed(d) => answer(&options(d.bwrap)),
        Outcome::Exec(l) => {
            let files = l.inherit.iter().map(|f| format!("/proc/self/fd/{}", f.as_raw_fd()));
            let is_it = |f: &String| util::readlink(f).is_some_and(|to| to.starts_with("/memfd:passwd "));
            let passwd = files.into_iter().find(is_it).unwrap();
            answer(&[std::fs::read_to_string(passwd).unwrap()]);
        }
    }
}

/// The options of a launch in their order. `gui` is an app with a display,
/// sound, a GPU and a /dev/shm for its instances, `fhs` the same with an FHS
/// root, `cli` a CLI tool without any of it.
const OPTIONS: &str = r"
@bwrap/bin/bwrap
--clearenv
!cli: --ro-bind @alsa @alsa
--ro-bind @app @app
!cli: --ro-bind @driver @driver
!cli: --ro-bind @driver-32 @driver-32
fhs: --ro-bind @fhs @fhs
!cli: --ro-bind @font/share/fonts @font/share/fonts
!cli: --ro-bind @fontconfig @fontconfig
--ro-bind @locales @locales
!cli: --ro-bind @mesa @mesa
!cli: --ro-bind @pipewire @pipewire
fhs: --symlink /usr/lib64 /lib64
fhs: --ro-bind @fhs/usr /usr
fhs: --ro-bind @fhs/etc/profile /etc/profile
fhs: --ro-bind-data {fd:fhs-ld-so-conf} /etc/ld.so.conf
fhs: --size 16777216
fhs: --tmpfs /run/flatnix/fhs
fhs: --symlink /run/flatnix/fhs/ld.so.cache /etc/ld.so.cache
!fhs: --symlink @app/bin/sh /bin/sh
!fhs: --symlink @app/bin/env /usr/bin/env
--unshare-user
--disable-userns
--proc /proc
--unshare-pid
--dir /tmp
--dir /var/tmp
--dir /run/host
--perms 0700
--dir /run/user/65534
--setenv XDG_RUNTIME_DIR /run/user/65534
--symlink ../run /var/run
--ro-bind-try /proc/self/ns/user /run/.userns
--symlink /etc/timezone /var/db/zoneinfo
--ro-bind /sys/block /sys/block
--ro-bind /sys/bus /sys/bus
--ro-bind /sys/class /sys/class
--ro-bind /sys/dev /sys/dev
--ro-bind /sys/devices /sys/devices
--ro-bind-data {fd:passwd} /etc/passwd
cli: --ro-bind-data {fd:hostname} /etc/hostname
--ro-bind-data {fd:group} /etc/group
--ro-bind-data {fd:pkcs11-conf} /etc/pkcs11/pkcs11.conf
--ro-bind /etc/machine-id /etc/machine-id
--ro-bind-data {fd:nsswitch} /etc/nsswitch.conf
!cli: --ro-bind @fontconfig /etc/fonts
--ro-bind @cacert/ca.crt /etc/ssl/certs/ca-certificates.crt
--ro-bind @cacert/ca.crt /etc/ssl/certs/ca-bundle.crt
!cli: --ro-bind @alsa/asound.conf /etc/asound.conf
!cli: --ro-bind @pipewire/alsa.conf /etc/alsa/conf.d/50-pipewire.conf
--symlink ../run/host/os-release /etc/os-release
!cli: --bind-fd {fd:var-cache} /var/cache
!cli: --bind-fd {fd:var-data} /var/data
!cli: --bind-fd {fd:var-config} /var/config
!cli: --bind-fd {fd:var-tmp} /var/tmp
fhs: --ro-bind @tzdata/share/zoneinfo /etc/zoneinfo
fhs: --symlink zoneinfo/Europe/Zurich /etc/localtime
!fhs: --ro-bind @tzdata/share/zoneinfo /usr/share/zoneinfo
!fhs: --symlink ../usr/share/zoneinfo/Europe/Zurich /etc/localtime
!fhs: --symlink ../usr/share/zoneinfo /etc/zoneinfo
--ro-bind-data {fd:timezone} /etc/timezone
--seccomp {fd:seccomp}
--ro-bind /etc/host.conf /etc/host.conf
--ro-bind /etc/hosts /etc/hosts
--ro-bind /etc/gai.conf /etc/gai.conf
--ro-bind /run/user/65534/.flatpak/{instance-id} /run/flatpak/.flatpak/{instance-id}
--lock-file /run/flatpak/.flatpak/{instance-id}/.ref
--ro-bind /run/user/65534/.flatpak/{instance-id}-private/monitor /run/host/monitor
--symlink /run/host/monitor/resolv.conf /etc/resolv.conf
--perms 0600
--file {fd:flatpak-info-file} /.flatpak-info
--ro-bind-data {fd:flatpak-info-data} /.flatpak-info
--setenv container flatpak
--ro-bind-data {fd:container-manager} /run/host/container-manager
--info-fd {fd:info}
--bind /run/user/65534/.flatpak/{app}/xdg-run /run/user/65534
cli: --unshare-ipc
--dev /dev
--dev-bind-try /dev/ntsync /dev/ntsync
!cli: --dev-bind /dev/dri /dev/dri
!cli: --dev-bind /dev/udmabuf /dev/udmabuf
!cli: --dev-bind /dev/nvidiactl /dev/nvidiactl
!cli: --dev-bind /dev/nvidia0 /dev/nvidia0
!cli: --bind {per-app-dev-shm} /dev/shm
--bind /run/user/65534/.flatpak/{app}/tmp /tmp
--tmpfs /home/user
--bind /run/user/65534/app/{app} /run/flatpak/app/{app}
cli: --bind /home/user/.var/cli/my-agent /home/user/.var/cli/my-agent
cli: --bind-fd {fd:project-root} /home/user/project
!cli: --bind /home/user/.var/app/{app} /home/user/.var/app/{app}
!cli: --ro-bind /run/user/65534/wayland-0 /run/flatpak/wayland-0
--tmpfs /tmp/.X11-unix
!cli: --tmpfs /tmp/.X11-unix
!cli: --ro-bind /dev/null /tmp/.X11-unix/X7
!cli: --ro-bind /tmp/.X11-unix/X7 /tmp/.X11-unix/X7
!cli: --ro-bind-data {fd:xauthority} /run/flatpak/Xauthority
!cli: --ro-bind-data {fd:pulse-config} /run/flatpak/pulse/config
!cli: --ro-bind-fd {fd:socket:/run/user/65534/pulse/native} /run/flatpak/pulse/native
--ro-bind /run/user/65534/.flatpak/{app}/.ref /run/flatpak/per-app-dirs-ref
--lock-file /run/flatpak/per-app-dirs-ref
!cli: --tmpfs /run/host/fonts-cache
!cli: --remount-ro /run/host/fonts-cache
!cli: --ro-bind @profile/share/fonts /run/host/profile-fonts/0
!cli: --ro-bind-fd {fd:theme:/home/user/.local/share/fonts} /run/host/user-fonts
!cli: --tmpfs /run/host/user-fonts-cache
!cli: --remount-ro /run/host/user-fonts-cache
!cli: --ro-bind-data {fd:font-dirs} /run/host/font-dirs.xml
!cli: --ro-bind-data {fd:fonts-conf} /run/flatnix/fonts.conf
!cli: --symlink @driver /run/opengl-driver
!cli: --symlink @driver-32 /run/opengl-driver-32
--symlink /app/lib/debug/source /run/build
--symlink /usr/lib/debug/source /run/build-runtime
cli: --chdir /home/user/project
!cli: --file {fd:gate} /.flatnix-ready
--remount-ro /
!cli: --setenv DISPLAY :7
--setenv FLATPAK_ID {app}
cli: --setenv HOME /home/user/.var/cli/my-agent
!cli: --setenv FLATPAK_SANDBOX_DIR /home/user/.var/app/{app}/sandbox
!cli: --setenv FONTCONFIG_FILE /run/flatnix/fonts.conf
!cli: --setenv HOME /home/user
--setenv LANG de_CH.UTF-8
--setenv LOCALE_ARCHIVE @locales/lib/locale/locale-archive
--setenv PATH @app/bin
--setenv PS1 [📦 $FLATPAK_ID \W]\$
cli: --setenv SHELL @app/bin/sh
cli: --setenv XDG_CACHE_HOME /home/user/.var/cli/my-agent/.cache
!cli: --setenv PULSE_CLIENTCONFIG /run/flatpak/pulse/config
!cli: --setenv PULSE_SERVER unix:/run/flatpak/pulse/native
!cli: --setenv SHELL /bin/sh
!cli: --setenv XAUTHORITY /run/flatpak/Xauthority
!cli: --setenv XCURSOR_PATH @app/share/icons:/run/host/user-share/icons:/run/host/share/icons
!cli: --setenv XDG_CACHE_HOME /home/user/.var/app/{app}/cache
--setenv XDG_CONFIG_DIRS @app/etc/xdg:/etc/xdg
cli: --setenv XDG_CONFIG_HOME /home/user/.var/cli/my-agent/.config
!cli: --setenv XDG_CONFIG_HOME /home/user/.var/app/{app}/config
--setenv XDG_DATA_DIRS @app/share:/run/host/user-share:/run/host/share
cli: --setenv XDG_DATA_HOME /home/user/.var/cli/my-agent/.local/share
cli: --setenv XDG_STATE_HOME /home/user/.var/cli/my-agent/.local/state
!cli: --setenv XDG_DATA_HOME /home/user/.var/app/{app}/data
!cli: --setenv XDG_STATE_HOME /home/user/.var/app/{app}/.local/state
-- @app/bin/app
";

fn launched(h: &TestHost, kind: &str, start: bool) -> Vec<String> {
    let mut v = profile(kind == "fhs");
    if kind == "cli" {
        let example = include_str!("../../../docs/examples/org.flatnix.cli.my-agent.profile.json");
        let cli: serde_json::Value = serde_json::from_str(example).unwrap();
        for part in ["appId", "match", "cli", "permissions"] {
            v[part] = cli[part].clone();
        }
        v["cli"]["shell"] = json!(store("app/bin/sh"));
    } else {
        v["permissions"]["context"] = json!({
            "shared": ["ipc", "network"],
            "sockets": ["pulseaudio", "wayland", "x11"],
            "devices": ["dri"],
            "features": ["per-app-dev-shm"],
            "filesystems": [],
            "persistent": [],
        });
        v["options"]["x11"] = json!("flatpak");
    }
    h.file(PROFILE, v.to_string());
    let project = (kind == "cli").then_some(PROJECT);
    let got: Vec<String> = h.run("run::launch_tests::launched_there", &ENV, &(project, start));
    let app = v["appId"].as_str().unwrap();
    got.iter().map(|o| o.replace(app, "{app}")).collect()
}

/// `sub_tests::each_grant_adds_its_options` is the same for a sub-sandbox. What
/// the two share comes from the same functions, and these lists show what each
/// of them asks for.
#[test]
fn a_launch_gets_these_options() {
    let Some(h) = full_host("launch") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    h.dir(PROJECT);
    let wrong = ["gui", "fhs", "cli"].into_iter().filter_map(|kind| {
        let d = difference(&launched(&h, kind, false), &expected(OPTIONS, &[kind]))?;
        Some(format!("{}: {}", kind, d))
    });
    let wrong = Vec::from_iter(wrong);
    assert!(wrong.is_empty(), "{:#?}", wrong);
}

/// A CLI tool has a home of its own, and /etc/passwd names that one.
#[test]
fn a_tool_finds_its_own_home_in_passwd() {
    let Some(h) = full_host("passwd") else {
        return; // skip-ok: TestHost::new reports the skip
    };
    h.dir(PROJECT);
    let passwd = launched(&h, "cli", true).remove(0);
    let first = "user:x:65534:65534:A User:/home/user/.var/cli/my-agent:/bin/sh";
    assert_eq!(passwd.lines().next(), Some(first));
}
