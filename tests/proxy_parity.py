# SPDX-License-Identifier: GPL-3.0-or-later
#
# D-Bus proxy parity with Flatpak (the `proxy-parity` flake check).
#
# For every app and architecture of the Flathub database, the xdg-dbus-proxy
# rules flatnix gives the app must be the rules Flatpak gives it, apart from
# the differences that flatnix makes on purpose, each listed in ALLOWED with
# the section of docs/security-tradeoffs.md that explains it. A bus name that
# an app can own, see or talk to under Flatpak but not under flatnix (or the
# reverse) fails the check with the app, the bus and the rule.
#
# Tiers:
#   argv  Flatpak's argv is computed here from Flatpak's source (REFERENCE;
#         checked against the real flatpak by proxy-flatpak-oracle);
#         flatnix's is printed by the real launcher (`flatnix-run
#         --print-bwrap-args=json --with-proxy`) for a profile whose
#         permissions come from mkprofile's Flathub base layer
#         (context.flathub_base_context), as a build makes them.
#   live  A private dbus-daemon and the real xdg-dbus-proxy run both argvs
#         for a sample of apps (and all of them with --live-all), and every
#         probe name must get the same reply to RequestName, NameHasOwner and
#         a method call.
#   tray  A regression case: an app whose tray item name lies outside its
#         grants (com.protonvpn.www requests
#         org.kde.StatusNotifierItem-<id>-<pid> with dbus-python's
#         dbus.service.BusName). Its profile is a real wrapper's. Flatpak and
#         flatnix both refuse the name (ServiceUnknown), and a narrow
#         --own-name grant makes it work without opening anything else.
#   self-test  Mutations of flatnix's argv (no implicit own of the app ID,
#         an implicit org.kde.* grant, a talk grant turned into own) must
#         each fail the argv and live comparisons, and a grant dropped as a
#         host escape that reaches no service of ESCAPE_REFERENCE must fail
#         the argv comparison.
#
#   python3 -I -B tests/proxy_parity.py --mkprofile <lib/flatnix-mkprofile> \
#       --db <db dir> --launcher <flatnix-run> --profile <wrapper profile> \
#       --granted-profile <wrapper profile with the --own-name grant> \
#       --dbus-daemon <dbus-daemon> [--live-sample N | --live-all]
#
# The script needs dbus-python and PyGObject for the live tiers.

import argparse
import collections
import json
import os
import random
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor

SERVICE_UNKNOWN = "org.freedesktop.DBus.Error.ServiceUnknown"
ACCESS_DENIED = "org.freedesktop.DBus.Error.AccessDenied"
NAME_HAS_NO_OWNER = "org.freedesktop.DBus.Error.NameHasNoOwner"

# Placeholder addresses the launcher puts into the proxy argv; it never
# connects to them in a dry run.
ADDR = {
    "session": "unix:path=/flatnix-parity/session",
    "system": "unix:path=/flatnix-parity/system",
    "a11y": "unix:path=/flatnix-parity/a11y",
}

# The names of xdg-desktop-portal's own connection (launcher/src/run/proxy.rs
# PORTAL_SERVICE_NAMES).
PORTAL_SERVICE_NAMES = ("org.freedesktop.portal.Desktop", "org.freedesktop.background.Monitor")

# The Flatpak portal (launcher/src/run/proxy.rs FLATPAK_PORTAL). The profiles
# here have no options.spawn, so Spawn access is none: the launcher allows
# only CreateUpdateMonitor by the portal's name (SPAWN_NONE_RULE) instead of
# Flatpak's `*`, lowers a talk or own grant that covers the name to see, and
# refuses an app ID that covers it.
FLATPAK_PORTAL = "org.freedesktop.portal.Flatpak"
SPAWN_NONE_RULE = f"--call={FLATPAK_PORTAL}={FLATPAK_PORTAL}.CreateUpdateMonitor"

# The services of desktop shells' shared connections (launcher/src/run/proxy.rs
# SHARED_CONNECTIONS): a talk or own grant of one becomes see plus call and
# broadcast rules on the service's own object paths.
SHARED_SERVICE_NAMES = (
    "org.gnome.Mutter.IdleMonitor",
    "org.gnome.Mutter.DisplayConfig",
    "org.gnome.Mutter.ScreenCast",
    "org.gnome.Mutter.InputCapture",
    "org.gnome.Mutter.InputMapping",
    "org.gnome.Mutter.ServiceChannel",
    "org.gnome.Mutter.DebugControl",
    "org.gnome.Mutter.Devkit",
    "org.gnome.Mutter.X11",
    "org.freedesktop.a11y.Manager",
    "org.gtk.Notifications",
    "org.gnome.keyring.SystemPrompter",
    "org.gtk.MountOperationHandler",
    "org.freedesktop.ScreenSaver",
    "org.kde.screensaver",
    "org.kde.kglobalaccel",
    "org.kde.keyboard",
    "org.kde.kappmenuview",
    "org.kde.touchpad",
    "org.freedesktop.Notifications",
    "org.kde.JobViewServer",
    "org.kde.kuiserver",
    "org.kde.klipper",
    "com.canonical.Unity",
    "org.freedesktop.impl.portal.desktop.plasmanotify",
    "org.cinnamon.ScreenSaver",
    "org.cinnamon.Screenshot",
    "org.cinnamon.Muffin.IdleMonitor",
    "org.cinnamon.Muffin.DisplayConfig",
    "org.cinnamon.Muffin.ScreenCast",
    "org.cinnamon.Muffin.Debug",
    "org.gnome.Magnifier",
    "org.gnome.Caribou.Keyboard",
    "org.gnome.Panel",
    "org.freedesktop.FileManager1",
)

SPAWN_ACCESS_DOC = "docs/security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam"  # noqa: E501
DYNAMIC_LAUNCHER_DOC = (
    "docs/security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in"
)
ESCAPE_DOC = "docs/security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub"  # noqa: E501

# Differences flatnix makes on purpose. Every difference the check finds
# must be one of these; the doc anchor says why it is there.
ALLOWED = {
    "escape-grant": ESCAPE_DOC,
    "escape-socket": ESCAPE_DOC,
    "escape-tray": ESCAPE_DOC,
    "portal-call-rules": DYNAMIC_LAUNCHER_DOC,
    "portal-grant-lowered": DYNAMIC_LAUNCHER_DOC,
    "portal-app-id-refused": DYNAMIC_LAUNCHER_DOC,
    "spawn-call-rule": SPAWN_ACCESS_DOC,
    "spawn-grant-lowered": SPAWN_ACCESS_DOC,
    "spawn-app-id-refused": SPAWN_ACCESS_DOC,
    "shared-connection-narrowed": (
        "docs/security-tradeoffs.md"
        "#49-grants-of-names-that-share-a-desktop-shells-connection-are-narrowed"
    ),
}

A11Y_FIXED = [
    "--filter",
    "--sloppy-names",
    "--broadcast=org.a11y.atspi.Registry=org.a11y.atspi.Registry.EventListenerRegistered@/org/a11y/atspi/registry",
    "--broadcast=org.a11y.atspi.Registry=org.a11y.atspi.Registry.EventListenerDeregistered@/org/a11y/atspi/registry",
    "--call=org.a11y.atspi.Registry=org.a11y.atspi.Socket.Embed@/org/a11y/atspi/accessible/root",
    "--call=org.a11y.atspi.Registry=org.a11y.atspi.Socket.Unembed@/org/a11y/atspi/accessible/root",
    "--call=org.a11y.atspi.Registry=org.a11y.atspi.Registry.GetRegisteredEvents@/org/a11y/atspi/registry",
    "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.GetKeystrokeListeners@/org/a11y/atspi/registry/deviceeventcontroller",
    "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.GetDeviceEventListeners@/org/a11y/atspi/registry/deviceeventcontroller",
    "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.NotifyListenersSync@/org/a11y/atspi/registry/deviceeventcontroller",
    "--call=org.a11y.atspi.Registry=org.a11y.atspi.DeviceEventController.NotifyListenersAsync@/org/a11y/atspi/registry/deviceeventcontroller",
]

# A well-known bus name (the D-Bus specification, without the length limit).
WELL_KNOWN = re.compile(r"[A-Za-z_-][A-Za-z0-9_-]*(\.[A-Za-z_-][A-Za-z0-9_-]*)+")

POLICY_RANK = {"none": 0, "see": 1, "talk": 2, "own": 3}

# The host services whose grants flatnix does not take from Flathub, as
# docs/architecture.md 5.3 lists them (docs/security-tradeoffs.md 4.3).
# Written here and not read from mkprofile (lib/data/escape-bus-names.json):
# a grant that mkprofile drops as a host escape but that reaches none of
# these is a difference from Flatpak that no document explains, and fails.
ESCAPE_REFERENCE = (
    "org.freedesktop.Flatpak",
    "org.freedesktop.systemd1",
    "org.gnome.Shell",
    "org.gnome.Mutter.RemoteDesktop",
    "org.kde.KWin",
    "org.kde.kwin",
    "org.kde.plasmashell",
    "org.Cinnamon",
    "org.cinnamon.Muffin.RemoteDesktop",
    "org.kde.klauncher5",
    "org.kde.klauncher6",
    "org.kde.krunner",
    # file managers that run programs or copy and move any file
    "org.gnome.Nautilus",
    "org.Nemo",
    "org.xfce.Thunar",
    "org.xfce.FileManager",
    # terminals that run commands
    "org.gnome.Terminal",
    "org.kde.konsole",
    "org.kde.yakuake",
    "org.gnome.Ptyxis",
    "app.devsuite.Ptyxis",
    "org.gnome.Console",
    "org.xfce.Terminal5",
    "org.guake3.RemoteControl",
    "com.gexperts.Tilix",
    "net.tenshu.Terminator2",
    "io.elementary.terminal",
    # apps that embed Konsole's KPart (its sessions' runCommand)
    "org.kde.dolphin",
    "org.kde.kate",
)
# The sockets that remove the proxy (an unfiltered bus).
ESCAPE_SOCKETS = ("session-bus", "system-bus")

# The tray names that flatnix keeps from a dropped escape wildcard which
# covers them (security-tradeoffs.md 4.3): KDE's StatusNotifierItem names of
# the app's PID (2 in its sandbox) and the watcher. A dropped wildcard must
# leave exactly these rules, at most at its own policy, and nothing else.
TRAY_NAMES = {"org.kde.StatusNotifierWatcher": "talk"} | {
    f"org.kde.StatusNotifierItem-2-{n}": "own" for n in range(1, 5)
}


# --------------------------------------------------------------- reference
# Flatpak 1.19.5 (flatpak/flatpak 7f83d9e), written from its source and not
# from flatnix's code. The `proxy-flatpak-oracle` check (tests/proxy_oracle.py)
# holds flatpak_args to the argv that nixpkgs' real `flatpak run` gives for
# the same metadata, so a Flatpak update that changes it fails there.


def ref_entry_for_arch(entry, arch):
    """The DB's archOverrides.<arch> applied (null removes a key)."""
    e = dict(entry)
    for k, v in ((entry.get("archOverrides") or {}).get(arch) or {}).items():
        if v is None:
            e.pop(k, None)
        else:
            e[k] = v
    return e


def ref_socket(entry, name):
    """Whether the app's metadata grants a socket (sockets=NAME)."""
    return name in ((entry.get("context") or {}).get("sockets") or [])


def ref_bus_filters(policies, implicit):
    """flatpak_context_add_bus_filters (flatpak-context.c:3645-3699): the
    implicit owns of the session bus, then each policy above none.
    flatpak_app_compute_permissions (flatpak-run.c:1215-1224) resets the
    runtime's permissions, so only the app's own policies count."""
    v = ["--filter"] + implicit
    for name, pol in policies.items():
        if POLICY_RANK[pol] > 0:
            v.append(f"--{pol}={name}")
    return v


def flatpak_args(entry, app_id):
    """{bus: argv list | "unfiltered" | None} for one DB entry (already for
    one architecture). None: the app gets no such bus."""
    out = {}
    # flatpak_run_add_session_dbus_args (flatpak-run-dbus.c:233-310)
    if ref_socket(entry, "session-bus"):
        out["session"] = "unfiltered"
    else:
        out["session"] = ref_bus_filters(
            entry.get("sessionBus") or {},
            [f"--own={app_id}.*", f"--own=org.mpris.MediaPlayer2.{app_id}.*"],
        ) + [
            "--call=org.freedesktop.portal.*=*",
            "--broadcast=org.freedesktop.portal.*=@/org/freedesktop/portal/*",
        ]
    # flatpak_run_add_system_dbus_args (flatpak-run-dbus.c:312-374):
    # a proxy when the context has any system-bus policy
    # (flatpak_context_get_needs_system_bus_proxy)
    sysb = entry.get("systemBus") or {}
    if ref_socket(entry, "system-bus"):
        out["system"] = "unfiltered"
    elif sysb:
        out["system"] = ref_bus_filters(sysb, [])
    else:
        out["system"] = None
    # flatpak_run_add_a11y_dbus_args (flatpak-run-dbus.c:376-480)
    out["a11y"] = (
        A11Y_FIXED
        + ref_bus_filters(entry.get("a11yBus") or {}, [])
        + [f"--call={app_id}.Sandboxed.*=org.a11y.atspi.Socket.Embedded"]
    )
    return out


# ----------------------------------------------------------------- flatnix


def split_proxy_argv(argv):
    """The launcher's dry-run proxy command line -> {bus: rules}."""
    i = argv.index("--fd={fd:sync}")
    rest = argv[i + 1 :]
    by_addr = {v: k for k, v in ADDR.items()}
    out = {}
    cur = None
    j = 0
    while j < len(rest):
        a = rest[j]
        if a in by_addr:
            cur = by_addr[a]
            out[cur] = []
            j += 2  # the address and the socket placeholder
            continue
        out[cur].append(a)
        j += 1
    return out


class Launcher:
    def __init__(self, path, template, workdir):
        self.path = path
        self.template = template
        self.workdir = workdir
        self.home = os.path.join(workdir, "home")
        self.rt = os.path.join(workdir, "rt")
        for d in (self.home, self.rt):
            os.makedirs(d, mode=0o700, exist_ok=True)

    def env(self):
        e = {
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "HOME": self.home,
            "XDG_RUNTIME_DIR": self.rt,
            "DBUS_SESSION_BUS_ADDRESS": ADDR["session"],
            "DBUS_SYSTEM_BUS_ADDRESS": ADDR["system"],
            "AT_SPI_BUS_ADDRESS": ADDR["a11y"],
            "WAYLAND_DISPLAY": "wayland-0",
        }
        return e

    def profile(self, app_id, permissions, tag):
        p = json.loads(json.dumps(self.template))
        p["appId"] = app_id
        p["permissions"] = permissions
        # Flathub's display sockets as they are: the build's X11 policy
        # (docs/wayland-only.md) rewrites them, never the buses
        p["options"]["x11"] = "flatpak"
        # Spawn access none, as for every app without apps.<name>.spawn
        p["options"].pop("spawn", None)
        path = os.path.join(self.workdir, f"p-{tag}.json")
        with open(path, "w", encoding="utf-8") as f:
            json.dump(p, f)
        return path

    def dry_run(self, profile_path):
        """(returncode, {bus: rules}, bwrap argv, stderr)"""
        r = subprocess.run(
            [self.path, "--profile", profile_path, "--print-bwrap-args=json", "--with-proxy"],
            env=self.env(),
            capture_output=True,
            text=True,
            timeout=120,
        )
        if r.returncode != 0:
            return r.returncode, None, None, r.stderr
        d = json.loads(r.stdout)
        return 0, split_proxy_argv(d["proxy"]) if d.get("proxy") else {}, d["bwrap"], r.stderr


def flatnix_args(launcher, mkprofile_context, entry, app_id, tag):
    dropped = []
    ctx = mkprofile_context.flathub_base_context(entry, dropped)
    perms = ctx.profile_permissions()
    path = launcher.profile(app_id, perms, tag)
    rc, buses, bwrap, err = launcher.dry_run(path)
    return rc, buses, bwrap, err, dropped, ctx


# --------------------------------------------------------------- comparison


def name_covers(granted, target):
    """xdg-dbus-proxy's name match: NAME, or NAME.* for NAME and below."""
    if granted.endswith(".*"):
        p = granted[:-2]
        return target == p or target.startswith(p + ".")
    return granted == target


def reaches_escape(granted):
    """Whether the grant `granted` reaches a service of ESCAPE_REFERENCE:
    it covers the name, or names a connection below it (whose owner also
    serves the service's interfaces, docs/architecture.md 5.3), or a
    KDBusService instance name `<name>-<pid>` of one, or Terminator's
    per-display name `<name><32 hex digits>`."""
    pre = granted[:-2] if granted.endswith(".*") else granted
    return any(
        name_covers(granted, n)
        or pre == n
        or pre.startswith(n + ".")
        or re.match(re.escape(n) + r"(-[0-9]+|[0-9a-f]{32})(\.|$)", pre)
        for n in ESCAPE_REFERENCE
    )


def bus_rule_name(rule):
    """(flag, name) of a --see/--talk/--own rule, else None."""
    for flag in ("--see=", "--talk=", "--own="):
        if rule.startswith(flag):
            return flag[2:-1], rule[len(flag) :]
    return None


def portal_call_rule(rule):
    """A --call rule inside the portal namespace, which Flatpak's
    `--call=org.freedesktop.portal.*=*` covers."""
    if not rule.startswith("--call="):
        return False
    name = rule[len("--call=") :].split("=", 1)[0]
    return name_covers("org.freedesktop.portal.*", name[:-2] if name.endswith(".*") else name)


def shared_rule_service(rule):
    """The service of a --call/--broadcast rule that the launcher adds for a
    narrowed SHARED_SERVICE_NAMES grant (`NAME=*@PATH`), else None."""
    for flag in ("--call=", "--broadcast="):
        if rule.startswith(flag):
            name, _, r = rule[len(flag) :].partition("=")
            if name in SHARED_SERVICE_NAMES and r.startswith("*@"):
                return name
    return None


def shared_narrowed(fn_name):
    """The SHARED_SERVICE_NAMES that a grant of `fn_name` covers."""
    return {n for n in SHARED_SERVICE_NAMES if name_covers(fn_name, n)}


def escape_drops(dropped):
    """(bus names, sockets) that strip_escape_grants dropped."""
    esc = [d for d in dropped if d.get("reason", "").startswith("host-escape grant")]
    names = {d["value"].rsplit("=", 1)[0] for d in esc if d["kind"] == "bus-name"}
    sockets = {d["value"] for d in esc if d["kind"] == "socket"}
    return names, sockets


def tray_rules(granted, policy):
    """The rules of TRAY_NAMES that a dropped wildcard `granted` with
    `policy` covers, at the tray name's policy."""
    if not granted.endswith(".*"):
        return []
    return [
        f"--{p}={n}"
        for n, p in TRAY_NAMES.items()
        if name_covers(granted, n) and POLICY_RANK[policy] >= POLICY_RANK[p]
    ]


def compare(_app_id, ref, got, dropped):
    """Differences between Flatpak's argv `ref` and flatnix's `got` for one
    app, each (kind, bus, detail); kind is a key of ALLOWED or "UNEXPECTED".
    `ref` is Flatpak's argv for the entry without the sockets flatnix
    dropped (escape-socket, counted by the caller)."""
    out = []
    dropped_names, _ = escape_drops(dropped)
    for d in dropped:
        if d.get("kind") == "bus-name" and not d.get("reason", "").startswith("host-escape grant"):
            out.append(("UNEXPECTED", "-", f"database grant not loaded: {d}"))
    for bus in ("session", "system", "a11y"):
        r = ref.get(bus)
        g = got.get(bus)
        if r == "unfiltered" or r is None or g is None:
            if r != g:
                out.append(("UNEXPECTED", bus, f"Flatpak: {r!r}; flatnix: {g!r}"))
            continue
        rc = collections.Counter(r)
        gc = collections.Counter(g)
        missing = list((rc - gc).elements())
        extra = list((gc - rc).elements())
        # Spawn access none: the Flatpak portal only by its name and only for
        # CreateUpdateMonitor (Flatpak's catch-all covers it)
        if bus == "session":
            if f"--call={FLATPAK_PORTAL}=*" in g or SPAWN_NONE_RULE not in g:
                out.append(("UNEXPECTED", bus, "Spawn reachable with Spawn access none"))
            elif SPAWN_NONE_RULE in extra:
                extra.remove(SPAWN_NONE_RULE)
                out.append(("spawn-call-rule", bus, SPAWN_NONE_RULE))
        # portal call rules: Flatpak's catch-all becomes per-interface rules
        if bus == "session" and "--call=org.freedesktop.portal.*=*" in missing:
            narrowed = [x for x in extra if portal_call_rule(x)]
            if narrowed:
                missing.remove("--call=org.freedesktop.portal.*=*")
                extra = [x for x in extra if x not in narrowed]
                out.append(("portal-call-rules", bus, f"{len(narrowed)} interface rules"))
        narrowed = set()
        for m in list(missing):
            fn = bus_rule_name(m)
            if bus != "session" or not fn or fn[0] not in ("talk", "own"):
                continue
            lowered = f"--see={fn[1]}"
            if fn[1] in dropped_names and reaches_escape(fn[1]):
                missing.remove(m)
                out.append(("escape-grant", bus, m))
                for t in tray_rules(fn[1], fn[0]):
                    if t in extra:
                        extra.remove(t)
                        out.append(("escape-tray", bus, f"{m} -> {t}"))
                    elif t not in g:
                        out.append(("UNEXPECTED", bus, f"{m} dropped without its tray name {t}"))
            elif lowered in extra and shared_narrowed(fn[1]):
                missing.remove(m)
                extra.remove(lowered)
                narrowed |= shared_narrowed(fn[1])
                out.append(("shared-connection-narrowed", bus, f"{m} -> {lowered}"))
            elif lowered in extra and any(name_covers(fn[1], n) for n in PORTAL_SERVICE_NAMES):
                missing.remove(m)
                extra.remove(lowered)
                out.append(("portal-grant-lowered", bus, f"{m} -> {lowered}"))
            elif lowered in extra and name_covers(fn[1], FLATPAK_PORTAL):
                missing.remove(m)
                extra.remove(lowered)
                out.append(("spawn-grant-lowered", bus, f"{m} -> {lowered}"))
        extra = [x for x in extra if shared_rule_service(x) not in narrowed]
        for m in missing:
            out.append(("UNEXPECTED", bus, f"Flatpak has {m}, flatnix does not"))
        for x in extra:
            out.append(("UNEXPECTED", bus, f"flatnix has {x}, Flatpak does not"))
    return out


def without_sockets(entry, sockets):
    e = dict(entry)
    c = dict(e.get("context") or {})
    c["sockets"] = [s for s in c.get("sockets") or [] if s not in sockets]
    e["context"] = c
    return e


def run_argv_tier(args, launcher, ctxmod, db):
    """All app/arch pairs. Returns (count, Counter of allowed kinds,
    unexpected list, [(job, ref, got, dropped)] for the live tier)."""
    jobs = []
    for app_id in sorted(db):
        for arch in db[app_id].get("arches") or ["x86_64"]:
            jobs.append((app_id, arch))
    if args.limit:
        jobs = jobs[: args.limit] + [j for j in jobs[args.limit :] if j[0] == "com.protonvpn.www"]

    def one(job):
        app_id, arch = job
        e = ref_entry_for_arch(db[app_id], arch)
        rc, got, bwrap, err, dropped, _ = flatnix_args(
            launcher, ctxmod, ctxmod.entry_for_arch(db[app_id], arch), app_id, f"{app_id}-{arch}"
        )
        diffs = []
        # a dropped --socket=session-bus or system-bus: flatnix filters the
        # bus; compare with Flatpak's argv for the entry without the socket
        _, socks = escape_drops(dropped)
        socks = {s for s in socks if ref_socket(e, s)}
        for s in sorted(socks - set(ESCAPE_SOCKETS)):
            diffs.append(("UNEXPECTED", "-", f"--socket={s} dropped as a host escape"))
        socks &= set(ESCAPE_SOCKETS)
        for s in sorted(socks):
            diffs.append(
                ("escape-socket", s.split("-")[0], f"--socket={s} not taken: the bus is filtered")
            )
        ref = flatpak_args(without_sockets(e, socks), app_id)
        if rc != 0:
            covers = any(name_covers(app_id + ".*", n) for n in PORTAL_SERVICE_NAMES)
            if covers and "dynamicLauncher" in err:
                return (
                    job,
                    ref,
                    None,
                    dropped,
                    diffs + [("portal-app-id-refused", "session", err.strip())],
                )
            if name_covers(app_id + ".*", FLATPAK_PORTAL) and "options.spawn" in err:
                return (
                    job,
                    ref,
                    None,
                    dropped,
                    diffs + [("spawn-app-id-refused", "session", err.strip())],
                )
            return (
                job,
                ref,
                None,
                dropped,
                [("UNEXPECTED", "-", f"flatnix-run exit {rc}: {err.strip()[-400:]}")],
            )
        diffs += compare(app_id, ref, got, dropped)
        if "--unshare-pid" not in bwrap:
            diffs.append(
                (
                    "UNEXPECTED",
                    "-",
                    "no --unshare-pid: Flatpak always gives the app its own PID namespace",
                )
            )
        return job, ref, got, dropped, diffs

    kinds = collections.Counter()
    unexpected = []
    pairs = []
    workers = max(1, min(8, os.cpu_count() or 1))
    with ThreadPoolExecutor(max_workers=workers) as ex:
        for job, ref, got, dropped, diffs in ex.map(one, jobs):
            for k, bus, detail in diffs:
                if k == "UNEXPECTED":
                    unexpected.append((job, bus, detail))
                else:
                    kinds[k] += 1
            if got is not None:
                pairs.append((job, ref, got, dropped))
    return len(jobs), kinds, unexpected, pairs


# -------------------------------------------------------------------- live

HOST_NAMES = [
    "org.kde.StatusNotifierWatcher",
    "org.kde.KWin",
    "org.freedesktop.secrets",
    "org.freedesktop.Notifications",
    "org.freedesktop.portal.Desktop",
    "org.freedesktop.Flatpak",
]


def host_services(addr):
    """Run on the bus as the host's services: own HOST_NAMES and answer
    calls (Peer.Ping is answered by libdbus) until killed."""
    import dbus
    import dbus.mainloop.glib
    from gi.repository import GLib

    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.bus.BusConnection(addr)
    for n in HOST_NAMES:
        bus.request_name(n, 4)  # DBUS_NAME_FLAG_DO_NOT_QUEUE
    print("ready", flush=True)
    GLib.MainLoop().run()


def probe_names(app_id, rules):
    names = [
        app_id,
        f"{app_id}.X",
        f"{app_id}.StatusNotifierItem-2",
        f"org.mpris.MediaPlayer2.{app_id}",
        f"org.mpris.MediaPlayer2.{app_id}.X",
        f"org.kde.StatusNotifierItem-{app_id}-2",
        "org.kde.StatusNotifierItem-2-1",
        "org.freedesktop.portal.Documents",
        "org.freedesktop.background.Monitor",
    ] + HOST_NAMES
    for r in rules:
        fn = bus_rule_name(r)
        if not fn:
            continue
        n = fn[1]
        if n.endswith(".*"):
            p = n[:-2]
            names += [p, f"{p}.X"]
            if "." in p:
                names.append(p.rsplit(".", 1)[0])
        else:
            names += [n, f"{n}.X"]
    seen = set()
    return [n for n in names if WELL_KNOWN.fullmatch(n) and not (n in seen or seen.add(n))]


class Bus:
    """A private session bus with the host's services and proxies on it."""

    def __init__(self, daemon, workdir):
        self.workdir = workdir
        self.path = os.path.join(workdir, "bus")
        conf = os.path.join(workdir, "bus.conf")
        with open(conf, "w", encoding="utf-8") as f:
            f.write(
                '<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"'
                ' "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">\n'
                f"<busconfig><type>session</type><listen>unix:path={self.path}</listen>"
                "<auth>EXTERNAL</auth>"
                '<policy context="default"><allow send_destination="*" eavesdrop="true"/>'
                '<allow eavesdrop="true"/><allow own="*"/></policy></busconfig>\n'
            )
        self.addr = f"unix:path={self.path}"
        self.procs = []
        d = subprocess.Popen(
            [daemon, "--config-file", conf, "--nofork", "--print-address"],
            stdout=subprocess.PIPE,
            text=True,
        )
        self.procs.append(d)
        d.stdout.readline()
        h = subprocess.Popen(
            [sys.executable, "-I", "-B", os.path.abspath(__file__), "--host-services", self.addr],
            stdout=subprocess.PIPE,
            text=True,
        )
        self.procs.append(h)
        if h.stdout.readline().strip() != "ready":
            raise SystemExit("host services did not start")
        self.n = 0

    def proxy(self, proxy_bin, argvs):
        """Start one xdg-dbus-proxy for several filtered buses; returns
        their addresses."""
        r, w = os.pipe()
        cmd = [proxy_bin, f"--fd={w}"]
        socks = []
        for rules in argvs:
            self.n += 1
            s = os.path.join(self.workdir, f"p{self.n}")
            socks.append(s)
            cmd += [self.addr, s] + rules
        p = subprocess.Popen(cmd, pass_fds=(w,))
        os.close(w)
        if os.read(r, 1) != b"x":
            raise SystemExit(f"xdg-dbus-proxy did not start: {cmd}")
        return p, r, [f"unix:path={s}" for s in socks]

    def close(self):
        for p in reversed(self.procs):
            p.send_signal(signal.SIGTERM)
            p.wait()


def replies(addr, names):
    """What the bus (through a proxy) answers this client, per name."""
    import dbus

    bus = dbus.bus.BusConnection(addr)
    dbus_iface = dbus.Interface(
        bus.get_object("org.freedesktop.DBus", "/org/freedesktop/DBus"), "org.freedesktop.DBus"
    )
    out = {}
    for n in names:
        try:
            bus.request_name(n, 4)
            out["RequestName " + n] = "granted"
            bus.release_name(n)
        except dbus.exceptions.DBusException as e:
            out["RequestName " + n] = e.get_dbus_name()
        try:
            out["NameHasOwner " + n] = bool(dbus_iface.NameHasOwner(n))
        except dbus.exceptions.DBusException as e:
            out["NameHasOwner " + n] = e.get_dbus_name()
        try:
            bus.call_blocking(n, "/", "org.freedesktop.DBus.Peer", "Ping", "", (), timeout=10)
            out["Ping " + n] = "ok"
        except dbus.exceptions.DBusException as e:
            out["Ping " + n] = e.get_dbus_name()
    bus.close()
    return out


def live_compare(bus, proxy_bin, app_id, ref_rules, got_rules):
    names = probe_names(app_id, ref_rules + got_rules)
    p, fd, (a_ref, a_got) = bus.proxy(proxy_bin, [ref_rules, got_rules])
    try:
        r_ref = replies(a_ref, names)
        r_got = replies(a_got, names)
    finally:
        p.terminate()
        p.wait()
        os.close(fd)
    return [(k, r_ref[k], r_got[k]) for k in r_ref if r_ref[k] != r_got[k]]


def explained(key, ref_rules, got_rules):
    """A live difference that an allowed argv difference explains: a name
    under a dropped escape grant, a lowered portal grant or a narrowed
    shared-connection grant, or a call to the portal namespace. host_services
    owns every HOST_NAMES on one connection, so a narrowed grant of one of
    them also changes calls to the others."""
    name = key.split(" ", 1)[1]
    extra = set(ref_rules) ^ set(got_rules)
    if name in HOST_NAMES and any(
        (fn := bus_rule_name(r))
        and fn[0] in ("talk", "own")
        and shared_narrowed(fn[1])
        and any(name_covers(fn[1], h) for h in HOST_NAMES)
        for r in set(ref_rules) - set(got_rules)
    ):
        return True
    for r in extra:
        fn = bus_rule_name(r)
        if fn and name_covers(fn[1], name):
            return True
        if r.startswith("--call=org.freedesktop.portal") and name.startswith(
            "org.freedesktop.portal."
        ):
            return True
    return False


# -------------------------------------------------------------------- tray


def tray_item(addr, owner_id):
    """What a dbus-python app does to show a tray item under KDE's
    StatusNotifierItem naming (proton-vpn-gtk-app tray_icon.py:243-244):
    returns None if the name is granted, else the D-Bus error name."""
    import dbus
    import dbus.service

    bus = dbus.bus.BusConnection(addr)
    try:
        dbus.service.BusName(f"org.kde.StatusNotifierItem-{owner_id}-2", bus)
        return None
    except dbus.exceptions.DBusException as e:
        return e.get_dbus_name()
    finally:
        bus.close()


def run_tray(args, launcher, ctxmod, db, bus, proxy_bin, log):
    app_id = "com.protonvpn.www"
    entry = ctxmod.entry_for_arch(db[app_id], "x86_64")
    ref = flatpak_args(ref_entry_for_arch(db[app_id], "x86_64"), app_id)["session"]
    fails = []
    want_sni = "org.kde.StatusNotifierItem-proton.vpn.app.gtk-2"
    for label, prof in (("plain", args.profile), ("granted", args.granted_profile)):
        rc, got, _bwrap, err = launcher.dry_run(prof)
        if rc != 0:
            fails.append(f"tray: {label}: flatnix-run exit {rc}: {err}")
            continue
        p, fd, addrs = bus.proxy(proxy_bin, [ref, got["session"]])
        try:
            res = {
                "Flatpak": tray_item(addrs[0], "proton.vpn.app.gtk"),
                "flatnix": tray_item(addrs[1], "proton.vpn.app.gtk"),
            }
            probes = [
                want_sni,
                "org.kde.KWin",
                "org.kde.StatusNotifierItem-other-2",
                "proton.vpn.app.gtk",
                f"{app_id}.StatusNotifierItem-2",
            ]
            rq = {"Flatpak": replies(addrs[0], probes), "flatnix": replies(addrs[1], probes)}
        finally:
            p.terminate()
            p.wait()
            os.close(fd)
        log(f"tray {label}: BusName({want_sni}): {res}")
        for k, a in rq.items():
            got_rq = {n: v for n, v in a.items() if n.startswith("RequestName")}
            log(f"tray {label}: {k}: {json.dumps(got_rq)}")
        if label == "plain":
            # the report: the name is hidden, as in Flatpak
            for k in res:
                if res[k] != SERVICE_UNKNOWN:
                    fails.append(
                        f"tray: {k}: BusName({want_sni}) gave {res[k]!r}, want {SERVICE_UNKNOWN}"
                    )
            if rq["Flatpak"] != rq["flatnix"]:
                fails.append(
                    f"tray: replies differ: Flatpak {rq['Flatpak']} flatnix {rq['flatnix']}"
                )
            for k, a in (("Flatpak", rq["Flatpak"]), ("flatnix", rq["flatnix"])):
                if (
                    a[f"RequestName {app_id}.StatusNotifierItem-2"] != "granted"
                    or a["RequestName proton.vpn.app.gtk"] != "granted"
                ):
                    fails.append(f"tray: {k}: the app's own names are not granted: {a}")
        else:
            if res["flatnix"] is not None:
                fails.append(
                    f"tray: with --own-name, BusName({want_sni}) still gave {res['flatnix']!r}"
                )
            for n in ("org.kde.KWin", "org.kde.StatusNotifierItem-other-2"):
                if rq["flatnix"]["RequestName " + n] != SERVICE_UNKNOWN:
                    r = rq["flatnix"]["RequestName " + n]
                    fails.append(f"tray: with --own-name, RequestName({n}) gave {r!r}")
    # the base layer of the plain profile is the database entry's, unchanged
    ctx = ctxmod.flathub_base_context(entry, [])
    if ctx.session_bus != db[app_id]["sessionBus"]:
        fails.append(f"tray: base layer {ctx.session_bus} != database {db[app_id]['sessionBus']}")
    return fails


# --------------------------------------------------------------- self-test


MUTATIONS = {
    # the implicit own of the app's ID is gone
    "no-implicit-own": lambda app_id, b: {
        **b,
        "session": [r for r in b["session"] if r != f"--own={app_id}.*"],
    },
    # an implicit org.kde.* grant (what a tray "fix" in the proxy would be)
    "implicit-org-kde": lambda _app_id, b: {**b, "session": b["session"] + ["--own=org.kde.*"]},
    # talk grants become own
    "talk-as-own": lambda _app_id, b: {
        **b,
        "session": [r.replace("--talk=", "--own=", 1) for r in b["session"]],
    },
}


def run_live(args, launcher, ctxmod, db, pairs, proton, proxy_bin, work, log):
    """The tray case, then the replies of the real proxy for a sample of
    apps (all with --live-all), then the live self-test."""
    fails = []
    bus = Bus(args.dbus_daemon, work)
    try:
        fails += run_tray(args, launcher, ctxmod, db, bus, proxy_bin, log)
        live = [p for p in pairs if isinstance(p[1]["session"], list) and p[2].get("session")]
        if not args.live_all:
            rnd = random.Random(0)
            # half of the sample: apps with own or wildcard grants
            shaped = [
                p
                for p in live
                if any(r.startswith("--own=") or r.endswith(".*") for r in p[1]["session"][3:])
            ]
            k = args.live_sample
            live = (
                [proton]
                + rnd.sample(shaped, min(k // 2, len(shaped)))
                + rnd.sample(live, min(k - k // 2, len(live)))
            )
        t0 = time.monotonic()
        n = len(fails)
        for (app_id, arch), ref, got, _dropped in live:
            for key, a, b in live_compare(bus, proxy_bin, app_id, ref["session"], got["session"]):
                if not explained(key, ref["session"], got["session"]):
                    fails.append(f"live {app_id} ({arch}): {key}: Flatpak {a!r}, flatnix {b!r}")
        took = time.monotonic() - t0
        log(f"# live: {len(live)} apps in {took:.0f}s, {len(fails) - n} unexplained differences")
        (app_id, _arch), ref, got, _dropped = proton
        for mname, mut in MUTATIONS.items():
            m = mut(app_id, got)["session"]
            d = [
                x[0]
                for x in live_compare(bus, proxy_bin, app_id, ref["session"], m)
                if not explained(x[0], ref["session"], got["session"])
            ]
            log(f"# self-test live {mname}: {len(d)} replies differ, e.g. {d[:3]}")
            if not d:
                fails.append(f"self-test: live mutation {mname} changed no reply")
    finally:
        bus.close()
    return fails


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--host-services")
    ap.add_argument("--mkprofile")
    ap.add_argument("--db")
    ap.add_argument("--launcher")
    ap.add_argument("--profile")
    ap.add_argument("--granted-profile")
    ap.add_argument("--dbus-daemon")
    ap.add_argument("--live-sample", type=int, default=150)
    ap.add_argument("--live-all", action="store_true")
    ap.add_argument("--limit", type=int, default=0, help="first N app/arch pairs only (debugging)")
    ap.add_argument("--no-live", action="store_true")
    args = ap.parse_args()
    if args.host_services:
        host_services(args.host_services)
        return 0

    sys.path.insert(0, args.mkprofile)
    from flatnix_mkprofile import context as ctxmod

    with open(os.path.join(args.db, "flathub-permissions.json"), encoding="utf-8") as f:
        db = json.load(f)
    with open(args.profile, encoding="utf-8") as f:
        template = json.load(f)
    proxy_bin = template["tools"]["xdgDbusProxy"]

    def log(msg):
        print(msg, flush=True)

    work = tempfile.mkdtemp(prefix="flatnix-parity-")
    fails = []
    try:
        launcher = Launcher(args.launcher, template, work)
        t0 = time.monotonic()
        n, kinds, unexpected, pairs = run_argv_tier(args, launcher, ctxmod, db)
        log(f"# argv: {n} app/arch pairs in {time.monotonic() - t0:.0f}s")
        for k, c in sorted(kinds.items()):
            log(f"#   allowed {k}: {c} ({ALLOWED[k]})")
        for job, bus, detail in unexpected:
            fails.append(f"argv {job[0]} ({job[1]}) {bus} bus: {detail}")

        # self-test: each mutation of flatnix's argv must fail the argv
        # comparison (for every app it changes) and change live replies
        clean = [
            p
            for p in pairs
            if not any(k == "UNEXPECTED" for k, _, _ in compare(p[0][0], p[1], p[2], p[3]))
        ]
        proton = [p for p in clean if p[0][0] == "com.protonvpn.www"]
        sample = proton + clean[:: max(1, len(clean) // 40)]
        for mname, mut in MUTATIONS.items():
            changed = caught = 0
            for (app_id, _arch), ref, got, dropped in sample:
                m = mut(app_id, got)
                if m == got:
                    continue
                changed += 1
                if any(k == "UNEXPECTED" for k, _, _ in compare(app_id, ref, m, dropped)):
                    caught += 1
            log(f"# self-test {mname}: caught in {caught}/{changed} apps it changes")
            if changed == 0 or caught < changed:
                fails.append(f"self-test: mutation {mname} caught in {caught}/{changed} apps")

        # self-test: a grant dropped as a host escape although it reaches no
        # documented host-escape service (an escape filter that grew too
        # broad) must fail the argv comparison
        changed = caught = 0
        for (app_id, _arch), ref, got, dropped in sample:
            if not isinstance(ref.get("session"), list) or not isinstance(got.get("session"), list):
                continue
            # a grant Flatpak gives too, so that dropping it is a difference
            grants = [
                r
                for r in got["session"]
                if r in ref["session"]
                and (bus_rule_name(r) or ("",))[0] in ("talk", "own")
                and not r.startswith(f"--own={app_id}.")
                and not r.startswith(f"--own=org.mpris.MediaPlayer2.{app_id}.")
                and not reaches_escape(bus_rule_name(r)[1])
            ]
            if not grants:
                continue
            changed += 1
            m = {**got, "session": [r for r in got["session"] if r != grants[0]]}
            fake = {
                "kind": "bus-name",
                "value": bus_rule_name(grants[0])[1] + "=" + bus_rule_name(grants[0])[0],
                "reason": "host-escape grant not taken from the Flathub database (self-test)",
            }
            if any(k == "UNEXPECTED" for k, _, _ in compare(app_id, ref, m, dropped + [fake])):
                caught += 1
        log(f"# self-test escape-overdrop: caught in {caught}/{changed} apps it changes")
        if changed == 0 or caught < changed:
            fails.append(f"self-test: mutation escape-overdrop caught in {caught}/{changed} apps")

        if not args.no_live and not proton:
            fails.append(
                "live: com.protonvpn.www has unexpected argv differences; live tiers skipped"
            )
        elif not args.no_live:
            fails += run_live(args, launcher, ctxmod, db, pairs, proton[0], proxy_bin, work, log)
    finally:
        shutil.rmtree(work, ignore_errors=True)

    for f in fails[:200]:
        print("FAIL", f)
    if len(fails) > 200:
        print(f"FAIL ... and {len(fails) - 200} more")
    print(f"# {len(fails)} failures")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
