// SPDX-License-Identifier: GPL-3.0-or-later
//
// `flatnix permissions` (permview.rs): the origin of each grant, the
// revoking finish-args, and the Nix snippet.

use super::*;
use crate::context::parse_finish_args;
use crate::profile::{LayerGrant, Profile};

const EX: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");

fn example() -> Profile {
    serde_json::from_str(EX).unwrap()
}

fn layer(name: &str, args: &[&str]) -> LayerGrant {
    let c = parse_finish_args(args).unwrap();
    LayerGrant {
        layer: name.into(),
        option: None,
        args: None,
        permissions: c.to_profile(),
    }
}

fn user(key: &str, args: &[&str]) -> LayerGrant {
    let mut l = layer(&format!("module:apps.{}", key), args);
    // as the builder records it (Plan.option_name): the key quoted where
    // Nix needs it
    l.option = Some(format!("security.flatnix.apps.{}.permissions", nix_attr(key)));
    l.args = Some(args.iter().map(|s| s.to_string()).collect());
    l
}

/// The example (Flathub: host, wayland + x11 that the X11 policy made
/// fallback-x11, ...), narrowed by the user, with the layers recorded.
fn recorded() -> Profile {
    let mut p = example();
    let flathub = layer(
        "flathub:org.gnome.TextEditor",
        &[
            "--share=ipc",
            "--socket=wayland",
            "--socket=x11",
            "--device=dri",
            "--filesystem=xdg-run/gvfsd",
            "--filesystem=host",
            "--filesystem=xdg-run/gvfs",
            "--talk-name=org.freedesktop.FileManager1",
            "--talk-name=org.gtk.vfs.*",
        ],
    );
    let mine = user(
        "gnome-text-editor",
        &["--nofilesystem=host", "--filesystem=xdg-documents"],
    );
    let x11 = layer("policy:x11=wayland-preferred", &["--socket=fallback-x11"]);
    p.match_.layers = vec![
        "flathub:org.gnome.TextEditor".into(),
        "module:apps.gnome-text-editor".into(),
        "policy:x11=wayland-preferred".into(),
    ];
    p.match_.layer_grants = Some(vec![flathub, mine, x11]);
    let eff = parse_finish_args(&[
        "--share=ipc",
        "--socket=wayland",
        "--socket=fallback-x11",
        "--device=dri",
        "--filesystem=xdg-run/gvfsd",
        "--nofilesystem=host",
        "--filesystem=xdg-run/gvfs",
        "--filesystem=xdg-documents",
        "--talk-name=org.freedesktop.FileManager1",
        "--talk-name=org.gtk.vfs.*",
        "--env=GDK_DEBUG=portals",
    ])
    .unwrap();
    p.permissions = eff.to_profile();
    p
}

fn origin_of(v: &View, arg: &str) -> Origin {
    v.rows
        .iter()
        .find(|(g, _)| g.arg == arg)
        .unwrap_or_else(|| panic!("no row {} in {:?}", arg, v.rows))
        .1
        .clone()
}

#[test]
fn parse() {
    let a = |v: &[&str]| parse_args(&v.iter().map(OsString::from).collect::<Vec<_>>());
    assert_eq!(
        a(&["org.gnome.TextEditor"]).unwrap(),
        Request {
            app_id: "org.gnome.TextEditor".into(),
            nix: false
        }
    );
    assert!(a(&["--nix", "org.gnome.TextEditor"]).unwrap().nix);
    assert!(a(&["org.gnome.TextEditor", "--nix"]).unwrap().nix);
    assert!(a(&["--", "org.gnome.TextEditor"]).is_ok());
    assert!(a(&[]).unwrap_err().contains("expected one app ID"));
    assert!(a(&["a.b.C", "d.e.F"]).is_err());
    assert!(a(&["--write", "org.gnome.TextEditor"])
        .unwrap_err()
        .contains("only option is --nix"));
    assert!(a(&["not an id"]).unwrap_err().contains("not an app ID"));
}

#[test]
fn grants_and_revokes() {
    let c = parse_finish_args(&[
        "--share=network",
        "--socket-if=x11:!has-wayland",
        "--socket=fallback-x11",
        "--nosocket=pulseaudio",
        "--filesystem=home:ro",
        "--filesystem=/a\\:b:create",
        "--nofilesystem=xdg-config",
        "--env=A=1",
        "--unset-env=B",
        "--talk-name=org.a.B",
        "--system-own-name=org.c.D",
        "--add-policy=x.y=z",
        "--usb=vnd:1234",
        "--persist=.foo",
    ])
    .unwrap();
    let g: Vec<(String, Option<String>)> = grants(&c).into_iter().map(|g| (g.arg, g.revoke)).collect();
    let has = |a: &str, r: Option<&str>| {
        assert!(
            g.contains(&(a.to_string(), r.map(String::from))),
            "{} / {:?} not in {:?}",
            a,
            r,
            g
        )
    };
    has("--share=network", Some("--unshare=network"));
    has("--socket-if=x11:!has-wayland", Some("--nosocket=x11"));
    has("--socket=fallback-x11", Some("--nosocket=x11"));
    has("--nosocket=pulseaudio", None);
    has("--filesystem=home:ro", Some("--nofilesystem=home"));
    has("--filesystem=/a\\:b:create", Some("--nofilesystem=/a\\:b"));
    has("--nofilesystem=xdg-config", None);
    has("--env=A=1", Some("--unset-env=A"));
    has("--unset-env=B", None);
    has("--talk-name=org.a.B", Some("--no-talk-name=org.a.B"));
    has("--system-own-name=org.c.D", Some("--system-no-talk-name=org.c.D"));
    has("--add-policy=x.y=z", Some("--remove-policy=x.y=z"));
    has("--usb=vnd:1234", Some("--nousb=vnd:1234"));
    has("--persist=.foo", None);
    // every revoking line is a finish-arg apps.<name>.permissions takes,
    // and applied, it takes the grant away
    for (arg, r) in &g {
        let Some(r) = r else { continue };
        let mut after = c.clone();
        after.merge(&parse_finish_args(&[r.as_str()]).unwrap());
        let left: Vec<String> = grants(&after).into_iter().map(|g| g.arg).collect();
        if r.starts_with("--nousb=") {
            // a hidden device stays hidden whatever lists it as
            // enumerable (Flatpak's hidden-devices win)
            assert!(left.contains(r), "{} not hidden by {}", arg, r);
            continue;
        }
        assert!(!left.contains(arg), "{} still there after {}", arg, r);
    }
}

#[test]
fn origins_recorded() {
    let p = recorded();
    let v = view(&p, None).unwrap();
    assert!(v.recorded);
    let fl = Origin::Layer("flathub:org.gnome.TextEditor".into());
    let me = Origin::Layer("module:apps.gnome-text-editor".into());
    assert_eq!(origin_of(&v, "--share=ipc"), fl);
    assert_eq!(origin_of(&v, "--filesystem=xdg-run/gvfs"), fl);
    assert_eq!(origin_of(&v, "--talk-name=org.gtk.vfs.*"), fl);
    assert_eq!(origin_of(&v, "--nofilesystem=host"), me);
    assert_eq!(origin_of(&v, "--filesystem=xdg-documents"), me);
    // the policy's addition, not the wayland it kept
    assert_eq!(
        origin_of(&v, "--socket=fallback-x11"),
        Origin::Layer("policy:x11=wayland-preferred".into())
    );
    assert_eq!(origin_of(&v, "--socket=wayland"), fl);
    // no layer set it as it is
    assert_eq!(origin_of(&v, "--env=GDK_DEBUG=portals"), Origin::Build);
    assert!(v.removed_at_launch.is_empty());
    assert_eq!(v.option, "security.flatnix.apps.gnome-text-editor.permissions");
    assert_eq!(
        v.current.as_deref(),
        Some(
            &[
                "--nofilesystem=host".to_string(),
                "--filesystem=xdg-documents".to_string()
            ][..]
        )
    );
    let text = format_text(&v);
    assert!(
        text.contains("layers: flathub:org.gnome.TextEditor, module:apps.gnome-text-editor"),
        "{}",
        text
    );
    assert!(
        text.lines()
            .any(|l| l.contains("--share=ipc") && l.ends_with("  Flathub")),
        "{}",
        text
    );
    assert!(
        text.lines()
            .any(|l| l.contains("--filesystem=xdg-documents") && l.ends_with("your config (apps.gnome-text-editor)")),
        "{}",
        text
    );
    assert!(!text.contains("not recorded"), "{}", text);
}

#[test]
fn last_layer_wins() {
    // the user grants again what Flathub granted: theirs now
    let mut p = recorded();
    p.match_.layer_grants.as_mut().unwrap()[1] = user("gnome-text-editor", &["--share=ipc", "--nofilesystem=host"]);
    let v = view(&p, None).unwrap();
    assert_eq!(
        origin_of(&v, "--share=ipc"),
        Origin::Layer("module:apps.gnome-text-editor".into())
    );
}

#[test]
fn launch_overrides() {
    let p = recorded();
    // an override file took ipc away and granted a socket
    let mut launch = Context::from_profile(&p.permissions).unwrap();
    launch.merge(&parse_finish_args(&["--unshare=ipc", "--socket=pulseaudio"]).unwrap());
    let v = view(&p, Some(&launch)).unwrap();
    assert_eq!(origin_of(&v, "--socket=pulseaudio"), Origin::Launch);
    assert_eq!(origin_of(&v, "--unshare=ipc"), Origin::Launch);
    assert_eq!(v.removed_at_launch, vec!["--share=ipc".to_string()]);
    let text = format_text(&v);
    assert!(
        text.contains("taken away at launch by an override file:\n  --share=ipc\n"),
        "{}",
        text
    );
    let nix = format_nix(&v);
    // the snippet never revokes what a launch-time file granted
    assert!(!nix.contains("--nosocket=pulseaudio"), "{}", nix);
    assert!(nix.contains("override files read at launch"), "{}", nix);
}

#[test]
fn not_recorded() {
    let mut p = recorded();
    p.match_.layer_grants = None;
    let v = view(&p, None).unwrap();
    assert!(!v.recorded);
    assert!(v.rows.iter().all(|(_, o)| *o == Origin::Unknown));
    assert!(format_text(&v).contains("security.flatnix.permissionOrigins = true"));
    let nix = format_nix(&v);
    assert!(
        nix.contains("security.flatnix.apps.gnome-text-editor.permissions = [\n"),
        "{}",
        nix
    );
    assert!(nix.contains("current entries of this option are not shown"), "{}", nix);
    assert!(nix.contains("  # from source not recorded\n"), "{}", nix);
    assert!(nix.contains("  # \"--nofilesystem=xdg-documents\"\n"), "{}", nix);
}

#[test]
fn single_layer_needs_no_record() {
    // the example: one layer, so everything in the profile is from it
    let v = view(&example(), None).unwrap();
    assert!(!v.recorded);
    assert!(v
        .rows
        .iter()
        .all(|(_, o)| *o == Origin::Layer("flathub:org.gnome.TextEditor".into())));
    assert!(!format_text(&v).contains("note:"));
}

#[test]
fn nix_snippet() {
    let v = view(&recorded(), None).unwrap();
    let nix = format_nix(&v);
    let expected = "security.flatnix.apps.gnome-text-editor.permissions = [
  \"--nofilesystem=host\"
  \"--filesystem=xdg-documents\"
  # from Flathub
  # \"--unshare=ipc\"
  # \"--nosocket=wayland\"
  # \"--nodevice=dri\"
  # \"--nofilesystem=xdg-run/gvfsd\"
  # \"--nofilesystem=xdg-run/gvfs\"
  # \"--no-talk-name=org.freedesktop.FileManager1\"
  # \"--no-talk-name=org.gtk.vfs.*\"
  # from flatnix X11 policy (wayland-preferred)
  # \"--nosocket=x11\"
  # from flatnix (build-time adjustment)
  # \"--unset-env=GDK_DEBUG\"
];
";
    assert!(nix.ends_with(expected), "{}", nix);
    assert!(nix.starts_with("# flatnix permissions org.gnome.TextEditor --nix\n"));
}

/// Every line of the snippet, uncommented and applied as the user's last
/// layer, revokes the grant it names: the effective permissions lose
/// exactly that grant (the shown permissions before and after).
#[test]
fn snippet_applies() {
    let p = recorded();
    let v = view(&p, None).unwrap();
    let before: Vec<String> = v.rows.iter().map(|(g, _)| g.arg.clone()).collect();
    for (g, _) in &v.rows {
        let Some(r) = &g.revoke else { continue };
        if v.current.as_ref().unwrap().contains(r) {
            continue;
        }
        let mut ctx = Context::from_profile(&p.permissions).unwrap();
        ctx.merge(&parse_finish_args(&[r.as_str()]).unwrap());
        let after: Vec<String> = grants(&ctx).into_iter().map(|g| g.arg).collect();
        assert!(!after.contains(&g.arg), "{} survives {}", g.arg, r);
        for b in &before {
            if *b != g.arg && !b.ends_with(&g.arg["--".len()..]) {
                assert!(after.contains(b), "{} also lost {}", r, b);
            }
        }
    }
}

#[test]
fn other_keys_and_quoting() {
    let mut p = recorded();
    let ls = p.match_.layer_grants.as_mut().unwrap();
    ls.insert(1, user("org.gnome.TextEditor", &["--filesystem=xdg-download"]));
    let v = view(&p, None).unwrap();
    // the last entry is the one the snippet replaces
    assert_eq!(v.option, "security.flatnix.apps.gnome-text-editor.permissions");
    let nix = format_nix(&v);
    assert!(
        nix.contains(
            "# security.flatnix.apps.\"org.gnome.TextEditor\".permissions also sets: \"--filesystem=xdg-download\"\n"
        ),
        "{}",
        nix
    );
    assert_eq!(nix_attr("gimp"), "gimp");
    assert_eq!(nix_attr("org.gimp.GIMP"), "\"org.gimp.GIMP\"");
    assert_eq!(nix_attr("in"), "\"in\"");
    assert_eq!(nix_string("a\"b\\c${d}$e"), "\"a\\\"b\\\\c\\${d}$e\"");
}

#[test]
fn attr_paths() {
    assert!(is_attr_path("security.flatnix.apps.gimp.permissions"));
    assert!(is_attr_path("apps.\"org.gimp.GIMP\".permissions"));
    assert!(is_attr_path("apps.\"my app\".permissions"));
    assert!(is_attr_path("apps.\"a\\\"b\\${c}\".permissions"));
    assert!(!is_attr_path("flatnix.lib.wrapPackage argument permissions"));
    assert!(!is_attr_path(
        "flatnix.lib.wrapPackage argument permissions or overrides.fake.permissions"
    ));
    assert!(!is_attr_path("apps.org.\"x"));
    assert!(!is_attr_path("apps.\"${x}\".permissions"));
    assert!(!is_attr_path("apps..x"));
    assert!(!is_attr_path("apps.1x"));
    assert!(!is_attr_path(""));
}

#[test]
fn app_id_key_wins() {
    // the winning entry keyed by app ID (or any name that is not a bare
    // identifier, a space included): the snippet sets that attribute path,
    // quoted as Nix reads it, not a flatnix.lib argument
    for key in ["org.gnome.TextEditor", "my editor"] {
        let mut p = recorded();
        let ls = p.match_.layer_grants.as_mut().unwrap();
        ls[1] = user(key, &["--nofilesystem=host", "--filesystem=xdg-documents"]);
        p.match_.layers[1] = format!("module:apps.{}", key);
        let v = view(&p, None).unwrap();
        let nix = format_nix(&v);
        let want = format!(
            "\nsecurity.flatnix.apps.\"{}\".permissions = [\n  \"--nofilesystem=host\"\n",
            key
        );
        assert!(nix.contains(&want), "{}", nix);
        assert!(!nix.contains("# Set by:"), "{}", nix);
    }
}

#[test]
fn hostile_values_stay_inert() {
    // a value with a terminal escape and Nix interpolation: shown escaped,
    // and the snippet's string interpolates nothing
    let mut p = recorded();
    p.permissions
        .environment
        .insert("X".into(), Some("\u{1b}]0;t\u{7}${builtins.x}".into()));
    let v = view(&p, None).unwrap();
    let text = format_text(&v);
    assert!(!text.contains('\u{1b}'), "{:?}", text);
    let nix = format_nix(&v);
    assert!(!nix.contains('\u{1b}'), "{:?}", nix);
    assert!(nix.contains("\"--unset-env=X\""), "{}", nix);
    let mut p = recorded();
    p.match_.layer_grants.as_mut().unwrap()[1].args = Some(vec!["--env=Y=${x}\"\u{1b}".into()]);
    let nix = format_nix(&view(&p, None).unwrap());
    assert!(nix.contains("\"--env=Y=\\${x}\\\"\\u{1b}\""), "{}", nix);
}

#[test]
fn layer_labels() {
    // strictness = "narrowed" (security-tradeoffs.md 4.14) has its own label
    assert_eq!(label("nix-narrowed"), "flatnix narrowing (strictness = narrowed)");
    assert_eq!(label("flathub:org.example.App"), "Flathub");
    assert_eq!(label("nix-electron:x"), "flatnix (nix-electron:x)");
}
