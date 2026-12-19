# SPDX-License-Identifier: GPL-3.0-or-later
#
# Browser engines in the programs a group runs (docs/spawn.md 6.5). Chromium
# (and what is built on it: Electron, Chrome, Brave, Edge, Vivaldi, ...) and
# Gecko (Firefox, Thunderbird and their forks) are recognised by names their
# engine code itself reads, found by component.ExecScanner in the .rodata of
# the ELF files a group's programs reach (its executables, the programs their
# wrapper scripts and binary wrappers exec, bounded chain; a path a wrapper
# only names, in an environment variable or an argument, is not a program
# the group runs). Never by package,
# program, helper or app names: a name the engine reads cannot change
# without breaking every user of it, so these are stable across versions
# and vendors (checked against nixpkgs builds, docs/spawn.md 6.5).
#
# Only files reached as programs count, never shared libraries: Qt WebEngine
# and CEF carry Chromium's sandbox code in a library (libQt6WebEngineCore,
# libcef) and ship no setuid helper, so zypak, which stands in for that
# helper, cannot keep their sandbox (out of scope, docs/spawn.md 6.5).

import os
import stat
import struct

# Chromium's setuid-sandbox host (sandbox/linux/suid/client): the variable
# through which it finds its setuid helper. zypak works by standing in for
# exactly that helper, so a program with this code is one zypak can keep
# sandboxed.
SUID_HOST = "CHROME_DEVEL_SANDBOX"
# The protocol between that host and its helper (sandbox/linux/suid): in
# both. A program with it but without SUID_HOST is the setuid helper
# itself, whose file name zypak must fake (ZYPAK_SANDBOX_FILENAME).
SUID_API = "SBX_CHROME_API_PRV"
# The variable Electron reads to switch Chromium's sandbox off: a host with
# it is an Electron runtime (chromiumSandbox = "disabled" sets it; other
# Chromium hosts get --no-sandbox).
ELECTRON_SWITCH = "ELECTRON_DISABLE_SANDBOX"
# The entry point every Gecko program resolves in libxul (since Firefox
# 55); libxul itself is loaded with dlopen, so the program is what we see.
GECKO_BOOTSTRAP = "XRE_GetBootstrap"

# Chromium 150-152 (Electron 43 and 44) takes the well-known tray name
# org.freedesktop.StatusNotifierItem-<pid>-<n> for each tray icon
# (status_icon_linux_dbus.cc); earlier and later versions register the
# tray item by their unique connection name, which needs no grant. The
# prefix of that name in a host is the signal (Engine.tray_name): it goes
# away by itself when nixpkgs moves the app to another Electron.
SNI_WELL_KNOWN = "org.freedesktop.StatusNotifierItem-"

NEEDLES = (SUID_HOST, SUID_API, ELECTRON_SWITCH, GECKO_BOOTSTRAP, SNI_WELL_KNOWN)

# A setuid helper is a small program (Chromium's is ~15-45 KiB); files next
# to a host larger than this are not read when looking for it, nor more
# than HELPER_FILES of them.
HELPER_MAX = 4 * 1024 * 1024
HELPER_FILES = 64


def is_host(sigs):
    return SUID_HOST in sigs and SUID_API in sigs


def is_helper(sigs):
    return SUID_API in sigs and SUID_HOST not in sigs


class Engine:
    """kind: "chromium" (a Chromium host that is not Electron), "electron"
    or "gecko"; program: the ELF that carries the signature; chain: how it
    was reached from the group's programs ([program] when found in the
    group's own outputs); helper: the setuid helper found (path) or None;
    tray_name: a Chromium host that asks for a well-known tray name
    (SNI_WELL_KNOWN)."""

    def __init__(self, kind, program, chain, helper=None, tray_name=False):
        self.kind = kind
        self.program = program
        self.chain = chain
        self.helper = helper
        self.tray_name = tray_name


def detect(programs, own_roots, scanner):
    """The Engine of a group, or None. `programs`: the group's executables
    and the Exec targets of its entries; `own_roots`: its own store
    outputs. A Chromium host is looked for in the programs' exec chains
    (exec targets only, component.Hit.exec), then among the large programs
    of the group's own outputs whose file name a program of that chain
    names after a "/" (vendor builds start it from a script by a relative
    path: "$HERE/brave", "$VSCODE_PATH/codium"); a Chromium host wins over
    Gecko (one group runs one engine). The setuid helper may be any
    program the chain names: nixpkgs' wrappers name it in
    CHROME_DEVEL_SANDBOX, and its file name can only make Chromium fail
    (ZYPAK_SANDBOX_FILENAME)."""
    hits = [h for h in scanner.scan(programs, libraries=False) if h.program]
    ran = [h for h in hits if getattr(h, "exec", True)]
    host = next((h for h in ran if is_host(h.signatures)), None)
    if host is None:
        named = named_programs(large_programs(own_roots), getattr(scanner, "exec_reached", ()))
        own = scanner.scan(named, libraries=False)
        host = next((h for h in own if is_host(h.signatures)), None)
    if host is not None:
        kind = "electron" if ELECTRON_SWITCH in host.signatures else "chromium"
        # nixpkgs' wrappers name the helper in CHROME_DEVEL_SANDBOX, which the
        # host prefers; otherwise Chromium looks next to itself
        helper = next((h.real for h in hits if is_helper(h.signatures)), None)
        if helper is None:
            helper = helper_next_to(host.real, scanner)
        return Engine(
            kind, host.real, host.chain, helper, tray_name=SNI_WELL_KNOWN in host.signatures
        )
    gecko = next((h for h in ran if GECKO_BOOTSTRAP in h.signatures), None)
    if gecko is not None:
        return Engine("gecko", gecko.real, gecko.chain)
    return None


# The own-outputs fallback reads programs of at least HOST_MIN bytes only
# (every Chromium host is well over 100 MiB; smaller programs are reached
# through the exec chain), at most WALK_DEPTH directories deep.
HOST_MIN = 16 * 1024 * 1024
WALK_DEPTH = 4
PT_INTERP = 3


def is_program(path):
    """An ELF file with a program interpreter: an executable, not a shared
    library (Qt WebEngine and CEF carry Chromium's host code in one)."""
    try:
        with open(path, "rb") as f:
            hdr = f.read(64)
            if len(hdr) < 64 or hdr[:4] != b"\x7fELF" or hdr[4] not in (1, 2):
                return False
            end = "<" if hdr[5] == 1 else ">"
            if hdr[4] == 2:
                phoff = struct.unpack_from(end + "Q", hdr, 0x20)[0]
                phentsize, phnum = struct.unpack_from(end + "HH", hdr, 0x36)
            else:
                phoff = struct.unpack_from(end + "I", hdr, 0x1C)[0]
                phentsize, phnum = struct.unpack_from(end + "HH", hdr, 0x2A)
            if phentsize < 4:
                return False
            f.seek(phoff)
            ph = f.read(phentsize * min(phnum, 256))
    except (OSError, struct.error, ValueError, OverflowError):
        return False
    for i in range(len(ph) // phentsize):
        if struct.unpack_from(end + "I", ph, i * phentsize)[0] == PT_INTERP:
            return True
    return False


def large_programs(roots):
    out = []
    for root in roots:
        for dirpath, dirnames, files in os.walk(root):
            dirnames.sort()
            if os.path.relpath(dirpath, root).count("/") >= WALK_DEPTH - 1:
                dirnames[:] = []
            for n in sorted(files):
                p = os.path.join(dirpath, n)
                try:
                    st = os.lstat(p)
                except OSError:
                    continue
                if (
                    stat.S_ISREG(st.st_mode)
                    and st.st_mode & 0o111
                    and st.st_size >= HOST_MIN
                    and is_program(p)
                ):
                    out.append(p)
    return out


# Bytes of a program of the exec chain that are read for the names of the
# large programs (scripts and binary wrappers are small).
NAMES_MAX = 256 * 1024


def named_programs(candidates, chain_files):
    """The candidates whose file name one of `chain_files` (the programs a
    group's exec chain reached) names after a "/": a large program of the
    package that nothing the group runs mentions is not the group's."""
    if not candidates:
        return []
    texts = []
    for p in chain_files:
        try:
            with open(p, "rb") as f:
                if os.fstat(f.fileno()).st_size <= NAMES_MAX:
                    texts.append(f.read(NAMES_MAX))
        except OSError:
            continue
    out = []
    for c in candidates:
        needle = b"/" + os.path.basename(c).encode()
        for t in texts:
            i = t.find(needle)
            while i >= 0:
                nxt = t[i + len(needle) : i + len(needle) + 1]
                if not nxt or nxt not in NAME_CHARS:
                    out.append(c)
                    break
                i = t.find(needle, i + 1)
            else:
                continue
            break
    return out


NAME_CHARS = frozenset(
    bytes([b]) for b in b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._+-"
)


def helper_next_to(program, scanner):
    d = os.path.dirname(program)
    try:
        names = sorted(os.listdir(d))
    except OSError:
        return None
    read = 0
    for n in names:
        p = os.path.join(d, n)
        try:
            st = os.stat(p)
        except OSError:
            continue
        if not stat.S_ISREG(st.st_mode) or not st.st_mode & 0o111:
            continue
        if not 0 < st.st_size <= HELPER_MAX or p == program:
            continue
        read += 1
        if read > HELPER_FILES:
            break
        if is_helper(scanner.signatures(p)):
            return p
    return None
