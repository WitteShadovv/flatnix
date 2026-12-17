// SPDX-License-Identifier: GPL-3.0-or-later
//
// `flatnix-run --show-permissions` and `--file-access`: the counterparts of
// `flatpak info --show-permissions` and `flatpak info --file-access`
// (app/flatpak-builtins-info.c). Both answer for the permissions a launch
// would apply: the profile's merged permissions (Flathub entry and Nix
// options, merged at build time), then the runtime overrides when the
// profile enables them, then the restrictions of Flatpak's override files,
// then the X11 policy (run/mod.rs apply_overrides, the same code a launch
// runs). Nothing is created on the host.

use super::*;

/// Where to find a profile by app ID: `$XDG_DATA_DIRS` (absolute entries
/// only), then the system profile. `$XDG_DATA_HOME` is not searched, as in
/// the flatpak shim: every app with `xdg-data` can write there.
pub fn profile_dirs(xdg_data_dirs: Option<&str>) -> Vec<String> {
    let mut v: Vec<String> = xdg_data_dirs
        .unwrap_or("")
        .split(':')
        .filter(|s| s.starts_with('/'))
        .map(|s| s.trim_end_matches('/').to_string())
        .collect();
    let system = "/run/current-system/sw/share".to_string();
    if !v.contains(&system) {
        v.push(system);
    }
    v
}

/// The first `<dir>/flatnix/<app_id>.profile.json` in `dirs` that exists,
/// resolved. It must resolve into the Nix store (`in_store`): a wrapper's
/// profile always does, and a file planted elsewhere is not one.
pub fn find_profile(app_id: &str, dirs: &[String], in_store: &dyn Fn(&str) -> bool) -> Result<String> {
    if !is_valid_app_id(app_id) {
        return Err(Error::usage(format!(
            "{:?} is not an app ID; pass an app ID or --profile <profile.json>",
            app_id
        )));
    }
    for d in dirs {
        let p = format!("{}/flatnix/{}.profile.json", d, app_id);
        if util::lstat(&p).is_none() {
            continue;
        }
        let Some(real) = util::realpath(&p) else {
            continue;
        };
        if !in_store(&real) || !util::is_regular(&real) {
            return Err(Error::usage(format!(
                "{} resolves to {}, which is not a file in the Nix store",
                p, real
            )));
        }
        return Ok(real);
    }
    Err(Error::usage(format!(
        "no flatnix app {} (no flatnix/{}.profile.json in {}); pass --profile <profile.json>",
        app_id,
        app_id,
        dirs.join(":")
    )))
}

/// The effective permissions of the profile at `path`, and the profile.
fn effective(path: &str) -> Result<(Profile, Context, Host)> {
    let profile = Profile::load(path).map_err(Error::usage)?;
    let mut ctx = Context::from_profile(&profile.permissions).map_err(Error::usage)?;
    let h = host_info()?;
    apply_overrides(&mut ctx, &profile, &h)?;
    Ok((profile, ctx, h))
}

/// What `flatpak info --show-permissions [--file-access=<target>]` prints,
/// for the profile at `path`: the permissions when `show`, then the
/// file-access answer when a target is given.
pub fn info(path: &str, show: bool, file_access_target: Option<&str>) -> Result<String> {
    let (profile, ctx, h) = effective(path)?;
    let mut out = String::new();
    if show {
        out.push_str(&render_permissions(&ctx));
    }
    if let Some(t) = file_access_target {
        out.push_str(file_access(&profile, &ctx, &h, t)?);
        out.push('\n');
    }
    Ok(out)
}

/// `flatpak info --show-permissions`: the effective context as a keyfile
/// (`flatpak_context_save_metadata` with `flatten`), plus flatnix's
/// `[X-DConf]` group when the profile has one.
pub fn render_permissions(ctx: &Context) -> String {
    let mut kf = KeyFile::new();
    ctx.save_metadata(true, &mut kf);
    kf.to_data()
}

/// `flatpak info --file-access`: how the filesystem permissions expose host
/// path `target` (relative paths are taken from the working directory, as
/// Flatpak does): `hidden`, `read-only` or `read-write`. Like Flatpak's, the
/// answer covers the filesystem permissions and the app's own data
/// directory (`~/.var/app/<id>`), plus flatnix's `extraBinds` and the
/// previous data directories of a renamed app (which Flatpak's leaves
/// out, though its launches expose them too); not the
/// read-only Nix store paths the app runs from, nor portal (document)
/// access.
fn file_access(profile: &Profile, ctx: &Context, h: &Host, target: &str) -> Result<&'static str> {
    if profile.cli.is_some() {
        return Err(Error::usage(
            "--file-access is not available for cli profiles: what they see depends on the project \
             directory (docs/cli-sandbox.md); use --print-bwrap-args",
        ));
    }
    let target = if target.starts_with('/') {
        target.to_string()
    } else {
        let cwd = std::env::current_dir().map_err(|e| Error::usage(format!("current directory: {}", e)))?;
        util::build_filename(&cwd.to_string_lossy(), target)
    };
    let mut ex = Exports::new(export_guard(h));
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let app_id_dir = format!("{}/.var/app/{}", h.home, profile.app_id);
    // [+] The directories of the ID Flathub renamed the app from, which a
    // launch exposes read-write (run/appdata.rs; docs/updates.md 3.2).
    // `flatpak info --file-access` leaves them out; a launch does not.
    let previous = match &profile.match_.eol_rebased_from {
        Some(old) => {
            let installs = flatpak_installations(&h.data_home);
            appdata::migrate(
                &format!("{}/.var/app", h.home),
                &profile.app_id,
                std::slice::from_ref(old),
                false,
                &|id| installed_flatpak(id, &installs).is_some(),
            )
            .expose
        }
        None => Vec::new(),
    };
    export_context(ctx, &mut ex, h, &special, &app_id_dir, &previous, false, false);
    let mut mode = ex.path_get_mode(&target);
    // extraBinds are mounted after the exports (prepare_full): a bind of a
    // path to itself decides for what is below it; a bind elsewhere adds a
    // second way in.
    let canonical = util::canonicalize_filename(&target);
    for b in &profile.permissions.extra_binds {
        let src = expand_bind_path(&b.src, h, false);
        let dest = expand_bind_path(b.dest.as_deref().unwrap_or(&b.src), h, true);
        if !util::has_path_prefix(&canonical, &util::canonicalize_filename(&src)) {
            continue;
        }
        let m = if b.mode == "ro" {
            FsMode::ReadOnly
        } else {
            FsMode::ReadWrite
        };
        mode = if src == dest { m } else { mode.max(m) };
    }
    // the runtime override directory stays masked below every export
    // (export_context) and every bind of a parent (overrides_mask_below)
    if let Some(ov) = user_overrides_real(h) {
        if util::has_path_prefix(&realpath_existing_prefix(&target), &ov) {
            mode = FsMode::None;
        }
    }
    Ok(match mode {
        FsMode::None => "hidden",
        FsMode::ReadOnly => "read-only",
        _ => "read-write",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_dirs_absolute_and_system() {
        assert_eq!(
            profile_dirs(Some("/a/share/:relative::/b/share")),
            vec!["/a/share", "/b/share", "/run/current-system/sw/share"]
        );
        assert_eq!(
            profile_dirs(Some("/run/current-system/sw/share")),
            vec!["/run/current-system/sw/share"]
        );
        assert_eq!(profile_dirs(None), vec!["/run/current-system/sw/share"]);
    }

    #[test]
    fn find_profile_first_dir_wins_and_must_be_in_store() {
        let d = std::env::temp_dir().join(format!("flatnix-info-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let d = d.to_str().unwrap().to_string();
        for x in ["a", "b"] {
            std::fs::create_dir_all(format!("{}/{}/flatnix", d, x)).unwrap();
            std::fs::write(format!("{}/{}/flatnix/org.example.App.profile.json", d, x), "{}").unwrap();
        }
        let dirs = vec![format!("{}/missing", d), format!("{}/a", d), format!("{}/b", d)];
        let real = util::realpath(&format!("{}/a/flatnix/org.example.App.profile.json", d)).unwrap();
        assert_eq!(find_profile("org.example.App", &dirs, &|_| true).unwrap(), real);
        // the first match decides; it is not skipped for a later one
        let e = find_profile("org.example.App", &dirs, &|p| p.contains("/b/")).unwrap_err();
        assert!(e.msg.contains("not a file in the Nix store"), "{}", e.msg);
        let e = find_profile("org.example.Other", &dirs, &|_| true).unwrap_err();
        assert!(e.msg.contains("no flatnix app org.example.Other"), "{}", e.msg);
        let e = find_profile("../../etc/passwd", &dirs, &|_| true).unwrap_err();
        assert!(e.msg.contains("not an app ID"), "{}", e.msg);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn render_is_flatpak_keyfile() {
        let mut c = Context::new();
        for a in [
            "--share=network",
            "--socket=wayland",
            "--socket=x11",
            "--nosocket=x11",
            "--filesystem=xdg-download:ro",
            "--nofilesystem=home",
            "--talk-name=org.freedesktop.Notifications",
            "--no-talk-name=org.example.Gone",
            "--env=FOO=bar",
        ] {
            c.apply_finish_arg(a).unwrap();
        }
        assert_eq!(
            render_permissions(&c),
            "[Context]\nshared=network;\nsockets=wayland;\nfilesystems=xdg-download:ro;\n\n\
             [Session Bus Policy]\norg.freedesktop.Notifications=talk\n\n\
             [Environment]\nFOO=bar\n"
        );
    }
}
