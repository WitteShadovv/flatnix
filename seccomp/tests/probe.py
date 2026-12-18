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
import os
import platform
import socket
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
        io_uring_setup=425,
        io_uring_enter=426,
        io_uring_register=427,
    ),
}[ARCH]

CLONE_NEWUSER = 0x10000000
CLONE_NEWNS = 0x00020000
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
    # --- in a new user+mount namespace (the flatnix-only variants allow
    # creating one). Before unshare_NEWUSER, which moves this process into a
    # user namespace without a uid mapping, where no further one can be made.
    "ns_mount": lambda: in_new_ns("mount", 0, 0, 0, 0, 0),
    "ns_umount2": lambda: in_new_ns("umount2", 0, 0),
    "ns_pivot_root": lambda: in_new_ns("pivot_root", 0, 0),
    "ns_chroot": lambda: in_new_ns("chroot", 0),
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
    # --- not in Flatpak's filter; ENOSYS under the stacked
    # stacked/no-io-uring.bpf (hardening.ioUring = "deny"). NULL params and
    # fd -1: EFAULT or EBADF when let through, so no ring is ever set up.
    "io_uring_setup": lambda: sc("io_uring_setup", 1, 0),
    "io_uring_enter": lambda: sc("io_uring_enter", -1, 0, 0, 0, 0, 0),
    "io_uring_register": lambda: sc("io_uring_register", -1, 0, 0, 0),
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
