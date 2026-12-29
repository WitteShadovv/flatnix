#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# The version of flatnix and of its components (docs/releasing.md 1.1).
# Every component (the launcher, flatnix-mkprofile, flatnix-migrate,
# flatnix-seccomp-gen) has the project's version, and its one source is the
# file VERSION at the top of the repository. The Nix packages read it; the
# places that cannot read it keep a copy, listed in COPIES:
#
#   scripts/version.py check        every copy matches VERSION (`just hygiene`)
#   scripts/version.py set <x.y.z>  write VERSION and every copy (`just version`)
#
# The cargo-fuzz crate (launcher/fuzz, never released) and zypak (upstream's
# version) have versions of their own and are not listed.

import re
import sys
from pathlib import Path

FILE = "VERSION"
SEMVER = re.compile(r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")

# (path, pattern): the pattern's one group is the copy of the version. Each
# pattern must match exactly once in its file.
COPIES = [
    # Cargo reads the version only from the manifest (CARGO_PKG_VERSION is
    # the launcher's --version and its flatnix-version in .flatpak-info)
    ("launcher/Cargo.toml", r'(?m)^\[package\]\nname = "flatnix"\nversion = "([^"\n]*)"\n'),
    # the lock files record the crate's version too (cargo --locked)
    ("launcher/Cargo.lock", r'\nname = "flatnix"\nversion = "([^"\n]*)"\n'),
    ("launcher/fuzz/Cargo.lock", r'\nname = "flatnix"\nversion = "([^"\n]*)"\n'),
    # the Python packages also run from the source tree (their unit tests)
    ("lib/mkprofile/flatnix_mkprofile/__init__.py", r'\nVERSION = "([^"\n]*)"\n'),
    ("migrate/flatnix_migrate.py", r'\nVERSION = "([^"\n]*)"\n'),
    # an example to copy that names the latest release
    ("docs/configuration.md", r'/flatnix/archive/v([^"/\n]*)\.tar\.gz"'),
]


def read_version(root):
    """The version in VERSION, or a reason it is not one."""
    path = Path(root) / FILE
    try:
        text = path.read_text(encoding="utf-8")
    except OSError as e:
        return None, f"{FILE}: {e.strerror}"
    if text.endswith("\n") and SEMVER.fullmatch(text[:-1]):
        return text[:-1], None
    return None, f"{FILE}: not one line <major>.<minor>.<patch>: {text!r}"


def find(root, rel, pattern):
    """(text, match) of the one copy in rel, or (None, reason)."""
    try:
        text = (Path(root) / rel).read_text(encoding="utf-8")
    except OSError as e:
        return None, f"{rel}: {e.strerror}"
    matches = list(re.finditer(pattern, text))
    if len(matches) != 1:
        return None, f"{rel}: {len(matches)} copies of the version, expected 1"
    return text, matches[0]


def check(root):
    version, err = read_version(root)
    if err:
        return [err]
    errors = []
    for rel, pattern in COPIES:
        text, m = find(root, rel, pattern)
        if text is None:
            errors.append(m)
        elif m.group(1) != version:
            errors.append(
                f"{rel}: version {m.group(1)!r}, but {FILE} says {version!r}"
                " (scripts/version.py set <version> writes every copy)"
            )
    return errors


def set_version(root, version):
    if not SEMVER.fullmatch(version):
        raise SystemExit(f"not <major>.<minor>.<patch>: {version!r}")
    found = []
    for rel, pattern in COPIES:
        text, m = find(root, rel, pattern)
        if text is None:
            raise SystemExit(m)
        found.append((rel, text, m))
    # nothing is written unless every copy was found
    (Path(root) / FILE).write_text(version + "\n", encoding="utf-8")
    for rel, text, m in found:
        new = text[: m.start(1)] + version + text[m.end(1) :]
        (Path(root) / rel).write_text(new, encoding="utf-8")


def main(argv):
    root = Path(__file__).resolve().parent.parent
    if argv[1:] == ["check"]:
        errors = check(root)
        for e in errors:
            print(e)
        return 1 if errors else 0
    if argv[1:2] == ["set"] and len(argv) == 3:
        set_version(root, argv[2])
        return 0
    print(f"usage: {argv[0]} check | set <major>.<minor>.<patch>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
