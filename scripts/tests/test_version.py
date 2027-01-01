#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for scripts/version.py (the project version and its copies).

  python3 -I -B scripts/tests/test_version.py

Each test builds a small tree in a temporary directory; nothing reads the
repository's own files.
"""

import importlib.util
import os
import tempfile
import unittest
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("version", os.path.join(HERE, "..", "version.py"))
version = importlib.util.module_from_spec(spec)
spec.loader.exec_module(version)

LOCK = """\
[[package]]
name = "libc"
version = "0.2.0"

[[package]]
name = "flatnix"
version = "{v}"
dependencies = [
 "libc",
]
"""

TREE = {
    "VERSION": "{v}\n",
    "launcher/Cargo.toml": (
        # a header line before [package] (split, so that `reuse lint` does not read it)
        "# SPDX-"
        'License-Identifier: GPL-3.0-or-later\n[package]\nname = "flatnix"\n'
        'version = "{v}"\nedition = "2021"\n\n[dependencies]\nserde = {{ version = "1" }}\n'
    ),
    "launcher/Cargo.lock": LOCK,
    "launcher/fuzz/Cargo.lock": LOCK + '\n[[package]]\nname = "flatnix-fuzz"\nversion = "0.0.0"\n',
    "lib/mkprofile/flatnix_mkprofile/__init__.py": '"""doc"""\n\nVERSION = "{v}"\n',
    "migrate/flatnix_migrate.py": 'import os\n\nVERSION = "{v}"\nGLIB_VERSION = "2.0"\n',
    "docs/configuration.md": 'url = "https://github.com/o/flatnix/archive/v{v}.tar.gz";\n',
    # these name the release line
    "README.md": "## Status\n\nflatnix is at version {line}. Options may change.\n",
    "SECURITY.md": "line, currently {line} (`release-{line}.x`). Older lines\n",
    "docs/comparison.md": "| | flatnix |\n| Maturity | {line}, first release 2026 | since 2022 |\n",
    "docs/faq.md": "\nflatnix is at version {line} and most\n",
    "docs/flatpak-comparison.md": "\n| maturity and review | long | {line}, first release 2026 |\n",
    "docs/releasing.md": (
        "\nflatnix is at version {line}. The first release was `v0.1.0`.\n"
        "|---|---|---|\n| {line} | `release-{line}.x` | fixes |\n"
    ),
}


def text_of(rel, v):
    return TREE[rel].format(v=v, line=v.rpartition(".")[0])


class Version(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.write("0.1.0")

    def tearDown(self):
        self._tmp.cleanup()

    def write(self, v, only=None):
        for rel in TREE:
            if only is None or rel == only:
                p = self.root / rel
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(text_of(rel, v))

    def read(self, rel):
        return (self.root / rel).read_text()

    def test_every_copy_is_listed(self):
        self.assertEqual(
            sorted({rel for rel, _ in version.COPIES + version.LINES}),
            sorted(r for r in TREE if r != "VERSION"),
        )

    def test_matching_tree_passes(self):
        self.assertEqual([], version.check(self.root))

    def test_each_differing_copy_fails(self):
        for rel in TREE:
            if rel == "VERSION":
                continue
            with self.subTest(rel=rel):
                self.write("0.1.0")
                self.write("0.2.0", only=rel)
                errors = version.check(self.root)
                listed = [r for r, _ in version.COPIES + version.LINES if r == rel]
                self.assertEqual(len(listed), len(errors), errors)
                self.assertTrue(all(e.startswith(rel + ":") for e in errors), errors)

    def test_a_patch_release_leaves_the_lines(self):
        self.write("0.1.9", only="VERSION")
        self.assertEqual(len(version.COPIES), len(version.check(self.root)))

    def test_version_file_differs(self):
        self.write("0.2.0", only="VERSION")
        self.assertEqual(len(version.COPIES + version.LINES), len(version.check(self.root)))

    def test_bad_version_file(self):
        for text in ["0.1\n", "0.1.0", "v0.1.0\n", "0.1.0\n0.2.0\n", "01.1.0\n", ""]:
            with self.subTest(text=text):
                (self.root / "VERSION").write_text(text)
                self.assertEqual(1, len(version.check(self.root)))
        (self.root / "VERSION").unlink()
        self.assertEqual(1, len(version.check(self.root)))

    def test_missing_or_duplicate_copy(self):
        (self.root / "migrate/flatnix_migrate.py").write_text("VERSIONS = 1\n")
        self.assertIn("0 copies", version.check(self.root)[0])
        self.write("0.1.0")
        p = self.root / "launcher/Cargo.lock"
        p.write_text(p.read_text() * 2)
        self.assertIn("2 copies", version.check(self.root)[0])

    def test_set_writes_every_copy_and_nothing_else(self):
        version.set_version(self.root, "1.2.3")
        self.assertEqual([], version.check(self.root))
        for rel in TREE:
            self.assertEqual(text_of(rel, "1.2.3"), self.read(rel))

    def test_set_refuses_a_bad_version_or_tree(self):
        with self.assertRaises(SystemExit):
            version.set_version(self.root, "1.2")
        (self.root / "migrate/flatnix_migrate.py").write_text("x = 1\n")
        with self.assertRaises(SystemExit):
            version.set_version(self.root, "1.2.3")
        # nothing was written
        self.assertEqual("0.1.0\n", self.read("VERSION"))
        self.assertIn('version = "0.1.0"', self.read("launcher/Cargo.toml"))


if __name__ == "__main__":
    unittest.main()
