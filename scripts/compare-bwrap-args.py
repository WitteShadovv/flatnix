#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Compare what two builds of flatnix-run would launch, for refactors that
# must not change it (docs/security-core.md 6).
#
#   scripts/compare-bwrap-args.py OLD NEW     OLD and NEW: flatnix-run binaries
#   scripts/compare-bwrap-args.py --list      the cases, one per line
#
# $FLATNIX_TEST_SECCOMP_FILTERS names the seccomp filters directory in the
# store, as for the launcher's tests (a dry run opens the profile's filter;
# `just compare-bwrap-args` sets it).
#
# Each case writes a profile, derived from the examples in docs/examples
# with the store paths of this machine, into a throwaway HOME and
# XDG_RUNTIME_DIR, and runs both binaries with the same arguments: a dry
# run (`--print-bwrap-args=json --with-proxy`, which prints the bwrap and
# proxy argv, the environment, the Landlock plan and the network helper),
# `--show-permissions`, `--file-access`, or a launch that is refused. The
# exit status, stdout and stderr of the two must be the same byte for
# byte. The throwaway directory is made anew, at the same path, before
# every run, so that one run cannot leave state for the next.
#
# Exit status: 0 when every case matched, 1 when one differed, 2 when the
# comparison could not run (no filters, no store path, or a case that did
# under NEW not what it is there for: one that should start was refused, one
# that should be refused started, or the output lacks what the case names.
# Its profile no longer fits the launcher, or this machine cannot show it,
# and comparing two refusals would prove little).
#
# What the host contributes (fonts, GPU driver paths, /etc files, TCP X
# listeners) is the same for both runs, so it cannot make them differ. Each
# case runs twice under NEW; one whose two runs differ is reported as not
# deterministic instead of compared.

import copy
import ctypes
import difflib
import json
import os
import re
import shutil
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

HERE = Path(__file__).resolve().parent
EXAMPLES = HERE.parent / "docs" / "examples"
GUI = "org.gnome.TextEditor.profile.json"
SWAYIMG = "org.flatnix.swayimg.profile.json"
CLI = "org.flatnix.cli.my-agent.profile.json"
FILTERS_VAR = "FLATNIX_TEST_SECCOMP_FILTERS"
# the time since start that FLATNIX_DEBUG lines carry
DEBUG_TIME = re.compile(rb"debug: \[ *[0-9.]+ms\]")


def store_root(p):
    """The store path `/nix/store/<hash>-<name>` that `p` is in, or None."""
    rest = p[len("/nix/store/") :] if p.startswith("/nix/store/") else None
    if rest is None:
        return None
    first = rest.split("/")[0]
    if len(first) > 33 and first[32] == "-":
        return "/nix/store/" + first
    return None


def exe_in(root):
    """An executable regular file in `<root>/bin`, preferring `sh`."""
    d = Path(root) / "bin"
    try:
        names = sorted(os.listdir(d), key=lambda n: (n != "sh", n))
    except OSError:
        return None
    for n in names:
        p = d / n
        if p.is_file() and os.access(p, os.X_OK):
            return str(p)
    return None


def landlock_abi():
    """The kernel's Landlock ABI version, or 0 without Landlock (the
    launcher's run/landlock.rs asks the same way)."""
    try:
        libc = ctypes.CDLL(None, use_errno=True)
        # landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION):
        # 444 on every architecture with the generic syscall table
        r = libc.syscall(444, None, ctypes.c_size_t(0), ctypes.c_uint(1))
    except (OSError, AttributeError):
        return 0
    return r if r > 0 else 0


def store_paths(filters):
    """A store root with programs, from the programs in $PATH: the
    profiles' closure."""
    cands = []
    for p in ["/bin/sh"] + os.environ.get("PATH", "").split(":"):
        try:
            real = os.path.realpath(p)
        except OSError:
            continue
        r = store_root(real)
        if r and r not in cands and r != filters:
            cands.append(r)
    roots = [(r, e) for r in cands for e in [exe_in(r)] if e]
    if not roots:
        return None
    return {"a": roots[0][0], "a_exe": roots[0][1]}


def text(s):
    """A D-Bus string."""
    b = s.encode()
    return struct.pack("<I", len(b)) + b + b"\0"


def padded(b):
    """`b` filled up to a multiple of 8 bytes."""
    return b + b"\0" * (-len(b) % 8)


def header_fields(b):
    """The header fields of a D-Bus message by their number: path 1,
    interface 2, member 3, destination 6, signature of the arguments 8."""
    fields, at = {}, 0
    while at < len(b):
        code, kind = b[at], b[at + 2 : at + 3]
        at += 4  # the number, then a signature of one letter
        if kind == b"g":
            size, at = b[at], at + 1
        else:
            size, at = struct.unpack_from("<I", b, at)[0], at + 4
        if kind != b"u":
            fields[code] = b[at : at + size].decode()
            at += size + 1
        at += -at % 8
    return fields


class Bus:
    """A session bus at `path`. `answers`: for a call, as its destination,
    path, interface and method, the signature and the body of the answer.
    Each of them takes no arguments. Any other call fails as if nobody
    offered the service."""

    BUS = ("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus")

    def __init__(self, path, answers):
        self.answers = {(*self.BUS, "Hello"): ("s", text(":1.1")), **answers}
        self.listening = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.listening.bind(path)
        self.listening.listen(1)
        threading.Thread(target=self.serve, daemon=True).start()

    def close(self):
        # ends the accept() of the thread, which close() alone does not
        self.listening.shutdown(socket.SHUT_RDWR)
        self.listening.close()

    def serve(self):
        while True:
            try:
                conn, _ = self.listening.accept()
            except OSError:
                return
            with conn, conn.makefile("rb") as f:
                try:
                    self.talk(conn, f)
                except OSError:
                    pass  # the launcher has gone

    def talk(self, conn, f):
        while (line := f.readline()) != b"BEGIN\r\n":
            if not line:
                return
            auth = b"AUTH" in line
            conn.sendall(b"OK " + b"0" * 32 + b"\r\n" if auth else b"AGREE_UNIX_FD\r\n")
        while len(head := f.read(16)) == 16:
            size, serial, fields = struct.unpack("<III", head[4:])
            fields = header_fields(f.read(fields + -fields % 8)[:fields])
            arguments = f.read(size)
            call = tuple(fields.get(n) for n in (6, 1, 2, 3))
            known = None if arguments or 8 in fields else self.answers.get(call)
            conn.sendall(self.answer(serial, known))

    def answer(self, serial, known):
        """The answer `known`, or an error, to the call with this number."""
        # the number of the call, then a signature or the name of an error
        out = b"\x05\x01u\0" + struct.pack("<I", serial)
        if known:
            kind, (sig, body) = 2, known
            out += b"\x08\x01g\0" + bytes([len(sig)]) + sig.encode() + b"\0"
        else:
            kind, body = 3, b""
            out += b"\x04\x01s\0" + text("org.freedesktop.DBus.Error.ServiceUnknown")
        head = b"l" + bytes([kind, 1, 1]) + struct.pack("<III", len(body), 1, len(out))
        return padded(head + out) + body


class Env:
    """The throwaway HOME, XDG_RUNTIME_DIR and Flatpak directories."""

    DIRS = [
        "home/.local/share/flatnix/overrides",
        "home/.var/app",
        "home/.var/cli",
        "home/Documents",
        "home/project/.git",
        "rt",
        "fp-user/overrides",
        "fp-sys/overrides",
        "share",
    ]

    def __init__(self, root, s, filters):
        self.root = Path(root)
        self.s = s
        self.filters = filters

    def p(self, rel):
        return str(self.root / rel)

    def reset(self, case):
        """Make the directory anew, with the case's profile and files."""
        shutil.rmtree(self.root, ignore_errors=True)
        for d in self.DIRS:
            (self.root / d).mkdir(parents=True, exist_ok=True)
        os.chmod(self.p("rt"), 0o700)
        (self.root / "closure").write_text(self.s["a"] + "\n")
        (self.root / "home/project/.git/config").write_text("[core]\n")
        open_here = case["_open"] = []
        if case.get("wayland"):
            # a listening socket, so that has-wayland is true
            sk = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sk.bind(self.p("rt/wayland-0"))
            sk.listen(1)
            open_here.append(sk)
        if case.get("bus"):
            open_here.append(self.bus())
        for rel, body in case.get("files", {}).items():
            f = self.root / rel
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text(body)
        for rel, to in case.get("links", {}).items():
            f = self.root / rel
            f.parent.mkdir(parents=True, exist_ok=True)
            f.symlink_to(to(self) if callable(to) else to)
        (self.root / "profile.json").write_text(json.dumps(self.profile(case)))

    def bus(self):
        """A session bus with the document portal and flatpak-session-helper."""
        helper = self.p("rt/.flatpak-helper")
        os.makedirs(helper + "/monitor")
        os.mknod(helper + "/pkcs11-flatpak-1", stat.S_IFSOCK | 0o600)
        paths = b""
        for k, v in [("path", "/monitor"), ("pkcs11-socket", "/pkcs11-flatpak-1")]:
            entry = text(k) + b"\x01s\0"
            entry += b"\0" * (-len(entry) % 4) + text(helper + v)
            paths = padded(paths) + entry
        portal = "org.freedesktop.portal.Documents"
        flatpak = "org.freedesktop.Flatpak"
        return Bus(
            self.p("rt/bus"),
            {
                (portal, "/org/freedesktop/portal/documents", portal, "GetMountPoint"): (
                    "ay",
                    text(self.p("rt/doc")),
                ),
                (
                    flatpak,
                    "/org/freedesktop/Flatpak/SessionHelper",
                    flatpak + ".SessionHelper",
                    "RequestSession",
                ): ("a{sv}", padded(struct.pack("<I", len(paths))) + paths),
            },
        )

    def common(self, v):
        s = self.s
        v["command"]["default"] = [s["a_exe"]]
        v["command"]["path"] = [s["a"] + "/bin"]
        v["command"]["xdgDataDirs"] = []
        v["command"]["xdgConfigDirs"] = []
        v["command"]["binaries"] = {"x": s["a_exe"]}
        v["storeClosure"] = self.p("closure")
        v["hostClosures"] = {"index": [], "fallback": "none"}
        v["seccomp"]["filtersDir"] = self.filters
        v["tools"]["bwrap"] = s["a_exe"]
        v["tools"]["xdgDbusProxy"] = s["a_exe"]
        v["tools"]["nixStore"] = None
        v["tools"]["gpgconf"] = None
        v["fhs"]["binSh"] = s["a_exe"]
        v["fhs"]["usrBinEnv"] = s["a_exe"]

    def profile(self, case):
        v = json.loads((EXAMPLES / case["example"]).read_text())
        self.common(v)
        if "cli" in v:
            v["cli"]["shell"] = self.s["a_exe"]
        else:
            # nothing that talks to the host's session bus in a dry run
            for k in ("documentPortal", "a11yBus", "systemdScope"):
                v["options"][k] = False
            # the socket of a `wayland` case answers nothing: no security
            # context can be asked for on it
            v["options"]["waylandSecurityContext"] = "off"
        for path, value in case.get("set", []):
            node = v
            for k in path[:-1]:
                node = node[k]
            node[path[-1]] = value(self) if callable(value) else copy.deepcopy(value)
        return v

    def environ(self, case):
        e = {
            "PATH": "/run/current-system/sw/bin:/usr/bin:/bin",
            "HOME": self.p("home"),
            "XDG_RUNTIME_DIR": self.p("rt"),
            "XDG_DATA_HOME": self.p("home/.local/share"),
            "XDG_CONFIG_HOME": self.p("home/.config"),
            "XDG_CACHE_HOME": self.p("home/.cache"),
            "XDG_DATA_DIRS": self.p("share"),
            "FLATPAK_USER_DIR": self.p("fp-user"),
            "FLATPAK_SYSTEM_DIR": self.p("fp-sys"),
            "LANG": "C.UTF-8",
        }
        if case.get("wayland"):
            e["WAYLAND_DISPLAY"] = "wayland-0"
        e.update(case.get("env", {}))
        return e

    def fill(self, x):
        """`x` with the paths of this run."""
        names = {"{profile}": self.p("profile.json"), "{root}": str(self.root)}
        names |= {"{exe}": self.s["a_exe"], "{store}": self.s["a"]}
        for k, v in names.items():
            x = x.replace(k, v)
        return x

    def argv(self, case):
        a = [self.fill(x) for x in case["args"]]
        cmd = [self.fill(x) for x in case.get("cmd", [])]
        return a + (["--"] + cmd if cmd else [])

    def broken(self, case, result):
        """Why the case is not doing what it is there for, or None."""
        code, out, err = result
        ok = case["ok"]() if callable(case["ok"]) else case["ok"]
        if code is None or (code == 0) != ok:
            return "{} under NEW".format("is refused" if ok else "starts")
        printed = (out + err).decode(errors="replace")
        for want in case.get("shows", []):
            if isinstance(want, str):
                there = self.fill(want) in printed
            else:
                want = [self.fill(x) for x in want]
                args = json.loads(out)["bwrap"]
                there = any(args[i : i + len(want)] == want for i in range(len(args)))
            if not there:
                return f"NEW does not show {want!r}, which it is there for"
        for unwanted in case.get("hides", []):
            if self.fill(unwanted) in printed:
                return f"NEW shows {unwanted!r}, which it is there to miss"
        return None

    def run(self, binary, case):
        self.reset(case)
        try:
            cwd = self.p(case.get("cwd", "home"))
            r = subprocess.run(
                [binary] + self.argv(case),
                cwd=cwd,
                env=self.environ(case),
                stdin=subprocess.DEVNULL,
                capture_output=True,
                timeout=60,
            )
            return (r.returncode, r.stdout, DEBUG_TIME.sub(b"debug: [time]", r.stderr))
        except subprocess.TimeoutExpired:
            return (None, b"", b"timed out\n")
        finally:
            for o in case.pop("_open", []):
                o.close()


DRY = ["--profile", "{profile}", "--print-bwrap-args=json", "--with-proxy"]
CTX = ("permissions", "context")


def ctx(**kw):
    """A context with the given lists and empty others."""
    c = {
        "shared": [],
        "sockets": [],
        "devices": [],
        "features": [],
        "filesystems": [],
        "persistent": [],
    }
    c.update(kw)
    return c


def in_store(e):
    """The target of a link into the store."""
    return e.s["a"] + "/bin"


def nix_daemon(trust):
    """The changes that give a cli profile the Nix daemon."""
    return [
        (("cli", "nixStore"), "all"),
        (("cli", "nixDaemon"), True),
        (("cli", "nixDaemonTrust"), trust),
    ]


# Each case: a name, the example it starts from, changes to it ("set": a key
# path and a value, or a function of the Env), the arguments, and whether
# the run must succeed or be refused under NEW ("ok": a bool, or a function
# of nothing for a case whose outcome depends on the kernel). "shows": what
# the output of NEW must have in it, as text or as arguments of bwrap that
# follow each other. It is something that only the code prints which the case
# is there for. "hides": what it must not have. "files" and "links" are made
# below the throwaway directory, "bus" starts a session bus there (`Env.bus`).
CASES = [
    {"name": "gui-example", "example": GUI, "args": DRY, "ok": True},
    {
        "name": "gui-example-lines",
        "example": GUI,
        "args": ["--profile", "{profile}", "--print-bwrap-args"],
        "ok": True,
    },
    {"name": "gui-example-wayland", "example": GUI, "args": DRY, "wayland": True, "ok": True},
    {
        "name": "gui-example-x11-display",
        "example": GUI,
        "args": DRY,
        "env": {"DISPLAY": ":0"},
        "ok": True,
    },
    {
        "name": "gui-minimal",
        "example": GUI,
        "set": [
            (CTX, ctx()),
            (("permissions", "sessionBus"), {}),
            (("options", "hostTheming"), False),
        ],
        "args": DRY,
        "ok": True,
    },
    {
        "name": "gui-many-grants",
        "example": GUI,
        "set": [
            (
                CTX,
                ctx(
                    shared=["ipc", "network"],
                    sockets=[
                        "wayland",
                        "fallback-x11",
                        "pulseaudio",
                        "ssh-auth",
                        "cups",
                        "pcsc",
                        "gpg-agent",
                    ],
                    devices=["dri", "kvm"],
                    features=["devel", "multiarch", "bluetooth"],
                    filesystems=[
                        "home",
                        "xdg-documents:ro",
                        "xdg-download",
                        "/tmp",
                        "~/notes:create",
                        "xdg-run/pipewire-0",
                    ],
                    persistent=[".mozilla"],
                ),
            ),
            (
                ("permissions", "sessionBus"),
                {
                    "org.freedesktop.Notifications": "talk",
                    "org.example.Own.*": "own",
                    "org.freedesktop.portal.*": "talk",
                },
            ),
            (("permissions", "systemBus"), {"org.freedesktop.UPower": "talk"}),
            (("permissions", "environment"), {"FOO": "bar", "GTK_THEME": None}),
        ],
        "args": DRY,
        "wayland": True,
        "env": {"DISPLAY": ":0", "FLATNIX_DEBUG": "1"},
        "ok": True,
    },
    {
        "name": "gui-x11-deny-network",
        "example": GUI,
        "set": [
            (CTX, ctx(sockets=["wayland"], shared=["network"])),
            (("options", "x11"), "deny"),
        ],
        "args": DRY,
        "wayland": True,
        # x11 = "deny" with the host network needs Landlock's IPC scopes
        # (ABI 6); below that the launcher refuses it, and the two
        # refusals are compared instead
        "ok": lambda: landlock_abi() >= 6,
    },
    {
        "name": "gui-fallback-x11-without-wayland-display",
        "example": GUI,
        "set": [(CTX, ctx(sockets=["fallback-x11", "wayland"]))],
        "args": DRY,
        "env": {"DISPLAY": ":0", "FLATNIX_DEBUG": "1"},
        "ok": True,
    },
    {
        "name": "gui-private-network",
        "example": GUI,
        "set": [
            (CTX, ctx(shared=["network"])),
            (("options", "network"), "no-lan"),
            (("tools", "pasta"), lambda e: e.s["a_exe"]),
        ],
        "args": DRY,
        "ok": True,
    },
    {"name": "gui-ephemeral", "example": GUI, "args": DRY + ["--ephemeral"], "ok": True},
    {
        "name": "gui-command",
        "example": GUI,
        "args": DRY,
        "cmd": ["{exe}", "--flag", "file name"],
        "ok": True,
    },
    {
        "name": "gui-file-forwarding",
        "example": GUI,
        "args": DRY + ["--file-forwarding"],
        "cmd": ["{exe}", "@@", "{root}/home/Documents/a.txt", "@@"],
        "ok": True,
    },
    {
        "name": "gui-file-forwarding-portal",
        "example": GUI,
        "bus": True,
        "files": {"home/Documents/a.txt": "", "home/Music/b c.txt": ""},
        "set": [
            (("options", "documentPortal"), True),
            (CTX, ctx(filesystems=["~/Documents"])),
        ],
        "args": DRY + ["--file-forwarding"],
        "cmd": [
            "{exe}",
            "{root}/home/Music/b c.txt",
            "@@",
            # the app sees the ones in Documents
            "{root}/home/Documents/a.txt",
            "Documents/a.txt",
            "Music/.././Documents/a.txt",
            "{root}/home/Music/b c.txt",
            "Music/b c.txt",
            "Music/gone/..",
            "https://example.org/a",
            "@@",
            "--flag",
            "@@u",
            "file://{root}/home/Documents/a.txt",
            "file://{root}/home/Music/b%20c.txt",
            "file://localhost{root}/home/Music/gone",
            "{root}/home/Music/gone/../",
            "file:{root}/home/Music/%C3%A4",
            "{root}/home/Music/\udcff",
            "Music/b c.txt",
            "https://example.org/a",
            "@@",
            "{root}/home/Music/b c.txt",
        ],
        "shows": [
            "/run/flatpak/doc/{doc-id}/b c.txt",
            "file:///run/flatpak/doc/%7Bdoc-id%7D/%FF",
        ],
        "ok": True,
    },
    {
        "name": "gui-file-forwarding-off",
        "example": GUI,
        "bus": True,
        "set": [(("options", "documentPortal"), True)],
        "args": DRY,
        "cmd": ["{exe}", "@@u", "file://{root}/home/Music/a", "@@", "{root}/home/Music/b"],
        "shows": [
            ("@@u", "file://{root}/home/Music/a", "@@", "{root}/home/Music/b"),
        ],
        "ok": True,
    },
    {
        "name": "refused-file-forwarding-uri",
        "example": GUI,
        "bus": True,
        "set": [(("options", "documentPortal"), True)],
        "args": DRY + ["--file-forwarding"],
        "cmd": ["{exe}", "@@u", "file://elsewhere/a", "@@"],
        "shows": [
            "Invalid path ‘file://elsewhere/a’",
        ],
        "ok": False,
    },
    {
        "name": "gui-session-helper",
        "example": GUI,
        "bus": True,
        "files": {"home/hosts": ""},
        "set": [
            (
                ("permissions", "extraBinds"),
                lambda e: [
                    {"src": e.p("home/hosts"), "dest": "/etc/hosts", "mode": "ro"},
                    {"src": e.p("gone"), "dest": "/etc/gai.conf", "mode": "ro", "optional": True},
                ],
            ),
        ],
        "args": DRY,
        "shows": [
            ("--symlink", "/run/host/monitor/host.conf", "/etc/host.conf"),
            "{fd:p11-kit-trust}",
        ],
        "ok": True,
    },
    {
        "name": "gui-session-helper-private-network",
        "example": GUI,
        "bus": True,
        "set": [
            (CTX, ctx(shared=["network"])),
            (("options", "network"), "no-lan"),
            (("tools", "pasta"), lambda e: e.s["a_exe"]),
        ],
        "args": DRY,
        "shows": [
            ("--symlink", "/run/host/monitor/hosts", "/etc/hosts"),
            ("--ro-bind-data", "{fd:resolv-conf}", "/etc/resolv.conf"),
        ],
        "ok": True,
    },
    {
        "name": "gui-own-resolv-conf",
        "example": GUI,
        "files": {"home/resolv.conf": ""},
        "set": [
            (
                ("permissions", "extraBinds"),
                lambda e: [
                    {"src": e.p("home/resolv.conf"), "dest": "/etc/resolv.conf", "mode": "ro"}
                ],
            ),
        ],
        "args": DRY,
        "shows": [
            ("--ro-bind", "/etc/hosts", "/etc/hosts"),
        ],
        "hides": [
            "/run/host/monitor/resolv.conf",
        ],
        "ok": True,
    },
    {
        "name": "gui-persistent",
        "example": GUI,
        "files": {"home/dotfiles/app/a": "", "home/disk/b": ""},
        # what a grant brings along: a link that the sandbox has too, one to
        # where something is mounted, and none
        "links": {"home/.app": "dotfiles/app", "home/.own": ".", "home/.plain": "disk"},
        "set": [
            (
                CTX,
                ctx(
                    filesystems=["~/.app/a", "~/.own/disk"],
                    persistent=[".mozilla", "a/b", ".app", ".app/c", ".own", ".plain", ".plain/c"],
                ),
            ),
        ],
        "args": DRY,
        "shows": [
            ("--bind-fd", "{fd:persist:.app}", "{root}/home/dotfiles/app"),
            "does not see the link",
        ],
        "ok": True,
    },
    {
        "name": "gui-same-id-flatpak",
        "example": GUI,
        "files": {"fp-user/app/org.gnome.TextEditor/current": ""},
        "args": DRY,
        "ok": True,
    },
    {
        "name": "gui-package-id-of-a-flatpak",
        "example": GUI,
        "set": [(("match", "source"), "strict"), (("match", "method"), "own-id")],
        "files": {"fp-user/app/org.gnome.TextEditor/current": ""},
        "args": DRY,
        "shows": ["belongs to the Flatpak installed in {root}/fp-user"],
        "ok": False,
    },
    {
        "name": "gui-flatpak-overrides",
        "example": GUI,
        "files": {
            "fp-user/overrides/org.gnome.TextEditor": (
                "[Context]\nfilesystems=!host;xdg-documents\nsockets=!wayland\n"
            ),
        },
        "args": DRY,
        "ok": True,
    },
    {"name": "swayimg-example", "example": SWAYIMG, "args": DRY, "wayland": True, "ok": True},
    {"name": "cli-example", "example": CLI, "args": DRY, "cwd": "home/project", "ok": True},
    {
        "name": "cli-project",
        "example": CLI,
        "args": DRY + ["--project", "{root}/home/project"],
        "cmd": ["{exe}", "-c", "true"],
        "ok": True,
    },
    {
        "name": "cli-network",
        "example": CLI,
        "set": [(CTX, ctx(shared=["network"]))],
        "args": DRY,
        "cwd": "home/project",
        # the debug line of the TCP X listener check
        "env": {"FLATNIX_DEBUG": "1"},
        "ok": True,
    },
    {
        "name": "cli-binds-read-only",
        "example": CLI,
        "files": {
            "home/notes/a.txt": "",
            "home/data/a": "",
            # the launcher hides it below ~/.local
            "home/.local/share/flatpak/a": "",
        },
        "links": {
            "home/notes/store": in_store,
            "home/linked": "notes",
            "home/data/link": "../notes",
            "home/data/store": in_store,
        },
        "set": [
            (CTX, ctx(filesystems=["~/data", "~/notes:ro"])),
            (
                ("cli", "binds"),
                [
                    {"src": "~/notes", "dest": "~/docs", "mode": "ro"},
                    {"src": "~/notes/a.txt", "dest": "~/b.txt", "mode": "ro"},
                    {"src": "~/linked", "dest": "/srv/linked", "mode": "ro"},
                    # the tool may have made this link, but sees where it leads
                    {"src": "~/data/link", "dest": "/srv/link", "mode": "ro"},
                    # or it leads into the store, and not to a Nix profile
                    {"src": "~/data/store", "dest": "/srv/store", "mode": "ro"},
                    {"src": "~/.local", "dest": "~/host", "mode": "ro"},
                    {"src": "~/gone", "mode": "ro", "optional": True},
                ],
            ),
        ],
        "args": DRY,
        "cwd": "home/project",
        "env": {"FLATNIX_DEBUG": "1"},
        "shows": [
            ("--ro-bind", "{root}/home/notes/a.txt", "{root}/home/.var/cli/my-agent/b.txt"),
            "/srv/store",
            "optional bind ~/gone does not exist",
        ],
        "ok": True,
    },
    {
        "name": "cli-bind-in-etc",
        "example": CLI,
        "set": [
            (
                ("cli", "binds"),
                lambda e: [{"src": in_store(e), "dest": "/etc/tool", "mode": "ro"}],
            ),
        ],
        "args": DRY,
        "cwd": "home/project",
        # Only what root alone can change comes into /etc. In a user
        # namespace nothing belongs to root, so this case is broken there.
        "shows": [
            "/etc/tool/",
        ],
        "ok": True,
    },
    {
        "name": "cli-binds-writable",
        "example": CLI,
        "files": {
            "home/data/keep/a": "",
            "home/work/repo/.git/config": "[core]\n",
            "home/.local/share/flatpak/a": "",
        },
        "set": [
            (
                ("cli", "binds"),
                [
                    {"src": "~/data", "mode": "rw", "readOnly": ["keep", "missing/b"]},
                    {"src": "~/made", "dest": "/srv/made", "mode": "rw", "create": True},
                    # shows the project, and its protected paths, a second time
                    {"src": "~/work", "dest": "/srv/work", "mode": "rw"},
                    # holds a directory that the launcher hides
                    {"src": "~/.local", "dest": "~/host", "mode": "rw"},
                ],
            ),
        ],
        "args": DRY,
        "cwd": "home/work/repo",
        "shows": [
            ("--bind", "{root}/home/made", "/srv/made"),
            ("--bind-fd", "{fd:bind-2}", "/srv/work"),
            ("--ro-bind-fd", "{fd:bind-2-ro-2}", "/srv/work/repo/.git/config"),
        ],
        "ok": True,
    },
    {
        "name": "cli-grant-shows-the-project",
        "example": CLI,
        "files": {
            "home/.config/work/repo/.git/config": "[core]\n",
            "home/.var/cli/my-agent/.config/a": "",
        },
        "set": [(CTX, ctx(filesystems=["xdg-config/work"]))],
        "args": DRY,
        "cwd": "home/.config/work/repo",
        "shows": [
            "{fd:mirror-0-2}",
        ],
        "ok": True,
    },
    {
        "name": "refused-cli-bind-of-home",
        "example": CLI,
        "set": [(("cli", "binds"), [{"src": "~/", "dest": "/srv/home", "mode": "ro"}])],
        "args": DRY,
        "cwd": "home/project",
        "shows": [
            "binds: source ~/ is your home directory or above it",
        ],
        "ok": False,
    },
    {
        "name": "refused-cli-bind-missing",
        "example": CLI,
        "set": [(("cli", "binds"), [{"src": "~/gone", "mode": "ro"}])],
        "args": DRY,
        "cwd": "home/project",
        "shows": [
            "binds: source ~/gone does not exist",
        ],
        "ok": False,
    },
    {
        # the tool may have made the link, and cannot write where it leads
        "name": "refused-cli-bind-of-a-link",
        "example": CLI,
        "files": {"home/notes/a.txt": "", "home/data/a": ""},
        "links": {"home/data/link": "../notes"},
        "set": [
            (CTX, ctx(filesystems=["~/data", "~/notes:ro"])),
            (("cli", "binds"), [{"src": "~/data/link", "dest": "/srv/link", "mode": "rw"}]),
        ],
        "args": DRY,
        "cwd": "home/project",
        "shows": [
            "binds: source ~/data/link: {root}/home/data/link is a symbolic link in a place",
        ],
        "ok": False,
    },
    {
        # the store is no exception for a link that the tool may have made
        "name": "refused-cli-bind-of-a-link-to-a-profile",
        "example": CLI,
        "files": {"home/data/a": ""},
        "links": {
            "home/.nix-profile": lambda e: e.s["a"],
            "home/data/link": lambda e: e.s["a"],
        },
        "set": [
            (CTX, ctx(filesystems=["~/data"])),
            (("cli", "binds"), [{"src": "~/data/link", "dest": "/srv/link", "mode": "ro"}]),
        ],
        "args": DRY,
        "cwd": "home/project",
        "shows": ["binds: source ~/data/link: it leads to {store}, which is or holds"],
        "ok": False,
    },
    {
        "name": "refused-cli-bind-writable-elsewhere",
        "example": CLI,
        "files": {"home/data/keep/a": ""},
        "set": [
            (
                ("cli", "binds"),
                [
                    {"src": "~/data", "mode": "rw", "readOnly": ["keep"]},
                    {"src": "~/data/keep", "dest": "/srv/keep", "mode": "rw"},
                ],
            ),
        ],
        "args": DRY,
        "cwd": "home/project",
        "shows": [
            "is also writable in the sandbox through",
        ],
        "ok": False,
    },
    {
        "name": "cli-nix-daemon-proxy",
        "example": CLI,
        "set": nix_daemon("untrusted") + [(("cli", "nixDaemonProxy"), lambda e: e.s["a_exe"])],
        "args": DRY,
        "cwd": "home/project",
        "env": {
            "NIX_PATH": "nixpkgs=flake:nixpkgs:a=/gone:b=https://example.org/b",
            "FLATNIX_DEBUG": "1",
        },
        "shows": [
            "NIX_REMOTE",
            "{instance-id}-private/nix-daemon",
            "allowNixDaemon: left out of NIX_PATH",
        ],
        "ok": True,
    },
    {
        "name": "cli-nix-daemon-direct",
        "example": CLI,
        "set": nix_daemon("inherit"),
        "args": DRY,
        "cwd": "home/project",
        "shows": [
            ("--ro-bind", "/nix/var/nix/daemon-socket", "/nix/var/nix/daemon-socket"),
            "NIX_REMOTE",
        ],
        "ok": True,
    },
    {
        "name": "cli-nix-daemon-own-nix-path",
        "example": CLI,
        "set": nix_daemon("inherit")
        + [(("permissions", "environment"), {"NIX_PATH": "nixpkgs=/srv/own"})],
        "args": DRY,
        "cwd": "home/project",
        "env": {"NIX_PATH": "nixpkgs=flake:nixpkgs"},
        "shows": [
            "NIX_REMOTE",
        ],
        "ok": True,
    },
    {
        "name": "show-permissions",
        "example": GUI,
        "args": ["--show-permissions", "--profile", "{profile}"],
        "ok": True,
    },
    {
        "name": "file-access",
        "example": GUI,
        "args": ["--file-access", "{root}/home/Documents", "--profile", "{profile}"],
        "ok": True,
    },
    {
        "name": "refused-extra-bind",
        "example": GUI,
        "set": [(("permissions", "extraBinds"), [{"src": "/", "dest": "/host", "mode": "ro"}])],
        "args": DRY,
        "shows": ["extraBinds: source / (resolved to /) is at, under or above"],
        "ok": False,
    },
    {
        "name": "refused-command",
        "example": GUI,
        "args": DRY,
        "cmd": ["/bin/sh"],
        "shows": ["refusing command /bin/sh (not a store path)"],
        "ok": False,
    },
    {
        "name": "usage-error",
        "example": GUI,
        "args": ["--bogus"],
        "shows": ["unknown option --bogus"],
        "ok": False,
    },
    {"name": "help", "example": GUI, "args": ["--help"], "ok": True},
]


def show(r):
    code, out, err = r
    return "exit {}\n--- stdout\n{}--- stderr\n{}".format(
        code, out.decode(errors="backslashreplace"), err.decode(errors="backslashreplace")
    )


def compare(old, new, out=sys.stdout):
    filters = os.environ.get(FILTERS_VAR)
    if not filters:
        print(
            f"compare-bwrap-args: ${FILTERS_VAR} is not set (`just compare-bwrap-args` sets it)",
            file=out,
        )
        return 2
    s = store_paths(filters)
    if s is None:
        print("compare-bwrap-args: no store path with programs in $PATH", file=out)
        return 2
    rc = 0
    tmp = tempfile.mkdtemp(prefix="flatnix-compare-bwrap-args-")
    try:
        env = Env(os.path.join(os.path.realpath(tmp), "t"), s, filters)
        for case in CASES:
            a = env.run(old, case)
            b = env.run(new, case)
            why = env.broken(case, b)
            if why:
                print("BROKEN {}: {}\n{}".format(case["name"], why, show(b)), file=out)
                rc = max(rc, 2)
                continue
            if env.run(new, case) != b:
                print("NONDETERMINISTIC {}: two runs of NEW differ".format(case["name"]), file=out)
                rc = max(rc, 2)
                continue
            if a == b:
                print("same {}".format(case["name"]), file=out)
                continue
            rc = max(rc, 1)
            print("DIFFERENT {}".format(case["name"]), file=out)
            out.writelines(
                difflib.unified_diff(
                    show(a).splitlines(True), show(b).splitlines(True), "OLD", "NEW"
                )
            )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return rc


def main(argv):
    if argv == ["--list"]:
        for c in CASES:
            print(c["name"])
        return 0
    if len(argv) != 2:
        print("usage: compare-bwrap-args.py OLD NEW | --list", file=sys.stderr)
        return 2
    return compare(os.path.abspath(argv[0]), os.path.abspath(argv[1]))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
