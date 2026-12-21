# SPDX-License-Identifier: GPL-3.0-or-later
"""In-sandbox tray client for vm-dbus-names.

Does what a dbus-python app does to show a tray item (proton-vpn-gtk-app,
tray_icon.py and tray_indicator.py): checks that a StatusNotifierWatcher
runs, then asks for its item's bus name with dbus.service.BusName. Prints
one JSON object: the PID in the sandbox, whether the watcher is visible, and
for every NAME (`{pid}` is replaced by the PID) "granted" or the D-Bus error
name. A NAME of the form `call:NAME` calls org.freedesktop.DBus.Peer.Ping on
NAME instead of asking for it ("granted" when the call succeeds).

    trayclient NAME...
"""

import json
import os
import sys

import dbus
import dbus.service

pid = os.getpid()
bus = dbus.SessionBus()
dbus_iface = dbus.Interface(
    bus.get_object("org.freedesktop.DBus", "/org/freedesktop/DBus"), "org.freedesktop.DBus"
)
out = {
    "pid": pid,
    "watcher": bool(dbus_iface.NameHasOwner("org.kde.StatusNotifierWatcher")),
    "names": {},
}
for template in sys.argv[1:]:
    name = template.replace("{pid}", str(pid))
    try:
        if name.startswith("call:"):
            bus.call_blocking(
                name[len("call:") :], "/", "org.freedesktop.DBus.Peer", "Ping", "", (), timeout=10
            )
        else:
            dbus.service.BusName(name, bus)
        out["names"][name] = "granted"
    except dbus.exceptions.DBusException as e:
        out["names"][name] = e.get_dbus_name()
print(json.dumps(out))
