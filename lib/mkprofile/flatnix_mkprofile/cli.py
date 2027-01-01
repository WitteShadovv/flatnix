# SPDX-License-Identifier: GPL-3.0-or-later
#
# flatnix-mkprofile CLI (interfaces.md 3):
#   wrap                               builder of the wrapper derivation ($NIX_ATTRS_JSON_FILE)
#   wrap-cli                           builder of a cli sandbox wrapper (docs/cli-sandbox.md 6.4)
#   classify --attrs <attrs.json>      classification JSON on stdout, nothing written
#   parse-finish-args [--] <arg>...    one context layer as JSON, exit 2 on invalid args
#   check-profile [--schema S] <profile.json>...   semantic (+ JSON Schema if available) validation
#   report                             builder of the report derivation ($NIX_ATTRS_JSON_FILE)
#   cli-report                         builder of the cli report section (docs/cli-sandbox.md 6.1)
#   fhs-launchers --rootfs R --init I --shell S --out O [--given-init G] -- <output>...
#                                      FHS mode: one init script per launcher (fhs.py)
#
# -h/--help (also after a subcommand) prints the usage to stdout, --version
# the version; both exit 0. A bad command line exits 125 (as flatnix-run).

import json
import os
import re
import sys
import textwrap

from . import VERSION
from . import fhs as fhs_mod
from .appid import CONFIRMING_SIGNALS
from .context import (
    HOST_ROOT_FILESYSTEMS,
    IDENTITY_DEVICE_REPLACEMENT,
    ContextError,
    compositor_ipc_filesystem,
    is_valid_app_id,
    parse_finish_args,
    x11_policy_conflict,
)
from .fhsmode import FHS_GLIBC_ETC_MAX, FHS_MULTIARCH_LAYER
from .store import STORE_PATH_RE, BuildError, log, store_name, store_root
from .untrusted import nix_attr_name, printable, shown, to_json
from .wrap import (
    BINARY_SOURCE_TYPES,
    UNKNOWN_METHODS,
    BroadGrantsError,
    Plan,
    source_types,
    write_outputs,
    write_profile_only,
)


def names(files, sep=", "):
    """File names in a message."""
    return sep.join(map(shown, files))


def _attrs(path=None):
    path = path or os.environ.get("NIX_ATTRS_JSON_FILE")
    if not path:
        sys.exit(
            "flatnix-mkprofile: NIX_ATTRS_JSON_FILE is not set (needs __structuredAttrs = true)"
        )
    with open(path, encoding="utf-8") as f:
        return json.load(f)


# exit status of a bad command line (as flatnix-run and flatnix-shell)
EXIT_USAGE = 125


def _no_args(cmd, argv):
    """None, or the exit status after a usage error when a subcommand that
    takes no arguments got some."""
    if not argv:
        return None
    sys.stderr.write(
        f"flatnix-mkprofile {cmd}: unexpected argument {argv[0]!r}\nusage: {USAGE[cmd]}\n"
    )
    return EXIT_USAGE


def cmd_wrap(argv):
    manifest_path = argv[1] if len(argv) == 2 and argv[0] == "--manifest" else None
    if (bad := _no_args("wrap", [] if manifest_path else argv)) is not None:
        return bad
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
        try:
            write_outputs(plan)
        except OSError as e:  # a path that is too long, for example
            raise BuildError(f"{spec['package']['name']}: cannot write the wrapper: {e}") from e
    m = plan.manifest()
    if manifest_path:
        # for flatnix-build-check: a package that passes through has none in
        # its outputs
        with open(manifest_path, "w", encoding="utf-8") as f:
            json.dump(m, f)
    log(
        "{}: {}{}".format(
            spec["package"]["name"],
            m["decision"],
            (" ({})".format(m["reason"])) if m["reason"] else "",
        )
    )
    for g in m["groups"]:
        log(
            "  group {} method={} source={} desktop={} bins={:d}{}".format(
                g["appId"],
                g["method"],
                g["source"],
                names(g["desktopFiles"], ","),
                len(g["bins"]),
                (" passthrough=" + g["passthrough"]) if g.get("passthrough") else "",
            )
        )
    return 0


def cmd_wrap_cli(argv):
    if (bad := _no_args("wrap-cli", argv)) is not None:
        return bad
    from .wrapcli import cmd_wrap_cli as run

    r = run(_attrs())
    m = r["manifest"]
    log(
        "cli {}: programs={} grants={}".format(
            m["appId"], names(m["programs"], ",") or "-", ",".join(m["grants"]) or "-"
        )
    )
    return 0


def cmd_cli_report(argv):
    """The cli section of the report: $out/report.txt and report.json, and
    the `txt` output, report.txt alone (system.build.flatnixCliReport)."""
    if (bad := _no_args("cli-report", argv)) is not None:
        return bad
    from .wrapcli import cli_report

    attrs = _attrs()
    txt, js = cli_report(attrs["flatnix"]["entries"])
    out = attrs["outputs"]["out"]
    os.makedirs(out)
    with open(os.path.join(out, "report.txt"), "w", encoding="utf-8") as f:
        f.write(txt)
    with open(os.path.join(out, "report.json"), "w", encoding="utf-8") as f:
        f.write(to_json(js))
    with open(attrs["outputs"]["txt"], "w", encoding="utf-8") as f:
        f.write(txt)
    return 0


def classify_spec(spec, graph=None):
    """The manifest of a classification. `graph`: the exported reference
    graph (the report's), for the checks that need the references
    (Plan.dependency_services)."""
    plan = Plan(spec, outputs={}, graph=graph, mode="classify")
    plan.classify()
    if plan.decision == "wrapped":
        for g in plan.groups:
            if not g.passthrough:
                g.profile_path = "<profile>"
                src, layers, perms, _env, ctx = plan.build_permissions(g)
                g.ctx = ctx
                g.profile = {"match": {"source": src, "layers": layers}, "permissions": perms}
    return plan.manifest()


def cmd_classify(argv):
    path = None
    if argv[:1] == ["--attrs"] and len(argv) == 2:
        path = argv[1]
    elif argv:
        sys.stderr.write(f"usage: {USAGE['classify']}\n")
        return EXIT_USAGE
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
    fhs = prof.get("fhs") or {}
    for k in ("binSh", "usrBinEnv", "rootfs", "init"):
        p = fhs.get(k)
        if k in ("rootfs", "init") and p is None:
            continue
        if store_root(p or "") not in closure:
            errs.append(f"fhs.{k} {p} is not in storeClosure")
    if ("rootfs" in fhs) != ("init" in fhs):
        errs.append("fhs.rootfs and fhs.init must be given together")
    if fhs.get("rootfs") and fhs["rootfs"] != store_root(fhs["rootfs"]):
        errs.append(f"fhs.rootfs {fhs['rootfs']} is not a store path root")
    if len(fhs.get("glibcEtc", [])) > FHS_GLIBC_ETC_MAX:
        errs.append(f"fhs.glibcEtc has more than {FHS_GLIBC_ETC_MAX} entries")
    for e in fhs.get("glibcEtc", []):
        if store_root(e) not in closure or e != store_root(e) + "/etc":
            errs.append(f"fhs.glibcEtc entry {e} is not <closure path>/etc")
    cli = prof.get("cli")
    if cli is not None:
        if prof.get("appId") != "org.flatnix.cli." + str(cli.get("name")):
            errs.append("appId of a cli profile must be org.flatnix.cli.<cli.name>")
        if store_root(cli.get("shell") or "") not in closure:
            errs.append(f"cli.shell {cli.get('shell')} is not in storeClosure")
    fd = (prof.get("seccomp") or {}).get("filtersDir")
    if fd and not os.path.isfile(os.path.join(fd, "base.bpf")):
        errs.append(f"seccomp.filtersDir {fd} has no base.bpf")
    from .context import parse_filesystem, refused_filesystem_reason

    fs = prof.get("permissions", {}).get("context", {}).get("filesystems", [])
    for f in fs:
        # every spelling the launcher reads (architecture.md 5.3): xdg-run/
        # and absolute paths into the runtime directory, with or without a
        # :mode suffix or `!`, `//` or `/./`
        negated = isinstance(f, str) and f.startswith("!")
        try:
            path, _mode = parse_filesystem(f[1:] if negated else f, negated)
        except (ContextError, TypeError) as e:
            errs.append(f"invalid filesystem {f!r}: {e}")
            continue
        if refused_filesystem_reason(path):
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
    if argv[:1] == ["--schema"] and len(argv) < 2:
        sys.stderr.write(f"usage: {USAGE['check-profile']}\n")
        return EXIT_USAGE
    if argv[:1] == ["--schema"]:
        with open(argv[1]) as f:
            schema = json.load(f)
        argv = argv[2:]
    elif os.environ.get("FLATNIX_PROFILE_SCHEMA"):
        with open(os.environ["FLATNIX_PROFILE_SCHEMA"]) as f:
            schema = json.load(f)
    if not argv:
        sys.stderr.write(f"usage: {USAGE['check-profile']}\n")
        return EXIT_USAGE
    bad = 0
    for p in argv:
        for e in check_profile(p, schema):
            bad += 1
            print(printable(f"{p}: {e}"))
    return 1 if bad else 0


class StartCheck(str):
    """A report CHECK line that says the app is likely not to start or to
    show no window: the report's `Likely not to start:` line names the
    apps.<key> of every app with one (likely_not_to_start). A plain str
    otherwise: anything that builds a new string from it drops the mark."""


def x11_flags(g):
    """Report lines of the X11 policy and Landlock scoping
    (docs/wayland-only.md 2.5, 3.3). Keeping X11 that the app declared,
    and what Landlock does not scope, is the same as under Flatpak: NOTE.
    No display at all, or X11 removed from an app without Wayland window
    code: CHECK, likely not to start (StartCheck)."""
    x = g.get("x11") or {}
    mode, action = x.get("mode"), x.get("action")
    out = []
    if action == "kept-x11-only":
        out.append(
            "NOTE: X11 app: can read input of other X11 apps (as under Flatpak). Consider a"
            ' Wayland-capable alternative or x11 = "deny"'
        )
    elif action == "no-display" and mode == "deny":
        out.append(StartCheck("CHECK: X11 denied and no Wayland socket: the app will not start"))
    elif action == "no-display":
        out.append(
            StartCheck("CHECK: fallback-x11 without wayland: no display on a Wayland session")
        )
    elif action == "kept-x11-client":
        # wayland-only.md 2.6: positive X11-only evidence
        x11 = (x.get("detection") or {}).get("x11") or {}
        if x11.get("setting"):
            # a wrapper, the app's environment or a program's own code
            # forces an X11 backend
            out.append(
                "NOTE: X11 kept: {} sets {}{}, which selects X11 whatever Wayland"
                " code the app has: the app declared X11 next to Wayland and keeps"
                ' X11 (its profile gets x11 = "flatpak" instead of {}), which can'
                " read input of other X11 apps. If it works on Wayland without that"
                ' setting, set apps.<name>.x11 = "wayland-preferred"'.format(
                    x11.get("program") or "the app's environment",
                    x11["setting"],
                    " in its own code" if x11.get("inCode") else "",
                    mode,
                )
            )
        else:
            out.append(
                "NOTE: X11 kept: {} uses X11 (imports {}) and has no Wayland client"
                " code: the app declared X11 next to Wayland and keeps X11"
                ' (its profile gets x11 = "flatpak" instead of {}),'
                " which can read input of other X11 apps. If it has a Wayland"
                ' backend, set apps.<name>.x11 = "wayland-preferred"'.format(
                    x11.get("program") or "a program", x11.get("symbol") or "?", mode
                )
            )
    elif action == "kept-fhs-declared":
        # security-tradeoffs.md 2.4: the user's global fhs.x11 = "declared"
        out.append(
            "NOTE: X11 kept (fhs.x11 = declared): an FHS-mode app that declared"
            ' X11 next to Wayland keeps X11 (its profile gets x11 = "flatpak"'
            f" instead of {mode}), which can read input of other X11 apps. If it"
            ' works on Wayland, set apps.<name>.x11 = "wayland-preferred"'
        )
    elif action == "fallback":
        # The app declared X11 next to Wayland, which in Flatpak terms means
        # it needs X11 even on Wayland; a toolkit without a Wayland backend
        # then finds no display (or runs headless) on a Wayland session.
        # With the detection (2.6), the line says why X11 was not kept.
        w = x.get("detection")
        user = (
            ". This includes the x11 granted in apps.<name>.permissions"
            if x.get("userGranted")
            else ""
        )
        if w and not w.get("found"):
            out.append(
                StartCheck(
                    "CHECK: X11 removed ({}): no Wayland window code found, but {}."
                    ' If the app shows no window, set apps.<name>.x11 = "flatpak"{}'.format(
                        mode,
                        "no X11-only evidence either"
                        if w.get("complete", True)
                        else "the search was incomplete, so X11-only evidence does not count",
                        user,
                    )
                )
            )
        else:
            # with Wayland client code found, the app most likely opens a
            # Wayland window: a NOTE; without a search, or with the x11
            # the user granted (wayland-only.md 8.5), a CHECK
            out.append(
                "{}: x11 -> fallback-x11 ({}): the app declared X11 next to"
                " Wayland and gets no X11 while Wayland is available{}. If it"
                ' shows no window, set apps.<name>.x11 = "flatpak"{}'.format(
                    "NOTE" if w and w.get("evidence") and not x.get("userGranted") else "CHECK",
                    mode,
                    " (Wayland client support: {})".format(w["evidence"].rsplit(" -> ", 1)[-1])
                    if w and w.get("evidence")
                    else "",
                    user,
                )
            )
    elif action == "denied":
        out.append("NOTE: X11 denied (x11 = deny)")
    if x.get("withNetwork") and g.get("landlock") != "off":
        out.append(
            "NOTE: X11 + network: abstract-socket scoping off (Landlock scopes signals only,"
            " Flatpak scopes neither)"
        )
    if x.get("withheldWithNetwork") and g.get("landlock") == "off":
        out.append(
            "NOTE: X11 withheld, but landlock = off with the network: the X"
            " server's abstract socket stays reachable, as under Flatpak"
        )
    if g.get("landlock") == "off" and x.get("network") and not x.get("withheldWithNetwork"):
        # every app with the network and no Landlock; the X11-withheld
        # case has its own, more specific line above
        out.append(
            "NOTE: landlock = off with the network: no IPC scopes. The host's"
            " abstract unix sockets (X server, other sandboxes, legacy D-Bus"
            " or IBus) stay reachable, as under Flatpak"
        )
    if x.get("tcpWithHome"):
        out.append(
            "NOTE: X11 withheld, but network + home access: an X server that"
            " listens on TCP (-listen tcp, ssh -X) stays reachable and the app"
            " can read the X authority cookie, as under Flatpak. The launcher warns at start"
            " when it finds a listener on TCP ports 6000-6063"
        )
    return out


def multiarch_check(g):
    """The CHECK for a group whose profile turns the multiarch seccomp
    filter on, naming the layers that granted it (the group's `multiarch`;
    architecture.md 5.10, seccomp/README.md): Flatpak's multiarch filter
    allows the 32-bit syscall ABI, through whose socketcall the socket
    families are no longer filtered. A Flathub entry's grant was written
    for Flathub's build, not for the nixpkgs one; an FHS root's comes from
    the root's metadata. A NOTE when only Flathub or the configuration
    granted it (as under Flatpak), a CHECK when flatnix's own data did
    (a `nix-` layer: the curated overrides or an FHS root). None when the
    filter is off."""
    ma = g.get("multiarch") or {}
    src = ma.get("from") or []
    if not src or g.get("passthrough"):
        return None
    head = (
        "FHS multi-arch root. The multiarch seccomp filter is on"
        if FHS_MULTIARCH_LAYER in src
        else "the multiarch seccomp filter is on"
    )
    mark = "CHECK" if any(str(x).startswith("nix-") for x in src) else "NOTE"
    return (
        f"{mark}: {head} (granted by: {', '.join(src)}, 32-bit syscalls allowed,"
        " socket families NOT filtered: AF_ALG, AF_VSOCK, AF_PACKET, ... reach the"
        ' kernel). Remove it with apps.<name>.permissions = [ "--disallow=multiarch" ]'
        " if no 32-bit program runs"
    )


def compat_checks(g):
    """docs/security-tradeoffs.md 1.3: one CHECK per dynamically linked
    32-bit program the build found in a group without the multiarch
    seccomp filter, or with it only under conditions (the group's
    `compatPrograms`), plus one when the search may have missed some.
    Positive evidence only: nothing is said when none was found, not even
    that the search stopped at a bound, because launchers download 32-bit
    code at run time."""
    compat = g.get("compatPrograms") or {}
    progs = compat.get("programs") or []
    if not progs or g.get("passthrough"):
        return []
    conds = compat.get("onlyIf") or []
    why = (
        f"multiarch is granted only if {', '.join(conds)}, and where it is not,"
        " seccomp kills it (Bad system call). Add --allow=multiarch if it must"
        " always run"
        if conds
        else "without multiarch seccomp kills it (Bad system call). Add"
        " --allow=multiarch if it must run"
    )
    lines = [
        StartCheck(
            f"CHECK: {p} is a 32-bit program: {why}"
            ' (apps.<name>.permissions = [ "--allow=multiarch" ]), which also turns'
            " off socket-family filtering and allows modify_ldt"
            " (docs/security-tradeoffs.md 1.3)"
        )
        for p in progs
    ]
    if compat.get("cut"):
        lines.append(
            "NOTE: the search for 32-bit programs stopped at a bound. There may be"
            " more than the ones named"
        )
    return lines


# The facts of an app in the report, in report.json's order
GROUP_KEYS = (
    "appId",
    "method",
    "source",
    "desktopFiles",
    "heuristicCandidates",
    "ownIdVariants",
    "refusedOwnIds",
    "declaredIdsNotOwned",
    "trayNameNotGranted",
    "dependencyServices",
    "passthrough",
    "escapeGrantsDropped",
    "escapeTrayNamesKept",
    "escapeGrantsKept",
    "broadGrants",
    "identitySignals",
    "identityConfirmed",
    "identityWithheld",
    "identityConfirmOption",
    "narrowing",
    "hostGrants",
    "secretService",
    "provenance",
    "sourceProvenance",
    "multiarch",
    "eol",
    "userHomeGrants",
    "runtimeDirGrants",
    "overrideDirGrants",
    "innerSandboxDisabled",
    "innerSandbox",
    "chromiumKind",
    "gecko",
    "userNamespaces",
    "userNamespacesIdentity",
    "userNamespacesWithheld",
    "engine",
    "fhs",
    "hostTheming",
    "x11",
    "compatPrograms",
    "landlock",
    "ioUring",
    "dynamicLauncher",
    "ephemeral",
    "limits",
    "layers",
    "launcher",
    "launcherDefault",
    "launcherTrusted",
    "launcherTargets",
    "evidence",
    "otherBubblewrap",
    "urlOpener",
    "pname",
    "spawn",
    "spawnPerApp",
    "removedServices",
)

# What the manifest says about an app and the report leaves out. Anything else
# gets into the report.
MANIFEST_ONLY = (
    "owner",
    "profile",
    "closure",
    "alias",
    "bins",
    "dbusServices",
    "systemdUnits",
    "autostart",
)

# The facts of a package in the report
PACKAGE_KEYS = (
    "package",
    "pname",
    "decision",
    "reason",
    "classified",
    "groups",
    "unwrappedBins",
    "unwrappedMembers",
    "systemUnits",
    "udevRules",
    "leftOut",
    "unsandboxedGui",
    "chromiumSandbox",
    "desktopComponents",
    "desktopComponentsMode",
    "foreignWrappers",
    "selfOptOut",
)


class GroupFacts(dict):
    """An app in the report. Asking for a name that is not in the list is an
    error, or the line of a misspelled one would never appear."""

    names = GROUP_KEYS

    def get(self, name):
        if name not in self.names:
            raise KeyError(name)
        return super().get(name)


class PackageFacts(GroupFacts):
    """A package in the report, with its apps."""

    names = PACKAGE_KEYS

    def __init__(self, row):
        super().__init__(row, groups=[GroupFacts(g) for g in row["groups"]])


def _report_row(e, graph=None):
    row = {"package": e["name"], "pname": e.get("pname")}
    if e.get("spec") is None:
        row.update(decision="not-wrapped", reason=e.get("evalReason"), groups=[])
        # passthru.flatnixSkip of a package the configuration does not list
        # in `exclude` (security-tradeoffs.md 5.6)
        if e.get("selfOptOut"):
            row["selfOptOut"] = True
        return row
    error = None
    try:
        m = classify_spec(e["spec"], graph)
    except BroadGrantsError as ex:
        # broadGrantsCheck (security-tradeoffs.md 4.2) stops the build, but
        # the row keeps the classification without the check, so that the
        # package's broad grants and checks stay in the report next to the
        # error
        error = str(ex)
        try:
            m = classify_spec(
                {k: v for k, v in e["spec"].items() if k != "broadGrantsCheck"}, graph
            )
        except (BuildError, ContextError) as ex2:
            row.update(decision="error", reason=str(ex2), groups=[])
            return row
    except (BuildError, ContextError) as ex:
        row.update(decision="error", reason=str(ex), groups=[])
        return row
    row.update(
        decision=m["decision"],
        reason=m["reason"],
        groups=[
            {k: g.get(k) for k in dict.fromkeys((*GROUP_KEYS, *g)) if k not in MANIFEST_ONLY}
            | {"removedServices": g["dbusServices"]["removed"]}
            for g in m["groups"]
        ],
        unwrappedBins=m["unwrappedBins"],
        unwrappedMembers=m["unwrappedMembers"],
        systemUnits=m["systemUnits"],
        udevRules=m["udevRules"],
        leftOut=m["leftOut"],
        unsandboxedGui=m["unsandboxedGui"],
        chromiumSandbox=m["chromiumSandbox"],
        desktopComponents=m["desktopComponents"]["detected"],
        desktopComponentsMode=m["desktopComponents"]["mode"],
        # flatnix wrappers left alone that this configuration did not make
        # (security-tradeoffs.md 5.6)
        foreignWrappers=m["foreignWrappers"],
    )
    if error is not None:
        row.update(decision="error", reason=error, classified=m["decision"])
    return row


def exempt_name(owner):
    """The package name that `exclude` takes for a component's owner
    (`name-version`)."""
    for i, ch in enumerate(owner):
        if ch == "-" and i + 1 < len(owner) and not owner[i + 1].isalpha():
            return owner[:i]
    return owner


def wraps(r):
    """A report row whose package the classification wraps, also when
    broadGrantsCheck makes its build fail (`classified`)."""
    return r["decision"] == "wrapped" or r.get("classified") == "wrapped"


def unknown_app(g):
    """A sandboxed group on the strict profile because nothing identifies
    it (no Flathub entry, no override) and no apps.* entry touched it."""
    return (
        not g.get("passthrough")
        and g.get("method") in UNKNOWN_METHODS
        and g.get("source") == "strict"
        and not any(str(x).startswith("module:apps.") for x in g.get("layers") or [])
    )


def spawn_off_check(g, spawn):
    """The CHECK of a group whose apps.<name>.spawn asks for Spawn
    ("sandbox" or "all") while the module has not wired it (docs/spawn.md
    2.4), or None. Access from spawn.defaultAccess alone is not marked:
    it applies to every app without its own setting, and the report's
    `Spawn:` line and the module's warning already say that Spawn is off."""
    if not spawn or spawn.get("available", True):
        return None
    if g.get("passthrough") or not g.get("spawnPerApp") or g.get("spawn") not in ("sandbox", "all"):
        return None
    return "CHECK: Spawn access {} but Spawn is {}. Its Spawn calls fail".format(
        g["spawn"], spawn.get("status") or "off"
    )


def spawn_access_checks(g, spawn):
    """The CHECKs of a group whose Spawn access widens what its sandbox can
    start (docs/spawn.md 5.1, security-tradeoffs.md 3.3), with Spawn on.
    Nothing while Spawn is off: spawn_off_check covers that.

    - `all` from apps.<name>.spawn: relaunches. Access `all` from
      spawn.defaultAccess alone is not marked per app; the report's
      `Spawn:` line and the module's warning name it once.
    - `sandbox` or `all` with allowUserNamespaces: requests that join the
      app's pid namespace are refused (docs/spawn.md 5.8)."""
    if g.get("passthrough") or (spawn and not spawn.get("available", True)):
        return []
    access = g.get("spawn")
    out = []
    if access == "all" and g.get("spawnPerApp"):
        out.append(
            "NOTE: Spawn access all (apps.<name>.spawn): the app can relaunch"
            " itself with a /usr and /app of its choosing. A sub-process that"
            " confined itself can start an unconfined copy (as under Flatpak)"
        )
    if access in ("sandbox", "all") and g.get("userNamespaces"):
        out.append(
            "CHECK: Spawn with allowUserNamespaces: requests that join the app's"
            " pid namespace (EXPOSE_PIDS, SHARE_PIDS, e.g. pressure-vessel) are"
            " refused. Requests with a new pid namespace still work"
        )
    return out


def host_lines(host):
    """The report's host-level lines from facts the NixOS module passes
    (modules/nixos.nix, report only: no wrapper depends on them), or [].
    `landlockOldKernel`: the version of the configured kernel when it is
    older than 6.12 (no Landlock ABI 6) and some app or CLI sandbox uses
    Landlock (security-tradeoffs.md 1.2)."""
    old = (host or {}).get("landlockOldKernel")
    if not old:
        return []
    return [
        f"CHECK: configured kernel {old} is older than 6.12: no Landlock IPC scoping, so"
        " every app with the network reaches the host's abstract unix sockets"
        " (X server, other sandboxes, legacy D-Bus or IBus), as under Flatpak, and"
        ' apps with landlock = "require" or with x11 = "deny" and the network'
        " refuse to start"
    ]


def runtime_override_lines(on, rows):
    """The report's lines for `runtimeOverrides` (security-tradeoffs.md
    4.7), a global option: none while it is off. On: a NOTE that files
    read at launch can grant past what the report shows, and the wrapped
    apps whose writable grants reach the user's override directory, which
    could plant such a file."""
    if not on:
        return []
    lines = [
        "NOTE: runtimeOverrides is on: files in /etc/flatnix/overrides and"
        " ~/.local/share/flatnix/overrides (in the home directory of the user database,"
        " whatever $HOME and $XDG_DATA_HOME are) can grant"
        " at launch, including grants flatnix never takes from Flathub"
        " (security-tradeoffs.md 4.3). This report shows the build-time permissions:"
        " check an app's effective ones with flatnix-run --show-permissions <appId>"
    ]
    planters = [
        (r["pname"] or r["package"], g["appId"], g["overrideDirGrants"])
        for r in rows
        if r["decision"] == "wrapped"
        for g in r["groups"]
        if g.get("overrideDirGrants") and not g.get("passthrough")
    ]
    if planters:
        lines.append(
            "NOTE: these apps can write ~/.local/share/flatnix/overrides (or a directory"
            " above it) and so plant a file there that grants them more at their next launch"
            " (as with Flatpak's overrides):"
        )
        lines += ["    {!s:<40} {!s:<40} {}".format(p, a, " ".join(gr)) for p, a, gr in planters]
    return lines


def cves_lines(cves):
    """The report's line for `flatnix cves` (docs/cves.md): it says the
    command is installed and nothing else; the findings depend on the NVD
    feed at the time of the run, so they are never part of the report.
    `cves`: {command} when security.flatnix.cves.enable, or None: no line."""
    if not cves:
        return []
    return [
        "CVEs: `{}` lists known vulnerabilities per app (vulnix, matched locally, see"
        " docs/cves.md)".format(cves.get("command") or "flatnix cves")
    ]


def only_listed_lines(only_listed):
    """The report's line for `onlyListedApps` (docs/configuration.md,
    "Sandbox only some apps"): how many installed packages it leaves alone,
    which are not among the rows. `only_listed`: {leftAlone}, or None: no
    line."""
    if not only_listed:
        return []
    return [
        f"Only listed apps are sandboxed (onlyListedApps): {only_listed['leftAlone']} other"
        " packages are left as they are, unsandboxed, and not shown here. To sandbox one, set"
        " apps.<package name>.enable = true"
    ]


# what Spawn is, in the report's Spawn line (docs/spawn.md)
SPAWN_LABEL = "Spawn (apps starting sandboxed helper processes)"


def spawn_header(spawn):
    """The report's Spawn line (docs/spawn.md 2.4): what Spawn is, the
    module's Spawn status, and the default access when it is not `none`
    (5.1)."""
    line = "{}: {}".format(
        SPAWN_LABEL, spawn.get("status") or ("on" if spawn.get("available") else "off")
    )
    access = spawn.get("defaultAccess")
    if access and access != "none":
        line += f", default access {access} (every app without apps.<name>.spawn)"
    return line


def dynamic_launcher_check(g, shim):
    """The CHECK of a group with apps.<name>.dynamicLauncher (architecture.md
    6.7), or None. `shim`: the module's `flatpak` shim ({active}) or None.
    While the shim does not serve flatnix apps, the launchers the app installs
    reach the real flatpak (docs/security-tradeoffs.md 3.1, 3.5): a CHECK;
    else a NOTE: under Flatpak every app reaches the portal. One
    line: the VM tests count the lines that name the portal."""
    if not g.get("dynamicLauncher") or g.get("passthrough"):
        return None
    off = bool(shim and shim.get("active") is False)
    msg = (
        "{}: DynamicLauncher portal reachable (apps.<name>.dynamicLauncher):"
        " the app can add launchers to the menu"
    ).format("CHECK" if off else "NOTE")
    if off:
        msg += (
            ". The flatpak shim is off: the launchers it installs do not start,"
            " or start a Flatpak of the same ID (flatpakShim.enable)"
        )
    return msg


def eol_flags(g):
    """The report notes of a group whose Flathub entry is end-of-life or
    was rebased to another ID (eol-rebase; docs/updates.md 3)."""
    e = g.get("eol")
    if not e or g.get("passthrough"):
        return []
    out = []
    if e.get("rebasedFrom"):
        out.append(
            "NOTE: Flathub renamed {} to {} (end-of-life rebase{}), data in"
            " ~/.var/app/{} moves to ~/.var/app/{} at the first launch".format(
                e["rebasedFrom"],
                g["appId"],
                ": " + e["rebasedMessage"] if e.get("rebasedMessage") else "",
                e["rebasedFrom"],
                g["appId"],
            )
        )
    if e.get("rebasedTo"):
        out.append(
            "NOTE: Flathub moved {0} to {1} (end-of-life rebase). This package"
            " still uses {0}, so it keeps {0}, that entry's permissions and"
            " ~/.var/app/{0}".format(g["appId"], e["rebasedTo"])
        )
    for key in e.get("unusedEntries") or []:
        out.append(
            'CHECK: the settings in apps."{}" do not apply to this app. Flathub moved that ID to'
            " {}. Move them to apps.<name>".format(key, g["appId"])
        )
    if e.get("message"):
        out.append(
            "NOTE: end-of-life on Flathub: {}. Its Flathub permissions are no"
            " longer updated".format(e["message"])
        )
    return out


def drop_used_entries(rows):
    """Take the entries out of `eol.unusedEntries` that are for another app of
    the report: one that still has the old ID."""
    groups = [g for r in rows for g in r["groups"]]
    ids = {g["appId"] for g in groups}
    for g in groups:
        eol = g.get("eol")
        if eol and eol.get("unusedEntries"):
            eol["unusedEntries"] = [k for k in eol["unusedEntries"] if k not in ids]


def database_lines(db):
    """The report's Flathub database lines (docs/updates.md 1): when the
    DB was generated and, with the modules' reference date, how old it is.
    `db`: {meta: path of flathub-permissions.meta.json, age: the modules'
    databaseAge or None}, or None."""
    if not db:
        return []
    meta = {}
    try:
        with open(db["meta"], encoding="utf-8") as f:
            meta = json.load(f)
    except (OSError, ValueError, KeyError, TypeError):
        pass
    gen = meta.get("generated") or "unknown"
    apps = (meta.get("counts") or {}).get("apps")
    line = "Flathub database: generated {}{}".format(gen, f" ({apps} apps)" if apps else "")
    age = db.get("age")
    out = [line]
    if age and age.get("days") is not None:
        out[0] += ". {} days {} than {} ({})".format(
            abs(age["days"]),
            "older" if age["days"] >= 0 else "newer",
            age["reference"],
            age["referenceSource"],
        )
        if age.get("stale"):
            out.append(
                "    (CHECK: older than security.flatnix.databaseMaxAgeDays = {}: update"
                " the flatnix input, e.g. `nix flake update flatnix`, or refresh the"
                " database, see db/README.md)".format(age["maxDays"])
            )
    elif age is not None:
        out[0] += ", age unknown (no reference date: {})".format(
            age.get("referenceSource") or "none"
        )
    return out


def database_json(db):
    """report.json's `database`: the generation time and the age data."""
    if not db:
        return None
    gen = None
    try:
        with open(db["meta"], encoding="utf-8") as f:
            gen = json.load(f).get("generated")
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        pass
    return {"generated": gen, "age": db.get("age")}


def user_home_check(grants):
    """The NOTE of the writable home grants an apps.<name> entry added
    (docs/configuration.md, "Sharing data with unsandboxed programs"), or
    None. Which unsandboxed program uses which path is not known at build
    time, so every such grant is marked; the same grant under Flatpak
    shares the same, so it is a NOTE."""
    if not grants:
        return None
    added = _by_option(grants)
    return (
        f"NOTE: writable home grant added by {added}: unsandboxed programs that use"
        " the same paths read what the sandboxed app writes there (configuration,"
        " scripts, plugins: a way out of the sandbox). See docs/configuration.md,"
        " Sharing data with unsandboxed programs"
    )


def _compositor_ipc_grant(grant):
    """True if a runtimeDirGrants entry (a finish-args filesystem with its
    mode, or an extraBinds source) is a compositor's IPC socket."""
    fs = grant.rsplit(":", 1)[0] if grant.endswith((":ro", ":rw", ":create")) else grant
    if fs == "$XDG_RUNTIME_DIR" or fs.startswith("$XDG_RUNTIME_DIR/"):
        fs = "xdg-run" + fs[len("$XDG_RUNTIME_DIR") :]
    return compositor_ipc_filesystem(fs)


def _by_option(grants):
    """`option (grant ...); ...` of [{grant, option}] entries."""
    by_option = {}
    for x in grants:
        by_option.setdefault(x["option"], []).append(x["grant"])
    return "; ".join(f"{o} ({' '.join(v)})" for o, v in sorted(by_option.items()))


def compositor_ipc_check(grants):
    """The NOTE of the compositor IPC sockets among the runtime-directory
    grants an apps.<name> entry added (security-tradeoffs.md 4.3: Flathub's
    own grants of them are dropped; the configuration's grant is what
    Flatpak would apply), or None."""
    grants = [x for x in grants or [] if _compositor_ipc_grant(x["grant"])]
    if not grants:
        return None
    added = _by_option(grants)
    return (
        f"NOTE: compositor IPC socket: runs programs outside any sandbox. Added by {added}."
        " See docs/configuration.md, Sharing data with unsandboxed programs"
    )


def host_grants_check(grants):
    """The CHECK of the host and host-root grants of a group, from any
    layer and in any mode (security-tradeoffs.md 6.2), or None. Flatpak
    applies the same grants, but the app is then not meaningfully
    sandboxed (the raw session bus reaches host commands), so it stays a
    CHECK and the app needs a look."""
    if not grants:
        return None
    revoke = " ".join(dict.fromkeys("--nofilesystem=" + x.partition(":")[0] for x in grants))
    one = len(grants) == 1
    return (
        "CHECK: not meaningfully sandboxed: {} {} the raw session bus and the compositor,"
        " PipeWire and PulseAudio sockets in your runtime directory, even read-only"
        " (as under Flatpak)."
        " Replace {} with the directories the app needs: remove {} from"
        " apps.<name>.permissions if you added {} there, else add {} there, and"
        " --filesystem=<dir>. See docs/security-tradeoffs.md 6.2".format(
            " ".join(grants),
            "reaches" if one else "reach",
            "it" if one else "them",
            "it" if one else "them",
            "it" if one else "them",
            revoke,
        )
    )


def _host_grant(grant):
    """True if a userHomeGrants/runtimeDirGrants entry is a host or
    host-root grant (with its mode)."""
    return grant.partition(":")[0] in HOST_ROOT_FILESYSTEMS


def group_host_grants(g):
    """A group's host and host-root grants: its hostGrants, or for a
    manifest without them (an older one) those among its broadGrants, so
    that they are never left without a mark."""
    host = g.get("hostGrants")
    if host is None:
        host = [x for x in g.get("broadGrants") or [] if _host_grant(x)]
    return host


# Whole-home broad grants that are writable: the shell start-up files,
# autostart and the systemd user directories are in them
_HOME_BROAD = ("home", "xdg-config", "xdg-data", "~/.config", "~/.local", "~/.local/share")


def broad_grant_notes(grants):
    """The NOTEs of a group's broad Flathub grants (broadGrants) other
    than host and host-root, which host_grants_check marks: writable
    whole-home grants and the rest (read-only ones, host-os)."""
    write, other = [], []
    for x in grants or []:
        fs, _sep, mode = x.partition(":")
        if fs in HOST_ROOT_FILESYSTEMS:
            continue
        (write if fs in _HOME_BROAD and mode != "ro" else other).append(x)
    out = []
    if write:
        out.append(
            "NOTE: write access to your home ({}): can run code outside the sandbox"
            " (as under Flatpak). Narrow it with apps.<name>.permissions if not"
            " needed".format(" ".join(write))
        )
    if other:
        out.append(
            "NOTE: broad Flathub filesystem grant: {}. Narrow it with"
            " apps.<name>.permissions if not needed".format(" ".join(other))
        )
    return out


def secret_service_notes(grants):
    """The NOTEs of a group's grants of the session's password stores
    (manifest `secretService`, `name=policy`; security-tradeoffs.md 4.18).
    The Secret Service API and KWallet do not tell one client's secrets
    from another's, so talking to them reads every secret in an unlocked
    collection. Flatpak applies the same grant and it runs no code on the
    host: a NOTE, not a CHECK."""
    talk = [x for x in grants or [] if not x.endswith("=own")]
    own = [x for x in grants or [] if x.endswith("=own")]
    out = []
    if talk:
        out.append(
            "NOTE: Secret Service access ({}): can read every password stored in your"
            " unlocked keyrings, not only its own (as under Flatpak). If the app does not"
            " need to store passwords, add {} to apps.<name>.permissions. See"
            " docs/security-tradeoffs.md 4.18".format(
                " ".join(talk),
                " ".join(
                    dict.fromkeys('"--no-talk-name={}"'.format(x.rsplit("=", 1)[0]) for x in talk)
                ),
            )
        )
    if own:
        out.append(
            "NOTE: provides the Secret Service ({}): while it runs, the passwords other"
            " apps store go to it (as under Flatpak, a password manager does this on"
            " purpose). See docs/security-tradeoffs.md 4.18".format(" ".join(own))
        )
    return out


# why strictness = "narrowed" kept a broad grant (wrap.Plan.apply_narrowing)
NARROWING_KEPT = {
    "acknowledged": "apps.<name>.acknowledgedBroadGrants lists it",
    "no-rule": "no rule in lib/data/narrowing.json",
    "no-portal-signal": "no FileChooser portal client code found in its programs",
    "no-portal-signal-incomplete": "no FileChooser portal client code found in its programs."
    " The search was cut short",
    "granted-again": "apps.<name>.permissions grants it again",
    "revoked": "apps.<name>.permissions revokes it",
}


def narrowing_notes(n):
    """The NOTEs of strictness = "narrowed" (docs/security-tradeoffs.md
    4.14): each grant it narrowed, with its replacement, and each broad
    grant it kept, with the reason."""
    out = []
    for x in (n or {}).get("narrowed") or []:
        out.append(
            "NOTE: narrowed: {} -> {}, FileChooser portal (strictness = narrowed,"
            " evidence: {})".format(
                x["grant"],
                " ".join(x["replacement"]) or "nothing new (already granted)",
                x["evidence"],
            )
        )
    for x in (n or {}).get("kept") or []:
        out.append(
            "NOTE: not narrowed: {} ({})".format(
                x["grant"], NARROWING_KEPT.get(x["reason"], x["reason"])
            )
        )
    return out


def binary_broad_note(g, host_grants):
    """The NOTE of a group whose package says it repackages binaries
    (meta.sourceProvenance, provenance = binary) and that keeps a broad
    Flathub grant or a host grant (docs/security-tradeoffs.md 4.13), or
    None. The values are the package maintainers' metadata, not verified."""
    if g.get("provenance") != "binary" or g.get("passthrough"):
        return None
    grants = list(dict.fromkeys(list(g.get("broadGrants") or []) + list(host_grants or [])))
    if not grants:
        return None
    # only the binary short names: an older manifest may hold package text
    src = g.get("sourceProvenance")
    kinds = list(dict.fromkeys(x for x in source_types(src) or [] if x in BINARY_SOURCE_TYPES))
    return (
        "NOTE: binary app ({}) with broad grants: {}. Code nixpkgs did not build from"
        " source runs with this access (meta.sourceProvenance, set by the package's"
        " maintainers and not verified)".format(" ".join(kinds) or "binary", " ".join(grants))
    )


def group_line(g):
    """A group's line in report.txt: app ID, match method, base layer and,
    for a manifest that records it (not an older one), the provenance of
    its package (source, binary or unknown; security-tradeoffs.md 4.13)."""
    line = "    {!s:<40} method={!s:<11} source={}".format(g["appId"], g["method"], g["source"])
    if g.get("provenance"):
        # one of three words; anything else (an older or hand-made
        # manifest) is shown as unknown, never as text
        prov = g["provenance"]
        line += " provenance={}".format(
            prov if prov in ("source", "binary", "unknown") else "unknown"
        )
    return line


def runtime_dir_check(grants):
    """The NOTE of the runtime-directory grants an apps.<name> entry added
    (docs/configuration.md, "Sharing data with unsandboxed programs"), or
    None (the same grant under Flatpak reaches the same sockets). Which
    socket there belongs to which host service, and what its protocol
    allows, is not known at build time, so every such grant is marked;
    compositor IPC sockets get compositor_ipc_check instead."""
    grants = [x for x in grants or [] if not _compositor_ipc_grant(x["grant"])]
    if not grants:
        return None
    added = _by_option(grants)
    return (
        f"NOTE: runtime-directory grant added by {added}: the app can connect to the"
        " host sockets there even read-only. A host service that starts programs"
        " on request (a compositor's IPC socket) is a way out of the sandbox. See"
        " docs/configuration.md, Sharing data with unsandboxed programs"
    )


def apps_key(pname, app_id):
    """The `apps.<name>` attribute name of a group in a suggested line: the
    package name, else the app ID (a key with a dot is an app ID,
    common-options.nix `apps`), quoted where Nix needs it."""
    return nix_attr_name(pname if pname and "." not in pname else app_id)


def identity_check(g):
    """The CHECK of a Flathub match whose app ID is not confirmed and whose
    identity-gated grants were withheld (docs/security-tradeoffs.md 4.11):
    which grants, the signals that named the ID, and the line that
    confirms it."""
    withheld = g.get("identityWithheld") or []
    if not withheld or g.get("passthrough"):
        return None
    opt = g.get("identityConfirmOption") or "apps.<name>.appId"
    app_id = g.get("appId")
    # a flatnix.lib function's argument (Plan.option_name: "<function>
    # argument appId", maybe "or <overrides attribute path>")
    confirm = " or ".join(f'{o} = "{app_id}";' for o in opt.split(" or "))
    if " argument " in opt:
        confirm = "the " + confirm
    signals = ", ".join(g.get("identitySignals") or []) or "none"
    # wrap.py unconfirmed_id_layer gives the GPU in place of --device=all
    devices = (
        f" --device=all became --device={IDENTITY_DEVICE_REPLACEMENT} (the GPU only): game"
        " controllers and other input devices may stop working until the app ID is"
        " confirmed."
        if "--device=all" in withheld
        else ""
    )
    return (
        "CHECK: app ID {a} not confirmed ({m} match, signals: {s}, but {n} needed): broad"
        " grants withheld: {w}.{d} If this package is {a}, confirm it with {c}"
        " (docs/security-tradeoffs.md 4.11)".format(
            a=app_id,
            m=g.get("method") or "?",
            s=signals,
            n=CONFIRMING_SIGNALS,
            w=" ".join(withheld),
            d=devices,
            c=confirm,
        )
    )


def dependency_service_checks(g):
    """The CHECKs of a group that links packages whose session D-Bus
    services its profile hides (Plan.dependency_services), one per package,
    with the grant that reaches the host's service."""
    if g.get("passthrough"):
        return []
    by_pkg = {}
    for s in g.get("dependencyServices") or []:
        by_pkg.setdefault(s["package"], []).append(s["name"])
    key = apps_key(g.get("pname"), g["appId"])
    return [
        "CHECK: links {}, whose session D-Bus services its profile hides: {}. Flathub"
        " builds often bundle such a service under the app ID. If the app needs the"
        " host's service: apps.{}.permissions = [ {} ] (docs/troubleshooting.md)".format(
            pkg, " ".join(names), key, " ".join(f'"--talk-name={n}"' for n in names)
        )
        for pkg, names in sorted(by_pkg.items())
    ]


def _size(n):
    """A byte count in the largest unit that divides it (2G, 1536M)."""
    for unit, shift in (("T", 40), ("G", 30), ("M", 20), ("K", 10)):
        if n % (1 << shift) == 0:
            return f"{n >> shift}{unit}"
    return str(n)


def ephemeral_and_limits_notes(g):
    """NOTE lines for apps.<name>.ephemeral and apps.<name>.limits
    (docs/configuration.md, "Ephemeral runs" and "Resource limits")."""
    if g.get("passthrough"):
        return []
    out = []
    if g.get("ephemeral"):
        out.append(
            "NOTE: ephemeral (apps.<name>.ephemeral): ~/.var/app/{} is a fresh, memory-backed"
            " directory for each launch, deleted when the app exits".format(g.get("appId"))
        )
    limits = g.get("limits") or {}
    if limits:
        shown = {
            "memoryMax": _size,
            "cpuQuota": lambda v: f"{v}%",
            "ioWeight": str,
            "tasksMax": str,
        }
        out.append(
            "NOTE: resource limits (apps.<name>.limits): "
            + " ".join(f"{k}={f(limits[k])}" for k, f in shown.items() if k in limits)
        )
    return out


def zypak_hint(spawn):
    """How the report says that zypak would keep Chromium's own sandbox:
    `chromiumSandbox = "zypak"`, or, while Spawn is not wired (docs/spawn.md
    2.4, 6.4), that zypak needs it."""
    if spawn and not spawn.get("available", True):
        return 'chromiumSandbox = "zypak" would keep it but needs Spawn, which is {}'.format(
            spawn.get("status") or "off"
        )
    return 'chromiumSandbox = "zypak" keeps it'


def group_key(r, g):
    """The apps.<key> a group's CHECK and NOTE lines name: the attribute
    name the configuration sets for it (apps_key of the group's package
    name, else the row's)."""
    return apps_key(g.get("pname") or r.get("pname"), g["appId"])


def row_key(r):
    """The apps.<key> of a package-level line: the package name, quoted
    where Nix needs it (the module matches it by `lib.getName`), else the
    first group's key, else the package as the report lists it."""
    if r.get("pname"):
        return nix_attr_name(r["pname"])
    for g in r.get("groups") or []:
        return group_key(r, g)
    return r["package"]


def concrete_key(line, key):
    """`line` with the placeholder apps.<name> replaced by the group's
    apps.<key>, so that every CHECK and NOTE names what to set."""
    return line.replace("apps.<name>.", f"apps.{key}.")


def _row_lines(r, spawn=None, shim=None, starts=None, only_listed=None):
    """The report.txt lines of one package. `spawn`: the module's Spawn
    availability and default access ({available, status, defaultAccess})
    or None; `shim`: the module's `flatpak` shim ({active}) or None.
    `starts`: a list, or None; the apps.<key> of each app with a line
    that says it is likely not to start (StartCheck) is appended.
    `only_listed`: with onlyListedApps the user chose every package here,
    and the list is the way out (evaluation warns when `exclude` names one)."""
    r = PackageFacts(r)
    drop, dropping = ("exclude it", "exclude")
    if only_listed:
        drop, dropping = ("take it off the list", "taking it off the list")
    out = ["{!s:<40} {!s:<12} {}".format(r["package"], r["decision"], r["reason"] or "").rstrip()]
    if only_listed and r["reason"] == "no-gui-entry":
        out.append(
            "    (CHECK: no desktop entry of an app, so it runs UNSANDBOXED."
            " extraPackagesToWrap sandboxes it all the same, cli a command-line tool)"
        )
    if r.get("selfOptOut"):
        out.append(
            "    (CHECK: opts itself out of sandboxing (passthru.flatnixSkip)."
            " {} to acknowledge)".format(drop.capitalize() if only_listed else "List it in exclude")
        )
    foreign = r.get("foreignWrappers") or []
    if r["package"] in foreign:
        out.append(
            "    (CHECK: passed through as a flatnix wrapper that this configuration did"
            " not make. Its own files decide its sandbox. extraPackagesToWrap wraps it,"
            f" {dropping} acknowledges it)"
        )
    members = [x for x in foreign if x != r["package"]]
    if members:
        out.append(
            "    (CHECK: leaves alone flatnix wrappers that this configuration did not"
            " make: {}. Their own files decide their sandbox."
            " extraPackagesToWrap wraps them)".format(",".join(members))
        )
    if r["reason"] == "home-manager-path":
        out.append(
            "    (Home Manager's packages are wrapped by its own module: see its user's"
            " Home Manager section below, if it loads the flatnix module, or"
            " home-manager.users.<user>.home.flatnixReport)"
        )
    if r.get("unsandboxedGui") and r["reason"] != "desktop-component":
        out.append(
            "    (CHECK: system component. Its desktop entries {} stay UNSANDBOXED."
            " extraPackagesToWrap forces wrapping)".format(names(r["unsandboxedGui"], ","))
        )
    # security-tradeoffs.md 5.8
    if r.get("systemUnits"):
        out.append(
            "    (CHECK: system units {} run outside the sandbox if this package is in"
            " systemd.packages)".format(names(r["systemUnits"]))
        )
    if r.get("udevRules"):
        out.append(
            "    (CHECK: udev rules {} start programs outside the sandbox if this package is"
            " in services.udev.packages)".format(names(r["udevRules"]))
        )
    left = [x["file"] for x in r.get("leftOut") or []]
    hosts = [f for f in left if "/native-messaging-hosts/" in f]
    if len(left) > len(hosts):
        others = names(f for f in left if f not in hosts)
        out.append(
            f"    (CHECK: left out of the wrapper: {others}. systemd would run them outside"
            " the sandbox)"
        )
    if hosts:
        out.append(
            f"    (NOTE: left out of the wrapper: native messaging hosts {names(hosts)}. A"
            " browser would start their programs outside the sandbox)"
        )
    helpers = {}  # packages without an app of their own
    for b in r.get("unwrappedBins") or []:
        kind, _colon, owner = b["reason"].partition(":")
        if kind == "foreign-owner":
            helpers.setdefault(store_name(owner), []).append(b["bin"])
    for name, bins in sorted(helpers.items()):
        out.append(
            f"    (NOTE: programs of {name}, which has no app, run outside the sandbox:"
            f" {names(bins)})"
        )
    for m in r.get("unwrappedMembers") or []:
        why, name, files = m["reason"], store_name(m["package"]), m["files"]
        if why == "already-wrapped":
            # its programs and browser hosts start in its own sandbox
            files = [f for f in files if "/native-messaging-hosts/" not in f]
            if files:
                out.append(
                    f"    (CHECK: systemd can start these files of the flatnix wrapper {name}"
                    f" outside the sandbox: {names(files)})"
                )
            continue
        if not files and why in ("desktop-component", "chromium-own-sandbox"):
            continue  # these have a line of their own
        note = why in ("excluded", "builtin-exclude", "disabled", "unmatched")
        line = f"{'NOTE' if note else 'CHECK'}: {name} stays UNSANDBOXED ({why})"
        if why == "builtin-exclude":
            line += ". It is on flatnix's own exclude list"
        if files:
            line += ". systemd or a browser can start these files of it: " + names(files)
        if why.startswith("system-component:"):
            line += f". {dropping} acknowledges it"
        out.append(f"    ({line})")
    for c in r.get("desktopComponents") or []:
        if r["reason"] == "desktop-component" and c["owner"] == r["package"]:
            out.append(
                "    (UNSANDBOXED desktop component{}: {}, desktopComponents ="
                ' "sandboxed" or extraPackagesToWrap sandboxes it)'.format(
                    " with desktop entries " + names(r["unsandboxedGui"], ",")
                    if r.get("unsandboxedGui")
                    else "",
                    "; ".join(c["evidence"]),
                )
            )
        elif c.get("sandboxed"):
            if starts is not None:
                starts.append(row_key(r))
            forced = r.get("desktopComponentsMode") == "unsandboxed"
            out.append(
                "    (CHECK: desktop component {} is SANDBOXED ({}): {}. It may not work{})".format(
                    c["owner"],
                    "extraPackagesToWrap"
                    if forced
                    else "desktopComponents = {}".format(
                        r.get("desktopComponentsMode") or "sandboxed"
                    ),
                    "; ".join(c["evidence"]),
                    ""
                    if forced
                    else ". If it is your panel or launcher and you trust it,"
                    " {} runs it unsandboxed".format(
                        dropping
                        if only_listed
                        else 'exclude = [ "{}" ]'.format(c.get("pname") or exempt_name(c["owner"]))
                    ),
                )
            )
        else:
            out.append(
                "    (desktop component {} stays UNSANDBOXED: {})".format(
                    c["owner"], "; ".join(c["evidence"])
                )
            )
    if r["reason"] == "chromium-own-sandbox" or any(
        g.get("passthrough") == "chromium-own-sandbox" for g in r["groups"]
    ):
        # docs/spawn.md 6.4, chromiumSandbox = "unsandboxed-app"
        out.append(
            "    (CHECK: Chromium-family app NOT sandboxed by flatnix"
            " (chromium-own-sandbox): it keeps only its own sandbox and has full"
            f" access to your files and session. {zypak_hint(spawn)}, wrapped)"
        )
    if r.get("chromiumSandbox") and not any(
        g.get("innerSandbox") or g.get("passthrough") for g in r["groups"]
    ):
        if starts is not None:
            starts.append(row_key(r))
        out.append(
            "    (CHECK: Chromium/Electron app ({}). Its own sandbox cannot start in"
            " flatnix without zypak. It may need --no-sandbox)".format(
                ",".join(r["chromiumSandbox"])
            )
        )
    for g in r["groups"]:
        if g.get("passthrough") == "launcher:already-wrapped" and g.get("launcher"):
            out.append(
                "    launcher entries {} start an already sandboxed app: {}".format(
                    names(g.get("desktopFiles") or [], ","), "; ".join(g.get("evidence") or [])
                )
            )
            continue
        if g.get("passthrough") and g.get("launcher"):
            # loud: an app started unsandboxed through glue, or an entry the
            # configuration did not write (left alone on package-level facts)
            loud = any("UNSANDBOXED" in x for x in g.get("evidence") or []) or (
                g.get("launcherTrusted") is False
            )
            out.append(
                "    {}launcher entries {} stay UNSANDBOXED ({}): {}".format(
                    "CHECK: " if loud else "",
                    names(g.get("desktopFiles") or [], ","),
                    g["passthrough"],
                    "; ".join(g.get("evidence") or []),
                )
            )
            continue
        flags = []
        if g.get("otherBubblewrap"):
            # security-tradeoffs.md 7.3: detected from the package's files,
            # never passed through on that alone; the package's own name:
            # its apps.<name>.enable = false leaves the whole package alone
            pname = r.get("pname") or g.get("pname")
            key = nix_attr_name(pname) if pname else "<name>"
            flags.append(
                StartCheck(
                    "CHECK: starts another tool's bubblewrap sandbox ({}). Sandboxed by flatnix,"
                    " where that bubblewrap cannot start: install the plain package, or"
                    " apps.{k}.enable = false leaves only the other tool's sandbox (NOT"
                    " sandboxed by flatnix)".format("; ".join(g["otherBubblewrap"]), k=key)
                )
            )
        if (g.get("launcher") or g.get("launcherDefault")) and g.get("evidence"):
            flags.append("launcher: " + "; ".join(g["evidence"]))
        if unknown_app(g) and g.get("urlOpener"):
            # a package whose programs only hand a link or file to the
            # desktop's URL opener (scripts.url_opener): nothing of its own
            # runs in the sandbox, the opener reaches the host's apps
            # through the OpenURI portal, which the strict profile allows
            flags.append(
                "NOTE: unknown app on the strict profile, but it only hands links and files"
                " to your other apps through the OpenURI portal ({}). If it fails, grant"
                " permissions with apps.<name>.permissions".format("; ".join(g["urlOpener"]))
            )
        elif unknown_app(g):
            # a key with a dot is an app ID (common-options.nix `apps`)
            key = group_key(r, g)
            flags.append(
                "CHECK: unknown app sandboxed with the strict profile (no network, no bus"
                f" names, no host files): grant permissions with apps.{key}.permissions or"
                " {}{}".format(
                    drop,
                    ". If your configuration wrote this launcher, list its package in"
                    " security.flatnix.userLaunchers"
                    if g.get("launcherDefault")
                    else "",
                )
            )
        if g.get("source") == "strict" and g.get("heuristicCandidates"):
            # never adopted automatically (see appid.resolve step 5)
            flags.append(
                "NOTE: possible Flathub match {}. Add an alias or appId override".format(
                    ",".join(g["heuristicCandidates"][:5])
                )
            )
        line = identity_check(g)
        if line:
            flags.append(line)
        if g.get("ownIdVariants"):
            flags.append(
                "NOTE: may own its own ID {} (Flathub's ID differs only in case)".format(
                    " ".join(g["ownIdVariants"])
                )
            )
        if not g.get("passthrough"):
            for ref in g.get("refusedOwnIds") or []:
                flags.append(
                    StartCheck(
                        "CHECK: own ID {c} refused ({why}). The app runs as {a}, and an app that"
                        " registers {c} on D-Bus (GApplication, KDBusService) cannot start. Set"
                        " apps.<name>.appId to an ID the app uses that is not refused, or"
                        " {drop}".format(c=ref["id"], why=ref["reason"], a=g["appId"], drop=drop)
                    )
                )
            for c in g.get("declaredIdsNotOwned") or []:
                flags.append(
                    StartCheck(
                        "CHECK: the package declares the app ID {c} but runs as {a}: an app that"
                        " registers {c} on D-Bus (GApplication, KDBusService) cannot start."
                        " Grant --own-name={c} with apps.<name>.permissions if it does".format(
                            c=c, a=g["appId"]
                        )
                    )
                )
            if g.get("trayNameNotGranted"):
                flags.append(
                    "NOTE: its Chromium asks for the tray name"
                    " org.freedesktop.StatusNotifierItem-<pid>-<n>, which the profile does not"
                    " grant, so its tray icon falls back to XEmbed, which Wayland desktops do"
                    " not show (the same under Flatpak). Grant --own-name={} with"
                    " apps.<name>.permissions for it".format(g["trayNameNotGranted"])
                )
        flags += dependency_service_checks(g)
        if g.get("escapeGrantsDropped"):
            flags.append(
                "CHECK: host-escape grants not applied: {}. Grant them with"
                " apps.<name>.permissions if intended".format(" ".join(g["escapeGrantsDropped"]))
            )
        if g.get("escapeTrayNamesKept"):
            flags.append(
                "NOTE: tray names kept from the dropped wildcards: {}. A tray item"
                " under another name is refused: find it with FLATNIX_LOG_DBUS=session"
                " and grant that exact name with apps.<name>.permissions"
                ' ("--own-name=<name>")'.format(" ".join(g["escapeTrayNamesKept"]))
            )
        if not g.get("passthrough"):
            host_grants = group_host_grants(g)
            host = host_grants_check(host_grants)
            if host:
                flags.append(host)
            flags += broad_grant_notes(g.get("broadGrants"))
            if g.get("escapeGrantsKept"):
                flags.append(
                    "NOTE: write access to files of other programs ({}): those programs may"
                    " run code from there (as under Flatpak). Narrow it with"
                    " apps.<name>.permissions if not needed (a game launcher needs"
                    " xdg-data/umu for its runtime)".format(" ".join(g["escapeGrantsKept"]))
                )
            flags += secret_service_notes(g.get("secretService"))
            flags += narrowing_notes(g.get("narrowing"))
            note = binary_broad_note(g, host_grants)
            if note:
                flags.append(note)
            # a host grant the configuration added is a writable home and a
            # runtime-directory grant as well: the CHECK above covers it
            covered = {x.partition(":")[0] for x in host_grants}
            for c, key in (
                (user_home_check, "userHomeGrants"),
                (compositor_ipc_check, "runtimeDirGrants"),
                (runtime_dir_check, "runtimeDirGrants"),
            ):
                grants = g.get(key) or []
                line = c([x for x in grants if x["grant"].partition(":")[0] not in covered])
                if line:
                    flags.append(line)
        if g.get("innerSandboxDisabled"):
            # architecture.md 8, item 3 / spawn.md 6.4: chromiumSandbox = "disabled"
            flags.append(
                "CHECK: Chromium's own sandbox is DISABLED ({}). Renderers are"
                " isolated only by the flatnix sandbox. {}".format(
                    " ".join(g["innerSandboxDisabled"]), zypak_hint(spawn)
                )
            )
        if g.get("innerSandbox") == "zypak":
            flags.append(
                "NOTE: Chromium's own sandbox kept through zypak"
                " (renderers share a Spawn sub-sandbox)"
            )
        if g.get("gecko") and g.get("userNamespaces"):
            flags.append(
                "NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay"
                " active inside flatnix, and with allowUserNamespaces also its chroot"
                " and user/network/IPC namespaces"
            )
        elif g.get("gecko"):
            flags.append(
                "NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay"
                " active inside flatnix. Its chroot and user/network/IPC"
                " namespaces are unavailable (as on Flathub) unless"
                " apps.<name>.allowUserNamespaces is set (docs/apps.md: Firefox-based browsers)"
            )
        if g.get("userNamespaces"):
            ident = g.get("userNamespacesIdentity") or []
            flags.append(
                "CHECK: user namespaces allowed (allowUserNamespaces): more kernel attack"
                " surface. Set only for apps that build their own sandbox, e.g. Gecko-based"
                " browsers{}".format(
                    ". With chroot it can also hide or forge its /.flatpak-info towards"
                    " services that identify a directly connected client by it (PipeWire"
                    " and its PulseAudio server, Wayland compositors without the security"
                    " context), reached through: {} (docs/apps.md: Firefox-based browsers)".format(
                        " ".join(
                            # report.json keeps the raw socket name
                            "wayland (only without the security context)" if x == "wayland" else x
                            for x in ident
                        )
                    )
                    if ident
                    else ""
                )
            )
        if g.get("userNamespaces") and g.get("userNamespacesWithheld"):
            # the nix-userns:pipewire layer (docs/apps.md: Firefox-based browsers)
            flags.append(
                "NOTE: direct PipeWire socket withheld because of allowUserNamespaces"
                " ({}). Grant it again in apps.<name>.permissions".format(
                    " ".join(g["userNamespacesWithheld"])
                )
            )
        flags += eol_flags(g)
        dl = dynamic_launcher_check(g, shim)
        if dl:
            flags.append(dl)
        off = spawn_off_check(g, spawn)
        if off:
            flags.append(off)
        flags += spawn_access_checks(g, spawn)
        flags += x11_flags(g)
        if g.get("ioUring") == "deny" and not g.get("passthrough"):
            # docs/security-tradeoffs.md 1.5
            flags.append(
                "NOTE: io_uring denied (hardening.ioUring = deny): io_uring_setup"
                ' returns ENOSYS. If the app fails because of it, set apps.<name>.ioUring = "allow"'
            )
        flags += ephemeral_and_limits_notes(g)
        fhs = g.get("fhs") or {}
        if fhs.get("check"):
            # architecture.md 5.10: package bwrap options are never applied
            flags.append(
                "CHECK: FHS mode. The package's own bubblewrap options are not applied: {}".format(
                    "; ".join(fhs.get("dropped", []))
                )
            )
        check = multiarch_check(g)
        if check:
            flags.append(check)
        flags += compat_checks(g)
        if g.get("removedServices"):
            flags.append(
                "NOTE: D-Bus services removed: {}. Their names are not under the app ID, so"
                " Flatpak would not export them either. Exclude the package if it is a"
                " desktop service".format(",".join(g["removedServices"]))
            )
        if (
            starts is not None
            and not g.get("passthrough")
            and any(isinstance(x, StartCheck) for x in flags)
        ):
            starts.append(group_key(r, g))
        key = group_key(r, g)
        flags = [concrete_key(x, key) for x in flags]
        out.append(group_line(g))
        # one line per flag below its group (report_text wraps long ones)
        out += ["        " + x for x in flags]
    return out


def cmd_report(argv):
    if (bad := _no_args("report", argv)) is not None:
        return bad
    attrs = _attrs()
    entries = attrs["flatnix"]["report"]
    sections = attrs["flatnix"].get("sections") or []
    # the module's Spawn availability (docs/spawn.md 2.4), or None
    spawn = attrs["flatnix"].get("spawn")
    # host facts of the NixOS module (host_lines), or None
    host = attrs["flatnix"].get("host")
    # the module's `flatpak` shim ({active}; docs/security-tradeoffs.md
    # 3.1), or None
    shim = attrs["flatnix"].get("flatpakShim")
    # `flatnix cves` installed ({command}; docs/cves.md), or None
    cves = attrs["flatnix"].get("cves")
    # security.flatnix.onlyListedApps ({leftAlone}), or None
    only_listed = attrs["flatnix"].get("onlyListedApps")
    # the Flathub DB's generation and age (docs/updates.md 1), or None
    database = attrs["flatnix"].get("database")
    # options.runtimeOverrides of the configuration (security-tradeoffs.md 4.7)
    runtime_overrides = bool(attrs["flatnix"].get("runtimeOverrides"))
    out = attrs["outputs"]["out"]
    # the exported reference graph, as Plan keeps it (path -> references)
    graph = {n["path"]: n.get("references", []) for n in attrs.get("closure") or []}
    rows = [PackageFacts(_report_row(e, graph)) for e in entries]
    drop_used_entries(rows)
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
        if wraps(r)
        for g in r["groups"]
        if g.get("broadGrants") and not g.get("passthrough")
    ]
    # Writable home grants the configuration added (apps.<name>.permissions,
    # extraBinds): shared with the unsandboxed programs that use those paths.
    user_home = [
        {
            "package": r["package"],
            "pname": r["pname"],
            "appId": g["appId"],
            "grants": g["userHomeGrants"],
        }
        for r in rows
        if wraps(r)
        for g in r["groups"]
        if g.get("userHomeGrants") and not g.get("passthrough")
    ]
    # Runtime-directory grants the configuration added: host sockets.
    runtime_dir = [
        {
            "package": r["package"],
            "pname": r["pname"],
            "appId": g["appId"],
            "grants": g["runtimeDirGrants"],
        }
        for r in rows
        if wraps(r)
        for g in r["groups"]
        if g.get("runtimeDirGrants") and not g.get("passthrough")
    ]
    # Everything that runs unsandboxed because of a package-level signal
    # (architecture.md 5.1.1, 5.1.2): listed loudly with its evidence.
    components = [
        {"package": r["package"], "owner": c["owner"], "evidence": c["evidence"]}
        for r in rows
        for c in r.get("desktopComponents") or []
        if not c.get("sandboxed")
    ] + [
        # components started by launcher entries of another package
        {
            "package": r["package"],
            "owner": t,
            "evidence": g.get("evidence") or [],
            "desktopFiles": g.get("desktopFiles") or [],
        }
        for r in rows
        for g in r["groups"]
        if g.get("launcher") and g.get("passthrough") == "launcher:desktop-component"
        for t in g.get("launcherTargets") or []
    ]
    # Desktop components that are sandboxed (desktopComponents =
    # "sandboxed", the default): they may not work, and the report says
    # how to exempt one (`exclude`).
    sandboxed_components = [
        {
            "package": r["package"],
            "owner": c["owner"],
            "pname": c.get("pname") or exempt_name(c["owner"]),
            "evidence": c["evidence"],
        }
        for r in rows
        for c in r.get("desktopComponents") or []
        if c.get("sandboxed") and r.get("desktopComponentsMode") != "unsandboxed"
    ]
    launchers = [
        {
            "package": r["package"],
            "desktopFiles": g.get("desktopFiles") or [],
            "reason": g["passthrough"],
            "evidence": g.get("evidence") or [],
        }
        for r in rows
        for g in r["groups"]
        if g.get("passthrough")
        and g.get("launcher")
        and g["passthrough"] != "launcher:already-wrapped"
    ]
    # One app ID used by sandboxed groups of different packages: they share
    # ~/.var/app/<id>, $XDG_RUNTIME_DIR/app/<id> and the portals' permissions.
    # Two unmatched packages with the same pname get the same synthesized ID;
    # a package can also claim another's own ID. Within one package list
    # the modules refuse any shared ID, Flathub ones included (one package
    # per app ID, modules/app-index.py, docs/architecture.md 6.15); the
    # report spans the lists (the system's and the users'), where one
    # Flathub app in two of them is allowed, as a Flatpak installed
    # system-wide and per user. So Flathub matches are left out here.
    by_id = {}
    for r in rows:
        if not wraps(r):
            continue
        for g in r["groups"]:
            if not g.get("passthrough") and g.get("source") != "flathub":
                by_id.setdefault(g["appId"], set()).add(r["package"])
    shared = {i: sorted(p) for i, p in sorted(by_id.items()) if len(p) > 1}
    included = []
    for sec in sections:
        try:
            with open(os.path.join(sec["path"], "report.json"), encoding="utf-8") as f:
                rep = json.load(f)
            with open(os.path.join(sec["path"], "report.txt"), encoding="utf-8") as f:
                txt = f.read()
        except (OSError, ValueError) as ex:
            rep, txt = None, f"(cannot read {sec['path']}: {ex})\n"
        included.append((sec["label"], rep, txt))
    os.makedirs(out)
    with open(os.path.join(out, "report.json"), "w", encoding="utf-8") as f:
        f.write(
            to_json(
                {
                    "schemaVersion": 1,
                    "spawn": spawn,
                    "host": host,
                    "flatpakShim": shim,
                    "cves": cves,
                    "onlyListedApps": only_listed,
                    "database": database_json(database),
                    "runtimeOverrides": runtime_overrides,
                    "packages": rows,
                    "broadGrants": broad,
                    "userHomeGrants": user_home,
                    "runtimeDirGrants": runtime_dir,
                    "unsandboxedComponents": components,
                    "sandboxedComponents": sandboxed_components,
                    "unsandboxedLaunchers": launchers,
                    "sharedAppIds": shared,
                    "sections": [{"label": lbl, "report": rep} for lbl, rep, _t in included],
                }
            )
        )
    with open(os.path.join(out, "report.txt"), "w", encoding="utf-8") as f:
        f.write(
            report_text(
                rows,
                host=host,
                spawn=spawn,
                shim=shim,
                cves=cves,
                only_listed=only_listed,
                database=database,
                runtime_overrides=runtime_overrides,
                shared=shared,
                broad=broad,
                user_home=user_home,
                runtime_dir=runtime_dir,
                components=components,
                sandboxed_components=sandboxed_components,
                launchers=launchers,
                included=[(lbl, txt) for lbl, _rep, txt in included],
            )
        )
    return 0


# report.txt: lines longer than this wrap onto continuation lines indented
# two columns more than the line itself.
REPORT_WIDTH = 100

REPORT_LEGEND = (
    "Legend:",
    "    wrapped      sandboxed by flatnix. The indented lines are its apps (app ID, how it was",
    "                 matched, where its permissions come from)",
    "    passthrough  installed as it is, without a sandbox. The reason says why",
    "    not-wrapped  left out before classification (excluded, built-in exclude, flatnixSkip,",
    "                 already wrapped, ...)",
    "    error        the classification failed with the reason shown. The wrapper build fails",
    "    method=synthesized  no Flathub entry, alias or override matched: the app ID is made up",
    "                        from the package name (own-id: the package's own ID, not on Flathub)",
    "    source=strict       the strict profile: no network, no bus names, no host files",
    "    provenance=binary   meta.sourceProvenance: the package repackages binaries (source:",
    "                        built from source, unknown: not set). Not verified",
    "    CHECK        may stop the app working, or weaker than under Flatpak: worth a decision",
    "                 (grant, exclude or override)",
    "    NOTE         worth knowing: the same as under Flatpak, or only possible",
)


def wrap_line(line, width=REPORT_WIDTH):
    """A report line as one or more lines of at most `width` columns (a
    word or a quoted name longer than that stays whole): continuation lines are indented
    two columns more than the line."""
    if len(line) <= width:
        return [line]
    body = line.lstrip(" ")
    indent = " " * (len(line) - len(body))
    # a quoted file name stays in one piece: the rest of it would look like a
    # line of the report
    body = re.sub(r'"(?:[^"\\]|\\.)*"', lambda m: m[0].replace(" ", "\0"), body)
    lines = textwrap.wrap(
        body,
        width=width,
        initial_indent=indent,
        subsequent_indent=indent + "  ",
        break_long_words=False,
        break_on_hyphens=False,
    )
    return [x.replace("\0", " ") for x in lines] or [line]


def _section(title, note=None):
    """The header of a report.txt section (the same for every section and
    for the appended reports), and its explanation."""
    return ["", f"=== {title} ==="] + ([f"({note})"] if note else [])


def _needs_look(lines):
    """Whether a package's report lines (_row_lines) have a CHECK: a NOTE
    alone needs no decision."""
    return any("CHECK:" in x for x in lines[1:])


def likely_not_to_start(rows, spawn=None, shim=None):
    """The apps.<key> of the apps with a line that says they are likely
    not to start or to show no window (StartCheck), each once, in report
    order: the report's `Likely not to start:` line."""
    starts = []
    for r in rows:
        _row_lines(r, spawn, shim, starts)
    return list(dict.fromkeys(starts))


def report_text(
    rows,
    host=None,
    spawn=None,
    shim=None,
    cves=None,
    only_listed=None,
    database=None,
    runtime_overrides=False,
    shared=None,
    broad=(),
    user_home=(),
    runtime_dir=(),
    components=(),
    launchers=(),
    included=(),
    sandboxed_components=(),
):
    """report.txt: a summary line, the onlyListedApps line
    (only_listed_lines), the `Likely not to start:` line
    (likely_not_to_start), the Spawn, host, Flathub database, `flatnix
    cves` and runtimeOverrides lines (spawn_header, host_lines,
    database_lines, cves_lines, runtime_override_lines), a blank line, a
    legend, the packages (those with CHECK lines, an
    unsandboxed desktop component or an error first,
    then the other sandboxed ones, then the unsandboxed ones with their
    reasons; packages without a GUI entry only as a count, report.json lists
    them, but with onlyListedApps each with a CHECK), the summaries and the
    appended reports (`included`: [(label, text)]). Identical rows (a package
    listed twice) are shown once."""
    seen = set()
    starts = []
    # packages with an unsandboxed desktop component: their own lines say
    # UNSANDBOXED, and they count as needing a look
    component_packages = {c["package"] for c in components}
    look, sandboxed, other, no_gui = [], [], [], []
    for r in rows:
        key = json.dumps(r, sort_keys=True)
        if key in seen:
            continue
        seen.add(key)
        lines = _row_lines(r, spawn, shim, starts, only_listed)
        if r["decision"] == "error" or r["package"] in component_packages or _needs_look(lines):
            look.append((r, lines))
        elif r["decision"] == "wrapped":
            sandboxed.append((r, lines))
        elif r["decision"] == "passthrough" and r["reason"] == "no-gui-entry":
            no_gui.append((r, lines))
        else:
            other.append((r, lines))
    shown = look + sandboxed + other + no_gui
    n_wrapped = sum(r["decision"] == "wrapped" for r, _ in shown)
    n_errors = sum(r["decision"] == "error" for r, _ in shown)
    n_skipped = len(no_gui)
    n_other = len(shown) - n_wrapped - n_errors - n_skipped
    look_wrapped = sum(r["decision"] == "wrapped" for r, _ in look)
    look_other = len(look) - look_wrapped - n_errors
    head = [
        "Summary: sandboxed {}{}, not sandboxed {}{}, skipped {} (no GUI entry){}".format(
            n_wrapped,
            f" ({look_wrapped} need a look)" if look_wrapped else "",
            n_other,
            f" ({look_other} need a look)" if look_other else "",
            n_skipped,
            f", errors {n_errors}" if n_errors else "",
        ),
        *only_listed_lines(only_listed),
        "Likely not to start: {}".format(" ".join(dict.fromkeys(starts)) or "none"),
    ]
    if spawn is not None:
        head.append(spawn_header(spawn))
    head += host_lines(host)
    head += database_lines(database)
    head += cves_lines(cves)
    head += runtime_override_lines(runtime_overrides, rows)
    out = head + [""] + list(REPORT_LEGEND)
    if look:
        out += _section(
            "Need a look",
            "packages with CHECK lines, unsandboxed desktop components, and errors",
        )
        for _r, lines in look:
            out += lines
    if sandboxed:
        out += _section("Sandboxed")
        for _r, lines in sandboxed:
            out += lines
    if other or no_gui:
        out += _section("Not sandboxed")
        for _r, lines in other:
            out += lines
        if no_gui:
            out.append(
                f"{n_skipped} packages without a GUI entry (passthrough no-gui-entry):"
                " not listed here, report.json lists them"
            )
    # Host theming (security.flatnix.hostTheming, apps.<name>.hostTheming):
    # one summary instead of a column, since it is on for nearly every app.
    theming = {True: [], False: []}
    for r in rows:
        if not wraps(r):
            continue
        for g in r["groups"]:
            if not g.get("passthrough") and g.get("hostTheming") is not None:
                theming[bool(g["hostTheming"])].append(g["appId"])
    if theming[True] or theming[False]:
        out += _section("Host theming", "read-only host GTK/Qt themes and configuration")
        for on, label in ((True, "on"), (False, "off")):
            if theming[on]:
                out.append("    {:<4}{}".format(label + ":", " ".join(sorted(set(theming[on])))))
    if shared:
        out += _section(
            "CHECK: one app ID for several packages",
            "they share ~/.var/app/<id> and portal permissions. Give one its own appId",
        )
        keys = {r["package"]: row_key(r) for r in rows}
        for i, pk in shared.items():
            out.append(
                "    {!s:<40} {}, e.g. apps.{}.appId".format(
                    i, " ".join(pk), keys.get(pk[0], nix_attr_name(pk[0]))
                )
            )
    if broad:
        out += _section(
            "Broad filesystem grants kept from Flathub", "filesystems=home/host*, informational"
        )
        for b in broad:
            out.append(
                "    {!s:<40} {!s:<40} {}".format(
                    b["pname"] or b["package"], b["appId"], " ".join(b["filesystems"])
                )
            )
    for title, note, grants in (
        (
            "Writable home grants added by this configuration",
            "NOTE: shared with unsandboxed programs that use the same paths, as under Flatpak, see"
            " docs/configuration.md, Sharing data with unsandboxed programs",
            user_home,
        ),
        (
            "Runtime-directory grants added by this configuration",
            "NOTE: host sockets the app can connect to, as under Flatpak, see"
            " docs/configuration.md, Sharing data with unsandboxed programs",
            runtime_dir,
        ),
    ):
        if not grants:
            continue
        out += _section(title, note)
        for u in grants:
            out.append(
                "    {!s:<40} {!s:<40} {}".format(
                    u["pname"] or u["package"],
                    u["appId"],
                    " ".join(f"{x['grant']} ({x['option']})" for x in u["grants"]),
                )
            )
    if sandboxed_components:
        out += _section(
            "CHECK: Sandboxed: desktop components",
            "package-declared signals of a bar, launcher, notification daemon or other"
            ' part of the session. Sandboxed (desktopComponents = "sandboxed", the'
            " default), they may not work. {}: it then runs unsandboxed".format(
                "Take one you trust off the list"
                if only_listed
                else "Exempt one you trust with `exclude`"
            ),
        )
        for c in sandboxed_components:
            out.append(
                "    {!s:<40} {}{}".format(
                    c["owner"],
                    "; ".join(c["evidence"]),
                    "" if only_listed else ', exempt: exclude = [ "{}" ]'.format(c["pname"]),
                )
            )
    if components:
        out += _section(
            "CHECK: Unsandboxed: desktop components",
            "package-declared signals. Unsandboxed because desktopComponents ="
            ' "unsandboxed" is set (the default "sandboxed" sandboxes them)',
        )
        for c in components:
            out.append(
                "    {!s:<40} {}".format(
                    c["owner"]
                    if c["owner"] == c["package"]
                    else "{} ({} {})".format(
                        c["owner"],
                        "started by launcher entries {} of".format(names(c["desktopFiles"], ","))
                        if c.get("desktopFiles")
                        else "in",
                        c["package"],
                    ),
                    "; ".join(c["evidence"]),
                )
            )
    if launchers:
        out += _section(
            "Unsandboxed: launcher entries",
            "configuration glue, or the own commands of an unsandboxed package",
        )
        for x in launchers:
            out.append(
                "    {!s:<40} {}: {}".format(
                    names(x["desktopFiles"], ","), x["reason"], "; ".join(x["evidence"])
                )
            )
    text = "".join(w + "\n" for x in out for w in wrap_line(printable(x)))
    legend = "".join(x + "\n" for x in REPORT_LEGEND) + "\n"
    for label, txt in included:
        # another report as it is (already wrapped), without a second legend
        text += "".join(printable(x) + "\n" for x in _section(label))
        txt = txt.replace(legend, "", 1)
        text += txt if txt.endswith("\n") or not txt else txt + "\n"
    return text


def cmd_fhs_launchers(argv):
    import argparse

    class Parser(argparse.ArgumentParser):
        def error(self, message):
            self.print_usage(sys.stderr)
            self.exit(EXIT_USAGE, f"{self.prog}: error: {message}\n")

    ap = Parser(prog="flatnix-mkprofile fhs-launchers")
    for a in ("--rootfs", "--init", "--shell", "--out"):
        ap.add_argument(a, required=True)
    ap.add_argument("--given-init")
    ap.add_argument("outputs", nargs="+")
    a = ap.parse_args(argv)
    res = fhs_mod.write_launchers(a.out, a.outputs, a.rootfs, a.init, a.shell, a.given_init)
    for e in res["errors"]:
        # wrap.py fails the wrapper build with these
        log("FHS launcher {} ({}): {}".format(names(e["entries"], " "), e["path"], e["reason"]))
    return 0


COMMANDS = {
    "wrap": cmd_wrap,
    "wrap-cli": cmd_wrap_cli,
    "classify": cmd_classify,
    "parse-finish-args": cmd_parse_finish_args,
    "check-profile": cmd_check_profile,
    "report": cmd_report,
    "cli-report": cmd_cli_report,
    "fhs-launchers": cmd_fhs_launchers,
}

# One line per subcommand (docs/interfaces.md 3).
USAGE = {
    "wrap": "flatnix-mkprofile wrap [--manifest FILE]   builder of a wrapper derivation"
    " ($NIX_ATTRS_JSON_FILE). FILE gets a copy of the manifest",
    "wrap-cli": "flatnix-mkprofile wrap-cli           builder of a cli sandbox wrapper"
    " ($NIX_ATTRS_JSON_FILE)",
    "classify": "flatnix-mkprofile classify --attrs ATTRS.json   classification JSON on stdout",
    "parse-finish-args": "flatnix-mkprofile parse-finish-args [--] ARG...   one context layer"
    " as JSON. Exit 2 on invalid args",
    "check-profile": "flatnix-mkprofile check-profile [--schema S] PROFILE.json...   exit 1"
    " if a profile is invalid",
    "report": "flatnix-mkprofile report             builder of the report derivation"
    " ($NIX_ATTRS_JSON_FILE)",
    "cli-report": "flatnix-mkprofile cli-report         builder of the cli report section"
    " ($NIX_ATTRS_JSON_FILE)",
    "fhs-launchers": "flatnix-mkprofile fhs-launchers --rootfs R --init I --shell S --out O"
    " [--given-init G] OUTPUT...",
}


def usage():
    return "usage:\n{}\n       flatnix-mkprofile --help | --version\n".format(
        "\n".join("  " + USAGE[c] for c in COMMANDS)
    )


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if argv[:1] in (["-h"], ["--help"]):
        sys.stdout.write(usage())
        return 0
    if argv[:1] == ["--version"]:
        print(f"flatnix-mkprofile {VERSION}")
        return 0
    if not argv or argv[0] not in COMMANDS:
        if argv:
            sys.stderr.write(f"flatnix-mkprofile: unknown subcommand {argv[0]!r}\n")
        sys.stderr.write(usage())
        return EXIT_USAGE
    # `<subcommand> --help` before anything reads $NIX_ATTRS_JSON_FILE
    # (parse-finish-args takes any argument after `--`)
    if argv[1:2] in (["-h"], ["--help"]):
        print("usage: " + USAGE[argv[0]])
        return 0
    try:
        return COMMANDS[argv[0]](argv[1:])
    except BuildError as e:
        log(f"error: {e}")
        return 1


if __name__ == "__main__":
    sys.exit(main())
