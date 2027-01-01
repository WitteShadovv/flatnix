# SPDX-License-Identifier: GPL-3.0-or-later
#
# Checks one built flatnix wrapper against the contract and a set of
# per-test expectations.
#   python3 -I -B check_wrapper.py <lib/mkprofile> <profile.schema.json> <case.json>
#
# case.json: { name, wrapper: {out: path, ...}, original: {out: path, ...},
#              launcher, forbiddenInClosure: [...], expect: {...} }

import json
import os
import re
import subprocess
import sys

sys.path.insert(0, sys.argv[1])
import jsonschema
from flatnix_mkprofile.cli import check_profile
from flatnix_mkprofile.keyfile import KeyFile
from flatnix_mkprofile.store import store_refs
from flatnix_mkprofile.units import EXEC_KEYS, unit_commands
from flatnix_mkprofile.wrap import MANIFEST_REL

with open(sys.argv[2]) as f:
    SCHEMA = json.load(f)
with open(sys.argv[3]) as f:
    CASE = json.load(f)

ERRORS = []
# Independent of the implementation's own lists (wrap.py).
UNIT_DIRS = ("lib/systemd/user", "share/systemd/user", "etc/xdg/systemd/user")
HOST_LOADED = (
    "share/fish",
    "share/bash-completion",
    "share/zsh",
    "etc/profile.d",
    "etc/xdg/plasma-workspace/env",
    "lib/gtk-3.0",
    "lib/gtk-4.0",
    "lib/gio/modules",
    "lib/gstreamer-1.0",
    "lib/qt-*",
    "share/p11-kit/modules",
    "share/gnome-shell/extensions",
    "libexec",
)

# What a sandboxed group exports in etc/ and share/ (security-tradeoffs.md
# 6.8), the wrapper's own profiles included.
EXPORTED = tuple(
    t + "/"
    for t in (
        "etc/xdg/autostart",
        "etc/xdg/systemd/user",
        "share/applications",
        "share/icons",
        "share/pixmaps",
        "share/dbus-1/services",
        "share/mime/packages",
        "share/metainfo",
        "share/appdata",
        "share/gnome-shell/search-providers",
        "share/krunner/dbusplugins",
        "share/systemd/user",
        "share/kio/servicemenus",
        "share/kservices5",
        "share/kservices6/ServiceMenus",
        "share/file-manager/actions",
        "share/contractor",
        "share/kglobalaccel",
        "share/man",
        "share/flatnix",
    )
)


def _files_below(base, tops):
    """Every file below base/<top>, through links to directories, but not
    into a directory that is one above it (a link loop)."""
    stack = [(os.path.join(base, t), ()) for t in tops]
    while stack:
        d, above = stack.pop()
        rp = os.path.realpath(d)
        if rp in above or not os.path.isdir(d):
            continue
        try:
            names = os.listdir(d)
        except OSError:
            continue
        for n in names:
            p = os.path.join(d, n)
            if os.path.isdir(p):
                stack.append((p, above + (rp,)))
            elif os.path.lexists(p):
                yield p


def _glob_prefix(base, pre):
    d, _, stem = pre.rpartition("/")
    try:
        return [d + "/" + n for n in os.listdir(os.path.join(base, d)) if n.startswith(stem)]
    except OSError:
        return []


def err(msg):
    ERRORS.append(msg)


def store_root(p):
    if not p.startswith("/nix/store/"):
        return None
    return "/nix/store/" + p[len("/nix/store/") :].split("/", 1)[0]


# a store path as a program names it (a makeWrapper script's exec target,
# the string a makeBinaryWrapper ELF carries)
STORE_PATH_IN = re.compile(rb"/nix/store/[0-9a-df-np-sv-z]{32}-[A-Za-z0-9+._?=/-]*")
# wrappers are small; larger programs are not scanned
NAMED_PATHS_SCAN_MAX = 1 << 20


def unreachable_named_paths(prog, closure, links):
    """Store paths `prog` names whose target is not in the sandbox: the
    realpath is outside `closure` and is not one of the paths the launcher
    links (fhs.launcherInits). A wrapper whose exec target is such a path
    fails with status 127 (`bin/.<name>-wrapped` of a wrapped FHS
    launcher)."""
    try:
        if os.path.getsize(prog) > NAMED_PATHS_SCAN_MAX:
            return []
        with open(prog, "rb") as f:
            data = f.read()
    except OSError:
        return []
    bad = []
    for m in sorted(set(STORE_PATH_IN.findall(data))):
        p = m.decode().rstrip("/")
        if not os.path.lexists(p):
            continue
        real = os.path.realpath(p)
        if real not in links and store_root(real) not in closure:
            bad.append(f"{p} -> {real}")
    return bad


name = CASE["name"]
W = CASE["wrapper"]
ORIG = CASE["original"]
E = CASE.get("expect", {})
launcher = CASE["launcher"]

# --- outputs -----------------------------------------------------------------
# Outputs the wrapper does not build are inert mirrors (wrapPackage.nix
# inertOutput): only links into the original's documentation, header,
# build-metadata and debug trees.
INERT_TREES = {
    "share/man",
    "share/info",
    "share/doc",
    "share/gtk-doc",
    "share/devhelp",
    "share/licenses",
    "include",
    "lib/pkgconfig",
    "share/pkgconfig",
    "lib/cmake",
    "share/aclocal",
    "lib/debug",
}
for o, path in W.items():
    if o in E.get("inertOutputs", []):
        if path == ORIG[o]:
            err(f"output {o} is the original {ORIG[o]}, not an inert mirror")
            continue
        for dirpath, dirnames, filenames in os.walk(path):
            for f in dirnames + filenames:
                p = os.path.join(dirpath, f)
                rel = os.path.relpath(p, path)
                if os.path.islink(p):
                    if rel not in INERT_TREES or os.readlink(p) != os.path.join(ORIG[o], rel):
                        err(f"output {o}: unexpected link {rel} -> {os.readlink(p)}")
                elif not any(t.startswith(rel + "/") for t in INERT_TREES):
                    err(f"output {o}: unexpected entry {rel}")

if E.get("decision") == "passthrough":
    for o, path in W.items():
        if os.path.islink(path) and os.readlink(path) == ORIG[o]:
            continue
        if E.get("propagatedRewrite"):
            continue
        err(f"passthrough output {o} is not a symlink to the original")
    if os.path.exists(os.path.join(W["out"], MANIFEST_REL)) and not os.path.islink(W["out"]):
        err("passthrough output has a manifest")
    out = W["out"]
else:
    out = W[E.get("primaryOutput", "out")]
    mpath = os.path.join(out, MANIFEST_REL)
    if os.path.lexists(os.path.join(out, "share/flatnix/manifest.json")) and not os.path.lexists(
        os.path.join(ORIG[E.get("primaryOutput", "out")], "share/flatnix/manifest.json")
    ):
        err("share/flatnix/manifest.json must not exist (collides in buildEnv)")
    if not os.path.isfile(mpath):
        err(f"no manifest at {mpath}")
        print("\n".join(ERRORS))
        sys.exit(1)
    with open(mpath) as f:
        M = json.load(f)
    if M["decision"] != "wrapped":
        err("manifest decision {}".format(M["decision"]))
    groups = {g["appId"]: g for g in M["groups"] if not g.get("passthrough")}
    if set(groups) != set(E.get("groups", {})):
        err("groups {} != expected {}".format(sorted(groups), sorted(E.get("groups", {}))))
    # groups left unsandboxed inside a wrapped package: {reason: [desktop ids]}
    pt = {}
    for g in M["groups"]:
        if g.get("passthrough"):
            pt.setdefault(g["passthrough"], []).extend(g["desktopFiles"])
    if "passthroughGroups" in E:
        want = {k: sorted(v) for k, v in E["passthroughGroups"].items()}
        if {k: sorted(v) for k, v in pt.items()} != want:
            err(f"passthrough groups {pt} != expected {want}")
        for g in M["groups"]:
            for d in g["desktopFiles"] if g.get("passthrough") else []:
                p = os.path.join(out, "share/applications", d)
                if os.path.realpath(p) != os.path.realpath(
                    os.path.join(ORIG["out"], "share/applications", d)
                ):
                    err(f"unsandboxed launcher entry {d} was rewritten")
    v = jsonschema.Draft202012Validator(SCHEMA)
    group_owner_roots = set()
    group_roots_by_app = {}
    profiles = {}
    for app_id, g in groups.items():
        if g.get("passthrough"):
            continue
        ppath = os.path.join(out, g["profile"])
        with open(ppath) as f:
            prof = json.load(f)
        profiles[app_id] = prof
        for e in v.iter_errors(prof):
            err(f"{app_id}: schema: {e.json_path}: {e.message}")
        for e in check_profile(ppath):
            err(f"{app_id}: check-profile: {e}")
        # the launcher's own reader: what the app's start runs through
        r = subprocess.run(
            [launcher, "--check-profile", ppath],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        if r.returncode != 0:
            err(f"{app_id}: flatnix-run --check-profile: {r.stdout.strip()}")
        if prof["appId"] != app_id:
            err("profile appId mismatch")
        if not prof["storeClosure"].startswith(out + "/"):
            err("storeClosure not inside the wrapper")
        with open(prof["storeClosure"]) as f:
            closure = set(f.read().split())
        for bad in CASE.get("forbiddenInClosure", []):
            if bad in closure:
                err(f"{app_id}: {bad} must not be in the closure (runs outside the sandbox)")
        for k in ("binSh", "usrBinEnv"):
            if store_root(prof["fhs"][k]) not in closure:
                err(f"fhs.{k} not in closure")
        for p in prof["command"]["path"]:
            if store_root(p) not in closure:
                err(f"path entry {p} not in closure")
        # every program the sandbox runs reaches what it names
        links = set((prof["fhs"].get("launcherInits") or {}).keys())
        for bname, prog in sorted(prof["command"]["binaries"].items()):
            if store_root(os.path.realpath(prog)) not in closure and prog not in links:
                err(f"{app_id}: binary {bname} ({prog}) resolves outside the closure")
            for b in unreachable_named_paths(prog, closure, links):
                err(f"{app_id}: binary {bname} names {b}, which is not in the sandbox")
        # the guard above is not a no-op: without the launcherInits links,
        # a wrapped FHS launcher names a path outside the sandbox
        if E["groups"][app_id].get("needsLauncherInits") and not any(
            unreachable_named_paths(prog, closure, set())
            for prog in prof["command"]["binaries"].values()
        ):
            err(f"{app_id}: no binary names a path that only fhs.launcherInits links")
        pkg = prof["match"]["package"]
        for p in pkg["outputs"].values():
            group_owner_roots.add(p)
        group_owner_roots.add(pkg["owner"])
        group_roots_by_app[app_id] = set(pkg["outputs"].values()) | {pkg["owner"]}
        # --- expectations per group
        ex = E["groups"][app_id]
        for k in ("method", "source"):
            if k in ex and prof["match"][k] != ex[k]:
                err("{}: match.{} = {}, expected {}".format(app_id, k, prof["match"][k], ex[k]))
        if "desktopFiles" in ex and prof["match"]["desktopFiles"] != ex["desktopFiles"]:
            err(
                "{}: desktopFiles {} != {}".format(
                    app_id, prof["match"]["desktopFiles"], ex["desktopFiles"]
                )
            )
        if "alias" in ex and prof["match"]["alias"] != ex["alias"]:
            err("{}: alias {} != {}".format(app_id, prof["match"]["alias"], ex["alias"]))
        if "layers" in ex and prof["match"]["layers"] != ex["layers"]:
            err("{}: layers {} != {}".format(app_id, prof["match"]["layers"], ex["layers"]))
        for k, val in ex.get("permissions", {}).items():
            if prof["permissions"][k] != val:
                err(
                    "{}: permissions.{} = {}, expected {}".format(
                        app_id, k, prof["permissions"][k], val
                    )
                )
        for k, val in ex.get("context", {}).items():
            got = prof["permissions"]["context"][k]
            if sorted(got) != sorted(val):
                err(f"{app_id}: context.{k} = {got}, expected {val}")
        # the manifest's x11 entry (docs/wayland-only.md 2.5, 2.6): a subset,
        # one level deep (detection)
        for k, val in ex.get("x11", {}).items():
            got = (g.get("x11") or {}).get(k)
            if isinstance(val, dict):
                got = {kk: (got or {}).get(kk) for kk in val} if isinstance(got, dict) else got
            if got != val:
                err(f"{app_id}: x11.{k} = {got}, expected {val}")
        # null in the expectation: absent
        for k, val in ex.get("options", {}).items():
            if prof["options"].get(k) != val:
                err(
                    "{}: options.{} = {}, expected {}".format(
                        app_id, k, prof["options"].get(k), val
                    )
                )
        if "dbusExported" in ex and sorted(g["dbusServices"]["exported"]) != sorted(
            ex["dbusExported"]
        ):
            err(
                "{}: exported services {} != {}".format(
                    app_id, g["dbusServices"]["exported"], ex["dbusExported"]
                )
            )
        if "dbusRemoved" in ex and sorted(g["dbusServices"]["removed"]) != sorted(
            ex["dbusRemoved"]
        ):
            err(
                "{}: removed services {} != {}".format(
                    app_id, g["dbusServices"]["removed"], ex["dbusRemoved"]
                )
            )
        if "units" in ex and sorted(g["systemdUnits"]) != sorted(ex["units"]):
            err("{}: units {} != {}".format(app_id, g["systemdUnits"], ex["units"]))
        if "bins" in ex and sorted(g["bins"]) != sorted(ex["bins"]):
            err("{}: bins {} != {}".format(app_id, g["bins"], ex["bins"]))
        for bad in ex.get("closureExcludes", []):
            if bad in closure:
                err(f"{app_id}: {bad} must not be in the group closure")
        if (
            "heuristicCandidates" in ex
            and prof["match"].get("heuristicCandidates") != ex["heuristicCandidates"]
        ):
            err(
                "{}: heuristicCandidates {} != {}".format(
                    app_id, prof["match"].get("heuristicCandidates"), ex["heuristicCandidates"]
                )
            )
        if "defaultCommand" in ex and prof["command"]["default"] != ex["defaultCommand"]:
            err(
                "{}: command.default {} != {}".format(
                    app_id, prof["command"]["default"], ex["defaultCommand"]
                )
            )
        if "extraArgs" in ex and prof["command"].get("extraArgs", []) != ex["extraArgs"]:
            err(
                "{}: command.extraArgs {} != {}".format(
                    app_id, prof["command"].get("extraArgs"), ex["extraArgs"]
                )
            )
        if "wrapper" in ex and prof["command"].get("wrapper", []) != ex["wrapper"]:
            err(
                "{}: command.wrapper {} != {}".format(
                    app_id, prof["command"].get("wrapper"), ex["wrapper"]
                )
            )
        if "innerSandbox" in ex and g.get("innerSandbox") != ex["innerSandbox"]:
            err(
                "{}: innerSandbox {} != {}".format(
                    app_id, g.get("innerSandbox"), ex["innerSandbox"]
                )
            )
        # manifest group fields of the engine detection (docs/spawn.md 6.5);
        # null in the expectation: absent
        for k in ("chromiumKind", "gecko", "userNamespaces", "userNamespacesWithheld", "ioUring"):
            if k in ex and g.get(k) != ex[k]:
                err(f"{app_id}: manifest {k} {g.get(k)} != {ex[k]}")
        for want in ex.get("closureIncludes", []):
            if want not in closure:
                err(f"{app_id}: {want} not in storeClosure")
        if (
            "innerSandboxDisabled" in ex
            and g.get("innerSandboxDisabled") != ex["innerSandboxDisabled"]
        ):
            err(
                "{}: innerSandboxDisabled {} != {}".format(
                    app_id, g.get("innerSandboxDisabled"), ex["innerSandboxDisabled"]
                )
            )
        # FHS mode (architecture.md 5.10): subset of the profile's fhs section,
        # number of <glibc>/etc entries, the manifest's fhs entry
        for k, val in ex.get("fhs", {}).items():
            if prof["fhs"].get(k) != val:
                err(f"{app_id}: fhs.{k} = {prof['fhs'].get(k)}, expected {val}")
        if "fhsGlibcEtc" in ex and len(prof["fhs"].get("glibcEtc", [])) != ex["fhsGlibcEtc"]:
            got = prof["fhs"].get("glibcEtc")
            err(f"{app_id}: fhs.glibcEtc {got}, expected {ex['fhsGlibcEtc']} entries")
        if "fhsCheck" in ex and (g.get("fhs") or {}).get("check") != ex["fhsCheck"]:
            err(f"{app_id}: manifest fhs {g.get('fhs')}, expected check={ex['fhsCheck']}")
        if (
            "fhsMultiarchFilter" in ex
            and (g.get("fhs") or {}).get("multiarchFilter") != ex["fhsMultiarchFilter"]
        ):
            err(
                f"{app_id}: manifest fhs {g.get('fhs')},"
                f" expected multiarchFilter={ex['fhsMultiarchFilter']}"
            )
        # the layers that turned the multiarch seccomp filter on (null: off;
        # docs/security-tradeoffs.md 1.3)
        if "multiarchFrom" in ex and (g.get("multiarch") or {}).get("from") != ex["multiarchFrom"]:
            err(
                f"{app_id}: manifest multiarch {g.get('multiarch')},"
                f" expected from={ex['multiarchFrom']}"
            )
        if "closureInfo" in ex:
            with open(ex["closureInfo"]) as f:
                want = set(f.read().split())
            if want != closure:
                err(
                    f"{app_id}: storeClosure != closureInfo of the expected roots"
                    f" (+{len(closure - want):d}/-{len(want - closure):d}):"
                    f" {sorted(closure ^ want)[:5]}"
                )
        if "compareExample" in ex:
            with open(ex["compareExample"]) as f:
                txt = f.read()
            for a, b in ex.get("compareReplace", {}).items():
                txt = txt.replace(a, b)
            exa = json.loads(txt)
            if ex.get("compareSortContext"):
                for d in (prof, exa):
                    for k, val in d["permissions"]["context"].items():
                        d["permissions"]["context"][k] = sorted(val)
            for path in ex.get("compareKeys", []):
                a, b = prof, exa
                for k in path.split("."):
                    a, b = a[k], b[k]
                if a != b:
                    err(
                        f"{app_id}: {path} differs from docs example:\n"
                        f"  got      {a}\n  expected {b}"
                    )

    # --- I8: everything executable of a group goes through the launcher ----
    unwrapped = {u["bin"] for u in M.get("unwrappedBins", [])}
    for wpath in W.values():
        if os.path.islink(wpath):
            continue
        for bd in ("bin", "sbin"):
            d = os.path.join(wpath, bd)
            if not os.path.isdir(d):
                continue
            for n in os.listdir(d):
                p = os.path.join(d, n)
                rel = bd + "/" + n
                if os.path.islink(p):
                    real = os.path.realpath(p)
                    if (
                        os.access(real, os.X_OK)
                        and not os.path.isdir(real)
                        and rel not in unwrapped
                    ):
                        if store_root(real) in group_owner_roots:
                            err(f"I8: {rel} is an unwrapped symlink into a sandboxed group")
                    continue
                with open(p, errors="replace") as f:
                    txt = f.read()
                if not txt.startswith("#!") or (launcher + " --profile ") not in txt:
                    err(f"{rel} is not a flatnix launch script")
                else:
                    prof = txt.split(" --profile ", 1)[1].split(" ", 1)[0]
                    if not os.path.isfile(prof):
                        err(f"{rel} references missing profile {prof}")
        for sub, key, grp in (
            ("share/applications", "Exec", None),
            ("etc/xdg/autostart", "Exec", None),
            ("share/dbus-1/services", "Exec", "D-BUS Service"),
        ):
            d = os.path.join(wpath, sub)
            if not os.path.isdir(d):
                continue
            for n in sorted(os.listdir(d)):
                p = os.path.join(d, n)
                if not (n.endswith(".desktop") or n.endswith(".service")):
                    continue
                if os.path.islink(p):
                    if store_root(os.path.realpath(p)) in group_owner_roots:
                        kf = KeyFile.load(p)
                        if grp is None and kf.get("Desktop Entry", "Type") != "Application":
                            continue
                        err(f"I8: {sub}/{n} of a sandboxed group was not rewritten")
                    continue
                kf = KeyFile.load(p)
                groups_to_check = (
                    [grp]
                    if grp
                    else [
                        x
                        for x in kf.group_names()
                        if x == "Desktop Entry" or x.startswith("Desktop Action ")
                    ]
                )
                for gname in groups_to_check:
                    ex = kf.get(gname, key)
                    if ex is not None and not ex.startswith(launcher + " --profile "):
                        err(f"{sub}/{n} [{gname}] Exec does not go through the launcher: {ex}")
                if grp is None and kf.get("Desktop Entry", "X-Flatpak") is None:
                    err(f"{sub}/{n} has no X-Flatpak")
        # units and drop-ins: every command line naming a group store path
        # goes through the launcher; units of a group (rewritten files or
        # links into a group) run nothing else outside it either, and none is
        # enabled by a .wants/.requires link.
        for ud in UNIT_DIRS:
            d = os.path.join(wpath, ud)
            for dirpath, _dn, filenames in os.walk(d, followlinks=True):
                reld = os.path.relpath(dirpath, d)
                for n in filenames:
                    p = os.path.join(dirpath, n)
                    ours = not os.path.islink(p) or (
                        store_root(os.path.realpath(p)) in group_owner_roots | {wpath}
                    )
                    if reld.endswith((".wants", ".requires", ".upholds")):
                        if ours:
                            err(f"D2: {os.path.relpath(p, wpath)} enables a group unit")
                        continue
                    try:
                        with open(p, errors="replace") as f:
                            lines = f.read().splitlines()
                    except OSError:
                        continue
                    for ln in lines:
                        k = ln.split("=", 1)[0].strip()
                        if k not in EXEC_KEYS:
                            continue
                        # each command of a line (";") by itself
                        for words in unit_commands(ln.split("=", 1)[1]):
                            prog = words[0].lstrip("-@:+!")
                            if prog == launcher and words[1:2] == ["--profile"]:
                                continue
                            harmless = os.path.basename(prog) in ("kill", "true", "false") and (
                                "/" not in prog
                                or os.path.dirname(prog) in ("/run/current-system/sw/bin", "/bin")
                            )
                            if store_refs(" ".join(words)) & group_owner_roots or (
                                ours and not harmless
                            ):
                                err(
                                    f"I8: {os.path.relpath(p, wpath)}: {ln}"
                                    " does not go through the launcher"
                                )
        # code that unsandboxed host programs load from every profile
        for t in HOST_LOADED:
            for top in [t] if not t.endswith("*") else _glob_prefix(wpath, t[:-1]):
                d = os.path.join(wpath, top)
                if not os.path.lexists(d):
                    continue
                for dirpath, _dn, filenames in os.walk(d, followlinks=True):
                    for n in filenames:
                        p = os.path.join(dirpath, n)
                        if store_root(os.path.realpath(p)) in group_owner_roots | {wpath}:
                            err(f"D3: {os.path.relpath(p, wpath)}: host-loaded file of a group")
                if os.path.isfile(d) and store_root(os.path.realpath(d)) in group_owner_roots:
                    err(f"D3: {top}: host-loaded file of a group")
        # D4: in etc/ and share/ a group exports only what the allowlist
        # names (security-tradeoffs.md 6.8); the rest is read by host programs
        for p in _files_below(wpath, ("etc", "share")):
            rel = os.path.relpath(p, wpath)
            if not rel.startswith(EXPORTED) and (
                store_root(os.path.realpath(p)) in group_owner_roots | {wpath}
            ):
                err(f"D4: {rel}: exported, but not on the export allowlist")
        # D5: share/icons holds only icon images of a group (no index.theme,
        # cursor theme or cache that would change the host's themes)
        for p in _files_below(wpath, ("share/icons",)):
            if not p.lower().endswith((".png", ".svg", ".svgz", ".xpm")) and (
                store_root(os.path.realpath(p)) in group_owner_roots | {wpath}
            ):
                err(f"D5: {os.path.relpath(p, wpath)}: not an icon image")
        # nothing else may start a group program outside the launcher
        for dirpath, dirnames, filenames in os.walk(wpath, followlinks=True):
            rel = os.path.relpath(dirpath, wpath)
            if rel.startswith(
                ("share/icons", "share/locale", "share/man", "share/doc", "share/help")
            ):
                dirnames[:] = []
                continue
            for n in filenames:
                p = os.path.join(dirpath, n)
                # a file that nothing starts, such as the source of a unit
                # link in a directory systemd does not read
                if os.path.relpath(p, wpath) in E.get("inertFiles", []):
                    continue
                try:
                    if os.path.getsize(p) > 256 * 1024:
                        continue
                    with open(p, "rb") as f:
                        data = f.read()
                except OSError:
                    continue
                if b"\0" in data:
                    continue
                for ln in data.decode("utf-8", "replace").splitlines():
                    s2 = ln.strip()
                    if not (s2.startswith("Exec") or s2.startswith('"path"')):
                        continue
                    if (
                        store_refs(s2) & group_owner_roots
                        and launcher not in s2
                        and not s2.startswith("TryExec")
                    ):
                        if s2.startswith('"path"') and wpath in s2:
                            continue
                        err(
                            f"I8: {os.path.relpath(p, wpath)}: {s2[:200]}"
                            " starts a group program outside the launcher"
                        )
    for k, v in E.get("manifest", {}).items():
        if M.get(k) != v:
            err(f"manifest.{k} = {M.get(k)}, expected {v}")
    for rel in E.get("mustExist", []):
        if not os.path.lexists(os.path.join(out, rel)):
            err(f"missing {rel}")
    for rel in E.get("mustNotExist", []):
        if os.path.lexists(os.path.join(out, rel)):
            err(f"unexpected {rel}")
    for rel, target in E.get("symlinks", {}).items():
        p = os.path.join(out, rel)
        if not os.path.islink(p) or os.readlink(p) != target:
            err(f"{rel} should be a symlink to {target}")
    if "unwrappedBins" in E and sorted(unwrapped) != sorted(E["unwrappedBins"]):
        err("unwrappedBins {} != {}".format(sorted(unwrapped), E["unwrappedBins"]))

for rel, needle in E.get("fileContains", {}).items():
    p = os.path.join(W["out"], rel)
    try:
        with open(p) as f:
            txt = f.read()
    except OSError as e:
        err(f"cannot read {rel}: {e}")
        continue
    for nd in [needle] if isinstance(needle, str) else needle:
        if nd not in txt:
            err(f"{rel} does not contain {nd!r}")

for rel, needle in E.get("fileLacks", {}).items():
    p = os.path.join(W["out"], rel)
    try:
        with open(p) as f:
            txt = f.read()
    except OSError as e:
        err(f"cannot read {rel}: {e}")
        continue
    for nd in [needle] if isinstance(needle, str) else needle:
        if nd in txt:
            err(f"{rel} contains {nd!r}")

if ERRORS:
    print(f"FAIL {name}:")
    for e in ERRORS:
        print("  - " + e)
    sys.exit(1)
print(f"ok {name}")
