# The security-critical core

This page lists the code that decides what a sandboxed app can reach. It says
what each file decides, which invariants it must keep and how large it is. A
bug in these files can widen a sandbox. A bug in the other files of the same
directories can break an app, mislead a report or crash a tool. By itself it
should not give an app more access. Some build and packaging files outside
these directories shape the sandbox too. [§5](#5-limits-of-this-list) names
them.

The list is for reviewers and auditors. The
[audit scope](security-audit-scope.md#3-in-scope) is wider. It also covers
security-relevant code that decides no access, such as the permission diff
that runs as root.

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
- `just hygiene` checks the list. CI runs it on every pull request, also
  when only documentation changed.

The check fails in these cases:

- A file under `launcher/src/`, `lib/`, `modules/`, `seccomp/` or `db/` is
  in neither [the core](#3-the-core) nor
  [outside the core](#4-outside-the-core). Every file counts, whatever its
  extension, except Markdown, dotfiles such as `.gitignore`, licence texts
  and tests.
- A listed file does not exist, or is listed twice.
- The table of files [outside the core](#4-outside-the-core) or of
  [generated data](#39-generated-data-and-keys) has more or fewer files than
  it says. A file that moves there from a core table changes that number.
- A size in [§2](#2-size) is more than about a quarter off the measured one.

So for a new file under those directories you decide whether it is core and
add one line saying why. If it goes into one of those two tables, correct the
number there as well.

Tests are not listed. A test is a file under a `tests` or `fuzz` directory,
or one of the launcher's test modules next to the code (`*_tests.rs`,
`tests.rs`, `tests_*.rs`). Don't give these names to a file that is not a
test, or it leaves the list without a decision.

A line of code here is a line that is neither blank nor only a comment. Rust
`#[cfg(test)]` items and Python docstrings are not counted. Every line of a
string literal counts, so the option descriptions in the modules count as code.
The curated data files count their non-blank lines. The generated Flathub data
and the pinned signing key ([§3.9](#39-generated-data-and-keys)) are in the
core. They are data refreshed from Flathub, so they are not in the sizes.

## 2. Size

These are the sizes when this was written. `just security-core` prints the
current numbers.

<!-- security-core: sizes -->
| Area | Lines of code |
|---|---|
| Launcher | about 18,800 |
| D-Bus proxy | about 1,800 |
| Spawn and shim | about 4,800 |
| Seccomp | about 900 |
| Builder | about 11,300 |
| Curated data | about 1,100 |
| Module guards | about 5,200 |
| Flathub database | about 1,100 |
| **Total** | about 45,300 |
<!-- security-core: end -->

That is about three quarters of the code under `launcher/src/`, `lib/`,
`modules/`, `seccomp/` and `db/`, without tests and generated data. There are
two reasons for the size. flatnix ports Flatpak's permission model twice,
once for the builder (Python) and once for the launcher (Rust). And whole
files are counted even where only some of their functions decide access
([§5](#5-limits-of-this-list)).

## 3. The core

The invariants named below are defined in [architecture.md
§1](architecture.md#1-goal-and-threat-model) (I1 to I8), [spawn.md
§9.2](spawn.md#92-goals-and-invariants) (I9 to I14) and [cli-sandbox.md
§4.5](cli-sandbox.md#45-invariants) (C1 to C5).

### 3.1 Launcher

The launcher builds the `bwrap` command line from a profile: every mount,
socket, device, environment variable and namespace an app gets.

Invariants: I1 to I7 and C1 to C5. Two more apply:

- Host-side code must not follow a symbolic link the app could have planted
  in its data directory, in `persist=` directories or in
  `$XDG_RUNTIME_DIR/app`.
- An error while assembling the sandbox ends the launch. It never drops a
  restriction.

<!-- security-core: core Launcher -->
| File | What it decides |
|---|---|
| `launcher/src/bin/flatnix-run.rs` | the command line of `flatnix-run`: which profile is launched and with which run-time options |
| `launcher/src/run/mod.rs` | the whole `bwrap` argv in Flatpak's order: filesystem, devices, sockets, namespaces, the seccomp filter, `/.flatpak-info`, and the abort on any failed step |
| `launcher/src/run/base.rs` | what a launch and a sub-sandbox have in common: `/etc`, `/sys`, the devices, the host's GPU drivers and ALSA files, the files of the instance |
| `launcher/src/run/bwrap.rs` | how arguments, fds and data files reach `bwrap` (sealed memfds, never host files for `/.flatpak-info`) |
| `launcher/src/run/exports.rs` | the filesystem grants as mounts, the reserved paths (`/nix`, `/usr` and others) and the export guard against paths at, under or above them |
| `launcher/src/run/linktrust.rs` | which links on granted paths are followed: what this launch can write, and other sandboxes' data by every path that shows it |
| `launcher/src/run/env.rs` | the environment allowlist (I7) |
| `launcher/src/run/sockets.rs` | the PulseAudio, CUPS, SSH agent, GPG agent and PC/SC sockets, each only when granted |
| `launcher/src/run/wayland.rs` | the Wayland socket and its security context |
| `launcher/src/run/x11.rs` | the X11 socket and the filtered `Xauthority` file |
| `launcher/src/run/netns.rs` | per-app network control (`options.network`) |
| `launcher/src/run/landlock.rs` | the Landlock IPC scoping applied before `bwrap` runs |
| `launcher/src/run/instance.rs` | instance IDs, the `.ref` lock (I6) and the per-app runtime directories |
| `launcher/src/run/monitor.rs` | the sandbox's copy of `/etc/resolv.conf` without flatpak-session-helper, written by the supervising launcher |
| `launcher/src/run/supervise.rs` | `bwrap` in its own process group, signal forwarding and the end of the sandbox |
| `launcher/src/run/host.rs` | which host store paths (drivers, fonts, icon and font farms) are mounted in addition to the closure (I5) |
| `launcher/src/run/fonts.rs` | which host font directories (the system's at `/run/host/fonts`, the user's Nix profiles' `share/fonts`) are mounted read-only (I5) |
| `launcher/src/run/etcfiles.rs` | read-only binds below `/etc` in CLI sandboxes: which files, and that only root can change them |
| `launcher/src/run/mountpoints.rs` | the mount points in the private home and in other writable host directories: which files the launcher creates, and which of them it removes later |
| `launcher/src/run/places.rs` | which mounts lie in a host directory, and that each is what the launcher opened before the app runs |
| `launcher/src/run/gate.rs` | that `bwrap` starts no app before the launcher has compared the mounts (`places.rs`) and connected the network (`netns.rs`) |
| `launcher/src/run/storelinks.rs` | read-only binds of host paths whose symbolic links lead into the store |
| `launcher/src/run/fhs.rs` | the root of a `buildFHSEnv` package, without the host directories its own script would bind |
| `launcher/src/run/cli.rs` | a CLI sandbox's project root (C1), private home (C3), read-only paths (C4) and user binds |
| `launcher/src/run/nixdaemon.rs` | the Nix daemon a CLI sandbox gets with `allowNixDaemon`, and its untrusted proxy |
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

These files hold the rules `xdg-dbus-proxy` enforces on the session, system
and accessibility buses. They also make the launcher's own D-Bus calls on an
app's behalf.

Invariants: I1 and I2. An app talks only to the names its profile grants and to
Flatpak's default ones. An app ID that only the package chose is refused at
launch when another program owns a name below it. The same happens when the bus
would start one for it.

<!-- security-core: core D-Bus proxy -->
| File | What it decides |
|---|---|
| `launcher/src/run/proxy.rs` | the proxy's arguments: Flatpak's default rules, the profile's `talk`, `own`, `see` and `call` rules, and the proxy's own `bwrap` |
| `launcher/src/run/portal.rs` | the document portal mount, file forwarding, the files of flatpak-session-helper, the USB portal check, the accessibility bus address and the transient systemd unit |
| `launcher/src/run/busconf.rs` | the session bus's service directories, used to refuse owning a name the bus would start another program for |
<!-- security-core: end -->

### 3.3 Spawn and shim

Spawn turns a sandboxed app's request into a sub-sandbox. The `flatpak`
shim turns command lines that portals write for an app into a launch of
that app's own profile.

Invariants: I9 to I14. A command line written by or for an app starts only
that app's own profile through `flatnix-run`, never another program on the
host.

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
| `launcher/src/run/covered.rs` | which paths a sub-instance leaves out because the caller's settings cover them |
| `launcher/src/run/relaunch.rs` | a relaunch of the caller's own profile with the request's modifiers |
| `launcher/src/shim.rs` | which `flatpak` command lines the shim runs, for which app, and what it passes to the real `flatpak` |
| `launcher/src/deferred.rs` | which profile the shim runs for an app that a launcher sandboxes at its first start |
| `launcher/src/gshell.rs` | how an `Exec` line is split into words, byte for byte as GLib does |
| `launcher/src/bin/flatpak-shim.rs` | the entry point of the shim |
| `modules/app-index.nix` | the app index the shim looks app IDs up in |
| `modules/app-index.py` | which profiles enter the index: in the store, matching their file name, no ID claimed twice |
<!-- security-core: end -->

### 3.4 Seccomp

Invariant: I4. Every sandbox loads a filter that is generated from Flatpak's
rules and pinned by golden files ([seccomp/README.md](../seccomp/README.md)).

<!-- security-core: core Seccomp -->
| File | What it decides |
|---|---|
| `seccomp/src/flatnix-seccomp-gen.c` | the system calls each filter blocks, ported from Flatpak's `setup_seccomp` |
| `seccomp/src/flatpak-syscalls-private.h` | system call numbers missing from older headers (a verbatim copy of Flatpak's) |
| `seccomp/filters.nix` | which filter variants are built, for which architectures and options |
<!-- security-core: end -->

### 3.5 Builder

The builder decides for each package whether it is sandboxed, which app ID
it gets and which permissions its profile holds. It also decides what the
exported desktop files, D-Bus services and units may run on the host.

Invariants: I8, and these:

- A fixed list of grants that run code on the host is never taken from the
  Flathub layer. Others are applied as Flathub declares them: `host`,
  `host-root` and write grants to locations a particular program loads code
  from ([security-tradeoffs.md
  4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
- Narrowing only removes access.
- A package can't pick an app ID that another app's grants belong to, beyond
  the rules in [What a package can
  claim](flatpak-comparison.md#what-a-package-can-claim).
- An exported file starts nothing on the host except the app's own wrapper.

<!-- security-core: core Builder -->
| File | What it decides |
|---|---|
| `lib/mkprofile/flatnix_mkprofile/context.py` | the permission model at build time, layer merging, and the host-escape grant filter |
| `lib/mkprofile/flatnix_mkprofile/wrap.py` | classification, the merge of the Flathub entry with the user's options, and the profile and wrapper written per app |
| `lib/mkprofile/flatnix_mkprofile/appid.py` | the app ID of each group, and so which Flathub entry its grants come from |
| `lib/mkprofile/flatnix_mkprofile/narrowing.py` | which broad Flathub grants `strictness = "narrowed"` replaces (off by default) |
| `lib/mkprofile/flatnix_mkprofile/exports.py` | the export rules for desktop files, D-Bus services, units and other launch points |
| `lib/mkprofile/flatnix_mkprofile/keyfile.py` | how the exported key files are read and rewritten |
| `lib/mkprofile/flatnix_mkprofile/untrusted.py` | how files, file names and strings from a package are read, resolved and printed, whatever bytes they hold |
| `lib/mkprofile/flatnix_mkprofile/store.py` | which store path a file, a text or a link belongs to, and whether a link leaves the store |
| `lib/mkprofile/flatnix_mkprofile/units.py` | what systemd runs from a unit file, and which directives and commands the unit of a sandboxed app keeps |
| `lib/mkprofile/flatnix_mkprofile/fhsmode.py` | which groups run in an FHS root, the root, loaders and launcher scripts their profile names, and whether a declared X11 stays |
| `lib/mkprofile/flatnix_mkprofile/component.py` | desktop-component detection, which leaves a package unsandboxed |
| `lib/mkprofile/flatnix_mkprofile/engine.py` | Chromium, Electron and Gecko detection, which sets the Chromium sandbox handling |
| `lib/mkprofile/flatnix_mkprofile/wrapcli.py` | a CLI sandbox's profile and the build-time refusal of its binds |
| `lib/wrapPackage.nix` | the attribute signals read before the build (`flatnixSkip`, Home Manager paths) and the builder's inputs |
| `lib/app-options.nix` | how the entries of `apps.<name>` that apply to one package are merged before the build |
| `lib/unknown-names.nix` | which option names the Nix library refuses, so that a misspelled restriction is not lost |
| `lib/wrapCli.nix` | a CLI sandbox's options turned into the builder's input |
| `lib/imperative-run.nix` | the sandbox of `flatnix run <installable>`: its settings and app ID, and the `bwrap` and `xdg-dbus-proxy` it uses |
| `lib/cli-host-executed.nix` | the default `protectHostExecuted` paths |
<!-- security-core: end -->

### 3.6 Curated data

These are data tables the builder reads. Each is keyed by generic signals or
by Flathub grant. They are part of the source, and the unit tests validate
them.

<!-- security-core: core Curated data -->
| File | What it decides |
|---|---|
| `lib/data/escape-bus-names.json` | the bus names whose grants the host-escape filter drops |
| `lib/data/shared-lists.json` | the lists that the builder, the launcher and the modules decide by: refused names and directories, bind sources and destinations, broad filesystems, accepted finish-args |
| `lib/data/host-exec-locations.json` | the writable locations whose grants the host-escape filter drops, or keeps with a `NOTE` |
| `lib/data/narrowing.json` | the narrowing rules, keyed by broad Flathub grant |
| `lib/data/excludes.json` | the built-in excludes, which stay unsandboxed |
| `lib/data/aliases.json` | package name to app ID, and so which Flathub entry applies |
| `lib/data/nix-overrides.json` | changes to Flathub entries for the Nix packages |
<!-- security-core: end -->

### 3.7 Module guards

The NixOS and Home Manager modules choose which packages are wrapped and
refuse configurations that would weaken every sandbox.

Invariants:

- A setuid `bwrap` is refused (I4).
- An `extraBinds` entry is refused at evaluation when its path names the whole
  host, the whole home, the runtime directory or a secret from a fixed list.
  The launcher repeats the check on the resolved path at start. Other
  sockets in the runtime directory are allowed, and the report marks them with
  a `NOTE`.
- Spawn is wired only to a `flatpak-portal` without known escapes.
- A package is unwrapped only for a reason recorded in the report.

<!-- security-core: core Module guards -->
| File | What it decides |
|---|---|
| `modules/common-options.nix` | the options and their defaults, the accepted permission syntax, and the bind and tool checks (`bindErrors`, `toolErrors`) |
| `modules/wrap.nix` | which packages are wrapped, and the enforcement of the bind and tool checks for every path in |
| `modules/updates.nix` | the permission-change checks and the age of the database |
| `modules/nixos.nix` | the NixOS assertions (user namespaces, refused binds and tools, the Spawn portal version) and what is installed system-wide |
| `modules/home-manager.nix` | the same for Home Manager |
| `modules/cli.nix` | which CLI sandboxes are built, from their options |
| `modules/spawn.nix` | the Spawn wiring and the minimum safe `flatpak-portal` version |
| `modules/flatpak-shim.nix` | the shim installed ahead of any real `flatpak` and the real one it passes others to |
| `modules/audio-playback.nix` | what a client of the playback-only sound server may do (`apps.<name>.audio`): its `pipewire-pulse` rules and WirePlumber permissions |
<!-- security-core: end -->

### 3.8 Flathub database

The scraper reads Flathub's signed repository summary. It writes the per-app
grants of the Flathub layer, and the index of desktop and metainfo IDs that
the builder matches packages against
(`lib/mkprofile/flatnix_mkprofile/appid.py`). It runs when the database is
refreshed, not at build or launch time. Its output is checked in
([§3.9](#39-generated-data-and-keys)).

Invariants:

- Nothing is written unless the summary is signed by Flathub's pinned key
  and is not older than the previous one.
- Each app's entry holds what its `metadata` key file declares and nothing
  wider. A negated filesystem stays negated, and a list splits as GLib
  splits it.
- An ID in the index that two apps claim maps to neither.

<!-- security-core: core Flathub database -->
| File | What it decides |
|---|---|
| `db/scrape.py` | the signature check of the summary, the parsing of each app's `metadata` key file into its entry, and the desktop and metainfo ID index |
| `db/gvariant.py` | the decoding of the summary and its signature file, which carry every app's `metadata` key file |
| `db/default.nix` | which data files the builder gets, and the lookup helpers it exposes |
<!-- security-core: end -->

### 3.9 Generated data and keys

These core files are not counted in [§2](#2-size). `db/scrape.py` writes the
JSON files, and they change with every refresh of the database. They are
reviewed through the refresh pull request, which lists every app whose grants
change. A sample and every changed app are also checked against `flatpak
remote-info` ([db/README.md](../db/README.md)).

<!-- security-core: uncounted -->
This table lists 3 files.

| File | What it decides |
|---|---|
| `db/flathub-permissions.json` | the Flathub layer of every app's grants |
| `db/desktop-id-index.json` | which Flathub app a desktop file, metainfo ID or program name belongs to, and so which entry's grants a package gets |
| `db/flathub.gpg` | the key a summary must be signed with |
<!-- security-core: end -->

### 3.10 The check of a finished wrapper

`flatnix-build-check` (`lib/buildcheck/`) runs at the end of every wrapper's
build. It shares no code with the builder. It decides no access, so it is
listed in [§4](#4-outside-the-core).

It checks this statement:

> Each way to start something that is listed below starts `flatnix-run` with a
> profile that this build wrote. Or the report lists it as unsandboxed. Or the
> check reports it. Each link in the wrapper ends in the wrapper, in a store
> path that one of its profiles allows, or in a package on the report's list.
> Or the check reports it.

It looks at these ways to start something:

- programs in `bin/`, `sbin/` and `libexec/`
- `Exec` and `TryExec` in desktop entries, their actions, autostart entries,
  D-Bus services and any other text file in `etc/` and `share/` that has them
- systemd units and drop-ins, for users and for the system, and systemd's
  generators and its sleep and shutdown hooks
- native messaging hosts of browsers
- udev rules with `RUN`, `PROGRAM` or `IMPORT{program}`
- lists of default applications, which may name only the wrapper's own entries
- packages that a profile installs along with this one

A file that it cannot parse is a finding too. So is a launch file over 16 MiB.
The check still looks at all other files. Two things are allowed besides
the statement. A unit may run the host's `kill`, `true` or `false`. A
`TryExec` may name a program without a path, because nothing runs it.

It assumes:

- **The launcher and the profile are right.** The check does not read what a
  profile grants or what `flatnix-run` does with it.
- **The builder's manifest is what the report shows.** Both come from the same
  code. The lists are `unwrappedBins`, `unwrappedMembers`, `systemUnits`,
  `udevRules` and the groups with `passthrough` in `report.json`. The check does
  not ask whether a package, a unit or a rule belongs on them.
- **It splits lines as the real readers do.** The rules were written after
  systemd, GLib, libdbus and KDE. No test compares them with those programs.
- **Nothing else starts a program.** It does not look at polkit actions,
  `tmpfiles.d`, plugins that a host program loads, or `share/doc`,
  `share/icons`, `share/man` and similar data. It does not follow a bus name
  or a unit name to another package.
- **The wrapper is all there is.** It does not see the original package next
  to the wrapper in the same profile. CLI sandboxes (`lib/wrapCli.nix`) are
  not checked.

A finding is a warning in the build log for now. `buildCheckFindings` in
`lib/wrapPackage.nix` turns it into a build error.

If the check itself ends early, the build log says `the check ended early`. This
happens when the system runs out of memory, for example. The check also ends
after ten minutes of CPU time. The build goes on as long as findings are
warnings.

## 4. Outside the core

These files are under the same directories and decide no access. Several are
still security-relevant and in the [audit
scope](security-audit-scope.md#3-in-scope). They are listed here because a
bug in them does not widen a sandbox by itself.

<!-- security-core: outside -->
This table lists 47 files.

| File | Why it is outside |
|---|---|
| `launcher/src/bin/flatnix.rs` | the `flatnix` command: reports and checks. `flatnix run` evaluates, builds and starts a package through the builder and `flatnix-run`. |
| `launcher/src/bin/flatnix-permissions-diff.rs` | prints permission changes and grants nothing. It runs as root at activation, so it is in the audit scope. |
| `launcher/src/bin/flatnix-profile-tool.rs` | a debugging aid and test tool |
| `launcher/src/cves.rs` | runs vulnix to list known vulnerabilities and changes no sandbox |
| `launcher/src/dbus.rs` | a D-Bus client for the launcher's host calls. What it asks is decided in `run/portal.rs`. |
| `launcher/src/doctor.rs` | host checks, reads only |
| `launcher/src/gvariant.rs` | a GVariant parser used by `dconf.rs`, which decides which keys an app sees |
| `launcher/src/gvdb.rs` | a dconf database reader used by `dconf.rs` |
| `launcher/src/imperative.rs` | `flatnix run <installable>`. The sandbox it builds goes through the builder like any other. |
| `launcher/src/inspect.rs` | `flatnix list` and `info` and the shim's answers to `flatpak list`, `info` and `ps`, reads only |
| `launcher/src/lib.rs` | the module list and the log output |
| `launcher/src/permdiff.rs` | the permission diff (see `flatnix-permissions-diff` above) |
| `launcher/src/permview.rs` | `flatnix permissions`: prints Nix lines for the user to paste |
| `launcher/src/unichar.rs` | a generated table of GLib's printable characters |
| `launcher/src/run/advice.rs` | messages after an app fails at start |
| `launcher/src/run/messages.rs` | text only, from what the core already decided: `flatnix-run`'s usage and help, the rendering of `--print-bwrap-args`, and the wording of some warnings and debug lines |
| `launcher/src/run/fallback_x11.rs` | warns when `fallback-x11` grants X11 because the launch environment names no Wayland socket. The grant itself follows Flatpak's rule in `run/mod.rs`, which passes it the result. |
| `launcher/src/run/x11tcp.rs` | warns about X servers listening on TCP, never changes a grant |
| `launcher/src/run/audit.rs` | audit mode: reads the proxy's log. The proxy's rules are the same with or without it. |
| `launcher/src/run/info.rs` | `--show-permissions` and `--file-access`: prints what a launch would apply |
| `launcher/src/run/notify.rs` | notifications of blocked actions, from the proxy's log |
| `launcher/src/run/notice.rs` | first-start, failed-start and lost-files notices on the host, grants nothing |
| `launcher/src/run/userdirs.rs` | finds the user directories that an app may write to and does not get, for messages only |
| `lib/default.nix` | the library's entry point, passes options to `wrapPackage.nix` and `wrapCli.nix`. It also exports `strictContext`, the documented strict context (IPC, Wayland with fallback X11, DRI), as a plain value. Nothing in flatnix applies it, but a configuration that passes it on grants what it lists. |
| `lib/buildcheck/flatnix_build_check.py` | checks a finished wrapper ([§3.10](#310-the-check-of-a-finished-wrapper)). It reports and changes nothing. |
| `lib/buildcheck/checked-wrap.sh` | runs that check after the builder. If the check itself fails, the build goes on with a warning. |
| `lib/buildcheck/package.nix` | packaging of that check and the script |
| `lib/data/flatpak-proxy-rules.json` | Flatpak's fixed D-Bus proxy rules, which the app matrix compares its proxy logs with. Neither the builder nor the launcher reads it. |
| `lib/mkprofile/package.nix` | packaging of the builder |
| `lib/mkprofile/flatnix_mkprofile/__init__.py` | the version string |
| `lib/mkprofile/flatnix_mkprofile/cli.py` | subcommand dispatch, the profile checks for the tests, and the report, which flags grants but changes none |
| `lib/mkprofile/flatnix_mkprofile/fhs.py` | which program an FHS launcher runs inside its sandbox, grants nothing |
| `lib/mkprofile/flatnix_mkprofile/scripts.py` | which scripts start another tool's bubblewrap or only the URL opener. The report and one warning name them, no grant depends on it. |
| `lib/mkprofile/flatnix_mkprofile/unichar.py` | a generated table of GLib's printable characters |
| `modules/deprecated-options.json` | renamed and removed options |
| `modules/deprecated-options.nix` | applies the renames |
| `modules/options-doc.nix` | renders the option documentation |
| `modules/findings.nix` | what the package lists say about a configuration, such as programs that run unsandboxed and settings that apply to nothing. Also the list of apps that a launcher sandboxes at its first start, which `launcher/src/deferred.rs` checks again. |
| `modules/diagnostics.nix` | the warnings and assertions that both modules have in common, from what `findings.nix` finds. `wrap.nix` itself makes no wrapper with a refused bind or tool. |
| `seccomp/default.nix` | package set glue |
| `seccomp/package.nix` | builds the generator |
| `seccomp/sanitizers.nix` | the generator under sanitizers, for tests |
| `db/update.sh` | the refresh driver. It replaces the checked-in files only when `scrape.py` and the requested checks succeed. The signature check and the parsing are in `scrape.py`. |
| `db/changes.py` | the list of changed apps for the refresh pull request, reads only |
| `db/check_aliases.py` | checks `lib/data/aliases.json` against Flathub and nixpkgs, reads only |
| `db/flathub-permissions.meta.json` | when and from which summary the database was generated. The builder reads only its date, for the age warning. |
| `db/flathub-runtimes.json` | the runtimes' own metadata. Neither the builder nor the launcher reads it. |
<!-- security-core: end -->

## 5. Limits of this list

- **Whole files are listed.** A file is in the core when any part of it
  decides access, so the sizes above overstate the code to review.
  `modules/common-options.nix` holds the bind and tool checks next to about
  two thousand lines of option declarations and descriptions.
  `lib/mkprofile/flatnix_mkprofile/wrap.py` holds the permission merge next
  to report text and file rewriting. The list does not say which functions
  matter.
- **The author chose the files by reading the code.** No tool derives the
  list. The check catches a new file that nobody classified. It does not
  catch an outside file that starts to decide access later, or a core
  function moved into an outside file.
- **Only five directories are watched**: `launcher/src/`, `lib/`,
  `modules/`, `seccomp/` and `db/`. These build and packaging files also
  shape the sandbox and are not listed:
  - `launcher/package.nix` and the features in `launcher/Cargo.toml`. The
    `probe-hook` feature makes the launcher honour `FLATNIX_PROBE`, and only
    the test build enables it.
  - `zypak/`, the helper that runs Chromium's sandbox inside the app's, and
    its patches
  - the wiring in `flake.nix`
- **Dependencies are not counted.** `bwrap`, `xdg-dbus-proxy`,
  `libseccomp`, the Rust crates and Python's standard library are trusted
  as well and are much larger than flatnix.
- **A line count is a rough measure** of review effort. It does not show
  how hard a file is to get right.

## 6. Shrinking the core

A smaller core is easier to review. It shrinks when code that decides nothing
moves out of core files, and when dead code and duplicates go. No step may
change what a sandbox gets.

### 6.1 How a step is checked

Three things check a step that should change no sandbox:

- The launcher's unit and integration tests. They stay unchanged except
  where a test named a function that moved.
- `just compare-bwrap-args`
  ([`scripts/compare-bwrap-args.py`](../scripts/compare-bwrap-args.py)). It
  builds `flatnix-run` from the base branch and from the working tree. It runs
  both over the same profiles in a throwaway home and runtime directory. Its
  own tests run with `just unit`.
- The VM tests of the parts that moved.

The profiles for the comparison come from the examples in `docs/examples/`.
They cover GUI apps with few and with many grants, CLI sandboxes, the X11
policies, private network and ephemeral runs. They also cover file forwarding,
persistent directories and the binds and the Nix daemon of a CLI sandbox.
Others have Flatpak override files or share the app ID of an installed Flatpak.
A small session bus in the script answers for the document portal and
flatpak-session-helper.
For each profile these outputs must be the same byte for byte:

- the dry run (`--print-bwrap-args=json --with-proxy`), which has the `bwrap`
  and proxy argv, the environment, the Landlock plan and the network helper
- `--show-permissions` and `--file-access`
- the refusals and the messages on stderr

The comparison uses the base branch because the arguments name store paths,
the user's IDs and host files, which differ between machines. A stored copy
would not match on another machine.

A case names something that only its part of the launcher prints. If the output
lacks it, the case counts as broken and the comparison fails. So does a case
that should be refused and starts, or the other way round.

It has limits. A code path that no case reaches is not checked. Both builds run
on the same kernel, so some paths depend on the machine. On a kernel without
Landlock ABI 6 (Linux 6.12) the launcher refuses `x11 = "deny"` with the host
network. That case then compares two refusals instead of two launches. A few
cases are broken on a machine that cannot show them. A bind in `/etc` needs a
`/` that belongs to root, which a user namespace does not have. The Nix daemon
needs its socket on the host. Some paths need a listener on the host, such as
the warning about an X server on a TCP port. They run only where one exists.

A step in `modules/` that should change no message is checked with
[`scripts/module-messages`](../scripts/module-messages). It prints every warning
and failed assertion of the evaluation checks, for a `diff` with the base.

### 6.2 Done

The first step moved about 250 lines of code out of the core, from about
38,100 to about 37,900 lines:

- `flatnix-run`'s usage and help text and the rendering of
  `--print-bwrap-args` moved from `bin/flatnix-run.rs` to
  `run/messages.rs`.
- Some message texts moved from `run/mod.rs` and `run/supervise.rs` to
  `run/messages.rs`: the warnings about an app ID shared with an installed
  Flatpak and after the D-Bus proxy died. The list in the warning about Flatpak
  override grants and the debug line of the executed command moved too.
- The warnings about `fallback-x11` and about X servers listening on TCP moved
  from `run/mod.rs` into `run/fallback_x11.rs` and `run/x11tcp.rs`. The rest of
  those checks was already there. `run/mod.rs` passes them the grants it
  decided.
- The shim's `flatpak ps` moved from `shim.rs` to `inspect.rs`, next to its
  `flatpak list` and `info`.
- Three functions that only tests called left the core:
  `Context::needs_session_bus_proxy` and `validate_usb_query`
  (`context/mod.rs`), and `check_origin` (`shim.rs`), which is now in the
  shim's tests. `check_launch` still decides which app a desktop entry may
  start.

### 6.3 Candidates

These are possible next steps without a date.

- **Text in the CLI sandbox.** `run/cli.rs` builds the notices about
  `protectHostExecuted` paths below the project root and the notices after a
  session (`notice_below`, `SessionWatch::notices`, `shown`). That is roughly
  a hundred lines that decide nothing. They read the watch's private state,
  so moving them needs a small interface first.
- **`flatpak kill` in the shim.** `shim.rs` lists running instances and
  kills the verified ones. It grants nothing, but it decides which of the
  user's processes get a signal, so moving it out needs its own argument.
- **Debug lines and advice facts in `run/mod.rs`.** `prepare_full` builds
  many debug lines and the facts for the advice after a failed start,
  together about a hundred lines.
- **A profile chosen outside the core.** `run/info.rs` is listed outside
  the core but holds `find_profile`. It picks the profile that
  `flatnix-run --ephemeral <appId>` launches and accepts only a file in the
  store. That decision belongs in the core, even if the core grows a little.
- **Separate the plan from the work in the launcher.** `run/mod.rs` and the
  files it calls compute the `bwrap` arguments and also do the I/O around
  them. A pure function from profile and host facts to a list of mounts and
  arguments would be the part to review, with golden tests.
- **One check over every mount.** Host theming, the Qt plugins, the FHS root,
  the store links and the CLI binds each add read-only binds. Each could
  return a list that one common validator checks against the reserved paths
  and the invariants. Then only the validator would have to be in the core.
- **Move the guards out of large files.** The bind and tool checks of
  `modules/common-options.nix` and the guard parts of `modules/wrap.nix`
  could live in one small file. The permission merge and host-escape filter
  of `wrap.py` could be a module of their own. The core would then list those
  files instead of the large ones.
- **Re-check at launch what the builder decides.** The launcher already
  refuses some profile entries itself: filesystem grants of refused runtime
  directories, and an app ID below a host-escape bus name. If it also refused
  every host-escape grant and reserved path, the builder's grant handling
  would no longer be the only barrier. The cost is keeping two copies of
  those rules in step.
