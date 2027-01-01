# SPDX-License-Identifier: GPL-3.0-or-later
"""scripts/check-changed: a data file that another language reads starts that
language's checks too, so that a push notices what only CI would."""

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = "scripts/check-changed"


def readers(pattern, suffix, *folders):
    """The files outside `launcher/` that a literal path in the sources names."""
    found = set()
    for folder in folders:
        for source in (ROOT / folder).rglob(f"*{suffix}"):
            if "target" in source.parts:
                continue
            for name in re.findall(pattern, source.read_text()):
                path = (source.parent / name).resolve().relative_to(ROOT).as_posix()
                found.add(path)
    return sorted(found)


class CheckChanged(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name)
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("GIT_", "PRE_COMMIT"))}
        self.env.pop("FLATNIX_FULL_CHECK", None)
        self.env |= {"GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null"}
        self.env |= {"FLATNIX_CHECK_BASE": "HEAD", "FLATNIX_CHECK_DRY_RUN": "1"}
        (self.repo / "scripts").mkdir()
        (self.repo / SCRIPT).write_bytes((ROOT / SCRIPT).read_bytes())
        self.git("init", "-q")
        self.git("add", SCRIPT)
        self.git("-c", "user.name=t", "-c", "user.email=t@localhost", "commit", "-qm", "base")

    def git(self, *args):
        subprocess.run(["git", "-C", self.repo, *args], env=self.env, check=True)

    def recipes(self, name):
        """What a change of the file `name` alone runs; None means everything."""
        path = self.repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("{}\n")
        cmd = ["bash", self.repo / SCRIPT]
        r = subprocess.run(cmd, env=self.env, capture_output=True, text=True)
        path.unlink()
        self.assertEqual(r.returncode, 0, r.stderr)
        last = r.stdout.splitlines()[-1]
        if last.endswith("running everything (just check)"):
            return None
        self.assertIn("1 changed files: just ", last)
        return last.split("just ", 1)[1].split()

    def assert_runs(self, recipe, names):
        for name in names:
            with self.subTest(file=name):
                got = self.recipes(name)
                self.assertTrue(got is None or recipe in got, f"{name} runs only {got}")

    def test_files_that_the_launcher_embeds(self):
        names = readers(
            r'include_(?:str|bytes)!\(\s*"([^"]+)"', ".rs", "launcher/src", "launcher/tests"
        )
        self.assertIn("lib/data/shared-lists.json", names)
        self.assert_runs("unit-launcher", names)

    def test_files_that_nix_reads(self):
        names = readers(r"importJSON (\.\.?/[\w./-]+\.json)", ".nix", "lib", "modules")
        self.assertIn("lib/data/shared-lists.json", names)
        # the weekly database update changes these, and CI evaluates it
        names = [n for n in names if not n.startswith("db/")]
        self.assert_runs("flake-eval-all", names)

    def test_a_python_file_of_the_builder(self):
        self.assertEqual(self.recipes("lib/mkprofile/x.py"), ["py-lint", "hygiene", "unit-lib"])


if __name__ == "__main__":
    unittest.main()
