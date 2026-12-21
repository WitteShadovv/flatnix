# SPDX-License-Identifier: GPL-3.0-or-later
"""USB portal backend stand-in for vm-host-services.

    usbbackend.py CONSENT LOG

Owns the session-bus name of a portal backend and implements
org.freedesktop.impl.portal.Usb.AcquireDevices, the consent step of
org.freedesktop.portal.Usb: xdg-desktop-portal asks it which of the devices
an app wants to acquire it may have. A desktop's backend asks the user; this
one reads the answer from the file CONSENT at each call ("allow": every
device as requested; anything else, or no file: the user cancelled) and
appends one JSON object per call to LOG (the app id, the devices with their
vendor and product, the access options and the answer). Runs on the host,
never in a sandbox.
"""

import json
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

NAME = "org.freedesktop.impl.portal.desktop.vmtestusb"
XML = """
<node>
  <interface name="org.freedesktop.impl.portal.Usb">
    <method name="AcquireDevices">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="a(sa{sv}a{sv})" name="devices" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
  </interface>
</node>
"""

consent_path, log_path = sys.argv[1], sys.argv[2]


def answer() -> str:
    try:
        with open(consent_path) as f:
            return f.read().strip()
    except OSError:
        return "deny"


def on_call(_conn, _sender, _path, _iface, method, params, inv):
    if method != "AcquireDevices":
        inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)
        return
    handle, _parent, app_id, devices, _options = params.unpack()
    decision = answer()
    entry = {
        "app_id": app_id,
        "handle": handle,
        "decision": decision,
        "devices": [
            {
                "id": dev_id,
                "vendor": info.get("properties", {}).get("ID_VENDOR_ID"),
                "product": info.get("properties", {}).get("ID_MODEL_ID"),
                "device_file": info.get("device-file"),
                "access": access,
            }
            for dev_id, info, access in devices
        ],
    }
    with open(log_path, "a") as f:
        f.write(json.dumps(entry) + "\n")
    if decision == "allow":
        granted = [
            (dev_id, {k: GLib.Variant("b", v) for k, v in access.items() if k == "writable"})
            for dev_id, _info, access in devices
        ]
        results = {"devices": GLib.Variant("a(sa{sv})", granted)}
        inv.return_value(GLib.Variant("(ua{sv})", (0, results)))
    else:
        # 1: the user cancelled the dialog
        inv.return_value(GLib.Variant("(ua{sv})", (1, {})))


def on_bus(conn, _name):
    info = Gio.DBusNodeInfo.new_for_xml(XML)
    conn.register_object("/org/freedesktop/portal/desktop", info.interfaces[0], on_call, None, None)


Gio.bus_own_name(
    Gio.BusType.SESSION,
    NAME,
    Gio.BusNameOwnerFlags.NONE,
    on_bus,
    None,
    lambda *_: sys.exit(1),
)
GLib.MainLoop().run()
