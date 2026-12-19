// SPDX-License-Identifier: GPL-3.0-or-later
//
//! eol-rebase data migration (docs/updates.md 3.2, architecture.md 6.1): an app
//! that Flathub renamed (`eolRebase` in the DB; the profile's
//! `match.eolRebasedFrom`) finds its data where the old ID kept it.
//! A port of the `previous_ids` handling in Flatpak's common/flatpak-run.c
//! (flatpak_run_setup_base_argv): when `~/.var/app/<new>` does not exist,
//! the most recent previous directory that exists is renamed to it and a
//! symlink `<old> -> <new>` (relative, as Flatpak writes it) is left in its
//! place; every previous directory that exists is then exposed read-write
//! to the app, as Flatpak does, so absolute paths that the app stored under
//! the old name keep working.
//!
//! [+] One deviation: a previous ID that is deployed as a real Flatpak
//! (`foreign`) is skipped, neither moved nor exposed. Flatpak only ever
//! migrates its own app's directories; here the old directory can belong
//! to an installed Flatpak of the old ID, whose data must stay its own
//! (the same rule as the identity check in run/mod.rs, escape review D5).

use crate::util;

/// What [`migrate`] did, for the caller's log and its exports.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The previous directories to expose read-write (Flatpak's
    /// `previous_app_id_dirs`), most recent first.
    pub expose: Vec<String>,
    /// `Some((from, to))` when a directory was moved.
    pub moved: Option<(String, String)>,
    /// Messages for `crate::warn` (migration failures are never fatal,
    /// as in Flatpak: otherwise the app could never start).
    pub warnings: Vec<String>,
    /// Previous IDs skipped because a real Flatpak of that ID is installed.
    pub skipped_foreign: Vec<String>,
}

fn rename_noreplace(from: &str, to: &str) -> std::io::Result<()> {
    let (Ok(f), Ok(t)) = (std::ffi::CString::new(from), std::ffi::CString::new(to)) else {
        return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
    };
    // SAFETY: valid C strings; AT_FDCWD with absolute paths.
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            f.as_ptr(),
            libc::AT_FDCWD,
            t.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::EINVAL) {
        // A filesystem without RENAME_NOREPLACE: Flatpak's plain rename(2),
        // which never replaces a non-empty directory either.
        return std::fs::rename(from, to);
    }
    Err(e)
}

/// Migrate `<apps_dir>/<previous>` to `<apps_dir>/<app_id>` (see the file
/// header). `previous` lists the earlier IDs oldest first, as Flatpak's
/// deploy data does (flatnix's DB records one). `modify` false (a dry run)
/// only computes the exports. `foreign` says whether an ID is deployed as a
/// real Flatpak.
pub fn migrate(
    apps_dir: &str,
    app_id: &str,
    previous: &[String],
    modify: bool,
    foreign: &dyn Fn(&str) -> bool,
) -> Outcome {
    let mut out = Outcome::default();
    let real = format!("{}/{}", apps_dir, app_id);
    // g_file_query_exists follows symbolic links
    let mut do_migrate = !util::exists(&real);
    for prev in previous.iter().rev() {
        // an ID that is not a single path component never names a directory
        if prev.is_empty() || prev == app_id || prev.contains('/') || prev.starts_with('.') {
            continue;
        }
        if foreign(prev) {
            out.skipped_foreign.push(prev.clone());
            continue;
        }
        let dir = format!("{}/{}", apps_dir, prev);
        let st = match std::fs::symlink_metadata(&dir) {
            Ok(m) => m,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound && do_migrate {
                    out.warnings.push(format!("Failed to migrate from {}: {}", dir, e));
                    // older names are likely symlinks to the one that failed
                    do_migrate = false;
                }
                continue;
            }
        };
        if do_migrate {
            do_migrate = false; // older names are likely symlinks to this one
                                // a symlink left by an earlier migration would point to itself
            if st.file_type().is_symlink()
                && std::fs::read_link(&dir).ok().as_deref() == Some(std::path::Path::new(app_id))
            {
                break;
            }
            if modify {
                match rename_noreplace(&dir, &real) {
                    Err(e) => out.warnings.push(format!(
                        "Failed to migrate old app data directory {} to new name {}: {}",
                        dir, app_id, e
                    )),
                    Ok(()) => {
                        out.moved = Some((dir.clone(), real.clone()));
                        if let Err(e) = std::os::unix::fs::symlink(app_id, &dir) {
                            out.warnings
                                .push(format!("Failed to create symlink while migrating {}: {}", dir, e));
                        }
                    }
                }
            }
        }
        out.expose.push(dir);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(String);
    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let d = std::env::temp_dir().join(format!("flatnix-appdata-{}-{}", tag, std::process::id()));
            let d = d.to_str().unwrap().to_string();
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Tmp(d)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn no(_: &str) -> bool {
        false
    }
    fn prev(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn moves_old_dir_and_leaves_relative_symlink() {
        let t = Tmp::new("move");
        let old = format!("{}/org.example.Old", t.0);
        std::fs::create_dir_all(format!("{}/config", old)).unwrap();
        std::fs::write(format!("{}/config/settings", old), "x").unwrap();
        let o = migrate(&t.0, "org.example.New", &prev(&["org.example.Old"]), true, &no);
        let new = format!("{}/org.example.New", t.0);
        assert_eq!(o.moved, Some((old.clone(), new.clone())));
        assert!(o.warnings.is_empty(), "{:?}", o.warnings);
        assert_eq!(
            std::fs::read_to_string(format!("{}/config/settings", new)).unwrap(),
            "x"
        );
        assert_eq!(
            std::fs::read_link(&old).unwrap(),
            std::path::Path::new("org.example.New")
        );
        // the old name still reaches the data (through the symlink)
        assert_eq!(
            std::fs::read_to_string(format!("{}/config/settings", old)).unwrap(),
            "x"
        );
        assert_eq!(o.expose, vec![old.clone()]);
        // second launch: the new dir exists, nothing moves, the symlink is
        // still exposed (Flatpak exposes every existing previous dir)
        let o2 = migrate(&t.0, "org.example.New", &prev(&["org.example.Old"]), true, &no);
        assert_eq!(o2.moved, None);
        assert_eq!(o2.expose, vec![old]);
    }

    #[test]
    fn existing_new_dir_is_never_replaced() {
        let t = Tmp::new("keep");
        let old = format!("{}/a.b.Old", t.0);
        let new = format!("{}/a.b.New", t.0);
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(format!("{}/f", new), "new").unwrap();
        let o = migrate(&t.0, "a.b.New", &prev(&["a.b.Old"]), true, &no);
        assert_eq!(o.moved, None);
        assert!(util::is_dir(&old) && !std::fs::symlink_metadata(&old).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(format!("{}/f", new)).unwrap(), "new");
        // Flatpak still gives the app its old directory
        assert_eq!(o.expose, vec![old]);
    }

    #[test]
    fn nothing_to_migrate() {
        let t = Tmp::new("none");
        let o = migrate(&t.0, "a.b.New", &prev(&["a.b.Old"]), true, &no);
        assert_eq!(o, Outcome::default());
        let o = migrate(&t.0, "a.b.New", &[], true, &no);
        assert_eq!(o, Outcome::default());
    }

    #[test]
    fn symlink_to_new_is_not_migrated_again() {
        let t = Tmp::new("loop");
        let old = format!("{}/a.b.Old", t.0);
        // dangling: the new dir was removed by the user, the symlink stayed
        std::os::unix::fs::symlink("a.b.New", &old).unwrap();
        let o = migrate(&t.0, "a.b.New", &prev(&["a.b.Old"]), true, &no);
        assert_eq!(o.moved, None);
        assert!(o.expose.is_empty());
        assert_eq!(std::fs::read_link(&old).unwrap(), std::path::Path::new("a.b.New"));
        assert!(!util::exists(&format!("{}/a.b.New", t.0)));
    }

    #[test]
    fn most_recent_previous_id_wins() {
        let t = Tmp::new("chain");
        for d in ["a.b.Oldest", "a.b.Old"] {
            std::fs::create_dir_all(format!("{}/{}", t.0, d)).unwrap();
        }
        let o = migrate(&t.0, "a.b.New", &prev(&["a.b.Oldest", "a.b.Old"]), true, &no);
        assert_eq!(o.moved, Some((format!("{}/a.b.Old", t.0), format!("{}/a.b.New", t.0))));
        // the older one is left alone but exposed, as in Flatpak
        assert!(!std::fs::symlink_metadata(format!("{}/a.b.Oldest", t.0))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            o.expose,
            vec![format!("{}/a.b.Old", t.0), format!("{}/a.b.Oldest", t.0)]
        );
    }

    #[test]
    fn installed_flatpak_of_old_id_is_left_alone() {
        let t = Tmp::new("foreign");
        let old = format!("{}/a.b.Old", t.0);
        std::fs::create_dir_all(&old).unwrap();
        let o = migrate(&t.0, "a.b.New", &prev(&["a.b.Old"]), true, &|id| id == "a.b.Old");
        assert_eq!(o.moved, None);
        assert!(o.expose.is_empty());
        assert_eq!(o.skipped_foreign, vec!["a.b.Old".to_string()]);
        assert!(util::is_dir(&old));
        assert!(!util::exists(&format!("{}/a.b.New", t.0)));
    }

    #[test]
    fn dry_run_changes_nothing() {
        let t = Tmp::new("dry");
        let old = format!("{}/a.b.Old", t.0);
        std::fs::create_dir_all(&old).unwrap();
        let o = migrate(&t.0, "a.b.New", &prev(&["a.b.Old"]), false, &no);
        assert_eq!(o.moved, None);
        assert_eq!(o.expose, vec![old.clone()]);
        assert!(!std::fs::symlink_metadata(&old).unwrap().file_type().is_symlink());
    }

    #[test]
    fn invalid_previous_ids_are_ignored() {
        let t = Tmp::new("invalid");
        std::fs::create_dir_all(format!("{}/x", t.0)).unwrap();
        for bad in ["", "..", "../x", "a/b", "a.b.New"] {
            let o = migrate(&t.0, "a.b.New", &prev(&[bad]), true, &no);
            assert_eq!(o, Outcome::default(), "{:?}", bad);
        }
    }
}
