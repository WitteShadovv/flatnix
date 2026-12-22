# SPDX-License-Identifier: GPL-3.0-or-later
"""Run a command with a time limit, and report what hung before killing it
(run as root on the VM; helpers.py `alice_launch`).

bounded.py SECONDS REPORT -- ARGV...

Runs ARGV in a new session with stdin from /dev/null and stdout and stderr
to REPORT, and exits with its status. If ARGV has not exited after SECONDS,
REPORT gets a line "bounded: timed out after N s" and, for each process of
the command's tree, its state, kernel wait channel, kernel stack and command
line; then every one of those processes is killed (SIGKILL, also those that
left the session, such as a sandbox in a session of its own, and orphans of
a double fork, which this process reaps as a child subreaper), and so are
processes they forked meanwhile, and the exit status is 124, as with
timeout(1).

The test driver's own command timeout does not reliably end such a hang:
timeout(1) sends SIGTERM once and then waits for its child without a
SIGKILL, and a child that catches or never acts on it (runuser waiting for
its session, a process stuck in the kernel) keeps it waiting; descendants
that inherited the driver's output pipe would keep it open as well.
"""

import ctypes
import os
import signal
import subprocess
import sys
from collections.abc import Callable

TIMED_OUT = 124
PR_SET_CHILD_SUBREAPER = 36


def _subreaper() -> None:
    """Become the reaper of the command's orphans: a process that leaves the
    session and loses its parent (a double fork) is then re-parented here,
    not to pid 1, so it stays in the tree that is reported and killed."""
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), "prctl(PR_SET_CHILD_SUBREAPER)")


def _read(path: str) -> str:
    try:
        with open(path, "rb") as f:
            return f.read().decode(errors="replace")
    except OSError as e:
        return f"<{e.strerror}>"


def children(proc: str = "/proc") -> dict[int, list[int]]:
    """Parent pid -> child pids, from /proc/<pid>/stat."""
    kids: dict[int, list[int]] = {}
    for ent in os.listdir(proc):
        if not ent.isdigit():
            continue
        stat = _read(f"{proc}/{ent}/stat")
        # "pid (comm) state ppid ...": comm may contain spaces and parentheses
        # (a process that exited meanwhile has no stat)
        rest = stat[stat.rfind(")") + 2 :].split()
        if ")" not in stat or len(rest) < 2 or not rest[1].isdigit():
            continue
        kids.setdefault(int(rest[1]), []).append(int(ent))
    return kids


def tree(root: int, proc: str = "/proc") -> list[int]:
    """`root` and all its descendants, parents first."""
    kids = children(proc)
    out, todo = [], [root]
    while todo:
        pid = todo.pop(0)
        out.append(pid)
        todo.extend(sorted(kids.get(pid, [])))
    return out


def describe(pid: int, proc: str = "/proc") -> str:
    d = f"{proc}/{pid}"
    status = {}
    for line in _read(f"{d}/status").splitlines():
        k, _, v = line.partition(":")
        status[k] = v.strip()
    cmd = _read(f"{d}/cmdline").replace("\0", " ").strip()
    stack = _read(f"{d}/stack").rstrip()
    uid = (status.get("Uid") or "?").split()[0]
    return (
        f"pid {pid} ppid {status.get('PPid', '?')} uid {uid} state {status.get('State', '?')} "
        f"wchan {_read(f'{d}/wchan').strip() or '-'}\n"
        f"  cmdline: {cmd[:500]}\n"
        "  kernel stack:\n" + "\n".join(f"    {s}" for s in stack.splitlines())
    )


# Rounds of kill_all: each kills at least one process that the rounds
# before did not see; a command that forks faster than that is not one the
# VM tests run.
KILL_ROUNDS = 1000


def kill_all(snapshot: Callable[[], list[int]], kill: Callable[[int], None]) -> list[int]:
    """Kill every pid that `snapshot()` lists (children last listed, killed
    first), again and again until a snapshot lists no pid not yet killed: a
    process forked after one snapshot by a process not yet killed (one in a
    session of its own is not in the command's process group) is in the
    next one. A process that has SIGKILL pending can no longer fork. Return
    the pids killed, in the order of the snapshots."""
    killed: list[int] = []
    for _ in range(KILL_ROUNDS):
        new = [p for p in snapshot() if p not in killed]
        if not new:
            break
        for pid in reversed(new):
            kill(pid)
        killed.extend(new)
    return killed


def _sigkill(pid: int) -> None:
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass


def _alive(pid: int, proc: str = "/proc") -> bool:
    """Not exited yet. A zombie (Z) has exited and waits to be reaped; while
    its parent reaps it, it is dead (X, x on old kernels) for a moment
    before its /proc entry goes."""
    stat = _read(f"{proc}/{pid}/stat")
    rest = stat[stat.rfind(")") + 2 :].split()
    return ")" in stat and bool(rest) and rest[0] not in ("Z", "X", "x")


def run(seconds: float, report: str, argv: list[str]) -> int:
    _subreaper()
    open(report, "wb").close()
    # O_APPEND: the command and the report below never overwrite each other
    with open(report, "ab") as log:
        p = subprocess.Popen(
            argv, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True
        )
    try:
        return p.wait(timeout=seconds)
    except subprocess.TimeoutExpired:
        pass
    # below this process, not below p: orphans of the command are re-parented
    # here (_subreaper)
    pids = tree(os.getpid())[1:]
    with open(report, "a") as log:
        log.write(f"\nbounded: timed out after {seconds:g} s: {' '.join(argv)}\n")
        log.write("bounded: the command's processes (parents first):\n")
        for pid in pids:
            log.write(describe(pid) + "\n")
    # Every process of the tree, not only the session: a sandbox may have
    # its own session. A process stuck in the kernel (state D) may outlive
    # SIGKILL; its pipe is not the caller's, so this returns all the same.
    killed = kill_all(lambda: [p for p in tree(os.getpid())[1:] if _alive(p)], _sigkill)
    late = [p for p in killed if p not in pids]
    if late:
        with open(report, "a") as log:
            log.write(
                f"bounded: also killed, forked after the list above: {' '.join(map(str, late))}\n"
            )
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    try:
        p.wait(timeout=30)
    except subprocess.TimeoutExpired:
        with open(report, "a") as log:
            log.write(f"bounded: pid {p.pid} still there 30 s after SIGKILL\n")
    return TIMED_OUT


def main() -> int:
    args = sys.argv[1:]
    if len(args) < 4 or args[2] != "--":
        print(__doc__, file=sys.stderr)
        return 2
    return run(float(args[0]), args[1], args[3:])


if __name__ == "__main__":
    sys.exit(main())
