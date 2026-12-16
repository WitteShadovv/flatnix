// SPDX-License-Identifier: GPL-3.0-or-later
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|e: Vec<flatnix_fuzz::KfEntry>| flatnix_fuzz::keyfile_write_glib(e));
