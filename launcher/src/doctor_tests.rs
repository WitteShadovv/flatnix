// SPDX-License-Identifier: GPL-3.0-or-later
//
// Unit tests of `flatnix doctor` (doctor.rs): every probe against a faked
// host. Nothing of the machine running the tests is read.

// the fakes are built field by field, one probe input at a time
#![allow(clippy::field_reassign_with_default)]

use super::*;
use crate::inspect::Kind;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Fake {
    env: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
    sockets: BTreeSet<String>,
    now: u64,
    userns: Option<String>,
    abi: Option<Result<i32, i32>>,
    release: String,
    globals: Option<Result<Vec<String>, String>>,
    bus: Option<Result<NameState, String>>,
    reports: Vec<(String, String)>,
    manifests: Vec<(String, String)>,
    shadows: Vec<crate::inspect::Shadow>,
    lost: Vec<(String, Vec<userdirs::Lost>)>,
    mtimes: BTreeMap<String, u64>,
    pw_home: Option<String>,
    /// path -> resolved path; others do not resolve
    links: BTreeMap<String, String>,
}

impl Fake {
    fn env(mut self, k: &str, v: &str) -> Self {
        self.env.insert(k.into(), v.into());
        self
    }
    fn file(mut self, p: &str, t: &str) -> Self {
        self.files.insert(p.into(), t.into());
        self
    }
    fn socket(mut self, p: &str) -> Self {
        self.sockets.insert(p.into());
        self
    }
}

impl Host for Fake {
    fn env(&self, key: &str) -> Option<String> {
        self.env.get(key).cloned()
    }
    fn read(&self, path: &str) -> Option<String> {
        self.files.get(path).cloned()
    }
    fn is_socket(&self, path: &str) -> bool {
        self.sockets.contains(path)
    }
    fn list_dir(&self, path: &str) -> Vec<String> {
        let pre = format!("{}/", path);
        self.files
            .keys()
            .filter_map(|k| k.strip_prefix(&pre))
            .filter(|r| !r.contains('/'))
            .map(String::from)
            .collect()
    }
    fn now(&self) -> u64 {
        self.now
    }
    fn userns_probe(&self) -> Result<(), String> {
        match &self.userns {
            None => Ok(()),
            Some(e) => Err(e.clone()),
        }
    }
    fn landlock_abi(&self) -> Result<i32, i32> {
        self.abi.unwrap_or(Ok(6))
    }
    fn kernel_release(&self) -> Option<String> {
        Some(self.release.clone())
    }
    fn nodename(&self) -> String {
        "host".into()
    }
    fn wayland_globals(&self, _: &str) -> Result<Vec<String>, String> {
        self.globals.clone().unwrap_or_else(|| Ok(vec![]))
    }
    fn bus_name(&self, _: &str) -> Result<NameState, String> {
        self.bus.clone().unwrap_or(Ok(NameState::Running))
    }
    fn reports(&self) -> Vec<(String, String)> {
        self.reports.clone()
    }
    fn manifests(&self) -> Vec<(String, String)> {
        self.manifests.clone()
    }
    fn shadows(&self) -> Vec<crate::inspect::Shadow> {
        self.shadows.clone()
    }
    fn lost_user_dirs(&self) -> Vec<(String, Vec<userdirs::Lost>)> {
        self.lost.clone()
    }
    fn mtime(&self, path: &str) -> Option<u64> {
        self.mtimes.get(path).copied()
    }
    fn passwd_home(&self) -> Option<String> {
        self.pw_home.clone()
    }
    fn realpath(&self, path: &str) -> Option<String> {
        self.links.get(path).cloned()
    }
}

fn has_fix(i: &Item, needle: &str) -> bool {
    i.fix.as_deref().is_some_and(|f| f.contains(needle))
}

// --- user directories

#[test]
fn lost_user_directories_warn_once_for_all_apps() {
    use userdirs::{Lost, Why};
    let mut f = Fake::default();
    assert_eq!(user_dirs(&f).status, Status::Pass);
    let lost = |grant: &str, why| Lost {
        grant: grant.into(),
        why,
    };
    let file = || Why::Unnamed("/home/u/.config/user-dirs.dirs".into());
    let music = lost("xdg-music", Why::Missing("/home/u/Music".into()));
    f.lost = vec![
        ("org.example.A".into(), vec![lost("xdg-download", file())]),
        ("org.example.B".into(), vec![music, lost("xdg-download", file())]),
    ];
    let i = user_dirs(&f);
    assert_eq!(i.status, Status::Warn);
    assert_eq!(
        i.detail,
        "files saved in xdg-download, xdg-music are lost when the app closes (org.example.A, org.example.B): \
         there is no \"/home/u/Music\", and /home/u/.config/user-dirs.dirs does not name xdg-download"
    );
    assert!(has_fix(&i, "create it, then run `xdg-user-dirs-update`"), "{:?}", i);
}

// --- user namespaces

#[test]
fn userns_pass() {
    let i = userns(&Fake::default());
    assert_eq!(i.status, Status::Pass);
}

#[test]
fn userns_max_zero_fails() {
    let mut f = Fake::default().file("/proc/sys/user/max_user_namespaces", "0\n");
    f.userns = Some("unshare(CLONE_NEWUSER) failed".into());
    let i = userns(&f);
    assert_eq!(i.status, Status::Fail);
    assert!(i.detail.contains("max_user_namespaces is 0"), "{:?}", i);
    assert!(has_fix(&i, "security.allowUserNamespaces = true"));
}

#[test]
fn userns_clone_zero_fails() {
    let mut f = Fake::default()
        .file("/proc/sys/user/max_user_namespaces", "63000\n")
        .file("/proc/sys/kernel/unprivileged_userns_clone", "0\n");
    f.userns = Some("unshare(CLONE_NEWUSER) failed".into());
    let i = userns(&f);
    assert_eq!(i.status, Status::Fail);
    assert!(has_fix(&i, "kernel.unprivileged_userns_clone = 1"));
}

#[test]
fn userns_apparmor_warns() {
    // Ubuntu 23.10+: unshare works, mounting in the namespace does not
    let mut f = Fake::default().file("/proc/sys/kernel/apparmor_restrict_unprivileged_userns", "1\n");
    f.userns = Some("the new user namespace may not mount".into());
    let i = userns(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(has_fix(&i, "kernel.apparmor_restrict_unprivileged_userns = 0"));
    assert!(has_fix(&i, "AppArmor profile"));
}

#[test]
fn userns_apparmor_set_but_working_passes() {
    let f = Fake::default().file("/proc/sys/kernel/apparmor_restrict_unprivileged_userns", "1\n");
    assert_eq!(userns(&f).status, Status::Pass);
}

#[test]
fn userns_unknown_cause_fails() {
    let mut f = Fake::default();
    f.userns = Some("unshare(CLONE_NEWUSER) failed".into());
    let i = userns(&f);
    assert_eq!(i.status, Status::Fail);
    assert!(i.detail.contains("unshare"));
}

// --- Landlock

#[test]
fn landlock_abi6_passes() {
    let mut f = Fake::default();
    f.release = "6.12.7".into();
    f.abi = Some(Ok(7));
    assert_eq!(landlock_item(&f).status, Status::Pass);
}

#[test]
fn landlock_not_in_lsm_warns() {
    let mut f = Fake::default().file("/sys/kernel/security/lsm", "capability,yama,apparmor\n");
    f.release = "6.12.7".into();
    f.abi = Some(Err(libc::EOPNOTSUPP));
    let i = landlock_item(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(
        i.detail.contains("not in the LSM list (capability,yama,apparmor)"),
        "{:?}",
        i
    );
    assert!(has_fix(&i, "lsm="));
}

#[test]
fn landlock_old_kernel_warns() {
    let mut f = Fake::default().file("/sys/kernel/security/lsm", "capability,landlock\n");
    f.release = "6.6.30".into();
    f.abi = Some(Ok(4));
    let i = landlock_item(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(i.detail.contains("ABI 4 on Linux 6.6.30"), "{:?}", i);
    assert!(has_fix(&i, "6.12 or later"));
}

#[test]
fn landlock_no_syscalls_warns() {
    let mut f = Fake::default();
    f.release = "6.13.0".into();
    f.abi = Some(Err(libc::ENOSYS));
    let i = landlock_item(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(has_fix(&i, "CONFIG_SECURITY_LANDLOCK"));
}

// --- portal

#[test]
fn portal_states() {
    let mut f = Fake::default();
    assert_eq!(portal(&f).status, Status::Pass);
    f.bus = Some(Ok(NameState::Activatable));
    let i = portal(&f);
    assert_eq!(i.status, Status::Pass);
    assert!(i.detail.contains("first use"));
    f.bus = Some(Ok(NameState::Missing));
    let i = portal(&f);
    assert_eq!(i.status, Status::Fail);
    assert!(has_fix(&i, "xdg.portal.enable"));
    f.bus = Some(Err("no session bus address".into()));
    assert_eq!(portal(&f).status, Status::Fail);
}

const PORTALS: &str = "/run/sw/share/xdg-desktop-portal/portals";
const NO_CHOOSER: &str = "[portal]\nDBusName=x\nInterfaces=org.freedesktop.impl.portal.Secret\nUseIn=gnome\n";

/// A `.portal` file of a backend with a file chooser, for `use_in`.
fn chooser(use_in: &str) -> String {
    format!(
        "[portal]\nDBusName=x\nInterfaces=org.freedesktop.impl.portal.Access;org.freedesktop.impl.portal.FileChooser;\n\
         UseIn={}\n",
        use_in
    )
}

fn portal_host() -> Fake {
    Fake::default()
        .env("HOME", "/home/u")
        .env("XDG_DATA_DIRS", "/run/sw/share")
        .env("XDG_CONFIG_DIRS", "/etc/xdg")
        .env("XDG_CURRENT_DESKTOP", "Sway")
}

#[test]
fn backend_none_installed_fails() {
    let i = portal_backend(&portal_host());
    assert_eq!(i.status, Status::Fail);
}

#[test]
fn backend_from_desktop_config_passes() {
    let f = portal_host()
        .file(&format!("{}/gtk.portal", PORTALS), &chooser(""))
        .file(&format!("{}/wlr.portal", PORTALS), NO_CHOOSER)
        .file(
            "/etc/xdg/xdg-desktop-portal/sway-portals.conf",
            "[preferred]\ndefault=wlr;gtk\n",
        );
    let i = portal_backend(&f);
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert!(i.detail.contains("sway-portals.conf"));
    assert!(i.detail.contains("default=wlr;gtk"));
}

#[test]
fn backend_dir_from_nix_variable() {
    let f = portal_host()
        .env("NIX_XDG_DESKTOP_PORTAL_DIR", "/run/current/portals")
        .file("/run/current/portals/gtk.portal", &chooser("sway"));
    let i = portal_backend(&f);
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert!(i.detail.contains("UseIn"));
}

#[test]
fn backend_default_not_installed_warns() {
    let f = portal_host()
        .file(&format!("{}/gtk.portal", PORTALS), &chooser(""))
        .file(
            "/home/u/.config/xdg-desktop-portal/portals.conf",
            "[preferred]\ndefault=kde\n",
        );
    let i = portal_backend(&f);
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(has_fix(&i, "xdg.portal.config.common.default = [ \"gtk\" ]"));
}

#[test]
fn backend_without_config_or_usein_warns() {
    let f = portal_host().file(&format!("{}/gtk.portal", PORTALS), &chooser("gnome"));
    let i = portal_backend(&f);
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(i.detail.contains("sway"));
}

#[test]
fn backend_config_without_default_passes() {
    let f = portal_host()
        .file(&format!("{}/gtk.portal", PORTALS), &chooser(""))
        .file(
            "/etc/xdg/xdg-desktop-portal/portals.conf",
            "[preferred]\norg.freedesktop.impl.portal.Background=gtk\n",
        );
    assert_eq!(portal_backend(&f).status, Status::Pass);
}

#[test]
fn backend_config_directory_order_first() {
    // xdg-desktop-portal takes each directory in turn (user config first)
    // and tries <desktop>-portals.conf, then portals.conf, in it: the
    // user's portals.conf wins over sway-portals.conf in /etc/xdg
    let f = portal_host()
        .file(&format!("{}/gtk.portal", PORTALS), &chooser(""))
        .file(
            "/home/u/.config/xdg-desktop-portal/portals.conf",
            "[preferred]\ndefault=kde\n",
        )
        .file(
            "/etc/xdg/xdg-desktop-portal/sway-portals.conf",
            "[preferred]\ndefault=gtk\n",
        );
    let i = portal_backend(&f);
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(
        i.detail.contains("/home/u/.config/xdg-desktop-portal/portals.conf"),
        "{:?}",
        i
    );

    // within one directory the desktop file comes first
    let f = portal_host()
        .file(&format!("{}/gtk.portal", PORTALS), &chooser(""))
        .file("/etc/xdg/xdg-desktop-portal/portals.conf", "[preferred]\ndefault=kde\n")
        .file(
            "/etc/xdg/xdg-desktop-portal/sway-portals.conf",
            "[preferred]\ndefault=gtk\n",
        );
    assert_eq!(portal_backend(&f).status, Status::Pass);
}

/// The advice names a backend with a file chooser, and a default without
/// one does not pass.
#[test]
fn backend_without_a_file_chooser_is_no_default() {
    let conf = "/home/u/.config/xdg-desktop-portal/portals.conf";
    let f = || {
        portal_host()
            .file(&format!("{}/a-secrets.portal", PORTALS), NO_CHOOSER)
            .file(&format!("{}/gtk.portal", PORTALS), &chooser("gnome"))
    };
    let hosts = [
        f(),
        f().file(conf, "[preferred]\ndefault=wlr\n"),
        f().file(conf, "[preferred]\ndefault=a-secrets\n"),
        f().file(
            conf,
            "[preferred]\ndefault=wlr\norg.freedesktop.impl.portal.FileChooser=a-secrets\n",
        ),
    ];
    for h in hosts {
        let i = portal_backend(&h);
        assert_eq!(i.status, Status::Warn, "{:?}", i);
        assert!(has_fix(&i, "xdg.portal.config.common.default = [ \"gtk\" ]"), "{:?}", i);
        assert!(has_fix(&i, "default=gtk"), "{:?}", i);
    }
    for ok in [
        "[preferred]\ndefault=gtk\n",
        "[preferred]\ndefault=a-secrets;gtk\n",
        "[preferred]\ndefault=*\n",
        "[preferred]\ndefault=a-secrets\norg.freedesktop.impl.portal.FileChooser=gtk\n",
    ] {
        let i = portal_backend(&f().file(conf, ok));
        assert_eq!(i.status, Status::Pass, "{}: {:?}", ok, i);
    }
    // UseIn= of a backend without one, and no backend that has one
    let f = portal_host()
        .env("XDG_CURRENT_DESKTOP", "GNOME")
        .file(&format!("{}/a-secrets.portal", PORTALS), NO_CHOOSER);
    let i = portal_backend(&f);
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(has_fix(&i, "xdg.portal.extraPortals"), "{:?}", i);
}

/// Where neither the line for the interface nor the default has a file
/// chooser, xdg-desktop-portal goes on with UseIn=, then the gtk backend. Only
/// `none` stops it.
#[test]
fn backend_the_portal_falls_back_to_is_no_warning() {
    let conf = "/home/u/.config/xdg-desktop-portal/portals.conf";
    let last = chooser("").replace("DBusName=x", "DBusName=org.freedesktop.impl.portal.desktop.gtk");
    let in_use = NO_CHOOSER.replace("gnome", "sway");
    let host = |gtk: &str| {
        portal_host()
            .file(&format!("{}/wlr.portal", PORTALS), &in_use)
            .file(&format!("{}/gtk.portal", PORTALS), gtk)
    };
    for gtk in [last.as_str(), &chooser("sway")] {
        for c in [
            None,
            Some("[preferred]\ndefault=wlr\n"),
            Some("[preferred]\ndefault=wlr\norg.freedesktop.impl.portal.FileChooser=gone\n"),
        ] {
            let h = host(gtk);
            let i = portal_backend(&match c {
                Some(c) => h.file(conf, c),
                None => h,
            });
            assert_eq!(i.status, Status::Pass, "{:?}: {:?}", c, i);
        }
        for c in [
            "[preferred]\ndefault=none\norg.freedesktop.impl.portal.FileChooser=gone\n",
            "[preferred]\ndefault=wlr\norg.freedesktop.impl.portal.FileChooser=none\n",
        ] {
            let i = portal_backend(&host(gtk).file(conf, c));
            assert_eq!(i.status, Status::Warn, "{}: {:?}", c, i);
        }
    }
    // the default has one, whatever the line for the interface names
    let i = portal_backend(&host(&chooser("")).file(
        conf,
        "[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.FileChooser=gone\n",
    ));
    assert_eq!(i.status, Status::Pass, "{:?}", i);
}

/// `none` is a value of portals.conf(5): the interface is off.
#[test]
fn backend_none_turns_interfaces_off() {
    let conf = "/home/u/.config/xdg-desktop-portal/portals.conf";
    let f = |c: &str| {
        portal_backend(
            &portal_host()
                .file(&format!("{}/gtk.portal", PORTALS), &chooser(""))
                .file(conf, c),
        )
    };
    let i = f("[preferred]\ndefault=none\norg.freedesktop.impl.portal.FileChooser=gtk\n");
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert!(i.detail.contains("default=none"), "{:?}", i);
    let i = f("[preferred]\ndefault=none\n");
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(i.detail.contains("turns the portals off"), "{:?}", i);
    for c in [
        "[preferred]\ndefault=none\norg.freedesktop.impl.portal.Access=gtk\n",
        "[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.FileChooser=none\n",
    ] {
        let i = f(c);
        assert_eq!(i.status, Status::Warn, "{}: {:?}", c, i);
        assert!(i.detail.contains("no file chooser"), "{}: {:?}", c, i);
        assert!(!i.detail.contains("not installed"), "{}: {:?}", c, i);
    }
}

// --- Wayland

fn wl_host() -> Fake {
    Fake::default()
        .env("XDG_RUNTIME_DIR", "/run/user/1000")
        .env("WAYLAND_DISPLAY", "wayland-1")
        .socket("/run/user/1000/wayland-1")
}

#[test]
fn wayland_skips_without_session() {
    assert_eq!(wayland_item(&Fake::default()).status, Status::Skip);
    let f = Fake::default()
        .env("XDG_RUNTIME_DIR", "/r")
        .env("WAYLAND_DISPLAY", "wayland-0");
    assert_eq!(wayland_item(&f).status, Status::Skip);
}

#[test]
fn wayland_security_context_passes() {
    let mut f = wl_host();
    f.globals = Some(Ok(vec![
        "wl_compositor".into(),
        "wp_security_context_manager_v1".into(),
    ]));
    assert_eq!(wayland_item(&f).status, Status::Pass);
}

#[test]
fn wayland_without_security_context_warns_with_privileged_globals() {
    let mut f = wl_host();
    f.globals = Some(Ok(vec!["wl_compositor".into(), "zwlr_screencopy_manager_v1".into()]));
    let i = wayland_item(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(i.detail.contains("zwlr_screencopy_manager_v1"), "{:?}", i);
    let mut f = wl_host();
    f.globals = Some(Ok(vec!["wl_compositor".into()]));
    let i = wayland_item(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(i.detail.contains("no privileged global"));
}

#[test]
fn wayland_absolute_display() {
    let mut f = Fake::default()
        .env("XDG_RUNTIME_DIR", "/r")
        .env("WAYLAND_DISPLAY", "/tmp/wl")
        .socket("/tmp/wl");
    f.globals = Some(Ok(vec!["wp_security_context_manager_v1".into()]));
    assert_eq!(wayland_item(&f).status, Status::Pass);
}

// --- sound sockets

#[test]
fn sound_sockets() {
    let f = Fake::default()
        .env("XDG_RUNTIME_DIR", "/run/user/1000")
        .socket("/run/user/1000/pipewire-0")
        .socket("/run/user/1000/pulse/native");
    let v = sockets(&f);
    assert_eq!(
        v.iter().map(|i| i.status).collect::<Vec<_>>(),
        [Status::Pass, Status::Pass]
    );

    let f = Fake::default().env("XDG_RUNTIME_DIR", "/run/user/1000");
    let v = sockets(&f);
    assert_eq!(v[0].status, Status::Warn);
    assert!(has_fix(&v[0], "services.pipewire.enable"));
    assert_eq!(v[1].status, Status::Warn);
    assert!(has_fix(&v[1], "services.pipewire.pulse.enable"));

    let f = Fake::default()
        .env("XDG_RUNTIME_DIR", "/r")
        .env("PULSE_SERVER", "unix:/tmp/pulse.sock")
        .socket("/tmp/pulse.sock");
    assert_eq!(sockets(&f)[1].status, Status::Pass);
    let f = Fake::default()
        .env("XDG_RUNTIME_DIR", "/r")
        .env("PULSE_SERVER", "tcp:host:4713");
    assert_eq!(sockets(&f)[1].status, Status::Warn);

    let v = sockets(&Fake::default());
    assert!(v.iter().all(|i| i.status == Status::Warn));
}

// --- X server on TCP

const TCP_HEADER: &str =
    "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

#[test]
fn x11_tcp_none_passes() {
    let f = Fake::default().file(
        "/proc/net/tcp",
        &format!("{}   0: 0100007F:0277 00000000:0000 0A 0 0 0 0 0 0\n", TCP_HEADER),
    );
    assert_eq!(x11_tcp(&f).status, Status::Pass);
    assert_eq!(x11_tcp(&Fake::default()).status, Status::Skip);
}

#[test]
fn x11_tcp_listener_with_socket_warns() {
    // 0.0.0.0:6000 listening, display :0 has a local socket
    let f = Fake::default()
        .file(
            "/proc/net/tcp",
            &format!("{}   0: 00000000:1770 00000000:0000 0A 0 0 0 0 0 0\n", TCP_HEADER),
        )
        .socket("/tmp/.X11-unix/X0");
    let i = x11_tcp(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(i.detail.starts_with("an X server listens on 0.0.0.0:6000"), "{:?}", i);
    assert!(has_fix(&i, "-listen tcp"));
}

#[test]
fn x11_tcp_port_only_is_softer() {
    let f = Fake::default().file(
        "/proc/net/tcp",
        &format!("{}   0: 0100007F:1776 00000000:0000 0A 0 0 0 0 0 0\n", TCP_HEADER),
    );
    let i = x11_tcp(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(i.detail.contains("If it is an X server"), "{:?}", i);
}

// --- database

const DAY: u64 = 86400;

#[test]
fn date_parsing() {
    assert_eq!(date_days("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(date_days("2000-03-01"), Some(11017));
    assert_eq!(date_days("2026-12-14T07:41:51Z"), Some(20801));
    assert_eq!(date_days("2026-13-01"), None);
    assert_eq!(date_days("garbage"), None);
}

fn manifest(gen: Option<&str>) -> String {
    serde_json::json!({"kind": "flatnix-permissions", "dbGenerated": gen, "apps": {}}).to_string()
}

#[test]
fn database_age() {
    let mut f = Fake::default();
    assert_eq!(database(&f).status, Status::Skip);

    f.now = 20801 * DAY + 10 * DAY;
    f.manifests = vec![(
        "/etc/flatnix/permissions.json".into(),
        manifest(Some("2026-12-14T07:41:51Z")),
    )];
    let i = database(&f);
    assert_eq!(i.status, Status::Pass);
    assert!(i.detail.contains("generated 2026-12-14 (10 days ago"), "{:?}", i);

    f.now = 20801 * DAY + 200 * DAY;
    let i = database(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(i.detail.contains("200 days ago"));
    assert!(has_fix(&i, "nix flake update"));
}

#[test]
fn database_without_generation_date_skips() {
    // a custom database without meta.generated: rebuilding does not
    // change that, so there is nothing to fix
    let mut f = Fake::default();
    f.now = 20801 * DAY;
    f.manifests = vec![("/etc/flatnix/permissions.json".into(), manifest(None))];
    let i = database(&f);
    assert_eq!(i.status, Status::Skip, "{:?}", i);
    assert!(i.detail.contains("no generation date"), "{:?}", i);
    assert!(i.fix.is_none());

    // a dated one next to it is still checked
    f.manifests.push((
        "/hm/flatnix-permissions.json".into(),
        manifest(Some("2026-01-01T00:00:00Z")),
    ));
    assert_eq!(database(&f).status, Status::Warn);
}

fn age_report(max: serde_json::Value) -> Vec<(String, String)> {
    vec![(
        "/etc/flatnix/report.json".into(),
        serde_json::json!({"database": {"generated": "2026-01-01T00:00:00Z",
            "age": {"days": 1, "maxDays": max, "stale": false}}})
        .to_string(),
    )]
}

#[test]
fn database_limit_from_configuration() {
    // security.flatnix.databaseMaxAgeDays, as the report carries it
    let mut f = Fake::default();
    f.manifests = vec![(
        "/etc/flatnix/permissions.json".into(),
        manifest(Some("2026-12-14T00:00:00Z")),
    )];
    f.now = 20801 * DAY + 200 * DAY;
    f.reports = age_report(serde_json::json!(365));
    let i = database(&f);
    assert_eq!(i.status, Status::Pass, "{:?}", i);

    f.now = 20801 * DAY + 60 * DAY;
    f.reports = age_report(serde_json::json!(30));
    let i = database(&f);
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(i.detail.contains("more than 30"), "{:?}", i);

    f.now = 20801 * DAY + 2000 * DAY;
    f.reports = age_report(serde_json::Value::Null);
    let i = database(&f);
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert!(i.detail.contains("databaseMaxAgeDays = null"), "{:?}", i);
}

#[test]
fn database_oldest_generation_counts() {
    let mut f = Fake::default();
    f.now = 20801 * DAY;
    f.manifests = vec![
        (
            "/etc/flatnix/permissions.json".into(),
            manifest(Some("2026-12-14T00:00:00Z")),
        ),
        (
            "/hm/flatnix-permissions.json".into(),
            manifest(Some("2026-01-01T00:00:00Z")),
        ),
    ];
    let i = database(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(i.detail.contains("/hm/flatnix-permissions.json"), "{:?}", i);
}

#[test]
fn database_from_report_without_manifest() {
    let mut f = Fake::default();
    f.now = 20801 * DAY;
    f.reports = vec![(
        "/etc/flatnix/report.json".into(),
        serde_json::json!({"database": {"generated": "2026-12-01T00:00:00Z", "age": null}}).to_string(),
    )];
    assert_eq!(database(&f).status, Status::Pass);
}

// --- Spawn

fn spawn_report(available: bool, status: &str, yielded: Option<bool>) -> Vec<(String, String)> {
    let mut s = serde_json::json!({"available": available, "status": status, "defaultAccess": "none"});
    if let Some(y) = yielded {
        s["yielded"] = serde_json::json!(y);
    }
    vec![(
        "/etc/flatnix/report.json".into(),
        serde_json::json!({ "spawn": s }).to_string(),
    )]
}

#[test]
fn spawn_states() {
    let mut f = Fake::default();
    assert_eq!(spawn(&f).status, Status::Skip);
    f.reports = spawn_report(true, "on (flatnix-flatpak-portal.service)", Some(false));
    assert_eq!(spawn(&f).status, Status::Pass);
    f.reports = spawn_report(false, "off (Flatpak enabled, see warning)", Some(true));
    let i = spawn(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(has_fix(&i, "interceptFlatpakPortal = true"));
    f.reports = spawn_report(false, "off (security.flatnix.spawn.enable = false)", Some(false));
    assert_eq!(spawn(&f).status, Status::Pass);
}

/// The warning follows the report's structured `spawn.yielded` field
/// (modules/nixos.nix), not the wording of the status line: a reworded
/// status still warns, and a status that happens to contain the old text
/// without the field does not.
#[test]
fn spawn_yielded_is_read_from_the_field() {
    let mut f = Fake::default();
    f.reports = spawn_report(false, "off (given way to the system Flatpak)", Some(true));
    assert_eq!(spawn(&f).status, Status::Warn);
    f.reports = spawn_report(false, "off (Flatpak enabled, see warning)", Some(false));
    assert_eq!(spawn(&f).status, Status::Pass);
    // a report without the field (written before it existed) is not guessed at
    f.reports = spawn_report(false, "off (Flatpak enabled, see warning)", None);
    assert_eq!(spawn(&f).status, Status::Pass);
    // Spawn on never warns, whatever the field says
    f.reports = spawn_report(true, "on", Some(true));
    assert_eq!(spawn(&f).status, Status::Pass);
}

// --- desktop components

#[test]
fn desktop_components_states() {
    let mut f = Fake::default();
    assert_eq!(desktop_components(&f).status, Status::Skip);
    f.reports = vec![(
        "/nix/store/x-report/report.json".into(),
        serde_json::json!({ "sandboxedComponents": [], "unsandboxedComponents": [] }).to_string(),
    )];
    assert_eq!(desktop_components(&f).status, Status::Pass);
    // the default: sandboxed, named with the exclude entry that exempts it;
    // a Home Manager section's are found too, each once
    let bar = serde_json::json!({ "owner": "fake-bar-1.0", "pname": "fake-bar", "evidence": ["x"] });
    let osd = serde_json::json!({ "owner": "osd-2", "pname": "osd", "evidence": ["y"] });
    f.reports = vec![(
        "/nix/store/x-report/report.json".into(),
        serde_json::json!({
            "sandboxedComponents": [bar],
            "unsandboxedComponents": [],
            "sections": [{ "label": "Home Manager user a", "report": { "sandboxedComponents": [bar, osd] } }],
        })
        .to_string(),
    )];
    let i = desktop_components(&f);
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(i.detail.ends_with("fake-bar-1.0, osd-2"), "{:?}", i);
    assert!(has_fix(&i, r#"exclude = [ "fake-bar" "osd" ]"#), "{:?}", i);
    // desktopComponents = "unsandboxed": the escape is named
    f.reports = vec![(
        "/nix/store/x-report/report.json".into(),
        serde_json::json!({ "sandboxedComponents": [], "unsandboxedComponents": [bar] }).to_string(),
    )];
    let i = desktop_components(&f);
    assert_eq!(i.status, Status::Warn);
    assert!(
        i.detail.contains("UNSANDBOXED") && i.detail.ends_with("fake-bar-1.0"),
        "{:?}",
        i
    );
    assert!(has_fix(&i, "security.flatnix.exclude"));
}

// --- onlyListedApps

#[test]
fn only_listed_apps() {
    let bar = |name: &str| serde_json::json!([{ "owner": format!("{}-1", name), "pname": name, "evidence": ["x"] }]);
    // the system's report and a Home Manager user's, each with a component
    let host = |key: &str, system: Option<u64>, user: Option<u64>| {
        let report = |mode: Option<u64>, name: &str| {
            let mode = mode.map(|n| serde_json::json!({ "leftAlone": n }));
            serde_json::json!({ "onlyListedApps": mode, key: bar(name) })
        };
        let mut v = report(system, "bar");
        v["sections"] = serde_json::json!([{ "label": "Home Manager user a", "report": report(user, "osd") }]);
        let mut f = Fake::default();
        f.reports = vec![("/etc/flatnix/report.json".into(), v.to_string())];
        f
    };
    for (system, user, left, exclude) in [
        // the default has no line
        (None, None, None, r#"exclude = [ "bar" "osd" ]"#),
        (Some(400), None, Some("400"), r#"exclude = [ "osd" ]"#),
        (None, Some(12), Some("12"), r#"exclude = [ "bar" ]"#),
        (Some(400), Some(12), Some("412"), ""),
    ] {
        // the user chose the mode: no warning
        let f = host("sandboxedComponents", system, user);
        let line = run(&f).into_iter().find(|i| i.name == "listed apps");
        assert_eq!(line.is_some(), left.is_some());
        if let (Some(i), Some(n)) = (line, left) {
            assert_eq!((i.status, i.fix.as_ref()), (Status::Pass, None), "{:?}", i);
            assert!(
                i.detail.contains("onlyListedApps") && i.detail.ends_with(&format!(" {}", n)),
                "{:?}",
                i
            );
        }
        // evaluation warns about a listed app that `exclude` names
        let all = exclude.is_empty();
        let i = desktop_components(&f);
        assert!(has_fix(&i, exclude) && has_fix(&i, "off the list") == all, "{:?}", i);
        let i = desktop_components(&host("unsandboxedComponents", system, user));
        assert!(
            has_fix(&i, "flatnix.exclude") != all && has_fix(&i, "off the list") == all,
            "{:?}",
            i
        );
    }
}

// --- flatnix check

#[test]
fn shadows_fail() {
    let mut f = Fake::default();
    assert_eq!(shadows(&f).status, Status::Pass);
    let shadow = |kind, first: &str| crate::inspect::Shadow {
        kind,
        name: "a".into(),
        first: first.into(),
        sandboxed: "/s/a".into(),
    };
    let installed = shadow(Kind::Program, "/home/u/.nix-profile/bin/app");
    let own = shadow(Kind::DesktopEntry, "/home/u/.local/share/applications/a.desktop");
    f = f.env("HOME", "/home/u");
    f.shadows = vec![installed.clone(), shadow(Kind::DesktopEntry, "/x/a.desktop")];
    let i = shadows(&f);
    assert_eq!(i.status, Status::Fail);
    assert!(
        i.detail.starts_with("program a: /home/u/.nix-profile/bin/app "),
        "{:?}",
        i
    );
    assert!(i.detail.ends_with("(and 1 more)"), "{:?}", i);
    assert!(has_fix(&i, "flatnix check") && has_fix(&i, "nix profile remove"));
    // a file in the user's own data directory comes from no install
    f.shadows = vec![own.clone()];
    let i = shadows(&f);
    assert_eq!(i.status, Status::Fail);
    assert!(has_fix(&i, &own.first), "{:?}", i);
    assert!(!has_fix(&i, "nix profile remove"), "{:?}", i);
    f.shadows = vec![installed, own.clone()];
    let i = shadows(&f);
    assert!(has_fix(&i, &own.first) && has_fix(&i, "nix profile remove"), "{:?}", i);
}

// --- the whole run

#[test]
fn run_and_format() {
    let mut f = wl_host()
        .socket("/run/user/1000/pipewire-0")
        .socket("/run/user/1000/pulse/native")
        .env("XDG_CURRENT_DESKTOP", "sway")
        .env("XDG_DATA_DIRS", "/run/sw/share")
        .file(&format!("{}/wlr.portal", PORTALS), &chooser("sway"))
        .file("/proc/net/tcp", TCP_HEADER);
    f.release = "6.12.1".into();
    f.globals = Some(Ok(vec!["wp_security_context_manager_v1".into()]));
    let items = run(&f);
    assert!(!failed(&items));
    let names: Vec<&str> = items.iter().map(|i| i.name).collect();
    assert_eq!(
        names,
        [
            "user namespaces",
            "Landlock",
            "Linux security modules",
            "xdg-desktop-portal",
            "portal backend",
            "Wayland security context",
            "PipeWire socket",
            "PulseAudio socket",
            "X server on TCP",
            "Flathub database",
            "Spawn portal",
            "desktop components",
            "unsandboxed copies",
            "runtime override files",
            "user directories"
        ]
    );
    let out = format(&items);
    assert!(out.starts_with("PASS  user namespaces: "), "{}", out);
    assert!(out.ends_with("10 passed, 0 warnings, 0 failed, 5 skipped\n"), "{}", out);

    f.userns = Some("unshare(CLONE_NEWUSER) failed".into());
    let items = run(&f);
    assert!(failed(&items));
    let out = format(&items);
    assert!(out.contains("FAIL  user namespaces: "), "{}", out);
    assert!(out.contains("\n      fix: "), "{}", out);
}

// --- SELinux and AppArmor

const ENFORCE: &str = "/sys/fs/selinux/enforce";
const LSMS: &str = "/sys/kernel/security/lsm";
const ATTR: &str = "/proc/self/attr/current";
const STAFF: &str = "staff_u:staff_r:staff_t:s0-s0:c0.c1023\0";
const UNCONFINED: &str = "unconfined_u:unconfined_r:unconfined_t:s0-s0:c0.c1023\0";

fn selinux_host(enforce: &str, context: &str) -> Fake {
    Fake::default()
        .file(LSMS, "lockdown,capability,landlock,yama,selinux,bpf")
        .file(ENFORCE, enforce)
        .file(ATTR, context)
}

#[test]
fn lsm_enforcing_unconfined_passes() {
    let i = lsm_item(&selinux_host("1", UNCONFINED));
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert_eq!(
        i.detail,
        "SELinux enforcing, this login runs in unconfined_u:unconfined_r:unconfined_t:s0-s0:c0.c1023 \
         (LSMs: lockdown,capability,landlock,yama,selinux,bpf)"
    );
    assert_eq!(i.fix, None);
}

#[test]
fn lsm_enforcing_confined_warns() {
    for (ctx, ty) in [(STAFF, "staff_t"), ("user_u:user_r:user_t:s0\n", "user_t")] {
        let i = lsm_item(&selinux_host("1\n", ctx));
        assert_eq!(i.status, Status::Warn, "{:?}", i);
        assert!(
            i.detail.starts_with("SELinux enforcing, this login runs in "),
            "{:?}",
            i
        );
        assert!(i.detail.contains(&format!("{} is a confined domain", ty)), "{:?}", i);
        assert!(
            i.detail.contains("user namespace") && i.detail.contains("/proc/sys/user"),
            "{:?}",
            i
        );
        assert!(has_fix(&i, "sudo ausearch -m avc -c bwrap"), "{:?}", i);
        assert!(has_fix(&i, "selinux-why"));
        assert!(has_fix(&i, SELINUX_DOCS));
        // the context without its NUL
        assert!(!i.detail.contains('\0'), "{:?}", i);
    }
}

#[test]
fn lsm_permissive_confined_passes() {
    let i = lsm_item(&selinux_host("0", STAFF));
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert!(
        i.detail.starts_with("SELinux permissive, this login runs in staff_u:"),
        "{:?}",
        i
    );
}

#[test]
fn lsm_selinux_split_attr_is_preferred() {
    // several LSMs with contexts: attr/current is another LSM's
    let f = selinux_host("1", "unconfined\n").file("/proc/self/attr/selinux/current", STAFF);
    assert_eq!(lsm_item(&f).status, Status::Warn);
    // only the other LSM's label: no SELinux context known, no warning
    let f = selinux_host("1", "unconfined\n");
    let i = lsm_item(&f);
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert!(i.detail.starts_with("SELinux enforcing ("), "{:?}", i);
}

#[test]
fn lsm_selinux_disabled_or_absent() {
    // disabled: not in the LSM list, no selinuxfs
    let f = Fake::default().file(LSMS, "lockdown,capability,landlock,yama,bpf\n");
    let i = lsm_item(&f);
    assert_eq!(i.status, Status::Pass);
    assert_eq!(
        i.detail,
        "SELinux not active (LSMs: lockdown,capability,landlock,yama,bpf)"
    );
    // in the list, selinuxfs not mounted
    let f = Fake::default().file(LSMS, "capability,selinux");
    let i = lsm_item(&f);
    assert_eq!(i.status, Status::Pass);
    assert!(i.detail.contains("its mode cannot be read"), "{:?}", i);
    // nothing readable at all (no securityfs, a container): skipped
    let i = lsm_item(&Fake::default());
    assert_eq!(i.status, Status::Skip, "{:?}", i);
    // selinuxfs without securityfs
    let f = Fake::default().file(ENFORCE, "1").file(ATTR, STAFF);
    assert_eq!(lsm_item(&f).status, Status::Warn);
}

#[test]
fn lsm_apparmor() {
    let f = Fake::default()
        .file(LSMS, "lockdown,capability,landlock,yama,apparmor")
        .file(ATTR, "unconfined\n")
        .file("/proc/self/attr/apparmor/current", "unconfined\n");
    let i = lsm_item(&f);
    assert_eq!(i.status, Status::Pass);
    assert_eq!(
        i.detail,
        "SELinux not active. AppArmor active (LSMs: lockdown,capability,landlock,yama,apparmor)"
    );
    let f = f.file("/proc/self/attr/apparmor/current", "/usr/bin/foo (enforce)\n");
    assert!(lsm_item(&f)
        .detail
        .contains("AppArmor active, this login is confined by /usr/bin/foo (enforce)"));
    // no securityfs: the module parameter
    let f = Fake::default().file("/sys/module/apparmor/parameters/enabled", "N\n");
    let i = lsm_item(&f);
    assert_eq!((i.status, i.detail.as_str()), (Status::Pass, "SELinux not found"));
    let f = Fake::default().file("/sys/module/apparmor/parameters/enabled", "Y\n");
    assert_eq!(lsm_item(&f).detail, "SELinux not found. AppArmor active");
}

#[test]
fn selinux_contexts_and_types() {
    assert_eq!(selinux_type(STAFF), Some("staff_t"));
    assert_eq!(selinux_type("system_u:system_r:kernel_t"), Some("kernel_t"));
    assert_eq!(selinux_type("unconfined"), None);
    assert_eq!(selinux_type("/usr/bin/foo (enforce)"), None);
    assert_eq!(selinux_type("kernel"), None);
    assert_eq!(selinux_type("a::b"), None);
    assert!(is_confined_type("staff_t") && is_confined_type("user_t") && is_confined_type("sysadm_t"));
    assert!(!is_confined_type("unconfined_t") && !is_confined_type("unconfined_service_t"));
    assert_eq!(selinux_mode(Some("1\n")), Some(SelinuxMode::Enforcing));
    assert_eq!(selinux_mode(Some("0")), Some(SelinuxMode::Permissive));
    assert_eq!(selinux_mode(Some("")), None);
    assert_eq!(selinux_mode(None), None);
}

// --- runtime override files in the old place

const NEW_OV: &str = "/home/u/.local/share/flatnix/overrides";

fn ov_host() -> Fake {
    let mut f = Fake::default().env("HOME", "/home/u");
    f.pw_home = Some("/home/u".into());
    f
}

#[test]
fn old_overrides_default_location_passes() {
    // no $XDG_DATA_HOME: the directory read, whatever is in it
    let f = ov_host().file(&format!("{}/global", NEW_OV), "[Context]\n");
    let i = old_overrides(&f);
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert!(
        i.detail.contains("is the user override directory flatnix reads"),
        "{:?}",
        i
    );
    // $XDG_DATA_HOME naming it through a link
    let mut f = ov_host().env("XDG_DATA_HOME", "/data/u");
    f.links.insert("/data/u/flatnix/overrides".into(), NEW_OV.into());
    f.links.insert(NEW_OV.into(), NEW_OV.into());
    assert_eq!(old_overrides(&f).status, Status::Pass);
}

#[test]
fn old_overrides_custom_data_home_lists_ignored_files() {
    let f = ov_host()
        .env("XDG_DATA_HOME", "/data/u")
        .file("/data/u/flatnix/overrides/global", "[Context]\nfilesystems=!home\n")
        .file("/data/u/flatnix/overrides/org.example.App", "[Context]\n")
        // neither global nor an app ID: not an override file
        .file("/data/u/flatnix/overrides/notes.txt", "x");
    let i = old_overrides(&f);
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(
        i.detail
            .starts_with("ignored: /data/u/flatnix/overrides/global, /data/u/flatnix/overrides/org.example.App. "),
        "{:?}",
        i
    );
    assert!(!i.detail.contains("notes.txt"), "{:?}", i);
    assert!(i.detail.contains(&format!("only from {}", NEW_OV)), "{:?}", i);
    assert!(has_fix(&i, &format!("then move it to {}", NEW_OV)), "{:?}", i);
    assert!(has_fix(&i, "security.flatnix.runtimeOverrides = true"));
    // the same directory empty: nothing ignored
    let f = ov_host().env("XDG_DATA_HOME", "/data/u");
    let i = old_overrides(&f);
    assert_eq!(i.status, Status::Pass, "{:?}", i);
    assert!(i.detail.starts_with("none in /data/u/flatnix/overrides"), "{:?}", i);
}

#[test]
fn old_overrides_home_differs_from_passwd() {
    // $HOME elsewhere, no $XDG_DATA_HOME: $HOME/.local/share is not read
    let mut f = Fake::default()
        .env("HOME", "/tmp/h")
        .file("/tmp/h/.local/share/flatnix/overrides/org.example.App", "x");
    f.pw_home = Some("/home/u".into());
    assert_eq!(old_overrides(&f).status, Status::Warn);
    // no passwd entry: only /etc is read
    f.pw_home = None;
    let i = old_overrides(&f);
    assert_eq!(i.status, Status::Warn, "{:?}", i);
    assert!(i.detail.contains("only from /etc/flatnix/overrides here"), "{:?}", i);
    assert!(has_fix(&i, "home directory in the user database"), "{:?}", i);
    // no home at all
    assert_eq!(old_overrides(&Fake::default()).status, Status::Skip);
}

// --- recent failed starts (advice.rs logs)

const LF: &str = "/run/user/1000/.flatnix/last-failure";

fn failure_log(app: &str, advice: bool) -> String {
    let mut s = format!(
        "flatnix-run 0.1.0: failed start of {}\nend: the app exited with status 127 0.2 s after the start\ncommand: /nix/store/x/bin/app\n",
        app
    );
    if advice {
        s.push_str("likely cause: the program was not found\ntry: apps.app.fhs = true (docs/apps.md)\n");
    }
    s.push_str("--- launcher messages (the app's own output is not included) ---\nflatnix-run: debug: x\n");
    s
}

#[test]
fn failed_starts_are_listed_newest_first_with_their_advice() {
    let mut f = Fake::default()
        .env("XDG_RUNTIME_DIR", "/run/user/1000")
        .file(
            &format!("{}/org.example.Old.log", LF),
            &failure_log("org.example.Old", false),
        )
        .file(
            &format!("{}/org.example.New.log", LF),
            &failure_log("org.example.New", true),
        )
        // not a log: a temporary file of write_log, another name
        .file(&format!("{}/.org.example.X.1.tmp", LF), "partial")
        .file(&format!("{}/notes.txt", LF), "x");
    f.now = 100_000;
    f.mtimes
        .insert(format!("{}/org.example.Old.log", LF), 100_000 - 3 * 3600);
    f.mtimes.insert(format!("{}/org.example.New.log", LF), 100_000 - 120);
    let v = failed_starts(&f);
    assert_eq!(
        v.iter().map(|s| s.app_id.as_str()).collect::<Vec<_>>(),
        ["org.example.New", "org.example.Old"]
    );
    let out = format_failed_starts(&v);
    assert!(out.starts_with("\nRecent failed starts"), "{}", out);
    assert!(
        out.contains("  org.example.New, 2 min ago: try apps.app.fhs = true (docs/apps.md)\n"),
        "{}",
        out
    );
    assert!(
        out.contains(
            "  org.example.Old, 3 h ago: the app exited with status 127 0.2 s after the start. No likely cause known\n"
        ),
        "{}",
        out
    );
    assert!(
        out.contains(&format!("      log: {}/org.example.New.log\n", LF)),
        "{}",
        out
    );
    // the launcher's messages are in the log, not here
    assert!(!out.contains("debug"), "{}", out);
}

#[test]
fn no_failed_starts_prints_nothing() {
    let f = Fake::default().env("XDG_RUNTIME_DIR", "/run/user/1000");
    assert!(failed_starts(&f).is_empty());
    assert_eq!(format_failed_starts(&[]), "");
    // no runtime directory: nothing to read, no error
    assert!(failed_starts(&Fake::default()).is_empty());
}

#[test]
fn a_log_that_is_not_one_is_skipped() {
    let f = Fake::default()
        .env("XDG_RUNTIME_DIR", "/run/user/1000")
        .file(&format!("{}/org.example.App.log", LF), "garbage\n");
    assert!(failed_starts(&f).is_empty());
}
