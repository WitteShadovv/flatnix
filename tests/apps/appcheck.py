# SPDX-License-Identifier: GPL-3.0-or-later
"""Guest side of the app matrix: what the processes of one app's systemd
unit look like from outside their sandbox. Runs as root in the test VM
(the store is shared with the host, so no copy is needed) and prints JSON.

  appcheck.py CGROUP_DIR... --home DIR --canary REL... --host-bus PATH
              --host-wayland PATH --wl-dir DIR --ref-pid PID

For every process below the cgroups: comm, exe, whether its root has a
/.flatpak-info (and the app ID in it), the seccomp and privilege fields of
/proc/PID/status, its namespaces, the session bus and Wayland socket it
would use (compared with the host's by device and inode), and which home
canaries it can see."""

import argparse
import configparser
import json
import os
from typing import Any

STATUS_KEYS = ("State", "Seccomp", "Seccomp_filters", "NoNewPrivs", "CapEff", "CapPrm", "CapBnd")
NAMESPACES = ("user", "mnt", "pid", "net", "ipc", "uts", "cgroup")


def pids_of(cgroups: list[str]) -> list[int]:
    pids: set[int] = set()
    for cg in cgroups:
        for root, _dirs, files in os.walk(cg):
            if "cgroup.procs" in files:
                try:
                    with open(os.path.join(root, "cgroup.procs")) as f:
                        pids.update(int(x) for x in f.read().split())
                except OSError:
                    pass
    return sorted(pids)


def read(path: str, mode: str = "r") -> Any:
    try:
        with open(path, mode) as f:
            return f.read()
    except OSError:
        return None


def ident(path: str) -> str | None:
    try:
        st = os.stat(path)
    except OSError:
        return None
    return f"{st.st_dev}:{st.st_ino}"


def ns_of(pid: int) -> dict[str, str | None]:
    out: dict[str, str | None] = {}
    for ns in NAMESPACES:
        try:
            out[ns] = os.readlink(f"/proc/{pid}/ns/{ns}")
        except OSError:
            out[ns] = None
    return out


def environ(pid: int) -> dict[str, str]:
    raw = read(f"/proc/{pid}/environ", "rb") or b""
    env = {}
    for item in raw.split(b"\0"):
        k, sep, v = item.partition(b"=")
        if sep:
            env[k.decode(errors="replace")] = v.decode(errors="replace")
    return env


def bus_path(address: str | None) -> str | None:
    if not address:
        return None
    for part in address.split(";")[0].split(":", 1)[-1].split(","):
        if part.startswith("path="):
            return part[5:]
    return None


def gone(status: str, exe: str | None, info_text: str | None) -> bool:
    """The process exited while it was read: a zombie, or neither its
    executable nor its root readable any more (root reads both of a live
    process). Nothing to judge, and never a process outside the sandbox."""
    state = next((ln for ln in status.splitlines() if ln.startswith("State:")), "")
    return state.split(":", 1)[-1].strip().startswith("Z") or (exe is None and info_text is None)


def inspect(pid: int, args: argparse.Namespace, wl_ids: set[str]) -> dict[str, Any] | None:
    status = read(f"/proc/{pid}/status")
    if status is None:
        return None
    fields = {}
    for line in status.splitlines():
        k, _, v = line.partition(":")
        if k in STATUS_KEYS:
            fields[k] = v.strip()
    root = f"/proc/{pid}/root"
    info_text = read(f"{root}/.flatpak-info")
    app_id = None
    if info_text is not None:
        cp = configparser.ConfigParser(interpolation=None, strict=False)
        try:
            cp.read_string(info_text)
            app_id = cp.get("Application", "name", fallback=None)
        except configparser.Error:
            app_id = "(unparsable)"
    try:
        exe = os.readlink(f"/proc/{pid}/exe")
    except OSError:
        exe = None
    if gone(status, exe, info_text):
        return None
    cmdline = (read(f"/proc/{pid}/cmdline", "rb") or b"").split(b"\0")
    env = environ(pid)
    p: dict[str, Any] = {
        "pid": pid,
        "comm": (read(f"/proc/{pid}/comm") or "").strip(),
        "exe": exe,
        "argv0": cmdline[0].decode(errors="replace") if cmdline else None,
        "sandboxed": info_text is not None,
        "flatpakInfoAppId": app_id,
        "status": fields,
        "ns": ns_of(pid),
    }
    if info_text is None:
        return p
    rt = env.get("XDG_RUNTIME_DIR", f"/run/user/{os.stat(args.home).st_uid}")
    # the session bus the process would connect to
    address = env.get("DBUS_SESSION_BUS_ADDRESS")
    bp = bus_path(address)
    p["bus"] = {"address": address, "inside": ident(f"{root}{bp}") if bp else None}
    # the Wayland socket
    wl = env.get("WAYLAND_DISPLAY")
    if wl:
        wl_path = wl if wl.startswith("/") else f"{rt}/{wl}"
        wid = ident(f"{root}{wl_path}")
        p["wayland"] = {"display": wl, "inside": wid, "securityContext": wid in wl_ids}
    # An environment without them (Chromium writes its process title over
    # it): the sockets at their standard paths in the process's root,
    # marked `guessed`.
    for path in () if address else ("/run/flatpak/bus", f"{rt}/bus"):
        if ident(f"{root}{path}"):
            p["bus"] = {
                "address": f"unix:path={path}",
                "inside": ident(f"{root}{path}"),
                "guessed": True,
            }
            break
    if not wl:
        try:
            names = sorted(os.listdir(f"{root}{rt}"))
        except OSError:
            names = []
        for name in names:
            if name.startswith("wayland-") and not name.endswith(".lock"):
                wid = ident(f"{root}{rt}/{name}")
                p["wayland"] = {
                    "display": name,
                    "inside": wid,
                    "securityContext": wid in wl_ids,
                    "guessed": True,
                }
                break
    p["x11"] = "DISPLAY" in env
    p["canaries"] = {
        rel: os.path.lexists(f"{root}{args.home}/{rel}")
        and read(f"{root}{args.home}/{rel}") is not None
        for rel in args.canary
    }
    return p


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("cgroups", nargs="*")
    ap.add_argument("--home", required=True)
    ap.add_argument("--canary", action="append", default=[])
    ap.add_argument("--host-bus", required=True)
    ap.add_argument("--host-wayland", required=True)
    ap.add_argument("--wl-dir", required=True)
    ap.add_argument("--ref-pid", type=int, required=True)
    args = ap.parse_args()
    wl_ids = set()
    if os.path.isdir(args.wl_dir):
        for name in os.listdir(args.wl_dir):
            i = ident(os.path.join(args.wl_dir, name))
            if i:
                wl_ids.add(i)
    procs = [p for p in (inspect(pid, args, wl_ids) for pid in pids_of(args.cgroups)) if p]
    print(
        json.dumps(
            {
                "procs": procs,
                "ref": {"ns": ns_of(args.ref_pid)},
                "hostBus": ident(args.host_bus),
                "hostWayland": ident(args.host_wayland),
            }
        )
    )


if __name__ == "__main__":
    main()
