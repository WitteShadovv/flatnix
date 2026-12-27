# SPDX-License-Identifier: GPL-3.0-or-later
"""The shell conditions of helpers.py that wait for something to be gone
(no_match, no_process, unit_stopped, unlocked), run by bash on this machine
against stand-in commands: python3 -I -B tests/vm/test_waits.py. No VM.

Each condition must hold only on the answer that says "gone", never when
the command that looks fails."""

import ast
import os
import shutil
import stat
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
NAMES = ("no_match", "no_process", "unit_stopped", "unlocked")


def load_helpers(fake_bin: str) -> dict:
    """The functions NAMES of helpers.py, without its prelude (which needs
    the VM driver's CFG_JSON and `machine`)."""
    with open(os.path.join(HERE, "helpers.py"), encoding="utf-8") as f:
        tree = ast.parse(f.read())
    funcs = [n for n in tree.body if isinstance(n, ast.FunctionDef) and n.name in NAMES]
    ns: dict = {"CFG": {"hostcheck": os.path.join(fake_bin, "hostcheck")}}
    exec("import shlex\nfrom typing import Any\n", ns)
    exec(compile(ast.Module(body=funcs, type_ignores=[]), "helpers.py", "exec"), ns)
    return ns


class Waits(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = tempfile.mkdtemp(prefix="flatnix-waits-")
        self.bin = os.path.join(self.dir, "bin")
        os.mkdir(self.bin)
        self.h = load_helpers(self.bin)

    def tearDown(self) -> None:
        shutil.rmtree(self.dir, ignore_errors=True)

    def fake(self, name: str, out: str, rc: int) -> None:
        """A stand-in `name` that prints `out` and exits `rc`."""
        p = os.path.join(self.bin, name)
        with open(p, "w") as f:
            f.write(f"#!/bin/sh\nprintf '%s' '{out}'\nexit {rc}\n")
        os.chmod(p, os.stat(p).st_mode | stat.S_IXUSR)

    def holds(self, cond: str) -> bool:
        """`cond` as the driver runs a root command (`set -euo pipefail`)
        and as the test user's login shell runs one (no options); both must
        agree."""
        env = {"PATH": f"{self.bin}:{os.environ['PATH']}"}
        r = [
            subprocess.run(["bash", "-c", pre + cond], env=env, capture_output=True).returncode
            for pre in ("set -euo pipefail; ", "")
        ]
        self.assertEqual(r[0] == 0, r[1] == 0, f"options change the verdict of {cond!r}: {r}")
        return r[0] == 0

    def test_no_match(self) -> None:
        cond = self.h["no_match"]("ss -Hltn", ".")
        self.fake("ss", "", 0)
        self.assertTrue(self.holds(cond), "nothing listed")
        self.fake("ss", "LISTEN 0 5 127.0.0.1:6040", 0)
        self.assertFalse(self.holds(cond), "a listener")
        self.fake("ss", "", 1)
        self.assertFalse(self.holds(cond), "ss failed")

    def test_no_match_fixed_string(self) -> None:
        cond = self.h["no_match"]("lister", "a.b", fixed=True)
        self.fake("lister", "axb", 0)
        self.assertTrue(self.holds(cond), "a.b is a fixed string")
        self.fake("lister", "x a.b y", 0)
        self.assertFalse(self.holds(cond))
        self.fake("lister", "", 3)
        self.assertFalse(self.holds(cond), "the lister failed")

    def test_no_match_long_output(self) -> None:
        # a match early in a long output: grep stops reading, and a writer
        # in a pipe would die of SIGPIPE (a pipeline status, under
        # pipefail, that `!` would turn into a pass)
        cond = self.h["no_match"]("lister", "here")
        p = os.path.join(self.bin, "lister")
        with open(p, "w") as f:
            f.write("#!/bin/sh\necho here\nseq 1 200000\n")
        os.chmod(p, 0o755)
        self.assertFalse(self.holds(cond))

    def test_no_process(self) -> None:
        cond = self.h["no_process"]("-x app")
        self.fake("pgrep", "", 1)
        self.assertTrue(self.holds(cond))
        self.fake("pgrep", "123", 0)
        self.assertFalse(self.holds(cond))
        for rc in (2, 3):
            self.fake("pgrep", "", rc)
            self.assertFalse(self.holds(cond), f"pgrep exit {rc}")

    def fake_systemctl(self, state: str, rc: int, load: str) -> None:
        """A stand-in systemctl: `is-active` prints `state` and exits `rc`,
        `show -P LoadState` prints `load` (nothing and exit 1 for "")."""
        p = os.path.join(self.bin, "systemctl")
        with open(p, "w") as f:
            f.write(
                "#!/bin/sh\n"
                f"if [ \"$2\" = is-active ]; then printf '%s' '{state}'; exit {rc}; fi\n"
                f"[ -n '{load}' ] || exit 1\n"
                f"printf '%s\\n' '{load}'\n"
            )
        os.chmod(p, 0o755)

    def test_unit_stopped(self) -> None:
        cond = self.h["unit_stopped"]("u.service")
        transient = self.h["unit_stopped"]("u.service", transient=True)
        for state, rc, load, want, want_transient in (
            ("inactive", 3, "loaded", True, True),
            ("failed", 3, "loaded", True, True),
            ("active", 0, "loaded", False, False),
            ("deactivating", 3, "loaded", False, False),
            ("", 1, "", False, False),  # no bus: systemctl printed nothing
            # a misspelled unit, or a transient one that exited cleanly
            ("inactive", 3, "not-found", False, True),
            ("inactive", 3, "", False, False),
            ("inactive", 3, "bad-setting", False, False),
        ):
            self.fake_systemctl(state, rc, load)
            self.assertEqual(self.holds(cond), want, f"{state!r} exit {rc} LoadState {load!r}")
            self.assertEqual(
                self.holds(transient),
                want_transient,
                f"transient: {state!r} exit {rc} LoadState {load!r}",
            )

    def test_unlocked(self) -> None:
        path = os.path.join(self.dir, "ref")
        open(path, "w").close()
        for out, rc, want in (("unlocked", 0, True), ("locked", 0, False), ("", 1, False)):
            self.fake("hostcheck", out, rc)
            self.assertEqual(self.holds(self.h["unlocked"](path)), want, f"{out!r} exit {rc}")
        os.unlink(path)
        self.fake("hostcheck", "", 1)
        self.assertFalse(self.holds(self.h["unlocked"](path)), "missing, not missing_ok")
        self.assertTrue(self.holds(self.h["unlocked"](path, missing_ok=True)))


if __name__ == "__main__":
    unittest.main()
