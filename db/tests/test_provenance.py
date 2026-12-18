#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Provenance of a database refresh, offline.

  python3 -I -B db/tests/test_provenance.py

Needs gpg and gpgv (GnuPG) on PATH. The keys are throwaway keys made in a
temporary GNUPGHOME; the scraper's pinned keyring and fingerprint
(scrape.FLATHUB_KEYRING, scrape.FLATHUB_KEY_FINGERPRINT) are pointed at them.
Every download goes through a fake fetcher that serves the fixtures in
fixtures/; urllib itself is patched to fail.

* scrape.py verifies summary.idx (or the legacy summary) against its
  OSTree signature file and Flathub's pinned key, and writes nothing unless
  a signature by that key matches, the summary is not older than the
  previous database's and every subsummary has the sha256 it lists;
* scrape.py --check-key-expiry fails before the pinned key expires;
* db/changes.py's change set (what the refresh pull request lists, and
  what update.sh --validate cross-checks with flatpak) holds every added
  app and every app with a changed field or commit;
* update.sh --validate runs tests/validate.py on that change set, per
  architecture and in batches, and refuses a change set above its cap;
* tests/validate.py adds Flathub with the pinned key and fails a run in
  which too many apps could not be compared (STALE).
"""

import contextlib
import datetime
import gzip
import hashlib
import io
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
import urllib.request
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
DB = os.path.join(HERE, "..")
FIXTURES = os.path.join(HERE, "fixtures")
sys.path.insert(0, DB)
sys.path.insert(0, HERE)
import gvariant  # noqa: E402
import scrape  # noqa: E402

SIG_T = "a{sv}"


def no_network(*_args, **_kwargs):
    raise AssertionError("a test tried to use the network")


def fixture(name):
    with open(os.path.join(FIXTURES, name), "rb") as f:
        return f.read()


# ---------------------------------------------------------------------------
# A small GVariant serializer (normal form), for the signature files the
# tests build. gvariant.decode reads back what it writes (checked below).


def _pad(buf, align):
    buf.extend(b"\0" * (-len(buf) % align))


def _framed(body, ends):
    """The body and its framing offsets, each as wide as the smallest size
    that can address the whole container (offsets included)."""
    if not ends:
        return bytes(body)
    for w in (1, 2, 4, 8):
        if len(body) + len(ends) * w < 1 << (8 * w):
            break
    return bytes(body) + b"".join(e.to_bytes(w, "little") for e in ends)


def _enc(t, v):
    if t.kind in gvariant._FIXED_BASIC:
        return struct.pack("<" + gvariant._FIXED_BASIC[t.kind][2], v)
    if t.kind == "s":
        return v.encode() + b"\0"
    if t.kind == "v":
        sig, inner = v
        return _enc(gvariant.parse_type(sig), inner) + b"\0" + sig.encode()
    if t.kind == "m":
        child = t.children[0]
        if v is None:
            return b""
        return _enc(child, v) + (b"" if child.fixed is not None else b"\0")
    if t.kind == "a":
        child = t.children[0]
        if child.kind == "y":
            return bytes(v)
        items = list(v.items()) if child.kind == "{" else list(v)
        if child.fixed is not None:
            return b"".join(_enc(child, x) for x in items)
        body, ends = bytearray(), []
        for x in items:
            _pad(body, child.align)
            body += _enc(child, x)
            ends.append(len(body))
        return _framed(body, ends)
    if t.kind in "({":
        body, ends = bytearray(), []
        last = len(t.children) - 1
        for i, (child, x) in enumerate(zip(t.children, v, strict=True)):
            _pad(body, child.align)
            body += _enc(child, x)
            if child.fixed is None and i < last:
                ends.append(len(body))
        if t.fixed is not None:
            if not t.children:
                return b"\0"
            _pad(body, t.align)
            return bytes(body)
        return _framed(body, ends[::-1])
    raise ValueError(f"cannot encode {t.sig}")


def gv_encode(sig, value):
    return _enc(gvariant.parse_type(sig), value)


def sig_file(*signatures):
    """An OSTree signature file: a{sv} with ostree.gpgsigs = <aay>."""
    return gv_encode(SIG_T, {"ostree.gpgsigs": ("aay", list(signatures))})


# ---------------------------------------------------------------------------
# Throwaway OpenPGP keys


class Keys:
    """Keys in their own GNUPGHOME, made with gpg --quick-gen-key."""

    def __init__(self, root):
        self.home = os.path.join(root, "gnupg")
        os.mkdir(self.home, 0o700)

    def gpg(self, *args, data=None):
        cmd = ["gpg", "--homedir", self.home, "--batch", "--no-tty", "--quiet"]
        cmd += ["--pinentry-mode", "loopback", "--passphrase", "", *args]
        return subprocess.run(cmd, input=data, capture_output=True, check=True).stdout

    def new(self, name, subkey=False, expire="never", at=None):
        """A primary key (ed25519, sign) and, with subkey, a signing subkey
        (Flathub signs with a subkey). `at` fakes the creation time."""
        fake = ["--faked-system-time", at] if at else []
        uid = f"{name} <{name}@example.invalid>"
        self.gpg(*fake, "--quick-gen-key", uid, "ed25519", "sign", expire)
        fpr = self.fingerprint(uid)
        if subkey:
            self.gpg(*fake, "--quick-add-key", fpr, "ed25519", "sign", expire)
        return fpr

    def fingerprint(self, uid):
        out = self.gpg("--with-colons", "--list-keys", uid).decode()
        lines = out.splitlines()
        for i, line in enumerate(lines):
            if line.startswith("pub:"):
                return lines[i + 1].split(":")[9]
        raise AssertionError(f"no key for {uid}")

    def export(self, path, *fprs):
        with open(path, "wb") as f:
            f.write(self.gpg("--export", *fprs))
        return path

    def sign(self, fpr, data, at=None):
        fake = ["--faked-system-time", at] if at else []
        return self.gpg(*fake, "--local-user", fpr, "--detach-sign", "--output", "-", data=data)

    def close(self):
        subprocess.run(
            ["gpgconf", "--homedir", self.home, "--kill", "all"], capture_output=True, check=False
        )


class FakeFetcher:
    """scrape.Fetcher over a dict {path: bytes}; a missing path fails as a
    download does (after its retries). A list of bytes is served in order,
    its last item from then on: a file the server changed between two
    downloads."""

    files = {}

    def __init__(self, base, cache_dir=None, retries=4):
        self.base = base
        self.bytes = 0
        self.requests = 0
        self.served = {}

    def get(self, path, cacheable=True):
        if path not in self.files:
            raise RuntimeError(f"failed to fetch {self.base}{path}: HTTP Error 404: Not Found")
        data = self.files[path]
        if isinstance(data, list):
            n = self.served.get(path, 0)
            self.served[path] = n + 1
            data = data[min(n, len(data) - 1)]
        self.requests += 1
        self.bytes += len(data)
        return data


IDX = fixture("summary.idx")
SUB = fixture("subsummary")
SUB_PATH = f"summaries/{hashlib.sha256(SUB).hexdigest()}.gz"


class KeyTest(unittest.TestCase):
    """Two throwaway keys per class: `pinned` (primary + signing subkey, as
    Flathub's) and `other`; keyring.gpg holds the pinned key only."""

    @classmethod
    def setUpClass(cls):
        cls._tmp = tempfile.TemporaryDirectory()
        cls.tmp = cls._tmp.name
        cls.keys = Keys(cls.tmp)
        cls.pinned = cls.keys.new("pinned", subkey=True)
        cls.other = cls.keys.new("other")
        cls.keyring = cls.keys.export(os.path.join(cls.tmp, "keyring.gpg"), cls.pinned)

    @classmethod
    def tearDownClass(cls):
        cls.keys.close()
        cls._tmp.cleanup()

    def verify(self, data, sig, keyring=None, fpr=None):
        return scrape.verify_signature(data, sig, keyring or self.keyring, fpr or self.pinned)


# ---------------------------------------------------------------------------


class EncoderTest(unittest.TestCase):
    def test_round_trip(self):
        cases = [
            (SIG_T, {"ostree.gpgsigs": ("aay", [b"\x01\x02", b"", bytes(300)])}),
            (SIG_T, {}),
            ("(a{s(ayaaya{sv})}a{sv})", gvariant.decode(scrape.SUMMARY_IDX_T, IDX)),
            ("(tts)", (1, 2, "x" * 70000)),
        ]
        for sig, value in cases:
            with self.subTest(sig=sig):
                self.assertEqual(gvariant.decode(sig, gv_encode(sig, value)), value)
        # byte for byte what GLib wrote (make_fixtures.py)
        self.assertEqual(
            gv_encode(scrape.SUMMARY_IDX_T, gvariant.decode(scrape.SUMMARY_IDX_T, IDX)), IDX
        )


class VerifySignatureTest(KeyTest):
    def test_valid_signature_passes(self):
        got = self.verify(IDX, sig_file(self.keys.sign(self.pinned, IDX)))
        self.assertEqual(got["primaryKey"], self.pinned)
        self.assertNotEqual(got["signingKey"], self.pinned)  # the subkey signed
        signed = datetime.datetime.strptime(got["signed"], "%Y-%m-%dT%H:%M:%SZ")
        self.assertLess(
            abs(signed.replace(tzinfo=datetime.UTC) - datetime.datetime.now(datetime.UTC)),
            datetime.timedelta(hours=1),
        )

    def test_byte_appended_is_badsig(self):
        sig = sig_file(self.keys.sign(self.pinned, IDX))
        with self.assertRaisesRegex(scrape.SignatureError, "BADSIG"):
            self.verify(IDX + b"\0", sig)

    def test_missing_signature(self):
        for sig in (gv_encode(SIG_T, {}), sig_file(), b""):
            with self.subTest(sig=sig), self.assertRaises(scrape.SignatureError):
                self.verify(IDX, sig)

    def test_not_a_signature_file(self):
        good = self.keys.sign(self.pinned, IDX)
        for sig in (
            good,  # a bare OpenPGP signature, not the a{sv} around it
            gv_encode(SIG_T, {"ostree.gpgsigs": ("ay", good)}),
            gv_encode(SIG_T, {"ostree.gpgsigs": ("aay", [b"not a signature"])}),
        ):
            with self.subTest(sig=sig[:16]), self.assertRaises(scrape.SignatureError):
                self.verify(IDX, sig)

    def test_other_key_aborts(self):
        sig = sig_file(self.keys.sign(self.other, IDX))
        with self.assertRaisesRegex(scrape.SignatureError, "NO_PUBKEY|ERRSIG"):
            self.verify(IDX, sig)

    def test_valid_by_a_key_that_is_not_the_pinned_one(self):
        # The keyring holds both keys; only the pinned fingerprint counts.
        both = self.keys.export(os.path.join(self.tmp, "both.gpg"), self.pinned, self.other)
        sig = sig_file(self.keys.sign(self.other, IDX))
        with self.assertRaisesRegex(scrape.SignatureError, "not the pinned key"):
            self.verify(IDX, sig, keyring=both)
        # and the other way round: the pinned key signed, another one is pinned
        sig = sig_file(self.keys.sign(self.pinned, IDX))
        with self.assertRaisesRegex(scrape.SignatureError, "not the pinned key"):
            self.verify(IDX, sig, keyring=both, fpr=self.other)

    def test_one_good_signature_among_several(self):
        good = self.keys.sign(self.pinned, IDX)
        unknown = self.keys.sign(self.other, IDX)
        self.verify(IDX, sig_file(unknown, good))
        # a signature that does not match the data is never ignored
        bad = self.keys.sign(self.pinned, IDX + b"x")
        with self.assertRaisesRegex(scrape.SignatureError, "BADSIG"):
            self.verify(IDX, sig_file(good, bad))

    def test_expired_key(self):
        keys = Keys(tempfile.mkdtemp(dir=self.tmp))
        self.addCleanup(keys.close)
        fpr = keys.new("expired", expire="2d", at="20200101T000000")
        ring = keys.export(os.path.join(self.tmp, "expired.gpg"), fpr)
        sig = sig_file(keys.sign(fpr, IDX, at="20200102T000000"))
        with self.assertRaisesRegex(scrape.SignatureError, "EXPKEYSIG"):
            scrape.verify_signature(IDX, sig, ring, fpr)

    def test_gpg_timestamps(self):
        """gpgv prints a time as seconds since the epoch or in ISO 8601
        (with a "T"); both are read."""
        self.assertEqual(scrape.gpg_time("1797000000"), 1797000000)
        self.assertEqual(scrape.gpg_time("20261218T150327"), 1797606207)
        with self.assertRaises(ValueError):
            scrape.gpg_time("yesterday")

    def test_missing_keyring(self):
        sig = sig_file(self.keys.sign(self.pinned, IDX))
        with self.assertRaisesRegex(scrape.SignatureError, "keyring"):
            self.verify(IDX, sig, keyring=os.path.join(self.tmp, "nowhere.gpg"))


class PinnedKeyTest(unittest.TestCase):
    def test_pinned_keyring_is_the_pinned_fingerprint(self):
        """db/flathub.gpg holds one primary key, the one scrape.py pins."""
        with tempfile.TemporaryDirectory() as home, open(scrape.FLATHUB_KEYRING, "rb") as key:
            out = subprocess.run(
                ["gpg", "--homedir", home, "--batch", "--with-colons", "--show-keys"],
                stdin=key,
                capture_output=True,
                check=True,
            ).stdout.decode()
            subprocess.run(["gpgconf", "--homedir", home, "--kill", "all"], check=False)
        lines = out.splitlines()
        primaries = [
            lines[i + 1].split(":")[9] for i, x in enumerate(lines) if x.startswith("pub:")
        ]
        self.assertEqual(primaries, [scrape.FLATHUB_KEY_FINGERPRINT])

    def test_key_expiry(self):
        """scrape.py --check-key-expiry DAYS (the weekly workflow) fails
        when a key of the keyring expires within DAYS days, so the pin is
        updated before the refresh starts failing."""
        with tempfile.TemporaryDirectory() as tmp:
            keys = Keys(tmp)
            self.addCleanup(keys.close)
            soon = keys.export(
                os.path.join(tmp, "soon.gpg"), keys.new("soon", subkey=True, expire="30d")
            )
            never = keys.export(os.path.join(tmp, "never.gpg"), keys.new("never", subkey=True))
            for ring, days, rc in ((soon, 60, 1), (soon, 10, 0), (never, 60, 0)):
                with self.subTest(ring=os.path.basename(ring), days=days):
                    err = io.StringIO()
                    argv = ["scrape.py", "--keyring", ring, "--check-key-expiry", str(days)]
                    with mock.patch.object(sys, "argv", argv), contextlib.redirect_stderr(err):
                        self.assertEqual(scrape.main(), rc, err.getvalue())
                    if rc:
                        self.assertIn("expires", err.getvalue())
            expires = scrape.key_expiry(scrape.FLATHUB_KEYRING)
            self.assertIsInstance(expires, int)

    def test_real_flathub_signature(self):
        """A summary.idx and summary.idx.sig as Flathub served them."""
        data = fixture("flathub-summary.idx")
        sig = fixture("flathub-summary.idx.sig")
        try:
            got = scrape.verify_signature(
                data, sig, scrape.FLATHUB_KEYRING, scrape.FLATHUB_KEY_FINGERPRINT
            )
        except scrape.SignatureError as e:
            if "EXPKEYSIG" in str(e):
                self.skipTest("the pinned key has expired: update db/flathub.gpg (db/README.md)")
            raise
        self.assertEqual(got["primaryKey"], scrape.FLATHUB_KEY_FINGERPRINT)
        with self.assertRaisesRegex(scrape.SignatureError, "BADSIG"):
            scrape.verify_signature(
                data + b"\0", sig, scrape.FLATHUB_KEYRING, scrape.FLATHUB_KEY_FINGERPRINT
            )


class ScrapeTest(KeyTest):
    """scrape.main() end to end over the fixtures: it writes the database
    only if the signature of the summary it read is valid and by the
    pinned key."""

    def run_scrape(self, files, *extra, prev_meta=None, prev_dir_meta=None):
        """prev_meta: the meta file in --out-dir (scrape.py's default
        previous database); prev_dir_meta: in a separate --prev-dir, as
        update.sh passes it (the checked-in db/, with an empty stage as
        --out-dir)."""
        out = tempfile.mkdtemp(dir=self.tmp)
        if prev_meta is not None:
            with open(os.path.join(out, "flathub-permissions.meta.json"), "w") as f:
                json.dump(prev_meta, f)
        if prev_dir_meta is not None:
            prev = tempfile.mkdtemp(dir=self.tmp)
            with open(os.path.join(prev, "flathub-permissions.meta.json"), "w") as f:
                json.dump(prev_dir_meta, f)
            extra = ("--prev-dir", prev, *extra)
        argv = ["scrape.py", "--out-dir", out, "--arch", "x86_64", "--no-subsets"]
        argv += ["--no-appstream", "--min-apps", "1", *extra]
        err = io.StringIO()
        with (
            mock.patch.object(FakeFetcher, "files", files),
            mock.patch.object(scrape, "Fetcher", FakeFetcher),
            mock.patch.object(scrape, "FLATHUB_KEYRING", self.keyring, create=True),
            mock.patch.object(scrape, "FLATHUB_KEY_FINGERPRINT", self.pinned, create=True),
            mock.patch.object(sys, "argv", argv),
            contextlib.redirect_stderr(err),
        ):
            rc = scrape.main()
        written = sorted(f for f in os.listdir(out) if f.endswith(".json"))
        if prev_meta is not None:
            written.remove("flathub-permissions.meta.json")
            with open(os.path.join(out, "flathub-permissions.meta.json")) as f:
                if json.load(f) != prev_meta:
                    written.append("flathub-permissions.meta.json")
        return rc, written, err.getvalue(), out

    def repo(self, sig=None, idx=IDX):
        files = {"summary.idx": idx, SUB_PATH: gzip.compress(SUB)}
        if sig is not None:
            files["summary.idx.sig"] = sig
        return files

    def assert_refused(self, files, pattern, **kw):
        rc, written, err, _ = self.run_scrape(files, **kw)
        self.assertEqual((rc, written), (1, []), err)
        self.assertRegex(err, pattern)
        self.assertIn("nothing written", err)

    def test_valid_signature_writes_the_database(self):
        rc, written, err, out = self.run_scrape(
            self.repo(sig_file(self.keys.sign(self.pinned, IDX)))
        )
        self.assertEqual(rc, 0, err)
        self.assertIn("flathub-permissions.json", written)
        with open(os.path.join(out, "flathub-permissions.meta.json")) as f:
            meta = json.load(f)
        self.assertEqual(meta["signature"]["primaryKey"], self.pinned)
        self.assertEqual(meta["signature"]["file"], "summary.idx.sig")

    def test_changed_summary_is_refused(self):
        # signed: another summary.idx (here: one byte more); served: the fixture
        sig = sig_file(self.keys.sign(self.pinned, IDX + b"\0"))
        self.assert_refused(self.repo(sig), "BADSIG")

    def test_missing_signature_is_refused(self):
        self.assert_refused(self.repo(None), r"summary\.idx\.sig")
        self.assert_refused(self.repo(gv_encode(SIG_T, {})), "ostree.gpgsigs")

    def test_other_key_is_refused(self):
        self.assert_refused(
            self.repo(sig_file(self.keys.sign(self.other, IDX))), "NO_PUBKEY|ERRSIG"
        )

    def test_older_signature_than_the_previous_database_is_refused(self):
        sig = sig_file(self.keys.sign(self.pinned, IDX))
        future = {"signature": {"signed": "2999-01-01T00:00:00Z"}}
        self.assert_refused(self.repo(sig), "older than", prev_meta=future)
        rc, _w, err, _ = self.run_scrape(
            self.repo(sig), prev_meta={"signature": {"signed": "2020-01-01T00:00:00Z"}}
        )
        self.assertEqual(rc, 0, err)

    def test_rollback_check_reads_the_previous_database_of_update_sh(self):
        """update.sh runs scrape.py --prev-dir db/ --out-dir STAGE: the
        previous database is in --prev-dir, the stage is empty."""
        sig = sig_file(self.keys.sign(self.pinned, IDX))
        future = {"signature": {"signed": "2999-01-01T00:00:00Z"}}
        past = {"signature": {"signed": "2020-01-01T00:00:00Z"}}
        self.assert_refused(self.repo(sig), "older than", prev_dir_meta=future)
        # --prev-dir wins over a meta file in --out-dir
        self.assert_refused(self.repo(sig), "older than", prev_dir_meta=future, prev_meta=past)
        rc, _w, err, _ = self.run_scrape(self.repo(sig), prev_dir_meta=past, prev_meta=future)
        self.assertEqual(rc, 0, err)

    def test_previous_database_without_a_signature(self):
        """A previous database written before the signature was recorded
        has only its generation time. The summary it came from was signed
        before that; one signed more than scrape.GENERATED_SLACK earlier
        is refused."""
        sig = sig_file(self.keys.sign(self.pinned, IDX))
        self.assert_refused(
            self.repo(sig), "older than", prev_dir_meta={"generated": "2999-01-01T00:00:00Z"}
        )
        now = datetime.datetime.now(datetime.UTC)
        for generated in (now, now + scrape.GENERATED_SLACK - datetime.timedelta(hours=1)):
            with self.subTest(generated=generated):
                rc, _w, err, _ = self.run_scrape(
                    self.repo(sig),
                    prev_dir_meta={"generated": generated.strftime("%Y-%m-%dT%H:%M:%SZ")},
                )
                self.assertEqual(rc, 0, err)
        # no previous database at all: nothing to compare with
        rc, _w, err, _ = self.run_scrape(self.repo(sig), prev_dir_meta={})
        self.assertEqual(rc, 0, err)

    def test_subsummary_not_listed_in_the_signed_index_is_refused(self):
        """The signature covers the permissions only through the sha256
        that the signed summary.idx lists for each subsummary."""
        sig = sig_file(self.keys.sign(self.pinned, IDX))
        files = self.repo(sig)
        files[SUB_PATH] = gzip.compress(SUB + b"\0")
        self.assert_refused(files, "checksum mismatch")

    def test_signature_of_another_summary_is_fetched_again_once(self):
        """A server or cache that serves summary.idx and summary.idx.sig
        from different generations gives BADSIG; the pair is downloaded
        again once. A second BADSIG fails as before."""
        stale = sig_file(self.keys.sign(self.pinned, IDX + b"\0"))
        good = sig_file(self.keys.sign(self.pinned, IDX))
        rc, written, err, _ = self.run_scrape(self.repo([stale, good]))
        self.assertEqual(rc, 0, err)
        self.assertIn("flathub-permissions.json", written)
        self.assertIn("downloading summary.idx and its signature again", err)
        self.assert_refused(self.repo([stale, stale, good]), "BADSIG")

    def test_legacy_summary_is_verified_too(self):
        files = {"summary": SUB}
        rc, written, err, _ = self.run_scrape(
            {**files, "summary.sig": sig_file(self.keys.sign(self.pinned, SUB))},
            "--legacy-summary",
        )
        self.assertEqual(rc, 0, err)
        self.assertIn("flathub-permissions.json", written)
        for sig in (None, sig_file(self.keys.sign(self.pinned, SUB + b"\0"))):
            with self.subTest(sig=sig is not None):
                f = dict(files) if sig is None else {**files, "summary.sig": sig}
                rc, written, err, _ = self.run_scrape(f, "--legacy-summary")
                self.assertEqual((rc, written), (1, []), err)


# ---------------------------------------------------------------------------
# The change set


def entry(commits, context=None, **kw):
    e = {
        "context": context or {"shared": ["ipc"]},
        "sessionBus": {},
        "systemBus": {},
        "environment": {},
        "arches": list(commits),
        "commits": commits,
    }
    e.update(kw)
    return e


C1, C2, C3, C4 = ("1" * 64, "2" * 64, "3" * 64, "4" * 64)
OLD = {
    "org.example.Same": entry({"x86_64": C1, "aarch64": C2}),
    "org.example.Perms": entry({"x86_64": C1, "aarch64": C2}),
    "org.example.Commit": entry({"x86_64": C1, "aarch64": C2}),
    "org.example.Removed": entry({"x86_64": C1}),
    "org.example.NewArch": entry({"x86_64": C1}),
    "org.example.Name": entry({"x86_64": C1}, name="org.example.Name"),
}
NEW = {
    "org.example.Same": entry({"x86_64": C1, "aarch64": C2}),
    "org.example.Perms": entry({"x86_64": C1, "aarch64": C2}, context={"shared": ["network"]}),
    "org.example.Commit": entry({"x86_64": C1, "aarch64": C3}),
    "org.example.Added": entry({"x86_64": C4, "aarch64": C4}),
    "org.example.ArmOnly": entry({"aarch64": C4}),
    "org.example.NewArch": entry({"x86_64": C1, "aarch64": C3}),
    "org.example.Name": entry({"x86_64": C1}, name="org.example.Other"),
}
EXPECTED_TARGETS = [
    ("aarch64", "org.example.Added"),
    ("aarch64", "org.example.ArmOnly"),
    ("aarch64", "org.example.Commit"),
    ("aarch64", "org.example.NewArch"),
    ("aarch64", "org.example.Perms"),
    ("x86_64", "org.example.Added"),
    ("x86_64", "org.example.Name"),  # a compared field, not a permission
    ("x86_64", "org.example.Perms"),
]


def write_db(d, perms):
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "flathub-permissions.json"), "w") as f:
        json.dump(perms, f)
    with open(os.path.join(d, "desktop-id-index.json"), "w") as f:
        json.dump({"byDesktopId": {}, "byMetainfoId": {}, "byBinary": {}}, f)


class ChangeSetTest(unittest.TestCase):
    def setUp(self):
        import changes

        self.changes = changes

    def test_every_sandbox_field_is_a_permission(self):
        """A change of any of these is listed under "Permissions changed"
        in the refresh pull request."""
        for key in (
            "context",
            "sessionBus",
            "systemBus",
            "environment",
            "usb",
            "policy",
            "archOverrides",
            "dconf",
        ):
            with self.subTest(key=key):
                old = {"org.example.A": entry({"x86_64": C1})}
                new = {"org.example.A": entry({"x86_64": C1}, **{key: {"changed": True}})}
                self.assertEqual(
                    self.changes.diff(old, new)["permissionsChanged"], ["org.example.A"]
                )

    def test_any_other_compared_field_makes_a_target(self):
        """A field validate.py compares that changed without a new commit
        (a scraper change, end of life, subset membership) is cross-checked
        too, on every arch of the app."""
        for key, value in (
            ("runtime", "org.example.Platform/x86_64/2"),
            ("extensions", {"org.example.A.Ext": {"directory": "ext"}}),
            ("otherGroups", {"X-Other": {"k": "v"}}),
            ("extraData", [{"name": "x"}]),
            ("eol", "gone"),
            ("eolRebase", "org.example.B"),
            ("verified", True),
        ):
            with self.subTest(key=key):
                old = {"org.example.A": entry({"x86_64": C1, "aarch64": C2})}
                new = {"org.example.A": entry({"x86_64": C1, "aarch64": C2}, **{key: value})}
                self.assertEqual(
                    self.changes.validation_targets(old, new),
                    [("aarch64", "org.example.A"), ("x86_64", "org.example.A")],
                )

    def test_diff(self):
        d = self.changes.diff(OLD, NEW)
        self.assertEqual(d["added"], ["org.example.Added", "org.example.ArmOnly"])
        self.assertEqual(d["removed"], ["org.example.Removed"])
        self.assertEqual(d["permissionsChanged"], ["org.example.Perms"])
        # (the arches of org.example.Perms kept their commits)
        self.assertEqual(d["commitChanged"], ["org.example.Commit", "org.example.NewArch"])

    def test_validation_targets_hold_changed_and_added_apps(self):
        got = self.changes.validation_targets(OLD, NEW)
        self.assertEqual(got, EXPECTED_TARGETS)
        apps = {a for _arch, a in got}
        self.assertNotIn("org.example.Same", apps)
        self.assertNotIn("org.example.Removed", apps)

    def test_from_prev_dir(self):
        """The command update.sh runs: the previous database's directory
        (update.sh --prev-dir, the checked-in db/) against the staged one."""
        with tempfile.TemporaryDirectory() as tmp:
            write_db(os.path.join(tmp, "prev"), OLD)
            write_db(os.path.join(tmp, "new"), NEW)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                rc = self.changes.main(
                    ["targets", os.path.join(tmp, "prev"), os.path.join(tmp, "new")]
                )
            self.assertEqual(rc, 0)
            self.assertEqual(
                [tuple(line.split()) for line in out.getvalue().splitlines()], EXPECTED_TARGETS
            )
            # no previous database: every app is new, on each of its arches
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.changes.main(["targets", os.path.join(tmp, "none"), os.path.join(tmp, "new")])
            self.assertEqual(
                len(out.getvalue().splitlines()), sum(len(e["arches"]) for e in NEW.values())
            )

    def test_pull_request_lists_the_same_permission_changes(self):
        with tempfile.TemporaryDirectory() as tmp:
            write_db(os.path.join(tmp, "prev"), OLD)
            write_db(os.path.join(tmp, "new"), NEW)
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                self.changes.main(["summary", os.path.join(tmp, "prev"), os.path.join(tmp, "new")])
        body = out.getvalue()
        self.assertIn("### Permissions changed: 1\n\n- `org.example.Perms`", body)
        self.assertIn("### Added: 2", body)
        self.assertIn("### Removed: 1\n\n- `org.example.Removed`", body)
        self.assertIn("### Desktop/metainfo ID and binary mappings changed: 0", body)


# ---------------------------------------------------------------------------
# update.sh with a stand-in scraper and validator

STUB_SCRAPE = """\
import os, shutil, sys
out = sys.argv[sys.argv.index("--out-dir") + 1]
src = os.environ["STUB_NEW_DB"]
for f in os.listdir(src):
    shutil.copy(os.path.join(src, f), os.path.join(out, f))
"""

STUB_VALIDATE = """\
import json, os, sys
with open(os.environ["STUB_VALIDATE_LOG"], "a") as f:
    f.write(json.dumps(sys.argv[1:]) + "\\n")
"""


class UpdateScriptTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        t = self._tmp.name
        self.db = os.path.join(t, "db")
        os.makedirs(os.path.join(self.db, "tests"))
        shutil.copy(os.path.join(DB, "update.sh"), self.db)
        if os.path.exists(os.path.join(DB, "changes.py")):
            shutil.copy(os.path.join(DB, "changes.py"), self.db)
        with open(os.path.join(self.db, "scrape.py"), "w") as f:
            f.write(STUB_SCRAPE)
        with open(os.path.join(self.db, "tests", "validate.py"), "w") as f:
            f.write(STUB_VALIDATE)
        write_db(self.db, OLD)
        write_db(os.path.join(t, "new"), NEW)
        self.log = os.path.join(t, "validate.log")
        self.env = dict(os.environ, STUB_NEW_DB=os.path.join(t, "new"), STUB_VALIDATE_LOG=self.log)

    def update(self, *args):
        return subprocess.run(
            ["bash", os.path.join(self.db, "update.sh"), *args],
            env=self.env,
            capture_output=True,
            text=True,
            check=False,
        )

    def runs(self):
        if not os.path.exists(self.log):
            return []
        with open(self.log) as f:
            return [json.loads(line) for line in f]

    def test_validates_every_changed_app_in_batches(self):
        p = self.update("--validate", "--validate-batch", "2")
        self.assertEqual(p.returncode, 0, p.stderr)
        runs = self.runs()
        # the fixed and random sample, as before
        self.assertIn("--random", runs[0])
        checked = []
        for argv in runs[1:]:
            arch = argv[argv.index("--arch") + 1]
            self.assertIn("--allow-stale", argv)
            apps = [a for a in argv if a.startswith("org.example.")]
            self.assertLessEqual(len(apps), 2)
            checked += [(arch, a) for a in apps]
        self.assertEqual(sorted(checked), EXPECTED_TARGETS)
        self.assertEqual(len(runs), 1 + 3 + 2)  # aarch64: 5 apps in 3 batches; x86_64: 3 in 2
        with open(os.path.join(self.db, "flathub-permissions.json")) as f:
            self.assertEqual(json.load(f), NEW)

    def test_more_changes_than_the_cap_fail_and_change_nothing(self):
        p = self.update("--validate", "--validate-max", "7")
        self.assertNotEqual(p.returncode, 0)
        self.assertIn("--validate-max", p.stderr)
        self.assertEqual(len(self.runs()), 1)  # only the sample ran
        with open(os.path.join(self.db, "flathub-permissions.json")) as f:
            self.assertEqual(json.load(f), OLD)
        p = self.update("--validate", "--validate-max", "8")
        self.assertEqual(p.returncode, 0, p.stderr)


class ValidateVerdictTest(unittest.TestCase):
    """tests/validate.py: an app that Flathub updated after the scrape
    (the remote's commit is not the database's) cannot be compared."""

    def test_verdict(self):
        import validate

        self.assertEqual(validate.verdict([], False, False), "OK")
        self.assertEqual(validate.verdict([], True, True), "OK")
        self.assertEqual(validate.verdict(["context"], False, True), "FAIL")
        self.assertEqual(validate.verdict(["context"], True, False), "FAIL")
        self.assertEqual(validate.verdict(["context"], True, True), "STALE")

    def test_too_many_stale(self):
        """More than a tenth of the apps (at least 4) not compared fails
        the run: the commits do not line up at all."""
        import validate

        for skipped, total, want in (
            (0, 0, False),
            (3, 3, False),
            (4, 4, True),
            (4, 40, False),
            (5, 40, True),
            (10, 100, False),
            (11, 100, True),
        ):
            with self.subTest(skipped=skipped, total=total):
                self.assertIs(validate.too_many_stale(skipped, total), want)


class ValidateMainTest(unittest.TestCase):
    """tests/validate.py's main() with flatpak stubbed out."""

    def validate(self, db, *args, show=lambda cmd: ""):
        """(exit status, the flatpak command lines it ran)."""
        import validate

        calls = []

        def fake_run(cmd, env, tries=1):
            calls.append(cmd)
            return show(cmd)

        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "db.json")
            with open(path, "w") as f:
                json.dump(db, f)
            argv = ["validate.py", "--db", path, "--flatpak-user-dir", os.path.join(tmp, "fp")]
            with (
                mock.patch.object(validate, "run", fake_run),
                mock.patch.object(sys, "argv", [*argv, *args]),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                return validate.main(), calls

    def test_too_many_stale_apps_fail_the_run(self):
        """Every app differs and flatpak shows another commit: with
        --allow-stale each is STALE, and more than a tenth (at least 4)
        fails the run."""

        def show(cmd):
            if "--show-commit" in cmd:
                return C2 + "\n"
            if "--show-metadata" in cmd:
                return "[Application]\nname=org.example.Other\n"
            return ""

        for n, rc in ((3, 0), (4, 1)):
            with self.subTest(apps=n):
                apps = [f"org.example.App{i:d}" for i in range(n)]
                db = {a: entry({"x86_64": C1}, name=a) for a in apps}
                got, _ = self.validate(db, "--no-subsets", "--allow-stale", *apps, show=show)
                self.assertEqual(got, rc)

    def test_remotes_are_added_with_the_pinned_key(self):
        """Flathub is added with the pinned key, not with the key of a
        .flatpakrepo file downloaded at run time."""
        _, calls = self.validate({}, "org.example.App")
        adds = [c for c in calls if c[:2] == ["flatpak", "remote-add"]]
        self.assertEqual(len(adds), 3)  # flathub, flathub-verified, flathub-floss
        key = "--gpg-import=" + os.path.realpath(scrape.FLATHUB_KEYRING)
        for cmd in adds:
            with self.subTest(cmd=cmd):
                imports = [a for a in cmd if a.startswith("--gpg-import=")]
                self.assertEqual(
                    [os.path.realpath(a.split("=", 1)[1]) for a in imports], [key.split("=", 1)[1]]
                )
                self.assertEqual(cmd[-1], "https://dl.flathub.org/repo/")
                self.assertFalse(any(a.endswith(".flatpakrepo") for a in cmd))


class FlatpakOutputTest(unittest.TestCase):
    r"""`flatpak remote-info --show-metadata` prints the metadata through
    flatpak_print_escaped_string (FLATPAK_ESCAPE_ALLOW_NEWLINES |
    FLATPAK_ESCAPE_DO_NOT_QUOTE): a backslash as \\, any other character
    that is neither graphic nor a space or newline as \xHH, \uHHHH or
    \UHHHHHHHH. validate.py compares what flatpak stored, not the escaped
    form."""

    # com.jetbrains.Rider's [Environment], as stored and as flatpak 1.18 prints it
    STORED = (
        "[Application]\nname=com.jetbrains.Rider\n\n[Environment]\n"
        "FLATPAK_SHIMS_PRECONFIGURED=\\sdocker, kubectl\nT=a\tb\u00a0c\u00e9\u2028d\n"
    )
    PRINTED = (
        "[Application]\nname=com.jetbrains.Rider\n\n[Environment]\n"
        "FLATPAK_SHIMS_PRECONFIGURED=\\\\sdocker, kubectl\nT=a\\x09b\\xA0c\u00e9\\u2028d\n"
    )

    def test_unescape(self):
        import validate

        self.assertEqual(validate.flatpak_unescape(self.PRINTED), self.STORED)
        self.assertEqual(validate.flatpak_unescape("\\U0001F600"), "\U0001f600")

    def test_parsed_as_stored(self):
        import validate

        for glib in (True, False):
            with self.subTest(glib=glib):
                env = validate.parse_metadata(
                    validate.flatpak_unescape(self.PRINTED), use_glib=glib
                )["environment"]
                self.assertEqual(env["FLATPAK_SHIMS_PRECONFIGURED"], " docker, kubectl")
                self.assertEqual(
                    validate.parse_metadata(self.STORED, use_glib=glib)["environment"], env
                )


if __name__ == "__main__":
    for tool in ("gpg", "gpgv", "gpgconf"):
        if shutil.which(tool) is None:
            sys.exit(f"test_provenance.py needs {tool} (GnuPG) on PATH")
    with (
        mock.patch.object(urllib.request.OpenerDirector, "open", no_network),
        mock.patch.object(urllib.request, "urlopen", no_network),
    ):
        unittest.main(verbosity=1)
