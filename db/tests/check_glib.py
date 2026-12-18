#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Full-database cross-check against GLib's own parsers (no flatpak needed).

Independently of scrape.py / gvariant.py, this re-downloads Flathub's
summary.idx and the per-arch (and verified/floss) subsummaries, decodes them
with GLib.Variant and parses every app's metadata keyfile with GLib.KeyFile,
using the same g_key_file_get_string / get_string_list calls flatpak uses.
Every stable app ref of every arch is compared with flathub-permissions.json
on ALL fields (name, runtime, sdk, command, base, tags, requiredFlatpak,
applicationOther, context, sessionBus, systemBus, environment, extensions,
extraData, usb, policy, dconf, otherGroups, eol, eolRebase, extraDataSize,
verified, floss, commits, arches), and flathub-runtimes.json is checked too.

Needs PyGObject, e.g.:

  nix shell --impure --expr 'with (builtins.getFlake "nixpkgs").legacyPackages.${
    builtins.currentSystem}; python3.withPackages (p: [p.pygobject3])' \
    --command python3 -I -B db/tests/check_glib.py --db-dir db

Commit mismatches are reported separately: they only mean Flathub published
a new build since the DB was generated (use --cache-dir with the scraper's
cache to compare against exactly the same snapshot).
"""

import argparse
import gzip
import hashlib
import json
import os
import sys
import urllib.request

# GKeyFile keeps the translations of the current locale: read in the C
# locale, as scrape.parse_keyfile does.
os.environ.pop("LANGUAGE", None)
os.environ["LC_ALL"] = "C"

from gi.repository import GLib  # noqa: E402  (PyGObject)

REPO = "https://dl.flathub.org/repo/"
LIST_CONTEXT = {
    "shared",
    "sockets",
    "devices",
    "features",
    "filesystems",
    "persistent",
    "unset-environment",
}
APP_KEYS = {
    "name": "name",
    "runtime": "runtime",
    "sdk": "sdk",
    "command": "command",
    "base": "base",
}
APP_LIST_KEYS = {"tags": "tags", "required-flatpak": "requiredFlatpak"}
META_FIELDS = (
    "arches",
    "commits",
    "archOverrides",
    "eol",
    "eolRebase",
    "extraDataSize",
    "verified",
    "floss",
)


def fetch(cache, path, cacheable=True):
    p = os.path.join(cache, path.replace("/", "_")) if cache else None
    if p and cacheable and os.path.exists(p):
        with open(p, "rb") as f:
            return f.read()
    req = urllib.request.Request(REPO + path, headers={"User-Agent": "flatnix-db-check/1"})
    with urllib.request.urlopen(req, timeout=120) as r:
        data = r.read()
    if p and cacheable:
        with open(p, "wb") as f:
            f.write(data)
    return data


def variant(sig, data):
    return GLib.Variant.new_from_bytes(GLib.VariantType.new(sig), GLib.Bytes.new(data), False)


def keyfile_entry(text):
    kf = GLib.KeyFile()
    kf.load_from_data(text, len(text.encode()), GLib.KeyFileFlags.NONE)
    groups = kf.get_groups()[0]
    keys = lambda g: kf.get_keys(g)[0] if kf.has_group(g) else []  # noqa: E731
    strs = lambda g: {k: kf.get_string(g, k) for k in keys(g)}  # noqa: E731
    lists = lambda g: {k: list(kf.get_string_list(g, k)) for k in keys(g)}  # noqa: E731
    e = {}
    other_app = {}
    for k in keys("Application"):
        if k in APP_KEYS:
            e[APP_KEYS[k]] = kf.get_string("Application", k)
        elif k in APP_LIST_KEYS:
            e[APP_LIST_KEYS[k]] = list(kf.get_string_list("Application", k))
        else:
            other_app[k] = kf.get_string("Application", k)
    if other_app:
        e["applicationOther"] = other_app
    e["context"] = {
        k: (
            list(kf.get_string_list("Context", k))
            if k in LIST_CONTEXT
            else kf.get_string("Context", k)
        )
        for k in keys("Context")
    }
    e["sessionBus"] = strs("Session Bus Policy")
    e["systemBus"] = strs("System Bus Policy")
    e["environment"] = strs("Environment")
    ext, pol, other = {}, {}, {}
    for g in groups:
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
            other[g] = strs(g)
    if ext:
        e["extensions"] = ext
    if pol:
        e["policy"] = pol
    if other:
        e["otherGroups"] = other
    return e


def effective(entry, arch):
    """DB entry as it applies to `arch` (archOverrides applied, meta stripped)."""
    e = dict(entry)
    primary = e["arches"][0]
    if arch != primary:
        for k, v in e.get("archOverrides", {}).get(arch, {}).items():
            if v is None:
                e.pop(k, None)
            else:
                e[k] = v
        for k in ("runtime", "sdk", "base"):
            if isinstance(e.get(k), str) and k not in e.get("archOverrides", {}).get(arch, {}):
                e[k] = e[k].replace(f"/{primary}/", f"/{arch}/")
    for k in META_FIELDS:
        e.pop(k, None)
    return e


def main():
    ap = argparse.ArgumentParser()
    here = os.path.dirname(os.path.abspath(__file__))
    ap.add_argument("--db-dir", default=os.path.join(here, ".."))
    ap.add_argument(
        "--cache-dir",
        default=None,
        help="reuse the scraper's --cache-dir to check the exact same snapshot",
    )
    ap.add_argument("--branch", default="stable")
    args = ap.parse_args()
    if args.cache_dir:
        os.makedirs(args.cache_dir, exist_ok=True)

    with open(os.path.join(args.db_dir, "flathub-permissions.json")) as f:
        db = json.load(f)
    with open(os.path.join(args.db_dir, "flathub-runtimes.json")) as f:
        rtdb = json.load(f)
    with open(os.path.join(args.db_dir, "flathub-permissions.meta.json")) as f:
        meta = json.load(f)
    arches = meta["arches"]

    idx = variant("(a{s(ayaaya{sv})}a{sv})", fetch(args.cache_dir, "summary.idx", False)).unpack()
    digs = {k: bytes(v[0]).hex() for k, v in idx[0].items()}

    def sub(name):
        data = gzip.decompress(fetch(args.cache_dir, f"summaries/{digs[name]}.gz"))
        assert hashlib.sha256(data).hexdigest() == digs[name], name
        return variant("(a(s(taya{sv}))a{sv})", data).get_child_value(0)

    def subset_ids(name):
        if name not in digs:
            return None
        refs = sub(name)
        out = set()
        for i in range(refs.n_children()):
            n = refs.get_child_value(i).get_child_value(0).get_string()
            if n.startswith("app/") and n.endswith("/" + args.branch):
                out.add(n.split("/")[1])
        return out

    checked = bad = stale = 0
    seen = {}  # appid -> [arches]
    runtime_md = {}
    exp_flags = {}
    for subset in ("verified", "floss"):
        if subset in meta.get("missingFields", []):
            continue
        sets = [s for s in (subset_ids(f"{subset}-{a}") for a in arches) if s is not None]
        exp_flags[subset] = set().union(*sets) if sets else set()

    for arch in arches:
        refs = sub(arch)
        for i in range(refs.n_children()):
            r = refs.get_child_value(i)
            name = r.get_child_value(0).get_string()
            parts = name.split("/")
            if len(parts) != 4:
                continue
            t = r.get_child_value(1)
            md = t.get_child_value(2).unpack()
            if parts[0] == "runtime" and "xa.data" in md:
                runtime_md["{}/{}/{}".format(*tuple(parts[1:]))] = md["xa.data"][2]
                continue
            if parts[0] != "app" or parts[2] != arch or parts[3] != args.branch:
                continue
            rid = parts[1]
            checked += 1
            try:
                exp = keyfile_entry(md["xa.data"][2])
            except GLib.Error as e:
                # GLib (Flatpak) cannot use it: the scraper leaves it out
                print("REFUSED BUT IN DB" if rid in db else "refused (not in DB):", name, e.message)
                bad += rid in db
                continue
            seen.setdefault(rid, []).append(arch)
            ent = db.get(rid)
            if ent is None:
                print("MISSING", name)
                bad += 1
                continue
            csum = bytes(t.get_child_value(1).get_data_as_bytes().get_data()).hex()
            got = effective(ent, arch)
            diffs = [k for k in set(exp) | set(got) if exp.get(k) != got.get(k)]
            if arch == ent["arches"][0]:  # eol/eds are recorded for the primary arch
                for k, mk in (("eol", "eol"), ("eolRebase", "eolr")):
                    if ent.get(k) != md.get(mk):
                        diffs.append(k)
                if ent.get("extraDataSize") != (md["eds"][1] if "eds" in md else None):
                    diffs.append("extraDataSize")
            for subset, ids in exp_flags.items():
                if ent.get(subset) != (rid in ids):
                    diffs.append(subset)
            if diffs:
                bad += 1
                print(f"DIFF {arch} {rid} {sorted(diffs)}")
                for k in sorted(diffs)[:4]:
                    print(f"   db:   {json.dumps(got.get(k, ent.get(k)), sort_keys=True)[:300]}")
                    print(f"   glib: {json.dumps(exp.get(k), sort_keys=True)[:300]}")
            if ent["commits"].get(arch) != csum:
                stale += 1
    extra = sorted(set(db) - set(seen))
    for rid, a in seen.items():
        if rid in db and db[rid]["arches"] != a:
            bad += 1
            print("ARCHES", rid, db[rid]["arches"], a)
    for rid in extra:
        print("EXTRA in DB (not on Flathub now):", rid)
    rt_bad = 0
    for ref, slim in sorted(rtdb.items()):
        if ref not in runtime_md:
            print("RUNTIME not on Flathub now:", ref)
            continue
        try:
            e = keyfile_entry(runtime_md[ref])
        except GLib.Error as err:
            rt_bad += 1
            print("RUNTIME REFUSED BUT IN DB", ref, err.message)
            continue
        want = {k: e[k] for k in ("context", "sessionBus", "systemBus", "environment") if e.get(k)}
        if want != slim:
            rt_bad += 1
            print("RUNTIME DIFF", ref)
    print(
        f"# {checked:d} app refs checked ({'+'.join(arches)}), {len(db):d} DB apps, "
        f"{bad:d} mismatches, {len(extra):d} extra, {stale:d} newer commits on Flathub, "
        f"{len(rtdb):d} runtimes checked, {rt_bad:d} runtime mismatches"
    )
    return 1 if (bad or rt_bad or extra) else 0


if __name__ == "__main__":
    sys.exit(main())
