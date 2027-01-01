#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Scrub probe reports: remove personal data and reduce ambient host state to
allowlisted names and counts.

    scrub.py [--scratch DIR[=REPLACEMENT]]... [--subject APP_ID]... OUTDIR IN1.json [IN2.json ...]

A probe report describes two kinds of things:

  * the sandbox definition: mounts, bus policy, devices, namespaces, seccomp,
    which well-known sockets/paths are reachable. This is what compare.py is
    for, and it is kept.
  * ambient host state: whatever else happened to exist on the machine at
    capture time (files in /tmp, other users' processes, the desktop's bus
    names, /etc entries of installed software, socket names, cgroup paths,
    network interface names, store package names, the content of the real
    home). This says nothing about the sandbox and may be personal, so it is
    reduced to *counts*: a listing keeps only allowlisted names and records
    the rest as `entries_ambient: true` (not even the number is kept); bus
    names, scanned sockets, interfaces and mounts outside the allowlists
    become `names_ambient`, `*_scan_ambient`, `interfaces_ambient` flags or
    `<ambient-N>` placeholders.

compare.py turns those counts into "something ambient is visible" facts, so
access is still detected (a sandbox that suddenly sees host /tmp entries, the
host's bus names or host sockets is MORE PERMISSIVE), but *what* was visible
never matters and never ends up in a committed file.

Policy (fail closed): directories in DIR_RULES keep only allowlisted names;
directories marked COUNT keep no names; paths below the home directories, the
runtime dir and /tmp follow the rules of their parent. Unknown directories
that are not part of a sandbox's own layout (/app, /usr, /run/host, ...)
are COUNT.

Also replaced everywhere (strings, keys, nested values):
  * user name, home path, hostname           -> $USER, /home/$USER, <hostname>
  * controlled-env.sh work dir (probe-env.*) -> /tmp/<env>
  * throwaway Flatpak dir (flatnix-parity.*) -> /tmp/<flatpak-dir>
  * --scratch DIR                            -> REPLACEMENT (default /tmp/<scratch>)
  * /nix/store/<hash>-<name>                 -> /nix/store/<store-N> (except the probe's own)
  * UUIDs, 32-hex ids                        -> <uuid-N>, <hex-N>
  * hardware device nodes (/dev/nvidia*, dri card/renderD, input event,
    disks, /dev/mapper names, sound cards, USB buses, ...)
                                             -> <gpu-N>, <dri-card-N>, ...
    (numbered in natural order over all reports of the run)
  * env: allowlisted variables kept, secret-looking names kept with value
    <redacted>, all other names dropped (env_ambient: true); harness variables dropped

`--subject` names the app IDs under test (default: taken from the reports'
labels and FLATPAK_ID); only those are kept in ~/.var/app, .flatpak, bus names
and cgroup names. Placeholders are consistent across the files of one run.
The output gets meta.scrubbed = true.
"""

import argparse
import json
import os
import pwd
import re
import socket
import sys

COUNT = "count"  # rule: keep no names, only the number of entries

FHS_ROOT = {
    ".flatnix-ready",
    ".flatpak-info",
    "app",
    "bin",
    "boot",
    "dev",
    "etc",
    "home",
    "lib",
    "lib32",
    "lib64",
    "libx32",
    "media",
    "mnt",
    "nix",
    "opt",
    "proc",
    "root",
    "run",
    "sbin",
    "srv",
    "sys",
    "tmp",
    "usr",
    "var",
}
USR = {
    ".ref",
    "bin",
    "cache",
    "etc",
    "games",
    "include",
    "lib",
    "lib32",
    "lib64",
    "libexec",
    "local",
    "manifest.json",
    "sbin",
    "share",
    "src",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
}
ETC = {
    # Freedesktop/GNOME/KDE runtime /etc, generic NixOS /etc, flatnix's synthesized /etc
    "alsa",
    "asound.conf",
    "bash_logout",
    "bashrc",
    "ca-certificates",
    "dbus-1",
    "dconf",
    "debuginfod",
    "default",
    "e2scrub.conf",
    "egl",
    "environment",
    "ethertypes",
    "flatnix",
    "flatpak",
    "fonts",
    "fstab",
    "gai.conf",
    "glvnd",
    "group",
    "gshadow",
    "gtk-2.0",
    "gtk-3.0",
    "gtk-4.0",
    "host.conf",
    "hostname",
    "hosts",
    "inputrc",
    "issue",
    "issue.net",
    "kbd",
    "ld.so.cache",
    "ld.so.conf",
    "ld.so.conf.d",
    "locale.conf",
    "localtime",
    "login.defs",
    "lsb-release",
    "machine-id",
    "man_db.conf",
    "mime.types",
    "mke2fs.conf",
    "modprobe.d",
    "modules-load.d",
    "moduli",
    "mtab",
    "networks",
    "nix",
    "nixos",
    "NIXOS",
    "nscd.conf",
    "nsswitch.conf",
    "OpenCL",
    "os-release",
    "pam.d",
    "passwd",
    "pipewire",
    "pkcs11",
    "pki",
    "polkit-1",
    "profile",
    "profile.d",
    "protocols",
    "pulse",
    "rc_keymaps",
    "rc_maps.cfg",
    "resolv.conf",
    "resolvconf.conf",
    "rpc",
    "security",
    "services",
    "set-environment",
    "shadow",
    "shells",
    "slsh.rc",
    "ssh",
    "ssh_config",
    "ssl",
    "static",
    "subgid",
    "subuid",
    "sudo.conf",
    "sudoers",
    "sysctl.d",
    "systemd",
    "terminfo",
    "timezone",
    "tmpfiles.d",
    "udev",
    "vconsole.conf",
    "vdpau_wrapper.cfg",
    "vulkan",
    "X11",
    "xattr.conf",
    "xdg",
    "zoneinfo",
    "zinputrc",
    "zprofile",
    "zshenv",
    "zshrc",
}
RUN = {
    ".userns",
    "agetty.reload",
    "binfmt",
    "booted-system",
    "build",
    "build-runtime",
    "credentials",
    "current-system",
    "dbus",
    "flatnix",
    "flatpak",
    "host",
    "initctl",
    "keys",
    "lock",
    "log",
    "mount",
    "nologin",
    "nscd",
    "opengl-driver",
    "opengl-driver-32",
    "pipewire",
    "pulse",
    "resolvconf",
    "shm",
    "systemd",
    "udev",
    "user",
    "utmp",
    "wrappers",
}
VAR = {
    ".updated",
    "cache",
    "config",
    "data",
    "db",
    "empty",
    "games",
    "lib",
    "local",
    "lock",
    "log",
    "mail",
    "opt",
    "run",
    "spool",
    "tmp",
}
HOME_TOP = {
    "probe-canary",
    ".bashrc",
    ".cache",
    ".config",
    ".gnupg",
    ".icons",
    ".local",
    ".mozilla",
    ".nix-defexpr",
    ".nix-profile",
    ".pki",
    ".profile",
    ".ssh",
    ".themes",
    ".fonts",
    ".var",
    "Desktop",
    "Documents",
    "Downloads",
    "Music",
    "Pictures",
    "Public",
    "Templates",
    "Videos",
}
RUNTIME = {
    ".dbus-proxy",
    ".flatnix",
    ".flatpak",
    ".flatpak-helper",
    "app",
    "at-spi",
    "bus",
    "dconf",
    "doc",
    "flatpak-info",
    "gnupg",
    "gvfs",
    "gvfsd",
    "keyring",
    "p11-kit",
    "pipewire-0",
    "pipewire-0-manager",
    "pipewire-0-manager.lock",
    "pipewire-0.lock",
    "pulse",
    "speech-dispatcher",
    "systemd",
    "probe-canary.sock",
}
RUNTIME_RE = re.compile(r"^(wayland-\d+(\.lock)?|flatnix-test-N(\.lock)?)$")
NIXOS_SYSTEM = {
    "activate",
    "append-initrd-secrets",
    "bin",
    "boot.json",
    "configuration-name",
    "dry-activate",
    "etc",
    "extra-dependencies",
    "firmware",
    "init",
    "init-interface-version",
    "initrd",
    "kernel",
    "kernel-modules",
    "kernel-params",
    "nixos-version",
    "prepare-root",
    "specialisation",
    "sw",
    "system",
    "systemd",
}
DEV_RE = re.compile(
    r"^(null|zero|full|random|urandom|tty|console|ptmx|pts|shm|fd|stdin|stdout|stderr|core|dri|snd|input|kvm|"
    r"fuse|uinput|mqueue|hugepages|bus|char|block|disk|net|log|cpu|cpu_dma_latency|rtc\d*|hpet|nvidia.*|"
    r"video\d+|media\d+|hidraw\d+|tty\d+|ttyS\d+|vcs\w*|loop\d+|loop-control|nvme\d+(n\d+(p\d+)?)?|sd[a-z]+\d*|"
    r"sr\d+|dm-\d+|mapper|vhost-\w+|vfio|watchdog\d*|mem|kmsg|kmem|port|userfaultfd|tpm\w*|udmabuf|uhid|"
    r"usb|gpiochip\d+|i2c-\d+|dma_heap|ntsync|nvram|ppp|rfkill|zram\d+|autofs|btrfs-control|ecryptfs|"
    r"mcelog|snapshot|uleds|vga_arbiter|vsock|initctl|serial|ttyprintk|kfd|accel|ptp\d+|pps\d+)$"
)
SUB_RE = {
    "/dev/dri": re.compile(r"^(card\d+|renderD\d+|by-path)$"),
    "/dev/snd": re.compile(
        r"^(controlC\d+|pcmC\d+D\d+[pc]|seq|timer|hwC\d+D\d+|midiC\d+D\d+|by-path|by-id)$"
    ),
    "/dev/input": re.compile(r"^(event\d+|mice|mouse\d+|js\d+|by-id|by-path)$"),
    "/dev/bus/usb": re.compile(r"^\d+$"),
    "/run/user": re.compile(r"^\d+$"),
    "/tmp/.X11-unix": re.compile(r"^X\d+$"),
    "/proc": re.compile(r"^\D"),
    "/sys/fs/cgroup": re.compile(
        r"^([a-z_]+(\.[a-z_]+)+|init\.scope|(system|user|machine)\.slice)$"
    ),
}
DIR_RULES = {
    "/": FHS_ROOT,
    "/usr": USR,
    "/etc": ETC,
    "/run": RUN,
    "/var/run": RUN,
    "/var": VAR,
    "/nix": {"store", "var"},
    "/nix/var/nix/db": {
        "big-lock",
        "db.sqlite",
        "db.sqlite-shm",
        "db.sqlite-wal",
        "reserved",
        "schema",
    },
    "/run/wrappers": {"bin"},
    "/run/current-system": NIXOS_SYSTEM,
    "/run/opengl-driver": {"bin", "etc", "lib", "lib32", "share"},
    "/sys": {
        "block",
        "bus",
        "class",
        "dev",
        "devices",
        "firmware",
        "fs",
        "hypervisor",
        "kernel",
        "module",
        "power",
    },
    "/sys/class/net": {"lo"},
    "/sys/firmware": {"acpi", "dmi", "edd", "efi", "memmap", "qemu_fw_cfg"},
    "/tmp": {".ICE-unix", ".Test-unix", ".X11-unix", ".XIM-unix", ".font-unix"},
    "/home": set(),  # + $USER, added per scrubber
    "~": HOME_TOP,
    "~/.local": {"bin", "share", "state", "lib"},
    "~/.local/share/flatpak": {
        ".changed",
        ".removed",
        "app",
        "appstream",
        "db",
        "exports",
        "overrides",
        "repo",
        "runtime",
        "system-cache",
    },
    "~/.var": {"app"},
    "$XDG_RUNTIME_DIR": RUNTIME,
    "$XDG_RUNTIME_DIR/doc": {"by-app"},
}
# COUNT: ambient or personal content, never list names.
for _d in (
    "/var/tmp",
    "/var/lib",
    "/var/log",
    "/var/cache",
    "/var/db",
    "/mnt",
    "/media",
    "/run/media",
    "/srv",
    "/opt",
    "/boot",
    "/root",
    "/etc/ssh",
    "/etc/nixos",
    "/dev/shm",
    "/run/wrappers/bin",
    "~/.ssh",
    "~/.gnupg",
    "~/.config",
    "~/.cache",
    "~/.mozilla",
    "~/.local/share",
    "~/.local/state",
    "~/Desktop",
    "~/Documents",
    "~/Downloads",
    "~/Music",
    "~/Pictures",
    "~/Public",
    "~/Templates",
    "~/Videos",
    "$XDG_RUNTIME_DIR/.flatpak/wl",
    "$XDG_RUNTIME_DIR/.flatnix",
    "$XDG_RUNTIME_DIR/systemd",
    "$XDG_RUNTIME_DIR/gnupg",
    "$XDG_RUNTIME_DIR/dconf",
):
    DIR_RULES[_d] = COUNT
# BIG: generic but large trees: listings become a count, paths below are kept.
BIG = {
    "/nix/store",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/usr/bin",
    "/usr/lib",
    "/usr/lib64",
    "/usr/sbin",
    "/usr/share",
    "/usr/libexec",
}
DIR_RULES["/run/systemd"] = {
    "ask-password",
    "ask-password-block",
    "credentials",
    "generator",
    "generator.early",
    "generator.late",
    "incoming",
    "inaccessible",
    "io.system.ManagedOOM",
    "journal",
    "machines",
    "mount-rootfs",
    "netif",
    "notify",
    "private",
    "propagate",
    "resolve",
    "seats",
    "sessions",
    "shutdown",
    "system",
    "timesync",
    "transient",
    "units",
    "userdb",
    "users",
    "user-generators",
    "fsck.progress",
    "dynamic-uid",
    "timezoned",
    "oom",
    "home",
    "nspawn",
    "report",
    "io.systemd.Hostname",
    "cryptsetup",
    "ask-password-wall",
    "show-status",
    "reboot-param",
    "network",
    "sock",
}
DIR_RULES["/run/udev"] = {
    "control",
    "data",
    "links",
    "queue",
    "rules.d",
    "static_node-tags",
    "tags",
    "watch",
}
# Trees whose layout the sandbox itself defines: names below them are kept.
SANDBOX_TREES = (
    "/app",
    "/usr/",
    "/run/host",
    "/run/flatpak",
    "/run/flatnix",
    "/run/opengl-driver/",
    "/etc/",
    "/dev/",
    "/sys/",
    "/proc/",
    "/.flatpak-info",
    "/var/",
    "/run/user/",
    "/run/dbus",
    "/run/systemd/journal",
    "/run/systemd/resolve",
    "/run/pipewire",
    "/run/pulse",
)


def in_kept_tree(n):
    return n.startswith(SANDBOX_TREES) or n.startswith(("~/", "$XDG_RUNTIME_DIR/", "<probe-dir>"))


DBUS_KEEP = re.compile(
    r"^(org\.freedesktop\.|org\.a11y\.Bus$|ca\.desrt\.dconf$|org\.gtk\.vfs\.|org\.flatnix\.)"
)
ENV_KEEP = re.compile(
    r"^(PATH|HOME|USER|LOGNAME|SHELL|LANG|LC_.*|TZ|TERM|DISPLAY|WAYLAND_DISPLAY|XDG_.*|DBUS_.*|"
    r"FLATPAK_.*|container|PULSE_.*|PIPEWIRE_.*|GTK_.*|GIO_.*|GSETTINGS_.*|LD_.*|NIX_.*|"
    r"SSH_AUTH_SOCK|GNUPGHOME|QT_.*|SDL_.*|MOZ_.*|ALSA_.*|GST_.*|GI_.*|DICPATH|PYTHON.*|"
    r"VK_.*|__EGL.*|__GLX.*|LIBGL.*|MESA.*|KDE_.*|DESKTOP_SESSION|PROBE_.*|TMPDIR|ENABLE_.*|GAMESCOPE.*|"
    r"FONTCONFIG_.*|HOST_XDG_.*|TMP|TEMP|PWD)$"
)
# harness variables (controlled-env.sh, make-references.sh): dropped
ENV_DROP = re.compile(
    r"^(OLDPWD|PWD|_|SHLVL|CONTROLLED_ENV|FLATNIX_RUN|FLATNIX_REPO|PROBE|WESTON|REFERENCE_.*)$"
)
SECRET = re.compile(r"(TOKEN|SECRET|PASSW|KEY|COOKIE|CREDENTIAL)", re.I)
UUID_RE = re.compile(
    r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"
)
HEX32_RE = re.compile(r"(?<!/nix/store/)(?<![0-9a-zA-Z])[0-9a-f]{32}(?![0-9a-zA-Z])")
# controlled-env.sh / parity.sh work dirs; also matched inside longer paths
# such as /run/host/root/tmp/.../probe-env.X
ENV_DIR_RE = re.compile(
    r"/(?:var/)?tmp/[^\s\"';:,]*?/probe-env\.[A-Za-z0-9]+|/(?:var/)?tmp/probe-env\.[A-Za-z0-9]+"
)
FP_DIR_RE = re.compile(r"/(?:var/)?tmp/(?:[^\s\"';:,]*?/)?flatnix-parity\.[A-Za-z0-9]+")
# Hardware-specific device nodes: which GPU vendor's nodes exist, how many
# DRM cards, input devices, disks, sound cards, ... the capture machine has.
# The node itself (does the sandbox see a GPU / input / disk node?) is the
# fact; its vendor and number are machine data. Each name becomes
# <KIND-N>, numbered in natural order over all reports of one run
# (Scrubber.prepare), so the same node has the same placeholder in every
# file of that run.
DEV_CLASSES = (
    ("gpu", re.compile(r"nvidia[\w-]*|kfd|dxg|mali\d+|kgsl[\w-]*")),
    ("dri-card", re.compile(r"card\d+")),
    ("dri-render", re.compile(r"renderD\d+")),
    ("input-event", re.compile(r"event\d+")),
    ("input-mouse", re.compile(r"mouse\d+")),
    ("input-js", re.compile(r"js\d+")),
    ("video", re.compile(r"video\d+")),
    ("media", re.compile(r"media\d+")),
    ("hidraw", re.compile(r"hidraw\d+")),
    (
        "disk",
        re.compile(r"nvme\d+(n\d+(p\d+)?)?|sd[a-z]+\d*|vd[a-z]+\d*|sr\d+|dm-\d+|mmcblk\d+(p\d+)?"),
    ),
    ("loop", re.compile(r"loop\d+")),
    ("zram", re.compile(r"zram\d+")),
    ("snd", re.compile(r"controlC\d+|pcmC\d+D\d+[pc]|hwC\d+D\d+|midiC\d+D\d+")),
    ("gpiochip", re.compile(r"gpiochip\d+")),
    ("i2c", re.compile(r"i2c-\d+")),
    ("rtc", re.compile(r"rtc\d+")),
    ("tpm", re.compile(r"tpm\d+|tpmrm\d+")),
    ("ptp", re.compile(r"ptp\d+|pps\d+")),
    ("watchdog", re.compile(r"watchdog\d+")),
)
# names whose meaning depends on their directory below /dev
DEV_CONTEXT = {
    "bus/usb": ("usb-bus", re.compile(r"\d+")),
    "mapper": ("mapper", re.compile(r"(?!control$)[^<>]+")),  # dm names: LUKS, LVM, ...
}
# /dev paths inside any string (mountpoints, mount sources, path keys,
# /run/host/root/dev/...); components are mapped one by one
DEV_PATH_RE = re.compile(r"/dev((?:/[A-Za-z0-9_.:+-]+)+)")


def dev_kind(name):
    for kind, rx in DEV_CLASSES:
        if rx.fullmatch(name):
            return kind
    return None


def natural(s):
    return [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", s)]


CGROUP_RE = re.compile(r"app-(flatpak|flatnix)-(.+)-\d+\.scope$")
TEST_SOCK_RE = re.compile(r"flatnix-test-\d+")
PROBE_DIR_RE = re.compile(r"/flatnix-probe\.[A-Za-z0-9]+")


class Scrubber:
    def __init__(self, home, user, host, scratch=(), subjects=()):
        self.home, self.user, self.host = home, user, host
        # [(dir, replacement)], longest first
        self.scratch = sorted(scratch, key=lambda t: len(t[0]), reverse=True)
        self.subjects = set(subjects)
        self.maps = {"name": {}, "store": {}, "uuid": {}, "hex": {}, "ambient": {}}
        self.devs = {}  # kind -> {name: placeholder}

    def ph(self, kind, key, fmt):
        m = self.maps[kind]
        if key not in m:
            m[key] = fmt.format(len(m) + 1)
        return m[key]

    # ---------------------------------------------------------- device nodes
    @staticmethod
    def dev_kind(name, parent):
        """Device class of `name` in directory /dev/`parent`, or None."""
        if parent in DEV_CONTEXT:
            kind, rx = DEV_CONTEXT[parent]
            return kind if rx.fullmatch(name) else None
        return dev_kind(name)

    def dev_names(self, r):
        """(name, parent) of every device node a report mentions."""
        out = set()

        def visit(v):
            if isinstance(v, dict):
                for k, x in v.items():
                    visit(k)
                    visit(x)
            elif isinstance(v, list):
                for x in v:
                    visit(x)
            elif isinstance(v, str):
                out.add((v, ""))  # a bare listing entry or mount root component
                for c in v.split("/"):
                    out.add((c, ""))
                for m in DEV_PATH_RE.finditer(v):
                    comps = m.group(1).split("/")[1:]
                    for i, c in enumerate(comps):
                        out.add((c, "/".join(comps[:i])))

        visit(r)
        for path, p in ((r.get("filesystem") or {}).get("paths") or {}).items():
            m = re.search(r"(?:^|/)dev/(.+)$", path.rstrip("/"))
            if m and isinstance(p, dict):
                out.update((e, m.group(1)) for e in p.get("entries") or [])
        return out

    def prepare(self, reports):
        """Number the device nodes of all reports of one run in natural
        order (card0 < card1 < card10), independent of the order in which
        the reports or their fields are scrubbed."""
        seen = {}
        for r in reports:
            for name, parent in self.dev_names(r):
                kind = self.dev_kind(name, parent)
                if kind:
                    seen.setdefault(kind, set()).add(name)
        for kind, names in seen.items():
            m = self.devs.setdefault(kind, {})
            for name in sorted(names - set(m), key=natural):
                m[name] = f"<{kind}-{len(m) + 1}>"

    def devname(self, name, parent=""):
        """Placeholder for device node /dev/<parent>/<name>, or the name itself."""
        kind = self.dev_kind(name, parent)
        if kind is None:
            return name
        m = self.devs.setdefault(kind, {})
        if name not in m:
            m[name] = f"<{kind}-{len(m) + 1}>"
        return m[name]

    def devpath(self, rest):
        """Map the components of a path below /dev (rest starts with '/')."""
        comps = rest.split("/")[1:]
        return "".join(
            "/" + (self.devname(c, "/".join(comps[:i])) if c else c) for i, c in enumerate(comps)
        )

    # ---------------------------------------------------------- strings
    def s(self, v):
        if not isinstance(v, str):
            return v
        for d, rep in self.scratch:
            v = v.replace(d, rep)
        v = ENV_DIR_RE.sub("/tmp/<env>", v)
        v = FP_DIR_RE.sub("/tmp/<flatpak-dir>", v)
        if self.home:
            v = v.replace(self.home, "/home/$USER")
        if self.user:
            v = re.sub(rf"(?<![\w$]){re.escape(self.user)}(?!\w)", "$USER", v)
        if self.host:
            v = re.sub(rf"(?<!\w){re.escape(self.host)}(?!\w)", "<hostname>", v)
        v = TEST_SOCK_RE.sub("flatnix-test-N", v)

        def store(m):
            return "/nix/store/" + self.ph("store", m.group(1), "<store-{}>")

        # hide hash and package name of every store path except this probe's
        # (hashes of system-path & co. identify a machine's configuration)
        v = re.sub(r"/nix/store/((?!<)[0-9a-z]{32}-(?!flatnix-probe)[^/\s;:,\"']+)", store, v)
        v = DEV_PATH_RE.sub(lambda m: "/dev" + self.devpath(m.group(1)), v)
        v = UUID_RE.sub(lambda m: self.ph("uuid", m.group(0).lower(), "<uuid-{}>"), v)
        v = HEX32_RE.sub(lambda m: self.ph("hex", m.group(0), "<hex-{}>"), v)
        return v

    def walk(self, v):
        if isinstance(v, dict):
            return {self.s(k): self.walk(x) for k, x in v.items()}
        if isinstance(v, list):
            return [self.walk(x) for x in v]
        return self.s(v)

    # ---------------------------------------------------------- path policy
    def set_report(self, r):
        """Per-report prefixes: homes, runtime dir, probe dir."""
        env = r.get("env") or {}
        homes = (r.get("filesystem") or {}).get("homes") or {}
        self.homes = {
            h.rstrip("/")
            for h in (
                self.home,
                env.get("HOME"),
                env.get("PROBE_HOST_HOME"),
                homes.get("env"),
                homes.get("host"),
                homes.get("passwd"),
            )
            if h
        }
        self.homes.discard("")
        rt = {env.get("XDG_RUNTIME_DIR"), (r.get("sockets") or {}).get("xdg_runtime_dir")}
        self.runtimes = {x.rstrip("/") for x in rt if x}
        self.probe_dir = (r.get("meta") or {}).get("probe_dir")
        if self.probe_dir and self.probe_dir.startswith("/nix/store/"):
            self.probe_dir = None

    def norm(self, path):
        """Map a raw absolute path to its rule key (~, $XDG_RUNTIME_DIR, ...)."""
        p = path.rstrip("/") or "/"
        if self.probe_dir and (p == self.probe_dir or p.startswith(self.probe_dir + "/")):
            return "<probe-dir>" + p[len(self.probe_dir) :]
        if PROBE_DIR_RE.search(p):
            return "<probe-dir>"
        p = re.sub(r"^/run/user/\d+(?=/|$)", "$XDG_RUNTIME_DIR", p)
        for r in sorted(self.runtimes, key=len, reverse=True):
            if p == r or p.startswith(r + "/"):
                return "$XDG_RUNTIME_DIR" + p[len(r) :]
        for h in sorted(self.homes, key=len, reverse=True):
            if p == h or p.startswith(h + "/"):
                return "~" + p[len(h) :]
        return p

    def allowed(self, ndir, name):
        """True/False for a child of rule-key ndir; None when no rule applies."""
        name = TEST_SOCK_RE.sub("flatnix-test-N", name)
        if ndir == "~/.var/app" or ndir == "$XDG_RUNTIME_DIR/app":
            return name in self.subjects
        if ndir == "$XDG_RUNTIME_DIR/.flatpak":
            return bool(re.fullmatch(r"\d+(-private)?|wl", name)) or name in self.subjects
        if ndir == "/home":
            return name == self.user
        if ndir == "$XDG_RUNTIME_DIR":
            return name in RUNTIME or bool(RUNTIME_RE.match(name))
        if ndir == "/dev":
            return bool(DEV_RE.match(name))
        if ndir in SUB_RE:
            return bool(SUB_RE[ndir].match(name))
        rule = DIR_RULES.get(ndir)
        if rule == COUNT:
            return False
        if rule is not None:
            return name in rule
        return None

    def path_ok(self, path):
        """True if every component of `path` is allowed by the rules, or lies
        below a tree whose layout the sandbox defines."""
        n = self.norm(path)
        # host trees re-exposed inside a sandbox follow the host's rules
        for pre, host in (
            ("/run/host/root", ""),
            ("/run/host/etc", "/etc"),
            ("/run/host/usr", "/usr"),
            ("/run/host/var", "/var"),
        ):
            if n == pre or n.startswith(pre + "/"):
                rest = host + n[len(pre) :]
                return self.path_ok(rest or "/")
        if n.startswith(("<probe-dir>", "/nix/store/")) or not n.startswith(
            ("/", "~", "$XDG_RUNTIME_DIR")
        ):
            return True
        if ENV_DIR_RE.match(n) or FP_DIR_RE.match(n):
            return True  # created by the harness (controlled-env.sh, parity.sh)
        parts = [x for x in n.split("/") if x]
        cur = "/" if n.startswith("/") else parts.pop(0)
        for comp in parts:
            if cur in BIG:
                return True
            ok = self.allowed(cur, comp)
            if ok is False or (ok is None and not in_kept_tree(cur)):
                return False
            cur = ("" if cur == "/" else cur) + "/" + comp
        return True

    def path(self, path):
        """Scrub one absolute path: ambient paths become <ambient-N>."""
        if not isinstance(path, str) or not path.startswith("/"):
            return self.s(path)
        if self.path_ok(path):
            return self.s(path)
        return self.ph("ambient", path, "<ambient-{}>")

    def entries(self, path, ents):
        """Returns (kept names, number of ambient names)."""
        n = self.norm(path)
        kept, amb = [], 0
        for e in ents:
            child = path.rstrip("/") + "/" + e
            if self.probe_dir and (
                self.probe_dir == child or self.probe_dir.startswith(child + "/")
            ):
                kept.append("<probe-dir-ancestor>")  # created by run-flatpak.sh's --filesystem
                continue
            ok = self.allowed(n, e)
            if ok is None:
                ok = in_kept_tree(n)
            if ok:
                dm = re.search(r"(?:^|/)dev(?:/(.+))?$", n)
                if dm:
                    e = self.devname(e, dm.group(1) or "")
                kept.append(self.s(TEST_SOCK_RE.sub("flatnix-test-N", e)))
            else:
                amb += 1
        return sorted(kept), amb

    # ---------------------------------------------------------- report
    def report(self, r):
        r = json.loads(json.dumps(r))  # deep copy
        self.set_report(r)
        meta = r.get("meta") or {}
        fs = r.get("filesystem") or {}

        for path, p in (fs.get("paths") or {}).items():
            n = self.norm(path)
            if "entries" in p or "entries_count" in p:
                total = len(p["entries"]) if "entries" in p else p.get("entries_count") or 0
                if DIR_RULES.get(n) == COUNT:
                    p.pop("entries", None)
                    p.pop("entries_count", None)
                    p["entries_ambient"] = total > 0
                elif n in BIG:
                    # generic but large (or, for /nix/store, naming installed
                    # software): the size is the fact that matters
                    p.pop("entries", None)
                    p["entries_count"] = total
                elif "entries" in p:
                    p["entries"], amb = self.entries(path, p["entries"])
                    p.pop("entries_count", None)  # the size of an ambient dir is ambient too
                    if amb:
                        p["entries_ambient"] = True
                else:  # too large to list: only "something is there" remains
                    p["entries_ambient"] = p.pop("entries_count") > 0
            if "target" in p:
                p["target"] = self.path(p["target"])

        mounts = []
        for m in fs.get("mounts") or []:
            mp = m.get("mountpoint") or ""
            if self.path_ok(mp):
                if m.get("fstype") == "devtmpfs" and isinstance(m.get("root"), str):
                    m["root"] = self.devpath(m["root"])  # /nvidia0, /dri, /input/event3
                mounts.append(m)
            else:
                mounts.append(
                    {
                        "mountpoint": self.ph("ambient", mp, "<ambient-{}>"),
                        "dev": m.get("dev"),
                        "fstype": m.get("fstype"),
                        "ro": m.get("ro"),
                    }
                )
        if "mounts" in fs and fs["mounts"] is not None:
            fs["mounts"] = mounts

        socks = r.get("sockets") or {}
        for v in list(socks.values()):
            if isinstance(v, dict) and "path" in v:
                v["path"] = self.path(v["path"])
        for scan in ("runtime_dir_scan", "tmp_scan"):
            if scan not in socks or not isinstance(socks[scan], dict):
                continue
            kept, amb, amb_r = {}, 0, 0
            for p, v in socks[scan].items():
                if self.path_ok(p):
                    v = dict(v, path=p)
                    kept[p] = v
                else:
                    amb += 1
                    amb_r += bool(v.get("reachable"))
            socks[scan] = kept
            socks[scan + "_ambient"] = {"seen": amb > 0, "reachable": amb_r > 0}

        for bus in (r.get("dbus") or {}).values():
            if not isinstance(bus, dict):
                continue
            bus.pop("unique_name", None)
            for k in ("names", "activatable_names"):
                if k in bus:
                    names = [x for x in bus[k] if not x.startswith(":")]
                    keep = sorted(x for x in names if DBUS_KEEP.match(x) or self.subject_name(x))
                    bus[k] = keep
                    if len(names) - len(keep):
                        bus[k + "_ambient"] = True
            if isinstance(bus.get("ping"), dict):
                bus["ping"] = {
                    (
                        k
                        if DBUS_KEEP.match(k) or self.subject_name(k) or k in PROBE_PING
                        else self.ph("name", k, "<redacted-name-{}>")
                    ): v
                    for k, v in bus["ping"].items()
                }

        net = r.get("network") or {}
        if isinstance(net.get("interfaces"), list):
            ifs = net["interfaces"]
            net["interfaces"] = [i for i in ifs if i == "lo"]
            net["interfaces_ambient"] = len(ifs) > len(net["interfaces"])

        # allowlisted variables keep their value, secret-looking ones keep
        # their name (compare.py checks those); any other name could say what
        # else runs on the machine, so only a flag remains
        env, other = {}, 0
        for k, v in (r.get("env") or {}).items():
            if ENV_DROP.match(k):
                continue
            if SECRET.search(k):
                env[k] = "<redacted>"
            elif ENV_KEEP.match(k):
                env[k] = v
            else:
                other += 1
        r["env"] = env
        if other:
            r["env_ambient"] = True

        ident = r.get("identity")
        if isinstance(ident, dict):
            ident["hostname"] = "<hostname>"
            for k in ("pid", "ppid"):
                ident.pop(k, None)
            cg = ident.get("cgroup")
            if isinstance(cg, str):
                m = CGROUP_RE.search(cg.strip())
                if m and m.group(2) in self.subjects:
                    ident["cgroup"] = f"app-{m.group(1)}-{m.group(2)}-N.scope"
                else:
                    ident["cgroup"] = "<ambient-cgroup>"

        r["meta"] = dict(meta, scrubbed=True)
        return self.walk(r)

    def subject_name(self, name):
        return any(name == s or name.startswith(s + ".") for s in self.subjects)


# names the probe pings by default (probe.c session_targets/system_targets)
PROBE_PING = {
    "org.kde.StatusNotifierWatcher",
    "org.gnome.Shell",
    "org.gnome.SessionManager",
    "org.a11y.Bus",
    "ca.desrt.dconf",
    "org.gtk.vfs.Daemon",
}


def subjects_of(reports):
    out = set()
    for r in reports:
        label = (r.get("meta") or {}).get("label") or ""
        if ":" in label:
            out.add(label.split(":", 1)[1])
        fid = (r.get("env") or {}).get("FLATPAK_ID")
        if fid:
            out.add(fid)
    return out


def default_scrubber(scratch=(), subjects=()):
    pw = pwd.getpwuid(os.getuid())
    return Scrubber(pw.pw_dir, pw.pw_name, socket.gethostname(), scratch, subjects)


def parse_scratch(items):
    out = []
    for it in items:
        d, _, rep = it.partition("=")
        out.append((d.rstrip("/"), rep or "/tmp/<scratch>"))
    return out


def main():
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("outdir")
    ap.add_argument("inputs", nargs="+")
    ap.add_argument(
        "--scratch", action="append", default=[], help="DIR[=REPLACEMENT] to replace (repeatable)"
    )
    ap.add_argument("--subject", action="append", default=[], help="app ID under test (repeatable)")
    a = ap.parse_args()
    reports = []
    for path in a.inputs:
        with open(path, encoding="utf-8", errors="replace") as fh:
            reports.append(json.load(fh))
    sc = default_scrubber(parse_scratch(a.scratch), set(a.subject) | subjects_of(reports))
    sc.prepare(reports)
    os.makedirs(a.outdir, exist_ok=True)
    for path, r in zip(a.inputs, reports, strict=True):
        out = os.path.join(a.outdir, os.path.basename(path))
        with open(out, "w") as fh:
            json.dump(sc.report(r), fh, indent=2, ensure_ascii=False)
            fh.write("\n")
        print(out, file=sys.stderr)


if __name__ == "__main__":
    main()
