// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] Files of the host's `/etc` in a cli sandbox (docs/cli-sandbox.md 5.5,
//! 5.9): the user's `binds` below `/etc`, and `/etc/nix` with `nixDaemon`.
//!
//! On NixOS an entry of `/etc` is a link into `/etc/static` and from there
//! into the store. The sandbox has neither, so nothing is bound as a whole:
//! the directory is walked, and each file is bound from where its links lead.
//! Only what every user can read is bound, so a key or a password file that
//! lies beside the others stays out.
//!
//! A bind of the user must also be a file that root alone can change, at
//! every step of its path. The sandbox shows it as the system's
//! configuration, so nobody else may have a hand in it. One that is not
//! refuses the launch: a tool without a rule its administrator set is worse
//! than one that does not start.

use std::collections::BTreeSet;

use super::storelinks::{self, Op, Trust, Unresolved};
use crate::util;

const ETC: &str = "/etc";

/// What flatnix makes in `/etc` itself, below it (docs/cli-sandbox.md 5.5).
/// `static` is all of a NixOS `/etc`.
const OWN: &[&str] = &[
    "alsa",
    "asound.conf",
    "fonts",
    "gai.conf",
    "glib-2.0",
    "group",
    "host.conf",
    "hostname",
    "hosts",
    "ld.so.cache",
    "ld.so.conf",
    "localtime",
    "machine-id",
    "nix",
    "nsswitch.conf",
    "os-release",
    "passwd",
    "pkcs11",
    "pki/tls/certs",
    "resolv.conf",
    "ssl",
    "static",
    "timezone",
    "zoneinfo",
];

/// Never bound, whatever their mode (a copy in the Nix store is one that
/// every user can read).
const SECRETS: &[&str] = &[
    "gshadow",
    "gshadow-",
    "passwd-",
    "group-",
    "shadow",
    "shadow-",
    "sudoers",
    "sudoers.d",
];

/// Files and directories one bind may have.
const MAX_FILES: usize = 256;
/// Entries looked at below one bound directory.
const MAX_SCAN: usize = 4096;
/// Directories below each other, the bound one included.
const MAX_DEPTH: u32 = 8;

/// `path` below `/etc`, or None. `/etc` itself is "".
fn below_etc(path: &str) -> Option<&str> {
    let rest = path.strip_prefix(ETC)?;
    if rest.is_empty() {
        return Some("");
    }
    rest.strip_prefix('/')
}

fn is_secret(path: &str) -> bool {
    below_etc(path).is_some_and(|rel| {
        SECRETS.iter().any(|s| util::has_path_prefix(rel, s))
            || (util::has_path_prefix(rel, "ssh") && util::basename(rel).starts_with("ssh_host_"))
    })
}

/// Whether the canonical destination `dest` is in `/etc`.
pub fn is_below(dest: &str) -> bool {
    below_etc(dest).is_some()
}

/// Why no bind may have the canonical destination `dest` in `/etc`, or None.
pub fn refused_dest(dest: &str, mode: &str) -> Option<String> {
    let rel = below_etc(dest)?;
    if rel.is_empty() {
        return Some("reserved (name a file or directory below /etc)".into());
    }
    if let Some(own) = OWN
        .iter()
        .find(|o| util::has_path_prefix(rel, o) || util::has_path_prefix(o, rel))
    {
        return Some(format!("reserved (flatnix sets up /etc/{} itself)", own));
    }
    if is_secret(dest) {
        return Some("reserved (it holds secrets of the system)".into());
    }
    (mode != "ro").then(|| "in /etc, where a bind has to be read-only (mode = \"ro\")".into())
}

/// Why an entry was left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// Not every user can read it.
    Private,
    /// It leads nowhere, or is no file (nor a directory, where those are
    /// walked).
    NoFile,
}

/// What `collect` found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The mounts, in order.
    pub ops: Vec<Op>,
    /// The store paths that the files lead to.
    pub roots: BTreeSet<String>,
    /// Paths on the host that were left out.
    pub left: Vec<(String, Left)>,
}

impl Found {
    /// The files, as (where the links lead, destination).
    pub fn files(&self) -> Vec<(String, String)> {
        self.ops
            .iter()
            .filter_map(|o| match o {
                Op::Bind(real, dest) => Some((real.clone(), dest.clone())),
                _ => None,
            })
            .collect()
    }
}

/// What keeps some users from reading the real path `real`: a directory
/// above it (from `below` on, as in `Trust`), or else the file or directory
/// itself. None: every user can read it. The store is for everyone.
fn closed_at<'a>(real: &'a str, below: &str) -> Option<&'a str> {
    if util::store_root(real).is_some() {
        return None;
    }
    let mode = |p: &str| util::stat(p).map(|st| (st.st_mode, util::is_type(&st, libc::S_IFDIR)));
    let search = |p: &str| mode(p).is_some_and(|(m, _)| m & libc::S_IXOTH != 0);
    let above = real
        .match_indices('/')
        .skip(1)
        .map(|(i, _)| &real[..i])
        .filter(|d| util::has_path_prefix(d, below))
        .find(|d| !search(d));
    above.or_else(|| {
        let open = mode(real).is_some_and(|(m, dir)| {
            let want = if dir {
                libc::S_IROTH | libc::S_IXOTH
            } else {
                libc::S_IROTH
            };
            m & want == want
        });
        (!open).then_some(real)
    })
}

/// Whether every user can read the real path `real` (`closed_at`).
fn for_everyone(real: &str, below: &str) -> bool {
    closed_at(real, below).is_none()
}

/// The files directly in `/etc/nix` (`dir`) for `nixDaemon`: without the
/// directories in it, and wherever a link leads. The tool gains nothing from
/// a `nix.conf` that the user keeps elsewhere, and the daemon does not read
/// what the sandbox sees. `below`: "/", as in `Trust`.
pub fn nix_config(dir: &str, below: &str) -> Found {
    let mut w = Walk {
        trust: None,
        below,
        scanned: 0,
        found: Found::default(),
    };
    if let Ok(names) = list(dir) {
        for n in names {
            let p = util::build_filename(dir, &n);
            match util::realpath(&p) {
                Some(real) if util::is_regular(&real) => w.file(&p, real, &p),
                _ => w.found.left.push((p, Left::NoFile)),
            }
        }
    }
    w.found
}

/// What of `nix_config` the user should know: a file that `may_read` allows
/// them on the host and that is left out all the same. `nix.conf` always, any
/// other only if nothing but a directory above closes it: a file whose own
/// mode keeps others out is how credentials are kept.
pub fn nix_config_warnings(found: &Found, below: &str, may_read: &dyn Fn(&str) -> bool) -> Vec<String> {
    let private = found
        .left
        .iter()
        .filter(|(p, why)| *why == Left::Private && may_read(p));
    private
        .filter_map(|(p, _)| {
            let real = util::realpath(p)?;
            let at = closed_at(&real, below)?;
            let secret = util::stat(&real)?.st_mode & libc::S_IROTH == 0;
            if secret && util::basename(p) != "nix.conf" {
                return None;
            }
            Some(format!(
                "{} is left out of the sandbox: not every user can read it ({} has mode {:o}). Nix runs \
                 there without it. Keep the file where every user can read it, or give the tool its \
                 settings with env.NIX_CONFIG",
                p,
                at,
                util::stat(at)?.st_mode & 0o7777
            ))
        })
        .collect()
}

/// The mounts for the read-only bind of `src` (a path as the user wrote it)
/// at `dest`, which `refused_dest` allowed. A directory becomes one of its
/// own, read-only, with the files in it.
pub fn collect(src: &str, dest: &str, trust: &Trust) -> Result<Found, String> {
    let mut w = Walk {
        trust: Some(trust),
        below: &trust.below,
        scanned: 0,
        found: Found::default(),
    };
    w.entry(src, dest, 0)?;
    if let Some((_, why)) = w.found.left.iter().find(|(p, _)| p == src) {
        return Err(match why {
            Left::Private => "not every user can read it, so it stays out of /etc in the sandbox".into(),
            Left::NoFile => "it is neither a file nor a directory".into(),
        });
    }
    // and the tmpfs and the remount of a directory
    if w.found.ops.len() > MAX_FILES + 2 {
        return Err(format!(
            "it has more than {} files and directories. Name the ones the tool needs",
            MAX_FILES
        ));
    }
    Ok(w.found)
}

fn list(dir: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {}", dir, e))? {
        let e = e.map_err(|e| format!("cannot list {}: {}", dir, e))?;
        match e.file_name().into_string() {
            Ok(n) => names.push(n),
            Err(n) => return Err(format!("the name {:?} in {} is not UTF-8", n, dir)),
        }
    }
    names.sort();
    Ok(names)
}

struct Walk<'a> {
    /// Who may change the files, if that matters.
    trust: Option<&'a Trust>,
    /// Where the check of who can read them starts.
    below: &'a str,
    scanned: usize,
    found: Found,
}

impl Walk<'_> {
    /// The file `real`, which `path` leads to.
    fn file(&mut self, path: &str, real: String, dest: &str) {
        if !for_everyone(&real, self.below) || is_secret(path) || is_secret(&real) {
            self.found.left.push((path.to_string(), Left::Private));
            return;
        }
        self.found.roots.extend(util::store_root(&real));
        self.found.ops.push(Op::Bind(real, dest.to_string()));
    }

    fn entry(&mut self, path: &str, dest: &str, depth: u32) -> Result<(), String> {
        self.scanned += 1;
        if self.scanned > MAX_SCAN {
            return Err(format!("it has more than {} entries", MAX_SCAN));
        }
        let trust = self.trust.ok_or("internal: a bind without an owner to check")?;
        let real = match storelinks::resolve_checked(path, trust) {
            Ok(r) => r,
            Err(Unresolved::Missing) => {
                self.found.left.push((path.to_string(), Left::NoFile));
                return Ok(());
            }
            Err(Unresolved::Untrusted(at)) => {
                return Err(format!(
                    "somebody other than root can change {}. In /etc the sandbox shows only files that \
                     root alone can change, at every step of their path",
                    at
                ))
            }
        };
        if util::is_regular(&real) || util::store_root(&real).is_some() {
            // a directory in the store is bound as it is: nobody changes
            // it, and its links lead to its closure
            self.file(path, real, dest);
            return Ok(());
        }
        if !util::is_dir(&real) {
            self.found.left.push((path.to_string(), Left::NoFile));
            return Ok(());
        }
        if !for_everyone(&real, self.below) || is_secret(path) || is_secret(&real) {
            self.found.left.push((path.to_string(), Left::Private));
            return Ok(());
        }
        if depth >= MAX_DEPTH {
            return Err(format!("it has more than {} directories below each other", MAX_DEPTH));
        }
        self.found.ops.push(match depth {
            0 => Op::Tmpfs(dest.to_string()),
            _ => Op::Dir(dest.to_string()),
        });
        for n in list(&real)? {
            // by the real directory: `path` may be a link
            self.entry(
                &util::build_filename(&real, &n),
                &util::build_filename(dest, &n),
                depth + 1,
            )?;
        }
        if depth == 0 {
            self.found.ops.push(Op::RemountRo(dest.to_string()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    struct Tmp(String);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn set(p: &str, mode: u32) {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn put(p: &str, mode: u32) {
        std::fs::write(p, "x").unwrap();
        set(p, mode);
    }

    fn mkdir(p: &str, mode: u32) {
        std::fs::create_dir_all(p).unwrap();
        set(p, mode);
    }

    /// `<tmp>/etc/tool` as on NixOS: a real directory with links to
    /// `<tmp>/static/tool`, and what an administrator may keep beside them.
    fn etc(name: &str) -> (Tmp, Trust) {
        let d = std::env::temp_dir().join(format!("flatnix-etcfiles-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let d = d.canonicalize().unwrap().to_str().unwrap().to_string();
        set(&d, 0o755);
        for sub in ["etc", "etc/tool", "etc/tool/rules.d", "static", "static/tool"] {
            mkdir(&format!("{}/{}", d, sub), 0o755);
        }
        put(&format!("{}/static/tool/rules.json", d), 0o444);
        symlink(format!("{}/static", d), format!("{}/etc/static", d)).unwrap();
        symlink(
            format!("{}/etc/static/tool/rules.json", d),
            format!("{}/etc/tool/rules.json", d),
        )
        .unwrap();
        put(&format!("{}/etc/tool/rules.d/a", d), 0o644);
        // SAFETY: geteuid cannot fail.
        let uid = unsafe { libc::geteuid() };
        let trust = Trust { uid, below: d.clone() };
        (Tmp(d), trust)
    }

    /// `/etc/nix/nix.conf` as a link into a home directory of mode 0700: the
    /// tool does not get it, and the user is told.
    #[test]
    fn nix_config_left_out_is_named() {
        let (t, tr) = etc("nixleft");
        let d = &t.0;
        let dir = format!("{}/etc/nix", d);
        let home = format!("{}/home", d);
        mkdir(&dir, 0o755);
        mkdir(&home, 0o700);
        put(&format!("{}/nix.conf", home), 0o644);
        put(&format!("{}/registry.json", home), 0o644);
        put(&format!("{}/netrc", home), 0o600);
        for f in ["nix.conf", "registry.json", "netrc"] {
            symlink(format!("{}/{}", home, f), format!("{}/{}", dir, f)).unwrap();
        }
        symlink("/nonexistent", format!("{}/dangling", dir)).unwrap();
        let found = nix_config(&dir, &tr.below);
        assert_eq!(found.files(), vec![]);
        let w = nix_config_warnings(&found, &tr.below, &|_| true);
        assert_eq!(w.len(), 2, "{:?}", w);
        for (w, f) in w.iter().zip(["nix.conf", "registry.json"]) {
            assert!(w.contains(&format!("{}/{} ", dir, f)), "{}", w);
            assert!(w.contains(&format!("{} has mode 700", home)), "{}", w);
        }
        // what the user cannot read either is no news
        assert_eq!(nix_config_warnings(&found, &tr.below, &|_| false), Vec::<String>::new());

        // nix.conf also if its own mode keeps others out, another file not:
        // that is how credentials are kept
        set(&home, 0o755);
        set(&format!("{}/nix.conf", home), 0o640);
        let found = nix_config(&dir, &tr.below);
        assert_eq!(found.files().len(), 1, "{:?}", found);
        let w = nix_config_warnings(&found, &tr.below, &|_| true);
        assert_eq!(w.len(), 1, "{:?}", w);
        assert!(w[0].contains(&format!("{}/nix.conf has mode 640", home)), "{}", w[0]);
        set(&format!("{}/nix.conf", home), 0o644);
        let found = nix_config(&dir, &tr.below);
        assert_eq!(nix_config_warnings(&found, &tr.below, &|_| true), Vec::<String>::new());
    }

    #[test]
    fn a_directory_file_by_file() {
        let (t, tr) = etc("dir");
        let d = &t.0;
        put(&format!("{}/etc/tool/key", d), 0o600);
        put(&format!("{}/etc/tool/group-key", d), 0o640);
        mkdir(&format!("{}/etc/tool/private", d), 0o750);
        put(&format!("{}/etc/tool/private/open", d), 0o644);
        symlink("/nonexistent", format!("{}/etc/tool/dangling", d)).unwrap();
        let src = format!("{}/etc/tool", d);
        let f = collect(&src, "/etc/tool", &tr).unwrap();
        assert_eq!(
            f.ops,
            vec![
                Op::Tmpfs("/etc/tool".into()),
                Op::Dir("/etc/tool/rules.d".into()),
                Op::Bind(format!("{}/rules.d/a", src), "/etc/tool/rules.d/a".into()),
                Op::Bind(format!("{}/static/tool/rules.json", d), "/etc/tool/rules.json".into()),
                Op::RemountRo("/etc/tool".into()),
            ]
        );
        let left = |n: &str| f.left.iter().find(|(p, _)| *p == format!("{}/{}", src, n)).map(|l| l.1);
        assert_eq!(left("key"), Some(Left::Private));
        assert_eq!(left("group-key"), Some(Left::Private));
        assert_eq!(left("private"), Some(Left::Private));
        assert_eq!(left("dangling"), Some(Left::NoFile));
        // one file, through its links
        let one = collect(&format!("{}/rules.json", src), "/etc/tool/rules.json", &tr).unwrap();
        assert_eq!(
            one.files(),
            vec![(
                format!("{}/static/tool/rules.json", d),
                "/etc/tool/rules.json".to_string()
            )]
        );
        // a file or directory that not every user can read, named itself
        for n in ["key", "group-key", "private", "private/open"] {
            let e = collect(&format!("{}/{}", src, n), "/etc/x", &tr).unwrap_err();
            assert!(e.contains("not every user can read it"), "{}: {}", n, e);
        }
    }

    #[test]
    fn only_what_root_alone_can_change() {
        // `trust` stands for root; every step of the path counts
        for (what, path, mode) in [
            ("the directory", "etc/tool", 0o775),
            ("a directory above", "etc", 0o777),
            ("a directory in it", "etc/tool/rules.d", 0o775),
            ("a file in it", "etc/tool/rules.d/a", 0o664),
            ("a directory a link leads through", "static/tool", 0o777),
            ("the file a link leads to", "static/tool/rules.json", 0o666),
        ] {
            let (t, tr) = etc("change");
            let at = format!("{}/{}", t.0, path);
            set(&at, mode);
            let e = collect(&format!("{}/etc/tool", t.0), "/etc/tool", &tr).unwrap_err();
            assert!(
                e.contains(&format!("other than root can change {}.", at)),
                "{}: {}",
                what,
                e
            );
        }
        // somebody else's files
        let (t, tr) = etc("owner");
        let other = Trust { uid: tr.uid + 1, ..tr };
        assert!(collect(&format!("{}/etc/tool", t.0), "/etc/tool", &other).is_err());
    }

    #[test]
    fn a_link_of_somebody_else_is_no_source() {
        // the file is root's, but a link in a directory that others can
        // write leads to it
        let (t, tr) = etc("link");
        let open = format!("{}/open", t.0);
        mkdir(&open, 0o777);
        symlink(format!("{}/etc/tool", t.0), format!("{}/tool", open)).unwrap();
        let e = collect(&format!("{}/tool", open), "/etc/tool", &tr).unwrap_err();
        assert!(e.contains(&open), "{}", e);
    }

    #[test]
    fn a_large_directory_is_refused() {
        let (t, tr) = etc("large");
        for i in 0..=MAX_FILES {
            put(&format!("{}/etc/tool/{}", t.0, i), 0o644);
        }
        let e = collect(&format!("{}/etc/tool", t.0), "/etc/tool", &tr).unwrap_err();
        assert!(e.contains("more than 256 files"), "{}", e);
    }

    #[test]
    fn reserved_destinations() {
        for d in [
            "/etc",
            "/etc/passwd",
            "/etc/group",
            "/etc/nsswitch.conf",
            "/etc/machine-id",
            "/etc/resolv.conf",
            "/etc/hosts",
            "/etc/host.conf",
            "/etc/gai.conf",
            "/etc/ssl",
            "/etc/ssl/certs/ca-bundle.crt",
            "/etc/pki",
            "/etc/pki/tls/certs/ca-bundle.crt",
            "/etc/hostname",
            "/etc/localtime",
            "/etc/nix/nix.conf",
            "/etc/static",
            "/etc/shadow",
            "/etc/gshadow-",
            "/etc/sudoers",
            "/etc/sudoers.d/x",
            "/etc/ssh/ssh_host_ed25519_key",
        ] {
            assert!(refused_dest(d, "ro").is_some(), "{}", d);
        }
        for d in [
            "/etc/tool",
            "/etc/tool/rules.json",
            "/etc/ssh",
            "/etc/pki/tool",
            "/etc/nixx",
        ] {
            assert_eq!(refused_dest(d, "ro"), None, "{}", d);
            assert!(refused_dest(d, "rw").unwrap().contains("read-only"), "{}", d);
        }
        assert_eq!(refused_dest("/etcetera", "rw"), None);
        assert!(!is_below("/etcetera"));
        // left out of a directory whatever their mode
        for (p, s) in [
            ("/etc/shadow", true),
            ("/etc/sudoers.d/x", true),
            ("/etc/ssh/ssh_host_rsa_key", true),
            ("/etc/ssh/ssh_config", false),
            ("/etc/tool/shadow", false),
        ] {
            assert_eq!(is_secret(p), s, "{}", p);
        }
    }
}
