# SPDX-License-Identifier: GPL-3.0-or-later
#
# Unit files the way systemd reads them: lines, commands, names, and which
# directives and commands the unit of a sandboxed app keeps. wrap.py rewrites
# and checks the units with it. And whether a udev rule starts a program.

import os
import re

from .store import BuildError, mentions
from .untrusted import read_text

# The keys of a udev rule that start a program. RUN{builtin} and
# IMPORT{builtin} do not.
UDEV_RUN_RE = re.compile(
    r"(?:^|[\s,\"])(?:RUN(?:\{(?!builtin\})[^}]*\})?|PROGRAM|IMPORT\{program\})\s*[-+:=!]?="
)
# Commands a sandboxed group's unit may keep unwrapped: host programs that
# cannot run app code (absolute host paths or bare names; never store paths,
# whose names a package chooses).
UNIT_HARMLESS_PROGS = {"kill", "true", "false"}
UNIT_HARMLESS_DIRS = ("/run/current-system/sw/bin/", "/bin/", "/usr/bin/")
# What systemd strips from lines and splits words at (its WHITESPACE).
# str.strip() and str.split() know more characters.
UNIT_WHITESPACE = " \t\n\r"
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
# (wrap.py rewrite_unit)
UNIT_LISTEN_KEYS = ("ListenStream", "ListenDatagram", "ListenSequentialPacket")
# StandardInput/Output/Error values that open no file
UNIT_STDIO_VALUES = {
    "null", "inherit", "journal", "kmsg", "journal+console", "kmsg+console", "",
}  # fmt: skip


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
