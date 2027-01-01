# SPDX-License-Identifier: GPL-3.0-or-later
#
# `flatnix-mkprofile wrap`: everything the wrapper derivation does
# (architecture.md 5, interfaces.md 3 and 4): classify the package, group
# desktop entries by owning store path, resolve app IDs, merge permissions,
# write profiles/closures, rewrite desktop files, D-Bus services, systemd
# user units and autostart entries, and write bin/* launch scripts.

import functools
import hashlib
import json
import os
import re
import shutil
import stat
import sys
from typing import NamedTuple

from . import appid as appid_mod
from . import component as comp_mod
from . import engine as engine_mod
from . import exports as exports_mod
from . import narrowing as narrowing_mod
from .context import (
    BROAD_FILESYSTEMS,
    ENV_NAME_RE,
    HOST_ROOT_FILESYSTEMS,
    IDENTITY_DEVICE_REPLACEMENT,
    IDENTITY_GATED_DEVICES,
    IDENTITY_GATED_FILESYSTEMS,
    LANDLOCK_MODES,
    MODE_NONE,
    REFUSED_RUNTIME_SUBDIRS,
    X11_MODES,
    Context,
    ContextError,
    apply_x11_policy,
    broad_filesystem_grants,
    bus_policy,
    canonical_host_path,
    entry_for_arch,
    escape_grants_kept,
    flathub_base_context,
    home_filesystem,
    is_valid_app_id,
    parse_finish_args,
    refused_filesystem_reason,
    runtime_dir_grants,
    runtime_override_dir_grants,
    secret_service_grants,
    strict_context,
    unparse_filesystem_flags,
    verify_dbus_name,
    writable_home_grants,
    x11_fallback_applies,
    x11_grants,
)
from .keyfile import ExecParseError, KeyFile, escape, join_exec, parse_exec
from .untrusted import printable, read_file, read_text, realpath, shown, to_json

# The tray name a Chromium 150-152 host asks for first (engine.SNI_WELL_KNOWN;
# the app is PID 2 in its sandbox, and its first tray icon is 1).
CHROMIUM_TRAY_NAME = "org.freedesktop.StatusNotifierItem-2-1"


def tray_name_not_granted(tray_name, ctx):
    """CHROMIUM_TRAY_NAME when a Chromium host that asks for it
    (`tray_name`, engine.Engine.tray_name) runs under the final context
    `ctx`, which lets it talk to the tray watcher but not own that name: its
    tray icon then falls back to XEmbed, which Wayland desktops do not show,
    under Flatpak too (troubleshooting.md, "Electron tray icons"). Else
    None; without the watcher there is no tray icon anyway, as the profile
    says. Not modelled: the launcher lowers a talk or own grant that covers
    a portal name the app's options withhold (launcher/src/run/proxy.rs
    portal_grant_policy) to see, so a wildcard such as
    `--own-name=org.freedesktop.*` without dynamicLauncher counts here as
    owning the tray name although the launch refuses it."""
    if not tray_name:
        return None
    if bus_policy(ctx, "org.kde.StatusNotifierWatcher") not in ("talk", "own"):
        return None
    if bus_policy(ctx, CHROMIUM_TRAY_NAME) == "own":
        return None
    return CHROMIUM_TRAY_NAME


def declared_ids_not_owned(ids, ctx):
    """The IDs of `ids` (appid.other_declared_ids) that the final context
    `ctx` does not let the app own: the report's CHECK, gone once the user
    grants the name."""
    return [c for c in ids if bus_policy(ctx, c) != "own"]


# Profile options.spawn values (docs/spawn.md 5.1). The value comes only
# from apps.<name>.spawn or the global default, never from the app ID: Flatpak
# has no permission for Spawn (every app may call it), so no metadata says
# which app relaunches itself.
SPAWN_ACCESS = ("none", "sandbox", "all")

STORE = "/nix/store"
SELF = "SELF"
SYNTH = "SYNTH"
# Every directory of a package that the user manager searches for units
# (NixOS links share/systemd/user and etc/xdg/systemd/user of every profile).
UNIT_DIRS = ["lib/systemd/user", "share/systemd/user", "etc/xdg/systemd/user"]
# <unit>.wants/ etc. inside a package unit dir enable units without any
# user action (the user manager follows them at login).
UNIT_DEP_DIR_SUFFIXES = (".wants", ".requires", ".upholds")
# Units of the system manager. NixOS takes them from systemd.packages. The
# launcher runs in a user's session, so they cannot go through it
# (plan_system_files, security-tradeoffs.md 5.8).
SYSTEM_UNIT_DIR = "lib/systemd/system"
SYSTEM_MARKERS = [
    "share/wayland-sessions",
    "share/xsessions",
    "share/xdg-desktop-portal/portals",
    "share/dbus-1/system-services",
    "share/polkit-1/actions",
    SYSTEM_UNIT_DIR,
]
# Programs that the system manager runs as root without being asked. They are
# in HOST_LOADED_TREES too, which removes them.
SYSTEM_HOOK_DIRS = (
    "lib/systemd/system-generators",
    "lib/systemd/system-environment-generators",
    "lib/systemd/system-sleep",
    "lib/systemd/system-shutdown",
)
# udev rules, which NixOS takes from services.udev.packages, and the keys that
# start a program. RUN{builtin} and IMPORT{builtin} do not.
UDEV_RULE_DIRS = ("lib/udev/rules.d", "etc/udev/rules.d")
UDEV_RUN_RE = re.compile(
    r"(?:^|[\s,\"])(?:RUN(?:\{(?!builtin\})[^}]*\})?|PROGRAM|IMPORT\{program\})\s*[-+:=!]?="
)
# Browsers read manifests of programs that extensions may start from
# lib/<x>/native-messaging-hosts (and one directory deeper).
NATIVE_HOSTS_DIR = "native-messaging-hosts"
# Commands a sandboxed group's unit may keep unwrapped: host programs that
# cannot run app code (absolute host paths or bare names; never store paths,
# whose names a package chooses).
UNIT_HARMLESS_PROGS = {"kill", "true", "false"}
UNIT_HARMLESS_DIRS = ("/run/current-system/sw/bin/", "/bin/", "/usr/bin/")
# What systemd strips from lines and splits words at (its WHITESPACE).
# str.strip() and str.split() know more characters.
UNIT_WHITESPACE = " \t\n\r"
# Code that unsandboxed host programs load or source from every profile:
# shell start-up and completion scripts, toolkit/media/audio plugin
# directories, desktop-shell extensions, PKCS#11 modules, input-method
# components, systemd generators and hooks, Vulkan layers and drivers (the
# Vulkan loader reads their manifests from XDG_DATA_DIRS and
# XDG_CONFIG_DIRS and loads the library they name into every Vulkan
# program), the same for OpenXR API layers, KWin scripts and effects,
# Plasma packages, Nemo's actions, search helpers and extensions, Cinnamon
# applets, desklets and extensions. Flatpak exports none of these; for a
# sandboxed group they are removed from the wrapper (the app itself runs
# from its original store paths and keeps them). libexec/ is removed whole:
# NixOS puts <profile>/libexec on LIBEXEC_PATH, and a host program that
# looks a helper up there would run the group's program outside the
# sandbox; the wrapper's launch scripts and rewritten entries name the
# original store paths, not the wrapper's libexec/ (security-tradeoffs.md
# 6.8).
HOST_LOADED_TREES = (
    "libexec",
    "share/fish",
    "share/bash-completion",
    "etc/bash_completion.d",
    "share/zsh",
    "share/nushell",
    "etc/profile.d",
    "etc/fish",
    "etc/zsh",
    "etc/xdg/plasma-workspace/env",
    "etc/xdg/plasma-workspace/shutdown",
    "lib/gio/modules",
    "lib/gstreamer-1.0",
    "lib/gtk-2.0",
    "lib/gtk-3.0",
    "lib/gtk-4.0",
    "lib/ladspa",
    "lib/lv2",
    "lib/dssi",
    "lib/vst",
    "lib/vst3",
    "lib/lxvst",
    "lib/clap",
    "lib/mozilla/plugins",
    "lib/mozilla/pkcs11-modules",
    "lib/nautilus",
    "share/nautilus-python",
    "share/gnome-shell/extensions",
    "share/p11-kit/modules",
    "share/ibus/component",
    "lib/systemd/user-generators",
    "lib/systemd/user-environment-generators",
    *SYSTEM_HOOK_DIRS,
    "lib/environment.d",
    "share/environment.d",
    "share/vulkan/implicit_layer.d",
    "share/vulkan/explicit_layer.d",
    "share/vulkan/icd.d",
    "etc/xdg/vulkan",
    "share/kwin",
    "share/kwin-wayland",
    "share/kwin-x11",
    "share/plasma",
    "share/openxr/1/api_layers",
    "etc/xdg/openxr",
    "share/nemo",
    "share/nemo-python",
    "lib/nemo",
    "share/cinnamon",
)
# Prefixes of further host-loaded trees (Qt plugins: lib/qt-5.15.x, lib/qt-6).
HOST_LOADED_PREFIXES = ("lib/qt-",)
# every unit key that runs a command (service, socket, mount and swap units)
EXEC_KEYS = (
    "ExecStart",
    "ExecStartPre",
    "ExecStartPost",
    "ExecReload",
    "ExecStop",
    "ExecStopPre",
    "ExecStopPost",
    "ExecCondition",
)
# Directives a sandboxed group's unit (or a drop-in of one of its units)
# keeps (architecture.md 5.4). Everything else is removed: settings such as
# Environment=LD_PRELOAD=..., EnvironmentFile=, BindPaths=, RootDirectory=,
# OpenFile= or StandardOutput=append:<file> apply to the launcher process
# itself, before any sandboxing, or let the unit write host files.
# [Unit] and [Install] only relate units to each other and are kept whole;
# X-* sections are ignored by systemd.
UNIT_KEEP_SECTIONS = ("Unit", "Install")
UNIT_ALLOWED_KEYS = {
    "Service": {
        "Type", "ExitType", "RemainAfterExit", "GuessMainPID", "PIDFile", "BusName",
        "Restart", "RestartMode", "RestartSec", "RestartSteps", "RestartMaxDelaySec",
        "RestartPreventExitStatus", "RestartForceExitStatus", "SuccessExitStatus",
        "TimeoutSec", "TimeoutStartSec", "TimeoutStopSec", "TimeoutAbortSec",
        "TimeoutStartFailureMode", "TimeoutStopFailureMode", "RuntimeMaxSec",
        "RuntimeRandomizedExtraSec", "WatchdogSec", "NotifyAccess", "Sockets",
        "FileDescriptorStoreMax", "FileDescriptorStorePreserve", "OOMPolicy",
        "ReloadSignal", "KillMode", "KillSignal", "RestartKillSignal", "SendSIGHUP",
        "SendSIGKILL", "FinalKillSignal", "WatchdogSignal", "Slice", "Nice",
        "CPUWeight", "StartupCPUWeight", "CPUQuota", "MemoryLow", "MemoryHigh",
        "MemoryMax", "MemorySwapMax", "TasksMax", "IOWeight", "StartupIOWeight",
        "SyslogIdentifier", "SyslogFacility", "SyslogLevel", "SyslogLevelPrefix",
        "LogLevelMax", "LogRateLimitIntervalSec", "LogRateLimitBurst",
        "WorkingDirectory", "UnsetEnvironment", "StandardOutput", "StandardError",
        "StandardInput",
    },
    "Socket": {
        "ListenStream", "ListenDatagram", "ListenSequentialPacket", "Accept", "Service",
        "SocketMode", "DirectoryMode", "RemoveOnStop", "FileDescriptorName", "Backlog",
        "MaxConnections", "MaxConnectionsPerSource", "PassCredentials", "PassSecurity",
        "TriggerLimitIntervalSec", "TriggerLimitBurst", "PollLimitIntervalSec",
        "PollLimitBurst", "TimeoutSec",
    },
    "Timer": {
        "OnActiveSec", "OnBootSec", "OnStartupSec", "OnUnitActiveSec", "OnUnitInactiveSec",
        "OnCalendar", "AccuracySec", "RandomizedDelaySec", "RandomizedOffsetSec",
        "FixedRandomDelay", "OnClockChange", "OnTimezoneChange", "Unit", "Persistent",
        "WakeSystem", "RemainAfterElapse",
    },
    "Path": {
        "PathExists", "PathExistsGlob", "PathChanged", "PathModified", "DirectoryNotEmpty",
        "Unit", "MakeDirectory", "DirectoryMode", "TriggerLimitIntervalSec",
        "TriggerLimitBurst",
    },
}  # fmt: skip
# [Socket] addresses; only network ports and abstract sockets are kept
# (see rewrite_unit)
UNIT_LISTEN_KEYS = ("ListenStream", "ListenDatagram", "ListenSequentialPacket")
# StandardInput/Output/Error values that open no file
UNIT_STDIO_VALUES = {
    "null", "inherit", "journal", "kmsg", "journal+console", "kmsg+console", "",
}  # fmt: skip
STORE_PATH_RE = re.compile(r"^/nix/store/[0-9a-df-np-sv-z]{32}-[A-Za-z0-9+._?=-]+\Z")
STORE_REF_RE = re.compile(r"/nix/store/[0-9a-df-np-sv-z]{32}-[A-Za-z0-9+._?=-]+")
STORE_NAME_RE = re.compile(r"[A-Za-z0-9+._?=-]+\Z")
FIELD_CODE_RE = re.compile(r"^%[a-zA-Z%]\Z")
# The field codes that expand to what the user opens (Desktop Entry spec).
FILE_FIELD_CODES = ("%f", "%F", "%u", "%U")
# The "already wrapped" marker. In nix-support/ because pkgs.buildEnv skips
# that directory: a fixed path in share/ would make two wrapped apps collide
# in Home Manager's home.path (buildEnv without ignoreCollisions).
MANIFEST_REL = "nix-support/flatnix-manifest.json"
LAUNCHER_RE = re.compile(r"^/nix/store/[0-9a-df-np-sv-z]{32}-flatnix-run[^/]*/bin/flatnix-run\Z")
LAUNCH_SCRIPT_RE = re.compile(r'^#!/nix/store/\S+\nexec (\S+) --profile (\S+) -- .+ "\$@"\n\Z')
# Other files through which host programs start an app's executables
# (architecture.md 5.4.1): file-manager service menus and actions,
# contractor, kglobalaccel components (kglobalacceld runs their Exec on a
# global shortcut). Key-file based: a sandboxed package's file keeps the
# keys of its format (exports.LAUNCH_FORMATS) and only the actions that
# start the app, rewritten through the launcher (file forwarding); it is
# removed when no action is left (rewrite_launchfile).
EXTRA_KEYFILE_DIRS = (
    ("share/kio/servicemenus", ".desktop"),
    ("share/kservices5/ServiceMenus", ".desktop"),
    ("share/kservices6/ServiceMenus", ".desktop"),
    ("share/file-manager/actions", ".desktop"),
    ("share/contractor", ".contract"),
    ("share/kglobalaccel", ".desktop"),
)
# share/kservices5: KIO 6 reads a *.desktop file at its top level as a
# service menu when ServiceTypes names KonqPopupMenu/Plugin, KF5 finds
# service files in every directory below it (ksycoca). Whether a file is a
# service menu depends on how KConfig decodes it (\xNN escapes in keys and
# values, its whitespace rules, the whole file at any size), so every
# *.desktop file there, at any depth, is a launch file of format "kio": one
# with no action that starts the app is removed (fail closed). So is every
# *.protocol file, which has none: KF5 programs load the KIO worker library
# its `exec` names. Flatpak does not export share/kservices5 at all.
KIO_KF5_MENU_DIR = "share/kservices5"
KIO_KF5_SUFFIXES = (".desktop", ".protocol")
# the exports.LAUNCH_FORMATS entry of each EXTRA_KEYFILE_DIRS directory
# (and of KIO_KF5_MENU_DIR)
EXTRA_KEYFILE_FORMATS = {
    "share/kio/servicemenus": "kio",
    "share/kservices5/ServiceMenus": "kio",
    "share/kservices6/ServiceMenus": "kio",
    KIO_KF5_MENU_DIR: "kio",
    "share/file-manager/actions": "fma",
    "share/contractor": "contractor",
    "share/kglobalaccel": "desktop",
}
# The export allowlist (security-tradeoffs.md 6.8), after Flatpak's
# exports (flatpak_export_dir: desktop entries, icons, D-Bus services, MIME
# packages, AppStream metadata, search providers, KRunner plugins) and the
# launch formats flatnix rewrites besides them. Unsandboxed host programs
# read etc/ and share/ of every profile (XDG_CONFIG_DIRS, XDG_DATA_DIRS):
# toolkit settings that name modules to load, default handlers, portal
# preferences, GSettings defaults, thumbnailers, editor runtime paths. So a
# sandboxed group's wrapper keeps only these trees there; everything else
# in etc/ and share/ is removed (plan_export_allowlist). The app runs from
# its original store paths and keeps all of it. How a tree is kept:
#   rewritten  only the files that flatnix wrote there (rewritten and
#              checked: plan_rewrites, plan_exports, plan_launchfiles);
#              any other file of the group below it is removed
#   units      systemd user units: rewritten or checked by rewrite_unit,
#              plan_unit_dep_links, plan_unit_dropin_aliases and
#              check_units
#   data       kept as they are: images, AppStream metadata, man pages
#   images     only icon image files (ICON_IMAGE_SUFFIXES); the rest, such
#              as index.theme (which can change the host's default and
#              cursor theme), cursors and caches, is removed
# Other top-level directories (bin/, lib/, ...) are not affected here:
# bin/ holds the launch scripts, lib/ is handled by HOST_LOADED_TREES and
# the sweep.
EXPORT_ALLOWLIST = (
    ("share/applications", "rewritten"),
    ("etc/xdg/autostart", "rewritten"),
    ("share/dbus-1/services", "rewritten"),
    ("share/mime/packages", "rewritten"),
    ("share/gnome-shell/search-providers", "rewritten"),
    ("share/krunner/dbusplugins", "rewritten"),
    ("share/kio/servicemenus", "rewritten"),
    ("share/kservices5", "rewritten"),
    ("share/kservices6/ServiceMenus", "rewritten"),
    ("share/file-manager/actions", "rewritten"),
    ("share/contractor", "rewritten"),
    ("share/kglobalaccel", "rewritten"),
    ("share/systemd/user", "units"),
    ("etc/xdg/systemd/user", "units"),
    ("share/icons", "images"),
    ("share/pixmaps", "data"),
    ("share/metainfo", "data"),
    ("share/appdata", "data"),
    ("share/man", "data"),
)
EXPORT_TOPS = ("etc", "share")
# The icon image formats of the Icon Theme Specification (and svgz, which
# GTK and Qt read): all that a sandboxed group exports in share/icons. Like
# Flatpak, which exports an app's icons and nothing else of its icon
# directory, no index.theme, cursor theme or icon cache leaves the sandbox.
ICON_IMAGE_SUFFIXES = (".png", ".svg", ".svgz", ".xpm")
EXPORT_DROP_REASON = (
    "not exported: host programs read etc/ and share/ outside the sandbox"
    " (export allowlist, security-tradeoffs.md 6.8)"
)


def export_rule(rel):
    """How the wrapper treats `rel` below etc/ or share/: the EXPORT_ALLOWLIST
    tree that holds it (and how it is kept), "descend" for a directory above
    an allowlisted tree, or None (not exported)."""
    for tree, how in EXPORT_ALLOWLIST:
        if rel == tree or rel.startswith(tree + "/"):
            return tree, how
    if any(tree.startswith(rel + "/") for tree, _how in EXPORT_ALLOWLIST):
        return "descend"
    return None


# Trees of a sandboxed group's wrapper in which no link may point outside
# the store (plan_outside_links): host programs read launch points, exports
# and units there, and what is outside the store is decided after the
# build, e.g. by the app, which can write $XDG_RUNTIME_DIR/app/<appId>.
OUTSIDE_LINK_TREES = ("bin", "sbin", "etc", "lib", "share")
# _walk_tree: entries it visits at most before the build fails (fail closed:
# links to sibling directories can make the paths below a tree exponential)
WALK_MAX = 2_000_000
# share/thumbnailers is not on the export allowlist (Flatpak does not
# export thumbnailers either: host thumbnailers run their Exec as it is, or
# inside their own bwrap, where the launcher cannot nest).
# Generic fail-closed sweep: small text files under these trees that name a
# sandboxed group's store path in an Exec=/TryExec= line or a JSON "path"
# (browser native-messaging hosts) are rewritten or removed, and a file of
# a sandboxed group in etc/ or share/ (but its unit directories) with any
# Exec=/TryExec= line that nothing rewrote is removed.
SWEEP_TREES = ("share", "etc", "lib")
SWEEP_SKIP = {
    "share/icons",
    "share/locale",
    "share/man",
    "share/doc",
    "share/help",
    "share/info",
    "share/gtk-doc",
    "share/devhelp",
    "share/fonts",
    "share/themes",
    "share/mime",
    "share/sounds",
    "share/pixmaps",
    "share/backgrounds",
    "share/wallpapers",
    "share/licenses",
    "share/locales",
    "share/flatnix",
    "share/zsh",
    "share/bash-completion",
    "share/fish",
}
SWEEP_MAX = 256 * 1024
SWEEP_EXEC_RE = re.compile(r"(?m)^[ \t]*(?:Try)?Exec[A-Za-z]*[ \t]*=.*$")
SWEEP_JSON_PATH_RE = re.compile(r'"path"\s*:\s*"(/nix/store/[^"]+)"')
# Electron apps (architecture.md 8, item 3): the sandbox has no user namespaces
# (--disable-userns + seccomp) and no setuid helper (NoNewPrivs), so
# Chromium's own sandbox cannot start ("No usable sandbox!") and the app
# dies unless zypak stands in for the helper (docs/spawn.md 6) or the
# inner sandbox is switched off; the outer bwrap sandbox is unchanged.
# Detected from the Flathub base app, or from the engine signatures in the
# programs the group runs (engine.py, docs/spawn.md 6.5): a Chromium
# setuid-sandbox host that reads ELECTRON_DISABLE_SANDBOX.
ELECTRON_BASE_PREFIX = "app/org.electronjs.Electron2.BaseApp/"
ELECTRON_NO_SANDBOX_ARGS = ["--env=ELECTRON_DISABLE_SANDBOX=1"]
# Other Chromium hosts (browsers: Chromium, Brave, Chrome, Edge, Vivaldi,
# ...) have no environment switch for that: they need --no-sandbox on the
# command line, which goes to the profile's command.extraArgs (the launcher
# inserts it after the group's own programs only). Detected from the
# Flathub base app or a Chromium setuid-sandbox host without Electron's
# switch.
CHROMIUM_BASE_PREFIX = "app/org.chromium.Chromium.BaseApp/"
CHROMIUM_NO_SANDBOX_ARGS = ["--no-sandbox"]
# What happens to Chromium's own sandbox (docs/spawn.md 6.4):
#   zypak            flatnix sandbox + Chromium's sandbox through zypak and the
#                    Spawn portal (sub-sandboxes per child process)
#   disabled         flatnix sandbox, Chromium's sandbox off (the args above)
#   unsandboxed-app  not wrapped: the group is passed through (reason
#                    chromium-own-sandbox) and keeps Chromium's sandbox on the host
CHROMIUM_SANDBOX_MODES = ("zypak", "disabled", "unsandboxed-app")
# Defaults when the spec does not say (lib users without the module); the
# module sets spec.chromiumSandbox itself.
CHROMIUM_SANDBOX_DEFAULTS = {"browsers": "unsandboxed-app", "electron": "disabled"}
# The file name of the setuid helper found (engine.py) becomes
# ZYPAK_SANDBOX_FILENAME unless it is zypak's own default (its
# kDefaultSandboxFilename, docs/spawn.md 6.2). Gecko apps (engine.py) keep
# their own seccomp-bpf sandbox and file broker inside flatnix (report NOTE
# only, docs/spawn.md 6.4).
ZYPAK_DEFAULT_HELPER = "chrome-sandbox"
# Other file names are left to the exec hook (CHROME_DEVEL_SANDBOX).
HELPER_NAME_RE = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9._+-]*\Z")
# Filesystem grants that expose the user's X authority file (~/.Xauthority
# or wherever $XAUTHORITY points below the home directory).
X11_COOKIE_FILESYSTEMS = ("home", "host")
# Library defaults of the global options (lib/wrapPackage.nix sets them too).
DEFAULT_X11 = "wayland-preferred"
# fhs.x11 (docs/security-tradeoffs.md 2.4): `declared` lets an FHS-mode app
# keep the X11 it declares under wayland-preferred; absent from the spec
# means `policy`
FHS_X11_MODES = ("policy", "declared")
FHS_X11_DEFAULT = "policy"
DEFAULT_LANDLOCK = "auto"
# apps.<name>.limits (docs/configuration.md, "Resource limits"): the bounds
# the launcher checks again (launcher/src/profile.rs, Limits::validate)
LIMIT_FIELDS = ("memoryMax", "cpuQuota", "ioWeight", "tasksMax")
_SIZE_UNITS = {"K": 1 << 10, "M": 1 << 20, "G": 1 << 30, "T": 1 << 40}


def parse_limit(field, v, where):
    """One `limits` field as the profile carries it (an int), or BuildError."""
    if field not in LIMIT_FIELDS:
        raise BuildError(f"{where}: unknown limit (one of {', '.join(LIMIT_FIELDS)})")
    if field == "memoryMax" and isinstance(v, str):
        m = re.fullmatch(r"([1-9][0-9]*)([KMGT])", v)
        if not m:
            raise BuildError(f"{where}: {v!r} is not a size such as 512M or 4G")
        v = int(m.group(1)) * _SIZE_UNITS[m.group(2)]
    if isinstance(v, bool) or not isinstance(v, int) or v < 1:
        raise BuildError(f"{where}: {v!r} is not a positive integer")
    if field == "memoryMax" and v < 1 << 20:
        raise BuildError(f"{where}: {v} bytes is below 1 MiB")
    if field == "cpuQuota" and v > 100 * 1024:
        raise BuildError(f"{where}: {v} is above {100 * 1024} (percent of one CPU)")
    if field == "ioWeight" and v > 10000:
        raise BuildError(f"{where}: {v} is not between 1 and 10000")
    return v


# apps.<name>.network (docs/configuration.md, "Network control"): the first
# is the default (the host's network namespace, no `options.network`)
NETWORK_MODES = ("host", "no-loopback", "no-lan")
# apps.<name>.audio (docs/configuration.md, "Audio: playback only"): the
# first is the default (the profile's sound access, no `options.audio`)
AUDIO_MODES = ("full", "playback-only")
# The layer that withholds, from an app with audio = "playback-only", every
# grant of the session's sound server sockets in the runtime directory that
# a lower layer (the Flathub entry, flatnix's overrides) makes: PipeWire's
# own sockets (pipewire-0, pipewire-0-manager, ...), the PulseAudio
# directory and the playback-only server's directory, as xdg-run/... or
# /run/user/<uid>/....
AUDIO_PLAYBACK_SOCKET_RE = re.compile(
    r"(?:xdg-run|(?:/var)?/run/user/[0-9]+)/(?:pipewire-[^/]*|pulse(?:/.*)?|flatnix-pulse-playback(?:/.*)?)"
)
AUDIO_PLAYBACK_LAYER = "nix-audio:playback-only"
AUDIO_PLAYBACK_REASON = (
    'withheld: audio = "playback-only" (the session\'s sound server records and'
    " controls every stream)"
)
# hardening.ioUring (docs/security-tradeoffs.md 1.5): the first is the default
IO_URING_MODES = ("allow", "deny")

# The options of an `apps.<name>` entry, one row each. Plan.option reads the
# value for a group and Plan.set_profile_options writes it to the profile, so
# a new choice or switch needs only a row here and the code that acts on it.
# An option with rules that do not fit has a method of Plan instead.
# lib/app-options.nix has the same names for the Nix side. CONTRIBUTING.md,
# "Adding a per-app option", lists the other places.
#
# How the entry for the app ID, the one for the package name and the value
# for all apps become one. LAST: the package name's if it is set, else the
# app ID's, else the one for all apps. ANY: on if one of the three is on, so
# `false` in one entry does not undo `true` in another.
LAST = "last"
ANY = "any"
SWITCH = (True, False)


class AppOption(NamedTuple):
    # The values. Of a choice (the default is a text) only the merged value
    # is checked, of a switch every entry's. (): not checked, only `true` is on
    allowed: tuple | None = None
    default: str | bool | None = None
    merge: str | None = None
    # Where the spec has the value for all apps: "options" (in
    # profileDefaults), "spec" (at the top) or None (it is not read). With an
    # option for all apps in the modules this must be set, or its value is lost
    for_all: str | None = None
    # The key in the profile's `options`, which is absent for the default.
    # None: not in the profile, or Plan.build writes it with more than that
    profile: str | None = None
    # The method of Plan that reads an option with rules of its own
    method: str | None = None


# The profile has its keys in this order: add a new option after the last one
# with a profile key.
APP_OPTIONS = {
    # docs/wayland-only.md 2. The profile has what apply_display_policy makes of it
    "x11": AppOption(X11_MODES, DEFAULT_X11, LAST, for_all="options"),
    # always in the profile
    "landlock": AppOption(LANDLOCK_MODES, DEFAULT_LANDLOCK, LAST, for_all="options"),
    # docs/security-tradeoffs.md 4.14 (apply_narrowing)
    "strictness": AppOption(
        narrowing_mod.STRICTNESS_MODES, narrowing_mod.DEFAULT_STRICTNESS, LAST, for_all="spec"
    ),
    # docs/configuration.md, "Network control". It brings pasta into the
    # profile's tools. The modules have no value for all apps for network,
    # dynamicLauncher and audio, only the library's `options` can have one
    "network": AppOption(NETWORK_MODES, "host", LAST, for_all="options"),
    # architecture.md 6.7. For all apps null is a value too
    "dynamicLauncher": AppOption(
        (*SWITCH, None), False, ANY, for_all="options", profile="dynamicLauncher"
    ),
    # docs/apps.md, "Firefox-based browsers": no --disable-userns, and the
    # flatnix-only `nsnomount` seccomp variant
    "allowUserNamespaces": AppOption(
        allowed=(), default=False, merge=ANY, profile="userNamespaces"
    ),
    # docs/security-tradeoffs.md 1.5: the stacked no-io-uring.bpf
    "ioUring": AppOption(IO_URING_MODES, "allow", LAST, for_all="options", profile="ioUring"),
    # docs/configuration.md, "Ephemeral runs"
    "ephemeral": AppOption(SWITCH, False, ANY, profile="ephemeral"),
    # docs/configuration.md, "Audio: playback only": the playback-only
    # server's socket and never /dev/snd
    "audio": AppOption(AUDIO_MODES, "full", LAST, for_all="options", profile="audio"),
    # docs/configuration.md, "Notifications for refused D-Bus names"
    "notifyBlocked": AppOption(SWITCH, False, LAST, for_all="options", profile="notifyBlocked"),
    # not checked, and any value but an empty one is on
    "hostTheming": AppOption(method="host_theming"),
    # null for all apps means no option in the profile, and zypak raises it
    "spawn": AppOption(method="spawn_access"),
    # the value for all apps depends on the kind of app
    "chromiumSandbox": AppOption(method="inner_sandbox_policy"),
    # merged field by field
    "limits": AppOption(method="limits"),
    # lists, layers and what decides whether and as what the app is wrapped
    "acknowledgedBroadGrants": AppOption(method="check_broad_grants"),
    "permissions": AppOption(method="build_permissions"),
    "replacePermissions": AppOption(method="build_permissions"),
    "extraBinds": AppOption(method="build_permissions"),
    "environment": AppOption(method="build_permissions"),
    "envPassthrough": AppOption(method="build_permissions"),
    "enable": AppOption(method="check_group_policy"),
    "appId": AppOption(method="resolve_group"),
}
# Launcher-only packages (architecture.md 5.1.2): nothing but desktop
# entries and their icons (makeDesktopItem, Home Manager's
# xdg.desktopEntries). Each entry is classified by the program it starts.
LAUNCHER_TREES = ("share/applications/", "share/icons/", "share/pixmaps/", "nix-support/")
LAUNCHER_MAX_FILES = 2000
# A store path built from the configuration as glue (writeShellScript,
# writeShellScriptBin, a small compiled helper): one file, or nothing but
# programs. Anything with share/ (desktop entries, metainfo, data) is a
# package in its own right.
GLUE_TREES = ("bin/", "sbin/", "libexec/", "nix-support/")
GLUE_MAX_FILES = 64
# The two methods of an app ID that no Flathub entry backs.
UNKNOWN_METHODS = ("synthesized", "own-id")

# FHS mode (architecture.md 5.10). nixpkgs' container-init writes this
# /etc/ld.so.conf (build-fhsenv-bubblewrap/container-init.cc); {triplet} is
# the host's multiarch triplet (fhsEnv.triplet from the platform, e.g.
# x86_64-linux-gnu, aarch64-linux-gnu: container-init always writes the
# x86_64 one). The i386 entries are the 32-bit half of multi-arch roots.
FHS_LD_SO_CONF = [
    "/lib",
    "/lib/{triplet}",
    "/lib64",
    "/usr/lib",
    "/usr/lib/{triplet}",
    "/usr/lib64",
    "/lib/i386-linux-gnu",
    "/lib32",
    "/usr/lib/i386-linux-gnu",
    "/usr/lib32",
    "/run/opengl-driver/lib",
    "/run/opengl-driver-32/lib",
]
# files read for their PT_INTERP (fhs_glibc_etc) per FHS root
FHS_INTERP_SCAN_MAX = 20000
# most fhs.glibcEtc entries the launcher accepts (launcher/src/profile.rs)
FHS_GLIBC_ETC_MAX = 8
# most fhs.launcherInits entries the launcher accepts (launcher/src/profile.rs)
FHS_LAUNCHER_INITS_MAX = 64
FHS_MULTIARCH_ARGS = ["--allow=multiarch"]
FHS_MULTIARCH_LAYER = "nix-fhs:multiarch"
# apps.<name>.allowUserNamespaces (docs/apps.md, "Firefox-based browsers"): a
# chrooted process can hide or forge its /.flatpak-info, by which PipeWire
# identifies a client that connects to its socket directly. The layer
# withholds every PipeWire socket in the runtime directory that a lower
# layer grants (pipewire-0, pipewire-0-manager, ..., as xdg-run/... or
# /run/user/<uid>/...); apps.<name>.permissions merge after it and can
# grant them again. The PulseAudio socket is not one of them.
USERNS_PIPEWIRE_SOCKET_RE = re.compile(r"(?:xdg-run|(?:/var)?/run/user/[0-9]+)/pipewire-[^/]*")
USERNS_PIPEWIRE_LAYER = "nix-userns:pipewire"
# docs/security-tradeoffs.md 4.11: a Flathub match that the user did not
# pin (apps.<name>.appId) and that fewer than appid.CONFIRMING_SIGNALS
# signals name keeps its Flathub grants but the identity-gated ones
# (context.IDENTITY_GATED_FILESYSTEMS, IDENTITY_GATED_DEVICES). The layer
# comes right after the generated layers that widen; apps.<name>.permissions
# merge after it and can grant them again.
UNCONFIRMED_ID_LAYER = "nix-unconfirmed-id"
UNCONFIRMED_ID_REASON = (
    "withheld: the app ID is not confirmed (docs/security-tradeoffs.md 4.11). Set"
    " apps.<name>.appId to confirm it"
)
USERNS_PIPEWIRE_REASON = (
    "withheld: allowUserNamespaces (the app could hide or forge its identity towards"
    " PipeWire). Grant it again in apps.<name>.permissions"
)


def unconfirmed_id_layer(ctx):
    """(layer, withheld) for a Flathub match whose app ID is not confirmed
    (docs/security-tradeoffs.md 4.11): the layer revokes each identity-gated
    grant of `ctx` (IDENTITY_GATED_FILESYSTEMS in any mode, and
    IDENTITY_GATED_DEVICES, conditional ones too) and gives the GPU
    (IDENTITY_DEVICE_REPLACEMENT) in place of --device=all, under the same
    conditions, when `ctx` does not grant it already. Only removes access:
    `all` includes the GPU. withheld: the revoked grants as finish-args;
    (None, []) when there is none."""
    withheld, args = [], []
    for key in IDENTITY_GATED_FILESYSTEMS:
        mode = ctx.filesystems.get(key, MODE_NONE)
        if mode != MODE_NONE:
            withheld.append("--filesystem=" + unparse_filesystem_flags(key, mode))
            args.append("--nofilesystem=" + key)
    for dev in IDENTITY_GATED_DEVICES:
        p = ctx.devices.table.get(dev)
        if p is None or not (p.allowed or p.conditionals):
            continue
        withheld.append("--device=" + dev)
        args.append("--nodevice=" + dev)
        rep = IDENTITY_DEVICE_REPLACEMENT
        if ctx.devices.allows_unconditionally(rep):
            continue
        if p.allowed:
            args.append("--device=" + rep)
        else:
            args += [f"--device-if={rep}:{c}" for c in p.conditionals]
    if not args:
        return None, []
    return parse_finish_args(args), withheld


def still_granted(ctx, grant):
    """Whether `ctx` grants the finish-arg `grant` of unconfirmed_id_layer
    (--filesystem=<key>[:mode] in any mode, --device=<name>, also
    conditionally)."""
    opt, _, val = grant.partition("=")
    if opt == "--device":
        p = ctx.devices.table.get(val)
        return bool(p and (p.allowed or p.conditionals))
    key = val.rsplit(":", 1)[0] if val.endswith((":ro", ":rw", ":create")) else val
    return ctx.filesystems.get(key, MODE_NONE) != MODE_NONE


def multiarch_layer(ctx):
    """How one permission layer (a parsed context, before it is merged)
    sets the `multiarch` feature, as a copy, or None if the layer does not
    mention it: what multiarch_granted_by needs to know of the layer."""
    p = ctx.features.table.get("multiarch")
    return p.dup() if p is not None else None


def multiarch_granted_by(layers, ctx):
    """The layers that turned the multiarch seccomp filter on, when it is
    still on in the merged context `ctx` (as in the profile: `multiarch` or
    `if:multiarch:...`); [] when it is off. `layers` is the merge order of
    (name, multiarch_layer(...)) pairs. A layer that withdraws the feature
    (`--disallow=multiarch`, `!multiarch`) drops the grants before it, as
    Flatpak's merge does; every later layer that grants it, outright or
    conditionally, is named. The report names these layers in its CHECK
    (seccomp/README.md: with the filter on, socket families are no longer
    filtered)."""
    if not any(
        f == "multiarch" or f.startswith("if:multiarch:") for f in ctx.features.profile_list()
    ):
        return []
    out = []
    for name, p in layers:
        if p is None:
            continue
        if p.reset and not p.allowed:
            out = []
        if (p.allowed or p.conditionals) and name not in out:
            out.append(name)
    return out


class BuildError(Exception):
    pass


class BroadGrantsError(BuildError):
    """broadGrantsCheck = "error" stopped the build (Plan.check_broad_grants).
    The report catches it to keep the package's classification next to the
    error."""


# broadGrantsCheck (docs/security-tradeoffs.md 4.2) and the values of
# apps.<name>.acknowledgedBroadGrants: a broad filesystem, or its
# read-only grant
BROAD_GRANTS_CHECKS = ("off", "error")
BROAD_GRANT_ACKS = frozenset(BROAD_FILESYSTEMS) | {f + ":ro" for f in BROAD_FILESYSTEMS}


# a Nix attribute name that needs no quotes: an identifier that is not a
# keyword
NIX_IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_'-]*")
NIX_KEYWORDS = frozenset(
    ("assert", "else", "if", "in", "inherit", "let", "or", "rec", "then", "with")
)


def nix_attr_name(key):
    """`key` as an attribute name in a Nix attribute path: bare when it is
    an identifier, else a string (`\\`, `"` and `${` escaped)."""
    if NIX_IDENT_RE.fullmatch(key) and key not in NIX_KEYWORDS:
        return key
    quoted = key.replace("\\", "\\\\").replace('"', '\\"').replace("${", "\\${")
    return f'"{quoted}"'


def broad_grant_key(grant):
    """ "home:ro" -> "home" (a grant of broad_filesystem_grants)."""
    return re.sub(r":(ro|create)$", "", grant)


def broad_grant_ack(grant):
    """The acknowledgement that covers exactly `grant`'s access: the
    read-only one for a read-only grant, else the filesystem."""
    return grant if grant.endswith(":ro") else broad_grant_key(grant)


# lib.sourceTypes that are not built from source (meta.sourceProvenance;
# docs/security-tradeoffs.md 4.13)
BINARY_SOURCE_TYPES = ("binaryNativeCode", "binaryBytecode", "binaryFirmware")
# every lib.sourceTypes short name; any other value is the package's own
# text and is never shown
SOURCE_TYPES = ("fromSource",) + BINARY_SOURCE_TYPES


def source_types(values):
    """meta.sourceProvenance values as the builder records them: each value
    that is a lib.sourceTypes short name as it is, anything else (package
    text, control characters, a non-string) as an empty string, which
    counts as unknown. None stays None."""
    if not isinstance(values, list):
        return None
    return [v if isinstance(v, str) and v in SOURCE_TYPES else "" for v in values]


def source_provenance(values):
    """How the report shows meta.sourceProvenance (the short names of
    lib.sourceTypes, spec package.sourceProvenance): "binary" when any
    value is a binary type (some of the code was not built from source),
    "source" when every value is fromSource, else "unknown" (not set,
    empty, or a value that is not a source type). Metadata of the package's
    maintainers, not verified: "source" is a claim, and "unknown" is not
    "source" (docs/security-tradeoffs.md 4.13)."""
    vals = [v for v in values or [] if isinstance(v, str)]
    if any(v in BINARY_SOURCE_TYPES for v in vals):
        return "binary"
    if vals and len(vals) == len(values) and all(v == "fromSource" for v in vals):
        return "source"
    return "unknown"


def log(msg):
    sys.stderr.write(printable(f"flatnix-mkprofile: {msg}") + "\n")


def store_root(path):
    if not path.startswith(STORE + "/"):
        return None
    name = path[len(STORE) + 1 :].split("/", 1)[0]
    return STORE + "/" + name if STORE_NAME_RE.match(name) else None


def fhs_ld_so_conf(fhs_env):
    """FHS_LD_SO_CONF for the spec's host triplet."""
    return [d.format(triplet=fhs_env["triplet"]) for d in FHS_LD_SO_CONF]


def store_name(root):
    base = os.path.basename(root)
    return base.split("-", 1)[1] if "-" in base else base


def component_mode(spec):
    """The spec's `desktopComponents` (architecture.md 5.1.1): "sandboxed"
    (the default) sandboxes and reports desktop components, "unsandboxed"
    leaves them unwrapped. "report-only" is the deprecated name of
    "sandboxed" (before 0.3); the modules pass the new name, so only
    library callers still give it, and they get a warning."""
    mode = spec.get("desktopComponents") or "sandboxed"
    if mode == "report-only":
        log(
            'warning: desktopComponents = "report-only" is deprecated: it is now'
            ' called "sandboxed", the default. The old name works until a later release'
        )
        mode = "sandboxed"
    if mode not in ("unsandboxed", "sandboxed"):
        raise BuildError(f"desktopComponents: unknown mode {mode!r}")
    return mode


def parse_drv_name(name):
    """builtins.parseDrvName."""
    for i, c in enumerate(name):
        if c == "-" and i + 1 < len(name) and not name[i + 1].isalpha():
            return name[:i], name[i + 1 :]
    return name, ""


def _polkit_has_exec(path):
    """polkit actions only mark a system component when they describe a
    pkexec helper (org.freedesktop.policykit.exec.path); plain
    authentication actions (e.g. Signal's) work from a sandbox."""
    try:
        return b"org.freedesktop.policykit.exec.path" in read_file(path)
    except OSError:
        return False


def env_prog_index(argv):
    """Index of the program in an `env [OPTION]... [NAME=VALUE]... PROG ...`
    argv (0 if argv[0] is not env), or None if there is none or it cannot be
    determined statically (env -S)."""
    if not argv:
        return None
    if os.path.basename(argv[0]) != "env":
        return 0
    i = 1
    while i < len(argv):
        a = argv[i]
        if a == "--":
            i += 1
            break
        if a in ("-u", "--unset", "-C", "--chdir"):
            i += 2
            continue
        if (
            a in ("-S", "--split-string")
            or a.startswith("--split-string=")
            or (a.startswith("-S") and not a.startswith("--"))
        ):
            return None
        if a.startswith("-"):
            i += 1
            continue
        if "=" in a:
            i += 1
            continue
        break
    while i < len(argv) and "=" in argv[i] and not argv[i].startswith("/"):
        i += 1
    return i if i < len(argv) else None


def env_assignments(argv):
    """What an `env [OPTION]... [NAME=VALUE]... PROG` argv does for PROG:
    (it starts from an empty environment (`-i`), {name: value, or None for
    `-u NAME`}); (False, {}) when argv[0] is not env or the program cannot
    be determined (env_prog_index)."""
    end = env_prog_index(argv)
    if not end:
        return False, {}
    out = {}
    clear = False
    i = 1
    while i < end:
        a = argv[i]
        if a in ("-i", "--ignore-environment", "-"):
            clear = True
        if a in ("-u", "--unset") and i + 1 < end:
            out[argv[i + 1]] = None
            i += 2
            continue
        if a.startswith("--unset="):
            out[a[len("--unset=") :]] = None
        elif a in ("-C", "--chdir"):
            i += 2
            continue
        elif not a.startswith("-") and "=" in a:
            k, _sep, v = a.partition("=")
            out[k] = v
        i += 1
    return clear, out


def field_codes(arg):
    """The field code letters in one Exec argument ("%" for "%%"). Desktops
    expand a code anywhere in an argument, not only as a whole one."""
    out = []
    i = 0
    while i < len(arg) - 1:
        if arg[i] == "%":
            out.append(arg[i + 1])
            i += 2
        else:
            i += 1
    return out


def _unit_cmd_harmless(prog, bin_names, roots):
    """A unit command that may stay outside the launcher (rewrite_unit)."""
    if not prog or "$" in prog or prog in bin_names or mentions(prog, roots):
        return False
    base = os.path.basename(prog)
    if base not in UNIT_HARMLESS_PROGS:
        return False
    return "/" not in prog or any(
        prog == d + base and prog.startswith(d) for d in UNIT_HARMLESS_DIRS
    )


def store_refs(text):
    return set(STORE_REF_RE.findall(text))


def mentions(text, roots):
    for p in STORE_REF_RE.findall(text):
        if p in roots:
            return True
    return False


def _walk_tree(top, stop=frozenset()):
    """Every path below directory `top`, at any depth, through links to
    directories too, but not into a directory whose path is in `stop` (the
    caller may add the path it was just given). A directory that is
    really one of the directories above it (a link back up) is not entered
    again: what is below it is visited from there. BuildError past
    WALK_MAX entries."""
    if not os.path.isdir(top):
        return
    stack = [(top, (realpath(top),))]
    n = 0
    while stack:
        d, above = stack.pop()
        try:
            names = sorted(os.listdir(d), reverse=True)
        except OSError:
            continue
        for fn in names:
            p = os.path.join(d, fn)
            n += 1
            if n > WALK_MAX:
                raise BuildError(f"more than {WALK_MAX} entries below {top}")
            yield p
            if p not in stop and os.path.isdir(p):
                rp = realpath(os.path.join(above[-1], fn))  # `p` may be a long way
                if rp not in above:
                    stack.append((p, above + (rp,)))


class _LinkLoop(Exception):
    pass


def _off_store(path):
    """True if `path` is neither in a store path nor the store directory or
    one of its parents (which the app cannot change)."""
    return store_root(path) is None and not (
        path == STORE or STORE.startswith(path.rstrip("/") + "/")
    )


def _follow(cur, rel, hops):
    """Resolve `rel` from the real directory `cur` the way the kernel does:
    one component at a time, a link followed before the ".." after it is
    applied (text normalisation would turn s/.. into the directory holding
    s, wherever s points). Returns (real path, True if some component on
    the way, a link's target included, is off the store). Components that
    do not exist are kept as they are."""
    off = False
    if rel.startswith("/"):
        cur = "/"
    for comp in rel.split("/"):
        if comp in ("", "."):
            continue
        if comp == "..":
            cur = os.path.dirname(cur)
            continue
        nxt = os.path.join(cur, comp)
        off = off or _off_store(nxt)
        if os.path.islink(nxt):
            hops[0] += 1
            if hops[0] > 40:
                raise _LinkLoop(nxt)
            nxt, o = _follow(cur, os.readlink(nxt), hops)
            off = off or o
        cur = nxt
    return cur, off


# out_place gives up on a path after this many parts (a link loop)
OUT_PLACE_STEPS = 4096


def _link_end(p, dirs):
    """(real path, True if it leaves the store) of link `p`, or None if `p`
    is no link. A link leaves the store on any hop: every path its target
    passes through counts, the links followed on the way and their targets
    included, so a link through /run/... counts even where that leads back
    into the store at build time. A loop counts as leaving. `dirs`: the
    directories resolved so far. A package can have many links into one."""
    if not os.path.islink(p):
        return None
    d = os.path.dirname(p)
    to, last = os.path.split(os.readlink(p))
    try:
        if (d, to) not in dirs:
            # from the directory holding p as it really is (links there are
            # checked where they are)
            dirs[d, to] = _follow(realpath(d), to, [1])
        cur, off = dirs[d, to]
        real, last_off = _follow(cur, last, [1])
    except (_LinkLoop, OSError):
        return p, True
    return real, off or last_off or _off_store(real)


def _walk_inside(top, dirs):
    """(path, _link_end) of every path below directory `top`, as _walk_tree.
    Nothing outside the store is visited: at build time a whole system can be
    there, and plan_outside_links removes the link."""
    end = os.path.isdir(top) and (_link_end(top, dirs) or (realpath(top), False))
    if not end or end[1] or _off_store(end[0]):
        return
    leaving = set()
    for p in _walk_tree(top, leaving):
        end = _link_end(p, dirs)
        if end and end[1]:
            leaving.add(p)
        yield p, end


def is_executable_file(path):
    try:
        st = os.stat(path)
    except (OSError, ValueError):
        return False
    return stat.S_ISREG(st.st_mode) and bool(st.st_mode & 0o111)


# How icons, AppStream metadata and man pages begin, plain or compressed.
MARKUP_RE = re.compile(rb"\x89PNG|<|/\* XPM|\x1f\x8b|[.'](\\\"|[A-Za-z]{2}\b)")


def is_plain_data(path):
    """True for a file that nothing can start or load as code. Not data are
    programs, libraries and whatever begins with a group or a JSON object:
    desktop entries, D-Bus services, units, browser hosts, icon themes. Some
    packages mark every file as executable, so an icon may be."""
    try:
        with open(path, "rb") as f:
            head = f.read(SWEEP_MAX).removeprefix(b"\xef\xbb\xbf")
    except OSError:
        return False
    if head.startswith((b"\x7fELF", b"#!")):
        return False
    lines = (line.strip() for line in head.split(b"\n"))
    first = next((x for x in lines if x and x[:1] not in b"#;"), b"[")
    if first[:1] in b"[{":
        return False
    if MARKUP_RE.match(first):
        return True
    return not (is_executable_file(path) or SWEEP_EXEC_RE.search(head.decode("utf-8", "replace")))


# Another tool's bubblewrap sandbox (security-tradeoffs.md 7.3): the program
# a desktop entry starts is bwrap itself, or a script that names a store
# path's bin/bwrap, directly or in a small text file it names (the JSON or
# argument file of a launcher such as nixpak's). Inside flatnix's sandbox
# bwrap cannot create its namespaces, so wrapping such an app only gives an
# app that fails to start. Compiled programs are never read: glycin and
# others embed bwrap's path for their own helper sandboxes, and those apps
# must stay sandboxed. FHS packages (buildFHSEnv) are not concerned: FHS mode
# replaces their bubblewrap script.
BWRAP_SCRIPT_MAX = 64 * 1024


def _short(p):
    """<store>/<hash>-name/rest -> name/rest."""
    rest = p[len(STORE) + 1 :] if p.startswith(STORE + "/") else p
    head, _, tail = rest.partition("/")
    return shown(store_name(head) + ("/" + tail if tail else ""))


def _bwrap_paths(text):
    pat = re.compile(re.escape(STORE) + r"/[^/\s'\"`;:=]+/bin/bwrap(?![\w.+-])")
    return sorted({p for p in pat.findall(text) if is_executable_file(p)})


def _small_text(path):
    """The text of a regular file of at most BWRAP_SCRIPT_MAX bytes without
    NUL bytes (no compiled program), else None."""
    try:
        data = read_file(path, BWRAP_SCRIPT_MAX)
    except OSError:
        return None
    if b"\0" in data:
        return None
    return data.decode("utf-8", "replace")


def bwrap_launcher(path):
    """Why the program at `path` starts another tool's bubblewrap sandbox
    (a string), or None."""
    real = realpath(path)
    if _bwrap_paths(real) == [real]:
        return "runs " + _short(real)
    text = _small_text(real)
    if text is None or not text.startswith("#!"):
        return None
    hit = _bwrap_paths(text)
    if hit:
        return f"{_short(real)} is a script that runs {_short(hit[0])}"
    refs = re.findall(re.escape(STORE) + r"/[^\s'\"`;:=]+", text)
    for ref in sorted(set(refs)):
        sub = None if realpath(ref) == real else _small_text(ref)
        hit = _bwrap_paths(sub) if sub else []
        if hit:
            return (
                f"{_short(real)} is a script that names {_short(ref)}, which names {_short(hit[0])}"
            )
    return None


# A program that only hands a link or a file to the desktop's URL opener,
# such as NixOS's `nixos-help` (a script that opens the manual in a
# browser): a shell script that names `xdg-open` (xdg-utils; inside the
# sandbox flatpak-xdg-utils' one, which asks the OpenURI portal) or the
# `$BROWSER` convention. Generic signals only, never a package name.
URL_OPENER_RE = re.compile(r"(?<![\w./-])xdg-open(?![\w.-])|\$\{?BROWSER\b")
SHELLS = frozenset(("sh", "bash", "dash", "zsh", "ksh", "mksh"))


def _shell_script(text):
    """Whether `text` starts with a shebang line that runs a shell, by
    path or through `env`."""
    if not text.startswith("#!"):
        return False
    words = text[2:].split("\n", 1)[0].split()
    if words and os.path.basename(words[0]) == "env":
        words = [w for w in words[1:] if not w.startswith("-")]
    return bool(words) and os.path.basename(words[0]) in SHELLS


def url_opener(programs, own_roots, name=_short):
    """docs/troubleshooting.md, "What the report looks like": evidence
    ([str], one per program) that every program in `programs` is a small
    shell script that hands its target to a URL opener (URL_OPENER_RE) and
    runs no other program of its own package (a path under one of
    `own_roots`: a wrapper that starts the real app), else None. A
    compiled program, any other script or a file that cannot be read
    means an app of its own: None. The report then says NOTE, not CHECK,
    for the strict profile of such a package: nothing of its own runs in
    the sandbox, and the opener reaches the host's apps through the
    OpenURI portal, which the strict profile allows."""
    out = []
    for p in programs:
        real = realpath(p)
        text = _small_text(real)
        if text is None or not _shell_script(text):
            return None
        found = list(
            dict.fromkeys(m.group(0).replace("{", "") for m in URL_OPENER_RE.finditer(text))
        )
        if not found:
            return None
        if any(r + "/" in text for r in own_roots):
            return None
        out.append(
            "{} is a shell script that hands its target to a URL opener ({})".format(
                name(p), ", ".join(found)
            )
        )
    return out or None


# ---------------------------------------------------------------------------


def unit_lines(text):
    """Logical lines of a unit file, split and joined the way systemd's
    config parser does (read_line, config_parse):

    - a line ends at "\n", "\r" or "\0"; one end-of-line sequence holds
      each of these characters at most once ("\r\n" is one end);
    - a line that starts (after whitespace) with "#" or ";" is a comment
      and skipped, also in the middle of a continuation;
    - a line continues on the next only if its last backslash is not
      itself escaped (escapes are counted over the joined text): "X=a\\\\"
      ends there, "X=a\\" continues; the backslash becomes a space.

    Returns the logical lines (comments dropped)."""
    raw = []
    cur = []
    seen = set()
    for c in text:
        if c in "\n\r\0":
            if c in seen:
                raw.append("".join(cur))
                cur = []
                seen = set()
            elif not seen:
                raw.append("".join(cur))
                cur = []
            seen.add(c)
            continue
        seen = set()
        cur.append(c)
    if cur:
        raw.append("".join(cur))
    out = []
    joined = []
    for line in raw:
        if line.lstrip(" \t\n\r")[:1] in ("#", ";"):
            continue
        # what is joined ends with a space, so no escape goes across lines
        if (len(line) - len(line.rstrip("\\"))) % 2:
            joined.append(line[:-1] + " ")
            continue
        out.append("".join([*joined, line]))
        joined = []
    if joined:
        out.append("".join(joined))
    return out


def udev_rule_starts(path):
    """True if a rule in this file starts a program, or if it cannot be read."""
    try:
        lines = read_text(path).split("\n")
    except OSError:
        return True
    text = "\n".join(x for x in lines if not x.lstrip().startswith("#"))
    return bool(UDEV_RUN_RE.search(re.sub(r"\\\n[ \t]*", "", text)))


def unit_commands(value):
    """The commands of an Exec*= value, each a list of its words as written
    (quotes and escapes kept), split the way systemd does (config_parse_exec,
    extract_first_word): a word that is a bare ";" ends a command, "\\;" and
    a quoted ";" are arguments. Words end at whitespace outside quotes, and a
    backslash takes the next character with it, inside quotes too. Empty
    commands are left out. BuildError on an unfinished quote."""
    cmds = [[]]
    i = 0
    while i < len(value):
        if value[i] in UNIT_WHITESPACE:
            i += 1
            continue
        start = i
        quote = None
        while i < len(value) and (quote or value[i] not in UNIT_WHITESPACE):
            c = value[i]
            if c == "\\":
                i += 1  # the next character is part of the escape
            elif quote:
                quote = None if c == quote else quote
            elif c in "\"'":
                quote = c
            i += 1
        if quote:
            raise BuildError("has an unfinished quote")
        word = value[start:i]
        if word == ";":
            cmds.append([])
        else:
            cmds[-1].append(word)
    return [c for c in cmds if c]


def unit_exec_prefix(word):
    """The special characters systemd takes off the first word of a command
    (config_parse_exec): each once, "!" also twice, and "+" not together with
    "!". What follows is the program, even if it starts with one of them."""
    for i, c in enumerate(word):
        taken = word[:i]
        if c == "+":
            ok = "+" not in taken and "!" not in taken
        elif c == "!":
            ok = "+" not in taken and taken.count("!") < 2
        else:
            ok = c in "-@:|" and c not in taken
        if not ok:
            return taken
    return word


def unit_template_of(name):
    """foo@bar.service -> foo@.service (None if `name` is no instance)."""
    m = re.match(r"^([^@]+)@[^@]+(\.[a-z]+)\Z", name)
    return m.group(1) + "@" + m.group(2) if m else None


def unit_named(name, names):
    """`name` (or its template) is one of the units `names`: a drop-in
    directory `<name>.d` applies to no other unit."""
    if "." not in name or name.rsplit(".", 1)[0].endswith("-"):
        # a prefix drop-in directory (foo-.service.d) also applies to
        # every unit foo-*.service of the host; a type one (service.d)
        # to every service
        return False
    return name in names or unit_template_of(name) in names


class Item:
    """A file found in the package (desktop, autostart, service, unit, bin,
    metainfo, sysunit, syshook, nativehost)."""

    def __init__(self, kind, output, rel, root):
        self.kind = kind
        self.output = output
        self.rel = rel
        self.path = os.path.join(root, rel)
        self.real = realpath(self.path)
        self.name = os.path.basename(rel)
        self.owner = None  # set by Plan
        self.exec_owner = None
        self.exec_prog = None
        self.exec_path = None  # resolved Exec program (store path), if any
        # what an `env` in front of the Exec program does: (clears the
        # environment, {name: value, None for -u}) (env_assignments)
        self.exec_env = (False, {})
        self.kf = None
        self.qualifies = False
        self.desktop_id = None
        self.group = None
        self.dropin_of = None
        self.text = None
        self.unit_owners = set()
        self.export_notes = []  # what export sanitisation changed


class Group:
    def __init__(self, key):
        self.key = key
        self.owners = set()
        self.desktops = []
        self.autostart = []
        self.services = []
        self.units = []
        self.launchfiles = []
        self.bins = []
        self.metainfo = []
        self.app_id = None
        self.res = None
        self.passthrough = None
        self.primary = None
        self.dropped = []
        self.broad_grants = []
        # strictness = "narrowed": {"narrowed": [...], "kept": [...]}, or
        # None when off (docs/security-tradeoffs.md 4.14)
        self.narrowing = None
        # host/host-root grants that survive every layer (report CHECK)
        self.host_grants = []
        # context.escape_grants_kept of the Flathub entry (report NOTE)
        self.escape_grants_kept = []
        # layers that turned the multiarch seccomp filter on (report CHECK)
        self.multiarch_from = []
        self.user_home_grants = []
        self.runtime_dir_grants = []
        # writable grants that reach the runtimeOverrides user directory
        # (report, with runtimeOverrides on)
        self.override_dir_grants = []
        self.exported_services = []
        self.removed_services = []
        self.path = []  # command.path
        self.profile = None
        self.profile_rel = None
        self.closure_rel = None
        self.extra_args = []
        self.wrapper = []
        # (kind, why, helper, mode) or None; docs/spawn.md 6.4
        self.inner = None
        self.gecko = False
        # apps.<name>.allowUserNamespaces (opt-in only; docs/apps.md,
        # "Firefox-based browsers"): profile options.userNamespaces
        self.userns = False
        # apps.<name>.audio (opt-in only; docs/configuration.md, "Audio:
        # playback only"): profile options.audio
        self.audio = "full"
        # PipeWire socket grants (USERNS_PIPEWIRE_SOCKET_RE) that the
        # nix-userns:pipewire layer withheld and no later layer granted again
        self.userns_withheld = []
        # identity-gated grants (UNCONFIRMED_ID_LAYER) the layer withheld
        # and no later layer granted again: finish-args, for the report
        self.identity_withheld = []
        self.engine = False  # engine.Engine or None once detected
        self.evidence = []  # why a launcher entry got its decision
        # launcher entries that start another tool's bubblewrap
        # (bwrap_launcher; security-tradeoffs.md 7.3): report CHECK only
        self.other_bwrap = []
        self.launcher = False  # entries of a launcher-only package (5.1.2)
        # entries of a launcher-only package that follow no app: their own
        # identity, never a Flathub one (appid.resolve adopt=False)
        self.launcher_default = False
        # launcher entries the configuration wrote (passthrough groups)
        self.launcher_trusted = None
        self.launcher_targets = []  # store names of the packages they start


class Plan:
    def __init__(self, spec, outputs=None, graph=None, mode="wrap", db=None, scanner=None):
        self.spec = spec
        self.mode = mode
        self.pkg = spec["package"]
        self.given = self.pkg["outputs"]  # name -> original store path
        self.oti = [o for o in (self.pkg.get("outputsToInstall") or ["out"]) if o in self.given]
        if not self.oti:
            self.oti = [next(iter(self.given))]
        # name -> where the output's files are: an output can be a link
        self.orig = {o: self.output_files(o) for o in self.given}
        # Only the outputs the wrapper builds are inputs (outputsToInstall and
        # the first output); the others are known by path only (no string
        # context, so they are never realised) and used to recognise the
        # package's own files.
        self.other_outputs = self.pkg.get("otherOutputs") or {}
        self.self_roots = set(self.given.values()) | set(self.other_outputs.values())
        self.out = outputs or {}
        if isinstance(graph, dict):
            self.graph = graph  # already path -> references (cmd_report)
        else:
            self.graph = {}
            for node in graph or []:
                self.graph[node["path"]] = node.get("references", [])
        data = spec.get("data") or {}
        dbs = spec.get("db") or {}
        arch = (spec.get("profileDefaults") or {}).get("flatpakInfo", {}).get("arch", "x86_64")
        self.arch = arch
        self.db = db or appid_mod.Database(
            dbs.get("permissions"),
            dbs.get("desktopIndex"),
            dbs.get("meta"),
            data.get("aliases"),
            arch,
        )
        self.excludes = {}
        if data.get("excludes") and spec.get("useBuiltinExcludes", True) is not False:
            with open(data["excludes"], encoding="utf-8") as f:
                ex = json.load(f)
            self.excludes = ex.get("excludes", ex) if isinstance(ex, dict) else {}
        self.user_excludes = set(spec.get("exclude") or [])
        self.nix_overrides = {}
        if data.get("nixOverrides"):
            with open(data["nixOverrides"], encoding="utf-8") as f:
                self.nix_overrides = json.load(f)
        self.overrides = spec.get("overrides") or {}
        self.force = bool(spec.get("force"))
        # what a linked output leads to is the package's own, unless it is
        # excluded
        for root in {store_root(self.orig[o]) for o in self.oti} - {None}:
            pn = parse_drv_name(store_name(root))[0]
            if self.force or not (pn in self.user_excludes or pn in self.excludes):
                self.self_roots.add(root)
        self.policy = spec.get("policy") or "strict"
        self.launcher = spec["launcher"]
        self.decision = None
        self.reason = None
        self.groups = []
        self.items = []
        self.unwrapped_bins = []
        self.link_dirs = {}  # _link_end()
        # the Items of scan_system_files that unsandboxed members own
        self.member_files = []
        # system units that stay in the wrapper and run outside the sandbox,
        # and files that systemd or a browser would start there and that are
        # left out: [(Item, reason)] (classify_system_files)
        self.system_units = []
        self.udev_rules = []  # the same for rules that start a program
        self.left_out = []
        self.dropped_propagated = []
        self.writes = {}  # output -> list of (rel, content|None for symlink-keep, mode)
        self.removes = {}
        self.symlinks = {}
        self.profile_dir = None
        self.primary = None
        self._verified = {}  # roots -> (verified, launchers)
        # flatnix wrappers left alone that this configuration did not make
        # (SELF or member store roots; verified_wrapper)
        self.foreign_wrappers = set()
        self.swept = []  # [{output, rel, action, reason}]
        # export sanitisation (architecture.md 5.4.1):
        # entries {output, file, action, appId, detail}
        self.exports = []
        self.tree_removes = {}  # output -> [rel] (whole subtrees)
        self.materialize = {}  # output -> [rel] (links to directories)
        self.unsandboxed_gui = []
        self.chromium = []
        fe = spec.get("fhsEnv")
        self.fhs_env = fe if fe and not fe.get("disabled") else None
        self.fhs_disabled = bool(fe and fe.get("disabled"))
        if self.fhs_env and self.fhs_env.get("x11", FHS_X11_DEFAULT) not in FHS_X11_MODES:
            raise BuildError(
                f"fhs.x11: {self.fhs_env['x11']!r} is not one of {', '.join(FHS_X11_MODES)}"
            )
        self.fhs_launchers = set()  # store roots of the package's own FHS bwrap scripts
        self.fhs_inits = {}  # real path of a bwrap script -> the init script it becomes
        # real path of a bwrap script -> the store programs its runScript
        # runs (fhs.init_programs), for the build-time detections
        self.fhs_programs = {}
        # desktop components (architecture.md 5.1.1)
        # "sandboxed" (the default) sandboxes them and reports them;
        # "unsandboxed" leaves them unwrapped
        self.component_mode = component_mode(spec)
        self.scanner = scanner or comp_mod.ExecScanner()
        self.components = {}  # owner -> [evidence]
        # `apps.<pname>` entries of other packages, for the targets of a
        # launcher-only package (architecture.md 5.1.2)
        self.launcher_overrides = spec.get("launcherOverrides") or {}
        self.launcher_only = False
        self.launcher_notes = {}  # desktop ID -> why it is not the configuration's
        self._subs = {}  # root -> classified sub-plan (launcher targets)
        self._trusted = {}  # desktop ID -> trusted_entry()

    def output_files(self, o):
        """Where the files of output `o` are. An output can be a link to
        another package or to a directory in one (`ln -s ${firefox} $out`),
        and is wrapped like what it leads to. A link that leads to nothing
        the build can read stops the build: the app would run unsandboxed
        wherever the link leads somewhere. A single file has no programs or
        entries to sandbox, linked or not."""
        path = self.given[o]
        if self.mode == "classify" or not os.path.islink(path):
            return path
        real = realpath(path)
        if store_root(real) is not None and os.path.exists(real):
            return real if os.path.isdir(real) else path
        pname = self.pkg.get("pname") or parse_drv_name(self.pkg["name"])[0]
        raise BuildError(
            f"{self.pkg['name']}: output {o} is a link to {os.readlink(path)}, which leads to"
            " nothing in the store, so flatnix cannot sandbox what it holds. Make it a link to a"
            f" store path, or leave the package unsandboxed: apps.{nix_attr_name(pname)}.enable ="
            f' false, exclude = [ "{pname}" ]'
        )

    # -- scanning ----------------------------------------------------------

    def owner_of(self, path):
        real = realpath(path)
        root = store_root(real)
        if root is None:
            return None
        return SELF if root in self.self_roots else root

    def program_owner(self, path):
        """owner_of the program an Exec names. It may be missing. A package
        that is not in the closure can own nothing: the text can be a
        misspelt store path."""
        if os.path.exists(path):
            return self.owner_of(path)
        root = store_root(path)
        return root if not self.graph or root in self.graph else None

    def _listdir(self, d):
        try:
            return sorted(os.listdir(d))
        except OSError:
            return []

    def _marker_starts_owner(self, path, owner):
        """True if system-component marker file `path` refers to its owner:
        it names one of the owner's store paths, an Exec*= program is one of
        the package's executables, or (portal files) its DBusName= is a D-Bus
        service the package ships."""
        if not os.path.isfile(path):  # a link can lead to /dev/ptmx
            return False
        try:
            with open(path, "rb") as f:
                data = f.read(SWEEP_MAX)
        except OSError:
            return False
        text = data.decode("utf-8", "replace")
        roots = self.self_roots if owner == SELF else {owner}
        if any(r in roots for r in store_refs(text)):
            return True
        bins = set()
        for o in self.oti:
            for bd in ("bin", "sbin", "libexec"):
                bins.update(self._listdir(os.path.join(self.orig[o], bd)))
        for line in re.findall(r"(?m)^[ \t]*Exec[A-Za-z]*[ \t]*=[ \t]*[-@:+!]*(\S+)", text):
            if os.path.basename(line) in bins:
                return True
        for name in re.findall(r"(?m)^[ \t]*DBusName[ \t]*=[ \t]*(\S+)", text):
            for o in self.oti:
                for d in ("share/dbus-1/services", "share/dbus-1/system-services"):
                    if os.path.exists(os.path.join(self.orig[o], d, name + ".service")):
                        return True
        return False

    def find_fhs_launchers(self):
        """FHS mode: the package's launchers (bin/ entries that are its
        bubblewrap scripts) and the init script each one runs instead,
        from fhsEnv.launchers (fhs.py, built by its own derivation). The
        bubblewrap scripts are the package's own programs (owner SELF) and
        stay out of the closure (architecture.md 5.10). A launcher whose
        program cannot be told apart fails the build."""
        if not self.fhs_env:
            return
        with open(os.path.join(self.fhs_env["launchers"], "launchers.json"), encoding="utf-8") as f:
            res = json.load(f)
        if res["errors"]:
            # the `apps.<name>` / `exclude` key (lib.getName), as group_pname
            pname = self.pkg.get("pname") or parse_drv_name(self.pkg["name"])[0]
            raise BuildError(
                "FHS mode: {}: cannot tell which program these launchers of the FHS root"
                " {} run: {}. flatnix runs each launcher's own /init (its runScript)."
                " Leave the package unsandboxed: apps.{}.enable = false, exclude ="
                ' [ "{}" ], or fhs.enable = false (every FHS package)'.format(
                    self.pkg["name"],
                    self.fhs_env["rootfs"],
                    "; ".join(
                        "{} ({}): {}".format(" ".join(e["entries"]), e["path"], e["reason"])
                        for e in res["errors"]
                    ),
                    nix_attr_name(pname),
                    pname,
                )
            )
        self.fhs_inits = {ln["path"]: ln["init"] for ln in res["launchers"]}
        self.fhs_launchers = {store_root(p) for p in self.fhs_inits}
        from . import fhs as fhs_mod

        self.fhs_programs = {
            ln["path"]: fhs_mod.init_programs(ln["packageInit"], self.fhs_env["rootfs"])
            for ln in res["launchers"]
        }
        self.self_roots |= self.fhs_launchers

    def scan(self):
        self.find_fhs_launchers()
        self.markers = {}  # owner -> [marker]
        self.ignored_markers = []
        self.unit_dep_links = []  # (output, rel, owner of the link target)
        # in-package symlinks to a drop-in directory: (output, rel, owner)
        self.unit_dropin_aliases = []
        self.materialize = {}
        self.bin_index = {}  # name -> Item (first output wins)
        for o in self.oti:
            root = self.orig[o]
            if not os.path.isdir(root):
                continue
            # desktop files (recursive; desktop id = relpath with '/' -> '-')
            appdir = os.path.join(root, "share/applications")
            if os.path.isdir(appdir):
                for dirpath, dirnames, filenames in os.walk(appdir, followlinks=True):
                    depth = os.path.relpath(dirpath, appdir).count("/")
                    if depth > 4:
                        dirnames[:] = []
                    for fn in sorted(filenames):
                        if not fn.endswith(".desktop"):
                            continue
                        rel = os.path.relpath(os.path.join(dirpath, fn), root)
                        it = Item("desktop", o, rel, root)
                        it.desktop_id = os.path.relpath(os.path.join(dirpath, fn), appdir).replace(
                            "/", "-"
                        )
                        self.items.append(it)
            for fn in self._listdir(os.path.join(root, "etc/xdg/autostart")):
                if fn.endswith(".desktop"):
                    it = Item("autostart", o, "etc/xdg/autostart/" + fn, root)
                    it.desktop_id = fn
                    self.items.append(it)
            for fn in self._listdir(os.path.join(root, "share/dbus-1/services")):
                if fn.endswith(".service"):
                    self.items.append(Item("service", o, "share/dbus-1/services/" + fn, root))
            unit_dirs = {}  # place of a unit directory (out_place) -> its path
            for ud in UNIT_DIRS:
                if os.path.isdir(os.path.join(root, ud)):
                    unit_dirs.setdefault(self.out_place(o, ud), ud)
            for at, ud in unit_dirs.items():
                self.scan_unit_dir(o, ud, at, unit_dirs)
            for bd in ("bin", "sbin"):
                for fn in self._listdir(os.path.join(root, bd)):
                    it = Item("bin", o, bd + "/" + fn, root)
                    if not is_executable_file(it.path):
                        continue
                    self.items.append(it)
                    self.bin_index.setdefault(fn, it)
            for xd, suffix in EXTRA_KEYFILE_DIRS:
                xdir = os.path.join(root, xd)
                if not os.path.isdir(xdir):
                    continue
                for dirpath, dirnames, filenames in os.walk(xdir, followlinks=True):
                    if os.path.relpath(dirpath, xdir).count("/") > 3:
                        dirnames[:] = []
                    for fn in sorted(filenames):
                        # KIO's file filter ignores case
                        if fn.lower().endswith(suffix):
                            rel = os.path.relpath(os.path.join(dirpath, fn), root)
                            it = Item("launchfile", o, rel, root)
                            self.items.append(it)
            found = {it.rel for it in self.items if it.kind == "launchfile" and it.output == o}
            for p in _walk_tree(os.path.join(root, KIO_KF5_MENU_DIR)):
                rel = os.path.relpath(p, root)
                if (
                    rel.lower().endswith(KIO_KF5_SUFFIXES)
                    and rel not in found
                    and not os.path.isdir(p)
                ):
                    self.items.append(Item("launchfile", o, rel, root))
            self.scan_system_files(o, unit_dirs)
            for md in ("share/metainfo", "share/appdata"):
                for fn in self._listdir(os.path.join(root, md)):
                    if fn.endswith(".xml"):
                        self.items.append(Item("metainfo", o, md + "/" + fn, root))
            for m in SYSTEM_MARKERS:
                p = os.path.join(root, m)
                if not os.path.exists(p):
                    continue
                # attribute per contained file: symlinkJoin/buildEnv create
                # real directories full of symlinks into the members. A
                # marker only counts when it starts something of its owner
                # (an empty or unrelated file must not switch sandboxing off).
                owners = {}
                for dirpath, dirnames, filenames in os.walk(p, followlinks=True):
                    if os.path.relpath(dirpath, p).count("/") > 2:
                        dirnames[:] = []
                    for fn in filenames:
                        fp = os.path.join(dirpath, fn)
                        if m == "share/polkit-1/actions" and not _polkit_has_exec(fp):
                            continue
                        ow = self.owner_of(fp) or SELF
                        if self._marker_starts_owner(fp, ow):
                            owners.setdefault(ow, True)
                        else:
                            self.ignored_markers.append(os.path.relpath(fp, root))
                for ow in owners:
                    self.markers.setdefault(ow, []).append(m)
        for it in self.items:
            it.owner = self.owner_of(it.path)

    def scan_system_files(self, o, unit_dirs):
        """What the system manager, udev and browsers start from lib/, at any
        depth and through links. `unit_dirs`: the places of the user units, which
        a link may give another name."""
        root = self.orig[o]
        dirs = [("syshook", d) for d in SYSTEM_HOOK_DIRS]
        if self.out_place(o, SYSTEM_UNIT_DIR) not in unit_dirs:
            dirs.append(("sysunit", SYSTEM_UNIT_DIR))
        lib = [f"lib/{a}" for a in self._listdir(os.path.join(root, "lib"))]
        lib += [f"{a}/{b}" for a in lib for b in self._listdir(os.path.join(root, a))]
        dirs += [("nativehost", f"{a}/{NATIVE_HOSTS_DIR}") for a in lib]
        dirs += [("udevrule", d) for d in UDEV_RULE_DIRS]
        for kind, d in dirs:
            for p, end in _walk_inside(os.path.join(root, d), self.link_dirs):
                if kind == "udevrule":
                    leaves = end and end[1]
                    if leaves or not p.endswith(".rules") or not udev_rule_starts(p):
                        continue
                if not os.path.isdir(p):
                    self.items.append(Item(kind, o, os.path.relpath(p, root), root))

    def out_place(self, o, rel, last=True):
        """Where `rel` of output `o` leads in the finished output, as a path
        in it. Mirror copies links as they are, so a relative link leads on
        to the wrapper's own files. An absolute link, or one out of the
        package, leads to the original files, and so does every link below
        such a directory: what is written at `rel` stays there. A link at the
        end of `rel` is not followed with `last=False`."""
        root = self.orig[o]
        away = os.path.normpath(rel)  # the place if a link leads out
        todo = away.split("/")
        done = []
        for _ in range(OUT_PLACE_STEPS):
            if not todo:
                break
            part = todo.pop(0)
            if part in ("", "."):
                continue
            if part == "..":
                if not done:
                    return away
                done.pop()
                continue
            path = os.path.join(root, *done, part)
            if (last or todo) and os.path.islink(path):
                away = "/".join([*done, part, *todo])
                target = os.readlink(path)
                if target.startswith("/"):
                    return away
                todo = target.split("/") + todo
                continue
            done.append(part)
        return "/".join(done + todo)

    def scan_unit_dir(self, o, ud, at, unit_dirs):
        """The units and drop-ins of unit directory `ud`, which is at `at` in
        the finished output. `unit_dirs`: the places of all of them. A link
        to a unit or drop-in directory in one of these is another name for
        it and stays a link. Any other link gets a file of its own."""
        root = self.orig[o]
        for fn in self._listdir(os.path.join(root, ud)):
            rel = ud + "/" + fn
            p = os.path.join(root, rel)
            to = self.out_place(o, rel)
            alias = to != at + "/" + fn and os.path.dirname(to) in unit_dirs
            if not os.path.isdir(p):
                if os.path.exists(p) and not alias:
                    self.items.append(Item("unit", o, rel, root))
                continue
            if fn.endswith(UNIT_DEP_DIR_SUFFIXES):
                for c in self._listdir(p):
                    self.unit_dep_links.append(
                        (o, rel + "/" + c, self.owner_of(os.path.join(p, c)))
                    )
                continue
            if not fn.endswith(".d"):
                continue
            # drop-ins (<unit>.d/*.conf) can replace ExecStart=
            if alias and to.endswith(".d"):
                # its .conf files are checked there, the name of the link in
                # plan_unit_dropin_aliases
                self.unit_dropin_aliases.append((o, rel, self.owner_of(p)))
                continue
            if to != at + "/" + fn:
                self.materialize.setdefault(o, []).append(rel)
            for c in self._listdir(p):
                if c.endswith(".conf") and os.path.isfile(os.path.join(p, c)):
                    it = Item("unit", o, rel + "/" + c, root)
                    it.dropin_of = fn[:-2]
                    self.items.append(it)

    def is_wrapper_owner(self, owner):
        """True if the package `owner` is left alone as a flatnix wrapper.
        One that does not start this build's launcher is recorded in
        `foreign_wrappers` (the report's CHECK), or, with
        extraPackagesToWrap, not taken as a wrapper."""
        if owner in (None, SELF) or not self.verified_wrapper([owner]):
            return False
        if self.foreign_launcher([owner]):
            if self.force:
                return False
            self.foreign_wrappers.add(owner)
        return True

    def verified_wrapper(self, roots):
        """True if `roots` (the outputs of one package) carry the flatnix
        marker and are shaped like a flatnix wrapper: every executable,
        desktop entry and D-Bus service that is a real file of the package
        starts a program named flatnix-run with a profile. The marker alone
        is never trusted. This checks the shape only: a package can ship
        files of this shape that start a program of its own, or entries
        linked from another package, which are not checked. Evaluation
        leaves alone the wrappers that its own settings made
        (lib/wrapPackage.nix genuineWrapper), so every wrapper that reaches
        the builder was made elsewhere or forged; the manifest and the
        report name each one that is passed through (`foreignWrappers`,
        security-tradeoffs.md 5.6)."""
        key = tuple(sorted(roots))
        if key in self._verified:
            return self._verified[key][0]
        ok, launchers = self._verify_wrapper(roots)
        self._verified[key] = (ok, launchers)
        return ok

    def foreign_launcher(self, roots):
        """True if the verified wrapper `roots` has a launch file that
        starts another launcher than this build's, or none at all."""
        if not self.verified_wrapper(roots):
            return False
        return self._verified[tuple(sorted(roots))][1] != {self.launcher}

    def _verify_wrapper(self, roots):
        """(shape check passed, the launchers its own launch files start)."""
        launchers = set()
        man = None
        for r in roots:
            mp = os.path.join(r, MANIFEST_REL)
            # a marker symlinked in from a member (symlinkJoin) is the
            # member's, not this package's
            if os.path.isfile(mp) and store_root(realpath(mp)) in roots:
                try:
                    man = json.loads(read_file(mp))
                except (OSError, ValueError, RecursionError):
                    man = None
                break
        else:
            return False, launchers
        if (
            not isinstance(man, dict)
            or man.get("decision") != "wrapped"
            or not isinstance(man.get("groups"), list)
        ):
            log("warning: {}: ignoring unverifiable flatnix marker".format(",".join(roots)))
            return False, launchers
        live = [g for g in man["groups"] if isinstance(g, dict) and not g.get("passthrough")]
        if not live:
            log(
                "warning: {}: ignoring flatnix marker without sandboxed groups".format(
                    ",".join(roots)
                )
            )
            return False, launchers
        allowed_links = set()
        rootset = set(roots)

        def own_file(p):
            return store_root(realpath(p)) in rootset

        def bad(why):
            log("warning: {}: ignoring flatnix marker: {}".format(",".join(roots), why))
            return False, launchers

        passed = [g for g in man["groups"] if isinstance(g, dict) and g.get("passthrough")]
        listed = [man.get("unwrappedBins") or [], *(g.get("bins") or [] for g in passed)]
        if not all(isinstance(x, list) for x in listed):
            return bad("its list of programs is not a list")
        for u in listed[0]:
            if isinstance(u, dict) and isinstance(u.get("bin"), str):
                allowed_links.add(u["bin"])
        for b in (b for bins in listed[1:] for b in bins):
            allowed_links.update({f"bin/{b}", f"sbin/{b}"})

        def launcher_exec(v):
            try:
                argv = parse_exec(v)
            except ExecParseError:
                return False
            if len(argv) >= 3 and LAUNCHER_RE.match(argv[0]) is not None and argv[1] == "--profile":
                launchers.add(argv[0])
                return True
            return False

        for r in roots:
            for bd in ("bin", "sbin"):
                for fn in self._listdir(os.path.join(r, bd)):
                    p = os.path.join(r, bd, fn)
                    if not is_executable_file(p):
                        continue
                    if not own_file(p):
                        if os.path.islink(p) and (bd + "/" + fn) in allowed_links:
                            continue
                        return bad(f"{bd}/{fn} is an unlisted symlink")
                    try:
                        with open(p, encoding="utf-8") as f:
                            txt = f.read(4096)
                    except (OSError, UnicodeDecodeError):
                        return bad(f"{bd}/{fn} is not a launch script")
                    m = LAUNCH_SCRIPT_RE.match(txt)
                    if not m or not LAUNCHER_RE.match(m.group(1)):
                        return bad(f"{bd}/{fn} is not a launch script")
                    launchers.add(m.group(1))
            checks = []
            appdir = os.path.join(r, "share/applications")
            for dirpath, _dn, filenames in os.walk(appdir, followlinks=True):
                checks += [
                    (os.path.join(dirpath, f), None) for f in filenames if f.endswith(".desktop")
                ]
            checks += [
                (os.path.join(r, "etc/xdg/autostart", f), None)
                for f in self._listdir(os.path.join(r, "etc/xdg/autostart"))
                if f.endswith(".desktop")
            ]
            checks += [
                (os.path.join(r, "share/dbus-1/services", f), "D-BUS Service")
                for f in self._listdir(os.path.join(r, "share/dbus-1/services"))
                if f.endswith(".service")
            ]
            for p, grp in checks:
                if not own_file(p):
                    continue
                try:
                    kf = KeyFile.load(p)
                except (OSError, UnicodeDecodeError):
                    return bad(f"cannot read {p}")
                if grp is None:
                    if kf.get("Desktop Entry", "Type") != "Application":
                        continue
                    groups = [
                        x
                        for x in kf.group_names()
                        if x == "Desktop Entry" or x.startswith("Desktop Action ")
                    ]
                else:
                    groups = [grp]
                for gname in groups:
                    ex = kf.get(gname, "Exec")
                    if ex is not None and not launcher_exec(ex):
                        return bad(f"{p} [{gname}] Exec does not use the launcher")
        return True, launchers

    def owner_excluded(self, owner):
        """Reason or None. SELF is handled at package level."""
        if owner is None:
            return "not-in-store"
        if owner == SELF:
            return None
        if self.is_wrapper_owner(owner):
            return "already-wrapped"
        pn = parse_drv_name(store_name(owner))[0]
        if pn in self.user_excludes:
            return "excluded"
        if owner in self.markers:
            return "system-component:" + self.markers[owner][0]
        if owner in self.components and self.component_mode == "unsandboxed":
            return "desktop-component"
        if pn in self.excludes:
            return "excluded"
        return None

    def exec_target(self, argv):
        """(program-as-written, resolved original path or None)."""
        i = env_prog_index(argv)
        if i is None:
            return argv[0] if argv else None, None
        prog = argv[i]
        if "/" in prog:
            return prog, prog if prog.startswith("/") else None
        it = self.bin_index.get(prog)
        return prog, it.path if it else None

    # -- desktop parsing ---------------------------------------------------

    def parse_desktops(self):
        for it in self.items:
            if it.kind not in ("desktop", "autostart"):
                continue
            try:
                kf = KeyFile.load(it.path)
            except (OSError, UnicodeDecodeError) as e:
                log(f"cannot read {it.path}: {e}")
                continue
            it.kf = kf
            de = "Desktop Entry"
            if not kf.has_group(de) or kf.get(de, "Type") != "Application":
                continue
            ex = kf.get(de, "Exec")
            if ex:
                try:
                    argv = parse_exec(ex)
                    it.exec_prog, tgt = self.exec_target(argv)
                    it.exec_path = tgt
                    it.exec_env = env_assignments(argv)
                    if tgt:
                        it.exec_owner = self.program_owner(tgt)
                except ExecParseError as e:
                    log(f"{it.rel}: {e}")
            it.qualifies = (
                not kf.get_bool(de, "Hidden")
                and not kf.get_bool(de, "Terminal")
                and (
                    not kf.get_bool(de, "NoDisplay")
                    or bool(kf.get(de, "MimeType"))
                    or kf.get_bool(de, "DBusActivatable")
                )
            )
        for it in self.items:
            if it.kind == "service":
                try:
                    it.kf = KeyFile.load(it.path)
                    ex = it.kf.get("D-BUS Service", "Exec")
                    if ex:
                        _prog, tgt = self.exec_target(parse_exec(ex))
                        if tgt:
                            it.exec_owner = self.program_owner(tgt)
                except (OSError, UnicodeDecodeError, ExecParseError) as e:
                    log(f"{it.rel}: {e}")
            elif it.kind == "launchfile":
                try:
                    it.kf = KeyFile.load(it.path)
                except (OSError, UnicodeDecodeError) as e:
                    log(f"cannot read {it.path}: {e}")
                    it.kf = None
                it.exec_owners = set()
                for grp in it.kf.group_names() if it.kf else []:
                    ex = it.kf.get(grp, "Exec")
                    if not ex:
                        continue
                    try:
                        _prog, tgt = self.exec_target(parse_exec(ex))
                    except ExecParseError:
                        continue
                    if tgt:
                        it.exec_owners.add(self.program_owner(tgt))
            elif it.kind == "unit":
                try:
                    # newline="": a "\r" counts as a change (rewrite_unit)
                    it.text = read_text(it.path, newline="")
                except OSError:
                    it.text = ""
                it.unit_owners = {SELF if p in self.self_roots else p for p in store_refs(it.text)}

    # -- classification ----------------------------------------------------

    def classify(self):
        self.scan()
        if self.verified_wrapper([self.orig[o] for o in self.oti]):
            # made elsewhere or forged (verified_wrapper):
            # extraPackagesToWrap wraps it like any package
            if not self.force:
                self.foreign_wrappers.add(SELF)
                if not self.spec.get("subPlan"):
                    log(
                        "warning: {} passes through as a flatnix wrapper that this configuration"
                        " did not make: its own files decide its sandbox (extraPackagesToWrap"
                        " wraps it)".format(self.pkg["name"])
                    )
                return self._passthrough("already-wrapped")
            log(
                "{}: shaped like a flatnix wrapper, wrapped (extraPackagesToWrap)".format(
                    self.pkg["name"]
                )
            )
        if self.fhs_disabled:
            # its own bubblewrap cannot run inside flatnix; forcing a normal
            # wrapper would only produce an app that fails to start
            return self._passthrough("fhs-disabled")
        if SELF in self.markers and not self.force:
            # A system component stays unsandboxed as a whole. Say so loudly
            # when it also has launcher entries (the report flags it too).
            self.parse_desktops()
            self.unsandboxed_gui = sorted(
                it.desktop_id for it in self.items if it.kind == "desktop" and it.qualifies
            )
            if self.unsandboxed_gui:
                log(
                    "warning: {} is a system component ({}). Its desktop entries {} stay"
                    " UNSANDBOXED (extraPackagesToWrap forces wrapping)".format(
                        self.pkg["name"], self.markers[SELF][0], ", ".join(self.unsandboxed_gui)
                    )
                )
            return self._passthrough("system-component:" + self.markers[SELF][0])
        self.parse_desktops()
        qual = [
            it
            for it in self.items
            if it.kind in ("desktop", "autostart")
            and it.qualifies
            and not self.owner_excluded(it.owner)
        ]
        # Launcher-only packages (5.1.2): each entry follows the program it
        # starts. Checked before the component signals, which would
        # otherwise take a foreign Exec target's signals for the launcher's.
        if qual and not self.force and self.is_launcher_only():
            self.launcher_only = True
            return self._finish_groups(self.launcher_groups())
        # Desktop components (5.1.1). Only owners with launcher entries, i.e.
        # those that would otherwise be sandboxed, are examined.
        for owner in sorted({it.owner for it in qual}, key=str):
            ev = self.component_signals(owner, [it for it in qual if it.owner == owner])
            if ev:
                self.components[owner] = ev
        if SELF in self.components and not self.force and self.component_mode == "unsandboxed":
            self.unsandboxed_gui = sorted(
                it.desktop_id for it in self.items if it.kind == "desktop" and it.qualifies
            )
            log(
                "warning: {} is a desktop component ({}). It stays UNSANDBOXED"
                ' (desktopComponents = "unsandboxed", "sandboxed" or extraPackagesToWrap'
                " sandboxes it)".format(self.pkg["name"], "; ".join(self.components[SELF]))
            )
            return self._passthrough("desktop-component")
        if self.component_mode != "unsandboxed" and not self.force:
            # the default: sandboxed, and the build output says how to
            # exempt a component the user trusts
            for owner, ev in sorted(self.components.items(), key=lambda kv: str(kv[0])):
                name = self.pkg["name"] if owner == SELF else store_name(owner)
                log(
                    "warning: {} is a desktop component ({}). It is SANDBOXED"
                    " (desktopComponents = {}) and may not work. If it is your panel,"
                    ' launcher or notification daemon and you trust it, exclude = [ "{}" ]'
                    " runs it unsandboxed".format(
                        name, "; ".join(ev), self.component_mode, parse_drv_name(name)[0]
                    )
                )
        rest = [it for it in qual if not self.owner_excluded(it.owner)]
        if not rest and not self.force:
            # an aggregate whose entries all belong to components it holds
            return self._passthrough("desktop-component" if qual else "no-gui-entry")
        qual = rest

        # union-find over owner keys
        parent = {}

        def find(x):
            parent.setdefault(x, x)
            while parent[x] != x:
                parent[x] = parent[parent[x]]
                x = parent[x]
            return x

        def union(a, b):
            ra, rb = find(a), find(b)
            if ra != rb:
                parent[rb] = ra

        for it in qual:
            find(it.owner)
            if it.exec_owner and not self.owner_excluded(it.exec_owner):
                union(it.owner, it.exec_owner)
        if not qual and self.force:
            find(SELF)
        comps = {}
        for k in list(parent):
            comps.setdefault(find(k), set()).add(k)
        groups = {}
        for root, members in sorted(
            comps.items(), key=lambda kv: (SELF not in kv[1], sorted(kv[1]))
        ):
            g = Group(root)
            g.owners = members
            groups[root] = g
        owner_group = {}
        for g in groups.values():
            for o in g.owners:
                owner_group[o] = g

        synth = []

        def self_group():
            """Group of the package's own files that no GUI group claims. With
            several groups (an aggregate), they get their own synthesized
            group instead of staying unwrapped (fail closed)."""
            selfgroups = [x for x in groups.values() if SELF in x.owners]
            if len(selfgroups) == 1:
                return selfgroups[0]
            if len(groups) == 1:
                return next(iter(groups.values()))
            if not synth:
                sg = Group(SYNTH)
                sg.owners = {SELF}
                synth.append(sg)
            return synth[0]

        def group_for(it):
            if self.owner_excluded(it.owner):
                return None
            g = owner_group.get(it.owner)
            if g is None and it.exec_owner and not self.owner_excluded(it.exec_owner):
                g = owner_group.get(it.exec_owner)
            if g is None and it.owner == SELF:
                g = self_group()
            return g

        exec_named = {}
        for it in self.items:
            if it.kind in ("desktop", "autostart"):
                if (
                    it.kf is None
                    or not it.kf.has_group("Desktop Entry")
                    or it.kf.get("Desktop Entry", "Type") != "Application"
                ):
                    continue
                g = group_for(it)
                if g is None:
                    continue
                it.group = g
                (g.desktops if it.kind == "desktop" else g.autostart).append(it)
                if it.exec_prog and "/" not in it.exec_prog:
                    exec_named.setdefault(it.exec_prog, g)
        unit_group = {}
        for it in self.items:
            if it.kind == "bin":
                ex = self.owner_excluded(it.owner)
                if ex:
                    self.unwrapped_bins.append({"bin": it.rel, "reason": ex})
                    continue
                g = owner_group.get(it.owner)
                if g is None and it.owner == SELF:
                    g = exec_named.get(it.name) or self_group()
                if g is None:
                    self.unwrapped_bins.append(
                        {"bin": it.rel, "reason": "foreign-owner:" + str(it.owner)}
                    )
                    continue
                it.group = g
                g.bins.append(it)
            elif it.kind == "service":
                g = group_for(it)
                if g is None:
                    continue
                it.group = g
                g.services.append(it)
            elif it.kind == "launchfile":
                # a file whose real path is outside the store (owner None,
                # "not-in-store") is skipped here: plan_outside_links removes
                # the link that leads there
                if self.owner_excluded(it.owner):
                    continue
                cands = [
                    owner_group[o] for o in sorted(it.exec_owners, key=str) if o in owner_group
                ]
                g = cands[0] if cands else owner_group.get(it.owner)
                if g is None:
                    # the package's own file, a link into a store path no
                    # group claims included: sanitised (fail closed)
                    g = self_group()
                it.group = g
                g.launchfiles.append(it)
            elif it.kind == "metainfo":
                g = owner_group.get(it.owner)
                if g is not None:
                    g.metainfo.append(it)
        # units, then drop-ins (which follow the unit they modify)
        for it in sorted(
            (x for x in self.items if x.kind == "unit"), key=lambda x: x.dropin_of is not None
        ):
            if self.owner_excluded(it.owner):
                continue
            g = None
            if it.dropin_of is not None:
                g = unit_group.get(it.dropin_of)
            if g is None:
                g = owner_group.get(it.owner)
            if g is None:
                cands = [owner_group[o] for o in sorted(it.unit_owners) if o in owner_group]
                g = cands[0] if cands else None
            if g is None:
                # the package's own file, a link into a store path no group
                # claims included, as for the launch files above
                g = self_group()
            it.group = g
            g.units.append(it)
            if it.dropin_of is None:
                unit_group.setdefault(it.name, g)
        return self._finish_groups(list(groups.values()) + synth)

    def _finish_groups(self, groups):
        self.groups = groups
        for g in self.groups:
            if g.res is None and not g.passthrough:
                self.resolve_group(g)
        self.merge_same_appid()
        for g in self.groups:
            self.check_group_policy(g)
        self.rehome_launchfiles()
        self.rehome_units()
        live = [g for g in self.groups if not g.passthrough]
        if not live:
            reasons = sorted({g.passthrough for g in self.groups}) or ["no-gui-entry"]
            return self._passthrough(reasons[0])
        self.decision = "wrapped"
        self.classify_system_files()
        self.detect_chromium()
        for g in live:
            if g.res and g.res["method"] in UNKNOWN_METHODS and self.policy == "strict":
                log(
                    f"note: {g.app_id} is an unknown app (no Flathub entry): the strict"
                    " profile applies (no network, no bus names, no host files)"
                )
        return self

    def classify_system_files(self):
        """What happens to the files of scan_system_files that sandboxed
        groups own (an unclaimed owner's count as the package's own).

        - A system unit cannot start through the launcher. The owner of the
          system may have the package in systemd.packages for its service, so
          a unit stays as it is and the report lists it. It is left out if it
          starts a sandboxed program (extraPackagesToWrap, or the package
          would be a system component), if it cannot be read, and if it acts
          on units that the package does not ship or enables one, as for user
          units.
        - What systemd runs as root on its own is left out.
        - A native messaging host is left out unless it can be pointed at a
          launch script.
        - A udev rule that starts a program stays, as a unit does, and the
          report lists it. The file can also give access to a device. The
          export allowlist removes the rules in etc/."""
        units = []
        for it in self.items:
            if it.kind not in ("sysunit", "syshook", "nativehost", "udevrule"):
                continue
            it.group = self._sandboxed_owner_group(it.owner or SELF)
            if it.group is None:
                self.member_files.append(it)
                continue
            if it.kind == "syshook":
                self.left_out.append((it, "systemd would run it as root on its own"))
            elif it.kind == "nativehost":
                if self.native_host(it) is None:
                    why = "a browser would start its program outside the sandbox"
                    self.left_out.append((it, why))
            elif it.kind == "udevrule":
                if it.rel.startswith("lib/"):
                    self.udev_rules.append(it.rel)
            else:
                units.append(it)
        names = set()  # of the units that stay
        # drop-ins last, they follow their unit
        for it in sorted(units, key=lambda x: "/" in x.rel[len(SYSTEM_UNIT_DIR) + 1 :]):
            d, _sep, rest = it.rel[len(SYSTEM_UNIT_DIR) + 1 :].partition("/")
            try:
                it.text = read_text(it.path, newline="")
            except OSError:
                it.text = None
            if it.text is None:
                why = "it cannot be read"
            elif rest and d.endswith(UNIT_DEP_DIR_SUFFIXES):
                why = "unit auto-enablement link removed"
            elif rest and d.endswith(".d") and not unit_named(d[:-2], names):
                why = f"drop-in for {d[:-2]}, which is not a unit that stays in the wrapper"
            elif self._starts_sandboxed(it.text):
                why = "it would start a sandboxed program outside the sandbox"
            else:
                if not rest:
                    names.add(d)
                self.system_units.append(it)
                continue
            self.left_out.append((it, why))

    def _starts_sandboxed(self, text):
        """True if a command of unit file `text` is a program of a sandboxed
        group, or names one of its store paths."""
        live = [g for g in self.groups if not g.passthrough]
        roots = set().union(*(self.group_roots(g) for g in live))
        bins = {b.name for g in live for b in g.bins}
        for line in unit_lines(text):
            k, _eq, v = line.partition("=")
            if k.strip(UNIT_WHITESPACE) not in EXEC_KEYS:
                continue
            if mentions(v, roots):
                return True
            try:
                progs = [words[0] for words in unit_commands(v)]
            except BuildError:
                progs = v.split()
            for prog in progs:
                prog = prog.replace('"', "").replace("'", "")
                prog = prog[len(unit_exec_prefix(prog)) :]
                if prog in bins or "\\" in prog:  # an escape can spell any name
                    return True
        return False

    @functools.cached_property
    def tree_links(self):
        """[(output, tree, path, real path, whether it leaves the store)] of
        the links in the package's trees, the trees themselves included."""
        found = []
        for o in self.oti:
            for tree in (*OUTSIDE_LINK_TREES, "libexec"):
                top = os.path.join(self.orig[o], tree)
                links = [(top, _link_end(top, self.link_dirs))]
                links += _walk_inside(top, self.link_dirs)
                found += [(o, tree, p, *end) for p, end in links if end]
        return found

    @functools.cached_property
    def unwrapped_members(self):
        """[{package, reason, files}] of the packages in this one that stay
        unsandboxed as a whole, and which files of theirs systemd or a browser
        starts (security-tradeoffs.md 5.8). Only a link leads to another
        package. The package itself is one of them if its own app is passed
        through and another member's is not."""
        owners = {store_root(real) for *_, real, leaves in self.tree_links if not leaves}
        owners -= self.self_roots | {None}
        passed = {o: g.passthrough for g in self.groups if g.passthrough for o in g.owners}
        found = {o: self.owner_excluded(o) or passed.get(o) for o in owners}
        for o, why in found.items():
            pn = parse_drv_name(store_name(o))[0]
            if why == "excluded" and pn not in self.user_excludes:
                found[o] = "builtin-exclude"  # not the user's choice
        if SELF in passed:
            for o in self.oti:
                found[store_root(realpath(self.orig[o]))] = passed[SELF]
        files = {}
        for it in self.member_files:
            at = store_root(realpath(it.path))
            if at is None:  # a link out of the store counts for the package it is in
                at = store_root(realpath(os.path.dirname(it.path)))
            files.setdefault(at, set()).add(it.rel)
        return [
            {"package": o, "reason": why, "files": sorted(files.get(o, ()))}
            for o, why in sorted(found.items())
            if why
        ]

    def rehome_launchfiles(self):
        """classify attributes a launch file to the group whose program one
        of its actions starts. Once passthrough groups are known (enable =
        false, an app left to its own sandbox), a passthrough group keeps
        only its members' own files that start no sandboxed program. A
        member's file that does goes to that sandboxed group (only the
        actions that start it are rewritten); the file of any other owner is
        sanitised by a sandboxed group (fail closed): the one of its owner,
        else one whose program an action starts, else the package's own."""
        live = [g for g in self.groups if not g.passthrough]
        if not live:
            return
        for g in self.groups:
            if not g.passthrough:
                continue
            keep = []
            for it in g.launchfiles:
                starts = next(
                    (x for x in live if x.owners & set(getattr(it, "exec_owners", ()))), None
                )
                if (it.owner or SELF) in g.owners:
                    h = starts
                else:
                    h = (
                        next((x for x in live if it.owner in x.owners), None)
                        or starts
                        or self._live_owner_group(SELF)
                    )
                if h is None:
                    keep.append(it)
                    continue
                it.group = h
                h.launchfiles.append(it)
            g.launchfiles = keep

    def rehome_units(self):
        """As rehome_launchfiles: a passthrough group keeps only the units and
        drop-ins of its own members."""
        for g in [g for g in self.groups if g.passthrough]:
            for it in list(g.units):
                h = self._sandboxed_owner_group(it.owner or SELF)
                if h is not None:
                    g.units.remove(it)
                    h.units.append(it)
                    it.group = h

    def _passthrough(self, reason):
        self.decision = "passthrough"
        self.reason = reason
        return self

    # -- desktop components (architecture.md 5.1.1) --------------------------

    def _owner_roots(self, owner):
        """(directories to look in, store roots that count as the owner's)."""
        if owner == SELF:
            return [self.orig[o] for o in self.oti], self.self_roots
        return [owner], {owner}

    def _own_files(self, roots, own, rel_dirs, suffix=None):
        out = []
        for r in roots:
            for rd in rel_dirs:
                d = os.path.join(r, rd)
                for fn in self._listdir(d):
                    p = os.path.join(d, fn)
                    if suffix and not fn.endswith(suffix):
                        continue
                    if not os.path.isfile(p) or store_root(realpath(p)) not in own:
                        continue
                    out.append((fn, p))
        return out

    @staticmethod
    def _starts_own(text, own, bin_names):
        """True if a unit or D-Bus service text starts one of the owner's
        programs (a store path of the owner, or the name of one of its bins):
        a declaration that starts nothing of the package is no signal."""
        if any(r in own for r in store_refs(text)):
            return True
        for prog in re.findall(r"(?m)^[ \t]*Exec[A-Za-z]*[ \t]*=[ \t]*[-@:+!|]*(\S+)", text):
            if "/" not in prog and prog in bin_names:
                return True
        return False

    def component_signals(self, owner, entries):
        """Evidence that `owner` is a desktop component, [] if none. Signals
        (each one generic, none a program name; architecture.md 5.1.1):
        - A1: its programs (bins and the Exec targets of its entries, through
          wrapper chains and shared libraries) carry the client code of
          privileged Wayland protocols of MIN_FAMILIES capability families
          (comp_mod.wayland_signal: a library of another package adds at
          most one family);
        - A2: it ships a systemd user unit bound to the graphical session
          that starts one of its programs, other than the activation unit
          of one of its own D-Bus names (an app's single-instance or
          D-Bus-activated service unit);
        - A3: it ships a D-Bus session service for a session-infrastructure
          name (notifications, tray watcher, screensaver, a11y bus, portal
          backend) that starts one of its programs."""
        roots, own = self._owner_roots(owner)
        ev = []
        bins = self._own_files(roots, own, ("bin", "sbin"))
        bin_names = {fn for fn, _p in bins}
        progs = [p for _fn, p in bins if is_executable_file(p)]
        progs += [it.exec_path for it in entries if it.exec_path]
        if owner == SELF and getattr(self, "fhs_env", None) is not None:
            # FHS mode: the package's bubblewrap scripts never run in the
            # sandbox; what their runScripts run does (group_programs)
            progs = list(dict.fromkeys(self.fhs_followed(progs)[0]))
        hits = self.scanner.scan(progs)
        fams, used = comp_mod.wayland_signal(hits, own)
        if len(fams) >= comp_mod.MIN_FAMILIES:

            def hit_text(h):
                return "{}{} in {}".format(
                    " ".join(sorted(h.protocols)[:4]),
                    " ..." if len(h.protocols) > 4 else "",
                    comp_mod.chain_text(h.chain, own),
                )

            if len(used) == 1:
                ev.append("Wayland {} ({})".format("+".join(fams), hit_text(used[0][0])))
            else:
                # the total once, then what each file added
                ev.append(
                    "Wayland {}: {}".format(
                        "+".join(fams),
                        "; ".join(
                            "{} ({})".format("+".join(added), hit_text(h)) for h, added in used[:3]
                        ),
                    )
                )
        # D-Bus activation files: their names and the units they activate
        services = []
        own_names = {
            appid_mod.strip_desktop(it.desktop_id)
            for it in self.items
            if it.kind == "desktop" and it.owner == owner and it.desktop_id
        }
        activation_units = set()
        for _fn, p in self._own_files(roots, own, ("share/dbus-1/services",), ".service"):
            try:
                kf = KeyFile.load(p)
            except (OSError, UnicodeDecodeError):
                continue
            name = kf.get("D-BUS Service", "Name")
            unit = kf.get("D-BUS Service", "SystemdService")
            services.append((name, kf, unit))
            if name:
                own_names.add(name)
            if unit:
                activation_units.add(unit)
        unit_names = set()
        unit_files = self._own_files(roots, own, UNIT_DIRS)
        sockets = {fn for fn, _p in unit_files if fn.endswith(".socket")}
        for fn, p in unit_files:
            if fn in unit_names:
                continue  # the same unit in lib/ and share/systemd/user
            unit_names.add(fn)
            try:
                with open(p, encoding="utf-8", errors="replace") as f:
                    text = f.read(SWEEP_MAX)
            except OSError:
                continue
            binding = comp_mod.unit_session_binding(text)
            if not binding or not self._starts_own(text, own, bin_names):
                continue
            if comp_mod.unit_socket_activated(fn, text, sockets):
                continue  # an app's server mode, started on demand by its socket
            bus = comp_mod.unit_bus_name(text)
            if (
                bus
                and not comp_mod.bus_name_is_session_infrastructure(bus)
                and (bus in own_names or fn in activation_units)
            ):
                continue  # an app's own (activation) service unit
            ev.append(f"systemd user unit {fn} ({binding})")
        seen_names = set()
        for name, kf, unit in services:
            if not comp_mod.bus_name_is_session_infrastructure(name) or name in seen_names:
                continue
            text = "Exec=" + (kf.get("D-BUS Service", "Exec") or "")
            if self._starts_own(text, own, bin_names) or unit in unit_names:
                seen_names.add(name)
                ev.append(f"D-Bus session service {name}")
        return ev

    # -- launcher-only packages (architecture.md 5.1.2) ------------------------

    def is_launcher_only(self):
        """True if the package holds nothing but desktop entries (and
        icons): a launcher, as makeDesktopItem or Home Manager's
        xdg.desktopEntries build."""
        n = 0
        for o in self.oti:
            root = self.orig[o]
            for dirpath, dirnames, filenames in os.walk(root):
                rel = os.path.relpath(dirpath, root)
                names = list(filenames) + [
                    d for d in dirnames if os.path.islink(os.path.join(dirpath, d))
                ]
                for fn in names:
                    n += 1
                    if n > LAUNCHER_MAX_FILES:
                        return False
                    relf = os.path.normpath(os.path.join(rel, fn))
                    if not relf.startswith(LAUNCHER_TREES):
                        return False
        return any(it.kind == "desktop" and it.qualifies for it in self.items)

    @staticmethod
    def glue_shaped(root):
        """A single small file, or a directory with nothing but a few small
        programs (see GLUE_TREES), that is not one output of a multi-output
        package (it would reference its sibling, e.g. <name>-bin -> <name>)."""
        if os.path.isfile(root):
            files = [root]
        elif os.path.isdir(root):
            files = []
            for dirpath, dirnames, filenames in os.walk(root):
                rel = os.path.relpath(dirpath, root)
                for fn in list(filenames) + [
                    d for d in dirnames if os.path.islink(os.path.join(dirpath, d))
                ]:
                    if len(files) >= GLUE_MAX_FILES:
                        return False
                    if not os.path.normpath(os.path.join(rel, fn)).startswith(GLUE_TREES):
                        return False
                    files.append(os.path.join(dirpath, fn))
            if not files:
                return False
        else:
            return False
        name = store_name(root)
        for f in files:
            try:
                if os.path.getsize(f) > SWEEP_MAX:
                    return False  # a real program, not glue
                data = read_file(f)
            except OSError:
                continue
            for ref in store_refs(data.decode("utf-8", "replace")):
                if ref != root and name.startswith(store_name(ref) + "-"):
                    return False
        return True

    @staticmethod
    def has_app_identity(root):
        if not os.path.isdir(root):
            return False
        for d in ("share/applications", "share/metainfo", "share/appdata"):
            try:
                if any(f.endswith((".desktop", ".xml")) for f in os.listdir(os.path.join(root, d))):
                    return True
            except OSError:
                continue
        return False

    def glue_notes(self, path, root):
        """Apps (packages with an identity) that glue starts by store path:
        they run unsandboxed through this launcher."""
        notes = []
        try:
            data = read_file(path, SWEEP_MAX)
        except OSError:
            return notes
        for ref in sorted(store_refs(data.decode("utf-8", "replace"))):
            if ref != root and self.has_app_identity(ref):
                notes.append(f"starts {store_name(ref)} by store path (UNSANDBOXED)")
        return notes

    def sub_plan(self, root):
        """Classification of `root` as if it were installed itself (with
        the user's `apps.<pname>` entry of that package, if the spec carries
        it: `launcherOverrides`). Cached per root."""
        if root in self._subs:
            return self._subs[root]
        name = store_name(root)
        pn, ver = parse_drv_name(name)
        spec = dict(self.spec)
        spec["package"] = {
            "name": name,
            "pname": pn,
            "version": ver or None,
            "mainProgram": None,
            "homepage": None,
            "outputs": {"out": root},
            "otherOutputs": {},
            "outputsToInstall": ["out"],
        }
        ent = self.launcher_overrides.get(pn)
        spec["overrides"] = dict(self.overrides)
        if ent is not None:
            spec["overrides"][pn] = ent
        spec["appIdOverride"] = (ent or {}).get("appId")
        spec["force"] = False
        spec["subPlan"] = True
        sub = Plan(spec, mode="classify", db=self.db, scanner=self.scanner)
        sub.classify()
        self._subs[root] = sub
        return sub

    def trusted_entry(self, it):
        """How the configuration vouches for this launcher entry (it wrote
        it: Home Manager's xdg.desktopEntries, or listed in
        security.flatnix.userLaunchers), or None. Anchored in the user's
        configuration by the module, never by package attributes."""
        if it.desktop_id not in self._trusted:
            self._trusted[it.desktop_id] = self._trusted_entry(it)
        return self._trusted[it.desktop_id]

    def _trusted_entry(self, it):
        ul = self.pkg.get("userLauncher")
        if not isinstance(ul, dict):
            return None
        ids = ul.get("desktopIds")
        if ids is not None and it.desktop_id not in ids:
            return None
        via = ul.get("via") or "the configuration"
        exp = ul.get("expect")
        if exp is not None:
            diff = self.entry_differs(it.kf, exp)
            if diff:
                note = f"named like {via}, but {diff}: not the configuration's entry"
                log(f"{it.desktop_id}: {note}")
                self.launcher_notes[it.desktop_id] = f"{it.desktop_id} {note}"
                return None
        return via

    @staticmethod
    def entry_differs(kf, exp):
        """What in the entry differs from what the configuration wrote
        (Home Manager's xdg.desktopEntries.<key>: `exp` holds its rendered
        Exec of the entry and of each action, Name, Icon and Path), or None.
        A package that merely takes the entry's name (its derivation name
        and local-only attributes are its own) runs only the configuration's
        commands this way. Name and Icon reach the command line through %c
        and %i; %k (the entry's own path) and the deprecated codes are never
        vouched for."""
        de = "Desktop Entry"

        def norm(v):
            return None if v is None else v.lstrip()  # as KeyFile reads it

        want = {}
        if exp.get("exec") is not None:
            want[de] = norm(exp["exec"])
        for a, x in (exp.get("actions") or {}).items():
            if x is not None:
                want["Desktop Action " + a] = norm(x)
        got = {}
        for grp in kf.group_names():
            if grp == de or grp.startswith("Desktop Action "):
                x = kf.get_raw(grp, "Exec")
                if x is not None:
                    got[grp] = x
        if got != want:
            return "its commands are not the configured ones"
        for key, field in (("Name", "name"), ("Icon", "icon"), ("Path", "path")):
            if kf.get_raw(de, key) != norm(exp.get(field)):
                return f"its {key} is not the configured one"
        codes = {c for x in want.values() for a in x.split() for c in field_codes(a)}
        if codes - set("fFuU%ci"):
            return "its commands use field codes other than %f %F %u %U %c %i"
        if codes & set("ci") and any(k.startswith(("Name[", "Icon[")) for k in kf.keys(de)):
            return "it has translated Name or Icon keys, which %c and %i would pass"
        return None

    @staticmethod
    def exec_lines(kf):
        """[(group, Exec)] of an entry: the main command and every action."""
        out = []
        for grp in kf.group_names():
            if grp == "Desktop Entry" or grp.startswith("Desktop Action "):
                ex = kf.get(grp, "Exec")
                if ex is not None:
                    out.append((grp, ex))
        return out

    @staticmethod
    def exec_evidence(kf):
        """The entry's Exec lines for the report (store hashes elided)."""
        return [
            "{}: {}".format(
                "Exec" if grp == "Desktop Entry" else grp[len("Desktop ") :] + " Exec",
                re.sub(r"/nix/store/[0-9a-z]{32}-", "", ex),
            )
            for grp, ex in Plan.exec_lines(kf)
        ]

    def command_signature(self, ex):
        """(realpath of the program, arguments without the file field codes)
        of an Exec line that starts a store program directly (no `env`
        prefix, no shell), else None.

        Only %f %F %u %U are dropped: they expand to what the user opens.
        Any other field code makes the line unmatchable (None): the desktop
        expands %c to the entry's Name, %i to `--icon <Icon>` and %k to the
        entry's own path, all chosen by whoever wrote the entry, and the
        deprecated codes (%d %D %n %N %v %m) are desktop-specific. A
        launcher entry could otherwise pass arguments of its own while
        repeating the target's command."""
        try:
            argv = parse_exec(ex)
        except ExecParseError:
            return None
        if not argv or env_prog_index(argv) != 0:
            return None
        _prog, tgt = self.exec_target(argv)
        if not tgt or not tgt.startswith(STORE + "/") or not os.path.exists(tgt):
            return None
        real = realpath(tgt)
        if not real.startswith(STORE + "/"):
            return None
        args = []
        for a in argv[1:]:
            if a in FILE_FIELD_CODES:
                continue
            if any(c != "%" for c in field_codes(a)):
                return None
            args.append(a)
        return real, tuple(args)

    def match_own_entries(self, it, sub):
        """The target package's own desktop entries whose commands this
        launcher entry repeats, or None: EVERY Exec line of the entry (main
        and actions) must start, without an `env` prefix, the very program
        of one of the target's own entries or actions with the same
        arguments (field codes aside). Anything else (an action of its own,
        other arguments, another program of the package) is the launcher's
        own command and gets no identity or trust from the target."""
        lines = self.exec_lines(it.kf)
        if not lines:
            return None
        own = {}  # signature -> [target items]
        for t in sub.items:
            if t.kind != "desktop" or t.kf is None or t.owner != SELF:
                continue
            for _grp, ex in sub.exec_lines(t.kf):
                sig = sub.command_signature(ex)
                if sig is not None:
                    own.setdefault(sig, []).append(t)
        matched = []
        for _grp, ex in lines:
            sig = self.command_signature(ex)
            if sig is None or sig not in own:
                return None
            matched.append(own[sig])
        return matched

    def starts_bare_program(self, it, sub):
        """True if every Exec line of the entry starts one of the target's
        own programs (bin/, sbin/) with no arguments but file field codes."""
        lines = self.exec_lines(it.kf)
        own = {
            realpath(b.path)
            for b in sub.items
            if b.kind == "bin" and b.owner == SELF and os.path.exists(b.path)
        }
        for _grp, ex in lines:
            sig = self.command_signature(ex)
            if sig is None or sig[1] or sig[0] not in own:
                return False
        return bool(lines)

    @staticmethod
    def same_commands(root, matched):
        return f"the same commands as {store_name(root)}'s own entry {matched[0][0].desktop_id}"

    def launcher_decision(self, it):
        """("app", root, res, evidence) | ("passthrough", reason, evidence)
        | ("default",) for one entry of a launcher-only package
        (architecture.md 5.1.2)."""
        tgt = it.exec_path
        prog = it.exec_prog or "(none)"
        trusted = self.trusted_entry(it)
        lines = self.exec_evidence(it.kf)
        why = [f"entry of {trusted}"] if trusted else []
        if tgt and tgt.startswith(STORE + "/"):
            root = self.program_owner(tgt)
            if root in (None, SELF):
                return ("default",)
            starts = f"Exec starts {comp_mod.short(tgt)}"
            try:
                sub = self.sub_plan(root)
            except (BuildError, ContextError, OSError) as e:
                log(f"{it.desktop_id}: cannot classify {store_name(root)}: {e}")
                return ("default",)
            ex = self.owner_excluded(root)
            if ex is None and sub.decision != "wrapped":
                ex = sub.reason
            if ex == "already-wrapped":
                # The target is a flatnix wrapper: every command must start
                # one of its programs (they sandbox themselves).
                if self.foreign_launcher([root]):
                    if self.force:
                        return ("default",)
                    self.foreign_wrappers.add(root)
                sigs = [self.command_signature(e) for _g, e in self.exec_lines(it.kf)]
                if trusted or (
                    sigs and all(s is not None and store_root(s[0]) == root for s in sigs)
                ):
                    return ("passthrough", "launcher:already-wrapped", [starts] + lines + why)
                return ("default",)
            if ex == "no-gui-entry":
                # Not an app. Glue of the configuration (a script or small
                # helper it built) is trusted like the configuration itself.
                if trusted and self.glue_shaped(root):
                    return (
                        "passthrough",
                        "user-launcher",
                        [starts + " (glue without an app identity)"]
                        + lines
                        + why
                        + self.glue_notes(tgt, root),
                    )
                # A desktop component without desktop entries of its own (a
                # shell or bar started by its runtime): its signals decide,
                # as for one with entries. An entry the configuration did
                # not write must start one of its programs with no
                # arguments of its own (it has no own commands to repeat).
                comp = sub.components.get(SELF)
                if comp is None:
                    comp = sub.components[SELF] = sub.component_signals(SELF, [])
                if comp:
                    if self.component_mode != "unsandboxed":
                        self.launcher_notes[it.desktop_id] = (
                            f"{it.desktop_id} starts desktop component {store_name(root)},"
                            f" SANDBOXED (desktopComponents = {self.component_mode}):"
                            f" {'; '.join(comp)}"
                        )
                    elif trusted or self.starts_bare_program(it, sub):
                        return (
                            "passthrough",
                            "launcher:desktop-component",
                            [starts + " (desktop-component)"] + lines + why + comp,
                        )
                return ("default",)
            matched = self.match_own_entries(it, sub)
            if ex is not None:
                # excluded, system or desktop component, disabled, ...: the
                # entry stays as it is only if it is the target's own command
                # (or the configuration wrote it)
                if trusted or matched:
                    ev = [starts + f" ({ex})"] + lines + why
                    if matched:
                        ev.append(self.same_commands(root, matched))
                    ev += sub.components.get(SELF, [])
                    return ("passthrough", "launcher:" + ex, ev)
                return ("default",)
            live = [g for g in sub.groups if not g.passthrough]
            g = None
            if matched:
                # one group must own an entry for every line (its identity
                # then covers every command of the launcher entry)
                common = None
                for ts in matched:
                    gs = [t.group for t in ts if t.group in live]
                    common = gs if common is None else [x for x in common if x in gs]
                if common:
                    g = sorted(common, key=lambda x: x.app_id or "")[0]
            elif trusted:
                real = realpath(tgt)
                for t in sub.items:
                    if t.group in live and t.exec_path and realpath(t.exec_path) == real:
                        g = t.group
                        break
                if g is None:
                    g = next(
                        (h for h in live if any(b.path == tgt or b.path == real for b in h.bins)),
                        None,
                    )
                if g is None:
                    g = next((h for h in live if SELF in h.owners), live[0] if live else None)
            if g is None:
                return ("default",)
            ev = [starts + f" ({g.app_id}, as {store_name(root)})"] + lines + why
            if matched:
                ev.append(self.same_commands(root, matched))
            return ("app", root, g.res, ev)
        if (
            trusted
            and tgt is None
            and it.exec_prog is not None
            and "/" not in prog
            and prog not in self.bin_index
        ):
            return (
                "passthrough",
                "user-launcher",
                [f"Exec runs {prog} from PATH"] + lines + why,
            )
        return ("default",)

    def launcher_groups(self):
        """Groups of a launcher-only package (architecture.md 5.1.2): each
        entry follows the program it starts (launcher_decision). An entry
        that repeats an app's own commands gets that app's identity and
        permissions; one that repeats the commands of an excluded, system or
        desktop component, or starts an already wrapped program, is left
        alone; an entry the configuration wrote (userLauncher) gets the
        identity of the app it starts with any arguments, and is left alone
        when it starts glue without an app identity. All other entries are
        wrapped as the launcher package's own app."""
        # the targets' own apps.<pname> entries apply to the entries that
        # take their identity (override_entries, check_group_policy)
        self.overrides = {**self.launcher_overrides, **self.overrides}
        groups = {}
        default = []
        for it in self.items:
            if (
                it.kind != "desktop"
                or it.kf is None
                or not it.kf.has_group("Desktop Entry")
                or it.kf.get("Desktop Entry", "Type") != "Application"
            ):
                continue
            d = self.launcher_decision(it)
            if d[0] == "app":
                _k, root, res, ev = d
                g = groups.get((root, res["appId"]))
                if g is None:
                    g = groups[(root, res["appId"])] = Group(root)
                    g.owners = {root}
                    g.res = dict(res)
                    g.app_id = res["appId"]
                    g.launcher = True
                g.evidence += [e for e in ev if e not in g.evidence]
            elif d[0] == "passthrough":
                _k, reason, ev = d
                # an entry the configuration did not write is left alone on
                # the strength of package-level facts: CHECK in the report
                trusted = self.trusted_entry(it) is not None
                key = ("passthrough", reason, trusted)
                g = groups.get(key)
                if g is None:
                    g = groups[key] = Group(key)
                    g.passthrough = reason
                    g.launcher = True
                    g.launcher_trusted = trusted
                g.evidence += [e for e in ev if e not in g.evidence]
                tgt = it.exec_path
                if tgt and tgt.startswith(STORE + "/"):
                    root = self.program_owner(tgt)
                    if root not in (None, SELF) and store_name(root) not in g.launcher_targets:
                        g.launcher_targets.append(store_name(root))
            else:
                default.append(it)
                continue
            it.group = g
            g.desktops.append(it)
        for g in groups.values():
            qual = sorted((it for it in g.desktops if it.qualifies), key=lambda x: x.desktop_id)
            rest = sorted((it for it in g.desktops if not it.qualifies), key=lambda x: x.desktop_id)
            g.desktops = qual + rest
            g.primary = g.desktops[0] if g.desktops else None
            if g.passthrough:
                log(
                    "{}: launcher entries {} stay unsandboxed ({}: {})".format(
                        self.pkg["name"],
                        ",".join(it.desktop_id for it in g.desktops),
                        g.passthrough,
                        "; ".join(g.evidence),
                    )
                )
        out = list(groups.values())
        if default:
            g = Group(SELF)
            g.owners = {SELF}
            g.launcher_default = True
            g.desktops = default
            g.evidence = [
                self.launcher_notes[it.desktop_id]
                for it in default
                if it.desktop_id in self.launcher_notes
            ]
            for it in default:
                it.group = g
            out.insert(0, g)
        return out

    # -- per group ---------------------------------------------------------

    def group_pname(self, g):
        if SELF in g.owners:
            return self.pkg.get("pname") or parse_drv_name(self.pkg["name"])[0]
        owner = sorted(o for o in g.owners if o != SELF)[0]
        return parse_drv_name(store_name(owner))[0]

    def group_version(self, g):
        if SELF in g.owners:
            return self.pkg.get("version") or parse_drv_name(self.pkg["name"])[1]
        owner = sorted(o for o in g.owners if o != SELF)[0]
        return parse_drv_name(store_name(owner))[1]

    def option_name(self, key, sub=None):
        """How errors and the report name `<sub>` of the per-app entry `key`
        (spec.origin): the module option (security.flatnix.apps.<key>.<sub>),
        a flatnix.lib function's own argument (wrapPackage argument <sub>),
        or its `overrides.<key>.<sub>`; `apps.<key>.<sub>` without an origin."""
        origin = self.spec.get("origin") or {}
        # the key quoted when it is not a bare identifier (an app ID):
        # the name is a Nix attribute path (`flatnix permissions --nix`)
        name = "{}.{}".format(origin.get("apps") or "apps", nix_attr_name(key))
        if sub:
            name += "." + sub
        direct = origin.get("direct")
        if direct and key == direct.get("key"):
            via = direct.get("via") or "flatnix.lib"
            arg = f"{via} argument {sub}" if sub else f"{via} arguments"
            return f"{arg} or {name}" if direct.get("alsoOverride") else arg
        return name

    def spawn_access_per_app(self, g):
        """Whether an apps.<key>.spawn of the group is set (the report marks
        only these while Spawn is off, docs/spawn.md 2.4; an explicit `none`
        with zypak is a build error, 6.2)."""
        return any(ent.get("spawn") is not None for _, ent in self.override_entries(g))

    def spawn_access(self, g):
        """Profile options.spawn (docs/spawn.md 5.1): apps.<key>.spawn, the
        pname-keyed entry winning over the appId-keyed one (architecture.md
        5.9), else the global default."""
        for key, ent in reversed(self.override_entries(g)):
            v = ent.get("spawn")
            if v is not None:
                if v not in SPAWN_ACCESS:
                    raise BuildError(f"{self.option_name(key, 'spawn')}: invalid value {v!r}")
                return v
        v = (self.spec["profileDefaults"].get("options") or {}).get("spawn")
        if v is not None and v not in SPAWN_ACCESS:
            raise BuildError(f"options.spawn: invalid value {v!r}")
        return v

    def override_entries(self, g):
        """[(key, entry)] in application order: appId-keyed, then pname-keyed."""
        out = []
        if g.app_id and g.app_id in self.overrides:
            out.append((g.app_id, self.overrides[g.app_id]))
        pn = self.group_pname(g)
        if pn in self.overrides and pn != g.app_id:
            out.append((pn, self.overrides[pn]))
        return out

    def option(self, g, name):
        """The value of the per-app option `name` for the group, as its row
        in APP_OPTIONS says."""
        o = APP_OPTIONS[name]
        assert o.method is None, f"{name}: use {o.method}"
        for_all = {}
        if o.for_all == "options":
            for_all = (self.spec.get("profileDefaults") or {}).get("options") or {}
        elif o.for_all == "spec":
            for_all = self.spec
        entries = [
            (key, ent[name]) for key, ent in self.override_entries(g) if ent.get(name) is not None
        ]
        if isinstance(o.default, str):
            key, val = entries[-1] if entries else (None, for_all.get(name) or o.default)
            if val not in o.allowed:
                where = self.option_name(key, name) if entries else name
                raise BuildError(f"{where}: {val!r} is not one of {', '.join(o.allowed)}")
            return val
        on = for_all.get(name, o.default)
        if o.allowed and on not in o.allowed:
            raise BuildError(f"options.{name}: invalid value {on!r}")
        for key, val in entries:
            if not o.allowed:
                val = val is True
            elif val not in o.allowed:
                raise BuildError(f"{self.option_name(key, name)}: invalid value {val!r}")
            on = on or val if o.merge == ANY else val
        return bool(on)

    def set_profile_options(self, g, opts):
        """Put the options with a profile key into the profile's `opts`."""
        for name, o in APP_OPTIONS.items():
            if o.profile is None:
                continue
            value = self.option(g, name)
            if value != o.default:
                opts[o.profile] = value
            else:
                opts.pop(o.profile, None)

    def resolve_group(self, g):
        mi_cands = []
        launchables = []
        dids = {it.desktop_id for it in g.desktops}
        metas = []
        for it in g.metainfo:
            c, launch = appid_mod.parse_metainfo(it.path)
            if not c:
                continue
            hit = any(x in dids for x in launch) or any(
                k == "metainfo" and v + ".desktop" in dids for k, v in c
            )
            metas.append((0 if hit else 1, it.name, c, launch))
        metas.sort(key=lambda m: (m[0], m[1]))
        for _h, _n, c, launch in metas:
            mi_cands.extend(c)
            launchables.extend(launch)
        mi_ids = [v for k, v in mi_cands if k == "metainfo"]
        main_prog = self.pkg.get("mainProgram") if SELF in g.owners else None

        def prim_key(it):
            return (
                0 if it.desktop_id in launchables else 1,
                0 if appid_mod.strip_desktop(it.desktop_id) in mi_ids else 1,
                0
                if (main_prog and it.exec_prog and os.path.basename(it.exec_prog) == main_prog)
                else 1,
                0 if not it.kf.get_bool("Desktop Entry", "NoDisplay") else 1,
                it.desktop_id,
            )

        qual = sorted([it for it in g.desktops if it.qualifies], key=prim_key)
        rest = sorted([it for it in g.desktops if not it.qualifies], key=lambda it: it.desktop_id)
        g.desktops = qual + rest
        g.primary = qual[0] if qual else (g.desktops[0] if g.desktops else None)
        desktop_ids = [it.desktop_id for it in g.desktops]

        pname = self.group_pname(g)
        ov_id = None
        if SELF in g.owners and self.spec.get("appIdOverride"):
            ov_id = self.spec["appIdOverride"]
        ent = self.overrides.get(pname)
        if ent and ent.get("appId"):
            ov_id = ent["appId"]
        if ov_id is not None and not is_valid_app_id(ov_id):
            raise BuildError(
                "{}: appId override {!r} is not a valid app ID".format(self.pkg["name"], ov_id)
            )
        # `flatnix run` (lib/wrapPackage.nix wrapImperative)
        if ov_id is None and self.spec.get("imperativeRun") is True:
            # `flatnix run` (docs/security-tradeoffs 5.7): no identity from
            # the package's own files (Flathub match, alias, own ID), which
            # an arbitrary flake controls; the user names one with --app-id
            g.res = {
                "appId": appid_mod.imperative_run_id(pname),
                "method": "synthesized",
                "matched": False,
                "eolRebasedFrom": None,
                "eolRebaseNotFollowed": None,
                "heuristicCandidates": [],
            }
        elif g.key == SYNTH and ov_id is None:
            g.res = {
                "appId": appid_mod.sanitize_pname(pname),
                "method": "synthesized",
                "matched": False,
                "eolRebasedFrom": None,
                "eolRebaseNotFollowed": None,
                "heuristicCandidates": [],
            }
        else:
            exec_names = [
                os.path.basename(it.exec_prog) for it in g.desktops + g.autostart if it.exec_prog
            ]
            alias_keys = appid_mod.alias_keys(
                pname,
                self.group_version(g),
                desktop_ids,
                exec_names + [b.name for b in g.bins],
            )
            names = (
                [appid_mod.strip_desktop(d) for d in desktop_ids]
                + exec_names
                + ([main_prog] if main_prog else [])
            )
            # the pname is a signal of its own (appid.SIGNALS)
            program_names = (
                exec_names + [b.name for b in g.bins] + ([main_prog] if main_prog else [])
            )
            g.res = appid_mod.resolve(
                self.db,
                override_id=ov_id,
                metainfo_cands=mi_cands,
                desktop_ids=desktop_ids,
                alias_keys=alias_keys,
                heuristic_names=names,
                homepage=self.pkg.get("homepage") if SELF in g.owners else None,
                pname=pname,
                program_names=program_names,
                adopt=not g.launcher_default,
            )
            for c in g.res.get("refusedOwnIds", []):
                log(
                    f"warning: {self.pkg['name']}: not using its own ID {c} as app ID"
                    f" ({appid_mod.own_id_refusal(self.db, c)}, using {g.res['appId']}):"
                    f" an app that registers {c} on D-Bus cannot start. Set"
                    " apps.<name>.appId to choose one"
                )
        g.app_id = g.res["appId"]

    def merge_same_appid(self):
        by = {}
        merged = []
        for g in self.groups:
            if g.passthrough or g.app_id is None:
                merged.append(g)
            elif g.app_id in by:
                h = by[g.app_id]
                h.owners |= g.owners
                for attr in (
                    "desktops",
                    "autostart",
                    "services",
                    "units",
                    "launchfiles",
                    "bins",
                    "metainfo",
                ):
                    getattr(h, attr).extend(getattr(g, attr))
                for it in g.desktops + g.autostart + g.services + g.units + g.launchfiles + g.bins:
                    it.group = h
            else:
                by[g.app_id] = g
                merged.append(g)
        self.groups = merged

    def other_bubblewrap(self, g):
        """Evidence that every launcher entry of the group starts another
        tool's bubblewrap sandbox (bwrap_launcher), or []. FHS packages are
        never concerned: FHS mode runs their root in flatnix's sandbox."""
        if self.fhs_env or self.fhs_disabled:
            return []
        entries = [it for it in g.desktops + g.autostart if it.qualifies and it.exec_path]
        out = []
        for it in entries:
            why = bwrap_launcher(it.exec_path)
            if not why:
                return []
            out.append(f"{it.desktop_id}: {why}")
        return out

    def check_group_policy(self, g):
        if g.passthrough:
            return
        for _key, ent in self.override_entries(g):
            if ent.get("enable") is False:
                g.passthrough = "disabled"
                return
        # security-tradeoffs.md 7.3: the signal comes from the package's own
        # files, so it never takes the app out of flatnix's sandbox; only
        # the configuration does (apps.<name>.enable = false, above). The
        # report names it, and the build says why the app may not start
        # (below, once no later rule passes the group through).
        g.other_bwrap = self.other_bubblewrap(g)
        if not g.res["matched"] and g.res["method"] != "override" and self.policy == "unsandboxed":
            g.passthrough = "unmatched"
            return
        g.inner = self.inner_sandbox_policy(g)
        if g.inner and g.inner[3] == "unsandboxed-app":
            g.passthrough = "chromium-own-sandbox"
            return
        if g.other_bwrap:
            log(
                "warning: {}: starts another tool's bubblewrap sandbox ({}). Sandboxed by"
                " flatnix, where that bubblewrap cannot start: install the plain package,"
                " or set apps.<name>.enable = false (security-tradeoffs.md 7.3)".format(
                    g.app_id, "; ".join(g.other_bwrap)
                )
            )
        g.gecko = self.is_gecko(g)
        g.userns = self.option(g, "allowUserNamespaces")
        if g.userns and g.inner and g.inner[3] == "zypak":
            # zypak's sub-sandboxes join the app's pid namespace (Spawn
            # EXPOSE_PIDS), which needs user namespaces disabled in the
            # app's own one: flatnix-spawn would refuse every request
            raise BuildError(
                f'{g.app_id}: allowUserNamespaces and chromiumSandbox = "zypak" exclude each'
                " other (zypak's sub-sandboxes join the app's namespaces, which then allow"
                " user namespaces). Remove allowUserNamespaces, or set"
                ' apps.<name>.chromiumSandbox = "disabled"'
            )

    @staticmethod
    def sound_server_fs(path):
        """Whether a granted filesystem path (no suffix) reaches the session's
        sound server past the playback-only socket: `host` and `host-root`
        (the runtime directory under /run/host/root), the runtime directory
        itself (`xdg-run`, `/run/user/<uid>`, and `/run` or `/run/user`
        above it), PipeWire's sockets (`pipewire-*`), the PulseAudio
        directory and the playback-only server's directory in it, and
        `/run/pulse` (a system-wide PulseAudio). Other paths under the
        runtime directory or `/run` do not count."""
        if path in ("host", "host-root"):
            return True
        if path == "/var/run" or path.startswith("/var/run/"):
            path = path[len("/var") :]
        m = re.fullmatch(r"(?:xdg-run|/run/user/[0-9]+)(?:/(.*))?", path)
        if m:
            rest = (m.group(1) or "").rstrip("/")
            return not rest or (
                re.fullmatch(r"pipewire-[^/]*|pulse(?:/.*)?|flatnix-pulse-playback(?:/.*)?", rest)
                is not None
            )
        p = path.rstrip("/")
        return p in ("/run", "/run/user") or p == "/run/pulse" or p.startswith("/run/pulse/")

    def limits(self, g):
        """`apps.<name>.limits` as the profile's `options.limits` (fields in
        application order: app ID entry, then package name entry, a later
        one wins), memoryMax in bytes; {} when none is set."""
        out = {}
        for key, ent in self.override_entries(g):
            for field, v in (ent.get("limits") or {}).items():
                if v is None:
                    continue
                where = self.option_name(key, f"limits.{field}")
                out[field] = parse_limit(field, v, where)
        return out

    # Sockets of services that may identify a directly connected client by
    # /proc/<pid>/root/.flatpak-info, at their default names: PipeWire and
    # its PulseAudio server in the user runtime directory (Wayland sockets,
    # wayland-*, are matched by pattern), and a system-wide PulseAudio
    # under /run. A path relative to the directory counts when it is one of
    # them or a parent directory of one.
    _IDENTITY_RUNTIME_SOCKETS = ("pipewire-0", "pipewire-0-manager", "pulse/native")
    _IDENTITY_RUN_SOCKETS = ("pulse/native",)

    @staticmethod
    def _holds_socket(rest, sockets):
        return any(rest == s or s.startswith(rest + "/") for s in sockets)

    @classmethod
    def _identity_fs(cls, path):
        """Whether a granted filesystem path (no suffix) is, or contains, one
        of those sockets: `host` and `host-root` (whose bind of `/` under
        `/run/host/root` carries the runtime directory along), the runtime
        directory itself (`xdg-run`, `/run/user/<uid>`, and `/run` or
        `/run/user` above it), a PipeWire, PulseAudio or Wayland socket in it
        or a directory on the way there, and `/run/pulse[/native]`. Other
        paths under the runtime directory or `/run` (`/run/udev`,
        `xdg-run/gvfsd`, the speech-dispatcher socket, ...) hold no such
        socket and do not count."""
        if path in ("host", "host-root"):
            return True
        if path == "/var/run" or path.startswith("/var/run/"):
            path = path[len("/var") :]
        m = re.fullmatch(r"(?:xdg-run|/run/user/[0-9]+)(?:/(.*))?", path)
        if m:
            rest = (m.group(1) or "").rstrip("/")
            return (
                not rest
                # a compositor socket granted as a path: reached without the
                # security context, whatever waylandSecurityContext says
                or re.fullmatch(r"wayland-[^/]*", rest) is not None
                or cls._holds_socket(rest, cls._IDENTITY_RUNTIME_SOCKETS)
            )
        if path.rstrip("/") in ("/run", "/run/user"):
            return True
        if path.startswith("/run/"):
            return cls._holds_socket(path[len("/run/") :].rstrip("/"), cls._IDENTITY_RUN_SOCKETS)
        return False

    @staticmethod
    def secret_service(g):
        """The group's grants of the Secret Service and KWallet
        (context.secret_service_grants), from the final context."""
        ctx = getattr(g, "ctx", None)
        return secret_service_grants(ctx.session_bus) if ctx is not None else []

    @classmethod
    def userns_identity_grants(cls, profile, wayland_security_context=None):
        """Grants of a profile through which the app connects directly to a
        host service that may identify its clients by
        `/proc/<pid>/root/.flatpak-info` (docs/apps.md, "Firefox-based
        browsers"):
        the `pulseaudio` socket, the `wayland` socket unless
        `waylandSecurityContext` is "require" (the launcher then never
        passes the plain compositor socket), and granted filesystems that
        `_identity_fs` accepts. `wayland_security_context`: that option's
        value when the profile has no `options` (classify runs); else the
        profile's own. With user namespaces a process can chroot to a root
        without that file, or with a forged one. Generic: from the profile,
        not from the app; a socket the host moved to a non-default name
        (PULSE_SERVER, PIPEWIRE_REMOTE, a WAYLAND_DISPLAY not named
        wayland-*) is not recognised as a path grant."""
        profile = profile or {}
        ctx = profile.get("permissions", {}).get("context", {})
        mode = (profile.get("options") or {}).get("waylandSecurityContext")
        if mode is None:
            mode = wayland_security_context
        out = []
        for s in ctx.get("sockets") or []:
            if s == "pulseaudio" or (s == "wayland" and mode != "require"):
                out.append(s)
        for fs in ctx.get("filesystems") or []:
            if fs.startswith("!"):
                continue
            path = re.sub(r":(ro|rw|create)$", "", fs)
            if cls._identity_fs(path):
                out.append(fs)
        return out

    # -- permissions -------------------------------------------------------

    def build_permissions(self, g):
        dropped = g.dropped
        entries = self.override_entries(g)
        # apps.<name>.audio (docs/configuration.md, "Audio: playback only")
        g.audio = self.option(g, "audio")
        replace = any(e.get("replacePermissions") for _k, e in entries)
        dconf = {}
        flathub_broad = set()
        flathub_kept = []
        # (layer, its own multiarch setting): who turned the multiarch
        # seccomp filter on, for the report (multiarch_granted_by)
        multiarch = []
        # what each layer itself set (permissionOrigins: the profile's
        # match.layerGrants, read by `flatnix permissions`)
        g.layer_grants = []

        def record(name, layer_ctx, **extra):
            g.layer_grants.append(
                {"layer": name, "permissions": layer_ctx.profile_permissions(), **extra}
            )

        if replace:
            ctx = Context()
            source, layers = "empty", ["empty"]
        elif g.res["matched"]:
            entry = entry_for_arch(self.db.entry(g.app_id), self.db.arch)
            ctx = flathub_base_context(entry, dropped)
            source, layers = "flathub", ["flathub:" + g.app_id]
            multiarch.append(("flathub:" + g.app_id, multiarch_layer(ctx)))
            flathub_broad = {k for k, m in ctx.filesystems.items() if m != MODE_NONE} & set(
                BROAD_FILESYSTEMS
            )
            flathub_kept = escape_grants_kept(ctx, g.app_id)
        else:
            ctx = strict_context()
            source, layers = "strict", ["strict"]
        record(layers[0], ctx)
        if g.res["matched"]:
            entry = entry_for_arch(self.db.entry(g.app_id), self.db.arch)
            dconf = {k: v for k, v in (entry.get("dconf") or {}).items() if isinstance(v, str)}
        nix_ov = self.nix_overrides.get(g.app_id)
        if nix_ov:
            try:
                layer = parse_finish_args(nix_ov)
                ctx.merge(layer)
            except ContextError as e:
                raise BuildError(f"lib/data/nix-overrides.json[{g.app_id}]: {e}") from e
            layers.append("nix-overrides:" + g.app_id)
            record(layers[-1], layer)
            multiarch.append(("nix-overrides:" + g.app_id, multiarch_layer(layer)))
        for v in (g.res or {}).get("ownIdVariants") or []:
            # the package's own ID in another case (appid.own_id_variants):
            # part of the app's identity, like the implicit --own=<appId>.*
            layer = parse_finish_args([f"--own-name={v}.*"])
            ctx.merge(layer)
            layers.append("nix-own-id:" + v)
            record(layers[-1], layer)
        # docs/security-tradeoffs.md 4.11: before narrowing and the user's
        # layers, after every layer that the claimed identity brings
        identity_withheld = []
        if source == "flathub" and not g.res.get("confirmed"):
            layer, identity_withheld = unconfirmed_id_layer(ctx)
            if layer is not None:
                ctx.merge(layer)
                layers.append(UNCONFIRMED_ID_LAYER)
                record(layers[-1], layer)
        if self.is_fhs_group(g) and self.fhs_env.get("multiArch"):
            # i386 programs of the FHS root (and its 32-bit ldconfig) need
            # the multiarch seccomp filter (seccomp/README.md)
            layer = parse_finish_args(FHS_MULTIARCH_ARGS)
            ctx.merge(layer)
            layers.append(FHS_MULTIARCH_LAYER)
            record(layers[-1], layer)
            multiarch.append((FHS_MULTIARCH_LAYER, multiarch_layer(layer)))
        # strictness = "narrowed" (docs/security-tradeoffs.md 4.14): after
        # the generated layers that widen, before the user's apps.<name>
        # layers, so that a grant the user adds is never narrowed
        if source == "flathub":
            layer = self.apply_narrowing(g, ctx, entries, layers, flathub_broad)
            if layer is not None:
                record(layers[-1], layer)
        g.extra_args = []
        g.wrapper = []
        kind, why, helper, mode = g.inner or (None, None, None, None)
        if mode == "zypak":
            # docs/spawn.md 6.2: zypak in front of the group's own programs;
            # no ELECTRON_DISABLE_SANDBOX / --no-sandbox
            g.wrapper = [self.zypak()["launch"]]
            layer = Context()
            if helper and helper != ZYPAK_DEFAULT_HELPER and HELPER_NAME_RE.match(helper):
                layer = parse_finish_args([f"--env=ZYPAK_SANDBOX_FILENAME={helper}"])
                ctx.merge(layer)
            layers.append("nix-zypak:" + why)
            record(layers[-1], layer)
        elif kind == "electron":
            layer = parse_finish_args(ELECTRON_NO_SANDBOX_ARGS)
            ctx.merge(layer)
            layers.append("nix-electron:" + why)
            record(layers[-1], layer)
        elif kind == "chromium":
            g.extra_args = list(CHROMIUM_NO_SANDBOX_ARGS)
            layers.append("nix-chromium:" + why)
        withheld = []
        if g.userns and not g.passthrough:
            # docs/apps.md, "Firefox-based browsers": with chroot the app could
            # hide or forge its identity towards PipeWire; any mode counts,
            # since a read-only bind does not stop connect(). After every
            # generated layer, before the user's apps.<name> layers
            withheld = sorted(
                fs
                for fs, m in ctx.filesystems.items()
                if m != MODE_NONE and USERNS_PIPEWIRE_SOCKET_RE.fullmatch(fs)
            )
            if withheld:
                layer = parse_finish_args(["--nofilesystem=" + fs for fs in withheld])
                ctx.merge(layer)
                layers.append(USERNS_PIPEWIRE_LAYER)
                record(layers[-1], layer)
        # apps.<name>.audio = "playback-only" (docs/configuration.md, "Audio:
        # playback only"): the session's sound server sockets that a lower
        # layer grants; any mode counts (connect() works through a read-only
        # bind). After every generated layer, before the user's apps.<name>
        # layers; a grant they add is a build error below
        audio_withheld = []
        if g.audio == "playback-only" and not g.passthrough:
            audio_withheld = sorted(
                fs
                for fs, m in ctx.filesystems.items()
                if m != MODE_NONE and AUDIO_PLAYBACK_SOCKET_RE.fullmatch(fs)
            )
            if audio_withheld:
                layer = parse_finish_args(["--nofilesystem=" + fs for fs in audio_withheld])
                ctx.merge(layer)
                layers.append(AUDIO_PLAYBACK_LAYER)
                record(layers[-1], layer)
        extra_binds = []
        passthrough_env = []
        # writable home grants the apps.<name> entries add: filesystem ->
        # the option that added it first; rw extraBinds of home paths
        user_home = {}
        user_home_binds = []
        # runtime-directory grants (sockets of host services) the entries
        # add, read-only ones included
        runtime_dir = {}
        runtime_dir_binds = []
        for key, ent in entries:
            perms = ent.get("permissions") or []
            env = ent.get("environment") or {}
            binds_before = len(extra_binds)
            user_layer = None
            if perms or env:
                for a in perms:
                    try:
                        parse_finish_args([a])
                    except ContextError as e:
                        raise BuildError(
                            "{} ({}): invalid finish-arg {!r}: {}".format(
                                self.option_name(key, "permissions"), self.pkg["name"], a, e
                            )
                        ) from e
                args = list(perms)
                for k in sorted(env):
                    v = env[k]
                    args.append(f"--unset-env={k}" if v is None else f"--env={k}={v}")
                try:
                    layer = parse_finish_args(args)
                    ctx.merge(layer)
                except ContextError as e:
                    raise BuildError(f"{self.option_name(key)} ({self.pkg['name']}): {e}") from e
                layers.append("module:apps." + key)
                user_layer = layer
                multiarch.append((self.option_name(key, "permissions"), multiarch_layer(layer)))
                for fs in writable_home_grants(layer):
                    user_home.setdefault(fs, self.option_name(key, "permissions"))
                for fs in runtime_dir_grants(layer):
                    runtime_dir.setdefault(fs, self.option_name(key, "permissions"))
            for b in ent.get("extraBinds") or []:
                extra_binds.append(self.check_bind(key, b))
                src = extra_binds[-1]["src"]
                if extra_binds[-1]["mode"] == "rw" and (
                    src.startswith("~/") or home_filesystem(src)
                ):
                    user_home_binds.append((src, self.option_name(key, "extraBinds")))
                if extra_binds[-1]["src"].startswith("$XDG_RUNTIME_DIR"):
                    runtime_dir_binds.append(
                        (extra_binds[-1]["src"], self.option_name(key, "extraBinds"))
                    )
            for n in ent.get("envPassthrough") or []:
                if not ENV_NAME_RE.match(n):
                    raise BuildError(
                        f"{self.option_name(key, 'envPassthrough')}: invalid variable name {n!r}"
                    )
                if n not in passthrough_env:
                    passthrough_env.append(n)
            if user_layer is not None or len(extra_binds) > binds_before:
                # the entry as written (`args`: its `permissions`), so that
                # `flatnix permissions --nix` can repeat it
                rec = (user_layer or Context()).profile_permissions(
                    extra_binds=extra_binds[binds_before:]
                )
                g.layer_grants.append(
                    {
                        "layer": "module:apps." + key,
                        "option": self.option_name(key, "permissions"),
                        "args": list(perms),
                        "permissions": rec,
                    }
                )
        # X11 policy: last layer, over the user's (the profile, the report
        # and /.flatpak-info all come from this context)
        sockets_before = set(ctx.sockets.profile_list())
        self.apply_display_policy(g, ctx, entries, layers)
        if layers[-1].startswith("policy:x11="):
            # only what the policy added (fallback-x11): the grants it kept
            # stay with the layers that set them
            layer = Context()
            for s in ctx.sockets.profile_list():
                if s not in sockets_before:
                    layer.sockets.from_strv([s])
            record(layers[-1], layer)
        # report only: 32-bit programs that seccomp kills without multiarch
        g.compat_programs = self.compat_programs(g, ctx)
        # post-merge sanity (DB refusals were dropped, overrides refused at parse)
        for fs in list(ctx.filesystems):
            r = refused_filesystem_reason(fs)
            if r:
                del ctx.filesystems[fs]
                dropped.append({"kind": "filesystem", "value": fs, "reason": "refused: " + r})
        # broad grants that come from the Flathub entry and survive the
        # overrides (an override that grants one itself is the user's choice)
        g.broad_grants = broad_filesystem_grants(ctx, flathub_broad)
        # ... and every host/host-root grant, whichever layer added it: the
        # runtime directory's sockets under /run/host/root, read-only too
        # (security-tradeoffs.md 6.2)
        g.host_grants = broad_filesystem_grants(ctx, HOST_ROOT_FILESYSTEMS)
        self.check_broad_grants(g, entries)
        # the layers whose multiarch grant survives every layer
        g.multiarch_from = multiarch_granted_by(multiarch, ctx)
        # ... the sockets the nix-userns:pipewire layer withheld that no
        # apps.<name>.permissions granted again (the report's NOTE)
        g.userns_withheld = [
            fs for fs in withheld if ctx.filesystems.get(fs, MODE_NONE) == MODE_NONE
        ]
        # ... the identity-gated grants that no apps.<name>.permissions
        # granted again (the report's CHECK)
        g.identity_withheld = [x for x in identity_withheld if not still_granted(ctx, x)]
        dropped.extend(
            {
                "kind": "device" if x.startswith("--device=") else "filesystem",
                "value": x.split("=", 1)[1],
                "reason": UNCONFIRMED_ID_REASON,
            }
            for x in g.identity_withheld
        )
        dropped.extend(
            {"kind": "filesystem", "value": fs, "reason": USERNS_PIPEWIRE_REASON}
            for fs in g.userns_withheld
        )
        # apps.<name>.audio = "playback-only": no grant that reaches the
        # session's sound server may remain, whichever layer made it
        # (docs/security-tradeoffs.md 6.7)
        if g.audio == "playback-only":
            reach = sorted(
                fs
                for fs, m in ctx.filesystems.items()
                if m != MODE_NONE and self.sound_server_fs(fs)
            )
            if reach:
                raise BuildError(
                    '{}: audio = "playback-only", but these grants reach the session\'s sound'
                    " server, which records and controls every stream: {}. Remove them"
                    ' (permissions = [ "--nofilesystem=<grant>" ]), or set audio = "full"'.format(
                        g.app_id, ", ".join(reach)
                    )
                )
        dropped.extend(
            {"kind": "filesystem", "value": fs, "reason": AUDIO_PLAYBACK_REASON}
            for fs in audio_withheld
            if ctx.filesystems.get(fs, MODE_NONE) == MODE_NONE
        )
        # ... and the writable home grants the user added that are still
        # writable after every layer (docs/configuration.md, "Sharing data
        # with unsandboxed programs")
        still = writable_home_grants(ctx)
        g.user_home_grants = [
            {"grant": unparse_filesystem_flags(fs, still[fs]), "option": opt}
            for fs, opt in user_home.items()
            if fs in still
        ] + [{"grant": src, "option": opt} for src, opt in user_home_binds]
        g.escape_grants_kept = [
            unparse_filesystem_flags(fs, still[fs]) for fs in flathub_kept if fs in still
        ]
        still = runtime_dir_grants(ctx)
        g.runtime_dir_grants = [
            {"grant": unparse_filesystem_flags(fs, still[fs]), "option": opt}
            for fs, opt in runtime_dir.items()
            if fs in still
        ] + [{"grant": src, "option": opt} for src, opt in runtime_dir_binds]
        # ... and the writable grants with which the app could plant a
        # runtime override file (security-tradeoffs.md 4.7)
        g.override_dir_grants = runtime_override_dir_grants(
            ctx, [b["src"] for b in extra_binds if b["mode"] == "rw"]
        )
        return source, layers, ctx.profile_permissions(dconf, extra_binds), passthrough_env, ctx

    def file_chooser_portal(self, g):
        """(evidence, complete) for strictness = "narrowed": the chain from a
        program of the group to the first file that carries the
        FileChooser portal's client code (ExecScanner.file_chooser_portal),
        None if none does; `complete` is False when a bound cut the search
        short."""
        chain, complete = self.scanner.file_chooser_portal(
            self.group_programs(g), self.fhs_root_lib(g)
        )
        if chain is None:
            return None, complete
        return " -> ".join(comp_mod.short(p) for p in chain), complete

    def apply_narrowing(self, g, ctx, entries, layers, flathub_broad):
        """strictness = "narrowed" (docs/security-tradeoffs.md 4.14): replace
        each broad grant of the Flathub entry (`flathub_broad`) by the
        replacement the curated table (lib/data/narrowing.json) gives for
        that grant, when the app shows the rule's signal. A grant that an
        apps.<name>.acknowledgedBroadGrants lists is kept. Only removes
        access: the replacements lie inside the revoked grant, and one
        that the context already grants at least as widely is not added
        (it would lower it). A grant whose key an apps.<name>.permissions
        sets itself, granting or revoking it, is the user's and is left
        alone: a replacement here would sit under the user's setting and
        add access their result does not have. g.narrowing: None when off,
        else what was narrowed and what was kept, and why (the report's
        NOTEs). Returns the layer it merged, or None."""
        g.narrowing = None
        if self.option(g, "strictness") != "narrowed":
            return
        rules, kept_why = narrowing_mod.load()
        acked = set()
        for _key, ent in entries:
            acked.update(ent.get("acknowledgedBroadGrants") or [])
        user_set = self.user_filesystem_keys(entries)
        narrowed, kept, todo = [], [], []
        signal = False  # not searched yet
        for key in BROAD_FILESYSTEMS:
            mode = ctx.filesystems.get(key, MODE_NONE)
            if key not in flathub_broad or mode == MODE_NONE:
                continue
            grant = unparse_filesystem_flags(key, mode)
            if key in user_set:
                reason = "revoked" if user_set[key] == MODE_NONE else "granted-again"
                kept.append({"grant": grant, "reason": reason})
                continue
            if key in acked or (grant.endswith(":ro") and grant in acked):
                kept.append({"grant": grant, "reason": "acknowledged"})
                continue
            if key not in rules:
                kept.append({"grant": grant, "reason": "no-rule", "detail": kept_why.get(key, "")})
                continue
            replace, _sig = rules[key]
            if signal is False:
                signal = self.file_chooser_portal(g)
            evidence, complete = signal
            if evidence is None:
                why = "no-portal-signal" if complete else "no-portal-signal-incomplete"
                kept.append({"grant": grant, "reason": why})
                continue
            todo.append((key, mode, replace, evidence))
        added = {}
        for key, mode, replace, evidence in todo:
            reps = []
            for x in replace:
                have = max(ctx.filesystems.get(x, MODE_NONE), added.get(x, MODE_NONE))
                if mode > have:
                    # only what this adds: one the context already grants
                    # at least as widely stays as it is
                    added[x] = mode
                    reps.append(unparse_filesystem_flags(x, mode))
            narrowed.append(
                {
                    "grant": unparse_filesystem_flags(key, mode),
                    "replacement": reps,
                    "evidence": evidence,
                }
            )
        if todo:
            args = [f"--nofilesystem={k}" for k, _m, _r, _e in todo]
            args += ["--filesystem=" + unparse_filesystem_flags(x, m) for x, m in added.items()]
            layer = parse_finish_args(args)
            ctx.merge(layer)
            layers.append(narrowing_mod.LAYER)
        else:
            layer = None
        g.narrowing = {"narrowed": narrowed, "kept": kept}
        return layer

    def user_filesystem_keys(self, entries):
        """{filesystem key: mode} that the apps.<name>.permissions set, in
        layer order (the last one wins), revocations included. An entry
        that does not parse is left out here; the apps.<name> layer
        reports it."""
        out = {}
        for _key, ent in entries:
            try:
                layer = parse_finish_args(list(ent.get("permissions") or []))
            except ContextError:
                continue
            out.update(layer.filesystems)
        return out

    def check_broad_grants(self, g, entries):
        """broadGrantsCheck = "error" (docs/security-tradeoffs.md 4.2): stop
        the build for a broad Flathub grant that survived the apps.<name>
        layers (g.broad_grants) and that no apps.<name>.acknowledgedBroadGrants
        of the group lists. "home" acknowledges home in any mode, "home:ro"
        only the read-only grant. Runs after build-time app ID resolution;
        passthrough groups never get here."""
        check = self.spec.get("broadGrantsCheck", "off")
        if check not in BROAD_GRANTS_CHECKS:
            raise BuildError(
                f"broadGrantsCheck: {check!r} is not one of {', '.join(BROAD_GRANTS_CHECKS)}"
            )
        acked = set()
        for key, ent in entries:
            for a in ent.get("acknowledgedBroadGrants") or []:
                if a not in BROAD_GRANT_ACKS:
                    raise BuildError(
                        f"{self.option_name(key, 'acknowledgedBroadGrants')}: {a!r} is not a"
                        " broad filesystem"
                        f" grant (one of {', '.join(BROAD_FILESYSTEMS)}, optionally with :ro)"
                    )
                acked.add(a)
        if check == "off":
            return
        missing = [
            x
            for x in g.broad_grants
            if broad_grant_key(x) not in acked and not (x.endswith(":ro") and x in acked)
        ]
        if not missing:
            return
        # the package-name key for the package's own app (a change rebuilds
        # only this wrapper, docs/configuration.md "Per-app overrides"),
        # else the app ID, which reaches every wrapper
        key = self.group_pname(g) if SELF in g.owners else g.app_id
        attr = "apps." + nix_attr_name(key)
        renamed = (g.res or {}).get("eolRebasedFrom")
        hint = ""
        if renamed:
            hint = (
                f" The app ID was renamed from {renamed} (Flathub end-of-life rebase):"
                " apps entries keyed by the old ID no longer apply."
            )
        raise BroadGrantsError(
            "{} (package name {}, app ID {}) keeps the broad Flathub filesystem {} {},"
            ' which no acknowledgedBroadGrants lists (broadGrantsCheck = "error").{}'
            " Narrow it with {}.permissions = [ {} ]; and add back the directories the"
            ' app needs (such as "--filesystem=xdg-documents"), or accept it with'
            " {}.acknowledgedBroadGrants = [ {} ];"
            " (docs/security-tradeoffs.md 4.2)".format(
                self.pkg["name"],
                self.group_pname(g),
                g.app_id,
                "grants" if len(missing) > 1 else "grant",
                " ".join(missing),
                hint,
                attr,
                " ".join(f'"--nofilesystem={broad_grant_key(x)}"' for x in missing),
                attr,
                " ".join(f'"{broad_grant_ack(x)}"' for x in missing),
            )
        )

    def wayland_client(self, g, env=None):
        """docs/wayland-only.md 2.6: whether a program of the group can open
        a Wayland window (component.ExecScanner.wayland_window over its bins
        and the Exec targets of its entries), and the X11-only evidence:
        an X11 backend that the app's environment `env` (the context's) or
        a wrapper forces (ExecScanner.x11_forced), or that a program sets
        in its own code (ExecScanner.x11_forced_in_code), whatever that
        search found; else, only when it found none and was
        complete, whether one of them is an X11 client
        (ExecScanner.x11_client)."""
        progs = self.group_programs(g)
        chain, complete = self.scanner.wayland_window(progs, self.fhs_root_lib(g))
        name = self.program_name

        x11 = None
        forced = self.scanner.x11_forced(progs, env)
        # ... or an `env NAME=value` in front of an entry's Exec program
        for it in g.desktops + g.autostart:
            if forced is not None:
                break
            clear, assigns = it.exec_env
            if it.exec_path and assigns:
                base = {} if clear else (env or {})
                forced = self.scanner.x11_forced(
                    [it.exec_path], {**base, **assigns}, source=it.path
                )
        # ... or a program that selects Qt's xcb platform in its own code
        in_code = None if forced is not None else self.scanner.x11_forced_in_code(progs)
        if forced is not None:
            path, setter, var, value = forced
            x11 = {
                "evidence": " -> ".join(name(p) for p in path),
                # None: the app's own environment
                "program": name(setter) if setter else None,
                "setting": f"{var}={value}",
            }
        elif in_code is not None:
            path, prog, setting = in_code
            x11 = {
                "evidence": " -> ".join(name(p) for p in path),
                "program": name(prog),
                "setting": setting,
                "inCode": True,
            }
        elif chain is None and complete:
            hit = self.scanner.x11_client(progs)
            if hit is not None:
                x11 = {
                    "evidence": " -> ".join(name(p) for p in hit[0]),
                    "program": name(hit[0][-1]),
                    "symbol": hit[1],
                }
        return {
            "found": chain is not None,
            "evidence": " -> ".join(comp_mod.short(p) for p in chain) if chain else None,
            "programs": [name(p) for p in progs],
            "complete": complete,
            # X11-only evidence (kept only with it): None when not searched
            # or nothing found
            "x11": x11,
        }

    def group_programs(self, g):
        """The programs a group starts: its bins and the Exec targets of its
        entries, in that order, without duplicates. In FHS mode, one of the
        package's bubblewrap scripts (it never runs in the sandbox) is the
        store programs its runScript runs inside the FHS root
        (fhs.init_programs: `runScript = "/bin/<name>"` is the program the
        root links there), or itself when none is found, so that the
        build-time detections (wayland-only.md 2.6) search what the app
        runs."""
        progs = [it.path for it in g.bins]
        progs += [it.exec_path for it in g.desktops + g.autostart if it.exec_path]
        if self.is_fhs_group(g):
            progs = self.fhs_followed(progs)[0]
        return list(dict.fromkeys(progs))

    def fhs_followed(self, progs):
        """FHS mode (architecture.md 5.10): `progs` with each of the
        package's bubblewrap scripts replaced by the store programs its
        runScript runs inside the FHS root (fhs.init_programs), or kept
        when none is found; and the store roots of the programs put in
        their place. Callers apply it to the package's own programs in FHS
        mode only (group_programs, group_engine, component_signals)."""
        fhs = getattr(self, "fhs_programs", {})
        out, roots = [], []
        for p in progs:
            ran = fhs.get(realpath(p))
            out += ran or [p]
            roots += [store_root(q) for q in ran or ()]
        return out, [r for r in dict.fromkeys(roots) if r]

    def program_name(self, p):
        """A store path for the report: relative to the package when it is
        one of the package's outputs, else <name>/<path>."""
        root = store_root(p)
        return shown(p[len(root) + 1 :]) if root in self.self_roots else comp_mod.short(p)

    def compat_programs(self, g, ctx):
        """docs/security-tradeoffs.md 1.3: the dynamically linked 32-bit
        programs among what a group runs (ExecScanner.compat_programs) when
        its final features (after the user's overrides) have no
        unconditional multiarch grant, for the report's CHECK: without the
        multiarch seccomp filter, seccomp kills them. {"programs": [names],
        "cut": bool}, plus "onlyIf": [conditions] when multiarch is granted
        only under conditions (`--allow-if`; where they are false at run
        time, the filter is off), or None when not searched (multiarch
        granted; groups of a multi-arch FHS root, which get the filter with
        the root; no 32-bit machine for the profile's arch). A single-arch
        FHS root has no 32-bit loader in /lib, but a program whose loader
        is a store path starts there too, so it is searched. Report only:
        permissions never change."""
        machine = comp_mod.COMPAT_MACHINE.get(self.arch)
        if machine is None or (self.is_fhs_group(g) and self.fhs_env.get("multiArch")):
            return None
        feats = ctx.features.profile_list()
        if "multiarch" in feats:
            return None
        conds = sorted(f[len("if:multiarch:") :] for f in feats if f.startswith("if:multiarch:"))
        found, cut = self.scanner.compat_programs(self.group_programs(g), machine)
        names = [self.program_name(p) for p in found]
        if names:
            what = f"with multiarch only if {', '.join(conds)}" if conds else "without multiarch"
            log(
                f"note: {g.app_id}: 32-bit programs {what}: {', '.join(names)}"
                f"{', ...' if cut else ''}, seccomp kills them (Bad system call)"
                f"{' where multiarch is off' if conds else ''}"
            )
        out = {"programs": names, "cut": cut}
        if conds:
            out["onlyIf"] = conds
        return out

    def apply_display_policy(self, g, ctx, entries, layers):
        """docs/wayland-only.md 2: the X11 policy layer. It only rewrites
        the app's own X11 grants; it never adds `wayland` or per-toolkit
        settings (docs/wayland-only.md 0). Under a `wayland-preferred` that
        no `apps.<name>.x11` sets, an app keeps its X11 only on positive
        evidence (2.6): no program of it can open a Wayland window (a
        complete search) and one of them is an X11 client; its profile then
        gets `flatpak`. So does an app whose wrapper forces an X11 backend
        (`SDL_VIDEODRIVER=x11`), whatever Wayland code it carries. With
        `fhs.x11 = "declared"` an FHS-mode group keeps its declared X11
        without the detection (action `kept-fhs-declared`). Every other
        case loses X11 as without the detection (fail-closed)."""
        mode = self.option(g, "x11")
        g.landlock = self.option(g, "landlock")
        user_x11 = False
        for _k, ent in entries:
            for a in ent.get("permissions") or []:
                if a in ("--socket=x11", "--socket=fallback-x11") or a.startswith(
                    "--socket-if=x11:"
                ):
                    user_x11 = True
        policy, client, kept = mode, None, None
        if (
            mode == "wayland-preferred"
            and not any(ent.get("x11") is not None for _k, ent in entries)
            and x11_fallback_applies(ctx)
        ):
            if self.fhs_x11_declared(g):
                # fhs.x11 = "declared" (security-tradeoffs.md 2.4): an FHS
                # app keeps the X11 it declares, without the detection
                policy, kept = "flatpak", "kept-fhs-declared"
            else:
                client = self.wayland_client(g, ctx.env)
                if client["x11"] is not None:
                    # X11 as declared, also at launch
                    policy, kept = "flatpak", "kept-x11-client"
        action = apply_x11_policy(ctx, policy)
        if kept is not None:
            action = kept
        if action in ("fallback", "denied") or (mode == "deny" and action == "no-display"):
            layers.append(f"policy:x11={mode}")
        _wayland, x11, fallback = x11_grants(ctx)
        # the network at some launch: a `--share-if=network:<cond>` whose
        # condition can hold counts too (report only, never a grant)
        network = ctx.shares.may_allow("network")
        x11_kept = x11 == "always" and not fallback
        withheld_net = policy != "flatpak" and network and not x11_kept
        g.x11 = {
            "mode": mode,
            # the policy the profile carries (options.x11)
            "effective": policy,
            "action": action,
            "userGranted": user_x11 and action in ("fallback", "denied"),
            # the app shares the host network: with landlock = off nothing
            # keeps it off the host's abstract unix sockets
            "network": network,
            # X11 reachable on a Wayland session together with the host
            # network: the launcher then scopes signals only (wayland-only.md 3.3)
            "withNetwork": x11_kept and network,
            # the policy withholds X11 (at least on a Wayland session) from an
            # app with the host network: only Landlock's abstract-socket scope
            # keeps it off the X server's @/tmp/.X11-unix/X<n> (3.3)
            "withheldWithNetwork": withheld_net,
            # ... and nothing keeps it off an X server that listens on TCP
            # (`-listen tcp`, `ssh -X` forwarding on localhost:60<n>): with
            # the home directory it can also read the X authority cookie
            # (wayland-only.md 8, "TCP X displays")
            "tcpWithHome": withheld_net
            and bool(broad_filesystem_grants(ctx, X11_COOKIE_FILESYSTEMS)),
        }
        if client is not None:
            g.x11["detection"] = client

    def group_engine(self, g):
        """The browser engine the group's programs run (engine.py, cached):
        its executables and the Exec targets of its entries, through their
        wrapper chains, then the large programs of its own outputs. In FHS
        mode a bubblewrap script (it never runs in the sandbox) is the
        programs its runScript runs, as in group_programs, and the packages
        those programs are in count as the group's own outputs for the
        large-program fallback (docs/spawn.md 6.5): `runScript =
        "/bin/<name>"` of a vendor build is a script of the vendor package
        that starts its host by a relative path."""
        if g.engine is False:
            progs = [it.real for it in g.bins]
            progs += [it.exec_path for it in g.desktops if it.exec_path]
            roots = self.owner_paths(g)
            if self.is_fhs_group(g):
                progs, ran = self.fhs_followed(progs)
                roots = roots + [r for r in ran if r not in roots]
            progs = list(dict.fromkeys(progs))
            g.engine = engine_mod.detect(progs, roots, self.scanner)
        return g.engine

    def engine_evidence(self, g):
        e = self.group_engine(g)
        if e is None:
            return None
        sig = {
            "chromium": "Chromium setuid-sandbox host",
            "electron": "Chromium setuid-sandbox host with ELECTRON_DISABLE_SANDBOX",
            "gecko": "Gecko XRE_GetBootstrap",
        }[e.kind]
        own = set(self.owner_paths(g))
        text = f"{sig} in {comp_mod.chain_text(e.chain, own)}"
        if e.helper:
            text += f". Setuid helper {comp_mod.chain_text([e.helper], own)}"
        return text

    def inner_sandbox_kind(self, g):
        """(kind, reason, helper) when the group is a Chromium-family browser
        (kind "chromium") or an Electron app (kind "electron"), else
        (None, None, None). docs/spawn.md 6.5. `helper` is the file name of
        the setuid helper found, if any. Reason "base": the Flathub base
        app; "program": the engine signatures in its programs."""
        e = self.group_engine(g)
        helper = os.path.basename(e.helper) if e and e.helper else None
        if g.res and g.res["matched"]:
            base = entry_for_arch(self.db.entry(g.app_id), self.db.arch).get("base") or ""
            if base.startswith(ELECTRON_BASE_PREFIX):
                return "electron", "base", helper
            if base.startswith(CHROMIUM_BASE_PREFIX):
                return "chromium", "base", helper
        if e and e.kind in ("chromium", "electron"):
            return e.kind, "program", helper
        return None, None, None

    def inner_sandbox_policy(self, g):
        """(kind, reason, helper, mode) for Chromium/Electron groups, else
        None. mode: apps.<key>.chromiumSandbox, the pname-keyed entry
        winning over the appId-keyed one (architecture.md 5.9), else
        spec.chromiumSandbox.{browsers,electron}."""
        kind, why, helper = self.inner_sandbox_kind(g)
        if kind is None:
            return None
        mode = None
        for key, ent in reversed(self.override_entries(g)):
            v = ent.get("chromiumSandbox")
            if v is not None:
                if v not in CHROMIUM_SANDBOX_MODES:
                    raise BuildError(
                        f"{self.option_name(key, 'chromiumSandbox')}: invalid value {v!r}"
                    )
                mode = v
                break
        if mode is None:
            cs = dict(CHROMIUM_SANDBOX_DEFAULTS)
            cs.update({k: v for k, v in (self.spec.get("chromiumSandbox") or {}).items() if v})
            mode = cs["browsers" if kind == "chromium" else "electron"]
            if mode not in CHROMIUM_SANDBOX_MODES:
                raise BuildError(f"chromiumSandbox: invalid value {mode!r}")
        if mode == "zypak" and self.mode != "classify":
            self.zypak()  # fails the build early without the package
        return kind, why, helper, mode

    def zypak(self):
        z = self.spec.get("zypak") or {}
        if not z.get("package") or not z.get("launch"):
            raise BuildError(
                'chromiumSandbox = "zypak" but the spec has no zypak package'
                " (it needs Spawn: security.flatnix.spawn.available)"
            )
        return z

    def is_gecko(self, g):
        e = self.group_engine(g)
        return e is not None and e.kind == "gecko"

    BIND_RE = re.compile(r"^(/|~/|\$XDG_RUNTIME_DIR/)[^\x00\n]*\Z")
    # compared after canonicalization (canonical_bind_path). The launcher
    # refuses the same destinations (check_extra_bind in
    # launcher/src/run/mod.rs, tests/fixtures/bind-destinations.json)
    FORBIDDEN_DEST = [
        "/",
        "/.flatpak-info",
        "/proc",
        "/run",
        "/run/user",
        "/run/flatpak",
        "/run/host",
        "/nix",
        "/nix/store",
        "/var",
        "$XDG_RUNTIME_DIR",
        "$XDG_RUNTIME_DIR/.flatpak",
        "$XDG_RUNTIME_DIR/.flatpak-helper",
        "$XDG_RUNTIME_DIR/.dbus-proxy",
        "$XDG_RUNTIME_DIR/.flatnix",
        "$XDG_RUNTIME_DIR/flatpak-info",
    ]
    FORBIDDEN_DEST_PREFIX = [
        "/.flatpak-info",
        "/proc",
        "/run/flatpak",
        "/run/host",
        "/nix/store",
        "$XDG_RUNTIME_DIR/.flatpak",
        "$XDG_RUNTIME_DIR/.flatpak-helper",
        "$XDG_RUNTIME_DIR/.dbus-proxy",
        "$XDG_RUNTIME_DIR/.flatnix",
    ]
    # refused anywhere in a path, not only in the runtime directory: a common
    # name such as `doc` in that list would refuse far more here
    RESERVED_COMPONENTS = REFUSED_RUNTIME_SUBDIRS
    # sources that hold every user's runtime directory, with its .flatpak
    # and .dbus-proxy directories, which a bind does not mask (--filesystem
    # refuses /run and /run/user; host binds / with them masked)
    FORBIDDEN_SRC = ("/", "/run", "/run/user")

    @staticmethod
    def canonical_bind_path(p):
        """'~/x', '$XDG_RUNTIME_DIR/x' or an absolute path, with '//' and
        '/./' collapsed, /var/run mapped to /run and /run/user/<n> mapped to
        $XDG_RUNTIME_DIR, so that the reserved-destination check cannot be
        bypassed by spelling."""
        for pre in ("~/", "$XDG_RUNTIME_DIR/"):
            if p.startswith(pre):
                rest = canonical_host_path("/" + p[len(pre) :])
                return pre[:-1] + ("" if rest == "/" else rest)
        p = canonical_host_path(p)
        m = re.match(r"^/run/user/[0-9]+(/.*)?\Z", p)
        if m:
            return "$XDG_RUNTIME_DIR" + (m.group(1) or "")
        return p

    def check_bind(self, key, b):
        src = b.get("src")
        dest = b.get("dest") or src
        mode = b.get("mode") or "ro"
        where = "{} ({})".format(self.option_name(key, "extraBinds"), self.pkg["name"])
        if (
            not isinstance(src, str)
            or not isinstance(dest, str)
            or not self.BIND_RE.match(src)
            or not self.BIND_RE.match(dest)
        ):
            raise BuildError(f"{where}: src/dest must start with /, ~/ or $XDG_RUNTIME_DIR/: {b!r}")
        if mode not in ("ro", "rw", "dev"):
            raise BuildError(f"{where}: mode must be ro, rw or dev")
        if ".." in dest.split("/") or ".." in src.split("/"):
            raise BuildError(f"{where}: '..' is not allowed")
        norm = self.canonical_bind_path(dest)
        nsrc = self.canonical_bind_path(src)
        if norm in self.FORBIDDEN_DEST:
            raise BuildError(f"{where}: destination {dest} is forbidden")
        if nsrc in self.FORBIDDEN_SRC:
            raise BuildError(
                f"{where}: source {src} holds the runtime directory's .flatpak and"
                " .dbus-proxy directories. Bind the directories the app needs"
            )
        for f in self.FORBIDDEN_DEST_PREFIX:
            if norm == f or norm.startswith(f + "/"):
                if f == "/nix/store" and mode == "ro" and nsrc == norm and store_root(norm):
                    continue
                raise BuildError(f"{where}: destination {dest} is forbidden")
        for comp in self.RESERVED_COMPONENTS:
            if comp in nsrc.split("/"):
                raise BuildError(f"{where}: source {src} is forbidden")
            if comp in norm.split("/"):
                raise BuildError(f"{where}: destination {dest} is forbidden")
        if mode == "dev" and not norm.startswith("/dev/"):
            raise BuildError(f"{where}: mode dev is only allowed for /dev/*")
        out = {"src": nsrc, "dest": norm, "mode": mode}
        if b.get("optional"):
            out["optional"] = True
        if b.get("create"):
            out["create"] = True
        return out

    # -- FHS mode ----------------------------------------------------------

    def is_fhs_group(self, g):
        return self.fhs_env is not None and SELF in g.owners

    def fhs_root_lib(self, g):
        """For a group in FHS mode, the function ExecScanner.marker_chain
        resolves a library name with when the RUNPATH does not: the store
        file the name is in the FHS root's library directories (the
        directories of its ld.so.conf, fhs_ld_so_conf, in order; followed
        inside the root, fhs.resolve_in_root), or None. None for any other
        group."""
        if not self.is_fhs_group(g):
            return None
        from . import fhs as fhs_mod

        rootfs = self.fhs_env["rootfs"]
        dirs = fhs_ld_so_conf(self.fhs_env)
        cache = self.__dict__.setdefault("_fhs_root_libs", {})

        def lookup(name):
            if name not in cache:
                cands = [name] if name.startswith("/") else [f"{d}/{name}" for d in dirs]
                if "/" in name and not name.startswith("/"):
                    cands = []
                cache[name] = next(
                    (r for r in (fhs_mod.resolve_in_root(rootfs, c) for c in cands) if r), None
                )
            return cache[name]

        return lookup

    def fhs_x11_declared(self, g):
        """fhs.x11 = "declared" applies to the group: it runs in FHS mode
        (docs/security-tradeoffs.md 2.4)."""
        return self.is_fhs_group(g) and self.fhs_env.get("x11", FHS_X11_DEFAULT) == "declared"

    def fhs_glibc_etc(self, rootfs, closure):
        """<loader store path>/etc of the dynamic loaders the FHS root's
        libraries name: the PT_INTERP of every ELF file in the root's
        ld.so.conf directories (glibc's libc.so.6 names its own ld.so, 64-
        and 32-bit). That ld.so reads <its store path>/etc/ld.so.cache
        (nixpkgs' glibc), where nixpkgs' FHS bwrap links the root's cache.
        Found from the files, not from store names (no per-package
        knowledge, docs/cli-sandbox.md 2)."""
        closure = set(closure)
        roots = set()
        budget = FHS_INTERP_SCAN_MAX
        seen = set()
        for d in fhs_ld_so_conf(self.fhs_env):
            top = realpath(rootfs + d)
            # the root's aliases (lib -> /usr/lib) are absolute links inside
            # the root: they resolve outside the store (and name directories
            # scanned anyway). A directory linked into the store (buildEnv
            # links a directory only one package provides) is scanned.
            if not store_root(top) or top in seen or not os.path.isdir(top):
                continue
            seen.add(top)
            for name in sorted(os.listdir(top)):
                if budget <= 0:
                    break
                real = realpath(os.path.join(top, name))
                if not store_root(real) or not os.path.isfile(real):
                    continue
                budget -= 1
                interp = comp_mod.elf_interp(real)
                # a non-store interpreter (/lib/ld-linux.so.2) is one of the
                # root's own loader links, whose libc is in these directories
                if interp and store_root(interp):
                    root = store_root(realpath(interp))
                    if root in closure:
                        roots.add(root)
        if budget <= 0:
            log(f"FHS root {rootfs}: PT_INTERP scan stopped after {FHS_INTERP_SCAN_MAX} files")
        out = []
        for r in sorted(roots):
            etc = os.path.join(r, "etc")
            if os.path.isdir(etc) and not os.path.islink(etc):
                out.append(etc)
        if not out:
            log(
                f"warning: FHS root {rootfs}: no library names a store loader with an"
                " etc/ directory. Its programs get no ld.so.cache (fhs.glibcEtc is empty)"
            )
        return out

    def fhs_dropped(self):
        """extraBwrapArgs / extraPreBwrapCmds of the package: never applied
        (architecture.md 5.10). Returns (entries, needs_check)."""
        fe = self.fhs_env
        out = []
        check = False
        for a in fe.get("extraBwrapArgs") or []:
            # no entry is treated as known or harmless: which options a
            # package sets is package knowledge (no per-tool tables,
            # docs/cli-sandbox.md 2), so every one is listed and makes the
            # report say CHECK
            norm = " ".join(a.split())
            check = True
            out.append(
                f"extraBwrapArgs {norm}: not applied: a package does not pick its own"
                " sandbox grants. Use apps.<name>.extraBinds or permissions"
            )
        if (fe.get("extraPreBwrapCmds") or "").strip():
            check = True
            out.append("extraPreBwrapCmds: not run (host commands outside the sandbox)")
        return out, check

    @staticmethod
    def fhs_multiarch_filter(profile):
        """True when FHS mode's multiarch grant is in effect after the user's
        overrides: the root's metadata, not the user, turned on the multiarch
        seccomp filter, which (as in Flatpak) also stops filtering socket
        families (seccomp/README.md). The report says CHECK."""
        layers = (profile.get("match") or {}).get("layers") or []
        feats = ((profile.get("permissions") or {}).get("context") or {}).get("features") or []
        on = any(f == "multiarch" or f.startswith("if:multiarch:") for f in feats)
        return FHS_MULTIARCH_LAYER in layers and on

    def fhs_profile(self, g):
        fe = self.fhs_env
        dropped, _check = self.fhs_dropped()
        glibc_etc = self.fhs_glibc_etc(fe["rootfs"], g.store_closure)
        if len(glibc_etc) > FHS_GLIBC_ETC_MAX:
            # the launcher refuses such a profile at run time: fail the build
            raise BuildError(
                f"FHS root {fe['rootfs']}: {len(glibc_etc)} loaders found"
                f" (at most {FHS_GLIBC_ETC_MAX}): {', '.join(glibc_etc)}"
            )
        return {
            "rootfs": fe["rootfs"],
            "init": fe["init"],
            "ldSoConf": fhs_ld_so_conf(fe),
            "glibcEtc": glibc_etc,
            "launcherInits": self.fhs_launcher_inits(g),
            "multiArch": bool(fe.get("multiArch")),
            "dropped": dropped,
        }

    def fhs_launcher_inits(self, g):
        """fhs.launcherInits: {path of a bubblewrap script of the package:
        the init script that launcher becomes}. The bubblewrap scripts are
        not in the sandbox; the launcher links each path to its init, so a
        program that reaches a launcher by its path still runs it: a
        makeWrapper or makeBinaryWrapper program around a launcher execs
        `bin/.<name>-wrapped`, a link to the bubblewrap script, and other
        scripts of the package may name it too. The link points at a script
        that is already in the closure: nothing is added to the sandbox."""
        closure = set(g.store_closure)
        inits = {
            script: init
            for script, init in sorted(self.fhs_inits.items())
            if store_root(script) not in closure and store_root(init) in closure
        }
        if len(inits) > FHS_LAUNCHER_INITS_MAX:
            # the launcher refuses such a profile at run time: fail the build
            pname = self.pkg.get("pname") or parse_drv_name(self.pkg["name"])[0]
            raise BuildError(
                f"FHS mode: {self.pkg['name']}: {len(inits)} bubblewrap scripts"
                f" (at most {FHS_LAUNCHER_INITS_MAX}). Leave the package unsandboxed:"
                f' apps.{nix_attr_name(pname)}.enable = false, exclude = [ "{pname}" ],'
                " or fhs.enable = false (every FHS package)"
            )
        return inits

    # -- closure -----------------------------------------------------------

    def owner_paths(self, g):
        paths = []
        if SELF in g.owners:
            paths += [self.given[o] for o in self.oti]
        paths += sorted(o for o in g.owners if o != SELF)
        return paths

    def closure(self, roots, skip_first_hop=(), exclude=()):
        """Closure of `roots`. Direct references of `roots` listed in
        `skip_first_hop` are not followed (they are still included when
        reachable some other way); paths in `exclude` are never followed."""
        seen = set()
        stack = []
        for r in roots:
            if r not in self.graph:
                raise BuildError(f"store path {r} is not in the exported reference graph")
            seen.add(r)
            stack.extend(x for x in self.graph[r] if x not in skip_first_hop or x in roots)
        while stack:
            p = stack.pop()
            if p in seen or (p in exclude and p not in roots):
                continue
            if p not in self.graph:
                raise BuildError(f"store path {p} is not in the exported reference graph")
            seen.add(p)
            stack.extend(self.graph[p])
        return sorted(seen)

    def other_group_owners(self, g):
        """Foreign owner store paths of the other groups: an aggregate
        (symlinkJoin/buildEnv) references every member, but the group of the
        aggregate's own files must not get the other apps' closures."""
        out = set()
        for h in self.groups:
            if h is not g:
                out |= {o for o in h.owners if o not in (SELF, None)}
        return out - set(self.owner_paths(g))

    # -- writing -----------------------------------------------------------

    @staticmethod
    def profile_stem(g):
        """The file name (without .profile.json / .closure) of a group's
        profile. An app's own wrapper names it by the app ID, which the
        app index and `flatnix info <appId>` look up. A launcher entry that
        takes another app's identity (architecture.md 5.1.2) names it
        `<appId>@<desktop ID>`: the app itself, and other launcher entries
        for it, ship their own profiles, and buildEnv (Home Manager's
        home.path) refuses two files of one name. The desktop ID is unique
        in such an environment (share/applications/<id> would collide
        too); one with other characters than [A-Za-z0-9._-] gets them
        replaced and a short hash of the ID appended, and one that would make
        the file name too long is replaced by a hash."""
        if not g.launcher or g.primary is None:
            return g.app_id
        ent = g.primary.desktop_id
        if ent.endswith(".desktop"):
            ent = ent[: -len(".desktop")]
        safe = re.sub(r"[^A-Za-z0-9._-]", "_", ent).lstrip(".") or "_"
        digest = hashlib.sha256(g.primary.desktop_id.encode()).hexdigest()
        if safe != ent:
            safe += "-" + digest[:8]
        # file names are at most 255 bytes, `.profile.json` included
        if len(g.app_id) + 1 + len(safe) + len(".profile.json") > 255:
            safe = digest[:16]
        return g.app_id + "@" + safe

    def primary_output(self):
        for o in self.oti:
            for g in self.groups:
                if not g.passthrough and any(it.output == o for it in g.desktops):
                    return o
        for o in self.oti:
            for g in self.groups:
                if not g.passthrough and any(it.output == o for it in g.bins):
                    return o
        return self.oti[0]

    def build(self):
        """Compute profiles and planned writes for a 'wrapped' decision."""
        spec = self.spec
        defaults = spec["profileDefaults"]
        self.primary = self.primary_output()
        pout = (
            self.profile_dir
            or self.out.get(self.primary)
            or ("/nix/store/" + "0" * 32 + "-placeholder")
        )
        extra_roots = spec.get("closureRoots") or []
        stems = set()
        for g in self.groups:
            if g.passthrough:
                continue
            # the closure first; zypak groups include the zypak package
            fhs_roots = (
                [self.fhs_env["rootfs"], self.fhs_env["init"], self.fhs_env["launchers"]]
                if self.is_fhs_group(g)
                else []
            )
            roots = self.owner_paths(g) + extra_roots + fhs_roots
            if g.inner and g.inner[3] == "zypak":
                roots.append(self.zypak()["package"])
            skip = set(self.other_group_owners(g)) if SELF in g.owners else set()
            # the package's bubblewrap scripts (and through them bubblewrap
            # and container-init) never run in FHS mode, wherever they are
            # referenced from (another package's bin/ link, launchers.json)
            exclude = self.fhs_launchers if self.is_fhs_group(g) else set()
            g.store_closure = self.closure(roots, skip, exclude) if self.graph else []
            source, layers, perms, env_pass, ctx = self.build_permissions(g)
            g.ctx = ctx
            base = "share/flatnix/" if self.mode == "wrap" else ""
            stem = self.profile_stem(g)
            if stem in stems:
                raise BuildError(
                    f"two sandboxed groups would write the profile {stem}.profile.json"
                )
            stems.add(stem)
            g.profile_rel = base + stem + ".profile.json"
            g.closure_rel = base + stem + ".closure"
            g.profile_path = os.path.join(pout, g.profile_rel)
            closure_path = os.path.join(pout, g.closure_rel)
            closure_set = set(g.store_closure)

            path = []
            data_dirs = []
            conf_dirs = []
            fhs_group = self.is_fhs_group(g)
            if fhs_group:
                # the FHS root's /etc/profile puts /usr/bin first anyway;
                # the package's own bin/ holds only its bubblewrap script
                rootfs = self.fhs_env["rootfs"]
                for bd in ("usr/bin", "usr/sbin"):
                    if os.path.isdir(os.path.join(rootfs, bd)):
                        path.append(os.path.join(rootfs, bd))
            for p in self.owner_paths(g):
                for bd in ("bin", "sbin"):
                    if os.path.isdir(os.path.join(p, bd)) and not (
                        fhs_group and p in self.given.values()
                    ):
                        path.append(os.path.join(p, bd))
                data_dirs.append(os.path.join(p, "share"))
                conf_dirs.append(os.path.join(p, "etc/xdg"))
            path += spec.get("extraPath") or []
            g.path = path

            # bins: original path inside the group closure; in FHS mode each
            # of the package's bubblewrap scripts is replaced by its own init
            binaries = {}
            for it in g.bins:
                if fhs_group and it.real in self.fhs_inits:
                    binaries[it.name] = self.fhs_inits[it.real]
                else:
                    binaries[it.name] = self.orig_bin_path(it, closure_set)
            g.binaries = binaries

            default = self.default_command(g, path, closure_set)
            g.alias = None
            # A launcher entry does not get an app-ID alias: the target
            # package ships its own desktop file of that name (a collision
            # in buildEnv when both are installed).
            if (
                not g.launcher
                and g.primary is not None
                and g.primary.kind == "desktop"
                and g.primary.desktop_id != g.app_id + ".desktop"
                and not any(
                    it.desktop_id == g.app_id + ".desktop"
                    for it in self.items
                    if it.kind == "desktop"
                )
            ):
                g.alias = g.app_id + ".desktop"

            match = {"source": source, "method": g.res["method"]}
            if source == "flathub" or g.res["matched"]:
                match.update(self.db.provenance(g.app_id))
            if g.res.get("eolRebasedFrom"):
                match["eolRebasedFrom"] = g.res["eolRebasedFrom"]
            src = self.group_source_provenance(g)
            if src is not None:
                # meta.sourceProvenance as the package sets it (the
                # permissions manifest copies it; security-tradeoffs.md 4.13)
                match["sourceProvenance"] = src
            if g.res.get("heuristicCandidates"):
                match["heuristicCandidates"] = g.res["heuristicCandidates"]
            pkgm = {
                "name": self.pkg["name"] if SELF in g.owners else store_name(self.owner_paths(g)[0])
            }
            if SELF in g.owners:
                if self.pkg.get("pname"):
                    pkgm["pname"] = self.pkg["pname"]
                if self.pkg.get("version"):
                    pkgm["version"] = self.pkg["version"]
                pkgm["outputs"] = {o: self.given[o] for o in self.oti}
                pkgm["owner"] = self.given[self.oti[0]]
            else:
                owner = self.owner_paths(g)[0]
                pn, ver = parse_drv_name(store_name(owner))
                pkgm["pname"] = pn
                if ver:
                    pkgm["version"] = ver
                pkgm["outputs"] = {"out": owner}
                pkgm["owner"] = owner
            match["package"] = pkgm
            match["desktopFiles"] = [it.desktop_id for it in g.desktops]
            match["alias"] = g.alias
            match["layers"] = layers
            if spec.get("permissionOrigins"):
                # opt-in (docs/configuration.md, "Where a permission comes
                # from"): absent, the profile stays as it was
                match["layerGrants"] = g.layer_grants
            match["dropped"] = g.dropped  # filled further below (services/units/propagated)

            opts = dict(defaults.get("options") or {})
            for k, v in (
                ("readOnlyRoot", True),
                ("waylandSecurityContext", "auto"),
                ("systemdScope", True),
                ("documentPortal", True),
                ("a11yBus", True),
                ("hostTheming", True),
            ):
                opts.setdefault(k, v)
            opts["hostTheming"] = self.host_theming(g, opts["hostTheming"])
            # the group's effective policies (per-app keys over the globals)
            opts["x11"] = g.x11["effective"]
            opts["landlock"] = g.landlock
            # security.flatnix.dconf.enable (security-tradeoffs.md 4.17):
            # opt-in only, absent when off
            if self.dconf():
                opts["dconf"] = True
            else:
                opts.pop("dconf", None)
            self.set_profile_options(g, opts)
            limits = self.limits(g)
            if limits:
                if opts.get("systemdScope") is False:
                    raise BuildError(
                        f"{g.app_id}: apps.<name>.limits needs systemdScope = true"
                        " (the limits are properties of the app's systemd scope)"
                    )
                opts["limits"] = limits
            else:
                opts.pop("limits", None)
            # [+] opt-in only, absent for the host's namespace (docs/configuration.md,
            # "Network control"); pasta then joins the profile's tools
            tools = defaults["tools"]
            network = self.option(g, "network")
            if network != "host":
                if not spec.get("pasta"):
                    raise BuildError(f"{g.app_id}: apps.<name>.network needs pasta in the spec")
                opts["network"] = network
                tools = dict(tools, pasta=spec["pasta"])
            else:
                opts.pop("network", None)
            opts["extraEnvPassthrough"] = list(
                dict.fromkeys(list(opts.get("extraEnvPassthrough") or []) + env_pass)
            )
            spawn = self.spawn_access(g)
            if g.inner and g.inner[3] == "zypak":
                # docs/spawn.md 6.2: zypak needs sandbox-mode Spawn
                if spawn == "none" and self.spawn_access_per_app(g):
                    raise BuildError(
                        f'{g.app_id}: chromiumSandbox = "zypak" needs spawn = "sandbox"'
                        ' (or "all"), but apps.<name>.spawn is "none"'
                    )
                if spawn != "all":
                    spawn = "sandbox"
            if spawn is not None:
                opts["spawn"] = spawn
            else:
                opts.pop("spawn", None)
            g.profile = {
                "schemaVersion": 1,
                "appId": g.app_id,
                "match": match,
                "command": {
                    "default": default,
                    "path": path,
                    "xdgDataDirs": data_dirs,
                    "xdgConfigDirs": conf_dirs,
                    "binaries": binaries,
                    **({"extraArgs": g.extra_args} if g.extra_args else {}),
                    **({"wrapper": g.wrapper} if g.wrapper else {}),
                },
                "permissions": perms,
                "storeClosure": closure_path,
                "hostClosures": defaults["hostClosures"],
                "seccomp": defaults["seccomp"],
                "tools": tools,
                "fhs": dict(spec["fhs"], **(self.fhs_profile(g) if fhs_group else {})),
                "flatpakInfo": defaults["flatpakInfo"],
                "options": opts,
            }
        self.plan_rewrites()
        self.plan_propagated()

    def orig_bin_path(self, it, closure_set):
        p = it.path
        for _ in range(40):
            if not closure_set or store_root(p) in closure_set:
                return p
            if not os.path.islink(p):
                break
            t = os.readlink(p)
            p = t if t.startswith("/") else os.path.normpath(os.path.join(os.path.dirname(p), t))
        real = realpath(it.path)
        if closure_set and store_root(real) not in closure_set:
            raise BuildError(f"{it.path} resolves outside the group closure")
        return real

    def default_command(self, g, path, closure_set):
        cands = []
        for it in ([g.primary] if g.primary else []) + g.desktops + g.autostart:
            if it is None or it.kf is None:
                continue
            ex = it.kf.get("Desktop Entry", "Exec")
            if not ex:
                continue
            try:
                argv = parse_exec(ex)
            except ExecParseError:
                continue
            prog = self.resolve_prog(argv[0], g, path)
            if prog:
                cands.append([prog] + [a for a in argv[1:] if not FIELD_CODE_RE.match(a)])
        mp = self.pkg.get("mainProgram") if SELF in g.owners else None
        if mp and mp in g.binaries:
            cands.append([g.binaries[mp]])
        for name in sorted(g.binaries, key=lambda n: (n.startswith("."), n)):
            cands.append([g.binaries[name]])
        for c in cands:
            if STORE_PATH_RE.match(store_root(c[0]) or "") and (
                not closure_set or store_root(c[0]) in closure_set
            ):
                return c
        # no runnable command found: fall back to the shell (never unsandboxed)
        return [self.spec["fhs"]["binSh"]]

    def resolve_prog(self, prog, g, path):
        if prog.startswith("/"):
            return self.own_program(g, prog)
        if "/" in prog:
            return None
        if prog in getattr(g, "binaries", {}):
            return g.binaries[prog]
        for d in path:
            c = os.path.join(d, prog)
            if is_executable_file(c):
                return c
        return None

    # -- rewriting ---------------------------------------------------------

    def service_exportable(self, g, name):
        if name == g.app_id or name.startswith(g.app_id + "."):
            return True
        mpris = "org.mpris.MediaPlayer2." + g.app_id
        if name == mpris or name.startswith(mpris + "."):
            return True
        for own in g.ctx.session_owns():
            if own.endswith(".*"):
                pre = own[:-2]
                if name == pre or name.startswith(pre + "."):
                    return True
            elif own == name:
                return True
        return False

    def add_write(self, output, rel, content, mode=0o444):
        self.writes.setdefault(output, []).append((rel, content, mode))

    def add_remove(self, output, rel):
        self.removes.setdefault(output, []).append(rel)

    def wrapper_bin(self, g, output, name):
        """Absolute wrapper path of bin `name` if wrapped in `output`."""
        for it in g.bins:
            if it.name == name and it.output == output:
                return os.path.join(self.out.get(output, ""), it.rel)
        return None

    def plan_rewrites(self):
        launcher = self.launcher
        shell = self.spec["shell"]
        for g in self.groups:
            if g.passthrough:
                continue
            P = g.profile_path
            # bins
            for it in g.bins:
                orig = g.binaries[it.name]
                script = f'#!{shell}\nexec {_sq(launcher)} --profile {_sq(P)} -- {_sq(orig)} "$@"\n'
                self.add_write(it.output, it.rel, script, 0o555)
            # units first (SystemdService= depends on them)
            g.rewritten_units = set()
            for it in g.units:
                text, why = self.rewrite_unit(g, it)
                uname = it.name if it.dropin_of is None else it.dropin_of + ".d/" + it.name
                if text is None:
                    self.add_remove(it.output, it.rel)
                    g.dropped.append({"kind": "systemd-unit", "value": uname, "reason": why})
                    continue
                if text is False:
                    if self.out_place(it.output, it.rel) != self.out_place(
                        it.output, it.rel, last=False
                    ):
                        # a link to a file of the wrapper that may go away
                        self.add_write(it.output, it.rel, it.text)
                    continue
                g.rewritten_units.add(uname)
                self.add_write(it.output, it.rel, text)
            # a unit in two unit directories is named once
            g.dropped = [d for i, d in enumerate(g.dropped) if d not in g.dropped[:i]]
            # D-Bus services
            for it in g.services:
                try:
                    text, notes = exports_mod.sanitise_dbus_service(
                        self.read_export(it.path), it.name, extra_keys=("SystemdService",)
                    )
                except exports_mod.ExportError as e:
                    self._export_remove(g, it.output, it.rel, f"D-Bus service file removed: {e}")
                    g.removed_services.append(it.name)
                    continue
                kf = it.kf = KeyFile(text)
                name = kf.get("D-BUS Service", "Name")
                if not self.service_exportable(g, name):
                    log(
                        f"warning: {it.rel}: removing D-Bus service {name} (not ownable by"
                        f" {g.app_id}). If this package is a desktop service, exclude it"
                    )
                    self.add_remove(it.output, it.rel)
                    g.removed_services.append(it.name)
                    g.dropped.append(
                        {
                            "kind": "dbus-service",
                            "value": it.name,
                            "reason": f"name {name} is not {g.app_id}, {g.app_id}.*"
                            " or owned by the app",
                        }
                    )
                    continue
                raw = kf.get_raw("D-BUS Service", "Exec")
                if not raw:
                    self.add_remove(it.output, it.rel)
                    g.removed_services.append(it.name)
                    continue
                kf.set_raw(
                    "D-BUS Service",
                    "Exec",
                    f"{launcher} --profile {P} -- {self.own_exec_line(g, raw)}",
                )
                try:
                    words = parse_exec(raw)
                    it.start = words[: (env_prog_index(words) or 0) + 1]
                except ExecParseError:
                    it.start = []
                sd = kf.get("D-BUS Service", "SystemdService")
                if sd and sd not in g.rewritten_units:
                    kf.remove("D-BUS Service", "SystemdService")
                self.add_write(it.output, it.rel, kf.to_text())
                self._export_note(g, it.output, it.rel, notes)
                g.exported_services.append(it.name)
            services = self.exported_starts(g)
            # desktop files and autostart
            for it in g.desktops + g.autostart:
                try:
                    kf = self.rewrite_desktop(g, it, services)
                except (ExecParseError, BuildError, exports_mod.ExportError) as e:
                    log(f"{it.rel}: removing desktop file: {e}")
                    self.add_remove(it.output, it.rel)
                    g.dropped.append(
                        {
                            "kind": "other",
                            "value": it.rel,
                            "reason": f"desktop file removed: {e}",
                        }
                    )
                    continue
                self.add_write(it.output, it.rel, kf.to_text())
                self._export_note(g, it.output, it.rel, it.export_notes)
                if it is g.primary and g.alias:
                    alias = KeyFile(kf.to_text())
                    de = "Desktop Entry"
                    alias.set(de, "NoDisplay", "true")
                    alias.remove(de, "MimeType")
                    alias.remove(de, "DBusActivatable")
                    alias.set(de, "X-Flatpak", g.app_id)
                    self.add_write(it.output, "share/applications/" + g.alias, alias.to_text())

            self.plan_launchfiles(g)
        self.plan_exports()
        self.plan_unit_dep_links()
        self.plan_unit_dropin_aliases()
        self.plan_system_files()
        self.plan_host_loaded()
        self.plan_export_allowlist()
        self.sweep()
        self.plan_outside_links()

    def group_roots(self, g):
        roots = set(self.owner_paths(g))
        if SELF in g.owners:
            roots |= self.self_roots
        return roots

    def own_program(self, g, prog):
        """The program the sandbox runs for `prog`, the program word of an
        Exec line: a bare name of one of the group's bins is its original
        executable (`command.binaries`). In FHS mode a path whose target is
        one of the package's bubblewrap scripts (`$out/bin/<name>`, as
        packages write it into their own desktop entries) is that
        launcher's init script: the bubblewrap script is not in the
        sandbox. Anything else is left as it is."""
        if "/" not in prog:
            return g.binaries.get(prog, prog)
        if prog.startswith("/") and self.is_fhs_group(g):
            return self.fhs_inits.get(realpath(prog), prog)
        return prog

    def own_exec_line(self, g, line):
        """An unparsed command line (D-Bus service Exec=, unit Exec*=) with
        its program word, also behind an `env` prefix, replaced as
        own_program() does, in FHS mode only: there the package's bin/
        directory is not on command.path and its bubblewrap scripts are
        not in the sandbox. Quoted or escaped program words are left as
        they are."""
        if not self.is_fhs_group(g):
            return line
        parts = re.split(r"(\s+)", line)
        words = parts[::2]
        i0 = env_prog_index(words)
        if i0 is None or i0 >= len(words) or not words[i0]:
            return line
        new = self.own_program(g, words[i0])
        if new == words[i0] or not STORE_PATH_RE.match(store_root(new) or ""):
            return line
        parts[2 * i0] = new
        return "".join(parts)

    def exported_starts(self, g):
        """{bus name: the program, behind its `env` prefix, that the group's
        exported D-Bus service of that name starts}"""
        return {
            it.kf.get("D-BUS Service", "Name"): it.start
            for it in g.services
            if it.name in g.exported_services and it.kf is not None
        }

    def activated_argv(self, g, argv, services):
        """The argv of an Exec line that only asks the bus to start the app
        (`gapplication launch <app ID> %U`) with a tool that the sandbox does
        not have: the program of the app's own service that it names, with
        the line's files. What else the line asks for (an action) is lost, as
        without D-Bus. Any other line is returned as it is."""
        if not argv or "/" in argv[0] or self.resolve_prog(argv[0], g, g.path):
            return argv
        start = next((services[a] for a in argv[1:] if services.get(a)), None)
        if start is None:
            return argv
        return start + [a for a in argv[1:] if a.lower() in ("%f", "%u")]

    def launcher_argv(self, g, argv, file_forwarding=True):
        """argv of an Exec line routed through the launcher; the program
        (also behind an `env` prefix) is resolved to the group's original
        executable when it names one of its bins (own_program)."""
        argv = list(argv)
        i0 = env_prog_index(argv) or 0
        if i0 < len(argv):
            argv[i0] = self.own_program(g, argv[i0])
        new = [self.launcher, "--profile", g.profile_path]
        if file_forwarding:
            new.append("--file-forwarding")
        new += ["--", argv[0]]
        for a in argv[1:]:
            if file_forwarding and a.lower() == "%f":
                new += ["@@", a, "@@"]
            elif file_forwarding and a.lower() == "%u":
                new += ["@@u", a, "@@"]
            elif a.startswith("@@"):
                raise BuildError(f"Invalid Exec argument {a}")
            else:
                new.append(a)
        return new

    def plan_launchfiles(self, g):
        """Other launch points (file-manager service menus and actions,
        contractor, kglobalaccel)."""
        for it in g.launchfiles:
            it.export_notes, it.dropped_actions = [], []
            try:
                kf = self.rewrite_launchfile(g, it)
            except (ExecParseError, BuildError, exports_mod.ExportError) as e:
                self._export_remove(g, it.output, it.rel, f"launch file removed: {e}")
                continue
            if kf is None:
                why = f"no Exec could be attributed to {g.app_id}"
                log(f"{it.rel}: removing launch file: {why}")
                self.add_remove(it.output, it.rel)
                g.dropped.append(
                    {
                        "kind": "other",
                        "value": it.rel,
                        "reason": f"launch file removed: {why}",
                    }
                )
                continue
            for grp in it.dropped_actions:
                log(f"{it.rel}: removing [{grp}]: Exec does not start {g.app_id}")
                g.dropped.append(
                    {
                        "kind": "other",
                        "value": f"{it.rel} [{grp}]",
                        "reason": f"launch action removed: Exec does not start {g.app_id}",
                    }
                )
            if kf is not False:
                self.add_write(it.output, it.rel, kf.to_text())
                self._export_note(g, it.output, it.rel, it.export_notes)

    def _launch_exec_ours(self, g, roots, ex, argv):
        """True if Exec `ex` (parsed: `argv`) starts one of the group's
        programs."""
        _prog, tgt = self.exec_target(argv)
        i0 = env_prog_index(argv)
        return (
            (tgt is not None and store_root(realpath(tgt) if os.path.exists(tgt) else tgt) in roots)
            or (tgt is not None and self.owner_of(tgt) in g.owners)
            or mentions(ex, roots)
            or (i0 is not None and argv[i0] in g.binaries)
        )

    def rewrite_launchfile(self, g, it):
        """Key files with Exec= run by host programs (EXTRA_KEYFILE_DIRS).

        A sandboxed package's own file fails closed: it keeps the keys of
        its format (exports.LAUNCH_FORMATS), every action whose Exec starts
        one of the group's programs goes through the launcher, every other
        action is removed (listed in it.dropped_actions), and BuildError is
        raised when no action is left or the file's own Exec does not start
        the app.

        A file of a passthrough or excluded member of an aggregate (an app
        with enable = false whose action starts the group's program) is left
        as it is but for the actions that start the group's programs;
        returns False when nothing refers to the group. Every other owner,
        a foreign store path included, is treated as the sandboxed
        package's own."""
        if it.kf is None:
            return None
        roots = self.group_roots(g)
        owner = self.owner_of(it.path) or SELF
        if self.owner_excluded(owner) or any(
            h.passthrough and owner in h.owners for h in self.groups
        ):
            kf = KeyFile(it.kf.to_text())
            changed = False
            for grp in kf.group_names():
                ex = kf.get(grp, "Exec")
                if not ex:
                    continue
                argv = parse_exec(ex)
                if not self._launch_exec_ours(g, roots, ex, argv):
                    continue
                kf.set(grp, "Exec", join_exec(self.launcher_argv(g, argv)))
                changed = True
            for grp in kf.group_names():
                te = kf.get(grp, "TryExec")
                if te is not None and (mentions(te, roots) or store_root(te.strip()) in roots):
                    kf.remove(grp, "TryExec")
                    changed = True
            return kf if changed else False
        fmt = next(f for d, f in EXTRA_KEYFILE_FORMATS.items() if it.rel.startswith(d + "/"))
        spec = exports_mod.LAUNCH_FORMATS[fmt]
        if it.rel.startswith("share/kglobalaccel/"):
            # kglobalacceld finds a component by its file name, the first on
            # XDG_DATA_DIRS: under another app's name, the shortcuts the user
            # gave that app would start this one
            name = os.path.basename(it.rel)
            names = {g.app_id + ".desktop", *(d.desktop_id for d in g.desktops)}
            if getattr(g, "alias", None):
                names.add(g.alias)
            if name not in names:
                raise BuildError(f"component {name} is not named after a desktop ID of {g.app_id}")
        text, it.export_notes = exports_mod.sanitise_launchfile(self.read_export(it.path), fmt)
        kf = KeyFile(text)
        main, prefix = spec["main"], spec["action_prefix"]
        started = 0
        removed = []
        for grp in kf.group_names():
            # a bare name may be a host program, a path is the package's
            if "/" in (kf.get(grp, "TryExec") or ""):
                self.rewrite_tryexec(g, it, kf, grp)
            if grp == main:
                if not spec["main_exec"]:
                    continue
            elif not (prefix and grp.startswith(prefix)):
                continue
            ex = kf.get(grp, "Exec")
            if ex is None:
                continue
            try:
                argv = parse_exec(ex)
                ours = self._launch_exec_ours(g, roots, ex, argv)
            except ExecParseError:
                ours = False
            if not ours:
                if grp == main:
                    raise BuildError(f"[{grp}] Exec does not start {g.app_id}")
                removed.append(grp)
                continue
            kf.set(grp, "Exec", join_exec(self.launcher_argv(g, argv)))
            started += 1
        for grp in removed:
            kf.remove_group(grp)
        if removed and spec["list_key"]:
            gone = {grp[len(prefix) :] for grp in removed}
            items = [a for a in kf.get_list(main, spec["list_key"]) if a and a not in gone]
            kf.set_raw(
                main,
                spec["list_key"],
                "".join(escape(a).replace(";", "\\;") + ";" for a in items),
            )
        it.dropped_actions = removed
        if not started:
            raise BuildError(f"no action starts {g.app_id}")
        # Read the result back as a host program would: every Exec left
        # must start the launcher.
        check = KeyFile(kf.to_text())
        for grp in check.group_names():
            ex = check.get(grp, "Exec")
            if ex is not None and parse_exec(ex)[:2] != [self.launcher, "--profile"]:
                raise BuildError(f"[{grp}] Exec does not start the launcher after rewriting")
        return kf

    def rewrite_tryexec(self, g, it, kf, grp):
        """TryExec= of `grp` names the wrapper's program, or is removed."""
        te = kf.get(grp, "TryExec")
        if te is None:
            return
        wb = (
            self.wrapper_bin(g, it.output, os.path.basename(te))
            if ("/" not in te or self._is_group_bin_path(g, te))
            else None
        )
        if wb:
            kf.set(grp, "TryExec", wb)
        else:
            kf.remove(grp, "TryExec")

    def rewrite_desktop(self, g, it, services):
        # Flatpak's key allowlist first (architecture.md 5.4.1); TryExec is
        # set to the wrapper below or removed
        text, it.export_notes = exports_mod.sanitise_desktop(
            self.read_export(it.path), autostart=it.kind == "autostart", extra_keys=("TryExec",)
        )
        kf = KeyFile(text)
        de = "Desktop Entry"
        for grp in kf.group_names():
            if grp != de and not grp.startswith("Desktop Action "):
                continue
            ex = kf.get(grp, "Exec")
            if ex is None:
                continue
            new = self.launcher_argv(g, self.activated_argv(g, parse_exec(ex), services))
            kf.set(grp, "Exec", join_exec(new))
        self.rewrite_tryexec(g, it, kf, de)
        if kf.get_bool(de, "DBusActivatable"):
            stem = it.desktop_id[:-8] if it.desktop_id.endswith(".desktop") else it.desktop_id
            if stem not in services:
                kf.remove(de, "DBusActivatable")
        kf.set(de, "X-Flatpak", g.app_id)
        # Read the result back as a host program would: every Exec that a
        # desktop environment can run must now start the launcher.
        check = KeyFile(kf.to_text())
        for grp in check.group_names():
            if grp != de and not grp.startswith("Desktop Action "):
                continue
            ex = check.get(grp, "Exec")
            if ex is None:
                continue
            argv = parse_exec(ex)
            if argv[:2] != [self.launcher, "--profile"]:
                raise BuildError(f"[{grp}] Exec does not start the launcher after rewriting")
        return kf

    # -- export sanitisation (architecture.md 5.4.1) -------------------------

    def read_export(self, path):
        """Bytes of a file to sanitise (ExportError if it cannot be read)."""
        try:
            return read_file(path, exports_mod.MIME_MAX)
        except OSError as e:
            raise exports_mod.ExportError(f"cannot read it: {e}") from e

    def _export_note(self, g, o, rel, notes):
        if not notes:
            return
        detail = "; ".join(notes)
        log(f"{rel}: export sanitised: {detail}")
        self.exports.append(
            {"output": o, "file": rel, "action": "sanitised", "appId": g.app_id, "detail": detail}
        )

    def _export_remove(self, g, o, rel, why):
        log(f"{rel}: removing: {why}")
        self.add_remove(o, rel)
        g.dropped.append({"kind": "other", "value": rel, "reason": why})
        self.exports.append(
            {"output": o, "file": rel, "action": "removed", "appId": g.app_id, "detail": why}
        )

    def _export_group(self, path):
        """The sandboxed group whose export `path` is, or None (excluded,
        passthrough or foreign owner: left as it is)."""
        owner = self.owner_of(path) or SELF
        if self.owner_excluded(owner):
            return None
        return self._live_owner_group(owner)

    def _export_files(self, o, top):
        """(rel, path, direct child of top) of every file below `top`."""
        base = self.orig[o]
        d = os.path.join(base, top)
        if not os.path.isdir(d):
            return
        for dirpath, dirnames, filenames in os.walk(d, followlinks=True):
            if os.path.relpath(dirpath, d).count("/") > 4:
                dirnames[:] = []
            dirnames.sort()
            for fn in sorted(filenames):
                p = os.path.join(dirpath, fn)
                yield os.path.relpath(p, base), p, dirpath == d

    def declared_ids_not_owned(self, g):
        """The package's other declared IDs (appid.other_declared_ids) that
        the group's final permissions do not let it own: [] for passthrough
        groups and without permissions."""
        ctx = getattr(g, "ctx", None)
        if g.passthrough or ctx is None:
            return []
        return declared_ids_not_owned((g.res or {}).get("otherDeclaredIds", []), ctx)

    def dependency_services(self, g):
        """Session D-Bus services of the packages that the group's own
        store paths reference directly (the libraries it links), whose
        names its profile does not let it reach: [{name, package}].

        nixpkgs links a program against the library of a service and the
        program talks to the host's instance (evolution and
        evolution-data-server), where Flathub's build often bundles the
        service and renames it under the app ID, which the app may own
        anyway. The report says CHECK with the grant that reaches the
        host's service; nothing is granted here. Names in the reserved
        namespaces (appid.RESERVED_ID_NAMESPACES: portals, the bus,
        accessibility, GLib/GTK) are the platform's, not the app's, and
        services of indirect dependencies are left out: a library's library
        rarely means the app uses its service. Needs the reference graph
        and the group's permissions (empty without them)."""
        ctx = getattr(g, "ctx", None)
        if not self.graph or g.passthrough or not g.owners or ctx is None:
            return []
        own = set(self.owner_paths(g))
        deps = set()
        for o in own:
            deps.update(self.graph.get(o) or ())
        session = ctx.session_bus
        roots = (g.app_id, "org.mpris.MediaPlayer2." + g.app_id)

        def reachable(name):
            if any(name == r or name.startswith(r + ".") for r in roots):
                return True
            for key, pol in session.items():
                if pol not in ("talk", "own"):
                    continue
                pre = key[:-2] if key.endswith(".*") else None
                if key == name or (pre and (name == pre or name.startswith(pre + "."))):
                    return True
            return False

        # an aggregate references the packages of its other groups: those
        # are apps of their own, not libraries this group links
        deps -= own | self.other_group_owners(g)
        out = []
        for d in sorted(deps):
            sdir = os.path.join(d, "share/dbus-1/services")
            for fn in self._listdir(sdir):
                if not fn.endswith(".service"):
                    continue
                try:
                    name = KeyFile.load(os.path.join(sdir, fn)).get("D-BUS Service", "Name")
                    verify_dbus_name(name or "")
                except (OSError, UnicodeDecodeError, ContextError):
                    continue
                if name.endswith(".*") or appid_mod.reserved_namespace(name) or reachable(name):
                    continue
                ent = {"name": name, "package": store_name(d)}
                if ent not in out:
                    out.append(ent)
        return sorted(out, key=lambda e: (e["package"], e["name"]))

    def name_tree_ownable(self, g, base):
        """True if the app may own every name below `base` (base.*)."""
        roots = [g.app_id, "org.mpris.MediaPlayer2." + g.app_id]
        roots += [own[:-2] for own in g.ctx.session_owns() if own.endswith(".*")]
        return any(base == r or base.startswith(r + ".") for r in roots)

    def plan_exports(self):
        """Flatpak's export rules for what else a sandboxed group exports:
        desktop entries that are neither Application nor Service, MIME
        packages, GNOME Shell search providers and KRunner D-Bus plugins.
        Desktop entries, autostart entries and D-Bus services of the groups
        are sanitised where they are rewritten (plan_rewrites)."""
        grouped = {id(it) for g in self.groups for it in g.desktops + g.autostart}
        for it in self.items:
            if it.kind not in ("desktop", "autostart") or id(it) in grouped:
                continue
            g = self._export_group(it.path)
            if g is None:
                continue
            typ = it.kf.get("Desktop Entry", "Type") if it.kf else None
            if typ == "Application":
                continue
            if typ == "Service" and it.kind == "desktop":
                try:
                    kf = self.rewrite_desktop(g, it, self.exported_starts(g))
                except (ExecParseError, BuildError, exports_mod.ExportError) as e:
                    self._export_remove(g, it.output, it.rel, f"desktop file removed: {e}")
                    continue
                self.add_write(it.output, it.rel, kf.to_text())
                self._export_note(g, it.output, it.rel, it.export_notes)
                continue
            why = (
                "autostart entry removed: Type is not Application"
                if it.kind == "autostart"
                else f"desktop file removed: Type={typ} is neither Application nor Service"
            )
            self._export_remove(g, it.output, it.rel, why)
        for o in self.oti:
            # Flatpak exports only *.desktop from share/applications: a
            # package's mimeapps.list or defaults.list would pick default
            # handlers for the host
            for rel, p, _direct in self._export_files(o, "share/applications"):
                g = None if rel.endswith(".desktop") else self._export_group(p)
                if g is not None:
                    self._export_remove(
                        g, o, rel, "only *.desktop files are exported from share/applications"
                    )
            self._plan_mime(o)
            self._plan_search_providers(o)
            self._plan_krunner(o)

    def _plan_mime(self, o):
        """share/mime: packages/*.xml rewritten (rewrite_mime_xml); the
        generated database (mime.cache, globs2, magic, per-type files) is
        removed. Flatpak exports share/mime/packages only."""
        generated = {}
        for rel, p, _direct in self._export_files(o, "share/mime"):
            g = self._export_group(p)
            if g is None:
                continue
            if os.path.dirname(rel) == "share/mime/packages" and rel.endswith(".xml"):
                try:
                    text, notes = exports_mod.rewrite_mime_xml(self.read_export(p))
                except exports_mod.ExportError as e:
                    self._export_remove(g, o, rel, f"MIME package removed: {e}")
                    continue
                self.add_write(o, rel, text)
                self._export_note(g, o, rel, notes)
            else:
                self.add_remove(o, rel)
                generated.setdefault(id(g), (g, []))[1].append(rel)
        for g, rels in generated.values():
            why = (
                f"MIME database files removed ({len(rels)}): only share/mime/packages/*.xml"
                " is exported. The profile regenerates the database"
            )
            log(f"share/mime: {why}")
            g.dropped.append({"kind": "other", "value": "share/mime", "reason": why})
            self.exports.extend(
                {"output": o, "file": rel, "action": "removed", "appId": g.app_id, "detail": why}
                for rel in rels
            )

    def _plan_search_providers(self, o):
        """GNOME Shell search providers: DefaultDisabled=true; the provider
        must name one of the group's desktop IDs and a bus name it may own."""
        for rel, p, direct in self._export_files(o, "share/gnome-shell/search-providers"):
            g = self._export_group(p)
            if g is None:
                continue
            if not direct or not rel.endswith(".ini"):
                self._export_remove(g, o, rel, "not a search provider (*.ini)")
                continue
            try:
                text, desktop_id, bus = exports_mod.sanitise_search_provider(self.read_export(p))
            except exports_mod.ExportError as e:
                self._export_remove(g, o, rel, f"search provider removed: {e}")
                continue
            ids = {it.desktop_id for it in g.desktops}
            if getattr(g, "alias", None):
                ids.add(g.alias)
            if desktop_id not in ids:
                self._export_remove(
                    g,
                    o,
                    rel,
                    f"search provider removed: DesktopId {desktop_id} is not {g.app_id}'s",
                )
                continue
            if not self.service_exportable(g, bus):
                self._export_remove(
                    g,
                    o,
                    rel,
                    f"search provider removed: {g.app_id} may not own BusName {bus}",
                )
                continue
            self.add_write(o, rel, text)
            self._export_note(g, o, rel, ["DefaultDisabled=true"])

    def _plan_krunner(self, o):
        """KRunner D-Bus plugins: named <appId>.* (or after a name the app
        may own), sanitised like desktop entries without Exec, and pointing
        KRunner only at a bus name the app may own."""
        for rel, p, direct in self._export_files(o, "share/krunner/dbusplugins"):
            g = self._export_group(p)
            if g is None:
                continue
            fn = os.path.basename(rel)
            if not direct or not fn.endswith(".desktop"):
                self._export_remove(g, o, rel, "not a KRunner plugin (*.desktop)")
                continue
            prefixes = [g.app_id + ".*", *g.ctx.session_owns()]
            if not exports_mod.name_matches_one_wildcard_prefix(fn[: -len(".desktop")], prefixes):
                self._export_remove(
                    g,
                    o,
                    rel,
                    f"KRunner plugin removed: the file name is not {g.app_id}.* or a name"
                    " the app may own",
                )
                continue
            try:
                text, notes = exports_mod.sanitise_desktop(self.read_export(p), keep_exec=False)
            except exports_mod.ExportError as e:
                self._export_remove(g, o, rel, f"KRunner plugin removed: {e}")
                continue
            kf = KeyFile(text)
            svc = (kf.get("Desktop Entry", "X-Plasma-DBusRunner-Service") or "").strip()
            ok = (
                self.name_tree_ownable(g, svc[:-2])
                if svc.endswith(".*")
                else bool(svc) and self.service_exportable(g, svc)
            )
            if not ok:
                self._export_remove(
                    g,
                    o,
                    rel,
                    f"KRunner plugin removed: {g.app_id} may not own"
                    f" X-Plasma-DBusRunner-Service {svc or '(none)'}",
                )
                continue
            kf.set("Desktop Entry", "X-Flatpak", g.app_id)
            self.add_write(o, rel, kf.to_text())
            self._export_note(g, o, rel, notes)

    def _is_group_bin_path(self, g, path):
        """`path` is one of the group's programs, by any path that leads to it
        (a joined package holds links to its members' programs)."""
        real = realpath(path) if path.startswith("/") else None
        return any(real == it.real for it in g.bins)

    def _unit_of_group(self, g, name):
        """`name` (or its template) is one of the group's own units."""
        return unit_named(name, {u.name for u in g.units if u.dropin_of is None})

    def _unit_command(self, g, words, bin_names, roots):
        """One command of a unit's Exec*= line (its raw words, unit_commands)
        as it is written back: behind the launcher unless it is harmless.
        BuildError if it cannot be sandboxed."""
        prefix = unit_exec_prefix(words[0])
        prog = words[0][len(prefix) :]
        if "|" in prefix:
            raise BuildError("runs through a shell and cannot be sandboxed")
        if prog in ("", ";"):
            # behind the launcher the ";" would be a word by itself, and what
            # follows it a command outside the sandbox
            raise BuildError("has a command without a program")
        if _unit_cmd_harmless(prog, bin_names, roots):
            return " ".join(words)
        args = words[1:]
        if "@" in prefix:
            args = args[1:]
            prefix = prefix.replace("@", "")
        cmd = self.own_exec_line(g, " ".join([prog, *args]))
        if len(unit_commands(cmd)) != 1:
            # own_exec_line put in a path with a " ; " in it
            raise BuildError("has a program path that systemd would split")
        return f"{prefix}{self.launcher} --profile {g.profile_path} -- {cmd}"

    def rewrite_unit(self, g, it):
        """Return (new text, None) to rewrite, (None, reason) to drop the unit
        or drop-in, (False, None) to leave it.

        The file is read with systemd's own line rules (unit_lines) and
        written back normalised, so that what systemd runs is what was
        checked here. Every command (Exec*= in any section, drop-ins
        included, and a line may hold several: unit_commands) is routed
        through the launcher as a whole (`launcher --profile P --
        <command>`), so `sh -c "exec <app>"` and `env X=1 <app>` run in the
        app's sandbox. The launcher refuses a program outside the store
        (`/bin/sh -c '<payload>'`). Only `kill`/`true`/`false` from the
        host's own bin directories stay unwrapped (ExecReload=kill -HUP
        $MAINPID). A `|` (shell) command or a line that cannot be split
        drops the unit. Directives outside
        UNIT_ALLOWED_KEYS are removed (they would apply to the launcher
        before it sandboxes anything, or write host files), and a drop-in for
        a unit the group does not ship is dropped: it would change a host
        unit or start this group's units from a host target."""
        uname = it.name if it.dropin_of is None else it.dropin_of + ".d/" + it.name
        if it.dropin_of is not None and not self._unit_of_group(g, it.dropin_of):
            return None, f"drop-in for {it.dropin_of}, which is not a unit of {g.app_id}"
        roots = self.group_roots(g)
        bin_names = {b.name for b in g.bins}
        changed = False
        bus_name = None
        unit_type = None
        out = []
        section = None
        for line in unit_lines(it.text):
            s = line.strip(UNIT_WHITESPACE)
            if not s:
                out.append("")
                continue
            if s.startswith("["):
                section = s[1:-1] if s.endswith("]") else None
                out.append(s)
                continue
            if "=" not in s or section is None:
                continue  # systemd ignores it
            k, v = s.split("=", 1)
            k = k.strip(UNIT_WHITESPACE)
            v = v.strip(UNIT_WHITESPACE)
            if section in UNIT_KEEP_SECTIONS or section.startswith("X-"):
                out.append(f"{k}={v}")
                continue
            allowed = UNIT_ALLOWED_KEYS.get(section)
            if k in EXEC_KEYS and allowed is not None:
                if v:
                    try:
                        line = " ; ".join(
                            self._unit_command(g, words, bin_names, roots)
                            for words in unit_commands(v)
                        )
                    except BuildError as e:
                        return None, f"{k}={v} {e}"
                    changed = changed or line != v
                    if not line:
                        continue  # only separators. An empty value would reset the list
                    v = line
                out.append(f"{k}={v}")
                continue
            if (
                allowed is None
                or k not in allowed
                or (k.startswith("Standard") and v not in UNIT_STDIO_VALUES)
            ):
                g.dropped.append(
                    {
                        "kind": "systemd-unit",
                        "value": f"{uname}: [{section}] {k}=",
                        "reason": "unit directive removed: it would apply outside the sandbox",
                    }
                )
                changed = True
                continue
            if k in UNIT_LISTEN_KEYS and not v.startswith("@") and ("/" in v or "%" in v):
                # A socket path: systemd unlinks whatever is there (a
                # file, or another program's socket, such as an agent's
                # in the runtime directory) and listens in its place.
                g.dropped.append(
                    {
                        "kind": "systemd-unit",
                        "value": f"{uname}: [{section}] {k}={v}",
                        "reason": "socket path removed: systemd would replace a host file or"
                        " socket there",
                    }
                )
                changed = True
                continue
            if k == "BusName":
                bus_name = v
            elif k == "Type":
                unit_type = v
            out.append(f"{k}={v}")
        if (
            unit_type == "dbus"
            and bus_name
            and changed
            and not self.service_exportable(g, bus_name)
        ):
            return None, f"Type=dbus BusName not ownable by {g.app_id}"
        # A line that ends in a backslash had whitespace after it, or it would
        # have continued on the next line. It gets a space again.
        out = [ln + " " if (len(ln) - len(ln.rstrip("\\"))) % 2 else ln for ln in out]
        text = "\n".join(out).strip("\n") + "\n"
        if not changed and text == it.text:
            return False, None
        return text, None

    # -- host-loaded code and unit auto-enablement --------------------------

    def _live_owner_group(self, owner):
        """The live (sandboxed) group a file owner belongs to, or None."""
        live = [g for g in self.groups if not g.passthrough]
        for g in live:
            if owner in g.owners:
                return g
        if owner == SELF and live:
            return live[0]
        return None

    def plan_unit_dep_links(self):
        """<unit>.wants/.requires/.upholds links of sandboxed groups' units
        are removed: they would start the unit at login with no user action
        (Flatpak never exports units)."""
        for o, rel, owner in self.unit_dep_links:
            g = self._sandboxed_owner_group(owner)
            if g is None:
                continue
            self.add_remove(o, rel)
            g.dropped.append(
                {
                    "kind": "systemd-unit",
                    "value": rel,
                    "reason": "unit auto-enablement link removed",
                }
            )

    def plan_unit_dropin_aliases(self):
        """A symlink `<name>.d` to another drop-in directory of a sandboxed
        group applies that directory's (rewritten) drop-ins to the units
        `<name>` names: removed unless `<name>` is one of the group's own
        units (as rewrite_unit drops drop-ins for other units). `foo-.service.d`
        would reach every host unit foo-*.service, `service.d` every
        service."""
        for o, rel, owner in self.unit_dropin_aliases:
            g = self._live_owner_group(owner)
            if g is None or self.owner_excluded(owner):
                continue
            name = os.path.basename(rel)[:-2]
            if self._unit_of_group(g, name):
                continue
            self.add_remove(o, rel)
            g.dropped.append(
                {
                    "kind": "systemd-unit",
                    "value": rel,
                    "reason": f"drop-in directory link for {name}, which is not a unit of"
                    f" {g.app_id}",
                }
            )

    def _unit_launched(self, text, g):
        """True if every command of unit file `text` starts this build's
        launcher with one of its profiles, or is one that rewrite_unit leaves
        alone. `g`: the group whose original file it is, None for a file
        flatnix wrote."""
        profiles = {x.profile_path for x in self.groups if not x.passthrough}
        bin_names = {b.name for b in g.bins} if g else set()
        roots = self.group_roots(g) if g else set()
        section = None
        for line in unit_lines(text):
            s = line.strip(UNIT_WHITESPACE)
            if s.startswith("["):
                section = s[1:-1] if s.endswith("]") else None
                continue
            k, _eq, v = s.partition("=")
            if (
                k.strip(UNIT_WHITESPACE) not in EXEC_KEYS
                or section in UNIT_KEEP_SECTIONS
                or (section or "").startswith("X-")
            ):
                continue
            try:
                commands = unit_commands(v.strip(UNIT_WHITESPACE))
            except BuildError:
                return False
            for words in commands:
                prefix = unit_exec_prefix(words[0])
                prog = words[0][len(prefix) :]
                launched = (
                    prog == self.launcher
                    and words[1:2] == ["--profile"]
                    and words[3:4] == ["--"]
                    and words[2] in profiles
                )
                if "|" in prefix or not (launched or _unit_cmd_harmless(prog, bin_names, roots)):
                    return False
        return True

    def check_units(self, o):
        """The last check, over finished output `o`: (path, group) of every
        unit and drop-in of a sandboxed group that systemd would load there
        and that does not start through the launcher. Links are followed as
        the kernel follows them, whatever the steps before made of them. A
        link that leads nowhere is one too, since the build does not see
        every store path."""
        top = self.out[o]
        written = tuple(p + "/" for p in self.out.values())
        kept = {self.out_place(o, rel) for rel in self.passthrough_rels(o)}
        rels = set()
        for ud in UNIT_DIRS:
            above = ud.split("/")
            above = ["/".join(above[: i + 1]) for i in range(len(above))]
            rels.update(d for d in above if not os.path.exists(os.path.join(top, d)))
            for fn in self._listdir(os.path.join(top, ud)):
                rel = ud + "/" + fn
                if not os.path.isdir(os.path.join(top, rel)):
                    rels.add(rel)
                elif fn.endswith(".d"):
                    confs = self._listdir(os.path.join(top, rel))
                    rels.update(rel + "/" + c for c in confs if c.endswith(".conf"))
        for rel in sorted(rels):
            p = os.path.join(top, rel)
            real = realpath(p)
            if not os.path.lexists(p) or os.path.isdir(p) or self.out_place(o, rel) in kept:
                continue
            ours = real.startswith(written)
            g = self._sandboxed_owner_group(SELF if ours else self.owner_of(real) or SELF)
            if g is None:
                continue
            try:
                text = read_text(p)  # the kernel's answer, realpath() only guesses
            except OSError:
                text = None
            if text is None or not self._unit_launched(text, None if ours else g):
                yield rel, g

    def plan_system_files(self):
        """Write what classify_system_files decided."""
        for it in self.system_units:
            if self.out_place(it.output, it.rel) != self.out_place(it.output, it.rel, last=False):
                # a link to a file of the wrapper that may go away
                self.add_write(it.output, it.rel, it.text)
            log(f"{it.rel}: a system unit, it runs outside the sandbox")
        for rel in self.udev_rules:
            log(f"{rel}: a udev rule, what it starts runs outside the sandbox")
        for it, why in self.left_out:
            if it.kind == "syshook":
                continue  # plan_host_loaded removes the directory
            g = it.group
            log(f"{it.rel}: removing it: {why}")
            self.add_remove(it.output, it.rel)
            kind = "systemd-unit" if it.kind == "sysunit" else "other"
            g.dropped.append({"kind": kind, "value": it.rel, "reason": "removed: " + why})
            self.swept.append(
                {"output": it.output, "file": it.rel, "action": "removed", "appId": g.app_id}
            )
        out = {id(it) for it, _why in self.left_out}
        for it in self.items:
            if it.kind == "nativehost" and it.group is not None and id(it) not in out:
                self.add_write(it.output, it.rel, self.native_host(it))
                self.swept.append(
                    {
                        "output": it.output,
                        "file": it.rel,
                        "action": "rewritten",
                        "appId": it.group.app_id,
                    }
                )

    def plan_host_loaded(self):
        """Remove HOST_LOADED_TREES (and lib/qt-*) of sandboxed groups."""
        for o in self.oti:
            base = self.orig[o]
            tops = [t for t in HOST_LOADED_TREES if os.path.lexists(os.path.join(base, t))]
            libdir = os.path.join(base, "lib")
            for fn in self._listdir(libdir):
                rel = "lib/" + fn
                if rel.startswith(HOST_LOADED_PREFIXES) and rel not in tops:
                    tops.append(rel)
            for top in tops:
                g, n = self._remove_owned(o, top)
                if g is None:
                    continue
                log(f"{top}: removing host-loaded files of {g.app_id} ({n} files)")
                g.dropped.append(
                    {
                        "kind": "other",
                        "value": top,
                        "reason": "loaded or sourced by unsandboxed host programs",
                    }
                )
                self.swept.append(
                    {"output": o, "file": top, "action": "removed", "appId": g.app_id}
                )

    def _remove_owned(self, o, top):
        """Remove the files below `top` (a path of output `o`, a tree or a
        file) that sandboxed groups own: the whole tree when no excluded or
        passthrough member has a file there, else file by file. An owner no
        group claims (a store path joined into the package) counts as the
        package's own (fail closed). Returns (the first such group or None,
        the number of files below `top`)."""
        base = self.orig[o]
        p = os.path.join(base, top)
        if os.path.isdir(p):
            inside = _walk_inside(p, self.link_dirs)
            files = [q for q, end in inside if (end and end[1]) or not os.path.isdir(q)]
        else:
            files = [p]
        owners = {(self.owner_of(f) or SELF) for f in files} or {self.owner_of(p) or SELF}
        keep = {ow for ow in owners if self._unsandboxed_owner(ow)}
        groups = [self._sandboxed_owner_group(ow) for ow in sorted(owners - keep)]
        groups = [x for x in groups if x is not None]
        if not groups:
            return None, len(files)
        if not keep:
            self.tree_removes.setdefault(o, []).append(top)
        else:
            for f in files:
                if (self.owner_of(f) or SELF) not in keep:
                    self.add_remove(o, os.path.relpath(f, base))
        return groups[0], len(files)

    def plan_export_allowlist(self):
        """Remove from etc/ and share/ every file of a sandboxed group that
        EXPORT_ALLOWLIST does not keep (security-tradeoffs.md 6.8): trees
        not on it as a whole, and in a "rewritten" tree each file that no
        earlier step wrote. Files of excluded and passthrough members
        stay."""
        if not any(not g.passthrough for g in self.groups):
            return
        for o in self.oti:
            base = self.orig[o]
            written = {os.path.normpath(w[0]) for w in self.writes.get(o, [])}
            written |= self.passthrough_rels(o)
            gone = [os.path.normpath(r) for r in self.removes.get(o, [])]
            gone += [os.path.normpath(r) for r in self.tree_removes.get(o, [])]

            def is_gone(rel, gone=gone):
                return any(rel == r or rel.startswith(r + "/") for r in gone)

            stack = list(EXPORT_TOPS)
            while stack:
                d = stack.pop()
                for fn in self._listdir(os.path.join(base, d)):
                    rel = d + "/" + fn
                    if is_gone(rel):
                        continue
                    rule = export_rule(rel)
                    p = os.path.join(base, rel)
                    if rule == "descend" and os.path.isdir(p):
                        stack.append(rel)
                        continue
                    if rule is None or rule == "descend":
                        g, n = self._remove_owned(o, rel)
                        if g is not None:
                            self._record_unexported(g, o, rel, EXPORT_DROP_REASON, n)
                        continue
                    _tree, how = rule
                    if how == "images":
                        self._plan_icon_images(o, rel, p, is_gone)
                        continue
                    if how != "rewritten":
                        continue
                    left = []
                    files = [q for q in _walk_tree(p) if not os.path.isdir(q)]
                    for f in files if os.path.isdir(p) else [p]:
                        frel = os.path.relpath(f, base)
                        if frel in written or is_gone(frel):
                            continue
                        g = self._sandboxed_owner_group(self.owner_of(f) or SELF)
                        if g is None:
                            continue
                        self.add_remove(o, frel)
                        left.append((g, frel))
                    if left:
                        why = (
                            "not exported: nothing rewrote it"
                            " (export allowlist, security-tradeoffs.md 6.8)"
                        )
                        self._record_unexported(left[0][0], o, rel, why, len(left))

    def _plan_icon_images(self, o, rel, p, is_gone):
        """In share/icons (`rel`, at `p`), remove each file of a sandboxed
        group that is not an icon image (ICON_IMAGE_SUFFIXES)."""
        base = self.orig[o]
        left = []
        files = [q for q in _walk_tree(p) if not os.path.isdir(q)] if os.path.isdir(p) else [p]
        for f in files:
            frel = os.path.relpath(f, base)
            if is_gone(frel) or f.lower().endswith(ICON_IMAGE_SUFFIXES):
                continue
            g = self._sandboxed_owner_group(self.owner_of(f) or SELF)
            if g is None:
                continue
            self.add_remove(o, frel)
            left.append((g, frel))
        if left:
            why = (
                "not exported: share/icons keeps only icon images, index.theme,"
                " cursors and caches change the host's themes"
                " (export allowlist, security-tradeoffs.md 6.8)"
            )
            self._record_unexported(left[0][0], o, rel, why, len(left))

    def passthrough_rels(self, o):
        """The paths in output `o` of the desktop entries, autostart
        entries, D-Bus services, launch files and units of passthrough
        groups (a launcher entry of an aggregate): left as they are."""
        return {
            os.path.normpath(it.rel)
            for g in self.groups
            if g.passthrough
            for it in g.desktops + g.autostart + g.services + g.launchfiles + g.units
            if it.output == o
        }

    def _record_unexported(self, g, o, rel, why, n):
        log(f"{rel}: removing {n} file(s) of {g.app_id}: {why}")
        g.dropped.append({"kind": "other", "value": rel, "reason": why})
        self.exports.append(
            {"output": o, "file": rel, "action": "removed", "appId": g.app_id, "detail": why}
        )

    def plan_outside_links(self):
        """Remove every link of a sandboxed group in OUTSIDE_LINK_TREES that
        points outside the store, the trees themselves included (a link
        share/kio -> /run/... too). What is there is decided after the build
        and is never sanitised; host programs would read it from the
        profile. Links of excluded and passthrough members stay."""
        if not any(not g.passthrough for g in self.groups):
            return
        for o, tree, p, _real, leaves in self.tree_links:
            if leaves and tree in OUTSIDE_LINK_TREES:
                self._remove_outside_link(o, os.path.relpath(p, self.orig[o]), p)

    def _unsandboxed_owner(self, owner):
        """True for an excluded owner and a passthrough group's member."""
        return bool(self.owner_excluded(owner)) or any(
            h.passthrough and owner in h.owners for h in self.groups
        )

    def _sandboxed_owner_group(self, owner):
        """The sandboxed group whose file a file of `owner` counts as: its
        own, or the package's for an owner no group claims (fail closed);
        None for an excluded or passthrough owner."""
        if self._unsandboxed_owner(owner):
            return None
        return self._live_owner_group(owner) or self._live_owner_group(SELF)

    def _remove_outside_link(self, o, rel, p):
        g = self._sandboxed_owner_group(self.owner_of(os.path.dirname(p)) or SELF)
        if g is None:
            return
        why = f"link to {os.readlink(p)}, outside the store"
        log(f"{rel}: removing {why}")
        self.tree_removes.setdefault(o, []).append(rel)
        g.dropped.append({"kind": "other", "value": rel, "reason": "removed: " + why})
        self.exports.append(
            {"output": o, "file": rel, "action": "removed", "appId": g.app_id, "detail": why}
        )

    def detect_chromium(self):
        """Chromium/Electron apps: their own sandbox needs user namespaces or
        a setuid helper, neither of which exists in a flatnix sandbox."""
        hits = set()
        for o in self.oti:
            base = self.orig[o]
            for dirpath, dirnames, filenames in os.walk(base, followlinks=False):
                rel = os.path.relpath(dirpath, base)
                if rel.count("/") > 3 or rel.startswith(("share", "include")):
                    dirnames[:] = []
                if "chrome-sandbox" in filenames:
                    hits.add(os.path.join(rel, "chrome-sandbox"))
            for it in self.items:
                if it.kind != "bin" or it.output != o:
                    continue
                try:
                    data = read_file(it.real, SWEEP_MAX)
                except OSError:
                    continue
                if b"\0" in data:
                    continue
                for ref in store_refs(data.decode("utf-8", "replace")):
                    for sub in ("libexec/electron/", "lib/electron/", ""):
                        if os.path.exists(os.path.join(ref, sub + "chrome-sandbox")):
                            hits.add(store_name(ref))
        self.chromium = sorted(hits)
        modes = sorted({g.inner[3] for g in self.groups if g.inner and not g.passthrough})
        if self.chromium and modes != ["zypak"]:
            log(
                "warning: {} is a Chromium/Electron app ({}): {}".format(
                    self.pkg["name"],
                    ", ".join(self.chromium),
                    "its own sandbox is DISABLED inside flatnix (chromiumSandbox ="
                    ' "disabled", "zypak" keeps it)'
                    if "disabled" in modes
                    else "its own sandbox cannot start inside flatnix without zypak."
                    " It may need --no-sandbox or fail to start",
                )
            )

    # -- fail-closed sweep -------------------------------------------------

    def sweep(self):
        """Remove (or, for native-messaging hosts, rewrite) every remaining
        file that would start a sandboxed group's program unsandboxed:
        small text files under share/, etc/ and lib/ with an Exec*=/TryExec=
        line or a JSON "path" naming one of the group's store paths."""
        live = [g for g in self.groups if not g.passthrough]
        root_group = {}
        for g in live:
            for r in self.group_roots(g):
                root_group.setdefault(r, g)
        if not root_group:
            return
        for o in self.oti:
            base = self.orig[o]
            handled = set()
            for rel in [w[0] for w in self.writes.get(o, [])] + self.removes.get(o, []):
                handled.add(os.path.normpath(rel))
                handled.add(self.out_place(o, rel, last=False))
            # trees already removed as a whole (plan_host_loaded,
            # plan_export_allowlist, a single file included)
            tree_gone = [os.path.normpath(r) for r in self.tree_removes.get(o, [])]
            # left as they are by the strict rule below (a launcher entry);
            # the store-path rule still applies to them
            passthrough = self.passthrough_rels(o)

            def is_gone(rel, tree_gone=tree_gone):
                return any(rel == r or rel.startswith(r + "/") for r in tree_gone)

            for tree in SWEEP_TREES:
                top = os.path.join(base, tree)
                if not os.path.isdir(top):
                    continue
                for dirpath, dirnames, filenames in os.walk(top, followlinks=True):
                    reld = os.path.relpath(dirpath, base)
                    depth = reld.count("/")
                    if (
                        reld in SWEEP_SKIP
                        or depth > 6
                        or (tree == "lib" and depth > 3)
                        or is_gone(reld)
                    ):
                        dirnames[:] = []
                        continue
                    dirnames.sort()
                    if tree == "lib" and not (
                        "native-messaging-hosts" in reld.split("/")
                        or reld.startswith("lib/systemd")
                    ):
                        continue
                    for fn in sorted(filenames):
                        rel = os.path.join(reld, fn)
                        if rel in handled or is_gone(rel):
                            continue
                        p = os.path.join(dirpath, fn)
                        real = realpath(p)
                        if self.out_place(o, rel) in handled:
                            continue  # another name of a handled file
                        try:
                            data = read_file(real, SWEEP_MAX)
                        except OSError:
                            continue
                        if b"\0" in data:
                            continue
                        text = data.decode("utf-8", "replace")
                        own = (
                            self._sandboxed_owner_group(self.owner_of(p) or SELF)
                            if tree != "lib"
                            and rel not in passthrough
                            and not any(reld == u or reld.startswith(u + "/") for u in UNIT_DIRS)
                            else None
                        )
                        if own is not None and SWEEP_EXEC_RE.search(text):
                            # fail closed: an Exec line of the group's that
                            # nothing rewrote, whatever program it names
                            self._sweep_remove(
                                own, o, rel, "Exec line that flatnix did not rewrite"
                            )
                            continue
                        if b"/nix/store/" not in data:
                            continue
                        hit = None
                        for line in SWEEP_EXEC_RE.findall(text):
                            for ref in store_refs(line):
                                if ref in root_group:
                                    hit = root_group[ref]
                                    break
                            if hit:
                                break
                        if hit:
                            self._sweep_remove(
                                hit,
                                o,
                                rel,
                                f"Exec line starts {hit.app_id}'s program outside the launcher",
                            )
                            continue
                        jpaths = [
                            x
                            for x in SWEEP_JSON_PATH_RE.findall(text)
                            if store_root(x) in root_group
                        ]
                        if jpaths:
                            g = root_group[store_root(jpaths[0])]
                            new = self._rewrite_native_host(g, o, text)
                            if new is None:
                                self._sweep_remove(
                                    g,
                                    o,
                                    rel,
                                    f'"path" starts {g.app_id}\'s program outside the launcher',
                                )
                            else:
                                self.add_write(o, rel, new)
                                self.swept.append(
                                    {
                                        "output": o,
                                        "file": rel,
                                        "action": "rewritten",
                                        "appId": g.app_id,
                                    }
                                )

    def _sweep_remove(self, g, o, rel, why):
        log(f"{rel}: removing {why}")
        self.add_remove(o, rel)
        g.dropped.append({"kind": "other", "value": rel, "reason": "removed: " + why})
        self.swept.append({"output": o, "file": rel, "action": "removed", "appId": g.app_id})

    def native_host(self, it):
        """The text of a native messaging host's manifest that starts the
        launch script of a sandboxed group's program, or None."""
        try:
            text = read_text(it.path)
        except OSError:
            return None
        for g in self.groups:
            new = None if g.passthrough else self._rewrite_native_host(g, it.output, text)
            if new is not None:
                return new
        return None

    def _rewrite_native_host(self, g, o, text):
        """Browser native-messaging host manifest: point "path" at the
        group's wrapper script (runs in the app's sandbox, stdio is kept)."""
        try:
            doc = json.loads(text)
        except (ValueError, RecursionError):
            return None
        if not isinstance(doc, dict) or not isinstance(doc.get("path"), str):
            return None
        path = doc["path"]
        name = os.path.basename(path)
        wb = None
        if self._is_group_bin_path(g, path):
            wb = self.wrapper_bin(g, o, name)
        if not wb:
            return None
        doc["path"] = wb
        if any(store_root(x) in self.group_roots(g) for x in store_refs(json.dumps(doc))):
            return None
        return json.dumps(doc, indent=2) + "\n"

    def plan_propagated(self):
        mapping = {}
        for p in self.spec.get("propagated") or []:
            mapping[p["original"]] = p["wrapped"]
        for o in self.oti:
            f = os.path.join(self.orig[o], "nix-support/propagated-user-env-packages")
            if not os.path.isfile(f):
                continue
            try:
                toks = read_text(f).split()
            except OSError as e:
                raise BuildError(f"cannot read {f}: {e}") from e
            keep = []
            for t in toks:
                if t in mapping:
                    keep.append(mapping[t])
                else:
                    self.dropped_propagated.append(t)
                    log(
                        f"warning: dropping propagated user-env package {t}"
                        " (not in the eval-time list)"
                    )
            if keep:
                self.add_write(o, "nix-support/propagated-user-env-packages", " ".join(keep) + "\n")
            else:
                self.add_remove(o, "nix-support/propagated-user-env-packages")
        for g in self.groups:
            for t in self.dropped_propagated:
                g.dropped.append(
                    {
                        "kind": "propagated",
                        "value": t,
                        "reason": "not in eval-time propagatedUserEnvPkgs",
                    }
                )
            break

    # -- manifest ----------------------------------------------------------

    def host_theming(self, g, default):
        """`options.hostTheming`: the last `apps.<key>.hostTheming` that is
        set (appId-keyed, then pname-keyed entry), else `default`."""
        for _key, ent in self.override_entries(g):
            if ent.get("hostTheming") is not None:
                default = bool(ent["hostTheming"])
        return default

    def dconf(self):
        """`options.dconf`: the global `security.flatnix.dconf.enable`, for
        every app; off unless it is set (no per-app key)."""
        defaults = (self.spec.get("profileDefaults") or {}).get("options") or {}
        on = defaults.get("dconf")
        if on not in (None, True, False):
            raise BuildError(f"options.dconf: invalid value {on!r}")
        return bool(on)

    def group_host_theming(self, g):
        """For the manifest and the report: the profile's value, or (classify
        runs, no profile options) the value it would get."""
        opts = (g.profile or {}).get("options")
        if opts is not None and "hostTheming" in opts:
            return opts["hostTheming"]
        defaults = (self.spec.get("profileDefaults") or {}).get("options") or {}
        return self.host_theming(g, defaults.get("hostTheming", True))

    @staticmethod
    def inner_sandbox_disabled(g):
        """How the final profile switches Chromium's own sandbox off (after
        all layers, so a user's `environment` unset is honoured)."""
        prof = g.profile or {}
        out = []
        env = (prof.get("permissions") or {}).get("environment") or {}
        if env.get("ELECTRON_DISABLE_SANDBOX") not in (None, "", "0"):
            out.append("ELECTRON_DISABLE_SANDBOX=" + env["ELECTRON_DISABLE_SANDBOX"])
        out += [a for a in (prof.get("command") or {}).get("extraArgs", []) if a == "--no-sandbox"]
        return out

    def group_source_provenance(self, g):
        """The package's meta.sourceProvenance (short names) for a group of
        its own (SELF), or None: not set, or a group of another member
        package, whose meta the builder does not see."""
        if SELF not in g.owners:
            return None
        return source_types(self.pkg.get("sourceProvenance"))

    def eol_notice(self, g):
        """The group's end-of-life data in the Flathub DB (docs/updates.md 3):
        the `eol` message of its entry; when the package was recognised as
        a rename (eol-rebase), the old ID and that entry's message; when it
        kept an ID that Flathub rebased, the eolRebase target. None when
        there is none of these."""
        if g.passthrough or not g.app_id or not g.res:
            return None
        reb = g.res.get("eolRebasedFrom")
        kept = g.res.get("eolRebaseNotFollowed")
        ent = self.db.entry(g.app_id) or {}
        if not ent.get("eol") and not reb and not kept:
            return None
        out = {"message": ent.get("eol")}
        if reb:
            out["rebasedFrom"] = reb
            out["rebasedMessage"] = (self.db.entry(reb) or {}).get("eol")
        if kept:
            out["rebasedTo"] = kept
        return out

    def manifest(self):
        groups = []
        for g in self.groups:
            src_prov = self.group_source_provenance(g)
            d = {
                "appId": g.app_id,
                "method": g.res["method"] if g.res else None,
                "source": (g.profile or {}).get("match", {}).get("source") if g.profile else None,
                "owner": self.owner_paths(g)[0] if g.owners else None,
                "profile": g.profile_rel,
                "closure": g.closure_rel,
                "desktopFiles": [it.desktop_id for it in g.desktops],
                "alias": getattr(g, "alias", None),
                "bins": [it.name for it in g.bins],
                "dbusServices": {"exported": g.exported_services, "removed": g.removed_services},
                "systemdUnits": sorted(getattr(g, "rewritten_units", set())),
                "autostart": [it.desktop_id for it in g.autostart],
                "heuristicCandidates": (g.res or {}).get("heuristicCandidates", []),
                # the package's own ID in another case, granted own
                # (appid.own_id_variants)
                "ownIdVariants": [] if g.passthrough else (g.res or {}).get("ownIdVariants", []),
                # own IDs refused at step 6a, with the reason (report CHECK)
                "refusedOwnIds": []
                if g.passthrough
                else [
                    {"id": c, "reason": appid_mod.own_id_refusal(self.db, c)}
                    for c in (g.res or {}).get("refusedOwnIds", [])
                ],
                # the package's other IDs that the profile does not let it
                # own (appid.other_declared_ids; report CHECK)
                "declaredIdsNotOwned": self.declared_ids_not_owned(g),
                # session services of directly linked packages the profile
                # hides (report CHECK; dependency_services)
                "dependencyServices": self.dependency_services(g),
                "escapeGrantsDropped": [
                    d["value"]
                    for d in g.dropped
                    if d.get("reason", "").startswith("host-escape grant")
                ],
                "escapeTrayNamesKept": list(
                    dict.fromkeys(
                        k
                        for d in g.dropped
                        if d.get("reason", "").startswith("host-escape grant")
                        for k in d.get("kept", [])
                    )
                ),
                # writable Flathub grants of files that other programs may
                # run code from (report NOTE; security-tradeoffs.md 4.3)
                "escapeGrantsKept": list(g.escape_grants_kept),
                # meta.sourceProvenance and how the report shows it
                # (security-tradeoffs.md 4.13): source, binary or unknown
                "sourceProvenance": src_prov,
                "provenance": source_provenance(src_prov),
                "broadGrants": list(g.broad_grants),
                # docs/security-tradeoffs.md 4.11: the signals that name a
                # Flathub match, whether its ID is confirmed, and the
                # identity-gated grants withheld for want of it (report
                # CHECK, with the line that confirms it)
                "identitySignals": list((g.res or {}).get("signals") or []),
                "identityConfirmed": bool((g.res or {}).get("confirmed")),
                "identityWithheld": [] if g.passthrough else list(g.identity_withheld),
                # the option that confirms it: the group's package-name entry
                # (the appId override is read from there, resolve_group)
                "identityConfirmOption": self.option_name(self.group_pname(g), "appId")
                if g.identity_withheld and not g.passthrough
                else None,
                # host/host-root grants from any layer (report CHECK: not
                # meaningfully sandboxed)
                "hostGrants": list(g.host_grants),
                # grants that reach the session's password stores
                # (security-tradeoffs.md 4.18; report NOTE)
                "secretService": [] if g.passthrough else self.secret_service(g),
                # the multiarch seccomp filter and the layers that granted
                # it (seccomp/README.md; the report says CHECK); null: off
                "multiarch": {"from": list(g.multiarch_from)}
                if g.multiarch_from and not g.passthrough
                else None,
                "eol": self.eol_notice(g),
                "userHomeGrants": list(g.user_home_grants),
                "runtimeDirGrants": list(g.runtime_dir_grants),
                # writable grants that reach ~/.local/share/flatnix/overrides
                # (the report lists them while runtimeOverrides is on)
                "overrideDirGrants": [] if g.passthrough else list(g.override_dir_grants),
                "innerSandboxDisabled": self.inner_sandbox_disabled(g),
                "hostTheming": None if g.passthrough else self.group_host_theming(g),
                "x11": getattr(g, "x11", None),
                # 32-bit programs without multiarch (report CHECK); null:
                # not searched
                "compatPrograms": None if g.passthrough else getattr(g, "compat_programs", None),
                "landlock": getattr(g, "landlock", None),
                # profile options.ioUring (docs/security-tradeoffs.md 1.5)
                "ioUring": None if g.passthrough else self.option(g, "ioUring"),
                # profile options.dynamicLauncher (architecture.md 6.7)
                "dynamicLauncher": None if g.passthrough else self.option(g, "dynamicLauncher"),
                # profile options.ephemeral and options.limits
                # (docs/configuration.md, "Ephemeral runs", "Resource limits")
                "ephemeral": None if g.passthrough else self.option(g, "ephemeral"),
                "limits": None if g.passthrough else (self.limits(g) or None),
                "layers": (g.profile or {}).get("match", {}).get("layers", []),
                "launcher": g.launcher,
                "launcherDefault": g.launcher_default,
                "launcherTrusted": g.launcher_trusted,
                "launcherTargets": list(g.launcher_targets),
                "evidence": list(g.evidence),
                "otherBubblewrap": [] if g.passthrough else list(g.other_bwrap),
                # programs that only hand a link to a URL opener (report
                # NOTE instead of the unknown app's CHECK), or None
                "urlOpener": (
                    None
                    if g.passthrough or not g.owners
                    else url_opener(self.group_programs(g), self.group_roots(g), self.program_name)
                ),
                # the `apps.<pname>` key that applies to the group
                "pname": self.group_pname(g) if g.owners else None,
                # profile options.spawn (docs/spawn.md 5.1); null: none
                "spawn": self.spawn_access(g) if g.owners and not g.passthrough else None,
                # whether that access comes from apps.<name>.spawn
                "spawnPerApp": bool(
                    g.owners and not g.passthrough and self.spawn_access_per_app(g)
                ),
            }
            if g.narrowing is not None and not g.passthrough:
                # strictness = "narrowed" (docs/security-tradeoffs.md 4.14);
                # absent when off, so that the default manifest is unchanged
                d["narrowing"] = g.narrowing
            if g.inner and not g.passthrough:
                d["innerSandbox"] = "zypak" if g.inner[3] == "zypak" else "disabled"
            if g.inner:
                d["chromiumKind"] = g.inner[0]
            if g.engine:
                d["engine"] = self.engine_evidence(g)
                # a Chromium host that asks for a tray name the final
                # profile refuses (report CHECK)
                ctx = getattr(g, "ctx", None)
                tray = (
                    tray_name_not_granted(g.engine.tray_name, ctx)
                    if ctx is not None and not g.passthrough
                    else None
                )
                if tray:
                    d["trayNameNotGranted"] = tray
            if g.gecko and not g.passthrough:
                d["gecko"] = True
            if g.userns and not g.passthrough:
                d["userNamespaces"] = True
                # the identity caveat of docs/apps.md, "Firefox-based
                # browsers", for the report's CHECK
                ctx = getattr(g, "ctx", None)
                d["userNamespacesIdentity"] = self.userns_identity_grants(
                    g.profile
                    or ({"permissions": {"context": ctx.profile_context()}} if ctx else None),
                    # classify runs build no profile options: the global one
                    ((self.spec.get("profileDefaults") or {}).get("options") or {}).get(
                        "waylandSecurityContext"
                    ),
                )
                if g.userns_withheld:
                    d["userNamespacesWithheld"] = list(g.userns_withheld)
            if self.is_fhs_group(g) and not g.passthrough:
                # from the spec, not the profile: classify mode (the report)
                # builds no fhs profile section
                dropped, check = self.fhs_dropped()
                d["fhs"] = {
                    "rootfs": self.fhs_env["rootfs"],
                    "multiArch": bool(self.fhs_env.get("multiArch")),
                    "dropped": dropped,
                    "check": check,
                    "multiarchFilter": self.fhs_multiarch_filter(g.profile or {}),
                }
            if g.passthrough:
                d["passthrough"] = g.passthrough
            groups.append(d)
        return {
            "schemaVersion": 1,
            "package": self.pkg["name"],
            "decision": self.decision,
            "reason": self.reason,
            "groups": groups,
            "unwrappedBins": self.unwrapped_bins,
            # packages in this one that stay as they are, with every file
            "unwrappedMembers": self.unwrapped_members if self.decision == "wrapped" else [],
            # security-tradeoffs.md 5.8 (the report's CHECK and NOTE)
            "systemUnits": sorted({it.rel for it in self.system_units}),
            "udevRules": sorted(set(self.udev_rules)),
            "leftOut": [
                {"file": rel, "reason": why}
                for rel, why in sorted({it.rel: why for it, why in self.left_out}.items())
            ],
            "droppedPropagated": self.dropped_propagated,
            "swept": self.swept,
            "exports": self.exports,
            "ignoredMarkers": sorted(getattr(self, "ignored_markers", [])),
            "unsandboxedGui": self.unsandboxed_gui,
            "chromiumSandbox": self.chromium,
            "desktopComponents": {
                "mode": self.component_mode,
                "detected": [
                    {
                        "owner": self.pkg["name"] if o == SELF else store_name(o),
                        # the name `exclude` takes to exempt it
                        "pname": parse_drv_name(self.pkg["name"] if o == SELF else store_name(o))[
                            0
                        ],
                        "evidence": ev,
                        "sandboxed": self.decision == "wrapped"
                        and any(o in g.owners for g in self.groups if not g.passthrough),
                    }
                    for o, ev in sorted(self.components.items(), key=lambda kv: str(kv[0]))
                ],
            },
            "launcherOnly": self.launcher_only,
            # security-tradeoffs.md 5.6: the report's CHECK
            "foreignWrappers": sorted(
                self.pkg["name"] if r == SELF else store_name(r) for r in self.foreign_wrappers
            ),
        }


def _sq(s):
    if re.match(r"^[A-Za-z0-9_@%+=:,./-]+\Z", s):
        return s
    return "'" + s.replace("'", "'\\''") + "'"


# ---------------------------------------------------------------------------
# filesystem output


class Mirror:
    """cp -rs semantics: real directories, files as symlinks to the source
    path, symlinks copied verbatim. Writes resolve in-output relative
    symlinks and materialize foreign directory symlinks."""

    def __init__(self, src, dst):
        self.src = src
        self.dst = dst
        self.written = set()
        # a directory inside a store path (Plan.output_files) is not as deep
        # as the wrapper
        self.nested = store_root(src) not in (src, None)

    def build(self):
        os.mkdir(self.dst)
        for dirpath, dirnames, filenames in os.walk(self.src):
            rel = os.path.relpath(dirpath, self.src)
            outdir = self.dst if rel == "." else os.path.join(self.dst, rel)
            keep = []
            for d in dirnames:
                sp = os.path.join(dirpath, d)
                if os.path.islink(sp):
                    os.symlink(self._link(sp, rel), os.path.join(outdir, d))
                else:
                    os.mkdir(os.path.join(outdir, d))
                    keep.append(d)
            dirnames[:] = keep
            for f in filenames:
                sp = os.path.join(dirpath, f)
                if os.path.islink(sp):
                    os.symlink(self._link(sp, rel), os.path.join(outdir, f))
                else:
                    os.symlink(sp, os.path.join(outdir, f))

    def _link(self, sp, rel):
        """The target of link `sp`, which is in directory `rel` of the
        source, for its copy: absolute when a relative one leads out of a
        nested source."""
        link = os.readlink(sp)
        if link.startswith("/") or not self.nested:
            return link
        depth = 0 if rel == "." else len(rel.split("/"))
        for part in link.split("/"):
            depth += {"": 0, ".": 0, "..": -1}.get(part, 1)
            if depth < 0:
                at = os.path.join(os.path.dirname(sp), link)
                return os.path.join(realpath(os.path.dirname(at)), os.path.basename(at))
        return link

    def _materialize(self, outdir):
        """Replace a symlink-to-directory with a real dir of symlinks."""
        target = realpath(outdir)
        link = os.readlink(outdir)
        base = (
            link
            if link.startswith("/")
            else os.path.normpath(os.path.join(os.path.dirname(outdir), link))
        )
        os.unlink(outdir)
        os.mkdir(outdir)
        for e in sorted(os.listdir(target)):
            sp = os.path.join(target, e)
            if os.path.islink(sp):
                t = os.readlink(sp)
                if not t.startswith("/"):
                    t = os.path.normpath(os.path.join(target, t))
                os.symlink(t, os.path.join(outdir, e))
            else:
                os.symlink(os.path.join(base, e), os.path.join(outdir, e))

    def resolve(self, rel, create_dirs=True):
        """Return the real output path for `rel` with all parent components
        being real directories inside dst."""
        parts = [p for p in rel.split("/") if p not in ("", ".")]
        cur = self.dst
        i = 0
        hops = 0
        while i < len(parts) - 1:
            nxt = os.path.join(cur, parts[i])
            if os.path.islink(nxt):
                t = os.readlink(nxt)
                if not t.startswith("/"):
                    cand = os.path.normpath(os.path.join(cur, t))
                    if cand == self.dst or cand.startswith(self.dst + "/"):
                        hops += 1
                        if hops > 40:
                            raise BuildError(f"symlink loop at {nxt}")
                        newrel = (
                            os.path.relpath(cand, self.dst).split("/") if cand != self.dst else []
                        )
                        parts = newrel + parts[i + 1 :]
                        cur = self.dst
                        i = 0
                        continue
                if os.path.isdir(nxt):
                    self._materialize(nxt)
                else:
                    raise BuildError(f"cannot write below non-directory {nxt}")
            elif not os.path.exists(nxt):
                if not create_dirs:
                    return None
                os.mkdir(nxt)
            cur = nxt
            i += 1
        return os.path.join(cur, parts[-1])

    def write(self, rel, content, mode):
        p = self.resolve(rel)
        if p in self.written:
            return p
        if os.path.lexists(p):
            if os.path.isdir(p) and not os.path.islink(p):
                raise BuildError(f"refusing to overwrite directory {p}")
            os.unlink(p)
        with open(p, "w", encoding="utf-8", errors="surrogateescape") as f:
            f.write(content)
        os.chmod(p, mode)
        self.written.add(p)
        return p

    def materialize(self, rel):
        """Give the linked directory `rel` a place of its own."""
        p = self.resolve(rel, create_dirs=False)
        if p and os.path.islink(p) and os.path.isdir(p):
            self._materialize(p)

    def remove(self, rel, written=False):
        p = self.resolve(rel, create_dirs=False)
        if p and os.path.lexists(p) and (written or p not in self.written):
            self._remove(p)

    def remove_tree(self, rel):
        p = self.resolve(rel, create_dirs=False)
        if p and os.path.lexists(p):
            self._remove(p)

    @staticmethod
    def _remove(p):
        # a directory can have the name of a launch file
        if os.path.isdir(p) and not os.path.islink(p):
            shutil.rmtree(p)
        else:
            os.unlink(p)


def write_outputs(plan):
    """Materialize the wrapper outputs."""
    if plan.decision != "wrapped":
        # passthrough: plain symlinks, unless propagated packages need rewriting
        plan.writes = {}
        plan.removes = {}
        plan.tree_removes = {}
        plan.materialize = {}
        plan.plan_propagated()
    touched = set(plan.writes) | set(plan.removes) | set(plan.tree_removes) | set(plan.materialize)
    if plan.decision == "wrapped":
        touched.add(plan.primary)
    mirrors = {}
    for o, outp in plan.out.items():
        src = plan.orig.get(o)
        if src is None:
            raise BuildError(f"output {o} has no original counterpart")
        if o not in touched:
            os.symlink(plan.given[o], outp)
            continue
        if not os.path.isdir(src):
            # never the original in place of a wrapper
            raise BuildError(
                f"{plan.pkg['name']}: output {o} is not a directory ({plan.given[o]}), so it"
                " cannot hold the wrapper of the package's app"
            )
        m = mirrors[o] = Mirror(src, outp)
        m.build()
        for rel in plan.materialize.get(o, []):
            m.materialize(rel)
        for rel in plan.tree_removes.get(o, []):
            m.remove_tree(rel)
        for rel in plan.removes.get(o, []):
            m.remove(rel)
        for rel, content, mode in plan.writes.get(o, []):
            m.write(rel, content, mode)
    if plan.decision == "wrapped":
        remove_unlaunched_units(plan, mirrors)
        for o, m in mirrors.items():
            reconnect_links(plan, o, m)
    if plan.decision == "wrapped" and plan.primary in mirrors:
        m = mirrors[plan.primary]
        for g in plan.groups:
            if g.passthrough:
                continue
            m.write(g.closure_rel, "".join(p + "\n" for p in g.store_closure), 0o444)
            m.write(g.profile_rel, to_json(g.profile), 0o444)
        m.write(MANIFEST_REL, to_json(plan.manifest()), 0o444)
    return plan


def reconnect_links(plan, o, m):
    """Mirror copies a relative link as it is, so it leads to the wrapper's
    own files. Where the wrapper leaves out what it leads to (an icon in
    share/<app>), the link gets the original file as its target, if that is
    plain data. A linked directory becomes one with such links."""
    base = plan.orig[o]
    lost = []
    for d, names, others in os.walk(m.dst):
        for p in (os.path.join(d, n) for n in names + others):
            if os.path.islink(p) and not (os.readlink(p).startswith("/") or os.path.exists(p)):
                lost.append(os.path.relpath(p, m.dst))
    gone = [os.path.normpath(r) for r in plan.removes.get(o, []) + plan.tree_removes.get(o, [])]
    # systemd and udev start programs from here, and check_units is done
    gone += ["lib/systemd", "lib/udev", *UNIT_DIRS]

    def original(rel):
        """The file that link `rel` leads to, or None if it stays out."""
        real, off = _follow(base, rel, [0])
        images_only = export_rule(rel) == ("share/icons", "images")
        if (
            off
            or any(rel == r or rel.startswith(r + "/") for r in gone)
            or (images_only and not rel.lower().endswith(ICON_IMAGE_SUFFIXES))
        ):
            return None
        return real if is_plain_data(real) else None

    n = 0
    for rel in sorted(lost):
        top = os.path.join(base, rel)
        if not os.path.exists(top) or _follow(base, rel, [0])[1]:
            continue
        away = set()  # nothing outside the store is visited
        found = {}
        for p in _walk_tree(top, away) if os.path.isdir(top) else [top]:
            at = os.path.relpath(p, base)
            if os.path.isfile(p):
                found[at] = original(at)
            elif os.path.islink(p) and os.path.exists(p) and _follow(base, at, [0])[1]:
                away.add(p)
        found = {at: real for at, real in found.items() if real}
        if found:
            os.unlink(os.path.join(m.dst, rel))
        for at, real in found.items():
            os.makedirs(os.path.dirname(os.path.join(m.dst, at)), exist_ok=True)
            os.symlink(real, os.path.join(m.dst, at))
        n += len(found)
    if n:
        log(f"{n} link(s) lead to the original files, which the wrapper leaves out")


def remove_unlaunched_units(plan, mirrors):
    """Remove what Plan.check_units finds in the finished outputs."""
    for o, outp in plan.out.items():
        # taking a file out of a linked directory gives that directory a
        # place of its own, so what is left is checked again
        for _ in range(len(UNIT_DIRS) + 2):
            found = list(plan.check_units(o))
            if not found:
                break
            if o not in mirrors:
                os.unlink(outp)
                mirrors[o] = Mirror(plan.orig[o], outp)
                mirrors[o].build()
            for rel, g in found:
                log(f"{rel}: removing a unit that does not start through the launcher")
                mirrors[o].remove(rel, written=True)
                g.dropped.append(
                    {
                        "kind": "systemd-unit",
                        "value": rel,
                        "reason": "removed: it does not start through the launcher",
                    }
                )
        else:
            raise BuildError(f"{outp}: units that do not start through the launcher remain")


def write_profile_only(plan, outdir):
    os.makedirs(outdir)
    for g in plan.groups:
        if g.passthrough:
            continue
        with open(os.path.join(outdir, g.closure_rel), "w") as f:
            f.write("".join(p + "\n" for p in g.store_closure))
        with open(os.path.join(outdir, g.profile_rel), "w", encoding="utf-8") as f:
            f.write(to_json(g.profile))
    with open(os.path.join(outdir, "manifest.json"), "w", encoding="utf-8") as f:
        f.write(to_json(plan.manifest()))
