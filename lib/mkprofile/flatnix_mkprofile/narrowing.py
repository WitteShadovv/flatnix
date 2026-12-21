# SPDX-License-Identifier: GPL-3.0-or-later
#
# strictness = "narrowed" (docs/security-tradeoffs.md 4.14): the curated
# grant rules of lib/data/narrowing.json. A rule is keyed by a broad
# Flathub filesystem grant, never by an app: it revokes the grant and adds
# narrow directories in its place when the app shows a generic signal
# (component.ExecScanner.file_chooser_portal). Narrowing only ever removes
# access the Flathub entry gave; the replacement directories lie inside
# what the revoked grant reached.

import json
import os

from .context import BROAD_FILESYSTEMS, MODE_CREATE, MODE_RO, ContextError, parse_finish_args

STRICTNESS_MODES = ("flathub", "narrowed")
DEFAULT_STRICTNESS = "flathub"
# the signals a rule may require (the table's `signals` must name these)
SIGNALS = ("file-chooser-portal",)
# the layer name in the profile's match.layers
LAYER = "nix-narrowed"
# Replacements a rule may add: user directories of the home directory that
# are not broad themselves and hold no files that host programs run
# (docs/security-tradeoffs.md 4.2 lists the broad ones).
ALLOWED_REPLACEMENTS = (
    "xdg-desktop",
    "xdg-documents",
    "xdg-download",
    "xdg-music",
    "xdg-pictures",
    "xdg-public-share",
    "xdg-videos",
)
# the grants whose reach includes every ALLOWED_REPLACEMENTS directory
# (they are in the home directory): a rule may only replace one of these
HOME_COVERING = ("home", "host", "host-root")


class TableError(ValueError):
    pass


def table_file():
    """lib/data/narrowing.json: the installed package has it next to this
    module, a source tree two levels up."""
    here = os.path.dirname(os.path.abspath(__file__))
    for p in (
        os.path.join(here, "data", "narrowing.json"),
        os.path.join(here, "..", "..", "data", "narrowing.json"),
    ):
        if os.path.isfile(p):
            return p
    raise TableError("narrowing.json not found next to " + here)


def validate(table):
    """The table's rules, checked: {grant: (replacements, signal)}. Raises
    TableError for a table that names an unknown grant, signal or
    replacement, leaves a broad grant out, or replaces a grant whose reach
    does not cover its replacements."""
    if not isinstance(table, dict) or table.get("schemaVersion") != 1:
        raise TableError("narrowing.json: schemaVersion must be 1")
    signals = table.get("signals") or {}
    for s in signals:
        if s not in SIGNALS:
            raise TableError(f"narrowing.json: unknown signal {s!r}")
    rules = table.get("rules") or {}
    kept = table.get("kept") or {}
    for k in list(rules) + list(kept):
        if k not in BROAD_FILESYSTEMS:
            raise TableError(f"narrowing.json: {k!r} is not a broad filesystem grant")
    both = set(rules) & set(kept)
    if both:
        raise TableError(f"narrowing.json: in both rules and kept: {', '.join(sorted(both))}")
    missing = [k for k in BROAD_FILESYSTEMS if k not in rules and k not in kept]
    if missing:
        raise TableError(f"narrowing.json: no rule and no kept entry for {', '.join(missing)}")
    for k, why in kept.items():
        if not isinstance(why, str) or not why:
            raise TableError(f"narrowing.json: kept[{k!r}] needs a reason")
    out = {}
    for k, r in rules.items():
        if not isinstance(r, dict):
            raise TableError(f"narrowing.json: rules[{k!r}] is not an object")
        if k not in HOME_COVERING:
            raise TableError(
                f"narrowing.json: rules[{k!r}]: only {', '.join(HOME_COVERING)} cover the"
                " replacement directories"
            )
        sig = r.get("requires")
        if sig not in SIGNALS or sig not in signals:
            raise TableError(f"narrowing.json: rules[{k!r}].requires: unknown signal {sig!r}")
        rep = r.get("replace")
        if not isinstance(rep, list) or len(set(rep)) != len(rep):
            raise TableError(f"narrowing.json: rules[{k!r}].replace must be a list without repeats")
        for x in rep:
            if x not in ALLOWED_REPLACEMENTS:
                raise TableError(
                    f"narrowing.json: rules[{k!r}].replace: {x!r} is not one of"
                    f" {', '.join(ALLOWED_REPLACEMENTS)}"
                )
            try:
                parse_finish_args([f"--filesystem={x}"])
            except ContextError as e:
                raise TableError(f"narrowing.json: rules[{k!r}].replace: {x!r}: {e}") from e
        if not isinstance(r.get("why"), str) or not r["why"]:
            raise TableError(f"narrowing.json: rules[{k!r}] needs a reason (why)")
        out[k] = (tuple(rep), sig)
    return out


_TABLE = None


def load(path=None):
    """(rules, kept) of the table at `path` (default: table_file()); the
    default table is read once."""
    global _TABLE
    if path is None and _TABLE is not None:
        return _TABLE
    with open(path or table_file(), encoding="utf-8") as f:
        table = json.load(f)
    res = (validate(table), dict(table.get("kept") or {}))
    if path is None:
        _TABLE = res
    return res


def mode_suffix(mode):
    """The finish-args suffix that keeps a grant's mode: read-only stays
    read-only."""
    if mode == MODE_RO:
        return ":ro"
    if mode == MODE_CREATE:
        return ":create"
    return ""


def layer_args(narrowed):
    """The finish-args of the nix-narrowed layer: [(grant key, mode,
    replacements)] -> revocations, then the replacements in the grant's
    mode."""
    args = [f"--nofilesystem={k}" for k, _m, _r in narrowed]
    for _k, m, rep in narrowed:
        args += [f"--filesystem={x}{mode_suffix(m)}" for x in rep]
    return args
