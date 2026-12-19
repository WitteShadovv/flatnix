#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Syscall probe for the flatnix seccomp filter tests.

Prints one line per probe: "<name> <result>", where result is "ok" or the
errno name (e.g. EPERM, ENOSYS, EAFNOSUPPORT). Run with `python3 -I`.
Every probe is harmless whether or not it is permitted.
"""

import ctypes
import errno
import fcntl
import mmap
import os
import platform
import socket
import struct
import subprocess
import sys
import termios
import threading

# The C library the interpreter already has loaded. Not ctypes.util.find_library:
# with a C compiler on PATH (e.g. in `nix develop`) it compiles a probe in a
# temporary file, and the read-only bwrap root has no writable temp dir.
libc = ctypes.CDLL(None, use_errno=True)
libc.syscall.restype = ctypes.c_long

ARCH = platform.machine()
NR = {
    "x86_64": dict(
        syslog=103,
        ptrace=101,
        personality=135,
        perf_event_open=298,
        clone=56,
        clone3=435,
        open_tree=428,
        fsopen=430,
        mount=165,
        umount2=166,
        pivot_root=155,
        keyctl=250,
        add_key=248,
        modify_ldt=154,
        unshare=272,
        setns=308,
        chroot=161,
        uselib=134,
        acct=163,
        set_mempolicy=238,
        mount_setattr=442,
        socket=41,
        setsockopt=54,
        io_uring_setup=425,
        io_uring_enter=426,
        io_uring_register=427,
    ),
    "aarch64": dict(
        syslog=116,
        ptrace=117,
        personality=92,
        perf_event_open=241,
        clone=220,
        clone3=435,
        open_tree=428,
        fsopen=430,
        mount=40,
        umount2=39,
        pivot_root=41,
        keyctl=219,
        add_key=217,
        modify_ldt=None,
        unshare=97,
        setns=268,
        chroot=51,
        uselib=None,
        acct=89,
        set_mempolicy=237,
        mount_setattr=442,
        socket=198,
        setsockopt=208,
        io_uring_setup=425,
        io_uring_enter=426,
        io_uring_register=427,
    ),
}[ARCH]

CLONE_NEWUSER = 0x10000000
CLONE_NEWNS = 0x00020000
CLONE_NEWNET = 0x40000000
SIGCHLD = 17
TIOCLINUX = 0x541C


def res(r):
    if r == -1:
        return errno.errorcode.get(ctypes.get_errno(), str(ctypes.get_errno()))
    return "ok"


def sc(name, *args):
    nr = NR[name]
    if nr is None:
        return "n/a"
    ctypes.set_errno(0)
    return res(libc.syscall(ctypes.c_long(nr), *[ctypes.c_long(a) for a in args]))


def py(fn):
    try:
        fn()
        return "ok"
    except OSError as e:
        return errno.errorcode.get(e.errno, str(e.errno))


def sock(family, type_=socket.SOCK_DGRAM, proto=0):
    def f():
        socket.socket(family, type_, proto).close()

    return py(f)


def clone_newuser():
    ctypes.set_errno(0)
    # flags first on x86_64/aarch64 (not CONFIG_CLONE_BACKWARDS2)
    r = libc.syscall(
        ctypes.c_long(NR["clone"]),
        ctypes.c_long(CLONE_NEWUSER | SIGCHLD),
        ctypes.c_long(0),
        ctypes.c_long(0),
        ctypes.c_long(0),
        ctypes.c_long(0),
    )
    if r == 0:
        os._exit(0)
    if r > 0:
        os.waitpid(r, 0)
        return "ok"
    return res(r)


def in_new_ns(name, *args):
    """Call syscall `name` in a child that first enters a new user and
    mount namespace, where it holds the capabilities that mount,
    umount2, pivot_root and chroot check: with NULL paths they fail with
    EFAULT when the filter lets them through, and with the filter's errno
    otherwise. "unshare_<errno>" when the namespaces cannot be created."""
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        ctypes.set_errno(0)
        if libc.unshare(ctypes.c_int(CLONE_NEWUSER | CLONE_NEWNS)) != 0:
            out = "unshare_" + errno.errorcode.get(ctypes.get_errno(), "?")
        else:
            out = sc(name, *args)
        os.write(w, out.encode())
        os._exit(0)
    os.close(w)
    out = os.read(r, 64).decode()
    os.close(r)
    os.waitpid(pid, 0)
    return out or "EXC:child"


# Netfilter configuration interfaces (refused by the flatnix-only variants):
# the netlink protocol of nf_tables and nfnetlink, and the x_tables
# setsockopt replace and add-counters options (ip, ip6, arp, eb tables).
NETLINK_NETFILTER = 12
SOL_IP, SOL_IPV6, SOL_UDP = 0, 41, 17
XT_SET_OPTS = {
    "ipt_replace": (socket.AF_INET, SOL_IP, 64),
    "ipt_add_counters": (socket.AF_INET, SOL_IP, 65),
    "arpt_replace": (socket.AF_INET, SOL_IP, 96),
    "arpt_add_counters": (socket.AF_INET, SOL_IP, 97),
    "ebt_entries": (socket.AF_INET, SOL_IP, 128),
    "ebt_counters": (socket.AF_INET, SOL_IP, 129),
    "ip6t_replace": (socket.AF_INET6, SOL_IPV6, 64),
    "ip6t_add_counters": (socket.AF_INET6, SOL_IPV6, 65),
}
# int arguments passed with bits above 32 set: the kernel ignores them, a
# filter that compares all 64 bits would not
HI = 1 << 32


def raw_socket(family, type_, proto):
    """socket() as a raw system call, for arguments Python would refuse.
    The family keeps its high bits clear: Flatpak's family rule compares
    all 64 bits and would refuse it for that reason alone."""
    ctypes.set_errno(0)
    r = libc.syscall(
        ctypes.c_long(NR["socket"]),
        ctypes.c_long(family),
        ctypes.c_long(type_),
        ctypes.c_long(proto),
    )
    if r >= 0:
        os.close(r)
    return res(-1 if r < 0 else 0)


def setsockopt(family, level, opt, value=b"\0" * 8):
    """setsockopt() on a fresh datagram socket of `family`. The 8-byte
    value is too short for any x_tables option, so even a permitted call
    changes nothing."""
    with socket.socket(family, socket.SOCK_DGRAM) as s:
        return py(lambda: s.setsockopt(level, opt, value))


def setsockopt_hibits(family, level, opt):
    with socket.socket(family, socket.SOCK_DGRAM) as s:
        buf = ctypes.create_string_buffer(8)
        ctypes.set_errno(0)
        r = libc.syscall(
            ctypes.c_long(NR["setsockopt"]),
            ctypes.c_long(s.fileno()),
            ctypes.c_long(HI | level),
            ctypes.c_long(HI | opt),
            ctypes.c_void_p(ctypes.addressof(buf)),
            ctypes.c_long(8),
        )
        return res(-1 if r < 0 else 0)


def loopback_up():
    """Bring `lo` up through NETLINK_ROUTE (RTM_NEWLINK, IFF_UP), as
    bubblewrap's --unshare-net and the browsers' sandboxes do."""
    import struct

    RTM_NEWLINK, NLM_F_REQUEST, NLM_F_ACK, NLMSG_ERROR, IFF_UP = 16, 1, 4, 2, 1
    with socket.socket(socket.AF_NETLINK, socket.SOCK_RAW, 0) as s:
        ifi = struct.pack(
            "BxHiII", socket.AF_UNSPEC, 0, socket.if_nametoindex("lo"), IFF_UP, IFF_UP
        )
        s.send(
            struct.pack("IHHII", 16 + len(ifi), RTM_NEWLINK, NLM_F_REQUEST | NLM_F_ACK, 1, 0) + ifi
        )
        msg = s.recv(4096)
        _len, typ = struct.unpack_from("IH", msg)
        if typ != NLMSG_ERROR:
            return "EXC:reply"
        (err,) = struct.unpack_from("i", msg, 16)
        if err:
            raise OSError(-err, os.strerror(-err))


def in_new_netns(fn):
    """Run `fn` (returning a result string) in a child that first enters a
    new user and network namespace, where it holds CAP_NET_ADMIN over the
    network namespace. "unshare_<errno>" when the namespaces cannot be
    created."""
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        try:
            ctypes.set_errno(0)
            if libc.unshare(ctypes.c_int(CLONE_NEWUSER | CLONE_NEWNET)) != 0:
                out = "unshare_" + errno.errorcode.get(ctypes.get_errno(), "?")
            else:
                out = fn()
        except Exception as e:  # pragma: no cover
            out = "EXC:" + type(e).__name__
        os.write(w, out.encode())
        os._exit(0)
    os.close(w)
    out = os.read(r, 64).decode()
    os.close(r)
    os.waitpid(pid, 0)
    return out or "EXC:child"


def uring_socket(family, type_, proto):
    """socket() submitted through an io_uring ring (IORING_OP_SOCKET):
    seccomp sees only io_uring_setup and io_uring_enter, not the socket
    request. "ok" when the ring returns a socket, the errno name of the
    failing step otherwise."""
    IORING_OFF_CQ_RING, IORING_OFF_SQES = 0x8000000, 0x10000000
    IORING_OP_SOCKET, IORING_ENTER_GETEVENTS = 45, 1
    params = ctypes.create_string_buffer(120)  # struct io_uring_params
    ctypes.set_errno(0)
    fd = libc.syscall(
        ctypes.c_long(NR["io_uring_setup"]),
        ctypes.c_long(1),
        ctypes.c_void_p(ctypes.addressof(params)),
    )
    if fd < 0:
        return res(-1)
    try:
        sq_entries, cq_entries = struct.unpack_from("II", params, 0)
        # struct io_sqring_offsets and io_cqring_offsets
        _sq_head, sq_tail, sq_mask, _, _, _, sq_array = struct.unpack_from("7I", params, 40)
        cq_head, cq_tail, cq_mask, _, _, cqes = struct.unpack_from("6I", params, 80)
        prot = mmap.PROT_READ | mmap.PROT_WRITE
        sq = mmap.mmap(fd, sq_array + 4 * sq_entries, mmap.MAP_SHARED, prot, offset=0)
        cq = mmap.mmap(fd, cqes + 16 * cq_entries, mmap.MAP_SHARED, prot, offset=IORING_OFF_CQ_RING)
        sqes = mmap.mmap(fd, 64 * sq_entries, mmap.MAP_SHARED, prot, offset=IORING_OFF_SQES)
        # struct io_uring_sqe: opcode, fd = family, off = type, len = protocol
        sqe = bytearray(64)
        struct.pack_into("BBHiQQI", sqe, 0, IORING_OP_SOCKET, 0, 0, family, type_, 0, proto)
        sqes[0:64] = bytes(sqe)
        (tail,) = struct.unpack_from("I", sq, sq_tail)
        (mask,) = struct.unpack_from("I", sq, sq_mask)
        struct.pack_into("I", sq, sq_array + 4 * (tail & mask), 0)
        struct.pack_into("I", sq, sq_tail, tail + 1)
        ctypes.set_errno(0)
        r = libc.syscall(
            ctypes.c_long(NR["io_uring_enter"]),
            ctypes.c_long(fd),
            ctypes.c_long(1),
            ctypes.c_long(1),
            ctypes.c_long(IORING_ENTER_GETEVENTS),
            ctypes.c_void_p(0),
            ctypes.c_long(0),
        )
        if r < 0:
            return res(-1)
        (head,) = struct.unpack_from("I", cq, cq_head)
        (tail,) = struct.unpack_from("I", cq, cq_tail)
        if head == tail:
            return "EXC:nocqe"
        (mask,) = struct.unpack_from("I", cq, cq_mask)
        (cres,) = struct.unpack_from("i", cq, cqes + 16 * (head & mask) + 8)
        if cres < 0:
            return errno.errorcode.get(-cres, str(-cres))
        os.close(cres)
        return "ok"
    finally:
        os.close(fd)


def pty_ioctl(req, arg):
    m, s = os.openpty()
    try:
        return py(lambda: fcntl.ioctl(s, req, arg))
    finally:
        os.close(m)
        os.close(s)


def threads():
    t = threading.Thread(target=lambda: None)
    t.start()
    t.join()


probes = {
    # --- things that must keep working ---
    "exec_subprocess": lambda: py(lambda: subprocess.run(["true"], check=True)),
    "thread": lambda: py(threads),
    "fork": lambda: py(lambda: os.waitpid(os.fork() or os._exit(0), 0)),
    "ioctl_TIOCGWINSZ": lambda: pty_ioctl(termios.TIOCGWINSZ, b"\0" * 8),
    "personality_query_linux": lambda: sc("personality", 0),
    "sock_AF_UNIX": lambda: sock(socket.AF_UNIX, socket.SOCK_STREAM),
    "sock_AF_INET": lambda: sock(socket.AF_INET),
    "sock_AF_INET6": lambda: sock(socket.AF_INET6),
    "sock_AF_NETLINK": lambda: sock(socket.AF_NETLINK, socket.SOCK_RAW, 0),
    # opening it needs no privilege (using it does): refused only by the
    # flatnix-only variants
    "sock_NETLINK_NETFILTER": lambda: sock(socket.AF_NETLINK, socket.SOCK_RAW, NETLINK_NETFILTER),
    # --- in a new user+mount namespace (the flatnix-only variants allow
    # creating one). Before unshare_NEWUSER, which moves this process into a
    # user namespace without a uid mapping, where no further one can be made.
    "ns_mount": lambda: in_new_ns("mount", 0, 0, 0, 0, 0),
    "ns_umount2": lambda: in_new_ns("umount2", 0, 0),
    "ns_pivot_root": lambda: in_new_ns("pivot_root", 0, 0),
    "ns_chroot": lambda: in_new_ns("chroot", 0),
    # in a new user+network namespace: the netfilter configuration
    # interfaces (refused by the flatnix-only variants), and what a nested
    # sandbox needs there (NETLINK_ROUTE, loopback, ordinary socket options)
    "netns_nl_netfilter": lambda: in_new_netns(
        lambda: sock(socket.AF_NETLINK, socket.SOCK_RAW, NETLINK_NETFILTER)
    ),
    "netns_nl_netfilter_hibits": lambda: in_new_netns(
        lambda: raw_socket(socket.AF_NETLINK, socket.SOCK_RAW, HI | NETLINK_NETFILTER)
    ),
    **{
        "netns_" + k: (lambda a=a: in_new_netns(lambda: setsockopt(*a)))
        for k, a in XT_SET_OPTS.items()
    },
    "netns_ipt_replace_hibits": lambda: in_new_netns(
        lambda: setsockopt_hibits(socket.AF_INET, SOL_IP, 64)
    ),
    "netns_ip6t_replace_hibits": lambda: in_new_netns(
        lambda: setsockopt_hibits(socket.AF_INET6, SOL_IPV6, 64)
    ),
    "netns_nl_route": lambda: in_new_netns(lambda: sock(socket.AF_NETLINK, socket.SOCK_RAW, 0)),
    "netns_lo_up": lambda: in_new_netns(lambda: py(loopback_up)),
    "netns_ip_tos": lambda: in_new_netns(
        lambda: setsockopt(socket.AF_INET, SOL_IP, 1, 16)
    ),  # IP_TOS
    "netns_ipv6_v6only": lambda: in_new_netns(lambda: setsockopt(socket.AF_INET6, SOL_IPV6, 26, 1)),
    # x_tables' option number at another level: not refused
    "netns_udp_opt64": lambda: in_new_netns(lambda: setsockopt(socket.AF_INET, SOL_UDP, 64)),
    # the same NETLINK_NETFILTER socket through io_uring, which seccomp
    # does not see into: the flatnix-only variants refuse io_uring itself
    "netns_uring_nl_netfilter": lambda: in_new_netns(
        lambda: uring_socket(socket.AF_NETLINK, socket.SOCK_RAW, NETLINK_NETFILTER)
    ),
    # io_uring (refused with ENOSYS by the flatnix-only variants and under
    # the stacked stacked/no-io-uring.bpf of hardening.ioUring = "deny";
    # NULL parameters and fd -1, so the kernel's own error when permitted
    # and no ring is ever set up)
    "io_uring_setup": lambda: sc("io_uring_setup", 1, 0),
    "io_uring_enter": lambda: sc("io_uring_enter", -1, 0, 0, 0, 0, 0),
    "io_uring_register": lambda: sc("io_uring_register", -1, 0, 0, 0),
    # --- always blocked ---
    "clone_CLONE_NEWUSER": clone_newuser,
    "unshare_NEWUSER": lambda: sc("unshare", CLONE_NEWUSER),
    "setns": lambda: sc("setns", -1, 0),
    "mount": lambda: sc("mount", 0, 0, 0, 0, 0),
    "umount2": lambda: sc("umount2", 0, 0),
    "chroot": lambda: sc("chroot", 0),
    "clone3": lambda: sc("clone3", 0, 0),
    "open_tree": lambda: sc("open_tree", -1, 0, 0),
    "fsopen": lambda: sc("fsopen", 0, 0),
    "mount_setattr": lambda: sc("mount_setattr", -1, 0, 0, 0, 0),
    "ioctl_TIOCSTI": lambda: pty_ioctl(termios.TIOCSTI, b"x"),
    "ioctl_TIOCLINUX": lambda: pty_ioctl(TIOCLINUX, b"\0" * 8),
    "syslog_dmesg": lambda: sc("syslog", 10, 0, 0),  # SYSLOG_ACTION_SIZE_BUFFER
    "keyctl": lambda: sc("keyctl", 0, -3, 0),  # GET_KEYRING_ID(session)
    "add_key": lambda: sc("add_key", 0, 0, 0, 0, 0),
    "acct": lambda: sc("acct", 0),
    "set_mempolicy": lambda: sc("set_mempolicy", 0, 0, 0),
    "uselib": lambda: sc("uselib", 0),
    "sock_AF_PACKET": lambda: sock(17, socket.SOCK_RAW),
    "sock_AF_KEY": lambda: sock(15, socket.SOCK_RAW, 2),
    "sock_AF_ALG": lambda: sock(38, socket.SOCK_SEQPACKET),
    "sock_AF_VSOCK": lambda: sock(40, socket.SOCK_STREAM),
    "sock_AF_XDP": lambda: sock(44, socket.SOCK_RAW),
    # --- flag dependent ---
    "sock_AF_BLUETOOTH": lambda: sock(31, socket.SOCK_RAW, 1),  # BTPROTO_HCI
    "sock_AF_CAN": lambda: sock(29, socket.SOCK_RAW, 1),  # CAN_RAW
    "ptrace_peekuser_self": lambda: sc("ptrace", 3, os.getpid(), 0, 0),
    "perf_event_open": lambda: sc("perf_event_open", 0, 0, -1, -1, 0),
    "personality_PER_BSD": lambda: sc("personality", 0x0006),
    "modify_ldt_read": lambda: sc("modify_ldt", 0, 0, 0),
}

only = sys.argv[1:]
for name, fn in probes.items():
    if only and name not in only:
        continue
    try:
        r = fn()
    except Exception as e:  # pragma: no cover
        r = "EXC:" + type(e).__name__
    print(name, r, flush=True)
