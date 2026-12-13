// SPDX-License-Identifier: LGPL-2.1-or-later
//
// flatnix: Flatpak-equivalent bubblewrap sandboxing for Nix-installed apps.
// See docs/architecture.md for the binding design.

pub mod context;
pub mod dbus;
pub mod keyfile;
pub mod overrides;
pub mod profile;
pub mod run;
pub mod shim;
pub mod util;

use std::sync::atomic::{AtomicBool, Ordering};

static DEBUG: AtomicBool = AtomicBool::new(false);

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Enable debug logging (`FLATNIX_DEBUG=1`).
pub fn set_debug(on: bool) {
    DEBUG.store(on, Ordering::Relaxed);
}

pub fn debug_enabled() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

/// Log a decision to stderr when `FLATNIX_DEBUG=1`.
pub fn debug(msg: &str) {
    if debug_enabled() {
        eprintln!("flatnix-run: debug: {}", msg);
    }
}

pub fn warn(msg: &str) {
    eprintln!("flatnix-run: warning: {}", msg);
}
