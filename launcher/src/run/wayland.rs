// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Port of Flatpak's common/flatpak-run-wayland.c: Wayland socket handling
//! and the wp_security_context_manager_v1 listener, done in-process.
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

/// Globals that a compositor with `wp_security_context_v1` hides from
/// sandboxed clients and that give a client a capability over the rest of
/// the session: capturing the screen or other windows, reading or setting
/// the clipboard, injecting input, drawing over other windows, listing or
/// controlling other windows and outputs, locking the session. Protocol
/// interface names only, never programs. The base is sway's
/// `is_privileged()` (tests/vm/wayland.nix PRIVILEGED; a unit test keeps
/// that file's MUST_HIDE set and the builder's PRIVILEGED_WAYLAND inside this
/// table), plus the KDE and Hyprland equivalents. Left out because they grant
/// no such capability: `zxdg_output_manager_v1` (output geometry, offered
/// everywhere), keyboard-shortcuts inhibit, transient seats, workspaces and
/// DRM leases.
const PRIVILEGED_GLOBALS: &[&str] = &[
    // screen and window capture
    "zwlr_screencopy_manager_v1",
    "ext_image_copy_capture_manager_v1",
    "ext_output_image_capture_source_manager_v1",
    "ext_foreign_toplevel_image_capture_source_manager_v1",
    "zwlr_export_dmabuf_manager_v1",
    "hyprland_toplevel_export_manager_v1",
    "zkde_screencast_unstable_v1",
    // clipboard without focus
    "zwlr_data_control_manager_v1",
    "ext_data_control_manager_v1",
    // input injection
    "zwp_virtual_keyboard_manager_v1",
    "zwlr_virtual_pointer_manager_v1",
    "org_kde_kwin_fake_input",
    "zwp_input_method_manager_v2",
    // surfaces above other windows, session lock
    "zwlr_layer_shell_v1",
    "ext_session_lock_manager_v1",
    // other windows: list and control
    "zwlr_foreign_toplevel_manager_v1",
    "ext_foreign_toplevel_list_v1",
    "org_kde_plasma_window_management",
    // outputs: configure, power, colour
    "zwlr_output_manager_v1",
    "zwlr_output_power_manager_v1",
    "zwlr_gamma_control_manager_v1",
    "hyprland_ctm_control_manager_v1",
];

/// The interface names of the globals the compositor at `path` offers
/// (`flatnix doctor`): one connection and one roundtrip, nothing bound.
pub fn compositor_globals(path: &str) -> Result<Vec<String>, String> {
    let stream = UnixStream::connect(path).map_err(|e| format!("connect {}: {}", path, e))?;
    let conn = Connection::from_socket(stream).map_err(|e| format!("wayland connection: {}", e))?;
    let (globals, _queue) = registry_queue_init::<State>(&conn).map_err(|e| format!("wayland registry: {}", e))?;
    let mut v: Vec<String> = globals
        .contents()
        .with_list(|l| l.iter().map(|g| g.interface.clone()).collect());
    v.sort();
    v.dedup();
    Ok(v)
}

/// The interface name of the security-context manager global.
pub const SECURITY_CONTEXT_GLOBAL: &str = "wp_security_context_manager_v1";

/// The globals of `offered` that are in `PRIVILEGED_GLOBALS`, sorted and
/// without duplicates (a compositor may offer one global per output).
pub fn privileged_globals<'a>(offered: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut v: Vec<String> = offered
        .into_iter()
        .filter(|i| PRIVILEGED_GLOBALS.contains(i))
        .map(String::from)
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The warning for an app that gets the raw socket of a compositor without
/// `wp_security_context_v1`, or None when that socket offers none of
/// [`PRIVILEGED_GLOBALS`] (GNOME's mutter, Weston): then the raw socket
/// gives the app nothing a security context would have hidden.
fn raw_socket_warning(app_id: &str, privileged: &[String]) -> Option<String> {
    if privileged.is_empty() {
        return None;
    }
    Some(format!(
        "compositor has no wp_security_context_v1: {} gets the raw Wayland socket, with {} \
         (see docs/security-tradeoffs.md 2.3)",
        app_id,
        privileged.join(", ")
    ))
}

/// [+] The warning for a security context that the compositor offers but
/// that could not be set up under `auto`: the app gets no Wayland socket, as
/// in Flatpak, and a `fallback-x11` grant gives it no X11 either, because
/// that grant depends on the host's Wayland display
/// (docs/security-tradeoffs.md 2.3).
pub(crate) fn context_failed_warning(app_id: &str, reason: &str) -> String {
    format!(
        "Wayland security context failed ({}): {} gets no Wayland socket, and a fallback-x11 grant \
         gives it no X11 either. Check that the compositor works and that $XDG_RUNTIME_DIR is writable \
         and not full, or set wayland.securityContext = \"off\" to use the raw socket \
         (see docs/security-tradeoffs.md 2.3)",
        reason, app_id
    )
}

/// The report for an app with user namespaces (and so `chroot`) that
/// falls back to the raw socket under `auto` because the compositor has no
/// `wp_security_context_v1`: a compositor that identifies such a client by
/// `/proc/<pid>/root/.flatpak-info` can be misled by it
/// (docs/security-tradeoffs.md 1.1, 2.3). Unlike [`raw_socket_warning`] it
/// does not depend on the globals offered: what the compositor grants a
/// client it takes for sandboxed, or for a host app, is its own policy.
/// `require` already refuses; `off` is an explicit choice and gets none.
pub(crate) fn userns_raw_socket_warning(userns: bool, mode: &str) -> Option<&'static str> {
    (userns && mode == "auto").then_some(
        "allowUserNamespaces: the compositor has no Wayland security context. A compromised app can hide or \
         forge its app ID towards compositors that identify clients by /.flatpak-info. Set \
         wayland.securityContext = \"require\" to refuse",
    )
}

enum SecCtx {
    /// Socket path of the new listener.
    Created(String),
    /// Compositor has no wp_security_context_manager_v1; carries the
    /// [`PRIVILEGED_GLOBALS`] it offers on the raw socket.
    Unavailable(Vec<String>),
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
        Err(_) => {
            let offered = globals
                .contents()
                .with_list(|l| privileged_globals(l.iter().map(|g| g.interface.as_str())));
            return SecCtx::Unavailable(offered);
        }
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
/// security-context socket path would not fit in `sun_path`. `userns`
/// says whether the sandbox being built has user namespaces of its own
/// (`Profile::user_namespaces()` for a launch): with it, the `auto` fallback
/// to the raw socket is reported (`userns_raw_socket_warning`).
#[allow(clippy::too_many_arguments)]
pub fn add_wayland_args(
    bw: &mut Bwrap,
    real_runtime_dir: &str,
    app_id: &str,
    instance_id: &str,
    allowed: bool,
    inherit_wayland_socket: bool,
    mode: &str,
    userns: bool,
    context_failure: &mut Option<String>,
) -> Result<bool, String> {
    // [+] A compositor connection handed to us in WAYLAND_SOCKET reaches the
    // sandbox only where it is passed on below on purpose: on every other
    // way out (no Wayland grant, a failed security context, a sub-sandbox)
    // it is closed on exec. bwrap passes every inherited fd to the app, and
    // that connection has no security context.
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
                // Flatpak: security context available but failed -> no
                // wayland (docs/security-tradeoffs.md 2.3). [+] Said in a
                // warning, not only in a debug line: the app may get no
                // display at all.
                crate::warn(&context_failed_warning(app_id, &e));
                *context_failure = Some(e);
                return Ok(false);
            }
            // An environment error, not a compositor one: report it in every
            // mode instead of silently running without Wayland.
            SecCtx::PathTooLong(e) => return Err(e),
            SecCtx::Unavailable(privileged) => {
                if mode == "require" {
                    return Err(
                        "compositor does not support wp_security_context_manager_v1 (waylandSecurityContext = require)"
                            .into(),
                    );
                }
                crate::debug("Wayland display does not support security_context_manager_v1");
                // `auto` falls back to the raw socket, as Flatpak does; say
                // so when that socket hands the app privileged globals.
                // (`off` is never asked: no extra connection for a choice
                // the user made explicitly.)
                if let Some(w) = raw_socket_warning(app_id, &privileged) {
                    crate::warn(&w);
                }
                if let Some(w) = userns_raw_socket_warning(userns, mode) {
                    crate::warn(w);
                }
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
            let r = add_wayland_args(
                &mut with,
                "/nonexistent",
                "a.b.c",
                "1",
                true,
                true,
                "auto",
                false,
                &mut None,
            );
            assert_eq!(r, Ok(false));
            assert!(!cloexec(fds[0]), "the inherited connection must survive exec");

            let mut without = Bwrap::new(false);
            without.set_env("WAYLAND_SOCKET", "99");
            let r = add_wayland_args(
                &mut without,
                "/nonexistent",
                "a.b.c",
                "1",
                true,
                false,
                "auto",
                false,
                &mut None,
            );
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
            let e = add_wayland_args(
                &mut bw,
                "/nonexistent",
                "a.b.c",
                "1",
                true,
                false,
                "require",
                false,
                &mut None,
            )
            .unwrap_err();
            assert!(e.contains("no Wayland socket"), "{}", e);
            for mode in ["auto", "off"] {
                let mut bw = Bwrap::new(true);
                assert_eq!(
                    add_wayland_args(
                        &mut bw,
                        "/nonexistent",
                        "a.b.c",
                        "1",
                        true,
                        false,
                        mode,
                        false,
                        &mut None
                    ),
                    Ok(false),
                    "{}",
                    mode
                );
                assert!(bw.runtime_dir_members.is_empty(), "{}", mode);
            }
        });
    }

    /// [+] A security context that fails under `auto` (here: a compositor
    /// socket that nobody listens on) gives no Wayland socket, as documented
    /// (docs/security-tradeoffs.md 2.3), and the reason reaches the caller
    /// for the failed-start advice; `require` refuses with it.
    #[test]
    fn failed_context_is_reported() {
        let _g = env_lock();
        let d = std::env::temp_dir().join(format!("flatnix-wl-failed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        crate::test_dead_socket(d.join("wayland-flatnix-test"));
        let rt = d.to_str().unwrap().to_string();
        with_test_display(|| {
            let mut bw = Bwrap::new(true);
            let mut failed = None;
            assert_eq!(
                add_wayland_args(&mut bw, &rt, "a.b.c", "1", true, false, "auto", false, &mut failed),
                Ok(false)
            );
            let e = failed.expect("the failure is reported");
            assert!(e.starts_with("connect "), "{}", e);
            assert!(bw.runtime_dir_members.is_empty());
            assert!(bw.is_empty(), "{:?}", bw.render_dry());
            let mut bw = Bwrap::new(true);
            let e = add_wayland_args(&mut bw, &rt, "a.b.c", "1", true, false, "require", false, &mut None).unwrap_err();
            assert!(
                e.starts_with("Wayland security context required but failed: connect "),
                "{}",
                e
            );
        });
        let w = context_failed_warning("a.b.c", "wayland roundtrip: Protocol error");
        assert!(
            w.starts_with(
                "Wayland security context failed (wayland roundtrip: Protocol error): a.b.c gets no Wayland socket"
            ),
            "{}",
            w
        );
        assert!(w.contains("fallback-x11 grant gives it no X11 either"), "{}", w);
        assert!(w.contains("wayland.securityContext = \"off\""), "{}", w);
        assert!(w.contains("docs/security-tradeoffs.md 2.3"), "{}", w);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Only an app with user namespaces under `auto` is told about the raw
    /// socket: `require` refuses instead, `off` is the user's explicit
    /// choice, and an app without user namespaces cannot change what the
    /// compositor reads from `/.flatpak-info`.
    #[test]
    fn userns_raw_socket_warning_only_for_userns_auto() {
        let w = userns_raw_socket_warning(true, "auto").expect("userns + auto warns");
        assert!(w.starts_with("allowUserNamespaces: "), "{}", w);
        assert!(w.contains("hide or forge its app ID"), "{}", w);
        assert!(w.contains("/.flatpak-info"), "{}", w);
        assert!(w.contains("wayland.securityContext = \"require\""), "{}", w);
        for (userns, mode) in [
            (false, "auto"),
            (true, "off"),
            (true, "require"),
            (false, "off"),
            (false, "require"),
        ] {
            assert_eq!(userns_raw_socket_warning(userns, mode), None, "{} {}", userns, mode);
        }
    }

    /// Without a Wayland grant the fd named by WAYLAND_SOCKET is closed on
    /// exec, so it never reaches the sandbox.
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
            add_wayland_args(
                &mut bw,
                "/nonexistent",
                "a.b.c",
                "1",
                false,
                true,
                "auto",
                false,
                &mut None
            ),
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

    /// A global list modelled on what headless sway 1.12 offers an
    /// unsandboxed client (sway/server.c; vm-wayland "host client sees the
    /// privileged globals"), minus wp_security_context_manager_v1: what a
    /// wlroots compositor without the protocol offers. Some globals appear
    /// twice, as with one per output.
    const SWAY_RAW: &[&str] = &[
        "wl_compositor",
        "wl_subcompositor",
        "wl_shm",
        "wl_seat",
        "wl_output",
        "wl_output",
        "wl_data_device_manager",
        "xdg_wm_base",
        "zxdg_output_manager_v1",
        "wp_viewporter",
        "zwp_linux_dmabuf_v1",
        "xdg_activation_v1",
        "zwp_primary_selection_device_manager_v1",
        "zwlr_screencopy_manager_v1",
        "ext_image_copy_capture_manager_v1",
        "ext_output_image_capture_source_manager_v1",
        "zwlr_export_dmabuf_manager_v1",
        "zwlr_data_control_manager_v1",
        "ext_data_control_manager_v1",
        "zwp_virtual_keyboard_manager_v1",
        "zwlr_virtual_pointer_manager_v1",
        "zwp_input_method_manager_v2",
        "zwlr_layer_shell_v1",
        "zwlr_foreign_toplevel_manager_v1",
        "ext_foreign_toplevel_list_v1",
        "zwlr_output_manager_v1",
        "zwlr_output_power_manager_v1",
        "zwlr_gamma_control_manager_v1",
        "zwlr_gamma_control_manager_v1",
        "ext_session_lock_manager_v1",
        "zwp_keyboard_shortcuts_inhibit_manager_v1",
        "ext_transient_seat_manager_v1",
        "ext_workspace_manager_v1",
        "wp_drm_lease_device_v1",
        "zwlr_screencopy_manager_v1",
    ];

    #[test]
    fn raw_socket_warning_names_privileged_globals() {
        let p = privileged_globals(SWAY_RAW.iter().copied());
        let mut want: Vec<String> = [
            "ext_data_control_manager_v1",
            "ext_foreign_toplevel_list_v1",
            "ext_image_copy_capture_manager_v1",
            "ext_output_image_capture_source_manager_v1",
            "ext_session_lock_manager_v1",
            "zwlr_data_control_manager_v1",
            "zwlr_export_dmabuf_manager_v1",
            "zwlr_foreign_toplevel_manager_v1",
            "zwlr_gamma_control_manager_v1",
            "zwlr_layer_shell_v1",
            "zwlr_output_manager_v1",
            "zwlr_output_power_manager_v1",
            "zwlr_screencopy_manager_v1",
            "zwp_input_method_manager_v2",
            "zwp_virtual_keyboard_manager_v1",
            "zwlr_virtual_pointer_manager_v1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        want.sort();
        assert_eq!(p, want);
        let w = raw_socket_warning("org.example.App", &p).unwrap();
        assert!(
            w.starts_with(
                "compositor has no wp_security_context_v1: org.example.App gets the raw Wayland socket, with "
            ),
            "{}",
            w
        );
        assert!(w.contains("zwlr_screencopy_manager_v1, "), "{}", w);
        assert!(w.contains("zwp_virtual_keyboard_manager_v1"), "{}", w);
        assert!(w.ends_with("(see docs/security-tradeoffs.md 2.3)"), "{}", w);
    }

    /// Compositors whose raw socket offers nothing privileged: no warning.
    #[test]
    fn raw_socket_warning_silent_without_privileged_globals() {
        // GNOME (mutter): none of the table, only its own shell protocols.
        let mutter = [
            "wl_compositor",
            "wl_shm",
            "wl_seat",
            "wl_output",
            "xdg_wm_base",
            "gtk_shell1",
            "zwp_text_input_manager_v3",
            "zxdg_output_manager_v1",
            "zwp_linux_dmabuf_v1",
            "wp_viewporter",
            "xdg_activation_v1",
            "zwp_pointer_constraints_v1",
            "zwp_relative_pointer_manager_v1",
            "zwp_idle_inhibit_manager_v1",
            "zwp_keyboard_shortcuts_inhibit_manager_v1",
            "zxdg_importer_v2",
            "zxdg_exporter_v2",
            "wp_fractional_scale_manager_v1",
        ];
        assert_eq!(privileged_globals(mutter.iter().copied()), Vec::<String>::new());
        assert_eq!(
            raw_socket_warning("a.b.c", &privileged_globals(mutter.iter().copied())),
            None
        );
        // Weston 16: its capture and debug globals are off unless enabled.
        let weston = [
            "wl_compositor",
            "wl_subcompositor",
            "wl_shm",
            "wl_seat",
            "wl_output",
            "xdg_wm_base",
            "wl_data_device_manager",
            "zwp_linux_dmabuf_v1",
            "wp_presentation",
            "wp_viewporter",
            "zwp_text_input_manager_v1",
            "zwp_input_timestamps_manager_v1",
            "weston_desktop_shell",
        ];
        assert_eq!(
            raw_socket_warning("a.b.c", &privileged_globals(weston.iter().copied())),
            None
        );
        assert_eq!(raw_socket_warning("a.b.c", &[]), None);
    }

    /// No false positives: ordinary globals and the harmless ones that sway
    /// also hides are never flagged; every table entry is a protocol name.
    #[test]
    fn privileged_table_has_no_ordinary_globals() {
        for g in [
            "zxdg_output_manager_v1",
            "zwp_keyboard_shortcuts_inhibit_manager_v1",
            "ext_transient_seat_manager_v1",
            "ext_workspace_manager_v1",
            "wp_drm_lease_device_v1",
            "wp_security_context_manager_v1",
        ] {
            assert!(!PRIVILEGED_GLOBALS.contains(&g), "{}", g);
        }
        for g in PRIVILEGED_GLOBALS {
            assert!(!g.starts_with("wl_") && !g.starts_with("xdg_"), "{}", g);
            assert!(
                g.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "{}",
                g
            );
        }
        let mut sorted = PRIVILEGED_GLOBALS.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), PRIVILEGED_GLOBALS.len(), "duplicate entry");
    }

    /// The table covers every global that vm-wayland requires sway to hide and
    /// every one that makes a program a desktop component for the builder,
    /// except the security-context manager and the two that give no such
    /// capability (see PRIVILEGED_GLOBALS). Read at run time: the Nix build's
    /// source has neither file, `just unit` (CI) has.
    #[test]
    fn privileged_table_covers_the_other_lists() {
        for (file, list) in [
            ("tests/vm/wayland.nix", "MUST_HIDE = {"),
            ("lib/mkprofile/flatnix_mkprofile/component.py", "PRIVILEGED_WAYLAND = {"),
        ] {
            let path = format!("{}/../{}", env!("CARGO_MANIFEST_DIR"), file);
            let Ok(text) = std::fs::read_to_string(&path) else {
                crate::test_skip(&format!("{} is not in this source tree", path));
                return;
            };
            let start = text.find(list).unwrap_or_else(|| panic!("{} in {}", list, file));
            let body = &text[start..start + text[start..].find('}').expect("end of the list")];
            // the builder's table also has the families ("layer-shell"), and
            // no global has a `-` in its name
            let quoted = body.split('"').skip(1).step_by(2);
            let names: Vec<&str> = quoted.filter(|n| !n.contains('-')).collect();
            assert!(names.len() >= 5, "{}: {:?}", file, names);
            for n in names {
                assert!(
                    PRIVILEGED_GLOBALS.contains(&n)
                        || [
                            "wp_security_context_manager_v1",
                            "ext_workspace_manager_v1",
                            "ext_transient_seat_manager_v1",
                        ]
                        .contains(&n),
                    "{} is in {} but not in PRIVILEGED_GLOBALS (launcher/src/run/wayland.rs)",
                    n,
                    file
                );
            }
        }
    }

    /// `off` never asks the compositor and never warns; `require` refuses
    /// without a compositor socket. Both are decided before any connection.
    #[test]
    fn off_and_require_without_socket() {
        let _g = env_lock();
        with_test_display(|| {
            let mut bw = Bwrap::new(true);
            // no socket at the path: `off` binds nothing and does not fail
            assert_eq!(
                add_wayland_args(
                    &mut bw,
                    "/nonexistent",
                    "a.b.c",
                    "1",
                    true,
                    false,
                    "off",
                    false,
                    &mut None
                ),
                Ok(false)
            );
            let mut bw = Bwrap::new(true);
            assert!(add_wayland_args(
                &mut bw,
                "/nonexistent",
                "a.b.c",
                "1",
                true,
                false,
                "require",
                false,
                &mut None
            )
            .is_err());
        });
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

    /// Without a Wayland grant nothing is bound and the variables that name
    /// a compositor connection are dropped; a WAYLAND_SOCKET that is not a
    /// file descriptor number is ignored. Takes the variable only while the
    /// other tests of it cannot run: they serialise on ENV.
    #[test]
    fn no_wayland_grant_binds_nothing() {
        let _g = env_lock();
        let mut bw = Bwrap::new(true);
        bw.set_env("WAYLAND_DISPLAY", "wayland-1");
        bw.set_env("WAYLAND_SOCKET", "3");
        bw.set_env("OTHER", "x");
        let d = std::env::temp_dir().join(format!("flatnix-wl-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let rt = d.to_str().unwrap();
        assert_eq!(
            add_wayland_args(&mut bw, rt, "a.b.c", "1", false, true, "auto", false, &mut None),
            Ok(false)
        );
        assert!(bw.is_empty(), "{:?}", bw.render_dry());
        assert!(bw.runtime_dir_members.is_empty());
        assert_eq!(bw.env.keys().collect::<Vec<_>>(), vec!["OTHER"]);
        for (v, want) in [
            ("2147483648", None),
            ("2147483647", Some(i32::MAX)),
            ("-1", None),
            ("3x", None),
            ("", None),
            ("7", Some(7)),
        ] {
            std::env::set_var("WAYLAND_SOCKET", v);
            assert_eq!(socket_fd_env(), want, "{:?}", v);
        }
        std::env::remove_var("WAYLAND_SOCKET");
        assert_eq!(socket_fd_env(), None);
        let _ = std::fs::remove_dir_all(&d);
    }
}
