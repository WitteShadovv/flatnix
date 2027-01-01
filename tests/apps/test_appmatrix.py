# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests of the app matrix's pure parts (no network, no Nix, no VM):
the JSON schemas, stderr signatures, the xdg-dbus-proxy log parser, the
build gate on recorded dry runs, shard packing, pixels, filesystem grants,
the profile checks on a fake wrapper, the sandbox verdicts, the result
verdicts, the comparison with a baseline run, and the host command
(scripts/app-matrix: the Flathub ranking, the app table, the planner, the
host-side steps of a run and the report) with Nix and Flathub replaced by
fakes.

  python3 -I -B tests/apps/test_appmatrix.py      (just unit-apps)

testdata/ holds recorded inputs: `nix build --dry-run` of five apps'
wrappers with `nix derivation show` of what they would build (reduced to
the fields the gate reads), a real xdg-dbus-proxy --log capture and a real
flatnix-permissions-diff --json output (testdata/README.md).
"""

import contextlib
import copy
import datetime
import io
import json
import os
import sys
import tempfile
import unittest
import unittest.mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import minischema  # noqa: E402
from appmatrix import (  # noqa: E402
    cli,
    common,
    confinement,
    diag,
    disk,
    expected,
    flathub,
    flatpakbus,
    gate,
    mapping,
    prepare,
    profilecheck,
    report,
    sandbox,
    shards,
    testedapps,
)
from appmatrix import result as R  # noqa: E402

DATA = os.path.join(HERE, "testdata")
EXAMPLES = os.path.join(DATA, "examples")


def data(name: str) -> str:
    with open(os.path.join(DATA, name), encoding="utf-8") as f:
        return f.read()


def schema(name: str) -> dict:
    return common.load_json(os.path.join(HERE, f"{name}.schema.json"))


def example(name: str) -> dict:
    return common.load_json(os.path.join(EXAMPLES, f"{name}.json"))


def ppm(w: int, h: int, pixel) -> bytes:
    rows = bytearray()
    for y in range(h):
        for x in range(w):
            rows += bytes(pixel(x, y))
    return f"P6\n# test\n{w} {h}\n255\n".encode() + bytes(rows)


# ------------------------------------------------------------------ schemas


class SchemaTest(unittest.TestCase):
    def valid(self, doc, name):
        self.assertEqual(minischema.errors(doc, schema(name)), [], name)

    def invalid(self, doc, name, needle):
        errs = minischema.errors(doc, schema(name))
        self.assertTrue(any(needle in e for e in errs), f"{name}: {needle!r} not in {errs}")

    def test_examples(self):
        for name in ("popular", "apps", "plan", "result"):
            self.valid(example(name), name)

    def test_apps_rows(self):
        doc = example("apps")
        bad = copy.deepcopy(doc)
        bad["apps"]["org.winehq.Wine"].pop("why")
        self.invalid(bad, "apps", "oneOf")
        bad = copy.deepcopy(doc)
        bad["apps"]["org.gnome.Calculator"].pop("why")
        self.invalid(bad, "apps", "'why' is required")
        bad = copy.deepcopy(doc)
        bad["apps"]["com.valvesoftware.Steam"]["hints"]["windowTimeout"] = 600
        self.invalid(bad, "apps", "600 > 180")
        bad = copy.deepcopy(doc)
        bad["apps"]["org.mozilla.firefox"]["skip"] = "build-budget-exceeded"
        self.invalid(bad, "apps", "is not one of")
        bad = copy.deepcopy(doc)
        bad["apps"]["org.mozilla.firefox"]["colour"] = "red"
        self.invalid(bad, "apps", "unknown property 'colour'")

    def test_plan_entries(self):
        doc = example("plan")
        bad = copy.deepcopy(doc)
        bad["apps"][1].pop("reason")
        self.invalid(bad, "plan", "'reason' is required")
        bad = copy.deepcopy(doc)
        bad["apps"][0].pop("wrapperDrv")
        self.invalid(bad, "plan", "'wrapperDrv' is required")
        bad = copy.deepcopy(doc)
        bad["allowBuild"] = "some"
        self.invalid(bad, "plan", "is not one of")

    def test_popular_entries(self):
        doc = example("popular")
        bad = copy.deepcopy(doc)
        bad["apps"][0]["appId"] = "firefox"
        self.invalid(bad, "popular", "does not match")
        bad = copy.deepcopy(doc)
        bad["fetchedAt"] = "yesterday"
        self.invalid(bad, "popular", "does not match")

    def test_enums_match_the_code(self):
        res = schema("result")["properties"]
        cats = set(res["category"]["enum"]) - {None}
        self.assertEqual(
            cats, set(common.FAIL_CATEGORIES) | set(common.SKIP_REASONS) | {common.ERROR_CATEGORY}
        )
        kinds = set(res["warnings"]["items"]["properties"]["kind"]["enum"])
        self.assertEqual(kinds, set(common.WARNING_KINDS))
        self.assertEqual(set(res["status"]["enum"]), set(common.STATUSES))
        self.assertEqual(
            schema("apps")["$defs"]["row"]["properties"]["skip"]["enum"],
            list(common.CURATED_SKIPS),
        )
        self.assertEqual(
            schema("plan")["$defs"]["app"]["properties"]["skip"]["enum"],
            list(common.SKIP_REASONS),
        )
        self.assertEqual(
            schema("plan")["properties"]["allowBuild"]["enum"], list(common.ALLOW_BUILD)
        )

    def test_results_the_code_writes_are_valid(self):
        planned = {"appId": "org.example.App", "attr": "app", "mapping": "guess", "rank": 3}
        r = R.finalize(R.new(planned))
        self.valid(r, "result")
        f = R.new(planned)
        R.fail(f, "window", "no window within 60 s")
        R.warn(f, "stderr", signature="gtk-critical", count=2, sample="x")
        f["cause"] = "environment"
        f["attempts"] = 1
        self.valid(R.finalize(f), "result")
        self.valid(R.skip(R.new(planned), "not-in-binary-cache", "would build x"), "result")
        self.valid(R.error(R.new(planned), "harness: boom"), "result")
        ok = R.finalize(R.new(planned))
        ok["attempts"] = 1
        self.valid(R.merge_retry(f, ok), "result")
        merged = report.merge([f, ok], {"flatnix": "x"})
        for app in merged["apps"]:
            self.valid(app, "result")

    def test_unknown_result_category(self):
        r = R.finalize(R.new({"appId": "a.b.C"}))
        r["category"] = "timeout"
        self.invalid(r, "result", "is not one of")


# --------------------------------------------------------------- signatures


class SignatureTest(unittest.TestCase):
    # one real-looking line per signature; each must match its own line
    SAMPLES = {
        "python-traceback": "Traceback (most recent call last):",
        "gtk-critical": "(app:12): Gtk-CRITICAL **: 12:00:00.000: gtk_widget_show: assertion",
        "glib-critical": "(app:12): GLib-CRITICAL **: 12:00:00.000: g_variant_new: assertion",
        "gobject-critical": "(app:12): GLib-GObject-CRITICAL **: 12:00: g_object_ref: assertion",
        "gio-critical": "(app:12): GLib-GIO-CRITICAL **: 12:00: g_dbus_connection_call",
        "qt-platform-plugin": 'qt.qpa.plugin: Could not load the Qt platform plugin "wayland"',
        "qt-failed-to-start": "This application failed to start because no Qt platform plugin",
        "qt-fatal": "qt.qpa.wayland: Fatal error: no wl_shm",
        "segfault": "Segmentation fault (core dumped)",
        "core-dumped": "Aborted (core dumped)",
        "cxx-terminate": "terminate called after throwing an instance of 'std::runtime_error'",
        "rust-panic": "thread 'main' panicked at src/main.rs:3:5:",
        "java-exception": 'Exception in thread "main" java.lang.NullPointerException',
        "chromium-fatal": "[12:12:1217/120000.000000:FATAL:gpu_data_manager_impl.cc(415)] boom",
        "chromium-gpu-unusable": "GPU process isn't usable. Goodbye.",
        "missing-library": "app: error while loading shared libraries: libfoo.so.1",
        "no-display": "Gtk-WARNING **: cannot open display: :0",
        "wayland-protocol-error": "wl_display@1: error 1: invalid object 7",
        "bwrap": "bwrap: Can't find source path /x: No such file or directory",
        "flatnix-run": "flatnix-run: profile not found",
        "sdl-init": "Unable to initialize SDL: x11 not available",
    }

    def sigs(self):
        return diag.load_signatures(common.load_json(os.path.join(HERE, "signatures.json")))

    def test_every_signature_has_a_sample_and_matches_it(self):
        sigs = self.sigs()
        self.assertEqual({s["id"] for s in sigs}, set(self.SAMPLES))
        for s in sigs:
            hits = diag.scan_log(f"hello\n{self.SAMPLES[s['id']]}\nbye\n", [s])
            self.assertEqual(len(hits), 1, s["id"])
            self.assertEqual(hits[0]["sample"], self.SAMPLES[s["id"]])

    def test_counts_samples_and_context(self):
        text = (
            "hello\n(app:12): Gtk-CRITICAL **: 12:00: gtk_widget_show: assertion failed\n"
            "Traceback (most recent call last):\n  File x\nValueError: y\n"
            "(app:12): Gtk-CRITICAL **: again\nbwrap: Can't find source path /x\n"
        )
        w = {x["signature"]: x for x in diag.scan_log(text, self.sigs())}
        self.assertEqual(w["gtk-critical"]["count"], 2)
        self.assertIn("gtk_widget_show", w["gtk-critical"]["sample"])
        self.assertIn("python-traceback", w)
        self.assertTrue(w["bwrap"]["context"])
        self.assertNotIn("context", w["gtk-critical"])

    def test_quiet_logs(self):
        quiet = (
            'Gtk-Message: 12:00:00.000: Failed to load module "canberra-gtk-module"\n'
            "(app:12): Gtk-WARNING **: 12:00: Theme parsing error\n"
            "a traceback is mentioned here\nno panic at all\n"
        )
        self.assertEqual(diag.scan_log(quiet, self.sigs()), [])

    # what flatnix-run prints after a failed start (launcher/src/run/advice.rs,
    # after_exit): a guess that quotes app messages, and the log's path
    HINT = (
        "flatnix-run[org.example.App]: the app exited with status 1 0.4 s after the "
        'start. Likely cause: if it printed "cannot open display", it needs X11, which '
        "the X11 policy (wayland-preferred) does not give it. Try: apps.<name>.x11 = "
        '"flatpak" (docs/apps.md, "Apps that need X11").\n'
        "flatnix-run[org.example.App]: launcher log of this start: "
        "/run/user/1000/.flatnix/last-failure/org.example.App.log\n"
    )
    APP_ERROR = (
        "Traceback (most recent call last):\n"
        '  File "/nix/store/x-app/bin/.app-wrapped", line 39, in <module>\n'
        "    import gi\n"
        "ModuleNotFoundError: No module named 'gi'\n"
    )

    def test_failed_start_hint_is_not_the_apps_output(self):
        # the hint quotes "cannot open display": no no-display warning, and
        # no context sample that would become the FAIL reason
        w = {x["signature"]: x for x in diag.scan_log(self.APP_ERROR + self.HINT, self.sigs())}
        self.assertEqual(set(w), {"python-traceback"})

    def test_launcher_lines_with_the_app_id_match_the_launcher_signature(self):
        line = "flatnix-run[org.example.App]: cannot set up the sandbox: no such profile"
        w = {x["signature"]: x for x in diag.scan_log(f"{line}\n{self.HINT}", self.sigs())}
        self.assertEqual(set(w), {"flatnix-run"})
        self.assertEqual(w["flatnix-run"]["sample"], line)
        self.assertEqual(w["flatnix-run"]["count"], 1)

    def test_stderr_reason_ends_with_the_apps_own_error(self):
        r = diag.stderr_reason(self.APP_ERROR + self.HINT)
        self.assertTrue(r.endswith("ModuleNotFoundError: No module named 'gi'"), r)
        self.assertNotIn("Likely cause", r)
        self.assertNotIn("launcher log", r)
        self.assertLessEqual(len(r), diag.REASON_CHARS)

    def test_stderr_reason_keeps_the_end_of_a_long_log(self):
        text = "".join(f"line {i} " + "x" * 80 + "\n" for i in range(50)) + "Fatal: last\n"
        r = diag.stderr_reason(text)
        self.assertTrue(r.startswith("..."), r)
        self.assertTrue(r.endswith("Fatal: last"), r)
        self.assertLessEqual(len(r), diag.REASON_CHARS)

    def test_fail_reason_keeps_the_apps_error_after_a_launcher_warning(self):
        # a launcher warning tagged with the app ID is a context signature;
        # quoted alone as the FAIL reason it would hide the app's own error
        warn = "flatnix-run[org.example.App]: Can't get document portal: no such name"
        text = f"{warn}\n" + self.APP_ERROR + self.HINT
        ctx = [w["sample"] for w in diag.scan_log(text, self.sigs()) if w.get("context")]
        self.assertEqual(ctx, [warn])
        r = diag.fail_reason(ctx, text)
        self.assertTrue(r.endswith("ModuleNotFoundError: No module named 'gi'"), r)
        self.assertIn("document portal", r)
        self.assertLessEqual(len(r), diag.REASON_CHARS)

    def test_fail_reason_keeps_context_from_far_above_the_tail(self):
        # a context line that scrolled out of the stderr tail is still quoted
        warn = "bwrap: Can't bind mount /oldroot/x on /newroot/x: No such file"
        text = warn + "\n" + "".join(f"noise {i} " + "y" * 60 + "\n" for i in range(40))
        r = diag.fail_reason([warn], text)
        self.assertTrue(r.startswith("bwrap: Can't bind"), r)
        self.assertTrue(r.endswith("y" * 10), r)
        self.assertLessEqual(len(r), diag.REASON_CHARS)

    def test_fail_reason_without_context_is_the_stderr_tail(self):
        text = self.APP_ERROR + self.HINT
        self.assertEqual(diag.fail_reason([], text), diag.stderr_reason(text))
        self.assertEqual(diag.fail_reason([], ""), "")

    def test_failed_start_lines_follow_the_launcher(self):
        # diag._FAILED_START matches the wording of after_exit: a changed
        # message there must change the pattern too
        path = os.path.join(HERE, "..", "..", "launcher", "src", "run", "advice.rs")
        with open(path, encoding="utf-8") as f:
            src = f.read()
        self.assertIn('"the app {} {:.1} s after the start"', src)
        self.assertIn('"launcher log of this start: {}"', src)

    # notice::first_start_line, as flatnix-run's warn() prints it
    FIRST_START = (
        "flatnix-run[org.example.App]: warning: first start of org.example.App in the "
        "sandbox: its settings and data live in ~/.var/app/org.example.App and start "
        "empty. `flatnix-migrate org.example.App` copies your existing settings there "
        "(docs/migrating.md)\n"
    )

    def test_first_start_notice_is_not_a_warning(self):
        # every matrix start is a first start (a fresh home): the notice is
        # flatnix's own, not the app's, and must not make a PASS a WARN
        self.assertEqual(diag.scan_log(self.FIRST_START, self.sigs()), [])

    def test_first_start_notice_keeps_other_launcher_lines(self):
        line = "flatnix-run[org.example.App]: cannot set up the sandbox: no such profile"
        w = diag.scan_log(self.FIRST_START + line + "\n", self.sigs())
        self.assertEqual([(x["signature"], x["sample"]) for x in w], [("flatnix-run", line)])

    def test_first_start_notice_is_not_a_fail_reason(self):
        r = diag.stderr_reason(self.APP_ERROR + self.FIRST_START)
        self.assertTrue(r.endswith("ModuleNotFoundError: No module named 'gi'"), r)
        self.assertNotIn("first start", r)

    def test_first_start_notice_follows_the_launcher(self):
        # diag._FAILED_START matches the wording of notice::first_start_line
        path = os.path.join(HERE, "..", "..", "launcher", "src", "run", "notice.rs")
        with open(path, encoding="utf-8") as f:
            src = f.read()
        self.assertIn('"first start of {} in the sandbox: ', src)
        self.assertIn("warn(&first_start_line(", src)
        with open(
            os.path.join(HERE, "..", "..", "launcher", "src", "lib.rs"), encoding="utf-8"
        ) as f:
            self.assertIn('"{}: warning: {}", tag(), util::one_line(msg)', f.read())

    def test_lost_files_notice_is_not_a_warning(self):
        # userdirs::message: the matrix' home has no user-dirs.dirs
        path = os.path.join(HERE, "..", "..", "launcher", "src", "run", "userdirs.rs")
        with open(path, encoding="utf-8") as f:
            self.assertIn('"What the app saves in {} is lost when it closes: {}. ', f.read())
        line = (
            "flatnix-run[org.example.App]: warning: What the app saves in xdg-download, "
            "xdg-music is lost when it closes: /home/u/.config/user-dirs.dirs does not name "
            "xdg-download or xdg-music. To fix this, run `xdg-user-dirs-update`\n"
        )
        self.assertEqual(diag.scan_log(line, self.sigs()), [])

    def test_stderr_reason_of_only_the_hint_or_nothing(self):
        self.assertEqual(diag.stderr_reason(""), "")
        self.assertEqual(diag.stderr_reason(self.HINT), "")

    def test_ids_unique_and_generic(self):
        doc = common.load_json(os.path.join(HERE, "signatures.json"))
        ids = [s["id"] for s in doc["signatures"]]
        self.assertEqual(len(ids), len(set(ids)))
        for s in doc["signatures"]:
            self.assertEqual(set(s) - {"id", "pattern", "context"}, set(), s["id"])


# ------------------------------------------------------------ D-Bus proxy


class ProxyLogTest(unittest.TestCase):
    def test_synthetic(self):
        d = diag.parse_proxy_log(data("proxy-log-synthetic.txt"))
        self.assertEqual(
            d[0],
            {
                "dest": "org.flatnix.HostSecret",
                "member": "org.freedesktop.DBus.Peer.Ping",
                "verdict": "hidden",
                "count": 2,
            },
        )
        by_dest = {x["dest"]: x for x in d}
        self.assertEqual(by_dest["org.freedesktop.Notifications"]["verdict"], "denied")
        # the denied signal has no destination: counted under "(no dest)"
        self.assertEqual(
            by_dest["(no dest)"],
            {
                "dest": "(no dest)",
                "member": "org.example.Signal.Changed",
                "verdict": "denied",
                "count": 1,
            },
        )
        self.assertEqual(len(d), 3)

    def test_recorded(self):
        # a real capture: the `dbus` fixture of the self-test (FLATNIX_LOG_DBUS)
        d = diag.parse_proxy_log(data("proxy-log-recorded.txt"))
        dests = {(x["dest"], x["verdict"]) for x in d}
        self.assertIn(("org.flatnix.HostSecret", "hidden"), dests)
        # the fake calls the proxy makes itself, *SKIPPED* replies and
        # *REWRITTEN* GetNameOwner answers are not denials
        self.assertFalse(any(x["member"].startswith("fake") for x in d))
        self.assertNotIn("org.freedesktop.DBus", {x["dest"] for x in d})

    def test_match_rule_denial_and_filtered_signals(self):
        text = (
            "C5: -> org.freedesktop.DBus call org.freedesktop.DBus.AddMatch at /\n"
            "*DENIED* (ping)\n"
            "B7: <- :1.4 signal org.example.Iface.Changed at /x\n"
            "*FILTERED IN*\n"
            "C6: -> org.example.Ok call org.example.Ok.Get at /\n"
            "B8: <- org.example.Ok return from C6\n"
            "Filtering message due to arg0 org.example.Secret, policy: 0 (required 1)\n"
            "C7: -> org.example.Secret call org.example.Secret.Get at /\n"
            "*HIDDEN*\n"
        )
        d = diag.parse_proxy_log(text)
        self.assertEqual(
            [(x["dest"], x["member"], x["verdict"]) for x in d],
            [
                ("org.example.Secret", "org.example.Secret.Get", "hidden"),
                ("org.freedesktop.DBus", "org.freedesktop.DBus.AddMatch", "denied"),
            ],
        )

    def test_empty_member_and_interface(self):
        d = diag.parse_proxy_log("C2: -> org.a.B call .Ping at /\n*DENIED* (ping)\n")
        self.assertEqual(d[0]["member"], "Ping")


# ------------------------------------------------- D-Bus parity with Flatpak

REPO = os.path.dirname(os.path.dirname(HERE))
RULES = flatpakbus.load_rules()
FB = flatpakbus
APP = "org.example.Browser"
# a fixture app's Flathub bus policy: a talk grant, a wildcard, an own
# grant, a see grant, a none entry and a system bus name
FLATHUB = {
    "context": {"sockets": ["wayland", "x11"]},
    "sessionBus": {
        "org.a11y.Bus": "talk",
        "org.gtk.vfs.*": "talk",
        "org.mpris.MediaPlayer2.browser.*": "own",
        "org.example.Seen": "see",
        "org.example.Off": "none",
    },
    "systemBus": {"org.freedesktop.NetworkManager": "talk"},
}


def verdict(dest, member, path="/", flathub=FLATHUB, app_id=APP):
    return flatpakbus.classifier(flathub, app_id, RULES)(dest, member, path)


class FlatpakRulesTableTest(unittest.TestCase):
    """lib/data/flatpak-proxy-rules.json against Flatpak's arguments."""

    def test_buses_and_rules_parse(self):
        self.assertEqual(set(RULES["buses"]), set(FB.BUSES))
        for bus, args in RULES["buses"].items():
            for a in args:
                with self.subTest(bus=bus, rule=a):
                    r = FB.parse_rule(a, APP)
                    self.assertGreaterEqual(r.policy, FB.TALK)
                    self.assertNotIn("{", r.name)

    def test_rules_are_flatpaks(self):
        # tests/proxy_parity.py writes Flatpak's argv from Flatpak's source
        # (`{app_id}` in its f-strings); launcher/src/run/proxy.rs is
        # flatnix's port of it (`{}` in its format! strings)
        with open(os.path.join(REPO, "tests", "proxy_parity.py"), encoding="utf-8") as f:
            reference = f.read()
        with open(os.path.join(REPO, "launcher", "src", "run", "proxy.rs"), encoding="utf-8") as f:
            port = f.read()
        for bus, args in RULES["buses"].items():
            for a in args:
                with self.subTest(bus=bus, rule=a):
                    self.assertIn(f'"{a.replace("{appId}", "{app_id}")}"', reference)
                    self.assertIn(f'"{a.replace("{appId}", "{}")}"', port)

    def test_rules_are_complete(self):
        # the other direction: every rule Flatpak gives an app with no bus
        # policy of its own is in the table. A missing rule would make
        # classify() say `refuses` for a call Flatpak allows and so hide
        # a real narrowing. --broadcast rules concern signals the app
        # receives and are left out on purpose (see the table's description).
        import importlib.util

        spec = importlib.util.spec_from_file_location(
            "proxy_parity", os.path.join(REPO, "tests", "proxy_parity.py")
        )
        parity = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(parity)
        ref = parity.flatpak_args({}, "{appId}")
        self.assertEqual(set(ref), set(RULES["buses"]))
        for bus, args in ref.items():
            want = [
                a for a in (args or []) if a.startswith(("--own=", "--talk=", "--see=", "--call="))
            ]
            with self.subTest(bus=bus):
                self.assertEqual(sorted(RULES["buses"][bus]), sorted(want))

    def test_bus_driver_lists(self):
        drv = RULES["busDriver"]
        self.assertEqual(set(drv["pass"]) & set(drv["byArgument"]), set())
        self.assertEqual(drv["name"], "org.freedesktop.DBus")

    def test_driver_copies_the_table(self):
        # the VM driver's copy of the appmatrix package carries the table
        with open(os.path.join(HERE, "vm.nix"), encoding="utf-8") as f:
            vm = f.read()
        self.assertIn(f"lib/data/{FB.RULES_FILE}}} $out/appmatrix/{FB.RULES_FILE}", vm)

    def test_parse_rule(self):
        r = FB.parse_rule("--call=a.b.*=org.x.Iface.Meth@/p/*", APP)
        self.assertEqual(
            (r.name, r.subtree, r.interface, r.member, r.path, r.path_subtree),
            ("a.b", True, "org.x.Iface", "Meth", "/p", True),
        )
        r = FB.parse_rule("--call=a.b=org.x.Iface.*", APP)
        self.assertEqual((r.interface, r.member, r.path), ("org.x.Iface", None, None))
        r = FB.parse_rule("--call=a.b=*", APP)
        self.assertEqual((r.interface, r.member), (None, None))
        r = FB.parse_rule("--own={appId}.*", APP)
        self.assertEqual((r.name, r.subtree, r.policy), (APP, True, FB.OWN))
        for bad in ("--talk", "talk=a.b", "--frob=a.b", "--call=a.b"):
            with self.assertRaises(ValueError, msg=bad):
                FB.parse_rule(bad, APP)


class FlatpakParityTest(unittest.TestCase):
    """classify(): would Flatpak's proxy refuse the call too?"""

    def test_calls_flatpak_refuses_too(self):
        # the most frequent denials of the weekly run, with names the app's
        # Flathub metadata does not grant
        for dest, member in (
            ("org.gnome.Mutter.IdleMonitor", "org.gnome.Mutter.IdleMonitor.GetIdletime"),
            ("org.freedesktop.RealtimeKit1", "org.freedesktop.DBus.Properties.Get"),
            ("org.freedesktop.login1", "org.freedesktop.login1.Manager.Inhibit"),
            ("org.gnome.Mutter.DisplayConfig", "org.gnome.Mutter.DisplayConfig.GetCurrentState"),
            # a see grant shows the name, it does not allow calls
            ("org.example.Seen", "org.example.Seen.Get"),
            # none adds no rule
            ("org.example.Off", "org.example.Off.Get"),
            # a wildcard covers the name and the names below it, not others
            ("org.gtk.vfsx", "org.gtk.vfsx.Get"),
            # the app's own subtree is not someone else's
            ("org.example.BrowserX", "org.x.Y"),
        ):
            with self.subTest(dest=dest):
                self.assertEqual(verdict(dest, member), FB.REFUSES)

    def test_calls_flatpak_allows(self):
        for dest, member, path in (
            # granted on Flathub, so flatnix is narrower if it refuses
            ("org.a11y.Bus", "org.freedesktop.DBus.Properties.Get", "/org/a11y/bus"),
            ("org.gtk.vfs", "org.gtk.vfs.Mount.Get", "/"),
            ("org.gtk.vfs.Daemon", "org.gtk.vfs.Mount.Get", "/"),
            ("org.mpris.MediaPlayer2.browser.instance2", "org.x.Y", "/"),
            # the system bus grant (the log does not name the bus)
            ("org.freedesktop.NetworkManager", "org.freedesktop.DBus.Properties.Get", "/"),
            # Flatpak's own rules: the app's subtree and its MPRIS names
            (APP, "org.x.Y", "/"),
            (f"{APP}.Helper", "org.x.Y", "/"),
            (f"org.mpris.MediaPlayer2.{APP}.instance1", "org.x.Y", "/"),
            # every portal interface, DynamicLauncher included
            (
                "org.freedesktop.portal.Desktop",
                "org.freedesktop.portal.DynamicLauncher.GetIcon",
                "/org/freedesktop/portal/desktop",
            ),
            ("org.freedesktop.portal.Flatpak", "org.freedesktop.portal.Flatpak.Spawn", "/"),
            # the accessibility bus's call rules
            (
                "org.a11y.atspi.Registry",
                "org.a11y.atspi.Socket.Embed",
                "/org/a11y/atspi/accessible/root",
            ),
            (f"{APP}.Sandboxed.x", "org.a11y.atspi.Socket.Embedded", "/any"),
        ):
            with self.subTest(dest=dest, member=member):
                self.assertEqual(verdict(dest, member, path), FB.ALLOWS)

    def test_call_rules_check_member_and_path(self):
        reg = "org.a11y.atspi.Registry"
        self.assertEqual(
            verdict(reg, "org.a11y.atspi.Socket.Embed", "/org/a11y/atspi/other"), FB.REFUSES
        )
        self.assertEqual(
            verdict(reg, "org.a11y.atspi.Socket.Frob", "/org/a11y/atspi/accessible/root"),
            FB.REFUSES,
        )
        self.assertEqual(verdict(reg, "org.freedesktop.DBus.Properties.Get", "/"), FB.REFUSES)
        # the Sandboxed rule names one interface and member, on any path
        self.assertEqual(
            verdict("org.other.App.Sandboxed.x", "org.a11y.atspi.Socket.Embedded"), FB.REFUSES
        )

    def test_bus_driver(self):
        bus = "org.freedesktop.DBus"
        self.assertEqual(
            verdict(bus, "org.freedesktop.DBus.UpdateActivationEnvironment"), FB.REFUSES
        )
        self.assertEqual(verdict(bus, "org.freedesktop.DBus.BecomeMonitor"), FB.REFUSES)
        self.assertEqual(verdict(bus, "org.freedesktop.DBus.NoSuchMethod"), FB.REFUSES)
        self.assertEqual(verdict(bus, "org.freedesktop.DBus.Properties.Get"), FB.REFUSES)
        self.assertEqual(verdict(bus, "org.freedesktop.DBus.Peer.Ping"), FB.REFUSES)
        self.assertEqual(verdict(bus, "org.freedesktop.DBus.Introspectable.Introspect"), FB.ALLOWS)
        self.assertEqual(verdict(bus, "org.freedesktop.DBus.Hello"), FB.ALLOWS)
        # the verdict depends on the argument, which the log leaves out
        for m in ("AddMatch", "RequestName", "StartServiceByName", "GetConnectionUnixUser"):
            self.assertEqual(verdict(bus, f"org.freedesktop.DBus.{m}"), FB.UNKNOWN, m)

    def test_unknown(self):
        self.assertEqual(verdict(":1.42", "org.x.Y"), FB.UNKNOWN)
        self.assertEqual(verdict("(no dest)", "org.x.Signal.Changed"), FB.UNKNOWN)
        self.assertEqual(verdict("", "org.x.Y"), FB.UNKNOWN)
        # no Flathub permissions to compare with: never a parity verdict
        self.assertEqual(verdict("org.gnome.Mutter.IdleMonitor", "a.b.C", flathub=None), FB.UNKNOWN)

    def test_unfiltered_bus(self):
        # sockets=session-bus or system-bus: Flatpak starts no proxy there
        for sock in ("session-bus", "system-bus"):
            fh = {**FLATHUB, "context": {"sockets": [sock]}}
            self.assertEqual(
                verdict("org.gnome.Mutter.IdleMonitor", "a.b.C", flathub=fh), FB.ALLOWS
            )

    def test_split_member(self):
        self.assertEqual(FB.split_member("org.x.Iface.Meth"), ("org.x.Iface", "Meth"))
        self.assertEqual(FB.split_member("Ping"), (None, "Ping"))
        self.assertEqual(FB.split_member("(null).Ping"), (None, "Ping"))

    def test_member_without_interface(self):
        # a call rule with an interface never matches a call without one
        self.assertEqual(
            verdict("org.a11y.atspi.Registry", "Embed", "/org/a11y/atspi/accessible/root"),
            FB.REFUSES,
        )
        # a talk grant matches every call
        self.assertEqual(verdict("org.a11y.Bus", "(null).Ping"), FB.ALLOWS)

    def test_proxy_log_classified(self):
        cls = flatpakbus.classifier(FLATHUB, APP, RULES)
        d = diag.parse_proxy_log(data("proxy-log-synthetic.txt"), cls)
        by_dest = {x["dest"]: x for x in d}
        self.assertEqual(by_dest["org.flatnix.HostSecret"]["flatpak"], FB.REFUSES)
        self.assertEqual(by_dest["org.flatnix.HostSecret"]["count"], 2)
        self.assertEqual(by_dest["org.freedesktop.Notifications"]["flatpak"], FB.REFUSES)
        self.assertEqual(by_dest["(no dest)"]["flatpak"], FB.UNKNOWN)
        self.assertEqual([x["dest"] for x in diag.narrower_denials(d)], ["(no dest)"])
        # the recorded capture of the `dbus` fixture, under its Flathub
        # entry (org.gnome.Calculator: no bus policy)
        cls = flatpakbus.classifier({"sessionBus": {}}, "org.gnome.Calculator", RULES)
        d = diag.parse_proxy_log(data("proxy-log-recorded.txt"), cls)
        self.assertEqual({x["dest"]: x["flatpak"] for x in d}["org.flatnix.HostSecret"], FB.REFUSES)
        for x in d:
            self.assertIn(x["flatpak"], FB.VERDICTS)

    def test_same_member_split_by_path(self):
        log = (
            "C1: -> org.a11y.atspi.Registry call org.a11y.atspi.Socket.Embed "
            "at /org/a11y/atspi/accessible/root\n*DENIED* (ping)\n"
            "C2: -> org.a11y.atspi.Registry call org.a11y.atspi.Socket.Embed at /x\n"
            "*DENIED* (ping)\n"
        )
        d = diag.parse_proxy_log(log, flatpakbus.classifier(FLATHUB, APP, RULES))
        self.assertEqual(sorted(x["flatpak"] for x in d), [FB.ALLOWS, FB.REFUSES])
        # unclassified, the two are one entry, as before
        self.assertEqual(diag.parse_proxy_log(log)[0]["count"], 2)
        self.assertNotIn("flatpak", diag.parse_proxy_log(log)[0])

    def test_unclassified_denials_are_narrower(self):
        d = [{"dest": "a.B", "member": "m", "verdict": "denied", "count": 1}]
        self.assertEqual(diag.narrower_denials(d), d)

    def test_flathub_bus(self):
        self.assertIsNone(profilecheck.flathub_bus(None))
        self.assertEqual(
            profilecheck.flathub_bus(
                {
                    "context": {"sockets": ["x11", "session-bus"], "shared": ["network"]},
                    "sessionBus": {"a.B": "talk"},
                    "policy": {"x": {}},
                }
            ),
            {
                "context": {"sockets": ["session-bus"]},
                "sessionBus": {"a.B": "talk"},
                "systemBus": {},
            },
        )


# ------------------------------------------------------------------- gate

# pname of each recorded app (nixpkgs), the gate's input with its facts
RECORDED = {
    "spotify": "spotify",
    "steam": "steam",
    "discord": "discord",
    "thunderbird": "thunderbird",
    "bambu-studio": "bambu-studio",
}
OWN = ["flatnix-run", "flatnix-mkprofile"]


def recorded(app: str):
    d = gate.parse_dry_run(data(f"dry-run-{app}.txt"))
    facts = gate.drv_facts(json.loads(data(f"show-{app}.json")))
    return d, facts


class GateTest(unittest.TestCase):
    def test_parse(self):
        d = gate.parse_dry_run(data("dry-run-spotify.txt"))
        self.assertEqual(len(d["build"]), 5)
        self.assertEqual(len(d["fetch"]), 4)
        self.assertEqual(d["downloadBytes"], int(11.9 * (1 << 20)))
        self.assertEqual(d["unpackedBytes"], int(34.1 * (1 << 20)))
        d = gate.parse_dry_run(data("dry-run-discord.txt"))
        self.assertEqual(len(d["build"]), 29)
        self.assertTrue(all(p.endswith(".drv") for p in d["build"]))

    def test_parse_single_and_nothing(self):
        text = (
            "this derivation will be built:\n  /nix/store/aaaa-x-1.drv\n"
            "this path will be fetched (1.0 KiB download, 2.0 KiB unpacked):\n  /nix/store/bbbb-y\n"
        )
        d = gate.parse_dry_run(text)
        self.assertEqual(d["build"], ["/nix/store/aaaa-x-1.drv"])
        self.assertEqual(d["fetch"], ["/nix/store/bbbb-y"])
        self.assertEqual(d["unpackedBytes"], 2048)
        self.assertEqual(gate.parse_dry_run("")["build"], [])

    def test_every_recorded_derivation_has_facts(self):
        for app in RECORDED:
            d, facts = recorded(app)
            for p in d["build"]:
                self.assertIn(p, facts, f"{app}: {p}")

    def test_facts(self):
        _, facts = recorded("spotify")
        by = {f["name"] + ("/fod" if f["fixedOutput"] else ""): f for f in facts.values()}
        self.assertTrue(by["spotify-1.2.95.453.g0eeebbed-99.snap/fod"]["fixedOutput"])
        self.assertTrue(by["flatnix-mkprofile-0.1.0"]["noCompiler"])
        self.assertFalse(by["flatnix-run-0.1.0"]["noCompiler"])
        # the wrapper: structured attrs, built locally, never substituted
        wrapper = [f for f in facts.values() if not f["allowSubstitutes"]]
        self.assertEqual(len(wrapper), 1)
        self.assertTrue(wrapper[0]["preferLocalBuild"])

    def test_repack_rule_on_recorded_dry_runs(self):
        verdicts = {}
        for app, pname in RECORDED.items():
            d, facts = recorded(app)
            verdicts[app] = gate.judge(d["build"], facts, pname, "repack", OWN)
        # unfree binaries repacked from the vendor's download: allowed
        self.assertEqual(verdicts["spotify"], (True, None, ["spotify-1.2.95.453.g0eeebbed"]))
        self.assertEqual(verdicts["steam"], (True, None, ["steam-unwrapped-1.0.0.87"]))
        self.assertEqual(verdicts["discord"], (True, None, ["discord-unwrapped-1.0.171"]))
        # everything but the wrappers comes from the binary cache
        self.assertEqual(verdicts["thunderbird"], (True, None, []))
        # a library would be compiled: skipped
        ok, why, left = verdicts["bambu-studio"]
        self.assertFalse(ok)
        self.assertEqual(why, "would build wxwidgets-3.1.7")
        self.assertIn("bambu-studio-02.08.00.50", left)

    def test_none_and_all(self):
        d, facts = recorded("spotify")
        ok, why, _ = gate.judge(d["build"], facts, "spotify", "none", OWN)
        self.assertFalse(ok)
        self.assertEqual(why, "would build spotify-1.2.95.453.g0eeebbed")
        d, facts = recorded("thunderbird")
        self.assertTrue(gate.judge(d["build"], facts, "thunderbird", "none", OWN)[0])
        d, facts = recorded("bambu-studio")
        self.assertTrue(gate.judge(d["build"], facts, "bambu-studio", "all", OWN)[0])

    def test_own_packages_count_without_the_list(self):
        # flatnix's own packages come from Cachix; without the list they count
        d, facts = recorded("spotify")
        ok, _why, left = gate.judge(d["build"], facts, "spotify", "repack", [])
        self.assertFalse(ok)
        self.assertIn("flatnix-run-0.1.0", left)

    def test_big_parallel(self):
        facts = {
            "/nix/store/a-thunderbird-unwrapped-146.0.drv": {
                "name": "thunderbird-unwrapped-146.0",
                "requiredSystemFeatures": ["big-parallel"],
            },
            "/nix/store/b-thunderbird-146.0.drv": {"name": "thunderbird-146.0"},
        }
        ok, why, _left = gate.judge(list(facts), facts, "thunderbird", "repack", [])
        self.assertFalse(ok)
        self.assertEqual(why, "would build thunderbird-unwrapped-146.0 (big-parallel)")

    def test_target_never_counts(self):
        facts = {"/nix/store/a-x-1.drv": {"name": "x-1"}}
        self.assertTrue(
            gate.judge(["/nix/store/a-x-1.drv"], facts, "y", "none", [], "/nix/store/a-x-1.drv")[0]
        )

    def test_drv_name(self):
        self.assertEqual(gate.drv_name("/nix/store/abc-vlc-3.0.24.drv"), "vlc-3.0.24")


# ----------------------------------------------------------------- shards


class ShardTest(unittest.TestCase):
    def test_balanced_and_complete(self):
        apps = [{"appId": f"a{i}", "estimateS": 10 + i, "runtime": "x"} for i in range(20)]
        out = shards.pack(apps, 4)
        self.assertEqual(sorted(sum(out, [])), sorted(a["appId"] for a in apps))
        loads = [sum(10 + int(a[1:]) for a in s) for s in out]
        self.assertLess(max(loads) - min(loads), 30)

    def test_deterministic(self):
        apps = [{"appId": f"a{i}", "estimateS": 45} for i in range(9)]
        self.assertEqual(shards.pack(apps, 3), shards.pack(list(reversed(apps)), 3))

    def test_disk_cap(self):
        g = shards.GIB
        apps = [{"appId": f"a{i}", "estimateS": 45, "unpackedBytes": 8 * g} for i in range(4)]
        out = shards.pack(apps, 2, cap_bytes=14 * g)
        self.assertTrue(all(len(s) == 2 for s in out))
        # one app over the cap still gets a shard
        out = shards.pack([{"appId": "huge", "unpackedBytes": 20 * g}], 2, cap_bytes=14 * g)
        self.assertEqual(sum(out, []), ["huge"])

    def test_runtime_grouping(self):
        apps = [
            {"appId": "g1", "estimateS": 45, "runtime": "org.gnome.Platform"},
            {"appId": "k1", "estimateS": 45, "runtime": "org.kde.Platform"},
            {"appId": "g2", "estimateS": 45, "runtime": "org.gnome.Platform"},
            {"appId": "k2", "estimateS": 45, "runtime": "org.kde.Platform"},
        ]
        out = shards.pack(apps, 2)
        self.assertIn(sorted(out[0]), (["g1", "g2"], ["k1", "k2"]))

    def test_more_shards_than_apps_and_defaults(self):
        out = shards.pack([{"appId": "a"}], 3)
        self.assertEqual(len(out), 3)
        self.assertEqual(sum(out, []), ["a"])
        self.assertEqual(shards.pack([], 0), [[]])


# ------------------------------------------------------------ diagnostics


class ViewOwnerTest(unittest.TestCase):
    """A window counts only when a process of the launch drew it."""

    U = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/"

    def test_owner(self):
        self.assertTrue(diag.cgroup_in_launch(self.U + "am-3.service\n", "am-3"))
        self.assertTrue(
            diag.cgroup_in_launch(self.U + "app-flatnix-org.example.App-17.scope\n", "am-3")
        )
        # a dialog of another program (a keyring prompt), another launch
        self.assertFalse(diag.cgroup_in_launch(self.U + "dbus.service\n", "am-3"))
        self.assertFalse(
            diag.cgroup_in_launch(
                "0::/user.slice/user-1000.slice/user@1000.service/session.slice/"
                "gnome-keyring-daemon.service\n",
                "am-3",
            )
        )
        self.assertFalse(diag.cgroup_in_launch(self.U + "am-33.service\n", "am-3"))
        self.assertFalse(diag.cgroup_in_launch(self.U + "am-3-control.service\n", "am-3"))


class DialogTest(unittest.TestCase):
    """A window of a generic dialog program (signatures.json) is not the
    app's own window: an error dialog is no proof that the app runs."""

    def programs(self):
        return diag.dialog_programs(common.load_json(os.path.join(HERE, "signatures.json")))

    def test_dialog_program(self):
        p = self.programs()
        self.assertEqual(diag.dialog_program({"appId": "zenity"}, p), "zenity")
        self.assertEqual(diag.dialog_program({"appId": None, "class": "Yad"}, p), "yad")
        self.assertEqual(diag.dialog_program({"appId": "org.kde.kdialog"}, p), "kdialog")
        self.assertEqual(diag.dialog_program({"class": "Xmessage"}, p), "xmessage")
        self.assertIsNone(diag.dialog_program({"appId": "org.gnome.Zenity-like"}, p))
        self.assertIsNone(diag.dialog_program({"appId": "steam", "class": None}, p))
        self.assertIsNone(diag.dialog_program({}, p))


class UnpairedWindowsTest(unittest.TestCase):
    """X windows wlroots never paired: in the stacking list only."""

    def test_unpaired(self):
        stacking = "_NET_CLIENT_LIST_STACKING(WINDOW): window id # "
        paired = "_NET_CLIENT_LIST(WINDOW): window id # "
        for props, want in (
            (f"{paired}0x400003\n{stacking}0x400003, 0x600007\n", ["0x600007"]),
            (f"{paired}\n{stacking}0x600007\n", ["0x600007"]),
            (f"_NET_CLIENT_LIST:  not found.\n{stacking}0x600007\n", ["0x600007"]),
            (f"{paired}0x400003, 0x600007\n{stacking}0x600007, 0x400003\n", []),
            (f"{paired}\n{stacking}\n", []),
            ("_NET_CLIENT_LIST:  not found.\n_NET_CLIENT_LIST_STACKING:  not found.\n", []),
            ("", []),
        ):
            with self.subTest(props=props):
                self.assertEqual(diag.unpaired_windows(props), want)


class ExitedProcessTest(unittest.TestCase):
    """A process that exits while appcheck.py reads it: nothing to judge,
    never a process outside the sandbox. A live one is always judged."""

    ZOMBIE = "Name:\tfile-tga\nState:\tZ (zombie)\nThreads:\t1\nSeccomp:\t2\n"
    # a main thread that called pthread_exit while other threads run
    ZOMBIE_LEADER = "Name:\tgimp\nState:\tZ (zombie)\nThreads:\t3\nSeccomp:\t0\n"
    RUNNING = "Name:\tgimp\nState:\tS (sleeping)\nThreads:\t1\nSeccomp:\t0\n"

    def test_gone(self):
        import appcheck

        self.assertTrue(appcheck.gone(self.ZOMBIE, "/nix/store/x/bin/file-tga", "/"))
        # exited between /proc/<pid>/status and its root and exe
        self.assertTrue(appcheck.gone(self.RUNNING, None, None))
        # a live process is judged, whichever of the two can be read
        self.assertFalse(appcheck.gone(self.RUNNING, "/nix/store/x/bin/gimp", "/"))
        self.assertFalse(appcheck.gone(self.RUNNING, None, "/"))
        self.assertFalse(appcheck.gone(self.RUNNING, "/nix/store/x/bin/gimp", None))
        # a zombie thread-group leader with live threads is not gone
        self.assertFalse(appcheck.gone(self.ZOMBIE_LEADER, None, None))

    def inspect(self, status, links, tasks=()):
        """appcheck.inspect(42) with /proc faked: `status` is
        /proc/42/status, `links` maps the symlinks that can be read
        (anything else raises ENOENT), no .flatpak-info anywhere."""
        import argparse
        import errno
        from unittest import mock

        import appcheck

        def read(path, mode="r"):
            return status if path == "/proc/42/status" else None

        def readlink(path):
            if path in links:
                return links[path]
            raise FileNotFoundError(errno.ENOENT, "gone", path)

        def listdir(path):
            if path == "/proc/42/task":
                return [str(t) for t in tasks]
            raise FileNotFoundError(errno.ENOENT, "gone", path)

        args = argparse.Namespace(home="/home/u", canary=[])
        with (
            mock.patch.object(appcheck, "read", read),
            mock.patch.object(appcheck.os, "readlink", readlink),
            mock.patch.object(appcheck.os, "listdir", listdir),
        ):
            return appcheck.inspect(42, args, set())

    def test_inspect_exited_during_read(self):
        # status read, then the process exits: root and exe are gone
        self.assertIsNone(self.inspect(self.RUNNING, {}, tasks=[42]))

    def test_inspect_live_unsandboxed_exe_unreadable(self):
        # its root can be read, its executable not: judged, outside
        p = self.inspect(self.RUNNING, {"/proc/42/root": "/"}, tasks=[42])
        self.assertIsNotNone(p)
        self.assertFalse(p["sandboxed"])
        self.assertIsNone(p["exe"])

    def test_inspect_zombie_leader_live_thread(self):
        # the leader's root and exe are gone, a live thread's are not
        p = self.inspect(
            self.ZOMBIE_LEADER,
            {"/proc/42/task/43/root": "/", "/proc/42/task/43/exe": "/nix/store/x/bin/gimp"},
            tasks=[42, 43, 44],
        )
        self.assertIsNotNone(p)
        self.assertFalse(p["sandboxed"])
        self.assertEqual(p["exe"], "/nix/store/x/bin/gimp")


class PixelTest(unittest.TestCase):
    def test_pixels(self):
        blank = diag.pixel_stats(ppm(40, 30, lambda x, y: (0x33, 0x66, 0x99)))
        self.assertTrue(blank["blank"])
        self.assertEqual(blank["dominant"], "#336699")
        busy = diag.pixel_stats(ppm(40, 30, lambda x, y: (x * 6, y * 8, 128)))
        self.assertFalse(busy["blank"])
        self.assertGreaterEqual(busy["distinctColours"], 8)
        # a few other colours on more than 99 % of one: still blank
        few = diag.pixel_stats(
            ppm(200, 200, lambda x, y: (x, y, 0) if x < 2 and y < 2 else (1, 1, 1)), step=1
        )
        self.assertTrue(few["blank"])
        # 99.5 % of one colour is blank with the few shades of a spinner
        # (the matrix saw 70 to 90), but not with the many of a small text on
        # an empty page (a new document, a timer: 100 and more)
        for shades, blank in ((89, True), (99, False)):
            edge = diag.pixel_stats(
                ppm(
                    200,
                    100,
                    lambda x, y, n=shades: (x % n, 0, 0) if x < 100 and y == 0 else (255, 1, 1),
                ),
                step=1,
            )
            self.assertAlmostEqual(edge["dominantShare"], 0.995)
            self.assertEqual(edge["distinctColours"], shades + 1)
            self.assertEqual(edge["blank"], blank, shades)
        # so are a handful of colours
        stripes = diag.pixel_stats(ppm(70, 10, lambda x, y: (x // 10 * 30, 0, 0)), step=1)
        self.assertEqual(stripes["distinctColours"], 7)
        self.assertTrue(stripes["blank"])

    def test_not_ppm(self):
        with self.assertRaises(ValueError):
            diag.read_ppm(b"P3\n1 1\n255\n0 0 0\n")


class GrantTest(unittest.TestCase):
    def test_grants(self):
        self.assertEqual(diag.grant_covers(".ssh/id_canary", ["host"]), "host")
        self.assertEqual(diag.grant_covers("canary-top", ["home:ro"]), "home:ro")
        self.assertEqual(
            diag.grant_covers("Documents/canary.txt", ["xdg-documents"]), "xdg-documents"
        )
        self.assertEqual(diag.grant_covers("Documents/canary.txt", ["~/Documents"]), "~/Documents")
        self.assertIsNone(
            diag.grant_covers(".ssh/id_canary", ["xdg-documents", "host-os", "xdg-run/gvfs"])
        )
        self.assertIsNone(diag.grant_covers("Documents/canary.txt", ["!home", "~/Doc"]))
        self.assertIsNone(diag.grant_covers("canary-top", ["host-etc", "xdg-config/app"]))


class FlathubDiffTest(unittest.TestCase):
    def test_recorded_tool_output(self):
        # flatnix-permissions-diff --json between gnome-calculator's Flathub
        # entry and its profile wrapped with --socket=pulseaudio and
        # --unshare=network (testdata/README.md)
        out = diag.flathub_diff(json.loads(data("permissions-diff.json")))
        self.assertEqual(
            out,
            {
                "wider": ["+ sockets=pulseaudio"],
                "narrower": ["- shared=network"],
                "other": ["+ dconf.migrate-path=/org/gnome/calculator/"],
            },
        )

    def test_x11_policy_is_narrower(self):
        tool = [
            {
                "app": "org.example.App",
                "status": "widened-and-narrowed",
                "changes": [
                    {"direction": "widen", "change": "+ sockets=fallback-x11"},
                    {"direction": "narrow", "change": "- sockets=x11"},
                    {"direction": "other", "change": "~ environment X: a -> b"},
                ],
            }
        ]
        out = diag.flathub_diff(tool)
        self.assertEqual(out["wider"], [])
        self.assertEqual(out["narrower"], ["- sockets=x11 (now sockets=fallback-x11)"])
        self.assertEqual(out["other"], ["~ environment X: a -> b"])
        # fallback-x11 added without x11 taken away is a real widening
        tool[0]["changes"] = tool[0]["changes"][:1]
        self.assertEqual(diag.flathub_diff(tool)["wider"], ["+ sockets=fallback-x11"])

    def test_no_change(self):
        self.assertEqual(diag.flathub_diff([]), {"wider": [], "narrower": [], "other": []})


# ---------------------------------------------------------- profile check


def fake_wrapper(root: str, app_id: str, source: str = "flathub", fs=None, eol=None) -> str:
    w = os.path.join(root, "wrapper")
    for d in ("nix-support", "share/flatnix", "share/applications", "bin"):
        os.makedirs(os.path.join(w, d))
    prof = os.path.join(w, "share", "flatnix", f"{app_id}.profile.json")
    with open(prof, "w") as f:
        json.dump(
            {
                "appId": app_id,
                "match": {"source": source, "method": "metainfo", "dbGenerated": "2026-12-14"},
                "permissions": {
                    "context": {
                        "sockets": ["wayland"],
                        "shared": ["network"],
                        "filesystems": fs or [],
                    },
                    "sessionBus": {},
                },
                "command": {"default": ["/nix/store/x-app-1/bin/app"]},
            },
            f,
        )
    with open(os.path.join(w, "nix-support", "flatnix-manifest.json"), "w") as f:
        json.dump(
            {
                "decision": "wrapped",
                "groups": [
                    {
                        "appId": app_id,
                        "profile": f"share/flatnix/{app_id}.profile.json",
                        "desktopFiles": [f"{app_id}.desktop"],
                        "bins": ["app"],
                        "eol": eol,
                    }
                ],
            },
            f,
        )
    with open(os.path.join(w, "share", "applications", f"{app_id}.desktop"), "w") as f:
        f.write(
            "[Desktop Entry]\nType=Application\nName=App\n"
            f"Exec=/nix/store/r-flatnix-run/bin/flatnix-run --profile {prof} --file-forwarding "
            "-- /nix/store/x-app-1/bin/app --new-window @@u %U @@\n"
        )
    return w


# a Flathub database with one entry
DB = os.path.join(HERE, "testdata", "flathub-db.json")


class FakeTools:
    """flatnix-run --check-profile and flatnix-permissions-diff, recorded."""

    def __init__(self, check_rc=0, diff=None, app_id="org.example.App", flathub=None):
        self.app_id = app_id
        self.calls: list[list[str]] = []
        self.check_rc = check_rc
        self.diff = diff if diff is not None else []
        self.flathub = flathub

    def __call__(self, argv):
        self.calls.append(argv)
        tool = os.path.basename(argv[0])
        if tool == "flatnix-run":
            return self.check_rc, "" if self.check_rc == 0 else "bad seccomp"
        if tool == "flatnix-permissions-diff" and argv[1] == "--write-manifest":
            with open(argv[argv.index("--roots") + 1]) as f:
                roots = f.read().split()
            app = {
                "appId": self.app_id,
                "source": "flathub",
                "permissions": {"context": {"sockets": ["wayland"]}},
                "options": {"x11": "wayland-preferred"},
                "flathub": {"context": {"sockets": ["wayland", "x11"]}},
            }
            app["flathub"] = self.flathub or app["flathub"]
            self.manifest_roots = roots
            with open(argv[2], "w") as f:
                json.dump(
                    {
                        "kind": "flatnix-permissions",
                        "schemaVersion": 1,
                        "apps": {self.app_id: app},
                    },
                    f,
                )
            return 0, ""
        if tool == "flatnix-permissions-diff" and argv[1] == "--json":
            self.old = common.load_json(argv[2])
            self.new = common.load_json(argv[3])
            return 0, json.dumps(self.diff)
        return 127, f"unexpected {argv}"


class ProfileCheckTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()

    def tearDown(self):
        self.tmp.cleanup()

    def job(self, w, app_id="org.example.App", hints=None, tools=None):
        res = R.new({"appId": app_id})
        tools = tools or FakeTools()
        job = prepare.job_app({"appId": app_id, "hints": hints or {}}, w, DB, res, run=tools)
        return job, res, tools

    def test_variables_that_flathub_unsets_are_no_difference(self):
        """A profile spells an unset variable as a null in `environment`
        (docs/profile-schema.md), Flathub's entry as `unset-environment`.
        Compared as they are, every such app looked wider than on Flathub."""
        w = fake_wrapper(self.tmp.name, "org.example.App")
        tools = FakeTools(
            flathub={
                "context": {"sockets": ["wayland"], "unset-environment": ["QT_PLUGIN_PATH"]},
                "environment": {"A": "1"},
            }
        )
        self.job(w, tools=tools)
        theirs = tools.old["apps"]["org.example.App"]["permissions"]
        self.assertEqual(theirs["context"], {"sockets": ["wayland"]})
        self.assertEqual(theirs["environment"], {"A": "1", "QT_PLUGIN_PATH": None})

    def test_ok(self):
        w = fake_wrapper(self.tmp.name, "org.example.App")
        narrow = [
            {
                "app": "org.example.App",
                "changes": [{"direction": "narrow", "change": "- sockets=x11"}],
            }
        ]
        job, res, tools = self.job(w, hints={"args": ["--x"]}, tools=FakeTools(diff=narrow))
        self.assertIsNotNone(job)
        self.assertEqual(tools.calls[0][1:3], ["--check-profile", tools.calls[0][2]])
        self.assertTrue(tools.calls[0][2].endswith("org.example.App.profile.json"))
        self.assertEqual(job["command"][-3:], ["/nix/store/x-app-1/bin/app", "--new-window", "--x"])
        self.assertNotIn("--file-forwarding", job["command"])
        self.assertNotIn("@@u", job["command"])
        self.assertEqual(job["control"], ["/nix/store/x-app-1/bin/app", "--new-window", "--x"])
        self.assertEqual(job["appRoot"], "/nix/store/x-app-1")
        # the bus part of its Flathub permissions, for step D3 (flatpakbus)
        self.assertEqual(
            job["flathubBus"], {"context": {"sockets": []}, "sessionBus": {}, "systemBus": {}}
        )
        self.assertEqual(job["windowTimeout"], common.WINDOW_TIMEOUT_S)
        self.assertTrue(job["network"])
        self.assertEqual(res["profile"]["diffVsFlathub"]["narrower"], ["- sockets=x11"])
        self.assertEqual(res["warnings"], [])
        # P4 ran the real tool on the wrapper, against its Flathub entry
        self.assertEqual(tools.manifest_roots, [w])
        self.assertIn("--db", tools.calls[1])
        self.assertEqual(tools.calls[1][tools.calls[1].index("--db") + 1], DB)
        self.assertEqual(
            tools.old["apps"]["org.example.App"]["permissions"],
            {
                "context": {"sockets": ["wayland", "x11"]},
                "dconf": {"migrate-path": "/org/example/app/"},
            },
        )
        self.assertEqual(
            tools.old["apps"]["org.example.App"]["options"],
            tools.new["apps"]["org.example.App"]["options"],
        )
        self.assertTrue(all(c[0].startswith("/nix/store/r-flatnix-run/bin/") for c in tools.calls))

    def test_flathub_side_has_the_entrys_dconf_paths(self):
        """the manifest's copy of the Flathub entry has none: they would
        look like something flatnix adds"""
        for arch, path in (("x86_64", "/org/example/app/"), ("aarch64", "/org/example/arm/")):
            got = profilecheck.flathub_dconf(DB, "org.example.App", arch)
            self.assertEqual(got, {"migrate-path": path})
        self.assertEqual(profilecheck.flathub_dconf(DB, "org.example.Other", "x86_64"), {})

    def test_wider_than_flathub_warns(self):
        w = fake_wrapper(self.tmp.name, "org.example.App")
        wide = [
            {
                "app": "org.example.App",
                "changes": [{"direction": "widen", "change": "+ filesystems=home"}],
            }
        ]
        _, res, _ = self.job(w, tools=FakeTools(diff=wide))
        self.assertEqual(res["warnings"][0]["kind"], "wider-than-flathub")
        self.assertEqual(res["warnings"][0]["sample"], "+ filesystems=home")

    def test_narrowed_replacements_are_not_wider(self):
        """strictness = "narrowed": the replacements of a revoked broad
        grant (the group's `narrowing`) are inside it, not wider; another
        added filesystem still warns."""
        w = fake_wrapper(self.tmp.name, "org.example.App", fs=["!host", "xdg-documents"])
        man = os.path.join(w, "nix-support", "flatnix-manifest.json")
        with open(man) as f:
            m = json.load(f)
        m["groups"][0]["narrowing"] = {
            "narrowed": [
                {"grant": "host", "replacement": ["xdg-documents", "xdg-download"], "evidence": "x"}
            ],
            "kept": [],
        }
        with open(man, "w") as f:
            json.dump(m, f)
        diff = [
            {
                "app": "org.example.App",
                "changes": [
                    {"direction": "widen", "change": "+ filesystems=xdg-documents"},
                    {"direction": "widen", "change": "+ filesystems=xdg-download"},
                    {"direction": "narrow", "change": "- filesystems=host"},
                ],
            }
        ]
        _, res, _ = self.job(w, tools=FakeTools(diff=diff))
        d = res["profile"]["diffVsFlathub"]
        self.assertEqual(d["wider"], [])
        self.assertIn("+ filesystems=xdg-documents (narrowed from host)", d["narrower"])
        self.assertEqual(res["warnings"], [])
        diff[0]["changes"].append({"direction": "widen", "change": "+ filesystems=xdg-music"})
        _, res, _ = self.job(w, tools=FakeTools(diff=diff))
        self.assertEqual(res["profile"]["diffVsFlathub"]["wider"], ["+ filesystems=xdg-music"])
        self.assertEqual(res["warnings"][0]["kind"], "wider-than-flathub")

    def test_unconfirmed_id_gpu_is_not_wider(self):
        """An unconfirmed app ID (security-tradeoffs.md 4.11): the GPU that
        replaces a withheld devices=all lies inside it, not wider; without
        the build's record it still warns."""
        w = fake_wrapper(self.tmp.name, "org.example.App")
        diff = [
            {
                "app": "org.example.App",
                "changes": [
                    {"direction": "widen", "change": "+ devices=dri"},
                    {"direction": "narrow", "change": "- devices=all"},
                ],
            }
        ]
        _, res, _ = self.job(w, tools=FakeTools(diff=diff))
        self.assertEqual(res["profile"]["diffVsFlathub"]["wider"], ["+ devices=dri"])
        man = os.path.join(w, "nix-support", "flatnix-manifest.json")
        with open(man) as f:
            m = json.load(f)
        m["groups"][0]["identityWithheld"] = ["--filesystem=host", "--device=all"]
        with open(man, "w") as f:
            json.dump(m, f)
        _, res, _ = self.job(w, tools=FakeTools(diff=diff))
        d = res["profile"]["diffVsFlathub"]
        self.assertEqual(d["wider"], [])
        self.assertIn(
            "+ devices=dri (in place of devices=all: app ID not confirmed)", d["narrower"]
        )
        self.assertEqual(res["warnings"], [])

    def test_mapping_failure(self):
        w = fake_wrapper(self.tmp.name, "org.example.Other", source="synthesized")
        job, res, _ = self.job(w)
        self.assertIsNone(job)
        self.assertEqual(res["category"], "mapping")
        self.assertIn("matched org.example.Other via metainfo", res["reasons"][0])

    def test_kept_old_id_of_a_renamed_app_is_tested_under_that_id(self):
        # the package ships the ID Flathub later renamed (eolRebase) and
        # flatnix keeps it (docs/updates.md 3): the app runs under the old
        # ID; the matrix tests it under that ID with a warning, not a
        # mapping failure
        old = "com.example.Old"
        w = fake_wrapper(self.tmp.name, old, eol={"message": None, "rebasedTo": "org.example.App"})
        job, res, tools = self.job(w, tools=FakeTools(app_id=old))
        self.assertIsNotNone(job, res["reasons"])
        self.assertEqual(res["status"], None)
        self.assertEqual(job["sandboxAppId"], old)
        self.assertEqual(res["warnings"][0]["kind"], "old-app-id")
        self.assertIn(old, res["warnings"][0]["sample"])
        self.assertIn(old, tools.old["apps"])
        # another ID that Flathub did not rebase to this app stays a failure
        w2 = fake_wrapper(
            os.path.join(self.tmp.name, "b"), old, eol={"message": None, "rebasedTo": "x.y.Z"}
        )
        job, res, _ = self.job(w2, tools=FakeTools(app_id=old))
        self.assertIsNone(job)
        self.assertEqual(res["category"], "mapping")

    def test_profile_failures(self):
        w = fake_wrapper(self.tmp.name, "org.example.App")
        job, res, _ = self.job(w, tools=FakeTools(check_rc=1))
        self.assertIsNone(job)
        self.assertEqual((res["category"], res["cause"]), ("profile", "flatnix"))
        self.assertIn("--check-profile", res["reasons"][0])
        job, res, _ = self.job(self.tmp.name)
        self.assertIsNone(job)
        self.assertEqual(res["category"], "profile")
        self.assertIn("no flatnix manifest", res["reasons"][0])

    def test_hints(self):
        w = fake_wrapper(self.tmp.name, "org.example.App")
        job, _, _ = self.job(w, hints={"windowTimeout": 500, "aliveSeconds": 3})
        self.assertEqual(job["windowTimeout"], common.WINDOW_TIMEOUT_MAX_S)
        self.assertEqual(job["aliveSeconds"], 3)

    def test_fhs_control_runs_the_package_launcher(self):
        # FHS mode: the sandbox runs the launcher's init script from the
        # package's `launchers` derivation, which only works inside the FHS
        # root. The control run (the app without flatnix) runs what the
        # package itself runs: that launcher's bubblewrap script (its
        # `path` in launchers.json).
        w = fake_wrapper(self.tmp.name, "org.example.App")
        lroot = os.path.join(self.tmp.name, "launchers")
        init = os.path.join(lroot, "bin", "app")
        os.makedirs(os.path.dirname(init))
        with open(init, "w") as f:
            f.write("#!/bin/sh\n")
        bwrap = "/nix/store/y-app-bwrap"
        with open(os.path.join(lroot, "launchers.json"), "w") as f:
            json.dump(
                {
                    "errors": [],
                    "launchers": [
                        {"path": "/nix/store/z-other-bwrap", "init": init + "-1"},
                        {"path": bwrap, "init": init, "entries": ["bin/app"]},
                    ],
                },
                f,
            )
        desk = os.path.join(w, "share", "applications", "org.example.App.desktop")
        with open(desk) as f:
            text = f.read().replace("/nix/store/x-app-1/bin/app", init)
        with open(desk, "w") as f:
            f.write(text)
        job, res, _ = self.job(w, hints={"args": ["--x"]})
        self.assertIsNotNone(job, res["reasons"])
        self.assertEqual(job["command"][-3:], [init, "--new-window", "--x"])
        self.assertEqual(job["control"], [bwrap, "--new-window", "--x"])
        self.assertEqual(job["appRoot"], bwrap)
        # behind an `env` prefix too
        with open(desk, "w") as f:
            f.write(text.replace(f"-- {init}", f"-- env A=1 {init}"))
        job, res, _ = self.job(w)
        self.assertEqual(job["control"], ["env", "A=1", bwrap, "--new-window"])
        # a program that is not one of the launchers stays as it is
        with open(desk, "w") as f:
            f.write(text.replace(f"-- {init}", f"-- {lroot}/bin/other"))
        job, res, _ = self.job(w)
        self.assertEqual(job["control"], [f"{lroot}/bin/other", "--new-window"])

    def test_exec_argv(self):
        self.assertEqual(profilecheck.exec_argv("app %U --a=%%b"), ["app", "--a=%b"])
        self.assertEqual(profilecheck.exec_argv("app @@ %f @@ -n"), ["app", "-n"])


# ---------------------------------------------------------------- sandbox


class SandboxTest(unittest.TestCase):
    def proc(self, **kw):
        p = {
            "pid": 10,
            "comm": "app",
            "exe": "/nix/store/x-app-1/bin/app",
            "sandboxed": True,
            "flatpakInfoAppId": "org.example.App",
            "status": {
                "Seccomp": "2",
                "Seccomp_filters": "1",
                "NoNewPrivs": "1",
                "CapEff": "0000000000000000",
            },
            "ns": {"user": "u2", "mnt": "m2", "pid": "p2", "net": "n1"},
            "bus": {"address": "unix:path=/run/flatpak/bus", "inside": "1:2"},
            "wayland": {"display": "wayland-0", "inside": "1:5", "securityContext": True},
            "x11": False,
            "canaries": {
                ".ssh/id_canary": False,
                "Documents/canary.txt": False,
                "canary-top": False,
            },
        }
        p.update(kw)
        return p

    def report(self, *procs):
        proxy = self.proc(pid=11, comm="xdg-dbus-proxy")
        return {
            "procs": [
                *procs,
                proxy,
                {
                    "pid": 9,
                    "comm": "flatnix-run",
                    "sandboxed": False,
                    "exe": "/nix/store/r/bin/flatnix-run",
                },
            ],
            "ref": {"ns": {"user": "u1", "mnt": "m1", "pid": "p1", "net": "n1"}},
            "hostBus": "1:1",
            "hostWayland": "1:4",
        }

    def test_clean(self):
        found, fails, warns = sandbox.evaluate(
            self.report(self.proc()), "org.example.App", [], True, "/nix/store/x-app-1", 10
        )
        self.assertEqual(fails, [])
        self.assertEqual(warns, [])
        self.assertEqual(found["namespaces"]["net"], "shared")
        self.assertTrue(found["dbus"]["realBusHidden"])

    def test_violations(self):
        bad = self.proc(
            status={"Seccomp": "0", "NoNewPrivs": "0", "CapEff": "000001ffffffffff"},
            canaries={".ssh/id_canary": True, "Documents/canary.txt": True, "canary-top": False},
            bus={"address": "unix:path=/run/user/1000/bus", "inside": "1:1"},
            wayland={"display": "wayland-1", "inside": "1:4", "securityContext": False},
            flatpakInfoAppId="org.other.App",
            ns={"user": "u1", "mnt": "m1", "pid": "p1", "net": "n1"},
        )
        _found, fails, warns = sandbox.evaluate(
            self.report(bad), "org.example.App", ["xdg-documents"], False, None, None
        )
        text = "\n".join(fails)
        for want in (
            "/.flatpak-info",
            "Seccomp 0",
            "NoNewPrivs 0",
            "CapEff 000001ffffffffff",
            "shares the host's user namespace",
            "shares the host's mnt namespace",
            "shares the host's pid namespace",
            "network namespace",
            "~/.ssh/id_canary",
            "host's own bus",
            "compositor's own Wayland",
        ):
            self.assertIn(want, text)
        self.assertEqual(warns[0]["kind"], "broad-grant")

    def test_each_restriction_on_every_process(self):
        # X1 and X2 hold for every process of the app, not only the
        # inspected one; each field of X2 on its own is a FAIL
        base = self.proc()["status"]
        for field, value, want in (
            ("Seccomp", "0", "Seccomp 0"),
            ("Seccomp_filters", "0", "no seccomp filter"),
            ("NoNewPrivs", "0", "NoNewPrivs 0"),
            ("CapEff", "0000000000000400", "CapEff 0000000000000400"),
        ):
            child = self.proc(pid=20, comm="child", status={**base, field: value})
            _, fails, _ = sandbox.evaluate(
                self.report(self.proc(), child), "org.example.App", [], True, None, 10
            )
            self.assertEqual(len(fails), 1, field)
            self.assertIn(f"child (20): {want}", fails[0])
        other = self.proc(pid=20, comm="child", flatpakInfoAppId="org.other.App")
        _, fails, _ = sandbox.evaluate(
            self.report(self.proc(), other), "org.example.App", [], True, None, 10
        )
        self.assertEqual(fails, ["/.flatpak-info names org.other.App, not org.example.App"])

    def test_session_bus_without_proxy(self):
        report = self.report(self.proc())
        report["procs"] = [p for p in report["procs"] if p["comm"] != "xdg-dbus-proxy"]
        _, fails, _ = sandbox.evaluate(report, "org.example.App", [], True, None, 10)
        self.assertEqual(fails, ["a session bus without an xdg-dbus-proxy"])

    def test_bus_and_wayland_of_another_process_when_unreadable(self):
        # a process that rewrote its environment (Chromium's process title)
        # has no readable bus address or WAYLAND_DISPLAY: X5 and X6 use
        # another process of the app, and say so when none has them
        blind = self.proc(bus={"address": None, "inside": None}, wayland=None)
        raw = self.proc(
            pid=20,
            comm="helper",
            wayland={"display": "wayland-1", "inside": "1:4", "securityContext": False},
        )
        found, fails, _ = sandbox.evaluate(
            self.report(blind, raw), "org.example.App", [], True, None, 10
        )
        self.assertEqual(fails, ["connected to the compositor's own Wayland socket"])
        self.assertEqual(found["wayland"]["pid"], 20)
        found, fails, _ = sandbox.evaluate(
            self.report(blind), "org.example.App", [], True, None, 10
        )
        self.assertEqual(fails, [])
        self.assertEqual(found["unverified"], ["dbus", "wayland"])
        # never a plain PASS: X5 and X6 did not run
        found, _, warns = sandbox.evaluate(
            self.report(blind), "org.example.App", [], True, None, 10
        )
        self.assertEqual(warns, [{"kind": "sandbox-unverified", "sample": "dbus, wayland"}])
        found, _, warns = sandbox.evaluate(
            self.report(self.proc()), "org.example.App", [], True, None, 10
        )
        self.assertNotIn("unverified", found)
        self.assertEqual(warns, [])

    def test_missing_host_sockets_are_a_harness_error(self):
        # without the host's bus or Wayland socket X5 and X6 compare with
        # nothing (None == None): an ERROR, never a verdict
        for key in ("hostBus", "hostWayland"):
            report = self.report(self.proc())
            report[key] = None
            with self.assertRaisesRegex(sandbox.HarnessError, key):
                sandbox.evaluate(report, "org.example.App", [], True, None, 10)

    def test_positive_control_a_real_process_outside_any_sandbox(self):
        """The detectors fire on a real violation: appcheck.py reads a live
        child of this test, which runs in the host's namespaces with the
        host's bus and Wayland socket and sees a canary of its home. Only
        its /.flatpak-info is faked (no sandbox to put one in), so that it
        counts as a process of the app; everything else is read from /proc
        by appcheck.py itself. A second child, the app's own program
        without any /.flatpak-info, runs outside the sandbox."""
        import argparse
        import signal
        import subprocess

        import appcheck

        with tempfile.TemporaryDirectory() as d:
            home = os.path.join(d, "home")
            os.makedirs(os.path.join(home, ".ssh"))
            with open(os.path.join(home, ".ssh", "id_canary"), "w") as f:
                f.write("CANARY")
            run = os.path.join(d, "run")
            os.makedirs(run)
            for name in ("bus", "wayland-1"):
                open(os.path.join(run, name), "w").close()
            app_root = os.path.join(d, "app")
            os.makedirs(app_root)
            env = {
                "XDG_RUNTIME_DIR": run,
                "DBUS_SESSION_BUS_ADDRESS": f"unix:path={run}/bus",
                "WAYLAND_DISPLAY": "wayland-1",
            }
            # each child says when it runs and waits on its stdin; closed at
            # the end. Popen can return before the kernel has set up the
            # child's environment, and /proc/<pid>/environ is empty until then
            code = "import sys; print('up', flush=True); sys.stdin.read()"
            kids = [
                subprocess.Popen(
                    [sys.executable, "-I", "-c", code],
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    env=env,
                )
                for _ in range(2)
            ]
            try:
                for k in kids:
                    self.assertEqual(k.stdout.readline(), b"up\n")
                app, own = kids
                info = "[Application]\nname=org.example.App\n"
                real_read = appcheck.read

                def read(path, mode="r"):
                    if path == f"/proc/{app.pid}/root/.flatpak-info":
                        return info
                    return real_read(path, mode)

                args = argparse.Namespace(home=home, canary=[".ssh/id_canary"])
                with unittest.mock.patch.object(appcheck, "read", read):
                    procs = [appcheck.inspect(app.pid, args, set())]
                o = appcheck.inspect(own.pid, args, set())
                # the app's own program: its exe below the app's root
                o["exe"] = f"{app_root}/bin/app"
                procs.append(o)
                report = {
                    "procs": procs,
                    "ref": {"ns": appcheck.ns_of(os.getpid())},
                    "hostBus": appcheck.ident(f"{run}/bus"),
                    "hostWayland": appcheck.ident(f"{run}/wayland-1"),
                }
                self.assertTrue(procs[0]["sandboxed"])
                found, fails, _ = sandbox.evaluate(
                    report, "org.example.App", [], False, app_root, None
                )
            finally:
                for k in kids:
                    k.stdin.close()
                    k.wait(timeout=30)
                    k.stdout.close()
                    self.assertNotEqual(k.returncode, -signal.SIGKILL)
        text = "\n".join(fails)
        for want in (
            "shares the host's user namespace",
            "shares the host's mnt namespace",
            "shares the host's pid namespace",
            "network namespace without network access",
            "~/.ssh/id_canary is visible without a filesystem grant",
            "the session bus inside is the host's own bus socket",
            "a session bus without an xdg-dbus-proxy",
            "connected to the compositor's own Wayland socket",
            "the app's own program runs outside the sandbox",
        ):
            self.assertIn(want, text)
        self.assertNotIn("unverified", found)

    def test_window_of_an_unsandboxed_process(self):
        # the PID of a Wayland view comes from its socket: a window drawn by
        # a live process outside the sandbox is a FAIL, whatever its exe
        host = {
            "pid": 20,
            "comm": "electron",
            "sandboxed": False,
            "exe": "/nix/store/e-electron/bin/electron",
            "status": {"State": "S (sleeping)"},
            "ns": {"user": "u1", "mnt": "m1", "pid": "p1", "net": "n1"},
        }
        _, fails, _ = sandbox.evaluate(
            self.report(self.proc(), host), "org.example.App", [], True, "/nix/store/x-app-1", 20
        )
        self.assertEqual(
            fails,
            [
                "the window's process runs outside the sandbox: electron (20) "
                "/nix/store/e-electron/bin/electron"
            ],
        )
        # an exited child (a zombie) is not running anywhere
        zombie = {**host, "status": {"State": "Z (zombie)"}, "exe": None}
        _, fails, warns = sandbox.evaluate(
            self.report(self.proc(), zombie), "org.example.App", [], True, "/nix/store/x-app-1", 10
        )
        self.assertEqual((fails, warns), ([], []))
        # nor is one its parent is reaping (X, dead: a moment before the
        # /proc entry goes)
        dead = {**host, "status": {"State": "X (dead)"}, "exe": None}
        _, fails, warns = sandbox.evaluate(
            self.report(self.proc(), dead), "org.example.App", [], True, "/nix/store/x-app-1", 10
        )
        self.assertEqual((fails, warns), ([], []))

    def test_raw_wayland_socket(self):
        raw = self.proc(wayland={"display": "wayland-1", "inside": "1:9", "securityContext": False})
        _, fails, _ = sandbox.evaluate(self.report(raw), "org.example.App", [], True, None, None)
        self.assertEqual(fails, ["the Wayland socket is not a security-context socket"])

    def test_the_scope_not_the_window_pid(self):
        # an X11 window reports a PID from inside the sandbox's PID namespace;
        # the inspected process is then the scope's first sandboxed one
        found, fails, _ = sandbox.evaluate(
            self.report(self.proc(pid=42)), "org.example.App", [], True, None, 2
        )
        self.assertEqual(fails, [])
        self.assertEqual(found["inspected"]["pid"], 42)

    def test_outside(self):
        out = {"pid": 12, "comm": "app", "sandboxed": False, "exe": "/nix/store/x-app-1/bin/app"}
        _, fails, _ = sandbox.evaluate(
            self.report(self.proc(), out), "org.example.App", [], True, "/nix/store/x-app-1", None
        )
        self.assertTrue(any("outside the sandbox" in f for f in fails))
        _, fails, _ = sandbox.evaluate(self.report(), "org.example.App", [], True, None, None)
        self.assertEqual(fails, ["no process of the app runs in a sandbox"])

    def test_flatnix_spawn_is_part_of_the_launcher(self):
        # Spawn's host side (docs/spawn.md) runs outside the sandbox by design
        spawn = {
            "pid": 13,
            "comm": "flatnix-spawn",
            "sandboxed": False,
            "exe": "/nix/store/r-flatnix-run-0.1.0/bin/flatnix-spawn",
        }
        _, fails, warns = sandbox.evaluate(
            self.report(self.proc(), spawn), "org.example.App", [], True, "/nix/store/x-app-1", None
        )
        self.assertEqual((fails, warns), ([], []))
        # a program of the app's own package is never excused by its name
        fake = {**spawn, "exe": "/nix/store/x-app-1/bin/flatnix-spawn"}
        _, fails, _ = sandbox.evaluate(
            self.report(self.proc(), fake), "org.example.App", [], True, "/nix/store/x-app-1", None
        )
        self.assertTrue(any("outside the sandbox" in f for f in fails))


# ---------------------------------------------------------------- verdicts


class ResultTest(unittest.TestCase):
    def test_verdicts(self):
        r = R.new({"appId": "a"})
        self.assertEqual(R.finalize(r)["status"], "pass")
        R.warn(r, "stderr", signature="x")
        self.assertEqual(R.finalize(r)["status"], "warn")
        R.fail(r, "window", "no window")
        R.fail(r, "security", "later")
        self.assertEqual(R.finalize(r)["status"], "fail")
        self.assertEqual(r["category"], "window")
        with self.assertRaises(AssertionError):
            R.fail(r, "timeout", "not a category")
        with self.assertRaises(AssertionError):
            R.warn(r, "mystery")

    def test_retry(self):
        a = R.new({"appId": "a"})
        R.fail(a, "window", "slow")
        R.finalize(a)
        a["attempts"] = 1
        b = R.finalize(R.new({"appId": "a"}))
        b["attempts"] = 1
        m = R.merge_retry(a, b)
        self.assertEqual(m["status"], "warn")
        self.assertTrue(m["flaky"])
        self.assertEqual(m["attempts"], 2)
        self.assertEqual(m["firstAttempt"]["category"], "window")
        c = R.new({"appId": "a"})
        R.fail(c, "window", "slow again")
        m = R.merge_retry(a, R.finalize(c))
        self.assertEqual(m["status"], "fail")
        self.assertFalse(m["flaky"])

    def test_retry_is_built_on_the_second_attempt(self):
        a = R.new({"appId": "a"})
        R.fail(a, "crashed", "its window closed")
        R.finalize(a)
        b = R.new({"appId": "a"})
        R.warn(b, "stderr", signature="gtk-critical")
        R.finalize(b)
        m = R.merge_retry(a, b)
        self.assertEqual([w["kind"] for w in m["warnings"]], ["stderr", "flaky"])
        self.assertEqual(m["reasons"], [])

    def test_security_fail_stands(self):
        # a sandbox violation is never retried away: it is not flaky
        a = R.new({"appId": "a"})
        R.fail(a, "security", "the app's own program runs outside the sandbox")
        R.finalize(a)
        a["attempts"] = 1
        self.assertFalse(R.wants_retry(a))
        # and if a retry ran anyway (an ERROR first, a FAIL security
        # second, or the other way round), the violation stands
        m = R.merge_retry(a, R.finalize(R.new({"appId": "a"})))
        self.assertEqual((m["status"], m["category"], m["flaky"]), ("fail", "security", False))
        self.assertIn("the app's own program runs outside the sandbox", m["reasons"])
        base = report.merge([res("a", "pass")], {})
        cur = report.merge([m], {})
        d = report.compare(base, cur)
        self.assertEqual(len(d["securityNew"]), 1)
        self.assertTrue(report.exit_status(d, cur, "never"))

    def test_retry_past_the_deadline_keeps_the_first_attempt(self):
        # the shard ran out of time before the retry: the first attempt's
        # FAIL stands, it does not turn into an ERROR
        a = R.new({"appId": "a"})
        R.fail(a, "crashed", "its window closed")
        R.finalize(a)
        a["attempts"] = 1
        late = R.error(R.new({"appId": "a"}), f"{R.BUDGET_ERROR}: not started before the deadline")
        m = R.merge_retry(a, late)
        self.assertEqual((m["status"], m["category"], m["attempts"]), ("fail", "crashed", 1))
        self.assertIn("its window closed", m["reasons"])
        self.assertTrue(any("no retry" in x for x in m["reasons"]))
        self.assertEqual(minischema.errors(m, schema("result")), [])

    def test_retry_whose_control_runs_disagree_has_no_cause(self):
        # the app without flatnix failed in one boot and passed in the other:
        # the control runs cannot tell what the sandboxed failures are from
        def failed(cause):
            r = R.new({"appId": "a"})
            R.fail(r, "launch", "exited before a window: status 139")
            r["cause"] = cause
            r["attempts"] = 1
            return R.finalize(r)

        m = R.merge_retry(failed("environment"), failed("flatnix"))
        self.assertEqual((m["status"], m["category"], m["cause"]), ("fail", "launch", "unknown"))
        self.assertTrue(any("control run" in x for x in m["reasons"]))
        self.assertEqual(minischema.errors(m, schema("result")), [])
        m = R.merge_retry(failed("flatnix"), failed("flatnix"))
        self.assertEqual(m["cause"], "flatnix")

    def test_control_run_cause(self):
        # the app's command without flatnix passed: the sandbox is the
        # difference; it failed too: the app or the environment
        self.assertEqual(R.control_cause(True, None), "flatnix")
        self.assertEqual(R.control_cause(False, "1"), "environment")
        self.assertEqual(R.control_cause(False, None), "environment")
        # the command could not be found or run at all outside flatnix (an
        # FHS app's inner script needs its FHS root): no verdict
        self.assertEqual(R.control_cause(False, "127"), "unknown")
        self.assertEqual(R.control_cause(False, "126"), "unknown")

    def test_which_are_retried(self):
        def r(status, cat=None, reasons=()):
            x = R.new({"appId": "a"})
            x.update(status=status, category=cat, reasons=list(reasons))
            return x

        self.assertTrue(R.wants_retry(r("fail", "window")))
        self.assertTrue(R.wants_retry(r("error", "infra", ["harness: x"])))
        self.assertFalse(R.wants_retry(r("fail", "mapping")))
        self.assertFalse(R.wants_retry(r("fail", "security")))
        self.assertFalse(R.wants_retry(r("fail", "profile")))
        self.assertFalse(R.wants_retry(r("error", "infra", ["shard-time-budget: late"])))
        self.assertFalse(R.wants_retry(r("pass")))


def res(app_id, status, category=None, rank=1, **kw):
    r = R.new({"appId": app_id, "rank": rank})
    r.update(status=status, category=category, **kw)
    return r


class DiskTest(unittest.TestCase):
    """The guest's disk during a run (appmatrix/disk.py): a full disk is one
    infrastructure cause, and the reset between apps leaves only what the
    session had when it started."""

    DF = (
        "Filesystem     1048576-blocks  Used Available Capacity Mounted on\n"
        "/dev/vda                 7934  7801       0     100% /\n"
        "/dev/vda                 7934  7801       0     100% /\n"
        "tmpfs                    2000    10    1990       1% /run\n"
    )

    def test_parse_df(self):
        self.assertEqual(disk.parse_df(self.DF), {"/": 0, "/run": 1990})
        self.assertEqual(disk.parse_df(""), {})
        self.assertEqual(disk.parse_df("garbage\nmore garbage here\n"), {})

    def test_short_of_space(self):
        self.assertEqual(disk.short_of_space({"/": 0, "/run": 1990}), ["/ (0 MiB free)"])
        self.assertEqual(disk.short_of_space({"/": disk.MIN_FREE_MIB}), [])
        self.assertEqual(disk.short_of_space({}), [])

    def test_enospc_in_text(self):
        self.assertTrue(disk.mentions_enospc("echo: write error: No space left on device"))
        self.assertTrue(disk.mentions_enospc("OSError: [Errno 28] ENOSPC"))
        self.assertFalse(disk.mentions_enospc("command failed with status 1"))

    def test_disk_full_error_is_one_cause_and_retried(self):
        # the cascade of the weekly run: the harness's own write fails
        why = disk.harness_error(
            Exception(
                "command `echo PRIVATE-KEY > ~/.ssh/id_vmtest` failed: "
                "write error: No space left on device"
            )
        )
        self.assertTrue(why.startswith(R.DISK_FULL_ERROR), why)
        r = R.error(R.new({"appId": "a"}), why)
        self.assertTrue(R.wants_retry(r))
        other = disk.harness_error(RuntimeError("sway does not answer"))
        self.assertEqual(other, "harness: RuntimeError: sway does not answer")

    def test_full_disk_alone_is_a_retried_error(self):
        r = R.new({"appId": "a"})
        R.disk_full(r, "/ (3 MiB free)")
        R.finalize(r)
        self.assertEqual(r["status"], "error")
        self.assertTrue(R.had_full_disk(r))
        self.assertTrue(R.wants_retry(r))

    def test_full_disk_keeps_a_sandbox_violation(self):
        """An app that fills the guest's disk after a sandbox violation does
        not turn the violation into a retried ERROR a clean retry replaces."""
        first = R.new({"appId": "a"})
        first["attempts"] = 1
        R.fail(first, "security", "read the canary ~/.ssh/id_canary")
        R.disk_full(first, "/ (3 MiB free)")
        R.finalize(first)
        self.assertEqual((first["status"], first["category"]), ("fail", "security"))
        self.assertTrue(R.had_full_disk(first))
        self.assertFalse(R.wants_retry(first))
        second = R.finalize(R.new({"appId": "a"}))
        final = R.merge_retry(first, second)
        self.assertEqual((final["status"], final["category"]), ("fail", "security"))

    def test_full_disk_keeps_a_recorded_fail(self):
        # the control run's disk check after the sandboxed run's FAIL
        r = R.new({"appId": "a"})
        R.fail(r, "window", "no window within 60 s")
        R.disk_full(r, "/home (10 MiB free)")
        R.finalize(r)
        self.assertEqual((r["status"], r["category"]), ("fail", "window"))
        self.assertIn(f"{R.DISK_FULL_ERROR}: /home (10 MiB free)", r["reasons"])
        self.assertTrue(R.wants_retry(r))

    def test_report_names_a_full_disk_once(self):
        def err(i, why):
            r = R.error(R.new({"appId": str(i)}), why)
            r["attempts"] = 1
            return r

        cur = report.merge(
            [err(i, f"{R.DISK_FULL_ERROR}: / (0 MiB free)") for i in range(3)]
            + [err(9, "harness: x")],
            {},
        )
        why = report.exit_status(report.compare(None, cur), cur, "never")
        self.assertEqual(len(why), 1)
        self.assertIn("3 of them: the guest's disk was full", why[0])

    def test_home_reset(self):
        """The reset deletes what appeared since the snapshot, down to three
        levels (an app's data under ~/.var/app/<id>, ~/.cache/<x>,
        ~/.local/share/<x>), and keeps the session's own files."""
        import subprocess

        with tempfile.TemporaryDirectory() as tmp:
            home = os.path.join(tmp, "home dir")
            lst = os.path.join(tmp, "home.list")

            def mk(rel, text="x"):
                path = os.path.join(home, rel)
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w", encoding="utf-8") as f:
                    f.write(text)

            for rel in (
                ".ssh/id_vmtest",
                "secret.txt",
                ".var/app/org.other.App/secret",
                ".local/state/wireplumber/default-nodes",
            ):
                mk(rel)
            # what a desktop user's home has: some programs create a file in
            # ~/.config and never the directory
            subprocess.run(["sh", "-c", disk.home_dirs_cmd(home)], check=True)
            subprocess.run(["sh", "-c", disk.home_snapshot_cmd(home, lst)], check=True)
            for rel in (
                ".ssh/id_canary",
                ".var/app/org.example.Big/cache/blob",
                ".cache/chromium/x",
                ".config/Signal/Local State",
                ".local/share/Steam/ubuntu12_32/steam",
                "Documents/canary.txt",
                "new top",
                "line\nbreak",
                ".local/state/wireplumber/restore-stream",
            ):
                mk(rel)
            subprocess.run(["sh", "-c", disk.home_reset_cmd(home, lst)], check=True)
            left = sorted(
                os.path.relpath(os.path.join(d, f), home) for d, _, fs in os.walk(home) for f in fs
            )
            self.assertEqual(
                left,
                [
                    ".local/state/wireplumber/default-nodes",
                    # deeper than three levels in a directory the session had
                    ".local/state/wireplumber/restore-stream",
                    ".ssh/id_vmtest",
                    ".var/app/org.other.App/secret",
                    "secret.txt",
                ],
            )
            self.assertFalse(os.path.exists(os.path.join(home, "Documents")))
            for empty in (".cache", ".config", ".local/share"):
                self.assertEqual(os.listdir(os.path.join(home, empty)), [], empty)


class ReportTest(unittest.TestCase):
    def test_compare(self):
        base = report.merge(
            [
                res("a", "pass"),
                res("b", "fail", "window"),
                res("c", "warn", warnings=[{"kind": "stderr", "signature": "gtk-critical"}]),
                res("d", "skip", "not-in-binary-cache"),
                res("e", "pass", times={"launchToWindowMs": 2000}),
                res("gone", "pass"),
                res("s", "fail", "security"),
            ],
            {"flatnix": "f1", "nixpkgs": "n1"},
        )
        cur = report.merge(
            [
                res("a", "fail", "crashed", cause="flatnix", reasons=["exited"]),
                res("b", "pass"),
                res("c", "warn", warnings=[{"kind": "stderr", "signature": "qt-fatal"}]),
                res("d", "fail", "launch", cause="flatnix"),
                res("e", "pass", times={"launchToWindowMs": 9000}),
                res("new", "pass"),
                res("s", "fail", "security"),
                res("t", "fail", "security", reasons=["seccomp"]),
            ],
            {"flatnix": "f2", "nixpkgs": "n1"},
        )
        d = report.compare(base, cur)
        self.assertEqual([x["appId"] for x in d["regressions"]], ["a", "d"])
        # a regression names both runs' revisions
        self.assertEqual(
            d["regressions"][0]["revisions"], {"before": ["f1", "n1"], "after": ["f2", "n1"]}
        )
        self.assertEqual([x["appId"] for x in d["improvements"]], ["b"])
        self.assertEqual(d["newWarnings"], [{"appId": "c", "kinds": ["stderr:qt-fatal"]}])
        self.assertEqual([x["appId"] for x in d["slower"]], ["e"])
        self.assertEqual([x["appId"] for x in d["added"]], ["new", "t"])
        self.assertEqual([x["appId"] for x in d["removed"]], ["gone"])
        self.assertEqual(d["securityNew"], [])  # t is new: no baseline to compare with
        self.assertEqual(report.exit_status(d, cur, "never"), [])
        self.assertEqual(len(report.exit_status(d, cur, "regression")), 1)

    def test_new_denied_destination_is_a_new_warning(self):
        base = report.merge(
            [
                res(
                    "a",
                    "warn",
                    dbusDenials=[{"dest": "x.Y", "member": "m", "verdict": "denied", "count": 1}],
                )
            ],
            {},
        )
        cur = report.merge(
            [
                res(
                    "a",
                    "warn",
                    dbusDenials=[
                        {"dest": "x.Y", "member": "m", "verdict": "denied", "count": 7},
                        {"dest": "x.Z", "member": "m", "verdict": "hidden", "count": 1},
                    ],
                )
            ],
            {},
        )
        self.assertEqual(
            report.compare(base, cur)["newWarnings"], [{"appId": "a", "kinds": ["dbus:x.Z"]}]
        )

    def test_parity_denial_is_not_a_new_warning(self):
        # a denial Flatpak's proxy makes too is information (flatpakbus)
        base = report.merge([res("a", "pass")], {})
        deny = {"member": "m", "verdict": "hidden", "count": 1}
        cur = report.merge(
            [
                res(
                    "a",
                    "warn",
                    dbusDenials=[
                        {"dest": "x.Parity", "flatpak": "refuses", **deny},
                        {"dest": "x.Narrower", "flatpak": "allows", **deny},
                        {"dest": "x.Unknown", "flatpak": "unknown", **deny},
                    ],
                )
            ],
            {},
        )
        self.assertEqual(
            report.compare(base, cur)["newWarnings"],
            [{"appId": "a", "kinds": ["dbus:x.Narrower", "dbus:x.Unknown"]}],
        )

    def test_parity_denials_listed(self):
        deny = {"member": "a.B.Get", "verdict": "hidden", "flatpak": "refuses"}
        doc = report.merge(
            [
                res("a", "pass", dbusDenials=[{"dest": "x.P", "count": 2, **deny}]),
                res(
                    "b",
                    "warn",
                    dbusDenials=[
                        {"dest": "x.P", "count": 3, **deny},
                        {"dest": "x.Q", "count": 1, **deny},
                        {"dest": "x.N", "count": 1, **{**deny, "flatpak": "allows"}},
                    ],
                ),
            ],
            {},
        )
        rows = report.parity_denials(doc)
        self.assertEqual(
            [(r["dest"], r["apps"], r["count"]) for r in rows],
            [("x.P", ["a", "b"], 5), ("x.Q", ["b"], 1)],
        )
        diff = report.compare(None, doc)
        md = report.render_md(doc, diff)
        self.assertIn(report.PARITY_TITLE, md)
        self.assertIn("| `x.P` a.B.Get | 2: a, b | 5 |", md)
        self.assertNotIn("x.N", md)
        page = report.render_html(doc, diff, "/nonexistent", {})
        self.assertIn("x.Q", page)
        self.assertNotIn(
            report.PARITY_TITLE, report.render_md(report.merge([res("c", "pass")], {}), diff)
        )

    def test_app_no_longer_sandboxed_is_a_regression(self):
        # an app the last run tested that flatnix now passes through
        # unsandboxed (an exclude or a passthrough that was not there)
        base = report.merge(
            [res("a", "pass"), res("b", "skip", "not-sandboxed"), res("c", "fail", "launch")], {}
        )
        cur = report.merge(
            [
                res("a", "skip", "not-sandboxed", reasons=["passed through"]),
                res("b", "skip", "not-sandboxed"),
                res("c", "skip", "not-sandboxed"),
            ],
            {},
        )
        d = report.compare(base, cur)
        self.assertEqual([x["appId"] for x in d["regressions"]], ["a", "c"])

    def test_flaky_and_errors_are_not_regressions(self):
        base = report.merge([res("a", "pass"), res("b", "pass")], {})
        cur = report.merge(
            [
                res("a", "warn", flaky=True, warnings=[{"kind": "flaky"}]),
                res("b", "error", "infra"),
            ],
            {},
        )
        d = report.compare(base, cur)
        self.assertEqual(d["regressions"], [])
        self.assertEqual(d["newWarnings"], [])

    def test_failure_without_flatnix_too_is_not_a_regression(self):
        # the control run without flatnix failed as well: the app or the
        # test environment, not flatnix; listed, but it does not fail the run
        base = report.merge([res("a", "warn"), res("b", "pass")], {})
        cur = report.merge(
            [
                res("a", "fail", "window", cause="environment"),
                res("b", "fail", "window", cause="flatnix"),
            ],
            {},
        )
        d = report.compare(base, cur)
        self.assertEqual([r["appId"] for r in d["regressions"]], ["b"])
        self.assertEqual([r["appId"] for r in d["excused"]], ["a"])

    def test_only_an_app_that_works_without_flatnix_is_a_regression(self):
        """The owner's rule for the scheduled runs: red only for an app that
        works without flatnix and not with it. A result that does not show
        that is listed with the reason."""
        base = report.merge([res(a, "pass") for a in "abcdef"], {})
        cur = report.merge(
            [
                res("a", "fail", "launch", cause="flatnix"),
                res("b", "fail", "build", cause="environment"),
                res("c", "fail", "launch", cause="environment"),
                res("d", "fail", "launch", cause="unknown"),
                res("e", "fail", "mapping"),
                res("f", "skip", "not-in-binary-cache"),
            ],
            {},
        )
        d = report.compare(base, cur)
        self.assertEqual([r["appId"] for r in d["regressions"]], ["a"])
        self.assertEqual(
            {r["appId"]: r["excuse"] for r in d["excused"]},
            {
                "b": "does not build in nixpkgs",
                "c": "fails without flatnix too",
                "d": "not shown to work without flatnix",
                "e": "not shown to work without flatnix",
            },
        )
        md = report.render_md(cur, d)
        self.assertIn("| pass | fail launch | not shown to work without flatnix", md)

    def test_known_flaky_app_is_not_a_regression(self):
        base = report.merge([res("a", "pass"), res("b", "pass"), res("c", "pass")], {})
        cur = report.merge(
            [
                res("a", "fail", "launch", cause="flatnix"),
                res("b", "fail", "launch", cause="flatnix"),
                res("c", "fail", "security", cause="flatnix"),
            ],
            {},
        )
        d = report.compare(base, cur, {"a", "c"})
        self.assertEqual([r["appId"] for r in d["flaky"]], ["a"])
        # not flaky, and a sandbox violation of a flaky app: regressions
        self.assertEqual([r["appId"] for r in d["regressions"]], ["b", "c"])
        self.assertEqual(len(d["securityNew"]), 1)
        self.assertIn("## New failures of apps known to be flaky", report.render_md(cur, d))
        # without the marker, a is a regression too
        d = report.compare(base, cur)
        self.assertEqual([r["appId"] for r in d["regressions"]], ["a", "b", "c"])
        self.assertEqual(d["flaky"], [])

    def test_security_regression_and_errors(self):
        base = report.merge([res("a", "pass")], {})
        cur = report.merge([res("a", "fail", "security", reasons=["seccomp"])], {})
        d = report.compare(base, cur)
        self.assertEqual(len(d["securityNew"]), 1)
        self.assertIn("security", report.exit_status(d, cur, "never")[0])
        many = report.merge(
            [res(str(i), "error", "infra") for i in range(3)] + [res("x", "pass")], {}
        )
        self.assertIn("ERROR", report.exit_status(report.compare(None, many), many, "never")[0])

    def test_merge_keeps_the_later_attempt_and_ranks(self):
        doc = report.merge(
            [
                res("b", "fail", "window", rank=2),
                res("a", "pass", rank=5),
                res("b", "pass", rank=2),
            ],
            {},
        )
        self.assertEqual(
            [(r["appId"], r["status"]) for r in doc["apps"]], [("b", "pass"), ("a", "pass")]
        )
        self.assertEqual(doc["run"]["counts"]["pass"], 2)


# ------------------------------------------------------- Flathub ranking


def quiet(fn, *args, **kw):
    """fn(...) with the command's progress messages swallowed."""
    with contextlib.redirect_stderr(io.StringIO()), contextlib.redirect_stdout(io.StringIO()):
        return fn(*args, **kw)


def hit(app_id, installs=1000, runtime="org.gnome.Platform/x86_64/49", **kw):
    return {
        "app_id": app_id,
        "name": app_id.rsplit(".", 1)[-1],
        "installs_last_month": installs,
        "is_free_license": True,
        "type": "desktop-application",
        "runtime": runtime,
        **kw,
    }


class FlathubTest(unittest.TestCase):
    def test_pages_and_snapshot(self):
        calls = []

        def fetch(url):
            calls.append(url)
            page = int(url.split("page=")[1].split("&")[0])
            hits = [hit(f"org.example.App{page}x{i}", 1000 - i) for i in range(100)]
            return {"hits": hits, "totalHits": 250, "totalPages": 3}

        hits, total = flathub.fetch_popular(150, fetch)
        self.assertEqual((len(hits), total, len(calls)), (150, 250, 2))
        self.assertTrue(calls[0].endswith("/collection/popular?page=1&per_page=100"))
        snap = flathub.snapshot(hits, total, "2026-12-17T00:00:00Z")
        self.assertEqual([a["rank"] for a in snap["apps"]], list(range(1, 151)))
        self.assertEqual(snap["apps"][0]["appId"], "org.example.App1x0")
        self.assertEqual(snap["count"], 150)
        self.assertEqual(snap["source"], flathub.POPULAR)
        self.assertEqual(minischema.errors(snap, schema("popular")), [])

    def test_last_page_and_empty_page(self):
        pages = {1: [hit("a.b.C"), hit("a.b.D")], 2: []}
        hits, total = flathub.fetch_popular(
            100, lambda u: {"hits": pages[int(u.split("page=")[1][0])], "totalHits": 2}
        )
        self.assertEqual([h["app_id"] for h in hits], ["a.b.C", "a.b.D"])
        self.assertEqual(total, 2)

    def test_runtime_family(self):
        self.assertEqual(flathub.runtime_family("org.kde.Platform/x86_64/6.9"), "org.kde.Platform")
        self.assertEqual(flathub.runtime_family(None), "unknown")


# --------------------------------------------------------- the app table


class MappingTest(unittest.TestCase):
    def test_reverse_aliases_plain_name_first(self):
        rev = mapping.reverse_aliases(
            {
                "byPname": {
                    "firefox-bin": "org.mozilla.firefox",
                    "firefox": "org.mozilla.firefox",
                    "firefox-esr": "org.mozilla.firefox",
                }
            }
        )
        self.assertEqual(rev["org.mozilla.firefox"][0], "firefox")

    def test_guesses(self):
        self.assertIn("text-editor", mapping.guess_names("org.gnome.TextEditor"))
        self.assertIn("localsend", mapping.guess_names("org.localsend.localsend_app"))
        self.assertIn("loupe", mapping.guess_names("org.gnome.Loupe"))
        # nixpkgs' `boxes` and `weather` are other programs
        self.assertEqual(mapping.guess_names("org.gnome.Boxes")[0], "gnome-boxes")
        self.assertEqual(mapping.guess_names("org.gnome.SimpleScan")[0], "gnome-simplescan")
        self.assertEqual(mapping.guess_names("org.kde.okular")[0], "kdePackages.okular")
        self.assertNotIn("gnome-localsend", mapping.guess_names("org.localsend.localsend_app"))

    def test_propose_order(self):
        rev = {"org.example.App": ["example-app"]}
        self.assertEqual(
            mapping.propose("org.example.App", rev, lambda n: n in ("example-app", "app")),
            ("example-app", "alias"),
        )
        self.assertEqual(
            mapping.propose("org.example.Thing", rev, lambda n: n == "thing"), ("thing", "guess")
        )
        self.assertIsNone(mapping.propose("org.example.None", rev, lambda n: False))

    def test_merge_keeps_curated_and_drops_once(self):
        pop = {"apps": [{"appId": "a.b.Keep"}, {"appId": "a.b.New"}, {"appId": "a.b.Back"}]}
        apps = {
            "schemaVersion": 1,
            "apps": {
                "a.b.Keep": {"attr": "keep", "mapping": "curated", "why": "by hand"},
                "a.b.Gone": {"attr": "gone", "mapping": "alias"},
                "a.b.Old": {"attr": "old", "mapping": "alias", "dropped": True},
                "a.b.Back": {"attr": "back", "mapping": "alias", "dropped": True},
            },
        }
        doc, log = mapping.merge_rows(pop, apps, {}, lambda n: n == "new")
        rows = doc["apps"]
        self.assertEqual(rows["a.b.Keep"]["mapping"], "curated")
        self.assertEqual(rows["a.b.New"], {"attr": "new", "mapping": "guess"})
        self.assertEqual(rows["a.b.Back"], {"attr": "back", "mapping": "alias"})
        self.assertTrue(rows["a.b.Gone"]["dropped"])
        self.assertNotIn("a.b.Old", rows)
        self.assertEqual(list(rows)[:3], ["a.b.Keep", "a.b.New", "a.b.Back"])
        self.assertTrue(any("removed" in x for x in log))
        self.assertEqual(minischema.errors(doc, schema("apps")), [])

    def test_unresolved_is_a_skip_to_review(self):
        doc, _ = mapping.merge_rows({"apps": [{"appId": "a.b.X"}]}, {"apps": {}}, {}, lambda n: 0)
        self.assertEqual(doc["apps"]["a.b.X"]["skip"], "not-in-nixpkgs")
        self.assertEqual(minischema.errors(doc, schema("apps")), [])

    def test_lint(self):
        pop = {"apps": [{"appId": "a.b.C"}, {"appId": "a.b.D"}]}
        apps = {
            "apps": {"a.b.C": {"skip": "no-window"}, "x.y.Z": {"attr": "z", "mapping": "alias"}}
        }
        errs = mapping.lint_rows(pop, apps)
        self.assertTrue(any("a skip needs a `why`" in e for e in errs), errs)
        self.assertTrue(any("x.y.Z: not in popular.json" in e for e in errs), errs)
        self.assertTrue(any("no row for a.b.D" in e for e in errs), errs)

    def test_checked_in_tables(self):
        pop = common.load_json(os.path.join(HERE, "popular.json"))
        apps = common.load_json(os.path.join(HERE, "apps.json"))
        self.assertEqual(minischema.errors(pop, schema("popular")), [])
        self.assertEqual(minischema.errors(apps, schema("apps")), [])
        self.assertEqual(mapping.lint_rows(pop, apps), [])
        self.assertEqual(pop["count"], len(pop["apps"]))
        self.assertEqual([a["rank"] for a in pop["apps"]], list(range(1, pop["count"] + 1)))
        # a row marked `alias` is one lib/data/aliases.json maps to this ID
        # (by pname, desktop ID or program name)
        aliases = common.load_json(os.path.join(HERE, "..", "..", "lib", "data", "aliases.json"))
        aliased = {i for table in aliases.values() for i in table.values()}
        for app_id, row in apps["apps"].items():
            if row.get("mapping") == "alias":
                self.assertIn(app_id, aliased)


# ------------------------------------------------- the expected verdicts


def exp(**apps):
    return {"schemaVersion": 1, "source": {"run": "https://x", "date": "2026-12-18"}, "apps": apps}


class UntestedTest(unittest.TestCase):
    """A run in which many apps could not be tested says nothing: red."""

    def why(self, *apps, share=0.1, known=frozenset()):
        doc = report.merge([*apps, *(res(f"a.b.P{i}", "pass") for i in range(18))], {})
        return report.exit_status(report.compare(None, doc), doc, "regression", share, known)

    def test_few_are_listed_only(self):
        few = [res(f"a.b.C{i}", "fail", "build", cause="environment") for i in range(2)]
        self.assertEqual(self.why(*few), [])

    def test_many_fail_the_report_whatever_stopped_them(self):
        for kind, bad in (
            ("do not build in nixpkgs", ("fail", "build", "environment")),
            # the VM is broken: the control runs fail as well
            ("fail without flatnix too", ("fail", "window", "environment")),
            ("not shown to work without flatnix", ("fail", "launch", "unknown")),
            ("ended in ERROR (infrastructure)", ("error", "infra", None)),
            # the binary cache is gone: the build gate skips them all
            ("skipped (not-in-binary-cache)", ("skip", "not-in-binary-cache", None)),
        ):
            st, cat, cause = bad
            many = [res(f"a.b.C{i}", st, cat, cause=cause) for i in range(3)]
            self.assertEqual(self.why(*many), [f"3 of 21 apps could not be tested: 3 {kind}"])

    def test_reasons_add_up(self):
        why = self.why(
            res("a.b.C1", "error", "infra"),
            res("a.b.C2", "fail", "build", cause="environment"),
            res("a.b.C3", "skip", "attr-error"),
        )
        self.assertEqual(len(why), 1)
        self.assertTrue(why[0].startswith("3 of 21 apps could not be tested: "), why)

    def test_what_is_known_or_decided_does_not_count(self):
        # apps that expected.json records as failing or skipped, and skips
        # that a person or flatnix decided
        many = [res(f"a.b.C{i}", "fail", "window", cause="environment") for i in range(3)]
        self.assertEqual(self.why(*many, known={"a.b.C0", "a.b.C1", "a.b.C2"}), [])
        many = [res(f"a.b.C{i}", "skip", "not-in-nixpkgs") for i in range(9)]
        many += [res(f"a.b.D{i}", "skip", "not-sandboxed") for i in range(9)]
        self.assertEqual(self.why(*many), [])

    def test_a_run_without_any_test(self):
        gone = [res(f"a.b.C{i}", "skip", "not-in-binary-cache") for i in range(9)]
        doc = report.merge(gone, {})
        why = report.exit_status(report.compare(None, doc), doc, "regression")
        self.assertEqual(why, ["9 of 9 apps could not be tested: 9 skipped (not-in-binary-cache)"])

    def test_failures_of_flatnix_are_a_result(self):
        many = [res(f"a.b.C{i}", "fail", "launch", cause="flatnix") for i in range(9)]
        self.assertEqual(self.why(*many), [])


class ExpectedTest(unittest.TestCase):
    WANT = exp(
        **{
            "a.b.Pass": {"verdict": "pass"},
            "a.b.Warn": {"verdict": "warn", "warnings": ["broad-grant"]},
            "a.b.Fail": {
                "verdict": "fail",
                "detail": "launch",
                "category": "known-issue",
                "link": "docs/compatibility.md",
                "why": "the default X11 policy",
            },
            "a.b.Skip": {
                "verdict": "skip",
                "detail": "no-window",
                "category": "not-flatnix",
                "why": "a daemon, no window",
            },
            "a.b.Gone": {"verdict": "pass"},
        }
    )

    def run_(self, *results, strict_warn=False):
        return expected.compare(self.WANT, report.merge(list(results), {}), strict_warn)

    def ids(self, diff, key):
        return [d["appId"] for d in diff[key]]

    def test_same_verdicts_are_quiet(self):
        d = self.run_(
            res("a.b.Pass", "pass"),
            res("a.b.Warn", "warn", warnings=[{"kind": "broad-grant"}]),
            res("a.b.Fail", "fail", "launch"),
            res("a.b.Skip", "skip", "no-window"),
        )
        for key in ("worse", "better", "changed", "newWarnings", "notCompared", "added"):
            self.assertEqual(d[key], [], key)
        self.assertEqual(d["missing"], ["a.b.Gone"])
        self.assertEqual(expected.failures(d), [])

    def test_worse(self):
        d = self.run_(
            res("a.b.Pass", "fail", "window", cause="flatnix", reasons=["no window"]),
            res("a.b.Warn", "fail", "crashed", cause="environment"),
            res("a.b.Gone", "fail", "launch", cause="unknown"),
        )
        self.assertEqual(self.ids(d, "worse"), ["a.b.Gone", "a.b.Pass", "a.b.Warn"])
        # listed, not fatal: a FAIL the control run without flatnix shares,
        # and one whose control run could not start the app
        self.assertEqual([x["appId"] for x in expected.failures(d)], ["a.b.Pass"])
        self.assertEqual(d["worse"][1]["expected"], "pass")
        self.assertEqual(d["worse"][1]["actual"], "fail window")
        self.assertEqual(d["worse"][1]["reason"], "no window")

    def test_unsandboxed_is_worse(self):
        d = self.run_(res("a.b.Pass", "skip", "not-sandboxed"))
        self.assertEqual(self.ids(d, "worse"), ["a.b.Pass"])
        self.assertEqual(len(expected.failures(d)), 1)

    def test_security_fail_is_always_worse(self):
        # a sandbox violation is never the environment's fault, even when
        # the control run without flatnix failed too (as report.compare)
        d = self.run_(res("a.b.Pass", "fail", "security", cause="environment"))
        self.assertEqual(self.ids(d, "worse"), ["a.b.Pass"])
        self.assertEqual([x["appId"] for x in expected.failures(d)], ["a.b.Pass"])
        # an expected FAIL of another step that now violates the sandbox
        d = self.run_(res("a.b.Fail", "fail", "security", cause="flatnix"))
        self.assertEqual(self.ids(d, "worse"), ["a.b.Fail"])
        self.assertEqual(d["changed"], [])
        self.assertEqual(len(expected.failures(d)), 1)
        # an expected SKIP that is now tested and violates the sandbox
        want = copy.deepcopy(self.WANT)
        want["apps"]["a.b.Skip"]["detail"] = "not-sandboxed"
        d = expected.compare(want, report.merge([res("a.b.Skip", "fail", "security")], {}))
        self.assertEqual(self.ids(d, "worse"), ["a.b.Skip"])
        self.assertEqual(d["changed"], [])
        self.assertEqual(len(expected.failures(d)), 1)
        # an expected security FAIL that still is one is quiet
        want["apps"]["a.b.Fail"]["detail"] = "security"
        d = expected.compare(want, report.merge([res("a.b.Fail", "fail", "security")], {}))
        self.assertEqual((d["worse"], d["changed"]), ([], []))

    def test_annotation_is_escaped(self):
        # a reason with a newline must not start a workflow command of its own
        buf = io.StringIO()
        with unittest.mock.patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}):
            with contextlib.redirect_stdout(buf):
                cli.gh_error("app matrix: worse, now", "a.b: 50% done\n::add-mask::x\r")
        self.assertEqual(
            buf.getvalue(),
            "::error title=app matrix%3A worse%2C now::a.b: 50%25 done%0A::add-mask::x%0D\n",
        )

    FLAKY = {"why": "crashes now and then without flatnix too", "link": "https://example.org/e"}

    def test_flaky_is_listed_not_worse(self):
        want = copy.deepcopy(self.WANT)
        want["apps"]["a.b.Pass"]["flaky"] = self.FLAKY
        crash = res("a.b.Pass", "fail", "launch", cause="flatnix", reasons=["exit 139"])
        d = expected.compare(want, report.merge([crash], {}))
        self.assertEqual(d["worse"], [])
        self.assertEqual(self.ids(d, "flaky"), ["a.b.Pass"])
        self.assertEqual(d["flaky"][0]["link"], "https://example.org/e")
        self.assertEqual(expected.failures(d), [])
        md = "\n".join(expected.render_md(d, "tests/apps/expected.json"))
        self.assertIn("1 known flaky", md)
        self.assertIn("### Worse than expected, known flaky", md)
        self.assertIn("evidence: https://example.org/e", md)
        # the marker is what excuses it: the same run without it is worse
        d = self.run_(crash)
        self.assertEqual(self.ids(d, "worse"), ["a.b.Pass"])
        self.assertEqual(d["flaky"], [])
        # a sandbox violation, or the app no longer sandboxed, still is
        for r in (res("a.b.Pass", "fail", "security"), res("a.b.Pass", "skip", "not-sandboxed")):
            d = expected.compare(want, report.merge([r], {}))
            self.assertEqual(self.ids(d, "worse"), ["a.b.Pass"], r["status"])
            self.assertEqual(d["flaky"], [])
        # a flaky app that passes is quiet
        d = expected.compare(want, report.merge([res("a.b.Pass", "pass")], {}))
        self.assertEqual((d["worse"], d["flaky"]), ([], []))
        self.assertEqual(expected.flaky_apps(want), {"a.b.Pass"})

    def test_flaky_schema_and_lint(self):
        good = copy.deepcopy(self.WANT)
        good["apps"]["a.b.Warn"]["flaky"] = self.FLAKY
        self.assertEqual(minischema.errors(good, schema("expected")), [])
        for broken in (
            {"why": "no link here"},
            {"link": "https://example.org/e"},
            "flaky",
            {**self.FLAKY, "x": 1},
        ):
            bad = copy.deepcopy(self.WANT)
            bad["apps"]["a.b.Pass"]["flaky"] = broken
            self.assertTrue(minischema.errors(bad, schema("expected")), broken)
        bad = copy.deepcopy(self.WANT)
        bad["apps"]["a.b.Fail"]["flaky"] = self.FLAKY
        pop = {"apps": [{"appId": a} for a in bad["apps"]]}
        errs = expected.lint(bad, pop)
        self.assertTrue(any("a.b.Fail: `flaky` belongs to a PASS or WARN" in e for e in errs), errs)

    def test_unfree_policy_is_not_compared(self):
        d = self.run_(res("a.b.Pass", "skip", "unfree-policy"))
        self.assertEqual(self.ids(d, "notCompared"), ["a.b.Pass"])
        self.assertEqual(d["changed"], [])

    def test_lint_detail(self):
        bad = copy.deepcopy(self.WANT)
        bad["apps"]["a.b.Skip"]["detail"] = "not-in-nixpkg"
        bad["apps"]["a.b.Fail"]["detail"] = "lunch"
        pop = {"apps": [{"appId": a} for a in bad["apps"]]}
        errs = expected.lint(bad, pop)
        self.assertTrue(
            any("a.b.Skip: unknown skip reason `not-in-nixpkg`" in e for e in errs), errs
        )
        self.assertTrue(any("a.b.Fail: unknown fail category `lunch`" in e for e in errs), errs)
        self.assertEqual(expected.lint(self.WANT, pop), [])

    def test_better(self):
        d = self.run_(res("a.b.Fail", "warn"), res("a.b.Skip", "pass"))
        self.assertEqual(self.ids(d, "better"), ["a.b.Fail", "a.b.Skip"])
        self.assertEqual(d["worse"], [])

    def test_not_compared(self):
        # ERROR is the infrastructure; the build gate's skip on another
        # nixpkgs says nothing about the app under flatnix
        d = self.run_(
            res("a.b.Pass", "error", "infra"),
            res("a.b.Warn", "skip", "not-in-binary-cache"),
        )
        self.assertEqual(self.ids(d, "notCompared"), ["a.b.Pass", "a.b.Warn"])
        self.assertEqual(d["worse"], [])

    def test_changed(self):
        d = self.run_(
            res("a.b.Fail", "fail", "window"),
            res("a.b.Skip", "skip", "not-in-nixpkgs"),
        )
        self.assertEqual(self.ids(d, "changed"), ["a.b.Fail", "a.b.Skip"])
        self.assertEqual(d["worse"], [])

    def test_warnings(self):
        w = [{"kind": "broad-grant"}, {"kind": "stderr", "signature": "gtk-critical"}]
        d = self.run_(res("a.b.Pass", "warn", warnings=w), res("a.b.Warn", "warn", warnings=w))
        # PASS to WARN works: new kinds, not worse ...
        self.assertEqual(d["worse"], [])
        self.assertEqual(
            {x["appId"]: x["kinds"] for x in d["newWarnings"]},
            {"a.b.Pass": ["broad-grant", "gtk-critical"], "a.b.Warn": ["gtk-critical"]},
        )
        # ... unless --strict-warn
        d = self.run_(res("a.b.Pass", "warn", warnings=w), strict_warn=True)
        self.assertEqual(self.ids(d, "worse"), ["a.b.Pass"])
        # a pass on retry is not a warning, strict or not
        d = self.run_(
            res("a.b.Pass", "warn", warnings=[{"kind": "flaky"}], flaky=True), strict_warn=True
        )
        self.assertEqual((d["worse"], d["newWarnings"]), ([], []))
        # and WARN to PASS is better only under --strict-warn
        self.assertEqual(self.run_(res("a.b.Warn", "pass"))["better"], [])
        d = self.run_(res("a.b.Warn", "pass"), strict_warn=True)
        self.assertEqual(self.ids(d, "better"), ["a.b.Warn"])

    def test_added(self):
        """An app without an entry is new: listed with its result, those
        that flatnix breaks first, never a failed run."""
        d = self.run_(
            res("a.b.New", "pass"),
            res("a.b.Build", "fail", "build", cause="environment"),
            res("a.b.Window", "fail", "window", cause="flatnix", reasons=["no window"]),
            # a person skipped it in apps.json: no result
            res("a.b.None", "skip", "not-in-nixpkgs"),
        )
        self.assertEqual(
            [(x["appId"], x["actual"], x["excuse"]) for x in d["added"]],
            [
                ("a.b.Window", "fail window", None),
                ("a.b.Build", "fail build", "does not build in nixpkgs"),
                ("a.b.New", "pass", None),
            ],
        )
        self.assertEqual(expected.failures(d), [])
        md = "\n".join(expected.render_md(d, "tests/apps/expected.json"))
        self.assertIn("### New, without an expected verdict", md)
        self.assertIn("| `a.b.Window` | new | fail window | no window |", md)

    def test_render(self):
        d = self.run_(
            res("a.b.Pass", "fail", "window", cause="environment", reasons=["a | b"]),
            res("a.b.Fail", "pass"),
        )
        md = "\n".join(expected.render_md(d, "tests/apps/expected.json"))
        self.assertIn("1 worse, 1 better", md)
        self.assertIn(
            "| `a.b.Pass` | pass | fail window | fails without flatnix too: a \\| b |", md
        )
        self.assertIn("### Better than expected", md)

    def test_schema_and_lint(self):
        self.assertEqual(minischema.errors(self.WANT, schema("expected")), [])
        bad = copy.deepcopy(self.WANT)
        bad["apps"]["a.b.Skip"].pop("category")
        self.assertTrue(minischema.errors(bad, schema("expected")))
        bad = copy.deepcopy(self.WANT)
        bad["apps"]["a.b.Pass"]["category"] = "environment"
        bad["apps"]["a.b.Pass"]["why"] = "a pass needs none"
        self.assertTrue(minischema.errors(bad, schema("expected")))
        bad = copy.deepcopy(self.WANT)
        bad["apps"]["a.b.Fail"]["category"] = "flaky"
        self.assertTrue(minischema.errors(bad, schema("expected")))
        bad = copy.deepcopy(self.WANT)
        bad["apps"]["a.b.Fail"].pop("link")
        bad["apps"]["a.b.Warn"].pop("warnings")
        pop = {"apps": [{"appId": a} for a in ("a.b.Pass", "a.b.Warn", "a.b.Fail", "a.b.Gone")]}
        errs = expected.lint(bad, pop)
        self.assertTrue(any("a.b.Fail: a known issue needs a `link`" in e for e in errs), errs)
        self.assertTrue(any("a.b.Warn: a WARN lists its `warnings`" in e for e in errs), errs)
        self.assertTrue(any("a.b.Skip is not in popular.json" in e for e in errs), errs)
        # an app without an entry is new, not an error
        pop["apps"] += [{"appId": a} for a in ("a.b.Skip", "a.b.New")]
        self.assertEqual(expected.lint(self.WANT, pop), [])

    def test_checked_in_file(self):
        doc = common.load_json(os.path.join(HERE, "expected.json"))
        pop = common.load_json(os.path.join(HERE, "popular.json"))
        self.assertEqual(minischema.errors(doc, schema("expected")), [])
        self.assertEqual(expected.lint(doc, pop), [])
        repo = os.path.join(HERE, "..", "..")
        for app_id, e in doc["apps"].items():
            if e.get("detail") and e["verdict"] == "fail":
                self.assertIn(e["detail"], common.FAIL_CATEGORIES, app_id)
            if e.get("detail") and e["verdict"] == "skip":
                self.assertIn(e["detail"], common.SKIP_REASONS, app_id)
            for link in (e.get("link") or "", (e.get("flaky") or {}).get("link") or ""):
                if link and not link.startswith("https://"):
                    self.assertTrue(os.path.exists(os.path.join(repo, link.split("#")[0])), link)


# ------------------------------------------------------ the host command


def recorded_target(app: str) -> str:
    """The wrapper's own derivation in a recorded dry run (never substituted)."""
    d, facts = recorded(app)
    return next(p for p in d["build"] if not facts[p]["allowSubstitutes"])


class FakeNix:
    """The Nix side of scripts/app-matrix: evaluation from a table, dry runs
    and derivation facts from the recorded ones, builds from a script."""

    def __init__(self, plan=None, builds=None):
        self.info = {
            "system": "x86_64-linux",
            "flatnix": "f00",
            "nixpkgs": "n00",
            "flathubDb": "2026-12-14",
            "ownNames": OWN,
        }
        self.plan = plan or {}
        self.builds = builds or {}
        self.evaluated: list[list[str]] = []
        self.built: list[tuple[list[str], str | None]] = []
        self.dry = {recorded_target(a): a for a in RECORDED}

    def eval_plan(self, flake, ids):
        self.evaluated.append(list(ids))
        return self.info, {i: self.plan[i] for i in ids if i in self.plan}

    def eval_info(self, flake):
        return self.info

    def log(self, drv):
        return getattr(self, "logs", {}).get(drv, "")

    def dry_run(self, drv):
        if drv not in self.dry:
            raise cli.N.NixError(f"error: cannot dry-run {drv}")
        return data(f"dry-run-{self.dry[drv]}.txt")

    def derivation_show(self, drvs):
        out = {}
        for app in RECORDED:
            out.update(json.loads(data(f"show-{app}.json"))["derivations"])
        return {"derivations": out}

    def build(self, installables, out_link, timeout, max_jobs=None, fallback=False):
        self.built.append((list(installables), out_link))
        for key, value in self.builds.items():
            if key in installables[0]:
                return value
        return 0, [f"/nix/store/fake-{len(self.built)}"], "", 0.5


def app_eval(app, free=True, **kw):
    """An appMatrix.plan entry for one of the recorded apps."""
    return {
        "pname": RECORDED.get(app, app),
        "version": "1",
        "mainProgram": app,
        "free": free,
        "broken": False,
        "available": True,
        "outputs": ["out"],
        "drvPath": f"/nix/store/aaaa-{app}-1.drv",
        # not `outPath`: builtins.toJSON would turn the whole entry into that string
        "appOutPath": f"/nix/store/bbbb-{app}-1",
        "wrapperDrv": recorded_target(app) if app in RECORDED else f"/nix/store/cccc-{app}.drv",
        **kw,
    }


PLAN_POPULAR = {
    "schemaVersion": 1,
    "source": "https://flathub.org/api/v2/collection/popular",
    "sortedBy": "installs_last_month",
    "fetchedAt": "2026-12-17T00:00:00Z",
    "totalHits": 3000,
    "count": 9,
    "apps": [
        {"rank": i + 1, "appId": a, "name": a, "installsLastMonth": 1000 - i, "runtime": rt}
        for i, (a, rt) in enumerate(
            [
                ("com.spotify.Client", "org.freedesktop.Platform/x86_64/25.08"),
                ("org.mozilla.Thunderbird", "org.freedesktop.Platform/x86_64/25.08"),
                ("com.bambulab.BambuStudio", "org.gnome.Platform/x86_64/49"),
                ("org.vinegarhq.Sober", "org.gnome.Platform/x86_64/49"),
                ("com.example.Unfree", None),
                ("com.example.Broken", None),
                ("com.example.Missing", None),
                ("com.valvesoftware.Steam", None),
                ("com.visualstudio.code", None),
            ]
        )
    ],
}
PLAN_APPS = {
    "schemaVersion": 1,
    "apps": {
        "com.spotify.Client": {"attr": "spotify", "mapping": "alias", "unfree": True},
        "org.mozilla.Thunderbird": {"attr": "thunderbird", "mapping": "alias"},
        "com.bambulab.BambuStudio": {"attr": "bambu-studio", "mapping": "alias"},
        "org.vinegarhq.Sober": {"skip": "not-in-nixpkgs", "why": "no nixpkgs package"},
        "com.example.Unfree": {"attr": "unfree-app", "mapping": "guess"},
        "com.example.Broken": {"attr": "broken-app", "mapping": "guess"},
        "com.example.Missing": {"attr": "missing-app", "mapping": "guess"},
        "com.valvesoftware.Steam": {
            "attr": "steam",
            "mapping": "alias",
            "unfree": True,
            "hints": {"windowTimeout": 120},
            "why": "slow first window",
        },
        "com.visualstudio.code": {"attr": "vscode", "mapping": "curated", "why": "by hand"},
    },
}


def plan_nix():
    return FakeNix(
        plan={
            "com.spotify.Client": app_eval("spotify", free=False),
            "org.mozilla.Thunderbird": app_eval("thunderbird"),
            "com.bambulab.BambuStudio": app_eval("bambu-studio"),
            "com.example.Unfree": app_eval("unfree-app", free=False),
            "com.example.Broken": app_eval("broken-app", broken=True),
            "com.example.Missing": {"error": "nixpkgs has no attribute missing-app"},
            "com.valvesoftware.Steam": app_eval("steam", free=False),
            # the module's wrap function returns it unchanged (lib/data/excludes.json)
            "com.visualstudio.code": app_eval(
                "vscode", wrapped=False, excludedBecause="editor/IDE used as a CLI"
            ),
        }
    )


class PlanTest(unittest.TestCase):
    def plan(self, names=None, shards=2, allow="repack", baseline=None, nx=None, quarter=0):
        nx = nx or plan_nix()
        p = quiet(
            cli.make_plan,
            popular=PLAN_POPULAR,
            apps=PLAN_APPS,
            names=names,
            n_shards=shards,
            allow=allow,
            baseline=baseline,
            nx=nx,
            flake=".",
            quarter=quarter,
        )
        self.assertEqual(minischema.errors(p, schema("plan")), [])
        return p, nx

    def test_actions_and_skips(self):
        p, nx = self.plan()
        by = {a["appId"]: a for a in p["apps"]}
        self.assertEqual(
            [a["appId"] for a in p["apps"]], [a["appId"] for a in PLAN_POPULAR["apps"]]
        )
        self.assertEqual(by["com.spotify.Client"]["action"], "test")
        self.assertEqual(by["com.spotify.Client"]["toBuild"], ["spotify-1.2.95.453.g0eeebbed"])
        self.assertEqual(by["com.spotify.Client"]["outPath"], "/nix/store/bbbb-spotify-1")
        self.assertEqual(by["org.mozilla.Thunderbird"]["action"], "test")
        self.assertEqual(by["com.valvesoftware.Steam"]["action"], "test")
        self.assertEqual(by["com.valvesoftware.Steam"]["hints"], {"windowTimeout": 120})
        skips = {a["appId"]: a["skip"] for a in p["apps"] if a["action"] == "skip"}
        self.assertEqual(
            skips,
            {
                "com.bambulab.BambuStudio": "not-in-binary-cache",
                "org.vinegarhq.Sober": "not-in-nixpkgs",
                "com.example.Unfree": "unfree-policy",
                "com.example.Broken": "broken",
                "com.example.Missing": "attr-error",
                "com.visualstudio.code": "not-sandboxed",
            },
        )
        self.assertEqual(
            by["com.visualstudio.code"]["reason"],
            "flatnix does not sandbox it by default (lib/data/excludes.json): "
            "editor/IDE used as a CLI",
        )
        self.assertEqual(by["com.bambulab.BambuStudio"]["reason"], "would build wxwidgets-3.1.7")
        self.assertEqual(by["org.vinegarhq.Sober"]["reason"], "no nixpkgs package")
        # one evaluation for every app with an attribute and no curated skip
        self.assertEqual(len(nx.evaluated), 1)
        self.assertNotIn("org.vinegarhq.Sober", nx.evaluated[0])
        # every tested app in exactly one shard; skipped apps in none
        tested = sorted(a["appId"] for a in p["apps"] if a["action"] == "test")
        self.assertEqual(sorted(i for s in p["shards"] for i in s["apps"]), tested)
        self.assertEqual([s["index"] for s in p["shards"]], [1, 2])
        self.assertEqual((p["flatnix"], p["nixpkgs"], p["allowBuild"]), ("f00", "n00", "repack"))

    def test_strictness(self):
        """--strictness narrowed (docs/app-matrix.md 9): plans and wrappers
        from appMatrixNarrowed, recorded in the plan; the default plan has
        no strictness key and uses appMatrix."""
        p, _ = self.plan()
        self.assertNotIn("strictness", p)
        nx = plan_nix()
        nx.info = {**nx.info, "strictness": "narrowed"}
        p, _ = self.plan(nx=nx)
        self.assertEqual(p["strictness"], "narrowed")
        self.assertEqual(
            cli.N.matrix_attr(".", "info"), ".#legacyPackages.x86_64-linux.appMatrix.info"
        )
        self.assertEqual(
            cli.N.matrix_attr(".", "info", cli.N.MATRICES["narrowed"]),
            ".#legacyPackages.x86_64-linux.appMatrixNarrowed.info",
        )
        self.assertEqual(cli.N.Nix().matrix, "appMatrix")
        # the command line sets the attribute the evaluation uses
        a = cli.parser().parse_args(["--strictness", "narrowed", "plan", "--check"])
        self.assertEqual(cli.N.MATRICES[a.strictness], "appMatrixNarrowed")
        self.assertEqual(cli.parser().parse_args(["plan"]).strictness, "flathub")
        with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
            cli.parser().parse_args(["--strictness", "strict", "plan"])
        # the report's header names it; the default header does not
        counts = {k: 0 for k in ("pass", "warn", "fail", "error", "skip")}
        head = "\n".join(report._header({"run": {"counts": counts, "strictness": "narrowed"}}))
        self.assertIn("Strictness `narrowed`", head)
        self.assertNotIn("Strictness", "\n".join(report._header({"run": {"counts": counts}})))

    def test_allow_build_none_and_all(self):
        p, _ = self.plan(allow="none")
        by = {a["appId"]: a for a in p["apps"]}
        self.assertEqual(by["com.spotify.Client"]["skip"], "not-in-binary-cache")
        self.assertEqual(by["org.mozilla.Thunderbird"]["action"], "test")
        p, _ = self.plan(allow="all")
        by = {a["appId"]: a for a in p["apps"]}
        self.assertEqual(by["com.bambulab.BambuStudio"]["action"], "test")

    def test_names_are_ids_or_attributes(self):
        p, nx = self.plan(names=["spotify", "org.mozilla.Thunderbird"], shards=8)
        self.assertEqual(
            [a["appId"] for a in p["apps"]], ["com.spotify.Client", "org.mozilla.Thunderbird"]
        )
        self.assertEqual(sorted(nx.evaluated[0]), ["com.spotify.Client", "org.mozilla.Thunderbird"])
        # empty shards are dropped (two apps of one runtime family: one shard)
        self.assertEqual([s["apps"] for s in p["shards"]], [sorted(nx.evaluated[0])])
        with self.assertRaises(SystemExit) as e:
            self.plan(names=["spotify", "no-such-app"])
        self.assertIn("no-such-app", str(e.exception))

    def test_baseline_times_and_build_budget_memo(self):
        base = report.merge(
            [
                res("com.spotify.Client", "pass", times={"totalS": 300.0}),
                res(
                    "org.mozilla.Thunderbird",
                    "skip",
                    "build-budget-exceeded",
                    budgetDrv="/nix/store/aaaa-thunderbird-1.drv",
                ),
            ],
            {},
        )
        p, _ = self.plan(baseline=base)
        by = {a["appId"]: a for a in p["apps"]}
        self.assertEqual(by["com.spotify.Client"]["estimateS"], 300.0)
        self.assertEqual(by["com.valvesoftware.Steam"]["estimateS"], common.DEFAULT_ESTIMATE_S)
        self.assertEqual(by["org.mozilla.Thunderbird"]["skip"], "build-budget-exceeded")
        # a new derivation of the same app gets another try
        nx = plan_nix()
        nx.plan["org.mozilla.Thunderbird"]["drvPath"] = "/nix/store/dddd-thunderbird-2.drv"
        p, _ = self.plan(baseline=base, nx=nx)
        by = {a["appId"]: a for a in p["apps"]}
        self.assertEqual(by["org.mozilla.Thunderbird"]["action"], "test")

    def test_dry_run_failure_is_attr_error(self):
        nx = plan_nix()
        nx.plan["org.mozilla.Thunderbird"]["wrapperDrv"] = "/nix/store/zzzz-unknown.drv"
        p, _ = self.plan(nx=nx)
        by = {a["appId"]: a for a in p["apps"]}
        self.assertEqual(by["org.mozilla.Thunderbird"]["skip"], "attr-error")
        self.assertIn("dry run failed", by["org.mozilla.Thunderbird"]["reason"])

    def test_cli_plan_writes_the_shard_list(self):
        with tempfile.TemporaryDirectory() as tmp:
            pop, apps = os.path.join(tmp, "popular.json"), os.path.join(tmp, "apps.json")
            common.write_json(pop, PLAN_POPULAR)
            common.write_json(apps, PLAN_APPS)
            gho = os.path.join(tmp, "gh-output")
            out = os.path.join(tmp, "plan.json")
            none = os.path.join(tmp, "no-expected.json")
            argv = ["--popular", pop, "--apps-table", apps, "--expected-table", none]
            argv += ["plan", "--out", out]
            rc = quiet(cli.main, argv + ["--shards", "3", "--github-output", gho], nx=plan_nix())
            self.assertEqual(rc, 0)
            with open(gho) as f:
                self.assertEqual(f.read(), "shards=[1, 2]\n")  # spotify and thunderbird share one
            self.assertEqual(minischema.errors(common.load_json(out), schema("plan")), [])
            # a typo in the shard count cannot start one VM job per app
            for n in ("0", "17", "80"):
                with self.assertRaises(SystemExit):
                    quiet(cli.main, argv + ["--shards", n], nx=plan_nix())
            # --check: the table's own rules, no evaluation
            self.assertEqual(quiet(cli.main, argv + ["--check"], nx=None), 0)
            bad = copy.deepcopy(PLAN_APPS)
            del bad["apps"]["com.example.Broken"]
            common.write_json(apps, bad)
            self.assertEqual(quiet(cli.main, argv + ["--check"], nx=None), 1)
            # the expected verdicts are checked against the same popular.json
            common.write_json(apps, PLAN_APPS)
            common.write_json(none, exp(**{"com.spotify.Client": {"verdict": "pass"}}))
            self.assertEqual(quiet(cli.main, argv + ["--check"], nx=None), 0)
            common.write_json(none, exp(**{"com.example.Gone": {"verdict": "pass"}}))
            self.assertEqual(quiet(cli.main, argv + ["--check"], nx=None), 1)


class QuarterTest(unittest.TestCase):
    """The top 300 every week, ranks 301 to 1000 once in four weeks."""

    POPULAR = common.load_json(os.path.join(HERE, "popular.json"))
    APPS = common.load_json(os.path.join(HERE, "apps.json"))

    def ids(self, quarter, popular=None):
        return [e["appId"] for e in cli.select(popular or self.POPULAR, self.APPS, None, quarter)]

    def test_each_app_is_in_exactly_one_quarter(self):
        ranked = [a["appId"] for a in self.POPULAR["apps"]]
        self.assertEqual(len(ranked), 1000)
        self.assertEqual(self.ids(0), ranked[:300])
        runs = [self.ids(q) for q in range(1, 5)]
        for run in runs:
            self.assertEqual(run[:300], ranked[:300])
            # no quarter much larger than the others
            self.assertLess(abs(len(run) - 300 - 175), 25)
        self.assertEqual(sorted(i for run in runs for i in run[300:]), sorted(ranked[300:]))

    def test_an_app_keeps_its_quarter_when_the_ranking_changes(self):
        ranked = [a["appId"] for a in self.POPULAR["apps"]]
        moved = ranked[500:] + ranked[:500]
        popular = {"apps": [{"rank": n, "appId": i} for n, i in enumerate(moved, 1)]}
        for q in range(1, 5):
            before, after = set(self.ids(q)[300:]), set(self.ids(q, popular)[300:])
            both = set(ranked[300:]) & set(moved[300:])
            self.assertEqual(before & both, after & both)
        # out of the top 300: from then on in one of the quarters
        left = set(ranked[:300]) - set(moved[:300])
        self.assertEqual(
            sorted(i for q in range(1, 5) for i in self.ids(q, popular)[300:] if i in left),
            sorted(left),
        )
        # recorded, because another hash would move every app once
        self.assertEqual(flathub.quarter_of("org.gnome.Totem"), 4)
        self.assertEqual(flathub.quarter_of("org.kde.elisa"), 1)

    def test_four_weeks_test_every_quarter(self):
        # Sundays, over the end of a year with 53 weeks
        first = datetime.datetime(2026, 12, 6, 2, 17, tzinfo=datetime.UTC).timestamp()
        week = [flathub.quarter_of_week(first + n * 7 * 86400) for n in range(12)]
        for n in range(len(week) - 3):
            self.assertEqual(sorted(week[n : n + 4]), [1, 2, 3, 4])
        # a run that starts late is still in its week
        self.assertEqual(flathub.quarter_of_week(first + 86400), week[0])

    def test_command_line(self):
        parse = cli.parser().parse_args
        self.assertEqual(parse(["plan"]).quarter, 0)
        self.assertEqual(parse(["plan", "--quarter", "none"]).quarter, 0)
        self.assertEqual(parse(["plan", "--quarter", "3"]).quarter, 3)
        with unittest.mock.patch.object(cli.time, "time", return_value=5 * 7 * 86400):
            self.assertEqual(parse(["plan", "--quarter", "week"]).quarter, 2)
        for bad in ("5", "-1", "first"):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                parse(["plan", f"--quarter={bad}"])

    def test_plan_and_header_name_the_quarter(self):
        p, _ = PlanTest.plan(PlanTest(), quarter=2)
        self.assertEqual(p["quarter"], 2)
        # apps named by hand: no quarter
        p, _ = PlanTest.plan(PlanTest(), names=["spotify"], quarter=2)
        self.assertNotIn("quarter", p)
        doc = report.merge([res("a", "pass")], {"quarter": 2, "popular": {"count": 1000}})
        self.assertIn("Apps: 1 of Flathub's 1000", report.render_md(doc, report.compare(None, doc)))
        self.assertIn("(the top 300 and quarter 2)", "\n".join(report._header(doc)))


class RealiseTest(unittest.TestCase):
    """The host side of a run for one app: B1 realise, B2 wrap, P1-P4."""

    APP = {
        "appId": "org.example.App",
        "rank": 4,
        "attr": "app",
        "mapping": "guess",
        "version": "1",
        "drvPath": "/nix/store/aaaa-app-1.drv",
        "wrapperDrv": "/nix/store/cccc-app-1.drv",
        "outputs": ["out"],
        "toBuild": ["app-1"],
        "hints": {},
    }

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.roots = os.path.join(self.tmp.name, ".roots")

    def tearDown(self):
        self.tmp.cleanup()

    def realise(self, builds):
        nx = FakeNix(builds=builds)
        out = quiet(cli.realise, self.APP, self.roots, nx, DB, None, "repack", run=FakeTools())
        return out, nx

    def test_ok(self):
        w = fake_wrapper(self.tmp.name, "org.example.App")
        job, nx = self.realise({"cccc-app": (0, [w], "", 2.0)})
        self.assertNotIn("final", job)
        self.assertEqual(job["wrapper"], w)
        self.assertEqual(job["command"][-2:], ["/nix/store/x-app-1/bin/app", "--new-window"])
        self.assertEqual(job["result"]["times"]["wrapS"], 2.0)
        # every store path the host hands on is held by an out-link
        self.assertEqual(
            [b[1] for b in nx.built],
            [f"{self.roots}/org.example.App/app", f"{self.roots}/org.example.App/wrapper"],
        )
        self.assertEqual(nx.built[0][0], ["/nix/store/aaaa-app-1.drv^out"])

    def test_build_budget(self):
        r, _ = self.realise({"aaaa-app": (124, [], "", 600.0)})
        self.assertEqual(
            (r["final"]["status"], r["final"]["category"]), ("skip", "build-budget-exceeded")
        )
        self.assertEqual(r["final"]["budgetDrv"], "/nix/store/aaaa-app-1.drv")
        self.assertEqual(minischema.errors(r["final"], schema("result")), [])

    def test_slow_download_is_infra(self):
        app = {**self.APP, "toBuild": []}
        r = quiet(
            cli.realise,
            app,
            self.roots,
            FakeNix(builds={"aaaa-app": (124, [], "", 600.0)}),
            DB,
            None,
            "repack",
            run=FakeTools(),
        )
        self.assertEqual((r["final"]["status"], r["final"]["category"]), ("error", "infra"))

    def test_substitution_error_is_infra(self):
        err = "error: unable to download 'https://cache.nixos.org/x.narinfo': Timeout was reached"
        r, _ = self.realise({"aaaa-app": (1, [], err, 3.0)})
        self.assertEqual((r["final"]["status"], r["final"]["category"]), ("error", "infra"))

    def test_build_failures(self):
        r, _ = self.realise({"aaaa-app": (1, [], "error: builder for x failed", 3.0)})
        self.assertEqual((r["final"]["status"], r["final"]["category"]), ("fail", "build"))
        # the package itself, without anything of flatnix
        self.assertEqual(r["final"]["cause"], "environment")
        r, _ = self.realise({"cccc-app": (1, [], "error: mkprofile failed", 3.0)})
        self.assertEqual((r["final"]["status"], r["final"]["category"]), ("fail", "build"))
        self.assertEqual(r["final"]["cause"], "flatnix")
        self.assertIn("wrapper", r["final"]["reasons"][0])

    def test_passed_through_by_the_wrapper_build(self):
        # flatnix-mkprofile decided not to sandbox it: the wrapper's output
        # is a link to the package, without a manifest
        link = os.path.join(self.tmp.name, "passthrough")
        os.symlink(self.tmp.name, link)
        nx = FakeNix(builds={"cccc-app": (0, [link], "", 1.0)})
        nx.logs = {
            "/nix/store/cccc-app-1.drv": "flatnix-mkprofile: app-1: passthrough (no-gui-entry)\n"
        }
        r = quiet(cli.realise, self.APP, self.roots, nx, DB, None, "repack")
        self.assertEqual((r["final"]["status"], r["final"]["category"]), ("skip", "not-sandboxed"))
        self.assertEqual(
            r["final"]["reasons"],
            ["the wrapper build passed it through unsandboxed: no-gui-entry"],
        )
        self.assertEqual(minischema.errors(r["final"], schema("result")), [])

    def test_profile_failure_is_final(self):
        w = fake_wrapper(self.tmp.name, "org.example.Other", source="synthesized")
        r, _ = self.realise({"cccc-app": (0, [w], "", 1.0)})
        self.assertEqual((r["final"]["status"], r["final"]["category"]), ("fail", "mapping"))


class DriverArgvTest(unittest.TestCase):
    def test_global_timeout_through_a_copy_of_the_config(self):
        # nixpkgs' driver takes its global timeout only from the JSON
        # configuration its wrapper passes (there is no --global-timeout)
        with tempfile.TemporaryDirectory() as tmp:
            conf = os.path.join(tmp, "driverConfiguration.json")
            common.write_json(conf, {"global_timeout": 1800, "test_script": "/x", "vms": {}})
            driver = os.path.join(tmp, "driver")
            os.makedirs(os.path.join(driver, "bin"))
            with open(os.path.join(driver, "bin", "nixos-test-driver"), "w") as f:
                f.write(
                    '#! /bin/bash -e\nexec -a "$0" "/x/.nixos-test-driver-wrapped"  '
                    f'--config {conf} --log-level info "$@"\n'
                )
            out = os.path.join(tmp, "out")
            os.makedirs(out)
            argv = cli.driver_argv(driver, "/s.py", out, 5000)
            self.assertEqual(argv[0], os.path.join(driver, "bin", "nixos-test-driver"))
            self.assertNotIn("--global-timeout", argv)
            self.assertEqual(argv[argv.index("--test-script") + 1], "/s.py")
            self.assertEqual(argv[argv.index("-o") + 1], out)
            copy_ = common.load_json(argv[argv.index("--config") + 1])
            self.assertEqual(copy_["global_timeout"], 5000)
            self.assertEqual(copy_["test_script"], "/x")
            # a wrapper without a configuration: the driver's own timeout
            with open(os.path.join(driver, "bin", "nixos-test-driver"), "w") as f:
                f.write('#! /bin/bash\nexec /x "$@"\n')
            self.assertNotIn("--config", cli.driver_argv(driver, "/s.py", out, 5000))

    def test_vm_state_on_disk_not_in_the_runtime_dir(self):
        """nixpkgs' driver keeps the guest's disk image and the shared
        directory under XDG_RUNTIME_DIR, on a desktop a small tmpfs that the
        guest's disk outgrows (the guest then sees I/O errors). The run
        points it at a fresh directory under --vm-dir and removes it."""
        with tempfile.TemporaryDirectory() as tmp:
            base = {"XDG_RUNTIME_DIR": "/run/user/1000", "PATH": "/bin"}
            with cli.vm_state_dir(tmp) as state:
                env = cli.driver_env(base, "/out/job.json", state)
                self.assertTrue(os.path.isdir(state))
                self.assertEqual(os.path.dirname(state), tmp)
                with open(os.path.join(state, "machine.qcow2"), "w") as f:
                    f.write("x")
            self.assertEqual(env["XDG_RUNTIME_DIR"], state)
            self.assertEqual(env["APP_MATRIX_JOB"], "/out/job.json")
            self.assertEqual(env["PATH"], "/bin")
            self.assertEqual(base["XDG_RUNTIME_DIR"], "/run/user/1000")
            self.assertFalse(os.path.exists(state))
            self.assertEqual(os.listdir(tmp), [])


class ReportCommandTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        t = self.tmp.name
        self.plan = os.path.join(t, "plan.json")
        p, _ = PlanTest.plan(PlanTest(), shards=2)
        common.write_json(self.plan, p)
        # shard 1 finished spotify (with a thumbnail); thunderbird's shard
        # never uploaded anything
        d = os.path.join(t, "shards", "app-matrix-shard-1", "com.spotify.Client")
        os.makedirs(d)
        with open(os.path.join(d, "thumb.jpg"), "wb") as f:
            f.write(b"\xff\xd8jpeg")
        r = res(
            "com.spotify.Client",
            "pass",
            attempts=1,
            thumbnail="thumb.jpg",
            screenshot="shot.png",
            window={"shell": "xwayland"},
            times={"launchToWindowMs": 1500},
        )
        common.write_json(os.path.join(d, "result.json"), r)
        os.makedirs(os.path.join(t, "shards", "app-matrix-shard-1", ".roots", "x"))
        self.out = os.path.join(t, "report")
        self.summary = os.path.join(t, "summary.md")

    def tearDown(self):
        self.tmp.cleanup()

    def report(self, *extra):
        return quiet(
            cli.main,
            [
                "report",
                "--results",
                os.path.join(self.tmp.name, "shards"),
                "--plan",
                self.plan,
                "--out",
                self.out,
                "--summary",
                self.summary,
                *extra,
            ],
        )

    def test_merge_render_and_status(self):
        # most apps ended in ERROR or could not be built or evaluated, which
        # fails the report whatever --fail-on says
        self.assertEqual(self.report("--fail-on", "never"), 1)
        doc = common.load_json(os.path.join(self.out, "results.json"))
        by = {r["appId"]: r for r in doc["apps"]}
        self.assertEqual(by["com.spotify.Client"]["status"], "pass")
        # tested in the plan, no result: ERROR, not a silent gap
        self.assertEqual(by["org.mozilla.Thunderbird"]["status"], "error")
        self.assertEqual(by["org.vinegarhq.Sober"]["status"], "skip")
        self.assertEqual(by["org.vinegarhq.Sober"]["reasons"], ["no nixpkgs package"])
        self.assertEqual(len(doc["apps"]), len(PLAN_POPULAR["apps"]))
        for r in doc["apps"]:
            self.assertEqual(minischema.errors(r, schema("result")), [], r["appId"])
        self.assertEqual(doc["run"]["flatnix"], "f00")
        with open(os.path.join(self.out, cli.MATRIX_MD)) as f:
            md = f.read()
        self.assertIn("| 1 | spotify", md.replace("com.spotify.Client", "spotify"))
        self.assertIn("**not-in-nixpkgs** (1)", md)
        with open(os.path.join(self.out, "matrix.html")) as f:
            page = f.read()
        self.assertIn("data:image/jpeg;base64,", page)
        self.assertIn('href="apps/com.spotify.Client/shot.png"', page)
        self.assertTrue(
            os.path.exists(os.path.join(self.out, "apps", "com.spotify.Client", "thumb.jpg"))
        )
        self.assertFalse(os.path.exists(os.path.join(self.out, "apps", "x")))
        with open(self.summary) as f:
            self.assertIn("# flatnix app matrix", f.read())
        self.assertEqual(self.report("--fail-on", "never", "--max-error-share", "0.9"), 0)

    def test_a_broken_live_list_does_not_lose_the_results(self):
        def bad(url):
            raise ValueError("Expecting value: line 1 column 1 (char 0)")

        args = [
            "report",
            "--results",
            os.path.join(self.tmp.name, "shards"),
            "--plan",
            self.plan,
            "--out",
            self.out,
            "--fail-on",
            "never",
            "--max-error-share",
            "0.9",
            "--live",
        ]
        self.assertEqual(quiet(cli.main, args, fetch=bad), 0)
        self.assertTrue(os.path.exists(os.path.join(self.out, "results.json")))

    def test_regression_fails_the_report(self):
        base = os.path.join(self.tmp.name, "baseline")
        common.write_json(
            os.path.join(base, "results.json"),
            report.merge([res("com.spotify.Client", "pass")], {}),
        )
        d = os.path.join(self.tmp.name, "shards", "app-matrix-shard-1", "com.spotify.Client")
        common.write_json(
            os.path.join(d, "result.json"),
            res(
                "com.spotify.Client",
                "fail",
                "crashed",
                cause="flatnix",
                reasons=["its window closed"],
            ),
        )
        self.assertEqual(self.report("--baseline", base, "--max-error-share", "1"), 1)
        self.assertEqual(
            self.report("--baseline", base, "--fail-on", "never", "--max-error-share", "1"), 0
        )
        diff = common.load_json(os.path.join(self.out, "diff.json"))
        self.assertEqual([r["appId"] for r in diff["regressions"]], ["com.spotify.Client"])

    def test_a_new_app_does_not_fail_the_report(self):
        """No entry in expected.json and no earlier result: whatever comes
        out is listed. From its first result on, the usual rule holds."""
        table = os.path.join(self.tmp.name, "expected.json")
        common.write_json(table, exp(**{"org.example.Other": {"verdict": "pass"}}))
        t = self.tmp.name
        d = os.path.join(t, "shards", "app-matrix-shard-1", "com.spotify.Client")
        common.write_json(self.plan, {"apps": [], "shards": []})

        def run(status, category, cause, *baseline):
            """The exit status, with these earlier runs (oldest first)."""
            now = res("com.spotify.Client", status, category, cause=cause, reasons=["why"])
            common.write_json(os.path.join(d, "result.json"), now)
            base = tempfile.mkdtemp(dir=t)
            for n, old in enumerate(baseline):
                # the directory names say nothing about the order
                path = os.path.join(base, str(9 - n), "results.json")
                common.write_json(path, report.merge([old], {"finished": f"2026-12-0{n + 1}"}))
            return self.report("--expected", table, "--baseline", base)

        fail = ("fail", "window", "flatnix")
        other = res("org.example.Other", "pass")
        self.assertEqual(run(*fail), 0)
        diff = common.load_json(os.path.join(self.out, "expected-diff.json"))
        self.assertEqual([x["actual"] for x in diff["added"]], ["fail window"])
        self.assertEqual(run(*fail, other), 0)
        self.assertEqual(run("fail", "security", None, other), 0)
        # many that nixpkgs cannot build say nothing about the run either,
        # but an ERROR is the infrastructure
        self.assertEqual(run("fail", "build", "environment"), 0)
        self.assertEqual(run("skip", "not-in-binary-cache", None), 0)
        self.assertEqual(run("error", "infra", None), 1)
        # skipped so far: still never tested
        self.assertEqual(run(*fail, res("com.spotify.Client", "skip", "not-in-binary-cache")), 0)
        # it worked in its last run, and other quarters ran since
        worked = res("com.spotify.Client", "pass", env={"flatnix": "f1", "nixpkgs": "n1"})
        self.assertEqual(run(*fail, worked, other, other), 1)
        diff = common.load_json(os.path.join(self.out, "diff.json"))
        self.assertEqual(diff["regressions"][0]["revisions"]["before"], ["f1", "n1"])
        # it failed in its last run already: a known failure
        self.assertEqual(run(*fail, worked, res("com.spotify.Client", *fail[:2])), 0)

    def test_a_package_nixpkgs_cannot_build_is_listed(self):
        # the daily run of 2026-12-27: Proton VPN did not build in nixpkgs
        path, base = (os.path.join(self.tmp.name, x) for x in ("expected.json", "baseline"))
        common.write_json(path, exp(**{"com.spotify.Client": {"verdict": "pass"}}))
        common.write_json(
            os.path.join(base, "results.json"),
            report.merge([res("com.spotify.Client", "pass")], {}),
        )
        d = os.path.join(self.tmp.name, "shards", "app-matrix-shard-1", "com.spotify.Client")
        args = ("--expected", path, "--baseline", base, "--max-error-share", "1")
        for cause, code in (("environment", 0), ("unknown", 0), ("flatnix", 1)):
            bad = res("com.spotify.Client", "fail", "build", cause=cause, reasons=["realise: x"])
            common.write_json(os.path.join(d, "result.json"), bad)
            self.assertEqual(self.report(*args), code, cause)
        # so many that the run says little about flatnix
        bad["cause"] = "environment"
        common.write_json(os.path.join(d, "result.json"), bad)
        self.assertEqual(self.report("--expected", path, "--baseline", base), 1)

    def test_worse_than_expected_fails_the_report(self):
        path = os.path.join(self.tmp.name, "expected.json")
        common.write_json(path, exp(**{"com.spotify.Client": {"verdict": "pass"}}))
        d = os.path.join(self.tmp.name, "shards", "app-matrix-shard-1", "com.spotify.Client")
        bad = res("com.spotify.Client", "fail", "crashed", cause="flatnix", reasons=["closed"])
        common.write_json(os.path.join(d, "result.json"), bad)
        # no --expected: no comparison, no file
        self.assertEqual(self.report("--max-error-share", "1"), 0)
        self.assertFalse(os.path.exists(os.path.join(self.out, "expected-diff.json")))
        self.assertEqual(self.report("--expected", path, "--max-error-share", "1"), 1)
        diff = common.load_json(os.path.join(self.out, "expected-diff.json"))
        self.assertEqual([r["appId"] for r in diff["worse"]], ["com.spotify.Client"])
        with open(os.path.join(self.out, cli.MATRIX_MD)) as f:
            self.assertIn("### Worse than expected", f.read())
        with open(self.summary) as f:
            self.assertIn("Compared with the expected verdicts", f.read())
        args = ("--expected", path, "--max-error-share", "1", "--fail-on", "never")
        self.assertEqual(self.report(*args), 0)
        # the same FAIL without flatnix too: listed, the report passes
        bad["cause"] = "environment"
        common.write_json(os.path.join(d, "result.json"), bad)
        self.assertEqual(self.report("--expected", path, "--max-error-share", "1"), 0)
        # better than expected: printed, the report passes
        common.write_json(
            path,
            exp(
                **{
                    "com.spotify.Client": {
                        "verdict": "fail",
                        "detail": "crashed",
                        "category": "environment",
                        "why": "no GPU",
                    }
                }
            ),
        )
        common.write_json(os.path.join(d, "result.json"), res("com.spotify.Client", "pass"))
        err = io.StringIO()
        with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
            st = cli.main(
                [
                    "report",
                    "--results",
                    os.path.join(self.tmp.name, "shards"),
                    "--plan",
                    self.plan,
                    "--out",
                    self.out,
                    "--summary",
                    self.summary,
                    "--expected",
                    path,
                    "--max-error-share",
                    "1",
                ]
            )
        self.assertEqual(st, 0)
        self.assertIn("better than expected: com.spotify.Client", err.getvalue())

    def test_known_flaky_app_does_not_fail_the_report(self):
        # the flaky marker of the expected table counts without --expected
        # too: a regression from the baseline is listed, not fatal
        base = os.path.join(self.tmp.name, "baseline")
        common.write_json(
            os.path.join(base, "results.json"),
            report.merge([res("com.spotify.Client", "pass")], {}),
        )
        d = os.path.join(self.tmp.name, "shards", "app-matrix-shard-1", "com.spotify.Client")
        common.write_json(
            os.path.join(d, "result.json"),
            res("com.spotify.Client", "fail", "launch", cause="flatnix", reasons=["exit 139"]),
        )
        table = os.path.join(self.tmp.name, "expected.json")
        flaky = {"why": "crashes without flatnix too", "link": "https://example.org/e"}

        def run(entry, *extra):
            common.write_json(table, exp(**{"com.spotify.Client": entry}))
            args = ["--expected-table", table, "report", "--results"]
            args += [os.path.join(self.tmp.name, "shards"), "--plan", self.plan, "--out", self.out]
            args += ["--baseline", base, "--max-error-share", "1", *extra]
            return quiet(cli.main, args)

        self.assertEqual(run({"verdict": "pass"}), 1)
        self.assertEqual(run({"verdict": "pass", "flaky": flaky}), 0)
        diff = common.load_json(os.path.join(self.out, "diff.json"))
        self.assertEqual(diff["regressions"], [])
        self.assertEqual([r["appId"] for r in diff["flaky"]], ["com.spotify.Client"])
        # and with --expected, the comparison with the table passes as well
        self.assertEqual(run({"verdict": "pass", "flaky": flaky}, "--expected", table), 0)
        ediff = common.load_json(os.path.join(self.out, "expected-diff.json"))
        self.assertEqual(
            (ediff["worse"], [r["appId"] for r in ediff["flaky"]]), ([], ["com.spotify.Client"])
        )


class RenderTest(unittest.TestCase):
    def test_render(self):
        with tempfile.TemporaryDirectory() as tmp:
            os.makedirs(os.path.join(tmp, "apps", "a"))
            with open(os.path.join(tmp, "apps", "a", "thumb.jpg"), "wb") as f:
                f.write(b"\xff\xd8jpeg")
            doc = report.merge(
                [
                    res(
                        "a",
                        "pass",
                        attr="aa",
                        mapping="guess",
                        thumbnail="thumb.jpg",
                        screenshot="shot.png",
                        window={"shell": "xwayland"},
                        times={"launchToWindowMs": 1500},
                    ),
                    res("b", "fail", "launch", rank=2, reasons=["exited | status 1"]),
                    res("c", "skip", "no-window", rank=3, reasons=["a daemon"]),
                ],
                {"popular": {"count": 3, "source": "s", "fetchedAt": "t"}},
            )
            diff = report.compare(None, doc)
            md = report.render_md(doc, diff)
            self.assertIn("| 1 | 0 | 1 | 0 | 1 |", md)
            self.assertIn("aa (guess)", md)
            self.assertIn("exited \\| status 1", md)
            self.assertIn("**no-window** (1)", md)
            self.assertIn("| 1.5 | X11 |", md)
            page = report.render_html(doc, diff, tmp, {"a": "apps/a"})
            self.assertIn("data:image/jpeg;base64,", page)
            self.assertIn('href="apps/a/shot.png"', page)
            self.assertNotIn("<script", page)
            short = report.render_md(doc, diff, limit=400)
            self.assertLessEqual(len(short.encode()), 400)


class UpdateTest(unittest.TestCase):
    def test_update_writes_both_tables(self):
        with tempfile.TemporaryDirectory() as tmp:
            pop, apps = os.path.join(tmp, "popular.json"), os.path.join(tmp, "apps.json")
            common.write_json(
                apps,
                {
                    "schemaVersion": 1,
                    "apps": {
                        "org.gnome.Calculator": {
                            "attr": "gnome-calculator",
                            "mapping": "curated",
                            "why": "named differently",
                        },
                        "org.old.App": {"attr": "old", "mapping": "alias"},
                    },
                },
            )
            hits = [hit("org.gnome.Calculator"), hit("org.gnome.Loupe"), hit("com.example.Gone")]

            class Nx(FakeNix):
                def attrs_exist(self, names, flake):
                    self.asked = sorted(names)
                    return {n: n in ("loupe",) for n in names}

            nx = Nx()
            rc = quiet(
                cli.main,
                ["--popular", pop, "--apps-table", apps, "update", "--count", "3"],
                nx=nx,
                fetch=lambda url: {"hits": hits, "totalHits": 3000, "totalPages": 30},
            )
            self.assertEqual(rc, 0)
            p = common.load_json(pop)
            self.assertEqual([a["appId"] for a in p["apps"]], [h["app_id"] for h in hits])
            self.assertEqual(minischema.errors(p, schema("popular")), [])
            rows = common.load_json(apps)["apps"]
            self.assertEqual(rows["org.gnome.Calculator"]["mapping"], "curated")
            self.assertEqual(rows["org.gnome.Loupe"], {"attr": "loupe", "mapping": "guess"})
            self.assertEqual(rows["com.example.Gone"]["skip"], "not-in-nixpkgs")
            self.assertTrue(rows["org.old.App"]["dropped"])
            # only the new IDs' candidates are looked up in nixpkgs
            self.assertIn("loupe", nx.asked)
            self.assertNotIn("gnome-calculator", nx.asked)


# ------------------------------------------------------------- confinement

CONF_ID = "org.example.Viewer"


def conf_profile(app_id=CONF_ID, **ctx):
    """A profile as a wrapper carries it (docs/profile-schema.md 3)."""
    return {
        "appId": app_id,
        "match": {"source": "flathub", "method": "metainfo"},
        "options": {"x11": "wayland-preferred"},
        "permissions": {
            "context": {
                "shared": ["ipc"],
                "sockets": ["wayland"],
                "devices": [],
                "filesystems": [],
                **ctx,
            },
            "sessionBus": {},
            "systemBus": {},
        },
    }


def conf_row(app_id=CONF_ID, pname="viewer", **group):
    """A report.json row of a wrapped package with one group."""
    return {
        "package": f"{pname}-1.0",
        "pname": pname,
        "decision": "wrapped",
        "reason": None,
        "groups": [
            {
                "appId": app_id,
                "method": "metainfo",
                "source": "flathub",
                "x11": {"mode": "wayland-preferred", "effective": "wayland-preferred"},
                **group,
            }
        ],
    }


def conf_figures(profile, row):
    lines = confinement.report_lines(row, None, None)
    group = confinement.report_group(row, profile["appId"])
    return confinement.app_figures(profile["appId"], profile, group, lines)


class ConfinementTest(unittest.TestCase):
    def test_broad_app(self):
        prof = conf_profile(
            shared=["ipc", "network"],
            sockets=["wayland", "x11", "pulseaudio", "ssh-auth", "if:pcsc:true"],
            devices=["dri", "all"],
            filesystems=[
                "host",
                "~/Games:ro",
                "xdg-download:create",
                "xdg-run/pipewire-0",
                "xdg-run/gvfs",
                "!~/.ssh",
                "/media",
            ],
        )
        prof["permissions"]["sessionBus"] = {
            f"{CONF_ID}.Helper": "own",
            "org.mpris.MediaPlayer2.viewer": "own",
            "org.freedesktop.Notifications": "talk",
            "org.example.Listed": "see",
        }
        prof["permissions"]["systemBus"] = {"org.freedesktop.UPower": "talk"}
        row = conf_row(
            hostGrants=["host"],
            broadGrants=["host"],
            escapeGrantsDropped=["org.freedesktop.Flatpak"],
        )
        f = conf_figures(prof, row)
        self.assertTrue(f["network"])
        self.assertEqual(
            f["filesystems"],
            {
                "host": ["host"],
                "home-part": ["xdg-download", "~/Games:ro"],
                "runtime-dir": ["xdg-run/gvfs", "xdg-run/pipewire-0"],
                "other": ["/media"],
            },
        )
        # x11 without fallback-x11: X11 on a Wayland session too; the
        # PipeWire socket is a filesystem grant; a conditional entry counts
        self.assertEqual(f["sockets"], ["x11", "pulseaudio", "pipewire", "ssh-auth", "pcsc"])
        self.assertEqual(f["devices"], ["all", "dri"])
        # names under the app's own ID and `see` are not counted
        self.assertEqual(
            f["sessionBus"],
            {"talk": ["org.freedesktop.Notifications"], "own": ["org.mpris.MediaPlayer2.viewer"]},
        )
        self.assertEqual(f["systemBus"], {"talk": ["org.freedesktop.UPower"], "own": []})
        self.assertEqual(f["escapeGrantsWithheld"], ["org.freedesktop.Flatpak"])
        self.assertTrue(f["notMeaningfullySandboxed"])
        self.assertEqual(
            sorted(confinement.check_kind(c) for c in f["checks"]),
            ["host-escape grants not applied", "not meaningfully sandboxed"],
        )

    def test_confined_app(self):
        prof = conf_profile(sockets=["wayland", "x11", "fallback-x11"], devices=["dri"])
        f = conf_figures(prof, conf_row())
        # fallback-x11 wins over x11: no X11 while Wayland is there
        self.assertEqual(f["sockets"], ["fallback-x11"])
        self.assertFalse(f["network"])
        self.assertEqual(f["filesystems"], {})
        self.assertEqual((f["checks"], f["notes"]), ([], []))
        self.assertFalse(f["notMeaningfullySandboxed"])

    def test_conditional_grants_are_evaluated(self):
        # Flathub's ['all', 'if:all:!has-input-device', 'dri', 'input'] is
        # the profile ['if:all:!has-input-device', 'dri', 'input']: the
        # condition is false (has-input-device is true), so no `all`
        prof = conf_profile(devices=["if:all:!has-input-device", "dri", "input"])
        self.assertEqual(conf_figures(prof, conf_row())["devices"], ["dri", "input"])
        # the backwards-compatible spelling of the same: the bare name
        # before its condition is not a grant
        prof = conf_profile(devices=["all", "if:all:!has-input-device", "dri"])
        self.assertEqual(conf_figures(prof, conf_row())["devices"], ["dri"])
        prof = conf_profile(devices=["if:input:has-input-device", "if:usb:false"])
        self.assertEqual(conf_figures(prof, conf_row())["devices"], ["input"])
        prof = conf_profile(sockets=["wayland", "if:pulseaudio:!has-wayland"])
        self.assertEqual(conf_figures(prof, conf_row())["sockets"], [])

    def test_fallback_x11_keeps_a_wayland_conditional_x11(self):
        # effective_x11: fallback-x11 makes x11 `if:x11:!has-wayland` and
        # keeps its own conditionals, so `if:x11:has-wayland` still grants
        # X11 on a Wayland session
        prof = conf_profile(sockets=["wayland", "fallback-x11", "if:x11:has-wayland"])
        self.assertEqual(conf_figures(prof, conf_row())["sockets"], ["x11", "fallback-x11"])
        prof = conf_profile(sockets=["wayland", "fallback-x11", "if:x11:!has-wayland"])
        self.assertEqual(conf_figures(prof, conf_row())["sockets"], ["fallback-x11"])

    def test_report_row_with_a_shared_pname(self):
        # nixpkgs thunderbird and thunderbird-esr share the pname
        rows = [
            conf_row("org.mozilla.Thunderbird", "thunderbird"),
            conf_row("org.mozilla.thunderbird_esr", "thunderbird"),
        ]
        for order in (rows, rows[::-1]):
            report = {"packages": order}
            for app_id in ("org.mozilla.Thunderbird", "org.mozilla.thunderbird_esr"):
                row = confinement.report_row(report, "thunderbird", app_id)
                self.assertEqual(row["groups"][0]["appId"], app_id)
        # a pname alone decides only when it is unique
        self.assertIsNone(confinement.report_row({"packages": rows}, "thunderbird", "x.y.Z"))
        one = {"packages": [conf_row("org.example.Old", "viewer")]}
        self.assertIs(confinement.report_row(one, "viewer", "x.y.Z"), one["packages"][0])

    def test_marks_match_the_line_prefix(self):
        lines = [
            "viewer-1.0: wrapped",
            "    NOTE: narrowed: the old CHECK: text",
            "    CHECK: X11 app: can read input",
            "    (CHECK: system component. x)",
        ]
        checks, notes = confinement.marks(lines)
        self.assertEqual(checks, ["CHECK: X11 app: can read input", "(CHECK: system component. x)"])
        self.assertEqual(notes, ["NOTE: narrowed: the old CHECK: text"])

    def test_fs_kind_absolute_home(self):
        k = confinement.fs_kind
        for fs in ("/home", "/home/", "/var/home", "/home/alice"):
            self.assertEqual(k(fs), "home", fs)
        self.assertEqual(k("/home/alice/Music"), "home-part")
        for fs in ("/media", "/homework"):
            self.assertEqual(k(fs), "other", fs)

    def test_check_kind(self):
        k = confinement.check_kind
        self.assertEqual(k("CHECK: X11 app: can read input"), "X11 app")
        self.assertEqual(
            k("CHECK: links gvfs-1.58.0, whose session D-Bus services its profile hides: x"),
            "links a package, whose session D-Bus services its profile hides",
        )
        self.assertEqual(k("(CHECK: system component. Its desktop entries a"), "system component")
        self.assertEqual(k("NOTE: narrowed: home -> xdg-download"), "narrowed")
        self.assertEqual(
            k("NOTE: may own its own ID org.kicad.kicad (declared)"), "may own its own ID <name>"
        )

    def test_build_failure(self):
        err = (
            "error: builder for '/nix/store/aaaa-dep.drv' failed\n"
            "error: Cannot build '/nix/store/" + "a" * 32 + "-bambu-studio-02.08.drv'.\n"
            "       Reason: 1 dependency failed."
        )
        self.assertEqual(cli.build_failure(err), "did not build (bambu-studio-02.08)")
        self.assertEqual(
            cli.build_failure("x\nerror: timed out\n"), "did not build: error: timed out"
        )

    def test_totals_render_and_doc(self):
        broad = conf_figures(
            conf_profile(shared=["network"], filesystems=["home"]), conf_row(broadGrants=["home"])
        )
        ro = conf_figures(conf_profile(filesystems=["host:ro"]), conf_row(hostGrants=["host:ro"]))
        plain = conf_figures(conf_profile(devices=["dri"]), conf_row())
        t = confinement.totals([broad, ro, plain])
        self.assertEqual(t["apps"], 3)
        self.assertEqual(t["network"], 1)
        self.assertEqual((t["wholeHome"], t["wholeHomeWritable"]), (2, 1))
        self.assertEqual(t["filesystems"]["host"], {"any": 1, "writable": 0})
        self.assertEqual((t["noHomeOrHost"], t["noNetworkNoHome"]), (1, 1))
        self.assertEqual((t["devices"]["dri"], t["noDevices"]), (1, 2))
        self.assertEqual(t["notMeaningfullySandboxed"], 1)
        self.assertEqual(t["withoutMarks"], 1)
        runs = {
            s: {
                "strictness": s,
                "counts": {"sandboxed": 3, "not-sandboxed": 1, "not-measured": 0},
                "totals": t,
                "apps": [
                    {"appId": "a", "name": "Broad", "status": "sandboxed", "figures": broad},
                    {"appId": "b", "name": "Excluded", "status": "not-sandboxed", "reason": "x"},
                ],
            }
            for s in confinement.STRICTNESS
        }
        doc = {"flatnix": "f", "nixpkgs": "n", "flathubDb": "d", "popular": 4, "runs": runs}
        md = confinement.render(doc)
        self.assertIn(
            "| the whole home directory or more (`home`, `host`) | 2 (67 %) | 2 (67 %) |", md
        )
        self.assertIn('| report: "not meaningfully sandboxed" | 1 (33 %) | 1 (33 %) |', md)
        self.assertIn("| Broad | yes | `home` | - | - | - | - | 1 |", md)
        self.assertIn("- Excluded (`b`): not sandboxed: x", md)
        # the second setting lists only the apps whose row differs
        self.assertIn(
            '`strictness = "narrowed"`: the apps that differ from the table above\n\nNone.', md
        )
        runs["narrowed"]["apps"][0] = {**runs["narrowed"]["apps"][0], "figures": plain}
        md2 = confinement.render(doc)
        tail = md2.split('`strictness = "narrowed"`: the apps')[1]
        self.assertIn("| Broad | no | - | - | `dri` | - | - | - |", tail)
        self.assertNotIn("Not measured", tail)
        text = f"# T\n\nprose\n\n{confinement.BEGIN}\nold\n{confinement.END}\n\nmore\n"
        new = confinement.update_doc(text, md)
        self.assertNotIn("old", new)
        self.assertTrue(new.startswith("# T\n\nprose\n\n" + confinement.BEGIN))
        self.assertTrue(new.endswith(confinement.END + "\n\nmore\n"))
        self.assertEqual(confinement.update_doc(new, md), new)
        with self.assertRaises(ValueError):
            confinement.update_doc("no markers", md)


class ConfinementNix(FakeNix):
    """FakeNix with wrappers and reports written to a directory."""

    def __init__(self, root, plan, wrappers, report_rows):
        super().__init__(plan=plan)
        self.root = root
        self.wrappers = wrappers
        self.report_rows = report_rows
        self.reports: list[tuple[str, list[str]]] = []

    def build(self, installables, out_link, timeout, max_jobs=None, fallback=False):
        app = os.path.basename(out_link)
        w = self.wrappers.get(app)
        if w is None:
            return 1, [], "error: builder failed", 1.0
        return 0, [w], "", 1.0

    def build_report(self, flake, ids, out_link, timeout):
        self.reports.append((self.matrix, list(ids)))
        out = os.path.join(self.root, f"report-{self.matrix}")
        os.makedirs(out, exist_ok=True)
        rows = [self.report_rows[i] for i in ids]
        common.write_json(os.path.join(out, "report.json"), {"packages": rows, "spawn": None})
        return 0, [out], "", 1.0


class ConfinementCommandTest(unittest.TestCase):
    def test_command(self):
        with tempfile.TemporaryDirectory() as tmp:
            ok = fake_wrapper(os.path.join(tmp, "ok"), "org.mozilla.Thunderbird", fs=["home"])
            passed = os.path.join(tmp, "passthrough")
            os.makedirs(passed)
            nx = ConfinementNix(
                tmp,
                plan={
                    "org.mozilla.Thunderbird": app_eval("thunderbird", wrapped=True),
                    "com.bambulab.BambuStudio": app_eval("bambu-studio", wrapped=True),
                    "com.spotify.Client": app_eval("spotify", wrapped=True),
                    "com.example.Missing": {"error": "nixpkgs has no attribute missing-app"},
                    "com.visualstudio.code": app_eval(
                        "vscode", wrapped=False, excludedBecause="editor/IDE"
                    ),
                },
                wrappers={"org.mozilla.Thunderbird": ok, "com.spotify.Client": passed},
                report_rows={
                    "org.mozilla.Thunderbird": conf_row(
                        "org.mozilla.Thunderbird", RECORDED["thunderbird"], broadGrants=["home"]
                    )
                },
            )
            pop = os.path.join(tmp, "popular.json")
            apps = os.path.join(tmp, "apps.json")
            common.write_json(pop, PLAN_POPULAR)
            common.write_json(apps, PLAN_APPS)
            md = os.path.join(tmp, "confinement.md")
            with open(md, "w") as f:
                f.write(f"# C\n\n{confinement.BEGIN}\n{confinement.END}\n")
            out = os.path.join(tmp, "out")
            names = (
                "org.mozilla.Thunderbird,com.bambulab.BambuStudio,com.spotify.Client,"
                "org.vinegarhq.Sober,com.example.Missing,com.visualstudio.code"
            )
            argv = ["--popular", pop, "--apps-table", apps, "confinement", "--apps", names]
            rc = quiet(cli.main, [*argv, "--out", out, "--doc", md], nx=nx)
            self.assertEqual(rc, 0)
            # both settings, each with a report over the sandboxed apps only
            self.assertEqual(
                nx.reports,
                [
                    ("appMatrix", ["org.mozilla.Thunderbird"]),
                    ("appMatrixNarrowed", ["org.mozilla.Thunderbird"]),
                ],
            )
            doc = common.load_json(os.path.join(out, "confinement.json"))
            run = doc["runs"]["flathub"]
            status = {a["appId"]: (a["status"], a.get("reason", "")) for a in run["apps"]}
            self.assertEqual(status["org.mozilla.Thunderbird"], ("sandboxed", ""))
            self.assertEqual(status["com.bambulab.BambuStudio"][0], "not-measured")
            self.assertIn("did not build", status["com.bambulab.BambuStudio"][1])
            self.assertEqual(
                status["com.spotify.Client"],
                ("not-sandboxed", "the wrapper build passed it through"),
            )
            self.assertEqual(status["org.vinegarhq.Sober"][0], "not-measured")
            self.assertEqual(status["com.example.Missing"][0], "not-measured")
            self.assertEqual(
                status["com.visualstudio.code"], ("not-sandboxed", "builtin exclude: editor/IDE")
            )
            self.assertEqual(run["counts"], {"sandboxed": 1, "not-sandboxed": 2, "not-measured": 3})
            self.assertEqual(run["totals"]["wholeHome"], 1)
            self.assertEqual(run["totals"]["network"], 1)
            with open(md) as f:
                text = f.read()
            self.assertIn("| sandboxed by flatnix, measured | 1 | 1 |", text)
            self.assertTrue(text.rstrip().endswith(confinement.END))

    def _setup(self, tmp, report_rows, fail_report=False):
        ok = fake_wrapper(os.path.join(tmp, "ok"), "org.mozilla.Thunderbird")
        nx = ConfinementNix(
            tmp,
            plan={"org.mozilla.Thunderbird": app_eval("thunderbird", wrapped=True)},
            wrappers={"org.mozilla.Thunderbird": ok},
            report_rows=report_rows,
        )
        if fail_report:
            nx.build_report = lambda *a, **k: (1, [], "error: report failed", 1.0)
        pop = os.path.join(tmp, "popular.json")
        apps = os.path.join(tmp, "apps.json")
        common.write_json(pop, PLAN_POPULAR)
        common.write_json(apps, PLAN_APPS)
        argv = ["--popular", pop, "--apps-table", apps, "confinement"]
        return nx, [*argv, "--apps", "org.mozilla.Thunderbird", "--out", os.path.join(tmp, "o")]

    def test_report_without_the_app(self):
        with tempfile.TemporaryDirectory() as tmp:
            row = conf_row("org.mozilla.Thunderbird", RECORDED["thunderbird"])
            row = {**row, "decision": "excluded", "classified": None}
            nx, argv = self._setup(tmp, {"org.mozilla.Thunderbird": row})
            self.assertEqual(quiet(cli.main, argv, nx=nx), 0)
            doc = common.load_json(os.path.join(tmp, "o", "confinement.json"))
            app = doc["runs"]["flathub"]["apps"][0]
            self.assertEqual(
                (app["status"], app["reason"]),
                ("not-sandboxed", "the report does not list it as sandboxed"),
            )

    def test_report_build_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            nx, argv = self._setup(tmp, {}, fail_report=True)
            with self.assertRaises(SystemExit) as cm:
                quiet(cli.main, argv, nx=nx)
            self.assertIn("the report did not build", str(cm.exception.code))


# -------------------------------------------------------------- tested-apps


class TestedAppsTest(unittest.TestCase):
    """docs/tested-apps.md (scripts/app-matrix tested-apps)."""

    POPULAR = {
        "fetchedAt": "2026-12-18T10:25:50Z",
        "apps": [
            {"rank": 1, "appId": "org.example.Works", "name": "Works"},
            {"rank": 2, "appId": "org.example.Warns", "name": "Warns | Pipe"},
            {"rank": 3, "appId": "org.example.Known", "name": "Known"},
            {"rank": 4, "appId": "org.example.Excluded", "name": "Excluded"},
            {"rank": 5, "appId": "org.example.Broken", "name": "Broken"},
            {"rank": 6, "appId": "org.example.NoVm", "name": "NoVm"},
        ],
    }
    APPS = {"apps": {"org.example.Works": {"attr": "works"}}}

    def expected(self, **extra):
        apps = {
            "org.example.Works": {"verdict": "pass"},
            "org.example.Warns": {"verdict": "warn", "warnings": ["broad-grant", "dbus-denials"]},
            "org.example.Known": {
                "verdict": "fail",
                "detail": "window",
                "category": "known-issue",
                "link": "docs/compatibility.md",
                "why": "needs a setting",
            },
            "org.example.Excluded": {
                "verdict": "skip",
                "detail": "not-sandboxed",
                "category": "known-issue",
                "link": "lib/data/excludes.json",
                "why": "a builtin exclude",
            },
            "org.example.Broken": {
                "verdict": "fail",
                "detail": "launch",
                "category": "not-flatnix",
                "why": "fails without flatnix too",
            },
            "org.example.NoVm": {
                "verdict": "fail",
                "detail": "blank",
                "category": "environment",
                "why": "no camera",
            },
        }
        apps.update(extra)
        return {
            "source": {"run": "https://example.invalid/run/1", "date": "2026-12-18"},
            "apps": apps,
        }

    def rows(self, page):
        return {
            line.split("`")[1]: line.split(" | ")[3]
            for line in page.splitlines()
            if line.startswith("| ") and "<br>`" in line
        }

    def test_labels_and_links(self):
        page = testedapps.render(self.expected(), self.POPULAR, self.APPS)
        self.assertEqual(
            self.rows(page),
            {
                "org.example.Works": "starts",
                "org.example.Warns": "starts, with warnings",
                "org.example.Known": "known issue",
                "org.example.Excluded": "not sandboxed by default",
                "org.example.Broken": "fails without flatnix too",
                "org.example.NoVm": "not tested",
            },
        )
        self.assertIn("Warns \\| Pipe", page)
        self.assertIn("[details](compatibility.md)", page)
        self.assertIn("[details](../lib/data/excludes.json)", page)
        self.assertIn("(#broad-grant)", page)
        self.assertIn("### `broad-grant`", page)
        self.assertNotIn("### `coredump`", page)
        self.assertIn("](security-tradeoffs/04-", page)
        self.assertNotIn("](docs/", page)
        self.assertIn("5 of the 6 apps were launched", page)
        self.assertIn("No app in this list has one.", page)

    def test_a_security_failure_is_not_denied(self):
        breach = {
            "verdict": "fail",
            "detail": "security",
            "category": "known-issue",
            "link": "https://example.invalid/1",
            "why": "a canary was visible",
        }
        page = testedapps.render(
            self.expected(**{"org.example.Works": breach}), self.POPULAR, self.APPS
        )
        self.assertNotIn("No app in this list has one.", page)

    def test_a_warning_without_plain_words_is_an_error(self):
        warn = {"verdict": "warn", "warnings": ["brand-new-kind"]}
        with self.assertRaisesRegex(ValueError, "brand-new-kind"):
            testedapps.render(self.expected(**{"org.example.Works": warn}), self.POPULAR, self.APPS)

    def test_every_recorded_warning_has_plain_words(self):
        real = common.load_json(os.path.join(HERE, "expected.json"))
        self.assertEqual(testedapps.unknown_warnings(real), [])

    def test_check_finds_a_stale_page(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = os.path.join(tmp, "tested-apps.md")
            self.assertEqual(quiet(cli.main, ["tested-apps", "--out", out]), 0)
            self.assertEqual(quiet(cli.main, ["tested-apps", "--out", out, "--check"]), 0)
            with open(out, "a", encoding="utf-8") as f:
                f.write("edited by hand\n")
            self.assertEqual(quiet(cli.main, ["tested-apps", "--out", out, "--check"]), 1)
            os.remove(out)
            self.assertEqual(quiet(cli.main, ["tested-apps", "--out", out, "--check"]), 1)


if __name__ == "__main__":
    unittest.main()
