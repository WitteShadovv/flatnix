# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-background: launchers that give the `flatpak` shim no signal (no
# GIO_LAUNCHED_DESKTOP_FILE, no autostart unit), each splitting a desktop
# entry's Exec its own way, then running it through PATH:
#
#   quickshell <entry>   Quickshell's DesktopEntry::parseExecString
#                        (src/core/desktopentry.cpp), ported 1:1: a `"`
#                        also ends a '…' string, field codes outside quotes
#                        are dropped, inside quotes kept
#   keyfile <entry>      GLib's launch from a key file, as rofi's drun does
#                        (g_desktop_app_info_new_from_keyfile: no file name,
#                        so GLib sets no GIO_LAUNCHED_DESKTOP_FILE)
#   split <entry>        an autostart runner that splits Exec like a shell
#                        (dex and the like)
#
# Exits with the launched program's status.

import os
import shlex
import sys

from gi.repository import Gio, GLib


def qs_parse(s: str) -> list[str]:
    args, cur, string, esc, pct = [], "", False, 0, False
    for c in s:
        if esc == 0 and c == "\\":
            esc = 1
        elif string:
            if c == "\\":
                esc += 1
                if esc == 4:
                    cur += "\\"
                    esc = 0
            elif esc == 2:
                cur += c
                esc = 0
            elif esc != 0:
                cur += {"s": " ", "n": "\n", "t": "\t", "r": "\r", "\\": "\\"}.get(c, c)
                esc = 0
            elif c in "\"'":
                string = False
            else:
                cur += c
        elif esc != 0:
            cur += c
            esc = 0
        elif pct:
            if c == "%":
                cur += "%"
            pct = False
        elif c == "%":
            pct = True
        elif c in "\"'":
            string = True
        elif c == " ":
            if cur:
                args.append(cur)
                cur = ""
        else:
            cur += c
    if cur:
        args.append(cur)
    return args


def raw_exec(path: str) -> str:
    last = ""
    with open(path, encoding="utf-8") as f:
        for line in f.read().splitlines():
            if line.startswith("Exec="):
                last = line[5:]
    return last


def main(argv: list[str]) -> int:
    mode, path = argv[1], argv[2]
    for k in ("GIO_LAUNCHED_DESKTOP_FILE", "GIO_LAUNCHED_DESKTOP_FILE_PID"):
        os.environ.pop(k, None)
    if mode == "keyfile":
        kf = GLib.KeyFile()
        kf.load_from_file(path, GLib.KeyFileFlags.NONE)
        info = Gio.DesktopAppInfo.new_from_keyfile(kf)
        if info is None:
            raise SystemExit(f"GLib does not load {path}")
        pids = []
        info.launch_uris_as_manager(
            [],
            None,
            GLib.SpawnFlags.SEARCH_PATH | GLib.SpawnFlags.DO_NOT_REAP_CHILD,
            None,
            None,
            lambda _i, pid, _d: pids.append(pid),
            None,
        )
        status = 0
        for pid in pids:
            status = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
        return status
    if mode == "quickshell":
        args = qs_parse(raw_exec(path))
    elif mode == "split":
        kf = GLib.KeyFile()
        kf.load_from_file(path, GLib.KeyFileFlags.NONE)
        args = shlex.split(kf.get_string("Desktop Entry", "Exec"))
    else:
        raise SystemExit(f"unknown mode {mode}")
    print(f"nosignal {mode}: {args}", file=sys.stderr, flush=True)
    os.execvp(args[0], args)
    return 127


if __name__ == "__main__":
    sys.exit(main(sys.argv))
