# SPDX-License-Identifier: GPL-3.0-or-later
"""Constants and small helpers shared by every part of the app matrix."""

import json
import os
import tempfile
from pathlib import Path
from typing import Any

SCHEMA_VERSION = 1

# tests/apps (this package's parent directory) and the repository
APPS_DIR = Path(__file__).resolve().parent.parent
REPO = APPS_DIR.parent.parent

STATUSES = ("pass", "warn", "fail", "skip", "error")
# worst first: the order of the report and of `worst()`
STATUS_ORDER = {"fail": 0, "error": 1, "warn": 2, "pass": 3, "skip": 4}

# FAIL categories (docs/app-matrix.md 5.4). ERROR always has category "infra".
ERROR_CATEGORY = "infra"
FAIL_CATEGORIES = (
    "mapping",
    "profile",
    "build",
    "launch",
    "window",
    "crashed",
    "blank",
    "security",
)
# Not retried in a fresh boot: deterministic for a given build, or a
# sandbox violation (one is enough; a retry that happens to pass does not
# make it flaky).
NO_RETRY = ("mapping", "profile", "build", "security")
# Worth a control run without flatnix (sets `cause`).
CONTROL_CATEGORIES = ("launch", "window", "crashed", "blank")

# Skip reasons a person writes into apps.json (with a `why`) ...
CURATED_SKIPS = (
    "not-in-nixpkgs",
    "unfree-not-fetchable",
    "needs-hardware",
    "needs-account",
    "needs-network",
    "no-window",
    "not-on-platform",
)
# ... and the ones the planner decides on its own.
PLAN_SKIPS = (
    "attr-error",
    "broken",
    "unfree-policy",
    "not-in-binary-cache",
    "build-budget-exceeded",
    # flatnix leaves the app unsandboxed: its builtin excludes, or the
    # wrapper build passed it through (nothing of flatnix to test)
    "not-sandboxed",
)
SKIP_REASONS = CURATED_SKIPS + PLAN_SKIPS

ALLOW_BUILD = ("none", "repack", "all")

# What a WARN can be made of (result.schema.json warnings[].kind).
WARNING_KINDS = (
    "stderr",
    "dbus-denials",
    "coredump",
    "oom",
    "wider-than-flathub",
    "broad-grant",
    "outside-sandbox",
    "sandbox-unverified",
    "flaky",
    "unclean-teardown",
    "old-app-id",
    "foreign-window",
    "message-box",
)

# Defaults of the per-app steps (docs/app-matrix.md 6).
WINDOW_TIMEOUT_S = 60
WINDOW_TIMEOUT_ZYPAK_S = 90
WINDOW_TIMEOUT_MAX_S = 180
ALIVE_S = 10
DEFAULT_ESTIMATE_S = 45


def load_json(path: str | os.PathLike[str]) -> Any:
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def dump_json(data: Any) -> str:
    return json.dumps(data, indent=2, ensure_ascii=False) + "\n"


def write_json(path: str | os.PathLike[str], data: Any) -> None:
    """Write atomically (a reader never sees half a file)."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write(dump_json(data))
    os.replace(tmp, path)


def worst(statuses: list[str]) -> str:
    return min(statuses, key=lambda s: STATUS_ORDER[s]) if statuses else "pass"


def cap_text(text: str, limit: int = 256 * 1024) -> str:
    """At most `limit` bytes of `text`: its head and tail, with a marker."""
    data = text.encode("utf-8", "replace")
    if len(data) <= limit:
        return text
    half = limit // 2
    head = data[:half].decode("utf-8", "ignore")
    tail = data[-half:].decode("utf-8", "ignore")
    return f"{head}\n[... {len(data) - 2 * half} bytes cut by the app matrix ...]\n{tail}"
