#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for scripts/compare-bwrap-args.py: that it tells two
programs apart when their output differs, and only then.

  python3 -I -B scripts/tests/test_compare_bwrap_args.py

The two "builds" are small shell scripts, not flatnix-run: the cases'
profiles are written, but nothing reads them. The script needs a store
path with programs in $PATH; without one (outside Nix) the tests skip.
"""

import importlib.util
import io
import os
import stat
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location(
    "compare_bwrap_args", os.path.join(HERE, "..", "compare-bwrap-args.py")
)
cmp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cmp)


class Compare(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = self.tmp.name
        # any directory will do: the fakes open no filter
        self.old_env = os.environ.get(cmp.FILTERS_VAR)
        os.environ[cmp.FILTERS_VAR] = self.dir
        # the fakes start every case and show nothing of what it is there for
        self.cases = cmp.CASES
        cmp.CASES = [
            {k: v for k, v in c.items() if k not in ("shows", "hides")} | {"ok": True}
            for c in self.cases
        ]
        if cmp.store_paths(self.dir) is None:
            self.skipTest("no store path with programs in $PATH")

    def tearDown(self):
        cmp.CASES = self.cases
        if self.old_env is None:
            os.environ.pop(cmp.FILTERS_VAR, None)
        else:
            os.environ[cmp.FILTERS_VAR] = self.old_env
        self.tmp.cleanup()

    def fake(self, name, body):
        p = os.path.join(self.dir, name)
        with open(p, "w") as f:
            f.write("#!/bin/sh\n" + body + "\n")
        os.chmod(p, stat.S_IRWXU)
        return p

    def run_cmp(self, old, new):
        out = io.StringIO()
        rc = cmp.compare(old, new, out)
        return rc, out.getvalue()

    def test_same_output_matches(self):
        a = self.fake("a", 'echo "$@"; echo "$HOME" >&2')
        b = self.fake("b", 'echo "$@"; echo "$HOME" >&2')
        rc, out = self.run_cmp(a, b)
        self.assertEqual(rc, 0, out)
        self.assertEqual(out.count("same "), len(cmp.CASES), out)

    def test_different_argv_is_reported(self):
        a = self.fake("a", 'echo "$@"')
        b = self.fake("b", 'echo "$@" --extra')
        rc, out = self.run_cmp(a, b)
        self.assertEqual(rc, 1, out)
        self.assertIn("DIFFERENT gui-example", out)
        self.assertIn("+", out)

    def test_different_stderr_or_status_is_reported(self):
        a = self.fake("a", "echo warning >&2")
        b = self.fake("b", "echo other >&2")
        rc, out = self.run_cmp(a, b)
        self.assertEqual(rc, 1, out)
        next(c for c in cmp.CASES if c["name"] == "usage-error")["ok"] = False
        c = self.fake("c", "exit 0")
        d = self.fake("d", 'case "$*" in *--bogus*) exit 3;; esac; exit 0')
        rc, out = self.run_cmp(c, d)
        self.assertEqual(rc, 1, out)
        self.assertIn("DIFFERENT usage-error", out)

    def test_a_case_that_must_succeed_and_fails_is_broken(self):
        a = self.fake("a", "exit 1")
        rc, out = self.run_cmp(a, a)
        self.assertEqual(rc, 2, out)
        self.assertIn("BROKEN gui-example", out)

    def test_a_case_that_must_be_refused_and_starts_is_broken(self):
        cmp.CASES = [dict(cmp.CASES[0], ok=False)]
        a = self.fake("a", "exit 1")
        self.assertEqual(self.run_cmp(a, a), (0, "same gui-example\n"))
        b = self.fake("b", "exit 0")
        rc, out = self.run_cmp(b, b)
        self.assertEqual(rc, 2, out)
        self.assertIn("BROKEN gui-example: starts under NEW", out)

    def test_a_case_that_does_not_show_what_it_is_for_is_broken(self):
        a = self.fake("a", """echo '{"bwrap": ["--bind", "/a", "/b"]}'; echo warning >&2""")
        for shows, hides, broken in [
            (["warning", "/a"], ["/c"], False),
            ([("--bind", "/a"), ("/a", "/b")], [], False),
            (["/c"], [], True),
            ([("--bind", "/b")], [], True),
            ([], ["warning"], True),
        ]:
            cmp.CASES = [dict(cmp.CASES[0], shows=shows, hides=hides)]
            rc, out = self.run_cmp(a, a)
            self.assertEqual(rc, 2 if broken else 0, (shows, hides, out))
            self.assertEqual("BROKEN gui-example: NEW" in out, broken, out)

    def test_every_refused_case_says_why(self):
        for c in self.cases:
            if c["ok"] is False:
                self.assertTrue(c.get("shows"), c["name"])

    def test_nondeterministic_output_is_reported(self):
        a = self.fake("a", 'echo "$$"')
        rc, out = self.run_cmp(a, a)
        self.assertEqual(rc, 2, out)
        self.assertIn("NONDETERMINISTIC", out)

    def test_debug_times_are_ignored(self):
        self.assertEqual(
            cmp.DEBUG_TIME.sub(
                b"debug: [time]", b"x: debug: [   1.25ms] y\nx: debug: [12.5ms] z\n"
            ),
            b"x: debug: [time] y\nx: debug: [time] z\n",
        )

    def test_no_filters_is_an_error(self):
        os.environ.pop(cmp.FILTERS_VAR, None)
        rc, out = self.run_cmp("/bin/true", "/bin/true")
        self.assertEqual(rc, 2, out)

    def test_landlock_abi_is_a_version(self):
        self.assertGreaterEqual(cmp.landlock_abi(), 0)

    def test_case_names_are_unique(self):
        names = [c["name"] for c in cmp.CASES]
        self.assertEqual(len(names), len(set(names)))


if __name__ == "__main__":
    unittest.main()
