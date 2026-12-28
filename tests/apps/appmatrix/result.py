# SPDX-License-Identifier: GPL-3.0-or-later
"""One app's result.json (result.schema.json) and its verdict."""

from typing import Any

from .common import ERROR_CATEGORY, FAIL_CATEGORIES, NO_RETRY, SCHEMA_VERSION, WARNING_KINDS


def new(app: dict[str, Any]) -> dict[str, Any]:
    """An empty result for a planned app (a plan.json entry)."""
    return {
        "schemaVersion": SCHEMA_VERSION,
        "appId": app["appId"],
        "name": app.get("name"),
        "attr": app.get("attr"),
        "mapping": app.get("mapping"),
        "rank": app.get("rank"),
        "installsLastMonth": app.get("installsLastMonth"),
        "version": app.get("version"),
        "status": None,
        "category": None,
        "reasons": [],
        "cause": None,
        "attempts": 0,
        "flaky": False,
        "times": {},
        "window": None,
        "aliveS": None,
        "screenshot": None,
        "thumbnail": None,
        "pixels": None,
        "profile": None,
        "sandbox": None,
        "warnings": [],
        "dbusDenials": [],
        "coredumps": [],
        "logs": {},
        "env": {},
    }


def fail(res: dict[str, Any], category: str, reason: str) -> None:
    """Record a FAIL; the first category stays (the earliest step that failed)."""
    assert category in FAIL_CATEGORIES, category
    if res["category"] is None:
        res["category"] = category
    res["reasons"].append(reason)


def warn(res: dict[str, Any], kind: str, **fields: Any) -> None:
    assert kind in WARNING_KINDS, kind
    res["warnings"].append({"kind": kind, **fields})


def skip(res: dict[str, Any], reason: str, why: str) -> dict[str, Any]:
    res.update(status="skip", category=reason, reasons=[why])
    return res


def error(res: dict[str, Any], why: str) -> dict[str, Any]:
    res.update(status="error", category=ERROR_CATEGORY)
    res["reasons"].append(why)
    return res


def finalize(res: dict[str, Any]) -> dict[str, Any]:
    """status from what was recorded: FAIL if a category is set, else WARN
    if any warning, else PASS. SKIP and ERROR are kept."""
    if res["status"] in ("skip", "error"):
        return res
    if res["category"] is not None:
        res["status"] = "fail"
    elif res["warnings"] or res["flaky"]:
        res["status"] = "warn"
    else:
        res["status"] = "pass"
    return res


# exit statuses of a command that could not be found (127) or run (126)
NOT_RUN = ("126", "127")


def control_cause(passed: bool, exit_status: str | None) -> str:
    """`cause` from the control run without flatnix: `flatnix` when it
    passed the steps the sandboxed run failed, `environment` when the app
    failed there too, `unknown` when its command could not even be found
    or run outside flatnix (an FHS app's inner script needs its FHS root),
    which says nothing about the app."""
    if passed:
        return "flatnix"
    if exit_status in NOT_RUN:
        return "unknown"
    return "environment"


def excuse(res: dict[str, Any]) -> str | None:
    """Why a FAIL does not count against flatnix, or None if it does: the
    app works without flatnix and not with it, or it violates the sandbox
    (docs/app-matrix.md 7.1)."""
    if res.get("category") == "security" or res.get("cause") == "flatnix":
        return None
    if res.get("cause") != "environment":
        return "not shown to work without flatnix"
    if res.get("category") == "build":
        return "does not build in nixpkgs"
    return "fails without flatnix too"


# an ERROR that says so is not retried: the shard ran out of time
BUDGET_ERROR = "shard-time-budget"
# an ERROR that says so came from a full disk in the guest (appmatrix.disk);
# it is retried, in a fresh boot on a new disk
DISK_FULL_ERROR = "guest-disk-full"


def disk_full(res: dict[str, Any], where: str) -> dict[str, Any]:
    """A full guest disk after a run (appmatrix.disk): ERROR
    `guest-disk-full`, retried in a fresh boot. A FAIL already recorded
    stays a FAIL with the full disk as one more reason: an app that fills
    the disk after a sandbox violation must not turn the violation into an
    ERROR that a clean retry replaces."""
    why = f"{DISK_FULL_ERROR}: {where}"
    if res["status"] is None and res["category"] is not None:
        res["reasons"].append(why)
        return res
    return error(res, why)


def had_full_disk(res: dict[str, Any]) -> bool:
    return any(r.startswith(DISK_FULL_ERROR) for r in res.get("reasons") or [])


def wants_retry(res: dict[str, Any]) -> bool:
    """Whether a result gets a second attempt in a freshly booted VM: every
    FAIL but the deterministic ones (mapping, profile, build) and a sandbox
    violation (security), and every ERROR but a shard's exhausted time
    budget."""
    if res["status"] == "fail":
        return res["category"] not in NO_RETRY
    if res["status"] == "error":
        return not any(r.startswith(BUDGET_ERROR) for r in res["reasons"])
    return False


def merge_retry(first: dict[str, Any], second: dict[str, Any]) -> dict[str, Any]:
    """The verdict after a retry in a fresh boot: the second attempt's
    result, WARN `flaky` if it passed where the first did not, cause
    `unknown` if the two control runs disagree. A retry the shard had no
    time left for keeps the first attempt, and so does a sandbox violation
    in the first attempt: it stands whatever the retry shows."""
    if first["status"] == "fail" and first.get("category") == "security":
        out = dict(first)
        out["attempts"] = first.get("attempts", 1) + 1
        out["reasons"] = list(first.get("reasons") or []) + [
            f"the retry in a fresh boot ended {second['status']}; the violation stands"
        ]
        return out
    if second["status"] == "error" and any(
        r.startswith(BUDGET_ERROR) for r in second.get("reasons") or []
    ):
        out = dict(first)
        out["reasons"] = list(first.get("reasons") or []) + [
            "no retry in a fresh boot: the shard ran out of time"
        ]
        return out
    out = dict(second)
    out["attempts"] = first.get("attempts", 1) + 1
    causes = {first.get("cause"), second.get("cause")}
    if first["status"] == second["status"] == "fail" and causes == {"flatnix", "environment"}:
        # the app without flatnix failed in one boot and passed in the
        # other: it fails on its own now and then, and the control runs
        # cannot tell what the sandboxed failures came from
        out["cause"] = "unknown"
        out["reasons"] = list(second.get("reasons") or []) + [
            "the control run without flatnix failed in one attempt and passed in the other"
        ]
    out["firstAttempt"] = {
        k: first.get(k) for k in ("status", "category", "reasons", "cause", "times")
    }
    if second["status"] in ("pass", "warn") and first["status"] in ("fail", "error"):
        out["flaky"] = True
        out["warnings"] = list(second.get("warnings") or []) + [
            {
                "kind": "flaky",
                "sample": f"first attempt: {first['status']} {first.get('category')}: "
                + "; ".join(first.get("reasons") or [])[:300],
            }
        ]
        out["status"] = "warn"
    return out
