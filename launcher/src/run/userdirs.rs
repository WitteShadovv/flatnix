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
    /// The launch does not share this directory and warns about it.
    Refused(String),
}

/// user-dirs.dirs, if the user keeps it without `xdg-user-dirs-update`
/// (`enabled=False` in user-dirs.conf, which Home Manager writes too). A
/// directory that it does not mention is then turned off: nothing adds it.
fn kept_by_hand(h: &Host) -> Option<String> {
    let conf = util::read_to_string(&util::build_filename(&h.config_home, "user-dirs.conf"))?;
    // read as the tool reads it: the last line counts
    let enabled = conf.lines().filter_map(|l| l.strip_prefix("enabled=")).next_back()?;
    let on = ["1", "true", "True"]
        .iter()
        .any(|t| enabled.trim_start().starts_with(t));
    (!on).then(|| util::read_to_string(&user_dirs_file(h)))?
}

/// The grants whose files are lost: where the app looks for the directory, the
/// sandbox (`ex`, after export_context) has a place of its own that it deletes.
/// Not among them: a directory that the user has turned off (`$HOME` in
/// user-dirs.dirs, kept_by_hand). `dry`: the launch has not created anything.
pub(super) fn lost(
    ctx: &Context,
    profile: &Profile,
    h: &Host,
    special: &BTreeMap<String, String>,
    ex: &Exports,
    home_access: bool,
    dry: bool,
) -> Vec<Lost> {
    // the home of a cli tool is kept
    if profile.cli.is_some() {
        return Vec::new();
    }
    let by_hand = kept_by_hand(h);
    // what the launch mounts next to the exports: a bind unless it is optional
    // and has no source, and --persist without home access
    let binds = profile.permissions.extra_binds.iter();
    let binds = binds
        .filter(|b| !b.optional || b.create || util::exists(&expand_bind_path(&b.src, h, false)))
        .map(|b| expand_bind_path(b.dest.as_deref().unwrap_or(&b.src), h, true));
    let persist = ctx.persistent.iter().filter(|_| !home_access);
    let persist = persist.map(|p| util::build_filename(&h.home, p));
    // and the exports that a dry run lacks
    let created = ctx.filesystems.iter().filter(|(_, m)| dry && *m == FsMode::Create);
    let created = created.filter_map(|(fs, _)| grant_path(fs, h, special, true));
    let mounts: Vec<String> = binds
        .chain(persist)
        .chain(created)
        .map(|p| ex.follow_inside(&p))
        .collect();
    let home = ex.follow_inside(&h.home);
    let is_lost = |dir: &str| {
        let at = ex.follow_inside(dir);
        // with readOnlyRoot the app gets an error outside its home and /tmp
        let private = [home.as_str(), "/tmp"].iter().any(|d| util::has_path_prefix(&at, d));
        (private || !profile.options.read_only_root)
            && !mounts.iter().any(|m| util::has_path_prefix(&at, m))
            && !ex.path_is_visible(&existing_parent(dir))
    };
    let writable = ctx.filesystems.iter().filter(|(_, m)| *m >= FsMode::ReadWrite);
    writable
        .filter_map(|(fs, mode)| {
            let (prefix, rest) = xdg_user_dir_prefix(fs)?;
            let (named, key) = xdg_base(prefix, h, special);
            let key = key?;
            if by_hand.as_ref().is_some_and(|f| !f.contains(key))
                || named.as_ref().is_some_and(|d| is_disabled_user_dir(d, h))
            {
                return None;
            }
            let standard = util::build_filename(&default_user_dir(key, h), rest);
            // the app reads the user's own user-dirs.dirs with home access, and
            // else one that names only what is shared
            let told = |dir: &str| if home_access { dir.to_string() } else { standard.clone() };
            let (why, at) = match named.map(|d| util::build_filename(&d, rest)) {
                None => (Why::Unnamed(user_dirs_file(h)), standard),
                Some(dir) => match ex.refused_user_dirs.get(&dir) {
                    // the user has granted it by its path
                    Some(real) if ex.shows_all(real, *mode) => return None,
                    Some(_) => (Why::Refused(dir.clone()), told(&dir)),
                    None if util::exists(&dir) => (Why::Refused(dir.clone()), dir),
                    None if dry && *mode == FsMode::Create => return None,
                    None => (Why::Missing(dir.clone()), told(&dir)),
                },
            };
            is_lost(&at).then(|| Lost { grant: fs.clone(), why })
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
    let (mut missing, mut unnamed, mut refused, mut file) = (Vec::new(), Vec::new(), Vec::new(), "");
    for l in lost {
        match &l.why {
            Why::Missing(dir) => missing.push(format!("{:?}", dir)),
            Why::Refused(dir) => refused.push(format!("{:?}", dir)),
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
    if !refused.is_empty() {
        why.push(format!("flatnix does not share {}", refused.join(" and ")));
        fix.push("follow the \"Not sharing\" warning that a start prints and choose the directory in the app");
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
