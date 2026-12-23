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
        .filter(|l| util::is_store_root(l) || Farm::ALL.iter().any(|f| f.dir_ok(l)))
        .map(|l| l.to_string())
        .collect()
}

/// What a symlink farm is resolved to: the `share/icons` (an icon farm) or
/// [+] `share/fonts` (a profile's font directory) directories of the store
/// packages its links point at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Farm {
    Icons,
    Fonts,
}

impl Farm {
    const ALL: [Farm; 2] = [Farm::Icons, Farm::Fonts];

    /// The directory of a package that the farm's links lead into.
    fn sub(self) -> &'static str {
        match self {
            Farm::Icons => "/share/icons",
            Farm::Fonts => "/share/fonts",
        }
    }

    /// The cache directory below `HostClosures::cache_dir`.
    fn cache(self) -> &'static str {
        match self {
            Farm::Icons => "farms",
            Farm::Fonts => "font-farms",
        }
    }

    /// `/nix/store/<root>/share/<icons|fonts>` (the only non-root path a
    /// farm yields).
    fn dir_ok(self, p: &str) -> bool {
        match util::store_root(p) {
            Some(r) => p.len() > r.len() && &p[r.len()..] == self.sub(),
            None => false,
        }
    }

    /// `/nix/store/<hash>-<name>/share/<icons|fonts>` prefix of a resolved
    /// path.
    fn dir_of(self, real: &str) -> Option<String> {
        let root = util::store_root(real)?;
        let d = format!("{}{}", root, self.sub());
        if util::has_path_prefix(real, &d) {
            Some(d)
        } else {
            None
        }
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
                match std::process::Command::new(ns)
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
        self.farm_dirs_of(farm, Farm::Icons)
    }

    /// `farm_dirs` for any kind of farm: the `kind` directories of the
    /// packages the farm's symlinks point at, cached per kind.
    pub fn farm_dirs_of(&self, farm: &str, kind: Farm) -> Vec<String> {
        let Some(real) = util::realpath(farm) else {
            return vec![];
        };
        if util::store_root(&real).is_none() {
            crate::debug(&format!("farm {} is not in the store; not walked", farm));
            return vec![];
        }
        let key: String = real.trim_start_matches('/').replace('/', "_");
        let cache = format!("{}/{}/{}", self.cache_dir, kind.cache(), key);
        if let Some(s) = read_nofollow(&cache) {
            let v = parse_lines(&s);
            if v.iter().all(|p| kind.dir_ok(p)) {
                return v;
            }
        }
        let mut dirs = BTreeSet::new();
        walk(&real, 0, kind, &mut dirs);
        let v: Vec<String> = dirs.into_iter().collect();
        if !self.dry {
            write_cache_atomic(&cache, &(v.join("\n") + "\n"));
        }
        v
    }
}

/// [+] The symlinks that the farm entry `entry` passes through after its
/// first hop on the way to its realpath: each with its directory resolved,
/// so that the `share/<kind>` prefix of a hop is a real directory. At most
/// 40 hops (the kernel's limit).
fn link_hops(entry: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut cur = entry.to_string();
    for _ in 0..40 {
        let Some(t) = util::readlink(&cur) else { break };
        let next = if t.starts_with('/') {
            t
        } else {
            format!("{}/{}", util::dirname(&cur), t)
        };
        let Some(dir) = util::realpath(&util::dirname(&next)) else {
            break;
        };
        let hop = format!("{}/{}", dir, util::basename(&next));
        if !util::lstat(&hop).is_some_and(|st| util::is_type(&st, libc::S_IFLNK)) {
            break;
        }
        v.push(hop.clone());
        cur = hop;
    }
    v
}

fn walk(dir: &str, depth: u32, kind: Farm, dirs: &mut BTreeSet<String>) {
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
            // `share/<kind>` prefix is a real directory of that package.
            let Some(real) = util::realpath(ps) else { continue };
            match kind.dir_of(&real) {
                Some(d) => {
                    // A link into another (nested) farm: its own links
                    // count too.
                    if util::is_dir(&real) {
                        walk(&real, depth + 1, kind, dirs);
                    }
                    dirs.insert(d);
                    // [+] A wrapper package on the way (flatnix wraps Home
                    // Manager's packages: its share/fonts/<x> links on into
                    // the original): the link in it must resolve in the
                    // sandbox too, so its directory is bound as well.
                    for hop in link_hops(ps) {
                        match kind.dir_of(&hop) {
                            Some(h) if h != hop => {
                                dirs.insert(h);
                            }
                            _ => crate::debug(&format!("farm link {} not below a store {}", hop, kind.sub())),
                        }
                    }
                }
                None => crate::debug(&format!("farm entry {} not under a store {}", ps, kind.sub())),
            }
        } else if ft.is_dir() {
            walk(ps, depth + 1, kind, dirs);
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
            let path = path.trim_end_matches('/').to_string();
            m.insert(key.to_string(), if path.is_empty() { "/".into() } else { path });
        }
    }
    // GLib's fallback for the desktop directory only.
    m.entry("XDG_DESKTOP_DIR".into())
        .or_insert_with(|| format!("{}/Desktop", home));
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
            "# comment\nXDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\nXDG_MUSIC_DIR=\"/data/music/\"\nXDG_VIDEOS_DIR=\"$HOME\"\nXDG_BAD=\"$HOMEx\"\n",
        )
        .unwrap();
        let m = user_special_dirs(d.to_str().unwrap(), "/home/u");
        assert_eq!(m["XDG_DOWNLOAD_DIR"], "/home/u/Downloads");
        assert_eq!(m["XDG_MUSIC_DIR"], "/data/music");
        assert_eq!(m["XDG_VIDEOS_DIR"], "/home/u");
        assert_eq!(m["XDG_DESKTOP_DIR"], "/home/u/Desktop");
        assert!(!m.contains_key("XDG_BAD"));
        let _ = std::fs::remove_dir_all(&d);
    }

    const H: &str = "0123456789abcdfghijklmnpqrsvwxyz";

    #[test]
    fn farm_dirs_only_icons() {
        let r = format!("/nix/store/{}-adwaita-icon-theme-48", H);
        let i = Farm::Icons;
        assert_eq!(
            i.dir_of(&format!("{}/share/icons/Adwaita/index.theme", r)),
            Some(format!("{}/share/icons", r))
        );
        assert_eq!(
            i.dir_of(&format!("{}/share/icons", r)),
            Some(format!("{}/share/icons", r))
        );
        assert_eq!(i.dir_of(&format!("{}/bin/sudo", r)), None);
        assert_eq!(i.dir_of(&format!("{}/share/iconsx/a", r)), None);
        assert_eq!(i.dir_of(&format!("{}/share/fonts/a.ttf", r)), None);
        assert_eq!(i.dir_of("/home/u/.cache/x"), None);
        assert!(i.dir_ok(&format!("{}/share/icons", r)));
        assert!(!i.dir_ok(&r));
        assert!(!i.dir_ok(&format!("{}/etc", r)));
        assert!(!i.dir_ok(&format!("{}/share/fonts", r)));
    }

    /// [+] A farm entry that links into a wrapper package whose entry links
    /// on into the original: the wrapper's link is a hop, the target is not.
    #[test]
    fn link_hops_follow_wrapper_links() {
        let d = std::env::temp_dir().join(format!("flatnix-hops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for sub in ["farm", "wrap/share/fonts", "orig/share/fonts/opentype"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        let ln = |t: &str, l: &str| std::os::unix::fs::symlink(t, l).unwrap();
        ln(
            &format!("{}/orig/share/fonts/opentype", d),
            &format!("{}/wrap/share/fonts/opentype", d),
        );
        ln(
            &format!("{}/wrap/share/fonts/opentype", d),
            &format!("{}/farm/opentype", d),
        );
        ln("../orig/share/fonts/opentype", &format!("{}/farm/direct", d));
        assert_eq!(
            link_hops(&format!("{}/farm/opentype", d)),
            vec![format!("{}/wrap/share/fonts/opentype", d)]
        );
        assert!(link_hops(&format!("{}/farm/direct", d)).is_empty());
        assert!(link_hops(&format!("{}/orig", d)).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// [+] A profile's font farm yields only the `share/fonts` directories of
    /// the font packages, never a package's other files or an icon dir.
    #[test]
    fn farm_dirs_only_fonts() {
        let r = format!("/nix/store/{}-dejavu-fonts-2.37", H);
        let f = Farm::Fonts;
        assert_eq!(
            f.dir_of(&format!("{}/share/fonts/truetype/DejaVuSans.ttf", r)),
            Some(format!("{}/share/fonts", r))
        );
        assert_eq!(f.dir_of(&format!("{}/share/icons/x", r)), None);
        assert_eq!(f.dir_of(&format!("{}/bin/sudo", r)), None);
        assert_eq!(f.dir_of("/usr/share/fonts/a.ttf"), None);
        assert!(f.dir_ok(&format!("{}/share/fonts", r)));
        assert!(!f.dir_ok(&format!("{}/share/icons", r)));
        assert!(!f.dir_ok(&r));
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
}
