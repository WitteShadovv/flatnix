# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix-mkprofile CLI (interfaces.md 3):
#   wrap                               builder of the wrapper derivation ($NIX_ATTRS_JSON_FILE)
#   classify --attrs <attrs.json>      classification JSON on stdout, nothing written
#   parse-finish-args [--] <arg>...    one context layer as JSON; exit 2 on invalid args
#   check-profile [--schema S] <profile.json>...   semantic (+ JSON Schema if available) validation
#   report                             builder of the report derivation ($NIX_ATTRS_JSON_FILE)

import json
import os
import re
import sys

from .context import ContextError, is_valid_app_id, parse_finish_args, x11_policy_conflict
from .wrap import STORE_PATH_RE, BuildError, Plan, store_root, write_outputs, write_profile_only


def _attrs(path=None):
    path = path or os.environ.get("NIX_ATTRS_JSON_FILE")
    if not path:
        sys.exit(
            "flatnix-mkprofile: NIX_ATTRS_JSON_FILE is not set (needs __structuredAttrs = true)"
        )
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def cmd_wrap(argv):
    attrs = _attrs()
    spec = attrs["flatnix"]
    outputs = attrs["outputs"]
    mode = spec.get("mode", "wrap")
    plan = Plan(spec, outputs=outputs, graph=attrs.get("closure"), mode=mode)
    plan.classify()
    if mode == "profile":
        if plan.decision != "wrapped":
            raise BuildError(
                "{}: no profile (decision {}, reason {})".format(
                    spec["package"]["name"], plan.decision, plan.reason
                )
            )
        plan.profile_dir = outputs["out"]
        plan.build()
        write_profile_only(plan, outputs["out"])
    else:
        if plan.decision == "wrapped":
            plan.build()
        write_outputs(plan)
    m = plan.manifest()
    sys.stderr.write(
        "flatnix-mkprofile: {}: {}{}\n".format(
            spec["package"]["name"],
            m["decision"],
            (" ({})".format(m["reason"])) if m["reason"] else "",
        )
    )
    for g in m["groups"]:
        sys.stderr.write(
            "  group {} method={} source={} desktop={} bins={:d}{}\n".format(
                g["appId"],
                g["method"],
                g["source"],
                ",".join(g["desktopFiles"]),
                len(g["bins"]),
                (" passthrough=" + g["passthrough"]) if g.get("passthrough") else "",
            )
        )
    return 0


def classify_spec(spec):
    plan = Plan(spec, outputs={}, graph=None, mode="classify")
    plan.classify()
    if plan.decision == "wrapped":
        for g in plan.groups:
            if not g.passthrough:
                g.profile_path = "<profile>"
                src, layers, perms, _env, ctx = plan.build_permissions(g)
                g.profile = {"match": {"source": src, "layers": layers}, "permissions": perms}
    return plan.manifest()


def cmd_classify(argv):
    path = None
    if argv[:1] == ["--attrs"] and len(argv) == 2:
        path = argv[1]
    elif argv:
        sys.exit("usage: flatnix-mkprofile classify --attrs <attrs.json>")
    attrs = _attrs(path)
    print(json.dumps(classify_spec(attrs["flatnix"]), indent=2))
    return 0


def cmd_parse_finish_args(argv):
    if argv[:1] == ["--"]:
        argv = argv[1:]
    try:
        ctx = parse_finish_args(argv)
    except ContextError as e:
        sys.stderr.write(f"flatnix-mkprofile: invalid finish-args: {e}\n")
        return 2
    print(json.dumps(ctx.profile_permissions(), indent=2))
    return 0


def check_profile(path, schema=None):
    errs = []
    with open(path, encoding="utf-8") as f:
        prof = json.load(f)
    if schema is not None:
        try:
            import jsonschema  # optional

            v = jsonschema.Draft202012Validator(schema)
            for e in v.iter_errors(prof):
                errs.append(f"schema: {e.json_path}: {e.message}")
        except ImportError:
            pass
    if prof.get("schemaVersion") != 1:
        errs.append("schemaVersion must be 1")
    if not is_valid_app_id(prof.get("appId", "")):
        errs.append("invalid appId {!r}".format(prof.get("appId")))
    sc = prof.get("storeClosure")
    closure = set()
    try:
        with open(sc) as f:
            lines = f.read().splitlines()
        if lines != sorted(set(lines)):
            errs.append("storeClosure is not sorted/unique")
        for ln in lines:
            if not STORE_PATH_RE.match(ln):
                errs.append(f"storeClosure: bad line {ln!r}")
            elif not os.path.exists(ln):
                errs.append(f"storeClosure: missing {ln}")
        closure = set(lines)
    except OSError as e:
        errs.append(f"cannot read storeClosure {sc}: {e}")
    cmd = prof.get("command", {})
    d0 = (cmd.get("default") or [None])[0]
    if not d0 or store_root(d0) not in closure:
        errs.append(f"command.default[0] {d0!r} is not in storeClosure")
    for k in ("path", "xdgDataDirs", "xdgConfigDirs"):
        for p in cmd.get(k, []):
            if store_root(p) not in closure:
                errs.append(f"command.{k} entry {p} is not in storeClosure")
    for n, p in (cmd.get("binaries") or {}).items():
        if store_root(p) not in closure:
            errs.append(f"command.binaries[{n}] {p} is not in storeClosure")
    for k in ("binSh", "usrBinEnv"):
        p = (prof.get("fhs") or {}).get(k)
        if store_root(p or "") not in closure:
            errs.append(f"fhs.{k} {p} is not in storeClosure")
    fd = (prof.get("seccomp") or {}).get("filtersDir")
    if fd and not os.path.isfile(os.path.join(fd, "base.bpf")):
        errs.append(f"seccomp.filtersDir {fd} has no base.bpf")
    fs = prof.get("permissions", {}).get("context", {}).get("filesystems", [])
    for f in fs:
        if re.match(
            r"^!?xdg-run/(\.flatpak|\.flatpak-helper|\.dbus-proxy|\.flatnix|flatpak-info)(/|:|$)", f
        ):
            errs.append(f"refused filesystem {f}")
    try:
        why = x11_policy_conflict(
            prof.get("permissions", {}).get("context", {}).get("sockets", []),
            (prof.get("options") or {}).get("x11", "flatpak"),
        )
    except ContextError as e:
        why = f"permissions.context.sockets: {e}"
    if why:
        errs.append(why)
    return errs


def cmd_check_profile(argv):
    schema = None
    if argv[:1] == ["--schema"]:
        with open(argv[1]) as f:
            schema = json.load(f)
        argv = argv[2:]
    elif os.environ.get("FLATNIX_PROFILE_SCHEMA"):
        with open(os.environ["FLATNIX_PROFILE_SCHEMA"]) as f:
            schema = json.load(f)
    bad = 0
    for p in argv:
        for e in check_profile(p, schema):
            bad += 1
            print(f"{p}: {e}")
    return 1 if bad else 0


def x11_flags(g):
    """Report lines of the X11 policy and Landlock scoping
    (docs/wayland-only.md 2.5, 3.3)."""
    x = g.get("x11") or {}
    mode, action = x.get("mode"), x.get("action")
    out = []
    if action == "kept-x11-only":
        out.append(
            "CHECK: X11 app: can read input of other X11 apps; consider a"
            ' Wayland-capable alternative or x11 = "deny"'
        )
    elif action == "no-display" and mode == "deny":
        out.append("CHECK: X11 denied and no Wayland socket: the app will not start")
    elif action == "no-display":
        out.append("CHECK: fallback-x11 without wayland: no display on a Wayland session")
    elif action == "fallback":
        # The app declared X11 next to Wayland, which in Flatpak terms means
        # it needs X11 even on Wayland; a toolkit without a Wayland backend
        # then finds no display (or runs headless) on a Wayland session.
        out.append(
            "CHECK: x11 -> fallback-x11 ({}): the app declared X11 next to"
            " Wayland and gets no X11 while Wayland is available; if it shows"
            ' no window, set apps.<name>.x11 = "flatpak"{}'.format(
                mode,
                "; this includes the x11 granted in apps.<name>.permissions"
                if x.get("userGranted")
                else "",
            )
        )
    elif action == "denied":
        out.append("NOTE: X11 denied (x11 = deny)")
    if x.get("withNetwork") and g.get("landlock") != "off":
        out.append(
            "CHECK: X11 + network: abstract-socket scoping off (Landlock scopes signals only)"
        )
    if x.get("withheldWithNetwork") and g.get("landlock") == "off":
        out.append(
            "CHECK: X11 withheld, but landlock = off with the network: the X"
            " server's abstract socket stays reachable"
        )
    if x.get("tcpWithHome"):
        out.append(
            "CHECK: X11 withheld, but network + home access: an X server that"
            " listens on TCP (-listen tcp, ssh -X) stays reachable and the app"
            " can read the X authority cookie"
        )
    return out


def cmd_report(argv):
    attrs = _attrs()
    entries = attrs["flatnix"]["report"]
    out = attrs["outputs"]["out"]
    rows = []
    for e in entries:
        row = {"package": e["name"], "pname": e.get("pname")}
        if e.get("spec") is None:
            row.update(decision="not-wrapped", reason=e.get("evalReason"), groups=[])
        else:
            try:
                m = classify_spec(e["spec"])
                row.update(
                    decision=m["decision"],
                    reason=m["reason"],
                    groups=[
                        {
                            k: g.get(k)
                            for k in (
                                "appId",
                                "method",
                                "source",
                                "desktopFiles",
                                "heuristicCandidates",
                                "passthrough",
                                "escapeGrantsDropped",
                                "broadGrants",
                                "innerSandboxDisabled",
                                "x11",
                                "landlock",
                            )
                        }
                        | {"removedServices": g.get("dbusServices", {}).get("removed", [])}
                        for g in m["groups"]
                    ],
                    unwrappedBins=m["unwrappedBins"],
                    unsandboxedGui=m.get("unsandboxedGui", []),
                    chromiumSandbox=m.get("chromiumSandbox", []),
                )
            except (BuildError, ContextError) as ex:
                row.update(decision="error", reason=str(ex), groups=[])
        rows.append(row)
    # Wrapped apps that keep a home/host filesystem grant of their Flathub
    # entry (informational: Flatpak grants the same).
    broad = [
        {
            "package": r["package"],
            "pname": r["pname"],
            "appId": g["appId"],
            "filesystems": g["broadGrants"],
        }
        for r in rows
        if r["decision"] == "wrapped"
        for g in r["groups"]
        if g.get("broadGrants") and not g.get("passthrough")
    ]
    os.makedirs(out)
    with open(os.path.join(out, "report.json"), "w") as f:
        json.dump({"schemaVersion": 1, "packages": rows, "broadGrants": broad}, f, indent=2)
    with open(os.path.join(out, "report.txt"), "w") as f:
        for r in rows:
            f.write("{!s:<40} {!s:<12} {}\n".format(r["package"], r["decision"], r["reason"] or ""))
            if r["reason"] == "home-manager-path":
                f.write(
                    "    (Home Manager's packages are wrapped by its own module: see"
                    " home-manager.users.<user>.home.flatnixReport)\n"
                )
            if r.get("unsandboxedGui"):
                f.write(
                    "    (CHECK: system component; desktop entries {} stay UNSANDBOXED;"
                    " extraPackagesToWrap forces wrapping)\n".format(",".join(r["unsandboxedGui"]))
                )
            if r.get("chromiumSandbox"):
                disabled = any(g.get("innerSandboxDisabled") for g in r["groups"])
                f.write(
                    "    (CHECK: Chromium/Electron app ({}); its own sandbox cannot start in"
                    " flatnix, {})\n".format(
                        ",".join(r["chromiumSandbox"]),
                        "so it is disabled" if disabled else "it may need --no-sandbox",
                    )
                )
            for g in r["groups"]:
                flags = []
                if g.get("source") == "strict" and g.get("heuristicCandidates"):
                    # never adopted automatically (see appid.resolve step 5)
                    flags.append(
                        "CHECK: possible Flathub match {}; add an alias or appId override".format(
                            ",".join(g["heuristicCandidates"][:5])
                        )
                    )
                if g.get("escapeGrantsDropped"):
                    flags.append(
                        "CHECK: host-escape grants not applied: {}; grant them with"
                        " apps.<name>.permissions if intended".format(
                            " ".join(g["escapeGrantsDropped"])
                        )
                    )
                if g.get("broadGrants") and not g.get("passthrough"):
                    flags.append(
                        "NOTE: broad Flathub filesystem grant: {}; narrow it with"
                        " apps.<name>.permissions if not needed".format(" ".join(g["broadGrants"]))
                    )
                if g.get("innerSandboxDisabled"):
                    # architecture.md 8.3: no userns/setuid helper/zypak inside
                    flags.append(
                        "CHECK: Chromium's own sandbox is DISABLED ({}); renderers are"
                        " isolated only by the flatnix sandbox".format(
                            " ".join(g["innerSandboxDisabled"])
                        )
                    )
                flags += x11_flags(g)
                if g.get("removedServices"):
                    flags.append(
                        "CHECK: D-Bus services removed: {}; exclude the package if it is a"
                        " desktop service".format(",".join(g["removedServices"]))
                    )
                f.write(
                    "    {!s:<40} method={!s:<11} source={}{}\n".format(
                        g["appId"],
                        g["method"],
                        g["source"],
                        "".join(f"  ({x})" for x in flags),
                    )
                )
        if broad:
            f.write(
                "\nBroad filesystem grants kept from Flathub (filesystems=home/host*;"
                " informational):\n"
            )
            for b in broad:
                f.write(
                    "    {!s:<40} {!s:<40} {}\n".format(
                        b["pname"] or b["package"], b["appId"], " ".join(b["filesystems"])
                    )
                )
    return 0


COMMANDS = {
    "wrap": cmd_wrap,
    "classify": cmd_classify,
    "parse-finish-args": cmd_parse_finish_args,
    "check-profile": cmd_check_profile,
    "report": cmd_report,
}


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if not argv or argv[0] not in COMMANDS:
        sys.stderr.write("usage: flatnix-mkprofile {{{}}} ...\n".format(",".join(COMMANDS)))
        return 125
    try:
        return COMMANDS[argv[0]](argv[1:])
    except BuildError as e:
        sys.stderr.write(f"flatnix-mkprofile: error: {e}\n")
        return 1


if __name__ == "__main__":
    sys.exit(main())
