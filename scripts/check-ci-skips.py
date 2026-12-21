#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Fails the CI unit-test step when a test skipped that the allow-list does
# not name (.github/workflows/ci.yml, lint job). A test that cannot run
# where it is run passes with a line `SKIPPED <test>: <reason>`
# (CONTRIBUTING.md, "Tests"): a launcher test prints it itself, a Python
# unittest file run through scripts/pyunit.py gets one per skip. A skip
# that starts happening on the runner for good (no user namespaces, no
# store path) would otherwise hide the test for good. The allow-list
# (scripts/ci-allowed-skips) names one test per line,
# `<test>  # <why it skips under CI>`; `#` starts a comment. A test that
# skips on some runners and not on others (it depends on the runner's
# mounts, say) is `?<test>`: it may skip, and need not.
#
# Flagged:
#   - a SKIPPED line for a test the allow-list does not name;
#   - a SKIPPED line not of the form `SKIPPED <test>: <reason>`: the
#     test it hides cannot be matched against the allow-list;
#   - a unittest summary (`OK (skipped=N)`, `FAILED (..., skipped=N)`)
#     with fewer SKIPPED lines since the summary before it (unittest's or
#     libtest's) than the N skips it counts: a Python test file that does
#     not run through scripts/pyunit.py, whose skips nothing names;
#   - an allow-list entry without `?` that did not skip: the test runs
#     now, and the entry would hide it if it started skipping again;
#   - a log without any libtest summary (`test result:`): no test output
#     was captured at all. One summary is enough, so this does not show
#     that every cargo run was captured; `set -o pipefail` in the CI step
#     fails the step when a run fails.
#
#   scripts/check-ci-skips.py ALLOW-LIST LOG
#   scripts/check-ci-skips.py --self-test

import re
import sys

SKIPPED_LINE = re.compile(r"\bSKIPPED (.*)")
SKIPPED = re.compile(r"(\S+): ")
LIBTEST_SUMMARY = re.compile(r"\btest result: ")
# a SKIPPED line of scripts/pyunit.py (`SKIPPED <file>.py::<test>: `): only
# these count for a unittest summary, not any output that says SKIPPED
PY_SKIPPED = re.compile(r"\bSKIPPED \S+\.py::\S+: ")
UNITTEST_SUMMARY = re.compile(r"\b(?:OK|FAILED) \((?:[^)]*, )?skipped=(\d+)[,)]")


def unnamed_skips(log_text):
    """(skips counted, SKIPPED lines seen) of each unittest summary that
    counts more skips than pyunit's SKIPPED lines came since the summary
    before it."""
    out, seen = [], 0
    for line in log_text.splitlines():
        if PY_SKIPPED.search(line):
            seen += 1
        elif m := UNITTEST_SUMMARY.search(line):
            if int(m.group(1)) > seen:
                out.append((int(m.group(1)), seen))
            seen = 0
        elif LIBTEST_SUMMARY.search(line):
            seen = 0
    return out


def allowed(text):
    """(the tests that must skip, the tests that may skip) of an allow-list."""
    must, may = set(), set()
    for line in text.splitlines():
        name = line.split("#", 1)[0].strip()
        if name.startswith("?"):
            may.add(name[1:])
        elif name:
            must.add(name)
    return must, may


def findings(allow_text, log_text):
    """The problems, one message each."""
    must, may = allowed(allow_text)
    skipped, unparsed = set(), set()
    for rest in SKIPPED_LINE.findall(log_text):
        m = SKIPPED.match(rest)
        if m:
            skipped.add(m.group(1))
        else:
            unparsed.add(rest.strip())
    out = [f"{t}: skipped, and not in the allow-list" for t in sorted(skipped - must - may)]
    out += [f"`SKIPPED {r}`: not of the form `SKIPPED <test>: <reason>`" for r in sorted(unparsed)]
    out += [f"{t}: in the allow-list, but did not skip" for t in sorted(must - skipped)]
    out += [
        f"a unittest run skipped {n} tests with {k} SKIPPED lines: "
        "run its file through scripts/pyunit.py"
        for n, k in unnamed_skips(log_text)
    ]
    if not LIBTEST_SUMMARY.search(log_text):
        out.append("no libtest summary (`test result:`) in the log")
    return out


def self_test():
    ok = "test result: ok. 3 passed\n"
    allow = "# header\na::b  # no pasta here\n\n"
    cases = [
        # (allow-list, log, number of findings)
        (allow, ok + "SKIPPED a::b: FLATNIX_TEST_PASTA not set\n", 0),
        # the same skip twice (two cargo runs) is one test
        (allow, ok + "SKIPPED a::b: x\nSKIPPED a::b: x\n", 0),
        # a line prefixed by the runner's timestamp
        (allow, ok + "2026-01-01T00:00:00Z SKIPPED a::b: x\n", 0),
        (allow, ok + "SKIPPED a::b: x\nSKIPPED c::d: no user namespaces\n", 1),
        (allow, ok, 1),
        (allow, "SKIPPED a::b: x\n", 1),
        ("", ok + "SKIPPED a::b: x\n", 1),
        ("", ok, 0),
        # `?`: may skip, need not
        ("?a::b  # runner-dependent\n", ok + "SKIPPED a::b: x\n", 0),
        ("?a::b\n", ok, 0),
        ("?a::b\n", ok + "SKIPPED c::d: x\n", 1),
        # a SKIPPED line not of the form `SKIPPED <test>: ` is flagged,
        # not passed over
        ("", ok + "SKIPPED replay of profile: needs feature glib\n", 1),
        ("replay\n", ok + "SKIPPED replay of profile: needs feature glib\n", 2),
        # a test name that only mentions SKIPPED is no skip
        ("", ok + "test doctor::tests::SKIPPED_lines ... ok\n", 0),
        # Python unittest through scripts/pyunit.py: one SKIPPED line per skip
        (
            "x.py::A.test_a\n",
            ok + "s\nSKIPPED x.py::A.test_a: no glib\n.\nRan 2 tests in 0.1s\n\nOK (skipped=1)\n",
            0,
        ),
        ("", ok + "Ran 2 tests in 0.1s\n\nOK\n", 0),
        # a unittest run whose skips print no SKIPPED line
        ("", ok + "s.\nRan 2 tests in 0.1s\n\nOK (skipped=1)\n", 1),
        ("", ok + "Ran 3 tests in 0.1s\n\nFAILED (failures=1, skipped=2)\n", 1),
        # the launcher's SKIPPED lines (before its libtest summary) do not
        # count for the unittest run after it
        (allow, "SKIPPED a::b: x\n" + ok + "s\nOK (skipped=1)\n", 1),
        # nor a SKIPPED line that is not pyunit's (`<file>.py::<test>`)
        (allow, ok + "SKIPPED a::b: x\ns\nOK (skipped=1)\n", 1),
        # nor those of the unittest run before
        (
            "x.py::A.t\n",
            ok + "SKIPPED x.py::A.t: y\nOK (skipped=1)\nOK (skipped=1)\n",
            1,
        ),
    ]
    bad = [(a, log, n) for a, log, n in cases if len(findings(a, log)) != n]
    for a, log, n in bad:
        print(
            f"check-ci-skips self-test: {findings(a, log)} for {a!r} / {log!r}, expected {n}",
            file=sys.stderr,
        )
    return 1 if bad else 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    if len(argv) != 2:
        print("usage: check-ci-skips.py ALLOW-LIST LOG | --self-test", file=sys.stderr)
        return 2
    with open(argv[0], encoding="utf-8") as f:
        allow_text = f.read()
    with open(argv[1], encoding="utf-8", errors="replace") as f:
        log_text = f.read()
    out = findings(allow_text, log_text)
    for msg in out:
        print(f"check-ci-skips: {msg}")
    if out:
        print(
            "a skip under CI hides the test; fix the cause, "
            f"or name the test in {argv[0]} with the reason"
        )
    return 1 if out else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
