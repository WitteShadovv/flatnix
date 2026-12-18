# SPDX-License-Identifier: GPL-3.0-or-later
#
# Build the flatnix app index (/etc/flatnix/apps.json, Home Manager's own):
# app id -> profile, from the share/flatnix/<appId>.profile.json files of
# the installed packages, for every user ("apps") and per user ("users").
# flatnix-migrate and the `flatpak` shim read it (docs/configuration.md,
# "Moving existing app data"; docs/architecture.md 6.15).
#
#   python3 -I app-index.py <attrs.json> <out>
#
# <attrs.json> (structured attrs): {"flatnix": {"storeDir": "/nix/store",
#   "apps": [<package output>...], "users": {"<name>": [<package output>...]}}}
#
# Only profiles whose realpath is in the store, that parse, carry the app id
# of their file name and are not command-line sandboxes are indexed. An app
# id that two different profiles claim in the same section is recorded as
# null: readers refuse it rather than choosing.

import json
import os
import re
import sys

APP_ID_RE = re.compile(
    r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)+\.[A-Za-z_-][A-Za-z0-9_-]*\Z"
)
SUFFIX = ".profile.json"


def is_valid_app_id(s):
    return len(s) <= 255 and APP_ID_RE.match(s) is not None


def in_store(store, path):
    return path.startswith(store.rstrip("/") + "/")


def scan(store, outputs, warn):
    found = {}
    conflicts = set()
    for out in outputs:
        d = os.path.join(out, "share/flatnix")
        if not os.path.isdir(d):
            continue
        for name in sorted(os.listdir(d)):
            if not name.endswith(SUFFIX):
                continue
            app_id = name[: -len(SUFFIX)]
            if not is_valid_app_id(app_id):
                continue
            real = os.path.realpath(os.path.join(d, name))
            if not in_store(store, real) or not os.path.isfile(real):
                warn(f"{d}/{name}: {real} is not a file in {store}; not indexed")
                continue
            try:
                with open(real, encoding="utf-8") as f:
                    profile = json.load(f)
            except (OSError, ValueError) as e:
                warn(f"{real}: {e}; not indexed")
                continue
            if not isinstance(profile, dict) or profile.get("appId") != app_id:
                warn(f"{real}: appId is not {app_id}; not indexed")
                continue
            if "cli" in profile:
                continue
            if app_id in found and found[app_id] != real:
                conflicts.add(app_id)
            found.setdefault(app_id, real)
    for app_id in sorted(conflicts):
        warn(f"{app_id} is provided by more than one package; recorded as ambiguous")
        found[app_id] = None
    return dict(sorted(found.items()))


def main(argv):
    with open(argv[1], encoding="utf-8") as f:
        attrs = json.load(f)["flatnix"]
    store = attrs["storeDir"]

    def warn(msg):
        print(f"flatnix app index: {msg}", file=sys.stderr)

    index = {
        "schemaVersion": 1,
        "apps": scan(store, attrs.get("apps", []), warn),
        "users": {
            user: scan(store, outputs, warn)
            for user, outputs in sorted(attrs.get("users", {}).items())
        },
    }
    index["users"] = {u: a for u, a in index["users"].items() if a}
    with open(argv[2], "w", encoding="utf-8") as f:
        json.dump(index, f, indent=1, sort_keys=True)
        f.write("\n")


if __name__ == "__main__":
    main(sys.argv)
