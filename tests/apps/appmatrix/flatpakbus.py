# SPDX-License-Identifier: GPL-3.0-or-later
"""Whether Flatpak's D-Bus proxy would refuse a call as well (docs/app-matrix.md
6, step D3).

A denial in an app's proxy log is a message that flatnix's xdg-dbus-proxy
dropped. Flatpak runs the same proxy, with rules made of the app's Flathub
metadata (`[Session Bus Policy]`, `[System Bus Policy]`) and the rules it
gives every app (lib/data/flatpak-proxy-rules.json). `classify` replays one
logged message against those rules as xdg-dbus-proxy matches them
(flatpak-proxy.c, get_dbus_method_handler):

- `refuses`: Flatpak's proxy would drop it too. flatnix is not narrower
  than Flatpak here; the report lists it for information.
- `allows`: Flatpak's proxy would let it through. flatnix is narrower than
  Flatpak, and the app gets a WARN `dbus-denials`.
- `unknown`: the log does not carry what the verdict depends on (a call to
  a unique name, a bus method whose verdict depends on its argument, a
  message without a destination), or there are no Flathub permissions to
  compare with. Counted as `allows`.

The log does not say which bus a line belongs to, so a message counts as
refused only when no bus of Flatpak's would let it through. Nothing here
changes what the app may do; it only sorts the matrix's warnings.
"""

import json
from dataclasses import dataclass
from pathlib import Path
from typing import Any

REFUSES, ALLOWS, UNKNOWN = "refuses", "allows", "unknown"
VERDICTS = (REFUSES, ALLOWS, UNKNOWN)
BUSES = ("session", "system", "a11y")
POLICY_RANK = {"none": 0, "see": 1, "talk": 2, "own": 3}
TALK, OWN = POLICY_RANK["talk"], POLICY_RANK["own"]
# a socket in the Flathub context that replaces the proxy of a bus
UNFILTERED_SOCKETS = {"session-bus": "session", "system-bus": "system"}

RULES_FILE = "flatpak-proxy-rules.json"


def rules_path() -> Path:
    """The table: next to this package in the driver's copy (tests/apps/vm.nix
    copies it there), else lib/data of the repository."""
    here = Path(__file__).resolve().parent
    local = here / RULES_FILE
    if local.exists():
        return local
    return here.parent.parent.parent / "lib" / "data" / RULES_FILE


def load_rules(path: str | Path | None = None) -> dict[str, Any]:
    with open(path or rules_path(), encoding="utf-8") as f:
        return json.load(f)


@dataclass(frozen=True)
class Rule:
    """One xdg-dbus-proxy filter (flatpak-proxy.c, filter_new and
    filter_new_from_rule)."""

    name: str
    subtree: bool
    policy: int
    call: bool = False
    interface: str | None = None
    member: str | None = None
    path: str | None = None
    path_subtree: bool = False


def _name(spec: str) -> tuple[str, bool]:
    return (spec[:-2], True) if spec.endswith(".*") else (spec, False)


def parse_rule(arg: str, app_id: str) -> Rule:
    """`--see|--talk|--own=NAME` or `--call=NAME=RULE`, RULE being
    `[*|IFACE.*|IFACE.MEMBER][@/PATH[/*]]` (xdg-dbus-proxy's syntax);
    `{appId}` is replaced by `app_id`."""
    if not arg.startswith("--") or "=" not in arg:
        raise ValueError(f"not a proxy rule: {arg}")
    kind, _, rest = arg[2:].partition("=")
    rest = rest.replace("{appId}", app_id)
    if kind in ("see", "talk", "own"):
        name, sub = _name(rest)
        return Rule(name, sub, POLICY_RANK[kind])
    if kind != "call" or "=" not in rest:
        raise ValueError(f"not a proxy rule: {arg}")
    spec, _, rule = rest.partition("=")
    name, sub = _name(spec)
    method, at, path = rule.partition("@")
    p_sub = False
    if at and path:
        if path.endswith("/*"):
            path, p_sub = path[:-2], True
    else:
        path = None
    iface = member = None
    if method and not method.startswith("*"):
        iface = method
        if "." in method:
            iface, _, m = method.rpartition(".")
            member = None if m == "*" else m
    return Rule(name, sub, TALK, True, iface, member, path, p_sub)


def _covers(rule: Rule, dest: str) -> bool:
    """flatpak_proxy_client_get_max_policy_and_matched for a well-known name."""
    if rule.name == dest:
        return True
    return rule.subtree and dest.startswith(rule.name + ".")


def _matches(rule: Rule, path: str | None, iface: str | None, member: str | None) -> bool:
    """filter_matches for a method call."""
    if rule.policy < TALK:
        return False
    if rule.path is not None:
        if path is None:
            return False
        if rule.path_subtree:
            if not (path == rule.path or path.startswith(rule.path + "/")):
                return False
        elif path != rule.path:
            return False
    if rule.interface is not None and rule.interface != iface:
        return False
    return rule.member is None or rule.member == member


def split_member(member: str) -> tuple[str | None, str | None]:
    """`<interface>.<member>` of the log -> (interface, member). The proxy
    prints a missing interface as `(null)` or nothing."""
    if "." not in member:
        return None, member or None
    iface, _, m = member.rpartition(".")
    return (None if iface in ("", "(null)") else iface), m or None


def flatpak_rules(
    flathub: dict[str, Any] | None, app_id: str, rules: dict[str, Any]
) -> dict[str, Any] | None:
    """Flatpak's proxy rules for an app: {"session"|"system"|"a11y": [Rule],
    "unfiltered": [bus]}. `flathub`: the app's Flathub permissions (the
    `flathub` of flatnix-permissions-diff's manifest: `context`,
    `sessionBus`, `systemBus`, the architecture's overrides applied). Flatpak
    takes no bus policy from the runtime (flatpak_app_compute_permissions
    resets the runtime's permissions). None without Flathub permissions."""
    if flathub is None:
        return None
    out: dict[str, Any] = {
        bus: [parse_rule(a, app_id) for a in rules["buses"].get(bus) or []] for bus in BUSES
    }
    for bus, key in (("session", "sessionBus"), ("system", "systemBus")):
        for name, pol in sorted((flathub.get(key) or {}).items()):
            if POLICY_RANK.get(pol, 0) > 0:
                n, sub = _name(name)
                out[bus].append(Rule(n, sub, POLICY_RANK[pol]))
    sockets = (flathub.get("context") or {}).get("sockets") or []
    out["unfiltered"] = sorted(b for s, b in UNFILTERED_SOCKETS.items() if s in sockets)
    return out


def classify(
    dest: str, member: str, path: str | None, fp: dict[str, Any] | None, rules: dict[str, Any]
) -> str:
    """REFUSES, ALLOWS or UNKNOWN for one message the app sent (`member`:
    `<interface>.<member>` as the log prints it) under Flatpak's rules `fp`
    (`flatpak_rules`)."""
    if fp is None or not dest or dest.startswith(("(", ":")):
        return UNKNOWN
    iface, m = split_member(member)
    drv = rules["busDriver"]
    if dest == drv["name"]:
        # every bus lets the app talk to the bus itself, method by method
        if iface in drv["passInterfaces"]:
            return ALLOWS
        if iface != drv["interface"]:
            return REFUSES
        if m in drv["byArgument"]:
            return UNKNOWN
        return ALLOWS if m in drv["pass"] else REFUSES
    if fp["unfiltered"]:
        return ALLOWS
    for bus in BUSES:
        matched = [r for r in fp[bus] if _covers(r, dest)]
        if any(r.policy >= OWN for r in matched):
            return ALLOWS
        if any(_matches(r, path, iface, m) for r in matched):
            return ALLOWS
    return REFUSES


def classifier(flathub: dict[str, Any] | None, app_id: str, rules: dict[str, Any] | None = None):
    """classify() bound to one app: (dest, member, path) -> verdict."""
    rules = rules if rules is not None else load_rules()
    fp = flatpak_rules(flathub, app_id, rules)
    return lambda dest, member, path: classify(dest, member, path, fp, rules)
