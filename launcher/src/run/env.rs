// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Sandbox environment (architecture.md 6.6). Stricter than Flatpak 1.18.6,
//! which forwards the whole host environment: envp is built from an
//! allowlist plus Flatpak's own defaults.

use std::collections::{BTreeMap, BTreeSet};

/// Host variables copied into the sandbox when set (architecture.md 6.6).
pub const HOST_ENV_ALLOWLIST: &[&str] = &[
    // identity / locale
    "HOME",
    "USER",
    "LOGNAME",
    "USERNAME",
    "REAL_NAME",
    "HOSTNAME",
    "EMAIL_ADDRESS",
    "TERM",
    "COLORTERM",
    "LANG",
    "LANGUAGE",
    "LC_*",
    // session
    "GDMSESSION",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "XDG_SESSION_TYPE",
    "XDG_SESSION_CLASS",
    "DESKTOP_SESSION",
    "XDG_SEAT",
    "XDG_VTNR",
    "TZ",
    // display (subject to the socket logic)
    "DISPLAY",
    "WAYLAND_DISPLAY",
    // toolkit and display hints
    "GTK_THEME",
    "GTK_IM_MODULE",
    "QT_IM_MODULE",
    "QT_IM_MODULES",
    "XMODIFIERS",
    "SDL_IM_MODULE",
    "GDK_SCALE",
    "GDK_DPI_SCALE",
    "QT_SCALE_FACTOR",
    "QT_SCREEN_SCALE_FACTORS",
    "QT_AUTO_SCREEN_SCALE_FACTOR",
    "QT_ENABLE_HIGHDPI_SCALING",
    "QT_QPA_PLATFORM",
    "QT_QPA_PLATFORMTHEME",
    "QT_WAYLAND_DISABLE_WINDOWDECORATION",
    "QT_STYLE_OVERRIDE",
    "XCURSOR_THEME",
    "XCURSOR_SIZE",
    "MOZ_ENABLE_WAYLAND",
    "NIXOS_OZONE_WL",
    "ELECTRON_OZONE_PLATFORM_HINT",
    "SDL_VIDEODRIVER",
    "_JAVA_AWT_WM_NONREPARENTING",
    "GTK_USE_PORTAL",
    // accessibility
    "NO_AT_BRIDGE",
    "ACCESSIBILITY_ENABLED",
    "QT_LINUX_ACCESSIBILITY_ALWAYS_ON",
    // GPU selection
    "DRI_PRIME",
    "__NV_PRIME_RENDER_OFFLOAD",
    "__NV_PRIME_RENDER_OFFLOAD_PROVIDER",
    "__GLX_VENDOR_LIBRARY_NAME",
    "__VK_LAYER_NV_optimus",
    "LIBVA_DRIVER_NAME",
    "VDPAU_DRIVER",
    "MESA_LOADER_DRIVER_OVERRIDE",
    // startup notification / activation and launcher bookkeeping (Flatpak
    // passes the whole host environment; these are what apps act on)
    "XDG_ACTIVATION_TOKEN",
    "DESKTOP_STARTUP_ID",
    "GIO_LAUNCHED_DESKTOP_FILE",
    "GIO_LAUNCHED_DESKTOP_FILE_PID",
    // proxies (the network share decides whether they are usable)
    "http_proxy",
    "https_proxy",
    "ftp_proxy",
    "no_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "FTP_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    // Nix (rewritten to its store path, see `sandbox_locale_archive`)
    "LOCALE_ARCHIVE",
    // [+] glibc's versioned names (read first): Home Manager on a non-NixOS
    // host sets only LOCALE_ARCHIVE_2_27
    "LOCALE_ARCHIVE_2_27",
    "LOCALE_ARCHIVE_2_11",
];

/// [+] The locale-archive variables: glibc >= 2.27 reads
/// `LOCALE_ARCHIVE_2_27` and Nix's glibc patch `LOCALE_ARCHIVE_2_11`
/// before `LOCALE_ARCHIVE`.
pub const LOCALE_ARCHIVE_VARS: [&str; 3] = ["LOCALE_ARCHIVE", "LOCALE_ARCHIVE_2_27", "LOCALE_ARCHIVE_2_11"];

/// Only in `probe-hook` builds.
pub const PROBE_PATTERN: &str = "PROBE_*";

/// Flatpak's `PS1` default.
pub const PS1: &str = "[📦 $FLATPAK_ID \\W]\\$ ";

fn matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => pattern == name,
    }
}

/// True if `name` may be copied from the host.
pub fn host_allowed(name: &str, extra: &[String], probe: bool) -> bool {
    HOST_ENV_ALLOWLIST.iter().any(|p| matches(p, name))
        || extra.iter().any(|e| e == name)
        || (probe && matches(PROBE_PATTERN, name))
}

/// Step 1 of architecture.md 6.6: filter the host environment.
fn filter_host_env(host: &BTreeMap<String, String>, extra: &[String], probe: bool) -> BTreeMap<String, String> {
    host.iter()
        .filter(|(k, _)| host_allowed(k, extra, probe))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// [+] `LOCALE_ARCHIVE` inside the sandbox. The host value is usually
/// /run/current-system/sw/lib/locale/locale-archive, which does not exist in
/// the sandbox; the launcher binds the store path behind it, so the variable
/// must name that path (`realpath`), or glibc falls back to the C locale.
/// `None`: unset it (not in the store, or unresolvable).
pub fn sandbox_locale_archive(value: &str, realpath: impl Fn(&str) -> Option<String>) -> Option<String> {
    let r = realpath(value)?;
    crate::util::store_root(&r)?;
    // [+] only a locale archive: its store root is bound
    if crate::util::basename(&r) != "locale-archive" {
        return None;
    }
    Some(r)
}

/// [+] `sandbox_locale_archive` for each of `LOCALE_ARCHIVE_VARS` in
/// `env`: rewritten, or removed. Returns the store roots to bind.
fn sandbox_locale_archives(
    env: &mut BTreeMap<String, String>,
    realpath: impl Fn(&str) -> Option<String>,
) -> BTreeSet<String> {
    let mut roots = BTreeSet::new();
    for k in LOCALE_ARCHIVE_VARS {
        let Some(v) = env.get(k).cloned() else { continue };
        match sandbox_locale_archive(&v, &realpath) {
            Some(r) => {
                roots.extend(crate::util::store_root(&r));
                env.insert(k.to_string(), r);
            }
            None => {
                env.remove(k);
            }
        }
    }
    roots
}

/// The variables that a sandbox gets from the launcher's own environment
/// (`filter_host_env`), and the store roots of the locale archives in them.
/// Nothing else gives these roots: with variables that an app chose for its
/// sub-sandbox, it would choose what it sees of the store.
pub fn from_host(extra: &[String], probe: bool) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let mut env = filter_host_env(&host_env(), extra, probe);
    let roots = sandbox_locale_archives(&mut env, crate::util::realpath);
    (env, roots)
}

/// [+] `XDG_SESSION_TYPE` for the display the sandbox actually has
/// (architecture.md 6.6 step 6). Call it after the socket logic has set or
/// unset `DISPLAY` and `WAYLAND_SOCKET`.
///
/// `wayland_socket`: the launch bound a Wayland socket (the session's, or a
/// relaunch caller's display). `WAYLAND_DISPLAY` alone does not count: an
/// app granted Wayland on a session without a compositor socket keeps the
/// host's value, as in Flatpak (`flatpak_run_add_wayland_args`), and it
/// names nothing. A bound socket counts when `WAYLAND_DISPLAY` is unset:
/// the launcher then bound the default `wayland-0` and, as Flatpak, does
/// not set the variable, and libwayland falls back to that name. Only an
/// empty value names nothing. X11 is there when `DISPLAY` is set (the X11
/// logic unsets it otherwise).
///
/// Chromium 140 to 156 (Electron 38 to 45) pick their Ozone platform from
/// `XDG_SESSION_TYPE` alone (`ui/linux/display_server_utils.cc`,
/// `SetOzonePlatformForLinuxIfNeeded`): an app with only X11 on a Wayland
/// session picks Wayland and exits ("Failed to connect to Wayland display"),
/// and one with only Wayland on a session whose type is unset or `tty` (a
/// compositor started from a console) picks X11 and exits ("Missing X server
/// or $DISPLAY"). Qt 5 and 6 use the session type to order their platform
/// plugins. Chromium 157 checks which display it can reach first and uses
/// the session type only to break ties; this is the same rule, applied for
/// every program in the sandbox: when exactly one display is reachable, the
/// session type names it, otherwise the host's value stays.
///
/// `app_sets_it`: the context `[Environment]` sets or unsets the variable
/// (Flathub's `--env=`, `apps.<name>.environment`, an override), or a Spawn
/// or relaunch caller passes it explicitly (`--env-fd`, `--unset-env`);
/// that value wins and nothing changes. Returns the previous value when it
/// changed it.
pub fn match_session_type(
    env: &mut BTreeMap<String, String>,
    wayland_socket: bool,
    app_sets_it: bool,
) -> Option<Option<String>> {
    if app_sets_it {
        return None;
    }
    let want = match displays(env, wayland_socket) {
        (true, false) => "wayland",
        (false, true) => "x11",
        _ => return None,
    };
    if env.get("XDG_SESSION_TYPE").map(String::as_str) == Some(want) {
        return None;
    }
    Some(env.insert("XDG_SESSION_TYPE".into(), want.into()))
}

/// Whether the sandbox has a Wayland and an X11 display, by its environment
/// and by whether its Wayland socket is bound.
pub fn displays(env: &BTreeMap<String, String>, wayland_socket: bool) -> (bool, bool) {
    let set = |k: &str| env.get(k).is_some_and(|v| !v.is_empty());
    let wayland =
        (wayland_socket && env.get("WAYLAND_DISPLAY").map_or(true, |v| !v.is_empty())) || set("WAYLAND_SOCKET");
    (wayland, set("DISPLAY"))
}

/// A Spawn or relaunch caller sets (`--env-fd`) or unsets (`--unset-env`)
/// `key` explicitly. flatpak-portal puts only the caller's explicit
/// variables into `--env-fd`, not its whole environment.
pub fn caller_names(env: &[(String, String)], unset_env: &[String], key: &str) -> bool {
    env.iter().any(|(k, _)| k == key) || unset_env.iter().any(|k| k == key)
}

/// The current process environment as a map (non-UTF-8 entries are dropped).
pub fn host_env() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn allowlist_filters() {
        let host = m(&[
            ("HOME", "/home/u"),
            ("LC_TIME", "de_CH.UTF-8"),
            ("LD_PRELOAD", "/evil.so"),
            ("SSH_AUTH_SOCK", "/run/user/1/ssh"),
            ("GDK_BACKEND", "x11"),
            ("AWS_SECRET_ACCESS_KEY", "x"),
            ("PROBE_HOST_NS", "1"),
            ("MY_VAR", "1"),
            ("WAYLAND_DISPLAY", "wayland-1"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1/bus"),
            ("PATH", "/run/current-system/sw/bin"),
            ("XDG_DATA_DIRS", "/run/current-system/sw/share"),
        ]);
        let f = filter_host_env(&host, &[], false);
        let keys: Vec<&str> = f.keys().map(|s| s.as_str()).collect();
        assert_eq!(keys, vec!["HOME", "LC_TIME", "WAYLAND_DISPLAY"]);
        let f = filter_host_env(&host, &["MY_VAR".to_string()], true);
        assert!(f.contains_key("MY_VAR"));
        assert!(f.contains_key("PROBE_HOST_NS"));
        assert!(!f.contains_key("LD_PRELOAD"));
        assert!(!f.contains_key("GDK_BACKEND"));
        // activation tokens and proxies reach the app, as in Flatpak
        let host = m(&[
            ("XDG_ACTIVATION_TOKEN", "t"),
            ("DESKTOP_STARTUP_ID", "s"),
            ("https_proxy", "http://p:3128"),
            ("NO_PROXY", "localhost"),
            ("GIO_LAUNCHED_DESKTOP_FILE_PID", "1"),
        ]);
        assert_eq!(filter_host_env(&host, &[], false).len(), 5);
    }

    #[test]
    fn session_type_names_the_only_display() {
        // `socket`: the launch bound a Wayland socket
        let run = |pairs: &[(&str, &str)], socket: bool, app: bool| {
            let mut e = m(pairs);
            let old = match_session_type(&mut e, socket, app);
            (e.get("XDG_SESSION_TYPE").cloned(), old)
        };
        // the bug report: Flathub grants x11 only, the session is Wayland
        assert_eq!(
            run(&[("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")], false, false),
            (Some("x11".into()), Some(Some("wayland".into())))
        );
        // Wayland granted but no compositor socket (an X11 session): the
        // host's WAYLAND_DISPLAY stays set, as in Flatpak, and names nothing
        assert_eq!(
            run(
                &[
                    ("XDG_SESSION_TYPE", "wayland"),
                    ("DISPLAY", ":0"),
                    ("WAYLAND_DISPLAY", "wayland-1")
                ],
                false,
                false
            ),
            (Some("x11".into()), Some(Some("wayland".into())))
        );
        // the inverse: Wayland only (x11 withheld by the policy) on a
        // compositor started from a console, or without logind
        for host in [&[("XDG_SESSION_TYPE", "tty")][..], &[("XDG_SESSION_TYPE", "x11")], &[]] {
            let mut p = host.to_vec();
            p.push(("WAYLAND_DISPLAY", "wayland-0"));
            assert_eq!(run(&p, true, false).0.as_deref(), Some("wayland"), "{:?}", host);
        }
        // the default socket bound without WAYLAND_DISPLAY (the launcher's
        // environment had none: wayland-0 is bound and the variable stays
        // unset, as in Flatpak; libwayland falls back to wayland-0)
        assert_eq!(
            run(&[("XDG_SESSION_TYPE", "tty")], true, false),
            (Some("wayland".into()), Some(Some("tty".into())))
        );
        for t in ["wayland", "x11"] {
            let both = [("XDG_SESSION_TYPE", t), ("DISPLAY", ":0")];
            assert_eq!(run(&both, true, false), (Some(t.into()), None));
        }
        assert_eq!(
            run(&[("WAYLAND_SOCKET", "3")], false, false),
            (Some("wayland".into()), Some(None))
        );
        // unchanged: already right, both displays (the host's value breaks
        // the tie, as in Chromium 157), no display, empty values
        assert_eq!(
            run(&[("XDG_SESSION_TYPE", "x11"), ("DISPLAY", ":0")], false, false),
            (Some("x11".into()), None)
        );
        for t in ["wayland", "x11", "tty"] {
            let both = [
                ("XDG_SESSION_TYPE", t),
                ("DISPLAY", ":0"),
                ("WAYLAND_DISPLAY", "wayland-0"),
            ];
            assert_eq!(run(&both, true, false), (Some(t.into()), None));
            assert_eq!(run(&[("XDG_SESSION_TYPE", t)], false, false), (Some(t.into()), None));
            let dangling = [("XDG_SESSION_TYPE", t), ("WAYLAND_DISPLAY", "wayland-0")];
            assert_eq!(run(&dangling, false, false), (Some(t.into()), None));
            let empty = [("XDG_SESSION_TYPE", t), ("DISPLAY", ""), ("WAYLAND_DISPLAY", "")];
            assert_eq!(run(&empty, true, false), (Some(t.into()), None));
        }
        assert_eq!(run(&[], false, false), (None, None));
        // the app's own [Environment] wins (set, or unset: absent here)
        assert_eq!(
            run(&[("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")], false, true),
            (Some("wayland".into()), None)
        );
        assert_eq!(run(&[("DISPLAY", ":0")], false, true), (None, None));
    }

    #[test]
    fn caller_names_set_or_unset() {
        let env = vec![("XDG_SESSION_TYPE".to_string(), "wayland".to_string())];
        let unset = vec!["XDG_SESSION_TYPE".to_string()];
        assert!(caller_names(&env, &[], "XDG_SESSION_TYPE"));
        assert!(caller_names(&[], &unset, "XDG_SESSION_TYPE"));
        assert!(!caller_names(&env, &unset, "DISPLAY"));
        assert!(!caller_names(&[], &[], "XDG_SESSION_TYPE"));
    }

    #[test]
    fn locale_archive_is_resolved() {
        let rp = |p: &str| match p {
            "/run/current-system/sw/lib/locale/locale-archive" => {
                Some("/nix/store/0123456789abcdfghijklmnpqrsvwxyz-glibc-locales-2.40/lib/locale/locale-archive".into())
            }
            "/home/u/archive" => Some("/home/u/archive".into()),
            _ => None,
        };
        assert_eq!(
            sandbox_locale_archive("/run/current-system/sw/lib/locale/locale-archive", rp).as_deref(),
            Some("/nix/store/0123456789abcdfghijklmnpqrsvwxyz-glibc-locales-2.40/lib/locale/locale-archive")
        );
        assert_eq!(sandbox_locale_archive("/home/u/archive", rp), None);
        assert_eq!(sandbox_locale_archive("/missing", rp), None);
        // a store path that is not a locale archive: its root is not bound
        let rp2 = |p: &str| Some(p.to_string());
        assert_eq!(
            sandbox_locale_archive("/nix/store/0123456789abcdfghijklmnpqrsvwxyz-nixos-system", rp2), // pragma: allowlist secret
            None
        );
    }

    /// [+] Home Manager on a non-NixOS host sets only `LOCALE_ARCHIVE_2_27`
    /// (glibc >= 2.27 reads it before `LOCALE_ARCHIVE`): it is kept,
    /// rewritten to its store path and its root bound, like `LOCALE_ARCHIVE`.
    #[test]
    fn versioned_locale_archive_is_kept() {
        for v in ["LOCALE_ARCHIVE", "LOCALE_ARCHIVE_2_27", "LOCALE_ARCHIVE_2_11"] {
            assert!(host_allowed(v, &[], false), "{}", v);
        }
        assert!(!host_allowed("LOCALE_ARCHIVE_X", &[], false));
        let archive = "/nix/store/0123456789abcdfghijklmnpqrsvwxyz-glibc-locales-2.40/lib/locale/locale-archive";
        let rp = |p: &str| match p {
            "/home/u/.nix-profile/lib/locale/locale-archive" => Some(archive.to_string()),
            "/home/u/archive" => Some("/home/u/archive".into()),
            _ => None,
        };
        let mut env: BTreeMap<String, String> = [
            ("LOCALE_ARCHIVE_2_27", "/home/u/.nix-profile/lib/locale/locale-archive"),
            ("LOCALE_ARCHIVE_2_11", "/home/u/archive"),
            ("LANG", "de_DE.UTF-8"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let roots = sandbox_locale_archives(&mut env, rp);
        assert_eq!(env.get("LOCALE_ARCHIVE_2_27").map(String::as_str), Some(archive));
        assert!(!env.contains_key("LOCALE_ARCHIVE_2_11"));
        assert!(!env.contains_key("LOCALE_ARCHIVE"));
        assert_eq!(env.get("LANG").map(String::as_str), Some("de_DE.UTF-8"));
        assert_eq!(
            roots.into_iter().collect::<Vec<_>>(),
            vec!["/nix/store/0123456789abcdfghijklmnpqrsvwxyz-glibc-locales-2.40".to_string()]
        );
    }
}
