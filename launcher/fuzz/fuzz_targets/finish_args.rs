// SPDX-License-Identifier: GPL-3.0-or-later
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|a: flatnix_fuzz::FinishArgs| flatnix_fuzz::finish_args(a));
