// SPDX-License-Identifier: GPL-3.0-or-later
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|c: flatnix_fuzz::DbusCall| flatnix_fuzz::dbus_roundtrip(c));
