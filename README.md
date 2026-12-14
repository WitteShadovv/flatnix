# flatnix

[![CI](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/WitteShadovv/flatnix/actions/workflows/ci.yml?query=branch%3Amain)
[![Flathub database update](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml/badge.svg)](https://github.com/WitteShadovv/flatnix/actions/workflows/db-update.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg)](LICENSE)
[![Nix flake](https://img.shields.io/badge/nix-flake-5277C3.svg?logo=nixos&logoColor=white)](https://nixos.wiki/wiki/Flakes)
[![NixOS and Home Manager](https://img.shields.io/badge/NixOS%20%7C%20Home%20Manager-module-5277C3.svg?logo=nixos&logoColor=white)](#quick-start)
[![Platforms](https://img.shields.io/badge/platforms-x86__64%20%7C%20aarch64-lightgrey.svg)](#development)
[![Binary cache: flatnix.cachix.org](https://img.shields.io/badge/cachix-flatnix-blue.svg)](https://flatnix.cachix.org)
[![Built with Nix](https://img.shields.io/badge/built%20with-Nix-5277C3.svg?logo=nixos&logoColor=white)](https://builtwithnix.org)

Flatpak-equivalent sandboxing for the GUI apps you install with Nix.

```nix
security.flatnix.enable = true;
```

With that one line, every graphical application in
`environment.systemPackages`, `users.users.<name>.packages` and Home Manager
`home.packages` starts inside a bubblewrap sandbox built the way
`flatpak run` builds one. Each app gets the permissions its Flathub build
declares. Apps that Flathub does not know get a strict default profile.
Nothing is rebuilt: each package gets one small wrapper derivation.

Portals, `flatpak ps` and the compositor see the app as a Flatpak: it has a
real `/.flatpak-info`, an instance directory under
`$XDG_RUNTIME_DIR/.flatpak/` and a Wayland security context with engine
`org.flatpak`. File choosers, the document portal and per-app permission
storage therefore work as they do for Flatpak apps.

> Status: v1. Supported on `x86_64-linux` and `aarch64-linux` (NixOS and Home
> Manager). The NixOS VM tests and the full check suite run on x86_64. On
> aarch64 the flake evaluates and the filters are generated natively, but
> it has not been tested on hardware.

## Contents

- [How it works](#how-it-works)
- [Threat model and comparison with Flatpak](#threat-model-and-comparison-with-flatpak)
- [Status and roadmap](#status-and-roadmap)
- [Quick start](#quick-start)
- [Options](#options)
- [Per-app overrides](#per-app-overrides)
- [Sandboxing CLI tools and coding agents](#sandboxing-cli-tools-and-coding-agents)
- [Debugging](#debugging)
- [Refreshing the Flathub database](#refreshing-the-flathub-database)
- [Using the library directly](#using-the-library-directly)
- [Development](#development)
- [Project layout](#project-layout)
- [License](#license)

## How it works

1. **At evaluation time** the module hooks the package-list options with an
   `apply` that replaces each package with a wrapper derivation. No
   import-from-derivation (IFD) is involved. Non-GUI packages also get a
   wrapper, and the builder turns it into plain symlinks.
2. **At build time** the wrapper builder (`flatnix-mkprofile`) looks inside
   the package:
   - It classifies it (GUI app, terminal tool, system or desktop component,
     launcher or bundle).
   - It resolves the Flathub app ID from metainfo, desktop file IDs and a
     curated alias table.
   - It merges the Flathub permissions with your overrides.
   - It writes a JSON profile and the app's store closure.
   - It rewrites every launch point (`bin/*`, `.desktop` files, D-Bus
     services, systemd user units, autostart entries) so it goes through the
     launcher.
3. **At launch** `flatnix-run` reads the profile and builds the sandbox:
   - It sets up the instance directory and `/.flatpak-info`.
   - It starts `xdg-dbus-proxy` in its own bwrap.
   - It creates the Wayland security context and the document portal mount.
   - It passes Flatpak's seccomp filter, byte-identical to Flatpak's.
   - It execs `bwrap`, mounting only the store paths the app needs.

The design and every deviation from Flatpak are documented in
[`docs/architecture.md`](docs/architecture.md) (with the parity table in
§7), [`docs/interfaces.md`](docs/interfaces.md) and
[`docs/profile-schema.md`](docs/profile-schema.md).

## Threat model and comparison with Flatpak

**The app is untrusted.** Everything outside the sandbox is trusted:

- the launcher, bwrap, xdg-dbus-proxy and the portals;
- your Nix configuration;
- other processes running as your user.

flatnix gives an app roughly the confinement it would have as a Flathub
Flatpak. The guarantee is no stronger than the permissions involved: an app
that Flathub grants `--filesystem=home` or `--socket=x11` can read your home
directory or log your X11 keystrokes, just as it can under Flatpak.

**What a sandboxed package ships is untrusted too.** Flatpak ties an app ID
to the remote that signed the app; a Nix package names its own desktop and
metainfo IDs. So flatnix:

- adopts a Flathub entry only when the package's program names agree with
  it, and never takes a Flathub app's ID as a package's own ID; at launch it
  refuses an ID that only the package claims while a real Flatpak with that
  ID is installed;
- never takes **host-escape grants** from the Flathub database: talking to
  `org.freedesktop.Flatpak` (`flatpak-spawn --host`) or
  `org.freedesktop.systemd1` on the session bus, the unfiltered
  `session-bus`/`system-bus` sockets, docker/podman/libvirt sockets, and
  write access to autostart, systemd or shell start-up locations. The report
  lists them as `CHECK`; grant one with `apps.<name>.permissions` if you
  want Flatpak's behaviour for that app;
- routes every command of a sandboxed package's user units through the
  launcher, drops the links that would enable them at login, and leaves out
  shell start-up/completion scripts and the plugin directories (Qt, GTK,
  GStreamer, audio plugins, …) that unsandboxed programs load.

`filesystems=home`/`host` with write access stays as powerful as under
Flatpak: such an app can edit your shell start-up files.

**Some decisions rest on what a package declares.** A package that is part
of the desktop session cannot work sandboxed: a system component (it ships a
session file, a portal backend, a system service) or a **desktop component**
(a bar, shell, launcher, notification daemon, lock screen, display tool).
flatnix leaves those unsandboxed. It recognises desktop components by
capabilities, never by program names: their programs carry the client code
of privileged Wayland protocols of at least two kinds (layer shell, session
lock, window management, screen capture, output control, input injection),
or they ship a user unit bound to `graphical-session.target`, or a D-Bus
service for a session-infrastructure name such as
`org.freedesktop.Notifications`. A malicious package could declare these to
escape the sandbox, as it could ship a session file. So:

- every detected component is listed with its evidence in the report's
  `Unsandboxed: desktop components` section. The units and D-Bus services
  must start the package's own programs. The Wayland signal is read from
  the programs the package runs, which can be another package's program
  named by one of its scripts (the evidence shows that chain), and two
  interface names in a binary are easy to forge, so read the list;
- `desktopComponents = "report-only"` sandboxes them anyway, and
  `extraPackagesToWrap` does so for one package.

Desktop entries that hold nothing but a launcher (`makeDesktopItem`, Home
Manager's `xdg.desktopEntries`) are classified by the program they start.
What a launcher package declares about itself is never trusted:

- An entry whose every command (main `Exec` and every action) is one of an
  app's own entries' commands gets that app's identity and permissions (an
  entry that starts `gnome-calculator` as its own entry does runs as
  `org.gnome.Calculator` from Flathub). The same entry for an excluded
  program (a terminal, an editor) stays as unsandboxed as that program's
  own entry.
- An entry your configuration wrote is trusted like the configuration
  itself: Home Manager's `xdg.desktopEntries` (only if the installed entry
  says what you configured: a package of the same name with other commands
  is not yours), or a package you list in `security.flatnix.userLaunchers`. It gets the identity of the app it
  starts whatever its arguments, and when it starts a script or small
  helper of yours (no app identity) or a program from `PATH`, it stays
  unsandboxed.
- An entry that starts a desktop component without desktop entries of
  its own (a shell or bar its runtime starts) stays unsandboxed like the
  component if your configuration wrote it or it starts the component's
  program without arguments.
- Every other entry (its own action, other arguments, field codes such as
  `%c` or `%i` that pass the entry's own name or icon, an `env` prefix, a
  shell) is sandboxed as an unknown app with the strict profile.

The report lists the entries left alone under `Unsandboxed: launcher
entries`, with all their `Exec` lines.

### Identical to Flatpak

- The namespace setup: user namespace with `--disable-userns`, pid, ipc,
  net. The mount order is the same and the root is a tmpfs.
- The seccomp filters: the 16 variants, byte-identical (the flatnix-only
  `userns` variants exist only for cli sandboxes with `allowUserNamespaces`). This was checked
  against the BPF that `flatpak run` passes to bwrap on x86_64.
- `/.flatpak-info`, the instance directories, the `.ref` locks,
  `bwrapinfo.json`, the per-app `tmp`/`xdg-run` directories and Flatpak's
  instance garbage collection. Instance IDs are numeric and shared with
  real Flatpak.
- The D-Bus proxy: it runs in its own bwrap, with the same filtering rules,
  the implicit own-names and the a11y bus handling.
- The semantics of sockets, devices, filesystems, `persist`, `xdg-*`
  directories, `~/.var/app/<appid>`, the document portal and
  `--file-forwarding`.
- Wayland security-context-v1 (engine `org.flatpak`). When the compositor
  lacks it, flatnix falls back to the raw socket, as Flatpak does; the
  `require` option refuses to start instead.

### Deliberately different

| area | flatnix | Flatpak |
|---|---|---|
| `/usr`, `/app` | only the app's store closure is mounted, at its own `/nix/store` paths, plus `/bin/sh` and `/usr/bin/env` | runtime and app trees |
| `/etc` | a small synthesized set: passwd, group, nsswitch, fonts, CA bundles, ALSA, timezone, machine-id | the runtime's `/etc` |
| host environment | an **allowlist** of variables | everything except an unset list |
| root filesystem | remounted read-only, with `$HOME` as a tmpfs (`hardening.readOnlyRoot`) | writable tmpfs |
| GPU, fonts, icons | host `/run/opengl-driver` and NixOS fontconfig; the icon themes from your profiles | GL extensions, runtime fonts |
| runtime-dir guard | extra refusal of `.flatpak`, `.flatpak-helper`, `.dbus-proxy` and `.flatnix` paths, even under `host` | — |
| app ID | from metainfo and desktop IDs (corroborated by the package's program names) and an alias table, never guessed; unknown apps get the strict profile | the manifest, bound to the signed remote |
| Flathub grants that run code on the host | not applied unless you grant them per app | applied |
| `flatpak override` / Flatseal files | their restrictions apply, their grants do not | both apply |
| systemd scope | `app-flatnix-<appid>-<id>.scope`, and none inside a `.service` | `app-flatpak-…` |

The strict default profile is `--share=ipc --socket=wayland
--socket=fallback-x11 --device=dri`: a window and the GPU, but no network,
no audio, no host files and no bus names. Files reach the app only through
the FileChooser and Documents portals.

### Known gaps

- **Background portal, dynamic-launcher portal, `org.freedesktop.portal.Flatpak`
  (`flatpak-spawn`, sub-sandboxes).** These are not supported, because they
  generate `flatpak run <appid>` command lines or need a Flatpak deployment.
  If a real Flatpak with the same app ID is installed, a
  Background-portal autostart starts *that* Flatpak, not the flatnix app.
- **Chromium- and Electron-based apps run without Chromium's own
  sandbox.** Inside flatnix they cannot create user namespaces and there is
  no setuid helper or zypak/`org.freedesktop.portal.Flatpak` Spawn, so
  Chromium's sandbox cannot start. flatnix switches it off so that they
  start at all: Electron apps (Element, Signal, …: Flathub base
  `org.electronjs.Electron2.BaseApp`, an `electron` package in the closure,
  or a bundled `chrome-sandbox`) get `ELECTRON_DISABLE_SANDBOX=1`;
  Chromium-family browsers (Chromium, ungoogled-chromium, Brave, Chrome,
  Edge, Vivaldi: Flathub base `org.chromium.Chromium.BaseApp` or a
  `chromium-unwrapped` package) get `--no-sandbox` on their command line.
  The flatnix sandbox around the whole app is unchanged, but its renderer
  processes are no longer isolated from each other or from the browser
  process: a compromised renderer has everything the app has.
  `flatnixReport` marks these apps `CHECK: Chromium's own sandbox is
  DISABLED`. `apps.<name>.environment.ELECTRON_DISABLE_SANDBOX = null` takes
  the variable out again (the app then fails to start); `--no-sandbox` has
  no switch. Browsers that match neither rule only get the report's
  `CHECK` and may fail to start. A Spawn portal for sub-sandboxes is
  planned for v2.
- **dconf defaults and locks** (`[X-DConf]`) are written to
  `/.flatpak-info`, but the dconf binds are not implemented (e.g.
  Calculator's `migrate-path` is not honoured).
- **No theme extensions.** Flatpak's `org.gtk.Gtk3theme.*` and Kvantum
  extensions have no equivalent. Icon themes from your Nix profiles are
  mounted; GTK themes in `~/.themes` need a `--filesystem=~/.themes:ro`
  grant; `QT_STYLE_OVERRIDE`/`QT_QPA_PLATFORMTHEME` are passed through, but
  the plugins they name work only if the app's closure has them.
- **Document portal checks the installed Flatpak.** For FileChooser
  exports the portal asks the *installed Flatpak* with the same app ID for
  its file access, not flatnix. With a broader Flathub copy installed it may
  return a host path that the flatnix sandbox cannot open (never the
  reverse).
- **`filesystems=host` and `host-root`** expose the raw session bus and
  Wayland sockets in your runtime directory, exactly as in Flatpak. An app
  with these permissions is not meaningfully sandboxed. flatnix masks only
  its own and Flatpak's bookkeeping directories there.
- **Built-in excludes run unsandboxed.** Terminal emulators, desktop
  shells, file managers, editors and IDEs, FHS game launchers that nest
  bubblewrap (Steam, Lutris, …) and admin tools are left alone by default
  (`lib/data/excludes.json`). flatnix warns about installed editors,
  launchers and admin tools that this list excludes.
- **Desktop components run unsandboxed**, detected from signals the package
  declares (see the threat model above and `docs/architecture.md` §5.1.1).
  A component that uses only one privileged Wayland protocol (a launcher or
  OSD with only the layer shell) and ships no session unit or session
  D-Bus service is not detected: it is sandboxed and does not work until
  you exclude it. The same holds when its second protocol comes only from
  a toolkit library of another package (gtk-layer-shell carries the layer
  shell and the session lock, and ordinary GTK apps link it, so such a
  library counts for one protocol kind), and for components whose
  protocols are loaded at run time (Python programs through GObject
  introspection, `dlopen`).
- **Launching by raw store path bypasses the wrapper.** This includes a
  systemd service with `ExecStart=${pkgs.foo}/bin/foo` and an autostart
  entry that points into the unwrapped package. flatnix warns about the
  cases it can see at evaluation time. Use
  `config.security.flatnix.wrapPackage pkgs.foo` in such places.
- **Same app ID as an installed Flatpak.** A Flathub-matched app and the
  installed Flatpak of the same app share `~/.var/app/<appid>` and the
  per-app runtime directories. This is intended: they have the same
  identity. An app ID that only the package claims (no corroborated Flathub
  match, no `appId` override) is refused while such a Flatpak is installed.
- **Not yet exercised in tests:** pcsc, cups, gpg-agent forwarding,
  `per-app-dev-shm`, an X11 session on a real Xorg server (X11 is tested
  under Xwayland), remote and TCP X11 displays, PulseAudio itself (sound is
  tested with PipeWire's pulse server), real GPU hardware and its drivers
  (the GPU path is tested with Mesa's software renderers; the 32-bit driver
  closure is only evaluated), Home Manager setups other than the tested
  ones (`useUserPackages = false`, `useGlobalPkgs = false` and
  `programs.gpg` are only evaluated), systemd scope naming, setuid bwrap,
  and aarch64 hardware. Setuid bwrap is refused by the module.
  [`tests/vm/README.md`](tests/vm/README.md) lists what the VM tests cover.
- **Seccomp on i386:** only x86_64, aarch64 and their multiarch filters are
  pre-generated.

## Status and roadmap

- [`docs/flatpak-comparison.md`](docs/flatpak-comparison.md) compares
  flatnix with Flatpak feature by feature, including the security
  mechanisms. It lists where flatnix is stricter and where Flatpak is
  stronger.
- [`TODO.md`](TODO.md) lists every open gap with priority and effort.
- [`docs/roadmap-v2.md`](docs/roadmap-v2.md) holds the designs for the
  `flatpak` shim, the portals, Spawn and runtime overrides.

## Quick start

Requirements: NixOS (or Home Manager on any Linux), unprivileged user
namespaces (the NixOS default), and an xdg-desktop-portal. Without a portal,
apps on the strict profile cannot open files.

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
        {
          security.flatnix.enable = true;
          xdg.portal.enable = true; # plus a backend for your desktop
        }
      ];
    };
  };
}
```

### Binary cache

CI pushes flatnix's own build outputs (the launcher, the seccomp filters, the
profile builder) to a public Cachix cache, so you need not compile the Rust
launcher yourself:

```nix
# configuration.nix
nix.settings = {
  extra-substituters = [ "https://flatnix.cachix.org" ];
  extra-trusted-public-keys = [
    "flatnix.cachix.org-1:aDLX6uPyn/DTGDF1jkF57T3enlXIj9NCMOYDjrR9988="
  ];
};
```

The cache holds builds against the nixpkgs revisions CI uses: this flake's
`flake.lock` (nixos-unstable) and nixos-26.11. With
`inputs.nixpkgs.follows = "nixpkgs"` as above, flatnix is built against *your*
nixpkgs, and the cache only helps when that revision is one CI has built; drop
the `follows` to always get cache hits, at the cost of a second nixpkgs in
your closure. Wrapped packages themselves are small and always built locally.

The flake itself declares no `nixConfig`: Nix would ask whether to trust it on
every `nix develop`, which hangs non-interactive callers such as direnv, and it
ignores flake-provided substituters anyway unless you are in `trusted-users`.
`nix.settings` above is the way to use the cache.

Rebuild, then start any GUI app as usual. To see what flatnix did with each
package (sandboxed or not, app ID, how it was matched, permission source):

```sh
nix build .#nixosConfigurations.myhost.config.system.build.flatnixReport
cat result/report.txt
```

Lines marked `CHECK` need a look: an unknown app on the strict profile (no
network, no bus names, no host files: grant what it needs with
`apps.<name>.permissions` or exclude it), a possible Flathub match that was
not adopted, Flathub grants that were not applied, D-Bus services a wrapper
removed, a system component whose launcher entries stay unsandboxed, a
launcher script that starts an app by store path, or a Chromium/Electron
app (with "Chromium's own sandbox is DISABLED" when flatnix turned it off,
see Known gaps). The sections `Unsandboxed: desktop components` and
`Unsandboxed: launcher entries` at the end list what stays unsandboxed
because of what a package declares, with the evidence. Lines marked `NOTE` (and the
`broadGrants` list at the end) are apps that keep a
`filesystems=home`/`host`/`host-os`/`host-root` grant of their Flathub
entry; flatnix applies these as Flatpak does, and
`apps.<name>.permissions = [ "--nofilesystem=host" ]` narrows one.
`warnBroadGrants = true` also lists them (for app IDs known at evaluation
time) in one evaluation warning. The NixOS report ends with one section per
Home Manager user (each user's own report,
`…config.home-manager.users.<user>.home.flatnixReport`; standalone:
`.#homeConfigurations.<user>.config.home.flatnixReport`).

**Home Manager.** Inside NixOS nothing else is needed. When Home Manager's
NixOS module is imported, the flatnix HM module is added to
`home-manager.sharedModules` and inherits the NixOS settings. For standalone
Home Manager:

```nix
homeConfigurations.me = home-manager.lib.homeManagerConfiguration {
  modules = [ flatnix.homeManagerModules.default { security.flatnix.enable = true; } ];
  # ...
};
```

Standalone Home Manager has no `/etc/flatnix/host.json`. The launcher then
computes host closures (GPU drivers, fonts) with `nix-store -qR` the first
time and caches them in `$XDG_RUNTIME_DIR/.flatnix/cache`. Standalone Home
Manager cannot see whether the system runs xdg-desktop-portal; the launcher
warns at start-up when the document portal is missing.

## Options

All options live under `security.flatnix` (the same names in NixOS and Home
Manager). The full rendered reference is in `nix build .#options-doc`.

| option | default | meaning |
|---|---|---|
| `enable` | `false` | wrap GUI apps |
| `defaultPolicy` | `"strict"` | unmatched apps: `strict` profile, or `unsandboxed` |
| `desktopComponents` | `"unsandboxed"` | detected desktop components: `unsandboxed`, or `report-only` (sandbox them anyway) |
| `userLaunchers` | `[ ]` | launcher packages your configuration wrote, trusted like it (Home Manager's `xdg.desktopEntries` are recognised without this) |
| `apps.<name>` | `{ }` | per-app overrides, see below |
| `exclude` | `[ ]` | never wrap these (pnames or packages) |
| `useBuiltinExcludes` | `true` | apply `lib/data/excludes.json` |
| `warnBroadGrants` | `false` | one informational warning listing apps that keep a Flathub home/host filesystem grant |
| `extraPackagesToWrap` | `[ ]` | force-wrap (and install) these, ignoring heuristics and built-in excludes |
| `hardening.readOnlyRoot` | `true` | `--remount-ro /`, `$HOME` as a tmpfs |
| `wayland.securityContext` | `"auto"` | `auto`, `require` or `off` |
| `systemdScope` | `true` | one transient scope per app instance |
| `documentPortal` | `true` | document portal mount and file forwarding |
| `a11yBus` | `true` | proxy the accessibility bus |
| `runtimeOverrides` | `false` | experimental: read `flatpak override`-style files from `/etc/flatnix/overrides` and `$XDG_DATA_HOME/flatnix/overrides` at launch |
| `hostClosureFallback` | `"nix-store"` | for host store paths missing from `host.json` |
| `wrapServicePackages` (NixOS) | `true` | also wrap `services.dbus.packages` |
| `wrapSystemdPackages` (NixOS) | `true` | also wrap `systemd.packages` |
| `homeManager.enable` (NixOS) | `true` | inject the HM module into `home-manager.sharedModules` |
| `extraHostClosureRoots` (NixOS) | `[ ]` | extra roots for `/etc/flatnix/host.json` |
| `package`, `database`, `seccompFilters` | from this repo | launcher, Flathub DB, BPF filters |
| `wrapPackage` (read-only) | | the configured wrap function, for packages set elsewhere |
| `cli.<name>` | `{ }` | opt-in sandboxes for command-line tools, see [below](#sandboxing-cli-tools-and-coding-agents) |
| `cliShell.default` | `null` | the `cli` entry `flatnix-shell` uses without `-s` |

Escape hatches:

- `passthru.flatnixSkip = true` on a package is always respected.
- `exclude` takes package names or packages.
- `apps.<name>.enable = false` turns off wrapping for one app.

## Per-app overrides

The keys of `apps` are either a **package name** (`lib.getName`, matched at
evaluation time) or an **app ID** (contains a dot, matched at build time).
When both match, the package-name entry is applied last.

Prefer package-name keys. App IDs are only known when a wrapper is built, so
every app-ID key (even one that matches nothing) is passed to every wrapper:
adding or changing one rebuilds all wrappers (on a desktop about 200 small
derivations, against about 15 for a package-name key). Unknown package-name
keys get a "did you mean" warning; app-ID keys are not checked.

```nix
security.flatnix.apps = {
  # Flatpak `override` syntax, applied after the Flathub permissions
  firefox.permissions = [ "--filesystem=xdg-download" "--nosocket=x11" ];

  # keyed by app ID
  "org.gnome.TextEditor".permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ];

  # start from nothing instead of the Flathub entry
  someapp = {
    replacePermissions = true;
    permissions = [ "--socket=wayland" "--device=dri" ];
  };

  # an app Flathub doesn't know under its nixpkgs name
  myapp.appId = "org.example.MyApp";

  # environment, extra binds, host variables passed through
  otherapp = {
    environment = { FOO = "1"; BAR = null; };   # null = unset
    extraBinds = [ { src = "/run/media"; mode = "ro"; } ];
    envPassthrough = [ "MY_TOKENLESS_SETTING" ];
  };

  # don't wrap this one at all
  gimp.enable = false;
};
```

`permissions` accepts the context options of `flatpak override`:

- `--share`, `--socket`, `--device`, `--allow` and their negations and `-if`
  forms;
- `--filesystem`, `--nofilesystem` and `--persist`;
- `--env` and `--unset-env`;
- `--own-name`, `--talk-name` and `--no-talk-name`, plus the `--system-*`
  and `--a11y-own-name` forms;
- `--add-policy` and `--remove-policy`;
- `--usb` and `--nousb`.

Each value is one string `--<option>=<value>`. Anything else, an unknown
filesystem mode suffix (`:rwx`, `:RO`; only `:ro`, `:rw` and `:create`), or
a path that would expose flatnix's or Flatpak's bookkeeping, is rejected
when the configuration is evaluated or built.

Restrictions you made with `flatpak override` or Flatseal for the same app
ID (or globally) also apply to the flatnix app at launch; grants in those
files do not.

`extraBinds` refuses destinations and sources that would break the sandbox,
such as `/`, `/proc`, `/run/flatpak`, the bus, Wayland, `at-spi` and `doc`
sockets in the runtime directory, `/run/systemd`, `/nix/var` and `~/.var`.

Packages installed through other options (`services.*.package`,
`programs.*.package`) are not seen by the hook. Wrap them yourself, e.g. in
Home Manager (`services.flameshot` is a Home Manager option):

```nix
services.flameshot.package = config.security.flatnix.wrapPackage pkgs.flameshot;
```

or in NixOS, for a unit that starts an app:

```nix
systemd.user.services.myapp.serviceConfig.ExecStart =
  "${config.security.flatnix.wrapPackage pkgs.myapp}/bin/myapp";
```

## Sandboxing CLI tools and coding agents

Terminal programs are not sandboxed by `enable`: a compiler or `grep` must
see your files. For tools that act on their own, such as coding agents
that read a project, run commands and talk to a remote service, you can
opt in per tool (independent of `enable`):

```nix
security.flatnix.cli.my-agent = {
  package = pkgs.some-agent;      # any package with programs in bin/
  network = true;
  extraPackages = [ pkgs.git pkgs.ripgrep ];   # what it may run
};
```

> **Warning: the tool can plant code that your host runs by itself.** The
> project is writable, and some programs on your host run or obey files
> in it without asking: a version-control tool's hooks and repository
> configuration, a `.envrc` that direnv loads on `cd`, a shell prompt
> that calls such tools on every `cd`. Whatever the tool writes there
> runs **outside the sandbox**. By default flatnix makes the well-known
> ones read-only at the project root (`protectHostExecuted`, below), but
> no list covers files the tool **adds**, nor repositories below the
> project root (see "What the tool still has").

The programs in the package's `bin/` are then wrappers. Each starts in a
sandbox with:

- **the project**, read-write at its real path: the working directory
  (`projectDir`: `"cwd"` or a fixed path; `projectRootMarkers` makes it
  the nearest directory at or above that has one of the names you list).
  Your home directory, its ancestors, `/`, `~/.var`, system directories
  and directories every user can write (`/tmp`: other programs' sockets
  are there) are refused, and so is a working directory reached through
  a symbolic link that leads out of its directory (a sandboxed tool could
  have planted it);
- **a private home** `~/.var/cli/my-agent` as `$HOME` and XDG directories.
  The tool keeps its configuration, state and login there, wherever it
  puts them: log in once inside the sandbox. flatnix knows nothing about
  any tool, nor about any project format; `homePerProject = true` gives
  each project its own home;
- nothing else of your home, no session bus, display, sound or GPU, no
  SSH agent, no Nix daemon, and only loopback networking unless granted;
- an allowlisted environment (`envPassthrough` adds names, e.g. an API
  key variable; `env` sets values);
- Flatpak's seccomp filter, and a terminal that works as usual (TUIs,
  ^C, ^Z, window size, exit status).

`flatnix-shell [-s NAME] [DIR] [-- CMD...]` starts a shell (the entry's
`shell`) or CMD in the same sandbox, limited to DIR: a lightweight dev
container. An entry without `package` is a shell-only sandbox:

```nix
security.flatnix.cli.dev = { network = true; allowNixDaemon = true; };
# flatnix-shell -s dev ~/src/project -- nix develop
```

Generic grants, all off by default: `network`, `allowSshAgent` (your
agent's keys can be used, not read), `portals` (a session bus filtered to
the desktop portals), `binds` (`{ src = "~/.ssh/known_hosts"; dest =
"~/.ssh/known_hosts"; }`: `~` is your home in `src`, the private home in
`dest`), `inheritPath` (run what a `nix shell` put on `PATH`),
`allowNixDaemon`, `allowUserNamespaces` and Flatpak finish-args in
`permissions`.

### Files your host runs by itself (`protectHostExecuted`)

One list of project files is built in, as a deliberate exception to
flatnix's rule of no per-tool knowledge: files that widespread host
programs run or obey **by themselves**, so that a tool which writes them
gets code run outside its sandbox the next time you `cd` into the
project or run git there. They are conventions of security-critical host
tools, not configuration of the sandboxed tool. The default:

| path | why |
|---|---|
| `.git/config`, `.git/config.worktree` | every git command obeys it, including the one your prompt runs: `core.fsmonitor`, `core.pager`, `core.hooksPath`, aliases, filter and diff drivers run commands (`config.worktree` with `extensions.worktreeConfig`) |
| `.git/hooks` | run by commit, merge, checkout, push |
| `.envrc` | direnv runs it on `cd` (once allowed, or at once under a trusted prefix) |
| `.direnv` | direnv's directory: environments that extensions such as nix-direnv load from cache without a new `direnv allow`, and `bin` directories that `layout` puts on `PATH` |

Each path that **exists** when the sandbox starts is read-only inside
(the directories above it cannot be renamed, and a symbolic link in the
way refuses the launch). When `.git` is a file (a linked worktree or a
submodule checkout), that file is read-only, so the tool cannot point it
at a git directory of its own. Commits still work: objects, refs and the
index stay writable; commands that change the repository's
configuration (`git config`, `git remote add`, setting an upstream
branch) fail inside. Setting an upstream fails quietly: `git switch
<remote-branch>`, `git checkout -b x origin/main` and `git push -u` print
"could not write config file" but exit 0, and `git switch` still says
"set up to track", although no upstream was recorded. A path that does **not** exist is left alone, and
the tool can create it: blocking it would need a mount point in your
project on the host (an empty `.git` or `.envrc` directory there), which
changes how git and direnv see the project. direnv still asks before it
runs a new `.envrc`, unless you trust the directory by prefix.

The paths are relative to the **project root** only. Repositories below
it are not protected: if you start the tool in a directory of checkouts
(`cd ~/src`), a workspace with vendored clones, or a repository that
holds another one (not a submodule), the tool can change
`repo/.git/config` and `repo/.git/hooks` of each of them. The launcher
prints a notice when the root has none of the paths but a directory
right below it does; start the tool inside the repository you work on.

If a symbolic link sits at one of the paths, the launch is refused: the
path cannot be protected, and a sandboxed tool may have planted the
link. Check where it points and remove it.

Mercurial is not on the list: hg reads several files that the tool can
add next to `.hg/hgrc` (`hgrc-not-shared`, a `sharedpath` with `shared`
in `requires`), and `hg init` creates no hgrc at all, so a read-only
hgrc would protect almost nothing. For a Mercurial project list
`.hg/hgrc`, `.hg/hgrc-not-shared` and `.hg/requires` in
`projectReadOnly` (docs/cli-sandbox.md §11).

```nix
security.flatnix.cli.my-agent.protectHostExecuted = [ ".git/config" ".git/hooks" ]; # fewer
security.flatnix.cli.my-agent.protectHostExecuted = [ ];  # off (the report flags it)
```

### Describing your projects

Everything else about your projects is generic options. For git
checkouts, for example:

```nix
security.flatnix.cli.my-agent = {
  # …
  projectRootMarkers = [ ".git" ];                  # the checkout, not the subdirectory
  projectReadOnly = [ ".envrc" "scripts/hooks" ];   # more paths, also when missing
  binds = [ { src = "~/.gitconfig"; optional = true; } ];  # your identity, read-only
};
```

`projectReadOnly` adds paths of your own (add every file that something
on your host runs or loads from your projects, for example a `mise.toml`
your shell trusts, or the directory `core.hooksPath` names). It works like
`protectHostExecuted`, except that a missing path, or its first missing
parent, is masked by an empty read-only directory, so the tool cannot
create it; bubblewrap leaves that directory in the project on the host.
Both protect only what they name: a file the tool **adds** elsewhere is
not covered, and for git several new files redirect it (see below). A
bound configuration file is readable by the tool, with any token in it.
The project is only what the root is: a linked worktree's or submodule's
git directory outside it is not visible unless you bind it, and then
nothing protects its configuration.

**What the tool still has, by design:**

- **The project and its auth token.** It can read every file in the
  project (including untracked secrets such as `.env`), rewrite or delete
  it, including git history: keep a remote or a backup. With `network` it
  **can send the project and its token anywhere**; the sandbox does not
  filter destinations. With the host network namespace it also reaches
  services on your loopback and abstract Unix sockets of the host.
- **Code you run later, and code that runs by itself.** Whatever the
  tool writes, you may run on the host: build files, scripts, `.envrc`,
  a flake's `shellHook`, the code itself. Some host tools also run files
  from the project **without you asking**, as soon as you or your shell
  prompt use them there. Git is the common case: its repository
  configuration and hooks run commands (`core.fsmonitor`, hooks, filters,
  pagers); `protectHostExecuted` keeps the tool from changing them, but
  it can still add new files that git obeys, and change some it already
  has: a `commondir` or `config.worktree` file in the git directory (and
  the existing `.git/worktrees/<name>/commondir` of each linked worktree,
  so that **your other worktrees**, outside the project and invisible to
  the tool, run a configuration it planted on their next `git status`), a nested
  repository that it records as a submodule (git then runs that
  repository's configuration from a plain `git status` in **your**
  checkout), a repository in a subdirectory (it runs as soon as a
  git-aware prompt shows that directory), or a half-finished rebase whose
  todo list runs on `git rebase --continue`. A repository that has
  submodules keeps their git directories (`.git/modules`) writable, and
  each submodule's `.git` file inside the project is not protected
  either. `protectHostExecuted` and `projectReadOnly` are defence in
  depth, not a boundary: after a session, run git on the
  project inside `flatnix-shell`, or inspect `.git` and new nested
  repositories before you run git on the host. Review the diff before
  you run anything the tool wrote.
- **Your terminal.** It can write escape sequences (titles, hyperlinks,
  clipboard writes on terminals that allow OSC 52); injecting input
  (`TIOCSTI`) is blocked.
- **`allowNixDaemon`** lets it build and realise arbitrary derivations,
  see the whole `/nix/store` and download through the daemon even without
  `network`. If your user is in `nix.settings.trusted-users`, it is
  equivalent to root. The module warns.
- **Tools with their own bubblewrap sandbox** (for the commands they
  run) fail inside flatnix by default ("No permissions to create a new
  namespace"): turn the tool's own sandbox off in its configuration,
  since flatnix already sandboxes it, or set `allowUserNamespaces`.
  That grant exposes the kernel's user-namespace attack surface and uses
  a flatnix-only seccomp variant. Tools whose own sandbox uses Landlock
  and seccomp nest without it.

`system.build.flatnixCliReport` lists the entries and their grants. Design,
threat model and tests: [`docs/cli-sandbox.md`](docs/cli-sandbox.md).

## Debugging

Each wrapped binary is a two-line script that names its profile:

```sh
$ cat $(command -v gnome-text-editor)
#!/nix/store/…-bash-…/bin/bash
exec /nix/store/…-flatnix-run-…/bin/flatnix-run --profile /nix/store/…/share/flatnix/org.gnome.TextEditor.profile.json -- /nix/store/…-gnome-text-editor-…/bin/gnome-text-editor "$@"
```

Useful commands, with `P` set to that profile path:

```sh
# The exact bwrap argv, without starting anything (dry run, no side effects)
flatnix-run --profile "$P" --print-bwrap-args
flatnix-run --profile "$P" --print-bwrap-args=json --with-proxy   # + proxy argv and env

# Log every launcher decision to stderr
FLATNIX_DEBUG=1 gnome-text-editor

# Log the D-Bus traffic the proxy filters (like flatpak run --log-session-bus)
FLATNIX_LOG_DBUS=session,system,a11y gnome-text-editor

# Validate a profile
flatnix-run --check-profile "$P"

# Inspect the permissions and why they were chosen
jq '.match, .permissions' "$P"

# Running instances (flatnix instances are listed like Flatpak ones)
flatpak ps
```

Launcher exit codes: `125` for a bad profile, command line or refused
command; `126` when setup fails (proxy, instance directory, bwrap); `127`
when the command is not found. Otherwise the app's own exit status is
returned. The launcher waits for the sandbox and forwards signals to it, so
`timeout`, `kill <launcher pid>`, ^C and ^Z behave as for an unsandboxed
program, and terminal programs keep their terminal (architecture.md §6.12).
A single-instance app (Firefox, for example) that is already running
receives a new launch's arguments over D-Bus; the new launch then exits 0
at once while the first instance keeps running, as with Flatpak.

If an app misbehaves, first check its report line, then try a temporary
override:

1. Grant one permission at a time with `apps.<name>.permissions`.
2. If that does not help, set `apps.<name>.enable = false` to confirm the
   sandbox is the cause.

The differential probe in [`tests/probe/`](tests/probe/README.md) compares
what an app sees under flatnix and under real Flatpak.

## Refreshing the Flathub database

`db/*.json` is a vendored snapshot of Flathub's built app metadata, taken
from the OSTree summary (about 10 requests, 18 MB). To refresh it, run this
in a writable checkout:

```sh
nix run .#flathub-db-update -- db            # scrape and swap in the new files
nix run .#flathub-db-update -- db --validate # also cross-check a sample against `flatpak remote-info`
```

Then review the diff, run `nix flake check`, and commit. The format is
described in [`db/README.md`](db/README.md). Wrappers read the DB at build
time, so a refresh rebuilds all wrappers. They are small.

## Using the library directly

```nix
# wrap one package with your own pkgs
flatnix.lib.wrapPackage { inherit pkgs; package = pkgs.gnome-calculator; }

# the whole library (wrapPackage, mkWrapFn, report, parseFinishArgs, ...)
(flatnix.lib.mkFlatnix pkgs).wrapPackage {
  package = pkgs.swayimg;
  permissions = [ "--filesystem=xdg-pictures:ro" ];
}
```

`overlays.default` adds `flatnix-run`, `flatnix-mkprofile`,
`flatnix-seccomp-filters`, `flatnix-flathub-db` and `flatnixLib` to a package
set. The modules do not need the overlay. The library's arguments are
documented in [`lib/README.md`](lib/README.md) and `docs/interfaces.md` §4.

## Development

```sh
nix develop                          # toolchain for all components
nix flake check                      # everything, VM tests included (x86_64; needs KVM)
nix flake check --option allow-import-from-derivation false   # also proves evaluation is IFD-free
nix build .#checks.x86_64-linux.vm-sandbox -L                 # one check
nix fmt                              # nixfmt
just                                 # lists the lint, unit-test and VM-test tasks (inside the dev shell)
```

How to contribute (dev shell, git hooks, branches, commit messages) is in
[`CONTRIBUTING.md`](CONTRIBUTING.md); how to report a vulnerability is in
[`SECURITY.md`](SECURITY.md). Changes are listed in
[`CHANGELOG.md`](CHANGELOG.md).

Checks:

| check | what it covers |
|---|---|
| `launcher`, `launcher-probe` | the Rust launcher with `cargo test` |
| `seccomp-filters`, `seccomp-behaviour` | the 16 filters, each exercised under bwrap |
| `flathub-db`, `db-units`, `db-consistency` | the DB package; parser unit tests; cross-file consistency (alias and index targets exist) |
| `profile-schema` | the example profiles validate against `launcher/profile.schema.json` |
| `mkprofile`, `lib-tests` | the wrapper builder and its suite: real wrappers of several apps, every profile accepted by `flatnix-run --check-profile` |
| `eval-nixos`, `eval-nixos-disabled`, `eval-home-manager-stub`, `eval-broad-grants`, `eval-graphics-32bit` | module evaluation; with `enable = false` the system is unchanged; the `warnBroadGrants` warning; with `hardware.graphics.enable32Bit` the 32-bit driver root is in `/etc/flatnix/host.json` (x86_64 only) |
| `eval-home-manager-nixos`, `eval-home-manager-standalone`, `home-manager-standalone` | the real Home Manager: as a NixOS module (`useUserPackages`) each package is wrapped on its own and `home-manager-path` passes the NixOS hook untouched; a standalone configuration evaluates without warnings and its `activationPackage` builds |
| `consumer` | a minimal NixOS system that uses the module builds |
| `vm-basic`, `vm-sandbox` (alias `nixos-basic`), `vm-sandbox-dbus-daemon`, `vm-strict`, `vm-process`, `vm-wayland`, `vm-gpu`, `vm-dbus-precedence-*`, `vm-electron`, `vm-electron-inner-sandbox`, `vm-home-manager-{nixos,standalone}` | NixOS VM tests: real launches (under a headless sway where the test needs a display), the probe inside the sandbox, the invariants of `docs/architecture.md` §1, signals and terminals, GPU devices and drivers, Electron and Chromium apps, Home Manager-installed apps (see [`tests/vm/README.md`](tests/vm/README.md)) |
| `vm-sockets` | the sound, X11 and accessibility sockets against real servers in the VM: PipeWire with pipewire-pulse (`sockets=pulseaudio`, `xdg-run/pipewire-0`), Xwayland with cookie authentication (`x11`, `fallback-x11`, the filtered Xauthority) and the at-spi bus proxy |
| `options-doc`, `probe` | rendered option docs; the static probe |

Flakes only see files that git tracks. Before evaluating a checkout that
has new files, run `git add -N <file>` or `git add`.

The Home Manager checks need the flake input `home-manager`, which only
`checks` uses: the modules, packages and library do not. Flake inputs are
fetched when first accessed, so a configuration that uses flatnix never
downloads it. To keep its lock entry out of your `flake.lock` as well,
add `inputs.flatnix.inputs.home-manager.follows = "";`.

## Project layout

```
flake.nix               packages, lib, modules, overlay, checks, devShell
launcher/               flatnix-run (Rust): profile → bwrap argv, instance dir, D-Bus proxy, Wayland, portals
  profile.schema.json   the profile format (docs/profile-schema.md)
lib/                    wrapPackage & co (Nix) and the wrapper builder flatnix-mkprofile (lib/mkprofile, Python)
  data/                 curated app-ID aliases, built-in excludes, nixpkgs-specific permission fixes
modules/                NixOS and Home Manager modules (shared options in common-options.nix)
seccomp/                Flatpak's setup_seccomp() ported to a generator; the 16 pre-generated filters
db/                     Flathub permission DB snapshot, scraper and refresh script
tests/vm/               NixOS VM tests
tests/probe/            sandbox probe and the flatnix-vs-Flatpak comparison
tests/flake-checks.nix  the other integration checks
nix/devshell.nix        the development shell (linters, formatters, test runners, git hooks)
docs/                   architecture (decisions, parity table), interfaces, profile schema
```

## License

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
