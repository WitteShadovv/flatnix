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
    assert_eq!(caches, vec![rt.join(".flatnix/vulnix").display().to_string()]);
}

/// The cache is `<real runtime dir>/.flatnix/vulnix`, which no sandbox can
/// reach whatever the apps are granted (the export guard), and never a
/// directory below the home directory: there an app with access, now or
/// earlier, could plant a pickle that vulnix loads outside any sandbox.
#[test]
fn the_cache_is_out_of_every_sandboxs_reach() {
    let t = tmp("cache");
    let d = &t.0;
    let v = fake_vulnix(d);
    let cfg = setup(d, Some(&v), true);
    // ~/.cache is a link to a directory an app could be granted, and a
    // cache planted there (or left from an earlier grant) exists
    std::fs::create_dir_all(d.join("home")).unwrap();
    let planted = d.join("data/cache/flatnix/vulnix");
    std::fs::create_dir_all(&planted).unwrap();
    std::fs::set_permissions(&planted, std::fs::Permissions::from_mode(0o700)).unwrap();
    write(&planted.join("Data.fs"), "planted", 0o600);
    std::os::unix::fs::symlink(d.join("data/cache"), d.join("home/.cache")).unwrap();
    // the runtime directory is named through a link: the real path is used
    let real_rt = d.join("real-rt");
    std::fs::create_dir_all(&real_rt).unwrap();
    std::os::unix::fs::symlink(&real_rt, d.join("rt")).unwrap();
    let (code, out, err) = run(d, Some(&d.join("rt")), &cfg, &[]);
    assert_eq!(code, 2, "stdout: {}\nstderr: {}", out, err);
    let (_, caches) = calls(d);
    let cache = real_rt.join(".flatnix/vulnix");
    assert_eq!(caches, vec![cache.display().to_string()]);
    for dir in [real_rt.join(".flatnix"), cache.clone()] {
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", dir.display());
    }
    // kept for the next run of the session
    assert!(cache.is_dir());
    assert_eq!(std::fs::read_to_string(planted.join("Data.fs")).unwrap(), "planted");
    assert!(!err.contains("warning"), "{}", err);
}

/// Which apps are installed, under which IDs and in which indexes, does
/// not change where the cache is: an ID provided by two packages, and an
/// ID in two indexes with a broad profile in the second one.
#[test]
fn the_cache_does_not_depend_on_the_installed_apps() {
    let t = tmp("indexes");
    let d = &t.0;
    let v = fake_vulnix(d);
    let cfg = setup(d, Some(&v), false);
    let store = d.join("store");
    let broad = profile(&store, 3, "org.example.Clean", "clean", &["home"]);
    let idx2 = store.join("00000000000000000000000000000008-index/apps.json");
    write(
        &idx2,
        &serde_json::json!({
            "schemaVersion": 1,
            "apps": { "org.example.Clean": broad, "org.example.Dup": null }
        })
        .to_string(),
        0o444,
    );
    let mut c: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
    c["indexes"].as_array_mut().unwrap().push(serde_json::json!(idx2));
    std::fs::write(&cfg, c.to_string()).unwrap();
    let rt = d.join("rt");
    let (code, out, err) = run(d, Some(&rt), &cfg, &[]);
    assert_eq!(code, 2, "stdout: {}\nstderr: {}", out, err);
    let (_, caches) = calls(d);
    assert_eq!(caches, vec![rt.join(".flatnix/vulnix").display().to_string()]);
    assert!(!d.join("home/.cache/flatnix").exists());
}

/// A cache directory that is a link, or that others can write, is not
/// used: nothing is scanned.
#[test]
fn refuses_a_cache_it_cannot_trust() {
    for (name, how) in [("link", 0), ("mode", 1), ("parent", 2)] {
        let t = tmp(&format!("untrusted-{}", name));
        let d = &t.0;
        let v = fake_vulnix(d);
        let cfg = setup(d, Some(&v), false);
        let rt = d.join("rt");
        std::fs::create_dir_all(rt.join(".flatnix")).unwrap();
        std::fs::set_permissions(rt.join(".flatnix"), std::fs::Permissions::from_mode(0o700)).unwrap();
        match how {
            0 => {
                std::fs::create_dir_all(d.join("elsewhere")).unwrap();
                std::os::unix::fs::symlink(d.join("elsewhere"), rt.join(".flatnix/vulnix")).unwrap();
            }
            1 => {
                std::fs::create_dir_all(rt.join(".flatnix/vulnix")).unwrap();
                std::fs::set_permissions(rt.join(".flatnix/vulnix"), std::fs::Permissions::from_mode(0o777)).unwrap();
            }
            _ => {
                std::fs::set_permissions(rt.join(".flatnix"), std::fs::Permissions::from_mode(0o777)).unwrap();
            }
        }
        let (code, out, err) = run(d, Some(&rt), &cfg, &[]);
        assert_eq!(code, 1, "{}: stdout: {}\nstderr: {}", name, out, err);
        assert!(err.contains("vulnix's cache"), "{}: {}", name, err);
        assert!(!d.join("calls").exists(), "{}", name);
        assert!(out.is_empty(), "{}", name);
    }
}

#[test]
fn refuses_without_a_runtime_dir() {
    let t = tmp("nort");
    let d = &t.0;
    let v = fake_vulnix(d);
    let cfg = setup(d, Some(&v), true);
    let (code, out, err) = run(d, None, &cfg, &[]);
    assert_eq!(code, 1, "stdout: {}\nstderr: {}", out, err);
    assert!(err.contains("XDG_RUNTIME_DIR"), "{}", err);
    assert!(!d.join("calls").exists());
    assert!(out.is_empty());
    assert!(!d.join("home/.cache/flatnix").exists());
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
