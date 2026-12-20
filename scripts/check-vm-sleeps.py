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
#   scripts/check-vm-sleeps.py FILE...
#   scripts/check-vm-sleeps.py --self-test

import re
import sys

CALL = re.compile(r"(?:(?<![\w.])|\.)sleep\(")
SHELL_ONLY = re.compile(r"""(["'])\s*sleep\s+[0-9.]+[smhd]?\s*\1""")
REASON = re.compile(r"sleep-ok:\s*\S")


def is_comment(line):
    return line.lstrip().startswith("#")


def annotated(lines, i):
    """`sleep-ok: <reason>` on line i or in the comment lines right above."""
    if REASON.search(lines[i]):
        return True
    j = i - 1
    while j >= 0 and is_comment(lines[j]):
        if REASON.search(lines[j]):
            return True
        j -= 1
    return False


def findings(text):
    """(line number, line) of every unannotated sleep in `text`."""
    lines = text.splitlines()
    out = []
    for i, line in enumerate(lines):
        if is_comment(line):
            continue
        if (CALL.search(line) or SHELL_ONLY.search(line)) and not annotated(lines, i):
            out.append((i + 1, line.strip()))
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
            for n, line in findings(f.read()):
                print(f"{path}:{n}: a fixed sleep in a VM test: {line}")
                rc = 1
    if rc:
        print(
            "wait on a condition instead (machine.wait_until_succeeds, wait_for, wait_gone), "
            "or say why the sleep is meant with `# sleep-ok: <reason>` (tests/vm/README.md, "
            '"Waits, not sleeps")'
        )
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
