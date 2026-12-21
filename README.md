# flatnix

[![CI](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml?query=branch%3Amain)
[![Flathub database update](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml/badge.svg)](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Binary cache: flatnix.cachix.org](https://img.shields.io/badge/cachix-flatnix-blue.svg)](https://flatnix.cachix.org)

Flatpak-equivalent sandboxing for the GUI apps you install with Nix.

Apps from nixpkgs run with your full user rights: any of them can read
`~/.ssh`, talk to any service on your session bus and use the network.
Flathub already knows what each app needs. flatnix gives your nixpkgs apps
those Flathub permissions, without the grants that escape the sandbox, in
the same bubblewrap sandbox `flatpak run` builds.

```nix
security.flatnix.enable = true;
```

With that line, every graphical app in `environment.systemPackages`,
`users.users.<name>.packages` and Home Manager's `home.packages` starts
sandboxed, except the [built-in excludes](#what-is-not-sandboxed) such as
terminals and editors:

- **Flathub's permissions.** Each app gets what its Flathub build declares.
  An app Flathub does not know gets the strict profile: a window and the
  GPU, no network, no host files.
- **Seen as a Flatpak.** Portals, `flatpak ps` and the compositor see each
  app as a Flatpak, so file choosers, the document portal and per-app
  permission storage work as they do for Flatpak apps.
- **Nothing is rebuilt.** Each package gets one small wrapper derivation.
- **Every decision is reported.** The build writes a report of what it did
  with each package, and marks what needs a look.

flatnix is at version 0.1: it is young, has one author and has had no
outside security review ([Status](#status)).

## What it looks like

The build's report says, for each package, whether it is sandboxed, which
Flathub app it matched and where its permissions come from. `CHECK` lines
need a look; on a fresh desktop most of them are Flathub's broad grants or
host-escape grants flatnix withheld:

```text
Summary: sandboxed 13 (11 need a look), not sandboxed 24, skipped 79 (no GUI entry)

=== Need a look ===
gimp-3.2.8                               wrapped
    org.gimp.GIMP                            method=metainfo    source=flathub provenance=unknown
        CHECK: host-escape grants not applied: org.gnome.Shell.Screenshot=talk
          org.kde.kwin.Screenshot=talk; grant them with apps.<name>.permissions if intended
        CHECK: not meaningfully sandboxed: host reaches the raw session bus and the compositor,
          PipeWire and PulseAudio sockets in your runtime directory, even read-only; ...
nixos-help                               wrapped
    org.flatnix.nixos-help                   method=synthesized source=strict provenance=unknown
        CHECK: unknown app sandboxed with the strict profile (no network, no bus names, no host
          files): grant permissions with apps.nixos-help.permissions or exclude it

=== Not sandboxed ===
vim-9.2.1252                             not-wrapped  builtin-exclude
systemd-262.2                            passthrough  system-component:share/polkit-1/actions
```

`flatnix info <appId> --show-permissions` prints what an app actually gets,
in Flatpak's format (`flatnix list` shows the app IDs). GNOME Calculator
gets a window, the GPU and the network, but no host files and no bus names
(the `[X-DConf]` entry is applied only with `dconf.enable`, see
[Known gaps](#known-gaps)):

```console
$ flatnix info org.gnome.Calculator --show-permissions
[Context]
shared=ipc;network;
sockets=fallback-x11;wayland;
devices=dri;

[X-DConf]
migrate-path=/org/gnome/calculator/
```

The [full excerpt](docs/media/report-excerpt.txt) has more rows, and
[Reading the report](docs/troubleshooting.md#reading-the-report) explains
every line. [`docs/performance.md`](docs/performance.md) measures what
flatnix costs: a few percent more evaluation work, a small addition to the
system closure, and well under a tenth of a second per launch.

## Quick start

Requirements:

- NixOS, or Home Manager on any Linux distribution, with flakes enabled.
- Unprivileged user namespaces (the NixOS default). Ubuntu 23.10 and later
  restrict them with AppArmor (`kernel.apparmor_restrict_unprivileged_userns`),
  so standalone Home Manager there needs that sysctl set to 0 or an
  AppArmor profile for the store `bwrap`
  ([Unprivileged user namespaces](docs/security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)
  compares the two).
- xdg-desktop-portal with a backend for your desktop. Without a portal,
  apps on the strict profile cannot open files.

To try it on a new system, the template has flatnix, portals and a sample
app, and builds as a VM: `nix flake init -t github:WitteShadovv/flatnix`.
To add it to an existing flake:

```nix
# flake.nix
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

Rebuild, then start any GUI app as usual. The [binary cache](#binary-cache)
can save compiling the launcher.

### After the first rebuild

- Each app keeps its settings and data in `~/.var/app/<appId>`, as under
  Flatpak, so apps start with empty settings. Copy what you want to keep
  with `flatnix-migrate`, for example `flatnix-migrate firefox ~/.mozilla`
  ([Moving existing app data](docs/configuration.md#moving-existing-app-data)).
  A Flathub Flatpak with the same app ID uses the same directory.
- Read the report ([Checking what flatnix did](#checking-what-flatnix-did)).
- `apps.<name>.enable = false` undoes it for one app, and
  `security.flatnix.enable = false` for all. Nothing is deleted.

### Home Manager

Inside NixOS nothing else is needed. When Home Manager's NixOS module is
imported, flatnix adds its Home Manager module to
`home-manager.sharedModules`, and it inherits the NixOS settings.

For standalone Home Manager:

```nix
homeConfigurations.me = home-manager.lib.homeManagerConfiguration {
  modules = [ flatnix.homeManagerModules.default { security.flatnix.enable = true; } ];
  # ...
};
```

[Standalone Home Manager](docs/configuration.md#standalone-home-manager)
describes what differs without NixOS.

flatnix's flake input `home-manager` is used only by its own `checks`, and
Nix never downloads it for a configuration that uses flatnix. If your flake
has a `home-manager` input, add
`inputs.flatnix.inputs.home-manager.follows = "home-manager";` so that your
`flake.lock` has one Home Manager; without one, `follows = "";` keeps the
entry out of your `flake.lock`.

## Binary cache

CI pushes flatnix's own build outputs (the launcher, the seccomp filters,
the wrapper builder) to a public Cachix cache, so you need not compile the
Rust launcher yourself:

```nix
# configuration.nix
nix.settings = {
  extra-substituters = [ "https://flatnix.cachix.org" ];
  extra-trusted-public-keys = [
    "flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988="
  ];
};
```

`nix.settings` takes effect only after a rebuild. For the first rebuild,
pass the cache on the command line:

```sh
sudo nixos-rebuild switch --flake .#myhost \
  --option extra-substituters https://flatnix.cachix.org \
  --option extra-trusted-public-keys flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988=
```

The cache holds builds against the nixpkgs revisions CI uses: this flake's
`flake.lock` (nixos-unstable) and the nixos-26.11 revision current when CI
last ran. The modules build the launcher, the seccomp filters and zypak
from your system's `pkgs`, so you get cache hits only when your nixpkgs
revision is one of these, with or without `inputs.nixpkgs.follows`. To
always get cache hits, remove that `follows` and take the packages from
flatnix's own outputs. This adds a second glibc and its dependencies to
your closure:

```nix
# in a module in flake.nix, such as the one in Quick start, where
# `flatnix` and `pkgs` are in scope
security.flatnix = {
  package = flatnix.packages.${pkgs.stdenv.hostPlatform.system}.flatnix-run;
  seccompFilters = flatnix.packages.${pkgs.stdenv.hostPlatform.system}.seccomp-filters;
  zypakPackage = flatnix.packages.${pkgs.stdenv.hostPlatform.system}.zypak;
};
```

The wrappers themselves are small and always built locally.

The flake declares no `nixConfig`: Nix would ask whether to trust it on
every `nix develop`, which hangs non-interactive callers such as direnv,
and it ignores substituters from a flake unless you are in
`trusted-users`.

## Checking what flatnix did

```sh
nix build .#nixosConfigurations.myhost.config.system.build.flatnixReport
cat result/report.txt
```

The packages that need a look come first.
[Reading the report](docs/troubleshooting.md#reading-the-report) explains
every line and what to do about it.

## Configuring apps

Options live under `security.flatnix`, with the same names in NixOS and Home
Manager. Per-app settings go in `security.flatnix.apps.<name>`, keyed by
package name or app ID:

```nix
security.flatnix.apps = {
  # Flatpak override syntax, applied after the Flathub permissions
  firefox.permissions = [ "--filesystem=xdg-download" "--nosocket=x11" ];

  # an app Flathub does not know under its nixpkgs name
  myapp.appId = "org.example.MyApp";

  # raw X11 next to Wayland, for an app that shows no window
  x11app.x11 = "flatpak";

  # do not wrap this one at all
  gimp.enable = false;
};
```

To leave a package unsandboxed, use any of these:

- `apps.<name>.enable = false`, for one app.
- `security.flatnix.exclude`, which takes package names or packages.
- `passthru.flatnixSkip = true` on the package. The package decides this,
  so flatnix warns about every installed package that sets it until you
  list it in `exclude`
  ([security-tradeoffs.md 5.6](docs/security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).

[`docs/configuration.md`](docs/configuration.md) lists every option and the
full permission syntax.

## Updates and permission changes

An update of nixpkgs, flatnix or its Flathub database can change an app's
sandbox. Where Flatpak asks "New permissions ... Proceed?", flatnix shows
the change:

- Activation prints the apps whose sandbox widened, narrowed, appeared or
  disappeared. `flatnix-permissions-diff` compares any two generations,
  also before a switch:

  ```sh
  nixos-rebuild build && flatnix-permissions-diff /run/current-system ./result
  ```

- `permissionChanges.baseline`, a reviewed copy of the permission
  manifest, makes evaluation warn (or fail) when an app's Flathub
  permissions change.
- The report starts with the database's generation date, and evaluation
  warns when the database is more than `databaseMaxAgeDays` (90) days older
  than the nixpkgs you build with.
- A renamed app's data in `~/.var/app/<old ID>` moves to the new ID at its
  first launch, as with Flatpak.

[`docs/updates.md`](docs/updates.md) has the details.

## Security model

The app is untrusted. Everything outside the sandbox is trusted: the
launcher, bubblewrap, xdg-dbus-proxy, the portals, your Nix configuration
and other processes running as your user.

flatnix gives an app roughly the confinement it would have as a Flathub
Flatpak. It protects against an app:

- reading or writing host files it has no filesystem grant for;
- using the network, audio, devices or D-Bus names it has no grant for;
- seeing or signalling processes outside its sandbox;
- reading the Nix store beyond its own closure, or reaching the Nix
  daemon;
- taking host-escape grants, such as `flatpak-spawn --host`, from its
  Flathub entry.

It does not protect against:

- kernel exploits: the sandbox shares the host kernel, as Flatpak does;
- apps that keep a `home` or `host` grant (see below);
- X11 apps reading each other's input and windows;
- malicious code in nixpkgs itself: flatnix sandboxes what nixpkgs builds,
  it does not review it;
- apps installed or started imperatively ([What is not sandboxed](#what-is-not-sandboxed));
- desktop components that stay unsandboxed, such as bars, shells and
  portal backends;
- an app you opt in with `allowUserNamespaces` hiding or forging its app ID
  towards a compositor without the Wayland security context, which may
  read `/.flatpak-info` instead. Under the default
  `wayland.securityContext = "auto"` the launcher warns at each start of
  such an app, and `"require"` refuses to start it
  ([security-tradeoffs 1.1](docs/security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)).

**The guarantee is no stronger than the permissions.** An app that Flathub
grants `--filesystem=home` or `--socket=x11` can read your home directory
or log your X11 keystrokes, as it can under Flatpak. Some apps keep such a
grant: `gnome-text-editor`, for example, has `filesystems=host` and can
write `~/.ssh`. A writable grant like that, or one of the whole `~/.config`
or `~/.local`, equals running code outside the sandbox; the report adds a
`NOTE` to each. `host`, even read-only, reaches the raw session bus, and
the report marks it `CHECK`.
`security.flatnix.warnBroadGrants = true` lists them, and
`security.flatnix.broadGrantsCheck = "error"` makes each one a build error
until you narrow it, as in the
[per-app override example](docs/configuration.md#per-app-overrides), or
acknowledge it
([security-tradeoffs 4.2](docs/security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants)).

An app without a Flathub match gets the strict profile:
`--share=ipc --socket=wayland --socket=fallback-x11 --device=dri`. That is a
window and the GPU, but no network, no audio, no host files and no bus
names. Files reach the app only through the FileChooser and Documents
portals.

Two defaults are stricter than Flatpak:

- **X11 policy** (`x11 = "wayland-preferred"`). An app that declares Wayland
  gets no X11 while the session has a Wayland display, unless the build
  shows it to be an X11-only client or forced to X11 by a toolkit backend
  setting. This breaks some apps that need X11 although they declare
  Wayland; the report marks each one, and
  [Apps that need X11](docs/apps.md#apps-that-need-x11) says what to do.
  "Has a Wayland display" is Flatpak's test of `WAYLAND_DISPLAY`: an app
  started from an environment without it, on a compositor that does not
  listen on `wayland-0`, gets X11, and the launcher warns and names the
  live socket
  ([security-tradeoffs 2.1](docs/security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)).
- **Landlock IPC scoping** (`landlock = "auto"`, Linux 6.12 and later). The
  sandbox cannot connect to abstract Unix sockets created outside it or
  signal processes outside it.

flatnix also does not trust what a package says about itself. It never
takes host-escape grants (such as `flatpak-spawn --host` or write access to
autostart and shell start-up files) from the Flathub database, and it
adopts a Flathub entry only when the package's program names agree with
it. Some desktop shells serve several well-known names on one session-bus
connection; a grant of one of those names reaches only that service's own
objects ([architecture §6.7](docs/architecture.md#67-d-bus-proxy)).

[`docs/flatpak-comparison.md`](docs/flatpak-comparison.md) describes the
threat model and every difference from Flatpak.
[`docs/security-tradeoffs.md`](docs/security-tradeoffs.md) lists every
security trade-off with its default, who it affects and a recommended
configuration.

## What is not sandboxed

- Built-in excludes: terminal emulators, desktop shells, file managers,
  editors and IDEs, FHS game launchers other than Steam, and admin tools
  (`lib/data/excludes.json`).
- With `fhs.enable = false`: every `buildFHSEnv` package, Steam included.
  The modules warn and name each one in the system's, the users' and Home
  Manager's package lists. To take a single FHS package out of
  the sandbox, add it to `exclude` instead
  ([security-tradeoffs.md 7.1](docs/security-tradeoffs/07-fhs-mode-and-steam.md#71-fhs-packages-their-own-sandbox-options-are-not-applied)).
- Desktop and system components: bars, shells, notification daemons,
  portal backends and other packages that are part of the session. The
  report lists each one with its evidence.
- Apps installed or started imperatively: `nix profile install`,
  `nix-env -i`, `nix run`, `nix shell`. `flatnix check` lists the copies
  that shadow a sandboxed app or cli tool for your user. With
  `imperativeRun.enable`, `flatnix run` runs a flake's package sandboxed
  instead of `nix run`
  ([Running a package imperatively](docs/configuration.md#running-a-package-imperatively)).
- Programs started by their raw store path, such as
  `ExecStart=${pkgs.foo}/bin/foo` or a compositor key binding
  `exec ${pkgs.foo}/bin/foo`. flatnix warns about the ones it can see.
- Packages set through other options, such as `services.<x>.package`,
  unless you wrap them yourself, and the store-path uses of a
  `programs.<x>.package` beyond the installed copy.
- Chromium-family browsers when Spawn is not available, for example next
  to `services.flatpak.enable`, unless you set
  `chromiumSandbox.browsers = "disabled"`.

[What stays unsandboxed](docs/security-tradeoffs/05-what-stays-unsandboxed.md#5-what-stays-unsandboxed)
has the details and how to close each gap.

## How it works

1. **At evaluation time** the module hooks the package-list options with an
   `apply` that replaces each package with a wrapper derivation. There is no
   import-from-derivation (IFD). Packages without a GUI get a wrapper too,
   and the builder turns it into plain symlinks.
2. **At build time** the wrapper builder, `flatnix-mkprofile`, classifies
   the package (GUI app, terminal tool, system or desktop component,
   launcher or bundle). It resolves the Flathub app ID from metainfo,
   desktop file IDs and a curated alias table, merges the Flathub
   permissions with your overrides, and writes a JSON profile and the app's
   store closure. It rewrites every launch point (`bin/*`, `.desktop` files,
   D-Bus services, systemd user units, autostart entries) to go through the
   launcher. What the host reads from the wrapper, such as desktop entries
   and D-Bus service files, is filtered by Flatpak's export rules
   ([architecture.md §5.4.1](docs/architecture.md#541-export-sanitisation-flatpaks-export-rules)).
3. **At launch** the launcher, `flatnix-run`, reads the profile. It sets up
   the instance directory under `$XDG_RUNTIME_DIR/.flatpak/` and a real
   `/.flatpak-info`, starts `xdg-dbus-proxy` in its own `bwrap`, creates the
   Wayland security context (engine `org.flatpak`) and the document portal
   mount, and passes Flatpak's seccomp filter, byte-identical to Flatpak's.
   Then it executes `bwrap`, which mounts only the store paths the app
   needs.

The design and every difference from Flatpak are in
[`docs/architecture.md`](docs/architecture.md) (the parity table is §7),
[`docs/interfaces.md`](docs/interfaces.md) and
[`docs/profile-schema.md`](docs/profile-schema.md).

## Status

flatnix is at version 0.1 and supports `x86_64-linux` and `aarch64-linux`,
on NixOS and with Home Manager. The project is young, has one author and
has had no outside security review; until 1.0, a minor release may still
change options and defaults
([docs/releasing.md 1.1](docs/releasing.md#11-version-numbers)).

CI tests nixos-unstable (this flake's `flake.lock`) and the NixOS release
named by `BRANCH` in [`.github/workflows/ci.yml`](.github/workflows/ci.yml),
currently nixos-26.11. The NixOS VM tests and the full check suite run on
x86_64. On aarch64 the flake evaluates and the seccomp filters are
generated natively, but flatnix has not been tested on aarch64 hardware.
Other NixOS releases are best effort, and flatnix is built locally for
them. A weekly [app matrix](docs/app-matrix.md) starts the 100 most popular
Flathub apps in a VM ([latest results](docs/app-matrix-results.md)).

### Known gaps

- dconf defaults, locks and `migrate-path` (`[X-DConf]`) are applied only
  with `dconf.enable = true` (off by default): without it, apps that rely
  on `migrate-path` do not take over their settings
  ([trade-off 4.17](docs/security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path)).
- Imperative installs (`nix profile install`, `nix-env -i`) cannot be
  seen at evaluation time. Their desktop entries, D-Bus services and
  programs come first and shadow the sandboxed ones; `flatnix check` lists
  them for your user
  ([security-tradeoffs 5.5](docs/security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)).
- There are no seccomp filters for i386: only the x86_64 and aarch64
  filters and their multiarch variants are pre-generated. Outside FHS mode
  an app gets the multiarch filter only from its Flathub entry, flatnix's
  own overrides (`lib/data/nix-overrides.json`) or your `permissions`;
  without it, seccomp kills 32-bit programs (`Bad system call`). The report
  names the 32-bit programs it finds in a package without the grant, but
  not 32-bit code that a launcher downloads at run time
  ([security-tradeoffs.md 1.3](docs/security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)).
- Some paths are not exercised in tests and may differ from Flatpak:
  PulseAudio itself (the tests use pipewire-pulse), real GPUs, real
  printers and card readers (the tests use a spool queue and a virtual
  reader), a desktop's own USB consent dialog (the tests answer the
  consent step with a stand-in), systemd scope
  naming and aarch64 hardware. [`tests/vm/README.md`](tests/vm/README.md)
  lists what the VM tests cover and what they do not.

## Documentation

Using flatnix:

- [Configuration](docs/configuration.md): options, per-app overrides,
  permission syntax, the Spawn portal, moving existing app data, and
  [Sharing data with unsandboxed programs](docs/configuration.md#sharing-data-with-unsandboxed-programs).
- [Apps](docs/apps.md):
  [Firefox-based browsers](docs/apps.md#firefox-based-browsers), Chromium
  and Electron apps, Steam, `buildFHSEnv` packages, apps that need X11.
- [Desktop integration](docs/desktop-integration.md): background apps,
  autostart, launchers, the `flatpak` shim and theming.
- [CLI sandboxes](docs/cli-sandbox.md#using-cli-sandboxes): sandboxes for
  command-line tools and coding agents. The project stays writable: files
  the host runs by itself are read-only when present, and the launcher
  reports at exit the ones that appeared during the session. Review them
  before you run git on the host
  ([trade-offs](docs/security-tradeoffs/08-cli-sandboxes.md#81-the-project-is-writable-protecthostexecuted)).
- [Troubleshooting](docs/troubleshooting.md): start with
  [`flatnix doctor`](docs/troubleshooting.md#run-flatnix-doctor-first),
  which checks the host for what flatnix needs; then the report, debugging
  commands, exit codes, effective permissions.
- [Updates](docs/updates.md): the database's age, permission changes
  between generations, end-of-life and renamed apps.
- [Known vulnerabilities](docs/cves.md): `flatnix cves`, opt-in, lists
  known CVEs in each app's package closure next to its broad grants.
- [Compatibility](docs/compatibility.md): apps known to work, with known
  issues and the evidence.
- [FAQ](docs/faq.md): GPUs, Home Manager, browsers, start-up time.
- [Migrating](docs/migrating.md): moving from unsandboxed apps, nixpak,
  nix-bwrapper, firejail or Flatpak.

Security:

- [flatnix and Flatpak](docs/flatpak-comparison.md): threat model and
  feature-by-feature comparison.
- [Security trade-offs](docs/security-tradeoffs.md).
- [Comparison](docs/comparison.md): flatnix next to nixpak, nix-bwrapper,
  jail.nix, firejail and Flatpak.

Design and internals: [`docs/README.md`](docs/README.md) lists every
document. Open work is in [`TODO.md`](TODO.md).

## Contributing

[`CONTRIBUTING.md`](CONTRIBUTING.md) explains the development shell, the
checks and how to send a change. Report vulnerabilities as described in
[`SECURITY.md`](SECURITY.md). Changes are listed in
[`CHANGELOG.md`](CHANGELOG.md).

## Licence

flatnix is free software: you can redistribute it and/or modify it under
the terms of the GNU General Public License as published by the Free
Software Foundation, either version 3 of the License, or (at your option)
any later version (GPL-3.0-or-later, see `LICENSE`). It comes with no
warranty.

Parts of flatnix are ported from Flatpak, which is LGPL-2.1-or-later.
Section 3 of the LGPL-2.1 lets anyone who receives LGPL-2.1 code apply the
GNU GPL version 2, or any later version, to it instead. flatnix uses that
option and distributes its Flatpak-derived code under GPL-3.0-or-later.
Each derived file says so in its header and keeps Flatpak's copyright
notices:

- `seccomp/src/flatnix-seccomp-gen.c` is a port of `setup_seccomp()` from
  Flatpak's `common/flatpak-run.c`, and
  `seccomp/src/flatpak-syscalls-private.h` is a verbatim copy of Flatpak's
  header (pinned commit in [`seccomp/README.md`](seccomp/README.md)). That
  header keeps its LGPL-2.1-or-later notice, and its licence text is in
  `seccomp/COPYING.LGPL-2.1`. LGPL-2.1-or-later code can be part of a
  GPL-3.0-or-later program;
- the launcher's sandbox setup (`launcher/src/run/`, `launcher/src/context/`,
  `launcher/src/util.rs`) ports parts of `flatpak run`; each ported file
  names its upstream files and their copyright holders in its header;
- `lib/mkprofile/flatnix_mkprofile/context.py` ports the permission
  (context) parts of Flatpak's `common/flatpak-context.c`;
- `launcher/src/context/tests.rs` and `lib/tests/test_mkprofile.py` port
  Flatpak's `flatpak_permissions_test_*` cases.

The NixOS template in `templates/default/` is under the MIT No Attribution
licence (MIT-0, see `LICENSES/MIT-0.txt`), so a configuration made from it
can be used under any licence without keeping a notice.
