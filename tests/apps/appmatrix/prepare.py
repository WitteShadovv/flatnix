# SPDX-License-Identifier: GPL-3.0-or-later
"""From a built wrapper to what the test driver needs: checks P1-P4 on the
host, then the command lines and limits of the guest steps."""

from typing import Any

from . import profilecheck
from . import result as R
from .common import ALIVE_S, WINDOW_TIMEOUT_MAX_S, WINDOW_TIMEOUT_S, WINDOW_TIMEOUT_ZYPAK_S


def store_root(path: str | None) -> str | None:
    """/nix/store/<hash>-name/bin/x -> /nix/store/<hash>-name"""
    if not path or not path.startswith("/nix/store/"):
        return None
    return "/".join(path.split("/")[:4])


def job_app(
    entry: dict[str, Any],
    wrapper: str,
    db_path: str,
    res: dict[str, Any],
    run: profilecheck.Run | None = None,
    arch: str = "x86_64",
) -> dict[str, Any] | None:
    """The driver's entry for this app, or None when a host-side check
    failed (recorded in `res`). `db_path`: the Flathub database the
    wrapper was built with."""
    hints = entry.get("hints") or {}
    kw = {"run": run} if run else {}
    pc = profilecheck.check_wrapper(
        wrapper, entry["appId"], db_path, hints, entry.get("mainProgram"), arch=arch, **kw
    )
    res["profile"] = pc["profile"]
    res["warnings"] += pc["warnings"]
    if pc["failure"]:
        if pc["failure"][0] == "profile":
            res["cause"] = "flatnix"  # the wrapper is flatnix's own work
        R.fail(res, *pc["failure"])
        return None
    timeout = hints.get("windowTimeout") or (
        WINDOW_TIMEOUT_ZYPAK_S if pc["zypak"] else WINDOW_TIMEOUT_S
    )
    return {
        "appId": entry["appId"],
        # the ID of its sandbox (/.flatpak-info, ~/.var/app): the Flathub ID,
        # or the old one a renamed app's package still ships
        "sandboxAppId": pc.get("sandboxAppId") or entry["appId"],
        "command": pc["command"],
        "control": pc["control"],
        "windowTimeout": min(int(timeout), WINDOW_TIMEOUT_MAX_S),
        "aliveSeconds": int(hints.get("aliveSeconds") or ALIVE_S),
        "filesystems": pc["profile"].get("filesystems") or [],
        "network": bool(pc["profile"].get("network")),
        "appRoot": store_root((pc["control"] or [None])[0]),
        # what Flatpak's D-Bus proxy would allow it (step D3, flatpakbus)
        "flathubBus": pc.get("flathubBus"),
        "result": res,
    }
