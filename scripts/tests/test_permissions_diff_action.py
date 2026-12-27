#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tests for the permissions-diff GitHub Action (.github/actions/permissions-diff
and permissions-diff-comment, docs/updates.md 2.4).

  python3 -I -B scripts/tests/test_permissions_diff_action.py

run.sh runs against a throwaway git repository with two commits and a stub
`nix` that "builds" a flake attribute by naming a fixture file in the
commit's tree. The comparison uses the real flatnix-permissions-diff when
it is built (FLATNIX_PERMISSIONS_DIFF, which `just unit-scripts` builds
and sets, so that the test never depends on an earlier build; a named
binary that is missing is an error; or launcher/target/debug after
`cargo test`) and a stub with canned output otherwise. comment.sh runs
against a stub `gh`. Nothing here talks to GitHub or builds with Nix.
"""

import importlib.util
import json
import os
import re
import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
ACTION = ROOT / ".github" / "actions" / "permissions-diff"
COMMENT = ROOT / ".github" / "actions" / "permissions-diff-comment"

spec = importlib.util.spec_from_file_location("render", ACTION / "render.py")
render = importlib.util.module_from_spec(spec)
spec.loader.exec_module(render)


def entry(pkg, perms, options=None):
    return {
        "appId": "x",
        "package": pkg,
        "source": "flathub",
        "permissions": perms,
        "options": options or {},
    }


def manifest(apps):
    return {"kind": "flatnix-permissions", "schemaVersion": 1, "apps": apps}


OLD = manifest(
    {
        "org.a.A": entry("a-1", {"context": {"shared": ["ipc"]}}),
        "org.b.B": entry("b-1", {"context": {"sockets": ["x11", "wayland"]}}),
    }
)
NEW = manifest(
    {
        "org.a.A": entry("a-2", {"context": {"shared": ["ipc", "network"]}}),
        "org.b.B": entry("b-1", {"context": {"sockets": ["wayland"]}}),
    }
)
NARROWER = manifest(
    {
        "org.a.A": entry("a-1", {"context": {"shared": ["ipc"]}}),
        "org.b.B": entry("b-1", {"context": {"sockets": ["wayland"]}}),
    }
)
CANNED = [
    {
        "app": "org.a.A",
        "status": "widened",
        "oldPackage": "a-1",
        "newPackage": "a-2",
        "renamedFrom": None,
        "changes": [{"direction": "widen", "change": "+ shared=network"}],
    },
    {
        "app": "org.b.B",
        "status": "narrowed",
        "oldPackage": "b-1",
        "newPackage": "b-1",
        "renamedFrom": None,
        "changes": [{"direction": "narrow", "change": "- sockets=x11"}],
    },
]


def real_tool():
    env = os.environ.get("FLATNIX_PERMISSIONS_DIFF")
    if env:
        # named, so it must be there: `just unit-scripts` builds it first
        if not os.access(env, os.X_OK):
            raise SystemExit(f"FLATNIX_PERMISSIONS_DIFF={env} is not an executable")
        return Path(env)
    p = ROOT / "launcher" / "target" / "debug" / "flatnix-permissions-diff"
    return p if p.exists() else None


def report(confs, pr=7, sha="a" * 40):
    return {"version": 1, "pullRequest": pr, "headSha": sha, "configurations": confs}


def fences_balanced(md):
    """Every opening fence has a closing one of the same length at least."""
    open_fence = None
    for line in md.splitlines():
        m = re.fullmatch(r"(`{3,})(\w*)", line)
        if not m:
            continue
        if open_fence is None:
            open_fence = m.group(1)
        elif len(m.group(1)) >= len(open_fence) and not m.group(2):
            open_fence = None
    return open_fence is None


def outside_fences(md):
    out, open_fence = [], None
    for line in md.splitlines():
        m = re.fullmatch(r"(`{3,})(\w*)", line)
        if open_fence is None:
            if m:
                open_fence = m.group(1)
            else:
                out.append(line)
        elif m and len(m.group(1)) >= len(open_fence) and not m.group(2):
            open_fence = None
    return "\n".join(out)


class Render(unittest.TestCase):
    def test_valid_report_round_trips(self):
        r = render.validate(report([{"name": "c", "diff": CANNED}]))
        self.assertEqual(r["configurations"][0]["diff"][0]["app"], "org.a.A")
        self.assertTrue(render.widens(r["configurations"][0]["diff"]))
        self.assertFalse(render.widens(CANNED[1:]))

    def test_invalid_reports_are_refused(self):
        bad = [
            "not an object",
            {"version": 2, "configurations": []},
            report([], pr="7"),
            report([], pr=True),
            report([], pr=-1),
            report([], sha="HEAD"),
            report([], sha="a" * 40 + "\n"),
            report([{"name": 1, "diff": []}]),
            report([{"name": "c", "diff": {}}]),
            report([{"name": "c", "diff": [dict(CANNED[0], status="safe")]}]),
            report([{"name": "c", "diff": [dict(CANNED[0], app=["x"])]}]),
            report([{"name": "c", "diff": [dict(CANNED[0], changes=[{"direction": "up"}])]}]),
            report([{"name": "x" * 1000, "diff": []}]),
        ]
        for b in bad:
            with self.subTest(b=str(b)[:80]), self.assertRaises(render.Invalid):
                render.validate(b)

    def test_untrusted_strings_stay_inside_code_blocks(self):
        evil = (
            "org.evil.E```\n## @someone <img src=x onerror=alert(1)> [x](https://example.invalid)"
        )
        diff = [
            dict(
                CANNED[0],
                app=evil,
                changes=[{"direction": "widen", "change": "+ ````` \r\n<details>@team"}],
            )
        ]
        md = render.markdown(render.validate(report([{"name": "```\n# x @a", "diff": diff}])))
        self.assertTrue(fences_balanced(md), md)
        outside = outside_fences(md)
        for s in ("@", "<img", "<details>", "](", "evil"):
            self.assertNotIn(s, outside, md)
        # the fence is longer than any backtick run in the text
        self.assertIn("``````text", md)
        self.assertTrue(md.startswith(render.MARKER))

    def test_counts_and_texts(self):
        md = render.markdown(
            render.validate(
                report(
                    [
                        {"name": "one", "diff": CANNED},
                        {"name": "two", "diff": []},
                        {"name": "three", "error": "the base does not build"},
                    ]
                )
            )
        )
        self.assertIn("| 1 | 0 | 1 | 1 | 0 | 0 | 0 |", md)
        self.assertIn("| 3 | error |", md)
        self.assertIn("org.a.A (a-1 -> a-2): WIDENED\n    + shared=network", md)
        self.assertIn("org.b.B (b-1): narrowed", md)
        self.assertIn("No sandbox permission changes.", md)
        self.assertIn("the base does not build", md)

    def test_a_sandbox_that_disappears_is_a_widening(self):
        gone = [
            {
                "app": "org.a.A",
                "status": "unsandboxed",
                "oldPackage": "a-1",
                "newPackage": None,
                "renamedFrom": None,
                "changes": [
                    {
                        "direction": "widen",
                        "change": "! sandbox removed: a is installed unsandboxed",
                    }
                ],
            }
        ]
        r = render.validate(report([{"name": "one", "diff": gone}]))
        self.assertTrue(render.widens(r["configurations"][0]["diff"]))
        md = render.markdown(r)
        self.assertIn("| # | Sandbox removed | Widened |", md)
        self.assertIn("| 1 | 1 | 0 | 0 | 0 | 0 | 0 |", md)
        self.assertIn("org.a.A (a-1): SANDBOX REMOVED", md)
        # a plain removal (uninstalled) is not
        removed = [dict(gone[0], status="removed", changes=[])]
        self.assertFalse(render.widens(render.validate_diff(removed, "d")))

    def test_an_app_id_change_is_named_as_one(self):
        moved = [
            {
                "app": "org.flatnix.foo",
                "status": "changed",
                "oldPackage": "foo-1",
                "newPackage": "foo-2",
                "renamedFrom": "org.example.Foo",
                "idChanged": True,
                "changes": [{"direction": "other", "change": "~ app ID: org.example.Foo -> x"}],
            }
        ]
        r = render.validate(report([{"name": "one", "diff": moved}]))
        md = render.markdown(r)
        self.assertIn("org.flatnix.foo (foo-1 -> foo-2, app ID changed from org.example.Foo)", md)
        # a Flathub rename (and a tool that does not set the field) stays one
        eol = [{k: v for k, v in moved[0].items() if k != "idChanged"}]
        md = render.markdown(render.validate(report([{"name": "one", "diff": eol}])))
        self.assertIn("renamed from org.example.Foo", md)

    def test_long_reports_are_cut_within_the_limit(self):
        many = [
            dict(
                CANNED[0],
                app=f"org.a.A{i}",
                changes=[{"direction": "widen", "change": "+ " + "x" * 500}],
            )
            for i in range(400)
        ]
        for confs in (
            [{"name": "big", "diff": many}],
            [{"name": f"c{i}", "diff": many[:50]} for i in range(20)],
        ):
            md = render.markdown(render.validate(report(confs)), limit=20000)
            self.assertLessEqual(len(md), 20000)
            self.assertTrue(fences_balanced(md), md[-500:])
            self.assertIn("artifact", md)

    def test_the_disclaimer_is_never_cut(self):
        # a report of any length keeps the closing paragraph, also when a
        # configuration is left out or cut inside its block
        for n in range(0, 400):
            lines = [{"direction": "widen", "change": "+ " + "y" * 60} for _ in range(n)]
            for confs in (
                [{"name": "one", "diff": [dict(CANNED[0], changes=lines)]}],
                [
                    {"name": "one", "diff": [dict(CANNED[0], changes=lines)]},
                    {"name": "two", "diff": [dict(CANNED[0], changes=lines)]},
                ],
            ):
                md = render.markdown(render.validate(report(confs)), limit=20000)
                with self.subTest(n=n, confs=len(confs)):
                    self.assertLessEqual(len(md), 20000)
                    self.assertTrue(fences_balanced(md), md[-500:])
                    self.assertTrue("it does not prove anything" in md, md[-300:])

    def collect(self, t, *confs):
        """render.py collect with the given (name, diff or --error) pairs."""
        args = [str(t / "report.json"), "7", "a" * 40]
        for i, (name, diff) in enumerate(confs):
            if isinstance(diff, str):
                args += [name, "--error", diff]
            else:
                p = t / f"{i}.json"
                p.write_text(json.dumps(diff))
                args += [name, str(p)]
        return subprocess.run(
            ["python3", "-I", ACTION / "render.py", "collect", *args],
            capture_output=True,
            text=True,
        )

    def test_collect_cuts_over_long_strings_of_the_tool(self):
        # the tool's own output is trusted: a long change (an environment
        # variable of a few thousand characters) is cut, not refused
        long = dict(
            CANNED[0],
            app="org.a." + "A" * 600,
            changes=[{"direction": "widen", "change": "+ env XDG_DATA_DIRS=" + "/x" * 3000}],
        )
        with tempfile.TemporaryDirectory() as t:
            t = Path(t)
            r = self.collect(t, ("n" * 300, [long]), ("bad", "e" * 9000))
            self.assertEqual(r.returncode, 0, r.stderr)
            rep = render.load(t / "report.json")
            c0, c1 = rep["configurations"]
            self.assertLessEqual(len(c0["name"]), render.MAX_NAME)
            d = c0["diff"][0]
            self.assertTrue(d["app"].startswith("org.a.AAA"))
            self.assertIn("(cut)", d["app"])
            self.assertTrue(d["changes"][0]["change"].startswith("+ env XDG_DATA_DIRS=/x"))
            self.assertIn("(cut)", d["changes"][0]["change"])
            self.assertEqual(d["status"], "widened")
            self.assertIn("(cut)", c1["error"])
            self.assertTrue(render.widens(c0["diff"]))

    def test_collect_records_an_error_for_output_it_does_not_understand(self):
        with tempfile.TemporaryDirectory() as t:
            t = Path(t)
            r = self.collect(
                t, ("odd", [dict(CANNED[0], status="safe")]), ("good", CANNED), ("obj", {})
            )
            self.assertEqual(r.returncode, 0, r.stderr)
            c = render.load(t / "report.json")["configurations"]
            self.assertIn("not understood", c[0]["error"])
            self.assertEqual(c[1]["diff"][0]["app"], "org.a.A")
            self.assertIn("not understood", c[2]["error"])

    def test_collect_keeps_the_report_within_its_size_limit(self):
        huge = [
            dict(
                CANNED[0], app=f"org.a.A{i}", changes=[{"direction": "widen", "change": "x" * 4000}]
            )
            for i in range(400)
        ]
        with tempfile.TemporaryDirectory() as t:
            t = Path(t)
            r = self.collect(t, *[(f"c{i}", huge) for i in range(4)], ("small", CANNED))
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertLessEqual((t / "report.json").stat().st_size, render.MAX_REPORT_BYTES)
            c = render.load(t / "report.json")["configurations"]
            self.assertEqual(len(c), 5)
            self.assertTrue(any("too large" in x.get("error", "") for x in c))
            self.assertEqual(c[4]["diff"][0]["app"], "org.a.A")

    def test_check_cli(self):
        with tempfile.TemporaryDirectory() as t:
            p = Path(t) / "r.json"
            p.write_text(json.dumps(report([], sha="b" * 40)))
            ok = subprocess.run(
                ["python3", "-I", ACTION / "render.py", "check", p, "--head-sha", "b" * 40],
                capture_output=True,
                text=True,
            )
            self.assertEqual((ok.returncode, ok.stdout.strip()), (0, "7"))
            moved = subprocess.run(
                ["python3", "-I", ACTION / "render.py", "check", p, "--head-sha", "c" * 40],
                capture_output=True,
                text=True,
            )
            self.assertEqual(moved.returncode, 3)
            p.write_bytes(b"\xff")
            self.assertEqual(
                subprocess.run(
                    ["python3", "-I", ACTION / "render.py", "check", p], capture_output=True
                ).returncode,
                3,
            )


STUB_NIX = textwrap.dedent(
    """\
    #!/usr/bin/env bash
    # nix build --no-link --print-out-paths path:DIR#ATTR: copy DIR/ATTR.json
    # out (run.sh deletes the trees); ATTR "tool" is $STUB_TOOL_DIR
    set -eu
    ref=${@: -1}
    dir=${ref#path:}; dir=${dir%%#*}; attr=${ref#*#}
    echo "$ref" >>"$STUB_LOG"
    if [ "$attr" = tool ] || [ "$attr" = flatnix-run ]; then echo "$STUB_TOOL_DIR"; exit 0; fi
    [ -f "$dir/$attr.json" ] || { echo "error: no attribute $attr" >&2; exit 1; }
    out=$(mktemp -d)/$attr.json; cp "$dir/$attr.json" "$out"; echo "$out"
    """
)

STUB_TOOL = textwrap.dedent(
    """\
    #!/usr/bin/env bash
    # canned flatnix-permissions-diff --json --exit-code OLD NEW
    if cmp -s "$3" "$4"; then echo '[]'; exit 0; fi
    cat "$STUB_CANNED"; exit 1
    """
)


class Run(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.t = Path(self._tmp.name)
        self.repo = self.t / "repo"
        self.bin = self.t / "bin"
        self.bin.mkdir()
        (self.bin / "nix").write_text(STUB_NIX)
        (self.bin / "nix").chmod(0o755)
        tool_dir = self.t / "tool"
        (tool_dir / "bin").mkdir(parents=True)
        real = real_tool()
        if real:
            (tool_dir / "bin" / "flatnix-permissions-diff").symlink_to(real)
        else:
            (tool_dir / "bin" / "flatnix-permissions-diff").write_text(STUB_TOOL)
            (tool_dir / "bin" / "flatnix-permissions-diff").chmod(0o755)
        (self.t / "canned.json").write_text(json.dumps(CANNED))
        self.env = {
            "PATH": f"{self.bin}:{os.environ['PATH']}",
            "HOME": str(self.t),
            "GIT_CONFIG_GLOBAL": "/dev/null",
            "GIT_CONFIG_NOSYSTEM": "1",
            "STUB_LOG": str(self.t / "nix.log"),
            "STUB_TOOL_DIR": str(tool_dir),
            "STUB_CANNED": str(self.t / "canned.json"),
            "OUT": str(self.t / "out"),
            "REPO": str(self.repo),
            "ACTION_ROOT": str(ROOT),
            "GITHUB_STEP_SUMMARY": str(self.t / "summary"),
            "GITHUB_OUTPUT": str(self.t / "output"),
        }
        self.repo.mkdir()
        self.git("init", "-q", "-b", "main")
        self.base = self.commit({"sys.json": OLD, "baseline.json": OLD})
        self.head = self.commit({"sys.json": NEW, "same.json": OLD, "baseline.json": NEW})

    def tearDown(self):
        self._tmp.cleanup()

    def git(self, *args):
        return subprocess.run(
            ["git", "-c", "user.name=t", "-c", "user.email=t@localhost", *args],
            cwd=self.repo,
            env=self.env,
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()

    def commit(self, files):
        for name, content in files.items():
            (self.repo / name).write_text(json.dumps(content))
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "x")
        return self.git("rev-parse", "HEAD")

    def run_action(self, **env):
        e = {**self.env, "BASE": self.base, "TOOL": "tool", **env}
        return subprocess.run(["bash", ACTION / "run.sh"], env=e, capture_output=True, text=True)

    def outputs(self):
        return dict(line.split("=", 1) for line in (self.t / "output").read_text().splitlines())

    def report(self):
        return json.loads((self.t / "out" / "report.json").read_text())

    def test_widening_is_reported_and_fails_only_when_asked(self):
        r = self.run_action(CONFIGURATIONS="sys\n", PULL_REQUEST="7")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.outputs()["widened"], "true")
        rep = self.report()
        self.assertEqual((rep["pullRequest"], rep["headSha"]), (7, self.head))
        statuses = {d["app"]: d["status"] for d in rep["configurations"][0]["diff"]}
        self.assertEqual(statuses, {"org.a.A": "widened", "org.b.B": "narrowed"})
        summary = (self.t / "summary").read_text()
        self.assertIn("org.a.A (a-1 -> a-2): WIDENED", summary)
        self.assertIn("+ shared=network", summary)
        # the base is built from the base commit's tree, the head from the head's
        log = (self.t / "nix.log").read_text()
        self.assertRegex(log, r"path:.*/base/\.#sys")
        self.assertRegex(log, r"path:.*/head/\.#sys")

        r = self.run_action(CONFIGURATIONS="sys", FAIL_ON_WIDEN="true")
        self.assertEqual(r.returncode, 1)
        self.assertIn("widened", r.stderr)
        self.assertTrue((self.t / "out" / "report.json").exists())

    def test_no_change_passes(self):
        self.commit({"sys.json": OLD})
        self.base = self.git("rev-parse", "HEAD")
        self.commit({"README": "x"})
        r = self.run_action(CONFIGURATIONS="  sys  \n\n", FAIL_ON_WIDEN="true")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.outputs()["widened"], "false")
        self.assertIn("No sandbox permission changes.", (self.t / "summary").read_text())

    def test_a_configuration_that_does_not_build_fails_the_job(self):
        r = self.run_action(CONFIGURATIONS="sys\nsame\n")
        # `same` is new in the head: the base has no such attribute
        self.assertEqual(r.returncode, 1)
        confs = self.report()["configurations"]
        self.assertEqual(confs[1]["name"], "same")
        self.assertIn("base does not build", confs[1]["error"])
        self.assertIn("| 2 | error |", (self.t / "summary").read_text())

    def test_baseline_is_read_at_the_base_commit(self):
        # the head's baseline.json equals NEW; the base's equals OLD
        r = self.run_action(CONFIGURATIONS="sys", BASELINE="baseline.json")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.outputs()["widened"], "true")
        self.assertNotIn("/base/", (self.t / "nix.log").read_text())

    def test_paths_outside_the_repository_are_refused(self):
        for env in ({"FLAKE": "../x"}, {"FLAKE": "/etc"}, {"BASELINE": "../../etc/passwd"}):
            with self.subTest(env=env):
                r = self.run_action(CONFIGURATIONS="sys", **env)
                self.assertEqual(r.returncode, 2, r.stderr)

    def test_no_base_is_an_error(self):
        r = self.run_action(CONFIGURATIONS="sys", BASE="")
        self.assertEqual(r.returncode, 2)
        self.assertIn("no base commit", r.stderr)

    def test_a_long_change_is_reported_not_fatal(self):
        long = [
            dict(
                CANNED[0],
                changes=[{"direction": "widen", "change": "+ env XDG_DATA_DIRS=" + "/x" * 3000}],
            )
        ]
        (self.t / "canned.json").write_text(json.dumps(long))
        tool = self.t / "stubtool" / "bin"
        tool.mkdir(parents=True)
        (tool / "flatnix-permissions-diff").write_text(STUB_TOOL)
        (tool / "flatnix-permissions-diff").chmod(0o755)
        r = self.run_action(CONFIGURATIONS="sys", STUB_TOOL_DIR=str(tool.parent))
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.outputs()["widened"], "true")
        self.assertIn("XDG_DATA_DIRS", (self.t / "summary").read_text())

    def test_too_many_configurations_are_refused_before_building(self):
        confs = "\n".join(f"c{i}" for i in range(101))
        r = self.run_action(CONFIGURATIONS=confs)
        self.assertEqual(r.returncode, 2)
        self.assertIn("at most 100", r.stderr)
        self.assertFalse((self.t / "nix.log").exists())

    def test_the_base_of_a_merge_checkout_is_its_first_parent(self):
        # actions/checkout builds refs/pull/N/merge: the pull request's head
        # merged into the base branch as it is now. Here the base branch moved
        # on after the event's base commit (self.head widened org.a.A); the
        # report must not blame the pull request, which changes no app, for it.
        self.git("checkout", "-q", "-b", "pr", self.base)
        pr_head = self.commit({"other.json": {}})
        self.git("checkout", "-q", "main")
        self.git("merge", "-q", "--no-ff", "-m", "merge", "pr")
        r = self.run_action(
            CONFIGURATIONS="sys",
            BASE="",
            DEFAULT_BASE=self.base,
            REPORT_SHA=pr_head,
            FAIL_ON_WIDEN="true",
        )
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.outputs()["widened"], "false")
        self.assertEqual(self.report()["headSha"], pr_head)
        # a checkout that is not that merge is compared with the event's base
        r = self.run_action(
            CONFIGURATIONS="sys", BASE="", DEFAULT_BASE=self.base, FAIL_ON_WIDEN="true"
        )
        self.assertEqual(r.returncode, 1, r.stderr)

    @unittest.skipUnless(real_tool(), "flatnix-permissions-diff is not built")
    def test_real_tool_sandbox_removed_fails(self):
        # org.a.A's package is still installed, but no longer sandboxed
        m = manifest({"org.b.B": entry("b-1", {"context": {"sockets": ["wayland"]}})})
        m["unsandboxed"] = ["a"]
        self.commit({"sys.json": m})
        r = self.run_action(CONFIGURATIONS="sys", FAIL_ON_WIDEN="true")
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(self.outputs()["widened"], "true")
        statuses = {d["app"]: d["status"] for d in self.report()["configurations"][0]["diff"]}
        self.assertEqual(statuses["org.a.A"], "unsandboxed")
        self.assertIn("SANDBOX REMOVED", (self.t / "summary").read_text())

    @unittest.skipUnless(real_tool(), "flatnix-permissions-diff is not built")
    def test_real_tool_narrowing_only(self):
        self.commit({"sys.json": NARROWER})
        r = self.run_action(CONFIGURATIONS="sys", FAIL_ON_WIDEN="true")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.outputs()["widened"], "false")


STUB_GH = textwrap.dedent(
    """\
    #!/usr/bin/env bash
    # gh api: canned answers from $STUB_DIR, writes logged to $STUB_DIR/log
    set -eu
    echo "$*" >>"$STUB_DIR/log"
    args="$*"
    case "$args" in
      "api user --jq .login")
        # GITHUB_TOKEN may not read /user: gh prints the answer and fails
        [ ! -e "$STUB_DIR/no-user" ] || { cat "$STUB_DIR/no-user"; exit 1; }
        echo flatnix-bot ;;
      "api repos/o/r/pulls/"*) cat "$STUB_DIR/pull" ;;
      "api --paginate repos/o/r/issues/"*) jq -r "${@: -1}" "$STUB_DIR/comments" ;;
      *"--method PATCH"* | *"--method POST"*)
        for a in "$@"; do case "$a" in body=@*) cp "${a#body=@}" "$STUB_DIR/body" ;; esac; done ;;
      *) echo "unexpected: $args" >&2; exit 1 ;;
    esac
    """
)


class Comment(unittest.TestCase):
    sha = "d" * 40

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.t = Path(self._tmp.name)
        (self.t / "gh").write_text(STUB_GH)
        (self.t / "gh").chmod(0o755)
        self.comments([])
        self.pull(f"open\t{self.sha}")
        self.write(report([{"name": "sys", "diff": CANNED}], pr=12, sha=self.sha))

    def tearDown(self):
        self._tmp.cleanup()

    def comments(self, by):
        """The pull request's comments: (id, login), all with the marker."""
        marked = render.MARKER + "\nx"
        (self.t / "comments").write_text(
            json.dumps([{"id": i, "user": {"login": who}, "body": marked} for i, who in by])
        )

    def pull(self, text):
        (self.t / "pull").write_text(text + "\n")

    def write(self, rep):
        (self.t / "report.json").write_text(json.dumps(rep))

    def run_comment(self, **env):
        e = {
            "PATH": os.environ["PATH"],
            "GH": str(self.t / "gh"),
            "STUB_DIR": str(self.t),
            "REPORT": str(self.t / "report.json"),
            "REPO": "o/r",
            "HEAD_SHA": self.sha,
            **env,
        }
        return subprocess.run(
            ["bash", COMMENT / "comment.sh"], env=e, capture_output=True, text=True
        )

    def log(self):
        p = self.t / "log"
        return p.read_text() if p.exists() else ""

    def test_posts_then_updates(self):
        r = self.run_comment()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--method POST repos/o/r/issues/12/comments", self.log())
        self.assertTrue((self.t / "body").read_text().startswith(render.MARKER))
        # ours is the newest one with the marker, not someone else's copy
        self.comments([(98, "flatnix-bot"), (99, "flatnix-bot"), (100, "someone")])
        r = self.run_comment()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--method PATCH repos/o/r/issues/comments/99", self.log())

    def test_the_default_token_cannot_read_its_user(self):
        (self.t / "no-user").write_text(
            '{"message": "Resource not accessible by integration", "status": "403"}\n'
        )
        r = self.run_comment()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--method POST repos/o/r/issues/12/comments", self.log())
        self.comments([(99, "github-actions[bot]"), (100, "someone")])
        r = self.run_comment()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("--method PATCH repos/o/r/issues/comments/99", self.log())

    def test_refuses_what_it_cannot_verify(self):
        cases = [
            ("moved on", lambda: self.pull(f"open\t{'e' * 40}")),
            ("closed", lambda: self.pull(f"closed\t{self.sha}")),
            ("other commit", lambda: self.write(report([], pr=12, sha="e" * 40))),
            ("no number", lambda: self.write(report([], pr=None, sha=self.sha))),
            ("garbage", lambda: (self.t / "report.json").write_text("{")),
        ]
        for what, setup in cases:
            with self.subTest(what):
                (self.t / "log").unlink(missing_ok=True)
                self.pull(f"open\t{self.sha}")
                self.write(report([{"name": "sys", "diff": CANNED}], pr=12, sha=self.sha))
                setup()
                r = self.run_comment()
                self.assertNotEqual(r.returncode, 0, what)
                self.assertNotIn("--method", self.log(), what)

    def test_head_sha_must_be_a_hash(self):
        r = self.run_comment(HEAD_SHA="main")
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.log(), "")


if __name__ == "__main__":
    if not shutil.which("git"):
        raise SystemExit("git is needed")
    unittest.main()
