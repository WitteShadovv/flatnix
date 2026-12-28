# SPDX-License-Identifier: GPL-3.0-or-later
"""The guest's disk during a matrix run (docs/app-matrix.md 6, teardown).

Large apps write hundreds of MiB of caches and core dumps. Between apps the
driver resets alice's home to what the session had when it started, and
every boot starts from a new, empty disk image. A disk that fills anyway is
one infrastructure cause (ERROR `guest-disk-full`), retried in a fresh boot,
not an error of every later app.
"""

import shlex

from .result import DISK_FULL_ERROR

# less free space than this after an app: the disk counts as full
MIN_FREE_MIB = 256
# what a failed write says
ENOSPC = ("No space left on device", "ENOSPC")
# how deep the reset looks under the home directory: ~/.var/app/<id>,
# ~/.cache/<x>, ~/.config/<x>, ~/.local/share/<x>
DEPTH = 3


def df_command(paths: list[str]) -> str:
    """Free space, in MiB, of the filesystems that hold `paths`."""
    return "df -P -m " + " ".join(shlex.quote(p) for p in paths)


def parse_df(out: str) -> dict[str, int]:
    """`df -P -m` output -> mount point: available MiB."""
    free: dict[str, int] = {}
    for line in out.splitlines()[1:]:
        f = line.split()
        if len(f) >= 6 and f[3].isdigit():
            free[" ".join(f[5:])] = int(f[3])
    return free


def short_of_space(free: dict[str, int], min_free: int = MIN_FREE_MIB) -> list[str]:
    """The filesystems with less than `min_free` MiB left."""
    return [f"{m} ({n} MiB free)" for m, n in sorted(free.items()) if n < min_free]


def mentions_enospc(text: str) -> bool:
    return any(m in text for m in ENOSPC)


def harness_error(e: BaseException) -> str:
    """The ERROR reason for an exception in the driver: a write that failed
    on a full disk is the disk's fault, whatever step it was."""
    text = f"{e.__class__.__name__}: {e}"
    if mentions_enospc(text):
        return f"{DISK_FULL_ERROR}: a harness step failed: {text}"[:500]
    return f"harness: {text}"[:500]


def home_dirs_cmd(home: str) -> str:
    """Create the XDG directories every desktop user has. A program may
    create a file or one directory in them, and fail in a home that has only
    just been made, with flatnix and without."""
    return "mkdir -p " + " ".join(
        shlex.quote(f"{home}/{d}") for d in (".cache", ".config", ".local/share", ".local/state")
    )


def home_snapshot_cmd(home: str, listing: str) -> str:
    """Record the paths under `home`, `DEPTH` levels down."""
    h, lst = shlex.quote(home), shlex.quote(listing)
    return f"find {h} -mindepth 1 -maxdepth {DEPTH} -print0 | LC_ALL=C sort -z > {lst}"


def home_reset_cmd(home: str, listing: str) -> str:
    """Delete every path under `home`, `DEPTH` levels down, that the
    snapshot does not list (whatever an app or a control run left)."""
    h, lst = shlex.quote(home), shlex.quote(listing)
    return (
        f"find {h} -mindepth 1 -maxdepth {DEPTH} -print0 | LC_ALL=C sort -z "
        f"| LC_ALL=C comm -z -13 {lst} - "
        "| xargs -0 -r rm -rf --one-file-system --"
    )
