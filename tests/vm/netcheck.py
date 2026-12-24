# SPDX-License-Identifier: GPL-3.0-or-later
"""vm-network: network checks from inside a sandbox (and on the host, as a
control). Every command prints one JSON line.

    netcheck.py tcp HOST PORT         TCP connect: "OK" or the errno name
                                      (HOST with a colon: IPv6)
    netcheck.py bound HOST PORT       TCP connects and UDP sends that name
                                      the interface or their source address:
                                      "OK" (UDP: sent) or the errno name of
                                      each, and the interface's rp_filter
    netcheck.py self                  TCP and UDP to a listener of its own, on
                                      each address of the namespace
    netcheck.py sniff FILE            append "ADDRESS PORT" to FILE for every
                                      TCP and UDP packet of this machine, on
                                      any interface (needs root)
    netcheck.py rules                 try to delete a routing rule, to add
                                      one, and to delete the packet filter:
                                      "OK" or the errno name each
    netcheck.py abstract NAME         connect to the abstract socket @NAME
    netcheck.py resolve NAME          IPv4 addresses of NAME (getaddrinfo)
    netcheck.py listen PORT SECONDS   listen on 0.0.0.0:PORT, then wait
"""

import errno
import fcntl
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


def interface():
    """The namespace's interface that is not the loopback device."""
    return next((i, n) for i, n in socket.if_nameindex() if n != "lo")


def address4(name):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        # SIOCGIFADDR: a sockaddr_in after the 16 bytes of the name
        r = fcntl.ioctl(s, 0x8915, struct.pack("256s", name.encode()))
        return socket.inet_ntoa(r[20:24])
    finally:
        s.close()


def bound(host, port):
    index, name = interface()
    v6 = ":" in host
    fam = socket.AF_INET6 if v6 else socket.AF_INET

    def device(s):
        s.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, name.encode())

    def source(s):
        s.bind((address4(name), 0))

    def unicast_if(s):
        # IP_UNICAST_IF, IPV6_UNICAST_IF
        level, opt = (socket.IPPROTO_IPV6, 76) if v6 else (socket.IPPROTO_IP, 50)
        s.setsockopt(level, opt, struct.pack("!I", index))

    # in6_pktinfo (IPV6_PKTINFO), in_pktinfo (IP_PKTINFO)
    pktinfo = (
        (socket.IPPROTO_IPV6, 50, struct.pack("@16xI", index))
        if v6
        else (socket.IPPROTO_IP, 8, struct.pack("@I8x", index))
    )

    def attempt(kind, prepare, control=()):
        s = socket.socket(fam, kind)
        s.settimeout(2)
        try:
            if prepare:
                prepare(s)
            if kind == socket.SOCK_STREAM:
                s.connect((host, int(port)))
            else:
                s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
                s.sendmsg([b"flatnix"], control, 0, (host, int(port)))
            return "OK"
        except TimeoutError:
            return "ETIMEDOUT"
        except OSError as e:
            return ename(e.errno)
        finally:
            s.close()

    res = {
        "tcp device": attempt(socket.SOCK_STREAM, device),
        "udp device": attempt(socket.SOCK_DGRAM, device),
        "udp unicast-if": attempt(socket.SOCK_DGRAM, unicast_if),
        "udp pktinfo": attempt(socket.SOCK_DGRAM, None, [pktinfo]),
    }
    if not v6:
        res["tcp source"] = attempt(socket.SOCK_STREAM, source)
        res["udp source"] = attempt(socket.SOCK_DGRAM, source)
    rp = []
    for i in ("all", name):
        with open(f"/proc/sys/net/ipv4/conf/{i}/rp_filter") as f:
            rp.append(int(f.read()))
    return {"results": res, "rp_filter": max(rp)}


def own_addresses():
    addrs = ["127.0.0.1", address4(interface()[1]), "::1"]
    with open("/proc/net/if_inet6") as f:
        for ln in f:
            a, _, _, scope, flags, _ = ln.split()
            # global scope, not tentative (0x40)
            if scope == "00" and not int(flags, 16) & 0x40:
                addrs.append(socket.inet_ntop(socket.AF_INET6, bytes.fromhex(a)))
    return addrs


def reach_self(addr):
    fam = socket.AF_INET6 if ":" in addr else socket.AF_INET
    try:
        with socket.socket(fam) as srv, socket.socket(fam) as c:
            srv.bind((addr, 0))
            srv.listen(1)
            c.settimeout(5)
            c.connect(srv.getsockname()[:2])
        with socket.socket(fam, socket.SOCK_DGRAM) as r, socket.socket(fam, socket.SOCK_DGRAM) as c:
            r.bind((addr, 0))
            r.settimeout(5)
            c.sendto(b"x", r.getsockname()[:2])
            r.recv(16)
        return "OK"
    except TimeoutError:
        return "ETIMEDOUT"
    except OSError as e:
        return ename(e.errno)


def sniff(path):
    s = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3))  # ETH_P_ALL
    with open(path, "a", buffering=1) as f:
        out(sniffing=path)
        while True:
            p, (_, proto, *_) = s.recvfrom(65535)
            if proto == 0x0800 and p[9] in (6, 17):
                dst, at = socket.inet_ntop(socket.AF_INET, p[16:20]), (p[0] & 15) * 4
            elif proto == 0x86DD and p[6] in (6, 17):
                dst, at = socket.inet_ntop(socket.AF_INET6, p[24:40]), 40
            else:
                continue
            f.write(f"{dst} {int.from_bytes(p[at + 2 : at + 4], 'big')}\n")


def delete_filter(family):
    """NFT_MSG_DELTABLE for the table `flatnix` of an address family, in a
    batch."""

    def request(kind, flags, res_id, attrs=b""):
        return (
            struct.pack(
                "=IHHIIBBH", 20 + len(attrs), kind, 1 | flags, 0, 0, family, 0, socket.htons(res_id)
            )
            + attrs
        )

    name = struct.pack("HH", 12, 1) + b"flatnix\0"
    return request(16, 0, 10) + request(10 << 8 | 2, 4, 0, name) + request(17, 0, 10)


def netlink(msg, protocol=socket.NETLINK_ROUTE):
    s = None
    try:
        s = socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, protocol)
        s.send(msg)
        ack = s.recv(4096)
        (err,) = struct.unpack("i", ack[16:20])
        return -err
    except OSError as e:
        return e.errno
    finally:
        if s:
            s.close()


def rules():
    # the no-lan rule for 10/8 (prohibit, 101), and a rule that would
    # route everything through main ahead of the others (lookup, 50)
    return {
        "delete": ename(netlink(rule_request(33, 8, "10.0.0.0", 8, 101))),
        "add": ename(netlink(rule_request(32, 1, "0.0.0.0", 0, 50))),
        # NETLINK_NETFILTER
        "filter": ename(netlink(delete_filter(socket.AF_INET), 12)),
        "filter6": ename(netlink(delete_filter(socket.AF_INET6), 12)),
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
    elif cmd == "bound":
        out(host=args[0], port=int(args[1]), **bound(args[0], args[1]))
    elif cmd == "self":
        out(results={a: reach_self(a) for a in own_addresses()})
    elif cmd == "sniff":
        sniff(args[0])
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
