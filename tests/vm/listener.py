# SPDX-License-Identifier: LGPL-2.1-or-later
"""Host-side listener for the network checks: TCP on 127.0.0.1:PORT and an
abstract unix socket NAME. A sandbox that shares the host network namespace
can reach both; one with its own netns (no `shared=network`) reaches neither.

    listener.py PORT NAME
"""

import socket
import sys
import threading


def serve(s):
    while True:
        c, _ = s.accept()
        c.close()


def main():
    port, name = int(sys.argv[1]), sys.argv[2]
    tcp = socket.socket()
    tcp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    tcp.bind(("127.0.0.1", port))
    tcp.listen(16)
    ab = socket.socket(socket.AF_UNIX)
    ab.bind("\0" + name)
    ab.listen(16)
    threading.Thread(target=serve, args=(ab,), daemon=True).start()
    serve(tcp)


if __name__ == "__main__":
    main()
