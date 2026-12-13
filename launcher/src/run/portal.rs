// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
// Host-side D-Bus queries made by `flatpak run`, ported from
// common/flatpak-run.c (check_usb_portal, add_monitor_path_args,
// try_add_document_portal_args, forward_file, flatpak_run_in_transient_unit)
// and common/flatpak-run-dbus.c (a11y bus address).
//   Copyright © 2014-2019 Red Hat, Inc

use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use crate::dbus::{Connection, DbusError, Value, SIGNAL};
use crate::util;

const TIMEOUT: Duration = Duration::from_secs(30);

/// Lazily opened session bus connection.
#[derive(Default)]
pub struct Session {
    conn: Option<Connection>,
    failed: bool,
}

impl Session {
    pub fn get(&mut self) -> Option<&mut Connection> {
        if self.conn.is_none() && !self.failed {
            match Connection::session(true) {
                Ok(c) => self.conn = Some(c),
                Err(e) => {
                    crate::debug(&format!("session bus unavailable: {}", e));
                    self.failed = true;
                }
            }
        }
        self.conn.as_mut()
    }
}

/// `check_usb_portal`.
pub fn has_usb_portal(s: &mut Session) -> bool {
    let Some(c) = s.get() else { return false };
    match c.get_property(
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Usb",
        "version",
    ) {
        Ok(_) => true,
        Err(e) => {
            if e.name != "org.freedesktop.DBus.Error.InvalidArgs" && !e.is_service_unknown() {
                crate::warn(&format!("Querying availability of USB Portal failed: {}", e));
            }
            false
        }
    }
}

pub struct SessionData {
    pub monitor_path: Option<String>,
    pub pkcs11_socket: Option<String>,
}

/// `flatpak_session_helper_call_request_session_sync`.
pub fn request_session(s: &mut Session) -> Option<SessionData> {
    let c = s.get()?;
    match c.call(
        Some("org.freedesktop.Flatpak"),
        "/org/freedesktop/Flatpak/SessionHelper",
        Some("org.freedesktop.Flatpak.SessionHelper"),
        "RequestSession",
        vec![],
        vec![],
        TIMEOUT,
    ) {
        Ok(m) => {
            let d = m.body.into_iter().next()?;
            Some(SessionData {
                monitor_path: d.dict_lookup("path").and_then(|v| v.as_str()).map(|s| s.to_string()),
                pkcs11_socket: d
                    .dict_lookup("pkcs11-socket")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
            })
        }
        Err(e) => {
            crate::debug(&format!("flatpak-session-helper unavailable: {}", e));
            None
        }
    }
}

/// `org.freedesktop.portal.Documents.GetMountPoint`.
pub fn documents_mount_point(s: &mut Session) -> Option<String> {
    let c = s.get()?;
    match c.call(
        Some("org.freedesktop.portal.Documents"),
        "/org/freedesktop/portal/documents",
        Some("org.freedesktop.portal.Documents"),
        "GetMountPoint",
        vec![],
        vec![],
        TIMEOUT,
    ) {
        Ok(m) => m
            .body
            .first()
            .and_then(|v| v.as_bytestring())
            .and_then(|b| String::from_utf8(b).ok()),
        Err(e) => {
            if e.is_service_unknown() {
                // [+] louder than Flatpak's g_debug: without xdg-desktop-portal
                // a sandboxed app can neither open nor receive files (also
                // the only check standalone Home Manager users get).
                crate::warn(
                    "the document portal (xdg-desktop-portal) is not available: the app cannot \
                     open or receive host files; enable xdg.portal (NixOS) or install \
                     xdg-desktop-portal",
                );
            } else {
                crate::warn(&format!("Can't get document portal: {}", e));
            }
            None
        }
    }
}

/// a11y bus address: `AT_SPI_BUS_ADDRESS`, else `org.a11y.Bus.GetAddress`.
pub fn a11y_address(s: &mut Session) -> Option<String> {
    if let Ok(v) = std::env::var("AT_SPI_BUS_ADDRESS") {
        if !v.is_empty() {
            return Some(v);
        }
    }
    let c = s.get()?;
    match c.call(
        Some("org.a11y.Bus"),
        "/org/a11y/bus",
        Some("org.a11y.Bus"),
        "GetAddress",
        vec![],
        vec![],
        TIMEOUT,
    ) {
        Ok(m) => m.body.first().and_then(|v| v.as_str()).map(|s| s.to_string()),
        Err(e) => {
            if !e.is_service_unknown() {
                crate::warn(&format!("Can't find a11y bus: {}", e));
            }
            None
        }
    }
}

/// `forward_file`: export `file` through the document portal for `app_id`.
pub fn forward_file(s: &mut Session, app_id: &str, file: &std::path::Path) -> Result<String, String> {
    let c = s.get().ok_or("no session bus")?;
    let fd = util::cpath(file)
        .map_err(|e| e.to_string())
        .and_then(|cp| {
            // SAFETY: valid C string.
            let fd = unsafe { libc::open(cp.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if fd < 0 {
                Err(std::io::Error::last_os_error().to_string())
            } else {
                // SAFETY: fresh fd we own.
                Ok(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) })
            }
        })
        .map_err(|e| format!("Failed to open ‘{}’: {}", file.display(), e))?;
    let is_dir = std::fs::metadata(file).map(|m| m.is_dir()).unwrap_or(false);
    let version = c
        .get_property(
            "org.freedesktop.portal.Documents",
            "/org/freedesktop/portal/documents",
            "org.freedesktop.portal.Documents",
            "version",
        )
        .ok()
        .and_then(|v| v.as_u32())
        .unwrap_or(1);
    if version < 4 && is_dir {
        return Err(format!(
            "Directory forwarding needs version 4 of the document portal (have version {})",
            version
        ));
    }
    let perms = Value::str_array(&["read", "write"]);
    if version >= 2 {
        // DOCUMENT_ADD_FLAGS_REUSE_EXISTING = 1, DIRECTORY = 8
        let flags = 1u32 | if is_dir { 8 } else { 0 };
        let m = c
            .call(
                Some("org.freedesktop.portal.Documents"),
                "/org/freedesktop/portal/documents",
                Some("org.freedesktop.portal.Documents"),
                "AddFull",
                vec![
                    Value::Array("h".into(), vec![Value::Fd(0)]),
                    Value::U32(flags),
                    Value::Str(app_id.into()),
                    perms,
                ],
                vec![fd.as_raw_fd()],
                TIMEOUT,
            )
            .map_err(|e: DbusError| e.message)?;
        match m.body.first() {
            Some(Value::Array(_, ids)) if !ids.is_empty() => Ok(ids[0].as_str().unwrap_or("").to_string()),
            _ => Err("document portal returned no id".into()),
        }
    } else {
        let m = c
            .call(
                Some("org.freedesktop.portal.Documents"),
                "/org/freedesktop/portal/documents",
                Some("org.freedesktop.portal.Documents"),
                "Add",
                vec![Value::Fd(0), Value::Bool(true), Value::Bool(false)],
                vec![fd.as_raw_fd()],
                TIMEOUT,
            )
            .map_err(|e| e.message)?;
        let id = m.body.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
        c.call(
            Some("org.freedesktop.portal.Documents"),
            "/org/freedesktop/portal/documents",
            Some("org.freedesktop.portal.Documents"),
            "GrantPermissions",
            vec![Value::Str(id.clone()), Value::Str(app_id.into()), perms],
            vec![],
            TIMEOUT,
        )
        .map_err(|e| e.message)?;
        Ok(id)
    }
}

/// `systemd_unit_name_escape`.
pub fn unit_name_escape(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b == b':' || b == b'_' || b == b'.' {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\x{:02x}", b));
        }
    }
    out
}

/// True when this process already runs in a systemd service cgroup
/// (architecture.md 6.10: then the scope step is skipped).
pub fn in_service_cgroup() -> bool {
    match util::read_to_string("/proc/self/cgroup") {
        Some(s) => s.lines().any(|l| l.trim_end().ends_with(".service")),
        None => false,
    }
}

/// `flatpak_run_in_transient_unit`, named `app-flatnix-<app>-<id>.scope`.
pub fn run_in_transient_unit(uid: u32, app_id: &str, instance_id: &str) -> Result<(), String> {
    let path = format!("/run/user/{}/systemd/private", uid);
    if !util::exists(&path) {
        return Err("No systemd user session available, cgroups not available".into());
    }
    let mut c = Connection::open(&format!("unix:path={}", path), false, false).map_err(|e| e.to_string())?;
    let name = format!(
        "app-flatnix-{}-{}.scope",
        unit_name_escape(app_id),
        unit_name_escape(instance_id)
    );
    // SAFETY: getpid has no preconditions.
    let pid = unsafe { libc::getpid() } as u32;
    let props = Value::Array(
        "(sv)".into(),
        vec![Value::Struct(vec![
            Value::Str("PIDs".into()),
            Value::Variant(Box::new(Value::Array("u".into(), vec![Value::U32(pid)]))),
        ])],
    );
    let aux = Value::Array("(sa(sv))".into(), vec![]);
    let reply = c
        .call(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            Some("org.freedesktop.systemd1.Manager"),
            "StartTransientUnit",
            vec![Value::Str(name.clone()), Value::Str("fail".into()), props, aux],
            vec![],
            TIMEOUT,
        )
        .map_err(|e| e.to_string())?;
    let job = reply.body.first().and_then(|v| v.as_str()).unwrap_or("").to_string();
    crate::debug(&format!("StartTransientUnit {} -> job {}", name, job));
    // Wait for JobRemoved(u id, o job, s unit, s result) of our job. On
    // systemd's private socket signals reach every peer.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timed out waiting for JobRemoved".into());
        }
        let m = c.read_message(left).map_err(|e| e.to_string())?;
        if m.msg_type == SIGNAL
            && m.member.as_deref() == Some("JobRemoved")
            && m.body.get(1).and_then(|v| v.as_str()) == Some(job.as_str())
        {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape() {
        assert_eq!(unit_name_escape("org.gnome.TextEditor"), "org.gnome.TextEditor");
        assert_eq!(unit_name_escape("org.flatnix.my-app"), "org.flatnix.my\\x2dapp");
    }
}
