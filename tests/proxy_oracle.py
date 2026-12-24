# SPDX-License-Identifier: GPL-3.0-or-later
#
# The `proxy-flatpak-oracle` flake check: the Flatpak half of
# `proxy-parity` (tests/proxy_parity.py flatpak_args, a port of Flatpak's
# flatpak-run-dbus.c) must give the xdg-dbus-proxy rules that the real
# `flatpak run` of nixpkgs gives, for the same app metadata.
#
# proxy-parity compares flatnix with that port, so a port that drifted from
# Flatpak (an upstream change, or a mistake in the port) would make both
# sides agree on something Flatpak does not do. This check runs nixpkgs'
# flatpak on synthetic apps in a throwaway user installation, with
# FLATPAK_BWRAP pointing at a fake bwrap (tests/proxy-oracle.nix):
#
#   - the fake started for the proxy saves the proxy's argv (its --args=FD
#     file) and writes the sync byte, so flatpak goes on to start the app;
#   - the fake started for the app saves where the session, system and
#     accessibility bus sockets are bound from, which tells an unfiltered
#     bus (the host's socket) from a proxied one and from none.
#
# The apps: every entry of FIXTURES (edge cases the Flathub database has
# no example of, such as accessibility-bus policies and `none`), every
# database app with a bus socket, a system-bus policy, or a wildcard
# own/talk, and a fixed sample of the rest. Only the inputs of the proxy
# rules go into the metadata: [Context] sockets and the session and system
# bus-policy groups. Flatpak (1.18 and its main branch alike) writes an
# [Accessibility Bus Policy] group but never reads it back from metadata or
# overrides: an accessibility-bus name reaches the proxy only from
# `flatpak run --a11y-own-name`, so that is how the a11y cases pass theirs
# (`runArgs`), and the Flathub database has none.
#
# Self-test: mutations of the port (no implicit MPRIS own, an extra rule, a
# filtered bus reported as unfiltered, the system bus never proxied) must
# each be caught.
#
#   python3 -I -B tests/proxy_oracle.py apps --db <flathub-permissions.json>
#       --parity tests/proxy_parity.py --out <dir>
#   python3 -I -B tests/proxy_oracle.py compare --parity tests/proxy_parity.py
#       --apps <dir>/apps.json --captures <dir> [--flatpak-version V]

import argparse
import importlib.util
import json
import os
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

# Placeholders the check exports to flatpak; flatpak never connects to the
# system and accessibility addresses (the fake bwrap starts nothing).
SYSTEM_ADDR = "unix:path=/flatnix-oracle/system_bus_socket"
A11Y_ADDR = "unix:path=/flatnix-oracle/at-spi-bus"
# Where Flatpak binds each bus in the sandbox (flatpak-run-dbus.c).
SANDBOX_SOCKETS = {
    "session": "/run/flatpak/bus",
    "system": "/run/dbus/system_bus_socket",
    "a11y": "/run/flatpak/at-spi-bus",
}
POLICY_GROUPS = {
    "sessionBus": "Session Bus Policy",
    "systemBus": "System Bus Policy",
    "a11yBus": "Accessibility Bus Policy",
}
BUS_SOCKETS = ("session-bus", "system-bus")
# A rule that only the runtime's metadata grants: Flatpak must not give it
# to the app (flatpak_app_compute_permissions resets the runtime's
# permissions, which flatpak_args relies on).
RUNTIME_ONLY = {"sessionBus": {"org.flatnix.RuntimeOnly": "talk"}}

FIXTURES = {
    "org.flatnix.oracle.Plain": {},
    "org.flatnix.oracle.Policies": {
        "sessionBus": {
            "org.freedesktop.Notifications": "talk",
            "org.example.Owned": "own",
            "org.example.Seen": "see",
            "org.example.Never": "none",
            "org.example.Wild.*": "talk",
        },
    },
    "org.flatnix.oracle.SystemPolicy": {
        "systemBus": {"org.freedesktop.UPower": "talk", "org.example.SysOwn": "own"},
    },
    "org.flatnix.oracle.SystemNone": {"systemBus": {"org.example.Nothing": "none"}},
    "org.flatnix.oracle.A11y": {
        "a11yBus": {"org.example.A11yOwn": "own", "org.example.A11yTree.*": "own"},
    },
    "org.flatnix.oracle.SessionSocket": {
        "context": {"sockets": ["session-bus"]},
        "sessionBus": {"org.example.Ignored": "talk"},
    },
    "org.flatnix.oracle.SystemSocket": {
        "context": {"sockets": ["system-bus"]},
        "systemBus": {"org.example.Ignored": "talk"},
    },
    "org.flatnix.oracle.BothSockets": {"context": {"sockets": ["session-bus", "system-bus"]}},
}
SAMPLE = 40


def load_parity(path):
    spec = importlib.util.spec_from_file_location("proxy_parity", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def interesting(entry):
    socks = set((entry.get("context") or {}).get("sockets") or [])
    if socks & set(BUS_SOCKETS) or entry.get("systemBus"):
        return True
    return any("*" in n for n in (entry.get("sessionBus") or {}))


def select(db):
    """{app ID: entry}: the fixtures, the database apps that exercise a
    branch of Flatpak's code, and every len/SAMPLE-th of the others."""
    picked = {a: dict(e) for a, e in FIXTURES.items()}
    rest = []
    for app_id in sorted(db):
        if interesting(db[app_id]):
            picked[app_id] = db[app_id]
        else:
            rest.append(app_id)
    for app_id in rest[:: max(1, len(rest) // SAMPLE)]:
        picked[app_id] = db[app_id]
    return picked


def metadata(app_id, entry, runtime_ref, kind="Application"):
    lines = [f"[{kind}]", f"name={app_id}", f"runtime={runtime_ref}", f"sdk={runtime_ref}"]
    if kind == "Application":
        lines.append("command=true")
    socks = [s for s in (entry.get("context") or {}).get("sockets") or [] if s in BUS_SOCKETS]
    if socks:
        lines += ["", "[Context]", "sockets=" + "".join(s + ";" for s in socks)]
    for key, group in POLICY_GROUPS.items():
        if key == "a11yBus":
            continue  # never read by Flatpak (see the top of this file)
        pol = entry.get(key) or {}
        if pol:
            lines += ["", f"[{group}]"] + [f"{n}={p}" for n, p in pol.items()]
    return "\n".join(lines) + "\n"


def cmd_apps(args):
    parity = load_parity(args.parity)
    with open(args.db, encoding="utf-8") as f:
        db = json.load(f)
    picked = {
        a: parity.ref_entry_for_arch(e, args.arch) if e.get("archOverrides") else e
        for a, e in select(db).items()
    }
    for app_id, entry in picked.items():
        a11y = entry.get("a11yBus") or {}
        if any(p != "own" for p in a11y.values()):
            raise SystemExit(f"{app_id}: Flatpak takes only own policies of the a11y bus")
        if a11y:
            entry["runArgs"] = [f"--a11y-own-name={n}" for n in sorted(a11y)]
    os.makedirs(args.out, exist_ok=True)
    rt = os.path.join(args.out, "runtime")
    os.makedirs(os.path.join(rt, "files"), exist_ok=True)
    os.makedirs(os.path.join(rt, "usr"), exist_ok=True)
    with open(os.path.join(rt, "metadata"), "w", encoding="utf-8") as f:
        f.write(metadata(args.runtime_id, RUNTIME_ONLY, args.runtime_ref, kind="Runtime"))
    for app_id, entry in picked.items():
        d = os.path.join(args.out, "apps", app_id)
        os.makedirs(os.path.join(d, "files"), exist_ok=True)
        os.makedirs(os.path.join(d, "export"), exist_ok=True)
        with open(os.path.join(d, "metadata"), "w", encoding="utf-8") as f:
            f.write(metadata(app_id, entry, args.runtime_ref))
    with open(os.path.join(args.out, "apps.json"), "w", encoding="utf-8") as f:
        json.dump(picked, f, indent=1, sort_keys=True)
    print(len(picked))
    return 0


def split_proxy(argv, session_addr):
    """The proxy's argv (after --fd=) -> {bus: rules}, by bus address."""
    by_addr = {session_addr: "session", SYSTEM_ADDR: "system", A11Y_ADDR: "a11y"}
    out, cur, j = {}, None, 0
    while j < len(argv):
        a = argv[j]
        if a in by_addr:
            cur = by_addr[a]
            out[cur] = []
            j += 2  # the address and the proxy socket
            continue
        if cur is None:
            raise ValueError(f"proxy argv does not start with a bus address: {argv}")
        out[cur].append(a)
        j += 1
    return out


def captured(capdir, app_id, session_socket):
    """{bus: rules | "unfiltered" | None} from the fake bwrap's files, or
    an error string."""
    try:
        with open(os.path.join(capdir, app_id, "app.json"), encoding="utf-8") as f:
            binds = json.load(f)
    except FileNotFoundError:
        try:
            with open(os.path.join(capdir, app_id, "run.log"), encoding="utf-8") as f:
                log = f.read().strip()[-600:]
        except FileNotFoundError:
            log = "(not run)"
        return f"flatpak run did not reach the app's bwrap: {log}"
    proxy = {}
    p = os.path.join(capdir, app_id, "proxy.json")
    if os.path.exists(p):
        with open(p, encoding="utf-8") as f:
            proxy = split_proxy(json.load(f), "unix:path=" + session_socket)
    host = {"session": session_socket, "system": SYSTEM_ADDR.removeprefix("unix:path=")}
    out = {}
    for bus, dest in SANDBOX_SOCKETS.items():
        src = binds.get(dest)
        if src is None:
            if bus in proxy:
                return f"{bus} bus proxied but not bound in the sandbox"
            out[bus] = None
        elif src == host.get(bus):
            if bus in proxy:
                return f"{bus} bus both proxied and bound from the host"
            out[bus] = "unfiltered"
        elif bus in proxy:
            out[bus] = proxy[bus]
        else:
            return f"{bus} bus bound from {src}, which is neither the host's nor a proxy's"
    return out


POLICY_PREFIXES = ("--own=", "--talk=", "--see=")


def normal(rules):
    """Flatpak adds a context's policies in hash-table order: sort each run
    of consecutive policy rules, keep the order of everything else."""
    if not isinstance(rules, list):
        return rules
    out, run = [], []
    for r in rules + [None]:
        if r is not None and r.startswith(POLICY_PREFIXES):
            run.append(r)
            continue
        out += sorted(run)
        run = []
        if r is not None:
            out.append(r)
    return out


def differences(ref, got):
    diffs = []
    for bus in SANDBOX_SOCKETS:
        a, b = normal(ref.get(bus)), normal(got.get(bus))
        if a != b:
            if isinstance(a, list) and isinstance(b, list):
                only_ref = [r for r in a if r not in b]
                only_got = [r for r in b if r not in a]
                detail = f"port only: {only_ref}; flatpak only: {only_got}"
                if not only_ref and not only_got:
                    detail = f"order: port {a} flatpak {b}"
            else:
                detail = f"port: {a!r}; flatpak: {b!r}"
            diffs.append((bus, detail))
    return diffs


def mutations(parity):
    def no_mpris(e, a):
        r = parity.flatpak_args(e, a)
        if isinstance(r["session"], list):
            r["session"] = [x for x in r["session"] if "org.mpris" not in x]
        return r

    def extra_rule(e, a):
        r = parity.flatpak_args(e, a)
        if isinstance(r["session"], list):
            r["session"] = r["session"] + ["--talk=org.flatnix.Extra"]
        return r

    def filtered_as_unfiltered(e, a):
        r = parity.flatpak_args(e, a)
        if isinstance(r["session"], list):
            r["session"] = "unfiltered"
        return r

    def a11y_dropped(e, a):
        r = parity.flatpak_args(e, a)
        r["a11y"] = [x for x in r["a11y"] if not x.startswith("--own=")]
        return r

    def system_never(e, a):
        r = parity.flatpak_args(e, a)
        if isinstance(r["system"], list):
            r["system"] = None
        return r

    return {
        "no-mpris-own": no_mpris,
        "extra-rule": extra_rule,
        "filtered-as-unfiltered": filtered_as_unfiltered,
        "system-never-proxied": system_never,
        "a11y-policy-dropped": a11y_dropped,
    }


def cmd_compare(args):
    parity = load_parity(args.parity)
    with open(args.apps, encoding="utf-8") as f:
        apps = json.load(f)
    fails, results = [], {}
    for app_id in sorted(apps):
        got = captured(args.captures, app_id, args.session_socket)
        if isinstance(got, str):
            fails.append(f"{app_id}: {got}")
            continue
        results[app_id] = got
        for bus, detail in differences(parity.flatpak_args(apps[app_id], app_id), got):
            fails.append(f"{app_id} {bus} bus: {detail}")
    kinds = {b: sum(1 for r in results.values() if isinstance(r[b], list)) for b in SANDBOX_SOCKETS}
    unf = {b: sum(1 for r in results.values() if r[b] == "unfiltered") for b in SANDBOX_SOCKETS}
    print(
        f"# {len(results)}/{len(apps)} apps captured from flatpak {args.flatpak_version}: "
        f"proxied {kinds}, unfiltered {unf}"
    )
    # every branch of Flatpak's code was reached, or the comparison proves
    # less than it claims
    for what, n in (
        ("a proxied session bus", kinds["session"]),
        ("an unfiltered session bus", unf["session"]),
        ("a proxied system bus", kinds["system"]),
        ("an unfiltered system bus", unf["system"]),
        ("no system bus", sum(1 for r in results.values() if r["system"] is None)),
        ("a proxied accessibility bus", kinds["a11y"]),
    ):
        if n == 0:
            fails.append(f"coverage: no app got {what}")
    if any(
        "RuntimeOnly" in " ".join(r["session"])
        for r in results.values()
        if isinstance(r["session"], list)
    ):
        fails.append("the runtime's own bus policy reached an app")
    for name, mut in mutations(parity).items():
        changed = caught = 0
        for app_id, got in results.items():
            m = mut(apps[app_id], app_id)
            if m == parity.flatpak_args(apps[app_id], app_id):
                continue
            changed += 1
            caught += bool(differences(m, got))
        print(f"# self-test {name}: caught in {caught}/{changed} apps it changes")
        if changed == 0 or caught < changed:
            fails.append(f"self-test: mutation {name} caught in {caught}/{changed} apps")
    for f in fails:
        print("FAIL", f)
    print(f"# {len(fails)} failures")
    return 1 if fails else 0


def cmd_run(args):
    """`flatpak run` of every app, each with a fake bwrap of its own (so
    that the runs can overlap), its captures in <captures>/<app ID>/."""
    with open(args.apps, encoding="utf-8") as f:
        entries = json.load(f)
    apps = sorted(entries)
    runs = {a: e["runArgs"] for a, e in entries.items() if e.get("runArgs")}
    with open(args.fake, encoding="utf-8") as f:
        fake = f"#!{sys.executable} -IB\n" + f.read()

    def one(app_id):
        d = os.path.join(os.path.abspath(args.captures), app_id)
        os.makedirs(os.path.join(d, "fake"), exist_ok=True)
        bwrap = os.path.join(d, "fake", "bwrap")
        with open(bwrap, "w", encoding="utf-8") as f:
            f.write(fake)
        os.chmod(bwrap, 0o755)
        with open(os.path.join(d, "fake", "target"), "w", encoding="utf-8") as f:
            f.write(d + "\n")
        env = dict(os.environ, FLATPAK_BWRAP=bwrap)
        t0 = time.monotonic()
        try:
            p = subprocess.run(
                [args.flatpak, "run", "--command=true", *runs.get(app_id, []), app_id],
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
                check=False,
            )
            out = f"exit {p.returncode}\n{p.stdout}{p.stderr}"
        except subprocess.TimeoutExpired:
            out = "timed out after 120 s"
        with open(os.path.join(d, "run.log"), "w", encoding="utf-8") as f:
            f.write(out)
        return time.monotonic() - t0

    t0 = time.monotonic()
    with ThreadPoolExecutor(max_workers=args.jobs) as ex:
        times = list(ex.map(one, apps))
    print(f"# {len(apps)} flatpak runs in {time.monotonic() - t0:.0f}s (slowest {max(times):.1f}s)")
    return 0


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    a = sub.add_parser("apps")
    a.add_argument("--db", required=True)
    a.add_argument("--parity", required=True)
    a.add_argument("--out", required=True)
    a.add_argument("--arch", required=True)
    a.add_argument("--runtime-id", required=True)
    a.add_argument("--runtime-ref", required=True)
    r = sub.add_parser("run")
    r.add_argument("--apps", required=True)
    r.add_argument("--captures", required=True)
    r.add_argument("--fake", required=True, help="tests/proxy_oracle_bwrap.py")
    r.add_argument("--flatpak", default="flatpak")
    r.add_argument("--jobs", type=int, default=8)
    c = sub.add_parser("compare")
    c.add_argument("--parity", required=True)
    c.add_argument("--apps", required=True)
    c.add_argument("--captures", required=True)
    c.add_argument("--session-socket", required=True)
    c.add_argument("--flatpak-version", default="?")
    args = ap.parse_args()
    return {"apps": cmd_apps, "run": cmd_run, "compare": cmd_compare}[args.cmd](args)


if __name__ == "__main__":
    sys.exit(main())
