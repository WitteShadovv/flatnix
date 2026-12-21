#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Flags launcher tests that skip their checks without saying so (`just
# hygiene`). A test that returns early because the machine lacks something
# (no /bin/sh, no store path, running as root, no seccomp filters) passes
# as `ok`, and libtest captures the `eprintln!` of a passing test: a plain
# `cargo test` shows nothing. The tests report a skip with
# `common::skip(..)` (integration tests, launcher/tests/common) or
# `crate::test_skip(..)` (unit tests), which write `SKIPPED <test>:
# <reason>` past libtest's capture. CONTRIBUTING.md, "Tests", has
# the rule.
#
# Flagged, inside the body of a `#[test]` function:
#   - a bare `return` (`return;`, `else { return }`) without a skip call on
#     its line or on the two code lines above it;
#   - an `eprintln!`, which libtest hides.
# A return that is not a skip (one in a closure or a helper thread) carries
# `skip-ok: <reason>` in a comment on its line or in the comment lines
# right above it.
#
#   scripts/check-test-skips.py FILE...
#   scripts/check-test-skips.py --self-test

import re
import sys

TEST_ATTR = re.compile(r"^\s*#\[test\]")
FN = re.compile(r"\bfn\s+\w+")
BARE_RETURN = re.compile(r"\breturn\s*(;|\}|$)")
EPRINTLN = re.compile(r"\beprintln!")
# a call of the skip helpers (not an iterator's `.skip(n)`)
SKIP_CALL = re.compile(r"(?<![\w.])(test_skip|skip|seccomp_filters)\(")
REASON = re.compile(r"skip-ok:\s*\S")
STRING = re.compile(r'"(?:\\.|[^"\\])*"')
CHAR = re.compile(r"'(?:\\.|[^'\\])'")


def code_of(line):
    """The line without string and char literals and without a `//` comment."""
    s = CHAR.sub("''", STRING.sub('""', line))
    i = s.find("//")
    return s if i < 0 else s[:i]


def is_comment(line):
    return line.lstrip().startswith("//")


def annotated(lines, i):
    """`skip-ok: <reason>` on line i or in the comment lines right above."""
    if REASON.search(lines[i]):
        return True
    j = i - 1
    while j >= 0 and is_comment(lines[j]):
        if REASON.search(lines[j]):
            return True
        j -= 1
    return False


def fn_bodies(lines):
    """name -> (first, last) line indices of every function in the file."""
    out = {}
    for i, line in enumerate(lines):
        m = FN.search(code_of(line))
        if m:
            out.setdefault(m.group(0).split()[-1], (i, body_end(lines, i)))
    return out


def body_end(lines, j):
    """The line that closes the braces opened from line j on."""
    depth, opened, k = 0, False, j
    while k < len(lines):
        c = code_of(lines[k])
        depth += c.count("{") - c.count("}")
        opened |= "{" in c
        if opened and depth <= 0:
            return k
        k += 1
    return k


def reporting_helpers(lines):
    """The functions of the file that report a skip themselves (a skip
    call, or a call of another such function): a return right after a
    call of one is reported."""
    bodies = fn_bodies(lines)
    text = {n: "\n".join(code_of(x) for x in lines[a + 1 : b + 1]) for n, (a, b) in bodies.items()}
    found = set()
    changed = True
    while changed:
        changed = False
        for n, body in text.items():
            if n in found:
                continue
            if SKIP_CALL.search(body) or any(re.search(rf"\b{h}\(", body) for h in found):
                found.add(n)
                changed = True
    return found


def skip_reported(lines, i, helpers):
    """A skip call (or a call of a reporting helper) on line i or on one of
    the two code lines above it."""
    calls = [SKIP_CALL] + [re.compile(rf"\b{h}\(") for h in sorted(helpers)]
    seen = 0
    j = i
    while j >= 0 and seen < 3:
        if lines[j].strip() and not is_comment(lines[j]):
            c = code_of(lines[j])
            if any(r.search(c) for r in calls):
                return True
            seen += 1
        j -= 1
    return False


def test_bodies(lines):
    """(first, last) line indices of every `#[test]` function body."""
    out = []
    i = 0
    while i < len(lines):
        if not TEST_ATTR.match(lines[i]):
            i += 1
            continue
        j = i + 1
        while j < len(lines) and not FN.search(code_of(lines[j])):
            j += 1
        k = body_end(lines, j)
        out.append((j, k))
        i = k + 1
    return out


def findings(text):
    """(line number, what, line) of every unreported skip in `text`."""
    lines = text.splitlines()
    out = []
    helpers = reporting_helpers(lines)
    for first, last in test_bodies(lines):
        for i in range(first, min(last + 1, len(lines))):
            c = code_of(lines[i])
            if annotated(lines, i):
                continue
            if BARE_RETURN.search(c) and not skip_reported(lines, i, helpers):
                out.append((i + 1, "a return without a reported skip", lines[i].strip()))
            elif EPRINTLN.search(c):
                out.append((i + 1, "an eprintln! that libtest hides", lines[i].strip()))
    return out


def self_test():
    def t(body, attr="#[test]"):
        return f"{attr}\nfn t() {{\n{body}\n}}\n"

    flagged = [
        t("    if !have_sh() {\n        return;\n    }"),
        t("    let Some(r) = root() else { return };"),
        t("    if euid() == 0 {\n        return; // root reads anything\n    }"),
        t('    eprintln!("skipped: no pasta");\n    return;'),
        t('    if !seen {\n        eprintln!("the read-only half is skipped");\n    }'),
        t("    // skip-ok:\n    return;"),
        # an iterator's skip is no report
        "fn helper() -> usize {\n    v.iter().skip(1).count()\n}\n"
        + t("    helper();\n    let Some(r) = root() else { return };"),
        # a later test after a clean one
        t("    let x = 1;") + t("    let Some(r) = root() else { return };"),
    ]
    clean = [
        t('    if !have_sh() {\n        common::skip("no /bin/sh");\n        return;\n    }'),
        t(
            "    let Some(r) = root() else {\n"
            '        crate::test_skip("no store root");\n'
            "        return;\n"
            "    };"
        ),
        'fn new() -> Option<u8> {\n    let d = seccomp_filters("x")?;\n    Some(1)\n}\n'
        + t("    let Some(e) = new() else { return };"),
        t(
            "    std::thread::spawn(move || {\n"
            "        // skip-ok: the helper thread ends\n"
            "        return;\n"
            "    });"
        ),
        t("    let Ok(x) = f() else { return Ok(()) };"),
        t('    let s = format!("{{ return; }}");'),
        "fn helper() {\n    return;\n}\n",
        '#[cfg(test)]\nfn helper() {\n    eprintln!("x");\n}\n',
    ]
    bad = [x for x in flagged if not findings(x)] + [x for x in clean if findings(x)]
    for x in bad:
        print(f"check-test-skips self-test: wrong verdict for {x!r}", file=sys.stderr)
    return 1 if bad else 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    rc = 0
    for path in argv:
        with open(path, encoding="utf-8") as f:
            for n, what, line in findings(f.read()):
                print(f"{path}:{n}: {what}: {line}")
                rc = 1
    if rc:
        print(
            "report the skip with common::skip(..) (integration tests) or "
            "crate::test_skip(..) (unit tests), or say why the return is no skip with "
            '`// skip-ok: <reason>` (CONTRIBUTING.md, "Tests")'
        )
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
