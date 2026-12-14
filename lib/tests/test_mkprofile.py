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
from flatnix_mkprofile import context as C  # noqa: E402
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

    def plan(self, overrides=None, options=None, kind=None, extra_args=None):
        from flatnix_mkprofile.wrap import Group, Plan

        class P(Plan):
            def __init__(self):
                self.pkg = {"name": "fake-1.0", "pname": "fake"}
                self.spec = {"profileDefaults": {"options": options or {}}}
                self.overrides = overrides or {}
                self.nix_overrides = {}

            def inner_sandbox_reason(self, g):
                return (kind, "closure") if kind else (None, None)

        p = P()
        g = Group("SELF")
        g.owners = {"SELF"}
        g.app_id = "org.example.Fake"
        g.res = {"matched": False, "method": "own-id"}
        p.group_pname = lambda _g: "fake"
        return p, g

    def build(self, **kw):
        p, g = self.plan(**kw)
        source, layers, perms, _env, ctx = p.build_permissions(g)
        return g, layers, perms

    def test_default_is_wayland_preferred(self):
        g, layers, perms = self.build(overrides={"fake": {"permissions": ["--socket=x11"]}})
        self.assertEqual(g.x11["mode"], "wayland-preferred")
        self.assertEqual(g.x11["action"], "fallback")
        self.assertTrue(g.x11["userGranted"])
        self.assertEqual(layers[-1], "policy:x11=wayland-preferred")
        self.assertEqual(sorted(perms["context"]["sockets"]), ["fallback-x11", "wayland"])
        self.assertEqual(g.landlock, "auto")

    def test_strict_unchanged(self):
        g, layers, perms = self.build()
        self.assertEqual(layers, ["strict"])
        self.assertEqual(g.x11["action"], "none")
        self.assertFalse(g.x11["userGranted"])

    def test_per_app_key_by_pname_and_app_id(self):
        perms_x11 = ["--socket=x11"]
        g, layers, perms = self.build(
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
        # no network: nothing reachable
        g, _l, _p = self.build(
            overrides={
                "fake": {"replacePermissions": True, "permissions": perms[:2], "x11": "deny"}
            }
        )
        self.assertFalse(g.x11["withheldWithNetwork"])

    def test_no_toolkit_settings(self):
        """The policy adds no per-toolkit variables or arguments and no
        wayland grant for a detected Electron/Chromium runtime (owner rule:
        no per-tool knowledge, wayland-only.md 0)."""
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

        self.assertIn("CHECK: X11 app: can read input of other X11 apps", flags("kept-x11-only")[0])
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
        # TCP X display + cookie readable: CHECK in every landlock mode
        for ll in ("auto", "require", "off"):
            g = {"x11": {"mode": "deny", "action": "denied", "tcpWithHome": True}, "landlock": ll}
            self.assertTrue(any(ln.startswith("CHECK:") and "TCP" in ln for ln in x11_flags(g)), ll)
        self.assertFalse(any("TCP" in ln for ln in flags("denied", "deny")))
        self.assertEqual(
            x11_flags(
                {
                    "x11": {"mode": "flatpak", "action": "none", "withNetwork": True},
                    "landlock": "off",
                }
            ),
            [],
        )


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


if __name__ == "__main__":
    unittest.main(verbosity=2)
