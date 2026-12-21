// SPDX-License-Identifier: GPL-3.0-or-later
//
// What the integration tests share: how a test that cannot run here says
// so, and the seccomp filters directory of the dry-run launches.

// each test binary uses only some of these
#![allow(dead_code)]

use std::io::Write;

/// Reports that the running test skipped (all or part of) its checks, as a
/// line `SKIPPED <test>: <reason>`. libtest captures `eprintln!` of a
/// passing test, so a plain `cargo test` would show nothing: this writes
/// to the stderr handle itself, which libtest does not capture, and the
/// line shows up next to `ok`.
pub fn skip(reason: &str) {
    let t = std::thread::current();
    // one write, so that the line is not split by libtest's own output
    let line = format!("SKIPPED {}: {}\n", t.name().unwrap_or("?"), reason);
    let _ = std::io::stderr().write_all(line.as_bytes());
}

/// The variable that names the real seccomp filters directory in the
/// store (the flake's seccomp-filters), for the tests that run whole
/// dry-run launches: a dry run opens the profile's filter, and
/// `seccomp.filtersDir` must be a store path, so a test cannot make one up.
pub const FILTERS_VAR: &str = "FLATNIX_TEST_SECCOMP_FILTERS";

/// Whether a flag variable is set: not empty, `0` or `false` (as `CI=false`).
fn set(v: &std::ffi::OsStr) -> bool {
    !(v.is_empty() || v == "0" || v.eq_ignore_ascii_case("false"))
}

/// The filters directory, or None (reported with `skip`) when
/// $FLATNIX_TEST_SECCOMP_FILTERS is not set. Where the tests must run, a
/// missing variable is a failure instead: under CI (`CI` set, as GitHub
/// Actions does) or with FLATNIX_TEST_REQUIRE_SECCOMP_FILTERS set (a value
/// other than empty, `0` or `false`). The
/// flake's launcher build and `just unit-launcher` set the directory.
pub fn seccomp_filters(what: &str) -> Option<String> {
    if let Some(d) = std::env::var_os(FILTERS_VAR) {
        return Some(d.into_string().expect("FLATNIX_TEST_SECCOMP_FILTERS is not UTF-8"));
    }
    let required = ["CI", "FLATNIX_TEST_REQUIRE_SECCOMP_FILTERS"]
        .iter()
        .find(|v| std::env::var_os(v).is_some_and(|x| set(&x)));
    if let Some(v) = required {
        panic!(
            "{} is not set, and ${} requires it: point it at the flake's seccomp-filters \
             (`just unit-launcher` does)",
            FILTERS_VAR, v
        );
    }
    skip(&format!(
        "{} without {} (`just unit-launcher` sets it)",
        what, FILTERS_VAR
    ));
    None
}
