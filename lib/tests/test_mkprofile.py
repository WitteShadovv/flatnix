# SPDX-License-Identifier: GPL-3.0-or-later
#
# Derived from Flatpak (https://github.com/flatpak/flatpak), which is
# LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
# by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
#
# Unit tests for flatnix-mkprofile (stdlib unittest).
#   python3 -I -B lib/tests/test_mkprofile.py <path to lib/mkprofile> <fixture db dir>
# Permission tests are ports of Flatpak's own internal tests
# (common/flatpak-context.c, flatpak_permissions_test_*).
#   Copyright © 2014-2018 Red Hat, Inc
#   Copyright © 2024 GNOME Foundation, Inc.

import json
import os
import sys
import tempfile
import unittest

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

from flatnix_mkprofile import appid as A  # noqa: E402
from flatnix_mkprofile import component as D  # noqa: E402
from flatnix_mkprofile import context as C  # noqa: E402
from flatnix_mkprofile import engine as G  # noqa: E402
from flatnix_mkprofile import keyfile as K  # noqa: E402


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
        ):
            perm = C.Permission()
            for (cond,) in seq:
                perm.deserialize(False, cond)
            self.assertEqual((perm.allowed, perm.reset, perm.conditionals), exp)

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
        ):
            with self.assertRaises(C.ContextError, msg=bad):
                C.parse_finish_args(bad)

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
        res = self.r(desktop_ids=["org.example.Old.desktop"])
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
        # package's program names agree with the Flathub app (escape review
        # D1: a package shipping another app's desktop ID must not get its
        # identity and grants).
        good = dict(desktop_ids=["org.example.Good.desktop"])
        res = self.r(program_names=["good-app", "pkg"], **good)
        self.assertEqual((res["appId"], res["method"]), ("org.example.Good", "desktop-id"))
        # makeWrapper's .x-wrapped, launcher suffixes and the last ID component
        self.assertTrue(self.r(program_names=[".good-app-wrapped"], **good)["matched"])
        self.assertTrue(self.db.corroborated("org.example.Good", ["Good"]))
        self.assertTrue(self.db.corroborated("com.unique.Zapper", ["zapper"]))  # byBinary
        self.assertFalse(self.db.corroborated("org.example.Good", ["evil", "pkg"]))
        # uncorroborated: a candidate only, and the Flathub ID is not taken
        # as the package's own ID either (escape review D5)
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

    def test_provenance(self):
        p = self.db.provenance("org.example.Good")
        self.assertEqual(p["dbRef"], "app/org.example.Good/x86_64/stable")
        self.assertEqual(p["dbCommit"], "a" * 64)


class EnvAndPaths(unittest.TestCase):
    def test_env_prog_index(self):
        from flatnix_mkprofile.wrap import env_prog_index

        self.assertEqual(env_prog_index(["prog", "a"]), 0)
        self.assertEqual(env_prog_index(["env", "A=1", "prog"]), 2)
        self.assertEqual(env_prog_index(["env", "-u", "NAME", "prog", "x"]), 3)
        self.assertEqual(env_prog_index(["/usr/bin/env", "-i", "-C", "/tmp", "A=b", "prog"]), 5)
        self.assertEqual(env_prog_index(["env", "--unset=X", "--", "prog"]), 3)
        self.assertIsNone(env_prog_index(["env", "-S", "prog -x"]))
        self.assertIsNone(env_prog_index(["env", "A=1"]))

    def test_field_codes(self):
        from flatnix_mkprofile.wrap import field_codes

        self.assertEqual(field_codes("%c"), ["c"])
        self.assertEqual(field_codes("--title=%c"), ["c"])
        self.assertEqual(field_codes("100%%"), ["%"])
        self.assertEqual(field_codes("%U"), ["U"])
        self.assertEqual(field_codes("plain"), [])
        self.assertEqual(field_codes("50%"), [])

    def test_entry_differs(self):
        """A launcher named like a Home Manager xdg.desktopEntries entry is
        the configuration's only if it says what the configuration wrote
        (security review: the derivation name is the package's own)."""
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
        for fs in ["/var/run/user/1000/.flatpak", "/var/run", "/run//user/1000/./.dbus-proxy"]:
            self.assertIsNotNone(C.refused_filesystem_reason(fs), fs)
        self.assertIsNone(C.refused_filesystem_reason("/run/media"))

    def test_spawn_access(self):
        from flatnix_mkprofile.wrap import BuildError, Plan

        class P(Plan):
            def __init__(self, entries, default):
                self.entries = entries
                self.spec = {"profileDefaults": {"options": {"spawn": default}}}

            def override_entries(self, g):
                return self.entries

        # appId entry first, then pname; the first non-null wins
        self.assertEqual(
            P([("org.x.A", {"spawn": None}), ("a", {"spawn": "all"})], "none").spawn_access(None),
            "all",
        )
        self.assertEqual(
            P([("org.x.A", {"spawn": "sandbox"}), ("a", {"spawn": "all"})], "none").spawn_access(
                None
            ),
            "sandbox",
        )
        self.assertEqual(P([], "none").spawn_access(None), "none")
        self.assertIsNone(P([], None).spawn_access(None))
        with self.assertRaises(BuildError):
            P([("a", {"spawn": "host"})], "none").spawn_access(None)
        with self.assertRaises(BuildError):
            P([], "everything").spawn_access(None)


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


def _elf64(rodata=b"", other=b""):
    """A minimal little-endian ELF64 image with section headers: [null,
    .shstrtab, .rodata, .data]; `rodata` and `other` are section contents."""
    import struct

    shstr = b"\0.shstrtab\0.rodata\0.data\0"
    body = shstr + rodata + other
    off_shstr, off_ro = 64, 64 + len(shstr)
    off_other = off_ro + len(rodata)
    shoff = 64 + len(body)
    hdr = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9
    hdr += struct.pack("<HHIQQQIHHHHHH", 3, 62, 1, 0, 0, shoff, 0, 64, 0, 0, 64, 4, 1)

    def sh(name, typ, off, size):
        return struct.pack("<IIQQQQIIQQ", name, typ, 0, 0, off, size, 0, 0, 1, 0)

    shdrs = (
        sh(0, 0, 0, 0)
        + sh(1, 3, off_shstr, len(shstr))
        + sh(11, 1, off_ro, len(rodata))
        + sh(19, 1, off_other, len(other))
    )
    return hdr + body + shdrs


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
        """4095 .rodata sections over a 16 MiB file (security review H4):
        every byte is searched once."""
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
        self.assertEqual(found & set(G.NEEDLES), set(G.NEEDLES) - {G.GECKO_BOOTSTRAP})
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
        # is not a program the group runs (review of 3d83f36, issue 2)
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
        # binary wrappers: C strings of their own, not NAME=value
        img = f"\0{P}\0X={Q}\0--b={Q}\0makeCWrapper '{Q}'".encode()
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


if __name__ == "__main__":
    unittest.main(verbosity=2)
