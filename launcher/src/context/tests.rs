// SPDX-License-Identifier: GPL-3.0-or-later
//
// Derived from Flatpak (https://github.com/flatpak/flatpak), which is
// LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
// by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
//
//! Unit tests for the flatpak-context port. Several cases mirror
//! flatpak_permissions_test_* in flatpak-context.c.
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

/// The inverse of restrict_to: what the override files would add, which a
/// launch names but does not apply (security-tradeoffs.md 4.6). Text from
/// the files is escaped and capped, and environment values are left out.
#[test]
fn ignored_grants_names_what_restrict_to_drops() {
    let kf = |t: &str| crate::keyfile::KeyFile::parse(t);
    let mut ctx = Context::new();
    let mut d = Vec::new();
    ctx.load_metadata(
        &kf(
            "[Context]\nshared=ipc;\nsockets=wayland;\ndevices=if:all:has-input-device;\n\
             filesystems=xdg-download:ro;~/Same;\npersistent=.kept;\n\
             [Session Bus Policy]\norg.example.A=talk\n\
             [Environment]\nKEEP=1\n",
        ),
        &mut d,
    )
    .unwrap();
    let mut f = ctx.clone();
    let mut o = Context::new();
    o.load_metadata(
        &kf(
            "[Context]\nshared=!ipc;network;\nsockets=wayland;x11;\ndevices=if:all:true;\n\
             features=devel;\nfilesystems=xdg-download;~/Same;host:ro;!~/Hidden;\n\
             persistent=.kept;.new;\nunset-environment=KEEP;\n\
             [Session Bus Policy]\norg.example.A=see\norg.example.B=own\n\
             [System Bus Policy]\norg.example.S=talk\n\
             [Environment]\nTOKEN=s3cret\nKEEP2=1\n",
        ),
        &mut d,
    )
    .unwrap();
    f.merge(&o);
    let got = ctx.ignored_grants(&f);
    assert_eq!(
        got,
        vec![
            "share network",
            "socket x11",
            "device all if:all:true",
            "feature devel",
            "filesystem xdg-download",
            "filesystem host:ro",
            "persistent .new",
            "session bus org.example.B=own",
            "system bus org.example.S=talk",
            "env KEEP2",
            "env TOKEN",
            "unset-env KEEP",
        ]
    );
    assert!(!got.iter().any(|g| g.contains("s3cret")));
    // restrict_to applies none of them
    let mut r = ctx.clone();
    r.restrict_to(&f);
    assert_eq!(r.filesystem_mode("host"), None);
    assert!(!r.shares.allows_unconditionally("network"));
    // nothing to name when the files only narrow
    let mut n = ctx.clone();
    let mut o = Context::new();
    o.load_metadata(&kf("[Context]\nshared=!ipc;\nfilesystems=!xdg-download;\n"), &mut d)
        .unwrap();
    n.merge(&o);
    assert!(ctx.ignored_grants(&n).is_empty());
    // a name from the file that holds control characters or is very long
    // is escaped and shortened (it goes to a terminal)
    let mut f = ctx.clone();
    f.shares.set_allowed("odd\x1b[2Jname");
    f.session_bus
        .insert(format!("org.example.{}", "x".repeat(300)), Policy::Talk);
    let got = ctx.ignored_grants(&f);
    assert_eq!(got[0], "share odd\\u{1b}[2Jname");
    assert!(got[1].chars().count() <= 100, "{}", got[1]);
    assert!(got[1].ends_with('…'), "{}", got[1]);
    assert!(got.iter().all(|g| !g.chars().any(char::is_control)));
}

/// security-tradeoffs.md 4.6: the other kinds of grant an override file can
/// hold are named too: USB queries, generic policies
/// (`[Policy <subsystem>]`) and `[X-DConf]` keys.
#[test]
fn ignored_grants_names_usb_policy_and_dconf() {
    let kf = |t: &str| crate::keyfile::KeyFile::parse(t);
    let mut ctx = Context::new();
    let mut d = Vec::new();
    ctx.load_metadata(
        &kf("[Context]\nsockets=wayland;\n\
             [USB Devices]\nenumerable-devices=vnd:0001;\n\
             [Policy sub]\nkept=a;\n\
             [X-DConf]\npaths=/org/example/;\n"),
        &mut d,
    )
    .unwrap();
    let mut f = ctx.clone();
    let mut o = Context::new();
    o.load_metadata(
        &kf("[USB Devices]\nenumerable-devices=vnd:0001;all;\n\
             [Policy sub]\nkept=a;!gone;\nnew=b;\n\
             [X-DConf]\npaths=/org/example/;\nmigrate-path=/org/other/\n"),
        &mut d,
    )
    .unwrap();
    assert!(d.is_empty(), "{:?}", d);
    f.merge(&o);
    assert_eq!(
        ctx.ignored_grants(&f),
        vec!["usb all", "policy sub.new=b", "dconf migrate-path",]
    );
    // restrict_to applies none of them
    let mut r = ctx.clone();
    r.restrict_to(&f);
    assert_eq!(r.usb_enumerable, ctx.usb_enumerable);
    assert_eq!(r.generic_policy, ctx.generic_policy);
    assert_eq!(r.dconf, ctx.dconf);
}

/// Flatpak writes `[Accessibility Bus Policy]` and never reads it
/// (flatpak_context_load_metadata): a name on that bus comes only from the
/// profile, so an override file neither grants nor removes one.
#[test]
fn accessibility_bus_section_is_not_read() {
    let mut c = parse_finish_args(&["--a11y-own-name=org.example.Own"]).unwrap();
    let mut o = Context::new();
    let mut d = Vec::new();
    o.load_metadata(
        &crate::keyfile::KeyFile::parse(
            "[Accessibility Bus Policy]\norg.a11y.atspi.Registry=talk\norg.example.App=own\norg.example.Own=none\n",
        ),
        &mut d,
    )
    .unwrap();
    assert!(o.a11y_bus.is_empty(), "{:?}", o.a11y_bus);
    // `flatpak override --a11y-own-name` writes it: a valid file
    assert!(d.is_empty(), "{:?}", d);
    c.merge(&o);
    assert_eq!(
        c.a11y_bus.iter().collect::<Vec<_>>(),
        [(&"org.example.Own".to_string(), &Policy::Own)]
    );
}

/// Unicode format characters (bidirectional overrides and the like) in a
/// name from an override file are escaped as well: they could make the
/// warning read differently from what the file says.
#[test]
fn ignored_grants_escapes_format_characters() {
    let ctx = Context::new();
    let mut f = ctx.clone();
    f.shares.set_allowed("net\u{202e}krow");
    f.env.insert("A\u{200b}B".into(), Some("1".into()));
    let got = ctx.ignored_grants(&f);
    assert_eq!(got, vec!["share net\\u{202e}krow", "env A\\u{200b}B"]);
    assert_eq!(for_terminal("a b\u{a0}c é", 100), "a b\\u{a0}c é");
}

/// A filesystem grant that a broader grant of the launch already gives is
/// not named: `host` gives `home` and every `~/` path, `home` every `~/`
/// path, each at its own mode, as long as the files keep it. `xdg-*`
/// locations are named: where they are is only known at launch.
#[test]
fn ignored_grants_skips_filesystems_a_broader_grant_gives() {
    let with = |fs: &[(&str, FsMode)]| {
        let mut c = Context::new();
        for (k, m) in fs {
            c.take_filesystem(k.to_string(), *m);
        }
        c
    };
    let named = |ctx: &Context| {
        let mut f = ctx.clone();
        for (k, m) in [
            ("~/Documents", FsMode::ReadWrite),
            ("xdg-config/gtk-3.0", FsMode::ReadOnly),
            ("/srv/data", FsMode::ReadOnly),
            ("host-etc", FsMode::ReadOnly),
        ] {
            f.take_filesystem(k.to_string(), m);
        }
        ctx.ignored_grants(&f)
    };
    let rest = [
        "filesystem xdg-config/gtk-3.0:ro",
        "filesystem /srv/data:ro",
        "filesystem host-etc:ro",
    ];
    assert_eq!(named(&with(&[("host", FsMode::ReadWrite)])), rest);
    assert_eq!(named(&with(&[("home", FsMode::ReadWrite)])), rest);
    // a read-only one gives the read-only grants only
    let mut want = vec!["filesystem ~/Documents"];
    want.extend(rest);
    assert_eq!(named(&with(&[("host", FsMode::ReadOnly)])), want);
    assert_eq!(named(&with(&[("home", FsMode::ReadOnly)])), want);
    // nothing broader: all of them
    assert_eq!(named(&Context::new()).len(), 4);
    // `host` gives `home` too
    let home = |has: FsMode, asked: FsMode| {
        let ctx = with(&[("host", has)]);
        let mut f = ctx.clone();
        f.take_filesystem("home".into(), asked);
        ctx.ignored_grants(&f)
    };
    assert!(home(FsMode::ReadWrite, FsMode::ReadWrite).is_empty());
    assert!(home(FsMode::ReadOnly, FsMode::ReadOnly).is_empty());
    assert_eq!(home(FsMode::ReadOnly, FsMode::ReadWrite), vec!["filesystem home"]);
    // a file that also takes the broader grant away: the launch has neither
    let ctx = with(&[("host", FsMode::ReadWrite)]);
    let mut f = ctx.clone();
    f.take_filesystem("host".into(), FsMode::None);
    f.take_filesystem("~/Documents".into(), FsMode::ReadWrite);
    assert_eq!(ctx.ignored_grants(&f), vec!["filesystem ~/Documents"]);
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

// Regression tests for the bugs found with launcher/fuzz (target in
// brackets; README.md there).

/// [metadata] A bare name repeated after a conditional (Flatpak swaps the
/// conditionals back in) used to fail a debug assertion when merged.
#[test]
fn merge_allowed_with_inert_conditionals() {
    let mut p = Permissions::default();
    p.from_strv(&["if:x11:has-wayland", "x11", "x11"]).unwrap();
    assert!(p.0["x11"].allowed && !p.0["x11"].conditionals.is_empty());
    let mut q = Permissions::default();
    q.from_strv(&["if:x11:has-wayland"]).unwrap();
    q.merge(&p);
    assert!(q.allows_unconditionally("x11"));
    assert_eq!(q.to_strv(true), vec!["x11"]);
}

/// [metadata] A value GLib cannot interpret fails the load, as in
/// flatpak_context_load_metadata, instead of being read leniently.
#[test]
fn load_metadata_refuses_uninterpretable_lists() {
    let kf = |t: &str| crate::keyfile::KeyFile::parse(t);
    let mut d = Vec::new();
    for bad in [
        "[Context]\nsockets=!x11;\\q;\n",
        "[Context]\nfilesystems=~/a\\\n",
        "[USB Devices]\nenumerable-devices=all\\x;\n",
    ] {
        assert!(Context::new().load_metadata(&kf(bad), &mut d).is_err(), "{:?}", bad);
    }
    // an escaped separator stays inside its element
    let mut c = Context::new();
    c.load_metadata(&kf("[Context]\npersistent=a\\;b;c\\\\;\n"), &mut d)
        .unwrap();
    assert_eq!(c.persistent, vec!["a;b", "c\\"]);
}

/// [finish_args, metadata] Names /.flatpak-info cannot hold as written
/// (they would add lines to it, or not read back) are refused or dropped
/// on every input path.
#[test]
fn names_that_keyfiles_cannot_hold() {
    for bad in [
        "--env=A\nB=1",
        "--env=#A=1",
        "--env=A[x]=1",
        "--unset-env=",
        "--unset-env=A\n[Application]",
        "--add-policy=.k=v",
        "--add-policy=s.=v",
        "--add-policy=a=b.k=v",
        "--add-policy=s.k\n[x]=v",
        "--remove-policy=s].k=v",
    ] {
        assert!(parse_finish_args(&[bad]).is_err(), "{:?}", bad);
    }
    let c = parse_finish_args(&["--env=A B=1", "--add-policy=s.k=v"]).unwrap();
    assert_eq!(c.env.get("A B"), Some(&Some("1".to_string())));

    let mut d = Vec::new();
    let mut c = Context::new();
    let kf = crate::keyfile::KeyFile::parse(
        "[Environment]\n#A=1\nA\x01=2\nB=3\n[Context]\nunset-environment=C\\nD;E;\n[Policy s=x]\nk=v;\n",
    );
    c.load_metadata(&kf, &mut d).unwrap();
    assert_eq!(c.env.keys().collect::<Vec<_>>(), vec!["B", "E"]);
    assert!(c.generic_policy.is_empty());
    assert_eq!(d.len(), 3, "{:?}", d);

    let mut p = parse_finish_args(&["--env=A=1"]).unwrap().to_profile();
    p.environment.insert("A\nB".into(), None);
    assert!(Context::from_profile(&p).is_err());
    let mut p = parse_finish_args(&["--env=A=1"]).unwrap().to_profile();
    p.dconf.insert("k\n[Application]".into(), "v".into());
    assert!(Context::from_profile(&p).is_err());
}

/// [metadata] A hidden path ending in `-reset` was written as `path:reset`,
/// which does not parse (a profile with it was refused).
#[test]
fn hidden_path_ending_in_reset() {
    let c = parse_finish_args(&["--nofilesystem=/a-reset", "--nofilesystem=host:reset"]).unwrap();
    assert_eq!(unparse_filesystem_flags("/a-reset", FsMode::None), "!/a-reset");
    assert_eq!(unparse_filesystem_flags("host-reset", FsMode::None), "!host:reset");
    let p = c.to_profile();
    assert_eq!(p.context.filesystems, vec!["!host:reset", "!/a-reset", "!host"]);
    assert_eq!(
        Context::from_profile(&p).unwrap().filesystem_mode("/a-reset"),
        Some(FsMode::None)
    );
}

/// [metadata] An unknown permission name with a leading form feed sorts
/// first and read back from /.flatpak-info as a real one (`\x0cx11` as
/// `x11`); such entries are dropped on load.
#[test]
fn control_characters_in_permission_names() {
    let kf = |t: &str| crate::keyfile::KeyFile::parse(t);
    let mut d = Vec::new();
    let mut c = Context::new();
    c.load_metadata(
        &kf("[Context]\nsockets=wayland;\x0cx11;\nshared=a;\x0cnetwork;\n"),
        &mut d,
    )
    .unwrap();
    assert_eq!(d.len(), 2, "{:?}", d);
    assert!(!c.sockets.0.contains_key("\x0cx11") && !c.shares.0.contains_key("\x0cnetwork"));
    let mut out = crate::keyfile::KeyFile::new();
    c.save_metadata(true, &mut out);
    let mut back = Context::new();
    back.load_metadata(&kf(&out.to_data()), &mut d).unwrap();
    assert!(!back.sockets.allows_unconditionally("x11"));
    assert!(!back.shares.allows_unconditionally("network"));
    // the conditional form of such a name goes too (its bare name is written)
    let mut c = Context::new();
    c.load_metadata(&kf("[Context]\nsockets=wayland;if:\x0cx11:true;\n"), &mut d)
        .unwrap();
    assert!(!c.sockets.0.contains_key("\x0cx11"));
    // a control character in a condition only: the entry stays, and with it
    // Flatpak's reading (x11 only under that condition, i.e. never)
    let mut c = Context::new();
    c.load_metadata(&kf("[Context]\nsockets=x11;if:x11:\x01;\n"), &mut d)
        .unwrap();
    assert!(!c.sockets.allows_unconditionally("x11"));
    assert_eq!(c.sockets.0["x11"].conditionals, vec!["\x01"]);
}

#[test]
fn non_graphical_path_characters_are_refused() {
    // --filesystem and --persist, as `flatpak run` and `flatpak override`
    for c in crate::util::tests::NOT_GRAPH {
        for opt in ["--filesystem", "--nofilesystem", "--persist"] {
            let a = format!("{}=~/a{}b", opt, c);
            let e = parse_finish_args(&[a.as_str()]).unwrap_err();
            assert!(e.msg.contains("Non-graphical character"), "{:?}: {}", a, e.msg);
        }
        // a metadata or override file fails to load, as in Flatpak
        for key in ["filesystems", "persistent"] {
            let data = format!("[Context]\n{}=xdg-download/a{}b;\n", key, c);
            let mut ctx = Context::new();
            let mut dropped = Vec::new();
            let r = ctx.load_metadata(&crate::keyfile::KeyFile::parse(&data), &mut dropped);
            assert!(
                matches!(&r, Err(e) if e.contains("Non-graphical character")),
                "{:?}: {:?} {:?}",
                data,
                r,
                dropped
            );
        }
    }
}

/// The profile with an override layered over it, as apply_flatpak_overrides
/// builds it (same loader).
fn profile_with_override(profile: &str, over: &str) -> (Context, Context) {
    let mut d = Vec::new();
    let mut ctx = Context::new();
    ctx.load_metadata(&crate::keyfile::KeyFile::parse(profile), &mut d)
        .unwrap();
    let mut f = ctx.clone();
    f.merge(&crate::overrides::load_layer("override", over, &mut d).unwrap());
    (ctx, f)
}

/// Every permission bit `after` allows, `before` allows too, for every
/// outcome of the conditions the host evaluates (has-wayland,
/// has-usb-portal).
fn assert_no_new_bits(before: &Context, after: &Context, what: &str) {
    for wayland in [false, true] {
        for usb_portal in [false, true] {
            let mut ev = |c: u32| {
                if c & CONDITION_HAS_WAYLAND != 0 {
                    wayland
                } else {
                    usb_portal
                }
            };
            let b = before.compute_allowed(&mut ev);
            let a = after.compute_allowed(&mut ev);
            for (kind, b, a) in [
                ("shares", b.shares, a.shares),
                ("sockets", b.sockets, a.sockets),
                ("devices", b.devices, a.devices),
                ("features", b.features, a.features),
            ] {
                assert_eq!(
                    a & !b,
                    0,
                    "{}: restrict_to granted {} {:#b} -> {:#b} (has-wayland={}, has-usb-portal={})",
                    what,
                    kind,
                    b,
                    a,
                    wayland,
                    usb_portal
                );
            }
        }
    }
}

/// security-tradeoffs.md 4.6: an override that swaps a conditional that is
/// false here for one that is true (`if:all:true`, or a condition the host
/// meets) is not a restriction, and must not grant (red-team finding: the
/// lexical conditional comparison of adds_permissions let it through).
#[test]
fn restrict_to_never_grants_through_conditionals() {
    for (profile, over) in [
        (
            "[Context]\ndevices=dri;input;all;if:all:!has-input-device;\n",
            "[Context]\ndevices=!all;if:all:true;\n",
        ),
        (
            "[Context]\ndevices=dri;usb;if:usb:!has-usb-device;\n",
            "[Context]\ndevices=!usb;if:usb:has-usb-device;\n",
        ),
        (
            "[Context]\nsockets=wayland;x11;if:x11:!has-wayland;\n",
            "[Context]\nsockets=!x11;if:x11:true;\n",
        ),
        (
            "[Context]\nsockets=wayland;x11;if:x11:!has-wayland;\n",
            "[Context]\nsockets=!x11;if:x11:has-wayland;\n",
        ),
        (
            "[Context]\nshared=ipc;network;if:network:false;\n",
            "[Context]\nshared=!network;if:network:!false;\n",
        ),
        // fallback-x11 narrows x11 (compute_allowed): dropping it, or
        // swapping x11 for a true conditional, must not widen x11.
        (
            "[Context]\nsockets=wayland;x11;fallback-x11;\n",
            "[Context]\nsockets=!fallback-x11;\n",
        ),
        (
            "[Context]\nsockets=wayland;x11;fallback-x11;\n",
            "[Context]\nsockets=!x11;if:x11:true;\n",
        ),
        (
            "[Context]\nsockets=wayland;fallback-x11;\n",
            "[Context]\nsockets=!fallback-x11;x11;\n",
        ),
    ] {
        let (mut ctx, f) = profile_with_override(profile, over);
        let before = ctx.clone();
        let notes = ctx.restrict_to(&f);
        assert_no_new_bits(&before, &ctx, &format!("{:?} over {:?} ({:?})", over, profile, notes));
    }
    // a real restriction still applies: the device goes away entirely
    let (mut ctx, f) = profile_with_override(
        "[Context]\ndevices=dri;input;all;if:all:!has-input-device;\n",
        "[Context]\ndevices=!all;\n",
    );
    ctx.restrict_to(&f);
    assert_eq!(
        ctx.devices.0.get("all").map(|p| p.compute_allowed(&mut |_| true)),
        Some(false)
    );
    // and so does narrowing an unconditional grant to a conditional one
    let (mut ctx, f) = profile_with_override(
        "[Context]\nsockets=wayland;x11;\n",
        "[Context]\nsockets=!x11;if:x11:!has-wayland;\n",
    );
    assert_eq!(ctx.restrict_to(&f), vec!["socket x11".to_string()]);
    assert_eq!(ctx.compute_allowed(&mut |_| true).sockets & SOCKET_X11, 0);
    assert_ne!(ctx.compute_allowed(&mut never).sockets & SOCKET_X11, 0);
}

/// restrict_to never grants, for random profiles and override files drawn
/// from every permission kind and the whole condition vocabulary (negated
/// and unknown conditions included). Deterministic (fixed seed).
#[test]
fn restrict_to_never_grants_random() {
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut rnd = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut conds: Vec<String> = CONDITIONS.iter().map(|c| c.to_string()).collect();
    conds.extend(CONDITIONS.iter().map(|c| format!("!{}", c)));
    conds.extend(["unknown-condition".to_string(), "!unknown-condition".to_string()]);
    let kinds: [(&str, &[&str]); 4] = [
        ("shared", SHARES),
        ("sockets", SOCKETS),
        ("devices", DEVICES),
        ("features", FEATURES),
    ];
    let random_layer = |rnd: &mut dyn FnMut(usize) -> usize| {
        let mut s = String::from("[Context]\n");
        for (key, names) in kinds {
            let mut v = Vec::new();
            for _ in 0..rnd(5) {
                let name = names[rnd(names.len())];
                match rnd(3) {
                    0 => v.push(name.to_string()),
                    1 => v.push(format!("!{}", name)),
                    _ => v.push(format!("if:{}:{}", name, conds[rnd(conds.len())])),
                }
            }
            if !v.is_empty() {
                s.push_str(&format!("{}={};\n", key, v.join(";")));
            }
        }
        s
    };
    for i in 0..20000 {
        let profile = random_layer(&mut rnd);
        let over = random_layer(&mut rnd);
        let (mut ctx, f) = profile_with_override(&profile, &over);
        let before = ctx.clone();
        let notes = ctx.restrict_to(&f);
        assert_no_new_bits(
            &before,
            &ctx,
            &format!("case {}: {:?} over {:?} ({:?})", i, over, profile, notes),
        );
        // restricting again by the same layer changes nothing more
        let again = ctx.clone();
        let mut ctx2 = ctx.clone();
        ctx2.restrict_to(&f);
        assert_no_new_bits(&again, &ctx2, &format!("case {} (twice)", i));
    }
}

/// The X11 part of run::apply_overrides: runtime overrides (which can
/// grant), the X11 policy, the Flatpak overrides (restrict_to), the policy
/// again. The Flatpak overrides gain no socket over the same launch
/// without them, for every policy, profile the policy accepts, runtime
/// override and Flatpak override (red-team finding: with the policy only
/// after restrict_to, `!wayland` turned the `fallback-x11` the policy made
/// of a runtime override's `x11` back into an unconditional `x11`).
#[test]
fn restrict_to_cannot_undo_the_x11_policy() {
    let mut seed: u64 = 0x1234_5678_9abc_def1;
    let mut rnd = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let conds = [
        "true",
        "false",
        "has-wayland",
        "!has-wayland",
        "has-usb-portal",
        "!has-input-device",
    ];
    let names = ["x11", "wayland", "fallback-x11"];
    let layer = |rnd: &mut dyn FnMut(usize) -> usize| {
        let mut v = Vec::new();
        for _ in 0..rnd(5) {
            let name = names[rnd(names.len())];
            match rnd(3) {
                0 => v.push(name.to_string()),
                1 => v.push(format!("!{}", name)),
                _ => v.push(format!("if:{}:{}", name, conds[rnd(conds.len())])),
            }
        }
        v
    };
    let keyfile = |v: &[String]| format!("[Context]\nsockets={};\n", v.join(";"));
    let mut checked = 0;
    for i in 0..30000 {
        let (profile, runtime, over) = (layer(&mut rnd), layer(&mut rnd), layer(&mut rnd));
        for mode in X11_POLICIES {
            // the launcher refuses a profile that contradicts its policy
            if x11_policy_conflict(&profile, mode).is_some() {
                continue;
            }
            let (mut ctx, _) = profile_with_override(&keyfile(&profile), "");
            let mut d = Vec::new();
            ctx.merge(&crate::overrides::load_layer("runtime", &keyfile(&runtime), &mut d).unwrap());
            ctx.apply_x11_policy(mode);
            let mut f = ctx.clone();
            f.merge(&crate::overrides::load_layer("override", &keyfile(&over), &mut d).unwrap());
            let before = ctx.clone();
            ctx.restrict_to(&f);
            ctx.apply_x11_policy(mode);
            assert_no_new_bits(
                &before,
                &ctx,
                &format!("case {} ({}): {:?} over {:?} + {:?}", i, mode, over, profile, runtime),
            );
            checked += 1;
        }
    }
    assert!(checked > 30000, "{}", checked);
}

#[test]
fn unsupported_option_names_the_section_by_title() {
    let e = parse_finish_args(&["--frobnicate=1"]).unwrap_err();
    assert_eq!(e.arg, "--frobnicate=1");
    assert_eq!(
        e.msg,
        "unsupported option --frobnicate (see \"Accepted finish-args (for `permissions`)\" in docs/interfaces.md)"
    );
}
