#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
"""Unit tests for scrape.py's GKeyFile handling and gvariant.py's decoder.

  python3 -I -B db/tests/test_units.py            # stdlib only
  (with PyGObject available, the keyfile cases are also checked against GLib)

The gvariant part fuzzes a real summary.idx (pass --summary-idx FILE, or it is
downloaded) with byte flips and truncations and asserts the decoder only ever
raises GVariantError, never IndexError/struct.error/UnicodeDecodeError.
"""

import argparse
import os
import random
import struct
import sys
import urllib.request

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
import gvariant  # noqa: E402
import scrape  # noqa: E402

# raw value -> what g_key_file_get_string_list() returns
LIST_CASES = {
    "": [],
    ";": [""],
    "a": ["a"],
    "a;": ["a"],
    "a;b;": ["a", "b"],
    "a;;b": ["a", "", "b"],
    "a;;": ["a", ""],
    "a ; b ;\t": ["a ", " b ", "\t"],
    "a\\;b;c": ["a;b", "c"],
    "x\\sy;": ["x y"],
    "\\\\;z": ["\\", "z"],
    "\\\\\\;z;": ["\\;z"],
}

KEYFILE = """\
# comment
[Application]
name=org.example.App
command=run\\sme
tags=a;b;

[Context]
persistent=;
shared=network;ipc;
filesystems= ~/x;home;
  sockets=wayland;
[Environment]
FOO=bar baz\x20\x20
EMPTY=
"""  # (trailing whitespace of values is significant in GKeyFile)

KEYFILE_EXPECT = {
    "name": "org.example.App",
    "command": "run me",
    "tags": ["a", "b"],
    "context": {
        "persistent": [""],
        "shared": ["network", "ipc"],
        "filesystems": ["~/x", "home"],
        "sockets": ["wayland"],
    },
    "environment": {"FOO": "bar baz  ", "EMPTY": ""},
    "sessionBus": {},
    "systemBus": {},
}


def check_keyfile(fails):
    for raw, want in LIST_CASES.items():
        got = scrape.keyfile_list(raw)
        if got != want:
            fails.append(f"keyfile_list({raw!r}) = {got!r}, want {want!r}")
    got = scrape.metadata_to_entry(KEYFILE)
    if got != KEYFILE_EXPECT:
        fails.append(f"metadata_to_entry: {got!r}")
    try:
        from gi.repository import GLib
    except ImportError:
        print("# PyGObject not available: skipped GLib cross-check of keyfile cases")
        return
    for raw, want in LIST_CASES.items():
        kf = GLib.KeyFile()
        txt = f"[G]\nk={raw}\n"
        kf.load_from_data(txt, len(txt.encode()), GLib.KeyFileFlags.NONE)
        g = list(kf.get_string_list("G", "k"))
        if g != want:
            fails.append(f"GLib disagrees with test table for {raw!r}: {g!r}")
    kf = GLib.KeyFile()
    kf.load_from_data(KEYFILE, len(KEYFILE.encode()), GLib.KeyFileFlags.NONE)
    if kf.get_string("Environment", "FOO") != "bar baz  ":
        fails.append("GLib value whitespace: {!r}".format(kf.get_string("Environment", "FOO")))
    if list(kf.get_string_list("Context", "filesystems")) != ["~/x", "home"]:
        fails.append("GLib filesystems: {!r}".format(kf.get_string_list("Context", "filesystems")))
    print(
        f"# keyfile cases cross-checked against GLib {GLib.MAJOR_VERSION:d}.{GLib.MINOR_VERSION:d}"
    )


def check_gvariant(fails, idx_bytes, n):
    # well-formed basics
    cases = [
        ("(ii)", struct.pack("<ii", 1, -2), (1, -2)),
        ("as", b"ab\0c\0\x03\x05", ["ab", "c"]),
        ("(sv)", b"k\0\0\0\0\0\0\0" + b"\x07\0\0\0\0u" + b"\x02", ("k", ("u", 7))),
        ("ms", b"", None),
        ("a{sy}", b"a\0\x01\x02" + b"\x04", {"a": 1}),
    ]
    for sig, data, want in cases:
        try:
            got = gvariant.decode(sig, data)
        except Exception as e:  # noqa: BLE001
            got = f"{type(e).__name__}: {e}"
        if got != want:
            fails.append(f"decode({sig}, {data!r}) = {got!r}, want {want!r}")
    for sig, data in (
        ("(ii)", b"\0" * 4),
        ("as", b"ab\0\x09"),
        ("(ss)", b"a\0b\0\x09"),
        ("s", b"abc"),
        ("v", b"\x01\x02"),
        ("ai", b"\0" * 6),
    ):
        try:
            gvariant.decode(sig, data)
            fails.append(f"decode({sig}, {data!r}) accepted malformed data")
        except gvariant.GVariantError:
            pass
        except Exception as e:  # noqa: BLE001
            fails.append(f"decode({sig}, {data!r}) raised {type(e).__name__}")
    # fuzz
    gvariant.decode(scrape.SUMMARY_IDX_T, idx_bytes)  # pristine must decode
    rng = random.Random(42)
    outcome = {"ok": 0, "GVariantError": 0}
    for i in range(n):
        b = bytearray(idx_bytes)
        mode = i % 3
        if mode == 0:
            for _ in range(rng.randint(1, 8)):
                b[rng.randrange(len(b))] = rng.randrange(256)
        elif mode == 1:
            b = b[: rng.randrange(len(b))]
        else:
            p = rng.randrange(len(b))
            b[p:p] = bytes(rng.randrange(256) for _ in range(rng.randint(1, 16)))
        try:
            gvariant.decode(scrape.SUMMARY_IDX_T, bytes(b))
            outcome["ok"] += 1
        except gvariant.GVariantError:
            outcome["GVariantError"] += 1
        except Exception as e:  # noqa: BLE001
            outcome[type(e).__name__] = outcome.get(type(e).__name__, 0) + 1
    print(f"# gvariant fuzz ({n:d} mutations of summary.idx): {outcome}")
    other = {k: v for k, v in outcome.items() if k not in ("ok", "GVariantError")}
    if other:
        fails.append(f"fuzz raised non-GVariantError exceptions: {other}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--summary-idx", help="local summary.idx (default: download)")
    ap.add_argument("--fuzz", type=int, default=3000)
    args = ap.parse_args()
    if args.summary_idx:
        with open(args.summary_idx, "rb") as f:
            idx = f.read()
    else:
        req = urllib.request.Request(
            scrape.REPO + "summary.idx", headers={"User-Agent": scrape.USER_AGENT}
        )
        with urllib.request.urlopen(req, timeout=60) as r:
            idx = r.read()
    fails = []
    check_keyfile(fails)
    check_gvariant(fails, idx, args.fuzz)
    for f in fails:
        print("FAIL", f)
    print(f"# unit tests: {len(fails):d} failures")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
