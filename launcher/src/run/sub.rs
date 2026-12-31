// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Sandbox-mode sub-instances (`flatpak run --sandbox`, docs/spawn.md 5.2):
//! the bwrap argv of flatnix-run's normal launch (mod.rs, architecture.md
//! 6.3) reduced to what a sub-sandbox may have. Flatpak's
//! flatpak_context_make_sandboxed + flatpak_run_app with
//! FLATPAK_RUN_FLAG_SANDBOX, adapted:
//!
//!   * permissions: the grants computed by spawn::policy (a subset of the
//!     caller's record), never a filesystem, persist, bus or D-Bus proxy;
//!   * store: the caller's storeClosure; GPU closures only with dri, ALSA
//!     only with sound, fonts always; for an FHS-mode caller its FHS root
//!     and its ld.so cache (docs/spawn.md 5.2);
//!   * $HOME is an empty tmpfs, /tmp and /var/tmp are private tmpfs, the
//!     runtime dir is a fresh tmpfs with only the granted sockets;
//!   * no ~/.var/app, no app data, no document portal, no per-app dirs;
//!   * exposes (verified by spawn::expose) are mounted object-based where
//!     the caller sees them;
//!   * pid namespace: a new one, or a child of the caller's
//!     (--parent-expose-pids), entered through namespace fds of the
//!     pidfd-verified caller pid 1;
//!   * always --die-with-parent and an own systemd scope;
//!   * an own instance (info with sandbox=true, no instance-path) and an
//!     instance record of kind sub-sandbox.

use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, OwnedFd};

use super::bwrap::{Bwrap, FdSource};
use super::host::HostClosures;
use super::*;
use crate::context::*;
use crate::keyfile::KeyFile;
use crate::profile::Profile;
use crate::spawn::expose::Exposed;
use crate::spawn::policy::Grants;
use crate::spawn::record::{self, Access, Allowed, Export, Kind, Record};
use crate::util::{self, Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PidMode {
    /// A new user and pid namespace, as a normal launch.
    New,
    /// A new pid namespace that is a child of the caller's (zypak).
    Expose,
    /// The caller's pid namespace (pressure-vessel; relaunch only).
    Share,
}

pub struct SubSandbox<'a> {
    pub dry: bool,
    pub profile: &'a Profile,
    pub caller_id: &'a str,
    pub caller_root_id: &'a str,
    /// O_PATH dir fd of the caller's `/proc/<pid>/root` and its pid.
    pub caller_proc_root: &'a OwnedFd,
    pub caller_pid: libc::pid_t,
    /// pidfd of `caller_pid`: checked again after the namespace fds are
    /// opened by pid, so they cannot belong to a process that reused it.
    pub caller_pidfd: &'a OwnedFd,
    pub grants: Grants,
    pub clear_env: bool,
    /// Caller variables (`--env-fd`), then `--unset-env` names.
    pub env: Vec<(String, String)>,
    pub unset_env: Vec<String>,
    pub exposes: Vec<Exposed>,
    pub pid_mode: PidMode,
    pub cwd: Option<String>,
    pub command: Vec<u8>,
    pub args: Vec<Vec<u8>>,
    pub notify_fd: Option<OwnedFd>,
}

/// `open_namespace_fd_if_needed`: an fd for `path` unless it is the
/// namespace we are already in (`other`).
fn ns_fd_if_needed(dirfd: Option<&OwnedFd>, path: &str, other: &str) -> Option<OwnedFd> {
    let fd = match dirfd {
        Some(d) => {
            crate::spawn::sys::openat2(d.as_raw_fd(), path, libc::O_RDONLY, crate::spawn::sys::RESOLVE_CONFINED).ok()?
        }
        None => util::open_fd(path, libc::O_RDONLY | libc::O_CLOEXEC, 0).ok()?,
    };
    let st = crate::spawn::sys::fstat(fd.as_raw_fd()).ok()?;
    let ost = util::stat(other)?;
    (st.st_ino != ost.st_ino || st.st_dev != ost.st_dev).then_some(fd)
}

/// Namespace fds for a pid namespace below (EXPOSE_PIDS) or equal to
/// (SHARE_PIDS) the caller's (port of flatpak-run.c:3879-3906), opened from
/// the pidfd-verified caller pid. Nothing for PidMode::New. Returns
/// `Launch::pid1`.
pub fn add_pidns_args(
    bw: &mut Bwrap,
    mode: PidMode,
    caller_root: &OwnedFd,
    caller_pid: libc::pid_t,
) -> Result<Option<OwnedFd>> {
    if mode == PidMode::New {
        return Ok(None);
    }
    let dry = bw.dry;
    if let Some(fd) = ns_fd_if_needed(Some(caller_root), "/run/.userns", "/proc/self/ns/user") {
        bw.add_fd_arg(
            "--userns",
            "userns",
            if dry { FdSource::Dry } else { FdSource::Owned(fd) },
            None,
        );
        let p2 = format!("/proc/{}/ns/user", caller_pid);
        if let Some(fd2) = ns_fd_if_needed(None, &p2, &format!("/proc/{}/root/run/.userns", caller_pid)) {
            bw.add_fd_arg(
                "--userns2",
                "userns2",
                if dry { FdSource::Dry } else { FdSource::Owned(fd2) },
                None,
            );
        }
    }
    let pidns = util::open_fd(
        &format!("/proc/{}/ns/pid", caller_pid),
        libc::O_RDONLY | libc::O_CLOEXEC,
        0,
    )
    .map_err(|e| Error::setup(format!("caller pid namespace: {}", e)))?;
    bw.add_fd_arg(
        "--pidns",
        "pidns",
        if dry { FdSource::Dry } else { FdSource::Owned(pidns) },
        None,
    );
    if mode == PidMode::Share {
        return Ok(None);
    }
    bw.watch_pid1()
}

/// [+] A caller whose profile allows user namespaces
/// (`options.userNamespaces`, `cli.userNamespaces`) has them enabled in its
/// own user namespace. A sub-instance that joins that namespace
/// (`EXPOSE_PIDS`, `SHARE_PIDS`) could not have them disabled: bwrap's
/// `--assert-userns-disabled` would fail. Such requests are refused here,
/// with the reason, before anything is set up; sub-instances with their own
/// user namespace (`--unshare-user --disable-userns`) are unaffected.
pub fn check_pid_mode(profile: &Profile, mode: PidMode) -> Result<()> {
    if mode != PidMode::New && profile.user_namespaces() {
        return Err(Error::usage(format!(
            "{}: the app allows user namespaces (allowUserNamespaces), so a sub-instance cannot join \
             its pid namespace (EXPOSE_PIDS/SHARE_PIDS) with user namespaces disabled. Refused",
            profile.app_id
        )));
    }
    Ok(())
}

/// Build the sub-sandbox. Returns the launch (or a dry run) plus the
/// record of the new instance (written by the caller of this function
/// after a real build).
pub fn prepare_sandbox(s: SubSandbox) -> Result<(Outcome, Option<Record>)> {
    check_pid_mode(s.profile, s.pid_mode)?;
    build_sandbox(s, host_info()?)
}

/// `prepare_sandbox` for the host `h`.
fn build_sandbox(s: SubSandbox, h: Host) -> Result<(Outcome, Option<Record>)> {
    let dry = s.dry;
    let profile = s.profile;
    let app_id = profile.app_id.clone();
    let mut g = s.grants;
    // [+] options.network (netns.rs): the caller has its own network
    // namespace, which a sub-sandbox cannot join; it gets none rather than
    // the host's (the caller's record withholds the network already)
    if profile.private_network() {
        g.shares &= !SHARED_NETWORK;
    }
    let (shares, sockets, devices, features) = (g.shares, g.sockets, g.devices, g.features);
    crate::debug(&format!(
        "sub-sandbox of {} ({}): shares={:#x} sockets={:#x} devices={:#x} features={:#x}",
        s.caller_id, app_id, shares, sockets, devices, features
    ));
    let closure = read_store_closure(profile)?;
    let bwrap_path = profile.tools.bwrap.clone();
    let bwrap_st = util::stat(&bwrap_path).ok_or_else(|| Error::setup(format!("bwrap {} not found", bwrap_path)))?;
    if bwrap_st.st_mode & libc::S_ISUID != 0 {
        return Err(Error::setup("refusing a setuid bwrap for sub-sandboxes"));
    }
    let seccomp_name = crate::spawn::policy::sub_seccomp(&g);
    // [+] the caller's options.ioUring: "deny" stacks no-io-uring.bpf here too
    let seccomp = open_seccomp_filters(profile, &seccomp_name)?;
    let base = instance::instances_dir(&h.real_rt);
    let run_dir = format!("/run/user/{}", h.uid);

    // [+] Landlock IPC scoping (docs/wayland-only.md 3). flatnix-spawn
    // starts the sub-sandbox outside its caller's Landlock domain, so it
    // gets its own, decided like a normal launch of the caller's profile
    // for the sub-sandbox's grants (`require` and `x11 = deny` with the
    // network refuse it the same way).
    let display_local = std::env::var("DISPLAY")
        .ok()
        .and_then(|d| x11::parse_display(&d).ok())
        .is_some_and(|pd| pd.x11_socket.is_some());
    let (landlock_plan, why) = landlock::decide(&landlock::Facts {
        mode: &profile.options.landlock,
        abi: landlock::abi_version(),
        bwrap_setuid: false,
        local_x11: sockets & SUB_SOCKET_MASK & SOCKET_X11 != 0 && display_local,
        network: shares & SHARED_NETWORK != 0,
        x11_deny: profile.options.x11 == "deny",
        debug: crate::debug_enabled(),
        // the cause in a refusal; a missing Landlock is reported by the
        // app's own launch, so this stays at debug level below
        release: landlock::kernel_release().as_deref(),
    })
    .map_err(Error::setup)?;
    match &landlock_plan {
        Some(p) => crate::debug(&format!(
            "landlock: ABI {}, scoped {} ({})",
            p.abi,
            landlock::scope_names(p.scoped).join(","),
            why
        )),
        None => crate::debug(&format!("landlock: not used ({})", why)),
    }

    // ---- environment (docs/spawn.md 5.6) ----
    let mut bw = Bwrap::new(dry);
    if !s.clear_env {
        bw.env = env::filter_host_env(&env::host_env(), &profile.options.extra_env_passthrough, false);
    }
    // [+] The store roots to bind come from flatnix-spawn's own
    // environment, never from the caller's `s.env` applied below: those
    // would let the app choose a store root for its sub-sandbox.
    let mut locale_roots: BTreeSet<String> = BTreeSet::new();
    for k in env::LOCALE_ARCHIVE_VARS {
        if let Some(la) = std::env::var(k).ok().filter(|_| !s.clear_env) {
            match env::sandbox_locale_archive(&la, util::realpath) {
                Some(r) => {
                    locale_roots.extend(util::store_root(&r));
                    bw.set_env(k, &r);
                }
                None => bw.unset_env(k),
            }
        }
    }
    bw.set_env("PATH", &profile.command.path.join(":"));
    let mut xcd = profile.command.xdg_config_dirs.clone();
    xcd.push("/etc/xdg".into());
    bw.set_env("XDG_CONFIG_DIRS", &xcd.join(":"));
    let mut xdd = profile.command.xdg_data_dirs.clone();
    xdd.push("/run/host/share".into());
    bw.set_env("XDG_DATA_DIRS", &xdd.join(":"));
    bw.set_env("SHELL", "/bin/sh");
    bw.set_env_if_unset("PS1", env::PS1);
    bw.set_env("FONTCONFIG_FILE", "/run/flatnix/fonts.conf");
    // The caller's variables, then its unsets; the fixed variables below
    // (and the socket logic) win over both.
    for (k, v) in &s.env {
        bw.set_env(k, v);
    }
    for k in &s.unset_env {
        bw.unset_env(k);
    }
    for k in [
        "DBUS_SESSION_BUS_ADDRESS",
        "DBUS_SYSTEM_BUS_ADDRESS",
        "AT_SPI_BUS_ADDRESS",
    ] {
        bw.unset_env(k);
    }
    bw.set_env("FLATPAK_ID", &app_id);
    bw.set_env("XDG_RUNTIME_DIR", &run_dir);
    bw.set_env("container", "flatpak");

    // ---- A: store closure, host closures, FHS shims ----
    bw.add(&["--clearenv"]);
    let hc = HostClosures::new(
        profile,
        dry,
        &h.home,
        &format!("{}/.flatnix/cache/v{}", h.real_rt, host::CACHE_FORMAT),
    );
    let mut binds: BTreeSet<String> = closure.clone();
    let mut gpu: Vec<(String, String)> = Vec::new();
    let want_alsa = sockets & SOCKET_PULSEAUDIO != 0;
    let want_gpu = devices & (DEVICE_DRI | DEVICE_ALL) != 0;
    for (host_path, is_gpu) in [
        ("/run/opengl-driver", true),
        ("/run/opengl-driver-32", true),
        ("/etc/fonts", false),
        ("/etc/asound.conf", false),
    ] {
        if (is_gpu && !want_gpu) || (host_path == "/etc/asound.conf" && !want_alsa) {
            continue;
        }
        if let Some(root) = HostClosures::root_of(host_path) {
            binds.extend(hc.closure_of(&root));
            if is_gpu {
                gpu.push((host_path.to_string(), util::realpath(host_path).unwrap_or(root)));
            }
        }
    }
    let alsa = if want_alsa { alsa_entries() } else { Vec::new() };
    for (_, real) in &alsa {
        if let Some(root) = util::store_root(real) {
            binds.extend(hc.closure_of(&root));
        }
    }
    let host_fonts = host_fonts(&h, &hc, &mut binds);
    binds.extend(locale_roots);
    for p in &binds {
        add_store_bind(&mut bw, p, &binds);
    }
    add_font_links(&mut bw, &host_fonts.links, &binds);
    let fhs_mode = profile.fhs.rootfs.is_some();
    add_root(&mut bw, &profile.fhs, &closure, s.caller_proc_root)?;

    // ---- B: base ----
    match s.pid_mode {
        PidMode::New => bw.add(&["--unshare-user", "--disable-userns"]),
        // joining the caller's user namespace, which already has nested
        // user namespaces disabled
        PidMode::Expose | PidMode::Share => bw.add(&["--assert-userns-disabled"]),
    }
    bw.add(&["--proc", "/proc"]);
    if s.pid_mode != PidMode::Share {
        bw.add(&["--unshare-pid"]);
    }
    bw.add(&["--die-with-parent"]);
    bw.add(&["--dir", "/tmp", "--dir", "/var/tmp", "--dir", "/run/host"]);
    bw.add(&["--perms", "0700", "--dir", &run_dir]);
    bw.add(&["--symlink", "../run", "/var/run"]);
    bw.add(&["--ro-bind-try", "/proc/self/ns/user", "/run/.userns"]);
    bw.add(&["--symlink", "/etc/timezone", "/var/db/zoneinfo"]);
    for d in SYSFS_DIRS {
        if util::access_rx(d) {
            bw.add(&["--ro-bind", d, d]);
        }
    }
    let passwd = format!(
        "{}:x:{}:{}:{}:{}:{}\nnfsnobody:x:65534:65534:Unmapped user:/:/sbin/nologin\n",
        h.user, h.uid, h.gid, h.real_name, h.home, DEFAULT_SHELL
    );
    let mut group = String::new();
    if let Some(gn) = group_name(h.gid) {
        group.push_str(&format!("{}:x:{}:{}\n", gn, h.gid, h.user));
    }
    group.push_str("nfsnobody:x:65534:\n");
    bw.add_data("passwd", passwd.as_bytes(), "/etc/passwd");
    bw.add_data("group", group.as_bytes(), "/etc/group");
    bw.add_data("pkcs11-conf", PKCS11_CONF.as_bytes(), "/etc/pkcs11/pkcs11.conf");
    add_machine_id(&mut bw);
    bw.add_data("nsswitch", NSSWITCH.as_bytes(), "/etc/nsswitch.conf");
    if let Some(r) = util::realpath("/etc/fonts").filter(|r| util::is_dir(r)) {
        bw.add(&["--ro-bind", &r, "/etc/fonts"]);
    }
    for f in CA_BUNDLES {
        if let Some(r) = util::realpath(f) {
            bw.add(&["--ro-bind", &r, f]);
        }
    }
    if let Some(r) = util::realpath("/etc/asound.conf").filter(|_| want_alsa) {
        bw.add(&["--ro-bind", &r, "/etc/asound.conf"]);
    }
    for (dest, real) in &alsa {
        bw.add(&["--ro-bind", real, dest]);
    }
    bw.add(&["--symlink", "../run/host/os-release", "/etc/os-release"]);
    let tz = host_timezone();
    if let Some(tzdir) = host_tzdir() {
        add_tz(&mut bw, fhs_mode, &tzdir, &tz);
    }
    bw.add_data("timezone", format!("{}\n", tz).as_bytes(), "/etc/timezone");
    seccomp.add_to(&mut bw);
    if shares & SHARED_NETWORK != 0 {
        for f in ["/etc/host.conf", "/etc/hosts", "/etc/gai.conf"] {
            if let Some(r) = util::realpath(f) {
                bw.add(&["--ro-bind", &r, f]);
            }
        }
    }

    // ---- D: instance ----
    let inst = if dry { None } else { Some(instance::allocate(&base)?) };
    let instance_id = inst
        .as_ref()
        .map(|i| i.id.clone())
        .unwrap_or_else(|| "{instance-id}".into());
    let instance_dir = format!("{}/{}", base, instance_id);
    let sandbox_inst = format!("/run/flatpak/.flatpak/{}", instance_id);
    bw.add(&[
        "--ro-bind",
        &instance_dir,
        &sandbox_inst,
        "--lock-file",
        &format!("{}/.ref", sandbox_inst),
    ]);
    bw.add_runtime_dir_member(".flatpak");
    let resolv_monitor = if shares & SHARED_NETWORK != 0 {
        super::add_resolv_conf(&mut bw, &instance_dir)
    } else {
        None
    };

    // [Context] of the sub-sandbox: exactly the grants.
    let mut ctx = Context::new();
    for (mask, all, perms) in [
        (shares, SHARES, &mut ctx.shares),
        (sockets, SOCKETS, &mut ctx.sockets),
        (devices, DEVICES, &mut ctx.devices),
        (features, FEATURES, &mut ctx.features),
    ] {
        for (i, n) in all.iter().enumerate() {
            if mask & (1 << i) != 0 {
                perms.set_allowed(n);
            }
        }
    }
    let mut kf = KeyFile::new();
    kf.set_string("Application", "name", &app_id);
    kf.set_string("Application", "runtime", &profile.flatpak_info.runtime);
    kf.set_string("Instance", "instance-id", &instance_id);
    kf.set_string("Instance", "branch", &profile.flatpak_info.branch);
    kf.set_string("Instance", "arch", &profile.flatpak_info.arch);
    kf.set_string("Instance", "flatpak-version", &profile.flatpak_info.flatpak_version);
    kf.set_boolean("Instance", "sandbox", true);
    kf.set_boolean("Instance", "no-a11y-bus", true);
    kf.set_string("Instance", "flatnix-version", crate::VERSION);
    ctx.save_metadata(true, &mut kf);
    let info_data = kf.to_data();
    let info_path = format!("{}/info", instance_dir);

    let mut owned_inst_lock = None;
    let (info_fd1, info_fd2, bwrapinfo_fd) = if let Some(i) = inst {
        let tmp = format!("{}/.info.tmp", instance_dir);
        std::fs::write(&tmp, &info_data).map_err(|e| Error::setup(format!("{}: {}", tmp, e)))?;
        std::fs::rename(&tmp, &info_path).map_err(|e| Error::setup(format!("{}: {}", info_path, e)))?;
        let o = |p: &str, fl: i32| {
            util::open_fd(p, fl, 0o644).map_err(|e| Error::setup(format!("Failed to open {}: {}", p, e)))
        };
        let f1 = o(&info_path, libc::O_RDONLY | libc::O_CLOEXEC)?;
        let f2 = o(&info_path, libc::O_RDONLY | libc::O_CLOEXEC)?;
        let bi = o(
            &format!("{}/bwrapinfo.json", instance_dir),
            libc::O_RDWR | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC,
        )?;
        // run-environ: our (host-side) environment, i.e. the caller's
        // run-environ, with this instance's id.
        let mut environ = Vec::new();
        for (k, v) in std::env::vars_os() {
            use std::os::unix::ffi::OsStrExt;
            if k == "FLATNIX_INSTANCE_ID" {
                continue;
            }
            environ.extend_from_slice(k.as_bytes());
            environ.push(b'=');
            environ.extend_from_slice(v.as_bytes());
            environ.push(0);
        }
        environ.extend_from_slice(format!("FLATNIX_INSTANCE_ID={}", instance_id).as_bytes());
        environ.push(0);
        let re = format!("{}/run-environ", i.private_dir);
        let fd = util::open_fd(
            &re,
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC,
            0o400,
        )
        .map_err(|e| Error::setup(format!("{}: {}", re, e)))?;
        util::write_all(fd.as_raw_fd(), &environ).map_err(|e| Error::setup(format!("{}: {}", re, e)))?;
        owned_inst_lock = Some(i.lock);
        (FdSource::Owned(f1), FdSource::Owned(f2), FdSource::Owned(bi))
    } else {
        (FdSource::Dry, FdSource::Dry, FdSource::Dry)
    };
    bw.add(&["--perms", "0600"]);
    bw.add_fd_arg("--file", "flatpak-info-file", info_fd1, Some("/.flatpak-info"));
    bw.add_fd_arg("--ro-bind-data", "flatpak-info-data", info_fd2, Some("/.flatpak-info"));
    bw.add_data("container-manager", b"flatpak\n", "/run/host/container-manager");
    bw.add_fd_arg("--info-fd", "info", bwrapinfo_fd, None);

    // ---- E: a fresh, private runtime dir ----
    bw.add(&["--perms", "0700", "--tmpfs", &run_dir]);

    // ---- H: shares, devices ----
    if shares & SHARED_IPC == 0 {
        bw.add(&["--unshare-ipc"]);
    }
    if shares & SHARED_NETWORK == 0 {
        bw.add(&["--unshare-net"]);
    }
    // per-app-dev-shm is not among the features (spawn::policy::SUB_FEATURES)
    add_devices(&mut bw, devices, None)?;

    // ---- filesystem: nothing of the user's ----
    // no Exports::also_writable as in a launch: no link of a grant is followed here
    let home_real = util::realpath(&h.home).unwrap_or_else(|| h.home.clone());
    bw.add(&["--tmpfs", &home_real]);
    if home_real != h.home {
        // e.g. /home -> /var/home: the configured path must exist as well
        bw.add(&["--symlink", &home_real, &h.home]);
    }
    bw.add(&["--tmpfs", "/tmp", "--tmpfs", "/var/tmp"]);
    // exposes, after the tmpfs they may land on
    let mut exports: Vec<Export> = Vec::new();
    for (i, e) in s.exposes.into_iter().enumerate() {
        let opt = if e.writable { "--bind-fd" } else { "--ro-bind-fd" };
        exports.push(Export {
            path: e.dest.clone(),
            mode: if e.writable { record::MODE_RW } else { record::MODE_RO }.into(),
        });
        let src = if dry { FdSource::Dry } else { FdSource::Owned(e.fd) };
        bw.add_fd_arg(opt, &format!("expose:{}", i), src, Some(&e.dest));
    }

    // ---- sockets ----
    // [+] `userns = false`: a sub-sandbox never has user namespaces of its
    // own (`--disable-userns` or `--assert-userns-disabled` under "B: base"
    // above, a filter without them from spawn::policy::sub_seccomp),
    // so it cannot chroot and fake the /.flatpak-info a compositor may read.
    // The app's own launch already reported that risk for the app.
    let wayland_socket = wayland::add_wayland_args(
        &mut bw,
        &h.real_rt,
        &app_id,
        &instance_id,
        sockets & SOCKET_WAYLAND != 0,
        false,
        &profile.options.wayland_security_context,
        false,
        &mut None,
    )
    .map_err(Error::setup)?;
    let hd = sockets::HostDirs {
        home: &h.home,
        config_home: &h.config_home,
        runtime_dir: &h.real_rt,
        uid: h.uid,
    };
    sockets::add_socket_args_environment(
        &mut bw,
        shares,
        sockets & SUB_SOCKET_MASK,
        &hd,
        None,
        devices,
        profile.options.audio.as_deref() == Some(crate::profile::AUDIO_PLAYBACK_ONLY),
    );
    // [+] as in a normal launch (architecture.md 6.6 step 6): the host's
    // value may describe displays this sub-sandbox does not get; a value the
    // caller passes explicitly wins, as the app's own does in a launch
    let explicit = env::caller_names(&s.env, &s.unset_env, "XDG_SESSION_TYPE");
    env::match_session_type(&mut bw.env, wayland_socket, explicit);

    // ---- systemd scope: always one per sub-instance ----
    // [+] with the caller's limits (each sub-sandbox has its own scope)
    if !dry && profile.options.systemd_scope {
        portal::enter_scope(h.uid, &app_id, &instance_id, profile.options.limits.as_ref(), false)?;
    }

    // ---- pid namespace ----
    let pid1 = add_pidns_args(&mut bw, s.pid_mode, s.caller_proc_root, s.caller_pid)?;

    if !dry && !crate::spawn::sys::pidfd_alive(s.caller_pidfd) {
        return Err(Error::usage("the caller sandbox exited"));
    }

    // ---- late sockets, fonts, GPU ----
    sockets::add_socket_args_late(&mut bw, shares, &h.real_rt);
    add_font_args(&mut bw, &h, &host_fonts);
    let mut hide = HiddenPlaces::default();
    hide.look(&h, s.dry);
    let end = bw.len();
    hide_in_mounts(&mut bw, &hide, end)?;
    for (host_path, real) in &gpu {
        bw.add(&["--symlink", real, host_path]);
    }

    // ---- runtime dir members (inside the fresh tmpfs) ----
    bw.add(&[
        "--symlink",
        "../../../.flatpak-info",
        &format!("{}/flatpak-info", run_dir),
    ]);
    for m in bw.runtime_dir_members.clone() {
        bw.add(&[
            "--symlink",
            &format!("../../flatpak/{}", m),
            &format!("{}/{}", run_dir, m),
        ]);
    }

    super::relaunch::add_app_cwd(&mut bw, s.cwd.as_deref());

    // [+] sub-sandboxes are refused with a setuid bwrap (above)
    let places = places::settle(&mut bw);
    let pending = gate::Pending::new(&mut bw, places, None)?;
    if profile.options.read_only_root {
        bw.add(&["--remount-ro", "/"]);
    }
    if let Some(cwd) = &s.cwd {
        bw.add(&["--chdir", cwd]);
    }
    let env_snapshot = bw.env.clone();
    bw.envp_to_args();

    let rec = Record {
        schema_version: record::SCHEMA_VERSION,
        instance_id: instance_id.clone(),
        app_id: app_id.clone(),
        kind: Kind::SubSandbox,
        parent: Some(s.caller_id.to_string()),
        root: s.caller_root_id.to_string(),
        profile: String::new(),
        // A sub-sandbox has no bus, so it cannot call the portal anyway.
        spawn: Access::None,
        allowed: Allowed::from_masks(shares, sockets, devices, features),
        exports,
        seccomp: seccomp_name,
        home: h.home.clone(),
    };

    let cmd = String::from_utf8_lossy(&s.command).into_owned();
    if dry {
        let mut v = vec![bwrap_path.clone()];
        v.extend(bw.render_dry());
        v.push("--".into());
        v.push(cmd);
        v.extend(s.args.iter().map(|r| String::from_utf8_lossy(r).into_owned()));
        return Ok((
            Outcome::Printed(DryRun {
                bwrap: v,
                proxy: None,
                env: env_snapshot,
                landlock: landlock_plan,
                network: None,
            }),
            None,
        ));
    }
    let landlock = match &landlock_plan {
        Some(p) => Some(landlock::Ruleset {
            fd: landlock::create_ruleset(p.scoped)
                .map_err(|e| Error::setup(format!("Landlock ruleset: {}", std::io::Error::from_raw_os_error(e))))?,
            flags: p.flags,
        }),
        None => None,
    };
    let info = bw.info()?;
    let fin = bw.finish(&bwrap_path, None)?;
    let mut argv: Vec<Vec<u8>> = fin.argv.into_iter().map(String::into_bytes).collect();
    argv.push(b"--".to_vec());
    argv.push(s.command.clone());
    argv.extend(s.args);
    super::check_arg_count(fin.n_args, &argv, Some(closure.len()), false)?;
    crate::debug(&format!(
        "exec {}",
        argv.iter()
            .map(|a| util::quote(&String::from_utf8_lossy(a)))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    Ok((
        Outcome::Exec(Box::new(Launch {
            argv,
            inherit: fin.inherit,
            noinherit: fin.noinherit,
            info,
            pid1,
            locks: owned_inst_lock.into_iter().collect(),
            monitor: resolv_monitor,
            pid_file: Some(format!("{}/pid", instance_dir)),
            notify: s.notify_fd.map(|fd| (fd, instance_id.clone())),
            cleanup: Vec::new(),
            spare_outer: true,
            stop_leftovers: false,
            landlock,
            pending,
            nix_proxy: None,
            bus_proxy: None,
            audit: None,
            watch: None,
            advice: None,
        })),
        Some(rec),
    ))
}

/// The sub-sandbox's root below the store binds. Without FHS mode the two
/// shims. [+] In FHS mode (architecture.md 6.14) the caller's programs are
/// unpatched binaries that need the root's loader and libraries
/// (/lib64/ld-linux-*.so.2, /usr/lib); without them the exec fails with
/// ENOENT. So the same root as the caller's, which has it mounted from its
/// closure, and the caller's ld.so cache, since the command does not run
/// the init script that builds one.
fn add_root(
    bw: &mut Bwrap,
    fhs: &crate::profile::Fhs,
    closure: &BTreeSet<String>,
    caller_root: &OwnedFd,
) -> Result<()> {
    if fhs.rootfs.is_none() {
        bw.add(&["--symlink", &fhs.bin_sh, "/bin/sh"]);
        bw.add(&["--symlink", &fhs.usr_bin_env, "/usr/bin/env"]);
        return Ok(());
    }
    fhs::add_root_args(bw, fhs, closure)?;
    match relaunch::caller_ld_cache(caller_root) {
        Some(data) => bw.add_data("fhs-ld-cache", &data, fhs::CACHE_FILE),
        None => crate::debug("FHS sub-sandbox: no ld.so cache in the caller"),
    }
    Ok(())
}

/// The host's zone database and the zone link; in FHS mode under /etc
/// (the root's /usr is read-only).
fn add_tz(bw: &mut Bwrap, fhs_mode: bool, tzdir: &str, tz: &str) {
    if fhs_mode {
        fhs::add_tz_args(bw, tzdir, tz);
    } else {
        bw.add(&["--ro-bind", tzdir, "/usr/share/zoneinfo"]);
        bw.add(&["--symlink", &format!("../usr/share/zoneinfo/{}", tz), "/etc/localtime"]);
        bw.add(&["--symlink", "../usr/share/zoneinfo", "/etc/zoneinfo"]);
    }
}

/// Sockets the socket helpers may set up for a sub-sandbox (Wayland is
/// handled separately).
const SUB_SOCKET_MASK: u32 = SOCKET_X11 | SOCKET_PULSEAUDIO;

/// The record's `exports` from the launch's export table. Hidden paths are
/// recorded too: an expose must not show the host's tree where the
/// caller's has a tmpfs (spawn::expose rule 6).
pub fn record_exports(exports: &[(String, i32)]) -> Vec<Export> {
    exports
        .iter()
        .filter_map(|(p, m)| {
            let mode = match *m {
                x if x == FsMode::ReadOnly as i32 => record::MODE_RO,
                x if x == FsMode::ReadWrite as i32 || x == FsMode::Create as i32 => record::MODE_RW,
                exports::FAKE_MODE_TMPFS => record::MODE_HIDDEN,
                _ => return None,
            };
            Some(Export {
                path: p.clone(),
                mode: mode.into(),
            })
        })
        .collect()
}

/// The record of a normal launch (docs/spawn.md 3.2).
pub fn app_record(
    instance_id: &str,
    app_id: &str,
    profile_path: &str,
    profile: &Profile,
    allowed: (u32, u32, u32, u32),
    exports: &[(String, i32)],
    home: &str,
) -> Record {
    let (shares, sockets, devices, features) = allowed;
    let exports = record_exports(exports);
    Record {
        schema_version: record::SCHEMA_VERSION,
        instance_id: instance_id.into(),
        app_id: app_id.into(),
        kind: Kind::App,
        parent: None,
        root: instance_id.into(),
        profile: profile_path.into(),
        spawn: Access::of_profile(profile),
        allowed: Allowed::from_masks(shares, sockets, devices, features),
        exports,
        // [+] with the flatnix-only flag of the app's filter (`userns`, `nsnomount`)
        seccomp: seccomp_filter_name_userns(features, profile.userns_seccomp_flag()),
        home: home.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EX1: &str = include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json");

    #[test]
    fn userns_apps_refuse_joined_sub_instances() {
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        let p = Profile::from_json(&v.to_string()).unwrap();
        for m in [PidMode::New, PidMode::Expose, PidMode::Share] {
            assert!(check_pid_mode(&p, m).is_ok(), "{:?}", m);
        }
        v["options"]["userNamespaces"] = serde_json::json!(true);
        let p = Profile::from_json(&v.to_string()).unwrap();
        assert!(check_pid_mode(&p, PidMode::New).is_ok());
        for m in [PidMode::Expose, PidMode::Share] {
            let e = check_pid_mode(&p, m).unwrap_err();
            assert_eq!(e.code, crate::util::EXIT_USAGE);
            assert!(e.msg.contains("allowUserNamespaces"), "{}", e.msg);
        }
    }

    #[test]
    fn app_record_names_the_userns_filter() {
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        let p = Profile::from_json(&v.to_string()).unwrap();
        let r = app_record("1", "org.gnome.TextEditor", "/p", &p, (0, 0, 0, 0), &[], "/h");
        assert_eq!(r.seccomp, "base");
        let r = app_record(
            "1",
            "org.gnome.TextEditor",
            "/p",
            &p,
            (0, 0, 0, FEATURE_DEVEL),
            &[],
            "/h",
        );
        assert_eq!(r.seccomp, "devel");
        v["options"]["userNamespaces"] = serde_json::json!(true);
        let p = Profile::from_json(&v.to_string()).unwrap();
        let r = app_record("1", "org.gnome.TextEditor", "/p", &p, (0, 0, 0, 0), &[], "/h");
        assert_eq!(r.seccomp, "nsnomount");
        let r = app_record(
            "1",
            "org.gnome.TextEditor",
            "/p",
            &p,
            (0, 0, 0, FEATURE_DEVEL),
            &[],
            "/h",
        );
        assert_eq!(r.seccomp, "devel-nsnomount");
        // a sub-sandbox filter (never userns) is still a subset of it
        assert!(crate::spawn::policy::seccomp_subset("base", &r.seccomp));
        assert!(crate::spawn::policy::seccomp_subset("devel", &r.seccomp));
    }

    /// A directory for the dry runs of `build_sandbox`, and a program in a
    /// store path (from PATH) for the profile's closure.
    fn dry_fixture(name: &str) -> Option<(std::path::PathBuf, String)> {
        let path = std::env::var("PATH").unwrap_or_default();
        let exe = std::iter::once("/bin/sh".to_string())
            .chain(
                path.split(':')
                    .flat_map(|d| ["sh", "env"].map(|n| format!("{}/{}", d, n))),
            )
            .filter_map(|f| std::fs::canonicalize(f).ok()?.to_str().map(String::from))
            .find(|f| util::store_root(f).is_some() && util::is_regular(f));
        let Some(exe) = exe else {
            crate::test_skip("no sh or env in the Nix store on PATH");
            return None;
        };
        let base = std::env::temp_dir().join(format!("flatnix-sub-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["filters/stacked", "home", "rt"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        // one sock_filter each: open_seccomp_filter checks the size only
        std::fs::write(base.join("filters/base.bpf"), [0u8; 8]).unwrap();
        std::fs::write(base.join("filters/stacked/no-io-uring.bpf"), [0u8; 8]).unwrap();
        std::fs::write(base.join("closure"), format!("{}\n", util::store_root(&exe).unwrap())).unwrap();
        Some((base, exe))
    }

    /// The bwrap arguments of a sub-sandbox of an app with
    /// `options.ioUring = io_uring`.
    fn dry_args(base: &std::path::Path, exe: &str, io_uring: &str) -> Result<Vec<String>> {
        dry_args_at(base, exe, io_uring, None)
    }

    fn dry_args_at(base: &std::path::Path, exe: &str, io_uring: &str, cwd: Option<String>) -> Result<Vec<String>> {
        build(base, exe, io_uring, cwd, 0, None).map(printed)
    }

    fn printed(o: Outcome) -> Vec<String> {
        match o {
            Outcome::Printed(d) => d.bwrap,
            Outcome::Exec(_) => panic!("a dry run started a sandbox"),
        }
    }

    /// The same, or with `exposes` the launch itself.
    fn build(
        base: &std::path::Path,
        exe: &str,
        io_uring: &str,
        cwd: Option<String>,
        devices: u32,
        exposes: Option<Vec<Exposed>>,
    ) -> Result<Outcome> {
        let b = |rel: &str| base.join(rel).to_str().unwrap().to_string();
        let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
        v["options"]["ioUring"] = serde_json::json!(io_uring);
        v["storeClosure"] = serde_json::json!(b("closure"));
        v["hostClosures"] = serde_json::json!({ "index": [], "fallback": "none" });
        v["tools"]["bwrap"] = serde_json::json!(exe);
        v["fhs"]["binSh"] = serde_json::json!(exe);
        v["fhs"]["usrBinEnv"] = serde_json::json!(exe);
        let mut p = Profile::from_json(&v.to_string()).unwrap();
        // a store path in the profile; a test directory here
        p.seccomp.filters_dir = b("filters");
        let root = dir_fd(base);
        let pidfd = crate::spawn::sys::pidfd_open(std::process::id() as libc::pid_t).unwrap();
        // SAFETY: trivial syscalls.
        let (uid, gid, pid) = unsafe { (libc::getuid(), libc::getgid(), libc::getpid()) };
        let h = Host {
            uid,
            gid,
            user: "user".into(),
            real_name: String::new(),
            home: b("home"),
            pw_home: b("home"),
            runtime_dir: b("rt"),
            real_rt: b("rt"),
            config_home: b("home/.config"),
            cache_home: b("home/.cache"),
            data_home: b("home/.local/share"),
        };
        let s = SubSandbox {
            dry: exposes.is_none(),
            profile: &p,
            caller_id: "1",
            caller_root_id: "1",
            caller_proc_root: &root,
            caller_pid: pid,
            caller_pidfd: &pidfd,
            grants: Grants {
                devices,
                ..Grants::default()
            },
            clear_env: true,
            env: Vec::new(),
            unset_env: Vec::new(),
            exposes: exposes.unwrap_or_default(),
            pid_mode: PidMode::New,
            cwd,
            command: b"/bin/sh".to_vec(),
            args: Vec::new(),
            notify_fd: None,
        };
        build_sandbox(s, h).map(|(o, _)| o)
    }

    /// Set for `another_host_helper`: the fixture, the program, the devices and
    /// whether the instances of the app share a /dev/shm.
    const HOST_ENV: &str = "FLATNIX_TEST_SUB_HOST";

    /// Not a test on its own: `args_on` runs it with `host` as the root.
    #[test]
    #[ignore]
    fn another_host_helper() {
        let Ok(v) = std::env::var(HOST_ENV) else {
            // skip-ok: a helper process, run only by the test that spawns it
            return;
        };
        let (base, exe, devices, shared): (String, String, u32, bool) = serde_json::from_str(&v).unwrap();
        let a = if shared {
            // only a launch has that
            let mut bw = Bwrap::new(true);
            add_machine_id(&mut bw);
            add_devices(&mut bw, devices, Some(&|| Ok("/shared".into()))).unwrap();
            bw.render_dry()
        } else {
            let o = build(base.as_ref(), &exe, "allow", None, devices, None);
            printed(o.map_err(|e| e.msg).unwrap())
        };
        let said = (a, crate::TEST_WARNINGS.take());
        println!("\n{}{}", HOST_ENV, serde_json::to_string(&said).unwrap());
    }

    /// What a sub-sandbox with `devices` gets of the machine ID, /dev and
    /// /run/shm on a host with the root directory `<base>/host`. With `shared`
    /// what a launch with per-app-dev-shm gets. Then the warnings about
    /// /dev/shm. That host has the store, /proc and this test's files too. An
    /// error where a process cannot have a root directory of its own.
    fn args_on(base: &std::path::Path, exe: &str, devices: u32, shared: bool) -> std::io::Result<Vec<String>> {
        use std::os::unix::process::CommandExt;
        use std::path::Path;
        let host = base.join("host");
        let program = std::env::current_exe()?;
        let mut binds = Vec::new();
        for dir in [
            Path::new("/nix/store"),
            Path::new("/proc"),
            program.parent().unwrap(),
            base,
        ] {
            let at = host.join(dir.strip_prefix("/").unwrap());
            std::fs::create_dir_all(&at)?;
            binds.push([dir, &at].map(|p| util::cstr(p.to_str().unwrap()).unwrap()));
        }
        let root = util::cstr(host.to_str().unwrap()).unwrap();
        let mut c = std::process::Command::new(&program);
        c.args(["--exact", "run::sub::tests::another_host_helper", "--ignored"])
            .args(["--nocapture", "--test-threads=1"])
            .env(HOST_ENV, serde_json::json!([base, exe, devices, shared]).to_string());
        let enter = move || {
            let done = |r: libc::c_int| match r {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            };
            let none = std::ptr::null();
            // SAFETY: only syscalls, on strings made before the fork.
            unsafe {
                done(libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNS))?;
                for [dir, at] in &binds {
                    let flags = libc::MS_BIND | libc::MS_REC;
                    done(libc::mount(dir.as_ptr(), at.as_ptr(), none, flags, none.cast()))?;
                }
                done(libc::chroot(root.as_ptr()))?;
                done(libc::chdir(c"/".as_ptr()))
            }
        };
        // SAFETY: `enter` allocates nothing and takes no lock.
        let o = unsafe { c.pre_exec(enter) }.output()?;
        let out = String::from_utf8_lossy(&o.stdout);
        let args = out.lines().find_map(|l| l.strip_prefix(HOST_ENV));
        let args = args.unwrap_or_else(|| panic!("{}{}", out, String::from_utf8_lossy(&o.stderr)));
        let (args, warnings): (Vec<String>, Vec<String>) = serde_json::from_str(args).unwrap();
        // an option with its values each
        let mut each: Vec<String> = Vec::new();
        for a in args {
            match each.last_mut().filter(|_| !a.starts_with("--")) {
                Some(option) => *option += &format!(" {}", a),
                None => each.push(a),
            }
        }
        each.retain(|a| {
            let at = a.rsplit(' ').next().unwrap();
            at == "/etc/machine-id" || ["/dev", "/run/shm"].iter().any(|d| util::has_path_prefix(at, d))
        });
        each.extend(warnings.into_iter().filter(|w| w.contains("/dev/shm")));
        Ok(each)
    }

    /// A sub-sandbox gets the machine ID and the devices as a launch does,
    /// however the host has them. The machine ID may only be D-Bus's own.
    /// /dev/ntsync needs no permission. /dev/shm may be a link to /run/shm, on
    /// which bwrap cannot mount. /run/shm is a mount then: a directory of the
    /// root would be read-only (readOnlyRoot). Of another link the app gets only
    /// the link with devices=all, and only that is worth a warning.
    #[test]
    fn a_sub_sandbox_follows_the_host_as_a_launch_does() {
        let Some((base, exe)) = dry_fixture("host") else {
            return;
        };
        let host = |rel: &str| base.join("host").join(rel);
        for d in ["dev/shm", "etc", "var/lib/dbus"] {
            std::fs::create_dir_all(host(d)).unwrap();
        }
        if let Err(e) = args_on(&base, &exe, 0, false) {
            crate::test_skip(&format!("no root directory of its own for a process: {}", e));
            let _ = std::fs::remove_dir_all(&base);
            return;
        }
        let mut wrong = Vec::new();
        let mut check = |what: &str, id: &[&str], cases: [(u32, bool, &[&str]); 5]| {
            for (devices, shared, want) in cases {
                let got = args_on(&base, &exe, devices, shared).unwrap();
                let want = [id, want].concat();
                if got != want {
                    wrong.push(format!(
                        "{}, devices {:#x}, shared {}: {:?}, not {:?}",
                        what, devices, shared, got, want
                    ));
                }
            }
        };
        let own = "--dev /dev";
        let ntsync = "--dev-bind-try /dev/ntsync /dev/ntsync";
        let all = "--dev-bind /dev /dev";
        check(
            "no machine ID",
            &[],
            [
                (0, false, &[own, ntsync]),
                (DEVICE_SHM, false, &[own, ntsync, "--bind /dev/shm /dev/shm"]),
                (DEVICE_ALL, false, &[all, "--tmpfs /dev/shm"]),
                (DEVICE_ALL, true, &[all, "--bind /shared /dev/shm"]),
                (DEVICE_ALL | DEVICE_SHM, false, &[all]),
            ],
        );
        std::fs::remove_dir(host("dev/shm")).unwrap();
        std::fs::create_dir_all(host("run/shm")).unwrap();
        std::os::unix::fs::symlink("/run/shm", host("dev/shm")).unwrap();
        for (file, what) in [
            ("/var/lib/dbus/machine-id", "/dev/shm is a link, D-Bus's machine ID"),
            ("/etc/machine-id", "/dev/shm is a link, both machine IDs"),
        ] {
            std::fs::write(host(&file[1..]), "").unwrap();
            check(
                what,
                &[&format!("--ro-bind {} /etc/machine-id", file)],
                [
                    (0, false, &[own, ntsync]),
                    (DEVICE_SHM, false, &[own, ntsync, "--bind /run/shm /dev/shm"]),
                    (DEVICE_ALL, false, &[all, "--tmpfs /run/shm"]),
                    (DEVICE_ALL, true, &[all, "--bind /shared /run/shm"]),
                    (DEVICE_ALL | DEVICE_SHM, false, &[all, "--bind /run/shm /run/shm"]),
                ],
            );
        }
        std::fs::remove_file(host("dev/shm")).unwrap();
        std::fs::create_dir_all(host("srv/shm")).unwrap();
        std::os::unix::fs::symlink("/srv/shm", host("dev/shm")).unwrap();
        let warning = &shm_link_warning(Some("/srv/shm".into())).unwrap();
        check(
            "/dev/shm is another link",
            &["--ro-bind /etc/machine-id /etc/machine-id"],
            [
                (0, false, &[own, ntsync]),
                (DEVICE_SHM, false, &[own, ntsync, "--bind /srv/shm /dev/shm"]),
                (DEVICE_ALL, false, &[all, warning]),
                (DEVICE_ALL, true, &[all, warning]),
                (DEVICE_ALL | DEVICE_SHM, false, &[all, warning]),
            ],
        );
        assert!(wrong.is_empty(), "{:#?}", wrong);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The caller can write to what it exposes. So bwrap waits until the
    /// launcher has checked an expose inside another one (places.rs). One that
    /// a later one covers does not get a mount at all.
    #[test]
    fn an_expose_inside_another_one_is_checked() {
        let Some((base, exe)) = dry_fixture("exposes") else {
            return;
        };
        std::fs::create_dir_all(base.join("home/docs/in")).unwrap();
        crate::spawn::identity::tests_support::chmod(&base.join("rt"), 0o700);
        let (outer, inner) = ("home/docs", "home/docs/in");
        for (dirs, mounted, waits) in [
            (&[outer][..], &[outer][..], false),
            (&[outer, inner], &[outer, inner], true),
            (&[outer, inner, inner], &[outer, inner], true),
            (&[outer, inner, outer], &[outer], false),
            (&[inner, outer], &[outer], false),
        ] {
            let at = |d: &&str| base.join(d).to_str().unwrap().to_string();
            let exposes = dirs.iter().map(|d| Exposed {
                fd: dir_fd(&base.join(d)),
                dest: at(d),
                writable: true,
            });
            let l = match build(&base, &exe, "allow", None, 0, Some(exposes.collect())).map_err(|e| e.msg) {
                Ok(Outcome::Exec(l)) => l,
                Ok(_) => panic!("a dry run"),
                Err(e) => panic!("{}", e),
            };
            assert_eq!(l.pending.is_some(), waits, "{:?}", dirs);
            let args = std::fs::read(format!("/proc/self/fd/{}", String::from_utf8_lossy(&l.argv[2]))).unwrap();
            let args: Vec<&[u8]> = args.split(|b| *b == 0).collect();
            let binds = args.windows(3).filter(|w| w[0] == b"--bind-fd").map(|w| w[2]);
            let mounted: Vec<String> = mounted.iter().map(at).collect();
            assert_eq!(
                binds.collect::<Vec<_>>(),
                mounted.iter().map(|d| d.as_bytes()).collect::<Vec<_>>()
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Every Flatpak sandbox has `/app`, so a caller may ask for it as the
    /// working directory without looking (Chromium's own Flatpak sandbox
    /// code does). flatnix apps have none: the sub-sandbox gets an empty one.
    #[test]
    fn a_working_directory_of_app_exists() {
        let Some((base, exe)) = dry_fixture("app-cwd") else {
            return;
        };
        let args = |cwd: Option<&str>| {
            dry_args_at(&base, &exe, "allow", cwd.map(Into::into))
                .map_err(|e| e.msg)
                .unwrap()
        };
        let at = |a: &[String], want: [&str; 2]| a.windows(2).position(|w| w == want);
        let a = args(Some("/app"));
        let dir = at(&a, ["--dir", "/app"]);
        assert!(dir.is_some() && dir < at(&a, ["--remount-ro", "/"]), "{:?}", a);
        assert!(dir < at(&a, ["--chdir", "/app"]), "{:?}", a);
        for other in [None, Some("/"), Some("/app/x")] {
            assert_eq!(at(&args(other), ["--dir", "/app"]), None, "{:?}", other);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A sub-sandbox gets the user's fonts too, without what a link to a
    /// hidden directory leads to there.
    #[test]
    fn sub_sandboxes_hide_a_link_into_the_fonts() {
        let Some((base, exe)) = dry_fixture("fonts") else {
            return;
        };
        let share = base.join("home/.local/share");
        std::fs::create_dir_all(share.join("fonts/d")).unwrap();
        std::os::unix::fs::symlink("fonts/d", share.join("flatpak")).unwrap();
        let a = dry_args(&base, &exe, "allow").map_err(|e| e.msg).unwrap();
        let at = |want: [&str; 2]| a.windows(2).position(|w| w == want);
        let fonts = a.iter().position(|x| x == "/run/host/user-fonts").unwrap();
        assert!(at(["--tmpfs", "/run/host/user-fonts/d"]) > Some(fonts), "{:?}", a);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A sub-sandbox is built from its caller's profile, so a caller with
    /// `options.ioUring = "deny"` gives it the stacked io_uring filter on
    /// top of its own Flatpak filter: both through `--add-seccomp-fd`, and
    /// no `--seccomp` (docs/security-tradeoffs.md 1.5). A missing stacked
    /// filter stops it; the default keeps Flatpak's filter alone. Checked
    /// on the argv of a dry `build_sandbox`.
    #[test]
    fn sub_sandboxes_inherit_io_uring_deny() {
        let Some((base, exe)) = dry_fixture("io-uring") else {
            return;
        };
        let b = |rel: &str| base.join(rel).to_str().unwrap().to_string();
        let build = |io_uring: &str| {
            dry_args(&base, &exe, io_uring).map(|a| {
                a.windows(2)
                    .filter(|w| w[0] == "--seccomp" || w[0] == "--add-seccomp-fd")
                    .map(|w| format!("{} {}", w[0], w[1]))
                    .collect::<Vec<_>>()
            })
        };
        let flatpak = vec!["--seccomp {fd:seccomp}".to_string()];
        let stacked = vec![
            "--add-seccomp-fd {fd:seccomp}".to_string(),
            "--add-seccomp-fd {fd:seccomp-no-io-uring}".to_string(),
        ];
        assert_eq!(build("allow").map_err(|e| e.msg).unwrap(), flatpak);
        assert_eq!(build("deny").map_err(|e| e.msg).unwrap(), stacked);
        // without the stacked filter: deny is refused, allow still starts
        std::fs::remove_file(b("filters/stacked/no-io-uring.bpf")).unwrap();
        let e = build("deny").unwrap_err();
        assert_eq!(e.code, crate::util::EXIT_SETUP);
        assert!(
            e.msg
                .contains(&format!("seccomp filter {}", b("filters/stacked/no-io-uring.bpf"))),
            "{}",
            e.msg
        );
        assert_eq!(build("allow").map_err(|e| e.msg).unwrap(), flatpak);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// [+] options.network: a caller with a private network namespace
    /// gets sub-sandboxes without the network, even when the grants have
    /// it (a sub-sandbox cannot join the caller's namespace, and the
    /// host's would undo the option). Without the option the grant stands.
    #[test]
    fn sub_sandboxes_of_a_private_network_caller_get_no_network() {
        let path = std::env::var("PATH").unwrap_or_default();
        let exe = std::iter::once("/bin/sh".to_string())
            .chain(
                path.split(':')
                    .flat_map(|d| ["sh", "env"].map(|n| format!("{}/{}", d, n))),
            )
            .filter_map(|f| std::fs::canonicalize(f).ok()?.to_str().map(String::from))
            .find(|f| util::store_root(f).is_some() && util::is_regular(f));
        let Some(exe) = exe else {
            crate::test_skip("no sh or env in the Nix store on PATH");
            return;
        };
        let base = std::env::temp_dir().join(format!("flatnix-sub-network-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for d in ["filters", "home", "rt"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let base = base.canonicalize().unwrap();
        let b = |rel: &str| base.join(rel).to_str().unwrap().to_string();
        std::fs::write(b("filters/base.bpf"), [0u8; 8]).unwrap();
        std::fs::write(b("closure"), format!("{}\n", util::store_root(&exe).unwrap())).unwrap();
        let profile = |network: Option<&str>| {
            let mut v: serde_json::Value = serde_json::from_str(EX1).unwrap();
            v["permissions"]["context"]["shared"] = serde_json::json!(["network"]);
            v["storeClosure"] = serde_json::json!(b("closure"));
            v["hostClosures"] = serde_json::json!({ "index": [], "fallback": "none" });
            v["tools"]["bwrap"] = serde_json::json!(exe);
            v["fhs"]["binSh"] = serde_json::json!(exe);
            v["fhs"]["usrBinEnv"] = serde_json::json!(exe);
            if let Some(n) = network {
                v["options"]["network"] = serde_json::json!(n);
                v["tools"]["pasta"] = serde_json::json!(exe);
            }
            let mut p = Profile::from_json(&v.to_string()).unwrap();
            p.seccomp.filters_dir = b("filters");
            p
        };
        let root = dir_fd(&base);
        let pidfd = dir_fd(&base);
        // SAFETY: trivial syscalls.
        let (uid, gid, pid) = unsafe { (libc::getuid(), libc::getgid(), libc::getpid()) };
        let build = |p: &Profile| {
            let h = Host {
                uid,
                gid,
                user: "user".into(),
                real_name: String::new(),
                home: b("home"),
                pw_home: b("home"),
                runtime_dir: b("rt"),
                real_rt: b("rt"),
                config_home: b("home/.config"),
                cache_home: b("home/.cache"),
                data_home: b("home/.local/share"),
            };
            let s = SubSandbox {
                dry: true,
                profile: p,
                caller_id: "1",
                caller_root_id: "1",
                caller_proc_root: &root,
                caller_pid: pid,
                caller_pidfd: &pidfd,
                grants: Grants {
                    shares: SHARED_NETWORK,
                    ..Grants::default()
                },
                clear_env: true,
                env: Vec::new(),
                unset_env: Vec::new(),
                exposes: Vec::new(),
                pid_mode: PidMode::New,
                cwd: None,
                command: b"/bin/sh".to_vec(),
                args: Vec::new(),
                notify_fd: None,
            };
            match build_sandbox(s, h).map_err(|e| e.msg).unwrap() {
                (Outcome::Printed(d), _) => d.bwrap,
                (Outcome::Exec(_), _) => panic!("a dry run started a sandbox"),
            }
        };
        let unshared = |a: &[String]| a.iter().any(|x| x == "--unshare-net");
        // with the network it follows /etc/resolv.conf as a launch does
        let link = ["--symlink", "/run/host/monitor/resolv.conf", "/etc/resolv.conf"];
        let followed = |a: &[String]| a.windows(3).any(|w| w == link);
        let a = build(&profile(None));
        assert!(!unshared(&a), "the grant stands without the option");
        assert!(followed(&a), "{:?}", a);
        for mode in crate::profile::NETWORK_MODES {
            let a = build(&profile(Some(mode)));
            assert!(unshared(&a) && !followed(&a), "{}: {:?}", mode, a);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    fn dir_fd(p: &std::path::Path) -> OwnedFd {
        util::open_fd(
            p.to_str().unwrap(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap()
    }

    #[test]
    fn root_of_an_fhs_caller() {
        let base = std::env::temp_dir().join(format!("flatnix-sub-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("0000000000000000000000000000000b-x-fhsenv-rootfs");
        std::fs::create_dir_all(root.join("usr/lib64")).unwrap();
        std::fs::create_dir_all(root.join("etc")).unwrap();
        std::os::unix::fs::symlink("/usr/lib64", root.join("lib64")).unwrap();
        let r = root.to_str().unwrap().to_string();
        // the caller's root with the cache its init script built
        let caller = base.join("caller");
        std::fs::create_dir_all(caller.join("run/flatnix/fhs")).unwrap();
        let fhs = crate::profile::Fhs {
            bin_sh: "/nix/store/x-sh/bin/sh".into(),
            usr_bin_env: "/nix/store/x-env/bin/env".into(),
            rootfs: Some(r.clone()),
            init: Some(r.clone()),
            ld_so_conf: vec!["/usr/lib".into()],
            glibc_etc: vec![],
            launcher_inits: Default::default(),
            multi_arch: false,
            dropped: vec![],
        };
        let closure: BTreeSet<String> = [r.clone()].into();

        // no cache in the caller: the root without one
        let mut bw = Bwrap::new(true);
        add_root(&mut bw, &fhs, &closure, &dir_fd(&caller)).unwrap();
        let a = bw.render_dry().join(" ");
        assert!(a.contains("--symlink /usr/lib64 /lib64"), "{}", a);
        assert!(a.contains(&format!("--ro-bind {}/usr /usr", r)), "{}", a);
        assert!(!a.contains("fhs-ld-cache") && !a.contains("/bin/sh"), "{}", a);

        // the caller's cache, as data at the path the root's links name
        std::fs::write(caller.join("run/flatnix/fhs/ld.so.cache"), b"cache").unwrap();
        let mut bw = Bwrap::new(true);
        add_root(&mut bw, &fhs, &closure, &dir_fd(&caller)).unwrap();
        let a = bw.render_dry().join(" ");
        assert!(
            a.contains("--ro-bind-data {fd:fhs-ld-cache} /run/flatnix/fhs/ld.so.cache"),
            "{}",
            a
        );
        assert!(
            a.contains("--symlink /run/flatnix/fhs/ld.so.cache /etc/ld.so.cache"),
            "{}",
            a
        );

        // a link in the caller's root is not followed
        std::fs::remove_file(caller.join("run/flatnix/fhs/ld.so.cache")).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", caller.join("run/flatnix/fhs/ld.so.cache")).unwrap();
        let mut bw = Bwrap::new(true);
        add_root(&mut bw, &fhs, &closure, &dir_fd(&caller)).unwrap();
        assert!(!bw.render_dry().join(" ").contains("fhs-ld-cache"));

        // a root outside the caller's closure is refused
        let mut bw = Bwrap::new(true);
        assert!(add_root(&mut bw, &fhs, &BTreeSet::new(), &dir_fd(&caller)).is_err());

        // not FHS mode: the two shims only
        let plain = crate::profile::Fhs {
            rootfs: None,
            init: None,
            ..fhs.clone()
        };
        let mut bw = Bwrap::new(true);
        add_root(&mut bw, &plain, &closure, &dir_fd(&caller)).unwrap();
        assert_eq!(
            bw.render_dry().join(" "),
            "--symlink /nix/store/x-sh/bin/sh /bin/sh --symlink /nix/store/x-env/bin/env /usr/bin/env"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn time_zone_of_an_fhs_caller() {
        let mut bw = Bwrap::new(true);
        add_tz(&mut bw, true, "/zi", "Europe/Zurich");
        assert_eq!(
            bw.render_dry().join(" "),
            "--ro-bind /zi /etc/zoneinfo --symlink zoneinfo/Europe/Zurich /etc/localtime"
        );
        let mut bw = Bwrap::new(true);
        add_tz(&mut bw, false, "/zi", "Europe/Zurich");
        assert_eq!(
            bw.render_dry().join(" "),
            "--ro-bind /zi /usr/share/zoneinfo --symlink ../usr/share/zoneinfo/Europe/Zurich /etc/localtime \
             --symlink ../usr/share/zoneinfo /etc/zoneinfo"
        );
    }

    #[test]
    fn hidden_paths_are_recorded() {
        let e = |p: &str, m: i32| (p.to_string(), m);
        let got = record_exports(&[
            e("/home/u", exports::FAKE_MODE_DIR),
            e("/home/u/.local/share", FsMode::ReadWrite as i32),
            e("/home/u/.local/share/flatpak", exports::FAKE_MODE_TMPFS),
            e("/home/u/.var/app", exports::FAKE_MODE_TMPFS),
            e("/home/u/.var/app/a.b", FsMode::Create as i32),
            e("/home/u/ro", FsMode::ReadOnly as i32),
            e("/home/u/link", exports::FAKE_MODE_SYMLINK),
        ]);
        let modes: Vec<(&str, &str)> = got.iter().map(|x| (x.path.as_str(), x.mode.as_str())).collect();
        assert_eq!(
            modes,
            vec![
                ("/home/u/.local/share", "rw"),
                ("/home/u/.local/share/flatpak", "hidden"),
                ("/home/u/.var/app", "hidden"),
                ("/home/u/.var/app/a.b", "rw"),
                ("/home/u/ro", "ro"),
            ]
        );
    }
}
