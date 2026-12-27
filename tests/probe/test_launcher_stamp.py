#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Self-test for launcher_stamp.py's age check (no probe run needed).

    python3 -I -B tests/probe/test_launcher_stamp.py

The probe-compare flake check compares committed captures with committed
captures, so it only means something while they are recent: captures from
before the previous release line must fail, and so must a stamp that does
not say when it was taken.
"""

import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import launcher_stamp as ls


class Age(unittest.TestCase):
    def test_same_and_previous_line_pass(self):
        for then, now in (
            ("0.3.0", "0.3.0"),
            ("0.3.1", "0.3.0"),
            ("0.3.0", "0.4.0"),
            ("0.4.2", "0.5.1"),
        ):
            self.assertIsNone(ls.age_problem(then, now), (then, now))

    def test_two_lines_back_fails(self):
        for then, now in (
            ("0.3.0", "0.5.0"),
            ("0.1.9", "0.4.0"),
            ("0.9.0", "1.0.0"),
            ("1.0.0", "1.2.0"),
        ):
            msg = ls.age_problem(then, now)
            self.assertIsNotNone(msg, (then, now))
            self.assertIn("make-references.sh", msg)

    def test_missing_version_fails(self):
        self.assertIn("does not say", ls.age_problem(None, "0.3.0"))

    def test_bad_version_raises(self):
        with self.assertRaises(ValueError):
            ls.release_line("unreleased")

    def test_read_stamp(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "s")
            with open(p, "w", encoding="utf-8") as f:
                f.write("abc\nflatnix 0.4.1\n")
            self.assertEqual(ls.read_stamp(p), ("abc", "0.4.1"))
            with open(p, "w", encoding="utf-8") as f:
                f.write("abc\n")
            self.assertEqual(ls.read_stamp(p), ("abc", None))

    def test_committed_stamp_is_current(self):
        # the stamp in the tree passes against the tree's VERSION; it fails
        # with a VERSION two release lines on (the mutation the check is for)
        _, then = ls.read_stamp()
        with open(ls.VERSION, encoding="utf-8") as f:
            now = f.read().strip()
        self.assertIsNone(ls.age_problem(then, now))
        major, minor = ls.release_line(now)
        self.assertIsNotNone(ls.age_problem(then, f"{major}.{minor + 2}.0"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
