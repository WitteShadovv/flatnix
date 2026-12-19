// SPDX-License-Identifier: GPL-3.0-or-later
//
//! flatnix-spawn: flatpak-portal's `FLATPAK` program (docs/spawn.md,
//! docs/interfaces.md 6.1). Not for direct use:
//!
//! ```text
//! flatnix-spawn --flatnix-config=<store json> [--print-bwrap-args] -- run [options…] <ref> [args…]
//! ```

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    std::process::exit(flatnix::spawn::main(args));
}
