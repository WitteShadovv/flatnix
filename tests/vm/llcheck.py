# SPDX-License-Identifier: GPL-3.0-or-later
"""vm-landlock: in-sandbox checks of the Landlock IPC scopes
(docs/wayland-only.md 3). Every command prints one JSON line.

    llcheck.py connect NAME             connect to the abstract socket @NAME
    llcheck.py pair                     abstract server + client in this sandbox
    llcheck.py listen NAME SECONDS      serve the abstract socket @NAME
    llcheck.py kill-marker MARK         SIGTERM the process whose argv holds MARK
                                        (then stay 10 s)
    llcheck.py kill-own-child           SIGTERM a child of this sandbox
    llcheck.py scope-abstract CMD...    add the abstract-socket scope to this
                                        process, then exec CMD (negative control)
"""

import ctypes
import errno
import json
import os
import signal
import socket
import subprocess
import sys
import time


def out(**kw):
    print(json.dumps(kw), flush=True)


def ename(e):
    return errno.errorcode.get(e, str(e)) if e else "OK"


def connect(name):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.connect("\0" + name)
        return 0
    except OSError as e:
        return e.errno
    finally:
        s.close()


def cmd_connect(name):
    out(name=name, result=ename(connect(name)))


def cmd_pair():
    name = f"flatnix-vmtest-pair-{os.getpid()}"
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind("\0" + name)
    srv.listen(1)
    # from a child process of the same sandbox as well as from this one
    child = subprocess.run(
        [sys.executable, "-I", __file__, "connect", name], capture_output=True, text=True
    )
    out(
        same_process=ename(connect(name)),
        child=json.loads(child.stdout.strip().splitlines()[-1])["result"],
    )


def cmd_listen(name, seconds):
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind("\0" + name)
    srv.listen(16)
    srv.settimeout(1)
    out(listening=name)
    end = time.monotonic() + float(seconds)
    while time.monotonic() < end:
        try:
            c, _ = srv.accept()
            c.close()
        except TimeoutError:
            pass


def find_marker(mark):
    for p in os.listdir("/proc"):
        if not p.isdigit() or int(p) == os.getpid():
            continue
        try:
            with open(f"/proc/{p}/cmdline", "rb") as f:
                argv = f.read().split(b"\0")
        except OSError:
            continue
        if mark.encode() in argv and b"kill-marker" not in argv:
            return int(p)
    return None


def cmd_kill_marker(mark):
    pid = None
    for _ in range(120):
        pid = find_marker(mark)
        if pid:
            break
        time.sleep(0.5)
    if pid is None:
        out(pid=None, result="not-found")
        return
    # pidfd_send_signal needs the target in this (or a descendant) pid
    # namespace; here it is, so the Landlock check decides as for kill
    try:
        fd = os.pidfd_open(pid)
        try:
            signal.pidfd_send_signal(fd, 0)
            pe = 0
        except OSError as ex:
            pe = ex.errno
        os.close(fd)
    except OSError as ex:
        pe = ex.errno
    try:
        os.kill(pid, signal.SIGTERM)
        e = 0
    except OSError as ex:
        e = ex.errno
    out(pid=pid, result=ename(e), pidfd=ename(pe))
    # stay a little: the target lives in this pid namespace, which dies
    # with the sandbox
    time.sleep(10)


def cmd_kill_own_child():
    p = subprocess.Popen(["sleep", "60"])
    try:
        os.kill(p.pid, signal.SIGTERM)
        e = 0
    except OSError as ex:
        e = ex.errno
    rc = p.wait(10)
    out(result=ename(e), returncode=rc)


class Attr(ctypes.Structure):
    _fields_ = [("fs", ctypes.c_uint64), ("net", ctypes.c_uint64), ("scoped", ctypes.c_uint64)]


def cmd_scope_abstract(argv):
    libc = ctypes.CDLL(None, use_errno=True)
    libc.syscall.restype = ctypes.c_long
    attr = Attr(0, 0, 1)  # LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET
    fd = libc.syscall(444, ctypes.byref(attr), ctypes.c_size_t(ctypes.sizeof(attr)), 0)
    if fd < 0:
        out(result="create_ruleset " + ename(ctypes.get_errno()))
        sys.exit(2)
    libc.prctl(38, 1, 0, 0, 0)  # PR_SET_NO_NEW_PRIVS (bwrap set it already)
    if libc.syscall(446, fd, 0) != 0:
        out(result="restrict_self " + ename(ctypes.get_errno()))
        sys.exit(2)
    sys.stdout.flush()
    os.execvp(argv[0], argv)


def main():
    cmd, args = sys.argv[1], sys.argv[2:]
    if cmd == "connect":
        cmd_connect(*args)
    elif cmd == "pair":
        cmd_pair()
    elif cmd == "listen":
        cmd_listen(*args)
    elif cmd == "kill-marker":
        cmd_kill_marker(*args)
    elif cmd == "kill-own-child":
        cmd_kill_own_child()
    elif cmd == "scope-abstract":
        cmd_scope_abstract(args)
    else:
        sys.exit(f"unknown command {cmd}")


if __name__ == "__main__":
    main()
