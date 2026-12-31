# SPDX-License-Identifier: GPL-3.0-or-later
"""Merging the per-app results into results.json, the comparison with a
previous run, and the Markdown and HTML matrix (docs/app-matrix.md 8)."""

import base64
import html
import os
from collections import Counter
from typing import Any

from .common import SCHEMA_VERSION, STATUS_ORDER, STATUSES
from .expected import UNCOMPARED_SKIPS
from .flathub import WEEKLY
from .result import excuse, had_full_disk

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
    # a denial Flatpak's proxy makes too is information, not a warning
    for d in r.get("dbusDenials") or []:
        if d.get("flatpak") != "refuses":
            keys.add(f"dbus:{d.get('dest')}")
    return keys


def parity_denials(doc: dict[str, Any]) -> list[dict[str, Any]]:
    """The D-Bus denials of every tested app that Flatpak's proxy would make
    as well (appmatrix.flatpakbus): per destination and member, the apps
    and the number of messages, most apps first."""
    by: dict[tuple[str, str], dict[str, Any]] = {}
    for r in doc.get("apps") or []:
        for d in r.get("dbusDenials") or []:
            if d.get("flatpak") != "refuses":
                continue
            row = by.setdefault(
                (d["dest"], d["member"]),
                {"dest": d["dest"], "member": d["member"], "apps": [], "count": 0},
            )
            if r["appId"] not in row["apps"]:
                row["apps"].append(r["appId"])
            row["count"] += d["count"]
    return sorted(by.values(), key=lambda x: (-len(x["apps"]), x["dest"], x["member"]))


PARITY_TITLE = "D-Bus calls Flatpak's proxy refuses too"
PARITY_NOTE = (
    "Information, not a warning: under the same Flathub permissions Flatpak's "
    "proxy would refuse these calls as well (docs/app-matrix.md 6, D3)."
)


def _revisions(r: dict[str, Any], doc: dict[str, Any]) -> list[str | None]:
    """flatnix and nixpkgs of the run a result comes from: the baseline has
    the results of several runs."""
    run = r.get("env") or doc.get("run") or {}
    return [run.get(k) for k in ("flatnix", "nixpkgs")]


def compare(
    baseline: dict[str, Any] | None,
    current: dict[str, Any],
    flaky: frozenset[str] | set[str] = frozenset(),
    untried: frozenset[str] | set[str] = frozenset(),
) -> dict[str, Any]:
    """What changed per app since the baseline run. `flaky`: the apps that
    expected.json marks as known flaky; a regression of one is listed as
    such, not as a regression (a new sandbox violation or an app no longer
    sandboxed still is one). `untried`: the apps without an entry there; one
    that the baseline did not test either is new, whatever its result."""
    out: dict[str, list[dict[str, Any]]] = {
        k: []
        for k in (
            "regressions",
            "flaky",
            "excused",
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
    for app_id, r in new.items():
        b = old.get(app_id)
        if b is None or (app_id in untried and b["status"] in ("skip", "error")):
            out["added"].append({"appId": app_id, "status": r["status"]})
            continue
        row = {
            "appId": app_id,
            "before": f"{b['status']} {b.get('category') or ''}".strip(),
            "after": f"{r['status']} {r.get('category') or ''}".strip(),
            "reason": "; ".join(r.get("reasons") or [])[:300],
            # a regression with flatnix unchanged points at nixpkgs, and the reverse
            "revisions": {"before": _revisions(b, baseline), "after": _revisions(r, current)},
        }
        sec_now = r["status"] == "fail" and r.get("category") == "security"
        sec_before = b["status"] == "fail" and b.get("category") == "security"
        if sec_now and not sec_before:
            out["securityNew"].append(row)
        # an app the baseline tested that flatnix now leaves unsandboxed
        unsandboxed = (
            r["status"] == "skip"
            and r.get("category") == "not-sandboxed"
            and b["status"] in ("pass", "warn", "fail")
        )
        if unsandboxed or (
            r["status"] == "fail"
            and (
                b["status"] in GOOD
                or (sec_now and not sec_before)
                or (b["status"] == "skip" and b.get("category") == "not-in-binary-cache")
            )
        ):
            # nothing shows that flatnix broke the app: listed, never a
            # failed run
            why = None if unsandboxed else excuse(r)
            if why:
                out["excused"].append({**row, "excuse": why})
            elif app_id in flaky and not sec_now and not unsandboxed:
                out["flaky"].append(row)
            else:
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


def untested(r: dict[str, Any]) -> str | None:
    """Why a result says nothing about the app under flatnix, or None."""
    if r["status"] == "error":
        return "ended in ERROR (infrastructure)"
    if r["status"] == "skip" and r.get("category") in UNCOMPARED_SKIPS:
        return f"skipped ({r['category']})"
    why = excuse(r) if r["status"] == "fail" else None
    return why and why.replace("does not", "do not").replace("fails", "fail")


def exit_status(
    diff: dict[str, Any],
    current: dict[str, Any],
    fail_on: str,
    max_error_share: float = 0.1,
    known: frozenset[str] | set[str] = frozenset(),
) -> list[str]:
    """Why the report job fails (empty: it passes). Ordinary app FAILs never
    fail it: the matrix is the record. If more than `max_error_share` of the
    apps could not be tested, the run says too little about flatnix: the VM,
    the binary cache or nixpkgs is broken. `known`: the apps expected.json
    records as FAIL or SKIP, which do not count here."""
    why = []
    if diff["securityNew"]:
        why.append(f"{len(diff['securityNew'])} new security FAIL(s)")
    if fail_on == "regression" and diff["regressions"]:
        why.append(f"{len(diff['regressions'])} regression(s)")
    apps = [
        r
        for r in current["apps"]
        if r["appId"] not in known and (r["status"] != "skip" or untested(r))
    ]
    lost = Counter(filter(None, map(untested, apps)))
    if lost.total() > max_error_share * len(apps):
        kinds = ", ".join(f"{n} {kind}" for kind, n in lost.most_common())
        full = sum(had_full_disk(r) for r in apps if r["status"] == "error")
        disk = f"; {full} of them: the guest's disk was full" if full else ""
        why.append(f"{lost.total()} of {len(apps)} apps could not be tested: {kinds}{disk}")
    return why


# ------------------------------------------------------------------ render


def _md(text: Any) -> str:
    return str(text if text is not None else "").replace("|", "\\|").replace("\n", " ")


def _reason(r: dict[str, Any]) -> str:
    cat = r.get("category") or ""
    why = "; ".join(r.get("reasons") or [])
    if len(why) > 160:
        why = why[:157] + "..."
    return f"{cat}: {why}" if cat and why else cat or why


def _warnings(r: dict[str, Any]) -> str:
    c: Counter[str] = Counter()
    for w in r.get("warnings") or []:
        c[w.get("signature") or w["kind"]] += 1
    return ", ".join(f"{k}" + (f" ({n})" if n > 1 else "") for k, n in sorted(c.items()))


def _launch(r: dict[str, Any]) -> str:
    ms = (r.get("times") or {}).get("launchToWindowMs")
    return f"{ms / 1000:.1f}" if ms is not None else ""


def _shell(r: dict[str, Any]) -> str:
    s = (r.get("window") or {}).get("shell")
    return {"xdg_shell": "Wayland", "xwayland": "X11"}.get(s, s or "")


def _attr(r: dict[str, Any]) -> str:
    a = r.get("attr") or ""
    return f"{a} (guess)" if a and r.get("mapping") == "guess" else a


def _status(r: dict[str, Any]) -> str:
    return r["status"].upper() + (" (flaky)" if r.get("flaky") else "")


def _header(doc: dict[str, Any]) -> list[str]:
    run = doc["run"]
    c = run["counts"]
    pop = run.get("popular") or {}
    part = f" (the top {WEEKLY} and quarter {run['quarter']})" if run.get("quarter") else ""
    return [
        "# flatnix app matrix",
        "",
        f"flatnix `{(run.get('flatnix') or '?')[:12]}`, "
        f"nixpkgs `{(run.get('nixpkgs') or '?')[:12]}`, "
        f"Flathub database {run.get('flathubDb') or '?'}.",
        f"Apps: {sum(c.values())} of Flathub's {pop.get('count', '?')} most installed in the "
        f"previous 30 days{part}, "
        f"from {pop.get('source', '?')} on {pop.get('fetchedAt', '?')}.",
        f"Build gate `{run.get('allowBuild') or '?'}`, {run.get('shards', '?')} shard(s), "
        f"started {run.get('started') or '?'}, finished {run.get('finished') or '?'}.",
        *(
            [f"Strictness `{run['strictness']}` (docs/security-tradeoffs.md 4.14)."]
            if run.get("strictness")
            else []
        ),
        "",
        "| PASS | WARN | FAIL | ERROR | SKIP |",
        "|---|---|---|---|---|",
        f"| {c['pass']} | {c['warn']} | {c['fail']} | {c['error']} | {c['skip']} |",
        "",
    ]


CHANGES = (
    ("regressions", "Regressions"),
    ("securityNew", "New security failures"),
    ("excused", "New failures that do not count against flatnix"),
    ("flaky", "New failures of apps known to be flaky (tests/apps/expected.json)"),
    ("improvements", "Improvements"),
)


def render_md(
    doc: dict[str, Any],
    diff: dict[str, Any],
    limit: int | None = None,
    extra: list[str] | None = None,
) -> str:
    """matrix.md (and the job summary, cut to `limit` bytes). `extra`:
    lines after the header (the comparison with the expected verdicts)."""
    lines = _header(doc) + (extra or [])
    for key, title in CHANGES:
        if diff.get(key):
            lines += [f"## {title}", "", "| app | before | after | reason |", "|---|---|---|---|"]
            lines += [
                f"| `{d['appId']}` | {d['before']} | {d['after']} "
                f"| {_md(': '.join(filter(None, (d.get('excuse'), d['reason']))))} |"
                for d in diff[key]
            ]
            lines.append("")
    if diff["newWarnings"] or diff["slower"]:
        lines += ["## Changes for information", ""]
        lines += [
            f"- `{d['appId']}`: new warning kinds {', '.join(d['kinds'])}"
            for d in diff["newWarnings"]
        ]
        lines += [
            f"- `{d['appId']}`: window after {d['afterMs'] / 1000:.1f} s "
            f"(was {d['beforeMs'] / 1000:.1f} s)"
            for d in diff["slower"]
        ]
        lines.append("")
    lines += [
        "## Results",
        "",
        "| # | app | attr | status | reason | cause | window (s) | display | warnings |",
        "|---|---|---|---|---|---|---|---|---|",
    ]
    tested = [r for r in doc["apps"] if r["status"] != "skip"]
    tested.sort(key=lambda r: (r.get("rank") or 10**6, STATUS_ORDER[r["status"]]))
    for r in tested:
        lines.append(
            f"| {r.get('rank') or ''} | {_md(r.get('name') or r['appId'])}<br>`{r['appId']}` "
            f"| {_md(_attr(r))} | **{_status(r)}** | {_md(_reason(r))} | {r.get('cause') or ''} "
            f"| {_launch(r)} | {_shell(r)} | {_md(_warnings(r))} |"
        )
    lines.append("")
    parity = parity_denials(doc)
    if parity:
        lines += [f"## {PARITY_TITLE}", "", PARITY_NOTE, "", "| call | apps | messages |"]
        lines.append("|---|---|---|")
        for p in parity[:30]:
            lines.append(
                f"| `{p['dest']}` {_md(p['member'])} | {len(p['apps'])}: "
                f"{_md(', '.join(p['apps']))} | {p['count']} |"
            )
        if len(parity) > 30:
            lines.append(f"\n{len(parity) - 30} more in results.json (`dbusDenials`).")
        lines.append("")
    skips = [r for r in doc["apps"] if r["status"] == "skip"]
    if skips:
        lines += ["## Skipped", ""]
        by: dict[str, list[dict[str, Any]]] = {}
        for r in skips:
            by.setdefault(r.get("category") or "?", []).append(r)
        for reason in sorted(by):
            lines += [f"**{reason}** ({len(by[reason])})", ""]
            for r in sorted(by[reason], key=lambda r: r.get("rank") or 10**6):
                lines.append(
                    f"- {r.get('rank') or ''}. `{r['appId']}`: "
                    + _md("; ".join(r.get("reasons") or []))
                )
            lines.append("")
    live = doc["run"].get("liveTopNew") or []
    if live:
        lines += [
            "## New in Flathub's top list since the snapshot",
            "",
            ", ".join(f"`{a}`" for a in live),
            "",
            "`scripts/app-matrix update` refreshes `tests/apps/popular.json`.",
            "",
        ]
    text = "\n".join(lines) + "\n"
    if limit and len(text.encode()) > limit:
        cut = text.encode()[: limit - 100].decode("utf-8", "ignore")
        text = cut.rsplit("\n", 1)[0] + "\n\n(cut to fit; the full matrix is in matrix.html)\n"
    return text


_CSS = """
body{font:14px/1.4 system-ui,sans-serif;margin:1.5em;color:#222}
table{border-collapse:collapse;margin:1em 0}
td,th{border:1px solid #ccc;padding:4px 6px;vertical-align:top}
th{background:#f3f3f3;text-align:left}.pass{background:#e6f4e6}.warn{background:#fff6d9}
.fail{background:#fde2e2}.error{background:#eee0f5}.skip{background:#f4f4f4;color:#666}
img{max-width:320px;display:block}code{font-size:12px}
"""


def _thumb(r: dict[str, Any], base: str, roots: dict[str, str]) -> str:
    t, root = r.get("thumbnail"), roots.get(r["appId"])
    if not t or not root:
        return ""
    try:
        with open(os.path.join(base, root, t), "rb") as f:
            data = base64.b64encode(f.read()).decode()
    except OSError:
        return ""
    img = f'<img alt="screenshot" src="data:image/jpeg;base64,{data}">'
    shot = r.get("screenshot")
    return f'<a href="{html.escape(root + "/" + shot)}">{img}</a>' if shot else img


def render_html(doc: dict[str, Any], diff: dict[str, Any], base: str, roots: dict[str, str]) -> str:
    """matrix.html, self-contained (thumbnails inlined, no scripts).
    `roots`: app ID -> its result directory relative to `base`, where the
    page is written; screenshot and log links point there."""
    e = html.escape
    head = _header(doc)
    c = doc["run"]["counts"]
    out = [
        "<!DOCTYPE html><html lang=en><head><meta charset=utf-8>",
        f"<title>flatnix app matrix</title><style>{_CSS}</style></head><body>",
        f"<h1>flatnix app matrix</h1><p>{'<br>'.join(e(x) for x in head[2:5])}</p>",
        "<table><tr><th>PASS</th><th>WARN</th><th>FAIL</th><th>ERROR</th><th>SKIP</th></tr><tr>",
        "".join(f'<td class="{s}">{c[s]}</td>' for s in ("pass", "warn", "fail", "error", "skip")),
        "</tr></table>",
    ]
    for key, title in CHANGES:
        if diff.get(key):
            out.append(
                f"<h2>{title}</h2><table><tr><th>app</th><th>before</th><th>after</th>"
                "<th>reason</th></tr>"
            )
            out += [
                f"<tr><td><code>{e(d['appId'])}</code></td><td>{e(d['before'])}</td>"
                f"<td>{e(d['after'])}</td><td>{e(d['reason'])}</td></tr>"
                for d in diff[key]
            ]
            out.append("</table>")
    out.append(
        "<h2>Results</h2><table><tr><th>#</th><th>app</th><th>attr</th><th>status</th>"
        "<th>reason</th><th>cause</th><th>window (s)</th><th>display</th><th>warnings</th>"
        "<th>screenshot</th></tr>"
    )
    for r in doc["apps"]:
        root = roots.get(r["appId"])
        links = ""
        if root:
            links = " ".join(
                f'<a href="{e(root + "/" + v)}">{e(k)}</a>'
                for k, v in (r.get("logs") or {}).items()
                if v
            )
        out.append(
            f'<tr class="{r["status"]}"><td>{r.get("rank") or ""}</td>'
            f"<td>{e(r.get('name') or r['appId'])}<br><code>{e(r['appId'])}</code></td>"
            f"<td>{e(_attr(r))}</td><td><b>{e(_status(r))}</b></td>"
            f"<td>{e(_reason(r))}</td><td>{e(r.get('cause') or '')}</td><td>{_launch(r)}</td>"
            f"<td>{_shell(r)}</td><td>{e(_warnings(r))}<br>{links}</td>"
            f"<td>{_thumb(r, base, roots)}</td></tr>"
        )
    out.append("</table>")
    parity = parity_denials(doc)
    if parity:
        out.append(
            f"<h2>{e(PARITY_TITLE)}</h2><p>{e(PARITY_NOTE)}</p>"
            "<table><tr><th>call</th><th>apps</th><th>messages</th></tr>"
        )
        out += [
            f"<tr><td><code>{e(p['dest'])}</code> {e(p['member'])}</td>"
            f"<td>{len(p['apps'])}: {e(', '.join(p['apps']))}</td><td>{p['count']}</td></tr>"
            for p in parity
        ]
        out.append("</table>")
    out.append("</body></html>")
    return "\n".join(out) + "\n"
