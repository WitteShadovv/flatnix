<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/media/logo-dark.svg"><img alt="flatnix" src="docs/media/logo-light.svg" width="270"></picture></p>

# flatnix: Flatpak's sandbox for nixpkgs apps

[![CI](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml?query=branch%3Amain)
[![Flathub database update](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml/badge.svg)](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml)
[![nixpkgs: unstable | 26.11](https://img.shields.io/badge/nixpkgs-unstable%20%7C%2026.11-5277C3.svg?logo=nixos&logoColor=white)](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Binary cache: flatnix.cachix.org](https://img.shields.io/badge/cachix-flatnix-blue.svg)](https://flatnix.cachix.org)

flatnix runs the GUI apps you install with Nix in Flatpak's sandbox. Each
app gets the permissions Flathub lists for it.

```nix
security.flatnix.enable = true;
```

A GUI app from nixpkgs normally runs with all of your user's rights. It can
read `~/.ssh` and talk to every service on your session bus. With flatnix it
starts in bubblewrap, behind a D-Bus proxy and with Flatpak's seccomp
filters. Nothing is rebuilt and Flatpak doesn't have to be installed.

An app that isn't on Flathub gets a strict profile. On Wayland that is a
window and the GPU. It has no network and only sees the files you pick in
the file chooser.

![A terminal reads the test file ~/.ssh/id_ed25519. The same read fails
inside GNOME Calculator's sandbox. It works inside GNOME Text Editor's,
because Flathub grants that app the whole host, and the report flags it.
Then GNOME Calculator opens in its sandbox next to its list of
permissions](docs/media/demo.gif)

<sub>Recorded in a NixOS VM test with a fake key
([how](docs/media/README.md), [still image](docs/media/demo.png),
[text](docs/media/demo.txt)). The `flatpak` command in it is a stand-in
that comes with flatnix.</sub>

## Quick start

### Try it in a VM

You need x86_64 Linux with KVM, a graphical session and Nix with flakes
enabled.

```sh
nix run github:WitteShadovv/flatnix#demo-vm
```

This opens a VM with sway, two sandboxed apps and a terminal that lists
[commands to try](examples/README.md#the-demo-vm). It uses 4 GB of RAM and
downloads up to 4.5 GB the first time. Its disk is deleted when it stops.

To make your own system from a template, see
[the FAQ](docs/faq.md#how-do-i-start-a-new-system-with-flatnix).

### Install

You need:

- NixOS, or Home Manager on any Linux distribution. The example uses flakes
  but [they are optional](docs/configuration.md#without-flakes).
- Unprivileged user namespaces. NixOS has them on by default.
  [Ubuntu 23.10 and later restrict them](docs/security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces).
- xdg-desktop-portal with a backend for your desktop.

> [!IMPORTANT]
> Apps start with empty settings the first time. A sandboxed app keeps its
> data in `~/.var/app/<appId>`, as with Flatpak. Your old settings stay where
> they are and `flatnix-migrate` can
> [copy them over](docs/configuration.md#moving-existing-app-data).
>
> If you also use Flatpak, `flatpak uninstall --delete-data` can
> [delete this data](docs/migrating.md#flatpak-can-delete-the-data).

Add flatnix to your flake. Keep your own `nixpkgs` line and host name:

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
          # leave this out on GNOME and KDE Plasma, which set up the portal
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

Then rebuild. The cache settings only apply from the next rebuild on, so
pass them by hand the first time or let Nix compile the launcher:

```sh
sudo nixos-rebuild switch --flake .#myhost \
  --option extra-substituters https://flatnix.cachix.org \
  --option extra-trusted-public-keys flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988=
```

Standalone Home Manager has
[its own module](docs/configuration.md#standalone-home-manager).

To start with one app, let flatnix sandbox
[only the apps you list](docs/configuration.md#sandbox-only-some-apps). All
other packages stay as they are and run unsandboxed:

```nix
security.flatnix = {
  enable = true;
  onlyListedApps = true;
  apps.firefox.enable = true;
};
```

## Usage

Start your apps as usual. flatnix sandboxes the graphical apps in
`environment.systemPackages`, `users.users.<name>.packages` and Home
Manager's `home.packages`.

```sh
flatnix report                             # what happened to each package
flatnix info <appId> --show-permissions    # what one app may do
flatnix doctor                             # checks the system if an app fails
```

Look at the lines [marked `CHECK`](docs/troubleshooting.md#reading-the-report)
in the report. You can change or exclude single apps:

```nix
security.flatnix.apps.gimp.permissions = [ "--filesystem=~/Pictures" ];
security.flatnix.apps.vlc.enable = false;   # leave it unsandboxed
```

To turn flatnix off, set `security.flatnix.enable = false`. App data
[stays in `~/.var/app`](docs/migrating.md#undoing-flatnix).

[The first hour](docs/first-hour.md) walks you through the first switch and
the most common fixes.

## Which apps work?

A weekly CI job tests Flathub's 300 most installed apps in a VM, and the next
700 once in four weeks. As of December 2026, about 200 of the top 300 open a
window in their sandbox, about 90 of those with warnings. The test only checks
that they start. Look yours up in [Tested apps](docs/tested-apps.md). Steam
needs [two settings](docs/apps.md#steam).

With a warm cache an app starts about 50 to 75 ms later than without flatnix
([measurements](docs/performance.md)).

## Status and limits

flatnix is at version 0.4. Options and defaults may change in minor releases
until 1.0. CI tests it on x86_64 with nixos-unstable and nixos-26.11, in a
sway session in a VM. For [aarch64](docs/compatibility.md#platforms-and-nixos-releases)
CI builds it but starts no apps. [The FAQ](docs/faq.md#will-it-work-for-me) lists what CI
covers for each desktop. I develop flatnix with the help of LLM coding agents
and test it in CI and on my own machines. It has had no outside security
review. That is [a condition for 1.0](docs/releasing.md#11-version-numbers).

What you should know about the sandbox:

- An app is only as confined as its permissions. If Flathub gives it your
  whole home directory, flatnix does too. We measured 80 of the 100 most
  installed apps. 32 of them get your home directory or more and about 85 %
  have the network ([numbers](docs/confinement.md)).
- An app that can write to your home directory can also get code to run outside
  the sandbox. `flatnix report` marks apps with such broad access. For those
  that can use the file chooser,
  [`strictness = "narrowed"`](docs/configuration.md#narrowing-by-rule-strictness--narrowed)
  replaces it with Documents and Downloads.
- Some apps get your SSH agent from Flathub's permissions. They can use your
  keys without reading `~/.ssh`.
- Flathub's permissions are written for its own builds. flatnix finds the
  entry for a nixpkgs package by
  [the names in the package](docs/flatpak-comparison.md#app-identity). A
  package that claims to be another app gets that app's permissions.
- Terminals, file managers, code editors and
  [some other programs](docs/flatpak-comparison.md#what-stays-unsandboxed)
  stay unsandboxed. So does anything you start with `nix run` or install with
  `nix profile`.
- X11 apps can read each other's input. Apps that support Wayland
  [don't get X11](docs/flatpak-comparison.md#x11-policy) in a Wayland session
  by default. For apps with the network this needs Landlock and Linux 6.12. In
  an X11 session apps with the strict profile get X11 too.
- GNOME can't tell sandboxed Wayland apps from normal ones, because its
  compositor has no
  [security context](docs/security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket).
  They get the plain Wayland socket, as under Flatpak.
- Apps that can play sound can usually record too. You can
  [limit an app to playback](docs/configuration.md#audio-playback-only).
- flatnix doesn't protect you from kernel exploits or from malicious code in
  nixpkgs.

The [threat model](docs/flatpak-comparison.md#threat-model), the
[known gaps](docs/flatpak-comparison.md#known-gaps) and the
[security trade-offs](docs/security-tradeoffs.md) go into detail.

## Other tools

Use Flatpak if you want Flathub's own reviewed builds and a sandbox with years
of use behind it. With nixpak, nix-bwrapper and jail.nix you write each app's
policy yourself. A VM such as microvm.nix is the better choice against kernel
exploits. [nixos-selinux](https://github.com/WitteShadovv/nixos-selinux), a
sister project, confines system services.

[The comparison](docs/comparison.md) shows the differences and
[where the others are stronger](docs/comparison.md#where-the-others-are-stronger).

## Documentation

- [The first hour](docs/first-hour.md)
- [FAQ](docs/faq.md)
- [Configuration](docs/configuration.md), with every option
- [Apps](docs/apps.md) that need a setting, such as browsers and Steam
- [Troubleshooting](docs/troubleshooting.md)
- [CLI sandboxes](docs/cli-sandbox.md#using-cli-sandboxes) for command-line
  tools
- [Everything else](docs/README.md)

## Contributing and licence

Bug reports are welcome. It also helps to hear that an app works on your
desktop. [`CONTRIBUTING.md`](CONTRIBUTING.md) explains the development shell
and the checks. Please report vulnerabilities privately as described in
[`SECURITY.md`](SECURITY.md).

flatnix is free software under the GNU General Public License, version 3 or
later (`LICENSE`), with no warranty. Parts are ported from Flatpak
(LGPL-2.1-or-later) and distributed under GPL-3.0-or-later, as section 3 of
the LGPL-2.1 permits
([Code derived from Flatpak](CONTRIBUTING.md#code-derived-from-flatpak)). The
flake templates in `templates/` are under MIT-0.

Not affiliated with or endorsed by Flathub, the Flatpak project or the NixOS
Foundation.
