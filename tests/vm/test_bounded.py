# SPDX-License-Identifier: GPL-3.0-or-later
"""bounded.py (the VM tests' time limit for one launch), on this machine:
python3 -I -B tests/vm/test_bounded.py. No VM, no GUI."""

import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
BOUNDED = os.path.join(HERE, "bounded.py")


def bounded(seconds: float, report: str, *argv: str) -> tuple[int, float]:
    t = time.monotonic()
    # stdout is a pipe, as for the test driver's shell: the call must return
    # although descendants of the command had inherited a pipe of their own
    r = subprocess.run(
        [sys.executable, "-I", BOUNDED, str(seconds), report, "--", *argv],
        stdout=subprocess.PIPE,
        timeout=120,
    )
    return r.returncode, time.monotonic() - t


def alive(pid: int) -> bool:
    try:
        with open(f"/proc/{pid}/stat") as f:
            return f.read().rsplit(")", 1)[1].split()[0] != "Z"
    except OSError:
        return False


class Bounded(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = tempfile.mkdtemp(prefix="flatnix-bounded-")
        self.report = os.path.join(self.dir, "report")

    def tearDown(self) -> None:
        shutil.rmtree(self.dir, ignore_errors=True)

    def read(self) -> str:
        with open(self.report) as f:
            return f.read()

    def test_exit_status_and_output_pass_through(self) -> None:
        rc, _ = bounded(30, self.report, "sh", "-c", "echo out; echo err >&2; exit 3")
        self.assertEqual(rc, 3)
        self.assertEqual(self.read(), "out\nerr\n")
        self.assertNotIn("bounded:", self.read())

    def test_stdin_is_dev_null(self) -> None:
        rc, _ = bounded(30, self.report, "sh", "-c", "cat; echo done")
        self.assertEqual(rc, 0)
        self.assertEqual(self.read(), "done\n")

    def test_hang_is_killed_and_reported(self) -> None:
        # a child that ignores SIGTERM (runuser in the VM) and a grandchild
        # in a session of its own (a sandbox), both holding a pipe open
        pidfile = os.path.join(self.dir, "pids")
        script = (
            f"trap '' TERM; setsid sh -c 'echo $$ >> {pidfile}; exec sleep 600' & "
            f"echo $$ >> {pidfile}; while :; do sleep 1; done"
        )
        rc, took = bounded(2, self.report, "sh", "-c", script)
        self.assertEqual(rc, 124)
        self.assertLess(took, 60)
        report = self.read()
        self.assertIn("bounded: timed out after 2 s", report)
        self.assertIn("state S", report)
        self.assertIn("sleep 600", report)
        with open(pidfile) as f:
            pids = [int(x) for x in f.read().split()]
        self.assertEqual(len(pids), 2, pids)
        deadline = time.monotonic() + 10
        while any(alive(p) for p in pids) and time.monotonic() < deadline:
            time.sleep(0.1)  # sleep-ok: poll interval
        self.assertFalse([p for p in pids if alive(p)], "processes of the command survived")

    def test_orphan_in_own_session_is_killed_and_reported(self) -> None:
        # a double fork: the grandchild leaves the session (setsid) and its
        # parent exits, so it is neither in the command's process group nor
        # below the command's first process in the tree
        pidfile = os.path.join(self.dir, "pids")
        script = (
            f"(setsid sh -c 'echo $$ >> {pidfile}; exec sleep 601' &); "
            f"echo $$ >> {pidfile}; while :; do sleep 1; done"
        )
        rc, _ = bounded(2, self.report, "sh", "-c", script)
        self.assertEqual(rc, 124)
        self.assertIn("cmdline: sleep 601", self.read())
        with open(pidfile) as f:
            pids = [int(x) for x in f.read().split()]
        self.assertEqual(len(pids), 2, pids)
        deadline = time.monotonic() + 10
        while any(alive(p) for p in pids) and time.monotonic() < deadline:
            time.sleep(0.1)  # sleep-ok: poll interval
        survivors = [p for p in pids if alive(p)]
        for p in survivors:
            os.kill(p, 9)
        self.assertFalse(survivors, "processes of the command survived")

    def test_usage(self) -> None:
        r = subprocess.run([sys.executable, "-I", BOUNDED, "5"], capture_output=True)
        self.assertEqual(r.returncode, 2)


if __name__ == "__main__":
    unittest.main()
