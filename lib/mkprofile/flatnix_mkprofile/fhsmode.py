# SPDX-License-Identifier: GPL-3.0-or-later
#
# FHS mode of one package (architecture.md 5.10): its launchers, the
# programs they run, and the `fhs` part of a profile. wrap.py decides with it
# which groups run in the FHS root. fhs.py reads the launchers themselves.

import json
import os

from . import component as comp_mod
from . import fhs as fhs_mod
from .store import SELF, BuildError, log, parse_drv_name, store_root
from .untrusted import nix_attr_name, realpath

# fhs.x11 (docs/security-tradeoffs.md 2.4): `declared` lets an FHS-mode app
# keep the X11 it declares under wayland-preferred; absent from the spec
# means `policy`
FHS_X11_MODES = ("policy", "declared")
FHS_X11_DEFAULT = "policy"

# FHS mode (architecture.md 5.10). nixpkgs' container-init writes this
# /etc/ld.so.conf (build-fhsenv-bubblewrap/container-init.cc); {triplet} is
# the host's multiarch triplet (fhsEnv.triplet from the platform, e.g.
# x86_64-linux-gnu, aarch64-linux-gnu: container-init always writes the
# x86_64 one). The i386 entries are the 32-bit half of multi-arch roots.
FHS_LD_SO_CONF = [
    "/lib",
    "/lib/{triplet}",
    "/lib64",
    "/usr/lib",
    "/usr/lib/{triplet}",
    "/usr/lib64",
    "/lib/i386-linux-gnu",
    "/lib32",
    "/usr/lib/i386-linux-gnu",
    "/usr/lib32",
    "/run/opengl-driver/lib",
    "/run/opengl-driver-32/lib",
]
# files read for their PT_INTERP (fhs_glibc_etc) per FHS root
FHS_INTERP_SCAN_MAX = 20000
# most fhs.glibcEtc entries the launcher accepts (launcher/src/profile.rs)
FHS_GLIBC_ETC_MAX = 8
# most fhs.launcherInits entries the launcher accepts (launcher/src/profile.rs)
FHS_LAUNCHER_INITS_MAX = 64
FHS_MULTIARCH_ARGS = ["--allow=multiarch"]
FHS_MULTIARCH_LAYER = "nix-fhs:multiarch"


def fhs_ld_so_conf(fhs_env):
    """FHS_LD_SO_CONF for the spec's host triplet."""
    return [d.format(triplet=fhs_env["triplet"]) for d in FHS_LD_SO_CONF]


class FhsMode:
    """`fhs_env`: the spec's fhsEnv, None for a package that does not run in
    FHS mode. `pkg`: the spec's package. Of a group only `owners` and
    `store_closure` are read."""

    def __init__(self, fhs_env, pkg):
        self.fhs_env = fhs_env
        self.pkg = pkg
        if self.fhs_env and self.fhs_env.get("x11", FHS_X11_DEFAULT) not in FHS_X11_MODES:
            raise BuildError(
                f"fhs.x11: {self.fhs_env['x11']!r} is not one of {', '.join(FHS_X11_MODES)}"
            )
        self.fhs_launchers = set()  # store roots of the package's own FHS bwrap scripts
        self.fhs_inits = {}  # real path of a bwrap script -> the init script it becomes
        # real path of a bwrap script -> the store programs its runScript
        # runs (fhs.init_programs), for the build-time detections
        self.fhs_programs = {}

    def find_fhs_launchers(self):
        """FHS mode: the package's launchers (bin/ entries that are its
        bubblewrap scripts) and the init script each one runs instead,
        from fhsEnv.launchers (fhs.py, built by its own derivation). The
        bubblewrap scripts are the package's own programs (owner SELF) and
        stay out of the closure (architecture.md 5.10). A launcher whose
        program cannot be told apart fails the build."""
        if not self.fhs_env:
            return
        with open(os.path.join(self.fhs_env["launchers"], "launchers.json"), encoding="utf-8") as f:
            res = json.load(f)
        if res["errors"]:
            # the `apps.<name>` / `exclude` key (lib.getName), as group_pname
            pname = self.pkg.get("pname") or parse_drv_name(self.pkg["name"])[0]
            raise BuildError(
                "FHS mode: {}: cannot tell which program these launchers of the FHS root"
                " {} run: {}. flatnix runs each launcher's own /init (its runScript)."
                " Leave the package unsandboxed: apps.{}.enable = false, exclude ="
                ' [ "{}" ], or fhs.enable = false (every FHS package)'.format(
                    self.pkg["name"],
                    self.fhs_env["rootfs"],
                    "; ".join(
                        "{} ({}): {}".format(" ".join(e["entries"]), e["path"], e["reason"])
                        for e in res["errors"]
                    ),
                    nix_attr_name(pname),
                    pname,
                )
            )
        self.fhs_inits = {ln["path"]: ln["init"] for ln in res["launchers"]}
        self.fhs_launchers = {store_root(p) for p in self.fhs_inits}
        self.fhs_programs = {
            ln["path"]: fhs_mod.init_programs(ln["packageInit"], self.fhs_env["rootfs"])
            for ln in res["launchers"]
        }

    def fhs_followed(self, progs):
        """FHS mode (architecture.md 5.10): `progs` with each of the
        package's bubblewrap scripts replaced by the store programs its
        runScript runs inside the FHS root (fhs.init_programs), or kept
        when none is found; and the store roots of the programs put in
        their place. Callers apply it to the package's own programs in FHS
        mode only (group_programs, group_engine, component_signals)."""
        fhs = getattr(self, "fhs_programs", {})
        out, roots = [], []
        for p in progs:
            ran = fhs.get(realpath(p))
            out += ran or [p]
            roots += [store_root(q) for q in ran or ()]
        return out, [r for r in dict.fromkeys(roots) if r]

    def is_fhs_group(self, g):
        return self.fhs_env is not None and SELF in g.owners

    def fhs_root_lib(self, g):
        """For a group in FHS mode, the function ExecScanner.marker_chain
        resolves a library name with when the RUNPATH does not: the store
        file the name is in the FHS root's library directories (the
        directories of its ld.so.conf, fhs_ld_so_conf, in order; followed
        inside the root, fhs.resolve_in_root), or None. None for any other
        group."""
        if not self.is_fhs_group(g):
            return None
        rootfs = self.fhs_env["rootfs"]
        dirs = fhs_ld_so_conf(self.fhs_env)
        cache = self.__dict__.setdefault("_fhs_root_libs", {})

        def lookup(name):
            if name not in cache:
                cands = [name] if name.startswith("/") else [f"{d}/{name}" for d in dirs]
                if "/" in name and not name.startswith("/"):
                    cands = []
                cache[name] = next(
                    (r for r in (fhs_mod.resolve_in_root(rootfs, c) for c in cands) if r), None
                )
            return cache[name]

        return lookup

    def fhs_x11_declared(self, g):
        """fhs.x11 = "declared" applies to the group: it runs in FHS mode
        (docs/security-tradeoffs.md 2.4)."""
        return self.is_fhs_group(g) and self.fhs_env.get("x11", FHS_X11_DEFAULT) == "declared"

    def fhs_glibc_etc(self, rootfs, closure):
        """<loader store path>/etc of the dynamic loaders the FHS root's
        libraries name: the PT_INTERP of every ELF file in the root's
        ld.so.conf directories (glibc's libc.so.6 names its own ld.so, 64-
        and 32-bit). That ld.so reads <its store path>/etc/ld.so.cache
        (nixpkgs' glibc), where nixpkgs' FHS bwrap links the root's cache.
        Found from the files, not from store names (no per-package
        knowledge, docs/cli-sandbox.md 2)."""
        closure = set(closure)
        roots = set()
        budget = FHS_INTERP_SCAN_MAX
        seen = set()
        for d in fhs_ld_so_conf(self.fhs_env):
            top = realpath(rootfs + d)
            # the root's aliases (lib -> /usr/lib) are absolute links inside
            # the root: they resolve outside the store (and name directories
            # scanned anyway). A directory linked into the store (buildEnv
            # links a directory only one package provides) is scanned.
            if not store_root(top) or top in seen or not os.path.isdir(top):
                continue
            seen.add(top)
            for name in sorted(os.listdir(top)):
                if budget <= 0:
                    break
                real = realpath(os.path.join(top, name))
                if not store_root(real) or not os.path.isfile(real):
                    continue
                budget -= 1
                interp = comp_mod.elf_interp(real)
                # a non-store interpreter (/lib/ld-linux.so.2) is one of the
                # root's own loader links, whose libc is in these directories
                if interp and store_root(interp):
                    root = store_root(realpath(interp))
                    if root in closure:
                        roots.add(root)
        if budget <= 0:
            log(f"FHS root {rootfs}: PT_INTERP scan stopped after {FHS_INTERP_SCAN_MAX} files")
        out = []
        for r in sorted(roots):
            etc = os.path.join(r, "etc")
            if os.path.isdir(etc) and not os.path.islink(etc):
                out.append(etc)
        if not out:
            log(
                f"warning: FHS root {rootfs}: no library names a store loader with an"
                " etc/ directory. Its programs get no ld.so.cache (fhs.glibcEtc is empty)"
            )
        return out

    def fhs_dropped(self):
        """extraBwrapArgs / extraPreBwrapCmds of the package: never applied
        (architecture.md 5.10). Returns (entries, needs_check)."""
        fe = self.fhs_env
        out = []
        check = False
        for a in fe.get("extraBwrapArgs") or []:
            # no entry is treated as known or harmless: which options a
            # package sets is package knowledge (no per-tool tables,
            # docs/cli-sandbox.md 2), so every one is listed and makes the
            # report say CHECK
            norm = " ".join(a.split())
            check = True
            out.append(
                f"extraBwrapArgs {norm}: not applied: a package does not pick its own"
                " sandbox grants. Use apps.<name>.extraBinds or permissions"
            )
        if (fe.get("extraPreBwrapCmds") or "").strip():
            check = True
            out.append("extraPreBwrapCmds: not run (host commands outside the sandbox)")
        return out, check

    @staticmethod
    def fhs_multiarch_filter(profile):
        """True when FHS mode's multiarch grant is in effect after the user's
        overrides: the root's metadata, not the user, turned on the multiarch
        seccomp filter, which (as in Flatpak) also stops filtering socket
        families (seccomp/README.md). The report says CHECK."""
        layers = (profile.get("match") or {}).get("layers") or []
        feats = ((profile.get("permissions") or {}).get("context") or {}).get("features") or []
        on = any(f == "multiarch" or f.startswith("if:multiarch:") for f in feats)
        return FHS_MULTIARCH_LAYER in layers and on

    def fhs_profile(self, g):
        fe = self.fhs_env
        dropped, _check = self.fhs_dropped()
        glibc_etc = self.fhs_glibc_etc(fe["rootfs"], g.store_closure)
        if len(glibc_etc) > FHS_GLIBC_ETC_MAX:
            # the launcher refuses such a profile at run time: fail the build
            raise BuildError(
                f"FHS root {fe['rootfs']}: {len(glibc_etc)} loaders found"
                f" (at most {FHS_GLIBC_ETC_MAX}): {', '.join(glibc_etc)}"
            )
        return {
            "rootfs": fe["rootfs"],
            "init": fe["init"],
            "ldSoConf": fhs_ld_so_conf(fe),
            "glibcEtc": glibc_etc,
            "launcherInits": self.fhs_launcher_inits(g),
            "multiArch": bool(fe.get("multiArch")),
            "dropped": dropped,
        }

    def fhs_launcher_inits(self, g):
        """fhs.launcherInits: {path of a bubblewrap script of the package:
        the init script that launcher becomes}. The bubblewrap scripts are
        not in the sandbox; the launcher links each path to its init, so a
        program that reaches a launcher by its path still runs it: a
        makeWrapper or makeBinaryWrapper program around a launcher execs
        `bin/.<name>-wrapped`, a link to the bubblewrap script, and other
        scripts of the package may name it too. The link points at a script
        that is already in the closure: nothing is added to the sandbox."""
        closure = set(g.store_closure)
        inits = {
            script: init
            for script, init in sorted(self.fhs_inits.items())
            if store_root(script) not in closure and store_root(init) in closure
        }
        if len(inits) > FHS_LAUNCHER_INITS_MAX:
            # the launcher refuses such a profile at run time: fail the build
            pname = self.pkg.get("pname") or parse_drv_name(self.pkg["name"])[0]
            raise BuildError(
                f"FHS mode: {self.pkg['name']}: {len(inits)} bubblewrap scripts"
                f" (at most {FHS_LAUNCHER_INITS_MAX}). Leave the package unsandboxed:"
                f' apps.{nix_attr_name(pname)}.enable = false, exclude = [ "{pname}" ],'
                " or fhs.enable = false (every FHS package)"
            )
        return inits
