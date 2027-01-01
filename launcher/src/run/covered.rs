// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] A sub-sandbox shows no place that the settings of the app cover
//! (docs/spawn.md 5.4).
//!
//! A launch mounts the grants, then sockets and fonts, then the `extraBinds`.
//! So a `!path` covers only what comes before the grants, and an extra bind
//! covers everything. A sub-sandbox takes both out at the same points. It has
//! none of the user's files, so it cannot show what is there instead.
//!
//! No list names the places. Whatever a sub-sandbox sets up is compared with
//! what the settings cover, so this holds for a new path too. The settings come
//! from the caller's profile. An app that was started by an older version has
//! them there as well.

use super::bwrap::{Bwrap, MountArg, MountSrc};
use super::*;
use crate::spawn::record;

/// A place that the settings of an app cover in its launch.
pub struct Cover {
    at: String,
    /// The host's own file or directory of this place lies there, and an app
    /// may do this with it (`rights`).
    own: Option<u8>,
}

/// The places that the `extraBinds` of this profile cover. An optional one
/// counts always: nothing tells now whether its source was there at the launch.
pub(super) fn by_binds(profile: &Profile, h: &Host) -> Vec<Cover> {
    let binds = profile.permissions.extra_binds.iter().map(|b| {
        let place = |p: &str, sandbox| util::canonicalize_filename(&expand_bind_path(p, h, sandbox));
        let at = place(b.dest.as_deref().unwrap_or(&b.src), true);
        let own = (place(&b.src, false) == at).then(|| rights(&format!("--{}-bind", b.mode)));
        Cover { at, own }
    });
    binds.collect()
}

/// The places that the grants of the caller hide, from its record.
pub(super) fn by_grants(exports: &[record::Export]) -> Vec<Cover> {
    let hidden = exports.iter().filter(|e| e.mode == record::MODE_HIDDEN);
    let hidden = hidden.map(|e| Cover {
        at: e.path.clone(),
        own: None,
    });
    hidden.collect()
}

/// What a bind of bwrap allows: to read, to write, to use a device.
fn rights(opt: &str) -> u8 {
    match opt.trim_start_matches("--") {
        o if o.starts_with("ro-") => 0,
        o if o.starts_with("dev-") => 2,
        _ => 1,
    }
}

impl Cover {
    /// Whether the app cannot do at `path` what a bind with the option `opt`
    /// of the host's own one allows.
    pub(super) fn takes(&self, path: &str, opt: &str) -> bool {
        util::has_path_prefix(path, &self.at) && self.own.map_or(true, |own| own < rights(opt))
    }

    /// Whether the launch shows at `at` what `m` would show there.
    fn shows(&self, m: &MountArg, at: &str) -> bool {
        let Some(own) = self.own else { return false };
        match m.src {
            MountSrc::Path(src) => {
                let there = util::realpath(&format!("{}{}", src, &at[m.dest.len()..]));
                own >= rights(m.opt) && there.is_some() && there == util::realpath(at)
            }
            // the launcher's own text for a file that the app has from the host
            MountSrc::Data | MountSrc::Link(_) => true,
            _ => false,
        }
    }
}

/// Takes the covered places out of the options `bw` so far: what lies
/// at or below one, and the place itself where a directory of the host would
/// show it. What bwrap makes empty stays, and so do the `exposes`, which the
/// caller has seen itself (spawn::expose).
pub(super) fn leave_out(bw: &mut Bwrap, covers: &[Cover], exposes: &[record::Export]) {
    let mut cut = Vec::new();
    let mut masks: Vec<(String, bool)> = Vec::new();
    let mounts = bw.mount_args();
    let covers = Vec::from_iter(covers.iter().map(|c| (places::resolve(&mounts, &c.at), c)));
    for m in &mounts {
        let made = matches!(m.src, MountSrc::None | MountSrc::Node);
        // it shows only what is in the store of both
        let to_store = matches!(m.src, MountSrc::Link(to) if util::store_root(to).is_some());
        if made || to_store || exposes.iter().any(|e| e.path == m.dest) {
            continue;
        }
        let mut inside = Vec::new();
        let mut out = false;
        for (at, c) in &covers {
            if util::has_path_prefix(m.dest, at) {
                out |= !c.shows(m, m.dest);
            } else if util::has_path_prefix(at, m.dest) && !c.shows(m, at) {
                let MountSrc::Path(src) = m.src else {
                    out = true;
                    continue;
                };
                match util::lstat(&format!("{}{}", src, &at[m.dest.len()..])) {
                    None => {}
                    // bwrap cannot mount on it
                    Some(st) if util::is_type(&st, libc::S_IFLNK) => out = true,
                    Some(st) => inside.push((at.clone(), util::is_type(&st, libc::S_IFDIR))),
                }
            }
        }
        if out {
            crate::debug(&format!("not in the sub-sandbox, the settings cover it: {}", m.dest));
            cut.push((m.at.clone(), None));
        } else {
            masks.extend(inside);
        }
    }
    bw.replace(cut);
    masks.sort();
    masks.dedup();
    for (at, dir) in masks {
        crate::debug(&format!("empty in the sub-sandbox, the settings cover it: {}", at));
        if dir {
            bw.add(&["--tmpfs", &at]);
        } else {
            bw.add_data("covered", b"", &at);
        }
    }
}
