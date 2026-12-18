#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build the flatnix Flathub permission database.

Source of truth: the *built* `metadata` keyfile of every app ref on Flathub,
which Flathub publishes in bulk inside its OSTree repository summary:

  https://dl.flathub.org/repo/summary.idx            (~10 KB, GVariant)
     -> one digest per "subsummary" (x86_64, aarch64, verified-x86_64, ...)
  https://dl.flathub.org/repo/summaries/<sha256>.gz  (~1.7 MB per arch)
     -> GVariant (a(s(taya{sv}))a{sv}); for every ref the a{sv} carries
        "xa.data" = (tts) (installed size, download size, METADATA KEYFILE)
        plus "eol" / "eolr" / "eds" (end-of-life, eol-rebase, extra-data)

This is the key file `flatpak remote-info --show-metadata` prints (flatpak
reads it from the app's commit object, xa.metadata, and refuses to install
a commit whose metadata differs from the summary's), fetched with ~3 HTTP
requests per architecture instead of one request per app.

summary.idx is the root of that chain: every subsummary is checked against
the sha256 it lists. It is verified first, as OSTree does, against its
signature file (summary.idx.sig, an a{sv} whose "ostree.gpgsigs" holds the
OpenPGP signatures) with gpgv and Flathub's key pinned in flathub.gpg
(FLATHUB_KEY_FINGERPRINT). Without a valid signature by that key, or with a
signature older than the previous database's, nothing is written. The
legacy summary is verified the same way (summary.sig). --check-key-expiry
only checks that the pinned key does not expire within DAYS days.

Desktop-file / metainfo IDs come from the appstream2/<arch> OSTree branch
(one commit object, one dirtree object, one ~12 MB compressed appstream.xml).

Only the python3 standard library is used; GVariant is decoded by the small
pure-python deserializer in gvariant.py (no ostree CLI / PyGObject needed).

Usage:
  scrape.py [--out-dir DIR] [--prev-dir DIR] [--arch x86_64 --arch aarch64]
            [--cache-dir DIR] [--no-appstream] [--no-subsets] [--legacy-summary]
            [--min-apps N] [--indent N] [--keyring FILE --key-fingerprint FPR]
  scrape.py --check-key-expiry DAYS [--keyring FILE]

Exit status is non-zero (and nothing is written) if the summary's signature
does not verify, a requested arch is not available, fewer than --min-apps
apps are found, or any download/decoding step fails.  All output files are
staged as *.tmp and renamed together.
"""

import argparse
import datetime
import gzip
import hashlib
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request
import xml.etree.ElementTree as ET
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import gvariant  # noqa: E402

REPO = "https://dl.flathub.org/repo/"
USER_AGENT = "flatnix-db-scraper/1 (+python-urllib)"

SUMMARY_IDX_T = "(a{s(ayaaya{sv})}a{sv})"
SUMMARY_T = "(a(s(taya{sv}))a{sv})"
COMMIT_T = "(a{sv}aya(say)sstayay)"
DIRTREE_T = "(a(say)a(sayay))"
FILEHDR_T = "(tuuuusa(ayay))"

SCHEMA_VERSION = 2

# Flathub's repository signing key, from GPGKey= in
# https://dl.flathub.org/repo/flathub.flatpakrepo (base64-decoded: a binary
# OpenPGP keyring, as gpgv reads it). A signature counts only if gpgv finds
# it valid and made by this primary key or one of its subkeys. When Flathub
# changes its key, both change together (db/README.md, "The signing key").
FLATHUB_KEYRING = os.path.join(os.path.dirname(os.path.abspath(__file__)), "flathub.gpg")
FLATHUB_KEY_FINGERPRINT = "6E5C05D979C76DAF93C081354184DD4D907A7CAE"  # pragma: allowlist secret
SIG_T = "a{sv}"
_TIME_FMT = "%Y-%m-%dT%H:%M:%SZ"

# --------------------------------------------------------------------------
# HTTP with optional on-disk cache


class Fetcher:
    def __init__(self, base, cache_dir=None, retries=4):
        self.base = base
        self.cache_dir = cache_dir
        self.retries = retries
        self.bytes = 0
        self.requests = 0
        if cache_dir:
            os.makedirs(cache_dir, exist_ok=True)

    def get(self, path, cacheable=True):
        cpath = None
        if self.cache_dir and cacheable:
            cpath = os.path.join(self.cache_dir, path.replace("/", "_"))
            if os.path.exists(cpath):
                with open(cpath, "rb") as f:
                    return f.read()
        url = self.base + path
        last = None
        for attempt in range(self.retries):
            try:
                req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
                with urllib.request.urlopen(req, timeout=120) as r:
                    data = r.read()
                self.bytes += len(data)
                self.requests += 1
                if cpath:
                    tmp = cpath + ".tmp"
                    with open(tmp, "wb") as f:
                        f.write(data)
                    os.replace(tmp, cpath)
                return data
            except Exception as e:  # network hiccup -> retry with backoff
                last = e
                time.sleep(1.5 * (attempt + 1))
        raise RuntimeError(f"failed to fetch {url}: {last}")


def be64(n):
    """OSTree/flatpak store some guint64 in big-endian inside LE GVariants."""
    return int.from_bytes(n.to_bytes(8, "little"), "big")


# --------------------------------------------------------------------------
# GKeyFile parsing, as GLib's gkeyfile.c (g_key_file_load_from_data without
# flags, in the C locale; g_key_file_get_string and _get_string_list)
#
# The metadata is data from Flathub: what is read here must be what Flatpak
# reads, line for line, or a crafted file could hide a grant from one reader
# and show it to the other. A file (or a value) that GLib refuses is refused
# (KeyfileError); scrape() leaves such an app out of the database, as Flatpak
# cannot use its metadata either.


class KeyfileError(ValueError):
    """Metadata that GLib's GKeyFile refuses to load, or a value it cannot read."""


_ASCII_SPACE = " \t\n\f\r"  # g_ascii_isspace: no \v, unlike isspace(3)
_ESCAPES = {"s": " ", "n": "\n", "t": "\t", "r": "\r", "\\": "\\"}
_LOCALE_PUNCT = "-_.@"


def _parse_value(raw, as_list):
    """g_key_file_parse_value_as_string: the escapes \\s \\n \\t \\r \\\\ (and
    \\; in a list) are resolved; any other escape, or a backslash at the end,
    fails the read. A list is split at unescaped ';' (items not stripped,
    empty items kept, an empty remainder after the last ';' dropped)."""
    items, cur, i = [], [], 0
    while i < len(raw):
        c = raw[i]
        if c == "\\":
            if i + 1 == len(raw):
                raise KeyfileError("escape character at end of line")
            n = raw[i + 1]
            if n in _ESCAPES:
                cur.append(_ESCAPES[n])
            elif as_list and n == ";":
                cur.append(";")
            else:
                raise KeyfileError(f"invalid escape sequence \\{n}")
            i += 2
            continue
        if as_list and c == ";":
            items.append("".join(cur))
            cur = []
        else:
            cur.append(c)
        i += 1
    if not as_list:
        return "".join(cur)
    if cur:
        items.append("".join(cur))
    return items


def _unescape(s):
    """g_key_file_get_string on the raw value `s`."""
    return _parse_value(s, False)


def keyfile_list(raw):
    """g_key_file_get_string_list on the raw value: ';' separates items,
    '\\;' is a literal ';', the usual \\s \\n \\t \\r \\\\ escapes are
    resolved.  Like GLib, items are NOT whitespace-stripped and empty items
    are kept ("a;;b" -> ["a", "", "b"], ";" -> [""]); only the empty
    remainder after a trailing ';' is dropped ("a;" -> ["a"])."""
    return _parse_value(raw, True)


def _is_group_name(name):
    """g_key_file_is_group_name: not empty, no '[', ']' or ASCII control."""
    return name != "" and not any(c in "[]" or ord(c) < 0x20 or c == "\x7f" for c in name)


def _key_locale(key):
    """g_key_file_is_key_name, and the key's locale (key_get_locale): None
    for a plain key. Raises KeyfileError if GLib refuses the name. A locale
    with characters outside ASCII is refused too: GLib takes the letters and
    digits of its Unicode version there, which Python's tables do not match
    (failing closed; Flatpak's metadata keys are ASCII)."""
    end = len(key)
    for j, c in enumerate(key):
        if c in "[]":
            end = j
            break
    base = key[:end]
    if base == "" or base[0] == " " or base[-1] == " ":
        raise KeyfileError(f"invalid key name {key!r}")
    if end == len(key):
        return None
    if key[end] != "[" or not key.endswith("]"):
        raise KeyfileError(f"invalid key name {key!r}")
    locale = key[end + 1 : -1]
    for c in locale:
        if not c.isascii():
            raise KeyfileError(f"key name {key!r}: locale outside ASCII")
        if not (c.isalnum() or c in _LOCALE_PUNCT):
            raise KeyfileError(f"invalid key name {key!r}")
    return locale if locale else None


def parse_keyfile(text):
    """Return ordered {group: {key: raw_value}} (values not unescaped), as
    g_key_file_load_from_data reads `text` (no flags, the C locale).

    Lines end at '\\n' only (one '\\r' before it is dropped; other line and
    paragraph separators are text). Leading ASCII whitespace of a line and of
    a value is skipped, trailing ASCII whitespace of a key is dropped,
    trailing whitespace of a value is kept, and nothing else is whitespace
    (U+00A0 is part of a key or value). A group line is '[NAME]' and then
    only spaces or tabs. Translations (key[locale]) other than [C] are
    dropped; a key that appears twice keeps its first place and its last
    value. Raises KeyfileError for anything GLib refuses: a line that is no
    comment, group or key, an invalid group or key name, a key before the
    first group, an Encoding other than UTF-8, a NUL."""
    if "\0" in text:
        raise KeyfileError("NUL in key file")
    groups = {}
    cur = None
    start_group = None
    lines = text.split("\n")
    for n, line in enumerate(lines, 1):
        if n < len(lines) and line.endswith("\r"):
            line = line[:-1]
        s = line.lstrip(_ASCII_SPACE)
        if not s or s.startswith("#"):
            continue
        if s.startswith("["):
            close = s.find("]")
            if close != -1 and s[close + 1 :].strip(" \t") == "":
                name = s[1:close]
                if not _is_group_name(name):
                    raise KeyfileError(f"line {n:d}: invalid group name {name!r}")
                cur = groups.setdefault(name, {})
                if start_group is None:
                    start_group = name
                continue
        if "=" not in s or s[0] == "=":
            raise KeyfileError(f"line {n:d} is not a key-value pair, group, or comment")
        if cur is None:
            raise KeyfileError("key file does not start with a group")
        k, v = s.split("=", 1)
        k = k.rstrip(_ASCII_SPACE)
        locale = _key_locale(k)
        v = v.lstrip(_ASCII_SPACE)
        if (
            k == "Encoding"
            and cur is groups[start_group]
            and not (v.isascii() and v.lower() == "utf-8")
        ):
            raise KeyfileError(f"unsupported encoding {v!r}")
        if locale is not None and locale != "C":
            continue
        cur[k] = v
    return groups


APPLICATION_KEYS = {
    "name": "name",
    "runtime": "runtime",
    "sdk": "sdk",
    "command": "command",
    "base": "base",
}
APPLICATION_LIST_KEYS = {"tags": "tags", "required-flatpak": "requiredFlatpak"}
CONTEXT_LIST_KEYS = (
    "shared",
    "sockets",
    "devices",
    "features",
    "filesystems",
    "persistent",
    "unset-environment",
)


def metadata_to_entry(text):
    """Convert a flatpak app metadata keyfile into a flatnix DB entry, with
    the GLib calls Flatpak makes (string lists for the list keys, strings for
    the rest). Raises KeyfileError for metadata that GLib refuses to load or
    any value it cannot read (db/tests/check_glib.py, keyfile_entry: the
    same calls through GLib itself)."""
    kf = parse_keyfile(text)
    e = {"context": {}, "sessionBus": {}, "systemBus": {}, "environment": {}}
    app_other = {}
    for k, v in kf.get("Application", {}).items():
        if k in APPLICATION_KEYS:
            e[APPLICATION_KEYS[k]] = _unescape(v)
        elif k in APPLICATION_LIST_KEYS:
            e[APPLICATION_LIST_KEYS[k]] = keyfile_list(v)
        else:
            app_other[k] = _unescape(v)
    if app_other:
        e["applicationOther"] = app_other
    for k, v in kf.get("Context", {}).items():
        e["context"][k] = keyfile_list(v) if k in CONTEXT_LIST_KEYS else _unescape(v)
    e["sessionBus"] = {k: _unescape(v) for k, v in kf.get("Session Bus Policy", {}).items()}
    e["systemBus"] = {k: _unescape(v) for k, v in kf.get("System Bus Policy", {}).items()}
    e["environment"] = {k: _unescape(v) for k, v in kf.get("Environment", {}).items()}
    exts, policy, other = {}, {}, {}
    for g, kv in kf.items():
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
            exts[g[len("Extension ") :]] = {k: _unescape(v) for k, v in kv.items()}
        elif g.startswith("Policy "):
            policy[g[len("Policy ") :]] = {k: keyfile_list(v) for k, v in kv.items()}
        elif g == "USB Devices":
            e["usb"] = {k: keyfile_list(v) for k, v in kv.items()}
        elif g == "Extra Data":
            e["extraData"] = {k: _unescape(v) for k, v in kv.items()}
        elif g == "X-DConf":
            e["dconf"] = {k: _unescape(v) for k, v in kv.items()}
        else:
            other[g] = {k: _unescape(v) for k, v in kv.items()}
    if exts:
        e["extensions"] = exts
    if policy:
        e["policy"] = policy
    if other:
        e["otherGroups"] = other
    return e


# --------------------------------------------------------------------------
# Summary handling


class ScrapeError(RuntimeError):
    pass


class SignatureError(ScrapeError):
    """The summary's signature is missing, does not verify, or is not by the
    pinned key."""


class BadSignatureError(SignatureError):
    """A signature does not match the data (BADSIG)."""


def gpg_time(ts):
    """A time in GnuPG's status output: seconds since the epoch, or ISO 8601
    in its basic form (20261218T150327, UTC) when it contains a "T"."""
    if "T" in ts:
        t = datetime.datetime.strptime(ts, "%Y%m%dT%H%M%S").replace(tzinfo=datetime.UTC)
        return int(t.timestamp())
    return int(ts)


# gpgv status keywords that make a signature unusable
_SIG_FAILURES = ("BADSIG", "ERRSIG", "EXPSIG", "EXPKEYSIG", "REVKEYSIG", "NO_PUBKEY")


def verify_signature(data, sig_file, keyring, fingerprint, gpgv="gpgv"):
    """Verify `data` against an OSTree signature file (a{sv}, "ostree.gpgsigs"
    = aay of detached OpenPGP signatures), as OSTree does for a summary.

    Every signature is checked with gpgv against `keyring` alone. A
    signature that does not match the data (BADSIG) fails the whole check;
    others by unknown keys are ignored. At least one must be good (GOODSIG:
    a key neither expired nor revoked) and made by the primary key
    `fingerprint` or a subkey of it (VALIDSIG). Returns {"primaryKey",
    "signingKey", "signed"} of the newest such signature; raises
    SignatureError otherwise."""
    fingerprint = fingerprint.replace(" ", "").upper()
    try:
        meta = gvariant.decode(SIG_T, sig_file)
    except gvariant.GVariantError as e:
        raise SignatureError(f"the signature file is no OSTree signature file: {e}") from e
    sigs = meta.get("ostree.gpgsigs")
    if sigs is None or sigs[0] != "aay" or not sigs[1]:
        raise SignatureError("the signature file holds no ostree.gpgsigs signature")
    if not os.path.isfile(keyring):
        raise SignatureError(f"no keyring at {keyring}")
    exe = shutil.which(gpgv)
    if exe is None:
        raise SignatureError(f"{gpgv} not found: install GnuPG (db/README.md)")
    good, problems = [], []
    with tempfile.TemporaryDirectory(prefix="flatnix-gpgv-") as tmp:
        # its own home: no user configuration, trust database or other keys
        home = os.path.join(tmp, "home")
        os.mkdir(home, 0o700)
        data_path = os.path.join(tmp, "data")
        with open(data_path, "wb") as fh:
            fh.write(data)
        for i, sig in enumerate(sigs[1]):
            sig_path = os.path.join(tmp, f"sig{i:d}")
            with open(sig_path, "wb") as fh:
                fh.write(sig)
            p = subprocess.run(
                [
                    exe,
                    "--homedir",
                    home,
                    "--status-fd",
                    "1",
                    "--keyring",
                    os.path.abspath(keyring),
                    sig_path,
                    data_path,
                ],
                capture_output=True,
                check=False,
            )
            status = [
                line.split()[1:]
                for line in p.stdout.decode("utf-8", "replace").splitlines()
                if line.startswith("[GNUPG:] ") and len(line.split()) > 1
            ]
            words = {st[0] for st in status}
            failed = sorted(words & set(_SIG_FAILURES))
            if "BADSIG" in words:
                raise BadSignatureError(f"signature {i:d}: BADSIG: it does not match the data")
            valid = [st[1:] for st in status if st[0] == "VALIDSIG" and len(st) >= 11]
            if p.returncode != 0 or failed or "GOODSIG" not in words or not valid:
                why = " ".join(failed) or "not valid"
                problems.append(f"signature {i:d}: {why} (gpgv exit {p.returncode:d})")
                continue
            signing, ts, primary = valid[0][0], valid[0][2], valid[0][9]
            if primary.upper() != fingerprint:
                problems.append(f"signature {i:d}: by {primary}, not the pinned key {fingerprint}")
                continue
            good.append((gpg_time(ts), signing.upper(), primary.upper()))
    if not good:
        raise SignatureError("no valid signature by the pinned key: " + "; ".join(problems))
    ts, signing, primary = max(good)
    signed = datetime.datetime.fromtimestamp(ts, datetime.UTC).strftime(_TIME_FMT)
    return {"primaryKey": primary, "signingKey": signing, "signed": signed}


def fetch_verified(f, path, log, keyring=None, fingerprint=None):
    """Download `path` and `path`.sig and verify it with Flathub's pinned
    key, or the one given (verify_signature). Returns (data, signature info
    for the meta).

    The two are separate requests: a server or cache that changes them in
    between serves a signature of another summary (BADSIG). The pair is
    then downloaded again, once; a second BADSIG fails."""
    for attempt in range(2):
        data = f.get(path, cacheable=False)
        try:
            sig = f.get(path + ".sig", cacheable=False)
        except RuntimeError as e:
            raise SignatureError(f"no signature for {path}: {e}") from e
        try:
            info = verify_signature(
                data, sig, keyring or FLATHUB_KEYRING, fingerprint or FLATHUB_KEY_FINGERPRINT
            )
            break
        except BadSignatureError as e:
            if attempt:
                raise
            log(f"{path}: {e}; downloading {path} and its signature again")
    log(f"{path}: signed {info['signed']} by {info['signingKey']} (key {info['primaryKey']})")
    return data, {"file": path + ".sig", **info}


def parse_summary_index(data):
    idx, meta = gvariant.decode(SUMMARY_IDX_T, data)
    return {name: digest.hex() for name, (digest, _hist, _md) in idx.items()}, meta


def load_summary_index(f):
    """summary.idx without its signature (db/check_aliases.py, which only
    reads app IDs and end-of-life data from it, not permissions)."""
    return parse_summary_index(f.get("summary.idx", cacheable=False))


# A previous database without a recorded signature (written before scrape.py
# recorded it) has only its generation time; the summary it came from was
# signed some time before that.
GENERATED_SLACK = datetime.timedelta(days=3)


def check_not_older(signature, prev_dir):
    """Refuse a summary signed before the one the previous database came
    from: an old, validly signed summary would roll permissions back.
    Without the previous signature's time, refuse one signed more than
    GENERATED_SLACK before the previous database was generated. Without
    a previous database there is nothing to compare with."""
    try:
        with open(os.path.join(prev_dir, "flathub-permissions.meta.json")) as fh:
            prev_meta = json.load(fh)
    except FileNotFoundError:
        return
    if not isinstance(prev_meta, dict):
        raise SignatureError(f"{prev_dir}/flathub-permissions.meta.json is not an object")
    prev = (prev_meta.get("signature") or {}).get("signed")
    what = "the previous database's signature"
    if not prev and prev_meta.get("generated"):
        generated = datetime.datetime.strptime(prev_meta["generated"], _TIME_FMT)
        prev = (generated - GENERATED_SLACK).strftime(_TIME_FMT)
        what = (
            f"the previous database's generation ({prev_meta['generated']}) less {GENERATED_SLACK}"
        )
    if prev and signature["signed"] < prev:
        raise SignatureError(
            f"the summary was signed {signature['signed']}, older than {what} "
            f"({prev}): refusing to roll back"
        )


def key_expiry(keyring, gpg="gpg"):
    """The earliest expiry (seconds since the epoch) of the primary keys and
    subkeys in `keyring`, or None if none expires."""
    exe = shutil.which(gpg)
    if exe is None:
        raise ScrapeError(f"{gpg} not found: install GnuPG (db/README.md)")
    with tempfile.TemporaryDirectory(prefix="flatnix-gpg-") as home, open(keyring, "rb") as fh:
        p = subprocess.run(
            [exe, "--homedir", home, "--batch", "--with-colons", "--show-keys"],
            stdin=fh,
            capture_output=True,
            check=False,
        )
        subprocess.run(
            ["gpgconf", "--homedir", home, "--kill", "all"], capture_output=True, check=False
        )
    if p.returncode != 0:
        raise ScrapeError(f"gpg cannot read {keyring}: {p.stderr.decode(errors='replace')}")
    found = [
        gpg_time(f[6])
        for f in (line.split(":") for line in p.stdout.decode().splitlines())
        if f[0] in ("pub", "sub") and len(f) > 6 and f[6]
    ]
    return min(found) if found else None


def check_key_expiry(keyring, days, log):
    """0 if no key in `keyring` expires within `days` days, else 1."""
    expires = key_expiry(keyring)
    if expires is None:
        log(f"{keyring}: no expiry")
        return 0
    when = datetime.datetime.fromtimestamp(expires, datetime.UTC).strftime(_TIME_FMT)
    left = (expires - time.time()) / 86400
    if left < days:
        log(
            f"{keyring}: a key expires {when}, in {left:.0f} days: update the pin "
            '(db/README.md, "The signing key")'
        )
        return 1
    log(f"{keyring}: expires {when}, in {left:.0f} days")
    return 0


def load_subsummary(f, digest):
    raw = f.get(f"summaries/{digest}.gz")
    data = gzip.decompress(raw)
    got = hashlib.sha256(data).hexdigest()
    if got != digest:
        raise RuntimeError(f"subsummary {digest} checksum mismatch (got {got})")
    refs, meta = gvariant.decode(SUMMARY_T, data)
    return refs, meta


def iter_ref_metadata(refs, summary_meta):
    """Yield (ref, commit_hex, refmeta_dict, metadata_text).

    Handles the current per-ref "xa.data" layout and the legacy
    summary-level "xa.cache" (a{s(tts)}) layout."""
    legacy = {}
    if "xa.cache" in summary_meta:
        cache = summary_meta["xa.cache"][1]
        if isinstance(cache, tuple):  # variant-in-variant in some versions
            cache = cache[1]
        legacy = cache or {}
    sparse = {}
    if "xa.sparse-cache" in summary_meta:  # legacy: eol / eolr / eds live here
        sparse = summary_meta["xa.sparse-cache"][1] or {}
    for name, (_size, csum, md) in refs:
        if name in sparse:
            md = {**sparse[name], **md}
        text = None
        if "xa.data" in md:
            text = md["xa.data"][1][2]
        elif name in legacy:
            text = legacy[name][2]
        yield name, csum.hex(), md, text


# --------------------------------------------------------------------------
# Appstream


def fetch_appstream(f, refs, arch="x86_64"):
    """Fetch appstream2/<arch> -> appstream.xml bytes via raw OSTree objects."""
    by = {n: c for n, (_s, c, _m) in refs}
    csum = None
    for name in ("appstream2/" + arch, "appstream/" + arch):
        if name in by:
            csum = by[name].hex()
            break
    if csum is None:
        raise RuntimeError("no appstream ref in summary")

    def obj(c, ext):
        return f.get(f"objects/{c[:2]}/{c[2:]}.{ext}")

    commit = gvariant.decode(COMMIT_T, obj(csum, "commit"))
    root = commit[6].hex()
    files, _dirs = gvariant.decode(DIRTREE_T, obj(root, "dirtree"))
    want = {n: c.hex() for n, c in files}
    for fname in ("appstream.xml", "appstream.xml.gz"):
        if fname in want:
            raw = obj(want[fname], "filez")
            hlen = struct.unpack(">I", raw[:4])[0]
            content = zlib.decompress(raw[8 + hlen :], -15)
            if fname.endswith(".gz"):
                content = gzip.decompress(content)
            return content, csum
    raise RuntimeError("appstream.xml not found in appstream commit")


def _text(el):
    return (el.text or "").strip() if el is not None else ""


def build_desktop_index(xml_bytes, known_apps):
    root = ET.fromstring(xml_bytes)
    apps = {}
    for comp in root.iter("component"):
        bundle = None
        for b in comp.findall("bundle"):
            if b.get("type", "flatpak") == "flatpak" and _text(b).startswith("app/"):
                bundle = _text(b)
        if not bundle:
            continue
        appid = bundle.split("/")[1]
        cid = _text(comp.find("id"))
        name = ""
        for n in comp.findall("name"):
            if not n.get("{http://www.w3.org/XML/1998/namespace}lang"):
                name = _text(n)
                break
        summary = ""
        for n in comp.findall("summary"):
            if not n.get("{http://www.w3.org/XML/1998/namespace}lang"):
                summary = _text(n)
                break
        rec = apps.setdefault(
            appid,
            {
                "metainfoId": cid,
                "type": comp.get("type"),
                "name": name,
                "summary": summary,
                "desktopIds": [],
                "providesIds": [],
                "binaries": [],
                "homepage": None,
                "license": _text(comp.find("project_license")) or None,
            },
        )
        for la in comp.findall("launchable"):
            if la.get("type") == "desktop-id" and _text(la):
                rec["desktopIds"].append(_text(la))
        for p in comp.findall("provides/id"):
            if _text(p):
                rec["providesIds"].append(_text(p))
        for p in comp.findall("provides/binary"):
            if _text(p):
                rec["binaries"].append(_text(p))
        for u in comp.findall("url"):
            if u.get("type") == "homepage" and rec["homepage"] is None:
                rec["homepage"] = _text(u)

    # key -> {appid: own}; "own" = the key is derived from the app's own id
    cand = {"desktopId": {}, "metainfoId": {}}
    by_binary = {}

    def put(tname, key, appid, own):
        d = cand[tname].setdefault(key, {})
        d[appid] = d.get(appid, False) or own

    for appid in sorted(apps):
        rec = apps[appid]
        for k in ("desktopIds", "providesIds", "binaries"):
            rec[k] = sorted(set(rec[k]))
        rec["inFlathubPermissions"] = appid in known_apps
        put(
            "metainfoId", rec["metainfoId"], appid, rec["metainfoId"] in (appid, appid + ".desktop")
        )
        for pid in rec["providesIds"]:
            put("metainfoId", pid, appid, False)
        dids = set(rec["desktopIds"])
        dids.add(appid + ".desktop")
        for pid in rec["providesIds"]:
            if pid.endswith(".desktop"):
                dids.add(pid)
        for d in sorted(dids):
            put("desktopId", d, appid, d.startswith(appid + "."))
        for b in rec["binaries"]:
            by_binary.setdefault(b, [])
            if appid not in by_binary[b]:
                by_binary[b].append(appid)

    # Unambiguous keys map directly.  A key claimed by several apps maps to
    # the single app whose own id it is derived from; otherwise it is left
    # OUT of the lookup table and only listed in "conflicts".
    tables, conflicts = {}, {}
    for tname, keys in cand.items():
        t = tables[tname] = {}
        for key, apps_for in keys.items():
            if len(apps_for) == 1:
                t[key] = next(iter(apps_for))
                continue
            owns = [a for a, own in apps_for.items() if own]
            winner = owns[0] if len(owns) == 1 else None
            if winner:
                t[key] = winner
            conflicts[tname + ":" + key] = {"candidates": sorted(apps_for), "resolvedTo": winner}
    by_desktop, by_metainfo = tables["desktopId"], tables["metainfoId"]
    return {
        "byDesktopId": dict(sorted(by_desktop.items())),
        "byMetainfoId": dict(sorted(by_metainfo.items())),
        "byBinary": dict(sorted(by_binary.items())),
        "conflicts": dict(sorted(conflicts.items())),
        "apps": {
            k: {kk: vv for kk, vv in v.items() if vv not in (None, [], "")}
            for k, v in sorted(apps.items())
        },
    }


# --------------------------------------------------------------------------


def normalize_for_compare(entry, arch):
    e = json.loads(json.dumps(entry).replace("/" + arch + "/", "/@ARCH@/"))
    for k in (
        "commit",
        "commits",
        "eol",
        "eolRebase",
        "extraDataSize",
        "arches",
        "verified",
        "floss",
    ):
        e.pop(k, None)
    return e


def scrape(args, log):
    """Download + convert.  Returns {filename: object} plus the meta dict;
    raises ScrapeError on anything that would yield an incomplete DB."""
    explicit_arches = bool(args.arch)
    arches = args.arch or (["x86_64"] if args.legacy_summary else ["x86_64", "aarch64"])
    if len(set(arches)) != len(arches):
        raise ScrapeError("duplicate --arch")
    primary = arches[0]

    f = Fetcher(args.repo, args.cache_dir)
    sources = {}
    per_arch = {}  # arch -> {appid: entry}
    runtime_refs = {}  # "id/arch/branch" -> metadata text
    primary_refs = None
    flags = {}  # (subset, arch) -> set(appids)
    missing_fields = []

    if args.legacy_summary:
        # The legacy summary is a single multi-arch file, but Flathub only
        # lists x86_64 refs in it (other arches live in subsummaries only).
        if explicit_arches and arches != ["x86_64"]:
            raise ScrapeError(
                "--legacy-summary only provides x86_64 (got --arch {})".format(",".join(arches))
            )
        log("fetching legacy summary ...")
        data, signature = fetch_verified(f, "summary", log, args.keyring, args.key_fingerprint)
        check_not_older(signature, args.prev_dir or args.out_dir)
        refs, smeta = gvariant.decode(SUMMARY_T, data)
        ref_sets = {"x86_64": (refs, smeta)}
        sources["summary"] = args.repo + "summary"
        missing_fields += ["verified", "floss"]  # subset summaries exist only via summary.idx
    else:
        data, signature = fetch_verified(f, "summary.idx", log, args.keyring, args.key_fingerprint)
        check_not_older(signature, args.prev_dir or args.out_dir)
        sub_digests, _idx_meta = parse_summary_index(data)
        sources["summary.idx"] = args.repo + "summary.idx"
        missing = [a for a in arches if a not in sub_digests]
        if missing:
            raise ScrapeError(
                "no subsummary for arch(es) {}; available: {}".format(
                    ",".join(missing), ",".join(sorted(k for k in sub_digests if "-" not in k))
                )
            )
        ref_sets = {}
        for arch in arches:
            log("fetching subsummary", arch, sub_digests[arch])
            ref_sets[arch] = load_subsummary(f, sub_digests[arch])
            sources["subsummary:" + arch] = sub_digests[arch]
        if args.no_subsets:
            missing_fields += ["verified", "floss"]
        else:
            for subset in ("verified", "floss"):
                for arch in arches:
                    key = f"{subset}-{arch}"
                    if key not in sub_digests:
                        log("warning: no subsummary", key)
                        continue
                    log("fetching subsummary", key)
                    r, _m = load_subsummary(f, sub_digests[key])
                    sources["subsummary:" + key] = sub_digests[key]
                    flags[(subset, arch)] = {
                        n.split("/")[1]
                        for n, _ in r
                        if n.startswith("app/") and n.endswith("/" + args.branch)
                    }

    for arch in arches:
        refs, smeta = ref_sets[arch]
        if arch == primary:
            primary_refs = refs
        apps = {}
        for name, csum, md, text in iter_ref_metadata(refs, smeta):
            parts = name.split("/")
            if len(parts) != 4:
                continue
            kind, rid, rarch, branch = parts
            if kind == "runtime" and text:
                runtime_refs[f"{rid}/{rarch}/{branch}"] = text
                continue
            if kind != "app" or branch != args.branch or rarch != arch:
                continue
            if text is None:
                log("warning: no metadata for", name)
                continue
            try:
                e = metadata_to_entry(text)
            except KeyfileError as err:
                # Flatpak cannot load it either (GLib refuses it): no entry
                log(f"warning: left out {name}: its metadata does not load in GLib ({err})")
                continue
            e["commit"] = csum
            if "eol" in md:
                e["eol"] = md["eol"][1]
            if "eolr" in md:
                e["eolRebase"] = md["eolr"][1]
            if "eds" in md:
                e["extraDataSize"] = md["eds"][1][1]
            apps[rid] = e
        per_arch[arch] = apps
        log(f"{arch}: {len(apps):d} app refs on branch {args.branch}")
        if len(apps) < args.min_apps:
            raise ScrapeError(
                f"only {len(apps):d} {arch} apps on branch {args.branch} "
                f"(< --min-apps {args.min_apps:d}); refusing to write"
            )

    # Merge architectures: primary arch entry is canonical, other arches are
    # recorded in "arches" and, if their permissions differ, "archOverrides".
    out = {}
    all_ids = sorted(set().union(*[set(a) for a in per_arch.values()]))
    for appid in all_ids:
        present = [a for a in arches if appid in per_arch.get(a, {})]
        base_arch = present[0]
        e = dict(per_arch[base_arch][appid])
        e["arches"] = present
        e.pop("commit", None)
        e["commits"] = {a: per_arch[a][appid]["commit"] for a in present}
        overrides = {}
        base_norm = normalize_for_compare(e, base_arch)
        for a in present[1:]:
            o = per_arch[a][appid]
            on = normalize_for_compare(o, a)
            diff = {k: o.get(k) for k in set(on) | set(base_norm) if on.get(k) != base_norm.get(k)}
            if diff:
                overrides[a] = diff
        if overrides:
            e["archOverrides"] = overrides
        for subset in ("verified", "floss"):
            sets = [flags[(subset, a)] for a in present if (subset, a) in flags]
            if sets:
                e[subset] = any(appid in s for s in sets)
        out[appid] = e

    # Runtimes referenced by apps: record their [Context]/bus/[Environment]
    # because flatpak merges the runtime's metadata context under the app's.
    runtimes = {}
    used = {e.get("runtime") for e in out.values()}
    for ref in sorted(r for r in used if r):
        if ref in runtime_refs:
            try:
                r = metadata_to_entry(runtime_refs[ref])
            except KeyfileError as err:
                log(f"warning: left out runtime {ref}: its metadata does not load in GLib ({err})")
                continue
            runtimes[ref] = {
                k: r[k] for k in ("context", "sessionBus", "systemBus", "environment") if r.get(k)
            }
    missing_rt = sorted(r for r in used if r and r not in runtime_refs)

    files = {"flathub-permissions.json": out, "flathub-runtimes.json": runtimes}
    index_info = None
    if not args.no_appstream:
        log("fetching appstream ...")
        xml_bytes, as_commit = fetch_appstream(f, primary_refs, primary)
        sources["appstream"] = f"appstream2/{primary}@{as_commit}"
        idx = build_desktop_index(xml_bytes, set(out))
        if len(idx["byDesktopId"]) < args.min_apps // 2:
            raise ScrapeError(
                f"desktop index suspiciously small ({len(idx['byDesktopId']):d} keys)"
            )
        files["desktop-id-index.json"] = idx
        index_info = {k: len(v) for k, v in idx.items()}
        index_info["refreshed"] = True
        index_info["dbAppsWithoutAppstream"] = sum(1 for a in out if a not in idx["apps"])

    meta = {
        "schemaVersion": SCHEMA_VERSION,
        "generated": datetime.datetime.now(datetime.UTC).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "repo": args.repo,
        "branch": args.branch,
        "mode": "legacy-summary" if args.legacy_summary else "summary.idx",
        "arches": arches,
        "missingFields": missing_fields,
        "sources": sources,
        "signature": signature,
        "counts": {
            "apps": len(out),
            **{"apps_" + a: len(v) for a, v in per_arch.items()},
            "runtimes": len(runtimes),
            "withArchOverrides": sum(1 for e in out.values() if "archOverrides" in e),
            "eol": sum(1 for e in out.values() if "eol" in e or "eolRebase" in e),
            "extraData": sum(1 for e in out.values() if "extraData" in e),
            "verified": sum(1 for e in out.values() if e.get("verified")),
        },
        "missingRuntimes": missing_rt,
        "desktopIndex": index_info,
        "download": {"requests": f.requests, "bytes": f.bytes},
    }
    return files, meta


def main():
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    here = os.path.dirname(os.path.abspath(__file__))
    ap.add_argument("--out-dir", default=here)
    ap.add_argument(
        "--prev-dir",
        default=None,
        help="directory holding the previous DB (default: --out-dir); with "
        "--no-appstream its desktop-id-index.json is carried over",
    )
    ap.add_argument(
        "--arch",
        action="append",
        help="architectures (default: x86_64 aarch64; legacy: x86_64); first is primary",
    )
    ap.add_argument("--branch", default="stable")
    ap.add_argument("--cache-dir", default=None, help="cache downloaded objects here")
    ap.add_argument("--repo", default=REPO)
    ap.add_argument(
        "--keyring",
        default=None,
        help="binary OpenPGP keyring the summary's signature is checked against "
        "(default: flathub.gpg next to this script, Flathub's pinned key)",
    )
    ap.add_argument(
        "--key-fingerprint",
        default=None,
        help="primary key fingerprint a valid signature must be made by "
        f"(default: {FLATHUB_KEY_FINGERPRINT})",
    )
    ap.add_argument(
        "--check-key-expiry",
        type=int,
        default=None,
        metavar="DAYS",
        help="only check that no key of the keyring (--keyring) expires within DAYS days; "
        "exit 1 if one does",
    )
    ap.add_argument(
        "--no-appstream",
        action="store_true",
        help="do not refresh desktop-id-index.json (the previous one is kept, marked stale)",
    )
    ap.add_argument("--no-subsets", action="store_true", help="skip verified/floss subsummaries")
    ap.add_argument(
        "--legacy-summary",
        action="store_true",
        help="use the 13 MB legacy /repo/summary instead of summary.idx (x86_64 only, "
        "no verified/floss flags)",
    )
    ap.add_argument(
        "--min-apps",
        type=int,
        default=1000,
        help="fail if any arch yields fewer apps than this (default 1000)",
    )
    ap.add_argument("--indent", type=int, default=1, help="JSON indent (0 = compact)")
    args = ap.parse_args()
    log = lambda *a: print(*a, file=sys.stderr)  # noqa: E731
    prev_dir = args.prev_dir or args.out_dir

    if args.check_key_expiry is not None:
        try:
            return check_key_expiry(args.keyring or FLATHUB_KEYRING, args.check_key_expiry, log)
        except (ScrapeError, OSError, ValueError) as e:
            log(f"error: {type(e).__name__}: {e}")
            return 1

    try:
        files, meta = scrape(args, log)
    except (
        ScrapeError,
        gvariant.GVariantError,
        RuntimeError,
        OSError,
        ValueError,
        KeyError,
        IndexError,
        TypeError,
        struct.error,
        ET.ParseError,
        zlib.error,
    ) as e:
        log(f"error: {type(e).__name__}: {e}")
        log("nothing written")
        return 1

    if args.no_appstream:
        # Keep the previous index, and say so in meta instead of pretending.
        prev_idx = os.path.join(prev_dir, "desktop-id-index.json")
        prev_meta = {}
        try:
            with open(os.path.join(prev_dir, "flathub-permissions.meta.json")) as fh:
                prev_meta = json.load(fh)
        except (OSError, ValueError):
            pass
        if os.path.exists(prev_idx):
            with open(prev_idx, encoding="utf-8") as fh:
                idx = json.load(fh)
            if os.path.realpath(prev_dir) != os.path.realpath(args.out_dir):
                files["desktop-id-index.json"] = idx
            info = dict(prev_meta.get("desktopIndex") or {})
            info["refreshed"] = False
            info["fromGeneration"] = prev_meta.get("generated")
            info["fromSource"] = prev_meta.get("sources", {}).get("appstream")
            meta["desktopIndex"] = info
        else:
            meta["desktopIndex"] = None

    os.makedirs(args.out_dir, exist_ok=True)
    indent = args.indent or None
    seps = (",", ":") if not indent else (",", ": ")
    files["flathub-permissions.meta.json"] = meta

    # Stage every file first, then rename them all in one go, so a failure
    # never leaves a half-updated set of files behind.
    staged = []
    try:
        for name, obj in files.items():
            p = os.path.join(args.out_dir, name)
            tmp = p + ".tmp"
            with open(tmp, "w", encoding="utf-8") as fh:
                json.dump(
                    obj, fh, indent=indent, sort_keys=True, ensure_ascii=False, separators=seps
                )
                fh.write("\n")
            staged.append((tmp, p))
    except BaseException:
        for tmp, _ in staged:
            try:
                os.unlink(tmp)
            except OSError:
                pass
        raise
    for tmp, p in staged:
        os.replace(tmp, p)
        log(f"wrote {p} ({os.path.getsize(p):d} bytes)")
    log(json.dumps(meta["counts"]))
    return 0


if __name__ == "__main__":
    sys.exit(main())
