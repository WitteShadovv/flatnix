// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
// Unit tests for the flatpak-context port. Several cases mirror
// flatpak_permissions_test_* in flatpak-context.c.
//   Copyright © 2014-2018 Red Hat, Inc
//   Copyright © 2024 GNOME Foundation, Inc.

use super::*;

fn never(_: u32) -> bool {
    false
}

#[test]
fn filesystem_parsing() {
    let ok = |s: &str, neg: bool| parse_filesystem(s, neg).unwrap();
    assert_eq!(ok("host", false), ("host".into(), FsMode::ReadWrite));
    assert_eq!(ok("home:ro", false), ("home".into(), FsMode::ReadOnly));
    assert_eq!(ok("~", false), ("home".into(), FsMode::ReadWrite));
    assert_eq!(ok("home/Music", false), ("~/Music".into(), FsMode::ReadWrite));
    assert_eq!(ok("~/Music//a/./b/", false), ("~/Music/a/b".into(), FsMode::ReadWrite));
    assert_eq!(
        ok("xdg-download/sub:create", false),
        ("xdg-download/sub".into(), FsMode::Create)
    );
    assert_eq!(ok("/opt/x\\:y:ro", false), ("/opt/x:y".into(), FsMode::ReadOnly));
    assert_eq!(ok("~/.ssh", true), ("~/.ssh".into(), FsMode::None));
    assert_eq!(ok("host:reset", true), ("host-reset".into(), FsMode::None));
    assert_eq!(ok("xdg-run/gvfs", false), ("xdg-run/gvfs".into(), FsMode::ReadWrite));
    assert!(parse_filesystem("xdg-run", false).is_err());
    assert!(parse_filesystem("/", false).is_err());
    assert!(parse_filesystem("//", false).is_err());
    assert!(parse_filesystem("/a/../b", false).is_err());
    assert!(parse_filesystem("~/..", false).is_err());
    assert!(parse_filesystem("bogus", false).is_err());
    assert!(parse_filesystem("host:reset", false).is_err());
    assert!(parse_filesystem("home:reset", true).is_err());
    assert!(parse_filesystem("host-reset", false).is_err());
    let e = parse_filesystem("/a\u{1}b", false).unwrap_err();
    assert!(e.invalid_data);
}

#[test]
fn unparse() {
    assert_eq!(unparse_filesystem_flags("/a:b", FsMode::ReadOnly), "/a\\:b:ro");
    assert_eq!(unparse_filesystem_flags("host-reset", FsMode::None), "!host:reset");
    assert_eq!(unparse_filesystem_flags("~/x", FsMode::Create), "~/x:create");
    assert_eq!(unparse_filesystem_flags("~/x", FsMode::None), "!~/x");
}

#[test]
fn finish_args_translation() {
    let c = parse_finish_args(&[
        "--share=network",
        "--socket=wayland",
        "--socket=fallback-x11",
        "--device=dri",
        "--allow=multiarch",
        "--filesystem=xdg-download",
        "--filesystem=~/.ssh:ro",
        "--nofilesystem=~/.ssh",
        "--persist=.mozilla",
        "--env=FOO=bar=baz",
        "--unset-env=GTK_MODULES",
        "--talk-name=org.freedesktop.Notifications",
        "--own-name=org.example.App.*",
        "--system-talk-name=org.freedesktop.UPower",
        "--a11y-own-name=org.example.App",
        "--add-policy=Tracker3.dbus=Music",
        "--usb=vnd:0fd9",
    ])
    .unwrap();
    assert!(c.shares.allows_unconditionally("network"));
    assert_eq!(c.filesystem_mode("~/.ssh"), Some(FsMode::None));
    assert_eq!(c.filesystem_mode("xdg-download"), Some(FsMode::ReadWrite));
    assert_eq!(c.env.get("FOO").unwrap().as_deref(), Some("bar=baz"));
    assert_eq!(c.env.get("GTK_MODULES"), Some(&None));
    assert_eq!(c.session_bus.get("org.example.App.*"), Some(&Policy::Own));
    assert_eq!(
        c.generic_policy.get("Tracker3.dbus").unwrap(),
        &vec!["Music".to_string()]
    );
    let a = c.compute_allowed(&mut never);
    assert_eq!(a.shares, SHARED_NETWORK);
    assert_eq!(a.features, FEATURE_MULTIARCH);
    // fallback-x11 with no wayland -> x11
    assert!(a.sockets & SOCKET_X11 != 0);
    assert!(a.sockets & SOCKET_WAYLAND != 0);
    let mut has_wl = |c: u32| c == CONDITION_HAS_WAYLAND;
    let a2 = c.compute_allowed(&mut has_wl);
    assert_eq!(a2.sockets & SOCKET_X11, 0);
}

#[test]
fn usb_list_and_no_desktop() {
    let c = parse_finish_args(&[
        "--no-desktop",
        "--usb=vnd:0fd9",
        "--usb-list=# comment;vnd:dead\nvnd:0fd9;!all;;cls:0e:*\r\n!dev:1234+vnd:beef",
    ])
    .unwrap();
    assert_eq!(c.usb_enumerable, vec!["vnd:0fd9".to_string(), "cls:0e:*".to_string()]);
    assert_eq!(c.usb_hidden, vec!["all".to_string(), "dev:1234+vnd:beef".to_string()]);
    // the same as the separate options; `--no-desktop` changes nothing
    let d = parse_finish_args(&[
        "--usb=vnd:0fd9",
        "--nousb=all",
        "--usb=cls:0e:*",
        "--nousb=dev:1234+vnd:beef",
    ])
    .unwrap();
    assert_eq!(c, d);
    for bad in ["--usb-list=vnd:0fd9;bogus", "--usb-list=!", "--no-desktop=1"] {
        assert!(parse_finish_args(&[bad]).is_err(), "{} should fail", bad);
    }
}

#[test]
fn finish_args_errors() {
    for bad in [
        "--socket=bogus",
        "--env=NOVALUE",
        "--env==x",
        "--unset-env=A=B",
        "--talk-name=:1.42",
        "--talk-name=noperiod",
        "--add-policy=nodot=x",
        "--add-policy=a.b=!x",
        "--env-fd=3",
        "--usb-list-file=/x",
        "--require-version=1.0",
        "--socket-if=fallback-x11:true",
        "--device-if=dri:bogus-cond",
        "--filesystem=/",
        "filesystem=host",
    ] {
        assert!(parse_finish_args(&[bad]).is_err(), "{} should fail", bad);
    }
}

#[test]
fn conditions() {
    // if:all:!has-input-device -> FALSE (has-input-device is a true condition)
    let mut c = Context::new();
    c.devices.from_strv(&["all", "if:all:!has-input-device"]).unwrap();
    assert_eq!(c.compute_allowed(&mut never).devices & DEVICE_ALL, 0);
    // if:input:has-input-device -> TRUE
    let mut c = Context::new();
    c.devices.from_strv(&["if:input:has-input-device"]).unwrap();
    assert!(c.compute_allowed(&mut never).devices & DEVICE_INPUT != 0);
    // has-wayland is evaluated
    let mut c = Context::new();
    c.sockets.from_strv(&["if:x11:!has-wayland"]).unwrap();
    assert!(c.compute_allowed(&mut never).sockets & SOCKET_X11 != 0);
    let mut yes = |_: u32| true;
    assert_eq!(c.compute_allowed(&mut yes).sockets & SOCKET_X11, 0);
    // false / !false / unknown condition
    let mut c = Context::new();
    c.shares
        .from_strv(&["if:network:false", "if:ipc:!false", "if:ipc:bogus"])
        .unwrap();
    let a = c.compute_allowed(&mut yes);
    assert_eq!(a.shares, SHARED_IPC);
}

#[test]
fn backwards_compat_deserialize() {
    // flattened conditional serialization: "name" then "if:name:cond"
    let mut p = Permissions::default();
    p.from_strv(&["x11", "if:x11:!has-wayland"]).unwrap();
    let x = p.0.get("x11").unwrap();
    assert!(!x.allowed);
    assert_eq!(x.conditionals, vec!["!has-wayland".to_string()]);
    // plain allow stays allowed
    let mut p = Permissions::default();
    p.from_strv(&["wayland"]).unwrap();
    assert!(p.0.get("wayland").unwrap().allowed);
    // serialize roundtrip (flattened)
    let mut p = Permissions::default();
    p.set_allowed_if("dri", "has-wayland");
    p.set_allowed("ipc");
    assert_eq!(p.to_strv(true), vec!["dri", "if:dri:has-wayland", "ipc"]);
    // --device-if on its own does not reset lower layers, so no "!dri"
    assert_eq!(p.to_strv(false), vec!["dri", "if:dri:has-wayland", "ipc"]);
    let mut p = Permissions::default();
    p.set_not_allowed("dri");
    p.set_allowed_if("dri", "has-wayland");
    assert_eq!(p.to_strv(false), vec!["!dri", "dri", "if:dri:has-wayland"]);
}

#[test]
fn merge_semantics() {
    let mut base = parse_finish_args(&[
        "--socket=x11",
        "--socket=fallback-x11",
        "--filesystem=home",
        "--talk-name=org.a.B",
        "--add-policy=S.k=v1",
    ])
    .unwrap();
    let over = parse_finish_args(&[
        "--nosocket=x11",
        "--nofilesystem=home",
        "--filesystem=~/Music:ro",
        "--no-talk-name=org.a.B",
        "--remove-policy=S.k=v1",
        "--add-policy=S.k=v2",
    ])
    .unwrap();
    base.merge(&over);
    // resetting x11 also drops fallback-x11
    assert!(!base.sockets.0.contains_key("fallback-x11"));
    assert!(!base.sockets.allows_unconditionally("x11"));
    assert_eq!(base.filesystem_mode("home"), Some(FsMode::None));
    assert_eq!(base.filesystem_mode("~/Music"), Some(FsMode::ReadOnly));
    assert_eq!(base.session_bus.get("org.a.B"), Some(&Policy::None));
    assert_eq!(
        base.generic_policy.get("S.k").unwrap(),
        &vec!["!v1".to_string(), "v2".to_string()]
    );

    // host:reset clears all lower filesystems
    let mut b = parse_finish_args(&["--filesystem=host", "--filesystem=~/x"]).unwrap();
    b.merge(&parse_finish_args(&["--nofilesystem=host:reset"]).unwrap());
    assert_eq!(b.filesystem_mode("~/x"), None);
    assert_eq!(b.filesystem_mode("host"), Some(FsMode::None));

    // conditional on top of unconditional keeps reset semantics
    let mut b = parse_finish_args(&["--device=all"]).unwrap();
    b.merge(&parse_finish_args(&["--device-if=all:has-usb-device"]).unwrap());
    // set_allowed_if on an empty layer: conditional only; merge keeps allowed=false
    assert!(!b.devices.allows_unconditionally("all"));
    assert!(b.compute_allowed(&mut never).devices & DEVICE_ALL != 0);
}

#[test]
fn save_metadata_format() {
    let c = parse_finish_args(&[
        "--share=ipc",
        "--socket=wayland",
        "--socket=fallback-x11",
        "--device=dri",
        "--filesystem=xdg-run/gvfs",
        "--filesystem=~/Music:ro",
        "--nofilesystem=~/.ssh",
        "--talk-name=org.gtk.vfs.*",
        "--no-talk-name=org.x.Y",
        "--unset-env=GTK_MODULES",
        "--env=A=b",
        "--add-policy=Tracker3.dbus=Music",
    ])
    .unwrap();
    let mut kf = crate::keyfile::KeyFile::new();
    c.save_metadata(true, &mut kf);
    let d = kf.to_data();
    assert_eq!(
        d,
        "[Context]\nshared=ipc;\nsockets=fallback-x11;wayland;\ndevices=dri;\nfilesystems=xdg-run/gvfs;~/Music:ro;\nunset-environment=GTK_MODULES;\n\n[Session Bus Policy]\norg.gtk.vfs.*=talk\n\n[Environment]\nA=b\nGTK_MODULES=\n\n[Policy Tracker3]\ndbus=Music;\n"
    );
    // load it back
    let mut back = Context::new();
    let mut dropped = vec![];
    back.load_metadata(&kf, &mut dropped).unwrap();
    assert!(dropped.is_empty());
    assert_eq!(back.compute_allowed(&mut never), c.compute_allowed(&mut never));
}

#[test]
fn profile_roundtrip() {
    let c = parse_finish_args(&[
        "--share=ipc",
        "--socket-if=x11:!has-wayland",
        "--nofilesystem=~/.ssh",
        "--nofilesystem=host:reset",
        "--filesystem=~/x",
    ])
    .unwrap();
    let p = c.to_profile();
    assert_eq!(p.context.sockets, vec!["x11", "if:x11:!has-wayland"]);
    assert_eq!(p.context.filesystems, vec!["!host:reset", "!~/.ssh", "!host", "~/x"]);
    let back = Context::from_profile(&p).unwrap();
    assert_eq!(back.compute_allowed(&mut never), c.compute_allowed(&mut never));
    assert_eq!(back.filesystem_mode("~/.ssh"), Some(FsMode::None));
}

#[test]
fn seccomp_names() {
    assert_eq!(seccomp_filter_name(0), "base");
    assert_eq!(seccomp_filter_name(FEATURE_PER_APP_DEV_SHM), "base");
    assert_eq!(
        seccomp_filter_name(FEATURE_MULTIARCH | FEATURE_BLUETOOTH),
        "multiarch-bluetooth"
    );
    assert_eq!(
        seccomp_filter_name(FEATURE_DEVEL | FEATURE_MULTIARCH | FEATURE_BLUETOOTH | FEATURE_CANBUS),
        "devel-multiarch-bluetooth-canbus"
    );
}

#[test]
fn seccomp_names_userns() {
    // the flatnix-only flag, last in the order (seccomp/filters.nix); off:
    // exactly Flatpak's name
    for f in [0, FEATURE_DEVEL, FEATURE_MULTIARCH | FEATURE_CANBUS] {
        assert_eq!(seccomp_filter_name_userns(f, None), seccomp_filter_name(f));
    }
    assert_eq!(seccomp_filter_name_userns(0, Some("userns")), "userns");
    assert_eq!(
        seccomp_filter_name_userns(FEATURE_PER_APP_DEV_SHM, Some("userns")),
        "userns"
    );
    assert_eq!(
        seccomp_filter_name_userns(FEATURE_DEVEL, Some("userns")),
        "devel-userns"
    );
    assert_eq!(
        seccomp_filter_name_userns(
            FEATURE_DEVEL | FEATURE_MULTIARCH | FEATURE_BLUETOOTH | FEATURE_CANBUS,
            Some("userns")
        ),
        "devel-multiarch-bluetooth-canbus-userns"
    );
    assert_eq!(seccomp_filter_name_userns(0, Some("nsnomount")), "nsnomount");
    assert_eq!(
        seccomp_filter_name_userns(FEATURE_DEVEL, Some("nsnomount")),
        "devel-nsnomount"
    );
}

#[test]
fn app_ids_and_bus_names() {
    assert!(is_valid_app_id("org.gnome.TextEditor"));
    assert!(is_valid_app_id("org.flatnix.my-app"));
    assert!(!is_valid_app_id("org.my-x.app"));
    assert!(!is_valid_app_id("org.gnome"));
    assert!(!is_valid_app_id("org.1gnome.x"));
    assert!(verify_dbus_name("org.gtk.vfs.*"));
    assert!(verify_dbus_name("org.mpris.MediaPlayer2.foo-bar"));
    assert!(!verify_dbus_name(":1.2"));
    assert!(!verify_dbus_name("org"));
}

#[test]
fn restrict_to_only_narrows() {
    let kf = |t: &str| crate::keyfile::KeyFile::parse(t);
    let mut ctx = Context::new();
    let mut d = Vec::new();
    ctx.load_metadata(
        &kf(
            "[Context]\nshared=network;ipc;\nsockets=x11;wayland;\nfilesystems=home;xdg-download:ro;\n\
             [Session Bus Policy]\norg.example.A=talk\norg.example.B=own\n",
        ),
        &mut d,
    )
    .unwrap();
    // Flatpak's view: the profile merged with an override that removes the
    // network, x11 and home, lowers B, and adds things.
    let mut f = ctx.clone();
    let mut o = Context::new();
    o.load_metadata(
        &kf(
            "[Context]\nshared=!network;\nsockets=!x11;pulseaudio;\nfilesystems=!home;!~/Secret;host;\n\
             [Session Bus Policy]\norg.example.B=talk\norg.example.C=talk\n",
        ),
        &mut d,
    )
    .unwrap();
    f.merge(&o);
    let notes = ctx.restrict_to(&f);
    let a = ctx.compute_allowed(&mut never);
    assert_eq!(a.shares, 1 << 1, "ipc only: {:?}", notes);
    assert_eq!(a.sockets, 1 << 1, "wayland only (no x11, no pulseaudio): {:?}", notes);
    assert_eq!(ctx.filesystem_mode("home"), Some(FsMode::None));
    assert_eq!(ctx.filesystem_mode("~/Secret"), Some(FsMode::None));
    assert_eq!(ctx.filesystem_mode("xdg-download"), Some(FsMode::ReadOnly));
    assert_eq!(ctx.filesystem_mode("host"), None, "grants are never taken");
    assert_eq!(ctx.session_bus.get("org.example.B"), Some(&Policy::Talk));
    assert_eq!(ctx.session_bus.get("org.example.A"), Some(&Policy::Talk));
    assert!(!ctx.session_bus.contains_key("org.example.C"));
    // a later re-grant (user app override after a global negation) is kept
    let mut g = Context::new();
    g.load_metadata(&kf("[Context]\nshared=network;\n"), &mut d).unwrap();
    let mut f2 = g.clone();
    let mut o2 = Context::new();
    o2.load_metadata(&kf("[Context]\nshared=!network;\n"), &mut d).unwrap();
    f2.merge(&o2);
    let mut o3 = Context::new();
    o3.load_metadata(&kf("[Context]\nshared=network;\n"), &mut d).unwrap();
    f2.merge(&o3);
    assert!(g.restrict_to(&f2).is_empty());
}

/// docs/wayland-only.md 2.4: the launch-time policy (after runtime
/// overrides) gives the same socket table as mkprofile's layer, and its
/// result never conflicts with the policy.
#[test]
fn x11_policy_at_launch() {
    let run = |strv: &[&str], mode: &str| -> (bool, Vec<String>) {
        let mut c = Context::new();
        c.sockets.from_strv(strv).unwrap();
        let changed = c.apply_x11_policy(mode);
        (changed, c.sockets.to_strv(true))
    };
    let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(run(&["wayland", "x11"], "flatpak"), (false, v(&["wayland", "x11"])));
    assert_eq!(
        run(&["wayland", "x11"], "wayland-preferred"),
        (true, v(&["fallback-x11", "wayland"]))
    );
    assert_eq!(
        run(&["fallback-x11", "wayland", "x11"], "wayland-preferred"),
        (false, v(&["fallback-x11", "wayland", "x11"]))
    );
    assert_eq!(
        run(&["wayland", "if:x11:has-wayland"], "wayland-preferred"),
        (true, v(&["fallback-x11", "wayland"]))
    );
    assert_eq!(run(&["x11"], "wayland-preferred"), (false, v(&["x11"])));
    // a conditional wayland grant is Wayland too (it is granted at launch
    // when its condition holds): no raw X11 next to it (to_strv(true) is
    // the /.flatpak-info form, which adds the bare name for old readers)
    assert_eq!(
        run(&["if:wayland:has-wayland", "x11"], "wayland-preferred"),
        (true, v(&["fallback-x11", "wayland", "if:wayland:has-wayland"]))
    );
    assert_eq!(
        run(&["if:wayland:has-wayland", "x11"], "deny"),
        (true, v(&["wayland", "if:wayland:has-wayland"]))
    );
    assert_eq!(run(&["wayland", "x11"], "deny"), (true, v(&["wayland"])));
    assert_eq!(run(&["fallback-x11", "wayland"], "deny"), (true, v(&["wayland"])));
    assert_eq!(run(&["wayland"], "deny"), (false, v(&["wayland"])));
    for strv in [
        &["wayland", "x11"][..],
        &["x11"],
        &["fallback-x11", "x11"],
        &["wayland", "if:x11:has-wayland"],
        &["if:wayland:has-wayland", "x11"],
    ] {
        for mode in X11_POLICIES {
            let (_c, out) = run(strv, mode);
            // profile serialization: no bare name for conditional grants
            let profile: Vec<String> = out.into_iter().filter(|s| !s.starts_with('!')).collect();
            assert_eq!(x11_policy_conflict(&profile, mode), None, "{:?} {}", strv, mode);
        }
    }
    // the check parses the list as Flatpak does: a bare name followed by a
    // conditional is only conditional, so it cannot hide an unconditional x11
    let p = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    for l in [
        &["fallback-x11", "if:fallback-x11:!has-wayland", "wayland", "x11"][..],
        &["if:fallback-x11:!has-wayland", "wayland", "x11"],
        &["fallback-x11", "wayland", "x11", "if:x11:has-wayland"],
    ] {
        assert!(x11_policy_conflict(&p(l), "wayland-preferred").is_some(), "{:?}", l);
        assert!(x11_policy_conflict(&p(l), "deny").is_some(), "{:?}", l);
    }
    assert_eq!(
        x11_policy_conflict(&p(&["fallback-x11", "wayland", "x11"]), "wayland-preferred"),
        None
    );
    assert!(x11_policy_conflict(&p(&["if:x11"]), "deny").is_some());
    // the fallback rewrite is evaluated at launch: X11 only without Wayland
    let mut c = Context::new();
    c.sockets.from_strv(&["wayland", "x11"]).unwrap();
    c.apply_x11_policy("wayland-preferred");
    assert_eq!(c.compute_allowed(&mut |_| true).sockets & SOCKET_X11, 0);
    assert_ne!(c.compute_allowed(&mut |_| false).sockets & SOCKET_X11, 0);
    // conditional wayland: X11 exactly when the condition (has-wayland)
    // does not hold, never both
    let mut c = Context::new();
    c.sockets.from_strv(&["if:wayland:has-wayland", "x11"]).unwrap();
    c.apply_x11_policy("wayland-preferred");
    for hw in [true, false] {
        let a = c.compute_allowed(&mut |_| hw).sockets;
        assert_eq!(a & SOCKET_WAYLAND != 0, hw);
        assert_eq!(a & SOCKET_X11 != 0, !hw);
    }
}
