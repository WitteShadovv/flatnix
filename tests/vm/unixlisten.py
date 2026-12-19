# SPDX-License-Identifier: GPL-3.0-or-later
"""Stand-in unix socket listeners for the flatnix VM tests.

    unixlisten.py PATH...

Listens on every PATH (parent directories created, a stale socket
replaced, mode 0666) and accepts and closes connections until killed. The
tests put these where a host service would have its socket (pcscd, cups,
an ssh agent, a display or sound server), so that a sandbox's failure to
connect to that path tests a socket that exists.
"""

import os
import selectors
import socket
import sys


def main() -> int:
    sel = selectors.DefaultSelector()
    for p in sys.argv[1:]:
        os.makedirs(os.path.dirname(p), exist_ok=True)
        if os.path.lexists(p):
            os.unlink(p)
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.bind(p)
        os.chmod(p, 0o666)
        s.listen(16)
        sel.register(s, selectors.EVENT_READ)
    while True:
        for key, _ in sel.select():
            conn, _ = key.fileobj.accept()  # type: ignore[union-attr]
            conn.close()


if __name__ == "__main__":
    sys.exit(main())
