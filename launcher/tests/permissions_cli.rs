// SPDX-License-Identifier: GPL-3.0-or-later
//
// `flatnix permissions` as a program (permview.rs): an indexed profile in a
// fake store, a throwaway HOME, XDG and Flatpak directories. It reads the
// profile and the override files; it starts nothing and writes nothing.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_flatnix");
const EXAMPLE: &str = include_str!("../../docs/examples/org.gnome.TextEditor.profile.json");
const APP: &str = "org.gnome.TextEditor";

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("flatnix-perms-cli-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for s in ["home", "rt", "fp-user/overrides", "fp-sys/overrides", "data"] {
        std::fs::create_dir_all(d.join(s)).unwrap();
    }
    Dir(std::fs::canonicalize(&d).unwrap())
}

/// The example profile, changed by `f`, indexed in a fake store; the
/// command's configuration.
fn setup(d: &Path, f: impl FnOnce(&mut serde_json::Value)) -> String {
    let store = d.join("store");
    let pdir = store.join("0000000000000000000000000000000a-app/share/flatnix");
    std::fs::create_dir_all(&pdir).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    f(&mut v);
    let prof = pdir.join(format!("{}.profile.json", APP));
    std::fs::write(&prof, v.to_string()).unwrap();
    let idir = store.join("0000000000000000000000000000000b-index");
    std::fs::create_dir_all(&idir).unwrap();
    let idx = idir.join("apps.json");
    std::fs::write(
        &idx,
        format!(r#"{{"schemaVersion":1,"apps":{{"{}":"{}"}}}}"#, APP, prof.display()),
    )
    .unwrap();
    let cfg = d.join("config.json");
    std::fs::write(
        &cfg,
        format!(
            r#"{{"schemaVersion":1,"indexes":["{}"],"storeDir":"{}"}}"#,
            idx.display(),
            store.display()
        ),
    )
    .unwrap();
    cfg.to_str().unwrap().to_string()
}

fn run(d: &Path, cfg: &str, args: &[&str]) -> Output {
    Command::new(BIN)
        .arg(format!("--flatnix-config={}", cfg))
        .arg("--")
        .args(args)
        .env_clear()
        .env("PATH", "")
        .env("HOME", d.join("home"))
        .env("XDG_RUNTIME_DIR", d.join("rt"))
        .env("XDG_DATA_HOME", d.join("data"))
        .env("XDG_CONFIG_HOME", d.join("home/.config"))
        .env("XDG_DATA_DIRS", d.join("share"))
        .env("FLATPAK_USER_DIR", d.join("fp-user"))
        .env("FLATPAK_SYSTEM_DIR", d.join("fp-sys"))
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The example with a recorded user layer that revokes host.
fn with_origins(v: &mut serde_json::Value) {
    let perms = v["permissions"].clone();
    let mut fl = perms.clone();
    fl["context"]["sockets"] = serde_json::json!(["wayland", "x11"]);
    let mut mine = serde_json::json!({
        "context": {"shared": [], "sockets": [], "devices": [], "features": [],
                    "filesystems": ["!host", "xdg-documents"], "persistent": []},
        "sessionBus": {}, "systemBus": {}, "a11yBus": {}, "environment": {},
        "policies": {}, "usb": {}, "dconf": {}, "extraBinds": []
    });
    let mut x11 = mine.clone();
    x11["context"]["filesystems"] = serde_json::json!([]);
    x11["context"]["sockets"] = serde_json::json!(["fallback-x11"]);
    v["match"]["layers"] = serde_json::json!([
        "flathub:org.gnome.TextEditor",
        "module:apps.gnome-text-editor",
        "policy:x11=wayland-preferred"
    ]);
    v["match"]["layerGrants"] = serde_json::json!([
        {"layer": "flathub:org.gnome.TextEditor", "permissions": fl},
        {"layer": "module:apps.gnome-text-editor",
         "option": "security.flatnix.apps.gnome-text-editor.permissions",
         "args": ["--nofilesystem=host", "--filesystem=xdg-documents"],
         "permissions": mine.take()},
        {"layer": "policy:x11=wayland-preferred", "permissions": x11},
    ]);
    v["permissions"]["context"]["filesystems"] =
        serde_json::json!(["xdg-run/gvfsd", "!host", "xdg-run/gvfs", "xdg-documents"]);
}

#[test]
fn table_with_origins() {
    let d = tmp("table");
    let cfg = setup(&d.0, with_origins);
    let o = run(&d.0, &cfg, &["permissions", APP]);
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    let line = |a: &str| {
        out.lines()
            .find(|l| l.trim_start().starts_with(a))
            .unwrap_or_else(|| panic!("{}:\n{}", a, out))
            .to_string()
    };
    assert!(line("--share=ipc").ends_with("  Flathub"), "{}", out);
    assert!(
        line("--socket=fallback-x11").ends_with("flatnix X11 policy (wayland-preferred)"),
        "{}",
        out
    );
    assert!(
        line("--nofilesystem=host").ends_with("your config (apps.gnome-text-editor)"),
        "{}",
        out
    );
    assert!(!out.contains("note:"), "{}", out);
}

#[test]
fn nix_snippet() {
    let d = tmp("nix");
    let cfg = setup(&d.0, with_origins);
    let o = run(&d.0, &cfg, &["permissions", "--nix", APP]);
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains(
            "security.flatnix.apps.gnome-text-editor.permissions = [\n  \"--nofilesystem=host\"\n  \"--filesystem=xdg-documents\"\n  # from Flathub\n  # \"--unshare=ipc\"\n"
        ),
        "{}",
        out
    );
    assert!(
        out.contains("  # from flatnix X11 policy (wayland-preferred)\n  # \"--nosocket=x11\"\n"),
        "{}",
        out
    );
    assert!(out.ends_with("];\n"), "{}", out);
}

#[test]
fn nix_snippet_app_id_key() {
    // the user's entry keyed by app ID, recorded as the builder writes it
    // (Plan.option_name quotes the key): the snippet's path evaluates
    let d = tmp("nix-appid");
    let cfg = setup(&d.0, |v| {
        with_origins(v);
        v["match"]["layers"][1] = "module:apps.org.gnome.TextEditor".into();
        let l = &mut v["match"]["layerGrants"][1];
        l["layer"] = "module:apps.org.gnome.TextEditor".into();
        l["option"] = "security.flatnix.apps.\"org.gnome.TextEditor\".permissions".into();
    });
    let o = run(&d.0, &cfg, &["permissions", "--nix", APP]);
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains("\nsecurity.flatnix.apps.\"org.gnome.TextEditor\".permissions = [\n  \"--nofilesystem=host\"\n"),
        "{}",
        out
    );
    assert!(!out.contains("# Set by:"), "{}", out);
    let o = run(&d.0, &cfg, &["permissions", APP]);
    assert!(
        stdout(&o).contains("your config (apps.\"org.gnome.TextEditor\")"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn override_file_at_launch() {
    let d = tmp("launch");
    let cfg = setup(&d.0, with_origins);
    std::fs::write(
        d.0.join(format!("fp-user/overrides/{}", APP)),
        "[Context]\nshared=!ipc;\n",
    )
    .unwrap();
    let o = run(&d.0, &cfg, &["permissions", APP]);
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(
        out.contains("taken away at launch by an override file:\n  --share=ipc\n"),
        "{}",
        out
    );
}

#[test]
fn without_origins() {
    let d = tmp("plain");
    let cfg = setup(&d.0, |v| {
        v["match"]["layers"] = serde_json::json!(["flathub:org.gnome.TextEditor", "module:apps.gnome-text-editor"]);
    });
    let o = run(&d.0, &cfg, &["permissions", APP]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stdout(&o).contains("security.flatnix.permissionOrigins = true"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn refusals() {
    let d = tmp("refuse");
    let cfg = setup(&d.0, |_| {});
    let o = run(&d.0, &cfg, &["permissions"]);
    assert_eq!(o.status.code(), Some(125), "{}", stderr(&o));
    let o = run(&d.0, &cfg, &["permissions", "--write", APP]);
    assert_eq!(o.status.code(), Some(125));
    assert!(stderr(&o).contains("only option is --nix"), "{}", stderr(&o));
    let o = run(&d.0, &cfg, &["permissions", "org.example.Missing"]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
}
