#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Flags validators anchored with `^...$` (`just py-lint`): a pattern that
# starts with `^` and ends with `$`, given to re.compile, re.match,
# re.fullmatch or re.search.
# Python's `$` also matches before a trailing newline, so `re.match(r"^x$")`
# accepts "x\n": a validator written that way lets a value with a trailing
# newline through (a D-Bus name, an app ID, an environment variable name, a
# path written into a script or a key file). Anchor the end with `\Z`, or
# call `fullmatch` without anchors. Patterns with the MULTILINE flag
# (`(?m)` or `re.M`) are line searches and are not flagged.
#
#   scripts/lint-regex-anchors.py FILE.py...

import ast
import sys

RE_FUNCS = {"compile", "match", "fullmatch", "search"}


def ends_with_dollar(p):
    """A trailing `$` that is not escaped (an odd number of backslashes
    before it escapes it)."""
    if not p.endswith("$"):
        return False
    n = len(p) - 1
    k = 0
    while n - 1 - k >= 0 and p[n - 1 - k] == "\\":
        k += 1
    return k % 2 == 0


def anchored(p):
    """`^` at the start (after inline flags such as `(?i)`): a validator."""
    while p.startswith("(?") and ")" in p and p[2 : p.find(")")].isalpha():
        p = p[p.find(")") + 1 :]
    return p.startswith("^")


def multiline(call, p):
    if "(?m" in p or (p.startswith("(?") and "m" in p[2 : p.find(")")]):
        return True
    for a in list(call.args[1:]) + [k.value for k in call.keywords]:
        for n in ast.walk(a):
            if isinstance(n, ast.Attribute) and n.attr in ("M", "MULTILINE"):
                return True
    return False


def pattern_of(node):
    if isinstance(node, ast.Constant) and isinstance(node.value, (str, bytes)):
        v = node.value
        return v.decode("latin-1") if isinstance(v, bytes) else v
    return None


def check(path):
    with open(path, encoding="utf-8") as f:
        tree = ast.parse(f.read(), path)
    bad = []
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call) or not node.args:
            continue
        fn = node.func
        if not (
            isinstance(fn, ast.Attribute)
            and fn.attr in RE_FUNCS
            and isinstance(fn.value, ast.Name)
            and fn.value.id == "re"
        ):
            continue
        p = pattern_of(node.args[0])
        if p is None or not anchored(p) or not ends_with_dollar(p) or multiline(node, p):
            continue
        bad.append(
            f"{path}:{node.lineno}: regex {p!r} ends with `$`, which also matches"
            " before a trailing newline; use `\\Z` (or fullmatch without anchors)"
        )
    return bad


def main(argv):
    bad = []
    for path in argv:
        bad.extend(check(path))
    for b in bad:
        print(b)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
