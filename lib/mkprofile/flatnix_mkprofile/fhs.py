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
# from the others: it is listed in `errors` and the wrapper build fails
# (wrap.py find_fhs_launchers).

import json
import os
import re
import shlex

from .wrap import SWEEP_MAX, store_root

# `--symlink <store path> /init` in the bubblewrap command (bash words,
# optionally quoted)
INIT_RE = re.compile(r"""--symlink\s+['"]?(/[^\s'"]+)['"]?\s+['"]?/init['"]?(?=[\s\\]|$)""")
# a line of the launcher's /init that sources the root's profile
PROFILE_RE = re.compile(r"^\s*(source|\.)\s+/etc/profile\s*$")
NO_WRAPPERS = "PATH=${PATH#/run/wrappers/bin:}"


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
                real = os.path.realpath(os.path.join(d, fn))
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
    return init, None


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
                init, why = given_init, None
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
    with open(package_init, encoding="utf-8") as f:
        lines = f.read().splitlines()
    if lines[:1] and lines[0].startswith("#!"):
        lines = lines[1:]
    body = []
    for ln in lines:
        body.append(ln)
        if PROFILE_RE.match(ln):
            body.append(NO_WRAPPERS)
    return (
        f"#!{shell}\n"
        f"# flatnix FHS mode (architecture.md 6.14): {' '.join(entries)}\n"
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
