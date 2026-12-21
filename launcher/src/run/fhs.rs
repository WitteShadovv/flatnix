// SPDX-License-Identifier: GPL-3.0-or-later
//
//! FHS mode (architecture.md 6.14): the root of a buildFHSEnv package, built
//! inside the one flatnix bwrap instead of the package's own bubblewrap
//! script (which cannot run here: no user namespaces). Mirrors nixpkgs'
//! build-fhsenv-bubblewrap `bwrapCmd` minus everything that exposes the
//! host: no `--bind /nix /nix`, no host `/etc` (`/.host-etc`) and no binds
//! of the host's top-level directories.

use std::collections::BTreeSet;

use crate::profile::Fhs;
use crate::util::{self, Error, Result};

use super::bwrap::Bwrap;

/// Writable tmpfs for the ld.so cache the init script builds; it stays
/// writable after `--remount-ro /` (a separate mount).
pub const CACHE_DIR: &str = "/run/flatnix/fhs";
pub const CACHE_FILE: &str = "/run/flatnix/fhs/ld.so.cache";
/// `--size` of that tmpfs (the cache of Steam's root is well below 1 MiB).
const CACHE_DIR_SIZE: &str = "16777216";

/// Top-level entries of the root that are mounted (nixpkgs mounts every
/// entry but `etc`; anything else, e.g. `nix-support`, has no business at /).
pub const TOP_LEVEL: &[&str] = &["bin", "lib", "lib32", "lib64", "libexec", "opt", "sbin", "usr"];

/// `/etc` names that keep flatnix's content (architecture.md 6.3 B and the
/// later sections); the root's entries of the same name are not mounted.
/// Some of them flatnix only creates with the matching permission (ALSA,
/// resolv.conf without the session helper, ...); the root's copy is dropped
/// either way, so what an app sees never depends on the package's /etc.
pub const RESERVED_ETC: &[&str] = &[
    "alsa",
    "asound.conf",
    "ca-certificates",
    "fonts",
    "gai.conf",
    "group",
    "host.conf",
    "hosts",
    "ld.so.cache",
    "ld.so.conf",
    "localtime",
    "machine-id",
    "nsswitch.conf",
    "os-release",
    "passwd",
    "pkcs11",
    "pki",
    "resolv.conf",
    "ssl",
    "timezone",
    "zoneinfo",
];

/// A directory entry name that may be used as a path component.
fn plain_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains('/') && !n.contains('\0') && !n.contains('\n')
}

fn sorted_entries(dir: &str) -> Result<Vec<String>> {
    let rd = std::fs::read_dir(dir).map_err(|e| Error::setup(format!("FHS root {}: {}", dir, e)))?;
    let mut v: Vec<String> = Vec::new();
    for e in rd {
        let e = e.map_err(|e| Error::setup(format!("FHS root {}: {}", dir, e)))?;
        match e.file_name().into_string() {
            Ok(n) if plain_name(&n) => v.push(n),
            Ok(n) => crate::debug(&format!("FHS root: skipping entry {:?} of {}", n, dir)),
            Err(n) => crate::debug(&format!("FHS root: skipping non-UTF-8 entry {:?} of {}", n, dir)),
        }
    }
    v.sort();
    Ok(v)
}

fn is_symlink(st: &libc::stat) -> bool {
    st.st_mode & libc::S_IFMT == libc::S_IFLNK
}

/// Section A in FHS mode, after the store binds (they include the root and
/// every store path its links point to): the root's top-level entries, its
/// `/etc` entries, `/etc/ld.so.conf`, the writable cache directory and the
/// `<glibc>/etc` links. Replaces the `/bin/sh` and `/usr/bin/env` symlinks.
pub fn add_root_args(bw: &mut Bwrap, fhs: &Fhs, closure: &BTreeSet<String>) -> Result<()> {
    let rootfs = fhs
        .rootfs
        .as_deref()
        .ok_or_else(|| Error::usage("fhs.rootfs missing"))?;
    if !closure.contains(rootfs) {
        return Err(Error::usage(format!("fhs.rootfs {} is not in storeClosure", rootfs)));
    }
    for name in sorted_entries(rootfs)? {
        if name == "etc" {
            continue;
        }
        if !TOP_LEVEL.contains(&name.as_str()) {
            crate::debug(&format!("FHS root: not mounting /{}", name));
            continue;
        }
        let src = format!("{}/{}", rootfs, name);
        let dest = format!("/{}", name);
        let st = util::lstat(&src).ok_or_else(|| Error::setup(format!("FHS root: {} vanished", src)))?;
        if is_symlink(&st) {
            let t = util::readlink(&src).ok_or_else(|| Error::setup(format!("FHS root: readlink {}", src)))?;
            bw.add(&["--symlink", &t, &dest]);
        } else if util::is_type(&st, libc::S_IFDIR) {
            bw.add(&["--ro-bind", &src, &dest]);
        } else {
            crate::debug(&format!("FHS root: /{} is not a directory or link; skipped", name));
        }
    }
    let etc = format!("{}/etc", rootfs);
    if util::lstat(&etc)
        .map(|st| util::is_type(&st, libc::S_IFDIR))
        .unwrap_or(false)
    {
        for name in sorted_entries(&etc)? {
            if RESERVED_ETC.contains(&name.as_str()) {
                continue;
            }
            let src = format!("{}/{}", etc, name);
            let dest = format!("/etc/{}", name);
            let Some(st) = util::lstat(&src) else { continue };
            if is_symlink(&st) {
                // as nixpkgs: a link to the root's own entry, which resolves
                // inside the sandbox (its target is in the closure or, like
                // mtab -> /proc/mounts, a sandbox path)
                bw.add(&["--symlink", &src, &dest]);
            } else {
                bw.add(&["--ro-bind", &src, &dest]);
            }
        }
    }
    let mut conf = String::new();
    for d in &fhs.ld_so_conf {
        conf.push_str(d);
        conf.push('\n');
    }
    bw.add_data("fhs-ld-so-conf", conf.as_bytes(), "/etc/ld.so.conf");
    bw.add(&["--size", CACHE_DIR_SIZE, "--tmpfs", CACHE_DIR]);
    bw.add(&["--symlink", CACHE_FILE, "/etc/ld.so.cache"]);
    add_glibc_etc_args(bw, fhs, closure)?;
    add_launcher_init_args(bw, fhs, closure)
}

/// The paths of the package's bubblewrap scripts (`fhs.launcherInits`),
/// which are not in the sandbox, as links to the init script each launcher
/// runs instead: a wrapper around a launcher (makeWrapper's
/// `bin/.<name>-wrapped`, a link to the bubblewrap script) or any other
/// program that execs a launcher by its path reaches the launcher's init.
/// A link only, to a script already in the closure: nothing new is exposed.
/// A path inside the closure is refused (it would hide a real store file),
/// and so is an init outside it. After the store binds.
pub fn add_launcher_init_args(bw: &mut Bwrap, fhs: &Fhs, closure: &BTreeSet<String>) -> Result<()> {
    for (script, init) in &fhs.launcher_inits {
        let s_root = util::store_root(script).unwrap_or_default();
        let i_root = util::store_root(init).unwrap_or_default();
        if s_root.is_empty() || closure.contains(&s_root) {
            return Err(Error::usage(format!(
                "fhs.launcherInits {} is not a store path outside storeClosure",
                script
            )));
        }
        if !closure.contains(&i_root) {
            return Err(Error::usage(format!(
                "fhs.launcherInits {} is not in storeClosure",
                init
            )));
        }
        bw.add(&["--symlink", init, script]);
    }
    Ok(())
}

/// The `<glibc>/etc` links of every glibc of the FHS root (64- and 32-bit,
/// `fhs.glibcEtc`): nixpkgs' glibc looks for `<glibc>/etc/ld.so.cache`
/// and `ld.so.conf` (compiled in), and nixpkgs' FHS bwrap puts a read-only
/// tmpfs over that directory with links to `/etc/ld.so.cache` and
/// `/etc/ld.so.conf` and the directory's own `rpc` file. Links, never
/// copies: whatever `/etc` the running container has wins, so the same
/// mounts serve FHS mode (`/etc/ld.so.cache` -> the init's cache) and a
/// relaunch with a caller-supplied `/usr` (`/etc/ld.so.cache` -> the
/// runtime's, e.g. pressure-vessel's link into `$XDG_RUNTIME_DIR`). These
/// are the only mounts onto store subpaths (I5 exception, read-only); they
/// must come after the store binds.
pub fn add_glibc_etc_args(bw: &mut Bwrap, fhs: &Fhs, closure: &BTreeSet<String>) -> Result<()> {
    for g in &fhs.glibc_etc {
        let root = util::store_root(g).unwrap_or_default();
        if !closure.contains(&root) || *g != format!("{}/etc", root) {
            return Err(Error::usage(format!("fhs.glibcEtc {} is not <closure path>/etc", g)));
        }
        if !util::lstat(g)
            .map(|st| util::is_type(&st, libc::S_IFDIR))
            .unwrap_or(false)
        {
            crate::debug(&format!("FHS: {} is not a directory; skipped", g));
            continue;
        }
        bw.add(&["--tmpfs", g]);
        bw.add(&["--symlink", "/etc/ld.so.conf", &format!("{}/ld.so.conf", g)]);
        bw.add(&["--symlink", "/etc/ld.so.cache", &format!("{}/ld.so.cache", g)]);
        let rpc = format!("{}/rpc", g);
        if util::lstat(&rpc)
            .map(|st| util::is_type(&st, libc::S_IFREG))
            .unwrap_or(false)
        {
            bw.add(&["--ro-bind", &rpc, &rpc]);
        }
        bw.add(&["--remount-ro", g]);
    }
    Ok(())
}

/// Time zone in FHS mode: the root's `/usr` is read-only, so the zone
/// database goes to `/etc/zoneinfo` (TZDIR of the root's /etc/profile)
/// instead of `/usr/share/zoneinfo`.
pub fn add_tz_args(bw: &mut Bwrap, tzdir: &str, tz: &str) {
    bw.add(&["--ro-bind", tzdir, "/etc/zoneinfo"]);
    bw.add(&["--symlink", &format!("zoneinfo/{}", tz), "/etc/localtime"]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(plain_name("usr"));
        for bad in ["", ".", "..", "a/b", "a\nb"] {
            assert!(!plain_name(bad), "{:?}", bad);
        }
        // the root never provides what flatnix synthesizes
        for n in ["passwd", "group", "machine-id", "ld.so.cache", "pkcs11", "ssl", "fonts"] {
            assert!(RESERVED_ETC.contains(&n));
        }
        assert!(!TOP_LEVEL.contains(&"etc") && !TOP_LEVEL.contains(&"nix") && !TOP_LEVEL.contains(&"run"));
    }

    #[test]
    fn root_args_from_a_synthetic_root() {
        // a tiny root shaped like buildFHSEnv's (links into usr, etc/*)
        let base = std::env::temp_dir().join(format!("flatnix-fhs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("0000000000000000000000000000000a-x-fhsenv-rootfs");
        std::fs::create_dir_all(root.join("usr/lib64")).unwrap();
        std::fs::create_dir_all(root.join("etc/pkcs11")).unwrap();
        std::fs::create_dir_all(root.join("nix-support")).unwrap();
        std::os::unix::fs::symlink("/usr/lib64", root.join("lib64")).unwrap();
        std::os::unix::fs::symlink("/proc/mounts", root.join("etc/mtab")).unwrap();
        std::fs::write(root.join("etc/profile"), "").unwrap();
        std::fs::write(root.join("etc/passwd"), "evil").unwrap();
        let r = root.to_str().unwrap().to_string();
        let fhs = Fhs {
            bin_sh: String::new(),
            usr_bin_env: String::new(),
            rootfs: Some(r.clone()),
            init: Some(r.clone()),
            ld_so_conf: vec!["/usr/lib".into(), "/run/opengl-driver/lib".into()],
            glibc_etc: vec![],
            launcher_inits: Default::default(),
            multi_arch: false,
            dropped: vec![],
        };
        let mut closure = BTreeSet::new();
        closure.insert(r.clone());
        let mut bw = Bwrap::new(true);
        add_root_args(&mut bw, &fhs, &closure).unwrap();
        let a = bw.render_dry().join(" ");
        assert!(a.contains("--symlink /usr/lib64 /lib64"), "{}", a);
        assert!(a.contains(&format!("--ro-bind {}/usr /usr", r)), "{}", a);
        assert!(a.contains(&format!("--symlink {}/etc/mtab /etc/mtab", r)), "{}", a);
        assert!(
            a.contains(&format!("--ro-bind {}/etc/profile /etc/profile", r)),
            "{}",
            a
        );
        assert!(!a.contains("/etc/passwd") && !a.contains("pkcs11"), "{}", a);
        assert!(!a.contains("nix-support"), "{}", a);
        assert!(a.contains("--size 16777216 --tmpfs /run/flatnix/fhs"), "{}", a);
        assert!(
            a.contains("--symlink /run/flatnix/fhs/ld.so.cache /etc/ld.so.cache"),
            "{}",
            a
        );
        // not in the closure: refused
        let mut bw = Bwrap::new(true);
        assert!(add_root_args(&mut bw, &fhs, &BTreeSet::new()).is_err());
        // glibcEtc must be <closure path>/etc
        let mut bad = fhs.clone();
        bad.glibc_etc = vec![format!("{}/usr", r)];
        let mut bw = Bwrap::new(true);
        assert!(add_root_args(&mut bw, &bad, &closure).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn launcher_init_links() {
        // a wrapper around a launcher execs the bubblewrap script by its
        // path: that path becomes a link to the launcher's init
        let script = "/nix/store/0000000000000000000000000000000b-app-bwrap";
        let nested = "/nix/store/0000000000000000000000000000000c-app/bin/app";
        let init = "/nix/store/0000000000000000000000000000000d-app-launchers/bin/app";
        let fhs = Fhs {
            bin_sh: String::new(),
            usr_bin_env: String::new(),
            rootfs: Some("/nix/store/0000000000000000000000000000000a-r".into()),
            init: Some("/nix/store/0000000000000000000000000000000a-r".into()),
            ld_so_conf: vec![],
            glibc_etc: vec![],
            launcher_inits: [
                (script.to_string(), init.to_string()),
                (nested.to_string(), init.to_string()),
            ]
            .into(),
            multi_arch: false,
            dropped: vec![],
        };
        let closure: BTreeSet<String> =
            ["/nix/store/0000000000000000000000000000000d-app-launchers".to_string()].into();
        let mut bw = Bwrap::new(true);
        add_launcher_init_args(&mut bw, &fhs, &closure).unwrap();
        let a = bw.render_dry().join(" ");
        assert!(a.contains(&format!("--symlink {} {}", init, script)), "{}", a);
        assert!(a.contains(&format!("--symlink {} {}", init, nested)), "{}", a);
        // the init must be in the closure
        let mut bw = Bwrap::new(true);
        assert!(add_launcher_init_args(&mut bw, &fhs, &BTreeSet::new()).is_err());
        // a script path inside the closure would hide a real store file
        let mut inside = closure.clone();
        inside.insert("/nix/store/0000000000000000000000000000000b-app-bwrap".into());
        let mut bw = Bwrap::new(true);
        assert!(add_launcher_init_args(&mut bw, &fhs, &inside).is_err());
        // not a store path
        let mut bad = fhs.clone();
        bad.launcher_inits = [("/usr/bin/app".to_string(), init.to_string())].into();
        let mut bw = Bwrap::new(true);
        assert!(add_launcher_init_args(&mut bw, &bad, &closure).is_err());
    }
}
