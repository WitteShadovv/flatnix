// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `flatnix doctor`: checks the host for what flatnix needs and prints one
//! PASS, WARN, FAIL or SKIP line per item, each WARN and FAIL with its fix
//! (docs/troubleshooting.md, "Run flatnix doctor first").
//!
//! It only reads: sysctls and /proc, the LSMs' files in /sys, the session
//! bus's name lists, the compositor's list of globals, the portal
//! configuration files, the installed report and permission manifests.
//! The one thing it does is the user-namespace probe: a forked child
//! unshares a user and mount namespace and makes its mounts private,
//! exactly what bwrap needs, and exits. Nothing on the host changes and no app is started.
//!
//! Every probe reads the host through [`Host`], so the unit tests run each
//! one against a faked environment.

use std::collections::BTreeMap;
use std::net::SocketAddr;

use serde_json::Value;

use crate::run::{landlock, messages, userdirs, wayland, x11tcp};
use crate::util::one_line;

/// The outcome of one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Pass,
    /// Not applicable here (no Wayland session, no flatnix configuration
    /// installed).
    Skip,
    Warn,
    Fail,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Skip => "SKIP",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
        }
    }
}

/// One line of the output.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub status: Status,
    pub name: &'static str,
    pub detail: String,
    /// What to do about a WARN or FAIL.
    pub fix: Option<String>,
}

fn item(status: Status, name: &'static str, detail: impl Into<String>, fix: Option<String>) -> Item {
    Item {
        status,
        name,
        detail: detail.into(),
        fix,
    }
}

/// Whether a session-bus name has an owner or can be activated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameState {
    Running,
    Activatable,
    Missing,
}

/// The host as the probes see it.
pub trait Host {
    fn env(&self, key: &str) -> Option<String>;
    /// A file's text; `None` when it is missing or unreadable.
    fn read(&self, path: &str) -> Option<String>;
    fn is_socket(&self, path: &str) -> bool;
    /// The names in a directory, sorted; empty when it cannot be read.
    fn list_dir(&self, path: &str) -> Vec<String>;
    /// Seconds since the epoch.
    fn now(&self) -> u64;
    /// Create a user namespace and make mounts private in it, as bwrap
    /// does; `Err` names the step that failed.
    fn userns_probe(&self) -> Result<(), String>;
    fn landlock_abi(&self) -> Result<i32, i32>;
    fn kernel_release(&self) -> Option<String>;
    fn nodename(&self) -> String;
    /// The interfaces the compositor at `socket` offers.
    fn wayland_globals(&self, socket: &str) -> Result<Vec<String>, String>;
    /// A name on the session bus.
    fn bus_name(&self, name: &str) -> Result<NameState, String>;
    /// `(path, text)` of the installed report.json files (store files only).
    fn reports(&self) -> Vec<(String, String)>;
    /// `(path, text)` of the installed permission manifests (store files only).
    fn manifests(&self) -> Vec<(String, String)>;
    /// What `flatnix check` finds: unsandboxed copies that come first.
    fn shadows(&self) -> Vec<crate::inspect::Shadow>;
    /// The installed apps that lose files in a user directory, by app ID.
    fn lost_user_dirs(&self) -> Vec<(String, Vec<userdirs::Lost>)>;
    /// A file's modification time, seconds since the epoch.
    fn mtime(&self, path: &str) -> Option<u64>;
    /// The calling user's home directory in the user database (passwd).
    fn passwd_home(&self) -> Option<String>;
    /// The resolved path, when it exists.
    fn realpath(&self, path: &str) -> Option<String>;
}

/// The database age above which `flatnix doctor` warns, in days, when no
/// installed report carries the configured
/// `security.flatnix.databaseMaxAgeDays`: its default (docs/updates.md 1).
pub const DB_MAX_AGE_DAYS: u64 = 90;

/// Every check, in output order.
pub fn run(h: &dyn Host) -> Vec<Item> {
    let mut v = vec![
        userns(h),
        landlock_item(h),
        lsm_item(h),
        portal(h),
        portal_backend(h),
        wayland_item(h),
    ];
    v.extend(sockets(h));
    v.push(x11_tcp(h));
    v.push(database(h));
    v.push(spawn(h));
    v.extend(only_listed(h));
    v.push(desktop_components(h));
    v.push(shadows(h));
    v.push(old_overrides(h));
    v.push(user_dirs(h));
    v
}

/// The text of the items: one status line each, the fix indented below
/// it, and a count. A path in it may be an app's choice (util::one_line).
pub fn format(items: &[Item]) -> String {
    let mut out = String::new();
    let mut n: BTreeMap<Status, usize> = BTreeMap::new();
    for i in items {
        *n.entry(i.status).or_default() += 1;
        let detail = one_line(&i.detail);
        out.push_str(&format!("{}  {}: {}\n", i.status.label(), i.name, detail));
        if let Some(f) = &i.fix {
            out.push_str(&format!("      fix: {}\n", one_line(f)));
        }
    }
    let c = |s| n.get(&s).copied().unwrap_or(0);
    out.push_str(&format!(
        "\n{} passed, {} warnings, {} failed, {} skipped\n",
        c(Status::Pass),
        c(Status::Warn),
        c(Status::Fail),
        c(Status::Skip)
    ));
    out
}

/// A failed start the launcher kept a log of (run/advice.rs): in
/// `$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log`, one per app, the
/// last one; the runtime directory is emptied at logout.
#[derive(Debug, Clone, PartialEq)]
pub struct FailedStart {
    pub app_id: String,
    pub log: String,
    /// Seconds since the failed start, when the log's time is known.
    pub age: Option<u64>,
    /// The log's `try:` line, else how the app ended.
    pub advice: String,
}

/// The failed starts logged for this user, newest first.
pub fn failed_starts(h: &dyn Host) -> Vec<FailedStart> {
    let Some(rt) = h.env("XDG_RUNTIME_DIR").filter(|r| r.starts_with('/')) else {
        return vec![];
    };
    let dir = format!(
        "{}/{}/{}",
        rt.trim_end_matches('/'),
        crate::run::advice::LOG_DIR[0],
        crate::run::advice::LOG_DIR[1]
    );
    let mut v: Vec<FailedStart> = h
        .list_dir(&dir)
        .into_iter()
        .filter_map(|name| {
            let app_id = name
                .strip_suffix(".log")
                .filter(|id| crate::context::is_valid_app_id(id))?;
            let log = format!("{}/{}", dir, name);
            let text = h.read(&log)?;
            let first = text.lines().next()?;
            if !first.starts_with("flatnix-run ") || !first.ends_with(&format!(": failed start of {}", app_id)) {
                return None;
            }
            let line = |key: &str| {
                text.lines()
                    .take_while(|l| !l.starts_with("--- "))
                    .find_map(|l| l.strip_prefix(key))
                    .map(str::to_string)
            };
            let advice = match (line("try: "), line("end: ")) {
                (Some(t), _) => format!("try {}", t),
                (None, Some(e)) => format!("{}. No likely cause known", e),
                (None, None) => "no likely cause known".to_string(),
            };
            Some(FailedStart {
                app_id: app_id.to_string(),
                age: h.mtime(&log).map(|t| h.now().saturating_sub(t)),
                log,
                advice,
            })
        })
        .collect();
    v.sort_by_key(|f| (f.age.unwrap_or(u64::MAX), f.app_id.clone()));
    v
}

fn ago(secs: u64) -> String {
    match secs {
        0..=59 => format!("{} s ago", secs),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86399 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86400),
    }
}

/// The failed starts after the items: one line each with its advice, and
/// the log's path; nothing when there are none.
pub fn format_failed_starts(v: &[FailedStart]) -> String {
    if v.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\nRecent failed starts (the launcher's log of each app's last failed start. \
         `journalctl -t flatnix-run` has the rest):\n",
    );
    for f in v {
        match f.age {
            Some(a) => out.push_str(&format!("  {}, {}: {}\n", f.app_id, ago(a), f.advice)),
            None => out.push_str(&format!("  {}: {}\n", f.app_id, f.advice)),
        }
        out.push_str(&format!("      log: {}\n", f.log));
    }
    out
}

/// Whether any item failed (the exit status).
pub fn failed(items: &[Item]) -> bool {
    items.iter().any(|i| i.status == Status::Fail)
}

fn sysctl(h: &dyn Host, name: &str) -> Option<String> {
    h.read(&format!("/proc/sys/{}", name.replace('.', "/")))
        .map(|s| s.trim().to_string())
}

// ---------------------------------------------------------------------------
// user namespaces (docs/security-tradeoffs/01-kernel-surface.md 1.4)

const USERNS: &str = "user namespaces";

pub fn userns(h: &dyn Host) -> Item {
    let probe = h.userns_probe();
    let max = sysctl(h, "user.max_user_namespaces");
    let clone = sysctl(h, "kernel.unprivileged_userns_clone");
    let apparmor = sysctl(h, "kernel.apparmor_restrict_unprivileged_userns");
    let err = match probe {
        Ok(()) => return item(Status::Pass, USERNS, "unprivileged user namespaces work", None),
        Err(e) => e,
    };
    if max.as_deref() == Some("0") {
        return item(
            Status::Fail,
            USERNS,
            format!(
                "user.max_user_namespaces is 0, so bwrap cannot build a sandbox ({})",
                err
            ),
            Some(
                "NixOS: security.allowUserNamespaces = true. Elsewhere raise the sysctl \
                 user.max_user_namespaces above 0 (in /etc/sysctl.d/)"
                    .into(),
            ),
        );
    }
    if clone.as_deref() == Some("0") {
        return item(
            Status::Fail,
            USERNS,
            format!(
                "kernel.unprivileged_userns_clone is 0, so bwrap cannot build a sandbox ({})",
                err
            ),
            Some("set the sysctl kernel.unprivileged_userns_clone = 1 (in /etc/sysctl.d/)".into()),
        );
    }
    if apparmor.as_deref() == Some("1") {
        // the probe runs without an AppArmor profile; the store bwrap may
        // have one that allows userns, so this alone is not a failure
        return item(
            Status::Warn,
            USERNS,
            format!(
                "AppArmor restricts unprivileged user namespaces \
                 (kernel.apparmor_restrict_unprivileged_userns = 1, {}): bwrap works only with an \
                 AppArmor profile that allows userns",
                err
            ),
            Some(
                "set the sysctl kernel.apparmor_restrict_unprivileged_userns = 0, or give the store \
                 bwrap an AppArmor profile that allows userns (docs/security-tradeoffs/01-kernel-surface.md 1.4)"
                    .into(),
            ),
        );
    }
    item(
        Status::Fail,
        USERNS,
        format!("cannot create a usable user namespace: {}", err),
        Some(
            "check the sysctls user.max_user_namespaces and kernel.unprivileged_userns_clone, and any \
             container or outer sandbox this runs in"
                .into(),
        ),
    )
}

// ---------------------------------------------------------------------------
// Landlock (docs/security-tradeoffs/01-kernel-surface.md 1.2)

const LANDLOCK: &str = "Landlock";

pub fn landlock_item(h: &dyn Host) -> Item {
    let abi = h.landlock_abi();
    let release = h.kernel_release().unwrap_or_default();
    let lsm = h.read("/sys/kernel/security/lsm").map(|s| s.trim().to_string());
    let in_lsm = lsm.as_deref().map(|l| l.split(',').any(|m| m == "landlock"));
    if let Ok(a) = abi {
        if a >= landlock::MIN_ABI {
            return item(
                Status::Pass,
                LANDLOCK,
                format!("ABI {} (abstract-socket and signal scoping available)", a),
                None,
            );
        }
    }
    let lsm_note = match (&lsm, in_lsm) {
        (Some(l), Some(false)) => format!(". Landlock is not in the LSM list ({})", l),
        _ => String::new(),
    };
    if let Some(cause) = landlock::missing_cause(&release, abi) {
        let fix = if in_lsm == Some(false) || abi == Err(libc::EOPNOTSUPP) {
            "add landlock to the lsm= kernel parameter (NixOS: keep it in security.lsm) and reboot"
        } else {
            "boot a kernel with CONFIG_SECURITY_LANDLOCK, and do not run flatnix inside a sandbox that \
             blocks the Landlock syscalls"
        };
        return item(
            Status::Warn,
            LANDLOCK,
            format!("{}{}", cause, lsm_note),
            Some(fix.into()),
        );
    }
    let have = match abi {
        Ok(a) => format!("ABI {}", a),
        Err(_) => "not available".into(),
    };
    item(
        Status::Warn,
        LANDLOCK,
        format!(
            "{} on Linux {}: IPC scoping needs ABI {} (Linux {}.{}), so apps with the network reach the \
             host's abstract unix sockets, as under Flatpak{}",
            have,
            if release.is_empty() { "?" } else { release.trim() },
            landlock::MIN_ABI,
            landlock::MIN_KERNEL.0,
            landlock::MIN_KERNEL.1,
            lsm_note
        ),
        Some(format!(
            "boot Linux {}.{} or later with landlock in the LSM list (docs/security-tradeoffs/01-kernel-surface.md 1.2)",
            landlock::MIN_KERNEL.0,
            landlock::MIN_KERNEL.1
        )),
    )
}

// ---------------------------------------------------------------------------
// SELinux and AppArmor (docs/troubleshooting.md, "SELinux and AppArmor")
//
// Only kernel interfaces are read: the active LSMs, selinuxfs's `enforce`,
// AppArmor's module parameter and the calling process's own context in
// /proc/self/attr. Each may be missing (no securityfs, no selinuxfs, an
// older kernel without /proc/self/attr/<lsm>/): the item says what it could
// not read and never fails.

const LSM: &str = "Linux security modules";

/// The documentation of a confined SELinux login, where the policy decides
/// what bwrap may do.
pub const SELINUX_DOCS: &str = "https://github.com/WitteShadovv/nixos-selinux#confining-your-own-login";

/// SELinux's mode, from the text of `/sys/fs/selinux/enforce`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelinuxMode {
    Enforcing,
    Permissive,
}

pub fn selinux_mode(enforce: Option<&str>) -> Option<SelinuxMode> {
    match enforce.map(str::trim) {
        Some("1") => Some(SelinuxMode::Enforcing),
        Some("0") => Some(SelinuxMode::Permissive),
        _ => None,
    }
}

/// The type of an SELinux context (`user:role:type[:level]`, as
/// `/proc/self/attr/current` holds it, maybe with a trailing NUL); `None`
/// for anything else, such as an AppArmor label in the same file.
pub fn selinux_type(context: &str) -> Option<&str> {
    let c = context.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    let mut f = c.split(':');
    let (user, role, ty) = (f.next()?, f.next()?, f.next()?);
    let ok = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
    };
    (ok(user) && ok(role) && ok(ty)).then_some(ty)
}

/// Whether a process of that type is confined: every type but the
/// policy's unconfined ones (`unconfined_t`, and others named so). The
/// confined logins of the reference policy run in `user_t`, `staff_t`,
/// `guest_t` or `xguest_t`; an administrator's `sysadm_t` is confined too,
/// though far less.
pub fn is_confined_type(ty: &str) -> bool {
    !ty.split('_').any(|w| w == "unconfined")
}

/// The calling process's SELinux context: `/proc/self/attr/selinux/current`
/// where the kernel has it (several LSMs with contexts), else
/// `/proc/self/attr/current`, if it reads as an SELinux context.
pub fn own_selinux_context(read: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    ["/proc/self/attr/selinux/current", "/proc/self/attr/current"]
        .iter()
        .find_map(|p| read(p).filter(|c| selinux_type(c).is_some()))
        .map(|c| c.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string())
}

pub fn lsm_item(h: &dyn Host) -> Item {
    let list = h
        .read("/sys/kernel/security/lsm")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let active = |m: &str| list.as_deref().map(|l| l.split(',').any(|x| x == m));
    let mode = selinux_mode(h.read("/sys/fs/selinux/enforce").as_deref());
    let context = own_selinux_context(&|p| h.read(p));
    let aa_param = h
        .read("/sys/module/apparmor/parameters/enabled")
        .map(|s| s.trim().to_string());
    let apparmor = match (active("apparmor"), aa_param.as_deref()) {
        (Some(a), _) => Some(a),
        (None, Some("Y")) => Some(true),
        (None, Some(_)) => Some(false),
        (None, None) => None,
    };
    if list.is_none() && mode.is_none() && context.is_none() && apparmor.is_none() {
        return item(
            Status::Skip,
            LSM,
            "cannot read the active LSMs (/sys/kernel/security/lsm), SELinux's mode (/sys/fs/selinux/enforce) \
             or AppArmor's state",
            None,
        );
    }

    let mut parts = vec![];
    let ty = context.as_deref().and_then(selinux_type);
    let confined = ty.filter(|t| is_confined_type(t));
    match (mode, active("selinux")) {
        (Some(m), _) => parts.push(format!(
            "SELinux {}{}",
            if m == SelinuxMode::Enforcing {
                "enforcing"
            } else {
                "permissive"
            },
            match &context {
                Some(c) => format!(", this login runs in {}", c),
                None => String::new(),
            }
        )),
        (None, Some(true)) => {
            parts.push("SELinux is active, but its mode cannot be read (/sys/fs/selinux/enforce)".into())
        }
        (None, Some(false)) => parts.push("SELinux not active".into()),
        (None, None) => parts.push("SELinux not found".into()),
    }
    let aa_profile = h
        .read("/proc/self/attr/apparmor/current")
        .map(|s| s.trim_matches(|c: char| c == '\0' || c.is_whitespace()).to_string())
        .filter(|s| !s.is_empty());
    // AppArmor only when it is active: nothing to say otherwise
    if apparmor == Some(true) {
        parts.push(match aa_profile.as_deref() {
            Some(p) if p != "unconfined" => format!("AppArmor active, this login is confined by {}", p),
            _ => "AppArmor active".into(),
        });
    }
    let mut detail = parts.join(". ");
    if let Some(l) = &list {
        detail.push_str(&format!(" (LSMs: {})", l));
    }

    match (mode, confined) {
        (Some(SelinuxMode::Enforcing), Some(t)) => item(
            Status::Warn,
            LSM,
            format!(
                "{}. {} is a confined domain: the policy may refuse steps of bwrap's sandbox (its user \
                 namespace, the mounts in it: tmpfs, /proc, bind mounts, and --disable-userns's write to \
                 /proc/sys/user), and then apps fail at start",
                detail, t
            ),
            Some(format!(
                "nothing to do while apps start. If one fails, `sudo ausearch -m avc -c bwrap` or \
                 `sudo selinux-why` shows what was refused (see {})",
                SELINUX_DOCS
            )),
        ),
        _ => item(Status::Pass, LSM, detail, None),
    }
}

// ---------------------------------------------------------------------------
// portals

const PORTAL: &str = "xdg-desktop-portal";
const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_FIX: &str = "NixOS: xdg.portal.enable = true with a backend in xdg.portal.extraPortals. \
     Elsewhere install xdg-desktop-portal and the backend for your desktop";

pub fn portal(h: &dyn Host) -> Item {
    match h.bus_name(PORTAL_NAME) {
        Ok(NameState::Running) => item(Status::Pass, PORTAL, format!("{} is running", PORTAL_NAME), None),
        Ok(NameState::Activatable) => item(
            Status::Pass,
            PORTAL,
            format!(
                "{} is not running but starts on first use (D-Bus activation)",
                PORTAL_NAME
            ),
            None,
        ),
        Ok(NameState::Missing) => item(
            Status::Fail,
            PORTAL,
            format!(
                "no {} on the session bus: apps cannot open files through the document portal, \
                 nor use any other portal",
                PORTAL_NAME
            ),
            Some(PORTAL_FIX.into()),
        ),
        Err(e) => item(
            Status::Fail,
            PORTAL,
            format!("cannot reach the session bus: {}", e),
            Some("run flatnix doctor inside your desktop session (DBUS_SESSION_BUS_ADDRESS)".into()),
        ),
    }
}

fn split_list(s: &str, sep: char) -> Vec<String> {
    s.split(sep)
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect()
}

fn data_dirs(h: &dyn Host) -> Vec<String> {
    let mut v = vec![h
        .env("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}/.local/share", h.env("HOME").unwrap_or_default()))];
    v.extend(split_list(
        &h.env("XDG_DATA_DIRS")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/usr/local/share:/usr/share".into()),
        ':',
    ));
    v
}

fn config_dirs(h: &dyn Host) -> Vec<String> {
    let mut v = vec![h
        .env("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{}/.config", h.env("HOME").unwrap_or_default()))];
    v.extend(split_list(
        &h.env("XDG_CONFIG_DIRS")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into()),
        ':',
    ));
    v.push("/etc".into());
    v
}

const FILE_CHOOSER: &str = "org.freedesktop.impl.portal.FileChooser";

/// An installed backend (a `.portal` file).
struct Backend {
    /// The desktops in `UseIn=`, in lower case.
    use_in: Vec<String>,
    /// `Interfaces=` lists the file chooser. A backend for secrets or screen
    /// casts alone cannot be the default.
    file_chooser: bool,
    /// The gtk backend, which xdg-desktop-portal takes as a last resort.
    gtk: bool,
}

/// The installed backends by name, the `.portal` file's stem.
/// xdg-desktop-portal reads them from the directory in
/// `NIX_XDG_DESKTOP_PORTAL_DIR` (nixpkgs) or `XDG_DESKTOP_PORTAL_DIR`, else
/// from `<data dir>/xdg-desktop-portal/portals`.
fn backends(h: &dyn Host) -> BTreeMap<String, Backend> {
    let dirs: Vec<String> = match ["NIX_XDG_DESKTOP_PORTAL_DIR", "XDG_DESKTOP_PORTAL_DIR"]
        .iter()
        .find_map(|k| h.env(k).filter(|s| !s.is_empty()))
    {
        Some(d) => vec![d],
        None => data_dirs(h)
            .iter()
            .map(|d| format!("{}/xdg-desktop-portal/portals", d.trim_end_matches('/')))
            .collect(),
    };
    let mut out = BTreeMap::new();
    for d in dirs {
        for n in h.list_dir(&d) {
            let Some(stem) = n.strip_suffix(".portal") else {
                continue;
            };
            if out.contains_key(stem) {
                continue;
            }
            let text = h.read(&format!("{}/{}", d, n)).unwrap_or_default();
            let list = |key: &str| {
                text.lines()
                    .find_map(|l| {
                        Some(split_list(
                            l.trim().strip_prefix(key)?.trim_start().strip_prefix('=')?,
                            ';',
                        ))
                    })
                    .unwrap_or_default()
            };
            let b = Backend {
                use_in: list("UseIn").iter().map(|d| d.to_lowercase()).collect(),
                file_chooser: list("Interfaces").iter().any(|i| i == FILE_CHOOSER),
                gtk: list("DBusName") == ["org.freedesktop.impl.portal.desktop.gtk"],
            };
            out.insert(stem.to_string(), b);
        }
    }
    out
}

/// The `[preferred]` backends of a portals.conf, by interface or `default`.
type Preferred = BTreeMap<String, Vec<String>>;

/// The first `<desktop>-portals.conf` or `portals.conf`
/// xdg-desktop-portal would read, as `(path, preferred)`: the user's
/// configuration directory first, then XDG_CONFIG_DIRS, /etc and the data
/// directories, and in each the desktop files before `portals.conf`.
fn portal_config(h: &dyn Host, desktops: &[String]) -> Option<(String, Preferred)> {
    let mut dirs: Vec<String> = config_dirs(h);
    dirs.extend(data_dirs(h));
    let mut names: Vec<String> = desktops.iter().map(|d| format!("{}-portals.conf", d)).collect();
    names.push("portals.conf".into());
    // xdg-desktop-portal's load_config_directory: each directory in turn,
    // and in it the desktop files before portals.conf
    for d in &dirs {
        for n in &names {
            let p = format!("{}/xdg-desktop-portal/{}", d.trim_end_matches('/'), n);
            let Some(t) = h.read(&p) else { continue };
            let mut in_pref = false;
            let mut preferred = Preferred::new();
            for l in t.lines().map(str::trim) {
                if l.starts_with('[') {
                    in_pref = l == "[preferred]";
                } else if in_pref {
                    if let Some((k, v)) = l.split_once('=').filter(|_| !l.starts_with('#')) {
                        preferred.insert(k.trim_end().to_string(), split_list(v, ';'));
                    }
                }
            }
            return Some((p, preferred));
        }
    }
    None
}

const BACKEND: &str = "portal backend";

pub fn portal_backend(h: &dyn Host) -> Item {
    let desktops: Vec<String> = split_list(&h.env("XDG_CURRENT_DESKTOP").unwrap_or_default(), ':')
        .iter()
        .map(|d| d.to_lowercase())
        .collect();
    let installed = backends(h);
    let names: Vec<&str> = installed.keys().map(String::as_str).collect();
    let desk = if desktops.is_empty() {
        "an unnamed desktop ($XDG_CURRENT_DESKTOP is unset)".to_string()
    } else {
        desktops.join(":")
    };
    if installed.is_empty() {
        return item(
            Status::Fail,
            BACKEND,
            "no xdg-desktop-portal backend is installed (no .portal file)",
            Some(PORTAL_FIX.into()),
        );
    }
    let for_desktop = |b: &Backend| b.use_in.iter().any(|u| desktops.contains(u));
    let choosers = || installed.iter().filter(|(_, b)| b.file_chooser);
    let config_fix = |what: &str| match choosers().find(|(_, b)| for_desktop(b)).or_else(|| choosers().next()) {
        Some((name, _)) => format!(
            "{}: NixOS: xdg.portal.config.common.default = [ \"{}\" ] (or xdg.portal.config.<desktop>). \
             Elsewhere a portals.conf with [preferred] default={}",
            what, name, name
        ),
        None => format!("no installed backend offers a file chooser. {}", PORTAL_FIX),
    };
    if let Some((path, preferred)) = portal_config(h, &desktops) {
        let default = preferred.get("default").cloned().unwrap_or_default();
        // the line for the file chooser wins over the default
        let (key, chooser) = match preferred.get(FILE_CHOOSER) {
            Some(l) => (FILE_CHOOSER, l),
            None => ("default", &default),
        };
        // portals.conf(5): `none` provides no portal for the interface
        let none = |l: &[String]| l.iter().any(|b| b == "none");
        let one_of = |l: &[String]| {
            l.iter().any(|b| {
                installed
                    .get(b)
                    .map_or(b == "*" && choosers().next().is_some(), |b| b.file_chooser)
            })
        };
        // xdg-desktop-portal's find_portal_implementation: the line for the
        // interface, the default, UseIn=, the gtk backend. `none` ends it.
        let offered = !none(chooser)
            && (one_of(chooser)
                || !none(&default) && (one_of(&default) || choosers().any(|(_, b)| b.gtk || for_desktop(b))));
        if none(&default) && preferred.values().all(|l| l.is_empty() || none(l)) {
            return item(
                Status::Warn,
                BACKEND,
                format!(
                    "{} sets default=none and no backend for an interface, which turns the portals off (installed: {})",
                    path,
                    names.join(", ")
                ),
                Some(config_fix("name a backend")),
            );
        }
        let usable: Vec<&String> = default
            .iter()
            .filter(|b| matches!(b.as_str(), "*" | "none") || installed.contains_key(b.as_str()))
            .collect();
        if !offered && !chooser.is_empty() && (key == FILE_CHOOSER || !usable.is_empty()) {
            return item(
                Status::Warn,
                BACKEND,
                format!(
                    "{} sets {}={}, which offers no file chooser, so apps may not be able to open files \
                     (installed: {})",
                    path,
                    key,
                    chooser.join(";"),
                    names.join(", ")
                ),
                Some(config_fix(if key == FILE_CHOOSER {
                    "remove that line and name a backend with a file chooser"
                } else {
                    "name a backend with a file chooser"
                })),
            );
        }
        if !usable.is_empty() {
            return item(
                Status::Pass,
                BACKEND,
                format!(
                    "{} for {}: default={} (installed: {})",
                    path,
                    desk,
                    usable.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(";"),
                    names.join(", ")
                ),
                None,
            );
        }
        if default.is_empty() {
            // a file that names interfaces only (no default) still
            // configures the portal; the per-interface backends decide
            return item(
                Status::Pass,
                BACKEND,
                format!(
                    "{} for {} sets no default, so per-interface backends apply (installed: {})",
                    path,
                    desk,
                    names.join(", ")
                ),
                None,
            );
        }
        return item(
            Status::Warn,
            BACKEND,
            format!(
                "{} names {} as the default backend, which is not installed (installed: {})",
                path,
                default.join(";"),
                names.join(", ")
            ),
            Some(config_fix("name an installed backend")),
        );
    }
    let matching: Vec<&str> = installed
        .iter()
        .filter(|(_, b)| for_desktop(b))
        .map(|(n, _)| n.as_str())
        .collect();
    if !matching.is_empty() && choosers().any(|(_, b)| b.gtk || for_desktop(b)) {
        return item(
            Status::Pass,
            BACKEND,
            format!(
                "{} for {} (its UseIn=, without a portals.conf)",
                matching.join(", "),
                desk
            ),
            None,
        );
    }
    item(
        Status::Warn,
        BACKEND,
        format!(
            "backends installed ({}), but no portals.conf, and none with a file chooser declares {} in UseIn=: \
             xdg-desktop-portal may pick none",
            names.join(", "),
            desk
        ),
        Some(config_fix("choose one")),
    )
}

// ---------------------------------------------------------------------------
// Wayland security context (docs/security-tradeoffs/02-display.md 2.3)

const WAYLAND: &str = "Wayland security context";

pub fn wayland_item(h: &dyn Host) -> Item {
    let rt = h.env("XDG_RUNTIME_DIR").unwrap_or_default();
    let display = h.env("WAYLAND_DISPLAY").filter(|s| !s.is_empty());
    let Some(display) = display else {
        return item(
            Status::Skip,
            WAYLAND,
            "no Wayland session here ($WAYLAND_DISPLAY is unset)",
            None,
        );
    };
    let path = wayland::socket_path(&rt, &display);
    if !h.is_socket(&path) {
        return item(
            Status::Skip,
            WAYLAND,
            format!("no Wayland socket at {} ($WAYLAND_DISPLAY)", path),
            None,
        );
    }
    let globals = match h.wayland_globals(&path) {
        Ok(g) => g,
        Err(e) => {
            return item(
                Status::Warn,
                WAYLAND,
                format!("cannot query the compositor: {}", e),
                Some("run flatnix doctor inside your Wayland session".into()),
            )
        }
    };
    if globals.iter().any(|g| g == wayland::SECURITY_CONTEXT_GLOBAL) {
        return item(
            Status::Pass,
            WAYLAND,
            format!("the compositor offers {}", wayland::SECURITY_CONTEXT_GLOBAL),
            None,
        );
    }
    let privileged = wayland::privileged_globals(globals.iter().map(String::as_str));
    let fix = Some(
        "use a compositor that implements wp_security_context_v1. security.flatnix.wayland.securityContext \
         = \"require\" makes apps refuse to start without it (docs/security-tradeoffs/02-display.md 2.3)"
            .to_string(),
    );
    if privileged.is_empty() {
        return item(
            Status::Warn,
            WAYLAND,
            format!(
                "the compositor has no {}. Apps get the raw socket, which here offers no privileged \
                 global",
                wayland::SECURITY_CONTEXT_GLOBAL
            ),
            fix,
        );
    }
    item(
        Status::Warn,
        WAYLAND,
        format!(
            "the compositor has no {}. Apps get the raw socket, with {}",
            wayland::SECURITY_CONTEXT_GLOBAL,
            privileged.join(", ")
        ),
        fix,
    )
}

// ---------------------------------------------------------------------------
// sound sockets

const PIPEWIRE: &str = "PipeWire socket";
const PULSE: &str = "PulseAudio socket";

pub fn sockets(h: &dyn Host) -> Vec<Item> {
    let rt = h.env("XDG_RUNTIME_DIR").filter(|s| !s.is_empty());
    let Some(rt) = rt else {
        let why = "$XDG_RUNTIME_DIR is unset";
        let fix = Some("run flatnix doctor inside your login session".to_string());
        return vec![
            item(Status::Warn, PIPEWIRE, why, fix.clone()),
            item(Status::Warn, PULSE, why, fix),
        ];
    };
    let rt = rt.trim_end_matches('/').to_string();
    let pw_name = h
        .env("PIPEWIRE_REMOTE")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "pipewire-0".into());
    let pw = if pw_name.starts_with('/') {
        pw_name
    } else {
        format!("{}/{}", rt, pw_name)
    };
    let pw_item = if h.is_socket(&pw) {
        item(Status::Pass, PIPEWIRE, pw, None)
    } else {
        item(
            Status::Warn,
            PIPEWIRE,
            format!(
                "no socket at {}: screen casting and cameras through the portals do not work",
                pw
            ),
            Some("NixOS: services.pipewire.enable = true. Elsewhere start the PipeWire user service".into()),
        )
    };
    let pulse = match h.env("PULSE_SERVER").filter(|s| !s.is_empty()) {
        Some(s) => match s.strip_prefix("unix:") {
            Some(p) => Ok(p.to_string()),
            None => Err(s),
        },
        None => Ok(format!("{}/pulse/native", rt)),
    };
    let pulse_item = match pulse {
        Ok(p) if h.is_socket(&p) => item(Status::Pass, PULSE, p, None),
        Ok(p) => item(
            Status::Warn,
            PULSE,
            format!("no socket at {}: apps get no sound", p),
            Some(
                "NixOS: services.pipewire.pulse.enable = true (or PulseAudio). Elsewhere start \
                 pipewire-pulse or PulseAudio"
                    .into(),
            ),
        ),
        Err(s) => item(
            Status::Warn,
            PULSE,
            format!("PULSE_SERVER={} is not a unix socket: apps get no sound", s),
            Some("unset PULSE_SERVER, or point it at a unix: socket".into()),
        ),
    };
    vec![pw_item, pulse_item]
}

// ---------------------------------------------------------------------------
// X server on TCP (docs/security-tradeoffs/02-display.md 2.2)

const X11TCP: &str = "X server on TCP";

pub fn x11_tcp(h: &dyn Host) -> Item {
    let mut listeners: Vec<SocketAddr> = vec![];
    let mut read_any = false;
    for p in ["/proc/net/tcp", "/proc/net/tcp6"] {
        if let Some(t) = h.read(p) {
            read_any = true;
            for a in x11tcp::listeners(&t) {
                if !listeners.contains(&a) {
                    listeners.push(a);
                }
            }
        }
    }
    if !read_any {
        return item(Status::Skip, X11TCP, "cannot read /proc/net/tcp", None);
    }
    let tcp_display = x11tcp::local_tcp_display(h.env("DISPLAY").as_deref(), &h.nodename());
    let Some(e) = x11tcp::assess(
        false,
        true,
        &listeners,
        |n| h.is_socket(&format!("/tmp/.X11-unix/X{}", n)),
        tcp_display,
    ) else {
        return item(Status::Pass, X11TCP, "no listener on an X11 port (6000-6063)", None);
    };
    let list = |v: &[SocketAddr]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(", ");
    let fix = Some(
        "start the X server without -listen tcp, and avoid ssh -X/-Y forwarding into a session that \
         runs apps with the network (docs/apps.md, X11 over TCP)"
            .to_string(),
    );
    if !e.strong.is_empty() {
        item(
            Status::Warn,
            X11TCP,
            format!(
                "an X server listens on {}: every app with the network can reach it, whatever its x11 policy",
                list(&e.strong)
            ),
            fix,
        )
    } else {
        item(
            Status::Warn,
            X11TCP,
            format!(
                "something listens on the X11 port {}. If it is an X server, every app with the network \
                 can reach it",
                list(&e.weak)
            ),
            fix,
        )
    }
}

// ---------------------------------------------------------------------------
// the Flathub database (docs/updates.md 1)

const DATABASE: &str = "Flathub database";

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The day number of an RFC 3339 timestamp's date (`2026-12-14T07:41:51Z`).
pub fn date_days(ts: &str) -> Option<i64> {
    let d = ts.get(..10)?;
    let b = d.as_bytes();
    if b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = d[..4].parse().ok()?;
    let m: i64 = d[5..7].parse().ok()?;
    let dd: i64 = d[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&dd) {
        return None;
    }
    Some(days_from_civil(y, m, dd))
}

/// The configured `security.flatnix.databaseMaxAgeDays` as the reports carry
/// it (`database.age.maxDays`): Some(None) when the check is turned off,
/// None when no report says.
fn configured_max_age(reports: &[(String, String)]) -> Option<Option<u64>> {
    reports.iter().find_map(|(_, t)| {
        let v = serde_json::from_str::<Value>(t).ok()?;
        let age = v.get("database")?.get("age")?.as_object()?;
        let max = age.get("maxDays")?;
        Some(max.as_u64())
    })
}

pub fn database(h: &dyn Host) -> Item {
    let reports = h.reports();
    // the manifests' dbGenerated, else the reports' database.generated
    let mut found: Vec<(String, Option<String>)> = vec![];
    for (p, t) in h.manifests() {
        if let Ok(v) = serde_json::from_str::<Value>(&t) {
            found.push((p, v.get("dbGenerated").and_then(Value::as_str).map(String::from)));
        }
    }
    if found.is_empty() {
        for (p, t) in &reports {
            if let Ok(v) = serde_json::from_str::<Value>(t) {
                if let Some(db) = v.get("database").filter(|d| !d.is_null()) {
                    found.push((p.clone(), db.get("generated").and_then(Value::as_str).map(String::from)));
                }
            }
        }
    }
    if found.is_empty() {
        return item(
            Status::Skip,
            DATABASE,
            "no flatnix permission manifest or report is installed",
            None,
        );
    }
    let today = (h.now() / 86400) as i64;
    // the oldest dated database among the installed generations counts; a
    // database without a generation date (a custom one without
    // meta.generated) has no age to check
    let mut oldest: Option<(i64, String, String)> = None;
    let mut undated = None;
    for (p, g) in &found {
        let Some(days) = g.as_deref().and_then(date_days) else {
            undated.get_or_insert(p.clone());
            continue;
        };
        if oldest.as_ref().map_or(true, |(d, _, _)| days < *d) {
            oldest = Some((days, p.clone(), g.clone().unwrap_or_default()));
        }
    }
    let Some((days, path, gen)) = oldest else {
        return item(
            Status::Skip,
            DATABASE,
            format!(
                "the database of {} has no generation date (a custom database without meta.generated)",
                undated.unwrap_or_default()
            ),
            None,
        );
    };
    let age = (today - days).max(0) as u64;
    let date = gen.get(..10).unwrap_or(&gen).to_string();
    let max = configured_max_age(&reports).unwrap_or(Some(DB_MAX_AGE_DAYS));
    let Some(max) = max else {
        return item(
            Status::Pass,
            DATABASE,
            format!(
                "generated {} ({} days ago, {}), no age limit (databaseMaxAgeDays = null)",
                date, age, path
            ),
            None,
        );
    };
    if age > max {
        return item(
            Status::Warn,
            DATABASE,
            format!(
                "generated {} ({} days ago, more than {}, {}): new apps and permission changes on \
                 Flathub since then are missing",
                date, age, max, path
            ),
            Some("update flatnix (for a flake input: nix flake update flatnix) and rebuild (docs/updates.md 1)".into()),
        );
    }
    item(
        Status::Pass,
        DATABASE,
        format!("generated {} ({} days ago, {})", date, age, path),
        None,
    )
}

// ---------------------------------------------------------------------------
// Spawn next to a system Flatpak (docs/spawn.md 2.4)

const SPAWN: &str = "Spawn portal";

pub fn spawn(h: &dyn Host) -> Item {
    let mut spawn = None;
    for (p, t) in h.reports() {
        let Ok(v) = serde_json::from_str::<Value>(&t) else {
            continue;
        };
        if let Some(s) = v.get("spawn").filter(|s| s.is_object()) {
            spawn = Some((p, s.clone()));
            break;
        }
    }
    let Some((path, s)) = spawn else {
        return item(
            Status::Skip,
            SPAWN,
            "no installed flatnix report says how Spawn is wired",
            None,
        );
    };
    let available = s.get("available").and_then(Value::as_bool).unwrap_or(false);
    let status = s.get("status").and_then(Value::as_str).unwrap_or("?").to_string();
    if available {
        return item(Status::Pass, SPAWN, format!("Spawn: {}", status), None);
    }
    // the module turned Spawn off itself because services.flatpak is on
    // and nothing was chosen: the report's `spawn.yielded`
    // (`security.flatnix.spawn.yielded`, modules/nixos.nix `spawnYields`).
    // The status line is for people and is never parsed.
    if s.get("yielded").and_then(Value::as_bool) == Some(true) {
        return item(
            Status::Warn,
            SPAWN,
            format!(
                "Spawn: {} ({}): services.flatpak is enabled next to flatnix, so flatnix apps that start \
                 helpers through the Spawn portal fail",
                status, path
            ),
            Some(
                "set security.flatnix.spawn.interceptFlatpakPortal = true, or security.flatnix.spawn.enable = \
                 false to keep it off without the warning (docs/spawn.md 2.4)"
                    .into(),
            ),
        );
    }
    item(Status::Pass, SPAWN, format!("Spawn: {} (as configured)", status), None)
}

// ---------------------------------------------------------------------------
// onlyListedApps (docs/configuration.md, "Sandbox only some apps")

/// The user chose the mode, so it is no warning. `None`: it is off.
fn only_listed(h: &dyn Host) -> Option<Item> {
    let n = crate::inspect::left_alone(&h.reports())?;
    let detail = format!(
        "only the apps you list are sandboxed (onlyListedApps). Packages left alone: {}",
        n
    );
    Some(item(Status::Pass, "listed apps", detail, None))
}

// ---------------------------------------------------------------------------
// Desktop components (docs/security-tradeoffs/05-what-stays-unsandboxed.md
// 5.1): sandboxed by default, which may break a real panel or launcher;
// unsandboxed only with `desktopComponents = "unsandboxed"`.

const COMPONENTS: &str = "desktop components";

/// `key`'s entries in a report.json and in its appended sections (the Home
/// Manager users' reports): `(owner, name for exclude)`. No name with
/// onlyListedApps: evaluation warns about a listed app that `exclude` names.
fn report_components(v: &Value, key: &str, out: &mut Vec<(String, Option<String>)>) {
    for c in v.get(key).and_then(Value::as_array).into_iter().flatten() {
        let Some(owner) = c.get("owner").and_then(Value::as_str) else {
            continue;
        };
        let pname = c.get("pname").and_then(Value::as_str).unwrap_or(owner);
        let e = (
            owner.to_string(),
            v["onlyListedApps"].is_null().then(|| pname.to_string()),
        );
        if !out.contains(&e) {
            out.push(e);
        }
    }
    for s in v.get("sections").and_then(Value::as_array).into_iter().flatten() {
        if let Some(r) = s.get("report") {
            report_components(r, key, out);
        }
    }
}

pub fn desktop_components(h: &dyn Host) -> Item {
    let mut sandboxed = Vec::new();
    let mut unsandboxed = Vec::new();
    let mut any = false;
    for (_, t) in h.reports() {
        let Ok(v) = serde_json::from_str::<Value>(&t) else {
            continue;
        };
        any = true;
        report_components(&v, "sandboxedComponents", &mut sandboxed);
        report_components(&v, "unsandboxedComponents", &mut unsandboxed);
    }
    if !any {
        return item(Status::Skip, COMPONENTS, "no installed flatnix report", None);
    }
    let owners = |v: &[(String, Option<String>)]| v.iter().map(|(o, _)| o.as_str()).collect::<Vec<_>>().join(", ");
    let listed = |v: &[(String, Option<String>)]| v.iter().all(|(_, name)| name.is_none());
    if !unsandboxed.is_empty() {
        return item(
            Status::Warn,
            COMPONENTS,
            format!(
                "UNSANDBOXED by package-declared signals (desktopComponents = \"unsandboxed\"): {}",
                owners(&unsandboxed)
            ),
            Some(format!(
                "remove desktopComponents = \"unsandboxed\" and {}. `flatnix report` shows the evidence \
                 (docs/security-tradeoffs.md 5.1)",
                if listed(&unsandboxed) {
                    "take only the components you trust off the list of apps"
                } else {
                    "list only the components you trust in security.flatnix.exclude"
                }
            )),
        );
    }
    if !sandboxed.is_empty() {
        let names = sandboxed
            .iter()
            .filter_map(|(_, p)| Some(format!("\"{}\"", p.as_ref()?)))
            .collect::<Vec<_>>()
            .join(" ");
        let way_out = if listed(&sandboxed) {
            "take it off the list of apps".to_string()
        } else {
            format!(
                "list it in security.flatnix.exclude (exclude = [ {} ] for all of them)",
                names
            )
        };
        return item(
            Status::Warn,
            COMPONENTS,
            format!("sandboxed, they may not work: {}", owners(&sandboxed)),
            Some(format!(
                "if one is your panel, launcher or notification daemon and you trust it, {} and rebuild: it \
                 then runs unsandboxed. `flatnix report` shows the evidence (docs/security-tradeoffs.md 5.1)",
                way_out
            )),
        );
    }
    item(Status::Pass, COMPONENTS, "the installed reports list none", None)
}

// ---------------------------------------------------------------------------
// imperative installs (flatnix check)

const SHADOWS: &str = "unsandboxed copies";

pub fn shadows(h: &dyn Host) -> Item {
    let found = h.shadows();
    if found.is_empty() {
        return item(
            Status::Pass,
            SHADOWS,
            "no unsandboxed copy of a flatnix app or cli tool comes first on PATH, in XDG_DATA_DIRS or among the \
             session D-Bus services",
            None,
        );
    }
    let line = crate::inspect::format_check(&found[..1]);
    let first = line.trim_end();
    let more = if found.len() > 1 {
        format!(" (and {} more)", found.len() - 1)
    } else {
        String::new()
    };
    // a file in the user's data directory was written there, not installed
    let data = format!("{}/", data_dirs(h)[0].trim_end_matches('/'));
    let (own, installed): (Vec<_>, Vec<_>) = found.iter().partition(|s| s.first.starts_with(&data));
    let mut fix = vec![];
    if !installed.is_empty() {
        fix.push(
            "remove the imperative install (nix profile remove, nix-env -e) or the per-user package. \
             `flatnix check` lists every copy"
                .to_string(),
        );
    }
    if !own.is_empty() {
        let files: Vec<&str> = own.iter().map(|s| s.first.as_str()).collect();
        fix.push(format!(
            "remove {} from your data directory, or start the sandboxed program in its Exec=",
            files.join(", ")
        ));
    }
    item(
        Status::Fail,
        SHADOWS,
        format!("{}{}", first, more),
        Some(fix.join(". Also ")),
    )
}

// ---------------------------------------------------------------------------
// runtime override files where flatnix no longer reads them (run/mod.rs,
// user_overrides_dir and ignored_overrides_notice)

const OVERRIDES: &str = "runtime override files";

/// Override files in `$XDG_DATA_HOME/flatnix/overrides` when that is not
/// `<passwd home>/.local/share/flatnix/overrides`, the one directory the
/// launcher reads (flatnix up to 0.3.1 followed `$XDG_DATA_HOME`). A
/// launch says so only on stderr, which a desktop or portal launch does
/// not show; a restricting override left there no longer applies.
pub fn old_overrides(h: &dyn Host) -> Item {
    let abs = |v: Option<String>| v.filter(|s| s.starts_with('/'));
    let pw = abs(h.passwd_home());
    let Some(home) = abs(h.env("HOME")).or_else(|| pw.clone()) else {
        return item(Status::Skip, OVERRIDES, "no home directory", None);
    };
    let data = abs(h.env("XDG_DATA_HOME")).unwrap_or_else(|| format!("{}/.local/share", home.trim_end_matches('/')));
    let old = format!("{}/flatnix/overrides", data.trim_end_matches('/'));
    let new = pw.map(|p| format!("{}/.local/share/flatnix/overrides", p.trim_end_matches('/')));
    let same = |a: &str, b: &str| match (h.realpath(a), h.realpath(b)) {
        (Some(x), Some(y)) => x == y,
        _ => crate::util::canonicalize_filename(a) == crate::util::canonicalize_filename(b),
    };
    if new.as_deref().is_some_and(|n| same(n, &old)) {
        return item(
            Status::Pass,
            OVERRIDES,
            format!("{} is the user override directory flatnix reads", old),
            None,
        );
    }
    let found: Vec<String> = h
        .list_dir(&old)
        .into_iter()
        .filter(|n| n == "global" || crate::context::is_valid_app_id(n))
        .map(|n| format!("{}/{}", old, n))
        .collect();
    let reads = match &new {
        Some(n) => format!("only from {}", n),
        None => "only from /etc/flatnix/overrides here (the user database has no home directory)".into(),
    };
    if found.is_empty() {
        return item(
            Status::Pass,
            OVERRIDES,
            format!(
                "none in {}, which flatnix does not read. It reads the user's {}",
                old, reads
            ),
            None,
        );
    }
    item(
        Status::Warn,
        OVERRIDES,
        format!(
            "ignored: {}. flatnix reads the user's override files {}, whatever $XDG_DATA_HOME is, \
             so an override that restricts an app no longer applies",
            found.join(", "),
            reads
        ),
        Some(match &new {
            Some(n) => format!(
                "check that you wrote each file (an app that could write {} may have), then move it to {}. \
                 They are read only with security.flatnix.runtimeOverrides = true \
                 (docs/security-tradeoffs/04-identity-permissions-and-data.md 4.7)",
                old, n
            ),
            None => "give the user a home directory in the user database. Until then only \
                     /etc/flatnix/overrides is read"
                .into(),
        }),
    )
}

// ---------------------------------------------------------------------------
// user directories that an app may write to and does not get (run/userdirs.rs)

const USER_DIRS: &str = "user directories";

pub fn user_dirs(h: &dyn Host) -> Item {
    let (apps, lost): (Vec<String>, Vec<_>) = h.lost_user_dirs().into_iter().unzip();
    if apps.is_empty() {
        return item(
            Status::Pass,
            USER_DIRS,
            "no installed app loses the files that it saves in one that is turned on",
            None,
        );
    }
    let mut lost = lost.concat();
    lost.sort();
    lost.dedup();
    let (why, fix) = userdirs::explain(&lost);
    item(
        Status::Warn,
        USER_DIRS,
        format!(
            "files saved in {} are lost when the app closes ({}): {}",
            userdirs::grants(&lost),
            messages::capped_list(&apps, 5),
            why
        ),
        Some(format!("{}, then start the app again", fix)),
    )
}

// ---------------------------------------------------------------------------
// the real host

/// `fork`, then in the child unshare a user and a mount namespace and make
/// `/` private (bwrap's first steps); the child's exit status says which
/// step failed.
pub fn probe_userns() -> Result<(), String> {
    // SAFETY: the child only makes async-signal-safe syscalls and _exits.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!("fork: {}", std::io::Error::last_os_error()));
    }
    if pid == 0 {
        // SAFETY: plain syscalls in the child; it never returns.
        unsafe {
            if libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS) != 0 {
                libc::_exit(10);
            }
            let root = c"/";
            if libc::mount(
                std::ptr::null(),
                root.as_ptr(),
                std::ptr::null(),
                libc::MS_REC | libc::MS_PRIVATE,
                std::ptr::null(),
            ) != 0
            {
                libc::_exit(11);
            }
            libc::_exit(0);
        }
    }
    let mut st = 0;
    // SAFETY: waiting for our own child.
    while unsafe { libc::waitpid(pid, &mut st, 0) } < 0 {
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return Err(format!("waitpid: {}", std::io::Error::last_os_error()));
        }
    }
    match (libc::WIFEXITED(st), libc::WEXITSTATUS(st)) {
        (true, 0) => Ok(()),
        (true, 10) => Err("unshare(CLONE_NEWUSER) failed".into()),
        (true, 11) => Err("the new user namespace may not mount (no CAP_SYS_ADMIN in it)".into()),
        _ => Err(format!("the probe ended with status {}", st)),
    }
}

/// The session bus's view of `name`.
pub fn session_bus_name(name: &str) -> Result<NameState, String> {
    use crate::dbus::{Connection, Value as D};
    use std::time::Duration;
    let mut c = Connection::session(false).map_err(|e| e.to_string())?;
    let call = |c: &mut Connection, member: &str, body: Vec<D>| {
        c.call(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            member,
            body,
            vec![],
            Duration::from_secs(5),
        )
        .map_err(|e| e.to_string())
    };
    let owned = call(&mut c, "NameHasOwner", vec![D::Str(name.into())])?;
    if owned.body.first() == Some(&D::Bool(true)) {
        return Ok(NameState::Running);
    }
    let act = call(&mut c, "ListActivatableNames", vec![])?;
    let listed = match act.body.first() {
        Some(D::Array(_, v)) => v.iter().any(|x| x.as_str() == Some(name)),
        _ => false,
    };
    Ok(if listed {
        NameState::Activatable
    } else {
        NameState::Missing
    })
}

/// The host flatnix doctor runs on, with the `flatnix` command's
/// configuration (its app indexes and report directories).
pub struct System<'a> {
    cfg: &'a crate::inspect::CommandConfig,
    // read once: two probes use them, and a report that is not a store
    // file is warned about once
    reports: std::cell::OnceCell<Vec<(String, String)>>,
}

impl<'a> System<'a> {
    pub fn new(cfg: &'a crate::inspect::CommandConfig) -> Self {
        System {
            cfg,
            reports: std::cell::OnceCell::new(),
        }
    }

    /// `path` if it exists and resolves to a regular file in the store
    /// (as `flatnix report` reads reports).
    fn store_file(&self, path: &str) -> Option<(String, String)> {
        crate::util::lstat(path)?;
        let real = crate::util::realpath(path)
            .filter(|r| crate::shim::in_store_dir(&self.cfg.store_dir, r) && crate::util::is_regular(r))?;
        Some((path.to_string(), std::fs::read_to_string(real).ok()?))
    }
}

impl Host for System<'_> {
    fn env(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
    fn read(&self, path: &str) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }
    fn is_socket(&self, path: &str) -> bool {
        crate::util::is_socket(path)
    }
    fn list_dir(&self, path: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(path)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
    fn now(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
    fn userns_probe(&self) -> Result<(), String> {
        probe_userns()
    }
    fn landlock_abi(&self) -> Result<i32, i32> {
        landlock::abi_version()
    }
    fn kernel_release(&self) -> Option<String> {
        landlock::kernel_release()
    }
    fn nodename(&self) -> String {
        crate::run::x11::nodename()
    }
    fn wayland_globals(&self, socket: &str) -> Result<Vec<String>, String> {
        wayland::compositor_globals(socket)
    }
    fn bus_name(&self, name: &str) -> Result<NameState, String> {
        session_bus_name(name)
    }
    fn reports(&self) -> Vec<(String, String)> {
        self.reports
            .get_or_init(|| {
                crate::inspect::reports(&self.cfg.report_dirs, &self.cfg.store_dir, true, &mut |m| {
                    crate::warn(&m)
                })
            })
            .clone()
    }
    fn manifests(&self) -> Vec<(String, String)> {
        // NixOS: /etc/flatnix/permissions.json next to the report; Home
        // Manager: the current generation's flatnix-permissions.json
        let mut paths: Vec<String> = self
            .cfg
            .report_dirs
            .iter()
            .map(|d| format!("{}/permissions.json", d.trim_end_matches('/')))
            .collect();
        // the legacy per-user profile only when there is no XDG one: a
        // stale one left behind after the move would count as the oldest
        let mut hm = vec![];
        if let Some(home) = std::env::var("HOME").ok().filter(|h| h.starts_with('/')) {
            let state = std::env::var("XDG_STATE_HOME")
                .ok()
                .filter(|s| s.starts_with('/'))
                .unwrap_or_else(|| format!("{}/.local/state", home));
            hm.push(format!("{}/nix/profiles/home-manager", state));
        }
        if let Some(u) = crate::shim::user_name() {
            hm.push(format!("/nix/var/nix/profiles/per-user/{}/home-manager", u));
        }
        if let Some(p) = hm.iter().find(|p| crate::util::lstat(p).is_some()) {
            paths.push(format!("{}/{}", p, crate::permdiff::HOME_MANIFEST));
        }
        let mut seen = std::collections::BTreeSet::new();
        paths
            .iter()
            .filter_map(|p| self.store_file(p))
            .filter(|(p, _)| seen.insert(crate::util::realpath(p).unwrap_or_default()))
            .collect()
    }
    fn mtime(&self, path: &str) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(path)
            .ok()
            .and_then(|m| u64::try_from(m.mtime()).ok())
    }
    fn passwd_home(&self) -> Option<String> {
        // SAFETY: getuid has no preconditions.
        let (_, _, home) = crate::run::getpw(unsafe { libc::getuid() });
        Some(home).filter(|h| !h.is_empty())
    }
    fn realpath(&self, path: &str) -> Option<String> {
        crate::util::realpath(path)
    }
    fn shadows(&self) -> Vec<crate::inspect::Shadow> {
        let search = crate::inspect::SearchPath::from_env(&|k| std::env::var(k).ok());
        let user = crate::shim::user_name();
        crate::inspect::check(
            &search,
            &self.cfg.indexes,
            &self.cfg.store_dir,
            user.as_deref(),
            &mut |m| crate::warn(&m),
        )
    }
    fn lost_user_dirs(&self) -> Vec<(String, Vec<userdirs::Lost>)> {
        let user = crate::shim::user_name();
        let none = crate::deferred::Apps::default();
        let (indexes, store) = (&self.cfg.indexes, &self.cfg.store_dir);
        crate::inspect::sandboxed_apps(indexes, store, user.as_deref(), &none, &mut |_| {}, &|e| e)
            .into_iter()
            .map(|(id, _, p)| (id, crate::run::info::lost_user_dirs(&p)))
            .filter(|(_, lost)| !lost.is_empty())
            .collect()
    }
}

#[cfg(test)]
#[path = "doctor_tests.rs"]
mod tests;
