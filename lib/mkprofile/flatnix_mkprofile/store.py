# SPDX-License-Identifier: GPL-3.0-or-later
#
# Store paths: their names, the ones a text names, and where a link below one
# ends. Also BuildError and log, which every part of the builder needs.

import os
import re
import stat
import sys

from .untrusted import printable, realpath

STORE = "/nix/store"
# The owner of the files of the package itself, in place of a store path
SELF = "SELF"
STORE_PATH_RE = re.compile(r"^/nix/store/[0-9a-df-np-sv-z]{32}-[A-Za-z0-9+._?=-]+\Z")
STORE_REF_RE = re.compile(r"/nix/store/[0-9a-df-np-sv-z]{32}-[A-Za-z0-9+._?=-]+")
STORE_NAME_RE = re.compile(r"[A-Za-z0-9+._?=-]+\Z")
# _walk_tree: entries it visits at most before the build fails (fail closed:
# links to sibling directories can make the paths below a tree exponential)
WALK_MAX = 2_000_000
# The largest file that is searched for store paths and commands
SWEEP_MAX = 256 * 1024


class BuildError(Exception):
    pass


def log(msg):
    sys.stderr.write(printable(f"flatnix-mkprofile: {msg}") + "\n")


def store_root(path):
    if not path.startswith(STORE + "/"):
        return None
    name = path[len(STORE) + 1 :].split("/", 1)[0]
    return STORE + "/" + name if STORE_NAME_RE.match(name) else None


def store_name(root):
    base = os.path.basename(root)
    return base.split("-", 1)[1] if "-" in base else base


def parse_drv_name(name):
    """builtins.parseDrvName."""
    for i, c in enumerate(name):
        if c == "-" and i + 1 < len(name) and not name[i + 1].isalpha():
            return name[:i], name[i + 1 :]
    return name, ""


def store_refs(text):
    return set(STORE_REF_RE.findall(text))


def mentions(text, roots):
    for p in STORE_REF_RE.findall(text):
        if p in roots:
            return True
    return False


def _walk_tree(top, stop=frozenset()):
    """Every path below directory `top`, at any depth, through links to
    directories too, but not into a directory whose path is in `stop` (the
    caller may add the path it was just given). A directory that is
    really one of the directories above it (a link back up) is not entered
    again: what is below it is visited from there. BuildError past
    WALK_MAX entries."""
    if not os.path.isdir(top):
        return
    stack = [(top, (realpath(top),))]
    n = 0
    while stack:
        d, above = stack.pop()
        try:
            names = sorted(os.listdir(d), reverse=True)
        except OSError:
            continue
        for fn in names:
            p = os.path.join(d, fn)
            n += 1
            if n > WALK_MAX:
                raise BuildError(f"more than {WALK_MAX} entries below {top}")
            yield p
            if p not in stop and os.path.isdir(p):
                rp = realpath(os.path.join(above[-1], fn))  # `p` may be a long way
                if rp not in above:
                    stack.append((p, above + (rp,)))


class _LinkLoop(Exception):
    pass


def _off_store(path):
    """True if `path` is neither in a store path nor the store directory or
    one of its parents (which the app cannot change)."""
    return store_root(path) is None and not (
        path == STORE or STORE.startswith(path.rstrip("/") + "/")
    )


def _follow(cur, rel, hops):
    """Resolve `rel` from the real directory `cur` the way the kernel does:
    one component at a time, a link followed before the ".." after it is
    applied (text normalisation would turn s/.. into the directory holding
    s, wherever s points). Returns (real path, True if some component on
    the way, a link's target included, is off the store). Components that
    do not exist are kept as they are."""
    off = False
    if rel.startswith("/"):
        cur = "/"
    for comp in rel.split("/"):
        if comp in ("", "."):
            continue
        if comp == "..":
            cur = os.path.dirname(cur)
            continue
        nxt = os.path.join(cur, comp)
        off = off or _off_store(nxt)
        if os.path.islink(nxt):
            hops[0] += 1
            if hops[0] > 40:
                raise _LinkLoop(nxt)
            nxt, o = _follow(cur, os.readlink(nxt), hops)
            off = off or o
        cur = nxt
    return cur, off


def _link_end(p, dirs):
    """(real path, True if it leaves the store) of link `p`, or None if `p`
    is no link. A link leaves the store on any hop: every path its target
    passes through counts, the links followed on the way and their targets
    included, so a link through /run/... counts even where that leads back
    into the store at build time. A loop counts as leaving. `dirs`: the
    directories resolved so far. A package can have many links into one."""
    if not os.path.islink(p):
        return None
    d = os.path.dirname(p)
    to, last = os.path.split(os.readlink(p))
    try:
        if (d, to) not in dirs:
            # from the directory holding p as it really is (links there are
            # checked where they are)
            dirs[d, to] = _follow(realpath(d), to, [1])
        cur, off = dirs[d, to]
        real, last_off = _follow(cur, last, [1])
    except (_LinkLoop, OSError):
        return p, True
    return real, off or last_off or _off_store(real)


def _walk_inside(top, dirs):
    """(path, _link_end) of every path below directory `top`, as _walk_tree.
    Nothing outside the store is visited: at build time a whole system can be
    there, and plan_outside_links removes the link."""
    end = os.path.isdir(top) and (_link_end(top, dirs) or (realpath(top), False))
    if not end or end[1] or _off_store(end[0]):
        return
    leaving = set()
    for p in _walk_tree(top, leaving):
        end = _link_end(p, dirs)
        if end and end[1]:
            leaving.add(p)
        yield p, end


def is_executable_file(path):
    try:
        st = os.stat(path)
    except (OSError, ValueError):
        return False
    return stat.S_ISREG(st.st_mode) and bool(st.st_mode & 0o111)
