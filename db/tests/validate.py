#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate db/flathub-permissions.json against `flatpak remote-info`.

For a sample of apps this runs

    flatpak remote-info --user --show-metadata flathub app/<id>/<arch>/stable
    flatpak remote-info --user                 flathub app/<id>/<arch>/stable  (eol)
    flatpak remote-info --user --show-commit   flathub app/<id>/<arch>/stable
    flatpak remote-ls --user --all --app flathub-{verified,floss}   (subset remotes)

inside a *throwaway* flatpak user installation (FLATPAK_USER_DIR pointing at a
temporary directory, flathub added there as a --user remote), so the real
user/system flatpak installations are never touched. The remote is added
with Flathub's key pinned in db/flathub.gpg (--gpg-import), not with the key
of a .flatpakrepo file downloaded at run time, so what flatpak reads is
verified against the same key scrape.py uses.

The metadata printed by flatpak is parsed independently of the scraper: with
GLib.KeyFile (exactly what flatpak uses) when PyGObject is importable,
otherwise with configparser plus a separate implementation of GKeyFile string
list semantics (empty items kept, no stripping).  Compared fields: name,
runtime, sdk, base, command, tags, requiredFlatpak, applicationOther, context,
sessionBus, systemBus, environment, extensions, extraData, usb, policy, dconf,
otherGroups, eol, eolRebase, verified, floss and the commit.  extraDataSize is
not shown by flatpak per ref; tests/check_glib.py covers it (and every app).
Exit status is non-zero on any mismatch. With --allow-stale, an app whose
fields differ while flatpak shows another commit than the database (Flathub
updated it after the scrape) is reported as STALE and not counted: its
fields cannot be compared. More than a tenth of the apps (at least 4) STALE
fails the run. update.sh uses that for the apps that changed.

Usage:
  tests/validate.py [--db PATH] [--flatpak-user-dir DIR] [--arch x86_64]
                    [--random N] [--seed N] [--no-subsets] [--no-glib]
                    [--allow-stale] [--gpg-key FILE] [APPID ...]
"""

import argparse
import configparser
import json
import os
import random
import re
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_DB = os.path.join(HERE, "..", "flathub-permissions.json")
FLATHUB_URL = "https://dl.flathub.org/repo/"
PINNED_KEY = os.path.join(HERE, "..", "flathub.gpg")

DEFAULT_SAMPLE = [
    "org.gimp.GIMP",
    "com.spotify.Client",
    "org.mozilla.firefox",
    "org.gnome.TextEditor",
    "com.discordapp.Discord",
    "org.libreoffice.LibreOffice",
    "com.valvesoftware.Steam",
    "org.videolan.VLC",
    "com.visualstudio.code",
    "org.kde.krita",
    "com.belmoussaoui.ashpd.demo",  # has [USB Devices]
    "org.chromium.Chromium",
    "dev.hdos.HDOS",  # persistent=; (empty list item)
    "app.devsuite.Manuals",  # end-of-life + eol-rebase
    "com.github.tchx84.Flatseal",
]

LIST_CONTEXT = {
    "shared",
    "sockets",
    "devices",
    "features",
    "filesystems",
    "persistent",
    "unset-environment",
}
APP_STR = {"name": "name", "runtime": "runtime", "sdk": "sdk", "command": "command", "base": "base"}
APP_LIST = {"tags": "tags", "required-flatpak": "requiredFlatpak"}
FIELDS = (
    "name",
    "runtime",
    "sdk",
    "base",
    "command",
    "tags",
    "requiredFlatpak",
    "applicationOther",
    "context",
    "sessionBus",
    "systemBus",
    "environment",
    "extensions",
    "extraData",
    "usb",
    "policy",
    "dconf",
    "otherGroups",
)


def run(cmd, env, tries=1):
    """cmd's output; with tries > 1, a failure is retried (network reads)."""
    for attempt in range(tries):
        try:
            return subprocess.run(cmd, env=env, check=True, capture_output=True, text=True).stdout
        except subprocess.CalledProcessError:
            if attempt == tries - 1:
                raise
            time.sleep(2 * (attempt + 1))
    raise AssertionError("unreachable")


def remote_read(cmd, env):
    return run(cmd, env, tries=3)


def verdict(diffs, commit_differs, allow_stale):
    """OK, FAIL, or STALE: fields differ, but flatpak shows another commit
    than the database (Flathub updated the app after the scrape), and the
    caller allows that."""
    if not diffs:
        return "OK"
    if commit_differs and allow_stale:
        return "STALE"
    return "FAIL"


def too_many_stale(skipped, total):
    """A few apps update between the scrape and this check. More than a
    tenth of them (at least 4) means the commits do not line up at all, and
    nothing was really compared."""
    return skipped > max(3, total // 10)


_FLATPAK_ESCAPE = re.compile(r"\\(\\|x[0-9A-Fa-f]{2}|u[0-9A-Fa-f]{4}|U[0-9A-Fa-f]{8})")


def flatpak_unescape(text):
    r"""The metadata as stored, from `flatpak remote-info --show-metadata`'s
    output. Flatpak prints it through flatpak_escape_string
    (FLATPAK_ESCAPE_ALLOW_NEWLINES | FLATPAK_ESCAPE_DO_NOT_QUOTE): a
    backslash as \\, any other character that is neither graphic nor a
    space or newline as \xHH, \uHHHH or \UHHHHHHHH (a byte that is not
    UTF-8 as \xHH too, read back here as U+00HH)."""

    def char(m):
        t = m.group(1)
        return "\\" if t == "\\" else chr(int(t[1:], 16))

    return _FLATPAK_ESCAPE.sub(char, text)


def unescape(v, in_list=False):
    """GKeyFile value unescaping (\\s \\n \\t \\r \\\\, and \\; inside lists)."""
    out, i = [], 0
    while i < len(v):
        if v[i] == "\\" and i + 1 < len(v):
            n = v[i + 1]
            if n == ";" and in_list:
                out.append(";")
            else:
                out.append({"s": " ", "n": "\n", "t": "\t", "r": "\r", "\\": "\\"}.get(n, "\\" + n))
            i += 2
        else:
            out.append(v[i])
            i += 1
    return "".join(out)


def split_list(v):
    """g_key_file_get_string_list() semantics, written independently of
    scrape.keyfile_list: items are not stripped, empty items are kept, only
    the empty tail after a final ';' is dropped ("a;;b;" -> ["a", "", "b"])."""
    parts, cur, i = [], "", 0
    while i < len(v):
        if v[i] == "\\" and i + 1 < len(v):
            cur += v[i : i + 2]
            i += 2
        elif v[i] == ";":
            parts.append(cur)
            cur = ""
            i += 1
        else:
            cur += v[i]
            i += 1
    if cur:
        parts.append(cur)
    return [unescape(p, True) for p in parts]


class _KF:
    """Tiny keyfile reader on top of configparser (raw values)."""

    def __init__(self, text):
        cp = configparser.RawConfigParser(
            strict=False, delimiters=("=",), comment_prefixes=("#",), empty_lines_in_values=False
        )
        cp.optionxform = str
        # configparser strips trailing whitespace of values, GKeyFile does not:
        # protect it with a sentinel. GKeyFile ends lines at "\n" only (one
        # "\r" before it is dropped), not at U+2028 and the other separators
        # str.splitlines knows.
        lines = [line.removesuffix("\r") for line in text.split("\n")]
        text = "\n".join(
            line + "\x00" if "=" in line and not line.lstrip().startswith(("#", "[")) else line
            for line in lines
        )
        cp.read_string(text)
        self.cp = cp

    def groups(self):
        return self.cp.sections()

    def keys(self, g):
        return list(self.cp[g].keys()) if self.cp.has_section(g) else []

    def raw(self, g, k):
        return self.cp[g][k][:-1]

    def string(self, g, k):
        return unescape(self.raw(g, k))

    def strlist(self, g, k):
        return split_list(self.raw(g, k))


def _glib_kf(text):
    try:
        from gi.repository import GLib
    except ImportError:
        return None
    kf = GLib.KeyFile()
    kf.load_from_data(text, len(text.encode()), GLib.KeyFileFlags.NONE)

    class G:
        groups = lambda self: list(kf.get_groups()[0])  # noqa: E731
        keys = lambda self, g: list(kf.get_keys(g)[0]) if kf.has_group(g) else []  # noqa: E731
        string = lambda self, g, k: kf.get_string(g, k)  # noqa: E731
        strlist = lambda self, g, k: list(kf.get_string_list(g, k))  # noqa: E731

    return G()


def parse_metadata(text, use_glib=True):
    """flatpak's metadata text -> DB-shaped dict (GLib.KeyFile if PyGObject
    is importable, otherwise configparser + GKeyFile list semantics)."""
    kf = (_glib_kf(text) if use_glib else None) or _KF(text)
    strs = lambda g: {k: kf.string(g, k) for k in kf.keys(g)}  # noqa: E731
    lists = lambda g: {k: kf.strlist(g, k) for k in kf.keys(g)}  # noqa: E731
    e, other_app = {}, {}
    for k in kf.keys("Application"):
        if k in APP_STR:
            e[APP_STR[k]] = kf.string("Application", k)
        elif k in APP_LIST:
            e[APP_LIST[k]] = kf.strlist("Application", k)
        else:
            other_app[k] = kf.string("Application", k)
    if other_app:
        e["applicationOther"] = other_app
    e["context"] = {
        k: (kf.strlist("Context", k) if k in LIST_CONTEXT else kf.string("Context", k))
        for k in kf.keys("Context")
    }
    e["sessionBus"] = strs("Session Bus Policy")
    e["systemBus"] = strs("System Bus Policy")
    e["environment"] = strs("Environment")
    ext, pol, oth = {}, {}, {}
    for g in kf.groups():
        if g in (
            "Application",
            "Context",
            "Session Bus Policy",
            "System Bus Policy",
            "Environment",
            "Build",
        ):
            continue
        if g.startswith("Extension "):
            ext[g[len("Extension ") :]] = strs(g)
        elif g.startswith("Policy "):
            pol[g[len("Policy ") :]] = lists(g)
        elif g == "USB Devices":
            e["usb"] = lists(g)
        elif g == "Extra Data":
            e["extraData"] = strs(g)
        elif g == "X-DConf":
            e["dconf"] = strs(g)
        else:
            oth[g] = strs(g)
    for k, v in (("extensions", ext), ("policy", pol), ("otherGroups", oth)):
        if v:
            e[k] = v
    return e


def parse_info(text):
    """`flatpak remote-info` (no --show-metadata) -> {Field: value}."""
    out = {}
    for line in text.splitlines():
        if ":" in line:
            k, v = line.split(":", 1)
            out[k.strip()] = v.strip()
    return out


def same_text(db_value, shown):
    """flatpak ellipsizes long values in its plain output ("…" at the end)."""
    if db_value is None or shown is None:
        return db_value == shown
    if shown.endswith("\u2026"):
        return " ".join(db_value.split()).startswith(shown[:-1])
    return " ".join(db_value.split()) == shown


def subset_members(env, remote, arch):
    txt = remote_read(
        [
            "flatpak",
            "remote-ls",
            "--user",
            "--all",
            "--app",
            "--arch=" + arch,
            "--columns=ref",
            remote,
        ],
        env,
    )
    return {r.split("/")[1] for r in txt.split() if r.startswith("app/") and r.endswith("/stable")}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--db", default=DEFAULT_DB)
    ap.add_argument(
        "--flatpak-user-dir",
        default=None,
        help="throwaway FLATPAK_USER_DIR (default: new temp dir)",
    )
    ap.add_argument("--arch", default="x86_64")
    ap.add_argument("--random", type=int, default=0, help="add N random apps")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument(
        "--no-subsets",
        action="store_true",
        help="skip the verified/floss check (needs 2 extra remotes + remote-ls)",
    )
    ap.add_argument(
        "--no-glib",
        action="store_true",
        help="parse flatpak's output with the configparser fallback even if PyGObject is available",
    )
    ap.add_argument(
        "--allow-stale",
        action="store_true",
        help="report an app whose commit differs and whose fields differ as STALE, not FAIL",
    )
    ap.add_argument(
        "--gpg-key",
        default=PINNED_KEY,
        help="the key the flathub remote is added with (default: db/flathub.gpg)",
    )
    ap.add_argument("apps", nargs="*")
    args = ap.parse_args()

    with open(args.db) as f:
        db = json.load(f)

    apps = args.apps or list(DEFAULT_SAMPLE)
    if args.random:
        rng = random.Random(args.seed)
        pool = sorted(
            k for k, v in db.items() if args.arch in v.get("arches", []) and k not in apps
        )
        apps += rng.sample(pool, min(args.random, len(pool)))

    udir = args.flatpak_user_dir or tempfile.mkdtemp(prefix="flatnix-flatpak-")
    os.makedirs(udir, exist_ok=True)
    env = dict(os.environ, FLATPAK_USER_DIR=udir)
    # make sure we are NOT using the real installation
    assert os.path.realpath(udir) != os.path.realpath(os.path.expanduser("~/.local/share/flatpak"))
    key = "--gpg-import=" + os.path.abspath(args.gpg_key)
    run(["flatpak", "remote-add", "--user", "--if-not-exists", key, "flathub", FLATHUB_URL], env)
    print(f"# FLATPAK_USER_DIR={udir}")
    print(
        "# keyfile parser: %s"
        % (
            "configparser+GKeyFile-list-semantics"
            if args.no_glib or _glib_kf("[a]\n") is None
            else "GLib.KeyFile"
        )
    )
    subsets = {}
    if not args.no_subsets:
        for subset in ("verified", "floss"):
            remote = "flathub-" + subset
            run(
                [
                    "flatpak",
                    "remote-add",
                    "--user",
                    "--if-not-exists",
                    "--subset=" + subset,
                    key,
                    remote,
                    FLATHUB_URL,
                ],
                env,
            )
            subsets[subset] = subset_members(env, remote, args.arch)
        print(
            "# subsets ({}): {}".format(
                args.arch, ", ".join(f"{k}={len(v):d}" for k, v in subsets.items())
            )
        )

    failures = 0
    stale = 0
    skipped = 0
    for appid in apps:
        ref = f"app/{appid}/{args.arch}/stable"
        if appid not in db:
            print(f"FAIL {appid!s:<34} missing from DB")
            failures += 1
            continue
        orig = db[appid]
        entry = dict(orig)
        primary = entry["arches"][0]
        ovr = entry.get("archOverrides", {}).get(args.arch, {})
        if args.arch != primary:
            for k, v in ovr.items():
                if v is None:
                    entry.pop(k, None)
                else:
                    entry[k] = v
            # runtime/sdk/base refs are stored with the primary arch in them
            for k in ("runtime", "sdk", "base"):
                if isinstance(entry.get(k), str) and k not in ovr:
                    entry[k] = entry[k].replace(f"/{primary}/", f"/{args.arch}/")
        try:
            text = flatpak_unescape(
                remote_read(
                    ["flatpak", "remote-info", "--user", "--show-metadata", "flathub", ref], env
                )
            )
            info = parse_info(
                remote_read(["flatpak", "remote-info", "--user", "flathub", ref], env)
            )
            # (the "Commit:" line of the plain output may be ellipsized)
            commit = remote_read(
                ["flatpak", "remote-info", "--user", "--show-commit", "flathub", ref], env
            ).strip()
        except subprocess.CalledProcessError as e:
            print(f"FAIL {appid!s:<34} flatpak error: {e.stderr.strip()}")
            failures += 1
            continue
        want = parse_metadata(text, use_glib=not args.no_glib)
        diffs = [
            k
            for k in FIELDS
            if entry.get(k, {} if k in ("extensions",) else None)
            != want.get(k, {} if k in ("extensions",) else None)
        ]
        if args.arch == primary:  # eol data is recorded for the primary arch
            for k, field in (("eol", "End-of-life"), ("eolRebase", "End-of-life-rebase")):
                if not same_text(orig.get(k), info.get(field)):
                    diffs.append(k)
                    want[k] = info.get(field)
        for subset, members in subsets.items():
            flag = bool(orig.get(subset))
            if (appid in members and not flag) or (
                appid not in members and flag and orig["arches"] == [args.arch]
            ):
                diffs.append(subset)
                want[subset] = appid in members
        note = ""
        dbcommit = entry.get("commits", {}).get(args.arch)
        if commit != dbcommit:
            note = (
                f" (commit differs: db {str(dbcommit)[:12]}.. vs remote {commit[:12]}.."
                " -- DB older than remote?)"
            )
            stale += 1
        result = verdict(diffs, commit != dbcommit, args.allow_stale)
        if result == "STALE":
            print(f"STALE {appid!s:<33} differs in {','.join(diffs)}{note}: not compared")
            skipped += 1
        elif result == "FAIL":
            print(f"FAIL {appid!s:<34} differs in {','.join(diffs)}{note}")
            for k in diffs:
                dbval = json.dumps(entry.get(k, orig.get(k)), sort_keys=True)[:400]
                print(f"     db:     {k}={dbval}")
                print(f"     flatpak:{k}={json.dumps(want.get(k), sort_keys=True)[:400]}")
            failures += 1
        else:
            c = want["context"]
            print(
                (
                    "OK   {!s:<34} commit={} sockets={} shared={} devices={} fs={:d}"
                    " sessionBus={:d}{}{}{}"
                ).format(
                    appid,
                    commit[:12],
                    ",".join(c.get("sockets", [])),
                    ",".join(c.get("shared", [])),
                    ",".join(c.get("devices", [])),
                    len(c.get("filesystems", [])),
                    len(want["sessionBus"]),
                    " eol" if "eol" in orig else "",
                    " extra-data" if "extraData" in want else "",
                    note,
                )
            )
    print(f"# {len(apps):d} apps checked, {failures:d} failures, {stale:d} with differing commit")
    if too_many_stale(skipped, len(apps)):
        print(f"FAIL {skipped:d} of {len(apps):d} apps not compared (STALE): too many")
        failures += 1
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
