# SPDX-License-Identifier: GPL-3.0-or-later
#
# Process table of a Gecko browser for vm-userns (run as root in the VM):
# every process whose /proc/<pid>/exe contains argv[1], with its name
# (/proc/<pid>/comm: Gecko names its child processes "Web Content",
# "Isolated Web Co", "WebExtensions", "RDD Process", ...; children of the
# fork server keep its command line), seccomp state, namespaces, the
# identity of its root directory (chroot) and whether /.flatpak-info is
# visible there. Prints one JSON list.
#
#   geckoinspect.py <exe substring>

import json
import os
import sys

want = sys.argv[1]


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
    content = "-contentproc" in args
    kind = args[-1] if content and args else ("forkserver" if "-forkserver" in args else "main")
    comm = (read(f"/proc/{pid}/comm") or "").strip()
    status = {}
    for ln in (read(f"/proc/{pid}/status") or "").splitlines():
        k, _, v = ln.partition(":")
        status[k] = v.strip()
    ns = {}
    for n in ("user", "pid", "net", "ipc", "mnt", "uts"):
        try:
            ns[n] = os.readlink(f"/proc/{pid}/ns/{n}")
        except OSError:
            ns[n] = None
    try:
        st = os.stat(f"/proc/{pid}/root")
        root = [st.st_dev, st.st_ino]
    except OSError:
        root = None
    try:
        root_link = os.readlink(f"/proc/{pid}/root")
    except OSError:
        root_link = None
    info = read(f"/proc/{pid}/root/.flatpak-info")
    app = None
    for ln in (info or "").splitlines():
        if ln.startswith("name="):
            app = ln.split("=", 1)[1]
            break
    out.append(
        {
            "pid": int(pid),
            "ppid": int(status.get("PPid", "0") or 0),
            "kind": kind,
            "comm": comm,
            "content": content,
            "seccomp": status.get("Seccomp"),
            "filters": status.get("Seccomp_filters"),
            "noNewPrivs": status.get("NoNewPrivs"),
            "capEff": status.get("CapEff"),
            "nspid": (status.get("NSpid") or "").split(),
            "ns": ns,
            "root": root,
            "rootLink": root_link,
            "flatpakInfo": info is not None,
            "app": app,
        }
    )
print(json.dumps(out))
