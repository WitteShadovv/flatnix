// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The flatnix profile (launcher/profile.schema.json, docs/profile-schema.md)
//! and the host closure index (host.json).

use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::context::{self, Context};
use crate::util;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Profile {
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    pub schema_version: u32,
    pub app_id: String,
    #[serde(rename = "match")]
    pub match_: Match,
    pub command: Command,
    pub permissions: ProfilePermissions,
    pub store_closure: String,
    pub host_closures: HostClosures,
    pub seccomp: Seccomp,
    pub tools: Tools,
    pub fhs: Fhs,
    pub flatpak_info: FlatpakInfo,
    pub options: Options,
    /// A sandbox for a command-line tool (docs/cli-sandbox.md): its presence
    /// switches the launcher into cli mode. Absent for GUI apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<Cli>,
}

/// `cli` (docs/cli-sandbox.md 6.2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Cli {
    /// The entry name: the private home is `~/.var/cli/<name>`.
    pub name: String,
    pub home: CliHome,
    pub project: CliProject,
    /// Start the session-bus proxy (Flatpak's default rules plus the
    /// profile's policy). Off: no session bus at all.
    pub session_bus: bool,
    /// `closure` (the profile's store closure only) or `all` (/nix/store read-only).
    pub nix_store: String,
    /// Bind the Nix daemon socket (requires `nixStore = "all"`).
    pub nix_daemon: bool,
    /// With `nixDaemon`: `untrusted` (the default: through an untrusted
    /// proxy when the Nix package supports one) or `inherit` (the daemon
    /// socket itself, with the user's trust). Absent: `inherit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nix_daemon_trust: Option<String>,
    /// With `nixDaemon` and `nixDaemonTrust = "untrusted"`: the `nix` that
    /// runs the untrusted proxy (`nix daemon --force-untrusted`), checked at
    /// build time. Absent: the daemon socket itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nix_daemon_proxy: Option<String>,
    /// Allow user namespaces (no `--disable-userns`, `userns` seccomp variant).
    pub user_namespaces: bool,
    /// Keep the caller's `PATH` entries that are store directories.
    pub inherit_path: bool,
    /// `$SHELL` inside (a store path in the closure).
    pub shell: String,
    pub binds: Vec<CliBind>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CliHome {
    pub per_project: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CliProject {
    /// `cwd` or `path`.
    pub mode: String,
    #[serde(default)]
    pub path: Option<String>,
    /// With `cwd`: entry names (set by the user) that mark a project root;
    /// the nearest ancestor of the working directory that has one is the
    /// root. Empty: the working directory is the root.
    pub root_markers: Vec<String>,
    /// Project-relative paths made read-only; a missing one is masked.
    pub read_only: Vec<String>,
    /// Project-relative paths made read-only when they exist; a missing
    /// one is left alone (nothing is created in the project on the host).
    #[serde(default)]
    pub read_only_if_present: Vec<String>,
}

/// A `cli.binds` entry: `~/` in `src` is the real home, in `dest` the
/// private home.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CliBind {
    pub src: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest: Option<String>,
    pub mode: String,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub create: bool,
    /// Paths relative to `src` (a directory, mode `rw`) made read-only as
    /// `projectReadOnly` makes project paths read-only: a missing one is
    /// masked (docs/cli-sandbox.md 5.5).
    #[serde(rename = "readOnly", default, skip_serializing_if = "Vec::is_empty")]
    pub read_only: Vec<String>,
}

/// `cli.name`: `^[A-Za-z_][A-Za-z0-9_-]{0,63}$`.
pub fn is_valid_cli_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
}

/// A directory entry name: no `/`, not empty, `.` or `..`.
pub fn is_valid_entry_name(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\0', '\n'])
}

/// A project-relative path: no leading `/`, no empty, `.` or `..` component.
pub fn is_valid_relative_path(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('/')
        && !s.contains('\0')
        && !s.contains('\n')
        && s.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

impl Cli {
    fn validate(&self, app_id: &str) -> Result<(), String> {
        if !is_valid_cli_name(&self.name) {
            return Err(format!("invalid cli.name {:?}", self.name));
        }
        if app_id != format!("org.flatnix.cli.{}", self.name) {
            return Err(format!("appId of a cli profile must be org.flatnix.cli.{}", self.name));
        }
        let p = &self.project;
        match (p.mode.as_str(), &p.path) {
            ("cwd", None) => {}
            ("path", Some(path)) if is_abs(path) => {}
            _ => return Err(format!("invalid cli.project mode {:?} / path {:?}", p.mode, p.path)),
        }
        for m in &p.root_markers {
            if !is_valid_entry_name(m) {
                return Err(format!("invalid cli.project.rootMarkers entry {:?}", m));
            }
        }
        for r in &p.read_only {
            if !is_valid_relative_path(r) {
                return Err(format!("invalid cli.project.readOnly entry {:?}", r));
            }
        }
        for r in &p.read_only_if_present {
            if !is_valid_relative_path(r) {
                return Err(format!("invalid cli.project.readOnlyIfPresent entry {:?}", r));
            }
        }
        if !matches!(self.nix_store.as_str(), "closure" | "all") {
            return Err(format!("invalid cli.nixStore {:?}", self.nix_store));
        }
        if self.nix_daemon && self.nix_store != "all" {
            return Err("cli.nixDaemon needs cli.nixStore = \"all\"".into());
        }
        match self.nix_daemon_trust.as_deref() {
            None | Some("untrusted") | Some("inherit") => {}
            Some(t) => return Err(format!("invalid cli.nixDaemonTrust {:?}", t)),
        }
        if let Some(nix) = &self.nix_daemon_proxy {
            if !self.nix_daemon || self.nix_daemon_trust.as_deref() != Some("untrusted") {
                return Err("cli.nixDaemonProxy needs cli.nixDaemon and cli.nixDaemonTrust = \"untrusted\"".into());
            }
            if !is_store_path(nix) {
                return Err("cli.nixDaemonProxy must be a store path".into());
            }
        }
        if !is_store_path(&self.shell) {
            return Err("cli.shell must be a store path".into());
        }
        for b in &self.binds {
            let ok = |s: &str| (s.starts_with('/') || s.starts_with("~/")) && !s.contains('\0') && !s.contains('\n');
            if !ok(&b.src) || !b.dest.as_deref().map(ok).unwrap_or(true) {
                return Err(format!("invalid cli.binds entry {:?}", b.src));
            }
            if !matches!(b.mode.as_str(), "ro" | "rw") {
                return Err(format!("invalid cli.binds mode {:?}", b.mode));
            }
            if let Some(r) = b.read_only.iter().find(|r| !is_valid_relative_path(r)) {
                return Err(format!("invalid cli.binds readOnly entry {:?} of {:?}", r, b.src));
            }
            if !b.read_only.is_empty() && b.mode != "rw" {
                return Err(format!("cli.binds {:?}: readOnly needs mode \"rw\"", b.src));
            }
        }
        Ok(())
    }
}

/// [+] The lists that the builder (lib/mkprofile) and the modules decide by
/// too: lib/data/shared-lists.json.
pub static SHARED_LISTS: LazyLock<SharedLists> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../lib/data/shared-lists.json")).expect("lib/data/shared-lists.json")
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", bound(deserialize = "'de: 'static"))]
pub struct SharedLists {
    /// Filesystem grants that count as broad.
    pub broad_filesystems: Vec<&'static str>,
    /// First component of `xdg-run/<sub>` that flatnix refuses
    /// (architecture.md 5.3).
    pub refused_xdg_run: Vec<&'static str>,
    /// Directories of `/run/user/<uid>` that flatnix refuses.
    pub refused_runtime_subdirs: Vec<&'static str>,
    /// Entries of the runtime directory an extraBinds source may not be at
    /// or under: instance data, other apps' data and the raw sockets the
    /// launcher only exposes filtered.
    pub runtime_secrets: Vec<&'static str>,
    /// The same by prefix.
    pub runtime_secret_prefixes: Vec<&'static str>,
    /// Host paths an extraBinds source may not be at, under or above.
    pub system_secrets: Vec<&'static str>,
    /// Where no bind may be mounted, at or under: the sandbox's identity,
    /// its processes, and what Flatpak and flatnix show there.
    pub reserved_destinations: Vec<&'static str>,
    /// The same for a cli `binds` entry only: the launcher sets them up.
    pub cli_reserved_destinations: Vec<&'static str>,
    /// What flatnix makes in `/etc` itself, below it (docs/cli-sandbox.md
    /// 5.5). No cli bind is mounted at, under or above it. `static` is all of
    /// a NixOS `/etc`.
    pub cli_reserved_etc: Vec<&'static str>,
    /// Files of `/etc` that no cli bind shows, whatever their mode (a copy in
    /// the Nix store is one that every user can read).
    pub cli_etc_secrets: Vec<&'static str>,
    /// Bus-name namespaces of the D-Bus and freedesktop.org specifications,
    /// the accessibility bus, GLib/GTK's own services and flatnix itself.
    /// The session proxy lets every app own, and so talk to, `<appId>.*` and
    /// `org.mpris.MediaPlayer2.<appId>.*`; an app ID that only the package
    /// chose must therefore not lie in a namespace that holds host services
    /// (org.freedesktop.systemd1, org.freedesktop.Flatpak,
    /// org.freedesktop.secrets, org.a11y.Bus, ...). A Flathub match or an
    /// explicit `appId` is not checked here.
    pub reserved_id_namespaces: Vec<&'static str>,
    /// Session-bus names that no layer may own: the portals', their
    /// backends' and the accessibility bus launcher's. The owner would
    /// answer in the service's place: the launcher asks
    /// `org.freedesktop.portal.Documents` for the mount it binds into the
    /// sandbox and `org.a11y.Bus` for the bus it proxies, and
    /// xdg-desktop-portal calls its backends for the files the user picks.
    pub refused_own_names: Vec<&'static str>,
    /// The password stores of the session: the Secret Service API and
    /// KWallet (docs/security-tradeoffs.md 4.18).
    pub secret_service_names: Vec<&'static str>,
    /// The Flathub entry keys copied into a permission manifest's
    /// `apps.<id>.flathub`, which the modules' baseline check compares.
    pub flathub_keys: Vec<&'static str>,
}

/// The reserved namespace an unverified app ID lies in, if any. flatnix's
/// own IDs are allowed: `org.flatnix.<name>` synthesized from a package
/// name (one component, never `cli` or `run`), `org.flatnix.run.<name>`
/// synthesized for `flatnix run` (one component below `run`) and
/// `org.flatnix.cli.<name>` of cli sandboxes.
pub fn reserved_app_id_namespace(app_id: &str, method: &str) -> Option<&'static str> {
    let ns = SHARED_LISTS
        .reserved_id_namespaces
        .iter()
        .find(|ns| app_id == **ns || app_id.strip_prefix(**ns).is_some_and(|r| r.starts_with('.')))?;
    if *ns == "org.flatnix" {
        let rest = &app_id["org.flatnix.".len().min(app_id.len())..];
        let one = |c: &str| !c.is_empty() && !c.contains('.');
        let synthesized = method == "synthesized"
            && ((one(rest) && rest != "cli" && rest != "run") || rest.strip_prefix("run.").is_some_and(one));
        let cli = method == "cli" && rest.starts_with("cli.");
        if synthesized || cli {
            return None;
        }
    }
    Some(ns)
}

/// [+] Session bus names whose services run code or inject input on the
/// host for their caller (desktop shells, compositors, the user manager,
/// Flatpak's HostCommand): lib/data/escape-bus-names.json, the list
/// lib/mkprofile reads as well (`context.ESCAPE_BUS_NAMES`).
pub fn escape_bus_names() -> &'static [String] {
    static NAMES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let v: serde_json::Value = serde_json::from_str(include_str!("../../lib/data/escape-bus-names.json"))
            .expect("lib/data/escape-bus-names.json is JSON");
        v["names"]
            .as_array()
            .expect("escape-bus-names.json: names")
            .iter()
            .map(|e| e["name"].as_str().expect("escape-bus-names.json: name").to_string())
            .collect()
    })
}

/// [+] The escape bus name (`escape_bus_names`) that an app's implicit
/// `--own=<appId>.*` covers, or that `app_id` lies below, if any. The
/// proxy lets the app own, and so talk to, every name in its subtree, and
/// a desktop shell serves all its names on one connection, so either way
/// the app would reach the shell (mirrors `appid.escape_bus_name` in
/// lib/mkprofile).
pub fn escape_bus_name(app_id: &str) -> Option<&'static str> {
    let subtree = format!("{}.*", app_id);
    escape_bus_names()
        .iter()
        .find(|n| bus_name_covers(&subtree, n))
        .map(String::as_str)
}

/// [+] Whether the policy key `granted` (`NAME` or `NAME.*`) covers
/// `name`, a name below it, or lies below `name`; an instance name of
/// `name` (a KDBusService instance name `<name>-<pid>`,
/// KDBusService::Multiple, Konsole's default, or `<name><32 hex digits>`,
/// Terminator's per-display name) and the names below it count as below
/// `name` (lib/mkprofile `context._bus_name_covers`).
pub fn bus_name_covers(granted: &str, name: &str) -> bool {
    let wild = granted.strip_suffix(".*");
    let pre = wild.unwrap_or(granted);
    let below = |n: &str, top: &str| n.strip_prefix(top).is_some_and(|r| r.starts_with('.'));
    if wild.is_some() && (name == pre || below(name, pre)) {
        return true;
    }
    if let Some(r) = pre.strip_prefix(name) {
        let first = r.split('.').next().unwrap_or("");
        let pid = first
            .strip_prefix('-')
            .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
        let md5 = first.len() == 32 && first.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if pid || md5 {
            return true;
        }
    }
    pre == name || below(pre, name)
}

/// [+] The `refused_own_names` entry that owning `granted` (a name or a
/// `NAME.*` wildcard) would cover, if any.
pub fn refused_own_name(granted: &str) -> Option<&'static str> {
    SHARED_LISTS
        .refused_own_names
        .iter()
        .copied()
        .find(|n| bus_name_covers(granted, n))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Match {
    pub source: String,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_generated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eol_rebased_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heuristic_candidates: Option<Vec<String>>,
    /// The package's `meta.sourceProvenance` (short names of
    /// `lib.sourceTypes`), when it sets it. Informational: the report and
    /// the permissions manifest show it (security-tradeoffs.md 4.13).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_provenance: Option<Vec<String>>,
    pub package: MatchPackage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_files: Option<Vec<String>>,
    /// `null` when the primary desktop file already is `<appId>.desktop`.
    #[serde(default)]
    pub alias: Option<String>,
    pub layers: Vec<String>,
    /// Only with `permissionOrigins`: what each layer itself set, in order.
    /// Informational (`flatnix permissions`, permview.rs); the launcher
    /// never applies it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_grants: Option<Vec<LayerGrant>>,
    pub dropped: Vec<Dropped>,
}

/// A `match.layerGrants` entry: one permission layer's own grants.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct LayerGrant {
    pub layer: String,
    /// `module:apps.<name>` layers: the option that set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<String>,
    /// `module:apps.<name>` layers: the entry's `permissions` as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    pub permissions: ProfilePermissions,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MatchPackage {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub outputs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Dropped {
    pub kind: String,
    pub value: String,
    pub reason: String,
    /// A dropped bus-name wildcard: the tray names it covered that the
    /// builder granted anyway, as `name=policy` (profile-schema.md 1).
    /// Informational, like the whole entry.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Command {
    pub default: Vec<String>,
    pub path: Vec<String>,
    pub xdg_data_dirs: Vec<String>,
    pub xdg_config_dirs: Vec<String>,
    pub binaries: BTreeMap<String, String>,
    /// Options inserted right after the command when it is one of
    /// `binaries` (profile-schema.md 2): `--no-sandbox` for Chromium-family
    /// browsers, whose own sandbox cannot start inside flatnix.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_args: Vec<String>,
    /// Programs put in front of the command when it is one of `binaries`
    /// (docs/spawn.md 6.2): `["<zypak>/bin/flatnix-zypak-launch"]` for
    /// Chromium/Electron apps in zypak mode. Store paths in `storeClosure`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wrapper: Vec<String>,
}

/// Most `command.extraArgs` entries a profile may carry.
pub const EXTRA_ARGS_MAX: usize = 16;
/// Most `command.wrapper` entries a profile may carry.
pub const WRAPPER_MAX: usize = 4;

/// A `command.extraArgs` entry: a long option `--name` or `--name=value`
/// (name `[A-Za-z0-9][A-Za-z0-9_-]*`, value without NUL or newline). Never a
/// positional argument and never the bare `--` terminator.
pub fn is_valid_extra_arg(a: &str) -> bool {
    let Some(rest) = a.strip_prefix("--") else {
        return false;
    };
    let (name, value) = match rest.split_once('=') {
        Some((n, v)) => (n, Some(v)),
        None => (rest, None),
    };
    let mut nb = name.bytes();
    let first_ok = nb.next().is_some_and(|b| b.is_ascii_alphanumeric());
    first_ok
        && nb.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && value.map_or(true, |v| !v.contains('\0') && !v.contains('\n'))
        && a.len() <= 4096
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProfileContext {
    pub shared: Vec<String>,
    pub sockets: Vec<String>,
    pub devices: Vec<String>,
    pub features: Vec<String>,
    pub filesystems: Vec<String>,
    pub persistent: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProfileUsb {
    #[serde(rename = "enumerable-devices", default, skip_serializing_if = "Option::is_none")]
    pub enumerable_devices: Option<Vec<String>>,
    #[serde(rename = "hidden-devices", default, skip_serializing_if = "Option::is_none")]
    pub hidden_devices: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProfilePermissions {
    pub context: ProfileContext,
    pub session_bus: BTreeMap<String, String>,
    pub system_bus: BTreeMap<String, String>,
    pub a11y_bus: BTreeMap<String, String>,
    pub environment: BTreeMap<String, Option<String>>,
    pub policies: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    pub usb: ProfileUsb,
    pub dconf: BTreeMap<String, String>,
    pub extra_binds: Vec<ExtraBind>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ExtraBind {
    pub src: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest: Option<String>,
    pub mode: String,
    #[serde(default)]
    pub optional: bool,
    #[serde(default)]
    pub create: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct HostClosures {
    pub index: Vec<String>,
    pub fallback: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Seccomp {
    pub filters_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Tools {
    pub bwrap: String,
    pub xdg_dbus_proxy: String,
    pub wayland_security_context: String,
    pub nix_store: Option<String>,
    pub gpgconf: Option<String>,
    /// [+] `pasta` (passt) for `options.network` (run/netns.rs): a store
    /// path, present only in profiles that set `options.network`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pasta: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Fhs {
    pub bin_sh: String,
    pub usr_bin_env: String,
    /// FHS mode (architecture.md 6.14): the buildFHSEnv root, a store root.
    /// When set, the launcher builds that root inside the sandbox in place
    /// of the `/bin/sh` and `/usr/bin/env` symlinks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rootfs: Option<String>,
    /// FHS mode: the init script (ldconfig, /etc/profile, runScript).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub init: Option<String>,
    /// FHS mode: the directories of `/etc/ld.so.conf`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ld_so_conf: Vec<String>,
    /// FHS mode: `<glibc>/etc` directories that get the ld.so.conf and
    /// ld.so.cache links (nixpkgs' FHS bwrap does the same).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub glibc_etc: Vec<String>,
    /// FHS mode: {path of one of the package's bubblewrap scripts: the init
    /// script that launcher runs instead}. The bubblewrap scripts are not in
    /// the sandbox; each path becomes a link to its init
    /// (fhs::add_launcher_init_args) so that a program reaching a launcher
    /// by its path (a makeWrapper wrapper's `.<name>-wrapped`) runs that
    /// launcher's init. Keys are store paths outside the closure, values
    /// store paths inside it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub launcher_inits: BTreeMap<String, String>,
    /// FHS mode: the root has 32-bit libraries (informational).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multi_arch: bool,
    /// FHS mode: package bwrap options that were not applied (informational).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<String>,
}

/// Most `fhs.ldSoConf` / `fhs.glibcEtc` entries a profile may carry.
pub const FHS_LD_SO_CONF_MAX: usize = 64;
pub const FHS_GLIBC_ETC_MAX: usize = 8;
/// Most `fhs.launcherInits` entries a profile may carry.
pub const FHS_LAUNCHER_INITS_MAX: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FlatpakInfo {
    pub runtime: String,
    pub branch: String,
    pub arch: String,
    pub flatpak_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Options {
    pub read_only_root: bool,
    pub wayland_security_context: String,
    pub systemd_scope: bool,
    pub document_portal: bool,
    pub a11y_bus: bool,
    pub extra_env_passthrough: Vec<String>,
    /// Merge `/etc/flatnix/overrides` and `~/.local/share/flatnix/overrides`
    /// (below the passwd home) at launch (docs/roadmap-v2.md section 5). Off unless the profile
    /// says so; absent in older profiles.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runtime_overrides: bool,
    /// Which Spawn requests (org.freedesktop.portal.Flatpak) this app's
    /// instances may make: "none" (default), "sandbox" or "all"
    /// (docs/spawn.md 5.1). Absent in older profiles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spawn: Option<String>,
    /// [+] Expose the host's GTK themes, icon/cursor themes in the home
    /// directory and toolkit configuration read-only (architecture.md
    /// 6.13). On unless the profile says otherwise.
    #[serde(default = "default_true")]
    pub host_theming: bool,
    /// X11 policy (docs/wayland-only.md 2): flatpak | wayland-preferred |
    /// deny. Profiles without it were built before the policy existed and
    /// mean `flatpak`.
    #[serde(default = "default_x11")]
    pub x11: String,
    /// Landlock IPC scoping (docs/wayland-only.md 3): auto | require | off.
    #[serde(default = "default_landlock")]
    pub landlock: String,
    /// [+] Let the app reach the DynamicLauncher portal
    /// (`org.freedesktop.portal.DynamicLauncher`; architecture.md 6.7).
    /// Off unless the profile says so: the session-bus proxy then allows
    /// every portal interface but that one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dynamic_launcher: bool,
    /// [+] Allow user namespaces for a GUI app (`apps.<name>.allowUserNamespaces`,
    /// docs/apps.md, "Firefox-based browsers"): no `--disable-userns`, the
    /// flatnix-only `nsnomount` seccomp variant (namespaces and chroot, but
    /// not the mount syscalls, unlike `cli.userNamespaces`). Absent = false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub user_namespaces: bool,
    /// [+] io_uring (`hardening.ioUring`, docs/security-tradeoffs.md 1.5):
    /// `allow` (Flatpak's filter alone) or `deny` (the flatnix-only
    /// `stacked/no-io-uring.bpf` stacked on it: io_uring_setup,
    /// io_uring_enter and io_uring_register return ENOSYS). Absent = allow.
    #[serde(default = "default_io_uring", skip_serializing_if = "is_default_io_uring")]
    pub io_uring: String,
    /// [+] Ephemeral data directory (`apps.<name>.ephemeral`, docs/configuration.md,
    /// "Ephemeral runs"): every launch gets a fresh, memory-backed
    /// `~/.var/app/<appId>` that is deleted when the instance exits.
    /// Absent = false (`flatnix-run --ephemeral` asks for the same per launch).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ephemeral: bool,
    /// [+] Resource limits of the app's systemd scope (`apps.<name>.limits`,
    /// docs/configuration.md, "Resource limits"). Absent = no limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<Limits>,
    /// [+] Per-app network control (`apps.<name>.network`, for a cli
    /// profile `cli.<name>.networkMode`; docs/configuration.md, "Network
    /// control"; run/netns.rs): a private
    /// network namespace connected through `tools.pasta` instead of the
    /// host's, when the app has the network. `no-loopback` (no host
    /// loopback, no host abstract sockets) or `no-lan` (also no private,
    /// link-local or multicast destinations). Absent = the host's network
    /// namespace, as in Flatpak.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// [+] Sound access (`apps.<name>.audio`, docs/configuration.md "Audio:
    /// playback only"; run/sockets.rs): `playback-only` binds the socket of
    /// flatnix's playback-only PulseAudio server in place of the session's
    /// for `sockets=pulseaudio`, never `/dev/snd`, and masks `/dev/snd`
    /// under `devices=all`. Absent = the profile's sound access, as in
    /// Flatpak.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
    /// [+] Desktop notifications for D-Bus names the session bus proxy
    /// refused (`notifyBlocked`, docs/roadmap-v2.md 6.3, run/notify.rs).
    /// Absent = false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notify_blocked: bool,
    /// [+] dconf defaults and locks at `/etc/glib-2.0/settings` and the
    /// one-time copy of the user's settings under the app's `migrate-path`
    /// (`security.flatnix.dconf.enable`, Flatpak's
    /// `flatpak_run_add_dconf_args`; dconf.rs, security-tradeoffs.md
    /// 4.17). Absent = false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dconf: bool,
}

/// [+] `options.limits`: properties of the instance's transient systemd scope.
/// Every field is optional; an absent field leaves systemd's default.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Limits {
    /// `MemoryMax=`, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_max: Option<u64>,
    /// `CPUQuota=`, in percent of one CPU (200 = two CPUs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_quota: Option<u64>,
    /// `IOWeight=`, 1 to 10000 (systemd's default is 100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub io_weight: Option<u64>,
    /// `TasksMax=`, the most processes and threads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks_max: Option<u64>,
}

/// Bounds of the `options.limits` fields (systemd accepts these).
pub const LIMIT_MEMORY_MIN: u64 = 1 << 20;
pub const LIMIT_CPU_QUOTA_MAX: u64 = 100 * 1024;
pub const LIMIT_IO_WEIGHT: (u64, u64) = (1, 10000);

impl Limits {
    pub fn is_empty(&self) -> bool {
        self == &Limits::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.is_empty() {
            return Err("options.limits: no limit set (leave it out instead)".into());
        }
        if let Some(m) = self.memory_max {
            if m < LIMIT_MEMORY_MIN {
                return Err(format!(
                    "options.limits.memoryMax: {} bytes is below {} (1 MiB)",
                    m, LIMIT_MEMORY_MIN
                ));
            }
        }
        if let Some(c) = self.cpu_quota {
            if c == 0 || c > LIMIT_CPU_QUOTA_MAX {
                return Err(format!(
                    "options.limits.cpuQuota: {} is not between 1 and {} (percent of one CPU)",
                    c, LIMIT_CPU_QUOTA_MAX
                ));
            }
        }
        if let Some(w) = self.io_weight {
            if w < LIMIT_IO_WEIGHT.0 || w > LIMIT_IO_WEIGHT.1 {
                return Err(format!("options.limits.ioWeight: {} is not between 1 and 10000", w));
            }
        }
        if self.tasks_max == Some(0) {
            return Err("options.limits.tasksMax: must be at least 1".into());
        }
        Ok(())
    }
}

/// [+] `options.network` values (run/netns.rs); absent means the host's
/// network namespace.
pub const NETWORK_MODES: [&str; 2] = ["no-loopback", "no-lan"];

/// [+] The `options.audio` value (run/sockets.rs); absent means the
/// profile's sound access.
pub const AUDIO_PLAYBACK_ONLY: &str = "playback-only";

/// `options.ioUring` values (the first is the default).
pub const IO_URING_MODES: [&str; 2] = ["allow", "deny"];

fn default_io_uring() -> String {
    IO_URING_MODES[0].into()
}

fn is_default_io_uring(s: &str) -> bool {
    s == IO_URING_MODES[0]
}

fn default_x11() -> String {
    "flatpak".into()
}

fn default_landlock() -> String {
    "auto".into()
}

fn default_true() -> bool {
    true
}

/// `/etc/flatnix/host.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostIndex {
    pub schema_version: u32,
    pub closures: BTreeMap<String, String>,
}

/// Is a store path with optional sub path (`storePath` in the schema). The
/// sub path has no `.` or `..` component, so the path stays below its store
/// root whatever resolves it.
pub fn is_store_path(p: &str) -> bool {
    match util::store_root(p) {
        Some(r) => !p.contains('\0') && !p.contains('\n') && p[r.len()..].split('/').all(|c| c != "." && c != ".."),
        None => false,
    }
}

fn is_abs(p: &str) -> bool {
    p.starts_with('/') && !p.contains('\0') && !p.contains('\n')
}

/// Whether flatnix refuses one filesystem token (as stored in a profile;
/// mkprofile's `refused_filesystem_reason`): `xdg-run/<sub>` with `<sub>` in
/// `refused_xdg_run`, and `/run`, `/run/user`, `/run/user/<uid>` and the
/// `refused_runtime_subdirs` below it (also as `/var/run/...`). The token
/// is judged as Flatpak parses it (`\` escapes, `//` and `/./` collapsed),
/// so no spelling of a refused location passes; one that does not parse
/// (Context::from_profile refuses it) is judged as written.
pub fn filesystem_is_refused(token: &str) -> bool {
    let (t, negated) = context::parse_negated(token);
    let path = match context::parse_filesystem(t, negated) {
        Ok((p, _)) => p,
        Err(_) => t.split(':').next().unwrap_or("").to_string(),
    };
    if let Some(sub) = path.strip_prefix("xdg-run/") {
        let first = sub.trim_start_matches('/').split('/').next().unwrap_or("");
        return SHARED_LISTS.refused_xdg_run.contains(&first);
    }
    run_path_is_refused(&path)
}

/// The part of it for an absolute path.
pub fn run_path_is_refused(path: &str) -> bool {
    let Some(abs) = path.strip_prefix('/') else {
        return false;
    };
    let mut comps: Vec<&str> = abs.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
    if comps.len() >= 2 && comps[..2] == ["var", "run"] {
        comps.remove(0);
    }
    let is_uid = |c: &str| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit());
    match comps.as_slice() {
        ["run"] | ["run", "user"] => true,
        ["run", "user", uid] => is_uid(uid),
        ["run", "user", uid, sub, ..] => is_uid(uid) && SHARED_LISTS.refused_runtime_subdirs.contains(sub),
        _ => false,
    }
}

fn is_valid_env_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

impl Profile {
    pub fn from_json(data: &str) -> Result<Profile, String> {
        let p: Profile = serde_json::from_str(data).map_err(|e| format!("invalid profile: {}", e))?;
        p.validate()?;
        Ok(p)
    }

    pub fn load(path: &str) -> Result<Profile, String> {
        let data = std::fs::read_to_string(path).map_err(|e| format!("cannot read profile {}: {}", path, e))?;
        Profile::from_json(&data).map_err(|e| format!("{}: {}", path, e))
    }

    /// Whether the sandbox allows user namespaces: `cli.userNamespaces`
    /// (cli profiles) or `options.userNamespaces` (GUI apps). Then the
    /// bwrap argv has no `--disable-userns` and the seccomp file is a
    /// flatnix-only variant (invariant I4 exception, `userns_seccomp_flag`).
    pub fn user_namespaces(&self) -> bool {
        self.userns_seccomp_flag().is_some()
    }

    /// The flatnix-only seccomp flag of the sandbox (seccomp/README.md):
    /// `userns` for `cli.userNamespaces` (a nested bubblewrap needs the
    /// mount syscalls too), `nsnomount` for `options.userNamespaces`
    /// (namespaces and chroot, as a browser's own sandbox uses them; mount,
    /// umount, umount2 and pivot_root stay blocked), else none.
    pub fn userns_seccomp_flag(&self) -> Option<&'static str> {
        if self.cli.as_ref().is_some_and(|c| c.user_namespaces) {
            Some("userns")
        } else if self.options.user_namespaces {
            Some("nsnomount")
        } else {
            None
        }
    }

    /// [+] Whether the app gets a private network namespace through pasta
    /// (`options.network`, run/netns.rs) when it has the network.
    pub fn private_network(&self) -> bool {
        self.options.network.is_some()
    }

    /// [+] Whether io_uring is denied (`options.ioUring = "deny"`): the
    /// launch, and every Spawn sub-sandbox of it, stacks
    /// `stacked/no-io-uring.bpf` on top of Flatpak's filter.
    pub fn io_uring_denied(&self) -> bool {
        self.options.io_uring == "deny"
    }

    /// Schema-level and semantic checks that do not touch the filesystem.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err(format!("unsupported schemaVersion {}", self.schema_version));
        }
        if !context::is_valid_app_id(&self.app_id) {
            return Err(format!("invalid appId {:?}", self.app_id));
        }
        match self.match_.source.as_str() {
            "flathub" | "strict" | "empty" | "cli" => {}
            s => return Err(format!("invalid match.source {:?}", s)),
        }
        match self.match_.method.as_str() {
            "override" | "metainfo" | "launchable" | "desktop-id" | "alias" | "heuristic" | "own-id"
            | "synthesized" | "cli" => {}
            s => return Err(format!("invalid match.method {:?}", s)),
        }
        for (o, p) in &self.match_.package.outputs {
            if !is_store_path(p) {
                return Err(format!("match.package.outputs.{} is not a store path: {}", o, p));
            }
        }
        let c = &self.command;
        if c.default.is_empty() || !is_store_path(&c.default[0]) {
            return Err("command.default[0] must be a store path".into());
        }
        for p in c
            .path
            .iter()
            .chain(&c.xdg_data_dirs)
            .chain(&c.xdg_config_dirs)
            .chain(c.binaries.values())
        {
            if !is_store_path(p) {
                return Err(format!("command: not a store path: {}", p));
            }
        }
        if c.extra_args.len() > EXTRA_ARGS_MAX {
            return Err(format!("command.extraArgs: more than {} entries", EXTRA_ARGS_MAX));
        }
        for a in &c.extra_args {
            if !is_valid_extra_arg(a) {
                return Err(format!("command.extraArgs: {:?} is not a --option", a));
            }
        }
        if c.wrapper.len() > WRAPPER_MAX {
            return Err(format!("command.wrapper: more than {} entries", WRAPPER_MAX));
        }
        for w in &c.wrapper {
            if !is_store_path(w) || w.contains("/../") || w.ends_with("/..") || w.contains("/./") {
                return Err(format!("command.wrapper: not a normalised store path: {}", w));
            }
        }
        if !is_abs(&self.store_closure) {
            return Err("storeClosure must be an absolute path".into());
        }
        for i in &self.host_closures.index {
            if !(i.starts_with('/') || i.starts_with("~/")) {
                return Err(format!("hostClosures.index entry {:?} must be absolute or ~/", i));
            }
        }
        match self.host_closures.fallback.as_str() {
            "nix-store" | "none" => {}
            s => return Err(format!("invalid hostClosures.fallback {:?}", s)),
        }
        if !is_store_path(&self.seccomp.filters_dir) {
            return Err("seccomp.filtersDir must be a store path".into());
        }
        let t = &self.tools;
        if !is_abs(&t.bwrap) || !is_abs(&t.xdg_dbus_proxy) {
            return Err("tools.bwrap and tools.xdgDbusProxy must be absolute paths".into());
        }
        if t.wayland_security_context != "builtin" && !is_abs(&t.wayland_security_context) {
            return Err("tools.waylandSecurityContext must be \"builtin\" or a path".into());
        }
        if let Some(pa) = &t.pasta {
            if !is_store_path(pa) {
                return Err("tools.pasta must be a store path".into());
            }
        }
        for x in [&t.nix_store, &t.gpgconf].into_iter().flatten() {
            if !is_abs(x) {
                return Err(format!("tools: {:?} is not absolute", x));
            }
        }
        if !is_store_path(&self.fhs.bin_sh) || !is_store_path(&self.fhs.usr_bin_env) {
            return Err("fhs.binSh/usrBinEnv must be store paths".into());
        }
        let f = &self.fhs;
        match (&f.rootfs, &f.init) {
            (None, None) => {
                if !f.ld_so_conf.is_empty() || !f.glibc_etc.is_empty() || !f.launcher_inits.is_empty() {
                    return Err("fhs.ldSoConf/glibcEtc/launcherInits need fhs.rootfs".into());
                }
            }
            (Some(r), Some(i)) => {
                if !util::is_store_root(r) {
                    return Err(format!("fhs.rootfs {:?} is not a store path root", r));
                }
                if !is_store_path(i) {
                    return Err(format!("fhs.init {:?} is not a store path", i));
                }
            }
            _ => return Err("fhs.rootfs and fhs.init must be given together".into()),
        }
        if f.ld_so_conf.len() > FHS_LD_SO_CONF_MAX || f.glibc_etc.len() > FHS_GLIBC_ETC_MAX {
            return Err("fhs.ldSoConf/glibcEtc: too many entries".into());
        }
        for d in &f.ld_so_conf {
            if !is_abs(d) {
                return Err(format!("fhs.ldSoConf entry {:?} is not absolute", d));
            }
        }
        for e in &f.glibc_etc {
            let ok = util::store_root(e).map(|r| *e == format!("{}/etc", r)).unwrap_or(false);
            if !ok || !is_store_path(e) {
                return Err(format!("fhs.glibcEtc entry {:?} is not <store path>/etc", e));
            }
        }
        if f.launcher_inits.len() > FHS_LAUNCHER_INITS_MAX {
            return Err("fhs.launcherInits: too many entries".into());
        }
        for (script, init) in &f.launcher_inits {
            if !is_store_path(script) || script.ends_with('/') || !is_store_path(init) {
                return Err(format!(
                    "fhs.launcherInits entry {:?}: {:?} is not a store path pair",
                    script, init
                ));
            }
            if util::store_root(script) == util::store_root(init) {
                return Err(format!(
                    "fhs.launcherInits entry {:?} links into its own store path",
                    script
                ));
            }
        }
        let fi = &self.flatpak_info;
        let rt: Vec<&str> = fi.runtime.split('/').collect();
        if rt.len() != 4 || rt[0] != "runtime" || rt[1..].iter().any(|s| s.is_empty()) {
            return Err(format!("invalid flatpakInfo.runtime {:?}", fi.runtime));
        }
        if !matches!(fi.arch.as_str(), "x86_64" | "aarch64" | "i386" | "arm") {
            return Err(format!("invalid flatpakInfo.arch {:?}", fi.arch));
        }
        let v: Vec<&str> = fi.flatpak_version.split('.').collect();
        if v.len() != 3 || v.iter().any(|x| x.is_empty() || !x.bytes().all(|b| b.is_ascii_digit())) {
            return Err(format!("invalid flatpakInfo.flatpakVersion {:?}", fi.flatpak_version));
        }
        let o = &self.options;
        if !matches!(o.wayland_security_context.as_str(), "auto" | "require" | "off") {
            return Err(format!(
                "invalid options.waylandSecurityContext {:?}",
                o.wayland_security_context
            ));
        }
        if let Some(sp) = &o.spawn {
            if !matches!(sp.as_str(), "none" | "sandbox" | "all") {
                return Err(format!("invalid options.spawn {:?}", sp));
            }
        }
        if !context::X11_POLICIES.contains(&o.x11.as_str()) {
            return Err(format!("invalid options.x11 {:?}", o.x11));
        }
        if !matches!(o.landlock.as_str(), "auto" | "require" | "off") {
            return Err(format!("invalid options.landlock {:?}", o.landlock));
        }
        if !IO_URING_MODES.contains(&o.io_uring.as_str()) {
            return Err(format!("invalid options.ioUring {:?} (allow or deny)", o.io_uring));
        }
        if let Some(l) = &o.limits {
            l.validate()?;
        }
        if self.cli.is_some() && (o.ephemeral || o.limits.is_some()) {
            return Err("options.ephemeral and options.limits are for apps, not cli profiles".into());
        }
        if let Some(n) = &o.network {
            if !NETWORK_MODES.contains(&n.as_str()) {
                return Err(format!("invalid options.network {:?} (no-loopback or no-lan)", n));
            }
            if t.pasta.is_none() {
                return Err("options.network needs tools.pasta".into());
            }
        }
        if let Some(a) = &o.audio {
            if a != AUDIO_PLAYBACK_ONLY {
                return Err(format!("invalid options.audio {:?} (playback-only)", a));
            }
            if self.cli.is_some() {
                return Err("options.audio is for apps, not cli profiles".into());
            }
        }
        if let Some(why) = context::x11_policy_conflict(&self.permissions.context.sockets, &o.x11) {
            return Err(format!(
                "{} (permissions.context.sockets {:?})",
                why, self.permissions.context.sockets
            ));
        }
        for n in &o.extra_env_passthrough {
            if !is_valid_env_name(n) {
                return Err(format!("invalid options.extraEnvPassthrough entry {:?}", n));
            }
        }
        for (name, pol) in &self.permissions.session_bus {
            if pol == "own" {
                if let Some(n) = refused_own_name(name) {
                    return Err(format!(
                        "permissions.sessionBus: the app may not own {} (it covers {}, which only the \
                         host's portals and accessibility bus may own)",
                        name, n
                    ));
                }
            }
        }
        for f in &self.permissions.context.filesystems {
            if filesystem_is_refused(f) {
                return Err(format!(
                    "refused filesystem {:?} (see \"Permission merge (mkprofile)\" in docs/architecture.md)",
                    f
                ));
            }
        }
        for b in &self.permissions.extra_binds {
            let ok = |s: &str| {
                (s.starts_with('/') || s.starts_with("~/") || s.starts_with("$XDG_RUNTIME_DIR/"))
                    && !s.contains('\0')
                    && !s.contains('\n')
            };
            if !ok(&b.src) || !b.dest.as_deref().map(ok).unwrap_or(true) {
                return Err(format!("invalid extraBinds entry {:?}", b.src));
            }
            if !matches!(b.mode.as_str(), "ro" | "rw" | "dev") {
                return Err(format!("invalid extraBinds mode {:?}", b.mode));
            }
        }
        for k in self.permissions.policies.keys() {
            if k.is_empty() || k.contains('.') {
                // subsystem names never contain dots in Flatpak metadata
                return Err(format!("invalid policy subsystem {:?}", k));
            }
        }
        if self.match_.source != "flathub" && self.match_.method != "override" {
            if let Some(ns) = reserved_app_id_namespace(&self.app_id, &self.match_.method) {
                return Err(format!(
                    "app ID {} (match {}/{}) lies in the reserved bus-name namespace {}.*: an app \
                     may own and talk to <appId>.* on the session bus, which would reach host \
                     services there. Set security.flatnix.apps.<name>.appId to choose an ID",
                    self.app_id, self.match_.source, self.match_.method, ns
                ));
            }
            if let Some(n) = escape_bus_name(&self.app_id) {
                return Err(format!(
                    "app ID {} (match {}/{}) covers or lies below the host-escape bus name {}, \
                     whose service runs code or injects input on the host: an app may own and \
                     talk to <appId>.* on the session bus. Set security.flatnix.apps.<name>.appId \
                     to choose an ID",
                    self.app_id, self.match_.source, self.match_.method, n
                ));
            }
        }
        match (&self.cli, self.match_.source.as_str()) {
            (Some(c), "cli") if self.match_.method == "cli" => c.validate(&self.app_id)?,
            (None, s) if s != "cli" && self.match_.method != "cli" => {}
            _ => return Err("match.source/method \"cli\" go with a `cli` object, and only with it".into()),
        }
        Context::from_profile(&self.permissions)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "profile_validate_tests.rs"]
mod validate_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const EX1: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
    const EX2: &str = include_str!("../../docs/examples/org.flatnix.swayimg.profile.json");

    #[test]
    fn examples_parse() {
        let p = Profile::from_json(EX1).unwrap();
        assert_eq!(p.app_id, "org.gnome.TextEditor");
        let p2 = Profile::from_json(EX2).unwrap();
        assert_eq!(p2.match_.alias.as_deref(), Some("org.flatnix.swayimg.desktop"));
        // round trip keeps everything
        let s = serde_json::to_string(&p).unwrap();
        assert_eq!(Profile::from_json(&s).unwrap(), p);
    }

    #[test]
    fn unverified_app_ids_stay_out_of_reserved_namespaces() {
        for (id, method) in [
            ("org.freedesktop.systemd1", "own-id"),
            ("org.freedesktop.Flatpak", "own-id"),
            ("org.freedesktop.secrets", "synthesized"),
            ("org.a11y.Bus", "own-id"),
            ("org.mpris.MediaPlayer2.x", "own-id"),
            ("org.gtk.vfs.Daemon", "own-id"),
            ("org.flatnix.victim", "own-id"),
            ("org.flatnix.cli.git", "own-id"),
            ("org.flatnix.cli", "synthesized"),
            ("org.flatnix.run", "synthesized"),
            ("org.flatnix.run.a.b", "synthesized"),
            ("org.flatnix.run.a", "own-id"),
            ("org.flatnix.a.b", "synthesized"),
        ] {
            assert!(reserved_app_id_namespace(id, method).is_some(), "{} {}", id, method);
        }
        for (id, method) in [
            ("org.flatnix.swayimg", "synthesized"),
            ("org.flatnix.run.swayimg", "synthesized"),
            ("org.flatnix.cli.git", "cli"),
            ("org.freedesktopx.App", "own-id"),
            ("io.example.App", "own-id"),
        ] {
            assert!(reserved_app_id_namespace(id, method).is_none(), "{} {}", id, method);
        }
        // the profile check: refused unless Flathub matched it or the user chose it
        let mut v: serde_json::Value = serde_json::from_str(EX2).unwrap();
        v["appId"] = serde_json::json!("org.freedesktop.systemd1");
        v["match"]["method"] = serde_json::json!("own-id");
        assert!(Profile::from_json(&v.to_string()).unwrap_err().contains("reserved"));
        v["match"]["method"] = serde_json::json!("override");
        assert!(Profile::from_json(&v.to_string()).is_ok());
    }

    /// The access the instance record and the session-bus proxy both use
    /// (spawn::record::Access::of_profile, run::proxy::PortalAccess::of_profile):
    /// absent is `none`.
    #[test]
    fn spawn_access_absent_is_none() {
        use crate::run::proxy::PortalAccess;
        use crate::spawn::record::Access;
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"].as_object_mut().unwrap().remove("spawn");
        for dl in [false, true] {
            v["options"]["dynamicLauncher"] = serde_json::json!(dl);
            let p = Profile::from_json(&v.to_string()).unwrap();
            assert_eq!(Access::of_profile(&p), Access::None);
            assert_eq!(
                PortalAccess::of_profile(&p),
                PortalAccess {
                    dynamic_launcher: dl,
                    spawn: false
                }
            );
        }
        for (s, a) in [
            ("none", Access::None),
            ("sandbox", Access::Sandbox),
            ("all", Access::All),
        ] {
            v["options"]["spawn"] = serde_json::json!(s);
            let p = Profile::from_json(&v.to_string()).unwrap();
            assert_eq!(Access::of_profile(&p), a, "{}", s);
            assert_eq!(
                PortalAccess::of_profile(&p),
                PortalAccess {
                    dynamic_launcher: true,
                    spawn: a != Access::None
                },
                "{}",
                s
            );
        }
        v["options"]["spawn"] = serde_json::json!("host");
        assert!(Profile::from_json(&v.to_string()).is_err());
    }

    #[test]
    fn extra_args_are_long_options() {
        for ok in ["--no-sandbox", "--ozone-platform=wayland", "--a", "--x_y=", "--k=a b=c"] {
            assert!(is_valid_extra_arg(ok), "{}", ok);
        }
        for bad in [
            "", "--", "---x", "-x", "x", "--=v", "--a b", "--a\n", "--a=\n", "--a=\0", "--\u{e9}",
        ] {
            assert!(!is_valid_extra_arg(bad), "{:?}", bad);
        }
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["command"]["extraArgs"] = serde_json::json!(["--no-sandbox"]);
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert_eq!(p.command.extra_args, ["--no-sandbox"]);
        v["command"]["extraArgs"] = serde_json::json!(["--no-sandbox", "https://example.org"]);
        assert!(Profile::from_json(&v.to_string()).is_err());
        v["command"]["extraArgs"] = serde_json::json!(vec!["--x"; EXTRA_ARGS_MAX + 1]);
        assert!(Profile::from_json(&v.to_string()).is_err());
    }

    /// A dropped bus-name wildcard lists the tray names it left in `kept`
    /// (lib/mkprofile context.strip_escape_grants): the reader accepts it,
    /// keeps it on a round trip and does not write an empty one back.
    #[test]
    fn match_dropped_kept_round_trip() {
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["match"]["dropped"] = serde_json::json!([
            {
                "kind": "bus-name",
                "value": "org.kde.*=own",
                "reason": "host-escape grant not taken from the Flathub database",
                "kept": ["org.kde.StatusNotifierWatcher=talk", "org.kde.StatusNotifierItem-2-1=own"]
            },
            {"kind": "bus-name", "value": "org.kde.KWin=talk", "reason": "host-escape grant"}
        ]);
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert_eq!(
            p.match_.dropped[0].kept,
            [
                "org.kde.StatusNotifierWatcher=talk",
                "org.kde.StatusNotifierItem-2-1=own"
            ]
        );
        assert!(p.match_.dropped[1].kept.is_empty());
        let back: serde_json::Value = serde_json::to_value(&p).unwrap();
        assert_eq!(back["match"]["dropped"][0]["kept"], v["match"]["dropped"][0]["kept"]);
        assert!(back["match"]["dropped"][1].get("kept").is_none());
        assert_eq!(Profile::from_json(&back.to_string()).unwrap(), p);
        // still a closed object: no other unknown field
        v["match"]["dropped"][1]["extra"] = serde_json::json!(1);
        assert!(Profile::from_json(&v.to_string()).is_err());
        v["match"]["dropped"][1].as_object_mut().unwrap().remove("extra");
        v["match"]["dropped"][1]["kept"] = serde_json::json!("org.kde.X=own");
        assert!(Profile::from_json(&v.to_string()).is_err());
    }

    #[test]
    fn runtime_overrides_default_off() {
        let p = Profile::from_json(EX1).unwrap();
        assert!(!p.options.runtime_overrides);
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["runtimeOverrides"] = serde_json::json!(false);
        assert!(!Profile::from_json(&v.to_string()).unwrap().options.runtime_overrides);
        v["options"]["runtimeOverrides"] = serde_json::json!(true);
        assert!(Profile::from_json(&v.to_string()).unwrap().options.runtime_overrides);
    }

    #[test]
    fn audio_mode_round_trip() {
        // absent (the default): the profile's sound access, not written back
        let p = Profile::from_json(EX1).unwrap();
        assert_eq!(p.options.audio, None);
        let back = serde_json::to_string(&p).unwrap();
        assert!(!back.contains("\"audio\""), "{}", back);
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["audio"] = serde_json::json!(AUDIO_PLAYBACK_ONLY);
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert_eq!(p.options.audio.as_deref(), Some("playback-only"));
        assert_eq!(Profile::from_json(&serde_json::to_string(&p).unwrap()).unwrap(), p);
        for bad in ["full", "record", "", "none"] {
            v["options"]["audio"] = serde_json::json!(bad);
            assert!(Profile::from_json(&v.to_string()).is_err(), "{:?}", bad);
        }
    }

    #[test]
    fn network_mode_round_trip() {
        // absent (the default): the host's network namespace, not written back
        let p = Profile::from_json(EX1).unwrap();
        assert!(!p.private_network());
        assert_eq!(p.tools.pasta, None);
        let back = serde_json::to_string(&p).unwrap();
        assert!(!back.contains("\"network\"") && !back.contains("pasta"), "{}", back);
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        let pasta = "/nix/store/00000000000000000000000000000000-passt-1/bin/pasta";
        for mode in NETWORK_MODES {
            v["options"]["network"] = serde_json::json!(mode);
            // a mode needs pasta
            v["tools"].as_object_mut().unwrap().remove("pasta");
            assert!(Profile::from_json(&v.to_string()).is_err(), "{} without pasta", mode);
            v["tools"]["pasta"] = serde_json::json!(pasta);
            let p = Profile::from_json(&v.to_string()).unwrap();
            assert!(p.private_network());
            assert_eq!(p.options.network.as_deref(), Some(mode));
            assert_eq!(Profile::from_json(&serde_json::to_string(&p).unwrap()).unwrap(), p);
        }
        for bad in ["host", "private", "", "none"] {
            v["options"]["network"] = serde_json::json!(bad);
            assert!(Profile::from_json(&v.to_string()).is_err(), "{:?}", bad);
        }
        // pasta must be a store path
        v["options"]["network"] = serde_json::json!("no-lan");
        v["tools"]["pasta"] = serde_json::json!("/usr/bin/pasta");
        assert!(Profile::from_json(&v.to_string()).is_err());
    }

    #[test]
    fn ephemeral_and_limits_round_trip() {
        // absent (the default): off, no limits, and not written back
        let p = Profile::from_json(EX1).unwrap();
        assert!(!p.options.ephemeral);
        assert_eq!(p.options.limits, None);
        let back = serde_json::to_string(&p).unwrap();
        assert!(!back.contains("ephemeral") && !back.contains("limits"), "{}", back);
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["ephemeral"] = serde_json::json!(true);
        v["options"]["limits"] = serde_json::json!({
            "memoryMax": 2u64 << 30, "cpuQuota": 150, "ioWeight": 50, "tasksMax": 256
        });
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert!(p.options.ephemeral);
        let l = p.options.limits.clone().unwrap();
        assert_eq!(
            (l.memory_max, l.cpu_quota, l.io_weight, l.tasks_max),
            (Some(2 << 30), Some(150), Some(50), Some(256))
        );
        let back = serde_json::to_string(&p).unwrap();
        assert_eq!(Profile::from_json(&back).unwrap(), p);
        // one field alone
        v["options"]["limits"] = serde_json::json!({ "tasksMax": 64 });
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert_eq!(p.options.limits.unwrap().memory_max, None);
        for bad in [
            serde_json::json!({}),
            serde_json::json!({ "memoryMax": 4096 }),
            serde_json::json!({ "cpuQuota": 0 }),
            serde_json::json!({ "cpuQuota": 200000 }),
            serde_json::json!({ "ioWeight": 0 }),
            serde_json::json!({ "ioWeight": 10001 }),
            serde_json::json!({ "tasksMax": 0 }),
            serde_json::json!({ "memoryMax": -1 }),
            serde_json::json!({ "cpuWeight": 10 }),
        ] {
            v["options"]["limits"] = bad.clone();
            assert!(Profile::from_json(&v.to_string()).is_err(), "{}", bad);
        }
    }

    #[test]
    fn io_uring_option_round_trip() {
        // absent (every profile built before the option, and every "allow"):
        // allow, and not written back
        let p = Profile::from_json(EX1).unwrap();
        assert_eq!(p.options.io_uring, "allow");
        assert!(!p.io_uring_denied());
        assert!(!serde_json::to_string(&p).unwrap().contains("ioUring"));
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["ioUring"] = serde_json::json!("allow");
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert!(!p.io_uring_denied());
        assert!(!serde_json::to_string(&p).unwrap().contains("ioUring"));
        v["options"]["ioUring"] = serde_json::json!("deny");
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert!(p.io_uring_denied());
        let back = serde_json::to_string(&p).unwrap();
        assert!(back.contains("\"ioUring\":\"deny\""), "{}", back);
        assert_eq!(Profile::from_json(&back).unwrap(), p);
        for bad in [
            serde_json::json!("off"),
            serde_json::json!("Deny"),
            serde_json::json!(true),
        ] {
            v["options"]["ioUring"] = bad.clone();
            assert!(Profile::from_json(&v.to_string()).is_err(), "{}", bad);
        }
    }

    #[test]
    fn user_namespaces_opt_in() {
        const CLI: &str = include_str!("../../docs/examples/org.flatnix.cli.my-agent.profile.json");
        // absent (every profile without the opt-in): off, and not written back
        let p = Profile::from_json(EX1).unwrap();
        assert!(!p.options.user_namespaces && !p.user_namespaces());
        assert!(!serde_json::to_string(&p).unwrap().contains("userNamespaces"));
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["userNamespaces"] = serde_json::json!(true);
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert!(p.options.user_namespaces && p.user_namespaces());
        // a GUI app: namespaces and chroot, no mount syscalls
        assert_eq!(p.userns_seccomp_flag(), Some("nsnomount"));
        assert_eq!(Profile::from_json(&serde_json::to_string(&p).unwrap()).unwrap(), p);
        v["options"]["userNamespaces"] = serde_json::json!("yes");
        assert!(Profile::from_json(&v.to_string()).is_err());
        // cli profiles: cli.userNamespaces, or the GUI option
        let mut c: serde_json::Value = serde_json::from_str(CLI).unwrap();
        assert!(!Profile::from_json(&c.to_string()).unwrap().user_namespaces());
        assert_eq!(Profile::from_json(&c.to_string()).unwrap().userns_seccomp_flag(), None);
        c["cli"]["userNamespaces"] = serde_json::json!(true);
        assert!(Profile::from_json(&c.to_string()).unwrap().user_namespaces());
        // the cli sandbox's nested bubblewrap: the full `userns` variant,
        // also when the GUI option is set as well
        assert_eq!(
            Profile::from_json(&c.to_string()).unwrap().userns_seccomp_flag(),
            Some("userns")
        );
        c["options"]["userNamespaces"] = serde_json::json!(true);
        assert_eq!(
            Profile::from_json(&c.to_string()).unwrap().userns_seccomp_flag(),
            Some("userns")
        );
        c["cli"]["userNamespaces"] = serde_json::json!(false);
        assert!(Profile::from_json(&c.to_string()).unwrap().user_namespaces());
        assert_eq!(
            Profile::from_json(&c.to_string()).unwrap().userns_seccomp_flag(),
            Some("nsnomount")
        );
    }

    #[test]
    fn host_theming_default_on() {
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"].as_object_mut().unwrap().remove("hostTheming");
        assert!(Profile::from_json(&v.to_string()).unwrap().options.host_theming);
        v["options"]["hostTheming"] = serde_json::json!(false);
        assert!(!Profile::from_json(&v.to_string()).unwrap().options.host_theming);
    }

    #[test]
    fn dynamic_launcher_default_off() {
        let p = Profile::from_json(EX1).unwrap();
        assert!(!p.options.dynamic_launcher);
        // absent when off, so older launchers still read the profile
        assert!(serde_json::to_value(&p).unwrap()["options"]
            .get("dynamicLauncher")
            .is_none());
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["dynamicLauncher"] = serde_json::json!(true);
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert!(p.options.dynamic_launcher);
        assert_eq!(serde_json::to_value(&p).unwrap()["options"]["dynamicLauncher"], true);
        v["options"]["dynamicLauncher"] = serde_json::json!("yes");
        assert!(Profile::from_json(&v.to_string()).is_err());
    }

    #[test]
    fn dconf_default_off() {
        let p = Profile::from_json(EX1).unwrap();
        assert!(!p.options.dconf);
        // absent when off, so older launchers still read the profile
        assert!(serde_json::to_value(&p).unwrap()["options"].get("dconf").is_none());
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["dconf"] = serde_json::json!(true);
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert!(p.options.dconf);
        assert_eq!(serde_json::to_value(&p).unwrap()["options"]["dconf"], true);
        v["options"]["dconf"] = serde_json::json!("yes");
        assert!(Profile::from_json(&v.to_string()).is_err());
    }

    #[test]
    fn x11_and_landlock_options() {
        let p = Profile::from_json(EX1).unwrap();
        assert_eq!(
            (p.options.x11.as_str(), p.options.landlock.as_str()),
            ("wayland-preferred", "auto")
        );
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        // older profiles: no policy
        v["options"].as_object_mut().unwrap().remove("x11");
        v["options"].as_object_mut().unwrap().remove("landlock");
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert_eq!(
            (p.options.x11.as_str(), p.options.landlock.as_str()),
            ("flatpak", "auto")
        );
        v["options"]["x11"] = serde_json::json!("wayland-only");
        assert!(Profile::from_json(&v.to_string()).is_err());
        v["options"]["x11"] = serde_json::json!("flatpak");
        v["options"]["landlock"] = serde_json::json!(true);
        assert!(Profile::from_json(&v.to_string()).is_err());
        v["options"]["landlock"] = serde_json::json!("require");
        assert!(Profile::from_json(&v.to_string()).is_ok());
        // contexts that contradict the policy are refused (exit 125)
        for (mode, sockets, ok) in [
            ("flatpak", vec!["wayland", "x11"], true),
            ("wayland-preferred", vec!["wayland", "x11"], false),
            ("wayland-preferred", vec!["fallback-x11", "wayland", "x11"], true),
            (
                "wayland-preferred",
                vec!["fallback-x11", "if:x11:has-wayland", "wayland"],
                false,
            ),
            ("wayland-preferred", vec!["fallback-x11", "wayland"], true),
            ("wayland-preferred", vec!["x11"], true),
            // conditional wayland counts as wayland
            ("wayland-preferred", vec!["if:wayland:has-wayland", "x11"], false),
            (
                "wayland-preferred",
                vec!["fallback-x11", "if:wayland:has-wayland"],
                true,
            ),
            ("deny", vec!["x11"], false),
            ("deny", vec!["fallback-x11", "wayland"], false),
            ("deny", vec!["wayland"], true),
            // a bare name followed by `if:<name>:...` is only a conditional
            // grant (flatpak_permissions_from_strv): it does not override x11
            (
                "wayland-preferred",
                vec!["fallback-x11", "if:fallback-x11:!has-wayland", "wayland", "x11"],
                false,
            ),
            (
                "wayland-preferred",
                vec!["if:fallback-x11:!has-wayland", "wayland", "x11"],
                false,
            ),
            ("deny", vec!["if:fallback-x11:!has-wayland", "wayland"], false),
        ] {
            v["options"]["x11"] = serde_json::json!(mode);
            v["permissions"]["context"]["sockets"] = serde_json::json!(sockets);
            assert_eq!(Profile::from_json(&v.to_string()).is_ok(), ok, "{} {:?}", mode, sockets);
        }
    }

    #[test]
    fn unknown_keys_rejected() {
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["bogus"] = serde_json::json!(true);
        assert!(Profile::from_json(&v.to_string()).is_err());
    }

    #[test]
    fn refused_filesystems() {
        assert!(filesystem_is_refused("xdg-run/.flatpak"));
        assert!(filesystem_is_refused("xdg-run/.dbus-proxy/x:ro"));
        assert!(filesystem_is_refused("!xdg-run/flatpak-info"));
        assert!(!filesystem_is_refused("xdg-run/gvfs"));
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["permissions"]["context"]["filesystems"] = serde_json::json!(["xdg-run/.flatpak/123"]);
        assert!(Profile::from_json(&v.to_string()).is_err());
    }

    const EX_CLI: &str = include_str!("../../docs/examples/org.flatnix.cli.my-agent.profile.json");

    #[test]
    fn cli_profiles() {
        let p = Profile::from_json(EX_CLI).unwrap();
        let c = p.cli.as_ref().unwrap();
        assert_eq!(c.name, "my-agent");
        assert_eq!(c.project.mode, "cwd");
        assert!(c.project.root_markers.is_empty());
        let s = serde_json::to_string(&p).unwrap();
        assert_eq!(Profile::from_json(&s).unwrap(), p);
        let bad = |f: &dyn Fn(&mut serde_json::Value)| {
            let mut v: serde_json::Value = serde_json::from_str(EX_CLI).unwrap();
            f(&mut v);
            Profile::from_json(&v.to_string()).is_err()
        };
        // appId must follow the name; source/method and the object go together
        assert!(bad(&|v| v["appId"] = serde_json::json!("org.flatnix.cli.other")));
        assert!(bad(&|v| v["match"]["source"] = serde_json::json!("strict")));
        assert!(bad(&|v| {
            v.as_object_mut().unwrap().remove("cli");
        }));
        assert!(bad(&|v| v["cli"]["name"] = serde_json::json!("bad name")));
        assert!(bad(&|v| v["cli"]["project"]["mode"] = serde_json::json!("path")));
        assert!(bad(&|v| v["cli"]["project"]["readOnly"] = serde_json::json!(["../x"])));
        assert!(bad(&|v| v["cli"]["project"]["readOnly"] = serde_json::json!(["/abs"])));
        assert!(bad(
            &|v| v["cli"]["project"]["readOnlyIfPresent"] = serde_json::json!(["a/../b"])
        ));
        assert!(bad(&|v| v["cli"]["project"]["mode"] = serde_json::json!("cwd-git-root")));
        for m in ["", ".", "..", "a/b"] {
            assert!(
                bad(&|v| v["cli"]["project"]["rootMarkers"] = serde_json::json!([m])),
                "{:?}",
                m
            );
        }
        // removed options (no tool-specific configuration) are unknown keys
        assert!(bad(&|v| v["cli"]["gitConfig"] = serde_json::json!(true)));
        assert!(bad(
            &|v| v["cli"]["project"]["repositoryMetadata"] = serde_json::json!("protect")
        ));
        assert!(bad(&|v| v["cli"]["nixDaemon"] = serde_json::json!(true)));
        // the untrusted proxy: a store path, only with the daemon and
        // nixDaemonTrust = "untrusted"
        let nix = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nix/bin/nix"; // pragma: allowlist secret
        let daemon = |v: &mut serde_json::Value| {
            v["cli"]["nixStore"] = serde_json::json!("all");
            v["cli"]["nixDaemon"] = serde_json::json!(true);
        };
        assert!(bad(&|v| {
            daemon(v);
            v["cli"]["nixDaemonTrust"] = serde_json::json!("trusted");
        }));
        assert!(bad(&|v| {
            daemon(v);
            v["cli"]["nixDaemonTrust"] = serde_json::json!("inherit");
            v["cli"]["nixDaemonProxy"] = serde_json::json!(nix);
        }));
        assert!(bad(&|v| {
            daemon(v);
            v["cli"]["nixDaemonProxy"] = serde_json::json!(nix);
        }));
        assert!(bad(&|v| {
            daemon(v);
            v["cli"]["nixDaemonTrust"] = serde_json::json!("untrusted");
            v["cli"]["nixDaemonProxy"] = serde_json::json!("/usr/bin/nix");
        }));
        assert!(bad(&|v| {
            v["cli"]["nixDaemonTrust"] = serde_json::json!("untrusted");
            v["cli"]["nixDaemonProxy"] = serde_json::json!(nix);
        }));
        assert!(bad(&|v| v["cli"]["shell"] = serde_json::json!("/bin/sh")));
        assert!(bad(
            &|v| v["cli"]["binds"] = serde_json::json!([{"src": "rel", "mode": "ro"}])
        ));
        assert!(bad(
            &|v| v["cli"]["binds"] = serde_json::json!([{"src": "/x", "mode": "dev"}])
        ));
        assert!(bad(&|v| v["cli"]["bogus"] = serde_json::json!(1)));
        // a bind's readOnly: relative paths, and only for a read-write bind
        for (mode, ro) in [("rw", "/abs"), ("rw", "a/../b"), ("rw", ""), ("ro", "hooks")] {
            assert!(
                bad(&|v| v["cli"]["binds"] =
                    serde_json::json!([{"src": "~/.config/tool", "mode": mode, "readOnly": [ro]}])),
                "{} {:?}",
                mode,
                ro
            );
        }
        // a GUI profile cannot claim the cli source
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["match"]["method"] = serde_json::json!("cli");
        assert!(Profile::from_json(&v.to_string()).is_err());
        // valid variants
        let mut v: serde_json::Value = serde_json::from_str(EX_CLI).unwrap();
        v["cli"]["project"] =
            serde_json::json!({"mode": "path", "path": "/srv/p", "rootMarkers": [], "readOnly": [".envrc", "a/b"]});
        v["cli"]["nixStore"] = serde_json::json!("all");
        v["cli"]["nixDaemon"] = serde_json::json!(true);
        v["cli"]["binds"] = serde_json::json!([{"src": "~/.ssh/known_hosts", "dest": "~/.ssh/known_hosts", "mode": "ro", "optional": true},
                                                {"src": "~/.config/tool", "mode": "rw", "readOnly": ["hooks", "a/settings.json"]}]);
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert_eq!(p.cli.unwrap().binds[1].read_only, vec!["hooks", "a/settings.json"]);
        v["cli"]["nixDaemonTrust"] = serde_json::json!("untrusted");
        v["cli"]["nixDaemonProxy"] = serde_json::json!("/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nix/bin/nix"); // pragma: allowlist secret
        let p = Profile::from_json(&v.to_string()).unwrap().cli.unwrap();
        assert_eq!(p.nix_daemon_trust.as_deref(), Some("untrusted"));
        assert!(p.nix_daemon_proxy.is_some());
        v["cli"]["nixDaemonTrust"] = serde_json::json!("inherit");
        v["cli"].as_object_mut().unwrap().remove("nixDaemonProxy");
        Profile::from_json(&v.to_string()).unwrap();
        let mut v: serde_json::Value = serde_json::from_str(EX_CLI).unwrap();
        v["cli"]["project"]["rootMarkers"] = serde_json::json!([".git", "flake.nix"]);
        Profile::from_json(&v.to_string()).unwrap();
        // readOnlyIfPresent is optional (profiles built before it existed)
        let mut v: serde_json::Value = serde_json::from_str(EX_CLI).unwrap();
        v["cli"]["project"].as_object_mut().unwrap().remove("readOnlyIfPresent");
        assert!(Profile::from_json(&v.to_string())
            .unwrap()
            .cli
            .unwrap()
            .project
            .read_only_if_present
            .is_empty());
    }

    #[test]
    fn bad_app_id() {
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["appId"] = serde_json::json!("org.gnome");
        assert!(Profile::from_json(&v.to_string()).is_err());
    }
}
