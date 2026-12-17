// SPDX-License-Identifier: GPL-3.0-or-later
//
// flatnix: Flatpak-equivalent bubblewrap sandboxing for Nix-installed apps.
// See docs/architecture.md for the binding design.

pub mod context;
pub mod dbus;
pub mod gshell;
pub mod keyfile;
pub mod overrides;
pub mod permdiff;
pub mod profile;
pub mod run;
pub mod shim;
pub mod spawn;
pub mod unichar;
pub mod util;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

static DEBUG: AtomicBool = AtomicBool::new(false);
/// Reference point of the debug timestamps (set by `set_debug(true)`).
static DEBUG_T0: OnceLock<Instant> = OnceLock::new();

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Enable debug logging (`FLATNIX_DEBUG=1`).
pub fn set_debug(on: bool) {
    if on {
        DEBUG_T0.get_or_init(Instant::now);
    }
    DEBUG.store(on, Ordering::Relaxed);
}

pub fn debug_enabled() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

/// Log a decision to stderr when `FLATNIX_DEBUG=1`.
pub fn debug(msg: &str) {
    if debug_enabled() {
        // Milliseconds since start-up, for launch profiling (`FLATNIX_DEBUG=1`).
        let ms = DEBUG_T0.get().map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0);
        eprintln!("flatnix-run: debug: [{:8.3}ms] {}", ms, msg);
    }
}

pub fn warn(msg: &str) {
    eprintln!("flatnix-run: warning: {}", msg);
}
