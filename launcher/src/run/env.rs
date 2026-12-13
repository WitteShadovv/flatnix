// SPDX-License-Identifier: LGPL-2.1-or-later
//
// Sandbox environment (architecture.md 6.6). Deliberately stricter than
// Flatpak 1.18.6, which forwards the whole host environment: envp is built
// from an allowlist plus Flatpak's own defaults.

use std::collections::BTreeMap;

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
];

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
pub fn filter_host_env(host: &BTreeMap<String, String>, extra: &[String], probe: bool) -> BTreeMap<String, String> {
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
    Some(r)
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
        // parity review U2: activation tokens and proxies reach the app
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
    }
}
