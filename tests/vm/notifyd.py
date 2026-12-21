# SPDX-License-Identifier: GPL-3.0-or-later
"""Notification daemon stub for vm-dbus-names (notifyBlocked).

    notifyd FILE

Owns org.freedesktop.Notifications on the session bus and appends one JSON
object per Notify call to FILE: the app name, summary, body, actions and
the sender's unique name. Runs on the host, never in a sandbox.
"""

import json
import sys

import gi

gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib  # noqa: E402

XML = """
<node>
  <interface name="org.freedesktop.Notifications">
    <method name="Notify">
      <arg type="s" direction="in"/><arg type="u" direction="in"/>
      <arg type="s" direction="in"/><arg type="s" direction="in"/>
      <arg type="s" direction="in"/><arg type="as" direction="in"/>
      <arg type="a{sv}" direction="in"/><arg type="i" direction="in"/>
      <arg type="u" direction="out"/>
    </method>
    <method name="GetCapabilities"><arg type="as" direction="out"/></method>
    <method name="GetServerInformation">
      <arg type="s" direction="out"/><arg type="s" direction="out"/>
      <arg type="s" direction="out"/><arg type="s" direction="out"/>
    </method>
    <method name="CloseNotification"><arg type="u" direction="in"/></method>
  </interface>
</node>
"""

out_path = sys.argv[1]
counter = [0]


def on_call(_conn, sender, _path, _iface, method, params, inv):
    if method == "Notify":
        app, _replaces, _icon, summary, body, actions, _hints, _timeout = params.unpack()
        counter[0] += 1
        with open(out_path, "a") as f:
            f.write(
                json.dumps(
                    {
                        "app": app,
                        "summary": summary,
                        "body": body,
                        "actions": actions,
                        "sender": sender,
                    }
                )
                + "\n"
            )
        inv.return_value(GLib.Variant("(u)", (counter[0],)))
    elif method == "GetCapabilities":
        inv.return_value(GLib.Variant("(as)", (["body"],)))
    elif method == "GetServerInformation":
        inv.return_value(GLib.Variant("(ssss)", ("flatnix-vmtest-notifyd", "flatnix", "1", "1.2")))
    else:
        inv.return_value(None)


def on_bus(conn, _name):
    info = Gio.DBusNodeInfo.new_for_xml(XML)
    conn.register_object("/org/freedesktop/Notifications", info.interfaces[0], on_call, None, None)


Gio.bus_own_name(
    Gio.BusType.SESSION,
    "org.freedesktop.Notifications",
    Gio.BusNameOwnerFlags.NONE,
    on_bus,
    None,
    lambda *_: sys.exit(1),
)
GLib.MainLoop().run()
