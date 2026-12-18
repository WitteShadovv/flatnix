// SPDX-License-Identifier: GPL-3.0-or-later
//
// The system and a11y bus proxies' rules, the host bus binds that replace
// them, and the session bus socket fallback (proxy.rs).

use super::*;

const SYS: &str = "unix:path=/run/dbus/system_bus_socket";

/// A temporary directory short enough for unix socket paths below it,
/// removed when dropped. None (the test is skipped) if neither $TMPDIR nor
/// /tmp gives one.
struct Tmp(String);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn short_tmp(tag: &str) -> Option<Tmp> {
    for base in [std::env::temp_dir(), "/tmp".into()] {
        let d = base.join(format!("fnx-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        if std::fs::create_dir_all(&d).is_err() {
            continue;
        }
        let t = Tmp(util::realpath(d.to_str().unwrap()).unwrap());
        // room for `.dbus-proxy/system-bus-proxy-XXXXXX` and `bus`
        if t.0.len() + 40 <= util::UNIX_PATH_MAX {
            return Some(t);
        }
    }
    eprintln!("skipped: no temporary directory short enough for unix socket paths");
    None
}

fn system_ctx() -> Context {
    let mut ctx = Context::new();
    ctx.system_bus.insert("org.example.Sys".into(), Policy::Talk);
    ctx.system_bus.insert("org.example.Own".into(), Policy::Own);
    ctx
}

/// A system-bus grant gets a filtering proxy with exactly the profile's
/// rules, and the host's socket is not bound.
#[test]
fn system_bus_proxy_filters() {
    let ctx = system_ctx();
    let mut bw = Bwrap::new(true);
    let mut px = ProxyArgs::new(true, "/rt");
    assert!(system_dbus_args_with(&mut bw, &mut px, 0, &ctx, false, Some(SYS.into()), "/nonexistent").unwrap());
    assert_eq!(
        px.args,
        [
            SYS,
            "{proxy:system}",
            "--filter",
            "--own=org.example.Own",
            "--talk=org.example.Sys"
        ]
    );
    assert_eq!(
        bw.render_dry(),
        ["--ro-bind", "{proxy:system}", "/run/dbus/system_bus_socket"]
    );
    assert_eq!(
        bw.env.get("DBUS_SYSTEM_BUS_ADDRESS").map(String::as_str),
        Some("unix:path=/run/dbus/system_bus_socket")
    );
    // `--log` after the rules
    let mut px = ProxyArgs::new(true, "/rt");
    system_dbus_args_with(
        &mut Bwrap::new(true),
        &mut px,
        0,
        &ctx,
        true,
        Some(SYS.into()),
        "/nonexistent",
    )
    .unwrap();
    assert_eq!(px.args.last().map(String::as_str), Some("--log"));
    assert_eq!(px.args.iter().filter(|a| *a == "--filter").count(), 1);
    // `see` and `none` grants: a filter, `see` passed on, `none` left out
    let mut ctx = Context::new();
    ctx.system_bus.insert("org.example.Seen".into(), Policy::See);
    ctx.system_bus.insert("org.example.Hidden".into(), Policy::None);
    let mut px = ProxyArgs::new(true, "/rt");
    system_dbus_args_with(
        &mut Bwrap::new(true),
        &mut px,
        0,
        &ctx,
        false,
        Some(SYS.into()),
        "/nonexistent",
    )
    .unwrap();
    assert_eq!(px.args[2..], ["--filter", "--see=org.example.Seen"]);
}

/// The host socket is bound only with the `system-bus` socket; then no
/// proxy runs.
#[test]
fn system_bus_socket_only_with_its_permission() {
    for ctx in [Context::new(), system_ctx()] {
        let mut bw = Bwrap::new(true);
        let mut px = ProxyArgs::new(true, "/rt");
        assert!(system_dbus_args_with(
            &mut bw,
            &mut px,
            SOCKET_SYSTEM_BUS,
            &ctx,
            false,
            Some(SYS.into()),
            "/nonexistent"
        )
        .unwrap());
        assert!(px.is_empty(), "{:?}", px.args);
        assert_eq!(
            bw.render_dry(),
            [
                "--ro-bind",
                "/run/dbus/system_bus_socket",
                "/run/dbus/system_bus_socket"
            ]
        );
    }
    // without it and without a grant: no system bus at all
    let mut bw = Bwrap::new(true);
    let mut px = ProxyArgs::new(true, "/rt");
    let other = !SOCKET_SYSTEM_BUS;
    assert!(!system_dbus_args_with(&mut bw, &mut px, other, &Context::new(), false, Some(SYS.into()), "/x").unwrap());
    assert!(px.is_empty() && bw.is_empty() && bw.env.is_empty());
    // with a grant, never the host socket (whatever else is allowed)
    let mut bw = Bwrap::new(true);
    let mut px = ProxyArgs::new(true, "/rt");
    assert!(system_dbus_args_with(&mut bw, &mut px, other, &system_ctx(), false, Some(SYS.into()), "/x").unwrap());
    assert_eq!(
        bw.render_dry(),
        ["--ro-bind", "{proxy:system}", "/run/dbus/system_bus_socket"]
    );
    assert_eq!(px.args[2], "--filter");
}

/// Without DBUS_SYSTEM_BUS_ADDRESS the default socket is used if it exists.
#[test]
fn system_bus_default_socket() {
    let Some(t) = short_tmp("sys") else { return };
    let sock = format!("{}/system_bus_socket", t.0);
    let _l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let mut bw = Bwrap::new(true);
    let mut px = ProxyArgs::new(true, "/rt");
    assert!(system_dbus_args_with(&mut bw, &mut px, 0, &system_ctx(), false, None, &sock).unwrap());
    assert_eq!(px.args[0], format!("unix:path={}", sock));
    let mut bw = Bwrap::new(true);
    let mut px = ProxyArgs::new(true, "/rt");
    assert!(system_dbus_args_with(&mut bw, &mut px, SOCKET_SYSTEM_BUS, &Context::new(), false, None, &sock).unwrap());
    assert_eq!(
        bw.render_dry(),
        ["--ro-bind", sock.as_str(), "/run/dbus/system_bus_socket"]
    );
    // no socket, no grant: nothing
    let mut bw = Bwrap::new(true);
    let missing = format!("{}/missing", t.0);
    assert!(!system_dbus_args_with(
        &mut bw,
        &mut px,
        SOCKET_SYSTEM_BUS,
        &Context::new(),
        false,
        None,
        &missing
    )
    .unwrap());
    assert!(bw.is_empty());
}

/// A proxy socket that cannot be created drops the bus (as in Flatpak):
/// no host bus is bound in its place.
#[test]
fn uncreatable_proxy_dir_drops_the_bus() {
    let Some(t) = short_tmp("px") else { return };
    std::fs::write(format!("{}/.dbus-proxy", t.0), "not a directory").unwrap();
    let mut px = ProxyArgs::new(false, &t.0);
    assert_eq!(px.create_socket("system-bus-proxy-XXXXXX", "").unwrap(), None);
    let mut bw = Bwrap::new(false);
    let mut px = ProxyArgs::new(false, &t.0);
    assert!(!system_dbus_args_with(&mut bw, &mut px, 0, &system_ctx(), false, Some(SYS.into()), "/x").unwrap());
    assert!(px.is_empty() && px.created.is_empty(), "{:?}", px.args);
    assert!(bw.is_empty() && bw.env.is_empty(), "{:?}", bw.render_dry());
    // the a11y bus the same
    let mut bw = Bwrap::new(false);
    let r = add_a11y_dbus_args(
        &mut bw,
        &mut px,
        &Context::new(),
        "org.example.App",
        Some("unix:path=/a11y".into()),
        false,
    );
    assert!(!r.unwrap());
    assert!(px.is_empty() && bw.is_empty() && bw.env.is_empty());
    // and the socket is made once the directory can be
    std::fs::remove_file(format!("{}/.dbus-proxy", t.0)).unwrap();
    let mut bw = Bwrap::new(false);
    assert!(system_dbus_args_with(&mut bw, &mut px, 0, &system_ctx(), false, Some(SYS.into()), "/x").unwrap());
    assert_eq!(px.created.len(), 1);
    assert!(px.created[0].starts_with(&format!("{}/.dbus-proxy/system-bus-proxy-", t.0)));
    assert_eq!(px.args[1], px.created[0]);
}

/// The a11y proxy carries the context's a11y rules after its own filter.
#[test]
fn a11y_bus_proxy_rules() {
    let mut ctx = Context::new();
    ctx.a11y_bus.insert("org.example.A".into(), Policy::Own);
    let mut bw = Bwrap::new(true);
    let mut px = ProxyArgs::new(true, "/rt");
    assert!(add_a11y_dbus_args(
        &mut bw,
        &mut px,
        &ctx,
        "org.example.App",
        Some("unix:path=/a11y".into()),
        false
    )
    .unwrap());
    assert_eq!(px.args.iter().filter(|a| *a == "--filter").count(), 2);
    let second = px.args.iter().rposition(|a| a == "--filter").unwrap();
    assert_eq!(
        px.args[second..],
        [
            "--filter",
            "--own=org.example.A",
            "--call=org.example.App.Sandboxed.*=org.a11y.atspi.Socket.Embedded"
        ]
    );
    // the session bus's implicit app grants are not on the a11y bus
    assert!(!px.args.iter().any(|a| a.starts_with("--own=org.example.App")));
}

/// Without DBUS_SESSION_BUS_ADDRESS, `<runtime dir>/bus` is used only if
/// it is a socket of the user.
#[test]
fn session_socket_must_be_the_users() {
    let Some(t) = short_tmp("ses") else { return };
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    assert_eq!(user_bus_socket(&t.0, uid), None);
    std::fs::write(format!("{}/bus", t.0), "").unwrap();
    assert_eq!(user_bus_socket(&t.0, uid), None);
    std::fs::remove_file(format!("{}/bus", t.0)).unwrap();
    let _l = std::os::unix::net::UnixListener::bind(format!("{}/bus", t.0)).unwrap();
    assert_eq!(user_bus_socket(&t.0, uid), Some(format!("{}/bus", t.0)));
    assert_eq!(user_bus_socket(&t.0, uid.wrapping_add(1)), None);
    assert_eq!(user_bus_socket(&t.0, 0).is_some(), uid == 0);
}
