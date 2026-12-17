// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Port of the option callbacks of Flatpak's common/flatpak-context.c
//! (option_*_cb), restricted to the `flatpak override` subset accepted by
//! flatnix (docs/interfaces.md 5.3).
//   Copyright © 2014-2018 Red Hat, Inc

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishArgError {
    pub arg: String,
    pub msg: String,
}

impl std::fmt::Display for FinishArgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.arg, self.msg)
    }
}

fn parse_if(value: &str) -> Result<(&str, &str), String> {
    let mut it = value.splitn(2, ':');
    match (it.next(), it.next()) {
        (Some(n), Some(c)) => Ok((n, c)),
        _ => Err(format!("Invalid syntax: {}", value)),
    }
}

fn check(names: &[&str], kind: &str, value: &str) -> Result<(), String> {
    if bitmask_from_string(value, names) == 0 {
        Err(format!(
            "Unknown {} type {}, valid types are: {}",
            kind,
            value,
            names.join(", ")
        ))
    } else {
        Ok(())
    }
}

fn check_condition(cond: &str) -> Result<(), String> {
    let (c, _) = parse_negated(cond);
    if bitmask_from_string(c, CONDITIONS) == 0 {
        Err(format!("Unknown condition {}", cond))
    } else {
        Ok(())
    }
}

fn policy_kv(value: &str, opt: &str) -> Result<(String, String), String> {
    let Some(eq) = value.find('=') else {
        return Err(format!("--{} arguments must be in the form SUBSYSTEM.KEY=VALUE", opt));
    };
    let key = &value[..eq];
    let v = &value[eq + 1..];
    if !key.contains('.') {
        return Err(format!("--{} arguments must be in the form SUBSYSTEM.KEY=VALUE", opt));
    }
    if v.starts_with('!') {
        return Err(format!("--{} values can't start with \"!\"", opt));
    }
    if !is_valid_policy_key(key) {
        return Err(format!(
            "--{}: {:?} is not a SUBSYSTEM.KEY that /.flatpak-info can hold",
            opt, key
        ));
    }
    Ok((key.to_string(), v.to_string()))
}

impl Context {
    /// Apply one finish-arg (`--name=value`) to this context, like the
    /// GOptionEntry callbacks of `flatpak override`.
    pub fn apply_finish_arg(&mut self, arg: &str) -> Result<(), String> {
        let body = arg
            .strip_prefix("--")
            .ok_or_else(|| "not an option (must start with --)".to_string())?;
        // Deprecated and ignored by Flatpak (a hidden G_OPTION_ARG_NONE).
        if body == "no-desktop" {
            return Ok(());
        }
        let (name, value) = match body.find('=') {
            Some(i) => (&body[..i], &body[i + 1..]),
            None => return Err("option needs a value (--name=value)".into()),
        };
        match name {
            "share" => {
                check(SHARES, "share", value)?;
                self.shares.set_allowed(value);
            }
            "unshare" => {
                check(SHARES, "share", value)?;
                self.shares.set_not_allowed(value);
            }
            "share-if" => {
                let (n, c) = parse_if(value)?;
                check(SHARES, "share", n)?;
                check_condition(c)?;
                self.shares.set_allowed_if(n, c);
            }
            "socket" => {
                check(SOCKETS, "socket", value)?;
                self.sockets.set_allowed(value);
            }
            "nosocket" => {
                check(SOCKETS, "socket", value)?;
                self.sockets.set_not_allowed(value);
            }
            "socket-if" => {
                let (n, c) = parse_if(value)?;
                check(SOCKETS, "socket", n)?;
                if n == "fallback-x11" {
                    return Err("fallback-x11 can not be conditional".into());
                }
                check_condition(c)?;
                self.sockets.set_allowed_if(n, c);
            }
            "device" => {
                check(DEVICES, "device", value)?;
                self.devices.set_allowed(value);
            }
            "nodevice" => {
                check(DEVICES, "device", value)?;
                self.devices.set_not_allowed(value);
            }
            "device-if" => {
                let (n, c) = parse_if(value)?;
                check(DEVICES, "device", n)?;
                check_condition(c)?;
                self.devices.set_allowed_if(n, c);
            }
            "allow" => {
                check(FEATURES, "feature", value)?;
                self.features.set_allowed(value);
            }
            "disallow" => {
                check(FEATURES, "feature", value)?;
                self.features.set_not_allowed(value);
            }
            "allow-if" => {
                let (n, c) = parse_if(value)?;
                check(FEATURES, "feature", n)?;
                check_condition(c)?;
                self.features.set_allowed_if(n, c);
            }
            "filesystem" => {
                let (fs, mode) = parse_filesystem(value, false).map_err(|e| e.msg)?;
                self.take_filesystem(fs, mode);
            }
            "nofilesystem" => {
                let (fs, _) = parse_filesystem(value, true).map_err(|e| e.msg)?;
                self.take_filesystem(fs, FsMode::None);
            }
            "persist" => {
                self.set_persistent(value)?;
            }
            "env" => {
                let mut it = value.splitn(2, '=');
                let k = it.next().unwrap_or("");
                let v = it.next();
                match v {
                    Some(v) if !k.is_empty() => {
                        if !is_valid_env_name(k) {
                            return Err(format!("Invalid environment variable name {:?}", k));
                        }
                        self.env.insert(k.to_string(), Some(v.to_string()));
                    }
                    _ => return Err(format!("Invalid env format {}", value)),
                }
            }
            "unset-env" => {
                if value.contains('=') {
                    return Err(format!("Environment variable name must not contain '=': {}", value));
                }
                if !is_valid_env_name(value) {
                    return Err(format!("Invalid environment variable name {:?}", value));
                }
                self.env.insert(value.to_string(), None);
            }
            "own-name"
            | "talk-name"
            | "no-talk-name"
            | "system-own-name"
            | "system-talk-name"
            | "system-no-talk-name"
            | "a11y-own-name" => {
                if !verify_dbus_name(value) {
                    return Err(format!("Invalid dbus name {}", value));
                }
                let (map, pol) = match name {
                    "own-name" => (&mut self.session_bus, Policy::Own),
                    "talk-name" => (&mut self.session_bus, Policy::Talk),
                    "no-talk-name" => (&mut self.session_bus, Policy::None),
                    "system-own-name" => (&mut self.system_bus, Policy::Own),
                    "system-talk-name" => (&mut self.system_bus, Policy::Talk),
                    "system-no-talk-name" => (&mut self.system_bus, Policy::None),
                    _ => (&mut self.a11y_bus, Policy::Own),
                };
                map.insert(value.to_string(), pol);
            }
            "add-policy" => {
                let (k, v) = policy_kv(value, "add-policy")?;
                self.apply_generic_policy(&k, &v);
            }
            "remove-policy" => {
                let (k, v) = policy_kv(value, "remove-policy")?;
                self.apply_generic_policy(&k, &format!("!{}", v));
            }
            "usb" => {
                validate_usb_query(value)?;
                Self::add_usb(&mut self.usb_enumerable, value);
            }
            "nousb" => {
                validate_usb_query(value)?;
                Self::add_usb(&mut self.usb_hidden, value);
            }
            "usb-list" => self.add_usb_list(value)?,
            other => {
                return Err(format!(
                    "unsupported option --{} (see \"Accepted finish-args (for `permissions`)\" in docs/interfaces.md)",
                    other
                ));
            }
        }
        Ok(())
    }
}

impl Context {
    /// `flatpak_usb_parse_usb_list`: lines (`#` starts a comment line) of
    /// `;`-separated queries, `!` marking a hidden one. Empty items are
    /// skipped as in Flatpak; an invalid query is an error (Flatpak skips
    /// it silently).
    fn add_usb_list(&mut self, list: &str) -> Result<(), String> {
        for line in list.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            if line.starts_with('#') {
                continue;
            }
            for item in line.split(';').filter(|i| !i.is_empty()) {
                let (q, hidden) = match item.strip_prefix('!') {
                    Some(q) => (q, true),
                    None => (item, false),
                };
                validate_usb_query(q)?;
                Self::add_usb(
                    if hidden {
                        &mut self.usb_hidden
                    } else {
                        &mut self.usb_enumerable
                    },
                    q,
                );
            }
        }
        Ok(())
    }
}

/// Parse a list of finish-args into one context layer.
pub fn parse_finish_args<S: AsRef<str>>(args: &[S]) -> Result<Context, FinishArgError> {
    let mut c = Context::new();
    for a in args {
        let a = a.as_ref();
        c.apply_finish_arg(a).map_err(|msg| FinishArgError {
            arg: a.to_string(),
            msg,
        })?;
    }
    Ok(c)
}
