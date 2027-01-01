// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Port of Flatpak's common/flatpak-run-dbus.c: xdg-dbus-proxy argument
//! construction (session, system, a11y buses with Flatpak's default rules)
//! and starting the proxy inside its own bwrap that carries the app's
//! /.flatpak-info (architecture.md I2).
//   Copyright © 2014-2019 Red Hat, Inc

use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

use super::bwrap::{Bwrap, FdSource};
use crate::context::{Context, Policy, SOCKET_SESSION_BUS, SOCKET_SYSTEM_BUS};
use crate::util::{self, Error, Result};

#[cfg(test)]
#[path = "proxy_bus_tests.rs"]
mod bus_tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Session,
    System,
    A11y,
}

/// [+] What the session-bus proxy lets an app reach on the portals
/// (architecture.md 6.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PortalAccess {
    /// `options.dynamicLauncher`: the DynamicLauncher portal.
    pub dynamic_launcher: bool,
    /// `options.spawn` is `sandbox` or `all`: Spawn and SpawnSignal of the
    /// Flatpak portal (docs/spawn.md 5.1). With `none` flatnix-spawn would
    /// refuse every request, so the proxy refuses it before flatpak-portal
    /// and flatnix-spawn parse it.
    pub spawn: bool,
}

impl PortalAccess {
    /// The profile's `options.dynamicLauncher`, and Spawn access from the
    /// same `options.spawn` the instance record carries
    /// (`spawn::record::Access::of_profile`, used by `sub::app_record`), so
    /// the proxy and flatnix-spawn agree.
    pub fn of_profile(p: &crate::profile::Profile) -> PortalAccess {
        use crate::spawn::record::Access;
        PortalAccess {
            dynamic_launcher: p.options.dynamic_launcher,
            spawn: Access::of_profile(p) != Access::None,
        }
    }
}

pub struct ProxyArgs {
    pub args: Vec<String>,
    pub dry: bool,
    pub real_runtime_dir: String,
    /// Sockets created on the host (cleaned up on failure).
    pub created: Vec<String>,
    /// [+] The host's D-Bus interface directories
    /// (`<data dir>/dbus-1/interfaces`), searched for portal interfaces
    /// newer than `PORTAL_INTERFACES` (`host_portal_interfaces`). Empty:
    /// none (unit tests).
    pub portal_interface_dirs: Vec<String>,
}

pub fn extract_unix_path(address: &str) -> Option<String> {
    let rest = address.strip_prefix("unix:")?;
    let i = rest.find("path=")?;
    let p = &rest[i + 5..];
    Some(p.split(',').next().unwrap_or("").to_string())
}

impl ProxyArgs {
    pub fn new(dry: bool, real_runtime_dir: &str) -> Self {
        ProxyArgs {
            args: Vec::new(),
            dry,
            real_runtime_dir: real_runtime_dir.into(),
            created: Vec::new(),
            portal_interface_dirs: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.args.is_empty()
    }

    /// `create_proxy_socket`. Same naming as Flatpak
    /// (`$XDG_RUNTIME_DIR/.dbus-proxy/<bus>-bus-proxy-XXXXXX`). A path that
    /// cannot fit in `sun_path` is an error (also in dry runs), since
    /// xdg-dbus-proxy would silently truncate it; other failures drop the
    /// bus, as in Flatpak.
    fn create_socket(&mut self, template: &str, token: &str) -> Result<Option<String>> {
        let dir = format!("{}/.dbus-proxy", self.real_runtime_dir);
        let path = format!("{}/{}", dir, template);
        if let Err(e) = util::check_unix_socket_path("D-Bus proxy socket", &path) {
            for c in self.created.drain(..) {
                let _ = std::fs::remove_file(c);
            }
            return Err(e);
        }
        if self.dry {
            return Ok(Some(token.to_string()));
        }
        if util::mkdir_p(&dir, 0o755).is_err() {
            return Ok(None);
        }
        let mut t = path.into_bytes();
        t.push(0);
        // SAFETY: NUL-terminated mutable template.
        let fd = unsafe { libc::mkostemp(t.as_mut_ptr() as *mut libc::c_char, libc::O_CLOEXEC) };
        if fd < 0 {
            return Ok(None);
        }
        // SAFETY: closing our placeholder file fd.
        unsafe { libc::close(fd) };
        t.pop();
        let Ok(p) = String::from_utf8(t) else { return Ok(None) };
        self.created.push(p.clone());
        Ok(Some(p))
    }

    /// The session bus's rules: the context's (`flatpak_context_add_bus_filters`),
    /// with grants of a `SHARED_CONNECTIONS` service narrowed to its objects
    /// (`shared_connection_policy`, `shared_connection_rules`), and Flatpak's
    /// default portal rules (`portal_call_rules`). Without
    /// `dynamic_launcher`, a `talk`/`own` grant that covers a name of
    /// xdg-desktop-portal's connection (`PORTAL_SERVICE_NAMES`) becomes
    /// `see` (`portal_grant_policy`), and an app ID whose implicit
    /// `--own=<appId>.*` would cover one is an error: either would let every
    /// call through to the portal, the DynamicLauncher interface included.
    /// Without `spawn` the same holds for `FLATPAK_PORTAL` and its Spawn
    /// methods.
    fn add_session_filters(&mut self, ctx: &Context, app_id: &str, access: PortalAccess) -> Result<()> {
        if let Some(w) = covered_portal_names(&format!("{}.*", app_id), access) {
            return Err(Error::setup(format!(
                "the app ID {} covers {} (its implicit --own={}.*), refused without {}",
                app_id,
                w.names(),
                app_id,
                w.options("options.dynamicLauncher", "options.spawn = \"sandbox\" or \"all\"")
            )));
        }
        // [+] no layer may own a portal's, a portal backend's or the
        // accessibility bus launcher's name (SharedLists::refused_own_names):
        // the owner would answer the launcher's document-portal and
        // accessibility-bus queries in their place
        let implicit = format!("{}.*", app_id);
        let owned = ctx
            .session_bus
            .iter()
            .filter(|(_, p)| **p == Policy::Own)
            .map(|(n, _)| n.as_str());
        for name in std::iter::once(implicit.as_str()).chain(owned) {
            if let Some(n) = crate::profile::refused_own_name(name) {
                return Err(Error::setup(format!(
                    "session bus: the app may not own {} (it covers {}, which only the host's portals and \
                     accessibility bus may own){}",
                    name,
                    n,
                    if name == implicit {
                        ". Choose another apps.<name>.appId"
                    } else {
                        ""
                    }
                )));
            }
        }
        // the implicit grants are not narrowed, so an app ID whose
        // --own=<appId>.* covers a name of a shared connection is refused
        if let Some(n) = covered_shared_connection_name(&format!("{}.*", app_id)) {
            return Err(Error::setup(format!(
                "the app ID {} covers the bus name {} (its implicit --own={}.*), which a desktop shell \
                 serves on a shared connection (architecture.md 6.7). Choose another apps.<name>.appId",
                app_id, n, app_id
            )));
        }
        let narrowed = std::cell::RefCell::new(Vec::new());
        self.add_bus_filters_with(ctx, Some(app_id), Bus::Session, &|name, pol| {
            // shared connections first: a wildcard that covers both a
            // service and the portal keeps the service's rules either way
            let pol = shared_connection_policy(name, pol, &mut narrowed.borrow_mut());
            portal_grant_policy(name, pol, access)
        });
        self.args.extend(shared_connection_rules(&narrowed.into_inner()));
        self.args.extend(portal_call_rules(access));
        if !access.dynamic_launcher {
            for i in host_portal_interfaces(&self.portal_interface_dirs) {
                self.args.push(format!("--call=org.freedesktop.portal.*={}.*", i));
            }
        }
        self.args
            .push("--broadcast=org.freedesktop.portal.*=@/org/freedesktop/portal/*".into());
        Ok(())
    }

    /// `flatpak_context_add_bus_filters`.
    fn add_bus_filters(&mut self, ctx: &Context, app_id: Option<&str>, bus: Bus) {
        self.add_bus_filters_with(ctx, app_id, bus, &|_, pol| pol);
    }

    /// `flatpak_context_add_bus_filters`, with each grant's policy passed
    /// through `policy`.
    fn add_bus_filters_with(
        &mut self,
        ctx: &Context,
        app_id: Option<&str>,
        bus: Bus,
        policy: &dyn Fn(&str, Policy) -> Policy,
    ) {
        self.args.push("--filter".into());
        let map = match bus {
            Bus::Session => {
                if let Some(id) = app_id {
                    self.args.push(format!("--own={}.*", id));
                    self.args.push(format!("--own=org.mpris.MediaPlayer2.{}.*", id));
                }
                &ctx.session_bus
            }
            Bus::System => &ctx.system_bus,
            Bus::A11y => &ctx.a11y_bus,
        };
        for (name, pol) in map {
            let pol = policy(name, *pol);
            if pol > Policy::None {
                self.args.push(format!("--{}={}", pol.as_str(), name));
            }
        }
    }
}

/// [+] The well-known names of xdg-desktop-portal's own connection
/// (xdg-desktop-portal 1.22: the portal and its background monitor). A
/// call to any of them, or to the connection's unique name, which
/// xdg-dbus-proxy checks against the rules of every name it owns, reaches
/// every interface the connection exports, `DynamicLauncher` included.
pub const PORTAL_SERVICE_NAMES: &[&str] = &["org.freedesktop.portal.Desktop", "org.freedesktop.background.Monitor"];

/// Whether a bus policy name (`NAME`, or `NAME.*` for `NAME` and the names
/// below it) covers `target`, as xdg-dbus-proxy matches it
/// (`flatpak_proxy_client_get_max_policy_and_matched`).
pub fn name_covers(granted: &str, target: &str) -> bool {
    match granted.strip_suffix(".*") {
        Some(p) => target == p || target.strip_prefix(p).is_some_and(|r| r.starts_with('.')),
        None => granted == target,
    }
}

/// [+] The Flatpak portal's bus name (flatpak-portal; docs/spawn.md 1.1).
pub const FLATPAK_PORTAL: &str = "org.freedesktop.portal.Flatpak";

/// [+] What a bus policy name covers that `PortalAccess` withholds
/// (`covered_portal_names`).
#[derive(Debug, PartialEq, Eq)]
pub struct Withheld {
    /// The covered names: `PORTAL_SERVICE_NAMES` first, then `FLATPAK_PORTAL`.
    pub names: Vec<&'static str>,
    /// One of `PORTAL_SERVICE_NAMES` is covered and `dynamic_launcher` is off.
    pub dynamic_launcher: bool,
    /// `FLATPAK_PORTAL` is covered and `spawn` is off.
    pub spawn: bool,
}

impl Withheld {
    /// The bus names, for a message: `the bus name A` or `the bus names A
    /// and B`.
    pub fn names(&self) -> String {
        let s = if self.names.len() == 1 { "" } else { "s" };
        format!("the bus name{} {}", s, self.names.join(" and "))
    }

    /// The portal interfaces they serve that the app may not reach.
    pub fn portals(&self) -> &'static str {
        match (self.dynamic_launcher, self.spawn) {
            (true, true) => "DynamicLauncher and Spawn portals",
            (true, false) => "DynamicLauncher portal",
            _ => "Spawn portal",
        }
    }

    /// Every option that would keep them, as `dl` and `spawn` spell it.
    pub fn options(&self, dl: &str, spawn: &str) -> String {
        let mut v = Vec::new();
        if self.dynamic_launcher {
            v.push(dl);
        }
        if self.spawn {
            v.push(spawn);
        }
        v.join(" and ")
    }
}

/// The names `granted` covers that `access` withholds: those of
/// `PORTAL_SERVICE_NAMES` without `dynamic_launcher`, `FLATPAK_PORTAL`
/// without `spawn`; with the options that would keep them. A grant can
/// cover both (`org.freedesktop.portal.*`), and then needs both options.
pub fn covered_portal_names(granted: &str, access: PortalAccess) -> Option<Withheld> {
    let mut w = Withheld {
        names: Vec::new(),
        dynamic_launcher: false,
        spawn: false,
    };
    if !access.dynamic_launcher {
        for n in PORTAL_SERVICE_NAMES.iter().copied().filter(|n| name_covers(granted, n)) {
            w.names.push(n);
            w.dynamic_launcher = true;
        }
    }
    if !access.spawn && name_covers(granted, FLATPAK_PORTAL) {
        w.names.push(FLATPAK_PORTAL);
        w.spawn = true;
    }
    (!w.names.is_empty()).then_some(w)
}

/// [+] The policy a session-bus grant gets (architecture.md 6.7): `talk`
/// or `own` on a name that covers one that `access` withholds
/// (`covered_portal_names`) becomes `see`. xdg-dbus-proxy lets every call
/// through to a name the app may talk to, so the grant would reach the
/// DynamicLauncher interface (one of `PORTAL_SERVICE_NAMES`, without
/// `dynamic_launcher`) or Spawn and SpawnSignal (`FLATPAK_PORTAL`, without
/// `spawn`). The portal rules (`portal_call_rules`) still allow every
/// other portal interface there, so the app loses only those methods (and,
/// for a grant that also covers other names, `talk` to those).
pub fn portal_grant_policy(name: &str, pol: Policy, access: PortalAccess) -> Policy {
    match lowered_grant_warning(name, pol, access) {
        Some(w) => {
            crate::warn(&w);
            Policy::See
        }
        None => pol,
    }
}

/// The warning for a grant `portal_grant_policy` lowers (None: it keeps
/// it), naming every option the grant needs.
pub fn lowered_grant_warning(name: &str, pol: Policy, access: PortalAccess) -> Option<String> {
    if pol < Policy::Talk {
        return None;
    }
    let w = covered_portal_names(name, access)?;
    let serve = if w.names.len() == 1 { "serves" } else { "serve" };
    Some(format!(
        "session bus: --{}={} covers {}, which {} the {}. It is lowered to --see={} (set {} to keep it)",
        pol.as_str(),
        name,
        w.names.join(" and "),
        serve,
        w.portals(),
        name,
        w.options(
            "apps.<name>.dynamicLauncher = true",
            "apps.<name>.spawn = \"sandbox\" or \"all\""
        )
    ))
}

/// [+] Interfaces that every name under `org.freedesktop.portal.*` may be
/// called on (architecture.md 6.7): the portal API of xdg-desktop-portal
/// 1.22 (its `data/org.freedesktop.portal.*.xml`, which include the
/// document portal) and the Flatpak portal's update monitor, without
/// `org.freedesktop.portal.DynamicLauncher`, and the standard interfaces
/// (version discovery through `Properties.Get`, introspection, `Ping`).
/// The Flatpak portal's own interface is allowed by its name only
/// (`portal_call_rules`). Flatpak allows every call
/// (`org.freedesktop.portal.*=*`), which `options.dynamicLauncher` with
/// `options.spawn` = `sandbox` or `all` restores.
pub const PORTAL_INTERFACES: &[&str] = &[
    "org.freedesktop.DBus.Introspectable",
    "org.freedesktop.DBus.Peer",
    "org.freedesktop.DBus.Properties",
    "org.freedesktop.portal.Account",
    "org.freedesktop.portal.Background",
    "org.freedesktop.portal.Camera",
    "org.freedesktop.portal.Clipboard",
    "org.freedesktop.portal.Documents",
    "org.freedesktop.portal.Email",
    "org.freedesktop.portal.FileChooser",
    "org.freedesktop.portal.FileTransfer",
    "org.freedesktop.portal.Flatpak.UpdateMonitor",
    "org.freedesktop.portal.GameMode",
    "org.freedesktop.portal.GlobalShortcuts",
    "org.freedesktop.portal.Inhibit",
    "org.freedesktop.portal.InputCapture",
    "org.freedesktop.portal.Location",
    "org.freedesktop.portal.MemoryMonitor",
    "org.freedesktop.portal.NetworkMonitor",
    "org.freedesktop.portal.Notification",
    "org.freedesktop.portal.OpenURI",
    "org.freedesktop.portal.PowerProfileMonitor",
    "org.freedesktop.portal.Print",
    "org.freedesktop.portal.ProxyResolver",
    "org.freedesktop.portal.Realtime",
    "org.freedesktop.portal.RemoteDesktop",
    "org.freedesktop.portal.Request",
    "org.freedesktop.portal.ScreenCast",
    "org.freedesktop.portal.Screenshot",
    "org.freedesktop.portal.Secret",
    "org.freedesktop.portal.Session",
    "org.freedesktop.portal.Settings",
    "org.freedesktop.portal.Trash",
    "org.freedesktop.portal.Usb",
    "org.freedesktop.portal.Wallpaper",
];

/// Whether `s` is a D-Bus interface name: at least two elements of
/// `[A-Za-z_][A-Za-z0-9_]*`, at most 255 bytes.
fn is_interface_name(s: &str) -> bool {
    s.len() <= 255
        && s.split('.').count() >= 2
        && s.split('.').all(|e| {
            e.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// [+] The portal interfaces that the host's xdg-desktop-portal installs
/// (`org.freedesktop.portal.<X>.xml` in `dirs`, its
/// `share/dbus-1/interfaces`) and that `PORTAL_INTERFACES` does not list,
/// sorted. `PORTAL_INTERFACES` is fixed at a portal version, and the
/// portal runs on the host, whose version comes from the user's system:
/// without these, a newer portal's interface would get `AccessDenied`
/// while its `version` property says it exists (security-tradeoffs.md
/// 3.1). Never `org.freedesktop.portal.DynamicLauncher`, and never the
/// Flatpak portal's own interface `org.freedesktop.portal.Flatpak` (Spawn,
/// whose rule `portal_call_rules` writes from `PortalAccess`; flatpak
/// installs that file next to the portal's). Allowing an interface only
/// lets calls on it reach the portal names, which serve what the portal
/// implements; so a file planted in one of `dirs` gains nothing that
/// Flatpak's `*` rule would not give, and neither of the two interfaces
/// flatnix withholds.
pub fn host_portal_interfaces(dirs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            let Some(i) = name.to_str().and_then(|n| n.strip_suffix(".xml")) else {
                continue;
            };
            if i.starts_with("org.freedesktop.portal.")
                && is_interface_name(i)
                && i != "org.freedesktop.portal.DynamicLauncher"
                && i != FLATPAK_PORTAL
                && !PORTAL_INTERFACES.contains(&i)
                && !out.iter().any(|o| o == i)
            {
                out.push(i.to_string());
            }
        }
    }
    out.sort();
    out
}

/// [+] The other services under `org.freedesktop.portal.*` (not owned by
/// xdg-desktop-portal): they keep Flatpak's `*` rule by their exact name.
/// Input-method and search portals export interfaces outside the portal
/// API.
pub const PORTAL_OTHER_SERVICES: &[&str] = &[
    "org.freedesktop.portal.Documents",
    "org.freedesktop.portal.Fcitx",
    "org.freedesktop.portal.IBus",
    "org.freedesktop.portal.Tracker",
];

/// The `--call` rules for the portals (Flatpak's default session-bus
/// rules). With `dynamic_launcher`: Flatpak's `org.freedesktop.portal.*=*`.
/// Without: the same names, but no interface rule matches
/// `org.freedesktop.portal.DynamicLauncher` (nor a call without an
/// interface), so xdg-dbus-proxy answers such calls to
/// `org.freedesktop.portal.Desktop` with `AccessDenied`.
///
/// The Flatpak portal (`FLATPAK_PORTAL`) keeps Flatpak's `*` with `spawn`.
/// Without, only `CreateUpdateMonitor`, the update monitor and the
/// standard interfaces (its `version` and `supports` properties) are
/// allowed on it: `Spawn` and `SpawnSignal` get `AccessDenied` from the
/// proxy, before flatpak-portal or flatnix-spawn parses them. With
/// `dynamic_launcher` but without `spawn`, `org.freedesktop.portal.Desktop`
/// keeps `*` by its name and every other name gets the rules above.
pub fn portal_call_rules(access: PortalAccess) -> Vec<String> {
    if access.dynamic_launcher && access.spawn {
        return vec!["--call=org.freedesktop.portal.*=*".into()];
    }
    let mut v: Vec<String> = PORTAL_INTERFACES
        .iter()
        .map(|i| format!("--call=org.freedesktop.portal.*={}.*", i))
        .collect();
    if access.dynamic_launcher {
        v.push("--call=org.freedesktop.portal.Desktop=*".into());
    }
    v.extend(PORTAL_OTHER_SERVICES.iter().map(|n| format!("--call={}=*", n)));
    if access.spawn {
        v.push(format!("--call={}=*", FLATPAK_PORTAL));
    } else {
        v.push(format!("--call={0}={0}.CreateUpdateMonitor", FLATPAK_PORTAL));
    }
    v
}

/// [+] A desktop process that serves several well-known session-bus names
/// on one connection: some of its own names (lib/mkprofile
/// `ESCAPE_BUS_NAMES`) next to ordinary services. xdg-dbus-proxy applies
/// talk rights per connection, so `shared_connection_policy` narrows a
/// grant of one of the `services` to `see` plus `--call`/`--broadcast`
/// rules on that service's own object paths (`shared_connection_rules`).
pub struct SharedConnection {
    /// The process, with the version whose sources list the names.
    pub process: &'static str,
    /// The shell's own names (in lib/data/escape-bus-names.json). A grant
    /// of one of them, of a name below one, or a wildcard over one is left
    /// as written: it is a grant of the whole connection, which
    /// lib/mkprofile never takes from the Flathub database.
    pub shell_names: &'static [&'static str],
    /// Its other names, with the object paths of each (`/x/*`: `/x` and
    /// every path below it). A name without paths keeps only `see`.
    pub services: &'static [(&'static str, &'static [&'static str])],
}

/// [+] The desktop processes of `SharedConnection` (names and object paths
/// from their sources: `g_bus_own_name`, `own_name`, `registerService` and
/// the matching exports).
pub const SHARED_CONNECTIONS: &[SharedConnection] = &[
    SharedConnection {
        process: "gnome-shell 51.1 (with mutter 51.1 in-process)",
        shell_names: &["org.gnome.Shell", "org.gnome.Mutter.RemoteDesktop"],
        services: &[
            ("org.gnome.Mutter.IdleMonitor", &["/org/gnome/Mutter/IdleMonitor/*"]),
            ("org.gnome.Mutter.DisplayConfig", &["/org/gnome/Mutter/DisplayConfig"]),
            ("org.gnome.Mutter.ScreenCast", &["/org/gnome/Mutter/ScreenCast/*"]),
            ("org.gnome.Mutter.InputCapture", &[]),
            ("org.gnome.Mutter.InputMapping", &[]),
            ("org.gnome.Mutter.ServiceChannel", &[]),
            ("org.gnome.Mutter.DebugControl", &[]),
            ("org.gnome.Mutter.Devkit", &[]),
            ("org.gnome.Mutter.X11", &[]),
            ("org.freedesktop.a11y.Manager", &[]),
            ("org.gtk.Notifications", &["/org/gtk/Notifications"]),
            ("org.gnome.keyring.SystemPrompter", &["/org/gnome/keyring/Prompter/*"]),
            ("org.gtk.MountOperationHandler", &["/org/gtk/MountOperationHandler"]),
        ],
    },
    SharedConnection {
        process: "kwin_wayland 6.8.4 (with KScreenLocker 6.8.4 and kglobalacceld 6.8.4 in-process)",
        shell_names: &["org.kde.KWin", "org.kde.kwin"],
        services: &[
            (
                "org.freedesktop.ScreenSaver",
                &["/ScreenSaver", "/org/freedesktop/ScreenSaver"],
            ),
            ("org.kde.screensaver", &["/ScreenSaver"]),
            ("org.kde.kglobalaccel", &["/kglobalaccel", "/component/*"]),
            ("org.kde.keyboard", &["/Layouts"]),
            ("org.kde.kappmenuview", &[]),
            ("org.kde.touchpad", &[]),
            ("org.freedesktop.a11y.Manager", &[]),
        ],
    },
    SharedConnection {
        process: "plasmashell 6.8.4 (notifications, jobs and clipboard in-process)",
        shell_names: &["org.kde.plasmashell"],
        services: &[
            ("org.freedesktop.Notifications", &["/org/freedesktop/Notifications"]),
            (
                "org.kde.JobViewServer",
                &["/JobViewServer", "/org/kde/notificationmanager/jobs/*"],
            ),
            (
                "org.kde.kuiserver",
                &["/JobViewServer", "/org/kde/notificationmanager/jobs/*"],
            ),
            ("org.kde.klipper", &["/klipper"]),
            // the task manager applet (plasma-desktop 6.8.4), on the
            // default panel: Unity launcher badges and progress
            ("com.canonical.Unity", &["/Unity"]),
            ("org.kde.kappmenuview", &[]),
            ("org.freedesktop.impl.portal.desktop.plasmanotify", &[]),
        ],
    },
    // File managers that serve org.freedesktop.FileManager1 on their
    // application's connection, next to an API that copies, moves or runs
    // any file (Dolphin: runs commands through its terminal panel): a grant of FileManager1 keeps only its own object,
    // /org/freedesktop/FileManager1 (ShowItems, ShowFolders,
    // ShowItemProperties and the standard interfaces; Nemo and Caja put an
    // object manager there as well). Their own names are host-escape names
    // (lib/data/escape-bus-names.json), but not shell names here: the file
    // manager itself, sandboxed under its own ID (org.gnome.Nautilus is a
    // Flathub app), owns <appId>.* as under Flatpak, so its app ID is not
    // refused at launch; one that only the package chose is refused when
    // the profile is loaded (profile.rs escape_bus_name).
    SharedConnection {
        process: "nautilus main as of 2026-12 (src/nautilus-freedesktop-dbus.c, src/nautilus-dbus-manager.c)",
        shell_names: &[],
        services: &[("org.freedesktop.FileManager1", &["/org/freedesktop/FileManager1"])],
    },
    SharedConnection {
        process: "nemo master as of 2026-12 (src/nemo-freedesktop-dbus.c, libnemo-private/nemo-dbus-manager.c)",
        shell_names: &[],
        services: &[("org.freedesktop.FileManager1", &["/org/freedesktop/FileManager1"])],
    },
    SharedConnection {
        process: "thunar master as of 2026-12 (thunar/thunar-application.c, thunar/thunar-dbus-service.c)",
        shell_names: &[],
        services: &[("org.freedesktop.FileManager1", &["/org/freedesktop/FileManager1"])],
    },
    // Dolphin: org.kde.dolphin-<pid> (KDBusService::Multiple); its
    // terminal panel's Konsole KPart sessions (/Sessions/<n>, runCommand)
    // are on the same connection
    SharedConnection {
        process: "dolphin master as of 2026-12 (src/dbusinterface.cpp, src/main.cpp)",
        shell_names: &[],
        services: &[("org.freedesktop.FileManager1", &["/org/freedesktop/FileManager1"])],
    },
    SharedConnection {
        process:
            "cinnamon 6.8.4 (with muffin 6.8.6 in-process, internal screensaver and notification daemon on by default)",
        shell_names: &["org.Cinnamon", "org.cinnamon.Muffin.RemoteDesktop"],
        services: &[
            ("org.cinnamon.ScreenSaver", &["/org/cinnamon/ScreenSaver"]),
            ("org.cinnamon.Screenshot", &["/org/cinnamon/Screenshot"]),
            (
                "org.cinnamon.Muffin.IdleMonitor",
                &["/org/cinnamon/Muffin/IdleMonitor/*"],
            ),
            (
                "org.cinnamon.Muffin.DisplayConfig",
                &["/org/cinnamon/Muffin/DisplayConfig"],
            ),
            ("org.cinnamon.Muffin.ScreenCast", &["/org/cinnamon/Muffin/ScreenCast/*"]),
            ("org.cinnamon.Muffin.Debug", &[]),
            ("org.freedesktop.Notifications", &["/org/freedesktop/Notifications"]),
            ("org.gtk.MountOperationHandler", &["/org/gtk/MountOperationHandler"]),
            ("org.gnome.keyring.SystemPrompter", &["/org/gnome/keyring/Prompter/*"]),
            ("org.gnome.Magnifier", &["/org/gnome/Magnifier/*"]),
            ("org.gnome.Caribou.Keyboard", &[]),
            ("org.gnome.Panel", &[]),
        ],
    },
];

/// Whether policy key `granted` (`NAME` or `NAME.*`) covers `shell`, a
/// name below it, or lies below it (lib/mkprofile `_bus_name_covers`).
fn covers_shell_name(granted: &str, shell: &str) -> bool {
    let base = granted.strip_suffix(".*").unwrap_or(granted);
    name_covers(granted, shell) || base == shell || base.strip_prefix(shell).is_some_and(|r| r.starts_with('.'))
}

/// The first name of `SHARED_CONNECTIONS` that policy key `granted`
/// covers: a service, or a shell name that it covers or lies below (the
/// process may own other names below its shell names, such as
/// `org.gnome.Shell.Screenshot`).
pub fn covered_shared_connection_name(granted: &str) -> Option<&'static str> {
    let all = SHARED_CONNECTIONS.iter();
    all.clone()
        .flat_map(|c| c.shell_names.iter().copied())
        .find(|e| covers_shell_name(granted, e))
        .or_else(|| {
            all.flat_map(|c| c.services.iter().map(|s| s.0))
                .find(|n| name_covers(granted, n))
        })
}

/// The `SHARED_CONNECTIONS` services that a session-bus grant of `name`
/// covers, unless it is a grant of one of the shell's own names.
pub fn shared_connection_services(name: &str) -> Vec<&'static str> {
    let all = SHARED_CONNECTIONS.iter();
    if all
        .clone()
        .flat_map(|c| c.shell_names)
        .any(|e| covers_shell_name(name, e))
    {
        return vec![];
    }
    let mut v: Vec<&'static str> = all
        .flat_map(|c| c.services.iter().map(|s| s.0))
        .filter(|s| name_covers(name, s))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// [+] The policy a session-bus grant gets for `SHARED_CONNECTIONS`
/// (architecture.md §6.7): `talk` or `own` of a name that covers one of
/// their services becomes `see`, and the covered services are added to
/// `narrowed` (their rules: `shared_connection_rules`). Other grants keep
/// their policy.
pub fn shared_connection_policy(name: &str, pol: Policy, narrowed: &mut Vec<&'static str>) -> Policy {
    if pol < Policy::Talk {
        return pol;
    }
    let svcs = shared_connection_services(name);
    if svcs.is_empty() {
        return pol;
    }
    let base = name.strip_suffix(".*").unwrap_or(name);
    let msg = format!(
        "session bus: --{}={} is narrowed to the objects of {} (their connection also serves the desktop \
         shell, grant the shell's own name to keep the whole connection)",
        pol.as_str(),
        name,
        svcs.join(", ")
    );
    // A wildcard above the services also loses talk to every other name
    // it covers: say so. Narrowing a service to its own objects is not
    // worth a warning at every launch.
    if svcs.iter().any(|s| *s != base) {
        crate::warn(&msg);
    } else {
        crate::debug(&msg);
    }
    narrowed.extend(svcs);
    Policy::See
}

/// The `--call` and `--broadcast` rules of the `SHARED_CONNECTIONS`
/// services in `narrowed`: every interface and member on their own object
/// paths, in table order, once each.
pub fn shared_connection_rules(narrowed: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for (name, paths) in SHARED_CONNECTIONS.iter().flat_map(|c| c.services) {
        if !narrowed.contains(name) {
            continue;
        }
        for p in *paths {
            for kind in ["call", "broadcast"] {
                let r = format!("--{}={}=*@{}", kind, name, p);
                if !v.contains(&r) {
                    v.push(r);
                }
            }
        }
    }
    v
}

/// `flatpak_run_add_session_dbus_args`. `access`: from the profile's
/// `options.dynamicLauncher` and `options.spawn` (see `portal_call_rules`).
pub fn add_session_dbus_args(
    bw: &mut Bwrap,
    px: &mut ProxyArgs,
    sockets: u32,
    ctx: &Context,
    app_id: &str,
    access: PortalAccess,
    log: bool,
) -> Result<bool> {
    let unrestricted = sockets & SOCKET_SESSION_BUS != 0;
    let dbus_address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let session_socket = match &dbus_address {
        Some(a) => extract_unix_path(a),
        // SAFETY: getuid has no preconditions.
        None => match user_bus_socket(&px.real_runtime_dir, unsafe { libc::getuid() }) {
            Some(p) => Some(p),
            None => return Ok(false),
        },
    };
    if unrestricted {
        crate::debug("Allowing session-dbus access");
    }
    if let (Some(sock), true) = (&session_socket, unrestricted) {
        bw.add(&["--ro-bind", sock, "/run/flatpak/bus"]);
        bw.set_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/flatpak/bus");
        bw.add_runtime_dir_member("bus");
        return Ok(true);
    }
    if let Some(addr) = dbus_address {
        let Some(sock) = px.create_socket("session-bus-proxy-XXXXXX", "{proxy:session}")? else {
            return Ok(false);
        };
        px.args.push(addr);
        px.args.push(sock.clone());
        if !unrestricted {
            px.add_session_filters(ctx, app_id, access)?;
        }
        if log {
            px.args.push("--log".into());
        }
        bw.add(&["--ro-bind", &sock, "/run/flatpak/bus"]);
        bw.set_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/flatpak/bus");
        bw.add_runtime_dir_member("bus");
        return Ok(true);
    }
    Ok(false)
}

/// The session bus socket without `DBUS_SESSION_BUS_ADDRESS`:
/// `<runtime dir>/bus`, if it is a socket that `uid` owns.
fn user_bus_socket(real_runtime_dir: &str, uid: u32) -> Option<String> {
    let p = format!("{}/bus", real_runtime_dir);
    let st = util::stat(&p)?;
    (util::is_type(&st, libc::S_IFSOCK) && st.st_uid == uid).then_some(p)
}

/// `flatpak_run_add_system_dbus_args`.
pub fn add_system_dbus_args(
    bw: &mut Bwrap,
    px: &mut ProxyArgs,
    sockets: u32,
    ctx: &Context,
    log: bool,
) -> Result<bool> {
    let dbus_address = std::env::var("DBUS_SYSTEM_BUS_ADDRESS").ok();
    system_dbus_args_with(
        bw,
        px,
        sockets,
        ctx,
        log,
        dbus_address,
        "/var/run/dbus/system_bus_socket",
    )
}

/// `add_system_dbus_args` with `DBUS_SYSTEM_BUS_ADDRESS` and the default
/// socket path as arguments.
fn system_dbus_args_with(
    bw: &mut Bwrap,
    px: &mut ProxyArgs,
    sockets: u32,
    ctx: &Context,
    log: bool,
    dbus_address: Option<String>,
    default_socket: &str,
) -> Result<bool> {
    let unrestricted = sockets & SOCKET_SYSTEM_BUS != 0;
    let system_socket = match &dbus_address {
        Some(a) => extract_unix_path(a),
        None if util::exists(default_socket) => Some(default_socket.to_string()),
        None => None,
    };
    if let (Some(sock), true) = (&system_socket, unrestricted) {
        bw.add(&["--ro-bind", sock, "/run/dbus/system_bus_socket"]);
        bw.set_env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/run/dbus/system_bus_socket");
        return Ok(true);
    }
    if ctx.needs_system_bus_proxy() {
        let Some(sock) = px.create_socket("system-bus-proxy-XXXXXX", "{proxy:system}")? else {
            return Ok(false);
        };
        let real = match &dbus_address {
            Some(a) => a.clone(),
            None => format!("unix:path={}", system_socket.unwrap_or_default()),
        };
        px.args.push(real);
        px.args.push(sock.clone());
        if !unrestricted {
            px.add_bus_filters(ctx, None, Bus::System);
        }
        if log {
            px.args.push("--log".into());
        }
        bw.add(&["--ro-bind", &sock, "/run/dbus/system_bus_socket"]);
        bw.set_env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/run/dbus/system_bus_socket");
        return Ok(true);
    }
    Ok(false)
}

/// `flatpak_run_add_a11y_dbus_args` (the address is resolved by the caller).
pub fn add_a11y_dbus_args(
    bw: &mut Bwrap,
    px: &mut ProxyArgs,
    ctx: &Context,
    app_id: &str,
    a11y_address: Option<String>,
    log: bool,
) -> Result<bool> {
    let Some(addr) = a11y_address else { return Ok(false) };
    let Some(sock) = px.create_socket("a11y-bus-proxy-XXXXXX", "{proxy:a11y}")? else {
        return Ok(false);
    };
    px.args.push(addr);
    px.args.push(sock.clone());
    for a in [
        "--filter",
        "--sloppy-names",
        "--broadcast=org.a11y.atspi.Registry=org.a11y.atspi.Registry.EventListenerRegistered@/org/a11y/atspi/registry",
        "--broadcast=org.a11y.atspi.Registry=org.a11y.atspi.Registry.EventListenerDeregistered@/org/a11y/atspi/registry",
        "--call=org.a11y.atspi.Registry=org.a11y.atspi.Socket.Embed@/org/a11y/atspi/accessible/root",
        "--call=org.a11y.atspi.Registry=org.a11y.atspi.Socket.Unembed@/org/a11y/atspi/accessible/root",
        "--call=org.a11y.atspi.Registry=org.a11y.atspi.Registry.GetRegisteredEvents@/org/a11y/atspi/registry",
        "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.GetKeystrokeListeners@/org/a11y/atspi/registry/deviceeventcontroller",
        "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.GetDeviceEventListeners@/org/a11y/atspi/registry/deviceeventcontroller",
        "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.NotifyListenersSync@/org/a11y/atspi/registry/deviceeventcontroller",
        "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.NotifyListenersAsync@/org/a11y/atspi/registry/deviceeventcontroller",
    ] {
        px.args.push(a.to_string());
    }
    // flatpak_context_add_bus_filters adds a second "--filter"; harmless
    // and kept for parity with Flatpak's argv.
    px.add_bus_filters(ctx, Some(app_id), Bus::A11y);
    px.args
        .push(format!("--call={}.Sandboxed.*=org.a11y.atspi.Socket.Embedded", app_id));
    if log {
        px.args.push("--log".into());
    }
    bw.add(&["--ro-bind", &sock, "/run/flatpak/at-spi-bus"]);
    bw.set_env("AT_SPI_BUS_ADDRESS", "unix:path=/run/flatpak/at-spi-bus");
    Ok(true)
}

/// `add_bwrap_wrapper`: the proxy's bwrap. Mirrors the host root (ro,
/// except tmp/var/run), binds `.dbus-proxy`, and places `/.flatpak-info`
/// with `--perms 0600 --file`.
pub fn wrapper_args(pw: &mut Bwrap, real_runtime_dir: &str, info_fd: FdSource) -> Result<()> {
    let mut entries: Vec<(String, bool, Option<String>)> = Vec::new();
    let rd = std::fs::read_dir("/").map_err(|e| Error::setup(format!("readdir /: {}", e)))?;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == ".flatpak-info" {
            continue;
        }
        let path = format!("/{}", name);
        // O_PATH + fstatfs: skip autofs without triggering it.
        let Ok(fd) = util::open_fd(&path, libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0) else {
            continue;
        };
        // SAFETY: zeroed statfs is a valid out-parameter.
        let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: valid fd.
        if unsafe { libc::fstatfs(fd.as_raw_fd(), &mut sfs) } != 0 || sfs.f_type as i64 == 0x0187 {
            continue;
        }
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            entries.push((name, true, None));
        } else if ft.is_symlink() {
            let target = util::readlink(&path).ok_or_else(|| Error::setup(format!("readlink {}", path)))?;
            entries.push((name, false, Some(target)));
        }
    }
    entries.sort();
    for (name, is_dir, target) in entries {
        let path = format!("/{}", name);
        if is_dir {
            let m = if matches!(name.as_str(), "tmp" | "var" | "run") {
                "--bind"
            } else {
                "--ro-bind"
            };
            pw.add(&[m, &path, &path]);
        } else if let Some(t) = target {
            pw.add(&["--symlink", &t, &path]);
        }
    }
    let proxy_dir = format!("{}/.dbus-proxy/", real_runtime_dir);
    pw.add(&["--bind", &proxy_dir, &proxy_dir]);
    pw.add(&["--perms", "0600"]);
    pw.add_fd_arg("--file", "flatpak-info-proxy", info_fd, Some("/.flatpak-info"));
    Ok(())
}

/// Render the proxy command line for `--print-bwrap-args --with-proxy`.
pub fn render_dry(pw: &Bwrap, bwrap_path: &str, proxy_path: &str, px: &ProxyArgs) -> Vec<String> {
    let mut v = vec![bwrap_path.to_string()];
    v.extend(pw.render_dry());
    v.push("--".into());
    v.push(proxy_path.into());
    v.push("--fd={fd:sync}".into());
    v.extend(px.args.iter().cloned());
    v
}

/// Every open fd of this process (listed before a fork).
fn open_fds() -> Vec<RawFd> {
    let mut v: Vec<RawFd> = std::fs::read_dir("/proc/self/fd")
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.file_name().to_str().and_then(|s| s.parse().ok()))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// The fds above 2 that are not to be inherited (the listing's own fd is
/// already closed; closing it again in the child is harmless).
fn fds_to_close(open: &[RawFd], inherit: &[RawFd]) -> Vec<RawFd> {
    open.iter()
        .copied()
        .filter(|fd| *fd > 2 && !inherit.contains(fd))
        .collect()
}

/// Termination signals the proxy ignores (see `start`).
const PROXY_IGNORED: &[libc::c_int] = &[libc::SIGHUP, libc::SIGINT, libc::SIGTERM];

/// A pipe with both ends close-on-exec.
pub(crate) fn cloexec_pipe() -> Result<(OwnedFd, OwnedFd)> {
    let mut p = [0 as RawFd; 2];
    // SAFETY: p is a valid 2-element array.
    if unsafe { libc::pipe2(p.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return Err(Error::setup(format!("pipe: {}", std::io::Error::last_os_error())));
    }
    // SAFETY: fresh fds from pipe2.
    Ok(unsafe { (OwnedFd::from_raw_fd(p[0]), OwnedFd::from_raw_fd(p[1])) })
}

/// Spawn `bwrap --args N -- xdg-dbus-proxy --args=M` detached (double
/// fork like g_spawn_async without DO_NOT_REAP_CHILD), then wait until the
/// proxy writes one byte to the sync pipe.
///
/// [+] Flatpak waits for that byte or for the end of the pipe. The end
/// never comes when another process holds a copy of the write end: the
/// Wayland compositor does (the pipe's write end is the security
/// context's close_fd), so a proxy that died without writing left the
/// launch waiting forever. Here the launch also ends, with the same
/// error, when the proxy's bwrap exits before the byte arrived (a pidfd
/// of it, taken while the intermediate child still holds it unreaped).
///
/// [+] `log_out`: the proxy's stdout, where `--log` writes (notify.rs,
/// `notifyBlocked`, or audit.rs, `FLATNIX_AUDIT=1`); `None` keeps the
/// launcher's stdout. With it the proxy keeps SIGPIPE ignored, so a
/// launcher (or reader) that is gone costs the log, not the app's buses.
#[allow(clippy::too_many_arguments)]
pub fn start(
    pw: Bwrap,
    bwrap_path: &str,
    proxy_path: &str,
    px: &ProxyArgs,
    sync_write: OwnedFd,
    sync_read: RawFd,
    log_out: Option<OwnedFd>,
) -> Result<Option<OwnedFd>> {
    let fin = pw.finish(bwrap_path, None)?;
    // xdg-dbus-proxy arguments: --fd=W, then the bus args, in a memfd.
    let mut data = Vec::new();
    let mut pa = vec![format!("--fd={}", sync_write.as_raw_fd())];
    pa.extend(px.args.iter().cloned());
    for a in &pa {
        data.extend_from_slice(a.as_bytes());
        data.push(0);
    }
    let args_fd = util::sealed_memfd("proxy-args", &data).map_err(|e| Error::setup(format!("memfd: {}", e)))?;
    let mut argv = fin.argv.clone();
    argv.push("--".into());
    argv.push(proxy_path.into());
    argv.push(format!("--args={}", args_fd.as_raw_fd()));
    crate::debug(&format!("Running proxy: {} [{}]", argv.join(" "), pa.join(" ")));

    let cargv: Vec<CString> = argv.iter().map(|a| util::cstr(a)).collect::<Result<_>>()?;
    let mut ptrs: Vec<*const libc::c_char> = cargv.iter().map(|c| c.as_ptr()).collect();
    ptrs.push(std::ptr::null());
    let mut inherit: Vec<RawFd> = fin.inherit.iter().map(|f| f.as_raw_fd()).collect();
    inherit.push(args_fd.as_raw_fd());
    inherit.push(sync_write.as_raw_fd());
    // As g_spawn_async (Flatpak's start_dbus_proxy): stdin is /dev/null and
    // no other fd of ours reaches the proxy. flatnix-spawn holds a caller's
    // Spawn fds (inheritable, for the payload) while it starts a
    // relaunch's proxy; they must not stay open in a host process.
    let devnull = util::open_fd("/dev/null", libc::O_RDONLY | libc::O_CLOEXEC, 0)
        .map_err(|e| Error::setup(format!("/dev/null: {}", e)))?;
    let log_raw: RawFd = log_out.as_ref().map_or(-1, |f| f.as_raw_fd());
    // the intermediate child reports the proxy bwrap's pid on `report`,
    // then waits for `gate` to close (in `close`: the proxy gets neither)
    let (report_r, report_w) = cloexec_pipe()?;
    let (gate_r, gate_w) = cloexec_pipe()?;
    let close = fds_to_close(&open_fds(), &inherit);

    extern "C" {
        static environ: *const *const libc::c_char;
    }
    // SAFETY: fork; children only use async-signal-safe calls (setpgid,
    // fcntl, lseek, execve, _exit) on memory prepared before the fork.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(Error::setup(format!("fork: {}", std::io::Error::last_os_error())));
    }
    if pid == 0 {
        // SAFETY: see above.
        unsafe {
            let pid2 = libc::fork();
            if pid2 != 0 {
                if pid2 > 0 {
                    // keep the proxy's bwrap unreaped (its pid cannot be
                    // reused) until the launcher has a pidfd of it
                    libc::close(gate_w.as_raw_fd());
                    let v = pid2.to_ne_bytes();
                    libc::write(report_w.as_raw_fd(), v.as_ptr() as *const libc::c_void, v.len());
                    let mut b = [0u8; 1];
                    libc::read(gate_r.as_raw_fd(), b.as_mut_ptr() as *mut libc::c_void, 1);
                }
                libc::_exit(if pid2 < 0 { 1 } else { 0 });
            }
            libc::setpgid(0, 0);
            // The Rust runtime ignores SIGPIPE; an ignored disposition
            // survives execve, so restore the default (and an empty mask).
            // [+] Not with the log pipe: a write to it after the launcher
            // is gone fails instead of killing the proxy.
            if log_raw < 0 {
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            }
            // [+] The proxy lives exactly as long as its app: it exits when
            // the app's bwrap closes the sync fd. A stop of the whole
            // service or scope (systemd sends SIGTERM to every process in
            // it at once, also at logout) must not close the app's buses
            // under it while it shuts down: Chromium's D-Bus client aborts
            // on a lost connection (seen with Electron 33: bus.cc "D-Bus
            // connection was disconnected", SIGTRAP, a core dump). bwrap
            // and the proxy keep the ignored dispositions across exec;
            // SIGKILL (systemd's stop timeout) still ends it.
            for sig in PROXY_IGNORED {
                libc::signal(*sig, libc::SIG_IGN);
            }
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            if libc::dup2(devnull.as_raw_fd(), 0) < 0 {
                libc::_exit(127);
            }
            if log_raw >= 0 && libc::dup2(log_raw, 1) < 0 {
                libc::_exit(127);
            }
            for fd in &close {
                libc::close(*fd);
            }
            for fd in &inherit {
                libc::lseek(*fd, 0, libc::SEEK_SET);
                let fl = libc::fcntl(*fd, libc::F_GETFD);
                libc::fcntl(*fd, libc::F_SETFD, fl & !libc::FD_CLOEXEC);
            }
            libc::execve(ptrs[0], ptrs.as_ptr(), environ);
            libc::_exit(127);
        }
    }
    drop(report_w);
    drop(gate_r);
    let proxy_pidfd = read_pid(&report_r).and_then(pidfd_open);
    drop(gate_w);
    let mut status = 0;
    // SAFETY: reap the intermediate child.
    unsafe { libc::waitpid(pid, &mut status, 0) };
    drop(devnull);
    // the proxy holds the only write end: the reader sees EOF when it exits
    drop(log_out);
    drop(fin);
    drop(args_fd);
    // Close our copy of the write end, otherwise the read below would hang
    // if the proxy fails to start.
    drop(sync_write);
    let mut x = [0u8; 1];
    loop {
        if let Some(pfd) = &proxy_pidfd {
            if !wait_readable_or_exit(sync_read, pfd.as_raw_fd()) {
                return Err(Error::setup("Failed to sync with dbus proxy"));
            }
        }
        // SAFETY: valid buffer, our read end.
        let n = unsafe { libc::read(sync_read, x.as_mut_ptr() as *mut libc::c_void, 1) };
        if n == 1 {
            return Ok(proxy_pidfd);
        }
        if n < 0 && util::errno() == libc::EINTR {
            continue;
        }
        return Err(Error::setup("Failed to sync with dbus proxy"));
    }
}

/// The running D-Bus proxy of a launch, watched by the supervisor while
/// the sandbox runs (architecture.md 6.7, 6.12).
pub struct Watch {
    /// pidfd of the proxy's `bwrap` (readable once it has exited).
    pub pidfd: OwnedFd,
    /// The proxy's listening sockets on the host.
    pub sockets: Vec<String>,
    /// [+] The reader of the proxy's log (`notifyBlocked`, notify.rs).
    pub log: Option<super::notify::LogWatch>,
}

impl Watch {
    /// Whether the proxy no longer listens: none of its sockets accepts a
    /// connection. The proxy's `bwrap` exiting is only the hint; the proxy
    /// itself would keep running if just its `bwrap` had been killed.
    pub fn proxy_gone(&self) -> bool {
        !self.sockets.is_empty() && self.sockets.iter().all(|s| !accepts(s))
    }

    /// Remove the sockets a killed proxy left behind (a proxy that exits
    /// normally removes them itself). Only sockets that accept no
    /// connection are removed: their paths are unique (`mkstemp`) and
    /// no other proxy can be listening on them.
    pub fn remove_stale_sockets(&self) {
        for s in &self.sockets {
            let is_socket = std::fs::symlink_metadata(s).is_ok_and(|m| {
                use std::os::unix::fs::FileTypeExt;
                m.file_type().is_socket()
            });
            if is_socket && !accepts(s) {
                let _ = std::fs::remove_file(s);
            }
        }
    }
}

/// Whether a Unix stream socket at `path` accepts a connection (closed at
/// once; the proxy drops a client that sends nothing). Non-blocking: a
/// stopped proxy with a full backlog counts as alive and does not hang the
/// supervisor.
fn accepts(path: &str) -> bool {
    util::accepts_connect(path)
}

/// The pid the intermediate child wrote on `r` (None if it could not fork).
fn read_pid(r: &OwnedFd) -> Option<libc::pid_t> {
    let mut v = [0u8; std::mem::size_of::<libc::pid_t>()];
    let mut got = 0;
    while got < v.len() {
        // SAFETY: valid buffer, our read end.
        let n = unsafe { libc::read(r.as_raw_fd(), v[got..].as_mut_ptr() as *mut libc::c_void, v.len() - got) };
        if n < 0 && util::errno() == libc::EINTR {
            continue;
        }
        if n <= 0 {
            return None;
        }
        got += n as usize;
    }
    Some(libc::pid_t::from_ne_bytes(v)).filter(|p| *p > 0)
}

/// pidfd_open(2); None where the kernel lacks it (then only the end of
/// the sync pipe tells that the proxy is gone, as in Flatpak).
fn pidfd_open(pid: libc::pid_t) -> Option<OwnedFd> {
    // SAFETY: plain syscall.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    // SAFETY: a fresh fd we own.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd as RawFd) })
}

/// Wait until `sync_read` is readable (a byte or the end of the pipe):
/// true. False if the process behind `pidfd` exits first and the pipe still
/// has nothing to read.
fn wait_readable_or_exit(sync_read: RawFd, pidfd: RawFd) -> bool {
    loop {
        let mut fds = [
            libc::pollfd {
                fd: sync_read,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: pidfd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: valid array of two pollfds.
        let r = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if r < 0 {
            if util::errno() == libc::EINTR {
                continue;
            }
            // poll itself failed: fall back to the blocking read
            return true;
        }
        if fds[0].revents != 0 {
            return true;
        }
        if fds[1].revents != 0 {
            // the proxy's bwrap is gone; a byte written just before is
            // still readable
            let mut last = [libc::pollfd {
                fd: sync_read,
                events: libc::POLLIN,
                revents: 0,
            }];
            // SAFETY: valid pollfd.
            return unsafe { libc::poll(last.as_mut_ptr(), 1, 0) } > 0 && last[0].revents & libc::POLLIN != 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `start` forks a child that waits for its gate pipe to close; a
    /// second `start` in another test thread forks while the first child
    /// runs and both children hold each other's gate open. The launcher
    /// itself starts one proxy at a time; so do these tests.
    static START: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// [+] A proxy that exits without writing the sync byte fails the
    /// launch also while another process (the Wayland compositor, which
    /// gets the write end as the security context's close_fd) keeps a copy
    /// of the write end, so the pipe never ends.
    #[test]
    fn proxy_exit_fails_the_launch_while_the_sync_fd_is_shared() {
        let dir = std::env::temp_dir().join(format!("flatnix-proxy-exit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-bwrap");
        std::fs::write(&fake, "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let (r, w) = cloexec_pipe().unwrap();
        // the compositor's copy of the write end
        // SAFETY: dup of our own fd.
        let held = unsafe { OwnedFd::from_raw_fd(libc::fcntl(w.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0)) };
        let px = ProxyArgs::new(false, "/nonexistent");
        let (tx, rx) = std::sync::mpsc::channel();
        let fake_s = fake.to_string_lossy().into_owned();
        let read = r.as_raw_fd();
        let guard = START.lock().unwrap_or_else(|e| e.into_inner());
        std::thread::spawn(move || {
            let res = start(Bwrap::new(false), &fake_s, "/nonexistent/proxy", &px, w, read, None);
            let _ = tx.send(res.map(|_| ()).map_err(|e| e.msg));
        });
        let res = rx
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the launch waits forever for a proxy that is gone");
        assert_eq!(res, Err("Failed to sync with dbus proxy".to_string()));
        drop(guard);
        drop(held);
        drop(r);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// [+] notifyBlocked: the proxy's stdout is the log pipe, and SIGPIPE
    /// stays ignored in it, so a launcher that is gone cannot kill it
    /// through a log write.
    #[test]
    fn proxy_log_goes_to_the_pipe_with_sigpipe_ignored() {
        let dir = std::env::temp_dir().join(format!("flatnix-proxy-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake-bwrap");
        std::fs::write(
            &fake,
            "#!/bin/sh\necho 'C1: -> org.example.A call a.B.C at /'\ngrep '^SigIgn:' /proc/self/status\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let (r, w) = cloexec_pipe().unwrap();
        let (log_r, log_w) = crate::run::notify::log_pipe().unwrap();
        let px = ProxyArgs::new(false, "/nonexistent");
        let fake_s = fake.to_string_lossy().into_owned();
        let _guard = START.lock().unwrap_or_else(|e| e.into_inner());
        let res = start(
            Bwrap::new(false),
            &fake_s,
            "/nonexistent/proxy",
            &px,
            w,
            r.as_raw_fd(),
            Some(log_w),
        );
        assert!(res.is_err());
        // the fake has exited: everything it wrote is in the pipe, and the
        // write end is closed
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: valid buffer, our fd.
            let n = unsafe { libc::read(log_r.as_raw_fd(), buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n > 0 {
                out.extend_from_slice(&buf[..n as usize]);
                continue;
            }
            if n < 0 && util::errno() == libc::EAGAIN {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            break;
        }
        let out = String::from_utf8_lossy(&out);
        assert!(out.starts_with("C1: -> org.example.A call a.B.C at /\n"), "{}", out);
        let mask = out
            .lines()
            .find_map(|l| l.strip_prefix("SigIgn:"))
            .map(|m| u64::from_str_radix(m.trim(), 16).unwrap())
            .expect("SigIgn line");
        assert_ne!(mask & (1 << (libc::SIGPIPE - 1)), 0, "SIGPIPE not ignored: {:x}", mask);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proxy_gets_only_its_fds() {
        assert_eq!(fds_to_close(&[0, 1, 2, 3, 5, 7, 9], &[5, 9]), vec![3, 7]);
        let fd = util::open_fd("/dev/null", libc::O_RDONLY, 0).unwrap();
        assert!(fds_to_close(&open_fds(), &[]).contains(&fd.as_raw_fd()));
        assert!(!fds_to_close(&open_fds(), &[fd.as_raw_fd()]).contains(&fd.as_raw_fd()));
    }

    /// One `--call=NAME=RULE` as xdg-dbus-proxy reads it (dbus-proxy.c
    /// parse_generic_args, flatpak-proxy.c filter_new_from_rule): (name,
    /// name is a subtree, interface, member, path, path is a subtree).
    type Rule = (String, bool, Option<String>, Option<String>, Option<String>, bool);

    fn parse_call(arg: &str) -> Rule {
        let rest = arg.strip_prefix("--call=").expect("a --call rule");
        let (name, rule) = rest.split_once('=').expect("NAME=RULE");
        let (name, name_sub) = match name.strip_suffix(".*") {
            Some(n) => (n.to_string(), true),
            None => (name.to_string(), false),
        };
        let (method, path) = match rule.split_once('@') {
            Some((m, p)) if !p.is_empty() => (m, Some(p)),
            Some((m, _)) => (m, None),
            None => (rule, None),
        };
        let (path, path_sub) = match path {
            Some(p) => match p.strip_suffix("/*") {
                Some(q) => (Some(q.to_string()), true),
                None => (Some(p.to_string()), false),
            },
            None => (None, false),
        };
        let (iface, member) = if method.is_empty() || method.starts_with('*') {
            (None, None)
        } else {
            match method.rsplit_once('.') {
                Some((i, "*")) => (Some(i.to_string()), None),
                Some((i, m)) => (Some(i.to_string()), Some(m.to_string())),
                None => (Some(method.to_string()), None),
            }
        };
        (name, name_sub, iface, member, path, path_sub)
    }

    /// Whether xdg-dbus-proxy passes a method call to `dest` (a well-known
    /// name) under these `--call` rules (flatpak_proxy_client_get_max_policy_and_matched,
    /// filter_matches; no --talk/--own for the name).
    fn proxy_passes(rules: &[String], dest: &str, path: &str, iface: Option<&str>, member: &str) -> bool {
        rules.iter().map(|r| parse_call(r)).any(|(n, sub, ri, rm, rp, rpsub)| {
            let name_ok = if sub {
                dest.starts_with(&format!("{}.", n))
            } else {
                dest == n
            };
            let path_ok = match &rp {
                None => true,
                Some(p) if rpsub => path == p || path.starts_with(&format!("{}/", p)),
                Some(p) => path == p,
            };
            name_ok
                && path_ok
                && ri.as_deref().map_or(true, |i| Some(i) == iface)
                && rm.as_deref().map_or(true, |m| m == member)
        })
    }

    /// Today's rules for the existing tests: Spawn reachable.
    fn pa(dl: bool) -> PortalAccess {
        PortalAccess {
            dynamic_launcher: dl,
            spawn: true,
        }
    }

    const DESKTOP: &str = "org.freedesktop.portal.Desktop";
    const P: &str = "/org/freedesktop/portal/desktop";
    const DL: &str = "org.freedesktop.portal.DynamicLauncher";

    #[test]
    fn portal_rules_opted_in_are_flatpaks() {
        assert_eq!(portal_call_rules(pa(true)), ["--call=org.freedesktop.portal.*=*"]);
        let r = portal_call_rules(pa(true));
        for m in [
            "PrepareInstall",
            "Install",
            "Launch",
            "RequestInstallToken",
            "Uninstall",
        ] {
            assert!(proxy_passes(&r, DESKTOP, P, Some(DL), m));
        }
    }

    #[test]
    fn portal_rules_deny_dynamic_launcher() {
        let r = portal_call_rules(pa(false));
        assert!(!r.iter().any(|a| a.contains("DynamicLauncher")), "{:?}", r);
        assert!(!r.contains(&"--call=org.freedesktop.portal.*=*".to_string()));
        for m in [
            "PrepareInstall",
            "RequestInstallToken",
            "Install",
            "Uninstall",
            "Launch",
            "GetDesktopEntry",
            "GetIcon",
        ] {
            assert!(!proxy_passes(&r, DESKTOP, P, Some(DL), m), "{}", m);
            // also without an interface, and through any path
            assert!(!proxy_passes(&r, DESKTOP, P, None, m), "{}", m);
            assert!(!proxy_passes(&r, DESKTOP, "/", Some(DL), m), "{}", m);
        }
        // every rule is one xdg-dbus-proxy parses as an interface rule on
        // the portal names, or a whole other service by its exact name
        for a in &r {
            let (n, sub, i, m, p, _) = parse_call(a);
            assert!(m.is_none() && p.is_none(), "{}", a);
            if sub {
                assert_eq!(n, "org.freedesktop.portal", "{}", a);
                assert!(i.is_some(), "{}", a);
            } else {
                assert!(
                    (PORTAL_OTHER_SERVICES.contains(&n.as_str()) || n == FLATPAK_PORTAL) && n != DESKTOP && i.is_none(),
                    "{}",
                    a
                );
            }
        }
    }

    /// The portal allow-list follows the host's xdg-desktop-portal: an
    /// interface newer than `PORTAL_INTERFACES` (upstream's next release
    /// adds `org.freedesktop.portal.experimental.Credential`) is allowed as
    /// under Flatpak, instead of `AccessDenied` while its `version`
    /// property says it exists. DynamicLauncher stays denied, whatever the
    /// host's directory holds.
    #[test]
    fn portal_rules_follow_the_hosts_portal_interfaces() {
        let tmp = std::env::temp_dir().join(format!("flatnix-portal-ifaces-{}", std::process::id()));
        let d = tmp.join("share/dbus-1/interfaces");
        std::fs::create_dir_all(&d).unwrap();
        for f in [
            "org.freedesktop.portal.FileChooser.xml",
            "org.freedesktop.portal.DynamicLauncher.xml",
            // flatpak installs its portal's interface next to the others
            "org.freedesktop.portal.Flatpak.xml",
            "org.freedesktop.portal.experimental.Credential.xml",
            "org.freedesktop.portal.Speech.xml",
            "org.freedesktop.impl.portal.FileChooser.xml",
            "org.freedesktop.portal.xml",
            "org.freedesktop.portal.Bad=x@y.xml",
            "org.freedesktop.portal.9bad.xml",
            "org.freedesktop.portal.NotXml.txt",
        ] {
            std::fs::write(d.join(f), "").unwrap();
        }
        let ctx = Context::new();
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        px.portal_interface_dirs = vec![d.to_string_lossy().into_owned(), "/nonexistent".into()];
        px.add_session_filters(&ctx, "org.example.App", pa(false)).unwrap();
        let r: Vec<String> = px.args.into_iter().filter(|a| a.starts_with("--call=")).collect();
        let cred = "org.freedesktop.portal.experimental.Credential";
        assert!(proxy_passes(&r, DESKTOP, P, Some(cred), "CreateCredential"), "{:?}", r);
        assert!(proxy_passes(
            &r,
            DESKTOP,
            P,
            Some("org.freedesktop.portal.Speech"),
            "Speak"
        ));
        // each new interface once, the listed ones not again
        assert_eq!(r.iter().filter(|a| a.contains("FileChooser")).count(), 1);
        assert_eq!(r.iter().filter(|a| a.contains(cred)).count(), 1);
        // never DynamicLauncher, a backend interface, an invalid name or a
        // call without an interface
        for m in ["PrepareInstall", "Install", "Launch"] {
            assert!(!proxy_passes(&r, DESKTOP, P, Some(DL), m), "{}", m);
            assert!(!proxy_passes(&r, DESKTOP, P, None, m), "{}", m);
        }
        assert!(!r
            .iter()
            .any(|a| a.contains("DynamicLauncher") || a.contains("impl.portal")));
        assert!(!r
            .iter()
            .any(|a| a.contains("Bad") || a.contains("9bad") || a.contains("NotXml")));
        assert!(!r.contains(&"--call=org.freedesktop.portal.*=org.freedesktop.portal.*".to_string()));
        // the Flatpak portal's own interface stays out: Spawn is withheld
        // for spawn = none (security-tradeoffs.md 3.3) whatever the host
        // installs
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        px.portal_interface_dirs = vec![d.to_string_lossy().into_owned()];
        px.add_session_filters(&ctx, "org.example.App", no_spawn(false))
            .unwrap();
        for m in ["Spawn", "SpawnSignal"] {
            assert!(
                !proxy_allows(&px.args, &[FLATPAK_PORTAL], FP_PATH, Some(FLATPAK_PORTAL), m),
                "{} {:?}",
                m,
                px.args
            );
        }
        assert!(proxy_allows(&px.args, &[DESKTOP], P, Some(cred), "CreateCredential"));
        // with the opt-in, Flatpak's single rule, nothing added
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        px.portal_interface_dirs = vec![d.to_string_lossy().into_owned()];
        px.add_session_filters(&ctx, "org.example.App", pa(true)).unwrap();
        assert!(!px.args.iter().any(|a| a.contains(cred)));
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn portal_rules_keep_other_portals() {
        let r = portal_call_rules(pa(false));
        let req = "/org/freedesktop/portal/desktop/request/1_23/t";
        let ses = "/org/freedesktop/portal/desktop/session/1_23/t";
        for (iface, member, path) in [
            ("org.freedesktop.portal.Background", "RequestBackground", P),
            ("org.freedesktop.portal.Background", "SetStatus", P),
            ("org.freedesktop.portal.OpenURI", "OpenURI", P),
            ("org.freedesktop.portal.Settings", "ReadOne", P),
            ("org.freedesktop.portal.FileChooser", "OpenFile", P),
            ("org.freedesktop.portal.Notification", "AddNotification", P),
            ("org.freedesktop.portal.ScreenCast", "CreateSession", P),
            ("org.freedesktop.portal.Usb", "EnumerateDevices", P),
            ("org.freedesktop.portal.Request", "Close", req),
            ("org.freedesktop.portal.Session", "Close", ses),
            // version discovery of every portal, DynamicLauncher's too
            ("org.freedesktop.DBus.Properties", "Get", P),
            ("org.freedesktop.DBus.Properties", "GetAll", P),
            ("org.freedesktop.DBus.Introspectable", "Introspect", P),
            ("org.freedesktop.DBus.Introspectable", "Introspect", "/"),
            ("org.freedesktop.DBus.Peer", "Ping", P),
        ] {
            assert!(
                proxy_passes(&r, DESKTOP, path, Some(iface), member),
                "{}.{}",
                iface,
                member
            );
        }
        // the document and Flatpak portals, and the other services of the
        // namespace, as in Flatpak
        assert!(proxy_passes(
            &r,
            "org.freedesktop.portal.Documents",
            "/org/freedesktop/portal/documents",
            Some("org.freedesktop.portal.Documents"),
            "GetMountPoint"
        ));
        assert!(proxy_passes(
            &r,
            "org.freedesktop.portal.Flatpak",
            "/org/freedesktop/portal/Flatpak",
            Some("org.freedesktop.portal.Flatpak"),
            "Spawn"
        ));
        assert!(proxy_passes(
            &r,
            "org.freedesktop.portal.IBus",
            "/org/freedesktop/IBus",
            Some("org.freedesktop.IBus.Portal"),
            "CreateInputContext"
        ));
        // a portal interface on an unknown service of the namespace
        assert!(proxy_passes(
            &r,
            "org.freedesktop.portal.Example",
            "/x",
            Some("org.freedesktop.DBus.Properties"),
            "Get"
        ));
        // nothing outside the namespace
        assert!(!proxy_passes(
            &r,
            "org.freedesktop.portalx.Desktop",
            P,
            Some("org.freedesktop.portal.Settings"),
            "ReadOne"
        ));
        assert!(!proxy_passes(
            &r,
            "org.freedesktop.Flatpak",
            "/org/freedesktop/Flatpak/Development",
            Some("org.freedesktop.Flatpak.Development"),
            "HostCommand"
        ));
    }

    #[test]
    fn session_filters_follow_the_option() {
        let mut ctx = Context::new();
        ctx.session_bus.insert("org.example.Other".into(), Policy::Talk);
        for dl in [false, true] {
            let mut px = ProxyArgs::new(true, "/run/user/1000");
            px.add_session_filters(&ctx, "org.example.App", pa(dl)).unwrap();
            let mut want: Vec<String> = [
                "--filter",
                "--own=org.example.App.*",
                "--own=org.mpris.MediaPlayer2.org.example.App.*",
                "--talk=org.example.Other",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect();
            want.extend(portal_call_rules(pa(dl)));
            want.push("--broadcast=org.freedesktop.portal.*=@/org/freedesktop/portal/*".into());
            assert_eq!(px.args, want);
        }
    }

    /// One filter of xdg-dbus-proxy (0.1.9): (name, name is a subtree,
    /// policy, call rule). `--see/--talk/--own` carry no rule; `--call` and
    /// `--broadcast` rules are TALK filters (filter_new_from_rule), and only
    /// `--call` ones match method calls (`Some(Some(rule))`; a broadcast is
    /// `Some(None)`).
    type Filter = (String, bool, Policy, Option<Option<Rule>>);

    /// The filters of a proxy argv (dbus-proxy.c parse_generic_args).
    fn proxy_filters(args: &[String]) -> Vec<Filter> {
        let mut filters: Vec<Filter> = vec![];
        for a in args {
            if a.starts_with("--call=") {
                let r = parse_call(a);
                filters.push((r.0.clone(), r.1, Policy::Talk, Some(Some(r))));
                continue;
            }
            if let Some(rest) = a.strip_prefix("--broadcast=") {
                let name = rest.split_once('=').map_or(rest, |(n, _)| n);
                let (n, sub) = match name.strip_suffix(".*") {
                    Some(m) => (m.to_string(), true),
                    None => (name.to_string(), false),
                };
                filters.push((n, sub, Policy::Talk, Some(None)));
                continue;
            }
            for (flag, pol) in [
                ("--see=", Policy::See),
                ("--talk=", Policy::Talk),
                ("--own=", Policy::Own),
            ] {
                if let Some(n) = a.strip_prefix(flag) {
                    let (n, sub) = match n.strip_suffix(".*") {
                        Some(m) => (m.to_string(), true),
                        None => (n.to_string(), false),
                    };
                    filters.push((n, sub, pol, None));
                }
            }
        }
        filters
    }

    /// The highest policy any filter gives a well-known name, and the
    /// filters that match it (flatpak_proxy_client_get_max_policy_and_matched:
    /// the exact name, then each parent with subtree filters only).
    fn name_policy<'a>(filters: &'a [Filter], dest: &str) -> (Policy, Vec<&'a Filter>) {
        let mut max = Policy::None;
        let mut matched = vec![];
        let mut name = dest.to_string();
        let mut exact = true;
        loop {
            for f in filters.iter().filter(|f| f.0 == name && (exact || f.1)) {
                max = max.max(f.2);
                matched.push(f);
            }
            exact = false;
            match name.rfind('.') {
                Some(i) => name.truncate(i),
                None => break,
            }
        }
        (max, matched)
    }

    /// Whether xdg-dbus-proxy (0.1.9, flatpak-proxy.c) passes a method call
    /// to a destination that owns `owners` (one well-known name, or every
    /// name a unique name owns, whose rules it merges) under the whole
    /// session-bus argv `args`: `--see/--talk/--own` (all message types),
    /// `--call` (calls, TALK); policy < TALK is denied, OWN passes
    /// everything, TALK needs a matching TALK-or-better filter
    /// (flatpak_proxy_client_get_max_policy_and_matched, filter_matches).
    fn proxy_allows(args: &[String], owners: &[&str], path: &str, iface: Option<&str>, member: &str) -> bool {
        let filters = proxy_filters(args);
        let mut max = Policy::None;
        let mut matched = vec![];
        for dest in owners {
            let (p, m) = name_policy(&filters, dest);
            max = max.max(p);
            matched.extend(m);
        }
        if max < Policy::Talk {
            return false;
        }
        if max == Policy::Own {
            return true;
        }
        matched.iter().any(|f| {
            f.2 >= Policy::Talk
                && match &f.3 {
                    None => true,
                    Some(Some(r)) => rule_matches(r, path, iface, member),
                    Some(None) => false,
                }
        })
    }

    const SERVICE_UNKNOWN: &str = "org.freedesktop.DBus.Error.ServiceUnknown";
    const ACCESS_DENIED: &str = "org.freedesktop.DBus.Error.AccessDenied";

    /// The reply xdg-dbus-proxy (0.1.9) gives `RequestName(name)` (also
    /// `ReleaseName`, `ListQueuedOwners`) under the proxy argv `args`. The
    /// call needs OWN on its arg0 (flatpak-proxy.c:2222-2225,
    /// validate_arg0_name). Otherwise the call is hidden when the name's
    /// policy is below SEE, which a call to `org.freedesktop.DBus` answers
    /// with `ServiceUnknown`, or denied (`AccessDenied`) when the app may
    /// see the name (flatpak-proxy.c:2751-2815).
    fn proxy_request_name(args: &[String], name: &str) -> std::result::Result<(), &'static str> {
        match name_policy(&proxy_filters(args), name).0 {
            Policy::Own => Ok(()),
            p if p < Policy::See => Err(SERVICE_UNKNOWN),
            _ => Err(ACCESS_DENIED),
        }
    }

    /// `filter_matches` for one parsed `--call` rule (name already matched).
    fn rule_matches(r: &Rule, path: &str, iface: Option<&str>, member: &str) -> bool {
        let (_, _, ri, rm, rp, rpsub) = r;
        let path_ok = match rp {
            None => true,
            Some(p) if *rpsub => path == p || path.starts_with(&format!("{}/", p)),
            Some(p) => path == p,
        };
        path_ok && ri.as_deref().map_or(true, |i| Some(i) == iface) && rm.as_deref().map_or(true, |m| m == member)
    }

    fn session_args(ctx: &Context, app_id: &str, dl: bool) -> Vec<String> {
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        px.add_session_filters(ctx, app_id, pa(dl)).unwrap();
        px.args
    }

    /// Flatpak's session-bus proxy argv (flatpak 1.19.5, without
    /// `--sandbox`): flatpak_context_add_bus_filters (flatpak-context.c:3645-3699,
    /// the implicit `<appId>.*` and `org.mpris.MediaPlayer2.<appId>.*`
    /// owns, then every policy above none) and the portal rules of
    /// flatpak_run_add_session_dbus_args (flatpak-run-dbus.c:293-299).
    /// Written from Flatpak's source, not from flatnix's code, so that a
    /// change on either side shows up as a difference.
    fn flatpak_session_args(ctx: &Context, app_id: &str) -> Vec<String> {
        let mut v = vec![
            "--filter".to_string(),
            format!("--own={}.*", app_id),
            format!("--own=org.mpris.MediaPlayer2.{}.*", app_id),
        ];
        for (name, pol) in &ctx.session_bus {
            if *pol > Policy::None {
                v.push(format!("--{}={}", pol.as_str(), name));
            }
        }
        v.push("--call=org.freedesktop.portal.*=*".into());
        v.push("--broadcast=org.freedesktop.portal.*=@/org/freedesktop/portal/*".into());
        v
    }

    /// Names an app may try to own: its own and the MPRIS namespace, each
    /// grant, a name below it and the name above a wildcard, a tray item
    /// (`org.kde.StatusNotifierItem-<x>-<pid>`, the name KDE's
    /// StatusNotifierItem specification suggests), a host service, and the
    /// portals.
    fn probe_names(ctx: &Context, app_id: &str) -> Vec<String> {
        let mut v = vec![
            app_id.to_string(),
            format!("{}.X", app_id),
            format!("{}.StatusNotifierItem-2", app_id),
            format!("org.mpris.MediaPlayer2.{}", app_id),
            format!("org.mpris.MediaPlayer2.{}.X", app_id),
            format!("org.kde.StatusNotifierItem-{}-2", app_id),
            "org.kde.StatusNotifierItem-2-1".into(),
            "org.kde.StatusNotifierWatcher".into(),
            "org.kde.KWin".into(),
            "org.freedesktop.Flatpak".into(),
            DESKTOP.into(),
            MONITOR.into(),
        ];
        for name in ctx.session_bus.keys() {
            match name.strip_suffix(".*") {
                Some(p) => {
                    v.push(p.to_string());
                    v.push(format!("{}.X", p));
                    if let Some((parent, _)) = p.rsplit_once('.') {
                        v.push(parent.to_string());
                    }
                }
                None => {
                    v.push(name.clone());
                    v.push(format!("{}.X", name));
                }
            }
        }
        v
    }

    fn ctx_of(grants: &[(&str, Policy)]) -> Context {
        let mut ctx = Context::new();
        for (n, p) in grants {
            ctx.session_bus.insert(n.to_string(), *p);
        }
        ctx
    }

    #[test]
    fn request_name_model_is_the_proxys() {
        let a: Vec<String> = [
            "--filter",
            "--own=org.example.App.*",
            "--own=org.example.Exact",
            "--talk=org.example.Talk",
            "--see=org.example.See",
            "--call=org.example.Call=*",
            "--broadcast=org.example.Bc.*=@/x/*",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for (name, want) in [
            ("org.example.App", Ok(())),
            ("org.example.App.X.Y", Ok(())),
            ("org.example.Exact", Ok(())),
            ("org.example.Exact.X", Err(SERVICE_UNKNOWN)),
            ("org.example.Talk", Err(ACCESS_DENIED)),
            ("org.example.See", Err(ACCESS_DENIED)),
            ("org.example.Call", Err(ACCESS_DENIED)),
            ("org.example.Bc.X", Err(ACCESS_DENIED)),
            ("org.example.Other", Err(SERVICE_UNKNOWN)),
            ("org.example", Err(SERVICE_UNKNOWN)),
            ("org.example.AppX", Err(SERVICE_UNKNOWN)),
        ] {
            assert_eq!(proxy_request_name(&a, name), want, "{}", name);
        }
    }

    /// The Flathub permissions of an app that requests a tray item name
    /// outside its grants (com.protonvpn.www: its tray item is
    /// `org.kde.StatusNotifierItem-<id>-<pid>`, the PID 2 inside the
    /// sandbox). xdg-dbus-proxy hides the name, so `RequestName` fails with
    /// `ServiceUnknown`, in Flatpak exactly as in flatnix; the app's own
    /// names and a narrow `--own-name` grant work.
    #[test]
    fn tray_item_name_outside_the_grants_is_refused_as_in_flatpak() {
        let id = "com.protonvpn.www";
        let mut ctx = ctx_of(&[
            ("org.freedesktop.secrets", Policy::Talk),
            ("org.kde.StatusNotifierWatcher", Policy::Talk),
            ("proton.vpn.app.gtk", Policy::Own),
        ]);
        let sni = "org.kde.StatusNotifierItem-proton.vpn.app.gtk-2";
        let cases = [
            (sni, Err(SERVICE_UNKNOWN)),
            ("org.kde.StatusNotifierItem-com.protonvpn.www-2", Err(SERVICE_UNKNOWN)),
            ("org.kde.KWin", Err(SERVICE_UNKNOWN)),
            ("org.kde.StatusNotifierWatcher", Err(ACCESS_DENIED)),
            (DESKTOP, Err(ACCESS_DENIED)),
            ("com.protonvpn.www.StatusNotifierItem-2", Ok(())),
            ("org.mpris.MediaPlayer2.com.protonvpn.www.x", Ok(())),
            ("proton.vpn.app.gtk", Ok(())),
            ("proton.vpn.app.gtk.x", Err(SERVICE_UNKNOWN)),
        ];
        let fx = session_args(&ctx, id, false);
        let fp = flatpak_session_args(&ctx, id);
        for (name, want) in cases {
            assert_eq!(proxy_request_name(&fp, name), want, "Flatpak: {}", name);
            assert_eq!(proxy_request_name(&fx, name), want, "flatnix: {}", name);
        }
        // the fix an owner can configure (docs/troubleshooting.md): own the
        // app's tray item names, nothing else under org.kde
        let grant = ["--own-name=org.kde.StatusNotifierItem-proton.vpn.app.*"];
        ctx.merge(&crate::context::parse_finish_args(&grant).unwrap());
        let fx = session_args(&ctx, id, false);
        assert_eq!(proxy_request_name(&fx, sni), Ok(()));
        for name in [
            "org.kde.StatusNotifierItem-other-2",
            "org.kde.KWin",
            "org.kde.StatusNotifierItem-2-1",
        ] {
            assert_eq!(proxy_request_name(&fx, name), Err(SERVICE_UNKNOWN), "{}", name);
        }
        // no glob inside a name element: the proxy only knows `NAME.*`
        assert!(crate::context::parse_finish_args(&["--own-name=org.kde.StatusNotifierItem-*"]).is_err());
    }

    /// The bug class: the session proxy answers a bus-name request
    /// differently from Flatpak's. For contexts without portal names
    /// (whose grants flatnix lowers on purpose, `portal_grant_policy`),
    /// flatnix's argv is Flatpak's but for the portal call rules, and every
    /// probe name gets Flatpak's reply. tests/proxy-parity runs the same
    /// comparison over the whole Flathub database and against the real
    /// proxy.
    #[test]
    fn session_bus_names_are_flatpaks() {
        for (id, grants) in [
            (
                "com.protonvpn.www",
                &[
                    ("org.kde.StatusNotifierWatcher", Policy::Talk),
                    ("proton.vpn.app.gtk", Policy::Own),
                ][..],
            ),
            ("org.example.App", &[][..]),
            (
                "org.example.Tray",
                &[
                    ("org.kde.StatusNotifierItem-2-1", Policy::Own),
                    ("org.kde.*", Policy::See),
                ][..],
            ),
            (
                "io.example.Player",
                &[
                    ("org.mpris.MediaPlayer2.player.*", Policy::Own),
                    // not a SHARED_CONNECTIONS service, whose grants are
                    // narrowed on purpose (shared_connection_* tests)
                    ("org.freedesktop.secrets", Policy::Talk),
                ][..],
            ),
            (
                "io.example.Off",
                &[("org.example.Gone", Policy::None), ("com.example.*", Policy::Talk)][..],
            ),
        ] {
            let ctx = ctx_of(grants);
            let fx = session_args(&ctx, id, false);
            let fp = flatpak_session_args(&ctx, id);
            let strip = |v: &[String]| -> Vec<String> {
                let mut v: Vec<String> = v
                    .iter()
                    .filter(|a| !a.starts_with("--call=org.freedesktop.portal"))
                    .cloned()
                    .collect();
                v.sort();
                v
            };
            assert_eq!(strip(&fx), strip(&fp), "{}", id);
            for name in probe_names(&ctx, id) {
                assert_eq!(
                    proxy_request_name(&fx, &name),
                    proxy_request_name(&fp, &name),
                    "{}: RequestName({})",
                    id,
                    name
                );
            }
        }
    }

    const MONITOR: &str = "org.freedesktop.background.Monitor";

    #[test]
    fn name_covers_like_the_proxy() {
        assert!(name_covers("org.freedesktop.portal.Desktop", DESKTOP));
        assert!(name_covers("org.freedesktop.portal.Desktop.*", DESKTOP));
        assert!(name_covers("org.freedesktop.portal.*", DESKTOP));
        assert!(name_covers("org.freedesktop.*", DESKTOP));
        assert!(name_covers("org.*", MONITOR));
        assert!(name_covers("org.freedesktop.background.*", MONITOR));
        assert!(!name_covers("org.freedesktop.portal.Desktop2", DESKTOP));
        assert!(!name_covers("org.freedesktop.portal.Desk*", DESKTOP));
        assert!(!name_covers("org.freedesktop.port.*", DESKTOP));
        assert!(!name_covers("org.freedesktop.portal.Desktop.Foo.*", DESKTOP));
        assert!(!name_covers("org.freedesktop.portal.Documents", DESKTOP));
    }

    #[test]
    fn portal_grants_lowered_without_the_option() {
        // (an `own` grant of a portal name is refused outright:
        // own_grants_of_portal_and_a11y_names_are_refused)
        for (grant, pol) in [
            ("org.freedesktop.portal.Desktop", Policy::Talk),
            ("org.freedesktop.portal.*", Policy::Talk),
            ("org.freedesktop.*", Policy::Talk),
            ("org.freedesktop.background.Monitor", Policy::Talk),
            ("org.freedesktop.background.Monitor", Policy::Own),
            ("org.freedesktop.background.*", Policy::Talk),
        ] {
            let mut ctx = Context::new();
            ctx.session_bus.insert(grant.into(), pol);
            ctx.session_bus.insert("org.example.Other".into(), Policy::Talk);
            let a = session_args(&ctx, "org.example.App", false);
            let g = format!("={}", grant);
            assert!(a.contains(&format!("--see{}", g)), "{} {:?}", grant, a);
            assert!(
                !a.contains(&format!("--talk{}", g)) && !a.contains(&format!("--own{}", g)),
                "{}",
                grant
            );
            assert!(a.contains(&"--talk=org.example.Other".to_string()));
            // DynamicLauncher by either name, and by the unique name of the
            // connection that owns both, with or without an interface
            for owners in [&[DESKTOP][..], &[MONITOR][..], &[DESKTOP, MONITOR][..]] {
                for m in ["PrepareInstall", "Install", "Launch"] {
                    assert!(
                        !proxy_allows(&a, owners, P, Some(DL), m),
                        "{} {:?} {}",
                        grant,
                        owners,
                        m
                    );
                    assert!(!proxy_allows(&a, owners, P, None, m), "{} {:?} {}", grant, owners, m);
                }
            }
            // the other portals and the version property still work
            assert!(proxy_allows(
                &a,
                &[DESKTOP],
                P,
                Some("org.freedesktop.portal.Settings"),
                "ReadOne"
            ));
            assert!(proxy_allows(
                &a,
                &[DESKTOP],
                P,
                Some("org.freedesktop.DBus.Properties"),
                "Get"
            ));
            assert!(proxy_allows(
                &a,
                &[DESKTOP, MONITOR],
                P,
                Some("org.freedesktop.portal.OpenURI"),
                "OpenURI"
            ));
            assert!(proxy_allows(
                &a,
                &["org.example.Other"],
                "/",
                Some("org.example.Other"),
                "Do"
            ));
            // with the option, the grant is the profile's (but for a
            // wildcard over a SHARED_CONNECTIONS service, such as
            // org.freedesktop.*, which is narrowed for that reason)
            let a = session_args(&ctx, "org.example.App", true);
            let want = if shared_connection_services(grant).is_empty() {
                pol.as_str()
            } else {
                "see"
            };
            assert!(a.contains(&format!("--{}{}", want, g)), "{} {:?}", grant, a);
            assert!(proxy_allows(&a, &[DESKTOP], P, Some(DL), "Install"));
        }
    }

    #[test]
    fn other_grants_unchanged_without_the_option() {
        let mut ctx = Context::new();
        for (n, p) in [
            ("org.freedesktop.portal.Documents", Policy::Talk),
            ("org.freedesktop.portal.Fcitx", Policy::Talk),
            ("org.freedesktop.portalx.*", Policy::Talk),
            ("org.freedesktop.secrets", Policy::Talk),
            ("org.kde.*", Policy::Own),
            ("org.freedesktop.portal.Desktop", Policy::See),
            ("org.freedesktop.Notifications", Policy::None),
        ] {
            ctx.session_bus.insert(n.into(), p);
        }
        let a = session_args(&ctx, "org.example.App", false);
        for want in [
            "--talk=org.freedesktop.portal.Documents",
            "--talk=org.freedesktop.portal.Fcitx",
            "--talk=org.freedesktop.portalx.*",
            "--talk=org.freedesktop.secrets",
            "--own=org.kde.*",
            "--see=org.freedesktop.portal.Desktop",
        ] {
            assert!(a.contains(&want.to_string()), "{} {:?}", want, a);
        }
        assert!(!a.iter().any(|x| x.ends_with("=org.freedesktop.Notifications")));
        assert!(!proxy_allows(&a, &[DESKTOP], P, Some(DL), "Install"));
    }

    #[test]
    fn app_id_covering_the_portal_is_refused_without_the_option() {
        let ctx = Context::new();
        for id in ["org.freedesktop.portal.Desktop", "org.freedesktop.background"] {
            let mut px = ProxyArgs::new(true, "/run/user/1000");
            let e = px.add_session_filters(&ctx, id, pa(false)).unwrap_err();
            assert!(e.msg.contains("dynamicLauncher"), "{}", e.msg);
        }
        // with the option, an ID below the background monitor is accepted;
        // one in the portal namespace never is (no app may own a portal
        // name: own_grants_of_portal_and_a11y_names_are_refused)
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        px.add_session_filters(&ctx, "org.freedesktop.background", pa(true))
            .unwrap();
        for id in [
            "org.freedesktop.portal.Desktop",
            "org.freedesktop.portal.Example",
            "org.freedesktop.portal.Desktop2",
        ] {
            let mut px = ProxyArgs::new(true, "/run/user/1000");
            let e = px.add_session_filters(&ctx, id, pa(true)).unwrap_err();
            assert!(e.msg.contains("may not own"), "{}", e.msg);
        }
    }

    /// No layer may own a portal's, a portal backend's or the
    /// accessibility bus launcher's name (`refused_own_name`).
    #[test]
    fn own_grants_of_portal_and_a11y_names_are_refused() {
        // the implicit --own=<appId>.* of an explicit appId, and a grant
        // from any layer (user overrides included): the owner would answer
        // the launcher's document-portal and accessibility-bus queries
        for id in [
            "org.freedesktop.portal.Foo",
            "org.freedesktop.impl.portal.desktop.Foo",
            "org.a11y.Bus",
            "org.a11y.Bus.Foo",
        ] {
            for dl in [false, true] {
                let mut px = ProxyArgs::new(true, "/run/user/1000");
                let e = px.add_session_filters(&Context::new(), id, pa(dl)).unwrap_err();
                assert!(e.msg.contains("may not own"), "{}: {}", id, e.msg);
            }
        }
        for grant in [
            "org.freedesktop.portal.Documents",
            "org.freedesktop.portal.*",
            "org.freedesktop.impl.portal.desktop.gtk",
            "org.freedesktop.*",
            "org.a11y.Bus",
            "org.a11y.*",
        ] {
            for dl in [false, true] {
                let mut px = ProxyArgs::new(true, "/run/user/1000");
                let e = px
                    .add_session_filters(&ctx_of(&[(grant, Policy::Own)]), "org.example.App", pa(dl))
                    .unwrap_err();
                assert!(e.msg.contains("may not own"), "{}: {}", grant, e.msg);
            }
            // talk keeps its existing handling
            let a = session_args(&ctx_of(&[(grant, Policy::Talk)]), "org.example.App", true);
            assert!(
                proxy_request_name(&a, "org.freedesktop.portal.Documents").is_err(),
                "{}",
                grant
            );
        }
    }

    /// An app ID whose implicit `--own=<appId>.*` covers a name of a
    /// shared connection is refused, with or without dynamicLauncher (the
    /// implicit grants are not narrowed): the app would own, and so talk
    /// to, the whole connection.
    #[test]
    fn app_id_covering_a_shared_connection_is_refused() {
        let ctx = Context::new();
        for id in [
            "org.gnome.Mutter.IdleMonitor",
            "org.gnome.Shell.Screenshot",
            "org.gnome.Mutter.RemoteDesktop",
            "org.kde.klipper",
            "org.kde.kglobalaccel",
            "org.kde.plasmashell",
            "org.cinnamon.ScreenSaver",
            "org.cinnamon.Muffin",
            "com.canonical.Unity",
        ] {
            for dl in [false, true] {
                let mut px = ProxyArgs::new(true, "/run/user/1000");
                let e = px.add_session_filters(&ctx, id, pa(dl)).unwrap_err();
                assert!(e.msg.contains("appId"), "{}", e.msg);
            }
        }
        // a file manager under its own ID (a Flathub app) is not refused:
        // its own names are escape names, not shell names of the table
        for id in ["org.gnome.Nautilus", "org.Nemo", "org.xfce.Thunar"] {
            let mut px = ProxyArgs::new(true, "/run/user/1000");
            px.add_session_filters(&ctx, id, pa(false)).unwrap();
        }
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        let e = px
            .add_session_filters(&ctx, "org.freedesktop.FileManager1", pa(false))
            .unwrap_err();
        assert!(e.msg.contains("appId"), "{}", e.msg);
        // a sibling or a name below one is not covered
        for id in [
            "org.gnome.Mutter.IdleMonitor2",
            "org.kde.klipper.Plugin",
            "org.gnome.Extensions",
            "com.canonical.UnityApp",
        ] {
            let a = session_args(&ctx, id, false);
            for (conn, path) in OTHER_OBJECTS {
                for (iface, member) in OTHER_CALLS {
                    assert!(!proxy_allows(&a, conn, path, Some(iface), member), "{} {}", id, path);
                }
            }
        }
    }

    /// The well-known names one desktop process owns on its single session
    /// connection (gnome-shell 51.1 with mutter in-process; kwin_wayland
    /// 6.8.4 with KScreenLocker and kglobalacceld; plasmashell 6.8.4 with
    /// the task manager applet; cinnamon 6.8.4 with muffin), as
    /// xdg-dbus-proxy sees a destination: a call to any of them, or to the
    /// unique name, is checked against the rules of all of them.
    const GNOME_SHELL: &[&str] = &[
        "org.gnome.Shell",
        "org.gnome.Shell.Screenshot",
        "org.gnome.Shell.Introspect",
        "org.gnome.Mutter.RemoteDesktop",
        "org.gnome.Mutter.ScreenCast",
        "org.gnome.Mutter.IdleMonitor",
        "org.gnome.Mutter.DisplayConfig",
        "org.gtk.Notifications",
        "org.gnome.keyring.SystemPrompter",
        "org.gtk.MountOperationHandler",
    ];
    const KWIN: &[&str] = &[
        "org.kde.KWin",
        "org.freedesktop.ScreenSaver",
        "org.kde.screensaver",
        "org.kde.kglobalaccel",
        "org.kde.keyboard",
    ];
    const PLASMASHELL: &[&str] = &[
        "org.kde.plasmashell",
        "org.freedesktop.Notifications",
        "org.kde.JobViewServer",
        "org.kde.kuiserver",
        "org.kde.klipper",
        "com.canonical.Unity",
    ];
    const CINNAMON: &[&str] = &[
        "org.Cinnamon",
        "org.Cinnamon.LookingGlass",
        "org.cinnamon.ScreenSaver",
        "org.cinnamon.Screenshot",
        "org.cinnamon.Muffin.IdleMonitor",
        "org.cinnamon.Muffin.DisplayConfig",
        "org.cinnamon.Muffin.RemoteDesktop",
        "org.freedesktop.Notifications",
        "org.gtk.MountOperationHandler",
        "org.gnome.keyring.SystemPrompter",
        "org.gnome.Magnifier",
        "org.gnome.Panel",
    ];

    // file managers that serve org.freedesktop.FileManager1 on their
    // application's connection (nautilus src/nautilus-freedesktop-dbus.c
    // g_bus_own_name_on_connection; nemo src/nemo-freedesktop-dbus.c and
    // thunar thunar/thunar-application.c g_bus_own_name on the shared
    // session connection)
    const NAUTILUS: &[&str] = &["org.gnome.Nautilus", "org.freedesktop.FileManager1"];
    const NEMO: &[&str] = &["org.Nemo", "org.freedesktop.FileManager1"];
    const THUNAR: &[&str] = &[
        "org.xfce.Thunar",
        "org.xfce.FileManager",
        "org.freedesktop.FileManager1",
    ];

    /// (owners, path) of objects of each connection outside every
    /// narrowed service's paths.
    const OTHER_OBJECTS: &[(&[&str], &str)] = &[
        // FileOperations2 (copy and move any file), the GApplication
        (NAUTILUS, "/org/gnome/Nautilus/FileOperations2"),
        (NAUTILUS, "/org/gnome/Nautilus"),
        (NAUTILUS, "/"),
        // org.Nemo.FileOperations
        (NEMO, "/org/Nemo"),
        (NEMO, "/"),
        // org.xfce.FileManager (Execute, Launch, CopyTo), org.xfce.Trash,
        // org.xfce.Thunar
        (THUNAR, "/org/xfce/FileManager"),
        (THUNAR, "/org/xfce/Thunar"),
        (THUNAR, "/"),
        (GNOME_SHELL, "/"),
        (GNOME_SHELL, "/org/gnome/Shell"),
        (GNOME_SHELL, "/org/gnome/Mutter/RemoteDesktop"),
        (GNOME_SHELL, "/org/gnome/Mutter/RemoteDesktop/Session/u1"),
        (KWIN, "/"),
        (KWIN, "/KWin"),
        (PLASMASHELL, "/"),
        (PLASMASHELL, "/PlasmaShell"),
        (CINNAMON, "/"),
        (CINNAMON, "/org/Cinnamon"),
        (CINNAMON, "/org/cinnamon/Muffin/RemoteDesktop"),
    ];

    /// (interface, member) of the calls tried on `OTHER_OBJECTS`.
    const OTHER_CALLS: &[(&str, &str)] = &[
        ("org.freedesktop.DBus.Introspectable", "Introspect"),
        ("org.freedesktop.DBus.Properties", "GetAll"),
        ("org.example.Other", "Method"),
    ];

    /// A grant of a name that shares its connection with a desktop shell's
    /// own names (lib/data/escape-bus-names.json) reaches that connection
    /// only through the objects of the granted service, whether the call
    /// is addressed to the granted name, a sibling name or the unique name
    /// (xdg-dbus-proxy applies talk rights per connection).
    #[test]
    fn shared_connection_grants_reach_only_their_service() {
        /// (path, interface, member) of a call.
        type Call<'a> = (&'a str, &'a str, &'a str);
        // (grant, policy, owners, calls the grant is for)
        let cases: &[(&str, Policy, &[&str], &[Call])] = &[
            (
                "org.gnome.Mutter.IdleMonitor",
                Policy::Talk,
                GNOME_SHELL,
                &[
                    (
                        "/org/gnome/Mutter/IdleMonitor/Core",
                        "org.gnome.Mutter.IdleMonitor",
                        "GetIdletime",
                    ),
                    (
                        "/org/gnome/Mutter/IdleMonitor/Core",
                        "org.gnome.Mutter.IdleMonitor",
                        "AddIdleWatch",
                    ),
                    (
                        "/org/gnome/Mutter/IdleMonitor",
                        "org.freedesktop.DBus.ObjectManager",
                        "GetManagedObjects",
                    ),
                    (
                        "/org/gnome/Mutter/IdleMonitor/Core",
                        "org.freedesktop.DBus.Introspectable",
                        "Introspect",
                    ),
                ],
            ),
            (
                "org.gnome.Mutter.IdleMonitor.*",
                Policy::Talk,
                GNOME_SHELL,
                &[(
                    "/org/gnome/Mutter/IdleMonitor/Core",
                    "org.gnome.Mutter.IdleMonitor",
                    "GetIdletime",
                )],
            ),
            (
                "org.gnome.Mutter.DisplayConfig",
                Policy::Talk,
                GNOME_SHELL,
                &[(
                    "/org/gnome/Mutter/DisplayConfig",
                    "org.gnome.Mutter.DisplayConfig",
                    "GetCurrentState",
                )],
            ),
            (
                "org.gnome.Mutter.ScreenCast",
                Policy::Talk,
                GNOME_SHELL,
                &[
                    (
                        "/org/gnome/Mutter/ScreenCast",
                        "org.gnome.Mutter.ScreenCast",
                        "CreateSession",
                    ),
                    (
                        "/org/gnome/Mutter/ScreenCast/Session/u1",
                        "org.gnome.Mutter.ScreenCast.Session",
                        "Start",
                    ),
                ],
            ),
            (
                "org.gtk.Notifications",
                Policy::Talk,
                GNOME_SHELL,
                &[("/org/gtk/Notifications", "org.gtk.Notifications", "AddNotification")],
            ),
            (
                "org.gnome.keyring.SystemPrompter",
                Policy::Talk,
                GNOME_SHELL,
                &[(
                    "/org/gnome/keyring/Prompter",
                    "org.gnome.keyring.internal.Prompter",
                    "BeginPrompting",
                )],
            ),
            (
                "org.gtk.MountOperationHandler",
                Policy::Talk,
                GNOME_SHELL,
                &[(
                    "/org/gtk/MountOperationHandler",
                    "org.gtk.MountOperationHandler",
                    "AskPassword",
                )],
            ),
            (
                "org.freedesktop.ScreenSaver",
                Policy::Talk,
                KWIN,
                &[
                    ("/org/freedesktop/ScreenSaver", "org.freedesktop.ScreenSaver", "Inhibit"),
                    ("/ScreenSaver", "org.freedesktop.ScreenSaver", "GetActive"),
                    ("/ScreenSaver", "org.freedesktop.DBus.Introspectable", "Introspect"),
                ],
            ),
            (
                "org.kde.kglobalaccel",
                Policy::Talk,
                KWIN,
                &[
                    ("/kglobalaccel", "org.kde.KGlobalAccel", "doRegister"),
                    (
                        "/component/org_example_App",
                        "org.kde.kglobalaccel.Component",
                        "shortcutNames",
                    ),
                ],
            ),
            (
                "org.kde.keyboard",
                Policy::Talk,
                KWIN,
                &[("/Layouts", "org.kde.KeyboardLayouts", "getLayout")],
            ),
            (
                "org.freedesktop.Notifications",
                Policy::Talk,
                PLASMASHELL,
                &[
                    (
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                        "Notify",
                    ),
                    (
                        "/org/freedesktop/Notifications",
                        "org.freedesktop.Notifications",
                        "GetCapabilities",
                    ),
                ],
            ),
            (
                "org.freedesktop.Notifications",
                Policy::Own,
                PLASMASHELL,
                &[(
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    "Notify",
                )],
            ),
            (
                "org.kde.JobViewServer",
                Policy::Talk,
                PLASMASHELL,
                &[
                    ("/JobViewServer", "org.kde.JobViewServerV2", "requestView"),
                    (
                        "/org/kde/notificationmanager/jobs/JobView_1",
                        "org.kde.JobViewV3",
                        "update",
                    ),
                ],
            ),
            (
                "org.kde.klipper",
                Policy::Talk,
                PLASMASHELL,
                &[("/klipper", "org.freedesktop.DBus.Introspectable", "Introspect")],
            ),
            // the task manager applet registers it in plasmashell
            (
                "com.canonical.Unity",
                Policy::Talk,
                PLASMASHELL,
                &[("/Unity", "org.freedesktop.DBus.Introspectable", "Introspect")],
            ),
            // Cinnamon's internal screensaver (on by default)
            (
                "org.cinnamon.ScreenSaver",
                Policy::Talk,
                CINNAMON,
                &[
                    ("/org/cinnamon/ScreenSaver", "org.cinnamon.ScreenSaver", "GetActive"),
                    (
                        "/org/cinnamon/ScreenSaver",
                        "org.cinnamon.ScreenSaver",
                        "SimulateUserActivity",
                    ),
                ],
            ),
            (
                "org.cinnamon.Muffin.IdleMonitor",
                Policy::Talk,
                CINNAMON,
                &[(
                    "/org/cinnamon/Muffin/IdleMonitor/Core",
                    "org.cinnamon.Muffin.IdleMonitor",
                    "GetIdletime",
                )],
            ),
            (
                "org.freedesktop.Notifications",
                Policy::Talk,
                CINNAMON,
                &[(
                    "/org/freedesktop/Notifications",
                    "org.freedesktop.Notifications",
                    "Notify",
                )],
            ),
            (
                "org.gnome.Magnifier",
                Policy::Talk,
                CINNAMON,
                &[("/org/gnome/Magnifier", "org.gnome.Magnifier", "isActive")],
            ),
            (
                "org.freedesktop.FileManager1",
                Policy::Talk,
                NAUTILUS,
                &[
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItems",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowFolders",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItemProperties",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.DBus.Properties",
                        "GetAll",
                    ),
                ],
            ),
            (
                "org.freedesktop.FileManager1",
                Policy::Talk,
                NEMO,
                &[
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItems",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowFolders",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItemProperties",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.DBus.Properties",
                        "GetAll",
                    ),
                ],
            ),
            (
                "org.freedesktop.FileManager1",
                Policy::Talk,
                THUNAR,
                &[
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItems",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowFolders",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItemProperties",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.DBus.Properties",
                        "GetAll",
                    ),
                ],
            ),
            (
                "org.freedesktop.FileManager1",
                Policy::Own,
                NAUTILUS,
                &[
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItems",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowFolders",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.FileManager1",
                        "ShowItemProperties",
                    ),
                    (
                        "/org/freedesktop/FileManager1",
                        "org.freedesktop.DBus.Properties",
                        "GetAll",
                    ),
                ],
            ),
        ];
        for (grant, pol, conn, wanted) in cases {
            let mut ctx = Context::new();
            ctx.session_bus.insert(grant.to_string(), *pol);
            let a = session_args(&ctx, "org.example.App", false);
            // the destination as the app may address it: the granted name,
            // or the unique name (whose rules are those of all its names)
            let named: Vec<&str> = conn.iter().copied().filter(|n| name_covers(grant, n)).collect();
            assert!(!named.is_empty(), "{}", grant);
            for owners in [&named[..], *conn] {
                for ((econn, path), (iface, member)) in OTHER_OBJECTS
                    .iter()
                    .flat_map(|o| OTHER_CALLS.iter().map(move |c| (o, c)))
                {
                    if !std::ptr::eq(*econn, *conn) {
                        continue;
                    }
                    assert!(
                        !proxy_allows(&a, owners, path, Some(iface), member),
                        "{}={} reaches {}.{} at {} ({:?}): {:?}",
                        grant,
                        pol.as_str(),
                        iface,
                        member,
                        path,
                        owners,
                        a
                    );
                    assert!(!proxy_allows(&a, owners, path, None, member), "{} {}", grant, path);
                }
            }
            for (path, iface, member) in *wanted {
                assert!(
                    proxy_allows(&a, conn, path, Some(iface), member),
                    "{}={}: {}.{} at {}: {:?}",
                    grant,
                    pol.as_str(),
                    iface,
                    member,
                    path,
                    a
                );
            }
        }
    }

    /// Whether xdg-dbus-proxy (0.1.9) forwards a broadcast signal from a
    /// connection that owns `owners` to the app under the session-bus argv
    /// `args`: OWN passes it, TALK needs a matching `--talk`/`--own` or
    /// `--broadcast` filter (`--call` rules are for calls only).
    fn proxy_delivers_signal(args: &[String], owners: &[&str], path: &str, iface: &str, member: &str) -> bool {
        let mut max = Policy::None;
        let mut matched = false;
        for a in args {
            // (name, policy, whether the filter matches this signal)
            let (n, pol, m) = if let Some(r) = a.strip_prefix("--broadcast=") {
                let r = parse_call(&format!("--call={}", r));
                let m = rule_matches(&r, path, Some(iface), member);
                (format!("{}{}", r.0, if r.1 { ".*" } else { "" }), Policy::Talk, m)
            } else if let Some(r) = a.strip_prefix("--call=") {
                // raises the policy, but matches calls only
                (r.split_once('=').expect("NAME=RULE").0.to_string(), Policy::Talk, false)
            } else {
                let Some((flag, n)) = a.strip_prefix("--").and_then(|x| x.split_once('=')) else {
                    continue;
                };
                let Some(pol) = Policy::parse(flag) else { continue };
                (n.to_string(), pol, true)
            };
            if !owners.iter().any(|o| name_covers(&n, o)) {
                continue;
            }
            max = max.max(pol);
            matched |= pol >= Policy::Talk && m;
        }
        max == Policy::Own || (max == Policy::Talk && matched)
    }

    /// The narrowed services still get their own signals, and nothing else
    /// of the connection.
    #[test]
    fn shared_connection_grants_keep_their_signals() {
        for (grant, conn, path, iface, member) in [
            (
                "org.gnome.Mutter.IdleMonitor",
                GNOME_SHELL,
                "/org/gnome/Mutter/IdleMonitor/Core",
                "org.gnome.Mutter.IdleMonitor",
                "WatchFired",
            ),
            (
                "org.gnome.Mutter.DisplayConfig",
                GNOME_SHELL,
                "/org/gnome/Mutter/DisplayConfig",
                "org.gnome.Mutter.DisplayConfig",
                "MonitorsChanged",
            ),
            (
                "org.freedesktop.ScreenSaver",
                KWIN,
                "/org/freedesktop/ScreenSaver",
                "org.freedesktop.ScreenSaver",
                "ActiveChanged",
            ),
            (
                "org.kde.kglobalaccel",
                KWIN,
                "/component/org_example_App",
                "org.kde.kglobalaccel.Component",
                "globalShortcutPressed",
            ),
            (
                "org.freedesktop.Notifications",
                PLASMASHELL,
                "/org/freedesktop/Notifications",
                "org.freedesktop.Notifications",
                "ActionInvoked",
            ),
        ] {
            let mut ctx = Context::new();
            ctx.session_bus.insert(grant.into(), Policy::Talk);
            let a = session_args(&ctx, "org.example.App", false);
            assert!(
                proxy_delivers_signal(&a, conn, path, iface, member),
                "{} {}: {:?}",
                grant,
                member,
                a
            );
            // before: --talk delivered every signal of the connection
            assert!(
                !proxy_delivers_signal(&a, conn, "/org/example/Other", "org.example.Other", "Changed"),
                "{}",
                grant
            );
        }
    }

    /// A grant of the desktop process's own name, of a name
    /// below it or a wildcard over it is the whole connection, as written;
    /// grants of other names are untouched.
    #[test]
    fn shared_connection_explicit_and_unrelated_grants_unchanged() {
        for (grant, pol) in [
            ("org.gnome.Shell", Policy::Talk),
            ("org.gnome.Shell.Screenshot", Policy::Talk),
            ("org.gnome.Mutter.*", Policy::Talk),
            ("org.gnome.Mutter.RemoteDesktop", Policy::Talk),
            ("org.kde.*", Policy::Own),
            ("org.kde.KWin", Policy::Talk),
            ("org.kde.KWin.NightLight", Policy::Talk),
            ("org.kde.kwin.Other", Policy::Talk),
            ("org.kde.plasmashell", Policy::Talk),
            ("org.Cinnamon", Policy::Talk),
            ("org.Cinnamon.LookingGlass", Policy::Talk),
            ("org.cinnamon.Muffin.RemoteDesktop", Policy::Talk),
            ("org.gnome.ScreenSaver", Policy::Talk),
            ("org.freedesktop.secrets", Policy::Talk),
            ("org.kde.StatusNotifierWatcher", Policy::Talk),
            ("org.freedesktop.Notifications", Policy::See),
        ] {
            assert!(
                shared_connection_services(grant).is_empty() || pol < Policy::Talk,
                "{}",
                grant
            );
            let mut ctx = Context::new();
            ctx.session_bus.insert(grant.into(), pol);
            let a = session_args(&ctx, "org.example.App", false);
            assert!(
                a.contains(&format!("--{}={}", pol.as_str(), grant)),
                "{} {:?}",
                grant,
                a
            );
            assert!(
                !a.iter().any(|x| x.starts_with("--call=org.freedesktop.Notifications")),
                "{:?}",
                a
            );
        }
        // the shell's own name next to a narrowed one: the proxy merges the
        // rules of every name of the connection, so the whole connection
        let mut ctx = Context::new();
        ctx.session_bus
            .insert("org.gnome.Mutter.IdleMonitor".into(), Policy::Talk);
        ctx.session_bus.insert("org.gnome.Shell".into(), Policy::Talk);
        let a = session_args(&ctx, "org.example.App", false);
        assert!(proxy_allows(
            &a,
            GNOME_SHELL,
            "/org/gnome/Shell",
            Some("org.example.Other"),
            "Method"
        ));
    }

    /// A wildcard above a service is lowered to `see` as a whole (with a
    /// warning): xdg-dbus-proxy cannot except a name from a wildcard.
    #[test]
    fn shared_connection_wildcards_lowered() {
        for (grant, svcs) in [
            (
                "org.freedesktop.*",
                &[
                    "org.freedesktop.FileManager1",
                    "org.freedesktop.Notifications",
                    "org.freedesktop.ScreenSaver",
                    "org.freedesktop.a11y.Manager",
                    "org.freedesktop.impl.portal.desktop.plasmanotify",
                ][..],
            ),
            (
                "org.gtk.*",
                &["org.gtk.MountOperationHandler", "org.gtk.Notifications"][..],
            ),
            ("org.gnome.Mutter.IdleMonitor.*", &["org.gnome.Mutter.IdleMonitor"][..]),
        ] {
            assert_eq!(shared_connection_services(grant), svcs, "{}", grant);
            let mut ctx = Context::new();
            ctx.session_bus.insert(grant.into(), Policy::Talk);
            for dl in [false, true] {
                let a = session_args(&ctx, "org.example.App", dl);
                assert!(a.contains(&format!("--see={}", grant)), "{:?}", a);
                assert!(!a.contains(&format!("--talk={}", grant)), "{:?}", a);
                // the covered services keep their objects (also where the
                // portal rule lowers the same wildcard)
                for s in svcs {
                    assert_eq!(
                        a.iter().any(|x| x.starts_with(&format!("--call={}=", s))),
                        !shared_connection_rules(&[s]).is_empty(),
                        "{} {:?}",
                        s,
                        a
                    );
                }
            }
        }
    }

    /// The table: well-formed names and object paths, the same paths for a
    /// name in two processes, no path that reaches `OTHER_OBJECTS`, and
    /// shell names that lib/mkprofile never takes from Flathub.
    #[test]
    fn shared_connection_table() {
        // lib/data/escape-bus-names.json, which lib/mkprofile reads too
        let shell_py = crate::profile::escape_bus_names();
        assert!(shell_py.iter().any(|n| n == "org.gnome.Shell"), "{:?}", shell_py);
        // tests/proxy_parity.py's copy of the services, likewise
        if let Ok(py) = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/proxy_parity.py")) {
            let start = py
                .find("SHARED_SERVICE_NAMES = (")
                .expect("SHARED_SERVICE_NAMES in proxy_parity.py");
            let block = &py[start..start + py[start..].find("\n)\n").unwrap()];
            let mut got: Vec<&str> = block
                .lines()
                .map(str::trim)
                .filter(|l| l.starts_with('"'))
                .map(|l| l.trim_end_matches(',').trim_matches('"'))
                .collect();
            let mut want: Vec<&str> = SHARED_CONNECTIONS
                .iter()
                .flat_map(|c| c.services.iter().map(|s| s.0))
                .collect();
            got.sort_unstable();
            want.sort_unstable();
            want.dedup();
            assert_eq!(got, want, "tests/proxy_parity.py SHARED_SERVICE_NAMES");
        }
        let mut seen: Vec<(&str, &[&str])> = vec![];
        for c in SHARED_CONNECTIONS {
            for e in c.shell_names {
                assert!(
                    shell_py.iter().any(|n| n == e),
                    "{} ({}) is not in lib/data/escape-bus-names.json",
                    e,
                    c.process
                );
            }
            for (name, paths) in c.services {
                assert!(
                    crate::context::verify_dbus_name(name) && !name.contains('*'),
                    "{}",
                    name
                );
                assert!(
                    shared_connection_services(name).contains(name),
                    "{} is not narrowed",
                    name
                );
                if let Some((_, p)) = seen.iter().find(|(n, _)| n == name) {
                    assert_eq!(p, paths, "{}", name);
                }
                seen.push((name, paths));
                for p in *paths {
                    let base = p.strip_suffix("/*").unwrap_or(p);
                    assert!(
                        base.starts_with('/') && base.len() > 1 && !base.ends_with('/'),
                        "{} {}",
                        name,
                        p
                    );
                    assert!(!base.contains('*'), "{} {}", name, p);
                }
                let rules = shared_connection_rules(&[name]);
                assert_eq!(rules.len(), paths.len() * 2, "{} {:?}", name, rules);
                for (owners, path) in OTHER_OBJECTS {
                    let mut a = rules.clone();
                    a.push(format!("--see={}", name));
                    for (iface, member) in OTHER_CALLS {
                        assert!(
                            !proxy_allows(&a, owners, path, Some(iface), member) || !owners.contains(name),
                            "{} reaches {}",
                            name,
                            path
                        );
                    }
                }
            }
        }
    }

    const FP_PATH: &str = "/org/freedesktop/portal/Flatpak";

    fn no_spawn(dl: bool) -> PortalAccess {
        PortalAccess {
            dynamic_launcher: dl,
            spawn: false,
        }
    }

    fn fp_args(ctx: &Context, access: PortalAccess) -> Vec<String> {
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        px.add_session_filters(ctx, "org.example.App", access).unwrap();
        px.args
    }

    /// Spawn and SpawnSignal are denied by the proxy for spawn = none, with
    /// and without dynamicLauncher; the rest of the Flatpak portal and every
    /// other portal stay reachable.
    #[test]
    fn spawn_none_denies_spawn_at_the_proxy() {
        let ctx = Context::new();
        for dl in [false, true] {
            let a = fp_args(&ctx, no_spawn(dl));
            for m in ["Spawn", "SpawnSignal"] {
                assert!(
                    !proxy_allows(&a, &[FLATPAK_PORTAL], FP_PATH, Some(FLATPAK_PORTAL), m),
                    "dl={} {}",
                    dl,
                    m
                );
                assert!(
                    !proxy_allows(&a, &[FLATPAK_PORTAL], FP_PATH, None, m),
                    "dl={} {} no iface",
                    dl,
                    m
                );
                assert!(
                    !proxy_allows(&a, &[FLATPAK_PORTAL], "/", Some(FLATPAK_PORTAL), m),
                    "dl={} {} path",
                    dl,
                    m
                );
            }
            for (i, m, path) in [
                (FLATPAK_PORTAL, "CreateUpdateMonitor", FP_PATH),
                (
                    "org.freedesktop.portal.Flatpak.UpdateMonitor",
                    "Update",
                    "/org/freedesktop/portal/Flatpak/update_monitor/1_2/t",
                ),
                (
                    "org.freedesktop.portal.Flatpak.UpdateMonitor",
                    "Close",
                    "/org/freedesktop/portal/Flatpak/update_monitor/1_2/t",
                ),
                ("org.freedesktop.DBus.Properties", "Get", FP_PATH),
                ("org.freedesktop.DBus.Properties", "GetAll", FP_PATH),
                ("org.freedesktop.DBus.Introspectable", "Introspect", FP_PATH),
                ("org.freedesktop.DBus.Peer", "Ping", FP_PATH),
            ] {
                assert!(
                    proxy_allows(&a, &[FLATPAK_PORTAL], path, Some(i), m),
                    "dl={} {}.{}",
                    dl,
                    i,
                    m
                );
            }
            for (dest, i, m) in [
                (DESKTOP, "org.freedesktop.portal.OpenURI", "OpenURI"),
                (DESKTOP, "org.freedesktop.portal.Settings", "ReadOne"),
                (DESKTOP, "org.freedesktop.DBus.Properties", "Get"),
                (
                    "org.freedesktop.portal.Documents",
                    "org.freedesktop.portal.Documents",
                    "GetMountPoint",
                ),
                (
                    "org.freedesktop.portal.IBus",
                    "org.freedesktop.IBus.Portal",
                    "CreateInputContext",
                ),
            ] {
                assert!(
                    proxy_allows(&a, &[dest], P, Some(i), m),
                    "dl={} {} {}.{}",
                    dl,
                    dest,
                    i,
                    m
                );
            }
            // the two options compose: DynamicLauncher follows its own
            assert_eq!(proxy_allows(&a, &[DESKTOP], P, Some(DL), "Install"), dl);
            assert_eq!(proxy_allows(&a, &[DESKTOP, MONITOR], P, None, "Install"), dl);
            // no rule names the Flatpak portal's Spawn interface by subtree
            assert!(!a.contains(&"--call=org.freedesktop.portal.*=*".to_string()), "{:?}", a);
            // without dynamicLauncher the Flatpak interface is not allowed
            // on any other portal name (with it, the desktop portal gets `*`
            // by its name, as before; it does not implement Spawn)
            assert_eq!(proxy_allows(&a, &[DESKTOP], P, Some(FLATPAK_PORTAL), "Spawn"), dl);
        }
        // sandbox/all: today's rules
        for dl in [false, true] {
            let a = fp_args(&ctx, pa(dl));
            for m in ["Spawn", "SpawnSignal", "CreateUpdateMonitor"] {
                assert!(
                    proxy_allows(&a, &[FLATPAK_PORTAL], FP_PATH, Some(FLATPAK_PORTAL), m),
                    "dl={} {}",
                    dl,
                    m
                );
            }
        }
        assert_eq!(portal_call_rules(pa(true)), ["--call=org.freedesktop.portal.*=*"]);
        // dynamicLauncher without Spawn grants nothing outside the portal
        // namespace that dynamicLauncher with Spawn would not
        let a = fp_args(&ctx, no_spawn(true));
        assert!(!proxy_allows(&a, &[MONITOR], "/", Some("org.example.X"), "Y"));
    }

    #[test]
    fn spawn_none_lowers_grants_covering_the_flatpak_portal() {
        // (an `own` grant of a portal name is refused outright:
        // own_grants_of_portal_and_a11y_names_are_refused)
        for (grant, pol) in [
            ("org.freedesktop.portal.Flatpak", Policy::Talk),
            ("org.freedesktop.portal.*", Policy::Talk),
            ("org.freedesktop.*", Policy::Talk),
        ] {
            let mut ctx = Context::new();
            ctx.session_bus.insert(grant.into(), pol);
            for dl in [false, true] {
                let a = fp_args(&ctx, no_spawn(dl));
                assert!(a.contains(&format!("--see={}", grant)), "{} {:?}", grant, a);
                assert!(
                    !proxy_allows(&a, &[FLATPAK_PORTAL], FP_PATH, Some(FLATPAK_PORTAL), "Spawn"),
                    "{} dl={}",
                    grant,
                    dl
                );
                assert!(proxy_allows(
                    &a,
                    &[FLATPAK_PORTAL],
                    FP_PATH,
                    Some("org.freedesktop.DBus.Properties"),
                    "Get"
                ));
                let a = fp_args(&ctx, pa(dl));
                // with Spawn the Flatpak-only grant is kept; a grant that
                // also covers the desktop portal follows dynamicLauncher, and
                // one that covers a shared connection's service is narrowed
                // (shared_connection_policy) whatever the portal options
                if (grant == "org.freedesktop.portal.Flatpak" || dl) && shared_connection_services(grant).is_empty() {
                    assert!(
                        a.contains(&format!("--{}={}", pol.as_str(), grant)),
                        "{} dl={} {:?}",
                        grant,
                        dl,
                        a
                    );
                }
            }
        }
        // a grant beside it is untouched
        let mut ctx = Context::new();
        ctx.session_bus
            .insert("org.freedesktop.portal.Fcitx".into(), Policy::Talk);
        let a = fp_args(&ctx, no_spawn(false));
        assert!(a.contains(&"--talk=org.freedesktop.portal.Fcitx".to_string()));
    }

    #[test]
    fn app_id_covering_the_flatpak_portal_is_refused_without_spawn() {
        let ctx = Context::new();
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        let e = px
            .add_session_filters(&ctx, FLATPAK_PORTAL, no_spawn(true))
            .unwrap_err();
        assert!(e.msg.contains("options.spawn"), "{}", e.msg);
        // with Spawn the ID is still a portal name, which no app may own
        // (own_grants_of_portal_and_a11y_names_are_refused); so is a sibling
        for (id, access) in [
            (FLATPAK_PORTAL, pa(false)),
            ("org.freedesktop.portal.Flatpak2", no_spawn(false)),
        ] {
            let mut px = ProxyArgs::new(true, "/run/user/1000");
            let e = px.add_session_filters(&ctx, id, access).unwrap_err();
            assert!(e.msg.contains("may not own"), "{}: {}", id, e.msg);
        }
        // an app ID that covers both portals names both options
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        let e = px
            .add_session_filters(&ctx, "org.freedesktop.portal", no_spawn(false))
            .unwrap_err();
        for want in ["options.dynamicLauncher", "options.spawn", DESKTOP, FLATPAK_PORTAL] {
            assert!(e.msg.contains(want), "{}: {}", want, e.msg);
        }
        let mut px = ProxyArgs::new(true, "/run/user/1000");
        let e = px
            .add_session_filters(&ctx, "org.freedesktop.portal", no_spawn(true))
            .unwrap_err();
        assert!(!e.msg.contains("dynamicLauncher"), "{}", e.msg);
        assert!(e.msg.contains("options.spawn"), "{}", e.msg);
    }

    /// The warning for a lowered grant names every option the grant needs.
    #[test]
    fn portal_grant_warning_names_every_option() {
        let w = lowered_grant_warning("org.freedesktop.portal.*", Policy::Talk, no_spawn(false)).unwrap();
        for want in [
            "--talk=org.freedesktop.portal.*",
            "--see=org.freedesktop.portal.*",
            DESKTOP,
            FLATPAK_PORTAL,
            "DynamicLauncher",
            "Spawn",
            "apps.<name>.dynamicLauncher = true",
            "apps.<name>.spawn = \"sandbox\" or \"all\"",
        ] {
            assert!(w.contains(want), "{}: {}", want, w);
        }
        let w = lowered_grant_warning("org.freedesktop.portal.*", Policy::Own, no_spawn(true)).unwrap();
        assert!(!w.contains("dynamicLauncher"), "{}", w);
        assert!(w.contains("apps.<name>.spawn"), "{}", w);
        let w = lowered_grant_warning("org.freedesktop.portal.Desktop", Policy::Talk, no_spawn(false)).unwrap();
        assert!(!w.contains("spawn"), "{}", w);
        assert!(lowered_grant_warning("org.freedesktop.portal.*", Policy::See, no_spawn(false)).is_none());
        assert!(lowered_grant_warning("org.freedesktop.portal.*", Policy::Talk, pa(true)).is_none());
    }

    /// A runtime dir whose `.dbus-proxy/<template>` path is exactly `len` bytes.
    fn rt_for_len(template: &str, len: usize) -> String {
        let fixed = "/.dbus-proxy/".len() + template.len();
        format!("/{}", "r".repeat(len - fixed - 1))
    }

    #[test]
    fn proxy_socket_path_limit_dry() {
        let t = "session-bus-proxy-XXXXXX";
        let mut px = ProxyArgs::new(true, &rt_for_len(t, util::UNIX_PATH_MAX));
        assert_eq!(
            px.create_socket(t, "{proxy:session}").unwrap().as_deref(),
            Some("{proxy:session}")
        );

        let rt = rt_for_len(t, util::UNIX_PATH_MAX + 1);
        let mut px = ProxyArgs::new(true, &rt);
        let e = px.create_socket(t, "{proxy:session}").unwrap_err();
        assert_eq!(e.code, util::EXIT_SETUP);
        assert!(e.msg.contains(&format!("{}/.dbus-proxy/{}", rt, t)), "{}", e.msg);
        assert!(e.msg.contains("XDG_RUNTIME_DIR"), "{}", e.msg);
    }

    #[test]
    fn a11y_bus_too_long_is_an_error() {
        let rt = rt_for_len("a11y-bus-proxy-XXXXXX", util::UNIX_PATH_MAX + 1);
        let mut bw = Bwrap::new(true);
        let mut px = ProxyArgs::new(true, &rt);
        let ctx = Context::new();
        let r = add_a11y_dbus_args(
            &mut bw,
            &mut px,
            &ctx,
            "org.example.App",
            Some("unix:path=/a11y".into()),
            false,
        );
        assert_eq!(r.unwrap_err().code, util::EXIT_SETUP);
        assert!(px.is_empty());

        let rt = rt_for_len("a11y-bus-proxy-XXXXXX", util::UNIX_PATH_MAX);
        let mut px = ProxyArgs::new(true, &rt);
        let r = add_a11y_dbus_args(
            &mut bw,
            &mut px,
            &ctx,
            "org.example.App",
            Some("unix:path=/a11y".into()),
            false,
        );
        assert!(r.unwrap());
        assert_eq!(px.args[1], "{proxy:a11y}");
    }

    #[test]
    fn too_long_removes_created_sockets() {
        let base = std::env::temp_dir().join(format!("fnx-px-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let rt = base.canonicalize().unwrap().to_str().unwrap().to_string();
        let short = "s-XXXXXX";
        if rt.len() + "/.dbus-proxy/".len() + short.len() > util::UNIX_PATH_MAX {
            let _ = std::fs::remove_dir_all(&base);
            crate::test_skip("TMPDIR itself is too long for unix socket paths");
            return;
        }
        let long = format!("{}-XXXXXX", "l".repeat(util::UNIX_PATH_MAX));
        let mut px = ProxyArgs::new(false, &rt);
        let first = px.create_socket(short, "").unwrap().unwrap();
        assert!(std::path::Path::new(&first).exists());
        assert!(px.create_socket(&long, "").is_err());
        assert!(!std::path::Path::new(&first).exists());
        assert!(px.created.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }
}
