# SPDX-License-Identifier: GPL-3.0-or-later
"""bounded.py (the VM tests' time limit for one launch), on this machine:
python3 -I -B tests/vm/test_bounded.py. No VM, no GUI."""

import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
BOUNDED = os.path.join(HERE, "bounded.py")
_spec = importlib.util.spec_from_file_location("bounded", BOUNDED)
assert _spec is not None and _spec.loader is not None
bounded_mod = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(bounded_mod)


def bounded(seconds: float, report: str, *argv: str) -> tuple[int, float]:
    t = time.monotonic()
    # stdin is a pipe whose write end stays open until bounded.py returns: a
    # command that inherited it would block on a read, whatever the stdin
    # of this test run is. stdout is a pipe, as for the test driver's shell.
    r_in, w_in = os.pipe()
    try:
        r = subprocess.run(
            [sys.executable, "-I", BOUNDED, str(seconds), report, "--", *argv],
            stdin=r_in,
            stdout=subprocess.PIPE,
            timeout=120,
        )
    finally:
        os.close(r_in)
        os.close(w_in)
    return r.returncode, time.monotonic() - t


def alive(pid: int, proc: str = "/proc") -> bool:
    try:
        with open(f"{proc}/{pid}/stat") as f:
            # Z: exited, not yet reaped; X (x on old kernels): being reaped
            return f.read().rsplit(")", 1)[1].split()[0] not in ("Z", "X", "x")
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
        # with the caller's stdin, cat waits on the open pipe until the limit
        rc, _ = bounded(5, self.report, "sh", "-c", "cat; echo done")
        self.assertEqual(rc, 0, self.read())
        self.assertEqual(self.read(), "done\n")

    def test_command_does_not_hold_the_callers_pipes(self) -> None:
        # stdin is /dev/null and stdout and stderr are the report, so no
        # process of the command keeps the caller's pipes open
        rc, _ = bounded(
            30, self.report, "sh", "-c", "readlink /proc/$$/fd/0 /proc/$$/fd/1 /proc/$$/fd/2"
        )
        self.assertEqual(rc, 0, self.read())
        report = os.path.realpath(self.report)
        self.assertEqual(self.read().split(), ["/dev/null", report, report])

    def test_hang_is_killed_and_reported(self) -> None:
        # a child that ignores SIGTERM (runuser in the VM) and a grandchild
        # in a session of its own (a sandbox): both are killed. (Their
        # output goes to the report, not to the caller's pipe:
        # test_command_does_not_hold_the_callers_pipes.)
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

    def test_alive_is_false_for_an_exited_process(self) -> None:
        # /proc/<pid>/stat's state: a zombie (Z) has exited and waits to be
        # reaped; while its parent reaps it, the state is X (dead) for a
        # moment before the entry goes. Both have exited, in bounded.py and
        # in this file's own check.
        proc = os.path.join(self.dir, "proc")
        for pid, state in ((1, "R"), (2, "S"), (3, "D"), (4, "T"), (5, "Z"), (6, "X"), (7, "x")):
            os.makedirs(os.path.join(proc, str(pid)))
            with open(os.path.join(proc, str(pid), "stat"), "w") as f:
                f.write(f"{pid} (a) b) {state} 1 {pid} {pid} 0 -1\n")
        for check in (alive, bounded_mod._alive):
            with self.subTest(check=check.__module__):
                self.assertEqual([p for p in range(1, 9) if check(p, proc)], [1, 2, 3, 4])

    def test_kill_all_kills_what_was_forked_after_a_snapshot(self) -> None:
        # 12 appears only after the first round (forked by 11 before its
        # SIGKILL landed); 10 stays listed after its kill (stuck in the
        # kernel) and is not killed again
        snapshots = iter([[10, 11], [10, 11, 12], [10, 12]])
        killed: list[int] = []
        got = bounded_mod.kill_all(lambda: next(snapshots, [10]), killed.append)
        self.assertEqual(killed, [11, 10, 12])
        self.assertEqual(got, [10, 11, 12])

    def test_kill_all_kills_a_real_late_fork(self) -> None:
        # The same with real processes: a process in a session of its own
        # forks a child after kill_all's first snapshot and before its own
        # SIGKILL. The driver is a child subreaper as bounded.py is, so the
        # orphaned child stays in its tree; the first snapshot waits until
        # the fork has happened, so the child is in no snapshot but a later
        # one.
        driver = os.path.join(self.dir, "driver.py")
        forker = os.path.join(self.dir, "forker.py")
        ready, late = os.path.join(self.dir, "ready"), os.path.join(self.dir, "late")
        with open(forker, "w") as f:
            f.write(
                "import os, signal, subprocess, sys\n"
                "def fork(*_):\n"
                "    p = subprocess.Popen(['sleep', '607'], stdin=subprocess.DEVNULL,\n"
                "                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n"
                "    with open(sys.argv[2], 'w') as f:\n"
                "        f.write(str(p.pid))\n"
                "signal.signal(signal.SIGUSR1, fork)\n"
                "with open(sys.argv[1], 'w') as f:\n"
                "    f.write(str(os.getpid()))\n"
                "while True:\n"
                "    signal.pause()\n"
            )
        with open(driver, "w") as f:
            f.write(
                "import importlib.util, json, os, signal, subprocess, sys, time\n"
                "spec = importlib.util.spec_from_file_location('bounded', sys.argv[1])\n"
                "b = importlib.util.module_from_spec(spec)\n"
                "spec.loader.exec_module(b)\n"
                "b._subreaper()\n"
                "ready, late = sys.argv[3], sys.argv[4]\n"
                "p = subprocess.Popen([sys.executable, '-I', sys.argv[2], ready, late],\n"
                "                     stdout=subprocess.DEVNULL, start_new_session=True)\n"
                "def wait_file(path, nonempty):\n"
                "    deadline = time.monotonic() + 30\n"
                "    while not os.path.exists(path) or (nonempty and not open(path).read()):\n"
                "        assert time.monotonic() < deadline, path\n"
                "        time.sleep(0.01)  # sleep-ok: poll interval\n"
                "wait_file(ready, True)\n"
                "snaps = []\n"
                "def snapshot():\n"
                "    pids = [q for q in b.tree(os.getpid())[1:] if b._alive(q)]\n"
                "    if not snaps:\n"
                "        os.kill(p.pid, signal.SIGUSR1)\n"
                "        wait_file(late, True)\n"
                "    snaps.append(pids)\n"
                "    return pids\n"
                "killed = b.kill_all(snapshot, b._sigkill)\n"
                "print(json.dumps({'killed': killed, 'snaps': snaps,\n"
                "                  'late': int(open(late).read())}))\n"
            )
        try:
            r = subprocess.run(
                [sys.executable, "-I", driver, BOUNDED, forker, ready, late],
                stdout=subprocess.PIPE,
                timeout=60,
            )
            self.assertEqual(r.returncode, 0)
            got = json.loads(r.stdout)
            late_pid = got["late"]
            self.assertNotIn(late_pid, got["snaps"][0])
            self.assertIn(late_pid, got["killed"])
            deadline = time.monotonic() + 10
            while alive(late_pid) and time.monotonic() < deadline:
                time.sleep(0.1)  # sleep-ok: poll interval
            self.assertFalse(
                alive(late_pid), "the process forked after the first snapshot survived"
            )
        finally:
            # a driver that died before kill_all leaves the forker (the
            # leader of its own session and process group) and its child
            for path in (ready, late):
                try:
                    with open(path) as f:
                        pid = int(f.read())
                except (OSError, ValueError):
                    continue
                try:
                    os.killpg(pid, 9)  # the forker's group: the forker and its child
                except OSError:
                    pass
                if alive(pid):
                    os.kill(pid, 9)

    def test_usage(self) -> None:
        r = subprocess.run([sys.executable, "-I", BOUNDED, "5"], capture_output=True)
        self.assertEqual(r.returncode, 2)


if __name__ == "__main__":
    unittest.main()
