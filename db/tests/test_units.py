#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for scrape.py (GKeyFile handling, metadata groups, the desktop
index) and gvariant.py's decoder. Offline: the GVariant inputs are the
fixtures in fixtures/ (make_fixtures.py builds them with GLib.Variant).

  python3 -I -B db/tests/test_units.py              # stdlib only
  python3 -I -B db/tests/test_units.py --require-glib   # PyGObject: fail without it

With PyGObject, GLib itself is the oracle as well (the db-units flake check):

* scrape.metadata_to_entry against check_glib.keyfile_entry (GLib's
  GKeyFile, the calls Flatpak makes) on generated metadata full of
  Unicode whitespace and line separators: whatever GLib loads reads the
  same, and whatever GLib refuses is refused;
* gvariant.decode against GLib.Variant on mutations of the fixtures: data
  in normal form decodes to what GLib reads, anything else raises only
  GVariantError.

Without PyGObject, the mutations still must raise only GVariantError.
"""

import argparse
import math
import os
import random
import struct
import sys
import xml.etree.ElementTree as ET

# GKeyFile keeps the translations of the current locale: the C locale, as
# scrape.parse_keyfile (and check_glib.py) assume.
os.environ.pop("LANGUAGE", None)
os.environ["LC_ALL"] = "C"

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(here, ".."))
sys.path.insert(0, here)
import gvariant  # noqa: E402
import scrape  # noqa: E402

FIXTURES = os.path.join(here, "fixtures")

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

# raw values GLib cannot read (g_key_file_get_string / _get_string_list fail)
BAD_VALUES = ["a\\q", "a\\", "\\x41", "a\\;b"]  # the last: only lists take \;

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

# Metadata that scrape.py used to read differently from GLib (and so from
# Flatpak): each was a grant that Flatpak never gives. The expected entries
# are GLib's (the GLib cross-check below asserts that too).
_APP = "[Application]\nname=a.b.C\n"
_NO = {"sessionBus": {}, "systemBus": {}}
GLIB_PARITY_VECTORS = {
    # U+00A0 is no whitespace to GLib: part of the key, which is another key
    "nbsp-before-key": (
        _APP + "[Context]\n\u00a0filesystems=host;\n",
        {"name": "a.b.C", "context": {"\u00a0filesystems": "host;"}, "environment": {}, **_NO},
    ),
    "nbsp-after-key": (
        _APP + "[Context]\nfilesystems\u00a0=host;\n",
        {"name": "a.b.C", "context": {"filesystems\u00a0": "host;"}, "environment": {}, **_NO},
    ),
    # lines end at \n only: the rest is the value of FOO
    "line-separator": (
        _APP + "[Environment]\nFOO=x\u2028[Context]\u2028filesystems=host;\n",
        {
            "name": "a.b.C",
            "context": {},
            "environment": {"FOO": "x\u2028[Context]\u2028filesystems=host;"},
            **_NO,
        },
    ),
    "file-separator": (
        _APP + "[Environment]\nFOO=x\x1c[Context]\x1cfilesystems=host;\n",
        {
            "name": "a.b.C",
            "context": {},
            "environment": {"FOO": "x\x1c[Context]\x1cfilesystems=host;"},
            **_NO,
        },
    ),
    "lone-cr": (
        _APP + "[Environment]\nFOO=x\r[Context]\rfilesystems=host;\n",
        {
            "name": "a.b.C",
            "context": {},
            "environment": {"FOO": "x\r[Context]\rfilesystems=host;"},
            **_NO,
        },
    ),
    # an ideographic space before a group: GLib refuses the whole file
    "ideographic-space-group": (_APP + "\u3000[Context]\nfilesystems=host;\n", None),
    # more of what GLib refuses
    "group-trailing-text": (_APP + "[Context] x\nfilesystems=host;\n", None),
    "group-trailing-vt": (_APP + "[Context]\v\nfilesystems=host;\n", None),
    "key-before-group": ("filesystems=host;\n" + _APP, None),
    "bad-escape": (_APP + "[Context]\nfilesystems=ho\\qst;\n", None),
    "bad-encoding": ("[Application]\nEncoding=latin1\nname=a.b.C\n", None),
    "bad-key-name": (_APP + "[Context]\nfile[x y]=host;\n", None),
    # a \r at the end of the last line stays (no group header there)
    "group-cr-at-end": (_APP + "[Context]\r", None),
}

# The groups metadata_to_entry sorts into fields.
GROUPS_TEXT = """\
[Application]
name=org.example.App
runtime=org.example.Platform/x86_64/1
sdk=org.example.Sdk/x86_64/1
command=app
base=app/org.example.Base/x86_64/1
required-flatpak=1.12.0;
x-custom=yes\\sno

[Context]
shared=network;
devices=dri;
unknown-key=v\\tw

[Session Bus Policy]
org.example.Other=talk

[System Bus Policy]
org.freedesktop.UDisks2=talk

[Policy org.gnome.Software]
hidden=true;false;

[USB Devices]
enumerable-devices=vnd:046d;cls:03:*;
hidden-devices=dev:c52b;

[Extension org.example.App.Locale]
directory=share/runtime/locale
autodelete=true

[Extra Data]
name=blob.tar.gz
checksum=00ff
size=1

[X-DConf]
paths=/org/example/app/

[Build]
built-extensions=a\\qb;

[X-Unknown Group]
key=v\\\\
"""

GROUPS_EXPECT = {
    "name": "org.example.App",
    "runtime": "org.example.Platform/x86_64/1",
    "sdk": "org.example.Sdk/x86_64/1",
    "command": "app",
    "base": "app/org.example.Base/x86_64/1",
    "requiredFlatpak": ["1.12.0"],
    "applicationOther": {"x-custom": "yes no"},
    "context": {"shared": ["network"], "devices": ["dri"], "unknown-key": "v\tw"},
    "sessionBus": {"org.example.Other": "talk"},
    "systemBus": {"org.freedesktop.UDisks2": "talk"},
    "environment": {},
    "policy": {"org.gnome.Software": {"hidden": ["true", "false"]}},
    "usb": {"enumerable-devices": ["vnd:046d", "cls:03:*"], "hidden-devices": ["dev:c52b"]},
    "extensions": {
        "org.example.App.Locale": {"directory": "share/runtime/locale", "autodelete": "true"}
    },
    "extraData": {"name": "blob.tar.gz", "checksum": "00ff", "size": "1"},
    "dconf": {"paths": "/org/example/app/"},
    # [Build] is never read (its invalid escape does not matter)
    "otherGroups": {"X-Unknown Group": {"key": "v\\"}},
}


def try_glib(fails, require):
    try:
        from gi.repository import GLib  # noqa: F401
    except ImportError:
        if require:
            fails.append("PyGObject is not available (--require-glib)")
        else:
            print("# PyGObject not available: skipped the GLib cross-checks")
        return None
    import check_glib  # PyGObject too

    return check_glib


def refused(text):
    """scrape's reading of `text`, or None if it refuses it."""
    try:
        return scrape.metadata_to_entry(text)
    except scrape.KeyfileError:
        return None


def check_keyfile(fails, cg):
    for raw, want in LIST_CASES.items():
        got = scrape.keyfile_list(raw)
        if got != want:
            fails.append(f"keyfile_list({raw!r}) = {got!r}, want {want!r}")
    for raw in BAD_VALUES:
        for fn in (scrape._unescape,) + ((scrape.keyfile_list,) if raw != "a\\;b" else ()):
            try:
                fn(raw)
                fails.append(f"{fn.__name__}({raw!r}) read a value GLib cannot read")
            except scrape.KeyfileError:
                pass
    got = scrape.metadata_to_entry(KEYFILE)
    if got != KEYFILE_EXPECT:
        fails.append(f"metadata_to_entry: {got!r}")
    for name, (text, want) in GLIB_PARITY_VECTORS.items():
        got = refused(text)
        if got != want:
            fails.append(f"vector {name}: scrape reads {got!r}, want {want!r}")
    got = scrape.metadata_to_entry(GROUPS_TEXT)
    if got != GROUPS_EXPECT:
        for k in sorted(set(got) | set(GROUPS_EXPECT)):
            if got.get(k) != GROUPS_EXPECT.get(k):
                fails.append(f"groups: {k}: {got.get(k)!r}, want {GROUPS_EXPECT.get(k)!r}")
    if cg is None:
        return
    from gi.repository import GLib

    for raw, want in LIST_CASES.items():
        kf = GLib.KeyFile()
        txt = f"[G]\nk={raw}\n"
        kf.load_from_data(txt, len(txt.encode()), GLib.KeyFileFlags.NONE)
        g = list(kf.get_string_list("G", "k"))
        if g != want:
            fails.append(f"GLib disagrees with test table for {raw!r}: {g!r}")
    for name, (text, want) in [
        ("KEYFILE", (KEYFILE, KEYFILE_EXPECT)),
        ("GROUPS", (GROUPS_TEXT, GROUPS_EXPECT)),
        *GLIB_PARITY_VECTORS.items(),
    ]:
        try:
            g = cg.keyfile_entry(text)
        except GLib.Error:
            g = None
        if g != want:
            fails.append(f"GLib disagrees with the expectation of {name}: {g!r}")
    print(f"# keyfile cases cross-checked against GLib {GLib.MAJOR_VERSION}.{GLib.MINOR_VERSION}")


# ------------------------------------------------------------ generated metadata

# Whitespace to GLib or to Python but not both, line and paragraph
# separators, and characters str.splitlines() splits at.
ODD = [
    " ",
    "\t",
    "\v",
    "\f",
    "\r",
    "\x1c",
    "\x1d",
    "\x1e",
    "\x85",
    "\u00a0",
    "\u1680",
    "\u2003",
    "\u200b",
    "\u2028",
    "\u2029",
    "\u3000",
    "\ufeff",
]
SEPARATORS = (
    ["\n"] * 30
    + ["\r\n"] * 5
    + ["\r", "\x1c", "\x1d", "\x1e", "\x85", "\u2028", "\u2029", "\v", "\f"]
)
GROUP_NAMES = [
    "Application",
    "Context",
    "Environment",
    "Session Bus Policy",
    "System Bus Policy",
    "Policy org.x",
    "USB Devices",
    "Extension org.x.Debug",
    "Extra Data",
    "X-DConf",
    "Build",
    "X-Other",
    "",
    "a[b",
    "a\x01b",
]
KEYS = [
    "filesystems",
    "shared",
    "sockets",
    "devices",
    "persistent",
    "FOO",
    "name",
    "runtime",
    "command",
    "tags",
    "Encoding",
    "org.example.Bus",
    "name[C]",
    "name[de]",
    "name[]",
    "a b",
    # the last five are names GLib refuses
    "a[b",
    "k]",
    "x[a b]",
    "x[de]y",
    " lead",
]
VALUES = [
    "host;",
    "home;xdg-download/x:ro;",
    "network;ipc;",
    "a\\;b;c",
    "\\s\\n\\t\\r\\\\",
    "[Context]",
    "x=y;",
    "UTF-8",
    "",
    "talk",
    "true",
    # the last ones GLib cannot read, or refuses as an Encoding
    "bad\\q",
    "end\\",
    "latin1",
]


def gen_keyfile(rng):
    def odd():
        return rng.choice(ODD) if rng.random() < 0.12 else ""

    def some(good, bad):
        return rng.choice(bad if rng.random() < 0.1 else good)

    lines = []
    for _ in range(rng.randint(1, 9)):
        r = rng.random()
        if r < 0.3:
            name = some(GROUP_NAMES[:-3], GROUP_NAMES[-3:])
            line = odd() + "[" + odd() + name + odd() + "]" + rng.choice(["", "", " ", "\t", odd()])
        elif r < 0.9:
            key, value = some(KEYS[:-5], KEYS[-5:]), some(VALUES[:-3], VALUES[-3:])
            line = odd() + key + odd() + "=" + odd() + value + odd()
            if rng.random() < 0.15:
                line += rng.choice(SEPARATORS[35:]) + rng.choice(["[Context]", "filesystems=host;"])
        elif r < 0.95:
            line = odd() + "# " + rng.choice(VALUES)
        else:
            line = odd() + rng.choice(["", "x", "=x", "[x"])
        lines.append(line)
    out = "[Application]\n" if rng.random() < 0.9 else ""  # mostly files GLib loads
    for line in lines:
        out += line + rng.choice(SEPARATORS)
    if rng.random() < 0.2:
        out = out[:-1]
    return out


def check_keyfile_glib(fails, cg, n):
    """scrape.metadata_to_entry reads what GLib reads (check_glib.keyfile_entry:
    g_key_file_load_from_data, _get_string, _get_string_list), on generated
    metadata, and refuses what GLib refuses."""
    if cg is None:
        return
    from gi.repository import GLib

    rng = random.Random(1234)
    stats = {"same": 0, "both refuse": 0, "non-ASCII locale": 0}
    bad = 0
    for _ in range(n):
        text = gen_keyfile(rng)
        try:
            want = cg.keyfile_entry(text)
        except GLib.Error:
            want = None
        try:
            got = scrape.metadata_to_entry(text)
        except scrape.KeyfileError as e:
            got = None
            if want is not None and "locale outside ASCII" in str(e):
                stats["non-ASCII locale"] += 1  # refused, failing closed
                continue
        if got == want:
            stats["same" if want is not None else "both refuse"] += 1
            continue
        bad += 1
        if bad <= 5:
            fails.append(
                f"keyfile differs from GLib on {text!r}:\n  scrape {got!r}\n  GLib   {want!r}"
            )
    if bad > 5:
        fails.append(f"... {bad - 5:d} more keyfiles differ from GLib")
    print(f"# keyfile differential ({n:d} generated files) against GLib: {stats}")


# ------------------------------------------------------------ desktop index

APPSTREAM = b"""<?xml version="1.0" encoding="UTF-8"?>
<components version="0.16" origin="flathub">
  <component type="desktop-application">
    <id>org.example.Editor</id>
    <name>Editor</name>
    <name xml:lang="de">Bearbeiter</name>
    <summary>Edit text</summary>
    <project_license>GPL-3.0-or-later</project_license>
    <launchable type="desktop-id">org.example.Editor.desktop</launchable>
    <launchable type="desktop-id">editor.desktop</launchable>
    <launchable type="service">ignored.service</launchable>
    <provides><id>old-editor.desktop</id><binary>editor</binary><binary>editor</binary></provides>
    <url type="homepage">https://example.org/editor</url>
    <url type="homepage">https://example.org/second</url>
    <bundle type="flatpak">app/org.example.Editor/x86_64/stable</bundle>
  </component>
  <component type="desktop-application">
    <id>editor.desktop</id>
    <name>Other editor</name>
    <launchable type="desktop-id">editor.desktop</launchable>
    <provides><binary>editor</binary></provides>
    <bundle type="flatpak">app/org.other.Editor/x86_64/stable</bundle>
  </component>
  <component type="desktop-application">
    <id>shared.desktop</id>
    <launchable type="desktop-id">shared.desktop</launchable>
    <bundle type="flatpak">app/org.a.A/x86_64/stable</bundle>
  </component>
  <component type="desktop-application">
    <id>shared.desktop</id>
    <launchable type="desktop-id">shared.desktop</launchable>
    <bundle type="flatpak">app/org.b.B/x86_64/stable</bundle>
  </component>
  <component type="runtime">
    <id>org.example.Platform</id>
    <bundle type="flatpak">runtime/org.example.Platform/x86_64/1</bundle>
  </component>
  <component type="desktop-application">
    <id>org.snap.Thing</id>
    <bundle type="snap">app/org.snap.Thing/x86_64/stable</bundle>
  </component>
</components>
"""


def check_desktop_index(fails):
    idx = scrape.build_desktop_index(APPSTREAM, {"org.example.Editor", "org.a.A"})
    expect = {
        "byDesktopId": {
            # the app's own id wins a key another app claims too
            "editor.desktop": None,
            "old-editor.desktop": "org.example.Editor",
            "org.a.A.desktop": "org.a.A",
            "org.b.B.desktop": "org.b.B",
            "org.example.Editor.desktop": "org.example.Editor",
            "org.other.Editor.desktop": "org.other.Editor",
        },
        "byMetainfoId": {
            "editor.desktop": "org.other.Editor",
            "old-editor.desktop": "org.example.Editor",
            "org.example.Editor": "org.example.Editor",
        },
        "byBinary": {"editor": ["org.example.Editor", "org.other.Editor"]},
    }
    by_desktop = {k: v for k, v in expect["byDesktopId"].items() if v is not None}
    if idx["byDesktopId"] != by_desktop:
        fails.append(f"desktop index byDesktopId: {idx['byDesktopId']!r}")
    for k in ("byMetainfoId", "byBinary"):
        if idx[k] != expect[k]:
            fails.append(f"desktop index {k}: {idx[k]!r}")
    # ambiguous keys: listed, and only resolved to an app whose own id it is
    want_conflicts = {
        "desktopId:editor.desktop": {
            "candidates": ["org.example.Editor", "org.other.Editor"],
            "resolvedTo": None,
        },
        "desktopId:shared.desktop": {"candidates": ["org.a.A", "org.b.B"], "resolvedTo": None},
        "metainfoId:shared.desktop": {"candidates": ["org.a.A", "org.b.B"], "resolvedTo": None},
    }
    if idx["conflicts"] != want_conflicts:
        fails.append(f"desktop index conflicts: {idx['conflicts']!r}")
    if "shared.desktop" in idx["byDesktopId"] or "shared.desktop" in idx["byMetainfoId"]:
        fails.append("an ambiguous foreign desktop id was mapped to an app")
    ed = idx["apps"].get("org.example.Editor", {})
    want_ed = {
        "metainfoId": "org.example.Editor",
        "type": "desktop-application",
        "name": "Editor",
        "summary": "Edit text",
        "desktopIds": ["editor.desktop", "org.example.Editor.desktop"],
        "providesIds": ["old-editor.desktop"],
        "binaries": ["editor"],
        "homepage": "https://example.org/editor",
        "license": "GPL-3.0-or-later",
        "inFlathubPermissions": True,
    }
    if ed != want_ed:
        fails.append(f"desktop index app record: {ed!r}")
    if set(idx["apps"]) != {"org.example.Editor", "org.other.Editor", "org.a.A", "org.b.B"}:
        fails.append(f"desktop index apps (no runtimes, no other bundles): {sorted(idx['apps'])}")
    if idx["apps"]["org.b.B"].get("inFlathubPermissions") is not False:
        fails.append("an app without permissions is marked as in the database")
    for bad in (b"", b"<components><component>", b"<?xml version='1.0'?><a></b>"):
        try:
            scrape.build_desktop_index(bad, set())
            fails.append(f"malformed appstream {bad!r} was accepted")
        except ET.ParseError:
            pass


# ------------------------------------------------------------ GVariant


def from_glib(v):
    """A GLib.Variant as gvariant.decode returns it."""
    t = v.get_type_string()
    c = t[0]
    if c in "sog":
        return v.get_string()
    if c == "v":
        inner = v.get_variant()
        return (inner.get_type_string(), from_glib(inner))
    if c == "m":
        return from_glib(v.get_child_value(0)) if v.n_children() else None
    if t == "ay":
        return bytes(v.get_data_as_bytes().get_data())
    if c == "a" and t[1] == "{":
        out = {}
        for i in range(v.n_children()):
            e = v.get_child_value(i)
            out[from_glib(e.get_child_value(0))] = from_glib(e.get_child_value(1))
        return out
    if c in "a(":
        items = [from_glib(v.get_child_value(i)) for i in range(v.n_children())]
        return items if c == "a" else tuple(items)
    if c == "{":
        return (from_glib(v.get_child_value(0)), from_glib(v.get_child_value(1)))
    return v.unpack()  # b y n q i u x t h d


def same(a, b):
    """==, with NaN equal to NaN (decoded doubles)."""
    if isinstance(a, float) and isinstance(b, float):
        return a == b or (math.isnan(a) and math.isnan(b))
    if type(a) is not type(b):
        return False
    if isinstance(a, dict):
        return len(a) == len(b) and all(
            same(ka, kb) and same(va, vb)
            for (ka, va), (kb, vb) in zip(a.items(), b.items(), strict=True)
        )
    if isinstance(a, (list, tuple)):
        return len(a) == len(b) and all(same(x, y) for x, y in zip(a, b, strict=True))
    return a == b


def mutate(rng, data, i):
    b = bytearray(data)
    mode = i % 4
    if mode == 0:
        for _ in range(rng.randint(1, 8)):
            b[rng.randrange(len(b))] = rng.randrange(256)
    elif mode == 1:
        b = b[: rng.randrange(len(b))]
    elif mode == 2:
        p = rng.randrange(len(b))
        b[p:p] = bytes(rng.randrange(256) for _ in range(rng.randint(1, 16)))
    else:
        # the framing offsets and the variants' type strings sit at the ends
        # (of the file and of each variant): bytes of type strings there
        for _ in range(rng.randint(1, 3)):
            if rng.random() < 0.5:
                p = len(b) - 1 - min(len(b) - 1, int(rng.expovariate(1 / 24)))
            else:
                p = rng.randrange(len(b))
            b[p] = rng.choice(TYPE_CHARS) if rng.random() < 0.5 else rng.randrange(256)
    return bytes(b)


TYPE_CHARS = b"bynqiuxthdsogvam(){}\0"


def check_gvariant(fails, inputs, n, glib):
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
        # a variant whose type string ends early
        ("v", b"\0("),
        ("v", b"\0a"),
        ("v", b"\0{s"),
        # strings GLib treats as non-normal (it reads them as ""): bytes that
        # are not UTF-8, or a NUL before the end. Not replaced or cut: a
        # metadata text with U+FFFD for a bad byte still grants what it lists
        ("s", b"a\xffb\0"),
        ("s", b"\xed\xa0\x80\0"),
        ("as", b"[Context]\nfilesystems=host;\n#\xff\0\x1f"),
        ("s", b"a\0b\0"),
    ):
        try:
            gvariant.decode(sig, data)
            fails.append(f"decode({sig}, {data!r}) accepted malformed data")
        except gvariant.GVariantError:
            pass
        except Exception as e:  # noqa: BLE001
            fails.append(f"decode({sig}, {data!r}) raised {type(e).__name__}")

    if glib is not None:
        from gi.repository import GLib

        def oracle(sig, data):
            v = GLib.Variant.new_from_bytes(GLib.VariantType.new(sig), GLib.Bytes.new(data), False)
            return from_glib(v) if v.is_normal_form() else gvariant.GVariantError

    for name, sig, data in inputs:
        pristine = gvariant.decode(sig, data)  # must decode
        if glib is not None and not same(pristine, oracle(sig, data)):
            fails.append(f"{name}: decode differs from GLib")
        rng = random.Random(42)
        outcome = {"normal, same as GLib": 0, "decoded": 0, "GVariantError": 0}
        for i in range(n):
            b = mutate(rng, data, i)
            want = oracle(sig, b) if glib is not None else None
            try:
                got = gvariant.decode(sig, b)
            except gvariant.GVariantError:
                got = gvariant.GVariantError
            except Exception as e:  # noqa: BLE001
                fails.append(f"{name}: decode raised {type(e).__name__}: {e} on {b.hex()}")
                continue
            if want is None or want is gvariant.GVariantError:
                outcome["GVariantError" if got is gvariant.GVariantError else "decoded"] += 1
            elif same(got, want):
                outcome["normal, same as GLib"] += 1
            else:
                fails.append(f"{name}: normal-form data decodes differently from GLib: {b.hex()}")
        print(f"# gvariant fuzz ({n:d} mutations of {name}): {outcome}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--summary-idx", help="also fuzz this summary.idx (e.g. Flathub's current one)")
    ap.add_argument("--fuzz", type=int, default=3000, help="mutations per GVariant input")
    ap.add_argument("--keyfiles", type=int, default=4000, help="generated metadata files")
    ap.add_argument("--require-glib", action="store_true", help="fail without PyGObject")
    args = ap.parse_args()
    fails = []
    cg = try_glib(fails, args.require_glib)
    check_keyfile(fails, cg)
    check_keyfile_glib(fails, cg, args.keyfiles)
    check_desktop_index(fails)
    inputs = []
    for name, sig in (("summary.idx", scrape.SUMMARY_IDX_T), ("subsummary", scrape.SUMMARY_T)):
        with open(os.path.join(FIXTURES, name), "rb") as f:
            inputs.append((name, sig, f.read()))
    if args.summary_idx:
        with open(args.summary_idx, "rb") as f:
            inputs.append((args.summary_idx, scrape.SUMMARY_IDX_T, f.read()))
    check_gvariant(fails, inputs, args.fuzz, cg)
    # the fixtures through the scraper's own readers
    idx, _meta = gvariant.decode(scrape.SUMMARY_IDX_T, inputs[0][2])
    if len(idx) < 3 or len({d for d, _h, _m in idx.values()}) != len(idx):
        fails.append("summary.idx fixture: expected several subsummaries")
    refs, smeta = gvariant.decode(scrape.SUMMARY_T, inputs[1][2])
    apps = 0
    for ref, _csum, _md, text in scrape.iter_ref_metadata(refs, smeta):
        if ref.startswith("app/"):
            apps += 1
            e = scrape.metadata_to_entry(text)
            if e.get("name") != ref.split("/")[1]:
                fails.append(f"subsummary fixture {ref}: name {e.get('name')!r}")
    if apps < 15:
        fails.append(f"subsummary fixture: only {apps:d} apps")
    for f in fails:
        print("FAIL", f)
    print(f"# unit tests: {len(fails):d} failures")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
