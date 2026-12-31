// SPDX-License-Identifier: GPL-3.0-or-later
//
// What the integration tests share: how a test that cannot run here says
// so, the seccomp filters directory of the dry-run launches, and the
// user database entry (nss_wrapper) that gives the launcher a home
// directory of the test's.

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
    required_var(FILTERS_VAR, "the flake's seccomp-filters", what)
}

/// `$var`, or None (reported with `skip`) when it is not set; a failure
/// instead where the tests must run (see [`seccomp_filters`]).
fn required_var(var: &str, points_at: &str, what: &str) -> Option<String> {
    if let Some(d) = std::env::var_os(var) {
        return Some(d.into_string().unwrap_or_else(|_| panic!("{} is not UTF-8", var)));
    }
    let required = ["CI", "FLATNIX_TEST_REQUIRE_SECCOMP_FILTERS"]
        .iter()
        .find(|v| std::env::var_os(v).is_some_and(|x| set(&x)));
    if let Some(v) = required {
        panic!(
            "{} is not set, and ${} requires it: point it at {} (`just unit-launcher` does)",
            var, v, points_at
        );
    }
    skip(&format!("{} without {} (`just unit-launcher` sets it)", what, var));
    None
}

/// The variable that names nss_wrapper's library (cwrap's
/// `libnss_wrapper.so`), for the tests whose launcher must see a home
/// directory of its own in the user database: the user's runtime override
/// directory is below that home, whatever `$HOME` and `$XDG_DATA_HOME` say
/// (security-tradeoffs.md 4.7), so the environment cannot move it.
pub const NSS_WRAPPER_VAR: &str = "FLATNIX_TEST_NSS_WRAPPER";

/// The nss_wrapper library, or None (reported with `skip`, or a failure
/// where the tests must run) when `$FLATNIX_TEST_NSS_WRAPPER` is not set.
pub fn nss_wrapper(what: &str) -> Option<String> {
    required_var(NSS_WRAPPER_VAR, "nss_wrapper's lib/libnss_wrapper.so", what)
}

/// Make `cmd` see a user database whose entry for this uid has the home
/// directory `home`, when nss_wrapper is available (passwd and group files
/// written in `dir`). Without it the launcher sees the real home
/// directory: a test that reads or writes below it must call
/// [`nss_wrapper`] first and skip.
pub fn passwd_home(cmd: &mut std::process::Command, dir: &std::path::Path, home: &str) {
    let Some(lib) = std::env::var_os(NSS_WRAPPER_VAR) else {
        return;
    };
    // SAFETY: trivial syscalls.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    let passwd = dir.join("nss-passwd");
    let group = dir.join("nss-group");
    std::fs::write(&passwd, format!("user:x:{}:{}:User:{}:/bin/sh\n", uid, gid, home)).unwrap();
    std::fs::write(&group, format!("users:x:{}:\n", gid)).unwrap();
    cmd.env("LD_PRELOAD", lib)
        .env("NSS_WRAPPER_PASSWD", passwd)
        .env("NSS_WRAPPER_GROUP", group);
}

/// Write a program to `path` that takes the place of bwrap: it runs the shell
/// script `first`, and then `bwrap` with other arguments. Where `from` is one
/// of them for the `nth` time, it becomes `to`. `nth` 0 is each time.
///
/// `first` must not open a file with a fixed number, as in `exec 9<file`. The
/// launcher may pass a file of its own with that number, which bwrap closes
/// after use. `exec {fd}<file` takes a free one.
pub fn bwrap_with(path: &str, bwrap: &str, first: &str, (from, to, nth): (&str, &str, usize)) {
    let fixed = |w: &str| w.starts_with(|c: char| c.is_ascii_digit()) && w.contains(['<', '>']);
    assert!(!first.split_whitespace().any(fixed), "a fixed number: {}", first);
    let path_var = std::env::var("PATH").unwrap();
    // /bin/sh may be one that does not know {fd}
    let mut bash = std::env::split_paths(&path_var).map(|d| d.join("bash"));
    let bash = bash.find(|b| b.exists()).expect("no bash in PATH");
    // the arguments come as standard input
    let script = format!(
        "#!{}\nPATH={}\n{}\n\
         F='{}' T='{}' N={} awk 'BEGIN {{ RS = ORS = \"\\0\" }} $0 == ENVIRON[\"F\"] && (++i == ENVIRON[\"N\"] || !ENVIRON[\"N\"]+0) {{ $0 = ENVIRON[\"T\"] }} 1' \
         \"/proc/self/fd/$2\" > {path}.args\nshift 2\nexec {} --args 0 \"$@\" < {path}.args\n",
        bash.display(),
        path_var,
        first,
        from,
        to,
        nth,
        bwrap,
    );
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}
