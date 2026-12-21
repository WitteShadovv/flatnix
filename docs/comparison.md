# flatnix compared with other sandboxes on NixOS

This page compares flatnix with the other ways to sandbox desktop apps on
NixOS: nixpak, nix-bwrapper, jail.nix, `programs.firejail` and Flatpak
(with nix-flatpak to install Flatpaks declaratively). It is meant to help
you choose, so it also says where the others are stronger.

The comparison with Flatpak alone, feature by feature, is in
[`flatpak-comparison.md`](flatpak-comparison.md).

## How this was checked

- flatnix: the `development` branch. Each row names the file or test that
  shows the claim.
- The other tools: read from their source or manual at the commit or tag
  given in [Sources](#sources). Nothing was taken from forum posts. "Not
  found" means the source at that commit has no such feature; it may exist
  in a later version.
- None of the other tools was run for this page.

## Overview

| | flatnix | nixpak | nix-bwrapper | jail.nix | `programs.firejail` | Flatpak (+ nix-flatpak) |
|---|---|---|---|---|---|---|
| What it sandboxes | nixpkgs packages | nixpkgs packages | nixpkgs packages | nixpkgs packages and any executable | any executable | Flatpak builds, usually from Flathub |
| Opt-in or automatic | automatic for every GUI package in the declarative package lists; per-app opt-out | opt-in per package | opt-in per package | opt-in per package | opt-in per binary | every installed Flatpak |
| Where permissions come from | the Flathub permission database, matched by app ID; a strict default profile for unknown apps | your configuration; a few presets | your configuration and presets; optionally a Flatpak manifest per app | your configuration (combinators) | firejail's per-program profiles, or its default profile | the app's manifest, reviewed on Flathub |
| seccomp | Flatpak's filters, byte-identical on x86_64 | not found | a filter ported from Flatpak's | none by default; you can add your own filter | firejail's default filter when `--seccomp` is set | yes |
| D-Bus filtering | `xdg-dbus-proxy`, Flatpak's rules | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy` (`--dbus-user=filter`) | `xdg-dbus-proxy` |
| Portal identity | Flatpak's full `/.flatpak-info` and instance directory; Wayland security context | a generated `/.flatpak-info`; no Wayland security context | a minimal `/.flatpak-info`; no Wayland security context | not found | not found | native |
| `/nix/store` | only the app's closure | the whole store by default; closure only as an option | the whole store | only the closure | the host filesystem, narrowed by the profile | none, except through `filesystems=host` |
| X11 | the host's X server, withheld by default from apps that declare Wayland; Landlock keeps network apps from the abstract X socket | the host's X server | a separate `xwayland-satellite` per sandbox | the host's X server, or `xwayland-satellite` inside the jail | Xephyr, Xpra, Xvfb or Xorg's untrusted mode | the host's X server |
| Network | the host's network namespace, or none | on by default; `pasta` for a separate network stack | own namespace by default; the desktop preset shares the host's | none by default | `--net=none` or bridged/macvlan interfaces | the host's network namespace, or none |
| setuid | no setuid helper; refuses a setuid bwrap; nothing inside gains privileges | unprivileged bwrap | unprivileged bwrap | unprivileged bwrap | firejail itself is setuid root | no setuid inside the sandbox |
| NixOS `programs.*` modules | packages those modules add to `environment.systemPackages` are wrapped | none; use the wrapped package yourself | none; use the wrapped package yourself | none | `wrappedBinaries` | `services.flatpak` |
| CLI and TUI tools | opt-in, `security.flatnix.cli.<name>` | yes | yes (devshell preset) | yes | yes | Flatpak apps only |
| Licence | GPL-3.0-or-later | EUPL-1.2 | GPL-3.0 | GPL-3.0 | GPL-2.0 | LGPL-2.1-or-later (nix-flatpak: Apache-2.0) |
| Maturity | 0.1, young, one author, first release 0.1.0, no outside security review | since 2022 | since 2024, semantic-version releases | since 2025 | first release 2014 | years of field use |

Each row is explained below, with sources.

## The rows in detail

### Opt-in per package or automatic

- **flatnix** wraps every GUI package in `environment.systemPackages`,
  `users.users.<name>.packages` and Home Manager's `home.packages` once
  `security.flatnix.enable = true` is set ([README](../README.md)). One app is left
  out with `apps.<name>.enable = false`, `exclude` or
  `passthru.flatnixSkip` ([Common tasks](configuration.md#common-tasks)). Packages
  started by store path or installed imperatively are not wrapped ([Packages installed through other options](configuration.md#packages-installed-through-other-options)).
- **nixpak**: one `mkNixPak` call per app. Its NixOS module,
  `security.nixpak.apps`, adds the wrapped apps to
  `environment.systemPackages` ([nixpak README][np-readme],
  [nixpak-nixos-module.nix][np-nixos]).
- **nix-bwrapper**: one `mkBwrapper` call per app. Its NixOS module only
  adds the overlay ([getting-started.md][nb-start]).
- **jail.nix**: `jail <name> <package> [ combinators ]` per program
  ([jail.nix README][jn-readme]).
- **`programs.firejail`**: `programs.firejail.wrappedBinaries` lists the
  binaries to wrap ([nixpkgs firejail.nix][nx-firejail]).
- **Flatpak**: every app installed through Flatpak is sandboxed. With
  nix-flatpak, `services.flatpak.packages` installs them declaratively
  ([nix-flatpak README][nf-readme]).

### Where the permissions come from

- **flatnix** reads the vendored Flathub permission database
  (`db/flathub-permissions.json`, `db/README.md`) and matches a package to
  a Flathub app ID through its metainfo, desktop file IDs and the alias
  table `lib/data/aliases.json`. A match is adopted only when the
  package's program names agree with it. Unknown apps get the strict
  profile: a window and the GPU, no network, no host files, no bus names
  ([Different from Flatpak](flatpak-comparison.md#different-from-flatpak)). Flathub grants that run code on the
  host are not taken ([What a package can claim](flatpak-comparison.md#what-a-package-can-claim)). The weak point: Flathub's
  permissions were written for Flathub's build, not for the nixpkgs one
  ([`flatpak-comparison.md`](flatpak-comparison.md), "Summary verdict").
- **nixpak**: what you write in the app's configuration. `contrib/presets`
  holds presets for seven apps ([contrib/presets][np-presets]).
- **nix-bwrapper**: what you write, with presets (`desktop`, `devshell`).
  `flatpak.manifestFile` reads an app's Flatpak manifest and pre-sets the
  options it can ([flatpak.nix][nb-flatpak]).
- **jail.nix**: combinators you compose. The base permissions are minimal
  ([base-permissions.nix][jn-basep], [base.nix][jn-base]).
- **firejail**: a profile per program in `~/.config/firejail` or
  `/etc/firejail`, else a restrictive default profile
  ([firejail(1)][fj-man], "DESCRIPTION" and "USAGE").
- **Flatpak**: the app's `finish-args`. Flathub submissions are reviewed
  by volunteer reviewers before they are merged
  ([Flathub submission docs][fh-submit]).

### seccomp

- **flatnix** passes Flatpak's seccomp filter, generated from a port of
  Flatpak's `setup_seccomp()` and checked byte for byte against the BPF
  `flatpak run` passes to bwrap ([Same as Flatpak](flatpak-comparison.md#same-as-flatpak);
  `seccomp/README.md`). The `seccomp-behaviour` check exercises every
  filter under bwrap.
- **nixpak**: no `--seccomp` argument in `modules/launch.nix` or
  `launcher/` ([launch.nix][np-launch]).
- **nix-bwrapper** compiles a filter whose blocklist is ported from
  Flatpak's `setup_seccomp()` ([setup-seccomp.c][nb-seccomp],
  [build-fhsenv-bubblewrap][nb-fhs]).
- **jail.nix**: no filter by default. The `add-seccomp` combinator passes
  a filter you supply ([add-seccomp.nix][jn-seccomp]).
- **firejail**: `--seccomp` blocks a default list of system calls
  ([firejail(1)][fj-man], `--seccomp`).
- **Flatpak**: "Limited syscalls"
  ([sandbox permissions][fp-perms]).

### D-Bus filtering

All of them use `xdg-dbus-proxy`.

- **flatnix** runs it in its own bwrap with Flatpak's rules, the implicit
  own names and the accessibility bus ([Same as Flatpak](flatpak-comparison.md#same-as-flatpak)).
  Permissions are per bus name, as in Flatpak.
- **nixpak** (`dbus.policies`, `dbus.rules.call`,
  `dbus.rules.broadcast`, [dbus.nix][np-dbus]), **nix-bwrapper**
  (`talks`, `calls`, `broadcasts`, [dbus.nix][nb-dbus]) and **jail.nix**
  (the `dbus` combinator, with `own`, `talk`, `see`, `call` and
  `broadcast`, [dbus.nix][jn-dbus]) can also restrict which methods may be
  called. That is finer than flatnix and Flatpak.
- **firejail**: `--dbus-user=filter` with `--dbus-user.talk` and
  `--dbus-user.own` ([firejail(1)][fj-man]).

### Portal identity

Portals, the document portal and the permission store recognise a sandboxed
app by its `/.flatpak-info`. Compositors can recognise it through the
Wayland security context.

- **flatnix** writes the full `/.flatpak-info` and the instance directory
  under `$XDG_RUNTIME_DIR/.flatpak/`, so `flatpak ps` lists the app. It
  connects to the compositor through `wp_security_context_v1` with engine
  `org.flatpak` ([architecture](architecture.md#overview); `vm-wayland` checks that sway hides its
  privileged globals from the app; `vm-sandbox` checks the document
  portal).
- **nixpak** writes a `/.flatpak-info` with a default app ID
  `com.nixpak.<Name>` ([flatpak-info.nix][np-info]). It can put
  `wayland-proxy-virtwl` in front of the Wayland socket
  ([wayland-proxy.nix][np-wl]). A Wayland security context was not found.
- **nix-bwrapper** writes a minimal `/.flatpak-info` (app name and
  instance ID) ([flatpak.nix][nb-flatpak]). A Wayland security context was
  not found.
- **jail.nix** and **firejail**: no `/.flatpak-info` was found.

### `/nix/store` exposure

- **flatnix** mounts only the store paths of the app's closure and of the
  host's GPU, font and sound configuration, read-only. `vm-basic` checks
  that every store bind is inside those closures and that nothing is
  bound onto `/nix/var` (`tests/vm/README.md`).
- **nixpak** binds the whole store unless `bindEntireStore = false`
  ([bubblewrap.nix][np-bwrap]).
- **nix-bwrapper** binds the whole store read-only
  ([build-fhsenv-bubblewrap][nb-fhs]).
- **jail.nix** binds the runtime closure by default
  ([bind-nix-store-runtime-closure.nix][jn-closure]).
- **Flatpak** brings its own runtime and mounts no store, but on NixOS an
  app with `filesystems=host` sees `/nix` writable; flatnix hides it there
  ([`tests/probe/PARITY.md`](../tests/probe/PARITY.md)).

### X11 isolation

X11 has no isolation between clients of one server: an app with X11 can
read the input of every other X11 app on that server.

- **flatnix** gives an app the host's X server only when it asks for it.
  By default an app that also declares Wayland gets no X11 while a Wayland
  display exists, and Landlock stops network apps from reaching the X
  server's abstract socket ([X11 policy](flatpak-comparison.md#x11-policy);
  [`wayland-only.md`](wayland-only.md); tests `vm-x11-policy`,
  `vm-landlock`). An app that only speaks X11 still shares the host's X
  server.
- **nix-bwrapper** starts a separate `xwayland-satellite` per sandbox, so
  an X11 app sees only its own windows ([socket.nix][nb-socket]).
  **This is stronger than flatnix** for X11-only apps.
- **jail.nix**'s `xwayland` combinator runs `xwayland-satellite` inside
  the jail ([xwayland.nix][jn-xwl]); `unsafe-x11` shares the host's server
  ([unsafe-x11.nix][jn-x11]).
- **nixpak**: `sockets.x11` binds the host's X11 sockets
  ([bubblewrap.nix][np-bwrap]).
- **firejail**: `--x11=xephyr`, `xpra`, `xvfb` or `xorg`
  ([firejail(1)][fj-man]).
- **Flatpak**: the host's X server for `--socket=x11`; network access also
  reaches abstract sockets such as the X server's
  ([sandbox permissions][fp-perms]).

### Network isolation

- **flatnix**, like Flatpak, has two states: the host's network namespace
  (`--share=network`) or none (only `lo`). The strict profile has none
  (`vm-strict`). Landlock keeps network apps away from the host's
  abstract Unix sockets (`landlock = "auto"`, Linux 6.12 and later). There
  is no per-app firewall or port filtering.
- **nixpak** shares the network by default (`bubblewrap.network`). With
  `pasta.enable` the app gets its own network stack through `pasta`, in an
  isolating or transparent mode ([pasta.nix][np-pasta]).
  **This is stronger than flatnix** when you want a network that is not
  the host's.
- **nix-bwrapper**: a new network namespace by default
  (`fhsenv.opts.unshareNet`, [fhsenv.nix][nb-fhsenv]); the desktop preset
  turns it off ([desktop.nix][nb-desktop]).
- **jail.nix**: no network unless the `network` combinator is used
  ([network.nix][jn-net]).
- **firejail**: `--net=none`, bridges, macvlan and more
  ([firejail(1)][fj-man]).

### setuid

- **flatnix** needs no setuid program. The module refuses a setuid
  `bwrap` (`modules/common-options.nix`, the `tools` assertion), and bwrap
  sets `no_new_privs` before it starts the app
  ([bubblewrap.c][bw-nnp]), so setuid programs inside the sandbox do not
  gain privileges. `/run/wrappers` is not mounted ([Gamescope](apps.md#gamescope)).
- **nixpak**, **nix-bwrapper** and **jail.nix** also run an unprivileged
  bwrap, with the same `no_new_privs`.
- **Flatpak**: `NoNewPrivs` and no capabilities
  ([`flatpak-comparison.md`](flatpak-comparison.md), "Sandbox
  mechanisms").
- **firejail** is a setuid-root program
  ([firejail(1)][fj-man], "DESCRIPTION"); the NixOS module installs it as
  a setuid wrapper ([nixpkgs firejail.nix][nx-firejail]).

### NixOS `programs.*` modules

- **flatnix** wraps what a module puts into `environment.systemPackages`.
  `programs.steam.enable` is tested this way (`vm-steam-fhs`), and
  `programs.firefox` (`vm-compat`, `eval-programs-modules`). A package
  a module runs by store path (a systemd unit's `ExecStart`) is not
  wrapped; use `config.security.flatnix.wrapPackage` there ([Packages installed through other options](configuration.md#packages-installed-through-other-options)). `programs.thunderbird` and Home Manager's `programs.firefox` are checked at evaluation time (`eval-programs-modules`); other `programs.*` modules have no test yet.
- **nixpak**, **nix-bwrapper** and **jail.nix** document no integration
  with `programs.*` modules: you build the wrapped package and use it
  where you need it.
- **`programs.firejail`** is itself such a module.
- **nix-flatpak** configures `services.flatpak`.

### CLI and TUI tools

- **flatnix** leaves terminal programs alone by default. CLI tools and
  coding agents are sandboxed on request with `security.flatnix.cli.<name>`
  ([`cli-sandbox.md`](cli-sandbox.md); `vm-cli`, `vm-cli-grants`).
- **nixpak** ([busybox.nix][np-busybox]), **nix-bwrapper** (the
  `devshell` preset, [devshell.nix][nb-devshell]), **jail.nix** and
  **firejail** sandbox any executable.

### Maintainers, licence, maturity

- **flatnix**: version 0.1, young, one author, first release 0.1.0, no
  outside security review.
  The VM tests run on x86_64 only; aarch64 is built but has not been run
  on hardware ([Platforms and NixOS releases](compatibility.md#platforms-and-nixos-releases); [Summary](flatpak-comparison.md#summary) in the Flatpak comparison).
- **nixpak**: GitHub organisation `nixpak`, first commit 2022-06, EUPL-1.2
  ([LICENSE][np-license]).
- **nix-bwrapper**: first commit 2024-02, releases with semantic versions
  on FlakeHub, NixOS VM tests in `tests/` ([README][nb-readme]), GPL-3.0.
- **jail.nix**: first commit 2025-04, a test suite in `tests/`, GPL-3.0
  ([README][jn-readme]).
- **firejail**: first release 2014 ([RELNOTES][fj-relnotes]), GPL-2.0
  ([COPYING][fj-copying]).
- **Flatpak**: years of use on many distributions, a security process with
  outside reporters ([`flatpak-comparison.md`](flatpak-comparison.md),
  "Maturity caveat"); LGPL-2.1-or-later. nix-flatpak: first commit 2023-10,
  Apache-2.0 ([nix-flatpak README][nf-readme]).

First-commit dates are from each repository's git history at the commit in
[Sources](#sources).

## Where the others are stronger

- **Reviewed builds and signed identity (Flatpak).** A Flathub app is
  built from a manifest that reviewers looked at, and its app ID is bound
  to the signed remote it came from. flatnix applies those permissions to
  a different build, and it derives the app ID from what the package
  declares ([`flatpak-comparison.md`](flatpak-comparison.md), "Where
  Flatpak is stronger").
- **Field exposure (Flatpak).** Flatpak's sandbox has years of use and
  outside security research. flatnix has one author and no outside review.
- **X11 apps (nix-bwrapper, jail.nix).** A separate `xwayland-satellite`
  per sandbox isolates X11-only apps from each other. flatnix gives them
  the host's X server.
- **Network (nixpak).** `pasta` gives an app its own network stack.
  flatnix has only "the host's network" or "none".
- **Per-method D-Bus rules (nixpak, nix-bwrapper, jail.nix).** flatnix filters by
  bus name, as Flatpak does.
- **Control.** nixpak, nix-bwrapper and jail.nix sandbox exactly what you
  configure. flatnix decides from package metadata which packages are
  GUI apps, desktop components or launchers ([What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed)), and
  a package can declare signals that leave it unsandboxed. The report
  lists every such decision.

## Where flatnix differs from all of them

- It is automatic: no per-app configuration for apps on Flathub.
- It applies Flathub's permissions, with Flatpak's semantics, to nixpkgs
  builds, and uses Flatpak's seccomp filters and instance layout, so
  portals and `flatpak ps` treat the app as a Flatpak.
- It mounts only the app's store closure.

## Sources

The other tools were read at these commits or tags. Every claim about
them above links to one of these files.

| tool | revision |
|---|---|
| nixpak | [`376c738`][np-tree] (2026-12-10) |
| nix-bwrapper | [`0d62c9e`][nb-tree] (2026-12-15) |
| jail.nix | [`7cd53ac`][jn-tree] (2026-09-08) |
| nix-flatpak | [`0265678`][nf-tree] (2026-10-10) |
| firejail | tag [`0.9.82.2`][fj-tree], the version in the nixpkgs below |
| nixpkgs (`programs.firejail`) | [`a349d4b`][nx-tree], this flake's lock |
| bubblewrap | tag [`v0.13.1`][bw-tree] |
| Flatpak | [docs.flatpak.org][fp-perms], [Flathub documentation][fh-submit] |

[np-tree]: https://github.com/nixpak/nixpak/tree/376c73874660103037949f72718a0aa0b66c9eaf
[np-readme]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/README.md
[np-nixos]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/nixos/nixpak-nixos-module.nix
[np-presets]: https://github.com/nixpak/nixpak/tree/376c73874660103037949f72718a0aa0b66c9eaf/contrib/presets
[np-launch]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/modules/launch.nix
[np-dbus]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/modules/dbus.nix
[np-info]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/modules/flatpak-shim/flatpak-info.nix
[np-wl]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/modules/wayland-proxy.nix
[np-bwrap]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/modules/bubblewrap.nix
[np-pasta]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/modules/pasta.nix
[np-busybox]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/examples/busybox.nix
[np-license]: https://github.com/nixpak/nixpak/blob/376c73874660103037949f72718a0aa0b66c9eaf/LICENSE
[nb-tree]: https://github.com/Naxdy/nix-bwrapper/tree/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9
[nb-readme]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/README.md
[nb-start]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/docs/src/getting-started.md
[nb-flatpak]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/modules/flatpak.nix
[nb-seccomp]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/build-fhsenv-bubblewrap/setup-seccomp.c
[nb-fhs]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/build-fhsenv-bubblewrap/default.nix
[nb-fhsenv]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/modules/fhsenv.nix
[nb-dbus]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/modules/dbus.nix
[nb-socket]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/modules/socket.nix
[nb-desktop]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/presets/desktop.nix
[nb-devshell]: https://github.com/Naxdy/nix-bwrapper/blob/0d62c9ebb1aa9a5387d737e950eeeaab38bfe0f9/presets/devshell.nix
[jn-tree]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb
[jn-readme]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/README.md
[jn-basep]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/lib/base-permissions.nix
[jn-base]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/lib/combinators/base.nix
[jn-seccomp]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/lib/combinators/add-seccomp.nix
[jn-dbus]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/lib/combinators/dbus.nix
[jn-closure]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/lib/combinators/bind-nix-store-runtime-closure.nix
[jn-xwl]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/lib/combinators/xwayland.nix
[jn-x11]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/lib/combinators/unsafe-x11.nix
[jn-net]: https://git.sr.ht/~alexdavid/jail.nix/tree/7cd53acef3ad51b9c775be759f5643f8d3bcf6eb/item/lib/combinators/network.nix
[nf-tree]: https://github.com/gmodena/nix-flatpak/tree/02656785ab214fa1c9655f1beaaf0269eeeec2ca
[nf-readme]: https://github.com/gmodena/nix-flatpak/blob/02656785ab214fa1c9655f1beaaf0269eeeec2ca/README.md
[fj-tree]: https://github.com/netblue30/firejail/tree/0.9.82.2
[fj-man]: https://github.com/netblue30/firejail/blob/0.9.82.2/src/man/firejail.1.in
[fj-copying]: https://github.com/netblue30/firejail/blob/0.9.82.2/COPYING
[fj-relnotes]: https://github.com/netblue30/firejail/blob/0.9.82.2/RELNOTES
[nx-tree]: https://github.com/NixOS/nixpkgs/tree/a349d4b3ce421fa2a68b233bf13609665ebf0884
[nx-firejail]: https://github.com/NixOS/nixpkgs/blob/a349d4b3ce421fa2a68b233bf13609665ebf0884/nixos/modules/programs/firejail.nix
[bw-tree]: https://github.com/containers/bubblewrap/tree/v0.13.1
[bw-nnp]: https://github.com/containers/bubblewrap/blob/v0.13.1/bubblewrap.c#L2927-L2928
[fp-perms]: https://docs.flatpak.org/en/latest/sandbox-permissions.html
[fh-submit]: https://docs.flathub.org/docs/for-app-authors/submission
