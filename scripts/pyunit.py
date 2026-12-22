#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Runs a Python unittest file as `python3 FILE ARGS...` would, and prints
# each skip as a line `SKIPPED <file>::<Class>.<test>: <reason>`, the form
# the launcher's tests use (CONTRIBUTING.md, "Tests"). unittest itself
# shows a skip only as an `s` or, with verbosity 2, as `skipped '<reason>'`
# without the test's file, which scripts/check-ci-skips.py cannot match
# against scripts/ci-allowed-skips. `just unit` runs every Python unit
# test file through this; check-ci-skips.py flags a unittest summary that
# counts more skips than SKIPPED lines came before it.
#
#   scripts/pyunit.py FILE [ARGS...]

import os
import re
import runpy
import sys
import unittest

# the description unittest gives a skip raised in setUpClass or
# setUpModule: "setUpClass (__main__.Fixture)"
FIXTURE = re.compile(r"(\w+) \((.+)\)")


def test_name(path, test):
    """`<path>::<Class>.<test>`: no spaces, so the test is one word."""
    ident = test.id()
    m = FIXTURE.fullmatch(ident)
    if m:
        ident = f"{m.group(2)}.{m.group(1)}"
    ident = ident.removeprefix("__main__.")
    return f"{path}::{ident.replace(' ', '_')}"


def result_class(path):
    class SkipLines(unittest.TextTestResult):
        def addSkip(self, test, reason):
            super().addSkip(test, reason)
            # after an `s` of the dots, the line would not start a word
            if self.dots:
                self.stream.writeln()
            reason = " ".join(str(reason).split()) or "no reason given"
            self.stream.writeln(f"SKIPPED {test_name(path, test)}: {reason}")
            self.stream.flush()

    return SkipLines


def main(argv):
    if not argv or argv[0].startswith("-"):
        print("usage: pyunit.py FILE [ARGS...]", file=sys.stderr)
        return 2
    path = argv[0]
    unittest.TextTestRunner.resultclass = result_class(os.path.normpath(path))
    # as `python3 -I FILE`: the file's directory first on sys.path, its argv
    sys.path[0] = os.path.dirname(os.path.abspath(path))
    sys.argv = list(argv)
    runpy.run_path(path, run_name="__main__")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
