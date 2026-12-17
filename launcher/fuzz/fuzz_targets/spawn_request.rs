// SPDX-License-Identifier: GPL-3.0-or-later
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|i: (Vec<Vec<u8>>, Vec<u8>)| flatnix_fuzz::spawn_request(i.0, &i.1));
