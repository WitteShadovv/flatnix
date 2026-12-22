#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Flags fixed sleeps in the VM test scripts (`just hygiene`): a sleep that
# stands in for a wait on a condition passes on a fast runner and fails on
# a slow one. tests/vm/README.md, "Waits, not sleeps", has the rule and the
# replacements (machine.wait_until_succeeds, wait_for, wait_gone).
#
# Flagged: a call of `sleep(` or `<anything>.sleep(` (machine.sleep,
# time.sleep), and a shell command that is nothing but a sleep
# (`sh("sleep 2")`). A sleep inside a longer shell command (a poll loop, a
# process that holds something open) is not flagged. A sleep that is meant
# (a poll interval, a duration the test measures, an absence that has no
# event to wait for) carries `sleep-ok: <reason>` in a comment on its line
# or in the comment lines right above it. Comment lines are not checked.
#
# Also flagged: `wait_until_fails(`. It ends the wait on any failure of the
# command, so a wait for something to be gone (`ss ... | grep -q .`,
# `pgrep ...`, `systemctl is-active U`) passes when the command that looks
# errors. Wait with wait_until_succeeds on the answer that says "gone"
# instead (helpers.py `no_match`, `no_process`, `unit_stopped`, `unlocked`),
# or say why any failure is the expected result with
# `wait-fails-ok: <reason>`, as for a sleep.
#
#   scripts/check-vm-sleeps.py FILE...
#   scripts/check-vm-sleeps.py --self-test

import re
import sys

CALL = re.compile(r"(?:(?<![\w.])|\.)sleep\(")
SHELL_ONLY = re.compile(r"""(["'])\s*sleep\s+[0-9.]+[smhd]?\s*\1""")
REASON = re.compile(r"sleep-ok:\s*\S")
FAILS = re.compile(r"\bwait_until_fails\(")
FAILS_REASON = re.compile(r"wait-fails-ok:\s*\S")


def is_comment(line):
    return line.lstrip().startswith("#")


def annotated(lines, i, reason=REASON):
    """`sleep-ok: <reason>` (or `reason`) on line i or in the comment lines
    right above."""
    if reason.search(lines[i]):
        return True
    j = i - 1
    while j >= 0 and is_comment(lines[j]):
        if reason.search(lines[j]):
            return True
        j -= 1
    return False


def findings(text):
    """(line number, kind, line) of every unannotated sleep ("sleep") and
    wait_until_fails ("fails") in `text`."""
    lines = text.splitlines()
    out = []
    for i, line in enumerate(lines):
        if is_comment(line):
            continue
        if (CALL.search(line) or SHELL_ONLY.search(line)) and not annotated(lines, i):
            out.append((i + 1, "sleep", line.strip()))
        if FAILS.search(line) and not annotated(lines, i, FAILS_REASON):
            out.append((i + 1, "fails", line.strip()))
    return out


def self_test():
    flagged = [
        "machine.sleep(2)",
        "time.sleep(0.5)",
        "sleep(1)",
        'sh("sleep 2")',
        "machine.succeed('sleep 1.5')",
        'alice("sleep 3s")',
        "machine.sleep(1)  # sleep-ok:",
        "# sleep-ok: reason\n\nmachine.sleep(1)",
        "machine.wait_until_fails(\"ss -Hltn 'sport = :1' | grep -q .\", timeout=30)",
        "machine.wait_until_fails(  # noqa: F821\n    cmd, timeout=30)",
        "# sleep-ok: not this one\nmachine.wait_until_fails(cmd)",
    ]
    clean = [
        "machine.sleep(1)  # sleep-ok: the poll interval",
        "# sleep-ok: an absence has no event\nsh('sleep 2')",
        "# sleep-ok: a measured duration\n# (more words)\nmachine.sleep(20)",
        "# machine.sleep(2) in a comment",
        'sh("for i in $(seq 10); do test -e f && break; sleep 0.1; done")',
        'f"exec sleep 3600 &"',
        'subprocess.Popen(["sleep", "60"])',
        "machine.wait_until_succeeds('test -e f', timeout=30)",
        "nosleep(1)",
        "machine.wait_until_fails(cmd)  # wait-fails-ok: any failure is the answer",
        "# wait-fails-ok: any failure is the answer\nmachine.wait_until_fails(cmd)",
        "machine.wait_until_succeeds(no_process('-x app'), timeout=30)",
    ]
    bad = [t for t in flagged if not findings(t)] + [t for t in clean if findings(t)]
    for t in bad:
        print(f"check-vm-sleeps self-test: wrong verdict for {t!r}", file=sys.stderr)
    return 1 if bad else 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    rc = 0
    for path in argv:
        with open(path, encoding="utf-8") as f:
            for n, kind, line in findings(f.read()):
                what = "a fixed sleep" if kind == "sleep" else "a wait that passes on any failure"
                print(f"{path}:{n}: {what} in a VM test: {line}")
                rc |= 1 if kind == "sleep" else 2
    if rc & 1:
        print(
            "wait on a condition instead (machine.wait_until_succeeds, wait_for, wait_gone), "
            "or say why the sleep is meant with `# sleep-ok: <reason>` (tests/vm/README.md, "
            '"Waits, not sleeps")'
        )
    if rc & 2:
        print(
            "wait_until_fails also ends on an error of the command that looks: wait with "
            "wait_until_succeeds on the answer that says gone (helpers.py no_match, no_process, "
            "unit_stopped, unlocked), or say why any failure is the answer with "
            '`# wait-fails-ok: <reason>` (tests/vm/README.md, "Waits, not sleeps")'
        )
    return 1 if rc else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
