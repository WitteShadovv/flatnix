# Security audit scope

This page is for an outside security auditor of flatnix. It says what flatnix
protects against, what is in and out of scope and where untrusted input enters.
It also explains how to build and test the code and lists the known weaknesses.
The design documents it links to are the reference. Where this page and the
code disagree, the code wins.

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

flatnix runs GUI apps installed through NixOS or Home Manager in a bubblewrap
sandbox equivalent to `flatpak run`, without rebuilding the apps. It has two
halves:

- **Build time.** A wrapper builder (`lib/`, with the Python program
  `flatnix-mkprofile` in `lib/mkprofile/`) reads each package. It decides
  whether and how to sandbox it, resolves its app ID, and merges permissions
  from the Flathub database (`db/`) with the user's configuration. It writes a
  profile and a wrapper package. The NixOS and Home Manager modules
  (`modules/`) apply it to installed packages and enforce the configuration's
  guards.
- **Launch time.** The launcher `flatnix-run` (Rust, `launcher/`) reads the
  profile, builds the `bwrap` command line and supervises the app. It starts
  `xdg-dbus-proxy` in a sandbox of its own and loads a seccomp filter
  generated from Flatpak's rules (`seccomp/`).

[architecture.md §2](architecture.md#2-components) describes the
components and [§3](architecture.md#3-data-flow) the data flow between
them.

## 2. Threat model

The full model is [architecture.md
§1](architecture.md#1-goal-and-threat-model). The summary for users is in
[flatnix and Flatpak](flatpak-comparison.md#threat-model), and the
command-line sandboxes have their own model in [cli-sandbox.md
§4](cli-sandbox.md#4-threat-model). The main points:

- **Untrusted:** the sandboxed app and everything its package ships. That
  includes programs, libraries, desktop files, metainfo, D-Bus service files,
  systemd units, autostart entries, symlinks and the app ID it claims. For a
  CLI sandbox it is the tool and everything it writes in the project
  directory.
- **Trusted:** the launcher, `bwrap`, `xdg-dbus-proxy`, the portals, the
  compositor, the user's Nix configuration, and every other process running as
  the user. Anything a host process could already do as the user is not a
  flatnix vulnerability.
- **Semi-trusted data:** the Flathub permission database. Its refresh checks
  Flathub's signature, but app maintainers write the grants. So a fixed list
  of grants that run code on the host is never taken from it. Others, such as
  `host`, are applied as Flathub declares them ([security-tradeoffs.md
  4.1](security-tradeoffs/04-identity-permissions-and-data.md#41-the-flathub-database-trust-model),
  [4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
- **Goal:** an app gets about the confinement it would have as the Flathub
  Flatpak of the same app. By default it also gets read-only access to the
  [host themes](security-tradeoffs/06-host-exposure.md#61-host-theming) and the
  [fonts of the user's Nix
  profiles](security-tradeoffs/06-host-exposure.md#610-host-fonts-system-fonts-and-your-nix-profiles-fonts).
  Differences from Flathub's permissions that flatnix ships itself are in
  `lib/data/nix-overrides.json` and in the app's report. The user can grant
  more. A package must
  not get code run outside the sandbox through the files it ships. It must not
  pick its own identity or permissions beyond the rules in [What a package can
  claim](flatpak-comparison.md#what-a-package-can-claim).

An audit should try to break these security invariants:

- I1 to I8 in [architecture.md §1](architecture.md#1-goal-and-threat-model)
- I9 to I14 in [spawn.md §9.2](spawn.md#92-goals-and-invariants)
- C1 to C5 in [cli-sandbox.md §4.5](cli-sandbox.md#45-invariants)

## 3. In scope

| Area | Code | Design |
|---|---|---|
| The launcher: profile parsing and validation, `bwrap` arguments, mounts, environment allowlist, instance directories, Landlock, process supervision | `launcher/src/run/`, `launcher/src/profile.rs`, `launcher/src/context/`, `launcher/src/keyfile.rs`, `launcher/src/bin/flatnix-run.rs` | [architecture.md §6](architecture.md#6-launch-time-decisions), [interfaces.md §2](interfaces.md#2-flatnix-run-cli), [profile-schema.md](profile-schema.md) |
| The D-Bus proxy policy: the rules passed to `xdg-dbus-proxy`, the proxy's own sandbox, the launch-time bus-name checks | `launcher/src/run/proxy.rs`, `launcher/src/run/portal.rs`, `launcher/src/run/busconf.rs`, `launcher/src/dbus.rs` | [architecture.md §6.7](architecture.md#67-d-bus-proxy) |
| Spawn: the `FLATPAK` program of `flatpak-portal`, caller identification, request parsing, narrowing of sub-sandboxes, exposed file descriptors | `launcher/src/spawn/`, `launcher/src/run/sub.rs`, `launcher/src/run/covered.rs`, `launcher/src/bin/flatnix-spawn.rs`, `modules/spawn.nix` | [spawn.md](spawn.md), mainly [§3](spawn.md#3-caller-identification-and-authentication) and [§5](spawn.md#5-sub-instance-semantics) |
| The `flatpak` shim: the command lines portals write, parsed and dispatched | `launcher/src/shim.rs`, `launcher/src/gshell.rs`, `launcher/src/bin/flatpak-shim.rs`, `modules/flatpak-shim.nix` | [architecture.md §6.15](architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix) |
| Flatpak override files and the `runtimeOverrides` prototype | `launcher/src/overrides.rs` | [security-tradeoffs.md 4.6](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed), [4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental) |
| Seccomp generation and the generated filters | `seccomp/src/flatnix-seccomp-gen.c`, `seccomp/filters.nix` | [seccomp/README.md](../seccomp/README.md), [architecture.md §6.5](architecture.md#65-seccomp) |
| The wrapper builder: classification, app ID resolution, grant merging and the host-escape grant filter, narrowing of broad Flathub grants by rule (`strictness = "narrowed"`, off by default), export sanitisation of desktop files, D-Bus services, units and other launch points, engine detection | `lib/mkprofile/flatnix_mkprofile/`, `lib/wrapPackage.nix`, `lib/default.nix`, `lib/data/` | [architecture.md §5](architecture.md#5-build-time-decisions-wrapper-classification-app-id) |
| The modules' guards: assertions, which packages are wrapped, the setuid-`bwrap` refusal, `extraBinds` validation, permission-change checks | `modules/` | [interfaces.md §5](interfaces.md#5-module-options), [architecture.md §4.4](architecture.md#44-nixos-module) |
| The Flathub database pipeline and its signature check | `db/scrape.py`, `db/gvariant.py`, `db/update.sh`, `db/flathub.gpg` | [db/README.md](../db/README.md) |
| The `flatnix` command and the permission diff: reading app indexes, profiles and manifests that packages and apps influence. `inspect.rs` also answers the shim's `flatpak list` and `flatpak info`. `flatnix run` evaluates, builds and starts a package the user names. `flatnix cves` runs vulnix. `flatnix-permissions-diff` runs as root at NixOS activation. | `launcher/src/bin/flatnix.rs`, `launcher/src/doctor.rs`, `launcher/src/inspect.rs`, `launcher/src/permview.rs`, `launcher/src/imperative.rs`, `launcher/src/cves.rs`, `launcher/src/permdiff.rs`, `launcher/src/bin/flatnix-permissions-diff.rs` | [updates.md §2](updates.md#2-permission-changes-between-generations) |
| The CLI sandboxes | `lib/wrapCli.nix`, `lib/cli-host-executed.nix`, `lib/mkprofile/flatnix_mkprofile/wrapcli.py`, `modules/cli.nix` | [cli-sandbox.md](cli-sandbox.md) |

[SECURITY.md](../SECURITY.md#in-scope) lists the kinds of bug that count.

Start reading with [security-core.md](security-core.md). It names the files
that decide what a sandboxed app can reach, with their invariants and size.

## 4. Out of scope

- **Upstream components**: `bwrap`, `xdg-dbus-proxy`, `xdg-desktop-portal` and
  its backends, `flatpak-portal`, Flatpak itself, the compositor, the D-Bus
  daemons and the kernel. A bug inside them is out of scope. A flatnix
  argument that makes one of them do something unsafe is in scope.
- **What an app can do with what it is granted.** An app granted
  `--filesystem=home` or `--socket=x11` can read the home directory or log X11
  keystrokes, as under Flatpak.
- **Apps flatnix leaves unsandboxed** by design or by the user's choice:
  built-in excludes, `exclude`, `apps.<name>.enable = false`,
  `defaultPolicy = "unsandboxed"`, system components, and launches by raw
  store path ([What stays
  unsandboxed](security-tradeoffs/05-what-stays-unsandboxed.md#5-what-stays-unsandboxed)).
  The documentation says how a package's own signals can make it unsandboxed.
  A way it does not describe is in scope.
- **Attacks that need code already running on the host** as the user. Examples
  are running `flatnix-run` with a crafted profile and writing the user's Nix
  configuration.
- **Chromium's and Electron's own renderer sandbox** where the configuration
  switches it off ([security-tradeoffs.md
  3.4](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)).
- **Tooling that never runs on a user's machine:** the test harnesses in
  `tests/`, the app matrix, the benchmarks, the CI workflows and the release
  scripts. `flatnix-migrate` (`migrate/`) has low priority, because the user
  runs it once on their own data.
- **Every documented trade-off.** [security-tradeoffs.md](security-tradeoffs.md)
  describes each accepted risk with its default. It is in scope when a risk is
  larger than the page says or the code does not match the page.

## 5. Entry points: where untrusted input enters

### 5.1 From inside the sandbox, at run time

- **System calls**, filtered by the seccomp filter and the namespaces
  `bwrap` sets up (I4).
- **D-Bus messages** on the session, system and accessibility buses,
  through `xdg-dbus-proxy` with the rules the launcher derives from the
  profile.
- **Spawn requests** to `org.freedesktop.portal.Flatpak`. `flatpak-portal`
  turns them into a `flatpak run` command line. `flatnix-spawn` parses it as
  data, together with the caller's `run-environ` and file descriptors.
- **Portal requests that write command lines**: Background, autostart, and
  DynamicLauncher, which is blocked by default. They reach the host later
  through the `flatpak` shim.
- **Files the app can write** and the launcher, the shim or host programs read
  later: `~/.var/app/<appId>`, `persist=` directories, caches and
  `$XDG_RUNTIME_DIR/app/<appId>`. Symlinks planted in any of them count too
  (the CVE-2024-42472 class). CVE-2024-42472 class).
- **Display protocols**: Wayland through a security context where the
  compositor offers one, X11 only on positive evidence
  ([security-tradeoffs.md 2](security-tradeoffs/02-display.md#2-display)).

### 5.2 From the package, at build time

Everything under the package's outputs reaches `flatnix-mkprofile`:

- desktop files and their actions, metainfo and D-Bus service files
- systemd units and drop-ins, autostart entries, service menus and other
  launch points
- plugin directories that host programs load
- the strings in its programs that engine detection reads
- symlinks at any depth

[architecture.md
§5](architecture.md#5-build-time-decisions-wrapper-classification-app-id)
describes what the builder decides on these.

### 5.3 From data

- The Flathub permission database, which the builder reads. This covers its
  refresh, the signature check of Flathub's summary, and how its grants are
  merged and filtered.
- Flatpak override files, which the launcher reads at every launch
  (restrictions only, fail closed).
- The permissions manifest (`permissions.json`) of a generation. It is built
  from the wrappers' profiles, so it holds package-derived strings such as app
  IDs and Flathub entries. `flatnix-permissions-diff` parses it as root at
  every NixOS activation (and `dry-activate`), and as the user at Home Manager
  activation and on demand.
- The curated tables in `lib/data/`, which are part of the source and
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
| `flatnix` (`list`, `info`, `permissions`, `report`, `check`, `doctor`, `cves`, `run`) | the user, on the host | the user. `check` reads the user's `PATH` and XDG directories, which an app with an `xdg-*` filesystem grant can write. |
| `flatnix-permissions-diff` | root at NixOS activation, the user at Home Manager activation and on demand, and the Nix build (`--write-manifest`) | the modules' activation scripts (`permissionChanges.onActivation`, on by default), the user, the wrapper build |
| `flatpak-portal` (flatnix's own instance, `flatnix-flatpak-portal.service`) | the user, on the host | D-Bus activation, in Spawn mode A (the default, [spawn.md §2](spawn.md#2-architecture)), with `FLATPAK` pointing at `flatnix-spawn` |
| `flatnix-profile-tool` | the user | a debugging aid and the tests |
| `flatnix-mkprofile` | the Nix build sandbox | `nix build` of a wrapper |

None of them is setuid. The module refuses a setuid `bwrap`. Only
`flatnix-permissions-diff` runs as root, at NixOS activation, and it reads data
that packages influence.

## 6. Building and running the tests

Everything builds with Nix (flakes enabled) on x86_64-linux. aarch64-linux
builds but runs no VM tests. The [development
shell](../CONTRIBUTING.md#development-shell) provides every tool, and
[CONTRIBUTING.md, Checks](../CONTRIBUTING.md#checks) lists the commands.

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

[tests/vm/README.md](../tests/vm/README.md) has a table of all VM tests, how
to run them and what none of them covers. The header of each test file says
what the test checks. A VM test is also the most useful form for a finding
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
- **Fuzzing:** cargo-fuzz targets for the launcher's parsers of untrusted data,
  several compared with GLib. They cover key files, metadata, finish-args,
  profiles, D-Bus messages and addresses, Spawn requests, the shim's command
  lines and `g_shell_parse_argv`. They also cover X11 displays and `Xauthority`
  files, `/proc/net/tcp`, PulseAudio server strings, Qt configuration and
  plugin metadata, and the permission diff. Every pull request replays their
  seeds. A pull request that changes `launcher/` fuzzes each target briefly,
  and a weekly job fuzzes each one for longer
  ([launcher/fuzz/README.md](../launcher/fuzz/README.md)).
- **VM tests:** NixOS VMs that run real apps in the sandbox and probe it
  from inside and outside ([tests/vm/README.md](../tests/vm/README.md)).
  [Not covered](../tests/vm/README.md#not-covered) lists the paths no VM
  test exercises.
- **Past security fixes:** the `Security` section of
  [CHANGELOG.md](../CHANGELOG.md) lists the hardening against hostile
  packages and the fixes so far.

## 8. Known weaknesses and open items

These are known and documented. An audit helps most by checking that each one
is no worse than described, and by finding what is missing from this list.

- **Every entry of [security-tradeoffs.md](security-tradeoffs.md)** is an
  accepted risk with its default and its evidence.
- **Package-controlled signals.** A malicious package can forge five signals to
  stay unsandboxed:
  - system components
    ([5.2](security-tradeoffs/05-what-stays-unsandboxed.md#52-system-components)).
    The report flags one only when it also has launcher entries.
  - desktop components, which are sandboxed and reported by default and
    unsandboxed only with `desktopComponents = "unsandboxed"`
    ([5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals))
  - `passthru.flatnixSkip = true`
    ([5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping))
  - files with the shape of a flatnix wrapper (`already-wrapped`, recorded as
    `foreignWrappers`)
  - Chromium-family engine detection. It leaves a package unwrapped only under
    `chromiumSandbox.browsers = "unsandboxed-app"`, the default when Spawn is
    not available ([security-tradeoffs.md
    3.4](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)).

  `extraPackagesToWrap` overrides the first four. Against engine detection, set
  `chromiumSandbox.browsers = "disabled"` or the per-app
  `apps.<name>.chromiumSandbox`. See also [architecture.md
  §1](architecture.md#1-goal-and-threat-model).
- **The host-escape grant filter is a denylist.** It names known host-side
  mechanisms, so it can't be complete.
- **Best-effort hardening.** Landlock IPC scoping depends on the kernel
  ([security-tradeoffs.md
  1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
  The Wayland security context falls back to the raw socket where the
  compositor lacks it
  ([2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
- **Prototypes.** `runtimeOverrides` is a prototype and off by default.
- **Paths without a test.** [Not covered](../tests/vm/README.md#not-covered)
  lists them. Examples are a desktop's own USB consent dialog, real printers
  and card readers, real GPU hardware and aarch64 hardware.
- **Open risks** recorded in [architecture.md
  §8](architecture.md#8-open-risks-and-verification-items).
- **No external review** has been done before. This audit would be the first.

## 9. Version to audit, findings and the report

- **Version.** An audit covers a release tag, recorded in the report. The first
  release is `v0.1.0` ([releasing.md §1.1](releasing.md#11-version-numbers)).
  An outside review is one of the conditions for version 1.0.
- **Findings.** Report a finding privately as described in
  [SECURITY.md](../SECURITY.md#reporting-a-vulnerability). The fix is developed
  in private and then merged through `development` to `main`
  ([releasing.md](releasing.md)). Where the risk is accepted, it gets an entry
  in [security-tradeoffs.md](security-tradeoffs.md).
- **Report.** The report is published once every finding is fixed on `main` or
  has a trade-off entry.
