# flatnix compared with other sandboxes on NixOS

This page compares flatnix with the other ways to sandbox desktop apps on
NixOS: nixpak, nix-bwrapper, jail.nix, `programs.firejail` and Flatpak
(with nix-flatpak to install Flatpaks declaratively). It then compares it
with three tools of a different kind: sandnix (Landlock instead of
namespaces), sbox (a sandboxed shell for one project) and microvm.nix
(virtual machines), and with nix-bwrapper's import of Flatpak manifests,
the feature closest to what flatnix does. It is meant to help you choose,
so it also says where the others are stronger.

The comparison with Flatpak alone, feature by feature, is in
[`flatpak-comparison.md`](flatpak-comparison.md).

## How this was checked

- flatnix: the `development` branch. Each row names the file or test that
  shows the claim.
- The other tools: read from their source or manual at the commit or tag
  given in [Sources](#sources). Nothing was taken from forum posts. "Not
  found" means the source at that commit has no such feature. It may exist
  in a later version.
- None of the other tools was run for this page. sandnix runs
  [landrun][ln-readme]. Its behaviour was read from landrun's README at
  the version in this flake's nixpkgs.

## Overview

| | flatnix | nixpak | nix-bwrapper | jail.nix | `programs.firejail` | Flatpak (+ nix-flatpak) |
|---|---|---|---|---|---|---|
| What it sandboxes | nixpkgs packages | nixpkgs packages | nixpkgs packages | nixpkgs packages and any executable | any executable | Flatpak builds, usually from Flathub |
| Opt-in or automatic | automatic for every GUI package in the declarative package lists, per-app opt-out | opt-in per package | opt-in per package | opt-in per package | opt-in per binary | every installed Flatpak |
| Where permissions come from | the Flathub permission database, matched by app ID. A strict default profile for unknown apps | your configuration and a few presets | your configuration and presets, optionally a Flatpak manifest per app | your configuration (combinators) | firejail's per-program profiles, or its default profile | the app's manifest, reviewed on Flathub |
| seccomp | Flatpak's filters, byte-identical on x86_64 and aarch64 | not found | a filter ported from Flatpak's | none by default, but you can add your own filter | firejail's filter, which its default profile and many others turn on | yes |
| D-Bus filtering | `xdg-dbus-proxy`, Flatpak's rules | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy`, per name and per method | `xdg-dbus-proxy` (`--dbus-user=filter`) | `xdg-dbus-proxy` |
| Portal identity | Flatpak's full `/.flatpak-info` and instance directory, Wayland security context | a generated `/.flatpak-info`, no Wayland security context | a minimal `/.flatpak-info`, no Wayland security context | not found | not found | native |
| `/nix/store` | only the app's closure | the whole store by default, closure only as an option | the whole store | only the closure | the host filesystem, narrowed by the profile | none, except through `filesystems=host` |
| X11 | the host's X server, withheld by default from apps that declare Wayland. Landlock keeps network apps from the abstract X socket | the host's X server | a separate `xwayland-satellite` per sandbox | the host's X server, or `xwayland-satellite` inside the jail | Xephyr, Xpra, Xvfb or Xorg's untrusted mode | the host's X server |
| Network | the host's network namespace, or none | on by default, `pasta` for a separate network stack | own namespace by default, the desktop preset shares the host's | none by default | `--net=none` or bridged/macvlan interfaces | the host's network namespace, or none |
| setuid | no setuid helper, refuses a setuid bwrap, nothing inside gains privileges | unprivileged bwrap | unprivileged bwrap | unprivileged bwrap | firejail itself is setuid root | no setuid inside the sandbox |
| NixOS `programs.*` modules | packages those modules add to `environment.systemPackages` are wrapped | none. Use the wrapped package yourself | none. Use the wrapped package yourself | none | `wrappedBinaries` | `services.flatpak` |
| CLI and TUI tools | opt-in, `security.flatnix.cli.<name>` | yes | yes (devshell preset) | yes | yes | Flatpak apps only |
| Licence | GPL-3.0-or-later | EUPL-1.2 | GPL-3.0 | GPL-3.0 | GPL-2.0 | LGPL-2.1-or-later (nix-flatpak: Apache-2.0) |
| Maturity | 0.3, first release December 2026 ([status](../README.md#status-and-limits)) | since 2022 | since 2024, semantic-version releases | since 2025 | first release 2014 | years of field use |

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
  `flatpak run` passes to bwrap ([Same as Flatpak](flatpak-comparison.md#same-as-flatpak),
  `seccomp/README.md`). The `seccomp-behaviour` check exercises every
  filter under bwrap.
- **nixpak**: no `--seccomp` argument in `modules/launch.nix` or
  `launcher/` ([launch.nix][np-launch]).
- **nix-bwrapper** compiles a filter whose blocklist is ported from
  Flatpak's `setup_seccomp()` ([setup-seccomp.c][nb-seccomp],
  [build-fhsenv-bubblewrap][nb-fhs]).
- **jail.nix**: no filter by default. The `add-seccomp` combinator passes
  a filter you supply ([add-seccomp.nix][jn-seccomp]).
- **firejail**: `--seccomp` blocks a default list of system calls. Its
  default profile and many others turn it on ([default.profile][fj-default],
  [firejail(1)][fj-man]).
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
  `org.flatpak` ([architecture](architecture.md#overview), `vm-wayland` checks that sway hides its
  privileged globals from the app, `vm-sandbox` checks the document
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
  app with `filesystems=host` sees `/nix` writable. flatnix hides it there
  ([`tests/probe/PARITY.md`](../tests/probe/PARITY.md)).

### X11 isolation

X11 has no isolation between clients of one server: an app with X11 can
read the input of every other X11 app on that server.

- **flatnix** gives an app the host's X server only when it asks for it.
  By default an app that also declares Wayland gets no X11 while a Wayland
  display exists, and Landlock stops network apps from reaching the X
  server's abstract socket ([X11 policy](flatpak-comparison.md#x11-policy),
  [`wayland-only.md`](wayland-only.md), tests `vm-x11-policy`,
  `vm-landlock`). An app that only speaks X11 still shares the host's X
  server.
- **nix-bwrapper** starts a separate `xwayland-satellite` per sandbox, so
  an X11 app sees only its own windows ([socket.nix][nb-socket]).
  **This is stronger than flatnix** for X11-only apps.
- **jail.nix**'s `xwayland` combinator runs `xwayland-satellite` inside
  the jail ([xwayland.nix][jn-xwl]). `unsafe-x11` shares the host's server
  ([unsafe-x11.nix][jn-x11]).
- **nixpak**: `sockets.x11` binds the host's X11 sockets
  ([bubblewrap.nix][np-bwrap]).
- **firejail**: `--x11=xephyr`, `xpra`, `xvfb` or `xorg`
  ([firejail(1)][fj-man]).
- **Flatpak**: the host's X server for `--socket=x11`. Network access also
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
  (`fhsenv.opts.unshareNet`, [fhsenv.nix][nb-fhsenv]). The desktop preset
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
  ([firejail(1)][fj-man], "DESCRIPTION"). The NixOS module installs it as
  a setuid wrapper ([nixpkgs firejail.nix][nx-firejail]).

### NixOS `programs.*` modules

- **flatnix** wraps what a module puts into `environment.systemPackages`.
  `programs.steam.enable` is tested this way (`vm-steam-fhs`), and
  `programs.firefox` (`vm-compat`, `eval-programs-modules`). A package
  a module runs by store path (a systemd unit's `ExecStart`) is not
  wrapped. Use `config.security.flatnix.wrapPackage` there ([Packages installed through other options](configuration.md#packages-installed-through-other-options)). `programs.thunderbird` and Home Manager's `programs.firefox` are checked at evaluation time (`eval-programs-modules`). Other `programs.*` modules have no test yet.
- **nixpak**, **nix-bwrapper** and **jail.nix** document no integration
  with `programs.*` modules: you build the wrapped package and use it
  where you need it.
- **`programs.firejail`** is itself such a module.
- **nix-flatpak** configures `services.flatpak`.

### CLI and TUI tools

- **flatnix** leaves terminal programs alone by default. CLI tools and
  coding agents are sandboxed on request with `security.flatnix.cli.<name>`
  ([`cli-sandbox.md`](cli-sandbox.md), `vm-cli`, `vm-cli-grants`).
- **nixpak** ([busybox.nix][np-busybox]), **nix-bwrapper** (the
  `devshell` preset, [devshell.nix][nb-devshell]), **jail.nix** and
  **firejail** sandbox any executable.

### Maintainers, licence, maturity

- **flatnix**: first release December 2026.
  The VM tests run on x86_64 only. CI builds aarch64 but
  starts no apps on it ([Platforms and NixOS releases](compatibility.md#platforms-and-nixos-releases), [Summary](flatpak-comparison.md#summary) in the Flatpak comparison).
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
  "Maturity caveat"). LGPL-2.1-or-later. nix-flatpak: first commit 2023-10,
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
| Opt-in or automatic | automatic for every GUI package in the declarative package lists, per-app opt-out | opt-in per program | you type `sbox`. `direnv-sandbox` can enter it when you change into a project | one VM per definition |
| Where permissions come from | the Flathub permission database, matched by app ID. A strict default profile for unknown apps | your configuration: feature flags, paths, four reusable modules | one configuration for every sandbox, plus command-line flags | the guest's NixOS configuration and the shares, volumes and interfaces you declare |
| seccomp | Flatpak's filters, byte-identical on x86_64 and aarch64 | not found | not found | not applicable: the app runs on the guest's own kernel |
| D-Bus filtering | `xdg-dbus-proxy`, Flatpak's rules | none. `features.dbus` grants the session bus socket with no filter | no bus socket is mounted | the guest has its own buses, nothing from the host |
| Portal identity | Flatpak's full `/.flatpak-info` and instance directory, Wayland security context | not found | not found. The Wayland socket is passed directly | not applicable: the host's portals are not reachable |
| `/nix/store` | only the app's closure | the whole `/nix` by default | the whole `/nix`, read-only | the guest's own store image, or the host's whole store shared read-only |
| X11 | the host's X server, withheld by default from apps that declare Wayland. Landlock keeps network apps from the abstract X socket | no display handling. Landlock blocks abstract sockets on Linux 6.12 and later, but before Landlock ABI 9 the socket in `/tmp/.X11-unix` stays reachable | no X11 socket is mounted. With `network = "host"` the abstract X socket is reachable if the server listens on it | a virtual GPU. The host's X server is not shared |
| Network | the host's network namespace, or none | the host's network. Without `features.network`, Landlock denies TCP (Linux 6.7 and later) and UDP (Landlock ABI 10) | its own network stack through `pasta` by default, `blocked` or `host`, port forwards and a per-sandbox WireGuard tunnel | none, tap interfaces, or user networking |
| setuid | no setuid helper, refuses a setuid bwrap, nothing inside gains privileges | no setuid helper. Landlock needs `no_new_privs` | unprivileged bwrap | a hypervisor process on the host. KVM on Linux, except QEMU's slow CPU emulation |
| NixOS `programs.*` modules | packages those modules add to `environment.systemPackages` are wrapped | none, only a flake-parts module that builds wrapped programs | `programs.sbox` installs the command | every NixOS module works inside the guest |
| CLI and TUI tools | opt-in, `security.flatnix.cli.<name>` | yes, its main use | yes, its main use | yes, inside the guest |
| Licence | GPL-3.0-or-later | GPL-3.0 | MIT (stated in the README) | MIT |
| Maturity | 0.3, first release December 2026 ([status](../README.md#status-and-limits)) | since 2025, no releases | since 2026, no releases, NixOS VM tests | since 2021, last tagged release 0.5.0 in 2024 |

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
  `--rw`. On Landlock ABI 9 and later, landrun 0.2.0 allows connecting to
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
  (Landlock ABI 10). On older kernels the unrestricted parts stay open.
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
  The options are baked into the `sbox` command. Flags on the command line
  override them.
- **Network**: three modes. `isolated`, the default, gives the sandbox its
  own network stack through `pasta` with full internet access. `blocked`
  leaves only loopback and the port forwards. `host` shares the host's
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
  kernel. Its seccomp filter and Landlock reduce that surface but do not
  remove it ([`security-tradeoffs/01-kernel-surface.md`](security-tradeoffs/01-kernel-surface.md)).
  **Against kernel exploits, a VM is stronger than flatnix.**
- **Cost**: every VM has a fixed memory allocation, 512 MB by default,
  that can be shrunk with a balloon device, and boots its own system.
  flatnix adds a few MiB next to the app and well under a second at launch
  ([`performance.md`](performance.md#results)).
- **Desktop integration**: `microvm.graphics.enable` gives the guest a
  virtio-gpu display ([options.nix][mv-options]). The project's example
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
- **Requirements**: KVM on Linux. On macOS, vfkit or QEMU with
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

- `--share=network` and `--share=ipc` (and their `--unshare` forms)
- the `pulseaudio`, `pipewire` and `cups` sockets
- `--filesystem` entries that end in `:ro`, `:rw` or `:create`, with the
  `home/` and `xdg-*` prefixes resolved. Entries under `host/`,
  `host-os/` and `host-etc/` are skipped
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
4,000 apps. flatnix matches each installed GUI package to an entry by its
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

## Where the others are stronger

- **Reviewed builds and signed identity (Flatpak).** A Flathub app is
  built from a manifest that reviewers looked at, and its app ID is bound
  to the signed remote it came from. flatnix applies those permissions to
  a different build, and it derives the app ID from what the package
  declares ([`flatpak-comparison.md`](flatpak-comparison.md), "Where
  Flatpak is stronger").
- **Field exposure (Flatpak).** Flatpak's sandbox has years of use and
  outside security research. flatnix's first release was in December 2026.
- **X11 apps (nix-bwrapper, jail.nix).** A separate `xwayland-satellite`
  per sandbox isolates X11-only apps from each other. flatnix gives them
  the host's X server.
- **Network (nixpak, sbox).** `pasta` gives an app its own network stack.
  sbox adds port forwards and a per-sandbox WireGuard tunnel. flatnix has
  only "the host's network" or "none".
- **Kernel isolation (microvm.nix).** A guest with its own kernel survives
  a kernel exploit that would break every namespace sandbox on this page,
  flatnix included. It costs memory, boot time and desktop integration.
- **No user namespaces needed (sandnix).** Landlock alone works where
  unprivileged user namespaces are turned off. flatnix needs them. sandnix
  also runs on macOS.
- **Project workflow (sbox).** One command sandboxes a shell with your own
  tools and the project writable, which suits running untrusted build
  scripts and coding agents in a project.
- **Per-method D-Bus rules (nixpak, nix-bwrapper, jail.nix).** flatnix filters by
  bus name, as Flatpak does.
- **Control.** nixpak, nix-bwrapper and jail.nix sandbox exactly what you
  configure. flatnix decides from package metadata which packages are
  GUI apps, desktop components or launchers ([What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed)), and
  a package can declare signals that leave it unsandboxed (system
  components, and desktop components only with `desktopComponents =
  "unsandboxed"`). The report lists every such decision.

## Where flatnix differs from all of them

- It is automatic: no per-app configuration for apps on Flathub.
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
