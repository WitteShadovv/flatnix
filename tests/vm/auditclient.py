# SPDX-License-Identifier: GPL-3.0-or-later
"""In-sandbox D-Bus client for vm-audit.

    auditclient ACTION...

ACTION is `talk:NAME` (org.freedesktop.DBus.Peer.Ping to NAME) or
`own:NAME` (RequestName with dbus-python's BusName). Prints one JSON object
with "ok" or the D-Bus error name for every action.
"""

import json
import sys

import dbus
import dbus.service

bus = dbus.SessionBus()
out = {}
for action in sys.argv[1:]:
    kind, _, name = action.partition(":")
    try:
        if kind == "talk":
            bus.call_blocking(name, "/", "org.freedesktop.DBus.Peer", "Ping", "", [], timeout=10)
        elif kind == "own":
            dbus.service.BusName(name, bus)
        else:
            raise SystemExit(f"unknown action {action}")
        out[action] = "ok"
    except dbus.exceptions.DBusException as e:
        out[action] = e.get_dbus_name()
print(json.dumps(out), flush=True)
