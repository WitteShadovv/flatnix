// SPDX-License-Identifier: GPL-3.0-or-later
//
// Feature `glib`: link libglib-2.0 (found with pkg-config, as the fuzz
// shell provides it) for the differential targets (src/glib_ffi.rs).

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_GLIB").is_none() {
        return;
    }
    let out = Command::new("pkg-config")
        .args(["--libs-only-L", "glib-2.0"])
        .output()
        .expect("pkg-config (feature glib needs it and glib-2.0)");
    assert!(out.status.success(), "pkg-config cannot find glib-2.0");
    for dir in String::from_utf8_lossy(&out.stdout).split_whitespace() {
        if let Some(d) = dir.strip_prefix("-L") {
            println!("cargo:rustc-link-search=native={}", d);
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", d);
        }
    }
    println!("cargo:rustc-link-lib=dylib=glib-2.0");
}
