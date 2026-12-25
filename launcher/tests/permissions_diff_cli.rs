// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix-permissions-diff's command line (docs/updates.md 2): the build-time
// manifest, the comparison of two generations and the activation mode.

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_flatnix-permissions-diff");

struct Tmp(PathBuf);
impl Tmp {
    fn new(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("flatnix-permdiff-cli-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn profile(dir: &Path, app: &str, pkg: &str, shared: &[&str]) {
    profile_with(dir, app, pkg, shared, serde_json::json!({}));
}

fn profile_with(dir: &Path, app: &str, pkg: &str, shared: &[&str], options: serde_json::Value) {
    std::fs::create_dir_all(dir.join("share/flatnix")).unwrap();
    let p = serde_json::json!({
        "appId": app,
        "match": {"source": "flathub", "method": "metainfo", "layers": [], "package": {"name": pkg}},
        "permissions": {"context": {"shared": shared}},
        "options": options
    });
    std::fs::write(dir.join(format!("share/flatnix/{}.profile.json", app)), p.to_string()).unwrap();
}

/// A NixOS-like generation with the manifest of the wrapper `wrapper`.
fn generation(t: &Path, name: &str, wrapper: &Path) -> PathBuf {
    let roots = t.join(format!("{}.roots", name));
    std::fs::write(&roots, format!("{}\n", wrapper.display())).unwrap();
    let db = t.join("db.json");
    std::fs::write(&db, r#"{"org.a.A": {"context": {"shared": ["ipc"]}}}"#).unwrap();
    let gen = t.join(name);
    std::fs::create_dir_all(gen.join("etc/flatnix")).unwrap();
    let st = Command::new(BIN)
        .arg("--write-manifest")
        .arg(gen.join("etc/flatnix/permissions.json"))
        .arg("--roots")
        .arg(&roots)
        .arg("--db")
        .arg(&db)
        .args(["--arch", "x86_64", "--db-generated", "2026-12-14T07:41:51Z"])
        .status()
        .unwrap();
    assert!(st.success());
    gen
}

#[test]
fn compares_generations() {
    let t = Tmp::new("gen");
    let (w1, w2) = (t.0.join("w1"), t.0.join("w2"));
    profile(&w1, "org.a.A", "a-1", &["ipc"]);
    profile(&w2, "org.a.A", "a-2", &["ipc", "network"]);
    let (g1, g2) = (generation(&t.0, "g1", &w1), generation(&t.0, "g2", &w2));

    let m: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(g1.join("etc/flatnix/permissions.json")).unwrap()).unwrap();
    assert_eq!(m["dbGenerated"], "2026-12-14T07:41:51Z");
    assert_eq!(m["apps"]["org.a.A"]["flathub"]["context"]["shared"][0], "ipc");

    let o = Command::new(BIN).arg(&g1).arg(&g2).output().unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{}", s);
    assert!(s.contains("org.a.A (a-1 -> a-2): WIDENED"), "{}", s);
    assert!(s.contains("+ shared=network"), "{}", s);

    let o = Command::new(BIN)
        .args(["--exit-code"])
        .arg(&g1)
        .arg(&g2)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    let o = Command::new(BIN)
        .args(["--exit-code"])
        .arg(&g2)
        .arg(&g1)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "narrowing only");

    let o = Command::new(BIN).arg("--json").arg(&g1).arg(&g2).output().unwrap();
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j[0]["status"], "widened");

    let o = Command::new(BIN).arg(&g1).arg(&g1).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).contains("no sandbox permission changes"));
}

#[test]
fn exit_code_sees_a_relaxed_option() {
    let t = Tmp::new("opt");
    let (w1, w2) = (t.0.join("w1"), t.0.join("w2"));
    let shared = ["network"];
    profile_with(&w1, "org.a.A", "a-1", &shared, serde_json::json!({"network": "no-lan"}));
    profile(&w2, "org.a.A", "a-1", &shared);
    let (g1, g2) = (generation(&t.0, "g1", &w1), generation(&t.0, "g2", &w2));
    for (old, new, code, label) in [(&g1, &g2, 1, "WIDENED"), (&g2, &g1, 0, "narrowed")] {
        let o = Command::new(BIN).arg("--exit-code").arg(old).arg(new).output().unwrap();
        let s = String::from_utf8_lossy(&o.stdout);
        assert!(s.contains(label), "{}", s);
        assert_eq!(o.status.code(), Some(code), "{}", s);
    }
}

#[test]
fn activation_is_quiet_and_never_fails() {
    let t = Tmp::new("act");
    let w = t.0.join("w");
    profile(&w, "org.a.A", "a-1", &["ipc"]);
    let g = generation(&t.0, "g", &w);
    let empty = t.0.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    // first switch to a generation with a manifest: nothing to compare
    let o = Command::new(BIN)
        .arg("--activation")
        .arg(&empty)
        .arg(&g)
        .output()
        .unwrap();
    assert!(o.status.success());
    assert!(o.stdout.is_empty() && o.stderr.is_empty());
    // the same generation again: nothing changed
    let o = Command::new(BIN).arg("--activation").arg(&g).arg(&g).output().unwrap();
    assert!(o.status.success() && o.stdout.is_empty());
    // a missing old system (first boot) is not an error either
    let o = Command::new(BIN)
        .arg("--activation")
        .arg(t.0.join("missing"))
        .arg(&g)
        .output()
        .unwrap();
    assert!(o.status.success());
    // outside activation a generation without a manifest is an error
    let o = Command::new(BIN).arg(&empty).arg(&g).output().unwrap();
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn a_sandbox_that_disappears_fails_exit_code() {
    let t = Tmp::new("unsandboxed");
    let w = t.0.join("w");
    profile(&w, "org.a.A", "a-1", &["ipc"]);
    let g1 = generation(&t.0, "g1", &w);
    // the next generation still installs `a`, but without a sandbox (excluded,
    // or a build-time passthrough whose output is the original package)
    let plain = t.0.join("plain");
    std::fs::create_dir_all(plain.join("bin")).unwrap();
    let installed = t.0.join("installed");
    std::fs::write(&installed, format!("a\t{}\n", plain.display())).unwrap();
    let roots = t.0.join("g2.roots");
    std::fs::write(&roots, "").unwrap();
    let g2 = t.0.join("g2");
    std::fs::create_dir_all(g2.join("etc/flatnix")).unwrap();
    let st = Command::new(BIN)
        .arg("--write-manifest")
        .arg(g2.join("etc/flatnix/permissions.json"))
        .arg("--roots")
        .arg(&roots)
        .arg("--installed")
        .arg(&installed)
        .status()
        .unwrap();
    assert!(st.success());

    let o = Command::new(BIN).arg("--exit-code").arg(&g1).arg(&g2).output().unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(1), "{}", s);
    assert!(s.contains("org.a.A (a-1): SANDBOX REMOVED"), "{}", s);
    let o = Command::new(BIN).arg("--json").arg(&g1).arg(&g2).output().unwrap();
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(j[0]["status"], "unsandboxed");

    // uninstalled instead: removed, not a widening
    std::fs::write(&installed, "").unwrap();
    let st = Command::new(BIN)
        .arg("--write-manifest")
        .arg(g2.join("etc/flatnix/permissions.json"))
        .arg("--roots")
        .arg(&roots)
        .arg("--installed")
        .arg(&installed)
        .status()
        .unwrap();
    assert!(st.success());
    let o = Command::new(BIN).arg("--exit-code").arg(&g1).arg(&g2).output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&o.stdout).contains("org.a.A (a-1): removed"));
}
