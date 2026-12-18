# SPDX-License-Identifier: GPL-3.0-or-later
#
# `flatnix-mkprofile wrap-cli`: the builder of a cli sandbox wrapper
# (docs/cli-sandbox.md 6.4). Unlike `wrap` it classifies nothing, resolves
# no app ID and reads neither the Flathub database nor lib/data: the
# profile is the empty base context plus the entry's options, and the app
# ID is org.flatnix.cli.<name>. Nothing here knows any tool: every decision
# comes from the entry's options or from its programs (the generic
# Electron/Chromium engine detection of engine.py, docs/spawn.md 6.5).
#
# Output ($out):
#   bin/<program>                                  exec flatnix-run --profile P -- <original> "$@"
#   share/flatnix/org.flatnix.cli.<name>.profile.json
#   share/flatnix/org.flatnix.cli.<name>.closure
#   nix-support/flatnix-manifest.json              {"decision": "wrapped-cli", ...}

import copy
import json
import os
import re

from . import component as comp_mod
from . import engine as engine_mod
from .context import (
    LANDLOCK_MODES,
    MODE_CREATE,
    MODE_RO,
    MODE_RW,
    Context,
    ContextError,
    canonical_host_path,
    escape_filesystem_reason,
    parse_finish_args,
    runtime_dir_filesystem,
    runtime_dir_grants,
    strip_escape_grants,
    unparse_filesystem_flags,
    writable_home_grants,
)
from .wrap import (
    CHROMIUM_NO_SANDBOX_ARGS,
    ELECTRON_NO_SANDBOX_ARGS,
    MANIFEST_REL,
    BuildError,
    Plan,
    _sq,
    store_root,
)

NAME_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_-]{0,63}\Z")
ENV_NAME_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*\Z")
PROGRAM_RE = re.compile(r"^[^/\x00\n.][^/\x00\n]*\Z")
REL_RE = re.compile(r"^[^/\x00\n]+\Z")
# a path in a home directory, or one: yours (~/) or anyone's
HOME_SRC_RE = re.compile(r"^(~/|/home(/|\Z)|/root(/|\Z))")
# an absolute spelling of a path in a home directory, and the rest of it
ABS_HOME_RE = re.compile(r"^(?:/home/[^/]+|/root)/(.+)\Z")
# bind sources refused (after canonical_host_path): the runtime directory,
# a path in it or a directory above it; /nix, above Nix's state
REFUSED_SRC_RE = re.compile(r"^(/run(/user(/.*)?)?|/nix)\Z")


def home_spelling(p):
    """`p` (canonical) in the ~/ spelling the GUI classifiers know when it
    is an absolute path in a home directory, else `p`."""
    m = ABS_HOME_RE.match(p)
    return "~/" + m.group(1) if m else p


def escape_reason(p, mode):
    """escape_filesystem_reason for a path in any spelling of a home
    directory."""
    c = canonical_host_path(p) if p.startswith("/") else p
    return escape_filesystem_reason(c, mode) or escape_filesystem_reason(home_spelling(c), mode)


def closure_of(graph, roots):
    seen = set()
    stack = list(roots)
    while stack:
        p = stack.pop()
        if p in seen:
            continue
        if p not in graph:
            raise BuildError(f"store path {p} is not in the exported reference graph")
        seen.add(p)
        stack.extend(graph[p])
    return sorted(seen)


def select_programs(pkg_outputs, programs):
    """{name: original path} of the programs to wrap: every executable in
    the outputs' bin/ (programs = None) or exactly the listed ones."""
    found = {}
    for out in pkg_outputs:
        d = os.path.join(out, "bin")
        if not os.path.isdir(d):
            continue
        for n in sorted(os.listdir(d)):
            p = os.path.join(d, n)
            if n in found or not PROGRAM_RE.match(n):
                continue
            if os.path.isfile(p) and os.access(p, os.X_OK):
                found[n] = p
    if programs is None:
        return found
    sel = {}
    for n in programs:
        if not PROGRAM_RE.match(n):
            raise BuildError(f"programs: invalid program name {n!r}")
        if n not in found:
            raise BuildError(
                "programs: {!r} is not an executable in the package's bin/ (has: {})".format(
                    n, ", ".join(found) or "nothing"
                )
            )
        sel[n] = found[n]
    return sel


def inner_sandbox_kind(programs, own_roots, scanner=None):
    """ "electron" or "chromium" when the entry's programs run a Chromium
    host, recognised by the engine signatures in what they exec (engine.py,
    docs/spawn.md 6.5; never by package or program names), else None."""
    programs = list(programs)
    if not programs:
        return None
    e = engine_mod.detect(programs, list(own_roots), scanner or comp_mod.ExecScanner())
    return e.kind if e is not None and e.kind in ("electron", "chromium") else None


def build_permissions(spec, kind=None):
    """(layers, profile permissions, extraArgs) of a cli entry: the empty
    base context, then the options as finish-args, then `permissions`."""
    ctx = Context()
    layers = ["cli"]
    extra_args = []

    def layer(name, args):
        try:
            ctx.merge(parse_finish_args(args))
        except ContextError as e:
            raise BuildError(f"cli.{spec['name']}.{name}: {e}") from e
        layers.append("cli:" + name)

    if spec.get("network"):
        layer("network", ["--share=network"])
    if spec.get("allowSshAgent"):
        layer("allowSshAgent", ["--socket=ssh-auth"])
    if kind and not spec.get("allowUserNamespaces"):
        # the existing generic runtime detection (architecture.md 8.3); with
        # user namespaces the runtime's own sandbox can start
        if kind == "electron":
            layer("electron", ELECTRON_NO_SANDBOX_ARGS)
        else:
            extra_args = list(CHROMIUM_NO_SANDBOX_ARGS)
            layers.append("cli:chromium")
    env = spec.get("env") or {}
    perms = list(spec.get("permissions") or [])
    for k in sorted(env):
        if "=" in k or not k:
            raise BuildError(f"cli.{spec['name']}.env: invalid variable name {k!r}")
        v = env[k]
        perms.append(f"--unset-env={k}" if v is None else f"--env={k}={v}")
    if perms:
        layer("permissions", perms)
    return layers, ctx.profile_permissions(), extra_args


def plan(spec, graph):
    name = spec["name"]
    if not NAME_RE.match(name):
        raise BuildError(f"cli: invalid entry name {name!r} (^[A-Za-z_][A-Za-z0-9_-]{{0,63}}$)")
    app_id = "org.flatnix.cli." + name
    pkg = spec.get("package")
    pkg_outputs = list((pkg or {}).get("outputs", {}).values())
    extra = list(spec.get("extraPackages") or [])
    shell = spec["shell"]
    roots = pkg_outputs + extra + [store_root(shell)] + list(spec.get("closureRoots") or [])
    closure = closure_of(graph, [r for r in roots if r])
    closure_set = set(closure)
    programs = select_programs(pkg_outputs, spec.get("programs")) if pkg else {}
    if pkg and not programs:
        raise BuildError(f"cli.{name}: package {pkg['name']} has no programs in bin/ to wrap")
    for p in programs.values():
        if store_root(os.path.realpath(p)) not in closure_set:
            raise BuildError(f"{p} resolves outside the closure")

    path = []
    for p in pkg_outputs + extra:
        for bd in ("bin", "sbin"):
            d = os.path.join(p, bd)
            if os.path.isdir(d) and d not in path:
                path.append(d)
    shell_bin = os.path.dirname(shell)
    if shell_bin not in path:
        path.append(shell_bin)
    for d in spec.get("extraPath") or []:
        if d not in path:
            path.append(d)

    kind = inner_sandbox_kind(programs.values(), pkg_outputs)
    layers, perms, extra_args = build_permissions(spec, kind)
    passthrough = []
    for n in spec.get("envPassthrough") or []:
        if not ENV_NAME_RE.match(n):
            raise BuildError(f"cli.{name}.envPassthrough: invalid variable name {n!r}")
        if n not in passthrough:
            passthrough.append(n)

    c = spec["cli"]
    project_dir = c.get("projectDir", "cwd")
    if project_dir == "cwd":
        project = {"mode": "cwd", "path": None}
    elif isinstance(project_dir, str) and project_dir.startswith("/"):
        project = {"mode": "path", "path": project_dir}
    else:
        raise BuildError(f"cli.{name}.projectDir: {project_dir!r} is not cwd or a path")
    markers = list(c.get("projectRootMarkers") or [])
    for m in markers:
        if not isinstance(m, str) or m in ("", ".", "..") or any(ch in m for ch in "/\0\n"):
            raise BuildError(f"cli.{name}.projectRootMarkers: {m!r} is not a file name")
    read_only = list(c.get("projectReadOnly") or [])
    host_executed = list(c.get("protectHostExecuted") or [])

    def is_rel(r):
        return (
            isinstance(r, str)
            and REL_RE.match(r.replace("/", "x")) is not None
            and not any(x in ("", ".", "..") for x in r.split("/"))
        )

    for opt, paths in (("projectReadOnly", read_only), ("protectHostExecuted", host_executed)):
        for r in paths:
            if not is_rel(r):
                raise BuildError(f"cli.{name}.{opt}: {r!r} is not a project-relative path")
    binds = []
    for b in c.get("binds") or []:
        src = b.get("src")
        dest = b.get("dest")
        mode = b.get("mode") or "ro"
        for v in (src, dest):
            if v is not None and not (isinstance(v, str) and re.match(r"^(/|~/)[^\x00\n]*\Z", v)):
                raise BuildError(f"cli.{name}.binds: {v!r} must be absolute or start with ~/")
        if mode not in ("ro", "rw"):
            raise BuildError(f"cli.{name}.binds: mode {mode!r} is not ro or rw")
        # the runtime directory, in it or above it: every host socket there
        # and flatnix's own state (as for filesystems,
        # refused_filesystem_reason); /nix: Nix's state, the daemon socket
        if src.startswith("/") and REFUSED_SRC_RE.match(canonical_host_path(src)):
            raise BuildError(
                f"cli.{name}.binds: source {src} is the runtime directory, in it or above"
                " it, or /nix"
            )
        # paths below the bind made read-only (docs/cli-sandbox.md 5.5)
        bind_ro = list(b.get("readOnly") or [])
        for r in bind_ro:
            if not is_rel(r):
                raise BuildError(f"cli.{name}.binds ({src}): readOnly {r!r} is not a relative path")
        if bind_ro and mode != "rw":
            raise BuildError(
                f'cli.{name}.binds ({src}): readOnly needs mode = "rw"'
                " (a read-only bind is read-only as a whole)"
            )
        e = {
            "src": src,
            "mode": mode,
            "optional": bool(b.get("optional")),
            "create": bool(b.get("create")),
        }
        if dest is not None:
            e["dest"] = dest
        if bind_ro:
            e["readOnly"] = bind_ro
        binds.append(e)
    nix_daemon = bool(c.get("allowNixDaemon"))
    nix_store = "all" if nix_daemon else (c.get("nixStore") or "closure")
    portals = bool(spec.get("portals"))

    out = spec.get("out") or ("/nix/store/" + "0" * 32 + "-placeholder")
    profile_path = os.path.join(out, "share/flatnix", app_id + ".profile.json")
    closure_path = os.path.join(out, "share/flatnix", app_id + ".closure")
    if programs:
        main = (pkg or {}).get("mainProgram")
        default = [programs[main] if main in programs else programs[sorted(programs)[0]]]
    else:
        default = [shell]
    defaults = spec["profileDefaults"]
    landlock = (defaults.get("options") or {}).get("landlock", "auto")
    if landlock not in LANDLOCK_MODES:
        raise BuildError(
            f"cli.{name}.landlock: {landlock!r} is not one of {', '.join(LANDLOCK_MODES)}"
        )
    pkgm = {"name": pkg["name"] if pkg else "flatnix-cli-" + name, "outputs": {}}
    if pkg:
        for k in ("pname", "version"):
            if pkg.get(k):
                pkgm[k] = pkg[k]
        pkgm["outputs"] = dict(pkg["outputs"])
        pkgm["owner"] = pkg_outputs[0]
    profile = {
        "schemaVersion": 1,
        "appId": app_id,
        "match": {
            "source": "cli",
            "method": "cli",
            "package": pkgm,
            "desktopFiles": [],
            "alias": None,
            "layers": layers,
            "dropped": [],
        },
        "command": {
            "default": default,
            "path": path,
            "xdgDataDirs": [os.path.join(p, "share") for p in pkg_outputs + extra],
            "xdgConfigDirs": [os.path.join(p, "etc/xdg") for p in pkg_outputs + extra],
            "binaries": programs,
            **({"extraArgs": extra_args} if extra_args else {}),
        },
        "permissions": perms,
        "storeClosure": closure_path,
        "hostClosures": defaults["hostClosures"],
        "seccomp": defaults["seccomp"],
        "tools": defaults["tools"],
        "fhs": spec["fhs"],
        "flatpakInfo": defaults["flatpakInfo"],
        "options": {
            "readOnlyRoot": True,
            "waylandSecurityContext": "auto",
            "systemdScope": bool((defaults.get("options") or {}).get("systemdScope", True)),
            "documentPortal": portals,
            "a11yBus": False,
            "runtimeOverrides": False,
            "extraEnvPassthrough": passthrough,
            # nothing of the host's home beyond what the entry grants
            # (docs/cli-sandbox.md 5.12): no host theming
            "hostTheming": False,
            # Landlock IPC scoping: cli.<name>.landlock, else
            # security.flatnix.landlock (resolved by the module)
            "landlock": landlock,
        },
        "cli": {
            "name": name,
            "home": {"perProject": bool(c.get("homePerProject"))},
            "project": {
                **project,
                "rootMarkers": markers,
                "readOnly": read_only,
                "readOnlyIfPresent": host_executed,
            },
            "sessionBus": portals,
            "nixStore": nix_store,
            "nixDaemon": nix_daemon,
            "userNamespaces": bool(spec.get("allowUserNamespaces")),
            "inheritPath": bool(c.get("inheritPath")),
            "shell": shell,
            "binds": binds,
        },
    }
    for k, v in (("binSh", spec["fhs"]["binSh"]), ("usrBinEnv", spec["fhs"]["usrBinEnv"])):
        if store_root(v) not in closure_set:
            raise BuildError(f"fhs.{k} {v} is not in the closure")
    launcher = spec["launcher"]
    wrapper_shell = spec["wrapperShell"]
    exec_ = f"exec {_sq(launcher)} --profile {_sq(profile_path)} --"
    scripts = {n: f'#!{wrapper_shell}\n{exec_} {_sq(p)} "$@"\n' for n, p in programs.items()}
    manifest = {
        "manifestVersion": 1,
        "decision": "wrapped-cli",
        "reason": None,
        "appId": app_id,
        "programs": sorted(programs),
        "grants": grants(spec, nix_store),
        "innerSandboxDisabled": [
            layer for layer in layers if layer in ("cli:electron", "cli:chromium")
        ],
    }
    return {
        "profile": profile,
        "closure": closure,
        "scripts": scripts,
        "manifest": manifest,
        "profilePath": profile_path,
        "closurePath": closure_path,
    }


def grants(spec, nix_store):
    c = spec["cli"]
    g = []
    for k in ("network", "portals", "allowSshAgent", "allowUserNamespaces"):
        if spec.get(k):
            g.append(k)
    for k in ("allowNixDaemon", "inheritPath", "homePerProject"):
        if c.get(k):
            g.append(k)
    if nix_store == "all":
        g.append("nixStore=all")
    if spec.get("permissions"):
        g.append("permissions=" + " ".join(spec["permissions"]))
    return g


def report_checks(spec):
    """The CHECK lines of a cli entry in the report (docs/cli-sandbox.md
    6.1), from the generic classifiers of the GUI report (context.py,
    Plan.userns_identity_grants) applied to the entry's `permissions` and
    `binds`. Which host program uses which path or socket is not known at
    build time, so every such grant is marked."""
    name = spec["name"]
    c = spec.get("cli") or {}
    ctx = Context()
    perms = list(spec.get("permissions") or [])
    if perms:
        try:
            ctx.merge(parse_finish_args(perms))
        except ContextError as e:
            raise BuildError(f"cli.{name}.permissions: {e}") from e
    dropped = []
    strip_escape_grants(copy.deepcopy(ctx), dropped)
    escape = [d["value"] for d in dropped]
    rundir = [unparse_filesystem_flags(k, m) for k, m in runtime_dir_grants(ctx).items()]
    home = [
        unparse_filesystem_flags(k, m)
        for k, m in writable_home_grants(ctx).items()
        if unparse_filesystem_flags(k, m) not in escape
    ]
    # absolute spellings of a home directory (/home/<user>/..., /root/...,
    # /home itself), which the GUI classifiers know only as ~/...
    for k, m in ctx.filesystems.items():
        if m not in (MODE_RW, MODE_CREATE) or not k.startswith("/"):
            continue
        if not HOME_SRC_RE.match(canonical_host_path(k)):
            continue
        shown = unparse_filesystem_flags(k, m)
        if shown in escape or shown in home:
            continue
        (escape if escape_reason(k, m) else home).append(shown)
    bind_srcs = []
    for b in c.get("binds") or []:
        src, mode = b["src"], b.get("mode") or "ro"
        shown = f"bind {src} {mode}"
        bind_srcs.append(src)
        is_escape = escape_reason(src, MODE_RW if mode == "rw" else MODE_RO)
        if is_escape:
            escape.append(shown)
        if runtime_dir_filesystem(src):
            rundir.append(shown)
        # also with readOnly: the rest of the directory stays writable
        canon = canonical_host_path(src) if src.startswith("/") else src
        if mode == "rw" and HOME_SRC_RE.match(canon) and not is_escape:
            home.append(shown)
    out = []
    if escape:
        out.append(
            "CHECK: host-escape grant: {} (the tool can run code outside the sandbox"
            " through it)".format(" ".join(escape))
        )
    if rundir:
        out.append(
            "CHECK: runtime-directory grant: {} (the tool can connect to the host"
            " sockets there, even read-only)".format(" ".join(rundir))
        )
    if home:
        out.append(
            "CHECK: writable home path: {} (a host program that later runs or loads"
            " files from it runs code the tool wrote; bind read-only or use"
            " readOnly)".format(" ".join(home))
        )
    if spec.get("allowUserNamespaces"):
        pctx = ctx.profile_permissions()["context"]
        pctx["filesystems"] = list(pctx.get("filesystems") or []) + bind_srcs
        ident = Plan.userns_identity_grants(
            {"permissions": {"context": pctx}, "options": {"waylandSecurityContext": "auto"}}
        )
        if ident:
            out.append(
                "CHECK: user namespaces with {} (with chroot the tool can hide or forge"
                " its /.flatpak-info towards services that identify a directly connected"
                " client by it)".format(" ".join(ident))
            )
    return out


def cli_report(entries):
    """(report.txt, report.json) of the cli section: per entry its grants
    as the module lists them at evaluation time, then report_checks."""
    rows = []
    for e in entries:
        grants = list(e["grants"]) + report_checks(e["spec"])
        rows.append(
            {"name": e["name"], "appId": e["appId"], "package": e["package"], "grants": grants}
        )
    txt = "".join(
        "{}  {}  {}\n".format(r["appId"], r["package"], ", ".join(r["grants"])) for r in rows
    )
    return txt, {"schemaVersion": 1, "cli": rows}


def write(result, out):
    os.makedirs(os.path.join(out, "share/flatnix"))
    os.makedirs(os.path.join(out, "nix-support"))
    with open(result["closurePath"], "w") as f:
        f.write("".join(p + "\n" for p in result["closure"]))
    with open(result["profilePath"], "w") as f:
        f.write(json.dumps(result["profile"], indent=2, ensure_ascii=False) + "\n")
    with open(os.path.join(out, MANIFEST_REL), "w") as f:
        f.write(json.dumps(result["manifest"], indent=2) + "\n")
    if result["scripts"]:
        os.makedirs(os.path.join(out, "bin"))
    for n, text in result["scripts"].items():
        p = os.path.join(out, "bin", n)
        with open(p, "w") as f:
            f.write(text)
        os.chmod(p, 0o555)
    for p in (result["closurePath"], result["profilePath"], os.path.join(out, MANIFEST_REL)):
        os.chmod(p, 0o444)


def cmd_wrap_cli(attrs):
    spec = dict(attrs["flatnix"])
    out = attrs["outputs"]["out"]
    spec["out"] = out
    graph = {n["path"]: n.get("references", []) for n in attrs.get("closure") or []}
    result = plan(spec, graph)
    write(result, out)
    return result
