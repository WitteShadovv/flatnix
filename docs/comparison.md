# flatnix compared with other sandboxes on NixOS

This page compares flatnix with the other ways to run desktop apps on
NixOS: plain nixpkgs packages with no sandbox, nixpak, nix-bwrapper,
jail.nix, `programs.firejail` and Flatpak (with nix-flatpak to install
Flatpaks declaratively). It then compares it with three tools of a
different kind: sandnix (Landlock instead of namespaces), sbox (a
sandboxed shell for one project) and microvm.nix (virtual machines), and
with nix-bwrapper's import of Flatpak manifests, the feature closest to
what flatnix does. It is meant to help you choose, so it also says where
the others are stronger: see [Where the others are
stronger](#where-the-others-are-stronger) before you decide.

The comparison with Flatpak alone, feature by feature, is in
[`flatpak-comparison.md`](flatpak-comparison.md).

## Status of flatnix

flatnix is experimental. Its first release, 0.1.0, came out in December
2026, and 0.2 and 0.3 followed within days. It has had no outside security
review ([releasing.md](releasing.md#11-version-numbers)). It was
written mostly by LLM coding agents, directed, reviewed and tested by one maintainer. Until 1.0 a minor release may change options and defaults.
Weigh that against the years of use behind Flatpak and firejail, and the
years behind nixpak.

## How this was checked

- flatnix: the `development` branch. Each row names the file or test that
  shows the claim.
- The other tools: read from their source or manual at the commit or tag
  given in [Sources](#sources). Nothing was taken from forum posts. "Not
  found" means the source at that commit has no such feature; it may exist
  in a later version.
- None of the other tools was run for this page. sandnix runs
  [landrun][ln-readme]; its behaviour was read from landrun's README at
  the version in this flake's nixpkgs.

## The baseline: plain nixpkgs, no sandbox

A package from nixpkgs, installed the usual way, runs as your user with no
sandbox. nixpkgs builds it in a sandbox, but does not confine it when it
runs. It can do whatever your user can:

- read and write every file you can, including `~/.ssh`, your browser
  profiles and your shell's start-up files;
- talk to every name on your session bus and the system bus that their
  policies allow your user, without a filter;
- connect to your X server, where it can read the input and the windows
  of every other X11 client
  ([trade-off 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)),
  and to the compositor's Wayland socket with no security context;
- read every path in `/nix/store`, which is world-readable;
- use your network and every service on your loopback and LAN
  ([trade-off 6.6](security-tradeoffs/06-host-exposure.md#66-apps-with-the-network-reach-services-on-the-hosts-loopback)
  describes these for an app with the network);
- record from the microphone through your sound server
  ([trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).

This is also what flatnix leaves you with for every program it does not
sandbox ([What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed)).
What plain nixpkgs has for it: nothing to configure, nothing between an
app and the desktop that can break it, and no added evaluation or launch
time.

## Overview

| | flatnix | nixpak | nix-bwrapper | jail.nix | `programs.firejail` | Flatpak (+ nix-flatpak) |
|---|---|---|---|---|---|---|
| What it sandboxes | nixpkgs packages | nixpkgs packages | nixpkgs packages | nixpkgs packages and any executable | any executable | Flatpak builds, usually from Flathub |
| Opt-in or automatic | automatic for every GUI package in the declarative package lists; per-app opt-out | opt-in per package | opt-in per package | opt-in per package | opt-in per binary | every installed Flatpak |
| Where permissions come from | the Flathub permission database, matched by app ID; a strict default profile for unknown apps | your configuration; a few presets | your configuration and presets; optionally a Flatpak manifest per app | your configuration (combinators) | firejail's per-program profiles, or its default profile | the app's manifest, reviewed on Flathub |
| seccomp | Flatpak's filters, byte-identical on x86_64 and aarch64 (checked at build time; run on x86_64 only) | not found | a filter ported from Flatpak's | none by default; you can add your own filter | firejail's default filter, which its default profile and many per-program profiles turn on; `--seccomp` adds it elsewhere | yes |
| D-Bus filtering | `xdg-dbus-proxy`, Flatpak's rules | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy` (`--dbus-user=filter`), per name and per method | `xdg-dbus-proxy` |
| Portal identity | Flatpak's full `/.flatpak-info` and instance directory; Wayland security context where the compositor offers it (not GNOME) | a generated `/.flatpak-info`; no Wayland security context | a minimal `/.flatpak-info`; no Wayland security context | not found | not found | native |
| `/nix/store` | only the app's closure | the whole store by default; closure only as an option | the whole store | only the closure | the host filesystem, narrowed by the profile | none, except through `filesystems=host` |
| X11 | the host's X server; hidden from apps that also speak Wayland, for apps with network access only on Linux 6.12+ with Landlock | the host's X server | a separate `xwayland-satellite` per sandbox | the host's X server, or `xwayland-satellite` inside the jail | the host's X server; `--x11` runs the app in a Xephyr window | the host's X server; withheld on Wayland only for `fallback-x11` |
| Network | the host's network namespace, or none; opt-in per app, a private namespace through `pasta` | on by default; `pasta` for a separate network stack | own namespace by default; the desktop preset shares the host's | none by default | `--net=none` or bridged/macvlan interfaces | the host's network namespace, or none |
| setuid | no setuid helper; refuses a setuid bwrap; nothing inside gains privileges | unprivileged bwrap | unprivileged bwrap | unprivileged bwrap | firejail itself is setuid root | no setuid inside the sandbox |
| NixOS `programs.*` modules | packages those modules add to `environment.systemPackages` are wrapped | none; use the wrapped package yourself | none; use the wrapped package yourself | none | `wrappedBinaries` | `services.flatpak` |
| CLI and TUI tools | opt-in, `security.flatnix.cli.<name>` | yes | yes (devshell preset) | yes | yes | Flatpak apps only |
| Licence | GPL-3.0-or-later | EUPL-1.2 | GPL-3.0 | GPL-3.0 | GPL-2.0 | LGPL-2.1-or-later (nix-flatpak: Apache-2.0) |
| Maturity | 0.3, experimental, one maintainer, mostly written by LLM agents, first release 2026-12, no outside security review | since 2022 | since 2024, semantic-version releases | since 2025 | first release 2014 | years of field use |

Each row is explained below, with sources.

## Where the others are stronger

Read this before you choose flatnix.

- **Reviewed builds and signed identity (Flatpak).** A Flathub app is
  built from a manifest that reviewers looked at, and its app ID is bound
  to the signed remote it came from. flatnix applies those permissions to
  a different build, and it derives the app ID from what the package
  declares ([Summary](flatpak-comparison.md#summary) in the Flatpak
  comparison).
- **Field exposure (Flatpak, firejail, nixpak).** Flatpak's sandbox has
  years of use, a CVE process and 35 CVEs handled in its NEWS, most of
  them reported by outside researchers
  ([Maturity](flatpak-comparison.md#summary) in the Flatpak comparison); firejail has been released
  since 2014 and nixpak developed since 2022. flatnix is at 0.3, was
  written mostly by LLM coding agents, directed, reviewed and tested by one maintainer, and has had no
  outside review ([Status of flatnix](#status-of-flatnix)).
- **Nothing to break (plain nixpkgs).** An unsandboxed app has no
  sandbox that can stop it from working. Under flatnix some apps need a
  setting (Steam, some X11 apps), and the [app
  matrix](app-matrix-results.md#the-failures) has found apps that the
  sandbox broke until flatnix was fixed. The cost is the access listed in
  [The baseline](#the-baseline-plain-nixpkgs-no-sandbox).
- **X11 apps (nix-bwrapper, jail.nix).** A separate `xwayland-satellite`
  per sandbox isolates X11-only apps from each other: by default in
  nix-bwrapper's desktop preset, with the opt-in `xwayland` combinator in jail.nix. flatnix
  gives them the host's X server.
- **Network (sbox).** sbox gives each sandbox its own network stack by
  default, with port forwards and an optional per-sandbox WireGuard
  tunnel. flatnix's private namespace is opt-in per app and has no port
  forwards or tunnel.
- **Kernel isolation (microvm.nix).** A guest with its own kernel survives
  a kernel exploit that would break every namespace sandbox on this page,
  flatnix included, unless it is combined with a hypervisor or
  virtual-device bug. It costs memory, boot time and desktop integration.
- **No user namespaces needed (sandnix).** Landlock alone works where
  unprivileged user namespaces are turned off; flatnix needs them. sandnix
  also runs on macOS.
- **Project workflow (sbox).** One command sandboxes a shell with your own
  tools and the project writable, which suits running untrusted build
  scripts and coding agents in a project.
- **Per-method D-Bus rules (nixpak, nix-bwrapper, jail.nix, firejail).**
  flatnix filters by bus name, as Flatpak does.
- **Control.** nixpak, nix-bwrapper and jail.nix sandbox exactly what you
  configure. flatnix decides from package metadata which packages are
  GUI apps, desktop components or launchers ([What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed)), and
  a package can declare signals that leave it unsandboxed (system
  components; desktop components only with `desktopComponents =
  "unsandboxed"`). The report lists every such decision.

## Threat model: what each protects against

What an app that is malicious or has been compromised can still do under
each tool, with that tool's defaults. The rows sum up the sections
below and their sources; "not checked" means this page has no source for
it. nixpak, nix-bwrapper and jail.nix are in one column because each
grants what you configure.

| An app tries to | plain nixpkgs | flatnix | nixpak, nix-bwrapper, jail.nix | `programs.firejail` | Flatpak |
|---|---|---|---|---|---|
| read `~/.ssh` or other files in your home | can | only with a `home` or `host` grant (32 of the 80 of the 100 most installed apps that could be measured); see below for agent sockets | only what you bind | the default profile hides `~/.ssh` and other listed secrets, not the rest of your home; a program's own profile may hide more | only with a `home` or `host` grant |
| read other apps' input and windows through X11 | can, on an X server | an app with X11 can; hidden from more apps than under Flatpak, for apps with network access only with Landlock; an X server on TCP stays reachable | nixpak: the host's X server if you bind it; nix-bwrapper and jail.nix's `xwayland` combinator: a separate X server per sandbox | can, unless you use `--x11` (Xephyr) together with a network namespace (`--net=…`) | an app with `--socket=x11` can |
| call D-Bus services | every name, unfiltered | filtered by bus name with Flatpak's rules; host-escape names from Flathub are not applied | filtered by name and method, as you configure | filtered by name and method with `--dbus-user=filter` | filtered by bus name |
| exploit a kernel bug | can | shared kernel; Flatpak's seccomp filter; io_uring allowed by default | shared kernel; nix-bwrapper has a seccomp filter, nixpak none was found, jail.nix none by default | shared kernel; seccomp filter in the default profile and many others; firejail itself is setuid root | shared kernel; seccomp filter |
| send your data over the network | can | about 85 % of the popular apps measured have the host's network, as under Flatpak ([`confinement.md`](confinement.md#summary)); a private namespace without loopback or LAN is opt-in | as you configure; nixpak: on by default | not checked for the default; `--net=none` turns it off | apps with `--share=network` can |
| record from the microphone | can | an app with the PulseAudio socket can, as under Flatpak ([trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)) | not checked | not checked | an app with `--socket=pulseaudio` can |
| capture the screen or inject input through Wayland | can | not under sway (VM-tested); other compositors with the security context decide which globals to hide (untested); can on wlroots compositors without it | as you configure; no security context | not checked | same as flatnix |
| pose as another app to get its grants and data | not applicable | can, if a package sets all the signals of another app's Flathub ID | not applicable: you name the grants | not applicable | only from a remote you added: an ID is bound to the remote that installed it, and Flathub reviews submissions ([Flathub][fh-submit]) |
| read passwords from your unlocked keyring | can | an app with a Secret Service grant can, as under Flatpak; about 5 % of Flathub entries have one ([trade-off 4.18](security-tradeoffs/04-identity-permissions-and-data.md#418-secret-service-access-every-unlocked-password-as-under-flatpak)) | only with a grant of the name | not checked | an app with `--talk-name=org.freedesktop.secrets` can |

Details for flatnix:

- **Home and keys.** Even when flatnix cannot confirm an app's Flathub ID
  and withholds its broad grants, the app keeps the `ssh-auth` socket
  (about 90 Flathub entries), which lets it use your SSH keys through the
  agent without reading `~/.ssh`, the `gpg-agent` socket (about 30), and
  raw input devices (about 50) ([trade-off 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
  The home-folder figure is from [`confinement.md`](confinement.md#summary).
- **X11.** Flatpak's `fallback-x11` already withholds the X11 socket
  mount on a Wayland session; with `--share=network` the X server's
  abstract socket stays reachable. flatnix adds the rewrite of `x11` into
  `fallback-x11` for the about 230 Flathub apps that declare both `wayland` and
  `x11` without `fallback-x11`, unless the build shows that the app needs
  X11. For an app with the
  network this holds only where Landlock's abstract-socket scope applies:
  Linux 6.12 or later, Landlock in `lsm=` and a bwrap that is not setuid.
  Otherwise the X server's abstract socket stays reachable, as under
  Flatpak, and the launcher only warns; `x11 = "deny"` or
  `landlock = "require"` refuse the launch instead
  ([trade-off 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)).
  The X11 policy and Landlock cover the X server's Unix sockets only: an X
  server that listens on TCP, such as one forwarded with `ssh -X`, stays
  reachable for every app with the network, even with `x11 = "deny"`
  ([trade-off 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp)).
- **Kernel.** Landlock is access control; it does not reduce the kernel
  code an app can reach. io_uring is allowed by default, as under Flatpak,
  and operations submitted through it bypass the seccomp filter's argument
  rules; `hardening.ioUring = "deny"` blocks it
  ([trade-off 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)). The `multiarch`
  filter, which about 50 Flathub entries declare, filters no socket
  families and allows `modify_ldt`
  ([trade-off 1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)).
  About 3,700 of the about 4,200 Flathub entries, and the strict profile,
  get the GPU's device nodes, and so the GPU drivers' kernel code.
- **Wayland.** Without `wp_security_context_v1` (GNOME's Mutter, for
  example) an app gets the raw Wayland socket, as under Flatpak. On a
  wlroots compositor that lacks the protocol, that socket offers screen
  capture, clipboard data control and a virtual keyboard and pointer
  ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
- **Posing as another app.** All the signals that match a package to a
  Flathub ID come from the package. A package written to pose as an app
  gets that app's grants, its `~/.var/app/<id>` data (shared with a real
  Flatpak of the same ID) and the portal permissions stored for that ID
  ([trade-off 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it),
  [4.5](security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id)).
  The claim is visible in the package's Nix expression.

None of them protects against malicious code in the build itself: they
confine a program at run time, they do not review it. flatnix trusts
nixpkgs' build of the app and the Flathub database it vendors
([trade-off 4.1](security-tradeoffs/04-identity-permissions-and-data.md#41-the-flathub-database-trust-model)).
Flatpak's apps are built from manifests that Flathub's reviewers looked
at ([Flathub submission docs][fh-submit]); the reviewers look at the
manifest, not at every line of the app. Against kernel exploits only a
virtual machine such as [microvm.nix](#microvmnix) adds a boundary. The
full model of flatnix, with what it trusts, is in [`SECURITY.md`](../SECURITY.md#threat-model)
and [Threat model](flatpak-comparison.md#threat-model) in the Flatpak
comparison.

## Maintenance cost

What each costs you after you set it up.

| | plain nixpkgs | flatnix | nixpak, nix-bwrapper, jail.nix | `programs.firejail` | Flatpak (+ nix-flatpak) |
|---|---|---|---|---|---|
| Work per app | none | none for most apps; one setting for some (1) | you write each app's sandbox, or start from a preset or (nix-bwrapper) a manifest you pin | list the binary; firejail's profile for it, or the default profile | none; the app's manifest sets its permissions |
| What you update | nixpkgs | nixpkgs and the flatnix input, which brings the Flathub database (2) | nixpkgs and the wrapper's input; your own configuration when an app needs new paths; a pinned manifest by hand | nixpkgs, which brings firejail; profiles you wrote yourself | the Flatpaks and their runtimes, outside nixpkgs |
| What can break on an update | the app itself | an app that changes its wrapper or desktop files; a wrong or lost Flathub match (3) | a sandbox you wrote can miss a path the new version needs; not checked how often | not checked | not checked |
| Added cost | none | about 10 % more evaluation; 50–75 ms per warm launch (4) | not measured here | not measured here | runtimes, downloaded next to nixpkgs; not measured here |

Notes for flatnix:

1. Steam, apps that need X11 the build cannot detect, and apps whose
   Flathub ID flatnix cannot confirm
   ([Will it work for me?](faq.md#will-it-work-for-me)).
2. flatnix vendors the Flathub permission database and refreshes it by a
   weekly pull request that a person merges ([`db/README.md`](../db/README.md)).
3. A nixpkgs package that changes its wrapper or desktop files can stop
   starting in the sandbox. Flathub's permissions were written for
   Flathub's build, not for nixpkgs'. The match to a Flathub entry is a
   heuristic and can give an app the strict profile or the wrong entry.
4. Evaluation: roughly 10 % more CPU time and memory. Launch: about
   50–75 ms warm, about 0.3 s cold, and up to under a second for the
   first launch after boot. A few MiB of memory per app
   ([`performance.md`](performance.md#results)).

flatnix reports what changed: a refresh that widens an app's permissions
is listed on activation
([Permission changes between generations](updates.md#2-permission-changes-between-generations)),
and the weekly [app matrix](app-matrix-results.md) starts Flathub's most
installed apps to catch apps that stop working.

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
  table `lib/data/aliases.json`. A match is adopted only when a second
  signal of the package (its program names, package name or homepage)
  agrees with it, and its broad grants need three signals or your
  `apps.<name>.appId`. All these signals come from the package itself.
  Unknown wrapped apps get the strict profile: a window and the GPU, no network, no host files, no bus names
  ([Different from Flatpak](flatpak-comparison.md#different-from-flatpak)). A finite list of Flathub grants that run code on the
  host is not taken ([What a package can claim](flatpak-comparison.md#what-a-package-can-claim)). The weak point: Flathub's
  permissions were written for Flathub's build, not for the nixpkgs one
  ([`flatpak-comparison.md`](flatpak-comparison.md#summary)).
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
- **firejail**: a default list of blocked system calls
  ([firejail(1)][fj-man], `--seccomp`). Its default profile and many
  per-program profiles turn it on; `--seccomp` adds it elsewhere.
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
- **firejail**: `--dbus-user=filter` with `--dbus-user.talk`, `.own` and
  `.see`, and per method `.call` and `.broadcast`
  ([firejail(1)][fj-man]).

### Portal identity

Portals, the document portal and the permission store recognise a sandboxed
app by its `/.flatpak-info`. Compositors can recognise it through the
Wayland security context.

- **flatnix** writes the full `/.flatpak-info` and the instance directory
  under `$XDG_RUNTIME_DIR/.flatpak/`, so `flatpak ps` lists the app. It
  connects to the compositor through `wp_security_context_v1` with engine
  `org.flatpak` where the compositor offers it, and otherwise binds the raw
  socket, as Flatpak does
  ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket);
  [architecture](architecture.md#overview); `vm-wayland` checks that sway hides its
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
  display exists. For network apps that holds only where Landlock stops
  them from reaching the X server's abstract socket (Linux 6.12 or later,
  [Details for flatnix](#threat-model-what-each-protects-against))
  ([X11 policy](flatpak-comparison.md#x11-policy);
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
- **firejail**: `--x11` starts a Xephyr server for the sandbox. It needs a
  network namespace to close the host's abstract X socket. `--x11=xorg` and
  `--x11=xvfb` need a build option that nixpkgs does not set
  ([firejail(1)][fj-man], [RELNOTES][fj-relnotes]).
- **Flatpak**: the host's X server for `--socket=x11`, and for
  `--socket=fallback-x11` the socket is mounted only without a Wayland
  session; network access still reaches abstract sockets such as the X
  server's
  ([sandbox permissions][fp-perms]).

### Network isolation

- **flatnix**, like Flatpak, has two states: the host's network namespace
  (`--share=network`) or none (only `lo`). The strict profile has none
  (`vm-strict`). Landlock keeps network apps away from the host's
  abstract Unix sockets (`landlock = "auto"`, Linux 6.12 and later).
  Opt-in per app, `apps.<name>.network = "no-loopback"` or `"no-lan"` gives
  an app with the network its own namespace, connected through `pasta`
  with no port forwards: it no longer reaches the host's loopback, and
  with `"no-lan"` no private or link-local address either. DNS to the
  host's resolver stays open
  ([trade-off 6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)).
  It is off by default, and there is no filter by host name or port.
- **nixpak** shares the network by default (`bubblewrap.network`). With
  `pasta.enable` the app gets its own network stack through `pasta`, in an
  isolating or transparent mode ([pasta.nix][np-pasta]). flatnix's
  `apps.<name>.network` modes also use `pasta`; this page did not compare
  the two modes in detail.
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

- **flatnix**: version 0.3, experimental, first release
  0.1.0 in December 2026 with 0.2 and 0.3 within days, no outside
  security review, written mostly by LLM coding agents, directed, reviewed and tested by one maintainer ([Status of flatnix](#status-of-flatnix)).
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
  outside reporters ([Summary](flatpak-comparison.md#summary) in the
  Flatpak comparison); LGPL-2.1-or-later. nix-flatpak: first commit 2023-10,
  Apache-2.0 ([nix-flatpak README][nf-readme]).

First-commit dates are from each repository's git history at the commit in
[Sources](#sources).

## Tools of a different kind: sandnix, sbox and microvm.nix

These three also isolate programs on NixOS, but they are not per-app
bubblewrap wrappers like the tools above, so they get their own table. The
rows are the same.

| | flatnix | sandnix | sbox | microvm.nix |
|---|---|---|---|---|
| What it sandboxes | nixpkgs packages | any program you name, on Linux and macOS | an interactive shell in the current project directory, and everything started from it | a whole NixOS system in a virtual machine |
| Opt-in or automatic | automatic for every GUI package in the declarative package lists; per-app opt-out | opt-in per program | you type `sbox`; `direnv-sandbox` can enter it when you change into a project | one VM per definition |
| Where permissions come from | the Flathub permission database, matched by app ID; a strict default profile for unknown apps | your configuration: feature flags, paths, four reusable modules | one configuration for every sandbox, plus command-line flags | the guest's NixOS configuration and the shares, volumes and interfaces you declare |
| seccomp | Flatpak's filters, byte-identical on x86_64 and aarch64 (checked at build time; run on x86_64 only) | not found | not found | not applicable: the app runs on the guest's own kernel |
| D-Bus filtering | `xdg-dbus-proxy`, Flatpak's rules | none; `features.dbus` grants the session bus socket with no filter | no bus socket is mounted | the guest has its own buses; nothing from the host |
| Portal identity | Flatpak's full `/.flatpak-info` and instance directory; Wayland security context where the compositor offers it (not GNOME) | not found | not found; the Wayland socket is passed directly | not applicable: the host's portals are not reachable |
| `/nix/store` | only the app's closure | the whole `/nix` by default | the whole `/nix`, read-only | the guest's own store image, or the host's whole store shared read-only |
| X11 | the host's X server; hidden from apps that also speak Wayland, for apps with network access only on Linux 6.12+ with Landlock | no display handling; Landlock blocks abstract sockets on Linux 6.12 and later, but before Landlock ABI 9 the socket in `/tmp/.X11-unix` stays reachable | no X11 socket is mounted; with `network = "host"` the abstract X socket is reachable if the server listens on it | a virtual GPU; the host's X server is not shared |
| Network | the host's network namespace, or none; opt-in, a private namespace through `pasta` | the host's network; without `features.network`, Landlock denies TCP (Linux 6.7 and later) and UDP (Landlock ABI 10) | its own network stack through `pasta` by default; `blocked` or `host`; port forwards; a per-sandbox WireGuard tunnel | none, tap interfaces, or user networking |
| setuid | no setuid helper; refuses a setuid bwrap; nothing inside gains privileges | no setuid helper; Landlock needs `no_new_privs` | unprivileged bwrap | a hypervisor process on the host; KVM on Linux, except QEMU's slow CPU emulation |
| NixOS `programs.*` modules | packages those modules add to `environment.systemPackages` are wrapped | none; a flake-parts module that builds wrapped programs | `programs.sbox` installs the command | every NixOS module works inside the guest |
| CLI and TUI tools | opt-in, `security.flatnix.cli.<name>` | yes, its main use | yes, its main use | yes, inside the guest |
| Licence | GPL-3.0-or-later | GPL-3.0 | MIT (stated in the README) | MIT |
| Maturity | 0.3, experimental, one maintainer, mostly written by LLM agents, first release 2026-12, no outside security review | since 2025, no releases | since 2026, no releases, NixOS VM tests | since 2021, last tagged release 0.5.0 in 2024 |

### sandnix

sandnix wraps a program with [landrun][ln-readme], a front end to the
kernel's Landlock LSM, on Linux, and with `sandbox-exec` on macOS
([README][sn-readme]). Landlock restricts what a process may open and
connect to, but it creates no namespaces: the program runs in the host's
PID, mount and network namespaces and is only denied access.

- **Configuration**: `sandnixApps.<name>` in a flake-parts flake, with
  feature flags (`tty`, `nix`, `network`, `tmp`, `dbus`) and raw landrun
  paths ([options.nix][sn-options]). Four reusable modules cover `gh`,
  `git`, Haskell tooling and markitdown. A `<name>-with-args` variant
  takes extra landrun arguments at run time.
- **Store**: `features.nix`, on by default, grants read and execute on the
  whole `/nix` ([common/features.nix][sn-features]).
- **D-Bus**: `features.dbus` grants the session bus socket's path and
  `~/.local/share/keyrings` read-write, with no filter
  ([linux/features.nix][sn-linux-features]). It passes the socket with
  `--rw`; on Landlock ABI 9 and later, landrun 0.2.0 allows connecting to
  a socket only for `--unix` paths, so there the grant may not let the
  program reach the bus.
- **Host sockets**: landrun restricts connecting to the host's Unix sockets
  by path only on kernels with Landlock ABI 9 or later
  ([landrun README][ln-readme]). On older kernels a sandnix program can
  connect to the session bus and other host sockets it can name, whether
  or not `features.dbus` is set. Abstract sockets and signals are scoped
  from Landlock ABI 6 (Linux 6.12).
- **Network**: `features.network` lifts all network restrictions. Without
  it landrun denies TCP bind and connect (Linux 6.7 and later) and UDP
  (Landlock ABI 10); on older kernels the unrestricted parts stay open.
- **Where it is stronger than flatnix**: it needs no user namespaces, so
  it works where unprivileged user namespaces are turned off, which flatnix
  needs ([security-tradeoffs.md 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)).
  It also runs on macOS, and its Linux wrapper is a short shell script
  around landrun.
- **Where flatnix differs**: flatnix puts the app in its own mount and PID
  namespaces with only its closure, filters D-Bus and adds seccomp,
  and does all of it without per-app configuration. sandnix is aimed at
  terminal programs and coding agents you configure one by one.

### sbox

sbox turns your shell into a sandbox for the current project: the project
directory stays writable, most of the rest of the system is hidden, and
your shell, rc files, history, git configuration and every program on
`$PATH` come along ([README][sb-readme]). It runs bubblewrap with new PID,
IPC, UTS and cgroup namespaces inside a user and network namespace made
with `unshare`, and `pasta` for networking ([sbox.nix][sb-nix]).

- **Configuration**: `programs.sbox` in a NixOS or Home Manager module.
  The options are baked into the `sbox` command; flags on the command line
  override them.
- **Network**: three modes. `isolated`, the default, gives the sandbox its
  own network stack through `pasta` with full internet access; `blocked`
  leaves only loopback and the port forwards; `host` shares the host's
  network. `allowedTCPPorts` forwards host ports in and `exposedTCPPorts`
  forwards sandbox ports out. A setup hook can route one sandbox through
  its own WireGuard tunnel, with an nftables filter in the sandbox's
  namespace that the code inside cannot change ([net-setup.md][sb-net]).
- **Mounts**: the whole `/nix` read-only, GPU devices and `/dev/kvm`, the
  Wayland socket, and PipeWire and PulseAudio with `allowAudio`. Nothing
  from D-Bus or X11 is mounted ([sbox.nix][sb-nix]).
- **State**: each session's `$HOME` and `/tmp` are kept on disk and can be
  resumed, or the sandbox can be tmpfs-only (`--ephemeral`).
- **Where it is stronger than flatnix**: network control (its own stack,
  port forwards, a per-sandbox VPN), and a workflow built for working in a
  project with untrusted code: one command, your own tools, the project
  writable.
- **Where flatnix differs**: sbox sandboxes a shell session, not each app,
  and gives no seccomp filter, no portal identity and no D-Bus. A GUI app
  started from it shares the project sandbox with everything else started
  there. flatnix gives each GUI app its own sandbox, and for terminal
  programs offers `security.flatnix.cli.<name>`
  ([`cli-sandbox.md`](cli-sandbox.md)), which is per program, not per
  project.

### microvm.nix

microvm.nix builds a NixOS system and runs it on one of eight hypervisors,
such as QEMU, cloud-hypervisor, firecracker or crosvm
([README][mv-readme]). It describes itself as a more isolated alternative
to `nixos-container`. The trade-off is different from every bubblewrap
tool on this page, flatnix included:

- **Kernel**: the guest has its own kernel. A kernel exploit in the guest
  gives the attacker the guest, and the hypervisor is the next boundary.
  flatnix, like Flatpak and the other tools here, shares the host's
  kernel; its seccomp filter reduces that surface but does not remove
  it ([`security-tradeoffs/01-kernel-surface.md`](security-tradeoffs/01-kernel-surface.md)).
  **Against kernel exploits, a VM is stronger than flatnix.**
- **Cost**: every VM has a fixed memory allocation, 512 MB by default,
  that can be shrunk with a balloon device, and boots its own system.
  flatnix adds a few MiB next to the app and well under a second at launch
  ([`performance.md`](performance.md#results)).
- **Desktop integration**: `microvm.graphics.enable` gives the guest a
  virtio-gpu display ([options.nix][mv-options]); the project's example
  runs `wayland-proxy-virtwl` in the guest so its apps draw on the host's
  Wayland compositor ([graphics.nix][mv-graphics]). The host's portals,
  file chooser, notifications, D-Bus services and sound are not reachable
  unless you forward them yourself. flatnix keeps those through the
  portals and its D-Bus filter.
- **Files**: the guest gets volumes (block devices) or shares (9p or
  virtiofs) that you declare. Its store is either its own image or the
  host's whole `/nix/store`, shared read-only ([shares.md][mv-shares]).
- **Configuration**: one NixOS configuration per VM. Every NixOS module
  works inside, but nothing is automatic: you decide which apps go in which
  VM.
- **Requirements**: KVM on Linux; on macOS, vfkit or QEMU with
  Hypervisor.framework. Only QEMU can emulate the CPU without them, much
  more slowly.

The two can be combined: flatnix inside a microvm.nix guest sandboxes that
guest's apps from each other. That combination has not been tested.

## nix-bwrapper's Flatpak manifest import and flatnix

nix-bwrapper's `flatpak.manifestFile` is the closest thing to what flatnix
does: it takes an app's Flatpak permissions and applies them to the nixpkgs
build. The two do it differently ([flatpak.nix][nb-flatpak]).

**What nix-bwrapper does.** You fetch the app's manifest from its Flathub
repository yourself, pinned by hash, and pass it to `mkBwrapper`. At build
time the module reads the manifest's `finish-args` and sets its own
options from them:

- `--share=network` and `--share=ipc` (and their `--unshare` forms);
- the `pulseaudio`, `pipewire` and `cups` sockets;
- `--filesystem` entries that end in `:ro`, `:rw` or `:create`, with the
  `home/` and `xdg-*` prefixes resolved; entries under `host/`,
  `host-os/` and `host-etc/` are skipped;
- `--persist`, `--env`, `--talk-name`, `--own-name`, `--call-name`,
  `--system-talk-name` and `--system-call-name`.

Other `finish-args` are not read by `flatpak.nix`: `--device`, the display
sockets, `--allow` (which changes Flatpak's seccomp filter), and
`--filesystem` entries without a suffix, which Flatpak reads as
read-write. Those stay at whatever the rest of your nix-bwrapper
configuration sets.

**What flatnix does.** It reads Flathub's built `metadata` file for every
app, from Flathub's signed repository summary, not the manifests
([`db/README.md`](../db/README.md#source-the-ostree-summary-not-manifests)).
Manifests can be templated, have their `finish-args` rewritten, or inherit
from base apps, so the metadata is what Flatpak itself applies. The
database is vendored, refreshed by a weekly pull request, and holds about
4,200 apps. flatnix matches each installed GUI package to an entry by its
desktop and metainfo IDs and a curated alias table. It applies the entry
with Flatpak's semantics (devices, sockets, filesystems including
unsuffixed entries, bus policies, `--allow`, environment), except for
host-escape grants, which it drops
([trade-off 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
It puts the app on Flatpak's seccomp filter for those `--allow` flags.

**Where nix-bwrapper is better.**

- **Per-app control.** You choose which apps are sandboxed, pin each
  app's manifest yourself, and can then set any nix-bwrapper option on
  top, down to per-method D-Bus rules. flatnix decides from package
  metadata which packages are apps, and its per-app settings are Flatpak
  override syntax ([Per-app overrides](configuration.md#per-app-overrides)).
- **No database.** Nothing large is vendored and nothing has to match a
  package to a Flathub entry: you name the manifest. flatnix's matching
  can go wrong, which is why a match is adopted only when a second signal
  of the package corroborates it, its broad grants are applied only with a
  third or the user's `appId`, and a refresh lists every changed mapping
  for review ([`db/README.md`](../db/README.md#what-is-verified-and-what-is-not)).
- **Separate X11 server.** nix-bwrapper's `xwayland-satellite` per
  sandbox, described [above](#x11-isolation), applies to imported apps
  too.

**Where flatnix differs.**

- **The whole system by default.** One option sandboxes every GUI package
  in the declarative package lists, including packages that NixOS
  `programs.*` modules add. With nix-bwrapper, an app you did not wrap runs
  unsandboxed.
- **The Flathub database for every app.** Every app on Flathub gets its
  Flathub permissions without per-app configuration, and the permissions
  move with Flathub's: a refresh that widens an app's sandbox is reported
  on activation ([Permission changes between generations](updates.md#2-permission-changes-between-generations)).
  A pinned manifest stays as it was until you update it, which is also an
  advantage when you want nothing to change.
- **Flatpak's seccomp and portal identity.** flatnix generates Flatpak's
  own filter, per the app's `--allow` flags, and writes the full
  `/.flatpak-info` and instance directory, so portals and `flatpak ps` see
  the app as a Flatpak ([Portal identity](#portal-identity)). nix-bwrapper
  uses one ported filter for every app and writes a minimal
  `/.flatpak-info`.
- **Host-escape grants are dropped.** flatnix does not apply grants that
  amount to running code on the host, even when Flathub's entry has them:
  talking to `org.freedesktop.Flatpak` or `org.freedesktop.systemd1`,
  desktop-shell services, the unfiltered `session-bus` and `system-bus`
  sockets, container and compositor IPC sockets, and write access to
  autostart and other places host programs run code from
  ([trade-off 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
  nix-bwrapper's import copies the manifest's bus names as they are, so a
  manifest with `--talk-name=org.freedesktop.Flatpak` keeps that name.

Both share one weakness: Flathub's permissions were written for Flathub's
build of the app, not for the nixpkgs one
([`flatpak-comparison.md`](flatpak-comparison.md#summary)).

## Where flatnix differs from all of them

- It is automatic: no per-app configuration for most apps matched on
  Flathub; some need one setting ([Will it work for me?](faq.md#will-it-work-for-me)).
- It applies Flathub's permissions, with Flatpak's semantics, to nixpkgs
  builds, and uses Flatpak's seccomp filters and instance layout, so
  portals and `flatpak ps` treat the app as a Flatpak. nix-bwrapper's
  manifest import comes closest
  ([nix-bwrapper's Flatpak manifest import and flatnix](#nix-bwrappers-flatpak-manifest-import-and-flatnix)).
- It mounts only the app's store closure. jail.nix does too by default,
  and a microvm.nix guest with its own store image holds only the guest's
  closure. nixpak, nix-bwrapper, sandnix and sbox mount the whole store by
  default.

## Sources

The other tools were read at these commits or tags. Every claim about
them above links to one of these files.

| tool | revision |
|---|---|
| nixpak | [`376c738`][np-tree] (2026-12-10) |
| nix-bwrapper | [`0d62c9e`][nb-tree] (2026-12-15) |
| jail.nix | [`7cd53ac`][jn-tree] (2026-09-08) |
| nix-flatpak | [`0265678`][nf-tree] (2026-10-10) |
| sandnix | [`0a05a4f`][sn-tree] (2026-04-30) |
| landrun | tag [`v0.2.0`][ln-tree], the version in the nixpkgs below |
| sbox | [`b0652b3`][sb-tree] (2026-10-08) |
| microvm.nix | [`030f225`][mv-tree] (2026-12-18) |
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
[sn-tree]: https://github.com/srid/sandnix/tree/0a05a4fbdf0fc98157a4efd6f4738fd1c2d995a8
[sn-readme]: https://github.com/srid/sandnix/blob/0a05a4fbdf0fc98157a4efd6f4738fd1c2d995a8/README.md
[sn-options]: https://github.com/srid/sandnix/blob/0a05a4fbdf0fc98157a4efd6f4738fd1c2d995a8/modules/flake-parts/sandnix/options.nix
[sn-features]: https://github.com/srid/sandnix/blob/0a05a4fbdf0fc98157a4efd6f4738fd1c2d995a8/modules/flake-parts/sandnix/common/features.nix
[sn-linux-features]: https://github.com/srid/sandnix/blob/0a05a4fbdf0fc98157a4efd6f4738fd1c2d995a8/modules/flake-parts/sandnix/linux/features.nix
[ln-tree]: https://github.com/Zouuup/landrun/tree/v0.2.0
[ln-readme]: https://github.com/Zouuup/landrun/blob/v0.2.0/README.md
[sb-tree]: https://github.com/DavHau/sbox/tree/b0652b3249cf7db364a386c21a3393ec23ab0350
[sb-readme]: https://github.com/DavHau/sbox/blob/b0652b3249cf7db364a386c21a3393ec23ab0350/README.md
[sb-nix]: https://github.com/DavHau/sbox/blob/b0652b3249cf7db364a386c21a3393ec23ab0350/sbox.nix
[sb-net]: https://github.com/DavHau/sbox/blob/b0652b3249cf7db364a386c21a3393ec23ab0350/docs/net-setup.md
[mv-tree]: https://github.com/microvm-nix/microvm.nix/tree/030f2256cafaefee7b3545829b563a4ac86244dc
[mv-readme]: https://github.com/microvm-nix/microvm.nix/blob/030f2256cafaefee7b3545829b563a4ac86244dc/README.md
[mv-options]: https://github.com/microvm-nix/microvm.nix/blob/030f2256cafaefee7b3545829b563a4ac86244dc/nixos-modules/microvm/options.nix
[mv-graphics]: https://github.com/microvm-nix/microvm.nix/blob/030f2256cafaefee7b3545829b563a4ac86244dc/examples/graphics.nix
[mv-shares]: https://github.com/microvm-nix/microvm.nix/blob/030f2256cafaefee7b3545829b563a4ac86244dc/doc/src/shares.md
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
