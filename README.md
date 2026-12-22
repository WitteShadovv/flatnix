# flatnix

[![CI](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml?query=branch%3Amain)
[![Flathub database update](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml/badge.svg)](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Binary cache: flatnix.cachix.org](https://img.shields.io/badge/cachix-flatnix-blue.svg)](https://flatnix.cachix.org)

Flatpak's bubblewrap sandbox, with Flathub's permissions, for the GUI apps
you install with Nix.

Apps from nixpkgs run with your full user rights: any of them can read
`~/.ssh`, talk to any service on your session bus and use the network.
Flathub already knows what each app needs. flatnix gives your nixpkgs apps
those Flathub permissions, without the grants that escape the sandbox, in
the same bubblewrap sandbox `flatpak run` builds. One line turns it on:

```nix
security.flatnix.enable = true;
```

Every graphical app in `environment.systemPackages`,
`users.users.<name>.packages` and Home Manager's `home.packages` then starts
sandboxed, except terminals, editors, file managers and the other
[built-in excludes](docs/security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy),
desktop components such as bars and shells, and apps installed or started
outside those lists
([what stays unsandboxed](docs/flatpak-comparison.md#what-stays-unsandboxed)).
The permissions were written for Flathub's build of each app; the nixpkgs
build runs with them. An app Flathub does not know gets the strict
profile: a window and the GPU, no network, no host files. Portals and `flatpak ps` see each app as a
Flatpak, nothing is rebuilt, and the build writes a report of what it did
with each package
([what the report looks like](docs/troubleshooting.md#what-the-report-looks-like)).

## Compared with other tools

| | flatnix | nixpak, nix-bwrapper, jail.nix | firejail | Flatpak |
|---|---|---|---|---|
| Sandboxes | every GUI package in the package lists, automatically | each package you wrap | each binary you list | Flatpak builds |
| Permissions from | Flathub's database; strict for unknown apps | your configuration | firejail's profiles | the app's manifest |
| seccomp | Flatpak's filters, byte-identical on x86_64 and aarch64 | varies (nix-bwrapper: ported from Flatpak's) | optional | yes |
| X11 | the host's X server, withheld by default from apps that declare Wayland | the host's X server, or `xwayland-satellite` (nix-bwrapper, jail.nix) | Xephyr, Xpra, Xvfb or untrusted Xorg | the host's X server |
| Portal identity | Flatpak's `/.flatpak-info` and instance directory | partial or not found | not found | native |
| Maturity | 0.1, one author, no outside review | started 2022, 2024, 2025 | since 2014 | years of field use |

[`docs/comparison.md`](docs/comparison.md) has every row, with sources, and
where the others are stronger.

## Quick start

Requirements: NixOS, or Home Manager on any Linux distribution, with flakes
(a NixOS configuration without flakes can import the module from a fetched
copy, see [Without flakes](docs/configuration.md#without-flakes));
unprivileged user namespaces (the NixOS default; Ubuntu 23.10 and later
restrict them, see
[trade-off 1.4](docs/security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces));
and xdg-desktop-portal with a backend for your desktop.

`nix flake init -t github:WitteShadovv/flatnix` gives a new system with
flatnix, the portals and a sample app, which builds as a VM.
[`docs/first-hour.md`](docs/first-hour.md) walks through the first hour:
install, the report, the three most common fixes, moving data and undoing
it.

> [!IMPORTANT]
> Sandboxed apps start with empty settings. They keep their data in
> `~/.var/app/<appId>`, as under Flatpak, not in `~/.config` or
> `~/.local/share`, so what an app saved before is still on disk but the
> app no longer sees it. `flatnix-migrate` copies the settings you want to
> keep ([Moving existing app data](docs/configuration.md#moving-existing-app-data)).

To add it to an existing flake:

```nix
{
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.flatnix = {
    url = "github:WitteShadovv/flatnix";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { nixpkgs, flatnix, ... }: {
    nixosConfigurations.myhost = nixpkgs.lib.nixosSystem {
      modules = [
        ./configuration.nix
        flatnix.nixosModules.default
        ({ pkgs, ... }: {
          security.flatnix.enable = true;
          # flatnix's binary cache: takes effect from the next rebuild, and
          # hits only for the nixpkgs revisions CI builds (docs/configuration.md,
          # "Binary cache"); otherwise the launcher is compiled locally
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

Rebuild and start your apps as usual. Then:

- Read the report with `flatnix report`; `CHECK` lines need a look
  ([Reading the report](docs/troubleshooting.md#reading-the-report)).
- Copy the settings you want to keep with `flatnix-migrate` (see the box
  above).
- If an app does not start: run `flatnix doctor`, and
  `journalctl -t flatnix-run` for what the launcher logged
  ([When an app fails at start](docs/troubleshooting.md#when-an-app-fails-at-start)).
- `apps.<name>.enable = false` undoes it for one app, and
  `security.flatnix.enable = false` for all. Nothing is deleted
  ([Undoing flatnix](docs/migrating.md#undoing-flatnix)).

Home Manager inside NixOS needs nothing else; for standalone Home Manager,
the [binary cache](docs/configuration.md#binary-cache) and per-app settings,
see [`docs/configuration.md`](docs/configuration.md).

## Status and limits

flatnix is at version 0.3. It is young, has one author and has had no
outside security review; until 1.0 a minor release may change options and
defaults. CI tests `x86_64-linux` on nixos-unstable and the current NixOS
release; `aarch64-linux` is built but untested on hardware
([Platforms](docs/compatibility.md#platforms-and-nixos-releases)).

- **No stronger than the permissions.** Broad Flathub grants such as
  `--filesystem=home` or `--socket=x11` pass through by default, as under
  Flatpak, and the report marks them. The opt-in
  `security.flatnix.strictness = "narrowed"` replaces `home`, `host` and
  `host-root` with the Documents and Downloads folders and the file
  chooser, for apps that can use it
  ([Narrowing by rule](docs/configuration.md#narrowing-by-rule-strictness--narrowed)).
- **Audio is not isolated.** An app whose Flathub build grants the
  PulseAudio socket can also record from the microphone and control other
  apps' sound, as under Flatpak; `--nosocket=pulseaudio` takes the socket
  away
  ([trade-off 6.7](docs/security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket);
  [details](docs/apps.md#cost-2-app-identity-towards-services-that-read-flatpak-info)).
- **Not everything is sandboxed.** Imperative installs (`nix profile`,
  `nix run`), raw store paths, system components, the built-in excludes
  and what you exclude run with your full rights
  ([What stays unsandboxed](docs/flatpak-comparison.md#what-stays-unsandboxed)).
- **Out of scope** ([threat model](docs/flatpak-comparison.md#threat-model)):
  kernel exploits, X11 apps reading each other's input, malicious code in
  nixpkgs itself.
- **Known gaps** ([list](docs/flatpak-comparison.md#known-gaps),
  [not implemented](docs/flatpak-comparison.md#not-implemented)): dconf
  `migrate-path` needs the opt-in `dconf.enable`; no i386 seccomp filters;
  real PulseAudio, real GPUs and aarch64 hardware are untested.

## Documentation

- [Configuration](docs/configuration.md): options, per-app overrides,
  permission syntax, Home Manager, the binary cache, moving app data.
- [Apps](docs/apps.md): browsers, Chromium and Electron, Steam, FHS
  packages, apps that need X11.
- [Troubleshooting](docs/troubleshooting.md): `flatnix doctor`, the
  report, debugging commands.
- [Updates](docs/updates.md): permission changes between generations and
  the age of the Flathub database.
- [flatnix and Flatpak](docs/flatpak-comparison.md): the threat model and
  every difference from Flatpak.
- [How confined the apps are](docs/confinement.md): network, home and host
  files, sockets, devices and bus names of the 100 most installed Flathub
  apps, from their generated profiles.
- [Security trade-offs](docs/security-tradeoffs.md): every trade-off, its
  default and a recommended configuration.
- [The first hour](docs/first-hour.md): install, read the report, fix
  the common breakages, move data, undo.
- [FAQ](docs/faq.md) (including "Will it work for me?"),
  [Migrating](docs/migrating.md),
  [Compatibility](docs/compatibility.md),
  [CLI sandboxes](docs/cli-sandbox.md#using-cli-sandboxes).
- [Architecture](docs/architecture.md) and the
  [full index](docs/README.md).

## Contributing and licence

[`CONTRIBUTING.md`](CONTRIBUTING.md) explains the development shell, the
checks and how to send a change. Report vulnerabilities as described in
[`SECURITY.md`](SECURITY.md). Changes are in [`CHANGELOG.md`](CHANGELOG.md).

flatnix is free software under the GNU General Public License, version 3
or later (`LICENSE`), with no warranty. Parts are ported from Flatpak
(LGPL-2.1-or-later) and distributed under GPL-3.0-or-later, as section 3
of the LGPL-2.1 permits
([Code derived from Flatpak](CONTRIBUTING.md#code-derived-from-flatpak)).
The NixOS template in `templates/default/` is under MIT-0.
