# SPDX-License-Identifier: GPL-3.0-or-later
"""Fake display servers and a client for the Spawn display checks
(vm-steam-fhs, docs/spawn.md 5.6). No X11 or Wayland protocol: a server
answers every connection with one marker line, the client reports which
marker it got.

    displayprobe.py serve NAME X_NR WAYLAND_PATH|-
        Listen on the abstract socket @/tmp/.X11-unix/X<X_NR> and, if it can,
        on the path /tmp/.X11-unix/X<X_NR> (as an X server such as
        gamescope's Xwayland does), and on the unix socket WAYLAND_PATH
        (as a nested Wayland compositor does in $XDG_RUNTIME_DIR). The X
        sockets answer "NAME-x", the Wayland socket "NAME-wl". Prints
        "ready" once listening, then serves until killed.

    displayprobe.py connect
        Connect as libxcb does for $DISPLAY (":N": the abstract socket
        first, then the path) and as libwayland-client does for
        $WAYLAND_DISPLAY (a name below $XDG_RUNTIME_DIR, or an absolute
        path). One JSON line: the variables and the marker each server sent
        (or the error).
"""

import json
import os
import socket
import sys
import threading


def serve_one(s: socket.socket, marker: bytes) -> None:
    while True:
        c, _ = s.accept()
        try:
            c.sendall(marker + b"\n")
        finally:
            c.close()


def listen(addr: str) -> socket.socket:
    s = socket.socket(socket.AF_UNIX)
    s.bind(addr)
    s.listen(16)
    return s


def serve(name: str, x_nr: str, wayland: str) -> None:
    x, wl = f"{name}-x".encode(), f"{name}-wl".encode()
    socks = [(listen(f"\0/tmp/.X11-unix/X{x_nr}"), x)]
    try:
        os.makedirs("/tmp/.X11-unix", exist_ok=True)
        socks.append((listen(f"/tmp/.X11-unix/X{x_nr}"), x))
    except OSError as e:
        print(f"no path socket: {e}", file=sys.stderr)
    if wayland != "-":
        socks.append((listen(wayland), wl))
    for s, m in socks[1:]:
        threading.Thread(target=serve_one, args=(s, m), daemon=True).start()
    print("ready", flush=True)
    serve_one(*socks[0])


def read_marker(addr: str) -> str:
    s = socket.socket(socket.AF_UNIX)
    s.settimeout(3)
    try:
        s.connect(addr)
        data = s.recv(256)
        return data.decode(errors="replace").strip() or "connected, no marker"
    finally:
        s.close()


def x11(display: str | None) -> str:
    if not display:
        return "no DISPLAY"
    if not display.startswith(":"):
        return f"not a local display: {display}"
    nr = display[1:].split(".")[0]
    errs = []
    for addr in (f"\0/tmp/.X11-unix/X{nr}", f"/tmp/.X11-unix/X{nr}"):
        try:
            return read_marker(addr)
        except OSError as e:
            errs.append(f"{addr!r}: {e}")
    return "ERR " + "; ".join(errs)


def wayland(name: str | None) -> str:
    if not name:
        return "no WAYLAND_DISPLAY"
    path = (
        name if name.startswith("/") else os.path.join(os.environ.get("XDG_RUNTIME_DIR", ""), name)
    )
    try:
        return read_marker(path)
    except OSError as e:
        return f"ERR {path}: {e}"


def main() -> None:
    if sys.argv[1] == "serve":
        serve(sys.argv[2], sys.argv[3], sys.argv[4])
        return
    d, w = os.environ.get("DISPLAY"), os.environ.get("WAYLAND_DISPLAY")
    print(
        json.dumps(
            {
                "DISPLAY": d,
                "x11": x11(d),
                "WAYLAND_DISPLAY": w,
                "wayland": wayland(w),
                "XAUTHORITY": os.environ.get("XAUTHORITY"),
            }
        ),
        flush=True,
    )


if __name__ == "__main__":
    main()
