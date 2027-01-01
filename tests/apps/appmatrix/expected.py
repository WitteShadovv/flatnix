# SPDX-License-Identifier: GPL-3.0-or-later
"""The expected verdict per app (tests/apps/expected.json) and the
comparison of a run with it (docs/app-matrix.md 5.5 and 8.3).

The baseline run of report.compare() is whatever the last good run saw;
this file is the reviewed record: each FAIL and SKIP says why, and a run
that does worse than it is a regression, whichever nixpkgs it ran on."""

from typing import Any

from .common import CURATED_SKIPS, FAIL_CATEGORIES, SKIP_REASONS, STATUS_ORDER, load_json
from .result import excuse

CATEGORIES = ("not-flatnix", "environment", "known-issue")
VERDICTS = ("pass", "warn", "fail", "skip")
# a SKIP the run decided that says nothing about the app under flatnix
# (the build gate, a failed evaluation): the app was not compared
UNCOMPARED_SKIPS = (
    "not-in-binary-cache",
    "build-budget-exceeded",
    "attr-error",
    "broken",
    "unfree-policy",
)
KEYS = ("worse", "flaky", "better", "changed", "newWarnings", "notCompared", "added", "missing")


def load(path: str) -> dict[str, Any]:
    return load_json(path)


def lint(expected: dict[str, Any], popular: dict[str, Any]) -> list[str]:
    """The rules of expected.schema.json that JSON Schema cannot express."""
    errors = []
    apps = expected.get("apps") or {}
    for app_id, e in apps.items():
        where = f"expected.json {app_id}"
        if e.get("category") == "known-issue" and not e.get("link"):
            errors.append(f"{where}: a known issue needs a `link` (an issue or a document)")
        if e.get("verdict") == "warn" and not e.get("warnings"):
            errors.append(f"{where}: a WARN lists its `warnings`")
        if e.get("verdict") != "warn" and e.get("warnings"):
            errors.append(f"{where}: `warnings` belong to a WARN")
        detail = e.get("detail")
        if detail and e.get("verdict") == "fail" and detail not in FAIL_CATEGORIES:
            errors.append(f"{where}: unknown fail category `{detail}`")
        if detail and e.get("verdict") == "skip" and detail not in SKIP_REASONS:
            errors.append(f"{where}: unknown skip reason `{detail}`")
        if e.get("flaky") and e.get("verdict") not in ("pass", "warn"):
            errors.append(f"{where}: `flaky` belongs to a PASS or WARN (it excuses a worse run)")
    ranked = {a["appId"] for a in popular.get("apps") or []}
    for app_id in sorted(apps.keys() - ranked):
        errors.append(f"expected.json: {app_id} is not in popular.json")
    return errors


def flaky_apps(expected: dict[str, Any]) -> set[str]:
    """The apps whose entry marks them `flaky`."""
    return {a for a, e in (expected.get("apps") or {}).items() if e.get("flaky")}


def not_working(expected: dict[str, Any]) -> set[str]:
    """The apps whose entry is a FAIL or a SKIP."""
    apps = expected.get("apps") or {}
    return {a for a, e in apps.items() if e["verdict"] not in ("pass", "warn")}


def new_apps(expected: dict[str, Any], current: dict[str, Any]) -> set[str]:
    """The apps of a run without an entry: no result of them is known yet."""
    apps = expected.get("apps")
    return {r["appId"] for r in current["apps"]} - apps.keys() if apps else set()


def _kinds(r: dict[str, Any]) -> set[str]:
    """The warning kinds and signatures of a result, in the words of the
    report's warnings column (a signature where there is one)."""
    return {w.get("signature") or w.get("kind") for w in r.get("warnings") or []} - {None}


def _level(r: dict[str, Any], strict_warn: bool) -> int:
    """0 works, 1 works with warnings (only with strict_warn), 2 fails.
    A WARN whose only warning is `flaky` passed on its retry."""
    if r["status"] == "fail":
        return 2
    if r["status"] == "warn" and strict_warn and _kinds(r) - {"flaky"}:
        return 1
    return 0


def _verdict(e: dict[str, Any]) -> str:
    return f"{e['verdict']} {e.get('detail') or ''}".strip()


def compare(
    expected: dict[str, Any], current: dict[str, Any], strict_warn: bool = False
) -> dict[str, Any]:
    """Per app: worse or better than expected, a different failing step or
    skip reason (changed), new warning kinds, not compared (ERROR, or a
    skip that says nothing about flatnix), not in the file (added: a new
    app, never a failed run; not one that apps.json skips), and expected but
    not in this run (missing: a run of a few apps, or another quarter)."""
    out: dict[str, Any] = {k: [] for k in KEYS}
    want = expected.get("apps") or {}
    seen = set()
    for r in current.get("apps") or []:
        app_id, st = r["appId"], r["status"]
        seen.add(app_id)
        e = want.get(app_id) or {}
        row = {
            "appId": app_id,
            "expected": _verdict(e) if e else "new",
            "actual": f"{st} {r.get('category') or ''}".strip(),
            "category": e.get("category"),
            "link": e.get("link"),
            "reason": "; ".join(r.get("reasons") or [])[:300],
        }
        # nothing shows that flatnix broke the app: listed, not a failed run
        why = excuse(r) if st == "fail" else None
        if not e:
            if r.get("category") not in CURATED_SKIPS:
                out["added"].append({**row, "excuse": why})
            continue
        ev = e["verdict"]
        # a new sandbox violation: always worse, whatever was expected and
        # whatever the control run without flatnix did (as report.compare)
        sec_now = st == "fail" and r.get("category") == "security"
        sec_before = ev == "fail" and e.get("detail") == "security"
        if sec_now and not sec_before:
            out["worse"].append({**row, "excuse": None})
        elif st == "error":
            out["notCompared"].append({**row, "why": "ERROR (infrastructure)"})
        elif st == "skip":
            if ev == "skip":
                if r.get("category") != e.get("detail"):
                    out["changed"].append(row)
            elif r.get("category") == "not-sandboxed":
                # flatnix stopped sandboxing an app it sandboxed before
                out["worse"].append({**row, "excuse": None})
            elif r.get("category") in UNCOMPARED_SKIPS:
                out["notCompared"].append({**row, "why": f"SKIP {r.get('category')}"})
            else:
                out["changed"].append(row)
        elif ev == "skip":
            # tested now, never before: nothing to hold it to
            (out["better"] if st in ("pass", "warn") else out["changed"]).append(row)
        else:
            exp = {"status": ev, "warnings": [{"kind": k} for k in e.get("warnings") or []]}
            was, now = _level(exp, strict_warn), _level(r, strict_warn)
            if now > was and e.get("flaky"):
                # known to fail now and then, with and without flatnix:
                # listed with its evidence, never a failed run
                out["flaky"].append({**row, "why": e["flaky"]["why"], "link": e["flaky"]["link"]})
            elif now > was:
                out["worse"].append({**row, "excuse": why})
            elif now < was:
                out["better"].append(row)
            elif st == "fail" and r.get("category") != e.get("detail"):
                out["changed"].append(row)
            if st == "warn":
                new = sorted(_kinds(r) - set(e.get("warnings") or []) - {"flaky"})
                if new:
                    out["newWarnings"].append({"appId": app_id, "kinds": new})
    # what flatnix breaks first
    out["added"].sort(key=lambda d: (STATUS_ORDER[d["actual"].split()[0]], bool(d["excuse"])))
    out["missing"] = sorted(want.keys() - seen)
    return out


def failures(diff: dict[str, Any]) -> list[dict[str, Any]]:
    """The worse verdicts that fail the report: those without an excuse."""
    return [d for d in diff["worse"] if not d.get("excuse")]


def _md(text: Any) -> str:
    return str(text if text is not None else "").replace("|", "\\|").replace("\n", " ")


def render_md(diff: dict[str, Any], path: str) -> list[str]:
    """The report's section on the expected verdicts (matrix.md)."""
    lines = [f"## Compared with the expected verdicts (`{path}`)", ""]
    worse, better = diff["worse"], diff["better"]
    lines.append(
        f"{len(worse)} worse, "
        + (f"{len(diff['flaky'])} known flaky, " if diff.get("flaky") else "")
        + f"{len(better)} better, {len(diff['changed'])} changed, "
        f"{len(diff['notCompared'])} not compared, {len(diff['added'])} new, "
        f"{len(diff['missing'])} not in this run."
    )
    lines.append("")
    for key, title in (
        ("worse", "Worse than expected"),
        ("flaky", "Worse than expected, known flaky (not a failure)"),
        ("better", "Better than expected (update the file)"),
        ("changed", "Same verdict, another step or reason"),
        ("notCompared", "Not compared"),
        ("added", "New, without an expected verdict (add it to the file)"),
    ):
        rows = diff.get(key) or []
        if not rows:
            continue
        lines += [f"### {title}", "", "| app | expected | now | reason |", "|---|---|---|---|"]
        for d in rows:
            why = d.get("why") or d["reason"]
            if d.get("excuse"):
                why = f"{d['excuse']}: {why}"
            if key == "flaky":
                why = f"{why} (now: {d['reason']}; evidence: {d['link']})"
            lines.append(f"| `{d['appId']}` | {d['expected']} | {d['actual']} | {_md(why)} |")
        lines.append("")
    if diff["newWarnings"]:
        lines += ["### New warning kinds", ""]
        lines += [f"- `{d['appId']}`: {', '.join(d['kinds'])}" for d in diff["newWarnings"]]
        lines.append("")
    return lines
