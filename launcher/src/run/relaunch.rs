// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
// Relaunch mode (Spawn without SANDBOX; docs/spawn.md 5.3): the caller's
// own profile launched again by flatnix-spawn, exactly as a new
// `flatnix-run --profile <P>` would (runtime overrides re-applied, own
// instance, own D-Bus proxy with the same policy, own Wayland security
// context), plus the request's modifiers:
//
//   * NO_NETWORK removes network; CLEAR_ENV, the caller's environment and
//     cwd as in sandbox mode; fixed variables win;
//   * exposes (verified by spawn::expose) at the caller's paths;
//   * pid namespace: new, a child of the caller's, or the caller's own
//     (SHARE_PIDS, pressure-vessel);
//   * `usr-fd` (pressure-vessel's runtime): mounted read-only at /usr with
//     Flatpak's usr-merge links (flatpak_run_setup_usr_links), its `etc`
//     entries linked into /etc except the names flatnix synthesizes, and
//     the caller's own root at /run/parent (Flatpak's "original runtime");
//   * `app-fd` at /app, or an empty /app (EMPTY_APP);
//   * always --die-with-parent and an own systemd scope; record kind
//     `relaunch`.
//
// A relaunch is never wider than a fresh launch of the caller's profile
// (I9): every grant comes from that profile; the request can only remove
// network, add objects the caller already sees (exposes, usr/app trees,
// checked by spawn::expose) and choose the pid namespace.

use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, OwnedFd};

use super::bwrap::{Bwrap, FdSource};
use super::fhs;
use crate::profile::Fhs;
use crate::spawn::expose::{self, Exposed};
use crate::spawn::sys;
use crate::util::{self, Error, Result};

pub use super::sub::PidMode;

/// Most `<usr>/etc` entries linked into /etc.
pub const MAX_USR_ETC: usize = 4096;
/// Largest caller ld.so.cache reused by an FHS relaunch.
pub const MAX_LD_CACHE: i64 = 16 << 20;

/// `/usr` merge links (Flatpak's flatpak_abs_usrmerged_dirs).
pub const USRMERGED: &[&str] = &["bin", "lib", "lib32", "lib64", "libx32", "sbin"];

/// `<usr>/etc` names that are always flatnix's own in a relaunch with a
/// custom /usr: the synthesized set of FHS mode minus the ld.so files,
/// which belong to the custom /usr (Flatpak uses no ld.so cache of its own
/// with a custom /usr; pressure-vessel ships one in the runtime copy).
pub fn usr_etc_reserved(name: &str) -> bool {
    name != "ld.so.cache" && name != "ld.so.conf" && fhs::RESERVED_ETC.contains(&name)
}

pub enum App {
    /// No /app (a flatnix launch has none).
    None,
    /// EMPTY_APP: an empty /app.
    Empty,
    /// `app-fd`: this tree read-only at /app.
    Tree(Exposed),
}

pub struct Relaunch<'a> {
    pub caller_id: &'a str,
    pub caller_root_id: &'a str,
    /// O_PATH dir fd of the caller's /proc/<pid>/root, and that pid.
    pub caller_proc_root: &'a OwnedFd,
    pub caller_pid: libc::pid_t,
    /// pidfd of `caller_pid` (checked again after the namespace fds).
    pub caller_pidfd: &'a OwnedFd,
    pub clear_env: bool,
    pub env: Vec<(String, String)>,
    pub unset_env: Vec<String>,
    pub no_network: bool,
    pub exposes: Vec<Exposed>,
    pub pid_mode: PidMode,
    pub cwd: Option<String>,
    pub command: Vec<u8>,
    pub args: Vec<Vec<u8>>,
    pub notify_fd: Option<OwnedFd>,
    pub usr: Option<Exposed>,
    pub app: App,
}

/// Variables a caller can never set in a relaunch: they are set by bwrap
/// arguments that the envp would otherwise override, or describe buses the
/// launcher sets up itself.
pub const FIXED_ENV: &[&str] = &[
    "XDG_RUNTIME_DIR",
    "container",
    "FLATPAK_ID",
    "FLATPAK_SANDBOX_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "DBUS_SYSTEM_BUS_ADDRESS",
    "AT_SPI_BUS_ADDRESS",
    "WAYLAND_DISPLAY",
    "WAYLAND_SOCKET",
    "DISPLAY",
    "XAUTHORITY",
    "PULSE_SERVER",
    "PULSE_CLIENTCONFIG",
];

/// The caller's variables (`--env-fd`), then its `--unset-env` names, minus
/// the fixed set, which the launcher sets after this.
pub fn apply_caller_env(bw: &mut Bwrap, env: &[(String, String)], unset: &[String]) {
    for (k, v) in env {
        bw.set_env(k, v);
    }
    for k in unset {
        bw.unset_env(k);
    }
    for k in FIXED_ENV {
        bw.unset_env(k);
    }
}

/// Section A with a custom /usr: the verified tree at /usr, the usr-merge
/// links, `<usr>/etc` entries at /etc (through a read-only bind at
/// /run/flatnix/usr-etc), the caller's own root at /run/parent and, for an
/// FHS caller, the `<glibc>/etc` links to this /etc (fhs::add_glibc_etc_args).
pub fn add_usr_args(
    bw: &mut Bwrap,
    usr: Exposed,
    parent_fhs: Option<&Fhs>,
    closure: &BTreeSet<String>,
    gpu: &[(String, String)],
) -> Result<()> {
    let dry = bw.dry;
    // links for the usr-merged directories the tree has (any type, no
    // following: flatpak_run_setup_usr_links uses glnx_chaseat NOFOLLOW)
    for name in USRMERGED {
        let present = sys::openat2(
            usr.fd.as_raw_fd(),
            name,
            libc::O_PATH | libc::O_NOFOLLOW,
            sys::RESOLVE_BENEATH_NOLINKS,
        )
        .is_ok()
            || util::lstat_at_is_symlink(usr.fd.as_raw_fd(), name);
        if present {
            bw.add(&["--symlink", &format!("usr/{}", name), &format!("/{}", name)]);
        }
    }
    let etc = sys::openat2(
        usr.fd.as_raw_fd(),
        "etc",
        libc::O_PATH | libc::O_DIRECTORY,
        sys::RESOLVE_BENEATH_NOLINKS,
    )
    .ok();
    let etc_names = match &etc {
        Some(e) => expose::list_dir(e, MAX_USR_ETC)?,
        None => Vec::new(),
    };
    bw.add_fd_arg(
        "--ro-bind-fd",
        "usr",
        if dry { FdSource::Dry } else { FdSource::Owned(usr.fd) },
        Some("/usr"),
    );
    if let Some(e) = etc {
        bw.add_fd_arg(
            "--ro-bind-fd",
            "usr-etc",
            if dry { FdSource::Dry } else { FdSource::Owned(e) },
            Some("/run/flatnix/usr-etc"),
        );
        for n in etc_names.iter().filter(|n| !usr_etc_reserved(n)) {
            bw.add(&[
                "--symlink",
                &format!("/run/flatnix/usr-etc/{}", n),
                &format!("/etc/{}", n),
            ]);
        }
    }
    add_parent_args(bw, parent_fhs, closure, gpu)?;
    // The FHS root's glibc (pressure-vessel takes it over from the graphics
    // provider, /run/parent) reads <glibc>/etc/ld.so.cache: the same links
    // to /etc as in FHS mode, so it finds the runtime's libraries through
    // the runtime's cache, never through a copy of the caller's.
    if let Some(f) = parent_fhs {
        fhs::add_glibc_etc_args(bw, f, closure)?;
    }
    Ok(())
}

/// `/run/parent` (flatpak-run.c "Put the real Flatpak runtime in
/// /run/parent"): the caller's /usr (the FHS root's for FHS apps, else an
/// empty directory), its /etc for FHS apps, the usr-merge links, and on
/// NixOS the store and the graphics drivers the caller's libraries resolve
/// to ([unverified] for pressure-vessel's graphics-driver translation).
pub fn add_parent_args(
    bw: &mut Bwrap,
    parent_fhs: Option<&Fhs>,
    closure: &BTreeSet<String>,
    gpu: &[(String, String)],
) -> Result<()> {
    match parent_fhs.and_then(|f| f.rootfs.as_deref()) {
        Some(rootfs) => {
            if !closure.contains(rootfs) {
                return Err(Error::usage(format!("fhs.rootfs {} is not in storeClosure", rootfs)));
            }
            for name in fhs::TOP_LEVEL.iter().chain(["etc"].iter()) {
                let src = format!("{}/{}", rootfs, name);
                let dest = format!("/run/parent/{}", name);
                let Some(st) = util::lstat(&src) else { continue };
                if st.st_mode & libc::S_IFMT == libc::S_IFLNK {
                    // the root's links are absolute (/usr/lib); under
                    // /run/parent they must stay inside it
                    if let Some(t) = util::readlink(&src) {
                        if let Some(rest) = t.strip_prefix("/usr/") {
                            bw.add(&["--symlink", &format!("usr/{}", rest), &dest]);
                        }
                    }
                } else if util::is_type(&st, libc::S_IFDIR) {
                    bw.add(&["--ro-bind", &src, &dest]);
                }
            }
        }
        None => bw.add(&["--dir", "/run/parent/usr"]),
    }
    bw.add(&["--symlink", "/nix", "/run/parent/nix"]);
    for (host_path, _) in gpu {
        bw.add(&["--symlink", host_path, &format!("/run/parent{}", host_path)]);
    }
    Ok(())
}

/// /app and /run/parent/app (flatnix apps have no /app of their own).
pub fn add_app_args(bw: &mut Bwrap, app: App) {
    match app {
        App::None => {}
        App::Empty => {
            bw.add(&["--dir", "/app", "--dir", "/run/parent/app"]);
        }
        App::Tree(t) => {
            let dry = bw.dry;
            bw.add_fd_arg(
                "--ro-bind-fd",
                "app",
                if dry { FdSource::Dry } else { FdSource::Owned(t.fd) },
                Some("/app"),
            );
            bw.add(&["--dir", "/run/parent/app"]);
        }
    }
}

/// An FHS relaunch without a custom /usr runs its command directly (not
/// the init script), so it reuses the caller's ld.so cache: the content of
/// the caller's `/run/flatnix/fhs/ld.so.cache`, looked up confined to its
/// root (regular file, no links, at most 16 MiB) and passed as data (the
/// same app wrote it; it only steers that app's own library lookup). Not
/// bound by fd: bwrap resolves `/proc/self/fd/N` of a bind source on the
/// host, where the caller's private tmpfs does not exist.
pub fn caller_ld_cache(caller_root: &OwnedFd) -> Option<Vec<u8>> {
    let fd = sys::openat2(
        caller_root.as_raw_fd(),
        fhs::CACHE_FILE,
        libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK,
        sys::RESOLVE_CONFINED,
    )
    .ok()?;
    let st = sys::fstat(fd.as_raw_fd()).ok()?;
    if !util::is_type(&st, libc::S_IFREG) || st.st_size > MAX_LD_CACHE {
        return None;
    }
    sys::read_bounded(fd.as_raw_fd(), MAX_LD_CACHE as usize).ok()
}

/// Namespace fds for EXPOSE_PIDS/SHARE_PIDS (docs/spawn.md 5.8), opened
/// from the pidfd-verified caller pid; shared with sandbox mode.
pub fn add_pidns_args(bw: &mut Bwrap, mode: PidMode, caller_root: &OwnedFd, caller_pid: libc::pid_t) -> Result<()> {
    super::sub::add_pidns_args(bw, mode, caller_root, caller_pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_etc_in_relaunch() {
        // the custom /usr's own loader cache is used
        assert!(!usr_etc_reserved("ld.so.cache") && !usr_etc_reserved("ld.so.conf"));
        for n in [
            "passwd",
            "group",
            "machine-id",
            "resolv.conf",
            "ssl",
            "fonts",
            "localtime",
        ] {
            assert!(usr_etc_reserved(n), "{}", n);
        }
        assert!(!usr_etc_reserved("os-release-x") && !usr_etc_reserved("vulkan"));
    }

    #[test]
    fn caller_env_cannot_set_fixed() {
        let mut bw = Bwrap::new(true);
        bw.set_env("PATH", "/usr/bin");
        apply_caller_env(
            &mut bw,
            &[
                ("XDG_RUNTIME_DIR".into(), "/tmp/x".into()),
                ("FLATPAK_ID".into(), "org.evil".into()),
                ("LD_PRELOAD".into(), "/x.so".into()),
                ("DBUS_SESSION_BUS_ADDRESS".into(), "unix:path=/x".into()),
            ],
            &["PATH".into()],
        );
        assert_eq!(bw.env.get("LD_PRELOAD").map(|s| s.as_str()), Some("/x.so"));
        assert!(!bw.env.contains_key("XDG_RUNTIME_DIR"));
        assert!(!bw.env.contains_key("FLATPAK_ID"));
        assert!(!bw.env.contains_key("DBUS_SESSION_BUS_ADDRESS"));
        assert!(!bw.env.contains_key("PATH"));
    }

    #[test]
    fn usr_tree_args() {
        let base = std::env::temp_dir().join(format!("flatnix-relaunch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let usr = base.join("usr");
        std::fs::create_dir_all(usr.join("lib32")).unwrap();
        std::fs::create_dir_all(usr.join("bin")).unwrap();
        std::fs::create_dir_all(usr.join("etc")).unwrap();
        std::fs::write(usr.join("etc/ld.so.cache"), b"x").unwrap();
        std::fs::write(usr.join("etc/passwd"), b"evil").unwrap();
        std::fs::write(usr.join("etc/vulkan"), b"x").unwrap();
        std::fs::write(usr.join("etc/a\nb"), b"x").unwrap();
        let fd = util::open_fd(
            usr.to_str().unwrap(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
            0,
        )
        .unwrap();
        let ex = Exposed {
            fd,
            dest: usr.to_str().unwrap().into(),
            writable: false,
        };
        let mut bw = Bwrap::new(true);
        add_usr_args(
            &mut bw,
            ex,
            None,
            &BTreeSet::new(),
            &[("/run/opengl-driver".into(), "/nix/store/x".into())],
        )
        .unwrap();
        let a = bw.render_dry().join(" ");
        assert!(a.contains("--symlink usr/bin /bin"), "{}", a);
        assert!(a.contains("--symlink usr/lib32 /lib32"), "{}", a);
        assert!(!a.contains("/lib64"), "{}", a);
        assert!(a.contains("--ro-bind-fd {fd:usr} /usr"), "{}", a);
        assert!(a.contains("--ro-bind-fd {fd:usr-etc} /run/flatnix/usr-etc"), "{}", a);
        assert!(
            a.contains("--symlink /run/flatnix/usr-etc/ld.so.cache /etc/ld.so.cache"),
            "{}",
            a
        );
        assert!(a.contains("--symlink /run/flatnix/usr-etc/vulkan /etc/vulkan"), "{}", a);
        assert!(!a.contains("/etc/passwd") && !a.contains("a\nb"), "{}", a);
        assert!(a.contains("--dir /run/parent/usr"), "{}", a);
        assert!(a.contains("--symlink /nix /run/parent/nix"), "{}", a);
        assert!(
            a.contains("--symlink /run/opengl-driver /run/parent/run/opengl-driver"),
            "{}",
            a
        );
        // a non-FHS caller has no glibc of its own to redirect
        assert!(!a.contains("--tmpfs"), "{}", a);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `<glibc>/etc` of the glibc this test program runs with, if it is a
    /// Nix one (`/proc/self/maps`); `None` elsewhere.
    fn own_glibc_etc() -> Option<String> {
        let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
        maps.lines()
            .filter_map(|l| l.split_whitespace().nth(5))
            .filter(|p| p.ends_with("/lib/libc.so.6"))
            .filter_map(util::store_root)
            .map(|r| format!("{}/etc", r))
            .find(|g| std::path::Path::new(g).is_dir())
    }

    #[test]
    fn usr_tree_args_fhs_caller_links_glibc_etc() {
        // pressure-vessel in a relaunch of an FHS app runs the FHS root's
        // glibc: its <glibc>/etc/ld.so.{cache,conf} must lead to this /etc
        // (the runtime's), never to a copy of the caller's cache
        let base = std::env::temp_dir().join(format!("flatnix-relaunch-fhs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let usr = base.join("usr");
        std::fs::create_dir_all(usr.join("lib/x86_64-linux-gnu")).unwrap();
        std::fs::create_dir_all(usr.join("etc")).unwrap();
        std::fs::write(usr.join("etc/ld.so.cache"), b"x").unwrap();
        std::os::unix::fs::symlink(
            "/run/user/1000/pressure-vessel/ldso/ld.so.conf",
            usr.join("etc/ld.so.conf"),
        )
        .unwrap();
        let root = base.join("0000000000000000000000000000000a-x-fhsenv-rootfs");
        std::fs::create_dir_all(root.join("usr/lib64")).unwrap();
        std::fs::create_dir_all(root.join("etc")).unwrap();
        let r = root.to_str().unwrap().to_string();
        let open = || Exposed {
            fd: util::open_fd(
                usr.to_str().unwrap(),
                libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
                0,
            )
            .unwrap(),
            dest: usr.to_str().unwrap().into(),
            writable: false,
        };
        let mut fhs = Fhs {
            bin_sh: String::new(),
            usr_bin_env: String::new(),
            rootfs: Some(r.clone()),
            init: Some(r.clone()),
            ld_so_conf: vec!["/usr/lib64".into()],
            glibc_etc: vec![],
            multi_arch: true,
            dropped: vec![],
        };
        let mut closure = BTreeSet::new();
        closure.insert(r.clone());
        // a glibcEtc outside the closure is refused, as in FHS mode
        fhs.glibc_etc = vec!["/nix/store/0000000000000000000000000000000b-glibc-x/etc".into()];
        let mut bw = Bwrap::new(true);
        assert!(add_usr_args(&mut bw, open(), Some(&fhs), &closure, &[]).is_err());
        let Some(g) = own_glibc_etc() else {
            eprintln!("no Nix glibc in this process; <glibc>/etc mounts not checked");
            let _ = std::fs::remove_dir_all(&base);
            return;
        };
        // 64- and 32-bit glibc (a missing directory is skipped)
        let g32 = "/nix/store/0000000000000000000000000000000c-glibc-multi-x/etc".to_string();
        closure.insert(util::store_root(&g).unwrap());
        closure.insert(util::store_root(&g32).unwrap());
        fhs.glibc_etc = vec![g.clone(), g32.clone()];
        let mut bw = Bwrap::new(true);
        add_usr_args(&mut bw, open(), Some(&fhs), &closure, &[]).unwrap();
        let a = bw.render_dry().join(" ");
        assert!(a.contains("--ro-bind-fd {fd:usr} /usr"), "{}", a);
        assert!(
            a.contains("--symlink /run/flatnix/usr-etc/ld.so.cache /etc/ld.so.cache"),
            "{}",
            a
        );
        assert!(
            a.contains("--symlink /run/flatnix/usr-etc/ld.so.conf /etc/ld.so.conf"),
            "{}",
            a
        );
        assert!(
            a.contains(&format!(
                "--tmpfs {g} --symlink /etc/ld.so.conf {g}/ld.so.conf --symlink /etc/ld.so.cache {g}/ld.so.cache"
            )),
            "{}",
            a
        );
        assert!(a.contains(&format!("--remount-ro {}", g)), "{}", a);
        assert!(!a.contains(&g32), "{}", a);
        // no copy of the caller's cache, no FHS-mode cache directory
        assert!(!a.contains("/run/flatnix/fhs"), "{}", a);
        let _ = std::fs::remove_dir_all(&base);
    }
}
