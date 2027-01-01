# SPDX-License-Identifier: GPL-3.0-or-later
#
# FHS mode (architecture.md 5.10, 6.14): which program each launcher of a
# buildFHSEnv package runs. `flatnix-mkprofile fhs-launchers` (a small
# derivation of its own, wrapPackage.nix `mkFhsLaunchers`) writes one init
# script per launcher; the wrapper (wrap.py) reads launchers.json.
#
# A launcher is a bin/ or sbin/ entry of the package that is its bubblewrap
# script: a small text file naming the FHS root and bwrap. Several launchers
# can share one root but start different programs (their runScripts). The
# program is not looked up by name: nixpkgs' bubblewrap script mounts the
# launcher's own init script at /init (`--symlink <store path> /init`, the
# one fixed point of build-fhsenv-bubblewrap's structure), which sources the
# root's /etc/profile and execs the runScript. flatnix runs that script's
# commands after sourcing its own init (ldconfig), dropping the host's setuid
# wrapper directory, which the root's /etc/profile puts first in PATH and
# which never exists in the sandbox (I5), right after /etc/profile. A
# launcher whose script has no such entry, or several, cannot be told apart
# from the others, and an /init flatnix cannot run that way (not a bash or
# sh script, or not exactly one plain `source /etc/profile` line) is not
# understood: it is listed in `errors` and the wrapper build fails
# (fhsmode.py find_fhs_launchers).

import json
import os
import re
import shlex

from .store import SWEEP_MAX, store_root
from .untrusted import realpath

# `--symlink <store path> /init` in the bubblewrap command (bash words,
# optionally quoted)
INIT_RE = re.compile(r"""--symlink\s+['"]?(/[^\s'"]+)['"]?\s+['"]?/init['"]?(?=[\s\\]|$)""")
# a line of the launcher's /init that sources the root's profile
PROFILE_RE = re.compile(r"^\s*(source|\.)\s+/etc/profile\s*\Z")
# interpreters of an /init whose lines can run in the generated bash script
SHELLS = ("bash", "sh")
NO_WRAPPERS = "PATH=${PATH#/run/wrappers/bin:}"
# The directories the root's /etc/profile puts on PATH (after the host's
# setuid wrapper directory, which is not in the sandbox), in order: where a
# bare program name of a launcher's /init is found.
FHS_PATH = ("/usr/bin", "/usr/sbin")
# a NAME=value word in front of a command
ASSIGN_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*=")
# symbolic links followed per path (Linux's limit)
MAX_LINKS = 40


def _is_launcher(real, rootfs):
    try:
        if os.path.getsize(real) > SWEEP_MAX:
            return False
        with open(real, "rb") as f:
            data = f.read()
    except OSError:
        return False
    return b"\0" not in data and rootfs.encode() in data and b"bwrap" in data


def find_launchers(outputs, rootfs):
    """{real path of a bubblewrap script: [bin/<name>, ...]} over the bin/
    and sbin/ entries of `outputs` that are not files of the outputs
    themselves."""
    own = {store_root(o) for o in outputs}
    found = {}
    for o in outputs:
        for bd in ("bin", "sbin"):
            d = os.path.join(o, bd)
            try:
                names = sorted(os.listdir(d))
            except OSError:
                continue
            for fn in names:
                real = realpath(os.path.join(d, fn))
                root = store_root(real)
                if root is None or root in own or not _is_launcher(real, rootfs):
                    continue
                found.setdefault(real, []).append(f"{bd}/{fn}")
    return found


def package_init(real):
    """(init script path, None) or (None, reason): the store path the
    bubblewrap script `real` mounts at /init."""
    with open(real, encoding="utf-8", errors="replace") as f:
        inits = sorted(set(INIT_RE.findall(f.read())))
    if not inits:
        return None, "its bubblewrap command mounts no `--symlink <store path> /init`"
    if len(inits) > 1:
        return None, "its bubblewrap command mounts several /init scripts: " + ", ".join(inits)
    init = inits[0]
    if store_root(init) is None or not os.path.isfile(init):
        return None, f"its /init {init} is not a file in the store"
    why = read_init(init)[1]
    return (None, why) if why else (init, None)


def read_init(path):
    """(lines without the #! line, None) or (None, reason): an /init whose
    commands launcher_script can copy: a bash or sh script, with exactly
    one line naming /etc/profile, a plain `source /etc/profile`."""
    try:
        if os.path.getsize(path) > SWEEP_MAX:
            return None, f"its /init {path} is too large for a launcher script"
        with open(path, "rb") as f:
            data = f.read()
    except OSError as e:
        return None, f"its /init {path} cannot be read: {e.strerror}"
    try:
        lines = data.decode("utf-8").splitlines()
    except UnicodeDecodeError:
        lines = None
    if lines is None or b"\0" in data:
        return None, f"its /init {path} is not a text file"
    words = lines[0][2:].split() if lines and lines[0].startswith("#!") else []
    if words[:1] and os.path.basename(words[0]) == "env":
        words = words[1:]
    if not words or os.path.basename(words[0]) not in SHELLS:
        return None, f"its /init {path} is not a bash or sh script (#! line)"
    lines = lines[1:]
    profile = [ln for ln in lines if "/etc/profile" in ln]
    if len(profile) != 1 or not PROFILE_RE.match(profile[0]):
        return (
            None,
            f"its /init {path} does not source /etc/profile exactly once"
            " with a plain `source /etc/profile` line",
        )
    return lines, None


def resolve_in_root(rootfs, path):
    """The real store path of the file that `path` (absolute, as seen inside
    the FHS root) names, or None. Symlinks are followed as inside the
    sandbox: an absolute target outside the store (`bin -> /usr/bin`)
    starts again at `rootfs`, `..` never leaves it, and a target in the
    store is the store path itself (the root links its programs to their
    packages). None for a file that is not in the store, not a regular
    file, or more than MAX_LINKS links away."""
    root = realpath(rootfs)
    if store_root(root) is None:
        return None
    if store_root(path) is not None:
        # the store is the same path inside the sandbox
        return _store_file(path)
    todo = [c for c in path.split("/") if c]
    cur, hops = root, 0
    while todo:
        c = todo.pop(0)
        if c == ".":
            continue
        if c == "..":
            if cur != root:
                cur = os.path.dirname(cur)
            continue
        nxt = os.path.join(cur, c)
        if not os.path.islink(nxt):
            cur = nxt
            continue
        hops += 1
        if hops > MAX_LINKS:
            return None
        try:
            target = os.readlink(nxt)
        except OSError:
            return None
        if target.startswith("/") and store_root(target) is not None:
            # a store path: the same file inside the sandbox and here
            cur = realpath(os.path.join(target, *todo))
            todo = []
        elif target.startswith("/"):
            cur = root
            todo = [t for t in target.split("/") if t] + todo
        else:
            todo = [t for t in target.split("/") if t] + todo
    return _store_file(cur)


def _store_file(path):
    """The real path of `path` when it is a regular file in the store."""
    real = realpath(path)
    if store_root(real) is None or not os.path.isfile(real):
        return None
    return real


def init_programs(package_init, rootfs):
    """The store programs a launcher's own /init runs: the program word of
    each of its `exec` lines (buildFHSEnv writes `exec <runScript> "$@"`),
    after optional NAME=value words, resolved inside the FHS root
    (resolve_in_root): an absolute path as it is, a bare name on the PATH
    of the root's /etc/profile (FHS_PATH). A store path is that path. Words
    with shell expansions, relative paths and names the root does not have
    are skipped: the build-time detections then see the launcher as before.
    In order, without duplicates."""
    lines, why = read_init(package_init)
    if why:
        return []
    out = []
    for ln in lines:
        try:
            words = shlex.split(ln, comments=True)
        except ValueError:
            continue
        if words[:1] != ["exec"]:
            continue
        words = words[1:]
        while words and ASSIGN_RE.match(words[0]):
            words = words[1:]
        if not words or any(ch in words[0] for ch in "$`"):
            continue
        prog = words[0]
        if prog.startswith("/"):
            cands = [prog]
        elif "/" in prog:
            continue
        else:
            cands = [f"{d}/{prog}" for d in FHS_PATH]
        for c in cands:
            real = resolve_in_root(rootfs, c)
            if real is not None:
                if real not in out:
                    out.append(real)
                break
    return out


def plan_launchers(outputs, rootfs, given_init=None):
    """launchers.json content without the generated script paths:
    {"launchers": [{path, entries, packageInit}], "errors": [{path, entries, reason}]}.
    `given_init` (passthru.flatnixFhs): the package declared one runScript;
    it applies only while there is one bubblewrap script."""
    found = find_launchers(outputs, rootfs)
    res = {"launchers": [], "errors": []}
    for real in sorted(found):
        entries = found[real]
        if given_init is not None:
            if len(found) > 1:
                init, why = (
                    None,
                    (
                        f"passthru.flatnixFhs gives one runScript for {len(found)}"
                        " distinct bubblewrap scripts"
                    ),
                )
            else:
                why = read_init(given_init)[1]
                init = None if why else given_init
        else:
            init, why = package_init(real)
        if init is None:
            res["errors"].append({"path": real, "entries": entries, "reason": why})
        else:
            res["launchers"].append({"path": real, "entries": entries, "packageInit": init})
    return res


def launcher_script(shell, init, package_init, entries):
    """`<shell>`; source flatnix's init; the commands of the launcher's own
    /init, with the setuid wrapper directory dropped from PATH after each
    `source /etc/profile`."""
    lines, why = read_init(package_init)
    if why:
        # plan_launchers checked it
        raise ValueError(why)
    body = []
    for ln in lines:
        body.append(ln)
        if PROFILE_RE.match(ln):
            body.append(NO_WRAPPERS)
    return (
        f"#!{shell}\n"
        # entry names are file names: JSON-escaped, one comment line
        f"# flatnix FHS mode (architecture.md 6.14): {json.dumps(entries)}\n"
        f"# /init: {package_init}\n"
        f"source {shlex.quote(init)}\n" + "\n".join(body) + "\n"
    )


def write_launchers(out, outputs, rootfs, init, shell, given_init=None):
    """$out/launchers.json and one script per launcher, at $out/<its first
    entry> (bin/<name>): launcher_script(). `init` is flatnix's FHS init
    (ldconfig), sourced first."""
    res = plan_launchers(outputs, rootfs, given_init)
    for i, ln in enumerate(res["launchers"]):
        p = os.path.join(out, ln["entries"][0])
        if os.path.lexists(p):
            # the same entry name in two outputs
            p += f"-{i}"
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w", encoding="utf-8") as f:
            f.write(launcher_script(shell, init, ln["packageInit"], ln["entries"]))
        os.chmod(p, 0o555)
        ln["init"] = p
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "launchers.json"), "w", encoding="utf-8") as f:
        json.dump(res, f, indent=1, sort_keys=True)
        f.write("\n")
    return res
