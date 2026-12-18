# SPDX-License-Identifier: GPL-3.0-or-later
"""Packing the tested apps into CI shards: longest first by the previous
run's time per app, a cap on the unpacked closure per shard (runner disk),
and apps of one Flathub runtime family kept together where the balance
allows (a shard then downloads GTK or Qt once)."""

from typing import Any

from .common import DEFAULT_ESTIMATE_S

GIB = 1 << 30


def pack(
    apps: list[dict[str, Any]],
    n: int,
    cap_bytes: int = 14 * GIB,
    slack: float = 1.15,
) -> list[list[str]]:
    """apps: {"appId", "estimateS", "unpackedBytes", "runtime"}. Returns n
    lists of app IDs (some may be empty). Greedy: each app, longest first,
    goes to the least loaded shard that has room; a shard that already has
    its runtime family wins if it is at most one app's time, or `slack`,
    above the least loaded one."""
    n = max(1, n)
    load = [0.0] * n
    size = [0] * n
    families: list[set[str]] = [set() for _ in range(n)]
    out: list[list[str]] = [[] for _ in range(n)]
    order = sorted(apps, key=lambda a: (-(a.get("estimateS") or DEFAULT_ESTIMATE_S), a["appId"]))
    for a in order:
        t = float(a.get("estimateS") or DEFAULT_ESTIMATE_S)
        b = int(a.get("unpackedBytes") or 0)
        fam = a.get("runtime") or "unknown"
        fits = [i for i in range(n) if size[i] + b <= cap_bytes or not out[i]]
        if not fits:
            fits = list(range(n))  # over the cap everywhere: the least full
            fits.sort(key=lambda i: size[i])
            fits = fits[:1]
        least = min(fits, key=lambda i: (load[i], i))
        room = max(t, load[least] * (slack - 1))
        same = [i for i in fits if fam in families[i] and load[i] - load[least] <= room]
        i = min(same, key=lambda i: (load[i], i)) if same else least
        out[i].append(a["appId"])
        load[i] += t
        size[i] += b
        families[i].add(fam)
    return out
