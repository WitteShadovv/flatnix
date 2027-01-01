// SPDX-License-Identifier: GPL-3.0-or-later
//
// Profile::validate, one refusal at a time: each case changes one field of
// an example profile and checks the error message, so that a case cannot
// pass on another check than the one it is about.

use super::*;
use serde_json::{json, Value};

const EX1: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
const EX_CLI: &str = include_str!("../../docs/examples/org.flatnix.cli.my-agent.profile.json");

const H: &str = "/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0";

fn check(base: &str, f: &dyn Fn(&mut Value)) -> Result<Profile, String> {
    let mut v: Value = serde_json::from_str(base).unwrap();
    f(&mut v);
    Profile::from_json(&v.to_string())
}

/// `f` applied to the example profile is refused with exactly `msg`.
#[track_caller]
fn refused(base: &str, msg: &str, f: &dyn Fn(&mut Value)) {
    match check(base, f) {
        Ok(_) => panic!("accepted, expected {:?}", msg),
        Err(e) => assert_eq!(e, msg),
    }
}

#[track_caller]
fn accepted(base: &str, f: &dyn Fn(&mut Value)) -> Profile {
    check(base, f).unwrap_or_else(|e| panic!("refused: {}", e))
}

#[test]
fn examples_are_valid() {
    accepted(EX1, &|_| {});
    accepted(EX_CLI, &|_| {});
}

/// The permissions, conditions and filesystems that the profile schema spells
/// out are the ones the launcher knows, and the launcher takes every option
/// value it lists. lib/tests/test_mkprofile.py `test_schema_names` compares it
/// with the builder, so a name that only one of the two knows fails.
#[test]
fn schema_names() {
    let schema: Value = serde_json::from_str(include_str!("../profile.schema.json")).unwrap();
    let defs = &schema["$defs"];
    // the (a|b|c) groups of a pattern
    let groups = |v: &Value| -> Vec<Vec<String>> {
        v["pattern"]
            .as_str()
            .unwrap()
            .split(['(', ')'])
            .filter(|g| g.contains(|c: char| c.is_ascii_lowercase()) && !g.contains(':'))
            .map(|g| g.split('|').filter(|n| !n.is_empty()).map(str::to_string).collect())
            .collect()
    };
    let same = |what: &str, a: &[String], b: &[&str]| {
        let mut diff: Vec<&str> = a.iter().map(String::as_str).filter(|x| !b.contains(x)).collect();
        diff.extend(b.iter().filter(|x| !a.iter().any(|y| y == *x)));
        assert!(
            diff.is_empty(),
            "{}: {:?} only in one of launcher/profile.schema.json and launcher/src/context/mod.rs",
            what,
            diff
        );
    };
    let ctx = &defs["context"]["properties"];
    for (key, names) in [
        ("shared", context::SHARES),
        ("sockets", context::SOCKETS),
        ("devices", context::DEVICES),
        ("features", context::FEATURES),
    ] {
        let g = groups(&ctx[key]["items"]);
        assert_eq!(g.len(), 3, "{}: {:?}", key, g);
        same(key, &g[0], names);
        same(key, &g[1], names);
        same(key, &g[2], context::CONDITIONS);
    }
    same("condition", &groups(&defs["condition"])[0], context::CONDITIONS);
    let fs = groups(&ctx["filesystems"]["items"]);
    let special: Vec<String> = fs[0].iter().filter(|n| *n != "xdg-").cloned().collect();
    same("filesystems", &special, context::SPECIAL_FILESYSTEMS);
    let xdg: Vec<String> = fs[1].iter().map(|n| format!("xdg-{}", n)).collect();
    same("filesystems", &xdg, &[context::XDG_DIRS, &["xdg-run"]].concat());
    for (key, o) in defs["options"]["properties"].as_object().unwrap() {
        for val in o["enum"].as_array().into_iter().flatten() {
            if let Err(e) = check(EX1, &|v| v["options"][key] = val.clone()) {
                assert!(
                    !e.starts_with(&format!("invalid options.{} ", key)),
                    "{} (launcher/profile.schema.json has it, launcher/src/profile.rs does not)",
                    e
                );
            }
        }
    }
}

#[test]
fn extra_env_passthrough_names() {
    for bad in ["", "1A", "A-B", "A=B", "A B", "\u{e9}"] {
        refused(
            EX1,
            &format!("invalid options.extraEnvPassthrough entry {:?}", bad),
            &|v| v["options"]["extraEnvPassthrough"] = json!([bad]),
        );
    }
    for ok in ["_A1", "A", "a_b", "_"] {
        let p = accepted(EX1, &|v| v["options"]["extraEnvPassthrough"] = json!([ok]));
        assert_eq!(p.options.extra_env_passthrough, [ok]);
    }
}

#[test]
fn cli_names() {
    let long = "a".repeat(65);
    for bad in ["", "-x", "1x", "a/b", "a.b", "a b", long.as_str()] {
        // (the appId stays valid: the name is checked before it is compared)
        refused(EX_CLI, &format!("invalid cli.name {:?}", bad), &|v| {
            v["cli"]["name"] = json!(bad)
        });
    }
    let max = "a".repeat(64);
    for ok in ["_a-1", "A", max.as_str()] {
        let p = accepted(EX_CLI, &|v| {
            v["cli"]["name"] = json!(ok);
            v["appId"] = json!(format!("org.flatnix.cli.{}", ok));
        });
        assert_eq!(p.cli.unwrap().name, ok);
    }
    refused(EX_CLI, "appId of a cli profile must be org.flatnix.cli._a-1", &|v| {
        v["cli"]["name"] = json!("_a-1")
    });
    refused(EX_CLI, "invalid cli.project mode \"path\" / path Some(\"rel\")", &|v| {
        v["cli"]["project"]["mode"] = json!("path");
        v["cli"]["project"]["path"] = json!("rel");
    });
    refused(EX_CLI, "invalid cli.project mode \"cwd\" / path Some(\"/srv\")", &|v| {
        v["cli"]["project"]["mode"] = json!("cwd");
        v["cli"]["project"]["path"] = json!("/srv");
    });
}

#[test]
fn command_refusals() {
    refused(EX1, "command.default[0] must be a store path", &|v| {
        v["command"]["default"] = json!([])
    });
    refused(EX1, "command.default[0] must be a store path", &|v| {
        v["command"]["default"] = json!(["/usr/bin/gnome-text-editor"])
    });
    let outside = format!("{}/../../etc/shadow", H);
    refused(EX1, "command.default[0] must be a store path", &|v| {
        v["command"]["default"] = json!([outside])
    });
    refused(EX1, &format!("command: not a store path: {}", outside), &|v| {
        v["command"]["path"] = json!([outside])
    });
    for w in [
        format!("{}/../y", H),
        format!("{}/.", H),
        format!("{}/./bin/x", H),
        format!("{}/bin/..", H),
        "/bin/sh".to_string(),
    ] {
        refused(
            EX1,
            &format!("command.wrapper: not a normalised store path: {}", w),
            &|v| v["command"]["wrapper"] = json!([w]),
        );
    }
    let w = format!("{}/bin/gnome-text-editor", H);
    let p = accepted(EX1, &|v| v["command"]["wrapper"] = json!(vec![&w; WRAPPER_MAX]));
    assert_eq!(p.command.wrapper.len(), WRAPPER_MAX);
    refused(
        EX1,
        &format!("command.wrapper: more than {} entries", WRAPPER_MAX),
        &|v| v["command"]["wrapper"] = json!(vec![&w; WRAPPER_MAX + 1]),
    );
    let p = accepted(EX1, &|v| v["command"]["extraArgs"] = json!(vec!["--x"; EXTRA_ARGS_MAX]));
    assert_eq!(p.command.extra_args.len(), EXTRA_ARGS_MAX);
    refused(
        EX1,
        &format!("command.extraArgs: more than {} entries", EXTRA_ARGS_MAX),
        &|v| v["command"]["extraArgs"] = json!(vec!["--x"; EXTRA_ARGS_MAX + 1]),
    );
    refused(EX1, "command.extraArgs: \"x\" is not a --option", &|v| {
        v["command"]["extraArgs"] = json!(["x"])
    });
}

#[test]
fn store_paths_stay_in_their_root() {
    let h = &H["/nix/store/".len()..];
    for ok in [
        H.to_string(),
        format!("{}/bin/x", H),
        format!("{}/a..b/.c", H),
        format!("{}//x", H),
    ] {
        assert!(is_store_path(&ok), "{}", ok);
    }
    for bad in [
        format!("{}/../../etc/shadow", H),
        format!("{}/..", H),
        format!("{}/.", H),
        format!("{}/./x", H),
        format!("{}/x/../y", H),
        format!("/nix/store/{}\n", h),
        format!("{}/x\0", H),
        "/nix/store".to_string(),
        "/nix/store/".to_string(),
        "/nix/store/short-x".to_string(),
        "nix/store/x".to_string(),
    ] {
        assert!(!is_store_path(&bad), "{:?}", bad);
    }
}

#[test]
fn tools_and_closure_paths() {
    refused(EX1, "tools.bwrap and tools.xdgDbusProxy must be absolute paths", &|v| {
        v["tools"]["bwrap"] = json!("rel")
    });
    refused(EX1, "tools.bwrap and tools.xdgDbusProxy must be absolute paths", &|v| {
        v["tools"]["xdgDbusProxy"] = json!("/a\nb")
    });
    refused(
        EX1,
        "tools.waylandSecurityContext must be \"builtin\" or a path",
        &|v| v["tools"]["waylandSecurityContext"] = json!("rel"),
    );
    accepted(EX1, &|v| v["tools"]["waylandSecurityContext"] = json!("/x/wsc"));
    refused(EX1, "tools: \"rel\" is not absolute", &|v| {
        v["tools"]["gpgconf"] = json!("rel")
    });
    refused(EX1, "storeClosure must be an absolute path", &|v| {
        v["storeClosure"] = json!("rel")
    });
    refused(EX1, "hostClosures.index entry \"rel\" must be absolute or ~/", &|v| {
        v["hostClosures"]["index"] = json!(["rel"])
    });
    refused(EX1, "seccomp.filtersDir must be a store path", &|v| {
        v["seccomp"]["filtersDir"] = json!(format!("{}/..", H))
    });
}

#[test]
fn fhs_refusals() {
    let root = H.to_string();
    let init = format!("{}/init", H);
    let etc = format!("{}/etc", H);
    let fhs = |v: &mut Value, rootfs: Option<&str>, init: Option<&str>| {
        if let Some(r) = rootfs {
            v["fhs"]["rootfs"] = json!(r);
        }
        if let Some(i) = init {
            v["fhs"]["init"] = json!(i);
        }
    };
    accepted(EX1, &|v| {
        fhs(v, Some(&root), Some(&init));
        v["fhs"]["ldSoConf"] = json!(vec!["/lib"; FHS_LD_SO_CONF_MAX]);
        v["fhs"]["glibcEtc"] = json!(vec![&etc; FHS_GLIBC_ETC_MAX]);
    });
    let both = "fhs.rootfs and fhs.init must be given together";
    refused(EX1, both, &|v| fhs(v, Some(&root), None));
    refused(EX1, both, &|v| fhs(v, None, Some(&init)));
    refused(EX1, "fhs.ldSoConf/glibcEtc/launcherInits need fhs.rootfs", &|v| {
        v["fhs"]["ldSoConf"] = json!(["/lib"])
    });
    refused(EX1, "fhs.ldSoConf/glibcEtc/launcherInits need fhs.rootfs", &|v| {
        v["fhs"]["glibcEtc"] = json!([etc])
    });
    refused(EX1, "fhs.ldSoConf/glibcEtc: too many entries", &|v| {
        fhs(v, Some(&root), Some(&init));
        v["fhs"]["ldSoConf"] = json!(vec!["/lib"; FHS_LD_SO_CONF_MAX + 1]);
    });
    refused(EX1, "fhs.ldSoConf/glibcEtc: too many entries", &|v| {
        fhs(v, Some(&root), Some(&init));
        v["fhs"]["glibcEtc"] = json!(vec![&etc; FHS_GLIBC_ETC_MAX + 1]);
    });
    refused(EX1, "fhs.ldSoConf entry \"lib\" is not absolute", &|v| {
        fhs(v, Some(&root), Some(&init));
        v["fhs"]["ldSoConf"] = json!(["lib"]);
    });
    for bad in [format!("{}/lib", H), format!("{}/etc/x", H), "/etc".to_string()] {
        refused(
            EX1,
            &format!("fhs.glibcEtc entry {:?} is not <store path>/etc", bad),
            &|v| {
                fhs(v, Some(&root), Some(&init));
                v["fhs"]["glibcEtc"] = json!([bad]);
            },
        );
    }
    refused(EX1, &format!("fhs.rootfs {:?} is not a store path root", init), &|v| {
        fhs(v, Some(&init), Some(&init))
    });
    let up = format!("{}/..", H);
    refused(EX1, &format!("fhs.init {:?} is not a store path", up), &|v| {
        fhs(v, Some(&root), Some(&up))
    });
}

#[test]
fn fhs_launcher_inits_refusals() {
    let root = H.to_string();
    let init = format!("{}/init", H);
    let script = "/nix/store/0000000000000000000000000000000b-app-bwrap".to_string();
    let launch = "/nix/store/0000000000000000000000000000000c-launchers/bin/app".to_string();
    let set = |v: &mut Value, m: Value| {
        v["fhs"]["rootfs"] = json!(root);
        v["fhs"]["init"] = json!(init);
        v["fhs"]["launcherInits"] = m;
    };
    accepted(EX1, &|v| set(v, json!({ &script: &launch })));
    let many: serde_json::Map<String, Value> = (0..FHS_LAUNCHER_INITS_MAX)
        .map(|i| (format!("{}-{}", script, i), json!(launch)))
        .collect();
    accepted(EX1, &|v| set(v, Value::Object(many.clone())));
    let mut more = many.clone();
    more.insert(format!("{}-x", script), json!(launch));
    refused(EX1, "fhs.launcherInits: too many entries", &|v| {
        set(v, Value::Object(more.clone()))
    });
    refused(EX1, "fhs.ldSoConf/glibcEtc/launcherInits need fhs.rootfs", &|v| {
        v["fhs"]["launcherInits"] = json!({ &script: &launch })
    });
    for (k, val) in [
        ("/usr/bin/app".to_string(), launch.clone()),
        (script.clone(), "/usr/bin/app".to_string()),
        (format!("{}/..", script), launch.clone()),
        (format!("{}/", script), launch.clone()),
    ] {
        refused(
            EX1,
            &format!("fhs.launcherInits entry {:?}: {:?} is not a store path pair", k, val),
            &|v| set(v, json!({ &k: &val })),
        );
    }
    let own = format!("{}/bin/x", script);
    refused(
        EX1,
        &format!("fhs.launcherInits entry {:?} links into its own store path", own),
        &|v| set(v, json!({ &own: format!("{}/bin/y", script) })),
    );
}

#[test]
fn flatpak_info_refusals() {
    for bad in [
        "runtime/a//b",
        "runtime/a/b",
        "app/a/b/c",
        "runtime/a/b/c/d",
        "runtime/a/b/",
    ] {
        refused(EX1, &format!("invalid flatpakInfo.runtime {:?}", bad), &|v| {
            v["flatpakInfo"]["runtime"] = json!(bad)
        });
    }
    for bad in ["../x", "x86-64", ""] {
        refused(EX1, &format!("invalid flatpakInfo.arch {:?}", bad), &|v| {
            v["flatpakInfo"]["arch"] = json!(bad)
        });
    }
    for bad in ["1.2", "1.a.3", "1.2.3.4", "1..3", "-1.2.3", ""] {
        refused(EX1, &format!("invalid flatpakInfo.flatpakVersion {:?}", bad), &|v| {
            v["flatpakInfo"]["flatpakVersion"] = json!(bad)
        });
    }
}

#[test]
fn option_values() {
    for bad in ["bogus", "root", "", "All"] {
        refused(EX1, &format!("invalid options.spawn {:?}", bad), &|v| {
            v["options"]["spawn"] = json!(bad)
        });
    }
    for ok in ["none", "sandbox", "all"] {
        accepted(EX1, &|v| v["options"]["spawn"] = json!(ok));
    }
    refused(EX1, "invalid options.waylandSecurityContext \"on\"", &|v| {
        v["options"]["waylandSecurityContext"] = json!("on")
    });
    refused(EX1, "invalid options.landlock \"yes\"", &|v| {
        v["options"]["landlock"] = json!("yes")
    });
    refused(EX1, "invalid options.x11 \"allow\"", &|v| {
        v["options"]["x11"] = json!("allow")
    });
}

#[test]
fn extra_binds() {
    let bind = |src: &str, dest: Option<&str>, mode: &str| {
        let mut b = json!({"src": src, "mode": mode});
        if let Some(d) = dest {
            b["dest"] = json!(d);
        }
        json!([b])
    };
    for (src, dest) in [("/a\n", None), ("rel", None), ("/a", Some("rel")), ("/a", Some("/b\0"))] {
        refused(EX1, &format!("invalid extraBinds entry {:?}", src), &|v| {
            v["permissions"]["extraBinds"] = bind(src, dest, "ro")
        });
    }
    refused(EX1, "invalid extraBinds mode \"rwx\"", &|v| {
        v["permissions"]["extraBinds"] = bind("/a", None, "rwx")
    });
    for (src, dest, mode) in [
        ("/a", None, "ro"),
        ("~/a", Some("~/b"), "rw"),
        ("$XDG_RUNTIME_DIR/x", None, "ro"),
        ("/dev/x", None, "dev"),
    ] {
        accepted(EX1, &|v| v["permissions"]["extraBinds"] = bind(src, dest, mode));
    }
}

#[test]
fn policies_and_match() {
    for bad in ["a.b", ""] {
        refused(EX1, &format!("invalid policy subsystem {:?}", bad), &|v| {
            v["permissions"]["policies"] = json!({bad: {"k": ["v"]}})
        });
    }
    accepted(EX1, &|v| v["permissions"]["policies"] = json!({"Usb": {"k": ["v"]}}));
    // the cli source and method go with a cli object only, and together
    let msg = "match.source/method \"cli\" go with a `cli` object, and only with it";
    refused(EX1, msg, &|v| v["match"]["source"] = json!("cli"));
    refused(EX1, msg, &|v| v["match"]["method"] = json!("cli"));
    refused(EX_CLI, msg, &|v| v["match"]["method"] = json!("override"));
    refused(EX_CLI, msg, &|v| v["match"]["source"] = json!("flathub"));
    refused(EX1, "invalid match.source \"bogus\"", &|v| {
        v["match"]["source"] = json!("bogus")
    });
    refused(EX1, "invalid match.method \"bogus\"", &|v| {
        v["match"]["method"] = json!("bogus")
    });
    refused(EX1, "match.package.outputs.out is not a store path: /usr", &|v| {
        v["match"]["package"]["outputs"]["out"] = json!("/usr")
    });
}

#[test]
fn refused_filesystem_spellings() {
    // the profile check, with the message
    refused(
        EX1,
        "refused filesystem \"xdg-run/./.flatpak\" (see \"Permission merge (mkprofile)\" in docs/architecture.md)",
        &|v| v["permissions"]["context"]["filesystems"] = json!(["xdg-run/./.flatpak"]),
    );
    for t in [
        "xdg-run/.flatpak",
        "xdg-run/./.flatpak",
        "xdg-run/.flat\\pak",
        "xdg-run/.flatpak/1:ro",
        "xdg-run//.dbus-proxy/x",
        "xdg-run/.dbus-proxy/./x:create",
        "!xdg-run/flatpak-info",
        "xdg-run/flatpak-info",
        "xdg-run/.flatnix",
        "xdg-run/.flatnix/instances:ro",
        "xdg-run/./.flatnix/",
        "xdg-run/.flatpak-helper",
        "xdg-run/.flatpak-helper/monitor:ro",
        "xdg-run/.flatpak-hel\\per/pkcs11-flatpak-1",
        "/run",
        "/run/",
        "/run/user",
        "/run/user/1000",
        "/run/user/1000/:ro",
        "/run//user/./1000",
        "/var/run/user/1000",
        "/run/user/1000/.flatnix",
        "/run/user/1000/.flatnix/instances",
        "/run/user/1000/.flatpak/1",
        "/run/user/1000/./.flatpak-helper:ro",
        "/var/run/user/1000/.dbus-proxy",
        "/run/user/1000/.dbus\\-proxy",
        "!/run/user/1000/.flatpak",
    ] {
        assert!(filesystem_is_refused(t), "{:?}", t);
    }
    for t in [
        "xdg-run/gvfs",
        "xdg-run/gvfsd:ro",
        "xdg-run/.flatpakx",
        "xdg-run/x/.flatpak",
        "/run/host",
        "/run/media/u",
        "/run/user/1000/gvfs",
        "/run/user/x/.flatpak",
        "/run/user/1000/x/.flatpak",
        "/var/runx/user/1000",
        "/srv/run/user/1000",
        "host",
        "home",
        "~/.flatpak",
    ] {
        assert!(!filesystem_is_refused(t), "{:?}", t);
    }
}

/// The refusal judges a token as Flatpak parses it: one that parses gets
/// the same answer in its normal form (what mkprofile writes).
#[test]
fn refusal_is_stable_under_normalisation() {
    let tokens = [
        "xdg-run/./.flatpak",
        "xdg-run/.flat\\pak",
        "xdg-run//.dbus-proxy/x",
        "xdg-run/gvfs/./x:ro",
        "xdg-run/.flatnix/:create",
        "/run/./user//1000/",
        "/var/run/user/1000/.flatpak-helper",
        "/run/user/1000/gvfs",
        "~/x\\:y:ro",
        "home/.flatpak",
        "/tmp/./a",
        "!/run/user/1000/.flatnix",
        "!xdg-run/./flatpak-info",
    ];
    for t in tokens {
        let (body, negated) = context::parse_negated(t);
        let (fs, mode) = context::parse_filesystem(body, negated).unwrap();
        let normal = context::unparse_filesystem_flags(&fs, mode);
        assert_eq!(
            filesystem_is_refused(t),
            filesystem_is_refused(&normal),
            "{:?} -> {:?}",
            t,
            normal
        );
    }
}

/// An app ID that only the package chose may not cover, or lie below, a
/// desktop shell's or compositor's bus name (lib/data/escape-bus-names.json):
/// the proxy lets the app own and talk to `<appId>.*`, and a shell serves
/// all its names on one connection. A Flathub match or an explicit `appId`
/// is not checked.
#[test]
fn own_ids_stay_clear_of_escape_bus_names() {
    let own = |id: &'static str, source: &'static str, method: &'static str| {
        move |v: &mut Value| {
            v["appId"] = json!(id);
            v["match"]["source"] = json!(source);
            v["match"]["method"] = json!(method);
        }
    };
    for (id, name) in [
        ("org.gnome.Shell", "org.gnome.Shell"),
        ("org.gnome.Shell.Foo", "org.gnome.Shell"),
        ("org.gnome.Shell.Extensions", "org.gnome.Shell"),
        ("org.gnome.Mutter", "org.gnome.Mutter.RemoteDesktop"),
        ("org.kde.KWin", "org.kde.KWin"),
        ("org.kde.kwin.dialoghelper", "org.kde.kwin"),
        ("org.kde.plasmashell", "org.kde.plasmashell"),
    ] {
        for method in ["own-id", "synthesized"] {
            let e = check(EX1, &own(id, "strict", method)).expect_err(id);
            assert!(
                e.contains(&format!("covers or lies below the host-escape bus name {}", name)),
                "{}: {}",
                id,
                e
            );
        }
        // the user's choice, and a Flathub match, are not checked
        accepted(EX1, &own(id, "strict", "override"));
        accepted(EX1, &own(id, "flathub", "metainfo"));
    }
    // a portal name lies in the reserved org.freedesktop namespace
    for id in ["org.freedesktop.portal.Desktop", "org.freedesktop.portal"] {
        let e = check(EX1, &own(id, "strict", "own-id")).expect_err(id);
        assert!(
            e.contains("reserved bus-name namespace org.freedesktop.*"),
            "{}: {}",
            id,
            e
        );
    }
    // neighbours that share only part of a component
    for id in ["org.gnome.Shellfish", "org.kde.KWinTool", "org.gnome.MutterApp"] {
        accepted(EX1, &own(id, "strict", "own-id"));
    }
}

/// No layer may own a portal's, a portal backend's or the accessibility
/// bus launcher's name: the owner answers the launcher's document-portal
/// and accessibility-bus queries and the portal's backend calls.
#[test]
fn own_grants_of_portal_and_a11y_names_are_refused() {
    for name in [
        "org.freedesktop.portal.Documents",
        "org.freedesktop.portal.Desktop",
        "org.freedesktop.portal.*",
        "org.freedesktop.portal.Documents.*",
        "org.freedesktop.impl.portal.desktop.gtk",
        "org.freedesktop.impl.portal.*",
        "org.freedesktop.impl.*",
        "org.freedesktop.*",
        "org.a11y.Bus",
        "org.a11y.*",
    ] {
        let e = check(EX1, &|v| v["permissions"]["sessionBus"][name] = json!("own")).expect_err(name);
        assert!(e.contains("may not own"), "{}: {}", name, e);
        assert!(refused_own_name(name).is_some(), "{}", name);
        // talk is the proxy's and the portal options' business
        accepted(EX1, &|v| v["permissions"]["sessionBus"][name] = json!("talk"));
    }
    for name in [
        "org.freedesktop.portalx",
        "org.freedesktop.FileManager1",
        "org.a11y.BusX",
        "org.gnome.TextEditor.Foo",
    ] {
        assert!(refused_own_name(name).is_none(), "{}", name);
        accepted(EX1, &|v| v["permissions"]["sessionBus"][name] = json!("own"));
    }
}

/// Escape names cover their instance names: KDBusService's `<name>-<pid>`
/// (KDBusService::Multiple; Konsole's default) and Terminator's
/// `<name><32 hex digits>`.
#[test]
fn escape_names_cover_kdbusservice_instances() {
    for (id, name) in [
        ("org.kde.konsole-1234", "org.kde.konsole"),
        ("org.kde.konsole-1", "org.kde.konsole"),
        ("org.kde.konsole", "org.kde.konsole"),
        ("org.gnome.Nautilus", "org.gnome.Nautilus"),
        ("org.xfce.FileManager", "org.xfce.FileManager"),
        ("org.gnome.Terminal", "org.gnome.Terminal"),
        // Terminator's per-display name: the MD5 hex digest of the display
        ("net.tenshu.Terminator2", "net.tenshu.Terminator2"),
        (
            "net.tenshu.Terminator20123456789abcdef0123456789abcdef",
            "net.tenshu.Terminator2",
        ),
        ("io.elementary.terminal", "io.elementary.terminal"),
        // apps that embed Konsole's KPart
        ("org.kde.dolphin-77", "org.kde.dolphin"),
        ("org.kde.kate-77", "org.kde.kate"),
    ] {
        assert_eq!(escape_bus_name(id), Some(name), "{}", id);
    }
    for id in [
        "org.kde.konsolex",
        "org.kde.konsole-x",
        "org.kde.konsole-",
        "org.gnome.NautilusX",
        "net.tenshu.Terminator20123456789abcdef0123456789abcde",
        "net.tenshu.Terminator20123456789ABCDEF0123456789ABCDEF",
        "net.tenshu.Terminator20123456789abcdef0123456789abcdef0",
        "org.kde.katepart",
    ] {
        assert_eq!(escape_bus_name(id), None, "{}", id);
    }
}
