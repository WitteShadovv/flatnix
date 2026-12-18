#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""flatnix-mkprofile's path character check against GLib.

Flatpak refuses a path with a character for which g_unichar_isgraph() is
false, unless it is a space (flatpak_validate_path_characters, "Non-graphical
character"): controls, but also format characters, other space separators
and unassigned code points. context.validate_path_characters must refuse
exactly those, in finish-args (--filesystem, --persist) and in a database
entry's filesystems and persistent lists.

  python3 -I -B lib/tests/test_pathchars.py [path to lib/mkprofile] [--require-glib]

With PyGObject (libglib loaded), every code point is compared with libglib's
g_unichar_isgraph(); --require-glib fails the run without it (the flake
check). A newer GLib (Unicode version) fails this until
scripts/gen-unichar-graph is rerun.
"""

import ctypes
import os
import sys
import unittest

REQUIRE_GLIB = "--require-glib" in sys.argv
_paths = [a for a in sys.argv[1:] if not a.startswith("--")]
sys.argv[1:] = []
sys.path.insert(
    0, _paths[0] if _paths else os.path.join(os.path.dirname(__file__), "..", "mkprofile")
)

from flatnix_mkprofile import context as C  # noqa: E402
from flatnix_mkprofile import unichar  # noqa: E402

# What real Flatpak refuses ("Non-graphical character"). The first seven
# passed before the check used GLib's tables; the controls were refused
# already, but no test had shown it.
NOT_GRAPH = [
    "\u00a0",  # no-break space (Zs)
    "\u00ad",  # soft hyphen (Cf)
    "\u200b",  # zero-width space (Cf)
    "\u202e",  # right-to-left override (Cf)
    "\ufeff",  # zero-width no-break space (Cf)
    "\u3000",  # ideographic space (Zs)
    "\u0378",  # unassigned
    "\U000e0001",  # language tag (Cf)
    "\x01",  # C0 controls
    "\x1f",
    "\x7f",  # DEL
    "\x85",  # C1 controls
    "\x9f",
    "\ud800",  # a surrogate (not UTF-8; surrogateescape)
]
GRAPH = [
    "/a b",
    "~/Dokumente/\u00dcbung",
    "/srv/\u65e5\u672c\u8a9e",
    "/x/\U0001f600",
    "/\u2028",
    "/\ue000",
]


def libglib():
    """libglib-2.0 as PyGObject loaded it, or None."""
    try:
        from gi.repository import GLib  # noqa: F401
    except ImportError:
        return None
    with open("/proc/self/maps") as f:
        for line in f:
            path = line.split()[-1]
            if os.path.basename(path).startswith("libglib-2.0.so"):
                lib = ctypes.CDLL(path)
                lib.g_unichar_isgraph.argtypes = [ctypes.c_uint32]
                lib.glib_minor_version  # noqa: B018 (it is GLib)
                return lib
    return None


class PathCharacters(unittest.TestCase):
    def refused(self, path):
        with self.assertRaises(C.ContextError) as cm:
            C.validate_path_characters(path)
        self.assertIn("Non-graphical character", str(cm.exception))

    def test_not_graph_refused(self):
        for c in NOT_GRAPH:
            with self.subTest(c=hex(ord(c))):
                self.refused(f"/home/u/a{c}b")

    def test_graph_and_space_pass(self):
        for p in GRAPH:
            C.validate_path_characters(p)

    def test_finish_args(self):
        for c in NOT_GRAPH[:-1]:
            for opt in ("--filesystem", "--nofilesystem", "--persist"):
                with self.subTest(c=hex(ord(c)), opt=opt):
                    with self.assertRaises(C.ContextError) as cm:
                        C.parse_finish_args([f"{opt}=~/a{c}b"], refuse=False)
                    self.assertIn("Non-graphical character", str(cm.exception))

    def test_db_entry_lists(self):
        for c in NOT_GRAPH[:-1]:
            dropped = []
            ctx = C.load_db_entry(
                {"context": {"filesystems": [f"xdg-download/a{c}b"], "persistent": [f".a{c}b"]}},
                dropped,
            )
            with self.subTest(c=hex(ord(c))):
                self.assertEqual(
                    sorted((d["kind"], "Non-graphical character" in d["reason"]) for d in dropped),
                    [("filesystem", True), ("persistent", True)],
                )
                self.assertFalse(ctx.persistent)
                self.assertFalse(any(c in fs for fs in ctx.filesystems))

    def test_every_code_point_is_glib_isgraph(self):
        g = libglib()
        if g is None:
            if REQUIRE_GLIB:
                self.fail("PyGObject/libglib is not available (--require-glib)")
            self.skipTest("no PyGObject: libglib not loaded")
        isgraph = g.g_unichar_isgraph
        graph, runs = [], []
        for cp in range(0x110000):
            if isgraph(cp):
                graph.append(chr(cp))
            elif runs and runs[-1][1] == cp - 1:
                runs[-1][1] = cp
            else:
                runs.append([cp, cp])
        # the table is GLib's, range for range
        self.assertEqual(
            [tuple(r) for r in runs],
            list(unichar._NOT_GRAPH),
            f"the code points differ from this GLib (tables from {unichar.GLIB_VERSION}; "
            "rerun scripts/gen-unichar-graph)",
        )
        # the check itself: every graphic character passes, and each run of
        # the others is refused at both ends and in the middle
        C.validate_path_characters(" " + "".join(graph))
        for lo, hi in runs:
            for cp in {lo, (lo + hi) // 2, hi}:
                if cp != 0x20 and not 0xD800 <= cp <= 0xDFFF:
                    with self.subTest(cp=hex(cp)):
                        self.refused(chr(cp))


if __name__ == "__main__":
    unittest.main(verbosity=1)
