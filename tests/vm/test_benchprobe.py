# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests of vm-bench's parser of the launcher's debug output
(benchprobe.launcher_marks), without a VM. vm-bench itself runs only on
demand, so a change of the launcher's debug format would otherwise go
unnoticed until the next benchmark.

  python3 -I -B tests/vm/test_benchprobe.py      (just unit-bench)

The line format is the one launcher/src/lib.rs debug_line() writes, which
the launcher's own unit test (debug_line_format) pins.
"""

import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import benchprobe  # noqa: E402


def run(tag: str) -> str:
    """The debug lines of one launch, before and after the profile is
    loaded (the launcher adds the app ID to its tag at that point)."""
    return "\n".join(
        [
            "flatnix-run: debug: [   0.120ms] start",
            f"{tag}: debug: [   3.500ms] profile loaded",
            f"{tag}: debug: [   8.250ms] Running proxy: xdg-dbus-proxy ...",
            f"{tag}: warning: not a debug line",
            f"{tag}: debug: [  14.000ms] exec bwrap --args 3 -- app",
            "some output of the app",
        ]
    )


class LauncherMarks(unittest.TestCase):
    def check(self, tag: str) -> None:
        self.assertEqual(
            benchprobe.launcher_marks(run(tag)),
            {"first": 0.12, "last": 14.0, "proxy": 8.25, "exec": 14.0},
        )

    def test_app_id_tag(self) -> None:
        self.check("flatnix-run[org.gnome.TextEditor]")

    def test_plain_tag(self) -> None:
        self.check("flatnix-run")

    def test_no_debug_lines(self) -> None:
        self.assertEqual(benchprobe.launcher_marks("hello\nflatnix-run: error: x"), {})


if __name__ == "__main__":
    unittest.main()
