# SPDX-License-Identifier: GPL-3.0-or-later
"""Pure functions over what a test run collected: stderr signatures,
xdg-dbus-proxy logs, screenshot pixels, filesystem grants and the profile
compared with its Flathub entry."""

import collections
import re
from collections.abc import Callable
from typing import Any

# ------------------------------------------------------------------ stderr


def load_signatures(doc: dict[str, Any]) -> list[dict[str, Any]]:
    """signatures.json -> [{"id", "re", "context"}]"""
    out = []
    for s in doc["signatures"]:
        out.append(
            {
                "id": s["id"],
                "re": re.compile(s["pattern"], re.MULTILINE),
                "context": bool(s.get("context")),
            }
        )
    return out


# The lines flatnix-run prints after a failed start (after_exit in
# launcher/src/run/advice.rs): its guess at the cause, which quotes app
# messages such as "cannot open display", and the path of its log. They
# are not the app's output: matched as such, the guess became the FAIL
# reason and hid the app's own error. The first-start notice
# (first_start_line in launcher/src/run/notice.rs) is flatnix's too: every
# matrix start is a first start, so matched as a launcher warning it made
# every PASS a WARN. The same goes for user directories that a fresh home
# does not have (launcher/src/run/userdirs.rs).
_FAILED_START = re.compile(
    r"^flatnix-run(\[[^\]\s]*\])?: "
    r"(the app .* s after the start\b|launcher log of this start: "
    r"|(warning: )?first start of \S+ in the sandbox: "
    r"|warning: What the app saves in .+ is lost when it closes: )"
)
# the most of the stderr tail a FAIL reason quotes: the report cuts the
# joined reasons at 300 characters, and the last line is the one to keep
REASON_CHARS = 240


def _app_lines(text: str) -> list[str]:
    return [ln for ln in text.splitlines() if not _FAILED_START.match(ln)]


def stderr_reason(text: str, limit: int = REASON_CHARS) -> str:
    """The end of a failed start's stderr for its FAIL reason: the last
    non-empty lines, without flatnix-run's failed-start lines, joined with
    " | " and cut from the front to `limit` characters ("..." marks a cut).
    Only the lines that can fit are joined, so a huge log costs no more."""
    lines: list[str] = []
    size = 0
    for ln in reversed(text.splitlines()):
        ln = ln.strip()
        if not ln or _FAILED_START.match(ln):
            continue
        lines.append(ln)
        size += len(ln) + 3
        if size > limit:
            break
    out = " | ".join(reversed(lines))
    if len(out) > limit:
        out = "..." + out[-(limit - 3) :]
    return out


# the most of the reason that context lines may take before the stderr tail
CONTEXT_CHARS = 100


def fail_reason(ctx: list[str], text: str) -> str:
    """The FAIL reason of a start without a window: the context samples
    (scan_log's `context` warnings) that the stderr tail does not already
    show, then the stderr tail, so the app's last error line always ends
    it. At most REASON_CHARS characters."""
    tail = stderr_reason(text)
    extra = [c.strip() for c in ctx if c.strip() and c.strip() not in tail]
    if not extra:
        return tail
    head = "; ".join(extra)
    if len(head) > CONTEXT_CHARS:
        head = head[: CONTEXT_CHARS - 3] + "..."
    if not tail:
        return head
    return f"{head}; {stderr_reason(text, REASON_CHARS - len(head) - 2)}"


def scan_log(text: str, sigs: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """One warning per signature that matches: {"kind": "stderr",
    "signature", "count", "sample"} (the first matching line).
    flatnix-run's failed-start lines are not scanned."""
    text = "\n".join(_app_lines(text))
    out = []
    for s in sigs:
        hits = list(s["re"].finditer(text))
        if not hits:
            continue
        start = text.rfind("\n", 0, hits[0].start()) + 1
        end = text.find("\n", hits[0].end())
        line = text[start : end if end >= 0 else len(text)]
        out.append(
            {
                "kind": "stderr",
                "signature": s["id"],
                "count": len(hits),
                "sample": line[:300],
                **({"context": True} if s["context"] else {}),
            }
        )
    return out


# ---------------------------------------------------------- D-Bus proxy log

# A message from the app, as xdg-dbus-proxy's --log prints it to stdout
# (print_outgoing_header in flatpak-proxy.c):
#   C<serial>: -> <dest> call <interface>.<member> at <path>
#   C<serial>: -> <dest> signal <interface>.<member> at <path>
_OUT = re.compile(r"^C-?\d+: -> (\(no dest\)|\S+) (call|signal) (\S*) at (\S*)\s*$")
# the filter's verdict on the message just printed: *DENIED* (the name is
# visible, the call is not allowed) or *HIDDEN* (the name is not even
# visible), with " (ping)" when the proxy answers the app with an error
_VERDICT = re.compile(r"^\*(DENIED|HIDDEN)\*")

# (dest, "<interface>.<member>", path) -> what Flatpak's proxy would do
# (appmatrix.flatpakbus.classify)
Classify = Callable[[str, str, str], str]


def parse_proxy_log(text: str, classify: Classify | None = None) -> list[dict[str, Any]]:
    """The app's D-Bus messages that xdg-dbus-proxy's filter dropped.

    FLATNIX_LOG_DBUS=session,system,a11y makes flatnix-run pass --log for
    those buses; the proxy writes the log to its stdout, which is
    flatnix-run's (and so the app's unit's) stdout. Every other line is
    ignored: replies and signals from the bus (`B<serial>: <- ...`), the
    calls the proxy makes itself (`fake ...`), the markers for messages it
    let through or rewrote (*SKIPPED*, *REWRITTEN*, *FILTERED IN*), and the
    app's own output. The log does not say which bus a line belongs to.

    Returns [{"dest", "member", "verdict", "count"}], most frequent first;
    `member` is "<interface>.<member>" (no interface: just the member).
    With `classify`, each entry also has `flatpak`: whether Flatpak's proxy
    would refuse the message too (flatpakbus.classify, per message: one
    destination and member can give two entries when their object paths
    are judged apart)."""
    counts: collections.Counter[tuple[str, str, str, str]] = collections.Counter()
    last: tuple[str, str, str] | None = None
    for line in text.splitlines():
        m = _OUT.match(line)
        if m:
            last = (m.group(1), m.group(3).lstrip("."), m.group(4))
            continue
        v = _VERDICT.match(line)
        if v and last:
            fp = classify(*last) if classify else ""
            counts[(last[0], last[1], v.group(1).lower(), fp)] += 1
        # a verdict belongs to the message printed right before it
        last = None
    return [
        {"dest": d, "member": m, "verdict": v, "count": n, **({"flatpak": fp} if fp else {})}
        for (d, m, v, fp), n in sorted(counts.items(), key=lambda kv: (-kv[1], kv[0]))
    ]


def narrower_denials(denials: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """The denials Flatpak's proxy would not make (all of them when they
    were not classified): flatnix is narrower than Flatpak there."""
    return [d for d in denials if d.get("flatpak") != "refuses"]


# ----------------------------------------------------------------- pixels


def read_ppm(data: bytes) -> tuple[int, int, bytes]:
    """(width, height, RGB bytes) of a binary PPM (P6, maxval 255), as
    `grim -t ppm` writes it (tests/vm/pixels.py reads the same)."""
    fields: list[bytes] = []
    i = 0
    while len(fields) < 4:
        while data[i : i + 1].isspace():
            i += 1
        if data[i : i + 1] == b"#":
            while data[i : i + 1] not in (b"\n", b""):
                i += 1
            continue
        j = i
        while j < len(data) and not data[j : j + 1].isspace():
            j += 1
        fields.append(data[i:j])
        i = j
    if fields[0] != b"P6" or int(fields[3]) != 255:
        raise ValueError("not a P6 PPM with maxval 255")
    return int(fields[1]), int(fields[2]), data[i + 1 :]


BLANK_COLOURS = 95


def pixel_stats(data: bytes, step: int = 2) -> dict[str, Any]:
    """Distinct colours and the share of the most frequent one, over every
    `step`-th pixel of every `step`-th row. Blank: there are fewer than 8
    colours, or one covers more than 99 % and the rest has fewer shades than
    a line of text (BLANK_COLOURS): an empty document or a timer has more, a
    spinner has less."""
    width, height, px = read_ppm(data)
    counts: collections.Counter[bytes] = collections.Counter()
    for y in range(0, height, step):
        row = y * width * 3
        counts.update(px[row + x * 3 : row + x * 3 + 3] for x in range(0, width, step))
    total = sum(counts.values())
    if not total:
        return {"size": [width, height], "distinctColours": 0, "dominantShare": 1.0, "blank": True}
    colour, n = counts.most_common(1)[0]
    share = n / total
    return {
        "size": [width, height],
        "distinctColours": len(counts),
        "dominantShare": round(share, 4),
        "dominant": "#" + colour.hex(),
        "blank": len(counts) < (BLANK_COLOURS if share > 0.99 else 8),
    }


# ---------------------------------------------------------------- grants

_HOME_ALL = {"host", "home"}
_XDG = {
    "xdg-desktop": "Desktop",
    "xdg-documents": "Documents",
    "xdg-download": "Downloads",
    "xdg-music": "Music",
    "xdg-pictures": "Pictures",
    "xdg-public-share": "Public",
    "xdg-templates": "Templates",
    "xdg-videos": "Videos",
}


def grant_covers(rel: str, filesystems: list[str]) -> str | None:
    """The filesystem grant (Flatpak syntax) under which a path below the
    home directory (`rel`, e.g. ".ssh/id_canary") is visible, or None."""
    for fs in filesystems:
        if fs.startswith("!"):
            continue
        base = re.sub(r":(ro|rw|create)$", "", fs)
        if base in _HOME_ALL:
            return fs
        head, _, sub = base.partition("/")
        if head in _XDG:
            target = _XDG[head] + (f"/{sub}" if sub else "")
        elif base.startswith("~/"):
            target = base[2:]
        elif head == "home" and sub:
            target = sub
        else:
            continue
        target = target.rstrip("/")
        if rel == target or rel.startswith(target + "/"):
            return fs
    return None


# -------------------------------------------------------- profile vs Flathub

# The X11 policy (docs/wayland-only.md) turns an app's x11 socket into
# fallback-x11, which grants less: flatnix-permissions-diff, comparing sets,
# reports that as one socket added and one removed.
_X11_ADDED = "+ sockets=fallback-x11"
_X11_REMOVED = "- sockets=x11"


def flathub_diff(tool_json: list[dict[str, Any]]) -> dict[str, list[str]]:
    """The changes `flatnix-permissions-diff --json OLD NEW` lists between a
    manifest holding the app's Flathub entry (OLD) and one holding its
    profile (NEW), split by the direction the tool gives each change:
    {"wider", "narrower", "other"}. x11 replaced by fallback-x11 counts as
    narrower."""
    out: dict[str, list[str]] = {"wider": [], "narrower": [], "other": []}
    changes = [c for app in tool_json for c in app.get("changes") or []]
    texts = {c["change"] for c in changes}
    x11_policy = _X11_ADDED in texts and _X11_REMOVED in texts
    for c in changes:
        if x11_policy and c["change"] in (_X11_ADDED, _X11_REMOVED):
            if c["change"] == _X11_REMOVED:
                out["narrower"].append("- sockets=x11 (now sockets=fallback-x11)")
            continue
        key = {"widen": "wider", "narrow": "narrower"}.get(c.get("direction"), "other")
        out[key].append(c["change"])
    return out


def dialog_programs(doc: dict[str, Any]) -> frozenset[str]:
    """signatures.json's generic message-box programs, lower case."""
    return frozenset(p.lower() for p in doc.get("dialogPrograms") or [])


def dialog_program(view: dict[str, Any], programs: frozenset[str]) -> str | None:
    """The message-box program (zenity, yad, kdialog, ...) that drew this
    view, by its Wayland app_id, the app_id's last dotted part, or its X11
    class; None for any other view."""
    for name in (view.get("appId"), view.get("class")):
        if not name:
            continue
        low = name.lower()
        for cand in (low, low.rpartition(".")[2]):
            if cand in programs:
                return cand
    return None


def unpaired_windows(props: str) -> list[str]:
    """The X window IDs that `xprop -root _NET_CLIENT_LIST
    _NET_CLIENT_LIST_STACKING` lists in the second property but not in the
    first: windows the app mapped that wlroots never paired with their
    Wayland surface, so that sway has no view of them (tests/vm/README.md,
    `vm-electron`)."""
    ids: dict[str, list[str]] = {}
    for line in props.splitlines():
        name, sep, value = line.partition("(WINDOW): window id # ")
        if sep:
            ids[name.strip()] = [w.strip() for w in value.split(",") if w.strip()]
    paired = ids.get("_NET_CLIENT_LIST", [])
    return [w for w in ids.get("_NET_CLIENT_LIST_STACKING", []) if w not in paired]


def cgroup_in_launch(cgroup: str, unit: str) -> bool:
    """Whether a process with this /proc/<pid>/cgroup belongs to the launch
    in the user unit `unit`: the unit itself, or a scope flatnix-run moved
    a process of the app into (app-flatnix-<app>-<n>.scope, the Spawn
    portal's). A window of any other process (a keyring prompt, a portal
    dialog, another launch) is not the app's."""
    for line in cgroup.splitlines():
        leaf = line.rpartition("/")[2]
        if leaf == f"{unit}.service" or (
            leaf.startswith("app-flatnix-") and leaf.endswith(".scope")
        ):
            return True
    return False
