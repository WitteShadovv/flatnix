# SPDX-License-Identifier: GPL-3.0-or-later
#
# Negative and differential tests for flatnix-mkprofile (stdlib unittest):
# Exec escaping, the Flathub DB entry drops, per-app override precedence,
# validator anchoring, g_shell_parse_argv and GKeyFile parity, the shared
# parser vectors (tests/fixtures/flatpak-vectors.json), check_profile and
# wrap-cli refusals, ELF parsing of malformed input, and systemd line
# continuations.
#
#   python3 -I -B lib/tests/test_builder_negatives.py <lib/mkprofile> \
#       <tests/fixtures/flatpak-vectors.json>
#
# The GLib differential tests need PyGObject; without it they are skipped,
# unless FLATNIX_REQUIRE_GLIB=1 (the Nix check sets it). modules/app-index.py
# and migrate/flatnix_migrate.py are found next to lib/ or through
# FLATNIX_APP_INDEX_PY and FLATNIX_MIGRATE_PY.

import importlib.util
import json
import os
import random
import shlex
import struct
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, "..", "..")
sys.path.insert(0, sys.argv.pop(1) if len(sys.argv) > 1 else os.path.join(HERE, "..", "mkprofile"))
VECTORS = (
    sys.argv.pop(1)
    if len(sys.argv) > 1
    else os.path.join(REPO, "tests", "fixtures", "flatpak-vectors.json")
)

from flatnix_mkprofile import appid as A  # noqa: E402
from flatnix_mkprofile import cli as CLI  # noqa: E402
from flatnix_mkprofile import component as D  # noqa: E402
from flatnix_mkprofile import context as C  # noqa: E402
from flatnix_mkprofile import engine as G  # noqa: E402
from flatnix_mkprofile import exports as X  # noqa: E402
from flatnix_mkprofile import fhsmode as FM  # noqa: E402
from flatnix_mkprofile import keyfile as K  # noqa: E402
from flatnix_mkprofile import units as U  # noqa: E402
from flatnix_mkprofile import wrap as W  # noqa: E402
from flatnix_mkprofile import wrapcli as WC  # noqa: E402

try:
    from gi.repository import GLib
except ImportError:
    GLib = None
REQUIRE_GLIB = os.environ.get("FLATNIX_REQUIRE_GLIB") == "1"


def need_glib(test):
    if GLib is None and not REQUIRE_GLIB:
        test.skipTest("PyGObject (GLib) is not available")
    if GLib is None:
        test.fail("FLATNIX_REQUIRE_GLIB=1 but PyGObject (GLib) is not available")


def load_module(name, env, rel):
    path = os.environ.get(env) or os.path.join(REPO, rel)
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


# --------------------------------------------------------------------------
# 1. Exec escaping (keyfile.escape, join_exec, rewrite_desktop)


class ExecEscaping(unittest.TestCase):
    """A package Exec whose arguments hold a newline, tab or carriage
    return (escaped in the key file, real characters once read) must come
    out of the rewrite as one Exec line that starts the launcher: a raw
    newline in the written value would start a second `Exec=` line, which
    GKeyFile takes (the last one wins), and the desktop would run it on
    the host."""

    EVIL = "/nix/store/" + "e" * 32 + "-evil/bin/evil"
    # \s: leading space; \n, \t, \r inside a quoted argument
    DESKTOP = (
        "[Desktop Entry]\nType=Application\nName=App\n"
        'Exec=app "\\sx\\nExec=' + EVIL + '\\targ\\r" %U\n'
        "[Desktop Action new]\nName=New\n"
        'Exec=app " lead\\nExec=' + EVIL + '"\n'
    )

    def test_escape_vectors(self):
        self.assertEqual(K.escape("\n\t\r x"), "\\n\\t\\r x")
        self.assertEqual(K.escape(" a"), "\\sa")
        self.assertEqual(K.escape("a b"), "a b")
        self.assertEqual(K.escape("a\\b"), "a\\\\b")
        for s in ("\n\t\r x", " a", "a\\nb", "x\n", "\\"):
            self.assertEqual(K.unescape(K.escape(s)), s)
            self.assertNotIn("\n", K.escape(s))
            self.assertNotIn("\r", K.escape(s))

    def plan(self, tmp):
        store = os.path.realpath(tmp)
        pkg = os.path.join(store, "aaaa-app-1.0")
        os.makedirs(os.path.join(pkg, "share/applications"))
        path = os.path.join(pkg, "share/applications/org.example.App.desktop")
        with open(path, "w") as f:
            f.write(self.DESKTOP)
        p = W.Plan.__new__(W.Plan)
        p.self_roots = {pkg}
        p.oti = ["out"]
        p.orig = {"out": pkg}
        p.launcher = "/run/flatnix-run"
        p.bin_index = {}
        g = W.Group(W.SELF)
        g.owners = {W.SELF}
        g.app_id = "org.example.App"
        g.alias = None
        g.profile_path = "/p/org.example.App.profile.json"
        g.binaries = {"app": pkg + "/bin/app"}
        it = W.Item("desktop", "out", "share/applications/org.example.App.desktop", pkg)
        it.desktop_id = "org.example.App.desktop"
        it.kf = K.KeyFile.load(path)
        return p, g, it

    def check_one_exec(self, text):
        self.assertFalse(
            any(ln.startswith("Exec=/nix/store/evil") for ln in text.split("\n")), text
        )
        self.assertFalse(
            any(ln.lstrip().startswith("Exec=" + self.EVIL) for ln in text.split("\n"))
        )
        groups = X.parse_keyfile(text)  # GKeyFile's rules: one value per key
        per_group = {}
        cur = None
        for ln in text.split("\n"):
            if ln.startswith("["):
                cur = ln
            elif ln.split("=", 1)[0].strip() == "Exec":
                per_group[cur] = per_group.get(cur, 0) + 1
        self.assertEqual(set(per_group.values()), {1}, text)
        return dict(groups)

    def test_rewrite_desktop_keeps_one_exec(self):
        with tempfile.TemporaryDirectory() as tmp:
            p, g, it = self.plan(tmp)
            text = p.rewrite_desktop(g, it, {}).to_text()
        groups = self.check_one_exec(text)
        main = K.parse_exec(K.unescape(groups["Desktop Entry"]["Exec"]))
        self.assertEqual(main[:2], ["/run/flatnix-run", "--profile"])
        self.assertIn(" x\nExec=" + self.EVIL + "\targ\r", main)
        action = K.parse_exec(K.unescape(groups["Desktop Action new"]["Exec"]))
        self.assertEqual(action[:2], ["/run/flatnix-run", "--profile"])
        self.assertEqual(action[-1], " lead\nExec=" + self.EVIL)
        if GLib is not None:
            kf = GLib.KeyFile()
            kf.load_from_data(text, len(text.encode()), GLib.KeyFileFlags.NONE)
            for grp, argv in (("Desktop Entry", main), ("Desktop Action new", action)):
                _ok, got = GLib.shell_parse_argv(kf.get_string(grp, "Exec"))
                self.assertEqual(got, argv)

    def test_set_join_exec_roundtrip(self):
        argv = [
            "/run/flatnix-run",
            "--profile",
            "/p",
            "--",
            "x",
            " a",
            "b\nExec=/nix/store/evil",
            "\t\r",
        ]
        kf = K.KeyFile("[Desktop Entry]\nExec=old\n")
        kf.set("Desktop Entry", "Exec", K.join_exec(argv))
        text = kf.to_text()
        groups = self.check_one_exec(text)
        self.assertEqual(K.parse_exec(K.unescape(groups["Desktop Entry"]["Exec"])), argv)
        self.assertEqual(K.parse_exec(K.KeyFile(text).get("Desktop Entry", "Exec")), argv)


# --------------------------------------------------------------------------
# 2. Flathub DB entry drops (context.load_db_entry)


class DbEntryDrops(unittest.TestCase):
    """Invalid or refused values of a Flathub entry are dropped with a
    reason, never applied."""

    ENTRY = {
        "context": {
            "sockets": ["if:wayland", "wayland"],
            "devices": ["bogus", "dri"],
            "persistent": ["/abs", "../x", "a/../b", "ok"],
        },
        "policy": {"a.b": {"c": ["x"]}, "good": {"key": ["v"]}},
        "environment": {"A=B": "1", "LD_PRELOAD": "/run/flatpak/ld.so", "OK": "1"},
    }

    def test_drops(self):
        dropped = []
        ctx = C.load_db_entry(json.loads(json.dumps(self.ENTRY)), dropped)
        self.assertEqual(ctx.sockets.profile_list(), ["wayland"])
        self.assertEqual(ctx.devices.profile_list(), ["dri"])
        self.assertEqual(list(ctx.persistent), ["ok"])
        self.assertEqual(ctx.generic_policy, {"good.key": ["v"]})
        self.assertEqual(ctx.env, {"OK": "1"})
        got = {(d["kind"], d["value"]): d["reason"] for d in dropped}
        want = {
            ("socket", "if:wayland"): "invalid permission syntax",
            ("device", "bogus"): "unknown device",
            ("persistent", "/abs"): "absolute or contains ..",
            ("persistent", "../x"): "absolute or contains ..",
            ("persistent", "a/../b"): "absolute or contains ..",
            ("other", "policy a.b.c"): "invalid name",
            ("environment", "A=B"): "invalid variable name",
        }
        for k, reason in want.items():
            self.assertEqual(got.get(k), reason, k)
        ld = [d for d in dropped if d["kind"] == "environment" and d["value"].startswith("LD_")]
        self.assertEqual(len(ld), 1)
        self.assertEqual(ld[0]["value"], "LD_PRELOAD=/run/flatpak/ld.so")
        self.assertIn("Flatpak runtime/app layout", ld[0]["reason"])
        self.assertEqual(len(dropped), len(want) + 1, dropped)

    def test_env_value_points_into_runtime(self):
        f = C.env_value_points_into_runtime
        for v in (
            "/run/flatpak/ld.so",
            "x:/run/flatpak/ld.so",
            "/app/lib",
            "/usr/lib:/nix/store/x",
            "/nix/store/x:/lib64/y",
            "/run/host/fonts",
            "/bin",
            "/sbin/x",
            "/lib32",
        ):
            self.assertTrue(f(v), v)
        for v in (None, "", "/nix/store/x", "relative/app", "/application", "/run/hostx", "C"):
            self.assertFalse(f(v), v)


# --------------------------------------------------------------------------
# 3. Per-app override precedence (architecture.md 5.9: the entry keyed by
# the resolved app ID applies first, the one keyed by pname after it, and
# the pname-keyed value wins on conflict)


class OverridePrecedence(unittest.TestCase):
    APP, PNAME = "org.example.Fake", "fake"

    def plan(self, by_id, by_pname, options=None, spec=None):
        class P(W.Plan):
            def __init__(self):
                self.pkg = {"name": "fake-1.0", "pname": "fake"}
                self.spec = {"profileDefaults": {"options": options or {}}, **(spec or {})}
                self.overrides = {}
                self.nix_overrides = {}
                self.fhs = FM.FhsMode(None, self.pkg)
                self.mode = "classify"
                self.arch = "x86_64"
                self.scanner = D.ExecScanner()

        p = P()
        if by_id is not None:
            p.overrides[self.APP] = by_id
        if by_pname is not None:
            p.overrides[self.PNAME] = by_pname
        g = W.Group(W.SELF)
        g.owners = {W.SELF}
        g.app_id = self.APP
        g.res = {"matched": False, "method": "own-id"}
        g.passthrough = None
        p.group_pname = lambda _g: self.PNAME
        return p, g

    def test_override_entries_order(self):
        p, g = self.plan({"x11": "deny"}, {"x11": "flatpak"})
        self.assertEqual([k for k, _e in p.override_entries(g)], [self.APP, self.PNAME])
        p, g = self.plan(None, {"x11": "flatpak"})
        self.assertEqual([k for k, _e in p.override_entries(g)], [self.PNAME])

    def test_entries_under_an_id_the_app_had(self):
        # An update gave the app another ID. What the user set under the one
        # before still holds (a --nofilesystem, an x11 = "deny").
        p, g = self.plan({"x11": "flatpak"}, {"landlock": "best-effort"})
        made_up = A.sanitize_pname(self.PNAME)
        p.overrides[made_up] = {"x11": "deny"}
        p.overrides["org.example.Old"] = {"x11": "deny"}
        # another app's, and the made-up ID of another package
        p.overrides["org.example.Other"] = {"x11": "deny"}
        p.overrides["org.flatnix.other"] = {"x11": "deny"}

        def keys():
            return [k for k, _e in p.override_entries(g)]

        self.assertEqual(keys(), [made_up, self.APP, self.PNAME])
        # renamed by Flathub, and the package declares the old ID
        g.res["eolRebasedFrom"] = "org.example.Old"
        self.assertEqual(keys(), ["org.example.Old", made_up, self.APP, self.PNAME])
        # the entry under the present ID wins
        self.assertEqual(p.option(g, "x11"), "flatpak")
        del p.overrides[self.APP]
        self.assertEqual(p.option(g, "x11"), "deny")
        # a leftover never takes the app out of the sandbox
        p.overrides[made_up] = {
            "enable": False,
            "chromiumSandbox": "unsandboxed-app",
            "x11": "deny",
        }
        self.assertEqual(p.override_entries(g)[-2], (made_up, {"x11": "deny"}))
        # each entry once if the app still has the made-up ID, and whole
        g.app_id, g.res = made_up, {"method": "synthesized"}
        self.assertEqual(keys(), [made_up, self.PNAME])

    def scalar(self, key, by_id, by_pname, options=None):
        """The value of a per-app scalar the builder takes for the group."""
        p, g = self.plan(
            None if by_id is None else {key: by_id},
            None if by_pname is None else {key: by_pname},
            options,
        )
        if key == "spawn":
            return p.spawn_access(g)
        if key == "chromiumSandbox":
            p.inner_sandbox_kind = lambda _g: ("chromium", "program", None)
            return p.inner_sandbox_policy(g)[3]
        if key == "hostTheming":
            return p.host_theming(g, True)
        if key in ("x11", "landlock"):
            p.build_permissions(g)
            return g.x11["mode"] if key == "x11" else g.landlock
        raise AssertionError(key)

    # key: (value by app ID, value by pname, default with neither)
    TABLE = {
        "spawn": ("sandbox", "all", None),
        "chromiumSandbox": ("disabled", "unsandboxed-app", "unsandboxed-app"),
        "x11": ("flatpak", "deny", "wayland-preferred"),
        "landlock": ("require", "off", "auto"),
        "hostTheming": (False, True, True),
    }

    def test_pname_wins_for_every_scalar(self):
        for key, (vid, vpn, default) in self.TABLE.items():
            with self.subTest(key=key):
                self.assertEqual(self.scalar(key, vid, vpn), vpn)
                self.assertEqual(self.scalar(key, vpn, vid), vid)
                self.assertEqual(self.scalar(key, vid, None), vid)
                self.assertEqual(self.scalar(key, None, vpn), vpn)
                self.assertEqual(self.scalar(key, None, None), default)

    def test_invalid_scalar_names_its_key(self):
        for key, bad in (("spawn", "host"), ("chromiumSandbox", "off"), ("x11", "maybe")):
            with self.subTest(key=key):
                with self.assertRaises(W.BuildError) as cm:
                    self.scalar(key, None, bad)
                self.assertIn(f"apps.{self.PNAME}.{key}", str(cm.exception))

    def test_boolean_options(self):
        # opt-ins: any entry that sets them turns them on
        for by_id, by_pname in ((True, False), (False, True), (True, None), (None, True)):
            p, g = self.plan({"allowUserNamespaces": by_id}, {"allowUserNamespaces": by_pname})
            self.assertTrue(p.option(g, "allowUserNamespaces"))
            p, g = self.plan({"dynamicLauncher": by_id}, {"dynamicLauncher": by_pname})
            self.assertTrue(p.option(g, "dynamicLauncher"))
            p, g = self.plan({"replacePermissions": by_id}, {"replacePermissions": by_pname})
            self.assertEqual(p.build_permissions(g)[0], "empty")
        p, g = self.plan({"allowUserNamespaces": False}, None)
        self.assertFalse(p.option(g, "allowUserNamespaces"))
        # enable = false in any entry turns the sandbox off for the group
        for by_id, by_pname in ((False, True), (True, False), (False, None)):
            p, g = self.plan({"enable": by_id}, {"enable": by_pname})
            p.check_group_policy(g)
            self.assertEqual(g.passthrough, "disabled")

    def test_app_id_override_is_pname_keyed(self):
        # `appId` renames the package's group: only the pname-keyed entry
        # can carry it (the app-ID key is what it would rename), so an
        # appId in an app-ID-keyed entry is never read (resolve_group)
        import inspect

        src = inspect.getsource(W.Plan.resolve_group)
        self.assertIn("ent = self.overrides.get(pname)", src)


# --------------------------------------------------------------------------
# 4. Validator anchoring: `$` also matches before a trailing newline


class ValidatorAnchoring(unittest.TestCase):
    def table(self):
        app_index = load_module("flatnix_app_index", "FLATNIX_APP_INDEX_PY", "modules/app-index.py")
        migrate = load_module("flatnix_migrate", "FLATNIX_MIGRATE_PY", "migrate/flatnix_migrate.py")
        store = "/nix/store/" + "a" * 32
        rx = lambda r: lambda s: r.match(s) is not None  # noqa: E731

        def dbus(s):
            try:
                C.verify_dbus_name(s)
                return True
            except C.ContextError:
                return False

        def talk(s):
            try:
                C.parse_finish_args(["--talk-name=" + s])
                return True
            except C.ContextError:
                return False

        return [
            ("context.verify_dbus_name", dbus, "org.a.b"),
            ("context --talk-name", talk, "org.a.b"),
            ("context.is_valid_app_id", C.is_valid_app_id, "org.example.App"),
            ("context.ENV_NAME_RE", rx(C.ENV_NAME_RE), "FOO_1"),
            ("wrapcli.NAME_RE", rx(WC.NAME_RE), "tool"),
            ("wrapcli.ENV_NAME_RE", rx(WC.ENV_NAME_RE), "FOO"),
            ("wrapcli.PROGRAM_RE", rx(WC.PROGRAM_RE), "prog"),
            ("wrapcli.REL_RE", rx(WC.REL_RE), "a.b"),
            ("wrap.STORE_PATH_RE", rx(W.STORE_PATH_RE), store + "-x"),
            ("wrap.LAUNCHER_RE", rx(W.LAUNCHER_RE), store + "-flatnix-run-1/bin/flatnix-run"),
            ("wrap.HELPER_NAME_RE", rx(W.HELPER_NAME_RE), "chrome-sandbox"),
            ("wrap.FIELD_CODE_RE", rx(W.FIELD_CODE_RE), "%U"),
            ("wrap.Plan.BIND_RE", rx(W.Plan.BIND_RE), "~/x"),
            ("units.unit_template_of", U.unit_template_of, "a@b.service"),
            ("exports._KEY_RE", rx(X._KEY_RE), "Name[de]"),
            ("app-index.is_valid_app_id", app_index.is_valid_app_id, "org.example.App"),
            ("migrate.APP_ID_RE", rx(migrate.APP_ID_RE), "org.example.App"),
        ]

    def test_trailing_newline_is_refused(self):
        for name, ok, valid in self.table():
            with self.subTest(name):
                self.assertTrue(ok(valid))
                self.assertFalse(ok(valid + "\n"))
                self.assertFalse(ok(valid + "\njunk"))

    def test_shell_quoting(self):
        # wrap._sq: the program paths written into wrapper scripts
        for s in ("/nix/store/x/bin/a", "a b", "it's", "x\n", "$HOME", "a\nb", "", "-", "\\"):
            with self.subTest(s=s):
                self.assertEqual(shlex.split(W._sq(s)), [s])


# --------------------------------------------------------------------------
# 5. g_shell_parse_argv and GKeyFile parity


def _glib_argv(s):
    try:
        return GLib.shell_parse_argv(s)[1]
    except GLib.Error:
        return None


def _py_argv(s):
    try:
        return K.parse_exec(s)
    except K.ExecParseError:
        return None


class ExecParseParity(unittest.TestCase):
    # (Exec value, argv or None for an error), as g_shell_parse_argv
    TABLE = [
        ("a\t#b c", ["a", "#b", "c"]),  # `#` after a tab is no comment
        ('x "a\\\nb"', ["x", "a\nb"]),  # backslash-newline inside "..." stays
        ("x a\\\nb", ["x", "ab"]),  # ... and goes outside quotes
        ("a #b c\nd", ["a", "d"]),  # a comment ends at the newline
        ("a\\ #b\nc", ["a c"]),  # after an escaped space: a comment too
        ("a#b", ["a#b"]),
        ("'a'#b", ["a#b"]),
        ("a \\\n", ["a"]),
        ('foo "a b" \'c d\' "x\\"y" %U # comment', ["foo", "a b", "c d", 'x"y', "%U"]),
        ('"a\\nb"', ["a\\nb"]),
        ("a '' \"\" b", ["a", "", "", "b"]),
        ("a #", None),  # GLib: ends in the comment state
        ("a\\", None),
        ("'a", None),
        ('"a\\"', None),
        ("", None),
        (" \t\n", None),
        ("#x", None),
    ]

    def test_table(self):
        for s, want in self.TABLE:
            with self.subTest(s=s):
                self.assertEqual(_py_argv(s), want)
                if GLib is not None:
                    self.assertEqual(_glib_argv(s), want)

    def test_glib_differential(self):
        need_glib(self)
        rnd = random.Random(20261217)
        alphabet = " \t\n'\"\\#$`a%;é"
        for _ in range(20000):
            s = "".join(rnd.choice(alphabet) for _ in range(rnd.randint(0, 12)))
            self.assertEqual(_py_argv(s), _glib_argv(s), repr(s))

    def test_join_exec_roundtrip(self):
        rnd = random.Random(42)
        alphabet = "ab %#\t\n'\"\\$`;&|<>~*?()=é@"
        for _ in range(5000):
            argv = [
                "".join(rnd.choice(alphabet) for _ in range(rnd.randint(0, 8)))
                for _ in range(rnd.randint(1, 5))
            ]
            joined = K.join_exec(argv)
            self.assertEqual(K.parse_exec(joined), argv, repr(argv))
            if GLib is not None:
                self.assertEqual(_glib_argv(joined), argv, repr(argv))
            # through the key file and back
            kf = K.KeyFile("[Desktop Entry]\n")
            kf.set("Desktop Entry", "Exec", joined)
            self.assertEqual(
                K.parse_exec(K.KeyFile(kf.to_text()).get("Desktop Entry", "Exec")), argv
            )


class KeyFileParity(unittest.TestCase):
    """KeyFile._split strips ASCII whitespace only (g_ascii_isspace), as
    GKeyFile and exports.parse_keyfile do."""

    def test_unicode_space_is_part_of_key_and_value(self):
        kf = K.KeyFile(
            "[Desktop Entry]\nExec=/good\n\u00a0Exec=/evil\nExec\u2028=/evil2\n\vExec=/e3\n"
            "Name=\u2003x\n \t\f Icon \t= \t i\n"
        )
        self.assertEqual(kf.get("Desktop Entry", "Exec"), "/good")
        self.assertEqual(kf.get("Desktop Entry", "Name"), "\u2003x")
        self.assertEqual(kf.get("Desktop Entry", "Icon"), "i")
        self.assertIn("\u00a0Exec", kf.keys("Desktop Entry"))
        self.assertIn("\vExec", kf.keys("Desktop Entry"))

    def test_glib_differential(self):
        need_glib(self)
        rnd = random.Random(7)
        pieces = [
            "Exec",
            "Name",
            "=",
            " ",
            "\t",
            "\u00a0",
            "\u2028",
            "\x1c",
            "\u3000",
            "x",
            "#",
            "\v",
            "\f",
        ]
        compared = 0
        for _ in range(8000):
            lines = []
            for _ in range(rnd.randint(1, 4)):
                lines.append("".join(rnd.choice(pieces) for _ in range(rnd.randint(1, 7))))
            text = "[G]\n" + "\n".join(lines) + "\n"
            g = GLib.KeyFile()
            try:
                g.load_from_data(text, len(text.encode()), GLib.KeyFileFlags.KEEP_COMMENTS)
            except GLib.Error:
                continue  # GKeyFile refuses the file: nothing reads it
            compared += 1
            kf = K.KeyFile(text)
            gkeys = g.get_keys("G")[0] if g.has_group("G") else []
            self.assertEqual(sorted(set(kf.keys("G"))), sorted(set(gkeys)), repr(text))
            for k in gkeys:
                self.assertEqual(kf.get_raw("G", k), g.get_value("G", k), repr(text))
        self.assertGreater(compared, 300)


# --------------------------------------------------------------------------
# 6/8. The shared parser vectors (Flatpak's tables and flatnix's)


class FlatpakVectors(unittest.TestCase):
    MODES = {
        "none": C.MODE_NONE,
        "read-only": C.MODE_RO,
        "read-write": C.MODE_RW,
        "create": C.MODE_CREATE,
    }

    @classmethod
    def setUpClass(cls):
        with open(VECTORS, encoding="utf-8") as f:
            cls.v = json.load(f)

    def test_filesystems(self):
        for inp, mode, fs in self.v["flatpak"]["filesystems"]:
            with self.subTest(inp):
                neg = inp.startswith("!")
                raw = inp[1:] if neg else inp
                self.assertEqual(C.parse_filesystem(raw, neg), (fs or raw, self.MODES[mode]))

    def test_not_filesystems(self):
        for inp, _code in self.v["flatpak"]["notFilesystems"]:
            with self.subTest(inp):
                neg = inp.startswith("!")
                with self.assertRaises(C.ContextError):
                    C.parse_filesystem(inp[1:] if neg else inp, neg)

    def test_usb(self):
        for q, ok, printed in self.v["flatpak"]["usbQueries"]:
            with self.subTest(q):
                if ok:
                    self.assertEqual(C.parse_usb_query(q), printed or q)
                else:
                    with self.assertRaises(C.ContextError):
                        C.parse_usb_query(q)
        for rule, ok, printed in self.v["flatpak"]["usbRules"]:
            # a rule alone is a query; a `dev` rule needs a vendor rule
            q = ("vnd:0000+" + rule) if rule.startswith("dev") else rule
            want = ("vnd:0000+" + (printed or rule)) if rule.startswith("dev") else printed or rule
            with self.subTest(rule):
                if ok:
                    self.assertEqual(C.parse_usb_query(q), want)
                else:
                    with self.assertRaises(C.ContextError):
                        C.parse_usb_query(q)

    def test_invalid_path_args_and_bus_policy(self):
        for a in self.v["flatpak"]["invalidPathArgs"]:
            with self.subTest(a):
                with self.assertRaisesRegex(C.ContextError, "Non-graphical character"):
                    C.parse_finish_args([a], refuse=False)
        ctx = C.parse_finish_args(self.v["flatpak"]["busPolicyArgs"])
        self.assertEqual(
            (ctx.session_bus, ctx.system_bus),
            (
                {
                    "org.example.Own": "own",
                    "org.example.Talk": "talk",
                    "org.example.NoTalk": "none",
                },
                {
                    "org.example.SystemOwn": "own",
                    "org.example.SystemTalk": "talk",
                    "org.example.SystemNoTalk": "none",
                },
            ),
        )

    def outcome(self, args, refuse):
        try:
            return "ok", C.parse_finish_args(args, refuse=refuse).profile_permissions()
        except C.ContextError:
            return "error", None

    def test_flatnix_rows(self):
        for row in self.v["flatnix"]["finishArgs"]:
            with self.subTest(row["args"]):
                got, perms = self.outcome(row["args"], refuse=False)
                self.assertEqual(got, row["flatnix"])
                got_o, _ = self.outcome(row["args"], refuse=True)
                self.assertEqual(got_o, row["override"])
                for k, v in (row.get("expect") or {}).items():
                    actual = perms["context"][k] if k in perms["context"] else perms[k]
                    self.assertEqual(actual, v)

    def test_lenient_suffix_is_read_write(self):
        # Flatpak's behaviour for an unknown suffix: a warning, read-write;
        # declarative overrides (strict) refuse it
        for suffix in ("RO", "rwx", "Ro", "read-only"):
            with self.subTest(suffix):
                self.assertEqual(C.parse_filesystem("~/x:" + suffix, False), ("~/x", C.MODE_RW))
                with self.assertRaises(C.ContextError):
                    C.parse_filesystem("~/x:" + suffix, False, strict=True)


# --------------------------------------------------------------------------
# 7. check_profile refusals and wrap-cli build errors


class CheckProfile(unittest.TestCase):
    def setUp(self):
        real = os.path.realpath(sys.executable)
        root = W.store_root(real)
        if not root or not W.STORE_PATH_RE.match(root):
            self.skipTest("the Python interpreter is not in /nix/store")
        self.root = root
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        d = self.tmp.name
        self.closure = os.path.join(d, "closure")
        with open(self.closure, "w") as f:
            f.write(root + "\n")
        self.filters = os.path.join(d, "filters")
        os.makedirs(self.filters)
        open(os.path.join(self.filters, "base.bpf"), "w").close()
        self.path = os.path.join(d, "p.json")

    def profile(self, **kw):
        p = {
            "schemaVersion": 1,
            "appId": "org.example.App",
            "storeClosure": self.closure,
            "command": {"default": [self.root + "/bin/x"], "path": [self.root + "/bin"]},
            "fhs": {"binSh": self.root + "/bin/sh", "usrBinEnv": self.root + "/bin/env"},
            "seccomp": {"filtersDir": self.filters},
            "permissions": {"context": {"sockets": ["wayland"], "filesystems": ["xdg-download"]}},
            "options": {"x11": "wayland-preferred"},
        }
        p.update(kw)
        return p

    def errors(self, prof):
        with open(self.path, "w") as f:
            json.dump(prof, f)
        return CLI.check_profile(self.path)

    def with_fs(self, fs):
        return self.profile(permissions={"context": {"sockets": [], "filesystems": [fs]}})

    def test_baseline_is_valid(self):
        self.assertEqual(self.errors(self.profile()), [])
        for fs in (
            "xdg-run/pipewire-0",
            "/run/media",
            "!home",
            "!host:reset",
            "~/x:ro",
            "/srv/a\\:b",
        ):
            self.assertEqual(self.errors(self.with_fs(fs)), [], fs)

    def test_refused_filesystems(self):
        for fs in (
            "xdg-run/.flatpak",
            "xdg-run/.flatpak-helper",
            "xdg-run/.dbus-proxy",
            "xdg-run/.flatnix",
            "xdg-run/flatpak-info",
            "xdg-run/.flatnix:ro",
            "xdg-run//.flatnix/x",
            "!xdg-run/.flatpak",
            "/run/user/1000/.flatnix",
            "/run/user/1000/.flatpak-helper/x:ro",
            "/run/user/1000/./.flatpak",
            "/var/run/user/1000/.dbus-proxy",
            "/run/user/1000",
            "/run",
        ):
            with self.subTest(fs):
                self.assertIn(f"refused filesystem {fs}", self.errors(self.with_fs(fs)))

    def test_invalid_filesystem(self):
        errs = self.errors(self.with_fs("bogus"))
        self.assertTrue(any(e.startswith("invalid filesystem 'bogus'") for e in errs), errs)

    def test_closure_and_other_refusals(self):
        other = "/nix/store/" + "b" * 32 + "-other"
        cases = {
            "command.default[0]": self.profile(command={"default": [other + "/bin/x"]}),
            "command.path entry": self.profile(
                command={"default": [self.root + "/bin/x"], "path": [other + "/bin"]}
            ),
            "fhs.binSh": self.profile(fhs={"binSh": other + "/sh", "usrBinEnv": self.root + "/e"}),
            "appId of a cli profile": self.profile(cli={"name": "git", "shell": self.root + "/sh"}),
            "cli.shell": self.profile(
                appId="org.flatnix.cli.git", cli={"name": "git", "shell": other + "/sh"}
            ),
            "has no base.bpf": self.profile(seccomp={"filtersDir": self.tmp.name}),
            "x11 = deny, but the profile grants X11": self.profile(
                options={"x11": "deny"},
                permissions={"context": {"sockets": ["x11"], "filesystems": []}},
            ),
            "invalid appId": self.profile(appId="org.example.App\n"),
        }
        for what, prof in cases.items():
            with self.subTest(what):
                errs = self.errors(prof)
                self.assertTrue(any(what in e for e in errs), errs)
        with open(self.closure, "w") as f:
            f.write(self.root + "\n" + self.root + "\n")
        self.assertIn("storeClosure is not sorted/unique", self.errors(self.profile()))
        with open(self.closure, "w") as f:
            f.write(self.root + "\n")
            f.write(self.root + "-x\n")
        errs = self.errors(self.profile())
        self.assertTrue(any("storeClosure: missing" in e for e in errs), errs)


class WrapCliErrors(unittest.TestCase):
    SHELL = "/nix/store/" + "s" * 32 + "-bash/bin/bash"

    def run_plan(self, **kw):
        spec = {
            "name": "t",
            "shell": self.SHELL,
            "cli": {},
            "launcher": "/run/flatnix-run",
            "wrapperShell": "/bin/sh",
            "fhs": {"binSh": self.SHELL, "usrBinEnv": self.SHELL},
            "profileDefaults": {
                "hostClosures": {},
                "seccomp": {"filtersDir": "/f"},
                "tools": {},
                "flatpakInfo": {},
            },
        }
        cli = kw.pop("cli", {})
        spec.update(kw)
        spec["cli"].update(cli)
        return WC.plan(spec, {W.store_root(self.SHELL): []})

    def test_baseline(self):
        r = self.run_plan(
            env={"A": "1"},
            envPassthrough=["MY_KEY"],
            cli={"binds": [{"src": "~/x", "mode": "rw"}]},
        )
        self.assertEqual(r["profile"]["appId"], "org.flatnix.cli.t")

    def test_errors_name_the_field(self):
        cases = [
            ("cli.t.binds", {"cli": {"binds": [{"src": "rel"}]}}),
            ("cli.t.binds", {"cli": {"binds": [{"src": "~/x", "dest": "/x\n"}]}}),
            ("cli.t.binds: mode 'rwx'", {"cli": {"binds": [{"src": "~/x", "mode": "rwx"}]}}),
            ("cli.t.env", {"env": {"A=B": "x"}}),
            ("cli.t.envPassthrough", {"envPassthrough": ["1A"]}),
            ("cli.t.envPassthrough", {"envPassthrough": ["A\n"]}),
            ("cli: invalid entry name", {"name": "t\n"}),
            ("cli.t.projectRootMarkers", {"cli": {"projectRootMarkers": ["a/b"]}}),
            ("cli.t.projectReadOnly", {"cli": {"projectReadOnly": ["../x"]}}),
            ("cli.t.projectDir", {"cli": {"projectDir": "rel"}}),
            ("cli.t.permissions", {"permissions": ["--filesystem=xdg-run/.flatnix"]}),
        ]
        for what, kw in cases:
            with self.subTest(what=what, kw=kw):
                with self.assertRaises(W.BuildError) as cm:
                    self.run_plan(**json.loads(json.dumps(kw)))
                self.assertIn(what, str(cm.exception))


# --------------------------------------------------------------------------
# 10. ELF parsing of hand-built and malformed images


def build_elf(cls, little, interp=True, needed=("libfoo.so.1",), runpath="/a:/b"):
    """A minimal ELF executable: PT_LOAD over the whole file, PT_DYNAMIC
    (DT_NEEDED, DT_RUNPATH, DT_STRTAB) and, last, PT_INTERP."""
    e = "<" if little else ">"
    ehsize, phentsize = (64, 56) if cls == 2 else (52, 32)
    phnum = 3 if interp else 2
    strtab = b"\0"
    offs = []
    for n in needed:
        offs.append(len(strtab))
        strtab += n.encode() + b"\0"
    rp_off = len(strtab)
    strtab += runpath.encode() + b"\0"
    interp_s = b"/nix/store/x-glibc/lib/ld-linux.so.2\0"
    ph_off = ehsize
    dyn_off = ph_off + phnum * phentsize
    dyn = [(1, o) for o in offs] + [(29, rp_off), (5, 0), (0, 0)]
    dsize = 16 if cls == 2 else 8
    str_off = dyn_off + len(dyn) * dsize
    dyn[-2] = (5, str_off)  # DT_STRTAB: a virtual address; vaddr == offset
    interp_off = str_off + len(strtab)
    total = interp_off + len(interp_s)
    if cls == 2:
        hdr = b"\x7fELF" + bytes([2, 1 if little else 2, 1, 0]) + bytes(8)
        hdr += struct.pack(
            e + "HHIQQQIHHHHHH", 2, 62, 1, 0, ph_off, 0, 0, ehsize, phentsize, phnum, 64, 0, 0
        )
        ph = lambda t, off, sz: struct.pack(e + "IIQQQQQQ", t, 4, off, off, off, sz, sz, 8)  # noqa: E731
        dynb = b"".join(struct.pack(e + "qQ", t, v) for t, v in dyn)
    else:
        hdr = b"\x7fELF" + bytes([1, 1 if little else 2, 1, 0]) + bytes(8)
        hdr += struct.pack(
            e + "HHIIIIIHHHHHH", 2, 3, 1, 0, ph_off, 0, 0, ehsize, phentsize, phnum, 40, 0, 0
        )
        ph = lambda t, off, sz: struct.pack(e + "IIIIIIII", t, off, off, off, sz, sz, 4, 4)  # noqa: E731
        dynb = b"".join(struct.pack(e + "iI", t, v) for t, v in dyn)
    phs = ph(1, 0, total) + ph(2, dyn_off, len(dynb))
    if interp:
        phs += ph(3, interp_off, len(interp_s))
    out = hdr + phs + dynb + strtab + interp_s
    assert len(out) == total, (len(out), total)
    return out


class ElfParsing(unittest.TestCase):
    VARIANTS = [(c, le) for c in (1, 2) for le in (True, False)]

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.n = 0

    def file(self, data):
        self.n += 1
        p = os.path.join(self.tmp.name, f"f{self.n}")
        with open(p, "wb") as f:
            f.write(data)
        return p

    def test_well_formed(self):
        for cls, le in self.VARIANTS:
            with self.subTest(cls=cls, le=le):
                b = build_elf(cls, le)
                self.assertEqual(D.parse_elf(b), (["libfoo.so.1"], ["/a", "/b"], None))
                p = self.file(b)
                self.assertEqual(D.elf_interp(p), "/nix/store/x-glibc/lib/ld-linux.so.2")
                self.assertTrue(G.is_program(p))
                lib = self.file(build_elf(cls, le, interp=False))
                self.assertFalse(G.is_program(lib))
                self.assertIsNone(D.elf_interp(lib))

    def all_quiet(self, data):
        """None of the readers raises; returns their results."""
        p = self.file(data)
        r = D.parse_elf(data)
        self.assertTrue(r is None or (isinstance(r, tuple) and len(r) == 3), r)
        return r, G.is_program(p), D.elf_interp(p), D.elf_imports(data, ("XOpenDisplay",))

    def test_truncated(self):
        for cls, le in self.VARIANTS:
            b = build_elf(cls, le)
            for k in range(128):
                with self.subTest(cls=cls, le=le, k=k):
                    r, prog, interp, imports = self.all_quiet(b[:k])
                    if k < 64:
                        self.assertIsNone(r)
                    self.assertFalse(prog)  # PT_INTERP lies past 128 bytes
                    self.assertIsNone(interp)
                    self.assertEqual(imports, [])

    def test_bad_header_fields(self):
        for cls, le in self.VARIANTS:
            e = "<" if le else ">"
            base = bytearray(build_elf(cls, le))
            ent_at, phoff_at, fmt = (0x36, 0x20, "Q") if cls == 2 else (0x2A, 0x1C, "I")
            for phentsize in (0, 1, 3, 0xFFFF):
                b = bytearray(base)
                struct.pack_into(e + "H", b, ent_at, phentsize)
                with self.subTest(cls=cls, le=le, phentsize=phentsize):
                    _r, prog, interp, _i = self.all_quiet(bytes(b))
                    self.assertFalse(prog)
                    self.assertIsNone(interp)
            for phnum in (0, 0xFFFF):
                b = bytearray(base)
                struct.pack_into(e + "H", b, ent_at + 2, phnum)
                with self.subTest(cls=cls, le=le, phnum=phnum):
                    self.all_quiet(bytes(b))
            for phoff in (2**31 - 1, 2 ** (64 if cls == 2 else 32) - 1):
                b = bytearray(base)
                struct.pack_into(e + fmt, b, phoff_at, phoff)
                with self.subTest(cls=cls, le=le, phoff=phoff):
                    _r, prog, interp, _i = self.all_quiet(bytes(b))
                    self.assertFalse(prog)
                    self.assertIsNone(interp)
            for bad_class in (0, 3, 255):
                b = bytearray(base)
                b[4] = bad_class
                with self.subTest(cls=cls, le=le, bad_class=bad_class):
                    r, prog, interp, _i = self.all_quiet(bytes(b))
                    self.assertIsNone(r)
                    self.assertFalse(prog)
                    self.assertIsNone(interp)

    def test_random_mutations(self):
        rnd = random.Random(1217)
        for cls, le in self.VARIANTS:
            base = build_elf(cls, le)
            for _ in range(300):
                b = bytearray(base)
                for _ in range(rnd.randint(1, 6)):
                    b[rnd.randrange(len(b))] = rnd.randrange(256)
                self.all_quiet(bytes(b))


# --------------------------------------------------------------------------
# 11. systemd unit readers: line continuations and comments as systemd
# reads them (units.unit_lines)


class UnitContinuations(unittest.TestCase):
    def test_session_binding(self):
        table = [
            ("[Install]\nWantedBy=graphical-session.target\n", "WantedBy=graphical-session.target"),
            (
                "[Install]\nWantedBy=default.target \\\n  graphical-session.target\n",
                "WantedBy=graphical-session.target",
            ),
            (
                "[Install]\nWantedBy=a \\\n# comment\n graphical-session.target\n",
                "WantedBy=graphical-session.target",
            ),
            ("[Unit]\nPartOf=\\\ngraphical-session.target\n", "PartOf=graphical-session.target"),
            (
                "[Install]\nWantedBy=a\\\\\ngraphical-session.target\n",
                None,
            ),  # escaped: no continuation
            ("[Install]\n# WantedBy=graphical-session.target\n", None),
            ("[Service]\nWantedBy=graphical-session.target\n", None),
            (
                "[Install]\r\nWantedBy=graphical-session.target\r\n",
                "WantedBy=graphical-session.target",
            ),
        ]
        for text, want in table:
            with self.subTest(text=text):
                self.assertEqual(D.unit_session_binding(text), want)

    def test_socket_activation_and_bus_name(self):
        self.assertTrue(
            D.unit_socket_activated("x.service", "[Unit]\nRequires=a \\\n %N.socket\n", set())
        )
        self.assertTrue(
            D.unit_socket_activated("x.service", "[Unit]\nBindsTo=\\\nx.socket\n", set())
        )
        self.assertFalse(
            D.unit_socket_activated("x.service", "[Unit]\nRequires=a\\\\\n%N.socket\n", set())
        )
        self.assertEqual(D.unit_bus_name("[Service]\nBusName=\\\norg.example.X\n"), "org.example.X")
        self.assertEqual(D.unit_bus_name("[Service]\nType=dbus\\\nBusName=org.example.X\n"), None)


if __name__ == "__main__":
    unittest.main(verbosity=2)
