// SPDX-License-Identifier: GPL-3.0-or-later
//
// Limits and refusals of the flatpak-context port: bus and app ID names,
// the system-bus finish-args, the filesystem and USB parsers, and the
// profile's permission object. Every refusal is checked with its message,
// so that a test cannot pass on another error than the one it is about.

use super::finish_args::parse_finish_args;
use super::*;
use crate::profile::ProfilePermissions;

/// `n` bytes of a valid name: `a.bbb...`.
fn name_of_len(prefix: &str, n: usize) -> String {
    format!("{}{}", prefix, "b".repeat(n - prefix.len()))
}

fn err_of(args: &[&str]) -> String {
    parse_finish_args(args).unwrap_err().to_string()
}

/// The options that the builder and the modules accept (`finishArgs`) are
/// known here too.
#[test]
fn every_accepted_option_is_known() {
    let lists: serde_json::Value = serde_json::from_str(include_str!("../../../lib/data/shared-lists.json")).unwrap();
    for o in lists["finishArgs"].as_array().unwrap() {
        if let Err(e) = parse_finish_args(&[format!("--{}=", o.as_str().unwrap())]) {
            assert!(
                !e.msg.starts_with("unsupported option"),
                "{} (lib/data/shared-lists.json has it, launcher/src/context/finish_args.rs does not)",
                e.msg
            );
        }
    }
}

/// The three system-bus finish-args land in the system bus map with their
/// own policy, and nowhere else (each one's match arm deleted fell through
/// to the a11y bus's `own`).
#[test]
fn system_bus_finish_args() {
    let c = parse_finish_args(&[
        "--system-talk-name=org.example.S",
        "--system-own-name=org.example.O",
        "--system-no-talk-name=org.example.N",
    ])
    .unwrap();
    let want: BTreeMap<String, Policy> = [
        ("org.example.S".to_string(), Policy::Talk),
        ("org.example.O".to_string(), Policy::Own),
        ("org.example.N".to_string(), Policy::None),
    ]
    .into();
    assert_eq!(c.system_bus, want);
    assert!(c.session_bus.is_empty(), "{:?}", c.session_bus);
    assert!(c.a11y_bus.is_empty(), "{:?}", c.a11y_bus);
    assert!(c.needs_system_bus_proxy());
    assert!(c.session_bus.is_empty());
    // and the session-bus ones stay on the session bus
    let c = parse_finish_args(&[
        "--talk-name=org.example.S",
        "--own-name=org.example.O",
        "--no-talk-name=org.example.N",
        "--a11y-own-name=org.example.A",
    ])
    .unwrap();
    assert_eq!(c.session_bus.get("org.example.S"), Some(&Policy::Talk));
    assert_eq!(c.session_bus.get("org.example.O"), Some(&Policy::Own));
    assert_eq!(c.session_bus.get("org.example.N"), Some(&Policy::None));
    assert_eq!(c.a11y_bus.len(), 1);
    assert_eq!(c.a11y_bus.get("org.example.A"), Some(&Policy::Own));
    assert!(c.system_bus.is_empty());
    // a system-bus name is checked like any other
    assert_eq!(
        err_of(&["--system-talk-name=:1.2"]),
        "--system-talk-name=:1.2: Invalid dbus name :1.2"
    );
}

#[test]
fn bus_proxies_follow_the_maps() {
    let mut c = Context::new();
    assert!(c.session_bus.is_empty());
    assert!(!c.needs_system_bus_proxy());
    c.session_bus.insert("org.example.A".into(), Policy::See);
    assert!(!c.session_bus.is_empty());
    assert!(!c.needs_system_bus_proxy());
    c.system_bus.insert("org.example.B".into(), Policy::None);
    assert!(c.needs_system_bus_proxy());
    c.session_bus.clear();
    assert!(c.session_bus.is_empty());
}

#[test]
fn dbus_name_limits() {
    let n255 = name_of_len("a.", 255);
    assert!(is_dbus_name(&n255));
    assert!(verify_dbus_name(&n255));
    let n256 = name_of_len("a.", 256);
    assert!(!is_dbus_name(&n256));
    assert!(!verify_dbus_name(&n256));
    for ok in ["org.foo", "org.f-o", "org._x", "org.foo.*", "a.b"] {
        assert!(verify_dbus_name(ok), "{}", ok);
    }
    for bad in [
        ".org.foo",
        "org.foo.",
        "org..foo",
        "org",
        "",
        "org.1x",
        ":1.2",
        "org.f o",
        "org.f/o",
        "org.*",
        "org.foo.*.*",
    ] {
        assert!(!verify_dbus_name(bad), "{:?}", bad);
    }
    assert_eq!(
        err_of(&["--own-name=.org.foo"]),
        "--own-name=.org.foo: Invalid dbus name .org.foo"
    );
    assert_eq!(
        err_of(&[&format!("--talk-name={}", n256)]),
        format!("--talk-name={}: Invalid dbus name {}", n256, n256)
    );
}

#[test]
fn app_id_limits() {
    let id255 = name_of_len("org.example.", 255);
    assert!(is_valid_app_id(&id255));
    assert!(!is_valid_app_id(&name_of_len("org.example.", 256)));
    for ok in ["org.example.App", "org.example.my-app", "_a._b.c"] {
        assert!(is_valid_app_id(ok), "{}", ok);
    }
    for bad in [
        "org.example",
        "org.ex-ample.App",
        "org.example.1App",
        "org..App",
        "org.example.App.",
        "",
    ] {
        assert!(!is_valid_app_id(bad), "{:?}", bad);
    }
}

#[test]
fn policy_names() {
    for (s, p) in [
        ("none", Policy::None),
        ("see", Policy::See),
        ("talk", Policy::Talk),
        ("own", Policy::Own),
    ] {
        assert_eq!(Policy::parse(s), Some(p));
        assert_eq!(p.as_str(), s);
    }
    for bad in ["", "Own", "talk ", "owner"] {
        assert_eq!(Policy::parse(bad), None, "{:?}", bad);
    }
    assert!(Policy::None < Policy::See && Policy::See < Policy::Talk && Policy::Talk < Policy::Own);
}

#[test]
fn permission_dup_keeps_reset_and_conditionals() {
    let mut p = Permissions::default();
    p.from_strv(&["!x11", "if:x11:has-wayland", "if:x11:!has-usb-portal"])
        .unwrap();
    let x = &p.0["x11"];
    assert!(x.reset && !x.allowed);
    let d = x.dup();
    assert_eq!((d.allowed, d.reset), (false, true));
    assert_eq!(d.conditionals, vec!["!has-usb-portal", "has-wayland"]);
    let mut q = Permission::default();
    q.set_allowed();
    let d = q.dup();
    assert_eq!((d.allowed, d.reset, d.conditionals.len()), (true, true, 0));
}

/// `host-reset` and `:reset`: the Flatpak rules, with their messages.
#[test]
fn filesystem_reset_rules() {
    assert_eq!(
        parse_filesystem("host-reset", true).unwrap(),
        ("host-reset".into(), FsMode::None)
    );
    assert_eq!(
        parse_filesystem("host:reset", true).unwrap(),
        ("host-reset".into(), FsMode::None)
    );
    for (token, negated, msg) in [
        (
            "host-reset",
            false,
            "Filesystem token \"host-reset\" is only applicable for --nofilesystem",
        ),
        (
            "host-reset:ro",
            true,
            "Filesystem token \"host-reset\" cannot be used with a suffix",
        ),
        (
            "host-reset:",
            true,
            "Filesystem token \"host-reset\" cannot be used with a suffix",
        ),
        (
            "host:reset",
            false,
            "Filesystem suffix \"reset\" only applies to --nofilesystem",
        ),
        (
            "home:reset",
            true,
            "Filesystem suffix \"reset\" can only be applied to --nofilesystem=host",
        ),
        (
            "/x:reset",
            true,
            "Filesystem suffix \"reset\" can only be applied to --nofilesystem=host",
        ),
    ] {
        let e = parse_filesystem(token, negated).unwrap_err();
        assert_eq!(e.msg, msg, "{} {}", token, negated);
        assert!(!e.invalid_data);
    }
    assert_eq!(
        err_of(&["--filesystem=host-reset"]),
        "--filesystem=host-reset: Filesystem token \"host-reset\" is only applicable for --nofilesystem"
    );
    assert!(parse_finish_args(&["--nofilesystem=host:reset"]).is_ok());
}

/// An unknown mode suffix: read-write in the lenient parser (Flatpak's
/// `Unexpected filesystem suffix ..., ignoring`, used for override files),
/// an error in the strict one (profiles).
#[test]
fn filesystem_suffix_strict_and_lenient() {
    for (token, mode) in [
        ("~/x:ro", FsMode::ReadOnly),
        ("~/x:rw", FsMode::ReadWrite),
        ("~/x:create", FsMode::Create),
        ("~/x:", FsMode::ReadWrite),
        ("~/x", FsMode::ReadWrite),
    ] {
        assert_eq!(parse_filesystem(token, false).unwrap(), ("~/x".into(), mode));
        assert_eq!(parse_filesystem_strict(token, false).unwrap(), ("~/x".into(), mode));
    }
    for bad in ["~/x:rwx", "~/x:RO", "~/x:r", "~/x:ro:ro"] {
        assert_eq!(
            parse_filesystem(bad, false).unwrap(),
            ("~/x".into(), FsMode::ReadWrite),
            "{}",
            bad
        );
        let e = parse_filesystem_strict(bad, false).unwrap_err();
        let suffix = &bad["~/x:".len()..];
        assert_eq!(
            e.msg,
            format!(
                "Unexpected filesystem suffix \":{}\" in {:?} (valid: :ro, :rw, :create, and :reset with \
                 --nofilesystem=host)",
                suffix, bad
            )
        );
        // hidden: still a typo
        assert!(parse_filesystem_strict(bad, true).is_err(), "{}", bad);
    }
    // an escaped colon is part of the path, not a suffix
    assert_eq!(
        parse_filesystem_strict("~/x\\:rwx", false).unwrap(),
        ("~/x:rwx".into(), FsMode::ReadWrite)
    );
    assert_eq!(
        parse_filesystem_strict("host:reset", true).unwrap(),
        ("host-reset".into(), FsMode::None)
    );
}

#[test]
fn usb_queries() {
    for ok in [
        "all",
        "cls:0e:*",
        "cls:0E:01",
        "vnd:0fd9",
        "vnd:0fd9+dev:1234",
        "dev:1234+vnd:beef",
        "cls:0e:01+vnd:0fd9",
    ] {
        assert_eq!(parse_usb_query(ok).map(|_| ()), Ok(()), "{}", ok);
    }
    for (bad, msg) in [
        ("", "Empty USB query".to_string()),
        // Flatpak's test-context.c refuses a wildcard class
        ("cls:*:*", r#"Invalid USB class in "cls:*:*""#.into()),
        ("cls:zz:00", r#"Invalid USB class in "cls:zz:00""#.into()),
        ("cls:0e:zz", r#"Invalid USB subclass in "cls:0e:zz""#.into()),
        (
            "cls:0e",
            "USB query rule 'cls' must be in the form CLASS:SUBCLASS or CLASS:*".into(),
        ),
        (
            "cls:0e:00:00",
            r#"USB device queries must be in the form TYPE:DATA: "cls:0e:00:00""#.into(),
        ),
        (
            "vnd:12345",
            "USB query rule 'vnd' must have a valid 4-digit hexadecimal id".into(),
        ),
        (
            "vnd:+234",
            "USB query rule 'vnd' must have a valid 4-digit hexadecimal id".into(),
        ),
        ("all:x", "USB device query 'all' must not have data".into()),
        (
            "a:b:c:d",
            r#"USB device queries must be in the form TYPE:DATA: "a:b:c:d""#.into(),
        ),
        ("vnd:1234+", "Unknown USB query rule ".into()),
        (
            "vnd:1234+vnd:5678",
            r#"Multiple USB query rules of the same type is not supported: "vnd:1234+vnd:5678""#.into(),
        ),
        (
            "all+vnd:1234",
            r#"'all' must not contain extra query rules: "all+vnd:1234""#.into(),
        ),
        (
            "dev:1234",
            r#"USB queries with 'dev' must also specify vendors: "dev:1234""#.into(),
        ),
        (
            "dev:1234+cls:0e:*",
            r#"USB queries with 'dev' must also specify vendors: "dev:1234+cls:0e:*""#.into(),
        ),
    ] {
        assert_eq!(parse_usb_query(bad).map(|_| ()), Err(msg), "{:?}", bad);
    }
    // the finish-args and the usb list refuse the same
    assert_eq!(
        err_of(&["--usb=vnd:1234+vnd:5678"]),
        r#"--usb=vnd:1234+vnd:5678: Multiple USB query rules of the same type is not supported: "vnd:1234+vnd:5678""#
    );
    assert!(err_of(&["--nousb=dev:1234"]).contains("must also specify vendors"));
    assert!(err_of(&["--usb-list=vnd:0fd9;all+vnd:1234"]).contains("'all' must not contain"));
}

fn perms(json: serde_json::Value) -> ProfilePermissions {
    let mut base = serde_json::json!({
        "context": {"shared": [], "sockets": [], "devices": [], "features": [], "filesystems": [], "persistent": []},
        "sessionBus": {}, "systemBus": {}, "a11yBus": {}, "environment": {}, "policies": {},
        "usb": {}, "dconf": {}, "extraBinds": []
    });
    for (k, v) in json.as_object().unwrap() {
        if k == "context" {
            for (ck, cv) in v.as_object().unwrap() {
                base["context"][ck] = cv.clone();
            }
        } else {
            base[k] = v.clone();
        }
    }
    serde_json::from_value(base).unwrap()
}

/// What `from_profile` refuses in a profile's permission object.
#[test]
fn from_profile_refusals() {
    assert!(Context::from_profile(&perms(serde_json::json!({}))).is_ok());
    // names /.flatpak-info holds as written are fine (Flatpak takes them too)
    let c = Context::from_profile(&perms(serde_json::json!({"environment": {"A B": "x", "_A1": null}}))).unwrap();
    assert_eq!(c.env.get("A B"), Some(&Some("x".to_string())));
    assert_eq!(c.env.get("_A1"), Some(&None));
    for (p, msg) in [
        (
            serde_json::json!({"environment": {" A": "x"}}),
            r#"invalid environment variable name " A""#,
        ),
        (
            serde_json::json!({"environment": {"A=B": "x"}}),
            r#"invalid environment variable name "A=B""#,
        ),
        (
            serde_json::json!({"environment": {"#A": "x"}}),
            r##"invalid environment variable name "#A""##,
        ),
        (
            serde_json::json!({"environment": {"A[x]": "x"}}),
            r#"invalid environment variable name "A[x]""#,
        ),
        (
            serde_json::json!({"environment": {"": "x"}}),
            r#"invalid environment variable name """#,
        ),
        (
            serde_json::json!({"context": {"persistent": ["../.ssh"]}}),
            r#"persistent path "../.ssh" contains .."#,
        ),
        (
            serde_json::json!({"context": {"persistent": ["a/../../x"]}}),
            r#"persistent path "a/../../x" contains .."#,
        ),
        (
            serde_json::json!({"context": {"sockets": ["bogus"]}}),
            r#"unknown permission "bogus""#,
        ),
        (
            serde_json::json!({"context": {"sockets": ["if:x11:bogus"]}}),
            r#"unknown condition in "if:x11:bogus""#,
        ),
        (
            serde_json::json!({"context": {"filesystems": ["~/x:rwx"]}}),
            r#"filesystem "~/x:rwx": Unexpected filesystem suffix ":rwx" in "~/x:rwx" (valid: :ro, :rw, :create, and :reset with --nofilesystem=host)"#,
        ),
        (
            serde_json::json!({"context": {"filesystems": ["/a/../b"]}}),
            r#"filesystem "/a/../b": Filesystem location "/a/../b" contains "..""#,
        ),
        (
            serde_json::json!({"sessionBus": {".org.foo": "talk"}}),
            "Invalid dbus name .org.foo",
        ),
        (
            serde_json::json!({"systemBus": {"org.foo": "owner"}}),
            r#"invalid bus policy "owner" for org.foo"#,
        ),
        (
            serde_json::json!({"policies": {"a.b": {"k": ["v"]}}}),
            r#"invalid policy name "a.b.k""#,
        ),
        (
            serde_json::json!({"usb": {"enumerable-devices": ["dev:1234"]}}),
            r#"USB queries with 'dev' must also specify vendors: "dev:1234""#,
        ),
        (
            serde_json::json!({"dconf": {"a\nb": "x"}}),
            r#"invalid dconf key "a\nb""#,
        ),
    ] {
        assert_eq!(Context::from_profile(&perms(p.clone())).unwrap_err(), msg, "{}", p);
    }
}

/// A set of unconditional permission layers (conditional ones:
/// `restrict_to_never_grants_*` in tests.rs).
fn layers() -> Vec<Context> {
    let sets: &[&[&str]] = &[
        &[],
        &["--share=network"],
        &["--unshare=network"],
        &["--socket=x11", "--socket=wayland"],
        &["--nosocket=x11"],
        &["--socket=fallback-x11"],
        &["--device=dri", "--allow=devel"],
        &["--nodevice=dri"],
        &["--filesystem=home"],
        &["--filesystem=home:ro", "--filesystem=xdg-download:create"],
        &["--nofilesystem=home"],
        &["--nofilesystem=host:reset"],
        &["--talk-name=org.example.B"],
        &["--own-name=org.example.B", "--system-own-name=org.example.S"],
        &["--system-talk-name=org.example.S"],
        &["--usb=vnd:1234"],
        &["--nousb=all"],
    ];
    let mut out: Vec<Context> = sets.iter().map(|s| parse_finish_args(s).unwrap()).collect();
    // and pairs of them merged
    for a in sets {
        for b in sets.iter().step_by(3) {
            let mut c = parse_finish_args(a).unwrap();
            c.merge(&parse_finish_args(b).unwrap());
            out.push(c);
        }
    }
    out
}

/// `adds_permissions` (Flatpak's report diff) finds a grant, and never one
/// in a context narrowed by `restrict_to`.
#[test]
fn restricted_contexts_add_nothing() {
    let none = Context::new();
    for g in [
        "--share=network",
        "--socket=x11",
        "--device=dri",
        "--allow=devel",
        "--filesystem=home:ro",
        "--talk-name=org.example.B",
        "--system-talk-name=org.example.S",
        "--usb=vnd:1234",
    ] {
        let c = parse_finish_args(&[g]).unwrap();
        assert!(Context::adds_permissions(&none, &c), "{}", g);
        assert!(!Context::adds_permissions(&c, &none), "{}", g);
        assert!(!Context::adds_permissions(&c, &c), "{}", g);
    }
    let ro = parse_finish_args(&["--filesystem=home:ro"]).unwrap();
    let rw = parse_finish_args(&["--filesystem=home"]).unwrap();
    assert!(Context::adds_permissions(&ro, &rw));
    assert!(!Context::adds_permissions(&rw, &ro));
    let talk = parse_finish_args(&["--talk-name=org.example.B"]).unwrap();
    let own = parse_finish_args(&["--own-name=org.example.B"]).unwrap();
    assert!(Context::adds_permissions(&talk, &own));
    assert!(!Context::adds_permissions(&own, &talk));

    let all = layers();
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            let mut r = a.clone();
            r.restrict_to(b);
            assert!(
                !Context::adds_permissions(a, &r),
                "layer {} restricted to layer {} grants: {:?} -> {:?}",
                i,
                j,
                a.to_args(),
                r.to_args()
            );
        }
    }
}

/// `host-reset` spelt with trailing `/` or `/.`: the location is only known
/// after the slashes are cleaned up, so the "only for --nofilesystem" rule
/// has to hold for the cleaned-up name too. Flatpak grants nothing here
/// (its `take_filesystem` returns on a non-hidden `host-reset`); before the
/// fix the launcher granted `host` read-write. Found by fuzzing
/// (launcher/fuzz, target filesystem).
#[test]
fn host_reset_with_trailing_slashes() {
    for token in [
        "host-reset/",
        "host-reset///",
        "host-reset/.",
        "host-reset/:ro",
        "host-reset//./",
    ] {
        let e = parse_filesystem(token, false).unwrap_err();
        assert_eq!(
            e.msg, "Filesystem token \"host-reset\" is only applicable for --nofilesystem",
            "{}",
            token
        );
        assert!(parse_filesystem_strict(token, false).is_err(), "{}", token);
        assert!(
            parse_finish_args(&[&format!("--filesystem={}", token)]).is_err(),
            "{}",
            token
        );
    }
    // hidden, it is the reset marker as before
    assert_eq!(
        parse_filesystem("host-reset/", true).unwrap(),
        ("host-reset".into(), FsMode::None)
    );
    // app metadata: dropped, never `host`
    let mut ctx = Context::new();
    let mut dropped = Vec::new();
    ctx.load_metadata(
        &crate::keyfile::KeyFile::parse("[Context]\nfilesystems=host-reset/;host-reset/.;xdg-music;\n"),
        &mut dropped,
    )
    .unwrap();
    assert_eq!(ctx.filesystem_mode("host"), None);
    assert_eq!(ctx.filesystem_mode("host-reset"), None);
    assert_eq!(ctx.filesystem_mode("xdg-music"), Some(FsMode::ReadWrite));
    assert_eq!(dropped.len(), 2, "{:?}", dropped);
    // a profile is read with the same parser
    assert!(Context::from_profile(&perms(serde_json::json!({"context": {"filesystems": ["host-reset/"]}}))).is_err());
    // and a non-hidden reset marker that reaches take_filesystem anyway
    // grants nothing (Flatpak's g_return_if_fail)
    let mut ctx = Context::new();
    ctx.take_filesystem("host-reset".into(), FsMode::ReadWrite);
    assert_eq!(ctx.filesystem_mode("host"), None);
    assert_eq!(ctx.filesystem_mode("host-reset"), None);
}
