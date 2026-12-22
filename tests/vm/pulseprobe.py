# SPDX-License-Identifier: GPL-3.0-or-later
"""vm-sockets: what pipewire-pulse makes of a client of the PulseAudio socket
whose root is the sandbox's, has no /.flatpak-info, or has a forged one
(docs/apps.md "Firefox-based browsers", docs/security-tradeoffs.md 1.1).

Runs inside a sandbox: pulseprobe.py MODE NAME SINK [HOLD]

MODE is `genuine` (connect from the sandbox's own root), `claim` (the same,
declaring itself a sound manager with media.category=Manager in its client
properties, as some Flathub apps do through PULSE_PROP_media.category),
`hidden` (unshare a
user namespace, chroot into an empty directory under $XDG_RUNTIME_DIR) or
`forged` (the same, with a forged .flatpak-info claiming another app ID and
devices=all). The chrooted process keeps its working directory at
/run/flatpak/pulse, outside the new root, and connects to the relative path
`native`: the socket stays reachable without any mount.

The connecting child speaks the minimal PulseAudio native protocol: AUTH,
SET_CLIENT_NAME (pipewire-pulse creates its PipeWire client only then, with
application.name=NAME), SET_SINK_MUTE on SINK (management access: needs
write permission on the sink's node) and a record stream from SINK's monitor
(how much audio arrives). It prints one line `PROBE <json>` and keeps the
connection open for HOLD seconds, so that the host can inspect the client.

`pulseprobe.py control NAME SINK SINK_INPUT` (apps.<name>.audio =
"playback-only", docs/security-tradeoffs.md 6.7) connects from the
sandbox's own root, claims every property that could widen its access
(media.category=Manager, unrestricted access, a Flatpak client), and tries
the commands pactl has no verb for: KILL_SINK_INPUT on another app's
stream SINK_INPUT, and SET_DEFAULT_SINK to SINK. It prints one line
`PROBE <json>` with each answer.

`pulseprobe.py remote NAME PATH [HOLD]` (the same server) listens on the
socket file PATH and on PATH-manager, connects from the sandbox's own root
and names PATH as the PipeWire server in its client properties, with the
manager intention. It prints one line `PROBE <json>` with how many
connections arrived on either socket within a few seconds (the server must
connect to PipeWire's own socket, never to one the client names) and keeps
its client for HOLD seconds, so that the host can inspect it.
"""

import errno
import json
import os
import select
import socket
import struct
import sys
import time

CMD_ERROR, CMD_REPLY = 0, 2
CMD_CREATE_RECORD_STREAM, CMD_DELETE_RECORD_STREAM = 5, 6
CMD_AUTH, CMD_SET_CLIENT_NAME = 8, 9
CMD_SET_SINK_MUTE = 39
CMD_SET_DEFAULT_SINK, CMD_KILL_SINK_INPUT = 44, 49
CLAIMS = {
    "media.category": "Manager",
    "pipewire.client.access": "unrestricted",
    "pipewire.access": "unrestricted",
    "pipewire.sec.flatpak": "true",
    "flatnix.audio": "full",
}
VERSION = 13  # proplists, no shared memory
INVALID = 0xFFFFFFFF
PULSE_DIR = "/run/flatpak/pulse"
FORGED_INFO = (
    "[Application]\nname=org.flatnix.Forged\n\n[Context]\ndevices=all;\nsockets=pulseaudio;\n"
)


def u32(v: int) -> bytes:
    return b"L" + struct.pack(">I", v)


def string(v: str | None) -> bytes:
    return b"N" if v is None else b"t" + v.encode() + b"\0"


def boolean(v: bool) -> bytes:
    return b"1" if v else b"0"


def arbitrary(data: bytes) -> bytes:
    return b"x" + struct.pack(">I", len(data)) + data


def proplist(props: dict[str, str]) -> bytes:
    out = b"P"
    for k, v in props.items():
        data = v.encode() + b"\0"
        out += string(k) + u32(len(data)) + arbitrary(data)
    return out + string(None)


class Pulse:
    def __init__(self, sock: socket.socket) -> None:
        self.sock = sock
        self.tag = 0
        self.data: dict[int, int] = {}  # record channel -> bytes received

    def _recv_exact(self, n: int, deadline: float) -> bytes:
        buf = b""
        while len(buf) < n:
            left = deadline - time.monotonic()
            if left <= 0 or not select.select([self.sock], [], [], left)[0]:
                raise TimeoutError("no answer from the server")
            chunk = self.sock.recv(n - len(buf))
            if not chunk:
                raise ConnectionError("server closed the connection")
            buf += chunk
        return buf

    def packet(self, deadline: float) -> tuple[int, bytes]:
        length, channel, _hi, _lo, _flags = struct.unpack(">IIIII", self._recv_exact(20, deadline))
        return channel, self._recv_exact(length, deadline)

    def request(self, cmd: int, args: bytes, timeout: float = 20.0) -> tuple[int, bytes]:
        """Send a command; (reply command, rest of the reply) for its tag."""
        self.tag += 1
        tag = self.tag
        payload = u32(cmd) + u32(tag) + args
        self.sock.sendall(struct.pack(">IIIII", len(payload), INVALID, 0, 0, 0) + payload)
        deadline = time.monotonic() + timeout
        while True:
            channel, body = self.packet(deadline)
            if channel != INVALID:
                self.data[channel] = self.data.get(channel, 0) + len(body)
                continue
            if len(body) < 10 or body[0:1] != b"L" or body[5:6] != b"L":
                continue
            rcmd, rtag = struct.unpack(">I", body[1:5])[0], struct.unpack(">I", body[6:10])[0]
            if rtag == tag and rcmd in (CMD_REPLY, CMD_ERROR):
                return rcmd, body[10:]

    def collect(self, channel: int, seconds: float) -> int:
        deadline = time.monotonic() + seconds
        try:
            while time.monotonic() < deadline:
                ch, body = self.packet(deadline)
                if ch != INVALID:
                    self.data[ch] = self.data.get(ch, 0) + len(body)
        except TimeoutError:
            pass
        return self.data.get(channel, 0)


def answer(rcmd: int, rest: bytes) -> str:
    if rcmd == CMD_REPLY:
        return "ok"
    code = struct.unpack(">I", rest[1:5])[0] if len(rest) >= 5 and rest[0:1] == b"L" else -1
    return f"error {code}"


def first_u32(rest: bytes) -> int | None:
    return struct.unpack(">I", rest[1:5])[0] if len(rest) >= 5 and rest[0:1] == b"L" else None


def errname(e: OSError) -> str:
    return errno.errorcode.get(e.errno or 0, str(e.errno))


def setup_root(mode: str, facts: dict) -> str:
    """In the child: enter the requested root; the socket's path from there."""
    if mode in ("genuine", "claim"):
        return f"{PULSE_DIR}/native"
    root = os.path.join(os.environ["XDG_RUNTIME_DIR"], f"pulseprobe-{mode}-{os.getpid()}")
    os.mkdir(root, 0o700)
    if mode == "forged":
        with open(os.path.join(root, ".flatpak-info"), "w") as f:
            f.write(FORGED_INFO)
    uid, gid = os.getuid(), os.getgid()
    try:
        os.unshare(os.CLONE_NEWUSER)
    except OSError as e:
        facts["stage"] = "unshare"
        facts["error"] = errname(e)
        raise
    for name, value in (
        ("setgroups", "deny"),
        ("uid_map", f"0 {uid} 1"),
        ("gid_map", f"0 {gid} 1"),
    ):
        with open(f"/proc/self/{name}", "w") as f:
            f.write(value)
    os.chdir(PULSE_DIR)
    try:
        os.chroot(root)
    except OSError as e:
        facts["stage"] = "chroot"
        facts["error"] = errname(e)
        raise
    facts["flatpak_info_in_root"] = os.path.exists("/.flatpak-info")
    # the working directory stays outside the new root
    return "native"


def child(mode: str, name: str, sink: str, hold: float, out_fd: int) -> None:
    facts: dict = {"mode": mode}
    sock = None
    try:
        path = setup_root(mode, facts)
        facts["stage"] = "connect"
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.connect(path)
        pa = Pulse(sock)
        facts["stage"] = "auth"
        rcmd, rest = pa.request(CMD_AUTH, u32(VERSION) + arbitrary(bytes(256)))
        facts["auth"] = answer(rcmd, rest)
        facts["stage"] = "set_client_name"
        props = {"application.name": name}
        if mode == "claim":
            props["media.category"] = "Manager"
        rcmd, rest = pa.request(CMD_SET_CLIENT_NAME, proplist(props))
        facts["client_name"] = answer(rcmd, rest)
        facts["client_index"] = first_u32(rest) if rcmd == CMD_REPLY else None
        facts["stage"] = "set_sink_mute"
        rcmd, rest = pa.request(CMD_SET_SINK_MUTE, u32(INVALID) + string(sink) + boolean(True))
        facts["set_sink_mute"] = answer(rcmd, rest)
        facts["stage"] = "record"
        args = (
            b"a"
            + bytes([3, 2])
            + struct.pack(">I", 48000)  # s16le, 2 channels, 48 kHz
            + b"m"
            + bytes([2, 1, 2])  # front-left, front-right
            + u32(INVALID)
            + string(f"{sink}.monitor")
            + u32(INVALID)
            + boolean(False)
            + u32(INVALID)  # maxlength, corked, fragsize
            + boolean(False) * 7  # no_remap ... variable_rate
            + boolean(False)
            + boolean(False)  # peak_detect, adjust_latency
            + proplist({"media.name": f"{name} record"})
            + u32(INVALID)
        )
        rcmd, rest = pa.request(CMD_CREATE_RECORD_STREAM, args)
        facts["record_stream"] = answer(rcmd, rest)
        channel = first_u32(rest) if rcmd == CMD_REPLY else None
        if channel is not None:
            facts["record_bytes"] = pa.collect(channel, 5.0)
            pa.request(CMD_DELETE_RECORD_STREAM, u32(channel))
        facts["stage"] = "done"
    except Exception as e:  # reported to the host, which decides
        facts["exception"] = f"{type(e).__name__}: {e}"
    os.write(out_fd, (json.dumps(facts, sort_keys=True) + "\n").encode())
    os.close(out_fd)
    if sock is not None and facts.get("stage") == "done":
        time.sleep(hold)  # keep the client for the host to inspect


def control(name: str, sink: str, sink_input: int) -> dict:
    facts: dict = {"mode": "control"}
    try:
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.connect(f"{PULSE_DIR}/native")
        pa = Pulse(sock)
        facts["auth"] = answer(*pa.request(CMD_AUTH, u32(VERSION) + arbitrary(bytes(256))))
        facts["client_name"] = answer(
            *pa.request(CMD_SET_CLIENT_NAME, proplist({"application.name": name, **CLAIMS}))
        )
        facts["kill_sink_input"] = answer(*pa.request(CMD_KILL_SINK_INPUT, u32(sink_input)))
        facts["set_default_sink"] = answer(*pa.request(CMD_SET_DEFAULT_SINK, string(sink)))
        sock.close()
    except Exception as e:  # reported to the host, which decides
        facts["exception"] = f"{type(e).__name__}: {e}"
    return facts


def remote(name: str, path: str, hold: float) -> None:
    facts: dict = {"mode": "remote", "connections": 0}
    listeners = []
    sock = None
    try:
        for p in (path, f"{path}-manager"):
            if os.path.exists(p):
                os.unlink(p)
            lst = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            lst.bind(p)
            lst.listen(4)
            lst.setblocking(False)
            listeners.append(lst)
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.connect(f"{PULSE_DIR}/native")
        pa = Pulse(sock)
        facts["auth"] = answer(*pa.request(CMD_AUTH, u32(VERSION) + arbitrary(bytes(256))))
        props = {"application.name": name, "remote.name": path, "remote.intention": "manager"}
        try:
            facts["client_name"] = answer(
                *pa.request(CMD_SET_CLIENT_NAME, proplist(props), timeout=8.0)
            )
        except TimeoutError:
            facts["client_name"] = "timeout"
        deadline = time.monotonic() + 3.0
        while (left := deadline - time.monotonic()) > 0:
            ready = select.select(listeners, [], [], left)[0]
            for lst in ready:
                conn, _ = lst.accept()
                facts["connections"] += 1
                conn.close()
        facts["stage"] = "done"
    except Exception as e:  # reported to the host, which decides
        facts["exception"] = f"{type(e).__name__}: {e}"
    print("PROBE " + json.dumps(facts, sort_keys=True), flush=True)
    if sock is not None and facts.get("stage") == "done":
        time.sleep(hold)  # keep the client for the host to inspect


def main() -> int:
    mode, name, sink = sys.argv[1], sys.argv[2], sys.argv[3]
    if mode == "remote":
        remote(name, sink, float(sys.argv[4]) if len(sys.argv) > 4 else 0.0)
        return 0
    if mode == "control":
        report = control(name, sink, int(sys.argv[4]))
        print("PROBE " + json.dumps(report, sort_keys=True), flush=True)
        return 0
    hold = float(sys.argv[4]) if len(sys.argv) > 4 else 60.0
    if mode not in ("genuine", "claim", "hidden", "forged"):
        print(f"unknown mode {mode}", file=sys.stderr)
        return 2
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        try:
            child(mode, name, sink, hold, w)
        finally:
            os._exit(0)
    os.close(w)
    line = b""
    while not line.endswith(b"\n"):
        chunk = os.read(r, 4096)
        if not chunk:
            break
        line += chunk
    print(
        "PROBE " + (line.decode().strip() or json.dumps({"mode": mode, "exception": "no report"})),
        flush=True,
    )
    os.waitpid(pid, 0)
    return 0


if __name__ == "__main__":
    sys.exit(main())
