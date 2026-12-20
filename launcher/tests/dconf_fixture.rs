// SPDX-License-Identifier: GPL-3.0-or-later
//
// The dconf reader (src/gvdb.rs, src/gvariant.rs, src/dconf.rs) against a
// database `dconf compile` wrote and the values dconf itself read from it
// (tests/fixtures/dconf, regen.sh).

use flatnix::dconf::{self, Engine, Read, Source};
use flatnix::gvariant;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/dconf");

fn site() -> Vec<u8> {
    std::fs::read(format!("{}/site.gvdb", DIR)).unwrap()
}

/// `key=printed value` lines and the locks, as regen.sh wrote them.
fn expected() -> (Vec<(String, String)>, Vec<String>) {
    let text = std::fs::read_to_string(format!("{}/expected.txt", DIR)).unwrap();
    let (values, locks) = text.split_once("locks:\n").unwrap();
    let values = values
        .lines()
        .map(|l| {
            let (k, v) = l.split_once('=').unwrap();
            (k.to_string(), v.to_string())
        })
        .collect();
    (values, locks.lines().map(str::to_string).collect())
}

/// An absent user database, then the fixture (regen.sh's profile).
fn engine() -> Engine {
    Engine {
        sources: vec![Source::new(true, None), Source::new(false, Some(site()))],
    }
}

#[test]
fn values_print_as_dconf_reads_them() {
    let e = engine();
    let (values, _) = expected();
    assert!(values.len() > 30);
    for (key, want) in &values {
        let (ty, v) = e.read(key, Read::Default).unwrap_or_else(|| panic!("{} missing", key));
        assert_eq!(&gvariant::print(&ty, &v, true), want, "{}", key);
    }
}

#[test]
fn lists_and_locks_as_dconf() {
    let e = engine();
    let (values, locks) = expected();
    let got: Vec<String> = e.list_locks("/org/example/").unwrap().into_iter().collect();
    assert_eq!(got, locks);
    let names: Vec<Vec<u8>> = e.list("/org/example/App/").into_iter().collect();
    let keys = values
        .iter()
        .filter(|(k, _)| k.rsplit_once('/').unwrap().0 == "/org/example/App")
        .count();
    // the keys and the one subdirectory
    assert_eq!(names.len(), keys + 1);
    assert!(names.contains(&b"sub/".to_vec()));
    assert!(!e.is_writable("/org/example/App/int"));
    assert!(e.is_writable("/org/example/App/str"));
}

#[test]
fn app_data_from_a_compiled_database() {
    let e = engine();
    let d = dconf::data_for_app(&e, "org.example.App", &[], Some("/org/example/App/")).unwrap();
    // defaults: every key of the app's own path, none of another's
    assert!(d.defaults.starts_with("[org/example/App]\n"), "{}", d.defaults);
    assert!(d.defaults.contains("\ndouble=0.10000000000000001\n"));
    assert!(d.defaults.contains("\n[org/example/App/sub]\ndeep='down'\n"));
    assert!(!d.defaults.contains("secret"));
    assert_eq!(d.locks, "/org/example/App/int\n");
    // the system database holds no user values
    assert_eq!(d.values, "");
    // the same file as the user's database: its values are migrated
    let user = Engine {
        sources: vec![Source::new(true, Some(site()))],
    };
    let d = dconf::data_for_app(&user, "org.example.App", &[], Some("/org/example/App/")).unwrap();
    assert!(d.values.contains("\nstrv=['a', 'b']\n"), "{}", d.values);
    assert!(!d.values.contains("secret"));
    assert_eq!(d.defaults, "");
}
