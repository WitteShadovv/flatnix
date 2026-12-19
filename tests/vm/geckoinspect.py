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
#
# For vm-compat: run a script in the chrome context of a browser started
# with --marionette (and --remote-allow-system-access), through Marionette
# on 127.0.0.1:<port>. Prints the script's return value as JSON.
#
#   geckoinspect.py marionette <port> <script>

import json
import os
import socket
import sys


def marionette(port, script):
    """Marionette's wire protocol: `<length>:<JSON>` packets; commands are
    [0, id, name, params], replies [1, id, error, result]."""
    sock = socket.create_connection(("127.0.0.1", port), 10)
    sock.settimeout(60)
    buf = b""

    def packet():
        nonlocal buf
        while b":" not in buf:
            chunk = sock.recv(65536)
            if not chunk:
                raise EOFError("marionette closed the connection")
            buf += chunk
        n, _, rest = buf.partition(b":")
        while len(rest) < int(n):
            chunk = sock.recv(65536)
            if not chunk:
                raise EOFError("marionette closed the connection")
            rest += chunk
        buf = rest[int(n) :]
        return json.loads(rest[: int(n)])

    def command(i, name, params):
        data = json.dumps([0, i, name, params]).encode()
        sock.sendall(str(len(data)).encode() + b":" + data)
        reply = packet()
        if reply[2]:
            raise RuntimeError(f"{name}: {reply[2]}")
        return reply[3]

    packet()  # the server's hello
    command(1, "WebDriver:NewSession", {"capabilities": {}})
    command(2, "Marionette:SetContext", {"value": "chrome"})
    res = command(3, "WebDriver:ExecuteScript", {"script": script, "args": []})
    return res.get("value") if isinstance(res, dict) else res


if len(sys.argv) == 4 and sys.argv[1] == "marionette":
    print(json.dumps(marionette(int(sys.argv[2]), sys.argv[3])))
    sys.exit(0)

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
