# SPDX-License-Identifier: GPL-3.0-or-later
"""From a Flathub ID to a nixpkgs attribute, and the rows of
tests/apps/apps.json (docs/app-matrix.md 3.4 and 5.2).

Order: the curated row in apps.json wins; then flatnix's own alias table
(lib/data/aliases.json `byPname`, read in reverse); then names guessed from
the ID's last component, kept only if nixpkgs has a derivation of that
name. A guess is a proposal: the built wrapper must get the Flathub ID as
its app ID (check P3), so a wrong guess fails as `mapping`, never passes."""

import re
from collections.abc import Callable
from typing import Any

from .common import CURATED_SKIPS, SCHEMA_VERSION

# How nixpkgs names the apps of the two desktops: gnome-boxes, kdePackages.ark.
# Tried first, because `boxes` or `weather` alone are other programs.
_DESKTOPS = {"org.gnome.": "gnome-", "org.kde.": "kdePackages."}

# Variants that are rarely what a Flathub user runs: tried after the others.
_VARIANT = re.compile(r"-(bin|esr|beta|unstable|nightly|devel|dev|git|unwrapped|wayland|mobile)$")


def reverse_aliases(aliases: dict[str, Any]) -> dict[str, list[str]]:
    """Flathub ID -> nixpkgs pnames that lib/data/aliases.json maps to it,
    the plain name first."""
    out: dict[str, list[str]] = {}
    for pname, app_id in (aliases.get("byPname") or {}).items():
        out.setdefault(app_id, []).append(pname)
    for names in out.values():
        names.sort(key=lambda n: (bool(_VARIANT.search(n)), len(n), n))
    return out


def guess_names(app_id: str) -> list[str]:
    """Candidate attribute names from the ID's last component:
    org.gnome.TextEditor -> texteditor, text-editor;
    org.localsend.localsend_app -> localsend-app, localsend_app, localsend.
    Those of GNOME and KDE also as their nixpkgs names (_DESKTOPS)."""
    last = app_id.rsplit(".", 1)[-1]
    kebab = re.sub(r"(?<=[a-z0-9])(?=[A-Z])", "-", last).lower()
    out = [
        last.lower(),
        kebab,
        kebab.replace("_", "-"),
        last.lower().replace("_", "-"),
        re.sub(r"[-_](app|desktop|client)$", "", kebab.replace("_", "-")),
    ]
    for prefix, name in _DESKTOPS.items():
        if app_id.startswith(prefix):
            out = [name + n for n in out] + out
    seen: list[str] = []
    for n in out:
        if n and n not in seen:
            seen.append(n)
    return seen


def propose(
    app_id: str,
    by_flathub: dict[str, list[str]],
    exists: Callable[[str], bool],
) -> tuple[str, str] | None:
    """(attr, "alias" | "guess") for an ID without a curated row, or None."""
    for name in by_flathub.get(app_id, []):
        if exists(name):
            return name, "alias"
    for name in guess_names(app_id):
        if exists(name):
            return name, "guess"
    return None


def merge_rows(
    popular: dict[str, Any],
    apps: dict[str, Any],
    by_flathub: dict[str, list[str]],
    exists: Callable[[str], bool],
) -> tuple[dict[str, Any], list[str]]:
    """apps.json after a new popular.json: rows for new apps get a proposed
    attr (or a `not-in-nixpkgs` skip to review), rows of apps that left the
    list are kept once with `dropped: true`, rows that were already dropped
    go. Returns the new document and a list of changes for the log."""
    rows: dict[str, Any] = dict(apps.get("apps") or {})
    ranked = [a["appId"] for a in popular["apps"]]
    log: list[str] = []
    out: dict[str, Any] = {}
    for app_id in ranked:
        row = dict(rows.pop(app_id, {}))
        if row.pop("dropped", None):
            log.append(f"{app_id}: back in the list")
        if not row:
            p = propose(app_id, by_flathub, exists)
            if p:
                row = {"attr": p[0], "mapping": p[1]}
                log.append(f"{app_id}: new, {p[1]} {p[0]}")
            else:
                row = {
                    "skip": "not-in-nixpkgs",
                    "why": "no alias and no attribute named after the ID (to review)",
                }
                log.append(f"{app_id}: new, no nixpkgs attribute found")
        out[app_id] = row
    for app_id, row in sorted(rows.items()):
        if row.get("dropped"):
            log.append(f"{app_id}: removed (left the list one update ago)")
            continue
        out[app_id] = {**row, "dropped": True}
        log.append(f"{app_id}: left the list, kept as dropped")
    return {"schemaVersion": SCHEMA_VERSION, **apps, "apps": out}, log


def lint_rows(popular: dict[str, Any], apps: dict[str, Any]) -> list[str]:
    """The rules of apps.schema.json that JSON Schema cannot express."""
    errors: list[str] = []
    ranked = {a["appId"] for a in popular["apps"]}
    rows = apps.get("apps") or {}
    for app_id, row in rows.items():
        where = f"apps.json {app_id}"
        if app_id not in ranked and not row.get("dropped"):
            errors.append(f"{where}: not in popular.json and not marked dropped")
        if "skip" in row:
            if row["skip"] not in CURATED_SKIPS:
                errors.append(f"{where}: skip {row['skip']!r} is not a curated reason")
            if not row.get("why"):
                errors.append(f"{where}: a skip needs a `why`")
        elif not row.get("attr"):
            errors.append(f"{where}: neither `attr` nor `skip`")
        if row.get("hints") and not row.get("why"):
            errors.append(f"{where}: hints need a `why`")
        if row.get("mapping") == "curated" and not row.get("why"):
            errors.append(f"{where}: a curated mapping needs a `why`")
        wt = (row.get("hints") or {}).get("windowTimeout")
        if wt is not None and not 1 <= wt <= 180:
            errors.append(f"{where}: windowTimeout must be 1..180 s")
    for app_id in ranked - rows.keys():
        errors.append(f"apps.json: no row for {app_id} (run `scripts/app-matrix update`)")
    return errors
