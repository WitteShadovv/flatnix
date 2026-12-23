#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Are the committed flatnix captures (reference/flatnix-*.json) as new as
the launcher? reference/launcher-src.sha256 holds a hash of launcher/src as
it was when make-references.sh took them; this script hashes the tree as it
is now and compares.

  launcher_stamp.py            print the hash of launcher/src
  launcher_stamp.py --write    write it to reference/launcher-src.sha256
                               (make-references.sh does, after a capture)
  launcher_stamp.py --check    exit 1, with the regeneration command, when
                               launcher/src changed after the captures
  launcher_stamp.py --check --warn
                               the same as a GitHub warning, exit 0 (CI,
                               until the references are taken again)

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


def main(argv: list[str]) -> int:
    now = tree_hash()
    if "--write" in argv:
        with open(STAMP, "w", encoding="utf-8") as f:
            f.write(now + "\n")
        return 0
    if "--check" not in argv:
        print(now)
        return 0
    with open(STAMP, encoding="utf-8") as f:
        then = f.read().split()[0]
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
