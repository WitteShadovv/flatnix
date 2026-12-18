#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""What changed between two Flathub permission databases.

  changes.py summary PREV_DIR NEW_DIR   # Markdown: the refresh pull request's list
  changes.py targets PREV_DIR NEW_DIR   # "ARCH APPID" lines: what update.sh
                                        # --validate checks with flatpak

PREV_DIR and NEW_DIR hold flathub-permissions.json and desktop-id-index.json
(a missing file counts as empty). The weekly workflow
(.github/workflows/db-update.yml) prints `summary` into the pull request;
update.sh --validate runs tests/validate.py on every `targets` line, on top
of its fixed and random sample. Every app that `summary` lists as added or
with changed permissions is among the `targets`, so the apps a person is
asked to review are among the ones flatpak confirmed.
"""

import json
import os
import sys

# The fields that make an app's sandbox: finish-args (context, buses,
# environment, USB, policy), per-arch permissions (an aarch64-only widening)
# and the [X-DConf] defaults the sandbox gets.
PERMISSION_KEYS = (
    "context",
    "sessionBus",
    "systemBus",
    "environment",
    "usb",
    "policy",
    "archOverrides",
    "dconf",
)
INDEX_TABLES = ("byDesktopId", "byMetainfoId", "byBinary")


def permissions(entry):
    return {k: entry.get(k) for k in PERMISSION_KEYS}


def diff(old, new):
    """Apps added, removed, with changed permissions, and (of the others
    present in both) with a changed commit on some arch, each sorted."""
    both = set(old) & set(new)
    changed = {a for a in both if permissions(old[a]) != permissions(new[a])}
    return {
        "added": sorted(set(new) - set(old)),
        "removed": sorted(set(old) - set(new)),
        "permissionsChanged": sorted(changed),
        "commitChanged": sorted(
            a
            for a in both - changed
            if (old[a].get("commits") or {}) != (new[a].get("commits") or {})
        ),
    }


def _fields(entry):
    """An entry without what tells where it was built: commits and arches
    (an arch gained has a new commit there)."""
    return {k: v for k, v in entry.items() if k not in ("commits", "arches")}


def validation_targets(old, new):
    """Sorted (arch, appid) pairs to cross-check with flatpak: an added app,
    or one with any field other than its commits and arches changed (permissions, but
    also runtime, extensions, end of life, subset membership, or what a
    changed scraper reads), on each of its arches; an app whose commit
    alone changed, on the arches where it changed (or that it gained)."""
    out = set()
    for a, e in new.items():
        arches = e.get("arches") or []
        if a not in old or _fields(old[a]) != _fields(e):
            out.update((arch, a) for arch in arches)
            continue
        oc, nc = old[a].get("commits") or {}, e.get("commits") or {}
        out.update((arch, a) for arch in arches if oc.get(arch) != nc.get(arch))
    return sorted(out)


def mapping_changes(old_index, new_index):
    """A desktop or metainfo ID or a binary that now maps to another app
    gives the Nix package that ships it another app's permissions."""
    out = []
    for table in INDEX_TABLES:
        o, n = old_index.get(table) or {}, new_index.get(table) or {}
        for k in sorted(set(o) | set(n)):
            if o.get(k) != n.get(k):
                out.append(f"{table} {k}: {o.get(k)} -> {n.get(k)}")
    return out


def summary(old, new, old_index, new_index, limit=300):
    d = diff(old, new)
    lines = []

    def section(title, items):
        lines.append(f"### {title}: {len(items):d}\n")
        lines.extend(f"- `{a}`" for a in items[:limit])
        if len(items) > limit:
            lines.append(f"- ... and {len(items) - limit:d} more")
        lines.append("")

    section("Permissions changed", d["permissionsChanged"])
    section("Added", d["added"])
    section("Removed", d["removed"])
    section(
        "Desktop/metainfo ID and binary mappings changed", mapping_changes(old_index, new_index)
    )
    return "\n".join(lines)


def load(directory, name):
    try:
        with open(os.path.join(directory, name), encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        return {}


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if len(argv) != 3 or argv[0] not in ("summary", "targets"):
        print(__doc__.strip(), file=sys.stderr)
        return 2
    cmd, prev, new = argv
    old_db = load(prev, "flathub-permissions.json")
    new_db = load(new, "flathub-permissions.json")
    if cmd == "targets":
        for arch, app in validation_targets(old_db, new_db):
            print(arch, app)
    else:
        print(
            summary(
                old_db,
                new_db,
                load(prev, "desktop-id-index.json"),
                load(new, "desktop-id-index.json"),
            )
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
