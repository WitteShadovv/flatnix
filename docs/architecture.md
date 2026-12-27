# flatnix architecture

This document describes how flatnix turns a package into a sandboxed app:
the threat model, the decisions the wrapper builder makes at build time and
the decisions the launcher makes at launch time. Together with
`docs/profile-schema.md`, `launcher/profile.schema.json` and
`docs/interfaces.md` it describes what the code does. Where flatnix departs
from Flatpak, the text says so and gives the reason. If code and these
documents disagree, that is a bug in one of them: fix it or report it.

flatnix is licensed under GPL-3.0-or-later (`LICENSE`). Code ported from
Flatpak (LGPL-2.1-or-later) keeps Flatpak's copyright headers and is
distributed under GPL-3.0-or-later, as section 3 of the LGPL-2.1 permits.
The one exception is `seccomp/src/flatpak-syscalls-private.h`, a verbatim
upstream copy that keeps its LGPL-2.1-or-later notice
(`seccomp/COPYING.LGPL-2.1`). Do not copy code from NixPak (EUPL-1.2),
nix-bwrapper (GPL-3) or jail.nix (GPL-3). Reimplementing their ideas is
fine.

"Flatpak behaviour" means Flatpak at commit
`7f83d9ed987b3bc00aeff005cca4ff7df09f635a` (1.19.5 development). Where the
1.18.6 release differs, the text says which one flatnix follows. Upstream
code is cited by file and function at that commit (`common/flatpak-run.c`,
`common/flatpak-run-dbus.c`, `common/flatpak-context.c`).

## Overview

1. **At evaluation time** the module hooks the package-list options with an
   `apply` that replaces each package with a wrapper derivation. There is no
   import-from-derivation (IFD). Packages without a GUI get a wrapper too,
   and the builder turns it into plain symlinks.
2. **At build time** the wrapper builder, `flatnix-mkprofile`, classifies
   the package (GUI app, terminal tool, system or desktop component,
   launcher or bundle). It resolves the Flathub app ID from metainfo,
   desktop file IDs and a curated alias table, merges the Flathub
   permissions with your overrides, and writes a JSON profile and the app's
   store closure. It rewrites every launch point (`bin/*`, `.desktop` files,
   D-Bus services, systemd user units, autostart entries) to go through the
   launcher. What the host reads from the wrapper, such as desktop entries
   and D-Bus service files, is filtered by Flatpak's export rules (§5.4.1).
3. **At launch** the launcher, `flatnix-run`, reads the profile. It sets up
   the instance directory under `$XDG_RUNTIME_DIR/.flatpak/` and a real
   `/.flatpak-info`, starts `xdg-dbus-proxy` in its own `bwrap`, creates the
   Wayland security context (engine `org.flatpak`) and the document portal
   mount, and passes Flatpak's seccomp filter (byte-identical on x86_64
   and aarch64, checked in CI; §7).
   Then it executes `bwrap`, which mounts only the store paths the app
   needs.

§3 shows the data flow, and §7 is the parity table with Flatpak.

## 1. Goal and threat model

`security.flatnix.enable = true` makes every GUI application installed through
`environment.systemPackages`, `users.users.*.packages` or Home Manager
`home.packages` start in a bubblewrap sandbox that is equivalent to
`flatpak run` in its mechanics:

* the same `bwrap` namespaces, mount layout and argument order;
* Flatpak's seccomp filter, byte-identical on x86_64 and aarch64 (checked
  in CI by `seccomp-flatpak-parity`, §7);
* a D-Bus proxy (session, system and a11y buses) running in its own `bwrap`
  that carries the same `/.flatpak-info`;
* a full `/.flatpak-info`, plus a real instance directory in
  `$XDG_RUNTIME_DIR/.flatpak/<numeric id>/`, so xdg-desktop-portal, mutter or
  gnome-shell and `flatpak ps` treat the app as a Flatpak;
* per-app data in `~/.var/app/<appId>`;
* permissions taken from the app's Flathub build metadata, written for
  Flathub's build and applied to the nixpkgs one;
* the strict profile for wrapped apps without a Flathub match.

Not every GUI application is wrapped. System and desktop components, the
built-in excludes (terminals, editors and IDEs, file managers and others)
and anything installed or started outside those package lists run
unsandboxed
([What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed)).
The app ID comes from strings the package ships, not from a signed remote
(§5.2).

The applications themselves are not rebuilt. flatnix adds one small wrapper
derivation per package.

Attacker model: the application code is untrusted. Everything outside the
sandbox is trusted: the launcher, `bwrap`, xdg-dbus-proxy, the portals, and
other host processes running as the same user. Anything a host process could
already do as the user is not a flatnix vulnerability. Examples: running
`flatnix-run` with a custom profile, or claiming an app ID towards the
portals.

The contents of a sandboxed package count as app code too. A package that
the module sandboxes must not get code run outside the sandbox through the
files it ships (units, autostart entries, shell start-up scripts, plugins
that host programs load), and must not pick its own identity or
permissions. Flatpak ties an app ID to the remote that signed the app.
flatnix cannot, so it applies these rules (§5.2, §5.3, §5.4):

* A Flathub entry is adopted only when a second signal of the package
  (its program names, package name or homepage) corroborates it, and its
  broad grants (the home directory, the host, `--device=all`) only when
  three signals do or the user set the ID. The signals come from the same
  package as the ID, so this stops accidental matches, not a package built
  to look like another app. An ID that belongs to a Flathub
  app is never taken as a package's own ID. A package's own ID must not lie in a reserved
  bus-name namespace (`org.freedesktop` and others, §5.2) or above a
  Flathub ID. At launch, an ID that only the package claims is refused
  while a real Flatpak with that ID is installed, or while another program
  owns a bus name below it (the app may own `<appId>.*`).
* Grants in the Flathub database that amount to running code on the host
  are not taken from it (§5.3): `org.freedesktop.Flatpak`,
  `org.freedesktop.systemd1`, desktop-shell and compositor services on the
  session bus, unfiltered buses, container and VM engine sockets, and
  writable locations whose contents host programs run or load. They need
  an explicit `apps.<name>.permissions` entry, and the report flags them.
  The list is a denylist of known host-side mechanisms, so it cannot be
  complete: review the report's `NOTE` and `CHECK` lines for apps you do
  not trust.
* `filesystems=home` or `host` read-write, and whole `xdg-config` or
  `xdg-data` read-write, remain as powerful as in Flatpak: the app can edit
  the user's shell start-up files. The report lists them as broad grants.

Host theming (§6.13, on by default) departs from Flatpak in the other
direction. Every sandbox can read the host's GTK themes, KDE colour
schemes, the theme data of the selected Qt plugins, the icon and cursor
themes in the home directory, and the toolkit configuration (`gtk-3.0`,
`gtk-4.0`, `kdeglobals`, the selected Qt configuration). Flatpak shows
these only with a `--filesystem` grant. A Qt app also loads the
platform-theme and style plugins the host selects, from the store paths of
the host's Nix profiles. All of it is read-only. Symlinks are followed only
into the store and the user's theme directories, code comes only from the
store, and GTK's private state (`bookmarks`, `servers`) is left out.
`hostTheming = false` gives Flatpak's behaviour.

Three decisions rest on what a package declares, so the package author
controls them.

The system-component decision (§5.1 rule 3): a package that ships a session
file, a portal backend, a system D-Bus service, a pkexec action or a system
unit that starts its own programs is not sandboxed. The build log and the
report flag such packages when they also have launcher entries.

The desktop-component decision (§5.1.1) works the same way. Its signals
are privileged Wayland protocol client code, a graphical-session user unit
and a session-infrastructure D-Bus service. The package declares all of
them, so a malicious package could use them to escape the sandbox. The
units and D-Bus services must start the package's own programs. The
Wayland signal is read from the programs the package runs, which may
include another package's program that one of its scripts names (the
evidence then shows that chain). Two interface names in a binary are
trivial to forge. So by default (`desktopComponents = "sandboxed"`) the
signals only report: a detected component is sandboxed, and the report
lists it with its evidence and the `exclude` entry that exempts it in a
section of its own. Only `desktopComponents = "unsandboxed"` lets them
leave a package unwrapped.

The Chromium-family decision (§8.3, spawn.md §6.5) is the third. Its
signal is two names that Chromium's setuid-sandbox host reads
(`CHROME_DEVEL_SANDBOX` and `SBX_CHROME_API_PRV`) in a program the group
runs, and they are trivial to forge. Under
`chromiumSandbox.browsers = "unsandboxed-app"` such a group is not wrapped
(reason `chromium-own-sandbox`). That is the default whenever
`spawn.available` is false:

* Home Manager without Spawn;
* library users;
* a NixOS host with `services.flatpak.enable` and no explicit Spawn choice
  (spawn.md §6.4);
* Home Manager inside NixOS when the NixOS side has
  `security.flatnix.enable = false` (the Home Manager module then warns at
  evaluation).

The programs a group runs are its executables, its entries' `Exec` targets
and the store paths their wrappers exec. A path that a wrapper only names
(an environment value, an argument) is not one. A binary wrapper's exec
target is the first argument of the `makeCWrapper` command that
makeBinaryWrapper embeds in it. Without that command, its `setenv()` values
cannot be told apart from its exec target, so they count. A large program
of the package's own outputs also counts when a program of that chain
names its file name after a `/` (vendor launch scripts: `"$HERE/brave"`).

With `zypak` or `disabled`, a forged signal weakens nothing: the group
stays wrapped, and zypak only adds Spawn `sandbox` sub-sandboxes, which are
a subset of the caller (spawn.md §5). The mitigations: the report marks
every such passthrough `CHECK`, and the manifest's `engine` field gives the
evidence (signature and exec chain).
`chromiumSandbox.browsers = "disabled"` (or `"zypak"`) keeps every
detected browser wrapped, and `apps.<name>.chromiumSandbox` does so for
one app.

Launcher-only packages (§5.1.2) are the opposite case: a package's own
attributes never make it trusted. A launcher entry gets an app's identity,
or is left alone because its target is not sandboxed, only when every
command it runs (main `Exec` and every action) is one of the target
package's own entries' commands. It can then do nothing the target's own
entries cannot. Anything more is trusted only when the user's
configuration vouches for the launcher:

* Home Manager's `xdg.desktopEntries`, matched by name, only for a
  local-only `makeDesktopItem` output, and only if the entry says what the
  configuration wrote (its commands, `Name`, `Icon` and `Path`);
* `security.flatnix.userLaunchers`, matched by store path.

`preferLocalBuild`, `allowSubstitutes` and the derivation name are declared
by the package and say nothing about who wrote it. The report marks `CHECK`
every entry left alone on package-level facts alone, without the
configuration vouching for it.

Every trade-off of this model (what it is, the risk, the default, who is
affected, how to choose, the recommended configuration and the evidence)
has an entry in [`security-tradeoffs.md`](security-tradeoffs.md). A
trade-off added to this document belongs there too.

Every component keeps these security invariants, and tests check them:

| # | invariant |
|---|---|
| I1 | No sandbox gets a D-Bus socket (session, system or a11y) unless its `/.flatpak-info` and `bwrapinfo.json` are in place. This is fail-closed: on error, abort the launch. Never drop to an unproxied or unidentified bus. |
| I2 | xdg-dbus-proxy always runs inside its own `bwrap` that carries `/.flatpak-info` (Flatpak's `add_bwrap_wrapper` in `common/flatpak-run-dbus.c`). A bare host proxy would make the portal treat the app as a host app. |
| I3 | `/.flatpak-info` is placed with `--perms 0600 --file FD` followed by `--ro-bind-data FD`, never with a bind of a host file. The app can never write to `$XDG_RUNTIME_DIR/.flatpak` or `$XDG_RUNTIME_DIR/.dbus-proxy`. |
| I4 | `--unshare-user --disable-userns` whenever `bwrap` is not setuid, except for the user-namespace profiles below. A seccomp filter is always loaded, and a missing filter file is a hard error. There is never a writable bind on `/`. |
| I5 | Only the store paths in the closure are mounted, never the whole `/nix/store`, unless the profile is a cli profile with `cli.nixStore = "all"`; then `/nix/store` is bound read-only as a whole (never `/nix/var` except the daemon socket directory with `cli.nixDaemon`). `/run/current-system/sw`, `/run/wrappers` and `/etc/static` are not exposed. The one mount onto store subpaths is FHS mode's read-only tmpfs over `<glibc>/etc` (§6.14). |
| I6 | The `.ref` of the instance stays fcntl-locked for the whole life of the sandbox. The launcher holds the lock until it execs `bwrap`, and `bwrap` holds it from `--lock-file` on. |
| I7 | The environment is built from an allowlist (§6.6). Host variables never pass through unless the allowlist names them. |
| I8 | When the wrapper builder cannot classify something, the result is "sandboxed with the strict profile" or "passthrough with a recorded reason". A wrapper must never run an app unsandboxed while claiming that it sandboxes it. |

The exception to I4: a cli profile with `cli.userNamespaces = true`, or a
GUI profile with `options.userNamespaces = true`
(`apps.<name>.allowUserNamespaces`, opt-in only), omits `--disable-userns`
and loads a flatnix-only seccomp variant instead of Flatpak's filter:

* `userns` for cli profiles: namespaces, `chroot` and the mount syscalls a
  nested bubblewrap needs (docs/cli-sandbox.md 5.10);
* `nsnomount` for GUI profiles: namespaces and `chroot` only; `mount`,
  `umount`, `umount2` and `pivot_root` stay blocked.

Both variants also refuse netfilter configuration, which only a process
with a network namespace of its own can use: `socket(AF_NETLINK, *,
NETLINK_NETFILTER)` (`EAFNOSUPPORT`) and `setsockopt` of the x_tables
replace and add-counters options at `SOL_IP` and `SOL_IPV6` (`EPERM`).
With `multiarch` these rules are left out, like Flatpak's socket family
rules ([seccomp/README.md](../seccomp/README.md)). Because seccomp does
not see requests submitted through an io_uring ring, both variants also
refuse `io_uring_setup`, `io_uring_enter` and `io_uring_register`
(`ENOSYS`, as `clone3`), with `multiarch` too.

The GUI option costs kernel attack surface and an app identity that a
chrooted process can hide or forge towards services that read
`/proc/<pid>/root/.flatpak-info`.
[Firefox-based browsers](apps.md#firefox-based-browsers) weighs this with
its evidence. Sub-instances that would join such a sandbox's user
namespace (Spawn `EXPOSE_PIDS` or `SHARE_PIDS`) are refused, since
`--assert-userns-disabled` cannot hold there.

Sandboxes for command-line tools (`security.flatnix.cli.*`, a profile with
a `cli` object) use the same launcher and invariants, with the two scoped
exceptions above (I4, I5) and the invariants C1-C5 of
[`cli-sandbox.md`](cli-sandbox.md) §4.5: project-root refusals, no session
access unless granted, private homes hidden from other sandboxes,
read-only project paths and an environment allowlist. That document
specifies cli mode.

## 2. Components

| path | component | language |
|---|---|---|
| `launcher/` | `flatnix-run` (runtime launcher) and `flatnix-profile-tool` (debug: the Rust finish-args parser and a semantic profile check). One Cargo package, crate `flatnix`, with the library module `context` (a port of flatpak-context.c). | Rust |
| `launcher/profile.schema.json` | JSON Schema of the profile | JSON |
| `lib/` | `wrapPackage` and related functions (Nix), curated data in `lib/data/*.json`, and the wrapper builder `flatnix-mkprofile` in `lib/mkprofile/` | Nix, Python (standard library only) |
| `modules/nixos.nix` | NixOS module `security.flatnix` | Nix |
| `modules/home-manager.nix` | Home Manager module | Nix |
| `modules/common-options.nix`, `modules/wrap.nix` | option declarations and the wrap and warning code shared by both modules | Nix |
| `seccomp/` | port of Flatpak's `setup_seccomp()`, 48 pre-generated `.bpf` files (Flatpak's 16, plus 16 each with the flatnix-only flags `userns` and `nsnomount`) | C, Nix |
| `db/` | Flathub database and scraper | Python, JSON |
| `tests/vm/` | NixOS VM tests | Nix, Python |
| `tests/probe/` | static probe and `compare.py` differential harness | C, Python |
| `tests/flake-checks.nix` | integration checks (seccomp behaviour, database consistency, lib suite, module evaluation, consumer system) | Nix |
| `flake.nix` | wiring | Nix |

The wrapper builder is written in Python (`lib/mkprofile`, standard library
only), not in Rust next to the launcher. A wrapper build then needs only
`python3`, not the compiled launcher, and the rewriting code (desktop
files, units, key files) is much shorter. The cost is two ports of
`flatpak-context.c` instead of one shared parser. Both mirror Flatpak's own
permission test cases, and the lib test suite runs
`flatnix-run --check-profile` on generated profiles.

The other directories define these interfaces:

* **seccomp**: `seccomp/filters.nix` builds a directory containing
  `base.bpf`, or the enabled flags joined with `-` in the fixed order
  `devel, multiarch, bluetooth, canbus`, followed by at most one of the
  flatnix-only flags `userns` and `nsnomount` (examples: `devel.bpf`,
  `multiarch-bluetooth.bpf`, `devel-multiarch-bluetooth-canbus.bpf`,
  `devel-nsnomount.bpf`). `passthru.pathFor { devel = true; ... }` and
  `passthru.flatpakArch` are available. The launcher computes the file name
  from the context features with the same rule (§6.5).
* **db**: `pkgs.callPackage ./db {}` gives a derivation with
  `$out/share/flatnix/{flathub-permissions,flathub-runtimes,desktop-id-index,flathub-permissions.meta}.json`.
  The entry schema is in `db/README.md` (schemaVersion 1). flatnix reads the
  JSON files at build time in `flatnix-mkprofile`. Nix never parses them at
  eval time on the wrapping path (4 MB `fromJSON` per evaluation is too slow,
  and it is not needed). The modules' diagnostic warnings (§4.4) are the one
  exception: they read the Flathub database only when `warnings` is evaluated.
* **probe**: `pkgsStatic.callPackage ./tests/probe/package.nix {}`.
  `run-flatnix.sh` exports `FLATNIX_PROBE` and `FLATNIX_PROBE_DIR`. See the
  probe hook in `docs/interfaces.md` §2.4.

## 3. Data flow

```text
 EVAL (pure, no IFD)                    BUILD (one runCommand per package)                       LAUNCH (host, per start)
 ───────────────────                    ───────────────────────────────────                     ─────────────────────────
 environment.systemPackages ─┐          wrapper drv "flatnix wrapper of <pkg.name>"             $out/bin/<x> (sh script)
 users.users.*.packages ─────┼─ apply ─▶  inputs: pkg outputs, exportReferencesGraph,              │ exec flatnix-run --profile P -- <orig x> "$@"
 HM home.packages ───────────┤  = map     db JSON, spec.json (overrides, policy,                  ▼
 services.dbus.packages ─────┘  wrap      tool paths, seccomp dir, flatpak-info consts)        flatnix-run
   (wrap is identity for                  │                                                     1. read P (profile.json) + /etc/flatnix/host.json
    non-drv, flatnixSkip,                 ▼                                                     2. GC stale .flatpak/<id>, allocate numeric id
    home-manager-path, excluded,        flatnix-mkprofile wrap                                  3. write info, run-environ, pid; open bwrapinfo.json
    already-wrapped)                      ├─ classify (GUI? aggregate? system component?)       4. systemd scope, start dbus proxy in bwrap,
                                          ├─ resolve appId per group (§5.2)                        wayland security context (same sync fd)
 module also writes                       ├─ merge permissions: DB (or strict) + nix-overrides    5. build bwrap argv (§6.3) into sealed memfd
 /etc/flatnix/host.json  ◀─ closureInfo   │   + module overrides; filter env; refuse paths         6. personality(PER_LINUX); execve(bwrap, envp={})
 (gpu, gpu32, fonts, alsa closures)       ├─ write share/flatnix/<appid>.{profile.json,closure}        bwrap --args N -- <cmd> <args>
                                          ├─ write nix-support/flatnix-manifest.json
                                          ├─ rewrite .desktop / dbus / systemd / autostart
                                          └─ write bin/* launch scripts
                                        passthrough → every output is a symlink to the original
```

Properties:

* **An output can be a link.** An overlay may replace a package by a link to
  another one (`ln -s ${pkgs.firefox} $out`), or to a directory in one. wrap.py
  `output_files` follows it, and the package is wrapped like the files it
  leads to. If they are nowhere in the store, the build stops. A wrapped
  package never falls back to a link to the original.
* **No IFD.** Everything that depends on package contents (desktop files,
  metainfo, closure) runs inside the wrapper's builder. Eval-time decisions use
  only attributes: `name`, `pname`, `outputs`, `meta`, `passthru`,
  `propagatedUserEnvPkgs`.
* **No app rebuilds.** The wrapper is a function of the package's outputs, the
  Flathub database, the launcher, the seccomp filters and the override spec. Changing the
  module's `apps.*` rebuilds every wrapper, but each one is a tiny
  runCommand. That cost is accepted (§5.9).
* **Host state is not baked into wrappers.** GPU, font, icon and other
  host-dependent paths come from `/etc/flatnix/host.json` (§6.4), which is
  generated by the module and read at launch. So changing drivers or fonts
  rebuilds no wrapper.

## 4. Component specifications (summary; details in interfaces.md)

### 4.1 `flatnix-run` (launcher)

A Rust binary. Dependencies are limited to `libc`, `serde`, `serde_json`,
`wayland-client` and `wayland-protocols` (feature `staging`, for
`wp_security_context_manager_v1`; pure-Rust backend). D-Bus calls use a
small built-in blocking client (`src/dbus.rs`); random IDs come from
`getrandom(2)` through libc. No GLib.

Responsibilities, in this order:
1. Parse the CLI. Load the profile and check `schemaVersion`. Load the host
   index file(s).
2. Refuse to run if `/.flatpak-info` exists (nested use is unsupported, and
   `bwrap` would fail anyway) or if `$XDG_RUNTIME_DIR` is unset.
3. Port `flatpak_context` semantics (`launcher/src/context/`): parse the
   profile's context lists, including `!x` and `if:x:cond`, evaluate
   conditions, compute shares/sockets/devices/features bitmasks, filesystems
   and exports, and serialise back into keyfile form for `.flatpak-info`.
4. Instance lifecycle (§6.1), proxy (§6.7), Wayland (§6.8), X11 (§6.9),
   document portal (§6.10), argv assembly (§6.3), then start `bwrap` as a
   supervised child (§6.12).

Debug output: `FLATNIX_DEBUG=1` logs every decision to stderr.
`flatnix-run --print-bwrap-args` prints the argv without side effects
(interfaces.md §2.2).

### 4.2 `flatnix-mkprofile` (build-time)

A Python program in `lib/mkprofile` that uses only the standard library
(§2). It is the `builder` of every wrapper derivation, so running it is the
only way profiles are created. Subcommands (interfaces.md §3): `wrap` (does
everything for one wrapper), `classify` (JSON verdict only), `report`,
`parse-finish-args` (validates override strings) and `check-profile`
(schema and semantic validation). `flatnix-profile-tool` in the launcher
package offers `parse-finish-args` and a stricter `check-profile` through
the Rust code, for cross-checking.

### 4.3 `lib/` (`wrapPackage`)

`lib/default.nix` returns `wrapPackage`, `wrapPackages`, `mkWrapFn`,
`mkProfile`, `resolveAppId`, `parseFinishArgs`, `report`,
`reportWithSections`, `builtinExcludes`, `defaultChromiumSandbox` and
`strictContext`, the CLI sandbox functions `wrapCli` and `mkCliShell`
([cli-sandbox.md](cli-sandbox.md)), and the packages `mkprofile` and
`zypak` (interfaces.md §4). `wrapPackage` builds the wrapper derivation
described in §5 and interfaces.md §4.2.

### 4.4 NixOS module

It re-declares `environment.systemPackages`, `users.users.<n>.packages`,
`services.dbus.packages` (`wrapServicePackages`) and `systemd.packages`
(`wrapSystemdPackages`) with only `apply = map wrap`. This is legal because
nixpkgs declares no `apply` on them (`lib/modules.nix` merges declarations
and throws only on a second `apply`). The module also writes
`environment.etc."flatnix/host.json"` and the generation's permission
manifest `environment.etc."flatnix/permissions.json"`, with an activation
script that compares it with the running system's (`docs/updates.md` §2).
When Home Manager's NixOS module is present, it adds the Home Manager
module through `home-manager.sharedModules`. Options are listed in
interfaces.md §5.

Diagnostics are warnings, never errors, except where noted. The modules
warn about:

* programs started by raw store path (user units, XDG autostart entries)
  that bypass a wrapped package;
* `apps.<name>` keys that match no package (with a "did you mean");
* installed editors, game launchers and admin tools left unsandboxed only
  by the built-in excludes;
* `defaultPolicy = "unsandboxed"`;
* a Flathub database older than `databaseMaxAgeDays`;
* with `permissionChanges.baseline`, apps whose Flathub permissions differ
  from it (an assertion with `baselineCheck = "error"`; `docs/updates.md`).

### 4.5 Home Manager module

Re-declares `home.packages` with `apply = map wrap`. Within NixOS it inherits
its defaults from `osConfig.security.flatnix`. Standalone, it uses its own
options and has no host index: the launcher then falls back to
`nix-store -qR` (§6.4).

### 4.6 Tests

The flake checks (`nix flake check`; how to run them is in
[CONTRIBUTING.md](../CONTRIBUTING.md)):

| area | checks |
|---|---|
| packages | `launcher` (`cargo test` in the package build), `launcher-probe`, `mkprofile`, `options-doc`, `flatnix-migrate`, `probe` |
| seccomp | `seccomp-filters`, `seccomp-behaviour` (every filter under `bwrap`), `seccomp-sanitizers` |
| Flathub database | `flathub-db`, `db-units`, `db-consistency` |
| profiles and wrapper builder | `profile-schema` (the examples validate against the JSON Schema), `lib-tests` (the wrapper-builder suite: real wrappers of several apps, each profile accepted by `flatnix-run --check-profile`), `report-user-home-grants`, `app-index`, `flatpak-shim-index` |
| module evaluation | `eval-nixos`, `eval-nixos-disabled`, `eval-home-manager-stub`, `eval-home-manager-nixos`, `eval-home-manager-standalone`, `eval-graphics-32bit`, `eval-host-userns`, `eval-landlock-kernel`, `eval-allow-userns`, `eval-broad-grants`, `eval-narrowing`, `eval-host-x11-tcp`, `eval-chromium-sandbox`, `eval-cli`, `eval-desktop-components`, `eval-finish-arg-type`, `eval-flatpak-shim`, `eval-spawn-modes`, `eval-spawn-portal-version`, `eval-fhs-disabled` |
| Spawn | `spawn-units` (the Spawn tests in the launcher's `cargo test`), `spawn-report`, `spawn-host-portal-check`, `spawn-portal-conflict` |
| Home Manager | `home-manager-standalone` and `report-home-manager-nixos` (the real Home Manager, from the checks-only flake input `home-manager`) |
| other modules, library, template | `eval-programs-modules`, `eval-home-manager-firefox`, `eval-library-without-module`, `template-default` |
| consumer system | `consumer` (a minimal NixOS system using the module builds) |

The VM tests enable the module, start wrapped apps (under a headless
compositor where the test needs a display), run the probe and assert the
invariants of §1. There is no golden-argv suite: the VM tests check the
argv of real launches instead. `tests/vm/README.md` describes each
one. The VM tests are:

`vm-basic`, `vm-sandbox` (alias `nixos-basic`), `vm-sandbox-dbus-daemon`,
`vm-strict`, `vm-process`, `vm-wayland`, `vm-x11-policy`, `vm-landlock`,
`vm-landlock-unavailable`, `vm-gpu`, `vm-sockets` (PipeWire and
PulseAudio, X11 under Xwayland, the a11y bus), `vm-theming` and
`vm-theming-qt` (host theming, §6.13, with screenshots),
`vm-dbus-precedence-broker`, `vm-dbus-precedence-dbus-daemon`,
`vm-electron`, `vm-electron-inner-sandbox`, `vm-zypak`, `vm-zypak-off`,
`vm-userns`, `vm-compat`, `vm-compat-lib-disabled`,
`vm-compat-lib-none`, `vm-spawn`, `vm-spawn-intercept`, `vm-fhs-env`,
`vm-fhs-libs`, `vm-steam-fhs`, `vm-background`, `vm-background-flatpak`,
`vm-cli`, `vm-cli-grants`, `vm-host-services` (cups, pcsc,
`per-app-dev-shm`, the USB portal), `vm-xorg` (X11 on Xorg),
`vm-home-manager-nixos` and `vm-home-manager-standalone`.

The differential test is not a flake check, because it needs a real
Flatpak. For each reference app, this command must report no
`MORE PERMISSIVE` differences:

```sh
tests/probe/compare.py flatpak-<id>.json flatnix-<id>.json --fail-on-more-permissive
```

The reference apps are `org.mozilla.firefox`, `io.github.Hexchat` and
`org.gnome.TextEditor`. Each `LESS PERMISSIVE` and `NEUTRAL` difference
must be explained by a row of §7.

## 5. Build-time decisions (wrapper, classification, app ID)

### 5.1 What gets wrapped (classification)

Eval-time identity (no wrapper derivation is created) when any of these
hold:
* the element is not a derivation (`!lib.isDerivation p`);
* `p.flatnixSkip or p.passthru.flatnixSkip or false` (passthru attributes
  appear at the top level of a derivation), unless `p` is in
  `extraPackagesToWrap`. The modules warn about it (§5.6);
* `p` is a wrapper that these settings made: `p.flatnixWrapped` and
  wrapping `p.unwrapped` gives `p` itself (same `drvPath` and store path;
  evaluation looks at most one wrapper deep, so a package that names
  itself or a cycle as its `unwrapped` is wrapped), or `p` is one
  of the module's cli sandbox wrappers (`knownWrappers`, by store path).
  The attribute alone is the package's own and proves nothing: any other
  element is wrapped. The builder passes it through (`already-wrapped`)
  when it has the shape of a wrapper (the marker check of rule 4 below),
  and records it in `foreignWrappers`;
* Home Manager's aggregate environment (the Home Manager module wraps its
  members, §5.6): named exactly `home-manager-path`, and with the NixOS
  module also one of the users' `home.path` (`homeManagerPaths`, by store
  path);
* `lib.getName p` is in the `exclude` list or in the built-in excludes, unless
  `p` is in `extraPackagesToWrap`;
* the app is disabled through `apps.<name>.enable = false` with
  `<name> == lib.getName p`.

Everything else becomes a wrapper derivation. The wrapper builder then
classifies the package, using `flatnix-mkprofile classify` rules:

1. Collect desktop entries from `share/applications/**/*.desktop` and
   `etc/xdg/autostart/*.desktop` in every output in `outputsToInstall`. An
   entry *qualifies as an app entry* if `Type=Application`,
   `Hidden!=true`, `Terminal!=true`, and either `NoDisplay!=true`, or it has
   a `MimeType=`, or it has `DBusActivatable=true`. (Example: swayimg ships
   `NoDisplay=true` together with MimeTypes. It is still a launchable app.)
2. If there are no qualifying entries, the result is passthrough
   (reason `no-gui-entry`). Terminal-only packages (htop, nvim) pass through.
3. **System-component heuristic.** The result is passthrough (reason
   `system-component:<marker>`) if any output contains, in
   `share/wayland-sessions`, `share/xsessions`,
   `share/xdg-desktop-portal/portals`, `share/dbus-1/system-services`,
   `share/polkit-1/actions` (pkexec actions only) or `lib/systemd/system`, a
   file that starts something of the package: it names one of the
   package's store paths, an `Exec*=` program is one of its executables, or
   (portal files) its `DBusName=` is a D-Bus service the package ships. An
   empty or unrelated marker file is ignored (recorded in the manifest's
   `ignoredMarkers`). These are compositors, desktop shells, portal backends
   and privileged tools, which cannot work inside a Flatpak-style sandbox.
   When such a package also has qualifying desktop entries, the build log
   warns and the report marks it `CHECK` (they stay unsandboxed).
   `extraPackagesToWrap` overrides this.
3a. **Desktop components** (§5.1.1). The result is passthrough (reason
   `desktop-component`) if the package's programs need privileges that no
   sandbox gives, but only with `desktopComponents = "unsandboxed"`. With
   `sandboxed` (the default) and with `extraPackagesToWrap` it is
   sandboxed and reported.
3b. **Launcher-only packages** (§5.1.2). A package with nothing but desktop
   entries and icons is grouped by the programs its entries start. This is
   checked before 3a: a launcher's signals would be its targets'.
4. **Grouping (aggregates).** Every qualifying desktop file is attributed to
   its *owner*: the store path prefix of `realpath(file)`. Owners that are
   flatnix wrappers are left untouched: `<owner>/nix-support/flatnix-manifest.json`
   must exist as the owner's own file, say `wrapped`, and every executable,
   desktop entry and D-Bus service that is a real file of that store path
   must start a program named `flatnix-run` with a profile. This checks the
   shape only. Files of the same shape with a `flatnix-run` of the
   package's own, or desktop entries linked from another package, pass it
   too, so an owner whose launch files do not all start this build's
   launcher is recorded in the manifest's `foreignWrappers` (the report's
   `CHECK`), and with `extraPackagesToWrap` it is grouped like any owner.
   The package itself is checked the same way before rule 1: it passes
   through (`already-wrapped`) and is always recorded, because evaluation
   already left alone the wrappers that these settings made
   ([security-tradeoffs.md 5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).
   The remaining owners form *groups*. A single normal package
   is one group (owner = the package). A buildEnv or symlinkJoin of several
   apps gives several groups, and each group gets its own app ID, profile and
   closure. Each group's closure is the sub-closure of its owner, computed
   from the same exportReferencesGraph file. `bin/*` entries are attributed
   by `realpath` in the same way. A `bin/*` that is a real file inside the
   aggregate itself (a postBuild `wrapProgram` script, e.g. `mpv` with
   scripts, `obs-studio` with plugins) belongs to the group whose desktop
   `Exec` names it. If no desktop names it and there is exactly one group, it
   belongs to that group. If there are several groups, it is wrapped with the
   strict profile of a synthetic group `org.flatnix.<pname>` named after the
   aggregate. The aggregate's other own files (D-Bus services, units, desktop
   entries) that no GUI group claims join that synthetic group; its closure
   does not follow the aggregate's references to other groups' apps.
5. **Built-in excludes** (`lib/data/excludes.json`, by `pname`): terminal
   emulators, desktop shells and DE core (gnome-shell, gnome-session,
   gnome-control-center, plasma-workspace, systemsettings, kwin, mutter,
   xfce4-session, xfce4-panel, xfdesktop, lxqt-*), file managers (nautilus,
   dolphin, thunar, nemo, pcmanfm), system tools (gparted, gnome-disk-utility,
   virt-manager, seahorse, networkmanagerapplet, blueman), IDEs
   and editors that are used as CLI tools (vim-full, emacs*, vscode*), Nix and
   Flatpak tools, and the FHS-env launchers other than Steam. These are
   eval-time identity. The list is data so that users can see it. The
   classifier also reports it. FHS-env launchers stay excluded although FHS
   mode (§5.10) can sandbox them: each needs its own profile check and VM
   test first. Steam has both (`vm-steam-fhs`, §9.3) and is wrapped.

Decision rationale: wrapping all of `bin/*` of a GUI package is the
conservative choice. An app must not be reachable unsandboxed under another
binary name. Packages that are mainly CLI tools are handled by rules 2, 3
and 5 instead of by leaving binaries unwrapped.

#### 5.1.1 Desktop components

A desktop component is part of the session itself: a bar, shell, dock,
launcher, notification daemon, OSD, lock screen, display configuration tool,
on-screen keyboard or portal backend. It needs what a Flatpak-style
sandbox withholds by design (the compositor hides the privileged Wayland
globals from security-context clients; the D-Bus proxy lets no app own
session-infrastructure names), so sandboxing it may break it. The
built-in excludes name a few such programs; everything else is detected
from generic signals, never from program names (`component.py`). Only
owners (§5.1 rule 4) with qualifying entries are examined, and only their
own files count:

* **Privileged Wayland clients.** The owner's executables and the `Exec`
  targets of its entries are followed through wrapper scripts and binary
  wrappers (store paths of executables they name, at most 4 hops) and the
  `DT_NEEDED` closure of every ELF reached (resolved through `DT_RUNPATH`).
  The `.rodata` sections are searched for the interface names of the
  privileged globals that sway hides from security-context clients (the
  set `vm-wayland` checks), in six capability families: layer shell,
  session lock, window management (foreign toplevel, workspaces), screen
  capture, output control (output management, power, gamma) and input
  injection (virtual keyboard/pointer, input method v2, transient seat).
  Client code of two or more families marks a component. Names in a
  file reached as a program (the owner's executables, its entries' `Exec`
  targets, the programs their wrappers exec) count in full, and so do names
  in a library of the owner's own outputs or of the same package as the
  program that loads it. A library of another package adds at most one
  family, and only one the programs did not already have.
  * One family is not enough: toolkits and apps compile in optional support
    for one protocol (gpui-based Zed and KDE apps through LayerShellQt
    carry the layer shell).
  * Toolkit libraries are not the app: gtk-layer-shell (>= 0.10) and
    gtk4-layer-shell (>= 1.1) implement both the layer shell and the session
    lock, so every GTK app that links them would otherwise count two
    families (measured on nixpkgs: terminals, editors and viewers of
    several desktops). The price: a component whose second family comes
    only from such a library (and that ships no session unit or service)
    is not detected; it fails closed (sandboxed).
  * Hidden globals that ordinary programs bind are not signals:
    `zxdg_output_manager_v1` (GTK 4, Qt 5, SDL 3, Electron), keyboard
    shortcuts inhibit (GTK 4, SDL 3, Electron), wlr/ext data control
    (Qt 6's QtWaylandClient and mpv use it for the clipboard), security
    context (sandbox engines), DRM lease (VR runtimes).
  * Protocol catalogs: the Rust `wayland-protocols` crates compile the
    client code of a whole protocol collection into every program that
    uses them (Tauri apps carry every staging and wlr protocol). A file
    that also carries an interface that no current client binds (Weston's
    fullscreen shell and input method v1, the deprecated wlr input
    inhibitor) or only sandbox engines bind (security context) is such a
    catalog; its names are ignored.
  The scan reads at most 400 files per package and only `.rodata` (the
  whole file when there are no section headers); results are cached per
  file within one build (tenths of a second for Qt, GTK and Electron apps).
  A crafted file cannot make it slow: the section ranges are clamped,
  sorted and merged (each byte is searched once), at most 256 MiB are
  searched per file and 1 GiB per package, and at most 256 `DT_NEEDED`
  entries and 64 `RUNPATH` directories are looked up per ELF. The evidence
  names the chain from the owner's own program to the file, marking files
  of other packages. In FHS mode (§5.10) the package's bubblewrap scripts
  never run in the sandbox: each one's place is taken by the programs its
  runScript runs inside the FHS root, as for the X11 detection
  (wayland-only.md §2.6), and those programs count in full like any
  program the owner runs (security-tradeoffs.md 7.4).
* **Session units.** A systemd user unit (any unit directory) with
  `PartOf=`, `BindsTo=`, `Requisite=` or `Requires=` in `[Unit]`, or
  `WantedBy=`, `RequiredBy=` or `UpheldBy=` in `[Install]`, naming
  `graphical-session.target`, `graphical-session-pre.target` or a
  `wayland-session*.target`, whose commands start the owner's programs.
  Not a signal: a unit whose `BusName=` is not a session-infrastructure
  name (below) and is either one of the owner's own names (a desktop ID
  without `.desktop`, or the `Name=` of one of its D-Bus activation files)
  or the unit is the `SystemdService=` of one of its activation files. Such
  a unit is an app's D-Bus-activated or single-instance service (a file
  manager's `FileManager1` unit, a terminal's `app-<id>.service`), started
  on demand. Nor is a service started by a socket of its own (the owner
  ships `<name>.socket`, or the unit `Requires=`/`BindsTo=`/`Requisite=`
  `%N.socket` or `<name>.socket`): an app's on-demand server mode (a
  terminal's server), even when its `[Install]` names the session. A unit
  present in several unit directories is listed once.
* **Session-infrastructure D-Bus services.** A session D-Bus service for
  `org.freedesktop.Notifications`, `org.kde.StatusNotifierWatcher`,
  `org.freedesktop.ScreenSaver`, `org.a11y.Bus` or
  `org.freedesktop.impl.portal.*` whose `Exec=` (or `SystemdService=`)
  starts the owner's programs. None of these is an own-name of any Flathub
  app (a lib test checks the Flathub database). `org.freedesktop.secrets` is not a
  signal: KeePassXC and Enpass own it sandboxed on Flathub.

With `desktopComponents = "sandboxed"` (the default) a component is
sandboxed like any other app: the build log names it with the `exclude`
entry that exempts it, and the report lists it in the section
`CHECK: Sandboxed: desktop components` (`sandboxedComponents` in
report.json; `flatnix doctor` reads it). The rest of this paragraph is
`desktopComponents = "unsandboxed"`. A component package passes through
(reason `desktop-component`; its
qualifying entries are listed as staying unsandboxed). In an aggregate, a
component owner is excluded like an excluded package (§5.1 rule 4); an
aggregate whose entries all belong to components passes through with
reason `desktop-component` too. When several files contribute, the Wayland
evidence states the families once, then, per file, the families that file
added. The
manifest's `desktopComponents` records the mode and, per detected owner,
the evidence, the package name for `exclude` and whether it ended up
sandboxed; the report lists the sandboxed and the unsandboxed ones in
sections of their own, with the evidence.

#### 5.1.2 Launcher-only packages

A package whose outputs hold nothing but `share/applications`,
`share/icons`, `share/pixmaps` and `nix-support` (what `makeDesktopItem` and
Home Manager's `xdg.desktopEntries` build) is a launcher. This is decided
before the desktop-component signals (§5.1.1), which would otherwise read
a foreign `Exec` target's signals as the launcher's. Each
`Type=Application` entry is classified by the program its `Exec` starts,
and the target's package is classified as if it were installed itself
(with the user's `apps.<pname>` entry of that package, which the spec
carries as `launcherOverrides` for local-only packages and user
launchers).

An entry *repeats the target's own commands* when every `Exec` line of
it, the main one and every `[Desktop Action]`, starts without an `env`
prefix the very program (same `realpath`) of one of the target package's
own desktop entries or actions, with the same arguments apart from the
file field codes `%f %F %u %U`. A line with any other field code never
matches: the desktop expands `%c` to the entry's `Name`, `%i` to
`--icon <Icon>` and `%k` to the entry's path, all chosen by the launcher,
and the deprecated codes are desktop-specific. Such an entry can do
nothing the target's own entries cannot.

An entry is *written by the configuration* (`spec.package.userLauncher`)
when the module vouches for it: the package is in
`security.flatnix.userLaunchers` (compared by store path), or, in the Home
Manager module, it is a local-only derivation named `<key>.desktop` for a
key of `xdg.desktopEntries` (Home Manager builds each with
`makeDesktopItem { name = <key>; }`), the entry's desktop ID is
`<key>.desktop`, and the entry says what that key configures
(`spec.package.userLauncher.expect`): the `Exec` of the entry and of each
action exactly (no other action has an `Exec`), and its `Name`, `Icon`
and `Path` (`settings` override the options, as in `makeDesktopItem`). Its
commands may use no field code but `%f %F %u %U %c %i`, and with `%c` or
`%i` it may have no translated `Name`/`Icon`. So a package that only takes
the name runs nothing but the configuration's commands. Package
attributes such as `preferLocalBuild`, `allowSubstitutes` and the
derivation name are never trust: any flake or overlay package built with a
trivial builder has them. The one package attribute that still decides
anything is `passthru.flatnixSkip` (§5.6), and the modules flag it. An entry named like one but saying something
else is classified as any other (rule 5), and the report says why.

1. The target is excluded, a system or desktop component, disabled, or
   unmatched under `defaultPolicy = "unsandboxed"`: the entry is left alone
   (reason `launcher:<reason of the target>`) if it repeats the target's
   own commands or the configuration wrote it. A target without desktop
   entries of its own that has desktop-component signals (§5.1.1; a shell
   or bar its runtime starts) is a desktop component too: the entry is
   left alone (`launcher:desktop-component`) if the configuration wrote it
   or every command starts one of the target's own programs with no
   arguments but `%f %F %u %U`, and only under `desktopComponents =
   "unsandboxed"`. Under the default `sandboxed` it is not, and the
   report says the component is sandboxed. The report
   lists components left alone this way under the desktop components too.
2. The target is already a flatnix wrapper: left alone
   (`launcher:already-wrapped`) if every command starts one of the
   wrapper's programs (they sandbox themselves), or the configuration
   wrote it. The report does not list these as unsandboxed.
3. The target is an app (its classification is `wrapped`): the entry is
   sandboxed as that app (its metainfo, desktop IDs, Flathub entry,
   `apps` entries, closure) if it repeats the commands of one of the app's
   groups (that group's identity), or the configuration wrote it (the
   group whose entry or program starts the same file). A Home Manager
   entry for `gnome-calculator` is `org.gnome.Calculator` from Flathub,
   whatever the entry is called. No app-ID alias file is written (the
   target package ships one; two would collide in `buildEnv`). For the
   same reason the entry's profile and closure are
   `share/flatnix/<appId>@<desktop ID>.profile.json` and `.closure`
   (the desktop ID without `.desktop`; characters other than
   `[A-Za-z0-9._-]` become `_` and a short hash of the ID is appended),
   not `<appId>.profile.json`: the app itself and every other entry for
   it ship their own, and Home Manager installs its entries with `hiPrio`,
   so an entry's file of the same name would silently replace the app's.
   The permission manifest (§7, `flatnix-permissions-diff`) reads these
   profiles like any other: the same sandbox counts once, a different one
   (an entry that starts another build of the app) is listed apart under
   `<appId> (<package>)`. The app index (§6.15) and `flatnix info
   <appId>` take the app's own profile first. For an app without one
   they take the launcher entries' profiles only if all of them hold the
   same sandbox (the same profile apart from the entry's default command,
   desktop files and closure path, and the same closure): then the first,
   whose default command is its entry's (`flatpak run <appId>` without
   `--command` runs that entry's command, and `flatnix info` warns of it).
   Otherwise the app index records the app ID as ambiguous and `flatnix
   info` refuses, as for two packages: a package cannot win the lookup with
   a file name that sorts first. A profile that names another app ID is
   refused.
4. Glue that the configuration wrote: the configuration wrote the entry,
   and the target is a store path without an app identity that holds one
   file or nothing but `bin/`, `sbin/`, `libexec/` (`writeShellScript`,
   `writeShellScriptBin`, a small compiled helper), or a program found
   through `PATH`. Left alone (reason `user-launcher`): the configuration
   is trusted (§1), and a program without desktop entries is not sandboxed
   when run from a terminal either. A glue script that starts a package
   with an app identity by store path is flagged `CHECK` in the report:
   that app runs unsandboxed through it (call the installed, wrapped
   program by name).
5. Anything else (an action or arguments of its own, another program of
   the package, an `env` prefix, a shell): the entry is wrapped as the
   launcher package's own app, which never takes a Flathub identity from
   its own names (`appid.resolve(adopt=False)`: they would only
   corroborate the target's program). It is usually `synthesized`, strict,
   and marked `CHECK` as an unknown app; `apps.<id>.appId` or
   `userLaunchers` gives it an identity.

The report lists every entry left alone under `Unsandboxed: launcher
entries`, with all its `Exec` lines (store hashes elided) and why. The
heuristic alias adoption of §5.2 step 5 is not involved: rule 3 uses the
target package's own resolution, never a guessed Flathub match.

### 5.2 App ID resolution (per group)

Each step yields candidate IDs. Candidates are looked up in the Flathub database
(direct key, `byMetainfoId`, `byDesktopId`). `eolRebase` never moves a
match to another ID: a package that matches an ID with an `eolRebase`
keeps that ID, and a match is a rename (`match.eolRebasedFrom`) only when
the package itself declares the ID that Flathub rebased to it
(`docs/updates.md` §3). The
first step with a database hit wins, except that steps 2 to 4 need
corroboration (below).

| step | source | notes |
|---|---|---|
| 1 | per-package override: `apps.<name>.appId` (matched by `pname`) or `wrapPackage { appId = …; }` | also used when not in the Flathub database: an explicit ID always wins, and its permissions come from the database if it is there, else strict |
| 2 | metainfo `<id>` (strip `.desktop`), `<launchable type="desktop-id">`, `<provides><id>` (`<replaces><id>` only marks a rename, never an identity) from `share/metainfo/*.xml` and `share/appdata/*.xml` of the group | component `type` should be `desktop-application` or `desktop`; other types are ignored |
| 3 | desktop file basenames of the group (primary first), through `byDesktopId` and the prefix match | |
| 4 | alias table `lib/data/aliases.json`: `{ "byPname": {...}, "byDesktopId": {...}, "byBinary": {...} }` (curated; e.g. `firefox → org.mozilla.firefox`, `element-desktop → im.riot.Riot`, `chromium-browser.desktop → org.chromium.Chromium`). Lookup order: `<pname>@<release line>`, the pname, the desktop IDs, the programs (`appid.alias_keys`) | the release line is the letters a version ends with (`153.9.0esr` → `esr`): `thunderbird@esr → org.mozilla.thunderbird_esr` tells thunderbird-esr from thunderbird, which share the pname. No derivation name contains `@` |
| 5 | heuristic: lowercase desktop basename or bin name == lowercase last ID component; == database `command`; ∈ `desktopIndex.byBinary`; normalised `meta.homepage` == `apps.*.homepage` | never adopted (see *Heuristic matches* below). Candidates are recorded in `match.heuristicCandidates`, and the report marks the group `CHECK` |
| 6a | unmatched, own ID: the first valid reverse-DNS ID from step 2 or 3 (≥3 elements, valid per `xdp_is_valid_app_id`) that is not a Flathub app's ID (not a database key, not in the desktop-ID index), not in a reserved bus-name namespace, not above a Flathub ID and clear of the desktop shells' bus names (see "Own IDs and the session bus" below) | strict profile. Rationale: this keeps `DBusActivatable=true` and GApplication single-instance working (the app owns `<its id>`, which `--own=<appId>.*` and the implicit own of `<appId>` allow), and the portal finds `<id>.desktop` without an alias. At launch, `flatnix-run` refuses such an ID (exit 126) while a real Flatpak with that ID is installed in a Flatpak installation (user, system, `installations.d`): it would share that app's `~/.var/app/<id>`, `$XDG_RUNTIME_DIR/app/<id>` and permission-store entries. A Flathub match (steps 2 to 4) or an explicit `appId` with the ID of an installed Flatpak shares them by design; the launch, `flatnix-run --show-permissions` and `flatnix info` then print one warning that says so ([trade-off 4.5](security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id)) |
| 6b | unmatched, synthesised: `org.flatnix.<sanitized pname>` | strict profile. Sanitise: replace every char outside `[A-Za-z0-9_-]` with `_`; prefix `_` if it starts with a digit or is `cli` or `run` (`org.flatnix.cli.*` holds the cli sandboxes, `org.flatnix.run.*` the runs of `flatnix run`); empty → `app`; truncate to 255 |

`flatnix run` (spec `imperativeRun`, `lib/wrapPackage.nix` `wrapImperative`)
skips steps 2 to 6b: without an explicit `appId` (`--app-id`, step 1) every
group gets `org.flatnix.run.<sanitized pname>` and the strict profile,
because the package comes from an arbitrary flake
([trade-off 5.7](security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation)).

**Own IDs and the session bus (security).** The session-bus proxy lets
every app own, and therefore talk to, `<appId>.*` and
`org.mpris.MediaPlayer2.<appId>.*` (Flatpak does the same), and a `.*` rule
also matches `<appId>` itself. For a Flathub ID or an ID the user chose that
is harmless. For an ID that only the package chose (step 6a) it is not: a
package that ships `org.freedesktop.systemd1.desktop` would get
`--own=org.freedesktop.systemd1.*`, that is, method calls to the systemd user
manager (`StartTransientUnit` runs a command on the host), and the same
holds for `org.freedesktop.Flatpak` and every other host service whose name
lies below the chosen ID. So flatnix checks an own ID in five ways:

* **Reserved namespaces.** Step 6a never adopts an ID equal to or below
  `org.freedesktop`, `org.a11y`, `org.mpris`, `org.gtk` or `org.flatnix`
  (the bus and freedesktop.org specifications, the accessibility bus,
  GLib/GTK's own services, flatnix's synthesised and cli IDs). These are
  namespaces, not app names: no app is listed. `flatnix-run` refuses a
  profile whose unverified ID (match source not `flathub`, method not
  `override`) lies in one, so an older or hand-written profile cannot do it
  either; the only exceptions are flatnix's own `org.flatnix.<name>` and
  `org.flatnix.run.<name>` (synthesised) and `org.flatnix.cli.<name>`
  (cli) IDs.
* **Above a Flathub ID.** Step 6a never adopts an ID that is a dotted
  prefix of a Flathub app's ID (`io.github.user` above
  `io.github.user.App`): owning `<id>.*` would take that app's
  single-instance and `DBusActivatable` names.
* **Desktop shells' names.** Step 6a never adopts an ID whose subtree
  `<id>.*` covers a name in `lib/data/escape-bus-names.json` (the desktop
  shells' and compositors' services that run code or inject input for
  their caller, such as `org.gnome.Shell`, `org.gnome.Mutter.RemoteDesktop`,
  `org.kde.KWin` and `org.kde.plasmashell`), or that lies below one
  (`org.gnome.Shell.Foo`): a shell serves all its names on one connection,
  so talking to any of them reaches its extension or scripting API. This is
  the list §5.3 uses to drop such grants from the Flathub layer, read by
  `lib/mkprofile` and `flatnix-run` from the same file. `flatnix-run`
  refuses an unverified profile with such an ID, as for the reserved
  namespaces. Unlike the two launch-time checks below, this also covers a
  shell that starts or restarts after the app.
* **Names owned at launch.** For an unverified ID, `flatnix-run` lists the
  names on the session bus before it starts the proxy and refuses the
  launch (exit 126) if a name equal to or below `<appId>` (or
  `org.mpris.MediaPlayer2.<appId>`) is owned by anything but another
  instance of the same app (its sandbox's `/.flatpak-info` names the same
  ID). This catches desktop services in any namespace (a package that
  claims `org.kde.KWin` or `org.gnome.Mutter` while that service runs)
  without a list of them.
* **Names the bus starts on demand.** A host service that is not running
  yet is reachable too: a method call to an activatable name makes the
  bus start its program, outside any sandbox. So `flatnix-run` also asks
  for the activatable names (`ListActivatableNames`) and refuses the
  launch (exit 126) if one equal to or below `<appId>` (or the MPRIS
  name) has a D-Bus service file whose `Exec` is not a launcher with a
  profile of the same app ID (`<launcher> --profile <P> -- ...`, as the
  wrapper writes it). The service files are looked up where the bus looks
  for them, in its order: the `<servicedir>`s and
  `<standard_session_servicedirs/>` of the session bus configuration
  (`/usr/share/dbus-1/session.conf`, else `/etc/dbus-1/session.conf`) and
  of the files it includes (`<include>`, `<includedir>`), with the
  standard directories read from the launcher's environment
  (`$XDG_RUNTIME_DIR`, `$XDG_DATA_HOME`, `$XDG_DATA_DIRS`, `/usr/share`).
  On NixOS this includes the directories of `services.dbus.packages`. As
  in the bus, a name's file in an earlier directory shadows one in a later
  directory. A name with no service file counts as another program's, and
  the launch is refused. So does a name whose file may be shadowed by one
  the launcher cannot read: a service file, or a service directory that
  cannot be listed, earlier in the bus's order (the bus may run with other
  groups than the launcher). Entries that nothing can open, such as a
  dangling symlink in a Flatpak export directory, are skipped, as the bus
  skips them.

Both launch-time checks fail closed: when a session bus takes the
connection but does not complete it (authentication or `Hello` fails or
times out), or does not answer `ListNames` or `ListActivatableNames` (an
error reply, a timeout, a malformed reply), the launch is refused. With no
session bus to connect to (no address, no socket at the address, or
nothing listening on it), the launch goes on without a session bus: the
sandbox gets no bus proxy, so a bus that comes up at that address later
stays out of the app's reach.

A refused own ID falls back to the next own ID or to 6b
(`org.flatnix.<pname>`). The manifest lists it once, with the reason, as
`refusedOwnIds` (`{id, reason}`), and the report marks the group `CHECK`:
a GApplication or KDBusService program still registers that ID at start
and exits when the proxy refuses it. To keep the package's own ID anyway,
set `apps.<name>.appId`.

**Own IDs that differ only in case.** Flathub's build sometimes changes the
case of an upstream ID (meld is `org.gnome.Meld` upstream and in nixpkgs,
`org.gnome.meld` on Flathub). The program still asks the bus for its
upstream ID (its GApplication ID), and D-Bus names are case-sensitive, so
the implicit `--own=<appId>.*` does not cover it and the app cannot start
as a single instance. When the app ID comes from a Flathub match (steps 2
to 4) or an explicit `appId` (step 1), every metainfo, launchable, provides
or desktop ID of the package that equals the app ID apart from case gets
`--own-name=<that ID>.*`, as the layer `nix-own-id:<that ID>` (applied with
`replacePermissions` too, as part of the identity). The variant is skipped
when it is or was a Flathub app's ID, lies above one, lies in a reserved
namespace, covers or lies below a desktop shell's name or is no valid app
ID. IDs that differ in more than case are
never granted: a package can declare any ID, and only the case-only rule
ties the name to the app ID the database or the user chose. The report
lists the variant as a `NOTE`. An app whose upstream ID Flathub renamed
in another way needs `apps.<name>.permissions = [ "--own-name=<ID>" ]`:
the manifest lists the package's metainfo IDs and primary desktop ID that
differ from the app ID in more than case, that `<appId>.*` does not cover
and that the final profile does not let it own, as `declaredIdsNotOwned`,
and the report marks each with a `CHECK` that names that grant. IDs that
are no valid app ID, another Flathub app's ID, in a reserved namespace or
a desktop shell's name are left out: they are never granted.

**Residual risk.** Two cases remain:

* A service that is not in the escape list and starts after the app (and
  so was neither owned nor activatable at launch) could be owned
  (squatted) by the app first.
* Two unmatched packages with the same `pname` get the same synthesised
  ID, and so share `~/.var/app/<id>` and portal permissions.

Both need a package that the user chose to install. Review the report's
`CHECK` lines for unknown apps, and give important unmatched apps an
explicit `apps.<name>.appId`.

**Heuristic matches (security).** Step 5 and longest-dotted-prefix
matching are disabled: they gave unrelated packages another app's identity
and its Flathub grants (a binary named `drive` matched `io.kapsa.drive` and
got `filesystems=host`). Such groups fall through to step 6 (own ID or
synthesised, strict profile). The fix for a real app is an entry in
`lib/data/aliases.json` or an `apps.<name>.appId` override. The
`match.method` enum still lists `heuristic`, but the builder never produces
it.

**Corroboration (security).** A package chooses its desktop file names,
metainfo IDs, program names and `pname`, so a package that ships
`com.visualstudio.code.desktop` would otherwise get that app's identity and
Flathub grants. flatnix counts four signals that can name a Flathub app
(`appid.SIGNALS`), each once:

| signal | the package's | names the app when |
|---|---|---|
| `id` | metainfo, launchable, provides and desktop IDs | one is the app's ID in the database or the desktop-ID index, or a `byDesktopId` alias of it |
| `program` | program names: desktop `Exec` programs, `bin/*`, `meta.mainProgram` | one equals the entry's `command`, a binary the desktop-ID index lists for the app, or the app ID's last component, or is a `byBinary` alias of it |
| `pname` | Nix package name | it is a `byPname` alias of the app (also as `<pname>@<release line>`), or equals one of the names in the `program` row |
| `homepage` | `meta.homepage` | normalised, it is the app's homepage in the desktop-ID index |

Names are compared case-insensitively, without a leading `.`, a `-wrapped`
suffix or launcher suffixes such as `-wrapper`, `.sh`, and without the word
separators `-`, `_` and `.` (`orca-slicer` is `OrcaSlicer`). A hit of
steps 2 to 4 is adopted only when a signal other than the one that made the
hit names the app too: any but `id` for steps 2 and 3, any but the alias
table's own for step 4 (the package that ships `net.davidotek.pupgui2` is
`protonup-qt`, and both name the same homepage;
[trade-off 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
Otherwise the hit is only a candidate (`match.heuristicCandidates`, `CHECK`
in the report), and since the ID belongs to Flathub, step 6a does not take
it either (6b: `org.flatnix.<pname>`). An explicit `appId` (step 1) needs no
corroboration.

**Confirmed IDs (security).** An adopted match is *confirmed* when three of
the four signals name it (`appid.CONFIRMING_SIGNALS`), or when the ID is
the user's (step 1). Any three include `pname` or `homepage`, which the Nix
expression sets, next to what the upstream sources ship. The match of an
unconfirmed ID keeps its Flathub grants except the identity-gated ones:
`filesystems` `home`, `host`, `host-os`, `host-root`, `host-etc`,
`xdg-config`, `xdg-data`, `~/.config`, `~/.local` and `~/.local/share` in
any mode, and `--device=all`, for which it gets `--device=dri` (under the
same conditions). The `nix-unconfirmed-id` layer withholds them right after
the layers the identity brings (the Flathub entry, `nix-overrides:<id>`,
`nix-own-id:<id>`) and before narrowing and the user's `apps.<name>`
layers, which can grant them again. The manifest lists the signals
(`identitySignals`), `identityConfirmed` and what was withheld
(`identityWithheld`); the report says `CHECK: app ID <id> not confirmed`
with the `apps.<name>.appId` line that confirms it. All four signals come
from the package, so this raises the bar for a false claim and stops
accidental ones; it proves nothing. The grants that let an app run code on
the host are filtered regardless (§5.3).

Primary desktop file of a group, used for step-3 order, the alias file and
`command.default`: (a) the desktop file named by a metainfo launchable;
(b) basename == metainfo ID; (c) Exec program basename ==
`meta.mainProgram`; (d) visible (NoDisplay!=true) over hidden; (e)
lexicographic.

**Multi-.desktop packages.** One profile per group, keyed by the primary app
ID. All other desktop files of the group share it (LibreOffice: writer, calc
and the rest all run as `org.libreoffice.LibreOffice`). Flatpak does the same
with `<appid>.*.desktop` exports.

`defaultPolicy = "unsandboxed"` turns steps 6a and 6b into passthrough
(reason `unmatched`). With the default `strict`, the report marks every such
group (`own-id` or `synthesized`, strict source) that no `apps.*` entry
touches with `CHECK: unknown app sandboxed with the strict profile (no
network, no bus names, no host files)`: an unknown app that needs more
fails silently otherwise. `defaultPolicy` is this switch; no separate
option exists for it.

### 5.3 Permission merge (mkprofile)

Layers, in Flatpak order. Each layer is a context in Flatpak semantics, and
merging follows `flatpak_context_merge` (a later `!x` cancels an earlier `x`;
a later filesystem mode replaces an earlier one; bus policies are replaced per
name).

1. **Base**: the Flathub database entry (`context`, `sessionBus`, `systemBus`,
   `environment`, `policy`, `usb`, `dconf`) if matched. Otherwise the
   strict context:
   `shared=ipc; sockets=wayland;fallback-x11; devices=dri;` with nothing else.
   This gives a window, GPU and X11 MIT-SHM. There is no network, audio, file
   access or bus name. Files come through the FileChooser and Documents
   portals; GLib and GTK use portals automatically because `/.flatpak-info`
   exists.
   With `replacePermissions = true` the base is an empty context.
2. **Runtime environment**: not merged, unlike Flatpak. The
   runtime `[Environment]` describes the runtime's `/usr` layout, which
   flatnix does not have. Nix wrappers set their own environment.
3. **nix-overrides**: `lib/data/nix-overrides.json`
   `{ "<appId>": ["--allow=multiarch", ...] }`. These are flatnix-curated
   adjustments for nixpkgs builds, for example `multiarch` for apps that ship i686
   parts (Steam, Wine): without it the non-multiarch filter kills the first
   i386 syscall (`seccomp/README.md`).
   Generated layers follow: `nix-fhs:multiarch` (§5.10), the
   `nix-zypak:`/`nix-electron:`/`nix-chromium:` layers (§5.9) and, for an
   app with `apps.<name>.allowUserNamespaces`, `nix-userns:pipewire`. That
   layer withholds every PipeWire socket in the runtime directory
   (`xdg-run/pipewire-*`, `/run/user/<uid>/pipewire-*`) that the layers
   above grant, in any mode, so that a chrooted app cannot hide or forge
   its identity towards PipeWire
   ([Firefox-based browsers](apps.md#firefox-based-browsers)). It is added
   only when there is such a grant, and records each socket in
   `match.dropped`. User overrides come after these layers and can undo
   them.
4. **User overrides**: `apps.<name>.permissions` (finish-args strings in
   `flatpak override` syntax, interfaces.md §5.3), then
   `apps.<name>.environment` (as `--env`/`--unset-env`), applied in list
   order.
5. **X11 policy** (`policy:x11=<mode>`, docs/wayland-only.md §2), only when
   it changes the context. The mode is `options.x11` (per app
   `apps.<name>.x11`, else the global `x11`):
   * `flatpak` leaves the sockets as declared.
   * `wayland-preferred` (the default) turns any `x11` grant of an app that
     has `wayland` (unconditionally or through `--socket-if`) into
     `fallback-x11`: X11 only `if:!has-wayland`, evaluated at launch. Apps
     without `wayland` keep X11.
   * `deny` removes `x11` and `fallback-x11`.

   Under a `wayland-preferred` that no per-app key sets, an app keeps its
   X11 as declared only on X11-only evidence (docs/wayland-only.md §2.6,
   fail-closed). All three must hold:
   * No file carries xdg-shell client code (`xdg_wm_base` in `.rodata`;
     `component.ExecScanner.wayland_window`). The files searched are the
     programs of the group (bins and entry `Exec` targets, through the
     programs their wrappers exec), the libraries in their `DT_NEEDED`
     closure or named for `dlopen()` and found in a `RUNPATH`, the ELF
     files of the package of such a program, the shared objects under
     `lib/` of the package of such a library, and the shared objects in a
     library directory that a wrapper of the group names.
   * That search was complete.
   * A program of the group, an ELF file of its package or a library
     directly in its `DT_NEEDED` list imports an X11 connection call
     (`XOpenDisplay`, `xcb_connect`, the X Toolkit's; undefined in
     `.dynsym`; `ExecScanner.x11_client`).

   Then the profile's `options.x11` becomes `flatpak` and the report has a
   `NOTE: X11 kept`. In every other case the grant is rewritten. The layer
   only takes grants away: it never adds `wayland` and sets no
   toolkit-specific variables or arguments (an x11-only app gets Wayland
   only from `apps.<name>.permissions`). It runs after the user layer, so an
   explicit `--socket=x11` is rewritten too. Only the per-app key keeps raw
   X11.

The profile, the report and `/.flatpak-info` all come from this final
context; the launcher refuses a profile whose context contradicts its
`options.x11` and applies the policy once more after runtime overrides.

Post-merge filters. Each removed item is recorded in `match.dropped` with a
reason.

* **Host-escape grants** (layer 1 only, the Flathub entry; overrides
  are the user's explicit choice). Removed (context.py
  `ESCAPE_BUS_NAMES`, read from `lib/data/escape-bus-names.json`, and
  `PERSIST_LOCATIONS`, read from `lib/data/host-exec-locations.json`, which
  says for each group why its contents run):
  * session-bus `talk` or `own` of a name, of a name below it, or of a
    wildcard covering it: `org.freedesktop.Flatpak` (Development.HostCommand,
    `flatpak-spawn --host`), `org.freedesktop.systemd1` (transient units),
    and the desktop-shell and compositor services that run code or inject
    input for their caller: `org.gnome.Shell` (its connection also serves
    `org.gnome.Shell.Extensions`: install and enable extensions, which
    gnome-shell runs unsandboxed), `org.gnome.Mutter.RemoteDesktop`
    (keyboard and pointer input into any window), `org.kde.KWin` and
    `org.kde.kwin` (KWin scripts call D-Bus as KWin), `org.kde.plasmashell`
    (`evaluateScript`), `org.Cinnamon`,
    `org.cinnamon.Muffin.RemoteDesktop`, `org.kde.klauncher5`/`6` and
    `org.kde.krunner` (start programs); the file managers
    `org.gnome.Nautilus`, `org.Nemo`, `org.xfce.Thunar` and
    `org.xfce.FileManager` (copy, move or run any file), and the terminals
    `org.gnome.Terminal`, `org.kde.konsole`, `org.kde.yakuake`,
    `org.gnome.Ptyxis`, `app.devsuite.Ptyxis`, `org.gnome.Console`,
    `org.xfce.Terminal5`, `org.guake3.RemoteControl`,
    `com.gexperts.Tilix`, `net.tenshu.Terminator2` and
    `io.elementary.terminal` (run commands), and `org.kde.dolphin` and
    `org.kde.kate`, whose embedded Konsole part serves `runCommand` on
    their connection. Each also covers its instance names: KDBusService's
    `<name>-<pid>` (Konsole's, Dolphin's and Kate's default) and
    Terminator's per-display `<name><32 hex digits>`. A wildcard such as `org.kde.*=own`
    (15 KDE apps, used for tray icons) or `org.gnome.Shell.Screenshot` is
    removed too. The other names these processes serve on the same
    connection are not removed here: the launcher narrows a grant of one
    of them to that service's own objects (§6.7, "Grants of names that
    share a desktop shell's connection are narrowed");
  * the `session-bus` and `system-bus` sockets, and in any mode the
    filesystems that reach them or the compositor's and accessibility
    bus's sockets directly (context.py `_RAW_SOCKET_RE`): `xdg-run/bus`,
    `xdg-run/wayland-*`, `xdg-run/at-spi` and their `/run/user/<uid>/`
    spellings;
  * `own` of a name in `org.freedesktop.portal.*`,
    `org.freedesktop.impl.portal.*` or `org.a11y.Bus`, or of a wildcard
    over one (context.py `REFUSED_OWN_NAMES`), with a `refused:` reason.
    This one is refused in every layer: an override that grants it fails
    the build, and the launcher refuses a profile or an app ID that owns
    one (`profile::REFUSED_OWN_NAMES`);
  * filesystems naming docker, podman, libvirt, containerd, incus or lxd
    sockets or the user manager's `xdg-run/systemd`;
  * compositor IPC sockets in any mode (context.py `_COMPOSITOR_IPC_RE`):
    Hyprland's `xdg-run/hypr` (`dispatch exec`), sway's
    `xdg-run/sway-ipc.*` (`exec`), niri's `xdg-run/niri.*` (`spawn`) and
    i3's `xdg-run/i3` (`exec`), and their `/run/user/<uid>/` spellings; `connect()` works on a
    read-only bind. Absolute spellings are compared after
    `canonical_host_path`, so `/var/run/user/<uid>/...` counts too;
  * writable (`rw`, `create`) grants of, below, or between the base
    directory and one of: in `xdg-config` (or `~/.config`): `autostart`,
    `systemd`, `environment.d`, `plasma-workspace`, `git`, `fish`; in
    `xdg-data` (or `~/.local/share`): `applications`, `systemd`, `dbus-1`
    (session-bus activation files), `gnome-shell/extensions`, `flatpak`
    (Flatpak's exports and overrides), `kservices5`, `kservices6`,
    `kio/servicemenus`, `plasma`, `kwin`, `nautilus/scripts`; in the home
    directory: the shell, X and PAM start-up files (`.bashrc`,
    `.bash_profile`, `.bash_login`, `.bash_logout`, `.profile`, `.zshrc`,
    `.zprofile`, `.zshenv`, `.zlogin`, `.zlogout`, `.xprofile`, `.xinitrc`,
    `.xsession`, `.xsessionrc`, `.pam_environment`), `.local/bin` (on
    `PATH` in many setups), `.gitconfig` (pager, fsmonitor, hooks path),
    `.ssh` (`ProxyCommand`, `Match exec`) and `.gnupg` (`pinentry-program`).
    A grant of `~/.local` reaches `.local/bin` but is a whole base
    directory: it is kept and reported as a broad grant, like `home`.
    Also (context.py `PERSIST_LOCATIONS`, `_PERSIST_ANYWHERE_RE`): in
    `xdg-config`: `autostart-scripts`, `uwsm`, `gtk-3.0` and `xsettingsd`
    (gtk-modules), `dconf` (enabled shell extensions), `gnupg`,
    compositor and window manager configs with exec lines (`sway`,
    `niri`, `hypr`, `labwc`, `river`, `i3`, `openbox`, `wayfire.ini`),
    configs that run programs or load libraries (`pipewire`,
    `wireplumber`, `openxr`, `openvr`, `MangoHud`,
    `libinput-gestures.conf`), the PulseAudio client configuration
    (`pulse`, which names the socket other apps get), `user-dirs.dirs`
    (where every app's `xdg-download`, `xdg-documents` and the like
    point) and browser profiles (`chromium`, `chrome`,
    `google-chrome*`, `BraveSoftware`, `microsoft-edge*`, `vivaldi*`,
    `opera*`, `mozilla`, `librewolf`); in `xdg-data`: `gnome-shell`,
    `cinnamon`, `nautilus-python`, shell completions (`bash-completion`,
    `zsh`); in the home directory: `.bashrc.d`, `.kshrc`, `.mkshrc`,
    `bin`, `.i3`, the PulseAudio and CUPS client configurations
    (`.pulse`, `.cups`) and browser and mail profiles (`.mozilla`,
    `.librewolf`, `.waterfox`, `.floorp`, `.thunderbird`); anywhere, also under another
    app's `~/.var/app/<id>`: native-messaging manifests
    (`NativeMessagingHosts`, `native-messaging-hosts`); and the Steam
    client's own tree (`xdg-data/Steam`, `~/.steam`, `~/.steam/steam`,
    `root`, `debian-installation`, whole or one of the client's own
    directories in it such as `ubuntu12_32`, `ubuntu12_64`, `package`,
    `bin` and `steam.sh`; not its library subdirectories).
    Also the configuration that programs flatnix leaves unsandboxed run as
    code (excludes, §5.1), and toolchain locations: in the home directory,
    editor files and directories (`.vimrc`, `.gvimrc`, `.exrc`, `.vim`,
    `.emacs`, `.emacs.el`, `.emacs.d`, `.doom.d`, `.spacemacs`, `.vscode`,
    `.vscode-oss`, `.cursor`), `.wezterm.lua`, `.tmux.conf`, `.screenrc`,
    `.gdbinit`, `.xmonad`, `.xbindkeysrc`, `.xfce4`, `.cinnamon`,
    `.bash_aliases`, `.oh-my-zsh`, `.local/lib` (Python's user
    site-packages: `.pth` files run at every interpreter start),
    `.ipython`, `.cargo`, `.npmrc` and `.mailcap`; in `xdg-config`:
    editors and IDEs (`nvim`, `vim`, `emacs`, `doom`, `kak`, `micro`,
    `helix`, `zed`, `Code`, `Code - OSS`, `VSCodium`, `Cursor`,
    `sublime-text`, `sublime-text-3`, `JetBrains`, `Google/AndroidStudio*`,
    `lapce-*`), terminals and multiplexers (`kitty`, `alacritty`, `foot`,
    `wezterm`, `ghostty`, `tmux`, `rio`, `contour`, `terminator`), file
    managers' custom actions (`Thunar`, `ranger`, `lf`, `nnn`, `yazi`,
    `mc`, `caja/scripts`), more window managers, panels,
    notification and hotkey daemons (`awesome`, `qtile`, `bspwm`, `sxhkd`,
    `herbstluftwm`, `kanshi`, `swayidle`, `waybar`, `polybar`, `dunst`,
    `mako`, `rofi`, `xfce4`, `lxqt`, `lxsession`, `kglobalshortcutsrc`,
    `khotkeysrc`), shells (`nushell`, `xonsh`, `powershell`, `direnv`,
    `zsh`, `starship.toml`) and `containers` (OCI hooks); in `xdg-data`:
    `konsole` (profiles name the command), `JetBrains`, `zed` and
    `lapce-*` (IDE and editor plugins) and file managers' actions and
    scripts (`nemo/actions`, `nemo/scripts`, `file-manager/actions`).
  * writable grants of another app's data directory (context.py
    `other_app_data`): all of them at once (`~/.var`, `~/.var/app` or
    `~/.var/cli`), one whole (`~/.var/app/<id>`, or a command-line
    sandbox's private home `~/.var/cli/<name>`), and a path in one that,
    read as that app's home (`config/` its `xdg-config`, `data/` its
    `xdg-data`, anything else persisted from its home; a cli home as it
    is), is a location of the lists above or one of that app's whole base
    directories. That app runs the
    code and configuration there with its own grants; flatnix's Steam
    runs its client from `~/.var/app/com.valvesoftware.Steam`
    (`.local/share/Steam`, `data/Steam`, `.steam`). A path below such a
    location that holds data, such as
    `~/.var/app/com.valvesoftware.Steam/data/Steam/steamapps`, stays.

  A dropped bus-name wildcard leaves the tray names it covers
  (context.py `TRAY_BUS_NAMES`: `org.kde.StatusNotifierWatcher=talk` and
  `org.kde.StatusNotifierItem-2-1` to `-2-4` `=own`), at most at its own
  policy; the dropped entry lists them as `kept`.

  Writable grants of `xdg-run/keyring`, `xdg-run/gnupg` and
  `xdg-run/pulse` (at or below them, also as `/run/user/<uid>/...`;
  context.py `_HOST_SOCKET_DIR_RE`) are kept read-only instead: those
  directories hold the agent and sound sockets the launcher gives other
  apps, and connect() works through a read-only bind. The `match.dropped`
  entry's reason starts with `kept read-only`, so the report shows no
  `CHECK` for it (security-tradeoffs.md 6.9).

  The reason starts with `host-escape grant`. The manifest lists the
  dropped grants as `escapeGrantsDropped` and the tray names kept as
  `escapeTrayNamesKept`, and the report marks the group `CHECK`. Re-granting one with `apps.<name>.permissions` restores
  Flatpak's behaviour for that app.

  *Trade-off.* What: these grants are dropped although the real Flathub
  app has them. Risk addressed: a package can claim a Flathub identity by
  naming its binary after the entry's command (corroboration, §5.2), so
  whatever the database grants that identity runs on the host. Who is
  affected: in the database snapshot in `db/`, 82 apps lose a grant to the
  desktop-shell and compositor names or to the first list of locations,
  beyond the older `org.freedesktop.Flatpak`, container-socket and
  autostart, systemd and shell start-up cases. Examples: the GNOME
  extension managers; KDE apps with `org.kde.*=own`, which lose their tray
  icon; GnuPG and SSH front ends; apps with `~/.local/share/flatpak`. The
  locations of the "Also" list drop a grant of 60 more apps. Examples:
  Steam front ends and tools (Heroic, Protontricks, ProtonUp-Qt and others
  lose writes to `~/.steam` or `~/.local/share/Steam`); password and
  download managers (Bitwarden, KeyGuard, OneKeePass), whose browser
  integration writes native-messaging manifests; GTK 3 theming tools and
  Inkscape (`gtk-3.0`); MangoHud front ends; `sway` and WiVRn
  configuration tools. Compositor IPC sockets drop a grant of 2 apps, both
  of Hyprland's. The editor, terminal and toolchain locations and
  the rule for other apps' data directories drop a grant of about 50 more
  apps. Examples: backup, cleanup and Flatpak management tools (Vorta,
  Pika Backup, Déjà Dup, Kopia, BleachBit, Warehouse, Flatsweep) lose
  `~/.var/app`; Steam tools (Protontricks, ProtonPlus, ProtonUp-Qt,
  Heroic, ludusavi, AdwSteamGtk) lose Steam's data directory or its
  client tree in it; theming tools (Add Water, Gradience) lose writes to
  Flatpak browsers' profiles; Birdtray loses Thunderbird's profile; the
  Moonlight installer loses Discord's data directory; WezTerm loses its
  own `xdg-config/wezterm`. Default: dropped. How to choose: re-grant one only
  for a package you trust, for example
  `apps.<name>.permissions = [ "--own-name=org.kde.*" ]` or
  `[ "--filesystem=~/.gnupg:create" ]`. Evidence: the vendored
  `db/flathub-permissions.json` (counted with `strip_escape_grants`);
  `lib/tests` checks the whole database against an independent list of
  these locations.

  The list names host-side mechanisms, not apps. It is a denylist and
  cannot be complete. Writes to `ca.desrt.dconf`, which some desktops turn
  into commands through custom key bindings, are not on it, because
  hundreds of apps need them to store their settings.

  `filesystems=home`, `host`, `host-os`, `host-root`, and whole
  `xdg-config`, `~/.config`, `xdg-data` and `~/.local/share` are equally
  broad but are kept: about a quarter of Flathub uses one, mostly to open
  arbitrary files. The manifest lists those that survive the overrides as
  `broadGrants`, the report collects them in a `broadGrants` section, and
  the opt-in module option `warnBroadGrants` repeats them in one
  evaluation warning for app IDs known at evaluation time. The report
  marks `host` and `host-root`, in any mode and from any layer (manifest
  `hostGrants`), with `CHECK: not meaningfully sandboxed`: their bind of
  `/` at `/run/host/root` carries the runtime directory with the raw
  session bus and the compositor, PipeWire and PulseAudio sockets, which
  a read-only bind does not keep the app from connecting to
  (security-tradeoffs.md 6.2). A writable whole-home grant gets
  `NOTE: write access to your home`, the other broad grants a plain
  `NOTE`.
  With the opt-in `broadGrantsCheck = "error"` (spec `broadGrantsCheck`,
  present only when on) the builder fails on each broad grant that no
  `acknowledgedBroadGrants` of the group's `apps.*` entries lists
  (security-tradeoffs.md 4.2).
  With the opt-in `strictness = "narrowed"` (spec `strictness`, present
  only when not `"flathub"`, or `apps.*.strictness`) a `nix-narrowed`
  layer right after the Flathub layer revokes each broad grant that a rule
  of `lib/data/narrowing.json` covers and adds the rule's replacements in
  the grant's mode, when the group's programs carry the FileChooser
  portal's client code; the `apps.*` layers come after it, so a grant
  they add is never narrowed (security-tradeoffs.md 4.14).
* **`[Environment]` layout filter.** Applies to layer 1 only; overrides are
  trusted. Drop a variable when its value, or any `:`-separated element of
  it, is an absolute path whose first component is `/app`, `/usr`, `/lib`,
  `/lib32`, `/lib64`, `/bin` or `/sbin`, or which starts with `/run/host/`,
  or which contains `/run/flatpak/ld.so`. Keep plain flags
  (`ELECTRON_TRASH=gio`) and paths valid in flatnix's layout (`/var/data/...`,
  `/var/config/...`, `/var/cache/...`, `/tmp`, `~`-relative values). Keep
  `KEY=` (empty) and unset (null) entries as they are.
* **Refused filesystems.** Any `xdg-run/<sub>` whose first component of
  `<sub>` is `.flatpak`, `.flatpak-helper`, `.dbus-proxy`, `.flatnix` or
  `flatpak-info`. Any absolute or `~` path that lexically lies under
  `$XDG_RUNTIME_DIR/{.flatpak,.flatpak-helper,.dbus-proxy}` (checked again at
  launch after realpath, §6.3 H). Also everything Flatpak itself refuses
  (`dont_export_in`, `..`, `/`), so the profile is clean. Rationale: these
  paths expose other instances' `info` files and proxy sockets, and that
  would let the app change its own identity or impersonate another app.
* **Conditional permissions** stay in `if:<perm>:<cond>` form in the profile
  and are evaluated at launch as Flatpak does: `has-input-device` and
  `has-usb-device` are TRUE (flatnix implements `--device=input` and `usb`),
  so `if:all:!has-input-device` is FALSE and `all` is not granted.
  `has-wayland` is evaluated live. `has-usb-portal` is evaluated live
  (`org.freedesktop.portal.Desktop` property
  `org.freedesktop.portal.Usb.version` readable). `true` and `false` are
  literals. This matches `flatpak_context_true_conditions` +
  `flatpak_run_evaluate_conditions` in the pinned source.
* **`[X-DConf]` and `[Policy *]`** are copied verbatim into the profile
  (`dconf`, `policies`) and from there into `/.flatpak-info`. Portals read
  `[Policy entitlement]` and `[Policy Usb*]`, and GLib reads X-DConf
  migration hints. The dconf defaults/locks binds and the `migrate-path`
  copy (`flatpak_run_add_dconf_args`) follow `options.dconf`
  (`dconf.enable`, off by default; step F below).
* **`[USB Devices]`** is copied (`usb`) and written to `.flatpak-info` for
  the USB portal.

Every value that ends up in the profile has passed `flatpak_context`
validation. Invalid database values (unknown tokens) are dropped with a reason,
which is how Flatpak treats metadata. Invalid user overrides are a build
error. That includes an unknown filesystem mode suffix (`:rwx`, `:RO`):
Flatpak only warns and grants read-write, which in a declarative
configuration would silently widen access.

### 5.4 Desktop files, D-Bus services, systemd units, autostart

All rewriting is done by `flatnix-mkprofile wrap` on real copies (the
symlink is replaced by the file).

* **Desktop files** keep their original file name and desktop ID
  (favourites, MIME defaults and `mimeapps.list` keep working).
  - `Exec=` (and `Exec=` in every `[Desktop Action *]`) becomes
    `<flatnix-run> --profile <P> --file-forwarding -- <orig-prog> <args...>`.
    `<orig-prog>` is resolved: a bare name in a group `bin/` becomes the
    absolute original store path. Field codes `%f %F %u %U` are wrapped as in
    Flatpak's export (`@@ %f @@`, `@@u %u @@`, ...). This is a port of
    `flatpak-dir.c` export_desktop_file Exec rewriting (shell-parse with the
    Desktop Entry quoting rules, rebuild, wrap file codes). Other codes are
    kept.
  - `TryExec=` is rewritten to the wrapper's `$out/bin/<name>` if one exists,
    else removed. In the other launch files below a bare name stays, since
    nothing runs it.
  - `X-Flatpak=<appId>` is added to every rewritten desktop file (Flatpak
    exports do this; KDE and gnome-shell use it to map windows to apps).
  - `DBusActivatable=true` is kept only if the group's D-Bus service for
    `<desktop basename>` is exported (see below). Otherwise it is removed, so
    that launchers fall back to `Exec`.
* **Alias**: if the primary desktop basename != `<appId>.desktop`, add
  `share/applications/<appId>.desktop`. It is a copy of the primary file with
  `NoDisplay=true`, `X-Flatpak=<appId>`, no `MimeType=` (so MIME handlers are
  not duplicated) and no `DBusActivatable`. The portal resolves
  `g_desktop_app_info_new("<appId>.desktop")` through its own `XDG_DATA_DIRS`.
* **D-Bus session services** (`share/dbus-1/services/*.service`): Flatpak
  exports only names equal to `<appId>` or prefixed `<appId>.`. flatnix
  exports these and also names the merged context gives `own` for (exact or
  wildcard). They are rewritten as
  `Exec=<flatnix-run> --profile <P> -- <orig exec argv>`. Other service
  files are removed from the wrapper output and recorded in the manifest.
  If one were activated, the sandboxed app could not own that name, and
  activation would hang until the bus timeout. `SystemdService=` lines are
  kept only if the named unit is rewritten in the same wrapper.
* **systemd user units** (`lib/systemd/user`, `share/systemd/user`,
  `etc/xdg/systemd/user`) and their drop-ins (`<unit>.d/*.conf`): every
  command of an `Exec*=` line in any section is routed whole through the
  launcher. So `sh -c "exec app"` and `env X=1 app` run in the app's sandbox.
  The launcher refuses a program outside the store, so
  `/bin/sh -c '<payload>'` does not run at all. The command fails with exit
  code 125. Only `kill`,
  `true` and `false` given as a bare name or from `/run/current-system/sw/bin`,
  `/bin`, `/usr/bin` stay unwrapped (`ExecReload=kill -HUP $MAINPID`); store
  paths never do, since a package chooses their names. Prefixes such as `-`
  and `@` are kept; `+` and `!` lines are wrapped too instead of failing
  the build. A `|` (shell) line drops the unit. So does a command without a
  program and a line with an unfinished quote. systemd runs several commands
  from one line if a `;` stands between them as a word by itself. flatnix
  splits the line the same way (wrap.py `unit_commands`) and gives each
  command its own launcher. User units with `Type=dbus`
  whose `BusName` the app may not own are dropped, like the matching D-Bus
  service files. `<unit>.wants/`, `.requires/` and `.upholds/` links of a
  sandboxed group are removed: they would start the unit at login with no
  user action (Flatpak exports no units at all).
  Units are also checked as follows:
  - **Links.** A unit, a drop-in or a whole unit directory can be a link. A
    relative link leads to another file of the wrapper, an absolute one to the
    original package. flatnix therefore writes a file at the link's own place,
    with the same rules as for a plain unit (wrap.py `scan_unit_dir`). Only a
    link to a unit next to it stays a link, since it is another name for that
    unit. A unit linked from a package that no app claims counts as the
    package's own. If the package's own app has `enable = false`, the unit
    goes to another sandboxed app in the package and starts in that app's
    sandbox. The passthrough app keeps only its own units.
  - **Last check.** When the wrapper is finished, wrap.py `check_units` follows
    every unit and drop-in in it as systemd would. It removes and lists what
    does not start through the launcher.
  - **systemd's own line rules.** Units are read the way systemd's parser
    reads them (wrap.py `unit_lines`): a line ends at `\n`, `\r` or `\0`;
    comment lines are skipped even inside a continuation; a line continues
    only if its last backslash is not itself escaped (`X=a\\` does not
    continue). The unit is written back in that normalised form, so the
    file systemd reads is the one that was checked, and a line ending in
    `\\` cannot hide the next `ExecStart=` from the rewrite. A line that ends
    in a backslash and whitespace gets a space back, so it does not start to
    continue either.
  - **Directive allowlist.** A unit or drop-in of a sandboxed group keeps
    `[Unit]` and `[Install]` (relations between units) and, in `[Service]`,
    `[Socket]`, `[Timer]` and `[Path]`, only the directives of wrap.py
    `UNIT_ALLOWED_KEYS` (type, restart, timeouts, kill and resource
    settings, logging; `Standard{Input,Output,Error}` only without a file).
    Everything else is removed and listed in `match.dropped` ("unit
    directive removed"): `Environment=LD_PRELOAD=...`, `EnvironmentFile=`,
    `PassEnvironment=`, `BindPaths=`, `RootDirectory=`, `OpenFile=`,
    `ExecSearchPath=`, `StandardOutput=append:<file>` and the like apply to
    the launcher process itself before it sandboxes anything, or write
    host files. Other sections (`[Mount]`, `[Swap]`, `[Slice]`, ...) are
    emptied; `X-*` sections are kept (systemd ignores them). Trade-off: an
    app unit that needs an environment variable loses it (the launcher
    cannot take variables from the unit); set it with
    `apps.<name>.permissions = [ "--env=NAME=value" ]`, which applies inside
    the sandbox. Who is affected: packages whose user units set
    `Environment=` (rare among GUI apps; listed in the report).
  - **Drop-ins for foreign units are dropped.** A drop-in
    (`<unit>.d/*.conf`) is kept only for a unit the group ships itself (or
    an instance of a template it ships). A package's drop-in for a host
    unit (`xdg-desktop-portal.service.d/`), for a target
    (`default.target.d/` with `Wants=`, which would start the package's
    unit at login), a type-wide one (`service.d/`) or a prefix one
    (`foo-.service.d/`, which systemd applies to every `foo-*.service`,
    even if the package ships a unit `foo-.service`) is removed and listed
    in `match.dropped`. The same holds for an in-package symlink that
    names another drop-in directory (`service.d -> app.service.d`): it is
    removed unless its own name is a unit of the group.
  - **Socket paths are removed.** In `[Socket]`, `ListenStream=`,
    `ListenDatagram=` and `ListenSequentialPacket=` are kept only for
    network ports and addresses and abstract sockets (`@name`). A path
    (any value with `/` or a `%` specifier, such as `%t/ssh-agent`) is
    removed and listed: when the path is taken, systemd unlinks whatever
    is there (a file of the user's, or another program's socket in the
    runtime directory, such as an agent's) and listens in its place, so
    clients of that program would connect to the app. Trade-off: a
    package whose socket-activated user service listens on a path loses
    that socket (the service can still be started directly). Who is
    affected: packages that ship user `.socket` units with a path (rare
    among GUI apps; listed in `match.dropped` and the report). Recommended:
    nothing to configure; if such a socket is needed, define the unit in
    your own configuration (`systemd.user.sockets`) after checking the
    path.
* **System units** (`lib/systemd/system`) of a sandboxed group are not
  rewritten, because the launcher needs a user's session. A unit stays as it
  is and is listed in the manifest's `systemUnits`. The report marks it
  `CHECK`. These files are left out and listed in `leftOut` (wrap.py
  `classify_system_files`):
  - a unit that starts one of the group's programs, by path or by name.
    Without `extraPackagesToWrap` a package with a unit that names any of its
    files is a system component (§5.1 rule 3).
  - `.wants/`, `.requires/` and `.upholds/` links, and drop-ins for a unit
    that the package does not ship, as for user units
  - the programs in `lib/systemd/system-generators`,
    `system-environment-generators`, `system-sleep` and `system-shutdown`,
    which systemd runs as root on its own

  The files of an excluded or passthrough member stay and are listed with it
  in `unwrappedMembers`.
  [security-tradeoffs.md 5.8](security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)
  has the reasons.
* **Code that host programs load** is removed for sandboxed groups (Flatpak
  exports none of it; the app itself runs from its original store paths and
  keeps it): shell start-up and completion scripts (`share/fish`,
  `share/bash-completion`, `etc/bash_completion.d`, `share/zsh`,
  `share/nushell`, `etc/profile.d`, `etc/fish`, `etc/zsh`), Plasma
  `env`/`shutdown` scripts, toolkit, media and audio plugin directories
  (`lib/qt-*`, `lib/gtk-{2,3,4}.0`, `lib/gio/modules`, `lib/gstreamer-1.0`,
  `lib/{ladspa,lv2,dssi,vst,vst3,lxvst,clap}`, `lib/mozilla/{plugins,pkcs11-modules}`),
  file-manager and shell extensions (`lib/nautilus`, `share/nautilus-python`,
  `share/gnome-shell/extensions`), `share/p11-kit/modules`,
  `share/ibus/component`, systemd generators, sleep and shutdown
  hooks, and `environment.d`, Vulkan layer and driver manifests
  (`share/vulkan/{implicit_layer.d,explicit_layer.d,icd.d}`,
  `etc/xdg/vulkan`: the Vulkan loader reads them from `XDG_DATA_DIRS` and
  `XDG_CONFIG_DIRS` and loads the library each one names into every Vulkan
  program; an implicit layer or a driver needs no opt-in), KWin scripts
  and effects (`share/kwin`, `share/kwin-wayland`, `share/kwin-x11`) and
  Plasma packages (`share/plasma`: widgets, look-and-feel and shell
  packages, run by the Plasma shell), OpenXR API layers
  (`share/openxr/1/api_layers`, `etc/xdg/openxr`: the OpenXR loader reads
  them like Vulkan's), Nemo's actions, search helpers and extensions
  (`share/nemo`, `share/nemo-python`, `lib/nemo`) and Cinnamon applets,
  desklets and extensions (`share/cinnamon`, loaded by the Cinnamon
  shell). Other files under `share/vulkan` (the registry) and
  `share/openxr` (runtime manifests, used only when selected) stay. Files
  of excluded or passthrough members of an aggregate stay. A file linked
  from a store path that no group claims (the `symlinkJoin` layout of an
  app joined with a plugin package) counts as the package's own and is
  removed too: a Vulkan layer of such a plugin is not exported. A tree
  shared with excluded or passthrough members is removed file by file, at
  any depth. Each removed tree is listed in `swept` and `match.dropped`.
* **Links out of the store** are removed for sandboxed groups. In `bin/`,
  `sbin/`, `etc/`, `lib/` and `share/` (and these directories
  themselves), at any depth, every symlink that leaves the store on any
  hop is removed, a directory link with everything under it: for example
  `share/kio/servicemenus -> /run/user/1000/app/<appId>/menus`,
  `etc/xdg/autostart -> ...` or `bin/helper -> ...`. A link is resolved
  the way the kernel resolves it, one component at a time, each link
  followed before the `..` after it is applied: every path on the way
  counts, the links its target passes through included, wherever they
  are in the package. So `share/kglobalaccel -> ../s/../../<hash>-x/kga`,
  whose text reduces to a store path, is removed when `s` leads out of
  the store. Passing through the store directory and its parents does not
  count; a link loop counts as leaving. A directory link back to a
  directory above it is not entered again (what is below it is checked
  from there); the build fails past two million entries in one tree, so
  directory links that multiply the paths cannot stall it. What such a link
  points at is decided after the build, by the host or by the app itself,
  which may write `$XDG_RUNTIME_DIR/app/<appId>` (6a). Host programs would
  read it from the profile without any of the sanitising in this section.
  The app runs from its original store paths and keeps its links. Links
  of excluded or passthrough members of an aggregate stay. Each removed
  link is listed in `exports` and `match.dropped` ("link to ..., outside
  the store").
* **Autostart** (`etc/xdg/autostart/*.desktop`): rewritten like desktop
  files, without an alias.
* **Key-file parsing** follows GKeyFile: a repeated group header
  continues the first group of that name (the last value of a key wins),
  and a header may be preceded by whitespace. The rewritten desktop file is
  read back, and every `Exec` in `[Desktop Entry]` and `[Desktop Action *]`
  must start the launcher, else the file is removed. So a second
  `[Desktop Entry]` group cannot keep an unwrapped `Exec` that GLib would
  run.
* **Other launch points**: KDE service menus (`share/kio/servicemenus`,
  read by KIO 6; `share/kservices5`, whose top-level `*.desktop` files
  KIO 6 reads as service menus when their `ServiceTypes` names
  `KonqPopupMenu/Plugin`, and in every directory of which KDE Frameworks 5
  finds service files through ksycoca, `ServiceMenus` included;
  `share/kservices6/ServiceMenus`, which no current reader uses and is
  checked all the same), file-manager actions
  (`share/file-manager/actions`), contractor files (`share/contractor`)
  and kglobalaccel components (`share/kglobalaccel`, whose `Exec`
  kglobalacceld runs on a global shortcut). The suffix (`.desktop`,
  `.contract`) matches in any case, as KIO's file filter does. Below
  `share/kservices5` every `*.desktop` file, at any depth, counts as a
  service menu: whether KConfig reads one as a menu depends on how it
  decodes the file (`\xNN` escapes in keys and values, its whitespace
  rules, the whole file at any size), so flatnix does not try to tell.
  Other KF5 service files there (KParts, KCMs) have no action that starts
  the app and are removed, and so are KIO worker descriptions
  (`*.protocol`), whose `exec` names a library that KF5 programs load.
  Flatpak exports none of `share/kservices5`. Every such file of a
  sandboxed package fails closed. It keeps only the keys of its
  format (5.4.1). Each action whose `Exec` starts one of the group's programs is routed through the
  launcher with file forwarding. Every other action is removed, together
  with its name in `Actions=` or `Profiles=`, and listed in
  `match.dropped` ("launch action removed: Exec does not start
  `<appId>`"). The file is removed when no action is left, or when its own
  `Exec` (contractor, kglobalaccel) does not start the app. A kglobalaccel
  component must be named after the app ID or one of the group's desktop
  IDs (`<id>.desktop`), else it is removed: kglobalacceld finds a
  component by file name, the first one on `XDG_DATA_DIRS`, so a file
  under another app's name would receive the shortcuts the user gave that
  app. The result is read back, and every `Exec` must start the launcher.
  A file of a passthrough member of an aggregate (an app with
  `enable = false` whose menu action starts the group's program) keeps its
  other actions; only the actions that start the group's programs are
  rewritten. Every other launch file counts as the sandboxed package's
  own, a link into a store path no group claims included, also when none
  of its actions starts the app (it is then removed), and also when an
  action starts a passthrough member's program: such an action does not
  make the file that member's. Files of excluded members, and a
  passthrough member's own files that start no sandboxed program, stay
  as they are. A launch file that links out of the store is
  removed with the other links out of the store (above). In `etc/` and
  `share/` a sandboxed group exports only what `EXPORT_ALLOWLIST` names
  (`wrap.py`; [security-tradeoffs 6.8](security-tradeoffs/06-host-exposure.md#68-what-a-sandboxed-app-exports-to-the-host-an-allowlist)):
  the trees of the launch points above, where only the files flatnix
  rewrote stay, the unit directories, and icons, metainfo and man pages
  as they are. Every other file of the group there is removed (thumbnailers,
  toolkit settings, default-handler lists, portal preferences, GSettings
  schemas, translations and so on). A relative link that stays and leads to a
  removed file gets the original file as its target, if that file is plain
  data (`reconnect_links`). A final fail-closed sweep over small
  text files in `share/`, `etc/` and `lib/**/native-messaging-hosts`
  removes anything with an `Exec*=`/`TryExec=` line that names a
  sandboxed group's store path, and every file of a sandboxed group in
  `etc/` or `share/` (but its unit directories) with any such line that
  nothing rewrote. Browser native-messaging manifests in
  `lib/*/native-messaging-hosts`, or one directory deeper, are read as JSON.
  If `"path"` is a group bin, it is pointed at the wrapper script. Every other
  file of a sandboxed group there is removed, also if it names a program of
  another package or `/bin/sh`.
  Removals are listed in the manifest's `exports` or `swept` and the
  profile's `match.dropped`.
* `Icon=` is kept. Icons are read on the host side.
* **Chromium/Electron apps** (a program the group runs carries Chromium's
  setuid-sandbox host, recognised by the names its code reads, spawn.md
  §6.5) cannot start their own sandbox inside flatnix by themselves (no
  user namespaces, no setuid helper). `chromiumSandbox` decides (§9.2):
  zypak, switched off (§8.3), or not wrapped. The manifest lists the
  evidence per group in `engine` and the mode in `innerSandbox`; the report
  says which.

#### 5.4.1 Export sanitisation (Flatpak's export rules)

Everything a sandboxed group's wrapper output contains is visible to the
host: desktop shells, file managers, KRunner and update-mime-database read
it unsandboxed. flatnix applies Flatpak's export rules
(`common/flatpak-dir.c`: `allowed_desktop_entry_keys`,
`export_desktop_file`, `export_ini_file`, `rewrite_mime_xml`;
`common/flatpak-ref-utils.c`: `flatpak_name_matches_one_wildcard_prefix`)
in `lib/mkprofile/flatnix_mkprofile/exports.py`. Files of excluded,
passthrough or foreign members of an aggregate are left alone. Every
change is logged in the build log and listed in the manifest's `exports`
(`{output, file, action: sanitised|removed, appId, detail}`); removals are
also in the profile's `match.dropped` (and so in the report).

* **Strict key-file parsing.** Desktop entries, D-Bus service files,
  search providers, KRunner plugins and the other launch points are parsed with GKeyFile's rules
  (lines end at `\n` or `\r\n` only, leading whitespace is skipped also
  before a `[group]` header, a repeated group is merged, the last of
  repeated keys wins) and written back in one canonical form (one group per
  name, one line per key, no comments). A reader that parses differently
  therefore sees exactly what flatnix checked and rewrote. A file that
  GKeyFile would refuse (a line that is neither a comment, a group nor a
  key, a key before the first group, an invalid group or key name, invalid
  UTF-8), or that contains a raw control character, is not exported at all
  (fail closed, as a failed Flatpak export).
* **Desktop entries** (`share/applications`, `etc/xdg/autostart`):
  - `Type` must be `Application` or `Service`, as in Flatpak. Entries of a
    sandboxed group with any other type (`Link`, `Directory`, none) are
    removed. A `Type=Service` entry is sanitised and its `Exec` routed
    through the launcher like an application's; an autostart entry that is
    not `Type=Application` is removed (session managers start nothing
    else). Other files in `share/applications` (`mimeapps.list`,
    `defaults.list`, `mimeinfo.cache`) are removed, as Flatpak exports only
    `*.desktop` there: they would choose default handlers on the host (the
    profile regenerates the cache).
  - `[Desktop Entry]` keeps only Flatpak's `allowed_desktop_entry_keys`
    (`Name`, `Exec`, `Icon`, `MimeType`, `Categories`, `Keywords`,
    `DBusActivatable`, `StartupWMClass`, ..., the harmless `X-GNOME-*`,
    `X-KDE-*`, `X-Plasma-*` keys on Flatpak's list, `X-Flatpak`,
    `X-Flatpak-RenamedFrom`, `X-Flatpak-Tags`), plus `TryExec`, which
    flatnix sets to the wrapper script or removes (5.4). Everything else is
    dropped: for example `X-KDE-SubstituteUID`, `X-KDE-Username`,
    `X-GNOME-Bugzilla-ExtraInfoScript`, `X-DBUS-ServiceName`,
    `ServiceTypes`, `X-KDE-Protocols`, `X-GIO-NoFuse`, `URL`,
    `AutostartCondition` and the autostart keys of every desktop.
    `X-Flatpak` is always overwritten with the group's app ID.
  - `[Desktop Action *]` keeps `Exec`, `Icon` and `Name`. A group named in
    `Implements=` is kept as in Flatpak, without `Exec`/`TryExec`-like keys
    (no spec defines one there). Every other group is dropped.
  - Localised variants (`Key[xx]`) are kept only for the display keys
    (`Name`, `GenericName`, `Comment`, `Keywords`, `Icon` and the display
    strings on the list); every other key keeps only its plain form, the
    one flatnix checks and rewrites.
  - Autostart entries: dropping the session managers' keys must never
    start more than before. `X-<Desktop>-Autostart-enabled` with any value
    but `true`/`1`, `AutostartCondition`, `X-<Desktop>-autostart-condition`,
    `X-<Desktop>-HiddenUnderSystemd=true` (gnome-session skips such an entry
    when systemd manages the session) or any `X-GNOME-Autostart-Phase`
    (systemd's `xdg-autostart-generator`, used by Plasma and other
    systemd-managed sessions, skips entries that name a GNOME session
    phase) make the entry `Hidden=true` (not started at login) instead.
    Delay keys and other desktops' phase keys only change when an entry
    starts and are dropped (it starts in the normal phase).
* **D-Bus session services** (5.4): the file name must be `<Name>.service`
  (Flatpak's export rule; otherwise the file is removed and listed in
  `dbusServices.removed`), only `[D-BUS Service]` with `Name`, `Exec` and
  (if its unit is rewritten) `SystemdService` is kept. `User=`,
  `AssumedAppArmorLabel=` and other groups are dropped.
* **MIME packages** (`share/mime/packages/*.xml`), as `rewrite_mime_xml`:
  the root must be `<mime-info>` and its children `<mime-type>` in the
  shared-mime-info namespace (update-mime-database requires the same).
  `<magic>` rules are removed and every `<glob>` gets `weight="5"`, so a
  package can neither sniff content nor win a glob conflict against the
  host's types. flatnix also removes `<root-XML>` (matching XML documents
  by their root element) and `<treemagic>` (matching directory trees such
  as mounted media), the other content-based rules, so the app's types are
  recognised by file name only; `<magic-deleteall/>` and
  `<glob-deleteall/>` (no application package needs them) and elements
  outside the namespace; and it refuses any document type declaration (no
  entities are expanded or fetched). Everything else under
  `share/mime` (a generated `mime.cache`, `globs2`, `magic`, per-type
  files) is removed: Flatpak exports `share/mime/packages` only, and the
  NixOS and Home Manager profiles regenerate the database from the
  packages.
* **GNOME Shell search providers**
  (`share/gnome-shell/search-providers/*.ini`): `DefaultDisabled=true` is
  forced, as Flatpak's `export_ini_file` does, so the provider receives no
  search strings until the user enables it. flatnix also requires
  `DesktopId` to be one of the group's own desktop IDs and `BusName` to be
  a name the app may own (5.4, D-Bus services); otherwise the provider is
  removed (the sandboxed app could not answer on another name). Other
  files in that directory are removed.
* **KRunner D-Bus plugins** (`share/krunner/dbusplugins/*.desktop`): the
  file name must match `<appId>.*` (Flatpak's wildcard rule:
  `org.example.App`, `org.example.App.Runner`, `org.example.App-runner`)
  or, wider than Flatpak (which accepts only `<appId>.*` there), one of
  the session bus names the app may own (granted by its Flathub metadata
  or your overrides), and the file is sanitised like a
  desktop entry (`Type` `Application` or `Service`, key allowlist;
  `X-KDE-PluginInfo-EnabledByDefault` is not on it). flatnix also drops
  `Exec` (KRunner reaches D-Bus runners over the bus) and requires
  `X-Plasma-DBusRunner-Service` to be a name the app may own
  (`<name>.*` only for a subtree the app owns). Other plugins and files
  are removed.

* **Other launch points** (5.4; Flatpak exports none of them): service
  menus, file-manager actions, contractor files and kglobalaccel
  components are parsed like desktop entries and keep the keys
  `exports.py` `LAUNCH_FORMATS` lists for their format; other groups are
  dropped.
  - KDE service menus keep their display and match keys (`Type`, `Name`,
    `GenericName`, `Comment`, `Icon`, `MimeType`, `Actions`,
    `ServiceTypes`, `X-KDE-ServiceTypes`, `ExcludeServiceTypes`,
    `X-KDE-Submenu`, `X-KDE-Priority`, `X-KDE-Protocol`,
    `X-KDE-Protocols`, the `X-KDE-*NumberOfUrls` keys and a few more) and
    their restrictions (`X-KDE-AuthorizeAction`, `X-KDE-Require`,
    `TryExec`, `OnlyShowIn`, `NotShowIn`). `[Desktop Action *]` keeps
    `Name`, `Icon`, `Exec`, `TryExec` and `NoDisplay`.
  - File-manager actions keep their display keys, `Profiles`, `ItemsList`
    and match conditions (`MimeTypes`, `Basenames`, `Matchcase`,
    `Folders`, `Schemes`, `Capabilities`, `SelectionCount`, `TryExec`,
    `OnlyShowIn`, `NotShowIn`). `[X-Action-Profile *]` keeps `Name`,
    `Exec` and the match conditions.
  - Contractor files keep `Name`, `Description`, `Icon`, `MimeType`,
    `Exec` and `MaxFileSize`.
  - kglobalaccel components are sanitised as desktop entries and must be
    named after the app ID or one of the app's desktop IDs.
  - Dropped are, for example, `X-KDE-ShowIfDBusCall` (file managers built
    on KDE Frameworks 5 call that D-Bus method on the host bus, with the
    selected files, each time they show the menu), `X-KDE-ShowIfRunning`,
    `X-KDE-SubstituteUID` and `X-KDE-Username` (run the action as another
    user), the file-manager actions' `ShowIfTrue` (a command run each time
    the menu is shown), `ShowIfRegistered`, `ShowIfRunning`, `ExecuteAs`
    and `Path`, an `Exec` in a service menu's `[Desktop Entry]`, and
    kglobalaccel's `X-KDE-Shortcuts` (the default global shortcut, which
    desktop entries lose too).
  - A file-manager menu (`Type=Menu`, only `ItemsList`, no profile) starts
    nothing itself and is removed; its actions stay in their own files.
  - A file that does not parse (a stray line, an invalid key such as
    `Exec[$e]`) is removed. An action whose `Exec` does not parse is
    removed; the rest of the file stays.

Not covered: icons and metainfo are mirrored without an app-ID name
filter (desktop IDs are kept on purpose, 5.4).

**Trade-offs** (no option; the opt-out for an app that needs a dropped
key is to leave it unsandboxed with `exclude` or `apps.<name>.enable =
false`, which also gives up the sandbox):

| what | risk without it | default | who is affected | how to choose / recommended | evidence |
|---|---|---|---|---|---|
| key allowlist for desktop entries, actions, D-Bus services | a package's entry makes the host run or read something outside the sandbox (`X-KDE-SubstituteUID`, `X-GNOME-Bugzilla-ExtraInfoScript`, `AutostartCondition`, `X-DBUS-ServiceName`, ...) | on | apps whose entries use keys outside Flatpak's list: those features are gone (bug-report scripts, KDE service types other than KRunner's, `DocPath`, legacy `Encoding`) | keep it; the same apps lose the same keys as Flathub builds | `exports.py` `ALLOWED_DESKTOP_ENTRY_KEYS`; `ExportSanitisation.test_desktop_key_allowlist`; lib check `export-sanitisation` |
| autostart conditions become `Hidden=true` | dropping a condition, `...-Autostart-enabled=false`, `X-GNOME-HiddenUnderSystemd=true` or `X-GNOME-Autostart-Phase` would start the app at every login (or in sessions that skipped it before) | on | apps whose package ships a conditional, disabled or session-phase `etc/xdg/autostart` entry (for example "start at login" behind a GSettings key): they no longer start at login from that entry | use the app's own "start at login" setting if it writes `~/.config/autostart`, or add your own autostart entry that runs the wrapper in `bin/` | `ExportSanitisation.test_autostart`; lib check `export-sanitisation` |
| localised variants only for display keys | variants of keys that flatnix checks only in their plain form | on | none known (translations of `Name`, `Comment`, `Keywords`, `Icon` stay) | keep it | `test_localised_variants_only_for_display_keys` |
| `Type` other than Application/Service removed | `Link` entries open arbitrary URLs from the menu; unknown types are not checked | on | packages shipping `Type=Link` menu entries (documentation links): gone from the menu | keep it, as Flatpak | `test_type_refused`; lib check |
| only `*.desktop` exported from `share/applications` | a package's `mimeapps.list` or `defaults.list` makes it the default handler for file types on the host | on | packages that ship such lists: pick the default app yourself (file manager, Settings, `xdg-mime default`, Home Manager `xdg.mimeApps`) | keep it, as Flatpak | `ExportPlan.test_desktop_entries`; lib check |
| D-Bus file name must be `<Name>.service` | the file name and the name it activates disagree, so a check by file name and the bus see different services (the D-Bus specification asks for matching names) | on | packages whose service file name differs from its `Name` (the service is not activatable; start the app first) | keep it, as Flatpak | `test_dbus_service_refused` |
| MIME `<magic>` removed, glob weight 5, generated database removed (as Flatpak); `<root-XML>` and `<treemagic>` removed too (stricter) | an app takes over detection of other file types (for example makes HTML or PDF files open in it) | on | apps defining new types that need content sniffing or XML root matching: their files are recognised by name pattern only | keep it | `test_mime_rewrite`, `test_mime_refused`, `ExportPlan.test_mime` |
| search providers `DefaultDisabled=true`, own `DesktopId` and `BusName` | every shell search sends the typed text to the app | on | GNOME users: enable the app in Settings, Search (once) | keep it, as Flatpak | `test_search_provider`, `ExportPlan.test_search_providers` |
| KRunner plugin name and service filter | KRunner sends every query to a name the package picked, or the plugin shadows another one | on | KDE users of apps whose plugin file is not named after the app ID or an owned name: no KRunner plugin; enable kept plugins in KRunner's settings if they are off | keep it, as Flatpak | `ExportPlan.test_krunner` |
| other launch points: key allowlist per format, only actions that start the app, file removed when none is left, every launch file of the package checked (links into other store paths, any suffix case, every `*.desktop` and `*.protocol` file below `share/kservices5`, files whose action starts a passthrough member) | a service menu or file-manager action runs a host command next to the app's own action (`Exec=sh -c ...`), runs it as another user, or makes the file manager call D-Bus or run a command each time it shows the menu; a kglobalaccel component runs a host command on a global shortcut | on | packages whose menus run programs other than the app: those actions are gone (`match.dropped` names each); file-manager menus (`Type=Menu`) are gone; KF5 service files in `share/kservices5` other than service menus that start the app (KParts, KCMs, KIO worker descriptions) are gone for host programs, the app keeps them; kglobalaccel components of sandboxed apps have no default shortcut (assign one in System Settings, Shortcuts) | keep it; Flatpak exports none of these files | `ExportPlan.test_service_menu_keeps_only_attributed_actions`, `test_service_menu_without_attributed_action_is_removed`, `test_contractor_and_file_manager_actions`, `test_kglobalaccel_component`, `test_launch_file_edge_cases`; `LaunchDiscovery`; lib check `export-sanitisation` |
| kglobalaccel component named after the app ID or a desktop ID | a component under another app's name (`org.kde.konsole.desktop`) comes first on `XDG_DATA_DIRS` and receives the shortcuts the user gave that app, which then start the sandboxed app instead (for example a look-alike terminal) | on | sandboxed apps whose component file has another name: no global shortcuts from it (KDE's own apps name it after their desktop ID) | keep it | `ExportPlan.test_kglobalaccel_component_is_named_after_the_app`; lib check `export-sanitisation` |
| links out of the store removed (`bin/`, `sbin/`, `etc/`, `lib/`, `share/`) | the target is chosen after the build, also by the app through `$XDG_RUNTIME_DIR/app/<appId>`; host programs read it unsanitised (service menus, autostart entries, programs on `PATH`) | on | packages that link a file or directory of these trees to a path outside the store (`/run`, `/etc`, `/var`): the link is missing from the profile; the app keeps it | keep it; if a host program needs such a link, create it in your own configuration | `LaunchDiscovery.test_links_outside_the_store_are_removed`, `test_links_are_followed_before_dotdot`, `test_links_at_any_depth_and_in_loops`; lib check `export-links-outside-store` |
| strict parsing, malformed files removed | a file read one way by flatnix and another way by the host | on | packages with malformed key files or MIME XML (rare): that file is missing | keep it; report the malformed file upstream | `test_parser_differentials`, `test_malformed_refused` |

### 5.5 Propagated user-env packages

`nix-support/propagated-user-env-packages` is not mirrored. The wrapper
writes a new file that lists `map wrap (p.propagatedUserEnvPkgs or [])`.
Those wrappers are computed at eval time and recursively, so propagated GUI
apps are sandboxed too. Store paths in the original file that are not covered
by that eval-time list are dropped, with a build-log warning and an entry in
the manifest's `droppedPropagated`. Dropping can only lose convenience,
never sandboxing.

### 5.6 Bundles, Home Manager and opt-outs

* `passthru.flatnixSkip = true` is respected everywhere, unless the
  package is in `extraPackagesToWrap`. It is the escape hatch for package
  authors, so the package decides, not the configuration: both modules
  warn about every package that sets it in a list their hooks wrap
  (NixOS: system and user packages, and the D-Bus service and unit
  packages while their hooks are on), unless `exclude` lists
  it (the acknowledgement) or it is one of flatnix's own (the `flatpak`
  shim, `flatnix-migrate`, the `flatnix` command and
  `flatnix-permissions-diff`, compared by store path, `ownPackages`). The
  report marks the row `CHECK` (`selfOptOut`)
  ([security-tradeoffs.md 5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).
* `flatnixWrapped`, the name `home-manager-path` and, in
  `services.dbus.packages`, the name `system-path` decide nothing on their
  own: the hooks compare a wrapper with what they would build, and the
  environments by store path with each user's `home.path` and
  `config.system.path`. A package that carries `flatnixWrapped` and that
  these settings did not make gets a warning like `flatnixSkip`
  (`isClaimedWrapper`); one that only has the shape of a wrapper is passed
  through by the builder and marked in the report (`foreignWrappers`,
  §5.1 rule 4).
* Home Manager's environment is identity in the NixOS hook. The Home Manager module wraps
  `home.packages` itself, whatever `useUserPackages` says. If the NixOS
  module sees `options ? home-manager` and
  `security.flatnix.homeManager.enable` (default true), it injects the Home Manager
  module into `home-manager.sharedModules`. Without that, Home Manager apps installed
  through `useUserPackages` stay unwrapped, and the module warns.
* Other aggregates (buildEnv and symlinkJoin of several apps) are handled at
  build time by grouping (§5.1 rule 4), not refused.

### 5.7 Wrapper output layout

interfaces.md §4.2 has the exact tree. The wrapper builds the package's
first output and its `outputsToInstall`. Those are a `cp -rs` mirror plus
the rewritten files, `share/flatnix/` and
`nix-support/flatnix-manifest.json`.

The result's other outputs (`dev`, `debug`, `doc`, `info` and others) are
*inert mirrors* of the original outputs (wrapPackage.nix `inertOutput`):
links to their `share/{man,info,doc,gtk-doc,devhelp,licenses}`, `include`,
`lib/pkgconfig`, `share/pkgconfig`, `lib/cmake`, `share/aclocal` and
`lib/debug`, nothing else. They are built only when a profile selects
them, so wrapping still never builds or fetches them. They are inert
because buildEnv links `environment.extraOutputsToInstall` outputs into the
system and per-user profiles (on NixOS `doc` and `info` by default, `debug`
with `enableDebugInfo`, `devdoc`, `devman` and `devinfo` with
`documentation.dev`). An original `doc` output could otherwise put an
unwrapped `bin/`, autostart entry, D-Bus service or unit into
`/run/current-system/sw`.

Trade-off: a program or data file outside those trees of a non-installed
output (for example a `dev` output's `bin/foo-config`) is not in the
profile. If one is needed, list the package in `security.flatnix.exclude`
(it then runs unsandboxed) or install that output through a profile
flatnix does not wrap. Debuggers may still load scripts that debug
information names (`lib/debug`), as for any package.

`name`, `pname`, `version`, `meta` (with the same `outputsToInstall` and
`priority`) and passthru attributes are preserved, plus `unwrapped = pkg`,
`flatnixWrapped = true` and `flatnixSpec` (the builder input). `bin/<x>` is
a 2-line shell script (`pkgs.runtimeShell`, which is bash):

```sh
#!/nix/store/…-bash-…/bin/bash
exec /nix/store/…-flatnix-run-…/bin/flatnix-run --profile /nix/store/<wrapper>/share/flatnix/<appId>.profile.json -- /nix/store/<orig>/bin/<x> "$@"
```

Rationale: makeBinaryWrapper costs a C compile per binary, and argv0 tricks
are fragile. Shell startup takes about 1 ms.

### 5.8 Closure

`storeClosure` (file, one store path per line, sorted, unique) is the closure
of: the group's owner output(s) in `outputsToInstall`, the `/bin/sh` provider
(`pkgs.bash`), `coreutils` (for `/usr/bin/env`) and `flatpak-xdg-utils`
(`xdg-open` and `xdg-email` through the portal on `PATH`). It is computed by
`exportReferencesGraph` in the same derivation (no extra closureInfo
derivation). It excludes the launcher, `bwrap` and xdg-dbus-proxy, which run
outside the sandbox.

### 5.9 Overrides keyed by app ID

App IDs are only known at build time. The module therefore serialises the
relevant `apps.*` entries into each wrapper's `spec.json`: entries whose
key == `lib.getName p`, plus all entries whose key looks like an app ID
(contains a `.`). The builder applies the entry whose key == the resolved
app ID, then the one keyed by pname (pname wins on conflict).

Cost: adding or changing an app-ID-keyed override (even one that matches
nothing) rebuilds every wrapper. These are small runCommands, but on a
desktop about 200 derivations including the system manuals, against about
17 for a package-name key. flatnix accepts this cost for simplicity and
correctness. The user documentation recommends package-name keys
([Per-app overrides](configuration.md#per-app-overrides)).

### 5.10 FHS mode (`buildFHSEnv` packages)

The design is in `docs/spawn.md` §7; this section describes what the code
does. A `buildFHSEnv` package (nixpkgs `build-fhsenv-bubblewrap`) is a
script that execs bubblewrap with an FHS root. Inside flatnix, `bwrap`
cannot create a user namespace, and allowing it would let the app
rearrange its own mounts and replace `/.flatpak-info`. flatnix therefore
builds the FHS root inside its single `bwrap` (§6.14) and never runs the
package's script.

* **Detection (evaluation, no IFD).** `passthru.fhsenv` (a derivation) and
  `passthru.args` (set by `build-fhsenv-bubblewrap`), or
  `passthru.flatnixFhs = { rootfs; runScript; multiArch; extraBwrapArgs; }`
  for other builders. The spec gets `fhsEnv = { rootfs, init, launchers,
  multiArch, extraBwrapArgs, extraPreBwrapCmds, privateTmp, triplet }`
  (`triplet`: the host platform's `<cpu>-<kernel>-<abi>`); `rootfs`, `init`
  and `launchers` are added to `exportReferencesGraph`. With `fhs.enable = false` the spec says
  `disabled` and the builder passes the package through (reason
  `fhs-disabled`, also with `force`: a normal wrapper would only start a
  nested `bwrap` that fails).
* **Init script** (`init`, an eval-time `writeShellScript`, so it is in
  the closure): `/bin/ldconfig -f /etc/ld.so.conf -C /run/flatnix/fhs/ld.so.cache`
  (the root's ldconfig, the 32-bit one for multi-arch roots, as in nixpkgs),
  else the 64-bit glibc's (when the 32-bit one cannot run without the
  multiarch filter). Each launcher script sources it first. It replaces nixpkgs' static
  `container-init`: the environment is allowlisted (§6.6), so no
  `LD_PRELOAD` can break the first dynamic exec.
* **Launchers** (`launchers`, a small derivation of its own:
  `flatnix-mkprofile fhs-launchers`, `lib/mkprofile/flatnix_mkprofile/fhs.py`).
  A launcher is a `bin/` or `sbin/` entry of the package that is a
  bubblewrap script (a small text file naming the root and `bwrap`).
  Several launchers can share one root and run different programs: their
  `runScript`s differ (nixpkgs: `executableName`, or one buildFHSEnv's bin
  linked into another's). Nothing is matched by name: nixpkgs' bubblewrap
  command mounts each launcher's own init script at `/init`
  (`--symlink <store path> /init`, the one fixed point of
  `build-fhsenv-bubblewrap`), which sources the root's `/etc/profile` and
  execs that launcher's `runScript`. For each launcher the derivation
  writes `<launchers>/bin/<name>`: `source <init>`, then the commands of
  its `/init`, with `PATH=${PATH#/run/wrappers/bin:}` after each
  `source /etc/profile` (the root's profile puts the host's setuid wrapper
  directory first; it never exists in the sandbox, I5), and
  `launchers.json` (launcher to script). A launcher with no `/init` entry, or several, cannot
  be told apart from the others, and an `/init` that is not a bash or sh
  script (`#!` line) or has not exactly one line naming `/etc/profile`, a
  plain `source /etc/profile`, cannot be copied: such a launcher is listed
  in `launchers.json`'s `errors` and the wrapper build fails, naming the
  package, the launchers and how to leave it unsandboxed
  (`apps.<name>.enable = false`, `exclude` or `fhs.enable = false`; in the
  report: decision `error`), instead of starting the wrong program. `passthru.flatnixFhs` declares one `runScript` (flatnix
  builds its `/init`: `source /etc/profile; exec <runScript> "$@"`), which
  applies while the package has one bubblewrap script; with several the
  build fails the same way.
* **Builder.** The package's launchers count as the package's own files
  (owner SELF); each one's `command.binaries` entry, and so its bin
  script, desktop `Exec` and `command.default`, is its script under
  `launchers` (one script under several names is one launcher). An `Exec`
  line (desktop entries and their actions, D-Bus services, unit `Exec*=`)
  or the default command may name a launcher by its bare name or by a path
  that leads to its bubblewrap script, such as `$out/bin/<name>` written
  into the package's own desktop entry: both become the launcher's script
  under `launchers`, also behind an `env` prefix. The bubblewrap script is
  not in the sandbox, so the path as written would fail with
  `execvp: No such file or directory`. The group closure is that of the
  package's outputs, the root, the init and `launchers` (each launcher's
  `/init` and `runScript`), never following a reference into a
  bubblewrap script (bubblewrap and `container-init` stay out).
  `command.path` starts with the root's `usr/bin` and `usr/sbin`. A multi-arch root adds the layer
  `nix-fhs:multiarch` (`--allow=multiarch`) after nix-overrides, so user
  overrides can take it away again. This is the one grant FHS mode takes
  from the package's metadata (`fhsenv.isMultiBuild`,
  `passthru.args.multiArch`, `flatnixFhs.multiArch`): without it no 32-bit
  program of the root runs. It is not silent, because Flatpak's multiarch
  filter also stops filtering socket families (`seccomp/README.md`: i386
  `socketcall`), so `socket(AF_ALG)`, `AF_VSOCK`, `AF_PACKET`, `AF_KEY`, ...
  reach the kernel (and may autoload its modules) where the plain filter
  returns `EAFNOSUPPORT`. While the grant is in effect after the user's
  overrides the manifest has `fhs.multiarchFilter = true` and the report
  says `CHECK`; `apps.<name>.permissions = [ "--disallow=multiarch" ]`
  removes it (32-bit programs then die of SIGSYS). The `CHECK` is not
  limited to FHS mode: whenever the filter is on after every layer, the
  group's `multiarch.from` lists the layers that granted it
  (`flathub:<id>`, `nix-overrides:<id>`, `nix-fhs:multiarch`,
  `apps.<name>.permissions`; a `--disallow=multiarch` drops the layers
  before it) and the report names them in one `CHECK` per group
  (security-tradeoffs.md 1.3). A Flathub entry's grant was written for
  Flathub's build; the nixpkgs build that receives it may be 64-bit
  only. The profile's `fhs`
  object gains `rootfs`, `init`, `ldSoConf` (nixpkgs' `container-init` list,
  with the host's multiarch triplet, for example `aarch64-linux-gnu`, where
  `container-init` always writes `x86_64-linux-gnu`), `glibcEtc`,
  `launcherInits` and `multiArch`. `launcherInits` maps the path of each
  bubblewrap script of the package to the init script its launcher runs
  instead. A package can reach a launcher by its path rather than through
  its own `bin/` entry: `wrapProgram` (makeWrapper or makeBinaryWrapper)
  around a launcher moves the launcher's link to `bin/.<name>-wrapped`
  and puts a wrapper that execs that path at `bin/<name>`, as
  `appimageTools` packages that set or unset variables do. The wrapper is
  the package's own program and runs as it is, with its variables; the
  launcher links each path in `launcherInits` to its init (§6.14), so the
  wrapper's exec reaches the init instead of a missing file. `glibcEtc` is
  found from the files, not from store names: the `PT_INTERP` (dynamic
  loader) of every ELF file in the root's
  `ldSoConf` directories (glibc's `libc.so.6` names its own `ld.so`, 64- and
  32-bit) gives the loader's store path, whose `etc/` that loader reads
  `ld.so.cache` from (nixpkgs' glibc); each such path in the closure with a
  real `etc/` directory is listed. A directory that is a link into the store
  (a `buildEnv` root links a directory only one package provides) is
  scanned; the root's own aliases (`lib64 -> /usr/lib64`) resolve outside
  the store and are skipped. An empty result is logged as a warning; more
  than 8 loaders (the launcher's limit) fail the build. The manifest group gets
  `fhs = { rootfs, multiArch, dropped, check, multiarchFilter }`.
* **The package's own `bwrap` options are never applied.** `extraBwrapArgs`
  and `extraPreBwrapCmds` are part of the package (`passthru.args`), and a
  package must not pick its own grants (§1, `docs/spawn.md` §7.4). Every
  entry is listed in `fhs.dropped` with the reason. flatnix keeps no list of
  "known" options, because which ones a launcher sets is per-package
  knowledge. So every entry, and every non-empty `extraPreBwrapCmds`, makes
  the report say `CHECK`. Grant what is needed with
  `apps.<name>.extraBinds` or `permissions`. `privateTmp`, `unshare*`,
  `dieWithParent` and `chdirToPwd` are ignored: flatnix's per-app `/tmp`,
  namespaces and cwd rules apply.
* **Excludes.** Lutris, Heroic, Bottles, itch, appimage-run and
  steam-run stay in the built-in excludes (§5.1 rule 5); Steam is wrapped
  (§9.3). `steam-run`'s job is to run arbitrary programs, which a sandbox
  without home access cannot do usefully. `extraPackagesToWrap` sandboxes
  it (strict profile plus the user's grants, `vm-fhs-env`).

## 6. Launch-time decisions

### 6.1 Instance ID and directories (shared with real Flatpak)

Base = `realpath($XDG_RUNTIME_DIR)/.flatpak` (created 0755 if missing). The
portal looks under its own `g_get_user_runtime_dir()`, so the launcher and the
portal must agree on `XDG_RUNTIME_DIR`. On NixOS both are `/run/user/$UID`.

1. **GC first**: an exact port of `flatpak_instance_iterate_all_and_gc()`. For
   every all-digits directory whose `.ref` exists, has `st_mtime + 3 < now`,
   and `F_GETLK` reports unlocked: `rm -rf <id>` and `<id>-private`. Per-app
   directories are GC'd as Flatpak does it.
2. **Allocate**: loop: `id = getrandom u32` as decimal; `mkdir(base/id, 0755)`;
   on `EEXIST` retry, on anything else fail. Create `id/.ref` (O_CREAT,
   0644, empty) and take `F_SETLK F_RDLCK` on it, held on an fd that is
   `O_CLOEXEC`. The launcher keeps the lock until the sandbox has exited
   (§6.12), like the per-app lock of item 7. `bwrap`'s `--lock-file` takes a
   second read lock, but only after all mounts. On a loaded machine that can
   be later than the 3-second mtime grace in step 1, which Flatpak relies
   on. flatnix uses numeric IDs so that its
   instances are indistinguishable from Flatpak instances to the portal,
   the Background portal, `flatpak ps` and Flatpak's GC.
3. `id-private/` (0700) holds `run-environ` (0400, the caller's environ,
   NUL-separated), as in Flatpak.
4. `id/info`: the full keyfile (§6.2), 0644, written atomically. Two fds
   opened O_RDONLY on it are used for `--file` and `--ro-bind-data`.
5. `id/bwrapinfo.json`: `open(O_RDWR|O_CREAT|O_TRUNC, 0644)`, passed as `--info-fd`.
6. `id/pid`: `bwrap`'s pid (the launcher's child, §6.12), as in Flatpak's
   spawn path.
7. **Per-app directory** `base/<appId>/` with `.ref`, `tmp/`, `xdg-run/` and
   `dev-shm/` (if `per-app-dev-shm`), as
   `flatpak_instance_ensure_per_app_*` does. The runtime directory members
   are created on the host as symlinks inside `xdg-run/` (`.flatpak`, `flatpak-info`,
   `bus`, `wayland-N`, `pulse`, `doc`, `app`, `p11-kit` link to
   `../../flatpak/<m>`; `flatpak-info` to `../../../.flatpak-info`). Coexistence:
   if a real Flatpak with the same app ID is installed, both share `tmp`,
   `xdg-run` and `~/.var/app/<appId>`. This is intended: the same identity
   shares the same data, and the user documentation says so.
8. **eol-rebase data migration** (`run/appdata.rs`, `docs/updates.md` §3).
   When the profile's `match.eolRebasedFrom` names the ID that Flathub
   renamed the app from, the launcher handles `~/.var/app/<old>` before it
   creates `~/.var/app/<appId>`, as Flatpak's `previous_ids` handling does.
   If the new directory is missing, it renames the old one and leaves a
   symlink `<old> -> <appId>`. Every previous directory that exists is
   exposed read-write. A failure is only a warning. [+] An old ID that is
   installed as a real Flatpak is skipped: its directory is neither moved
   nor exposed.

### 6.2 `/.flatpak-info` content

Written with a port of `flatpak_context_save_metadata(flatten=TRUE)` plus the
app-info groups. Groups and keys:

```ini
[Application]
name=<appId>
runtime=runtime/org.flatnix.Platform/<arch>/<nixos release, e.g. 26.11>
[Instance]
instance-id=<id>
instance-path=<home>/.var/app/<appId>
branch=stable
arch=<flatpak arch: x86_64|aarch64|…>
flatpak-version=<profile.flatpakInfo.flatpakVersion>   (pkgs.flatpak.version at build, e.g. 1.18.6)
session-bus-proxy=true          (unless sockets has session-bus)
system-bus-proxy=true           (unless sockets has system-bus)
flatnix-version=<launcher version>      (extra key; ignored by every reader)
[Context] …  [Session Bus Policy] …  [System Bus Policy] …  [Accessibility Bus Policy] …
[Environment] …  [Policy <subsystem>] …  [USB Devices] …  [X-DConf] …
```

`app-path`, `runtime-path`, `original-app-path`, `app-commit` and
`runtime-commit` are omitted. With these keys absent, xdg-desktop-portal's
`remap_path` passes paths through unchanged, which is correct because store
paths sit at the same location inside and outside. `extra-args`, `sandbox`,
`build` and `devel` are omitted.

### 6.3 bwrap argv (canonical order)

All arguments go into a sealed memfd and are passed as `--args <fd>`
(NUL-separated, `flatpak_bwrap_bundle_args`). The final exec is
`execve(bwrap, ["bwrap","--args",N,"--",cmd,args…], envp=[])`. Every fd
that is not explicitly passed is O_CLOEXEC. The section letters A to P
follow the order of Flatpak's `flatpak_run_app()` (`common/flatpak-run.c`),
and `launcher/src/run/mod.rs` marks the same sections. The tags: `[=]`
identical to Flatpak, `[≈]` adapted for the Nix store, `[+]` flatnix only,
`[−]` omitted.

```text
A  --clearenv                                                    [=] (1.18.6 default; cosmetic, envp is empty anyway)
   --ro-bind P P   for every P in sorted(storeClosure ∪ host closures ∪ icon dirs)    [≈ replaces --ro-bind-fd /usr, /app, extensions]
                   (icon dirs: <target>/share/icons of each link target of the *system* profile's icon farm, never the farm root; §6.4)
   --ro-bind <store closure of a granted symlink's store target>   [+] (e.g. ~/.config/x -> /nix/store/…; §6.4)
   --ro-bind <store closure of each Qt plugin / store file a plugin's configuration names>   [+] (host theming, §6.13)
   --symlink <bash>/bin/sh /bin/sh ; --symlink <coreutils>/bin/env /usr/bin/env            [+ FHS shims; no /usr merge links]
B  --unshare-user --disable-userns   (only if bwrap is not setuid; else nothing)           [=]
   --proc /proc --unshare-pid --dir /tmp --dir /var/tmp --dir /run/host                    [=]
   --perms 0700 --dir /run/user/<uid> --setenv XDG_RUNTIME_DIR /run/user/<uid>             [=]
   --symlink ../run /var/run --ro-bind-try /proc/self/ns/user /run/.userns
   --symlink /etc/timezone /var/db/zoneinfo
   --ro-bind /sys/{block,bus,class,dev,devices} (each if accessible)                       [=]
   --ro-bind-data /etc/passwd ; /etc/group ; /etc/pkcs11/pkcs11.conf                       [=] (same content format)
   --ro-bind /etc/machine-id /etc/machine-id                                               [=]
   (runtime /etc entries) → flatnix /etc set:                                              [≈]
       --ro-bind-data /etc/nsswitch.conf ("passwd: files\ngroup: files\nshadow: files\nhosts: files dns\nnetworks: files\nprotocols: files\nservices: files\nethers: files\nrpc: files\n")
       --ro-bind <realpath /etc/fonts> /etc/fonts                (if exists)
       --ro-bind <realpath f> f  for f in /etc/ssl/certs/ca-certificates.crt, /etc/ssl/certs/ca-bundle.crt, /etc/pki/tls/certs/ca-bundle.crt (each if exists)
       --ro-bind <realpath> /etc/asound.conf (if exists); /etc/alsa: each file (depth ≤ 3) from its realpath at its own name
           (both only with sound access: sockets=pulseaudio, devices=all, a host/xdg-run/run filesystem or any extraBinds; §6.4)
       --symlink ../run/host/os-release /etc/os-release
   --bind-fd ~/.var/app/<id>/cache /var/cache ; data /var/data ; config /var/config ; cache/tmp /var/tmp   [=]
   tzdata: --ro-bind <realpath /etc/zoneinfo> /usr/share/zoneinfo
           --symlink ../usr/share/zoneinfo/<TZ> /etc/localtime ; --ro-bind-data /etc/timezone "<TZ>\n"   [=]
           --symlink ../usr/share/zoneinfo /etc/zoneinfo                                   [+ nix glibc TZDIR default]
   --seccomp <fd of <filtersDir>/<name>.bpf>                                               [=] (Flatpak's filter, byte-identical, §1)
       [+] options.ioUring = deny: --add-seccomp-fd <that fd> --add-seccomp-fd <fd of <filtersDir>/stacked/no-io-uring.bpf> instead (§6.5)
   monitor: try org.freedesktop.Flatpak.SessionHelper.RequestSession → as Flatpak          [≈]
            [+] only the helper's own paths are used: monitor = <runtime dir>/.flatpak-helper/monitor
            (a directory), pkcs11 socket = <runtime dir>/.flatpak-helper/pkcs11-flatpak-<pid> (a socket),
            both lstat-checked, owned by the user, no symlinks; any other path in the reply is ignored
            with a warning (whoever owns the name must not choose host paths to mount)
            else --ro-bind /etc/{host.conf,hosts,gai.conf} (each if exists) and, after D,
            [+] --ro-bind <base>/<id>-private/monitor /run/host/monitor --symlink /run/host/monitor/resolv.conf
            /etc/resolv.conf: a copy the launcher updates while the sandbox runs (run/monitor.rs). A bind
            of the file would stay on the old one when a network manager renames a new one over it.
            With an extraBinds entry for /etc/resolv.conf it is a plain --ro-bind below that entry
C  (ld.so.conf / ld.so.cache)                                                              [−] not needed with Nix RPATHs
D  --ro-bind <base>/<id> /run/flatpak/.flatpak/<id> --lock-file /run/flatpak/.flatpak/<id>/.ref  [=]
   --perms 0600 --file <fd1> /.flatpak-info --ro-bind-data <fd2> /.flatpak-info             [=]
   --setenv container flatpak --ro-bind-data <fd> /run/host/container-manager ("flatpak\n") --info-fd <fd>   [=]
E  --bind <base>/<appId>/xdg-run /run/user/<uid>                                           [=]
F  options.dconf only (dconf.enable, off): --ro-bind-data <fd> /etc/glib-2.0/settings/defaults,  [≈]
   --ro-bind-data <fd> /etc/glib-2.0/settings/locks (each if not empty); the user's values under
   the checked migrate-path to ~/.var/app/<id>/config/glib-2.0/settings/keyfile if absent
   (no symlink followed; a paths key's user value only below that migrate-path) [+]
G  --bind <doc mount>/by-app/<appId> /run/flatpak/doc   (if Documents.GetMountPoint works) [=]
H  flatpak_run_add_environment_args port, same internal order:                             [=]
     ipc/net unshare; devices; exports incl. /tmp → --bind <base>/<appId>/tmp /tmp;
     $HOME handling (see below); persist (--bind-fd); ~/.var/app hide + bind; xdg-user-dirs data;
     xdg-data/xdg-config/xdg-cache <sub> grants also at ~/.var/app/<id>/{data,config,cache}/<sub>, as Flatpak [≈]:
       [+] the source's realpath must stay in its XDG base directory (or the store), outside and not
       above the runtime directory, and not in a path the exports hide (~/.local/share/flatnix/overrides,
       Flatpak's user directory); a hidden path below the source gets a --tmpfs at the mirrored path
     host theming (§6.13) [+]: --tmpfs ~/.var/app/<id>/config/<gtk-3.0|gtk-4.0|qt dir>, one bind of each
       resolved entry (--ro-bind of a store path, --ro-bind-fd of anything else), --remount-ro (or one
       --ro-bind of a store directory); --ro-bind-data of plugin configuration files with rewritten paths;
     sockets: wayland (+ --sync-fd), x11 (+ Xauthority data), pulseaudio, ssh-auth, pcsc, cups, gpg-agent;
     session/system/a11y bus binds (proxy sockets or real ones for session-bus/system-bus)
     Links: a link on a granted path is followed only if this launch cannot have made it, and
                never into other sandboxes' data (linktrust.rs, security-tradeoffs.md 6.10). Every
                export is --bind-fd/--ro-bind-fd of an fd opened at the checked path without following
                links (a dry run prints the path form)
     Export guard [+]: after realpath, refuse any export under $XDG_RUNTIME_DIR/{.flatpak,.flatpak-helper,.dbus-proxy,.flatnix}
     host/host-root [+]: after --bind / /run/host/root, --tmpfs /run/host/root<d> for each of those guarded
                         dirs that exists and is not a symlink (so bwrap never creates a host directory)
I  --ro-bind <base>/<appId>/.ref /run/flatpak/per-app-dirs-ref --lock-file /run/flatpak/per-app-dirs-ref   [=]
J  gssproxy / systemd-resolved varlink (with network); journal socket + stdout             [=]
K  fonts: ro-bind user font dirs at /run/host/user-fonts (and -legacy, -cache as Flatpak);  [≈]
          [+] these and $XDG_DATA_HOME/icons are bound like host theming's sources: --ro-bind-fd of a
          directory opened without following symlinks; the path itself may be a symlink only into the
          store; nothing in, below or above the runtime directory (so a link that an app with
          xdg-cache or xdg-data write access planted there cannot choose what the next sandbox
          mounts). Trade-off: a user's own link
          elsewhere (e.g. ~/.local/share/fonts -> a synced folder) is not mounted, with a warning: the
          launcher cannot tell it from a planted one; use a real directory or extraBinds
          --ro-bind-data /run/host/font-dirs.xml ; --ro-bind-data /run/flatnix/fonts.conf
          (FONTCONFIG_FILE=/run/flatnix/fonts.conf includes /etc/fonts/fonts.conf and font-dirs.xml)
   icons: <system profile>/share/icons → /run/host/share/icons ; $XDG_DATA_HOME/icons → /run/host/user-share/icons ;
          icon *themes* of the user's profiles (share/icons/<theme> with index.theme, not hicolor/locolor,
          one package each) → /run/host/profile-share/<n>/icons/<theme>                     [≈]
   themes (options.hostTheming, §6.13): share/{themes,color-schemes,<Qt plugin key>}/<name> of the system and user
          profiles (one package each) → /run/host/share/<dir>/<name>, /run/host/profile-share/<n>/<dir>/<name>;
          $XDG_DATA_HOME/{themes,color-schemes,<Qt plugin key>}/<name> → /run/host/user-share/<dir>/<name>;
          ~/.themes/<name>, ~/.icons/<name> → /run/host/user-home-share/{themes,icons}/<name>;
          $XDG_CONFIG_HOME/kdeglobals → /run/host/user-config/kdeglobals
          (--ro-bind <realpath> from the store, --ro-bind-fd <fd opened without following links> otherwise)   [+]
          Qt plugins: --dir /run/host/qt-plugins/<major>/<platformthemes|styles>, --symlink <plugin realpath>
          <that dir>/<file> (the plugin's store closure is bound in step A)                  [+]
   GPU (always, like Flatpak's GL extension): --symlink <realpath> /run/opengl-driver (and -32)  [≈]
L  --symlink /app/lib/debug/source /run/build ; --symlink /usr/lib/debug/source /run/build-runtime   [=] (dangling, kept for parity)
M  extraBinds (profile, validated)                                                         [+]
   then, right after each mount above that would show a hidden directory (step H) below its source:
   --tmpfs over it, and first the directories above it over themselves, each opened below that source
   without following links (--bind-fd, --ro-bind-fd in a read-only mount)                  [+]
N  runtime-dir symlinks: created on the host in xdg-run (E)                                [=]
O  --remount-ro /                          (if options.readOnlyRoot)                       [+ hardening]
P  --setenv K V …  (sorted by key)                                                         [=] format; [≈] contents (§6.6)
   --  <cmd> <args…>
```

`$HOME` when not exported (no `home`/`host`): Flatpak emits `--dir $HOME` (an
ephemeral, writable directory on the root tmpfs). With `readOnlyRoot`, flatnix
emits `--tmpfs $HOME` at the same position instead. This keeps the ephemeral,
writable semantics (Chromium's `~/.pki`, apps that ignore XDG) while `/` is
read-only. Paths under `$HOME` (`.var/app`, persist) are mounted on top as in
Flatpak.

### 6.4 Host closures (`/etc/flatnix/host.json`)

Wrappers must not depend on the host configuration (§3). So the module
writes, and the launcher reads (`profile.hostClosures.index`):

```json
{ "schemaVersion": 1,
  "closures": { "/nix/store/…-graphics-drivers": "/nix/store/…-closure-info/store-paths",
                "/nix/store/…-graphics-drivers-32": "…", "/nix/store/…-fontconfig-etc": "…", "/nix/store/…-alsa-conf": "…" } }
```

Keys are store-path roots. Values are closureInfo `store-paths` files. The
module's roots:
* GPU: `config.systemd.tmpfiles.settings.graphics-driver."/run/opengl-driver"."L+".argument`,
  and the `-32` one if it exists. Only when `hardware.graphics.enable`. This
  is driversEnv, which includes `extraPackages` such as NVIDIA and VA-API
  drivers.
* fonts: `config.environment.etc.fonts.source` (when fontconfig is enabled).
* alsa: the sources of `environment.etc."asound.conf"` and
  `environment.etc."alsa/conf.d"` when they are defined.

Launcher algorithm for every host path it exposes (`/run/opengl-driver`,
`/run/opengl-driver-32`, `/etc/fonts`, `/etc/alsa`, `/etc/asound.conf`,
`LOCALE_ARCHIVE`):
1. `S = store root of realpath(path)`.
2. If `S` is a key in an index, bind every path in that closure.
3. Else, if `hostClosures.fallback == "nix-store"`, run
   `<tools.nixStore> -qR S` with the system's nix configuration only
   (`NIX_USER_CONF_FILES=/dev/null`, `NIX_CONFIG` unset: an app with a
   home or xdg-config grant can write `~/.config/nix/nix.conf`, whose
   `plugin-files` would load into this process outside the sandbox).
   Cache the result in
   `$XDG_RUNTIME_DIR/.flatnix/cache/v2/closures/<basename S>`. Store paths
   are immutable, so the cache is never invalidated; it lives on a tmpfs and
   starts empty after a reboot.
4. Else bind `S` alone and warn.

**Cache location (security).** The cache is
`$XDG_RUNTIME_DIR/.flatnix/cache/v2/{closures,farms}` (directories 0700,
files 0600), not `$XDG_CACHE_HOME/flatnix`: any app with home access could
write there and make the launcher bind arbitrary store paths into later
sandboxes. The runtime-directory path is on the export guard list and the
`extraBinds` source guard, so no sandbox can reach it. Reads use
`O_NOFOLLOW`. Writes go to an `O_EXCL|O_NOFOLLOW` temporary file that is
then renamed. Entries are validated again on read: a closure must contain
its own root, and a farm entry must be `<root>/share/icons`. A
`~/.cache/flatnix` from older versions is ignored and can be
deleted.

**Store binds never follow links.** Every store path bound from a closure,
the host index, the cache or an icon farm is checked with `lstat` first: a
store root that is itself a symlink becomes `--symlink <target> <path>`; any
path whose realpath differs from itself is refused; paths whose root is
already bound are skipped.

**Icon farms** (directories of symlinks such as the system profile's
`share/icons`): only farms whose realpath is in the store are walked (depth
≤ 4). For each link target only `<package>/share/icons` is bound, never the
whole package and never the farm root itself; nested farms are followed. No
closures: icons are data (the nixpkgs flatpak `fix-fonts-icons.patch` uses
the same rule). The result is cached keyed by `realpath(farm root)`.
`$XDG_DATA_HOME/icons` is mounted at `/run/host/user-share/icons` but not
walked. Per-user profiles (`/etc/profiles/per-user/$USER/share`,
`~/.nix-profile/share`) are used only when their realpath is in the store,
and they are not walked either: binding the targets of their icon farms
would list the user's Home Manager / `nix profile` packages under
`/nix/store` and in `/proc/self/mountinfo` (Flatpak exposes no such list).
Only their icon themes are mounted: every `share/icons/<theme>` with an
`index.theme`, other than `hicolor` and `locolor` (where apps install their
icons), whose realpath is a directory of one package (not one the profile
merged), at `/run/host/profile-share/<n>/icons/<theme>`. So themes installed
with Home Manager apply in the sandbox; other apps' icons from those
profiles do not.

**Granted symlinks into the store** [+]. A `--filesystem` grant (or a path
below one) that is a symlink into `/nix/store` (Home Manager dotfiles) is
not refused as `/nix` would be: the store root of its target is recorded,
its closure (index or fallback) is bound read-only, and the link is
recreated as Flatpak does for any symlink. A grant that names `/nix` or the
store directly stays refused ("reserved by flatnix"); a link through
`/nix/var/nix/profiles` is refused too.

**ALSA.** `/etc/asound.conf` is bound from its realpath. `/etc/alsa` is
walked file by file (depth ≤ 3): each file is bound from its realpath at its
own name, and the closures of the store roots behind those files are bound
through the index or the fallback. With PipeWire's ALSA plugin configured,
this brings PipeWire's closure (about 200 store paths) into the sandbox,
read-only. ALSA configuration and its closures are only bound for apps with
sound access (`sockets=pulseaudio`, `devices=all`, a granted filesystem that
may contain a sound server socket: `host`, `xdg-run[/...]` such as
`xdg-run/pipewire-0`, or a path below `/run`; or any `extraBinds`); for
every other app they are useless, and each store mount adds about 50 µs to
`bwrap`'s set-up (§8.5).

Files that only need their own content are bound by following symlinks,
with no closure: CA bundles, zoneinfo, `LOCALE_ARCHIVE` (its store root is
bound, and inside the sandbox `LOCALE_ARCHIVE` is set to the realpath,
because the host value, usually under `/run/current-system`, does not exist
there; without it glibc falls back to the C locale).

### 6.5 Seccomp

`name = "base"` if no flag is set, else the enabled flags of
`devel, multiarch, bluetooth, canbus` in that order, joined with `-`. Flags
come from the evaluated context features. A profile that allows user
namespaces (I4) appends `userns` (cli profiles) or `nsnomount` (GUI
profiles). The file is `<seccomp.filtersDir>/<name>.bpf`. A missing file is
a hard error (I4). It is opened O_RDONLY without CLOEXEC and passed as
`--seccomp <fd>`. The launcher calls `personality(PER_LINUX)` before
execve, as Flatpak does.

[+] With `options.ioUring = "deny"` the launcher also opens
`<seccomp.filtersDir>/stacked/no-io-uring.bpf` (missing: a hard error) and
passes both files as `--add-seccomp-fd <fd>`, Flatpak's first, because
bwrap refuses `--seccomp` together with `--add-seccomp-fd`. The stacked
filter returns `ENOSYS` for `io_uring_setup`, `io_uring_enter` and
`io_uring_register` and allows everything else; the kernel applies the
strictest result of all loaded filters, so Flatpak's filter acts as
before. Spawn sub-sandboxes stack it too when their caller's profile
says `deny` (security-tradeoffs.md 1.5, seccomp/README.md).

### 6.6 Environment (allowlist, deliberately stricter than Flatpak)

Flatpak 1.18.6 passes the whole host environment to the app, except the
variables on its unset list. flatnix builds the environment from scratch,
in Flatpak's precedence order:

1. **Host allowlist** (copied if set): `HOME USER LOGNAME USERNAME REAL_NAME
   HOSTNAME EMAIL_ADDRESS TERM COLORTERM LANG LANGUAGE LC_*`
   `GDMSESSION XDG_CURRENT_DESKTOP XDG_SESSION_DESKTOP XDG_SESSION_TYPE
   XDG_SESSION_CLASS DESKTOP_SESSION XDG_SEAT XDG_VTNR TZ`
   `DISPLAY WAYLAND_DISPLAY` (subject to the socket logic),
   toolkit and display hints `GTK_THEME GTK_IM_MODULE QT_IM_MODULE
   QT_IM_MODULES XMODIFIERS SDL_IM_MODULE GDK_SCALE GDK_DPI_SCALE
   QT_SCALE_FACTOR QT_SCREEN_SCALE_FACTORS QT_AUTO_SCREEN_SCALE_FACTOR
   QT_ENABLE_HIGHDPI_SCALING QT_QPA_PLATFORM QT_QPA_PLATFORMTHEME
   QT_WAYLAND_DISABLE_WINDOWDECORATION QT_STYLE_OVERRIDE XCURSOR_THEME
   XCURSOR_SIZE MOZ_ENABLE_WAYLAND NIXOS_OZONE_WL
   ELECTRON_OZONE_PLATFORM_HINT SDL_VIDEODRIVER _JAVA_AWT_WM_NONREPARENTING
   GTK_USE_PORTAL`. `GDK_BACKEND` is not passed: Flatpak unsets it.
   Accessibility: `NO_AT_BRIDGE ACCESSIBILITY_ENABLED
   QT_LINUX_ACCESSIBILITY_ALWAYS_ON`.
   GPU selection: `DRI_PRIME __NV_PRIME_RENDER_OFFLOAD
   __NV_PRIME_RENDER_OFFLOAD_PROVIDER __GLX_VENDOR_LIBRARY_NAME
   __VK_LAYER_NV_optimus LIBVA_DRIVER_NAME VDPAU_DRIVER MESA_LOADER_DRIVER_OVERRIDE`.
   Startup notification and launch bookkeeping: `XDG_ACTIVATION_TOKEN
   DESKTOP_STARTUP_ID GIO_LAUNCHED_DESKTOP_FILE GIO_LAUNCHED_DESKTOP_FILE_PID`.
   Proxies: `http_proxy https_proxy ftp_proxy no_proxy all_proxy` and their
   upper-case forms (usable only with `shared=network`).
   Nix: `LOCALE_ARCHIVE`, rewritten to its realpath (§6.4).
   Probe hook: `PROBE_*` (only in probe builds).
   Per-profile additions: `options.extraEnvPassthrough` (exact names; module
   option `security.flatnix.apps.<name>.envPassthrough`). The list is
   compiled into the launcher as `const HOST_ENV_ALLOWLIST`. Patterns are
   limited to the literal forms `LC_*` and `PROBE_*`.
2. **Flatpak defaults**: `PATH=<profile.command.path joined>` (instead of
   `/app/bin:/usr/bin`); `XDG_CONFIG_DIRS=<each group output>/etc/xdg:/etc/xdg`;
   `XDG_DATA_DIRS=<each group output>/share:/run/host/user-share:/run/host/profile-share/<n>…:/run/host/share`;
   `SHELL=/bin/sh`. Everything in Flatpak's unset list stays absent.
   With `options.hostTheming` (§6.13): `/run/host/user-home-share` after
   `/run/host/user-share` in `XDG_DATA_DIRS` (when `~/.themes` or `~/.icons`
   has entries), `/run/host/user-config` first in `XDG_CONFIG_DIRS` (when
   `kdeglobals` is mounted), and `XCURSOR_PATH=<each XDG_DATA_DIRS entry>/icons`;
   when Qt plugins are exposed, `/run/host/qt-plugins/<major>` is appended to
   `QT_PLUGIN_PATH` (after step 3, so after a value the context sets).
3. Context `[Environment]` (set or unset).
4. `FLATPAK_ID=<appId>`, `PS1` (Flatpak's value), `FLATPAK_SANDBOX_DIR`,
   `XDG_{DATA,CONFIG,CACHE,STATE}_HOME=~/.var/app/<id>/…`,
   `HOST_XDG_*_HOME` (from host values), `container=flatpak`.
5. Socket- and bus-specific values: `DISPLAY`, `WAYLAND_DISPLAY`,
   `XAUTHORITY`, `PULSE_SERVER`, `PULSE_CLIENTCONFIG`, `SSH_AUTH_SOCK`,
   `PCSCLITE_CSOCK_NAME`, `DBUS_SESSION_BUS_ADDRESS`,
   `DBUS_SYSTEM_BUS_ADDRESS`, `AT_SPI_BUS_ADDRESS`,
   `FONTCONFIG_FILE=/run/flatnix/fonts.conf`.
6. [+] **`XDG_SESSION_TYPE` names the display the sandbox has**
   (`env::match_session_type`, after step 5, also in Spawn sub-sandboxes
   and relaunches). When exactly one display is reachable inside, the
   variable is `x11` or `wayland`. X11 is reachable when `DISPLAY` is set.
   Wayland is reachable when the launch bound a Wayland socket (the
   session's or a relaunch caller's) and `WAYLAND_DISPLAY` is not empty,
   or when `WAYLAND_SOCKET` is inherited.
   * A bound socket counts also when `WAYLAND_DISPLAY` is unset: the
     launcher's own environment had none, so it bound the default
     `wayland-0` and, as Flatpak does, leaves the variable unset.
     libwayland falls back to that name.
   * A `WAYLAND_DISPLAY` that names no socket does not count. With a
     Wayland grant on a session without a compositor socket, the host's
     value stays set, as in Flatpak (`flatpak_run_add_wayland_args` unsets
     it only without the grant).
   * With both displays or neither, the variable keeps the host's value (or
     stays unset).
   * A value that the context `[Environment]` sets or unsets (Flathub's
     `--env=`, `apps.<name>.environment`, an override file) wins and is
     never changed. So does one that a relaunch or Spawn caller passes
     explicitly (`--env-fd` or `--unset-env`, docs/spawn.md §5.6).
     flatpak-portal puts only the caller's explicit variables there, and
     zypak does not pass this one.
   * A sandbox-mode sub-sandbox gets no context `[Environment]`
     (docs/spawn.md §5.6), so `apps.<name>.environment.XDG_SESSION_TYPE`
     does not reach it. There the variable follows the sub-sandbox's own
     sockets unless the caller passes it.

   `FLATNIX_DEBUG=1` logs `session type: XDG_SESSION_TYPE=<old> -> "<new>"`
   when it changes (`<old>` quoted as a Rust string, or `unset`; on a
   relaunch it can come from the caller).

   *Why.* Flatpak passes the host's value, also to an app that has only
   one of the two displays (`flatpak-run-wayland.c` unsets only
   `WAYLAND_DISPLAY` and `WAYLAND_SOCKET`, `flatpak-run-x11.c` only
   `DISPLAY`). Chromium picks its Ozone platform from this variable alone
   (`ui/linux/display_server_utils.cc`, `SetOzonePlatformForLinuxIfNeeded`:
   `wayland` if it is `wayland`, else `x11`). This applies to Chromium 140
   to 156 (Electron 38 to 45), where `--ozone-platform=auto` is the
   default, and to older builds started with `--ozone-platform-hint=auto`,
   which Electron's `ELECTRON_OZONE_PLATFORM_HINT=auto` set until Electron
   38 removed the variable. Two failures follow:

   * An app with only X11 on a Wayland session picks Wayland and exits with
     "Failed to connect to Wayland display … The platform failed to
     initialize". These are Flathub's `--socket=x11` apps without Wayland:
     907 apps in the database, 110 of them on an Electron or Chromium base
     (docs/wayland-only.md §1); the X11 policy keeps their X11. Only builds
     on Chromium 140 to 156, or older ones with the `auto` hint, fail, and
     only when nothing passes `--ozone-platform` itself, as many Flathub
     start scripts do.
   * An app with only Wayland (the X11 policy rewrote its `x11` to
     `fallback-x11`, docs/wayland-only.md §2), on a session whose type is
     `tty` (a compositor started from a console login) or unset (no
     logind), picks X11 and exits with "Missing X server or $DISPLAY".

   Flathub apps avoid the first failure with their own start script
   (Flathub's `dev.ftb.ftb-app` passes `--ozone-platform=x11`). flatnix
   runs the nixpkgs package, which has no such script. Chromium 157
   changed the rule upstream to the same idea (commit `114ae267e6d7`, "Pick
   the Ozone platform whose display server can be reached": the display
   that can be reached wins, and the session type only breaks ties). Step 6
   applies it for every program in the sandbox, whatever its Chromium
   version. Step 6 is stricter about a dangling `WAYLAND_DISPLAY`:
   Chromium 157 counts any non-empty value, step 6 only a socket the launch
   bound. It needs no knowledge of the app or its toolkit. Other toolkits
   are not affected either way. GTK 3 and 4 and SDL try their backends by
   connecting (`GDK_BACKEND` is never passed), and Firefox looks at
   `WAYLAND_DISPLAY`. Qt 5.15 and 6 order their platform plugins by the
   session type but keep `xcb` or `wayland` as a fallback
   (`qguiapplication.cpp`, `createPlatformIntegration`), so step 6 only
   saves them a failed attempt.

   *Trade-off.* What: a sandbox with one display sees a session type that
   differs from the host's. Risk: an app that reads `XDG_SESSION_TYPE` for
   something other than choosing its display backend acts as on that
   session type. For example, a screen recorder that uses the ScreenCast
   portal only on `wayland` would grab the X server instead, which on a
   Wayland session shows only Xwayland windows. Such an app has only X11
   in its sandbox, so X11 capture is what it can do. The risk is a feature
   that does less, not wider access: the variable grants nothing, and the
   sandbox's sockets are unchanged. Default: on, for every app, with no
   switch. Affected: apps with exactly one display in their sandbox, that
   is, x11-only apps on a Wayland session, and apps whose X11 the policy
   withheld when the host's session type is not `wayland`. Choosing:
   `apps.<name>.environment.XDG_SESSION_TYPE = "<value>"` sets the value
   for one app (and `null` keeps it unset); flatnix then leaves it alone.
   Recommended: keep the default. To run an x11-only app natively on
   Wayland, grant Wayland (`apps.<name>.permissions = [ "--socket=wayland" ]`,
   which the X11 policy then handles as for any app) instead of setting
   the variable. A program that needs a fixed value in a Spawn sub-sandbox
   passes it in its Spawn request. Evidence: `launcher/src/run/env.rs`
   (`session_type_names_the_only_display`); `vm-x11-policy` (the session
   type for x11-only, Wayland-only, both and no display, under host types
   `wayland`, `x11` and `tty`); `vm-electron` (an x11-only Electron 45 app
   maps an Xwayland window with `--ozone-platform=x11`; the same app with
   `XDG_SESSION_TYPE=wayland` in its own environment, which is the sandbox
   environment before this step, exits with "Failed to connect to Wayland
   display").

### 6.7 D-Bus proxy

An exact port of `flatpak-run-dbus.c`: one xdg-dbus-proxy process for all
buses, started inside `bwrap` with a mirror of every top-level directory of
the host root (ro, except `tmp`, `var` and `run` rw; symlinks recreated;
`.flatpak-info` skipped). It also gets
`--bind $XDG_RUNTIME_DIR/.dbus-proxy`, `--perms 0600 --file <fd> /.flatpak-info`,
no unshare and no seccomp. Its environment is the launcher's own environment,
as in Flatpak. The sockets are `mkstemp` in
`$XDG_RUNTIME_DIR/.dbus-proxy/{session,system,a11y}-bus-proxy-XXXXXX`. The
rules are Flatpak's (`common/flatpak-run-dbus.c`), including the implicit `--own=<appId>.*`,
`--own=org.mpris.MediaPlayer2.<appId>.*`, the portal `--call`/`--broadcast`
pair (the call rule narrowed by default, below) and the fixed a11y list. Sync uses one `pipe2(O_CLOEXEC)`: the read end
goes to the app `bwrap`'s `--sync-fd`, and the write end goes to the proxy as
`--fd=<w>` (and the same write end to the Wayland security context). The
launcher blocks until the proxy writes `x` (it is listening), then continues.
Proxy failure means abort (I1). [+] The proxy (with its `bwrap`) ignores
SIGHUP, SIGINT and SIGTERM, so it lives exactly as long as the sandbox
that holds the sync fd: stopping the app's systemd service or scope (also
at logout) sends SIGTERM to every process in it at once, and a proxy that
died first closed the buses (and the Wayland security context) under an
app that was still shutting down; Chromium-based apps abort on a lost
D-Bus connection (SIGTRAP, a core dump; seen with Electron 33 in
`vm-zypak`). SIGKILL, such as systemd's stop timeout, still ends it. `FLATNIX_LOG_DBUS=session,system,a11y` adds
`--log` to the matching buses.

[+] **When the proxy dies while the app runs.** The proxy can still die
under a running app: a crash, the out-of-memory killer, or a SIGKILL.
The app keeps running without bus access, as under Flatpak. Its bus
sockets (`/run/flatpak/bus`, `$XDG_RUNTIME_DIR/bus`, the system and a11y
bus sockets) are binds of the proxy's sockets, so after the proxy is gone
an open connection reads end-of-file and a new connection is refused.
Nothing in the sandbox leads to the host's buses, so the app can never
reconnect around the proxy. Apps react in their own way: most GLib apps
exit when their bus connection closes, and others carry on without D-Bus
features. Flatpak says nothing in this case. flatnix-run watches the
proxy (§6.12, item 8) and reports it once, on stderr and in the journal,
and removes the stale sockets that a killed proxy leaves in
`$XDG_RUNTIME_DIR/.dbus-proxy`. The proxy is not restarted: a new proxy
would need the sandbox's binds changed, and a restart loop would hide a
proxy that keeps crashing. Restart the app to get its buses back.

The flake check `proxy-parity` (`tests/proxy_parity.py`) holds the rules to
Flatpak's. For every app and architecture of the Flathub database it
computes Flatpak's proxy argv from Flatpak's source and compares it with
the argv the launcher prints for the app's Flathub base layer. The only
differences it accepts are the escape grants and sockets that flatnix does
not take from Flathub ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub))
the DynamicLauncher rules below ([3.1](security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in))
and the narrowed grants of names on a desktop shell's connection
([4.9](security-tradeoffs/04-identity-permissions-and-data.md#49-grants-of-names-that-share-a-desktop-shells-connection-are-narrowed)).
The check keeps its own copy of the host-escape services listed in
[5.3](#53-permission-merge-mkprofile): a grant that mkprofile drops as an
escape but that reaches none of them fails, so an escape filter that grows
beyond the documented list shows up as a difference from Flatpak.
It then runs the real proxy with both argvs for a sample of apps, and
every probe name must get the same reply to `RequestName`, `NameHasOwner`
and a method call. Like Flatpak, the launcher grants no bus name beyond
these rules: an app that asks for a name outside them gets the error it
gets under Flatpak ([troubleshooting.md](troubleshooting.md#an-app-fails-when-it-asks-for-a-bus-name)).

[+] **DynamicLauncher is opt-in per app.** flatnix blocks it by default as
defence in depth: with it, an app can add menu entries that run
`flatpak run` of itself. An app opts in with `options.dynamicLauncher`
(module option `apps.<name>.dynamicLauncher`, default `false`).
xdg-dbus-proxy has no deny rule, so the launcher replaces Flatpak's
`--call=org.freedesktop.portal.*=*` (`launcher/src/run/proxy.rs`
`portal_call_rules`) with an allowlist:

* `--call=org.freedesktop.portal.*=<interface>.*` for every interface of
  the portal API (xdg-desktop-portal 1.22's `org.freedesktop.portal.*`
  interfaces, which include the document portal's, and the Flatpak
  portal's `Flatpak.UpdateMonitor`) except
  `org.freedesktop.portal.DynamicLauncher`, and for
  `org.freedesktop.DBus.Properties`, `.Introspectable` and `.Peer`, on any
  object path. Version discovery (`Properties.Get`/`GetAll`, also of
  `DynamicLauncher`'s `version`), introspection, `Request` and `Session`
  objects keep working;
* the same rule for every portal interface the host's xdg-desktop-portal
  installs that the fixed list does not have
  (`host_portal_interfaces`: `org.freedesktop.portal.<X>.xml` in
  `$XDG_DATA_DIRS/dbus-1/interfaces` and
  `/run/current-system/sw/share/dbus-1/interfaces`, valid interface names
  only, never `DynamicLauncher` and never `org.freedesktop.portal.Flatpak`,
  whose file flatpak installs next to the portal's and whose `Spawn` has
  its own rule, below). The portal runs on the host, so its
  version comes from the user's system, not from flatnix's nixpkgs. Without
  this, an interface of a newer portal (upstream's next release adds
  `org.freedesktop.portal.experimental.Credential`) would get
  `AccessDenied` while its `version` property says it exists. A file
  planted in one of those directories only allows calls on an interface
  name, which reach nothing the portal does not implement; the flake check
  `portal-interfaces` fails when nixpkgs' portal has an interface the fixed
  list misses;
* `--call=<name>=*` for the other services of the namespace, which
  xdg-desktop-portal does not own and which export interfaces outside the
  portal API: `org.freedesktop.portal.Documents`, `.IBus`, `.Fcitx` and
  `.Tracker`;
* for the Flatpak portal, `--call=org.freedesktop.portal.Flatpak=*` if the
  app's Spawn access (`options.spawn`) is `sandbox` or `all`, else only
  `--call=org.freedesktop.portal.Flatpak=org.freedesktop.portal.Flatpak.CreateUpdateMonitor`
  (below).

A call to `org.freedesktop.portal.Desktop` on the `DynamicLauncher`
interface (or without an interface) matches no rule: the proxy answers
`org.freedesktop.DBus.Error.AccessDenied`. Another service that appears
under `org.freedesktop.portal.*` later gets the portal interfaces only.
The broadcast rule is Flatpak's. With `options.dynamicLauncher` the rules
are Flatpak's (`org.freedesktop.portal.*=*`). The report marks every app
that opts in with a `CHECK`.

xdg-dbus-proxy lets every call through to a name the app may `talk` to
(or `own`), and checks a call to a unique name against the rules of every
name that connection owns. So without the option, the launcher also
(`proxy.rs` `portal_grant_policy`, `PORTAL_SERVICE_NAMES`):

* lowers a session-bus `talk` or `own` grant whose name covers a name of
  xdg-desktop-portal's connection (`org.freedesktop.portal.Desktop`,
  `org.freedesktop.background.Monitor`; exactly or as `NAME.*`, such as
  `org.freedesktop.portal.*` or `org.freedesktop.*`) to `see`, with a
  warning on stderr at every launch. Whoever wrote the grant (Flathub
  metadata, `apps.<name>.permissions`, an override file): the portal
  rules above still allow every other portal interface on those names, so
  the app loses only `DynamicLauncher`, `talk` to the background monitor
  and, for a wildcard, `talk` to the other names it covers (which then
  need their own grant). No app in the Flathub database snapshot in `db/`
  has such a grant. To keep the grant as written, opt in with
  `apps.<name>.dynamicLauncher = true`;
* refuses to start an app whose ID covers one of those names through its
  implicit `--own=<appId>.*` (an app ID such as
  `org.freedesktop.portal.Desktop`), with exit status 126 and a message
  naming the option.

[+] **No app owns a portal's or the accessibility bus's name, and the
launcher checks their answers.** The launcher asks
`org.freedesktop.portal.Documents` for the mount point it binds at
`/run/flatpak/doc`, and `org.a11y.Bus` for the bus address its
accessibility proxy connects to; xdg-desktop-portal calls the backends
under `org.freedesktop.impl.portal.*`. Whoever owns those names answers.
So, whatever layer wrote it, a session-bus `own` grant of a name in
`org.freedesktop.portal.*`, `org.freedesktop.impl.portal.*` or
`org.a11y.Bus`, or of a wildcard over one, is refused, and so is an app ID
whose implicit `--own=<appId>.*` covers one (`profile::REFUSED_OWN_NAMES`,
lib/mkprofile `REFUSED_OWN_NAMES`; Flatpak allows both). An app with the
whole session bus can still take a name that is free, so the answers are
checked too (`portal.rs`): the mount point must be `$XDG_RUNTIME_DIR/doc`,
a FUSE mount whose root belongs to the user (otherwise the app gets no
document portal, with a warning), and the address must be a single
`unix:path=` address of a socket directly in `$XDG_RUNTIME_DIR/at-spi`,
where at-spi-bus-launcher puts it (otherwise no accessibility bus).
`AT_SPI_BUS_ADDRESS` from the caller's environment is used as given.

[+] **Grants of names that share a desktop shell's connection are
narrowed.** Some desktop shells serve several well-known names on one
session-bus connection: their own names (§5.3) and ordinary services.
xdg-dbus-proxy applies talk rights per connection, so flatnix narrows
grants of such services to the named service's object paths and
interfaces. The launcher (`launcher/src/run/proxy.rs`
`SHARED_CONNECTIONS`, `shared_connection_policy`,
`shared_connection_rules`) lowers a session-bus `talk` or `own` grant
whose name covers one of these services (exactly or as `NAME.*`) to
`see`, and adds, once per service, `--call=<service>=*@<path>` and
`--broadcast=<service>=*@<path>` for each of the service's own object
paths (`/x/*`: `/x` and below). Every interface on those objects stays
reachable (introspection and properties included) and their signals
still arrive; the rest of the connection answers `AccessDenied`. The
table, from the processes' sources:

| process (version read) | shell names (left as written) | narrowed services: object paths |
|---|---|---|
| gnome-shell 51.1, mutter 51.1 in-process | `org.gnome.Shell`, `org.gnome.Mutter.RemoteDesktop` | `org.gnome.Mutter.IdleMonitor`: `/org/gnome/Mutter/IdleMonitor/*`; `org.gnome.Mutter.DisplayConfig`: `/org/gnome/Mutter/DisplayConfig`; `org.gnome.Mutter.ScreenCast`: `/org/gnome/Mutter/ScreenCast/*`; `org.gtk.Notifications`: `/org/gtk/Notifications`; `org.gnome.keyring.SystemPrompter`: `/org/gnome/keyring/Prompter/*`; `org.gtk.MountOperationHandler`: `/org/gtk/MountOperationHandler`; no paths (`see` only): `org.gnome.Mutter.InputCapture`, `.InputMapping`, `.ServiceChannel`, `.DebugControl`, `.Devkit`, `.X11`, `org.freedesktop.a11y.Manager` |
| kwin_wayland 6.8.4, KScreenLocker and kglobalacceld 6.8.4 in-process | `org.kde.KWin`, `org.kde.kwin` | `org.freedesktop.ScreenSaver`: `/ScreenSaver`, `/org/freedesktop/ScreenSaver`; `org.kde.screensaver`: `/ScreenSaver`; `org.kde.kglobalaccel`: `/kglobalaccel`, `/component/*`; `org.kde.keyboard`: `/Layouts`; no paths: `org.kde.kappmenuview`, `org.kde.touchpad`, `org.freedesktop.a11y.Manager` |
| plasmashell 6.8.4 | `org.kde.plasmashell` | `org.freedesktop.Notifications`: `/org/freedesktop/Notifications`; `org.kde.JobViewServer`, `org.kde.kuiserver`: `/JobViewServer`, `/org/kde/notificationmanager/jobs/*`; `org.kde.klipper`: `/klipper`; `com.canonical.Unity` (the task manager applet of plasma-desktop 6.8.4, on the default panel): `/Unity`; no paths: `org.kde.kappmenuview`, `org.freedesktop.impl.portal.desktop.plasmanotify` |
| cinnamon 6.8.4, muffin 6.8.6 in-process (internal screensaver and notification daemon on by default) | `org.Cinnamon`, `org.cinnamon.Muffin.RemoteDesktop` | `org.cinnamon.ScreenSaver`: `/org/cinnamon/ScreenSaver`; `org.cinnamon.Screenshot`: `/org/cinnamon/Screenshot`; `org.cinnamon.Muffin.IdleMonitor`: `/org/cinnamon/Muffin/IdleMonitor/*`; `org.cinnamon.Muffin.DisplayConfig`: `/org/cinnamon/Muffin/DisplayConfig`; `org.cinnamon.Muffin.ScreenCast`: `/org/cinnamon/Muffin/ScreenCast/*`; `org.freedesktop.Notifications`, `org.gtk.MountOperationHandler`, `org.gnome.keyring.SystemPrompter`: as above; `org.gnome.Magnifier`: `/org/gnome/Magnifier/*`; no paths: `org.cinnamon.Muffin.Debug`, `org.gnome.Caribou.Keyboard`, `org.gnome.Panel` |
| nautilus, nemo and thunar (main branches, December 2026; `g_bus_own_name` on the application's session connection) | none here: their own names (`org.gnome.Nautilus`, `org.Nemo`, `org.xfce.Thunar`, `org.xfce.FileManager`) are host-escape names (§5.3), and a file manager sandboxed under its own ID owns them as under Flatpak | `org.freedesktop.FileManager1`: `/org/freedesktop/FileManager1` (their file operations, `Execute` and `Launch` are on other paths: `/org/gnome/Nautilus/FileOperations2`, `/org/Nemo`, `/org/xfce/FileManager`) |
| dolphin (main branch, December 2026; `KDBusService::Multiple`, `registerService` in `src/dbusinterface.cpp`) | none here: its own name (`org.kde.dolphin`, `-<pid>`) is a host-escape name (§5.3), and Dolphin sandboxed under its own ID owns it as under Flatpak | `org.freedesktop.FileManager1`: `/org/freedesktop/FileManager1` (its terminal panel's Konsole sessions, `runCommand`, are on `/Sessions/<n>`) |

* Whoever wrote the grant (Flathub metadata, `apps.<name>.permissions`, an
  override file), and on every desktop: the launcher does not ask which
  process owns a name (the owner can change while the app runs). On a
  desktop where a standalone daemon owns the name (e.g. a notification
  daemon), the app still reaches that daemon's own objects, which is
  what clients of the service use.
* A grant of a shell name, of a name below one or of a wildcard over
  one (`org.gnome.Shell`, `org.kde.KWin.NightLight`, `org.kde.*`) is left
  as written: it is a grant of the whole connection, which §5.3 never
  takes from the Flathub database. That is also how to keep the whole
  connection for one app: `apps.<name>.permissions = [
  "--talk-name=org.kde.plasmashell" ]` (the proxy merges the rules of
  every name of a connection).
* A wildcard above a service (`org.freedesktop.*`, `org.gtk.*`) is
  lowered as a whole, with a warning on stderr at every launch: it loses
  `talk` to every other name it covers, which then needs its own grant.
  Narrowing a grant of the service itself, or of `<service>.*`, is
  logged with `FLATNIX_DEBUG=1` only.
* `own` of one of these names becomes `see` as well: the app cannot own
  it (only its objects on the current owner are reachable).
* The implicit `--own=<appId>.*` is not narrowed, so an app ID whose
  `<appId>.*` covers one of these services or shell names, or that lies
  below a shell name (`org.gnome.Mutter.IdleMonitor`,
  `org.kde.klipper`, `org.gnome.Shell.Screenshot`,
  `org.cinnamon.Muffin`), is refused at launch with exit status 126,
  whoever chose it (no Flathub app ID is affected).
* The list is a denylist of known processes and cannot be complete: a
  process not in it (another shell, a plugin that registers a name in
  plasmashell or kwin) is not covered.

Who is affected, in the vendored database (after §5.3's filter): 494
apps have at least one such grant. Grants of
`org.freedesktop.Notifications`: 392, `org.freedesktop.ScreenSaver`:
115, `org.gnome.Mutter.IdleMonitor` (or `.IdleMonitor.*`): 30,
`com.canonical.Unity`: 17, `org.gnome.keyring.SystemPrompter`: 10,
`org.kde.kglobalaccel`: 9, `org.cinnamon.ScreenSaver`: 8,
`org.gtk.Notifications`: 5, `org.kde.JobViewServer`: 4,
`org.gnome.Mutter.DisplayConfig`, `org.gtk.MountOperationHandler`,
`org.kde.kuiserver`: 3 each, `org.kde.klipper`,
`org.gnome.Mutter.ScreenCast`: 2 each, `org.kde.keyboard`: 1; none is a
wildcard above a service. Clients of these services call the service's
own objects, so they keep working; what an app loses is the rest of the
desktop process's connection.
Tests: `proxy.rs` unit tests `shared_connection_grants_reach_only_their_service`
(every service, by the granted and by the unique name, against calls on
the connection's other objects),
`shared_connection_grants_keep_their_signals`,
`shared_connection_explicit_and_unrelated_grants_unchanged`,
`shared_connection_wildcards_lowered`, `shared_connection_table` and
`app_id_covering_a_shared_connection_is_refused`
(well-formed paths, none reaching those objects, shell names in
`lib/data/escape-bus-names.json`); `vm-sockets` ("session bus: names on
a desktop shell's connection reach only their objects") runs the
launcher's proxy against a host process that owns such names on one
connection.

[+] **Spawn is closed at the proxy for `spawn = none`.** The Flatpak
portal's `Spawn` and `SpawnSignal` run flatpak-portal's Spawn handler and
then `flatnix-spawn` on the host, and `flatnix-spawn` refuses every request
of an app with `options.spawn = "none"` (absent means `none`; spawn.md
§5.1). So the launcher keeps those calls from reaching the portal at all.
With `none`, the Flatpak interface is allowed only by the portal's own
name and only for `CreateUpdateMonitor`; the standard interfaces and
`Flatpak.UpdateMonitor` stay allowed through the interface rules. Reading
the `version` and `supports` properties, and the update monitor, keep
working. `Spawn` and `SpawnSignal` (with the interface, without it, or on
another object path) get `org.freedesktop.DBus.Error.AccessDenied` from
the proxy. With `options.dynamicLauncher` and `none`, the rules are the
list above plus `--call=org.freedesktop.portal.Desktop=*`, so the two
options compose. With `dynamicLauncher` and `sandbox` or `all` they are
Flatpak's `org.freedesktop.portal.*=*`. The value comes from
`PortalAccess::of_profile`, which reads `spawn::record::Access::of_profile`,
the function that also fills the instance record, so the proxy and
`flatnix-spawn` always agree. As for DynamicLauncher, a
session-bus `talk` or `own` grant that covers
`org.freedesktop.portal.Flatpak` is lowered to `see` with a warning, and an
app ID that covers it through its implicit `--own=<appId>.*` is refused
(exit 126, the message names `options.spawn`). The warning names
`apps.<name>.spawn = "sandbox" or "all"` as the way to keep the grant. A
grant or app ID that covers both portals (`org.freedesktop.portal.*`)
needs both options; the warning and the error name every option that is
off.

Apps with the whole session bus (`--socket=session-bus`) have no proxy and
reach every service on the bus, DynamicLauncher and Spawn included,
whatever the options say (for Spawn, `flatnix-spawn`'s own access check
still applies); that grant already reaches the host's session services, and
flatnix never takes it from the Flathub database (§5.3: only from
`apps.<name>.permissions`). The a11y bus and the system bus do not carry the portal, and
sub-sandboxes (Spawn with `SANDBOX`) have no bus; relaunches (Spawn
without `SANDBOX`) get the caller's profile, and so its rules. Tests:
`proxy.rs` unit tests model xdg-dbus-proxy 0.1.9's matching
(`flatpak_proxy_client_get_max_policy_and_matched`, `filter_matches`) for
these grants, by either name and by the unique name.

### 6.8 Wayland

If the `wayland` socket is allowed and the compositor advertises
`wp_security_context_manager_v1`, the launcher does what Flatpak does: it
creates the listening socket `$XDG_RUNTIME_DIR/.flatpak/wl/wayland-XXXXXX`,
then calls `create_listener(listen_fd, close_fd=<sync write end>)`,
`set_sandbox_engine("org.flatpak")`, `set_app_id(appId)`,
`set_instance_id(id)` and `commit`, binds the socket at
`/run/flatpak/<WAYLAND_DISPLAY name>`, and adds the runtime member. This is
done in-process (Rust `wayland-client`); there is no helper binary.
`profile.tools.waylandSecurityContext` is `"builtin"`. Fallback when the
global is missing: ro-bind the raw compositor socket (Flatpak's behaviour).
Unlike Flatpak, `auto` then warns once per launch when the compositor's
registry, already read for the bind attempt, offers privileged globals
(`PRIVILEGED_GLOBALS`, protocol names only), and names them
([security-tradeoffs.md 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
`options.waylandSecurityContext = "require"` turns the fallback into an
error. Verified with sway (offers the protocol and reports
`sandbox_engine`, `sandbox_app_id` and `sandbox_instance_id` for each window)
and with weston and cage (no protocol: the fallback; cage offers
privileged globals, so `auto` warns there, `vm-wayland`). The sandbox
engine name is `org.flatpak`, not `org.flatnix`, so that compositors apply
their Flatpak policy.

### 6.9 X11

An exact port: `--tmpfs /tmp/.X11-unix` always. A local display is bound
read-only. `$XAUTHORITY` (or `~/.Xauthority` when it is unset; when it is
set but empty, no file, as libXau's `XauFileName`) is filtered to entries with
family Local or Wild that match the hostname and display number. The result
is written to a memfd and bound with `--ro-bind-data` at
`/run/flatpak/Xauthority`, and `XAUTHORITY` is set to that path. TCP displays
need `shared=network` and are only warned about.

[+] Before that, the X11 policy (§5.3 item 5) is applied to the launch
context once more, after runtime and Flatpak overrides, so that no override
grants X11 against it. Under `wayland-preferred` an app with `wayland` (also
a conditional grant) only has `fallback-x11`, so it gets X11 exactly when `$WAYLAND_DISPLAY` names no
socket (Flatpak's `has-wayland`). `FLATNIX_DEBUG=1` logs
`x11: policy=<mode> has-wayland=<b> allowed=<b> live-wayland=<sockets>`.
When X11 came from `fallback-x11` but a `wayland-N` socket in
`$XDG_RUNTIME_DIR` accepts a connection, the launch environment did not
name the session's socket: the launcher keeps X11 and warns under
`wayland-preferred` (`run/fallback_x11.rs`, docs/security-tradeoffs.md
§2.1).

[+] **Landlock IPC scoping** (docs/wayland-only.md §3). The supervising
launcher creates a Landlock ruleset without filesystem or network access
rights and with the ABI 6 scopes `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` and
`LANDLOCK_SCOPE_SIGNAL`; its child sets `no_new_privs` and calls
`landlock_restrict_self` right before it execs `bwrap` (§6.12). `bwrap`'s mounts,
`pivot_root` and user namespaces are not affected by a ruleset that handles
no access rights. The domain holds `bwrap`, the app and its children; the
launcher and the D-Bus proxy are outside. Inside, `connect` (and unconnected
`sendto`) to an abstract unix socket that was not created in the same
domain, and any signal to a process outside it, fail with `EPERM`; the host
can still connect in and signal in. An app with `shared=network` therefore
loses the host's abstract sockets, including the X server's
`@/tmp/.X11-unix/X<n>`. Exception: when X11 is allowed at launch, `DISPLAY`
is a local display and the network is shared, only the signal scope is
used, because libxcb falls back from the abstract to the path socket only on
`ENOENT`/`ECONNREFUSED`. `options.landlock`: `auto` (ABI < 6, Landlock not
enabled or a setuid `bwrap`: without it; on Linux 6.12 or later, where
upstream Landlock has ABI 6, the reason is a warning that names the cause from the
probe's errno, on older kernels a debug log line; a setuid `bwrap` always
warns), `require` (exit 126 instead, and the error names the same cause),
`off`. Under
`options.x11 = "deny"` with `shared=network`, `auto` acts as `require`: the
abstract-socket scope is all that keeps such an app off the X server. When
an X11 policy other than `flatpak` withholds X11 from an app with
`shared=network`, `DISPLAY` is a local display and no abstract-socket scope
applies (Landlock off or unavailable), the launcher warns on stderr that the
X server's abstract socket stays reachable. Dry runs print the decision as
`"landlock": {"abi", "scoped"}`.

### 6.10 Document portal, a11y, session helper, systemd scope

* Documents: `org.freedesktop.portal.Documents.GetMountPoint`. On success,
  `--bind <mp>/by-app/<appId> /run/flatpak/doc` plus the `doc` member. On
  ServiceUnknown, skip with a warning (Flatpak: debug message): without
  xdg-desktop-portal the app can neither open nor receive host files, and
  this is the only portal check standalone Home Manager users get.
  The document portal's own permission check for `AS_NEEDED_BY_APP` exports
  (FileChooser) asks the *installed Flatpak* of that app ID
  (`flatpak info --file-access`, metadata fallback), not the flatnix profile.
  Without such a Flatpak, the `flatpak` shim answers from the profile.
  If a Flathub copy with broader filesystem access is installed, the portal
  may return a raw host path that the flatnix sandbox cannot open; it can
  never grant more than the flatnix profile mounts. A file `--file-forwarding` argument between `@@`
  markers is exported through `Documents.Add` (a port of `forward_file`)
  unless it is already visible in the sandbox.
* a11y: the address comes from `AT_SPI_BUS_ADDRESS`, else
  `org.a11y.Bus.GetAddress`. It is proxied as in Flatpak, with the same
  fixed rules. One difference: Flatpak skips the a11y proxy entirely when
  it cannot connect to a session bus, even if `AT_SPI_BUS_ADDRESS` is set.
  flatnix still proxies that address, with the same filter.
* systemd: `StartTransientUnit("app-flatnix-<appId>-<id>.scope", PIDs=[self])`
  is called before the proxy starts, so the proxy lands in the same cgroup.
  Failure is not fatal. Two differences from Flatpak: the scope name uses
  the launcher name `flatnix` (systemd's XDG naming convention), and the
  step is skipped when `/proc/self/cgroup` already ends in `.service`,
  because moving a service's main pid would break systemd user units and
  `SystemdService=` D-Bus activation.

### 6.11 Hardening beyond Flatpak (all [+])

* **Flatpak override files** (`flatpak override`, Flatseal). The launcher
  reads `overrides/global` and `overrides/<appId>` of the system
  (`$FLATPAK_SYSTEM_DIR`, /var/lib/flatpak) and user (`$FLATPAK_USER_DIR`,
  `$XDG_DATA_HOME/flatpak`) installation and merges them in Flatpak's order
  over the profile. It keeps only what the result narrows: removed
  shares, sockets, devices and features, lowered or hidden filesystems,
  lowered bus policies, hidden USB devices. A grant in an override file
  never widens a flatnix sandbox, because an app with home access could
  write the file. Conditional permissions are compared by what they can
  evaluate to, not by their spelling: the result keeps only conditions
  that both the profile and the override have, and an unconditional grant
  can become conditional. So `devices=!all;if:all:true;` over
  `if:all:!has-input-device` leaves `all` off, where Flatpak, which
  applies grants, would turn it on. The `x11` that `fallback-x11` allows is
  narrowed as well, so removing `fallback-x11` from `x11;fallback-x11;`
  does not leave `x11` on under Wayland. The X11 policy is applied before
  the override files as well as after them, so the files narrow the
  context a launch would get without them: `!wayland` does not undo the
  `fallback-x11` the policy made of a runtime override's `x11`. Each
  applied restriction is reported on stderr. The grants are named too,
  and not applied: `Context::ignored_grants`, the inverse of
  `restrict_to`, lists what the merged files add over the context before
  the restrictions (permissions where Flatpak's `adds_permissions` says
  so, with the conditions they add; filesystems with a higher mode than
  the launch keeps for them, counting `host` for `home` and `~/` paths
  and `home` for `~/` paths; persistent directories; bus names with a
  higher policy; USB queries; generic policy values; `[X-DConf]` keys;
  environment variables set or unset). A launch prints them in one
  warning (at most ten, then a count) that says flatnix applies only the
  restrictions and points to `apps.<name>.permissions`, without telling
  the user to copy them: an app may have written them. Names from the
  files are escaped for the terminal (every character but a space for
  which `g_unichar_isgraph` is false) and cut at 100 characters, and
  environment and `[X-DConf]` values are left out
  (security-tradeoffs.md 4.6).

  **A broken override file aborts the launch** (exit 125, naming the file
  and the line), so that a restriction in it (`shared=!network;`) is never
  silently lost. A file is broken when:
  - GLib's keyfile parser would reject it: a line that is not a comment,
    group header or `key=value`; a key before the first group; an invalid
    group or key name; an `Encoding` other than UTF-8 in the first group;
  - it holds a value that `flatpak_context_load_metadata` rejects: an
    invalid D-Bus name, permission syntax, filesystem characters or USB
    query, or a list GLib cannot interpret, such as one with an unknown
    `\x` escape;
  - it is not UTF-8;
  - it exists but cannot be read (a directory, no read permission).

  Flatpak also aborts `flatpak run` on the first two. It treats a file it
  cannot read as absent; flatnix does not (see the trade-off below).
  Filesystem entries of an unknown kind are skipped with a warning, as
  Flatpak skips them. The runtime override files of
  `options.runtimeOverrides` are parsed the same way, and a broken one
  aborts the launch too. Unlike Flatpak's override files, they can grant
  (docs/roadmap-v2.md §5).

  *Trade-off: fail closed on unreadable override files.* Why: an
  unreadable file may hold the only restriction the user made
  (`!network`), and starting without it would widen the sandbox without
  notice. Risk: a launch is refused because of a file the user cannot fix
  without `flatpak override --reset` or root (a system override under
  `/var/lib/flatpak/overrides` made unreadable). Default: refuse.
  Affected: users who have Flatpak override files (Flatseal,
  `flatpak override`) for the app ID or globally; nobody else. A missing
  file or directory is fine. An `overrides` directory that exists but
  cannot be searched counts as unreadable, since flatnix cannot tell
  whether a file is in it. Choosing: there is no switch. Fix the file
  (Flatpak reports the same parse errors) or remove it
  (`flatpak override [--user] --reset <appId>`). Recommended: keep
  override files readable by the users who run the app (`flatpak
  override` creates them world-readable under the usual umask 022), and
  check a new restriction with `flatnix-run --show-permissions <appId>`
  (§6.16). Evidence: `launcher/tests/run_info_cli.rs`
  (`malformed_flatpak_override_fails_closed`),
  `launcher/src/overrides.rs` (`keyfile_syntax_like_glib`).
* `--remount-ro /` as the last mount operation (`options.readOnlyRoot`,
  default true). Flatpak leaves the root tmpfs writable.
  `$HOME` becomes `--tmpfs`, see §6.3.
* An environment allowlist instead of a denylist (§6.6).
* Closure-only `/nix/store`.
* `command` must resolve into `storeClosure`. Otherwise the launcher refuses,
  except in probe builds when `FLATNIX_PROBE` is used.
* `extraBinds` validation: no destination at or under `/`, `/.flatpak-info`,
  `/proc`, `/run/flatpak`, `/run/host`, `/run/user/<uid>/.flatpak` or
  `/nix/store` (except ro store paths). No source or destination under
  `.flatpak`, `.flatpak-helper`, `.dbus-proxy` or `.flatnix`. `dev` mode
  only for `/dev/*`. Paths are canonicalised first (`//`, `/./`; `/var/run`
  becomes `/run`, `/run/user/<n>` becomes `$XDG_RUNTIME_DIR`). The modules
  and the Nix library (`wrapPackage`, `mkWrapFn` overrides) refuse more
  at evaluation time: under `$XDG_RUNTIME_DIR` also `at-spi`, `doc`, `app`
  and `wayland-*`; `/run/systemd`, `/nix/var` (the daemon socket),
  `/tmp/.X11-unix`, `/run/dbus`, `/run/flatpak` and `/proc`, each with
  every directory above it (a source `/tmp` or `/nix` is refused, whatever
  the destination); and `~/.var`. That check is lexical, so the launcher
  repeats it at launch on the source's realpath (through the links of its
  existing ancestors when it does not exist yet), where a symbolic link or
  an absolute spelling of `$HOME` cannot hide it. At launch it refuses
  sources at or under `.flatpak`, `.flatpak-helper`, `.dbus-proxy`,
  `.flatnix`, `bus`, `systemd`, `at-spi`, `doc`, `app` and `wayland-*` of
  `$XDG_RUNTIME_DIR` (or the runtime directory itself or above it); at,
  under or above `/run/dbus`, `/run/systemd`, `/run/flatpak`, `/proc`,
  `/nix/var` and `/tmp/.X11-unix`; and `~/.var/app`, `~/.var` and above. If
  `$HOME` is not your home directory in the user database, it refuses the
  same paths below that one too (`launcher/src/run/mod.rs`,
  `secret_bind_source`).
* Read-only `extraBinds` (and cli `binds`) whose symlinks lead into the
  store (`launcher/src/run/storelinks.rs`). A NixOS `environment.etc`
  directory is a real directory of links to `/etc/static/...`; in the
  sandbox neither `/etc/static` nor the store paths behind it exist, so a
  plain bind would show dangling links. When such a directory holds a link
  that resolves into the store, it is re-created on a read-only tmpfs at
  `dest` instead: that link becomes a link to its realpath, whose store
  path is bound read-only with its closure (§6.4's host closure lookup);
  other entries are bound, and other links recreated, as on the host
  (subdirectories with such links to depth 3; above 256 mounts or 4096
  entries the plain bind is kept, with a warning). A bound path that
  resolves into the store itself keeps its plain bind and gets that store
  path's closure, so the store paths a file names resolve too. Links are
  followed only through the store and, outside it, through directories
  owned by root that group and others cannot write and symlinks owned by
  root: a directory a user process can change (anything in the home) is
  never walked, so no app chooses the store paths bound into another
  sandbox. Store paths of the host's Nix profiles, of the system and of its
  /etc tree (`/etc/static`) are never bound, and neither is a store path
  whose closure holds one (a NixOS unit or D-Bus configuration names the
  system's package set): a link to it stays as on the host, a bound path
  that resolves into it keeps its plain bind without a closure, and either
  is reported with a warning. An entry that cannot be listed is bound as
  it is, and entries are bound with `--ro-bind-try`. `rw` and `dev` binds
  are unchanged.

### 6.12 Processes, signals, exit status and the terminal

`flatpak run` execs `bwrap` in the foreground (no `--die-with-parent`, no
`--new-session`; `TIOCSTI`/`TIOCLINUX` are blocked by seccomp instead), and
since 1.18.4 it first moves itself into a new process group so that
`kill(0, sig)` from the sandbox cannot reach processes outside it
([CVE-2026-97029](https://github.com/flatpak/flatpak/security/advisories/GHSA-f3p8-vr7v-gxf2)). A process that changes its group and then execs `bwrap`
breaks the usual process contract with its caller:

* `timeout`, a shell without job control or a terminal's ^C signal the
  caller's process group, which no longer contains the sandbox. The outer
  `bwrap` gets only signals sent to its own pid and dies of them, and `bwrap`
  forwards nothing. So the app keeps running in its pid namespace while
  the caller sees `bwrap`'s death. Observed: apps outliving `timeout 25`; a
  later launch of a single-instance app such as Firefox then hands its
  arguments to the leftover instance over D-Bus and exits 0.
* A terminal program is no longer in the terminal's foreground group, so
  its first read of stdin stops it (SIGTTIN) and the caller hangs.

flatnix-run therefore keeps the caller's process group and supervises `bwrap`
(`launcher/src/run/supervise.rs`):

1. **Process group and terminal.** The child execs `bwrap` in a new process
   group. The launcher and its callers are outside it, so the CVE mitigation is
   kept. `bwrap` runs without `--new-session`, so the app keeps its controlling
   terminal. Two rules say when the sandbox's group gets that terminal
   (`tcsetpgrp`). Both apply only while the launcher's own group has it:

   * At the start and after `fg`, if stdin is a terminal or a file and stdout
     is not a pipe. A TUI app then reads and receives ^C, ^\ and ^Z directly.
     A file does not count if SIGINT is ignored. Shells start `app <file &` in
     a script like that, and the script may read the terminal next to it.
   * When the app uses it. The kernel stops the sandbox with SIGTTIN or
     SIGTTOU, and the launcher hands the terminal over and continues it. Some
     apps catch the signal, clean up and then stop themselves. The launcher
     waits up to a second for that.

   The launcher takes the terminal back when the sandbox stops or exits. Until
   the sandbox has it, ^C and ^Z reach the app through item 2. The cases:

   | Command | Who has the terminal |
   |---|---|
   | `app`, `app <in >out` | the app, from the start |
   | `app \| less`, `x=$(app \| fzf)` | the pager or chooser, until the app uses the terminal |
   | `x=$(app)`, `seq 9 \| app` | the app, once it uses the terminal |
   | `app1 \| app2`, both sandboxed | whichever app uses it first, until it exits |
   | `app \| cat &` | the shell. After `fg` the app, once it uses the terminal |
   | `app & read x`, `app <file & read x` in a script | the script, until the app uses the terminal |

   An app keeps the terminal until it exits. So in `app | less` the pager stays
   stopped if the app asked for a password first. If `app1` and `app2` ask at
   the same time, the second one stays stopped until `fg`, and in a script it
   hangs.

   The second rule needs an app that stops. One that handles SIGTTIN or
   SIGTTOU itself and goes on gets an error from the terminal, for example at
   the password prompt of `openssl`. Such a prompt works in `openssl ...` and
   `openssl ... <in >out`. It fails in a pipe, in `$(...)` and with /dev/null
   as stdin.

   In a PID namespace the launcher may not see its own process group
   (`getpgrp()` is 0). The rules still hold, because the kernel tells whether
   the group has the terminal: with SIGTTIN blocked, a read of 0 bytes fails
   in the background. The launcher cannot give the terminal back to such a
   group. A shell with job control takes it back itself.
2. **Signals.** SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2, SIGALRM,
   SIGWINCH and SIGTSTP sent to the launcher are forwarded to the sandbox's
   process group. SIGCONT is too, after the first rule of item 1. A signal the
   caller left ignored stays ignored and is inherited, as it would be across
   exec. SIGTTIN and SIGTTOU are the exception: if the launcher keeps a
   terminal it could hand over, the sandbox starts with their default action.
   Interactive bash ignores both in `$(...)`, and the second rule needs them.
   SIGKILL cannot be forwarded and leaves the app running, like SIGKILL to
   `flatpak run`'s `bwrap`.
3. **Outliving `bwrap`.** A signal kills the outer `bwrap`, but the app may
   handle it (or ignore ^C). The launcher is a child subreaper
   (`PR_SET_CHILD_SUBREAPER`), so the sandbox's pid 1 is reparented to it,
   and it returns only when that has exited. It waits only for members of
   the sandbox's process group (`bwrap` and that pid 1), not for children it
   inherited from its caller across exec. An ignored SIGCHLD (which would
   make the kernel discard their status) is reset in the launcher and
   restored for `bwrap`. The caller's "the launcher exited" therefore always
   means "the sandbox exited" (except after SIGKILL). Sandbox processes that double-fork stay inside the pid
   namespace and die with its pid 1.

   [+] A cli tool often leaves something running, such as a server it started
   in the background. The pid 1 waits for that too, so the terminal would stay
   blocked. When the tool itself has exited, the launcher takes the terminal
   back and looks at the rest every 0.3 seconds. While a process uses CPU time,
   waits for a disk, starts or ends, all of them may go on, for up to five
   seconds. If nothing happens between two looks, the launcher names what still
   runs on stderr and sends it SIGTERM. Two seconds later, or at once if the
   launcher gets a stop signal such as ^C, it kills all processes but the pid 1.
   Once that is alone it exits with the tool's status. If it does not within
   half a second, it is killed as well. If a signal killed `bwrap`, the tool may
   handle it and go on. Then the launcher first waits until the tool (process 2
   of the pid namespace) is gone. Graphical apps are left alone, because their
   first process may start the real one and exit.
4. **Job control.** `bwrap` can stop with a job-control signal (^Z or SIGTSTP
   to the sandbox's group, or SIGTTIN and SIGTTOU in a background job). The
   launcher then takes the terminal back and stops itself with SIGSTOP, so the
   shell sees a stopped job. `fg`/`bg` (SIGCONT) resume the sandbox. A plain SIGSTOP of the
   sandbox's group is not mirrored, so a tool that later continues only
   the sandbox does not leave the launcher stopped. In `app | cat`, ^Z typed
   while the app has the terminal does not reach `cat`. A second ^Z stops it.
5. **Exit status.** This is `bwrap`'s exit status (the app's code, or 128+N if
   the app died of signal N). If `bwrap` itself was killed, it is the exit code
   of the reparented sandbox pid 1, which `bwrap` would have reported. If that
   is unavailable, the launcher dies of the same signal without a core dump.
   The caller then sees the same wait status as with an exec.
6. **Landlock** (§6.9). The child's last steps before `execve(bwrap)` are
   `PR_SET_NO_NEW_PRIVS` and `landlock_restrict_self` with the ruleset the
   launcher created; a failure is reported over the same pipe and the
   launch fails (exit 126). The launcher itself stays outside the domain,
   so forwarding signals into the sandbox (outside in) keeps working, and
   kernel-generated signals (SIGCHLD to the launcher, terminal signals) are
   not scoped. Inside, `kill(0, sig)` still reaches the sandbox's own group.
7. **Descriptors.** After `bwrap` has exec'd (reported over a CLOEXEC pipe;
   an `execve` failure is still exit 126) the launcher closes every fd it
   passed to `bwrap`, so the D-Bus proxy (whose sync fd the sandbox holds)
   exits with the sandbox, not with the launcher. The launcher keeps the
   locks on the instance's and the app's `.ref` (§6.1).
8. **D-Bus proxy.** [+] The launcher keeps a pidfd of the proxy's `bwrap`
   (taken when the proxy starts, §6.7) and polls it together with a
   signalfd of the signals it waits for. When the proxy's `bwrap` exits
   and the sandbox is still running a second later, the launcher checks
   the proxy's sockets. The second covers a sandbox that is exiting
   anyway, which closes the proxy's sync pipe a moment before it can be
   reaped. The check is a non-blocking connect, so a proxy that is
   stopped or hung cannot stall the supervisor. If no socket accepts a
   connection, the launcher writes a warning to stderr and to the journal
   (`SYSLOG_IDENTIFIER` the supervising program: `flatnix-run`, or
   `flatnix-spawn` for a relaunch through Spawn, §9.1; field
   `FLATNIX_APP_ID`) and removes those sockets. A socket that still
   accepts (or has a full backlog) means only the proxy's `bwrap` was
   killed and the proxy still serves: then nothing is reported, and the
   watch ends there, because no pidfd of the surviving proxy is held. If
   that proxy dies later, nothing reports it and its sockets stay until
   the user removes them. In both cases the sandbox keeps
   running (§6.7), and the exit status is still the app's. Without
   `pidfd_open` (Linux before 5.3) nothing is watched, as in Flatpak.

The systemd scope (§6.10) is created before the fork and contains the
launcher, the proxy and the sandbox; the proxy ignores the termination
signals of a scope stop and exits with the sandbox (§6.7). Under `timeout`, SIGTERM reaches the
app and `timeout` returns 124; run `timeout --foreground` (or a shell with
job control) for TUI apps, as for any program. Covered by `vm-process`
(tests/vm/process.nix), which also kills the proxy of a running app
(item 8: the app and the launcher keep running, no bus answers in the
sandbox, the warning reaches stderr and the journal, the stale sockets
are gone) and starts 20 instances at once and 20 in a row (no proxy,
proxy socket, instance record or instance directory is left behind, and
no normal exit is reported as a dead proxy).

### 6.13 Host theming (`options.hostTheming`) [+]

Flatpak apps get the host's dark-mode preference, accent colour and fonts
through the Settings portal, but no theme files: GTK themes come from
`org.gtk.Gtk3theme.*` extensions, and the user's `~/.config/gtk-4.0/gtk.css`
or `~/.themes` only with a `--filesystem` grant. flatnix has no extensions,
so with `options.hostTheming` (module option `security.flatnix.hostTheming`,
default `true`, per app `apps.<name>.hostTheming`) the launcher shows the
host's own theming read-only. This is more permissive than Flatpak. With
`false` the sandbox is the same as without the feature. Nothing is cached:
everything is read at each launch.

**Themes** (step K, one read-only bind each; see *Mounting* below):
* `share/themes/<name>` (GTK), `share/color-schemes/<name>.colors` (KDE
  Frameworks) and `share/<key>/<name>` for each directory named like a key
  of the selected Qt plugins (below; case ignored: a style that searches
  `$XDG_DATA_DIRS/<key>` for its themes) of `/run/current-system/sw` and
  of the user's profiles (the same two as for icon themes, §6.4): like
  profile icon themes, only entries whose realpath is a directory (file) of
  one package (not one the profile merged) are mounted, one by one; the
  profile is never walked further, so its package list is not exposed;
* the same of `$XDG_DATA_HOME`, `~/.themes` and `~/.icons` (the
  classic place of cursor themes and `default/index.theme`): entry by
  entry, each resolved on the host.

GTK 3 and 4 search `$XDG_DATA_HOME/themes`, `~/.themes` and then
`$XDG_DATA_DIRS/themes`; inside, the first two are the app's own, so the
host's directories are reached through `XDG_DATA_DIRS` (§6.6), in the
host's order. libXcursor and libwayland-cursor do not search
`XDG_DATA_DIRS`, hence `XCURSOR_PATH` (GTK ≥ 3.24.50 and GTK 4 use
`cursor-shape-v1` where the compositor offers it).

**Toolkit configuration** (after the exports and `user-dirs.dirs`, so that
`~/.var/app/<id>` is in place): `$XDG_CONFIG_HOME/gtk-3.0` and `gtk-4.0`
(GTK reads `gtk.css` only from `$XDG_CONFIG_HOME`, and `settings.ini` from
there first), plus every `$XDG_CONFIG_HOME/<name>` whose name is, case
ignored, a key in the metadata of a Qt plugin chosen for the app (below),
are shown at the app's `$XDG_CONFIG_HOME/<name>`. Only the chosen plugins'
keys name directories, never a variable's value alone: an app without Qt,
or a key no chosen plugin has, brings in no directory. The launcher knows
no plugin by name: a plugin that keeps its settings in a directory named
after itself is covered, whatever it is.
* resolving into the store (Home Manager linking the whole directory): one
  `--ro-bind` of that store directory;
* a real directory: `--tmpfs <dest>`, one `--ro-bind` per entry from its
  realpath (Home Manager's per-file links, two hops through
  `home-manager-files`, become a bind of the final store file; the
  intermediate tree is never mounted), real subdirectories that contain
  links re-created the same way (depth ≤ 3, at most 256 mounts), then
  `--remount-ro <dest>`. `bookmarks` and `servers` (GTK's file chooser
  state) and anything but regular files and directories are left out.
The app's own directory of that name is hidden while host theming is on
(the host's read-only files win) and is never modified; the launcher
creates it (empty, without following symlinks, like `flatpak_ensure_data_dir`)
when it is missing, since `bwrap` needs a mount point. That empty directory is
the only write on the host, the same one Flatpak's
`--filesystem=xdg-config/gtk-4.0:ro` grant causes. A directory that an
`xdg-config/<name>[/…]` grant already brings in is left to the grant.
`kdeglobals`, which KDE Frameworks also read from `XDG_CONFIG_DIRS`, is
mounted at `/run/host/user-config/kdeglobals` instead (no mount point in the
app's directory). A plugin's configuration may name files by absolute
path (e.g. a colour scheme): in the top-level files of a plugin's
directory (at most 64, each at most 1 MiB, INI syntax; every value, a
comma-separated list item by item, comments untouched) a path below the
host's `$XDG_CONFIG_HOME/<name>` is rewritten to the same file below the
app's `$XDG_CONFIG_HOME/<name>`, a path that resolves to a regular file in
the store to its realpath (whose store path is bound with its closure);
the rewritten file is placed with `--ro-bind-data` over the bound one.
Other paths are left as they are (and do not resolve inside): directories,
and files of the host's Nix profiles (every generation link in
`/nix/var/nix/profiles`, `…/per-user/<user>` and
`$XDG_STATE_HOME/nix/profiles`, `/etc/profiles/per-user/<user>`,
`~/.nix-profile`, any store path with a profile manifest), of the running
and booted system (`/run/current-system`, its `sw`, `/run/booted-system`)
and of `/etc/static`: their closures would list the host's packages and
its configuration, which can hold secrets.

**Qt plugins.** Qt chooses its platform theme by `QT_QPA_PLATFORMTHEME`
and its style by `QT_STYLE_OVERRIDE` (both passed through, §6.6) or by the
platform theme, which reads the style from its configuration. The launcher
collects the keys of the host's values of the two variables (lower case,
as Qt compares them). The app's own `[Environment]` (layer 1 from its
metadata, or the user's options) only narrows them: a variable it sets
keeps the host's keys it names too, one it unsets keeps none; a key only
the app names selects nothing. It looks for plugins in `lib/qt-*/plugins/{platformthemes,styles}`
of the system profile, `/etc/profiles/per-user/<user>` and `~/.nix-profile`
(each must resolve into the store) and in the entries of the launcher's own
`QT_PLUGIN_PATH` that resolve into the store. A plugin counts only if its
realpath is a regular file in a store path other than a profile's own (the
profile is never bound). Its keys, kind and Qt major/minor version are read
from its metadata (Qt 6: the `qt-project!` ELF note; Qt 5.15: the
`QTMETADATA !` block; both a 4-byte header and a CBOR map, IID at key 2,
`Keys` in the map at key 4), the qtbase store paths it was linked against
from its strings (RUNPATH). For each key and Qt major the first plugin
found is used if
* the app's closure has a `qtbase-<version>` of that major (Qt 5 vs Qt 6 by
  the app, not by the host), of one version and one build per output (so
  the qtbase the app runs is known), and
* the plugin's metadata names that minor version, every qtbase it was
  linked against has that version, and one of them is the very store path
  in the app's closure (a rebuild of the same version with other patches
  is another store path);
otherwise it is skipped with a debug line and Qt falls back to its default
(as it does for a missing plugin). Theme plugins use Qt's private API, which
has no compatibility promise across versions, hence the exact match. The
other plugins of the same package and major (a platform theme's own style
plugin) come along. When a platform-theme plugin is used, every value of
its configuration (the top-level files of its `$XDG_CONFIG_HOME/<key>`
directories and `kdeglobals`) that is the key of a style plugin found on
the host selects that style as well, and the choice is made again: the
style a platform theme applies is found without knowing its configuration
format. Each used plugin's store path and its closure
(§6.4 host closures: index or `nix-store -qR`; a plugin whose closure is
unknown is not used) are bound read-only in step A, and the plugin file is
linked at `/run/host/qt-plugins/<major>/<kind>/<file>`; that directory is
appended to `QT_PLUGIN_PATH`, so the app's own plugins (its Qt wrapper
prepends them) come first. Without a platform theme a Qt 6 app in the
sandbox picks `xdgdesktopportal` itself (it detects `/.flatpak-info`) and,
since Qt 6.5, follows the Settings portal's `color-scheme`.

**Link policy.** A symlink (or the directory itself) is followed only to a
path in the store or below the realpath of `$XDG_DATA_HOME/themes`,
`~/.themes`, `$XDG_DATA_HOME/icons` or `~/.icons` (for a configuration
directory: also below `$XDG_CONFIG_HOME` for the directory itself, and
within the directory for its entries). Anything else, for example `~/.themes/x ->
~/.ssh` or a dotfile manager's `~/.config/gtk-4.0 -> ~/dotfiles/gtk-4.0`,
is refused with a warning. Hidden entries are skipped. Theme directories in
the home are bound whole once resolved, so links inside them may dangle.

**Mounting.** A source in the store is bound by path (`--ro-bind`; the
store is immutable). Every other source lies in a directory of the user's
that an app may be allowed to write (`~/.themes:create` is a Flathub
permission), and `bwrap` resolves a path again when it mounts, later: an app
could swap a checked entry for a symlink to any host path (the runtime
directory with the session bus socket) in between. So such a source is
opened when it is checked, component by component without following any
symlink, must be a directory or a regular file (`fstat`), and is bound with
`--ro-bind-fd`. `bwrap` then compares what it mounted with the open file. A source
in, below or above `$XDG_RUNTIME_DIR` (as given and its realpath) is never
mounted, and at most 512 such fds are used per launch. Configuration files
are read the same way (no symlink followed, `O_NONBLOCK`, regular files of
at most 1 MiB only), so a file swapped for a FIFO cannot block the launcher.

**Security.** All of it is read-only and never writable store content.
What becomes readable is theme data and toolkit settings; a GTK 3 theme's
or the user's `settings.ini` can name GTK modules (`gtk-modules`), but only
by paths that exist inside the sandbox. The paths are resolved by the
launcher and handed to `bwrap` by name, as for the icon directories (§6.4): an
app that can swap them in between needs write access to the user's theme or
configuration directories, which already lets it change what unsandboxed
GTK applications load. Qt plugins are code that runs inside the app's
sandbox: only plugins that the user's own configuration put into a Nix
profile (or the host's `QT_PLUGIN_PATH`) are used, only from the store
(never from a writable directory), only for the keys the host selects,
and their store paths become visible under `/nix/store` in the sandbox
(this reveals which theme plugins the user installed, not the profile's
package list). Covered by `vm-theming` (tests/vm/theming.nix) and
`vm-theming-qt` (tests/vm/theming-qt.nix).

### 6.14 FHS mode (`launcher/src/run/fhs.rs`)

When the profile's `fhs.rootfs` is set, step A emits, after the store
binds and instead of the `/bin/sh` and `/usr/bin/env` symlinks:

| nixpkgs FHS `bwrap` | flatnix FHS mode |
|---|---|
| `--bind /nix /nix` | only the closure (I5 unchanged) |
| each top-level entry of the root except `etc`: `--ro-bind` or `--symlink` | the same for `usr`, `bin`, `sbin`, `lib`, `lib32`, `lib64`, `libexec`, `opt`; other entries (`nix-support`, …) are not mounted |
| `rootfs/etc/*` except `fonts`, `ssl` | the same, except the names flatnix synthesises (`passwd`, `group`, `nsswitch.conf`, `machine-id`, `hosts`, `resolv.conf`, `host.conf`, `gai.conf`, `localtime`, `timezone`, `zoneinfo`, `os-release`, `fonts`, `ssl`, `pki`, `pkcs11`, `ca-certificates`, `asound.conf`, `alsa`, `ld.so.conf`, `ld.so.cache`), which keep flatnix's content or stay absent; links become `--symlink <root>/etc/<name> /etc/<name>` |
| host `/etc` at `/.host-etc`, links for `static`, `nix`, `shadow`, `sudoers`, `pam.d`, `profiles`, … | none: no host `/etc` beyond the synthesised set (§6.3 B) |
| every other host top-level directory `--bind` (`/home`, `/mnt`, …) | none: the profile's filesystems decide |
| `--dev-bind /dev /dev`, `--proc /proc` | flatnix's `/dev` per `devices`, its `/proc` |
| `--tmpfs /etc` + `container-init` writing `/etc/ld.so.conf`, running `ldconfig` | `--ro-bind-data /etc/ld.so.conf` (`fhs.ldSoConf`), `--size 16777216 --tmpfs /run/flatnix/fhs` (writable, a separate mount, so it stays writable after `--remount-ro /`), `--symlink /run/flatnix/fhs/ld.so.cache /etc/ld.so.cache`; the init script runs `ldconfig` |
| `--tmpfs <glibc>/etc`, `ld.so.conf`/`ld.so.cache` links, `--ro-bind <glibc>/etc/rpc`, `--remount-ro <glibc>/etc` (64- and 32-bit glibc) | the same for each `fhs.glibcEtc` entry (must be `<closure path>/etc`), also in a Spawn relaunch with a caller-supplied `/usr` (docs/spawn.md §5.3), where the links lead to that container's `/etc`. Links, never copies: the glibc reads whatever `/etc/ld.so.cache` the running container has. The only mounts onto store subpaths: read-only, nothing from the host; the VM invariant checker allows exactly these |
| the package's `extraBwrapArgs` (any, e.g. a zone database bind onto `/usr/share/zoneinfo`) | never applied (§5.10). Step B binds the host zone database at `/etc/zoneinfo` (the root's `/etc/profile` sets `TZDIR=/etc/zoneinfo`) and links `/etc/localtime` → `zoneinfo/<TZ>`; `/etc` is read-only, and nothing is mounted onto the root's `/usr`, so a program that reads the host database from `/usr/share/zoneinfo` needs `apps.<name>.extraBinds` |
| `--tmpfs /tmp` (privateTmp), `--chdir`, `--die-with-parent`, `--unshare-*` | flatnix's per-app `/tmp`, namespaces and cwd rules |
| the bubblewrap script itself, at its store path | not in the closure; `--symlink <init> <script>` for each `fhs.launcherInits` entry, so a program that execs a launcher by its path (a `wrapProgram` wrapper's `bin/.<name>-wrapped`) runs the launcher's init. The link target is already in the closure, the link path is refused if it lies in the closure, and nothing else is exposed; the sandbox's `/nix/store` lists the script's name (the package's own) as that link |
| X11 socket guessing | flatnix's X11 handling (§6.9) |

`fhs.rootfs`, `fhs.init`, every `fhs.glibcEtc` root and every
`fhs.launcherInits` value must be in the store closure, and no
`fhs.launcherInits` key may be, or the launch is refused. A Spawn relaunch
with a caller-supplied `/usr` (docs/spawn.md §5.3) gets the `glibcEtc`
links but not the `launcherInits` links: that sandbox runs the caller's
runtime (a game under pressure-vessel), not the package's launchers, and
an init there would run against the wrong root. A program in it that execs
a launcher by its path fails with status 127. `PATH`, `XDG_DATA_DIRS` and
the other search paths are extended by the root's `/etc/profile` (sourced by
the launcher's `/init`) on top of flatnix's values (§6.6). Read-only root, `$HOME`
handling, the instance, proxy, Wayland, X11 and seccomp are unchanged.
Steam's root sources nixpkgs' own `/etc/profile` addition `ln -sf
/usr/share/zoneinfo/$tz /etc/localtime` (for pressure-vessel outside
Flatpak); with the read-only `/etc` it prints `ln: failed to create symbolic
link '/etc/localtime': Read-only file system`. That message comes from the
package's profile, not from flatnix's init, and is harmless: `/etc/localtime`
already names the host zone, and pressure-vessel in Flatpak mode leaves the
time zone to the (relaunch) sandbox.
Covered by `vm-fhs-env` (a 32-bit program without RPATH found through the
cache, SIGSYS without multiarch, nixpkgs' `steam-run`, two launchers of one
root that each run their own `runScript`).

### 6.15 The `flatpak` shim (`launcher/src/shim.rs`, `modules/flatpak-shim.nix`)

xdg-desktop-portal writes command lines that other programs run later:
`rewrite_commandline()` (`src/xdp-app-info-flatpak.c`) turns an app's
command line into `flatpak run [--command=<argv0>] <appId> [argv1…]`, for
the Background portal's autostart entry
(`$XDG_CONFIG_HOME/autostart/<appId>.desktop`, plus
`X-XDP-Autostart`/`X-Flatpak`) and for DynamicLauncher entries
(`$XDG_DATA_HOME/xdg-desktop-portal/applications/<appId>.<x>.desktop`;
only apps with `options.dynamicLauncher` reach that portal, §6.7). The word
`flatpak` is resolved through `PATH` by whoever runs the entry: the
session, `systemd-xdg-autostart-generator` (at generation time, with the
user manager's `PATH`, writing the absolute path into the unit), or the
portal itself (`DynamicLauncher.Launch`, with its own `PATH`).

The modules install `flatpak-shim` as `bin/flatpak` (a compiled wrapper
adding `--flatnix-config=<store file> --`) with `meta.priority = -10`, so it
wins over a real flatpak in the same profile. On NixOS it is in the system
profile, and its package is also the first of `environment.profiles`
(`mkBefore`), so it comes before the users' profiles (a `flatpak` in
`users.users.*.packages`, Home Manager or `nix profile`) in the `PATH` of
all three (the user manager's comes from `/etc/pam/environment` and
`environment.d`). Standalone Home Manager adds it to `home.packages`;
activation warns when the user manager's `PATH` does not find it first
(the lines would reach that `flatpak`, unbound).

Decision per invocation (argv without argv[0]):

1. Leading `-v`/`--verbose`/`--ostree-verbose`, then the subcommand. For
   `run`, as in `flatpak_builtin_run`, the first argument not starting
   with `-` is the ref `APP[/ARCH[/BRANCH]]`; everything after it is the
   app's. A ref whose ID is not a valid app ID (`xdp_is_valid_app_id`), or
   with more than three parts, is not a flatnix app.
2. Lookup in the indexes the configuration names, in order: the calling
   user's section (`getpwuid(getuid())`), then `apps`. An index or profile
   whose realpath is not in the store is not used (the index is ignored
   with a warning; a profile is refused, exit 125). `null` (two packages
   claim the ID), a profile of another app ID or a cli profile: 125. Nothing
   in a writable directory is read, `$XDG_DATA_DIRS` is not searched.
3. A flatnix app whose ID a real Flatpak installation also has
   (`$FLATPAK_USER_DIR`/`$XDG_DATA_HOME/flatpak`, `$FLATPAK_SYSTEM_DIR`/
   `/var/lib/flatpak`, `installations.d`) goes to the real flatpak, if
   there is one: `flatpak run <id>` is the real app's (its exports call
   it; flatnix's entries call flatnix-run). Otherwise the shim checks, in
   this order:
   * the options
     ([Background apps, autostart and launchers](desktop-integration.md#background-apps-autostart-and-launchers)).
     Anything not honoured exactly exits 125, and so does
     `--file-forwarding` (see below);
   * the launching entry (below).

   Then it runs `exec flatnix-run --profile <realpath> -- <cmd> <args…>`.
   `<cmd>` is the `--command` value (a program name or an absolute path
   without `.` or `..`; flatnix-run's acceptance rule then requires it in
   the closure, profile-schema.md §2), else `command.default` when there
   are arguments. With neither, flatnix-run runs `command.default`.
4. Anything else: `exec` the real flatpak with the argv unchanged (the
   configured one, else the first `flatpak` in `PATH`, then
   `/run/current-system/sw/bin`, `/usr/local/bin`, `/usr/bin`, `/bin`,
   that is not a flatnix shim: a
   package with `share/flatnix-shim/config.json`). Without one, `ps` and
   `kill` are answered from the instance directories (§6.1; only instances
   whose `info` has `[Instance] flatnix-version`; `kill` sends SIGKILL to
   `child-pid` only if `/proc/<pid>/root/.flatpak-info` names that instance
   and app, so a forged instance directory cannot name another process),
   and the rest exits 127. `hostFlatpak = "yield"` (standalone Home
   Manager's default) hands everything to a real flatpak if one exists.

The index is flatnix's app index (`modules/app-index.nix`, also read by
flatnix-migrate), built from the installed packages'
`share/flatnix/<appId>.profile.json`: NixOS writes
`/etc/flatnix/apps.json` with `apps` (`environment.systemPackages`) and
`users.<name>` (`users.users.<name>.packages` plus Home Manager's
`home.packages`); standalone Home Manager indexes the packages before the
shim inside the `home.packages` `apply` (no self-reference) and puts
`/etc/flatnix/apps.json` second.

One app ID belongs to one installed package per list, as in a Flatpak
installation: `apps` and each `users.<name>` section of the NixOS index,
and standalone Home Manager's `home.packages`. When the own profiles
(`<appId>.profile.json`) of two packages of one list name one app ID, the
index records the app ID as `null` (readers refuse it) and warns, naming
the packages (by derivation name and
`lib.getName`, the `apps.<name>` key) and an `apps.<name>.appId` line for
each package but one: the ID with the package name appended, less a
leading copy of the ID's last component (`firefox-esr` next to
`org.mozilla.firefox`: `org.mozilla.firefox.esr`). Packages with one
package name get the advice to install one under another `pname` instead.
The warnings are in the index derivation's `warnings` output, which the
NixOS activation script (`flatnixAppIds`, on every switch and dry
activation) and standalone Home Manager's activation print. flatnix 0.4
fails the build instead. IDs that the configuration sets
(`apps.<name>.appId`, a `wrapPackage` `appId`) are checked at evaluation
too (`modules/wrap.nix` `explicitAppIdClashes`, a warning in both modules
with the same text): local-only launcher
packages and `userLaunchers`, which take another app's identity, are not
counted there, nor IDs whose `apps.<appId>.enable` is false. Launcher
entries' profiles (`<appId>@<desktop ID>`, §5.1.2) never conflict with
the app's own profile; packages left unsandboxed ship no profile; CLI
sandbox profiles are skipped. The system's and a user's list may each
hold one package of an app ID (a system and a per-user installation in
Flatpak's terms). The report's `CHECK: one app ID for several packages`
spans all lists and lists the IDs without a Flathub match.

Security: the shim runs with the caller's rights and only chooses between
flatnix-run with a store profile and the real flatpak. An app that can
write `~/.config/autostart` can already run any host command there.

As defence in depth, the shim takes from a portal-written line only what
the entry it belongs to says, whichever launcher runs it and however that
launcher splits it into words. It:

* refuses `--file-forwarding` for flatnix apps (125). No portal writes it
  (DynamicLauncher rejects it in the app's `Exec`, Background never adds
  it); flatnix's own desktop entries call flatnix-run directly.
* binds the invocation to the desktop entry the process was started from,
  if it can tell. It recognises two signals:
  - GLib's `GIO_LAUNCHED_DESKTOP_FILE` (the portal's `Launch`,
    `gio launch`, GLib-based shells), whatever
    `GIO_LAUNCHED_DESKTOP_FILE_PID` says. An entry with `Terminal=true`,
    which the portal keeps, runs the line in the terminal's child.
    flatnix-run unsets both variables in its sandboxes.
  - a systemd-xdg-autostart-generator unit (`app-<id>@autostart.service`
    in `/proc/self/cgroup`). `<id>.desktop` is read from
    `$XDG_CONFIG_HOME`, then `$XDG_CONFIG_DIRS`, `autostart/`, in the
    generator's order.

  If that entry has `X-Flatpak` or `X-XDP-Autostart` (the portals write
  both), the invocation must be `flatpak run` of that app, else 125. This
  is decided before anything else: also when the requested app is not a
  flatnix app, for other subcommands, and with `hostFlatpak = "yield"`. An
  entry that cannot be read, or whose keys name two apps, is refused.
  Entries without either key (the user's own, a terminal's) bind nothing.
* reads entries exactly as GLib does (`KeyFile::parse_strict`, checked
  against `g_key_file_load_from_data` with random files): only GLib's ASCII
  whitespace (` \t\n\f\r`) is stripped, a group header is `[name]`
  followed by nothing but blanks, and a file GLib would not load is
  refused, so no other parser decides which app an entry names. An entry
  with a key that only looks like `X-Flatpak`/`X-XDP-Autostart` (another
  group, a locale, other case, Unicode spaces) is refused.
* without a binding entry (no signal, or entries that name no app),
  checks the line itself if it has the portals' form: `run` and then a
  word starting with `--command=`. `rewrite_commandline` writes exactly
  that for every app command line with words. Every launcher's parser
  examined (GLib, rofi, Quickshell, Noctalia, fuzzel, KIO, `sh`) keeps that
  word at the start of the second argument, however it splits the rest.

  Such a line runs only if it is the line of an entry the portals wrote for
  the requested app Y: `<config home>/autostart/Y.desktop` (the one the
  generator would use) or
  `<data home>/xdg-desktop-portal/applications/Y.*.desktop` (the portal's
  own directory), whose `X-Flatpak` or `X-XDP-Autostart` is Y. The file
  name alone does not bind. The entry's `Exec` is split like
  `g_shell_parse_argv` (`gshell.rs`, the inverse of the portal's
  `g_shell_quote`). It must be `flatpak run`, options and Y without field
  codes, and the invocation must have these words exactly, then the app's
  words. A whole-word field code (the portal writes `'%u'`) matches
  nothing, one empty word (GLib) or itself (a launcher that keeps quoted
  codes). A code inside a word is empty or kept. Lines of other forms pass
  (no portal writes them).

  This makes the check independent of the launcher (Quickshell, rofi
  launching from a key file without a variable, dex): words that are not
  the line of an entry of the app they name are refused. Cost: a user's
  own `flatpak run --command=X Y` from a shell has the same form and is
  refused (125, with a hint). `flatpak run --user --command=X Y` (or
  `--system`; both are ignored for a flatnix app) runs it. A launcher
  without a signal that fills a file, URI, name or icon into a field code
  is refused too (rare for these entries).

A line the shim runs for a flatnix app therefore gives it nothing that its
own `--command` (inside its closure) and arguments do not already give.
An app's own line, parsed differently by some launcher, gives a different
argv, which is refused; if it gives exactly the line of an entry another
app's portal wrote, it runs that line as that app wrote it, nothing else.
Remaining gap: when the shim is off next to a real Flatpak (the default
with `services.flatpak.enable`; warned), or another `flatpak` comes first
in the `PATH` of whoever runs the lines (standalone Home Manager: warned
at activation), the lines reach the real flatpak without these checks.
Covered by `cargo test` (`keyfile`, `gshell`, `shim::tests`,
`tests/shim_cli.rs`), `eval-flatpak-shim`, `flatpak-shim-index`,
`vm-background` (also lines that name another app or carry
`--file-forwarding` through both portals, Unicode spaces in a launcher,
and launchers without a signal) and `vm-background-flatpak` (also a
`flatpak` in the user's profile).

### 6.16 Effective permissions (`--show-permissions`, `--file-access`)

`flatnix-run --show-permissions` prints the permissions a launch of the app
applies, in the format of `flatpak info --show-permissions`
(`flatpak_context_save_metadata` with flattening, `g_key_file_to_data`):
the profile's permissions (the Flathub entry or strict base merged with
the Nix options at build time), then the runtime overrides when
`options.runtimeOverrides` is on, then the restrictions of Flatpak's
override files, then the X11 policy. It runs the same function as a launch
(`run/mod.rs` `apply_overrides`), so a broken override file fails here as
it fails a launch, and the restrictions are reported on stderr. A profile
with `[X-DConf]` keys prints that group too. A profile with
`options.ephemeral` or `options.limits` gets a `# Ephemeral: ...` or
`# Resource limits: ...` comment after the permissions. The grants of Flatpak's
override files that were not applied (§6.11) follow as
keyfile comments, under `# Not applied: grants in Flatpak override files
(flatnix applies only their restrictions)`, one `#   <grant>` line each;
the output is still a keyfile, and without such grants or options it is exactly
`flatpak info --show-permissions`'s format.

`flatnix-run --file-access <path>` answers like `flatpak info
--file-access`: `hidden`, `read-only` or `read-write`, from the exports of
those permissions (`export_context` in a dry run, nothing created), with
the app's `~/.var/app/<appId>` visible and the other directories Flatpak
hides hidden. flatnix's `extraBinds` count too (a bind of a path to itself
decides for what is below it). [+] So do the previous data directories of
an app Flathub renamed (`docs/updates.md` §3.2, computed without moving
anything), which a launch exposes read-write. Flatpak's `--file-access`
leaves them out, although its launches expose them too. The read-only Nix
store paths of the app and document-portal access are not covered
(Flatpak's answer does not cover the runtime either). CLI sandbox profiles
are refused: what they see depends on the project directory.

The app is named either by `--profile <profile.json>` or by app ID. An app
ID is looked up as `flatnix/<appId>.profile.json` in `$XDG_DATA_DIRS`
(absolute entries) and `/run/current-system/sw/share`; the first hit must
resolve into the Nix store. Without one, the launcher entries' profiles
for the app (`flatnix/<appId>@<desktop ID>.profile.json`, §5.1.2) are
taken from the first directory that has any, only if they all hold the
same sandbox (§5.1.2, rule 3), with a warning. `$XDG_DATA_HOME` is not searched (every app
with `xdg-data` can write there). The NixOS module adds `/share/flatnix`
to `environment.pathsToLink`, so the profiles of wrappers in
`environment.systemPackages` and `users.users.<name>.packages` (also Home
Manager's `useUserPackages`) are linked into the system and per-user
profiles; standalone Home Manager links all of `share` anyway. Those
profiles are built with `ignoreCollisions`: if two installed packages carry
the same app ID, the lookup sees one of them (§6.15 warns about two in one
list), so pass `--profile` (the wrapper's `exec` line names it) for such an
app.

## 7. Parity table: what is exact and what is different

| area | status | detail |
|---|---|---|
| namespaces (user+disable-userns, pid, ipc, net), no uts/cgroup, no new-session, no die-with-parent | exact | |
| seccomp filter (16 variants) | exact (byte-identical on x86_64 and aarch64, checked in CI by `seccomp-flatpak-parity`) | i386-only apps are not pre-generated; 16 more flatnix-only `userns` variants exist for cli sandboxes with `allowUserNamespaces`, and 16 `nsnomount` variants (namespaces and chroot, no mount syscalls) for apps with `apps.<name>.allowUserNamespaces` (no Flatpak equivalent); both refuse netfilter configuration |
| /.flatpak-info placement, instance dir, `.ref` locks, bwrapinfo.json, pid, run-environ, per-app tmp and xdg-run, GC | exact | numeric IDs shared with real Flatpak |
| D-Bus proxy (wrapper `bwrap`, rules, sync fd, sockets) | exact, except the portal call rule | the session bus's portal rule is an allow-list without `org.freedesktop.portal.DynamicLauncher` unless the app opts in (`options.dynamicLauncher`, §6.7); [+] the proxy ignores SIGHUP/SIGINT/SIGTERM and exits with the sandbox (§6.7) |
| sockets: x11, wayland (security context), pulseaudio, ssh-auth, pcsc, cups, gpg-agent, session-bus, system-bus, inherit-wayland-socket | exact | |
| X11 next to Wayland | stricter (default) | `x11 = "wayland-preferred"` rewrites `x11` to `fallback-x11` for apps with `wayland` (X11-only clients without Wayland window code keep X11: exact); `deny` removes X11; `flatpak` is exact (§5.3, §6.9) |
| abstract unix sockets and signals | stricter (Linux 6.12+) | Landlock scopes both to the sandbox: with `shared=network` the host's abstract sockets (X server, other sandboxes) are refused, except the X server's for apps granted X11 with the network; two instances of a network app cannot reach each other's abstract sockets. Without Landlock: exact, with a launch warning when an X11 policy withheld X11; under `x11 = "deny"` a network app refuses to start instead (§6.9) |
| devices: dri (incl. nvidia nodes), input, usb, kvm, shm, all; /dev/ntsync | exact | |
| filesystems/persist/xdg-* semantics, ~/.var/app, XDG_*_HOME, user-dirs.dirs | exact | plus the extra refusal of `.flatpak`/`.flatpak-helper`/`.dbus-proxy`/`.flatnix` paths |
| `filesystems=host` / `host-root` | stricter | the guarded runtime directories above are masked with a tmpfs under `/run/host/root`. As in Flatpak, the raw `bus` and `wayland-*` sockets in the runtime dir stay reachable through `host-root`: an app granted `host` or `host-root` is not meaningfully sandboxed |
| proxy's `/.flatpak-info` | exact | `--perms 0600 --file` only (flatpak-run-dbus.c); the app's copy also gets `--ro-bind-data` (I3) |
| document portal by-app bind, file forwarding | exact | |
| process handling | different | launcher stays as a supervisor in the caller's process group: signals forwarded to the sandbox's group, terminal foreground handed over, waits for the sandbox's pid 1, exit status kept (§6.12); Flatpak execs `bwrap` after `setpgid` |
| systemd scope | different | name `app-flatnix-…`; skipped inside `.service` |
| `/usr` (runtime) and `/app` | different | the store closure at its own paths; `/bin/sh` and `/usr/bin/env` symlinks; there is no `/usr/bin`, `/lib` or `/app` |
| `buildFHSEnv` packages | flatnix-only (FHS mode) | their FHS root inside the one sandbox, no host `/etc` or directories, their own `bwrap` options not applied (§5.10, §6.14) |
| `/etc` | different | a synthesised minimal set (§6.3 B) instead of the runtime's /etc |
| ld.so.conf / ld.so.cache, extensions, `[Extension …]` | omitted | not needed with Nix |
| GL extension | adapted | host `/run/opengl-driver` (+32) and its closure, always mounted |
| fonts, icons | adapted | host NixOS fontconfig with user-font remap; icon farms resolved to `<pkg>/share/icons` dirs |
| ALSA configuration | different | `/etc/alsa` files and the closures behind them (e.g. PipeWire's), read-only, and only with sound access: `sockets=pulseaudio`, `devices=all`, a `host`/`xdg-run[/...]`/`/run/...` filesystem or any `extraBinds` (§6.4). Flatpak's runtimes always carry an ALSA configuration; an app without sound access gets none here. It could not reach a sound server or `/dev/snd` anyway, so only ALSA's own error message changes |
| end-of-life apps, eol-rebase | exact (data migration), different (notices) | a renamed app gets the new ID once (§5.2); `~/.var/app/<old>` is moved and symlinked at launch as Flatpak does, except when the old ID is an installed Flatpak (§6.1). Flatpak prints EOL notices at install and update time; flatnix puts them in the report (`docs/updates.md` §3) |
| permission changes on update | different | no "Proceed?" prompt, because a declarative switch has no point at which to ask. Activation lists the sandboxes that widened or narrowed, `flatnix-permissions-diff` compares any two generations, and an optional evaluation-time baseline check covers the Flathub layer (`docs/updates.md` §2) |
| app ID matching | flatnix-only | Flathub IDs come from metainfo, desktop IDs and a curated alias table, each corroborated by a second signal of the package (program names, pname, homepage); no guessing (§5.2). Broad grants need three signals or the user's `appId` (§5.2, *Confirmed IDs*). Flatpak binds an ID to the signed remote; flatnix cannot, so a finite list of host-escape grants is never taken from the database (§5.3; `host` and some code-loading write grants stay applied) and a package's own ID never takes over an installed Flatpak's (§5.2) |
| what a package exports to the host | stricter | Flatpak exports desktop files, D-Bus services, icons, metainfo, MIME packages, search providers and KRunner plugins only. flatnix also keeps a package's user units (all commands through the launcher, no `.wants` links) and drops shell scripts and plugins that host programs load (§5.4). What it exports goes through Flatpak's export rules (key allowlists, MIME rewriting, search providers off by default, KRunner filter), slightly stricter (§5.4.1) |
| Flatpak override files | restrictions only | grants in them are ignored; a broken file aborts the launch as in Flatpak, an unreadable one too (Flatpak: ignored) (§6.11) |
| `flatpak info --show-permissions`, `--file-access` | same output | `flatnix-run --show-permissions` / `--file-access`, with every override applied (§6.16) |
| icon themes from the user's Nix profiles | flatnix-only | mounted under `/run/host/profile-share`; their package list is not exposed (§6.4) |
| runtime `[Environment]` | omitted | layout-specific |
| app `[Environment]` values pointing at `/app`, `/usr`, `/run/host` | dropped | unless overridden |
| host environment | stricter | allowlist instead of a leak |
| `XDG_SESSION_TYPE` | different | names the only display in the sandbox (`x11` or `wayland`) when there is exactly one; Flatpak passes the host's value, on which Chromium up to 156 picks a display it cannot reach (§6.6 step 6) |
| writable root | stricter | `--remount-ro /`, `$HOME` as a tmpfs |
| dconf defaults/locks (`[X-DConf]` effects) | exact with `options.dconf` (`dconf.enable`, off by default); without it not applied | stricter: a `paths` key's user value only below the checked `migrate-path`; values not in GVariant normal form are skipped (security-tradeoffs 4.17) |
| p11-kit forwarding | exact if flatpak-session-helper is available, else omitted | |
| `org.freedesktop.portal.Flatpak` Spawn with `SANDBOX` (sub-sandboxes, `flatpak-spawn --sandbox`) | supported for apps with `options.spawn` `sandbox`/`all` (default `none`; zypak apps get at least `sandbox`) when Spawn is available (`spawn.available`: `spawn.enable`, on by default on NixOS and Home Manager, and not given way to a system Flatpak, `docs/spawn.md` §2.4) | §9.1, `docs/spawn.md`; relaunches (Spawn without `SANDBOX`, including pressure-vessel's `usr-fd`) need `options.spawn = all` (`apps.<name>.spawn`, never derived from the app) |
| Background portal autostart, background monitor, dynamic-launcher portal | exact through the `flatpak` shim (§6.15); the dynamic-launcher portal only for apps that opt in (`options.dynamicLauncher`, §6.7) | next to a system Flatpak only with `flatpakShim.enable = true` (else a warning: the `flatpak run` lines reach the real Flatpak). No `TryExec` in DynamicLauncher entries (flatnix has no `exports/bin`). Stricter: a line runs only for the app whose entry it is; without a launcher signal, only if it is that entry's line |
| Chromium/Electron inner sandbox | see §9.2 | Chromium- and Electron-based apps keep their internal sandbox through zypak and Spawn when Spawn is available (§9.2); otherwise browsers are not wrapped and Electron apps get `ELECTRON_DISABLE_SANDBOX=1` (§8.3); the report says which, and why (§5.4) |
| theme extensions (`org.gtk.Gtk3theme.*`, Kvantum, qt5ct) | not available | replaced by host theming; with it off, host `QT_STYLE_OVERRIDE`/`QT_QPA_PLATFORMTHEME` are passed (as in Flatpak) but the plugins are only there if the app's closure has them |
| host themes, toolkit configuration, Qt theme plugins | more permissive (`options.hostTheming`, default on) | the host's GTK themes, KDE colour schemes, the selected Qt plugins' theme data, `~/.themes`, `~/.icons`, `gtk-3.0`/`gtk-4.0`/`kdeglobals` (and the selected Qt configuration) read-only, and the selected Qt plugins (same Qt version only) from the host profiles' store paths (§6.13); off = Flatpak, where they need a `--filesystem` grant or an extension |
| `flatpak run --command` for a flatnix app | exact through the `flatpak` shim (§6.15) | the command must be in the app's closure; from a shell, with another option first (`--user`): `run --command=…` alone is the portals' form, which runs only as a portal-written line |
| `flatpak run --file-forwarding` for a flatnix app | refused by the shim (125) | no portal writes it (§6.15); flatnix's own desktop entries forward files through flatnix-run |
| `flatpak run --devel`, `--sandbox` (sub-sandbox) and context options from the command line | unsupported (refused by the shim, 125; `--sandbox` through Spawn: see above) | v2 design for Spawn and sub-sandboxes: §9 and `docs/spawn.md`; other items: `docs/roadmap-v2.md` |

## 8. Open risks and verification items

1. dbus-broker and dbus-daemon may order duplicate session service names
   differently (the wrapped copy in `sw/` against a raw copy in
   `services.dbus.packages`). Mitigation: `wrap` also applies to
   `services.dbus.packages` (`security.flatnix.wrapServicePackages`,
   default true). The VM tests check both implementations
   (`vm-dbus-precedence-broker`, `vm-dbus-precedence-dbus-daemon`).
2. The portal's systemd user environment must contain an `XDG_DATA_DIRS`
   that includes `/run/current-system/sw/share` and
   `/etc/profiles/per-user/$USER/share`, or `<appId>.desktop` lookups fail.
   This only degrades names and icons; it is not a security issue. The VM
   test asserts it.
3. Chromium-family and Electron apps: there is no user namespace inside
   the sandbox (`--disable-userns`, seccomp clone rule) and no setuid
   helper (NoNewPrivs), so Chromium's own sandbox cannot start ("No usable
   sandbox!"). Flathub uses zypak, which redirects it to
   `org.freedesktop.portal.Flatpak` Spawn sub-sandboxes. With Spawn
   enabled, flatnix does the same by default (§9.2, `vm-zypak`), which
   keeps Chromium's per-process isolation. This item describes the
   `chromiumSandbox = "disabled"` mode, which Electron apps use without
   Spawn (browsers are then not wrapped). The builder detects these apps
   (`chromiumSandbox` in the manifest, `CHECK` in the report), so users
   are told at build time.

   For Electron, the builder adds the layer `nix-electron:<base|program>` =
   `--env=ELECTRON_DISABLE_SANDBOX=1` after nix-overrides (so
   `apps.<n>.environment` can unset it). It does so when the Flathub
   entry's `base` is `org.electronjs.Electron2.BaseApp`, or when a program
   the group runs is Chromium's setuid-sandbox host and also reads
   `ELECTRON_DISABLE_SANDBOX` (spawn.md §6.5: names the engine code reads,
   never package or helper names). Cost: renderers lose Chromium's
   per-process isolation (namespaces and its seccomp-bpf layer); the outer
   `bwrap` sandbox is unchanged. `vm-electron` checks element-desktop and
   signal-desktop; `vm-electron-inner-sandbox` shows that without the
   variable they die at start.

   Chromium-family browsers (Chromium, ungoogled-chromium, Brave, Chrome,
   Edge, Vivaldi) have no environment switch and need `--no-sandbox` as an
   argument. The layer `nix-chromium:<base|program>` (Flathub `base`
   `org.chromium.Chromium.BaseApp`, or a setuid-sandbox host without
   Electron's switch) writes the profile field
   `command.extraArgs = ["--no-sandbox"]`, which the launcher inserts after
   the group's own programs only (profile-schema.md 2). `vm-electron` runs
   nixpkgs' chromium as well. `vm-electron-inner-sandbox` starts its
   wrapper script through `flatnix-run` as an argument of its interpreter
   (not a group program, so no `--no-sandbox`), which then stops with
   Chromium's FATAL "SUID sandbox helper" error.

   A setuid helper alone (no host that the group runs) and host code in a
   shared library (Qt WebEngine, CEF) do not make a Chromium app. The
   report's `CHECK` for bundled `chrome-sandbox` files stays. The signals
   can be forged (§1). The manifest's `innerSandboxDisabled` and a `CHECK`
   on the report's group line say which apps run without Chromium's
   sandbox.
4. Heuristic ID matches (step 5) are not adopted (§5.2). Apps that only a
   heuristic would match get the strict profile under their own or a
   synthesised ID; `system.build.flatnixReport` marks them `CHECK`, so users
   can add an alias or an `appId` override.
5. Large closures (2000+ binds) cost about 50-100 ms of `bwrap` setup.
   flatnix accepts this cost. `vm-sandbox` measured about 250 ms of startup
   for a 56-path group closure, proxy included.

   Measured on a NixOS desktop (`bwrap` 0.13.1, warm host-closure cache,
   time from `flatnix-run` start to exec inside the sandbox): 45-100 ms
   for gnome-calculator, GIMP and LibreOffice (400-670 store mounts),
   against about 1 ms for a plain exec. About 11 ms of that is the
   launcher (1-2 ms closure and bind computation, about 5 ms for the D-Bus
   proxy to become ready). The rest is `bwrap`: about 50 µs and 30
   syscalls per bind mount, linear in the number of mounts. The
   host-closure graph (GPU driver, PipeWire for ALSA) is a third or more of
   the mounts.

   The first launch after boot takes 200-700 ms on such a host: the cache
   (`$XDG_RUNTIME_DIR/.flatnix/cache`) is empty, the icon farm is walked
   (about 190 ms for a large system profile) and, without
   `/etc/flatnix/host.json`, `nix-store -qR` runs for the host roots.
   `FLATNIX_DEBUG=1` prints millisecond timestamps for profiling.

   Two changes together cut the warm launch time by about 24 % in that
   measurement, mostly by pruning host closures. The ALSA configuration
   and its closure (PipeWire's ALSA plugin, about 200 store paths) are only
   bound for apps with sound access (§6.4; a difference from Flatpak,
   §7). Store roots skip the per-path `realpath()` once `/nix/store`
   itself is known not to be a symlink. `vm-wayland` logs the time to exec
   inside the sandbox for a small app closure.

## 9. Spawn, sub-sandboxes, zypak and FHS apps

This section summarises [`docs/spawn.md`](spawn.md), which has the full
design, the source analysis of the clients and the test plan; spawn.md
§13 has the implementation notes. Everything here is implemented:

* Spawn sandbox mode and relaunch mode (§9.1), tested by `spawn-units`,
  `vm-spawn` and `vm-spawn-intercept`;
* zypak (§9.2), tested by `vm-zypak` and `vm-zypak-off`; §8.3 describes
  the `disabled` mode;
* FHS mode and Steam (§9.3), tested offline by `vm-fhs-env` and
  `vm-steam-fhs`.

### 9.1 Spawn

* `org.freedesktop.portal.Flatpak` stays owned by upstream
  flatpak-portal (real Flatpak apps and the clients flatnix must support,
  zypak and pressure-vessel, hard-code that name; xdg-dbus-proxy cannot
  rename). flatnix sets the portal's `FLATPAK` to a store program (a
  compiled wrapper) running the launcher-crate binary `flatnix-spawn`.
  `flatnix-spawn` builds the sub-instance in-process for flatnix callers
  and `execv`s the real `flatpak` unchanged for every other caller
  (spawn.md §2, §4.1). flatnix has no D-Bus service of its own (rejected
  alternatives: spawn.md §2.3).
* Wiring: by default flatnix runs flatpak-portal from `pkgs.flatpak` as
  `flatnix-flatpak-portal.service` with a D-Bus service file, for flatnix
  apps only; a Flatpak installation is not touched. Opt-in
  (`spawn.interceptFlatpakPortal`, needs `services.flatpak.enable`): a
  drop-in on the system's `flatpak-portal.service` instead. With
  `services.flatpak.enable` and no choice, flatnix gives way, because
  only one service can own the bus name and adding
  `services.flatpak.enable` to a working configuration must not break its
  build or activation. Its service is then not installed, Spawn is off
  (`spawn.available = false`) and a warning says what that affects and how
  to turn it on (spawn.md §2.2, §2.4). Standalone Home Manager does the
  same at activation when it finds a host Flatpak's portal.
* Caller identity: the portal's lookup from the proxy pid to `/.flatpak-info` (the
  I2 model), then `FLATNIX_INSTANCE_ID` from the caller instance's
  `run-environ`, the `.ref` lock, `info`, a flatnix per-instance record
  `$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`, and a pidfd check of the
  bwrapinfo child's `/.flatpak-info` (spawn.md §3).
* Two modes: *sandbox* (`SANDBOX` flag: Flatpak's
  `flatpak_context_make_sandboxed` intersected with the caller's recorded
  permissions; no home, no app data, no bus, narrowed seccomp variant) and
  *relaunch* (same app, same profile; optional `usr-fd`/`app-fd` with
  `/run/parent` for pressure-vessel). Per-profile permission
  `options.spawn = none | sandbox | all`, default `none` (zypak apps: at
  least `sandbox`; spawn.md §5.1).
* Further invariants (spawn.md §9.2):

| # | invariant |
|---|---|
| I9 | A sandbox-mode sub-instance is a subset of its caller's recorded permissions in every dimension; a relaunch never exceeds a fresh launch of the caller's profile. |
| I10 | No host-side flatnix component runs a program the caller names; the caller's argv runs only inside a sub-instance. |
| I11 | Caller data never reaches a host process's environment, an option position of a command line, or an unconfined host path lookup. |
| I12 | Spawn fails closed (exit 125/126, or the proxy's `AccessDenied` for `spawn = none`); never a fallback to broader permissions, to the real flatpak for a flatnix caller, or to no sandbox. |
| I13 | Non-flatnix callers reach the real `flatpak` with argv, envp and fds unchanged, or are refused. |
| I14 | A sub-instance never gets a bus, socket, device or filesystem its caller lacks, and has its own launcher-written `/.flatpak-info` (I1-I3 apply). |

### 9.2 Chromium and Electron: zypak

flatnix packages zypak (BSD-3-Clause, two patches) and starts
Chromium-family browsers and Electron apps through `flatnix-zypak-launch`
(profile `command.wrapper`), which hands the Chromium binary at the end of
nixpkgs' wrapper scripts to zypak (spawn.md §13). Chromium's sandboxed
zygote, and so every renderer and sandboxed utility it forks, runs in a
sandbox-mode sub-instance with Chromium's own seccomp-bpf layer on top of
Flatpak's; processes Chromium starts unsandboxed (GPU, network service)
stay in the app's sandbox, as on the host. Option
`security.flatnix.chromiumSandbox.{browsers,electron}` =
`zypak | disabled | unsandboxed-app` (per app:
`apps.<name>.chromiumSandbox`). Defaults: `zypak` for both when Spawn is
enabled; without Spawn, browsers `unsandboxed-app` (build-time
passthrough, reason `chromium-own-sandbox`) and Electron `disabled` (the
§8.3 behaviour). Firefox stays sandboxed: its seccomp-bpf layer and file
broker keep working inside flatnix (spawn.md §6). Its user, network and
IPC namespaces and its `chroot` need the opt-in
`apps.<name>.allowUserNamespaces` (I4, the `nsnomount` filter).
[Firefox-based browsers](apps.md#firefox-based-browsers) weighs what that
restores against what it costs.

**Chromium's process singleton** (`chrome/browser/process_singleton_posix.cc`;
Electron's `app.requestSingleInstanceLock()`) works as in Flatpak, with
no flatnix code. The browser writes `SingletonLock` (a symlink to
`<hostname>-<pid>`), `SingletonCookie` and `SingletonSocket` (a symlink to
a socket in a directory under `$TMPDIR` or `/tmp`) into its profile
directory, `~/.var/app/<appId>/config/<name>/` for an Electron app. A
second launch of the same app runs in its own sandbox and pid namespace,
but `/tmp` is the per-app directory shared by all instances of the app
(§7, as in Flatpak), so it connects to the first instance's socket and
hands its command line over (`vm-electron`). After a crash or SIGKILL the
three links stay behind. The next start cannot connect to the dead socket
and then checks the lock: it removes it as orphaned when its pid is not a
running process whose executable is named like Chromium's
(`IsChromeProcess` compares the basename of `/proc/<pid>/exe` with
`chrome::kBrowserProcessExecutableName`, which is `chrome` on Linux, also
in Electron, so for an Electron app every such lock is orphaned), or when
the pid is the starting process itself or one of its ancestors
(`IsSameChromeInstance`). In a sandbox the app usually has the same pid in
every run (`bwrap`'s init is pid 1), so a stale lock usually names the
starting process itself and is removed by the second rule; Flatpak has the
same pid layout and the same outcome. Only a browser whose executable is
named `chrome` and that finds the lock's pid taken by another `chrome`
process of its own sandbox would wait for it (and then kill it), as it
would on the host. Two cases, both as in Flatpak and both limited to the
app's own profile directory, let a second instance start on the same
profile while the first one runs. A first instance that is alive but
hung still accepts the connection on its socket; after the timeout the
second one unlinks the lock and tries to kill the lock's pid, but in its
own pid namespace pid 2 is itself (`IsSameChromeInstance`), so nothing is
killed and it carries on as the primary instance. And Chromium creates
`SingletonLock` before its socket listens (`ProcessSingleton::Create`): a
second launch in that window cannot connect, finds a pid that is not
named `chrome` (Electron) or is its own (pid 2), and removes the live
lock. For Electron the second case happens on the host too. `vm-electron` kills an instance with SIGKILL, checks
that the lock stays behind, and starts the app again.

### 9.3 FHS mode and Steam

`buildFHSEnv` packages (detected at evaluation time from
`passthru.fhsenv`/`passthru.args`) are wrapped in *FHS mode*: flatnix
mounts the package's FHS root itself in its single `bwrap`. That means a
closure-only store, flatnix's synthesised `/etc`, `ld.so.conf` and
`ld.so.cache` on a small writable tmpfs, and an init script that runs
`ldconfig`, sources the root's `/etc/profile` and execs the run script.
The package's own bubblewrap script never runs, its `extraBwrapArgs` are
never applied (§5.10), and no host `/etc` or host top-level directory is
bound (spawn.md §7).

Steam runs as `com.valvesoftware.Steam` with Flathub's permissions
(`devices=all`, `multiarch`, `bluetooth`, `devel`, `per-app-dev-shm`,
`persistent=.`) and the 32-bit GPU closure. With the user's
`apps.steam.spawn = "all"` (not derived from the app, spawn.md §5.1),
pressure-vessel can start Steam Linux Runtime containers through Spawn
with `usr-fd`. Steam is not in the built-in excludes (spawn.md §7.8,
§13). spawn.md §10.5 and `tests/vm/README.md` list what stays untested
offline.
