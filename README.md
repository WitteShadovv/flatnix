<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/media/logo-dark.svg"><img alt="flatnix" src="docs/media/logo-light.svg" width="270"></picture></p>

# flatnix: Flatpak's sandbox for nixpkgs apps

[![CI](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml?query=branch%3Amain)
[![Status: experimental](https://img.shields.io/badge/status-experimental-orange.svg)](#status-and-limits)
[![Flathub database update](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml/badge.svg)](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml)
[![nixpkgs: unstable | 26.11](https://img.shields.io/badge/nixpkgs-unstable%20%7C%2026.11-5277C3.svg?logo=nixos&logoColor=white)](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Binary cache: flatnix.cachix.org](https://img.shields.io/badge/cachix-flatnix-blue.svg)](https://flatnix.cachix.org)

Set one option, and the GUI apps you install with Nix run in Flatpak's
sandbox (a port of what `flatpak run` sets up), with the permissions
Flathub lists for each app.

A GUI app from nixpkgs runs with your full user rights: it can read
`~/.ssh`, talk to any service on your session bus and use the network.
With `security.flatnix.enable = true`, the graphical apps in your NixOS
or Home Manager package lists start in bubblewrap with xdg-dbus-proxy and
Flatpak's seccomp filters, and with the permissions Flathub lists for
each app.

- **No Flatpak needed.** flatnix's own launcher builds the sandbox around
  the nixpkgs build; nothing is rebuilt.
- **Unknown apps are confined too.** An app Flathub does not know gets a
  strict profile: on Wayland, a window and the GPU, no network, and files
  only through the file chooser.
- **Easy to undo.** One line turns it off and deletes nothing; what apps
  saved inside the sandbox stays in `~/.var/app`.

> [!WARNING]
> **Experimental.** Written mostly by LLM coding agents, directed,
> reviewed and tested by one maintainer. Version 0.3, no outside
> security review, and CI tests only a headless sway session in a VM, not
> real desktops or hardware. Treat it
> as an extra layer, not as a reviewed security boundary: it is only as
> tight as Flathub's permissions. Of Flathub's 100 most installed apps, 80
> could be measured, and 32 of those (40 %) get the whole home directory or
> more ([Status and limits](#status-and-limits)).

![The flatnix demo in five scenes, each opened by a title card, with a
caption above the screen and red marks on the lines it talks about.
1, The problem: in a terminal, cat ~/.ssh/id_ed25519 prints a test file
that stands in for an SSH key, and GNOME Text Editor as nixpkgs ships it,
unsandboxed, opens it in a window. 2, With flatnix: a shell inside GNOME
Calculator's sandbox reads the same file and gets "No such file or
directory"; Calculator itself opens, sandboxed, and 12 times 7 typed into
it gives 84. 3, Why: flatnix info org.gnome.Calculator --show-permissions
lists IPC, network, a Wayland window with X11 fallback and the GPU, and
no filesystems line; --file-access ~/.ssh says hidden. 4, Honest limits:
GNOME Text Editor's Flathub permissions grant the whole host, so the read
inside its sandbox prints the file, and flatnix report flags it as not
meaningfully sandboxed and suggests --nofilesystem=host. 5, Fix it: one
line of Nix, security.flatnix.apps.gnome-text-editor.permissions = [
"--nofilesystem=host" ], a switch to the system built with it, which
lists the host grant as removed, and the read inside Text Editor's
sandbox now fails. An end card shows how to try flatnix in a VM](docs/media/demo.webp)

<sub>Recorded in a NixOS VM test, which checks what the captions say
about the output: screenshots of real commands, with captions, marks,
zoom and typing added by a script
([storyboard, how it is made, what is added](docs/media/README.md#the-demo)).
The key is a test file; `flatpak run` is flatnix's shim, which starts
the app with its own profile.
[Video (MP4)](docs/media/demo.mp4), [poster](docs/media/demo.png),
[text](docs/media/demo.txt).</sub>

## Is it for you?

It may suit you if:

- you run NixOS, or Home Manager on another Linux distribution, and
  install desktop apps from nixpkgs;
- you would like them confined roughly as Flathub confines its own
  builds, without writing a profile per app or switching to Flatpak;
- you can spend an hour on the first switch: apps start with fresh
  settings, and some need a per-app fix
  ([the first hour](docs/first-hour.md)).

Look elsewhere if:

- you need a sandbox with years of field use and outside review: use
  Flatpak with Flathub's builds;
- you want to write each app's policy yourself, with per-method D-Bus
  rules or a separate network stack: nixpak, nix-bwrapper or jail.nix
  ([where the others are stronger](docs/comparison.md#where-the-others-are-stronger));
- your threat is a kernel exploit or malicious code in nixpkgs: no
  namespace sandbox stops those; a VM (microvm.nix) does more;
- you want to confine system services and daemons: that is mandatory
  access control, which
  [nixos-selinux](https://github.com/WitteShadovv/nixos-selinux), the
  sister project, adds to NixOS;
- your desktop runs on X11 only: X11 apps can read each other's input,
  under flatnix as under Flatpak.

## Quick start

### Try it in a VM

Without touching your system. On x86_64 Linux with Nix (flakes enabled)
and KVM:

```sh
nix run github:WitteShadovv/flatnix#demo-vm
```

A QEMU window opens. The VM logs in as `demo` (password `demo`) by
itself, starts sway and a terminal that lists the commands below. The
first run downloads up to 4.5 GB into the Nix store; the VM needs 4 GB of
RAM, and its disk is thrown away when it stops
([what it takes](examples/demo-vm/configuration.nix)). The terminal is
not sandboxed; GNOME Calculator's Flathub build is granted none of your
files, GNOME Text Editor's the whole host. `~/.ssh/id_ed25519` is a fake
key to compare them with. Lines that start with `#   ` are the output
(the `vm-try` VM test runs these commands and checks it):

<!-- examples/demo-vm/commands.txt, verbatim (vm-try checks it) -->
```sh
cat ~/.ssh/id_ed25519        # prints: this terminal is not sandboxed
#   FAKE KEY of the flatnix demo, not a real secret
flatnix info org.gnome.Calculator --file-access ~/.ssh
#   hidden
flatnix info org.gnome.TextEditor --file-access ~/.ssh
#   read-write
# `flatpak` is flatnix's stand-in command (no Flatpak is installed):
# it runs bash in GNOME Calculator's sandbox
flatpak run --user --command=bash org.gnome.Calculator \
  -c 'cat ~/.ssh/id_ed25519; echo "exit status $?"'
#   flatnix-run[org.gnome.Calculator]: warning: first start of org.gnome.Calculator in the sandbox: ...
#   cat: /home/demo/.ssh/id_ed25519: No such file or directory
#   exit status 1
# and in GNOME Text Editor's: its Flathub build is granted the whole host
flatpak run --user --command=bash org.gnome.TextEditor \
  -c 'cat ~/.ssh/id_ed25519; echo "exit status $?"'
#   flatnix-run[org.gnome.TextEditor]: warning: first start of org.gnome.TextEditor in the sandbox: ...
#   FAKE KEY of the flatnix demo, not a real secret
#   exit status 0
# (the first-start line comes once per app: where its settings live)
flatnix info org.gnome.Calculator --show-permissions
#   [Context]
#   shared=ipc;network;
#   sockets=fallback-x11;wayland;
#   devices=dri;
# what flatnix did with each package, and what needs a look
flatnix report | less
#   Summary: sandboxed 2 ...
#   CHECK: not meaningfully sandboxed: host reaches the raw session bus ...
gnome-calculator &           # the sandboxed apps themselves
gnome-text-editor &
```

To make it your own system, start from the template: the same system
without the demo's auto-login, second app and fake key.

```sh
mkdir flatnix-demo && cd flatnix-demo
nix flake init -t github:WitteShadovv/flatnix
nix build .#nixosConfigurations.flatnix-demo.config.system.build.vm
./result/bin/run-flatnix-demo-vm
```

The first build downloads a NixOS system and may compile flatnix's
launcher for a few minutes. Log in as `demo` (password `demo`), type
`sway`, and open a terminal with Super+Enter (click into the window first
if your desktop takes the Super key). On aarch64, edit `hostPlatform` in
`flake.nix` after `nix flake init`.

Without flakes enabled in your `nix.conf`, put
`--extra-experimental-features 'nix-command flakes'` after each `nix`
above.

The report alone, without booting anything:

```sh
nix build .#nixosConfigurations.flatnix-demo.config.system.build.flatnixReport
cat result/report.txt
```

### Install

Requirements: NixOS, or Home Manager on any Linux distribution, with flakes
(without flakes, see [Without flakes](docs/configuration.md#without-flakes));
unprivileged user namespaces (the NixOS default; Ubuntu 23.10 and later
restrict them, see
[trade-off 1.4](docs/security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces));
and xdg-desktop-portal with a backend for your desktop.

> [!IMPORTANT]
> Sandboxed apps start with empty settings. They keep their data in
> `~/.var/app/<appId>`, as under Flatpak, not in `~/.config` or
> `~/.local/share`, so what an app saved before is still on disk but the
> app no longer sees it. `flatnix-migrate` copies the settings you want to
> keep ([Moving existing app data](docs/configuration.md#moving-existing-app-data)).

Add it to your flake:

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.flatnix = {
    url = "github:WitteShadovv/flatnix";
    inputs.nixpkgs.follows = "nixpkgs";
    # Home Manager is only used by flatnix's own checks
    inputs.home-manager.follows = "";
  };

  outputs = { nixpkgs, flatnix, ... }: {
    nixosConfigurations.myhost = nixpkgs.lib.nixosSystem {
      modules = [
        ./configuration.nix
        flatnix.nixosModules.default
        ({ pkgs, ... }: {
          # the one required line
          security.flatnix.enable = true;
          # optional binary cache, from the next rebuild on
          # (docs/configuration.md, "Binary cache")
          nix.settings = {
            extra-substituters = [ "https://flatnix.cachix.org" ];
            extra-trusted-public-keys = [
              "flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988="
            ];
          };
          # GNOME and KDE Plasma set up the portal already
          xdg.portal = {
            enable = true;
            extraPortals = [ pkgs.xdg-desktop-portal-gtk ];
            config.common.default = "*";
          };
        })
      ];
    };
  };
}
```

Every graphical app in `environment.systemPackages`,
`users.users.<name>.packages` and Home Manager's `home.packages` then
starts sandboxed. These stay unsandboxed: terminals, file managers,
IDEs and developer editors (Emacs, Neovim, VS Code) and the other
[built-in excludes](docs/security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy),
desktop components such as bars and shells, and apps installed or started
outside those lists
([what stays unsandboxed](docs/flatpak-comparison.md#what-stays-unsandboxed)).

Rebuild and start your apps as usual. If you use the cache, pass it once
on the command line too (the setting takes effect only after this
rebuild):

```sh
sudo nixos-rebuild switch --flake .#myhost \
  --option extra-substituters https://flatnix.cachix.org \
  --option extra-trusted-public-keys flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988=
```

Then:

- Read the report with `flatnix report`; `CHECK` lines need a look
  ([Reading the report](docs/troubleshooting.md#reading-the-report)).
  `flatnix info <appId> --show-permissions` shows one app's permissions.
- If an app does not start: run `flatnix doctor`, and
  `journalctl -t flatnix-run` for what the launcher logged
  ([When an app fails at start](docs/troubleshooting.md#when-an-app-fails-at-start)).
- `apps.<name>.enable = false` undoes it for one app, and
  `security.flatnix.enable = false` for all. Nothing is deleted
  ([Undoing flatnix](docs/migrating.md#undoing-flatnix)).

Home Manager inside NixOS needs nothing else; for standalone Home Manager,
the [binary cache](docs/configuration.md#binary-cache) and per-app settings,
see [`docs/configuration.md`](docs/configuration.md).

## How well it works

- **Apps start, mostly.** A CI job starts Flathub's 100 most installed
  apps under flatnix in a VM. In the recorded full run of 18 December 2026, 67 of
  the 80 it could test opened their window (15 without warnings) and 13
  failed. 8 of the failures were flatnix's: 7 have a fix since, and each
  of those apps started in a later weekly or targeted run; Steam does not
  start with the defaults (it needs `apps.steam.spawn = "all"` and
  `apps.steam.x11 = "flatpak"`). The other 5 were the
  nixpkgs package's or the test VM's
  ([results](docs/app-matrix-results.md)). A window is not a working
  feature set ([what a PASS means](docs/app-matrix.md#2-what-a-pass-means)).
  Look up an app you use in [Tested apps](docs/tested-apps.md).
- **How confined.** Counted from the same apps' profiles: about 85 % of
  the 80 measured keep the network, as under Flatpak, and 32 of the 80
  (40 %) get the whole home directory or more, because Flathub grants it
  ([confinement](docs/confinement.md)). The opt-in
  `strictness = "narrowed"` takes those grants away.
- **What it costs.** In a small VM a warm start takes about 50 to 75 ms
  longer, and the launcher, D-Bus proxy and bwrap use about 4 MiB together
  ([performance](docs/performance.md)).

## Compared with other tools

| | plain nixpkgs | flatnix | nixpak, nix-bwrapper, jail.nix | firejail | Flatpak |
|---|---|---|---|---|---|
| Sandboxes | nothing | the GUI packages in the package lists, automatically, minus the built-in excludes | each package you wrap | each binary you list (`wrappedBinaries`) | Flatpak builds |
| Permissions from | your user's rights | Flathub's database, written for Flathub's build; strict for unknown apps | your configuration | firejail's profiles | the app's manifest, checked when submitted to Flathub |
| seccomp | none | Flatpak's filters | nixpak: not found; nix-bwrapper: ported from Flatpak's; jail.nix: your own filter | optional | yes |
| D-Bus filtering | none | per bus name (Flatpak's rules) | per name and per method | per name (`--dbus-user=filter`) | per bus name |
| Network | the host's | the host's, or none; opt-in per app, a private one through `pasta` | nixpak: on, `pasta` optional; nix-bwrapper: own namespace (its desktop preset shares the host's); jail.nix: none by default | the host's by default; `--net=none`, bridges or macvlan | the host's, or none |
| X11 | the host's X server | the host's X server; withheld on Wayland unless the build finds the app needs it | nixpak: the host's; nix-bwrapper: an `xwayland-satellite` per sandbox; jail.nix: either | Xephyr, Xpra, Xvfb or untrusted Xorg | the host's X server; withheld on Wayland for `fallback-x11` apps |
| Portal identity | none | Flatpak's `/.flatpak-info` and instance directory | a generated `/.flatpak-info` (nixpak, nix-bwrapper); not found (jail.nix) | not found | native |
| Maturity | — | 0.3, experimental, mostly written by LLM agents, one maintainer, no outside review | nixpak since 2022, nix-bwrapper 2024, jail.nix 2025 | since 2014 | years of field use, outside security research |

[`docs/comparison.md`](docs/comparison.md) has every row, with sources,
and [where the others are stronger](docs/comparison.md#where-the-others-are-stronger).

## Status and limits

flatnix is experimental. Its code, tests and documentation were
written mostly by LLM coding agents, directed, reviewed and tested by
one maintainer. It is at version 0.3, has had no outside security
review, and options and defaults may change in any minor release before 1.0
([What state is flatnix in?](docs/faq.md#what-state-is-flatnix-in-is-it-ready-for-daily-use),
[Has it been audited?](docs/faq.md#has-it-been-audited-is-it-safe),
[What it protects against](docs/faq.md#what-does-it-protect-against-and-what-not)).
CI tests `x86_64-linux` on nixos-unstable and nixos-26.11,
in a headless sway session; other desktops are untested, and
`aarch64-linux` is evaluated, with its seccomp filters generated, but
not run
([Will it work for me?](docs/faq.md#will-it-work-for-me),
[Platforms](docs/compatibility.md#platforms-and-nixos-releases)).

- **No stronger than the permissions.** Broad Flathub grants such as
  `--filesystem=home` or `--filesystem=host` pass through by default, as
  under Flatpak, and the report marks them. A writable `home` or `host` also
  lets an app plant autostart entries or shell start-up files, which run
  outside the sandbox. flatnix drops a list of known host-escape grants
  (such as `org.freedesktop.Flatpak` or a writable `~/.ssh`), but that
  list is not complete, and read-only key folders and the SSH agent
  socket pass through when Flathub grants them. The opt-in
  `security.flatnix.strictness = "narrowed"` replaces `home`, `host` and
  `host-root` with the Documents and Downloads folders and the file
  chooser, for apps that can use it
  ([Narrowing by rule](docs/configuration.md#narrowing-by-rule-strictness--narrowed),
  [trade-off 4.3](docs/security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
- **Not Flathub's build, and not Flathub's identity.** The permissions
  were reviewed for Flathub's build; flatnix gives them to the nixpkgs
  build, and works out the app ID from what the package itself declares.
  Broad grants (`home`, `host`, all devices and similar) need three matching signals
  or your `apps.<name>.appId`; other sensitive grants (the SSH and GPG
  agents, input devices, removable drives) need only the two that any
  match needs
  ([trade-off 4.11](docs/security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
- **Apps look like Flatpaks.** Portals and `flatpak ps` see them as
  Flatpaks, so apps also take their Flatpak code paths (Steam does not
  start with the defaults), and next to a real Flatpak of the same app ID, the
  document portal asks that Flatpak
  ([trade-off 6.4](docs/security-tradeoffs/06-host-exposure.md#64-the-document-portal-asks-the-installed-flatpak)).
- **Audio is not isolated.** About two thirds of the apps measured get
  the PulseAudio socket, as under Flatpak, and with it can record from
  the microphone and control other apps' sound. `--nosocket=pulseaudio`
  takes the socket away; the opt-in `apps.<name>.audio = "playback-only"`
  (NixOS with PipeWire and WirePlumber) leaves only playback
  ([trade-off 6.7](docs/security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).
- **Display.** On a session without Wayland, every app that asks for X11,
  and every app with the strict profile, gets the host's X server (unless
  you set `apps.<name>.x11 = "deny"`), and X11 apps can read each
  other's input and screen
  ([X11 policy](docs/flatpak-comparison.md#x11-policy)). GNOME's
  compositor has no Wayland security context, so there apps get the raw
  Wayland socket, as under Flatpak
  ([trade-off 2.3](docs/security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
- **Not everything is sandboxed.** Imperative installs (`nix profile`,
  `nix run`), raw store paths, system components, the built-in excludes
  and what you exclude run with your full rights
  ([What stays unsandboxed](docs/flatpak-comparison.md#what-stays-unsandboxed)).
- **Out of scope** ([threat model](docs/flatpak-comparison.md#threat-model)):
  kernel exploits and malicious code in nixpkgs itself.
- **Known gaps** ([list](docs/flatpak-comparison.md#known-gaps),
  [not implemented](docs/flatpak-comparison.md#not-implemented)): dconf
  `migrate-path` needs the opt-in `dconf.enable`; no i386 seccomp filters;
  real PulseAudio, real GPUs and aarch64 hardware are untested.

## Documentation

- [The first hour](docs/first-hour.md): install, read the report, fix
  the common breakages, move data, undo.
- [Tested apps](docs/tested-apps.md): whether Flathub's 100 most
  installed apps start under flatnix.
- [FAQ](docs/faq.md) (including "Will it work for me?"),
  [Migrating](docs/migrating.md),
  [Compatibility](docs/compatibility.md).
- [Configuration](docs/configuration.md): options, per-app overrides,
  permission syntax, Home Manager, the binary cache, moving app data.
- [Apps](docs/apps.md): browsers, Chromium and Electron, Steam, FHS
  packages, apps that need X11.
- [Troubleshooting](docs/troubleshooting.md): `flatnix doctor`, the
  report, debugging commands.
- [flatnix and Flatpak](docs/flatpak-comparison.md): the threat model and
  every difference from Flatpak.
- [Security trade-offs](docs/security-tradeoffs.md): every trade-off, its
  default and a recommended configuration.
- [CLI sandboxes](docs/cli-sandbox.md#using-cli-sandboxes) for
  command-line tools and coding agents (opt-in).
- [Architecture](docs/architecture.md) and the
  [full index](docs/README.md).

## Contributing and licence

[`CONTRIBUTING.md`](CONTRIBUTING.md) explains the development shell, the
checks and how to send a change. Reports from desktops and hardware that
CI does not cover help most: an issue saying that an app works or fails.
Report vulnerabilities as described in [`SECURITY.md`](SECURITY.md).
Changes are in [`CHANGELOG.md`](CHANGELOG.md).

flatnix is free software under the GNU General Public License, version 3
or later (`LICENSE`), with no warranty. Parts are ported from Flatpak
(LGPL-2.1-or-later) and distributed under GPL-3.0-or-later, as section 3
of the LGPL-2.1 permits
([Code derived from Flatpak](CONTRIBUTING.md#code-derived-from-flatpak)).
The flake templates in `templates/` are under MIT-0.

Not affiliated with or endorsed by Flathub, the Flatpak project or the
NixOS Foundation.
