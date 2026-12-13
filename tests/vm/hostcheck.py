# SPDX-License-Identifier: LGPL-2.1-or-later
"""Host-side helpers for the flatnix VM tests (run as root on the VM).

hostcheck.py locked PATH          print "locked" if a POSIX (fcntl) lock is
                                  held on PATH by another process, else "unlocked"
hostcheck.py icon-roots DIR...    print the distinct store roots that the
                                  symlinks under DIR (depth <= 4) resolve to
                                  plus realpath(DIR)'s root (the caller drops farm roots)
hostcheck.py store-roots PATH...  print the store root of realpath(PATH) for each existing PATH
hostcheck.py chain-roots PATH...  print the store roots of every hop of PATH's symlink chain
"""

import fcntl
import os
import sys


def store_root(p):
    rp = os.path.realpath(p)
    parts = rp.split("/")
    if len(parts) >= 4 and parts[1] == "nix" and parts[2] == "store":
        return "/".join(parts[:4])
    return None


def chain_roots(path):
    """Store roots of every path the symlink chain of `path` passes through
    (e.g. /etc/fonts -> /etc/static/fonts -> ...-fontconfig-etc/etc/fonts ->
    ...-fontconfig-conf/etc/fonts gives both store roots)."""
    roots = set()
    todo = [path]
    seen = 0
    while todo and seen < 64:
        p = os.path.normpath(todo.pop())
        seen += 1
        parts = p.split("/")
        for i in range(2, len(parts) + 1):
            prefix = "/".join(parts[:i])
            parts_ = prefix.split("/")
            if len(parts_) >= 4 and parts_[1] == "nix" and parts_[2] == "store":
                roots.add("/".join(parts_[:4]))
            if os.path.islink(prefix):
                t = os.readlink(prefix)
                t = t if t.startswith("/") else os.path.join(os.path.dirname(prefix), t)
                todo.append("/".join([t] + parts[i:]))
                break
    return roots


def locked(path):
    fd = os.open(path, os.O_RDWR)
    try:
        fcntl.lockf(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        return "locked"
    fcntl.lockf(fd, fcntl.LOCK_UN)
    os.close(fd)
    return "unlocked"


def icon_roots(dirs):
    roots = set()
    for d in dirs:
        if not os.path.exists(d):
            continue
        # Only the symlink targets: the farm's own root (system-path,
        # user-environment) lists every installed package (architecture.md 6.4).
        # A farm whose icons dir comes from a single package is itself a
        # symlink (buildEnv collapses it): its realpath root is a target too.
        # The caller removes the farm roots (forbidden_store_roots) anyway.
        r = store_root(d)
        if r:
            roots.add(r)
        base = d.rstrip("/").count("/")
        # followlinks: a farm entry may link to a directory of a wrapper
        # package whose files link on into the original package (§6.4 binds
        # the roots of the whole chain of targets)
        for cur, subdirs, files in os.walk(d, followlinks=True):
            if cur.rstrip("/").count("/") - base >= 4:
                subdirs[:] = []
            for n in subdirs + files:
                p = os.path.join(cur, n)
                if os.path.islink(p):
                    roots |= chain_roots(p)
    return sorted(roots)


def main():
    cmd, args = sys.argv[1], sys.argv[2:]
    if cmd == "locked":
        print(locked(args[0]))
    elif cmd == "icon-roots":
        print("\n".join(icon_roots(args)))
    elif cmd == "chain-roots":
        out = set()
        for a in args:
            if os.path.lexists(a):
                out |= chain_roots(a)
        print("\n".join(sorted(out)))
    elif cmd == "store-roots":
        print("\n".join(sorted({r for r in map(store_root, filter(os.path.exists, args)) if r})))
    else:
        sys.exit("unknown command " + cmd)


if __name__ == "__main__":
    main()
