// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `flatnix-run --show-permissions` and `--file-access`: the counterparts of
//! `flatpak info --show-permissions` and `flatpak info --file-access`
//! (app/flatpak-builtins-info.c). Both answer for the permissions a launch
//! would apply: the profile's merged permissions (Flathub entry and Nix
//! options, merged at build time), then the runtime overrides when the
//! profile enables them, then the restrictions of Flatpak's override files,
//! then the X11 policy (run/mod.rs apply_overrides, the same code a launch
//! runs). `--show-permissions` then lists the grants of those files that
//! were not applied, as keyfile comments. Nothing is created on the host.

use super::*;
use serde_json::{json, Value};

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
            "{:?} is not an app ID. Pass an app ID or --profile <profile.json>",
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
    // No profile of the app's own wrapper: the profiles of launcher entries
    // that take its identity (`<app_id>@<desktop ID>.profile.json`,
    // lib/mkprofile wrap.py profile_stem); the first directory that has any
    // decides. They are taken only if they all hold the same sandbox
    // (launcher_sandbox_key), as the app index does (modules/app-index.py):
    // a package cannot win the lookup with a name that sorts first.
    let prefix = format!("{}@", app_id);
    for d in dirs {
        let fd = format!("{}/flatnix", d);
        let Ok(rd) = std::fs::read_dir(&fd) else { continue };
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| {
                n.strip_prefix(&prefix)
                    .and_then(|r| r.strip_suffix(".profile.json"))
                    .is_some_and(|entry| !entry.is_empty())
            })
            .collect();
        if names.is_empty() {
            continue;
        }
        names.sort();
        let mut first: Option<(String, Value)> = None;
        for n in &names {
            let p = format!("{}/{}", fd, n);
            let real = util::realpath(&p).unwrap_or_default();
            if real.is_empty() || !in_store(&real) || !util::is_regular(&real) {
                return Err(Error::usage(format!(
                    "{} resolves to {}, which is not a file in the Nix store",
                    p, real
                )));
            }
            let key = launcher_sandbox_key(&real, app_id).map_err(|e| Error::usage(format!("{}: {}", p, e)))?;
            match &first {
                None => first = Some((real, key)),
                Some((_, k)) if *k == key => {}
                Some(_) => {
                    return Err(Error::usage(format!(
                        "{} is installed only through launcher entries whose sandboxes differ: {}. \
                         Pass --profile <profile.json>",
                        app_id,
                        names.join(", ")
                    )))
                }
            }
        }
        let (real, _) = first.expect("names is not empty");
        crate::warn(&format!(
            "{} has no profile of its own. Using the profile of launcher entry {} \
             (its default command is that entry's command)",
            app_id, names[0]
        ));
        return Ok(real);
    }
    // the directories name the user's home: only in debug output
    crate::debug(&format!("no flatnix/{}.profile.json in {}", app_id, dirs.join(":")));
    let hint = match messages::module_command("flatnix list") {
        Some(c) => format!("List the installed apps with `{}`, or pass", c),
        None => "Pass".into(),
    };
    Err(Error::usage(format!(
        "no flatnix app {} is installed. {} --profile <profile.json>",
        app_id, hint
    )))
}

/// The effective permissions of the profile at `path`, the profile, and
/// the grants of Flatpak's override files that were not applied.
fn effective(path: &str) -> Result<(Profile, Context, Host, Vec<String>)> {
    let profile = Profile::load(path).map_err(Error::usage)?;
    crate::set_app_id(&profile.app_id);
    let mut ctx = Context::from_profile(&profile.permissions).map_err(Error::usage)?;
    let h = host_info()?;
    let ignored = apply_overrides(&mut ctx, &profile, &h)?;
    Ok((profile, ctx, h, ignored))
}

/// The permissions a launch of the profile at `path` applies: the
/// profile's, after the runtime overrides and the restrictions of
/// Flatpak's override files (`flatnix permissions`, permview.rs).
pub fn launch_context(path: &str) -> Result<Context> {
    let (profile, ctx, h, _ignored) = effective(path)?;
    warn_as_launch(&profile, &h, &lost_with(&profile, &ctx, &h));
    Ok(ctx)
}

/// What `flatpak info --show-permissions [--file-access=<target>]` prints,
/// for the profile at `path`: the permissions when `show`, then the
/// file-access answer when a target is given.
pub fn info(path: &str, show: bool, file_access_target: Option<&str>) -> Result<String> {
    let (profile, ctx, h, ignored) = effective(path)?;
    // on stderr: the keyfile on stdout stays flatpak's format. The lost files
    // are no part of the answer about one path, which a program may ask for often
    let lost = if show {
        lost_with(&profile, &ctx, &h)
    } else {
        Vec::new()
    };
    warn_as_launch(&profile, &h, &lost);
    let mut out = String::new();
    if show {
        out.push_str(&render_permissions(&ctx));
        out.push_str(&render_options(&profile));
        out.push_str(&render_secret_service(&ctx));
        out.push_str(&render_ignored(&ignored));
    }
    if let Some(t) = file_access_target {
        out.push_str(file_access(&profile, &ctx, &h, t)?);
        out.push('\n');
    }
    Ok(out)
}

/// [+] What a launch of `profile` warns about, on stderr: its ID is also an
/// installed Flatpak's (run/messages.rs same_id_flatpak_notice), and files are
/// lost (run/userdirs.rs).
fn warn_as_launch(profile: &Profile, h: &Host, lost: &[userdirs::Lost]) {
    if let Some(n) = messages::same_id_flatpak_notice(profile, &flatpak_installations(&h.data_home)) {
        crate::warn(&n);
    }
    if let Some(n) = userdirs::message(lost) {
        crate::warn(&n);
    }
}

/// The same for `flatnix info` and `flatpak info` without the permission
/// parts (inspect.rs): best effort, nothing when the host cannot be told.
pub fn warn_as_launch_of(profile: &Profile) {
    if let Ok(h) = host_info() {
        warn_as_launch(profile, &h, &lost_user_dirs(profile));
    }
}

/// [+] The user directories whose files a launch of `profile` loses. None if
/// it would not start.
pub fn lost_user_dirs(profile: &Profile) -> Vec<userdirs::Lost> {
    crate::quietly(|| {
        let (mut ctx, h) = (Context::from_profile(&profile.permissions).ok()?, host_info().ok()?);
        apply_overrides(&mut ctx, profile, &h).ok()?;
        Some(lost_with(profile, &ctx, &h))
    })
    .unwrap_or_default()
}

/// The same with the permissions `ctx` of the launch.
fn lost_with(profile: &Profile, ctx: &Context, h: &Host) -> Vec<userdirs::Lost> {
    if profile.cli.is_some() {
        return Vec::new();
    }
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let (ctx, ex, home_access) = crate::quietly(|| launch_exports(profile, ctx, h, &special));
    userdirs::lost(&ctx, profile, h, &special, &ex, home_access, true)
}

/// `flatpak info --show-permissions`: the effective context as a keyfile
/// (`flatpak_context_save_metadata` with `flatten`), plus flatnix's
/// `[X-DConf]` group when the profile has one.
pub fn render_permissions(ctx: &Context) -> String {
    let mut kf = KeyFile::new();
    ctx.save_metadata(true, &mut kf);
    kf.to_data()
}

/// [+] The launch options that change what the app keeps and how much it
/// may use, as keyfile comments after the permissions (docs/configuration.md,
/// "Ephemeral runs" and "Resource limits"); nothing when neither is set.
/// `flatnix-run --ephemeral` asks for an ephemeral run per launch and is
/// not part of the profile.
pub fn render_options(profile: &Profile) -> String {
    let o = &profile.options;
    let mut s = String::new();
    if o.ephemeral {
        s.push_str(&format!(
            "\n# Ephemeral: ~/.var/app/{} is a fresh, memory-backed directory for each launch, \
             deleted when the app exits\n",
            profile.app_id
        ));
    }
    if let Some(l) = o.limits.as_ref().filter(|l| !l.is_empty()) {
        let mut parts = Vec::new();
        if let Some(v) = l.memory_max {
            parts.push(format!("memoryMax={}", size(v)));
        }
        if let Some(v) = l.cpu_quota {
            parts.push(format!("cpuQuota={}%", v));
        }
        if let Some(v) = l.io_weight {
            parts.push(format!("ioWeight={}", v));
        }
        if let Some(v) = l.tasks_max {
            parts.push(format!("tasksMax={}", v));
        }
        if !o.ephemeral {
            s.push('\n');
        }
        s.push_str(&format!("# Resource limits: {}\n", parts.join(" ")));
    }
    s
}

/// The password stores of the session: the Secret Service API and KWallet
/// (docs/security-tradeoffs.md 4.18). lib/mkprofile/flatnix_mkprofile/
/// context.py SECRET_SERVICE_NAMES keeps the same list for the report (a
/// unit test there compares them).
const SECRET_SERVICE_NAMES: [&str; 4] = [
    "org.freedesktop.secrets",
    "org.kde.kwalletd",
    "org.kde.kwalletd5",
    "org.kde.kwalletd6",
];

/// [+] A keyfile comment after the permissions for each session bus grant
/// that reaches a password store (talk or own of a SECRET_SERVICE_NAMES
/// name, or of a wildcard that covers one): neither service tells one
/// client's secrets from another's. Nothing when there is none.
pub fn render_secret_service(ctx: &Context) -> String {
    let mut s = String::new();
    for (name, pol) in &ctx.session_bus {
        if *pol < Policy::Talk {
            continue;
        }
        let hit = match name.strip_suffix('*') {
            Some(prefix) if prefix.ends_with('.') => SECRET_SERVICE_NAMES.iter().any(|n| n.starts_with(prefix)),
            _ => SECRET_SERVICE_NAMES.contains(&name.as_str()),
        };
        if !hit {
            continue;
        }
        if s.is_empty() {
            s.push('\n');
        }
        if *pol == Policy::Own {
            s.push_str(&format!(
                "# Secret Service: {}=own: while the app runs, the passwords other apps store go to it \
                 (as under Flatpak, see docs/security-tradeoffs.md 4.18)\n",
                name
            ));
        } else {
            s.push_str(&format!(
                "# Secret Service: {}={}: can read every password stored in your unlocked keyrings, \
                 not only its own (as under Flatpak). --no-talk-name={} revokes it \
                 (docs/security-tradeoffs.md 4.18)\n",
                name,
                pol.as_str(),
                name
            ));
        }
    }
    s
}

/// A byte count in the largest unit that divides it (2G, 1536M), as
/// `apps.<name>.limits.memoryMax` is written.
fn size(n: u64) -> String {
    for (unit, shift) in [("T", 40), ("G", 30), ("M", 20), ("K", 10)] {
        if n % (1u64 << shift) == 0 {
            return format!("{}{}", n >> shift, unit);
        }
    }
    n.to_string()
}

/// [+] The grants of Flatpak's override files that were not applied
/// (security-tradeoffs.md 4.6), under a heading after the permissions.
/// Keyfile comments, so that the output stays a keyfile; nothing when
/// there are none. The entries are escaped (Context::ignored_grants).
pub fn render_ignored(ignored: &[String]) -> String {
    if ignored.is_empty() {
        return String::new();
    }
    let mut s =
        String::from("\n# Not applied: grants in Flatpak override files (flatnix applies only their restrictions)\n");
    for g in ignored {
        s.push_str(&format!("#   {}\n", g));
    }
    s
}

/// `flatpak info --file-access`: how the filesystem permissions expose host
/// path `target` (relative paths are taken from the working directory, as
/// Flatpak does): `hidden`, `read-only` or `read-write`. Like Flatpak's, the
/// answer covers the filesystem permissions and the app's own data
/// directory (`~/.var/app/<id>`, hidden for an ephemeral profile), plus flatnix's `extraBinds` and the
/// previous data directories of a renamed app (which Flatpak's leaves
/// out, though its launches expose them too); not the
/// read-only Nix store paths the app runs from, nor portal (document)
/// access.
pub(super) fn file_access(profile: &Profile, ctx: &Context, h: &Host, target: &str) -> Result<&'static str> {
    if profile.cli.is_some() {
        return Err(Error::usage(
            "--file-access is not available for cli profiles: what they see depends on the project \
             directory (docs/cli-sandbox.md). Use --print-bwrap-args",
        ));
    }
    let target = if target.starts_with('/') {
        target.to_string()
    } else {
        let cwd = std::env::current_dir().map_err(|e| Error::usage(format!("current directory: {}", e)))?;
        util::build_filename(&cwd.to_string_lossy(), target)
    };
    let special = host::user_special_dirs(&h.config_home, &h.home);
    let (_, ex, _) = launch_exports(profile, ctx, h, &special);
    Ok(match exposed_mode(&ex, profile, h, &target) {
        FsMode::None => "hidden",
        FsMode::ReadOnly => "read-only",
        _ => "read-write",
    })
}

/// The exports of a launch of the app `profile` with the permissions `ctx`,
/// the permissions as it narrows them (limit_grants), and whether they share
/// the home. Creates nothing.
fn launch_exports(
    profile: &Profile,
    ctx: &Context,
    h: &Host,
    special: &BTreeMap<String, String>,
) -> (Context, Exports, bool) {
    let mut ex = Exports::new(export_guard(h));
    let app_id_dir = format!("{}/.var/app/{}", h.home, profile.app_id);
    // [+] The directories of the ID Flathub renamed the app from, which a
    // launch exposes read-write (run/appdata.rs; docs/updates.md 3.2).
    // `flatpak info --file-access` leaves them out; a launch does not.
    // [+] An ephemeral profile (run/ephemeral.rs) gets an empty directory
    // in place of ~/.var/app/<id>: neither the real one nor the previous
    // IDs' directories are exposed.
    let ephemeral = profile.options.ephemeral;
    let previous = previous_dirs(profile, h, ephemeral, false).expose;
    let own_dir = (!ephemeral).then_some(app_id_dir.as_str());
    writable_binds(ctx, profile, h, &mut ex);
    let mut ctx = ctx.clone();
    let own_paths = Own {
        dir: own_dir,
        previous: &previous,
        also: &[],
    };
    limit_grants(&mut ctx, profile, h, special, &own_paths, true);
    if shares_whole_home(&ctx, profile, h, special, &own_paths) {
        let own: Vec<String> = own_dir
            .map(str::to_string)
            .into_iter()
            .chain(previous.clone())
            .collect();
        let over = over_own_data(h, &own, &used_dirs(&ctx, false));
        ex.keep_visible(over.into_iter().map(|(d, _)| d).collect());
    }
    let (_, home_access) = export_context(&ctx, &mut ex, h, special, own_dir, &previous, false, false);
    (ctx, ex, home_access)
}

/// How a launch exposes absolute host path `target`: the exports `ex`
/// computed from the filesystem permissions, then `extraBinds`. Shared by
/// `--file-access` and the file-argument hint (`file_argument_hints`).
pub(super) fn exposed_mode(ex: &Exports, profile: &Profile, h: &Host, target: &str) -> FsMode {
    let mut mode = ex.path_get_mode(target);
    // extraBinds are mounted after the exports (prepare_full): a bind of a
    // path to itself decides for what is below it; a bind elsewhere adds a
    // second way in.
    let canonical = util::canonicalize_filename(target);
    for b in &profile.permissions.extra_binds {
        let src = expand_bind_path(&b.src, h, false);
        let dest = expand_bind_path(b.dest.as_deref().unwrap_or(&b.src), h, true);
        if !util::has_path_prefix(&canonical, &util::canonicalize_filename(&src)) {
            continue;
        }
        let m = if masked_by_bind(ex, h, &src, target) {
            FsMode::None
        } else if b.mode == "ro" {
            FsMode::ReadOnly
        } else {
            FsMode::ReadWrite
        };
        mode = if src == dest { m } else { mode.max(m) };
    }
    // the runtime override directory stays masked below every export
    // (export_context) and every bind of a parent (mask_hidden_below)
    if let Some(ov) = user_overrides_real(h).filter(|ov| !ex.keeps(ov)) {
        if util::has_path_prefix(&realpath_existing_prefix(target), &ov) {
            mode = FsMode::None;
        }
    }
    mode
}

/// Whether a bind of `src` masks host path `target`: it is in a hidden
/// directory (hidden_config) that `src` holds (mask_hidden_below).
fn masked_by_bind(ex: &Exports, h: &Host, src: &str, target: &str) -> bool {
    let real = realpath_existing_prefix(target);
    let src = realpath_existing_prefix(src);
    places(&hidden_config(h))
        .iter()
        .any(|d| util::has_path_prefix(&real, d) && relative_below(d, &src).is_some() && !ex.keeps(d))
}

/// A command-line argument that names an existing host file the sandbox
/// will not see (`file_argument_hints`).
#[derive(Debug, PartialEq, Eq)]
pub struct HiddenArg {
    /// The argument as given.
    pub arg: String,
    /// The `--filesystem=` value that would expose it read-only: its
    /// directory (the argument itself when it is a directory, or a file
    /// directly in the home directory or one of its parents).
    pub grant: String,
}

/// The arguments in `args` that are paths of existing host files (absolute,
/// or relative to `cwd`) which the sandbox does not see (`mode` says
/// `None`), for the hint a terminal launch prints (docs/interfaces.md 2).
/// Path-based only: options (`-...`), URIs, non-UTF-8 arguments, and paths
/// no permission can expose (`reserved`: the store, `/usr`, `/etc`, ...)
/// are skipped. `home` turns a grant below it into `~/...`.
pub fn file_argument_hints(
    args: &[OsString],
    cwd: &str,
    home: &str,
    mode: &dyn Fn(&str) -> FsMode,
    reserved: &dyn Fn(&str) -> bool,
) -> Vec<HiddenArg> {
    let mut out = Vec::new();
    for a in args {
        let Some(a) = a.to_str() else {
            continue;
        };
        if a.is_empty() || a.starts_with('-') || a.contains("://") || a.chars().any(char::is_control) {
            continue;
        }
        let abs = if a.starts_with('/') {
            util::canonicalize_filename(a)
        } else {
            util::canonicalize_filename(&util::build_filename(cwd, a))
        };
        let Some(real) = util::realpath(&abs) else {
            continue;
        };
        if reserved(&abs) || reserved(&real) || mode(&abs) > FsMode::None {
            continue;
        }
        let home = home.trim_end_matches('/');
        let dir = if util::is_dir(&real) {
            abs.clone()
        } else {
            let parent = util::dirname(&abs);
            // a file directly in the home directory (or in /, /home, ...):
            // grant the file, not everything around it
            if parent == "/" || (!home.is_empty() && util::has_path_prefix(home, &parent)) {
                abs.clone()
            } else {
                parent
            }
        };
        let location = if !home.is_empty() && dir == home {
            "home".to_string()
        } else if !home.is_empty() && util::has_path_prefix(&dir, home) {
            format!("~{}", &dir[home.len()..])
        } else if dir == "/" {
            "host".to_string()
        } else {
            dir
        };
        out.push(HiddenArg {
            arg: a.to_string(),
            grant: crate::context::unparse_filesystem_flags(&location, FsMode::ReadOnly),
        });
    }
    out
}

/// The hint line for `h` (without the program prefix). The grant is
/// written as a Nix string.
pub fn file_argument_hint_text(h: &HiddenArg) -> String {
    format!(
        "{} is not visible in the sandbox. Open it via the desktop entry or file chooser, \
         or grant apps.<name>.{}",
        h.arg,
        filesystem_permission(&h.grant)
    )
}

/// `s` as a Nix string.
pub(super) fn nix_string(s: &str) -> String {
    let nix = s.replace('\\', "\\\\").replace('"', "\\\"").replace("${", "\\${");
    format!("\"{}\"", nix)
}

/// The setting that grants `grant`, a filesystem permission, as Nix.
pub(super) fn filesystem_permission(grant: &str) -> String {
    format!("permissions = [ {} ]", nix_string(&format!("--filesystem={}", grant)))
}

/// What makes a launcher entry's profile its sandbox: the profile without
/// the entry's own command (`command.default`), its desktop files and the
/// path of its closure file, plus that closure's contents. Errors if the
/// profile does not parse or names another app ID.
fn launcher_sandbox_key(real: &str, app_id: &str) -> std::result::Result<Value, String> {
    let text = std::fs::read_to_string(real).map_err(|e| e.to_string())?;
    let mut v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if v.get("appId").and_then(Value::as_str) != Some(app_id) {
        return Err(format!("its appId is not {}", app_id));
    }
    let closure = match v.get("storeClosure").and_then(Value::as_str) {
        Some(c) => std::fs::read_to_string(c).map_err(|e| format!("{}: {}", c, e))?,
        None => String::new(),
    };
    if let Some(o) = v.as_object_mut() {
        o.remove("storeClosure");
        if let Some(c) = o.get_mut("command").and_then(Value::as_object_mut) {
            c.remove("default");
        }
        if let Some(m) = o.get_mut("match").and_then(Value::as_object_mut) {
            m.remove("desktopFiles");
        }
    }
    Ok(json!({"profile": v, "closure": closure}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases shared with the builder's `_size` (lib/tests/test_mkprofile.py
    /// reads the same file): the two formatters must agree.
    #[test]
    fn size_matches_the_shared_cases() {
        let f: serde_json::Value =
            serde_json::from_str(include_str!("../../../tests/fixtures/size-format.json")).unwrap();
        let cases = f["cases"].as_array().unwrap();
        assert!(!cases.is_empty());
        for c in cases {
            let n = c[0].as_u64().unwrap_or_else(|| panic!("{} is not a u64", c[0]));
            assert_eq!(size(n), c[1].as_str().unwrap(), "size({})", n);
        }
    }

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
        assert!(
            e.msg.starts_with("no flatnix app org.example.Other is installed."),
            "{}",
            e.msg
        );
        assert!(e.msg.contains("--profile <profile.json>"), "{}", e.msg);
        // the searched directories (they name the home directory) are left out
        assert!(!e.msg.contains(&d), "{}", e.msg);
        let e = find_profile("../../etc/passwd", &dirs, &|_| true).unwrap_err();
        assert!(e.msg.contains("not an app ID"), "{}", e.msg);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn find_profile_falls_back_to_launcher_entries() {
        let d = std::env::temp_dir().join(format!("flatnix-info-launch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let d = d.to_str().unwrap().to_string();
        let fd = format!("{}/a/flatnix", d);
        std::fs::create_dir_all(&fd).unwrap();
        let write = |n: &str, id: &str, arg: &str, closure: &str| {
            let c = format!("{}/{}.closure", fd, n);
            std::fs::write(&c, closure).unwrap();
            let v = json!({"appId": id, "storeClosure": c,
                           "command": {"default": ["/x/app", arg], "path": []},
                           "match": {"desktopFiles": [format!("{}.desktop", n)]},
                           "permissions": {}});
            std::fs::write(format!("{}/{}.profile.json", fd, n), v.to_string()).unwrap();
        };
        write("org.example.App@b-entry", "org.example.App", "b", "/s/x\n");
        write("org.example.App@a-entry", "org.example.App", "a", "/s/x\n");
        write("org.example.AppTwo@x", "org.example.AppTwo", "", "");
        // an empty entry name is no launcher profile
        std::fs::write(format!("{}/org.example.App@.profile.json", fd), "{}").unwrap();
        let dirs = vec![format!("{}/a", d)];
        // only launcher profiles, the same sandbox: the first by name
        let got = find_profile("org.example.App", &dirs, &|_| true).unwrap();
        assert!(got.ends_with("/org.example.App@a-entry.profile.json"), "{}", got);
        // another app ID that starts the same is not taken
        assert!(find_profile("org.example.Ap", &dirs, &|_| true).is_err());
        // outside the store: refused, not skipped
        let e = find_profile("org.example.App", &dirs, &|_| false).unwrap_err();
        assert!(e.msg.contains("not a file in the Nix store"), "{}", e.msg);
        // a different sandbox (another closure): refused, whatever sorts first
        write("org.example.App@0-other", "org.example.App", "a", "/s/y\n");
        let e = find_profile("org.example.App", &dirs, &|_| true).unwrap_err();
        assert!(e.msg.contains("whose sandboxes differ"), "{}", e.msg);
        // a profile that names another app ID: refused
        write("org.example.App@0-other", "org.example.Evil", "a", "/s/x\n");
        let e = find_profile("org.example.App", &dirs, &|_| true).unwrap_err();
        assert!(e.msg.contains("appId is not org.example.App"), "{}", e.msg);
        // the app's own profile wins over them
        std::fs::write(format!("{}/org.example.App.profile.json", fd), "{}").unwrap();
        let got = find_profile("org.example.App", &dirs, &|_| true).unwrap();
        assert!(got.ends_with("/org.example.App.profile.json"), "{}", got);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn file_argument_hints_for_hidden_host_files() {
        let d = std::env::temp_dir().join(format!("flatnix-info-hint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let d = d.to_str().unwrap().to_string();
        let home = format!("{}/home", d);
        for sub in ["home/docs", "home/shared", "elsewhere", "home/odd\"${x}:y"] {
            std::fs::create_dir_all(format!("{}/{}", d, sub)).unwrap();
        }
        for f in [
            "home/docs/a.txt",
            "home/shared/b.txt",
            "elsewhere/c.txt",
            "home/top.txt",
        ] {
            std::fs::write(format!("{}/{}", d, f), "").unwrap();
        }
        std::fs::write(format!("{}/home/odd\"${{x}}:y/e.txt", d), "").unwrap();
        let home_c = home.clone();
        // the sandbox sees ~/shared; ~/reserved stands for /usr, the store, ...
        let mode = move |p: &str| {
            if util::has_path_prefix(p, &format!("{}/shared", home_c)) {
                FsMode::ReadOnly
            } else {
                FsMode::None
            }
        };
        let reserved = |_: &str| false;
        let args: Vec<OsString> = [
            "docs/a.txt",
            "shared/b.txt",
            "missing.txt",
            "--option=docs/a.txt",
            "-",
            "https://example.org/x",
            &format!("{}/elsewhere/c.txt", d),
            &format!("{}/docs", home),
            "./top.txt",
            "odd\"${x}:y/e.txt",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        let got = file_argument_hints(&args, &home, &home, &mode, &reserved);
        let (c_txt, docs) = (format!("{}/elsewhere/c.txt", d), format!("{}/docs", home));
        let want = vec![
            ("docs/a.txt", "~/docs:ro".to_string()),
            (c_txt.as_str(), format!("{}/elsewhere:ro", d)),
            (docs.as_str(), "~/docs:ro".to_string()),
            ("./top.txt", "~/top.txt:ro".to_string()),
            ("odd\"${x}:y/e.txt", "~/odd\"${x}\\:y:ro".to_string()),
        ];
        let got_pairs: Vec<(&str, String)> = got.iter().map(|h| (h.arg.as_str(), h.grant.clone())).collect();
        assert_eq!(got_pairs, want);
        assert_eq!(
            file_argument_hint_text(&got[0]),
            "docs/a.txt is not visible in the sandbox. Open it via the desktop entry or file chooser, \
             or grant apps.<name>.permissions = [ \"--filesystem=~/docs:ro\" ]"
        );
        // a Nix string: quotes, backslashes and interpolations escaped
        assert!(
            file_argument_hint_text(&got[4]).ends_with(r#"[ "--filesystem=~/odd\"\${x}\\:y:ro" ]"#),
            "{}",
            file_argument_hint_text(&got[4])
        );
        // a reserved path (or one below it) gets no hint
        let none = file_argument_hints(&args, &home, &home, &mode, &|p: &str| p.starts_with(&d));
        assert_eq!(none, vec![]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn secret_service_grants_are_marked() {
        let mut c = Context::new();
        for a in [
            "--talk-name=org.freedesktop.secrets",
            "--talk-name=org.freedesktop.Notifications",
            "--own-name=org.kde.kwalletd6",
        ] {
            c.apply_finish_arg(a).unwrap();
        }
        // see is not enough to call it
        c.session_bus.insert("org.kde.kwalletd5".into(), Policy::See);
        let s = render_secret_service(&c);
        assert!(
            s.contains(
                "# Secret Service: org.freedesktop.secrets=talk: can read every password stored in your \
                 unlocked keyrings, not only its own (as under Flatpak). \
                 --no-talk-name=org.freedesktop.secrets revokes it"
            ),
            "{}",
            s
        );
        assert!(
            s.contains("# Secret Service: org.kde.kwalletd6=own: while the app runs"),
            "{}",
            s
        );
        assert!(!s.contains("kwalletd5") && !s.contains("Notifications"), "{}", s);
        // every line a keyfile comment
        assert!(s.lines().all(|l| l.is_empty() || l.starts_with('#')), "{}", s);
        // a wildcard that covers one
        let mut w = Context::new();
        w.apply_finish_arg("--talk-name=org.freedesktop.*").unwrap();
        assert!(render_secret_service(&w).contains("org.freedesktop.*=talk"));
        let mut none = Context::new();
        none.apply_finish_arg("--talk-name=org.freedesktop.secretsX").unwrap();
        none.apply_finish_arg("--talk-name=org.gnome.*").unwrap();
        assert_eq!(render_secret_service(&none), "");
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
