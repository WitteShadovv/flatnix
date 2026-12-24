# The security-critical core

This page names the code that decides what a sandboxed app can reach,
says what each file decides and which invariants it must keep, and gives
its size. A bug in these files can widen a sandbox. A bug in the other
files of the same directories can break an app, mislead a report or
crash a tool, but it should not by itself give an app more access. Some
build and packaging files outside these directories shape the sandbox
too; [§5](#5-limits-of-this-list) names them.

The list is meant for reviewers and auditors. It is narrower than the
[audit scope](security-audit-scope.md#3-in-scope), which also covers
code that is security-relevant without deciding access, such as the
permission diff that runs as root.

## Contents

- [1. How the list is kept](#1-how-the-list-is-kept)
- [2. Size](#2-size)
- [3. The core](#3-the-core)
- [4. Outside the core](#4-outside-the-core)
- [5. Limits of this list](#5-limits-of-this-list)
- [6. Shrinking the core](#6-shrinking-the-core)

## 1. How the list is kept

`scripts/security-core.py` reads the tables on this page between their
`security-core` marker comments.

- `just security-core` prints every core file with its lines of code,
  per area and in total.
- `just hygiene`, which CI runs on every pull request, documentation-only
  ones included, fails when a file under `launcher/src/`, `lib/`,
  `modules/`, `seccomp/` or `db/` is in neither [the core](#3-the-core)
  nor [outside the core](#4-outside-the-core), when a listed file does
  not exist, or when a size in [§2](#2-size) is more than about a quarter
  off the measured one. Every file counts, whatever its extension, except
  Markdown, dotfiles such as `.gitignore`, licence texts and tests.

A new file under those directories therefore needs a decision: core or
not, with one line saying why. Tests are not listed: files under a
`tests` or `fuzz` directory, and the launcher's test modules next to the
code (`*_tests.rs`, `tests.rs`, `tests_*.rs`). These names are reserved
for tests: a file that is not a test must not be given one, or it leaves
the list without a decision.

A line of code here is a line that is neither blank nor only a comment.
Rust `#[cfg(test)]` items and Python docstrings are not counted. String
literals count, every line of them, so the option descriptions in the
modules count as code. The curated data files count their non-blank
lines. The generated Flathub data and the pinned signing key
([§3.9](#39-generated-data-and-keys)) are in the core but not in the
sizes: they are data refreshed from Flathub, not code written here.

## 2. Size

Measured at the time of writing; `just security-core` prints the current
numbers.

<!-- security-core: sizes -->
| Area | Files | Lines of code |
|---|---|---|
| Launcher | 29 | about 14,900 |
| D-Bus proxy | 3 | about 1,800 |
| Spawn and shim | 16 | about 4,400 |
| Seccomp | 3 | about 900 |
| Builder | 13 | about 10,800 |
| Curated data | 6 | about 900 |
| Module guards | 8 | about 6,300 |
| Flathub database | 3 | about 1,100 |
| **Total** | 81 | about 41,200 |
<!-- security-core: end -->

That is about three quarters of the code under `launcher/src/`, `lib/`,
`modules/`, `seccomp/` and `db/`, tests and generated data left out. Part of it is large because
flatnix ports Flatpak's permission model twice, once for the builder
(Python) and once for the launcher (Rust), and part because whole files
are counted where only some of their functions decide access
([§5](#5-limits-of-this-list)).

## 3. The core

The invariants named below are defined in [architecture.md
§1](architecture.md#1-goal-and-threat-model) (I1 to I8), [spawn.md
§9.2](spawn.md#92-goals-and-invariants) (I9 to I14) and [cli-sandbox.md
§4.5](cli-sandbox.md#45-invariants) (C1 to C5).

### 3.1 Launcher

The launcher builds the `bwrap` command line from a profile: every mount,
socket, device, environment variable and namespace an app gets.

Invariants: I1 to I7 and C1 to C5. In addition, host-side code must not
follow a symbolic link the app could have planted (in its data
directory, `persist=` directories or `$XDG_RUNTIME_DIR/app`), and an
error in assembling the sandbox ends the launch rather than dropping a
restriction.

<!-- security-core: core Launcher -->
| File | What it decides |
|---|---|
| `launcher/src/bin/flatnix-run.rs` | the command line of `flatnix-run`: which profile is launched and with which run-time options |
| `launcher/src/run/mod.rs` | the whole `bwrap` argv in Flatpak's order: filesystem, devices, sockets, namespaces, the seccomp filter, `/.flatpak-info`, and the abort on any failed step |
| `launcher/src/run/bwrap.rs` | how arguments, fds and data files reach `bwrap` (sealed memfds, never host files for `/.flatpak-info`) |
| `launcher/src/run/exports.rs` | the filesystem grants as mounts, the reserved paths (`/nix`, `/usr` and others) and the export guard against paths at, under or above them |
| `launcher/src/run/env.rs` | the environment allowlist (I7) |
| `launcher/src/run/sockets.rs` | the PulseAudio, CUPS, SSH agent, GPG agent and PC/SC sockets, each only when granted |
| `launcher/src/run/wayland.rs` | the Wayland socket and its security context |
| `launcher/src/run/x11.rs` | the X11 socket and the filtered `Xauthority` file |
| `launcher/src/run/netns.rs` | per-app network control (`options.network`) |
| `launcher/src/run/landlock.rs` | the Landlock IPC scoping applied before `bwrap` runs |
| `launcher/src/run/instance.rs` | instance IDs, the `.ref` lock (I6) and the per-app runtime directories |
| `launcher/src/run/supervise.rs` | `bwrap` in its own process group, signal forwarding and the end of the sandbox |
| `launcher/src/run/host.rs` | which host store paths (drivers, fonts, icon and font farms) are mounted in addition to the closure (I5) |
| `launcher/src/run/fonts.rs` | which host font directories (the system's at `/run/host/fonts`, the user's Nix profiles' `share/fonts`) are mounted read-only (I5) |
| `launcher/src/run/storelinks.rs` | read-only binds of host paths whose symbolic links lead into the store |
| `launcher/src/run/fhs.rs` | the root of a `buildFHSEnv` package, without the host directories its own script would bind |
| `launcher/src/run/cli.rs` | a CLI sandbox's project root (C1), private home (C3), read-only paths (C4) and user binds |
| `launcher/src/run/nixdaemon.rs` | the untrusted Nix daemon proxy a CLI sandbox gets with `allowNixDaemon` |
| `launcher/src/run/ephemeral.rs` | the throwaway data directory of an ephemeral run |
| `launcher/src/run/appdata.rs` | which earlier data directory a renamed app takes over |
| `launcher/src/run/theming.rs` | the host theme and toolkit files mounted read-only with `hostTheming` |
| `launcher/src/run/qttheme.rs` | which host Qt plugin and configuration directories are mounted with `hostTheming` |
| `launcher/src/profile.rs` | parsing and validating the profile, and the host closure index |
| `launcher/src/context/mod.rs` | the permission model (a port of Flatpak's `flatpak-context.c`) evaluated at launch, and its serialisation into `/.flatpak-info` |
| `launcher/src/context/finish_args.rs` | the `flatpak override` options the launcher accepts |
| `launcher/src/overrides.rs` | Flatpak override files (restrictions only, fail closed) and the `runtimeOverrides` prototype |
| `launcher/src/keyfile.rs` | the key-file format of `/.flatpak-info` and of override files |
| `launcher/src/util.rs` | path and fd helpers the mounts rely on: symlink-free opens, store-path checks, path character checks |
| `launcher/src/dconf.rs` | which dconf keys an app sees, for the paths its profile grants (off unless `options.dconf`) |
<!-- security-core: end -->

### 3.2 D-Bus proxy

The rules `xdg-dbus-proxy` enforces on the session, system and
accessibility buses, and the D-Bus calls the launcher makes on an app's
behalf.

Invariants: I1 and I2; an app talks only to the names its profile
grants and to Flatpak's default ones, and an app ID that only the
package chose is refused at launch when another program owns a name
below it, or the bus would start one for it.

<!-- security-core: core D-Bus proxy -->
| File | What it decides |
|---|---|
| `launcher/src/run/proxy.rs` | the proxy's arguments: Flatpak's default rules, the profile's `talk`, `own`, `see` and `call` rules, and the proxy's own `bwrap` |
| `launcher/src/run/portal.rs` | the document portal mount, the USB portal check, the accessibility bus address and the transient systemd unit |
| `launcher/src/run/busconf.rs` | the session bus's service directories, used to refuse owning a name the bus would start another program for |
<!-- security-core: end -->

### 3.3 Spawn and shim

Spawn turns a sandboxed app's request into a sub-sandbox. The `flatpak`
shim turns command lines that portals write for an app into a launch of
that app's own profile.

Invariants: I9 to I14; a command line written by or for an app starts
only that app's own profile through `flatnix-run`, never another program
on the host.

<!-- security-core: core Spawn and shim -->
| File | What it decides |
|---|---|
| `launcher/src/bin/flatnix-spawn.rs` | the entry point `flatpak-portal` starts |
| `launcher/src/spawn/mod.rs` | the order of checks for a Spawn call and the exit on the first failure (I12) |
| `launcher/src/spawn/identity.rs` | who the caller is, from files only the launcher writes and the sandbox's pid 1 |
| `launcher/src/spawn/request.rs` | the closed grammar of the command line `flatpak-portal` writes |
| `launcher/src/spawn/policy.rs` | a sub-sandbox's permissions as the intersection of request and caller (I9) |
| `launcher/src/spawn/expose.rs` | which caller fds a sub-sandbox may see, and at which path |
| `launcher/src/spawn/envfd.rs` | the caller's environment, read as data and passed only into the sub-sandbox (I11) |
| `launcher/src/spawn/record.rs` | the instance records that hold each instance's effective permissions |
| `launcher/src/spawn/sys.rs` | `openat2` with `RESOLVE_*` flags, pidfds and bounded reads |
| `launcher/src/run/sub.rs` | the `bwrap` argv of a sandbox-mode sub-instance, reduced from the caller's |
| `launcher/src/run/relaunch.rs` | a relaunch of the caller's own profile with the request's modifiers |
| `launcher/src/shim.rs` | which `flatpak` command lines the shim runs, for which app, and what it passes to the real `flatpak` |
| `launcher/src/gshell.rs` | how an `Exec` line is split into words, byte for byte as GLib does |
| `launcher/src/bin/flatpak-shim.rs` | the entry point of the shim |
| `modules/app-index.nix` | the app index the shim looks app IDs up in |
| `modules/app-index.py` | which profiles enter the index: in the store, matching their file name, no ID claimed twice |
<!-- security-core: end -->

### 3.4 Seccomp

Invariant: I4; every sandbox loads a filter, generated from Flatpak's
rules and pinned by golden files ([seccomp/README.md](../seccomp/README.md)).

<!-- security-core: core Seccomp -->
| File | What it decides |
|---|---|
| `seccomp/src/flatnix-seccomp-gen.c` | the system calls each filter blocks, ported from Flatpak's `setup_seccomp` |
| `seccomp/src/flatpak-syscalls-private.h` | system call numbers missing from older headers (a verbatim copy of Flatpak's) |
| `seccomp/filters.nix` | which filter variants are built, for which architectures and options |
<!-- security-core: end -->

### 3.5 Builder

The builder decides, per package, whether it is sandboxed, which app ID
it gets, which permissions its profile holds, and what its exported
desktop files, D-Bus services and units may run on the host.

Invariants: I8; a finite list of grants that run code on the host is
never taken from the Flathub layer, while others (`host`, `host-root`,
write grants to locations a particular program loads code from) are
applied as Flathub declares them ([security-tradeoffs.md
4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub));
narrowing only removes access; a package cannot pick an app ID that
another app's grants belong to, beyond the rules in [What a package can
claim](flatpak-comparison.md#what-a-package-can-claim); an exported file
starts nothing on the host except the app's own wrapper.

<!-- security-core: core Builder -->
| File | What it decides |
|---|---|
| `lib/mkprofile/flatnix_mkprofile/context.py` | the permission model at build time, layer merging, and the host-escape grant filter |
| `lib/mkprofile/flatnix_mkprofile/wrap.py` | classification, the merge of the Flathub entry with the user's options, and the profile and wrapper written per app |
| `lib/mkprofile/flatnix_mkprofile/appid.py` | the app ID of each group, and so which Flathub entry its grants come from |
| `lib/mkprofile/flatnix_mkprofile/narrowing.py` | which broad Flathub grants `strictness = "narrowed"` replaces (off by default) |
| `lib/mkprofile/flatnix_mkprofile/exports.py` | the export rules for desktop files, D-Bus services, units and other launch points |
| `lib/mkprofile/flatnix_mkprofile/keyfile.py` | how the exported key files are read and rewritten |
| `lib/mkprofile/flatnix_mkprofile/component.py` | desktop-component detection, which leaves a package unsandboxed |
| `lib/mkprofile/flatnix_mkprofile/engine.py` | Chromium, Electron and Gecko detection, which sets the Chromium sandbox handling |
| `lib/mkprofile/flatnix_mkprofile/wrapcli.py` | a CLI sandbox's profile and the build-time refusal of its binds |
| `lib/wrapPackage.nix` | the attribute signals read before the build (`flatnixSkip`, Home Manager paths) and the builder's inputs |
| `lib/wrapCli.nix` | a CLI sandbox's options turned into the builder's input |
| `lib/imperative-run.nix` | the sandbox of `flatnix run <installable>`: its settings and app ID, and the `bwrap` and `xdg-dbus-proxy` it uses |
| `lib/cli-host-executed.nix` | the default `protectHostExecuted` paths |
<!-- security-core: end -->

### 3.6 Curated data

Data tables that the builder reads. Each is keyed by generic signals or
by Flathub grant, validated by the unit tests, and part of the source.

<!-- security-core: core Curated data -->
| File | What it decides |
|---|---|
| `lib/data/escape-bus-names.json` | the bus names whose grants the host-escape filter drops |
| `lib/data/host-exec-locations.json` | the writable locations whose grants the host-escape filter drops |
| `lib/data/narrowing.json` | the narrowing rules, keyed by broad Flathub grant |
| `lib/data/excludes.json` | the built-in excludes, which stay unsandboxed |
| `lib/data/aliases.json` | package name to app ID, and so which Flathub entry applies |
| `lib/data/nix-overrides.json` | restrictions added to Flathub entries for the Nix packages |
<!-- security-core: end -->

### 3.7 Module guards

The NixOS and Home Manager modules choose which packages are wrapped and
refuse configurations that would weaken every sandbox.

Invariants: a setuid `bwrap` is refused (I4); an `extraBinds` entry
that names the whole host, the whole home (`~/`), the runtime directory or
one of a fixed list of its entries (instance data, the raw bus,
accessibility and Wayland sockets, other apps' data) is refused at
evaluation, which compares the text of the path; the launcher repeats the
check on the resolved path at start. Other sockets in the runtime
directory are not on the list: the report marks a bind of one with a
`NOTE`;
Spawn is wired only to a `flatpak-portal` without known escapes; a
package is unwrapped only for a reason recorded in the report.

<!-- security-core: core Module guards -->
| File | What it decides |
|---|---|
| `modules/common-options.nix` | the options and their defaults, the accepted permission syntax, and the bind and tool checks (`bindErrors`, `toolErrors`) |
| `modules/wrap.nix` | which packages are wrapped, the enforcement of the bind and tool checks for every path in, and the permission-change checks |
| `modules/nixos.nix` | the NixOS assertions (user namespaces, refused binds and tools, the Spawn portal version) and what is installed system-wide |
| `modules/home-manager.nix` | the same for Home Manager |
| `modules/cli.nix` | which CLI sandboxes are built, from their options |
| `modules/spawn.nix` | the Spawn wiring and the minimum safe `flatpak-portal` version |
| `modules/flatpak-shim.nix` | the shim installed ahead of any real `flatpak` and the real one it passes others to |
| `modules/audio-playback.nix` | what a client of the playback-only sound server may do (`apps.<name>.audio`): its `pipewire-pulse` rules and WirePlumber permissions |
<!-- security-core: end -->

### 3.8 Flathub database

The scraper that turns Flathub's signed repository summary into the
per-app grants of the Flathub layer and into the desktop and metainfo ID
index that the builder matches packages against
(`lib/mkprofile/flatnix_mkprofile/appid.py`). It runs when the database
is refreshed, not at build or launch time; what it writes is checked in
([§3.9](#39-generated-data-and-keys)).

Invariants: nothing is written unless the summary is signed by Flathub's
pinned key and is not older than the previous one; each app's entry
holds what its `metadata` key file declares and nothing wider (a negated
filesystem stays negated, a list splits as GLib splits it); an ID in the
index that two apps claim maps to neither.

<!-- security-core: core Flathub database -->
| File | What it decides |
|---|---|
| `db/scrape.py` | the signature check of the summary, the parsing of each app's `metadata` key file into its entry, and the desktop and metainfo ID index |
| `db/gvariant.py` | the decoding of the summary and its signature file, which carry every app's `metadata` key file |
| `db/default.nix` | which data files the builder gets, and the lookup helpers it exposes |
<!-- security-core: end -->

### 3.9 Generated data and keys

Core files that are not counted in [§2](#2-size). The JSON files are
written by `db/scrape.py` and change with every refresh of the database;
they are reviewed through the diff of the refresh pull request, which
lists every app whose grants change, and checked against `flatpak
remote-info` for a sample and for every changed app ([db/README.md](../db/README.md)).

<!-- security-core: uncounted -->
| File | What it decides |
|---|---|
| `db/flathub-permissions.json` | the Flathub layer of every app's grants |
| `db/desktop-id-index.json` | which Flathub app a desktop file, metainfo ID or program name belongs to, and so which entry's grants a package gets |
| `db/flathub.gpg` | the key a summary must be signed with |
<!-- security-core: end -->

## 4. Outside the core

Code files under the same directories that decide no access. Several are
still security-relevant and in the [audit
scope](security-audit-scope.md#3-in-scope); they are here because a bug in
them does not widen a sandbox by itself.

<!-- security-core: outside -->
| File | Why it is outside |
|---|---|
| `launcher/src/bin/flatnix.rs` | the `flatnix` command: reports and checks, and `flatnix run`, which evaluates, builds and starts a package through the builder and `flatnix-run` |
| `launcher/src/bin/flatnix-permissions-diff.rs` | prints permission changes; runs as root at activation, so it is in the audit scope, but it grants nothing |
| `launcher/src/bin/flatnix-profile-tool.rs` | a debugging aid and test tool |
| `launcher/src/cves.rs` | lists known vulnerabilities; runs vulnix and changes no sandbox |
| `launcher/src/dbus.rs` | a D-Bus client for the launcher's host calls; what it asks is decided in `run/portal.rs` |
| `launcher/src/doctor.rs` | host checks; reads only |
| `launcher/src/gvariant.rs` | a GVariant parser used by `dconf.rs`; which keys an app sees is decided there |
| `launcher/src/gvdb.rs` | a dconf database reader used by `dconf.rs` |
| `launcher/src/imperative.rs` | `flatnix run <installable>`; the sandbox it builds goes through the builder like any other |
| `launcher/src/inspect.rs` | `flatnix list` and `info` and the shim's answers to `flatpak list`, `info` and `ps`; reads only |
| `launcher/src/lib.rs` | the module list and the log output |
| `launcher/src/permdiff.rs` | the permission diff (see `flatnix-permissions-diff` above) |
| `launcher/src/permview.rs` | `flatnix permissions`: prints Nix lines for the user to paste |
| `launcher/src/unichar.rs` | a generated table of GLib's printable characters |
| `launcher/src/run/advice.rs` | messages after an app fails at start |
| `launcher/src/run/messages.rs` | text only: `flatnix-run`'s usage and help, the rendering of `--print-bwrap-args`, and the wording of some warnings and debug lines of a launch, from what the core already decided |
| `launcher/src/run/fallback_x11.rs` | warns when `fallback-x11` grants X11 because the launch environment names no Wayland socket; the grant itself follows Flatpak's rule in `run/mod.rs`, which passes it the result |
| `launcher/src/run/x11tcp.rs` | warns about X servers listening on TCP; never changes a grant |
| `launcher/src/run/audit.rs` | audit mode: reads the proxy's log; the proxy's rules are the same with or without it |
| `launcher/src/run/info.rs` | `--show-permissions` and `--file-access`: prints what a launch would apply |
| `launcher/src/run/notify.rs` | notifications of blocked actions, from the proxy's log |
| `launcher/src/run/notice.rs` | first-start and failed-start notices on the host; grants nothing |
| `lib/default.nix` | the library's entry point; passes options to `wrapPackage.nix` and `wrapCli.nix`. It also exports `strictContext`, the documented strict context (IPC, Wayland with fallback X11, DRI), as a plain value: nothing in flatnix applies it, but a configuration that passes it on grants what it lists |
| `lib/data/flatpak-proxy-rules.json` | Flatpak's fixed D-Bus proxy rules, which the app matrix compares its proxy logs with; neither the builder nor the launcher reads it |
| `lib/mkprofile/package.nix` | packaging of the builder |
| `lib/mkprofile/flatnix_mkprofile/__init__.py` | the version string |
| `lib/mkprofile/flatnix_mkprofile/cli.py` | subcommand dispatch, the profile checks for the tests, and the report, which flags grants but changes none |
| `lib/mkprofile/flatnix_mkprofile/fhs.py` | which program an FHS launcher runs inside its sandbox; grants nothing |
| `lib/mkprofile/flatnix_mkprofile/unichar.py` | a generated table of GLib's printable characters |
| `modules/deprecated-options.json` | renamed and removed options |
| `modules/deprecated-options.nix` | applies the renames |
| `modules/options-doc.nix` | renders the option documentation |
| `seccomp/default.nix` | package set glue |
| `seccomp/package.nix` | builds the generator |
| `seccomp/sanitizers.nix` | the generator under sanitizers, for tests |
| `db/update.sh` | the refresh driver: it replaces the checked-in files only when `scrape.py` and the requested checks succeed; the signature check and the parsing are in `scrape.py` |
| `db/changes.py` | the list of changed apps for the refresh pull request; reads only |
| `db/check_aliases.py` | checks `lib/data/aliases.json` against Flathub and nixpkgs; reads only |
| `db/flathub-permissions.meta.json` | when and from which summary the database was generated; the builder reads only its date, for the age warning |
| `db/flathub-runtimes.json` | the runtimes' own metadata; neither the builder nor the launcher reads it |
<!-- security-core: end -->

## 5. Limits of this list

- **Files, not functions.** A file is listed whole when any part of it
  decides access. `modules/common-options.nix` holds the bind and tool
  checks next to about two thousand lines of option declarations and
  descriptions, and `lib/mkprofile/flatnix_mkprofile/wrap.py` holds the
  permission merge next to report text and file rewriting. The sizes
  above overstate the code that decides access in those files, and the
  file list does not say which functions matter.
- **Judgement, not proof.** Which files decide access is a reading of the
  code by its author, not the result of a tool. The check catches a new
  file that nobody classified; it does not catch a file listed as outside
  that starts to decide access later, or a core function moved into a
  file outside.
- **Only five directories are watched.** The check covers
  `launcher/src/`, `lib/`, `modules/`, `seccomp/` and `db/`. Build and
  packaging files elsewhere also shape the sandbox and are not listed:
  `launcher/package.nix` and the features in `launcher/Cargo.toml` (the
  `probe-hook` feature makes the launcher honour `FLATNIX_PROBE`; only
  the test build enables it), `zypak/` (the helper that runs Chromium's
  sandbox inside the app's, and its patches) and the wiring in
  `flake.nix`.
- **Dependencies are not counted.** `bwrap`, `xdg-dbus-proxy`,
  `libseccomp`, the Rust crates and Python's standard library are trusted
  as well and are much larger than flatnix.
- **A line count is a rough measure** of review effort. It says nothing
  about how hard a file is to get right.

## 6. Shrinking the core

A smaller core is easier to review. The core shrinks by moving code that
decides nothing out of core files, by deleting dead code, and by
removing duplicates, each step without changing what a sandbox gets.

### 6.1 How a step is checked

A step that is meant to change no sandbox is checked in three ways:

- the launcher's unit and integration tests, unchanged except where a
  test named a function that moved;
- `just compare-bwrap-args`, which builds `flatnix-run` from the base
  branch and from the working tree and runs both over the same set of
  profiles in a throwaway home and runtime directory
  ([`scripts/compare-bwrap-args.py`](../scripts/compare-bwrap-args.py)).
  The profiles are derived from the examples in `docs/examples/`: GUI
  apps with few and with many grants, the X11 policies, private
  network, ephemeral runs, file forwarding, Flatpak override files, an
  app ID shared with an installed Flatpak, and CLI sandboxes. For each,
  the dry-run output (`--print-bwrap-args=json --with-proxy`: the `bwrap`
  and proxy argv, the environment, the Landlock plan and the network
  helper), `--show-permissions`, `--file-access`, the refusals and the
  messages on stderr must be the same byte for byte. Its own tests run
  with `just unit`;
- the VM tests of the parts that moved.

The comparison is against the base branch, not against stored files:
the arguments name store paths, the user's IDs and host files that
differ from one machine to the next, so a stored copy would either be
rewritten on every machine or hide those parts. The comparison sees
only what it runs: a code path that no case reaches is not checked by
it. Both builds run on the same kernel, so some paths depend on the
machine: on a kernel without Landlock ABI 6 (Linux 6.12) the launcher
refuses `x11 = "deny"` with the host network, and that case then
compares the two refusals instead of the two launches. A path that
needs a listener on the host, such as the warning about an X server on
a TCP port, runs only where one exists.

### 6.2 Done

The first step moved about 250 lines of code out of the core, which was
about 38,100 lines before and is about 37,900 after:

- `flatnix-run`'s usage and help text and the rendering of
  `--print-bwrap-args` moved from `bin/flatnix-run.rs` to
  `run/messages.rs`;
- the wording of the warning about an app ID shared with an installed
  Flatpak, the list in the warning about Flatpak override grants, the
  debug line of the executed command (written twice before) and the
  warning after the D-Bus proxy died moved from `run/mod.rs` and
  `run/supervise.rs` to `run/messages.rs`;
- the warnings about `fallback-x11` and about X servers listening on
  TCP moved from `run/mod.rs` into `run/fallback_x11.rs` and
  `run/x11tcp.rs`, which already held the rest of those checks;
  `run/mod.rs` passes them the grants it decided;
- the shim's `flatpak ps` moved from `shim.rs` to `inspect.rs`, next to
  its `flatpak list` and `info`;
- three functions that only tests called left the core:
  `Context::needs_session_bus_proxy` and `validate_usb_query`
  (`context/mod.rs`), and `check_origin` (`shim.rs`), which now lives in
  the shim's tests. What the launch path decides is unchanged:
  `check_launch` still decides which app a desktop entry may start.

### 6.3 Candidates

Each of these is a possible next step, not a plan with a date.

- **Text in the CLI sandbox.** `run/cli.rs` builds the notices about
  `protectHostExecuted` paths below the project root and the notices
  after a session (`notice_below`, `SessionWatch::notices`, `shown`):
  roughly a hundred lines that decide nothing. They read the watch's
  private state, so moving them needs a small interface first.
- **`flatpak kill` in the shim.** `shim.rs` lists running instances and
  kills the verified ones for `flatpak kill`. It grants nothing, but it
  decides which of the user's processes get a signal, so moving it out
  needs its own argument.
- **Debug lines and advice facts in `run/mod.rs`.** `prepare_full`
  builds many debug lines and the facts for the advice after a failed
  start. Each is small; together they are on the order of a hundred
  lines.
- **A profile chosen outside the core.** `run/info.rs`, listed outside
  the core, holds `find_profile`, which picks the profile that
  `flatnix-run --ephemeral <appId>` launches (only a file in the store
  is accepted). That decision belongs in the core; moving it there would
  make the core slightly larger and the list more accurate.
- **Separate the plan from the work in the launcher.** `run/mod.rs` and
  the files it calls both compute the `bwrap` arguments and do the I/O
  around them. A pure function from profile and host facts to a list of
  mounts and arguments would be the part to review, with golden tests;
  the I/O around it would check less.
- **One check over every mount.** The optional features (host theming,
  the Qt plugins, the FHS root, the store links, the CLI binds) each add
  read-only binds. If each returned a list that one common validator
  checks against the reserved paths and the invariants, the features
  could leave the core and only the validator would stay.
- **Move the guards out of large files.** The bind and tool checks of
  `modules/common-options.nix` and the guard parts of `modules/wrap.nix`
  could live in one small file, and the permission merge and host-escape
  filter of `wrap.py` in a module of their own, so that the core is
  listed by those files instead of the large ones.
- **Re-check at launch what the builder decides.** The launcher already
  refuses some profile entries on its own (filesystem grants of refused
  runtime directories, an app ID below a host-escape bus name). If it
  also refused every host-escape grant and reserved path itself, much of
  the builder's grant handling would be defence in depth rather than the
  only barrier, at the cost of keeping two copies of those rules in
  step.
