// SPDX-License-Identifier: GPL-3.0-or-later
//
// The flatnix profile (launcher/profile.schema.json, docs/profile-schema.md)
// and the host closure index (host.json).

use std::collections::BTreeMap;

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
    pub package: MatchPackage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_files: Option<Vec<String>>,
    /// `null` when the primary desktop file already is `<appId>.desktop`.
    #[serde(default)]
    pub alias: Option<String>,
    pub layers: Vec<String>,
    pub dropped: Vec<Dropped>,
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
}

/// Most `command.extraArgs` entries a profile may carry.
pub const EXTRA_ARGS_MAX: usize = 16;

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
    /// Merge `/etc/flatnix/overrides` and `$XDG_DATA_HOME/flatnix/overrides`
    /// at launch (docs/roadmap-v2.md section 5). Off unless the profile
    /// says so; absent in older profiles.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub runtime_overrides: bool,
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

/// Is a store path with optional sub path (`storePath` in the schema).
pub fn is_store_path(p: &str) -> bool {
    match util::store_root(p) {
        Some(_) => !p.contains('\0') && !p.contains('\n'),
        None => false,
    }
}

fn is_abs(p: &str) -> bool {
    p.starts_with('/') && !p.contains('\0') && !p.contains('\n')
}

/// First component of `xdg-run/<sub>` that flatnix refuses (architecture.md 5.3).
pub const REFUSED_XDG_RUN: &[&str] = &[".flatpak", ".flatpak-helper", ".dbus-proxy", ".flatnix", "flatpak-info"];

/// Lexical refusal check for one filesystem token (as stored in a profile).
pub fn filesystem_is_refused(token: &str) -> bool {
    let (t, _) = context::parse_negated(token);
    let path = t.split(':').next().unwrap_or("");
    if let Some(sub) = path.strip_prefix("xdg-run/") {
        let first = sub.trim_start_matches('/').split('/').next().unwrap_or("");
        return REFUSED_XDG_RUN.contains(&first);
    }
    false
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

    /// Schema-level and semantic checks that do not touch the filesystem.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1 {
            return Err(format!("unsupported schemaVersion {}", self.schema_version));
        }
        if !context::is_valid_app_id(&self.app_id) {
            return Err(format!("invalid appId {:?}", self.app_id));
        }
        match self.match_.source.as_str() {
            "flathub" | "strict" | "empty" => {}
            s => return Err(format!("invalid match.source {:?}", s)),
        }
        match self.match_.method.as_str() {
            "override" | "metainfo" | "launchable" | "desktop-id" | "alias" | "heuristic" | "own-id"
            | "synthesized" => {}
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
                if !f.ld_so_conf.is_empty() || !f.glibc_etc.is_empty() {
                    return Err("fhs.ldSoConf/glibcEtc need fhs.rootfs".into());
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
        if !context::X11_POLICIES.contains(&o.x11.as_str()) {
            return Err(format!("invalid options.x11 {:?}", o.x11));
        }
        if !matches!(o.landlock.as_str(), "auto" | "require" | "off") {
            return Err(format!("invalid options.landlock {:?}", o.landlock));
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
        for f in &self.permissions.context.filesystems {
            if filesystem_is_refused(f) {
                return Err(format!("refused filesystem {:?} (architecture.md 5.3)", f));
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
        Context::from_profile(&self.permissions)?;
        Ok(())
    }
}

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
    fn host_theming_default_on() {
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"].as_object_mut().unwrap().remove("hostTheming");
        assert!(Profile::from_json(&v.to_string()).unwrap().options.host_theming);
        v["options"]["hostTheming"] = serde_json::json!(false);
        assert!(!Profile::from_json(&v.to_string()).unwrap().options.host_theming);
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

    #[test]
    fn bad_app_id() {
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["appId"] = serde_json::json!("org.gnome");
        assert!(Profile::from_json(&v.to_string()).is_err());
    }
}
