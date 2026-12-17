// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
// Port of Flatpak's common/flatpak-run-wayland.c: Wayland socket handling
// and the wp_security_context_manager_v1 listener, done in-process.
//   Copyright © 2014-2019 Red Hat, Inc
//   Copyright © 2024 Collabora Ltd.

use std::os::fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::wp::security_context::v1::client::{
    wp_security_context_manager_v1::WpSecurityContextManagerV1, wp_security_context_v1::WpSecurityContextV1,
};

use super::bwrap::Bwrap;
use crate::util;

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WpSecurityContextManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpSecurityContextManagerV1,
        _: <WpSecurityContextManagerV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WpSecurityContextV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &WpSecurityContextV1,
        _: <WpSecurityContextV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

/// `get_wayland_display_name`.
pub fn display_name() -> String {
    std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".to_string())
}

/// `get_wayland_socket_path`.
pub fn socket_path(real_runtime_dir: &str, display: &str) -> String {
    if display.starts_with('/') {
        display.to_string()
    } else {
        util::build_filename(real_runtime_dir, display)
    }
}

fn socket_fd_env() -> Option<RawFd> {
    let v = std::env::var("WAYLAND_SOCKET").ok()?;
    let n: u64 = v.parse().ok()?;
    if n > i32::MAX as u64 {
        return None;
    }
    Some(n as RawFd)
}

/// `flatpak_run_has_wayland`.
pub fn has_wayland(real_runtime_dir: &str) -> bool {
    let p = socket_path(real_runtime_dir, &display_name());
    util::is_socket(&p) || socket_fd_env().is_some()
}

enum SecCtx {
    /// Socket path of the new listener.
    Created(String),
    /// Compositor has no wp_security_context_manager_v1.
    Unavailable,
    /// Available but setting it up failed.
    Failed(String),
    /// Available, but the listener path would not fit in `sun_path`.
    PathTooLong(String),
}

/// `mkstemp` template for the security-context listener socket.
fn wl_socket_template(real_runtime_dir: &str) -> String {
    format!("{}/.flatpak/wl/wayland-XXXXXX", real_runtime_dir)
}

/// The listener path must fit in `sun_path`; checked once the compositor
/// offers the manager, so dry and real runs both report it instead of
/// silently dropping Wayland.
fn check_wl_socket_path(real_runtime_dir: &str) -> Result<(), String> {
    util::check_unix_socket_path("Wayland security-context socket", &wl_socket_template(real_runtime_dir))
        .map_err(|e| e.msg)
}

fn create_wl_socket(real_runtime_dir: &str) -> Result<(String, OwnedFd), String> {
    check_wl_socket_path(real_runtime_dir)?;
    let dir = format!("{}/.flatpak/wl", real_runtime_dir);
    util::mkdir_p(&dir, 0o755).map_err(|e| format!("mkdir {}: {}", dir, e))?;
    let mut tmpl = wl_socket_template(real_runtime_dir).into_bytes();
    tmpl.push(0);
    // SAFETY: NUL-terminated mutable template.
    let fd = unsafe { libc::mkstemp(tmpl.as_mut_ptr() as *mut libc::c_char) };
    if fd < 0 {
        return Err(format!("mkstemp: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: close the placeholder file.
    unsafe { libc::close(fd) };
    tmpl.pop();
    let path = String::from_utf8(tmpl).map_err(|_| "bad path".to_string())?;
    let _ = std::fs::remove_file(&path);
    // SAFETY: socket(2).
    let raw = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        return Err(format!("socket: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: fresh fd.
    let listen = unsafe { OwnedFd::from_raw_fd(raw) };
    // SAFETY: zeroed sockaddr_un is valid.
    let mut sa: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    sa.sun_family = libc::AF_UNIX as libc::sa_family_t;
    if path.len() >= sa.sun_path.len() {
        return Err("socket path too long".into());
    }
    for (i, c) in path.bytes().enumerate() {
        sa.sun_path[i] = c as libc::c_char;
    }
    // SAFETY: valid sockaddr.
    if unsafe {
        libc::bind(
            raw,
            &sa as *const _ as *const libc::sockaddr,
            std::mem::size_of::<libc::sockaddr_un>() as u32,
        )
    } != 0
    {
        return Err(format!("bind {}: {}", path, std::io::Error::last_os_error()));
    }
    // SAFETY: listen on our socket.
    if unsafe { libc::listen(raw, 0) } != 0 {
        return Err(format!("listen: {}", std::io::Error::last_os_error()));
    }
    Ok((path, listen))
}

/// Query (dry run) or create the security context.
fn security_context(bw: &mut Bwrap, real_runtime_dir: &str, display: &str, app_id: &str, instance_id: &str) -> SecCtx {
    let path = socket_path(real_runtime_dir, display);
    let stream = match UnixStream::connect(&path) {
        Ok(s) => s,
        Err(e) => return SecCtx::Failed(format!("connect {}: {}", path, e)),
    };
    let conn = match Connection::from_socket(stream) {
        Ok(c) => c,
        Err(e) => return SecCtx::Failed(format!("wayland connection: {}", e)),
    };
    let (globals, mut queue) = match registry_queue_init::<State>(&conn) {
        Ok(x) => x,
        Err(e) => return SecCtx::Failed(format!("wayland registry: {}", e)),
    };
    let qh = queue.handle();
    let mgr: WpSecurityContextManagerV1 = match globals.bind(&qh, 1..=1, ()) {
        Ok(m) => m,
        Err(_) => return SecCtx::Unavailable,
    };
    if let Err(e) = check_wl_socket_path(real_runtime_dir) {
        mgr.destroy();
        let _ = queue.roundtrip(&mut State);
        return SecCtx::PathTooLong(e);
    }
    if bw.dry {
        mgr.destroy();
        let _ = queue.roundtrip(&mut State);
        // Same position as the real run: `--sync-fd` precedes the socket bind.
        let _ = bw.add_sync_fd();
        return SecCtx::Created("{wayland-socket}".into());
    }
    let (sock_path, listen) = match create_wl_socket(real_runtime_dir) {
        Ok(x) => x,
        Err(e) => {
            mgr.destroy();
            return SecCtx::Failed(e);
        }
    };
    let sync_fd = match bw.add_sync_fd() {
        Ok(Some(fd)) => fd,
        _ => {
            mgr.destroy();
            return SecCtx::Failed("Unable to create sync pipe".into());
        }
    };
    // SAFETY: sync_fd stays open (owned by bw) for the duration of the call.
    let close_fd = unsafe { BorrowedFd::borrow_raw(sync_fd) };
    let ctx = mgr.create_listener(listen.as_fd(), close_fd, &qh, ());
    ctx.set_sandbox_engine("org.flatpak".to_string());
    ctx.set_app_id(app_id.to_string());
    ctx.set_instance_id(instance_id.to_string());
    ctx.commit();
    ctx.destroy();
    let r = queue.roundtrip(&mut State);
    mgr.destroy();
    let _ = conn.flush();
    drop(listen);
    match r {
        Ok(_) => SecCtx::Created(sock_path),
        Err(e) => SecCtx::Failed(format!("wayland roundtrip: {}", e)),
    }
}

/// `flatpak_run_add_wayland_args`. `mode` is the profile's
/// `options.waylandSecurityContext` (auto | require | off).
/// Returns Err for `require` failures and, in any mode, when the
/// security-context socket path would not fit in `sun_path`.
pub fn add_wayland_args(
    bw: &mut Bwrap,
    real_runtime_dir: &str,
    app_id: &str,
    instance_id: &str,
    allowed: bool,
    inherit_wayland_socket: bool,
    mode: &str,
) -> Result<bool, String> {
    // [+] A compositor connection handed to us in WAYLAND_SOCKET reaches the
    // sandbox only where it is passed on below on purpose: on every other
    // way out (no Wayland grant, a failed security context, a sub-sandbox)
    // it is closed on exec. bwrap passes every inherited fd to the app, and
    // that connection has no security context (security audit 2026-12-16).
    if let Some(fd) = socket_fd_env() {
        let _ = util::set_cloexec(fd, true);
    }
    if !allowed {
        bw.unset_env("WAYLAND_DISPLAY");
        bw.unset_env("WAYLAND_SOCKET");
        return Ok(false);
    }
    crate::debug("Allowing wayland access");
    let mut wayland_display = display_name();
    let mut wayland_socket: Option<String> = None;

    if mode != "off" && util::is_socket(&socket_path(real_runtime_dir, &wayland_display)) {
        match security_context(bw, real_runtime_dir, &wayland_display, app_id, instance_id) {
            SecCtx::Created(p) => {
                crate::debug(&format!("Created Wayland socket with security context: {}", p));
                wayland_socket = Some(p);
            }
            SecCtx::Failed(e) => {
                crate::debug(&format!("Failed to set up Wayland security context: {}", e));
                if mode == "require" {
                    return Err(format!("Wayland security context required but failed: {}", e));
                }
                // Flatpak: security context available but failed -> no wayland
                return Ok(false);
            }
            // An environment error, not a compositor one: report it in every
            // mode instead of silently running without Wayland.
            SecCtx::PathTooLong(e) => return Err(e),
            SecCtx::Unavailable => {
                if mode == "require" {
                    return Err(
                        "compositor does not support wp_security_context_manager_v1 (waylandSecurityContext = require)"
                            .into(),
                    );
                }
                crate::debug("Wayland display does not support security_context_manager_v1");
            }
        }
    } else if mode == "require" {
        return Err("no Wayland socket for the required security context".into());
    }

    let wayland_socket = wayland_socket.unwrap_or_else(|| {
        crate::debug("Using ordinary Wayland socket, without security context");
        socket_path(real_runtime_dir, &wayland_display)
    });

    if !wayland_display.starts_with("wayland-") || wayland_display.contains('/') {
        crate::debug(&format!("Not preserving WAYLAND_DISPLAY=\"{}\"", wayland_display));
        wayland_display = "wayland-0".into();
        bw.set_env("WAYLAND_DISPLAY", &wayland_display);
    }
    let sandbox_socket = format!("/run/flatpak/{}", wayland_display);
    let mut res = false;
    if wayland_socket == "{wayland-socket}" || util::is_socket(&wayland_socket) {
        res = true;
        bw.add(&["--ro-bind", &wayland_socket, &sandbox_socket]);
        bw.add_runtime_dir_member(&wayland_display);
    }
    if !inherit_wayland_socket {
        bw.unset_env("WAYLAND_SOCKET");
    }
    if let Some(fd) = socket_fd_env() {
        if inherit_wayland_socket {
            // Flatpak passes the fd itself into bwrap (flatpak_bwrap_add_fd);
            // our envp is allowlist-built, so re-add the variable.
            if !bw.dry {
                let _ = util::set_cloexec(fd, false);
            }
            bw.set_env("WAYLAND_SOCKET", &fd.to_string());
        }
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Serialises the tests that set `WAYLAND_SOCKET` or `WAYLAND_DISPLAY`.
    static ENV: Mutex<()> = Mutex::new(());

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A plain socketpair without CLOEXEC, standing in for a compositor
    /// connection handed to the launcher in `WAYLAND_SOCKET`.
    fn socketpair() -> [RawFd; 2] {
        let mut fds = [0; 2];
        // SAFETY: valid out-array; plain socketpair without CLOEXEC.
        assert_eq!(
            unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) },
            0
        );
        fds
    }

    fn cloexec(fd: RawFd) -> bool {
        // SAFETY: F_GETFD on an fd we own.
        unsafe { libc::fcntl(fd, libc::F_GETFD) & libc::FD_CLOEXEC != 0 }
    }

    /// Runs `f` with `WAYLAND_DISPLAY` naming a socket that does not exist
    /// under `/nonexistent`, so no test reaches a compositor of the machine
    /// running it (an absolute `WAYLAND_DISPLAY` would be used as is).
    fn with_test_display<T>(f: impl FnOnce() -> T) -> T {
        let saved = std::env::var_os("WAYLAND_DISPLAY");
        std::env::set_var("WAYLAND_DISPLAY", "wayland-flatnix-test");
        let r = f();
        match saved {
            Some(v) => std::env::set_var("WAYLAND_DISPLAY", v),
            None => std::env::remove_var("WAYLAND_DISPLAY"),
        }
        r
    }

    /// `--socket=inherit-wayland-socket` (docs/security-tradeoffs.md 2.3):
    /// with the Wayland grant the fd named by WAYLAND_SOCKET stays open
    /// across exec and the variable is set again for the app, as in
    /// Flatpak. This is a raw compositor connection without a security
    /// context. Without the grant the same fd is closed on exec and the
    /// variable is dropped, even when the app has Wayland access.
    #[test]
    fn inherit_wayland_socket_passes_the_fd_only_with_the_grant() {
        let _g = env_lock();
        let fds = socketpair();
        assert!(!cloexec(fds[0]));
        std::env::set_var("WAYLAND_SOCKET", fds[0].to_string());
        let (with, without) = with_test_display(|| {
            let mut with = Bwrap::new(false);
            let r = add_wayland_args(&mut with, "/nonexistent", "a.b.c", "1", true, true, "auto");
            assert_eq!(r, Ok(false));
            assert!(!cloexec(fds[0]), "the inherited connection must survive exec");

            let mut without = Bwrap::new(false);
            without.set_env("WAYLAND_SOCKET", "99");
            let r = add_wayland_args(&mut without, "/nonexistent", "a.b.c", "1", true, false, "auto");
            assert_eq!(r, Ok(false));
            (with, without)
        });
        std::env::remove_var("WAYLAND_SOCKET");
        assert_eq!(with.env.get("WAYLAND_SOCKET"), Some(&fds[0].to_string()));
        assert_eq!(without.env.get("WAYLAND_SOCKET"), None);
        assert!(cloexec(fds[0]), "without the grant the connection is closed on exec");
        // SAFETY: closing our own fds.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
    }

    /// Without a Wayland socket (an X11 session, or a compositor that is
    /// not running) `require` refuses to start and `auto` and `off` go on
    /// without Wayland: the reason `require` is not the default.
    #[test]
    fn require_refuses_without_a_wayland_socket() {
        let _g = env_lock();
        with_test_display(|| {
            let mut bw = Bwrap::new(true);
            let e = add_wayland_args(&mut bw, "/nonexistent", "a.b.c", "1", true, false, "require").unwrap_err();
            assert!(e.contains("no Wayland socket"), "{}", e);
            for mode in ["auto", "off"] {
                let mut bw = Bwrap::new(true);
                assert_eq!(
                    add_wayland_args(&mut bw, "/nonexistent", "a.b.c", "1", true, false, mode),
                    Ok(false),
                    "{}",
                    mode
                );
                assert!(bw.runtime_dir_members.is_empty(), "{}", mode);
            }
        });
    }

    /// Security audit 2026-12-16: without a Wayland grant the fd named by
    /// WAYLAND_SOCKET is closed on exec, so it never reaches the sandbox.
    #[test]
    fn wayland_socket_fd_closed_without_grant() {
        let _g = env_lock();
        let mut fds = [0; 2];
        // SAFETY: valid out-array; plain socketpair without CLOEXEC.
        assert_eq!(
            unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) },
            0
        );
        let flags = |fd| unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert_eq!(flags(fds[0]) & libc::FD_CLOEXEC, 0);
        std::env::set_var("WAYLAND_SOCKET", fds[0].to_string());
        let mut bw = Bwrap::new(true);
        assert_eq!(
            add_wayland_args(&mut bw, "/nonexistent", "a.b.c", "1", false, true, "auto"),
            Ok(false)
        );
        std::env::remove_var("WAYLAND_SOCKET");
        assert_ne!(flags(fds[0]) & libc::FD_CLOEXEC, 0);
        // SAFETY: closing our own fds.
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
    }

    #[test]
    fn wl_socket_path_limit() {
        let fixed = "/.flatpak/wl/wayland-XXXXXX".len();
        let ok = format!("/{}", "r".repeat(util::UNIX_PATH_MAX - fixed - 1));
        assert_eq!(wl_socket_template(&ok).len(), util::UNIX_PATH_MAX);
        assert!(check_wl_socket_path(&ok).is_ok());
        let long = format!("{}r", ok);
        let e = check_wl_socket_path(&long).unwrap_err();
        assert!(e.contains(&wl_socket_template(&long)), "{}", e);
        assert!(e.starts_with("Wayland security-context socket path "), "{}", e);
        assert!(create_wl_socket(&long).is_err());
    }
}
