# SPDX-License-Identifier: GPL-3.0-or-later
"""Session-bus helper for the vm-sockets test: one connection that owns
several of a desktop shell's names, its own and ordinary services, as
gnome-shell (with mutter) and plasmashell do (launcher/src/run/proxy.rs
SHARED_CONNECTIONS).

sharedconn.py FILE   own the names below on the session bus, write the
                     connection's unique name to FILE, and answer every
                     method of the objects below with "reached
                     <interface>.<method>" until killed
"""

import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

NAMES = (
    "org.gnome.Shell",
    "org.gnome.Mutter.RemoteDesktop",
    "org.gnome.Mutter.IdleMonitor",
    "org.kde.plasmashell",
    "org.freedesktop.Notifications",
)
# object path -> (interface, method): the two services' own objects, and
# other objects of the connection
OBJECTS = {
    "/org/gnome/Mutter/IdleMonitor/Core": ("org.gnome.Mutter.IdleMonitor", "GetIdletime"),
    "/org/freedesktop/Notifications": ("org.freedesktop.Notifications", "GetCapabilities"),
    "/org/gnome/Shell": ("org.flatnix.Test", "Ping"),
    "/org/gnome/Mutter/RemoteDesktop": ("org.flatnix.Test", "Ping"),
    "/PlasmaShell": ("org.flatnix.Test", "Ping"),
}


def reply(_conn, _sender, _path, iface, method, _params, inv):
    inv.return_value(GLib.Variant("(s)", (f"reached {iface}.{method}",)))


def main():
    conn = Gio.bus_get_sync(Gio.BusType.SESSION)
    for path, (iface, method) in OBJECTS.items():
        xml = (
            f'<node><interface name="{iface}"><method name="{method}">'
            '<arg type="s" direction="out"/></method></interface></node>'
        )
        conn.register_object(path, Gio.DBusNodeInfo.new_for_xml(xml).interfaces[0], reply)
    owned = set()
    loop = GLib.MainLoop()

    def acquired(_conn, name):
        owned.add(name)
        if owned == set(NAMES):
            with open(sys.argv[1], "w") as f:
                f.write(conn.get_unique_name())

    def lost(_conn, name):
        print(f"could not own {name}", file=sys.stderr)
        loop.quit()

    for n in NAMES:
        Gio.bus_own_name_on_connection(conn, n, Gio.BusNameOwnerFlags.NONE, acquired, lost)
    loop.run()
    sys.exit(1)


main()
