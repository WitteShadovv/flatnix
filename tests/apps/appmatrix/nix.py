# SPDX-License-Identifier: GPL-3.0-or-later
"""The `nix` commands of scripts/app-matrix. `Nix` is the one object the
command uses for them, so that the unit tests can replace it."""

import json
import os
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from typing import Any

SYSTEM = "x86_64-linux"
# --strictness -> the flake attribute with the wrappers and plan entries
# (tests/apps/vm.nix); the driver, its script and the image are appMatrix's
MATRICES = {"flathub": "appMatrix", "narrowed": "appMatrixNarrowed"}


class NixError(Exception):
    pass


def run(argv: list[str], timeout: float | None = None) -> tuple[int, str, str, float]:
    """(status, stdout, stderr, seconds); status 124 on timeout."""
    t = time.monotonic()
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout)
        return r.returncode, r.stdout, r.stderr, time.monotonic() - t
    except subprocess.TimeoutExpired as e:
        out = e.stdout.decode(errors="replace") if isinstance(e.stdout, bytes) else (e.stdout or "")
        err = e.stderr.decode(errors="replace") if isinstance(e.stderr, bytes) else (e.stderr or "")
        return 124, out, err, time.monotonic() - t


def nix(*args: str) -> list[str]:
    return ["nix", "--extra-experimental-features", "nix-command flakes", *args]


def nix_list(xs: list[str]) -> str:
    return "[ " + " ".join(json.dumps(x) for x in xs) + " ]"


def matrix_attr(flake: str, name: str, matrix: str = MATRICES["flathub"]) -> str:
    return f"{flake}#legacyPackages.{SYSTEM}.{matrix}.{name}"


def flake_url(flake: str) -> str:
    """A local checkout as a flake URL for builtins.getFlake."""
    return (
        flake
        if "://" in flake or ":" in flake.split("/", 1)[0]
        else (f"git+file://{os.path.abspath(flake)}")
    )


class Nix:
    # the attribute that plans and wrappers come from (MATRICES)
    matrix = MATRICES["flathub"]

    def eval_json(self, installable: str, apply: str | None = None, timeout: float = 1800) -> Any:
        argv = nix("eval", "--json", installable)
        if apply:
            argv += ["--apply", apply]
        st, out, err, _ = run(argv, timeout)
        if st != 0:
            raise NixError(err.strip()[-3000:] or f"nix eval exited {st}")
        return json.loads(out)

    def eval_info(self, flake: str) -> dict[str, Any]:
        return self.eval_json(matrix_attr(flake, "info", self.matrix))

    def eval_plan(
        self, flake: str, ids: list[str], parallel: int = 4
    ) -> tuple[dict[str, Any], dict[str, Any]]:
        """(info, appMatrix.plan entries) for these app IDs, in one
        evaluation. If it fails as a whole (an error tryEval cannot catch),
        each app is evaluated alone and the ones that fail get an `error`."""
        keys = f"builtins.listToAttrs (map (n: {{ name = n; value = null; }}) {nix_list(ids)})"
        pick = f"m: {{ info = m.info; plan = builtins.intersectAttrs ({keys}) m.plan; }}"
        try:
            res = self.eval_json(f"{flake}#legacyPackages.{SYSTEM}.{self.matrix}", pick)
            return res["info"], res["plan"]
        except NixError:
            info = self.eval_info(flake)
            if len(ids) <= 1:
                return info, {i: {"error": "evaluation failed"} for i in ids}

        def one(i: str) -> tuple[str, Any]:
            try:
                return i, self.eval_json(matrix_attr(flake, f'plan."{i}"', self.matrix))
            except NixError as e:
                return i, {"error": "evaluation failed: " + str(e).splitlines()[-1][:300]}

        with ThreadPoolExecutor(parallel) as ex:
            plan = dict(ex.map(one, ids))
        return info, plan

    def attrs_exist(self, names: list[str], flake: str) -> dict[str, bool]:
        """Which of these attributes (`foo`, `kdePackages.foo`) are packages in
        the flake's nixpkgs."""
        if not names:
            return {}
        expr = (
            f'let ps = (builtins.getFlake "{flake_url(flake)}").inputs.nixpkgs'
            f".legacyPackages.{SYSTEM}; in "
            "builtins.listToAttrs (map (n: { name = n; value = (builtins.tryEval "
            '(ps.lib.isDerivation (ps.lib.attrByPath (ps.lib.splitString "." n) null ps)))'
            ".value; }) "
            f"{nix_list(sorted(set(names)))})"
        )
        st, out, err, _ = run(nix("eval", "--json", "--impure", "--expr", expr), 1800)
        if st != 0:
            raise NixError(err[-2000:])
        return json.loads(out)

    def log(self, drv: str) -> str:
        """The build log of a derivation built here (empty if there is none)."""
        st, out, _, _ = run(nix("log", drv), 120)
        return out if st == 0 else ""

    def dry_run(self, drv: str, timeout: float = 600) -> str:
        """What building drv^out would build and fetch (Nix prints it on
        stderr; --json lists only the target)."""
        st, out, err, _ = run(nix("build", "--dry-run", "--no-link", f"{drv}^out"), timeout)
        if st != 0:
            raise NixError(err.strip()[-2000:])
        return err + out

    def derivation_show(self, drvs: list[str]) -> dict[str, Any]:
        out: dict[str, Any] = {}
        for i in range(0, len(drvs), 200):
            st, o, err, _ = run(nix("derivation", "show", *drvs[i : i + 200]), 600)
            if st != 0:
                raise NixError(err.strip()[-2000:])
            d = json.loads(o)
            out.update(d.get("derivations", d))
        return {"derivations": out}

    def build_report(
        self, flake: str, ids: list[str], out_link: str, timeout: float | None
    ) -> tuple[int, list[str], str, float]:
        """The report of the image's configuration with only these apps
        (`reportFor`, tests/apps/vm.nix): (status, out paths, the log's
        tail, seconds)."""
        expr = (
            f'(builtins.getFlake "{flake_url(flake)}").legacyPackages.{SYSTEM}'
            f".{self.matrix}.reportFor {nix_list(ids)}"
        )
        os.makedirs(os.path.dirname(out_link), exist_ok=True)
        argv = nix("build", "--print-out-paths", "--impure", "--out-link", out_link, "--expr", expr)
        st, out, err, secs = run(argv, timeout)
        return st, out.split(), err.strip()[-4000:], secs

    def build(
        self,
        installables: list[str],
        out_link: str | None,
        timeout: float | None,
        max_jobs: int | None = None,
        fallback: bool = False,
    ) -> tuple[int, list[str], str, float]:
        """(status, out paths, the log's tail, seconds); status 124: timeout."""
        argv = nix(
            "build",
            "--print-out-paths",
            "--option",
            "fallback",
            "true" if fallback else "false",
        )
        if out_link:
            os.makedirs(os.path.dirname(out_link), exist_ok=True)
            argv += ["--out-link", out_link]
        else:
            argv += ["--no-link"]
        if max_jobs:
            argv += ["--max-jobs", str(max_jobs)]
        st, out, err, secs = run(argv + installables, timeout)
        return st, out.split(), err.strip()[-4000:], secs
