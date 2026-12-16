// SPDX-License-Identifier: GPL-3.0-or-later
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|argv: Vec<String>| flatnix_fuzz::shim_argv(argv));
