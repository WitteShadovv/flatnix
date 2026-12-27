# SPDX-License-Identifier: GPL-3.0-or-later
"""scripts/ci-build and scripts/ci-vm-group with a stand-in for nix: which
nixpkgs they take, and which VM test runs twice.

The daily CI run once built the lock file's nixpkgs and could not notice that
a new nixpkgs breaks flatnix. It passes today's commits in PINS now."""

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
NIX = """#!/bin/sh
case "$*" in *currentSystem*) echo x86_64-linux ;; *) echo "nix $*" ;; esac
"""
N, H = "a" * 40, "b" * 40
PIN = {"nixpkgs": N, "home_manager": H}


def run(nix_script, args, **env):
    with tempfile.TemporaryDirectory() as d:
        nix = Path(d, "nix")
        nix.write_text(nix_script)
        nix.chmod(0o755)
        drop = ("CI", "PINS", "GITHUB_ACTIONS", "GITHUB_STEP_SUMMARY")
        env = {k: v for k, v in os.environ.items() if k not in drop} | env
        env |= {"PATH": f"{d}:{env['PATH']}", "STATE": d, "TMPDIR": d}
        cmd = ["bash", ROOT / args[0], *args[1:]]
        return subprocess.run(cmd, env=env, capture_output=True, text=True)


class CiBuildTest(unittest.TestCase):
    def build(self, branch, pins):
        args = ("scripts/ci-build", "attrs", "packages.probe")
        return run(NIX, args, NIXPKGS_BRANCH=branch, PINS=pins)

    def test_the_lock_file_without_a_pin(self):
        for pins in ("", json.dumps({"26.11": PIN})):
            r = self.build("unstable", pins)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertNotIn("--override-input", r.stdout)

    def test_the_pinned_commits(self):
        for branch in ("unstable", "26.11"):
            r = self.build(branch, json.dumps({branch: PIN}))
            self.assertIn(f"nixpkgs github:NixOS/nixpkgs/{N} ", r.stdout)
            self.assertIn(f"home-manager github:nix-community/home-manager/{H} ", r.stdout)

    def test_a_branch_without_a_pin(self):
        r = self.build("26.11", "")
        self.assertIn("nixpkgs github:NixOS/nixpkgs/nixos-26.11 ", r.stdout)

    def test_a_bad_pin_builds_nothing(self):
        for pins in ("garbage", json.dumps({"unstable": {"nixpkgs": "x"}})):
            r = self.build("unstable", pins)
            self.assertNotEqual(r.returncode, 0)
            self.assertNotIn("nix build", r.stdout)


class CiVmGroupTest(unittest.TestCase):
    """A VM test fails with `message` until it has run `failures` times."""

    def group(self, message, failures):
        nix = f"""#!/bin/sh
case "$*" in *currentSystem*) echo x86_64-linux; exit ;; esac
echo run >>"$STATE/runs"
[ "$(wc -l <"$STATE/runs")" -gt {failures} ] && exit 0
echo "{message}"; exit 1
"""
        r = run(nix, ("scripts/ci-vm-group", "vm-basic"), GITHUB_ACTIONS="true")
        return r.returncode, r.stdout

    def test_a_stuck_driver_gets_a_second_run(self):
        stuck = "[1800.00s] timeout reached; test terminating..."
        code, out = self.group(stuck, 1)
        self.assertEqual(code, 0, out)
        self.assertIn("::warning title=VM test stuck::vm-basic", out)
        self.assertIn(stuck, out)
        code, out = self.group(stuck, 2)
        self.assertEqual(code, 1, out)

    def test_any_other_failure_counts_at_once(self):
        code, out = self.group("AssertionError: the app reads the key", 1)
        self.assertEqual(code, 1, out)
        self.assertNotIn("::warning", out)


if __name__ == "__main__":
    unittest.main()
