// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Port of Flatpak's permission model (common/flatpak-context.c at
//! flatpak 7f83d9ed987b3bc00aeff005cca4ff7df09f635a).
//
// Flatpak's notices for that file:
//   Copyright © 2014-2018 Red Hat, Inc
//   Copyright © 2024 GNOME Foundation, Inc.
//   Authors: Alexander Larsson <alexl@redhat.com>
//            Georges Basile Stavracas Neto <georges.stavracas@gmail.com>
//            Hubert Figuière <hub@figuiere.net>
//!
//! Used by flatnix-run (evaluate + serialize to /.flatpak-info) and by
//! flatnix-profile-tool (parse finish-args, check profiles). The build-time
//! builder (lib/mkprofile, Python) carries its own port of the same code;
//! both mirror Flatpak's own permission test cases.

pub mod finish_args;

use std::collections::BTreeMap;

use crate::keyfile::KeyFile;
use crate::profile::{ProfileContext, ProfilePermissions, ProfileUsb};
use crate::util;

pub use finish_args::{parse_finish_args, FinishArgError};

/// Same order as Flatpak's enums: the index is the bit number.
pub const SHARES: &[&str] = &["network", "ipc"];
pub const SOCKETS: &[&str] = &[
    "x11",
    "wayland",
    "pulseaudio",
    "session-bus",
    "system-bus",
    "fallback-x11",
    "ssh-auth",
    "pcsc",
    "cups",
    "gpg-agent",
    "inherit-wayland-socket",
];
pub const DEVICES: &[&str] = &["dri", "all", "kvm", "shm", "input", "usb"];
pub const FEATURES: &[&str] = &["devel", "multiarch", "bluetooth", "canbus", "per-app-dev-shm"];
pub const SPECIAL_FILESYSTEMS: &[&str] = &["home", "host", "host-etc", "host-os", "host-reset", "host-root"];
pub const CONDITIONS: &[&str] = &[
    "true",
    "false",
    "has-input-device",
    "has-usb-device",
    "has-wayland",
    "has-usb-portal",
];

pub const SHARED_NETWORK: u32 = 1 << 0;
pub const SHARED_IPC: u32 = 1 << 1;

pub const SOCKET_X11: u32 = 1 << 0;
pub const SOCKET_WAYLAND: u32 = 1 << 1;
pub const SOCKET_PULSEAUDIO: u32 = 1 << 2;
pub const SOCKET_SESSION_BUS: u32 = 1 << 3;
pub const SOCKET_SYSTEM_BUS: u32 = 1 << 4;
pub const SOCKET_FALLBACK_X11: u32 = 1 << 5;
pub const SOCKET_SSH_AUTH: u32 = 1 << 6;
pub const SOCKET_PCSC: u32 = 1 << 7;
pub const SOCKET_CUPS: u32 = 1 << 8;
pub const SOCKET_GPG_AGENT: u32 = 1 << 9;
pub const SOCKET_INHERIT_WAYLAND_SOCKET: u32 = 1 << 10;

pub const DEVICE_DRI: u32 = 1 << 0;
pub const DEVICE_ALL: u32 = 1 << 1;
pub const DEVICE_KVM: u32 = 1 << 2;
pub const DEVICE_SHM: u32 = 1 << 3;
pub const DEVICE_INPUT: u32 = 1 << 4;
pub const DEVICE_USB: u32 = 1 << 5;

pub const FEATURE_DEVEL: u32 = 1 << 0;
pub const FEATURE_MULTIARCH: u32 = 1 << 1;
pub const FEATURE_BLUETOOTH: u32 = 1 << 2;
pub const FEATURE_CANBUS: u32 = 1 << 3;
pub const FEATURE_PER_APP_DEV_SHM: u32 = 1 << 4;

pub const CONDITION_TRUE: u32 = 1 << 0;
pub const CONDITION_FALSE: u32 = 1 << 1;
pub const CONDITION_HAS_INPUT_DEV: u32 = 1 << 2;
pub const CONDITION_HAS_USB_DEV: u32 = 1 << 3;
pub const CONDITION_HAS_WAYLAND: u32 = 1 << 4;
pub const CONDITION_HAS_USB_PORTAL: u32 = 1 << 5;

/// `flatpak_context_true_conditions`: `has-input-device` and `has-usb-device`
/// are true because Flatpak (and flatnix) implement those devices.
pub const TRUE_CONDITIONS: u32 = CONDITION_TRUE | CONDITION_HAS_INPUT_DEV | CONDITION_HAS_USB_DEV;

pub fn bitmask_from_string(name: &str, names: &[&str]) -> u32 {
    names.iter().position(|n| *n == name).map(|i| 1u32 << i).unwrap_or(0)
}

pub fn parse_negated(option: &str) -> (&str, bool) {
    match option.strip_prefix('!') {
        Some(rest) => (rest, true),
        None => (option, false),
    }
}

/// `FlatpakPermission`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permission {
    pub allowed: bool,
    pub reset: bool,
    pub conditionals: Vec<String>,
    // deserialization-only state (backwards compat handling)
    disallow_if_conditional: bool,
    disallow_if_conditional_original_reset: bool,
    disallow_if_conditional_original_conditionals: Vec<String>,
}

impl Permission {
    fn dup(&self) -> Permission {
        Permission {
            allowed: self.allowed,
            reset: self.reset,
            conditionals: self.conditionals.clone(),
            ..Default::default()
        }
    }

    pub fn set_not_allowed(&mut self) {
        self.allowed = false;
        self.reset = true;
        self.conditionals.clear();
    }

    pub fn set_allowed(&mut self) {
        self.allowed = true;
        self.reset = true;
        self.conditionals.clear();
    }

    pub fn set_allowed_if(&mut self, condition: &str) {
        if self.allowed {
            return;
        }
        if self.conditionals.iter().any(|c| c == condition) {
            return;
        }
        self.conditionals.push(condition.to_string());
        self.conditionals.sort();
    }

    fn serialize(&self, name: &str, res: &mut Vec<String>, flatten: bool) {
        if self.allowed {
            res.push(name.to_string());
        } else if !self.conditionals.is_empty() {
            if self.reset && !flatten {
                res.push(format!("!{}", name));
            }
            res.push(name.to_string());
            for c in &self.conditionals {
                res.push(format!("if:{}:{}", name, c));
            }
        } else if !flatten {
            res.push(format!("!{}", name));
        }
    }

    fn to_args(&self, argname: &str, noargname: &str, name: &str, args: &mut Vec<String>) {
        if self.allowed {
            args.push(format!("--{}={}", argname, name));
        } else if !self.conditionals.is_empty() {
            if self.reset {
                args.push(format!("--{}={}", noargname, name));
            }
            for c in &self.conditionals {
                args.push(format!("--{}-if={}:{}", argname, name, c));
            }
        } else {
            args.push(format!("--{}={}", noargname, name));
        }
    }

    fn deserialize(&mut self, negated: bool, maybe_condition: Option<&str>) {
        match maybe_condition {
            None => {
                if negated {
                    self.allowed = false;
                    self.reset = true;
                } else {
                    self.disallow_if_conditional = true;
                    self.disallow_if_conditional_original_reset = self.reset;
                    std::mem::swap(
                        &mut self.conditionals,
                        &mut self.disallow_if_conditional_original_conditionals,
                    );
                    self.allowed = true;
                    self.reset = true;
                }
            }
            Some(cond) => {
                if self.disallow_if_conditional {
                    self.allowed = false;
                    self.reset = self.disallow_if_conditional_original_reset;
                    self.disallow_if_conditional = false;
                    std::mem::swap(
                        &mut self.conditionals,
                        &mut self.disallow_if_conditional_original_conditionals,
                    );
                    self.disallow_if_conditional_original_conditionals.clear();
                }
                self.conditionals.push(cond.to_string());
                self.conditionals.sort();
            }
        }
    }

    fn merge(&mut self, other: &Permission) {
        if other.reset {
            self.reset = true;
            self.conditionals.clear();
        }
        self.allowed = other.allowed;
        for c in &other.conditionals {
            if !self.conditionals.contains(c) {
                self.conditionals.push(c.clone());
            }
        }
        self.conditionals.sort();
        // `allowed` with conditionals is possible: Flatpak's deserialization
        // swaps them back in when the bare name repeats (["if:x11:c", "x11",
        // "x11"]). They are inert while allowed (serialize, to_args and
        // compute_allowed look at `allowed` first).
    }

    /// `flatpak_permission_compute_allowed`.
    pub fn compute_allowed(&self, evaluator: &mut dyn FnMut(u32) -> bool) -> bool {
        if self.allowed {
            return true;
        }
        for conditional in &self.conditionals {
            let (cond_str, negated) = parse_negated(conditional);
            let condition = bitmask_from_string(cond_str, CONDITIONS);
            if condition == 0 {
                continue;
            }
            if condition & TRUE_CONDITIONS != 0 {
                if !negated {
                    return true;
                }
                continue;
            }
            // Only has-wayland and has-usb-portal reach the evaluator; every
            // other condition ("false") evaluates to FALSE as in
            // flatpak_run_evaluate_conditions.
            let value = if condition & (CONDITION_HAS_WAYLAND | CONDITION_HAS_USB_PORTAL) != 0 {
                evaluator(condition)
            } else {
                false
            };
            if value == !negated {
                return true;
            }
        }
        false
    }

    /// [+] `self` narrowed by `other`: a permission that allows no more
    /// than `self` and no more than `other`, whatever its conditions
    /// evaluate to; `None` when that is `self` (nothing to narrow).
    /// Conditionals are OR-ed (compute_allowed), so the conditionals two
    /// not-allowed permissions share are a subset of each. Used by
    /// Context::restrict_to, which must never grant (adds_permissions is a
    /// lexical diff and not a test of that).
    fn narrowed_by(&self, other: &Permission) -> Option<Permission> {
        if other.allowed || (!self.allowed && self.conditionals.is_empty()) {
            return None;
        }
        let conditionals: Vec<String> = if self.allowed {
            other.conditionals.clone()
        } else {
            let kept: Vec<String> = self
                .conditionals
                .iter()
                .filter(|c| other.conditionals.contains(c))
                .cloned()
                .collect();
            if kept.len() == self.conditionals.len() {
                return None;
            }
            kept
        };
        Some(Permission {
            allowed: false,
            reset: true,
            conditionals,
            ..Default::default()
        })
    }

    /// `flatpak_permission_adds_permissions`: Flatpak's report-oriented
    /// diff, which compares conditionals as sorted strings. It is not a
    /// semantic subset test (`if:all:true` "adds nothing" over
    /// `if:all:!has-input-device`), so it must not decide what a
    /// restriction may adopt (Permission::narrowed_by does that).
    fn adds_permissions(old: &Permission, new: &Permission) -> bool {
        if old.allowed {
            return false;
        }
        if new.allowed {
            return true;
        }
        if new.conditionals.len() > old.conditionals.len() {
            return true;
        }
        let (mut i, mut j) = (0, 0);
        while i < old.conditionals.len() && j < new.conditionals.len() {
            match old.conditionals[i].cmp(&new.conditionals[j]) {
                std::cmp::Ordering::Equal => {
                    i += 1;
                    j += 1;
                }
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => return true,
            }
        }
        j < new.conditionals.len()
    }
}

/// A `GHashTable` of name -> FlatpakPermission. BTreeMap iteration is the
/// sorted order Flatpak uses for serialization.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Permissions(pub BTreeMap<String, Permission>);

impl Permissions {
    fn ensure(&mut self, name: &str) -> &mut Permission {
        self.0.entry(name.to_string()).or_default()
    }
    pub fn set_not_allowed(&mut self, name: &str) {
        self.ensure(name).set_not_allowed();
    }
    pub fn set_allowed(&mut self, name: &str) {
        self.ensure(name).set_allowed();
    }
    pub fn set_allowed_if(&mut self, name: &str, condition: &str) {
        self.ensure(name).set_allowed_if(condition);
    }
    pub fn allows_unconditionally(&self, name: &str) -> bool {
        self.0.get(name).map(|p| p.allowed).unwrap_or(false)
    }

    /// The `x11` permission compute_allowed evaluates: an allowed
    /// `fallback-x11` makes it (also) `if:x11:!has-wayland`, and turns an
    /// allowed `x11` into that conditional.
    fn effective_x11(&self) -> Permission {
        let mut x11 = self.0.get("x11").map(Permission::dup).unwrap_or_default();
        if self.allows_unconditionally("fallback-x11") {
            x11.allowed = false;
            x11.set_allowed_if("!has-wayland");
        }
        x11
    }

    pub fn to_args(&self, argname: &str, noargname: &str, args: &mut Vec<String>) {
        for (name, p) in &self.0 {
            p.to_args(argname, noargname, name, args);
        }
    }

    pub fn to_strv(&self, flatten: bool) -> Vec<String> {
        let mut res = Vec::new();
        for (name, p) in &self.0 {
            p.serialize(name, &mut res, flatten);
        }
        res
    }

    pub fn compute_allowed(&self, names: &[&str], evaluator: &mut dyn FnMut(u32) -> bool) -> u32 {
        let mut bitmask = 0;
        for (i, name) in names.iter().enumerate() {
            if let Some(p) = self.0.get(*name) {
                if p.compute_allowed(evaluator) {
                    bitmask |= 1 << i;
                }
            }
        }
        bitmask
    }

    /// `flatpak_permissions_from_strv`. Unknown names are kept (Flatpak keeps
    /// them too; they simply never map to a bit).
    pub fn from_strv<S: AsRef<str>>(&mut self, strv: &[S]) -> Result<(), String> {
        for s in strv {
            let s = s.as_ref();
            let tokens: Vec<&str> = s.splitn(3, ':').collect();
            let (name, negated, condition) = if tokens[0] == "if" {
                if tokens.len() != 3 {
                    return Err(format!("Invalid permission syntax: {}", s));
                }
                (tokens[1], false, Some(tokens[2]))
            } else {
                if tokens.len() != 1 {
                    return Err(format!("Invalid permission syntax: {}", s));
                }
                let (n, neg) = parse_negated(tokens[0]);
                (n, neg, None)
            };
            self.ensure(name).deserialize(negated, condition);
        }
        Ok(())
    }

    pub fn merge(&mut self, other: &Permissions) {
        if let Some(x11) = other.0.get("x11") {
            if x11.reset {
                self.0.remove("fallback-x11");
            }
        }
        for (name, op) in &other.0 {
            match self.0.get_mut(name) {
                Some(p) => p.merge(op),
                None => {
                    self.0.insert(name.clone(), op.dup());
                }
            }
        }
    }

    pub fn adds_permissions(old: &Permissions, new: &Permissions) -> bool {
        for (name, np) in &new.0 {
            match old.0.get(name) {
                Some(op) => {
                    if Permission::adds_permissions(op, np) {
                        return true;
                    }
                }
                None => {
                    if np.allowed || !np.conditionals.is_empty() {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// `FlatpakFilesystemMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FsMode {
    None = 0,
    ReadOnly = 1,
    ReadWrite = 2,
    Create = 3,
}

/// `FlatpakPolicy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Policy {
    None = 0,
    See = 1,
    Talk = 2,
    Own = 3,
}

impl Policy {
    pub fn parse(s: &str) -> Option<Policy> {
        match s {
            "none" => Some(Policy::None),
            "see" => Some(Policy::See),
            "talk" => Some(Policy::Talk),
            "own" => Some(Policy::Own),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Policy::None => "none",
            Policy::See => "see",
            Policy::Talk => "talk",
            Policy::Own => "own",
        }
    }
}

/// Error from `flatpak_context_parse_filesystem`. `invalid_data` mirrors
/// G_IO_ERROR_INVALID_DATA (bad characters: hard failure even in metadata).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsParseError {
    pub invalid_data: bool,
    pub msg: String,
}

/// The `xdg-*` filesystem tokens that stand alone, unlike `xdg-run/<sub>`.
pub const XDG_DIRS: &[&str] = &[
    "xdg-desktop",
    "xdg-documents",
    "xdg-download",
    "xdg-music",
    "xdg-pictures",
    "xdg-public-share",
    "xdg-templates",
    "xdg-videos",
    "xdg-data",
    "xdg-cache",
    "xdg-config",
];

/// Prefix kinds for `xdg-*` filesystem tokens.
pub fn xdg_user_dir_prefix(filesystem: &str) -> Option<(&str, &str)> {
    let (prefix, rest) = match filesystem.find('/') {
        Some(i) => (&filesystem[..i], filesystem[i..].trim_start_matches('/')),
        None => (filesystem, ""),
    };
    (XDG_DIRS.contains(&prefix) || (prefix == "xdg-run" && !rest.is_empty())).then_some((prefix, rest))
}

/// `parse_filesystem_flags`. `strict`: an unknown mode suffix is an error
/// (see `parse_filesystem_strict`).
fn parse_filesystem_flags(filesystem: &str, negated: bool, strict: bool) -> Result<(String, FsMode), FsParseError> {
    let fail = |m: String| FsParseError {
        invalid_data: false,
        msg: m,
    };
    let mut s = String::new();
    let mut chars = filesystem.char_indices().peekable();
    let mut suffix_start: Option<usize> = None;
    while let Some((i, c)) = chars.next() {
        if c == ':' {
            suffix_start = Some(i);
            break;
        }
        if c == '\\' {
            if let Some((_, n)) = chars.next() {
                s.push(n);
            }
        } else {
            s.push(c);
        }
    }
    let mut mode = if negated { FsMode::None } else { FsMode::ReadWrite };
    let mut reset = false;

    if s == "host-reset" {
        reset = true;
        if !negated {
            return Err(fail(format!(
                "Filesystem token \"{}\" is only applicable for --nofilesystem",
                s
            )));
        }
        if suffix_start.is_some() {
            return Err(fail(format!("Filesystem token \"{}\" cannot be used with a suffix", s)));
        }
    }

    if let Some(i) = suffix_start {
        let suffix = &filesystem[i + 1..];
        match suffix {
            "ro" => mode = FsMode::ReadOnly,
            "rw" => mode = FsMode::ReadWrite,
            "create" => mode = FsMode::Create,
            "reset" => reset = true,
            "" => {}
            other if strict => {
                return Err(fail(format!(
                    "Unexpected filesystem suffix \":{}\" in {:?} (valid: :ro, :rw, :create, and :reset with \
                     --nofilesystem=host)",
                    other, filesystem
                )));
            }
            other => {
                crate::debug(&format!("Unexpected filesystem suffix {}, ignoring", other));
            }
        }
        if negated && mode != FsMode::None {
            mode = FsMode::None;
        }
        if reset {
            if !negated {
                return Err(fail(format!(
                    "Filesystem suffix \"{}\" only applies to --nofilesystem",
                    suffix
                )));
            }
            if s != "host" {
                return Err(fail(format!(
                    "Filesystem suffix \"{}\" can only be applied to --nofilesystem=host",
                    suffix
                )));
            }
            s.push_str("-reset");
        }
    }
    Ok((s, mode))
}

/// `flatpak_context_parse_filesystem`.
pub fn parse_filesystem(filesystem_and_mode: &str, negated: bool) -> Result<(String, FsMode), FsParseError> {
    parse_filesystem_with(filesystem_and_mode, negated, false)
}

/// [+] `parse_filesystem` that refuses an unknown mode suffix (`:rwx`,
/// `:RO`), which Flatpak only warns about and then grants read-write
/// (mkprofile's `strict`). A profile's filesystems are read with it
/// (`Context::from_profile`): mkprofile writes only the suffixes it knows,
/// so another one is a profile that would silently grant more than it says.
pub fn parse_filesystem_strict(filesystem_and_mode: &str, negated: bool) -> Result<(String, FsMode), FsParseError> {
    parse_filesystem_with(filesystem_and_mode, negated, true)
}

fn parse_filesystem_with(
    filesystem_and_mode: &str,
    negated: bool,
    strict: bool,
) -> Result<(String, FsMode), FsParseError> {
    util::validate_path_characters(filesystem_and_mode).map_err(|m| FsParseError {
        invalid_data: true,
        msg: m,
    })?;
    let (mut fs, mode) = parse_filesystem_flags(filesystem_and_mode, negated, strict)?;

    if fs.ends_with("/..") || fs.contains("/../") {
        return Err(FsParseError {
            invalid_data: false,
            msg: format!("Filesystem location \"{}\" contains \"..\"", fs),
        });
    }

    if fs.contains('/') {
        // Convert "//" and "/./" to "/"
        loop {
            let before = fs.len();
            fs = fs.replace("//", "/").replace("/./", "/");
            if fs.len() == before {
                break;
            }
        }
        // Eliminate trailing "/." or "/"
        loop {
            if fs.len() > 1 && fs.ends_with('/') {
                fs.pop();
            } else if fs.ends_with("/.") {
                fs.truncate(fs.len() - 2);
                if fs.is_empty() {
                    fs.push('/');
                }
            } else {
                break;
            }
        }
        if fs == "/" {
            return Err(FsParseError {
                invalid_data: false,
                msg: "--filesystem=/ is not available, use --filesystem=host for a similar result".into(),
            });
        }
        // [+] `host-reset/` only becomes the reset marker here, after the
        // token check in `parse_filesystem_flags`: the same rule applies.
        // Flatpak grants nothing for it (`take_filesystem` returns on a
        // non-hidden `host-reset`); taken as it was, it would grant `host`.
        if fs == "host-reset" && !negated {
            return Err(FsParseError {
                invalid_data: false,
                msg: "Filesystem token \"host-reset\" is only applicable for --nofilesystem".into(),
            });
        }
    }

    if SPECIAL_FILESYSTEMS.contains(&fs.as_str())
        || xdg_user_dir_prefix(&fs).is_some()
        || fs.starts_with("~/")
        || fs.starts_with('/')
    {
        return Ok((fs, mode));
    }
    if fs == "~" {
        return Ok(("home".into(), mode));
    }
    if let Some(rest) = fs.strip_prefix("home/") {
        return Ok((format!("~/{}", rest), mode));
    }
    Err(FsParseError {
        invalid_data: false,
        msg: format!(
            "Unknown filesystem location {}, valid locations are: host, host-os, host-etc, host-root, home, xdg-*[/…], ~/dir, /dir",
            fs
        ),
    })
}

/// `unparse_filesystem_flags`.
pub fn unparse_filesystem_flags(path: &str, mode: FsMode) -> String {
    let mut s = String::new();
    for c in path.chars() {
        match c {
            ':' => s.push_str("\\:"),
            '\\' => s.push_str("\\\\"),
            c => s.push(c),
        }
    }
    match mode {
        FsMode::ReadOnly => s.push_str(":ro"),
        FsMode::Create => s.push_str(":create"),
        FsMode::ReadWrite => {}
        FsMode::None => {
            s.insert(0, '!');
            // [+] only the `host-reset` marker is `host:reset`: a hidden path
            // that merely ends in `-reset` (`!/a-reset`) is written as itself,
            // or it would read back as an invalid `:reset` suffix
            if s == "!host-reset" {
                s = "!host:reset".to_string();
            }
        }
    }
    s
}

/// `flatpak_verify_dbus_name`: a well-known (non-unique) bus name,
/// optionally ending in `.*`.
pub fn verify_dbus_name(name: &str) -> bool {
    let part = name.strip_suffix(".*").unwrap_or(name);
    is_dbus_name(part) && !part.starts_with(':')
}

/// `g_dbus_is_name` for well-known names.
fn is_dbus_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 255 || s.starts_with('.') {
        return false;
    }
    let elems: Vec<&str> = s.split('.').collect();
    if elems.len() < 2 {
        return false;
    }
    for e in elems {
        if e.is_empty() {
            return false;
        }
        let b = e.as_bytes();
        if b[0].is_ascii_digit() {
            return false;
        }
        if !b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-') {
            return false;
        }
    }
    true
}

/// The X11 policies of `options.x11` (docs/wayland-only.md 2.1).
pub const X11_POLICIES: &[&str] = &["flatpak", "wayland-preferred", "deny"];

/// Why a profile's `context.sockets` contradicts X11 policy `mode`, or
/// None (mkprofile's `x11_policy_conflict`). The launcher refuses such a
/// profile instead of repairing it, so the profile and `/.flatpak-info`
/// never diverge.
pub fn x11_policy_conflict(sockets: &[String], mode: &str) -> Option<String> {
    // Parsed with Flatpak's rules (flatpak_permissions_from_strv), not
    // matched as strings: a bare name followed by `if:<name>:...` is only a
    // conditional grant, so a bare `fallback-x11` next to
    // `if:fallback-x11:<cond>` does not make an unconditional `x11` harmless.
    let mut t = Permissions(BTreeMap::new());
    if let Err(e) = t.from_strv(sockets) {
        return Some(e);
    }
    // Some(true): unconditional, Some(false): conditional only
    let grant = |n: &str| match t.0.get(n) {
        Some(p) if p.allowed => Some(true),
        Some(p) if !p.conditionals.is_empty() => Some(false),
        _ => None,
    };
    let (wayland, x11, fallback) = (grant("wayland"), grant("x11"), grant("fallback-x11"));
    match mode {
        "deny" if x11.is_some() || fallback.is_some() => Some("x11 = deny, but the profile grants X11".into()),
        "wayland-preferred"
            if wayland.is_some() && (x11 == Some(false) || (x11 == Some(true) && fallback != Some(true))) =>
        {
            Some("x11 = wayland-preferred, but the profile grants x11 next to wayland".into())
        }
        _ => None,
    }
}

/// `xdp_is_valid_app_id` (xdg-desktop-portal shared/xdp-utils.c).
pub fn is_valid_app_id(s: &str) -> bool {
    if s.is_empty() || s.len() > 255 {
        return false;
    }
    let elems: Vec<&str> = s.split('.').collect();
    if elems.len() < 3 {
        return false;
    }
    let last = elems.len() - 1;
    for (i, e) in elems.iter().enumerate() {
        let b = e.as_bytes();
        if b.is_empty() || b[0].is_ascii_digit() {
            return false;
        }
        for &c in b {
            let ok = c.is_ascii_alphanumeric() || c == b'_' || (c == b'-' && i == last);
            if !ok {
                return false;
            }
        }
    }
    true
}

/// `flatpak_usb_parse_usb` and `flatpak_usb_query_print`: the canonical
/// form of one USB query, or why Flatpak refuses it. Rules are joined by
/// `+`: `all`, `cls:CC:SS` or `cls:CC:*`, `vnd:VVVV`, `dev:PPPP` (hex,
/// printed in lower case); each rule type at most once, `all` alone, and
/// `dev` only next to `vnd`.
pub fn parse_usb_query(q: &str) -> Result<String, String> {
    let hex = |s: &str, n: usize| -> Option<u32> {
        if s.len() == n && s.bytes().all(|c| c.is_ascii_hexdigit()) {
            u32::from_str_radix(s, 16).ok()
        } else {
            None
        }
    };
    if q.is_empty() {
        return Err("Empty USB query".into());
    }
    let mut printed: Vec<String> = Vec::new();
    let mut types: Vec<&str> = Vec::new();
    for rule in q.split('+') {
        let parts: Vec<&str> = rule.split(':').collect();
        if parts.len() > 3 {
            return Err(format!("USB device queries must be in the form TYPE:DATA: {:?}", rule));
        }
        let t = parts[0];
        let p = match (t, parts.len()) {
            ("all", 1) => "all".to_string(),
            ("all", _) => return Err("USB device query 'all' must not have data".into()),
            ("cls", 3) => {
                let c = hex(parts[1], 2).ok_or_else(|| format!("Invalid USB class in {:?}", rule))?;
                if parts[2] == "*" {
                    format!("cls:{:02x}:*", c)
                } else {
                    let sc = hex(parts[2], 2).ok_or_else(|| format!("Invalid USB subclass in {:?}", rule))?;
                    format!("cls:{:02x}:{:02x}", c, sc)
                }
            }
            ("cls", _) => {
                return Err("USB query rule 'cls' must be in the form CLASS:SUBCLASS or CLASS:*".into());
            }
            ("vnd" | "dev", 2) if hex(parts[1], 4).is_some() => {
                format!("{}:{:04x}", t, hex(parts[1], 4).unwrap_or_default())
            }
            ("vnd" | "dev", _) => {
                return Err(format!(
                    "USB query rule '{}' must have a valid 4-digit hexadecimal id",
                    t
                ));
            }
            _ => return Err(format!("Unknown USB query rule {}", t)),
        };
        if types.contains(&t) {
            return Err(format!(
                "Multiple USB query rules of the same type is not supported: {:?}",
                q
            ));
        }
        types.push(t);
        printed.push(p);
    }
    if types.contains(&"all") && types.len() > 1 {
        return Err(format!("'all' must not contain extra query rules: {:?}", q));
    }
    if types.contains(&"dev") && !types.contains(&"vnd") {
        return Err(format!("USB queries with 'dev' must also specify vendors: {:?}", q));
    }
    Ok(printed.join("+"))
}

/// `FlatpakContext`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Context {
    pub shares: Permissions,
    pub sockets: Permissions,
    pub devices: Permissions,
    pub features: Permissions,
    /// filename or special filesystem name -> mode; insertion order is kept
    /// so output is deterministic.
    pub filesystems: Vec<(String, FsMode)>,
    pub persistent: Vec<String>,
    pub session_bus: BTreeMap<String, Policy>,
    pub system_bus: BTreeMap<String, Policy>,
    pub a11y_bus: BTreeMap<String, Policy>,
    /// `None` = unset.
    pub env: BTreeMap<String, Option<String>>,
    /// "subsystem.key" -> values (a leading `!` means removed).
    pub generic_policy: BTreeMap<String, Vec<String>>,
    pub usb_enumerable: Vec<String>,
    pub usb_hidden: Vec<String>,
    /// `[X-DConf]`, copied verbatim (flatnix; not part of FlatpakContext).
    pub dconf: BTreeMap<String, String>,
}

/// [+] `s` for a terminal line: every character but a space that is not
/// graphic (`g_unichar_isgraph`: control and format characters such as
/// bidirectional overrides, other spaces, unassigned code points) escaped
/// (`\u{1b}`, `\u{202e}`), and at most `max` characters, the last one `…`
/// when it was cut. For text that came from a file another program could
/// have written.
pub fn for_terminal(s: &str, max: usize) -> String {
    let mut out: String = s
        .chars()
        .take(max + 1) // the rest would be cut: a file's line can be long
        .flat_map(|c| {
            if c != ' ' && !crate::unichar::is_graph(c) {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect();
    if out.chars().count() > max {
        out = out.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
    }
    out
}

/// [+] An environment variable name a context can carry: not empty, no
/// `=`, and a key name of the `[Environment]` group of /.flatpak-info (no
/// control character, no `[`, `]`, `#` at the start, space at either end:
/// see `keyfile::is_key_name`). Flatpak takes any name without `=` and
/// leaves the others out of /.flatpak-info; flatnix refuses them, so that
/// the sandbox and /.flatpak-info never disagree.
pub fn is_valid_env_name(k: &str) -> bool {
    !k.contains('=') && !k.contains('[') && crate::keyfile::is_key_name(k)
}

/// [+] A generic policy key `SUBSYSTEM.KEY` that /.flatpak-info can hold
/// (group `[Policy SUBSYSTEM]`, key `KEY`) and that `--add-policy` reads
/// back: the subsystem not empty, without `.` or `=`, both valid key file
/// names.
pub fn is_valid_policy_key(key: &str) -> bool {
    match key.split_once('.') {
        Some((sub, k)) => {
            !sub.is_empty()
                && !sub.contains('=')
                && crate::keyfile::is_group_name(&format!("Policy {}", sub))
                && crate::keyfile::is_key_name(k)
                && !k.contains(['[', ']'])
        }
        None => false,
    }
}

/// [+] Drop the entries of permissions whose name has an ASCII control
/// character: no such permission exists (Flatpak keeps it as an unknown
/// one), and its name would not survive /.flatpak-info (the bare name is
/// written too, and a leading form feed is dropped by the reader, so
/// `\x0cx11` would read back as `x11`). Only the name counts: a condition
/// with one stays (`x11;if:x11:\x01` is still conditional-only).
fn printable(v: Vec<String>, key: &str, dropped: &mut Vec<String>) -> Vec<String> {
    v.into_iter()
        .filter(|e| {
            let name = match e.strip_prefix("if:") {
                Some(r) => r.split(':').next().unwrap_or(""),
                None => parse_negated(e).0,
            };
            let ok = !name.chars().any(|c| c.is_ascii_control());
            if !ok {
                dropped.push(format!("{} {:?}: control character in the name", key, e));
            }
            ok
        })
        .collect()
}

/// A list that `flatpak_context_load_metadata` requires to be readable
/// when present: a value GLib cannot interpret fails the load (it is not
/// skipped: an override's restriction must not silently vanish).
fn required_list(kf: &KeyFile, group: &str, key: &str) -> Result<Option<Vec<String>>, String> {
    if !kf.has_key(group, key) {
        return Ok(None);
    }
    kf.get_string_list(group, key)
        .map(Some)
        .ok_or_else(|| format!("[{}] {}: the value cannot be interpreted", group, key))
}

/// Bitmasks computed from a context (`flatpak_run_compute_allowed_*`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Allowed {
    pub shares: u32,
    pub sockets: u32,
    pub devices: u32,
    pub features: u32,
}

impl Context {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn filesystem_mode(&self, name: &str) -> Option<FsMode> {
        self.filesystems.iter().find(|(k, _)| k == name).map(|(_, m)| *m)
    }

    fn fs_insert(&mut self, fs: String, mode: FsMode) {
        if let Some(e) = self.filesystems.iter_mut().find(|(k, _)| *k == fs) {
            e.1 = mode;
        } else {
            self.filesystems.push((fs, mode));
        }
    }

    /// `flatpak_context_take_filesystem`.
    pub fn take_filesystem(&mut self, fs: String, mode: FsMode) {
        if fs == "host-reset" {
            // Flatpak: g_return_if_fail (mode == FLATPAK_FILESYSTEM_MODE_NONE)
            if mode != FsMode::None {
                return;
            }
            self.fs_insert("host".into(), mode);
        }
        self.fs_insert(fs, mode);
    }

    /// `flatpak_context_set_persistent`.
    pub fn set_persistent(&mut self, path: &str) -> Result<(), String> {
        let Some(normalized) = util::strip_trailing_slashes(path) else {
            return Ok(());
        };
        util::validate_path_characters(&normalized)?;
        if !self.persistent.contains(&normalized) {
            self.persistent.push(normalized);
        }
        Ok(())
    }

    /// `flatpak_context_apply_generic_policy`.
    pub fn apply_generic_policy(&mut self, key: &str, value: &str) {
        debug_assert!(key.contains('.'));
        let strip = |s: &str| s.strip_prefix('!').unwrap_or(s).to_string();
        let cmp2 = strip(value);
        let old = self.generic_policy.remove(key).unwrap_or_default();
        let mut new: Vec<String> = old.into_iter().filter(|o| strip(o) != cmp2).collect();
        new.push(value.to_string());
        self.generic_policy.insert(key.to_string(), new);
    }

    fn add_usb(list: &mut Vec<String>, q: &str) {
        if !list.iter().any(|x| x == q) {
            list.push(q.to_string());
        }
    }

    /// `flatpak_context_merge`.
    pub fn merge(&mut self, other: &Context) {
        self.shares.merge(&other.shares);
        self.sockets.merge(&other.sockets);
        self.devices.merge(&other.devices);
        self.features.merge(&other.features);
        for (k, v) in &other.env {
            self.env.insert(k.clone(), v.clone());
        }
        for p in &other.persistent {
            if !self.persistent.contains(p) {
                self.persistent.push(p.clone());
            }
        }
        if other.filesystem_mode("host-reset").is_some() {
            self.filesystems.clear();
        }
        for (k, m) in &other.filesystems {
            self.fs_insert(k.clone(), *m);
        }
        for (k, v) in &other.session_bus {
            self.session_bus.insert(k.clone(), *v);
        }
        for (k, v) in &other.system_bus {
            self.system_bus.insert(k.clone(), *v);
        }
        for (k, v) in &other.a11y_bus {
            self.a11y_bus.insert(k.clone(), *v);
        }
        for (k, vals) in &other.generic_policy {
            for v in vals {
                self.apply_generic_policy(k, v);
            }
        }
        for q in &other.usb_enumerable {
            Self::add_usb(&mut self.usb_enumerable, q);
        }
        for q in &other.usb_hidden {
            Self::add_usb(&mut self.usb_hidden, q);
        }
        for (k, v) in &other.dconf {
            self.dconf.insert(k.clone(), v.clone());
        }
    }

    /// [+] Narrow `self` to `f` (no grants are added): every permission,
    /// filesystem and bus policy of `self` that `f` gives less of is lowered
    /// to `f`'s value, and paths `f` hides are hidden. With `f` = `self`
    /// merged with Flatpak's override files, this applies the restrictions a
    /// user made with `flatpak override` / Flatseal, never their grants
    /// (an app with home access could write those files). Returns one note
    /// per change.
    ///
    /// A permission is narrowed with Permission::narrowed_by, never by
    /// adopting `f`'s value: that could swap a conditional that is false
    /// here for one that is true (`!all;if:all:true;`) and grant. The
    /// result allows no permission bit that `self` does not, for every
    /// outcome of the conditions (context tests
    /// `restrict_to_never_grants_*`).
    pub fn restrict_to(&mut self, f: &Context) -> Vec<String> {
        let mut notes = Vec::new();
        let sockets_before = self.sockets.clone();
        // `fallback-x11` allows X11 in a session without Wayland. Merging a
        // grant of `x11` drops it, which takes nothing away as long as `f`
        // allows X11 there. `!fallback-x11` stays in `f` and does, unless a
        // later file grants `x11`.
        let keeps_fallback = !f.sockets.0.contains_key("fallback-x11")
            && f.sockets.0.get("x11").is_some_and(|x11| {
                [false, true]
                    .iter()
                    .all(|usb| x11.compute_allowed(&mut |c| *usb && c & CONDITION_HAS_USB_PORTAL != 0))
            });
        for (mine, theirs, kind) in [
            (&mut self.shares, &f.shares, "share"),
            (&mut self.sockets, &f.sockets, "socket"),
            (&mut self.devices, &f.devices, "device"),
            (&mut self.features, &f.features, "feature"),
        ] {
            let names: Vec<String> = mine.0.keys().cloned().collect();
            for name in names {
                if kind == "socket" && name == "fallback-x11" && keeps_fallback {
                    continue;
                }
                let absent = Permission::default();
                let fp = theirs.0.get(&name).unwrap_or(&absent);
                if let Some(new) = mine.0[&name].narrowed_by(fp) {
                    notes.push(format!("{} {}", kind, name));
                    mine.0.insert(name, new);
                }
            }
        }
        // `fallback-x11` narrows `x11` (compute_allowed), so narrowing the
        // two one by one can still widen X11 (`!fallback-x11;` over
        // `x11;fallback-x11;`). Narrow what compute_allowed evaluates as
        // well: it allows `!has-wayland` again only while `fallback-x11`
        // stays allowed, which it was before too.
        let x11_before = sockets_before.effective_x11();
        if let Some(x11) = self.sockets.effective_x11().narrowed_by(&x11_before) {
            if !notes.iter().any(|n| n == "socket x11") {
                notes.push("socket x11".into());
            }
            self.sockets.0.insert("x11".into(), x11);
        }
        let fs: Vec<(String, FsMode)> = self.filesystems.clone();
        for (k, m) in fs {
            let fm = f.filesystem_mode(&k).unwrap_or(FsMode::None);
            if fm < m {
                notes.push(format!("filesystem {} -> {:?}", k, fm));
                self.fs_insert(k, fm);
            }
        }
        for (k, fm) in &f.filesystems {
            if *fm == FsMode::None && k != "host-reset" && self.filesystem_mode(k).is_none() {
                notes.push(format!("filesystem {} hidden", k));
                self.fs_insert(k.clone(), FsMode::None);
            }
        }
        for (mine, theirs, kind) in [
            (&mut self.session_bus, &f.session_bus, "session bus"),
            (&mut self.system_bus, &f.system_bus, "system bus"),
            (&mut self.a11y_bus, &f.a11y_bus, "a11y bus"),
        ] {
            let names: Vec<String> = mine.keys().cloned().collect();
            for name in names {
                let fp = theirs.get(&name).copied().unwrap_or(Policy::None);
                if fp < mine[&name] {
                    notes.push(format!("{} {} -> {}", kind, name, fp.as_str()));
                    if fp == Policy::None {
                        mine.remove(&name);
                    } else {
                        mine.insert(name, fp);
                    }
                }
            }
        }
        for q in &f.usb_hidden {
            if !self.usb_hidden.contains(q) {
                notes.push(format!("usb hidden {}", q));
                Self::add_usb(&mut self.usb_hidden, q);
            }
        }
        notes
    }

    /// [+] What `f` adds to `self`, which restrict_to leaves out: one entry
    /// per permission (with the conditions it adds), filesystem, persistent
    /// directory, bus name, USB query and environment variable. With `f` =
    /// `self` merged with Flatpak's override files, these are the grants a
    /// launch names but does not apply (security-tradeoffs.md 4.6).
    /// Permissions use Flatpak's own diff (adds_permissions). Text that
    /// came from the files is escaped and shortened, and environment
    /// values are left out.
    pub fn ignored_grants(&self, f: &Context) -> Vec<String> {
        let mut out = Vec::new();
        for (mine, theirs, kind) in [
            (&self.shares, &f.shares, "share"),
            (&self.sockets, &f.sockets, "socket"),
            (&self.devices, &f.devices, "device"),
            (&self.features, &f.features, "feature"),
        ] {
            for (name, fp) in &theirs.0 {
                let absent = Permission::default();
                let p = mine.0.get(name).unwrap_or(&absent);
                if !Permission::adds_permissions(p, fp) {
                    continue;
                }
                let mut s = format!("{} {}", kind, name);
                if !fp.allowed {
                    for c in fp.conditionals.iter().filter(|c| !p.conditionals.contains(c)) {
                        s.push_str(&format!(" if:{}:{}", name, c));
                    }
                }
                out.push(s);
            }
        }
        // a grant that a broader one the launch keeps already gives is not
        // one the files add: `host` gives `home` and `~/` paths, `home` gives
        // `~/` paths (not `xdg-*`: where those are is only known at launch)
        let kept = |k: &str| {
            self.filesystem_mode(k)
                .unwrap_or(FsMode::None)
                .min(f.filesystem_mode(k).unwrap_or(FsMode::None))
        };
        for (k, m) in &f.filesystems {
            let mut has = self.filesystem_mode(k).unwrap_or(FsMode::None);
            if k == "home" || k.starts_with("~/") {
                has = has.max(kept("host"));
            }
            if k.starts_with("~/") {
                has = has.max(kept("home"));
            }
            if *m > has {
                out.push(format!("filesystem {}", unparse_filesystem_flags(k, *m)));
            }
        }
        for p in f.persistent.iter().filter(|p| !self.persistent.contains(p)) {
            out.push(format!("persistent {}", p));
        }
        for (mine, theirs, kind) in [
            (&self.session_bus, &f.session_bus, "session bus"),
            (&self.system_bus, &f.system_bus, "system bus"),
            (&self.a11y_bus, &f.a11y_bus, "a11y bus"),
        ] {
            for (name, v) in theirs {
                if *v > mine.get(name).copied().unwrap_or(Policy::None) {
                    out.push(format!("{} {}={}", kind, name, v.as_str()));
                }
            }
        }
        for q in f.usb_enumerable.iter().filter(|q| !self.usb_enumerable.contains(q)) {
            out.push(format!("usb {}", q));
        }
        // generic policies (`[Policy <subsystem>]`): values the files add,
        // not the ones they remove (`!value`)
        for (k, vals) in &f.generic_policy {
            let mine = self.generic_policy.get(k);
            for v in vals {
                if !v.starts_with('!') && !mine.is_some_and(|m| m.contains(v)) {
                    out.push(format!("policy {}={}", k, v));
                }
            }
        }
        for (k, v) in &f.dconf {
            if self.dconf.get(k) != Some(v) {
                out.push(format!("dconf {}", k));
            }
        }
        for (k, v) in &f.env {
            if v.is_some() && self.env.get(k) != Some(v) {
                out.push(format!("env {}", k));
            }
        }
        for (k, v) in &f.env {
            if v.is_none() && matches!(self.env.get(k), Some(Some(_))) {
                out.push(format!("unset-env {}", k));
            }
        }
        out.into_iter().map(|s| for_terminal(&s, 100)).collect()
    }

    /// `flatpak_context_adds_permissions` (used by mkprofile reporting).
    pub fn adds_permissions(old: &Context, new: &Context) -> bool {
        if Permissions::adds_permissions(&old.shares, &new.shares)
            || Permissions::adds_permissions(&old.sockets, &new.sockets)
            || Permissions::adds_permissions(&old.devices, &new.devices)
            || Permissions::adds_permissions(&old.features, &new.features)
        {
            return true;
        }
        for (k, v) in &new.session_bus {
            if *v > old.session_bus.get(k).copied().unwrap_or(Policy::None) {
                return true;
            }
        }
        for (k, v) in &new.system_bus {
            if *v > old.system_bus.get(k).copied().unwrap_or(Policy::None) {
                return true;
            }
        }
        for (k, m) in &new.filesystems {
            if *m > old.filesystem_mode(k).unwrap_or(FsMode::None) {
                return true;
            }
        }
        for q in &new.usb_enumerable {
            if !old.usb_enumerable.contains(q) {
                return true;
            }
        }
        false
    }

    /// The launch-time form of mkprofile's X11 policy layer
    /// (docs/wayland-only.md 2.4), applied after runtime and Flatpak
    /// overrides so that they cannot bring X11 back. `wayland-preferred`:
    /// an app with `wayland` (also a conditional grant: it may get Wayland
    /// at launch) gets `fallback-x11` instead of any `x11` grant; `deny`:
    /// neither. Returns whether the context changed.
    pub fn apply_x11_policy(&mut self, mode: &str) -> bool {
        let s = &mut self.sockets;
        let x11 = s.0.get("x11").map(|p| (p.allowed, !p.conditionals.is_empty()));
        let fallback = s.allows_unconditionally("fallback-x11");
        let wayland =
            s.0.get("wayland")
                .is_some_and(|p| p.allowed || !p.conditionals.is_empty());
        match mode {
            "deny" => {
                let had =
                    s.0.remove("x11")
                        .is_some_and(|p| p.allowed || !p.conditionals.is_empty());
                s.0.remove("fallback-x11").is_some_and(|p| p.allowed) || had
            }
            "wayland-preferred" if wayland => match x11 {
                // fallback-x11 already wins over an unconditional x11
                Some((true, _)) if fallback => false,
                Some((true, _)) | Some((false, true)) => {
                    s.0.remove("x11");
                    s.set_allowed("fallback-x11");
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// `flatpak_context_compute_allowed_*`, including the `fallback-x11`
    /// rewrite (x11 only `if:!has-wayland`).
    pub fn compute_allowed(&self, evaluator: &mut dyn FnMut(u32) -> bool) -> Allowed {
        let shares = self.shares.compute_allowed(SHARES, evaluator);
        let mut sockets_perm = self.sockets.clone();
        if self.sockets.allows_unconditionally("fallback-x11") {
            sockets_perm.0.insert("x11".into(), self.sockets.effective_x11());
        }
        sockets_perm.0.remove("fallback-x11");
        let sockets = sockets_perm.compute_allowed(SOCKETS, evaluator);
        let devices = self.devices.compute_allowed(DEVICES, evaluator);
        let features = self.features.compute_allowed(FEATURES, evaluator);
        Allowed {
            shares,
            sockets,
            devices,
            features,
        }
    }

    pub fn needs_system_bus_proxy(&self) -> bool {
        !self.system_bus.is_empty()
    }

    /// `flatpak_context_load_metadata` (merge, not replace). Invalid
    /// filesystem tokens are skipped (`dropped` receives them) unless they
    /// contain invalid characters. As in Flatpak, `[Accessibility Bus Policy]`
    /// is written (`save_metadata`) but never read: names on that bus come
    /// only from the profile (`--a11y-own-name`).
    pub fn load_metadata(&mut self, kf: &KeyFile, dropped: &mut Vec<String>) -> Result<(), String> {
        const C: &str = "Context";
        if let Some(v) = required_list(kf, C, "shared")? {
            self.shares.from_strv(&printable(v, "shared", dropped))?;
        }
        if let Some(v) = required_list(kf, C, "sockets")? {
            self.sockets.from_strv(&printable(v, "sockets", dropped))?;
        }
        if let Some(v) = required_list(kf, C, "devices")? {
            self.devices.from_strv(&printable(v, "devices", dropped))?;
        }
        if let Some(v) = required_list(kf, C, "features")? {
            self.features.from_strv(&printable(v, "features", dropped))?;
        }
        if let Some(v) = required_list(kf, C, "filesystems")? {
            for f in v {
                let (fs, remove) = parse_negated(&f);
                match parse_filesystem(fs, remove) {
                    Ok((name, mode)) => self.take_filesystem(name, mode),
                    Err(e) if e.invalid_data => return Err(e.msg),
                    Err(e) => dropped.push(format!("{}: {}", f, e.msg)),
                }
            }
        }
        if let Some(v) = required_list(kf, C, "persistent")? {
            for p in v {
                self.set_persistent(&p)?;
            }
        }
        for group in ["Session Bus Policy", "System Bus Policy"] {
            if kf.has_group(group) {
                for key in kf.keys(group) {
                    if !verify_dbus_name(key) {
                        return Err(format!("Invalid dbus name {}", key));
                    }
                    let val = kf.get_string(group, key).unwrap_or_default();
                    if let Some(p) = Policy::parse(&val) {
                        let map = match group {
                            "Session Bus Policy" => &mut self.session_bus,
                            _ => &mut self.system_bus,
                        };
                        map.insert(key.to_string(), p);
                    }
                }
            }
        }
        if kf.has_group("Accessibility Bus Policy") {
            crate::debug("[Accessibility Bus Policy] is not read from files");
        }
        if kf.has_group("Environment") {
            for key in kf.keys("Environment") {
                if !is_valid_env_name(key) {
                    dropped.push(format!("environment variable {:?}: invalid name", key));
                    continue;
                }
                let v = kf.get_string("Environment", key);
                self.env.insert(key.to_string(), v);
            }
        }
        if let Some(vars) = required_list(kf, C, "unset-environment")? {
            for v in vars {
                if !is_valid_env_name(&v) {
                    dropped.push(format!("unset-environment {:?}: invalid name", v));
                    continue;
                }
                self.env.insert(v, None);
            }
        }
        let groups: Vec<String> = kf.groups().map(|s| s.to_string()).collect();
        for g in &groups {
            if let Some(subsystem) = g.strip_prefix("Policy ") {
                for key in kf.keys(g) {
                    let pk = format!("{}.{}", subsystem, key);
                    if !is_valid_policy_key(&pk) {
                        dropped.push(format!("[{}] {:?}: invalid policy name", g, key));
                        continue;
                    }
                    for v in kf.get_string_list(g, key).unwrap_or_default() {
                        self.apply_generic_policy(&pk, &v);
                    }
                }
            }
        }
        if let Some(v) = required_list(kf, "USB Devices", "enumerable-devices")? {
            for q in v {
                Self::add_usb(&mut self.usb_enumerable, &parse_usb_query(&q)?);
            }
        }
        if let Some(v) = required_list(kf, "USB Devices", "hidden-devices")? {
            for q in v {
                Self::add_usb(&mut self.usb_hidden, &parse_usb_query(&q)?);
            }
        }
        if kf.has_group("X-DConf") {
            for key in kf.keys("X-DConf") {
                if !crate::keyfile::is_key_name(key) {
                    dropped.push(format!("[X-DConf] {:?}: invalid key name", key));
                    continue;
                }
                if let Some(v) = kf.get_string("X-DConf", key) {
                    self.dconf.insert(key.to_string(), v);
                }
            }
        }
        Ok(())
    }

    /// `flatpak_context_save_metadata`, plus flatnix's `[X-DConf]` group.
    pub fn save_metadata(&self, flatten: bool, kf: &mut KeyFile) {
        const C: &str = "Context";
        let lists = [
            ("shared", self.shares.to_strv(flatten)),
            ("sockets", self.sockets.to_strv(flatten)),
            ("devices", self.devices.to_strv(flatten)),
            ("features", self.features.to_strv(flatten)),
        ];
        for (key, v) in lists.iter() {
            if !v.is_empty() {
                kf.set_string_list(C, key, v);
            }
        }
        if !self.filesystems.is_empty() {
            let mut arr = Vec::new();
            if self.filesystem_mode("host-reset").is_some() && !flatten {
                arr.push("!host:reset".to_string());
            }
            for (k, m) in &self.filesystems {
                if flatten && *m == FsMode::None {
                    continue;
                }
                if k == "host-reset" {
                    continue;
                }
                arr.push(unparse_filesystem_flags(k, *m));
            }
            kf.set_string_list(C, "filesystems", &arr);
        }
        if !self.persistent.is_empty() {
            kf.set_string_list(C, "persistent", &self.persistent);
        }
        for (group, map) in [
            ("Session Bus Policy", &self.session_bus),
            ("System Bus Policy", &self.system_bus),
            ("Accessibility Bus Policy", &self.a11y_bus),
        ] {
            kf.remove_group(group);
            for (k, p) in map {
                if flatten && *p == Policy::None {
                    continue;
                }
                kf.set_string(group, k, p.as_str());
            }
        }
        let mut unset = Vec::new();
        kf.remove_group("Environment");
        for (k, v) in &self.env {
            match v {
                Some(v) => kf.set_string("Environment", k, v),
                None => {
                    kf.set_string("Environment", k, "");
                    unset.push(k.clone());
                }
            }
        }
        if !unset.is_empty() {
            kf.set_string_list(C, "unset-environment", &unset);
        }
        for (key, vals) in &self.generic_policy {
            let mut parts = key.splitn(2, '.');
            let sub = parts.next().unwrap_or("");
            let k = parts.next().unwrap_or("");
            let v: Vec<&String> = vals.iter().filter(|v| !flatten || !v.starts_with('!')).collect();
            if !v.is_empty() {
                let v: Vec<&str> = v.iter().map(|s| s.as_str()).collect();
                kf.set_string_list(&format!("Policy {}", sub), k, &v);
            }
        }
        kf.remove_group("USB Devices");
        if !self.usb_enumerable.is_empty() {
            kf.set_string_list("USB Devices", "enumerable-devices", &self.usb_enumerable);
        }
        if !self.usb_hidden.is_empty() {
            kf.set_string_list("USB Devices", "hidden-devices", &self.usb_hidden);
        }
        if !self.dconf.is_empty() {
            kf.remove_group("X-DConf");
            for (k, v) in &self.dconf {
                kf.set_string("X-DConf", k, v);
            }
        }
    }

    /// `flatpak_context_to_args`.
    pub fn to_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        self.shares.to_args("share", "unshare", &mut args);
        self.sockets.to_args("socket", "nosocket", &mut args);
        self.devices.to_args("device", "nodevice", &mut args);
        self.features.to_args("allow", "disallow", &mut args);
        for (k, v) in &self.env {
            match v {
                Some(v) => args.push(format!("--env={}={}", k, v)),
                None => args.push(format!("--unset-env={}", k)),
            }
        }
        for p in &self.persistent {
            args.push(format!("--persist={}", p));
        }
        for (k, m) in &self.filesystems {
            if k == "host-reset" {
                continue;
            }
            if *m == FsMode::None {
                args.push(format!(
                    "--nofilesystem={}",
                    unparse_filesystem_flags(k, FsMode::ReadWrite)
                ));
            } else {
                args.push(format!("--filesystem={}", unparse_filesystem_flags(k, *m)));
            }
        }
        let opt = |p: Policy, sys: bool| -> String {
            let base = match p {
                Policy::Talk => "talk-name",
                Policy::Own => "own-name",
                _ => "no-talk-name",
            };
            if sys {
                format!("system-{}", base)
            } else {
                base.to_string()
            }
        };
        for (k, p) in &self.session_bus {
            args.push(format!("--{}={}", opt(*p, false), k));
        }
        for (k, p) in &self.system_bus {
            args.push(format!("--{}={}", opt(*p, true), k));
        }
        for (k, p) in &self.a11y_bus {
            if *p == Policy::Own {
                args.push(format!("--a11y-own-name={}", k));
            }
        }
        for (key, vals) in &self.generic_policy {
            for v in vals {
                match v.strip_prefix('!') {
                    Some(r) => args.push(format!("--remove-policy={}={}", key, r)),
                    None => args.push(format!("--add-policy={}={}", key, v)),
                }
            }
        }
        for q in &self.usb_enumerable {
            args.push(format!("--usb={}", q));
        }
        for q in &self.usb_hidden {
            args.push(format!("--nousb={}", q));
        }
        args
    }

    /// Build a context from the profile's `permissions` object (the profile
    /// is already merged; this is the launcher's only permission input).
    pub fn from_profile(p: &ProfilePermissions) -> Result<Context, String> {
        let mut c = Context::new();
        c.shares.from_strv(&p.context.shared)?;
        c.sockets.from_strv(&p.context.sockets)?;
        c.devices.from_strv(&p.context.devices)?;
        c.features.from_strv(&p.context.features)?;
        for (list, names) in [
            (&p.context.shared, SHARES),
            (&p.context.sockets, SOCKETS),
            (&p.context.devices, DEVICES),
            (&p.context.features, FEATURES),
        ] {
            for item in list {
                let name = match item.strip_prefix("if:") {
                    Some(r) => r.split(':').next().unwrap_or(""),
                    None => parse_negated(item).0,
                };
                if bitmask_from_string(name, names) == 0 {
                    return Err(format!("unknown permission {:?}", item));
                }
                if let Some(r) = item.strip_prefix("if:") {
                    let cond = r.split_once(':').map(|x| x.1).unwrap_or("");
                    if bitmask_from_string(parse_negated(cond).0, CONDITIONS) == 0 {
                        return Err(format!("unknown condition in {:?}", item));
                    }
                }
            }
        }
        for f in &p.context.filesystems {
            let (fs, remove) = parse_negated(f);
            let (name, mode) =
                parse_filesystem_strict(fs, remove).map_err(|e| format!("filesystem {:?}: {}", f, e.msg))?;
            c.take_filesystem(name, mode);
        }
        for pe in &p.context.persistent {
            if pe.split('/').any(|x| x == "..") {
                return Err(format!("persistent path {:?} contains ..", pe));
            }
            c.set_persistent(pe)?;
        }
        for (src, dst) in [
            (&p.session_bus, &mut c.session_bus),
            (&p.system_bus, &mut c.system_bus),
            (&p.a11y_bus, &mut c.a11y_bus),
        ] {
            for (name, pol) in src {
                if !verify_dbus_name(name) {
                    return Err(format!("Invalid dbus name {}", name));
                }
                let pol = Policy::parse(pol).ok_or_else(|| format!("invalid bus policy {:?} for {}", pol, name))?;
                dst.insert(name.clone(), pol);
            }
        }
        for (k, v) in &p.environment {
            if !is_valid_env_name(k) {
                return Err(format!("invalid environment variable name {:?}", k));
            }
            c.env.insert(k.clone(), v.clone());
        }
        for (sub, keys) in &p.policies {
            for (k, vals) in keys {
                let pk = format!("{}.{}", sub, k);
                if sub.contains('.') || !is_valid_policy_key(&pk) {
                    return Err(format!("invalid policy name {:?}", pk));
                }
                for v in vals {
                    c.apply_generic_policy(&pk, v);
                }
            }
        }
        for q in p.usb.enumerable_devices.iter().flatten() {
            Self::add_usb(&mut c.usb_enumerable, &parse_usb_query(q)?);
        }
        for q in p.usb.hidden_devices.iter().flatten() {
            Self::add_usb(&mut c.usb_hidden, &parse_usb_query(q)?);
        }
        if let Some(k) = p.dconf.keys().find(|k| !crate::keyfile::is_key_name(k)) {
            return Err(format!("invalid dconf key {:?}", k));
        }
        c.dconf = p.dconf.clone();
        Ok(c)
    }

    /// Serialize into the profile's normalized form: permission lists are
    /// flattened (`flatpak_permissions_to_strv(flatten=TRUE)`), filesystems
    /// keep `!path` hide entries.
    pub fn to_profile(&self) -> ProfilePermissions {
        let mut fs = Vec::new();
        if self.filesystem_mode("host-reset").is_some() {
            fs.push("!host:reset".to_string());
        }
        for (k, m) in &self.filesystems {
            if k == "host-reset" {
                continue;
            }
            fs.push(unparse_filesystem_flags(k, *m));
        }
        let bus = |m: &BTreeMap<String, Policy>| -> BTreeMap<String, String> {
            m.iter()
                .filter(|(_, p)| **p != Policy::None)
                .map(|(k, p)| (k.clone(), p.as_str().to_string()))
                .collect()
        };
        let mut policies: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        for (key, vals) in &self.generic_policy {
            let mut parts = key.splitn(2, '.');
            let sub = parts.next().unwrap_or("").to_string();
            let k = parts.next().unwrap_or("").to_string();
            let v: Vec<String> = vals.iter().filter(|v| !v.starts_with('!')).cloned().collect();
            if !v.is_empty() {
                policies.entry(sub).or_default().insert(k, v);
            }
        }
        ProfilePermissions {
            context: ProfileContext {
                shared: self.shares.to_strv(true),
                sockets: self.sockets.to_strv(true),
                devices: self.devices.to_strv(true),
                features: self.features.to_strv(true),
                filesystems: fs,
                persistent: self.persistent.clone(),
            },
            session_bus: bus(&self.session_bus),
            system_bus: bus(&self.system_bus),
            a11y_bus: bus(&self.a11y_bus),
            environment: self.env.clone(),
            policies,
            usb: ProfileUsb {
                enumerable_devices: if self.usb_enumerable.is_empty() {
                    None
                } else {
                    Some(self.usb_enumerable.clone())
                },
                hidden_devices: if self.usb_hidden.is_empty() {
                    None
                } else {
                    Some(self.usb_hidden.clone())
                },
            },
            dconf: self.dconf.clone(),
            extra_binds: Vec::new(),
        }
    }
}

/// Seccomp filter file name from evaluated features (architecture.md 6.5).
/// [+] `seccomp_filter_name` plus a flatnix-only flag, last in the order
/// (seccomp/filters.nix): `userns` (cli `allowUserNamespaces`,
/// docs/cli-sandbox.md 5.10) or `nsnomount` (a GUI app's
/// `options.userNamespaces`); see `Profile::userns_seccomp_flag`.
pub fn seccomp_filter_name_userns(features: u32, flag: Option<&str>) -> String {
    let base = seccomp_filter_name(features);
    match (flag, base.as_str()) {
        (None, _) => base,
        (Some(f), "base") => f.to_string(),
        (Some(f), _) => format!("{}-{}", base, f),
    }
}

pub fn seccomp_filter_name(features: u32) -> String {
    let mut parts = Vec::new();
    if features & FEATURE_DEVEL != 0 {
        parts.push("devel");
    }
    if features & FEATURE_MULTIARCH != 0 {
        parts.push("multiarch");
    }
    if features & FEATURE_BLUETOOTH != 0 {
        parts.push("bluetooth");
    }
    if features & FEATURE_CANBUS != 0 {
        parts.push("canbus");
    }
    if parts.is_empty() {
        "base".to_string()
    } else {
        parts.join("-")
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tests_limits;
