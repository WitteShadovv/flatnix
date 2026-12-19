# SPDX-License-Identifier: GPL-3.0-or-later
#
# Payload of the vm-spawn sub-sandboxes (and of the caller, for comparison):
# prints one JSON object describing the sandbox it runs in, then
#   exit N   exits with status N
#   wait     prints READY, waits for SIGTERM (exit 42) for at most 60 s
#   hold [S] prints READY and sleeps S (default 60) s (killed by the test)
#
# Usage: spawnprobe.py <mark> [exit N | wait | hold [S]] [paths to test...]
import ctypes
import errno
import json
import os
import platform
import signal
import socket
import sys
import time

libc = ctypes.CDLL(None, use_errno=True)


def syscall_errno(nr: int, *args: int) -> int:
    ctypes.set_errno(0)
    r = libc.syscall(nr, *[ctypes.c_long(a) for a in args])
    return 0 if r >= 0 else ctypes.get_errno()


def perf_event_open_errno() -> str:
    nr = {"x86_64": 298, "aarch64": 241}.get(platform.machine(), -1)
    # attr = NULL: EFAULT from the kernel when the filter lets it through,
    # EPERM when Flatpak's filter blocks it (no `devel`).
    return errno.errorcode.get(syscall_errno(nr, 0, 0, -1, -1, 0), "OK")


def personality_errno() -> str:
    # PER_LINUX32 is allowed only with `multiarch`; restore afterwards.
    ctypes.set_errno(0)
    r = libc.personality(ctypes.c_ulong(0x0008))
    e = ctypes.get_errno()
    if r != -1:
        libc.personality(ctypes.c_ulong(0))
        return "OK"
    return errno.errorcode.get(e, str(e))


def status_field(name: str) -> str:
    with open("/proc/self/status") as f:
        for line in f:
            if line.startswith(name + ":"):
                return line.split(":", 1)[1].strip()
    return ""


def keyfile(path: str) -> dict[str, dict[str, str]]:
    out: dict[str, dict[str, str]] = {}
    sec = None
    try:
        with open(path) as f:
            for line in f:
                line = line.rstrip("\n")
                if line.startswith("[") and line.endswith("]"):
                    sec = line[1:-1]
                    out[sec] = {}
                elif "=" in line and sec is not None:
                    k, v = line.split("=", 1)
                    out[sec][k] = v
    except OSError as e:
        out["error"] = {"msg": str(e)}
    return out


def wayland_stat(rt: str) -> str | None:
    """dev:ino of the socket $WAYLAND_DISPLAY names (as `stat -L -c %d:%i`)."""
    wl = os.environ.get("WAYLAND_DISPLAY", "")
    if not wl:
        return None
    try:
        st = os.stat(wl if wl.startswith("/") else os.path.join(rt, wl))
    except OSError as e:
        return "ERR " + errno.errorcode.get(e.errno or 0, str(e))
    return f"{st.st_dev}:{st.st_ino}"


def main() -> None:
    mark = sys.argv[1] if len(sys.argv) > 1 else "probe"
    mode = sys.argv[2] if len(sys.argv) > 2 else "exit"
    rest = sys.argv[3:]
    code = 0
    hold_s = 60
    if mode == "exit":
        code = int(rest[0]) if rest else 0
        rest = rest[1:]
    elif mode == "hold" and rest and rest[0].isdigit():
        hold_s = int(rest[0])
        rest = rest[1:]
    home = os.environ.get("HOME", "")
    rt = os.environ.get("XDG_RUNTIME_DIR", "")
    try:
        ifaces = sorted(n for _i, n in socket.if_nameindex())
    except OSError:
        ifaces = []
    pids = sorted(int(p) for p in os.listdir("/proc") if p.isdigit())
    res = {
        "mark": mark,
        "argv": sys.argv,
        "cwd": os.getcwd(),
        "pid": os.getpid(),
        "uid": os.getuid(),
        "env": dict(os.environ),
        "info": keyfile("/.flatpak-info"),
        "ifaces": ifaces,
        "home_list": sorted(os.listdir(home)) if home and os.path.isdir(home) else None,
        "runtime_list": sorted(os.listdir(rt)) if rt and os.path.isdir(rt) else None,
        "seccomp": status_field("Seccomp"),
        "seccomp_filters": status_field("Seccomp_filters"),
        "no_new_privs": status_field("NoNewPrivs"),
        "perf_event_open": perf_event_open_errno(),
        "personality32": personality_errno(),
        "pids": pids[:50],
        "npids": len(pids),
        "exists": {p: os.path.lexists(p) for p in rest},
        "readable": {},
        "writable": {},
        "tmp_list": sorted(os.listdir("/tmp")),
        "nix_store_count": len(os.listdir("/nix/store")) if os.path.isdir("/nix/store") else -1,
        "caps": {c: status_field(c) for c in ("CapInh", "CapPrm", "CapEff", "CapAmb")},
        "wl_stat": wayland_stat(rt),
    }
    for p in rest:
        try:
            with open(p, errors="replace") as f:
                res["readable"][p] = f.read(200)
        except OSError as e:
            res["readable"][p] = "ERR " + errno.errorcode.get(e.errno or 0, str(e))
        try:
            with open(p, "a"):
                pass
            res["writable"][p] = True
        except OSError:
            res["writable"][p] = False
    print(json.dumps(res), flush=True)
    if mode == "wait":
        got = []

        def on_term(signum, _frame):
            got.append(signum)

        signal.signal(signal.SIGTERM, on_term)
        print("READY", flush=True)
        t0 = time.time()
        while not got and time.time() - t0 < 60:
            time.sleep(0.1)
        print("GOT-SIGTERM" if got else "NO-SIGNAL", flush=True)
        sys.exit(42 if got else 3)
    if mode == "hold":
        print("READY", flush=True)
        time.sleep(hold_s)
    sys.exit(code)


main()
