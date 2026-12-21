# SPDX-License-Identifier: GPL-3.0-or-later
#
# Derived from Flatpak (https://github.com/flatpak/flatpak), which is
# LGPL-2.1-or-later; distributed here under GPL-3.0-or-later as permitted
# by section 3 of the LGPL-2.1. Flatpak's copyright notices are retained.
#   Copyright © 2014-2018 Red Hat, Inc
#
# Export sanitisation (architecture.md 5.4.1): the files a sandboxed group's
# wrapper exports to the host are rewritten with Flatpak's export rules
# (common/flatpak-dir.c: allowed_desktop_entry_keys, export_desktop_file,
# export_ini_file, rewrite_mime_xml; common/flatpak-ref-utils.c:
# flatpak_name_matches_one_wildcard_prefix). Every function here is pure:
# bytes in, text out, ExportError when the file must not be exported.
#
# Key files are parsed with GKeyFile's rules (not keyfile.KeyFile's, which
# keeps every line verbatim for minimal edits) and written back in a
# canonical form: one group per name, one line per key, no comments. A
# reader that parses differently (leading whitespace before a group header,
# a duplicate group, a duplicate key) therefore sees exactly what flatnix
# checked. Anything GKeyFile would refuse is refused here too.

import re
import xml.etree.ElementTree as ET
import xml.parsers.expat

from .keyfile import split_list, unescape


class ExportError(Exception):
    """The file is not exported (removed from the wrapper output)."""


DESKTOP_GROUP = "Desktop Entry"
ACTION_PREFIX = "Desktop Action "
DBUS_GROUP = "D-BUS Service"
SEARCH_GROUP = "Shell Search Provider"

# Flatpak's allowed_desktop_entry_keys. X-Flatpak is overwritten by
# flatnix after sanitising; a package's own X-Flatpak-RenamedFrom (an
# upstream rename, e.g. gnome-text-editor) and X-Flatpak-Tags are kept, as
# Flatpak keeps them.
ALLOWED_DESKTOP_ENTRY_KEYS = frozenset(
    {
        # standardised fields that are safe for an app to specify
        "Actions",
        "Categories",
        "Comment",
        "DBusActivatable",
        "GenericName",
        "Hidden",
        "Icon",
        "Implements",
        "Keywords",
        "MimeType",
        "Name",
        "NoDisplay",
        "NotShowIn",
        "OnlyShowIn",
        "Path",
        "PrefersNonDefaultGPU",
        "SingleMainWindow",
        "StartupNotify",
        "StartupWMClass",
        "Terminal",
        "Type",
        "Version",
        # rewritten through the launcher
        "Exec",
        # controlled by Flatpak (X-Flatpak: set by flatnix)
        "X-Flatpak",
        "X-Flatpak-RenamedFrom",
        "X-Flatpak-Tags",
        # deemed harmless by Flatpak
        "X-AppInstall-Keywords",
        "X-AppStream-Ignore",
        "X-GNOME-FullName",
        "X-GNOME-Gettext-Domain",
        "X-GNOME-UsesNotifications",
        "X-GNOME-SingleWindow",
        "X-Meego-Priority",
        "X-MultipleArgs",
        "X-KDE-AliasFor",
        "X-KDE-FormFactor",
        "X-KDE-Keywords",
        "X-KDE-PluginInfo-Author",
        "X-KDE-PluginInfo-Email",
        "X-KDE-PluginInfo-License",
        "X-KDE-PluginInfo-Name",
        "X-KDE-PluginInfo-Version",
        "X-KDE-Priority",
        "X-KDE-Submenu",
        "X-KDE-Wayland-VirtualKeyboard",
        "X-Plasma-API",
        "X-Plasma-DBusRunner-Service",
        "X-Plasma-DBusRunner-Path",
        "X-Plasma-Request-Actions-Once",
        "X-Plasma-Runner-Match-Regex",
        "X-Plasma-Runner-Min-Letter-Count",
        "X-Plasma-Runner-Syntax-Descriptions",
        "X-Plasma-Runner-Syntaxes",
        "X-Plasma-Runner-Unique-Results",
        "X-Plasma-Runner-Weak-Results",
        "X-Krita-Version",
        "X-Phosh-Lockscreen-Actions",
        "X-Phosh-UsesFeedback",
        "X-Purism-FormFactor",
        "X-SingleMainWindow",
        "X-systemd-skip",
        "X-Ubuntu-Gettext-Domain",
        "X-Unity-IconBackgroundColor",
        # only evaluated for share/krunner/dbusplugins
        "X-KDE-ServiceTypes",
    }
)
# Flatpak's allowed_desktop_entry_action_keys
ALLOWED_DESKTOP_ACTION_KEYS = frozenset({"Exec", "Icon", "Name"})
# Flatpak's allowed_dbus_service_keys
ALLOWED_DBUS_SERVICE_KEYS = frozenset({"Exec", "Name"})
# Keys whose localised variants (Key[xx]) are kept: the Desktop Entry
# spec's localestring and iconstring keys and the display strings above.
# Every other key keeps only its plain form, the one flatnix checks and
# rewrites.
LOCALISED_KEYS = frozenset(
    {
        "Name",
        "GenericName",
        "Comment",
        "Keywords",
        "Icon",
        "X-AppInstall-Keywords",
        "X-GNOME-FullName",
        "X-KDE-Keywords",
        "X-KDE-Submenu",
        "X-Plasma-Runner-Syntax-Descriptions",
        "X-Plasma-Runner-Syntaxes",
    }
)
# Other launch points (wrap.py EXTRA_KEYFILE_DIRS): key files whose actions
# host programs run. Flatpak exports none of them; flatnix keeps the actions
# that start the app (Exec rewritten through the launcher) and, per format,
# the display and match keys the host program reads. Everything else is
# dropped: e.g. X-KDE-ShowIfDBusCall (KF5 file managers call that D-Bus
# method on the host bus each time they show the menu), X-KDE-SubstituteUID
# and X-KDE-Username (run the action as another user), file-manager
# actions' ShowIfTrue (a command run each time the menu is shown) and
# ExecuteAs, and kglobalaccel's X-KDE-Shortcuts (a default global shortcut;
# desktop entries lose it too). Restrictions such as X-KDE-AuthorizeAction
# and TryExec (rewritten or removed by the caller) are kept.
LAUNCH_MATCH_KEYS_FMA = frozenset(
    {
        "OnlyShowIn",
        "NotShowIn",
        "TryExec",
        "MimeTypes",
        "Basenames",
        "Matchcase",
        "Folders",
        "Schemes",
        "Capabilities",
        "SelectionCount",
    }
)
LAUNCH_FORMATS = {
    # KDE service menus (KIO's KFileItemActions): share/kio/servicemenus,
    # share/kservices6/ServiceMenus and every *.desktop and *.protocol file
    # below share/kservices5 (wrap.KIO_KF5_MENU_DIR)
    "kio": {
        "main": DESKTOP_GROUP,
        "main_exec": False,
        "main_keys": frozenset(
            {
                "Type",
                "Name",
                "GenericName",
                "Comment",
                "Icon",
                "Version",
                "Hidden",
                "NoDisplay",
                "OnlyShowIn",
                "NotShowIn",
                "TryExec",
                "MimeType",
                "Actions",
                "ServiceTypes",
                "X-KDE-ServiceTypes",
                "ExcludeServiceTypes",
                "X-KDE-Submenu",
                "X-KDE-Show-In-Submenu",
                "X-KDE-Priority",
                "X-KDE-Protocol",
                "X-KDE-Protocols",
                "X-KDE-RequiredNumberOfUrls",
                "X-KDE-MinNumberOfUrls",
                "X-KDE-MaxNumberOfUrls",
                "X-KDE-Require",
                "X-KDE-AuthorizeAction",
                "X-KDE-StartupNotify",
                "X-KDE-RunOnDiscreteGpu",
            }
        ),
        "action_prefix": ACTION_PREFIX,
        "action_keys": frozenset({"Name", "Icon", "Exec", "TryExec", "NoDisplay"}),
        "list_key": "Actions",
    },
    # file-manager actions (DES-API: Caja, Nemo, Nautilus-Actions):
    # share/file-manager/actions; the commands are in the profiles
    "fma": {
        "main": DESKTOP_GROUP,
        "main_exec": False,
        "main_keys": LAUNCH_MATCH_KEYS_FMA
        | {
            "Type",
            "Name",
            "Tooltip",
            "Description",
            "Icon",
            "Enabled",
            "Hidden",
            "TargetContext",
            "TargetLocation",
            "TargetToolbar",
            "ToolbarLabel",
            "Profiles",
            "ItemsList",
        },
        "action_prefix": "X-Action-Profile ",
        "action_keys": LAUNCH_MATCH_KEYS_FMA | {"Name", "Exec"},
        "list_key": "Profiles",
    },
    # elementary's contractor: share/contractor/*.contract, one command
    "contractor": {
        "main": "Contractor Entry",
        "main_exec": True,
        "main_keys": frozenset({"Name", "Description", "Icon", "MimeType", "Exec", "MaxFileSize"}),
        "action_prefix": None,
        "action_keys": frozenset(),
        "list_key": None,
    },
    # kglobalaccel components (share/kglobalaccel/*.desktop): desktop
    # entries, sanitised as such (sanitise_desktop)
    "desktop": {
        "main": DESKTOP_GROUP,
        "main_exec": True,
        "main_keys": None,
        "action_prefix": ACTION_PREFIX,
        "action_keys": None,
        "list_key": "Actions",
    },
}
LAUNCH_LOCALISED_KEYS = LOCALISED_KEYS | {"Tooltip", "Description", "ToolbarLabel"}

# Autostart entries (etc/xdg/autostart; Flatpak exports none, flatnix
# rewrites them through the launcher). Session managers read keys of
# their own that the allowlist drops; dropping them must never start
# more than before: an X-<Desktop>-Autostart-enabled that is not true, any
# start condition, an X-<Desktop>-HiddenUnderSystemd that is true (the
# session manager skips the entry when systemd manages the session) or an
# X-GNOME-Autostart-Phase (systemd's xdg-autostart-generator, which Plasma
# and other systemd-managed sessions use, skips entries that name a GNOME
# session phase) hides the entry instead (Hidden=true). Other phase and
# delay keys only change when an entry starts and are dropped.
AUTOSTART_ENABLED_RE = re.compile(r"(?i)^X-[A-Za-z0-9]+-Autostart-enabled\Z")
AUTOSTART_CONDITION_RE = re.compile(
    r"(?i)^(?:AutostartCondition|X-[A-Za-z0-9]+-autostart-condition)\Z"
)
AUTOSTART_HIDDEN_UNDER_SYSTEMD_RE = re.compile(r"(?i)^X-[A-Za-z0-9]+-HiddenUnderSystemd\Z")
AUTOSTART_PHASE_RE = re.compile(r"^X-GNOME-Autostart-Phase\Z")
# Exec-like keys never pass through untouched (intent groups are otherwise
# kept as Flatpak keeps them).
EXEC_LIKE_RE = re.compile(r"(?i)^(?:Try)?Exec")

KEYFILE_MAX = 1024 * 1024
MIME_MAX = 4 * 1024 * 1024
MIME_NS = "http://www.freedesktop.org/standards/shared-mime-info"
# shared-mime-info elements that are not exported: content sniffing (<magic>
# as in Flatpak; flatnix also drops the other content-based matchers,
# <root-XML> for XML documents and <treemagic> for directory trees) and the
# *-deleteall markers, which no application package needs.
MIME_DROPPED = ("magic", "magic-deleteall", "glob-deleteall", "root-XML", "treemagic")
MIME_GLOB_WEIGHT = "5"

# the GKeyFile name rules of g_key_file_is_group_name and g_key_file_is_key_name
_CTRL_RE = re.compile(r"[\x00-\x08\x0a-\x1f\x7f]")
_GROUP_LINE_RE = re.compile(r"^\[([^\[\]]*)\][ \t]*\Z")
_KEY_RE = re.compile(r"^([^=\[\]]+)(\[[\w.@-]+\])?\Z")
_WS = " \t\n\r\v\f"


def _decode(data):
    if isinstance(data, str):
        text = data
        if any(0xD800 <= ord(c) <= 0xDFFF for c in text):
            raise ExportError("not valid UTF-8")
        return text
    if len(data) > KEYFILE_MAX:
        raise ExportError(f"larger than {KEYFILE_MAX} bytes")
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError as e:
        raise ExportError("not valid UTF-8") from e


def parse_keyfile(data):
    """GKeyFile parse: [(group, {key: raw value})], duplicate groups merged
    and duplicate keys resolved (the last one wins), as GKeyFile does.
    Raises ExportError for everything GKeyFile refuses (a line that is
    neither a comment, a group nor a key, a key before the first group,
    an invalid group or key name) and for control characters, which no
    valid key file contains unescaped."""
    text = _decode(data)
    if len(text) > KEYFILE_MAX:
        raise ExportError(f"larger than {KEYFILE_MAX} bytes")
    groups = {}
    order = []
    cur = None
    for n, line in enumerate(text.split("\n"), 1):
        if line.endswith("\r"):
            line = line[:-1]
        if _CTRL_RE.search(line) or "\r" in line:
            raise ExportError(f"line {n}: control character")
        s = line.lstrip(_WS)
        if not s or s.startswith("#"):
            continue
        if s.startswith("["):
            m = _GROUP_LINE_RE.match(s)
            if not m or not m.group(1):
                raise ExportError(f"line {n}: invalid group header {s[:80]!r}")
            name = m.group(1)
            if name not in groups:
                groups[name] = {}
                order.append(name)
            cur = groups[name]
            continue
        if "=" not in s:
            raise ExportError(f"line {n}: not a key, group or comment: {s[:80]!r}")
        key, value = s.split("=", 1)
        key = key.rstrip(_WS)
        if not _KEY_RE.match(key) or key != key.strip():
            raise ExportError(f"line {n}: invalid key {key[:80]!r}")
        if cur is None:
            raise ExportError(f"line {n}: key {key!r} before the first group")
        cur[key] = value.lstrip(_WS)
    return [(name, groups[name]) for name in order]


def emit_keyfile(groups):
    out = []
    for name, keys in groups:
        if out:
            out.append("")
        out.append(f"[{name}]")
        out.extend(f"{k}={v}" for k, v in keys.items())
    return "\n".join(out) + "\n"


def split_key(key):
    """('Name', '[de]') for 'Name[de]', ('Name', None) for 'Name'."""
    m = _KEY_RE.match(key)
    return (m.group(1), m.group(2)) if m else (key, None)


def _group(groups, name):
    for g, keys in groups:
        if g == name:
            return keys
    return None


def _filter_keys(keys, allowed, dropped, drop_exec=False, localised=LOCALISED_KEYS):
    out = {}
    for k, v in keys.items():
        base, loc = split_key(k)
        if (
            base not in allowed
            or (loc is not None and base not in localised)
            or (drop_exec and EXEC_LIKE_RE.match(base))
        ):
            dropped.add(k)
            continue
        out[k] = v
    return out


def sanitise_desktop(data, autostart=False, keep_exec=True, extra_keys=()):
    """A desktop entry as Flatpak's export_desktop_file leaves it (Exec is
    rewritten by the caller): Type must be Application or Service; the
    [Desktop Entry] group keeps the allowed keys, [Desktop Action *] groups
    keep Exec, Icon and Name, groups named in Implements= are kept (without
    Exec-like keys), every other group is dropped. Returns (text, notes)."""
    groups = parse_keyfile(data)
    de = _group(groups, DESKTOP_GROUP)
    if de is None:
        raise ExportError(f"no [{DESKTOP_GROUP}] group")
    typ = unescape(de["Type"]) if "Type" in de else None
    if typ not in ("Application", "Service"):
        raise ExportError(f"Type={typ} is neither Application nor Service")
    intents = [i for i in split_list(de.get("Implements", "")) if i]
    allowed = ALLOWED_DESKTOP_ENTRY_KEYS | set(extra_keys)
    if not keep_exec:
        allowed = allowed - {"Exec"}
    action_allowed = ALLOWED_DESKTOP_ACTION_KEYS if keep_exec else {"Icon", "Name"}
    hide = []
    if autostart:
        for k, v in de.items():
            base = split_key(k)[0]
            if AUTOSTART_ENABLED_RE.match(base) and unescape(v).strip() not in ("true", "1"):
                hide.append(f"{k}={v}")
            elif AUTOSTART_CONDITION_RE.match(base):
                hide.append(f"{k}={v}")
            elif AUTOSTART_HIDDEN_UNDER_SYSTEMD_RE.match(base) and unescape(v).strip() in (
                "true",
                "1",
            ):
                hide.append(f"{k}={v}")
            elif AUTOSTART_PHASE_RE.match(base) and unescape(v).strip():
                hide.append(f"{k}={v}")
    dropped = set()
    dropped_groups = []
    out = []
    for name, keys in groups:
        if name == DESKTOP_GROUP:
            out.append((name, _filter_keys(keys, allowed, dropped)))
        elif name.startswith(ACTION_PREFIX):
            out.append((name, _filter_keys(keys, action_allowed, dropped)))
        elif name in intents:
            kept = {k: v for k, v in keys.items() if not EXEC_LIKE_RE.match(split_key(k)[0])}
            dropped |= set(keys) - set(kept)
            out.append((name, kept))
        else:
            dropped_groups.append(name)
    if hide:
        out[[n for n, _k in out].index(DESKTOP_GROUP)][1]["Hidden"] = "true"
    notes = []
    if dropped:
        notes.append("dropped keys " + ", ".join(sorted(dropped)))
    if dropped_groups:
        notes.append("dropped groups " + ", ".join(f"[{g}]" for g in dropped_groups))
    if hide:
        notes.append("hidden (not autostarted) because of " + ", ".join(sorted(hide)))
    return emit_keyfile(out), notes


def sanitise_launchfile(data, fmt):
    """A launch file (LAUNCH_FORMATS[fmt]) with only the allowed keys of its
    main group and action groups; other groups are dropped. The caller
    rewrites or removes each action. Returns (text, notes)."""
    spec = LAUNCH_FORMATS[fmt]
    if spec["main_keys"] is None:
        return sanitise_desktop(data, extra_keys=("TryExec",))
    groups = parse_keyfile(data)
    if _group(groups, spec["main"]) is None:
        raise ExportError(f"no [{spec['main']}] group")
    prefix = spec["action_prefix"]
    dropped = set()
    dropped_groups = []
    out = []
    for name, keys in groups:
        if name == spec["main"]:
            allowed = spec["main_keys"]
        elif prefix and name.startswith(prefix):
            allowed = spec["action_keys"]
        else:
            dropped_groups.append(name)
            continue
        out.append((name, _filter_keys(keys, allowed, dropped, localised=LAUNCH_LOCALISED_KEYS)))
    notes = []
    if dropped:
        notes.append("dropped keys " + ", ".join(sorted(dropped)))
    if dropped_groups:
        notes.append("dropped groups " + ", ".join(f"[{g}]" for g in dropped_groups))
    return emit_keyfile(out), notes


def sanitise_dbus_service(data, filename, extra_keys=()):
    """A D-Bus session service file as Flatpak exports it: the file name is
    <Name>.service, only [D-BUS Service] with Exec and Name (plus
    `extra_keys`) is kept. Returns (text, notes)."""
    groups = parse_keyfile(data)
    svc = _group(groups, DBUS_GROUP)
    if svc is None:
        raise ExportError(f"no [{DBUS_GROUP}] group")
    name = unescape(svc["Name"]) if "Name" in svc else None
    if not name or filename != name + ".service":
        raise ExportError(f"D-Bus service file {filename} has the wrong name ({name})")
    dropped = set()
    kept = _filter_keys(svc, ALLOWED_DBUS_SERVICE_KEYS | set(extra_keys), dropped)
    notes = []
    if dropped:
        notes.append("dropped keys " + ", ".join(sorted(dropped)))
    others = [g for g, _k in groups if g != DBUS_GROUP]
    if others:
        notes.append("dropped groups " + ", ".join(f"[{g}]" for g in others))
    return emit_keyfile([(DBUS_GROUP, kept)]), notes


def sanitise_search_provider(data):
    """A GNOME Shell search provider (share/gnome-shell/search-providers):
    DefaultDisabled=true is forced, as Flatpak's export_ini_file does, so
    the provider receives nothing until the user enables it. Returns
    (text, DesktopId, BusName); the caller checks that both belong to the
    group."""
    groups = parse_keyfile(data)
    sp = _group(groups, SEARCH_GROUP)
    if sp is None:
        raise ExportError(f"no [{SEARCH_GROUP}] group")
    for k in list(sp):
        if split_key(k)[0] == "DefaultDisabled":
            del sp[k]
    sp["DefaultDisabled"] = "true"
    desktop_id = unescape(sp.get("DesktopId", "")).strip()
    bus_name = unescape(sp.get("BusName", "")).strip()
    if not desktop_id or not bus_name:
        raise ExportError("DesktopId or BusName missing")
    return emit_keyfile(groups), desktop_id, bus_name


# -- names (common/flatpak-ref-utils.c) ---------------------------------------


def _initial_name_char(c, allow_dash):
    return ("A" <= c <= "Z") or ("a" <= c <= "z") or c == "_" or (allow_dash and c == "-")


def _name_char(c, allow_dash):
    return _initial_name_char(c, allow_dash) or ("0" <= c <= "9")


def name_matches_one_wildcard_prefix(name, prefixes, require_exact_match=False):
    """flatpak_name_matches_one_wildcard_prefix: `name` matches a prefix
    "org.foo" exactly or, for "org.foo.*", any name below it; without
    `require_exact_match` it may continue with anything that cannot be part
    of the last name element (org.foo-symbolic, org.foo.bar)."""
    longest = 0
    for prefix in prefixes:
        wildcard = prefix.endswith(".*")
        if wildcard:
            prefix = prefix[:-2]
        if not name.startswith(prefix):
            continue
        end = len(prefix)
        if (
            wildcard
            and name[end : end + 1] == "."
            and end + 1 < len(name)
            and _initial_name_char(name[end + 1], True)
        ):
            end += 2
            while end < len(name) and (
                _name_char(name[end], True)
                or (
                    name[end] == "."
                    and end + 1 < len(name)
                    and _initial_name_char(name[end + 1], True)
                )
            ):
                end += 1
        longest = max(longest, end)
    if longest == 0:
        return False
    if require_exact_match:
        return longest == len(name)
    return longest == len(name) or name[longest] == "." or not _name_char(name[longest], False)


# -- MIME packages -------------------------------------------------------------


def _reject_dtd(data):
    """A document type declaration (and with it every entity) is refused
    before the tree is built: no package needs one, and entities are how
    XML expands or pulls in content."""

    def refuse(*_args):
        raise ExportError("document type declaration")

    p = xml.parsers.expat.ParserCreate()
    p.StartDoctypeDeclHandler = refuse
    p.EntityDeclHandler = refuse
    p.UnparsedEntityDeclHandler = refuse
    try:
        p.Parse(data, True)
    # LookupError, ValueError: an encoding expat cannot read (unknown,
    # multi-byte) in the XML declaration
    except (xml.parsers.expat.ExpatError, LookupError, ValueError) as e:
        raise ExportError(f"invalid XML: {e}") from e


def _ns_local(tag):
    if not isinstance(tag, str) or not tag.startswith("{"):
        return None, tag
    ns, local = tag[1:].split("}", 1)
    return ns, local


def rewrite_mime_xml(data):
    """Flatpak's rewrite_mime_xml for share/mime/packages/*.xml: the root is
    <mime-info>, its children are <mime-type> (in the shared-mime-info
    namespace, which update-mime-database requires too); <magic> rules are
    removed and every <glob> gets weight 5, so a package cannot take over
    the detection of other file types. flatnix also removes
    <root-XML> and <treemagic> (content-based matching like <magic>),
    <magic-deleteall/> and <glob-deleteall/> and elements outside the
    shared-mime-info namespace. Returns (text, notes)."""
    if len(data) > MIME_MAX:
        raise ExportError(f"larger than {MIME_MAX} bytes")
    _reject_dtd(data)
    try:
        root = ET.fromstring(data)
    # LookupError, ValueError: an encoding expat cannot read (unknown,
    # multi-byte) in the XML declaration. _reject_dtd refuses those first
    # today; this stays so that the rewriter does not depend on it.
    except (ET.ParseError, LookupError, ValueError) as e:
        raise ExportError(f"invalid XML: {e}") from e
    if _ns_local(root.tag) != (MIME_NS, "mime-info"):
        raise ExportError(f"root element {root.tag} is not <mime-info>")
    notes = []
    for mt in root:
        if _ns_local(mt.tag) != (MIME_NS, "mime-type"):
            raise ExportError(f"<mime-info> child {mt.tag} is not <mime-type>")
    removed = {}

    def walk(parent):
        for el in list(parent):
            ns, local = _ns_local(el.tag)
            if ns != MIME_NS or local in MIME_DROPPED:
                parent.remove(el)
                key = local if ns == MIME_NS else el.tag
                removed[key] = removed.get(key, 0) + 1
                continue
            if local == "glob" and parent is not root:
                el.set("weight", MIME_GLOB_WEIGHT)
            walk(el)

    walk(root)
    for k in sorted(removed):
        notes.append(f"removed {removed[k]} <{k}>")
    ET.register_namespace("", MIME_NS)
    out = ET.tostring(root, encoding="unicode")
    return '<?xml version="1.0" encoding="UTF-8"?>\n' + out + "\n", notes
