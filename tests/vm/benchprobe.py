# SPDX-License-Identifier: GPL-3.0-or-later
"""Launch timing for vm-bench (bench.nix), run as the session user.

benchprobe.py exec -- <cmd> [<arg>...]
    Run <cmd>, which must print $EPOCHREALTIME (bash) as its last line of
    output, and print as JSON the microseconds from just before the fork
    to that line (time to exec inside the sandbox; no time namespace, so
    both clocks are the same CLOCK_REALTIME), the exit status and, from
    FLATNIX_DEBUG=1 lines on stderr, the launcher's own timestamps.

benchprobe.py window --out <file> --hold <file> -- <cmd> [<arg>...]
    Start <cmd> and wait for sway's `window` event `new` (a mapped view).
    Write {"window_ms", "pid"} to <file> (pid: the process started, the
    launcher for a wrapped app), wait until <file of --hold> exists, stop
    the process (SIGTERM, then SIGKILL), wait for its window to close and
    create <file>.done.
"""

import argparse
import glob
import json
import os
import re
import signal
import socket
import struct
import subprocess
import sys
import time

MAGIC = b"i3-ipc"
SUBSCRIBE = 2
EVENT_WINDOW = 0x80000003

# flatnix-run[<app id>]: debug: [  12.345ms] <message>  (launcher/src/lib.rs
# debug_line(); the app ID is in the tag once the profile is loaded)
DEBUG_LINE = re.compile(r"^flatnix-run(?:\[[^\]]*\])?: debug: \[\s*([0-9.]+)ms\] (.*)$")


def launcher_marks(stderr: str) -> dict[str, float]:
    """Milliseconds since the launcher's start-up of the debug lines that
    split a launch: the last one before bwrap ("exec ..."), the D-Bus proxy
    start and the first and last debug lines."""
    marks: dict[str, float] = {}
    for line in stderr.splitlines():
        m = DEBUG_LINE.match(line)
        if not m:
            continue
        ms, msg = float(m.group(1)), m.group(2)
        marks.setdefault("first", ms)
        marks["last"] = ms
        if msg.startswith("Running proxy:"):
            marks.setdefault("proxy", ms)
        elif msg.startswith("exec "):
            marks["exec"] = ms
    return marks


def cmd_exec(cmd: list[str]) -> None:
    t0 = time.time()
    p = subprocess.run(cmd, capture_output=True, text=True, check=False)
    lines = p.stdout.strip().splitlines()
    try:
        inner = float(lines[-1])
    except (IndexError, ValueError):
        inner = None
    res = {
        "rc": p.returncode,
        "exec_us": round((inner - t0) * 1e6) if inner is not None else None,
        "launcher_ms": launcher_marks(p.stderr),
    }
    if inner is None or p.returncode != 0:
        res["stdout"] = p.stdout[-2000:]
        res["stderr"] = p.stderr[-4000:]
    print(json.dumps(res))


class Sway:
    def __init__(self) -> None:
        path = os.environ.get("SWAYSOCK") or ""
        if not path:
            found = glob.glob(f"/run/user/{os.getuid()}/sway-ipc.*.sock")
            path = found[0] if found else ""
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.s.connect(path)

    def _recv(self, n: int) -> bytes:
        buf = b""
        while len(buf) < n:
            chunk = self.s.recv(n - len(buf))
            if not chunk:
                raise EOFError("sway closed the IPC socket")
            buf += chunk
        return buf

    def send(self, kind: int, payload: str) -> None:
        data = payload.encode()
        self.s.sendall(MAGIC + struct.pack("=II", len(data), kind) + data)

    def read(self) -> tuple[int, dict]:
        head = self._recv(len(MAGIC) + 8)
        size, kind = struct.unpack("=II", head[len(MAGIC) :])
        return kind, json.loads(self._recv(size))

    def wait_window(self, change: str, deadline: float) -> dict:
        while True:
            self.s.settimeout(max(0.01, deadline - time.monotonic()))
            kind, ev = self.read()
            if kind == EVENT_WINDOW and ev.get("change") == change:
                return ev


def cmd_window(out: str, hold: str, cmd: list[str]) -> None:
    sway = Sway()
    sway.send(SUBSCRIBE, json.dumps(["window"]))
    _, reply = sway.read()
    if not reply.get("success"):
        sys.exit(f"benchprobe: sway refused the subscription: {reply}")
    log = open(out + ".log", "w")  # the child's output, for a failed run
    t0 = time.monotonic()
    p = subprocess.Popen(cmd, stdout=log, stderr=log, start_new_session=False)
    sway.wait_window("new", t0 + 120)
    ms = (time.monotonic() - t0) * 1000
    tmp = out + ".tmp"
    with open(tmp, "w") as f:
        json.dump({"window_ms": round(ms, 1), "pid": p.pid}, f)
    os.rename(tmp, out)
    while not os.path.exists(hold):
        if p.poll() is not None:
            sys.exit(f"benchprobe: {cmd[0]} exited ({p.returncode}) while held")
        time.sleep(0.1)
    p.send_signal(signal.SIGTERM)
    try:
        p.wait(timeout=20)
    except subprocess.TimeoutExpired:
        p.kill()
        p.wait()
    sway.wait_window("close", time.monotonic() + 30)
    open(out + ".done", "w").close()


def main() -> None:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="mode", required=True)
    sub.add_parser("exec").add_argument("cmd", nargs="+")
    w = sub.add_parser("window")
    w.add_argument("--out", required=True)
    w.add_argument("--hold", required=True)
    w.add_argument("cmd", nargs="+")
    a = ap.parse_args()
    if a.mode == "exec":
        cmd_exec(a.cmd)
    else:
        cmd_window(a.out, a.hold, a.cmd)


if __name__ == "__main__":
    main()
