# SPDX-License-Identifier: GPL-3.0-or-later
#
# App-ID resolution (architecture.md 5.2) against the Flathub permission DB
# (db/README.md, schemaVersion 2) and the curated alias table.

import json
import re
import xml.etree.ElementTree as ET

from .context import ESCAPE_BUS_NAMES, SHARED_LISTS, _bus_name_covers, is_valid_app_id
from .untrusted import read_file

APP_COMPONENT_TYPES = ("desktop-application", "desktop")


def _load(path):
    if not path:
        return None
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def strip_desktop(s):
    return s[:-8] if s.endswith(".desktop") else s


# Bus-name namespaces an app ID that only the package chose (step 6a) must
# not lie in: the session proxy lets every app own, and so talk to,
# <appId>.* and org.mpris.MediaPlayer2.<appId>.*, and its D-Bus service
# files under that name are exported. These namespaces hold the bus itself,
# the freedesktop.org services (systemd1, Flatpak, portal, secrets,
# Notifications, ...), the accessibility bus, GLib/GTK's services and
# flatnix's own IDs (org.flatnix.<pname>, org.flatnix.cli.<name>). The
# launcher refuses such a profile too.
RESERVED_ID_NAMESPACES = tuple(SHARED_LISTS["reservedIdNamespaces"])


def reserved_namespace(app_id):
    """The RESERVED_ID_NAMESPACES entry `app_id` lies in, or None."""
    for ns in RESERVED_ID_NAMESPACES:
        if app_id == ns or app_id.startswith(ns + "."):
            return ns
    return None


def escape_bus_name(app_id):
    """The ESCAPE_BUS_NAMES entry (a desktop shell's or compositor's
    service, lib/data/escape-bus-names.json) that the subtree
    `<app_id>.*` covers or that `app_id` lies below, or None. The proxy
    lets the app own, and so talk to, `<appId>.*`, and a shell serves all
    its names on one connection: either way the app would reach it. The
    launcher refuses such a profile when it is loaded
    (launcher/src/profile.rs escape_bus_name)."""
    for n in ESCAPE_BUS_NAMES:
        if _bus_name_covers(app_id + ".*", n):
            return n
    return None


# Components of org.flatnix.* whose subtrees hold IDs flatnix makes for
# other purposes: the cli sandboxes (org.flatnix.cli.<name>) and the
# imperative runs of `flatnix run` (org.flatnix.run.<pname>). A
# synthesized ID is never one of them, so no app can own the bus names of
# that subtree (the proxy lets an app own `<appId>.*`).
RESERVED_SYNTH_COMPONENTS = ("cli", "run")


def _pname_component(pname):
    s = re.sub(r"[^A-Za-z0-9_-]", "_", pname or "")
    if s == "":
        s = "app"
    if s[0].isdigit():
        s = "_" + s
    return s


def sanitize_pname(pname):
    """architecture.md 5.2 step 6b. Never org.flatnix.cli or
    org.flatnix.run (RESERVED_SYNTH_COMPONENTS)."""
    s = _pname_component(pname)
    if s in RESERVED_SYNTH_COMPONENTS:
        s = "_" + s
    return ("org.flatnix." + s)[:255]


def imperative_run_id(pname):
    """The app ID of an imperative run (`flatnix run`, docs/security-tradeoffs
    5.7) without --app-id: org.flatnix.run.<pname>. Never the ID of an
    installed package (sanitize_pname gives one component below
    org.flatnix, never `run`), whatever the package ships."""
    return ("org.flatnix.run." + _pname_component(pname))[:255]


_PROG_SUFFIXES = ("-wrapper", "-wrapped", "-launcher", "-bin", ".sh", ".py", ".wrapper")


def _norm_prog(name):
    """Program name for corroboration: basename, lower case, without a
    leading '.', a trailing '-wrapped' (makeWrapper) or a launcher suffix."""
    n = (name or "").rsplit("/", 1)[-1].lower().lstrip(".")
    changed = True
    while changed:
        changed = False
        for suf in _PROG_SUFFIXES:
            if n.endswith(suf) and len(n) > len(suf):
                n = n[: -len(suf)]
                changed = True
    return n


def _compact(name):
    """A program name without word separators: orca-slicer and OrcaSlicer,
    epic-games-launcher and EpicGamesLauncher are the same name."""
    return re.sub(r"[-_.]", "", name)


def _prog_forms(name):
    n = _norm_prog(name)
    base = (name or "").rsplit("/", 1)[-1].lower().lstrip(".")
    return {n, _compact(n), _compact(base)} - {""}


_RELEASE_LINE = re.compile(r"[0-9](?:[0-9A-Za-z.+~_-]*[0-9])?[-_.+~]?([A-Za-z]+)")


def release_line(version):
    """The release line a version string ends with (153.9.0esr -> esr,
    1.0-beta -> beta), lower case, or None."""
    m = _RELEASE_LINE.fullmatch(version or "")
    return m.group(1).lower() if m else None


def alias_keys(pname, version, desktop_ids, programs):
    """The curated alias lookups of a group, in order (architecture.md 5.2
    step 4): `<pname>@<release line>` (thunderbird-esr has the pname of
    thunderbird and version 153.9.0esr; '@' is in no derivation name), the
    pname, the desktop IDs, the programs."""
    tag = release_line(version)
    keys = [("byPname", f"{pname}@{tag}")] if pname and tag else []
    keys += [("byPname", pname)]
    keys += [("byDesktopId", d) for d in desktop_ids]
    keys += [("byBinary", n) for n in programs]
    return list(dict.fromkeys(keys))


# Identity signals (architecture.md 5.2, docs/security-tradeoffs 4.11): the
# fields of a package that can point at a Flathub app ID, each counted once.
# `id`: one of its metainfo, launchable, provides or desktop IDs names the
# app (exactly, or through a byDesktopId alias); `program`: one of its
# program names (desktop Exec programs, bin/*, meta.mainProgram) is the
# app's command, a binary the desktop-ID index lists for it or the last
# component of its ID, or a byBinary alias; `pname`: its Nix package name is
# a byPname alias of the app (also as <pname>@<release line>) or such a
# name; `homepage`: its meta.homepage is the app's. The first two come from
# the upstream sources, the last two from the Nix expression. All four are
# the package's own: they make a false claim harder, never impossible.
SIGNALS = ("id", "program", "pname", "homepage")
# which signal a hit of each alias table is
ALIAS_SIGNAL = {"byPname": "pname", "byDesktopId": "id", "byBinary": "program"}
# a Flathub match is adopted with two signals (the one that names the ID
# and one more); its broad grants (context.IDENTITY_GATED_FILESYSTEMS and
# IDENTITY_GATED_DEVICES) need three, or an explicit apps.<name>.appId.
# Any three of the four include one from the Nix expression.
CONFIRMING_SIGNALS = 3


def normalize_homepage(url):
    if not url or not isinstance(url, str):
        return None
    u = url.strip().lower()
    u = re.sub(r"^[a-z]+://", "", u)
    if u.startswith("www."):
        u = u[4:]
    return u.rstrip("/") or None


class Database:
    """Lazy view of the DB JSON files. Paths may be None (empty DB)."""

    def __init__(
        self, permissions=None, desktop_index=None, meta=None, aliases=None, arch="x86_64"
    ):
        self.perms = _load(permissions) or {}
        self.index = _load(desktop_index) or {}
        self.meta = _load(meta) or {}
        self.aliases = _load(aliases) or {}
        self.arch = arch
        self._last = None
        self._command = None
        self._home = None
        self._ids_sorted = None
        self._rebased_from = None

    # -- primitive lookups -------------------------------------------------

    def has(self, app_id):
        return app_id in self.perms

    def entry(self, app_id):
        return self.perms.get(app_id)

    def _prefix(self, stem):
        """Longest app id A with stem == A + ('.'|'-') + rest (Flatpak exports
        <appid>.*.desktop and <appid>-*.desktop)."""
        best = None
        parts = re.split(r"([.-])", stem)
        # candidate prefixes: join of leading parts ending before a separator
        acc = ""
        for i in range(0, len(parts) - 1, 2):
            acc += parts[i]
            if acc in self.perms and (best is None or len(acc) > len(best)):
                best = acc
            acc += parts[i + 1]
        return best

    def rebase_target(self, app_id):
        """The ID that Flathub's `eolRebase` of `app_id` points to, if that
        is another app in the DB."""
        reb = (self.perms.get(app_id) or {}).get("eolRebase")
        if not reb:
            return None
        parts = reb.split("/")
        new = parts[1] if len(parts) >= 2 and parts[0] == "app" else reb
        return new if new in self.perms and new != app_id else None

    def rebased_from(self, app_id):
        """The IDs whose `eolRebase` points to `app_id`."""
        if self._rebased_from is None:
            self._rebased_from = {}
            for k in self.perms:
                t = self.rebase_target(k)
                if t:
                    self._rebased_from.setdefault(t, set()).add(k)
        return self._rebased_from.get(app_id) or set()

    def eol_identity(self, found, declared):
        """docs/updates.md 3: (appId, eolRebasedFrom, eolRebaseNotFollowed)
        for the Flathub match `found` of a package that declares the IDs
        `declared` (metainfo ID, launchables, provides, replaces, desktop
        file IDs; in order).

        Flathub's `eolRebase` marks both renames and end-of-life apps that
        another program supersedes, and the DB cannot tell them apart. So
        the match is never moved to the eolRebase target: a package that
        matched the old ID is that program and may use the old ID in its
        own code (GApplication ID, bus names). It keeps the old ID; the
        target is reported. A rename is recognised from the other side:
        the match is the eolRebase target of an ID the package itself
        declares, and the data under that ID moves (launcher
        run/appdata.rs)."""
        new = self.rebase_target(found)
        if new:
            return found, None, new
        olds = self.rebased_from(found)
        for d in declared:
            if d in olds:
                return found, d, None
        return found, None, None

    def lookup(self, candidate, kind, prefix=False):
        """Return the Flathub app ID that `candidate` names, or None.
        kind: 'metainfo' (component/provides ids) or 'desktop' (desktop ids).
        Exact matches only, unless prefix=True (the longest-dotted-prefix
        rule; its results are only ever reported as candidates, never
        adopted: a prefix hit like org.kde.dolphin.foo -> org.kde.dolphin
        would hand another app's Flathub permissions and identity out)."""
        if not candidate:
            return None, None
        stem = strip_desktop(candidate)
        d = stem + ".desktop"
        by_mi = self.index.get("byMetainfoId") or {}
        by_d = self.index.get("byDesktopId") or {}
        found = None
        if kind == "metainfo":
            for key in (candidate, stem, d):
                if key in self.perms:
                    found = key
                    break
                if by_mi.get(key) in self.perms:
                    found = by_mi[key]
                    break
            if found is None and by_d.get(d) in self.perms:
                found = by_d[d]
        else:
            if by_d.get(d) in self.perms:
                found = by_d[d]
            elif stem in self.perms:
                found = stem
            elif by_mi.get(stem) in self.perms:
                found = by_mi[stem]
        if found is None and prefix:
            found = self._prefix(stem)
        return found

    def covers_flathub_id(self, app_id):
        """True if a Flathub app ID lies below `app_id` (io.github.user
        above io.github.user.App): owning `<app_id>.*` would take that
        app's bus names."""
        if not app_id:
            return False
        pre = app_id + "."
        ids = set(self.perms) | set(self.index.get("apps") or {})
        return any(k.startswith(pre) for k in ids)

    def flathub_id_below(self, app_id):
        """The first (sorted) Flathub app ID below `app_id`, or None
        (covers_flathub_id)."""
        if not app_id:
            return None
        pre = app_id + "."
        ids = set(self.perms) | set(self.index.get("apps") or {})
        return min((k for k in ids if k.startswith(pre)), default=None)

    def known_flathub_id(self, app_id):
        """True if `app_id` is (or was) a Flathub app ID or one of the
        desktop/metainfo IDs a Flathub app ships."""
        if not app_id:
            return False
        if app_id in self.perms or app_id in (self.index.get("apps") or {}):
            return True
        for table in ("byMetainfoId", "byDesktopId"):
            t = self.index.get(table) or {}
            if app_id in t or app_id + ".desktop" in t:
                return True
        return False

    def homepage_matches(self, app_id, homepage):
        """The package's meta.homepage is the one the desktop-ID index
        lists for `app_id` (normalised: no scheme, www. or trailing /)."""
        home = normalize_homepage(homepage)
        return bool(home) and home == normalize_homepage(
            ((self.index.get("apps") or {}).get(app_id) or {}).get("homepage")
        )

    def names_match(self, app_id, names):
        """One of `names` is the app's command, a binary the desktop-ID
        index lists for it, or the last component of its ID (_prog_forms:
        case, wrapper suffixes and word separators aside)."""
        want = set()
        for n in names:
            if n:
                want |= _prog_forms(n)
        if not want:
            return False
        e = self.perms.get(app_id) or {}
        have = _prog_forms(app_id.rsplit(".", 1)[-1]) | {_norm_prog(app_id)}
        if e.get("command"):
            have |= _prog_forms(e["command"])
        for b, apps in (self.index.get("byBinary") or {}).items():
            if app_id in (apps or []):
                have |= _prog_forms(b)
        return bool(want & have)

    def corroborated(self, app_id, names, homepage=None):
        """A Flathub match by desktop/metainfo ID is only adopted when the
        package agrees with the Flathub app in a second signal: one of its
        program names is the app's command, a binary the index lists for
        it, or the last ID component (word separators aside: orca-slicer
        is OrcaSlicer), or its meta.homepage is the app's homepage. The IDs
        alone are chosen by the package: without this, any package that
        ships e.g. com.visualstudio.code.desktop would get that app's
        identity and grants."""
        return self.homepage_matches(app_id, homepage) or self.names_match(app_id, names)

    # -- heuristic indices ---------------------------------------------------

    def _build_heuristics(self):
        self._last = {}
        self._command = {}
        for app_id, e in self.perms.items():
            self._last.setdefault(app_id.rsplit(".", 1)[-1].lower(), set()).add(app_id)
            cmd = e.get("command")
            if cmd:
                self._command.setdefault(cmd, set()).add(app_id)
        self._home = {}
        for app_id, a in (self.index.get("apps") or {}).items():
            h = normalize_homepage(a.get("homepage"))
            if h and app_id in self.perms:
                self._home.setdefault(h, set()).add(app_id)

    def heuristic(self, names, homepage):
        if self._last is None:
            self._build_heuristics()
        by_bin = self.index.get("byBinary") or {}
        cands = set()
        for n in names:
            if not n:
                continue
            cands |= self._last.get(n.lower(), set())
            cands |= self._command.get(n, set())
            for a in by_bin.get(n, []) or []:
                if a in self.perms:
                    cands.add(a)
        h = normalize_homepage(homepage)
        if h:
            cands |= self._home.get(h, set())
        return sorted(cands)

    # -- provenance --------------------------------------------------------

    def provenance(self, app_id):
        e = self.perms.get(app_id) or {}
        out = {"dbRef": f"app/{app_id}/{self.arch}/stable"}
        commit = (e.get("commits") or {}).get(self.arch)
        if not commit:
            commits = e.get("commits") or {}
            commit = next(iter(commits.values()), None) if commits else None
        if commit and re.fullmatch(r"[0-9a-f]{64}", commit):
            out["dbCommit"] = commit
        gen = self.meta.get("generated")
        if gen:
            out["dbGenerated"] = gen
        return out


# ---------------------------------------------------------------------------
# metainfo


def parse_metainfo(path):
    """Return list of (kind, id) candidates in order: ('metainfo', <id>),
    ('launchable', <desktop id>), ('provides', <id>) for app components."""
    try:
        root = ET.fromstring(read_file(path))
    # LookupError, ValueError: an encoding expat cannot read (unknown,
    # multi-byte) in the XML declaration
    except (ET.ParseError, OSError, UnicodeDecodeError, LookupError, ValueError):
        return [], []
    comps = [root] if root.tag in ("component", "application") else list(root.findall("component"))
    cands = []
    launchables = []
    for comp in comps:
        ctype = comp.get("type")
        if comp.tag == "application":
            ctype = "desktop"
        if ctype not in APP_COMPONENT_TYPES:
            continue
        idel = comp.find("id")
        if idel is not None and idel.text and idel.text.strip():
            cands.append(("metainfo", strip_desktop(idel.text.strip())))
        for la in comp.findall("launchable"):
            if la.get("type") == "desktop-id" and la.text and la.text.strip():
                v = la.text.strip()
                launchables.append(v if v.endswith(".desktop") else v + ".desktop")
                cands.append(("launchable", strip_desktop(v)))
        prov = comp.find("provides")
        if prov is not None:
            for p in prov.findall("id"):
                if p.text and p.text.strip():
                    cands.append(("provides", p.text.strip()))
        # AppStream <replaces>: IDs the app had before. Never an identity of
        # its own; only a rename's old ID (Database.eol_identity).
        rep = comp.find("replaces")
        if rep is not None:
            for p in rep.findall("id"):
                if p.text and p.text.strip():
                    cands.append(("replaces", strip_desktop(p.text.strip())))
    return cands, launchables


def own_id_variants(db, app_id, own_ids):
    """The IDs among `own_ids` (the package's metainfo, launchable,
    provides and desktop IDs) that differ from `app_id` only in case.

    Flathub's build sometimes rewrites an upstream ID to another case
    (meld's org.gnome.Meld is org.gnome.meld on Flathub). The program still
    asks the bus for the upstream ID (its GApplication ID), and D-Bus names
    are case-sensitive, so the implicit --own=<appId>.* does not cover it.
    The variant is the same identity in another spelling; it is refused
    when it is (or was) a Flathub app's ID, lies above one, names a
    reserved namespace or a desktop shell's bus name (escape_bus_name), or
    is no valid app ID. Other IDs the package
    declares are never granted: they may name another program."""
    out = []
    low = app_id.lower()
    for c in own_ids:
        c = strip_desktop(c)
        if c == app_id or c.lower() != low or c in out:
            continue
        if not is_valid_app_id(c) or db.known_flathub_id(c) or db.covers_flathub_id(c):
            continue
        if reserved_namespace(c) or escape_bus_name(c):
            continue
        out.append(c)
    return out


def own_id_refusal(db, c):
    """Why step 6a refuses the valid own ID `c` that is no Flathub app's ID,
    or None: it lies in a reserved bus-name namespace, covers or lies below
    a desktop shell's bus name (escape_bus_name), or lies above a Flathub
    app's ID. The app then runs under another ID, and a program that
    registers `c` on the session bus cannot start (the report's CHECK)."""
    ns = reserved_namespace(c)
    if ns:
        return f"reserved bus-name namespace {ns}"
    shell = escape_bus_name(c)
    if shell:
        return f"covers or lies below the desktop shell's bus name {shell}"
    below = db.flathub_id_below(c)
    if below:
        return f"above the Flathub app ID {below}"
    return None


def other_declared_ids(db, app_id, declared, variants):
    """The IDs among `declared` (the package's metainfo <id>s and its
    primary desktop ID) that differ from `app_id` in more than case and that
    the implicit --own=<appId>.* does not cover, for a Flathub match or an
    explicit appId. A GApplication or KDBusService program registers its
    own ID at start and exits when the proxy refuses it. None of them is
    granted: a package can declare any ID, and only own_id_variants ties
    the name to the app ID (architecture.md 5.2). The report names them
    with the exact grant, so only IDs a user could grant are listed: valid
    IDs that are no other Flathub app's, outside the reserved namespaces
    and the desktop shells' names."""
    out = []
    for c in declared:
        c = strip_desktop(c)
        if c in out or c in variants or c == app_id or c.startswith(app_id + "."):
            continue
        if c.lower() == app_id.lower() or not is_valid_app_id(c):
            continue
        tied = db.lookup(c, "metainfo") == app_id or db.lookup(c, "desktop") == app_id
        if (db.known_flathub_id(c) and not tied) or reserved_namespace(c) or escape_bus_name(c):
            continue
        out.append(c)
    return out


def resolve(db, *, metainfo_cands, desktop_ids, **kw):
    """`_resolve` plus, for a Flathub match or an explicit appId,
    `ownIdVariants`: the package's own IDs that differ from the resolved app
    ID only in case (own_id_variants), and `otherDeclaredIds`: its metainfo
    and primary desktop IDs that differ in more (other_declared_ids); both
    [] for an ID the package chose itself or a synthesized one.
    `desktop_ids` lists the primary desktop file first."""
    res = _resolve(db, metainfo_cands=metainfo_cands, desktop_ids=desktop_ids, **kw)
    own = [c for k, c in metainfo_cands if k != "replaces"] + list(desktop_ids)
    chosen = res["method"] not in ("own-id", "synthesized")
    res["ownIdVariants"] = own_id_variants(db, res["appId"], own) if chosen else []
    declared = [c for k, c in metainfo_cands if k == "metainfo"] + list(desktop_ids[:1])
    res["otherDeclaredIds"] = (
        other_declared_ids(db, res["appId"], declared, res["ownIdVariants"]) if chosen else []
    )
    return res


def _resolve(
    db,
    *,
    override_id,
    metainfo_cands,
    desktop_ids,
    alias_keys,
    heuristic_names,
    homepage,
    pname,
    allow_heuristic=True,
    program_names=None,
    adopt=True,
):
    """architecture.md 5.2. Returns dict(appId, method, matched(bool),
    eolRebasedFrom, heuristicCandidates, signals, confirmed).

    program_names: the group's executable names (desktop Exec programs,
    bins, mainProgram), not the pname. Steps 2-4 adopt a Flathub ID only
    when a second signal (SIGNALS) names it too: for steps 2 and 3 any
    signal but `id`, for an alias hit any signal but the alias table's own
    (ALIAS_SIGNAL). None disables the check (unit tests of the plain ID
    rules).

    signals: the SIGNALS that name the adopted Flathub ID (or its renamed
    one, eolRebasedFrom); confirmed: the ID is the user's (step 1) or
    CONFIRMING_SIGNALS of them name it. The builder withholds the broad
    grants of an unconfirmed match (wrap.py withhold_unconfirmed).

    adopt=False skips steps 2-4 (no Flathub identity from the package's own
    files): the entries of a launcher-only package that do not repeat an
    app's own commands (wrap.py launcher_groups). Their names would only
    corroborate another package's program."""
    res = {
        "eolRebasedFrom": None,
        "eolRebaseNotFollowed": None,
        "heuristicCandidates": [],
        "signals": [],
        "confirmed": False,
    }
    uncorroborated = set()
    # the package's own IDs, in order, for Database.eol_identity
    declared = [strip_desktop(c) for _k, c in metainfo_cands] + [
        strip_desktop(d) for d in desktop_ids
    ]
    # `replaces` names an earlier ID, never the package's identity
    metainfo_ids = [(k, c) for k, c in metainfo_cands if k != "replaces"]
    al = db.aliases or {}

    def lookup_kind(kind, cand):
        return "desktop" if kind == "provides" and cand.endswith(".desktop") else "metainfo"

    def signals_of(app_id):
        """The SIGNALS that name `app_id`."""
        out = set()
        if not app_id:
            return out
        if any(db.lookup(c, lookup_kind(k, c)) == app_id for k, c in metainfo_ids) or any(
            db.lookup(d, "desktop") == app_id for d in desktop_ids
        ):
            out.add("id")
        for table, key in alias_keys:
            if (al.get(table) or {}).get(key) == app_id:
                out.add(ALIAS_SIGNAL[table])
        if program_names and db.names_match(app_id, program_names):
            out.add("program")
        if pname and db.names_match(app_id, [pname]):
            out.add("pname")
        if db.homepage_matches(app_id, homepage):
            out.add("homepage")
        return out

    def adopt_hit(found, method, by):
        app_id, old, kept = db.eol_identity(found, declared)
        sig = signals_of(app_id) | signals_of(old)
        if program_names is not None and not (sig - {by}):
            uncorroborated.add(app_id)
            return False
        res.update(
            appId=app_id,
            method=method,
            matched=True,
            eolRebasedFrom=old,
            eolRebaseNotFollowed=kept,
            signals=[x for x in SIGNALS if x in sig],
            confirmed=len(sig) >= CONFIRMING_SIGNALS,
        )
        return True

    # step 1: the user's
    if override_id:
        found, _eol = (override_id, None) if db.has(override_id) else (None, None)
        res.update(appId=override_id, method="override", matched=found is not None, confirmed=True)
        return res
    # step 2
    for kind, cand in metainfo_ids if adopt else ():
        found = db.lookup(cand, lookup_kind(kind, cand))
        if found and adopt_hit(found, "launchable" if kind == "launchable" else "metainfo", "id"):
            return res
    # step 3
    for d in desktop_ids if adopt else ():
        found = db.lookup(d, "desktop")
        if found and adopt_hit(found, "desktop-id", "id"):
            return res
    # step 4: curated aliases. The table is curated, its keys are not: the
    # package chooses its pname, desktop IDs and program names, so a hit
    # needs a second signal like steps 2 and 3
    for table, key in alias_keys if adopt else ():
        target = (al.get(table) or {}).get(key)
        if target and db.has(target) and adopt_hit(target, "alias", ALIAS_SIGNAL[table]):
            return res
    # step 5: heuristic and prefix matches are *candidates only*. Adopting
    # them would give an unrelated package another app's identity
    # (~/.var/app/<id>, permission-store entries, ID-keyed overrides) and its
    # Flathub grants (host filesystem, org.freedesktop.Flatpak talk = host
    # command execution). They are recorded for the report so that a curated
    # alias (lib/data/aliases.json) or an explicit appId override can be added.
    if allow_heuristic:
        cands = set(db.heuristic(heuristic_names, homepage)) | uncorroborated
        for _kind, cand in metainfo_ids:
            found = db.lookup(cand, "metainfo", prefix=True)
            if found:
                cands.add(found)
        for d in desktop_ids:
            found = db.lookup(d, "desktop", prefix=True)
            if found:
                cands.add(found)
        res["heuristicCandidates"] = sorted(cands)[:20]
    elif uncorroborated:
        res["heuristicCandidates"] = sorted(uncorroborated)[:20]

    # step 6a: own reverse-DNS id, unless it is a Flathub app's: the app ID
    # keys ~/.var/app/<id>, $XDG_RUNTIME_DIR/app/<id>, the portals'
    # permission store and ID-keyed overrides, so a package must not take over
    # another app's identity (the launcher also refuses IDs of installed
    # Flatpaks, which the build cannot see). Nor may it name a reserved
    # bus-name namespace, lie above a Flathub ID, or cover or lie below a
    # desktop shell's bus name (escape_bus_name): the app may own <id>.*
    # on the session bus. The launch-time check (launcher run/mod.rs) only
    # sees a shell that runs at that moment.
    # A refused ID is recorded once (refusedOwnIds): the program still
    # registers it, and the report says so (own_id_refusal).
    def own_id_ok(c):
        if not is_valid_app_id(c) or db.known_flathub_id(c):
            return False
        if own_id_refusal(db, c):
            refused = res.setdefault("refusedOwnIds", [])
            if c not in refused:
                refused.append(c)
            return False
        return True

    for _kind, cand in metainfo_ids:
        c = strip_desktop(cand)
        if own_id_ok(c):
            res.update(appId=c, method="own-id", matched=False)
            return res
    for d in desktop_ids:
        c = strip_desktop(d)
        if own_id_ok(c):
            res.update(appId=c, method="own-id", matched=False)
            return res
    # step 6b
    res.update(appId=sanitize_pname(pname), method="synthesized", matched=False)
    return res
