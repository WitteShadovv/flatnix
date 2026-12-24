# SPDX-License-Identifier: GPL-3.0-or-later
#
# The fake bwrap of the `proxy-flatpak-oracle` check (tests/proxy_oracle.py):
# flatpak runs it, through FLATPAK_BWRAP, once for the D-Bus proxy and once
# for the app. It runs nothing. The directory to write to is in the file
# `target` next to this script (flatpak does not pass its environment on to
# the app's bwrap).
#
#   proxy  argv ends with FLATPAK_DBUSPROXY and --args=FD, whose
#          NUL-separated arguments are --fd=SYNC and the proxy's own: saves
#          those to proxy.json and writes the sync byte that xdg-dbus-proxy
#          writes once it listens. (The app's argv names FLATPAK_DBUSPROXY
#          too, in the environment flatpak passes on.)
#   app    saves {sandbox path: host path} of every --ro-bind and --bind to
#          app.json.

import json
import os
import sys

PROXY = "/flatnix-oracle/xdg-dbus-proxy"


def read_fd(fd):
    data = b""
    while chunk := os.read(fd, 65536):
        data += chunk
    return [a for a in data.decode().split("\0") if a != ""]


def expand(argv):
    """bwrap's `--args FD` replaced by the arguments it holds."""
    out, i = [], 0
    while i < len(argv):
        if argv[i] == "--args" and i + 1 < len(argv):
            out += expand(read_fd(int(argv[i + 1])))
            i += 2
            continue
        out.append(argv[i])
        i += 1
    return out


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(here, "target"), encoding="utf-8") as f:
        target = f.read().strip()
    os.makedirs(target, exist_ok=True)
    argv = expand(sys.argv[1:])
    if len(argv) >= 2 and argv[-2] == PROXY and argv[-1].startswith("--args="):
        args = read_fd(int(argv[-1].removeprefix("--args=")))
        if not args or not args[0].startswith("--fd="):
            sys.exit(f"fakebwrap: unexpected proxy arguments {args}")
        with open(os.path.join(target, "proxy.json"), "w", encoding="utf-8") as f:
            json.dump(args[1:], f)
        os.write(int(args[0].removeprefix("--fd=")), b"x")
        return 0
    binds = {}
    i = 0
    while i < len(argv):
        if argv[i] in ("--ro-bind", "--bind") and i + 2 < len(argv):
            binds[argv[i + 2]] = argv[i + 1]
            i += 3
            continue
        i += 1
    with open(os.path.join(target, "app.json"), "w", encoding="utf-8") as f:
        json.dump(binds, f)
    return 0


if __name__ == "__main__":
    sys.exit(main())
