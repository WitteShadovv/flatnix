// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Port of Flatpak's common/flatpak-run-dbus.c: xdg-dbus-proxy argument
// construction (session, system, a11y buses with Flatpak's default rules)
// and starting the proxy inside its own bwrap that carries the app's
// /.flatpak-info (architecture.md I2).
//   Copyright © 2014-2019 Red Hat, Inc

use std::ffi::CString;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use super::bwrap::{Bwrap, FdSource};
use crate::context::{Context, Policy, SOCKET_SESSION_BUS, SOCKET_SYSTEM_BUS};
use crate::util::{self, Error, Result};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Bus {
    Session,
    System,
    A11y,
}

pub struct ProxyArgs {
    pub args: Vec<String>,
    pub dry: bool,
    pub real_runtime_dir: String,
    /// Sockets created on the host (cleaned up on failure).
    pub created: Vec<String>,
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
        }
    }

    pub fn is_empty(&self) -> bool {
        self.args.is_empty()
    }

    /// `create_proxy_socket`.
    fn create_socket(&mut self, template: &str, token: &str) -> Option<String> {
        if self.dry {
            return Some(token.to_string());
        }
        let dir = format!("{}/.dbus-proxy", self.real_runtime_dir);
        util::mkdir_p(&dir, 0o755).ok()?;
        let mut t = format!("{}/{}", dir, template).into_bytes();
        t.push(0);
        // SAFETY: NUL-terminated mutable template.
        let fd = unsafe { libc::mkostemp(t.as_mut_ptr() as *mut libc::c_char, libc::O_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        // SAFETY: closing our placeholder file fd.
        unsafe { libc::close(fd) };
        t.pop();
        let p = String::from_utf8(t).ok()?;
        self.created.push(p.clone());
        Some(p)
    }

    /// `flatpak_context_add_bus_filters`.
    fn add_bus_filters(&mut self, ctx: &Context, app_id: Option<&str>, bus: Bus) {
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
            if *pol > Policy::None {
                self.args.push(format!("--{}={}", pol.as_str(), name));
            }
        }
    }
}

/// `flatpak_run_add_session_dbus_args`.
pub fn add_session_dbus_args(
    bw: &mut Bwrap,
    px: &mut ProxyArgs,
    sockets: u32,
    ctx: &Context,
    app_id: &str,
    log: bool,
) -> bool {
    let unrestricted = sockets & SOCKET_SESSION_BUS != 0;
    let dbus_address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let session_socket = match &dbus_address {
        Some(a) => extract_unix_path(a),
        None => {
            let p = format!("{}/bus", px.real_runtime_dir);
            match util::stat(&p) {
                // SAFETY: getuid has no preconditions.
                Some(st) if util::is_type(&st, libc::S_IFSOCK) && st.st_uid == unsafe { libc::getuid() } => Some(p),
                _ => return false,
            }
        }
    };
    if unrestricted {
        crate::debug("Allowing session-dbus access");
    }
    if let (Some(sock), true) = (&session_socket, unrestricted) {
        bw.add(&["--ro-bind", sock, "/run/flatpak/bus"]);
        bw.set_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/flatpak/bus");
        bw.add_runtime_dir_member("bus");
        return true;
    }
    if let Some(addr) = dbus_address {
        let Some(sock) = px.create_socket("session-bus-proxy-XXXXXX", "{proxy:session}") else {
            return false;
        };
        px.args.push(addr);
        px.args.push(sock.clone());
        if !unrestricted {
            px.add_bus_filters(ctx, Some(app_id), Bus::Session);
            px.args.push("--call=org.freedesktop.portal.*=*".into());
            px.args
                .push("--broadcast=org.freedesktop.portal.*=@/org/freedesktop/portal/*".into());
        }
        if log {
            px.args.push("--log".into());
        }
        bw.add(&["--ro-bind", &sock, "/run/flatpak/bus"]);
        bw.set_env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/flatpak/bus");
        bw.add_runtime_dir_member("bus");
        return true;
    }
    false
}

/// `flatpak_run_add_system_dbus_args`.
pub fn add_system_dbus_args(bw: &mut Bwrap, px: &mut ProxyArgs, sockets: u32, ctx: &Context, log: bool) -> bool {
    let unrestricted = sockets & SOCKET_SYSTEM_BUS != 0;
    let dbus_address = std::env::var("DBUS_SYSTEM_BUS_ADDRESS").ok();
    let system_socket = match &dbus_address {
        Some(a) => extract_unix_path(a),
        None if util::exists("/var/run/dbus/system_bus_socket") => Some("/var/run/dbus/system_bus_socket".to_string()),
        None => None,
    };
    if let (Some(sock), true) = (&system_socket, unrestricted) {
        bw.add(&["--ro-bind", sock, "/run/dbus/system_bus_socket"]);
        bw.set_env("DBUS_SYSTEM_BUS_ADDRESS", "unix:path=/run/dbus/system_bus_socket");
        return true;
    }
    if ctx.needs_system_bus_proxy() {
        let Some(sock) = px.create_socket("system-bus-proxy-XXXXXX", "{proxy:system}") else {
            return false;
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
        return true;
    }
    false
}

/// `flatpak_run_add_a11y_dbus_args` (the address is resolved by the caller).
pub fn add_a11y_dbus_args(
    bw: &mut Bwrap,
    px: &mut ProxyArgs,
    ctx: &Context,
    app_id: &str,
    a11y_address: Option<String>,
    log: bool,
) -> bool {
    let Some(addr) = a11y_address else { return false };
    let Some(sock) = px.create_socket("a11y-bus-proxy-XXXXXX", "{proxy:a11y}") else {
        return false;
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
    true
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

/// Spawn `bwrap --args N -- xdg-dbus-proxy --args=M` detached (double
/// fork like g_spawn_async without DO_NOT_REAP_CHILD), then wait until the
/// proxy writes one byte to the sync pipe.
pub fn start(
    pw: Bwrap,
    bwrap_path: &str,
    proxy_path: &str,
    px: &ProxyArgs,
    sync_write: OwnedFd,
    sync_read: RawFd,
) -> Result<()> {
    let fin = pw.finish(bwrap_path)?;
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
                libc::_exit(if pid2 < 0 { 1 } else { 0 });
            }
            libc::setpgid(0, 0);
            // The Rust runtime ignores SIGPIPE; an ignored disposition
            // survives execve, so restore the default (and an empty mask).
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            for fd in &inherit {
                libc::lseek(*fd, 0, libc::SEEK_SET);
                let fl = libc::fcntl(*fd, libc::F_GETFD);
                libc::fcntl(*fd, libc::F_SETFD, fl & !libc::FD_CLOEXEC);
            }
            libc::execve(ptrs[0], ptrs.as_ptr(), environ);
            libc::_exit(127);
        }
    }
    let mut status = 0;
    // SAFETY: reap the intermediate child.
    unsafe { libc::waitpid(pid, &mut status, 0) };
    drop(fin);
    drop(args_fd);
    // Close our copy of the write end, otherwise the read below would hang
    // if the proxy fails to start.
    drop(sync_write);
    let mut x = [0u8; 1];
    loop {
        // SAFETY: valid buffer, our read end.
        let n = unsafe { libc::read(sync_read, x.as_mut_ptr() as *mut libc::c_void, 1) };
        if n == 1 {
            return Ok(());
        }
        if n < 0 && util::errno() == libc::EINTR {
            continue;
        }
        return Err(Error::setup("Failed to sync with dbus proxy"));
    }
}
