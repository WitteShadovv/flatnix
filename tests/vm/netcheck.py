# SPDX-License-Identifier: GPL-3.0-or-later
"""vm-network: network checks from inside a sandbox (and on the host, as a
control). Every command prints one JSON line.

    netcheck.py tcp HOST PORT         TCP connect: "OK" or the errno name
    netcheck.py abstract NAME         connect to the abstract socket @NAME
    netcheck.py resolve NAME          IPv4 addresses of NAME (getaddrinfo)
    netcheck.py listen PORT SECONDS   listen on 0.0.0.0:PORT, then wait
"""

import errno
import json
import socket
import sys
import time


def out(**kw):
    print(json.dumps(kw), flush=True)


def ename(e):
    return errno.errorcode.get(e, str(e)) if e else "OK"


def tcp(host, port):
    s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    s.settimeout(5)
    try:
        s.connect((host, int(port)))
        return 0
    except TimeoutError:
        return errno.ETIMEDOUT
    except OSError as e:
        return e.errno
    finally:
        s.close()


def abstract(name):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.connect("\0" + name)
        return 0
    except OSError as e:
        return e.errno
    finally:
        s.close()


def resolve(name):
    try:
        infos = socket.getaddrinfo(name, None, socket.AF_INET, socket.SOCK_STREAM)
        return sorted({i[4][0] for i in infos}), None
    except socket.gaierror as e:
        return [], str(e)


def main():
    cmd, args = sys.argv[1], sys.argv[2:]
    if cmd == "tcp":
        out(host=args[0], port=int(args[1]), result=ename(tcp(args[0], args[1])))
    elif cmd == "abstract":
        out(name=args[0], result=ename(abstract(args[0])))
    elif cmd == "resolve":
        addrs, err = resolve(args[0])
        out(name=args[0], addrs=addrs, error=err)
    elif cmd == "listen":
        s = socket.socket()
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind(("0.0.0.0", int(args[0])))
        s.listen(4)
        out(listening=int(args[0]))
        time.sleep(float(args[1]))  # sleep-ok: keeps the listener up for the host's check
    else:
        sys.exit(f"unknown command {cmd}")


if __name__ == "__main__":
    main()
