# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-dconf, inside the sandbox: what GSettings shows for the test schema
# (path /org/gnome/calculator/) and which backend it uses, as JSON on
# stdout. `write VALUE` also sets `migrated` to VALUE and tries to change
# the locked key.
import json
import os
import sys

from gi.repository import Gio

SETTINGS_DIR = "/etc/glib-2.0/settings"


def main() -> None:
    s = Gio.Settings.new("org.flatnix.VmTestDconf")
    out = {
        "backend": Gio.SettingsBackend.get_default().__gtype__.name,
        "flatpak_info": os.path.exists("/.flatpak-info"),
        "etc": sorted(os.listdir(SETTINGS_DIR)) if os.path.isdir(SETTINGS_DIR) else None,
        "migrated": s.get_string("migrated"),
        "sysdefault": s.get_string("sysdefault"),
        "locked": s.get_int("locked"),
        "locked_writable": s.is_writable("locked"),
    }
    if len(sys.argv) > 2 and sys.argv[1] == "write":
        out["set_migrated"] = s.set_string("migrated", sys.argv[2])
        out["set_locked"] = s.set_int("locked", 99)
        Gio.Settings.sync()
        out["locked_after"] = s.get_int("locked")
    print(json.dumps(out))


main()
