# SPDX-License-Identifier: GPL-3.0-or-later
#
# What the small scripts of a package start, for the report: another tool's
# bubblewrap sandbox or the desktop's URL opener. No grant depends on it.

import os
import re

from .store import STORE, is_executable_file, store_name
from .untrusted import read_file, realpath, shown

# Another tool's bubblewrap sandbox (security-tradeoffs.md 7.3): the program
# a desktop entry starts is bwrap itself, or a script that names a store
# path's bin/bwrap, directly or in a small text file it names (the JSON or
# argument file of a launcher such as nixpak's). Inside flatnix's sandbox
# bwrap cannot create its namespaces, so wrapping such an app only gives an
# app that fails to start. Compiled programs are never read: glycin and
# others embed bwrap's path for their own helper sandboxes, and those apps
# must stay sandboxed. FHS packages (buildFHSEnv) are not concerned: FHS mode
# replaces their bubblewrap script.
BWRAP_SCRIPT_MAX = 64 * 1024


def _short(p):
    """<store>/<hash>-name/rest -> name/rest."""
    rest = p[len(STORE) + 1 :] if p.startswith(STORE + "/") else p
    head, _, tail = rest.partition("/")
    return shown(store_name(head) + ("/" + tail if tail else ""))


def _bwrap_paths(text):
    pat = re.compile(re.escape(STORE) + r"/[^/\s'\"`;:=]+/bin/bwrap(?![\w.+-])")
    return sorted({p for p in pat.findall(text) if is_executable_file(p)})


def _small_text(path):
    """The text of a regular file of at most BWRAP_SCRIPT_MAX bytes without
    NUL bytes (no compiled program), else None."""
    try:
        data = read_file(path, BWRAP_SCRIPT_MAX)
    except OSError:
        return None
    if b"\0" in data:
        return None
    return data.decode("utf-8", "replace")


def bwrap_launcher(path):
    """Why the program at `path` starts another tool's bubblewrap sandbox
    (a string), or None."""
    real = realpath(path)
    if _bwrap_paths(real) == [real]:
        return "runs " + _short(real)
    text = _small_text(real)
    if text is None or not text.startswith("#!"):
        return None
    hit = _bwrap_paths(text)
    if hit:
        return f"{_short(real)} is a script that runs {_short(hit[0])}"
    refs = re.findall(re.escape(STORE) + r"/[^\s'\"`;:=]+", text)
    for ref in sorted(set(refs)):
        sub = None if realpath(ref) == real else _small_text(ref)
        hit = _bwrap_paths(sub) if sub else []
        if hit:
            return (
                f"{_short(real)} is a script that names {_short(ref)}, which names {_short(hit[0])}"
            )
    return None


# A program that only hands a link or a file to the desktop's URL opener,
# such as NixOS's `nixos-help` (a script that opens the manual in a
# browser): a shell script that names `xdg-open` (xdg-utils; inside the
# sandbox flatpak-xdg-utils' one, which asks the OpenURI portal) or the
# `$BROWSER` convention. Generic signals only, never a package name.
URL_OPENER_RE = re.compile(r"(?<![\w./-])xdg-open(?![\w.-])|\$\{?BROWSER\b")
SHELLS = frozenset(("sh", "bash", "dash", "zsh", "ksh", "mksh"))


def _shell_script(text):
    """Whether `text` starts with a shebang line that runs a shell, by
    path or through `env`."""
    if not text.startswith("#!"):
        return False
    words = text[2:].split("\n", 1)[0].split()
    if words and os.path.basename(words[0]) == "env":
        words = [w for w in words[1:] if not w.startswith("-")]
    return bool(words) and os.path.basename(words[0]) in SHELLS


def url_opener(programs, own_roots, name=_short):
    """docs/troubleshooting.md, "What the report looks like": evidence
    ([str], one per program) that every program in `programs` is a small
    shell script that hands its target to a URL opener (URL_OPENER_RE) and
    runs no other program of its own package (a path under one of
    `own_roots`: a wrapper that starts the real app), else None. A
    compiled program, any other script or a file that cannot be read
    means an app of its own: None. The report then says NOTE, not CHECK,
    for the strict profile of such a package: nothing of its own runs in
    the sandbox, and the opener reaches the host's apps through the
    OpenURI portal, which the strict profile allows."""
    out = []
    for p in programs:
        real = realpath(p)
        text = _small_text(real)
        if text is None or not _shell_script(text):
            return None
        found = list(
            dict.fromkeys(m.group(0).replace("{", "") for m in URL_OPENER_RE.finditer(text))
        )
        if not found:
            return None
        if any(r + "/" in text for r in own_roots):
            return None
        out.append(
            "{} is a shell script that hands its target to a URL opener ({})".format(
                name(p), ", ".join(found)
            )
        )
    return out or None
