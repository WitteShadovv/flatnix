# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-dconf, inside the sandbox: what GSettings shows for the two test
# schemas and which backend it uses, as JSON on stdout. One schema sits at
# the migrate-path /org/gnome/calculator/, the other at the app ID's own
# path /org/gnome/Calculator/ (dconf paths are case-sensitive). `write
# VALUE` also sets `migrated` to VALUE and tries to change the locked key.
import json
import os
import sys

from gi.repository import Gio

SETTINGS_DIR = "/etc/glib-2.0/settings"


def main() -> None:
    mig = Gio.Settings.new("org.flatnix.VmTestDconf")
    own = Gio.Settings.new("org.flatnix.VmTestDconf.Own")
    out = {
        "backend": Gio.SettingsBackend.get_default().__gtype__.name,
        "flatpak_info": os.path.exists("/.flatpak-info"),
        "etc": sorted(os.listdir(SETTINGS_DIR)) if os.path.isdir(SETTINGS_DIR) else None,
        "migrated": mig.get_string("migrated"),
        "migdefault": mig.get_string("migdefault"),
        "sysdefault": own.get_string("sysdefault"),
        "locked": own.get_int("locked"),
        "locked_writable": own.is_writable("locked"),
    }
    if len(sys.argv) > 2 and sys.argv[1] == "write":
        out["set_migrated"] = mig.set_string("migrated", sys.argv[2])
        out["set_locked"] = own.set_int("locked", 99)
        Gio.Settings.sync()
        out["locked_after"] = own.get_int("locked")
    print(json.dumps(out))


if __name__ == "__main__":
    main()
    # end without Python's own shutdown, which can abort ("gilstate_tss_set")
    # while threads of GLib still run
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(0)
