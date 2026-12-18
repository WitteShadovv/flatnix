# SPDX-License-Identifier: GPL-3.0-or-later
"""The build gate (docs/app-matrix.md 7.3): an app whose wrapper would compile
more than a repack is skipped, not built, so that a shard never spends an
hour on a compiler.

Input: the text `nix build --dry-run` prints on stderr (what would be built
and fetched; `--json` lists only the target, not what it needs) and `nix
derivation show` of the derivations it would build."""

import json
import re
from typing import Any

_SIZE = re.compile(
    r"\(([\d.]+) (B|KiB|MiB|GiB|TiB) download, ([\d.]+) (B|KiB|MiB|GiB|TiB) unpacked\)"
)
_UNIT = {"B": 1, "KiB": 1 << 10, "MiB": 1 << 20, "GiB": 1 << 30, "TiB": 1 << 40}
_HEAD = re.compile(r"^(?:these \d+|this) (derivations?|paths?) will be (built|fetched)")


def parse_dry_run(text: str) -> dict[str, Any]:
    """{"build": [drv...], "fetch": [path...], "downloadBytes", "unpackedBytes"}"""
    out: dict[str, Any] = {"build": [], "fetch": [], "downloadBytes": 0, "unpackedBytes": 0}
    section: list[str] | None = None
    for line in text.splitlines():
        m = _HEAD.match(line)
        if m:
            section = out["build"] if m.group(2) == "built" else out["fetch"]
            s = _SIZE.search(line)
            if s and m.group(2) == "fetched":
                out["downloadBytes"] += int(float(s.group(1)) * _UNIT[s.group(2)])
                out["unpackedBytes"] += int(float(s.group(3)) * _UNIT[s.group(4)])
            continue
        if section is not None and line.startswith("  /nix/store/"):
            section.append(line.strip())
        elif not line.startswith(" "):
            section = None
    return out


def drv_name(path: str) -> str:
    """/nix/store/<hash>-vlc-3.0.24.drv -> vlc-3.0.24"""
    base = path.rsplit("/", 1)[-1]
    base = base.split("-", 1)[1] if "-" in base else base
    return base.removesuffix(".drv")


def _flag(v: Any) -> bool:
    return v is True or v == "1"


def drv_facts(show: dict[str, Any]) -> dict[str, dict[str, Any]]:
    """`nix derivation show` JSON (either layout: Nix >= 2.32 wraps it in
    {"derivations": {...}} and drops /nix/store/) -> path -> facts."""
    drvs = show.get("derivations", show)
    out: dict[str, dict[str, Any]] = {}
    for key, d in drvs.items():
        path = key if key.startswith("/") else f"/nix/store/{key}"
        env = d.get("env") or {}
        sa = d.get("structuredAttrs") or {}
        if not sa and "__json" in env:
            sa = json.loads(env["__json"])
        attrs = {**env, **sa}
        feats = attrs.get("requiredSystemFeatures") or []
        if isinstance(feats, str):
            feats = feats.split()
        outputs = d.get("outputs") or {}
        stdenv = str(attrs.get("stdenv") or "")
        out[path] = {
            "name": d.get("name") or attrs.get("name") or drv_name(path),
            # stdenvNoCC (runCommand, writeText, symlinkJoin, buildFHSEnv's
            # parts): no C compiler in the build environment
            "noCompiler": stdenv.endswith("-no-cc"),
            "fixedOutput": any("hash" in o for o in outputs.values() if isinstance(o, dict)),
            "preferLocalBuild": _flag(attrs.get("preferLocalBuild")),
            "allowSubstitutes": not (
                "allowSubstitutes" in attrs and not _flag(attrs.get("allowSubstitutes"))
            ),
            "requiredSystemFeatures": list(feats),
        }
    return out


def judge(
    to_build: list[str],
    facts: dict[str, dict[str, Any]],
    pname: str,
    mode: str,
    own_names: list[str],
    target: str | None = None,
) -> tuple[bool, str | None, list[str]]:
    """(allowed, skip reason, the derivations that count).

    Not counted: downloads (fixed-output), trivial builds (preferLocalBuild
    or allowSubstitutes = false: wrappers, desktop items; or a stdenv
    without a C compiler: scripts, symlink trees, FHS root file systems),
    the wrapper itself and flatnix's own packages (Cachix has them).
      none    anything left is a skip;
      repack  a skip if anything left needs big-parallel or is not named
              after the app's pname (a library would be compiled);
      all     never a skip."""
    left: list[str] = []
    big: list[str] = []
    foreign: list[str] = []
    for path in to_build:
        if path == target:
            continue
        f = facts.get(path) or {"name": drv_name(path)}
        name = f["name"]
        if (
            f.get("fixedOutput")
            or f.get("preferLocalBuild")
            or not f.get("allowSubstitutes", True)
            or f.get("noCompiler")
        ):
            continue
        if any(name == o or name.startswith(o + "-") for o in own_names):
            continue
        left.append(name)
        if "big-parallel" in f.get("requiredSystemFeatures", []):
            big.append(name)
        if not (name == pname or name.startswith(pname + "-")):
            foreign.append(name)
    if mode == "all" or not left:
        return True, None, left
    if mode == "none":
        return False, f"would build {', '.join(sorted(left))}", left
    if big:
        return False, f"would build {', '.join(sorted(big))} (big-parallel)", left
    if foreign:
        return False, f"would build {', '.join(sorted(foreign))}", left
    return True, None, left
