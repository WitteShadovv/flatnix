# SPDX-License-Identifier: GPL-3.0-or-later
#
# vm-spawn test client: issues raw org.freedesktop.portal.Flatpak.Spawn
# calls (with fd lists and options) from inside a flatnix sandbox, follows
# SpawnStarted/SpawnExited, can send SpawnSignal, and prints one JSON
# report. The payload's stdout/stderr come back through a pipe passed in
# the Spawn fd map.
#
# Usage: spawnclient.py '<json spec>' | @<file with the json spec>
#   spec: {
#     "argv": [...], "cwd": "/", "env": {...}, "flags": int,
#     "sandbox_flags": int, "unset_env": [...],
#     "expose": [{"path": p, "rw": bool, "opath": bool}],   # sandbox-expose-fd[-ro]
#     "usr_fd": {"path": p, "opath": bool},   # option usr-fd (relaunch; pressure-vessel)
#     "app_fd": {"path": p, "opath": bool},   # option app-fd (relaunch)
#     "count": n,                  # n identical calls
#     "gap": seconds,              # pause between them
#     "signal": {"sig": n, "pg": bool, "when": "ready"|"started"},
#     "kill_after": seconds,       # SpawnSignal(SIGKILL) to whatever still runs
#     "kill_when_ready": n,        # the same, once n calls printed READY and
#                                  # every other call has exited (or 3 s
#                                  # before the timeout, whichever is first)
#     "timeout": seconds,
#     "caller_env": {...},         # set in this process (the caller) first
#     "split_stderr": bool,        # payload stderr to its own pipe ("stderr")
#     "version": bool,             # Properties.Get(version) first
#     "update_monitor": bool,      # CreateUpdateMonitor first
#     "raw_signal": [pid, sig]     # SpawnSignal for any pid first
#   }
# Without "argv" no Spawn call is made. The answers of the single calls
# are in the report's "extra": {"ok": unpacked reply, "error": message}.
import json
import os
import signal
import sys
import time

from gi.repository import Gio, GLib

NAME = "org.freedesktop.portal.Flatpak"
PATH = "/org/freedesktop/portal/Flatpak"


def main() -> None:
    arg = sys.argv[1]
    if arg.startswith("@"):
        with open(arg[1:]) as f:
            arg = f.read()
    spec = json.loads(arg)
    # the caller's own environment (e.g. a forged FLATNIX_INSTANCE_ID): the
    # portal must identify the caller by its connection, not by this
    os.environ.update(spec.get("caller_env", {}))
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    loop = GLib.MainLoop()
    started: dict[int, int] = {}
    started_cmd: dict[int, str] = {}
    exited: dict[int, int] = {}
    out: dict[int, bytes] = {}
    err: dict[int, bytes] = {}
    calls: list[dict] = []
    deadline = time.time() + spec.get("timeout", 60)

    def on_signal(_c, _s, _p, _i, name, params):
        v = params.unpack()
        if name == "SpawnStarted":
            started[v[0]] = v[1]
            try:
                with open(f"/proc/{v[1]}/cmdline", "rb") as f:
                    started_cmd[v[0]] = f.read().replace(b"\0", b" ").decode(errors="replace")
            except OSError as ex:
                started_cmd[v[0]] = f"ERR {ex}"
        elif name == "SpawnExited":
            exited[v[0]] = v[1]

    bus.signal_subscribe(NAME, NAME, None, PATH, None, Gio.DBusSignalFlags.NONE, on_signal)

    def bytestring(s: str) -> bytes:
        return s.encode() + b"\0"

    def single(iface: str, method: str, params: GLib.Variant, rtype: str | None) -> dict:
        try:
            r = bus.call_sync(
                NAME,
                PATH,
                iface,
                method,
                params,
                GLib.VariantType(rtype) if rtype else None,
                Gio.DBusCallFlags.NONE,
                10000,
                None,
            )
            return {"ok": r.unpack() if r is not None else None, "error": None}
        except GLib.Error as ex:
            return {"ok": None, "error": ex.message}

    extra: dict[str, dict] = {}
    if spec.get("version"):
        extra["version"] = single(
            "org.freedesktop.DBus.Properties", "Get", GLib.Variant("(ss)", (NAME, "version")), "(v)"
        )
    if spec.get("update_monitor"):
        extra["update_monitor"] = single(
            NAME, "CreateUpdateMonitor", GLib.Variant("(a{sv})", ({},)), "(o)"
        )
    if spec.get("raw_signal"):
        pid, sig = spec["raw_signal"]
        extra["raw_signal"] = single(
            NAME, "SpawnSignal", GLib.Variant("(uub)", (pid, sig, False)), None
        )

    for n in range(spec.get("count", 1) if "argv" in spec else 0):
        if n and spec.get("gap"):
            # let the previous sub-instance register (instance record)
            t_end = time.time() + spec["gap"]
            while time.time() < t_end:
                GLib.MainContext.default().iteration(False)
                time.sleep(0.05)
        fdlist = Gio.UnixFDList.new()
        r, w = os.pipe()
        # flatpak-portal accepts each handle once: stdout and stderr get one each
        h_out = fdlist.append(w)
        opened = [w]
        er = None
        if spec.get("split_stderr"):
            er, ew = os.pipe()
            h_err = fdlist.append(ew)
            opened.append(ew)
        else:
            h_err = fdlist.append(w)
        options: dict[str, GLib.Variant] = {}
        if spec.get("sandbox_flags"):
            options["sandbox-flags"] = GLib.Variant("u", spec["sandbox_flags"])
        if spec.get("unset_env"):
            options["unset-env"] = GLib.Variant("as", spec["unset_env"])
        rw_h: list[int] = []
        ro_h: list[int] = []
        expose_errors = []
        for e in spec.get("expose", []):
            try:
                fd = os.open(e["path"], os.O_PATH if e.get("opath", True) else os.O_RDONLY)
            except OSError as ex:
                expose_errors.append(f"{e['path']}: {ex}")
                continue
            opened.append(fd)
            (rw_h if e.get("rw") else ro_h).append(fdlist.append(fd))
        for key in ("usr_fd", "app_fd"):
            e = spec.get(key)
            if not e:
                continue
            # as pressure-vessel's path_to_handle: O_PATH|O_NOFOLLOW
            fl = (
                (os.O_PATH | os.O_NOFOLLOW)
                if e.get("opath", True)
                else (os.O_RDONLY | os.O_DIRECTORY)
            )
            try:
                fd = os.open(e["path"], fl)
            except OSError as ex:
                expose_errors.append(f"{e['path']}: {ex}")
                continue
            opened.append(fd)
            options[key.replace("_", "-")] = GLib.Variant("h", fdlist.append(fd))
        if rw_h:
            options["sandbox-expose-fd"] = GLib.Variant("ah", rw_h)
        if ro_h:
            options["sandbox-expose-fd-ro"] = GLib.Variant("ah", ro_h)
        params = GLib.Variant(
            "(ayaaya{uh}a{ss}ua{sv})",
            (
                bytestring(spec.get("cwd", "/")),
                [bytestring(a) for a in spec["argv"]],
                {1: h_out, 2: h_err},
                spec.get("env", {}),
                spec.get("flags", 0),
                options,
            ),
        )
        call = {
            "error": None,
            "pid": None,
            "expose_errors": expose_errors,
            "status": None,
            "relpid": None,
            "output": "",
            "probe": None,
            "relpid_cmdline": None,
        }
        try:
            res, _fds = bus.call_with_unix_fd_list_sync(
                NAME,
                PATH,
                NAME,
                "Spawn",
                params,
                GLib.VariantType("(u)"),
                Gio.DBusCallFlags.NONE,
                30000,
                fdlist,
                None,
            )
            call["pid"] = res.unpack()[0]
        except GLib.Error as ex:
            call["error"] = ex.message
        for fd in opened:
            os.close(fd)
        if call["pid"] is not None:
            pid = call["pid"]
            out[pid] = b""
            err[pid] = b""
            for rfd, sink in ((r, out), (er, err)):
                if rfd is None:
                    continue
                os.set_blocking(rfd, False)

                def reader(fd, _cond, pid=pid, sink=sink):
                    try:
                        data = os.read(fd, 65536)
                    except BlockingIOError:
                        return True
                    if not data:
                        os.close(fd)
                        return False
                    sink[pid] += data
                    return True

                GLib.io_add_watch(
                    rfd, GLib.PRIORITY_DEFAULT, GLib.IOCondition.IN | GLib.IOCondition.HUP, reader
                )
        else:
            os.close(r)
            if er is not None:
                os.close(er)
        calls.append(call)

    signalled: set[int] = set()
    killed = False
    t_start = time.time()

    def tick():
        nonlocal killed
        pids = [c["pid"] for c in calls if c["pid"] is not None]
        sig = spec.get("signal")
        if sig:
            for p in pids:
                if p in signalled or p in exited:
                    continue
                ready = (sig.get("when") == "started" and p in started) or (
                    sig.get("when", "ready") == "ready" and b"READY" in out.get(p, b"")
                )
                if ready:
                    bus.call_sync(
                        NAME,
                        PATH,
                        NAME,
                        "SpawnSignal",
                        GLib.Variant("(uub)", (p, sig["sig"], sig.get("pg", False))),
                        None,
                        Gio.DBusCallFlags.NONE,
                        10000,
                        None,
                    )
                    signalled.add(p)
        ka = spec.get("kill_after")
        kwr = spec.get("kill_when_ready")
        due = ka is not None and time.time() - t_start > ka
        if kwr is not None:
            ready = [p for p in pids if b"READY" in out.get(p, b"")]
            others_done = all(p in exited for p in pids if p not in ready)
            due = due or (len(ready) >= kwr and others_done) or time.time() > deadline - 3
        if due and not killed:
            killed = True
            for p in pids:
                if p not in exited:
                    bus.call_sync(
                        NAME,
                        PATH,
                        NAME,
                        "SpawnSignal",
                        GLib.Variant("(uub)", (p, signal.SIGKILL, True)),
                        None,
                        Gio.DBusCallFlags.NONE,
                        10000,
                        None,
                    )
        if all(p in exited for p in pids) or time.time() > deadline:
            # let the pipes drain
            GLib.timeout_add(300, loop.quit)
            return False
        return True

    GLib.timeout_add(100, tick)
    loop.run()

    report = []
    for c in calls:
        p = c["pid"]
        entry = dict(c)
        if p is not None:
            entry["status"] = exited.get(p)
            entry["relpid"] = started.get(p)
            text = out.get(p, b"").decode(errors="replace")
            entry["output"] = text
            entry["stderr"] = err.get(p, b"").decode(errors="replace")
            entry["probe"] = None
            for line in text.splitlines():
                if line.startswith("{"):
                    try:
                        entry["probe"] = json.loads(line)
                    except ValueError:
                        pass
                    break
            entry["relpid_cmdline"] = started_cmd.get(p)
        report.append(entry)
    print(json.dumps({"calls": report, "extra": extra, "client_pid": os.getpid()}))


if __name__ == "__main__":
    main()
    # end without Python's own shutdown, which can abort ("gilstate_tss_set")
    # while threads of GLib still run
    sys.stdout.flush()
    sys.stderr.flush()
    os._exit(0)
