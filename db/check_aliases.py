#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check lib/data/aliases.json against Flathub and nixpkgs.

Every entry maps a nixpkgs name (byPname: a package's pname; byDesktopId: a
desktop file it ships; byBinary: a program in its bin/) to a Flathub app ID.
The builder adopts that ID without corroboration (architecture.md 5.2 step
4), so a wrong entry gives a package another app's Flathub permissions and
its ~/.var/app directory. Each entry gets these checks:

  flathub      the target is on Flathub, is not end of life and was not
               renamed (eolRebase). Source: the OSTree summary (summary.idx
               plus the x86_64 and aarch64 subsummaries) or, with
               --flathub db, the checked-in database.
  nixpkgs:SPEC the key still names something at that nixpkgs release:
               byPname a package's pname; byDesktopId and byBinary a file
               that the package(s) of the same target ship. Sources: the
               release's packages.json.br, store-paths.xz, the binary
               cache's .ls file listings and pkgs/top-level/aliases.nix.
  identity     the packages with that pname are the Flathub app (homepage,
               app-ID and program-name evidence), not a namesake.
  consistency  byDesktopId only: what the desktop-id-index maps the key to.

Each check is ok, info, warn, error or skip (not verifiable: unfree packages
that Hydra does not build, no cached data offline). Exit status: 0 nothing
to report, 1 an error, 2 warnings only, 3 the check could not run.

Downloads are cached under $XDG_CACHE_HOME/flatnix/alias-check; a run with a
warm cache makes one conditional request (summary.idx). Python 3.14 or newer
reads the zstd-compressed .ls listings; packages.json.br needs the brotli
module or the brotli program.

  check_aliases.py [--repo DIR] [--flathub summary|db] [--nixpkgs SPEC]...
                   [--offline] [--no-files] [--format table|json|markdown]
                   [--fix-renames] [--verbose]
  SPEC: locked (the flake.lock revision; default) or a channel such as
        nixos-26.11 (its current release).
"""

import argparse
import codecs
import concurrent.futures
import contextlib
import gzip
import hashlib
import http.client
import json
import lzma
import os
import posixpath
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import scrape  # noqa: E402

USER_AGENT = "flatnix-alias-check/1 (+python-urllib)"
FLATHUB = scrape.REPO
CHANNELS = "https://channels.nixos.org/"
RELEASES = "https://releases.nixos.org/"
S3_LIST = "https://nix-releases.s3.amazonaws.com/"
BINARY_CACHE = "https://cache.nixos.org/"
NIXPKGS_RAW = "https://raw.githubusercontent.com/NixOS/nixpkgs/"

ARCHES = ("x86_64", "aarch64")
SCHEMA_VERSION = 1
STATUSES = ("error", "warn", "skip", "info", "ok")  # most severe first
MAX_HOPS = 3  # symlinked directories followed per lookup
MAX_CANDIDATES = 12
MISSING_RETRY = 24 * 3600  # a .ls 404 is retried after a day
KEEP_RELEASES = 3
KEEP_FLATHUB = 2
MARKDOWN_LIMIT = 20000
# Fewer than this many is a format change or a broken download, not the
# real data: the check fails instead of reporting every entry missing (or,
# for store paths, skipping every file check).
MIN_FLATHUB_APPS = 1000
MIN_PACKAGES = 20000
MIN_STORE_PATHS = 20000

EXIT_OK, EXIT_ERROR, EXIT_WARN, EXIT_FAILED = 0, 1, 2, 3


class CheckFailed(Exception):
    """The check could not run (exit 3)."""


# ---------------------------------------------------------------------------
# network and cache


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *_args, **_kwargs):
        return None


class Net:
    """urllib with retries, conditional GETs and a request counter."""

    def __init__(self, offline=False, retries=3, timeout=60):
        self.offline = offline
        self.retries = retries
        self.timeout = timeout
        self.requests = 0
        self.bytes = 0
        self._lock = threading.Lock()
        self._plain = urllib.request.build_opener()
        self._noredir = urllib.request.build_opener(_NoRedirect)

    def request(self, url, headers=None, ok=(200,), redirect=True):
        """Return (status, headers, body). Statuses outside `ok` raise."""
        if self.offline:
            raise CheckFailed(f"offline, but {url} is needed")
        opener = self._plain if redirect else self._noredir
        hdrs = {"User-Agent": USER_AGENT, **(headers or {})}
        last = None
        for attempt in range(self.retries):
            try:
                req = urllib.request.Request(url, headers=hdrs)
                with opener.open(req, timeout=self.timeout) as r:
                    status, rh, body = r.status, r.headers, r.read()
            except urllib.error.HTTPError as e:
                status, rh, body = e.code, e.headers, b""
                if status not in ok and (status >= 500 or status == 429):
                    last = e
                    time.sleep(1.5 * (attempt + 1))
                    continue
            except (
                urllib.error.URLError,
                http.client.HTTPException,  # IncompleteRead: a cut-off body
                TimeoutError,
                ConnectionError,
            ) as e:
                last = e
                time.sleep(1.5 * (attempt + 1))
                continue
            with self._lock:
                self.requests += 1
                self.bytes += len(body)
            if status not in ok:
                raise CheckFailed(f"{url}: HTTP {status}")
            return status, rh, body
        raise CheckFailed(f"failed to fetch {url}: {last}")

    def get(self, url, **kw):
        return self.request(url, **kw)[2]


class Cache:
    """Files under one directory, written atomically."""

    def __init__(self, root):
        self.root = root

    def path(self, rel):
        return os.path.join(self.root, rel)

    def read(self, rel):
        try:
            with open(self.path(rel), "rb") as f:
                data = f.read()
        except OSError:
            return None
        return gzip.decompress(data) if rel.endswith(".gz") else data

    def write(self, rel, data):
        p = self.path(rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        if rel.endswith(".gz"):
            data = gzip.compress(data, compresslevel=6, mtime=0)
        tmp = f"{p}.tmp.{os.getpid()}.{threading.get_ident()}"
        try:
            with open(tmp, "wb") as f:
                f.write(data)
            os.replace(tmp, p)
        except BaseException:
            with contextlib.suppress(OSError):
                os.unlink(tmp)
            raise

    def read_json(self, rel):
        data = self.read(rel)
        if data is None:
            return None
        try:
            return json.loads(data)
        except ValueError:
            return None

    def write_json(self, rel, obj):
        self.write(rel, json.dumps(obj, separators=(",", ":"), sort_keys=True).encode())

    def touch(self, rel):
        try:
            os.utime(self.path(rel))
        except OSError:
            pass

    def prune(self, rel_dir, keep, match=None):
        """Keep the `keep` most recently modified entries of a directory."""
        d = self.path(rel_dir)
        try:
            names = [n for n in os.listdir(d) if match is None or match(n)]
        except OSError:
            return
        names.sort(key=lambda n: os.path.getmtime(os.path.join(d, n)), reverse=True)
        for n in names[keep:]:
            p = os.path.join(d, n)
            if os.path.isdir(p):
                shutil.rmtree(p, ignore_errors=True)
            else:
                os.unlink(p)


def default_cache_dir():
    base = os.environ.get("XDG_CACHE_HOME") or os.path.join(os.path.expanduser("~"), ".cache")
    return os.path.join(base, "flatnix", "alias-check")


# ---------------------------------------------------------------------------
# Flathub


def rebase_id(ref):
    """'app/<id>/<arch>/<branch>' (or a bare ID) -> '<id>'."""
    if not ref:
        return None
    parts = ref.split("/")
    return parts[1] if len(parts) >= 2 and parts[0] == "app" else ref


def flathub_from_db(perms):
    out = {}
    for app, e in perms.items():
        rec = {"arches": sorted(e.get("arches") or (e.get("commits") or {}).keys())}
        if e.get("eol"):
            rec["eol"] = e["eol"]
        if e.get("eolRebase"):
            rec["eolRebase"] = rebase_id(e["eolRebase"])
        out[app] = rec
    return out


class SummaryFetcher:
    """The fetcher scrape.load_summary_index/load_subsummary expect:
    summary.idx with a conditional GET, subsummaries (content-addressed)
    straight from Flathub."""

    def __init__(self, net, cache):
        self.net = net
        self.cache = cache
        self.not_modified = False
        self._pending = None

    def commit(self):
        """Cache the summary.idx just downloaded, once it parsed: a bad copy
        cached with its ETag would be served back (304) until it changes."""
        if self._pending:
            body, etag = self._pending
            self.cache.write("flathub/summary.idx", body)
            self.cache.write("flathub/summary.idx.etag", etag)
            self._pending = None

    def get(self, path, cacheable=True):  # noqa: ARG002  (scrape.Fetcher.get)
        if path != "summary.idx":
            return self.net.get(FLATHUB + path)
        old = self.cache.read("flathub/summary.idx")
        etag = (self.cache.read("flathub/summary.idx.etag") or b"").decode()
        headers = {"If-None-Match": etag} if old is not None and etag else {}
        status, rh, body = self.net.request(FLATHUB + path, headers=headers, ok=(200, 304))
        if status == 304:
            self.not_modified = True
            return old
        self._pending = (body, (rh.get("ETag") or "").encode())
        return body


def flathub_from_summary(net, cache):
    """{appId: {arches, eol?, eolRebase?}} from the summary, and a source
    description. The table is cached under the subsummary digests."""
    f = SummaryFetcher(net, cache)
    idx, _meta = scrape.load_summary_index(f)
    missing = [a for a in ARCHES if a not in idx]
    if missing:
        raise CheckFailed(f"summary.idx lists no subsummary for {', '.join(missing)}")
    digests = [idx[a] for a in ARCHES]
    rel = f"flathub/apps-{'-'.join(d[:20] for d in digests)}.json.gz"
    table = cache.read_json(rel)
    if table is None:
        table = {}
        for arch, digest in zip(ARCHES, digests, strict=True):
            refs, smeta = scrape.load_subsummary(f, digest)
            for name, _csum, md, _text in scrape.iter_ref_metadata(refs, smeta):
                parts = name.split("/")
                if len(parts) != 4 or parts[0] != "app" or parts[3] != "stable":
                    continue
                rec = table.setdefault(parts[1], {"arches": []})
                rec["arches"].append(arch)
                if "eol" in md:
                    rec["eol"] = md["eol"][1]
                if "eolr" in md:
                    rec["eolRebase"] = rebase_id(md["eolr"][1])
        if len(table) < MIN_FLATHUB_APPS:
            raise CheckFailed(
                f"the Flathub summary lists {len(table)} apps (expected at least "
                f"{MIN_FLATHUB_APPS}): its format may have changed"
            )
        if not any(r.get("eol") for r in table.values()):
            # hundreds are: renamed metadata keys would pass every EOL app
            raise CheckFailed(
                "no app in the Flathub summary is end of life: its metadata keys may have changed"
            )
        cache.write_json(rel, table)
        cache.prune("flathub", KEEP_FLATHUB, lambda n: n.startswith("apps-"))
    else:
        cache.touch(rel)
    f.commit()
    source = {
        "kind": "summary",
        "digests": dict(zip(ARCHES, digests, strict=True)),
        "summaryIdx": "not modified" if f.not_modified else "downloaded",
    }
    return table, source


# ---------------------------------------------------------------------------
# nixpkgs: release lookup


def read_lock(path):
    """(rev, channel) of the flake's nixpkgs input."""
    with open(path, encoding="utf-8") as f:
        lock = json.load(f)
    root = lock["nodes"][lock.get("root", "root")]
    name = root["inputs"]["nixpkgs"]
    node = lock["nodes"][name if isinstance(name, str) else name[-1]]
    rev = node["locked"]["rev"]
    channel = (node.get("original") or {}).get("ref") or "nixos-unstable"
    return rev, channel


def channel_path(channel):
    """'nixos-unstable' -> 'nixos/unstable', 'nixos-26.11' -> 'nixos/26.11'."""
    m = re.fullmatch(r"nixos-([0-9][0-9]\.[0-9][0-9](?:-small)?|unstable(?:-small)?)", channel)
    if not m:
        raise CheckFailed(f"unsupported channel {channel!r} (nixos-unstable, nixos-YY.MM)")
    return f"nixos/{m.group(1)}"


def release_series(release):
    """'nixos-27.05pre1139489.a349d4b3ce42' -> '27.05pre'."""
    m = re.match(r"nixos-([0-9][0-9]\.[0-9][0-9](?:pre|beta)?)", release)
    return m.group(1) if m else None


def release_order(release):
    """A sort key of a release name, or None: 'nixos-26.11.3221.1fbe61b5b277'
    < 'nixos-27.05pre1139489.a349d4b3ce42' < 'nixos-27.05pre1143916.23bf3288d87f'
    < 'nixos-27.05beta2.0123456789ab' < 'nixos-27.05.1.0123456789ab'."""
    m = re.fullmatch(
        r"nixos-([0-9][0-9])\.([0-9][0-9])(pre|beta|\.)([0-9]+)\.[0-9a-f]+", release or ""
    )
    if not m:
        return None
    stage = {"pre": 0, "beta": 1, ".": 2}[m.group(3)]
    return (int(m.group(1)), int(m.group(2)), stage, int(m.group(4)))


def previous_series(series):
    """'27.05pre' -> '26.11pre', '26.11' -> '26.05'."""
    m = re.fullmatch(r"([0-9][0-9])\.([0-9][0-9])(.*)", series)
    if not m:
        return None
    yy, mm, rest = int(m.group(1)), int(m.group(2)), m.group(3)
    return f"{yy - 1:02d}.11{rest}" if mm <= 5 else f"{yy:02d}.05{rest}"


def channel_head(net, channel):
    _s, rh, _b = net.request(CHANNELS + channel, ok=(301, 302, 303, 307), redirect=False)
    loc = rh.get("Location") or ""
    release = loc.rstrip("/").rsplit("/", 1)[-1]
    if not release.startswith("nixos-"):
        raise CheckFailed(f"{CHANNELS}{channel} redirects to {loc!r}, not a release")
    return release


def list_releases(net, cpath, series):
    names, marker = [], ""
    while True:
        q = {"delimiter": "/", "prefix": f"{cpath}/nixos-{series}"}
        if marker:
            q["marker"] = marker
        body = net.get(S3_LIST + "?" + urllib.parse.urlencode(q)).decode()
        keys = re.findall(r"<(?:Key|Prefix)>([^<]+)</(?:Key|Prefix)>", body)
        names += [k.rstrip("/").rsplit("/", 1)[-1] for k in keys]
        if "<IsTruncated>true</IsTruncated>" not in body or not keys:
            return [n for n in names if n.startswith("nixos-")]
        marker = keys[-1]


def release_rev(net, cache, channel, release):
    """The full nixpkgs revision of a release (its git-revision file)."""
    rel = f"nixpkgs/{release}/git-revision"
    cached = cache.read(rel)
    if cached:
        return cached.decode().strip()
    rev = net.get(f"{RELEASES}{channel_path(channel)}/{release}/git-revision").decode().strip()
    if not re.fullmatch(r"[0-9a-f]{40}", rev) or not release.endswith("." + rev[:12]):
        raise CheckFailed(f"{release}: unexpected git-revision {rev[:60]!r}")
    cache.write(rel, rev.encode())
    return rev


def resolve_release(net, cache, spec, lock_path):
    """{spec, channel, release, rev, matchesLock[, note]}. `locked` is the
    flake.lock revision's release (found in the channel's release list);
    a channel name is that channel's current release."""
    if spec == "locked":
        rev, channel = read_lock(lock_path)
        out = {"spec": spec, "channel": channel, "rev": rev, "matchesLock": True}
        rel = f"nixpkgs/rev-{rev}"
        cached = cache.read(rel)
        if cached:
            return {**out, "release": cached.decode()}
        if net.offline:
            raise CheckFailed(f"no cached release for nixpkgs {rev[:12]}; run once online")
        cpath = channel_path(channel)
        head = channel_head(net, channel)
        found = head if head.endswith("." + rev[:12]) else None
        series = release_series(head)
        for _ in range(2):
            if found or not series:
                break
            for name in list_releases(net, cpath, series):
                if name.endswith("." + rev[:12]):
                    found = name
            series = previous_series(series)
        if found:
            cache.write(rel, found.encode())
            return {**out, "release": found}
        return {
            **out,
            "release": head,
            "rev": release_rev(net, cache, channel, head),
            "matchesLock": False,
            "note": f"nixpkgs {rev[:12]} is not a {channel} release; checked its head {head}",
        }
    channel = spec
    channel_path(channel)
    out = {"spec": spec, "channel": channel, "matchesLock": None}
    rel = f"nixpkgs/channel-{channel}"
    if net.offline:
        cached = cache.read(rel)
        if not cached:
            raise CheckFailed(f"no cached release for {channel}; run once online")
        head = cached.decode()
        out["note"] = f"offline: the last release seen of {channel}, {head}"
    else:
        head = channel_head(net, channel)
        cache.write(rel, head.encode())
    return {**out, "release": head, "rev": release_rev(net, cache, channel, head)}


# ---------------------------------------------------------------------------
# nixpkgs: packages.json, store-paths, aliases.nix


def drv_pname(name):
    """builtins.parseDrvName's name: up to the first '-' not followed by a letter."""
    m = re.match(r"^(.*?)-(?![A-Za-z])", name or "")
    return m.group(1) if m else (name or "")


def brotli_chunks(data, size=1 << 16):
    """Decompress a .br byte string in pieces (the module, else the CLI)."""
    try:
        import brotli
    except ImportError:
        brotli = None
    if brotli is not None:
        # JSON compresses well: 64 KiB in can be 16 MiB out, so the output is
        # capped where the module can (brotli >= 1.2), else the input is cut
        # smaller.
        d = brotli.Decompressor()
        if not hasattr(d, "can_accept_more_data"):
            for i in range(0, len(data), 4096):
                if out := d.process(data[i : i + 4096]):
                    yield out
            return
        i = 0
        while not d.is_finished():
            chunk = b""
            if d.can_accept_more_data() and i < len(data):
                chunk, i = data[i : i + size], i + size
            out = d.process(chunk, output_buffer_limit=1 << 20)
            if out:
                yield out
            elif not chunk and i >= len(data) and not d.is_finished():
                raise CheckFailed("packages.json.br is truncated")
        return
    exe = shutil.which("brotli")
    if not exe:
        raise CheckFailed("packages.json.br needs the brotli Python module or the brotli program")
    p = subprocess.Popen([exe, "-d", "-c"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    def feed():
        try:
            p.stdin.write(data)
        finally:
            p.stdin.close()

    t = threading.Thread(target=feed, daemon=True)
    t.start()
    while chunk := p.stdout.read(1 << 20):
        yield chunk
    t.join()
    if p.wait() != 0:
        raise CheckFailed("brotli -d failed on packages.json.br")


def parse_packages(chunks):
    """Stream packages.json (an iterator of byte chunks): yield
    (attr, pname, name, homepage, mainProgram, unfree). Only one package
    object is decoded at a time: the whole file is about 420 MB."""
    dec = json.JSONDecoder()
    utf8 = codecs.getincrementaldecoder("utf-8")()
    it = iter(chunks)
    buf, pos, eof = "", 0, False

    def more():
        nonlocal buf, pos, eof
        if eof:
            return False
        try:
            text = utf8.decode(next(it))
        except StopIteration:
            text, eof = utf8.decode(b"", final=True), True
        buf, pos = buf[pos:] + text, 0
        return True

    while True:
        m = re.search(r'"packages"\s*:\s*\{', buf)
        if m:
            pos = m.end()
            break
        if not more():
            raise CheckFailed("packages.json: no packages object")
    ws = re.compile(r"[\s,]*")
    while True:
        try:
            p = ws.match(buf, pos).end()
            if p >= len(buf):
                raise IndexError
            if buf[p] == "}":
                return
            key, p = dec.raw_decode(buf, p)
            p = ws.match(buf, p).end()
            if buf[p] != ":":
                raise CheckFailed(f"packages.json: expected ':' after {key!r}")
            val, p = dec.raw_decode(buf, ws.match(buf, p + 1).end())
        except (ValueError, IndexError) as e:
            if not more():
                raise CheckFailed(f"packages.json: truncated or invalid ({e})") from None
            continue
        pos = p
        if not isinstance(val, dict):
            continue
        meta = val.get("meta") or {}
        name = val.get("name") or ""
        yield (
            key,
            val.get("pname") or drv_pname(name),
            name,
            meta.get("homepage"),
            meta.get("mainProgram"),
            bool(meta.get("unfree")),
        )


def parse_store_paths(text):
    """store-paths text: yield (name, hash)."""
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("/nix/store/") and len(line) >= 45:
            yield line[44:], line[11:43]


def build_db(path, schema, insert, rows, index=""):
    """Write an SQLite index atomically (queried, never loaded whole)."""
    if path == ":memory:":
        con = sqlite3.connect(path)
        con.executescript(schema)
        con.executemany(insert, rows)
        con.executescript(index)
        con.commit()
        return con
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = f"{path}.tmp.{os.getpid()}.{threading.get_ident()}"
    if os.path.exists(tmp):
        os.unlink(tmp)
    try:
        con = sqlite3.connect(tmp)
        try:
            con.execute("PRAGMA journal_mode = OFF")
            con.execute("PRAGMA synchronous = OFF")
            con.executescript(schema)
            con.executemany(insert, rows)
            con.executescript(index)
            con.commit()
        finally:
            con.close()
        os.replace(tmp, path)
    except BaseException:
        # `rows` streams a download: a failed parse leaves no partial file
        with contextlib.suppress(OSError):
            os.unlink(tmp)
        raise
    return None


PACKAGES_SCHEMA = """
CREATE TABLE pkgs (attr TEXT PRIMARY KEY, pname TEXT, name TEXT, homepage TEXT,
                   main TEXT, unfree INTEGER) WITHOUT ROWID;
"""
PACKAGES_INDEX = """
CREATE INDEX pkgs_pname ON pkgs (pname);
CREATE INDEX pkgs_main ON pkgs (main);
CREATE INDEX pkgs_name ON pkgs (name);
"""
PATHS_SCHEMA = "CREATE TABLE paths (name TEXT, hash TEXT, PRIMARY KEY (name, hash)) WITHOUT ROWID;"
PATHS_INDEX = ""


def package_rows(records):
    for attr, pname, name, homepage, main, unfree in records:
        yield attr, pname, name, json.dumps(homepage), main, int(unfree)


def at_least(rows, minimum, what):
    """Pass `rows` through; fail at the end if there were fewer than
    `minimum` (inside build_db, so no index is kept)."""
    n = 0
    for row in rows:
        n += 1
        yield row
    if n < minimum:
        raise CheckFailed(
            f"{what}: {n} entries (expected at least {minimum}): its format may have changed"
        )


_ALIAS_DEF = re.compile(r'^[ \t]*"?([A-Za-z0-9_+.\'-]+)"?[ \t]*=', re.M)


def alias_index(text):
    """{name: offset after its '='} of every definition in aliases.nix."""
    out = {}
    for m in _ALIAS_DEF.finditer(text or ""):
        out.setdefault(m.group(1), m.end())
    return out


def explain_alias(text, key, index=None):
    """aliases.nix's entry for `key`: ('removed', message), ('alias', attr)
    or None."""
    index = alias_index(text) if index is None else index
    if key not in index:
        return None
    # the statement: up to the first ';' outside a string
    rest = text[index[key] : index[key] + 2000]
    i, in_str, stmt = 0, False, []
    while i < len(rest):
        c = rest[i]
        if in_str:
            if c == "\\":
                stmt.append(rest[i : i + 2])
                i += 2
                continue
            if c == '"':
                in_str = False
        elif c == '"':
            in_str = True
        elif c == ";":
            break
        stmt.append(c)
        i += 1
    stmt = "".join(stmt).strip()
    strings = [s.replace('\\"', '"') for s in re.findall(r'"((?:[^"\\]|\\.)*)"', stmt)]
    bare = re.sub(r'"(?:[^"\\]|\\.)*"', " ", stmt)
    if re.search(r"\bthrow\b", bare):
        return ("removed", " ".join(strings) or "throw")
    words = re.findall(r"[A-Za-z_][A-Za-z0-9_'.-]*", bare)
    return ("alias", words[-1]) if words else None


class Nixpkgs:
    """One nixpkgs release: its package index and store paths (SQLite
    files, or connections), and aliases.nix."""

    def __init__(self, info, packages, paths, aliases_nix):
        self.info = info
        self.db = self._open(packages)
        self.paths = self._open(paths) if paths is not None else None
        self.aliases_nix = aliases_nix
        self._alias_index = None
        self._recs = {}

    def explain(self, key):
        if not self.aliases_nix:
            return None
        if self._alias_index is None:
            self._alias_index = alias_index(self.aliases_nix)
        return explain_alias(self.aliases_nix, key, self._alias_index)

    def close(self):
        for con in (self.db, self.paths):
            if con is not None:
                con.close()
        self.db = self.paths = None

    def __del__(self):
        if getattr(self, "db", None) is not None:
            self.close()

    @staticmethod
    def _open(db):
        if isinstance(db, sqlite3.Connection):
            return db
        return sqlite3.connect(f"file:{db}?mode=ro", uri=True)

    @classmethod
    def from_records(cls, info, records, store_paths, aliases_nix):
        """In memory, from parse_packages records and (name, hash) pairs."""
        pk = build_db(
            ":memory:", PACKAGES_SCHEMA, INSERT_PKG, package_rows(records), PACKAGES_INDEX
        )
        sp = None
        if store_paths is not None:
            sp = build_db(":memory:", PATHS_SCHEMA, INSERT_PATH, store_paths, PATHS_INDEX)
        return cls(info, pk, sp, aliases_nix)

    def rec(self, attr):
        """(pname, name, homepage, mainProgram, unfree) or None."""
        if attr not in self._recs:
            row = self.db.execute(
                "SELECT pname, name, homepage, main, unfree FROM pkgs WHERE attr = ?", (attr,)
            ).fetchone()
            if row:
                row = (row[0], row[1], json.loads(row[2]), row[3], bool(row[4]))
            self._recs[attr] = row
        return self._recs[attr]

    def with_pname(self, pname):
        q = "SELECT attr FROM pkgs WHERE pname = ? ORDER BY attr"
        return [r[0] for r in self.db.execute(q, (pname,))]

    def with_main(self, main):
        q = "SELECT attr FROM pkgs WHERE main = ? ORDER BY attr"
        return [r[0] for r in self.db.execute(q, (main,))]

    def same_name(self, attr):
        """The attributes whose derivation name is that of `attr` (the
        store paths are matched by name: these share them)."""
        q = "SELECT attr FROM pkgs WHERE name = ? ORDER BY attr"
        return [r[0] for r in self.db.execute(q, (self.rec(attr)[1],))]

    def hashes(self, attr):
        if self.paths is None:
            return []
        q = "SELECT hash FROM paths WHERE name = ? ORDER BY hash"
        return [r[0] for r in self.paths.execute(q, (self.rec(attr)[1],))]


INSERT_PKG = "INSERT OR REPLACE INTO pkgs VALUES (?, ?, ?, ?, ?, ?)"
INSERT_PATH = "INSERT OR IGNORE INTO paths VALUES (?, ?)"


def release_url(info, name):
    return f"{RELEASES}{channel_path(info['channel'])}/{info['release']}/{name}"


def load_packages(net, cache, info):
    path = cache.path(f"nixpkgs/{info['release']}/packages.v1.sqlite")
    if os.path.exists(path):
        return path
    if net.offline:
        raise CheckFailed(f"no cached packages for {info['release']}; run once online")
    br = net.get(release_url(info, "packages.json.br"))
    want = net.get(release_url(info, "packages.json.br.sha256")).decode().split()[0]
    got = hashlib.sha256(br).hexdigest()
    if got != want:
        raise CheckFailed(f"packages.json.br: sha256 {got}, expected {want}")
    rows = at_least(package_rows(parse_packages(brotli_chunks(br))), MIN_PACKAGES, "packages.json")
    build_db(path, PACKAGES_SCHEMA, INSERT_PKG, rows, PACKAGES_INDEX)
    return path


def load_store_paths(net, cache, info):
    path = cache.path(f"nixpkgs/{info['release']}/store-paths.v1.sqlite")
    if os.path.exists(path):
        return path
    if net.offline:
        return None
    xz = net.get(release_url(info, "store-paths.xz"))
    try:
        text = lzma.decompress(xz).decode()
    except (lzma.LZMAError, UnicodeDecodeError) as e:
        raise CheckFailed(f"store-paths.xz: {e}") from None
    rows = at_least(parse_store_paths(text), MIN_STORE_PATHS, "store-paths")
    build_db(path, PATHS_SCHEMA, INSERT_PATH, rows, PATHS_INDEX)
    return path


def load_aliases_nix(net, cache, info):
    rev = info["rev"]
    if not re.fullmatch(r"[0-9a-f]{40}", rev or ""):
        return None
    rel = f"nixpkgs/{info['release']}/aliases.nix"
    data = cache.read(rel)
    if data is not None:
        return data.decode()
    if net.offline:
        return None
    status, _h, body = net.request(f"{NIXPKGS_RAW}{rev}/pkgs/top-level/aliases.nix", ok=(200, 404))
    if status != 200:
        return None
    cache.write(rel, body)
    return body.decode()


def load_nixpkgs(net, cache, spec, lock_path, files, pool):
    info = resolve_release(net, cache, spec, lock_path)
    # store-paths and aliases.nix download while packages.json is parsed
    sp = pool.submit(load_store_paths, net, cache, info) if files else None
    an = pool.submit(load_aliases_nix, net, cache, info)
    packages = load_packages(net, cache, info)
    cache.touch(f"nixpkgs/{info['release']}")
    nd = Nixpkgs(info, packages, sp.result() if sp else None, an.result())
    cache.prune(
        "nixpkgs", KEEP_RELEASES, lambda n: os.path.isdir(os.path.join(cache.path("nixpkgs"), n))
    )
    return nd


# ---------------------------------------------------------------------------
# binary cache file listings


def _flatten(node, path, out):
    t = node.get("type")
    if t == "directory":
        out[path or "/"] = 1
        for name, child in (node.get("entries") or {}).items():
            _flatten(child, f"{path}/{name}", out)
    elif t == "symlink":
        out[path or "/"] = node.get("target") or ""
    else:
        out[path or "/"] = 0


def _store_target(target, at):
    """(hash, path inside it) a symlink at `at` points to, or (None, path)
    for a link inside the same store path."""
    if target.startswith("/nix/store/"):
        parts = target.split("/", 4)
        if len(parts) < 4 or len(parts[3]) < 33:
            return False, None
        return parts[3][:32], "/" + (parts[4] if len(parts) > 4 else "")
    if target.startswith("/"):
        return False, None  # outside the store
    return None, posixpath.normpath(posixpath.join(posixpath.dirname(at), target))


class Listings:
    """cache.nixos.org/<hash>.ls, flattened to {path: 0 file | 1 dir |
    'target' symlink}. A 404 (not built, unfree) is None."""

    def __init__(self, net, cache, jobs=8):
        self.net = net
        self.cache = cache
        self.jobs = jobs
        self.mem = {}
        self.unavailable = None
        try:
            from compression import zstd

            self._zstd = zstd
        except ImportError:
            self._zstd = None

    def _fetch(self, h):
        rel = f"nar/{h}.json"
        c = self.cache.read_json(rel)
        if isinstance(c, dict) and "missing" in c:
            if self.net.offline or time.time() - c["missing"] < MISSING_RETRY:
                return None
        elif c is not None:
            return c
        if self.net.offline:
            return None
        status, rh, body = self.net.request(f"{BINARY_CACHE}{h}.ls", ok=(200, 404))
        if status == 404:
            self.cache.write_json(rel, {"missing": int(time.time())})
            return None
        enc = (rh.get("Content-Encoding") or "").lower()
        try:
            if enc == "zstd" or body[:4] == b"\x28\xb5\x2f\xfd":
                if self._zstd is None:
                    raise CheckFailed("the .ls listings are zstd: this needs Python 3.14")
                body = self._zstd.decompress(body)
            elif enc in ("br", "brotli"):
                body = b"".join(brotli_chunks(body))
            elif enc == "gzip":
                body = gzip.decompress(body)
            root = json.loads(body).get("root")
        except CheckFailed:
            raise
        # zstd, gzip and JSON errors alike
        except Exception as e:
            raise CheckFailed(f"{BINARY_CACHE}{h}.ls: {type(e).__name__}: {e}") from None
        if not isinstance(root, dict) or root.get("type") not in (
            "directory",
            "regular",
            "symlink",
        ):
            # read as an empty store path, it would report every file missing
            raise CheckFailed(f"{BINARY_CACHE}{h}.ls: no listing in it (format change?)")
        flat = {}
        _flatten(root, "", flat)
        self.cache.write_json(rel, flat)
        return flat

    def prefetch(self, hashes):
        todo = sorted(set(hashes) - set(self.mem))
        with concurrent.futures.ThreadPoolExecutor(max(1, self.jobs)) as ex:
            for h, flat in zip(todo, ex.map(self._fetch, todo), strict=True):
                self.mem[h] = flat

    def get(self, h):
        if h not in self.mem:
            self.mem[h] = self._fetch(h)
        return self.mem[h]

    def locate(self, h, path, hops=0):
        """Follow symlinked ancestors of `path`: (listing, path in it), or
        (None, None) if a listing is unavailable or the hops run out."""
        fl = self.get(h)
        if fl is None:
            return None, None
        parts = path.strip("/").split("/")
        for i in range(1, len(parts)):
            anc = "/" + "/".join(parts[:i])
            t = fl.get(anc)
            if t is None:
                return fl, path
            if isinstance(t, str):
                if hops >= MAX_HOPS:
                    return None, None
                nh, npath = _store_target(t, anc)
                if nh is False:
                    return None, None
                rest = "/".join(parts[i:])
                return self.locate(nh or h, npath.rstrip("/") + "/" + rest, hops + 1)
        return fl, path

    def has(self, h, path):
        """True/False, None if not verifiable."""
        fl, p = self.locate(h, path)
        if fl is None:
            return None
        return p in fl

    def listdir(self, h, path):
        fl, p = self.locate(h, path.rstrip("/") + "/\0")
        if fl is None:
            return []
        pre = posixpath.dirname(p) + "/"
        return sorted(k[len(pre) :] for k in fl if k.startswith(pre) and "/" not in k[len(pre) :])


# ---------------------------------------------------------------------------
# identity evidence

FORGES = set(
    "github.com gitlab.com codeberg.org git.sr.ht sr.ht sourceforge.net bitbucket.org "
    "framagit.org invent.kde.org gitlab.gnome.org gitlab.freedesktop.org salsa.debian.org "
    "launchpad.net".split()
)
# labels that say nothing about which project a URL belongs to
STOP = set(
    "www com org net io co app apps desktop client docs doc wiki web site home homepage "
    "download downloads get projects project p invent gitlab github codeberg sourceforge "
    "pages en de the".split()
)
# umbrella organisations: two of their apps share these tokens, so they say
# nothing on their own (okular -> org.kde.dolphin); on their sites the first
# path component names the project (apps.kde.org/ark, mozilla.org/firefox)
UMBRELLA = {"kde", "gnome", "mozilla", "freedesktop"}


def norm(s):
    return re.sub(r"[^a-z0-9]", "", (s or "").lower())


def _urls(url):
    if isinstance(url, list):
        return [u for u in url if isinstance(u, str) and u.strip()]
    return [url] if isinstance(url, str) and url.strip() else []


def url_token_kinds(url):
    """{token: kind} of a homepage. Kinds: 'domain' (a domain label without
    the TLD and generic labels), 'owner' (a forge owner, <x>.github.io),
    'repo' (a forge repository: usually just the package's name again) and
    'path' (the project on an umbrella site)."""
    out = {}

    def add(tok, kind):
        t = norm(tok) if tok.lower() not in STOP else ""
        if t and (t not in out or out[t] == "repo"):
            out[t] = kind

    for u in _urls(url):
        s = urllib.parse.urlsplit(u.strip().lower())
        host = re.sub(r"^www\.", "", s.hostname or "")
        path = [p for p in s.path.split("/") if p]
        labels = host.split(".")
        if host.endswith(".github.io") or host.endswith(".gitlab.io"):
            add(labels[0], "owner")
            for p in path[:1]:
                add(p, "repo")
        elif host in FORGES:
            if path and path[0] in ("projects", "p", "~") and len(path) > 1:
                path = path[1:]
            for p, kind in zip(path[:2], ("owner", "repo"), strict=False):
                add(p, kind)
        else:
            for lab in labels[:-1]:
                add(lab, "domain")
            if any(norm(lab) in UMBRELLA for lab in labels):
                rest = [
                    p
                    for p in path
                    if p not in STOP and not re.fullmatch(r"[a-z]{2}(-[a-z]{2})?", p)
                ]
                for p in rest[:1]:
                    add(p, "path")
        if host == "kde.org" or host.endswith(".kde.org"):
            add("kde", "domain")
        if host == "gnome.org" or host.endswith(".gnome.org"):
            add("gnome", "domain")
    return out


def url_tokens(url):
    """The project tokens of a homepage (url_token_kinds)."""
    return set(url_token_kinds(url))


def project_key(url):
    """What tells two projects apart: a forge's host/owner/repo, else the
    host (None without a homepage)."""
    us = _urls(url)
    if not us:
        return None
    s = urllib.parse.urlsplit(us[0].strip().lower())
    host = re.sub(r"^www\.", "", s.hostname or "")
    path = [p for p in s.path.split("/") if p]
    if host in FORGES:
        return "/".join([host, *path[:2]])
    return host


def id_tokens(app_id):
    """io.github.Owner.App -> {owner}; org.kde.okular -> {kde, okular};
    me.proton.Mail -> {proton, mail, protonmail} (adjacent components
    joined, as in a forge owner such as github.com/ProtonMail);
    org.gnome.Rhythmbox3 -> also rhythmbox."""
    p = app_id.split(".")
    if len(p) > 2 and p[1].lower() in ("github", "gitlab", "codeberg", "sourceforge"):
        return {norm(p[2])} - {""}
    parts = [norm(x) for x in p[1:] if x.lower() not in STOP]
    joined = {a + b for a, b in zip(parts, parts[1:], strict=False)}
    bare = {x.rstrip("0123456789") for x in parts if len(x.rstrip("0123456789")) >= 3}
    return (set(parts) | joined | bare) - {""}


def top_level(attr):
    """A top-level attribute, not one in a package set (emacsPackages.x)."""
    return "." not in attr


class Identity:
    """Evidence that a nixpkgs package is a Flathub app. Only the homepage
    counts: program and package names are shared by unrelated projects
    (zoom, the Z-machine interpreter, and zoom-us both install bin/zoom).
    A homepage that agrees only in a forge repository's name is weaker: it
    is usually the package's name again (github.com/posit-dev/ark against
    org.kde.ark)."""

    def __init__(self, perms, index):
        self.perms = perms
        self.apps = index.get("apps") or {}
        self.homes = homepages(index)
        self.binaries = {}
        for b, apps in (index.get("byBinary") or {}).items():
            for a in apps if isinstance(apps, list) else [apps]:
                self.binaries.setdefault(a, set()).add(b)

    def strength(self, nd, attr, target):
        """(strength, detail): 'exact' (the same homepage), 'strong' (a
        domain, owner or umbrella-site project in common), 'name' (only a
        forge repository's name in common) or None."""
        app = self.apps.get(target) or {}
        homepage = nd.rec(attr)[2]
        app_home = norm_home(app.get("homepage"))
        if app_home and app_home in {norm_home(u) for u in _urls(homepage)}:
            return "exact", "homepage equal"
        mine = url_token_kinds(homepage)
        theirs = (url_tokens(app.get("homepage")) | id_tokens(target)) - UMBRELLA
        common = sorted(set(mine) & theirs)
        if not common:
            return None, None
        detail = f"homepage {', '.join(common)}"
        if any(mine[t] != "repo" for t in common):
            return "strong", detail
        return "name", detail

    def evidence(self, nd, attr, target):
        """Evidence that nixpkgs `attr` is Flathub `target` (a list)."""
        _s, detail = self.strength(nd, attr, target)
        return [detail] if detail else []

    def contrary(self, nd, attr, target):
        """The live Flathub apps other than `target` whose homepage is
        `attr`'s."""
        found = set()
        for u in _urls(nd.rec(attr)[2]):
            for a in self.homes.get(norm_home(u), []):
                if a != target and a in self.perms and not self.perms[a].get("eol"):
                    found.add(a)
        return sorted(found)

    def weak(self, nd, attrs, key, target):
        """Only a name agrees: the key or a mainProgram against the app's
        name, last ID component, command or binaries."""
        app = self.apps.get(target) or {}
        e = self.perms.get(target) or {}
        names = {norm(app.get("name")), norm(target.rsplit(".", 1)[-1])} - {""}
        k = norm(key)
        if k in names or any(len(n) >= 4 and (n in k or k in n) for n in names):
            return True
        progs = {e.get("command")} | self.binaries.get(target, set())
        return any(nd.rec(a)[3] in progs for a in attrs if nd.rec(a)[3])

    def describe(self, nd, attrs, target):
        app = self.apps.get(target) or {}
        homes = sorted({json.dumps(nd.rec(a)[2]) for a in attrs})[:3]
        return (
            f"{', '.join(attrs[:6])} (homepage {', '.join(homes)}) against {target} "
            f"(homepage {app.get('homepage')!r}, "
            f"command {(self.perms.get(target) or {}).get('command')!r})"
        )

    def check(self, nd, attrs, key, target):
        if target not in self.apps and target not in self.perms:
            return {"status": "skip", "detail": f"no data on {target} in the checked-in DB"}
        per = {a: self.strength(nd, a, target) for a in attrs}
        good = [a for a in attrs if per[a][0]]
        # Different projects with evidence: a top-level one that agrees only
        # in the repository name is a namesake (ark, posit-dev's Jupyter
        # kernel, next to kdePackages.ark)
        projects = {project_key(nd.rec(a)[2]) for a in good}
        if len(projects) > 1:
            good = [
                a
                for a in good
                if not (top_level(a) and per[a][0] == "name")
                or all(project_key(nd.rec(b)[2]) == project_key(nd.rec(a)[2]) for b in good)
            ]
        if good:
            res = {
                "status": "ok",
                "detail": "; ".join(f"{a}: {per[a][1]}" for a in good[:4]),
            }
            others = [a for a in attrs if a not in good]
            top = [a for a in others if top_level(a)]
            if top:
                res["status"] = "warn"
                res["detail"] = (
                    f"no evidence for {self.describe(nd, top, target)}: "
                    f"it has this pname too and would get {target}'s identity; " + res["detail"]
                )
            elif others:
                res["status"] = "info"
                res["detail"] += "; no evidence for " + ", ".join(others[:6])
            return res
        detail = self.describe(nd, attrs, target)
        other = sorted({o for a in attrs if top_level(a) for o in self.contrary(nd, a, target)})
        if other:
            return {
                "status": "error",
                "detail": f"wrong app: the homepage is that of {', '.join(other[:4])}: {detail}",
            }
        if self.weak(nd, attrs, key, target):
            return {"status": "warn", "detail": "only the name matches: " + detail}
        return {"status": "warn", "detail": "no evidence: " + detail}

    def collision(self, nd, key, target, pname_keys, listings=None):
        """byBinary: packages whose mainProgram is the key, with no evidence
        that they are the app. Wrapped, they would get its ID (unless their
        pname is a byPname key, which app ID resolution tries first, or
        their file list shows no bin/<key>: mainProgram can be stale)."""
        others = [a for a in nd.with_main(key) if nd.rec(a)[0] not in pname_keys]
        bad = [
            a
            for a in others
            if not self.evidence(nd, a, target)
            and ships(nd, listings, a, "/bin/" + key) is not False
        ]
        if not bad:
            return None
        top = [a for a in bad if top_level(a)]
        return {
            "status": "warn" if top else "info",
            "detail": f"also the mainProgram of {self.describe(nd, top or bad, target)}",
        }


# ---------------------------------------------------------------------------
# the checks


def worst(statuses):
    for s in STATUSES:
        if s in statuses:
            return s
    return "ok"


def homepages(index):
    """{normalized homepage: [appId]} of the desktop-id-index."""
    out = {}
    for a, info in (index.get("apps") or {}).items():
        h = norm_home(info.get("homepage"))
        if h:
            out.setdefault(h, []).append(a)
    return out


def check_flathub(target, fh, fh_kind, perms, index, homes=None):
    rec = fh.get(target)
    if rec is None:
        where = "the Flathub summary" if fh_kind == "summary" else "the checked-in DB"
        return {"status": "error", "detail": f"{target} is not in {where}"}
    if rec.get("eol"):
        new = rec.get("eolRebase")
        if not new:
            return {"status": "error", "detail": f"end of life: {rec['eol']}"}
        res = {"status": "error", "newId": new}
        nrec = fh.get(new)
        if nrec is None or nrec.get("eol"):
            state = "missing" if nrec is None else "also end of life"
            res["detail"] = f"renamed to {new}, which is {state}: {rec['eol']}"
            res["newIdLive"] = False
            return res
        res["newIdLive"] = True
        apps = index.get("apps") or {}
        homes = homepages(index) if homes is None else homes
        home = norm_home((apps.get(new) or {}).get("homepage"))
        same = sorted(
            a
            for a in (homes.get(home, []) if home else [])
            if a not in (new, target) and a in fh and not fh[a].get("eol")
        )
        if same:
            res["ambiguousWith"] = same
            res["detail"] = (
                f"renamed to {new} ({rec['eol']}), but {', '.join(same)} has the same "
                "homepage: pick the right one by hand"
            )
        else:
            res["detail"] = f"renamed to {new}: {rec['eol']}"
        return res
    if fh_kind == "summary" and target not in perms:
        return {
            "status": "warn",
            "detail": f"{target} is on Flathub but not in the checked-in DB yet: "
            "the build ignores the entry until the next DB update",
        }
    if set(rec.get("arches") or []) != set(ARCHES):
        return {"status": "info", "detail": f"only on {', '.join(rec.get('arches') or [])}"}
    return {"status": "ok"}


def norm_home(url):
    if isinstance(url, list):
        url = url[0] if url else None
    if not isinstance(url, str):
        return None
    u = re.sub(r"^[a-z]+://", "", url.strip().lower())
    return re.sub(r"^www\.", "", u).rstrip("/") or None


def check_consistency(table, key, target, perms, index):
    if table != "byDesktopId":
        return None
    stem = key[:-8] if key.endswith(".desktop") else key
    by_d = index.get("byDesktopId") or {}
    by_mi = index.get("byMetainfoId") or {}
    found = None
    if by_d.get(key) in perms:
        found = by_d[key]
    elif stem in perms:
        found = stem
    elif by_mi.get(stem) in perms:
        found = by_mi[stem]
    if found is None:
        return None
    if found == target:
        return {"status": "info", "detail": "redundant: the desktop-id-index maps it too"}
    return {
        "status": "warn",
        "detail": f"the desktop-id-index maps it to {found}: app ID resolution "
        "steps 2-3 may pick that before the alias",
    }


def suggest_for_name(new, target, aliases, shared=()):
    """`shared`: other top-level attributes with pname `new`, which a key
    `new` would give the same app ID (transmission_4-gtk's pname is also
    the daemon's)."""
    other = aliases["byPname"].get(new)
    if other == target:
        return f"remove: {new} is already a key with the same target"
    if other:
        return f"{new} is already a key, for {other}: check which is right"
    if shared:
        names = ", ".join(shared[:4]) + (", ..." if len(shared) > 4 else "")
        verb = "has" if len(shared) == 1 else "have"
        return (
            f"check before renaming the key to {new}: {names} also {verb} that "
            "pname and would get this app ID too"
        )
    return f"rename the key to {new}"


def _shared(nd, pname, attr):
    return [a for a in nd.with_pname(pname) if "." not in a and a != attr]


def check_pname(nd, key, target, aliases):
    attrs = sorted(nd.with_pname(key), key=lambda a: ("." in a, a))
    # a top-level attribute that aliases.nix removed or redirected, and
    # only a namesake in a package set left (haskellPackages.hexchat)
    expl = nd.explain(key) if all("." in a for a in attrs) else None
    if attrs and not expl:
        return {"status": "ok", "packages": attrs[:MAX_CANDIDATES]}, attrs
    res = {"status": "error", "packages": attrs[:MAX_CANDIDATES], "missing": True}
    if nd.rec(key):
        p = nd.rec(key)[0]
        res["detail"] = f"no package has pname {key}; attribute {key} has pname {p}"
        res["suggestion"] = suggest_for_name(p, target, aliases, _shared(nd, p, key))
    elif expl and expl[0] == "alias" and nd.rec(expl[1]):
        p = nd.rec(expl[1])[0]
        res["detail"] = f"no package has pname {key}; aliases.nix: alias of {expl[1]} (pname {p})"
        res["suggestion"] = suggest_for_name(p, target, aliases, _shared(nd, p, expl[1]))
    elif expl and expl[0] == "removed":
        msg = expl[1] if len(expl[1]) <= 200 else expl[1][:197] + "..."
        res["detail"] = f"removed from nixpkgs (aliases.nix: {msg})"
        if attrs:
            res["detail"] += f"; only {', '.join(attrs[:4])} still have this pname"
        res["suggestion"] = "remove"
    elif expl:
        res["detail"] = f"no package has pname {key}; aliases.nix: alias of {expl[1]}"
        res["suggestion"] = "remove, or use the new name"
    else:
        res["detail"] = f"no package has pname {key} and aliases.nix does not name it"
        res["suggestion"] = "remove, or use the new name"
    return res, attrs


# lib/mkprofile/flatnix_mkprofile/appid.py release_line
_RELEASE_LINE = re.compile(r"[0-9](?:[0-9A-Za-z.+~_-]*[0-9])?[-_.+~]?([A-Za-z]+)")


def release_line(version):
    m = _RELEASE_LINE.fullmatch(version or "")
    return m.group(1).lower() if m else None


def check_release_line(nd, key, target, aliases):
    """byPname `<pname>@<line>`: the packages with that pname whose version
    ends with the release line (thunderbird@esr: thunderbird-esr, pname
    thunderbird, version 153.9.0esr)."""
    pname, _, line = key.partition("@")
    res, attrs = check_pname(nd, pname, target, aliases)
    if res["status"] != "ok":
        return res, attrs
    name = nd.rec(attrs[0])[1] if attrs else ""
    attrs = [
        a for a in attrs if release_line(nd.rec(a)[1][len(drv_pname(nd.rec(a)[1])) + 1 :]) == line
    ]
    if attrs:
        return {"status": "ok", "packages": attrs[:MAX_CANDIDATES]}, attrs
    return {
        "status": "error",
        "packages": [],
        "missing": True,
        "detail": f"no package with pname {pname} has a version of release line {line}"
        + (f" ({name})" if name else ""),
        "suggestion": "remove",
    }, []


def file_candidates(nd, _table, key, target, aliases):
    pkeys = [k for k, t in aliases["byPname"].items() if t == target]
    attrs = {a for k in pkeys for a in nd.with_pname(k)}
    source = "packages of the same target"
    if not attrs:
        stem = key[:-8] if key.endswith(".desktop") else key
        for s in {stem, stem.lower()}:
            attrs.update(nd.with_pname(s))
            attrs.update(nd.with_main(s))
        source = f"packages named {stem}"
    top = sorted(a for a in attrs if "." not in a)
    return (top or sorted(attrs))[:MAX_CANDIDATES], source


def check_file(nd, listings, table, key, target, aliases, files):
    attrs, source = file_candidates(nd, table, key, target, aliases)
    if not attrs:
        return {
            "status": "warn",
            "detail": f"no candidate package: no byPname key for {target} matches a package, "
            "and no package has this name or mainProgram",
        }
    if table == "byBinary":
        mains = [a for a in attrs if nd.rec(a)[3] == key]
        if mains:
            return {"status": "ok", "packages": attrs, "detail": f"mainProgram of {mains[0]}"}
    if not files or listings is None or nd.paths is None:
        return {"status": "skip", "packages": attrs, "detail": "file lists not checked"}
    rel = ("/share/applications/" if table == "byDesktopId" else "/bin/") + key
    found, seen, instead, shared = [], [], set(), set()
    for a in attrs:
        # a store path name shared with another package (transmission_4,
        # -gtk and -qt are all transmission-4.1.5) may be that one's
        others = set(nd.same_name(a)) - set(attrs)
        if others:
            shared.update(others)
            continue
        for h in nd.hashes(a):
            r = listings.has(h, rel)
            if r is None:
                continue
            seen.append(a)
            if r:
                found.append(a)
            else:
                names = listings.listdir(h, posixpath.dirname(rel))
                if table == "byDesktopId":
                    names = [n for n in names if n.endswith(".desktop")]
                instead.update(names)
            break
    if found:
        return {"status": "ok", "packages": attrs, "detail": f"shipped by {', '.join(found[:4])}"}
    if not seen:
        unfree = [a for a in attrs if nd.rec(a)[4]]
        why = "unfree" if unfree else "not in the binary cache"
        if shared and not unfree:
            why = f"store path name shared with {', '.join(sorted(shared)[:4])}"
        return {
            "status": "skip",
            "packages": attrs,
            "detail": f"{', '.join(attrs[:4])}: {why}, file list not verifiable",
        }
    what = "desktop file" if table == "byDesktopId" else "program"
    inst = sorted(instead)
    if len(inst) > 12:
        inst = inst[:12] + ["..."]
    return {
        "status": "error",
        "missing": True,
        "packages": attrs,
        "detail": f"{', '.join(seen[:4])} ({source}) no longer ship this {what}; "
        f"they ship {', '.join(inst) or 'none'}",
    }


def ships(nd, listings, attr, rel):
    """Whether `attr`'s store path has `rel`; None if not verifiable."""
    if listings is None or nd.same_name(attr) != [attr]:
        return None
    for h in nd.hashes(attr):
        r = listings.has(h, rel)
        if r is not None:
            return r
    return None


def file_hashes(nd, aliases):
    """Every store path a file check may list (prefetched in parallel)."""
    hs = []
    for table in ("byDesktopId", "byBinary"):
        for k, t in (aliases.get(table) or {}).items():
            attrs, _src = file_candidates(nd, table, k, t, aliases)
            if table == "byBinary":
                # collision candidates (Identity.collision)
                hs.extend(h for a in nd.with_main(k) for h in nd.hashes(a)[:1])
                if any(nd.rec(a)[3] == k for a in attrs):
                    continue
            for a in attrs:
                hs.extend(nd.hashes(a)[:1])
    return hs


def added_later(detail, names):
    """The detail of a key that only the newer releases `names` have: their
    packages do not ship the file yet, rather than "no longer"."""
    return detail.replace(" no longer ship ", " do not ship ", 1) + f" (only in the newer {names})"


def run_checks(aliases, fh, fh_kind, perms, index, specs, listings, files, ident):
    entries = []
    homes = homepages(index)
    for table in ("byPname", "byDesktopId", "byBinary"):
        for key, target in (aliases.get(table) or {}).items():
            checks = {"flathub": check_flathub(target, fh, fh_kind, perms, index, homes)}
            ident_attrs = None
            collisions = []
            for nd in specs:
                name = f"nixpkgs:{nd.info['spec']}"
                if table == "byPname":
                    check = check_release_line if "@" in key else check_pname
                    res, attrs = check(nd, key, target, aliases)
                    if ident_attrs is None and attrs:
                        ident_attrs = (nd, attrs)
                else:
                    res = check_file(nd, listings, table, key, target, aliases, files)
                    if table == "byBinary":
                        col = ident.collision(nd, key, target, aliases["byPname"], listings)
                        if col:
                            collisions.append((nd.info["spec"], col))
                checks[name] = res
            if collisions:
                # every release's, at the worst status of any of them
                checks["collision"] = {
                    "status": worst({c["status"] for _s, c in collisions}),
                    "detail": "; ".join(f"{s}: {c['detail']}" for s, c in collisions),
                }
            # A key missing from one release but present in another: a
            # warning when an older release has it (it was removed or
            # renamed), info when only newer ones do (it was added after
            # that release and matches nothing there)
            nk = [k for k in checks if k.startswith("nixpkgs:")]
            present = [k for k in nk if checks[k]["status"] in ("ok", "info")]
            order = {
                f"nixpkgs:{nd.info['spec']}": release_order(nd.info.get("release")) for nd in specs
            }
            for k in nk:
                if not (checks[k].get("missing") and present):
                    continue
                names = ", ".join(p[8:] for p in present)
                if order[k] and all(order[p] and order[p] > order[k] for p in present):
                    checks[k]["status"] = "info"
                    checks[k]["detail"] = added_later(checks[k]["detail"], names)
                    checks[k].pop("suggestion", None)
                else:
                    checks[k]["status"] = "warn"
                    checks[k]["detail"] += f" (still in {names})"
                    if checks[k].get("suggestion", "").startswith("remove"):
                        checks[k]["suggestion"] = f"keep it for {names}"
            if ident_attrs:
                checks["identity"] = ident.check(ident_attrs[0], ident_attrs[1], key, target)
            cons = check_consistency(table, key, target, perms, index)
            if cons:
                checks["consistency"] = cons
            for c in checks.values():
                c.pop("missing", None)
            entries.append(
                {
                    "table": table,
                    "key": key,
                    "target": target,
                    "status": worst({c["status"] for c in checks.values()}),
                    "checks": checks,
                }
            )
    return entries


# ---------------------------------------------------------------------------
# --fix-renames


def fix_renames(path, entries):
    """Rewrite targets whose rename is unambiguous. Returns the changes."""
    sys.path.insert(0, os.path.join(os.path.dirname(HERE), "lib", "mkprofile"))
    from flatnix_mkprofile.appid import reserved_namespace
    from flatnix_mkprofile.context import is_valid_app_id

    with open(path, encoding="utf-8") as f:
        raw = f.read()
    data = json.loads(raw)
    if json.dumps(data, indent=2) + "\n" != raw:
        raise CheckFailed(f"{path} is not in json.dumps(indent=2) form: not rewriting it")
    changes = []
    for e in entries:
        fc = e["checks"]["flathub"]
        new = fc.get("newId")
        if not new or not fc.get("newIdLive") or fc.get("ambiguousWith"):
            continue
        if not is_valid_app_id(new) or reserved_namespace(new):
            continue
        if data[e["table"]].get(e["key"]) != e["target"]:
            continue
        data[e["table"]][e["key"]] = new
        fc["fixed"] = True
        changes.append(f"{e['table']} {e['key']}: {e['target']} -> {new}")
    if changes:
        tmp = path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            f.write(json.dumps(data, indent=2) + "\n")
        os.replace(tmp, path)
    return changes


# ---------------------------------------------------------------------------
# output


def counts(entries):
    c = {s: 0 for s in STATUSES}
    for e in entries:
        c[e["status"]] += 1
    return c


def summary_line(entries, sources):
    c = counts(entries)
    parts = [f"{c[s]} {s}" for s in ("ok", "error", "warn", "skip", "info") if c[s]]
    fh = sources["flathub"]
    if fh["kind"] == "summary":
        fhs = "flathub summary " + " ".join(f"{a} {d[:12]}" for a, d in fh["digests"].items())
    else:
        fhs = f"flathub db {fh.get('generated', '?')}"
    nps = "; ".join(
        f"nixpkgs {n['spec']} = {n['release']}" + ("" if n.get("matchesLock") is not False else "!")
        for n in sources["nixpkgs"]
    )
    return "; ".join(x for x in (f"{len(entries)} entries: {', '.join(parts)}", fhs, nps) if x)


def report_rows(entries, verbose):
    order = {s: i for i, s in enumerate(STATUSES)}
    rows = []
    for e in sorted(entries, key=lambda e: (order[e["status"]], e["table"], e["key"])):
        for name, c in e["checks"].items():
            if c["status"] == "ok" and not verbose:
                continue
            if c["status"] == "info" and not verbose:
                continue
            pk = c.get("packages")
            detail = c.get("detail") or (f"packages {', '.join(pk)}" if pk else "")
            if c.get("suggestion"):
                detail += f" -> {c['suggestion']}"
            if c.get("fixed"):
                detail += " (fixed by --fix-renames)"
            rows.append((c["status"], e["table"], e["key"], e["target"], name, detail))
    return rows


def format_table(entries, sources, verbose):
    out = []
    for st, table, key, target, check, detail in report_rows(entries, verbose):
        out.append(f"{st.upper():5} {table:11} {key} -> {target}  [{check}] {detail}")
    for n in sources["nixpkgs"]:
        if n.get("note"):
            out.append(f"NOTE  {n['note']}")
    out.append(summary_line(entries, sources))
    return "\n".join(out) + "\n"


def md_escape(s):
    return s.replace("|", "\\|").replace("\n", " ")


def md_code(s):
    """A code span: details quote Flathub, nixpkgs and aliases.nix text,
    which must not mention anyone, load images or render HTML in the
    database update's pull request."""
    if not s:
        return ""
    return "`" + md_escape(s.replace("`", "'")) + "`"


def format_markdown(entries, sources, verbose, limit=MARKDOWN_LIMIT):
    head = [
        "### Alias check",
        "",
        "`lib/data/aliases.json` against Flathub and nixpkgs (`db/check_aliases.py`):",
        summary_line(entries, sources) + ".",
        "",
    ]
    for n in sources["nixpkgs"]:
        if n.get("note"):
            head += [f"Note: {n['note']}.", ""]
    rows = report_rows(entries, verbose)
    if not rows:
        return "\n".join(head + ["Nothing to report.", ""])
    lines = ["| status | table | key | target | check | detail |", "|---|---|---|---|---|---|"]
    for st, table, key, target, check, detail in rows:
        lines.append(
            f"| {st} | {table} | `{md_escape(key)}` | `{target}` | {check} | {md_code(detail)} |"
        )
    text = "\n".join(head)
    shown = 0
    for line in lines:
        if len(text) + len(line) + 200 > limit:
            break
        text += "\n" + line
        shown += 1
    hidden = len(lines) - shown
    if hidden:
        text += f"\n\n... and {hidden} more rows: run `just check-aliases` for all of them."
    return text + "\n"


def format_json(entries, sources):
    return (
        json.dumps(
            {
                "schemaVersion": SCHEMA_VERSION,
                "sources": sources,
                "counts": counts(entries),
                "entries": entries,
            },
            indent=2,
            sort_keys=True,
        )
        + "\n"
    )


def exit_code(entries):
    c = counts(entries)
    if c["error"]:
        return EXIT_ERROR
    if c["warn"]:
        return EXIT_WARN
    return EXIT_OK


# ---------------------------------------------------------------------------
# main


class _Parser(argparse.ArgumentParser):
    def error(self, message):  # argparse exits 2, which here means "warnings"
        self.print_usage(sys.stderr)
        print(f"{self.prog}: error: {message}", file=sys.stderr)
        sys.exit(EXIT_FAILED)


def parse_args(argv):
    ap = _Parser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--repo", default=".", help="flatnix checkout (default: .)")
    ap.add_argument("--aliases", help="default: REPO/lib/data/aliases.json")
    ap.add_argument("--db-dir", help="default: REPO/db")
    ap.add_argument("--flake-lock", help="default: REPO/flake.lock")
    ap.add_argument("--flathub", choices=("summary", "db"), default="summary")
    ap.add_argument(
        "--nixpkgs",
        action="append",
        metavar="SPEC",
        help="locked (default) or a channel such as nixos-26.11; repeatable",
    )
    ap.add_argument("--offline", action="store_true", help="no network; implies --flathub db")
    ap.add_argument("--no-files", action="store_true", help="skip the binary cache file lists")
    ap.add_argument("--jobs", type=int, default=8)
    ap.add_argument("--cache-dir", default=None)
    ap.add_argument("--format", choices=("table", "json", "markdown"), default="table")
    ap.add_argument("--verbose", "-v", action="store_true", help="also list ok and info")
    ap.add_argument(
        "--fix-renames", action="store_true", help="rewrite unambiguous renames in place"
    )
    args = ap.parse_args(argv)
    args.aliases = args.aliases or os.path.join(args.repo, "lib", "data", "aliases.json")
    args.db_dir = args.db_dir or os.path.join(args.repo, "db")
    args.flake_lock = args.flake_lock or os.path.join(args.repo, "flake.lock")
    args.nixpkgs = args.nixpkgs or ["locked"]
    args.cache_dir = args.cache_dir or default_cache_dir()
    if args.offline:
        args.flathub = "db"
    return args


def load_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def run(args, net=None, log=None):
    """Returns (entries, sources, fixes)."""
    log = log or (lambda m: print(m, file=sys.stderr))
    net = net or Net(offline=args.offline)
    cache = Cache(args.cache_dir)
    aliases = load_json(args.aliases)
    perms = load_json(os.path.join(args.db_dir, "flathub-permissions.json"))
    index = load_json(os.path.join(args.db_dir, "desktop-id-index.json"))
    try:
        meta = load_json(os.path.join(args.db_dir, "flathub-permissions.meta.json"))
    except OSError:
        meta = {}
    sources = {"flathub": None, "nixpkgs": []}
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        if args.flathub == "summary":
            fh_future = pool.submit(flathub_from_summary, net, cache)
        specs = []
        for spec in args.nixpkgs:
            try:
                specs.append(
                    load_nixpkgs(net, cache, spec, args.flake_lock, not args.no_files, pool)
                )
            except CheckFailed as e:
                if not args.offline:
                    raise
                log(f"check-aliases: nixpkgs {spec}: {e}")
        if args.flathub == "summary":
            fh, sources["flathub"] = fh_future.result()
        else:
            fh = flathub_from_db(perms)
            sources["flathub"] = {"kind": "db", "generated": meta.get("generated")}
    sources["nixpkgs"] = [nd.info for nd in specs]
    listings = None
    if not args.no_files and specs:
        listings = Listings(net, cache, args.jobs)
        if listings._zstd is None:
            log("check-aliases: no compression.zstd (Python < 3.14): file lists are skipped")
            listings = None
        else:
            listings.prefetch([h for nd in specs for h in file_hashes(nd, aliases)])
    entries = run_checks(
        aliases,
        fh,
        sources["flathub"]["kind"],
        perms,
        index,
        specs,
        listings,
        not args.no_files,
        Identity(perms, index),
    )
    if not specs:
        for e in entries:
            e["checks"]["nixpkgs"] = {
                "status": "skip",
                "detail": "no cached nixpkgs data; run once online",
            }
            e["status"] = worst({c["status"] for c in e["checks"].values()})
    fixes = fix_renames(args.aliases, entries) if args.fix_renames else []
    return entries, sources, fixes


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    t0 = time.monotonic()
    net = Net(offline=args.offline)
    try:
        entries, sources, fixes = run(args, net)
    # anything: an uncaught exception's exit status 1 would read as "errors found"
    except Exception as e:
        print(f"check-aliases: {type(e).__name__}: {e}", file=sys.stderr)
        return EXIT_FAILED
    for f in fixes:
        print(f"check-aliases: fixed {f}", file=sys.stderr)
    if args.format == "json":
        sys.stdout.write(format_json(entries, sources))
    elif args.format == "markdown":
        sys.stdout.write(format_markdown(entries, sources, args.verbose))
    else:
        sys.stdout.write(format_table(entries, sources, args.verbose))
    print(
        f"check-aliases: {net.requests} requests, {net.bytes / 1e6:.1f} MB, "
        f"{time.monotonic() - t0:.1f} s",
        file=sys.stderr,
    )
    return exit_code(entries)


if __name__ == "__main__":
    sys.exit(main())
