#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the GVariant fixtures of test_units.py with GLib.Variant (PyGObject).

  python3 -I -B db/tests/make_fixtures.py SUBSUMMARY.gz

SUBSUMMARY.gz is one of Flathub's subsummaries (summaries/<sha256>.gz, the
digest from summary.idx). It writes into db/tests/fixtures/:

  subsummary   (a(s(taya{sv}))a{sv}): ~20 of its refs, as they are (apps
               with their real metadata, eol, extra data; runtimes; the
               appstream ref), in ref order
  summary.idx  (a{s(ayaaya{sv})}a{sv}): several subsummaries, one of them
               the subsummary above by its sha256, with histories and
               summary metadata of several types

so the tests decode real layouts without downloading anything.
"""

import gzip
import hashlib
import os
import sys

from gi.repository import GLib

here = os.path.dirname(os.path.abspath(__file__))
out = os.path.join(here, "fixtures")

SUBSUMMARY_T = "(a(s(taya{sv}))a{sv})"
SUMMARY_IDX_T = "(a{s(ayaaya{sv})}a{sv})"


def pick(refs):
    """About 20 refs with every layout the scraper reads."""
    by_kind = {
        "eol": lambda md: "eol" in md,
        "eolr": lambda md: "eolr" in md,
        "eds": lambda md: "eds" in md,
        "policy": lambda md: "[Policy " in md.get("xa.data", (0, 0, ""))[2],
        "dconf": lambda md: "[X-DConf]" in md.get("xa.data", (0, 0, ""))[2],
        "usb": lambda md: "[USB Devices]" in md.get("xa.data", (0, 0, ""))[2],
        "env": lambda md: "[Environment]" in md.get("xa.data", (0, 0, ""))[2],
        "system-bus": lambda md: "[System Bus Policy]" in md.get("xa.data", (0, 0, ""))[2],
        "tags": lambda md: "\ntags=" in md.get("xa.data", (0, 0, ""))[2],
        "required-flatpak": lambda md: "required-flatpak=" in md.get("xa.data", (0, 0, ""))[2],
    }
    chosen = []
    names = []
    for i in range(refs.n_children()):
        names.append(refs.get_child_value(i).get_child_value(0).get_string())
    for want in by_kind.values():
        for i, n in enumerate(names):
            if not n.startswith("app/") or not n.endswith("/stable") or i in chosen:
                continue
            md = refs.get_child_value(i).get_child_value(1).get_child_value(2).unpack()
            if want(md):
                chosen.append(i)
                break
    for n in (
        "runtime/org.freedesktop.Platform/x86_64/24.08",
        "runtime/org.gnome.Platform/x86_64/48",
    ):
        if n in names:
            chosen.append(names.index(n))
    for n in names:
        if n.startswith("appstream2/"):
            chosen.append(names.index(n))
            break
    step = max(1, len(names) // 40)
    for i in range(0, len(names), step):
        if len(chosen) >= 20:
            break
        if names[i].startswith("app/") and i not in chosen:
            chosen.append(i)
    return sorted(set(chosen))


def main():
    with open(sys.argv[1], "rb") as f:
        data = gzip.decompress(f.read())
    full = GLib.Variant.new_from_bytes(
        GLib.VariantType.new(SUBSUMMARY_T), GLib.Bytes.new(data), False
    )
    refs = full.get_child_value(0)
    kept = [refs.get_child_value(i) for i in pick(refs)]
    sub_meta = dict(full.get_child_value(1).unpack())
    sub_meta = {k: GLib.Variant("u", v) for k, v in sub_meta.items() if isinstance(v, int)}
    sub_meta["x.title"] = GLib.Variant("s", "Flathub \u2014 \u00e9\u65e5\u672c \U0001f600")
    sub = GLib.Variant.new_tuple(
        GLib.Variant.new_array(GLib.VariantType.new("(s(taya{sv}))"), kept),
        GLib.Variant("a{sv}", sub_meta),
    )
    sub_bytes = sub.get_data_as_bytes().get_data()
    digest = hashlib.sha256(sub_bytes).digest()

    def entry(name, d, history):
        return GLib.Variant(
            "{s(ayaaya{sv})}",
            (name, (d, history, {"x.note": GLib.Variant("s", name)})),
        )

    def fake(name):
        return hashlib.sha256(name.encode()).digest()

    entries = [
        entry("aarch64", fake("aarch64"), [fake("aarch64-1")]),
        entry("floss-x86_64", fake("floss-x86_64"), []),
        entry("verified-x86_64", fake("verified-x86_64"), [fake("v1"), fake("v2")]),
        entry("x86_64", digest, [fake("x86_64-1"), fake("x86_64-2"), fake("x86_64-3")]),
    ]
    meta = {
        "ostree.summary.mode": GLib.Variant("s", "archive-z2"),
        "ostree.summary.tombstone-commits": GLib.Variant("b", False),
        "ostree.summary.indexed-deltas": GLib.Variant("b", True),
        "ostree.summary.last-modified": GLib.Variant("t", 1765996800),
        "ostree.summary.collection-id": GLib.Variant("s", "org.flathub.Stable"),
        "xa.cache-version": GLib.Variant("u", 2),
        "x.nested": GLib.Variant("v", GLib.Variant("(iad)", (-7, [0.5, -2.0]))),
        "x.maybe": GLib.Variant("ms", None),
        "xa.title": GLib.Variant("s", "Flathub \u2014 \u00e9\u65e5\u672c"),
        # every basic type, for the fuzz to mutate
        "x.types": GLib.Variant(
            "(ybnqiuxthdsogmiay)",
            (7, True, -2, 3, -4, 5, -6, 7, 0, 1.5, "\u00fc", "/o/p", "a{sv}", 9, b"\x00\xff"),
        ),
    }
    idx = GLib.Variant.new_tuple(
        GLib.Variant.new_array(GLib.VariantType.new("{s(ayaaya{sv})}"), entries),
        GLib.Variant("a{sv}", meta),
    )
    for name, v in (("subsummary", sub), ("summary.idx", idx)):
        assert v.is_normal_form(), name
        with open(os.path.join(out, name), "wb") as f:
            f.write(v.get_data_as_bytes().get_data())
        print(f"{name}: {v.get_size():d} bytes", file=sys.stderr)
    print("refs:", *(r.get_child_value(0).get_string() for r in kept), sep="\n  ", file=sys.stderr)


if __name__ == "__main__":
    main()
