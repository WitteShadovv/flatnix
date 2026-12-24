# Security audit scope

This page is for an outside security auditor of flatnix. It collects in
one place what flatnix protects against, what is in and out of scope,
where untrusted input enters, how to build and test the code, and what
is already known to be weak. The design documents it links to are the
reference; where this page and the code disagree, the code wins.

## Contents

- [1. What flatnix is](#1-what-flatnix-is)
- [2. Threat model](#2-threat-model)
- [3. In scope](#3-in-scope)
- [4. Out of scope](#4-out-of-scope)
- [5. Entry points: where untrusted input enters](#5-entry-points-where-untrusted-input-enters)
- [6. Building and running the tests](#6-building-and-running-the-tests)
- [7. Existing test and fuzzing coverage](#7-existing-test-and-fuzzing-coverage)
- [8. Known weaknesses and open items](#8-known-weaknesses-and-open-items)
- [9. Version to audit, findings and the report](#9-version-to-audit-findings-and-the-report)

## 1. What flatnix is

flatnix runs GUI apps installed through NixOS or Home Manager in a
bubblewrap sandbox equivalent to `flatpak run`, without rebuilding the
apps. It has two halves:

- **Build time.** A wrapper builder (`lib/`, with the Python program
  `flatnix-mkprofile` in `lib/mkprofile/`) reads each package, decides
  whether and how to sandbox it, resolves its app ID, merges permissions
  from a vendored Flathub database (`db/`) with the user's configuration,
  and writes a profile and a wrapper package. The NixOS and Home Manager
  modules (`modules/`) apply it to installed packages and enforce the
  configuration's guards.
- **Launch time.** The launcher `flatnix-run` (Rust, `launcher/`) reads the
  profile, builds the `bwrap` command line, starts `xdg-dbus-proxy` in a
  sandbox of its own, loads a seccomp filter generated from Flatpak's
  rules (`seccomp/`), and supervises the app.

[architecture.md §2](architecture.md#2-components) describes the
components and [§3](architecture.md#3-data-flow) the data flow between
them.

## 2. Threat model

The full model is [architecture.md
§1](architecture.md#1-goal-and-threat-model), with the user-facing summary
in [flatnix and Flatpak](flatpak-comparison.md#threat-model) and the
command-line sandboxes' own model in [cli-sandbox.md
§4](cli-sandbox.md#4-threat-model). In short:

- **Untrusted:** the sandboxed app, and everything its package ships:
  programs, libraries, desktop files, metainfo, D-Bus service files,
  systemd units, autostart entries, symlinks, and the app ID it claims.
  For a CLI sandbox, the tool and everything it writes in the project
  directory.
- **Trusted:** the launcher, `bwrap`, `xdg-dbus-proxy`, the portals, the
  compositor, the user's Nix configuration, and every other process
  running as the user. Anything a host process could already do as the
  user is not a flatnix vulnerability.
- **Semi-trusted data:** the Flathub permission database. Its refresh
  checks Flathub's signature, but Flathub's grants are package metadata
  written by app maintainers, so a finite list of grants that run code
  on the host is never taken from it; others, such as `host`, are applied
  as Flathub declares them ([security-tradeoffs.md
  4.1](security-tradeoffs/04-identity-permissions-and-data.md#41-the-flathub-database-trust-model),
  [4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
- **Goal:** an app gets about the confinement it would have as the
  Flathub Flatpak of the same app. Where flatnix gives more by default
  (read-only host theming,
  [6.1](security-tradeoffs/06-host-exposure.md), and the fonts in the
  user's Nix profiles, 6.10), the security trade-offs list it. A package must not get
  code run outside the sandbox through the files it ships, and must not
  pick its own identity or permissions beyond the rules in
  [What a package can claim](flatpak-comparison.md#what-a-package-can-claim).

The security invariants I1 to I8 in [architecture.md
§1](architecture.md#1-goal-and-threat-model), I9 to I14 in
[spawn.md §9.2](spawn.md#92-goals-and-invariants), and C1 to C5 in
[cli-sandbox.md §4.5](cli-sandbox.md#45-invariants) are the properties an
audit should try to break.

## 3. In scope

| Area | Code | Design |
|---|---|---|
| The launcher: profile parsing and validation, `bwrap` arguments, mounts, environment allowlist, instance directories, Landlock, process supervision | `launcher/src/run/`, `launcher/src/profile.rs`, `launcher/src/context/`, `launcher/src/keyfile.rs`, `launcher/src/bin/flatnix-run.rs` | [architecture.md §6](architecture.md#6-launch-time-decisions), [interfaces.md §2](interfaces.md#2-flatnix-run-cli), [profile-schema.md](profile-schema.md) |
| The D-Bus proxy policy: the rules passed to `xdg-dbus-proxy`, the proxy's own sandbox, the launch-time bus-name checks | `launcher/src/run/proxy.rs`, `launcher/src/run/portal.rs`, `launcher/src/run/busconf.rs`, `launcher/src/dbus.rs` | [architecture.md §6.7](architecture.md#67-d-bus-proxy) |
| Spawn: the `FLATPAK` program of `flatpak-portal`, caller identification, request parsing, narrowing of sub-sandboxes, exposed file descriptors | `launcher/src/spawn/`, `launcher/src/run/sub.rs`, `launcher/src/bin/flatnix-spawn.rs`, `modules/spawn.nix` | [spawn.md](spawn.md), notably [§3](spawn.md#3-caller-identification-and-authentication) and [§5](spawn.md#5-sub-instance-semantics) |
| The `flatpak` shim: the command lines portals write, parsed and dispatched | `launcher/src/shim.rs`, `launcher/src/gshell.rs`, `launcher/src/bin/flatpak-shim.rs`, `modules/flatpak-shim.nix` | [architecture.md §6.15](architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix) |
| Flatpak override files and the `runtimeOverrides` prototype | `launcher/src/overrides.rs` | [security-tradeoffs.md 4.6](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed), [4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental) |
| Seccomp generation and the generated filters | `seccomp/src/flatnix-seccomp-gen.c`, `seccomp/filters.nix` | [seccomp/README.md](../seccomp/README.md), [architecture.md §6.5](architecture.md#65-seccomp) |
| The wrapper builder: classification, app ID resolution, grant merging and the host-escape grant filter, narrowing of broad Flathub grants by rule (`strictness = "narrowed"`, off by default), export sanitisation of desktop files, D-Bus services, units and other launch points, engine detection | `lib/mkprofile/flatnix_mkprofile/`, `lib/wrapPackage.nix`, `lib/default.nix`, `lib/data/` | [architecture.md §5](architecture.md#5-build-time-decisions-wrapper-classification-app-id) |
| The modules' guards: assertions, which packages are wrapped, the setuid-`bwrap` refusal, `extraBinds` validation, permission-change checks | `modules/` | [interfaces.md §5](interfaces.md#5-module-options), [architecture.md §4.4](architecture.md#44-nixos-module) |
| The Flathub database pipeline and its signature check | `db/scrape.py`, `db/gvariant.py`, `db/update.sh`, `db/flathub.gpg` | [db/README.md](../db/README.md) |
| The `flatnix` command and the permission diff: reading app indexes, profiles and manifests that packages and apps influence (`inspect.rs` also answers the shim's `flatpak list` and `flatpak info`); `flatnix run` evaluates and builds a flake the user names, and `flatnix cves` runs vulnix on the NVD feed it downloads; `flatnix-permissions-diff` runs as root at NixOS activation | `launcher/src/bin/flatnix.rs`, `launcher/src/doctor.rs`, `launcher/src/inspect.rs`, `launcher/src/imperative.rs`, `launcher/src/cves.rs`, `launcher/src/permview.rs`, `launcher/src/permdiff.rs`, `launcher/src/bin/flatnix-permissions-diff.rs` | [updates.md §2](updates.md#2-permission-changes-between-generations) |
| The CLI sandboxes | `lib/wrapCli.nix`, `lib/cli-host-executed.nix`, `lib/mkprofile/flatnix_mkprofile/wrapcli.py`, `modules/cli.nix` | [cli-sandbox.md](cli-sandbox.md) |

`SECURITY.md` lists the kinds of bug that count:
[In scope](../SECURITY.md#in-scope).

Within this scope, [security-core.md](security-core.md) names the files
that decide what a sandboxed app can reach, with their invariants and
size: the place to start reading.

## 4. Out of scope

- **Upstream components**, except where flatnix uses them: `bwrap`,
  `xdg-dbus-proxy`, `xdg-desktop-portal` and its backends,
  `flatpak-portal`, Flatpak itself, the compositor, the D-Bus daemons and
  the kernel. A flatnix argument that makes one of them do something
  unsafe is in scope; a bug inside them is not.
- **What an app can do with what it is granted.** An app granted
  `--filesystem=home` or `--socket=x11` can read the home directory or log
  X11 keystrokes, as under Flatpak.
- **Apps flatnix leaves unsandboxed** by design or by the user's choice:
  built-in excludes, `exclude`, `apps.<name>.enable = false`,
  `defaultPolicy = "unsandboxed"`, system components, and launches by raw
  store path ([What stays
  unsandboxed](security-tradeoffs/05-what-stays-unsandboxed.md#5-what-stays-unsandboxed)).
  That a package's own signals can make it unsandboxed is documented;
  a way to do so that the documentation does not describe is in scope.
- **Attacks that need code already running on the host** as the user, such
  as running `flatnix-run` with a crafted profile, or writing the user's
  Nix configuration.
- **Chromium's and Electron's own renderer sandbox** where it is switched
  off by configuration ([security-tradeoffs.md
  3.4](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)).
- **Tooling that never runs on a user's machine:** the test harnesses in
  `tests/`, the app matrix, the benchmarks, the CI workflows and the
  release scripts. `flatnix-migrate` (`migrate/`) runs once, by the user,
  on the user's own data, and is a low priority.
- **Every documented trade-off.** [security-tradeoffs.md](security-tradeoffs.md)
  describes each accepted risk with its default. A finding that the
  documented risk is larger than the page says, or that the code does not
  match the page, is in scope.

## 5. Entry points: where untrusted input enters

### 5.1 From inside the sandbox, at run time

- **System calls**, filtered by the seccomp filter and the namespaces
  `bwrap` sets up (I4).
- **D-Bus messages** on the session, system and accessibility buses,
  through `xdg-dbus-proxy` with the rules the launcher derives from the
  profile.
- **Spawn requests** to `org.freedesktop.portal.Flatpak`, which
  `flatpak-portal` turns into a `flatpak run` command line that
  `flatnix-spawn` parses as data, together with the caller's
  `run-environ` and file descriptors.
- **Portal requests that write command lines** (Background, autostart,
  and DynamicLauncher, which is blocked by default), which reach the host later through the `flatpak`
  shim.
- **Files the app can write** and the launcher, the shim or host programs
  read later: `~/.var/app/<appId>`, `persist=` directories, caches,
  `$XDG_RUNTIME_DIR/app/<appId>`, and symlinks planted in any of them (the
  CVE-2024-42472 class).
- **Display protocols**: Wayland through a security context where the
  compositor offers one, X11 only on positive evidence
  ([security-tradeoffs.md 2](security-tradeoffs/02-display.md#2-display)).

### 5.2 From the package, at build time

Everything under the package's outputs reaches `flatnix-mkprofile`:
desktop files and their actions, metainfo, D-Bus service files, systemd
units and drop-ins, autostart entries, service menus and other launch
points, plugin directories that host programs load, the strings in its
programs that engine detection reads, and symlinks at any depth. The
builder's decisions on these are in [architecture.md
§5](architecture.md#5-build-time-decisions-wrapper-classification-app-id).

### 5.3 From data

- The Flathub permission database, read by the builder: its refresh, the
  signature check of Flathub's summary, and how its grants are merged and
  filtered.
- Flatpak override files, read by the launcher at every launch
  (restrictions only, fail closed).
- The permissions manifest (`permissions.json`) of a generation, built
  from the wrappers' profiles and so holding package-derived strings
  such as app IDs and Flathub entries. `flatnix-permissions-diff` parses
  it as root at every NixOS activation (and `dry-activate`), and as the
  user at Home Manager activation and on demand.
- The curated tables in `lib/data/`, which are part of the source and are
  validated by the unit tests.

### 5.4 From the tool, in a CLI sandbox

A sandboxed command-line tool can write the project directory, which the
user and host programs read and run later. [cli-sandbox.md
§4.3](cli-sandbox.md#43-residual-host-escape-code-you-run-later) describes
that residual risk and `protectHostExecuted`.

### 5.5 The programs

| Program | Runs as | Started by |
|---|---|---|
| `flatnix-run` | the user, on the host | the wrappers, desktop files, D-Bus activation, the shim |
| `flatnix-spawn` | the user, on the host | `flatpak-portal`, on a Spawn call from a sandbox |
| `flatpak` (the shim) | the user, on the host | portals and autostart entries that run `flatpak run` |
| `flatnix` (`list`, `info`, `permissions`, `report`, `check`, `doctor`, `cves`, `run`) | the user, on the host | the user; `check` reads the user's `PATH` and XDG directories, which an app with an `xdg-*` filesystem grant can write |
| `flatnix-permissions-diff` | root, at NixOS activation; the user, at Home Manager activation and on demand; the Nix build (`--write-manifest`) | the modules' activation scripts (`permissionChanges.onActivation`, on by default), the user, the wrapper build |
| `flatpak-portal` (flatnix's own instance, `flatnix-flatpak-portal.service`) | the user, on the host | D-Bus activation, in Spawn mode A (the default, [spawn.md §2](spawn.md#2-architecture)), with `FLATPAK` pointing at `flatnix-spawn` |
| `flatnix-profile-tool` | the user | a debugging aid and the tests |
| `flatnix-mkprofile` | the Nix build sandbox | `nix build` of a wrapper |

None of them is setuid. The module refuses a setuid `bwrap`.
`flatnix-permissions-diff` at NixOS activation is the only one that runs
as root, and it reads data that packages influence.

## 6. Building and running the tests

Everything builds with Nix (flakes enabled) on x86_64-linux; aarch64-linux
builds but runs no VM tests. The [development
shell](../CONTRIBUTING.md#development-shell) provides every tool; the
commands are in [CONTRIBUTING.md, Checks](../CONTRIBUTING.md#checks).

```sh
nix develop                 # the development shell
just build                  # launcher, seccomp filters, Flathub database, probe
just unit                   # every unit test (no VM)
just lint                   # every linter
just test vm-strict         # one VM test (needs KVM)
just test-group <group>     # one CI group of VM tests (tests/vm/ci-groups.json)
just fuzz 60                # each launcher fuzz target for 60 s
just seccomp-sanitizers     # the seccomp generator under ASan and UBSan
```

A full evaluation of the flake, VM tests included, needs about 11 GiB of
memory ([Evaluation cost](../CONTRIBUTING.md#evaluation-cost)). One check
builds on its own with `nix build .#checks.x86_64-linux.<name> -L`. The
seccomp unit tests run `bwrap` and need unprivileged user namespaces.

To see what the launcher would do without starting an app:

```sh
flatnix-run --profile <profile.json> --print-bwrap-args
flatnix-run --profile <profile.json> --show-permissions
```

[tests/vm/README.md](../tests/vm/README.md) describes every VM test and
what it checks. A VM test is also the most useful form for a finding
([SECURITY.md](../SECURITY.md#reporting-a-vulnerability)).

## 7. Existing test and fuzzing coverage

- **Launcher:** unit tests in `launcher/src/` and command-line tests in
  `launcher/tests/` (refusals, Spawn, the shim, profile validation, and
  Flatpak's own test vectors in `flatpak_vectors.rs`).
- **Builder:** `lib/tests/test_mkprofile.py` (including ports of Flatpak's
  permission tests), `lib/tests/test_builder_negatives.py` (hostile
  packages) and `lib/tests/test_pathchars.py` (path characters compared
  with GLib).
- **Seccomp:** the generated filters are compared with Flatpak's, and
  golden files pin them (`seccomp/tests/`,
  [seccomp/README.md, Testing](../seccomp/README.md#testing)).
- **Database:** `db/tests/` (the signature check and the provenance of a
  refresh, with throwaway keys, and the parsers, compared with GLib).
- **Fuzzing:** cargo-fuzz targets for the launcher's parsers of untrusted
  data (key files, metadata, finish-args, D-Bus messages and addresses,
  profiles, Spawn requests, the shim's command lines, `g_shell_parse_argv`,
  X11 displays and `Xauthority` files, `/proc/net/tcp`, PulseAudio server
  strings, Qt configuration and plugin metadata, the permission diff),
  several compared with GLib. Every pull request replays their seeds, a
  pull request that changes `launcher/` fuzzes each target briefly, and a
  weekly job fuzzes each target for longer
  ([launcher/fuzz/README.md](../launcher/fuzz/README.md)).
- **VM tests:** NixOS VMs that run real apps in the sandbox and probe it
  from inside and outside ([tests/vm/README.md](../tests/vm/README.md)).
  [Not covered](../tests/vm/README.md#not-covered) lists the paths no VM
  test exercises.
- **Past security fixes:** the `Security` section of
  [CHANGELOG.md](../CHANGELOG.md) lists the hardening against hostile
  packages and the fixes so far.

## 8. Known weaknesses and open items

These are known and documented. An audit adds most value by checking
that each one is no worse than described, and by finding what is not
on this list.

- **Every entry of [security-tradeoffs.md](security-tradeoffs.md)** is an
  accepted risk with its default and its evidence.
- **Package-controlled signals.** Five decisions rest on what a package
  declares: system components, desktop components (reported and
  sandboxed by default; unsandboxed only with `desktopComponents =
  "unsandboxed"`), Chromium-family
  engine detection, `passthru.flatnixSkip = true`, and files with the
  shape of a flatnix wrapper (`already-wrapped`, recorded as
  `foreignWrappers`) ([architecture.md
  §1](architecture.md#1-goal-and-threat-model),
  [security-tradeoffs.md
  5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals),
  [5.2](security-tradeoffs/05-what-stays-unsandboxed.md#52-system-components),
  [5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).
  A malicious package can forge them to stay unsandboxed.
  `extraPackagesToWrap` overrides the desktop-component,
  system-component, `flatnixSkip` and wrapper-shape signals. The report
  flags a system component only when it also has launcher entries
  (5.2). Engine detection leaves a package unwrapped only under
  `chromiumSandbox.browsers = "unsandboxed-app"`, the default when Spawn
  is not available; `extraPackagesToWrap` does not override it, and
  `chromiumSandbox.browsers = "disabled"` (or the per-app
  `apps.<name>.chromiumSandbox`) counters it ([security-tradeoffs.md
  3.4](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)).
- **The host-escape grant filter is a denylist.** It names known host-side
  mechanisms, so it cannot be complete.
- **Best-effort hardening.** Landlock IPC scoping depends on the kernel
  ([security-tradeoffs.md
  1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)),
  and the Wayland security context falls back to the raw socket where the
  compositor lacks it ([2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
- **Prototypes.** `runtimeOverrides` is experimental and off by default.
- **Untested paths.** The paths in [Not
  covered](../tests/vm/README.md#not-covered), notably a desktop's own
  USB consent dialog, real printers and card readers, real GPU hardware
  and aarch64 hardware.
- **Open risks** recorded in [architecture.md
  §8](architecture.md#8-open-risks-and-verification-items).
- **No external review** has been done before; this audit would be the
  first.

## 9. Version to audit, findings and the report

- **Version.** The first release is `v0.1.0`
  ([releasing.md §1.1](releasing.md#11-version-numbers)). An audit
  covers a release tag, recorded in the report. An outside review is
  one of the conditions for version 1.0. A fix for a
  finding is developed in the private advisory first, then merged
  through `development` to `main` as described in
  [releasing.md](releasing.md).
- **Findings.** A finding is reported privately as described in
  [SECURITY.md](../SECURITY.md#reporting-a-vulnerability). Each one is
  fixed in a private advisory, or, where the risk is accepted, gets an
  entry in [security-tradeoffs.md](security-tradeoffs.md).
- **Report.** The report is published once every finding is fixed on
  `main` or has a trade-off entry, together with the advisories.
