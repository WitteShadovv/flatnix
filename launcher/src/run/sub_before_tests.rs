// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! `build_sandbox` as it was before the launch and the sub-sandbox shared
//! base.rs, with the functions of mod.rs that move there. Only for the
//! comparison in sub_tests.rs, and only until that is done.

use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, OwnedFd};

use super::super::bwrap::{Bwrap, FdSource};
use super::super::host::HostClosures;
use super::super::*;
use super::{add_pidns_args, PidMode, SubSandbox};
use crate::keyfile::KeyFile;
use crate::spawn::record::{self, Access, Allowed, Export, Kind, Record};
use crate::util::{self, Error, Result};

const NSSWITCH: &str = "passwd: files\ngroup: files\nshadow: files\nhosts: files dns\nnetworks: files\nprotocols: files\nservices: files\nethers: files\nrpc: files\n";
const PKCS11_CONF: &str =
    "# Disable user pkcs11 config, because the host modules don't work in the runtime\nuser-config: none\n";
const DEFAULT_SHELL: &str = "/bin/sh";
const SYSFS_DIRS: &[&str] = &["/sys/block", "/sys/bus", "/sys/class", "/sys/dev", "/sys/devices"];
const DRI_DEVICES: &[&str] = &[
    "/dev/dri",
    "/dev/udmabuf",
    "/dev/mali",
    "/dev/mali0",
    "/dev/umplock",
    "/dev/nvidiactl",
    "/dev/nvidia-modeset",
    "/dev/nvidia-uvm",
    "/dev/nvidia-uvm-tools",
    "/dev/kfd",
];
const CA_BUNDLES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/ssl/certs/ca-bundle.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
];

fn group_name(gid: u32) -> Option<String> {
    let mut buf = vec![0u8; 16384];
    // SAFETY: zeroed group is a valid out-parameter.
    let mut gr: libc::group = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::group = std::ptr::null_mut();
    // SAFETY: valid buffers.
    let r = unsafe { libc::getgrgid_r(gid, &mut gr, buf.as_mut_ptr() as *mut libc::c_char, buf.len(), &mut res) };
    if r != 0 || res.is_null() {
        return None;
    }
    // SAFETY: gr_name points into buf.
    Some(
        unsafe { std::ffi::CStr::from_ptr(gr.gr_name) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// `flatpak_get_timezone`.
fn host_timezone() -> String {
    if let Some(link) = util::resolve_link("/etc/localtime") {
        let canonical = util::canonicalize_filename(&link);
        let mut tzdirs: Vec<String> = Vec::new();
        if let Ok(t) = std::env::var("TZDIR") {
            tzdirs.push(t);
        }
        tzdirs.push("/usr/share/zoneinfo".into());
        tzdirs.push("/etc/zoneinfo".into());
        for tzdir in tzdirs {
            if let Some(rest) = canonical.strip_prefix(&tzdir) {
                let rest = rest.trim_start_matches('/');
                if !rest.is_empty() {
                    return rest.to_string();
                }
            }
        }
        // NixOS: /etc/localtime -> /etc/zoneinfo/Area/City (chain)
        if let Some(i) = canonical.find("/zoneinfo/") {
            return canonical[i + 10..].to_string();
        }
    }
    if let Some(s) = util::read_to_string("/etc/timezone") {
        return s.trim_end().to_string();
    }
    "UTC".into()
}

fn host_tzdir() -> Option<String> {
    let cands = [
        std::env::var("TZDIR").ok(),
        Some("/etc/zoneinfo".into()),
        Some("/usr/share/zoneinfo".into()),
    ];
    cands
        .into_iter()
        .flatten()
        .find_map(|d| util::realpath(&d).filter(|r| util::is_dir(r)))
}

/// [+] Files below /etc/alsa (depth <= 3) with their real paths.
fn alsa_entries() -> Vec<(String, String)> {
    fn rec(dir: &str, depth: u32, out: &mut Vec<(String, String)>) {
        if depth > 3 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.path().to_str().map(str::to_string))
            .collect();
        names.sort();
        for p in names {
            let Some(r) = util::realpath(&p) else { continue };
            if util::is_dir(&r) {
                rec(&p, depth + 1, out);
            } else if util::is_regular(&r) {
                out.push((p, r));
            }
        }
    }
    let mut v = Vec::new();
    if util::is_dir("/etc/alsa") {
        rec("/etc/alsa", 0, &mut v);
    }
    v
}

/// The host's machine ID, which may only be D-Bus's own. For a launch and a
/// sub-sandbox.
fn add_machine_id(bw: &mut Bwrap) {
    let files = ["/etc/machine-id", "/var/lib/dbus/machine-id"];
    if let Some(f) = files.into_iter().find(|f| util::exists(f)) {
        bw.add(&["--ro-bind", f, "/etc/machine-id"]);
    }
}

/// What to say about the host's /dev/shm if it is a `link` that add_devices does
/// not know: with `--dev-bind /dev` the app gets the link alone. Flatpak warns too.
fn shm_link_warning(link: Option<String>) -> Option<String> {
    let to = link.filter(|to| to != "/run/shm")?;
    Some(format!(
        "/dev/shm is a link to {:?} on this host, not to /run/shm. This app may get no shared memory",
        to
    ))
}

/// `/dev` with the devices of the permissions `devices`
/// (`flatpak_run_add_environment_args`), for a launch and a sub-sandbox.
/// `per_app_shm` gives the directory for /dev/shm that the instances of an app
/// share (`per-app-dev-shm`).
fn add_devices(bw: &mut Bwrap, devices: u32, per_app_shm: Option<&dyn Fn() -> Result<String>>) -> Result<()> {
    if devices & DEVICE_ALL != 0 {
        bw.add(&["--dev-bind", "/dev", "/dev"]);
        if let Some(m) = shm_link_warning(util::readlink("/dev/shm")) {
            crate::warn(&m);
        }
        if util::lstat("/dev/shm")
            .map(|s| util::is_type(&s, libc::S_IFDIR))
            .unwrap_or(false)
        {
            if devices & DEVICE_SHM != 0 {
            } else if let Some(shm) = per_app_shm {
                bw.add(&["--bind", &shm()?, "/dev/shm"]);
            } else {
                bw.add(&["--tmpfs", "/dev/shm"]);
            }
        } else if util::readlink("/dev/shm").as_deref() == Some("/run/shm") {
            if devices & DEVICE_SHM != 0 && util::is_dir("/run/shm") {
                bw.add(&["--bind", "/run/shm", "/run/shm"]);
            } else if let Some(shm) = per_app_shm {
                bw.add(&["--bind", &shm()?, "/run/shm"]);
            } else {
                // [+] Flatpak's --dir would be read-only with readOnlyRoot
                bw.add(&["--tmpfs", "/run/shm"]);
            }
        }
        return Ok(());
    }
    bw.add(&["--dev", "/dev"]);
    bw.add(&["--dev-bind-try", "/dev/ntsync", "/dev/ntsync"]);
    if devices & DEVICE_USB != 0 && util::is_dir("/dev/bus/usb") {
        bw.add(&["--dev-bind", "/dev/bus/usb", "/dev/bus/usb"]);
    }
    if devices & DEVICE_DRI != 0 {
        for d in DRI_DEVICES {
            if util::exists(d) {
                bw.add(&["--dev-bind", d, d]);
            }
        }
        for i in 0..20 {
            let d = format!("/dev/nvidia{}", i);
            if util::exists(&d) {
                bw.add(&["--dev-bind", &d, &d]);
            }
        }
    }
    if devices & DEVICE_INPUT != 0 && util::is_dir("/dev/input") {
        bw.add(&["--dev-bind", "/dev/input", "/dev/input"]);
    }
    if devices & DEVICE_KVM != 0 && util::exists("/dev/kvm") {
        bw.add(&["--dev-bind", "/dev/kvm", "/dev/kvm"]);
    }
    if devices & DEVICE_SHM != 0 {
        if let Some(r) = util::realpath("/dev/shm") {
            bw.add(&["--bind", &r, "/dev/shm"]);
        }
    } else if let Some(shm) = per_app_shm {
        bw.add(&["--bind", &shm()?, "/dev/shm"]);
    }
    Ok(())
}

pub(super) fn build_sandbox(s: SubSandbox, h: Host) -> Result<(Outcome, Option<Record>)> {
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
        add_resolv_conf(&mut bw, &instance_dir)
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

    relaunch::add_app_cwd(&mut bw, s.cwd.as_deref());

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
    check_arg_count(fin.n_args, &argv, Some(closure.len()), false)?;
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
