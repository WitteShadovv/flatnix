# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-background: a non-interactive xdg-desktop-portal backend
# (org.freedesktop.impl.portal.desktop.flatnixtest) for the Background and
# DynamicLauncher portals. It never shows anything:
#
#   Background.GetAppState      no app has a window: every app is "background"
#   Background.NotifyBackground "allow" (the test pre-grants in the
#                               permission store, so it is not normally asked)
#   DynamicLauncher.PrepareInstall   accepts the name and icon as given
#   DynamicLauncher.RequestInstallToken  refuses
#
# Every call is logged to /tmp/flatnix-vmtest-portal.log
# ($FLATNIX_VMTEST_PORTAL_LOG).

import os
import sys

from gi.repository import Gio, GLib

NAME = "org.freedesktop.impl.portal.desktop.flatnixtest"
PATH = "/org/freedesktop/portal/desktop"
LOG = os.environ.get("FLATNIX_VMTEST_PORTAL_LOG", "/tmp/flatnix-vmtest-portal.log")

XML = """
<node>
  <interface name="org.freedesktop.impl.portal.Background">
    <method name="GetAppState">
      <arg type="a{sv}" name="apps" direction="out"/>
    </method>
    <method name="NotifyBackground">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="name" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="EnableAutostart">
      <arg type="s" name="app_id" direction="in"/>
      <arg type="b" name="enable" direction="in"/>
      <arg type="as" name="commandline" direction="in"/>
      <arg type="u" name="flags" direction="in"/>
      <arg type="b" name="result" direction="out"/>
    </method>
    <signal name="RunningApplicationsChanged"/>
  </interface>
  <interface name="org.freedesktop.impl.portal.DynamicLauncher">
    <method name="PrepareInstall">
      <arg type="o" name="handle" direction="in"/>
      <arg type="s" name="app_id" direction="in"/>
      <arg type="s" name="parent_window" direction="in"/>
      <arg type="s" name="name" direction="in"/>
      <arg type="v" name="icon_v" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
      <arg type="a{sv}" name="results" direction="out"/>
    </method>
    <method name="RequestInstallToken">
      <arg type="s" name="app_id" direction="in"/>
      <arg type="a{sv}" name="options" direction="in"/>
      <arg type="u" name="response" direction="out"/>
    </method>
    <property name="SupportedLauncherTypes" type="u" access="read"/>
    <property name="version" type="u" access="read"/>
  </interface>
</node>
"""


def log(msg):
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(msg + "\n")


def on_call(_conn, sender, _path, iface, method, params, invocation):
    log(f"{iface}.{method} from {sender}: {params.print_(False)[:300]}")
    if method == "GetAppState":
        invocation.return_value(GLib.Variant("(a{sv})", ({},)))
    elif method == "NotifyBackground":
        invocation.return_value(GLib.Variant("(ua{sv})", (0, {"result": GLib.Variant("u", 1)})))
    elif method == "EnableAutostart":
        invocation.return_value(GLib.Variant("(b)", (False,)))
    elif method == "PrepareInstall":
        name = params.get_child_value(3).get_string()
        icon_v = params.get_child_value(4)
        invocation.return_value(
            GLib.Variant("(ua{sv})", (0, {"name": GLib.Variant("s", name), "icon": icon_v}))
        )
    elif method == "RequestInstallToken":
        invocation.return_value(GLib.Variant("(u)", (2,)))
    else:
        invocation.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", method)


def on_get(_conn, _sender, _path, _iface, prop):
    if prop == "SupportedLauncherTypes":
        return GLib.Variant("u", 1 | 2)
    if prop == "version":
        return GLib.Variant("u", 1)
    return None


def main():
    info = Gio.DBusNodeInfo.new_for_xml(XML)
    loop = GLib.MainLoop()

    def on_bus(conn, _name):
        for iface in info.interfaces:
            conn.register_object(PATH, iface, on_call, on_get, None)

    def on_lost(_conn, _name):
        log("name lost")
        loop.quit()

    Gio.bus_own_name(Gio.BusType.SESSION, NAME, Gio.BusNameOwnerFlags.NONE, on_bus, None, on_lost)
    log("started")
    loop.run()
    return 1


if __name__ == "__main__":
    sys.exit(main())
