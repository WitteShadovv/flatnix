// SPDX-License-Identifier: GPL-3.0-or-later
//
// Limits and refusals of the flatpak shim: app index files, the store
// prefix, --command, unit name unescaping, and `flatpak kill` against
// instance directories that do not belong to a sandbox.

use super::*;

/// A temporary directory (its real path), removed when dropped.
struct Tmp(std::path::PathBuf);

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp(name: &str) -> Tmp {
    let d = std::env::temp_dir().join(format!("flatnix-shimlim-{}-{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Tmp(std::fs::canonicalize(&d).unwrap())
}

fn os(a: &[&str]) -> Vec<OsString> {
    a.iter().map(OsString::from).collect()
}

fn cfg(store: &str) -> Config {
    Config {
        schema_version: 1,
        flatnix_run: "/x/flatnix-run".into(),
        real_flatpak: None,
        indexes: vec![],
        deferred: vec![],
        nix_instantiate: String::new(),
        store_dir: store.into(),
        host_flatpak: "dispatch".into(),
        fallback_dirs: vec![],
    }
}

#[test]
fn unit_unescape_takes_two_hex_digits() {
    for (esc, want) in [
        ("org.example.App", "org.example.App"),
        ("my\\x2dapp", "my-app"),
        ("my\\x2Dapp", "my-app"),
        ("\\x2d", "-"),
        ("a\\x2fb", "a/b"),
        ("", ""),
    ] {
        assert_eq!(unit_unescape(esc).as_deref(), Some(want), "{:?}", esc);
    }
    for bad in [
        "\\x+f", "\\x-1", "\\x 1", "\\xg0", "\\x0", "\\x", "\\", "a\\y20", "\\X2d", "\\xff", "\\xc3",
    ] {
        assert_eq!(unit_unescape(bad), None, "{:?}", bad);
    }
    // in a cgroup line: an id with a bad escape is no id
    let unit = |esc: &str| format!("0::/user.slice/app.slice/app-{}@autostart.service\n", esc);
    assert_eq!(autostart_unit_id(&unit("my\\x2dapp")).as_deref(), Some("my-app"));
    assert_eq!(autostart_unit_id(&unit("my\\x+fapp")), None);
}

#[test]
fn store_prefix_edges() {
    for store in ["/nix/store", "/nix/store/"] {
        let c = cfg(store);
        assert!(!c.in_store("/nix/store/"), "{}", store);
        assert!(!c.in_store("/nix/store"), "{}", store);
        assert!(c.in_store("/nix/store/a"), "{}", store);
        assert!(!c.in_store("/nix/store/a/../../etc"), "{}", store);
        assert!(!c.in_store("/nix/storea"), "{}", store);
    }
}

#[test]
fn command_length() {
    let max = "a".repeat(4096);
    assert_eq!(check_command(&max), Ok(()));
    let abs = format!("/{}", "a".repeat(4095));
    assert_eq!(check_command(&abs), Ok(()));
    let long = "a".repeat(4097);
    assert_eq!(check_command(&long), Err(format!("invalid --command {:?}", long)));
    for bad in ["", "a\nb", "a\0"] {
        assert_eq!(check_command(bad), Err(format!("invalid --command {:?}", bad)));
    }
}

/// What load_index ignores, with the warning it gives.
#[test]
fn index_refusals() {
    let t = tmp("index");
    let store = t.0.join("store");
    let c = cfg(store.to_str().unwrap());
    let idx = |name: &str| store.join(format!("0000000000000000000000000000000{}-index/apps.json", name));
    let load = |p: &std::path::Path| {
        let mut warns = vec![];
        let r = load_index(&c.store_dir, p.to_str().unwrap(), &mut |m| warns.push(m));
        (r.map(|i| i.schema_version), warns)
    };
    let write = |p: &std::path::Path, body: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    };
    let ok = idx("a");
    write(&ok, r#"{"schemaVersion":1,"apps":{}}"#);
    assert_eq!(load(&ok), (Some(1), vec![]));
    // missing: no warning
    assert_eq!(load(&idx("z")), (None, vec![]));
    // a directory
    let dir = idx("b");
    std::fs::create_dir_all(&dir).unwrap();
    let not_file = |p: &std::path::Path| {
        format!(
            "app index {} is not a regular file of at most 16 MiB. Ignored",
            p.display()
        )
    };
    assert_eq!(load(&dir), (None, vec![not_file(&dir)]));
    // 16 MiB is the limit
    let big = idx("c");
    write(&big, r#"{"schemaVersion":1,"apps":{}}"#);
    let f = std::fs::OpenOptions::new().append(true).open(&big).unwrap();
    f.set_len(MAX_INDEX_SIZE).unwrap();
    // (the padding is NUL bytes: a JSON error, after the size check)
    let (r, w) = load(&big);
    assert_eq!(r, None);
    assert!(
        w[0].starts_with(&format!("app index {} is invalid: ", big.display())),
        "{:?}",
        w
    );
    f.set_len(MAX_INDEX_SIZE + 1).unwrap();
    assert_eq!(load(&big), (None, vec![not_file(&big)]));
    // another schema version
    let v2 = idx("d");
    write(&v2, r#"{"schemaVersion":2,"apps":{}}"#);
    assert_eq!(
        load(&v2),
        (
            None,
            vec![format!(
                "app index {}: unsupported schemaVersion 2. Ignored",
                v2.display()
            )]
        )
    );
    // outside the store
    let out = t.0.join("apps.json");
    write(&out, r#"{"schemaVersion":1,"apps":{}}"#);
    assert_eq!(
        load(&out),
        (
            None,
            vec![format!(
                "app index {} is not in {} ({}). Ignored",
                out.display(),
                c.store_dir,
                out.display()
            )]
        )
    );
    // a dangling link
    let dangling = t.0.join("dangling.json");
    std::os::unix::fs::symlink(t.0.join("nowhere"), &dangling).unwrap();
    assert_eq!(
        load(&dangling),
        (
            None,
            vec![format!("app index {} does not resolve. Ignored", dangling.display())]
        )
    );
}

#[test]
fn flatpak_info_must_name_the_instance() {
    let info = "[Application]\nname=org.example.App\n\n[Instance]\ninstance-id=123\n";
    assert!(info_names(info, "123", "org.example.App"));
    assert!(!info_names(info, "124", "org.example.App"));
    assert!(!info_names(info, "123", "org.example.Other"));
    assert!(!info_names(
        "[Application]\nname=org.example.App\n",
        "123",
        "org.example.App"
    ));
    assert!(!info_names("[Instance]\ninstance-id=123\n", "123", "org.example.App"));
    assert!(!info_names("", "", ""));
    // a host process has no /.flatpak-info in its root
    assert!(!verify_child(std::process::id() as i32, "123", "org.example.App"));
    assert!(!verify_child(0, "123", "org.example.App"));
}

/// `flatpak kill` kills nothing that is not the instance's sandbox: a
/// forged instance directory naming a host process, a directory that is
/// no instance id, a child pid of 0.
#[test]
fn kill_spares_unverified_processes() {
    let t = tmp("kill");
    let rt = t.0.to_str().unwrap();
    let Ok(mut child) = std::process::Command::new("sleep").arg("30").spawn() else {
        crate::test_skip("no sleep(1) in this build environment");
        return;
    };
    let pid = child.id() as i32;
    let inst = |id: &str, app: &str, child_pid: i32| {
        let d = t.0.join(".flatpak").join(id);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("info"),
            format!(
                "[Application]\nname={}\n\n[Instance]\ninstance-id={}\nflatnix-version=0.1.0\n",
                app, id
            ),
        )
        .unwrap();
        std::fs::write(d.join("bwrapinfo.json"), format!("{{\"child-pid\": {}}}", child_pid)).unwrap();
    };
    inst("123", "org.example.App", pid);
    inst("12a", "org.example.NotAnId", pid);
    inst("124", "org.example.Zero", 0);
    assert!(!alive(0));
    assert!(alive(pid));
    let ids: Vec<String> = list_instances(rt).into_iter().map(|i| i.id).collect();
    assert_eq!(ids, ["123"]);
    let mut warns = vec![];
    assert_eq!(
        kill(&os(&["org.example.App"]), rt, &mut |m| warns.push(m)),
        Err("org.example.App: no instance could be verified".to_string())
    );
    assert_eq!(
        warns,
        [format!(
            "instance 123: pid {} is not that instance's sandbox. Not killed",
            pid
        )]
    );
    // by instance id too
    assert!(kill(&os(&["123"]), rt, &mut |_| {}).is_err());
    assert_eq!(
        kill(&os(&["org.example.NotAnId"]), rt, &mut |_| {}),
        Err("org.example.NotAnId is not running".to_string())
    );
    assert_eq!(
        kill(&os(&["12a"]), rt, &mut |_| {}),
        Err("12a is not running".to_string())
    );
    assert_eq!(
        kill(&os(&["org.example.Zero"]), rt, &mut |_| {}),
        Err("org.example.Zero is not running".to_string())
    );
    // the process is still running (not merely a zombie)
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    child.wait().unwrap();
}
