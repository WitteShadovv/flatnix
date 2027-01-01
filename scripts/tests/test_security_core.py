#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for scripts/security-core.py: the page's tables, the check
of the list against the tree, and the line counters.

  python3 -I -B scripts/tests/test_security_core.py

Nothing reads the repository's own files: each case gives its page as a
string and its tree as a list.
"""

import importlib.util
import os
import textwrap
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location(
    "security_core", os.path.join(HERE, "..", "security-core.py")
)
core = importlib.util.module_from_spec(spec)
spec.loader.exec_module(core)

PAGE = textwrap.dedent(
    """\
    # Core

    <!-- security-core: sizes -->
    | Area | Lines of code |
    |---|---|
    | Launcher | about 1,000 |
    | **Total** | about 1,000 |
    <!-- security-core: end -->

    <!-- security-core: core Launcher -->
    | File | What it decides |
    |---|---|
    | `launcher/src/a.rs` | a |
    | `launcher/src/b.rs` | b |
    <!-- security-core: end -->

    | `launcher/src/ignored.rs` | not between markers |

    <!-- security-core: outside -->
    This table lists 1 files.

    | File | Why |
    |---|---|
    | `launcher/src/c.rs` | c |
    <!-- security-core: end -->
    """
)
TREE = ["launcher/src/a.rs", "launcher/src/b.rs", "launcher/src/c.rs"]
MEASURED = {"launcher/src/a.rs": 600, "launcher/src/b.rs": 400}


class Page(unittest.TestCase):
    def test_tables(self):
        c, outside, sizes, uncounted, counts = core.parse_doc(PAGE)
        self.assertEqual(uncounted, [])
        self.assertEqual(c, {"Launcher": ["launcher/src/a.rs", "launcher/src/b.rs"]})
        self.assertEqual(outside, ["launcher/src/c.rs"])
        self.assertEqual(sizes, {"Launcher": 1000, "Total": 1000})
        self.assertEqual(counts, {"outside": 1})

    def test_unclosed_marker(self):
        with self.assertRaises(ValueError):
            core.parse_doc("<!-- security-core: core X -->\n| `a` | b |\n")

    def test_second_number_of_files(self):
        line = "This table lists 1 files.\n"
        with self.assertRaises(ValueError):
            core.parse_doc(PAGE.replace(line, line + "This table lists 2 files.\n"))

    def test_no_core(self):
        with self.assertRaises(ValueError):
            core.parse_doc("<!-- security-core: outside -->\n<!-- security-core: end -->\n")


class Check(unittest.TestCase):
    def run_check(self, page=PAGE, tree=TREE, measured=MEASURED):
        c, outside, sizes, uncounted, counts = core.parse_doc(page)
        return core.check(c, outside, sizes, measured, tree, uncounted, counts)

    def test_agrees(self):
        self.assertEqual(self.run_check(), [])

    def test_new_file_not_listed(self):
        errors = self.run_check(tree=TREE + ["launcher/src/new.rs"])
        self.assertEqual(len(errors), 1)
        self.assertIn("launcher/src/new.rs: not listed", errors[0])

    def test_listed_file_missing(self):
        errors = self.run_check(tree=TREE[1:])
        self.assertTrue(any("launcher/src/a.rs: listed, but no such" in e for e in errors), errors)

    def test_listed_twice(self):
        page = PAGE.replace(
            "| `launcher/src/c.rs` | c |",
            "| `launcher/src/c.rs` | c |\n| `launcher/src/a.rs` | again |",
        )
        self.assertTrue(any("listed twice" in e for e in self.run_check(page=page)))

    def test_size_drift(self):
        # within the tolerance: no error; far off: one per area and total
        self.assertEqual(
            self.run_check(measured={"launcher/src/a.rs": 700, "launcher/src/b.rs": 400}), []
        )
        errors = self.run_check(measured={"launcher/src/a.rs": 3000, "launcher/src/b.rs": 400})
        self.assertEqual(len(errors), 2, errors)
        self.assertTrue(all("update the page" in e for e in errors))

    def test_new_file_listed(self):
        # a small new core file needs its line in the list and no new size
        page = PAGE.replace(
            "| `launcher/src/b.rs` | b |",
            "| `launcher/src/b.rs` | b |\n| `launcher/src/new.rs` | new |",
        )
        measured = {**MEASURED, "launcher/src/new.rs": 50}
        tree = TREE + ["launcher/src/new.rs"]
        self.assertEqual(self.run_check(page=page, tree=tree, measured=measured), [])

    def test_move_out_of_the_core(self):
        # a file small enough that the sizes still fit without it
        row = "| `launcher/src/b.rs` | b |\n"
        outside = "| `launcher/src/c.rs` | c |\n"
        page = PAGE.replace(row, "").replace(outside, outside + row)
        measured = {"launcher/src/a.rs": 950, "launcher/src/b.rs": 50}
        self.assertEqual(self.run_check(measured=measured), [])
        errors = self.run_check(page=page, measured=measured)
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("outside: says 1 files, the table lists 2", errors[0])
        # with the number corrected, the move is a visible decision
        page = page.replace("This table lists 1 files.", "This table lists 2 files.")
        self.assertEqual(self.run_check(page=page, measured=measured), [])

    def test_no_number_of_files(self):
        page = PAGE.replace("This table lists 1 files.\n", "")
        errors = self.run_check(page=page)
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("outside: says 0 files", errors[0])

    def test_row_with_a_file_count(self):
        # the old form of a row, as a merge can bring it back, is not read
        page = PAGE.replace("| Launcher | about", "| Launcher | 2 | about")
        self.assertTrue(any("no row for `Launcher`" in e for e in self.run_check(page=page)))

    def test_missing_size_row(self):
        page = PAGE.replace("| **Total** | about 1,000 |\n", "")
        self.assertTrue(any("no row for `Total`" in e for e in self.run_check(page=page)))


class Uncounted(unittest.TestCase):
    PAGE = PAGE + textwrap.dedent(
        """\
        <!-- security-core: uncounted -->
        This table lists 1 files.

        | File | What it decides |
        |---|---|
        | `db/grants.json` | generated grants |
        <!-- security-core: end -->
        """
    )
    TREE = TREE + ["db/grants.json"]

    def test_parsed_apart_from_the_core(self):
        c, _outside, _sizes, uncounted, _counts = core.parse_doc(self.PAGE)
        self.assertEqual(uncounted, ["db/grants.json"])
        self.assertNotIn("db/grants.json", [p for ps in c.values() for p in ps])

    def test_listed_and_not_counted(self):
        c, outside, sizes, uncounted, counts = core.parse_doc(self.PAGE)
        # the sizes stay those of PAGE: an uncounted file adds no lines
        self.assertEqual(core.check(c, outside, sizes, MEASURED, self.TREE, uncounted, counts), [])

    def test_move_out_of_the_sizes(self):
        row = "| `launcher/src/b.rs` | b |\n"
        generated = "| `db/grants.json` | generated grants |\n"
        page = self.PAGE.replace(row, "").replace(generated, generated + row)
        c, outside, sizes, uncounted, counts = core.parse_doc(page)
        errors = core.check(
            c, outside, sizes, {"launcher/src/a.rs": 950}, self.TREE, uncounted, counts
        )
        self.assertEqual(len(errors), 1, errors)
        self.assertIn("uncounted: says 1 files, the table lists 2", errors[0])

    def test_unlisted_without_the_table(self):
        c, outside, sizes, uncounted, counts = core.parse_doc(PAGE)
        errors = core.check(c, outside, sizes, MEASURED, self.TREE, uncounted, counts)
        self.assertTrue(any("db/grants.json: not listed" in e for e in errors), errors)

    def test_missing(self):
        c, outside, sizes, uncounted, counts = core.parse_doc(self.PAGE)
        errors = core.check(c, outside, sizes, MEASURED, TREE, uncounted, counts)
        self.assertTrue(any("db/grants.json: listed, but no such" in e for e in errors), errors)


class Files(unittest.TestCase):
    def test_watched(self):
        # the Flathub database and its scraper decide grants: watched
        for path in (
            "db/scrape.py",
            "db/default.nix",
            "db/desktop-id-index.json",
            "db/flathub.gpg",
            "lib/data/x.toml",
            "lib/x.awk",
            "launcher/src/run/mod.rs",
        ):
            self.assertTrue(core.watched(path), path)
        for path in (
            "db/README.md",
            "db/.gitignore",
            "db/tests/test_units.py",
            "seccomp/COPYING.LGPL-2.1",
            "launcher/src/run/refusal_tests.rs",
            "scripts/security-core.py",
            "docs/security-core.md",
        ):
            self.assertFalse(core.watched(path), path)

    def test_tests_are_not_code(self):
        for path in (
            "launcher/src/run/refusal_tests.rs",
            "launcher/src/context/tests.rs",
            "launcher/src/context/tests_limits.rs",
            "lib/tests/test_mkprofile.py",
            "seccomp/tests/golden.nix",
            "launcher/fuzz/fuzz_targets/x.rs",
        ):
            self.assertTrue(core.TEST_FILE.search(path), path)
        for path in (
            "launcher/src/run/mod.rs",
            "lib/mkprofile/flatnix_mkprofile/context.py",
            "lib/data/x.json",
        ):
            self.assertFalse(core.TEST_FILE.search(path), path)


class Counters(unittest.TestCase):
    def test_self_test(self):
        self.assertEqual(core.self_test(), 0)

    def test_rust_test_module_at_end(self):
        src = (
            "fn a() {}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n"
            '    fn t() {\n        let s = "}}";\n    }\n}\n'
        )
        self.assertEqual(core.count_rust(src), 1)

    def test_rust_test_item_in_impl(self):
        src = (
            "impl X {\n    #[cfg(test)]\n    pub fn sink(&self) -> &S {\n"
            "        &self.sink\n    }\n    fn b() {}\n}\n"
        )
        self.assertEqual(core.count_rust(src), 3)

    def test_rust_doc_comments(self):
        self.assertEqual(core.count_rust("//! m\n/// d\nfn a() {} // c\n"), 1)

    def test_rust_multiline_string_counts(self):
        src = 'fn a() {\n    let s = "one\n two\n three";\n}\n'
        self.assertEqual(core.count_rust(src), 5)
        self.assertEqual(core.count_rust('let r = r"a\nb";\n'), 2)

    def test_rust_raw_byte_string(self):
        # br"..." and br#"..."# are raw: a backslash does not escape the quote
        self.assertEqual(core.count_rust('let a = br"\\";\nfn b() { "{" }\n'), 2)
        self.assertEqual(core.count_rust('let a = br#"x"{"#;\nfn b() {}\n'), 2)

    def test_rust_test_fn_with_array_type(self):
        src = "#[cfg(test)]\nfn f(x: [u8; 4]) {\n    g();\n}\nfn b() {}\n"
        self.assertEqual(core.count_rust(src), 1)

    def test_json(self):
        self.assertEqual(core.count_lines("lib/data/x.json", '{\n\n  "a": 1\n}\n'), 3)


if __name__ == "__main__":
    unittest.main()
