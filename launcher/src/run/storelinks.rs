// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Read-only binds of host paths with symlinks into the store
//! (`extraBinds`, cli `binds`; architecture.md 6.11).
//!
//! A NixOS `environment.etc` directory is a real directory of links to
//! `/etc/static/...`, which lead into the store through `/etc/static`. Inside
//! the sandbox neither `/etc/static` nor the store paths behind it exist, so a
//! plain bind shows the app dangling links and it silently reads nothing. Such
//! a directory is re-created on a read-only tmpfs instead: a link that leads to
//! a store path becomes a link to its realpath, and that store path is bound
//! with its closure; every other entry is mounted, or linked, as on the host.
//! A bound path that resolves into the store itself (a file or directory
//! linked to the store) keeps its plain bind and gets its store path's
//! closure, so the store paths it names or links to resolve as well.
//!
//! A link is followed only through paths no user process can change: the
//! store, and outside it directories owned by root that neither group nor
//! others may write, and symlinks owned by root. A directory in the home is
//! never walked: an app that can write there could choose the store paths
//! bound into another sandbox. Store paths that `deny` refuses (the host's
//! Nix profiles, the system and its /etc tree: their closures list the host's
//! packages and configuration) are never bound, and neither is any store path
//! whose closure holds one (a NixOS `/etc` entry such as a unit or a D-Bus
//! configuration names the system's package set): such a link stays as on
//! the host, and a bound path that resolves into one keeps its plain bind.

use std::collections::BTreeSet;

use crate::util;

const STORE_DIR: &str = "/nix/store";
/// Mount operations one bind may become; above, the plain bind is kept.
const MAX_OPS: usize = 256;
/// Entries looked at below one bound directory.
const MAX_SCAN: usize = 4096;
/// Depth of real subdirectories that are re-created entry by entry.
const MAX_DEPTH: u32 = 3;
/// Symlinks followed while resolving one path (`MAXSYMLINKS`).
const MAX_LINKS: u32 = 40;

/// A mount in the sandbox, in bwrap order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// `--tmpfs`
    Tmpfs(String),
    /// `--dir`
    Dir(String),
    /// `--ro-bind-try src dest`
    Bind(String, String),
    /// `--symlink target dest`
    Symlink(String, String),
    /// `--remount-ro`
    RemountRo(String),
}

impl Op {
    pub fn args(&self) -> Vec<&str> {
        match self {
            Op::Tmpfs(d) => vec!["--tmpfs", d],
            Op::Dir(d) => vec!["--dir", d],
            // -try: an entry removed since the scan is left out, as a
            // plain bind of the directory would not show it either
            Op::Bind(s, d) => vec!["--ro-bind-try", s, d],
            Op::Symlink(t, d) => vec!["--symlink", t, d],
            Op::RemountRo(d) => vec!["--remount-ro", d],
        }
    }
}

/// What a read-only bind of a host path needs.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Store paths to bind: the closures of the store roots the bind needs.
    pub store_paths: BTreeSet<String>,
    /// Mounts that replace the plain bind (`None`: the plain bind).
    pub ops: Option<Vec<Op>>,
}

/// The host store as `plan` sees it.
pub struct Store<'a> {
    /// The closure of a store root (it contains the root).
    pub closure: &'a dyn Fn(&str) -> Vec<String>,
    /// Store roots that may neither be bound nor be in a bound closure.
    pub deny: &'a dyn Fn(&str) -> bool,
}

/// Who may change a path that a link is followed through: its owner must be
/// `uid` and neither group nor others may write it (a link has no mode of its
/// own; an ACL that lets somebody write shows as the group's bit). Paths
/// outside `below` are not checked (tests use their own directory and uid;
/// the launcher uses `Trust::system()`).
pub struct Trust {
    pub uid: u32,
    pub below: String,
}

impl Trust {
    pub fn system() -> Self {
        Trust {
            uid: 0,
            below: "/".into(),
        }
    }

    fn ok(&self, path: &str, st: &libc::stat) -> bool {
        if path == STORE_DIR || util::store_root(path).is_some() || !util::has_path_prefix(path, &self.below) {
            return true;
        }
        st.st_uid == self.uid && (util::is_type(st, libc::S_IFLNK) || st.st_mode & 0o022 == 0)
    }
}

fn push_components(todo: &mut Vec<String>, path: &str) {
    for c in path.rsplit('/').filter(|c| !c.is_empty() && *c != ".") {
        todo.push(c.to_string());
    }
}

/// Why `resolve_checked` has no path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unresolved {
    /// Somebody else can change this file, directory or link on the way.
    Untrusted(String),
    /// It leads nowhere.
    Missing,
}

/// `realpath(path)` if every directory and symlink on the way is trusted
/// (`Trust::ok`); `None` if one is not, or if the path does not exist.
pub fn resolve(path: &str, trust: &Trust) -> Option<String> {
    match resolve_checked(path, trust) {
        Ok(real) => Some(real),
        Err(Unresolved::Missing) => None,
        Err(Unresolved::Untrusted(at)) => {
            crate::debug(&format!("bind {}: not following links through {}", path, at));
            None
        }
    }
}

/// `resolve`, with the reason when there is no path.
pub fn resolve_checked(path: &str, trust: &Trust) -> Result<String, Unresolved> {
    let lstat = |p: &str| util::lstat(p).ok_or(Unresolved::Missing);
    if !path.starts_with('/') {
        return Err(Unresolved::Missing);
    }
    if !trust.ok("/", &lstat("/")?) {
        return Err(Unresolved::Untrusted("/".into()));
    }
    let mut todo = Vec::new();
    push_components(&mut todo, path);
    let mut cur = String::new();
    let mut links = 0;
    while let Some(c) = todo.pop() {
        if c == ".." {
            if !cur.is_empty() {
                cur = util::dirname(&cur);
                if cur == "/" {
                    cur.clear();
                }
            }
            continue;
        }
        let next = format!("{}/{}", cur, c);
        let st = lstat(&next)?;
        if !trust.ok(&next, &st) {
            return Err(Unresolved::Untrusted(next));
        }
        if util::is_type(&st, libc::S_IFLNK) {
            links += 1;
            if links > MAX_LINKS {
                return Err(Unresolved::Missing);
            }
            let target = util::readlink(&next).ok_or(Unresolved::Missing)?;
            if target.starts_with('/') {
                cur.clear();
            }
            push_components(&mut todo, &target);
            continue;
        }
        if !todo.is_empty() && !util::is_type(&st, libc::S_IFDIR) {
            return Err(Unresolved::Missing);
        }
        cur = next;
    }
    Ok(if cur.is_empty() { "/".into() } else { cur })
}

/// The mounts for a read-only bind of the host path `src` at `dest`.
pub fn plan(src: &str, dest: &str, trust: &Trust, store: &Store) -> Plan {
    let mut plan = Plan::default();
    let Some(real) = resolve(src, trust) else {
        return plan;
    };
    let mut w = Walk::new(trust, store);
    if let Some(root) = util::store_root(&real) {
        // bwrap binds the realpath; its closure holds what it links to.
        // Into a refused root (a path in a profile or the system's package
        // set) nothing is walked: its links would bring in the packages.
        if w.admit(&root) {
            plan.store_paths = w.paths;
        } else {
            crate::warn(&format!(
                "bind {}: resolves into {}, a host profile or system store path or one whose \
                 closure holds one. Bound without its closure, its links into the store may not \
                 resolve in the sandbox",
                src, root
            ));
        }
        return plan;
    }
    if !util::is_dir(&real) {
        return plan;
    }
    let Some((ops, found)) = w.dir(&real, dest, 0) else {
        return plan;
    };
    if !w.refused.is_empty() {
        crate::warn(&format!(
            "bind {}: links into {} are left as on the host (they do not resolve in the \
             sandbox): each is a host profile or system store path or its closure holds one",
            src,
            w.refused.iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if !found {
        return plan;
    }
    if ops.len() + 2 > MAX_OPS {
        w.incomplete = Some(format!("more than {} mounts", MAX_OPS));
    }
    if let Some(why) = &w.incomplete {
        crate::warn(&format!(
            "bind {}: not re-created ({}). Its links into the store may not resolve in the sandbox",
            src, why
        ));
        return plan;
    }
    let mut all = vec![Op::Tmpfs(dest.to_string())];
    all.extend(ops);
    all.push(Op::RemountRo(dest.to_string()));
    plan.store_paths = w.paths;
    plan.ops = Some(all);
    plan
}

/// The store paths to bind for the store roots `roots`, each with its
/// closure, and the roots that may not be (`Store::deny`).
pub fn closures(roots: &BTreeSet<String>, trust: &Trust, store: &Store) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut w = Walk::new(trust, store);
    for r in roots {
        w.admit(r);
    }
    (w.paths, w.refused)
}

struct Walk<'a> {
    trust: &'a Trust,
    store: &'a Store<'a>,
    /// Store roots that may be bound, and those that may not.
    allowed: BTreeSet<String>,
    refused: BTreeSet<String>,
    /// The closures of `allowed`.
    paths: BTreeSet<String>,
    scanned: usize,
    /// Why the directory cannot be re-created as on the host.
    incomplete: Option<String>,
}

impl<'a> Walk<'a> {
    fn new(trust: &'a Trust, store: &'a Store<'a>) -> Self {
        Walk {
            trust,
            store,
            allowed: BTreeSet::new(),
            refused: BTreeSet::new(),
            paths: BTreeSet::new(),
            scanned: 0,
            incomplete: None,
        }
    }

    /// Whether the store root `root` and its closure may be bound (the
    /// closure is then in `paths`).
    fn admit(&mut self, root: &str) -> bool {
        if self.allowed.contains(root) {
            return true;
        }
        if self.refused.contains(root) {
            return false;
        }
        let deny = self.store.deny;
        let closure = (self.store.closure)(root);
        if let Some(d) = std::iter::once(root)
            .chain(closure.iter().map(String::as_str))
            .find(|p| deny(p))
        {
            crate::debug(&format!("bind: {} is not bound: its closure holds {}", root, d));
            self.refused.insert(root.to_string());
            return false;
        }
        self.paths.insert(root.to_string());
        self.paths.extend(closure);
        self.allowed.insert(root.to_string());
        true
    }

    /// Mounts that re-create the trusted real directory `dir` at `dest`
    /// (below a tmpfs), and whether a link below it leads into the store;
    /// `None` if `dir` cannot be listed.
    fn dir(&mut self, dir: &str, dest: &str, depth: u32) -> Option<(Vec<Op>, bool)> {
        let mut ops = Vec::new();
        let mut found = false;
        let rd = std::fs::read_dir(dir).ok()?;
        let mut names = Vec::new();
        for e in rd {
            match e.map(|e| e.file_name().into_string()) {
                Ok(Ok(n)) => names.push(n),
                Ok(Err(_)) => self.incomplete = Some(format!("a name in {} is not UTF-8", dir)),
                Err(e) => self.incomplete = Some(format!("cannot list {}: {}", dir, e)),
            }
        }
        names.sort();
        for name in names {
            self.scanned += 1;
            if self.scanned > MAX_SCAN {
                self.incomplete = Some(format!("more than {} entries", MAX_SCAN));
                break;
            }
            let p = format!("{}/{}", dir, name);
            let d = format!("{}/{}", dest, name);
            let Some(st) = util::lstat(&p) else { continue };
            if util::is_type(&st, libc::S_IFLNK) {
                if let Some(real) = self.store_target(&p) {
                    found = true;
                    ops.push(Op::Symlink(real, d));
                } else if let Some(t) = util::readlink(&p) {
                    ops.push(Op::Symlink(t, d));
                }
            } else if util::is_type(&st, libc::S_IFDIR) && depth < MAX_DEPTH && self.trust.ok(&p, &st) {
                // an unreadable subdirectory is bound as it is
                match self.dir(&p, &d, depth + 1) {
                    Some((sub, true)) => {
                        found = true;
                        ops.push(Op::Dir(d));
                        ops.extend(sub);
                    }
                    _ => ops.push(Op::Bind(p, d)),
                }
            } else {
                ops.push(Op::Bind(p, d));
            }
        }
        Some((ops, found))
    }

    /// The realpath of the link `link` if it leads into a store path that
    /// may be bound (its closure is then in `paths`).
    fn store_target(&mut self, link: &str) -> Option<String> {
        let real = resolve(link, self.trust)?;
        let root = util::store_root(&real)?;
        if !self.admit(&root) {
            crate::debug(&format!("bind: link {} leads into {}, which is not bound", link, root));
            return None;
        }
        Some(real)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Tmp(String);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tmpdir(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-storelinks-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        Tmp(d.canonicalize().unwrap().to_str().unwrap().to_string())
    }

    fn mkdir(p: &str) {
        std::fs::create_dir(p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Trust the test's own directory and user.
    fn trust(below: &str) -> Trust {
        // SAFETY: geteuid cannot fail.
        Trust {
            uid: unsafe { libc::geteuid() },
            below: below.into(),
        }
    }

    /// Two existing store roots that are directories with a regular file
    /// inside (cargo test in the Nix sandbox sees its inputs; a dev shell
    /// sees the whole store): `(root, file)`.
    pub(crate) fn store_files() -> Vec<(String, String)> {
        let mut roots: Vec<String> = std::fs::read_dir(STORE_DIR)
            .map(|rd| {
                rd.flatten()
                    .map(|e| format!("{}/{}", STORE_DIR, e.file_name().to_string_lossy()))
                    .filter(|p| util::is_store_root(p))
                    .collect()
            })
            .unwrap_or_default();
        roots.sort();
        let mut v = Vec::new();
        for r in roots {
            let st = util::lstat(&r);
            if !st.is_some_and(|s| util::is_type(&s, libc::S_IFDIR)) {
                continue;
            }
            let file = std::fs::read_dir(&r).ok().and_then(|rd| {
                rd.flatten()
                    .map(|e| format!("{}/{}", r, e.file_name().to_string_lossy()))
                    .find(|p| util::lstat(p).is_some_and(|s| util::is_type(&s, libc::S_IFREG)))
            });
            if let Some(f) = file {
                v.push((r, f));
                if v.len() == 2 {
                    break;
                }
            }
        }
        v
    }

    fn own(r: &str) -> Vec<String> {
        vec![r.to_string()]
    }

    fn no_deny(_: &str) -> bool {
        false
    }

    /// A store whose closures are the roots alone, nothing denied.
    const OPEN: Store = Store {
        closure: &own,
        deny: &no_deny,
    };

    #[test]
    fn resolve_follows_trusted_links_only() {
        let t = tmpdir("resolve");
        let d = &t.0;
        mkdir(&format!("{}/static", d));
        std::fs::write(format!("{}/static/f", d), "x").unwrap();
        symlink(format!("{}/static", d), format!("{}/static-link", d)).unwrap();
        symlink(format!("{}/static-link/f", d), format!("{}/a", d)).unwrap();
        symlink("static/f", format!("{}/rel", d)).unwrap();
        let tr = trust(d);
        let want = format!("{}/static/f", d);
        assert_eq!(resolve(&format!("{}/a", d), &tr).as_deref(), Some(want.as_str()));
        assert_eq!(resolve(&format!("{}/rel", d), &tr).as_deref(), Some(want.as_str()));
        assert_eq!(
            resolve(&format!("{}/static/../a", d), &tr).as_deref(),
            Some(want.as_str())
        );
        // a directory others may write is not passed through
        std::fs::set_permissions(format!("{}/static", d), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(resolve(&format!("{}/a", d), &tr), None);
        std::fs::set_permissions(format!("{}/static", d), std::fs::Permissions::from_mode(0o755)).unwrap();
        // nor anything owned by another user
        let other = Trust {
            uid: trust(d).uid.wrapping_add(1),
            below: d.clone(),
        };
        assert_eq!(resolve(&format!("{}/a", d), &other), None);
        // dangling links and loops resolve to nothing
        symlink(format!("{}/missing", d), format!("{}/dangling", d)).unwrap();
        assert_eq!(resolve(&format!("{}/dangling", d), &tr), None);
        symlink(format!("{}/loop", d), format!("{}/loop", d)).unwrap();
        assert_eq!(resolve(&format!("{}/loop", d), &tr), None);
        // the launcher trusts only root outside the store
        // SAFETY: geteuid cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            assert_eq!(resolve(&format!("{}/a", d), &Trust::system()), None);
        }
    }

    #[test]
    fn etc_style_directory_is_recreated_with_store_links() {
        let stores = store_files();
        let Some((root, file)) = stores.first().cloned() else {
            crate::test_skip("no file in /nix/store");
            return;
        };
        let t = tmpdir("etc");
        let d = &t.0;
        // static/ stands for /etc/static: links into the store
        mkdir(&format!("{}/static", d));
        mkdir(&format!("{}/static/app", d));
        symlink(&file, format!("{}/static/app/policies.json", d)).unwrap();
        symlink(&root, format!("{}/static/app/dir", d)).unwrap();
        // etc/app: links to static/, a real file, a real subdirectory with a
        // link, one with none, a link elsewhere
        let etc = format!("{}/etc/app", d);
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::set_permissions(format!("{}/etc", d), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&etc, std::fs::Permissions::from_mode(0o755)).unwrap();
        symlink(
            format!("{}/static/app/policies.json", d),
            format!("{}/policies.json", etc),
        )
        .unwrap();
        symlink(format!("{}/static/app/dir", d), format!("{}/dir", etc)).unwrap();
        std::fs::write(format!("{}/local.conf", etc), "y").unwrap();
        mkdir(&format!("{}/sub", etc));
        symlink(&file, format!("{}/sub/f", etc)).unwrap();
        mkdir(&format!("{}/plain", etc));
        symlink("/nonexistent/elsewhere", format!("{}/other", etc)).unwrap();
        let tr = trust(d);
        let p = plan(&etc, "/etc/app", &tr, &OPEN);
        assert_eq!(p.store_paths, BTreeSet::from([root.clone()]));
        let real_file = util::realpath(&file).unwrap();
        let want = vec![
            Op::Tmpfs("/etc/app".into()),
            Op::Symlink(root.clone(), "/etc/app/dir".into()),
            Op::Bind(format!("{}/local.conf", etc), "/etc/app/local.conf".into()),
            Op::Symlink("/nonexistent/elsewhere".into(), "/etc/app/other".into()),
            Op::Bind(format!("{}/plain", etc), "/etc/app/plain".into()),
            Op::Symlink(real_file.clone(), "/etc/app/policies.json".into()),
            Op::Dir("/etc/app/sub".into()),
            Op::Symlink(real_file, "/etc/app/sub/f".into()),
            Op::RemountRo("/etc/app".into()),
        ];
        assert_eq!(p.ops, Some(want));
        // a denied store path is neither bound nor re-created
        let deny = |r: &str| r == root;
        let denied = Store {
            closure: &own,
            deny: &deny,
        };
        assert_eq!(plan(&etc, "/etc/app", &tr, &denied), Plan::default());
        // ... and neither is one whose closure holds a denied store path
        // (an /etc entry naming the system's package set)
        let system = format!("{}/00000000000000000000000000000000-system-path", STORE_DIR);
        let with_system = |r: &str| vec![r.to_string(), system.clone()];
        let in_closure = |r: &str| r == system;
        let names_system = Store {
            closure: &with_system,
            deny: &in_closure,
        };
        assert_eq!(plan(&etc, "/etc/app", &tr, &names_system), Plan::default());
        // ... while an allowed one brings its whole closure
        let p = plan(
            &etc,
            "/etc/app",
            &tr,
            &Store {
                closure: &with_system,
                deny: &no_deny,
            },
        );
        assert_eq!(p.store_paths, BTreeSet::from([root.clone(), system.clone()]));
        // a directory others may write is not walked
        std::fs::set_permissions(&etc, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(plan(&etc, "/etc/app", &tr, &OPEN), Plan::default());
        std::fs::set_permissions(&etc, std::fs::Permissions::from_mode(0o755)).unwrap();
        // ... nor is a link through one followed
        std::fs::set_permissions(format!("{}/static", d), std::fs::Permissions::from_mode(0o777)).unwrap();
        let p = plan(&etc, "/etc/app", &tr, &OPEN);
        let ops = p.ops.unwrap();
        assert!(ops.contains(&Op::Symlink(
            format!("{}/static/app/policies.json", d),
            "/etc/app/policies.json".into()
        )));
        // (sub/f links into the store directly)
        assert_eq!(p.store_paths, BTreeSet::from([root.clone()]));
    }

    #[test]
    fn directory_without_store_links_keeps_the_plain_bind() {
        let t = tmpdir("plain");
        let d = &t.0;
        mkdir(&format!("{}/x", d));
        std::fs::write(format!("{}/x/f", d), "x").unwrap();
        symlink("f", format!("{}/x/g", d)).unwrap();
        assert_eq!(plan(&format!("{}/x", d), "/x", &trust(d), &OPEN), Plan::default());
        // a missing source (optional bind) too
        assert_eq!(plan(&format!("{}/missing", d), "/x", &trust(d), &OPEN), Plan::default());
    }

    #[test]
    fn path_into_the_store_binds_its_closure() {
        let stores = store_files();
        let Some((root, file)) = stores.first().cloned() else {
            crate::test_skip("no file in /nix/store");
            return;
        };
        let t = tmpdir("file");
        let d = &t.0;
        symlink(&file, format!("{}/f", d)).unwrap();
        symlink(&root, format!("{}/dir", d)).unwrap();
        for src in ["f", "dir"] {
            let p = plan(&format!("{}/{}", d, src), "/x", &trust(d), &OPEN);
            assert_eq!(p.store_paths, BTreeSet::from([root.clone()]), "{}", src);
            assert_eq!(p.ops, None);
        }
        // a denied store path is bound as before, without its closure
        let deny = |r: &str| r == root;
        let denied = Store {
            closure: &own,
            deny: &deny,
        };
        for src in ["f", "dir"] {
            assert_eq!(
                plan(&format!("{}/{}", d, src), "/x", &trust(d), &denied),
                Plan::default()
            );
        }
        // so is one whose closure holds a denied store path
        let system = format!("{}/00000000000000000000000000000000-system-path", STORE_DIR);
        let with_system = |r: &str| vec![r.to_string(), system.clone()];
        let in_closure = |r: &str| r == system;
        let names_system = Store {
            closure: &with_system,
            deny: &in_closure,
        };
        for src in ["f", "dir"] {
            assert_eq!(
                plan(&format!("{}/{}", d, src), "/x", &trust(d), &names_system),
                Plan::default()
            );
        }
        // a real file outside the store needs nothing
        std::fs::write(format!("{}/real", d), "x").unwrap();
        assert_eq!(plan(&format!("{}/real", d), "/x", &trust(d), &OPEN), Plan::default());
    }

    #[test]
    fn too_many_entries_keep_the_plain_bind() {
        let stores = store_files();
        let Some((_, file)) = stores.first().cloned() else {
            crate::test_skip("no file in /nix/store");
            return;
        };
        let t = tmpdir("many");
        let d = &t.0;
        mkdir(&format!("{}/x", d));
        for i in 0..MAX_OPS {
            symlink(&file, format!("{}/x/l{}", d, i)).unwrap();
        }
        assert_eq!(plan(&format!("{}/x", d), "/x", &trust(d), &OPEN), Plan::default());
    }

    #[test]
    fn unreadable_subdirectory_is_bound_as_it_is() {
        // SAFETY: geteuid cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            crate::test_skip("root reads a 0700 directory of another mode anyway");
            return;
        }
        let stores = store_files();
        let Some((_, file)) = stores.first().cloned() else {
            crate::test_skip("no file in /nix/store");
            return;
        };
        let t = tmpdir("unreadable");
        let d = &t.0;
        mkdir(&format!("{}/x", d));
        symlink(&file, format!("{}/x/l", d)).unwrap();
        mkdir(&format!("{}/x/closed", d));
        std::fs::set_permissions(format!("{}/x/closed", d), std::fs::Permissions::from_mode(0o000)).unwrap();
        let p = plan(&format!("{}/x", d), "/x", &trust(d), &OPEN);
        std::fs::set_permissions(format!("{}/x/closed", d), std::fs::Permissions::from_mode(0o755)).unwrap();
        let real_file = util::realpath(&file).unwrap();
        assert_eq!(
            p.ops,
            Some(vec![
                Op::Tmpfs("/x".into()),
                Op::Bind(format!("{}/x/closed", d), "/x/closed".into()),
                Op::Symlink(real_file, "/x/l".into()),
                Op::RemountRo("/x".into()),
            ])
        );
    }

    /// Only absolute paths are resolved.
    #[test]
    fn resolve_refuses_relative_paths() {
        let t = tmpdir("relative");
        let tr = trust(&t.0);
        for p in ["rel/x", "rel", "", ".", "./x", "../x"] {
            assert_eq!(resolve(p, &tr), None, "{:?}", p);
        }
        assert_eq!(resolve(&t.0, &tr).as_deref(), Some(t.0.as_str()));
    }
}
