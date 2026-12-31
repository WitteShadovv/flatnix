# SPDX-License-Identifier: GPL-3.0-or-later
"""Flathub's popularity ranking: fetching it and the snapshot in
tests/apps/popular.json (docs/app-matrix.md 5.1).

Source: `GET https://flathub.org/api/v2/collection/popular`, documented in
https://flathub.org/api/v2/openapi.json, sorted by `installs_last_month`
(installs in the previous 30 days). The website's "Popular" page uses the
same endpoint."""

import json
import time
import urllib.request
import zlib
from collections.abc import Callable
from typing import Any

from .common import SCHEMA_VERSION

API = "https://flathub.org/api/v2"
POPULAR = f"{API}/collection/popular"
DOCS = f"{API}/openapi.json"
PER_PAGE = 100
USER_AGENT = "app-matrix/1 (Python urllib)"
# the apps up to this rank are tested every week, the others in quarters
WEEKLY = 300
QUARTERS = 4

Fetch = Callable[[str], Any]


def http_json(url: str, retries: int = 3) -> Any:
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    for attempt in range(retries):
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                return json.load(r)
        except OSError:
            if attempt == retries - 1:
                raise
            time.sleep(5 * (attempt + 1))
    raise AssertionError("unreachable")


def fetch_popular(count: int, fetch: Fetch = http_json) -> tuple[list[dict[str, Any]], int]:
    """The `count` most installed apps, in Flathub's order, and the total
    number of apps the ranking has."""
    hits: list[dict[str, Any]] = []
    total = 0
    page = 1
    while len(hits) < count:
        data = fetch(f"{POPULAR}?page={page}&per_page={PER_PAGE}")
        total = int(data.get("totalHits") or 0)
        page_hits = data.get("hits") or []
        if not page_hits:
            break
        hits += page_hits
        if page >= int(data.get("totalPages") or page):
            break
        page += 1
    return hits[:count], total


def snapshot(hits: list[dict[str, Any]], total: int, fetched_at: str) -> dict[str, Any]:
    """tests/apps/popular.json from the API's hits."""
    apps = []
    for rank, h in enumerate(hits, 1):
        apps.append(
            {
                "rank": rank,
                "appId": h["app_id"],
                "name": h.get("name") or h["app_id"],
                "installsLastMonth": h.get("installs_last_month"),
                "isFreeLicense": h.get("is_free_license"),
                "type": h.get("type"),
                "runtime": h.get("runtime"),
            }
        )
    return {
        "schemaVersion": SCHEMA_VERSION,
        "source": POPULAR,
        "docs": DOCS,
        "sortedBy": "installs_last_month (installs in the previous 30 days)",
        "fetchedAt": fetched_at,
        "totalHits": total,
        "count": len(apps),
        "apps": apps,
    }


def quarter_of(app_id: str) -> int:
    """The quarter (1 to 4) of an app below the weekly ones. It depends on
    the ID alone, so that an app keeps it when the ranking changes."""
    return zlib.crc32(app_id.encode()) % QUARTERS + 1


def quarter_of_week(seconds: float) -> int:
    """The quarter a week tests. The weeks count from 1970: the week of the
    year would test a quarter twice in a row after a year with 53 weeks."""
    return int(seconds // (7 * 86400)) % QUARTERS + 1


def runtime_family(runtime: str | None) -> str:
    """org.gnome.Platform/x86_64/51 -> org.gnome.Platform"""
    return (runtime or "").split("/", 1)[0] or "unknown"
