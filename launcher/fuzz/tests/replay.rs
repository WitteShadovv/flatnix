// SPDX-License-Identifier: GPL-3.0-or-later
//
// The fuzz targets' properties on stable Rust, without libFuzzer: every
// committed seed in seeds/<target>/ goes through its target's check in
// src/lib.rs, decoded as libFuzzer would (`just unit-launcher`, so pull
// requests run them; README.md). With feature `glib`, the differential
// targets run against libglib too, and every code point's path check is
// compared with g_unichar_isgraph().
//
//   cargo test --manifest-path launcher/fuzz/Cargo.toml --features glib

use arbitrary::{Arbitrary, Unstructured};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Every target of fuzz_targets/, and whether it needs feature `glib`.
const TARGETS: &[(&str, bool)] = &[
    ("keyfile", false),
    ("keyfile_roundtrip", false),
    ("metadata", false),
    ("finish_args", false),
    ("filesystem", false),
    ("profile", false),
    ("shim_argv", false),
    ("dbus_message", false),
    ("dbus_roundtrip", false),
    ("dbus_address", false),
    ("audit_log", false),
    ("spawn_request", false),
    ("gvdb", false),
    ("x11", false),
    ("x11_tcp", false),
    ("pulse_server", false),
    ("qt_plugin", false),
    ("qt_conf", false),
    ("permdiff", false),
    ("keyfile_glib", true),
    ("keyfile_write_glib", true),
    ("overrides_glib", true),
    ("gshell_glib", true),
    ("gvariant_glib", true),
];

/// What libfuzzer-sys's `fuzz_target!` does with a typed input.
fn typed<'a, T: Arbitrary<'a>>(data: &'a [u8]) -> Option<T> {
    if data.len() < T::size_hint(0).0 {
        return None;
    }
    T::arbitrary_take_rest(Unstructured::new(data)).ok()
}

fn run(target: &str, data: &[u8]) {
    use flatnix_fuzz as f;
    match target {
        "keyfile" => f::keyfile(data),
        "keyfile_roundtrip" => typed(data).map_or((), f::keyfile_roundtrip),
        "metadata" => f::metadata(data),
        "finish_args" => typed(data).map_or((), f::finish_args),
        "filesystem" => f::filesystem(data),
        "profile" => f::profile(data),
        "shim_argv" => f::shim_argv(data),
        "dbus_message" => f::dbus_message(data),
        "dbus_roundtrip" => typed(data).map_or((), f::dbus_roundtrip),
        "dbus_address" => f::dbus_address(data),
        "audit_log" => f::audit_log(data),
        "spawn_request" => {
            if let Some((args, block)) = typed::<(Vec<Vec<u8>>, Vec<u8>)>(data) {
                f::spawn_request(args, &block)
            }
        }
        "gvdb" => f::gvdb(data),
        "x11" => f::x11(data),
        "x11_tcp" => f::x11_tcp(data),
        "pulse_server" => f::pulse_server(data),
        "qt_plugin" => f::qt_plugin(data),
        "qt_conf" => f::qt_conf(data),
        "permdiff" => f::permdiff(data),
        #[cfg(feature = "glib")]
        "keyfile_glib" => f::keyfile_glib(data),
        #[cfg(feature = "glib")]
        "keyfile_write_glib" => typed(data).map_or((), f::keyfile_write_glib),
        #[cfg(feature = "glib")]
        "overrides_glib" => f::overrides_glib(data),
        #[cfg(feature = "glib")]
        "gshell_glib" => f::gshell_glib(data),
        #[cfg(feature = "glib")]
        "gvariant_glib" => f::gvariant_glib(data),
        _ => panic!("no target {}", target),
    }
}

fn here() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {}", dir.display(), e))
        .map(|e| e.unwrap().path())
        .collect();
    v.sort();
    v
}

#[test]
fn every_target_is_replayed() {
    let mut targets: Vec<String> = files(&here().join("fuzz_targets"))
        .iter()
        .map(|p| p.file_stem().unwrap().to_str().unwrap().to_string())
        .collect();
    targets.sort();
    let mut known: Vec<String> = TARGETS.iter().map(|(t, _)| t.to_string()).collect();
    known.sort();
    assert_eq!(targets, known, "fuzz_targets/ and TARGETS differ");
    let mut seeded: Vec<String> = files(&here().join("seeds"))
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
        .collect();
    seeded.sort();
    assert_eq!(seeded, known, "seeds/ needs one directory per target");
}

#[test]
fn seeds() {
    let mut failed = Vec::new();
    let mut n = 0;
    for (target, glib) in TARGETS {
        if *glib && !cfg!(feature = "glib") {
            // on the stderr handle itself: libtest captures eprintln! of a
            // passing test (as launcher/tests/common does)
            let line = format!("SKIPPED seeds: replay of {} needs feature glib\n", target);
            let _ = std::io::stderr().write_all(line.as_bytes());
            continue;
        }
        let mut seeds = files(&here().join("seeds").join(target));
        assert!(!seeds.is_empty(), "no seeds for {}", target);
        if *target == "profile" {
            // as run.sh: the example profiles too
            seeds.extend(files(&here().join("../../docs/examples")));
        }
        for seed in seeds {
            let data = std::fs::read(&seed).unwrap();
            n += 1;
            let r = std::panic::catch_unwind(|| run(target, &data));
            if r.is_err() {
                failed.push(seed.display().to_string());
            }
        }
    }
    assert!(failed.is_empty(), "properties failed on: {:#?}", failed);
    // skip-ok: a count of the seeds, shown with --nocapture
    eprintln!("{} seeds replayed", n);
}

/// Flatpak refuses a path with a character for which g_unichar_isgraph()
/// is false, unless it is a space (flatpak_validate_path_characters); so
/// must flatnix, for every code point. A newer GLib (Unicode version) in
/// nixpkgs fails this until `scripts/gen-unichar-graph` is rerun.
#[cfg(feature = "glib")]
#[test]
fn path_characters_are_glib_isgraph() {
    use flatnix::util::validate_path_characters;
    let mut wrong = Vec::new();
    for cp in 0..0x110000u32 {
        let Some(c) = char::from_u32(cp) else { continue };
        let mine = validate_path_characters(&format!("/a{}b", c)).is_ok();
        let flatpak = c == ' ' || flatnix_fuzz::glib_ffi::unichar_isgraph(cp);
        if mine != flatpak {
            wrong.push(format!("U+{:04X} flatnix {} GLib {}", cp, mine, flatpak));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} code points differ from this GLib (the tables are from {}; rerun scripts/gen-unichar-graph): {:?}",
        wrong.len(),
        flatnix::unichar::GLIB_VERSION,
        &wrong[..wrong.len().min(20)]
    );
}
