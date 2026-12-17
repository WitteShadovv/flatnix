// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Host theming (architecture.md 6.3 K and 6.13, profile option
//! `hostTheming`): the host's GTK themes, the icon and cursor themes in the
//! user's home and the toolkit configuration (GTK 3/4 `settings.ini` and
//! `gtk.css`, `kdeglobals`, the configuration directories of the selected Qt
//! plugins), all read-only.
//!
//! Every symlink is resolved on the host. A target must be in the store or
//! in one of the user's theme directories, so a link in a theme or config
//! directory never brings an arbitrary host path into the sandbox. Nothing
//! here walks a Nix profile's package list: profile themes are mounted one
//! directory each, like icon themes (architecture.md 6.4).

use crate::util;

pub const STORE_DIR: &str = "/nix/store";

/// Toolkit configuration directories in `$XDG_CONFIG_HOME` that GTK reads
/// only from there (`gtk.css`) or from there first (`settings.ini`).
pub const GTK_CONFIG_DIRS: &[&str] = &["gtk-3.0", "gtk-4.0"];

/// Single configuration files that KDE Frameworks also read from
/// `$XDG_CONFIG_DIRS`, so they need no mount point in the app's directory.
pub const CONFIG_FILES: &[&str] = &["kdeglobals"];

/// Entries of a toolkit configuration directory that are private state,
/// not theming (GTK's file chooser bookmarks and server list). Never mounted.
pub const PRIVATE_CONFIG_ENTRIES: &[&str] = &["bookmarks", "servers"];

/// Theme data directories of a share directory (system and user profiles,
/// `$XDG_DATA_HOME`) that host theming mounts entry by entry, and what an
/// entry is: GTK themes, KDE Frameworks colour schemes. The theme
/// directories of Qt plugins are found by the plugins' keys (run/mod.rs,
/// `theme_data_dirs`).
pub const THEME_DATA_DIRS: &[(&str, Entry)] = &[("themes", Entry::Dir), ("color-schemes", Entry::ColorScheme)];

/// What a theme directory's entries are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    Dir,
    /// `<name>.colors`, a regular file.
    ColorScheme,
}

impl Entry {
    /// `real` is the entry's realpath.
    pub fn matches(self, name: &str, real: &str) -> bool {
        match self {
            Entry::Dir => util::is_dir(real),
            Entry::ColorScheme => name.ends_with(".colors") && util::is_regular(real),
        }
    }
}

/// Mounts one configuration directory may add (a directory of HM links
/// becomes one mount per file).
const MAX_CONFIG_MOUNTS: usize = 256;
/// Entries looked at when checking a real subdirectory for symlinks.
const MAX_SCAN: usize = 4096;
/// Depth of real subdirectories that are re-created entry by entry.
const MAX_DEPTH: u32 = 3;

/// A mount in the sandbox, in bwrap order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `--dir`
    Dir(String),
    /// `--tmpfs`
    Tmpfs(String),
    /// `--ro-bind src dest`
    Bind(String, String),
    /// `--remount-ro`
    RemountRo(String),
}

/// Where a resolved symlink may point: the store (any one store path, read
/// only, as for granted links into the store, architecture.md 6.4) or below
/// one of `roots` (real paths).
#[derive(Debug, Clone)]
pub struct LinkPolicy {
    pub store: String,
    pub roots: Vec<String>,
}

impl LinkPolicy {
    pub fn new(roots: Vec<String>) -> Self {
        LinkPolicy {
            store: STORE_DIR.into(),
            roots,
        }
    }

    /// `<store>/<first component>` of a path below the store directory.
    pub fn store_root(&self, real: &str) -> Option<String> {
        let rest = real.strip_prefix(&self.store)?.strip_prefix('/')?;
        let first = rest
            .split('/')
            .next()
            .filter(|f| !f.is_empty() && !f.starts_with('.'))?;
        if self.store == STORE_DIR && !util::is_store_basename(first) {
            return None;
        }
        Some(format!("{}/{}", self.store, first))
    }

    pub fn allows(&self, real: &str) -> bool {
        self.store_root(real).is_some() || self.roots.iter().any(|r| util::has_path_prefix(real, r))
    }

    /// The policy with one more allowed root.
    pub fn with_root(&self, root: &str) -> Self {
        let mut p = self.clone();
        p.roots.push(root.to_string());
        p
    }
}

/// A directory entry name that may become a path component in the sandbox:
/// no hidden entries (`.`, `..`, editor and VCS files), no separators.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains('/') && !name.contains('\n')
}

fn sorted_names(dir: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .collect();
    names.sort();
    names
}

fn is_symlink(p: &str) -> bool {
    util::lstat(p)
        .map(|st| util::is_type(&st, libc::S_IFLNK))
        .unwrap_or(false)
}

/// Entries `<share>/<sub>/<name>` of a Nix profile (`share`, a real path in
/// the store) whose realpath is a directory or file of one package (not one
/// the profile merged from several, which lies in the profile's own store
/// path) and passes `want`: `(name, realpath)`. Used for icon themes and GTK
/// themes alike; the profile itself is never mounted.
pub fn profile_entries(
    share: &str,
    sub: &str,
    policy: &LinkPolicy,
    want: impl Fn(&str, &str) -> bool,
) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let dir = format!("{}/{}", share, sub);
    let profile_root = policy.store_root(share);
    if profile_root.is_none() {
        return v;
    }
    for name in sorted_names(&dir) {
        let Some(real) = util::realpath(&format!("{}/{}", dir, name)) else {
            continue;
        };
        let root = policy.store_root(&real);
        if root.is_none() || root == profile_root || !(util::is_dir(&real) || util::is_regular(&real)) {
            continue;
        }
        if want(&name, &real) {
            v.push((name, real));
        }
    }
    v
}

/// Entries of a theme directory in the user's home (`~/.themes`,
/// `$XDG_DATA_HOME/themes`, `~/.icons`): `(name, realpath)` of every
/// directory (or `.colors` file, for `Entry::ColorScheme`), a symlink being followed only into the store or below one of
/// the policy's roots (the caller adds the user's theme directories).
pub fn home_entries(dir: &str, policy: &LinkPolicy, kind: Entry) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let Some(dir_real) = util::realpath(dir).filter(|r| util::is_dir(r)) else {
        return v;
    };
    if !policy.allows(&dir_real) {
        crate::warn(&format!(
            "host theming: not mounting {}: it resolves to {}, outside the store and the theme directories",
            dir, dir_real
        ));
        return v;
    }
    for name in sorted_names(&dir_real) {
        let p = format!("{}/{}", dir_real, name);
        let Some(real) = util::realpath(&p) else {
            continue;
        };
        if !kind.matches(&name, &real) {
            continue;
        }
        if !policy.allows(&real) {
            crate::warn(&format!(
                "host theming: not mounting {}: the link leads to {}, outside the store and the theme directories",
                p, real
            ));
            continue;
        }
        v.push((name, real));
    }
    v
}

/// True if `dir` (a real directory) contains a symlink within `MAX_SCAN`
/// entries, or has more entries than that.
fn has_symlink_below(dir: &str) -> bool {
    let mut stack = vec![dir.to_string()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > MAX_SCAN {
                return true;
            }
            match e.file_type() {
                Ok(t) if t.is_symlink() => return true,
                Ok(t) if t.is_dir() => stack.push(e.path().to_string_lossy().into_owned()),
                _ => {}
            }
        }
    }
    false
}

/// Mounts that show the host configuration directory `host` (e.g.
/// `~/.config/gtk-4.0`) read-only at `dest` in the sandbox.
///
/// * missing or dangling: nothing;
/// * resolving into the store (a Home Manager link): that directory;
/// * a real directory below one of `dir_policy`'s roots: a read-only tmpfs
///   at `dest` with each entry mounted from its realpath. Links are
///   followed only into the store, the directory itself or the
///   `entry_policy` roots; real subdirectories that contain links are
///   re-created the same way (depth <= 3), others are mounted whole.
///   `PRIVATE_CONFIG_ENTRIES` and anything that is not a regular file or a
///   directory (sockets, fifos) are left out;
/// * anything else: refused (`Err`).
pub fn config_dir_ops(
    host: &str,
    dest: &str,
    dir_policy: &LinkPolicy,
    entry_policy: &LinkPolicy,
) -> Result<Vec<Op>, String> {
    if util::lstat(host).is_none() {
        return Ok(Vec::new());
    }
    let Some(real) = util::realpath(host) else {
        return Ok(Vec::new());
    };
    if !util::is_dir(&real) {
        return Err(format!("{} is not a directory", host));
    }
    if dir_policy.store_root(&real).is_some() {
        return Ok(vec![Op::Bind(real, dest.to_string())]);
    }
    if !dir_policy.allows(&real) {
        return Err(format!(
            "{} resolves to {}, outside the store and the configuration and theme directories",
            host, real
        ));
    }
    let policy = entry_policy.with_root(&real);
    let mut ops = vec![Op::Tmpfs(dest.to_string())];
    let mut budget = MAX_CONFIG_MOUNTS;
    recreate(&real, dest, &policy, 0, &mut budget, &mut ops);
    ops.push(Op::RemountRo(dest.to_string()));
    Ok(ops)
}

fn recreate(dir: &str, dest: &str, policy: &LinkPolicy, depth: u32, budget: &mut usize, ops: &mut Vec<Op>) {
    for name in sorted_names(dir) {
        if depth == 0 && PRIVATE_CONFIG_ENTRIES.contains(&name.as_str()) {
            continue;
        }
        let p = format!("{}/{}", dir, name);
        let d = format!("{}/{}", dest, name);
        let src = if is_symlink(&p) {
            let Some(r) = util::realpath(&p) else { continue };
            if !policy.allows(&r) {
                crate::warn(&format!(
                    "host theming: not mounting {}: the link leads to {}, outside the store and the theme directories",
                    p, r
                ));
                continue;
            }
            r
        } else {
            if util::is_dir(&p) && depth < MAX_DEPTH && has_symlink_below(&p) {
                ops.push(Op::Dir(d.clone()));
                recreate(&p, &d, policy, depth + 1, budget, ops);
                continue;
            }
            p
        };
        if !(util::is_dir(&src) || util::is_regular(&src)) {
            continue;
        }
        if *budget == 0 {
            crate::warn(&format!(
                "host theming: more than {} entries below {}; the rest is not mounted",
                MAX_CONFIG_MOUNTS, dir
            ));
            return;
        }
        *budget -= 1;
        ops.push(Op::Bind(src, d));
    }
}

/// A host configuration file (e.g. `~/.config/kdeglobals`): its realpath if
/// it is a regular file in the store or below one of the policy's roots.
pub fn config_file(host: &str, policy: &LinkPolicy) -> Option<String> {
    util::lstat(host)?;
    let real = util::realpath(host)?;
    if !util::is_regular(&real) {
        return None;
    }
    if !policy.allows(&real) {
        crate::warn(&format!(
            "host theming: not mounting {}: it resolves to {}, outside the store and the configuration directory",
            host, real
        ));
        return None;
    }
    Some(real)
}

/// True if `src` is one of `guard` (e.g. the runtime directory), below one
/// or above one: host theming never mounts anything from there, whatever a
/// theme directory's links say (the exports' runtime-dir guard, for theming).
pub fn guarded(src: &str, guard: &[String]) -> bool {
    guard
        .iter()
        .any(|g| util::has_path_prefix(src, g) || util::has_path_prefix(g, src))
}

/// Open a checked mount source outside the store (a realpath below one of
/// the user's theme or configuration directories) for `--ro-bind-fd`.
///
/// A path bind would be resolved again by bwrap, later: an app that may
/// write one of these directories could swap an entry for a symlink to any
/// host path (the session bus socket's directory) between the check and the
/// mount. The fd is opened without following any symlink, so it is the
/// file at the checked path or nothing; it must be a directory or a regular
/// file. bwrap mounts that very file and checks it did.
pub fn open_source(src: &str) -> Result<std::os::fd::OwnedFd, String> {
    use std::os::fd::AsRawFd;
    let fd = util::open_no_symlinks(src, libc::O_PATH).map_err(|e| format!("{}: {}", src, e))?;
    let st = util::fstat(fd.as_raw_fd()).ok_or_else(|| format!("{}: fstat failed", src))?;
    if util::is_type(&st, libc::S_IFDIR) || util::is_type(&st, libc::S_IFREG) {
        Ok(fd)
    } else {
        Err(format!("{} is no longer a directory or regular file", src))
    }
}

/// A store file named by a toolkit configuration (a colour scheme, a style
/// sheet): `(store root, realpath)` if `p` resolves to a regular file in a
/// store path that `deny` does not refuse. `deny` refuses the store paths
/// of the host's Nix profiles and of the system and its /etc tree: their
/// closures list the host's packages and configuration (which can hold
/// secrets), and a profile is never bound (architecture.md 6.4).
/// Directories are never taken: a directory a profile merged lies in the
/// profile's own store path.
pub fn store_file(p: &str, policy: &LinkPolicy, deny: &dyn Fn(&str) -> bool) -> Option<(String, String)> {
    let real = util::realpath(p)?;
    let root = policy.store_root(&real)?;
    if deny(&root) || !util::is_regular(&real) {
        return None;
    }
    Some((root, real))
}

/// Where the file `path` (below a mount of `ops`) comes from on the host:
/// the source of the bind at `path` or of a bind of a directory above it.
pub fn source_of(ops: &[Op], path: &str) -> Option<String> {
    ops.iter().rev().find_map(|op| match op {
        Op::Bind(s, d) if d == path => Some(s.clone()),
        Op::Bind(s, d) => path
            .strip_prefix(d.as_str())
            .filter(|r| r.starts_with('/'))
            .map(|r| format!("{}{}", s, r)),
        _ => None,
    })
}

/// True if a filesystem grant already brings the host's
/// `$XDG_CONFIG_HOME/<name>` (or something below it) into the app's
/// `$XDG_CONFIG_HOME` (Flatpak's `xdg-config/<path>` rule); host theming
/// then leaves that directory to the grant.
pub fn granted_config_dir(filesystems: &[(String, bool)], name: &str) -> bool {
    filesystems.iter().any(|(fs, on)| {
        *on && fs
            .split(':')
            .next()
            .and_then(|f| f.strip_prefix("xdg-config/"))
            .map(|rest| rest == name || rest.starts_with(&format!("{}/", name)))
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Tmp(String);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-theming-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d.canonicalize().unwrap().to_str().unwrap().to_string())
    }
    fn mkdir(p: &str) {
        std::fs::create_dir_all(p).unwrap();
    }
    fn write(p: &str, s: &str) {
        std::fs::write(p, s).unwrap();
    }
    fn policy(store: &str, roots: &[&str]) -> LinkPolicy {
        LinkPolicy {
            store: store.into(),
            roots: roots.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn store_roots_and_policy() {
        let p = LinkPolicy::new(vec!["/home/u/.themes".into()]);
        let h = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-adw-gtk3-6.5";
        assert_eq!(p.store_root(&format!("{}/share/themes", h)).as_deref(), Some(h));
        assert_eq!(p.store_root("/nix/store"), None);
        assert_eq!(p.store_root("/nix/store/.links/x"), None);
        assert_eq!(p.store_root("/nix/store/not-a-store-path"), None);
        assert_eq!(p.store_root(&h.replace("/nix/store/", "/nix/storeX/")), None);
        assert!(p.allows(h));
        assert!(p.allows("/home/u/.themes/X/gtk-3.0"));
        assert!(!p.allows("/home/u/.themesX"));
        assert!(!p.allows("/home/u/.ssh/id_ed25519"));
        assert!(!p.allows("/etc/passwd"));
        assert!(!valid_name(".git") && !valid_name("") && valid_name("adw-gtk3-dark"));
    }

    #[test]
    fn profile_entries_one_package_each() {
        let t = tmp("prof");
        let store = format!("{}/store", t.0);
        // a theme package, a profile linking to it, a merged theme in the profile
        mkdir(&format!("{}/pkg/share/themes/Pkg/gtk-3.0", store));
        mkdir(&format!("{}/profile/share/themes/Merged/gtk-3.0", store));
        symlink(
            format!("{}/pkg/share/themes/Pkg", store),
            format!("{}/profile/share/themes/Pkg", store),
        )
        .unwrap();
        // a link out of the store and a hidden entry
        mkdir(&format!("{}/outside/Evil", t.0));
        symlink(
            format!("{}/outside/Evil", t.0),
            format!("{}/profile/share/themes/Evil", store),
        )
        .unwrap();
        symlink(
            format!("{}/pkg/share/themes/Pkg", store),
            format!("{}/profile/share/themes/.hidden", store),
        )
        .unwrap();
        let pol = policy(&store, &[]);
        let v = profile_entries(&format!("{}/profile/share", store), "themes", &pol, |_, _| true);
        assert_eq!(v, vec![("Pkg".to_string(), format!("{}/pkg/share/themes/Pkg", store))]);
        // a profile outside the store is never read
        assert!(profile_entries(&format!("{}/outside", t.0), "themes", &pol, |_, _| true).is_empty());
    }

    #[test]
    fn home_entries_refuse_foreign_links() {
        let t = tmp("home");
        let store = format!("{}/store", t.0);
        let themes = format!("{}/home/.themes", t.0);
        mkdir(&format!("{}/Local/gtk-3.0", themes));
        mkdir(&format!("{}/pkg/share/themes/FromStore/gtk-3.0", store));
        symlink(
            format!("{}/pkg/share/themes/FromStore", store),
            format!("{}/FromStore", themes),
        )
        .unwrap();
        mkdir(&format!("{}/home/.ssh", t.0));
        symlink(format!("{}/home/.ssh", t.0), format!("{}/Ssh", themes)).unwrap();
        mkdir(&format!("{}/home/.local/share/themes/Other", t.0));
        symlink(
            format!("{}/home/.local/share/themes/Other", t.0),
            format!("{}/Other", themes),
        )
        .unwrap();
        write(&format!("{}/file", themes), "x");
        let pol = policy(&store, &[&themes, &format!("{}/home/.local/share/themes", t.0)]);
        let v = home_entries(&themes, &pol, Entry::Dir);
        let names: Vec<&str> = v.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, vec!["FromStore", "Local", "Other"]);
        assert_eq!(v[0].1, format!("{}/pkg/share/themes/FromStore", store));
        // the directory itself linked somewhere else
        symlink(format!("{}/home/.ssh", t.0), format!("{}/home/.icons", t.0)).unwrap();
        assert!(home_entries(&format!("{}/home/.icons", t.0), &pol, Entry::Dir).is_empty());
        // colour schemes are files; other files and directories are not
        let cs = format!("{}/home/.local/share/color-schemes", t.0);
        mkdir(&format!("{}/Dir.colors", cs));
        write(&format!("{}/Mine.colors", cs), "[Colors:Window]\n");
        write(&format!("{}/notes.txt", cs), "x");
        symlink(format!("{}/home/.ssh", t.0), format!("{}/Ssh.colors", cs)).unwrap();
        let pol = pol.with_root(&cs);
        let v = home_entries(&cs, &pol, Entry::ColorScheme);
        assert_eq!(v, vec![("Mine.colors".to_string(), format!("{}/Mine.colors", cs))]);
    }

    #[test]
    fn config_dir_store_link_is_bound_whole() {
        let t = tmp("cfgstore");
        let store = format!("{}/store", t.0);
        mkdir(&format!("{}/hm-gtk4", store));
        write(
            &format!("{}/hm-gtk4/gtk.css", store),
            "@define-color window_bg_color #ff00ff;",
        );
        mkdir(&format!("{}/home/.config", t.0));
        symlink(format!("{}/hm-gtk4", store), format!("{}/home/.config/gtk-4.0", t.0)).unwrap();
        let cfg = policy(&store, &[&format!("{}/home/.config", t.0)]);
        let ops = config_dir_ops(
            &format!("{}/home/.config/gtk-4.0", t.0),
            "/d",
            &cfg,
            &policy(&store, &[]),
        )
        .unwrap();
        assert_eq!(ops, vec![Op::Bind(format!("{}/hm-gtk4", store), "/d".into())]);
        // missing: nothing
        assert_eq!(
            config_dir_ops(&format!("{}/home/.config/gtk-3.0", t.0), "/d", &cfg, &cfg).unwrap(),
            vec![]
        );
    }

    #[test]
    fn config_dir_entries_are_resolved_and_checked() {
        let t = tmp("cfg");
        let store = format!("{}/store", t.0);
        let home = format!("{}/home", t.0);
        let dir = format!("{}/.config/gtk-4.0", home);
        mkdir(&dir);
        // HM-style per-file link (two hops through the store)
        mkdir(&format!("{}/hm-files/.config/gtk-4.0", store));
        write(&format!("{}/css", store), "x");
        symlink(
            format!("{}/css", store),
            format!("{}/hm-files/.config/gtk-4.0/gtk.css", store),
        )
        .unwrap();
        symlink(
            format!("{}/hm-files/.config/gtk-4.0/gtk.css", store),
            format!("{}/gtk.css", dir),
        )
        .unwrap();
        // installer-style link into ~/.themes, a real file, private state
        mkdir(&format!("{}/.themes/T/gtk-4.0/assets", home));
        symlink(format!("{}/.themes/T/gtk-4.0/assets", home), format!("{}/assets", dir)).unwrap();
        write(&format!("{}/settings.ini", dir), "[Settings]\n");
        write(&format!("{}/bookmarks", dir), "file:///home/u/secret\n");
        // refused: a link to a secret, a dangling link
        write(&format!("{}/secret", home), "s");
        symlink(format!("{}/secret", home), format!("{}/colors.css", dir)).unwrap();
        symlink(format!("{}/missing", home), format!("{}/gone.css", dir)).unwrap();
        // a real subdirectory with a store link inside, and one without links
        mkdir(&format!("{}/sub", dir));
        symlink(format!("{}/css", store), format!("{}/sub/a.css", dir)).unwrap();
        mkdir(&format!("{}/plain", dir));
        write(&format!("{}/plain/b.css", dir), "y");

        let cfg = policy(&store, &[&format!("{}/.config", home)]);
        let ent = policy(&store, &[&format!("{}/.themes", home)]);
        let ops = config_dir_ops(&dir, "/s/gtk-4.0", &cfg, &ent).unwrap();
        assert_eq!(
            ops,
            vec![
                Op::Tmpfs("/s/gtk-4.0".into()),
                Op::Bind(format!("{}/.themes/T/gtk-4.0/assets", home), "/s/gtk-4.0/assets".into()),
                Op::Bind(format!("{}/css", store), "/s/gtk-4.0/gtk.css".into()),
                Op::Bind(format!("{}/plain", dir), "/s/gtk-4.0/plain".into()),
                Op::Bind(format!("{}/settings.ini", dir), "/s/gtk-4.0/settings.ini".into()),
                Op::Dir("/s/gtk-4.0/sub".into()),
                Op::Bind(format!("{}/css", store), "/s/gtk-4.0/sub/a.css".into()),
                Op::RemountRo("/s/gtk-4.0".into()),
            ]
        );
        // the directory itself pointing outside the allowed places
        let elsewhere = format!("{}/elsewhere/gtk-3.0", t.0);
        mkdir(&elsewhere);
        symlink(&elsewhere, format!("{}/.config/gtk-3.0", home)).unwrap();
        assert!(config_dir_ops(&format!("{}/.config/gtk-3.0", home), "/s/gtk-3.0", &cfg, &ent).is_err());
    }

    /// Security review F1: a checked source is opened without following
    /// any symlink, and only as a directory or a regular file.
    #[test]
    fn open_source_follows_no_links() {
        use std::os::unix::net::UnixListener;
        let t = tmp("open");
        mkdir(&format!("{}/themes/X", t.0));
        write(&format!("{}/themes/f.colors", t.0), "x");
        mkdir(&format!("{}/secret", t.0));
        assert!(open_source(&format!("{}/themes/X", t.0)).is_ok());
        assert!(open_source(&format!("{}/themes/f.colors", t.0)).is_ok());
        // the entry, or a directory above it, swapped for a link
        symlink(format!("{}/secret", t.0), format!("{}/themes/L", t.0)).unwrap();
        assert!(open_source(&format!("{}/themes/L", t.0)).is_err());
        symlink(format!("{}/themes", t.0), format!("{}/link", t.0)).unwrap();
        assert!(open_source(&format!("{}/link/X", t.0)).is_err());
        // a socket, a relative or unnormalised path
        let _l = UnixListener::bind(format!("{}/themes/bus", t.0)).unwrap();
        assert!(open_source(&format!("{}/themes/bus", t.0)).is_err());
        assert!(open_source("themes/X").is_err());
        assert!(open_source(&format!("{}/themes/../secret", t.0)).is_err());
        // the runtime-dir guard: in, below or above
        let g = vec!["/run/user/1000".to_string()];
        assert!(guarded("/run/user/1000", &g) && guarded("/run/user/1000/systemd", &g) && guarded("/run", &g));
        assert!(!guarded("/run/user/10000", &g) && !guarded("/home/u/.themes/X", &g));
    }

    /// Security review F3: a path in a configuration brings in a regular
    /// file of a store path, never a profile, the system or a directory.
    #[test]
    fn store_files_named_by_configuration() {
        let t = tmp("storefile");
        let store = format!("{}/store", t.0);
        mkdir(&format!("{}/scheme/share/colors", store));
        write(&format!("{}/scheme/share/colors/a.conf", store), "[ColorScheme]\n");
        // a profile: a merged directory and a file of its own
        mkdir(&format!("{}/profile/share/colors", store));
        write(&format!("{}/profile/manifest.json", store), "{}");
        symlink(
            format!("{}/scheme/share/colors/a.conf", store),
            format!("{}/profile/share/colors/a.conf", store),
        )
        .unwrap();
        mkdir(&format!("{}/system/sw", store));
        write(&format!("{}/system/nixos-version", store), "x");
        write(&format!("{}/home-secret", t.0), "s");
        let pol = policy(&store, &[]);
        let deny_set: std::collections::BTreeSet<String> = [format!("{}/system", store)].into();
        let deny = |r: &str| deny_set.contains(r) || r.ends_with("/profile");
        // through the profile to the package's file: that package
        assert_eq!(
            store_file(&format!("{}/profile/share/colors/a.conf", store), &pol, &deny),
            Some((
                format!("{}/scheme", store),
                format!("{}/scheme/share/colors/a.conf", store)
            ))
        );
        // the profile's own directory, a file of the system, a directory
        assert_eq!(
            store_file(&format!("{}/profile/share/colors", store), &pol, &deny),
            None
        );
        assert_eq!(
            store_file(&format!("{}/profile/manifest.json", store), &pol, &deny),
            None
        );
        assert_eq!(
            store_file(&format!("{}/system/nixos-version", store), &pol, &deny),
            None
        );
        assert_eq!(store_file(&format!("{}/system/sw", store), &pol, &deny), None);
        assert_eq!(store_file(&format!("{}/scheme/share", store), &pol, &deny), None);
        // outside the store
        assert_eq!(store_file(&format!("{}/home-secret", t.0), &pol, &deny), None);
    }

    #[test]
    fn config_files_and_sources() {
        let t = tmp("file");
        let store = format!("{}/store", t.0);
        let cfgdir = format!("{}/.config", t.0);
        mkdir(&cfgdir);
        mkdir(&store);
        write(&format!("{}/kdeglobals-x", store), "[General]\n");
        symlink(format!("{}/kdeglobals-x", store), format!("{}/kdeglobals", cfgdir)).unwrap();
        let pol = policy(&store, &[&cfgdir]);
        assert_eq!(
            config_file(&format!("{}/kdeglobals", cfgdir), &pol),
            Some(format!("{}/kdeglobals-x", store))
        );
        write(&format!("{}/secret", t.0), "s");
        symlink(format!("{}/secret", t.0), format!("{}/kdeglobals2", cfgdir)).unwrap();
        assert_eq!(config_file(&format!("{}/kdeglobals2", cfgdir), &pol), None);
        assert_eq!(config_file(&format!("{}/missing", cfgdir), &pol), None);

        let ops = vec![
            Op::Tmpfs("/d".into()),
            Op::Bind("/h/qt5ct.conf".into(), "/d/qt5ct.conf".into()),
            Op::Bind("/nix/store/x-colors".into(), "/d/colors".into()),
        ];
        assert_eq!(source_of(&ops, "/d/qt5ct.conf").as_deref(), Some("/h/qt5ct.conf"));
        assert_eq!(
            source_of(&ops, "/d/colors/a.conf").as_deref(),
            Some("/nix/store/x-colors/a.conf")
        );
        assert_eq!(source_of(&ops, "/d/colorsX"), None);
        assert_eq!(source_of(&ops, "/d/missing.conf"), None);

        let fs = |v: &[(&str, bool)]| v.iter().map(|(a, b)| (a.to_string(), *b)).collect::<Vec<_>>();
        assert!(granted_config_dir(&fs(&[("xdg-config/gtk-3.0", true)]), "gtk-3.0"));
        assert!(granted_config_dir(
            &fs(&[("xdg-config/gtk-3.0/bookmarks", true)]),
            "gtk-3.0"
        ));
        assert!(!granted_config_dir(&fs(&[("xdg-config/gtk-3.0", false)]), "gtk-3.0"));
        assert!(!granted_config_dir(&fs(&[("xdg-config/gtk-3.0x", true)]), "gtk-3.0"));
        assert!(!granted_config_dir(&fs(&[("xdg-config", true)]), "gtk-4.0"));
    }
}
