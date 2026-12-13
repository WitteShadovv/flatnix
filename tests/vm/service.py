# SPDX-License-Identifier: LGPL-2.1-or-later
"""Minimal session-bus service for the flatnix VM tests.

    <pname>-service NAME [--forever]

Owns NAME on the session bus. On acquisition it writes
$XDG_DATA_HOME/activated.json (inside a flatnix sandbox that is
~/.var/app/<appId>/data; unsandboxed it is ~/.local/share) with the content
of /.flatpak-info, so the host can tell whether D-Bus activation started the
sandboxed or the raw copy of the service, plus what that copy is confined by
(seccomp and NoNewPrivs, unshare(CLONE_NEWUSER), the /nix/store listing,
home and host paths), so the activation path is held to the same rules as a
direct launch. GDBus answers
org.freedesktop.DBus.Peer.Ping on every object path, so a Ping to NAME is
enough to trigger activation. Exits after 120 s unless --forever.
"""

import errno
import json
import os
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402


def try_unshare_newuser():
    """unshare(CLONE_NEWUSER) in a forked child; "OK" or the errno name."""
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        try:
            os.unshare(os.CLONE_NEWUSER)
            msg = "OK"
        except OSError as e:
            msg = errno.errorcode.get(e.errno or 0, str(e.errno))
        os.write(w, msg.encode())
        os._exit(0)
    os.close(w)
    with os.fdopen(r) as f:
        msg = f.read()
    _, status = os.waitpid(pid, 0)
    return f"signal:{os.WTERMSIG(status):d}" if os.WIFSIGNALED(status) else msg


def confinement():
    status = {}
    try:
        with open("/proc/self/status") as f:
            for line in f:
                k, _, v = line.partition(":")
                if k in ("Seccomp", "NoNewPrivs", "CapEff"):
                    status[k] = v.strip()
    except OSError:
        pass
    try:
        store = sorted(os.listdir("/nix/store"))
    except OSError as e:
        store = {"error": errno.errorcode.get(e.errno or 0, str(e.errno))}
    home = os.environ.get("HOME", "")
    paths = [
        home + "/.ssh",
        home + "/secret.txt",
        "/run/current-system",
        "/nix/var",
        "/etc/nixos",
        "/tmp/vmtest-host-tmp",
    ]
    try:
        with open("/proc/net/dev") as f:
            ifaces = sorted(ln.split(":", 1)[0].strip() for ln in f.read().splitlines()[2:])
    except OSError:
        ifaces = None
    return {
        "status": status,
        "unshare_newuser": try_unshare_newuser(),
        "nix_store": store,
        "exists": {p: os.path.lexists(p) for p in paths},
        "interfaces": ifaces,
    }


def main():
    name = sys.argv[1]
    forever = "--forever" in sys.argv[2:]
    loop = GLib.MainLoop()

    def acquired(_conn, n):
        if forever:
            return
        d = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
        os.makedirs(d, exist_ok=True)
        info = None
        if os.path.exists("/.flatpak-info"):
            with open("/.flatpak-info") as f:
                info = f.read()
        with open(os.path.join(d, "activated.json.tmp"), "w") as f:
            json.dump(
                {
                    "name": n,
                    "pid": os.getpid(),
                    "flatpak_info": info,
                    "env": dict(os.environ),
                    "confinement": confinement(),
                },
                f,
            )
        os.rename(os.path.join(d, "activated.json.tmp"), os.path.join(d, "activated.json"))

    def lost(_conn, _n):
        loop.quit()

    Gio.bus_own_name(Gio.BusType.SESSION, name, Gio.BusNameOwnerFlags.NONE, None, acquired, lost)
    if not forever:
        GLib.timeout_add_seconds(120, loop.quit)
    loop.run()
    return 0


if __name__ == "__main__":
    sys.exit(main())
