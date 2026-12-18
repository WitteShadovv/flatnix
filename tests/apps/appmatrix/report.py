# SPDX-License-Identifier: GPL-3.0-or-later
"""Merging the per-app results into results.json and the comparison with a
previous run (docs/app-matrix.md 8.2)."""

from collections import Counter
from typing import Any

from .common import SCHEMA_VERSION, STATUSES

GOOD = ("pass", "warn")


def merge(results: list[dict[str, Any]], run: dict[str, Any]) -> dict[str, Any]:
    """results.json: the run header and every app, by Flathub rank. An app
    found twice (a shard retried by hand) keeps the later attempt."""
    by_id: dict[str, dict[str, Any]] = {}
    for r in results:
        by_id[r["appId"]] = r
    apps = sorted(by_id.values(), key=lambda r: (r.get("rank") or 10**6, r["appId"]))
    counts = Counter(r["status"] for r in apps)
    return {
        "schemaVersion": SCHEMA_VERSION,
        "run": {**run, "counts": {s: counts.get(s, 0) for s in STATUSES}},
        "apps": apps,
    }


def _warn_keys(r: dict[str, Any]) -> set[str]:
    keys = set()
    for w in r.get("warnings") or []:
        if w.get("kind") == "flaky":
            continue
        keys.add(f"{w.get('kind')}:{w.get('signature') or ''}".rstrip(":"))
    for d in r.get("dbusDenials") or []:
        keys.add(f"dbus:{d.get('dest')}")
    return keys


def compare(baseline: dict[str, Any] | None, current: dict[str, Any]) -> dict[str, Any]:
    """What changed per app since the baseline run."""
    out: dict[str, list[dict[str, Any]]] = {
        k: []
        for k in (
            "regressions",
            "securityNew",
            "improvements",
            "newWarnings",
            "slower",
            "added",
            "removed",
        )
    }
    if not baseline:
        return out
    old = {r["appId"]: r for r in baseline.get("apps") or []}
    new = {r["appId"]: r for r in current.get("apps") or []}
    # a regression with flatnix unchanged points at nixpkgs, and the reverse
    revisions = {
        "before": [(baseline.get("run") or {}).get(k) for k in ("flatnix", "nixpkgs")],
        "after": [(current.get("run") or {}).get(k) for k in ("flatnix", "nixpkgs")],
    }
    for app_id, r in new.items():
        b = old.get(app_id)
        if b is None:
            out["added"].append({"appId": app_id, "status": r["status"]})
            continue
        row = {
            "appId": app_id,
            "before": f"{b['status']} {b.get('category') or ''}".strip(),
            "after": f"{r['status']} {r.get('category') or ''}".strip(),
            "reason": "; ".join(r.get("reasons") or [])[:300],
            "revisions": revisions,
        }
        sec_now = r["status"] == "fail" and r.get("category") == "security"
        sec_before = b["status"] == "fail" and b.get("category") == "security"
        if sec_now and not sec_before:
            out["securityNew"].append(row)
        if r["status"] == "fail" and (
            b["status"] in GOOD
            or (sec_now and not sec_before)
            or (b["status"] == "skip" and b.get("category") == "not-in-binary-cache")
        ):
            out["regressions"].append(row)
        elif b["status"] in ("fail", "error") and r["status"] in GOOD:
            out["improvements"].append(row)
        if r["status"] in GOOD and b["status"] in GOOD:
            added = sorted(_warn_keys(r) - _warn_keys(b))
            if added:
                out["newWarnings"].append({"appId": app_id, "kinds": added})
        t1 = (b.get("times") or {}).get("launchToWindowMs")
        t2 = (r.get("times") or {}).get("launchToWindowMs")
        if t1 and t2 and t2 > 2 * t1 and t2 - t1 > 5000:
            out["slower"].append({"appId": app_id, "beforeMs": t1, "afterMs": t2})
    for app_id in sorted(old.keys() - new.keys()):
        out["removed"].append({"appId": app_id, "status": old[app_id]["status"]})
    return out


def exit_status(diff: dict[str, Any], current: dict[str, Any], fail_on: str) -> list[str]:
    """Why the report job fails (empty: it passes). Ordinary app FAILs never
    fail it: the matrix is the record."""
    why = []
    if diff["securityNew"]:
        why.append(f"{len(diff['securityNew'])} new security FAIL(s)")
    if fail_on == "regression" and diff["regressions"]:
        why.append(f"{len(diff['regressions'])} regression(s)")
    tested = [r for r in current["apps"] if r["status"] != "skip"]
    errors = [r for r in tested if r["status"] == "error"]
    if tested and len(errors) > 0.1 * len(tested):
        why.append(f"{len(errors)} of {len(tested)} tested apps ended in ERROR (infrastructure)")
    return why
