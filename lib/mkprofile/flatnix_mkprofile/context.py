# SPDX-License-Identifier: GPL-3.0-or-later
#
# Derived from Flatpak (https://github.com/flatpak/flatpak), which is
# LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
# by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
#
# Port of the permission ("context") parts of Flatpak's
# common/flatpak-context.c and common/flatpak-usb.c (flatpak @ 7f83d9ed,
# 1.19.5 dev): finish-args parsing, metadata loading, layer merging and the
# flattened serialization that flatnix profiles use.
#
# Copyright (C) 2014-2018 Red Hat, Inc (original C code)
# Copyright (C) flatnix contributors (Python port)
#
# Only the build-time subset is ported: nothing here touches the host.

import fnmatch
import json
import os
import re

SHARES = ["network", "ipc"]
SOCKETS = [
    "x11",
    "wayland",
    "pulseaudio",
    "session-bus",
    "system-bus",
    "fallback-x11",
    "ssh-auth",
    "pcsc",
    "cups",
    "gpg-agent",
    "inherit-wayland-socket",
]
DEVICES = ["dri", "all", "kvm", "shm", "input", "usb"]
FEATURES = ["devel", "multiarch", "bluetooth", "canbus", "per-app-dev-shm"]
SPECIAL_FILESYSTEMS = ["home", "host", "host-etc", "host-os", "host-reset", "host-root"]
CONDITIONS = [
    "true",
    "false",
    "has-input-device",
    "has-usb-device",
    "has-wayland",
    "has-usb-portal",
]

XDG_USER_DIR_PREFIXES = [
    "xdg-desktop",
    "xdg-documents",
    "xdg-download",
    "xdg-music",
    "xdg-pictures",
    "xdg-public-share",
    "xdg-templates",
    "xdg-videos",
]
XDG_DIR_PREFIXES = ["xdg-data", "xdg-cache", "xdg-config"]

POLICIES = ["none", "see", "talk", "own"]

# flatnix: xdg-run/<sub> whose first component is one of these is refused
# (architecture.md 5.3): it would expose other instances' identity files and
# proxy sockets.
REFUSED_XDG_RUN = {".flatpak", ".flatpak-helper", ".dbus-proxy", ".flatnix", "flatpak-info"}
REFUSED_RUNTIME_SUBDIRS = {".flatpak", ".flatpak-helper", ".dbus-proxy", ".flatnix"}
_RUN_USER_RE = re.compile(r"^/run(/user(/[0-9]+)?)?\Z")
_RUN_USER_SUB_RE = re.compile(r"^/run/user/[0-9]+/([^/]+)(/|$)")

_DBUS_NAME_RE = re.compile(r"^[A-Za-z_-][A-Za-z0-9_-]*(\.[A-Za-z_-][A-Za-z0-9_-]*)+\Z")
APP_ID_RE = re.compile(
    r"^[A-Za-z_][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)+\.[A-Za-z_-][A-Za-z0-9_-]*\Z"
)
ENV_NAME_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*\Z")


class ContextError(Exception):
    """Invalid permission input (Flatpak would refuse the option)."""


def is_valid_app_id(s):
    return isinstance(s, str) and len(s) <= 255 and APP_ID_RE.match(s) is not None


def _ascii_control(s):
    return any(ord(c) < 0x20 or ord(c) == 0x7F for c in s)


def is_keyfile_key_name(k):
    """The launcher's keyfile::is_key_name: g_key_file_is_key_name narrowed
    to names that survive g_key_file_to_data and a reload (no ASCII control
    character, no leading '#'; a [locale] suffix of ASCII alphanumerics and
    -_.@)."""
    if _ascii_control(k) or k.startswith("#"):
        return False
    end = min([i for i in (k.find("="), k.find("["), k.find("]")) if i >= 0], default=len(k))
    name, rest = k[:end], k[end:]
    if not name or name.startswith(" ") or name.endswith(" "):
        return False
    if not rest:
        return True
    if not (rest.startswith("[") and rest.endswith("]")):
        return False
    loc = rest[1:-1]
    return all((c.isascii() and c.isalnum()) or c in "-_.@" for c in loc)


def is_valid_env_name(k):
    """The launcher's context::is_valid_env_name: a name /.flatpak-info's
    [Environment] group can hold as written (no '=', no '[')."""
    return "=" not in k and "[" not in k and is_keyfile_key_name(k)


def is_valid_policy_key(key):
    """The launcher's context::is_valid_policy_key: SUBSYSTEM.KEY that
    /.flatpak-info's [Policy SUBSYSTEM] group can hold and --add-policy
    reads back."""
    sub, sep, k = key.partition(".")
    if not sep or not sub or "=" in sub:
        return False
    group = "Policy " + sub
    if "[" in group or "]" in group or _ascii_control(group):
        return False
    return is_keyfile_key_name(k) and "[" not in k and "]" not in k


def verify_dbus_name(name):
    """flatpak_verify_dbus_name: g_dbus_is_name && !unique, optional '.*'."""
    part = name[:-2] if name.endswith(".*") else name
    if len(part) > 255 or not _DBUS_NAME_RE.match(part):
        raise ContextError(f"Invalid dbus name {name}")


def validate_path_characters(path):
    """flatpak_validate_path_characters: only characters for which
    g_unichar_isgraph() is true, or spaces (unichar.py, from GLib's tables):
    no controls, format characters (soft hyphen, zero-width and bidirectional
    controls), other space separators, surrogates (not UTF-8) or unassigned
    code points."""
    from .unichar import is_graph

    for ch in path:
        if ch != " " and not is_graph(ch):
            raise ContextError(f"Non-graphical character {ch!r} in path {path!r}")


# ---------------------------------------------------------------------------
# FlatpakPermission / permissions hash table


class Permission:
    __slots__ = ("allowed", "reset", "conditionals", "_dic", "_dic_reset", "_dic_conds")

    def __init__(self):
        self.allowed = False
        self.reset = False
        self.conditionals = []
        self._dic = False
        self._dic_reset = False
        self._dic_conds = []

    def dup(self):
        p = Permission()
        p.allowed = self.allowed
        p.reset = self.reset
        p.conditionals = list(self.conditionals)
        return p

    def set_not_allowed(self):
        self.allowed = False
        self.reset = True
        self.conditionals = []

    def set_allowed(self):
        self.allowed = True
        self.reset = True
        self.conditionals = []

    def set_allowed_if(self, condition):
        if self.allowed:
            return
        if condition in self.conditionals:
            return
        self.conditionals.append(condition)
        self.conditionals.sort()

    def deserialize(self, negated, condition):
        if condition is None:
            if negated:
                self.allowed = False
                self.reset = True
            else:
                self._dic = True
                self._dic_reset = self.reset
                self.conditionals, self._dic_conds = self._dic_conds, self.conditionals
                self.allowed = True
                self.reset = True
        else:
            if self._dic:
                self.allowed = False
                self.reset = self._dic_reset
                self._dic = False
                self._dic_conds, self.conditionals = self.conditionals, self._dic_conds
                self._dic_conds = []
            self.conditionals.append(condition)
            self.conditionals.sort()

    def merge(self, other):
        if other.reset:
            self.reset = True
            self.conditionals = []
        self.allowed = other.allowed
        for c in other.conditionals:
            if c not in self.conditionals:
                self.conditionals.append(c)
        self.conditionals.sort()
        # An unconditional grant can still carry conditionals here: Flatpak's
        # deserialization swaps them back in when the bare name repeats
        # (["if:x11:c", "x11", "x11"]). They are inert while allowed (the
        # serializers and compute_allowed look at allowed first).


class Permissions:
    """GHashTable name -> FlatpakPermission."""

    def __init__(self, names):
        self.names = names
        self.table = {}

    def ensure(self, name):
        p = self.table.get(name)
        if p is None:
            p = Permission()
            self.table[name] = p
        return p

    def from_strv(self, strv):
        """flatpak_permissions_from_strv."""
        for item in strv:
            tokens = item.split(":", 2)
            negated = False
            condition = None
            if tokens[0] == "if":
                if len(tokens) != 3:
                    raise ContextError(f"Invalid permission syntax: {item}")
                name, condition = tokens[1], tokens[2]
            else:
                if len(tokens) != 1:
                    raise ContextError(f"Invalid permission syntax: {item}")
                name = tokens[0]
                if name.startswith("!"):
                    negated = True
                    name = name[1:]
            self.ensure(name).deserialize(negated, condition)

    def merge(self, other):
        x11 = other.table.get("x11")
        if x11 is not None and x11.reset:
            self.table.pop("fallback-x11", None)
        for name, op in other.table.items():
            p = self.table.get(name)
            if p is not None:
                p.merge(op)
            else:
                self.table[name] = op.dup()

    def profile_list(self):
        """Serialization used in flatnix profiles: Flatpak's canonical
        (strcmp-sorted) order; unconditionally allowed -> name, conditional
        -> if:name:cond (without Flatpak's backwards-compat bare name, which
        the profile semantics would treat as an unconditional grant);
        disallowed -> nothing."""
        out = []
        for name in sorted(self.table):
            p = self.table[name]
            if p.allowed:
                out.append(name)
            else:
                for c in p.conditionals:
                    out.append(f"if:{name}:{c}")
        return out

    def to_strv(self, flatten):
        """flatpak_permissions_to_strv (exact Flatpak keyfile serialization)."""
        out = []
        for name in sorted(self.table):
            p = self.table[name]
            if p.allowed:
                out.append(name)
            elif p.conditionals:
                if p.reset and not flatten:
                    out.append("!" + name)
                out.append(name)
                out.extend(f"if:{name}:{c}" for c in p.conditionals)
            elif not flatten:
                out.append("!" + name)
        return out

    def allows_unconditionally(self, name):
        p = self.table.get(name)
        return bool(p and p.allowed)

    def may_allow(self, name):
        """Whether the launcher can grant `name` at some launch: allowed,
        or a conditional that can hold (launcher compute_allowed: `true`
        always holds, has-wayland and has-usb-portal depend on the session,
        and false, has-input-device and has-usb-device always evaluate to
        false, so only their negations hold). For report lines, which
        must not miss a grant."""
        p = self.table.get(name)
        if p is None:
            return False
        if p.allowed:
            return True
        for c in p.conditionals:
            negated = c.startswith("!")
            base = c[1:] if negated else c
            if base not in CONDITIONS:
                continue
            if base in ("has-wayland", "has-usb-portal") or negated != (base == "true"):
                return True
        return False


# ---------------------------------------------------------------------------
# filesystems

MODE_NONE, MODE_RO, MODE_RW, MODE_CREATE = 0, 1, 2, 3


def _parse_filesystem_flags(filesystem, negated, strict=False):
    s = []
    i = 0
    n = len(filesystem)
    while i < n and filesystem[i] != ":":
        if filesystem[i] == "\\":
            i += 1
            if i < n:
                s.append(filesystem[i])
                i += 1
        else:
            s.append(filesystem[i])
            i += 1
    s = "".join(s)
    mode = MODE_NONE if negated else MODE_RW
    reset = False
    if s == "host-reset":
        reset = True
        if not negated:
            raise ContextError(f'Filesystem token "{s}" is only applicable for --nofilesystem')
        if i < n:
            raise ContextError(f'Filesystem token "{s}" cannot be used with a suffix')
    if i < n and filesystem[i] == ":":
        suffix = filesystem[i + 1 :]
        if suffix == "ro":
            mode = MODE_RO
        elif suffix == "rw":
            mode = MODE_RW
        elif suffix == "create":
            mode = MODE_CREATE
        elif suffix == "reset":
            reset = True
        elif suffix != "":
            # Flatpak: g_warning ("Unexpected filesystem suffix %s, ignoring"),
            # i.e. the grant becomes read-write. Declarative overrides are
            # strict: a typo such as ":rwx" or ":RO" must not widen access.
            if strict:
                raise ContextError(
                    f'Unexpected filesystem suffix ":{suffix}" in {filesystem!r}'
                    " (valid: :ro, :rw, :create, and :reset with --nofilesystem=host)"
                )
        if negated and mode != MODE_NONE:
            mode = MODE_NONE
        if reset:
            if not negated:
                raise ContextError(f'Filesystem suffix "{suffix}" only applies to --nofilesystem')
            if s != "host":
                raise ContextError(
                    f'Filesystem suffix "{suffix}" can only be applied to --nofilesystem=host'
                )
            s += "-reset"
    return s, mode


def _is_xdg_user_dir_string(fs):
    slash = fs.find("/")
    prefix = fs if slash < 0 else fs[:slash]
    rest = "" if slash < 0 else fs[slash:].lstrip("/")
    if prefix in XDG_USER_DIR_PREFIXES or prefix in XDG_DIR_PREFIXES:
        return True
    if prefix == "xdg-run" and rest != "":
        return True
    return False


def parse_filesystem(filesystem_and_mode, negated, strict=False):
    """flatpak_context_parse_filesystem -> (filesystem, mode). strict: an
    unknown ":suffix" is an error instead of Flatpak's warning."""
    validate_path_characters(filesystem_and_mode)
    fs, mode = _parse_filesystem_flags(filesystem_and_mode, negated, strict)
    if fs.endswith("/..") or "/../" in fs:
        raise ContextError(f'Filesystem location "{fs}" contains ".."')
    if "/" in fs:
        # Convert "//" and "/./" to "/"
        out = []
        i = 0
        while i < len(fs):
            c = fs[i]
            out.append(c)
            if c == "/":
                while True:
                    if fs[i + 1 : i + 2] == "/":
                        i += 1
                    elif fs[i + 1 : i + 3] == "./":
                        i += 2
                    else:
                        break
            i += 1
        fs = "".join(out)
        # Eliminate trailing "/." or "/"
        while True:
            k = fs.rfind("/")
            if k >= 0 and ((k != 0 and k == len(fs) - 1) or fs[k + 1 :] == "."):
                fs = fs[:k]
            else:
                break
        if fs == "/":
            raise ContextError(
                "--filesystem=/ is not available, use --filesystem=host for a similar result"
            )
        # [+] "host-reset/" only becomes the reset marker here, after the
        # token check in _parse_filesystem_flags: the same rule applies
        # (Flatpak grants nothing for it; taken as it was, it would be host)
        if fs == "host-reset" and not negated:
            raise ContextError(
                'Filesystem token "host-reset" is only applicable for --nofilesystem'
            )
    if (
        fs in SPECIAL_FILESYSTEMS
        or _is_xdg_user_dir_string(fs)
        or fs.startswith("~/")
        or fs.startswith("/")
    ):
        return fs, mode
    if fs == "~":
        return "home", mode
    if fs.startswith("home/"):
        return "~/" + fs[5:], mode
    raise ContextError(
        f"Unknown filesystem location {fs}, valid locations are: "
        "host, host-os, host-etc, host-root, home, xdg-*[/...], ~/dir, /dir"
    )


def unparse_filesystem_flags(path, mode):
    s = path.replace("\\", "\\\\").replace(":", "\\:")
    if mode == MODE_RO:
        s += ":ro"
    elif mode == MODE_CREATE:
        s += ":create"
    elif mode == MODE_NONE:
        s = "!" + s
        # [+] only the host-reset marker is host:reset: a hidden path that
        # merely ends in -reset is written as itself (the launcher's port)
        if s == "!host-reset":
            s = "!host:reset"
    return s


def canonical_host_path(p):
    """Collapse '//' and '/./' and map /var/run (a symlink to /run on
    NixOS and every systemd distribution) to /run, so that refusals cannot
    be bypassed by spelling."""
    p = re.sub(r"/(\./)+", "/", p)
    p = re.sub(r"/\.$", "", p)
    p = re.sub(r"/+", "/", p)
    if len(p) > 1:
        p = p.rstrip("/")
    if p == "/var/run" or p.startswith("/var/run/"):
        p = "/run" + p[len("/var/run") :]
    return p


def refused_filesystem_reason(fs):
    """flatnix-specific refusal (architecture.md 5.3). Returns a reason or None."""
    if fs.startswith("xdg-run/"):
        first = fs[len("xdg-run/") :].split("/", 1)[0]
        if first in REFUSED_XDG_RUN:
            return f"xdg-run/{first} exposes flatpak/flatnix instance or proxy state"
    if fs.startswith("/"):
        fs = canonical_host_path(fs)
        if _RUN_USER_RE.match(fs):
            return f"{fs} contains $XDG_RUNTIME_DIR/.flatpak and .dbus-proxy"
        m = _RUN_USER_SUB_RE.match(fs)
        if m and m.group(1) in REFUSED_RUNTIME_SUBDIRS:
            return f"{fs} lies under $XDG_RUNTIME_DIR/{m.group(1)}"
    return None


# ---------------------------------------------------------------------------
# USB queries (flatpak-usb.c)


def _hex(value, length):
    if len(value) != length or not re.fullmatch(r"[0-9A-Fa-f]+", value):
        return None
    return int(value, 16)


def parse_usb_query(data):
    """flatpak_usb_parse_usb; returns the canonical printed query."""
    parts = data.split("+")
    if data == "":
        raise ContextError("Empty USB query")
    printed = []
    types = []
    for rule in parts:
        split = rule.split(":")
        if len(split) > 3:
            raise ContextError("USB device queries must be in the form TYPE:DATA")
        t = split[0]
        if t == "all":
            if len(split) != 1:
                raise ContextError("USB device query 'all' must not have data")
            printed.append("all")
        elif t == "cls":
            if len(split) < 3:
                raise ContextError(
                    "USB query rule 'cls' must be in the form CLASS:SUBCLASS or CLASS:*"
                )
            c = _hex(split[1], 2)
            if c is None:
                raise ContextError("Invalid USB class")
            if split[2] == "*":
                printed.append(f"cls:{c:02x}:*")
            else:
                sc = _hex(split[2], 2)
                if sc is None:
                    raise ContextError("Invalid USB subclass")
                printed.append(f"cls:{c:02x}:{sc:02x}")
        elif t == "dev":
            v = _hex(split[1], 4) if len(split) == 2 else None
            if v is None:
                raise ContextError(
                    "USB query rule 'dev' must have a valid 4-digit hexadecimal product id"
                )
            printed.append(f"dev:{v:04x}")
        elif t == "vnd":
            v = _hex(split[1], 4) if len(split) == 2 else None
            if v is None:
                raise ContextError(
                    "USB query rule 'vnd' must have a valid 4-digit hexadecimal vendor id"
                )
            printed.append(f"vnd:{v:04x}")
        else:
            raise ContextError(f"Unknown USB query rule {t}")
        if t in types:
            raise ContextError("Multiple USB query rules of the same type is not supported")
        types.append(t)
    if "all" in types and len(types) > 1:
        raise ContextError("'all' must not contain extra query rules")
    if "dev" in types and "vnd" not in types:
        raise ContextError("USB queries with 'dev' must also specify vendors")
    return "+".join(printed)


# ---------------------------------------------------------------------------
# FlatpakContext


class Context:
    def __init__(self):
        self.shares = Permissions(SHARES)
        self.sockets = Permissions(SOCKETS)
        self.devices = Permissions(DEVICES)
        self.features = Permissions(FEATURES)
        self.filesystems = {}  # insertion-ordered: path -> mode
        self.persistent = {}
        self.env = {}  # name -> str | None (unset)
        self.session_bus = {}
        self.system_bus = {}
        self.a11y_bus = {}
        self.generic_policy = {}  # "subsystem.key" -> [values]
        self.usb_enumerable = {}
        self.usb_hidden = {}

    # -- helpers ----------------------------------------------------------

    def take_filesystem(self, fs, mode):
        if fs == "host-reset":
            # Flatpak: g_return_if_fail (mode == FLATPAK_FILESYSTEM_MODE_NONE)
            if mode != MODE_NONE:
                return
            self.filesystems.pop("host", None)
            self.filesystems["host"] = mode
        self.filesystems.pop(fs, None)
        self.filesystems[fs] = mode

    def set_persistent(self, path):
        normalized = path.rstrip("/")
        if normalized == "":
            return
        validate_path_characters(normalized)
        self.persistent[normalized] = True

    def apply_generic_policy(self, key, value):
        assert "." in key
        old = self.generic_policy.get(key, [])
        cmp2 = value[1:] if value.startswith("!") else value
        new = [o for o in old if (o[1:] if o.startswith("!") else o) != cmp2]
        new.append(value)
        self.generic_policy[key] = new

    # -- finish-args ------------------------------------------------------

    def _perm_option(self, table, names, kind, value, how):
        if how == "if":
            parts = value.split(":", 1)
            if len(parts) != 2:
                raise ContextError(f"Invalid syntax for --{kind}-if: {value}")
            name, cond = parts
        else:
            name = value
        if name not in names:
            raise ContextError(
                "Unknown {} type {}, valid types are: {}".format(kind, name, ", ".join(names))
            )
        if how == "if":
            if table is self.sockets and name == "fallback-x11":
                raise ContextError("fallback-x11 can not be conditional")
            # [+] as the launcher's port: Flatpak takes any condition and
            # never grants an unknown one, so a typo would silently drop
            # the grant (the Flathub layer drops such entries instead)
            if (cond[1:] if cond.startswith("!") else cond) not in CONDITIONS:
                raise ContextError(f"Unknown condition {cond}")
            table.ensure(name).set_allowed_if(cond)
        elif how == "allow":
            table.ensure(name).set_allowed()
        else:
            table.ensure(name).set_not_allowed()

    def apply_option(self, opt, value):
        """One context option (flatpak_context_get_option_entries)."""
        perm_opts = {
            "share": (self.shares, SHARES, "share", "allow"),
            "unshare": (self.shares, SHARES, "share", "deny"),
            "share-if": (self.shares, SHARES, "share", "if"),
            "socket": (self.sockets, SOCKETS, "socket", "allow"),
            "nosocket": (self.sockets, SOCKETS, "socket", "deny"),
            "socket-if": (self.sockets, SOCKETS, "socket", "if"),
            "device": (self.devices, DEVICES, "device", "allow"),
            "nodevice": (self.devices, DEVICES, "device", "deny"),
            "device-if": (self.devices, DEVICES, "device", "if"),
            "allow": (self.features, FEATURES, "feature", "allow"),
            "disallow": (self.features, FEATURES, "feature", "deny"),
            "allow-if": (self.features, FEATURES, "feature", "if"),
        }
        if opt in perm_opts:
            table, names, kind, how = perm_opts[opt]
            self._perm_option(table, names, kind, value, how)
        elif opt == "filesystem":
            fs, mode = parse_filesystem(value, False)
            self.take_filesystem(fs, mode)
        elif opt == "nofilesystem":
            fs, _mode = parse_filesystem(value, True)
            self.take_filesystem(fs, MODE_NONE)
        elif opt == "persist":
            self.set_persistent(value)
        elif opt == "env":
            k, sep, v = value.partition("=")
            if k == "" or not sep:
                raise ContextError(f"Invalid env format {value}")
            if not is_valid_env_name(k):
                raise ContextError(f"Invalid environment variable name {k!r}")
            self.env[k] = v
        elif opt == "unset-env":
            if "=" in value:
                raise ContextError(f"Environment variable name must not contain '=': {value}")
            if not is_valid_env_name(value):
                raise ContextError(f"Invalid environment variable name {value!r}")
            self.env[value] = None
        elif opt in (
            "own-name",
            "talk-name",
            "no-talk-name",
            "system-own-name",
            "system-talk-name",
            "system-no-talk-name",
            "a11y-own-name",
        ):
            verify_dbus_name(value)
            policy = {"own": "own", "talk": "talk", "no-talk": "none"}[
                opt.replace("system-", "").replace("a11y-", "").rsplit("-name", 1)[0]
            ]
            if opt.startswith("system-"):
                self.system_bus[value] = policy
            elif opt.startswith("a11y-"):
                self.a11y_bus[value] = policy
            else:
                self.session_bus[value] = policy
        elif opt in ("add-policy", "remove-policy"):
            key, sep, pv = value.partition("=")
            if not sep or "." not in key:
                raise ContextError(f"--{opt} arguments must be in the form SUBSYSTEM.KEY=VALUE")
            if pv.startswith("!"):
                raise ContextError(f'--{opt} values can\'t start with "!"')
            if not is_valid_policy_key(key):
                raise ContextError(
                    f"--{opt}: {key!r} is not a SUBSYSTEM.KEY that /.flatpak-info can hold"
                )
            self.apply_generic_policy(key, pv if opt == "add-policy" else "!" + pv)
        elif opt == "usb":
            q = parse_usb_query(value)
            self.usb_enumerable[q] = True
        elif opt == "nousb":
            q = parse_usb_query(value)
            self.usb_hidden[q] = True
        elif opt == "usb-list":
            # flatpak_usb_parse_usb_list: lines ("#" starts a comment line)
            # of ";"-separated queries, "!" marking a hidden one. Empty items
            # are skipped as in Flatpak; an invalid query is an error
            # (Flatpak skips it silently).
            for line in value.split("\n"):
                line = line.removesuffix("\r")
                if line.startswith("#"):
                    continue
                for item in filter(None, line.split(";")):
                    if item.startswith("!"):
                        self.usb_hidden[parse_usb_query(item[1:])] = True
                    else:
                        self.usb_enumerable[parse_usb_query(item)] = True
        else:
            raise ContextError(f"Unsupported option --{opt}")

    # -- merge (flatpak_context_merge) ------------------------------------

    def merge(self, other):
        self.shares.merge(other.shares)
        self.sockets.merge(other.sockets)
        self.devices.merge(other.devices)
        self.features.merge(other.features)
        for k, v in other.env.items():
            self.env[k] = v
        for k in other.persistent:
            self.persistent[k] = True
        if "host-reset" in other.filesystems:
            self.filesystems.clear()
        for k, v in other.filesystems.items():
            self.filesystems.pop(k, None)
            self.filesystems[k] = v
        for k, v in other.session_bus.items():
            self.session_bus[k] = v
        for k, v in other.system_bus.items():
            self.system_bus[k] = v
        for k, v in other.a11y_bus.items():
            self.a11y_bus[k] = v
        for k, vals in other.generic_policy.items():
            for v in vals:
                self.apply_generic_policy(k, v)
        for q in other.usb_enumerable:
            self.usb_enumerable[q] = True
        for q in other.usb_hidden:
            self.usb_hidden[q] = True

    # -- profile serialization -------------------------------------------

    def profile_context(self):
        fs = []
        if "host-reset" in self.filesystems:
            fs.append("!host:reset")
        for k, mode in self.filesystems.items():
            if k == "host-reset":
                continue
            fs.append(unparse_filesystem_flags(k, mode))
        return {
            "shared": self.shares.profile_list(),
            "sockets": self.sockets.profile_list(),
            "devices": self.devices.profile_list(),
            "features": self.features.profile_list(),
            "filesystems": fs,
            "persistent": list(self.persistent),
        }

    @staticmethod
    def _bus(d):
        return {k: v for k, v in d.items() if v != "none"}

    def profile_policies(self):
        out = {}
        for key, vals in self.generic_policy.items():
            sub, k = key.split(".", 1)
            kept = [v for v in vals if not v.startswith("!")]
            if kept:
                out.setdefault(sub, {})[k] = kept
        return out

    def profile_usb(self):
        out = {}
        if self.usb_enumerable:
            out["enumerable-devices"] = list(self.usb_enumerable)
        if self.usb_hidden:
            out["hidden-devices"] = list(self.usb_hidden)
        return out

    def profile_permissions(self, dconf=None, extra_binds=None):
        return {
            "context": self.profile_context(),
            "sessionBus": self._bus(self.session_bus),
            "systemBus": self._bus(self.system_bus),
            "a11yBus": self._bus(self.a11y_bus),
            "environment": dict(self.env),
            "policies": self.profile_policies(),
            "usb": self.profile_usb(),
            "dconf": dict(dconf or {}),
            "extraBinds": list(extra_binds or []),
        }

    def session_owns(self):
        return [k for k, v in self.session_bus.items() if v == "own"]


# ---------------------------------------------------------------------------
# finish-args strings (flatpak override / flatpak run syntax)

ACCEPTED_OPTIONS = [
    "share",
    "unshare",
    "share-if",
    "socket",
    "nosocket",
    "socket-if",
    "device",
    "nodevice",
    "device-if",
    "allow",
    "disallow",
    "allow-if",
    "filesystem",
    "nofilesystem",
    "persist",
    "env",
    "unset-env",
    "own-name",
    "talk-name",
    "no-talk-name",
    "system-own-name",
    "system-talk-name",
    "system-no-talk-name",
    "a11y-own-name",
    "add-policy",
    "remove-policy",
    "usb",
    "nousb",
    "usb-list",
]

# Options without a value. `--no-desktop` is deprecated and ignored by
# Flatpak; it is accepted (and ignored) so finish-args copied from a
# manifest keep working.
NO_VALUE_OPTIONS = ["no-desktop"]


def parse_finish_args(args, refuse=True):
    """Parse finish-args into a fresh Context (one override layer).

    Accepts "--opt=value" strings and the two-element form "--opt", "value".
    Anything not in ACCEPTED_OPTIONS or NO_VALUE_OPTIONS (including --env-fd,
    --usb-list-file, --require-version) raises ContextError. With refuse=True, filesystems that
    flatnix refuses are an error too (user overrides, architecture.md 5.3)."""
    ctx = Context()
    i = 0
    args = list(args)
    while i < len(args):
        a = args[i]
        if not isinstance(a, str) or not a.startswith("--"):
            raise ContextError(f"not an option: {a!r}")
        if a[2:] in NO_VALUE_OPTIONS:
            i += 1
            continue
        name, sep, value = a[2:].partition("=")
        if name not in ACCEPTED_OPTIONS:
            raise ContextError(f"unsupported finish-arg {a}")
        if not sep:
            if i + 1 >= len(args):
                raise ContextError(f"missing value for {a}")
            i += 1
            value = args[i]
        if name == "own-name" and refuse:
            reason = refused_own_name_reason(value)
            if reason:
                raise ContextError(f"refused --own-name={value}: {reason}")
        if name in ("filesystem", "nofilesystem") and refuse:
            fs, _m = parse_filesystem(value, name == "nofilesystem", strict=True)
            reason = refused_filesystem_reason(fs)
            if reason:
                raise ContextError(f"refused filesystem {value}: {reason}")
        ctx.apply_option(name, value)
        i += 1
    for p in ctx.persistent:
        if p.startswith("/") or ".." in p.split("/"):
            raise ContextError(f"invalid --persist={p} (must be relative to $HOME, without ..)")
    return ctx


def strict_context():
    return parse_finish_args(
        ["--share=ipc", "--socket=wayland", "--socket=fallback-x11", "--device=dri"]
    )


# ---------------------------------------------------------------------------
# DB entries (db/README.md schemaVersion 2), loaded with
# flatpak_context_load_metadata semantics; invalid values are dropped with a
# reason instead of failing the whole load.

_LAYOUT_PREFIXES = ("app", "usr", "lib", "lib32", "lib64", "bin", "sbin")


def env_value_points_into_runtime(value):
    """architecture.md 5.3 [Environment] layout filter."""
    if value is None:
        return False
    if "/run/flatpak/ld.so" in value:
        return True
    for elem in value.split(":"):
        if elem.startswith("/run/host/"):
            return True
        if elem.startswith("/"):
            first = elem[1:].split("/", 1)[0]
            if first in _LAYOUT_PREFIXES:
                return True
    return False


def load_db_entry(entry, dropped):
    """Build the base Context of a DB entry. `dropped` receives
    {kind, value, reason} for everything removed."""
    ctx = Context()
    c = entry.get("context") or {}

    def perms(key, table, names, kind):
        vals = c.get(key)
        if vals is None:
            return
        good = []
        for v in vals:
            tokens = v.split(":", 2)
            if tokens[0] == "if":
                if len(tokens) != 3:
                    dropped.append(
                        {"kind": kind, "value": v, "reason": "invalid permission syntax"}
                    )
                    continue
                name, cond = tokens[1], tokens[2]
                cname = cond[1:] if cond.startswith("!") else cond
                if name not in names:
                    dropped.append({"kind": kind, "value": v, "reason": f"unknown {kind}"})
                    continue
                if cname not in CONDITIONS:
                    dropped.append(
                        {
                            "kind": kind,
                            "value": v,
                            "reason": "unknown condition (never true in Flatpak)",
                        }
                    )
                    continue
                if key == "sockets" and name == "fallback-x11":
                    dropped.append(
                        {"kind": kind, "value": v, "reason": "fallback-x11 can not be conditional"}
                    )
                    continue
            else:
                if len(tokens) != 1:
                    dropped.append(
                        {"kind": kind, "value": v, "reason": "invalid permission syntax"}
                    )
                    continue
                name = v[1:] if v.startswith("!") else v
                if name not in names:
                    dropped.append({"kind": kind, "value": v, "reason": f"unknown {kind}"})
                    continue
            good.append(v)
        table.from_strv(good)

    perms("shared", ctx.shares, SHARES, "shared")
    perms("sockets", ctx.sockets, SOCKETS, "socket")
    perms("devices", ctx.devices, DEVICES, "device")
    perms("features", ctx.features, FEATURES, "feature")

    for v in c.get("filesystems") or []:
        negated = v.startswith("!")
        raw = v[1:] if negated else v
        try:
            fs, mode = parse_filesystem(raw, negated)
        except ContextError as e:
            dropped.append({"kind": "filesystem", "value": v, "reason": str(e)})
            continue
        reason = refused_filesystem_reason(fs)
        if reason:
            dropped.append({"kind": "filesystem", "value": v, "reason": "refused: " + reason})
            continue
        ctx.take_filesystem(fs, mode)

    for v in c.get("persistent") or []:
        n = v.rstrip("/")
        if n == "":
            continue
        try:
            validate_path_characters(n)
        except ContextError as e:
            dropped.append({"kind": "persistent", "value": v, "reason": str(e)})
            continue
        if n.startswith("/") or ".." in n.split("/"):
            dropped.append({"kind": "persistent", "value": v, "reason": "absolute or contains .."})
            continue
        ctx.persistent[n] = True

    for busattr, key in (("session_bus", "sessionBus"), ("system_bus", "systemBus")):
        for name, pol in (entry.get(key) or {}).items():
            try:
                verify_dbus_name(name)
            except ContextError as e:
                dropped.append({"kind": "bus-name", "value": name, "reason": str(e)})
                continue
            if pol not in POLICIES:
                dropped.append(
                    {
                        "kind": "bus-name",
                        "value": f"{name}={pol}",
                        "reason": "unknown policy",
                    }
                )
                continue
            getattr(ctx, busattr)[name] = pol

    for k, v in (entry.get("environment") or {}).items():
        ctx.env[k] = v
    for k in c.get("unset-environment") or []:
        ctx.env[k] = None

    for sub, keys in (entry.get("policy") or {}).items():
        for k, vals in (keys or {}).items():
            if "." in sub or not is_valid_policy_key(f"{sub}.{k}"):
                dropped.append(
                    {"kind": "other", "value": f"policy {sub}.{k}", "reason": "invalid name"}
                )
                continue
            for v in vals:
                ctx.apply_generic_policy(f"{sub}.{k}", v)

    usb = entry.get("usb") or {}
    for key, table in (
        ("enumerable-devices", ctx.usb_enumerable),
        ("hidden-devices", ctx.usb_hidden),
    ):
        for v in usb.get(key) or []:
            try:
                table[parse_usb_query(v)] = True
            except ContextError as e:
                dropped.append({"kind": "other", "value": "usb:" + v, "reason": str(e)})

    # [Environment] layout filter (layer 1 only).
    for k in list(ctx.env):
        v = ctx.env[k]
        if not is_valid_env_name(k):
            dropped.append({"kind": "environment", "value": k, "reason": "invalid variable name"})
            del ctx.env[k]
        elif env_value_points_into_runtime(v):
            dropped.append(
                {
                    "kind": "environment",
                    "value": f"{k}={v}",
                    "reason": "points into the Flatpak runtime/app layout"
                    " (/app, /usr, /lib*, /bin, /sbin, /run/host)",
                }
            )
            del ctx.env[k]
    return ctx


# ---------------------------------------------------------------------------
# Host-escape grants (flatnix, architecture.md 5.3). Flatpak ties an app ID
# to the remote that signed the app; flatnix cannot: a Nix package picks the
# desktop/metainfo IDs that select its Flathub entry. Grants that let an app
# run arbitrary code outside any sandbox are therefore never taken from the
# Flathub database; they need an explicit apps.<name>.permissions entry.
# (filesystems=home/host read-write is equally powerful and is reported, not
# dropped: about a quarter of Flathub uses it.)


def _escape_bus_names_file():
    """lib/data/escape-bus-names.json, which the launcher reads as well
    (launcher/src/profile.rs): the installed package has it next to this
    module, a source tree two levels up."""
    here = os.path.dirname(os.path.abspath(__file__))
    for p in (
        os.path.join(here, "data", "escape-bus-names.json"),
        os.path.join(here, "..", "..", "data", "escape-bus-names.json"),
    ):
        if os.path.isfile(p):
            return p
    raise RuntimeError("escape-bus-names.json not found next to " + here)


ESCAPE_BUS_NAMES_FILE = _escape_bus_names_file()
with open(ESCAPE_BUS_NAMES_FILE, encoding="utf-8") as _f:
    _ESCAPE_BUS_DATA = json.load(_f)


# Session bus names whose services run code or inject input on the host
# for their caller: the user manager, Flatpak's HostCommand, and the
# desktop shells' and compositors' services (each entry says why).
# Talking to a name reaches every interface of the connection that owns
# it, so a shell's own name is enough to reach its extension API. The
# other names these processes serve on the same connection are not
# dropped here: the launcher narrows a grant of one of them, from any
# layer, to that service's own object paths (launcher/src/run/proxy.rs
# SHARED_CONNECTIONS, architecture.md 6.7). Its shell names must be in
# this list (a launcher unit test checks). An app ID that only the package
# chose must stay clear of them as well (appid.py own_id_ok).
# docs/architecture.md 5.3 lists these names, and tests/proxy_parity.py
# keeps its own copy (ESCAPE_REFERENCE): a grant dropped for a name missing
# from the copy fails that check. Add a name to all three.
ESCAPE_BUS_NAMES = tuple(e["name"] for e in _ESCAPE_BUS_DATA["names"])
# Tray names that a dropped wildcard leaves, when it covers them: a
# wildcard such as org.kde.*=own is how many Flathub apps grant their tray
# item, and dropping it whole loses the tray (or crashes apps that do not
# handle the refusal). KDE's StatusNotifierItem naming, used by Qt,
# KStatusNotifierItem, Chromium/Electron and Avalonia, is
# org.kde.StatusNotifierItem-<pid>-<n>, with n counting the process's tray
# items from 1. The app is PID 2 in its sandbox, as under Flatpak; the
# proxy matches a wildcard only at a dot, so the names are exact. Each kept
# name is granted at most at the dropped wildcard's policy
# (security-tradeoffs.md 4.3).
TRAY_BUS_NAMES = {"org.kde.StatusNotifierWatcher": "talk"} | {
    f"org.kde.StatusNotifierItem-2-{n}": "own" for n in range(1, 5)
}
# The password stores of the session (security-tradeoffs.md 4.18): the
# Secret Service API and KWallet. Neither tells one client's secrets from
# another's: a client that may talk to them can read every secret in an
# unlocked collection (KWallet asks per application name, which the client
# states itself). Not an escape: the grant stays as under Flatpak, and the
# report says what it gives (manifest `secretService`, a NOTE).
# launcher/src/run/info.rs SECRET_SERVICE_NAMES keeps the same list for
# `flatnix info --show-permissions` (a unit test compares them).
SECRET_SERVICE_NAMES = (
    "org.freedesktop.secrets",
    "org.kde.kwalletd",
    "org.kde.kwalletd5",
    "org.kde.kwalletd6",
)


def secret_service_grants(session_bus):
    """`name=policy` of the session bus grants (name -> policy) that reach
    a password store: talk or own of a SECRET_SERVICE_NAMES name, or of a
    wildcard `<prefix>.*` that covers one; sorted."""
    out = []
    for name, pol in sorted((session_bus or {}).items()):
        if pol not in ("talk", "own"):
            continue
        if name.endswith(".*"):
            hit = any(s.startswith(name[:-1]) for s in SECRET_SERVICE_NAMES)
        else:
            hit = name in SECRET_SERVICE_NAMES
        if hit:
            out.append(f"{name}={pol}")
    return out


ESCAPE_SOCKETS = ("session-bus", "system-bus")
# container/VM engine sockets (root- or user-equivalent on the host) and the
# user manager's private socket
_ESCAPE_FS_RE = re.compile(
    r"(^|/)(docker(\.sock)?|podman|libvirt|containerd(\.sock)?|incus|lxd)(/|$)"
    r"|^xdg-run/systemd(/|$)|^/run/user/[0-9]+/systemd(/|$)"
)
# compositor IPC sockets in the runtime directory: Hyprland's (`dispatch
# exec`, in $XDG_RUNTIME_DIR/hypr/<signature>/), sway's (`exec`,
# sway-ipc.<uid>.<pid>.sock), niri's (`spawn`, niri.<display>.<pid>.sock)
# and i3's (`exec`, i3/ipc-socket.<pid>) start host programs on request.
# connect() works through a read-only bind, so every mode counts.
_COMPOSITOR_IPC_RE = re.compile(r"^(xdg-run|/run/user/[0-9]+)/((hypr|i3)(/|$)|sway-ipc\.|niri\.)")
# the raw sockets of the session bus ($XDG_RUNTIME_DIR/bus), the compositor
# (wayland-<n>) and the accessibility bus (at-spi/bus_<display>): a grant
# reaches them past the D-Bus proxy and the Wayland security context, as
# --socket=session-bus does (ESCAPE_SOCKETS). Any mode: connect() works
# through a read-only bind.
_RAW_SOCKET_RE = re.compile(r"^(xdg-run|/run/user/[0-9]+)/(bus|wayland-[^/]*|at-spi)(/|$)")


# Writable host locations whose contents host programs execute or load
# later, by base directory: a grant of one of them, of something below one,
# or of a directory between the base and one of them is an escape. (A grant
# of a whole base directory, xdg-config or xdg-data or home, is reported as
# a broad grant instead: BROAD_FILESYSTEMS.) The curated table, with the
# reason for each group, is lib/data/host-exec-locations.json.
def _data_file(name):
    """lib/data/<name>: the installed package has it next to this module, a
    source tree two levels up."""
    here = os.path.dirname(os.path.abspath(__file__))
    for p in (
        os.path.join(here, "data", name),
        os.path.join(here, "..", "..", "data", name),
    ):
        if os.path.isfile(p):
            return p
    raise RuntimeError(name + " not found next to " + here)


HOST_EXEC_LOCATIONS_FILE = _data_file("host-exec-locations.json")
with open(HOST_EXEC_LOCATIONS_FILE, encoding="utf-8") as _f:
    _HOST_EXEC_DATA = json.load(_f)


def _by_base(groups):
    out = {"home": (), "xdg-config": (), "xdg-data": ()}
    for g in groups:
        out[g["base"]] += tuple(g["paths"])
    return out


PERSIST_LOCATIONS = _by_base(_HOST_EXEC_DATA["locations"])
# Locations of the same kind whose grants stay and are reported
# (escape_grants_kept).
KEPT_LOCATIONS = _by_base(_HOST_EXEC_DATA["kept"])

# Grants that reach a location the host runs code from wherever they are:
# native-messaging manifests (also under another app's ~/.var/app/<id>),
# and the Steam client's own tree (steam.sh and the client), whole or one
# of the client's own directories in it, not its libraries (steamapps,
# userdata, compatibilitytools.d).
_PERSIST_ANYWHERE_RE = re.compile(
    r"^(.*/)?(NativeMessagingHosts|native-messaging-hosts)(/|$)"
    r"|^((xdg-data|~/\.local/share)/Steam|~/\.steam(/(steam|root|debian-installation))?)"
    r"(/(ubuntu12_32|ubuntu12_64|linux32|linux64|bin|bin32|bin64|package|steam\.sh"
    r"|steamrt64|steamui|clientui)(/.*)?)?\Z"
)


def _home_relative(fs):
    """(base, relative path) of a filesystem key in the home directory:
    base is xdg-config, xdg-data (default locations included) or home; None
    for anything else."""
    if fs in ("xdg-config", "~/.config"):
        return "xdg-config", ""
    if fs in ("xdg-data", "~/.local/share"):
        return "xdg-data", ""
    if fs in ("home", "~/.local"):
        return "home", ""  # whole, or every base at once: broad
    for pre, base in (
        ("xdg-config/", "xdg-config"),
        ("xdg-data/", "xdg-data"),
        ("~/.config/", "xdg-config"),
        ("~/.local/share/", "xdg-data"),
        ("~/", "home"),
    ):
        if fs.startswith(pre):
            return base, fs[len(pre) :]
    return None


def persist_location(fs, table=PERSIST_LOCATIONS):
    """The entry of `table` that grant `fs` reaches (as `base/rel`), or
    None."""
    hr = _home_relative(fs)
    if hr is None or hr[1] == "":
        return None
    base, rel = hr
    locs = list(table[base])
    if base == "home":
        locs += [".config/" + x for x in table["xdg-config"]]
        locs += [".local/share/" + x for x in table["xdg-data"]]
    parts = rel.split("/")
    for loc in locs:
        lp = loc.split("/")
        n = min(len(parts), len(lp))
        # the location, something below it, or a directory above it (a
        # `*` in a location matches within one path component)
        if all(fnmatch.fnmatchcase(parts[i], lp[i]) for i in range(n)):
            return f"{base}/{loc}"
    return None


def bus_policy(ctx, name):
    """The policy the session proxy gives the well-known `name` under the
    grants of `ctx`: the highest of an exact grant and of every `prefix.*`
    grant whose prefix is `name` or a parent of it (xdg-dbus-proxy's
    flatpak_proxy_client_get_max_policy_and_matched); "own" when the
    profile leaves the session bus unfiltered (--socket=session-bus)."""
    unfiltered = ctx.sockets.table.get("session-bus")
    if unfiltered is not None and unfiltered.allowed:
        return "own"
    best = "none"
    for k, pol in ctx.session_bus.items():
        pre = k[:-2] if k.endswith(".*") else None
        if k == name or (pre is not None and (name == pre or name.startswith(pre + "."))):
            if POLICIES.index(pol) > POLICIES.index(best):
                best = pol
    return best


# An instance suffix: KDBusService::Multiple's `-<pid>`, or the MD5 hex
# digest of the display that Terminator appends to its name
# (terminatorlib/ipc.py)
_INSTANCE_SUFFIX_RE = re.compile(r"(-[0-9]+|[0-9a-f]{32})(\.|\Z)")


def _bus_name_covers(granted, name):
    """True if the policy key `granted` (a name or a `prefix.*` wildcard)
    applies to `name`, to one of its sub-names, or lies below `name`. An
    instance name of `name` (a KDBusService instance name `<name>-<pid>`,
    KDBusService::Multiple, Konsole's default, or `<name><32 hex digits>`,
    Terminator's per-display name) and the names below it count as below
    `name`."""
    pre = granted[:-2] if granted.endswith(".*") else granted
    if granted.endswith(".*") and (name == pre or name.startswith(pre + ".")):
        return True
    if pre.startswith(name) and _INSTANCE_SUFFIX_RE.match(pre, len(name)):
        return True
    return pre == name or pre.startswith(name + ".")


def compositor_ipc_filesystem(fs):
    """True if filesystem `fs` (parse_filesystem's spelling, any mode) is a
    compositor's IPC socket or the directory that holds it."""
    if fs.startswith("/"):
        fs = canonical_host_path(fs)
    return bool(_COMPOSITOR_IPC_RE.match(fs))


# Runtime directories that hold sockets the launcher gives other apps (the
# keyring's and gpg-agent's ssh agent, gpg-agent, the sound server): a
# writable Flathub grant would let the app replace such a socket; it is kept
# read-only, which still lets the app connect (security-tradeoffs.md 6.9).
_HOST_SOCKET_DIR_RE = re.compile(r"^(xdg-run|/run/user/[0-9]+)/(keyring|gnupg|pulse)(/|$)")


def host_socket_dir_filesystem(fs):
    """True if filesystem `fs` is one of _HOST_SOCKET_DIR_RE's directories
    or below one."""
    if fs.startswith("/"):
        fs = canonical_host_path(fs)
    return bool(_HOST_SOCKET_DIR_RE.match(fs))


def home_spelling(fs):
    """`fs` without `//` and `/./`, and in the `~/` spelling when it is an
    absolute path in a home directory (absolute_home_path)."""
    fs = canonical_host_path(fs)
    rel = absolute_home_path(fs) if fs.startswith("/") else None
    return "~/" + rel if rel and rel is not ABOVE_HOME else fs


def escape_filesystem_reason(fs, mode):
    """Reason if filesystem grant `fs` (with `mode`, in any spelling of a
    home directory) lets the app run code on the host, else None."""
    if mode == MODE_NONE:
        return None
    # before home_spelling, which drops the user's name: /home/podman can be
    # an engine's directory as well
    fs = canonical_host_path(fs)
    if _ESCAPE_FS_RE.search(fs):
        return "container/VM engine or systemd user manager socket"
    fs = home_spelling(fs)
    if compositor_ipc_filesystem(fs):
        return "compositor IPC socket: runs programs outside any sandbox"
    if _RAW_SOCKET_RE.match(fs):
        return "session bus, Wayland or accessibility bus socket: reaches the service unfiltered"
    if mode != MODE_RO:
        loc = persist_location(fs)
        if loc:
            return f"writable location whose contents the host runs or loads ({loc})"
        if _PERSIST_ANYWHERE_RE.match(fs):
            return "writable location whose contents the host runs or loads"
        app = other_app_data(fs)
        if app is not None:
            where, inner = app
            where = where or "every app's data directory"
            if inner is None or inner in BROAD_FILESYSTEMS:
                return (
                    f"another app's data directory ({where}): code and configuration"
                    " that app runs with its own grants"
                )
            if escape_filesystem_reason(inner, mode):
                return (
                    f"another app's data directory ({where}): {inner} in its home,"
                    " whose contents that app runs or loads"
                )
    return None


def other_app_data(fs):
    """For a grant in ~/.var, where every app keeps its data directory
    (`~/.var/app/<id>`) and every cli sandbox its private home
    (`~/.var/cli/<name>`): (that directory, the path as that app's home
    names it). The directory is None for ~/.var, ~/.var/app or ~/.var/cli
    itself, the path None for the whole directory of one app. Flatpak's
    layout: `config/` is the app's xdg-config, `data/` its xdg-data,
    anything else is persisted from its home (`--persist`, e.g.
    `.local/share/Steam`); a cli home is the tool's $HOME as it is. None if
    `fs` is not in ~/.var/app or ~/.var/cli."""
    hr = _home_relative(fs)
    if hr is None or hr[0] != "home":
        return None
    parts = [p for p in hr[1].split("/") if p not in ("", ".")]
    if not parts or parts[0] != ".var":
        return None
    if len(parts) == 1 or (parts[1] in ("app", "cli") and len(parts) == 2):
        return None, None
    if parts[1] not in ("app", "cli"):
        return None
    where, rest = f"~/.var/{parts[1]}/{parts[2]}", parts[3:]
    if not rest:
        return where, None
    if parts[1] == "app":
        head = {"config": "xdg-config", "data": "xdg-data"}.get(rest[0])
        if head is not None:
            return where, "/".join([head] + rest[1:])
    return where, "~/" + "/".join(rest)


def escape_grants_kept(ctx, app_id):
    """The filesystems of `ctx` (a Flathub layer after strip_escape_grants)
    with write access to files that another program may run code from: in
    the data directory of any sandboxed app but `app_id` itself, one of
    KEPT_LOCATIONS, or home directories and their base directories by an
    absolute path, which BROAD_FILESYSTEMS does not name. Only reported:
    apps that manage those files need the grants
    (docs/security-tradeoffs.md 4.3)."""
    out = []
    for k in sorted(writable_home_grants(ctx)):
        fs = home_spelling(k)
        app = other_app_data(fs)
        whole = k.startswith("/") and (fs.startswith("/") or fs in BROAD_FILESYSTEMS)
        other = app and app[0] != "~/.var/app/" + app_id
        if whole or other or persist_location(fs, KEPT_LOCATIONS):
            out.append(k)
    return out


# Session-bus names that no app may own, in any layer: a portal's, a
# portal backend's and the accessibility bus launcher's. The app that owns
# one answers in the service's place: the launcher asks
# org.freedesktop.portal.Documents for the mount it binds into the
# sandbox and org.a11y.Bus for the bus it proxies (launcher/src/run/
# portal.rs), and xdg-desktop-portal calls its backends for the files the
# user picks. The launcher refuses such a grant as well
# (launcher/src/profile.rs REFUSED_OWN_NAMES).
REFUSED_OWN_NAMES = ("org.freedesktop.portal", "org.freedesktop.impl.portal", "org.a11y.Bus")


def refused_own_name_reason(granted):
    """Why owning the session-bus policy key `granted` (a name or a
    `prefix.*` wildcard) is refused, or None: it covers, is or lies below
    a name of REFUSED_OWN_NAMES."""
    for n in REFUSED_OWN_NAMES:
        if _bus_name_covers(granted, n):
            return (
                f"owning {granted} would let the app answer in place of {n}"
                + (".*" if n != "org.a11y.Bus" else "")
                + " (portals, portal backends and the accessibility bus are the host's)"
            )
    return None


def strip_escape_grants(ctx, dropped):
    """Remove host-escape grants from a Flathub base layer (in place);
    `dropped` receives one entry per grant."""

    def note(kind, value, why):
        d = {
            "kind": kind,
            "value": value,
            "reason": "host-escape grant not taken from the Flathub database ("
            + why
            + "). Grant it explicitly with apps.<name>.permissions",
        }
        dropped.append(d)
        return d

    # session bus only: the system manager needs polkit authorization, and
    # the session helper (org.freedesktop.Flatpak) has no system-bus twin
    kept = {}
    for name in list(ctx.session_bus):
        pol = ctx.session_bus[name]
        if pol == "own" and refused_own_name_reason(name):
            del ctx.session_bus[name]
            dropped.append(
                {
                    "kind": "bus-name",
                    "value": f"{name}={pol}",
                    "reason": "refused: " + refused_own_name_reason(name),
                }
            )
            continue
        if pol in ("talk", "own") and any(_bus_name_covers(name, n) for n in ESCAPE_BUS_NAMES):
            del ctx.session_bus[name]
            d = note("bus-name", f"{name}={pol}", "runs commands or code on the host")
            # the tray names the wildcard covered (TRAY_BUS_NAMES)
            pre = name[:-2] if name.endswith(".*") else None
            tray = [
                (t, tp)
                for t, tp in TRAY_BUS_NAMES.items()
                if pre is not None
                and (t == pre or t.startswith(pre + "."))
                and POLICIES.index(pol) >= POLICIES.index(tp)
            ]
            if tray:
                d["kept"] = [f"{t}={tp}" for t, tp in tray]
                for t, tp in tray:
                    kept[t] = tp
    for t, tp in kept.items():
        if POLICIES.index(tp) > POLICIES.index(ctx.session_bus.get(t, "none")):
            ctx.session_bus[t] = tp
    for s in ESCAPE_SOCKETS:
        p = ctx.sockets.table.get(s)
        if p is not None and (p.allowed or p.conditionals):
            del ctx.sockets.table[s]
            note("socket", s, "unfiltered bus: org.freedesktop.Flatpak and systemd1")
    for fs in list(ctx.filesystems):
        mode = ctx.filesystems[fs]
        r = escape_filesystem_reason(fs, mode)
        if r:
            del ctx.filesystems[fs]
            note("filesystem", unparse_filesystem_flags(fs, mode), r)
        elif mode in (MODE_RW, MODE_CREATE) and host_socket_dir_filesystem(fs):
            # narrowed, not dropped: no report CHECK (wrap.py counts only
            # "host-escape grant" reasons)
            ctx.filesystems[fs] = MODE_RO
            dropped.append(
                {
                    "kind": "filesystem",
                    "value": unparse_filesystem_flags(fs, mode),
                    "reason": "kept read-only as "
                    + unparse_filesystem_flags(fs, MODE_RO)
                    + ": a writable directory of host sockets that other apps are given."
                    " Grant it writable with apps.<name>.permissions",
                }
            )
    return ctx


def flathub_base_context(entry, dropped):
    """The base layer of a Flathub-matched app: the database entry (already
    for one architecture: entry_for_arch) without its host-escape grants.
    tests/proxy_parity.py compares the D-Bus proxy rules this gives with
    Flatpak's."""
    return strip_escape_grants(load_db_entry(entry, dropped), dropped)


# Flathub grants that expose the whole home directory or the host file
# system. Kept (about a quarter of Flathub uses one and many apps need them
# to open arbitrary files), but listed in the manifest and the report as
# `broadGrants` so that they can be narrowed with apps.<name>.permissions.
# The whole configuration and data directories hold the PERSIST_LOCATIONS
# too.
BROAD_FILESYSTEMS = (
    "host",
    "host-os",
    "host-root",
    "home",
    "xdg-config",
    "xdg-data",
    "~/.config",
    "~/.local",
    "~/.local/share",
)


# The grants of a Flathub entry that need a confirmed app ID
# (docs/security-tradeoffs.md 4.11, wrap.py withhold_unconfirmed): the
# broad filesystems and the host's /etc, in any mode (a read-only grant
# still exposes every key and token in the tree), and --device=all (the
# `all` device, not every device: dri, kvm, usb, input and the rest stay
# as the entry grants them).
IDENTITY_GATED_FILESYSTEMS = BROAD_FILESYSTEMS + ("host-etc",)
IDENTITY_GATED_DEVICES = ("all",)
# what replaces a withheld --device=all: the GPU, which `all` includes and
# most apps that ask for `all` use
IDENTITY_DEVICE_REPLACEMENT = "dri"


def broad_filesystem_grants(ctx, keys=BROAD_FILESYSTEMS):
    """Grants in `ctx` of the filesystems in `keys` that are not revoked,
    in Flatpak's finish-args spelling (e.g. ["host", "home:ro"])."""
    return [
        unparse_filesystem_flags(k, m)
        for k, m in ctx.filesystems.items()
        if k in keys and m != MODE_NONE
    ]


# Filesystem grants that reach into the home directory, where unsandboxed
# programs of the same configuration keep their data too
# (docs/configuration.md, "Sharing data with unsandboxed programs"). Which
# host program reads which path is not known at build time, so every writable
# one an apps.<name> entry adds is listed (`userHomeGrants`) and the report
# says CHECK. xdg-run (the runtime directory) and the host-os/host-etc trees
# are not the home directory. An absolute path under /home or /root is in
# some user's home directory: the build does not know whose, and a grant
# into another user's home is no safer.
HOME_FILESYSTEMS = ("home", "host", "host-root")
ABSOLUTE_HOME_ROOTS = ("home", "root")
# Grants that bind the host's / at /run/host/root, the runtime directory
# with its sockets included (security-tradeoffs.md 6.2)
HOST_ROOT_FILESYSTEMS = ("host", "host-root")

# Where home directories are, for grants and binds spelled as absolute
# paths: /home/<user>, /var/home/<user> (systems where /home links to
# /var/home) and /root. A home directory elsewhere (users.users.<name>.home)
# is not known when a package is built.
_ABOVE_HOMES = ("/var", "/home", "/var/home")
_HOME_DIR_RE = re.compile(r"(/root|/home/[^/]+|/var/home/[^/]+)(?:/(.*))?\Z", re.S)

# Marker of absolute_home_path: the path contains home directories.
ABOVE_HOME = object()


def absolute_home_path(p):
    """Absolute path `p` in terms of a home directory: ABOVE_HOME if it
    contains home directories (_ABOVE_HOMES), the path relative to the home
    directory ("" for the home directory itself) if it is in one, None
    otherwise."""
    p = canonical_host_path(p)
    if p in _ABOVE_HOMES:
        return ABOVE_HOME
    m = _HOME_DIR_RE.match(p)
    return None if m is None else m.group(2) or ""


def home_filesystem(fs):
    """True if filesystem `fs` (parse_filesystem's spelling, or an
    extraBinds source) is, or contains, a location in the home
    directory. An absolute path counts when it is under /home or /root,
    or when absolute_home_path knows it (/var/home/<user>, and /var and
    /var/home, which contain home directories)."""
    if fs.startswith("/"):
        return (
            canonical_host_path(fs).split("/")[1] in ABSOLUTE_HOME_ROOTS
            or absolute_home_path(fs) is not None
        )
    prefix = fs.split("/", 1)[0]
    return (
        fs in HOME_FILESYSTEMS
        or fs.startswith("~/")
        or prefix in XDG_USER_DIR_PREFIXES
        or prefix in XDG_DIR_PREFIXES
    )


def writable_home_grants(ctx):
    """{filesystem: mode} of the writable home grants of `ctx`."""
    return {
        k: m
        for k, m in ctx.filesystems.items()
        if m in (MODE_RW, MODE_CREATE) and home_filesystem(k)
    }


def reaches_runtime_override_dir(fs):
    """True if a writable grant of filesystem `fs` (parse_filesystem's
    spelling, or an extraBinds source) is, or contains,
    ~/.local/share/flatnix/overrides, where `runtimeOverrides` reads its
    user files (security-tradeoffs.md 4.7; the home directory of the user
    database, whatever $XDG_DATA_HOME is). `xdg-data` grants count as they
    reach it with the default $XDG_DATA_HOME. The launcher hides that
    directory in every sandbox, but an app that can write it or a parent
    can replace a parent and plant a file there. Absolute paths count when
    they are, or contain, that directory of a home directory that
    absolute_home_path knows, with the default $XDG_DATA_HOME."""
    if fs in ("host", "host-root"):
        return True
    if fs.startswith("/"):
        rel = absolute_home_path(fs)
        return rel is ABOVE_HOME or rel in (
            "",
            ".local",
            ".local/share",
            ".local/share/flatnix",
            ".local/share/flatnix/overrides",
        )
    hr = _home_relative(fs)
    if hr is None:
        return fs == "~"
    base, rel = hr
    if base == "home":
        return rel == ""
    return base == "xdg-data" and rel in ("", "flatnix", "flatnix/overrides")


def runtime_override_dir_grants(ctx, binds=()):
    """The writable grants of `ctx` (finish-args spelling) and the
    read-write extraBinds sources in `binds` that reach the runtime
    override directory (reaches_runtime_override_dir)."""
    return [
        unparse_filesystem_flags(k, m)
        for k, m in ctx.filesystems.items()
        if m in (MODE_RW, MODE_CREATE) and reaches_runtime_override_dir(k)
    ] + [src for src in binds if reaches_runtime_override_dir(src)]


def runtime_dir_filesystem(fs):
    """True if filesystem `fs` (parse_filesystem's spelling) is, lies in or
    carries the runtime directory ($XDG_RUNTIME_DIR): `xdg-run/...`, an
    absolute /run/user/<uid>/... path, or host and host-root, whose bind of
    / under /run/host/root carries the runtime directory along (as in
    Plan.userns_identity_grants)."""
    if fs in HOST_ROOT_FILESYSTEMS:
        return True
    if fs == "xdg-run" or fs.startswith("xdg-run/"):
        return True
    return fs.startswith("/") and bool(_RUN_USER_SUB_RE.match(canonical_host_path(fs)))


def runtime_dir_grants(ctx):
    """{filesystem: mode} of the runtime-directory grants of `ctx`, read-only
    ones included: connect() on a socket works through a read-only bind
    mount, so `:ro` does not keep an app from a host service's socket."""
    return {
        k: m for k, m in ctx.filesystems.items() if m != MODE_NONE and runtime_dir_filesystem(k)
    }


# ---------------------------------------------------------------------------
# X11 policy (docs/wayland-only.md 2): `security.flatnix.x11`.

X11_MODES = ("flatpak", "wayland-preferred", "deny")
LANDLOCK_MODES = ("auto", "require", "off")


def x11_grants(ctx):
    """(wayland, x11, fallback) of a context's socket table: wayland granted
    in any form (unconditionally or `--socket-if`: an app that gets Wayland
    at launch must not keep raw X11 next to it), fallback-x11 as an
    unconditional grant, x11 as "always", "conditional" or None."""
    t = ctx.sockets.table
    x = t.get("x11")
    x11 = "always" if x is not None and x.allowed else None
    if x11 is None and x is not None and x.conditionals:
        x11 = "conditional"
    w = t.get("wayland")
    return (
        w is not None and (w.allowed or bool(w.conditionals)),
        x11,
        ctx.sockets.allows_unconditionally("fallback-x11"),
    )


def x11_fallback_applies(ctx):
    """True if `wayland-preferred` rewrites the context's X11 grant to
    `fallback-x11` (apply_x11_policy action `fallback`): the app has
    `wayland` and an `x11` grant that `fallback-x11` does not already
    override."""
    wayland, x11, fallback = x11_grants(ctx)
    return wayland and x11 is not None and not (fallback and x11 == "always")


def apply_x11_policy(ctx, mode):
    """Rewrite the socket table of the final context for X11 policy `mode`
    and return the action (manifest `x11.action`):

    * `none`: nothing to do (also every `flatpak` case);
    * `fallback`: wayland-preferred, the app has `wayland` (also a
      conditional grant), its `x11` grant becomes `fallback-x11` (X11 only
      when the session has no Wayland: Flatpak's own semantics, evaluated
      by the launcher);
    * `kept-x11-only`: wayland-preferred, X11 without `wayland`: unchanged;
    * `denied`: deny, X11 removed, the app keeps `wayland`;
    * `no-display`: no display on a Wayland session (deny without
      `wayland`, or `fallback-x11` without `wayland` in any mode but flatpak).

    Only the app's own (and the user's) grants count: nothing here adds
    `wayland` to an app that did not ask for it (docs/wayland-only.md 0).
    """
    if mode not in X11_MODES:
        raise ContextError(f"invalid x11 policy {mode!r}")
    if mode == "flatpak":
        return "none"
    wayland, x11, fallback = x11_grants(ctx)
    t = ctx.sockets.table
    if mode == "deny":
        had = x11 is not None or fallback
        t.pop("x11", None)
        t.pop("fallback-x11", None)
        if not had:
            return "none"
        return "denied" if wayland else "no-display"
    # wayland-preferred
    if not wayland:
        if x11 is not None and not fallback:
            return "kept-x11-only"
        return "no-display" if fallback else "none"
    if not x11_fallback_applies(ctx):
        # nothing granted, or fallback-x11 already overrides x11
        # (Flatpak's compute_allowed)
        return "none"
    t.pop("x11", None)
    ctx.sockets.ensure("fallback-x11").set_allowed()
    return "fallback"


def x11_policy_conflict(sockets, mode):
    """Why a profile's `sockets` list (profile serialization) contradicts
    X11 policy `mode`, or None. The launcher repeats this check.

    The list is parsed with Flatpak's rules (flatpak_permissions_from_strv)
    rather than matched as strings: a bare name followed by `if:<name>:...`
    is only a conditional grant there (the backwards-compatible spelling),
    so a bare `fallback-x11` next to `if:fallback-x11:<cond>` does not make
    an unconditional `x11` harmless."""
    t = Permissions(SOCKETS)
    t.from_strv(list(sockets))

    def grant(name):
        p = t.table.get(name)
        if p is None:
            return None
        if p.allowed:
            return "always"
        return "conditional" if p.conditionals else None

    wayland, x11, fallback = grant("wayland"), grant("x11"), grant("fallback-x11")
    if mode == "deny" and (x11 or fallback):
        return "x11 = deny, but the profile grants X11"
    if (
        mode == "wayland-preferred"
        and wayland
        and (x11 == "conditional" or (x11 == "always" and fallback != "always"))
    ):
        return "x11 = wayland-preferred, but the profile grants x11 next to wayland"
    return None


def entry_for_arch(entry, arch):
    """Apply archOverrides.<arch> (null = absent on that arch)."""
    ov = (entry.get("archOverrides") or {}).get(arch)
    if not ov:
        return entry
    e = dict(entry)
    for k, v in ov.items():
        if v is None:
            e.pop(k, None)
        else:
            e[k] = v
    return e
