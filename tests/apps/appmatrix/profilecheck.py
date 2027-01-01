# SPDX-License-Identifier: GPL-3.0-or-later
"""Checks P1-P4 on a built wrapper (docs/app-matrix.md 6), and the
command lines the guest starts. Reads only files of the wrapper, so it runs
on the host before the VM boots, and in the self-test's driver."""

import configparser
import json
import os
import re
import shlex
import subprocess
import tempfile
from collections.abc import Callable
from typing import Any

from . import diag

Run = Callable[[list[str]], tuple[int, str]]


def _run(argv: list[str]) -> tuple[int, str]:
    """(exit status, stdout; with stderr when the command failed)"""
    r = subprocess.run(argv, capture_output=True, text=True, timeout=120)
    return r.returncode, (r.stdout if r.returncode == 0 else r.stdout + r.stderr).strip()


def desktop_exec(path: str) -> str | None:
    cp = configparser.ConfigParser(interpolation=None, strict=False)
    cp.optionxform = str  # type: ignore[assignment,method-assign]
    try:
        cp.read(path, encoding="utf-8")
    except (configparser.Error, UnicodeDecodeError):
        return None
    if "Desktop Entry" not in cp:
        return None
    return cp["Desktop Entry"].get("Exec")


def exec_argv(value: str) -> list[str]:
    """argv of an Exec= value started without files: field codes, file
    forwarding markers and --file-forwarding dropped (the Desktop Entry
    spec; Flatpak's `@@`/`@@u` markers, docs/interfaces.md)."""
    out = []
    for tok in shlex.split(value):
        if re.fullmatch(r"%[fFuUickdDnNvm]", tok) or tok in ("@@", "@@u", "@@f"):
            continue
        if tok == "--file-forwarding":
            continue
        out.append(tok.replace("%%", "%"))
    return out


def unwrapped_argv(argv: list[str]) -> list[str] | None:
    """The app's own command from a flatnix-run command line (after `--`)."""
    if argv and os.path.basename(argv[0]) == "flatnix-run" and "--" in argv:
        return argv[argv.index("--") + 1 :]
    return None


def fhs_package_argv(argv: list[str]) -> list[str]:
    """`argv` for the control run (the app without flatnix). In FHS mode
    the sandbox runs a launcher's init script, a file of the package's
    `launchers` derivation (`<out>/bin/<name>`, listed in
    `<out>/launchers.json`) that only works inside the FHS root; without
    flatnix the package runs that launcher's bubblewrap script (its
    `path`). The program word, also behind an `env` prefix, is replaced;
    anything else is returned as it is."""
    i = 0
    if argv and os.path.basename(argv[0]) == "env":
        i = 1
        while i < len(argv) and "=" in argv[i] and not argv[i].startswith("-"):
            i += 1
    if i >= len(argv) or not argv[i].startswith("/"):
        return argv
    prog = argv[i]
    index = os.path.join(os.path.dirname(os.path.dirname(prog)), "launchers.json")
    try:
        with open(index, encoding="utf-8") as f:
            launchers = json.load(f).get("launchers") or []
    except (OSError, ValueError, AttributeError):
        return argv
    for ln in launchers:
        if isinstance(ln, dict) and ln.get("init") == prog and isinstance(ln.get("path"), str):
            return argv[:i] + [ln["path"]] + argv[i + 1 :]
    return argv


def renamed_to_app(g: dict[str, Any], app_id: str) -> bool:
    """The group kept an ID that Flathub renamed to `app_id`: the package
    ships the old ID, and flatnix keeps it (docs/updates.md 3)."""
    return ((g.get("eol") or {}).get("rebasedTo")) == app_id


def pick_group(groups: list[dict[str, Any]], app_id: str) -> dict[str, Any]:
    """The manifest group of the app `app_id` (a Flathub ID): the one with
    that ID, else one that kept the ID Flathub renamed to it, else the
    first."""
    return next(
        (g for g in groups if g.get("appId") == app_id),
        next((g for g in groups if renamed_to_app(g, app_id)), groups[0]),
    )


def check_wrapper(
    wrapper: str,
    app_id: str,
    db_path: str,
    hints: dict[str, Any] | None = None,
    main_program: str | None = None,
    run: Run = _run,
    arch: str = "x86_64",
) -> dict[str, Any]:
    """{"failure": (category, reason) | None, "warnings": [...],
    "profile": {...}, "command": [...], "control": [...] | None,
    "zypak": bool, "sandboxAppId": the ID the app runs with,
    "flathubBus": the D-Bus part of its Flathub permissions (flathub_bus)}. `db_path`:
    the flathub-permissions.json the wrapper was built with; `arch`: the
    Flatpak arch of its entries."""
    hints = hints or {}
    res: dict[str, Any] = {
        "failure": None,
        "warnings": [],
        "profile": {},
        "command": None,
        "control": None,
        "zypak": False,
    }
    man_path = os.path.join(wrapper, "nix-support", "flatnix-manifest.json")
    # P1: a manifest, a wrapped group, its profile
    try:
        with open(man_path, encoding="utf-8") as f:
            manifest = json.load(f)
    except (OSError, ValueError) as e:
        res["failure"] = ("profile", f"no flatnix manifest ({e.__class__.__name__})")
        return res
    if manifest.get("decision") != "wrapped" or not manifest.get("groups"):
        res["failure"] = (
            "profile",
            f"not wrapped: {manifest.get('decision')} ({manifest.get('reason')})",
        )
        return res
    groups = manifest["groups"]
    group = pick_group(groups, app_id)
    prof_path = os.path.join(wrapper, group["profile"])
    try:
        with open(prof_path, encoding="utf-8") as f:
            profile = json.load(f)
    except (OSError, ValueError) as e:
        res["failure"] = ("profile", f"profile {group['profile']} unreadable: {e}")
        return res
    match = profile.get("match") or {}
    res["profile"] = {
        "appId": profile.get("appId"),
        "source": match.get("source"),
        "method": match.get("method"),
        "groups": [g.get("appId") for g in groups],
        "dbGenerated": match.get("dbGenerated"),
    }
    res["zypak"] = bool(manifest.get("chromiumSandbox")) or "zypak" in json.dumps(
        profile.get("command")
    )

    # the command: desktop entry named after the app ID, else the hint's,
    # else the group's first with Exec=; else bin/<mainProgram>
    apps_dir = os.path.join(wrapper, "share", "applications")
    files = list(group.get("desktopFiles") or [])
    want = [f"{app_id}.desktop"]
    if hints.get("desktopId"):
        want.insert(0, f"{hints['desktopId'].removesuffix('.desktop')}.desktop")
    ordered = [f for f in want if f in files] + [f for f in files if f not in want]
    for name in ordered:
        value = desktop_exec(os.path.join(apps_dir, name))
        if value:
            res["command"] = exec_argv(value)
            res["desktopFile"] = name
            break
    if res["command"] is None:
        bins = [b for b in group.get("bins") or [] if not b.startswith(".")]
        pick = main_program if main_program in bins else (bins[0] if bins else None)
        if pick:
            res["command"] = [os.path.join(wrapper, "bin", pick)]
    if res["command"] is None:
        res["failure"] = ("profile", "no desktop entry with Exec= and no program in bin/")
        return res
    launch = res["command"]
    if unwrapped_argv(launch) is None:
        # a bin/ wrapper script: `exec flatnix-run ... -- <app> "$@"`
        try:
            with open(launch[0], encoding="utf-8", errors="replace") as f:
                m = re.search(r"^exec (\S*/flatnix-run .*)$", f.read(), re.MULTILINE)
            if m:
                launch = [t for t in shlex.split(m.group(1)) if t != "$@"]
        except OSError:
            pass
    ctl = unwrapped_argv(launch)
    if ctl:
        ctl = fhs_package_argv(ctl)
    res["control"] = (ctl + list(hints.get("args") or [])) if ctl else None
    res["command"] = res["command"] + list(hints.get("args") or [])

    # P2: the launcher's own validation
    if launch[0].endswith("/flatnix-run"):
        rc, out = run([launch[0], "--check-profile", prof_path])
        res["profile"]["checkProfile"] = "ok" if rc == 0 else out[-500:]
        if rc != 0:
            res["failure"] = ("profile", f"flatnix-run --check-profile: {out[-300:]}")
            return res
    else:
        res["failure"] = ("profile", f"the command does not start flatnix-run: {launch[0]}")
        return res

    # P3: the Flathub ID, from the Flathub database. A package that ships
    # the ID Flathub renamed to this one keeps it, with that entry's
    # permissions: the app is tested under the ID it runs with.
    sandbox_id = app_id
    if (
        match.get("source") == "flathub"
        and profile.get("appId") != app_id
        and renamed_to_app(group, app_id)
    ):
        sandbox_id = profile["appId"]
        res["warnings"].append(
            {
                "kind": "old-app-id",
                "sample": f"runs as {sandbox_id}, the ID its package ships; "
                f"Flathub renamed it to {app_id}",
            }
        )
    elif profile.get("appId") != app_id or match.get("source") != "flathub":
        res["failure"] = (
            "mapping",
            f"matched {profile.get('appId')} via {match.get('method')} "
            f"(source {match.get('source')}), expected {app_id} from Flathub",
        )
        return res
    res["sandboxAppId"] = sandbox_id

    # P4: compared with the Flathub entry, by flatnix's own tool
    d, err, flathub = flathub_comparison(wrapper, sandbox_id, launch[0], db_path, arch, run)
    if d is None:
        res["failure"] = ("profile", f"flatnix-permissions-diff: {err}")
        return res
    narrowed_replacements(d, group)
    identity_replacements(d, group)
    res["flathubBus"] = flathub_bus(flathub)
    res["profile"]["diffVsFlathub"] = d
    if d["wider"]:
        res["warnings"].append(
            {
                "kind": "wider-than-flathub",
                "count": len(d["wider"]),
                "sample": ", ".join(d["wider"])[:300],
            }
        )
    res["profile"]["filesystems"] = list(
        ((profile.get("permissions") or {}).get("context") or {}).get("filesystems") or []
    )
    res["profile"]["network"] = "network" in (
        ((profile.get("permissions") or {}).get("context") or {}).get("shared") or []
    )
    return res


def narrowed_replacements(d: dict[str, list[str]], group: dict[str, Any]) -> None:
    """strictness = "narrowed" (docs/security-tradeoffs.md 4.14): the
    filesystems that replaced a revoked broad grant lie inside it, so the
    build's own record of them (the group's `narrowing`) moves them from
    `wider` to `narrower`. Other added filesystems stay wider."""
    repl: dict[str, str] = {}
    for x in (group.get("narrowing") or {}).get("narrowed") or []:
        for r in x.get("replacement") or []:
            repl.setdefault(f"+ filesystems={r}", x.get("grant") or "?")
    keep = []
    for c in d["wider"]:
        if c in repl:
            d["narrower"].append(f"{c} (narrowed from {repl[c]})")
        else:
            keep.append(c)
    d["wider"] = keep


def flathub_bus(flathub: dict[str, Any] | None) -> dict[str, Any] | None:
    """What decides Flatpak's D-Bus proxy rules in Flathub permissions: the
    bus policies and the sockets that replace a proxy
    (flatpakbus.flatpak_rules)."""
    if flathub is None:
        return None
    sockets = (flathub.get("context") or {}).get("sockets") or []
    return {
        "context": {"sockets": sorted(s for s in sockets if s in ("session-bus", "system-bus"))},
        "sessionBus": dict(flathub.get("sessionBus") or {}),
        "systemBus": dict(flathub.get("systemBus") or {}),
    }


def identity_replacements(d: dict[str, list[str]], group: dict[str, Any]) -> None:
    """An app ID that is not confirmed (docs/security-tradeoffs.md 4.11):
    the build withholds Flathub's devices=all and grants the GPU in its
    place (`identityWithheld` in the group). `dri` lies inside `all`, so it
    moves from `wider` to `narrower`, also as a conditional grant."""
    if "--device=all" not in (group.get("identityWithheld") or []):
        return
    keep = []
    for c in d["wider"]:
        if c == "+ devices=dri" or c.startswith("+ devices=if:dri:"):
            d["narrower"].append(f"{c} (in place of devices=all: app ID not confirmed)")
        else:
            keep.append(c)
    d["wider"] = keep


def flathub_dconf(db_path: str, app_id: str, arch: str) -> dict[str, Any]:
    """The dconf paths of a Flathub entry. The manifest's `flathub` leaves
    them out (flathubKeys in lib/data/shared-lists.json)."""
    with open(db_path, encoding="utf-8") as f:
        entry = json.load(f).get(app_id) or {}
    override = (entry.get("archOverrides") or {}).get(arch) or {}
    return (override["dconf"] if "dconf" in override else entry.get("dconf")) or {}


def unset_as_null(flathub: dict[str, Any]) -> dict[str, Any]:
    """Flathub permissions with `context.unset-environment` written as a
    profile has it: null values in `environment` (docs/profile-schema.md)."""
    context = dict(flathub.get("context") or {})
    unset = context.pop("unset-environment", None)
    if not unset:
        return flathub
    environment = {**(flathub.get("environment") or {}), **dict.fromkeys(unset)}
    return {**flathub, "context": context, "environment": environment}


def flathub_comparison(
    wrapper: str, app_id: str, launcher: str, db_path: str, arch: str, run: Run
) -> tuple[dict[str, list[str]] | None, str, dict[str, Any] | None]:
    """Check P4: the wrapper's permissions against its Flathub entry.

    `flatnix-permissions-diff --write-manifest` writes the manifest a NixOS
    system would get for this wrapper: per app the merged permissions and,
    for an app matched on Flathub, its raw Flathub permissions (the
    entry's arch overrides applied). The comparison is the same tool's
    `--json OLD NEW`, with OLD the same entry whose permissions are the
    Flathub ones; it labels every change widen, narrow or other.
    -> ({"wider", "narrower", "other"}, "", the Flathub permissions) or
    (None, why, None)."""
    tool = os.path.join(os.path.dirname(launcher), "flatnix-permissions-diff")
    with tempfile.TemporaryDirectory(prefix="flatnix-app-matrix-") as tmp:
        roots = os.path.join(tmp, "roots")
        new = os.path.join(tmp, "profile.json")
        old = os.path.join(tmp, "flathub.json")
        with open(roots, "w", encoding="utf-8") as f:
            f.write(wrapper + "\n")
        rc, out = run(
            [tool, "--write-manifest", new, "--roots", roots, "--db", db_path, "--arch", arch]
        )
        if rc != 0:
            return None, out[-300:], None
        try:
            with open(new, encoding="utf-8") as f:
                manifest = json.load(f)
        except (OSError, ValueError) as e:
            return None, f"unreadable manifest ({e.__class__.__name__})", None
        entry = (manifest.get("apps") or {}).get(app_id)
        if not entry or "flathub" not in entry:
            return None, f"the manifest has no Flathub permissions for {app_id}", None
        mine = {**entry}
        mine.pop("flathub")
        try:
            dconf = flathub_dconf(db_path, app_id, arch)
        except (OSError, ValueError) as e:
            return None, f"unreadable Flathub database ({e.__class__.__name__})", None
        theirs = {
            **mine,
            "permissions": {
                **unset_as_null(entry["flathub"]),
                **({"dconf": dconf} if dconf else {}),
            },
        }
        for path, e in ((new, mine), (old, theirs)):
            with open(path, "w", encoding="utf-8") as f:
                json.dump({**manifest, "apps": {app_id: e}}, f)
        rc, out = run([tool, "--json", old, new])
        if rc != 0:
            return None, out[-300:], None
        try:
            changes = json.loads(out)
        except ValueError:
            return None, f"not JSON: {out[:200]}", None
    return diag.flathub_diff(changes), "", entry["flathub"]
