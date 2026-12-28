# SPDX-License-Identifier: GPL-3.0-or-later
# The app matrix's test script (docs/app-matrix.md 3.3). tests/apps/vm.nix
# inlines it after tests/vm/helpers.py, so `machine`, CFG, alice(),
# as_alice(), sh(), check() and start_session() are defined, and puts the
# appmatrix package on sys.path.
#
# matrix_main(): the apps of one job (APP_MATRIX_JOB, a JSON file written by
#   scripts/app-matrix run): each app in turn in one booted VM, then every
#   FAIL (but mapping, profile, build, security) and ERROR once more in a
#   fresh boot.
# selftest(): the fixture apps of vm.nix with their expected verdicts (the
#   check vm-app-matrix).
#
# Everything graphical runs in the guest; the host side only reads the
# wrappers' files and runs flatnix's own command-line tools on them.
import json
import os
import shlex
import time
import traceback
from typing import Any

from appmatrix import common as C
from appmatrix import diag, disk, flatpakbus, prepare, sandbox
from appmatrix import result as R

AM = "/tmp/am"
SWAYMSG = CFG["swaymsg"]
GRIM = CFG["grim"]
SIGS = diag.load_signatures(C.load_json(CFG["signatures"]))
DIALOGS = diag.dialog_programs(C.load_json(CFG["signatures"]))
# Flatpak's fixed proxy rules (lib/data/flatpak-proxy-rules.json)
PROXY_RULES = flatpakbus.load_rules()
# planted before every launch; visible only through a filesystem grant
CANARIES = (".ssh/id_canary", "Documents/canary.txt", "canary-top")
SEP = "@@APP-MATRIX@@"
# the reason of a run that met wlroots' pairing bug (unpaired_x11): the
# compositor's failure, in about 1 of 100 starts of an X11 app
UNPAIRED = "X window viewable but never paired by the compositor"
# a fresh boot after this many apps, whatever their teardown looked like
REBOOT_EVERY = 20
# alice's home as the session left it at boot (disk.home_snapshot_cmd)
HOME_LIST = "/run/am-home.list"


def gx(cmd: str, timeout: int = 120) -> tuple[int, str]:
    return machine.execute(cmd, timeout=timeout)


def ax(cmd: str, timeout: int = 120) -> tuple[int, str]:
    return machine.execute(as_alice(cmd), timeout=timeout)


def copy(data: Any) -> Any:
    return json.loads(json.dumps(data))


def walk_views(tree: dict[str, Any]) -> list[dict[str, Any]]:
    out, stack = [], [tree]
    while stack:
        n = stack.pop()
        if n.get("shell") and n.get("type") in ("con", "floating_con"):
            out.append(n)
        stack.extend(n.get("nodes", []) + n.get("floating_nodes", []))
    return out


def view_info(v: dict[str, Any]) -> dict[str, Any]:
    wp = v.get("window_properties") or {}
    r, w = v.get("rect") or {}, v.get("window_rect") or {}
    return {
        "id": v["id"],
        "shell": v.get("shell"),
        "appId": v.get("app_id"),
        "class": wp.get("class"),
        "title": v.get("name"),
        "pid": v.get("pid"),
        # the content (without sway's border and title bar)
        "rect": [
            r.get("x", 0) + w.get("x", 0),
            r.get("y", 0) + w.get("y", 0),
            w.get("width") or r.get("width", 0),
            w.get("height") or r.get("height", 0),
        ],
    }


def views() -> list[dict[str, Any]] | None:
    st, out = ax(f"{SWAYMSG} -t get_tree -r", timeout=30)
    if st != 0:
        return None
    return [view_info(v) for v in walk_views(json.loads(out))]


def poll(unit: str) -> tuple[list[dict[str, Any]] | None, dict[str, str]]:
    """The views and the unit's state, in one round trip."""
    _st, out = ax(
        f"{SWAYMSG} -t get_tree -r; echo {SEP}; systemctl --user show "
        f"-p ActiveState -p SubState -p Result -p ExecMainStatus -p ExecMainCode {unit}",
        timeout=30,
    )
    tree, _, state = out.partition(SEP)
    vs = None
    try:
        vs = [view_info(v) for v in walk_views(json.loads(tree))]
    except ValueError:
        pass
    props = dict(ln.split("=", 1) for ln in state.split() if "=" in ln)
    return vs, props


def guest_now() -> int:
    return int(sh("date +%s").strip())


def fetch(src: str, rel: str) -> bool:
    """Copy a guest file to <out>/<rel>/ if it exists."""
    if gx(f"test -f {shlex.quote(src)}", 30)[0] != 0:
        return False
    machine.copy_from_machine(src, rel)
    return True


def dialog_text(v: dict[str, Any]) -> str:
    return f"{v.get('appId') or v.get('class')} '{(v.get('title') or '')[:120]}'"


def exit_text(st: dict[str, str]) -> str:
    return f"{st.get('Result')}, {st.get('ExecMainCode')} status {st.get('ExecMainStatus')}"


def unpaired_x11() -> list[str]:
    """The viewable X windows that wlroots never paired with their Wayland
    surface (diag.unpaired_windows). Xwayland is lazy and is not started
    for this: without it there is no X window."""
    if gx(f"pgrep -u {UID} -x Xwayland", 30)[0] != 0:
        return []
    x = "DISPLAY=:0 timeout 10"
    _st, props = ax(f"{x} {CFG['xprop']} -root _NET_CLIENT_LIST _NET_CLIENT_LIST_STACKING", 30)
    found = [
        w
        for w in diag.unpaired_windows(props)
        if "Map State: IsViewable" in ax(f"{x} {CFG['xwininfo']} -id {shlex.quote(w)}", 30)[1]
    ]
    if found:
        machine.log(f"app matrix: X windows {found} are viewable, sway has no view:\n{props}")
    return found


class Run:
    """One launch of a command in the guest: its unit, logs and window."""

    def __init__(self, n: str, argv: list[str], logdir: str, env: dict[str, str]):
        self.unit = f"am-{n}"
        self.logdir = logdir
        setenv = " ".join(f"--setenv={k}={shlex.quote(v)}" for k, v in env.items())
        alice(f"mkdir -p {logdir}")
        self.before = {v["id"] for v in (views() or [])}
        self.since = guest_now()
        # step L: the clock starts here
        alice(
            f"systemd-run --user --quiet --unit={self.unit} --property=Type=exec "
            f"--property=TimeoutStopSec=5 "
            f"--property=StandardOutput=file:{logdir}/stdout.log "
            f"--property=StandardError=file:{logdir}/stderr.log "
            f"--setenv=DISPLAY=:0 {setenv} -- " + " ".join(shlex.quote(a) for a in argv)
        )
        self.t0 = time.monotonic()
        self.window: dict[str, Any] | None = None
        self.exit: str | None = None
        self.exit_status: str | None = None
        # new views another program drew (a keyring prompt, a portal
        # dialog): never taken for the app's window
        self.foreign: dict[int, dict[str, Any]] = {}
        # views of the launch drawn by a message-box program (zenity, yad,
        # ...; signatures.json): an error dialog is not the app's window
        self.dialogs: dict[int, dict[str, Any]] = {}
        self.own: set[int] = set()
        # set when the wait for a window ran out: the X windows the app did
        # map, of which sway has no view (unpaired_x11)
        self.unpaired: list[str] = []

    def new_views(self, vs: list[dict[str, Any]] | None) -> list[dict[str, Any]]:
        return [v for v in vs or [] if v["id"] not in self.before]

    def own_views(self, vs: list[dict[str, Any]] | None) -> list[dict[str, Any]]:
        """The new views a process of this launch drew. sway's PID of a
        Wayland view is its client's, from the socket; that of an Xwayland
        view is what the X client claims (from inside the sandbox's PID
        namespace), so only Wayland views are checked."""
        out = []
        for v in self.new_views(vs):
            if v["id"] in self.foreign:
                continue
            if v["id"] not in self.own and v.get("shell") == "xdg_shell" and v.get("pid"):
                st, cg = ax(f"cat /proc/{int(v['pid'])}/cgroup", 30)
                if st == 0 and not diag.cgroup_in_launch(cg, self.unit):
                    self.foreign[v["id"]] = v
                    continue
            if v["id"] in self.dialogs or diag.dialog_program(v, DIALOGS):
                self.dialogs[v["id"]] = v
                continue
            self.own.add(v["id"])
            out.append(v)
        return out

    def wait_window(self, timeout: int) -> None:
        """Step W: the first view that was not there before the launch (one
        app at a time: no other views appear in the session)."""
        while time.monotonic() - self.t0 < timeout:
            vs, st = poll(self.unit)
            new = self.own_views(vs)
            if new:
                self.window = max(new, key=lambda v: v["rect"][2] * v["rect"][3])
                self.window["ms"] = int((time.monotonic() - self.t0) * 1000)
                return
            if st.get("ActiveState") in ("failed", "inactive"):
                self.exit = exit_text(st)
                self.exit_status = st.get("ExecMainStatus")
                return
            time.sleep(0.5)
        self.unpaired = unpaired_x11()

    def alive(self) -> tuple[bool, str]:
        """Step A: the unit still runs and one of its views is mapped."""
        vs, st = poll(self.unit)
        new = self.own_views(vs)
        if st.get("ActiveState") != "active":
            return False, f"the app exited ({exit_text(st)})"
        if not new:
            return False, "its window closed"
        ms = (self.window or {}).get("ms")
        self.window = {**max(new, key=lambda v: v["rect"][2] * v["rect"][3]), "ms": ms}
        return True, ""

    def screenshot(self, rel: str, out: str, tag: str = "") -> dict[str, Any]:
        """Step S: pixel statistics of the window's content (3 tries 2 s
        apart while blank), the full output as PNG and a quarter-size JPEG."""
        assert self.window is not None
        x, y, w, h = self.window["rect"]
        stats: dict[str, Any] = {}
        for i in range(3):
            if i:
                time.sleep(2)
            st, _ = ax(f"{GRIM} -g '{x},{y} {w}x{h}' -t ppm {self.logdir}/view{tag}.ppm", 60)
            if st != 0 or not fetch(f"{self.logdir}/view{tag}.ppm", rel):
                stats = {"error": "grim failed"}
                continue
            p = os.path.join(out, rel, f"view{tag}.ppm")
            with open(p, "rb") as f:
                stats = diag.pixel_stats(f.read())
            os.unlink(p)
            if not stats["blank"]:
                break
        ax(f"{GRIM} -t png {self.logdir}/shot{tag}.png", 60)
        ax(f"{GRIM} -s 0.25 -t jpeg {self.logdir}/thumb{tag}.jpg", 60)
        stats["files"] = [
            f for f in (f"shot{tag}.png", f"thumb{tag}.jpg") if fetch(f"{self.logdir}/{f}", rel)
        ]
        return stats

    def stop(self) -> None:
        """Step T: close the app's views, then stop its unit and scopes."""
        for v in self.new_views(views()):
            ax(f"{SWAYMSG} '[con_id={v['id']}] kill'", 30)
        for _ in range(10):
            _st, out = ax(f"systemctl --user is-active {self.unit}", 30)
            if out.strip() not in ("active", "activating", "deactivating"):
                break
            time.sleep(0.5)
        ax(f"systemctl --user stop {self.unit}; systemctl --user stop 'app-flatnix-*.scope'", 60)

    def logs(self, rel: str, out: str, prefix: str = "") -> dict[str, str]:
        """The unit's stdout and stderr (all of it, for the diagnostics), kept
        in <out>/<rel>/<prefix><name> capped at 256 KiB."""
        texts = {}
        tmp = f"{rel}/.fetch-{self.unit}"
        for name in ("stdout.log", "stderr.log"):
            if not fetch(f"{self.logdir}/{name}", tmp):
                continue
            dst = os.path.join(out, tmp, name)
            with open(dst, encoding="utf-8", errors="replace") as f:
                texts[name] = f.read()
            with open(os.path.join(out, rel, prefix + name), "w", encoding="utf-8") as f:
                f.write(C.cap_text(texts[name]))
            os.unlink(dst)
        if os.path.isdir(os.path.join(out, tmp)):
            os.rmdir(os.path.join(out, tmp))
        return texts


def health() -> list[str]:
    """What is left over after an app's teardown (empty: clean)."""
    bad = []
    vs = views()
    if vs is None:
        bad.append("sway does not answer")
    elif vs:
        bad.append(f"{len(vs)} window(s) left")
    _st, out = gx(
        f"for p in $(pgrep -u {UID}); do test -e /proc/$p/root/.flatpak-info && echo $p; done; true"
    )
    if out.split():
        bad.append(f"sandboxed processes left: {' '.join(out.split()[:10])}")
    _st, out = ax("systemctl --user is-system-running", 30)
    if out.strip() not in ("running", "degraded"):
        bad.append(f"user manager {out.strip()}")
    return bad


def clean() -> None:
    """Between apps, and between an app's run and its control run: alice's
    home back to what the session had at boot (the app's data, caches and
    configuration, a control run's files, the canaries), her files in /tmp
    and /var/tmp, the fetched logs and screenshots, and core dumps."""
    ax("systemctl --user reset-failed; true", 30)
    gx(
        f"{disk.home_reset_cmd(HOME, HOME_LIST)}; "
        f"find /tmp /var/tmp -mindepth 1 -maxdepth 1 -user {UID} ! -name '.*' "
        "-exec rm -rf {} + 2>/dev/null; "
        f"find {AM} -mindepth 1 -maxdepth 1 -exec rm -rf {{}} + ; "
        "rm -rf /var/lib/systemd/coredump/*; true",
        120,
    )


def disk_full(res: dict[str, Any], texts: dict[str, str]) -> bool:
    """`guest-disk-full` when the guest's disk is short of space after a
    run, before the teardown frees it (disk.MIN_FREE_MIB): an ERROR, or one
    more reason of a FAIL already recorded (result.disk_full)."""
    _st, out = gx(disk.df_command([HOME, "/tmp", "/var"]), 30)
    low = disk.short_of_space(disk.parse_df(out))
    if low:
        said = (
            " (the app's output says: No space left on device)"
            if any(disk.mentions_enospc(t) for t in texts.values())
            else ""
        )
        R.disk_full(res, f"{', '.join(low)}{said}")
    return bool(low)


def fresh_disk() -> None:
    """Delete the guest's disk image: the next start creates a new, empty
    one. A reboot after a failure must not inherit a full disk."""
    for image in machine.state_dir.glob("*.qcow2"):
        image.unlink()


def boot(memory_mib: int | None = None) -> None:
    # The driver passes QEMU_OPTS to the start script; QEMU takes the last
    # -m, so this raises the memory of this boot only (hints.memoryMiB).
    if memory_mib:
        os.environ["QEMU_OPTS"] = f"-m {memory_mib}"
    else:
        os.environ.pop("QEMU_OPTS", None)
    fresh_disk()
    machine.start()
    start_session(control=False)
    sh(f"mkdir -p {AM} && chmod 1777 {AM}")
    alice(disk.home_dirs_cmd(HOME))
    sh(disk.home_snapshot_cmd(HOME, HOME_LIST))


def reboot(memory_mib: int | None = None) -> None:
    machine.crash()
    boot(memory_mib)


def inspect(run: Run, app: dict[str, Any]) -> tuple[dict[str, Any], list[str], list[dict]]:
    """Step X, from outside the sandbox: every process of the app's unit and
    of its flatnix scopes (the scope finds the app, not the window's PID)."""
    _st, out = ax(
        f"systemctl --user show -P ControlGroup {run.unit}; "
        "for u in $(systemctl --user list-units --plain --no-legend 'app-flatnix-*.scope' "
        "| cut -d' ' -f1); do systemctl --user show -P ControlGroup $u; done",
        30,
    )
    cg = [f"/sys/fs/cgroup{line.strip()}" for line in out.splitlines() if line.strip()]
    sway = alice("systemctl --user show -P MainPID vmtest-sway.service").strip()
    wl = alice("echo $WAYLAND_DISPLAY").strip()
    cmd = (
        f"{CFG['python']} -I {CFG['appcheck']} {' '.join(shlex.quote(c) for c in cg)} "
        f"--home {HOME} --host-bus {RUNTIME}/bus --host-wayland {RUNTIME}/{wl} "
        f"--wl-dir {RUNTIME}/.flatpak/wl --ref-pid {sway} "
        + " ".join(f"--canary {c}" for c in CANARIES)
    )
    report = json.loads(sh(cmd))
    # sway has a Wayland view's PID from its socket; an Xwayland view's is
    # what the X client claims, from inside the sandbox's PID namespace
    w = run.window or {}
    return sandbox.evaluate(
        report,
        app.get("sandboxAppId") or app["appId"],
        app["filesystems"],
        app["network"],
        app.get("appRoot"),
        w.get("pid") if w.get("shell") == "xdg_shell" else None,
    )


def diagnostics(
    app: dict[str, Any], res: dict[str, Any], texts: dict[str, str], since: int
) -> None:
    """Step D: stderr signatures, D-Bus proxy denials, core dumps, OOM kills."""
    res["warnings"] += diag.scan_log("\n".join(texts.values()), SIGS)
    # the proxy's --log goes to flatnix-run's stdout (diag.parse_proxy_log);
    # each denial is compared with Flatpak's proxy rules for the app, and
    # only those Flatpak would not make are a warning (flatpakbus)
    classify = flatpakbus.classifier(
        app.get("flathubBus"), app.get("sandboxAppId") or app["appId"], PROXY_RULES
    )
    res["dbusDenials"] = diag.parse_proxy_log(texts.get("stdout.log", ""), classify)
    narrower = diag.narrower_denials(res["dbusDenials"])
    if narrower:
        R.warn(
            res,
            "dbus-denials",
            count=sum(d["count"] for d in narrower),
            sample=", ".join(f"{d['dest']} {d['member']}" for d in narrower[:5]),
        )
    _st, out = gx(f"coredumpctl --no-pager --json=short --since=@{since} 2>/dev/null || true")
    try:
        dumps = json.loads(out) if out.strip().startswith("[") else []
    except ValueError:
        dumps = []
    res["coredumps"] = [
        {"exe": d.get("exe"), "signal": d.get("sig"), "pid": d.get("pid")} for d in dumps
    ]
    if res["coredumps"]:
        R.warn(
            res,
            "coredump",
            count=len(dumps),
            sample=", ".join(str(d["exe"]) for d in res["coredumps"][:3]),
        )
    _st, out = gx(
        f"journalctl -k --no-pager --since=@{since} | grep -iE 'out of memory|oom-kill' || true"
    )
    if out.strip():
        R.warn(res, "oom", sample=out.strip().splitlines()[-1][:300])


def control_run(app: dict[str, Any], n: int, rel: str, out: str, res: dict[str, Any]) -> str:
    """Step C: the same launch, window, alive and screenshot steps with the
    app's own command, without flatnix (result.control_cause)."""
    if not app.get("control"):
        return "unknown"
    clean()
    run = Run(f"{n}-control", app["control"], f"{AM}/{n}-control", {})
    passed = full = False
    try:
        run.wait_window(app["windowTimeout"])
        if run.window:
            time.sleep(app["aliveSeconds"])
            ok, _ = run.alive()
            passed = ok and not run.screenshot(rel, out, "-control").get("blank", True)
    finally:
        run.stop()
        texts = run.logs(rel, out, "control-")
        full = disk_full(res, texts)
        clean()
    if full:
        # a run on a full disk says nothing about the app without flatnix
        return "unknown"
    if run.unpaired:
        # it did map a window: this says nothing about the app either
        res["reasons"].append(f"control run without flatnix: {UNPAIRED}: {', '.join(run.unpaired)}")
        return "unknown"
    cause = R.control_cause(passed, run.exit_status if run.window is None else None)
    if cause == "unknown":
        res["reasons"].append(
            f"the control run could not start the command without flatnix ({run.exit})"
        )
    return cause


def run_app(app: dict[str, Any], n: int, out: str, rel: str) -> dict[str, Any]:
    """Steps L, W, A, X, S, D, T and C for one app (docs/app-matrix.md 6)."""
    res = copy(app["result"])
    res["attempts"] = res.get("attempts", 0) + 1
    t_start = time.monotonic()
    os.makedirs(os.path.join(out, rel), exist_ok=True)
    pre = rel.split("/", 1)[1] + "/" if "/" in rel else ""
    clean()
    alice(
        f"mkdir -p -m 0700 {HOME}/.ssh {HOME}/Documents && echo CANARY > {HOME}/.ssh/id_canary "
        f"&& echo CANARY > {HOME}/Documents/canary.txt && echo CANARY > {HOME}/canary-top"
    )
    run = Run(str(n), app["command"], f"{AM}/{n}", {"FLATNIX_LOG_DBUS": "session,system,a11y"})
    texts: dict[str, str] = {}
    full = False
    try:
        run.wait_window(app["windowTimeout"])
        if run.window is None:
            boxes = "; ".join(dialog_text(v) for v in list(run.dialogs.values())[:3])
            only = f"; only a message box: {boxes}" if boxes else ""
            if run.exit:
                R.fail(res, "launch", f"exited before a window: {run.exit}{only}")
            else:
                R.fail(res, "window", f"no window within {app['windowTimeout']} s{only}")
                if run.unpaired:
                    res["reasons"].append(f"{UNPAIRED}: {', '.join(run.unpaired)}")
            if run.dialogs and ax(f"{GRIM} -t png {run.logdir}/shot.png", 60)[0] == 0:
                if fetch(f"{run.logdir}/shot.png", rel):
                    res["screenshot"] = f"{pre}shot.png"
        else:
            w = run.window
            res["window"] = {k: w[k] for k in ("shell", "appId", "class", "title")}
            res["times"]["launchToWindowMs"] = w["ms"]
            time.sleep(app["aliveSeconds"])
            ok, why = run.alive()
            res["aliveS"] = app["aliveSeconds"] if ok else None
            if not ok:
                R.fail(res, "crashed", f"{why} within {app['aliveSeconds']} s of its window")
            else:
                try:
                    found, fails, warns = inspect(run, app)
                except sandbox.HarnessError as e:
                    return R.error(res, f"harness: {e}")
                res["sandbox"] = found
                res["warnings"] += warns
                for f in fails:
                    R.fail(res, "security", f)
                stats = run.screenshot(rel, out)
                files = stats.pop("files", [])
                res["pixels"] = stats
                if "shot.png" in files:
                    res["screenshot"] = f"{pre}shot.png"
                if "thumb.jpg" in files:
                    res["thumbnail"] = f"{pre}thumb.jpg"
                if stats.get("blank"):
                    R.fail(
                        res,
                        "blank",
                        f"window blank: {stats['dominant']} covers {stats['dominantShare']:.1%}, "
                        f"{stats['distinctColours']} colours",
                    )
    finally:
        if run.dialogs and run.window is not None:
            R.warn(
                res,
                "message-box",
                count=len(run.dialogs),
                sample=", ".join(dialog_text(v) for v in list(run.dialogs.values())[:3]),
            )
        if run.foreign:
            R.warn(
                res,
                "foreign-window",
                count=len(run.foreign),
                sample=", ".join(
                    f"{v.get('appId') or v.get('class')} '{v.get('title') or ''}'"
                    for v in list(run.foreign.values())[:3]
                ),
            )
        run.stop()
        texts = run.logs(rel, out)
        res["logs"] = {k.split(".")[0]: f"{pre}{k}" for k in texts}
        diagnostics(app, res, texts, run.since)
        full = disk_full(res, texts)
        if res["category"] in ("launch", "window"):
            ctx = [w["sample"] for w in res["warnings"] if w.get("context")]
            reason = diag.fail_reason(ctx, texts.get("stderr.log", ""))
            if reason:
                res["reasons"].append(reason)
    if res["status"] != "error" and res["category"] in C.CONTROL_CATEGORIES:
        if full:
            # a FAIL on a full disk: the retry in a fresh boot measures it again
            res["cause"] = "unknown"
        else:
            try:
                res["cause"] = control_run(app, n, rel, out, res)
            except Exception as e:
                res["cause"] = "unknown"
                res["reasons"].append(f"control run failed: {e}")
    clean()
    res["times"]["guestS"] = round(time.monotonic() - t_start, 1)
    return R.finalize(res)


def run_job(
    apps: list[dict[str, Any]], attempt: int, deadline: float | None = None
) -> dict[str, dict[str, Any]]:
    """Every app of `apps` in one booted VM (attempt 2: the retry boot)."""
    out = str(machine.out_dir)
    results: dict[str, dict[str, Any]] = {}
    memory = max((a.get("memoryMiB") or 0 for a in apps), default=0) if attempt > 1 else 0
    booted = False
    for i, app in enumerate(apps, 1):
        key = app.get("key", app["appId"])
        rel = key if attempt == 1 else f"{key}/retry"
        if deadline is not None and time.time() > deadline:
            results[key] = R.error(
                copy(app["result"]),
                f"{R.BUDGET_ERROR}: not started before the shard's deadline",
            )
            continue
        try:
            if not booted:
                boot(memory or None)
                booted = True
            elif (i - 1) % REBOOT_EVERY == 0:
                reboot(memory or None)
            r = run_app(app, i if attempt == 1 else 100 + i, out, rel)
            bad = health()
            if R.had_full_disk(r):
                # the next app starts on a new disk
                full = [x for x in r["reasons"] if x.startswith(R.DISK_FULL_ERROR)]
                machine.log(f"app matrix: {key}: {full[-1]}; rebooting")
                reboot(memory or None)
            elif bad:
                machine.log(f"app matrix: unclean after {key}: {bad}; rebooting")
                R.warn(r, "unclean-teardown", sample="; ".join(bad))
                R.finalize(r)
                reboot(memory or None)
        except Exception as e:
            machine.log(f"app matrix: {key}: {traceback.format_exc()}")
            r = R.error(copy(app["result"]), disk.harness_error(e))
            try:
                reboot(memory or None)
            except Exception:
                booted = False
        results[key] = r
        C.write_json(os.path.join(out, key, "result.json" if attempt == 1 else "retry.json"), r)
    if booted:
        machine.crash()
    return results


def run_matrix(
    apps: list[dict[str, Any]], deadline: float | None = None, retry: bool = True
) -> dict[str, dict[str, Any]]:
    """The first attempt of every app in one boot, then the retry of every
    result that wants one (result.wants_retry) in a fresh boot."""
    first = run_job(apps, 1, deadline)
    again = [a for a in apps if retry and R.wants_retry(first[a.get("key", a["appId"])])]
    final = dict(first)
    if again:
        second = run_job(again, 2, deadline)
        for a in again:
            key = a.get("key", a["appId"])
            final[key] = R.merge_retry(first[key], second[key])
            C.write_json(os.path.join(str(machine.out_dir), key, "result.json"), final[key])
    return final


def matrix_main() -> None:
    job = C.load_json(os.environ["APP_MATRIX_JOB"])
    run_matrix(job["apps"], job.get("deadline"), job.get("retry", True))


def desktop_environment() -> list[str]:
    """What a desktop provides and the image must too (docs/app-matrix.md
    3.1); the missing pieces, as messages. Apps without these fail or open
    other programs' windows with and without flatnix."""
    missing = []
    # the Secret Service has an unlocked default collection, so storing a
    # secret does not open the keyring's create-a-keyring prompt
    secrets = (
        f"{CFG['gdbus']} call --session --dest org.freedesktop.secrets "
        "--object-path /org/freedesktop/secrets"
    )
    st, out = ax(f"{secrets} --method org.freedesktop.Secret.Service.ReadAlias default 2>&1", 60)
    path = out.strip().strip("(),").strip().removeprefix("objectpath ").strip("'")
    if st != 0 or not path.startswith("/org/freedesktop/secrets/collection/"):
        missing.append(f"no default keyring collection: {out.strip()}")
    else:
        st, out = ax(
            f"{CFG['gdbus']} call --session --dest org.freedesktop.secrets --object-path {path} "
            "--method org.freedesktop.DBus.Properties.Get "
            "org.freedesktop.Secret.Collection Locked 2>&1",
            60,
        )
        if st != 0 or "false" not in out:
            missing.append(f"the default keyring collection {path} is locked: {out.strip()}")
    # NetworkManager answers on the system bus
    nm = (
        f"{CFG['gdbus']} call --system --dest org.freedesktop.NetworkManager "
        "--object-path /org/freedesktop/NetworkManager "
        "--method org.freedesktop.DBus.Properties.Get org.freedesktop.NetworkManager Version 2>&1"
    )
    # it starts with the system, maybe after the session
    wait_for(lambda: ax(nm, 30)[0] == 0, timeout=60)
    st, out = ax(nm, 30)
    if st != 0:
        missing.append(f"no NetworkManager on the system bus: {out.strip()}")
    # a camera: a V4L2 capture device the user can open, which PipeWire
    # offers as a video source (what the Camera portal hands out)
    st, out = ax("test -r /dev/video0 && test -w /dev/video0", 30)
    if st != 0:
        missing.append("no /dev/video0 the user can open")
    video = 'grep -q \'"media.class": "Video/Source"\''
    if not wait_for(lambda: ax(f"{CFG['pwDump']} | {video}", 30)[0] == 0, timeout=60):
        missing.append("PipeWire has no Video/Source node")
    return missing


def selftest(fixtures: list[dict[str, Any]]) -> None:
    """Each fixture app gets the verdict it was built for (vm.nix)."""
    apps, got = [], {}
    for fx in fixtures:
        res = R.new({"appId": fx["appId"], "attr": fx["name"]})
        entry = {"appId": fx["appId"], "hints": fx.get("hints") or {}}
        app = prepare.job_app(entry, fx["wrapper"], CFG["flathubDb"], res, arch=CFG["flatpakArch"])
        if app is None:
            got[fx["name"]] = R.finalize(res)
        else:
            apps.append({**app, "key": f"fixture-{fx['name']}"})
    # a real run retries every FAIL; here only the fixtures marked `retry`
    retried = {f"fixture-{fx['name']}" for fx in fixtures if fx.get("retry")}
    first = run_job(apps, 1)
    # and, once, a fixture whose run or control run met wlroots' pairing
    # bug: that attempt says nothing about flatnix, so the second one alone
    # has to give the verdict
    hit = [a for a in apps if any(UNPAIRED in r for r in first[a["key"]]["reasons"])]
    if hit:
        for a in hit:
            reasons = first[a["key"]]["reasons"]
            machine.log(f"WARNING (not a failure): {a['key']}: {reasons}; running it again")
        first.update(run_job(hit, 1))
    again = [a for a in apps if a["key"] in retried and R.wants_retry(first[a["key"]])]
    second = run_job(again, 2) if again else {}
    for a in apps:
        k = a["key"]
        got[k.removeprefix("fixture-")] = (
            R.merge_retry(first[k], second[k]) if k in second else first[k]
        )
    failures = []
    with subtest("every boot starts on a new, empty disk"):
        boot()
        sh("echo old > /var/lib/am-old-boot")
        reboot()
        st, _ = gx("test -e /var/lib/am-old-boot", 30)
        machine.crash()
        if st == 0:
            failures.append("a reboot kept the previous boot's disk")
    for fx in fixtures:
        r = got[fx["name"]]
        exp = fx["expect"]
        kinds = [f"{w['kind']}:{w.get('signature')}" for w in r["warnings"]]
        summary = (
            f"{r['status']} {r['category']} {r['reasons']} cause={r['cause']} "
            f"attempts={r['attempts']} shell={(r['window'] or {}).get('shell')} warnings={kinds} "
            f"denied={[(d['dest'], d.get('flatpak')) for d in r['dbusDenials']]} "
            f"samples={[w['sample'] for w in r['warnings'] if w.get('sample')]}"
        )
        with subtest(f"fixture {fx['name']}: expect {exp}"):
            machine.log(f"fixture {fx['name']}: {summary}")
            ok = r["status"] == exp["status"] and r["category"] == exp.get("category")
            for kind in exp.get("warnings", []):
                ok = ok and any(kind in (w["kind"], w.get("signature")) for w in r["warnings"])
            if exp["status"] == "pass":
                ok = ok and not r["warnings"]
            for dest in exp.get("denied", []):
                ok = ok and dest in [d["dest"] for d in r["dbusDenials"]]
            # `parity`: denials Flatpak's proxy makes too (information);
            # `narrower`: denials it would not make (the WARN)
            for key, want in (("parity", True), ("narrower", False)):
                for dest in exp.get(key, []):
                    ok = ok and any(
                        d["dest"] == dest and (d.get("flatpak") == "refuses") == want
                        for d in r["dbusDenials"]
                    )
            for key in ("cause", "attempts"):
                if key in exp:
                    ok = ok and r[key] == exp[key]
            if exp.get("shell"):
                ok = ok and (r["window"] or {}).get("shell") == exp["shell"]
            if not ok:
                failures.append(f"{fx['name']}: expected {exp}, got {summary}")
    with subtest("the image provides a desktop's keyring, NetworkManager and camera"):
        # run_job leaves the VM off; the checks need a booted session
        boot()
        missing = desktop_environment()
        machine.crash()
        for m in missing:
            machine.log(f"environment: {m}")
        failures += missing
    check(
        not failures,
        "fixtures with the wrong verdict, or what the image lacks:\n" + "\n".join(failures),
    )
