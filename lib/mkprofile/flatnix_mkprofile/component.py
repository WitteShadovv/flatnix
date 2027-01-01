# SPDX-License-Identifier: GPL-3.0-or-later
#
# Desktop-component detection (architecture.md 5.1.1). A desktop component
# is a program that is part of the session itself (bar, shell, launcher,
# notification daemon, lock screen, portal backend, screen reader, ...): it
# needs privileges that a Flatpak-style sandbox withholds by design, so
# it cannot work sandboxed at all. The signals are generic capabilities
# (Wayland protocol and D-Bus interface names, session units), never program
# names. They are package-controlled: a package can declare itself a
# component, exactly as it can ship a wayland-sessions file (system
# component). The report lists every component with its evidence, and
# `desktopComponents = "sandboxed"` keeps them sandboxed.

import mmap
import os
import re
import stat
import struct

from . import engine as engine_mod
from .untrusted import realpath, shown

# Wayland globals that a compositor hides from clients behind a
# security-context listener (sway's is_privileged(), the set that
# tests/vm/wayland.nix checks) and that ordinary applications do not bind,
# grouped by the capability they give. A program is a desktop component when
# it carries the client code of privileged protocols of at least two of
# these families (MIN_FAMILIES). The launcher warns about these globals too
# (PRIVILEGED_GLOBALS in launcher/src/run/wayland.rs, a unit test there reads
# this table), but not about workspaces and transient seats.
PRIVILEGED_WAYLAND = {
    # panels, bars, docks, launchers, OSDs, wallpapers
    "zwlr_layer_shell_v1": "layer-shell",
    # lock screens
    "ext_session_lock_manager_v1": "session-lock",
    # task bars, window switchers, workspace indicators
    "zwlr_foreign_toplevel_manager_v1": "window-management",
    "ext_foreign_toplevel_list_v1": "window-management",
    "ext_workspace_manager_v1": "window-management",
    # screenshot and screen recording tools
    "zwlr_screencopy_manager_v1": "screen-capture",
    "ext_image_copy_capture_manager_v1": "screen-capture",
    "zwlr_export_dmabuf_manager_v1": "screen-capture",
    # display configuration, DPMS, night light
    "zwlr_output_manager_v1": "output-control",
    "zwlr_output_power_manager_v1": "output-control",
    "zwlr_gamma_control_manager_v1": "output-control",
    # on-screen keyboards, input injection, input methods, remote desktop
    "zwp_virtual_keyboard_manager_v1": "input-injection",
    "zwlr_virtual_pointer_manager_v1": "input-injection",
    "zwp_input_method_manager_v2": "input-injection",
    "ext_transient_seat_manager_v1": "input-injection",
}
# One family is not enough: toolkits and apps compile in optional support for
# one privileged protocol without being components (Zed/gpui and KDE apps
# through LayerShellQt carry zwlr_layer_shell_v1). Bars, shells and display
# tools use several.
MIN_FAMILIES = 2
# Hidden as well, but NOT signals, because ordinary toolkits and apps bind
# them (checked against nixpkgs builds): zxdg_output_manager_v1 (GTK 4,
# Qt 5, SDL 3, Electron), zwp_keyboard_shortcuts_inhibit_manager_v1 (GTK 4,
# SDL 3, Electron, VM/remote viewers), zwlr_data_control_manager_v1 and
# ext_data_control_manager_v1 (Qt 6's QtWaylandClient and mpv, for the
# clipboard), wp_security_context_manager_v1 (sandbox launchers),
# wp_drm_lease_device_v1 (VR runtimes). ext_idle_notifier_v1 is not hidden
# (and Electron binds it).
#
# Protocol catalogs: some programs compile in the client code of a whole
# protocol collection whether they bind it or not (the Rust
# wayland-protocols and wayland-protocols-wlr crates; e.g. Tauri apps carry
# every staging and wlr protocol). Interface names that no current client
# binds (Weston's fullscreen shell and input-method v1, the deprecated wlr
# input inhibitor) or that only sandbox engines bind (security-context)
# betray such a catalog; protocol names in a file that has one of these say
# nothing and are ignored.
CATALOG_MARKERS = (
    "zwp_fullscreen_shell_v1",
    "zwp_input_method_context_v1",
    "zwlr_input_inhibit_manager_v1",
    "wp_security_context_manager_v1",
)


# Everything one pass over a file looks for: the Wayland names above and
# the browser-engine signatures (engine.py, docs/spawn.md 6.5).
SEARCHED = tuple(PRIVILEGED_WAYLAND) + CATALOG_MARKERS + engine_mod.NEEDLES


def wayland_families(found):
    """Sorted capability families of the protocol names in `found`."""
    return sorted({PRIVILEGED_WAYLAND[p] for p in found if p in PRIVILEGED_WAYLAND})


# D-Bus names of session infrastructure: owning one is the job of a desktop
# component. None of them is an own-name of any Flathub app (a sandboxed app
# may own org.freedesktop.secrets, e.g. password managers, so it is not
# here).
SESSION_BUS_NAMES = (
    "org.freedesktop.Notifications",  # notification daemons
    "org.kde.StatusNotifierWatcher",  # tray hosts
    "org.freedesktop.ScreenSaver",  # screen lockers, idle managers
    "org.a11y.Bus",  # the accessibility bus
)
SESSION_BUS_PREFIXES = ("org.freedesktop.impl.portal.",)  # portal backends

# systemd user targets of the graphical session. A unit that is part of
# (or wanted by) one of them is started with the session.
GRAPHICAL_TARGET_RE = re.compile(
    r"^(?:graphical-session(?:-pre)?\.target|wayland-session[A-Za-z0-9_.@-]*\.target)\Z"
)
UNIT_BIND_KEYS = ("PartOf", "BindsTo", "Requisite", "Requires")
UNIT_INSTALL_KEYS = ("WantedBy", "RequiredBy", "UpheldBy")

# Bounds of the executable scan (per scanned package). A crafted package
# must not be able to make the build slow: section ranges are merged and
# clamped, the bytes searched are capped per file and per scan, and so are
# the dynamic-section lists that cost file lookups.
MAX_FILES = 400  # executables and shared libraries
MAX_CHAIN = 4  # wrapper -> wrapper -> ... hops
SMALL_ELF = 256 * 1024  # binary wrappers (makeBinaryWrapper) are ~16 KiB
SCRIPT_MAX = 256 * 1024
FOLLOW_MAX = 32  # store paths followed out of one wrapper
MAX_FILE_BYTES = 256 * 1024 * 1024  # searched per file
MAX_SCAN_BYTES = 1024 * 1024 * 1024  # searched per scan
MAX_NEEDED = 256  # DT_NEEDED entries resolved per ELF
MAX_RUNPATH = 64  # RUNPATH/RPATH directories per ELF
MAX_SECTIONS = 4096

PATH_RE = re.compile(
    rb"/nix/store/[0-9a-df-np-sv-z]{32}-[A-Za-z0-9+._?=-]+(?:/[A-Za-z0-9+._?=@-]+)*"
)

# Wayland client support (docs/wayland-only.md 2.6). A program can open a
# window on Wayland when it, or a library it loads, carries the client code
# of xdg-shell: the interface name below is in the .rodata of every
# wayland-scanner build of xdg-shell.xml (GTK 3/4, Qt 6's QtWaylandClient,
# SDL 3, GLFW, Electron/Chromium's bundled libwayland, mpv, Blender, Wine's
# winewayland.so, ...). It says more than linking libwayland-client, which
# libraries also do for buffers, EGL or the clipboard (libva-wayland,
# libEGL backends, KDE's KGuiAddons) without ever opening a window.
WAYLAND_WINDOW_MARKER = b"xdg_wm_base"
# FileChooser portal client support (docs/security-tradeoffs.md 4.14,
# strictness = "narrowed"): the D-Bus interface name is in the .rodata of
# every toolkit or engine that can open files through the portal (GTK 3
# and 4, Qt's xdgdesktopportal platform theme plugin, Chromium and
# Electron). It shows that the app can ask the portal for a file, not that
# every one of its dialogs does.
FILE_CHOOSER_PORTAL_MARKER = b"org.freedesktop.portal.FileChooser"
# a library name for dlopen() in .rodata (sdl2-compat loads "libSDL3.so.0")
SO_NAME_RE = re.compile(r"\.so(?:\.[0-9]+)*$")
DLOPEN_NAME_RE = re.compile(
    rb"(?:/[A-Za-z0-9+._?=@/-]+/)?lib[A-Za-z0-9_+-][A-Za-z0-9_+.-]{0,126}\.so(?:\.[0-9]+){0,4}"
)
MAX_DLOPEN = 64  # dlopen() names per file
MAX_WINDOW_FILES = 8000  # ELF files and scripts per detection
PLUGIN_DEPTH = 4  # lib/<pkg>/plugins/<kind>/x.so
OWN_DEPTH = 8  # opt/<vendor>/<app>/<program> in an app's own package
MAX_PLUGINS = 4096  # files searched per package (emacs: 1500 native-comp .eln)
MAX_PLUGIN_ENTRIES = 20000  # directory entries listed per package
MAX_NAMED_DIRS = 64  # library directories followed out of one wrapper
# The path components under which a wrapper's named directories hold
# shared objects (LD_LIBRARY_PATH, QT_PLUGIN_PATH, GIO_EXTRA_MODULES,
# PYTHONPATH all point under lib/); share/ and bin/ directories are not
# walked.
LIB_DIR_NAMES = frozenset(("lib", "lib32", "lib64", "libexec"))
# GObject introspection (strictness = "narrowed" only): a Python or
# JavaScript GTK app loads its toolkit through a typelib, not through
# DT_NEEDED, and its wrapper names the typelib directories
# (GI_TYPELIB_PATH). A typelib starts with TYPELIB_MAGIC and names the
# shared library it loads; nixpkgs' gobject-introspection writes it as an
# absolute store path (/nix/store/...-gtk4-.../lib/libgtk-4.so.1), which
# is the only form followed.
TYPELIB_MAGIC = b"GOBJ\nMETADATA\r\n\x1a"
TYPELIB_SUFFIX = ".typelib"
MAX_TYPELIBS = 128  # typelibs read per named directory
MAX_TYPELIB_BYTES = 16 * 1024 * 1024  # read per typelib
MAX_TYPELIB_LIBS = 8  # shared libraries followed per typelib
# makeBinaryWrapper embeds the command that generated its C code; its first
# argument is the binary wrapper's one exec target.
CWRAPPER_RE = re.compile(rb"makeCWrapper '(" + PATH_RE.pattern + rb")'")
# X11-only evidence (docs/wayland-only.md 2.6): the calls of the X11 client
# libraries that open the connection to an X server. Xlib's and XCB's
# (toolkits and programs on Xlib or XCB, OpenJDK's libawt_xawt.so) and the
# X Toolkit's that open the display themselves (xterm and xclock call
# XtOpenApplication, xeyes XtAppInitialize, without XOpenDisplay of their
# own). A file is evidence only when it imports one of them: an undefined,
# global symbol of its dynamic symbol table, and defines none of them (the
# X11 client libraries call each other's). Linking libX11 or libxcb
# (DT_NEEDED) is not: libraries link them for GLX, EGL or input methods,
# and Mesa's or libglvnd's GL libraries pull libX11 into Wayland programs.
X11_CONNECT_SYMBOLS = (
    "XOpenDisplay",
    "xcb_connect",
    "xcb_connect_to_display_with_auth_info",
    "XtOpenDisplay",
    "XtOpenApplication",
    "XtVaOpenApplication",
    "XtAppInitialize",
    "XtVaAppInitialize",
    "XtInitialize",
)
# X11 forced by a wrapper (docs/wayland-only.md 2.6): the environment
# variables by which toolkits select their display backend, the separator
# of their lists and the names of their X11 backends. A wrapper that sets
# one of them, unconditionally, to X11 backends only makes the program use
# X11 whatever Wayland code it carries. A platform name may carry options
# after a colon (QT_QPA_PLATFORM=xcb:nomitshm); names are compared without
# case, as SDL does.
X11_BACKEND_VARS = {
    "SDL_VIDEODRIVER": (",", frozenset(("x11",))),  # SDL 2 and 3
    "SDL_VIDEO_DRIVER": (",", frozenset(("x11",))),  # SDL 3
    "GDK_BACKEND": (",", frozenset(("x11",))),  # GTK 3 and 4
    "QT_QPA_PLATFORM": (";", frozenset(("xcb",))),  # Qt 5 and 6
    "ELECTRON_OZONE_PLATFORM_HINT": (",", frozenset(("x11",))),  # Electron
}
_BACKEND_NAMES = "|".join(X11_BACKEND_VARS).encode()
# X11 forced in a program's own code (docs/wayland-only.md 2.6): a Qt
# program that sets QT_QPA_PLATFORM to Qt's xcb platform itself before Qt
# starts (setenv("QT_QPA_PLATFORM", "xcb", 1), putenv("QT_QPA_PLATFORM=xcb"))
# uses X11 whatever Wayland plugin it ships, as with a wrapper that sets it.
# The evidence is in the .rodata of a program (an ELF file with PT_INTERP):
# the assignment as one C string, or the variable's name as a C string with
# the C string `xcb` (options after a colon allowed) starting at most
# QT_XCB_NEAR bytes before or after it. QtGui reads the same variable and
# keeps its default platform name `xcb` next to it, so a library is no
# evidence, and neither is a program that carries QtGui's own platform
# selection (Qt linked in statically), which also reads
# QT_QPA_PLATFORM_PLUGIN_PATH. It counts only when Qt's xcb platform plugin
# (QT_XCB_PLUGIN) is in the program's package or in the package of a
# library in its DT_NEEDED list: without it, Qt cannot use X11.
QT_PLATFORM_VAR = "QT_QPA_PLATFORM"
QT_PLATFORM_ASSIGN_RE = re.compile(rb"(?<=\0)QT_QPA_PLATFORM=(xcb(?::[^\0;]*)?)\0")
QT_PLATFORM_NAME_RE = re.compile(rb"(?<=\0)QT_QPA_PLATFORM\0")
QT_XCB_RE = re.compile(rb"(?<=\0)(xcb(?::[^\0;]*)?)\0")
QT_XCB_NEAR = 64  # bytes between the starts of the two strings
QT_OWN_SELECTION = b"QT_QPA_PLATFORM_PLUGIN_PATH"
QT_XCB_PLUGIN = ("platforms", "libqxcb.so")  # <plugin dir>/platforms/libqxcb.so
# What a wrapper's default (`${NAME:-x11}`, --set-default) leaves: the
# value the variable already has, if any; else the session's environment
# decides, which the build cannot know.
DEFAULT = object()
# In a script, `NAME=...` (with or without `export`, or as a command's
# prefix): a literal value (bare, single- or double-quoted without
# expansions) sets it; a default of the variable itself
# (`${NAME-'x11'}`, makeShellWrapper's --set-default; `${NAME:-x11}`)
# is DEFAULT; any other value with `$` or a backquote is not known.
# `unset NAME` (also `unset -v A NAME`) unsets it.
SCRIPT_ASSIGN_RE = re.compile(
    rb"(?m)(?:^|(?<=[\s;&|(]))(?:"
    rb"(?P<n>" + _BACKEND_NAMES + rb")="
    rb"(?:'(?P<q>[^'\n]*)'|\"(?P<dq>[^\"$`\\\n]*)\"|(?P<b>[^\s;&|()'\"$`\\]*))(?=[\s;&|)]|$)"
    rb"|(?P<dn>" + _BACKEND_NAMES + rb")=[\"']?\$\{(?P=dn):?[-=]"
    rb"|(?P<rn>" + _BACKEND_NAMES + rb")=(?=\S))"
)
# A shell comment: `#` at the start of a word, to the end of the line.
# A `#` after a space inside a quoted string looks like one too, and the
# rest of that line is then not read (generated wrappers quote no such
# text).
SCRIPT_COMMENT_RE = re.compile(rb"(?m)(?:^|(?<=[ \t;&|(]))#[^\n]*")
SCRIPT_UNSET_RE = re.compile(
    rb"(?m)(?:^|(?<=[;&|(]))[ \t]*unset[ \t]+(?:-v[ \t]+)?((?:[A-Za-z_][A-Za-z0-9_]*[ \t]*)+)"
)
# In a binary wrapper: the makeCWrapper command it embeds. --set sets,
# --set-default is DEFAULT, --unset unsets.
CWRAPPER_SET_RE = re.compile(
    rb"--(set|set-default)[ \t]+'(" + _BACKEND_NAMES + rb")'[ \t]+'([^']*)'"
    rb"|--unset[ \t]+'(" + _BACKEND_NAMES + rb")'"
)
MAX_DYNSYM = 1 << 20  # dynamic symbols read per file
SHT_DYNSYM = 11
STB_GLOBAL = 1
# Where a script runs a store path as a command (the start of a line or of
# a command after ; & | ( or `, then/do/else, optionally after `exec` and
# its options, optionally quoted), as opposed to naming it in an
# assignment or an argument (`export X=/nix/store/...`). Only such paths
# are the script's exec targets (Hit.exec).
SCRIPT_CMD_RE = re.compile(
    rb"(?m)(?:^|[;&|(`]|\b(?:then|do|else)\b)[ \t]*"
    rb"(?:exec[ \t]+(?:-[a-z]+[ \t]+(?:(?:\"[^\"\n]*\"|'[^'\n]*'|[^ \t\n\"'/]\S*)[ \t]+)?)*)?"
    rb"[\"']?(" + PATH_RE.pattern + rb")"
)

PT_LOAD, PT_DYNAMIC, PT_INTERP = 1, 2, 3
ET_EXEC, ET_DYN = 2, 3
# 32-bit programs a 64-bit profile runs only with the multiarch seccomp
# filter (seccomp/README.md "Known gaps", docs/security-tradeoffs.md 1.3):
# the 32-bit machine the filter's extra arch adds, by the profile's
# flatpakInfo.arch (x86_64: SCMP_ARCH_X86, aarch64: SCMP_ARCH_ARM).
EM_386, EM_ARM = 3, 40
COMPAT_MACHINE = {"x86_64": EM_386, "aarch64": EM_ARM}
MAX_COMPAT = 8  # 32-bit programs named in the manifest
DT_NULL, DT_NEEDED, DT_STRTAB, DT_RPATH, DT_RUNPATH = 0, 1, 5, 15, 29


def bus_name_is_session_infrastructure(name):
    return bool(name) and (name in SESSION_BUS_NAMES or name.startswith(SESSION_BUS_PREFIXES))


def store_root_of(path):
    """/nix/store/<hash>-name/rel -> /nix/store/<hash>-name."""
    return "/".join(path.split("/")[:4])


def short(path):
    """/nix/store/<hash>-name/rel -> name/rel (for evidence strings)."""
    if path.startswith("/nix/store/") and len(path) > 44:
        path = path[44:]
    return shown(path)


def _is_exec_file(path):
    try:
        st = os.stat(path)
    except (OSError, ValueError):
        return False
    return stat.S_ISREG(st.st_mode) and bool(st.st_mode & 0o111)


def _is_elf_file(path):
    """An executable regular file that starts with the ELF magic."""
    if not _is_exec_file(path):
        return False
    try:
        with open(path, "rb") as f:
            return f.read(4) == b"\x7fELF"
    except OSError:
        return False


def _cstr(mm, off):
    if off < 0 or off >= len(mm):
        return ""
    end = mm.find(b"\0", off, min(len(mm), off + 4096))
    if end < 0:
        return ""
    return mm[off:end].decode("utf-8", "replace")


def parse_elf(mm):
    """(needed, runpath dirs, [(offset, size)] of .rodata*, merged) of an
    ELF image, or None if it is not ELF. Ranges are None when there are no
    section headers or no .rodata section (then the whole file is
    searched)."""
    if len(mm) < 64 or mm[:4] != b"\x7fELF":
        return None
    cls, data = mm[4], mm[5]
    end = "<" if data == 1 else ">"
    try:
        if cls == 2:
            phoff, shoff = struct.unpack_from(end + "QQ", mm, 0x20)
            phentsize, phnum, shentsize, shnum, shstrndx = struct.unpack_from(
                end + "HHHHH", mm, 0x36
            )

            def ph(i):
                t, _f, off, vaddr, _pa, filesz, _ms, _al = struct.unpack_from(
                    end + "IIQQQQQQ", mm, phoff + i * phentsize
                )
                return t, off, vaddr, filesz

            dyn_fmt, dyn_size = end + "qQ", 16
            sh_fmt = end + "IIQQQQIIQQ"
        elif cls == 1:
            phoff, shoff = struct.unpack_from(end + "II", mm, 0x1C)
            phentsize, phnum, shentsize, shnum, shstrndx = struct.unpack_from(
                end + "HHHHH", mm, 0x2A
            )

            def ph(i):
                t, off, vaddr, _pa, filesz, _ms, _f, _al = struct.unpack_from(
                    end + "IIIIIIII", mm, phoff + i * phentsize
                )
                return t, off, vaddr, filesz

            dyn_fmt, dyn_size = end + "iI", 8
            sh_fmt = end + "IIIIIIIIII"
        else:
            return None
        phdrs = [ph(i) for i in range(min(phnum, 256))]
        loads = [p for p in phdrs if p[0] == PT_LOAD]

        def v2o(vaddr):
            for _t, off, va, fs in loads:
                if va <= vaddr < va + fs:
                    return vaddr - va + off
            return None

        needed, runpath = [], []
        dyn = [p for p in phdrs if p[0] == PT_DYNAMIC]
        if dyn:
            _t, doff, _va, dsz = dyn[0]
            entries = []
            for i in range(min(dsz // dyn_size, 4096)):
                tag, val = struct.unpack_from(dyn_fmt, mm, doff + i * dyn_size)
                if tag == DT_NULL:
                    break
                entries.append((tag, val))
            strtab = next((v for t, v in entries if t == DT_STRTAB), None)
            stroff = v2o(strtab) if strtab is not None else None
            if stroff is not None:
                needed = [_cstr(mm, stroff + v) for t, v in entries if t == DT_NEEDED]
                needed = needed[:MAX_NEEDED]
                rp = [_cstr(mm, stroff + v) for t, v in entries if t == DT_RUNPATH]
                if not rp:
                    rp = [_cstr(mm, stroff + v) for t, v in entries if t == DT_RPATH]
                for r in rp:
                    runpath += [d for d in r.split(":") if d]
                runpath = list(dict.fromkeys(runpath))[:MAX_RUNPATH]
        ranges = None
        if shoff and shnum and shstrndx < shnum:
            secs = [
                struct.unpack_from(sh_fmt, mm, shoff + i * shentsize)
                for i in range(min(shnum, MAX_SECTIONS))
            ]
            stroff = secs[shstrndx][4]
            spans = []
            for sec in secs:
                name = _cstr(mm, stroff + sec[0])
                if name == ".rodata" or name.startswith(".rodata."):
                    spans.append((sec[4], sec[5]))
            ranges = merge_ranges(spans, len(mm)) if spans else None
        return [n for n in needed if n], runpath, ranges
    except (struct.error, IndexError, ValueError, OverflowError):
        return [], [], None


def elf_imports(mm, wanted):
    """The names of `wanted` (a tuple of symbol names) that the ELF image
    `mm` imports: undefined (SHN_UNDEF), global (not weak) symbols of its
    .dynsym, the section the dynamic linker resolves against the libraries
    it loads. Sorted; empty when the file defines one of `wanted` itself
    (a library that implements them: libX11 calls libxcb's xcb_connect,
    libXt Xlib's XOpenDisplay), when it is not ELF, has no section headers
    or no .dynsym (a file the search cannot read is no evidence), and for
    the symbols after MAX_DYNSYM. Only names that are in .dynstr at all
    cost a walk over the symbols."""
    if len(mm) < 64 or mm[:4] != b"\x7fELF" or mm[4] not in (1, 2):
        return []
    cls, end = mm[4], "<" if mm[5] == 1 else ">"
    try:
        if cls == 2:
            (shoff,) = struct.unpack_from(end + "Q", mm, 0x28)
            shentsize, shnum = struct.unpack_from(end + "HH", mm, 0x3A)
            sh_fmt, sym_fmt = end + "IIQQQQIIQQ", end + "IBBHQQ"
        else:
            (shoff,) = struct.unpack_from(end + "I", mm, 0x20)
            shentsize, shnum = struct.unpack_from(end + "HH", mm, 0x2E)
            sh_fmt, sym_fmt = end + "IIIIIIIIII", end + "IIIBBH"
        if not shoff or not shnum or shentsize < struct.calcsize(sh_fmt):
            return []
        secs = [
            struct.unpack_from(sh_fmt, mm, shoff + i * shentsize)
            for i in range(min(shnum, MAX_SECTIONS))
        ]
        dynsym = next((s for s in secs if s[1] == SHT_DYNSYM), None)
        if dynsym is None or dynsym[6] >= len(secs):
            return []
        _n, _t, _f, _a, sym_off, sym_size, link, _i, _al, entsize = dynsym
        str_off, str_size = secs[link][4], secs[link][5]
        if entsize != struct.calcsize(sym_fmt):
            return []
        # the offsets in .dynstr where a wanted name starts (also as the
        # tail of a longer string: linkers merge string tails)
        names = {}
        str_end = min(len(mm), str_off + str_size)
        for w in wanted:
            needle = w.encode() + b"\0"
            i = mm.find(needle, str_off, str_end)
            while i >= 0:
                names[i - str_off] = w
                i = mm.find(needle, i + 1, str_end)
        if not names:
            return []
        count = min(sym_size // entsize, MAX_DYNSYM)
        sym_end = min(len(mm), sym_off + count * entsize)
        sym_end -= (sym_end - sym_off) % entsize
        found = set()
        for sym in struct.iter_unpack(sym_fmt, mm[sym_off:sym_end]):
            if cls == 2:
                name, info, _o, shndx, _v, _s = sym
            else:
                name, _v, _s, info, _o, shndx = sym
            w = names.get(name)
            if w is None:
                continue
            if shndx != 0:
                return []  # it implements the call: an X11 client library
            if info >> 4 == STB_GLOBAL:
                found.add(w)
        return sorted(found)
    except (struct.error, IndexError, ValueError, OverflowError):
        return []


def elf_interp(path):
    """PT_INTERP (the program interpreter, i.e. the dynamic loader) of the
    ELF file at `path`, or None (not ELF, none, unreadable)."""
    try:
        with open(path, "rb") as fh:
            hdr = fh.read(64)
            if len(hdr) < 52 or hdr[:4] != b"\x7fELF" or hdr[4] not in (1, 2):
                return None
            end = "<" if hdr[5] == 1 else ">"
            if hdr[4] == 2:
                (phoff,) = struct.unpack_from(end + "Q", hdr, 0x20)
                phentsize, phnum = struct.unpack_from(end + "HH", hdr, 0x36)
                fmt = end + "IIQQQQ"  # type, flags, offset, vaddr, paddr, filesz
            else:
                (phoff,) = struct.unpack_from(end + "I", hdr, 0x1C)
                phentsize, phnum = struct.unpack_from(end + "HH", hdr, 0x2A)
                fmt = end + "IIIIII"  # type, offset, vaddr, paddr, filesz, memsz
            if phentsize < struct.calcsize(fmt):
                return None
            fh.seek(phoff)
            phdrs = fh.read(phentsize * min(phnum, 256))
            for i in range(len(phdrs) // phentsize):
                e = struct.unpack_from(fmt, phdrs, i * phentsize)
                if e[0] != PT_INTERP:
                    continue
                off, size = (e[2], e[5]) if hdr[4] == 2 else (e[1], e[4])
                fh.seek(off)
                name = fh.read(min(size, 4096)).split(b"\0", 1)[0]
                return name.decode("utf-8", "replace") or None
    except (OSError, struct.error, ValueError, OverflowError):
        return None
    return None


def compat_program(path, machine, store="/nix/store/"):
    """True when the file at `path` is a dynamically linked 32-bit program
    for `machine` (COMPAT_MACHINE): ELFCLASS32, that e_machine, e_type
    ET_EXEC or ET_DYN, and a PT_INTERP under `store` (it runs under a
    32-bit dynamic loader of the store). Statically linked images (boot
    ROMs, boot loader and kernel images that a package only carries) and
    relocatable objects (boot loader modules) are no programs the app runs;
    x32 and other 32-bit machines are not what the multiarch filter adds.
    A loader outside the store (/lib/ld-linux.so.2 of a program built for
    another distribution, /system/bin/linker) is not in a sandbox outside
    FHS mode, which has no /lib: execve() fails before the program makes a
    system call, with or without the multiarch filter."""
    try:
        with open(path, "rb") as fh:
            hdr = fh.read(20)
    except OSError:
        return False
    if len(hdr) < 20 or hdr[:4] != b"\x7fELF" or hdr[4] != 1 or hdr[5] not in (1, 2):
        return False
    e_type, e_machine = struct.unpack_from("<HH" if hdr[5] == 1 else ">HH", hdr, 16)
    if e_machine != machine or e_type not in (ET_EXEC, ET_DYN):
        return False
    interp = elf_interp(path)
    return interp is not None and interp.startswith(store)


def merge_ranges(spans, size):
    """(offset, size) spans clamped to [0, size), sorted and merged: every
    byte is searched at most once however many sections overlap."""
    clamped = []
    for off, n in spans:
        a, b = max(0, off), min(size, off + n)
        if b > a:
            clamped.append((a, b))
    out = []
    for a, b in sorted(clamped):
        if out and a <= out[-1][1]:
            out[-1] = (out[-1][0], max(out[-1][1], b))
        else:
            out.append((a, b))
    return [(a, b - a) for a, b in out]


def dlopen_names(mm, spans):
    """(names, more): the library names (lib*.so[.N], also as an absolute
    path) that stand alone as C strings in the [(start, end)] spans of
    `mm`, in order, at most MAX_DLOPEN; `more` is True when the bound left
    names out."""
    out = []
    for a, b in spans:
        i = mm.find(b".so", a, b)
        while i >= 0:
            lo = max(a, i - 256)
            z = mm.rfind(b"\0", lo, i)
            end = mm.find(b"\0", i, min(b, i + 32))
            if end > 0 and (z >= 0 or lo == a):
                m = DLOPEN_NAME_RE.fullmatch(mm[z + 1 if z >= 0 else lo : end])
                if m:
                    n = m.group().decode()
                    if n not in out:
                        if len(out) >= MAX_DLOPEN:
                            return out, True
                        out.append(n)
            i = mm.find(b".so", i + 3, b)
    return out, False


class Hit:
    """Protocol names and engine signatures found in one file, and how the
    scan reached it."""

    def __init__(
        self, real, protocols, program, chain, prog_root=None, signatures=frozenset(), exec_=True
    ):
        self.real = real
        self.protocols = protocols
        self.signatures = signatures  # engine.NEEDLES found
        self.program = program  # reached as a program (not as a library)
        self.chain = chain  # [real, ...] from the package's program to this file
        # every hop of the chain is an exec target (ExecScanner._exec_refs),
        # not a path a wrapper only names (an environment value, an argument)
        self.exec = exec_
        # store root of the program that loads this library
        self.prog_root = prog_root


class ExecScanner:
    """Finds privileged Wayland protocol names and browser-engine signatures
    (engine.py) in the programs a package runs: its executables, the store
    programs their wrapper scripts and binary wrappers exec (bounded chain),
    and the DT_NEEDED closure of every ELF reached. Only .rodata is searched
    where section headers exist. Results are cached per file for the
    lifetime of the scanner (one build)."""

    def __init__(self, store="/nix/store/"):
        # only files under it are read by wayland_window (tests: a fake store)
        self.store = store
        # store paths named in a wrapper, under `store`
        self._path_re = re.compile(
            PATH_RE.pattern.replace(b"/nix/store/", re.escape(store.encode()), 1)
        )
        self._hits = {}  # realpath -> frozenset(SEARCHED names found)
        self._elf = {}  # realpath -> parse_elf result
        # (marker, realpath) -> (marker found, dlopen names, a bound cut it)
        self._window = {}
        self._plugin_cache = {}  # (store root, own) -> (files, cut)
        # a typelib's shared library (an absolute store path; the library
        # names of one typelib are separated by commas)
        self._typelib_lib_re = self._path_re
        self._typelib_cache = {}  # directory -> _typelib_libs result
        self._imports = {}  # realpath -> X11_CONNECT_SYMBOLS it imports
        self._compat = {}  # (realpath, machine) -> compat_program result
        self._qt_xcb = {}  # realpath -> qt_xcb_in_code result
        self.files = 0
        self._budget = 0
        # the programs the last scan reached through exec targets only
        self.exec_reached = []

    def scan(self, entries, libraries=True):
        """entries: paths of executables. Returns [Hit] for every file with
        protocol names or engine signatures, in scan order. Without
        `libraries`, only programs are scanned (engine signatures count in
        programs only, engine.py)."""
        out = []
        # realpath -> how it was reached: "lib", "ref" (a program a wrapper
        # only names) or "exec"; a file is scanned again only to upgrade
        # "ref" to "exec"
        seen = {}
        self._budget = MAX_SCAN_BYTES
        self.exec_reached = []
        queue = [(p, 0, True, (), None, True) for p in entries]
        while queue:
            path, depth, follow, via, prog_root, exe = queue.pop(0)
            real = realpath(path)
            if not real.startswith("/nix/store/"):
                continue
            how = ("exec" if exe else "ref") if follow else "lib"
            prev = seen.get(real)
            if prev is not None and not (prev == "ref" and how == "exec"):
                continue
            seen[real] = how
            if len(seen) > MAX_FILES or self._budget <= 0:
                break
            chain = via + (real,)
            if follow:
                prog_root = store_root_of(real)
            if how == "exec":
                self.exec_reached.append(real)
            found, needed, refs = self._scan_file(real, follow)
            if found:
                protocols = self._protocols(found)
                signatures = frozenset(n for n in engine_mod.NEEDLES if n in found)
                if protocols or signatures:
                    out.append(
                        Hit(real, protocols, follow, list(chain), prog_root, signatures, exe)
                    )
            for lib in needed if libraries and prev is None else ():
                queue.append((lib, depth, False, chain, prog_root, False))
            if follow and depth < MAX_CHAIN:
                for r, r_exec in refs:
                    queue.append((r, depth + 1, True, chain, None, exe and r_exec))
        return out

    def signatures(self, path):
        """The engine signatures in one file (cached), without following
        anything from it."""
        real = realpath(path)
        if not real.startswith("/nix/store/"):
            return frozenset()
        self._budget = max(self._budget, MAX_FILE_BYTES)
        found = self._scan_file(real, False)[0]
        return frozenset(n for n in engine_mod.NEEDLES if n in found)

    def _scan_file(self, real, follow):
        """(SEARCHED names found, resolved DT_NEEDED libs, [(store path to
        follow, is an exec target)])."""
        try:
            st = os.stat(real)
            if not stat.S_ISREG(st.st_mode) or st.st_size == 0:
                return (), (), ()
            f = open(real, "rb")
        except OSError:
            return (), (), ()
        with f:
            try:
                mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
            except (OSError, ValueError):
                return (), (), ()
            with mm:
                self.files += 1
                if mm[:4] == b"\x7fELF":
                    info = self._elf.get(real)
                    if info is None:
                        info = parse_elf(mm) or ([], [], None)
                        self._elf[real] = info
                    needed, runpath, ranges = info
                    hits = self._hits.get(real)
                    if hits is None:
                        spans = ranges if ranges is not None else [(0, len(mm))]
                        hits = self._find(mm, spans, min(MAX_FILE_BYTES, self._budget))
                        self._budget -= min(MAX_FILE_BYTES, sum(n for _o, n in spans))
                        self._hits[real] = hits
                    libs = self._resolve_needed(real, needed, runpath)
                    refs = ()
                    if follow and st.st_size <= SMALL_ELF:
                        refs = self._exec_refs(mm[:], real, script=False)
                    return hits, libs, refs
                if follow and mm[:2] == b"#!" and st.st_size <= SCRIPT_MAX:
                    return (), (), self._exec_refs(mm[:], real, script=True)
        return (), (), ()

    @staticmethod
    def _search(mm, ranges, limit=MAX_FILE_BYTES):
        """Protocol names in the (merged) ranges, at most `limit` bytes."""
        return ExecScanner._protocols(ExecScanner._find(mm, ranges, limit))

    @staticmethod
    def _protocols(found):
        out = frozenset(n for n in PRIVILEGED_WAYLAND if n in found)
        if out and any(m in found for m in CATALOG_MARKERS):
            return frozenset()  # a protocol catalog: says nothing
        return out

    @staticmethod
    def _find(mm, ranges, limit=MAX_FILE_BYTES):
        """SEARCHED names in the (merged) ranges, at most `limit` bytes.
        One bytes.find per name over each range is linear and faster than a
        regex alternation (measured: 0.05 s vs 0.16 s for 16 MiB)."""
        spans = []
        whole = [(0, len(mm))]
        for off, size in merge_ranges(whole if ranges is None else ranges, len(mm)):
            if limit <= 0:
                break
            size = min(size, limit)
            spans.append((off, off + size))
            limit -= size

        def has(name):
            needle = name.encode()
            return any(mm.find(needle, a, b) >= 0 for a, b in spans)

        return frozenset(n for n in SEARCHED if has(n))

    @staticmethod
    def _resolve_needed(real, needed, runpath, store="/nix/store/"):
        return [p for _n, p in ExecScanner._resolve_names(real, needed, runpath, store) if p]

    @staticmethod
    def _resolve_names(real, needed, runpath, store="/nix/store/"):
        """[(name, the store file it resolves to in the RUNPATH, or None)]
        for the first MAX_NEEDED of `needed`."""
        out = []
        origin = os.path.dirname(real)
        dirs = [d.replace("$ORIGIN", origin).replace("${ORIGIN}", origin) for d in runpath]
        dirs = [d for d in dirs if d.startswith(store)]
        for n in needed[:MAX_NEEDED]:
            if "/" in n:
                cands = [n]
            else:
                cands = [os.path.join(d, n) for d in dirs[:MAX_RUNPATH]]
            out.append(
                (n, next((c for c in cands if c.startswith(store) and os.path.isfile(c)), None))
            )
        return out

    # -- Wayland client support (docs/wayland-only.md 2.6) -----------------

    def wayland_window(self, entries, root_lib=None):
        """(chain, complete) for the X11 policy: marker_chain with
        WAYLAND_WINDOW_MARKER, the first file that can open a Wayland
        window."""
        return self.marker_chain(entries, WAYLAND_WINDOW_MARKER, root_lib)

    def file_chooser_portal(self, entries, root_lib=None):
        """(chain, complete) for strictness = "narrowed": marker_chain with
        FILE_CHOOSER_PORTAL_MARKER, the first file that can call the
        FileChooser portal. Also follows the typelibs of the directories a
        wrapper names (typelibs=True): a Python or JavaScript GTK app
        loads its toolkit that way."""
        return self.marker_chain(entries, FILE_CHOOSER_PORTAL_MARKER, root_lib, typelibs=True)

    def marker_chain(self, entries, marker, root_lib=None, typelibs=False):
        """(chain, complete): `chain` is [real, ...] from
        one of `entries` (the app's programs) to the first file that has
        `marker` in its .rodata, None
        if no file has; `complete` is False when any bound cut the search
        short (files, bytes, chain hops, exec targets, DT_NEEDED, RUNPATH,
        dlopen() names, directory depth and entries, files per package).
        Searched, in this order: the programs and the store programs their
        wrapper scripts and binary wrappers exec (exec targets only, the
        meaning of Hit.exec; a program a wrapper only names, in an
        environment value or an argument, is not followed), the DT_NEEDED
        closure of every ELF reached and the libraries their .rodata names
        for dlopen() that resolve in their RUNPATH (nixpkgs adds the
        directories of dlopen()ed libraries there); then, with their
        closures: every ELF file of the package of a program reached (the
        app's own packages: a vendor build starts its real program from a
        script by a relative path, "$HERE/brave"), the shared objects under
        lib/ of the package of a library reached (plugins and backends a
        toolkit loads from its own package), and the shared objects a
        wrapper reached names: a library, or a directory under lib/
        (LD_LIBRARY_PATH, QT_PLUGIN_PATH: a Qt 5 app's Wayland platform
        plugin is only in an environment value). This search may be broader
        than what the app runs. For the X11 policy, finding the marker only
        removes X11, and a toolkit it cannot see is the fail-open case
        (docs/wayland-only.md 2.6); for strictness = "narrowed", finding it
        only removes broad filesystem grants (docs/security-tradeoffs.md
        4.14).

        `root_lib` (FHS mode): a function from a library name to the store
        file the FHS root's library directories hold under it, or None. A
        program in an FHS root finds most of its libraries there (the
        root's ld.so.cache), not in a RUNPATH: a DT_NEEDED or dlopen() name
        the RUNPATH does not resolve is looked up with it, and a DT_NEEDED
        name it does not resolve either cuts the search short (a library
        the search cannot see; wayland-only.md 2.6).

        `typelibs` (strictness = "narrowed" only; the X11 policy does not
        use it, so its result is unchanged): a directory a wrapper names
        that holds GObject introspection typelibs (GI_TYPELIB_PATH) has
        the shared library each typelib loads searched too, with the
        typelib in the chain (_typelib_libs)."""
        seen, roots, queued = set(), [], set()
        budget = MAX_SCAN_BYTES
        cut = False
        queue = [(p, 0, True, ()) for p in entries]
        while True:
            while queue:
                path, depth, follow, via = queue.pop(0)
                real = realpath(path)
                if real in seen or not real.startswith(self.store):
                    continue
                seen.add(real)
                if len(seen) > MAX_WINDOW_FILES or budget <= 0:
                    return None, False
                chain = via + (real,)
                elf, has, libs, refs, named, cost, short = self._window_file(
                    real, follow, budget, marker, root_lib
                )
                budget -= cost
                cut = cut or short
                if has:
                    return list(chain), True
                # a program the app runs: its whole package; a library: lib/
                key = (self._store_root(real), follow)
                if (elf or follow) and key not in queued:
                    queued.add(key)
                    roots.append((key, chain))
                for lib in libs:
                    queue.append((lib, depth, False, chain))
                # what a wrapper names: library directories and libraries
                for p in named:
                    if SO_NAME_RE.search(p):
                        queue.append((p, depth, False, chain))
                        continue
                    if typelibs:
                        found, short = self._typelib_libs(p)
                        cut = cut or short
                        for tl, lib in found:
                            queue.append((lib, depth, False, chain + (tl,)))
                    key = (p, False) if p == self._store_root(p) else (p, "dir")
                    if key not in queued:
                        queued.add(key)
                        roots.append((key, chain))
                if refs and depth >= MAX_CHAIN:
                    cut = True
                elif follow:
                    for r in refs:
                        queue.append((r, depth + 1, True, chain))
            if not roots:
                return None, not cut
            (root, own), chain = roots.pop(0)
            if own is False and (root, True) in queued:
                continue  # the whole package is searched already
            files, short = self._package_files(root, own)
            cut = cut or short
            queue = [(p, 0, False, chain) for p in files]

    def _typelib_libs(self, path):
        """([(typelib, shared library)], cut): the shared libraries that
        the GObject introspection typelibs directly in the directory
        `path` load, as absolute store paths that are files, in name
        order. Only files with TYPELIB_MAGIC count; at most MAX_TYPELIBS
        typelibs of at most MAX_TYPELIB_BYTES each, and MAX_TYPELIB_LIBS
        libraries per typelib, are read (`cut` when a bound left one
        out). A name that is not an absolute store path is not followed:
        nixpkgs writes absolute ones."""
        hit = self._typelib_cache.get(path)
        if hit is not None:
            return hit
        out, cut = [], False
        try:
            names = sorted(n for n in os.listdir(path) if n.endswith(TYPELIB_SUFFIX))
        except OSError:
            names = []
        if len(names) > MAX_TYPELIBS:
            names, cut = names[:MAX_TYPELIBS], True
        for n in names:
            real = realpath(os.path.join(path, n))
            if not real.startswith(self.store):
                continue
            try:
                with open(real, "rb") as f:
                    if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
                        continue
                    data = f.read(MAX_TYPELIB_BYTES + 1)
            except OSError:
                continue
            if not data.startswith(TYPELIB_MAGIC):
                continue
            if len(data) > MAX_TYPELIB_BYTES:
                data, cut = data[:MAX_TYPELIB_BYTES], True
            libs = []
            for m in self._typelib_lib_re.finditer(data):
                p = m.group(0).decode("ascii", "replace")
                if p in libs or not SO_NAME_RE.search(p) or not os.path.isfile(p):
                    continue
                if len(libs) >= MAX_TYPELIB_LIBS:
                    cut = True
                    break
                libs.append(p)
            out += [(real, p) for p in libs]
        self._typelib_cache[path] = (out, cut)
        return out, cut

    def _store_root(self, path):
        """The package tree (store root) of `path`."""
        rel = path[len(self.store) :].split("/", 1)[0]
        return self.store + rel

    @staticmethod
    def _run_targets(data, real, script):
        """(the store programs a wrapper runs, FOLLOW_MAX cut the list)."""
        refs = ExecScanner._exec_refs(data, real, script)
        return [p for p, run in refs if run], len(refs) >= FOLLOW_MAX

    def _window_file(self, real, follow, budget, marker=WAYLAND_WINDOW_MARKER, root_lib=None):
        """(is ELF, has the window marker, libraries to follow (DT_NEEDED and
        dlopen() names resolved), exec targets, library directories and
        libraries a wrapper names (_named_libs), bytes searched, a bound cut
        what was read from it). A file cut short by the scan's byte budget
        is not cached: that depends on what was searched before it."""
        none = (False, False, (), (), (), 0, False)
        try:
            st = os.stat(real)
            if not stat.S_ISREG(st.st_mode) or st.st_size == 0:
                return none
            f = open(real, "rb")
        except OSError:
            return none
        with f:
            try:
                mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
            except (OSError, ValueError):
                return none
            with mm:
                if mm[:4] != b"\x7fELF":
                    if follow and mm[:2] == b"#!" and st.st_size <= SCRIPT_MAX:
                        data = mm[:]
                        refs, many = self._run_targets(data, real, True)
                        named, more = self._named_libs(data, real)
                        return False, False, (), refs, named, 0, many or more
                    return none
                info = self._elf.get(real)
                if info is None:
                    info = parse_elf(mm) or ([], [], None)
                    self._elf[real] = info
                needed, runpath, ranges = info
                cost = 0
                cached = self._window.get((marker, real))
                if cached is None:
                    ranges = merge_ranges([(0, len(mm))] if ranges is None else ranges, len(mm))
                    total = sum(n for _o, n in ranges)
                    limit = min(MAX_FILE_BYTES, budget)
                    spans = []
                    for off, size in ranges:
                        size = min(size, limit - cost)
                        if size <= 0:
                            break
                        spans.append((off, off + size))
                        cost += size
                    has = any(mm.find(marker, a, b) >= 0 for a, b in spans)
                    names, more = dlopen_names(mm, spans) if not has else ((), False)
                    cached = (has, names, not has and (more or total > limit))
                    if has or total <= budget:
                        self._window[(marker, real)] = cached
                has, names, short = cached
                if not has and (len(needed) > MAX_NEEDED or len(runpath) > MAX_RUNPATH):
                    short = True
                libs = []
                for n, p in self._resolve_names(
                    real, list(needed) + [n for n in names if n not in needed], runpath, self.store
                ):
                    if p is None and root_lib is not None:
                        p = root_lib(n)
                        # a DT_NEEDED library the search cannot see (a
                        # dlopen() name may be optional)
                        short = short or (p is None and n in needed)
                    if p is not None:
                        libs.append(p)
                refs, named = (), ()
                if follow and st.st_size <= SMALL_ELF:
                    data = mm[:]
                    refs, many = self._run_targets(data, real, False)
                    named, more = self._named_libs(data, real)
                    short = short or many or more
                return True, has, libs, refs, named, cost, short

    def _named_libs(self, data, real):
        """(the store paths a wrapper names that may hold shared objects, a
        bound cut the list): libraries (SO_NAME_RE) and directories with a
        LIB_DIR_NAMES component, a bare store root for its lib/; at most
        MAX_NAMED_DIRS. Its own package is searched anyway. Of an ELF file,
        only the makeCWrapper command a binary wrapper embeds is read: the
        RUNPATH of an ordinary program (a JRE's `java` lists GTK 3 for a
        look and feel it may dlopen()) is not what a wrapper sets."""
        own = self._store_root(real)
        out = []
        if data[:4] == b"\x7fELF":
            start = data.find(b"makeCWrapper '")
            if start < 0:
                return out, False
            end = data.find(b"\0", start)
            data = data[start : end if end >= 0 else len(data)]
        for m in dict.fromkeys(self._path_re.findall(data)):
            p = m.decode("ascii", "replace")
            if not p.startswith(self.store) or self._store_root(p) == own:
                continue
            parts = p[len(self.store) :].split("/")[1:]
            if SO_NAME_RE.search(p):
                if not os.path.isfile(p):
                    continue
            elif parts and not LIB_DIR_NAMES & set(parts):
                continue
            elif not os.path.isdir(p if parts else p + "/lib"):
                continue
            if len(out) >= MAX_NAMED_DIRS:
                return out, True
            out.append(p)
        return out, False

    # -- X11-only evidence (docs/wayland-only.md 2.6) ----------------------

    def x11_client(self, entries):
        """(chain, symbol) for the X11 policy, or None: `chain` is [real,
        ...] from one of `entries` (the app's programs) to the first file
        that imports an X11 connection call (X11_CONNECT_SYMBOLS, elf_imports)
        and `symbol` the first such call it imports. Only code the app runs
        counts, in this order: (1) the programs and the store programs their
        wrapper scripts and binary wrappers exec (exec targets only, as in
        wayland_window; at most MAX_CHAIN hops); (2) the libraries directly
        in the DT_NEEDED list of an ELF program of 1 (not their own
        dependencies: Mesa's and libglvnd's GL libraries link libX11 into
        every GL program); (3) the ELF files of the packages of the programs
        of 1 (their own packages: a JDK's libawt_xawt.so next to its java
        launcher, a vendor build's program under opt/). Positive evidence
        only: what a bound leaves out is simply not found, and the caller
        then removes X11 (it only asks after a complete wayland_window
        search, which covers all of this and more)."""
        seen, roots, libs = set(), [], []
        queue = [(p, 0, ()) for p in entries]
        while queue:
            path, depth, via = queue.pop(0)
            real = realpath(path)
            if real in seen or not real.startswith(self.store):
                continue
            seen.add(real)
            if len(seen) > MAX_WINDOW_FILES:
                return None
            chain = via + (real,)
            syms, needed, refs = self._x11_file(real)
            if syms:
                return list(chain), syms[0]
            root = self._store_root(real)
            if root not in (r for r, _c in roots):
                roots.append((root, chain))
            libs += [(lib, chain) for lib in needed]
            if depth < MAX_CHAIN:
                queue += [(r, depth + 1, chain) for r in refs]
        candidates = libs + [
            (p, chain) for root, chain in roots for p in self._package_files(root, True)[0]
        ]
        for path, chain in candidates:
            real = realpath(path)
            if real in seen or not real.startswith(self.store):
                continue
            seen.add(real)
            if len(seen) > MAX_WINDOW_FILES:
                return None
            syms = self._x11_file(real, follow=False)[0]
            if syms:
                return list(chain) + [real], syms[0]
        return None

    def x11_forced(self, entries, env=None, source=None):
        """(chain, setter, name, value) for the X11 policy, or None: a
        backend variable of X11_BACKEND_VARS names X11 backends only
        (x11_only_value) when one of `entries` (the app's programs) reaches
        the program at the end of its wrapper chain. `env` is the app's
        own environment (the profile's: name -> value, None for unset),
        which the launcher sets before the first program starts; each
        wrapper's settings then apply in order, an inner wrapper's after an
        outer one's (wrapper_backend_env). `chain` is [real, ...] from the
        entry to that program, `setter` the wrapper that set the value, or
        `source` for a value of `env` (None: the app's environment; a
        desktop entry for an `env` in its Exec line). The chain is that of x11_client:
        wrapper scripts and binary wrappers and the store programs they
        exec (exec targets only, at most MAX_CHAIN hops). Positive evidence
        only: a chain the bound cuts gives nothing."""
        seen = set()
        start = {
            k: (v, source)
            for k, v in (env or {}).items()
            if k in X11_BACKEND_VARS and v is not None
        }
        queue = [(p, 0, (), start) for p in entries]
        while queue:
            path, depth, via, env = queue.pop(0)
            real = realpath(path)
            if real in seen or not real.startswith(self.store):
                continue
            seen.add(real)
            if len(seen) > MAX_WINDOW_FILES:
                return None
            chain = via + (real,)
            data, script = self._wrapper_data(real)
            refs = ()
            if data is not None:
                env = dict(env)
                for name, value in wrapper_backend_env(data, script):
                    if value is DEFAULT:
                        continue  # the value it has stays; unset: not known
                    env[name] = None if value is None else (value, real)
                refs = self._run_targets(data, real, script)[0]
            if refs:
                if depth < MAX_CHAIN:
                    queue += [(r, depth + 1, chain, env) for r in refs]
                continue
            for name in X11_BACKEND_VARS:
                hit = env.get(name)
                if hit is not None and x11_only_value(name, hit[0]):
                    return list(chain), hit[1], name, hit[0]
        return None

    def x11_forced_in_code(self, entries):
        """(chain, program, "QT_QPA_PLATFORM=<value>") for the X11 policy,
        or None: a program at the end of the wrapper chain of one of
        `entries` (as in x11_forced) selects Qt's xcb platform in its own
        code (qt_xcb_in_code) and Qt's xcb platform plugin is in its
        package or in the package of a library in its DT_NEEDED list
        (_ships_qt_xcb). Positive evidence only: a chain the bound cuts, a
        file it cannot read or a plugin a package bound leaves out gives
        nothing."""
        seen = set()
        queue = [(p, 0, ()) for p in entries]
        while queue:
            path, depth, via = queue.pop(0)
            real = realpath(path)
            if real in seen or not real.startswith(self.store):
                continue
            seen.add(real)
            if len(seen) > MAX_WINDOW_FILES:
                return None
            chain = via + (real,)
            refs = self._wrapper_targets(real)[0]
            if refs:
                if depth < MAX_CHAIN:
                    queue += [(r, depth + 1, chain) for r in refs]
                continue
            value = self._qt_xcb_value(real)
            if value is not None and self._ships_qt_xcb(real):
                return list(chain), real, f"{QT_PLATFORM_VAR}={value}"
        return None

    def _qt_xcb_value(self, real):
        """The xcb value (qt_xcb_in_code) a program sets, or None; cached.
        A file larger than MAX_FILE_BYTES is not read (no evidence), as in
        the other scans."""
        if real in self._qt_xcb:
            return self._qt_xcb[real]
        value = None
        try:
            small = os.path.getsize(real) <= MAX_FILE_BYTES
        except OSError:
            small = False
        if small and elf_interp(real) is not None:
            try:
                with open(real, "rb") as f:
                    mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
            except (OSError, ValueError):
                mm = None
            if mm is not None:
                with mm:
                    info = self._elf.get(real)
                    if info is None:
                        info = self._elf[real] = parse_elf(mm) or ([], [], None)
                    value = qt_xcb_in_code(mm, info[2])
        self._qt_xcb[real] = value
        return value

    def _ships_qt_xcb(self, real):
        """True when Qt's xcb platform plugin (QT_XCB_PLUGIN) is in the
        package of the program `real` (its own files, as x11_client
        searches them) or under lib/ of the package of a library in its
        DT_NEEDED list (qtbase's plugins)."""

        def has(files):
            return any(
                os.path.basename(p) == QT_XCB_PLUGIN[1]
                and os.path.basename(os.path.dirname(p)) == QT_XCB_PLUGIN[0]
                for p in files
            )

        if has(self._package_files(self._store_root(real), True)[0]):
            return True
        needed, runpath, _ranges = self._elf.get(real) or ([], [], None)
        roots = dict.fromkeys(
            self._store_root(lib) for lib in self._resolve_needed(real, needed, runpath, self.store)
        )
        return any(has(self._package_files(root, False)[0]) for root in roots)

    def _wrapper_data(self, real):
        """(contents, is a script) of a wrapper script or a binary wrapper
        (a small ELF file), (None, False) for anything else."""
        none = (None, False)
        try:
            st = os.stat(real)
            if not stat.S_ISREG(st.st_mode) or st.st_size == 0:
                return none
            with open(real, "rb") as f:
                head = f.read(4)
                if head[:2] == b"#!" and st.st_size <= SCRIPT_MAX:
                    script = True
                elif head == b"\x7fELF" and st.st_size <= SMALL_ELF:
                    script = False
                else:
                    return none
                f.seek(0)
                return f.read(), script
        except OSError:
            return none

    # -- 32-bit programs (docs/security-tradeoffs.md 1.3) -----------------

    def compat_programs(self, entries, machine, limit=MAX_COMPAT):
        """(found, cut) for the report: `found` lists, in search order, at
        most `limit` dynamically linked 32-bit programs (compat_program)
        among what the app runs: `entries` (its programs), the store
        programs their wrapper scripts and binary wrappers exec (exec
        targets only, at most MAX_CHAIN hops, as x11_client), and every ELF
        file and shared object of the packages of those programs (the app's
        own packages, _package_files). The packages of the libraries it
        links are not searched. `cut` is True when there may be more: more
        than `limit` found, or a bound left a file out (MAX_WINDOW_FILES, a
        chain over MAX_CHAIN hops, a wrapper with FOLLOW_MAX store paths,
        the package walk's bounds). Positive evidence
        only: launchers download most 32-bit code at run time, so finding
        none says nothing."""
        seen, roots, found = set(), [], []
        cut = False

        def add(real):
            nonlocal cut
            key = (real, machine)
            hit = self._compat.get(key)
            if hit is None:
                hit = self._compat[key] = compat_program(real, machine, self.store)
            if hit:
                if len(found) >= limit:
                    cut = True
                else:
                    found.append(real)

        queue = [(p, 0) for p in entries]
        while queue:
            path, depth = queue.pop(0)
            real = realpath(path)
            if real in seen or not real.startswith(self.store):
                continue
            seen.add(real)
            if len(seen) > MAX_WINDOW_FILES:
                return found, True
            add(real)
            root = self._store_root(real)
            if root not in roots:
                roots.append(root)
            refs, many = self._wrapper_targets(real)
            cut = cut or many
            if refs and depth >= MAX_CHAIN:
                cut = True
            elif refs:
                queue += [(r, depth + 1) for r in refs]
        for root in roots:
            files, short = self._package_files(root, True)
            cut = cut or short
            for p in files:
                if p in seen:
                    continue
                seen.add(p)
                if len(seen) > MAX_WINDOW_FILES:
                    return found, True
                add(p)
        return found, cut

    def _wrapper_targets(self, real):
        """(the store programs a wrapper script or a binary wrapper (a small
        ELF file) execs, FOLLOW_MAX cut that list); ((), False) for anything
        else."""
        data, script = self._wrapper_data(real)
        if data is None:
            return (), False
        return self._run_targets(data, real, script)

    def _x11_file(self, real, follow=True):
        """(X11_CONNECT_SYMBOLS the file imports, the libraries of its
        DT_NEEDED list resolved, the exec targets of a wrapper): only an
        ELF file imports; with `follow`, a script or a small ELF file is
        read for exec targets as well."""
        none = ([], (), ())
        try:
            st = os.stat(real)
            if not stat.S_ISREG(st.st_mode) or st.st_size == 0:
                return none
            f = open(real, "rb")
        except OSError:
            return none
        with f:
            try:
                mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
            except (OSError, ValueError):
                return none
            with mm:
                if mm[:4] != b"\x7fELF":
                    if follow and mm[:2] == b"#!" and st.st_size <= SCRIPT_MAX:
                        return [], (), self._run_targets(mm[:], real, True)[0]
                    return none
                syms = self._imports.get(real)
                if syms is None:
                    syms = self._imports[real] = elf_imports(mm, X11_CONNECT_SYMBOLS)
                if not follow:
                    return syms, (), ()
                info = self._elf.get(real)
                if info is None:
                    info = self._elf[real] = parse_elf(mm) or ([], [], None)
                needed, runpath, _ranges = info
                libs = self._resolve_needed(real, needed, runpath, self.store)
                refs = ()
                if st.st_size <= SMALL_ELF:
                    refs = self._run_targets(mm[:], real, False)[0]
                return syms, libs, refs

    def _package_files(self, root, own):
        """(files, cut): the files of the package `root` to search, sorted,
        at most MAX_PLUGINS. `own` True (the package of a program the app
        runs): its shared objects and every ELF file in it, OWN_DEPTH
        directories down. False (the package of a library): the shared
        objects under its lib/, PLUGIN_DEPTH directories down. "dir" (a
        directory a wrapper names): the shared objects in it, PLUGIN_DEPTH
        directories down. Links are followed into the store (a wrapper
        package links its program's files next to its own copy of the
        program). `cut` is True when a bound left a file to search out:
        more than MAX_PLUGINS, more than MAX_PLUGIN_ENTRIES directory
        entries listed, or such a file deeper than the depth bound (the
        walk goes on below it, without searching, only to find out; a deep
        tree of data files is no cut)."""
        hit = self._plugin_cache.get((root, own))
        if hit is not None:
            return hit
        found, have, entries, cut = [], set(), 0, False
        top = root if own is True else os.path.join(root, "lib") if own is False else root

        def wanted(fn, p):
            if SO_NAME_RE.search(fn) and os.path.isfile(p):
                return True
            return own is True and _is_elf_file(p)

        limit = OWN_DEPTH if own is True else PLUGIN_DEPTH
        for dirpath, dirnames, filenames in os.walk(top):
            dirnames.sort()
            entries += len(dirnames) + len(filenames)
            if entries > MAX_PLUGIN_ENTRIES:
                cut = True
                break
            deep = dirpath[len(top) :].count("/") > limit
            for fn in sorted(filenames):
                p = realpath(os.path.join(dirpath, fn))
                if p in have or not p.startswith(self.store) or not wanted(fn, p):
                    continue
                if deep or len(found) >= MAX_PLUGINS:
                    cut = True
                    break
                have.add(p)
                found.append(p)
            if cut:
                break
        self._plugin_cache[(root, own)] = (found, cut)
        return found, cut

    @staticmethod
    def _exec_targets(data, script):
        """The store paths a wrapper runs, as opposed to paths it only
        names. Script: a path in command position (SCRIPT_CMD_RE).
        Binary wrapper: the first argument of the makeCWrapper command it
        embeds (CWRAPPER_RE), its one execv target. Without that command:
        a path that is a C string of its own, not the value in a
        `NAME=value` or `--flag=value` string; the values it passes to
        setenv() are strings of their own as well, so these exec targets
        are a superset (docs/spawn.md 6.5)."""
        if script:
            return {m.group(1) for m in SCRIPT_CMD_RE.finditer(data)}
        m = CWRAPPER_RE.search(data)
        if m:
            return {m.group(1)}
        return {
            m.group(0) for m in PATH_RE.finditer(data) if m.start() == 0 or data[m.start() - 1] == 0
        }

    @staticmethod
    def _exec_refs(data, real, script):
        """[(store program the wrapper names, is an exec target)]."""
        own = real[:44]
        out = []
        targets = ExecScanner._exec_targets(data, script)
        for m in dict.fromkeys(PATH_RE.findall(data)):
            p = m.decode("ascii", "replace")
            if p.count("/") < 4 or ".so" in os.path.basename(p):
                continue  # a bare store root (directory) or a library
            if p.startswith(own) and realpath(p) == real:
                continue
            if _is_exec_file(p):
                out.append((p, m in targets))
                if len(out) >= FOLLOW_MAX:
                    break
        return out


def wrapper_backend_env(data, script):
    """[(name, value)] in order: what a wrapper sets the backend variables
    of X11_BACKEND_VARS to (docs/wayland-only.md 2.6). `value` is the
    literal value set, DEFAULT for a default (the value the variable
    already has stays), or None: unset, or set to a value the build cannot
    know (an expansion). A script's assignments and unsets
    (SCRIPT_ASSIGN_RE, SCRIPT_UNSET_RE) count in the order of the text,
    also in a branch of a conditional, but not in a comment; a binary wrapper's come from the
    makeCWrapper command it embeds (CWRAPPER_SET_RE)."""
    out = []
    if script:
        # comments say nothing (SCRIPT_COMMENT_RE); same length keeps offsets
        data = SCRIPT_COMMENT_RE.sub(lambda m: b" " * len(m.group()), data)
        for m in SCRIPT_ASSIGN_RE.finditer(data):
            if m.group("n"):
                value = next((v for v in m.group("q", "dq", "b") if v is not None), b"")
                out.append((m.start(), m.group("n").decode(), value.decode("utf-8", "replace")))
            elif m.group("dn"):
                out.append((m.start(), m.group("dn").decode(), DEFAULT))
            else:
                out.append((m.start(), m.group("rn").decode(), None))
        for m in SCRIPT_UNSET_RE.finditer(data):
            for n in m.group(1).split():
                if n.decode("ascii", "replace") in X11_BACKEND_VARS:
                    out.append((m.start(), n.decode(), None))
        return [(n, v) for _o, n, v in sorted(out, key=lambda e: e[0])]
    start = data.find(b"makeCWrapper '")
    if start < 0:
        return out
    end = data.find(b"\0", start)
    for m in CWRAPPER_SET_RE.finditer(data[start : end if end >= 0 else len(data)]):
        if m.group(4):
            out.append((m.group(4).decode(), None))
        elif m.group(1) == b"set":
            out.append((m.group(2).decode(), m.group(3).decode("utf-8", "replace")))
        else:
            out.append((m.group(2).decode(), DEFAULT))
    return out


def qt_xcb_in_code(mm, ranges):
    """The value (`xcb`, `xcb:<options>`) to which the ELF image `mm` sets
    QT_QPA_PLATFORM in its own code, or None (docs/wayland-only.md 2.6):
    in its .rodata (`ranges`, [(offset, size)]; None: the whole file), the
    C string QT_QPA_PLATFORM=xcb, or the C string QT_QPA_PLATFORM with the
    C string xcb starting at most QT_XCB_NEAR bytes before or after it.
    None for a binary wrapper (its makeCWrapper command is what counts,
    wrapper_backend_env) and for a file that carries QtGui's own platform
    selection (QT_OWN_SELECTION)."""
    spans = [(0, len(mm))] if ranges is None else ranges
    found = None
    for off, size in spans:
        data = b"\0" + mm[off : off + size]
        if b"makeCWrapper '" in data or QT_OWN_SELECTION in data:
            return None
        if found is not None:
            continue
        m = QT_PLATFORM_ASSIGN_RE.search(data)
        if m:
            found = m.group(1)
            continue
        for name in QT_PLATFORM_NAME_RE.finditer(data):
            lo = max(0, name.start() - QT_XCB_NEAR)
            hi = name.start() + QT_XCB_NEAR
            near = []
            for x in QT_XCB_RE.finditer(data, lo):
                if x.start() > hi:
                    break
                near.append(x)
            if near:
                found = min(near, key=lambda x: abs(x.start() - name.start())).group(1)
                break
    if found is None:
        return None
    if ranges is not None and (mm.find(b"makeCWrapper '") >= 0 or mm.find(QT_OWN_SELECTION) >= 0):
        return None
    return found.decode("utf-8", "replace")


def x11_only_value(name, value):
    """True if `value` of the backend variable `name` (X11_BACKEND_VARS)
    names X11 backends only: every entry of its list, without the options
    after a colon and without case, is an X11 backend name, and the list
    is not empty."""
    sep, x11 = X11_BACKEND_VARS[name]
    items = [i.split(":", 1)[0].strip().lower() for i in value.split(sep)]
    return bool(items) and all(i in x11 for i in items)


def wayland_signal(hits, own_roots):
    """(families, [(Hit, the families it added)]) of a scan, by the A1 rule
    (architecture.md 5.1.1): protocol names in a file reached as a program
    (the package's executables, its entries' Exec targets, the programs
    their wrappers exec) or in a library of the package's own outputs (or
    of the same package as the program that loads it) count in full; a
    library of another package adds at most one family, and only if it
    shares none with what was already counted. Toolkit libraries that
    implement several privileged protocols (gtk-layer-shell >= 0.10 and
    gtk4-layer-shell >= 1.1 carry layer shell and session lock) are linked
    by ordinary apps."""

    def full(h):
        root = store_root_of(h.real)
        return h.program or root in own_roots or root == h.prog_root

    fams, used = set(), []
    for h in hits:
        if full(h):
            f = set(wayland_families(h.protocols))
            if f - fams:
                used.append((h, sorted(f - fams)))
            fams |= f
    for h in hits:
        if full(h):
            continue
        f = wayland_families(h.protocols)
        if f and not set(f) & fams:
            fams.add(f[0])
            used.append((h, [f[0]]))
    return sorted(fams), used


def chain_text(chain, own_roots):
    """'bin/x -> other-1.0/bin/.x-wrapped (another package)'."""
    parts = []
    for real in chain:
        root = store_root_of(real)
        if root in own_roots and len(real) > len(root):
            parts.append(shown(real[len(root) + 1 :]))
        else:
            parts.append(short(real) + " (another package)")
    return " -> ".join(parts)


def unit_entries(text):
    """(section, key, value) of each assignment of a unit file, read with
    systemd's own line rules (wrap.unit_lines: a backslash at the end of a
    line continues it, comment lines are dropped, also inside a
    continuation). A key split over lines is the key systemd sees."""
    from .wrap import unit_lines  # wrap imports this module

    section = None
    for raw in unit_lines(text):
        line = raw.strip(UNIT_WS)
        if line.startswith("["):
            section = line
            continue
        if "=" not in line or line.startswith(("#", ";")):
            continue
        k, v = (x.strip(UNIT_WS) for x in line.split("=", 1))
        yield section, k, v


# systemd's WHITESPACE
UNIT_WS = " \t\n\r"


def unit_session_binding(text):
    """'Key=target' of the first graphical-session binding of a unit, or None."""
    for section, k, v in unit_entries(text):
        keys = UNIT_BIND_KEYS if section == "[Unit]" else UNIT_INSTALL_KEYS
        if section in ("[Unit]", "[Install]") and k in keys:
            for t in v.split():
                if GRAPHICAL_TARGET_RE.match(t):
                    return f"{k}={t}"
    return None


def unit_socket_activated(fn, text, sockets):
    """True if a service unit is started by a socket unit of its own (the
    package ships `<name>.socket`, or the unit requires or binds to
    `%N.socket` / `<name>.socket`): an app's on-demand server mode (a
    terminal's server, say), not a part of the session, even when its
    [Install] section names the graphical session."""
    if not fn.endswith(".service"):
        return False
    sock = fn[: -len(".service")] + ".socket"
    if sock in sockets:
        return True
    for section, k, v in unit_entries(text):
        if section != "[Unit]":
            continue
        if k in ("Requires", "BindsTo", "Requisite") and any(
            t in ("%N.socket", sock) for t in v.split()
        ):
            return True
    return False


def unit_bus_name(text):
    """BusName= of a unit's [Service] section (a D-Bus activated service
    unit), or None."""
    for section, k, v in unit_entries(text):
        if section == "[Service]" and k == "BusName" and v:
            return v
    return None
