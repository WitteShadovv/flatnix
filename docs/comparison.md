# flatnix compared with other sandboxes on NixOS

This page compares flatnix with nixpak, nix-bwrapper, jail.nix,
`programs.firejail`, Flatpak and plain nixpkgs packages. It also covers three
tools of a different kind: sandnix, sbox and microvm.nix.

flatnix is the automatic one. You set one option, and the GUI apps in your
package lists are sandboxed with the permissions Flathub lists for them. Some
kinds of programs [stay out](flatpak-comparison.md#what-stays-unsandboxed). Most
apps need no configuration, and
[some need one setting](faq.md#will-it-work-for-me). It can also sandbox
[only the apps you list](configuration.md#sandbox-only-some-apps). The other tools ask you to
pick each app or to install it from somewhere else. In return you get more
control, reviewed builds or stronger isolation, depending on the tool.

[`flatpak-comparison.md`](flatpak-comparison.md) compares flatnix with Flatpak
alone in more depth.

## How this was checked

The flatnix column describes the `development` branch. The other tools were
read from their source or manual at the versions in [Sources](#sources) and
were not run. "Not found" means that the source at that version has no such
feature.

## The baseline: plain nixpkgs, no sandbox

A package from nixpkgs runs as your user with no sandbox. It can:

- read and write every file you can, including `~/.ssh`, your browser profiles
  and your shell's start-up files
- talk to every service on your session bus, and to the system bus as far as
  its policies allow
- read the input and windows of other X11 apps
  ([trade-off 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence))
- use your network and reach services on your machine and LAN
  ([6.6](security-tradeoffs/06-host-exposure.md#66-apps-with-the-network-reach-services-on-the-hosts-loopback))
- record from the microphone
  ([6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket))
- read all of `/nix/store`

The same goes for every program flatnix
[leaves unsandboxed](flatpak-comparison.md#what-stays-unsandboxed). In return
there is nothing to configure and no sandbox that can break an app.

## Overview

| | flatnix | nixpak | nix-bwrapper | jail.nix | `programs.firejail` | Flatpak (+ nix-flatpak) |
|---|---|---|---|---|---|---|
| What it sandboxes | nixpkgs packages | nixpkgs packages | nixpkgs packages | nixpkgs packages and any executable | any executable | Flatpak builds, usually from Flathub |
| Opt-in or automatic | automatic for GUI packages in the package lists, with [exceptions](flatpak-comparison.md#what-stays-unsandboxed) and an opt-out per app. Opt-in per app with [`onlyListedApps`](configuration.md#sandbox-only-some-apps). | opt-in per package | opt-in per package | opt-in per package | opt-in per binary | every installed Flatpak |
| Where permissions come from | Flathub's database, matched by app ID. Unknown apps get a strict profile. | your configuration and a few presets | your configuration, presets or a Flatpak manifest per app | your configuration | firejail's profile for the program or its default profile | the app's manifest, reviewed on Flathub |
| seccomp | Flatpak's filters, byte-identical on x86_64 and aarch64 (compared at build time, run on x86_64) | not found | a filter ported from Flatpak's | none by default, you can add your own | firejail's filter, which its default profile and many others turn on | yes |
| D-Bus filtering | per name, with Flatpak's rules | per name and method | per name and method | per name and method | per name and method with `--dbus-user=filter` | per name |
| Portal identity | Flatpak's full `/.flatpak-info` and instance directory. Wayland security context where the compositor has it (GNOME doesn't). | a generated `/.flatpak-info`, no security context | a minimal `/.flatpak-info`, no security context | not found | not found | native |
| `/nix/store` | only the app's closure | the whole store by default, closure as an option | the whole store | only the closure | the host's files, narrowed by the profile | none, except with `filesystems=host` |
| X11 | the host's X server. Hidden from apps that also speak Wayland. For apps with the network that needs Landlock and Linux 6.12. | the host's X server | a separate `xwayland-satellite` per sandbox | the host's X server or `xwayland-satellite` in the jail | the host's X server, or a Xephyr window with `--x11` | the host's X server. Withheld on Wayland for `fallback-x11` only. |
| Network | the host's or none. A private one through `pasta` is opt-in per app. | on by default, `pasta` for a separate stack | its own namespace by default, the host's with the desktop preset | none by default | the host's, `--net=none`, or bridge and macvlan interfaces | the host's or none |
| setuid | none, and a setuid bwrap is refused | none | none | none | firejail itself is setuid root | none inside the sandbox |
| NixOS `programs.*` modules | packages they add to `environment.systemPackages` are wrapped | use the wrapped package yourself | use the wrapped package yourself | none | `wrappedBinaries` | `services.flatpak` |
| CLI and TUI tools | opt-in, `security.flatnix.cli.<name>` | yes | yes (devshell preset) | yes | yes | Flatpak apps only |
| Licence | GPL-3.0-or-later | EUPL-1.2 | GPL-3.0 | GPL-3.0 | GPL-2.0 | LGPL-2.1-or-later (nix-flatpak: Apache-2.0) |
| Maturity | 0.5, first release December 2026 ([status](../README.md#status-and-limits)) | since 2022 | since 2024, versioned releases | since 2025 | first release 2014 | years of use on many distributions, outside security research |

[The rows in detail](#the-rows-in-detail) has the sources.

## Where the others are stronger

- **Reviewed builds and signed identity: Flatpak.** Reviewers look at a
  Flathub app's manifest, and its app ID is tied to the signed remote it came
  from. flatnix applies those permissions to a different build. It takes the
  app ID from [what the package says](flatpak-comparison.md#app-identity).
- **Years of use: Flatpak, firejail, nixpak.** Flatpak has a CVE process and 35
  CVEs in its NEWS, most of them reported by outside researchers. firejail has
  been released since 2014 and nixpak has been developed since 2022. flatnix's
  first release was in December 2026.
- **Nothing to break: plain nixpkgs.** Some apps need a setting under flatnix,
  such as Steam and some X11 apps ([tested apps](tested-apps.md)). The app
  matrix has also found apps that the sandbox broke until flatnix was fixed
  ([changelog](../CHANGELOG.md)).
- **X11 apps: nix-bwrapper, jail.nix.** They can give each sandbox its own
  `xwayland-satellite`, which keeps X11 apps apart. nix-bwrapper's desktop
  preset does it by default and jail.nix has it as the `xwayland` combinator.
  flatnix gives X11 apps the host's X server.
- **Network: sbox.** Each sandbox has its own network stack by default, with
  port forwards and an optional WireGuard tunnel. flatnix's private network is
  opt-in and has neither.
- **Kernel isolation: microvm.nix.** A guest with its own kernel withstands a
  kernel exploit that breaks every namespace sandbox on this page. The attacker
  then also needs a hypervisor bug. It costs memory, boot time and desktop
  integration.
- **No user namespaces: sandnix.** Landlock works where unprivileged user
  namespaces are turned off. flatnix needs them. sandnix also runs on macOS.
- **Working in a project: sbox.** One command gives you a sandboxed shell with
  your own tools and a writable project directory.
- **D-Bus rules per method: nixpak, nix-bwrapper, jail.nix, firejail.** flatnix
  filters by bus name, as Flatpak does.
- **Control: nixpak, nix-bwrapper, jail.nix.** They sandbox exactly what you
  configure. flatnix decides from package metadata what a GUI app is. A
  package can carry [signals that leave it unsandboxed](flatpak-comparison.md#what-stays-unsandboxed),
  such as the files of a system component. The report lists every such
  decision.

## Threat model: what each protects against

This is what a malicious or compromised app can still do with each tool's
defaults. "Not checked" means that this page has no source for it.

| An app tries to | plain nixpkgs | flatnix | nixpak, nix-bwrapper, jail.nix | `programs.firejail` | Flatpak |
|---|---|---|---|---|---|
| read `~/.ssh` or other files in your home | can | only with a `home` or `host` grant, which 32 of the 80 popular apps measured have | only what you bind | the default profile hides `~/.ssh` and other listed secrets but not the rest of your home. Many programs have a stricter profile. | only with a `home` or `host` grant |
| read other apps' input and windows through X11 | can, on an X server | an app with X11 can. Fewer apps get X11 than under Flatpak, which for apps with the network needs Landlock. An X server on TCP stays reachable. | nixpak: can if you bind the host's X server. nix-bwrapper and jail.nix's `xwayland`: a separate X server per sandbox. | can, unless you use `--x11` together with a network namespace | an app with `--socket=x11` can |
| call D-Bus services | every name | filtered by name. Names that lead out of the sandbox are not taken from Flathub. | filtered by name and method, as you configure | filtered by name and method with `--dbus-user=filter` | filtered by name |
| exploit a kernel bug | can | shared kernel, Flatpak's seccomp filter, io_uring allowed by default | shared kernel. nix-bwrapper has a seccomp filter, none was found in nixpak, jail.nix has none by default. | shared kernel, seccomp filter in the default profile and many others, firejail itself is setuid root | shared kernel, seccomp filter |
| send your data over the network | can | about 85 % of the popular apps measured [have the network](confinement.md#summary). A private network without loopback or LAN is opt-in. | as you configure. nixpak: on by default. | not checked for the default. `--net=none` turns it off. | apps with `--share=network` can |
| record from the microphone | can | an app with the PulseAudio socket can, as under Flatpak | not checked | not checked | an app with `--socket=pulseaudio` can |
| capture the screen or inject input through Wayland | can | not under sway (VM-tested). Other compositors with the security context decide what to hide. Can on wlroots compositors without it. | as you configure, no security context | not checked | same as flatnix |
| pose as another app to get its grants and data | not applicable | can, if a package sets all the signals of that app's Flathub ID | not applicable, you name the grants | not applicable | only from a remote you added. Flathub [reviews submissions][fh-submit]. |
| read passwords from your unlocked keyring | can | an app with a Secret Service grant can, as under Flatpak. [About 5 % of Flathub entries have one.](security-tradeoffs/04-identity-permissions-and-data.md#418-secret-service-access-every-unlocked-password-as-under-flatpak) | only with a grant of the name | not checked | an app with `--talk-name=org.freedesktop.secrets` can |

None of these tools protects you from malicious code in the build itself. They
confine a program when it runs and don't review it. flatnix trusts nixpkgs'
build and [the Flathub database it ships](security-tradeoffs/04-identity-permissions-and-data.md#41-the-flathub-database-trust-model).
Only a virtual machine such as [microvm.nix](#microvmnix) adds a boundary
against kernel exploits.

More about flatnix's column:

- **Keys.** An app whose Flathub ID flatnix can't confirm loses its broad
  grants. It keeps the `ssh-auth` socket (about 90 Flathub entries), the
  `gpg-agent` socket (about 30) and raw input devices (about 50). With
  `ssh-auth` it can use your SSH keys without reading `~/.ssh`
  ([4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
- **X11.** Flatpak withholds the X11 socket in a Wayland session from apps with
  `fallback-x11`. flatnix does the same for about 230 Flathub apps that ask
  for both `wayland` and `x11`, unless the build shows that the app needs X11.
  An app with the network can still reach the X server's abstract socket
  unless Landlock blocks it. That takes Linux 6.12, Landlock in `lsm=` and a
  bwrap that isn't setuid. Otherwise the launcher warns. `x11 = "deny"` or
  `landlock = "require"` refuse to start the app instead
  ([2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)).
- **X11 over TCP.** An X server that listens on TCP, for example through
  `ssh -X`, is reachable for every app with the network. `x11 = "deny"` doesn't
  change that ([2.2](security-tradeoffs/02-display.md#22-x11-over-tcp)).
- **Kernel.** Landlock is access control. It doesn't reduce the kernel code an
  app can reach. io_uring gets around the seccomp filter's argument rules.
  `hardening.ioUring = "deny"` blocks it
  ([1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)).
  About 50 Flathub entries use the `multiarch` filter, which filters no socket
  families and allows `modify_ldt`
  ([1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)).
  About 3,700 of the 4,200 Flathub entries can reach the GPU drivers' kernel
  code, and so can the strict profile.
- **Wayland.** Without the security context an app gets the raw Wayland socket,
  as under Flatpak. GNOME's compositor is one example. On a wlroots compositor
  without it, that socket offers screen capture, clipboard control and virtual
  input ([2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
- **Posing as another app.** A package that does this also gets the other app's
  `~/.var/app/<id>` data and stored portal permissions. The claim is visible in
  the package's Nix expression
  ([4.5](security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id)).

flatnix's full model is in [`SECURITY.md`](../SECURITY.md#threat-model) and
[the comparison with Flatpak](flatpak-comparison.md#threat-model).

## Maintenance cost

| | plain nixpkgs | flatnix | nixpak, nix-bwrapper, jail.nix | `programs.firejail` | Flatpak (+ nix-flatpak) |
|---|---|---|---|---|---|
| Work per app | none | none for most apps, one setting for some | you write each app's sandbox or start from a preset or (nix-bwrapper) a manifest you pin | list the binary | none |
| What you update | nixpkgs | nixpkgs and the flatnix input, which brings the Flathub database | nixpkgs, the wrapper's input, your own configuration and any pinned manifest | nixpkgs and profiles you wrote yourself | the Flatpaks and their runtimes |
| What can break on an update | the app itself | an app that changes its wrapper or desktop files, or a wrong or lost Flathub match | a sandbox you wrote can miss a path the new version needs | not checked | not checked |
| Added cost | none | about 10 % more evaluation time and memory, 50 to 75 ms per warm launch, a few MiB of memory per app ([numbers](performance.md#results)) | not measured | not measured | runtimes, downloaded next to nixpkgs |

A person reviews each weekly update of the Flathub database
([`db/README.md`](../db/README.md)). When an update widens an app's
permissions, activation
[tells you](updates.md#2-permission-changes-between-generations). The weekly
[app matrix](app-matrix.md) starts popular apps to catch those that
stop working.

## The rows in detail

### Opt-in per package or automatic

- **flatnix** wraps every GUI package in `environment.systemPackages`,
  `users.users.<name>.packages` and Home Manager's `home.packages`. You can
  [leave one out](configuration.md#common-tasks) or
  [list the apps to wrap](configuration.md#sandbox-only-some-apps). It doesn't wrap packages that
  are [started by store path or installed imperatively](configuration.md#packages-installed-through-other-options).
- **nixpak** needs one `mkNixPak` call per app ([README][np-readme]). Its
  module `security.nixpak.apps` adds the apps to `environment.systemPackages`
  ([nixpak-nixos-module.nix][np-nixos]).
- **nix-bwrapper** needs one `mkBwrapper` call per app. Its NixOS module only
  adds the overlay ([getting-started.md][nb-start]).
- **jail.nix** uses `jail <name> <package> [ combinators ]` per program
  ([README][jn-readme]).
- **firejail** wraps the binaries in `programs.firejail.wrappedBinaries`
  ([firejail.nix][nx-firejail]).
- **Flatpak** sandboxes every app it installs. nix-flatpak installs them from
  `services.flatpak.packages` ([README][nf-readme]).

### Where the permissions come from

- **flatnix** matches a package to a Flathub app through its metainfo, desktop
  file IDs and an alias table (`lib/data/aliases.json`). A second signal has to
  agree: a program name, the package name or the homepage. Broad grants need
  three signals or your `apps.<name>.appId`. Unknown apps get a window and the
  GPU but no network, host files or bus names. flatnix drops
  [a finite list of grants](flatpak-comparison.md#what-a-package-can-claim) that
  run code on the host.
- **nixpak** uses what you write. It has presets for seven apps
  ([contrib/presets][np-presets]).
- **nix-bwrapper** uses what you write, with a `desktop` and a `devshell`
  preset. It can also
  [import a Flatpak manifest](#nix-bwrappers-flatpak-manifest-import-and-flatnix).
- **jail.nix** starts from minimal permissions that you extend with
  combinators ([base-permissions.nix][jn-basep], [base.nix][jn-base]).
- **firejail** has a profile per program in `~/.config/firejail` or
  `/etc/firejail` and a restrictive default
  ([default.profile][fj-default], [firejail(1)][fj-man]).
- **Flatpak** uses the app's `finish-args`. Volunteers
  [review submissions][fh-submit] to Flathub.

### seccomp

- **flatnix** generates its filters from a port of Flatpak's `setup_seccomp()`
  and compares them byte for byte with what `flatpak run` passes to bwrap
  ([`seccomp/README.md`](../seccomp/README.md)). The `seccomp-behaviour` check
  runs every filter under bwrap.
- **nixpak** passes no `--seccomp` argument ([launch.nix][np-launch]).
- **nix-bwrapper** ports the blocklist of `setup_seccomp()`
  ([setup-seccomp.c][nb-seccomp], [build-fhsenv-bubblewrap][nb-fhs]).
- **jail.nix** passes a filter you supply with `add-seccomp`
  ([add-seccomp.nix][jn-seccomp]).
- **firejail** blocks a default list of system calls. Its default profile and
  many others turn this on and `--seccomp` adds it elsewhere
  ([firejail(1)][fj-man]).
- **Flatpak** documents "Limited syscalls" ([sandbox permissions][fp-perms]).

### D-Bus filtering

All of them use `xdg-dbus-proxy`.

- **flatnix** runs it in its own bwrap with
  [Flatpak's rules](flatpak-comparison.md#same-as-flatpak), which work per bus
  name.
- **nixpak** ([dbus.nix][np-dbus]), **nix-bwrapper** ([dbus.nix][nb-dbus]) and
  **jail.nix** ([dbus.nix][jn-dbus]) can also restrict which methods an app may
  call. That is finer than flatnix and Flatpak.
- **firejail** can do both with `--dbus-user=filter`. It has `.talk`, `.own` and
  `.see` per name and `.call` and `.broadcast` per method
  ([firejail(1)][fj-man]).

### Portal identity

Portals recognise a sandboxed app by its `/.flatpak-info`. Compositors can
recognise it through the Wayland security context.

- **flatnix** writes the full `/.flatpak-info` and the instance directory, so
  `flatpak ps` lists the app. It uses the security context where the compositor
  has it and otherwise
  [binds the raw socket](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket),
  as Flatpak does. `vm-wayland` checks that sway hides its privileged features
  from the app. `vm-sandbox` checks the document portal.
- **nixpak** writes a `/.flatpak-info` with the app ID `com.nixpak.<Name>` by
  default ([flatpak-info.nix][np-info]). It can put `wayland-proxy-virtwl` in
  front of the Wayland socket ([wayland-proxy.nix][np-wl]).
- **nix-bwrapper** writes a `/.flatpak-info` with the app name and instance ID
  ([flatpak.nix][nb-flatpak]).
- No `/.flatpak-info` was found in **jail.nix** and **firejail**. No security
  context was found in any of the four.

### `/nix/store` exposure

- **flatnix** mounts the app's closure and the host's GPU, font and sound
  files, read-only. `vm-basic` checks this.
- **nixpak** binds the whole store unless you set `bindEntireStore = false`
  ([bubblewrap.nix][np-bwrap]).
- **nix-bwrapper** binds the whole store read-only
  ([build-fhsenv-bubblewrap][nb-fhs]).
- **jail.nix** binds the runtime closure
  ([bind-nix-store-runtime-closure.nix][jn-closure]).
- **Flatpak** brings its own runtime. On NixOS an app with `filesystems=host`
  sees `/nix` writable. flatnix hides it there
  ([`tests/probe/PARITY.md`](../tests/probe/PARITY.md)).

### X11 isolation

An app with X11 can read the input of every other app on the same X server.

- **flatnix** gives an app the host's X server only if it asks for it. By
  default an app that also declares Wayland gets none in a Wayland session
  ([X11 policy](flatpak-comparison.md#x11-policy)). An X11-only app shares the
  host's X server.
- **nix-bwrapper** can start a separate `xwayland-satellite` per sandbox
  ([socket.nix][nb-socket]). This is stronger than flatnix for X11-only apps.
- **jail.nix** runs `xwayland-satellite` in the jail with its `xwayland`
  combinator ([xwayland.nix][jn-xwl]). `unsafe-x11` shares the host's server
  ([unsafe-x11.nix][jn-x11]).
- **nixpak** binds the host's X11 sockets with `sockets.x11`
  ([bubblewrap.nix][np-bwrap]).
- **firejail** starts a Xephyr server with `--x11`. It needs a network
  namespace to close the host's abstract X socket. `--x11=xorg` and
  `--x11=xvfb` need a build option that nixpkgs doesn't set
  ([firejail(1)][fj-man], [RELNOTES][fj-relnotes]).
- **Flatpak** shares the host's X server for `--socket=x11`. With
  `--socket=fallback-x11` it does so only without a Wayland session. An app
  with the network can still reach the abstract socket
  ([sandbox permissions][fp-perms]).

### Network isolation

- **flatnix** gives an app the host's network or none, like Flatpak. The strict
  profile has none. Landlock keeps apps away from the host's abstract Unix
  sockets on Linux 6.12 and later. With `apps.<name>.network = "no-loopback"`
  or `"no-lan"` an app gets its own namespace through `pasta`. It can't reach
  the host's loopback then, and with `"no-lan"` no private or link-local
  address either. DNS to the host's resolver
  [stays open](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta).
  There are no port forwards and no filter by host name or port.
- **nixpak** shares the network by default. `pasta.enable` gives the app its
  own stack ([pasta.nix][np-pasta]).
- **nix-bwrapper** uses a new network namespace by default
  ([fhsenv.nix][nb-fhsenv]). Its desktop preset turns that off
  ([desktop.nix][nb-desktop]).
- **jail.nix** has no network without the `network` combinator
  ([network.nix][jn-net]).
- **firejail** has `--net=none`, bridges, macvlan and more
  ([firejail(1)][fj-man]).

### setuid

- **flatnix** refuses a setuid `bwrap`. bwrap sets `no_new_privs` before it
  starts the app ([bubblewrap.c][bw-nnp]), so setuid programs in the sandbox
  gain nothing. `/run/wrappers` is not mounted.
- **nixpak**, **nix-bwrapper** and **jail.nix** also run an unprivileged bwrap.
- **Flatpak** sets `NoNewPrivs` and gives no capabilities
  ([Sandbox mechanisms](flatpak-comparison.md#1-sandbox-mechanisms)).
- **firejail** is a setuid-root program ([firejail(1)][fj-man],
  [firejail.nix][nx-firejail]).

### NixOS `programs.*` modules

- **flatnix** wraps what a module puts into `environment.systemPackages`. Tests
  cover `programs.steam` (`vm-steam-fhs`) and `programs.firefox` (`vm-compat`).
  `programs.thunderbird` and Home Manager's `programs.firefox` are checked at
  evaluation. A package that a module starts by store path is not wrapped. Use
  [`config.security.flatnix.wrapPackage`](configuration.md#packages-installed-through-other-options)
  there.
- **nixpak**, **nix-bwrapper** and **jail.nix** document no integration. You use
  the wrapped package where you need it.
- **`programs.firejail`** and nix-flatpak's `services.flatpak` are modules
  themselves.

### CLI and TUI tools

- **flatnix** leaves terminal programs alone unless you set up
  [`security.flatnix.cli.<name>`](cli-sandbox.md).
- **nixpak** ([busybox.nix][np-busybox]), **nix-bwrapper**
  ([devshell.nix][nb-devshell]), **jail.nix** and **firejail** sandbox any
  executable.

### Maintainers, licence, maturity

- **flatnix**: 0.1.0 came out in December 2026. The VM tests run on x86_64 only
  ([Platforms](compatibility.md#platforms-and-nixos-releases)).
- **nixpak**: GitHub organisation `nixpak`, first commit 2022-06, EUPL-1.2
  ([LICENSE][np-license])
- **nix-bwrapper**: first commit 2024-02, releases on FlakeHub, NixOS VM tests,
  GPL-3.0 ([README][nb-readme])
- **jail.nix**: first commit 2025-04, a test suite, GPL-3.0
  ([README][jn-readme])
- **firejail**: first release 2014 ([RELNOTES][fj-relnotes]), GPL-2.0
  ([COPYING][fj-copying])
- **Flatpak**: a security process with outside reporters, LGPL-2.1-or-later
- **nix-flatpak**: first commit 2023-10, Apache-2.0 ([README][nf-readme])

First-commit dates come from each repository's git history.

## Tools of a different kind: sandnix, sbox and microvm.nix

These also isolate programs on NixOS but don't wrap each app in bubblewrap.
The [overview](#overview) has the same rows for flatnix.

| | sandnix | sbox | microvm.nix |
|---|---|---|---|
| What it sandboxes | any program you name, on Linux and macOS | a shell in the current project directory and everything started from it | a whole NixOS system in a virtual machine |
| Opt-in or automatic | opt-in per program | you type `sbox`, or `direnv-sandbox` enters it for a project | one VM per definition |
| Where permissions come from | your configuration: feature flags, paths, four reusable modules | one configuration for every sandbox plus command-line flags | the guest's NixOS configuration and the shares, volumes and interfaces you declare |
| seccomp | not found | not found | not applicable, the guest has its own kernel |
| D-Bus filtering | none. `features.dbus` grants the session bus without a filter. | no bus socket is mounted | the guest has its own buses |
| Portal identity | not found | not found | not applicable, the host's portals are not reachable |
| `/nix/store` | the whole `/nix` by default | the whole `/nix`, read-only | the guest's own store image or the host's whole store, read-only |
| X11 | no display handling. Landlock blocks abstract sockets from Linux 6.12 on. The socket in `/tmp/.X11-unix` stays reachable before Landlock ABI 9. | no X11 socket is mounted. With `network = "host"` the abstract X socket is reachable if the server listens on it. | a virtual GPU, the host's X server is not shared |
| Network | the host's. Without `features.network`, Landlock denies TCP (Linux 6.7 and later) and UDP (Landlock ABI 10). | its own stack through `pasta` by default, `blocked` or `host`, port forwards, a WireGuard tunnel per sandbox | none, tap interfaces or user networking |
| setuid | none, Landlock needs `no_new_privs` | none | a hypervisor process on the host with KVM on Linux |
| NixOS `programs.*` modules | none, but a flake-parts module builds wrapped programs | `programs.sbox` installs the command | every NixOS module works in the guest |
| CLI and TUI tools | yes, its main use | yes, its main use | yes, in the guest |
| Licence | GPL-3.0 | MIT (stated in the README) | MIT |
| Maturity | since 2025, no releases | since 2026, no releases, NixOS VM tests | since 2021, last tagged release 0.5.0 in 2024 |

### sandnix

sandnix wraps a program with [landrun][ln-readme], a front end to the kernel's
Landlock, and with `sandbox-exec` on macOS ([README][sn-readme]). It creates no
namespaces. The program runs in the host's namespaces and is only denied
access.

- You configure `sandnixApps.<name>` in a flake-parts flake with feature flags
  (`tty`, `nix`, `network`, `tmp`, `dbus`) and landrun paths
  ([options.nix][sn-options]). There are modules for `gh`, `git`, Haskell tools
  and markitdown. A `<name>-with-args` variant takes extra landrun arguments.
- `features.nix` is on by default and grants read and execute on all of `/nix`
  ([common/features.nix][sn-features]).
- `features.dbus` grants the session bus socket and `~/.local/share/keyrings`
  read-write ([linux/features.nix][sn-linux-features]). It uses `--rw`, but on
  Landlock ABI 9 and later landrun 0.2.0 only allows connecting to `--unix`
  paths. The grant may not reach the bus there.
- On kernels before Landlock ABI 9, a program can connect to the session bus
  and other host sockets even without `features.dbus`
  ([landrun README][ln-readme]). Abstract sockets and signals are scoped from
  ABI 6 on (Linux 6.12).
- `features.network` lifts all network restrictions. Without it, the parts an
  older kernel can't restrict stay open.

It is stronger than flatnix where unprivileged user namespaces are
[turned off](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces).
Its Linux wrapper is a short shell script around landrun. flatnix gives an app
its own mount and PID namespaces with only its closure, filters D-Bus and adds
seccomp. sandnix is aimed at terminal programs that you configure one by one.

### sbox

sbox turns your shell into a sandbox for the current project. The project stays
writable and most of the system is hidden. Your shell, rc files, history, git
configuration and the programs on `$PATH` come along ([README][sb-readme]). It
uses bubblewrap, `unshare` and `pasta` ([sbox.nix][sb-nix]).

- You configure `programs.sbox` in a NixOS or Home Manager module. Flags on the
  command line override it.
- The network has three modes. `isolated` is the default and gives full
  internet access through `pasta`. `blocked` leaves loopback and the port
  forwards. `host` shares the host's network. `allowedTCPPorts` forwards host
  ports in and `exposedTCPPorts` forwards sandbox ports out. A setup hook can
  send one sandbox through its own WireGuard tunnel, with a filter that the
  code inside can't change ([net-setup.md][sb-net]).
- It mounts all of `/nix` read-only, GPU devices, `/dev/kvm` and the Wayland
  socket. `allowAudio` adds PipeWire and PulseAudio. It mounts nothing from
  D-Bus or X11.
- Each session's `$HOME` and `/tmp` stay on disk so that you can resume it.
  `--ephemeral` keeps them in memory.

It is stronger than flatnix at network control and at working in a project with
untrusted code. It sandboxes a shell session and not each app, with no seccomp
filter, portal identity or D-Bus. A GUI app you start from it shares the
sandbox with everything else there. flatnix's
[CLI sandboxes](cli-sandbox.md) are per program and not per project.

### microvm.nix

microvm.nix builds a NixOS system and runs it on one of eight hypervisors such
as QEMU, cloud-hypervisor, firecracker or crosvm ([README][mv-readme]).

- **Kernel.** The guest has its own. A kernel exploit gives the attacker the
  guest, and the hypervisor is the next boundary. **Against kernel exploits, a
  VM is stronger than flatnix.** flatnix's seccomp filter only
  [reduces that surface](security-tradeoffs/01-kernel-surface.md).
- **Cost.** Each VM boots its own system and has a fixed amount of memory, 512
  MB by default. A balloon device can shrink that. flatnix adds
  [a few MiB and well under a second](performance.md#results).
- **Desktop.** `microvm.graphics.enable` gives the guest a virtio-gpu display
  ([options.nix][mv-options]). The project's example draws the guest's apps on
  the host's Wayland compositor with `wayland-proxy-virtwl`
  ([graphics.nix][mv-graphics]). Portals, notifications, D-Bus services and
  sound of the host are not reachable unless you forward them.
- **Files.** The guest gets the volumes and shares you declare. Its store is
  its own image or the host's whole `/nix/store`, read-only
  ([shares.md][mv-shares]).
- **Configuration.** You write one NixOS configuration per VM and decide which
  apps go into which.
- **Requirements.** It needs KVM on Linux. On macOS it needs vfkit, or QEMU with
  Hypervisor.framework. Only QEMU can emulate the CPU without them, much more
  slowly.

You could run flatnix in a microvm.nix guest to separate that guest's apps. No
test covers that.

## nix-bwrapper's Flatpak manifest import and flatnix

nix-bwrapper's `flatpak.manifestFile` comes closest to what flatnix does. It
also applies an app's Flatpak permissions to the nixpkgs build.

**nix-bwrapper** reads a manifest that you fetch from Flathub and pin by hash.
At build time it sets its options from these `finish-args`
([flatpak.nix][nb-flatpak]):

- `--share=network` and `--share=ipc` and their `--unshare` forms
- the `pulseaudio`, `pipewire` and `cups` sockets
- `--filesystem` entries that end in `:ro`, `:rw` or `:create`. It resolves
  `home/` and `xdg-*` and skips entries under `host/`, `host-os/` and
  `host-etc/`.
- `--persist`, `--env`, `--talk-name`, `--own-name`, `--call-name`,
  `--system-talk-name` and `--system-call-name`

It doesn't read `--device`, the display sockets, `--allow` or `--filesystem`
entries without a suffix. Flatpak treats those last ones as read-write.

**flatnix** reads the built `metadata` of every app from Flathub's signed
repository summary. Manifests can be templated or inherit from base apps, so
the metadata is what Flatpak itself applies
([`db/README.md`](../db/README.md#source-the-ostree-summary-not-manifests)). It
applies the whole entry with Flatpak's meaning, except for
[the grants it drops](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub).

nix-bwrapper is better at:

- **Control.** You choose the apps and can set any option on top, down to D-Bus
  rules per method. flatnix's settings per app use
  [Flatpak's override syntax](configuration.md#per-app-overrides).
- **Matching.** You name the manifest. flatnix has to match a package to a
  Flathub entry and can get it wrong. It therefore asks for more than one
  signal, and each database update lists changed matches for review
  ([`db/README.md`](../db/README.md#what-is-verified-and-what-is-not)).
- **X11.** Imported apps can get their own X server too.
- **Pinning.** A manifest stays as it is until you update it.

flatnix is better at:

- **Coverage.** One option covers every GUI package in the package lists,
  including those that `programs.*` modules add. With nix-bwrapper an app you
  didn't wrap runs unsandboxed.
- **Updates.** Permissions follow Flathub's. If an update widens an app's
  sandbox,
  [activation tells you](updates.md#2-permission-changes-between-generations).
- **Flatpak's own filter and identity.** Each app gets the seccomp filter for
  its `--allow` flags and the full `/.flatpak-info`. nix-bwrapper uses one
  filter for all and a minimal `/.flatpak-info`.
- **Grants that lead out of the sandbox.** flatnix drops a fixed list of them. A
  writable `home` still applies. Examples from the list are
  `org.freedesktop.Flatpak`, `org.freedesktop.systemd1`, desktop-shell services,
  the raw bus sockets, container and compositor sockets and write access to
  autostart directories. nix-bwrapper copies a manifest's bus names as they
  are.

Both apply permissions that were written for Flathub's build to a different
one.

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
[fj-default]: https://github.com/netblue30/firejail/blob/0.9.82.2/etc/profile-a-l/default.profile
[fj-man]: https://github.com/netblue30/firejail/blob/0.9.82.2/src/man/firejail.1.in
[fj-copying]: https://github.com/netblue30/firejail/blob/0.9.82.2/COPYING
[fj-relnotes]: https://github.com/netblue30/firejail/blob/0.9.82.2/RELNOTES
[nx-tree]: https://github.com/NixOS/nixpkgs/tree/a349d4b3ce421fa2a68b233bf13609665ebf0884
[nx-firejail]: https://github.com/NixOS/nixpkgs/blob/a349d4b3ce421fa2a68b233bf13609665ebf0884/nixos/modules/programs/firejail.nix
[bw-tree]: https://github.com/containers/bubblewrap/tree/v0.13.1
[bw-nnp]: https://github.com/containers/bubblewrap/blob/v0.13.1/bubblewrap.c#L2927-L2928
[fp-perms]: https://docs.flatpak.org/en/latest/sandbox-permissions.html
[fh-submit]: https://docs.flathub.org/docs/for-app-authors/submission
