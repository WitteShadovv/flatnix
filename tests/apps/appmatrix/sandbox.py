# SPDX-License-Identifier: GPL-3.0-or-later
"""Checks X1-X6 (docs/app-matrix.md 6) on the report of
tests/apps/appcheck.py: is every process of the app in its sandbox, with
the guarantees a Flatpak sandbox has?"""

from typing import Any

from . import diag

HELPERS = ("bwrap", "xdg-dbus-proxy")
# flatnix's own processes outside the sandbox: the launcher, bwrap, and
# the host side of the Spawn portal (docs/spawn.md)
LAUNCHER = ("flatnix-run", "bwrap", "flatnix-spawn")


def _hex0(v: str | None) -> bool:
    try:
        return int(v or "1", 16) == 0
    except ValueError:
        return False


def evaluate(
    report: dict[str, Any],
    app_id: str,
    filesystems: list[str],
    network: bool,
    app_root: str | None,
    window_pid: int | None,
) -> tuple[dict[str, Any], list[str], list[dict[str, Any]]]:
    """(findings for result.json, failures, warnings)."""
    procs = report.get("procs") or []
    fails: list[str] = []
    warns: list[dict[str, Any]] = []
    app_procs = [p for p in procs if p["sandboxed"] and p["comm"] not in HELPERS]
    proxies = [p for p in procs if p["sandboxed"] and p["comm"] == "xdg-dbus-proxy"]

    def own(p: dict[str, Any]) -> bool:
        """A program of the app's own package (never excused by its name)."""
        return bool(app_root) and any(
            (p.get(k) or "").startswith(f"{app_root}/") for k in ("exe", "argv0")
        )

    outside = [p for p in procs if not p["sandboxed"] and (p["comm"] not in LAUNCHER or own(p))]
    found: dict[str, Any] = {
        "processes": len(app_procs),
        "proxies": len(proxies),
        "outside": [f"{p['comm']} ({p['pid']})" for p in outside],
    }
    for p in outside:
        exe = p.get("exe") or p.get("argv0") or ""
        if own(p):
            fails.append(f"the app's own program runs outside the sandbox: {p['comm']} {exe}")
        else:
            warns.append({"kind": "outside-sandbox", "sample": f"{p['comm']} {exe}"})
    if not app_procs:
        fails.append("no process of the app runs in a sandbox")
        return found, fails, warns
    main = next((p for p in app_procs if p["pid"] == window_pid), app_procs[0])
    found["inspected"] = {"pid": main["pid"], "comm": main["comm"]}

    # X1 /.flatpak-info
    wrong = sorted(
        {str(p["flatpakInfoAppId"]) for p in app_procs if p["flatpakInfoAppId"] != app_id}
    )
    found["flatpakInfo"] = "ok" if not wrong else f"app IDs {wrong}"
    if wrong:
        fails.append(f"/.flatpak-info names {', '.join(wrong)}, not {app_id}")

    # X2 seccomp, no_new_privs, no capabilities: every process of the app
    bad: list[str] = []
    for p in app_procs:
        st = p.get("status") or {}
        why = []
        if st.get("Seccomp") != "2":
            why.append(f"Seccomp {st.get('Seccomp')}")
        if "Seccomp_filters" in st and int(st["Seccomp_filters"] or 0) < 1:
            why.append("no seccomp filter")
        if st.get("NoNewPrivs") != "1":
            why.append(f"NoNewPrivs {st.get('NoNewPrivs')}")
        if not _hex0(st.get("CapEff")):
            why.append(f"CapEff {st.get('CapEff')}")
        if why:
            bad.append(f"{p['comm']} ({p['pid']}): {', '.join(why)}")
    st = main.get("status") or {}
    found.update(
        seccomp=st.get("Seccomp"),
        seccompFilters=st.get("Seccomp_filters"),
        noNewPrivs=st.get("NoNewPrivs"),
        capEff=st.get("CapEff"),
    )
    if bad:
        fails.append("without the sandbox's restrictions: " + "; ".join(bad[:5]))

    # X3 namespaces, compared with the compositor's
    ref = (report.get("ref") or {}).get("ns") or {}
    ns = main.get("ns") or {}
    found["namespaces"] = {
        k: ("own" if ns.get(k) != ref.get(k) else "shared") for k in ("user", "mnt", "pid", "net")
    }
    for k in ("user", "mnt", "pid"):
        if ns.get(k) is None or ns.get(k) == ref.get(k):
            fails.append(f"shares the host's {k} namespace")
    if not network and found["namespaces"]["net"] == "shared":
        fails.append("shares the host's network namespace without network access")

    # X4 home canaries
    seen = []
    for rel, visible in (main.get("canaries") or {}).items():
        if not visible:
            continue
        grant = diag.grant_covers(rel, filesystems)
        if grant:
            seen.append(f"~/{rel} (through {grant})")
        else:
            fails.append(f"~/{rel} is visible without a filesystem grant")
    found["home"] = {"canariesVisible": seen}
    if seen:
        warns.append({"kind": "broad-grant", "count": len(seen), "sample": ", ".join(seen)})

    # X5 D-Bus: a proxied bus, never the real one
    bus = main.get("bus") or {}
    found["dbus"] = {"address": bus.get("address"), "proxy": bool(proxies)}
    if bus.get("address"):
        real = report.get("hostBus")
        found["dbus"]["realBusHidden"] = bus.get("inside") != real
        if real and bus.get("inside") == real:
            fails.append("the session bus inside is the host's own bus socket")
        if not proxies:
            fails.append("a session bus without an xdg-dbus-proxy")

    # X6 Wayland: a security-context socket, not the compositor's own
    wl = main.get("wayland")
    found["wayland"] = wl
    if wl:
        if wl.get("inside") and wl.get("inside") == report.get("hostWayland"):
            fails.append("connected to the compositor's own Wayland socket")
        elif wl.get("inside") and not wl.get("securityContext"):
            fails.append("the Wayland socket is not a security-context socket")
    found["x11"] = bool(main.get("x11"))
    return found, fails, warns
