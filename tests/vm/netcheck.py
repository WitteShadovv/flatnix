# SPDX-License-Identifier: GPL-3.0-or-later
"""vm-network: network checks from inside a sandbox (and on the host, as a
control). Every command prints one JSON line.

    netcheck.py tcp HOST PORT         TCP connect: "OK" or the errno name
                                      (HOST with a colon: IPv6)
    netcheck.py rules                 try to delete a routing rule and to
                                      add one: "OK" or the errno name each
    netcheck.py abstract NAME         connect to the abstract socket @NAME
    netcheck.py resolve NAME          IPv4 addresses of NAME (getaddrinfo)
    netcheck.py listen PORT SECONDS   listen on 0.0.0.0:PORT, then wait
"""

import errno
import json
import socket
import struct
import sys
import time


def out(**kw):
    print(json.dumps(kw), flush=True)


def ename(e):
    return errno.errorcode.get(e, str(e)) if e else "OK"


def tcp(host, port):
    fam = socket.AF_INET6 if ":" in host else socket.AF_INET
    s = socket.socket(fam, socket.SOCK_STREAM)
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


def rule_request(kind, action, dst, dst_len, pref):
    """An RTM_NEWRULE (32) or RTM_DELRULE (33) for an IPv4 rule."""
    table = 254 if action == 1 else 0
    body = struct.pack("BBBBBBBBI", socket.AF_INET, dst_len, 0, 0, table, 0, 0, action, 0)
    body += struct.pack("HH", 8, 1) + socket.inet_aton(dst)  # FRA_DST
    body += struct.pack("HHI", 8, 6, pref)  # FRA_PRIORITY
    flags = 0x1 | 0x4 | (0x400 if kind == 32 else 0)  # REQUEST, ACK, CREATE
    return struct.pack("IHHII", 16 + len(body), kind, flags, 1, 0) + body


def netlink(msg):
    s = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, socket.NETLINK_ROUTE)
    try:
        s.send(msg)
        ack = s.recv(4096)
        (err,) = struct.unpack("i", ack[16:20])
        return -err
    except OSError as e:
        return e.errno
    finally:
        s.close()


def rules():
    # the no-lan rule for 10/8 (prohibit, 101), and a rule that would
    # route everything through main ahead of the others (lookup, 50)
    return {
        "delete": ename(netlink(rule_request(33, 8, "10.0.0.0", 8, 101))),
        "add": ename(netlink(rule_request(32, 1, "0.0.0.0", 0, 50))),
    }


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
    elif cmd == "rules":
        out(**rules())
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
