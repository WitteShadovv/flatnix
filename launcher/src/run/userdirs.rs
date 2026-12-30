// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] User directories (`xdg-download` and the like) that an app may write
//! to and does not get. As in Flatpak, such a grant shares the directory that
//! user-dirs.dirs names if it exists, and else nothing. The app then writes to
//! the sandbox's own home, which is gone when it closes. Flatpak does not
//! mention it. The launcher, `flatnix info` and `flatnix doctor` do
//! (docs/troubleshooting.md, "Saved files are gone"). Nothing is granted here.

use super::*;

/// A writable grant that shares nothing.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Lost {
    /// The permission, such as `xdg-download`.
    pub grant: String,
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Why {
    /// This directory, which user-dirs.dirs names, does not exist.
    Missing(String),
    /// This file does not name a directory for the grant.
    Unnamed(String),
}

/// The grants whose files are lost. Not among them: a directory that the user
/// has turned off (`$HOME` in user-dirs.dirs), one that the app sees through
/// another permission, and one that it keeps with its own data (`--persist`,
/// the home of a cli tool). `dry`: the launch has not created anything.
pub(super) fn lost(
    ctx: &Context,
    profile: &Profile,
    h: &Host,
    special: &BTreeMap<String, String>,
    dry: bool,
) -> Vec<Lost> {
    if profile.cli.is_some() {
        return Vec::new();
    }
    let granted = ctx
        .filesystems
        .iter()
        // host-root is not where the app looks for its home
        .filter(|(fs, m)| *m > FsMode::None && fs != "host-root")
        .filter_map(|(fs, _)| grant_path(fs, h, special, true))
        .filter(|p| util::exists(p));
    let binds = profile.permissions.extra_binds.iter();
    let bound = binds.map(|b| expand_bind_path(b.dest.as_deref().unwrap_or(&b.src), h, true));
    let kept = ctx.persistent.iter().map(|p| util::build_filename(&h.home, p));
    let real = |p: &str| realpath_existing_prefix(&util::canonicalize_filename(p));
    let seen: Vec<String> = granted.chain(bound).chain(kept).map(|p| real(&p)).collect();
    let writable = ctx.filesystems.iter().filter(|(_, m)| *m >= FsMode::ReadWrite);
    writable
        .filter_map(|(fs, mode)| {
            let (prefix, rest) = xdg_user_dir_prefix(fs)?;
            let (named, key) = xdg_base(prefix, h, special);
            let key = key?;
            let dir = named.clone().unwrap_or_else(|| default_user_dir(key, h));
            let path = util::build_filename(&dir, rest);
            let created = dry && *mode == FsMode::Create;
            let shared = named.is_some() && (created || util::exists(&path) || is_disabled_user_dir(&dir, h));
            if shared || seen.iter().any(|s| util::has_path_prefix(&real(&path), s)) {
                return None;
            }
            Some(Lost {
                grant: fs.clone(),
                why: match named {
                    Some(_) => Why::Missing(path),
                    None => Why::Unnamed(user_dirs_file(h)),
                },
            })
        })
        .collect()
}

/// The permissions as Flatpak names them (`xdg-download`), without the
/// subdirectories: fixed words, for the notification.
pub fn names(lost: &[Lost]) -> String {
    let v: BTreeSet<&str> = lost.iter().filter_map(|l| l.grant.split('/').next()).collect();
    v.into_iter().collect::<Vec<_>>().join(", ")
}

/// The grants, for a message.
pub fn grants(lost: &[Lost]) -> String {
    let v: Vec<&str> = lost.iter().map(|l| l.grant.as_str()).collect();
    v.join(", ")
}

/// Why they share nothing, and what to do. An app may have chosen the names of
/// the directories, so they are quoted. Missing ones come first:
/// `xdg-user-dirs-update` turns off what it does not find.
pub fn explain(lost: &[Lost]) -> (String, String) {
    let (mut missing, mut unnamed, mut file) = (Vec::new(), Vec::new(), "");
    for l in lost {
        match &l.why {
            Why::Missing(dir) => missing.push(format!("{:?}", dir)),
            Why::Unnamed(f) => {
                unnamed.push(l.grant.as_str());
                file = f;
            }
        }
    }
    let (mut why, mut fix) = (Vec::new(), Vec::new());
    if !missing.is_empty() {
        why.push(format!("there is no {}", missing.join(" and no ")));
        fix.push(if missing.len() == 1 { "create it" } else { "create them" });
    }
    if !unnamed.is_empty() {
        why.push(format!("{} does not name {}", file, unnamed.join(" or ")));
        fix.push(
            "run `xdg-user-dirs-update` (package xdg-user-dirs) or enable xdg.userDirs with \
             createDirectories in Home Manager",
        );
    }
    (why.join(", and "), fix.join(", then "))
}

/// What a launch says about them, one message for all.
pub fn message(lost: &[Lost]) -> Option<String> {
    let (why, fix) = explain(lost);
    (!lost.is_empty()).then(|| {
        format!(
            "What the app saves in {} is lost when it closes: {}. To fix this, {}, then start the app again \
             (docs/troubleshooting.md, \"Saved files are gone\")",
            grants(lost),
            why,
            fix
        )
    })
}
