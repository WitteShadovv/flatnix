# SPDX-License-Identifier: GPL-3.0-or-later
#
# Unit and CLI tests for flatnix-migrate (stdlib unittest).
#   python3 -I -B migrate/tests/test_migrate.py <path to migrate/>
#
# Everything happens below a temporary directory: a fake home, and a fake
# store holding the app index and the profiles.

import contextlib
import errno
import io
import json
import os
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

MIGRATE_DIR = (
    sys.argv.pop(1) if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), "..")
)
sys.path.insert(0, MIGRATE_DIR)
SCRIPT = os.path.join(MIGRATE_DIR, "flatnix_migrate.py")

import flatnix_migrate as M  # noqa: E402

USER = M.current_user()


def profile(app_id, pname, bins=(), filesystems=(), persistent=()):
    return {
        "schemaVersion": 1,
        "appId": app_id,
        "match": {"package": {"name": f"{pname}-1.0", "pname": pname}},
        "command": {"binaries": {b: f"/nix/store/x-{pname}/bin/{b}" for b in bins}},
        "permissions": {
            "context": {"filesystems": list(filesystems), "persistent": list(persistent)}
        },
    }


class Env(unittest.TestCase):
    """A fake home and store; `apps` and `user_apps` are written as the app
    index (/etc/flatnix/apps.json's schema)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = os.path.realpath(self.tmp.name)
        self.home = os.path.join(root, "home")
        self.store = os.path.join(root, "store")
        os.makedirs(self.home)
        os.makedirs(self.store)
        self.write_index(
            {
                "org.example.Editor": profile("org.example.Editor", "editor", ["editor"]),
                "org.example.Viewer": profile(
                    "org.example.Viewer", "viewer", ["viewer", "shared-tool"]
                ),
                "org.example.Other": profile("org.example.Other", "other", ["shared-tool"]),
                "org.example.Persist": profile(
                    "org.example.Persist", "persist", persistent=[".persist-dir"]
                ),
                "org.example.Home": profile(
                    "org.example.Home", "homeapp", filesystems=["home"], persistent=[".h"]
                ),
                "org.example.Granted": profile(
                    "org.example.Granted", "granted", filesystems=["xdg-config/granted:ro"]
                ),
            }
        )
        self.env = mock.patch.dict(os.environ, {"HOME": self.home}, clear=False)
        self.env.start()
        self.addCleanup(self.env.stop)
        for v in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"):
            os.environ.pop(v, None)

    def write_index(self, apps, user_apps=None, name="apps.json"):
        section = {}
        for app_id, prof in apps.items():
            p = os.path.join(self.store, f"{app_id}.profile.json")
            with open(p, "w") as f:
                json.dump(prof, f)
            section[app_id] = p
        users = {}
        for app_id, prof in (user_apps or {}).items():
            p = os.path.join(self.store, f"user-{app_id}.profile.json")
            with open(p, "w") as f:
                json.dump(prof, f)
            users[app_id] = p
        idx = {"schemaVersion": 1, "apps": section, "users": {USER: users} if users else {}}
        self.index = os.path.join(self.store, name)
        with open(self.index, "w") as f:
            json.dump(idx, f)
        self.config = {"indexes": [self.index], "storeDir": self.store}
        self.config_file = os.path.join(self.tmp.name, "config.json")
        with open(self.config_file, "w") as f:
            json.dump(self.config, f)

    def h(self, rel):
        return os.path.join(self.home, rel)

    def mk(self, rel, text="x", mode=0o644):
        p = self.h(rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, "w") as f:
            f.write(text)
        os.chmod(p, mode)
        return p

    def read(self, rel):
        with open(self.h(rel)) as f:
            return f.read()

    def run_main(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = M.main(["--config", self.config_file, *args])
        return rc, out.getvalue(), err.getvalue()

    def app_dir(self, app_id="org.example.Editor"):
        return self.h(f".var/app/{app_id}")


class Resolve(Env):
    def test_by_app_id_package_and_program(self):
        for name in ("org.example.Viewer", "viewer", "viewer-1.0"):
            self.assertEqual(
                M.resolve_app(name, self.config, self.home).app_id, "org.example.Viewer"
            )

    def test_ambiguous_and_unknown(self):
        with self.assertRaisesRegex(M.MigrateError, "more than one app"):
            M.resolve_app("shared-tool", self.config, self.home)
        with self.assertRaisesRegex(M.MigrateError, "no installed flatnix app"):
            M.resolve_app("nothing", self.config, self.home)
        # an unindexed app ID only with an existing directory
        with self.assertRaisesRegex(M.MigrateError, "no installed flatnix app"):
            M.resolve_app("org.example.Gone", self.config, self.home)
        os.makedirs(self.h(".var/app/org.example.Gone"))
        with contextlib.redirect_stderr(io.StringIO()):
            app = M.resolve_app("org.example.Gone", self.config, self.home)
        self.assertIsNone(app.profile)

    def test_index_must_be_in_the_store(self):
        outside = os.path.join(self.tmp.name, "apps.json")
        os.rename(self.index, outside)
        self.config["indexes"] = [outside]
        err = io.StringIO()
        with contextlib.redirect_stderr(err), self.assertRaises(M.MigrateError):
            M.resolve_app("editor", self.config, self.home)
        self.assertIn("is not a file in", err.getvalue())
        # a link in the store to it does not count either
        os.symlink(outside, self.index)
        self.config["indexes"] = [self.index]
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(M.MigrateError):
            M.resolve_app("editor", self.config, self.home)

    def test_profile_must_match_its_app_id(self):
        self.write_index({"org.example.Editor": profile("org.example.Liar", "editor", ["editor"])})
        with self.assertRaisesRegex(M.MigrateError, "cannot be read"):
            M.resolve_app("org.example.Editor", self.config, self.home)

    def test_user_section_first_and_ambiguous_null(self):
        self.write_index(
            {"org.example.Sys": profile("org.example.Sys", "tool", ["tool"])},
            user_apps={"org.example.Mine": profile("org.example.Mine", "tool", ["tool"])},
        )
        with self.assertRaisesRegex(M.MigrateError, "more than one app"):
            M.resolve_app("tool", self.config, self.home)
        with open(self.index) as f:
            idx = json.load(f)
        idx["apps"]["org.example.Sys"] = None
        with open(self.index, "w") as f:
            json.dump(idx, f)
        self.assertEqual(M.resolve_app("tool", self.config, self.home).app_id, "org.example.Mine")
        with self.assertRaisesRegex(M.MigrateError, "more than one package"):
            M.resolve_app("org.example.Sys", self.config, self.home)

    def test_list(self):
        rc, out, _ = self.run_main("--list")
        self.assertEqual(rc, 0)
        self.assertIn("org.example.Viewer", out)
        self.assertIn("shared-tool viewer viewer-1.0", out)


# A stand-in for nix-instantiate: a recipe's "launch.nix" is JSON here, the
# answer for it. Every call is noted, with its environment and directory.
FAKE_NIX = """#!{python} -IB
import json, os, re, sys
with open({log!r}, "a") as f:
    f.write(json.dumps([sys.argv[1:], dict(os.environ), os.getcwd()]) + "\\n")
for expr in sys.argv[sys.argv.index("-E") + 1 :]:
    try:
        with open(re.match('let f = "([^"]+)"; ', expr)[1]) as f:
            print(json.dumps(json.load(f)))
    except FileNotFoundError:
        print("null")
    except ValueError:
        sys.exit("error:\\n  at x\\n\\n  error: syntax error, unexpected end of file")
"""


class DeferredApps(Env):
    """Apps that a launcher fetches and sandboxes at their first start: the
    list of the modules, a recipe in the store and what Nix says about it."""

    def setUp(self):
        super().setUp()
        self.n = 0
        self.log = os.path.join(self.tmp.name, "nix.log")
        self.nix = os.path.join(self.tmp.name, "nix-instantiate")
        with open(self.nix, "w") as f:
            f.write(FAKE_NIX.format(python=sys.executable, log=self.log))
        os.chmod(self.nix, 0o755)
        self.mk(".config/reader/settings")

    def store_path(self, name):
        self.n += 1
        return os.path.join(self.store, f"{self.n:032d}-{name}")

    def deferred(self, pname, program=None, app_id=None, started=None, **more):
        """An entry of the list. `started`: the profile of the wrapper that
        its first start made."""
        recipe, launch, out, doc = (
            self.store_path(f"{pname}{x}") for x in ("-recipe", "-launch", "", "-doc")
        )
        os.mkdir(recipe)
        with open(f"{recipe}/launch.nix", "w") as f:
            json.dump({"launch": launch, "wrapper": [doc, out]}, f)
        if started is not None:
            os.makedirs(f"{out}/share/flatnix")
            os.mkdir(launch)
            with open(f"{launch}/app-id", "w") as f:
                f.write(started["appId"])
            with open(f"{out}/share/flatnix/{started['appId']}.profile.json", "w") as f:
                json.dump(started, f)
        return {
            "name": pname,
            "package": {"name": f"{pname}-2.0", "pname": pname},
            "program": program,
            "appId": app_id,
            "recipe": recipe,
            "sandbox": self.store_path(f"{pname}-sandbox"),
            **more,
        }

    def write_deferred(self, apps, users=None, path=None):
        path = path or os.path.join(self.store, "deferred-apps.json")
        with open(path, "w") as f:
            json.dump({"schemaVersion": 1, "apps": apps, "users": users or {}}, f)
        self.config.update(deferred=[path], nixInstantiate=self.nix)
        with open(self.config_file, "w") as f:
            json.dump(self.config, f)

    def calls(self):
        if not os.path.exists(self.log):
            return []
        with open(self.log) as f:
            return [json.loads(line) for line in f]

    def reader(self, **more):
        return profile("org.example.Reader", "reader", ["reader", "reader-tool"], **more)

    def test_started_app_by_every_name(self):
        self.write_deferred(
            [self.deferred("reader", "reader", started=self.reader(), name="my-reader")]
        )
        for name in ("org.example.Reader", "reader", "reader-2.0", "reader-tool", "my-reader"):
            with self.subTest(name):
                rc, _out, err = self.run_main("--yes", "--force", name, self.h(".config/reader"))
                self.assertEqual((rc, err), (0, ""))
                self.assertEqual(
                    self.read(".var/app/org.example.Reader/config/reader/settings"), "x"
                )

    def test_started_app_has_the_checks_of_its_profile(self):
        self.mk(".reader/x")
        self.mk(".kept/x")
        started = self.reader(filesystems=["xdg-config/reader"], persistent=[".kept"])
        self.write_deferred([self.deferred("reader", started=started)])
        for name in ("org.example.Reader", "reader"):
            rc, _, err = self.run_main("-n", name, self.h(".config/reader"))
            self.assertEqual(rc, 1)
            self.assertIn("is granted xdg-config/reader", err)
            rc, _, err = self.run_main("-n", name, self.h(".reader"))
            self.assertEqual(rc, 1)
            self.assertIn("does not see ~/.reader", err)
            rc, out, _ = self.run_main("-n", name, self.h(".kept"))
            self.assertEqual(rc, 0)
            self.assertIn("-> ~/.var/app/org.example.Reader/.kept", out)

    def test_not_started_yet(self):
        """Every name that evaluation knows, also with a directory of that ID."""
        self.write_deferred([self.deferred("reader", "read", "org.example.Reader")])
        os.makedirs(self.app_dir("org.example.Reader"))
        for name in ("org.example.Reader", "reader", "reader-2.0", "read"):
            with self.subTest(name):
                rc, out, err = self.run_main("--yes", name, self.h(".config/reader"))
                self.assertEqual((rc, out), (1, ""))
                self.assertIn("reader has no flatnix sandbox on this machine yet", err)
                self.assertIn("Start the app once, close it and run this command again", err)
                self.assertNotIn("installed", err)
        self.assertEqual(os.listdir(self.app_dir("org.example.Reader")), [])

    def test_unknown_name_next_to_apps_that_have_not_started(self):
        self.write_deferred([self.deferred("reader"), self.deferred("player")])
        rc, _, err = self.run_main("-n", "org.example.Reader", self.h(".config/reader"))
        self.assertEqual(rc, 1)
        self.assertIn("not all their names are known: player, reader.", err)
        self.assertIn("start it once", err)
        self.assertNotIn("no installed", err)
        # without its profile, as for every app ID that no index has
        os.makedirs(self.app_dir("org.example.Reader"))
        rc, _out, err = self.run_main("-n", "org.example.Reader", self.h(".config/reader"))
        self.assertEqual(rc, 0)
        self.assertIn("without its profile", err)
        self.assertIn("start it once first to have its profile: player, reader", err)

    def test_nothing_unstarted_keeps_the_old_message(self):
        self.write_deferred([self.deferred("reader", started=self.reader())])
        rc, _, err = self.run_main("-n", "nothing", self.h(".config/reader"))
        self.assertEqual(rc, 1)
        self.assertIn("no installed flatnix app is called nothing", err)

    def test_list(self):
        self.write_deferred(
            [
                self.deferred("reader", started=self.reader()),
                self.deferred("player", "play", "org.example.Player"),
                self.deferred("editor", app_id="org.example.Editor"),  # installed as well
                self.deferred("painter"),
            ]
        )
        rc, out, err = self.run_main("--list")
        self.assertEqual((rc, err), (0, ""))
        lines = [" ".join(x.split()) for x in out.splitlines()]
        self.assertIn("org.example.Editor editor editor-1.0", lines)
        self.assertEqual(sum("org.example.Editor" in x for x in lines), 1)
        self.assertIn("org.example.Reader reader reader-1.0 reader-2.0 reader-tool", lines)
        self.assertEqual(
            lines[-2:],
            [
                "org.example.Player play player player-2.0 (not started yet)",
                "- painter painter-2.0 (not started yet)",
            ],
        )

    def test_list_with_deferred_apps_only(self):
        self.write_index({})
        self.write_deferred([self.deferred("painter")])
        rc, out, _ = self.run_main("--list")
        self.assertEqual(rc, 0)
        self.assertEqual(out.split(), "- painter painter-2.0 (not started yet)".split())

    def test_nix_only_evaluates_and_only_when_needed(self):
        self.write_deferred([self.deferred("reader"), self.deferred("player")])
        # an installed app by its ID needs no answer
        self.assertEqual(self.run_main("-n", "org.example.Editor", self.mk("x"))[0], 1)
        self.assertEqual(self.calls(), [])
        more = {
            "NIX_CONFIG": "plugin-files = /x",
            "NIX_CONF_DIR": "/x",
            "NIX_PATH": "/x",
            "NIX_USER_CONF_FILES": "/x",
        }
        with mock.patch.dict(os.environ, more):
            self.run_main("--list")
        ((args, env, cwd),) = self.calls()  # one call for all
        self.assertEqual(args[:3], ["--eval", "--strict", "--json"])
        for option in (
            "substitute",
            "allow-import-from-derivation",
            "pure-eval",
            "restrict-eval",
        ):
            i = args.index(option)
            self.assertEqual((args[i - 1], args[i + 1]), ("--option", "false"))
        self.assertNotIn("--read-write-mode", args)
        for name in ("NIX_CONFIG", "NIX_CONF_DIR", "NIX_PATH"):
            self.assertNotIn(name, env)
        self.assertEqual(env["NIX_USER_CONF_FILES"], "/dev/null")
        # one that exists, wherever flatnix-migrate runs
        self.assertEqual(cwd, "/")

    def test_a_recipe_nix_cannot_evaluate_hides_no_other(self):
        broken = self.deferred("broken")
        with open(broken["recipe"] + "/launch.nix", "w") as f:
            f.write("{")
        old, gone = self.deferred("old"), self.deferred("gone")
        with open(old["recipe"] + "/launch.nix", "w") as f:
            json.dump({"launch": "/x", "wrapper": None}, f)
        os.unlink(gone["recipe"] + "/launch.nix")
        self.write_deferred([old, gone, broken, self.deferred("reader", started=self.reader())])
        rc, out, err = self.run_main("--list")
        self.assertEqual(rc, 0)
        self.assertIn("org.example.Reader", out)
        for name in ("broken", "old", "gone"):
            self.assertRegex(out, rf"{name} {name}-2.0 \(not found\)")
        self.assertIn("the flatnix sandbox of broken cannot be found: error: syntax error", err)
        self.assertIn("of old cannot be found: its recipe names no wrapper", err)
        self.assertIn("of gone cannot be found: its recipe has no launch.nix", err)
        # only the refused one costs a second run, for those behind it
        self.assertEqual(len(self.calls()), 2)
        # it is not told to start the app: that would not help
        rc, _, err = self.run_main("-n", "broken", self.h(".config/reader"))
        self.assertEqual(rc, 1)
        self.assertIn("cannot be found", err)
        self.assertNotIn("Start the app", err)

    def test_more_answers_than_recipes(self):
        with open(self.nix, "w") as f:
            f.write("#!/bin/sh\necho null; echo null; exit 1\n")
        self.write_deferred([self.deferred("reader")])
        rc, out, err = self.run_main("--list")
        self.assertEqual(rc, 0)
        self.assertIn("reader reader-2.0 (not found)", out)
        self.assertIn("gave an unexpected answer", err)

    def test_without_nix(self):
        self.write_deferred([self.deferred("reader", started=self.reader())])
        self.config["nixInstantiate"] = os.path.join(self.tmp.name, "missing")
        with open(self.config_file, "w") as f:
            json.dump(self.config, f)
        rc, _, err = self.run_main("-n", "reader", self.h(".config/reader"))
        self.assertEqual(rc, 1)
        self.assertIn("No such file or directory", err)
        # installed apps do not need it
        self.mk(".config/editor/x")
        self.assertEqual(self.run_main("-n", "editor", self.h(".config/editor"))[0], 0)

    def test_answers_and_files_outside_the_store_do_not_count(self):
        planted = os.path.join(self.home, "planted")
        os.makedirs(planted)
        entry = self.deferred("reader", started=self.reader())
        with open(entry["recipe"] + "/launch.nix") as f:
            real = json.load(f)
        for answer in (
            {**real, "launch": planted},
            {**real, "wrapper": [planted]},
            {**real, "wrapper": "x"},
            {"launch": real["launch"]},
        ):
            with self.subTest(answer), open(entry["recipe"] + "/launch.nix", "w") as f:
                json.dump(answer, f)
                f.flush()
                self.write_deferred([entry])
                rc, _, err = self.run_main("-n", "reader", self.h(".config/reader"))
                self.assertEqual(rc, 1)
                self.assertIn("cannot be found", err)
        # a recipe, and the list itself
        os.unlink(self.log)
        self.write_deferred([{**entry, "recipe": f'{planted}" ]; x = [ "'}])
        self.assertNotIn("reader", self.run_main("--list")[1])
        self.write_deferred([entry], path=os.path.join(planted, "deferred-apps.json"))
        rc, out, err = self.run_main("--list")
        self.assertNotIn("reader", out)
        self.assertIn("is not a file in", err)
        self.assertEqual(self.calls(), [])

    def test_profile_of_another_app_is_refused(self):
        entry = self.deferred("reader", started=self.reader())
        with open(entry["recipe"] + "/launch.nix") as f:
            launch = json.load(f)["launch"]
        with open(f"{launch}/app-id", "w") as f:
            f.write("org.example.Liar")
        self.write_deferred([entry])
        rc, _, err = self.run_main("-n", "reader", self.h(".config/reader"))
        self.assertEqual(rc, 1)
        self.assertIn("no profile of org.example.Liar", err)

    def test_names_of_several_apps(self):
        # an installed app with a program of that name, and one not started
        self.write_deferred([self.deferred("shared-tool"), self.deferred("viewer")])
        rc, _, err = self.run_main("-n", "shared-tool", self.h(".config/reader"))
        self.assertEqual(rc, 1)
        self.assertIn("shared-tool (not started yet)", err)
        # the launcher of an app that is also installed
        rc, _, err = self.run_main("-n", "viewer", self.h(".config/reader"))
        self.assertEqual((rc, err), (0, ""))
        # two that have not started
        self.write_deferred([self.deferred("a", "same"), self.deferred("b", "same")])
        rc, _, err = self.run_main("-n", "same", self.h(".config/reader"))
        self.assertEqual(rc, 1)
        self.assertIn("same names more than one app: a, b. Give the package name", err)

    def test_sections(self):
        """The user's apps before the system's, nobody else's, one app ID per
        list, and an installed app before a deferred one."""
        mine = self.reader(persistent=[".mine"])
        self.write_deferred(
            [
                self.deferred("reader", started=self.reader()),
                self.deferred("editor", started=profile("org.example.Editor", "other-editor")),
                self.deferred("twin", started=profile("org.example.Twin", "twin")),
                self.deferred("twin", started=profile("org.example.Twin", "twin")),
            ],
            {USER: [self.deferred("reader", started=mine)], "nobody-else": [self.deferred("x")]},
        )
        app = M.resolve_app("org.example.Reader", self.config, self.home)
        self.assertEqual(app.persistent(), [".mine"])
        app = M.resolve_app("org.example.Editor", self.config, self.home)
        self.assertEqual(app.profile["match"]["package"]["pname"], "editor")
        with self.assertRaisesRegex(M.MigrateError, "different sandboxes"):
            M.resolve_app("org.example.Twin", self.config, self.home)
        self.assertNotIn("x-2.0", self.run_main("--list")[1])

    def test_the_users_own_app_that_has_not_started_decides(self):
        """Not the system's one with other settings, whatever ID evaluation
        expects, and also if Nix refuses the user's own."""
        app_id = "org.example.Reader"
        system = self.deferred("reader", None, app_id, started=self.reader())
        for expected, broken in ((app_id, False), (None, False), (app_id, True)):
            own = self.deferred("reader", "read", expected)
            if broken:
                with open(own["recipe"] + "/launch.nix", "w") as f:
                    f.write("{")
            self.write_deferred([system], {USER: [own]})
            why = "cannot be found" if broken else "Start the app once"
            for name in (app_id, "reader", "read"):
                with self.subTest(name, expected=expected, broken=broken):
                    with self.assertRaisesRegex(M.MigrateError, why):
                        M.resolve_app(name, self.config, self.home)
            self.assertEqual(self.run_main("--list")[1].count("reader"), 2)  # one row

    def test_two_launchers_of_one_package(self):
        """One app if they start the same sandbox, refused if not. It makes
        no difference which of them has started."""
        app_id = "org.example.Reader"
        for expected in (app_id, None):
            for started in ((), (0,), (1,), (0, 1)):
                a, b = (
                    self.deferred(
                        "reader",
                        program,
                        expected,
                        started=self.reader() if i in started else None,
                    )
                    for i, program in enumerate(("one", "two"))
                )
                with self.subTest(expected=expected, started=started):
                    self.write_deferred([a, {**b, "sandbox": a["sandbox"]}])
                    for name in ("reader", "one", "two"):
                        if started:
                            app = M.resolve_app(name, self.config, self.home)
                            self.assertEqual(app.app_id, app_id)
                        else:
                            with self.assertRaisesRegex(M.MigrateError, "Start the app once"):
                                M.resolve_app(name, self.config, self.home)
                    for one, two in ((a, b), ({**a, "sandbox": None}, {**b, "sandbox": None})):
                        self.write_deferred([one, two])
                        for name in ("reader", "one", "two"):
                            with self.assertRaisesRegex(M.MigrateError, "different sandboxes"):
                                M.resolve_app(name, self.config, self.home)


class Mapping(Env):
    def dest(self, path, app="editor", to=None):
        a = M.resolve_app(app, self.config, self.home)
        return M.destination(M.source_path(path), a, self.home, os.environ, to)

    def test_xdg_defaults(self):
        self.assertEqual(self.dest(self.h(".config/editor")), "config/editor")
        self.assertEqual(self.dest(self.h(".config/editor/sub/f.ini")), "config/editor/sub/f.ini")
        self.assertEqual(self.dest(self.h(".local/share/editor")), "data/editor")
        self.assertEqual(self.dest(self.h(".cache/editor")), "cache/editor")
        self.assertEqual(self.dest(self.h(".local/state/editor")), ".local/state/editor")
        # a trailing slash names the same directory
        self.assertEqual(self.dest(self.h(".config/editor") + "/"), "config/editor")

    def test_xdg_variables(self):
        os.environ["XDG_CONFIG_HOME"] = self.h("cfg")
        self.assertEqual(self.dest(self.h("cfg/editor")), "config/editor")
        with self.assertRaisesRegex(M.MigrateError, "persist"):
            self.dest(self.h(".config/editor"))
        # relative values are ignored (XDG Base Directory spec)
        os.environ["XDG_CONFIG_HOME"] = "cfg"
        self.assertEqual(self.dest(self.h(".config/editor")), "config/editor")

    def test_links_in_the_source_path_are_resolved_but_not_the_last(self):
        os.makedirs(self.h("real-config/editor"))
        os.symlink("real-config", self.h(".config"))
        self.assertEqual(self.dest(self.h(".config/editor")), "config/editor")

    def test_refusals(self):
        with self.assertRaisesRegex(M.MigrateError, "not the directory itself"):
            self.dest(self.h(".config"))
        with self.assertRaisesRegex(M.MigrateError, "does not see"):
            self.dest(self.h(".editorrc"))
        with self.assertRaisesRegex(M.MigrateError, "not in your home"):
            self.dest("/etc/editor")
        with self.assertRaisesRegex(M.MigrateError, r"~/\.var"):
            self.dest(self.h(".var/app/org.example.Other/config/x"))
        with self.assertRaisesRegex(M.MigrateError, "'..'"):
            self.dest(self.h(".config/../.config/editor"))
        # granted xdg-config/<x>: the app uses the host directory itself
        with self.assertRaisesRegex(M.MigrateError, "granted xdg-config/granted"):
            self.dest(self.h(".config/granted/sub"), app="granted")
        self.assertEqual(self.dest(self.h(".config/other"), app="granted"), "config/other")

    def test_persist(self):
        self.assertEqual(self.dest(self.h(".persist-dir/a"), app="persist"), ".persist-dir/a")
        with self.assertRaisesRegex(M.MigrateError, "does not see"):
            self.dest(self.h(".persist-dirx"), app="persist")
        # with home access persist= is not applied (flatnix-run, as Flatpak)
        with self.assertRaisesRegex(M.MigrateError, "access to your home"):
            self.dest(self.h(".h"), app="homeapp")

    def test_persist_spellings(self):
        """What the launcher binds for --persist=., ./x and x/."""
        for persist, src, want in (
            (".", ".steam-like/a", ".steam-like/a"),
            ("./", "Games/x", "Games/x"),
            ("./.kept", ".kept/a", ".kept/a"),
            (".kept/", ".kept", ".kept"),
            (".kept//sub", ".kept/sub/a", ".kept/sub/a"),
        ):
            with self.subTest(persist):
                app = M.App("org.example.A", profile("org.example.A", "a", persistent=[persist]))
                got = M.destination(self.h(src), app, self.home, os.environ, None)
                self.assertEqual(got, want)
        for persist in (".kept/..", "..", ".kept"):
            with self.subTest(persist), self.assertRaisesRegex(M.MigrateError, "persist"):
                app = M.App("org.example.A", profile("org.example.A", "a", persistent=[persist]))
                M.destination(self.h("other"), app, self.home, os.environ, None)

    def test_persisted_home_with_a_granted_directory(self):
        """A home directory that is granted is the host's, also below a
        persisted one."""
        app = M.App(
            "org.example.A",
            profile(
                "org.example.A",
                "a",
                filesystems=["~/Games/a:create", "!~/other"],
                persistent=["."],
            ),
        )

        def dest(rel):
            return M.destination(self.h(rel), app, self.home, os.environ, None)

        for rel in ("Games/a", "Games/a/b"):
            with self.assertRaisesRegex(M.MigrateError, "nothing to copy"):
                dest(rel)
        self.assertEqual(dest("Games/ab"), "Games/ab")
        self.assertEqual(dest("other"), "other")

    def test_to(self):
        self.assertEqual(self.dest("/etc/editor", to="config/editor"), "config/editor")
        for bad in ("/abs", "../x", "a/../b", "a//b", ""):
            with self.assertRaisesRegex(M.MigrateError, "--to"):
                self.dest("/etc/editor", to=bad)


class Copy(Env):
    def setUp(self):
        super().setUp()
        self.mk(".config/editor/settings.ini", "[a]\nb=1\n", 0o600)
        self.mk(".config/editor/themes/dark.css", "dark", 0o644)
        self.mk(".config/editor/run.sh", "#!/bin/sh\n", 0o755)
        os.symlink("themes/dark.css", self.h(".config/editor/current.css"))
        os.symlink("/etc/passwd", self.h(".config/editor/abs-link"))
        os.symlink("../../.ssh", self.h(".config/editor/themes/escape"))
        os.utime(self.h(".config/editor/settings.ini"), (1_000_000, 1_000_000))
        os.mkfifo(self.h(".config/editor/fifo"))

    def test_dry_run_copies_nothing(self):
        rc, out, _ = self.run_main("-n", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 0, out)
        self.assertIn("org.example.Editor", out)
        self.assertIn("-> ~/.var/app/org.example.Editor/config/editor", out)
        self.assertIn("(3 files, 2 directories, 3 symbolic links", out)
        self.assertIn("dry run: nothing copied", out)
        self.assertIn("abs-link -> /etc/passwd points outside", out)
        self.assertIn("escape -> ../../.ssh points outside", out)
        self.assertNotIn("current.css -> ", out)
        self.assertIn("skipped: ~/.config/editor/fifo", out)
        self.assertFalse(os.path.exists(self.h(".var")))

    def test_copy(self):
        rc, out, err = self.run_main("-y", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 0, out + err)
        d = self.app_dir() + "/config/editor"
        self.assertEqual(self.read(d + "/settings.ini"), "[a]\nb=1\n")
        self.assertEqual(stat.S_IMODE(os.stat(d + "/settings.ini").st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(os.stat(d + "/run.sh").st_mode), 0o755)
        self.assertEqual(os.stat(d + "/settings.ini").st_mtime, 1_000_000)
        # links are links, with their targets unchanged
        self.assertEqual(os.readlink(d + "/current.css"), "themes/dark.css")
        self.assertEqual(os.readlink(d + "/abs-link"), "/etc/passwd")
        self.assertEqual(os.readlink(d + "/themes/escape"), "../../.ssh")
        self.assertFalse(os.path.lexists(d + "/fifo"))
        # the per-app directories as flatnix-run makes them
        for sub in ("", "/config"):
            self.assertEqual(stat.S_IMODE(os.stat(self.app_dir() + sub).st_mode), 0o755)
        # the host copy is untouched (copied, not moved)
        self.assertEqual(self.read(".config/editor/settings.ini"), "[a]\nb=1\n")

    def test_names_a_terminal_or_the_locale_cannot_show(self):
        """The plan and the messages escape control characters and bytes
        that are not text."""
        src = self.h(".config/editor")
        os.makedirs(src, exist_ok=True)
        old = self.app_dir() + "/config/editor"
        os.makedirs(old, exist_ok=True)
        for name in (b"caf\xe9", b"a\x1b[2Kb", b"c\rd\ne"):
            for d in (src, old):
                with open(os.path.join(os.fsencode(d), name), "w"):
                    pass
        os.symlink("/x\x1b]0;t\x07", src + "/link")
        env = {**os.environ, "PYTHONIOENCODING": "utf-8:strict"}
        for args in (["-n"], ["-y"]):
            r = subprocess.run(
                [sys.executable, "-B", SCRIPT, "--config", self.config_file, *args, "editor", src],
                env=env,
                capture_output=True,
            )
            out = r.stdout.decode()
            self.assertEqual(r.returncode, 1, r.stderr)
            self.assertNotIn(b"Traceback", r.stderr)
            for want in (r"caf\xe9 (--force", r"a\x1b[2Kb (--force", r"c\rd\ne (--force"):
                self.assertIn(want, out)
            self.assertIn(r"-> /x\x1b]0;t\x07 points outside", out)
            self.assertNotRegex(out, r"[\x00-\x09\x0b-\x1f\x7f]")
        self.assertEqual(M.shown("a b/\u00e9\u4e2d"), "a b/\u00e9\u4e2d")
        rc, _out, err = self.run_main("-n", "editor", self.h("no\x1bne"))
        self.assertEqual(rc, 1)
        self.assertNotIn("\x1b", err)

    def test_existing_files_need_force(self):
        self.mk(".var/app/org.example.Editor/config/editor/settings.ini", "app's own")
        rc, out, err = self.run_main("-y", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 1)
        self.assertIn("EXISTS: ~/.var/app/org.example.Editor/config/editor/settings.ini", out)
        self.assertIn("Nothing copied", err)
        d = self.app_dir() + "/config/editor"
        self.assertEqual(self.read(d + "/settings.ini"), "app's own")
        self.assertFalse(os.path.exists(d + "/run.sh"), "copied in part")
        rc, out, _ = self.run_main("-n", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 1)
        rc, out, err = self.run_main("-y", "--force", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 0, out + err)
        self.assertIn("replace: ~/.var/app/org.example.Editor/config/editor/settings.ini", out)
        self.assertEqual(self.read(d + "/settings.ini"), "[a]\nb=1\n")

    def test_directory_in_the_way(self):
        os.makedirs(self.app_dir() + "/config/editor/settings.ini")
        rc, out, _ = self.run_main("-y", "--force", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 1)
        self.assertIn("BLOCKED", out)
        self.assertFalse(os.path.exists(self.app_dir() + "/config/editor/run.sh"))

    def test_planted_links_in_the_app_directory_are_not_followed(self):
        victim = self.mk("victim/settings.ini", "host data")
        os.makedirs(self.app_dir())
        # a link where a directory of the destination goes
        os.symlink(self.h("victim"), self.app_dir() + "/config")
        rc, _, err = self.run_main("-y", "--force", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 1)
        self.assertIn("not a directory", err)
        self.assertEqual(self.read(victim), "host data")
        self.assertEqual(os.listdir(self.h("victim")), ["settings.ini"])
        # a link where a file goes: replaced by the file (with --force), its
        # target untouched
        os.unlink(self.app_dir() + "/config")
        os.makedirs(self.app_dir() + "/config/editor")
        os.symlink(victim, self.app_dir() + "/config/editor/settings.ini")
        rc, out, _ = self.run_main("-y", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 1)
        self.assertIn("EXISTS", out)
        rc, out, err = self.run_main("-y", "--force", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 0, out + err)
        self.assertEqual(self.read(victim), "host data")
        p = self.app_dir() + "/config/editor/settings.ini"
        self.assertFalse(os.path.islink(p))
        self.assertEqual(self.read(p), "[a]\nb=1\n")
        # a link where a directory of the copied tree goes: replaced too
        os.unlink(self.app_dir() + "/config/editor/settings.ini")
        shutil.rmtree(self.app_dir() + "/config/editor/themes")
        os.symlink(self.h("victim"), self.app_dir() + "/config/editor/themes")
        rc, out, err = self.run_main("-y", "--force", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 0, out + err)
        self.assertEqual(os.listdir(self.h("victim")), ["settings.ini"])
        self.assertFalse(os.path.islink(self.app_dir() + "/config/editor/themes"))

    def test_top_level_link_is_copied_as_a_link(self):
        os.makedirs(self.h("dotfiles/viewer"))
        os.symlink(self.h("dotfiles/viewer"), self.h(".config/viewer"))
        rc, out, err = self.run_main("-y", "viewer", self.h(".config/viewer"))
        self.assertEqual(rc, 0, out + err)
        self.assertIn("points outside what is copied", out)
        p = self.app_dir("org.example.Viewer") + "/config/viewer"
        self.assertEqual(os.readlink(p), self.h("dotfiles/viewer"))
        # --to copies what it points to
        os.unlink(p)
        self.mk("dotfiles/viewer/v.conf", "v")
        rc, out, err = self.run_main(
            "-y", "--to", "config/viewer", "viewer", self.h("dotfiles/viewer")
        )
        self.assertEqual(rc, 0, out + err)
        self.assertEqual(self.read(p + "/v.conf"), "v")

    def test_several_paths_and_overlaps(self):
        self.mk(".local/share/editor/db", "db")
        rc, out, err = self.run_main(
            "-y", "editor", self.h(".config/editor"), self.h(".local/share/editor")
        )
        self.assertEqual(rc, 0, out + err)
        self.assertEqual(self.read(self.app_dir() + "/data/editor/db"), "db")
        rc, _, err = self.run_main(
            "-n", "editor", self.h(".config/editor"), self.h(".config/editor/themes")
        )
        self.assertEqual(rc, 1)
        self.assertIn("overlap", err)

    def test_source_parent_swapped_for_a_link_is_refused(self):
        # the source's directories are resolved when the plan is made; one
        # swapped for a link afterwards (by whoever can write there) is not
        # followed when the copy opens them
        self.mk("victim/editor/secret", "host data")
        job = M.Job(M.source_path(self.h(".config/editor")), "config/editor")
        os.rename(self.h(".config"), self.h("config-moved"))
        os.symlink(self.h("victim"), self.h(".config"))
        with self.assertRaises(M.MigrateError) as cm:
            job.run(self.home, "org.example.Editor", False, False)
        self.assertIn("changed while copying", str(cm.exception))
        self.assertFalse(os.path.lexists(self.app_dir() + "/config/editor/secret"))

    def test_open_resolved_dir(self):
        fd = M.open_resolved_dir(self.home)
        try:
            self.assertEqual(os.fstat(fd).st_ino, os.stat(self.home).st_ino)
        finally:
            os.close(fd)
        os.symlink(self.home, self.home + "/link")
        with self.assertRaises(M.MigrateError):
            M.open_resolved_dir(self.home + "/link")
        # a directory on the way that can be entered, but not listed
        up = self.home + "/up"
        os.makedirs(up + "/in")
        os.chmod(up, 0o311)
        try:
            fd = M.open_resolved_dir(up + "/in")
            self.assertEqual(os.listdir(fd), [])
            os.close(fd)
        finally:
            os.chmod(up, 0o755)
        os.close(M.open_resolved_dir("/"))

    def test_source_containing_the_app_dir(self):
        rc, _, err = self.run_main("-n", "--to", "config/x", "editor", self.home)
        self.assertEqual(rc, 1)
        self.assertIn("contains or is inside", err)

    def test_full_disk_leaves_no_unfinished_file(self):
        """The unfinished file is removed, and the message names it."""
        dst = "~/.var/app/org.example.Editor/config/editor/run.sh"
        real_write, n = os.write, []

        def write(fd, data):
            if n:
                raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))
            n.append(1)
            return real_write(fd, data[:3])

        d = self.app_dir() + "/config/editor"
        src = self.h(".config/editor")
        for args in ((), ("--force",)):
            n.clear()
            with mock.patch.object(os, "write", write):
                rc, _, err = self.run_main("-y", *args, "editor", src)
            self.assertEqual(rc, 1)
            self.assertIn(f"{dst}: No space left on device", err)
            self.assertIn("What was copied until then stays", err)
            # what was copied before it stays
            self.assertEqual(sorted(os.listdir(d))[:2], ["abs-link", "current.css"])
            left = [f for f in os.listdir(d) if f.startswith(".flatnix-migrate-")]
            self.assertEqual(left, [])
            if not args:
                self.assertNotIn("run.sh", os.listdir(d))
                self.mk(d + "/run.sh", "app's own")
        self.assertEqual(self.read(d + "/run.sh"), "app's own")

    @unittest.skipIf(os.getuid() == 0, "root can read everything")
    def test_unreadable_sources_are_in_the_plan(self):
        secret = self.h(".config/editor/themes/dark.css")
        closed = self.h(".config/editor/closed")
        os.mkdir(closed)
        os.chmod(secret, 0)
        os.chmod(closed, 0)
        self.addCleanup(os.chmod, closed, 0o700)
        for args in (("-n",), ("-y",)):
            rc, out, err = self.run_main(*args, "editor", self.h(".config/editor"))
            self.assertEqual(rc, 1)
            for p in ("themes/dark.css", "closed"):
                self.assertIn(f"UNREADABLE: ~/.config/editor/{p} (Permission denied)", out)
            self.assertIn("othing copied", out + err)
            self.assertFalse(os.path.exists(self.h(".var")))
        os.chmod(secret, 0o600)
        os.chmod(closed, 0o700)
        rc, out, err = self.run_main("-y", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 0, out + err)

    @unittest.skipIf(os.getuid() == 0, "root can write everywhere")
    def test_errors_name_the_whole_path(self):
        os.mkdir(self.h(".var"), 0o500)
        rc, _, err = self.run_main("-y", "editor", self.h(".config/editor"))
        self.assertEqual(rc, 1)
        self.assertIn("flatnix-migrate: ~/.var/app: Permission denied", err)

    def test_the_data_directory_may_be_behind_a_link(self):
        """~/.var or ~/.var/app as a link to another disk, as flatnix-run
        follows it. Below it no link is followed."""
        src = self.h(".config/editor")
        for link, made in ((".var", ""), (".var", "app"), (".var/app", "")):
            with self.subTest(link=link, made=made):
                disk = os.path.join(self.tmp.name, "disk", link, made or "-")
                os.makedirs(os.path.join(disk, made))
                if "/" in link:
                    os.mkdir(self.h(".var"))
                os.symlink(disk, self.h(link))
                app = os.path.join(disk, "" if link == ".var/app" else "app", "org.example.Editor")
                rc, out, err = self.run_main("-y", "editor", src)
                self.assertEqual(rc, 0, out + err)
                self.assertEqual(self.read(app + "/config/editor/run.sh"), "#!/bin/sh\n")
                self.assertIn("-> ~/.var/app/org.example.Editor/config/editor", out)
                # the app's directory is found through the link
                rc, _, err = self.run_main("-n", "--to", "config/x", "editor", disk)
                self.assertEqual(rc, 1)
                self.assertIn("contains or is inside", err)
                rc, out, err = self.run_main("-y", "--from-app-id", "org.example.Editor", "viewer")
                self.assertEqual(rc, 0, out + err)
                # a link of the app's own directory is still refused
                shutil.rmtree(app)
                os.symlink(self.h("dir"), app)
                os.makedirs(self.h("dir"), exist_ok=True)
                rc, _, err = self.run_main("-y", "editor", src)
                self.assertEqual(rc, 1)
                self.assertIn("not a directory", err)
                self.assertEqual(os.listdir(self.h("dir")), [])
                os.unlink(self.h(link))
        # a link to nothing
        os.symlink(self.h("gone"), self.h(".var/app"))
        rc, _, err = self.run_main("-y", "editor", src)
        self.assertEqual(rc, 1)
        self.assertIn("~/.var/app exists and is not a directory", err)

    def test_missing_source(self):
        rc, _, err = self.run_main("-n", "editor", self.h(".config/nothing"))
        self.assertEqual(rc, 1)
        self.assertIn("does not exist", err)


class FromAppId(Env):
    """--from-app-id OLD: the app's directory under an earlier app ID (an ID
    that changed between flatnix versions, docs/updates.md) is copied into
    its directory under the current one, entry by entry."""

    def setUp(self):
        super().setUp()
        self.mk(".var/app/org.old.Editor/config/editor/settings.ini", "old", 0o600)
        self.mk(".var/app/org.old.Editor/data/editor/db", "db")
        self.mk(".var/app/org.old.Editor/.mozilla/x", "persisted")
        os.symlink("/etc/passwd", self.h(".var/app/org.old.Editor/config/link"))

    def test_plan_then_copy(self):
        rc, out, err = self.run_main("-n", "--from-app-id", "org.old.Editor", "editor")
        self.assertEqual(rc, 0, out + err)
        self.assertIn("copy ~/.var/app/org.old.Editor/config", out)
        self.assertIn("-> ~/.var/app/org.example.Editor/config", out)
        self.assertIn("-> ~/.var/app/org.example.Editor/.mozilla", out)
        self.assertFalse(os.path.exists(self.app_dir()))
        rc, out, err = self.run_main("-y", "--from-app-id", "org.old.Editor", "editor")
        self.assertEqual(rc, 0, out + err)
        d = self.app_dir()
        self.assertEqual(self.read(d + "/config/editor/settings.ini"), "old")
        self.assertEqual(stat.S_IMODE(os.stat(d + "/config/editor/settings.ini").st_mode), 0o600)
        self.assertEqual(self.read(d + "/data/editor/db"), "db")
        self.assertEqual(self.read(d + "/.mozilla/x"), "persisted")
        self.assertEqual(os.readlink(d + "/config/link"), "/etc/passwd")
        # copied, not moved
        self.assertEqual(self.read(".var/app/org.old.Editor/config/editor/settings.ini"), "old")

    def test_files_the_new_id_already_has_need_force(self):
        self.mk(".var/app/org.example.Editor/config/editor/settings.ini", "new")
        rc, out, err = self.run_main("-y", "--from-app-id", "org.old.Editor", "editor")
        self.assertEqual(rc, 1, out + err)
        self.assertIn("EXISTS: ~/.var/app/org.example.Editor/config/editor/settings.ini", out)
        self.assertEqual(self.read(".var/app/org.example.Editor/config/editor/settings.ini"), "new")
        self.assertFalse(os.path.exists(self.app_dir() + "/data"), "copied in part")
        rc, out, err = self.run_main("-y", "-f", "--from-app-id", "org.old.Editor", "editor")
        self.assertEqual(rc, 0, out + err)
        self.assertEqual(self.read(".var/app/org.example.Editor/config/editor/settings.ini"), "old")

    def test_refusals(self):
        for old, want in (
            ("org.example.Editor", "is the app's current ID"),
            ("org.missing.App", "~/.var/app/org.missing.App does not exist"),
        ):
            rc, _out, err = self.run_main("-n", "--from-app-id", old, "editor")
            self.assertEqual(rc, 1, old)
            self.assertIn(want, err, old)
        os.makedirs(self.h(".var/app/org.empty.App"))
        rc, _, err = self.run_main("-n", "--from-app-id", "org.empty.App", "editor")
        self.assertEqual(rc, 1)
        self.assertIn("is empty", err)
        # a link in place of the old directory is not followed
        os.makedirs(self.h("elsewhere/config"))
        os.symlink(self.h("elsewhere"), self.h(".var/app/org.linked.App"))
        rc, _, err = self.run_main("-n", "--from-app-id", "org.linked.App", "editor")
        self.assertEqual(rc, 1)
        self.assertIn("is not a directory", err)
        # not an app ID, PATHs or --to: a bad command line
        for args in (
            ("--from-app-id", "../x", "editor"),
            ("--from-app-id", "org.old.Editor", "editor", self.h("x")),
            ("--from-app-id", "org.old.Editor", "--to", "config", "editor"),
        ):
            with self.assertRaises(SystemExit) as cm, contextlib.redirect_stderr(io.StringIO()):
                self.run_main(*args)
            self.assertEqual(cm.exception.code, M.EXIT_USAGE, args)


class Races(Env):
    """What the copy does when the source or the destination changes
    between the plan and the copy (or during it): it stops with an error
    and writes nothing through what was swapped in. The swaps happen
    through hooks at the exact step (no timing)."""

    APP = "org.example.Editor"

    def setUp(self):
        super().setUp()
        self.mk(".config/editor/a", "host a")
        self.mk("victim/file", "victim data")
        os.makedirs(self.h("victim/dir"))

    def job(self, rel=".config/editor", dest="config/editor"):
        return M.Job(M.source_path(self.h(rel)), dest)

    def run_hooked(self, job, before_copy_file=None, before_open=None, target=None):
        """job.run (not dry) with a Copier whose copy_file first calls
        before_copy_file(src_fd, name, dst_fd, dst_name), and whose
        open_dir of `target` calls before_open(parent_fd, name) right after
        its lstat check."""

        class Hooked(M.Copier):
            def copy_file(self, src_fd, name, dst_fd, dst_name, *rest):
                if before_copy_file:
                    before_copy_file(src_fd, name, dst_fd, dst_name)
                return super().copy_file(src_fd, name, dst_fd, dst_name, *rest)

            def open_dir(self, parent_fd, name, mode, disp, infra=False):
                if before_open is None or name != target or self.dry:
                    return super().open_dir(parent_fd, name, mode, disp, infra)
                real = M.lstat_at

                def lstat_then_swap(fd, n):
                    st = real(fd, n)
                    if n == target:
                        before_open(fd, n)
                    return st

                with mock.patch.object(M, "lstat_at", lstat_then_swap):
                    return super().open_dir(parent_fd, name, mode, disp, infra)

        with mock.patch.object(M, "Copier", Hooked):
            return job.run(self.home, self.APP, False, False)

    def test_source_swapped_for_a_link(self):
        def swap(src_fd, name, _dst_fd, _dst_name):
            os.unlink(name, dir_fd=src_fd)
            os.symlink(self.h("victim/file"), name, dir_fd=src_fd)

        with self.assertRaises(M.MigrateError) as cm:
            self.run_hooked(self.job(), before_copy_file=swap)
        self.assertIn("changed while copying", str(cm.exception))
        self.assertFalse(os.path.lexists(self.app_dir() + "/config/editor/a"))

    def test_source_swapped_for_another_file(self):
        self.mk("other", "other data")

        def swap(src_fd, name, _dst_fd, _dst_name):
            os.rename(self.h("other"), name, dst_dir_fd=src_fd)

        with self.assertRaises(M.MigrateError) as cm:
            self.run_hooked(self.job(), before_copy_file=swap)
        self.assertIn("changed while copying", str(cm.exception))
        self.assertFalse(os.path.lexists(self.app_dir() + "/config/editor/a"))

    def test_source_removed(self):
        def gone(src_fd, name, _dst_fd, _dst_name):
            os.unlink(name, dir_fd=src_fd)

        with self.assertRaises(M.MigrateError) as cm:
            self.run_hooked(self.job(), before_copy_file=gone)
        self.assertIn("changed while copying", str(cm.exception))

    def test_destination_appears_after_the_plan(self):
        job = self.job()
        plan = job.run(self.home, self.APP, False, True)
        self.assertEqual((plan.conflicts, plan.blocked), ([], []))
        self.mk(".var/app/org.example.Editor/config/editor/a", "app data")
        with self.assertRaises(M.MigrateError) as cm:
            job.run(self.home, self.APP, False, False)
        self.assertIn("appeared while copying", str(cm.exception))
        self.assertEqual(self.read(".var/app/org.example.Editor/config/editor/a"), "app data")

    def test_destination_link_planted_during_the_copy(self):
        # between the check and the create: O_EXCL | O_NOFOLLOW refuses it
        def plant(_src_fd, _name, dst_fd, dst_name):
            os.symlink(self.h("victim/file"), dst_name, dir_fd=dst_fd)

        with self.assertRaisesRegex(M.MigrateError, "/editor/a: File exists"):
            self.run_hooked(self.job(), before_copy_file=plant)
        self.assertTrue(os.path.islink(self.app_dir() + "/config/editor/a"))
        self.assertEqual(self.read("victim/file"), "victim data")

    def test_destination_dir_turned_into_a_link(self):
        os.makedirs(self.app_dir() + "/config/editor")

        def swap(parent_fd, name):
            os.rename(name, "moved", src_dir_fd=parent_fd, dst_dir_fd=parent_fd)
            os.symlink(self.h("victim/dir"), name, dir_fd=parent_fd)

        with self.assertRaises(M.MigrateError) as cm:
            self.run_hooked(self.job(), before_open=swap, target="editor")
        self.assertIn("changed into a non-directory", str(cm.exception))
        self.assertEqual(os.listdir(self.h("victim/dir")), [])

    def test_source_path_refuses_the_root(self):
        for arg in ("/", "//", "///", "/.", "//./", ""):
            with self.subTest(arg=arg):
                with self.assertRaises(M.MigrateError):
                    M.source_path(arg)
        with self.assertRaises(M.MigrateError):
            M.source_path(self.h("a/../b"))


class Cli(Env):
    """The script as a program: without a terminal it only prints the plan."""

    def cli(self, *args):
        return subprocess.run(
            [sys.executable, "-I", "-B", SCRIPT, "--config", self.config_file, *args],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            env={"HOME": self.home, "PATH": os.environ.get("PATH", "")},
            check=False,
        )

    def test_default_is_a_plan(self):
        self.mk(".config/editor/a", "a")
        r = self.cli("editor", self.h(".config/editor"))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("no terminal to ask", r.stdout)
        self.assertFalse(os.path.exists(self.h(".var")))
        r = self.cli("--yes", "org.example.Editor", self.h(".config/editor"))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.read(".var/app/org.example.Editor/config/editor/a"), "a")

    def test_interrupted_at_the_prompt(self):
        self.mk(".config/editor/a", "a")
        ours, theirs = os.openpty()
        self.addCleanup(os.close, ours)
        p = subprocess.Popen(
            [sys.executable, "-I", "-B", SCRIPT, "--config", self.config_file]
            + ["editor", self.h(".config/editor")],
            stdin=theirs,
            stdout=theirs,
            stderr=subprocess.PIPE,
            env={"HOME": self.home},
        )
        os.close(theirs)
        out = b""
        while b"[y/N]" not in out:
            out += os.read(ours, 4096)
        # A signal between the prompt and the read is only seen after the read,
        # so a slow machine can need a second one, as a person would press it.
        for _ in range(12):
            p.send_signal(signal.SIGINT)
            try:
                _, err = p.communicate(timeout=5)
                break
            except subprocess.TimeoutExpired:
                continue
        else:
            p.kill()
            self.fail("still waits at the prompt")
        self.assertEqual((p.returncode, err), (130, b""))
        self.assertIn(b"nothing copied", os.read(ours, 4096))
        self.assertFalse(os.path.exists(self.h(".var")))

    def test_closed_or_full_stdout(self):
        self.mk(".config/editor/a", "a")
        cmd = [sys.executable, "-I", "-B", SCRIPT, "--config", self.config_file]
        for args in (["--list"], ["--version"], ["-y", "editor", self.h(".config/editor")]):
            r, w = os.pipe()
            os.close(r)
            p = subprocess.run(cmd + args, stdout=w, stderr=subprocess.PIPE, env=os.environ)
            os.close(w)
            # quietly, as the flatnix command
            self.assertEqual((p.returncode, p.stderr), (141, b""), args)
            with open("/dev/full", "w") as full:
                p = subprocess.run(cmd + args, stdout=full, stderr=subprocess.PIPE, env=os.environ)
            self.assertEqual(p.returncode, 1, args)
            self.assertEqual(
                p.stderr, b"flatnix-migrate: cannot write the output: No space left on device\n"
            )
        # the plan could not be shown, so nothing was copied
        self.assertFalse(os.path.exists(self.h(".var")))

    def test_usage_errors(self):
        # a bad command line exits 125 (as flatnix-run and flatnix-shell)
        for args in (
            (),
            ("-n", "-y", "editor", "x"),
            ("--to", "config/x", "editor", "a", "b"),
            ("--no-such-option",),
        ):
            r = self.cli(*args)
            self.assertEqual(r.returncode, M.EXIT_USAGE, args)
            self.assertIn("usage: flatnix-migrate", r.stderr, args)
            self.assertEqual(r.stdout, "", args)
        r = self.cli("-n", "nothing", self.h("x"))
        self.assertEqual(r.returncode, 1)
        self.assertIn("flatnix-migrate --list", r.stderr)

    def test_help_and_version(self):
        r = self.cli("--help")
        self.assertEqual((r.returncode, r.stderr), (0, ""))
        self.assertIn("usage: flatnix-migrate", r.stdout)
        self.assertIn("125 bad command line", " ".join(r.stdout.split()))
        r = self.cli("--version")
        self.assertEqual(
            (r.returncode, r.stdout, r.stderr), (0, f"flatnix-migrate {M.VERSION}\n", "")
        )

    def test_no_index(self):
        """No index file at all: flatnix is not enabled or not activated."""
        os.unlink(self.index)
        want = (
            f"flatnix-migrate: no app index at {self.index}: is security.flatnix enabled"
            " and the configuration activated?\n"
        )
        r = self.cli("--list")
        self.assertEqual((r.returncode, r.stdout, r.stderr), (1, "", want))
        r = self.cli("-n", "editor", self.h(".config/editor"))
        self.assertEqual((r.returncode, r.stderr), (1, want))

    def test_empty_index(self):
        """An index without apps is not an error."""
        self.write_index({})
        r = self.cli("--list")
        self.assertEqual((r.returncode, r.stderr), (0, ""))
        self.assertEqual(r.stdout, f"no flatnix apps found in {self.index}\n")


if __name__ == "__main__":
    unittest.main(verbosity=2)
