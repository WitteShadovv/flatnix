// SPDX-License-Identifier: GPL-3.0-or-later
//
// The launcher's port of Flatpak's context parser against the shared
// parser vectors (tests/fixtures/flatpak-vectors.json): Flatpak 1.18.6's
// own filesystem and USB tables, and flatnix's finish-args table, which the
// Python builder's tests (lib/tests/test_builder_negatives.py) and the
// context-parity flake check read too. Also flatnix-profile-tool's
// parse-finish-args command line.

use std::process::Command;

use flatnix::context::{parse_filesystem, parse_finish_args, parse_usb_query, FsMode};
use serde_json::Value;

const TOOL: &str = env!("CARGO_BIN_EXE_flatnix-profile-tool");

fn vectors() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../tests/fixtures/flatpak-vectors.json");
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {}", path, e));
    serde_json::from_str(&text).unwrap()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

fn mode(name: &str) -> FsMode {
    match name {
        "none" => FsMode::None,
        "read-only" => FsMode::ReadOnly,
        "read-write" => FsMode::ReadWrite,
        "create" => FsMode::Create,
        other => panic!("mode {}", other),
    }
}

#[test]
fn flatpak_filesystem_tables() {
    let v = vectors();
    for row in v["flatpak"]["filesystems"].as_array().unwrap() {
        let input = row[0].as_str().unwrap();
        let (raw, negated) = match input.strip_prefix('!') {
            Some(r) => (r, true),
            None => (input, false),
        };
        let want = row[2].as_str().unwrap_or(raw);
        let got = parse_filesystem(raw, negated).unwrap_or_else(|e| panic!("{:?}: {}", input, e.msg));
        assert_eq!(got, (want.to_string(), mode(row[1].as_str().unwrap())), "{:?}", input);
    }
    for row in v["flatpak"]["notFilesystems"].as_array().unwrap() {
        let input = row[0].as_str().unwrap();
        let (raw, negated) = match input.strip_prefix('!') {
            Some(r) => (r, true),
            None => (input, false),
        };
        assert!(parse_filesystem(raw, negated).is_err(), "{:?} accepted", input);
    }
}

#[test]
fn flatpak_usb_tables() {
    let v = vectors();
    for row in v["flatpak"]["usbQueries"].as_array().unwrap() {
        let q = row[0].as_str().unwrap();
        if row[1].as_bool().unwrap() {
            let want = row[2].as_str().unwrap_or(q);
            assert_eq!(parse_usb_query(q).as_deref(), Ok(want), "{:?}", q);
        } else {
            assert!(parse_usb_query(q).is_err(), "{:?} accepted", q);
        }
    }
    // a rule alone is a query; a `dev` rule needs a vendor rule next to it
    for row in v["flatpak"]["usbRules"].as_array().unwrap() {
        let rule = row[0].as_str().unwrap();
        let printed = row[2].as_str().unwrap_or(rule);
        let (q, want) = if rule.starts_with("dev") {
            (format!("vnd:0000+{}", rule), format!("vnd:0000+{}", printed))
        } else {
            (rule.to_string(), printed.to_string())
        };
        if row[1].as_bool().unwrap() {
            assert_eq!(parse_usb_query(&q), Ok(want), "{:?}", rule);
        } else {
            assert!(parse_usb_query(&q).is_err(), "{:?} accepted", rule);
        }
    }
}

#[test]
fn flatpak_invalid_path_and_bus_policy_args() {
    let v = vectors();
    for a in strs(&v["flatpak"]["invalidPathArgs"]) {
        let e = parse_finish_args(&[a.as_str()]).expect_err(&a);
        assert!(e.msg.contains("Non-graphical character"), "{:?}: {}", a, e.msg);
    }
    let c = parse_finish_args(&strs(&v["flatpak"]["busPolicyArgs"])).unwrap();
    let p = serde_json::to_value(c.to_profile()).unwrap();
    assert_eq!(
        p["sessionBus"],
        serde_json::json!({"org.example.Own": "own", "org.example.Talk": "talk"})
    );
    assert_eq!(
        p["systemBus"],
        serde_json::json!({"org.example.SystemOwn": "own", "org.example.SystemTalk": "talk"})
    );
}

/// A permission list without Flatpak's backwards-compatible bare name in
/// front of its `if:<name>:` entries (`flatpak_permissions_to_strv`, which
/// the launcher writes and the builder leaves out; they mean the same).
fn without_compat_names(v: &Value) -> Value {
    let Some(a) = v.as_array() else {
        return v.clone();
    };
    let names: Vec<&str> = a.iter().filter_map(|s| s.as_str()).collect();
    Value::Array(
        a.iter()
            .filter(|s| {
                let s = s.as_str().unwrap_or("");
                !names.iter().any(|n| n.starts_with(&format!("if:{}:", s)))
            })
            .cloned()
            .collect(),
    )
}

/// The "flatnix" column: what both of flatnix's ports of the parser do.
#[test]
fn flatnix_finish_args_table() {
    let v = vectors();
    for row in v["flatnix"]["finishArgs"].as_array().unwrap() {
        let args = strs(&row["args"]);
        let res = parse_finish_args(&args);
        match row["flatnix"].as_str().unwrap() {
            "ok" => {
                let c = res.unwrap_or_else(|e| panic!("{:?}: {}", args, e));
                let p = serde_json::to_value(c.to_profile()).unwrap();
                for (k, want) in row["expect"].as_object().into_iter().flatten() {
                    let got = if p["context"].get(k).is_some() {
                        &p["context"][k]
                    } else {
                        &p[k]
                    };
                    assert_eq!(&without_compat_names(got), want, "{:?}: {}", args, k);
                }
            }
            _ => assert!(res.is_err(), "{:?} accepted", args),
        }
    }
}

/// flatnix-profile-tool parse-finish-args: exit 0 and the profile
/// permissions as JSON, or exit 2 and the refused argument.
#[test]
fn profile_tool_parse_finish_args() {
    let v = vectors();
    for row in v["flatnix"]["finishArgs"].as_array().unwrap() {
        let args = strs(&row["args"]);
        let out = Command::new(TOOL)
            .arg("parse-finish-args")
            .arg("--")
            .args(&args)
            .output()
            .unwrap();
        match row["flatnix"].as_str().unwrap() {
            "ok" => {
                assert_eq!(out.status.code(), Some(0), "{:?}", args);
                let p: Value = serde_json::from_slice(&out.stdout).unwrap();
                assert!(p["context"].is_object(), "{:?}", args);
            }
            _ => {
                assert_eq!(out.status.code(), Some(2), "{:?}", args);
                let err = String::from_utf8_lossy(&out.stderr);
                assert!(err.contains("invalid finish-arg"), "{:?}: {}", args, err);
            }
        }
    }
}
