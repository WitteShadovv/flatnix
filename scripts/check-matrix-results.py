#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check that docs/app-matrix-results.md and tests/apps/expected.json agree.

The results page records one full run of the app matrix in its tables
(`| 23 | PPSSPP<br>`org.ppsspp.PPSSPP` | ppsspp | **FAIL** | ...`).
expected.json starts from that run and changes a verdict only when a later
run confirms the change. The page says which ones: the list after
"recorded in `tests/apps/expected.json`:" names, by app ID in backticks,
every app whose verdict in expected.json differs from the table, and the
paragraph "Still FAIL in `expected.json`" names apps that expected.json
still records as FAIL. A verdict changed in one file and not in the other
fails `just hygiene` instead of leaving the page wrong.

Usage:
  check-matrix-results.py            check the files in the repository
  check-matrix-results.py --self-test

Exit status 1 if they disagree, 2 on bad usage.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ROW = re.compile(r"^\| \d+ \| .*?<br>`([^`]+)` \| [^|]* \| \*\*([A-Z]+)[^*]*\*\* \|", re.M)
APP_ID = re.compile(r"`([a-z][\w-]*(?:\.[\w-]+){2,})`")
CONFIRMED = ("recorded in `tests/apps/expected.json`:", "Still FAIL")
STILL_FAIL = ("Still FAIL in `expected.json`", "Earlier full runs")


def section(md: str, start: str, end: str) -> set:
    i = md.find(start)
    j = md.find(end, i + len(start)) if i >= 0 else -1
    if i < 0 or j < 0:
        raise ValueError(f"no text between {start!r} and {end!r}")
    return set(APP_ID.findall(md[i:j]))


def check(md: str, apps: dict) -> list:
    errs = []
    run = {a: v.lower() for a, v in ROW.findall(md)}
    if len(run) < 50:
        return [f"only {len(run)} rows of the run's tables found"]
    for a in sorted(set(run) - set(apps)):
        errs.append(f"{a}: in the results tables, not in expected.json")
    changed = {a for a, v in run.items() if a in apps and apps[a]["verdict"] != v}
    try:
        confirmed = section(md, *CONFIRMED)
        still = section(md, *STILL_FAIL)
    except ValueError as e:
        return errs + [str(e)]
    for a in sorted(changed - confirmed):
        errs.append(
            f"{a}: {run[a]} in the run, {apps[a]['verdict']} in expected.json,"
            " and not in the list of verdicts a later run confirmed"
        )
    for a in sorted(confirmed - changed):
        errs.append(
            f"{a}: listed as changed by a later run, but expected.json has the run's verdict"
        )
    for a in sorted(still):
        if (apps.get(a) or {}).get("verdict") != "fail":
            errs.append(f"{a}: listed as still FAIL, but expected.json does not say fail")
    return errs


def self_test() -> None:
    rows = "\n".join(f"| {i} | App{i}<br>`a.b.App{i}` | app{i} | **PASS** |  |" for i in range(60))
    md = (
        "recorded in `tests/apps/expected.json`:\n- `a.b.App1`\n\n"
        "Still FAIL in `expected.json`: `a.b.App2`.\n\nEarlier full runs\n\n"
        + rows.replace("App2` | app2 | **PASS**", "App2` | app2 | **FAIL**")
    )
    apps = {f"a.b.App{i}": {"verdict": "pass"} for i in range(60)}
    apps["a.b.App1"] = {"verdict": "warn"}
    apps["a.b.App2"] = {"verdict": "fail"}
    assert check(md, apps) == [], check(md, apps)
    # a verdict changed in expected.json only
    bad = dict(apps, **{"a.b.App3": {"verdict": "warn"}})
    assert any(e.startswith("a.b.App3: pass in the run") for e in check(md, bad))
    # an app listed as still FAIL that expected.json records as WARN
    bad = dict(apps, **{"a.b.App2": {"verdict": "warn"}})
    errs = check(md, bad)
    assert any(e.startswith("a.b.App2: listed as still FAIL") for e in errs), errs
    assert any(e.startswith("a.b.App2: fail in the run") for e in errs), errs
    # an app listed as confirmed whose verdict expected.json never changed
    bad = dict(apps, **{"a.b.App1": {"verdict": "pass"}})
    assert any(e.startswith("a.b.App1: listed as changed") for e in check(md, bad))
    assert check("no tables", apps) == ["only 0 rows of the run's tables found"]
    print("check-matrix-results: self-test ok")


def main(argv: list) -> int:
    if argv == ["--self-test"]:
        self_test()
        return 0
    if argv:
        print(__doc__, file=sys.stderr)
        return 2
    md = (ROOT / "docs" / "app-matrix-results.md").read_text()
    apps = json.loads((ROOT / "tests" / "apps" / "expected.json").read_text())["apps"]
    errs = check(md, apps)
    for e in errs:
        print(f"docs/app-matrix-results.md: {e}")
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
