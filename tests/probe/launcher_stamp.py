#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Are the committed flatnix captures (reference/flatnix-*.json) as new as
the launcher? reference/launcher-src.sha256 holds a hash of launcher/src as
it was when make-references.sh took them, and the flatnix version (VERSION)
of that tree; this script hashes the tree as it is now and compares.

  launcher_stamp.py            print the hash of launcher/src
  launcher_stamp.py --write    write it to reference/launcher-src.sha256
                               (make-references.sh does, after a capture)
  launcher_stamp.py --check    exit 1, with the regeneration command, when
                               launcher/src changed after the captures
  launcher_stamp.py --check --warn
                               the same as a GitHub warning, exit 0 (CI,
                               until the references are taken again)
  launcher_stamp.py --check-age
                               exit 1 when the captures are from before
                               the previous release line (a 0.3.x capture
                               once VERSION is 0.5.0); --check does this
                               too, and --warn does not soften it

A launcher change alone only warns, since only someone with a Flatpak
installation can take the captures again; captures older than one release
line fail (the flake check probe-compare and the lint job), so that every
release line is compared with Flatpak at least once (docs/releasing.md).

The hash covers every file's path below launcher/src and its bytes, so a
change anywhere in the launcher's source counts (tests/probe/README.md,
"Regenerating the references")."""

import hashlib
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
SRC = os.path.join(ROOT, "launcher", "src")
STAMP = os.path.join(HERE, "reference", "launcher-src.sha256")
VERSION = os.path.join(ROOT, "VERSION")
REGEN = (
    "tests/probe/make-references.sh --flatnix APP_ID=PROFILE.json ... APP_ID@RUNTIME ... "
    "(tests/probe/README.md)"
)


def tree_hash(src: str = SRC) -> str:
    h = hashlib.sha256()
    for d, dirs, files in os.walk(src):
        dirs.sort()
        for f in sorted(files):
            p = os.path.join(d, f)
            rel = os.path.relpath(p, src)
            with open(p, "rb") as fh:
                data = fh.read()
            h.update(f"{rel}\0{len(data)}\0".encode())
            h.update(data)
    return h.hexdigest()


def release_line(version: str) -> tuple[int, int]:
    """(major, minor) of a version such as 0.3.1."""
    parts = version.strip().removeprefix("v").split(".")
    if len(parts) < 2 or not all(p.isdigit() for p in parts[:2]):
        raise ValueError(f"not a version: {version!r}")
    return int(parts[0]), int(parts[1])


def oldest_allowed(current: tuple[int, int]) -> tuple[int, int]:
    """The oldest release line whose captures still count: the one before
    the current line (0.4 for 0.5; for 1.0 any 0.x is too old once 1.0 is
    set, since 0.x has no defined last minor)."""
    major, minor = current
    return (major, minor - 1) if minor > 0 else (major, 0)


def read_stamp(path: str = STAMP) -> tuple[str, str | None]:
    """(hash, flatnix version or None) from the stamp file."""
    with open(path, encoding="utf-8") as f:
        lines = f.read().split("\n")
    version = None
    for line in lines[1:]:
        if line.startswith("flatnix "):
            version = line.removeprefix("flatnix ").strip()
    return lines[0].split()[0], version


def age_problem(stamp_version: str | None, current_version: str) -> str | None:
    """Why captures taken at stamp_version are too old for
    current_version, or None."""
    if stamp_version is None:
        return (
            "tests/probe/reference/launcher-src.sha256 does not say which flatnix version "
            "took the captures"
        )
    then, now = release_line(stamp_version), release_line(current_version)
    if then < oldest_allowed(now):
        return (
            f"the flatnix probe references were taken with flatnix {stamp_version}, more than one "
            f"release line before {current_version}: take them again with {REGEN}"
        )
    return None


def main(argv: list[str]) -> int:
    with open(VERSION, encoding="utf-8") as f:
        version = f.read().strip()
    if "--write" in argv:
        with open(STAMP, "w", encoding="utf-8") as f:
            f.write(f"{tree_hash()}\nflatnix {version}\n")
        return 0
    if "--check" not in argv and "--check-age" not in argv:
        print(tree_hash())
        return 0
    then, then_version = read_stamp()
    old = age_problem(then_version, version)
    if old:
        print(old, file=sys.stderr)
        return 1
    if "--check" not in argv:
        print(
            f"the flatnix probe references were taken with flatnix {then_version} (now {version})"
        )
        return 0
    now = tree_hash()
    if then == now:
        print("the flatnix probe references were taken with this launcher/src")
        return 0
    msg = (
        "launcher/src changed after the flatnix probe references were taken "
        f"(tests/probe/reference/launcher-src.sha256 {then[:12]}, now {now[:12]}): "
        f"take them again with {REGEN}"
    )
    if "--warn" in argv:
        print(f"::warning::{msg}")
        return 0
    print(msg, file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
