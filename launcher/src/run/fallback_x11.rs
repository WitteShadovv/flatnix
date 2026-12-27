// SPDX-License-Identifier: GPL-3.0-or-later
//
//! [+] The launch environment that does not name the session's Wayland
//! socket (docs/security-tradeoffs.md 2.1). `fallback-x11` grants X11 when
//! `has-wayland` is false, and `has-wayland` looks only at
//! `$XDG_RUNTIME_DIR/${WAYLAND_DISPLAY:-wayland-0}` (Flatpak's semantics,
//! kept). A launch from a D-Bus or systemd activation environment that
//! lacks WAYLAND_DISPLAY, on a compositor whose socket is not wayland-0,
//! therefore gets X11 on a Wayland session. The launcher keeps that grant
//! (withholding it would leave the app with no display) but says so.

use crate::util;

/// libwayland's `wl_display_add_socket_auto` tries wayland-0 to wayland-31;
/// the scan probes at most this many candidates.
const MAX_PROBES: usize = 32;

/// `wayland-<digits>`: the names a compositor picks on its own.
fn auto_socket_number(name: &str) -> Option<u32> {
    let n = name.strip_prefix("wayland-")?;
    if n.is_empty() || !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    n.parse().ok()
}

/// The `wayland-N` sockets directly in `dir` (the real runtime directory,
/// never the per-app one; no recursion) that a compositor listens on,
/// in numeric order. `skip` is the display `has-wayland` already tested
/// (a name, or an absolute path); `.lock` files, hidden names and other
/// names are ignored.
pub fn live_wayland_sockets(dir: &str, skip: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut cands: Vec<(u32, String)> = rd
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| Some((auto_socket_number(&n)?, n)))
        .filter(|(_, n)| n != skip && util::build_filename(dir, n) != skip)
        .collect();
    cands.sort();
    cands
        .into_iter()
        .take(MAX_PROBES)
        .filter(|(_, n)| util::accepts_connect(&util::build_filename(dir, n)))
        .map(|(_, n)| n)
        .collect()
}

/// What the launcher knows when it reports on the X11 fallback.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// `options.x11`.
    pub policy: &'a str,
    /// The context grants `fallback-x11` unconditionally.
    pub fallback_granted: bool,
    /// X11 resolved as allowed.
    pub x11_allowed: bool,
    pub has_wayland: bool,
    /// WAYLAND_SOCKET is set: the compositor connection came as an fd.
    pub wayland_socket_set: bool,
    /// DISPLAY names an X server the app really gets.
    pub display_ok: bool,
    /// WAYLAND_DISPLAY of the launch environment (None: unset).
    pub wayland_display: Option<&'a str>,
    /// XDG_SESSION_TYPE of the launch environment.
    pub session_type: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hint {
    None,
    Debug(String),
    Warn(String),
}

/// Whether the runtime directory is worth a scan: X11 came from
/// `fallback-x11` because no Wayland display was found. Normal launches do
/// no extra I/O.
pub fn needs_scan(f: &Facts) -> bool {
    f.policy != "deny" && f.fallback_granted && f.x11_allowed && !f.has_wayland && !f.wayland_socket_set && f.display_ok
}

/// The report for live Wayland sockets `live` the launch did not use.
/// `wayland-preferred` promises no X11 while the session has a Wayland
/// display, so breaking it is a warning, except on an X11 session (a nested
/// compositor). `XDG_SESSION_TYPE=tty` is not taken for X11: logind reports
/// it for startx and for a Wayland compositor started from a VT alike.
/// `flatpak` makes no such promise: debug only.
pub fn assess(f: &Facts, live: &[String]) -> Hint {
    if !needs_scan(f) || live.is_empty() {
        return Hint::None;
    }
    let list = live.join(", ");
    let advice = "start it from the session environment or import WAYLAND_DISPLAY into the systemd/D-Bus \
                  activation environment (systemctl --user import-environment WAYLAND_DISPLAY, \
                  dbus-update-activation-environment --systemd WAYLAND_DISPLAY)";
    let what = match f.wayland_display.filter(|d| !d.is_empty()) {
        None => format!(
            "a Wayland compositor is running ({}) but WAYLAND_DISPLAY is not set in this launch environment",
            list
        ),
        Some(d) => format!(
            "WAYLAND_DISPLAY={} names no socket, but {} {} live",
            d,
            list,
            if live.len() == 1 { "is" } else { "are" }
        ),
    };
    let msg = format!(
        "{}, so the app gets X11 instead of Wayland (x11 = {}), {}",
        what, f.policy, advice
    );
    if f.policy == "wayland-preferred" && f.session_type != Some("x11") {
        Hint::Warn(msg)
    } else {
        Hint::Debug(format!("x11 fallback: {}", msg))
    }
}

/// The launcher's report for a context with the X11 `policy` that grants
/// `fallback-x11` unconditionally (`fallback_granted`) and allows X11
/// (`x11_allowed`, after the conditions were evaluated): a debug line, and
/// the warning of `assess` when a compositor listens on a socket the launch
/// environment does not name. The runtime directory `real_rt` is scanned
/// only then.
pub fn report(policy: &str, fallback_granted: bool, x11_allowed: bool, real_rt: &str) {
    let has_wayland = super::wayland::has_wayland(real_rt);
    let wl_display = std::env::var("WAYLAND_DISPLAY").ok();
    let session_type = std::env::var("XDG_SESSION_TYPE").ok();
    let fb = Facts {
        policy,
        fallback_granted,
        x11_allowed,
        has_wayland,
        wayland_socket_set: std::env::var_os("WAYLAND_SOCKET").is_some(),
        display_ok: std::env::var("DISPLAY").is_ok_and(|d| super::x11::parse_display(&d).is_ok()),
        wayland_display: wl_display.as_deref(),
        session_type: session_type.as_deref(),
    };
    let live_wl = needs_scan(&fb).then(|| live_wayland_sockets(real_rt, &super::wayland::display_name()));
    crate::debug(&format!(
        "x11: policy={} has-wayland={} allowed={} live-wayland={}",
        policy,
        has_wayland,
        x11_allowed,
        match &live_wl {
            None => "unchecked".to_string(),
            Some(l) if l.is_empty() => "none".to_string(),
            Some(l) => l.join(","),
        }
    ));
    match assess(&fb, live_wl.as_deref().unwrap_or_default()) {
        Hint::Warn(m) => crate::warn(&m),
        Hint::Debug(m) => crate::debug(&m),
        Hint::None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    struct TmpDir(std::path::PathBuf);
    impl TmpDir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("fnx-wl-{}-{}", name, std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            TmpDir(d)
        }
        fn s(&self) -> &str {
            self.0.to_str().unwrap()
        }
        fn path(&self, n: &str) -> std::path::PathBuf {
            self.0.join(n)
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn scan_finds_live_listener_only() {
        let t = TmpDir::new("scan");
        let _live = UnixListener::bind(t.path("wayland-1")).unwrap();
        // stale: the listener is gone, the socket file stays (ECONNREFUSED)
        drop(UnixListener::bind(t.path("wayland-3")).unwrap());
        assert!(util::is_socket(t.path("wayland-3").to_str().unwrap()));
        std::fs::write(t.path("wayland-2"), "").unwrap();
        std::fs::write(t.path("wayland-1.lock"), "").unwrap();
        let _foo = UnixListener::bind(t.path("wayland-foo")).unwrap();
        let _hidden = UnixListener::bind(t.path(".wayland-4")).unwrap();
        // flatnix's own security-context listeners live one level down
        std::fs::create_dir_all(t.path(".flatpak/wl")).unwrap();
        let _own = UnixListener::bind(t.path(".flatpak/wl/wayland-abc")).unwrap();
        let _nested = UnixListener::bind(t.path(".flatpak/wl/wayland-7")).unwrap();
        assert_eq!(live_wayland_sockets(t.s(), "wayland-0"), vec!["wayland-1".to_string()]);
        // the display has_wayland tested is skipped, by name or path
        assert!(live_wayland_sockets(t.s(), "wayland-1").is_empty());
        let abs = t.path("wayland-1");
        assert!(live_wayland_sockets(t.s(), abs.to_str().unwrap()).is_empty());
    }

    #[test]
    fn scan_lists_every_live_socket_in_order() {
        let t = TmpDir::new("order");
        let _a = UnixListener::bind(t.path("wayland-10")).unwrap();
        let _b = UnixListener::bind(t.path("wayland-2")).unwrap();
        assert_eq!(
            live_wayland_sockets(t.s(), "wayland-0"),
            vec!["wayland-2", "wayland-10"]
        );
        assert!(live_wayland_sockets(t.path("missing").to_str().unwrap(), "wayland-0").is_empty());
    }

    #[test]
    fn auto_socket_names() {
        assert_eq!(auto_socket_number("wayland-0"), Some(0));
        assert_eq!(auto_socket_number("wayland-31"), Some(31));
        for n in [
            "wayland-",
            "wayland-1.lock",
            "wayland-x",
            "wayland-1a",
            // `"+1".parse::<u32>()` succeeds: only the digit check rejects it
            "wayland-+1",
            ".wayland-1",
            "wayland",
            "xwayland-1",
        ] {
            assert_eq!(auto_socket_number(n), None, "{}", n);
        }
    }

    fn facts() -> Facts<'static> {
        Facts {
            policy: "wayland-preferred",
            fallback_granted: true,
            x11_allowed: true,
            has_wayland: false,
            wayland_socket_set: false,
            display_ok: true,
            wayland_display: None,
            session_type: Some("wayland"),
        }
    }

    #[test]
    fn assess_table() {
        let live = vec!["wayland-1".to_string()];
        let warn = |h: &Hint, needle: &str| match h {
            Hint::Warn(m) => assert!(m.contains(needle), "{}", m),
            h => panic!("expected a warning with {:?}, got {:?}", needle, h),
        };
        let debug = |h: &Hint| {
            assert!(
                matches!(h, Hint::Debug(m) if m.starts_with("x11 fallback: ")),
                "{:?}",
                h
            )
        };

        // unset or empty WAYLAND_DISPLAY
        let h = assess(&facts(), &live);
        warn(
            &h,
            "a Wayland compositor is running (wayland-1) but WAYLAND_DISPLAY is not set",
        );
        warn(&h, "so the app gets X11 instead of Wayland (x11 = wayland-preferred)");
        warn(&h, "systemctl --user import-environment WAYLAND_DISPLAY");
        warn(&h, "dbus-update-activation-environment --systemd WAYLAND_DISPLAY");
        warn(
            &assess(
                &Facts {
                    wayland_display: Some(""),
                    ..facts()
                },
                &live,
            ),
            "is not set",
        );
        warn(
            &assess(
                &Facts {
                    session_type: None,
                    ..facts()
                },
                &live,
            ),
            "is not set",
        );
        // a name with no socket behind it
        warn(
            &assess(
                &Facts {
                    wayland_display: Some("wayland-0"),
                    ..facts()
                },
                &live,
            ),
            "WAYLAND_DISPLAY=wayland-0 names no socket, but wayland-1 is live",
        );
        let two = vec!["wayland-1".to_string(), "wayland-2".to_string()];
        warn(&assess(&facts(), &two), "running (wayland-1, wayland-2)");
        warn(
            &assess(
                &Facts {
                    wayland_display: Some("wayland-9"),
                    ..facts()
                },
                &two,
            ),
            "wayland-1, wayland-2 are live",
        );

        // nested compositor on an X11 session; x11 = flatpak (parity)
        debug(&assess(
            &Facts {
                session_type: Some("x11"),
                ..facts()
            },
            &live,
        ));
        // `tty` stays a warning: logind reports it for a compositor started
        // from a VT by hand as well as for startx
        warn(
            &assess(
                &Facts {
                    session_type: Some("tty"),
                    ..facts()
                },
                &live,
            ),
            "is not set",
        );
        let h = assess(
            &Facts {
                policy: "flatpak",
                ..facts()
            },
            &live,
        );
        debug(&h);
        assert!(matches!(&h, Hint::Debug(m) if m.contains("(x11 = flatpak)")), "{:?}", h);

        // nothing to report
        for f in [
            Facts {
                has_wayland: true,
                wayland_display: Some("wayland-1"),
                ..facts()
            },
            Facts {
                wayland_socket_set: true,
                ..facts()
            },
            Facts {
                policy: "deny",
                ..facts()
            },
            Facts {
                fallback_granted: false,
                ..facts()
            },
            Facts {
                x11_allowed: false,
                ..facts()
            },
            Facts {
                display_ok: false,
                ..facts()
            },
        ] {
            assert!(!needs_scan(&f), "{:?}", f);
            assert_eq!(assess(&f, &live), Hint::None, "{:?}", f);
        }
        assert!(needs_scan(&facts()));
        assert_eq!(assess(&facts(), &[]), Hint::None);
    }
}
