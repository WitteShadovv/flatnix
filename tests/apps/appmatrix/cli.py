# SPDX-License-Identifier: GPL-3.0-or-later
"""scripts/app-matrix: update | plan | run | report | confinement
(docs/app-matrix.md 3.2).

update   refresh tests/apps/popular.json from Flathub and propose rows for
         new apps in tests/apps/apps.json (reviewed in a pull request)
plan     evaluate the apps, apply the build gate, pack the shards -> plan.json
         (--check: only the rules of apps.json a schema cannot express)
run      one shard of a plan (or the apps named) in a VM: realise and wrap
         on the host, then the test driver of vm-app-matrix
report   merge the results, compare them with a baseline run and the
         expected verdicts, write results.json, diff.json,
         expected-diff.json, matrix.md and matrix.html
confinement  build the apps' wrappers and a report with only them, under
         both strictness settings, and count what their profiles grant
         (docs/confinement.md); no app is started
tested-apps  render docs/tested-apps.md from expected.json, popular.json
         and apps.json (--check: fail if the page differs); no Nix
"""

import argparse
import contextlib
import datetime
import fcntl
import glob
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections import Counter
from collections.abc import Callable, Iterator
from concurrent.futures import ThreadPoolExecutor
from typing import Any

from . import confinement as C
from . import expected as X
from . import flathub, gate, mapping, prepare, profilecheck, report, shards, testedapps
from . import nix as N
from . import result as R
from .common import (
    ALLOW_BUILD,
    APPS_DIR,
    DEFAULT_ESTIMATE_S,
    REPO,
    SCHEMA_VERSION,
    load_json,
    write_json,
)

ALIASES = REPO / "lib" / "data" / "aliases.json"
GIB = 1 << 30
# the report's Markdown matrix (written here, never documentation read)
MATRIX_MD = "matrix.md"
# `confinement`'s Markdown in --out (written here; --doc names the file it
# also replaces a part of)
CONFINEMENT_MD = "confinement.md"
# the VM's memory (tests/apps/vm.nix)
VM_MEMORY_GIB = 4
# the guest's disk (virtualisation.diskSize of tests/apps/vm.nix)
VM_DISK_GIB = 8
# B1: realising an app's closure; B2: building its wrapper
REALISE_TIMEOUT_S = 600
WRAP_TIMEOUT_S = 300
# what a failed substitution says (an ERROR, retried; not the app's fault)
NETWORK_ERRORS = (
    "unable to download",
    "Could not resolve",
    "Timeout was reached",
    "timed out",
    "HTTP error",
    "Connection reset",
    "cannot connect",
)


def now() -> str:
    return datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ")


def log(msg: str) -> None:
    print(f"app-matrix: {msg}", file=sys.stderr, flush=True)


def gh_escape(text: str) -> str:
    """A workflow command's message: a reason from a result (a stderr
    sample) must not end the annotation or start a command of its own."""
    return text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")


def gh_property(text: str) -> str:
    """A workflow command's property (the title): also no `:` or `,`."""
    return gh_escape(text).replace(":", "%3A").replace(",", "%2C")


def gh_error(title: str, msg: str) -> None:
    if os.environ.get("GITHUB_ACTIONS"):
        print(f"::error title={gh_property(title)}::{gh_escape(msg)}", flush=True)


def gh_notice(title: str, msg: str) -> None:
    if os.environ.get("GITHUB_ACTIONS"):
        print(f"::notice title={gh_property(title)}::{gh_escape(msg)}", flush=True)


def names_of(text: str | None) -> list[str]:
    return [x for x in (text or "").replace(",", " ").split() if x]


# ------------------------------------------------------------------ update


def cmd_update(a: argparse.Namespace, nx: Any, fetch: Callable[[str], Any] | None) -> int:
    hits, total = flathub.fetch_popular(a.count, fetch or flathub.http_json)
    pop = flathub.snapshot(hits, total, now())
    apps = (
        load_json(a.apps_table)
        if os.path.exists(a.apps_table)
        else {"schemaVersion": SCHEMA_VERSION, "apps": {}}
    )
    by_flathub = mapping.reverse_aliases(load_json(ALIASES))
    new_ids = [x["appId"] for x in pop["apps"] if x["appId"] not in (apps.get("apps") or {})]
    cands = [n for i in new_ids for n in by_flathub.get(i, []) + mapping.guess_names(i)]
    known = nx.attrs_exist(cands, a.flake) if cands else {}
    doc, changes = mapping.merge_rows(pop, apps, by_flathub, lambda n: bool(known.get(n)))
    write_json(a.popular, pop)
    write_json(a.apps_table, doc)
    for c in changes:
        print(c)
    log(f"{a.popular}: {pop['count']} apps of {total}, fetched {pop['fetchedAt']}")
    log("review the new rows of apps.json (mapping, unfree, skip) before committing")
    return 0


# -------------------------------------------------------------------- plan


def quarter(text: str) -> int:
    """--quarter: `week` is this week's, `none` (0) only the weekly apps."""
    if text == "week":
        return flathub.quarter_of_week(time.time())
    return 0 if text == "none" else int(text)


def select(
    popular: dict[str, Any], apps: dict[str, Any], names: list[str] | None, quarter: int = 0
) -> list[dict[str, Any]]:
    """popular.json entries joined with their apps.json rows, by rank: those
    named (Flathub ID or attribute) if `names`, else the weekly ones and
    this quarter of the others (0: none)."""
    rows = apps.get("apps") or {}
    out = [{**p, **rows.get(p["appId"], {})} for p in popular["apps"]]
    if names:
        want = set(names)
        out = [e for e in out if e["appId"] in want or e.get("attr") in want]
        missing = want - {e["appId"] for e in out} - {e.get("attr") for e in out}
        if missing:
            raise SystemExit(
                f"app-matrix: not in tests/apps/popular.json and apps.json: "
                f"{', '.join(sorted(missing))}"
            )
        return out
    return [
        e for e in out if e["rank"] <= flathub.WEEKLY or flathub.quarter_of(e["appId"]) == quarter
    ]


def baseline_doc(path: str | None) -> dict[str, Any] | None:
    """results.json of an earlier run, or of every run in a directory: the
    latest result of each app, because a run tests one quarter of the apps
    below the weekly ones."""
    if not path:
        return None
    files = glob.glob(f"{path}/**/results.json", recursive=True) if os.path.isdir(path) else [path]
    docs = [load_json(f) for f in files if os.path.exists(f)]
    if not docs:
        log(f"no baseline at {path}")
        return None
    docs.sort(key=lambda d: d["run"].get("finished") or "")
    return report.merge([r for d in docs for r in d["apps"]], docs[-1]["run"])


def _plan_skip(
    e: dict[str, Any], p: dict[str, Any], info: dict[str, Any], b: dict[str, Any] | None
) -> tuple[str, str] | None:
    """The planner's own skips (docs/app-matrix.md 5.2), before the gate."""
    if p.get("error"):
        return "attr-error", p["error"]
    if p.get("wrapped") is False:
        why = p.get("excludedBecause") or "the wrap function returns the package unchanged"
        return (
            "not-sandboxed",
            f"flatnix does not sandbox it by default (lib/data/excludes.json): {why}",
        )
    if p.get("broken"):
        return "broken", "meta.broken in nixpkgs"
    if p.get("available") is False:
        return "not-on-platform", f"not available on {info.get('system')}"
    if not p.get("free") and not e.get("unfree"):
        return (
            "unfree-policy",
            "unfree in nixpkgs, and apps.json does not allow it (`unfree: true`)",
        )
    if (
        b
        and b.get("category") == "build-budget-exceeded"
        and b.get("budgetDrv") == p.get("drvPath")
    ):
        return (
            "build-budget-exceeded",
            "the same derivation took longer than the build budget in the baseline run",
        )
    return None


def make_plan(
    *,
    popular: dict[str, Any],
    apps: dict[str, Any],
    names: list[str] | None,
    n_shards: int,
    allow: str,
    baseline: dict[str, Any] | None,
    nx: Any,
    flake: str,
    parallel: int = 8,
    quarter: int = 0,
) -> dict[str, Any]:
    """plan.json (plan.schema.json): per app test or skip, and the shards."""
    entries = select(popular, apps, names, quarter)
    base = {r["appId"]: r for r in (baseline or {}).get("apps") or []}
    testable = [e["appId"] for e in entries if e.get("attr") and not e.get("skip")]
    log(f"evaluating {len(testable)} apps")
    if testable:
        info, evaluated = nx.eval_plan(flake, testable)
    else:
        info, evaluated = nx.eval_info(flake), {}
    planned: list[dict[str, Any]] = []
    for e in entries:
        app: dict[str, Any] = {
            "appId": e["appId"],
            "name": e.get("name"),
            "rank": e.get("rank"),
            "installsLastMonth": e.get("installsLastMonth"),
            "attr": e.get("attr"),
            "mapping": e.get("mapping"),
            "runtime": flathub.runtime_family(e.get("runtime")),
        }
        if e.get("skip"):
            planned.append({**app, "action": "skip", "skip": e["skip"], "reason": e.get("why", "")})
            continue
        app["hints"] = e.get("hints") or {}
        p = evaluated.get(e["appId"]) or {"error": "not evaluated"}
        if not isinstance(p, dict):
            p = {"error": f"unexpected evaluation result: {str(p)[:200]}"}
        for k in ("pname", "version", "mainProgram", "drvPath", "wrapperDrv", "outputs"):
            if p.get(k) is not None:
                app[k] = p[k]
        if p.get("appOutPath"):
            app["outPath"] = p["appOutPath"]
        skip = _plan_skip(e, p, info, base.get(e["appId"]))
        if skip:
            planned.append({**app, "action": "skip", "skip": skip[0], "reason": skip[1]})
            continue
        t = ((base.get(e["appId"]) or {}).get("times") or {}).get("totalS")
        planned.append({**app, "action": "test", "estimateS": round(t or DEFAULT_ESTIMATE_S, 1)})

    # the build gate: a dry run per app, then the facts of what it would build
    tests = [a for a in planned if a["action"] == "test"]

    def dry(a: dict[str, Any]) -> tuple[str, Any]:
        try:
            return a["appId"], gate.parse_dry_run(nx.dry_run(a["wrapperDrv"]))
        except N.NixError as err:
            return a["appId"], err

    log(f"build gate ({allow}) for {len(tests)} apps")
    with ThreadPoolExecutor(parallel) as ex:
        dries = dict(ex.map(dry, tests))
    to_show = sorted({d for x in dries.values() if isinstance(x, dict) for d in x["build"]})
    facts = gate.drv_facts(nx.derivation_show(to_show)) if to_show else {}
    own = info.get("ownNames") or []
    for a in tests:
        d = dries[a["appId"]]
        if isinstance(d, Exception):
            reason = f"dry run failed: {str(d)[-300:]}"
            a.update(action="skip", skip="attr-error", reason=reason)
            continue
        ok, why, left = gate.judge(
            d["build"], facts, a.get("pname") or "", allow, own, a["wrapperDrv"]
        )
        a.update(downloadBytes=d["downloadBytes"], unpackedBytes=d["unpackedBytes"], toBuild=left)
        if not ok:
            a.update(action="skip", skip="not-in-binary-cache", reason=why or "")
    tests = [a for a in planned if a["action"] == "test"]
    packed = [s for s in shards.pack(tests, n_shards) if s]
    by_id = {a["appId"]: a for a in tests}
    plan_shards = [
        {
            "index": i + 1,
            "estimateS": round(sum(by_id[x].get("estimateS") or 0 for x in s), 1),
            "unpackedBytes": sum(by_id[x].get("unpackedBytes") or 0 for x in s),
            "apps": s,
        }
        for i, s in enumerate(packed)
    ]
    doc = {
        "schemaVersion": SCHEMA_VERSION,
        "created": now(),
        "system": info.get("system") or N.SYSTEM,
        "flatnix": info.get("flatnix") or "unknown",
        "nixpkgs": info.get("nixpkgs") or "unknown",
        "flathubDb": info.get("flathubDb"),
        "allowBuild": allow,
        "popular": {
            k: popular.get(k) for k in ("source", "sortedBy", "fetchedAt", "count", "totalHits")
        },
        "apps": [{k: v for k, v in a.items() if v is not None} for a in planned],
        "shards": plan_shards,
    }
    # --strictness narrowed (appMatrixNarrowed): only then, so that a
    # default plan is as before
    if info.get("strictness"):
        doc["strictness"] = info["strictness"]
    if quarter and not names:
        doc["quarter"] = quarter
    return doc


def cmd_plan(a: argparse.Namespace, nx: Any) -> int:
    popular, apps = load_json(a.popular), load_json(a.apps_table)
    if a.check:
        errors = mapping.lint_rows(popular, apps)
        if os.path.exists(a.expected_table):
            errors += X.lint(load_json(a.expected_table), popular)
        for err in errors:
            print(err, file=sys.stderr)
        return 1 if errors else 0
    plan = make_plan(
        popular=popular,
        apps=apps,
        names=names_of(a.apps) or None,
        n_shards=a.shards,
        allow=a.allow_build,
        baseline=baseline_doc(a.baseline),
        nx=nx,
        flake=a.flake,
        quarter=a.quarter,
    )
    write_json(a.out, plan)
    counts: dict[str, int] = {}
    for x in plan["apps"]:
        k = x["action"] if x["action"] == "test" else f"skip:{x['skip']}"
        counts[k] = counts.get(k, 0) + 1
    log(f"{a.out}: {counts}, {len(plan['shards'])} shard(s)")
    if a.github_output:
        with open(a.github_output, "a", encoding="utf-8") as f:
            f.write(f"shards={json.dumps([s['index'] for s in plan['shards']])}\n")
    return 0


# --------------------------------------------------------------------- run


def mem_available_gib() -> float:
    with open("/proc/meminfo") as f:
        for line in f:
            if line.startswith("MemAvailable:"):
                return int(line.split()[1]) / (1 << 20)
    return 0.0


def wait_for_memory(gib: float, deadline: float) -> None:
    while mem_available_gib() < gib and time.time() < deadline:
        log(f"waiting for {gib:.1f} GiB of available memory ({mem_available_gib():.1f} GiB now)")
        time.sleep(15)


def disk_free_gib(path: str = "/nix/store") -> float:
    st = os.statvfs(path)
    return st.f_bavail * st.f_frsize / GIB


def realise(
    app: dict[str, Any],
    roots: str,
    nx: Any,
    db_path: str,
    max_jobs: int | None,
    _allow: str,
    run: profilecheck.Run | None = None,
) -> dict[str, Any]:
    """B1 and B2 on the host, then P1-P4 (docs/app-matrix.md 6). Returns the
    driver's entry for the app, or its final result (FAIL, SKIP, ERROR)
    under "final"."""
    res = R.new(app)
    t0 = time.monotonic()
    # B1: the app's closure (substituted; a repack the gate allowed is built)
    outs = ",".join(app.get("outputs") or ["out"])
    st, _, err, secs = nx.build(
        [f"{app['drvPath']}^{outs}"], f"{roots}/{app['appId']}/app", REALISE_TIMEOUT_S, max_jobs
    )
    res["times"]["realiseS"] = round(secs, 1)
    if st == 124:
        if app.get("toBuild"):
            res["budgetDrv"] = app["drvPath"]
            why = f"building {', '.join(app['toBuild'])} took over {REALISE_TIMEOUT_S} s"
            return {"final": R.skip(res, "build-budget-exceeded", why)}
        return {"final": R.error(res, f"realise: no result after {REALISE_TIMEOUT_S} s")}
    if st != 0:
        if any(s in err for s in NETWORK_ERRORS):
            return {"final": R.error(res, f"realise: {err[-400:]}")}
        # the package as nixpkgs has it: nothing of flatnix is in it yet
        res["cause"] = "environment"
        R.fail(res, "build", f"realise: {err[-400:]}")
        return {"final": R.finalize(res)}
    # B2: the wrapper (always built here: allowSubstitutes = false)
    st, paths, err, secs = nx.build(
        [f"{app['wrapperDrv']}^out"], f"{roots}/{app['appId']}/wrapper", WRAP_TIMEOUT_S, max_jobs
    )
    res["times"]["wrapS"] = round(secs, 1)
    if st != 0 or not paths:
        res["cause"] = "flatnix"
    if st == 124:
        R.fail(res, "build", f"wrapper: no result after {WRAP_TIMEOUT_S} s")
        return {"final": R.finalize(res)}
    if st != 0 or not paths:
        R.fail(res, "build", f"wrapper: {err[-400:]}")
        return {"final": R.finalize(res)}
    if os.path.islink(paths[0]) and not os.path.exists(
        os.path.join(paths[0], "nix-support", "flatnix-manifest.json")
    ):
        # flatnix-mkprofile passed it through: its log says why
        m = re.search(
            r"^flatnix-mkprofile: \S+: passthrough \((.*)\)$", nx.log(app["wrapperDrv"]), re.M
        )
        why = m.group(1) if m else "see the wrapper's build log"
        return {
            "final": R.skip(
                res, "not-sandboxed", f"the wrapper build passed it through unsandboxed: {why}"
            )
        }
    kw = {"run": run} if run else {}
    job = prepare.job_app(app, paths[0], db_path, res, **kw)
    res["times"]["hostS"] = round(time.monotonic() - t0, 1)
    if job is None:
        return {"final": R.finalize(res)}
    job["wrapper"] = paths[0]
    if app.get("hints", {}).get("memoryMiB"):
        job["memoryMiB"] = app["hints"]["memoryMiB"]
    return job


def driver_paths(paths: list[str]) -> tuple[str, str, str]:
    """(driver, script, Flathub database file) from the driver build's paths."""
    driver = next(p for p in paths if "-nixos-test-driver" in p)
    script = next(p for p in paths if p.endswith(".py"))
    db = next(p for p in paths if "-flatnix-flathub-db-" in p)
    return driver, script, os.path.join(db, "share", "flatnix", "flathub-permissions.json")


def driver_argv(driver: str, script: str, out: str, timeout_s: int) -> list[str]:
    """The driver's command line for the matrix's script. nixpkgs' driver
    reads its global timeout (the test's 30 minutes) only from the JSON
    configuration its wrapper passes with --config; a copy with the
    shard's timeout is passed after it, and the last --config wins."""
    exe = os.path.join(driver, "bin", "nixos-test-driver")
    argv = [exe, "--test-script", script, "-o", out]
    try:
        with open(exe, encoding="utf-8") as f:
            m = re.search(r"--config (/\S+\.json)", f.read())
        conf = load_json(m.group(1)) if m else None
    except (OSError, ValueError):
        conf = None
    if isinstance(conf, dict):
        conf["global_timeout"] = int(timeout_s)
        path = os.path.join(out, "driver-config.json")
        write_json(path, conf)
        argv += ["--config", path]
    return argv


@contextlib.contextmanager
def vm_state_dir(parent: str) -> Iterator[str]:
    """A new directory under `parent` for the driver's state (the guest's
    disk image, the shared directory), removed afterwards."""
    os.makedirs(parent, exist_ok=True)
    path = tempfile.mkdtemp(prefix="app-matrix-vm-", dir=parent)
    try:
        yield path
    finally:
        shutil.rmtree(path, ignore_errors=True)


def driver_env(env: dict[str, str], job_path: str, state_dir: str) -> dict[str, str]:
    """The driver's environment. nixpkgs' test driver keeps its state under
    XDG_RUNTIME_DIR (else TMPDIR): on a desktop a tmpfs of a few GiB, which
    the guest's disk (up to 8 GiB, tests/apps/vm.nix) outgrows, and the
    guest then sees I/O errors instead of a full disk."""
    return {**env, "APP_MATRIX_JOB": job_path, "XDG_RUNTIME_DIR": state_dir}


def finish(path: str, res: dict[str, Any], env: dict[str, Any]) -> dict[str, Any]:
    t = res["times"]
    t["totalS"] = round(sum(t.get(k) or 0 for k in ("realiseS", "wrapS", "guestS")), 1)
    res["env"] = env
    write_json(path, res)
    return res


def cmd_run(a: argparse.Namespace, nx: Any) -> int:
    out = os.path.abspath(a.out)
    os.makedirs(out, exist_ok=True)
    started = time.time()
    deadline = started + a.budget_min * 60
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        log("no usable /dev/kvm: apps run only inside a VM, and there is no fallback to the host")
        return 2
    if a.plan:
        plan = load_json(a.plan)
    else:
        plan = make_plan(
            popular=load_json(a.popular),
            apps=load_json(a.apps_table),
            names=names_of(a.apps) or None,
            n_shards=1,
            allow=a.allow_build,
            baseline=baseline_doc(a.baseline),
            nx=nx,
            flake=a.flake,
        )
    write_json(os.path.join(out, "plan.json"), plan)
    # a plan made with --strictness narrowed: its wrappers, also when the
    # shard is evaluated again here
    strictness = (plan.get("strictness") or "flathub") if a.plan else a.strictness
    if a.strictness not in ("flathub", strictness):
        log(f"--strictness {a.strictness}: the plan was made with {strictness}")
        return 2
    nx.matrix = N.MATRICES[strictness]
    shard = next((s for s in plan["shards"] if s["index"] == a.shard), {"apps": []})
    by_id = {x["appId"]: x for x in plan["apps"]}
    apps = [dict(by_id[i]) for i in shard["apps"]]
    for x in plan["apps"]:
        if x["action"] == "skip" and not a.plan:
            log(f"{x['appId']}: skip {x['skip']}: {x['reason']}")
    if not apps:
        log("nothing to test in this shard")
        return 0
    roots = os.path.join(out, ".roots")
    # the .drv files of a plan made on another machine are not in this store
    if any(not os.path.exists(x.get("wrapperDrv") or "/") for x in apps):
        log("evaluating the shard's apps again (the plan was made elsewhere)")
        _, ev = nx.eval_plan(a.flake, [x["appId"] for x in apps])
        for x in apps:
            for k in ("drvPath", "wrapperDrv"):
                if (ev.get(x["appId"]) or {}).get(k):
                    x[k] = ev[x["appId"]][k]
    env = {
        "flatnix": plan.get("flatnix"),
        "nixpkgs": plan.get("nixpkgs"),
        "flathubDb": plan.get("flathubDb"),
        "allowBuild": plan.get("allowBuild"),
        "hostKernel": platform.release(),
        "runner": os.environ.get("ImageOS") or "local",
        "shard": a.shard,
    }
    if strictness != "flathub":
        env["strictness"] = strictness
    st, paths, err, _ = nx.build(
        [N.matrix_attr(a.flake, k) for k in ("driver", "script", "flathubDb")],
        os.path.join(roots, "driver"),
        3600,
        a.max_jobs,
        fallback=True,
    )
    if st != 0:
        log(f"the test driver did not build:\n{err}")
        for x in apps:
            path = os.path.join(out, x["appId"], "result.json")
            finish(path, R.error(R.new(x), "the test driver did not build"), env)
        return 1
    driver, script, db_path = driver_paths(paths)

    # host side: realise, wrap, P1-P4 (a few apps at a time)
    def prep(x: dict[str, Any]) -> dict[str, Any]:
        if time.time() > deadline:
            why = f"{R.BUDGET_ERROR}: not started before the shard's deadline"
            return {"final": R.error(R.new(x), why)}
        if a.gc_below_gib and disk_free_gib() < a.gc_below_gib:
            log(f"less than {a.gc_below_gib} GiB free: collecting garbage")
            N.run(N.nix("store", "gc"), 1800)
        try:
            return realise(x, roots, nx, db_path, a.max_jobs, plan.get("allowBuild", "repack"))
        except Exception as e:
            return {"final": R.error(R.new(x), f"host: {e.__class__.__name__}: {e}"[:500])}

    jobs = []
    with ThreadPoolExecutor(max(1, a.parallel)) as ex:
        for x, j in zip(apps, ex.map(prep, apps), strict=True):
            if "final" in j:
                r = finish(os.path.join(out, x["appId"], "result.json"), j["final"], env)
                log(f"{x['appId']}: {r['status']} {r.get('category') or ''}")
            else:
                j["result"]["env"] = env
                jobs.append(j)
    if not jobs:
        return 0
    job_path = os.path.join(out, "job.json")
    write_json(job_path, {"apps": jobs, "deadline": deadline, "retry": not a.no_retry})
    lock = open(a.vm_lock, "a") if a.vm_lock else None
    stack = contextlib.ExitStack()
    try:
        if lock:
            log(f"waiting for the VM lock {a.vm_lock}")
            fcntl.flock(lock, fcntl.LOCK_EX)
        wait_for_memory(VM_MEMORY_GIB + a.min_free_gib, deadline)
        state = stack.enter_context(vm_state_dir(a.vm_dir))
        if disk_free_gib(state) < VM_DISK_GIB:
            log(
                f"less than {VM_DISK_GIB} GiB free in {a.vm_dir}, which holds the guest's "
                "disk: a large app may fill it (--vm-dir)"
            )
        log(f"starting the VM for {len(jobs)} app(s); the driver's log is {out}/driver.log")
        # past the deadline no app starts; a retry boot already running ends
        argv = driver_argv(driver, script, out, int(max(600, deadline - time.time() + 1200)))
        denv = driver_env(dict(os.environ), job_path, state)
        if a.keep:
            # the driver's shell: test_script() runs the job, the VM stays up
            subprocess.run([*argv, "--interactive"], env=denv, check=False)
        else:
            with open(os.path.join(out, "driver.log"), "w") as logf:
                try:
                    subprocess.run(
                        argv,
                        stdout=logf,
                        stderr=subprocess.STDOUT,
                        env=denv,
                        timeout=max(600, deadline - time.time() + 1800),
                        check=False,
                    )
                except subprocess.TimeoutExpired:
                    log("the driver ran past the shard's budget and was stopped")
    finally:
        stack.close()
        if lock:
            lock.close()
    for j in jobs:
        p = os.path.join(out, j["appId"], "result.json")
        res = load_json(p) if os.path.exists(p) else None
        if res is None or res.get("status") is None:
            res = R.error(j["result"], "the driver ended before this app (driver.log)")
        res["times"] = {**j["result"]["times"], **(res.get("times") or {})}
        r = finish(p, res, env)
        log(f"{j['appId']}: {r['status']} {r.get('category') or ''}")
    return 0


# ------------------------------------------------------------------ report


def collect(dirs: list[str]) -> list[tuple[str, dict[str, Any]]]:
    """(directory, result) of every <appId>/result.json under these
    directories (shard artifacts or run directories)."""
    found = []
    for d in dirs:
        for p in sorted(glob.glob(os.path.join(d, "**", "result.json"), recursive=True)):
            if "/.roots/" in p:
                continue
            try:
                r = load_json(p)
            except ValueError:
                log(f"unreadable {p}")
                continue
            if isinstance(r, dict) and r.get("appId") and r.get("status"):
                found.append((os.path.dirname(p), r))
    return found


def cmd_report(a: argparse.Namespace, fetch: Callable[[str], Any] | None) -> int:
    out = os.path.abspath(a.out)
    os.makedirs(os.path.join(out, "apps"), exist_ok=True)
    plan = load_json(a.plan) if a.plan else {}
    found = collect(a.results)
    seen = {r["appId"] for _, r in found}
    results = []
    roots: dict[str, str] = {}
    for d, r in found:
        dst = os.path.join(out, "apps", r["appId"])
        if os.path.abspath(d) != dst:
            shutil.copytree(d, dst, dirs_exist_ok=True, ignore=shutil.ignore_patterns(".roots"))
        roots[r["appId"]] = f"apps/{r['appId']}"
        results.append(r)
    for x in plan.get("apps", []):
        if x["appId"] in seen:
            continue
        if x["action"] == "skip":
            results.append(R.skip(R.new(x), x["skip"], x.get("reason") or ""))
        else:
            results.append(R.error(R.new(x), "no result: its shard did not finish"))
    env = (results[0].get("env") if results else None) or {}
    popular = plan.get("popular")
    if not popular and os.path.exists(a.popular):
        pop = load_json(a.popular)
        popular = {k: pop.get(k) for k in ("source", "sortedBy", "fetchedAt", "count")}
    run = {
        "flatnix": plan.get("flatnix") or env.get("flatnix"),
        "nixpkgs": plan.get("nixpkgs") or env.get("nixpkgs"),
        "flathubDb": plan.get("flathubDb") or env.get("flathubDb"),
        "allowBuild": plan.get("allowBuild") or env.get("allowBuild"),
        "shards": len(plan.get("shards") or []) or None,
        **(
            {"strictness": plan.get("strictness") or env.get("strictness")}
            if plan.get("strictness") or env.get("strictness")
            else {}
        ),
        "popular": popular or {},
        "quarter": plan.get("quarter"),
        "started": plan.get("created"),
        "finished": now(),
    }
    if a.live:
        try:
            pop = load_json(a.popular)
            hits, _ = flathub.fetch_popular(pop["count"], fetch or flathub.http_json)
            known = {x["appId"] for x in pop["apps"]}
            run["liveTopNew"] = [h["app_id"] for h in hits if h["app_id"] not in known]
        except (OSError, ValueError, KeyError) as e:
            # a cosmetic list: never worth losing the run's results over
            log(f"could not fetch Flathub's live list: {e!r}")
    doc = report.merge(results, run)
    # the apps expected.json marks flaky (the default table without
    # --expected): their failures are listed, not regressions
    table = a.expected or a.expected_table
    want = X.load(table) if table and os.path.exists(table) else {}
    new = X.new_apps(want, doc)
    diff = report.compare(baseline_doc(a.baseline), doc, X.flaky_apps(want), new)
    write_json(os.path.join(out, "results.json"), doc)
    write_json(os.path.join(out, "diff.json"), diff)
    ediff, extra = None, None
    if a.expected:
        ediff = X.compare(X.load(a.expected), doc, a.strict_warn)
        write_json(os.path.join(out, "expected-diff.json"), ediff)
        extra = X.render_md(ediff, a.expected)
    with open(os.path.join(out, MATRIX_MD), "w", encoding="utf-8") as f:
        f.write(report.render_md(doc, diff, extra=extra))
    with open(os.path.join(out, "matrix.html"), "w", encoding="utf-8") as f:
        f.write(report.render_html(doc, diff, out, roots))
    summary = a.summary or os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as f:
            f.write(report.render_md(doc, diff, limit=900_000, extra=extra))
    for r in diff["regressions"]:
        gh_error(
            "app matrix regression", f"{r['appId']}: {r['before']} -> {r['after']}: {r['reason']}"
        )
    for r in diff["flaky"]:
        log(f"known flaky, not a regression: {r['appId']}: {r['before']} -> {r['after']}")
    for r in diff["securityNew"]:
        gh_error("app matrix security FAIL", f"{r['appId']}: {r['reason']}")
    log(f"{out}/matrix.html: {doc['run']['counts']}")
    for r in diff["excused"]:
        gh_notice("app matrix: fails, not flatnix's", f"{r['appId']}: {r['excuse']}: {r['reason']}")
    # a new app that ended in ERROR still counts: that is the infrastructure
    known = X.not_working(want) | {
        r["appId"] for r in doc["apps"] if r["appId"] in new and r["status"] != "error"
    }
    why = report.exit_status(diff, doc, a.fail_on, a.max_error_share, known)
    if ediff is not None:
        for d in ediff["worse"]:
            note = f" ({d['excuse']})" if d["excuse"] else ""
            msg = f"{d['appId']}: expected {d['expected']}, now {d['actual']}{note}: {d['reason']}"
            log(f"worse than expected: {msg}")
            if d["excuse"]:
                gh_notice("app matrix: worse than expected, not flatnix's", msg)
            else:
                gh_error("app matrix: worse than expected", msg)
        for d in ediff["flaky"]:
            log(f"worse than expected, known flaky: {d['appId']}: now {d['actual']} ({d['link']})")
        for d in ediff["added"]:
            if d["actual"].startswith("fail") and not d["excuse"]:
                msg = f"{d['appId']}: {d['actual']}: {d['reason']}"
                log(f"a new app fails: {msg}")
                gh_notice("app matrix: a new app fails", msg)
        for d in ediff["better"]:
            log(f"better than expected: {d['appId']}: expected {d['expected']}, now {d['actual']}")
            gh_notice("app matrix: better than expected", f"{d['appId']}: now {d['actual']}")
        worse = X.failures(ediff)
        if worse and a.fail_on != "never":
            why.append(f"{len(worse)} app(s) worse than {os.path.basename(a.expected)}")
    for w in why:
        log(f"failing: {w}")
    return 1 if why else 0


# ------------------------------------------------------------- confinement

# a wrapper with its app's closure; an unfree app may build from the
# vendor's download
CONFINEMENT_BUILD_TIMEOUT_S = 3600


def build_failure(err: str) -> str:
    """One line for a failed build: the first derivation Nix could not
    build, by name."""
    m = re.search(r"Cannot build '/nix/store/[a-z0-9]{32}-([^']+)\.drv'", err)
    if m:
        return f"did not build ({m.group(1)})"
    last = [ln.strip() for ln in err.splitlines() if ln.strip()]
    return f"did not build: {last[-1][:200] if last else 'no output'}"


def confinement_run(
    a: argparse.Namespace, nx: Any, entries: list[dict[str, Any]], strictness: str, roots: str
) -> tuple[dict[str, Any], dict[str, Any]]:
    """(info, the run's figures) of one strictness setting: every app's
    status (sandboxed, not-sandboxed, not-measured), and for a sandboxed
    one its figures (confinement.app_figures)."""
    nx.matrix = N.MATRICES[strictness]
    ids = [e["appId"] for e in entries if e.get("attr") and not e.get("skip")]
    info, plan = nx.eval_plan(a.flake, ids)
    apps: list[dict[str, Any]] = []
    todo: list[tuple[dict[str, Any], dict[str, Any]]] = []
    for e in entries:
        x = {"appId": e["appId"], "name": e.get("name") or e["appId"], "attr": e.get("attr")}
        apps.append(x)
        p = plan.get(e["appId"]) or {}
        if e.get("skip") or not e.get("attr"):
            x.update(status="not-measured", reason=f"{e.get('skip')}: {e.get('why') or ''}")
        elif p.get("error"):
            x.update(status="not-measured", reason=p["error"])
        elif not p.get("wrapped"):
            why = p.get("excludedBecause") or "the wrap function returns it unchanged"
            x.update(status="not-sandboxed", reason=f"builtin exclude: {why}")
        else:
            todo.append((x, p))

    def build(item: tuple[dict[str, Any], dict[str, Any]]) -> None:
        x, p = item
        link = os.path.join(roots, strictness, x["appId"])
        st, paths, err, _ = nx.build(
            [f"{p['wrapperDrv']}^out"], link, CONFINEMENT_BUILD_TIMEOUT_S, a.max_jobs, True
        )
        if st != 0 or not paths:
            x.update(status="not-measured", reason=build_failure(err))
            return
        x["wrapper"] = paths[0]
        x["pname"] = p.get("pname")

    with ThreadPoolExecutor(max(1, a.parallel)) as ex:
        list(ex.map(build, todo))
    built = [x for x, _ in todo if x.get("wrapper")]
    for x in built:
        prof = C.wrapper_profile(x["wrapper"], x["appId"])
        if prof is None:
            x.update(status="not-sandboxed", reason="the wrapper build passed it through")
        else:
            x["profile"] = prof
    built = [x for x in built if "profile" in x]
    report_doc: dict[str, Any] = {}
    if built:
        link = os.path.join(roots, strictness, "report")
        st, paths, err, _ = nx.build_report(
            a.flake, [x["appId"] for x in built], link, CONFINEMENT_BUILD_TIMEOUT_S
        )
        if st != 0 or not paths:
            raise SystemExit(f"app-matrix: the report did not build:\n{err}")
        report_doc = load_json(os.path.join(paths[0], "report.json"))
    for x in built:
        prof = x.pop("profile")
        row = C.report_row(report_doc, x.pop("pname", None), x["appId"])
        if row is None or not C.wraps_row(row):
            x.update(status="not-sandboxed", reason="the report does not list it as sandboxed")
            continue
        lines = C.report_lines(row, report_doc.get("spawn"), report_doc.get("flatpakShim"))
        group = C.report_group(row, x["appId"])
        x.update(status="sandboxed", figures=C.app_figures(x["appId"], prof, group, lines))
    for x in apps:
        x.pop("wrapper", None)
        x.pop("pname", None)
    measured = [x["figures"] for x in apps if x["status"] == "sandboxed"]
    counts = Counter(x["status"] for x in apps)
    return info, {
        "strictness": strictness,
        "counts": {k: counts.get(k, 0) for k in ("sandboxed", "not-sandboxed", "not-measured")},
        "totals": C.totals(measured),
        "apps": apps,
    }


def cmd_confinement(a: argparse.Namespace, nx: Any) -> int:
    entries = select(load_json(a.popular), load_json(a.apps_table), names_of(a.apps) or None)
    out = os.path.abspath(a.out)
    roots = os.path.join(out, ".roots")
    doc: dict[str, Any] = {"schemaVersion": SCHEMA_VERSION, "popular": len(entries), "runs": {}}
    for strictness in C.STRICTNESS:
        log(f"confinement: strictness = {strictness}")
        info, run = confinement_run(a, nx, entries, strictness, roots)
        doc.update(
            flatnix=str(info.get("flatnix"))[:12],
            nixpkgs=str(info.get("nixpkgs"))[:12],
            flathubDb=str(info.get("flathubDb") or "unknown")[:10],
        )
        doc["runs"][strictness] = run
        log(f"confinement: {strictness}: {run['counts']}")
    write_json(os.path.join(out, "confinement.json"), doc)
    if a.json:
        write_json(a.json, doc)
    md = C.render(doc)
    with open(os.path.join(out, CONFINEMENT_MD), "w", encoding="utf-8") as f:
        f.write(md)
    if a.doc:
        with open(a.doc, encoding="utf-8") as f:
            text = f.read()
        with open(a.doc, "w", encoding="utf-8") as f:
            f.write(C.update_doc(text, md))
    log(f"{out}/confinement.json, {out}/{CONFINEMENT_MD}")
    return 0


# -------------------------------------------------------------------- main


MAX_SHARDS = 16


def shard_count(text: str) -> int:
    """--shards: 1 to MAX_SHARDS (a typo must not start a VM job per app)."""
    try:
        n = int(text)
    except ValueError:
        raise argparse.ArgumentTypeError(f"not a number: {text!r}") from None
    if not 1 <= n <= MAX_SHARDS:
        raise argparse.ArgumentTypeError(f"{n} shards: give 1 to {MAX_SHARDS}")
    return n


def parser() -> argparse.ArgumentParser:
    ap = argparse.ArgumentParser(
        prog="app-matrix", description=__doc__, formatter_class=argparse.RawTextHelpFormatter
    )
    ap.add_argument("--flake", default=str(REPO), help="the flatnix flake (default: this checkout)")
    ap.add_argument(
        "--strictness",
        choices=tuple(N.MATRICES),
        default="flathub",
        help="wrap the apps with this security.flatnix.strictness (default: flathub);"
        " a plan keeps it for its runs",
    )
    ap.add_argument("--popular", default=str(APPS_DIR / "popular.json"), help=argparse.SUPPRESS)
    ap.add_argument("--apps-table", default=str(APPS_DIR / "apps.json"), help=argparse.SUPPRESS)
    ap.add_argument(
        "--expected-table", default=str(APPS_DIR / "expected.json"), help=argparse.SUPPRESS
    )
    sub = ap.add_subparsers(dest="cmd", required=True)

    p = sub.add_parser("update", help="refresh popular.json, propose rows in apps.json")
    p.add_argument("--count", type=int, default=1000)

    def plan_args(p: argparse.ArgumentParser) -> None:
        p.add_argument("--apps", help="Flathub IDs or attributes, comma- or space-separated")
        p.add_argument("--allow-build", choices=ALLOW_BUILD, default="repack")
        p.add_argument("--baseline", help="results.json of an earlier run, or its directory")

    p = sub.add_parser("plan", help="evaluate, apply the build gate, pack the shards")
    plan_args(p)
    p.add_argument("--shards", type=shard_count, default=8, help="1 to 16 VM jobs")
    p.add_argument(
        "--quarter",
        type=quarter,
        choices=range(flathub.QUARTERS + 1),
        default=0,
        help="also test this quarter of the apps below the top 300"
        " (`week`: this week's, `none`: the default)",
    )
    p.add_argument("--out", default="plan.json")
    p.add_argument("--github-output", help="append shards=[...] to this file")
    p.add_argument("--check", action="store_true", help="only lint apps.json against popular.json")

    p = sub.add_parser("run", help="test one shard of a plan, or the apps named, in a VM")
    plan_args(p)
    p.add_argument("--plan", help="plan.json (default: plan the --apps now, in one shard)")
    p.add_argument("--shard", type=int, default=1)
    p.add_argument("--out", default="app-matrix-out")
    p.add_argument("--budget-min", type=float, default=35, help="no app starts after this")
    p.add_argument("--vm-lock", default=os.environ.get("FLATNIX_VM_LOCK") or None)
    p.add_argument(
        "--min-free-gib", type=float, default=0, help="host memory to leave free besides the VM's"
    )
    p.add_argument("--gc-below-gib", type=float, default=0, help="collect garbage below this")
    p.add_argument(
        "--vm-dir",
        default=os.environ.get("APP_MATRIX_VM_DIR") or "/var/tmp",
        help="a directory on disk for the VM's state: the guest's disk image grows up to 8 GiB",
    )
    p.add_argument("--max-jobs", type=int, default=None)
    p.add_argument("--parallel", type=int, default=2, help="apps realised at once on the host")
    p.add_argument("--no-retry", action="store_true", help="no second attempt in a fresh boot")
    p.add_argument("--keep", action="store_true", help="the driver's interactive shell")

    p = sub.add_parser("report", help="merge, compare, write matrix.md and matrix.html")
    p.add_argument("--results", nargs="+", required=True, help="directories with result.json")
    p.add_argument("--plan", help="plan.json (adds the skipped apps)")
    p.add_argument("--baseline", help="results.json of an earlier run, or its directory")
    p.add_argument("--out", default="app-matrix-report")
    p.add_argument("--fail-on", choices=("regression", "never"), default="regression")
    p.add_argument("--max-error-share", type=float, default=0.1)
    p.add_argument("--summary", help="append the Markdown here (default: $GITHUB_STEP_SUMMARY)")
    p.add_argument("--live", action="store_true", help="list apps new in Flathub's live list")
    p.add_argument(
        "--expected",
        help="expected verdicts (tests/apps/expected.json): a worse verdict fails the report",
    )
    p.add_argument(
        "--strict-warn", action="store_true", help="with --expected: PASS to WARN is worse too"
    )

    p = sub.add_parser(
        "confinement",
        help="what the apps' profiles grant, under both strictness settings (no VM)",
    )
    p.add_argument("--apps", help="Flathub IDs or attributes, comma- or space-separated")
    p.add_argument("--out", default="confinement-out")
    p.add_argument("--json", help="also write the figures here")
    p.add_argument("--doc", help="replace the generated part of this Markdown file")
    p.add_argument("--parallel", type=int, default=4, help="wrappers built at once")
    p.add_argument("--max-jobs", type=int, default=None)

    p = sub.add_parser("tested-apps", help="docs/tested-apps.md from expected.json (no Nix, no VM)")
    p.add_argument("--out", default=str(REPO / "docs" / "tested-apps.md"))
    p.add_argument("--check", action="store_true", help="fail if --out is not what they render")
    return ap


def cmd_tested_apps(a: argparse.Namespace) -> int:
    page = testedapps.render(
        load_json(a.expected_table), load_json(a.popular), load_json(a.apps_table)
    )
    if a.check:
        try:
            with open(a.out, encoding="utf-8") as f:
                current = f.read()
        except FileNotFoundError:
            current = None
        if current != page:
            log(f"{a.out} is out of date: run `just tested-apps`")
            return 1
        return 0
    with open(a.out, "w", encoding="utf-8") as f:
        f.write(page)
    log(a.out)
    return 0


def main(
    argv: list[str] | None = None,
    nx: Any = None,
    fetch: Callable[[str], Any] | None = None,
) -> int:
    a = parser().parse_args(argv)
    if a.cmd == "tested-apps":
        return cmd_tested_apps(a)
    nx = nx or N.Nix()
    nx.matrix = N.MATRICES[a.strictness]
    if a.cmd == "update":
        return cmd_update(a, nx, fetch)
    if a.cmd == "plan":
        return cmd_plan(a, nx)
    if a.cmd == "run":
        return cmd_run(a, nx)
    if a.cmd == "confinement":
        return cmd_confinement(a, nx)
    return cmd_report(a, fetch)
