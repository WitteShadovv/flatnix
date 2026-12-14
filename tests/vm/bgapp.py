# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-background test app (runs inside its flatnix sandbox). Modes:
#
#   (no arguments)                 marker "default"
#   marker <tag> [args...]         write $XDG_DATA_HOME/bg-marker-<tag>.json
#                                  (argv, /.flatpak-info, pid, the contents of
#                                  absolute-path arguments) and exit
#   hold <tag>                     write the marker, call Background.SetStatus,
#                                  then wait for $XDG_DATA_HOME/release-<tag>
#   request <cmd> [args...]        Background.RequestBackground with
#                                  autostart and commandline [cmd, args...]
#   dl-install <suffix> <exec> [lines]
#                                  DynamicLauncher.PrepareInstall + Install of
#                                  <appId>.<suffix>.desktop with Exec=<exec>
#                                  (and more entry lines, `\n`-separated),
#                                  then DynamicLauncher.Launch
#
# The D-Bus calls print one JSON line on stdout.

import json
import os
import struct
import sys
import time
import zlib

from gi.repository import Gio, GLib

DESKTOP = "org.freedesktop.portal.Desktop"
PATH = "/org/freedesktop/portal/desktop"
TIMEOUT = 60


def data_dir():
    return os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")


def flatpak_info():
    try:
        with open("/.flatpak-info", encoding="utf-8") as f:
            return f.read()
    except OSError as e:
        return {"error": e.strerror}


def app_id():
    info = flatpak_info()
    if isinstance(info, str):
        for line in info.splitlines():
            if line.startswith("name="):
                return line[len("name=") :]
    raise SystemExit("not in a sandbox (no /.flatpak-info)")


def _try_read(p):
    try:
        with open(p, encoding="utf-8") as f:
            return f.read()
    except OSError as e:
        return {"error": e.strerror}


def marker(tag):
    path = os.path.join(data_dir(), f"bg-marker-{tag}.json")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(
            {
                "argv": sys.argv[1:],
                "flatpak_info": flatpak_info(),
                "pid": os.getpid(),
                "xdg_data_home": os.environ.get("XDG_DATA_HOME"),
                "read": {a: _try_read(a) for a in sys.argv[1:] if a.startswith("/")},
            },
            f,
        )
    os.rename(tmp, path)


def request(bus, iface, method, args, token):
    """Call a portal method that answers through a Request object and wait
    for its Response."""
    sender = bus.get_unique_name()[1:].replace(".", "_")
    handle = f"{PATH}/request/{sender}/{token}"
    loop = GLib.MainLoop()
    result = {}

    def on_response(_conn, _sender, _path, _iface, _signal, params):
        result["response"], result["results"] = params.unpack()
        loop.quit()

    sub = bus.signal_subscribe(
        DESKTOP,
        "org.freedesktop.portal.Request",
        "Response",
        handle,
        None,
        Gio.DBusSignalFlags.NONE,
        on_response,
    )
    ret = bus.call_sync(DESKTOP, PATH, iface, method, args, None, 0, TIMEOUT * 1000, None)
    got = ret.unpack()[0]
    if got != handle:
        raise SystemExit(f"unexpected request handle {got} (expected {handle})")
    GLib.timeout_add_seconds(TIMEOUT, loop.quit)
    loop.run()
    bus.signal_unsubscribe(sub)
    if "response" not in result:
        raise SystemExit(f"{method}: no Response within {TIMEOUT}s")
    return result


def png(size=64):
    """A small valid PNG (a filled square)."""

    def chunk(kind, data):
        c = struct.pack(">I", len(data)) + kind + data
        return c + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    raw = b"".join(b"\x00" + b"\x20\x80\xc0" * size for _ in range(size))
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(raw))
        + chunk(b"IEND", b"")
    )


def main(argv):
    mode = argv[1] if len(argv) > 1 else "default"
    if mode == "default":
        marker("default")
        return
    if mode == "marker":
        marker(argv[2])
        return
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    if mode == "hold":
        tag = argv[2]
        marker(tag)
        status = None
        try:
            bus.call_sync(
                DESKTOP,
                PATH,
                "org.freedesktop.portal.Background",
                "SetStatus",
                GLib.Variant("(a{sv})", ({"message": GLib.Variant("s", f"flatnix {tag}")},)),
                None,
                0,
                TIMEOUT * 1000,
                None,
            )
            status = "ok"
        except GLib.Error as e:
            status = e.message
        print(json.dumps({"set_status": status}), flush=True)
        release = os.path.join(data_dir(), f"release-{tag}")
        while not os.path.exists(release):
            time.sleep(0.2)
        return
    if mode == "request":
        token = f"flatnixbg{os.getpid()}"
        opts = {
            "handle_token": GLib.Variant("s", token),
            "reason": GLib.Variant("s", "flatnix VM test"),
            "autostart": GLib.Variant("b", True),
            "commandline": GLib.Variant("as", argv[2:]),
            "dbus-activatable": GLib.Variant("b", False),
        }
        r = request(
            bus,
            "org.freedesktop.portal.Background",
            "RequestBackground",
            GLib.Variant("(sa{sv})", ("", opts)),
            token,
        )
        print(json.dumps(r), flush=True)
        return
    if mode == "dl-install":
        suffix, exec_line = argv[2], argv[3]
        token = f"flatnixdl{os.getpid()}"
        icon = Gio.BytesIcon.new(GLib.Bytes.new(png())).serialize()
        r = request(
            bus,
            "org.freedesktop.portal.DynamicLauncher",
            "PrepareInstall",
            GLib.Variant(
                "(ssva{sv})",
                ("", "flatnix launcher", icon, {"handle_token": GLib.Variant("s", token)}),
            ),
            token,
        )
        out = {"prepare": r}
        if r["response"] == 0:
            desktop_id = f"{app_id()}.{suffix}.desktop"
            entry = f"[Desktop Entry]\nType=Application\nName=x\nExec={exec_line}\n"
            if len(argv) > 4:
                entry += argv[4].replace("\\n", "\n") + "\n"
            install_token = r["results"]["token"]
            for method, args in (
                ("Install", GLib.Variant("(sssa{sv})", (install_token, desktop_id, entry, {}))),
                ("Launch", GLib.Variant("(sa{sv})", (desktop_id, {}))),
            ):
                try:
                    bus.call_sync(
                        DESKTOP,
                        PATH,
                        "org.freedesktop.portal.DynamicLauncher",
                        method,
                        args,
                        None,
                        0,
                        TIMEOUT * 1000,
                        None,
                    )
                    out[method] = "ok"
                except GLib.Error as e:
                    out[method] = e.message
                    break
        print(json.dumps(out), flush=True)
        return
    raise SystemExit(f"unknown mode {mode}")


if __name__ == "__main__":
    main(sys.argv)
