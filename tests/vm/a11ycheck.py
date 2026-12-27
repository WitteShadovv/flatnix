# SPDX-License-Identifier: GPL-3.0-or-later
"""AT-SPI (a11y) bus helper for the vm-sockets test.

a11ycheck.py inside [UNIQUE]   in the sandbox: JSON report of what the
                               proxied a11y bus ($AT_SPI_BUS_ADDRESS) allows
a11ycheck.py host [UNIQUE]     the same report on the host, against the real
                               a11y bus (org.a11y.Bus.GetAddress), as control
a11ycheck.py own NAME FILE     on the host: own NAME on the real a11y bus,
                               write the connection's unique name to FILE,
                               and serve (Peer.Ping) until killed
"""

import json
import os
import stat
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

REGISTRY = "org.a11y.atspi.Registry"
SECRET = "org.flatnix.A11ySecret"
OWN = "org.flatnix.A11yOwn"
FLAGS = (
    Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION
)


def host_address() -> str:
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    v = bus.call_sync(
        "org.a11y.Bus",
        "/org/a11y/bus",
        "org.a11y.Bus",
        "GetAddress",
        None,
        GLib.VariantType("(s)"),
        Gio.DBusCallFlags.NONE,
        10000,
        None,
    )
    return v.unpack()[0]


def call(conn, dest, path, iface, method, params=None, reply=None) -> dict:
    try:
        v = conn.call_sync(
            dest,
            path,
            iface,
            method,
            params,
            GLib.VariantType(reply) if reply else None,
            Gio.DBusCallFlags.NONE,
            10000,
            None,
        )
        return {"ok": True, "value": v.unpack() if v is not None else None}
    except GLib.Error as e:
        return {"ok": False, "error": Gio.DBusError.get_remote_error(e), "message": e.message}


def report(address: str | None, unique: str | None) -> dict:
    rt = os.environ.get("XDG_RUNTIME_DIR", "")
    res: dict = {
        "address": address,
        "env": os.environ.get("AT_SPI_BUS_ADDRESS"),
        "runtime_at_spi": os.path.exists(f"{rt}/at-spi"),
    }
    try:
        res["flatpak_socket"] = stat.S_ISSOCK(os.stat("/run/flatpak/at-spi-bus").st_mode)
    except OSError as e:
        res["flatpak_socket"] = e.strerror
    if not address:
        return res
    try:
        conn = Gio.DBusConnection.new_for_address_sync(address, FLAGS, None, None)
    except GLib.Error as e:
        res["connect"] = e.message
        return res
    res["connect"] = "OK"
    res["unique_name"] = conn.get_unique_name()
    dbus = ("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus")
    r = call(conn, *dbus, "ListNames", None, "(as)")
    res["list_names"] = sorted(r["value"][0]) if r["ok"] else r
    # allowed by Flatpak's fixed rules
    res["registered_events"] = call(
        conn, REGISTRY, "/org/a11y/atspi/registry", REGISTRY, "GetRegisteredEvents"
    )
    # same peer, a method no rule allows
    res["registry_introspect"] = call(
        conn,
        REGISTRY,
        "/org/a11y/atspi/registry",
        "org.freedesktop.DBus.Introspectable",
        "Introspect",
    )
    res["registry_ping"] = call(
        conn, REGISTRY, "/org/a11y/atspi/registry", "org.freedesktop.DBus.Peer", "Ping"
    )
    ping = ("/", "org.freedesktop.DBus.Peer", "Ping")
    res["ping_secret"] = call(conn, SECRET, *ping)
    if unique:
        res["ping_secret_unique"] = call(conn, unique, *ping)
    res["request_name"] = call(conn, *dbus, "RequestName", GLib.Variant("(su)", (OWN, 4)), "(u)")
    conn.close_sync(None)
    return res


def main() -> None:
    mode = sys.argv[1]
    if mode == "own":
        name, out = sys.argv[2], sys.argv[3]
        conn = Gio.DBusConnection.new_for_address_sync(host_address(), FLAGS, None, None)
        r = call(
            conn,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
            GLib.Variant("(su)", (name, 4)),
            "(u)",
        )
        if not r["ok"] or r["value"][0] != 1:
            sys.exit(f"RequestName {name}: {r}")
        with open(out + ".tmp", "w") as f:
            f.write(conn.get_unique_name())
        os.rename(out + ".tmp", out)
        GLib.MainLoop().run()
        return
    unique = sys.argv[2] if len(sys.argv) > 2 else None
    if mode == "inside":
        address = os.environ.get("AT_SPI_BUS_ADDRESS")
    else:
        address = host_address()
    json.dump(report(address, unique), sys.stdout, sort_keys=True)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
    # end without Python's own shutdown, which can abort ("gilstate_tss_set")
    # while threads of GLib still run
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(0)
