#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests for db/check_aliases.py, offline.

  python3 -I -B db/tests/test_check_aliases.py

The world is db/tests/fixtures/aliascheck.json. Every network access goes
through a fake; urllib itself is patched to fail, so a test that reaches the
network fails.
"""

import contextlib
import copy
import hashlib
import importlib.util
import io
import json
import lzma
import os
import sys
import tempfile
import time
import unittest
import urllib.request
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, ".."))
import check_aliases as ca  # noqa: E402

with open(os.path.join(HERE, "fixtures", "aliascheck.json"), encoding="utf-8") as _f:
    WORLD = json.load(_f)

REV = "c" * 40
RELEASE = "nixos-27.05pre100.cccccccccccc"
STABLE = "nixos-26.11.50.dddddddddddd"
INFO = {"spec": "locked", "channel": "nixos-unstable", "release": RELEASE, "rev": REV}


def no_network(*_args, **_kwargs):
    raise AssertionError("a test tried to use the network")


class FakeResponse:
    def __init__(self, headers):
        self.headers = headers

    def get(self, k, default=None):
        return self.headers.get(k, default)


class FakeNet(ca.Net):
    """Serves {url: (status, headers, body)} and records the URLs asked for."""

    def __init__(self, routes, offline=False):
        super().__init__(offline=offline)
        self.routes = routes
        self.asked = []

    def request(self, url, headers=None, ok=(200,), redirect=True):
        if self.offline:
            raise ca.CheckFailed(f"offline, but {url} is needed")
        self.asked.append((url, dict(headers or {})))
        route = self.routes.get(url)
        if callable(route):
            route = route(headers or {})
        if route is None:
            raise AssertionError(f"unexpected request {url}")
        status, hdrs, body = route
        if status not in ok:
            raise ca.CheckFailed(f"{url}: HTTP {status}")
        self.requests += 1
        return status, FakeResponse(hdrs), body


def package_records(packages=None):
    text = json.dumps({"version": 2, "packages": packages or WORLD["packages"]})
    return list(ca.parse_packages([text.encode()]))


def world_nixpkgs(aliases_nix=None, packages=None, store_paths=None):
    paths = store_paths if store_paths is not None else WORLD["storePaths"]
    return ca.Nixpkgs.from_records(
        dict(INFO),
        package_records(packages),
        list(ca.parse_store_paths("\n".join(paths))),
        WORLD["aliasesNix"] if aliases_nix is None else aliases_nix,
    )


class Tmp(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = self._tmp.name
        self.cache = ca.Cache(os.path.join(self.tmp, "cache"))
        # the fixtures are far smaller than the real data
        floors = mock.patch.multiple(ca, MIN_FLATHUB_APPS=1, MIN_PACKAGES=1, MIN_STORE_PATHS=1)
        floors.start()
        self.addCleanup(floors.stop)

    def tearDown(self):
        self._tmp.cleanup()

    def world_listings(self, net=None):
        for h, ls in WORLD["listings"].items():
            flat = {}
            ca._flatten(ls["root"], "", flat)
            self.cache.write_json(f"nar/{h}.json", flat)
        return ca.Listings(net or FakeNet({}, offline=True), self.cache, jobs=2)


# ---------------------------------------------------------------------------


WEEKLY = os.path.join(HERE, "..", "..", ".github", "workflows", "db-update.yml")


# The flake's db-units check builds from db/ alone; `just unit` and
# scripts/check-changed run this in the repository, where the workflow is.
@unittest.skipUnless(os.path.exists(WEEKLY), "not in a repository checkout")
class WeeklyWorkflowTest(unittest.TestCase):
    """The weekly database update checks the releases db/README names."""

    def test_checks_locked_stable_and_current_unstable(self):
        path = WEEKLY
        with open(path, encoding="utf-8") as f:
            text = f.read().replace("\\\n", " ")
        runs = [ln for ln in text.splitlines() if "check-aliases" in ln and "nix run" in ln]
        self.assertEqual(len(runs), 1, runs)
        args = runs[0].split()
        specs = [args[i + 1] for i, a in enumerate(args) if a == "--nixpkgs"]
        self.assertEqual(specs, ["locked", "nixos-26.11", "nixos-unstable"])


class ParseTest(unittest.TestCase):
    def test_drv_pname(self):
        self.assertEqual(ca.drv_pname("firefox-146.0"), "firefox")
        self.assertEqual(ca.drv_pname("wireshark-qt-4.6.10"), "wireshark-qt")
        self.assertEqual(ca.drv_pname("noversion-unstable-2024-01-01"), "noversion-unstable")
        self.assertEqual(ca.drv_pname("hello"), "hello")

    def test_streaming_parse_any_chunking(self):
        text = json.dumps(
            {
                "version": 2,
                "packages": {
                    "a": {"name": "a-1", "pname": "a", "meta": {"homepage": "https://ä.example"}},
                    "b.c": {"name": "b-2", "meta": {"homepage": ["x", "y"], "unfree": True}},
                },
            },
            ensure_ascii=False,
        ).encode()
        want = [
            ("a", "a", "a-1", "https://ä.example", None, False),
            ("b.c", "b", "b-2", ["x", "y"], None, True),
        ]
        for size in (1, 2, 3, 7, 64, len(text)):
            chunks = [text[i : i + size] for i in range(0, len(text), size)]
            self.assertEqual(list(ca.parse_packages(chunks)), want, size)

    @unittest.skipUnless(importlib.util.find_spec("brotli"), "needs the brotli module")
    def test_brotli_chunks(self):
        import brotli

        text = json.dumps({"packages": WORLD["packages"]}).encode() * 200
        packed = brotli.compress(text)
        self.assertEqual(b"".join(ca.brotli_chunks(packed, size=100)), text)
        with self.assertRaises(ca.CheckFailed):
            list(ca.brotli_chunks(packed[: len(packed) // 2], size=100))

    def test_truncated_packages_fail(self):
        with self.assertRaises(ca.CheckFailed):
            list(ca.parse_packages([b'{"packages":{"a":{"name":"a-1"']))
        with self.assertRaises(ca.CheckFailed):
            list(ca.parse_packages([b'{"version":2}']))

    def test_noversion_pname_fallback(self):
        recs = {r[0]: r for r in package_records()}
        self.assertEqual(recs["noversion"][1], "noversion-unstable")

    def test_store_paths(self):
        got = list(
            ca.parse_store_paths(
                "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-x-1\n\n"
                "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-x-1-man\n"
            )
        )
        self.assertEqual(
            got,
            [("x-1", "a" * 32), ("x-1-man", "b" * 32)],
        )

    def test_explain_alias(self):
        text = WORLD["aliasesNix"]
        self.assertEqual(ca.explain_alias(text, "editor-old"), ("alias", "editor"))
        self.assertEqual(ca.explain_alias(text, "renamedApp"), ("alias", "editor-renamed"))
        kind, msg = ca.explain_alias(text, "removed")
        self.assertEqual(kind, "removed")
        self.assertIn("relied on gtk2", msg)
        self.assertIsNone(ca.explain_alias(text, "editor"))
        self.assertIsNone(ca.explain_alias(text, "edit"))

    def test_release_series(self):
        self.assertEqual(ca.release_series("nixos-27.05pre1139489.a349d4b3ce42"), "27.05pre")
        self.assertEqual(ca.previous_series("27.05pre"), "26.11pre")
        self.assertEqual(ca.previous_series("26.11"), "26.05")
        self.assertEqual(ca.channel_path("nixos-26.11"), "nixos/26.11")
        ordered = [
            "nixos-26.05.900.aaaaaaaaaaaa",
            "nixos-26.11pre5.aaaaaaaaaaaa",
            "nixos-26.11beta1.aaaaaaaaaaaa",
            "nixos-26.11.3.aaaaaaaaaaaa",
            "nixos-26.11.3221.1fbe61b5b277",
            "nixos-27.05pre1139489.a349d4b3ce42",
            "nixos-27.05pre1143916.23bf3288d87f",
        ]
        keys = [ca.release_order(r) for r in ordered]
        self.assertEqual(keys, sorted(keys))
        self.assertEqual(len(set(keys)), len(keys))
        for bad in (None, "", "nixos-26.11", "nixpkgs-26.11.3.aaaaaaaaaaaa"):
            self.assertIsNone(ca.release_order(bad), bad)
        self.assertEqual(ca.channel_path("nixos-unstable"), "nixos/unstable")
        with self.assertRaises(ca.CheckFailed):
            ca.channel_path("nixpkgs-unstable; rm")


class IdentityTest(unittest.TestCase):
    def test_url_tokens(self):
        self.assertEqual(
            ca.url_tokens("https://invent.kde.org/utilities/kate"), {"utilities", "kate", "kde"}
        )
        self.assertEqual(
            ca.url_tokens("https://github.com/Nheko-Reborn/nheko"), {"nhekoreborn", "nheko"}
        )
        self.assertEqual(ca.url_tokens("https://celluloid-player.github.io/"), {"celluloidplayer"})
        self.assertEqual(ca.url_tokens("https://www.app.desktop.example.org/"), {"example"})
        self.assertEqual(ca.url_tokens(["https://a.org", "https://b.net/x"]), {"a", "b"})
        self.assertEqual(ca.url_tokens(None), set())

    def test_url_token_kinds(self):
        self.assertEqual(
            ca.url_token_kinds("https://github.com/posit-dev/ark"),
            {"positdev": "owner", "ark": "repo"},
        )
        # an umbrella site's project is the first path component (not a locale)
        self.assertEqual(
            ca.url_token_kinds("http://www.mozilla.com/en-US/firefox/"),
            {"mozilla": "domain", "firefox": "path"},
        )
        self.assertEqual(ca.url_tokens("https://apps.kde.org/ark"), {"kde", "ark"})
        self.assertEqual(
            ca.project_key("https://github.com/Posit-dev/ark/x"), "github.com/posit-dev/ark"
        )
        self.assertEqual(ca.project_key(["https://www.gimp.org/"]), "gimp.org")
        self.assertIsNone(ca.project_key(None))

    def test_id_tokens(self):
        self.assertEqual(ca.id_tokens("io.github.celluloid_player.Celluloid"), {"celluloidplayer"})
        self.assertEqual(ca.id_tokens("org.kde.okular"), {"kde", "okular", "kdeokular"})
        self.assertIn("rhythmbox", ca.id_tokens("org.gnome.Rhythmbox3"))
        self.assertIn("protonmail", ca.id_tokens("me.proton.Mail"))
        self.assertNotIn("desktop", ca.id_tokens("com.example.desktop"))

    def test_byname_evidence(self):
        nd = world_nixpkgs()
        ident = ca.Identity(WORLD["permissions"], WORLD["index"])
        self.assertTrue(ident.evidence(nd, "kate", "org.kde.kate"))
        self.assertTrue(ident.evidence(nd, "editor", "org.example.Editor"))
        self.assertFalse(ident.evidence(nd, "emacsPackages.editor", "org.example.Editor"))
        res = ident.check(nd, ["editor", "emacsPackages.editor"], "editor", "org.example.Editor")
        self.assertEqual(res["status"], "info")
        res = ident.check(nd, ["haskellPackages.talk"], "talk", "org.example.Talk")
        self.assertEqual(res["status"], "warn")
        self.assertIn("only the name matches", res["detail"])

    def identity_world(self, packages, apps):
        pk = {
            a: {"name": f"{p}-1", "pname": p, "meta": {"homepage": h}}
            for a, (p, h) in packages.items()
        }
        nd = world_nixpkgs(packages=pk)
        index = {"apps": {a: {"homepage": h} for a, h in apps.items()}}
        return nd, ca.Identity({a: {} for a in apps}, index)

    def test_wrong_app_is_an_error(self):
        # the package's homepage is another live app's: a swapped entry
        nd, ident = self.identity_world(
            {
                "gimp": ("gimp", "https://www.gimp.org/"),
                "inkscape": ("inkscape", "https://inkscape.org"),
            },
            {
                "org.gimp.GIMP": "https://www.gimp.org/",
                "org.inkscape.Inkscape": "https://inkscape.org/",
            },
        )
        res = ident.check(nd, ["gimp"], "gimp", "org.inkscape.Inkscape")
        self.assertEqual(res["status"], "error")
        self.assertIn("org.gimp.GIMP", res["detail"])
        self.assertEqual(ident.check(nd, ["gimp"], "gimp", "org.gimp.GIMP")["status"], "ok")

    def test_umbrella_token_is_no_evidence(self):
        # org.kde.okular and org.kde.dolphin share only "kde"
        nd, ident = self.identity_world(
            {"okular": ("okular", "https://invent.kde.org/graphics/okular")},
            {
                "org.kde.dolphin": "https://apps.kde.org/dolphin",
                "org.kde.okular": "https://okular.kde.org/",
            },
        )
        self.assertEqual(ident.check(nd, ["okular"], "okular", "org.kde.dolphin")["status"], "warn")
        self.assertEqual(ident.check(nd, ["okular"], "okular", "org.kde.okular")["status"], "ok")

    def test_namesake_project_with_only_the_repo_name(self):
        # two projects with pname ark: posit-dev's kernel (top level) matches
        # org.kde.ark only in its repository's name
        nd, ident = self.identity_world(
            {
                "ark": ("ark", "https://github.com/posit-dev/ark"),
                "kdePackages.ark": ("ark", "https://invent.kde.org/utilities/ark"),
            },
            {"org.kde.ark": "https://apps.kde.org/ark"},
        )
        res = ident.check(nd, ["ark", "kdePackages.ark"], "ark", "org.kde.ark")
        self.assertEqual(res["status"], "warn")
        self.assertIn("no evidence for ark (homepage", res["detail"])
        # one project only: the repository's name is enough
        res = ident.check(nd, ["kdePackages.ark"], "ark", "org.kde.ark")
        self.assertEqual(res["status"], "ok")

    def test_collision(self):
        nd = world_nixpkgs()
        ident = ca.Identity(WORLD["permissions"], WORLD["index"])
        col = ident.collision(nd, "talk", "org.example.Talk", {})
        self.assertEqual(col["status"], "warn")
        self.assertIn("talk-cli", col["detail"])
        # a package whose own pname is a key resolves by that key first
        self.assertIsNone(
            ident.collision(nd, "talk", "org.example.Talk", {"talk-cli": 1, "talk-free": 1})
        )


class FlathubTest(unittest.TestCase):
    def setUp(self):
        self.fh = ca.flathub_from_db(WORLD["permissions"])
        self.perms, self.index = WORLD["permissions"], WORLD["index"]

    def check(self, target, kind="db", fh=None):
        return ca.check_flathub(target, fh or self.fh, kind, self.perms, self.index)

    def test_states(self):
        self.assertEqual(self.check("org.example.Editor")["status"], "ok")
        self.assertEqual(self.check("org.example.Beta")["status"], "info")
        self.assertEqual(self.check("org.example.Missing")["status"], "error")
        gone = self.check("org.example.Gone")
        self.assertEqual(gone["status"], "error")
        self.assertIn("end of life", gone["detail"])
        self.assertNotIn("newId", gone)

    def test_renames(self):
        old = self.check("org.example.Old")
        self.assertEqual((old["status"], old["newId"]), ("error", "org.example.New"))
        self.assertNotIn("ambiguousWith", old)
        mailer = self.check("org.example.Mailer")
        self.assertEqual(mailer["newId"], "org.example.mailer_esr")
        self.assertEqual(mailer["ambiguousWith"], ["org.example.mailer"])
        fh = copy.deepcopy(self.fh)
        fh["org.example.New"]["eol"] = "gone too"
        dead = self.check("org.example.Old", fh=fh)
        self.assertFalse(dead["newIdLive"])

    def test_summary_newer_than_db(self):
        fh = copy.deepcopy(self.fh)
        fh["org.example.Fresh"] = {"arches": list(ca.ARCHES)}
        self.assertEqual(self.check("org.example.Fresh", "summary", fh)["status"], "warn")
        self.assertEqual(self.check("org.example.Fresh", "db", fh)["status"], "ok")


class SummaryCacheTest(Tmp):
    """The derived Flathub table is cached under the subsummary digests and
    summary.idx is fetched conditionally (scrape's GVariant decoding is
    covered by test_units.py; here it is stubbed)."""

    def run_summary(self, digests, idx_status):
        calls = {"sub": 0}
        url = ca.FLATHUB + "summary.idx"

        def idx(headers):
            if idx_status == 304 and headers.get("If-None-Match") == '"e1"':
                return 304, {}, b""
            return 200, {"ETag": '"e1"'}, b"IDX" + "".join(digests).encode()

        def load_index(f):
            raw = f.get("summary.idx", cacheable=False)
            self.assertTrue(raw.startswith(b"IDX"))
            return dict(zip(ca.ARCHES, digests, strict=True)), {}

        def load_sub(_f, digest):
            calls["sub"] += 1
            return [digest], {}

        def iter_refs(refs, _meta):
            arch = "x86_64" if refs[0] == digests[0] else "aarch64"
            yield f"app/org.example.Editor/{arch}/stable", "00", {}, None
            yield (
                f"app/org.example.Old/{arch}/stable",
                "00",
                {
                    "eol": ("s", "Switched IDs."),
                    "eolr": ("s", f"app/org.example.New/{arch}/stable"),
                },
                None,
            )
            yield f"runtime/org.example.Platform/{arch}/1", "00", {}, None

        net = FakeNet({url: idx})
        with (
            mock.patch.object(ca.scrape, "load_summary_index", load_index),
            mock.patch.object(ca.scrape, "load_subsummary", load_sub),
            mock.patch.object(ca.scrape, "iter_ref_metadata", iter_refs),
        ):
            table, source = ca.flathub_from_summary(net, self.cache)
        return table, source, calls["sub"], net

    def test_conditional_and_cached(self):
        d1 = ["1" * 64, "2" * 64]
        table, source, subs, _ = self.run_summary(d1, 200)
        self.assertEqual(subs, 2)
        self.assertEqual(source["summaryIdx"], "downloaded")
        self.assertEqual(table["org.example.Old"]["eolRebase"], "org.example.New")
        self.assertEqual(sorted(table["org.example.Editor"]["arches"]), sorted(ca.ARCHES))
        self.assertNotIn("org.example.Platform", table)
        table2, source, subs, net = self.run_summary(d1, 304)
        self.assertEqual((subs, source["summaryIdx"]), (0, "not modified"))
        self.assertEqual(net.asked[0][1].get("If-None-Match"), '"e1"')
        self.assertEqual(table2, table)
        # a new digest pair: rebuilt; only the newest two tables are kept
        for n in (3, 5, 7):
            time.sleep(0.01)
            _t, _s, subs, _ = self.run_summary([str(n) * 64, str(n + 1) * 64], 200)
            self.assertEqual(subs, 2)
        kept = [f for f in os.listdir(self.cache.path("flathub")) if f.startswith("apps-")]
        self.assertEqual(len(kept), ca.KEEP_FLATHUB)

    def test_unparsed_summary_not_cached(self):
        # cached with its ETag, a bad copy would come back as 304 next time
        net = FakeNet({ca.FLATHUB + "summary.idx": (200, {"ETag": '"e9"'}, b"garbage")})

        def load_index(f):
            f.get("summary.idx", cacheable=False)
            raise ValueError("not a GVariant")

        with mock.patch.object(ca.scrape, "load_summary_index", load_index):
            with self.assertRaises(ValueError):
                ca.flathub_from_summary(net, self.cache)
        self.assertIsNone(self.cache.read("flathub/summary.idx"))
        self.assertIsNone(self.cache.read("flathub/summary.idx.etag"))

    def test_no_eol_app_fails(self):
        # renamed metadata keys: every EOL app would look live
        net = FakeNet({ca.FLATHUB + "summary.idx": (200, {}, b"IDX")})

        def iter_refs(refs, _meta):
            yield "app/org.example.Old/x86_64/stable", "00", {"end-of-life": ("s", "x")}, None

        with (
            mock.patch.object(
                ca.scrape, "load_summary_index", lambda f: ({a: a * 32 for a in ca.ARCHES}, {})
            ),
            mock.patch.object(ca.scrape, "load_subsummary", lambda f, d: ([d], {})),
            mock.patch.object(ca.scrape, "iter_ref_metadata", iter_refs),
            self.assertRaisesRegex(ca.CheckFailed, "end of life"),
        ):
            ca.flathub_from_summary(net, self.cache)

    def test_too_few_apps_fails(self):
        with mock.patch.object(ca, "MIN_FLATHUB_APPS", 10):
            with self.assertRaisesRegex(ca.CheckFailed, "2 apps"):
                self.run_summary(["8" * 64, "9" * 64], 200)
        self.assertIsNone(self.cache.read("flathub/summary.idx"))


class RobustnessTest(Tmp):
    def test_floors(self):
        with mock.patch.object(ca, "MIN_PACKAGES", 100):
            path = self.cache.path("nixpkgs/r/packages.v1.sqlite")
            rows = ca.at_least(ca.package_rows(package_records()), ca.MIN_PACKAGES, "packages.json")
            with self.assertRaisesRegex(ca.CheckFailed, "format may have changed"):
                ca.build_db(path, ca.PACKAGES_SCHEMA, ca.INSERT_PKG, rows, ca.PACKAGES_INDEX)
            self.assertEqual(os.listdir(os.path.dirname(path)), [])

    def test_bad_listing_fails(self):
        h = "k" * 32
        url = f"{ca.BINARY_CACHE}{h}.ls"
        for body in (b"{not json", b'{"version": 2}', b"\x1f\x8b\x08\x00garbage"):
            enc = "gzip" if body.startswith(b"\x1f") else ""
            net = FakeNet({url: (200, {"Content-Encoding": enc}, body)})
            with self.assertRaises(ca.CheckFailed):
                ca.Listings(net, self.cache).get(h)
            self.assertIsNone(self.cache.read(f"nar/{h}.json"))

    def test_bad_store_paths(self):
        base = f"{ca.RELEASES}nixos/unstable/{RELEASE}/"
        net = FakeNet({base + "store-paths.xz": (200, {}, lzma.compress(b"x" * 100)[:-10])})
        with self.assertRaisesRegex(ca.CheckFailed, "store-paths.xz"):
            ca.load_store_paths(net, self.cache, dict(INFO))

    def test_incomplete_read_is_retried(self):
        import http.client

        calls = []

        class Opener:
            def open(self, req, timeout):
                calls.append(req.full_url)
                raise http.client.IncompleteRead(b"partial", 10)

        net = ca.Net(retries=2)
        net._plain = Opener()
        with mock.patch.object(ca.time, "sleep"), self.assertRaises(ca.CheckFailed):
            net.get("https://example.invalid/x")
        self.assertEqual(len(calls), 2)

    def test_unexpected_exception_exits_3(self):
        with (
            mock.patch.object(ca, "run", side_effect=RuntimeError("checksum mismatch")),
            contextlib.redirect_stderr(io.StringIO()) as err,
        ):
            rc = ca.main(["--offline", "--cache-dir", self.tmp])
        self.assertEqual(rc, ca.EXIT_FAILED)
        self.assertIn("checksum mismatch", err.getvalue())


class NixpkgsTest(Tmp):
    def test_failed_build_leaves_nothing(self):
        # a truncated download fails mid-stream: no partial index, no temp file
        path = self.cache.path("nixpkgs/r/packages.v1.sqlite")
        rows = ca.package_rows(ca.parse_packages([b'{"packages":{"a":{"name":"a-1"']))
        with self.assertRaises(ca.CheckFailed):
            ca.build_db(path, ca.PACKAGES_SCHEMA, ca.INSERT_PKG, rows, ca.PACKAGES_INDEX)
        self.assertEqual(os.listdir(os.path.dirname(path)), [])

    def test_pname_checks(self):
        nd = world_nixpkgs()
        al = WORLD["aliases"]

        def check(key):
            return ca.check_pname(nd, key, al["byPname"][key], al)[0]

        self.assertEqual(check("editor")["status"], "ok")
        r = check("renamed")  # the attribute exists, but its pname is editor
        self.assertEqual(r["status"], "error")
        self.assertEqual(r["suggestion"], "remove: editor is already a key with the same target")
        r = check("viewer-qt")
        self.assertEqual(r["status"], "error")
        self.assertIn("has pname viewer", r["detail"])
        # viewer-gtk has that pname too: a viewer key would match it
        self.assertIn("check before renaming the key to viewer", r["suggestion"])
        self.assertIn("viewer-gtk", r["suggestion"])
        r = check("removed")
        self.assertEqual((r["status"], r["suggestion"]), ("error", "remove"))
        self.assertIn("relied on gtk2", r["detail"])
        r = check("talk")  # removed, only a Haskell namesake left
        self.assertEqual(r["status"], "error")
        self.assertIn("haskellPackages.talk", r["detail"])

    def test_release_line_keys(self):
        # byPname `<pname>@<line>`: a package with that pname and a version
        # of that release line (the builder's appid.alias_keys)
        home = {"homepage": "https://mail.example.org"}
        pkgs = {
            "mail": {"name": "mail-162.0", "pname": "mail", "meta": home},
            "mail-esr": {"name": "mail-153.9.0esr", "pname": "mail", "meta": home},
        }
        nd = world_nixpkgs(packages=pkgs)
        al = {"byPname": {"mail@esr": "org.x.MailEsr", "mail@beta": "org.x.MailBeta"}}
        r, attrs = ca.check_release_line(nd, "mail@esr", "org.x.MailEsr", al)
        self.assertEqual((r["status"], attrs), ("ok", ["mail-esr"]))
        r, attrs = ca.check_release_line(nd, "mail@beta", "org.x.MailBeta", al)
        self.assertEqual((r["status"], r["suggestion"], attrs), ("error", "remove", []))
        r, _ = ca.check_release_line(nd, "gone@esr", "org.x.MailEsr", al)
        self.assertEqual(r["status"], "error")
        self.assertEqual(
            [ca.release_line(v) for v in ("153.9.0esr", "1.0-beta", "2.16.0", "1.0rc1", None)],
            ["esr", "beta", None, None, None],
        )

    def test_suggest_existing_key(self):
        al = {"byPname": {"a": "org.x.A", "a-bin": "org.x.A", "b": "org.x.B"}}
        self.assertTrue(ca.suggest_for_name("a", "org.x.A", al).startswith("remove"))
        self.assertIn("org.x.B", ca.suggest_for_name("b", "org.x.A", al))
        self.assertEqual(ca.suggest_for_name("c", "org.x.A", al), "rename the key to c")
        shared = ca.suggest_for_name("c", "org.x.A", al, ["c-daemon"])
        self.assertTrue(shared.startswith("check before renaming"), shared)

    def test_candidates_prefer_same_target(self):
        nd = world_nixpkgs()
        al = WORLD["aliases"]
        attrs, src = ca.file_candidates(
            nd, "byDesktopId", "editor.desktop", "org.example.Editor", al
        )
        self.assertEqual(attrs, ["editor", "renamed"])  # top level only
        self.assertEqual(src, "packages of the same target")
        # no key of the target matches: the key's stem names the packages,
        # by pname or mainProgram, so slack-cli-like namesakes only enter then
        attrs, src = ca.file_candidates(nd, "byBinary", "viewer", "org.example.Viewer", al)
        self.assertEqual(attrs, ["viewer-gtk", "viewer-qt"])

    def test_file_checks(self):
        nd = world_nixpkgs()
        lst = self.world_listings()
        al = WORLD["aliases"]

        def check(table, key):
            return ca.check_file(nd, lst, table, key, al[table][key], al, True)

        r = check("byDesktopId", "editor.desktop")  # through a symlinked directory
        self.assertEqual(r["status"], "error")
        self.assertIn("org.example.Editor.desktop", r["detail"])
        self.assertIn("editor-print.desktop", r["detail"])
        self.assertEqual(check("byBinary", "editor")["status"], "ok")  # mainProgram
        r = check("byBinary", "viewer")
        self.assertEqual(r["status"], "error")
        self.assertIn("viewer-qt", r["detail"])
        r = check("byDesktopId", "talk.desktop")
        self.assertEqual(r["status"], "skip")
        self.assertEqual(lst.has("a" * 32, "/share/applications/org.example.Editor.desktop"), True)
        self.assertEqual(lst.has("b" * 32, "/share/applications/editor-print.desktop"), True)
        self.assertEqual(lst.has("e" * 32, "/bin/x"), None)

    def test_shared_store_name_not_trusted(self):
        pk = dict(WORLD["packages"])
        pk["editor-cli"] = {"name": "editor-2.0", "pname": "editor-cli", "meta": {}}
        nd = world_nixpkgs(packages=pk)
        lst = self.world_listings()
        al = WORLD["aliases"]
        r = ca.check_file(nd, lst, "byDesktopId", "editor.desktop", "org.example.Editor", al, True)
        self.assertEqual(r["status"], "skip")
        self.assertIn("shared with editor-cli", r["detail"])

    def test_symlink_hops_limit(self):
        lst = ca.Listings(FakeNet({}, offline=True), self.cache)
        hashes = [c * 32 for c in "pqrst"]
        for i, h in enumerate(hashes[:-1]):
            nxt = f"/nix/store/{hashes[i + 1]}-x/share"
            lst.mem[h] = {"/": 1, "/share": nxt}
        lst.mem[hashes[-1]] = {"/": 1, "/share": 1, "/share/f": 0}
        self.assertIsNone(lst.has(hashes[0], "/share/f"))  # 4 hops > MAX_HOPS
        self.assertTrue(lst.has(hashes[1], "/share/f"))  # 3 hops
        lst.mem["u" * 32] = {"/": 1, "/share": "/etc/share"}
        self.assertIsNone(lst.has("u" * 32, "/share/f"))  # outside the store

    def test_listing_404_marker_expires(self):
        h = "f" * 32
        calls = []

        def route(_headers):
            calls.append(1)
            return 404, {}, b""

        net = FakeNet({f"{ca.BINARY_CACHE}{h}.ls": route})
        self.assertIsNone(ca.Listings(net, self.cache).get(h))
        self.assertIsNone(ca.Listings(net, self.cache).get(h))
        self.assertEqual(len(calls), 1)  # the marker answers
        self.cache.write_json(f"nar/{h}.json", {"missing": int(time.time()) - ca.MISSING_RETRY - 1})
        ca.Listings(net, self.cache).get(h)
        self.assertEqual(len(calls), 2)

    @unittest.skipUnless(ca.Listings(None, ca.Cache("/nonexistent"))._zstd, "needs Python 3.14")
    def test_listing_zstd(self):
        h = "g" * 32
        body = ca.Listings(None, self.cache)._zstd.compress(
            json.dumps(WORLD["listings"]["a" * 32]).encode()
        )
        net = FakeNet({f"{ca.BINARY_CACHE}{h}.ls": (200, {"Content-Encoding": "zstd"}, body)})
        flat = ca.Listings(net, self.cache).get(h)
        self.assertEqual(flat["/bin/editor"], 0)
        self.assertTrue(flat["/share/applications"].startswith("/nix/store/"))

    def test_resolve_release(self):
        lock = os.path.join(self.tmp, "flake.lock")
        with open(lock, "w") as f:
            json.dump(
                {
                    "root": "root",
                    "nodes": {
                        "root": {"inputs": {"nixpkgs": "nixpkgs"}},
                        "nixpkgs": {"locked": {"rev": REV}, "original": {"ref": "nixos-unstable"}},
                    },
                },
                f,
            )
        head = "nixos-27.05pre200.ffffffffffff"
        older = "nixos-26.11pre90.aaaaaaaaaaaa"
        listing = (
            "<ListBucketResult><IsTruncated>false</IsTruncated>"
            f"<Contents><Key>nixos/unstable/{RELEASE}</Key></Contents>"
            f"<Contents><Key>nixos/unstable/{head}</Key></Contents></ListBucketResult>"
        )
        routes = {
            ca.CHANNELS + "nixos-unstable": (
                302,
                {"Location": f"{ca.RELEASES}nixos/unstable/{head}"},
                b"",
            ),
            ca.S3_LIST + "?delimiter=%2F&prefix=nixos%2Funstable%2Fnixos-27.05pre": (
                200,
                {},
                listing.encode(),
            ),
            ca.S3_LIST + "?delimiter=%2F&prefix=nixos%2Funstable%2Fnixos-26.11pre": (
                200,
                {},
                older.encode(),
            ),
            f"{ca.RELEASES}nixos/unstable/{head}/git-revision": (200, {}, b"f" * 40),
        }
        net = FakeNet(routes)
        info = ca.resolve_release(net, self.cache, "locked", lock)
        self.assertEqual((info["release"], info["matchesLock"]), (RELEASE, True))
        n = len(net.asked)
        ca.resolve_release(net, self.cache, "locked", lock)
        self.assertEqual(len(net.asked), n)  # cached for good
        # a revision that no release has: the channel head, with a note
        other = "9" * 40
        with open(lock, "w") as f:
            json.dump(
                {"nodes": {"root": {"inputs": {"nixpkgs": "n"}}, "n": {"locked": {"rev": other}}}},
                f,
            )
        info = ca.resolve_release(net, self.cache, "locked", lock)
        self.assertEqual((info["release"], info["matchesLock"]), (head, False))
        self.assertIn("not a nixos-unstable release", info["note"])
        info = ca.resolve_release(net, self.cache, "nixos-unstable", lock)
        self.assertEqual((info["release"], info["rev"]), (head, "f" * 40))
        off = ca.resolve_release(FakeNet({}, offline=True), self.cache, "nixos-unstable", lock)
        self.assertIn("offline", off["note"])

    def test_load_packages_verifies_sha256(self):
        text = json.dumps({"packages": WORLD["packages"]}).encode()
        base = f"{ca.RELEASES}nixos/unstable/{RELEASE}/"

        def fake_brotli(data, size=0):
            yield data

        good = (200, {}, text)
        routes = {
            base + "packages.json.br": good,
            base + "packages.json.br.sha256": (200, {}, b"0" * 64 + b"  packages.json.br\n"),
        }
        with mock.patch.object(ca, "brotli_chunks", fake_brotli):
            with self.assertRaises(ca.CheckFailed):
                ca.load_packages(FakeNet(routes), self.cache, dict(INFO))
            routes[base + "packages.json.br.sha256"] = (
                200,
                {},
                hashlib.sha256(text).hexdigest().encode(),
            )
            path = ca.load_packages(FakeNet(routes), self.cache, dict(INFO))
        nd = ca.Nixpkgs(dict(INFO), path, None, None)
        self.assertEqual(nd.with_pname("editor"), ["editor", "emacsPackages.editor", "renamed"])
        xz = lzma.compress("\n".join(WORLD["storePaths"]).encode())
        net = FakeNet({base + "store-paths.xz": (200, {}, xz)})
        sp = ca.load_store_paths(net, self.cache, dict(INFO))
        nd = ca.Nixpkgs(dict(INFO), path, sp, None)
        self.assertEqual(nd.hashes("editor"), ["a" * 32])


class RunTest(Tmp):
    """run() end to end, offline, from a cache that holds the world."""

    def setUp(self):
        super().setUp()
        repo = os.path.join(self.tmp, "repo")
        for d in ("db", "lib/data"):
            os.makedirs(os.path.join(repo, d))
        self.aliases = os.path.join(repo, "lib", "data", "aliases.json")
        with open(self.aliases, "w") as f:
            f.write(json.dumps(WORLD["aliases"], indent=2) + "\n")
        for name, key in (
            ("flathub-permissions.json", "permissions"),
            ("desktop-id-index.json", "index"),
        ):
            with open(os.path.join(repo, "db", name), "w") as f:
                json.dump(WORLD[key], f)
        with open(os.path.join(repo, "flake.lock"), "w") as f:
            json.dump(
                {
                    "nodes": {
                        "root": {"inputs": {"nixpkgs": "nixpkgs"}},
                        "nixpkgs": {"locked": {"rev": REV}, "original": {"ref": "nixos-unstable"}},
                    }
                },
                f,
            )
        self.repo = repo
        self.cache.write(f"nixpkgs/rev-{REV}", RELEASE.encode())
        ca.build_db(
            self.cache.path(f"nixpkgs/{RELEASE}/packages.v1.sqlite"),
            ca.PACKAGES_SCHEMA,
            ca.INSERT_PKG,
            ca.package_rows(package_records()),
            ca.PACKAGES_INDEX,
        )
        ca.build_db(
            self.cache.path(f"nixpkgs/{RELEASE}/store-paths.v1.sqlite"),
            ca.PATHS_SCHEMA,
            ca.INSERT_PATH,
            ca.parse_store_paths("\n".join(WORLD["storePaths"])),
            ca.PATHS_INDEX,
        )
        self.cache.write(f"nixpkgs/{RELEASE}/aliases.nix", WORLD["aliasesNix"].encode())
        self.world_listings()

    def args(self, *extra):
        return ca.parse_args(
            ["--repo", self.repo, "--cache-dir", self.cache.root, "--offline", *extra]
        )

    def entry(self, entries, table, key):
        return next(e for e in entries if e["table"] == table and e["key"] == key)

    def test_offline_run(self):
        entries, sources, fixes = ca.run(self.args(), log=lambda m: None)
        self.assertEqual(fixes, [])
        self.assertEqual(sources["flathub"]["kind"], "db")
        self.assertEqual(sources["nixpkgs"][0]["release"], RELEASE)
        status = {(e["table"], e["key"]): e["status"] for e in entries}
        self.assertEqual(status[("byPname", "editor")], "info")  # emacsPackages namesake
        self.assertEqual(status[("byPname", "kate")], "ok")
        self.assertEqual(status[("byPname", "beta")], "info")
        for key in ("gone", "mailer", "oldname", "removed", "talk", "viewer-qt"):
            self.assertEqual(status[("byPname", key)], "error", key)
        self.assertEqual(status[("byDesktopId", "editor.desktop")], "error")
        self.assertEqual(status[("byDesktopId", "talk.desktop")], "skip")
        self.assertEqual(status[("byBinary", "talk")], "warn")  # collision with talk-cli
        # the release that has the colliding package
        col = self.entry(entries, "byBinary", "talk")["checks"]["collision"]
        self.assertTrue(col["detail"].startswith("locked: also the mainProgram of talk-cli"), col)
        talk = self.entry(entries, "byDesktopId", "talk.desktop")
        self.assertEqual(talk["checks"]["consistency"]["status"], "info")
        self.assertEqual(ca.exit_code(entries), ca.EXIT_ERROR)

    def test_offline_without_cache(self):
        args = self.args()
        args.cache_dir = os.path.join(self.tmp, "empty")
        logs = []
        entries, sources, _ = ca.run(args, log=logs.append)
        self.assertEqual(sources["nixpkgs"], [])
        self.assertTrue(any("run once online" in m for m in logs))
        self.assertTrue(all(e["checks"]["nixpkgs"]["status"] == "skip" for e in entries))

    def two_releases(self, locked_release, stable_release, viewer_in="nixos-26.11"):
        """viewer-qt is a pname in one release only (the fixture's world
        has none): `viewer_in` names it."""
        pk = dict(WORLD["packages"])
        pk["viewer-qt"] = dict(pk["viewer-qt"], pname="viewer-qt")
        nd1 = world_nixpkgs(packages=pk if viewer_in == "locked" else None)
        nd1.info = dict(INFO, release=locked_release)
        nd2 = world_nixpkgs(packages=pk if viewer_in == "nixos-26.11" else None)
        nd2.info = dict(INFO, spec="nixos-26.11", channel="nixos-26.11", release=stable_release)
        entries = ca.run_checks(
            {"byPname": {"viewer-qt": WORLD["aliases"]["byPname"]["viewer-qt"]}},
            ca.flathub_from_db(WORLD["permissions"]),
            "db",
            WORLD["permissions"],
            WORLD["index"],
            [nd1, nd2],
            None,
            False,
            ca.Identity(WORLD["permissions"], WORLD["index"]),
        )
        return entries[0]

    def test_two_releases_downgrade_to_warn(self):
        # gone from the newer release (locked): removed or renamed
        checks = self.two_releases(RELEASE, STABLE)["checks"]
        self.assertEqual(checks["nixpkgs:locked"]["status"], "warn")
        self.assertIn("still in nixos-26.11", checks["nixpkgs:locked"]["detail"])
        self.assertIn("suggestion", checks["nixpkgs:locked"])
        self.assertEqual(checks["nixpkgs:nixos-26.11"]["status"], "ok")

    def test_added_after_the_older_release_is_info(self):
        # only in the newer release: added after nixos-26.11, where the key
        # matches nothing (bruno-bin)
        entry = self.two_releases(RELEASE, STABLE, viewer_in="locked")
        checks = entry["checks"]
        self.assertEqual(checks["nixpkgs:locked"]["status"], "ok")
        self.assertEqual(checks["nixpkgs:nixos-26.11"]["status"], "info")
        self.assertIn("only in the newer locked", checks["nixpkgs:nixos-26.11"]["detail"])
        self.assertNotIn("suggestion", checks["nixpkgs:nixos-26.11"])
        self.assertNotIn(entry["status"], ("warn", "error"))

    def test_release_order_unknown_stays_a_warning(self):
        # the same release twice, or a name without an order: no "newer"
        for locked, stable in ((RELEASE, RELEASE), (RELEASE, "nixos-26.11")):
            checks = self.two_releases(locked, stable, viewer_in="locked")["checks"]
            self.assertEqual(checks["nixpkgs:nixos-26.11"]["status"], "warn", stable)
            self.assertIn("still in locked", checks["nixpkgs:nixos-26.11"]["detail"])

    def releases(self, specs, viewer_in, aliases=None, packages=None):
        """run_checks over several releases: `specs` is [(spec, release)],
        `viewer_in` the specs whose package list has pname viewer-qt,
        `packages` optional per-spec package lists."""
        pk = dict(WORLD["packages"])
        pk["viewer-qt"] = dict(pk["viewer-qt"], pname="viewer-qt")
        nds = []
        for spec, release in specs:
            own = (packages or {}).get(spec)
            nd = world_nixpkgs(packages=own or (pk if spec in viewer_in else None))
            nd.info = dict(INFO, spec=spec, release=release)
            nds.append(nd)
        if aliases is None:
            aliases = {"byPname": {"viewer-qt": WORLD["aliases"]["byPname"]["viewer-qt"]}}
        return ca.run_checks(
            aliases,
            ca.flathub_from_db(WORLD["permissions"]),
            "db",
            WORLD["permissions"],
            WORLD["index"],
            nds,
            None,
            False,
            ca.Identity(WORLD["permissions"], WORLD["index"]),
        )

    THREE = [
        ("locked", RELEASE),
        ("nixos-26.11", STABLE),
        ("nixos-unstable", "nixos-27.05pre200.eeeeeeeeeeee"),
    ]

    def test_three_releases_added_in_unstable_is_info(self):
        # the weekly run's three releases: a pname that only current
        # unstable has (ppsspp after the merge of its variants) is info in
        # the locked and the stable release, not an error
        entry = self.releases(self.THREE, {"nixos-unstable"})[0]
        checks = entry["checks"]
        self.assertEqual(checks["nixpkgs:nixos-unstable"]["status"], "ok")
        for spec in ("locked", "nixos-26.11"):
            self.assertEqual(checks[f"nixpkgs:{spec}"]["status"], "info", spec)
            self.assertIn("only in the newer nixos-unstable", checks[f"nixpkgs:{spec}"]["detail"])
        self.assertEqual(entry["status"], "info")
        # and a pname that current unstable dropped warns there
        checks = self.releases(self.THREE, {"locked", "nixos-26.11"})[0]["checks"]
        self.assertEqual(checks["nixpkgs:nixos-unstable"]["status"], "warn")
        self.assertIn("still in locked, nixos-26.11", checks["nixpkgs:nixos-unstable"]["detail"])

    def test_a_name_that_an_older_release_has_is_kept(self):
        # current unstable merged viewer-qt into viewer, which is a key too.
        # The other two releases still need the old key
        both = {"byPname": dict.fromkeys(("viewer-qt", "viewer"), "org.example.Viewer")}
        old = {"locked", "nixos-26.11"}
        checks = self.releases(self.THREE, old, aliases=both)[0]["checks"]
        gone = checks["nixpkgs:nixos-unstable"]
        self.assertEqual(gone["status"], "warn")
        self.assertEqual(gone["suggestion"], "keep it for locked, nixos-26.11")
        # no checked release has it
        gone = self.releases(self.THREE, set(), aliases=both)[0]["checks"]["nixpkgs:locked"]
        self.assertTrue(gone["suggestion"].startswith("remove: viewer is already"), gone)

    def test_three_releases_missing_from_the_middle_one_warns(self):
        # in the oldest and the newest release, not in the one between:
        # not "added later" for the middle one, since an older release has it
        checks = self.releases(self.THREE, {"nixos-26.11", "nixos-unstable"})[0]["checks"]
        self.assertEqual(checks["nixpkgs:locked"]["status"], "warn")
        self.assertIn("still in nixos-26.11, nixos-unstable", checks["nixpkgs:locked"]["detail"])

    def test_a_present_release_of_unknown_order_keeps_the_warning(self):
        specs = [("locked", RELEASE), ("other", "custom"), ("nixos-unstable", self.THREE[2][1])]
        checks = self.releases(specs, {"other", "nixos-unstable"})[0]["checks"]
        self.assertEqual(checks["nixpkgs:locked"]["status"], "warn")

    def test_file_key_only_in_a_newer_release_does_not_read_as_removed(self):
        detail = "viewer-qt (pname) no longer ship this file; they ship none"
        self.assertEqual(
            ca.added_later(detail, "nixos-unstable"),
            "viewer-qt (pname) do not ship this file; they ship none"
            " (only in the newer nixos-unstable)",
        )

    def test_collision_keeps_the_worst_release(self):
        # locked: the colliding package is in a package set (info);
        # nixos-26.11: it is top level (warn). The warning must not be
        # hidden behind the first release's info.
        pk1 = {k: v for k, v in WORLD["packages"].items() if k not in ("talk-cli", "talk-free")}
        pk1["python3Packages.talk-cli"] = WORLD["packages"]["talk-cli"]
        entries = self.releases(
            [("locked", RELEASE), ("nixos-26.11", STABLE)],
            set(),
            aliases={"byPname": {}, "byBinary": {"talk": "org.example.Talk"}},
            packages={"locked": pk1},
        )
        col = entries[0]["checks"]["collision"]
        self.assertEqual(col["status"], "warn", col)
        self.assertIn("nixos-26.11: also the mainProgram of talk-cli", col["detail"])
        self.assertIn("locked: also the mainProgram of python3Packages.talk-cli", col["detail"])

    def test_gone_from_every_release_is_an_error(self):
        checks = self.two_releases(RELEASE, STABLE, viewer_in=None)["checks"]
        self.assertEqual(checks["nixpkgs:locked"]["status"], "error")
        self.assertEqual(checks["nixpkgs:nixos-26.11"]["status"], "error")

    def test_fix_renames(self):
        with open(self.aliases) as f:
            before = f.read()
        entries, _s, fixes = ca.run(self.args("--fix-renames"), log=lambda m: None)
        self.assertEqual(fixes, ["byPname oldname: org.example.Old -> org.example.New"])
        with open(self.aliases) as f:
            after = f.read()
        want = before.replace('"oldname": "org.example.Old"', '"oldname": "org.example.New"')
        self.assertEqual(after, want)
        self.assertTrue(self.entry(entries, "byPname", "oldname")["checks"]["flathub"]["fixed"])
        # the ambiguous one (mailer) stays; a second run changes nothing
        _e, _s, fixes = ca.run(self.args("--fix-renames"), log=lambda m: None)
        self.assertEqual(fixes, [])
        with open(self.aliases) as f:
            self.assertEqual(f.read(), after)

    def test_fix_renames_refuses_other_formatting(self):
        with open(self.aliases, "w") as f:
            json.dump(WORLD["aliases"], f)
        with self.assertRaises(ca.CheckFailed):
            ca.run(self.args("--fix-renames"), log=lambda m: None)

    def test_outputs(self):
        entries, sources, _ = ca.run(self.args(), log=lambda m: None)
        doc = json.loads(ca.format_json(entries, sources))
        self.assertEqual(set(doc), {"schemaVersion", "sources", "counts", "entries"})
        self.assertEqual(sum(doc["counts"].values()), len(entries))
        e = doc["entries"][0]
        self.assertEqual(set(e), {"table", "key", "target", "status", "checks"})
        table = ca.format_table(entries, sources, False)
        self.assertIn("ERROR byPname     gone -> org.example.Gone", table)
        self.assertNotIn("OK ", table)
        md = ca.format_markdown(entries, sources, False)
        self.assertTrue(md.startswith("### Alias check"))
        self.assertIn("| error | byPname | `gone` |", md)
        short = ca.format_markdown(entries * 50, sources, False, limit=3000)
        self.assertLessEqual(len(short), 3000)
        self.assertIn("more rows", short)

    def test_markdown_details_are_inert(self):
        # Details quote Flathub's EOL text, nixpkgs homepages and aliases.nix:
        # in the database update's pull request they must not mention
        # anyone, load images or render HTML.
        hostile = "see @someone ![x](https://e.invalid/p.png) <img src=x> `a` | b\nc"
        entries = [
            {
                "table": "byPname",
                "key": "k",
                "target": "org.example.App",
                "status": "error",
                "checks": {"flathub": {"status": "error", "detail": hostile}},
            }
        ]
        sources = {"flathub": {"kind": "db", "generated": "x"}, "nixpkgs": []}
        md = ca.format_markdown(entries, sources, False)
        row = [ln for ln in md.splitlines() if ln.startswith("| error |")][0]
        cell = row.split(" | flathub | ", 1)[1].rstrip(" |")
        self.assertTrue(cell.startswith("`") and cell.endswith("`"), cell)
        self.assertNotIn("`", cell[1:-1])
        self.assertNotIn("\n", cell)
        self.assertIn("\\|", cell)

    def test_main_exit_codes(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(io.StringIO()):
            rc = ca.main(["--repo", self.repo, "--cache-dir", self.cache.root, "--offline"])
        self.assertEqual(rc, ca.EXIT_ERROR)
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as cm:
            ca.main(["--format", "yaml"])
        self.assertEqual(cm.exception.code, ca.EXIT_FAILED)
        with contextlib.redirect_stderr(io.StringIO()):
            rc = ca.main(["--repo", os.path.join(self.tmp, "nowhere"), "--offline"])
        self.assertEqual(rc, ca.EXIT_FAILED)
        warn = [{"status": "warn"}, {"status": "skip"}, {"status": "ok"}]
        self.assertEqual(ca.exit_code(warn), ca.EXIT_WARN)
        self.assertEqual(ca.exit_code([{"status": "skip"}, {"status": "info"}]), ca.EXIT_OK)


if __name__ == "__main__":
    with (
        mock.patch.object(urllib.request.OpenerDirector, "open", no_network),
        mock.patch.object(urllib.request, "urlopen", no_network),
    ):
        unittest.main(verbosity=1)
