# SPDX-License-Identifier: GPL-3.0-or-later
"""Stand-in for a coding-agent CLI in the vm-cli tests (stdlib only).

ops JSON      run the operations of the JSON list and print one line
              `OPS <json>` with one result per operation:
                ["read", path]            content (str) or "ERR:<errno name>"
                ["write", path, text]     "OK" or "ERR:<errno name>"
                ["replace", path, text]   write a temporary file next to it and
                                          rename it over path: "OK" or "ERR:..."
                ["mkdir", path]           "OK" or "ERR:..."
                ["exists", path]          bool (lstat)
                ["listdir", path]         sorted names or "ERR:..."
                ["env"]                   the environment (dict)
                ["id"]                    HOME, pw_dir, cwd, uid
                ["http", url]             "OK:<body>" or "ERR:<reason>"
                ["unix", path]            "OK" or "ERR:..." (connect)
                ["run", argv...]          [rc, stdout+stderr]
                ["syscalls"]              unshare(NEWUSER), setns, clone3 errno or "OK"
                ["netfilter"]             in a new user+network namespace:
                                          NETLINK_NETFILTER and NETLINK_ROUTE
                                          sockets, IPT_SO_SET_REPLACE,
                                          io_uring_setup(1, NULL): "OK" or
                                          errno name ("unshare_<errno>")
                ["term"]                  curses.setupterm($TERM): "OK" or "ERR:<msg>"
exit N        exit with status N
signal SIG    kill itself with SIG
leave N MARK  start a process in a session of its own that ignores SIGTERM, and
              exit with status N
wait MARK     print READY, sleep; SIGTERM/SIGHUP/SIGINT print "GOT <SIG>"
              and exit 100+N
tty           report the terminal (JSON after "TTY "), try TIOCSTI, then
              read one line and print "READ:<line>"
"""

import ctypes
import errno
import fcntl
import json
import os
import pwd
import signal
import socket
import struct
import subprocess
import sys
import termios
import time
import urllib.request


def err(e: OSError) -> str:
    return "ERR:" + (errno.errorcode.get(e.errno or 0, str(e.errno)))


def op(o: list) -> object:
    k = o[0]
    try:
        if k == "read":
            with open(o[1]) as f:
                return f.read()
        if k == "write":
            with open(o[1], "w") as f:
                f.write(o[2])
            return "OK"
        if k == "replace":
            tmp = o[1] + ".tmp"
            with open(tmp, "w") as f:
                f.write(o[2])
            try:
                os.rename(tmp, o[1])
            finally:
                if os.path.lexists(tmp):
                    os.unlink(tmp)
            return "OK"
        if k == "mkdir":
            os.makedirs(o[1], exist_ok=True)
            return "OK"
        if k == "exists":
            try:
                os.lstat(o[1])
                return True
            except OSError:
                return False
        if k == "listdir":
            return sorted(os.listdir(o[1]))
        if k == "env":
            return dict(os.environ)
        if k == "id":
            return {
                "HOME": os.environ.get("HOME"),
                "pw_dir": pwd.getpwuid(os.getuid()).pw_dir,
                "cwd": os.getcwd(),
                "uid": os.getuid(),
            }
        if k == "http":
            try:
                with urllib.request.urlopen(o[1], timeout=5) as r:
                    return "OK:" + r.read().decode()[:200]
            except Exception as e:
                return "ERR:" + type(e).__name__ + ":" + str(e)[:200]
        if k == "unix":
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.settimeout(3)
            s.connect(o[1])
            s.close()
            return "OK"
        if k == "run":
            p = subprocess.run(o[1:], capture_output=True, text=True, timeout=120)
            return [p.returncode, p.stdout + p.stderr]
        if k == "syscalls":
            libc = ctypes.CDLL(None, use_errno=True)
            res = {}
            for name, nr, args in (
                ("unshare_newuser", "unshare", (0x10000000,)),
                ("setns", "setns", (-1, 0)),
                ("clone3", "clone3", (0, 0)),
            ):
                nrs = {"unshare": 272, "setns": 308, "clone3": 435}
                if os.uname().machine == "aarch64":
                    nrs = {"unshare": 97, "setns": 268, "clone3": 435}
                if name == "unshare_newuser":
                    pid = os.fork()
                    if pid == 0:
                        r = libc.syscall(nrs[nr], *args)
                        os._exit(0 if r == 0 else min(ctypes.get_errno(), 254))
                    _, st = os.waitpid(pid, 0)
                    code = os.waitstatus_to_exitcode(st)
                    res[name] = "OK" if code == 0 else errno.errorcode.get(code, str(code))
                    continue
                r = libc.syscall(nrs[nr], *args)
                res[name] = "OK" if r == 0 else errno.errorcode.get(ctypes.get_errno(), "?")
            return res
        if k == "netfilter":
            r, w = os.pipe()
            pid = os.fork()
            if pid == 0:
                os.close(r)
                libc = ctypes.CDLL(None, use_errno=True)
                if libc.unshare(0x10000000 | 0x40000000) != 0:  # NEWUSER | NEWNET
                    out = {"unshare": errno.errorcode.get(ctypes.get_errno(), "?")}
                else:
                    out = {}
                    for name, args in (
                        ("nl_netfilter", (socket.AF_NETLINK, socket.SOCK_RAW, 12)),
                        ("nl_route", (socket.AF_NETLINK, socket.SOCK_RAW, 0)),
                        ("ipt_replace", (socket.AF_INET, socket.SOCK_DGRAM, 0)),
                    ):
                        try:
                            with socket.socket(*args) as sk:
                                if name == "ipt_replace":
                                    # IPT_SO_SET_REPLACE, too short to change anything
                                    sk.setsockopt(0, 64, b"\0" * 8)
                            out[name] = "OK"
                        except OSError as e:
                            out[name] = errno.errorcode.get(e.errno or 0, str(e.errno))
                    # io_uring_setup(1, NULL): EFAULT when permitted
                    libc.syscall.restype = ctypes.c_long
                    ctypes.set_errno(0)
                    r = libc.syscall(ctypes.c_long(425), ctypes.c_long(1), ctypes.c_long(0))
                    uring_err = errno.errorcode.get(ctypes.get_errno(), "?")
                    out["io_uring"] = "OK" if r >= 0 else uring_err
                os.write(w, json.dumps(out).encode())
                os._exit(0)
            os.close(w)
            data = os.read(r, 4096)
            os.close(r)
            os.waitpid(pid, 0)
            return json.loads(data or b"{}")
        if k == "term":
            import curses

            try:
                curses.setupterm(os.environ.get("TERM"), sys.stdout.fileno())
                return "OK"
            except Exception as e:
                return "ERR:" + str(e)
        return "ERR:unknown-op"
    except OSError as e:
        return err(e)


def tty() -> None:
    fd = sys.stdin.fileno()
    rep: dict[str, object] = {"isatty": os.isatty(fd)}
    try:
        ws = fcntl.ioctl(fd, termios.TIOCGWINSZ, b"\0" * 8)
        rep["rows"], rep["cols"] = struct.unpack("HHHH", ws)[:2]
    except OSError as e:
        rep["winsz"] = err(e)
    try:
        fcntl.ioctl(fd, termios.TIOCSTI, b"x")
        rep["tiocsti"] = "OK"
    except OSError as e:
        rep["tiocsti"] = err(e)
    print("TTY " + json.dumps(rep), flush=True)
    line = sys.stdin.readline().strip()
    print(f"READ:{line}", flush=True)


def wait() -> None:
    def handler(sig: int, _frame: object) -> None:
        print(f"GOT {signal.Signals(sig).name}", flush=True)
        os._exit(100 + sig)

    for s in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
        signal.signal(s, handler)
    print("READY", flush=True)
    while True:
        time.sleep(3600)


def main() -> None:
    cmd = sys.argv[1] if len(sys.argv) > 1 else ""
    if cmd == "ops":
        ops = json.loads(sys.argv[2])
        print("OPS " + json.dumps([op(o) for o in ops]), flush=True)
    elif cmd == "exit":
        sys.exit(int(sys.argv[2]))
    elif cmd == "signal":
        sig = getattr(signal, "SIG" + sys.argv[2])
        signal.signal(sig, signal.SIG_DFL)
        os.kill(os.getpid(), sig)
        time.sleep(5)
    elif cmd == "leave":
        if os.fork() == 0:
            os.setsid()
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            time.sleep(300)
        sys.exit(int(sys.argv[2]))
    elif cmd == "wait":
        wait()
    elif cmd == "tty":
        tty()
    else:
        sys.exit("usage: agent ops JSON | exit N | signal SIG | leave N MARK | wait MARK | tty")


if __name__ == "__main__":
    main()
