// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Host-dependent store paths (architecture.md 6.4): closures of host store
//! roots such as /run/opengl-driver and /etc/fonts, looked up in the module's
//! host.json index, with a `nix-store -qR` fallback cached per user, and
//! icon farms resolved to the `share/icons` directories their symlinks point
//! at.
//!
//! [+] The cache lives in `$XDG_RUNTIME_DIR/.flatnix/cache`, which no sandbox
//! can reach (refused xdg-run token, export guard, masked under host-root):
//! a cache in `$XDG_CACHE_HOME` would let any app with `~/.cache` access
//! choose the store paths bound into every other sandbox.

use std::collections::{BTreeMap, BTreeSet};

use crate::profile::{HostIndex, Profile};
use crate::util;

/// Bumped whenever the meaning of cached entries changes (the cache key is
/// an immutable store path, so entries are otherwise never invalidated).
pub const CACHE_FORMAT: u32 = 2;

pub struct HostClosures<'a> {
    pub profile: &'a Profile,
    pub dry: bool,
    pub home: String,
    /// `$XDG_RUNTIME_DIR/.flatnix/cache` (real path).
    pub cache_dir: String,
    index: BTreeMap<String, String>,
}

fn expand_home(p: &str, home: &str) -> String {
    match p.strip_prefix("~/") {
        Some(r) => format!("{}/{}", home, r),
        None => p.to_string(),
    }
}

/// Read a file without following a symlink in its last component.
fn read_nofollow(path: &str) -> Option<String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

/// Read a closure file (one store path per line); invalid lines are skipped.
pub fn read_closure_file(path: &str) -> Option<Vec<String>> {
    let s = util::read_to_string(path)?;
    Some(parse_lines(&s).into_iter().filter(|l| util::is_store_root(l)).collect())
}

fn parse_lines(s: &str) -> Vec<String> {
    s.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .filter(|l| util::is_store_root(l) || farm_dir_ok(l))
        .map(|l| l.to_string())
        .collect()
}

/// `/nix/store/<root>/share/icons` (the only non-root path a farm yields).
fn farm_dir_ok(p: &str) -> bool {
    match util::store_root(p) {
        Some(r) => p.len() > r.len() && &p[r.len()..] == "/share/icons",
        None => false,
    }
}

fn write_cache_atomic(path: &str, data: &str) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = std::path::Path::new(path).parent() {
        if util::mkdir_p(dir.to_str().unwrap_or("/nonexistent"), 0o700).is_err() {
            return;
        }
    }
    let tmp = format!("{}.tmp.{}", path, std::process::id());
    // O_EXCL|O_NOFOLLOW: never write through a planted link.
    let Ok(mut f) = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
    else {
        return;
    };
    if f.write_all(data.as_bytes()).is_ok() {
        drop(f);
        // rename() replaces a link at `path` itself, never its target.
        let _ = std::fs::rename(&tmp, path);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// A nix command the launcher runs on the host, outside any sandbox, that
/// reads the system configuration only: `NIX_USER_CONF_FILES` replaces the
/// user files (`$XDG_CONFIG_HOME/nix/nix.conf` and each
/// `$XDG_CONFIG_DIRS/nix/nix.conf`) and `NIX_CONFIG` is dropped. An app with
/// a home or xdg-config grant can write ~/.config/nix/nix.conf, and
/// settings there (`plugin-files`, `store`, `include`) would load a
/// library into, or redirect, a process of the launcher's at the next
/// launch. The system configuration (/etc/nix, or the session's
/// $NIX_CONF_DIR) is not an app's to write.
pub fn host_nix_command(prog: &str) -> std::process::Command {
    let mut c = std::process::Command::new(prog);
    c.env("NIX_USER_CONF_FILES", "/dev/null").env_remove("NIX_CONFIG");
    c
}

impl<'a> HostClosures<'a> {
    pub fn new(profile: &'a Profile, dry: bool, home: &str, cache_dir: &str) -> Self {
        let mut index = BTreeMap::new();
        for p in &profile.host_closures.index {
            let p = expand_home(p, home);
            let Some(data) = util::read_to_string(&p) else { continue };
            match serde_json::from_str::<HostIndex>(&data) {
                Ok(hi) if hi.schema_version == 1 => {
                    for (k, v) in hi.closures {
                        index.entry(k).or_insert(v);
                    }
                }
                Ok(hi) => crate::warn(&format!("{}: unsupported schemaVersion {}", p, hi.schema_version)),
                Err(e) => crate::warn(&format!("{}: {}", p, e)),
            }
        }
        HostClosures {
            profile,
            dry,
            home: home.to_string(),
            cache_dir: cache_dir.to_string(),
            index,
        }
    }

    /// Closure of one host store root.
    pub fn closure_of(&self, root: &str) -> Vec<String> {
        if let Some(f) = self.index.get(root) {
            if let Some(v) = read_closure_file(f) {
                crate::debug(&format!("host closure of {} from index ({} paths)", root, v.len()));
                return v;
            }
            crate::warn(&format!("host index entry for {} points at unreadable {}", root, f));
        }
        if self.profile.host_closures.fallback == "nix-store" {
            let cache = format!("{}/closures/{}", self.cache_dir, util::basename(root));
            if let Some(v) = read_nofollow(&cache).map(|s| parse_lines(&s)) {
                // A closure always contains its own root.
                if v.iter().any(|p| p == root) && v.iter().all(|p| util::is_store_root(p)) {
                    return v;
                }
            }
            if let Some(ns) = self.profile.tools.nix_store.as_deref().filter(|n| util::exists(n)) {
                if self.dry {
                    crate::debug(&format!(
                        "dry run: not running {} -qR {}; binding the root alone",
                        ns, root
                    ));
                    return vec![root.to_string()];
                }
                match host_nix_command(ns)
                    .args(["-qR", root])
                    .stdin(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .output()
                {
                    Ok(o) if o.status.success() => {
                        let s = String::from_utf8_lossy(&o.stdout).into_owned();
                        let v: Vec<String> = s
                            .lines()
                            .filter(|l| util::is_store_root(l))
                            .map(|l| l.to_string())
                            .collect();
                        if !v.is_empty() {
                            write_cache_atomic(&cache, &(v.join("\n") + "\n"));
                            return v;
                        }
                    }
                    _ => crate::warn(&format!("{} -qR {} failed", ns, root)),
                }
            }
        }
        crate::warn(&format!("no closure known for host path {}; binding it alone", root));
        vec![root.to_string()]
    }

    /// For a host path (e.g. `/run/opengl-driver`): the store root its
    /// realpath reduces to, if any.
    pub fn root_of(path: &str) -> Option<String> {
        util::realpath(path).and_then(|r| util::store_root(&r))
    }

    /// `share/icons` directories of the packages the symlinks of an icon
    /// farm point at (depth <= 4), cached by realpath of the farm.
    ///
    /// Only farms inside the immutable store are walked: the farm root
    /// itself (`…-system-path`, `…-user-environment`) is not bound (it is
    /// mounted at /run/host/... by its own bind), and neither is the rest of
    /// any icon package, so only icons become visible (I5).
    pub fn farm_dirs(&self, farm: &str) -> Vec<String> {
        let Some(real) = util::realpath(farm) else {
            return vec![];
        };
        if util::store_root(&real).is_none() {
            crate::debug(&format!("icon farm {} is not in the store; not walked", farm));
            return vec![];
        }
        let key: String = real.trim_start_matches('/').replace('/', "_");
        let cache = format!("{}/farms/{}", self.cache_dir, key);
        if let Some(s) = read_nofollow(&cache) {
            let v = parse_lines(&s);
            if v.iter().all(|p| farm_dir_ok(p)) {
                return v;
            }
        }
        let mut dirs = BTreeSet::new();
        walk(&real, 0, &mut dirs);
        let v: Vec<String> = dirs.into_iter().collect();
        if !self.dry {
            write_cache_atomic(&cache, &(v.join("\n") + "\n"));
        }
        v
    }
}

/// `/nix/store/<hash>-<name>/share/icons` prefix of a resolved path.
fn icons_dir_of(real: &str) -> Option<String> {
    let root = util::store_root(real)?;
    let d = format!("{}/share/icons", root);
    if util::has_path_prefix(real, &d) {
        Some(d)
    } else {
        None
    }
}

fn walk(dir: &str, depth: u32, dirs: &mut BTreeSet<String>) {
    if depth > 4 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Some(ps) = p.to_str() else { continue };
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_symlink() {
            // A symlinked directory belongs to one package, so it is not
            // descended into. A realpath has no symlinked component, so its
            // `share/icons` prefix is a real directory of that package.
            let Some(real) = util::realpath(ps) else { continue };
            match icons_dir_of(&real) {
                Some(d) => {
                    // A link into another (nested) farm: its own links
                    // count too.
                    if util::is_dir(&real) {
                        walk(&real, depth + 1, dirs);
                    }
                    dirs.insert(d);
                }
                None => crate::debug(&format!("icon farm entry {} not under a store share/icons", ps)),
            }
        } else if ft.is_dir() {
            walk(ps, depth + 1, dirs);
        }
    }
}

/// `g_get_user_special_dir` from `$XDG_CONFIG_HOME/user-dirs.dirs`.
pub fn user_special_dirs(config_home: &str, home: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    if let Some(s) = util::read_to_string(&format!("{}/user-dirs.dirs", config_home)) {
        for line in s.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some(eq) = line.find('=') else { continue };
            let key = line[..eq].trim();
            let mut val = line[eq + 1..].trim();
            if val.len() >= 2 && val.starts_with('"') && val.ends_with('"') {
                val = &val[1..val.len() - 1];
            } else {
                continue;
            }
            let path = if let Some(r) = val.strip_prefix("$HOME") {
                if !(r.is_empty() || r.starts_with('/')) {
                    continue;
                }
                format!("{}{}", home, r)
            } else if val.starts_with('/') {
                val.to_string()
            } else {
                continue;
            };
            // without `..`, so that all of the launcher (and the app,
            // which gets this path) means one directory by it
            m.insert(key.to_string(), util::canonicalize_filename(&path));
        }
    }
    // GLib's fallback for the desktop directory only.
    m.entry("XDG_DESKTOP_DIR".into())
        .or_insert_with(|| util::canonicalize_filename(&format!("{}/Desktop", home)));
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn special_dirs() {
        let d = std::env::temp_dir().join(format!("flatnix-udirs-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("user-dirs.dirs"),
            "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_MUSIC_DIR=\"/data/music/\"\nXDG_VIDEOS_DIR=\"$HOME\"\nXDG_BAD=\"$HOMEx\"\nXDG_PICTURES_DIR=\"$HOME/a/../b/./c\"\n",
        )
        .unwrap();
        let m = user_special_dirs(d.to_str().unwrap(), "/home/u");
        assert_eq!(m["XDG_DOWNLOAD_DIR"], "/home/u/Downloads");
        assert_eq!(m["XDG_MUSIC_DIR"], "/data/music");
        assert_eq!(m["XDG_VIDEOS_DIR"], "/home/u");
        assert_eq!(m["XDG_DESKTOP_DIR"], "/home/u/Desktop");
        assert_eq!(m["XDG_PICTURES_DIR"], "/home/u/b/c");
        assert!(!m.contains_key("XDG_BAD"));
        let _ = std::fs::remove_dir_all(&d);
    }

    const H: &str = "0123456789abcdfghijklmnpqrsvwxyz";

    #[test]
    fn farm_dirs_only_icons() {
        let r = format!("/nix/store/{}-adwaita-icon-theme-48", H);
        assert_eq!(
            icons_dir_of(&format!("{}/share/icons/Adwaita/index.theme", r)),
            Some(format!("{}/share/icons", r))
        );
        assert_eq!(
            icons_dir_of(&format!("{}/share/icons", r)),
            Some(format!("{}/share/icons", r))
        );
        assert_eq!(icons_dir_of(&format!("{}/bin/sudo", r)), None);
        assert_eq!(icons_dir_of(&format!("{}/share/iconsx/a", r)), None);
        assert_eq!(icons_dir_of("/home/u/.cache/x"), None);
        assert!(farm_dir_ok(&format!("{}/share/icons", r)));
        assert!(!farm_dir_ok(&r));
        assert!(!farm_dir_ok(&format!("{}/etc", r)));
    }

    #[test]
    fn cache_lines_are_validated() {
        let r = format!("/nix/store/{}-x", H);
        let v = parse_lines(&format!("{}\n/home/u/evil\n{}/../../etc\n\n{}/share/icons\n", r, r, r));
        assert_eq!(v, vec![r.clone(), format!("{}/share/icons", r)]);
        // index closure files accept roots only
        let d = std::env::temp_dir().join(format!("flatnix-cl-{}", std::process::id()));
        std::fs::write(&d, format!("{}\n{}/share/icons\n", r, r)).unwrap();
        assert_eq!(read_closure_file(d.to_str().unwrap()).unwrap(), vec![r]);
        let _ = std::fs::remove_file(&d);
    }

    #[test]
    fn cache_io_does_not_follow_links() {
        let d = std::env::temp_dir().join(format!("flatnix-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let target = d.join("target");
        std::fs::write(&target, "secret\n").unwrap();
        let link = d.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(read_nofollow(link.to_str().unwrap()).is_none());
        // writing replaces the link, the target is untouched
        write_cache_atomic(link.to_str().unwrap(), "new\n");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "secret\n");
        assert!(!std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(read_nofollow(link.to_str().unwrap()).unwrap(), "new\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The `nix-store -qR` fallback runs outside the sandbox: it must not
    /// read the user's nix configuration (~/.config/nix/nix.conf,
    /// $XDG_CONFIG_DIRS, NIX_CONFIG), which a sandboxed app with a home or
    /// xdg-config grant can write (plugin-files loads a library into the
    /// launcher's nix-store). A fake nix-store answers only when it is told
    /// to read no user configuration.
    #[test]
    fn nix_store_fallback_reads_no_user_config() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("flatnix-nsenv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("cache")).unwrap();
        let root = format!("/nix/store/{}-driver", H);
        let dep = format!("/nix/store/{}-dep", "b".repeat(32));
        let ns = d.join("nix-store");
        std::fs::write(
            &ns,
            format!(
                "#!/bin/sh\n\
                 [ \"$NIX_USER_CONF_FILES\" = /dev/null ] || exit 1\n\
                 [ -z \"${{NIX_CONFIG+set}}\" ] || exit 1\n\
                 [ \"$1\" = -qR ] && [ \"$2\" = {root} ] || exit 1\n\
                 printf '%s\\n' {root} {dep}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&ns, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut p =
            Profile::from_json(include_str!("../../../docs/examples/org.gnome.TextEditor.profile.json")).unwrap();
        p.host_closures.index = vec![];
        p.host_closures.fallback = "nix-store".into();
        p.tools.nix_store = Some(ns.to_str().unwrap().to_string());
        let hc = HostClosures::new(&p, false, "/nonexistent-home", d.join("cache").to_str().unwrap());
        let got = hc.closure_of(&root);
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(got, vec![root.clone(), dep]);
    }

    /// Every variable through which nix finds user configuration is
    /// overridden or removed on the command itself, whatever the
    /// launcher's own environment holds.
    #[test]
    fn nix_store_command_env_is_fixed() {
        let c = host_nix_command("/n/bin/nix-store");
        let envs: BTreeMap<String, Option<String>> = c
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        assert_eq!(envs.get("NIX_USER_CONF_FILES"), Some(&Some("/dev/null".to_string())));
        assert_eq!(envs.get("NIX_CONFIG"), Some(&None));
    }
}
