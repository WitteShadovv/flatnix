# SPDX-License-Identifier: GPL-3.0-or-later
"""In-sandbox helper for the vm-process test (process and terminal handling).

exit N        exit with status N
raise SIG     kill itself with signal SIG (e.g. USR1)
wait MARK     print READY, then sleep; a SIGTERM/SIGHUP/SIGINT handler
              prints "GOT <SIG>" and exits 100+<signal number> (MARK
              only tags the command line for pgrep on the host)
ignore MARK   like wait, but SIGINT is ignored (a TUI that handles ^C)
tty           report the terminal state as JSON, then read one line from
              stdin and print it as "READ:<line>"
killgrp MARK  print its instance id, then kill(-1, SIGTERM) and
              kill(0, SIGTERM) (both ignored by itself) and
              killpg(own group, SIGKILL): every process it may signal and
              everything in its process group dies, and that must be the
              sandbox only
write MARK    print its instance id and the entries of $XDG_DATA_HOME, then
              create a file MARK in $XDG_DATA_HOME, $XDG_CONFIG_HOME and
              $XDG_CACHE_HOME (the ephemeral-run checks)
"""

import json
import os
import signal
import sys
import time


def _wait(ignore_int: bool) -> None:
    def handler(sig: int, _frame: object) -> None:
        print(f"GOT {signal.Signals(sig).name}", flush=True)
        os._exit(100 + sig)

    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, handler)
    if ignore_int:
        signal.signal(signal.SIGINT, signal.SIG_IGN)
    print("READY", flush=True)
    while True:
        time.sleep(3600)


def _tty() -> None:
    fd = sys.stdin.fileno()
    rep = {"isatty": os.isatty(fd), "pgrp": os.getpgrp(), "sid": os.getsid(0)}
    try:
        rep["fg"] = os.tcgetpgrp(fd) == os.getpgrp()
    except OSError as e:
        rep["fg"] = False
        rep["tcgetpgrp_error"] = e.strerror
    try:
        rep["ttyname"] = os.ttyname(fd)
    except OSError:
        rep["ttyname"] = None
    print("TTY " + json.dumps(rep), flush=True)
    line = sys.stdin.readline().strip()
    print(f"READ:{line}", flush=True)


def _instance_id() -> str:
    with open("/.flatpak-info") as f:
        for line in f:
            if line.startswith("instance-id="):
                return line.split("=", 1)[1].strip()
    return ""


def _write(mark: str) -> None:
    print(f"IID {_instance_id()}", flush=True)
    print("SEEN " + json.dumps(sorted(os.listdir(os.environ["XDG_DATA_HOME"]))), flush=True)
    for k in ("XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"):
        with open(os.path.join(os.environ[k], mark), "w") as f:
            f.write("x\n")
    print("WROTE", flush=True)


def _killgrp() -> None:
    print(f"IID {_instance_id()}", flush=True)
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    try:
        # ESRCH: nothing else is in the sandbox's pid namespace
        os.kill(-1, signal.SIGTERM)
    except ProcessLookupError:
        pass
    os.kill(0, signal.SIGTERM)
    os.killpg(os.getpgrp(), signal.SIGKILL)
    time.sleep(5)
    sys.exit(99)


def main() -> None:
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "exit":
        sys.exit(int(sys.argv[2]))
    elif cmd == "raise":
        sig = getattr(signal, "SIG" + sys.argv[2])
        signal.signal(sig, signal.SIG_DFL)
        os.kill(os.getpid(), sig)
        time.sleep(5)
        sys.exit(99)
    elif cmd in ("wait", "ignore"):
        _wait(cmd == "ignore")
    elif cmd == "tty":
        _tty()
    elif cmd == "killgrp":
        _killgrp()
    elif cmd == "write":
        _write(sys.argv[2])
    else:
        sys.exit(f"unknown command {cmd!r}")


if __name__ == "__main__":
    main()
