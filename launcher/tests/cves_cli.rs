// SPDX-License-Identifier: GPL-3.0-or-later
//
// `flatnix cves` (docs/cves.md) as a command: off without vulnix in the
// configuration; with it, one vulnix run per package over the app's own
// outputs (not the wrapper's), with `--json --closure`, the mirror and
// `nix-command` turned on through NIX_CONFIG, and the findings grouped per
// app next to its broad grants. vulnix is a fake script here that records
// its arguments and prints canned JSON; the real vulnix with a fixture feed
// runs in the `cves-command` flake check. Everything is in a test
// directory with a fake store and a throwaway HOME; no app is started.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_flatnix");

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A test directory outside /tmp: a sandbox never sees a host path below
/// /tmp, so a home directory there would hide what the apps can write.
fn tmp(name: &str) -> Dir {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("flatnix-cves-cli-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Dir(std::fs::canonicalize(&d).unwrap())
}

fn write(p: &Path, text: &str, mode: u32) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A profile of `id` in the fake store whose package is `pkg` and whose
/// filesystems are `fs`.
fn profile(store: &Path, n: u32, id: &str, pkg: &str, fs: &[&str]) -> PathBuf {
    let mut v: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../docs/examples/org.gnome.TextEditor.profile.json"
        ))
        .unwrap(),
    )
    .unwrap();
    v["appId"] = serde_json::json!(id);
    v["match"]["package"]["name"] = serde_json::json!(format!("{}-1.0", pkg));
    v["match"]["package"]["outputs"] = serde_json::json!({
        "out": format!("/nix/store/{:032}-{}-1.0", n, pkg),
        "lib": format!("/nix/store/{:032}-{}-1.0-lib", n, pkg),
    });
    v["permissions"]["context"]["filesystems"] = serde_json::json!(fs);
    let p = store.join(format!(
        "{:032}-{}-wrapped/share/flatnix/{}.profile.json",
        n + 100,
        pkg,
        id
    ));
    write(&p, &v.to_string(), 0o444);
    p
}

/// The fake store with three apps (two of one package) and its index;
/// returns the configuration's path. With `grants`, two of the apps can
/// write the home directory.
fn setup(d: &Path, vulnix: Option<&Path>, grants: bool) -> String {
    let store = d.join("store");
    let g = |fs: &'static [&'static str]| if grants { fs } else { &[] };
    let a = profile(&store, 1, "org.example.Vuln", "vuln", g(&["home", "xdg-download"]));
    let b = profile(&store, 1, "org.example.VulnHelper", "vuln", &[]);
    let c = profile(&store, 2, "org.example.Clean", "clean", g(&["xdg-config"]));
    let idx = store.join("00000000000000000000000000000009-index/apps.json");
    write(
        &idx,
        &serde_json::json!({
            "schemaVersion": 1,
            "apps": {
                "org.example.Vuln": a,
                "org.example.VulnHelper": b,
                "org.example.Clean": c,
            }
        })
        .to_string(),
        0o444,
    );
    let mut cfg = serde_json::json!({
        "schemaVersion": 1,
        "indexes": [idx],
        "storeDir": store,
        "reportDirs": [],
    });
    if let Some(v) = vulnix {
        cfg["vulnix"] = serde_json::json!(v);
    }
    let p = d.join("config.json");
    std::fs::write(&p, cfg.to_string()).unwrap();
    p.to_str().unwrap().to_string()
}

/// A fake vulnix: appends its arguments and NIX_CONFIG to `calls`, prints
/// a finding for the `vuln` package and nothing for the others (exit 2
/// and 0, as vulnix).
fn fake_vulnix(d: &Path) -> PathBuf {
    let v = d.join("bin/vulnix");
    write(
        &v,
        &format!(
            r#"#!/bin/sh
# shell builtins only: PATH is empty
args="$*"
nc=""
IFS='
'
set -f
for l in $NIX_CONFIG; do nc="$nc$l;"; done
printf '%s | %s\n' "$args" "$nc" >> {calls}
case "$args" in
  *-vuln-1.0*)
    printf '%s\n' '[{{"name": "libfoo-1.2.3", "pname": "libfoo", "version": "1.2.3", "derivation": "/nix/store/x-libfoo-1.2.3.drv",' \
      '"affected_by": ["CVE-2099-0001"], "whitelisted": [], "cvssv3_basescore": {{"CVE-2099-0001": 9.8}}, "description": {{}}}}]'
    exit 2;;
  *) echo '[]';;
esac
"#,
            calls = d.join("calls").display()
        ),
        0o555,
    );
    v
}

/// `flatnix cves` with a throwaway HOME and runtime directory `rt`.
fn run(d: &Path, rt: Option<&Path>, cfg: &str, args: &[&str]) -> (i32, String, String) {
    std::fs::create_dir_all(d.join("home")).unwrap();
    let mut c = Command::new(BIN);
    c.arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .arg("cves")
        .args(args)
        .env_clear()
        .env("HOME", d.join("home"))
        .env("PATH", "/nonexistent")
        .env("NIX_CONFIG", "warn-dirty = false");
    if let Some(rt) = rt {
        std::fs::create_dir_all(rt).unwrap();
        c.env("XDG_RUNTIME_DIR", rt);
    }
    let o = c.output().unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// The recorded vulnix calls, sorted, with the `--cache-dir` value
/// replaced by `<cache>`; and the cache directories.
fn calls(d: &Path) -> (Vec<String>, Vec<String>) {
    let text = std::fs::read_to_string(d.join("calls")).unwrap_or_default();
    let mut caches = Vec::new();
    let mut got: Vec<String> = text
        .lines()
        .map(|l| {
            let w: Vec<&str> = l.split(' ').collect();
            let i = w.iter().position(|x| *x == "--cache-dir").expect("--cache-dir") + 1;
            caches.push(w[i].to_string());
            let mut w = w.clone();
            w[i] = "<cache>";
            w.join(" ")
        })
        .collect();
    got.sort();
    caches.dedup();
    (got, caches)
}

fn want_calls() -> Vec<String> {
    // one run per package (the two apps of `vuln` share one), over the
    // package's own outputs
    let line = |n: u32, pkg: &str| {
        format!(
            "--json --closure --cache-dir <cache> --mirror http://127.0.0.1:9/ -- {o} {o}-lib | \
             warn-dirty = false;extra-experimental-features = nix-command;",
            o = format!("/nix/store/{:032}-{}-1.0", n, pkg)
        )
    };
    let mut want = vec![line(1, "vuln"), line(2, "clean")];
    want.sort();
    want
}

#[test]
fn off_without_vulnix() {
    let t = tmp("off");
    let cfg = setup(&t.0, None, true);
    let (code, out, err) = run(&t.0, Some(&t.0.join("rt")), &cfg, &[]);
    assert_eq!(code, 125, "{}{}", out, err);
    assert!(err.contains("security.flatnix.cves.enable = true"), "{}", err);
    assert!(out.is_empty());
}

#[test]
fn scans_each_package_once_and_groups_per_app() {
    let t = tmp("scan");
    let d = &t.0;
    let v = fake_vulnix(d);
    let cfg = setup(d, Some(&v), true);
    let rt = d.join("rt");
    let (code, out, err) = run(d, Some(&rt), &cfg, &["--mirror", "http://127.0.0.1:9/"]);
    assert_eq!(code, 2, "stdout: {}\nstderr: {}", out, err);
    let (got, caches) = calls(d);
    assert_eq!(got, want_calls());
    assert!(out.contains(
        "org.example.Vuln  vuln-1.0\n    grants: filesystem=home\n    1 known CVE in 1 package:\n      \
         libfoo-1.2.3  CVE-2099-0001 (9.8)\n    NOTE: known CVEs and broad grants\n"
    ));
    assert!(out.contains("org.example.VulnHelper  vuln-1.0\n    grants: no broad grants\n    1 known CVE"));
    assert!(out.contains("org.example.Clean  clean-1.0\n    grants: filesystem=xdg-config\n    no known CVEs\n"));
    assert!(out.contains("3 apps scanned: 2 with known CVEs (1 of them with broad grants), 0 failed"));
    // the home app can write ~/.cache (xdg-config cannot): a new cache in
    // the runtime directory,
    // removed afterwards, and a note that says why
    assert_eq!(caches.len(), 1, "{:?}", caches);
    let prefix = format!("{}/flatnix-cves-", rt.display());
    assert!(caches[0].starts_with(&prefix), "{:?}", caches);
    assert!(!Path::new(&caches[0]).exists());
    assert!(
        err.contains(&format!(
            "warning: org.example.Vuln can write {}/home/.cache/flatnix/vulnix",
            d.display()
        )),
        "{}",
        err
    );
}

#[test]
fn the_persistent_cache_when_no_app_can_write_it() {
    let t = tmp("persistent");
    let d = &t.0;
    let v = fake_vulnix(d);
    let cfg = setup(d, Some(&v), false);
    let (code, out, err) = run(d, Some(&d.join("rt")), &cfg, &["--mirror", "http://127.0.0.1:9/"]);
    assert_eq!(code, 2, "stdout: {}\nstderr: {}", out, err);
    let (got, caches) = calls(d);
    assert_eq!(got, want_calls());
    let cache = d.join("home/.cache/flatnix/vulnix");
    assert_eq!(caches, vec![cache.display().to_string()]);
    let mode = std::fs::metadata(&cache).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    assert!(!err.contains("can write"), "{}", err);
}

#[test]
fn refuses_when_apps_can_write_every_cache() {
    let t = tmp("refused");
    let d = &t.0;
    let v = fake_vulnix(d);
    let cfg = setup(d, Some(&v), true);
    // without a runtime directory there is no place for a new cache, and
    // what an app sees cannot be told: each counts as one that can write
    let (code, out, err) = run(d, None, &cfg, &[]);
    assert_eq!(code, 1, "stdout: {}\nstderr: {}", out, err);
    assert!(
        err.contains(
            "every place for vulnix's cache is writable by an app \
             (org.example.Clean, org.example.Vuln, org.example.VulnHelper)"
        ),
        "{}",
        err
    );
    assert!(!d.join("calls").exists());
    assert!(out.is_empty());
}

#[test]
fn one_app() {
    let t = tmp("one");
    let d = &t.0;
    let v = fake_vulnix(d);
    let cfg = setup(d, Some(&v), false);
    let (code, out, err) = run(d, Some(&d.join("rt")), &cfg, &["--json", "org.example.Clean"]);
    assert_eq!(code, 0, "stdout: {}\nstderr: {}", out, err);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(j["apps"].as_array().unwrap().len(), 1);
    assert_eq!(j["apps"][0]["appId"], "org.example.Clean");
    assert_eq!(j["apps"][0]["findings"], serde_json::json!([]));
    let (code, _, err) = run(d, Some(&d.join("rt")), &cfg, &["org.example.Missing"]);
    assert_eq!(code, 1, "{}", err);
    assert!(err.contains("no flatnix app org.example.Missing"), "{}", err);
}
