# SPDX-License-Identifier: GPL-3.0-or-later
#
# Process table of a Chromium/Electron app for vm-zypak (run as root in the
# VM): every process whose /proc/<pid>/exe contains argv[1], with its
# Chromium process type, seccomp state, namespaces, network interfaces,
# /.flatpak-info and a few environment facts. Prints one JSON list.
#
#   zypakinspect.py <exe substring> <home>

import json
import os
import sys

want = sys.argv[1]
home = sys.argv[2]


def read(path, mode="r"):
    try:
        with open(path, mode) as f:
            return f.read()
    except OSError:
        return None


out = []
for pid in sorted((p for p in os.listdir("/proc") if p.isdigit()), key=int):
    try:
        exe = os.readlink(f"/proc/{pid}/exe")
    except OSError:
        continue
    if want not in exe:
        continue
    raw = read(f"/proc/{pid}/cmdline", "rb") or b""
    args = [a.decode("utf-8", "replace") for a in raw.split(b"\0") if a]
    # Chromium's process title may be one string with spaces (setproctitle)
    words = " ".join(args).split()
    ptype = "browser"
    for a in words:
        if a.startswith("--type="):
            ptype = a.split("=", 1)[1]
            break
    if ptype == "utility":
        for a in words:
            if a.startswith("--utility-sub-type="):
                ptype = "utility:" + a.split("=", 1)[1].rsplit(".", 1)[-1]
                break
    status = {}
    for ln in (read(f"/proc/{pid}/status") or "").splitlines():
        k, _, v = ln.partition(":")
        status[k] = v.strip()
    ns = {}
    for n in ("pid", "net", "mnt", "user", "ipc"):
        try:
            ns[n] = os.readlink(f"/proc/{pid}/ns/{n}")
        except OSError:
            ns[n] = None
    info = read(f"/proc/{pid}/root/.flatpak-info") or ""
    netdev = None
    dev = read(f"/proc/{pid}/net/dev")
    if dev is not None:
        netdev = sorted(ln.split(":", 1)[0].strip() for ln in dev.splitlines()[2:] if ":" in ln)
    env = read(f"/proc/{pid}/environ", "rb") or b""
    envnames = sorted(
        {e.split(b"=", 1)[0].decode("utf-8", "replace") for e in env.split(b"\0") if e}
    )
    app = None
    for ln in info.splitlines():
        if ln.startswith("name="):
            app = ln.split("=", 1)[1]
            break
    out.append(
        {
            "pid": int(pid),
            "ppid": int(status.get("PPid", "0") or 0),
            "type": ptype,
            "exe": exe,
            "noSandboxArg": "--no-sandbox" in words,
            "enableSandboxArg": "--enable-sandbox" in words,
            "args": [a[:120] for a in args[:12]],
            "seccomp": status.get("Seccomp"),
            "filters": status.get("Seccomp_filters"),
            "noNewPrivs": status.get("NoNewPrivs"),
            "capEff": status.get("CapEff"),
            "nspid": (status.get("NSpid") or "").split(),
            "ns": ns,
            "netdev": netdev,
            "app": app,
            "sandboxInfo": "sandbox=true" in info,
            "flatnixInfo": "flatnix-version=" in info,
            "varApp": os.path.exists(f"/proc/{pid}/root{home}/.var/app"),
            "electronDisableSandbox": "ELECTRON_DISABLE_SANDBOX" in envnames,
            "zypakEnv": [n for n in envnames if n.startswith(("ZYPAK_", "SBX_"))],
        }
    )
print(json.dumps(out))
