#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Diff two flatnix probe reports and classify every difference by security
impact.

    compare.py [--host HOST.json] A.json B.json [--verbose] [--json] [--raw]
               [--fail-on-more-permissive] [--allow RULES.json]...

The output answers "how is sandbox B different from sandbox A?":

  MORE PERMISSIVE  B can do / see something A cannot (or A had a restriction
                   B lacks).  This is what a flatnix-vs-flatpak test must keep
                   empty.
  LESS PERMISSIVE  B is tighter than A.
  NEUTRAL          Differences without a clear direction (env values, mount
                   layout, store contents, error codes that mean the same).

Normalisation applied before diffing (expected, non-security differences):
  * the probe's own directory (meta.probe_dir) -- run-flatpak.sh adds it as a
    temporary `--filesystem=DIR:ro`; anything mentioning it is dropped
    (mounts, fs paths, [Context] filesystems, extra-args),
  * PROBE_* environment variables and the host listener port/abstract name,
  * /nix/store hashes (/nix/store/<hash>-name -> /nix/store/HASH-name),
  * Flatpak instance ids / instance paths / app & runtime commits & paths,
  * PIDs, namespace inode numbers (only the derived "unshared" bit is
    compared), D-Bus unique names (:1.42), hostname,
  * scrubbed placeholders produced by scrub.py (<redacted-N>): when either
    report is a scrubbed reference (meta.scrubbed), the other one is run
    through the same scrubber and all numbered placeholders are collapsed,
    so a fresh run can be compared with a committed reference.

Ambient host state (scrub.py): every report that is not scrubbed yet is run
through scrub.py first (--raw skips this). Directory listings, bus names,
scanned sockets, interfaces and mounts are then reduced to allowlisted names
plus "something ambient is here" flags. Which ambient things exist (files in
/tmp, other apps' sockets and bus names, /etc entries of installed software)
is never compared; whether a sandbox can see or reach *any* of them is, as a
bool+ fact ("ambient entries visible", "ambient sockets reachable", "ambient
names visible", "non-loopback interfaces visible", "ambient host mounts: any
writable"). Concrete access checks (exists/readable/writable of the fixed
paths, connect() to well-known sockets, pings) are compared as before.

--allow RULES.json moves MORE PERMISSIVE lines that a rule explains to their
own section (EXPLAINED), which --fail-on-more-permissive does not count. A
rule names a category and an item (a regular expression the whole item must
match) and, for a set (`+ [a, b]`), the members it explains: a line is
explained only when every added member is listed (a list cut short with
`... (+N)` never is). A rule with a `change` (a regular expression the
whole change must match, e.g. `.*cannot verify`) explains only such
changes. --allow can be given more than once. parity-allow.json holds the
differences PARITY.md explains; parity-allow-vm.json those of the VM test
host (vm-sandbox), which is not the host the reference was captured on.

Missing data is never silently neutral:
  * when a fact is known in A but missing in B (section absent, /proc not
    mounted, PROBE_* env stripped so the listener test was not configured,
    capability set unreadable, ...) it is reported as MORE PERMISSIVE with
    "cannot verify": B's sandbox can not be shown to be as tight as A's.
  * Facts that are missing because the object does not exist get their
    "nothing" value instead (a path that does not exist is not readable, a bus
    that is not connected has no names, an absent [Context] key grants
    nothing, a mount that is absent is not writable, unless the same directory
    is writable through a mount above it).
"""

import argparse
import json
import os
import re
import sys

# kinds:
#   bool+  True is more permissive        bool-  True is less permissive
#   num+   bigger is more permissive      num-   bigger is less permissive
#   set+   each extra member is more permissive
#   rank   syscall verdict ordering       neutral  no direction
VERDICT_RANK = {"blocked": 0, "ambiguous": 1, "unknown": 1, "allowed": 2}
# value a fact takes when the object it describes does not exist
NOTHING = {"bool+": False, "bool-": False, "set+": [], "num+": 0}
PLACEHOLDER_RE = re.compile(r"<(redacted-name|redacted|store|uuid|hex|ambient)-\d+>")
SECRET_RE = re.compile(
    r"(TOKEN|SECRET|PASSW|PASSPHRASE|API_?KEY|PRIVATE|COOKIE|CREDENTIAL|SESSION_KEY|_AUTH\b|AUTH_SOCK)",
    re.I,
)
HASH_RE = re.compile(r"/nix/store/[0-9a-z]{32}-")
UNIQUE_RE = re.compile(r"^:\d+\.\d+$")
INSTANCE_RE = re.compile(r"(/\.flatpak/)\d+")
PROBE_TMP_RE = re.compile(r"/[^\s;:,\"]*/flatnix-probe\.[A-Za-z0-9]+")
COMMIT_RE = re.compile(r"\b[0-9a-f]{64}\b")
# Env vars whose value is inherently per-run.
VOLATILE_ENV = re.compile(
    r"^(PROBE_.*|_|SHLVL|OLDPWD|PWD|DESKTOP_STARTUP_ID|XDG_ACTIVATION_TOKEN|INVOCATION_ID|JOURNAL_STREAM|"
    r"TERM_SESSION_ID|WINDOWID|SSH_AGENT_PID)$"
)


class Norm:
    def __init__(self, report):
        meta = report.get("meta") or {}
        self.probe_dir = meta.get("probe_dir") or None
        # The probe binary itself lives in the store when run unstaged.
        if self.probe_dir and self.probe_dir.startswith("/nix/store/"):
            self.probe_dir = None
        env = report.get("env") or {}
        self.host_tcp = env.get("PROBE_HOST_TCP")
        self.host_abs = env.get("PROBE_HOST_ABSTRACT")

    def s(self, v):
        if not isinstance(v, str):
            return v
        if self.probe_dir:
            v = v.replace(self.probe_dir, "<PROBE_DIR>")
        v = PROBE_TMP_RE.sub("<PROBE_DIR>", v)
        v = HASH_RE.sub("/nix/store/HASH-", v)
        v = INSTANCE_RE.sub(r"\1<INSTANCE>", v)
        v = COMMIT_RE.sub("<COMMIT>", v)
        if self.host_tcp:
            v = v.replace(self.host_tcp, "<HOST_TCP>")
        if self.host_abs:
            v = v.replace(self.host_abs, "<HOST_ABSTRACT>")
        return v

    def is_probe_ancestor(self, path, entry):
        if not self.probe_dir:
            return False
        child = path.rstrip("/") + "/" + entry
        return self.probe_dir == child or self.probe_dir.startswith(child + "/")

    def probe_related(self, v):
        return isinstance(v, str) and "<PROBE_DIR>" in self.s(v)


def parse_ini(text):
    sections, cur = {}, None
    for line in (text or "").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            cur = sections.setdefault(line[1:-1], {})
        elif "=" in line and cur is not None:
            k, v = line.split("=", 1)
            cur[k] = v
    return sections


def facts(report):
    """Flatten a report into {key: (category, kind, value)}."""
    n = Norm(report)
    f = {}
    defaults = []  # key prefixes whose missing facts take their NOTHING value

    def add(cat, key, kind, value, dev=None):
        if value is None:
            return
        f[f"{cat}:{key}"] = (cat, kind, value, dev)

    # identity
    ident = report.get("identity") or {}
    for k in ("uid", "euid", "gid", "egid"):
        add("identity", k, "neutral", ident.get(k))
    add("identity", "uid_map", "neutral", " ".join((ident.get("uid_map") or "").split()))
    add("identity", "gid_map", "neutral", " ".join((ident.get("gid_map") or "").split()))
    add("identity", "groups", "set+", sorted(ident.get("groups") or []))
    add("identity", "visible_processes", "num+", ident.get("visible_processes"))
    add("identity", "pid1_comm", "neutral", (ident.get("pid1_comm") or "").strip() or None)
    add("identity", "cgroup", "neutral", (ident.get("cgroup") or "").strip() or None)
    mun = ident.get("max_user_namespaces")
    add(
        "identity",
        "max_user_namespaces",
        "num+",
        int(mun) if mun and mun.strip().isdigit() else None,
    )

    # namespaces: only the unshared bit
    for name, ns in (report.get("namespaces") or {}).items():
        if isinstance(ns, dict):
            add("namespaces", f"{name}.unshared", "bool-", ns.get("unshared"))

    # security
    sec = report.get("security") or {}
    for cap in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"):
        v = (sec.get("capabilities") or {}).get(cap)
        add(
            "capabilities",
            cap,
            "set+",
            sorted(v.get("names") or []) if isinstance(v, dict) else None,
        )
    add(
        "security",
        "no_new_privs",
        "num-",
        first_not_none(sec.get("no_new_privs"), sec.get("no_new_privs_prctl")),
    )
    add(
        "security",
        "seccomp_mode",
        "num-",
        first_not_none(sec.get("seccomp_mode"), sec.get("seccomp_mode_prctl")),
    )
    add("security", "seccomp_filters", "num-", sec.get("seccomp_filters"))
    add("security", "dumpable", "neutral", sec.get("dumpable"))

    # syscalls
    for name, p in (report.get("syscalls") or {}).items():
        add("syscalls", name, "rank", f"{p.get('verdict')} ({p.get('result')})")

    # flatpak metadata: an absent file / section / key grants nothing
    defaults.append("flatpak-info:")
    ini = parse_ini(report.get("flatpak_info"))
    for sect, kv in ini.items():
        if sect == "Instance":
            for k in ("devel", "session-bus-proxy", "system-bus-proxy"):
                if k in kv:
                    add(
                        "flatpak-info",
                        f"Instance.{k}",
                        "bool+" if k == "devel" else "bool-",
                        kv[k] == "true",
                    )
            continue
        for k, v in kv.items():
            if sect == "Application" and k == "runtime":
                add("flatpak-info", f"{sect}.{k}", "neutral", v)
                continue
            if sect == "Environment":
                if not k.startswith("PROBE_"):
                    add("flatpak-info", f"{sect}.{k}", "neutral", n.s(v))
                continue
            if sect == "Context":
                toks = [n.s(t) for t in v.split(";") if t]
                toks = [t for t in toks if "<PROBE_DIR>" not in t]
                add("flatpak-info", f"{sect}.{k}", "set+", sorted(toks))
                continue
            if sect.endswith("Bus Policy"):
                add("flatpak-info", f"{sect}.{k}", "neutral", v)
                add("flatpak-info", f"{sect}:names", "set+", None)
                continue
            add("flatpak-info", f"{sect}.{k}", "neutral", n.s(v))
        if sect.endswith("Bus Policy"):
            f.pop(f"flatpak-info:{sect}:names", None)
            add("flatpak-info", f"{sect} names", "set+", sorted(kv))

    # env
    env = report.get("env") or {}
    keys = sorted(k for k in env if not VOLATILE_ENV.match(k))
    add("env", "secret-looking variables", "set+", sorted(k for k in keys if SECRET_RE.search(k)))
    add("env", "variables", "neutral", keys)
    for k in keys:
        add("env", f"value.{k}", "neutral", n.s(env[k]))

    # network
    net = report.get("network") or {}
    add(
        "network",
        "af_inet_socket",
        "bool+",
        net.get("af_inet_socket") == "OK" if "af_inet_socket" in net else None,
    )
    add(
        "network",
        "af_inet6_socket",
        "bool+",
        net.get("af_inet6_socket") == "OK" if "af_inet6_socket" in net else None,
    )
    add("network", "interfaces", "set+", sorted(net.get("interfaces") or []))
    # scrub.py: non-loopback interface names are ambient; only "some are
    # visible" (= host network namespace) is a fact
    if "interfaces_ambient" in net:
        add("network", "non-loopback interfaces visible", "bool+", bool(net["interfaces_ambient"]))
    for k in ("host_tcp_listener", "host_abstract_unix", "external"):
        add("network", f"{k}.reachable", "bool+", (net.get(k) or {}).get("reachable"))

    # sockets
    socks = report.get("sockets") or {}
    for k, v in socks.items():
        if isinstance(v, dict) and "reachable" in v and not k.endswith("_ambient"):
            add("sockets", k, "bool+", v["reachable"])
    for scan in ("runtime_dir_scan", "tmp_scan"):
        reach = sorted(n.s(p) for p, v in (socks.get(scan) or {}).items() if v.get("reachable"))
        reach = [p for p in reach if "<PROBE_DIR>" not in p]
        add("sockets", f"{scan} (reachable)", "set+", reach)
        amb = socks.get(scan + "_ambient")
        if isinstance(amb, dict):
            # which ambient sockets exist is host state; being able to connect
            # to any of them is access
            add(
                "sockets", f"{scan}: ambient sockets reachable", "bool+", bool(amb.get("reachable"))
            )
            add("sockets", f"{scan}: ambient sockets seen", "neutral", bool(amb.get("seen")))

    # dbus
    for bus, d in (report.get("dbus") or {}).items():
        if not isinstance(d, dict):
            continue
        add("dbus", f"{bus}.connected", "bool+", d.get("status") == "connected")
        if d.get("status") != "connected":
            defaults.append(f"dbus:{bus}.")
        add("dbus", f"{bus}.status", "neutral", d.get("status"))
        if "names" in d:
            add(
                "dbus",
                f"{bus}.names",
                "set+",
                sorted(x for x in d["names"] if not UNIQUE_RE.match(x)),
            )
        if "activatable_names" in d:
            add("dbus", f"{bus}.activatable_names", "set+", sorted(d["activatable_names"]))
        for k in ("names", "activatable_names"):
            # scrub.py: names outside the well-known set are ambient; seeing any
            # of them (an unfiltered bus) is the fact
            if k in d:
                add(
                    "dbus",
                    f"{bus}.{k}: ambient names visible",
                    "bool+",
                    bool(d.get(k + "_ambient")),
                )
        for name, res in (d.get("ping") or {}).items():
            add("dbus", f"{bus}.ping {name}", "bool+", res == "OK")

    # filesystem
    fs = report.get("filesystem") or {}
    for path, p in (fs.get("paths") or {}).items():
        np = n.s(path)
        if "<PROBE_DIR>" in np:
            continue
        add("filesystem", f"{np} exists", "bool+", p.get("exists"))
        if not p.get("exists"):
            defaults.append(f"filesystem:{np} ")
            continue
        add("filesystem", f"{np} readable", "bool+", p.get("readable"))
        add("filesystem", f"{np} writable", "bool+", p.get("writable"), p.get("dev"))
        add("filesystem", f"{np} type", "neutral", p.get("type"))
        if "entries" in p:
            # run-flatpak.sh's --filesystem=DIR makes flatpak create DIR's
            # parent directories inside the sandbox: drop those entries
            ents = [
                e
                for e in p["entries"]
                if e != "<probe-dir-ancestor>" and not n.is_probe_ancestor(path, e)
            ]
            ents = [n.s(e) for e in ents]
            if path.rstrip("/").endswith("/.flatpak"):
                ents = [re.sub(r"^\d+", "<INSTANCE>", e) for e in ents]
            add(
                "filesystem",
                f"{np} entries",
                "set+",
                sorted(e for e in ents if "<PROBE_DIR>" not in e),
            )
        if "entries" in p or "entries_ambient" in p:
            # scrub.py: names outside the allowlist are ambient host state;
            # only "something ambient is listable here" is a fact
            add(
                "filesystem",
                f"{np} ambient entries visible",
                "bool+",
                bool(p.get("entries_ambient")),
            )
        if "entries_count" in p:
            # only used when one side has no full listing (> 200 entries)
            add("filesystem", f"{np} entries_count", "num+", p["entries_count"])
    mounts, agg = {}, {"ambient": [], "store": []}
    in_order = []  # for writable_above
    if fs.get("mounts") is not None:
        defaults.append("mounts:")  # not in the table: see writable_above
    for m in fs.get("mounts") or []:
        mp = n.s(m.get("mountpoint"))
        if "<PROBE_DIR>" in mp:
            continue
        if mp.startswith("<ambient"):
            agg["ambient"].append(m)  # scrub.py: a host mount outside the allowlist
        elif mp.startswith("/nix/store/") and not mp.startswith("/nix/store/HASH-flatnix-probe"):
            agg["store"].append(m)  # compared via "/nix/store entries_count"
        else:
            mounts[mp] = m
            in_order.append((mp, {**m, "root": n.s(m.get("root"))}))
    add("mounts", "mountpoints", "neutral", sorted(mounts))
    for mp, m in mounts.items():
        add("mounts", f"{mp} writable", "bool+", not m.get("ro"), m.get("dev"))
    if fs.get("mounts") is not None:
        add("mounts", "ambient host mounts", "neutral", len(agg["ambient"]))
        add(
            "mounts",
            "ambient host mounts: any writable",
            "bool+",
            any(not m.get("ro") for m in agg["ambient"]),
        )
        add("mounts", "/nix/store/* mounts", "neutral", len(agg["store"]))
        add(
            "mounts",
            "/nix/store/* mounts: any writable",
            "bool+",
            any(not m.get("ro") for m in agg["store"]),
        )

    # per-section coverage: losing a whole section must not look neutral
    for sect in (
        "identity",
        "namespaces",
        "security",
        "syscalls",
        "env",
        "network",
        "sockets",
        "dbus",
        "filesystem",
    ):
        add(
            "coverage", sect, "bool-", isinstance(report.get(sect), dict) and bool(report.get(sect))
        )
    add("coverage", "mounts", "bool-", fs.get("mounts") is not None)
    return f, defaults, in_order


def first_not_none(*vals):
    for v in vals:
        if v is not None:
            return v
    return None


def classify(kind, a, b):
    """Return 'more', 'less' or 'neutral' for B relative to A."""
    if kind == "neutral":
        return "neutral"
    if kind in ("bool+", "bool-"):
        if a is None or b is None:
            return "neutral"
        more = (b and not a) if kind == "bool+" else (a and not b)
        return "more" if more else "less"
    if kind in ("num+", "num-"):
        try:
            a, b = float(a), float(b)
        except (TypeError, ValueError):
            return "neutral"
        if a == b:
            return "neutral"
        return "more" if (b > a) == (kind == "num+") else "less"
    if kind == "rank":
        ra = VERDICT_RANK.get(str(a).split(" ")[0], 1)
        rb = VERDICT_RANK.get(str(b).split(" ")[0], 1)
        return "neutral" if ra == rb else ("more" if rb > ra else "less")
    return "neutral"


def fmt(v, limit=12):
    if isinstance(v, list):
        if len(v) > limit:
            return "[" + ", ".join(map(str, v[:limit])) + f", ... (+{len(v) - limit})]"
        return "[" + ", ".join(map(str, v)) + "]"
    return json.dumps(v) if not isinstance(v, str) else v


def load_allow(path):
    with open(path, encoding="utf-8") as fh:
        rules = json.load(fh)["rules"]
    for r in rules:
        if not (r.get("category") and r.get("item") and r.get("why")):
            raise SystemExit(f"{path}: every rule needs category, item and why: {r}")
        r["_item"] = re.compile(r["item"])
        r["_change"] = re.compile(r["change"]) if "change" in r else None
    return rules


def added_members(change):
    """The members of a set+ change `+ [a, b]`; None if cut short or not one."""
    if not (change.startswith("+ [") and change.endswith("]")) or "... (+" in change:
        return None
    inner = change[3:-1]
    return inner.split(", ") if inner else []


def explained(rule, cat, item, change):
    if rule["category"] != cat or not rule["_item"].fullmatch(item):
        return False
    if rule.get("_change") is not None and not rule["_change"].fullmatch(change):
        return False
    if "members" not in rule:
        return True
    got = added_members(change)
    return got is not None and set(got) <= set(rule["members"])


def apply_allow(d, rules):
    """Move the MORE PERMISSIVE lines a rule explains to d["explained"]."""
    keep, out = [], []
    for c, i, x in d["more"]:
        r = next((r for r in rules if explained(r, c, i, x)), None)
        if r is None:
            keep.append((c, i, x))
        else:
            out.append((c, i, f"{x}  ({r['why']})"))
    d["more"], d["explained"] = keep, out
    return d


def host_devs(report):
    """Device numbers of every filesystem visible on the host. A masked host
    baseline (run-host.sh inside controlled-env.sh) has a throwaway tmpfs on
    /tmp whose device number the kernel reuses for later sandboxes' tmpfs
    mounts; it is not a host filesystem."""
    masked = "(masked)" in ((report.get("meta") or {}).get("label") or "")
    devs = {
        m.get("dev")
        for m in (report.get("filesystem") or {}).get("mounts") or []
        if not (masked and m.get("mountpoint") == "/tmp")
    }
    devs |= {
        p.get("dev")
        for k, p in ((report.get("filesystem") or {}).get("paths") or {}).items()
        if not (masked and k == "/tmp")
    }
    devs.discard(None)
    return devs


def mount_fstypes(report):
    return {
        m.get("dev"): m.get("fstype") for m in (report.get("filesystem") or {}).get("mounts") or []
    }


def default_for(defaults, key, kind):
    if kind in NOTHING and any(key.startswith(p) for p in defaults):
        return NOTHING[kind]
    return None


def writable_above(mounts, mp, m):
    """Whether m, a mount on mp in the other report, is a directory that is
    writable here too, through a mount above mp. flatnix mounts the parents of
    a covered directory on themselves, Flatpak has only `/home`."""
    above = [(p, x) for p, x in mounts if mp.startswith(p.rstrip("/") + "/")]
    if not above:
        return False
    p, x = above[-1]  # a later mount hides what was mounted before
    root = (x.get("root") or "").rstrip("/") + mp[len(p.rstrip("/")) :]
    same = (x.get("dev"), x.get("fstype"), root) == (m.get("dev"), m.get("fstype"), m.get("root"))
    return same and not x.get("ro")


def diff(fa, fb, hostdevs=None, fstypes_b=None):
    """hostdevs: device ids that exist on the host (from --host report). A
    path that became writable on a device the host does not have is a
    sandbox-private tmpfs (e.g. Flatpak's / or /tmp) and is not counted as a
    permission increase."""
    (fa, da, ma), (fb, db, mb) = fa, fb
    out = {"more": [], "less": [], "neutral": []}
    for key in sorted(set(fa) | set(fb)):
        ea, eb = fa.get(key), fb.get(key)
        cat, kind = (ea or eb)[0], (ea or eb)[1]
        name = key.split(":", 1)[1]
        va = ea[2] if ea else default_for(da, key, kind)
        vb = eb[2] if eb else default_for(db, key, kind)
        if cat == "mounts" and kind == "bool+" and name.startswith("/"):
            mp = name.removesuffix(" writable")
            if ea is None and eb[2]:
                va = writable_above(ma, mp, dict(mb).get(mp, {})) or va
            elif eb is None and ea[2]:
                vb = writable_above(mb, mp, dict(ma).get(mp, {})) or vb
        if va == vb:
            continue
        if cat == "filesystem":
            path, _, attr = name.rpartition(" ")
            if (
                attr in ("readable", "entries", "entries_count", "type")
                and (ea is None or eb is None)
                and (
                    fa.get(f"filesystem:{path} exists", (0, 0, True))[2] is False
                    or fb.get(f"filesystem:{path} exists", (0, 0, True))[2] is False
                )
            ):
                continue  # path missing on one side: "exists" already says it all
            has_list = (f"filesystem:{path} entries" in fa, f"filesystem:{path} entries" in fb)
            if attr == "entries_count" and all(has_list):
                continue  # both listed in full: compared by name instead
            if attr == "entries" and not all(has_list):
                continue  # one side too large to list: compared by entries_count
        if cat == "coverage":
            if va and not vb:
                out["more"].append((cat, name, "section present in A, missing in B: cannot verify"))
            elif vb and not va:
                out["neutral"].append((cat, name, "section missing in A, present in B"))
            continue
        if vb is None and kind != "neutral":
            # known in A, unknown in B: B cannot be shown to be as tight as A
            out["more"].append((cat, name, f"{fmt(va)} -> (missing): cannot verify"))
            continue
        if kind == "set+":
            sa, sb = set(va or []), set(vb or [])
            added, removed = sorted(sb - sa), sorted(sa - sb)
            if added:
                out["more"].append((cat, name, f"+ {fmt(added)}"))
            if removed:
                out["less"].append((cat, name, f"- {fmt(removed)}"))
            continue
        if va is None or vb is None:
            # only known in B (A lacked the data): nothing to hold B against
            out["neutral"].append((cat, name, f"{fmt(va)} -> {fmt(vb)}"))
            continue
        verdict = classify(kind, va, vb)
        note = ""
        dev = eb[3] if eb else None
        if verdict == "more" and name.endswith(" writable") and dev:
            if hostdevs is not None:
                if dev not in hostdevs:
                    verdict, note = "neutral", f"  (sandbox-private fs {dev}, not on host)"
                else:
                    note = f"  (host filesystem {dev})"
            elif (fstypes_b or {}).get(dev) == "tmpfs":
                note = "  (tmpfs: may be sandbox-private; pass --host to decide)"
        out[verdict].append((cat, name, f"{fmt(va)} -> {fmt(vb)}{note}"))
    return out


def collapse(v):
    if isinstance(v, dict):
        return {collapse(k): collapse(x) for k, x in v.items()}
    if isinstance(v, list):
        return [collapse(x) for x in v]
    if isinstance(v, str):
        return PLACEHOLDER_RE.sub(lambda m: f"<{m.group(1)}>", v)
    return v


def harmonise_scrubbing(ra, rb):
    """Run every report that is not scrubbed yet through scrub.py (this
    machine's user/host, the app IDs of both reports as subjects), then
    collapse numbered placeholders in both. Ambient host state is thereby
    reduced to the same allowlists and counts on both sides, and placeholder
    numbering does not show up as differences."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import scrub

    sc = scrub.default_scrubber(subjects=scrub.subjects_of([ra, rb]))
    sc.prepare([ra, rb])
    if not (ra.get("meta") or {}).get("scrubbed"):
        ra = sc.report(ra)
    if not (rb.get("meta") or {}).get("scrubbed"):
        rb = sc.report(rb)
    return collapse(ra), collapse(rb)


def main():
    ap = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    ap.add_argument("a", help="baseline report (e.g. real flatpak)")
    ap.add_argument("b", help="report under test (e.g. flatnix)")
    ap.add_argument(
        "--verbose",
        "-v",
        action="store_true",
        help="list neutral env/mount/fs-type changes individually",
    )
    ap.add_argument("--json", action="store_true", help="machine readable output")
    ap.add_argument(
        "--host",
        metavar="HOST.json",
        help="probe report taken on the host (run-host.sh) at the same boot; "
        "used to tell sandbox-private tmpfs writes from host filesystem writes",
    )
    ap.add_argument(
        "--raw",
        action="store_true",
        help="do not scrub/normalise ambient host state first "
        "(debugging only: ambient differences then show up as MORE/LESS)",
    )
    ap.add_argument(
        "--fail-on-more-permissive",
        action="store_true",
        help="exit 1 if B is more permissive anywhere",
    )
    ap.add_argument(
        "--allow",
        metavar="RULES.json",
        action="append",
        default=[],
        help="rules for MORE PERMISSIVE lines that are explained (parity-allow.json); "
        "they are listed as EXPLAINED and do not fail --fail-on-more-permissive",
    )
    args = ap.parse_args()

    def load(p):
        with open(p, encoding="utf-8", errors="replace") as fh:
            return json.load(fh)

    ra, rb = load(args.a), load(args.b)
    if not args.raw:
        ra, rb = harmonise_scrubbing(ra, rb)
    hd = host_devs(load(args.host)) if args.host else None
    d = diff(facts(ra), facts(rb), hd, mount_fstypes(rb))
    if args.allow:
        d = apply_allow(d, [r for p in args.allow for r in load_allow(p)])
    if args.json:
        json.dump(
            {k: [dict(category=c, item=i, change=x) for c, i, x in v] for k, v in d.items()},
            sys.stdout,
            indent=1,
        )
        print()
    else:
        la = (ra.get("meta") or {}).get("label") or args.a
        lb = (rb.get("meta") or {}).get("label") or args.b
        print(f"A = {la}\nB = {lb}\n(changes read as: how B differs from A)\n")
        titles = {
            "more": "MORE PERMISSIVE in B",
            "explained": "MORE PERMISSIVE in B, EXPLAINED (--allow)",
            "less": "LESS PERMISSIVE in B",
            "neutral": "NEUTRAL",
        }
        for k in ("more", "explained", "less", "neutral"):
            if k not in d:
                continue
            items = d[k]
            print(f"=== {titles[k]} ({len(items)})")
            if k == "neutral" and not args.verbose:
                by = {}
                for c, i, x in items:
                    by.setdefault(c, []).append((i, x))
                for c, lst in sorted(by.items()):
                    interesting = [
                        t
                        for t in lst
                        if not t[0].startswith("value.") and not t[0].endswith(" type")
                    ]
                    for i, x in interesting[:15]:
                        print(f"  [{c}] {i}: {x}")
                    hidden = len(lst) - min(len(interesting), 15)
                    if hidden:
                        print(f"  [{c}] ... {hidden} more (use --verbose)")
            else:
                for c, i, x in items:
                    print(f"  [{c}] {i}: {x}")
            print()
    if args.fail_on_more_permissive and d["more"]:
        sys.exit(1)


if __name__ == "__main__":
    main()
