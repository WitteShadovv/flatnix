# flatnix architecture

This page describes how flatnix turns a package into a sandboxed app. It
covers the threat model, what the wrapper builder decides at build time and
what the launcher decides at launch. `docs/profile-schema.md`,
`launcher/profile.schema.json` and `docs/interfaces.md` hold the details.
Where flatnix differs from Flatpak, the text says so and gives the reason.
If the code and these documents disagree, one of them has a bug. Please fix
or report it.

flatnix is licensed under GPL-3.0-or-later (`LICENSE`). Code ported from
Flatpak (LGPL-2.1-or-later) keeps Flatpak's copyright headers and is
distributed under GPL-3.0-or-later, as section 3 of the LGPL-2.1 permits.
The one exception is `seccomp/src/flatpak-syscalls-private.h`. It is a
verbatim upstream copy and keeps its LGPL-2.1-or-later notice
(`seccomp/COPYING.LGPL-2.1`). Do not copy code from NixPak (EUPL-1.2),
nix-bwrapper (GPL-3) or jail.nix (GPL-3). You can reimplement their ideas.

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
   the package. It finds the Flathub app ID from metainfo, desktop file IDs
   and a curated alias table, and merges the Flathub permissions with your
   overrides. It writes a JSON profile and the app's store closure. Every
   launch point (`bin/*`, `.desktop` files, D-Bus services, systemd user
   units, autostart entries) is rewritten to go through the launcher. The
   files that the host reads from the wrapper are filtered by Flatpak's
   export rules (§5.4.1).
3. **At launch** the launcher, `flatnix-run`, reads the profile. It sets up
   the instance directory under `$XDG_RUNTIME_DIR/.flatpak/` and a real
   `/.flatpak-info`, and starts `xdg-dbus-proxy` in its own `bwrap`. It
   creates the Wayland security context (engine `org.flatpak`) and the
   document portal mount, and passes Flatpak's seccomp filter (§6.5). Then
   it runs `bwrap`, which mounts only the store paths the app needs.

§3 shows the data flow. §7 compares each feature with Flatpak.

## 1. Goal and threat model

`security.flatnix.enable = true` sandboxes the GUI applications installed
through `environment.systemPackages`, `users.users.*.packages` or Home
Manager `home.packages`. The bubblewrap sandbox works like the one from
`flatpak run`:

* It has the same `bwrap` namespaces, mount layout and argument order.
* It loads Flatpak's seccomp filter, byte-identical on x86_64 and aarch64.
  CI checks this (`seccomp-flatpak-parity`, §7).
* A D-Bus proxy for the session, system and a11y buses runs in its own
  `bwrap` that carries the same `/.flatpak-info`.
* There is a full `/.flatpak-info` and a real instance directory in
  `$XDG_RUNTIME_DIR/.flatpak/<numeric id>/`. So xdg-desktop-portal, mutter,
  gnome-shell and `flatpak ps` treat the app as a Flatpak.
* App data is in `~/.var/app/<appId>`.
* Permissions come from the app's Flathub build metadata. They were written
  for Flathub's build and are applied to the nixpkgs one.
* Wrapped apps without a Flathub match get the strict profile.

Not every GUI application is wrapped. System components run
unsandboxed. So do the built-in excludes (terminals, editors and IDEs, file
managers and others) and anything installed or started outside those
package lists. See
[What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed).
The app ID comes from strings the package ships, not from a signed remote
(§5.2).

The applications themselves are not rebuilt. flatnix adds one small wrapper
derivation per package.

Attacker model: the application code is untrusted. Everything outside the
sandbox is trusted. That includes the launcher, `bwrap`, xdg-dbus-proxy, the
portals and other host processes running as the same user. Anything a host
process could already do as the user is not a flatnix vulnerability.
Examples are running `flatnix-run` with a custom profile, or claiming an app
ID towards the portals.

The contents of a sandboxed package count as app code too. The files it ships
must not get code run outside the sandbox. Examples are units, autostart
entries, shell start-up scripts and plugins that host programs load. The
package must not pick its own identity or permissions either. Flatpak ties an
app ID to the remote that signed the app. flatnix cannot, so it applies these
rules (§5.2, §5.3, §5.4):

* A Flathub entry is adopted only when a second signal of the package
  corroborates it: its program names, package name or homepage. The entry's
  broad grants (the home directory, the host, `--device=all`) need three
  signals or an ID set by the user. The signals come from the same package
  as the ID. So this stops accidental matches, but not a package built to
  look like another app.
* An ID that belongs to a Flathub app is never taken as a package's own ID.
  A package's own ID must not lie in a reserved bus-name namespace
  (`org.freedesktop` and others, §5.2) or above a Flathub ID.
* At launch, an ID that only the package claims is refused while a real
  Flatpak with that ID is installed. It is also refused while another
  program owns a bus name below it, because the app may own `<appId>.*`.
* Grants in the Flathub database that amount to running code on the host
  are not taken from it (§5.3). These are `org.freedesktop.Flatpak`,
  `org.freedesktop.systemd1`, desktop-shell and compositor services on the
  session bus, unfiltered buses, container and VM engine sockets, and
  writable locations whose contents host programs run or load. They need
  an explicit `apps.<name>.permissions` entry, and the report flags them.
  This is a denylist of known mechanisms, so it cannot be complete. Review
  the report's `NOTE` and `CHECK` lines for apps you do not trust.
* `filesystems=home` or `host` read-write, and whole `xdg-config` or
  `xdg-data` read-write, are as powerful as in Flatpak. The app can edit
  the user's shell start-up files. The report lists them as broad grants.

Host theming (§6.13) is on by default and gives apps more than Flatpak
does. Every sandbox can read these files of the host:

* GTK themes, KDE colour schemes and the theme data of the selected Qt
  plugins
* the icon and cursor themes in the home directory
* the toolkit configuration (`gtk-3.0`, `gtk-4.0`, `kdeglobals`, the
  selected Qt configuration)

Flatpak shows these only with a `--filesystem` grant. A Qt app also loads
the platform-theme and style plugins the host selects, from the store paths
of the host's Nix profiles. All of it is read-only. Symlinks are followed
only into the store and the user's theme directories. Code comes only from
the store. GTK's private state (`bookmarks`, `servers`) is left out.
`hostTheming = false` gives Flatpak's behaviour.

Three decisions rest on what a package declares, so the package author
controls them.

The first is the system-component decision (§5.1 rule 3). A package is not
sandboxed if it ships one of these files and the file starts the package's
programs: a session file, a portal backend, a system D-Bus service, a pkexec
action or a system unit. The build log and the report flag such packages when
they also have launcher entries.

The second is the desktop-component decision (§5.1.1). Its signals are
privileged Wayland protocol client code, a graphical-session user unit and a
session-infrastructure D-Bus service. The package declares all of them, so
a malicious package could use them to escape the sandbox. The units and
D-Bus services must start the package's own programs. The Wayland signal is
read from the programs the package runs. That can include another package's
program that one of its scripts names, and the evidence then shows the
chain. Two interface names in a binary are trivial to forge. So by default
(`desktopComponents = "sandboxed"`) a detected component is still sandboxed.
The report lists it in its own section with the evidence and the `exclude`
entry that exempts it. Only `desktopComponents = "unsandboxed"` lets the
signals leave a package unwrapped.

The third is the Chromium-family decision (§8.3, spawn.md §6.5). Its signal
is two names that Chromium's setuid-sandbox host reads
(`CHROME_DEVEL_SANDBOX` and `SBX_CHROME_API_PRV`) in a program the group
runs. They are trivial to forge. Under
`chromiumSandbox.browsers = "unsandboxed-app"` such a group is not wrapped
(reason `chromium-own-sandbox`). That is the default whenever
`spawn.available` is false:

* Home Manager without Spawn
* library users
* a NixOS host with `services.flatpak.enable` and no explicit Spawn choice
  (spawn.md §6.4)
* Home Manager inside NixOS when the NixOS side has
  `security.flatnix.enable = false` (the Home Manager module then warns at
  evaluation)

The programs a group runs are its executables, its entries' `Exec` targets
and the store paths their wrappers exec. A path that a wrapper only names
(an environment value, an argument) does not count. A binary wrapper's exec
target is the first argument of the `makeCWrapper` command that
makeBinaryWrapper embeds in it. Without that command, its `setenv()` values
cannot be told apart from its exec target, so they count. A large program
of the package's own outputs also counts when a program of that chain
names its file name after a `/`, as vendor launch scripts do
(`"$HERE/brave"`).

With `zypak` or `disabled`, a forged signal weakens nothing. The group
stays wrapped, and zypak only adds Spawn `sandbox` sub-sandboxes, which can
do no more than the caller (spawn.md §5). The report marks every
passthrough of this kind `CHECK`, and the manifest's `engine` field gives
the evidence (signature and exec chain).
`chromiumSandbox.browsers = "disabled"` or `"zypak"` keeps every detected
browser wrapped. `apps.<name>.chromiumSandbox` does so for one app.

Launcher-only packages (§5.1.2) are different, because a package's own
attributes never make it trusted. A launcher entry can get an app's
identity, or be left alone because its target is not sandboxed. Both need
every command it runs (main `Exec` and every action) to be one of the
target package's own entries' commands. Then it can do nothing the target's
own entries cannot. Anything more is trusted only when the user's
configuration vouches for the launcher:

* Home Manager's `xdg.desktopEntries` are matched by name. This works only
  for a local-only `makeDesktopItem` output whose entry says what the
  configuration wrote (its commands, `Name`, `Icon` and `Path`).
* `security.flatnix.userLaunchers` is matched by store path.

`preferLocalBuild`, `allowSubstitutes` and the derivation name are declared
by the package and say nothing about who wrote it. The report marks an entry
`CHECK` when it is left alone on package-level facts and the configuration
does not vouch for it.

[`security-tradeoffs.md`](security-tradeoffs.md) has an entry for every
trade-off of this model, with the risk, the default and how to choose. If
you add a trade-off here, add it there too.

Every component keeps these security invariants, and tests check them:

| # | invariant |
|---|---|
| I1 | No sandbox gets a D-Bus socket (session, system or a11y) unless its `/.flatpak-info` and `bwrapinfo.json` are in place. On error the launch is aborted. It never falls back to an unproxied or unidentified bus. |
| I2 | xdg-dbus-proxy always runs inside its own `bwrap` that carries `/.flatpak-info` (Flatpak's `add_bwrap_wrapper` in `common/flatpak-run-dbus.c`). A bare host proxy would make the portal treat the app as a host app. |
| I3 | `/.flatpak-info` is placed with `--perms 0600 --file FD` followed by `--ro-bind-data FD`, never with a bind of a host file. The app can never write to `$XDG_RUNTIME_DIR/.flatpak` or `$XDG_RUNTIME_DIR/.dbus-proxy`. |
| I4 | `--unshare-user --disable-userns` whenever `bwrap` is not setuid, except for the user-namespace profiles below. A seccomp filter is always loaded, and a missing filter file is a hard error. There is never a writable bind on `/`. |
| I5 | Only the store paths in the app's closure and the ones behind the host paths it gets are mounted, never the whole `/nix/store`. Such host paths are drivers, fonts, icons, theme plugins, locales, the entries of `/etc/alsa` and store paths that its grants lead to. The exception is a cli profile with `cli.nixStore = "all"`, where `/nix/store` is bound read-only as a whole (never `/nix/var` except the daemon socket directory with `cli.nixDaemon`). `/run/current-system/sw`, `/run/wrappers` and `/etc/static` are not exposed. The one mount onto store subpaths is FHS mode's read-only tmpfs over `<glibc>/etc` (§6.14). |
| I6 | The `.ref` of the instance stays fcntl-locked for the whole life of the sandbox. The launcher holds the lock until it execs `bwrap`, and `bwrap` holds it from `--lock-file` on. |
| I7 | The environment is built from an allowlist (§6.6). Host variables never pass through unless the allowlist names them. |
| I8 | When the wrapper builder cannot classify something, the result is "sandboxed with the strict profile" or "passthrough with a recorded reason". A wrapper must never run an app unsandboxed while claiming that it sandboxes it. |

There is one exception to I4. A cli profile with
`cli.userNamespaces = true`, or a GUI profile with
`options.userNamespaces = true` (`apps.<name>.allowUserNamespaces`, opt-in
only), omits `--disable-userns`. It loads a flatnix-only seccomp variant
instead of Flatpak's filter:

* `userns` for cli profiles allows namespaces, `chroot` and the mount
  syscalls a nested bubblewrap needs (docs/cli-sandbox.md 5.10).
* `nsnomount` for GUI profiles allows only namespaces and `chroot`. `mount`,
  `umount`, `umount2` and `pivot_root` stay blocked.

Both variants also refuse netfilter configuration, which only a process
with a network namespace of its own can use. `socket(AF_NETLINK, *,
NETLINK_NETFILTER)` fails with `EAFNOSUPPORT`. `setsockopt` of the x_tables
replace and add-counters options at `SOL_IP` and `SOL_IPV6` fails with
`EPERM`. With `multiarch` these rules are left out, like Flatpak's socket
family rules ([seccomp/README.md](../seccomp/README.md)). Seccomp does not
see requests submitted through an io_uring ring. So both variants also
refuse `io_uring_setup`, `io_uring_enter` and `io_uring_register` with
`ENOSYS`, as for `clone3`. This applies with `multiarch` too.

The GUI option exposes more of the kernel. A chrooted process can also hide
or forge its app identity towards services that read
`/proc/<pid>/root/.flatpak-info`.
[Firefox-based browsers](apps.md#firefox-based-browsers) weighs this with
its evidence. Sub-instances that would join such a sandbox's user
namespace (Spawn `EXPOSE_PIDS` or `SHARE_PIDS`) are refused, since
`--assert-userns-disabled` cannot hold there.

Sandboxes for command-line tools (`security.flatnix.cli.*`, a profile with
a `cli` object) use the same launcher and invariants, with the exceptions
in I4 and I5. They add the invariants C1-C5 of
[`cli-sandbox.md`](cli-sandbox.md) §4.5: project-root refusals, no session
access unless granted, private homes hidden from other sandboxes,
read-only project paths and an environment allowlist.

## 2. Components

| path | component | language |
|---|---|---|
| `launcher/` | `flatnix-run` (runtime launcher), `flatnix-spawn`, `flatpak-shim`, `flatnix`, `flatnix-permissions-diff` and `flatnix-profile-tool` (debug: the Rust finish-args parser and a semantic profile check). One Cargo package, crate `flatnix`, with the library module `context` (a port of flatpak-context.c). | Rust |
| `launcher/profile.schema.json` | JSON Schema of the profile | JSON |
| `lib/` | `wrapPackage` and related functions (Nix), curated data in `lib/data/*.json`, and the wrapper builder `flatnix-mkprofile` in `lib/mkprofile/` | Nix, Python (standard library only) |
| `modules/nixos.nix` | NixOS module `security.flatnix` | Nix |
| `modules/home-manager.nix` | Home Manager module | Nix |
| `modules/common-options.nix`, `modules/wrap.nix` | option declarations and the wrap code shared by both modules | Nix |
| `modules/findings.nix`, `modules/updates.nix`, `modules/diagnostics.nix` | the warnings and assertions shared by both modules: what the package lists say about a configuration, the checks against the Flathub database, and the messages | Nix |
| `seccomp/` | port of Flatpak's `setup_seccomp()`, 48 pre-generated `.bpf` files (Flatpak's 16, plus 16 each with the flatnix-only flags `userns` and `nsnomount`) | C, Nix |
| `db/` | Flathub database and scraper | Python, JSON |
| `tests/vm/` | NixOS VM tests | Nix, Python |
| `tests/probe/` | static probe and `compare.py` differential harness | C, Python |
| `tests/flake-checks.nix` | integration checks (seccomp behaviour, database consistency, lib suite, module evaluation, consumer system) | Nix |
| `flake.nix` | wiring | Nix |

The wrapper builder is written in Python (`lib/mkprofile`, standard library
only), not in Rust like the launcher. A wrapper build then needs only
`python3`, not the compiled launcher. The code that rewrites desktop files,
units and key files is also much shorter. The cost is two ports of
`flatpak-context.c` instead of one shared parser. Both mirror Flatpak's own
permission test cases, and the lib test suite runs
`flatnix-run --check-profile` on generated profiles.

The other directories define these interfaces:

* **seccomp**: `seccomp/filters.nix` builds a directory of filters. A file
  is named `base.bpf` or after the enabled flags. The flags are joined with
  `-` in the fixed order `devel, multiarch, bluetooth, canbus`, followed by
  at most one of the flatnix-only flags `userns` and `nsnomount`. Examples:
  `devel.bpf`, `multiarch-bluetooth.bpf`,
  `devel-multiarch-bluetooth-canbus.bpf`, `devel-nsnomount.bpf`.
  `passthru.pathFor { devel = true; ... }` and `passthru.flatpakArch` are
  available. The launcher computes the file name from the context features
  with the same rule (§6.5).
* **db**: `pkgs.callPackage ./db {}` gives a derivation with
  `$out/share/flatnix/{flathub-permissions,flathub-runtimes,desktop-id-index,flathub-permissions.meta}.json`.
  The entry schema is in `db/README.md` (schemaVersion 1).
  `flatnix-mkprofile` reads the JSON files at build time. Nix does not parse
  them at eval time when it wraps packages, because a 4 MB `fromJSON` per
  evaluation is too slow. Only the modules' diagnostic warnings (§4.4) read
  the Flathub database in Nix, when `warnings` is evaluated.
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
  Flathub database, the launcher, the seccomp filters and the override spec.
  Changing the module's `apps.*` rebuilds every wrapper, but each one is a
  tiny runCommand (§5.9).
* **Host state is not baked into wrappers.** GPU, font, icon and other
  host-dependent paths come from `/etc/flatnix/host.json` (§6.4). The module
  generates it and the launcher reads it. So changing drivers or fonts
  rebuilds no wrapper.

## 4. Component specifications

This is a summary. The details are in [interfaces.md](interfaces.md).

### 4.1 `flatnix-run` (launcher)

A Rust binary. Its only dependencies are `libc`, `serde`, `serde_json`,
`wayland-client` and `wayland-protocols` (feature `staging`, for
`wp_security_context_manager_v1`, with the pure-Rust backend). D-Bus calls
use a small built-in blocking client (`src/dbus.rs`). Random IDs come from
`getrandom(2)` through libc. It does not use GLib.

It does this, in order:

1. Parse the CLI. Load the profile and check `schemaVersion`. Load the host
   index files.
2. Refuse to run if `/.flatpak-info` exists or `$XDG_RUNTIME_DIR` is unset.
   Nested use is unsupported, and `bwrap` would fail anyway.
3. Parse the profile's context lists with Flatpak's `flatpak_context`
   semantics (`launcher/src/context/`), including `!x` and `if:x:cond`.
   Evaluate the conditions, compute the bitmasks of shares, sockets, devices
   and features, and compute filesystems and exports. Write the result back
   in keyfile form for `.flatpak-info`.
4. Set up the instance (§6.1), the proxy (§6.7), Wayland (§6.8), X11 (§6.9)
   and the document portal (§6.10). Build the argv (§6.3), then start
   `bwrap` as a supervised child (§6.12).

For debugging, `FLATNIX_DEBUG=1` logs every decision to stderr.
`flatnix-run --print-bwrap-args` prints the argv without side effects
(interfaces.md §2.2).

### 4.2 `flatnix-mkprofile` (build-time)

A Python program in `lib/mkprofile` that uses only the standard library
(§2). The `builder` of every wrapper derivation runs it, and nothing else
creates profiles. After it, a separate program checks the finished wrapper
([security-core.md 3.10](security-core.md#310-the-check-of-a-finished-wrapper)). Its subcommands (interfaces.md §3) are:

* `wrap` does everything for one wrapper.
* `wrap-cli` builds the wrapper of a CLI sandbox.
* `classify` prints only the verdict, as JSON.
* `report` prints the report. `cli-report` prints the one for CLI sandboxes.
* `fhs-launchers` writes the launchers of a `buildFHSEnv` package.
* `parse-finish-args` validates override strings.
* `check-profile` validates the schema and the semantics.

`flatnix-profile-tool` in the launcher package offers `parse-finish-args`
and a stricter `check-profile` through the Rust code, for cross-checking.

### 4.3 `lib/` (`wrapPackage`)

`lib/default.nix` returns, among others, `wrapPackage`, `wrapPackages`,
`mkWrapFn`, `mkProfile`, `resolveAppId`, `parseFinishArgs`, `report`,
`reportWithSections`, `builtinExcludes`, `defaultChromiumSandbox` and
`strictContext`, the CLI sandbox functions `wrapCli` and `mkCliShell`
([cli-sandbox.md](cli-sandbox.md)), and the packages `mkprofile` and
`zypak` (interfaces.md §4). `wrapPackage` builds the wrapper derivation
described in §5 and interfaces.md §4.2.

### 4.4 NixOS module

It re-declares `environment.systemPackages`, `users.users.<n>.packages`,
`services.dbus.packages` (`wrapServicePackages`) and `systemd.packages`
(`wrapSystemdPackages`) with only `apply = map wrap`. This works because
nixpkgs declares no `apply` on them. `lib/modules.nix` merges declarations
and throws only on a second `apply`.

The module also writes `environment.etc."flatnix/host.json"` and the
generation's permission manifest
`environment.etc."flatnix/permissions.json"`. An activation script compares
the manifest with the running system's (`docs/updates.md` §2). When Home
Manager's NixOS module is present, it adds the Home Manager module through
`home-manager.sharedModules`. Options are listed in interfaces.md §5.

Diagnostics are warnings, except where noted. The modules warn about:

* programs started by raw store path (user units, XDG autostart entries)
  that bypass a wrapped package
* `apps.<name>` keys that match no package (with a "did you mean")
* `apps.<name>` entries of an app of which only a launcher is installed that
  fetches the app later and does not use the entry. If the launcher knows
  only a name, the warning asks for the app as a package
  ([troubleshooting.md](troubleshooting.md#an-entry-for-a-deferred-app))
* installed editors, game launchers and admin tools left unsandboxed only
  by the built-in excludes
* `defaultPolicy = "unsandboxed"`
* a Flathub database older than `databaseMaxAgeDays`
* with `permissionChanges.baseline`, apps whose Flathub permissions differ
  from it (`baselineCheck = "error"` makes this an assertion, see
  `docs/updates.md`)

### 4.5 Home Manager module

It re-declares `home.packages` with `apply = map wrap`. Within NixOS it
inherits its defaults from `osConfig.security.flatnix`. Standalone, it uses
its own options and has no host index. The launcher then falls back to
`nix-store -qR` (§6.4).

### 4.6 Tests

These are the flake checks. [CONTRIBUTING.md](../CONTRIBUTING.md) says how
to run them.

| area | checks |
|---|---|
| packages | `launcher` (`cargo test` in the package build), `launcher-probe`, `mkprofile`, `options-doc`, `flatnix-migrate`, `probe` |
| seccomp | `seccomp-filters`, `seccomp-behaviour` (every filter under `bwrap`), `seccomp-sanitizers` |
| Flathub database | `flathub-db`, `db-units`, `db-consistency` |
| profiles and wrapper builder | `profile-schema` (the examples validate against the JSON Schema), `lib-tests` (the wrapper-builder suite: real wrappers of several apps, each profile accepted by `flatnix-run --check-profile`), `report-user-home-grants`, `app-index`, `flatpak-shim-index` |
| module evaluation | `eval-nixos`, `eval-nixos-disabled`, `eval-home-manager-stub`, `eval-home-manager-nixos`, `eval-home-manager-standalone`, `eval-graphics-32bit`, `eval-host-userns`, `eval-landlock-kernel`, `eval-allow-userns`, `eval-broad-grants`, `eval-narrowing`, `eval-host-x11-tcp`, `eval-chromium-sandbox`, `eval-cli`, `eval-desktop-components`, `eval-finish-arg-type`, `eval-flatpak-shim`, `eval-spawn-modes`, `eval-spawn-portal-version`, `eval-fhs-disabled`, `eval-only-listed` |
| Spawn | `spawn-units` (the Spawn tests in the launcher's `cargo test`), `spawn-report`, `spawn-host-portal-check`, `spawn-portal-conflict` |
| Home Manager | `home-manager-standalone`, `report-home-manager-nixos` and `doctor-reads-report` (the real Home Manager, from the checks-only flake input `home-manager`) |
| other modules, library, template | `eval-programs-modules`, `eval-home-manager-firefox`, `eval-library-without-module`, `template-default` |
| consumer system | `consumer` (a minimal NixOS system using the module builds) |

The VM tests enable the module and start wrapped apps, under a headless
compositor where the test needs a display. They run the probe and assert the
invariants of §1. They check the argv of real launches, so there is no
golden-argv suite. `tests/vm/README.md` lists the VM tests, and the header of
each test file says what it checks.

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

Evaluation leaves a package alone, without a wrapper derivation, when any
of these holds:

* The element is not a derivation (`!lib.isDerivation p`).
* `p.flatnixSkip or p.passthru.flatnixSkip or false` is true, unless `p` is
  in `extraPackagesToWrap`. Passthru attributes appear at the top level of a
  derivation. The modules warn about it (§5.6).
* `p` is a wrapper that these settings made. There are three ways to tell:
  * `p.flatnixWrapped` is set and wrapping `p.unwrapped` gives `p` itself
    (same `drvPath` and store path). Evaluation looks at most one wrapper
    deep, so a package that names itself or a cycle as its `unwrapped` is
    wrapped.
  * `p` is one of the module's cli sandbox wrappers (`knownWrappers`, by
    store path).
  * Wrapping `p.unwrapped` with one of `knownWrapFns` gives `p`. Home
    Manager inside NixOS passes the NixOS module's wrap function. The NixOS
    module passes those of its Home Manager users.

  The attribute alone is set by the package and proves nothing, so any other
  element is wrapped. The builder checks its shape (the marker check of rule 4
  below). If it looks like a wrapper, it is passed through (`already-wrapped`)
  and recorded in `foreignWrappers`.
* `p` is Home Manager's aggregate environment. The Home Manager module wraps
  its members (§5.6). It must be named exactly `home-manager-path`. With the
  NixOS module it must also be one of the users' `home.path`
  (`homeManagerPaths`, by store path).
* `lib.getName p` is in the `exclude` list or in the built-in excludes, unless
  `p` is in `extraPackagesToWrap`.
* The app is disabled through `apps.<name>.enable = false` with
  `<name> == lib.getName p`.

Everything else becomes a wrapper derivation. The builder then classifies
the package with the `flatnix-mkprofile classify` rules:

1. Collect desktop entries from `share/applications/**/*.desktop` and
   `etc/xdg/autostart/*.desktop` in every output in `outputsToInstall`. An
   entry *qualifies as an app entry* if it has `Type=Application`,
   `Hidden!=true` and `Terminal!=true`. It must also have `NoDisplay!=true`,
   a `MimeType=` or `DBusActivatable=true`. For example, swayimg ships
   `NoDisplay=true` together with MimeTypes and is still a launchable app.
2. If there are no qualifying entries, the result is passthrough
   (reason `no-gui-entry`). Terminal-only packages (htop, nvim) pass through.
3. **System-component heuristic.** The result is passthrough (reason
   `system-component:<marker>`) if an output has a marker file that starts
   something of the package. Marker files are those in
   `share/wayland-sessions`, `share/xsessions`,
   `share/xdg-desktop-portal/portals`, `share/dbus-1/system-services`,
   `share/polkit-1/actions` (pkexec actions only) and `lib/systemd/system`.
   The file counts if it names one of the package's store paths, or if an
   `Exec*=` program is one of its executables. A portal file also counts if
   its `DBusName=` is a D-Bus service the package ships. An empty or
   unrelated marker file is ignored and recorded in the manifest's
   `ignoredMarkers`.

   These packages are compositors, desktop shells, portal backends and
   privileged tools, which cannot work inside a Flatpak-style sandbox. When
   such a package also has qualifying desktop entries, they stay unsandboxed.
   The build log then warns and the report marks the package `CHECK`.
   `extraPackagesToWrap` overrides this.
3a. **Desktop components** (§5.1.1). These programs need privileges that no
   sandbox gives. With `desktopComponents = "unsandboxed"` the result is
   passthrough (reason `desktop-component`). With `sandboxed` (the default)
   or `extraPackagesToWrap` the package is sandboxed and reported.
3b. **Launcher-only packages** (§5.1.2). A package with nothing but desktop
   entries and icons is grouped by the programs its entries start. This is
   checked before 3a, because a launcher's signals would be its targets'.
4. **Grouping (aggregates).** Every qualifying desktop file is attributed to
   its *owner*, the store path prefix of `realpath(file)`.

   Owners that are flatnix wrappers are left untouched. The marker check
   needs `<owner>/nix-support/flatnix-manifest.json` as the owner's own file,
   and it must say `wrapped`. Every executable, desktop entry and D-Bus
   service that is a real file of that store path must start a program named
   `flatnix-run` with a profile. This checks the shape only. A package can
   pass it with a `flatnix-run` of its own, or with desktop entries linked
   from another package. So an owner whose launch files do not all start this
   build's launcher is recorded in the manifest's `foreignWrappers` (the
   report's `CHECK`). With `extraPackagesToWrap` it is grouped like any owner.

   The package itself is checked the same way before rule 1. If it passes
   through (`already-wrapped`), it is always recorded, because evaluation
   already left alone the wrappers that these settings made
   ([security-tradeoffs.md 5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).

   The remaining owners form *groups*. A normal package is one group, and
   the owner is the package. A buildEnv or symlinkJoin of several apps gives
   several groups, each with its own app ID, profile and closure. A group's
   closure is the sub-closure of its owner, computed from the same
   exportReferencesGraph file. `bin/*` entries are attributed by `realpath`
   in the same way.

   A `bin/*` can be a real file inside the aggregate itself, such as a
   postBuild `wrapProgram` script (`mpv` with scripts, `obs-studio` with
   plugins). It belongs to the group whose desktop `Exec` names it. If no
   desktop file names it and there is exactly one group, it belongs to that
   group. With several groups it is wrapped with the strict profile of a
   synthetic group `org.flatnix.<pname>` named after the aggregate. The
   aggregate's other own files (D-Bus services, units, desktop entries) join
   that synthetic group if no GUI group claims them. Its closure does not
   follow the aggregate's references to other groups' apps.
5. **Built-in excludes** (`lib/data/excludes.json`, by `pname`). These are
   left alone at eval time:
   * terminal emulators
   * desktop shells and DE core (gnome-shell, gnome-session,
     gnome-control-center, plasma-workspace, systemsettings, kwin, mutter,
     xfce4-session, xfce4-panel, xfdesktop, lxqt-*)
   * file managers (nautilus, dolphin, thunar, nemo, pcmanfm)
   * system tools (gparted, gnome-disk-utility, virt-manager, seahorse,
     networkmanagerapplet, blueman)
   * IDEs and editors that are used as CLI tools (vim-full, emacs*, vscode*)
   * Nix and Flatpak tools
   * the FHS-env launchers other than Steam

   The list is data so that users can see it, and the classifier reports it
   too. FHS mode (§5.10) can sandbox FHS-env launchers, but each needs its own
   profile check and VM test first. Steam has both (`vm-steam-fhs`, §9.3) and
   is wrapped.

All of `bin/*` of a GUI package is wrapped, so an app cannot be reached
unsandboxed under another binary name. Packages that are mainly CLI tools
are handled by rules 2, 3 and 5.

#### 5.1.1 Desktop components

A desktop component is part of the session itself: a bar, shell, dock,
launcher, notification daemon, OSD, lock screen, display configuration tool,
on-screen keyboard or portal backend. Sandboxing it may break it, because it
needs what a Flatpak-style sandbox withholds. The compositor hides the
privileged Wayland globals from security-context clients, and the D-Bus
proxy lets no app own session-infrastructure names.

The built-in excludes name a few such programs. Everything else is detected
from generic signals and never from program names (`component.py`). Only
owners (§5.1 rule 4) with qualifying entries are examined, and only their
own files count. There are three signals.

**Privileged Wayland clients.** The scan starts at the owner's executables
and the `Exec` targets of its entries. It follows wrapper scripts and binary
wrappers (store paths of executables they name, at most 4 hops) and the
`DT_NEEDED` closure of every ELF it reaches (resolved through `DT_RUNPATH`).
It searches the `.rodata` sections for the interface names of the
privileged globals that sway hides from security-context clients. This is
the set `vm-wayland` checks. The names form six capability families:

* layer shell
* session lock
* window management (foreign toplevel, workspaces)
* screen capture
* output control (output management, power, gamma)
* input injection (virtual keyboard/pointer, input method v2, transient
  seat)

Client code of two or more families marks a component. Names count in full
in a file reached as a program: the owner's executables, its entries' `Exec`
targets and the programs their wrappers exec. They also count in full in a
library of the owner's own outputs or of the same package as the program
that loads it. A library of another package adds at most one family, and
only one the programs did not already have.

Some names are not enough or are ignored:

* One family is not enough, because toolkits and apps compile in optional
  support for one protocol. For example, gpui-based Zed and KDE apps through
  LayerShellQt carry the layer shell.
* Toolkit libraries are not the app. gtk-layer-shell (>= 0.10) and
  gtk4-layer-shell (>= 1.1) implement both the layer shell and the session
  lock. Every GTK app that links them would otherwise count two families, among
  them terminals, editors and viewers in nixpkgs. The catch is a component
  whose second family comes only from such a library and that ships no session
  unit or service. It is not detected and so is sandboxed.
* Hidden globals that ordinary programs bind are not signals. These are
  `zxdg_output_manager_v1` (GTK 4, Qt 5, SDL 3, Electron), keyboard shortcuts
  inhibit (GTK 4, SDL 3, Electron), wlr/ext data control (Qt 6's
  QtWaylandClient and mpv use it for the clipboard), security context
  (sandbox engines) and DRM lease (VR runtimes).
* Protocol catalogs are ignored. The Rust `wayland-protocols` crates compile
  the client code of a whole protocol collection into every program that
  uses them. Tauri apps carry every staging and wlr protocol this way. A file
  counts as a catalog if it also carries an interface that no current client
  binds (Weston's fullscreen shell and input method v1, the deprecated wlr
  input inhibitor) or that only sandbox engines bind (security context).

The scan reads at most 400 files per package and only `.rodata`, or the
whole file when there are no section headers. Results are cached per file
within one build. It takes tenths of a second for Qt, GTK and Electron apps.
A crafted file cannot make it slow. The section ranges are clamped, sorted
and merged, so each byte is searched once. At most 256 MiB are searched per
file and 1 GiB per package. At most 256 `DT_NEEDED` entries and 64 `RUNPATH`
directories are looked up per ELF. The evidence names the chain from the
owner's own program to the file and marks files of other packages.

In FHS mode (§5.10) the package's bubblewrap scripts never run in the
sandbox. The programs that a script's runScript runs inside the FHS root
take its place, as for the X11 detection (wayland-only.md §2.6). They count
in full like any program the owner runs (security-tradeoffs.md 7.4).

**Session units.** This is a systemd user unit in any unit directory whose
commands start the owner's programs. It must name
`graphical-session.target`, `graphical-session-pre.target` or a
`wayland-session*.target`. The keys are `PartOf=`, `BindsTo=`, `Requisite=`
or `Requires=` in `[Unit]`, or `WantedBy=`, `RequiredBy=` or `UpheldBy=` in
`[Install]`. A unit present in several unit directories is listed once.

Two kinds of unit are not a signal:

* An app's D-Bus-activated or single-instance service that is started on
  demand, such as a file manager's `FileManager1` unit or a terminal's
  `app-<id>.service`. Its `BusName=` is not a session-infrastructure name
  (below). It is also one of the owner's own names, or the unit is the
  `SystemdService=` of one of the owner's activation files. An own name is a
  desktop ID without `.desktop` or the `Name=` of an activation file.
* A service started by a socket of its own, such as a terminal's server. The
  owner ships `<name>.socket`, or the unit has `Requires=`, `BindsTo=` or
  `Requisite=` with `%N.socket` or `<name>.socket`. This holds even when its
  `[Install]` names the session.

**Session-infrastructure D-Bus services.** This is a session D-Bus service
whose `Exec=` or `SystemdService=` starts the owner's programs, for one of
these names: `org.freedesktop.Notifications`,
`org.kde.StatusNotifierWatcher`, `org.freedesktop.ScreenSaver`,
`org.a11y.Bus` or `org.freedesktop.impl.portal.*`. No Flathub app owns any of
them, and a lib test checks this against the Flathub database.
`org.freedesktop.secrets` is not a signal, because KeePassXC and Enpass own
it sandboxed on Flathub.

With `desktopComponents = "sandboxed"` (the default) a component is
sandboxed like any other app. The build log names it with the `exclude`
entry that exempts it. The report lists it in the section
`CHECK: Sandboxed: desktop components` (`sandboxedComponents` in
report.json, which `flatnix doctor` reads).

With `desktopComponents = "unsandboxed"` a component package passes through
(reason `desktop-component`), and its qualifying entries are listed as
staying unsandboxed. In an aggregate, a component owner is excluded like an
excluded package (§5.1 rule 4). An aggregate whose entries all belong to
components passes through with the same reason.

When several files contribute, the Wayland evidence states the families
once and then the families each file added. The manifest's
`desktopComponents` records the mode. For each detected owner it has the
evidence, the package name for `exclude` and whether it ended up sandboxed.
The report lists the sandboxed and the unsandboxed ones in separate
sections.

#### 5.1.2 Launcher-only packages

A launcher is a package whose outputs hold nothing but `share/applications`,
`share/icons`, `share/pixmaps` and `nix-support`. `makeDesktopItem` and Home
Manager's `xdg.desktopEntries` build such packages. This is decided before
the desktop-component signals (§5.1.1), which would otherwise read a foreign
`Exec` target's signals as the launcher's. Each `Type=Application` entry is
classified by the program its `Exec` starts. The target's package is
classified as if it were installed itself, with the user's `apps.<pname>`
entry for it. The spec carries that entry as `launcherOverrides` for
local-only packages and user launchers.

An entry *repeats the target's own commands* when this holds for every
`Exec` line, the main one and every `[Desktop Action]`:

* It has no `env` prefix.
* It starts the very program (same `realpath`) of one of the target
  package's own desktop entries or actions.
* Its arguments are the same, apart from the file field codes
  `%f %F %u %U`.

A line with any other field code never matches. The desktop expands `%c` to
the entry's `Name`, `%i` to `--icon <Icon>` and `%k` to the entry's path, all
chosen by the launcher. The deprecated codes are desktop-specific. An entry
that matches can do nothing the target's own entries cannot.

An entry is *written by the configuration* (`spec.package.userLauncher`)
when the module vouches for it in one of two ways:

* The package is in `security.flatnix.userLaunchers` (compared by store
  path).
* In the Home Manager module, it is a local-only derivation named
  `<key>.desktop` for a key of `xdg.desktopEntries`. Home Manager builds each
  with `makeDesktopItem { name = <key>; }`. The entry's desktop ID must be
  `<key>.desktop`, and the entry must say what that key configures
  (`spec.package.userLauncher.expect`). That means exactly the same `Exec`
  for the entry and each action (no other action has an `Exec`), and the same
  `Name`, `Icon` and `Path`. `settings` override the options, as in
  `makeDesktopItem`.

  The commands may use no field code but `%f %F %u %U %c %i`. With `%c` or
  `%i` the entry may have no translated `Name`/`Icon`. So a package that only
  takes the name runs nothing but the configuration's commands.

Package attributes such as `preferLocalBuild`, `allowSubstitutes` and the
derivation name are never trusted, because any flake or overlay package
built with a trivial builder has them. The one package attribute that still
decides anything is `passthru.flatnixSkip` (§5.6), and the modules flag it.
An entry that is named like a configured one but says something else is
classified as any other (rule 5), and the report says why.

1. The target is excluded, a system or desktop component, disabled, or
   unmatched under `defaultPolicy = "unsandboxed"`. The entry is left alone
   (reason `launcher:<reason of the target>`) if it repeats the target's own
   commands or the configuration wrote it.

   A target without desktop entries of its own can still have
   desktop-component signals (§5.1.1), such as a shell or bar its runtime
   starts. Under `desktopComponents = "unsandboxed"` it is a desktop component
   too. The entry is left alone (`launcher:desktop-component`) if the
   configuration wrote it, or if every command starts one of the target's own
   programs with no arguments but `%f %F %u %U`. The report also lists
   components left alone this way under the desktop components. Under the
   default `sandboxed` the entry is not left alone, and the report says the
   component is sandboxed.
2. The target is already a flatnix wrapper. The entry is left alone
   (`launcher:already-wrapped`) if every command starts one of the wrapper's
   programs, which sandbox themselves, or if the configuration wrote it. The
   report does not list these as unsandboxed.
3. The target is an app (its classification is `wrapped`). The entry is
   sandboxed as that app, with its metainfo, desktop IDs, Flathub entry,
   `apps` entries and closure. This needs one of two things. The entry repeats
   the commands of one of the app's groups and gets that group's identity. Or
   the configuration wrote it, and it gets the group whose entry or program
   starts the same file. A Home Manager entry for `gnome-calculator` is
   `org.gnome.Calculator` from Flathub, whatever the entry is called.

   No app-ID alias file is written, because the target package ships one and
   two would collide in `buildEnv`. For the same reason the entry's profile
   and closure are `share/flatnix/<appId>@<desktop ID>.profile.json` and
   `.closure`, not `<appId>.profile.json`. The desktop ID is written without
   `.desktop`. Characters other than `[A-Za-z0-9._-]` become `_`, and a short
   hash of the ID is then appended. The app and every other entry for it ship
   their own files, and Home Manager installs its entries with `hiPrio`. So an
   entry's file of the same name would silently replace the app's.

   The permission manifest (§7, `flatnix-permissions-diff`) reads these
   profiles like any other. The same sandbox counts once. A different one,
   from an entry that starts another build of the app, is listed apart under
   `<appId> (<package>)`.

   The app index (§6.15) and `flatnix info <appId>` take the app's own profile
   first. For an app without one they take the first of the launcher entries'
   profiles, but only if all of them hold the same sandbox. That means the
   same closure and the same profile apart from the entry's default command,
   desktop files and closure path. `flatpak run <appId>` without `--command`
   then runs that entry's command, and `flatnix info` warns about it. If they
   differ, the app index records the app ID as ambiguous and `flatnix info`
   refuses. So a package cannot win the lookup with a file name that sorts
   first. Two packages whose own profiles name one app ID fail the build
   instead (§6.15). A profile that names another app ID is refused.
4. The configuration wrote the entry, and the target is glue. Glue is a
   program found through `PATH`, or a store path without an app identity that
   holds one file or nothing but `bin/`, `sbin/` and `libexec/`
   (`writeShellScript`, `writeShellScriptBin`, a small compiled helper). The
   entry is left alone (reason `user-launcher`). The configuration is trusted
   (§1), and a program without desktop entries is not sandboxed when run from
   a terminal either. A glue script that starts a package with an app identity
   by store path is flagged `CHECK` in the report, because that app runs
   unsandboxed through it. Call the installed, wrapped program by name
   instead.
5. Anything else, such as an action or arguments of its own, another program
   of the package, an `env` prefix or a shell. The entry is wrapped as the
   launcher package's own app. It never takes a Flathub identity from its own
   names (`appid.resolve(adopt=False)`), because they would only corroborate
   the target's program. It is usually `synthesized`, strict and marked
   `CHECK` as an unknown app. `apps.<id>.appId` or `userLaunchers` gives it an
   identity.

The report lists every entry left alone under `Unsandboxed: launcher
entries`, with all its `Exec` lines (store hashes elided) and why. The
heuristic alias adoption of §5.2 step 5 is not involved: rule 3 uses the
target package's own resolution, never a guessed Flathub match.

### 5.2 App ID resolution (per group)

Each step yields candidate IDs, which are looked up in the Flathub database
(direct key, `byMetainfoId`, `byDesktopId`). The first step with a database
hit wins, except that steps 2 to 4 need corroboration (below).

`eolRebase` never moves a match to another ID. A package that matches an ID
with an `eolRebase` keeps that ID. A match is a rename
(`match.eolRebasedFrom`) only when the package itself declares the ID that
Flathub rebased to it (`docs/updates.md` §3).

| step | source | notes |
|---|---|---|
| 1 | per-package override: `apps.<name>.appId` (matched by `pname`) or `wrapPackage { appId = …; }` | An explicit ID always wins, also when it is not in the Flathub database. Its permissions come from the database if it is there, else it is strict. |
| 2 | metainfo `<id>` (strip `.desktop`), `<launchable type="desktop-id">` and `<provides><id>` from `share/metainfo/*.xml` and `share/appdata/*.xml` of the group | The component `type` should be `desktop-application` or `desktop`. Other types are ignored. `<replaces><id>` only marks a rename and is never an identity. |
| 3 | desktop file basenames of the group (primary first), through `byDesktopId` and the prefix match | |
| 4 | curated alias table `lib/data/aliases.json`: `{ "byPname": {...}, "byDesktopId": {...}, "byBinary": {...} }`, e.g. `firefox → org.mozilla.firefox`, `element-desktop → im.riot.Riot`, `chromium-browser.desktop → org.chromium.Chromium` | Lookup order: `<pname>@<release line>`, the pname, the desktop IDs, the programs (`appid.alias_keys`). The release line is the letters a version ends with (`153.9.0esr` → `esr`). `thunderbird@esr → org.mozilla.thunderbird_esr` tells thunderbird-esr from thunderbird, which share the pname. No derivation name contains `@`. |
| 5 | heuristic, any of: lowercase desktop basename or bin name == lowercase last ID component, or == database `command`, or ∈ `desktopIndex.byBinary`, or normalised `meta.homepage` == `apps.*.homepage` | Never adopted (see *Heuristic matches* below). Candidates are recorded in `match.heuristicCandidates`, and the report marks the group `CHECK`. |
| 6a | unmatched, own ID: the first valid reverse-DNS ID from step 2 or 3 (≥3 elements, valid per `xdp_is_valid_app_id`) that passes the checks below | Strict profile. The ID must not be a Flathub app's ID (a database key or in the desktop-ID index) or lie above one. It must not lie in a reserved bus-name namespace or touch the desktop shells' bus names. |
| 6b | unmatched, synthesised: `org.flatnix.<sanitized pname>` | Strict profile. To sanitise, every char outside `[A-Za-z0-9_-]` becomes `_`. A `_` is prefixed if the name starts with a digit or is `cli` or `run`, because `org.flatnix.cli.*` holds the cli sandboxes and `org.flatnix.run.*` the runs of `flatnix run`. An empty name becomes `app`. The ID is truncated to 255. |

Using the package's own ID (step 6a) keeps `DBusActivatable=true` and
GApplication single-instance working. The app owns `<its id>`, which
`--own=<appId>.*` and the implicit own of `<appId>` allow. The portal finds
`<id>.desktop` without an alias.

At launch, `flatnix-run` refuses an own ID (exit 126) while a real Flatpak
with that ID is installed in a Flatpak installation (user, system,
`installations.d`). It would share that app's `~/.var/app/<id>`,
`$XDG_RUNTIME_DIR/app/<id>` and permission-store entries. A Flathub match
(steps 2 to 4) or an explicit `appId` with the ID of an installed Flatpak
does share them. The launch, `flatnix-run --show-permissions` and
`flatnix info` then print one warning that says so
([trade-off 4.5](security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id)).

`flatnix run` (spec `imperativeRun`, `lib/wrapPackage.nix` `wrapImperative`)
skips steps 2 to 6b, because the package comes from an arbitrary flake.
Without an explicit `appId` (`--app-id`, step 1) every group gets
`org.flatnix.run.<sanitized pname>` and the strict profile
([trade-off 5.7](security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation)).

**Own IDs and the session bus (security).** The session-bus proxy lets
every app own, and therefore talk to, `<appId>.*` and
`org.mpris.MediaPlayer2.<appId>.*`. Flatpak does the same. A `.*` rule also
matches `<appId>` itself. That is harmless for a Flathub ID or an ID the
user chose, but not for an ID that only the package chose (step 6a). A
package that ships `org.freedesktop.systemd1.desktop` would get
`--own=org.freedesktop.systemd1.*`. It could then call methods of the
systemd user manager, and `StartTransientUnit` runs a command on the host.
The same holds for `org.freedesktop.Flatpak` and every other host service
whose name lies below the chosen ID. So flatnix checks an own ID in five
ways:

* **Reserved namespaces.** Step 6a never adopts an ID equal to or below
  `org.freedesktop`, `org.a11y`, `org.mpris`, `org.gtk` or `org.flatnix`.
  These belong to the bus and freedesktop.org specifications, the
  accessibility bus, GLib/GTK's own services and flatnix's synthesised and
  cli IDs. `flatnix-run` also refuses a profile whose unverified ID (match
  source not `flathub`, method not `override`) lies in one. So an older or
  hand-written profile cannot do it either. The only exceptions are
  flatnix's own `org.flatnix.<name>` and `org.flatnix.run.<name>`
  (synthesised) and `org.flatnix.cli.<name>` (cli) IDs.
* **Above a Flathub ID.** Step 6a never adopts an ID that is a dotted
  prefix of a Flathub app's ID, such as `io.github.user` above
  `io.github.user.App`. Owning `<id>.*` would take that app's
  single-instance and `DBusActivatable` names.
* **Desktop shells' names.** `lib/data/escape-bus-names.json` lists the
  desktop shells' and compositors' services that run code or inject input
  for their caller, such as `org.gnome.Shell`,
  `org.gnome.Mutter.RemoteDesktop`, `org.kde.KWin` and `org.kde.plasmashell`.
  Step 6a never adopts an ID whose subtree `<id>.*` covers a name in it, or
  that lies below one (`org.gnome.Shell.Foo`). A shell serves all its names
  on one connection, so talking to any of them reaches its extension or
  scripting API. §5.3 uses the same list to drop such grants from the Flathub
  layer, and `lib/mkprofile` and `flatnix-run` read it from the same file.
  `flatnix-run` refuses an unverified profile with such an ID, as for the
  reserved namespaces. Unlike the two launch-time checks below, this also
  covers a shell that starts or restarts after the app.
* **Names owned at launch.** For an unverified ID, `flatnix-run` lists the
  names on the session bus before it starts the proxy. It refuses the launch
  (exit 126) if another program owns a name equal to or below `<appId>` or
  `org.mpris.MediaPlayer2.<appId>`. Another instance of the same app is
  allowed. Its sandbox's `/.flatpak-info` names the same ID. This catches
  desktop services in any namespace without a list of them, such as a package
  that claims `org.kde.KWin` or `org.gnome.Mutter` while that service runs.
* **Names the bus starts on demand.** A host service that is not running
  yet is reachable too. A method call to an activatable name makes the bus
  start its program outside any sandbox. So `flatnix-run` also asks for the
  activatable names (`ListActivatableNames`). It refuses the launch (exit
  126) if one equal to or below `<appId>` (or the MPRIS name) has a D-Bus
  service file whose `Exec` is not a launcher with a profile of the same app
  ID (`<launcher> --profile <P> -- ...`, as the wrapper writes it).

  The service files are looked up where the bus looks for them, in its
  order. These are the `<servicedir>`s and `<standard_session_servicedirs/>`
  of the session bus configuration (`/usr/share/dbus-1/session.conf`, else
  `/etc/dbus-1/session.conf`) and of the files it includes (`<include>`,
  `<includedir>`). The standard directories are read from the launcher's
  environment (`$XDG_RUNTIME_DIR`, `$XDG_DATA_HOME`, `$XDG_DATA_DIRS`,
  `/usr/share`). On NixOS this includes the directories of
  `services.dbus.packages`.

  As in the bus, a name's file in an earlier directory shadows one in a later
  directory. A name with no service file counts as another program's, and the
  launch is refused. It is also refused when the launcher cannot read a service
  file, or list a service directory, that comes earlier in the order and may
  shadow the name's file. The bus may run with other groups than the launcher.
  Entries that nothing can open, such as a dangling symlink in a Flatpak export
  directory, are skipped, as the bus skips them.

Both launch-time checks fail closed. The launch is refused when a session
bus takes the connection but does not complete it (authentication or `Hello`
fails or times out). It is also refused when the bus does not answer
`ListNames` or `ListActivatableNames` (an error reply, a timeout, a
malformed reply). If there is no session bus to connect to (no address, no
socket at the address, or nothing listening on it), the launch goes on
without one. The sandbox then gets no bus proxy, so a bus that comes up at
that address later stays out of the app's reach.

A refused own ID falls back to the next own ID or to 6b
(`org.flatnix.<pname>`). The manifest lists it once, with the reason, as
`refusedOwnIds` (`{id, reason}`). The report marks the group `CHECK`,
because a GApplication or KDBusService program still registers that ID at
start and exits when the proxy refuses it. To keep the package's own ID
anyway, set `apps.<name>.appId`.

**Own IDs that differ only in case.** Flathub's build sometimes changes the
case of an upstream ID. meld is `org.gnome.Meld` upstream and in nixpkgs, and
`org.gnome.meld` on Flathub. The program still asks the bus for its upstream
ID (its GApplication ID), and D-Bus names are case-sensitive. The implicit
`--own=<appId>.*` does not cover it, so the app could not start as a single
instance.

So when the app ID comes from a Flathub match (steps 2 to 4) or an explicit
`appId` (step 1), flatnix looks at the package's metainfo, launchable,
provides and desktop IDs. Each one that equals the app ID apart from case
gets `--own-name=<that ID>.*`, as the layer `nix-own-id:<that ID>`. It is
part of the identity, so it applies with `replacePermissions` too. The report
lists it as a `NOTE`. The variant is skipped in these cases:

* It is or was a Flathub app's ID, or lies above one.
* It lies in a reserved namespace.
* It covers or lies below a desktop shell's name.
* It is no valid app ID.

IDs that differ in more than case are never granted. A package can declare any
ID, and only the case-only rule ties the name to the app ID the database or the
user chose. An app whose upstream ID Flathub renamed in another way needs
`apps.<name>.permissions = [ "--own-name=<ID>" ]`. The manifest lists such IDs
as `declaredIdsNotOwned`, and the report marks each with a `CHECK` that names
that grant. They are the package's metainfo IDs and primary desktop ID that
neither `<appId>.*` nor the final profile lets the app own. Left out are IDs
that are never granted: an invalid ID, another Flathub app's ID, one in a
reserved namespace and a desktop shell's name.

**Residual risk.** Two cases remain:

* A service that is not in the escape list and starts after the app, so was
  neither owned nor activatable at launch. The app could own (squat) its
  name first.
* Two unmatched packages with the same `pname` get the same synthesised
  ID, and so share `~/.var/app/<id>` and portal permissions.

Both need a package that the user chose to install. Review the report's
`CHECK` lines for unknown apps, and give important unmatched apps an
explicit `apps.<name>.appId`.

**Heuristic matches (security).** Step 5 and longest-dotted-prefix
matching are disabled. They gave unrelated packages another app's identity
and its Flathub grants. For example, a binary named `drive` matched
`io.kapsa.drive` and got `filesystems=host`. Such groups fall through to step
6 (own ID or synthesised, strict profile). To match a real app, add an entry
to `lib/data/aliases.json` or set `apps.<name>.appId`. The `match.method`
enum still lists `heuristic`, but the builder never produces it.

**Corroboration (security).** A package chooses its desktop file names,
metainfo IDs, program names and `pname`. So a package that ships
`com.visualstudio.code.desktop` would otherwise get that app's identity and
Flathub grants. flatnix counts four signals that can name a Flathub app
(`appid.SIGNALS`), each once:

| signal | the package's | names the app when |
|---|---|---|
| `id` | metainfo, launchable, provides and desktop IDs | one is the app's ID in the database or the desktop-ID index, or a `byDesktopId` alias of it |
| `program` | program names: desktop `Exec` programs, `bin/*`, `meta.mainProgram` | one equals the entry's `command`, a binary the desktop-ID index lists for the app, or the app ID's last component, or is a `byBinary` alias of it |
| `pname` | Nix package name | it is a `byPname` alias of the app (also as `<pname>@<release line>`), or equals one of the names in the `program` row |
| `homepage` | `meta.homepage` | normalised, it is the app's homepage in the desktop-ID index |

Names are compared case-insensitively. A leading `.`, a `-wrapped` suffix,
launcher suffixes such as `-wrapper` and `.sh`, and the word separators `-`,
`_` and `.` are ignored, so `orca-slicer` is `OrcaSlicer`. A hit of steps 2
to 4 is adopted only when a signal other than the one that made the hit
names the app too. For steps 2 and 3 that is any but `id`. For step 4 it is
any but the alias table's own. For example, the package that ships
`net.davidotek.pupgui2` is `protonup-qt`, and both name the same homepage
([trade-off 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).

Otherwise the hit is only a candidate (`match.heuristicCandidates`, `CHECK`
in the report). The ID belongs to Flathub, so step 6a does not take it
either, and the group gets `org.flatnix.<pname>` (6b). An explicit `appId`
(step 1) needs no corroboration.

**Confirmed IDs (security).** An adopted match is *confirmed* when three of
the four signals name it (`appid.CONFIRMING_SIGNALS`), or when the ID is
the user's (step 1). Any three include `pname` or `homepage`, which the Nix
expression sets. The other two come from the upstream sources.

The match of an unconfirmed ID keeps its Flathub grants except the
identity-gated ones. These are `filesystems` `home`, `host`, `host-os`,
`host-root`, `host-etc`, `xdg-config`, `xdg-data`, `~/.config`, `~/.local`
and `~/.local/share` in any mode, and `--device=all`. Instead of
`--device=all` it gets `--device=dri`, under the same conditions.

The `nix-unconfirmed-id` layer withholds them. It comes right after the
layers the identity brings (the Flathub entry, `nix-overrides:<id>`,
`nix-own-id:<id>`) and before narrowing and the user's `apps.<name>` layers,
which can grant them again. The manifest lists the signals
(`identitySignals`), `identityConfirmed` and what was withheld
(`identityWithheld`). The report says `CHECK: app ID <id> not confirmed` with
the `apps.<name>.appId` line that confirms it.

All four signals come from the package. This stops accidental claims and
makes a false one harder, but it proves nothing. The grants that let an app
run code on the host are filtered regardless (§5.3).

**Primary desktop file.** Each group has one. It decides the step-3 order, the
alias file and `command.default`. The first rule that tells two files apart
decides:

1. the desktop file named by a metainfo launchable
2. basename == metainfo ID
3. Exec program basename == `meta.mainProgram`
4. visible (NoDisplay!=true) over hidden
5. lexicographic order

**Multi-.desktop packages.** There is one profile per group, keyed by the
primary app ID. All other desktop files of the group share it. LibreOffice's
writer, calc and the rest all run as `org.libreoffice.LibreOffice`. Flatpak
does the same with `<appid>.*.desktop` exports.

`defaultPolicy = "unsandboxed"` turns steps 6a and 6b into passthrough
(reason `unmatched`). With the default `strict`, an unknown app that needs
more would fail silently. So the report marks every such group (`own-id` or
`synthesized`, strict source) that no `apps.*` entry touches with
`CHECK: unknown app sandboxed with the strict profile (no network, no bus
names, no host files)`.

### 5.3 Permission merge (mkprofile)

The layers are in Flatpak order. Each layer is a context in Flatpak
semantics, and merging follows `flatpak_context_merge`. A later `!x` cancels
an earlier `x`. A later filesystem mode replaces an earlier one. Bus
policies are replaced per name.

1. **Base**: the Flathub database entry (`context`, `sessionBus`, `systemBus`,
   `environment`, `policy`, `usb`, `dconf`) if matched. Otherwise the
   strict context:
   `shared=ipc; sockets=wayland;fallback-x11; devices=dri;` with nothing else.
   This gives a window, GPU and X11 MIT-SHM. There is no network, audio, file
   access or bus name. Files come through the FileChooser and Documents
   portals. GLib and GTK use portals automatically because `/.flatpak-info`
   exists. With `replacePermissions = true` the base is an empty context.
2. **Runtime environment**: not merged, unlike Flatpak. The
   runtime `[Environment]` describes the runtime's `/usr` layout, which
   flatnix does not have. Nix wrappers set their own environment.
3. **nix-overrides**: `lib/data/nix-overrides.json`
   `{ "<appId>": ["--allow=multiarch", ...] }`. These are flatnix's own
   adjustments for nixpkgs builds. For example, apps that ship i686 parts
   (Steam, Wine) get `multiarch`. Without it the filter kills the first i386
   syscall (`seccomp/README.md`).

   Generated layers follow: `nix-fhs:multiarch` (§5.10), the
   `nix-zypak:`/`nix-electron:`/`nix-chromium:` layers (§5.9) and
   `nix-userns:pipewire` for an app with
   `apps.<name>.allowUserNamespaces`. The last one withholds every PipeWire
   socket in the runtime directory (`xdg-run/pipewire-*`,
   `/run/user/<uid>/pipewire-*`) that the layers above grant, in any mode.
   Otherwise a chrooted app could hide or forge its identity towards PipeWire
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
     `fallback-x11`. X11 is then granted only `if:!has-wayland`, evaluated at
     launch. Apps without `wayland` keep X11.
   * `deny` removes `x11` and `fallback-x11`.

   When `wayland-preferred` comes from the global option and not from a per-app
   key, an app can keep its X11 as declared. It needs evidence that it supports
   only X11 (docs/wayland-only.md §2.6). All three of these must hold:
   * No file carries xdg-shell client code (`xdg_wm_base` in `.rodata`, see
     `component.ExecScanner.wayland_window`). These files are searched:
     * the programs of the group (bins and entry `Exec` targets, through the
       programs their wrappers exec)
     * the libraries in their `DT_NEEDED` closure, or named for `dlopen()`
       and found in a `RUNPATH`
     * the ELF files of the package of such a program
     * the shared objects under `lib/` of the package of such a library
     * the shared objects in a library directory that a wrapper of the group
       names
   * That search was complete.
   * A program of the group, an ELF file of its package or a library
     directly in its `DT_NEEDED` list imports an X11 connection call. These
     are `XOpenDisplay`, `xcb_connect` and the X Toolkit's, undefined in
     `.dynsym` (`ExecScanner.x11_client`).

   Then the profile's `options.x11` becomes `flatpak` and the report has a
   `NOTE: X11 kept`. In every other case the grant is rewritten.

   The layer only takes grants away. It never adds `wayland` and sets no
   toolkit-specific variables or arguments, so an x11-only app gets Wayland
   only from `apps.<name>.permissions`. It runs after the user layer, so an
   explicit `--socket=x11` is rewritten too. Only the per-app key keeps raw
   X11.

The profile, the report and `/.flatpak-info` all come from this final
context. The launcher refuses a profile whose context contradicts its
`options.x11`, and applies the policy once more after runtime overrides.

Filters run after the merge. Each removed item is recorded in
`match.dropped` with a reason.

**Host-escape grants.** These are removed from layer 1 (the Flathub entry)
only. Overrides are the user's explicit choice. The names are context.py
`ESCAPE_BUS_NAMES`, read from `lib/data/escape-bus-names.json`. The locations
are `PERSIST_LOCATIONS`, read from `lib/data/host-exec-locations.json`, which
says for each group why its contents run. Absolute paths in a home directory
are compared in their `~/` spelling (context.py `home_spelling`). The engine
sockets are matched before that, on the path as granted.

* Session-bus `talk` or `own` of one of these names, of a name below it, or
  of a wildcard covering it:
  * `org.freedesktop.Flatpak` (Development.HostCommand,
    `flatpak-spawn --host`) and `org.freedesktop.systemd1` (transient units)
  * desktop-shell and compositor services that run code or inject input for
    their caller:
    * `org.gnome.Shell`, whose connection also serves
      `org.gnome.Shell.Extensions` (installs and enables extensions, which
      gnome-shell runs unsandboxed)
    * `org.gnome.Mutter.RemoteDesktop` and
      `org.cinnamon.Muffin.RemoteDesktop` (keyboard and pointer input into any
      window)
    * `org.kde.KWin` and `org.kde.kwin` (KWin scripts call D-Bus as KWin)
    * `org.kde.plasmashell` (`evaluateScript`) and `org.Cinnamon`
    * `org.kde.klauncher5`/`6` and `org.kde.krunner` (start programs)
  * file managers, which copy, move or run any file: `org.gnome.Nautilus`,
    `org.Nemo`, `org.xfce.Thunar` and `org.xfce.FileManager`
  * terminals, which run commands: `org.gnome.Terminal`, `org.kde.konsole`,
    `org.kde.yakuake`, `org.gnome.Ptyxis`, `app.devsuite.Ptyxis`,
    `org.gnome.Console`, `org.xfce.Terminal5`, `org.guake3.RemoteControl`,
    `com.gexperts.Tilix`, `net.tenshu.Terminator2` and
    `io.elementary.terminal`
  * `org.kde.dolphin` and `org.kde.kate`, whose embedded Konsole part serves
    `runCommand` on their connection

  Each name also covers its instance names. These are KDBusService's
  `<name>-<pid>` (the default of Konsole, Dolphin and Kate) and Terminator's
  per-display `<name><32 hex digits>`. A wildcard such as `org.kde.*=own` (15
  KDE apps, used for tray icons) or `org.gnome.Shell.Screenshot` is removed
  too. The other names these processes serve on the same connection are not
  removed here. The launcher narrows a grant of one of them to that service's
  own objects (§6.7, "Grants of names that share a desktop shell's connection
  are narrowed").
* The `session-bus` and `system-bus` sockets. Also, in any mode, the
  filesystems that reach them or the sockets of the compositor and the
  accessibility bus directly (context.py `_RAW_SOCKET_RE`): `xdg-run/bus`,
  `xdg-run/wayland-*`, `xdg-run/at-spi` and their `/run/user/<uid>/`
  spellings.
* `own` of a name in `org.freedesktop.portal.*`,
  `org.freedesktop.impl.portal.*` or `org.a11y.Bus`, or of a wildcard over
  one (context.py `REFUSED_OWN_NAMES`), with a `refused:` reason. This one is
  refused in every layer. An override that grants it fails the build, and the
  launcher refuses a profile or an app ID that owns one. Both read the names
  from `lib/data/shared-lists.json`.
* Filesystems naming docker, podman, libvirt, containerd, incus or lxd
  sockets or the user manager's `xdg-run/systemd`.
* Compositor IPC sockets in any mode (context.py `_COMPOSITOR_IPC_RE`), and
  their `/run/user/<uid>/` spellings: Hyprland's `xdg-run/hypr`
  (`dispatch exec`), sway's `xdg-run/sway-ipc.*` (`exec`), niri's
  `xdg-run/niri.*` (`spawn`) and i3's `xdg-run/i3` (`exec`). `connect()` works
  on a read-only bind. Absolute spellings are compared after
  `canonical_host_path`, so `/var/run/user/<uid>/...` counts too.
* Writable (`rw`, `create`) grants of a location whose contents host programs
  run or load. A grant of the location, below it, or between it and its base
  directory counts (context.py `PERSIST_LOCATIONS`, `_PERSIST_ANYWHERE_RE`).

  In `xdg-config` (or `~/.config`):
  * session and desktop: `autostart`, `autostart-scripts`, `systemd`,
    `environment.d`, `plasma-workspace`, `uwsm`, `gtk-3.0` and `xsettingsd`
    (gtk-modules), `dconf` (enabled shell extensions)
  * `git` and `gnupg`
  * shells: `fish`, `nushell`, `xonsh`, `powershell`, `direnv`, `zsh`,
    `starship.toml`
  * compositor and window manager configs with exec lines: `sway`, `niri`,
    `hypr`, `labwc`, `river`, `i3`, `openbox`, `wayfire.ini`, `awesome`,
    `qtile`, `bspwm`, `herbstluftwm`
  * panels, notification and hotkey daemons: `sxhkd`, `kanshi`, `swayidle`,
    `waybar`, `polybar`, `dunst`, `mako`, `rofi`, `xfce4`, `lxqt`,
    `lxsession`, `kglobalshortcutsrc`, `khotkeysrc`
  * configs that run programs or load libraries: `pipewire`, `wireplumber`,
    `openxr`, `openvr`, `MangoHud`, `libinput-gestures.conf`
  * `pulse`, the PulseAudio client configuration, which names the socket
    other apps get
  * `user-dirs.dirs`, which says where every app's `xdg-download`,
    `xdg-documents` and the like point
  * browser profiles: `chromium`, `chrome`, `google-chrome*`,
    `BraveSoftware`, `microsoft-edge*`, `vivaldi*`, `opera*`, `mozilla`,
    `librewolf`
  * editors and IDEs: `nvim`, `vim`, `emacs`, `doom`, `kak`, `micro`,
    `helix`, `zed`, `Code`, `Code - OSS`, `VSCodium`, `Cursor`,
    `sublime-text`, `sublime-text-3`, `JetBrains`, `Google/AndroidStudio*`,
    `lapce-*`
  * terminals and multiplexers: `kitty`, `alacritty`, `foot`, `wezterm`,
    `ghostty`, `tmux`, `rio`, `contour`, `terminator`
  * file managers' custom actions: `Thunar`, `ranger`, `lf`, `nnn`, `yazi`,
    `mc`, `caja/scripts`
  * `containers` (OCI hooks)

  In `xdg-data` (or `~/.local/share`):
  * `applications`, `systemd` and `dbus-1` (session-bus activation files)
  * `flatpak` (Flatpak's exports and overrides)
  * desktop shells: `gnome-shell` with `gnome-shell/extensions`, `cinnamon`,
    `kservices5`, `kservices6`, `kio/servicemenus`, `plasma`, `kwin`
  * file managers' actions and scripts: `nautilus/scripts`,
    `nautilus-python`, `nemo/actions`, `nemo/scripts`,
    `file-manager/actions`
  * shell completions: `bash-completion`, `zsh`
  * `konsole` (profiles name the command)
  * IDE and editor plugins: `JetBrains`, `zed`, `lapce-*`

  In the home directory:
  * shell, X and PAM start-up files: `.bashrc`, `.bash_profile`,
    `.bash_login`, `.bash_logout`, `.profile`, `.zshrc`, `.zprofile`,
    `.zshenv`, `.zlogin`, `.zlogout`, `.xprofile`, `.xinitrc`, `.xsession`,
    `.xsessionrc`, `.pam_environment`, `.bashrc.d`, `.bash_aliases`,
    `.kshrc`, `.mkshrc`, `.oh-my-zsh`
  * `.local/bin` (on `PATH` in many setups) and `bin`
  * `.gitconfig` (pager, fsmonitor, hooks path), `.ssh` (`ProxyCommand`,
    `Match exec`) and `.gnupg` (`pinentry-program`)
  * the PulseAudio and CUPS client configurations: `.pulse`, `.cups`
  * browser and mail profiles: `.mozilla`, `.librewolf`, `.waterfox`,
    `.floorp`, `.thunderbird`
  * editor files and directories: `.vimrc`, `.gvimrc`, `.exrc`, `.vim`,
    `.emacs`, `.emacs.el`, `.emacs.d`, `.doom.d`, `.spacemacs`, `.vscode`,
    `.vscode-oss`, `.cursor`
  * terminals, window managers and desktops: `.wezterm.lua`, `.tmux.conf`,
    `.screenrc`, `.i3`, `.xmonad`, `.xbindkeysrc`, `.xfce4`, `.cinnamon`
  * toolchains: `.gdbinit`, `.local/lib` (Python's user site-packages, whose
    `.pth` files run at every interpreter start), `.ipython`, `.cargo`,
    `.npmrc`, `.mailcap`

  Anywhere, also under another app's `~/.var/app/<id>`: native-messaging
  manifests (`NativeMessagingHosts`, `native-messaging-hosts`).

  The Steam client's own tree: `xdg-data/Steam`, `~/.steam`, and
  `~/.steam/steam`, `root` and `debian-installation`. This covers the whole
  tree or one of the client's own directories in it, such as `ubuntu12_32`,
  `ubuntu12_64`, `package`, `bin` and `steam.sh`. Its library subdirectories
  are not covered.

  Some of these are read by programs that flatnix leaves unsandboxed
  (excludes, §5.1). A grant of `~/.local` reaches `.local/bin` but is a whole
  base directory. It is kept and reported as a broad grant, like `home`.
* Writable grants of another app's data directory (context.py
  `other_app_data`):
  * all of them at once (`~/.var`, `~/.var/app` or `~/.var/cli`)
  * one whole directory (`~/.var/app/<id>`, or a command-line sandbox's
    private home `~/.var/cli/<name>`)
  * a path in one that is, read as that app's home, a location of the lists
    above or one of that app's whole base directories. `config/` is its
    `xdg-config`, `data/` its `xdg-data`, and anything else is persisted from
    its home. A cli home is read as it is.

  That app runs the code and configuration there with its own grants. For
  example, flatnix's Steam runs its client from
  `~/.var/app/com.valvesoftware.Steam` (`.local/share/Steam`, `data/Steam`,
  `.steam`). A path below such a location that holds data, such as
  `~/.var/app/com.valvesoftware.Steam/data/Steam/steamapps`, stays.

Some writable grants are only reported (context.py `escape_grants_kept`):

* those that stay in another app's data directory
* those of the table's `kept` locations
* a whole home directory or base directory by an absolute path

The manifest lists those that survive the overrides as `escapeGrantsKept`, and
the report has a `NOTE` for them. They are not in `BROAD_FILESYSTEMS`, which
also decides what an unconfirmed app ID loses and which builds
`broadGrantsCheck` stops.

A dropped bus-name wildcard leaves the tray names it covers, at most at its
own policy. These are context.py `TRAY_BUS_NAMES`:
`org.kde.StatusNotifierWatcher=talk` and `org.kde.StatusNotifierItem-2-1` to
`-2-4` `=own`. The dropped entry lists them as `kept`.

Writable grants of `xdg-run/keyring`, `xdg-run/gnupg` and `xdg-run/pulse` are
kept read-only instead. This applies at or below them, and also to
`/run/user/<uid>/...` (context.py `_HOST_SOCKET_DIR_RE`). Those directories
hold the agent and sound sockets the launcher gives other apps, and connect()
works through a read-only bind. The `match.dropped` entry's reason starts
with `kept read-only`, so the report shows no `CHECK` for it
(security-tradeoffs.md 6.9).

For the other removed grants the reason starts with `host-escape grant`, or
with `refused:` for the portal names above. The manifest lists the
`host-escape` ones as `escapeGrantsDropped` and the tray names kept as
`escapeTrayNamesKept`. The report marks the first with a `CHECK` and the
second with a `NOTE`. Granting one again with `apps.<name>.permissions`
restores Flatpak's behaviour for that app.

*Trade-off.* These grants are dropped although the real Flathub app has
them. A package can claim a Flathub identity by naming its binary after the
entry's command (corroboration, §5.2). Whatever the database grants that
identity would then run on the host.

About 190 apps in the database snapshot in `db/` lose a grant this way, not
counting the older `org.freedesktop.Flatpak`, container-socket, autostart,
systemd and shell start-up cases. Examples:

* The GNOME extension managers.
* KDE apps with `org.kde.*=own`. They keep only the tray names above.
* GnuPG and SSH front ends, and apps with `~/.local/share/flatpak`.
* Steam front ends and tools (Heroic, Protontricks, ProtonPlus, ProtonUp-Qt,
  ludusavi, AdwSteamGtk) lose writes to `~/.steam`, `~/.local/share/Steam` or
  Steam's data directory.
* Password and download managers (Bitwarden, KeyGuard, OneKeePass), whose
  browser integration writes native-messaging manifests.
* GTK 3 theming tools and Inkscape (`gtk-3.0`), MangoHud front ends, and
  `sway` and WiVRn configuration tools.
* Two apps that use Hyprland's IPC socket.
* Backup, cleanup and Flatpak management tools (Vorta, Pika Backup, Déjà Dup,
  Kopia, BleachBit, Warehouse, Flatsweep) lose `~/.var/app`.
* Theming tools (Add Water, Gradience) lose writes to Flatpak browsers'
  profiles.
* Birdtray loses Thunderbird's profile, the Moonlight installer loses
  Discord's data directory, and WezTerm loses its own `xdg-config/wezterm`.

Grant one again only for a package you trust, for example with
`apps.<name>.permissions = [ "--own-name=org.kde.*" ]` or
`[ "--filesystem=~/.gnupg:create" ]`. The apps were counted with
`strip_escape_grants` on `db/flathub-permissions.json`. `lib/tests` checks
the whole database against an independent list of these locations.

The list names mechanisms on the host, not apps. It is a denylist and cannot
be complete. For example, some desktops turn writes to `ca.desrt.dconf` into
commands through custom key bindings. That name is not on the list, because
hundreds of apps need it to store their settings.

**Broad grants.** `filesystems=home`, `host`, `host-os`, `host-root`, and whole
`xdg-config`, `~/.config`, `xdg-data` and `~/.local/share` are as broad as the
grants above but are kept. About a quarter of Flathub uses one, mostly to open
arbitrary files. The manifest lists those that survive the overrides as
`broadGrants`, and the report collects them in a `broadGrants` section. The
opt-in module option `warnBroadGrants` repeats them in one evaluation warning
for app IDs known at evaluation time.

The report marks `host` and `host-root`, in any mode and from any layer
(manifest `hostGrants`), with `CHECK: not meaningfully sandboxed`. Their bind
of `/` at `/run/host/root` carries the runtime directory with the raw session
bus and the compositor, PipeWire and PulseAudio sockets. A read-only bind
does not keep the app from connecting to them (security-tradeoffs.md 6.2). A
writable whole-home grant gets `NOTE: write access to your home`, and the
other broad grants a plain `NOTE`.

Two opt-in settings go further:

* `broadGrantsCheck = "error"` (spec `broadGrantsCheck`, present only when on)
  makes the builder fail on each broad grant that no
  `acknowledgedBroadGrants` of the group's `apps.*` entries lists
  (security-tradeoffs.md 4.2).
* `strictness = "narrowed"` (spec `strictness`, present only when not
  `"flathub"`, or `apps.*.strictness`) adds a `nix-narrowed` layer right after
  the Flathub layer. It applies when the group's programs carry the
  FileChooser portal's client code. The layer revokes each broad grant that a
  rule of `lib/data/narrowing.json` covers and adds the rule's replacements in
  the grant's mode. The `apps.*` layers come after it, so a grant they add is
  never narrowed (security-tradeoffs.md 4.14).

**`[Environment]` layout filter.** This applies to layer 1 only, because
overrides are trusted. A variable is dropped when its value, or any
`:`-separated element of it, is one of these:

* an absolute path whose first component is `/app`, `/usr`, `/lib`, `/lib32`,
  `/lib64`, `/bin` or `/sbin`
* a value that starts with `/run/host/` or contains `/run/flatpak/ld.so`

Plain flags (`ELECTRON_TRASH=gio`) are kept. So are paths valid in flatnix's
layout (`/var/data/...`, `/var/config/...`, `/var/cache/...`, `/tmp`,
`~`-relative values), `KEY=` (empty) and unset (null) entries.

**Refused filesystems.** These paths expose other instances' `info` files and
proxy sockets. With them an app could change its own identity or impersonate
another app. So these are refused, by the builder and by the launcher
(`refusedXdgRun` and `refusedRuntimeSubdirs` in `lib/data/shared-lists.json`):

* any `xdg-run/<sub>` whose first component of `<sub>` is `.flatpak`,
  `.flatpak-helper`, `.dbus-proxy`, `.flatnix` or `flatpak-info`
* any absolute or `~` path that lexically lies under
  `$XDG_RUNTIME_DIR/{.flatpak,.flatpak-helper,.dbus-proxy,.flatnix}` (checked
  again at launch after realpath, §6.3 H)
* everything Flatpak itself refuses (`dont_export_in`, `..`, `/`), so the
  profile is clean

**Conditional permissions** stay in `if:<perm>:<cond>` form in the profile
and are evaluated at launch as Flatpak does:

* `has-input-device` and `has-usb-device` are TRUE, because flatnix implements
  `--device=input` and `usb`. So `if:all:!has-input-device` is FALSE and `all`
  is not granted.
* `has-wayland` is evaluated live.
* `has-usb-portal` is evaluated live (`org.freedesktop.portal.Desktop`
  property `org.freedesktop.portal.Usb.version` readable).
* `true` and `false` are literals.

This matches `flatpak_context_true_conditions` and
`flatpak_run_evaluate_conditions` in the pinned source.

**`[X-DConf]` and `[Policy *]`** are copied verbatim into the profile
(`dconf`, `policies`) and from there into `/.flatpak-info`. Portals read
`[Policy entitlement]` and `[Policy Usb*]`, and GLib reads X-DConf migration
hints. The dconf defaults/locks binds and the `migrate-path` copy
(`flatpak_run_add_dconf_args`) follow `options.dconf` (`dconf.enable`, off by
default, §6.3 F).

**`[USB Devices]`** is copied (`usb`) and written to `.flatpak-info` for the
USB portal.

Every value that ends up in the profile has passed `flatpak_context`
validation. Invalid database values (unknown tokens) are dropped with a
reason, which is how Flatpak treats metadata. Invalid user overrides are a
build error. That includes an unknown filesystem mode suffix (`:rwx`, `:RO`).
Flatpak only warns and grants read-write, which would silently widen access.

### 5.4 Desktop files, D-Bus services, systemd units, autostart

`flatnix-mkprofile wrap` does all rewriting on real copies. Each symlink is
replaced by the file.

**Desktop files** keep their original file name and desktop ID, so
favourites, MIME defaults and `mimeapps.list` keep working.

* `Exec=` (and `Exec=` in every `[Desktop Action *]`) becomes
  `<flatnix-run> --profile <P> --file-forwarding -- <orig-prog> <args...>`.
  A bare name in a group `bin/` becomes the absolute original store path in
  `<orig-prog>`. Field codes `%f %F %u %U` are wrapped as in Flatpak's export
  (`@@ %f @@`, `@@u %u @@`, ...). Other codes are kept. This is a port of the
  Exec rewriting in `flatpak-dir.c` export_desktop_file. It parses the line
  with the Desktop Entry quoting rules, rebuilds it and wraps the file codes.
* An `Exec=` that only asks the session bus to start the app, such as
  `gapplication launch <appId> %U`, names a tool that the sandbox does not
  have. When the line names an exported D-Bus service of the app, it becomes
  that service's program without its options, with the line's file codes. An
  action the line asked for is not passed on: the app just starts. Desktops
  that honour `DBusActivatable` do not read this line.
* `TryExec=` is rewritten to the wrapper's `$out/bin/<name>` if one exists,
  else removed. In the other launch files below a bare name stays, since
  nothing runs it.
* `X-Flatpak=<appId>` is added to every rewritten desktop file, as in Flatpak
  exports. KDE and gnome-shell use it to map windows to apps.
* `DBusActivatable=true` is kept only if the group's D-Bus service for
  `<desktop basename>` is exported (see below). Otherwise it is removed, so
  that launchers fall back to `Exec`.
* `Icon=` is kept. Icons are read on the host side.

**Alias.** If the primary desktop basename is not `<appId>.desktop`,
`share/applications/<appId>.desktop` is added. It is a copy of the primary
file with `NoDisplay=true` and `X-Flatpak=<appId>`. It has no
`DBusActivatable`, and no `MimeType=` so that MIME handlers are not
duplicated. The portal resolves `g_desktop_app_info_new("<appId>.desktop")`
through its own `XDG_DATA_DIRS`.

**D-Bus session services** (`share/dbus-1/services/*.service`). Flatpak
exports only names equal to `<appId>` or prefixed `<appId>.`. flatnix
exports these and also names the merged context gives `own` for (exact or
wildcard). They are rewritten as
`Exec=<flatnix-run> --profile <P> -- <orig exec argv>`. Other service files
are removed from the wrapper output and recorded in the manifest. The
sandboxed app could not own such a name, and activation would hang until the
bus timeout. `SystemdService=` lines are kept only if the named unit is
rewritten in the same wrapper.

**systemd user units** (`lib/systemd/user`, `share/systemd/user`,
`etc/xdg/systemd/user`) and their drop-ins (`<unit>.d/*.conf`). Every
command of an `Exec*=` line in any section goes whole through the launcher.
So `sh -c "exec app"` and `env X=1 app` run in the app's sandbox. The launcher
refuses a program outside the store, so `/bin/sh -c '<payload>'` does not run
at all. The command fails with exit code 125.

* Only `kill`, `true` and `false` stay unwrapped, given as a bare name or from
  `/run/current-system/sw/bin`, `/bin` or `/usr/bin`
  (`ExecReload=kill -HUP $MAINPID`). Store paths never do, since a package
  chooses their names.
* systemd runs several commands from one line if a `;` stands between them as
  a word by itself. flatnix splits the line the same way (units.py
  `unit_commands`) and gives each command its own launcher.
* Prefixes such as `-` and `@` are kept. `+` and `!` commands are wrapped too
  instead of failing the build. A `|` (shell) command drops the unit. So does a
  command without a program and a line with an unfinished quote.
* User units with `Type=dbus` whose `BusName` the app may not own are dropped,
  like the matching D-Bus service files.
* `<unit>.wants/`, `.requires/` and `.upholds/` links of a sandboxed group are
  removed. They would start the unit at login with no user action. Flatpak
  exports no units at all.

Units are also checked in these ways:

* **Links.** A unit, a drop-in or a whole unit directory can be a link. A
  relative link leads to another file of the wrapper, an absolute one to the
  original package. flatnix therefore writes a file at the link's own place,
  with the same rules as for a plain unit (wrap.py `scan_unit_dir`). Only a
  link to a unit next to it stays a link, since it is another name for that
  unit. A unit linked from a package that no app claims counts as the
  package's own. If the package's own app has `enable = false`, the unit goes
  to another sandboxed app in the package and starts in that app's sandbox. The
  passthrough app keeps only its own units.
* **Last check.** When the wrapper is finished, wrap.py `check_units` follows
  every unit and drop-in in it as systemd would. It removes and lists what
  does not start through the launcher.
* **systemd's own line rules.** Units are read the way systemd's parser
  reads them (units.py `unit_lines`). A line ends at `\n`, `\r` or `\0`.
  Comment lines are skipped even inside a continuation. A line continues
  only if its last backslash is not itself escaped (`X=a\\` does not
  continue). The unit is written back in that normalised form, so systemd
  reads the file that was checked. A line ending in `\\` cannot hide the next
  `ExecStart=` from the rewrite. A line that ends in a backslash and
  whitespace gets a space back, so it does not start to continue either.
* **Directive allowlist.** A unit or drop-in of a sandboxed group keeps
  `[Unit]` and `[Install]` (relations between units). In `[Service]`,
  `[Socket]`, `[Timer]` and `[Path]` it keeps only the directives of units.py
  `UNIT_ALLOWED_KEYS`. These are type, restart, timeouts, kill and resource
  settings and logging. `Standard{Input,Output,Error}` stay only without a
  file. Everything else is removed and listed in `match.dropped` ("unit
  directive removed"). Examples are `Environment=LD_PRELOAD=...`,
  `EnvironmentFile=`, `PassEnvironment=`, `BindPaths=`, `RootDirectory=`,
  `OpenFile=`, `ExecSearchPath=` and `StandardOutput=append:<file>`. They
  apply to the launcher process itself before it sandboxes anything, or write
  host files. Other sections (`[Mount]`, `[Swap]`, `[Slice]`, ...) are
  emptied. `X-*` sections are kept, because systemd ignores them.

  *Trade-off.* An app unit that needs an environment variable loses it,
  because the launcher cannot take variables from the unit. Set it with
  `apps.<name>.permissions = [ "--env=NAME=value" ]`, which applies inside
  the sandbox. This affects packages whose user units set `Environment=`.
  They are rare among GUI apps and listed in the report.
* **Drop-ins for foreign units are dropped.** A drop-in (`<unit>.d/*.conf`)
  is kept only for a unit the group ships itself, or an instance of a
  template it ships. These are removed and listed in `match.dropped`:
  * a drop-in for a host unit (`xdg-desktop-portal.service.d/`)
  * one for a target (`default.target.d/` with `Wants=`, which would start the
    package's unit at login)
  * a type-wide one (`service.d/`)
  * a prefix one (`foo-.service.d/`). systemd applies it to every
    `foo-*.service`, even if the package ships a unit `foo-.service`.
  * an in-package symlink that names another drop-in directory
    (`service.d -> app.service.d`), unless its own name is a unit of the group
* **Socket paths are removed.** In `[Socket]`, `ListenStream=`,
  `ListenDatagram=` and `ListenSequentialPacket=` are kept only for network
  ports and addresses and abstract sockets (`@name`). A path is any value with
  `/` or a `%` specifier, such as `%t/ssh-agent`. It is removed and listed.
  When the path is taken, systemd unlinks whatever is there and listens in its
  place. That could be a file of the user's or another program's socket, such
  as an agent's. Clients of that program would then connect to the app.

  *Trade-off.* A package whose socket-activated user service listens on a path
  loses that socket. The service can still be started directly. Such packages
  are rare among GUI apps and are listed in `match.dropped` and the report. If
  you need such a socket, check the path and define the unit in your own
  configuration (`systemd.user.sockets`).

**System units** (`lib/systemd/system`) of a sandboxed group are not
rewritten, because the launcher needs a user's session. A unit stays as it is
and is listed in the manifest's `systemUnits`. The report marks it `CHECK`.
These files are left out and listed in `leftOut` (wrap.py
`classify_system_files`):

* a unit that starts one of the group's programs, by path or by name. Without
  `extraPackagesToWrap` a package with a unit that names any of its files is a
  system component (§5.1 rule 3).
* `.wants/`, `.requires/` and `.upholds/` links, and drop-ins for a unit that
  the package does not ship, as for user units
* the programs in `lib/systemd/system-generators`,
  `system-environment-generators`, `system-sleep` and `system-shutdown`, which
  systemd runs as root on its own

The files of an excluded or passthrough member stay and are listed with it in
`unwrappedMembers`.

[security-tradeoffs.md 5.8](security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)
has the reasons.

**Code that host programs load** is removed for sandboxed groups. Flatpak
exports none of it. The app itself runs from its original store paths and
keeps it. This covers:

* shell start-up and completion scripts (`share/fish`,
  `share/bash-completion`, `etc/bash_completion.d`, `share/zsh`,
  `share/nushell`, `etc/profile.d`, `etc/fish`, `etc/zsh`)
* Plasma `env`/`shutdown` scripts
* toolkit, media and audio plugin directories (`lib/qt-*`,
  `lib/gtk-{2,3,4}.0`, `lib/gio/modules`, `lib/gstreamer-1.0`,
  `lib/{ladspa,lv2,dssi,vst,vst3,lxvst,clap}`,
  `lib/mozilla/{plugins,pkcs11-modules}`)
* file-manager and shell extensions (`lib/nautilus`,
  `share/nautilus-python`, `share/gnome-shell/extensions`)
* `share/p11-kit/modules` and `share/ibus/component`
* systemd generators, sleep and shutdown hooks, and `environment.d`
* Vulkan layer and driver manifests
  (`share/vulkan/{implicit_layer.d,explicit_layer.d,icd.d}`,
  `etc/xdg/vulkan`). The Vulkan loader reads them from `XDG_DATA_DIRS` and
  `XDG_CONFIG_DIRS` and loads the library each one names into every Vulkan
  program. An implicit layer or a driver needs no opt-in.
* OpenXR API layers (`share/openxr/1/api_layers`, `etc/xdg/openxr`), which the
  OpenXR loader reads like Vulkan's
* KWin scripts and effects (`share/kwin`, `share/kwin-wayland`,
  `share/kwin-x11`)
* Plasma packages (`share/plasma`: widgets, look-and-feel and shell packages,
  run by the Plasma shell)
* Nemo's actions, search helpers and extensions (`share/nemo`,
  `share/nemo-python`, `lib/nemo`)
* Cinnamon applets, desklets and extensions (`share/cinnamon`, loaded by the
  Cinnamon shell)

Other files under `share/vulkan` (the registry) and `share/openxr` (runtime
manifests, used only when selected) stay. So do files of excluded or
passthrough members of an aggregate. A file linked from a store path that no
group claims counts as the package's own and is removed too. This is the
`symlinkJoin` layout of an app joined with a plugin package, so a Vulkan
layer of such a plugin is not exported. A tree shared with excluded or
passthrough members is removed file by file, at any depth. Each removed tree
is listed in `swept` and `match.dropped`.

**Links out of the store** are removed for sandboxed groups. This covers every
symlink in `bin/`, `sbin/`, `etc/`, `lib/` and `share/`, at any depth, and
these directories themselves. A link that leaves the store on any hop is
removed. A directory link goes with everything under it. Examples are
`share/kio/servicemenus -> /run/user/1000/app/<appId>/menus`,
`etc/xdg/autostart -> ...` and `bin/helper -> ...`.

What such a link points at is decided after the build, by the host or by the
app itself, which may write `$XDG_RUNTIME_DIR/app/<appId>` (6a). Host
programs would read it from the profile without any of the sanitising in this
section. The app runs from its original store paths and keeps its links.
Links of excluded or passthrough members of an aggregate stay. Each removed
link is listed in `exports` and `match.dropped` ("link to ..., outside the
store").

A link is resolved the way the kernel resolves it. It goes one component at a
time and follows each link before it applies the `..` after it. Every path on
the way counts, including the links its target passes through, wherever they
are in the package. So `share/kglobalaccel -> ../s/../../<hash>-x/kga`, whose
text reduces to a store path, is removed when `s` leads out of the store.
Passing through the store directory and its parents does not count. A link
loop counts as leaving. A directory link back to a directory above it is not
entered again, because what is below it is checked from there. The build fails
past two million entries in one tree, so directory links that multiply the
paths cannot stall it.

**Autostart** (`etc/xdg/autostart/*.desktop`) is rewritten like desktop
files, without an alias. The entry that the Background portal writes for the app
is `<appId>.desktop` in the user's autostart directory (§6.15). It replaces the
package's entry only if that has the same file name.

**Key-file parsing** follows GKeyFile. A repeated group header continues the
first group of that name, and the last value of a key wins. A header may be
preceded by whitespace. The rewritten desktop file is read back. Every `Exec`
in `[Desktop Entry]` and `[Desktop Action *]` must start the launcher, else
the file is removed. So a second `[Desktop Entry]` group cannot keep an
unwrapped `Exec` that GLib would run.

**Other launch points** are these:

* KDE service menus in `share/kio/servicemenus` (read by KIO 6).
* KDE service menus in `share/kservices5`. KIO 6 reads its top-level
  `*.desktop` files as service menus when their `ServiceTypes` names
  `KonqPopupMenu/Plugin`. KDE Frameworks 5 finds service files in every
  directory of it through ksycoca, `ServiceMenus` included.
* `share/kservices6/ServiceMenus`, which no current reader uses. It is checked
  all the same.
* File-manager actions (`share/file-manager/actions`).
* Contractor files (`share/contractor`).
* kglobalaccel components (`share/kglobalaccel`), whose `Exec` kglobalacceld
  runs on a global shortcut.

The suffix (`.desktop`, `.contract`) matches in any case, as KIO's file filter
does. Below `share/kservices5` every `*.desktop` file, at any depth, counts as
a service menu. flatnix does not try to tell whether KConfig reads one as a
menu. That depends on how KConfig decodes the file (`\xNN` escapes in keys and
values, its whitespace rules, the whole file at any size). Other KF5 service
files there (KParts, KCMs) have no action that starts the app and are removed.
KIO worker descriptions (`*.protocol`) are removed too, because their `exec`
names a library that KF5 programs load. Flatpak exports none of
`share/kservices5`.

Such a file of a sandboxed package is handled like this:

* It keeps only the keys of its format (5.4.1).
* Each action whose `Exec` starts one of the group's programs is routed
  through the launcher with file forwarding.
* Every other action is removed, together with its name in `Actions=` or
  `Profiles=`, and listed in `match.dropped` ("launch action removed: Exec
  does not start `<appId>`").
* The file is removed when no action is left, or when its own `Exec`
  (contractor, kglobalaccel) does not start the app.
* A kglobalaccel component must be named after the app ID or one of the
  group's desktop IDs (`<id>.desktop`), else it is removed. kglobalacceld finds
  a component by file name and takes the first one on `XDG_DATA_DIRS`. A file
  under another app's name would receive the shortcuts the user gave that app.
* The result is read back, and every `Exec` must start the launcher.

In an aggregate, a passthrough member can own such a file. An example is an app
with `enable = false` whose menu action starts the group's program. The file
then keeps its other actions, and only the actions that start the group's
programs are rewritten. Every other launch file counts as the sandboxed
package's own. That includes a link into a store path no group claims. It also
includes a file where none of the actions starts the app, and that file is
removed. An action that starts a passthrough member's program does not make the
file that member's. Files of excluded members stay as they are. So do a
passthrough member's own files that start no sandboxed program.

**Export allowlist.** In `etc/` and `share/` a sandboxed group exports only
what `EXPORT_ALLOWLIST` names (`wrap.py`,
[security-tradeoffs 6.8](security-tradeoffs/06-host-exposure.md#68-what-a-sandboxed-app-exports-to-the-host-an-allowlist)).
These are the trees of the launch points above, where only the files flatnix
rewrote stay, and the unit directories. Icon images (PNG, SVG and XPM),
metainfo and man pages are exported as they are. Icon themes' `index.theme`,
cursors and caches are not. Every other file of the group there is removed,
such as thumbnailers, toolkit settings, default-handler lists, portal
preferences, GSettings schemas and translations. A relative link that stays
and leads to a removed file gets the original file as its target, if that file
is plain data (`reconnect_links`).

A final sweep covers small text files in `share/`, `etc/` and
`lib/**/native-messaging-hosts`. It removes anything with an
`Exec*=`/`TryExec=` line that names a sandboxed group's store path. In `etc/`
and `share/`, outside the unit directories, it also removes every file of a
sandboxed group with any such line that nothing rewrote.

Browser native-messaging manifests in `lib/*/native-messaging-hosts`, or one
directory deeper, are read as JSON. If `"path"` is a group bin, it is pointed at
the wrapper script. Every other file of a sandboxed group there is removed, also
if it names a program of another package or `/bin/sh`. Removals are listed in the manifest's
`exports` or `swept` and the profile's `match.dropped`.

**Chromium and Electron apps** cannot start their own sandbox inside flatnix
by themselves, because there are no user namespaces and no setuid helper. An
app counts as one if a program the group runs carries Chromium's
setuid-sandbox host, recognised by the names its code reads (spawn.md §6.5).
`chromiumSandbox` decides between zypak, switched off (§8.3) and not wrapped
(§9.2). The manifest lists the evidence per group in `engine` and the mode in
`innerSandbox`, and the report says which.

#### 5.4.1 Export sanitisation (Flatpak's export rules)

The host can see everything a sandboxed group's wrapper output contains.
Desktop shells, file managers, KRunner and update-mime-database read it
unsandboxed. So flatnix applies Flatpak's export rules in
`lib/mkprofile/flatnix_mkprofile/exports.py`. In Flatpak they are in
`common/flatpak-dir.c` (`allowed_desktop_entry_keys`, `export_desktop_file`,
`export_ini_file`, `rewrite_mime_xml`) and `common/flatpak-ref-utils.c`
(`flatpak_name_matches_one_wildcard_prefix`). Files of excluded, passthrough
or foreign members of an aggregate are left alone. Every change is logged in
the build log and listed in the manifest's `exports`
(`{output, file, action: sanitised|removed, appId, detail}`). Removals are
also in the profile's `match.dropped`, and so in the report.

**Strict key-file parsing.** Desktop entries, D-Bus service files, search
providers, KRunner plugins and the other launch points are parsed with
GKeyFile's rules. Lines end at `\n` or `\r\n` only. Leading whitespace is
skipped, also before a `[group]` header. A repeated group is merged, and the
last of repeated keys wins. The file is written back in one canonical form,
with one group per name, one line per key and no comments. So a reader that
parses differently sees exactly what flatnix checked and rewrote.

A file that does not pass is not exported at all, as in a failed Flatpak
export. A file is refused if it has one of these:

* a line that is neither a comment, a group nor a key
* a key before the first group
* an invalid group or key name
* invalid UTF-8
* a raw control character

**Desktop entries** (`share/applications`, `etc/xdg/autostart`):

* `Type` must be `Application` or `Service`, as in Flatpak. Entries of a
  sandboxed group with any other type (`Link`, `Directory`, none) are removed.
  A `Type=Service` entry is sanitised and its `Exec` goes through the
  launcher like an application's. An autostart entry that is not
  `Type=Application` is removed, because session managers start nothing else.
* Other files in `share/applications` (`mimeapps.list`, `defaults.list`,
  `mimeinfo.cache`) are removed. Flatpak exports only `*.desktop` there. These
  files would choose default handlers on the host. The profile regenerates the
  cache.
* `[Desktop Entry]` keeps only Flatpak's `allowed_desktop_entry_keys` and
  `TryExec`. The list has `Name`, `Exec`, `Icon`, `MimeType`, `Categories`,
  `Keywords`, `DBusActivatable`, `StartupWMClass`, ..., the harmless
  `X-GNOME-*`, `X-KDE-*` and `X-Plasma-*` keys, `X-Flatpak`,
  `X-Flatpak-RenamedFrom` and `X-Flatpak-Tags`. flatnix sets `TryExec` to the
  wrapper script or removes it (5.4). Everything else is dropped, for example
  `X-KDE-SubstituteUID`, `X-KDE-Username`, `X-GNOME-Bugzilla-ExtraInfoScript`,
  `X-DBUS-ServiceName`, `ServiceTypes`, `X-KDE-Protocols`, `X-GIO-NoFuse`,
  `URL`, `AutostartCondition` and the autostart keys of every desktop.
  `X-Flatpak` is always overwritten with the group's app ID.
* `[Desktop Action *]` keeps `Exec`, `Icon` and `Name`. A group named in
  `Implements=` is kept as in Flatpak, without `Exec`/`TryExec`-like keys. No
  spec defines one there. Every other group is dropped.
* Localised variants (`Key[xx]`) are kept only for the display keys (`Name`,
  `GenericName`, `Comment`, `Keywords`, `Icon` and the display strings on the
  list). Every other key keeps only its plain form, which is the one flatnix
  checks and rewrites.
* Dropping the session managers' keys from an autostart entry must never start
  more than before. So these make the entry `Hidden=true` (not started at
  login):
  * `X-<Desktop>-Autostart-enabled` with any value but `true`/`1`
  * `AutostartCondition` or `X-<Desktop>-autostart-condition`
  * `X-<Desktop>-HiddenUnderSystemd=true` (gnome-session skips such an entry
    when systemd manages the session)
  * any `X-GNOME-Autostart-Phase`. systemd's `xdg-autostart-generator`, used by
    Plasma and other systemd-managed sessions, skips entries that name a GNOME
    session phase.

  Delay keys and other desktops' phase keys only change when an entry starts.
  They are dropped, and the entry starts in the normal phase.

**D-Bus session services** (5.4). The file name must be `<Name>.service`, as
in Flatpak's export rule. Otherwise the file is removed and listed in
`dbusServices.removed`. Only `[D-BUS Service]` with `Name`, `Exec` and (if its
unit is rewritten) `SystemdService` is kept. `User=`, `AssumedAppArmorLabel=`
and other groups are dropped.

**MIME packages** (`share/mime/packages/*.xml`) are handled as in
`rewrite_mime_xml`. The root must be `<mime-info>` and its children
`<mime-type>` in the shared-mime-info namespace, which update-mime-database
requires too. `<magic>` rules are removed and every `<glob>` gets
`weight="5"`. So a package can neither sniff content nor win a glob conflict
against the host's types.

flatnix is stricter than Flatpak here:

* It removes the other content-based rules, `<root-XML>` (matches XML
  documents by their root element) and `<treemagic>` (matches directory trees
  such as mounted media). The app's types are recognised by file name only.
* It removes `<magic-deleteall/>`, `<glob-deleteall/>` and elements outside
  the namespace. No application package needs them.
* It refuses any document type declaration, so no entities are expanded or
  fetched.

Everything else under `share/mime` is removed (a generated `mime.cache`,
`globs2`, `magic`, per-type files). Flatpak exports `share/mime/packages`
only, and the NixOS and Home Manager profiles regenerate the database from
the packages.

**GNOME Shell search providers** (`share/gnome-shell/search-providers/*.ini`)
get `DefaultDisabled=true`, as Flatpak's `export_ini_file` does. The provider
then receives no search strings until the user enables it. flatnix also
requires `DesktopId` to be one of the group's own desktop IDs and `BusName` to
be a name the app may own (5.4, D-Bus services). Otherwise the provider is
removed, because the sandboxed app could not answer on another name. Other
files in that directory are removed.

**KRunner D-Bus plugins** (`share/krunner/dbusplugins/*.desktop`). The file
name must match `<appId>.*` by Flatpak's wildcard rule (`org.example.App`,
`org.example.App.Runner`, `org.example.App-runner`). flatnix also accepts a
session bus name the app may own, granted by its Flathub metadata or your
overrides. Flatpak does not. The file is sanitised like a desktop entry
(`Type` `Application` or `Service`, key allowlist).
`X-KDE-PluginInfo-EnabledByDefault` is not on the list. flatnix also drops
`Exec`, because KRunner reaches D-Bus runners over the bus.
`X-Plasma-DBusRunner-Service` must be a name the app may own (`<name>.*` only
for a subtree the app owns). Other plugins and files are removed.

**Other launch points** (5.4). Flatpak exports none of them. Service menus,
file-manager actions, contractor files and kglobalaccel components are parsed
like desktop entries. They keep the keys that `exports.py` `LAUNCH_FORMATS`
lists for their format, and other groups are dropped.

* KDE service menus keep their display and match keys (`Type`, `Name`,
  `GenericName`, `Comment`, `Icon`, `MimeType`, `Actions`, `ServiceTypes`,
  `X-KDE-ServiceTypes`, `ExcludeServiceTypes`, `X-KDE-Submenu`,
  `X-KDE-Priority`, `X-KDE-Protocol`, `X-KDE-Protocols`, the
  `X-KDE-*NumberOfUrls` keys and a few more). They also keep their
  restrictions (`X-KDE-AuthorizeAction`, `X-KDE-Require`, `TryExec`,
  `OnlyShowIn`, `NotShowIn`). `[Desktop Action *]` keeps `Name`, `Icon`,
  `Exec`, `TryExec` and `NoDisplay`.
* File-manager actions keep their display keys, `Profiles`, `ItemsList` and
  match conditions (`MimeTypes`, `Basenames`, `Matchcase`, `Folders`,
  `Schemes`, `Capabilities`, `SelectionCount`, `TryExec`, `OnlyShowIn`,
  `NotShowIn`). `[X-Action-Profile *]` keeps `Name`, `Exec` and the match
  conditions.
* Contractor files keep `Name`, `Description`, `Icon`, `MimeType`, `Exec` and
  `MaxFileSize`.
* kglobalaccel components are sanitised as desktop entries.
* A file-manager menu (`Type=Menu`, only `ItemsList`, no profile) starts
  nothing itself and is removed. Its actions stay in their own files.
* A file that does not parse (a stray line, an invalid key such as `Exec[$e]`)
  is removed. If only an action's `Exec` does not parse, that action is
  removed and the rest of the file stays.

Examples of what is dropped:

* `X-KDE-ShowIfDBusCall`. File managers built on KDE Frameworks 5 call that
  D-Bus method on the host bus, with the selected files, each time they show
  the menu.
* `X-KDE-ShowIfRunning`, and `X-KDE-SubstituteUID` and `X-KDE-Username`, which
  run the action as another user.
* The file-manager actions' `ShowIfTrue` (a command run each time the menu is
  shown), `ShowIfRegistered`, `ShowIfRunning`, `ExecuteAs` and `Path`.
* An `Exec` in a service menu's `[Desktop Entry]`.
* kglobalaccel's `X-KDE-Shortcuts` (the default global shortcut). Desktop
  entries lose it too.

Icons and metainfo are mirrored without an app-ID name filter, because
desktop IDs are kept (5.4).

**Trade-offs.** All of these are always on, and there is no option for them.
Most match Flatpak, so the same apps lose the same things as Flathub builds. If
an app needs a dropped key, you can leave it unsandboxed with `exclude` or
`apps.<name>.enable = false`. The test names are unit tests in
`lib/tests/test_mkprofile.py`. The lib check `export-sanitisation` also builds
a wrapper and checks most of these rules on its output.

| what | risk without it | who is affected and what to do | evidence |
|---|---|---|---|
| key allowlist for desktop entries, actions, D-Bus services | A package's entry makes the host run or read something outside the sandbox (`X-KDE-SubstituteUID`, `X-GNOME-Bugzilla-ExtraInfoScript`, `AutostartCondition`, `X-DBUS-ServiceName`, ...). | Apps whose entries use keys outside Flatpak's list lose those features (bug-report scripts, KDE service types other than KRunner's, `DocPath`, legacy `Encoding`). | `exports.py` `ALLOWED_DESKTOP_ENTRY_KEYS`, `ExportSanitisation.test_desktop_key_allowlist` |
| autostart conditions become `Hidden=true` | Dropping a condition, `...-Autostart-enabled=false`, `X-GNOME-HiddenUnderSystemd=true` or `X-GNOME-Autostart-Phase` would start the app at every login, or in sessions that skipped it before. | Apps whose package ships a conditional, disabled or session-phase `etc/xdg/autostart` entry, for example "start at login" behind a GSettings key. They no longer start at login from that entry. Use the app's own "start at login" setting if it writes `~/.config/autostart`, or add your own autostart entry that runs the wrapper in `bin/`. | `ExportSanitisation.test_autostart` |
| localised variants only for display keys | Variants of keys that flatnix checks only in their plain form would get through. | None known. Translations of `Name`, `Comment`, `Keywords` and `Icon` stay. | `test_localised_variants_only_for_display_keys` |
| `Type` other than Application/Service removed | `Link` entries open arbitrary URLs from the menu. Unknown types are not checked. | Packages with `Type=Link` menu entries (documentation links). The links are gone from the menu. | `test_type_refused` |
| only `*.desktop` exported from `share/applications` | A package's `mimeapps.list` or `defaults.list` makes it the default handler for file types on the host. | Packages that ship such lists. Pick the default app yourself (file manager, Settings, `xdg-mime default`, Home Manager `xdg.mimeApps`). | `ExportPlan.test_desktop_entries` |
| D-Bus file name must be `<Name>.service` | If the file name and the name it activates disagree, a check by file name and the bus see different services. The D-Bus specification asks for matching names. | Packages whose service file name differs from its `Name`. The service is not activatable, so start the app first. | `test_dbus_service_refused` |
| MIME `<magic>` removed, glob weight 5, generated database removed (as Flatpak), `<root-XML>` and `<treemagic>` removed too (stricter) | An app takes over detection of other file types, for example makes HTML or PDF files open in it. | Apps defining new types that need content sniffing or XML root matching. Their files are recognised by name pattern only. | `test_mime_rewrite`, `test_mime_refused`, `ExportPlan.test_mime` |
| search providers `DefaultDisabled=true`, own `DesktopId` and `BusName` | Every shell search sends the typed text to the app. | GNOME users. Enable the app once in Settings, Search. | `test_search_provider`, `ExportPlan.test_search_providers` |
| KRunner plugin name and service filter | KRunner sends every query to a name the package picked, or the plugin shadows another one. | KDE users of apps whose plugin file is not named after the app ID or an owned name. They get no KRunner plugin. Enable kept plugins in KRunner's settings if they are off. | `ExportPlan.test_krunner` |
| other launch points: key allowlist per format, only actions that start the app, file removed when none is left, every launch file of the package checked | A service menu or file-manager action runs a host command next to the app's own action (`Exec=sh -c ...`) or runs it as another user. It can also make the file manager call D-Bus or run a command each time it shows the menu. A kglobalaccel component runs a host command on a global shortcut. | Packages whose menus run programs other than the app lose those actions, and `match.dropped` names each. File-manager menus (`Type=Menu`) are gone. KF5 service files in `share/kservices5` other than service menus that start the app are gone for host programs, but the app keeps them. kglobalaccel components of sandboxed apps have no default shortcut. Assign one in System Settings, Shortcuts. | `ExportPlan.test_service_menu_keeps_only_attributed_actions`, `test_service_menu_without_attributed_action_is_removed`, `test_contractor_and_file_manager_actions`, `test_kglobalaccel_component`, `test_launch_file_edge_cases`, `LaunchDiscovery` |
| kglobalaccel component named after the app ID or a desktop ID | A component under another app's name (`org.kde.konsole.desktop`) comes first on `XDG_DATA_DIRS` and receives the shortcuts the user gave that app. They then start the sandboxed app, for example a look-alike terminal. | Sandboxed apps whose component file has another name get no global shortcuts from it. KDE's own apps name it after their desktop ID. | `ExportPlan.test_kglobalaccel_component_is_named_after_the_app` |
| links out of the store removed (`bin/`, `sbin/`, `etc/`, `lib/`, `share/`) | The target is chosen after the build, also by the app through `$XDG_RUNTIME_DIR/app/<appId>`. Host programs read it unsanitised (service menus, autostart entries, programs on `PATH`). | Packages that link a file or directory of these trees to a path outside the store (`/run`, `/etc`, `/var`). The link is missing from the profile, but the app keeps it. If a host program needs such a link, create it in your own configuration. | `LaunchDiscovery.test_links_outside_the_store_are_removed`, `test_links_are_followed_before_dotdot`, `test_links_at_any_depth_and_in_loops`, lib check `export-links-outside-store` |
| strict parsing, malformed files removed | flatnix reads a file one way and the host another way. | Packages with malformed key files or MIME XML (rare). That file is missing. Report it upstream. | `test_parser_differentials`, `test_malformed_refused` |

### 5.5 Propagated user-env packages

`nix-support/propagated-user-env-packages` is not mirrored. The wrapper
writes a new file that lists `map wrap (p.propagatedUserEnvPkgs or [])`.
Those wrappers are computed at eval time and recursively, so propagated GUI
apps are sandboxed too. Store paths in the original file that this list does
not cover are dropped, with a build-log warning and an entry in the
manifest's `droppedPropagated`. This can lose a propagated package but never
the sandbox.

### 5.6 Bundles, Home Manager and opt-outs

* `passthru.flatnixSkip = true` is respected everywhere, unless the package
  is in `extraPackagesToWrap`. It lets package authors opt out, so the
  package decides and not the configuration. Both modules therefore warn
  about every package that sets it in a list their hooks wrap. On NixOS these
  are system and user packages, and the D-Bus service and unit packages while
  their hooks are on. There is no warning if `exclude` lists the package. The
  same goes for flatnix's own packages: the `flatpak` shim,
  `flatnix-migrate`, the `flatnix` command and `flatnix-permissions-diff`
  (compared by store path, `ownPackages`). The report marks the row `CHECK`
  (`selfOptOut`)
  ([security-tradeoffs.md 5.6](security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).
* `flatnixWrapped`, the name `home-manager-path` and, in
  `services.dbus.packages`, the name `system-path` decide nothing on their
  own. The hooks compare a wrapper with what they would build. They compare
  the environments by store path with each user's `home.path` and
  `config.system.path`. A package that carries `flatnixWrapped` and that these
  settings did not make gets a warning like `flatnixSkip`
  (`isClaimedWrapper`). A package that only has the shape of a wrapper is
  passed through by the builder and marked in the report (`foreignWrappers`,
  §5.1 rule 4).
* The NixOS hook leaves Home Manager's environment alone. The Home Manager
  module wraps `home.packages` itself, whatever `useUserPackages` says. If the
  NixOS module sees `options ? home-manager` and
  `security.flatnix.homeManager.enable` (default true), it adds the Home
  Manager module to `home-manager.sharedModules`. Without that, Home Manager
  apps installed through `useUserPackages` stay unwrapped, and the module
  warns.
* Other aggregates (buildEnv and symlinkJoin of several apps) are grouped at
  build time (§5.1 rule 4).

### 5.7 Wrapper output layout

interfaces.md §4.2 has the exact tree. The wrapper builds the package's
first output and its `outputsToInstall`. Those are a `cp -rs` mirror plus
the rewritten files, `share/flatnix/` and
`nix-support/flatnix-manifest.json`.

The other outputs (`dev`, `debug`, `doc`, `info` and others) are *inert
mirrors* of the original outputs (wrapPackage.nix `inertOutput`). They hold
only links to `share/{man,info,doc,gtk-doc,devhelp,licenses}`, `include`,
`lib/pkgconfig`, `share/pkgconfig`, `lib/cmake`, `share/aclocal` and
`lib/debug`. They are built only when a profile selects them, so wrapping
never builds or fetches them.

They are inert because buildEnv links `environment.extraOutputsToInstall`
outputs into the system and per-user profiles. On NixOS these are `doc` and
`info` by default, `debug` with `enableDebugInfo`, and `devdoc`, `devman` and
`devinfo` with `documentation.dev`. An original `doc` output could otherwise
put an unwrapped `bin/`, autostart entry, D-Bus service or unit into
`/run/current-system/sw`.

*Trade-off.* A program or data file outside those trees of a non-installed
output (for example a `dev` output's `bin/foo-config`) is not in the
profile. If you need one, list the package in `security.flatnix.exclude`,
which runs it unsandboxed. Or install that output through a profile flatnix
does not wrap. Debuggers may still load scripts that debug information names
(`lib/debug`), as for any package.

`name`, `pname`, `version`, `meta` (with the same `outputsToInstall` and
`priority`) and passthru attributes are preserved. `unwrapped = pkg`,
`flatnixWrapped = true` and `flatnixSpec` (the builder input) are added.
`bin/<x>` is a 2-line shell script (`pkgs.runtimeShell`, which is bash):

```sh
#!/nix/store/…-bash-…/bin/bash
exec /nix/store/…-flatnix-run-…/bin/flatnix-run --profile /nix/store/<wrapper>/share/flatnix/<appId>.profile.json -- /nix/store/<orig>/bin/<x> "$@"
```

flatnix does not use makeBinaryWrapper, because it costs a C compile per
binary and argv0 tricks are fragile. Shell startup takes about 1 ms.

### 5.8 Closure

`storeClosure` is a file with one store path per line, sorted and unique. It
holds the closure of these:

* the group's owner outputs in `outputsToInstall`
* the `/bin/sh` provider (`pkgs.bash`)
* `coreutils` (for `/usr/bin/env`)
* `flatpak-xdg-utils` (`xdg-open` and `xdg-email` through the portal on
  `PATH`)

`exportReferencesGraph` computes it in the same derivation, without an extra
closureInfo derivation. It excludes the launcher, `bwrap` and xdg-dbus-proxy,
which run outside the sandbox.

### 5.9 Overrides keyed by app ID

App IDs are only known at build time. So the module writes the relevant
`apps.*` entries into each wrapper's `spec.json`. These are the entries whose
key == `lib.getName p`, plus all entries whose key looks like an app ID
(contains a `.`). The builder applies the entry whose key == the resolved
app ID, then the one keyed by pname. pname wins on conflict. Before both it
applies the entries under an ID the app had earlier, so that an update does not
undo a narrowing: `eolRebasedFrom` ([updates.md](updates.md) 3) and
`org.flatnix.<pname>`.

Adding or changing an app-ID-keyed override rebuilds every wrapper, even if
it matches nothing. These are small runCommands. On a desktop it is about 200
derivations including the system manuals, against about 17 for a package-name
key. So the user documentation recommends package-name keys
([Per-app overrides](configuration.md#per-app-overrides)).

### 5.10 FHS mode (`buildFHSEnv` packages)

The design is in `docs/spawn.md` §7. This section describes what the code
does. A `buildFHSEnv` package (nixpkgs `build-fhsenv-bubblewrap`) is a
script that execs bubblewrap with an FHS root. Inside flatnix, `bwrap`
cannot create a user namespace. Allowing it would let the app rearrange its
own mounts and replace `/.flatpak-info`. So flatnix builds the FHS root
inside its single `bwrap` (§6.14) and never runs the package's script.

**Detection (evaluation, no IFD).** flatnix looks for `passthru.fhsenv` (a
derivation) and `passthru.args`, which `build-fhsenv-bubblewrap` sets. Other
builders can set
`passthru.flatnixFhs = { rootfs; runScript; multiArch; extraBwrapArgs; }`.
The spec gets `fhsEnv = { rootfs, init, launchers, multiArch,
extraBwrapArgs, extraPreBwrapCmds, triplet }`. `triplet` is the
host platform's `<cpu>-<kernel>-<abi>`. `rootfs`, `init` and `launchers` are
added to `exportReferencesGraph`. With `fhs.enable = false` the spec says
`disabled` and the builder passes the package through (reason
`fhs-disabled`). This holds with `force` too, because a normal wrapper would
only start a nested `bwrap` that fails.

**Init script.** `init` is an eval-time `writeShellScript`, so it is in the
closure. It runs
`/bin/ldconfig -f /etc/ld.so.conf -C /run/flatnix/fhs/ld.so.cache` with the
root's ldconfig, which is the 32-bit one for multi-arch roots, as in nixpkgs.
If that one cannot run without the multiarch filter, it uses the 64-bit
glibc's. Each launcher script sources the init first. It replaces nixpkgs'
static `container-init`. The environment is allowlisted (§6.6), so no
`LD_PRELOAD` can break the first dynamic exec.

**Launchers.** `launchers` is a small derivation of its own
(`flatnix-mkprofile fhs-launchers`, `lib/mkprofile/flatnix_mkprofile/fhs.py`).
A launcher is a `bin/` or `sbin/` entry of the package that is a bubblewrap
script. That is a small text file naming the root and `bwrap`. Several
launchers can share one root and run different programs, because their
`runScript`s differ. In nixpkgs that is `executableName`, or one buildFHSEnv's
bin linked into another's.

Nothing is matched by name. nixpkgs' bubblewrap command mounts each
launcher's own init script at `/init` (`--symlink <store path> /init`), which
is the one fixed point of `build-fhsenv-bubblewrap`. The init script sources
the root's `/etc/profile` and execs that launcher's `runScript`. For each
launcher the derivation writes `<launchers>/bin/<name>`. It holds
`source <init>` and then the commands of its `/init`, with
`PATH=${PATH#/run/wrappers/bin:}` after each `source /etc/profile`. The root's
profile puts the host's setuid wrapper directory first, and that directory
never exists in the sandbox (I5). The derivation also writes `launchers.json`
(launcher to script).

Some launchers cannot be handled. A launcher with no `/init` entry, or
several, cannot be told apart from the others. An `/init` can only be copied
if it is a bash or sh script (`#!` line) with exactly one line naming
`/etc/profile`, a plain `source /etc/profile`. Any other launcher is listed in
`launchers.json`'s `errors` and the wrapper build fails, instead of starting
the wrong program. The message names the package, the launchers and how to
leave it unsandboxed (`apps.<name>.enable = false`, `exclude` or
`fhs.enable = false`). In the report the decision is `error`.

`passthru.flatnixFhs` declares one `runScript`. flatnix builds its `/init`
(`source /etc/profile; exec <runScript> "$@"`). It applies while the package
has one bubblewrap script. With several the build fails the same way.

**Builder.** The package's launchers count as the package's own files (owner
SELF). Each one's `command.binaries` entry is its script under `launchers`,
and so are its bin script, desktop `Exec` and `command.default`. One script
under several names is one launcher.

An `Exec` line or the default command may name a launcher by its bare name or
by a path that leads to its bubblewrap script. This goes for desktop entries
and their actions, D-Bus services and unit `Exec*=`. An example is
`$out/bin/<name>` written into the package's own desktop entry. Both become
the launcher's script under `launchers`, also behind an `env` prefix. The
bubblewrap script is not in the sandbox, so the path as written would fail
with `execvp: No such file or directory`.

The group closure is that of the package's outputs, the root, the init and
`launchers` (each launcher's `/init` and `runScript`). It never follows a
reference into a bubblewrap script, so bubblewrap and `container-init` stay
out. `command.path` starts with the root's `usr/bin` and `usr/sbin`.

**Multiarch.** A multi-arch root adds the layer `nix-fhs:multiarch`
(`--allow=multiarch`) after nix-overrides, so user overrides can take it away
again. This is the one grant FHS mode takes from the package's metadata
(`fhsenv.isMultiBuild`, `passthru.args.multiArch`, `flatnixFhs.multiArch`).
Without it no 32-bit program of the root runs.

Flatpak's multiarch filter also stops filtering socket families
(`seccomp/README.md`: i386 `socketcall`). So `socket(AF_ALG)`, `AF_VSOCK`,
`AF_PACKET`, `AF_KEY`, ... reach the kernel and may autoload its modules,
where the plain filter returns `EAFNOSUPPORT`. While the grant is in effect
after the user's overrides, the manifest has `fhs.multiarchFilter = true` and
the report says `CHECK`. `apps.<name>.permissions = [ "--disallow=multiarch" ]`
removes it, and 32-bit programs then die of SIGSYS.

The report line is not limited to FHS mode. Whenever the filter is on after every
layer, the group's `multiarch.from` lists the layers that granted it
(`flathub:<id>`, `nix-overrides:<id>`, `nix-fhs:multiarch`,
`apps.<name>.permissions`). A `--disallow=multiarch` drops the layers before
it. The report names them in one line per group (security-tradeoffs.md 1.3).
The line is a `CHECK` when a `nix-` layer granted it and a `NOTE` otherwise. A
Flathub entry's grant was written for Flathub's build. The nixpkgs build that
receives it may be 64-bit only.

**The profile's `fhs` object** gains `rootfs`, `init`, `ldSoConf`,
`glibcEtc`, `launcherInits` and `multiArch`. The manifest group gets
`fhs = { rootfs, multiArch, dropped, check, multiarchFilter }`.

* `ldSoConf` is nixpkgs' `container-init` list with the host's multiarch
  triplet, for example `aarch64-linux-gnu`. `container-init` always writes
  `x86_64-linux-gnu`.
* `launcherInits` maps the path of each bubblewrap script of the package to
  the init script its launcher runs instead. A package can reach a launcher by
  its path and not through its own `bin/` entry. `wrapProgram` (makeWrapper or
  makeBinaryWrapper) around a launcher moves the launcher's link to
  `bin/.<name>-wrapped` and puts a wrapper that execs that path at
  `bin/<name>`. `appimageTools` packages that set or unset variables do this.
  The wrapper is the package's own program and runs as it is, with its
  variables. flatnix-run links each path in `launcherInits` to its init
  (§6.14), so the wrapper's exec reaches the init instead of a missing file.
* `glibcEtc` lists the `etc/` directories the root's dynamic loaders read
  `ld.so.cache` from. It is found from the files, not from store names. The
  `PT_INTERP` (dynamic loader) of every ELF file in the root's `ldSoConf`
  directories gives the loader's store path. glibc's `libc.so.6` names its own
  `ld.so`, 64- and 32-bit. That loader reads `ld.so.cache` from its store
  path's `etc/` (nixpkgs' glibc). Each such path in the closure with a real
  `etc/` directory is listed. A directory that is a link into the store is
  scanned, because a `buildEnv` root links a directory only one package
  provides. The root's own aliases (`lib64 -> /usr/lib64`) resolve outside the
  store and are skipped. An empty result is logged as a warning. More than 8
  loaders (the launcher's limit) fail the build.

**The package's own `bwrap` options are never applied.** `extraBwrapArgs`
and `extraPreBwrapCmds` are part of the package (`passthru.args`), and a
package must not pick its own grants (§1, `docs/spawn.md` §7.4). Every entry
is listed in `fhs.dropped` with the reason. flatnix keeps no list of "known"
options, because which ones a launcher sets is per-package knowledge. So
every entry, and every non-empty `extraPreBwrapCmds`, makes the report say
`CHECK`. Grant what is needed with `apps.<name>.extraBinds` or `permissions`.
`privateTmp`, `unshare*`, `dieWithParent` and `chdirToPwd` are ignored.
flatnix's per-app `/tmp`, namespaces and cwd rules apply.

**Excludes.** Lutris, Heroic, Bottles, itch, appimage-run and steam-run stay
in the built-in excludes (§5.1 rule 5). Steam is wrapped (§9.3). `steam-run`
runs arbitrary programs, which is of little use in a sandbox without home
access. `extraPackagesToWrap` sandboxes it with the strict profile plus the
user's grants (`vm-fhs-env`).

## 6. Launch-time decisions

### 6.1 Instance ID and directories (shared with real Flatpak)

The base is `realpath($XDG_RUNTIME_DIR)/.flatpak` (created 0755 if missing).
The portal looks under its own `g_get_user_runtime_dir()`, so the launcher
and the portal must agree on `XDG_RUNTIME_DIR`. On NixOS both are
`/run/user/$UID`.

1. **GC first.** This is an exact port of
   `flatpak_instance_iterate_all_and_gc()`. It looks at every all-digits
   directory whose `.ref` exists, has `st_mtime + 3 < now`, and which
   `F_GETLK` reports as unlocked. It runs `rm -rf <id>` and `<id>-private` on
   them. Per-app directories are GC'd as Flatpak does it.
2. **Allocate.** The ID is `getrandom u32` as decimal. The launcher calls
   `mkdir(base/id, 0755)`, retries on `EEXIST` and fails on anything else. It
   creates `id/.ref` (O_CREAT, 0644, empty) and takes `F_SETLK F_RDLCK` on it,
   held on an fd that is `O_CLOEXEC`. The launcher keeps the lock until the
   sandbox has exited (§6.12), like the per-app lock of item 7. `bwrap`'s
   `--lock-file` takes a second read lock, but only after all mounts. On a
   loaded machine that can be later than the 3-second mtime grace in step 1,
   which Flatpak relies on. With numeric IDs, the
   portal, the Background portal, `flatpak ps` and Flatpak's GC cannot tell
   flatnix instances from Flatpak's.
3. `id-private/` (0700) holds `run-environ` (0400, the caller's environ,
   NUL-separated), as in Flatpak.
4. `id/info` is the full keyfile (§6.2), 0644, written atomically. Two fds
   opened O_RDONLY on it are used for `--file` and `--ro-bind-data`.
5. `id/bwrapinfo.json` is opened with `open(O_RDWR|O_CREAT|O_TRUNC, 0644)` and
   passed as `--info-fd`.
6. `id/pid` is `bwrap`'s pid (the launcher's child, §6.12), as in Flatpak's
   spawn path.
7. **Per-app directory.** `base/<appId>/` has `.ref`, `tmp/`, `xdg-run/` and
   `dev-shm/` (if `per-app-dev-shm`), as in
   `flatpak_instance_ensure_per_app_*`. The runtime directory members are
   created on the host as symlinks inside `xdg-run/`. `.flatpak`, `bus`,
   `wayland-N`, `pulse`, `doc`, `app` and `p11-kit` link to
   `../../flatpak/<m>`, and `flatpak-info` links to `../../../.flatpak-info`.
   If a real Flatpak with the same app ID is installed, both share `tmp`,
   `xdg-run` and `~/.var/app/<appId>`. This is intended, because the same
   identity shares the same data.
8. **eol-rebase data migration** (`run/appdata.rs`, `docs/updates.md` §3).
   The profile's `match.eolRebasedFrom` can name the ID that Flathub renamed
   the app from. The launcher then handles `~/.var/app/<old>` before it
   creates `~/.var/app/<appId>`, as Flatpak's `previous_ids` handling does.
   If the new directory is missing, it renames the old one and leaves a
   symlink `<old> -> <appId>`. Every previous directory that exists is
   exposed read-write. A failure is only a warning. [+] An old ID that is
   installed as a real Flatpak is skipped. Its directory is neither moved
   nor exposed.

### 6.2 `/.flatpak-info` content

It is written with a port of `flatpak_context_save_metadata(flatten=TRUE)`
plus the app-info groups. The groups and keys are:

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
`runtime-commit` are omitted. Without these keys, xdg-desktop-portal's
`remap_path` passes paths through unchanged. That is correct, because store
paths are at the same location inside and outside. `extra-args`, `sandbox`,
`build` and `devel` are omitted too.

### 6.3 bwrap argv (canonical order)

All arguments go into a sealed memfd and are passed as `--args <fd>`
(NUL-separated, `flatpak_bwrap_bundle_args`). The final exec is
`execve(bwrap, ["bwrap","--args",N,"--",cmd,args…], envp=[])`. Every fd
that is not explicitly passed is O_CLOEXEC. The section letters A to P
follow the order of Flatpak's `flatpak_run_app()` (`common/flatpak-run.c`),
and `launcher/src/run/mod.rs` marks the same sections. The tags are `[=]`
for identical to Flatpak, `[≈]` for adapted to the Nix store, `[+]` for
flatnix only and `[−]` for omitted.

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
                never into other sandboxes' data (linktrust.rs, security-tradeoffs.md 6.11). Every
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
          non-NixOS system fonts as Flatpak: /usr/share/fonts → /run/host/fonts, /usr/local/share/fonts →
          /run/host/local-fonts, /var/cache/fontconfig (or /usr/lib/fontconfig/cache) → /run/host/fonts-cache
          (else an empty read-only tmpfs there);
          [+] the share/fonts of the user's Nix profiles (/etc/profiles/per-user/$USER, ~/.nix-profile,
          $XDG_STATE_HOME/nix/profile; realpath in the store) → /run/host/profile-fonts/<n>, with the
          <package>/share/fonts directories its links point at (font farms, §6.4) at their store paths;
          every one of these is a <remap-dir as-path="<host path>"> in font-dirs.xml
          (security-tradeoffs.md 6.10)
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

When `$HOME` is not exported (no `home`/`host`), Flatpak emits
`--dir $HOME`, an ephemeral, writable directory on the root tmpfs. With
`readOnlyRoot`, flatnix emits `--tmpfs $HOME` at the same position instead. So
the home stays writable and ephemeral while `/` is read-only. Chromium's
`~/.pki` and apps that ignore XDG need this. Paths under `$HOME` (`.var/app`,
persist) are mounted on top as in Flatpak.

**Mounts in a host directory** (`launcher/src/run/places.rs`). `bwrap` mounts by
path. It turns the file descriptor of `--bind-fd` back into its path and looks
up the place of each mount below the mounts before it. The place of a grant of
`~/Documents/work` next to one of `~/Documents` is in a directory that other
programs can write. One of them could replace a directory during the start and
change what `bwrap` finds. `bwrap` compares the two files at the end. But it
looks up the place once more for that and can find the directory as the outer
grant shows it.

So the launcher compares these mounts itself before the app runs:

* A mount counts if its place is below an earlier bind of a host directory. It
  does not matter whether that one is read-only. An `extraBinds` entry with
  `mode = "dev"` counts everywhere, because `bwrap` does not compare its source.
  A source in the store does not count, because no app can change it.
* `bwrap` waits for the launcher if one of these mounts has a source on the host.
  Only a start with `options.network` waits as well. The wait makes a start about
  2 ms longer with a few such mounts, and about 6 ms with a `home` grant or
  `options.network`. With a setuid `bwrap` nothing is compared, because the
  launcher cannot look at its child in `/proc`.
* `bwrap` does not get a mount that a later one covers, for example the first of
  two binds with the same place. So every mount that it makes can be seen. If the
  place of a mount leads through a link that the launcher makes in the sandbox,
  `bwrap` gets the place behind the link.
* An outer bind also shows what is mounted below its directory on the host, such
  as a second disk. To tell those mounts from the ones of `bwrap`, the launcher
  puts a layer right below each mount that it compares: an empty tmpfs, or
  `/dev/null` for a file. The host can have two mounts at one place as well. The
  lower one is not taken for a layer, whatever it is called: no mount of the host
  has the device of a tmpfs that `bwrap` has just made, and nobody can rename
  `/dev/null`. The launcher reads the devices of the host before `bwrap` starts
  and again after the last mount. So a mount that goes away or comes during the
  start is known too. If the host has a mount on a `/dev/null`, no file passes.
  The message says where that mount is.
* At each place there must be a mount with a layer. A bind must show the file or
  directory that the launcher opened (the same device and inode). It must be
  read-only if the launcher asked for that. One mount counts for one place only,
  and `bwrap` makes one for each place. So if all places are right, none of the
  binds shows a directory elsewhere. A mount that shows the directory only
  somewhere below its own root does not count.
* If a mount is not in its place, the launcher kills the sandbox before the app
  runs and exits with 126. The message names the place and says to start the app
  again. If every start ends like this, look for an `extraBinds` entry whose place
  (`dest`, or `src` without one) leads through a link to or above another mount.
  The link can be in a shared directory or in the app's own home, where an
  earlier start with other permissions may have left it. Give the real path as
  `dest` then.

**How `bwrap` waits** (`launcher/src/run/gate.rs`). After the last mount `bwrap`
gets `--file`, which copies a file to `/.flatnix-ready`. It reads from one end of
a socket pair. In the launcher's end lies a byte that nobody has read:

* If the launcher closes its end or is killed, the kernel resets the connection.
  `bwrap` cannot read then and ends. So no app runs without the comparison, and
  this does not depend on another process.
* To start the app the launcher reads the byte and then closes its end. `bwrap`
  gets an empty file and goes on. The file stays in the sandbox.

`bwrap` creates the file before it reads, which tells the launcher that all mounts
are made. At this point `bwrap`'s child has not entered the user namespace of the
app. So no app can look into it, even one that shares its PID namespace. The
kernel can refuse the launcher access for a moment as well. The start ends if it
does so for 5 seconds. `options.network` connects the network during the same
wait.

An editor that replaces a granted file at that moment ends the start as well,
because Linux removes a mount when its mount point is replaced.

### 6.4 Host closures (`/etc/flatnix/host.json`)

Wrappers must not depend on the host configuration (§3). So the module
writes this file and the launcher reads it (`profile.hostClosures.index`):

```json
{ "schemaVersion": 1,
  "closures": { "/nix/store/…-graphics-drivers": "/nix/store/…-closure-info/store-paths",
                "/nix/store/…-graphics-drivers-32": "…", "/nix/store/…-fontconfig-etc": "…", "/nix/store/…-alsa-conf": "…" } }
```

Keys are store-path roots. Values are closureInfo `store-paths` files. The
module's roots are:

* GPU: `config.systemd.tmpfiles.settings.graphics-driver."/run/opengl-driver"."L+".argument`,
  and the `-32` one if it exists, only when `hardware.graphics.enable`. This
  is driversEnv, which includes `extraPackages` such as NVIDIA and VA-API
  drivers.
* fonts: `config.environment.etc.fonts.source` (when fontconfig is enabled).
* alsa: the sources of `environment.etc."asound.conf"` and
  `environment.etc."alsa/conf.d"` when they are defined.

The launcher does this for every host path it exposes
(`/run/opengl-driver`, `/run/opengl-driver-32`, `/etc/fonts`, `/etc/alsa`,
`/etc/asound.conf`, `LOCALE_ARCHIVE` and its versioned names):

1. `S = store root of realpath(path)`.
2. If `S` is a key in an index, bind every path in that closure.
3. Else, if `hostClosures.fallback == "nix-store"`, run
   `<tools.nixStore> -qR S` with the system's nix configuration only
   (`NIX_USER_CONF_FILES=/dev/null`, `NIX_CONFIG` and `NIX_CONF_DIR` unset). An
   app with a home or xdg-config grant can write `~/.config/nix/nix.conf`, and
   its `plugin-files` would load into this process outside the sandbox. The
   result is cached in
   `$XDG_RUNTIME_DIR/.flatnix/cache/v2/closures/<basename S>`. Store paths are
   immutable, so the cache is never invalidated. It is on a tmpfs and starts
   empty after a reboot.
4. Else bind `S` alone and warn.

**Cache location (security).** The cache is
`$XDG_RUNTIME_DIR/.flatnix/cache/v2/{closures,farms}` (directories 0700,
files 0600). It is not in `$XDG_CACHE_HOME/flatnix`, because any app with home
access could write there and make the launcher bind arbitrary store paths into
later sandboxes. The runtime-directory path is on the export guard list and
the `extraBinds` source guard, so no sandbox can reach it. Reads use
`O_NOFOLLOW`. Writes go to an `O_EXCL|O_NOFOLLOW` temporary file that is
then renamed. Entries are validated again on read. A closure must contain
its own root, and a farm entry must be `<root>/share/icons` (font farms, in
`font-farms`: `<root>/share/fonts`). A `~/.cache/flatnix` from older versions
is ignored and can be deleted.

**Store binds never follow links.** Every store path bound from a closure,
the host index, the cache or an icon farm is checked with `lstat` first. A
store root that is itself a symlink becomes `--symlink <target> <path>`. Any
path whose realpath differs from itself is refused. Paths whose root is
already bound are skipped.

**Icon farms** are directories of symlinks such as the system profile's
`share/icons`. Only farms whose realpath is in the store are walked (depth
≤ 4). For each link target only `<package>/share/icons` is bound, never the
whole package and never the farm root itself. Nested farms are followed.
Closures are not bound, because icons are data. The nixpkgs flatpak
`fix-fonts-icons.patch` uses the same rule. The result is cached keyed by
`realpath(farm root)`.

`$XDG_DATA_HOME/icons` is mounted at `/run/host/user-share/icons` but not
walked. Per-user profiles (`/etc/profiles/per-user/$USER/share`,
`~/.nix-profile/share`) are used only when their realpath is in the store.
They are not walked either. Binding the targets of their icon farms would
list the user's Home Manager and `nix profile` packages under `/nix/store`
and in `/proc/self/mountinfo`. Flatpak exposes no such list.

Only the icon themes of these profiles are mounted, at
`/run/host/profile-share/<n>/icons/<theme>`. A theme is a
`share/icons/<theme>` with an `index.theme` whose realpath is a directory of
one package, not one the profile merged. `hicolor` and `locolor` are left out,
because apps install their icons there. So themes installed with Home Manager
apply in the sandbox, but other apps' icons from those profiles do not.

[+] **Font farms.** Each profile's `share/fonts`, where Home Manager installs
fonts, is walked like an icon farm. Only `<package>/share/fonts` of each link
target is bound. A link can lead through another package on its way. An
example is the flatnix wrapper of a font package, whose `share`,
`share/fonts` or entries link on into the original. Then that package's links
are recreated with `--symlink`, and nothing else of it. So the sandbox can
list the font packages of the profile, but not its other packages or the
profile's own store path
([security-tradeoffs.md 6.10](security-tradeoffs/06-host-exposure.md#610-host-fonts-system-fonts-and-your-nix-profiles-fonts)).

**Granted symlinks into the store** [+]. A `--filesystem` grant, or a path
below one, can be a symlink into `/nix/store`, as Home Manager dotfiles are.
It is not refused as `/nix` would be. The closure of its target's store root
(index or fallback) is bound read-only, and the link is recreated as Flatpak
does for any symlink. A grant that names `/nix` or the store directly stays
refused ("reserved by flatnix"). A link through `/nix/var/nix/profiles` is
refused too.

**ALSA.** `/etc/asound.conf` is bound from its realpath. `/etc/alsa` is walked
file by file (depth ≤ 3). Each file is bound from its realpath at its own name.
The closures of the store roots behind those files are bound through the index
or the fallback. With PipeWire's ALSA plugin configured, this brings PipeWire's
closure (about 200 store paths) into the sandbox, read-only.

This is done only for apps with sound access. Each store mount adds about 50
µs to `bwrap`'s set-up (§8.5), and other apps cannot use the files. Sound
access means `sockets=pulseaudio`, `devices=all`, any `extraBinds`, or a
granted filesystem that may contain a sound server socket. Those are `host`,
`xdg-run[/...]` such as `xdg-run/pipewire-0`, or a path below `/run`.

**Single files.** Files that only need their own content are bound by
following symlinks, with no closure. These are CA bundles, zoneinfo and
`LOCALE_ARCHIVE`. For `LOCALE_ARCHIVE` its store root is bound, and the
variable is set to the realpath inside the sandbox. The host value is usually
under `/run/current-system`, which does not exist there, and glibc would fall
back to the C locale. [+] The same holds for `LOCALE_ARCHIVE_2_27` and
`LOCALE_ARCHIVE_2_11`, which glibc reads first. Home Manager on other
distributions sets only `LOCALE_ARCHIVE_2_27`.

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
`<seccomp.filtersDir>/stacked/no-io-uring.bpf`. If it is missing, that is a
hard error too. It passes both files as `--add-seccomp-fd <fd>`, Flatpak's
first, because bwrap refuses `--seccomp` together with `--add-seccomp-fd`. The
stacked filter returns `ENOSYS` for `io_uring_setup`, `io_uring_enter` and
`io_uring_register` and allows everything else. The kernel applies the
strictest result of all loaded filters, so Flatpak's filter acts as before.
Spawn sub-sandboxes stack it too when their caller's profile says `deny`
(security-tradeoffs.md 1.5, seccomp/README.md).

### 6.6 Environment (allowlist, deliberately stricter than Flatpak)

Flatpak 1.18.6 passes the whole host environment to the app, except the
variables on its unset list. flatnix builds the environment from scratch,
in Flatpak's precedence order:

1. **Host allowlist** (copied if set). The list is compiled into the launcher
   as `const HOST_ENV_ALLOWLIST`. Its only patterns are `LC_*` and `PROBE_*`.
   * User, locale and session: `HOME USER LOGNAME USERNAME REAL_NAME
     HOSTNAME EMAIL_ADDRESS TERM COLORTERM LANG LANGUAGE LC_*`
     `GDMSESSION XDG_CURRENT_DESKTOP XDG_SESSION_DESKTOP XDG_SESSION_TYPE
     XDG_SESSION_CLASS DESKTOP_SESSION XDG_SEAT XDG_VTNR TZ`
   * Display: `DISPLAY WAYLAND_DISPLAY` (subject to the socket logic)
   * Toolkit and display hints: `GTK_THEME GTK_IM_MODULE QT_IM_MODULE
     QT_IM_MODULES XMODIFIERS SDL_IM_MODULE GDK_SCALE GDK_DPI_SCALE
     QT_SCALE_FACTOR QT_SCREEN_SCALE_FACTORS QT_AUTO_SCREEN_SCALE_FACTOR
     QT_ENABLE_HIGHDPI_SCALING QT_QPA_PLATFORM QT_QPA_PLATFORMTHEME
     QT_WAYLAND_DISABLE_WINDOWDECORATION QT_STYLE_OVERRIDE XCURSOR_THEME
     XCURSOR_SIZE MOZ_ENABLE_WAYLAND NIXOS_OZONE_WL
     ELECTRON_OZONE_PLATFORM_HINT SDL_VIDEODRIVER _JAVA_AWT_WM_NONREPARENTING
     GTK_USE_PORTAL`. `GDK_BACKEND` is not passed, because Flatpak unsets it.
   * Accessibility: `NO_AT_BRIDGE ACCESSIBILITY_ENABLED
     QT_LINUX_ACCESSIBILITY_ALWAYS_ON`
   * GPU selection: `DRI_PRIME __NV_PRIME_RENDER_OFFLOAD
     __NV_PRIME_RENDER_OFFLOAD_PROVIDER __GLX_VENDOR_LIBRARY_NAME
     __VK_LAYER_NV_optimus LIBVA_DRIVER_NAME VDPAU_DRIVER MESA_LOADER_DRIVER_OVERRIDE`
   * Startup notification and launch bookkeeping: `XDG_ACTIVATION_TOKEN
     DESKTOP_STARTUP_ID GIO_LAUNCHED_DESKTOP_FILE GIO_LAUNCHED_DESKTOP_FILE_PID`
   * Proxies: `http_proxy https_proxy ftp_proxy no_proxy all_proxy` and their
     upper-case forms (usable only with `shared=network`)
   * Nix: `LOCALE_ARCHIVE`, `LOCALE_ARCHIVE_2_27`, `LOCALE_ARCHIVE_2_11`,
     each rewritten to its realpath (§6.4)
   * Probe hook: `PROBE_*` (only in probe builds)
   * Per-profile additions: `options.extraEnvPassthrough`, exact names only
     (module option `security.flatnix.apps.<name>.envPassthrough`)
2. **Flatpak defaults.** Everything in Flatpak's unset list stays absent.
   * `PATH=<profile.command.path joined>` (instead of `/app/bin:/usr/bin`)
   * `XDG_CONFIG_DIRS=<each group output>/etc/xdg:/etc/xdg`
   * `XDG_DATA_DIRS=<each group output>/share:/run/host/user-share:/run/host/profile-share/<n>…:/run/host/share`
   * `SHELL=/bin/sh`

   With `options.hostTheming` (§6.13) these are added:
   * `/run/host/user-home-share` after `/run/host/user-share` in
     `XDG_DATA_DIRS` (when `~/.themes` or `~/.icons` has entries)
   * `/run/host/user-config` first in `XDG_CONFIG_DIRS` (when `kdeglobals` is
     mounted)
   * `XCURSOR_PATH=<each XDG_DATA_DIRS entry>/icons`
   * `/run/host/qt-plugins/<major>` at the end of `QT_PLUGIN_PATH`, when Qt
     plugins are exposed. This happens after step 3, so after a value the
     context sets.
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
   (`env::match_session_type`, also in Spawn sub-sandboxes and relaunches).
   When exactly one display is reachable inside, the variable is `x11` or
   `wayland`. With both displays or neither, it keeps the host's value or
   stays unset. X11 is reachable when `DISPLAY` is set. Wayland is reachable
   when `WAYLAND_SOCKET` is inherited, or when the launch bound a Wayland
   socket (the session's or a relaunch caller's) and `WAYLAND_DISPLAY` is not
   empty.
   * A bound socket counts also when `WAYLAND_DISPLAY` is unset. The
     launcher's own environment then had none. It bound the default
     `wayland-0` and, as Flatpak does, leaves the variable unset. libwayland
     falls back to that name.
   * A `WAYLAND_DISPLAY` that names no socket does not count. With a
     Wayland grant on a session without a compositor socket, the host's
     value stays set, as in Flatpak. `flatpak_run_add_wayland_args` unsets it
     only without the grant.
   * A value that the context `[Environment]` sets or unsets wins and is
     never changed. That is Flathub's `--env=`, `apps.<name>.environment` or
     an override file. The same goes for a value that a relaunch or Spawn
     caller passes explicitly (`--env-fd` or `--unset-env`, docs/spawn.md
     §5.6). flatpak-portal puts only the caller's explicit variables there,
     and zypak does not pass this one.
   * A sandbox-mode sub-sandbox gets no context `[Environment]`
     (docs/spawn.md §5.6), so `apps.<name>.environment.XDG_SESSION_TYPE`
     does not reach it. There the variable follows the sub-sandbox's own
     sockets unless the caller passes it.

   `FLATNIX_DEBUG=1` logs `session type: XDG_SESSION_TYPE=<old> -> "<new>"`
   when it changes. `<old>` is quoted as a Rust string, or `unset`. On a
   relaunch it can come from the caller.

   *Why.* Flatpak passes the host's value, also to an app that has only
   one of the two displays. `flatpak-run-wayland.c` unsets only
   `WAYLAND_DISPLAY` and `WAYLAND_SOCKET`, and `flatpak-run-x11.c` only
   `DISPLAY`. Chromium picks its Ozone platform from this variable alone
   (`ui/linux/display_server_utils.cc`, `SetOzonePlatformForLinuxIfNeeded`).
   It takes `wayland` if the value is `wayland`, else `x11`. This applies to
   Chromium 140 to 156 (Electron 38 to 45), where `--ozone-platform=auto` is
   the default. It also applies to older builds started with
   `--ozone-platform-hint=auto`. Electron's
   `ELECTRON_OZONE_PLATFORM_HINT=auto` set that until Electron 38 removed the
   variable. Two failures follow:

   * An app with only X11 on a Wayland session picks Wayland and exits with
     "Failed to connect to Wayland display … The platform failed to
     initialize". These are Flathub's `--socket=x11` apps without Wayland,
     whose X11 the X11 policy keeps. The database has 907 of them, 110 on an
     Electron or Chromium base (docs/wayland-only.md §1). Only the builds
     named above fail, and only when nothing passes `--ozone-platform`
     itself, as many Flathub start scripts do.
   * An app with only Wayland picks X11 and exits with "Missing X server or
     $DISPLAY". This happens when the X11 policy rewrote its `x11` to
     `fallback-x11` (docs/wayland-only.md §2) and the session type is `tty` (a
     compositor started from a console login) or unset (no logind).

   Flathub apps avoid the first failure with their own start script.
   Flathub's `dev.ftb.ftb-app` passes `--ozone-platform=x11`, for example.
   flatnix runs the nixpkgs package, which has no such script. Chromium 157
   changed the rule upstream to the same idea (commit `114ae267e6d7`, "Pick
   the Ozone platform whose display server can be reached"). The display that
   can be reached wins, and the session type only breaks ties. Step 6 applies
   this for every program in the sandbox, whatever its Chromium version. It
   needs no knowledge of the app or its toolkit. It is stricter about a
   dangling `WAYLAND_DISPLAY`. Chromium 157 counts any non-empty value, step 6
   only a socket the launch bound.

   Other toolkits are not affected either way. GTK 3 and 4 and SDL try their
   backends by connecting (`GDK_BACKEND` is never passed), and Firefox looks
   at `WAYLAND_DISPLAY`. Qt 5.15 and 6 order their platform plugins by the
   session type but keep `xcb` or `wayland` as a fallback
   (`qguiapplication.cpp`, `createPlatformIntegration`). Step 6 only saves
   them a failed attempt.

   *Trade-off.* A sandbox with one display sees a session type that differs
   from the host's. An app that reads `XDG_SESSION_TYPE` for something else
   acts as on that session type. For example, a screen recorder that uses the
   ScreenCast portal only on `wayland` would grab the X server instead. On a
   Wayland session that shows only Xwayland windows. Such an app has only X11
   in its sandbox, so X11 capture is what it can do. A feature may do less,
   but access does not widen. The variable grants nothing, and the sandbox's
   sockets are unchanged.

   This is on for every app, with no switch. It affects x11-only apps on a
   Wayland session, and apps whose X11 the policy withheld when the host's
   session type is not `wayland`. To set the value for one app, use
   `apps.<name>.environment.XDG_SESSION_TYPE = "<value>"` (`null` keeps it
   unset). flatnix then leaves it alone. To run an x11-only app natively on
   Wayland, grant Wayland instead
   (`apps.<name>.permissions = [ "--socket=wayland" ]`), which the X11 policy
   then handles as for any app. A program that needs a fixed value in a Spawn
   sub-sandbox passes it in its Spawn request.

   The tests are in `launcher/src/run/env.rs`
   (`session_type_names_the_only_display`), `vm-x11-policy` and
   `vm-electron`. `vm-x11-policy` checks x11-only, Wayland-only, both and no
   display under host types `wayland`, `x11` and `tty`. In `vm-electron` an
   x11-only Electron 45 app maps an Xwayland window with
   `--ozone-platform=x11`. The same app with `XDG_SESSION_TYPE=wayland` in its
   own environment exits with "Failed to connect to Wayland display".

### 6.7 D-Bus proxy

This is an exact port of `flatpak-run-dbus.c`. One xdg-dbus-proxy process
serves all buses. It is started inside `bwrap` with a mirror of every
top-level directory of the host root. They are read-only, except that `tmp`,
`var` and `run` are read-write. Symlinks are recreated and `.flatpak-info` is
skipped. The proxy also gets `--bind $XDG_RUNTIME_DIR/.dbus-proxy` and
`--perms 0600 --file <fd> /.flatpak-info`. It has no unshare and no seccomp.
Its environment is the launcher's own, as in Flatpak.

The sockets are made with `mkstemp` in
`$XDG_RUNTIME_DIR/.dbus-proxy/{session,system,a11y}-bus-proxy-XXXXXX`. The
rules are Flatpak's (`common/flatpak-run-dbus.c`). They include the implicit
`--own=<appId>.*`, `--own=org.mpris.MediaPlayer2.<appId>.*`, the portal
`--call`/`--broadcast` pair and the fixed a11y list. The portal call rule is
narrowed by default (below). `FLATNIX_LOG_DBUS=session,system,a11y` adds
`--log` to the matching buses.

Sync uses one `pipe2(O_CLOEXEC)`. The read end goes to the app `bwrap`'s
`--sync-fd`. The write end goes to the proxy as `--fd=<w>`, and to the Wayland
security context. The launcher blocks until the proxy writes `x` (it is
listening), then continues. If the proxy fails, the launch is aborted (I1).

[+] The proxy and its `bwrap` ignore SIGHUP, SIGINT and SIGTERM. So the proxy
lives exactly as long as the sandbox that holds the sync fd. Stopping the
app's systemd service or scope, also at logout, sends SIGTERM to every
process in it at once. If the proxy died first, it would close the buses and
the Wayland security context under an app that is still shutting down.
Chromium-based apps abort on a lost D-Bus connection (SIGTRAP and a core dump,
seen with Electron 33 in `vm-zypak`). SIGKILL, such as systemd's stop timeout,
still ends the proxy.

[+] **When the proxy dies while the app runs.** A crash, the out-of-memory
killer or a SIGKILL can still end the proxy under a running app. The app
keeps running without bus access, as under Flatpak. Its bus sockets
(`/run/flatpak/bus`, `$XDG_RUNTIME_DIR/bus`, the system and a11y bus sockets)
are binds of the proxy's sockets. An open connection reads end-of-file and a
new connection is refused. Nothing in the sandbox leads to the host's buses,
so the app can never reconnect around the proxy. Most GLib apps exit when
their bus connection closes. Others carry on without D-Bus features.

Flatpak says nothing in this case. flatnix-run watches the proxy (§6.12, item
8) and reports it once, on stderr and in the journal. It also removes the
stale sockets that a killed proxy leaves in `$XDG_RUNTIME_DIR/.dbus-proxy`.
The proxy is not restarted. A new proxy would need the sandbox's binds
changed, and a restart loop would hide a proxy that keeps crashing. Restart
the app to get its buses back.

The flake check `proxy-parity` (`tests/proxy_parity.py`) holds the rules to
Flatpak's. For every app and architecture of the Flathub database it
computes Flatpak's proxy argv from Flatpak's source. It compares that with
the argv the launcher prints for the app's Flathub base layer. It accepts
only these differences:

* the escape grants and sockets that flatnix does not take from Flathub
  ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub))
* the DynamicLauncher rules below
  ([3.1](security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in))
* the narrowed grants of names on a desktop shell's connection
  ([4.9](security-tradeoffs/04-identity-permissions-and-data.md#49-grants-of-names-that-share-a-desktop-shells-connection-are-narrowed))

The check keeps its own copy of the host-escape services listed in
[5.3](#53-permission-merge-mkprofile). It fails if mkprofile drops a grant as
an escape that reaches none of them. So an escape filter that grows beyond
the documented list shows up as a difference from Flatpak. The check then runs
the real proxy with both argvs for a sample of apps. Every probe name must get
the same reply to `RequestName`, `NameHasOwner` and a method call.

Like Flatpak, the launcher grants no bus name beyond these rules. An app that
asks for a name outside them gets the error it gets under Flatpak
([troubleshooting.md](troubleshooting.md#an-app-fails-when-it-asks-for-a-bus-name)).

[+] **DynamicLauncher is opt-in per app.** With it, an app can add menu
entries that run `flatpak run` of itself. flatnix blocks it by default as an
extra safeguard. An app opts in with `options.dynamicLauncher` (module option
`apps.<name>.dynamicLauncher`, default `false`). xdg-dbus-proxy has no deny
rule, so the launcher replaces Flatpak's
`--call=org.freedesktop.portal.*=*` (`launcher/src/run/proxy.rs`
`portal_call_rules`) with an allowlist:

* `--call=org.freedesktop.portal.*=<interface>.*` for every interface of the
  portal API except `org.freedesktop.portal.DynamicLauncher`, on any object
  path. These are xdg-desktop-portal 1.22's `org.freedesktop.portal.*`
  interfaces, which include the document portal's, and the Flatpak portal's
  `Flatpak.UpdateMonitor`. `org.freedesktop.DBus.Properties`,
  `.Introspectable` and `.Peer` are allowed too. So version discovery
  (`Properties.Get`/`GetAll`, also of `DynamicLauncher`'s `version`),
  introspection, `Request` and `Session` objects keep working.
* The same rule for every portal interface that the host's xdg-desktop-portal
  installs and the fixed list does not have (`host_portal_interfaces`). The
  launcher reads `org.freedesktop.portal.<X>.xml` in
  `$XDG_DATA_DIRS/dbus-1/interfaces` and
  `/run/current-system/sw/share/dbus-1/interfaces`. It takes valid interface
  names only and never `DynamicLauncher`. It also never takes
  `org.freedesktop.portal.Flatpak`, whose file flatpak installs next to the
  portal's and whose `Spawn` has its own rule below.

  The portal's version comes from the user's system, not from flatnix's
  nixpkgs. Without this rule, an interface of a newer portal would get
  `AccessDenied` while its `version` property says it exists. Upstream's next
  release adds `org.freedesktop.portal.experimental.Credential`, for example.
  A file planted in one of those directories only allows calls on an interface
  name, which reach nothing the portal does not implement. The flake check
  `portal-interfaces` fails when nixpkgs' portal has an interface the fixed
  list misses.
* `--call=<name>=*` for the other services of the namespace. These are
  `org.freedesktop.portal.Documents`, `.IBus`, `.Fcitx` and `.Tracker`.
  xdg-desktop-portal does not own them, and they export interfaces outside the
  portal API.
* For the Flatpak portal, `--call=org.freedesktop.portal.Flatpak=*` if the
  app's Spawn access (`options.spawn`) is `sandbox` or `all`. Otherwise only
  `--call=org.freedesktop.portal.Flatpak=org.freedesktop.portal.Flatpak.CreateUpdateMonitor`
  (below).

A call to `org.freedesktop.portal.Desktop` on the `DynamicLauncher`
interface, or without an interface, matches no rule. The proxy answers
`org.freedesktop.DBus.Error.AccessDenied`. Another service that appears
under `org.freedesktop.portal.*` later gets the portal interfaces only.
The broadcast rule is Flatpak's. With `options.dynamicLauncher` the call rule
is Flatpak's too (`org.freedesktop.portal.*=*`). The report marks every app
that opts in with a `NOTE`. While the `flatpak` shim is off it is a `CHECK`.

xdg-dbus-proxy lets every call through to a name the app may `talk` to
(or `own`). It checks a call to a unique name against the rules of every
name that connection owns. So without the option, the launcher does two more
things (`proxy.rs` `portal_grant_policy`, `PORTAL_SERVICE_NAMES`):

* It lowers a session-bus `talk` or `own` grant to `see` if its name covers a
  name of xdg-desktop-portal's connection. These are
  `org.freedesktop.portal.Desktop` and `org.freedesktop.background.Monitor`,
  exactly or as `NAME.*`, such as `org.freedesktop.portal.*` or
  `org.freedesktop.*`. This applies whoever wrote the grant (Flathub metadata,
  `apps.<name>.permissions`, an override file), with a warning on stderr at
  every launch. The portal rules above still allow every other portal interface
  on those names. So the app loses only `DynamicLauncher` and `talk` to the
  background monitor. For a wildcard it also loses `talk` to the other names it
  covers, which then need their own grant. No app in the Flathub database
  snapshot in `db/` has such a grant. To keep the grant as written, set
  `apps.<name>.dynamicLauncher = true`.
* It refuses to start an app whose ID covers one of those names through its
  implicit `--own=<appId>.*`, such as `org.freedesktop.portal.Desktop`. The
  exit status is 126, and the message names the option.

[+] **No app owns a portal's or the accessibility bus's name, and the
launcher checks their answers.** The launcher asks
`org.freedesktop.portal.Documents` for the mount point it binds at
`/run/flatpak/doc`. It asks `org.a11y.Bus` for the bus address its
accessibility proxy connects to. xdg-desktop-portal calls the backends under
`org.freedesktop.impl.portal.*`. Whoever owns those names answers.

So a session-bus `own` grant of a name in `org.freedesktop.portal.*`,
`org.freedesktop.impl.portal.*` or `org.a11y.Bus`, or of a wildcard over one,
is refused in every layer. An app ID whose implicit `--own=<appId>.*` covers
one is refused too (`refusedOwnNames` in `lib/data/shared-lists.json`).
Flatpak allows both.

An app with the whole session bus can still take a name that is free, so the
answers are checked too (`portal.rs`). The mount point must be
`$XDG_RUNTIME_DIR/doc`, a FUSE mount whose root belongs to the user.
Otherwise the app gets no document portal, with a warning. The address must be
a single `unix:path=` address of a socket directly in
`$XDG_RUNTIME_DIR/at-spi`, where at-spi-bus-launcher puts it. Otherwise there
is no accessibility bus. `AT_SPI_BUS_ADDRESS` from the caller's environment is
used as given.

[+] **Grants of names that share a desktop shell's connection are
narrowed.** Some desktop shells serve several well-known names on one
session-bus connection, both their own names (§5.3) and ordinary services.
xdg-dbus-proxy applies talk rights per connection. So flatnix narrows grants
of such services to the named service's object paths and interfaces
(`launcher/src/run/proxy.rs` `SHARED_CONNECTIONS`,
`shared_connection_policy`, `shared_connection_rules`).

The launcher lowers a session-bus `talk` or `own` grant to `see` if its name
covers one of these services (exactly or as `NAME.*`). Once per service it
adds `--call=<service>=*@<path>` and `--broadcast=<service>=*@<path>` for each
of the service's own object paths (`/x/*` means `/x` and below). Every
interface on those objects stays reachable, introspection and properties
included, and their signals still arrive. The rest of the connection answers
`AccessDenied`. The table comes from the processes' sources. "No paths" means
`see` only.

| process (version read) | shell names (left as written) | narrowed services and their object paths |
|---|---|---|
| gnome-shell 51.1, mutter 51.1 in-process | `org.gnome.Shell`, `org.gnome.Mutter.RemoteDesktop` | `org.gnome.Mutter.IdleMonitor`: `/org/gnome/Mutter/IdleMonitor/*`<br>`org.gnome.Mutter.DisplayConfig`: `/org/gnome/Mutter/DisplayConfig`<br>`org.gnome.Mutter.ScreenCast`: `/org/gnome/Mutter/ScreenCast/*`<br>`org.gtk.Notifications`: `/org/gtk/Notifications`<br>`org.gnome.keyring.SystemPrompter`: `/org/gnome/keyring/Prompter/*`<br>`org.gtk.MountOperationHandler`: `/org/gtk/MountOperationHandler`<br>no paths: `org.gnome.Mutter.InputCapture`, `.InputMapping`, `.ServiceChannel`, `.DebugControl`, `.Devkit`, `.X11`, `org.freedesktop.a11y.Manager` |
| kwin_wayland 6.8.4, KScreenLocker and kglobalacceld 6.8.4 in-process | `org.kde.KWin`, `org.kde.kwin` | `org.freedesktop.ScreenSaver`: `/ScreenSaver`, `/org/freedesktop/ScreenSaver`<br>`org.kde.screensaver`: `/ScreenSaver`<br>`org.kde.kglobalaccel`: `/kglobalaccel`, `/component/*`<br>`org.kde.keyboard`: `/Layouts`<br>no paths: `org.kde.kappmenuview`, `org.kde.touchpad`, `org.freedesktop.a11y.Manager` |
| plasmashell 6.8.4 | `org.kde.plasmashell` | `org.freedesktop.Notifications`: `/org/freedesktop/Notifications`<br>`org.kde.JobViewServer`, `org.kde.kuiserver`: `/JobViewServer`, `/org/kde/notificationmanager/jobs/*`<br>`org.kde.klipper`: `/klipper`<br>`com.canonical.Unity` (the task manager applet of plasma-desktop 6.8.4, on the default panel): `/Unity`<br>no paths: `org.kde.kappmenuview`, `org.freedesktop.impl.portal.desktop.plasmanotify` |
| cinnamon 6.8.4, muffin 6.8.6 in-process (internal screensaver and notification daemon on by default) | `org.Cinnamon`, `org.cinnamon.Muffin.RemoteDesktop` | `org.cinnamon.ScreenSaver`: `/org/cinnamon/ScreenSaver`<br>`org.cinnamon.Screenshot`: `/org/cinnamon/Screenshot`<br>`org.cinnamon.Muffin.IdleMonitor`: `/org/cinnamon/Muffin/IdleMonitor/*`<br>`org.cinnamon.Muffin.DisplayConfig`: `/org/cinnamon/Muffin/DisplayConfig`<br>`org.cinnamon.Muffin.ScreenCast`: `/org/cinnamon/Muffin/ScreenCast/*`<br>`org.freedesktop.Notifications`, `org.gtk.MountOperationHandler`, `org.gnome.keyring.SystemPrompter`: as above<br>`org.gnome.Magnifier`: `/org/gnome/Magnifier/*`<br>no paths: `org.cinnamon.Muffin.Debug`, `org.gnome.Caribou.Keyboard`, `org.gnome.Panel` |
| nautilus, nemo and thunar (main branches, December 2026, `g_bus_own_name` on the application's session connection) | None here. Their own names (`org.gnome.Nautilus`, `org.Nemo`, `org.xfce.Thunar`, `org.xfce.FileManager`) are host-escape names (§5.3). A file manager sandboxed under its own ID owns them as under Flatpak. | `org.freedesktop.FileManager1`: `/org/freedesktop/FileManager1`. Their file operations, `Execute` and `Launch` are on other paths: `/org/gnome/Nautilus/FileOperations2`, `/org/Nemo`, `/org/xfce/FileManager`. |
| dolphin (main branch, December 2026, `KDBusService::Multiple`, `registerService` in `src/dbusinterface.cpp`) | None here. Its own name (`org.kde.dolphin`, `-<pid>`) is a host-escape name (§5.3). Dolphin sandboxed under its own ID owns it as under Flatpak. | `org.freedesktop.FileManager1`: `/org/freedesktop/FileManager1`. Its terminal panel's Konsole sessions (`runCommand`) are on `/Sessions/<n>`. |

* This applies whoever wrote the grant (Flathub metadata,
  `apps.<name>.permissions`, an override file), and on every desktop. The
  launcher does not ask which process owns a name, because the owner can
  change while the app runs. Where a standalone daemon owns the name, such as
  a notification daemon, the app still reaches that daemon's own objects.
  Clients of the service use those.
* A grant of a shell name, of a name below one or of a wildcard over one
  (`org.gnome.Shell`, `org.kde.KWin.NightLight`, `org.kde.*`) is left as
  written. It grants the whole connection, which §5.3 never takes from the
  Flathub database. The proxy merges the rules of every name of a connection.
  So this is also how to keep the whole connection for one app:
  `apps.<name>.permissions = [ "--talk-name=org.kde.plasmashell" ]`.
* A wildcard above a service (`org.freedesktop.*`, `org.gtk.*`) is lowered as
  a whole, with a warning on stderr at every launch. It loses `talk` to every
  other name it covers, which then needs its own grant. Narrowing a grant of
  the service itself, or of `<service>.*`, is logged with `FLATNIX_DEBUG=1`
  only.
* `own` of one of these names becomes `see` as well. The app cannot own the
  name. It only reaches the name's objects on the current owner.
* The implicit `--own=<appId>.*` is not narrowed. So an app ID is refused at
  launch (exit status 126) if its `<appId>.*` covers one of these services or
  shell names, or if it lies below a shell name. It does not matter who chose
  the ID. Examples are `org.gnome.Mutter.IdleMonitor`, `org.kde.klipper`,
  `org.gnome.Shell.Screenshot` and `org.cinnamon.Muffin`. No Flathub app ID is
  affected.
* The list is a denylist of known processes and cannot be complete. Another
  shell, or a plugin that registers a name in plasmashell or kwin, is not
  covered.

About 560 apps in the vendored database have at least one such grant after
§5.3's filter. None is a wildcard above a service. Clients of these services
call the service's own objects, so they keep working. An app only loses the rest
of the desktop process's connection.

| service | apps |
|---|---|
| `org.freedesktop.Notifications` | about 390 |
| `org.freedesktop.ScreenSaver` | about 115 |
| `org.freedesktop.FileManager1` | about 95 |
| `org.gnome.Mutter.IdleMonitor` (or `.IdleMonitor.*`) | about 30 |
| `com.canonical.Unity` | about 15 |
| `org.gnome.keyring.SystemPrompter`, `org.kde.kglobalaccel`, `org.cinnamon.ScreenSaver` | about 10 each |
| `org.gtk.Notifications`, `org.kde.JobViewServer`, `org.gnome.Mutter.DisplayConfig`, `org.gtk.MountOperationHandler`, `org.kde.kuiserver`, `org.kde.klipper`, `org.gnome.Mutter.ScreenCast`, `org.kde.keyboard` | 5 or fewer each |

The `proxy.rs` unit tests for this are:

* `shared_connection_grants_reach_only_their_service` checks every service, by
  the granted and by the unique name, against calls on the connection's other
  objects.
* `shared_connection_table` checks for well-formed paths, none reaching those
  objects, and shell names in `lib/data/escape-bus-names.json`.
* `shared_connection_grants_keep_their_signals`,
  `shared_connection_explicit_and_unrelated_grants_unchanged`,
  `shared_connection_wildcards_lowered` and
  `app_id_covering_a_shared_connection_is_refused`.

`vm-sockets` ("session bus: names on a desktop shell's connection reach only
their objects") runs the launcher's proxy against a host process that owns
such names on one connection.

[+] **Spawn is closed at the proxy for `spawn = none`.** The Flatpak
portal's `Spawn` and `SpawnSignal` run flatpak-portal's Spawn handler and
then `flatnix-spawn` on the host. `flatnix-spawn` refuses every request of an
app with `options.spawn = "none"` (absent means `none`, spawn.md §5.1). So the
launcher keeps those calls from reaching the portal at all.

With `none`, the Flatpak interface is allowed only by the portal's own name
and only for `CreateUpdateMonitor`. The standard interfaces and
`Flatpak.UpdateMonitor` stay allowed through the interface rules. Reading the
`version` and `supports` properties, and the update monitor, keep working.
`Spawn` and `SpawnSignal` (with the interface, without it, or on another
object path) get `org.freedesktop.DBus.Error.AccessDenied` from the proxy.

The two options combine. With `options.dynamicLauncher` and `none`, the rules
are the list above plus `--call=org.freedesktop.portal.Desktop=*`. With
`dynamicLauncher` and `sandbox` or `all` they are Flatpak's
`org.freedesktop.portal.*=*`. The value comes from `PortalAccess::of_profile`,
which reads `spawn::record::Access::of_profile`. That function also fills the
instance record, so the proxy and `flatnix-spawn` always agree.

As for DynamicLauncher, a session-bus `talk` or `own` grant that covers
`org.freedesktop.portal.Flatpak` is lowered to `see` with a warning. The
warning names `apps.<name>.spawn = "sandbox" or "all"` as the way to keep the
grant. An app ID that covers it through its implicit `--own=<appId>.*` is
refused (exit 126, the message names `options.spawn`). A grant or app ID that
covers both portals (`org.freedesktop.portal.*`) needs both options. The
warning and the error name every option that is off.

Apps with the whole session bus (`--socket=session-bus`) have no proxy. They
reach every service on the bus, DynamicLauncher and Spawn included, whatever
the options say. For Spawn, `flatnix-spawn`'s own access check still applies.
That grant already reaches the host's session services. flatnix never takes
it from the Flathub database, only from `apps.<name>.permissions` (§5.3).

The a11y bus and the system bus do not carry the portal. Sub-sandboxes (Spawn
with `SANDBOX`) have no bus. Relaunches (Spawn without `SANDBOX`) get the
caller's profile, and so its rules. The `proxy.rs` unit tests model
xdg-dbus-proxy 0.1.9's matching
(`flatpak_proxy_client_get_max_policy_and_matched`, `filter_matches`) for
these grants, by either name and by the unique name.

### 6.8 Wayland

If the `wayland` socket is allowed and the compositor advertises
`wp_security_context_manager_v1`, the launcher does what Flatpak does:

1. It creates the listening socket
   `$XDG_RUNTIME_DIR/.flatpak/wl/wayland-XXXXXX`.
2. It calls `create_listener(listen_fd, close_fd=<sync write end>)`,
   `set_sandbox_engine("org.flatpak")`, `set_app_id(appId)`,
   `set_instance_id(id)` and `commit`.
3. It binds the socket at `/run/flatpak/<WAYLAND_DISPLAY name>` and adds the
   runtime member.

This is done in-process (Rust `wayland-client`), without a helper binary.
`profile.tools.waylandSecurityContext` is `"builtin"`. The sandbox engine name
is `org.flatpak`, not `org.flatnix`, so that compositors apply their Flatpak
policy.

If the global is missing, the raw compositor socket is bound read-only, as in
Flatpak. Unlike Flatpak, `auto` then warns once per launch when the compositor
offers privileged globals, and names them. It reads them from the registry it
already read for the bind attempt (`PRIVILEGED_GLOBALS`, protocol names only,
[security-tradeoffs.md 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
`options.waylandSecurityContext = "require"` turns the fallback into an
error. If the compositor offers the global but setting up the context fails,
`auto` gives the app no Wayland socket, as Flatpak does. [+] The launcher then
warns with the reason, and the failed-start advice names it.

sway offers the protocol and reports `sandbox_engine`, `sandbox_app_id` and
`sandbox_instance_id` for each window. weston and cage do not have it, so the
fallback is used there. cage offers privileged globals, so `auto` warns.
`vm-wayland` checks sway and cage.

### 6.9 X11

This is an exact port. `--tmpfs /tmp/.X11-unix` is always there. A local
display is bound read-only. `$XAUTHORITY` is filtered to entries with family
Local or Wild that match the hostname and display number. `~/.Xauthority` is
used when it is unset. When it is set but empty, there is no file, as in
libXau's `XauFileName`. The result is written to a memfd and bound with
`--ro-bind-data` at `/run/flatpak/Xauthority`, and `XAUTHORITY` is set to that
path. TCP displays need `shared=network` and are only warned about.

[+] Before that, the X11 policy (§5.3 item 5) is applied to the launch
context once more, after runtime and Flatpak overrides. So no override grants
X11 against it. Under `wayland-preferred` an app with `wayland` (also a
conditional grant) only has `fallback-x11`. It gets X11 exactly when
`$WAYLAND_DISPLAY` names no socket (Flatpak's `has-wayland`).
`FLATNIX_DEBUG=1` logs
`x11: policy=<mode> has-wayland=<b> allowed=<b> live-wayland=<sockets>`.
Sometimes X11 came from `fallback-x11` although a `wayland-N` socket in
`$XDG_RUNTIME_DIR` accepts a connection. The launch environment then did not
name the session's socket. The launcher keeps X11 and warns under
`wayland-preferred` (`run/fallback_x11.rs`, docs/security-tradeoffs.md §2.1).

[+] **Landlock IPC scoping** (docs/wayland-only.md §3). The supervising
launcher creates a Landlock ruleset with the ABI 6 scopes
`LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET` and `LANDLOCK_SCOPE_SIGNAL`, and no
filesystem or network access rights. Its child sets `no_new_privs` and calls
`landlock_restrict_self` right before it execs `bwrap` (§6.12). A ruleset that
handles no access rights does not affect `bwrap`'s mounts, `pivot_root` and
user namespaces. The domain holds `bwrap`, the app and its children. The
launcher and the D-Bus proxy are outside.

Inside, `connect` (and unconnected `sendto`) to an abstract unix socket that
was not created in the same domain fails with `EPERM`. So does any signal to a
process outside it. The host can still connect in and signal in. An app with
`shared=network` therefore loses the host's abstract sockets, including the X
server's `@/tmp/.X11-unix/X<n>`. There is one exception. When X11 is allowed
at launch, `DISPLAY` is a local display and the network is shared, only the
signal scope is used. libxcb falls back from the abstract to the path socket
only on `ENOENT`/`ECONNREFUSED`.

`options.landlock` has three values:

* `auto` goes without it on ABI < 6, when Landlock is not enabled or with a
  setuid `bwrap`. Upstream Landlock has ABI 6 from Linux 6.12 on. There the
  reason is a warning that names the cause from the probe's errno. On older
  kernels it is a debug log line. A setuid `bwrap` always warns.
* `require` exits with 126 instead, and the error names the same cause.
* `off` turns it off.

Under `options.x11 = "deny"` with `shared=network`, `auto` acts as `require`,
because only the abstract-socket scope keeps such an app off the X server. An
X11 policy other than `flatpak` can withhold X11 from an app with
`shared=network` while `DISPLAY` is a local display. If no abstract-socket
scope applies then (Landlock off or unavailable), the launcher warns on stderr
that the X server's abstract socket stays reachable. Dry runs print the
decision as `"landlock": {"abi", "scoped"}`.

### 6.10 Document portal, a11y, session helper, systemd scope

**Documents.** The launcher calls
`org.freedesktop.portal.Documents.GetMountPoint`. On success it adds
`--bind <mp>/by-app/<appId> /run/flatpak/doc` and the `doc` member. On
ServiceUnknown it skips this with a warning, where Flatpak logs a debug
message. Without xdg-desktop-portal the app can neither open nor receive host
files, and this is the only portal check standalone Home Manager users get.

For `AS_NEEDED_BY_APP` exports (FileChooser) the document portal does its own
permission check. It asks the *installed Flatpak* of that app ID
(`flatpak info --file-access`, metadata fallback), not the flatnix profile.
Without such a Flatpak, the `flatpak` shim answers from the profile. If a
Flathub copy with broader filesystem access is installed, the portal may return
a raw host path that the flatnix sandbox cannot open. It can never grant more
than the flatnix profile mounts. With `--file-forwarding`, a file argument
between `@@` markers is exported through `Documents.Add` (a port of
`forward_file`) unless it is already visible in the sandbox.

**a11y.** The address comes from `AT_SPI_BUS_ADDRESS`, else
`org.a11y.Bus.GetAddress`. It is proxied as in Flatpak, with the same fixed
rules. There is one difference. Flatpak skips the a11y proxy when it cannot
connect to a session bus, even if `AT_SPI_BUS_ADDRESS` is set. flatnix still
proxies that address, with the same filter.

**systemd.**
`StartTransientUnit("app-flatnix-<appId>-<id>.scope", PIDs=[self])` is called
before the proxy starts, so the proxy lands in the same cgroup. Failure is not
fatal. There are two differences from Flatpak. The scope name uses the
launcher name `flatnix`, by systemd's XDG naming convention. And the step is
skipped when `/proc/self/cgroup` already ends in `.service`. Moving a
service's main pid would break systemd user units and `SystemdService=` D-Bus
activation.

An app with `apps.<name>.limits` always gets the scope, inside a `.service`
too, because the scope carries the limits. If it cannot be made, the launch is
refused.

### 6.11 Hardening beyond Flatpak (all [+])

**Flatpak override files** (`flatpak override`, Flatseal). The launcher reads
`overrides/global` and `overrides/<appId>` of the system
(`$FLATPAK_SYSTEM_DIR`, /var/lib/flatpak) and user (`$FLATPAK_USER_DIR`,
`$XDG_DATA_HOME/flatpak`) installation. It merges them in Flatpak's order over
the profile and keeps only what the result narrows. These are removed shares,
sockets, devices and features, lowered or hidden filesystems, lowered bus
policies and hidden USB devices. A grant in an override file never widens a
flatnix sandbox, because an app with home access could write the file. Each
applied restriction is reported on stderr.

* Conditional permissions are compared by what they can evaluate to, not by
  their spelling. The result keeps only conditions that both the profile and
  the override have, and an unconditional grant can become conditional. So
  `devices=!all;if:all:true;` over `if:all:!has-input-device` leaves `all`
  off. Flatpak applies grants and would turn it on.
* The `x11` that `fallback-x11` allows is narrowed as well. Removing
  `fallback-x11` from `x11;fallback-x11;` does not leave `x11` on under
  Wayland.
* The X11 policy is applied before the override files as well as after them.
  So the files narrow the context a launch would get without them. `!wayland`
  does not undo the `fallback-x11` the policy made of a runtime override's
  `x11`.

Grants in the files are named but not applied. `Context::ignored_grants`, the
inverse of `restrict_to`, lists what the merged files add over the context
before the restrictions:

* permissions where Flatpak's `adds_permissions` says so, with the conditions
  they add
* filesystems with a higher mode than the launch keeps for them, counting
  `host` for `home` and `~/` paths and `home` for `~/` paths
* persistent directories, bus names with a higher policy, USB queries, generic
  policy values, `[X-DConf]` keys, and environment variables set or unset

A launch prints them in one warning, at most ten and then a count. It says
flatnix applies only the restrictions and points to
`apps.<name>.permissions`. It does not tell the user to copy them, because an
app may have written them. Names from the files are escaped for the terminal
(every character but a space for which `g_unichar_isgraph` is false) and cut at
100 characters. Environment and `[X-DConf]` values are left out
(security-tradeoffs.md 4.6).

**A broken override file aborts the launch** (exit 125, naming the file and
the line). Otherwise a restriction in it (`shared=!network;`) would be lost
silently. A file is broken in these cases:

* GLib's keyfile parser would reject it. Examples are a line that is not a
  comment, group header or `key=value`, and a key before the first group. An
  invalid group or key name counts too, and so does an `Encoding` other than
  UTF-8 in the first group.
* It holds a value that `flatpak_context_load_metadata` rejects. That is an
  invalid D-Bus name, permission syntax, filesystem characters or USB query. It
  can also be a list GLib cannot interpret, such as one with an unknown `\x`
  escape.
* It is not UTF-8.
* It exists but cannot be read (a directory, no read permission).

Flatpak also aborts `flatpak run` on the first two. It treats a file it
cannot read as absent, and flatnix does not.

**Unknown names do not stop the launch.** A newer Flatpak may have written the
file. Like Flatpak, flatnix skips a group, key, permission, bus policy or
filesystem that it does not know, and a condition that it does not know is never
met. It prints a warning with the file and the line, and suggests the valid name
if one is close. Otherwise a misspelled restriction (`shared=!netwrk;`) would
leave the permission on without notice.

* A file gets at most ten such warnings and then a count. They are escaped and
  cut like the grants above.
* A key that is close to no valid one is named without its value, which can be
  a secret from the wrong group.
* Groups that Flatpak knows but does not read from override files, such as
  `[Accessibility Bus Policy]`, give no warning. To give an app a name on that
  bus, set `--a11y-own-name=` in `apps.<name>.permissions`.

The runtime override files of `options.runtimeOverrides` are parsed the same
way, with the same warnings, and a broken one aborts the launch too. Unlike
Flatpak's override files, they can grant
([profile-schema.md](profile-schema.md#runtime-overrides)).

*Trade-off: unreadable override files stop the launch.* An unreadable file may
hold the only restriction the user made (`!network`). Starting without it would
widen the sandbox without notice. The catch is that a file can stop the launch
that the user cannot fix without `flatpak override --reset` or root. An example
is an unreadable system override under `/var/lib/flatpak/overrides`. This
affects only users who have Flatpak override files for the app ID or globally.
A missing file or directory is fine. An `overrides` directory that exists but
cannot be searched counts as unreadable, since flatnix cannot tell whether a
file is in it.

There is no switch. Fix the file (Flatpak reports the same parse errors) or
remove it (`flatpak override [--user] --reset <appId>`). Keep override files
readable by the users who run the app. `flatpak override` creates them
world-readable under the usual umask 022. Check a new restriction with
`flatnix-run --show-permissions <appId>` (§6.16). The tests are in
`launcher/tests/run_info_cli.rs`
(`malformed_flatpak_override_fails_closed`) and `launcher/src/overrides.rs`
(`keyfile_syntax_like_glib`, `unknown_names_are_reported`).

**Smaller points:**

* `--remount-ro /` is the last mount operation (`options.readOnlyRoot`,
  default true). Flatpak leaves the root tmpfs writable. `$HOME` becomes
  `--tmpfs`, see §6.3.
* The environment is an allowlist instead of a denylist (§6.6).
* `/nix/store` holds only the closure.
* `command` must resolve into `storeClosure`. Otherwise the launcher refuses,
  except in probe builds when `FLATNIX_PROBE` is used.

**`extraBinds` validation.** These rules apply everywhere:

* No destination at or under `/.flatpak-info`, `/proc`, `/run/flatpak`,
  `/run/host` or `/nix`. Only a store path can be bound read-only at its own
  place.
* The destination is not `/`, `/run`, `/run/user`, `/run/user/<uid>`,
  `/run/user/<uid>/flatpak-info` or `/var` itself. Places below `/run` and
  `/var` are fine, such as `/run/media` and `/var/lib/x`.
* No destination with a part named `.flatpak`, `.flatpak-helper`,
  `.dbus-proxy`, `.flatnix` or `..`. At build time this holds for the source
  too.
* `dev` mode only for `/dev/*`.
* Paths are canonicalised first (`//`, `/./`). `/var/run` becomes `/run`, and
  `/run/user/<n>` becomes `$XDG_RUNTIME_DIR`.

`tests/fixtures/bind-destinations.json` lists destinations of both kinds. The
tests of the builder and of the launcher read it.

The modules and the Nix library (`wrapPackage`, `mkWrapFn` overrides) refuse
more at evaluation time:

* `at-spi`, `doc`, `app` and `wayland-*` under `$XDG_RUNTIME_DIR`
* `/run/systemd`, `/nix/var` (the daemon socket), `/tmp/.X11-unix`,
  `/run/dbus`, `/run/flatpak` and `/proc`, each with every directory above it.
  So a source `/tmp` or `/nix` is refused, whatever the destination.
* `~/.var`

That check is lexical. So the launcher repeats it at launch on the source's
realpath, where a symbolic link or an absolute spelling of `$HOME` cannot hide
it. If the source does not exist yet, it goes through the links of its
existing ancestors. At launch these sources are refused
(`launcher/src/run/mod.rs`, `secret_bind_source`):

* `.flatpak`, `.flatpak-helper`, `.dbus-proxy`, `.flatnix`, `bus`, `systemd`,
  `at-spi`, `doc`, `app` and `wayland-*` of `$XDG_RUNTIME_DIR`, and anything
  under them. Also the runtime directory itself and anything above it.
* anything at, under or above `/run/dbus`, `/run/systemd`, `/run/flatpak`,
  `/proc`, `/nix/var` and `/tmp/.X11-unix`
* `~/.var/app`, `~/.var` and above. If `$HOME` is not your home directory in
  the user database, the same paths below that one too.

**Read-only binds with links into the store.** This is about `extraBinds` (and
cli `binds`, except below `/etc`, cli-sandbox.md §5.5) whose symlinks lead into
the store
(`launcher/src/run/storelinks.rs`). A NixOS `environment.etc` directory is a
real directory of links to `/etc/static/...`. Neither `/etc/static` nor the
store paths behind it exist in the sandbox, so a plain bind would show dangling
links. When such a directory holds a link that resolves into the store, it is
re-created on a read-only tmpfs at `dest` instead. That link becomes a link to
its realpath, whose store path is bound read-only with its closure (§6.4's host
closure lookup). Other entries are bound, and other links recreated, as on the
host. This goes to depth 3 for subdirectories with such links. Above 256 mounts
or 4096 entries the plain bind is kept, with a warning. A bound path that
resolves into the store itself keeps its plain bind and gets that store path's
closure. So the store paths a file names resolve too.

Links are followed only through the store. Outside it they are followed only
through directories owned by root that group and others cannot write, and
symlinks owned by root. A directory a user process can change, such as
anything in the home, is never walked. So no app chooses the store paths bound
into another sandbox.

Store paths of the host's Nix profiles, of the system and of its /etc tree
(`/etc/static`) are never bound. Neither is a store path whose closure holds
one. A NixOS unit or D-Bus configuration names the system's package set, for
example. A link to such a path stays as on the host. A bound path that
resolves into it keeps its plain bind without a closure. Either is reported
with a warning. An entry that cannot be listed is bound as it is, and entries
are bound with `--ro-bind-try`. `rw` and `dev` binds are unchanged.

### 6.12 Processes, signals, exit status and the terminal

`flatpak run` execs `bwrap` in the foreground, without `--die-with-parent` or
`--new-session`. Seccomp blocks `TIOCSTI`/`TIOCLINUX` instead. Since 1.18.4 it
first moves itself into a new process group, so that `kill(0, sig)` from the
sandbox cannot reach processes outside it
([CVE-2026-97029](https://github.com/flatpak/flatpak/security/advisories/GHSA-f3p8-vr7v-gxf2)).
A process that changes its group and then execs `bwrap` breaks what its caller
expects:

* `timeout`, a shell without job control or a terminal's ^C signal the
  caller's process group, which no longer contains the sandbox. The outer
  `bwrap` gets only signals sent to its own pid. It dies of them and forwards
  nothing. So the app keeps running in its pid namespace while the caller sees
  `bwrap`'s death. We saw apps outlive `timeout 25`. A later launch of a
  single-instance app such as Firefox then hands its arguments to the leftover
  instance over D-Bus and exits 0.
* A terminal program is no longer in the terminal's foreground group. Its
  first read of stdin stops it (SIGTTIN) and the caller hangs.

So flatnix-run keeps the caller's process group and supervises `bwrap`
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
   [+] Before the app has started nothing in the sandbox acts on a signal: its
   pid 1 ignores it. One that asks for the end then ends the sandbox at once,
   and the launcher dies of the same signal.
   SIGKILL cannot be forwarded and leaves the app running, like SIGKILL to
   `flatpak run`'s `bwrap`.
3. **Outliving `bwrap`.** A signal kills the outer `bwrap`, but the app may
   handle it (or ignore ^C). The launcher is a child subreaper
   (`PR_SET_CHILD_SUBREAPER`), so the sandbox's pid 1 is reparented to it. It
   returns only when that has exited. So for the caller "the launcher exited"
   always means "the sandbox exited", except after SIGKILL. It waits only for
   members of the sandbox's process group (`bwrap` and that pid 1), not for
   children it inherited from its caller across exec. An ignored SIGCHLD would
   make the kernel discard their status, so it is reset in the launcher and
   restored for `bwrap`. Sandbox processes that double-fork stay inside the pid
   namespace and die with its pid 1. [+] A signal can also kill the outer
   `bwrap` before that pid 1 has started the app. The pid 1 would then start it
   all the same or wait for ever, so the launcher ends it.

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
   the sandbox does not leave the launcher stopped. If a ^C has ended `bwrap`
   and the app goes on, nothing reports its stop. The launcher then looks at the
   app five times a second and stops when it finds it stopped, for whatever
   reason. If the launcher's group has the terminal and no ^Z came through it,
   the app wants the terminal and gets it. Without a terminal the launcher never
   stops, because no shell would continue it. In `app | cat`, ^Z typed
   while the app has the terminal does not reach `cat`. A second ^Z stops it.
5. **Exit status.** This is `bwrap`'s exit status (the app's code, or 128+N if
   the app died of signal N). If `bwrap` itself was killed, it is the exit code
   of the reparented sandbox pid 1, which `bwrap` would have reported. If that
   is unavailable, the launcher dies of the same signal without a core dump.
   The caller then sees the same wait status as with an exec.
6. **Landlock** (§6.9). The child's last steps before `execve(bwrap)` are
   `PR_SET_NO_NEW_PRIVS` and `landlock_restrict_self` with the ruleset the
   launcher created. A failure is reported over the same pipe and the launch
   fails (exit 126). The launcher itself stays outside the domain, so it can
   still forward signals into the sandbox. Kernel-generated signals (SIGCHLD
   to the launcher, terminal signals) are not scoped. Inside, `kill(0, sig)`
   still reaches the sandbox's own group.
7. **Descriptors.** `bwrap`'s exec is reported over a CLOEXEC pipe. An
   `execve` failure is still exit 126. After the exec the launcher closes
   every fd it passed to `bwrap`. So the D-Bus proxy, whose sync fd the
   sandbox holds, exits with the sandbox and not with the launcher. The
   launcher keeps the locks on the instance's and the app's `.ref` (§6.1).
8. **D-Bus proxy.** [+] The launcher keeps a pidfd of the proxy's `bwrap`,
   taken when the proxy starts (§6.7). It polls it together with a signalfd of
   the signals it waits for. When the proxy's `bwrap` exits and the sandbox is
   still running a second later, the launcher checks the proxy's sockets. The
   second covers a sandbox that is exiting anyway, which closes the proxy's
   sync pipe a moment before it can be reaped. The check is a non-blocking
   connect, so a stopped or hung proxy cannot stall the supervisor.

   If no socket accepts a connection, the launcher writes a warning to stderr
   and to the journal and removes those sockets. The journal's
   `SYSLOG_IDENTIFIER` is the supervising program: `flatnix-run`, or
   `flatnix-spawn` for a relaunch through Spawn (§9.1). The field
   `FLATNIX_APP_ID` has the app ID.

   A socket that still accepts, or has a full backlog, means that only the
   proxy's `bwrap` was killed and the proxy still serves. Then nothing is
   reported. The watch ends there, because no pidfd of the surviving proxy is
   held. If that proxy dies later, nothing reports it and its sockets stay
   until the user removes them.

   In both cases the sandbox keeps running (§6.7), and the exit status is
   still the app's. Without `pidfd_open` (Linux before 5.3) nothing is
   watched, as in Flatpak.

The systemd scope (§6.10) is created before the fork and contains the
launcher, the proxy and the sandbox. The proxy ignores the termination signals
of a scope stop and exits with the sandbox (§6.7). Under `timeout`, SIGTERM
reaches the app and `timeout` returns 124. For TUI apps run
`timeout --foreground` or a shell with job control, as for any program.

`vm-process` (tests/vm/process.nix) covers this. It also kills the proxy of a
running app. The app and the launcher must keep running, and no bus may answer
in the sandbox. The warning must reach stderr and the journal, and the stale
sockets must be gone. It starts 20 instances at once and 20 in a row. No proxy,
proxy socket, instance record or instance directory may be left behind, and no
normal exit may be reported as a dead proxy.

### 6.13 Host theming (`options.hostTheming`) [+]

Flatpak apps get the host's dark-mode preference, accent colour and fonts
through the Settings portal, but no theme files. GTK themes come from
`org.gtk.Gtk3theme.*` extensions. The user's `~/.config/gtk-4.0/gtk.css` or
`~/.themes` need a `--filesystem` grant. flatnix has no extensions. So with
`options.hostTheming` the launcher shows the host's own theming read-only. The
module option is `security.flatnix.hostTheming` (default `true`, per app
`apps.<name>.hostTheming`). This is more permissive than Flatpak. With `false`
the sandbox is the same as without the feature. Nothing is cached, and
everything is read at each launch.

**Themes** (step K, one read-only bind each, see *Mounting* below):

* Entries of `/run/current-system/sw` and of the user's profiles, the same two
  as for icon themes (§6.4). These are `share/themes/<name>` (GTK),
  `share/color-schemes/<name>.colors` (KDE Frameworks) and
  `share/<key>/<name>` for each directory named like a key of the selected Qt
  plugins (below, case ignored). A style that searches `$XDG_DATA_DIRS/<key>`
  finds its themes there. As with profile icon themes, only entries whose
  realpath is a directory (file) of one package are mounted, one by one, not
  ones the profile merged. The profile is never walked further, so its package
  list is not exposed.
* The same of `$XDG_DATA_HOME`, `~/.themes` and `~/.icons` (the classic place
  of cursor themes and `default/index.theme`). They are taken entry by entry,
  and each is resolved on the host.

GTK 3 and 4 search `$XDG_DATA_HOME/themes`, `~/.themes` and then
`$XDG_DATA_DIRS/themes`. Inside the sandbox the first two are the app's own.
So the host's directories are reached through `XDG_DATA_DIRS` (§6.6), in the
host's order. libXcursor and libwayland-cursor do not search `XDG_DATA_DIRS`,
so `XCURSOR_PATH` is set for them. GTK ≥ 3.24.50 and GTK 4 use
`cursor-shape-v1` where the compositor offers it.

**Toolkit configuration.** This comes after the exports and `user-dirs.dirs`,
so that `~/.var/app/<id>` is in place. These directories are shown at the
app's `$XDG_CONFIG_HOME/<name>`:

* `$XDG_CONFIG_HOME/gtk-3.0` and `gtk-4.0`. GTK reads `gtk.css` only from
  `$XDG_CONFIG_HOME`, and `settings.ini` from there first.
* every `$XDG_CONFIG_HOME/<name>` whose name is, case ignored, a key in the
  metadata of a Qt plugin chosen for the app (below)

Only the chosen plugins' keys name directories, never a variable's value
alone. An app without Qt, or a key no chosen plugin has, brings in no
directory. The launcher knows no plugin by name. Any plugin that keeps its
settings in a directory named after itself is covered.

How a directory is mounted depends on what it is:

* If it resolves into the store (Home Manager linking the whole directory), it
  is one `--ro-bind` of that store directory.
* If it is a real directory, it is `--tmpfs <dest>`, one `--ro-bind` per entry
  from its realpath, then `--remount-ro <dest>`. Home Manager's per-file links,
  two hops through `home-manager-files`, become a bind of the final store file.
  The intermediate tree is never mounted. Real subdirectories that contain
  links are re-created the same way (depth ≤ 3, at most 256 mounts).
  `bookmarks` and `servers` (GTK's file chooser state) and anything but regular
  files and directories are left out.

The app's own directory of that name is hidden while host theming is on, and
is never modified. When it is missing, the launcher creates it empty, without
following symlinks, like `flatpak_ensure_data_dir`. `bwrap` needs a mount
point. That empty directory is the only write on the host. Flatpak's
`--filesystem=xdg-config/gtk-4.0:ro` grant causes the same one. A directory
that an `xdg-config/<name>[/…]` grant already brings in is left to the grant.
KDE Frameworks also read `kdeglobals` from `XDG_CONFIG_DIRS`. So it is mounted
at `/run/host/user-config/kdeglobals` instead and needs no mount point in the
app's directory.

A plugin's configuration may name files by absolute path, such as a colour
scheme. The launcher rewrites such paths in the top-level files of a plugin's
directory (at most 64, each at most 1 MiB, INI syntax). It looks at every
value, takes a comma-separated list item by item and leaves comments alone.

* A path below the host's `$XDG_CONFIG_HOME/<name>` becomes the same file
  below the app's `$XDG_CONFIG_HOME/<name>`.
* A path that resolves to a regular file in the store becomes its realpath,
  whose store path is bound with its closure.

The rewritten file is placed with `--ro-bind-data` over the bound one. Other
paths are left as they are and do not resolve inside. That includes
directories. It also includes the files below, because their closures would
list the host's packages and its configuration, which can hold secrets:

* files of the host's Nix profiles (every generation link in
  `/nix/var/nix/profiles`, `…/per-user/<user>` and
  `$XDG_STATE_HOME/nix/profiles`, `/etc/profiles/per-user/<user>`,
  `~/.nix-profile`, any store path with a profile manifest)
* files of the running and booted system (`/run/current-system`, its `sw`,
  `/run/booted-system`)
* files of `/etc/static`

**Qt plugins.** Qt chooses its platform theme by `QT_QPA_PLATFORMTHEME`. It
chooses its style by `QT_STYLE_OVERRIDE` or by the platform theme, which reads
the style from its configuration. Both variables are passed through (§6.6).
The launcher collects the keys of the host's values of the two variables, in
lower case, as Qt compares them. The app's own `[Environment]` (layer 1 from
its metadata, or the user's options) only narrows them. A variable it sets
keeps the host's keys it names too, and one it unsets keeps none. A key only
the app names selects nothing.

The launcher looks for plugins in
`lib/qt-*/plugins/{platformthemes,styles}` of the system profile,
`/etc/profiles/per-user/<user>` and `~/.nix-profile`. Each must resolve into
the store. It also looks in the entries of its own `QT_PLUGIN_PATH` that
resolve into the store. A plugin counts only if its realpath is a regular file
in a store path other than a profile's own, because the profile is never
bound. Its keys, kind and Qt major/minor version are read from its metadata.
For Qt 6 that is the `qt-project!` ELF note, for Qt 5.15 the `QTMETADATA !`
block. Both are a 4-byte header and a CBOR map, with the IID at key 2 and
`Keys` in the map at key 4. The qtbase store paths it was linked against are
read from its strings (RUNPATH).

For each key and Qt major the first plugin found is used if both of these
hold:

* The app's closure has a `qtbase-<version>` of that major, of one version and
  one build per output. So the app decides between Qt 5 and Qt 6, not the
  host, and the qtbase the app runs is known.
* The plugin's metadata names that minor version, and every qtbase it was
  linked against has that version. One of them is the very store path in the
  app's closure. A rebuild of the same version with other patches is another
  store path.

Otherwise it is skipped with a debug line and Qt falls back to its default, as
for a missing plugin. The match is exact because theme plugins use Qt's
private API, which has no compatibility promise across versions. The other
plugins of the same package and major, such as a platform theme's own style
plugin, come along.

A platform theme can apply a style from its configuration. The launcher finds
it without knowing the configuration format. When a platform-theme plugin is
used, it looks at every value in the top-level files of the plugin's
`$XDG_CONFIG_HOME/<key>` directories and in `kdeglobals`. A value that is the
key of a style plugin found on the host selects that style as well, and the
choice is made again.

Each used plugin's store path and its closure are bound read-only in step A
(§6.4 host closures: index or `nix-store -qR`). A plugin whose closure is
unknown is not used. The plugin file is linked at
`/run/host/qt-plugins/<major>/<kind>/<file>`. That directory is appended to
`QT_PLUGIN_PATH`, so the app's own plugins, which its Qt wrapper prepends,
come first. Without a platform theme a Qt 6 app in the sandbox picks
`xdgdesktopportal` itself, because it detects `/.flatpak-info`. Since Qt 6.5
that follows the Settings portal's `color-scheme`.

**Link policy.** A symlink, or the directory itself, is followed only into
the store or below the realpath of `$XDG_DATA_HOME/themes`, `~/.themes`,
`$XDG_DATA_HOME/icons` or `~/.icons`. A configuration directory itself may
also lead below `$XDG_CONFIG_HOME`, and its entries may lead within the
directory. Anything else is refused with a warning. Examples are
`~/.themes/x -> ~/.ssh` or a dotfile manager's
`~/.config/gtk-4.0 -> ~/dotfiles/gtk-4.0`. Hidden entries are skipped. Theme
directories in the home are bound whole once resolved, so links inside them
may dangle.

**Mounting.** A source in the store is bound by path (`--ro-bind`), because
the store is immutable. Every other source is in a directory of the user's
that an app may be allowed to write. `~/.themes:create` is a Flathub
permission, for example. `bwrap` resolves a path again when it mounts. In
between, an app could swap a checked entry for a symlink to any host path,
such as the runtime directory with the session bus socket.

So such a source is opened when it is checked, component by component and
without following any symlink. It must be a directory or a regular file
(`fstat`). It is bound with `--ro-bind-fd`. `bwrap` then compares what it
mounted with the open file. A source in, below or above `$XDG_RUNTIME_DIR` (as given
and its realpath) is never mounted. At most 512 such fds are used per launch.
Configuration files are read the same way (no symlink followed, `O_NONBLOCK`,
regular files of at most 1 MiB only). So a file swapped for a FIFO cannot block
the launcher.

**Security.** All of it is read-only and never writable store content. What
becomes readable is theme data and toolkit settings. A GTK 3 theme's or the
user's `settings.ini` can name GTK modules (`gtk-modules`), but only by paths
that exist inside the sandbox. The launcher opens sources outside the store
when it checks them and hands `bwrap` the file descriptor. It compares the
mounts before the app runs (§6.3). So an app cannot swap them in between. Only
store paths go by name.

Qt plugins are code that runs inside the app's sandbox. Only plugins that the
user's own configuration put into a Nix profile or the host's
`QT_PLUGIN_PATH` are used. They come only from the store, never from a
writable directory, and only for the keys the host selects. Their store paths
become visible under `/nix/store` in the sandbox. This shows which theme
plugins the user installed, not the profile's package list. `vm-theming`
(tests/vm/theming.nix) and `vm-theming-qt` (tests/vm/theming-qt.nix) cover
this.

### 6.14 FHS mode (`launcher/src/run/fhs.rs`)

When the profile's `fhs.rootfs` is set, step A emits these after the store
binds, instead of the `/bin/sh` and `/usr/bin/env` symlinks:

| nixpkgs FHS `bwrap` | flatnix FHS mode |
|---|---|
| `--bind /nix /nix` | only the closure (I5 unchanged) |
| each top-level entry of the root except `etc`: `--ro-bind` or `--symlink` | The same for `usr`, `bin`, `sbin`, `lib`, `lib32`, `lib64`, `libexec`, `opt`. Other entries (`nix-support`, …) are not mounted. |
| `rootfs/etc/*` except `fonts`, `ssl` | The same, as `--symlink <root>/etc/<name> /etc/<name>`, except the names flatnix synthesises. Those keep flatnix's content or stay absent: `passwd`, `group`, `nsswitch.conf`, `machine-id`, `hosts`, `resolv.conf`, `host.conf`, `gai.conf`, `localtime`, `timezone`, `zoneinfo`, `os-release`, `fonts`, `ssl`, `pki`, `pkcs11`, `ca-certificates`, `asound.conf`, `alsa`, `ld.so.conf`, `ld.so.cache`. |
| host `/etc` at `/.host-etc`, links for `static`, `nix`, `shadow`, `sudoers`, `pam.d`, `profiles`, … | none: no host `/etc` beyond the synthesised set (§6.3 B) |
| every other host top-level directory `--bind` (`/home`, `/mnt`, …) | none: the profile's filesystems decide |
| `--dev-bind /dev /dev`, `--proc /proc` | flatnix's `/dev` per `devices`, its `/proc` |
| `--tmpfs /etc` + `container-init` writing `/etc/ld.so.conf`, running `ldconfig` | `--ro-bind-data /etc/ld.so.conf` (`fhs.ldSoConf`), `--size 16777216 --tmpfs /run/flatnix/fhs`, `--symlink /run/flatnix/fhs/ld.so.cache /etc/ld.so.cache`. The tmpfs is a separate mount, so it stays writable after `--remount-ro /`. The init script runs `ldconfig`. |
| `--tmpfs <glibc>/etc`, `ld.so.conf`/`ld.so.cache` links, `--ro-bind <glibc>/etc/rpc`, `--remount-ro <glibc>/etc` (64- and 32-bit glibc) | The same for each `fhs.glibcEtc` entry, which must be `<closure path>/etc`. Also in a Spawn relaunch with a caller-supplied `/usr` (docs/spawn.md §5.3), where the links lead to that container's `/etc`. These are links and never copies, so the glibc reads whatever `/etc/ld.so.cache` the running container has. They are the only mounts onto store subpaths. They are read-only and show nothing from the host. The VM invariant checker allows exactly these. |
| the package's `extraBwrapArgs` (any, e.g. a zone database bind onto `/usr/share/zoneinfo`) | Never applied (§5.10). Step B binds the host zone database at `/etc/zoneinfo` (the root's `/etc/profile` sets `TZDIR=/etc/zoneinfo`) and links `/etc/localtime` → `zoneinfo/<TZ>`. `/etc` is read-only, and nothing is mounted onto the root's `/usr`. A program that reads the host database from `/usr/share/zoneinfo` needs `apps.<name>.extraBinds`. |
| `--tmpfs /tmp` (privateTmp), `--chdir`, `--die-with-parent`, `--unshare-*` | flatnix's per-app `/tmp`, namespaces and cwd rules |
| the bubblewrap script itself, at its store path | Not in the closure. `--symlink <init> <script>` for each `fhs.launcherInits` entry, so a program that execs a launcher by its path (a `wrapProgram` wrapper's `bin/.<name>-wrapped`) runs the launcher's init. The link target is already in the closure. The link path is refused if it lies in the closure. Nothing else is exposed, but the sandbox's `/nix/store` lists the script's name (the package's own) as that link. |
| X11 socket guessing | flatnix's X11 handling (§6.9) |

`fhs.rootfs`, `fhs.init`, every `fhs.glibcEtc` root and every
`fhs.launcherInits` value must be in the store closure, and no
`fhs.launcherInits` key may be. Otherwise the launch is refused.

A Spawn relaunch with a caller-supplied `/usr` (docs/spawn.md §5.3) gets the
`glibcEtc` links but not the `launcherInits` links. That sandbox runs the
caller's runtime, such as a game under pressure-vessel, and not the package's
launchers. An init there would run against the wrong root. A program in it
that execs a launcher by its path fails with status 127.

The root's `/etc/profile`, sourced by the launcher's `/init`, extends `PATH`,
`XDG_DATA_DIRS` and the other search paths on top of flatnix's values (§6.6).
Read-only root, `$HOME` handling, the instance, proxy, Wayland, X11 and
seccomp are unchanged.

Steam's root prints `ln: failed to create symbolic link '/etc/localtime':
Read-only file system`. This is harmless. It comes from nixpkgs' own
`/etc/profile` addition `ln -sf /usr/share/zoneinfo/$tz /etc/localtime` (for
pressure-vessel outside Flatpak), which fails on the read-only `/etc`.
`/etc/localtime` already names the host zone, and pressure-vessel in Flatpak
mode leaves the time zone to the (relaunch) sandbox.

`vm-fhs-env` covers this section. It checks a 32-bit program without RPATH
found through the cache, and SIGSYS without multiarch. It also runs nixpkgs'
`steam-run`, and two launchers of one root that each run their own `runScript`.

### 6.15 The `flatpak` shim (`launcher/src/shim.rs`, `modules/flatpak-shim.nix`)

xdg-desktop-portal writes command lines that other programs run later.
`rewrite_commandline()` (`src/xdp-app-info-flatpak.c`) turns an app's command
line into `flatpak run [--command=<argv0>] <appId> [argv1…]`. It does this for
two kinds of entry:

* the Background portal's autostart entry
  (`$XDG_CONFIG_HOME/autostart/<appId>.desktop`, plus
  `X-XDP-Autostart`/`X-Flatpak`)
* DynamicLauncher entries
  (`$XDG_DATA_HOME/xdg-desktop-portal/applications/<appId>.<x>.desktop`). Only
  apps with `options.dynamicLauncher` reach that portal (§6.7).

Whoever runs the entry resolves the word `flatpak` through `PATH`. That is the
session, `systemd-xdg-autostart-generator` or the portal itself
(`DynamicLauncher.Launch`, with its own `PATH`). The generator does it at
generation time with the user manager's `PATH` and writes the absolute path
into the unit.

The modules install `flatpak-shim` as `bin/flatpak` (a compiled wrapper
adding `--flatnix-config=<store file> --`) with `meta.priority = -10`, so it
wins over a real flatpak in the same profile. On NixOS it is in the system
profile, and its package is also the first of `environment.profiles`
(`mkBefore`). So in the `PATH` of all three it comes before the users'
profiles, where `users.users.*.packages`, Home Manager or `nix profile` may
have a `flatpak`. The user manager's `PATH` comes from
`/etc/pam/environment` and `environment.d`. Standalone Home Manager adds the
shim to `home.packages`. Activation warns when the user manager's `PATH` does
not find it first, because the lines would then reach that `flatpak`, unbound.
The modules do not change `services.flatpak.package`, so Flatpak's own units and
exports keep their absolute `flatpak` path.

The shim decides like this for each invocation (argv without argv[0]):

1. Leading `-v`/`--verbose`/`--ostree-verbose`, then the subcommand. For
   `run`, as in `flatpak_builtin_run`, the first argument not starting
   with `-` is the ref `APP[/ARCH[/BRANCH]]`. Everything after it is the
   app's. A ref whose ID is not a valid app ID (`xdp_is_valid_app_id`), or
   with more than three parts, is not a flatnix app.
2. Lookup in the indexes the configuration names, in order: the calling
   user's section (`getpwuid(getuid())`), then `apps`. An index whose realpath
   is not in the store is ignored with a warning, and such a profile is
   refused (exit 125). `null` (launcher entries for the ID whose sandboxes
   differ, §5.1.2), a profile of another app ID or a cli profile give 125 too.
   Nothing in a writable directory is read, and `$XDG_DATA_DIRS` is not
   searched. An app with `xdg-data` access could otherwise plant a profile that
   grants itself anything. An ID that no index has is looked up among the apps
   that a launcher fetches (below).
3. A real Flatpak installation may also have the ID of a flatnix app
   (`$FLATPAK_USER_DIR`/`$XDG_DATA_HOME/flatpak`, `$FLATPAK_SYSTEM_DIR`/
   `/var/lib/flatpak`, `installations.d`). Then the call goes to the real
   flatpak, if there is one. `flatpak run <id>` is the real app's. Its exports
   call it, and flatnix's entries call flatnix-run. Otherwise the shim checks,
   in this order:
   * the options
     ([Background apps, autostart and launchers](desktop-integration.md#background-apps-autostart-and-launchers)).
     Anything not honoured exactly exits 125, because ignoring `--sandbox` or
     `--nofilesystem=` would widen the sandbox. So does `--file-forwarding`
     (see below).
   * the launching entry (below).

   Then it runs `exec flatnix-run --profile <realpath> -- <cmd> <args…>`.
   `<cmd>` is the `--command` value, a program name or an absolute path
   without `.` or `..`. flatnix-run's acceptance rule then requires it in
   the closure (profile-schema.md §2). Without `--command` it is
   `command.default` when there are arguments. With neither, flatnix-run runs
   `command.default`.
4. Anything else: `exec` the real flatpak with the argv unchanged. That is the
   configured one, else the first `flatpak` in `PATH`, then
   `/run/current-system/sw/bin`, `/usr/local/bin`, `/usr/bin`, `/bin`, that is
   not a flatnix shim (a package with `share/flatnix-shim/config.json`).
   Without one, `ps` and `kill` are answered from the instance directories
   (§6.1), only for instances whose `info` has `[Instance] flatnix-version`.
   `kill` sends SIGKILL to `child-pid` only if
   `/proc/<pid>/root/.flatpak-info` names that instance and app. So a forged
   instance directory cannot name another process. The rest exits 127.
   `hostFlatpak = "yield"` (standalone Home Manager's default) hands
   everything to a real flatpak if one exists.

**The index** is flatnix's app index (`modules/app-index.nix`, also read by
flatnix-migrate). It is built from the installed packages'
`share/flatnix/<appId>.profile.json`. NixOS writes `/etc/flatnix/apps.json`
with `apps` (`environment.systemPackages`) and `users.<name>`
(`users.users.<name>.packages` plus Home Manager's `home.packages`).
Standalone Home Manager indexes the packages before the shim inside the
`home.packages` `apply`, to avoid a self-reference, and puts
`/etc/flatnix/apps.json` second.

**Apps that a launcher fetches** at their first start (deferred-apps in recipe
mode) are not in the index, because their wrapper is not part of the
configuration. flatnix-migrate, the `flatnix` command and the shim
(`launcher/src/deferred.rs`) find them through a second list with the same
sections, `/etc/flatnix/deferred-apps.json` (standalone Home Manager has its own).
It is a separate file because the readers of the index refuse unknown fields.
Each entry of the list has:

* `name`: the name the launcher gives the app (`passthru.deferred.name`)
* `package`: `name` and `pname` of the app, or `null`
* `program`: `passthru.deferred.exe`, or `null`
* `sandbox`: the store path of the app's wrapper before the launcher adds the
  recipe to it, or `null`. Launchers with the same value start the same sandbox.
* `appId`: the ID that evaluation expects, from `apps.<name>.appId` or the alias
  table, or `null`
* `recipe`: the store path of `passthru.deferredFlatnixRecipe`

`launch.nix` in the recipe evaluates to the derivation that the launcher builds at
each start. The readers run `nix-instantiate --eval` on it, which builds and
fetches nothing and writes nothing to the store. It reads two things: the output
path, which holds the file `app-id` once the app has started, and
`wrapperOutputs`, the outputs of the wrapper with the profile. Only the system's
Nix configuration in `/etc/nix` counts, because another one can name a library
that Nix loads. `NIX_CONFIG`, `NIX_CONF_DIR`, `NIX_PATH` and the user's `nix.conf`
have no effect. All paths have to be in the store. A list that is broken or
outside the store is ignored with a warning, and a recipe that Nix refuses hides
no other app.

The first section that has an app decides, as in the index, also while the app
has not started there. A deferred app of the system then does not run in the place
of the user's own. Entries belong to one app if they have the same app ID, the real
one or the expected one. An entry that expects none goes by the name of its
package. If the two packages have different names, nothing says that they are one
app until both have started. An `appId` for the app settles it. Two launchers in one section that start the same sandbox are one app,
and it counts as started once one of them has. With different sandboxes none of
them is chosen, whichever has started: the state is `unknown`, and `flatpak run`
and `flatnix info` exit 125.

The `flatnix` command and the shim ask Nix only when a list has entries and the
index does not have the app. `flatnix list` always asks. An installed app of the
index comes first. The shim answers for an app of the list like this:

| Command | Before the first start | After it |
|---|---|---|
| `flatpak run` | goes to the real flatpak, or exits 127. It says to start the app once if the list has the app ID | starts the app with the profile of its wrapper |
| `flatpak info` | the same as `run` | answers from that profile |
| `flatpak list` | leaves the app out | lists it |
| `flatpak ps`, `flatpak kill` | use the running instances, not the lists | the same |

Before the first start there is nothing to run. A program that reads that an app
is installed goes on to run it, so the shim says so only while the wrapper is in
the store. `flatpak run` also never starts the download, because a portal's line
at login is no request for it. After the first start the wrapper is an ordinary
one. The autostart entry that the app asked the Background portal for then starts
it, by the same rules as for an installed app. After an update or a garbage
collection the wrapper is missing again until the launcher has made it.

**One app ID belongs to one installed package per list**, as in a Flatpak
installation. The lists are `apps` and each `users.<name>` section of the
NixOS index, and standalone Home Manager's `home.packages`. The index build
fails when the own profiles (`<appId>.profile.json`) of two packages of one
list name one app ID. The message names the packages by derivation name and
`lib.getName`, the `apps.<name>` key. It gives an `apps.<name>.appId` line for
each package but one. That line has the ID with the package name appended,
less a leading copy of the ID's last component. For `firefox-esr` next to
`org.mozilla.firefox` it is `org.mozilla.firefox.esr`. Packages with one
package name get the advice to install one under another `pname` instead.

`system-path` (`environment.extraSetup`) and Home Manager's `home-path`
(`home.extraProfileCommands`) refer to the index. So this message comes before
their own collisions on the two packages' files. IDs that the configuration
sets (`apps.<name>.appId`, a `wrapPackage` `appId`) are checked at evaluation
too (`modules/findings.nix` `explicitAppIdClashes`, an assertion in both modules
with the same text). That check does not count local-only launcher packages
and `userLaunchers`, which take another app's identity. It also skips IDs
whose `apps.<appId>.enable` is false.

Launcher entries' profiles (`<appId>@<desktop ID>`, §5.1.2) never conflict
with the app's own profile. Packages left unsandboxed ship no profile. CLI
sandbox profiles are skipped. The system's and a user's list may each hold one
package of an app ID, like a system and a per-user installation in Flatpak.
The report's `CHECK: one app ID for several packages` spans all lists and
lists the IDs without a Flathub match. Readers of the index refuse an app ID
recorded as `null`.

**Security.** The shim runs with the caller's rights and only chooses between
flatnix-run with a store profile and the real flatpak. An app that can write
`~/.config/autostart` can already run any host command there. As an extra
safeguard, the shim takes from a portal-written line only what the entry it
belongs to says. It does not matter which launcher runs the line or how that
launcher splits it into words.

* It refuses `--file-forwarding` for flatnix apps (125). No portal writes it.
  DynamicLauncher rejects it in the app's `Exec`, and Background never adds
  it. flatnix's own desktop entries call flatnix-run directly.
* It binds the invocation to the desktop entry the process was started from,
  if it can tell. It recognises two signals:
  * GLib's `GIO_LAUNCHED_DESKTOP_FILE` (the portal's `Launch`, `gio launch`,
    GLib-based shells), whatever `GIO_LAUNCHED_DESKTOP_FILE_PID` says. The
    portal keeps `Terminal=true` in an entry, and the line then runs in the
    terminal's child. flatnix-run unsets both variables in its sandboxes.
  * A systemd-xdg-autostart-generator unit (`app-<id>@autostart.service` in
    `/proc/self/cgroup`). `<id>.desktop` is read from `$XDG_CONFIG_HOME`, then
    `$XDG_CONFIG_DIRS`, `autostart/`, in the generator's order.

  If that entry has `X-Flatpak` or `X-XDP-Autostart` (the portals write both),
  the invocation must be `flatpak run` of that app, else 125. This is decided
  before anything else. It applies when the requested app is not a flatnix app,
  for other subcommands and with `hostFlatpak = "yield"` too. An entry that
  cannot be read, or whose keys name two apps, is refused. An entry can be gone
  because it was removed while its terminal stayed open. Then only lines of the
  form below (`run --command=`) are refused. Entries without either key (the
  user's own, a terminal's) bind nothing.
* It reads entries exactly as GLib does (`KeyFile::parse_strict`, checked
  against `g_key_file_load_from_data` with random files). Only GLib's ASCII
  whitespace (` \t\n\f\r`) is stripped. A group header is `[name]` followed by
  nothing but blanks. A file GLib would not load is refused, so no other
  parser decides which app an entry names. An entry with a key that only looks
  like `X-Flatpak`/`X-XDP-Autostart` (another group, a locale, other case,
  Unicode spaces) is refused.
* Without a binding entry (no signal, or entries that name no app), it checks
  the line itself if it has the portals' form. That form is `run` and then a
  word starting with `--command=`. `rewrite_commandline` writes exactly that
  for every app command line with words. We examined the parsers of GLib, rofi,
  Quickshell, Noctalia, fuzzel, KIO and `sh`. All keep that word at the start
  of the second argument, however they split the rest.

  Such a line runs only if it is the line of an entry the portals wrote for
  the requested app Y. That entry is `<config home>/autostart/Y.desktop` (the
  one the generator would use) or
  `<data home>/xdg-desktop-portal/applications/Y.*.desktop` (the portal's own
  directory), and its `X-Flatpak` or `X-XDP-Autostart` is Y. The file name
  alone does not bind.

  The entry's `Exec` is split like `g_shell_parse_argv` (`gshell.rs`, the
  inverse of the portal's `g_shell_quote`). It must be `flatpak run`, options
  and Y without field codes. The invocation must have these words exactly,
  then the app's words. A whole-word field code (the portal writes `'%u'`)
  matches nothing, one empty word (GLib) or itself (a launcher that keeps
  quoted codes). A code inside a word is empty or kept. Lines of other forms
  pass, because no portal writes them.

  So the check does not depend on the launcher (Quickshell, rofi launching
  from a key file without a variable, dex). Words that are not the line of an
  entry of the app they name are refused. The catch is that a user's own
  `flatpak run --command=X Y` from a shell has the same form and is refused
  (125, with a hint). Use `flatpak run --user --command=X Y` instead, or
  `--system`. Both are ignored for a flatnix app. A launcher without a signal
  that fills a file, URI, name or icon into a field code is refused too, which
  is rare for these entries.

A line the shim runs for a flatnix app therefore gives it nothing that its
own `--command` (inside its closure) and arguments do not already give. If a
launcher parses an app's own line differently, the argv is different and is
refused. If it gives exactly the line of an entry another app's portal wrote,
it runs that line as that app wrote it, and nothing else.

In two cases the lines still reach the real flatpak without these checks:

* The shim is off next to a real Flatpak. That is the default with
  `services.flatpak.enable`, and there is a warning.
* Another `flatpak` comes first in the `PATH` of whoever runs the lines.
  Standalone Home Manager warns about this at activation.

These tests cover the shim: `cargo test` (`keyfile`, `gshell`, `shim::tests`,
`tests/shim_cli.rs`), `eval-flatpak-shim`, `flatpak-shim-index`,
`vm-background` and `vm-background-flatpak`. `vm-background` also tries lines
that name another app or carry `--file-forwarding` through both portals,
Unicode spaces in a launcher, and launchers without a signal.
`vm-background-flatpak` also has a `flatpak` in the user's profile.

### 6.16 Effective permissions (`--show-permissions`, `--file-access`)

`flatnix-run --show-permissions` prints the permissions a launch of the app
applies, in the format of `flatpak info --show-permissions`
(`flatpak_context_save_metadata` with flattening, `g_key_file_to_data`). They
are built in this order:

1. the profile's permissions (the Flathub entry or strict base merged with
   the Nix options at build time)
2. the runtime overrides when `options.runtimeOverrides` is on
3. the restrictions of Flatpak's override files
4. the X11 policy

It runs the same function as a launch (`run/mod.rs` `apply_overrides`). So a
broken override file fails here as it fails a launch, and the restrictions are
reported on stderr. A profile with `[X-DConf]` keys prints that group too. A
profile with `options.ephemeral` or `options.limits` gets a
`# Ephemeral: ...` or `# Resource limits: ...` comment after the permissions.
The grants of Flatpak's override files that were not applied (§6.11) follow as
keyfile comments, one `#   <grant>` line each, under `# Not applied: grants in
Flatpak override files (flatnix applies only their restrictions)`. The output
is still a keyfile. Without such grants or options it is exactly
`flatpak info --show-permissions`'s format.

`flatnix-run --file-access <path>` answers like
`flatpak info --file-access` with `hidden`, `read-only` or `read-write`. The
answer comes from the exports of those permissions (`export_context` in a dry
run, nothing created). The app's `~/.var/app/<appId>` is visible, and the
other directories Flatpak hides are hidden. flatnix's `extraBinds` count too.
A bind of a path to itself decides for what is below it. [+] So do the
previous data directories of an app Flathub renamed (`docs/updates.md` §3.2,
computed without moving anything), which a launch exposes read-write.
Flatpak's `--file-access` leaves them out, although its launches expose them
too. The read-only Nix store paths of the app and document-portal access are
not covered. Flatpak's answer does not cover the runtime either. CLI sandbox
profiles are refused, because what they see depends on the project directory.

The app is named either by `--profile <profile.json>` or by app ID. An app
ID is looked up as `flatnix/<appId>.profile.json` in `$XDG_DATA_DIRS`
(absolute entries) and `/run/current-system/sw/share`. The first hit must
resolve into the Nix store. Without one, the launcher entries' profiles for
the app (`flatnix/<appId>@<desktop ID>.profile.json`, §5.1.2) are taken from
the first directory that has any. This happens only if they all hold the same
sandbox (§5.1.2, rule 3), and with a warning. `$XDG_DATA_HOME` is not
searched, because every app with `xdg-data` can write there.

The NixOS module adds `/share/flatnix` to `environment.pathsToLink`. So the
profiles of wrappers in `environment.systemPackages` and
`users.users.<name>.packages` (also Home Manager's `useUserPackages`) are
linked into the system and per-user profiles. Standalone Home Manager links
all of `share` anyway. Those profiles are built with `ignoreCollisions`, but
one list cannot hold two packages with one app ID (§6.15). The system's and a
user's profile can each hold one. The first directory in `$XDG_DATA_DIRS`
wins, which in NixOS's usual order is the user's. Pass `--profile` to choose
the other. The wrapper's `exec` line names it.

## 7. Parity table: what is exact and what is different

| area | status | detail |
|---|---|---|
| namespaces (user+disable-userns, pid, ipc, net), no uts/cgroup, no new-session, no die-with-parent | exact (default) | `apps.<name>.network` gives an app with the network its own network namespace. |
| seccomp filter (16 variants) | exact (byte-identical on x86_64 and aarch64, checked in CI by `seccomp-flatpak-parity`) | i386-only apps are not pre-generated. There are 32 more flatnix-only variants without a Flatpak equivalent. 16 `userns` variants are for cli sandboxes with `allowUserNamespaces`. 16 `nsnomount` variants (namespaces and chroot, no mount syscalls) are for apps with `apps.<name>.allowUserNamespaces`. Both refuse netfilter configuration. |
| /.flatpak-info placement, instance dir, `.ref` locks, bwrapinfo.json, pid, run-environ, per-app tmp and xdg-run, GC | exact | numeric IDs shared with real Flatpak |
| D-Bus proxy (wrapper `bwrap`, rules, sync fd, sockets) | exact, except the portal call rule | The session bus's portal rule is an allow-list without `org.freedesktop.portal.DynamicLauncher` unless the app opts in (`options.dynamicLauncher`, §6.7). [+] The proxy ignores SIGHUP/SIGINT/SIGTERM and exits with the sandbox (§6.7). |
| sockets: x11, wayland (security context), pulseaudio, ssh-auth, pcsc, cups, gpg-agent, session-bus, system-bus, inherit-wayland-socket | exact | |
| X11 next to Wayland | stricter (default) | `x11 = "wayland-preferred"` rewrites `x11` to `fallback-x11` for apps with `wayland`. X11-only clients without Wayland window code keep X11, which is exact. `deny` removes X11. `flatpak` is exact (§5.3, §6.9). |
| abstract unix sockets and signals | stricter (Linux 6.12+) | Landlock scopes both to the sandbox. With `shared=network` the host's abstract sockets (X server, other sandboxes) are refused, except the X server's for apps granted X11 with the network. Two instances of a network app cannot reach each other's abstract sockets. Without Landlock this is exact, with a launch warning when an X11 policy withheld X11. Under `x11 = "deny"` a network app refuses to start instead (§6.9). |
| devices: dri (incl. nvidia nodes), input, usb, kvm, shm, all, and /dev/ntsync | exact | |
| filesystems/persist/xdg-* semantics, ~/.var/app, XDG_*_HOME, user-dirs.dirs | exact | plus the extra refusal of `.flatpak`/`.flatpak-helper`/`.dbus-proxy`/`.flatnix` paths. The launcher warns when a writable user directory is not shared because `user-dirs.dirs` does not name it, it does not exist or the launch refuses it. |
| `filesystems=host` / `host-root` | stricter | The guarded runtime directories above are masked with a tmpfs under `/run/host/root`. As in Flatpak, the raw `bus` and `wayland-*` sockets in the runtime dir stay reachable through `host-root`. The sandbox does not protect you from an app granted `host` or `host-root`. |
| proxy's `/.flatpak-info` | exact | `--perms 0600 --file` only (flatpak-run-dbus.c). The app's copy also gets `--ro-bind-data` (I3). |
| document portal by-app bind, file forwarding | exact | |
| process handling | different | The launcher stays as a supervisor in the caller's process group. It forwards signals to the sandbox's group, hands over the terminal foreground, waits for the sandbox's pid 1 and keeps the exit status (§6.12). Flatpak execs `bwrap` after `setpgid`. |
| systemd scope | different | The name is `app-flatnix-…`. It is skipped inside `.service` unless `apps.<name>.limits` is set. |
| `/usr` (runtime) and `/app` | different | The store closure is at its own paths, with `/bin/sh` and `/usr/bin/env` symlinks. There is no `/usr/bin`, `/lib` or `/app`. |
| `buildFHSEnv` packages | flatnix-only (FHS mode) | their FHS root inside the one sandbox, no host `/etc` or directories, their own `bwrap` options not applied (§5.10, §6.14) |
| `/etc` | different | a synthesised minimal set (§6.3 B) instead of the runtime's /etc |
| ld.so.conf / ld.so.cache, extensions, `[Extension …]` | omitted | not needed with Nix |
| GL extension | adapted | host `/run/opengl-driver` (+32) and its closure, always mounted |
| fonts, icons | adapted | Host NixOS fontconfig with user-font remap. Non-NixOS system fonts and font cache are at Flatpak's `/run/host/fonts*`, Nix profile fonts at `/run/host/profile-fonts/<n>`. Icon and font farms are resolved to `<pkg>/share/{icons,fonts}` dirs. |
| ALSA configuration | different | `/etc/alsa` files and the closures behind them (e.g. PipeWire's) are bound read-only, and only with sound access. That is `sockets=pulseaudio`, `devices=all`, a `host`/`xdg-run[/...]`/`/run/...` filesystem or any `extraBinds` (§6.4). Flatpak's runtimes always carry an ALSA configuration. An app without sound access could not reach a sound server or `/dev/snd` anyway, so only ALSA's own error message changes. |
| end-of-life apps, eol-rebase | exact (data migration), different (notices) | A renamed app gets the new ID once (§5.2). `~/.var/app/<old>` is moved and symlinked at launch as Flatpak does, except when the old ID is an installed Flatpak (§6.1). Flatpak prints EOL notices at install and update time. flatnix puts them in the report (`docs/updates.md` §3). |
| permission changes on update | different | no "Proceed?" prompt, because a declarative switch has no point at which to ask. Activation lists the sandboxes that widened or narrowed, `flatnix-permissions-diff` compares any two generations, and an optional evaluation-time baseline check covers the Flathub layer (`docs/updates.md` §2) |
| app ID matching | flatnix-only | Flathub IDs come from metainfo, desktop IDs and a curated alias table. Each needs a second signal of the package (program names, pname, homepage), and flatnix does not guess (§5.2). Broad grants need three signals or the user's `appId` (§5.2, *Confirmed IDs*). Flatpak binds an ID to the signed remote, and flatnix cannot. So a finite list of host-escape grants is never taken from the database (§5.3). `host` and some code-loading write grants stay applied. A package's own ID never takes over an installed Flatpak's (§5.2). |
| what a package exports to the host | stricter | Flatpak exports only desktop files, D-Bus services, icons, metainfo, MIME packages, search providers and KRunner plugins. flatnix also keeps a package's user units (all commands through the launcher, no `.wants` links). It drops shell scripts and plugins that host programs load (§5.4). What it exports goes through Flatpak's export rules (key allowlists, MIME rewriting, search providers off by default, KRunner filter), slightly stricter (§5.4.1). |
| Flatpak override files | restrictions only | Grants in them are ignored. A broken file aborts the launch as in Flatpak. An unreadable one does too, where Flatpak ignores it (§6.11). |
| `flatpak info --show-permissions`, `--file-access` | same output | `flatnix-run --show-permissions` / `--file-access`, with every override applied (§6.16) |
| icon themes from the user's Nix profiles | flatnix-only | They are mounted under `/run/host/profile-share`. The profiles' package list is not exposed (§6.4). |
| runtime `[Environment]` | omitted | layout-specific |
| app `[Environment]` values pointing at `/app`, `/usr`, `/run/host` | dropped | unless overridden |
| host environment | stricter | allowlist instead of a leak |
| `XDG_SESSION_TYPE` | different | It names the only display in the sandbox (`x11` or `wayland`) when there is exactly one. Flatpak passes the host's value, on which Chromium up to 156 picks a display it cannot reach (§6.6 step 6). |
| writable root | stricter | `--remount-ro /`, `$HOME` as a tmpfs |
| dconf defaults/locks (`[X-DConf]` effects) | exact with `options.dconf` (`dconf.enable`, off by default), not applied without it | Stricter: a `paths` key's user value applies only below the checked `migrate-path`. Values not in GVariant normal form are skipped (security-tradeoffs 4.17). |
| p11-kit forwarding | exact if flatpak-session-helper is available, else omitted | |
| `org.freedesktop.portal.Flatpak` Spawn with `SANDBOX` (sub-sandboxes, `flatpak-spawn --sandbox`) | supported for apps with `options.spawn` `sandbox`/`all`, when Spawn is available | The default is `none`, and zypak apps get at least `sandbox`. `spawn.available` means that `spawn.enable` is on (the default on NixOS and Home Manager) and has not given way to a system Flatpak (`docs/spawn.md` §2.4). Relaunches (Spawn without `SANDBOX`, including pressure-vessel's `usr-fd`) need `options.spawn = all` (`apps.<name>.spawn`, never derived from the app). See §9.1 and `docs/spawn.md`. |
| Background portal autostart, background monitor, dynamic-launcher portal | exact through the `flatpak` shim (§6.15) | The dynamic-launcher portal is only for apps that opt in (`options.dynamicLauncher`, §6.7). Next to a system Flatpak this needs `flatpakShim.enable = true`. Otherwise there is a warning, and the `flatpak run` lines reach the real Flatpak. DynamicLauncher entries have no `TryExec`, because flatnix has no `exports/bin`. Stricter: a line runs only for the app whose entry it is. Without a launcher signal it runs only if it is that entry's line. |
| Chromium/Electron inner sandbox | see §9.2 | Chromium- and Electron-based apps keep their internal sandbox through zypak and Spawn when Spawn is available (§9.2). Otherwise browsers are not wrapped and Electron apps get `ELECTRON_DISABLE_SANDBOX=1` (§8.3). The report says which, and why (§5.4). |
| theme extensions (`org.gtk.Gtk3theme.*`, Kvantum, qt5ct) | not available | Host theming replaces them. With it off, host `QT_STYLE_OVERRIDE`/`QT_QPA_PLATFORMTHEME` are passed as in Flatpak, but the plugins are only there if the app's closure has them. |
| host themes, toolkit configuration, Qt theme plugins | more permissive (`options.hostTheming`, default on) | Read-only: the host's GTK themes, KDE colour schemes, the selected Qt plugins' theme data, `~/.themes`, `~/.icons`, `gtk-3.0`/`gtk-4.0`/`kdeglobals` and the selected Qt configuration. Also the selected Qt plugins (same Qt version only) from the host profiles' store paths (§6.13). Off is the same as Flatpak, where they need a `--filesystem` grant or an extension. |
| `flatpak run --command` for a flatnix app | exact through the `flatpak` shim (§6.15) | The command must be in the app's closure. From a shell, put another option first (`--user`). `run --command=…` alone is the portals' form, which runs only as a portal-written line. |
| `flatpak run --file-forwarding` for a flatnix app | refused by the shim (125) | No portal writes it (§6.15). flatnix's own desktop entries forward files through flatnix-run. |
| `flatpak run --devel`, `--sandbox` (sub-sandbox) and context options from the command line | unsupported (refused by the shim, 125) | `--sandbox` works through Spawn, see above. The design for Spawn and sub-sandboxes is in §9 and `docs/spawn.md`. |

## 8. Open risks and verification items

1. dbus-broker and dbus-daemon may order duplicate session service names
   differently (the wrapped copy in `sw/` against a raw copy in
   `services.dbus.packages`). So `wrap` also applies to
   `services.dbus.packages` (`security.flatnix.wrapServicePackages`,
   default true). The VM tests check both implementations
   (`vm-dbus-precedence-broker`, `vm-dbus-precedence-dbus-daemon`).
2. The portal's systemd user environment must contain an `XDG_DATA_DIRS`
   that includes `/run/current-system/sw/share` and
   `/etc/profiles/per-user/$USER/share`, or `<appId>.desktop` lookups fail.
   This only affects names and icons, not security. The VM test asserts it.
3. In Chromium-family and Electron apps, Chromium's own sandbox cannot start
   ("No usable sandbox!"). There is no user namespace inside the sandbox
   (`--disable-userns`, seccomp clone rule) and no setuid helper (NoNewPrivs).
   Flathub uses zypak, which redirects it to `org.freedesktop.portal.Flatpak`
   Spawn sub-sandboxes. With Spawn enabled, flatnix does the same by default
   (§9.2, `vm-zypak`), which keeps Chromium's per-process isolation.

   This item describes the `chromiumSandbox = "disabled"` mode. Electron apps
   use it without Spawn, and browsers are then not wrapped. The builder detects
   these apps (`chromiumSandbox` in the manifest, `CHECK` in the report), so
   users are told at build time.

   For Electron, the builder adds the layer `nix-electron:<base|program>` =
   `--env=ELECTRON_DISABLE_SANDBOX=1` after nix-overrides, so
   `apps.<n>.environment` can unset it. It does so when the Flathub entry's
   `base` is `org.electronjs.Electron2.BaseApp`. It also does so when a program
   the group runs is Chromium's setuid-sandbox host and reads
   `ELECTRON_DISABLE_SANDBOX`. These are names the engine code reads, never
   package or helper names (spawn.md §6.5). The cost is that renderers lose
   Chromium's per-process isolation (namespaces and its seccomp-bpf layer). The
   outer `bwrap` sandbox is unchanged. `vm-electron` checks element-desktop and
   signal-desktop. `vm-electron-inner-sandbox` shows that without the variable
   they die at start.

   Chromium-family browsers (Chromium, ungoogled-chromium, Brave, Chrome,
   Edge, Vivaldi) have no environment switch and need `--no-sandbox` as an
   argument. The layer `nix-chromium:<base|program>` writes the profile field
   `command.extraArgs = ["--no-sandbox"]`. It applies with the Flathub `base`
   `org.chromium.Chromium.BaseApp`, or a setuid-sandbox host without Electron's
   switch. The launcher inserts the argument after the group's own programs
   only (profile-schema.md 2). `vm-electron` runs nixpkgs' chromium as well.
   `vm-electron-inner-sandbox` starts its wrapper script through `flatnix-run`
   as an argument of its interpreter. That is not a group program, so it gets
   no `--no-sandbox` and stops with Chromium's FATAL "SUID sandbox helper"
   error.

   A setuid helper alone (no host that the group runs) does not make a Chromium
   app. Host code in a shared library (Qt WebEngine, CEF) does not either. The
   report's `CHECK` for bundled `chrome-sandbox` files stays. The signals can
   be forged (§1). The manifest's `innerSandboxDisabled` and a `CHECK` on the
   report's group line say which apps run without Chromium's sandbox.
4. Heuristic ID matches (step 5) are not adopted (§5.2). Apps that only a
   heuristic would match get the strict profile under their own or a
   synthesised ID. `system.build.flatnixReport` marks them `CHECK`, so users
   can add an alias or an `appId` override.
5. Large closures (2000+ binds) cost about 50-100 ms of `bwrap` setup.
   `vm-sandbox` measured about 250 ms of startup for a 56-path group closure,
   proxy included.

   These times were measured on a NixOS desktop with `bwrap` 0.13.1 and a warm
   host-closure cache. They run from `flatnix-run` start to exec inside the
   sandbox. gnome-calculator, GIMP and LibreOffice (400-670 store mounts) take
   45-100 ms, against about 1 ms for a plain exec. About 11 ms of that is the
   launcher. It needs 1-2 ms for the closure and bind computation and waits
   about 5 ms for the D-Bus proxy to become ready. The rest is `bwrap`, with
   about 50 µs and 30 syscalls per bind mount, linear in the number of mounts.
   The host-closure graph (GPU driver, PipeWire for ALSA) is a third or more of
   the mounts.

   The first launch after boot takes 200-700 ms on such a host. The cache
   (`$XDG_RUNTIME_DIR/.flatnix/cache`) is empty and the icon farm is walked
   (about 190 ms for a large system profile). Without
   `/etc/flatnix/host.json`, `nix-store -qR` also runs for the host roots.
   `FLATNIX_DEBUG=1` prints millisecond timestamps for profiling.

   Two changes together cut the warm launch time by about 24 % in that
   measurement, mostly by pruning host closures. The ALSA configuration and its
   closure (PipeWire's ALSA plugin, about 200 store paths) are only bound for
   apps with sound access (§6.4, a difference from Flatpak, §7). Store roots
   skip the per-path `realpath()` once `/nix/store` itself is known not to be a
   symlink. `vm-wayland` logs the time to exec inside the sandbox for a small
   app closure.

## 9. Spawn, sub-sandboxes, zypak and FHS apps

This section summarises [`docs/spawn.md`](spawn.md), which has the full
design, the source analysis of the clients and the tests. Everything here is
implemented:

* Spawn sandbox mode and relaunch mode (§9.1), tested by `spawn-units`,
  `vm-spawn` and `vm-spawn-intercept`
* zypak (§9.2), tested by `vm-zypak` and `vm-zypak-off` (§8.3 describes the
  `disabled` mode)
* FHS mode and Steam (§9.3), tested offline by `vm-fhs-env` and
  `vm-steam-fhs`

### 9.1 Spawn

* **Bus name.** Upstream flatpak-portal keeps
  `org.freedesktop.portal.Flatpak`. Real Flatpak apps, zypak and
  pressure-vessel hard-code that name, and xdg-dbus-proxy cannot rename.
  flatnix sets the portal's `FLATPAK` to a store program (a compiled wrapper)
  that runs the launcher-crate binary `flatnix-spawn`. `flatnix-spawn` builds
  the sub-instance in-process for flatnix callers. For every other caller it
  `execv`s the real `flatpak` unchanged (spawn.md §2, §4.1). flatnix has no
  D-Bus service of its own (rejected alternatives: spawn.md §2.3).
* **Wiring.** By default flatnix runs flatpak-portal from `pkgs.flatpak` as
  `flatnix-flatpak-portal.service` with a D-Bus service file, for flatnix
  apps only. A Flatpak installation is not touched. The opt-in
  `spawn.interceptFlatpakPortal` (needs `services.flatpak.enable`) uses a
  drop-in on the system's `flatpak-portal.service` instead.

  With `services.flatpak.enable` and no choice, flatnix gives way. Only one
  service can own the bus name, and adding `services.flatpak.enable` to a
  working configuration must not break its build or activation. flatnix's
  service is then not installed and Spawn is off (`spawn.available = false`).
  A warning says what that affects and how to turn it on (spawn.md §2.2,
  §2.4). Standalone Home Manager does the same at activation when it finds a
  host Flatpak's portal.
* **Caller identity.** The portal looks up `/.flatpak-info` from the proxy pid
  (the I2 model). Then come `FLATNIX_INSTANCE_ID` from the caller instance's
  `run-environ`, the `.ref` lock, `info` and a flatnix per-instance record
  `$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`. Last is a pidfd check of
  the bwrapinfo child's `/.flatpak-info` (spawn.md §3).
* **Two modes.** *sandbox* (`SANDBOX` flag) is Flatpak's
  `flatpak_context_make_sandboxed` intersected with the caller's recorded
  permissions. It has no home, no app data, no bus and a narrowed seccomp
  variant. *relaunch* is the same app with the same profile. It can take
  `usr-fd`/`app-fd` with `/run/parent` for pressure-vessel. The per-profile
  permission is `options.spawn = none | sandbox | all`. The default is `none`,
  and zypak apps get at least `sandbox` (spawn.md §5.1).

Spawn adds these invariants (spawn.md §9.2):

| # | invariant |
|---|---|
| I9 | A sandbox-mode sub-instance is a subset of its caller's recorded permissions in every dimension. A relaunch never exceeds a fresh launch of the caller's profile. |
| I10 | No host-side flatnix component runs a program the caller names. The caller's argv runs only inside a sub-instance. |
| I11 | Caller data never reaches a host process's environment, an option position of a command line, or an unconfined host path lookup. |
| I12 | Spawn fails closed (exit 125/126, or the proxy's `AccessDenied` for `spawn = none`). It never falls back to broader permissions, to the real flatpak for a flatnix caller, or to no sandbox. |
| I13 | Non-flatnix callers reach the real `flatpak` with argv, envp and fds unchanged, or are refused. |
| I14 | A sub-instance never gets a bus, socket, device or filesystem its caller lacks, and has its own launcher-written `/.flatpak-info` (I1-I3 apply). |

### 9.2 Chromium and Electron: zypak

flatnix packages zypak (BSD-3-Clause, two patches). It starts Chromium-family
browsers and Electron apps through `flatnix-zypak-launch` (profile
`command.wrapper`). This hands the Chromium binary at the end of nixpkgs'
wrapper scripts to zypak (spawn.md §6.2). Chromium's sandboxed zygote runs in a
sandbox-mode sub-instance, and so does every renderer and sandboxed utility it
forks. Chromium's own seccomp-bpf layer is on top of Flatpak's there.
Processes Chromium starts unsandboxed (GPU, network service) stay in the
app's sandbox, as on the host.

The option `security.flatnix.chromiumSandbox.{browsers,electron}` is
`zypak | disabled | unsandboxed-app` (per app:
`apps.<name>.chromiumSandbox`). The default is `zypak` for both when Spawn is
enabled. Without Spawn, browsers get `unsandboxed-app` (build-time
passthrough, reason `chromium-own-sandbox`) and Electron gets `disabled`
(§8.3).

Firefox stays sandboxed. Its seccomp-bpf layer and file broker keep working
inside flatnix (spawn.md §6). Its user, network and IPC namespaces and its
`chroot` need the opt-in `apps.<name>.allowUserNamespaces` (I4, the
`nsnomount` filter). [Firefox-based browsers](apps.md#firefox-based-browsers)
weighs what that restores against what it costs.

**Chromium's process singleton** (`chrome/browser/process_singleton_posix.cc`,
Electron's `app.requestSingleInstanceLock()`) works as in Flatpak, with no
flatnix code. The browser writes three links into its profile directory. For
an Electron app that is `~/.var/app/<appId>/config/<name>/`. They are
`SingletonLock` (a symlink to `<hostname>-<pid>`), `SingletonCookie` and
`SingletonSocket` (a symlink to a socket in a directory under `$TMPDIR` or
`/tmp`). A second launch of the same app runs in its own sandbox and pid
namespace. But all instances of the app share the per-app `/tmp` (§7, as in
Flatpak). So it connects to the first instance's socket and hands its command
line over (`vm-electron`).

After a crash or SIGKILL the three links stay behind. The next start cannot
connect to the dead socket and then checks the lock. It removes the lock as
orphaned in two cases:

* The lock's pid is not a running process whose executable is named like
  Chromium's. `IsChromeProcess` compares the basename of `/proc/<pid>/exe`
  with `chrome::kBrowserProcessExecutableName`. That is `chrome` on Linux, also
  in Electron, so for an Electron app every such lock is orphaned.
* The pid is the starting process itself or one of its ancestors
  (`IsSameChromeInstance`).

In a sandbox the app usually has the same pid in every run, because `bwrap`'s
init is pid 1. So a stale lock usually names the starting process itself and
the second rule removes it. Flatpak has the same pid layout and the same
outcome. One case is different. A browser whose executable is named `chrome`
may find the lock's pid taken by another `chrome` process of its own sandbox.
It would then wait for it and kill it, as on the host.

In two cases a second instance can start on the same profile while the first
one runs. Both are as in Flatpak and limited to the app's own profile
directory:

* A first instance that is alive but hung still accepts the connection on its
  socket. After the timeout the second one unlinks the lock and tries to kill
  the lock's pid. In its own pid namespace pid 2 is itself
  (`IsSameChromeInstance`), so nothing is killed and it carries on as the
  primary instance.
* Chromium creates `SingletonLock` before its socket listens
  (`ProcessSingleton::Create`). A second launch in that window cannot connect.
  It finds a pid that is not named `chrome` (Electron) or is its own (pid 2),
  and removes the live lock. For Electron this happens on the host too.

`vm-electron` kills an instance with SIGKILL, checks that the lock stays
behind, and starts the app again.

### 9.3 FHS mode and Steam

`buildFHSEnv` packages (detected at evaluation time from
`passthru.fhsenv`/`passthru.args`) are wrapped in *FHS mode*. flatnix mounts
the package's FHS root itself in its single `bwrap`. The sandbox has a
closure-only store and flatnix's synthesised `/etc` with its own `ld.so.conf`.
`ld.so.cache` is on a small writable tmpfs. An init script runs `ldconfig`,
sources the root's `/etc/profile` and execs the run script. The package's own
bubblewrap script never runs, and its `extraBwrapArgs` are never applied
(§5.10). No host `/etc` or host top-level directory is bound (spawn.md §7).

Steam runs as `com.valvesoftware.Steam` with Flathub's permissions
(`devices=all`, `multiarch`, `bluetooth`, `devel`, `per-app-dev-shm`,
`persistent=.`) and the 32-bit GPU closure. If you set
`apps.steam.spawn = "all"`, pressure-vessel can start Steam Linux Runtime
containers through Spawn with `usr-fd`. This is not derived from the app
(spawn.md §5.1). Steam is not in the built-in excludes (spawn.md §7.8).
spawn.md §10.5 and `tests/vm/README.md` list what no test covers offline.
