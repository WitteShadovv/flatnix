# SPDX-License-Identifier: GPL-3.0-or-later
#
# Minimal Chrome DevTools Protocol client for vm-zypak (stdlib only): opens
# the first page target on 127.0.0.1:<port>, navigates it to <url> and prints
# location.href and document.body.innerText. chrome:// pages opened from the
# command line are redirected to the new-tab page, so chrome://sandbox is
# read this way. The page is read every 0.5 s until its text contains
# <until> (default: "adequately sandboxed", the verdict line of
# chrome://sandbox, whichever it is) or <wait> seconds (default 30) pass;
# the last text read is printed either way.
#
#   cdp.py <port> <url> [wait seconds] [until]

import base64
import json
import os
import socket
import struct
import sys
import time
import urllib.request

port = int(sys.argv[1])
url = sys.argv[2]
wait = float(sys.argv[3]) if len(sys.argv) > 3 else 30.0
until = sys.argv[4] if len(sys.argv) > 4 else "adequately sandboxed"

target = None
last = None
for _ in range(60):
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/json/list", timeout=5) as r:
            tabs = json.load(r)
        pages = [t for t in tabs if t.get("type") == "page" and t.get("webSocketDebuggerUrl")]
        if pages:
            target = pages[0]
            break
        last = tabs
    except Exception as e:  # noqa: BLE001
        last = str(e)
    time.sleep(1)
if target is None:
    print(f"cdp: no page target: {last}")
    sys.exit(1)

path = target["webSocketDebuggerUrl"].split(str(port), 1)[1]
s = socket.create_connection(("127.0.0.1", port), timeout=30)
key = base64.b64encode(os.urandom(16)).decode()
s.sendall(
    (
        f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n"
        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    ).encode()
)
hdr = b""
while b"\r\n\r\n" not in hdr:
    c = s.recv(1)
    if not c:
        print("cdp: handshake failed")
        sys.exit(1)
    hdr += c


def send(obj):
    d = json.dumps(obj).encode()
    m = os.urandom(4)
    if len(d) < 126:
        h = b"\x81" + bytes([0x80 | len(d)])
    else:
        h = b"\x81\xfe" + struct.pack(">H", len(d))
    s.sendall(h + m + bytes(b ^ m[i % 4] for i, b in enumerate(d)))


def rx(n):
    b = b""
    while len(b) < n:
        c = s.recv(n - len(b))
        if not c:
            raise EOFError
        b += c
    return b


def recv():
    _b1, b2 = rx(2)
    n = b2 & 0x7F
    if n == 126:
        n = struct.unpack(">H", rx(2))[0]
    elif n == 127:
        n = struct.unpack(">Q", rx(8))[0]
    return json.loads(rx(n))


def call(i, method, params):
    send({"id": i, "method": method, "params": params})
    while True:
        r = recv()
        if r.get("id") == i:
            return r


call(1, "Page.navigate", {"url": url})
deadline = time.monotonic() + wait
i = 2
while True:
    r = call(
        i,
        "Runtime.evaluate",
        {
            "expression": 'location.href + "\\n" + (document.body ? document.body.innerText : "")',
            "returnByValue": True,
        },
    )
    text = r.get("result", {}).get("result", {}).get("value")
    if (isinstance(text, str) and until in text) or time.monotonic() >= deadline:
        break
    i += 1
    time.sleep(0.5)
print(text)
