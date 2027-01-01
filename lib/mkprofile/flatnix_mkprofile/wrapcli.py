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
import os
import re
import select
import struct
import subprocess
import tempfile
import time

from . import component as comp_mod
from . import engine as engine_mod
from .context import (
    LANDLOCK_MODES,
    MODE_RO,
    MODE_RW,
    SHARED_LISTS,
    Context,
    ContextError,
    at_or_below,
    canonical_host_path,
    escape_filesystem_reason,
    home_filesystem,
    is_reserved_destination,
    parse_finish_args,
    runtime_dir_filesystem,
    runtime_dir_grants,
    strip_escape_grants,
    unparse_filesystem_flags,
    writable_home_grants,
)
from .store import BuildError, store_root
from .untrusted import printable, realpath, to_json
from .wrap import (
    CHROMIUM_NO_SANDBOX_ARGS,
    ELECTRON_NO_SANDBOX_ARGS,
    MANIFEST_REL,
    Plan,
    _sq,
)

NAME_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_-]{0,63}\Z")
ENV_NAME_RE = re.compile(r"^[A-Za-z_][A-Za-z0-9_]*\Z")
PROGRAM_RE = re.compile(r"^[^/\x00\n.][^/\x00\n]*\Z")
REL_RE = re.compile(r"^[^/\x00\n]+\Z")
# bind sources refused (after canonical_host_path): the runtime directory,
# a path in it or a directory above it; /nix, above Nix's state
REFUSED_SRC_RE = re.compile(r"^(/run(/user(/.*)?)?|/nix)\Z")
# host paths a bind source may not be at, under or above, as for extraBinds:
# the raw system bus, systemd's sockets, Flatpak's state, host processes,
# Nix's state (the daemon socket) and the raw X11 sockets
SYSTEM_SECRETS = tuple(SHARED_LISTS["systemSecrets"])
# what the launcher sets up itself: whole directories, and in /etc
RESERVED_DIRS = tuple(SHARED_LISTS["cliReservedDestinations"])
RESERVED_ETC = tuple(SHARED_LISTS["cliReservedEtc"])
ETC_SECRETS = tuple(SHARED_LISTS["cliEtcSecrets"])


def refused_bind_source(src):
    """Why a cli bind source is refused at build time, or None: the
    lexical half of the launcher's check (cli.rs user_bind), which repeats
    it on the resolved path, with the absolute spelling of $HOME."""
    if src.startswith("~/"):
        rel = canonical_host_path("/" + src[2:])
        if rel == "/":
            return "your whole home directory"
        if rel == "/.var" or rel.startswith("/.var/"):
            return "in ~/.var (the data of the sandboxes)"
        return None
    c = canonical_host_path(src)
    if c == "/":
        return "the whole host"
    # the runtime directory, in it or above it: every host socket there and
    # flatnix's own state (as for filesystems, refused_filesystem_reason)
    if REFUSED_SRC_RE.match(c):
        return "the runtime directory, in it or above it, or /nix"
    for s in SYSTEM_SECRETS:
        if c == s or c.startswith(s + "/") or s.startswith(c + "/"):
            return f"at, under or above {s}"
    return None


def refused_bind_dest(dest, mode):
    """Why a cli bind may not be mounted at `dest`, or None, as the launcher
    decides it (cli.rs user_bind, tests/fixtures/bind-destinations.json). Only
    the launcher knows where a `~/..` leads."""
    if dest.startswith("~/"):
        return None
    dest = os.path.normpath("/" + dest.lstrip("/"))
    if dest == "/etc":
        return "reserved (name a file or directory below /etc)"
    if dest.startswith("/etc/"):
        rel = dest[len("/etc/") :]
        for own in RESERVED_ETC:
            if at_or_below(rel, own) or at_or_below(own, rel):
                return f"reserved (flatnix sets up /etc/{own} itself)"
        host_key = rel.startswith("ssh/") and os.path.basename(rel).startswith("ssh_host_")
        if at_or_below(rel, *ETC_SECRETS) or host_key:
            return "reserved (it holds secrets of the system)"
        if mode != "ro":
            return 'in /etc, where a bind has to be read-only (mode = "ro")'
        return None
    if is_reserved_destination(dest) or at_or_below(dest, *RESERVED_DIRS):
        return "reserved (flatnix sets it up itself)"
    return None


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
    ctx, layers, extra_args = merged_context(spec, kind)
    return layers, ctx.profile_permissions(), extra_args


def merged_context(spec, kind=None):
    """(Context, layers, extraArgs) of a cli entry, as build_permissions."""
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
        # the existing generic runtime detection (architecture.md 8, item 3);
        # with user namespaces the runtime's own sandbox can start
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
    return ctx, layers, extra_args


# The client side of the Nix daemon handshake (launcher/src/run/nixdaemon.rs):
# magic, protocol 1.37 (no feature negotiation), no CPU affinity, no
# reserved space.
NIX_HELLO = struct.pack("<QQQQ", 0x6E697863, (1 << 8) | 37, 0, 0)
NIX_TRUST = ("untrusted", "inherit")


def parse_hello(data):
    """(version, trust word) of a Nix daemon's answer to NIX_HELLO; trust 0
    when the protocol predates it. ValueError when it is no such answer."""

    def word(off):
        if len(data) < off + 8:
            raise ValueError("short answer from the daemon")
        return struct.unpack_from("<Q", data, off)[0]

    if word(0) != 0x6478696F:
        raise ValueError("not a Nix daemon answer")
    proto = word(8)
    if proto >> 8 != 1:
        raise ValueError(f"unsupported daemon protocol {proto:#x}")
    minor = min(proto & 0xFF, 37)
    off, version = 16, ""
    if minor >= 33:
        n = word(off)
        if n > 256 or len(data) < off + 8 + n:
            raise ValueError("bad version string")
        version = data[off + 8 : off + 8 + n].decode("utf-8", "replace")
        off += 8 + (n + 7) // 8 * 8
    trust = 0
    if minor >= 35:
        trust = word(off)
        if trust not in (0, 1, 2):
            raise ValueError(f"unknown trust word {trust}")
    return version, trust


def probe_force_untrusted(nix, timeout=120):
    """Whether `nix` runs an untrusted daemon (`nix daemon --force-untrusted`,
    experimental feature daemon-trust-override), as (ok, why): the handshake
    against `nix daemon --stdio` on a dummy store, without configuration,
    network or state, must answer "not trusted".

    Not ok means that Nix refused the command (it exited with a status) or
    answered something else. A Nix that cannot be started on the build
    machine (a cross build, a foreign or missing binary), a probe that gets
    no answer within `timeout` seconds or one that dies of a signal says
    nothing about the feature (a loaded builder, a crash): BuildError, so
    the build fails instead of keeping the direct socket in the profile."""
    argv = [
        nix,
        "--extra-experimental-features",
        "nix-command daemon-trust-override",
        "daemon",
        "--stdio",
        "--force-untrusted",
        "--store",
        "dummy://",
    ]
    # stdin stays open until the answer is read: a daemon that sees its
    # client hang up interrupts itself before it answers
    out, err, code, hung = b"", "", None, False
    with tempfile.TemporaryDirectory() as t, tempfile.TemporaryFile() as errf:
        env = {
            "HOME": t,
            "NIX_CONF_DIR": t,
            "NIX_USER_CONF_FILES": "",
            "NIX_STATE_DIR": os.path.join(t, "state"),
        }
        try:
            p = subprocess.Popen(
                argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errf, env=env
            )
        except OSError as e:
            raise BuildError(
                f"{nix} cannot run on the build machine ({e}), so it cannot be probed"
                " for an untrusted daemon proxy. Build with a Nix that runs here"
                " (docs/cli-sandbox.md 5.9)"
            ) from None
        try:
            p.stdin.write(NIX_HELLO)
            p.stdin.flush()
            deadline = time.monotonic() + timeout
            while True:
                try:
                    parse_hello(out)
                    break
                except ValueError:
                    pass
                left = deadline - time.monotonic()
                if left <= 0 or not select.select([p.stdout], [], [], left)[0]:
                    hung = p.poll() is None
                    break
                chunk = os.read(p.stdout.fileno(), 4096)
                if not chunk:
                    break
                out += chunk
        except OSError:
            pass
        finally:
            for f in (p.stdin, p.stdout):
                try:
                    f.close()
                except OSError:
                    pass
            if hung:
                p.kill()
            try:
                code = p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                hung = True
                p.kill()
                code = p.wait()
        errf.seek(0)
        err = errf.read().decode("utf-8", "replace")
    try:
        version, trust = parse_hello(out)
    except ValueError as e:
        if hung:
            raise BuildError(
                f"{nix} daemon --force-untrusted did not answer within {timeout} s"
                " (a busy builder?). Build again"
            ) from None
        if code is not None and code < 0:
            raise BuildError(
                f"{nix} daemon --force-untrusted died of signal {-code}. Build again"
            ) from None
        lines = err.strip().splitlines()
        return False, f"{e} (exit {code}: {' '.join(lines[-3:])})"
    if trust != 2:
        return False, f"Nix {version} answered trust {trust}, not 2 (untrusted)"
    return True, f"Nix {version}"


def nix_daemon_fields(name, c, nix_probe):
    """The profile's nixDaemonTrust and nixDaemonProxy of a cli entry."""
    if not c.get("allowNixDaemon"):
        return {}
    trust = c.get("nixDaemonTrust") or "untrusted"
    if trust not in NIX_TRUST:
        raise BuildError(f"cli.{name}.nixDaemonTrust: {trust!r} is not untrusted or inherit")
    out = {"nixDaemonTrust": trust}
    nix = c.get("nixDaemonNix")
    if trust != "untrusted":
        return out
    if not nix:
        print(
            f"cli.{name}: no Nix package to run an untrusted daemon proxy with"
            " (nixPackage). The sandbox uses the daemon socket directly",
            flush=True,
        )
        return out
    ok, why = (nix_probe or probe_force_untrusted)(nix)
    if ok:
        out["nixDaemonProxy"] = nix
    else:
        print(
            f"cli.{name}: {nix} cannot run an untrusted daemon proxy ({why})."
            " The sandbox uses the daemon socket directly",
            flush=True,
        )
    return out


def plan(spec, graph, nix_probe=None):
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
        if store_root(realpath(p)) not in closure_set:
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
        if src is None:
            raise BuildError(f"cli.{name}.binds: a bind needs a src")
        for v in (src, dest):
            if v is not None and not (isinstance(v, str) and re.match(r"^(/|~/)[^\x00\n]*\Z", v)):
                raise BuildError(f"cli.{name}.binds: {v!r} must be absolute or start with ~/")
        if mode not in ("ro", "rw"):
            raise BuildError(f"cli.{name}.binds: mode {mode!r} is not ro or rw")
        why = refused_bind_source(src)
        if why:
            raise BuildError(f"cli.{name}.binds: source {src} is refused: {why}")
        # An optional source may never exist on this machine, and the tool
        # starts without it. So the launcher decides about those.
        why = None if b.get("optional") else refused_bind_dest(dest or src, mode)
        if why and dest is None:
            raise BuildError(
                f"cli.{name}.binds: {src} cannot have the same path in the sandbox,"
                f" which is {why}. Set dest to another path"
            )
        if why:
            raise BuildError(f"cli.{name}.binds: destination {dest} is {why}")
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
    io_uring = (defaults.get("options") or {}).get("ioUring") or "allow"
    if io_uring not in ("allow", "deny"):
        raise BuildError(f"options.ioUring: {io_uring!r} is not one of allow, deny")
    net_mode = private_network_mode(spec)
    if net_mode and not (defaults.get("tools") or {}).get("pasta"):
        raise BuildError(f"cli.{name}.networkMode: {net_mode!r} needs tools.pasta")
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
            # the stacked no-io-uring.bpf (hardening.ioUring or
            # cli.<name>.ioUring; docs/security-tradeoffs.md 1.5); absent = allow
            **({"ioUring": "deny"} if io_uring == "deny" else {}),
            # cli.<name>.networkMode: a private network namespace through
            # pasta, the code path of apps.<name>.network
            # (docs/cli-sandbox.md 5.7); absent = the host's namespace
            **({"network": net_mode} if net_mode else {}),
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
            **nix_daemon_fields(name, c, nix_probe),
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


NETWORK_MODES = ("host", "no-loopback", "no-lan")


def private_network_mode(spec):
    """The entry's private network mode ("no-loopback" or "no-lan") with
    `network`, else None (the host's namespace, or no network)."""
    mode = spec.get("networkMode")
    if mode is None or mode == "host":
        return None
    if mode not in NETWORK_MODES:
        raise BuildError(
            f"cli.{spec['name']}.networkMode: {mode!r} is not one of {', '.join(NETWORK_MODES)}"
        )
    if not spec.get("network"):
        raise BuildError(f"cli.{spec['name']}.networkMode: {mode!r} needs network = true")
    return mode


def grants(spec, nix_store):
    c = spec["cli"]
    g = []
    for k in ("network", "portals", "allowSshAgent", "allowUserNamespaces"):
        if spec.get(k):
            g.append(k)
    if private_network_mode(spec):
        g.append("networkMode=" + spec["networkMode"])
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
    `binds`, and from the grants the profile gets (the options and
    `permissions` merged, as build_permissions). Which host program uses
    which path or socket is not known at build time, so every such grant
    is marked."""
    c = spec.get("cli") or {}
    ctx = merged_context(spec)[0]
    granted = ctx.profile_permissions()["context"]
    out = []
    if "ssh-auth" in granted["sockets"]:
        out.append(
            "CHECK: ssh-agent (every key in it can authenticate and sign, e.g. git"
            " commits and tags)"
        )
    landlock = (spec.get("options") or {}).get("landlock") or "auto"
    # a private network mode has neither the host's abstract sockets nor
    # its loopback
    private = spec.get("networkMode") not in (None, "host")
    if "network" in granted["shared"] and landlock == "off" and not private:
        out.append(
            "CHECK: landlock = off with the network (host abstract sockets, the X"
            " server's among them, are reachable)"
        )
    dropped = []
    strip_escape_grants(copy.deepcopy(ctx), dropped)
    escape = [d["value"] for d in dropped]
    rundir = [unparse_filesystem_flags(k, m) for k, m in runtime_dir_grants(ctx).items()]
    # writable home grants, absolute spellings (/home/<user>/..., /root/...)
    # included
    home = [unparse_filesystem_flags(k, m) for k, m in writable_home_grants(ctx).items()]
    home = [x for x in home if x not in escape]
    bind_srcs = []
    for b in c.get("binds") or []:
        src, mode = b["src"], b.get("mode") or "ro"
        shown = f"bind {src} {mode}"
        bind_srcs.append(src)
        is_escape = escape_filesystem_reason(src, MODE_RW if mode == "rw" else MODE_RO)
        if is_escape:
            escape.append(shown)
        if runtime_dir_filesystem(src):
            rundir.append(shown)
        # also with readOnly: the rest of the directory stays writable
        if mode == "rw" and (src.startswith("~/") or home_filesystem(src)) and not is_escape:
            home.append(shown)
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
            " files from it runs code the tool wrote. Bind it read-only or use"
            " readOnly)".format(" ".join(home))
        )
    if spec.get("allowUserNamespaces"):
        pctx = dict(granted)
        pctx["filesystems"] = list(granted.get("filesystems") or []) + bind_srcs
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
    lines = ("{}  {}  {}".format(r["appId"], r["package"], ", ".join(r["grants"])) for r in rows)
    txt = "".join(printable(x) + "\n" for x in lines)
    return txt, {"schemaVersion": 1, "cli": rows}


def write(result, out):
    os.makedirs(os.path.join(out, "share/flatnix"))
    os.makedirs(os.path.join(out, "nix-support"))
    with open(result["closurePath"], "w") as f:
        f.write("".join(p + "\n" for p in result["closure"]))
    with open(result["profilePath"], "w", encoding="utf-8") as f:
        f.write(to_json(result["profile"]))
    with open(os.path.join(out, MANIFEST_REL), "w", encoding="utf-8") as f:
        f.write(to_json(result["manifest"]))
    if result["scripts"]:
        os.makedirs(os.path.join(out, "bin"))
    for n, text in result["scripts"].items():
        p = os.path.join(out, "bin", n)
        with open(p, "w", encoding="utf-8", errors="surrogateescape") as f:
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
