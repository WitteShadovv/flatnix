# SPDX-License-Identifier: GPL-3.0-or-later
"""Which nixpkgs scripts/ci-build takes, with a stand-in for nix.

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


class CiBuildTest(unittest.TestCase):
    def build(self, branch, pins):
        with tempfile.TemporaryDirectory() as d:
            nix = Path(d, "nix")
            nix.write_text(NIX)
            nix.chmod(0o755)
            env = {k: v for k, v in os.environ.items() if k not in ("CI", "PINS")}
            env |= {"PATH": f"{d}:{env['PATH']}", "NIXPKGS_BRANCH": branch, "PINS": pins}
            cmd = ["bash", ROOT / "scripts/ci-build", "attrs", "packages.probe"]
            return subprocess.run(cmd, env=env, capture_output=True, text=True)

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


if __name__ == "__main__":
    unittest.main()
