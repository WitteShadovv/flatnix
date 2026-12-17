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
- [Moving existing app data](#moving-existing-app-data)
- [Sharing data with unsandboxed programs](#sharing-data-with-unsandboxed-programs)
- [Firefox-based browsers](#firefox-based-browsers)
- [Sandboxing CLI tools and coding agents](#sandboxing-cli-tools-and-coding-agents)
- [Background apps, autostart and launchers](#background-apps-autostart-and-launchers)
- [Theming](#theming)
- [Debugging](#debugging)
- [Updates and permission changes](#updates-and-permission-changes)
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
   - It applies Flatpak's export rules to what the host reads from the
     wrapper: only Flatpak's allowed desktop-entry and D-Bus keys, MIME
     packages without content sniffing, search providers disabled until you
     enable them, KRunner plugins only for the app's own bus names
     ([architecture.md §5.4.1](docs/architecture.md#541-export-sanitisation-flatpaks-export-rules),
     with the trade-offs).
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

Every security trade-off, caveat and default you may want to change is
listed in one place, each with its risk, who it affects, how to choose and
a recommended configuration:
[`docs/security-tradeoffs.md`](docs/security-tradeoffs.md). This section
and Known gaps below have the details.

Two defaults are stricter than Flatpak
([`docs/wayland-only.md`](docs/wayland-only.md)):

- **X11 policy** (`x11 = "wayland-preferred"`): an app that declares
  Wayland (`--socket=wayland`, also conditionally) never gets X11 while the
  session has a Wayland display. Its `x11` grant becomes `fallback-x11`, so
  on a session without Wayland it still gets X11, as Flatpak's
  `fallback-x11` does. The only exception is an app whose programs are
  X11-only clients: the build keeps its X11 when nothing the app runs
  carries Wayland window code (xdg-shell client code in the programs, the
  libraries they link or `dlopen()`, the app's own packages, its
  toolkits' plugins and the library directories its wrappers name, such as
  a Qt 5 app's `QT_PLUGIN_PATH`), that search was complete, and a program
  it runs, a file of that program's package or a library it links directly
  imports an X11 connection call (`XOpenDisplay`, `xcb_connect`, the X
  Toolkit's `XtOpenApplication` and kin): xterm, xeyes, st, feh,
  mupdf-x11, emacs' default Lucid build, Octave (`CHECK: X11 kept:
  <program> uses X11 (imports <symbol>) and has no Wayland client code`).
  Every unclear case loses X11 (fail-closed): Python apps, toolkits loaded
  at run time, an incomplete search, Java apps (nixpkgs' OpenJDK links
  GTK 3 into every JVM, Temurin's wrapper puts it on `LD_LIBRARY_PATH`),
  the Steam client (`CHECK: X11 removed (wayland-preferred): no Wayland window
  code found, but no X11-only evidence either`); see
  [`docs/wayland-only.md` 2.6](docs/wayland-only.md#26-x11-client-detection-owner-decision-2026-12-14)
  for the rule and the measurements. The detection never adds X11; a
  package that declares X11 and carries an X11-only client keeps it, as
  under Flatpak, so to enforce the rule for an app set
  `apps.<name>.x11 = "wayland-preferred"` or `x11 = "deny"`. Apps without
  Wayland keep X11, and the report marks them `CHECK: X11 app`. The policy
  only takes grants away: it never adds `wayland` to an app that did not
  ask for it, and it sets no toolkit-specific variables or arguments (an
  x11-only app gets Wayland only through
  `apps.<name>.permissions = [ "--socket=wayland" ]`). Of the 4199 Flathub
  apps (database of 2026-12-14), 1141 get X11 on a Wayland session under
  Flatpak; with this policy 908 do (the `x11`-only apps) plus those of the
  233 `wayland` + `x11` apps
  whose packages are X11-only clients, with `x11 = "deny"` none, provided
  Landlock is in effect for the apps that share the network (below).
  **This breaks apps that need X11 although they declare Wayland**
  (Flatpak's meaning of `wayland` + `x11` without `fallback-x11`) whenever
  the detection cannot prove it, see Known gaps; the report marks every
  rewritten app `CHECK`, and `apps.<name>.x11 = "flatpak"` gives it its X11
  back.
- **Landlock IPC scoping** (`landlock = "auto"`, Linux 6.12+): the sandbox
  cannot connect to abstract unix sockets created outside it nor signal
  processes outside it. Under Flatpak an app with `--share=network` shares
  the host's network namespace and with it every abstract socket on the
  host: the X server's `@/tmp/.X11-unix/X0` (so taking the X11 socket away
  would not stop such an app from talking to the X server), legacy abstract
  D-Bus/IBus sockets, other sandboxes' sockets. 2593 Flathub apps share the
  network. Path sockets (Wayland, PipeWire/PulseAudio, the D-Bus proxy,
  ssh/gpg agents, Chromium's singleton socket) are not affected. One
  exception: an app that is granted a local X11 display *and* the network
  gets only the signal scope, because libxcb does not fall back from a
  refused abstract X socket to the path one; the report says so.

  **Without Landlock** (an older kernel, Landlock not in `lsm=`, or
  `landlock = "off"`) the X11 policy still removes the X11 socket and
  `DISPLAY`, but an app with `--share=network` can still reach the X
  server's abstract socket, as under Flatpak; X servers that accept local
  clients without a cookie (wlroots' Xwayland) then give it full X11
  access. The launcher prints a warning on every such launch when `DISPLAY`
  names a local display, and the report has a `CHECK` for
  `landlock = "off"`. Under `x11 = "deny"` an app with the network fails
  closed instead: `landlock = "auto"` then acts like `"require"` and refuses
  to start (exit 126) without Landlock; on a kernel older than 6.12 that is
  every network app under `x11 = "deny"`. `apps.<name>.landlock = "off"`
  accepts the risk for one app (the error says so); the default
  `wayland-preferred` never refuses, it warns. `landlock = "require"`
  refuses for every app.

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
  write access to autostart, systemd, D-Bus service, `~/.local/bin` or shell
  and session start-up locations, or to a directory that contains them
  (`xdg-config`, `xdg-data`, `~/.local`). The report
  lists them as `CHECK`; grant one with `apps.<name>.permissions` if you
  want Flatpak's behaviour for that app;
- routes every command of a sandboxed package's user units through the
  launcher, drops the links that would enable them at login, and leaves out
  shell start-up/completion scripts and the plugin directories (Qt, GTK,
  GStreamer, audio plugins, …) that unsandboxed programs load.

`filesystems=home`/`host` with write access stays as powerful as under
Flatpak: such an app can edit your shell start-up files.

**Host theming is read-only exposure Flatpak does not do.** With
`hostTheming` (the default) every app can read your GTK themes, KDE colour
schemes, the icon and cursor themes in your home directory and your toolkit
configuration (`~/.config/gtk-3.0`, `gtk-4.0`, `kdeglobals`, and the
configuration and theme directories named like the selected Qt plugins),
but not GTK's `bookmarks`. A Qt app also
gets the Qt platform-theme and style plugins your environment selects, as
code from your Nix profiles' store paths (never from a writable directory).
A symlink in those directories is followed only into the store or into your
theme directories, never to another host path. An app that can *write* any
of them (a `home` or `xdg-config` grant) can already change what your
unsandboxed GTK and Qt apps load. `hostTheming = false` gives Flatpak's
behaviour (see [Theming](#theming)).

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
  `userns` and `nsnomount` variants exist only for cli sandboxes and apps
  with `allowUserNamespaces`). This was checked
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
| `buildFHSEnv` apps (FHS mode) | the package's FHS root (`/usr`, `/lib*`, `/bin`, its own `/etc` entries) inside the one flatnix sandbox; its own bubblewrap script never runs, no host `/etc` and no host directories are mounted, `ld.so.cache` lives on a small writable tmpfs | — (Flathub apps ship their own runtime) |
| `/etc` | a small synthesized set: passwd, group, nsswitch, fonts, CA bundles, ALSA, timezone, machine-id | the runtime's `/etc` |
| host environment | an **allowlist** of variables | everything except an unset list |
| root filesystem | remounted read-only, with `$HOME` as a tmpfs (`hardening.readOnlyRoot`) | writable tmpfs |
| GPU, fonts, icons | host `/run/opengl-driver` and NixOS fontconfig; the icon themes from your profiles | GL extensions, runtime fonts |
| themes | the host's GTK themes, `~/.themes`, `~/.icons`, toolkit configuration and the selected Qt theme plugins from your Nix profiles, read-only (`hostTheming`) | theme extensions; your files only with a `--filesystem` grant |
| runtime-dir guard | extra refusal of `.flatpak`, `.flatpak-helper`, `.dbus-proxy` and `.flatnix` paths, even under `host` | — |
| app ID | from metainfo and desktop IDs (corroborated by the package's program names) and an alias table, never guessed; unknown apps get the strict profile | the manifest, bound to the signed remote |
| Flathub grants of well-known host-run locations (the Flatpak and systemd bus names, container sockets, writes to autostart, systemd user units, shell start-up files) | not applied unless you grant them per app; Flathub's other grants are applied, including ones a host program may load code from (see "Sharing data with unsandboxed programs") | applied |
| `flatpak override` / Flatseal files | their restrictions apply, their grants do not; a broken or unreadable file stops the launch | both apply; a broken file stops the launch, an unreadable one is ignored |
| systemd scope | `app-flatnix-<appid>-<id>.scope`, and none inside a `.service` | `app-flatpak-…` |
| X11 next to Wayland | `x11` becomes `fallback-x11` (`x11 = "wayland-preferred"`) | as declared |
| `XDG_SESSION_TYPE` | names the only display in the sandbox (`x11` for an app without Wayland, `wayland` for one without X11), so Chromium and Electron up to Chromium 156 pick a display they can reach; an app's own `environment` value wins | the host's value |
| abstract unix sockets, signals | Landlock scopes both to the sandbox (`landlock = "auto"`, Linux 6.12+) | shared with the host netns (`--share=network`); signals only limited by the pid namespace |
| DynamicLauncher portal | not reachable unless `apps.<name>.dynamicLauncher = true`; every other portal as in Flatpak | reachable by every app |

The strict default profile is `--share=ipc --socket=wayland
--socket=fallback-x11 --device=dri`: a window and the GPU, but no network,
no audio, no host files and no bus names. Files reach the app only through
the FileChooser and Documents portals.

### Known gaps

The same gaps, with defaults and recommendations, are summarised in
[`docs/security-tradeoffs.md`](docs/security-tradeoffs.md).

- **Background portal, dynamic-launcher portal next to Flatpak.** They write
  `flatpak run <app id>` command lines, which flatnix's `flatpak` shim
  serves ([Background apps, autostart and
  launchers](#background-apps-autostart-and-launchers)). With
  `services.flatpak.enable` (standalone Home Manager: a host `flatpak`)
  the shim is off unless you set `flatpakShim.enable = true`, with a
  warning: the autostart entries and app-installed launchers of flatnix
  apps then reach the real Flatpak and fail, or start a real Flatpak app
  of the same ID, and the real Flatpak runs these lines without the
  shim's checks (below). Launchers installed through the DynamicLauncher portal
  get no `TryExec`, so they stay in the menu after the app is removed
  (starting one then fails).
- **`org.freedesktop.portal.Flatpak` Spawn: only on request.** With
  `spawn.enable` (on by default) an app whose `apps.<name>.spawn` (or
  `spawn.defaultAccess`) is `sandbox` or `all` can start sub-sandboxes
  (`flatpak-spawn --sandbox`, Spawn with the `SANDBOX` flag): each one is
  strictly narrower than its caller (no home, no app data, no D-Bus, only
  the display, sound and devices the caller has and asks for). Apps in
  zypak mode get `sandbox` automatically. Relaunches (Spawn without
  `SANDBOX`: the same app with the same permissions, optionally with its
  own `/usr`, what Steam's pressure-vessel uses) need
  `apps.<name>.spawn = "all"`. The default is `none`. Flatpak allows both
  to every app; flatnix does not, because Flatpak has no permission for
  Spawn, so nothing in an app's metadata tells whether it needs it. A
  refused request exits 125; a refused relaunch's error names
  `spawn = "all"`. flatnix runs its own
  copy of flatpak-portal for this (`flatnix-flatpak-portal.service`) and
  does not touch a Flatpak installation. **With `services.flatpak.enable`
  Spawn for flatnix apps is off, with a warning**, because both portals
  need the same bus name and flatnix gives way: its own service is not
  installed and Flatpak is untouched. Then flatnix apps that start
  processes through Spawn cannot (their Spawn calls fail); other apps and
  real Flatpak apps are unaffected. The report says
  `Spawn: off (Flatpak enabled, see warning)` and marks apps that ask for
  Spawn. Set `spawn.interceptFlatpakPortal = true` to get Spawn anyway
  (opt-in: the system's flatpak-portal starts `flatnix-spawn`, which
  passes real Flatpak apps' Spawn calls to the real `flatpak` unchanged),
  or `spawn.enable = false` to silence the warning. Standalone Home
  Manager does the same when activation finds a host Flatpak's portal
  (the activation prints the warning and succeeds). An explicit
  `spawn.enable = true` next to Flatpak, without the interception, is an
  error. A package that brings its own `org.freedesktop.portal.Flatpak`
  service without `services.flatpak.enable` (e.g. `flatpak` in
  `environment.systemPackages` or a user's packages) fails the NixOS build
  with the choices. After a switch that changes the Spawn
  configuration, run `systemctl --user restart flatnix-flatpak-portal`
  (on NixOS with `interceptFlatpakPortal`: `flatpak-portal`; standalone
  Home Manager always uses `flatnix-flatpak-portal`), or wait until the
  portal exits by itself. See
  [`docs/spawn.md`](docs/spawn.md) §2.2.
- **Chromium- and Electron-based apps: Chromium's own sandbox.** Inside
  flatnix they cannot create user namespaces and there is no setuid helper,
  so Chromium's sandbox cannot start by itself.
  `security.flatnix.chromiumSandbox.{browsers,electron}` (and
  `apps.<name>.chromiumSandbox`) choose what happens
  ([`docs/spawn.md`](docs/spawn.md) §6):
  - `zypak` (default for both when Spawn is available, `spawn.available`:
    on by default, but off with `services.flatpak.enable` unless
    `spawn.interceptFlatpakPortal` is set): the app is wrapped and keeps
    Chromium's sandbox. flatnix starts it through
    zypak, which runs every sandboxed child process (renderers, sandboxed
    utilities) in an `org.freedesktop.portal.Flatpak` Spawn sub-sandbox:
    its own pid and network namespace, no home directory, no app data, no
    D-Bus, and Chromium's seccomp-bpf filter on top of flatnix's.
    chrome://sandbox says "You are adequately sandboxed". Electron windows
    that the app itself creates with `webPreferences.sandbox = false` (for
    example Signal's main window) stay unsandboxed by Chromium, as they are
    on the host; they are still inside the flatnix sandbox.
  - `disabled` (default for Electron without Spawn): wrapped, Chromium's
    sandbox switched off (`ELECTRON_DISABLE_SANDBOX=1` for Electron apps,
    `--no-sandbox` for browsers). Renderers are then isolated only by the flatnix sandbox
    around the whole app; the report marks them `CHECK: Chromium's own
    sandbox is DISABLED`.
  - `unsandboxed-app` (default for browsers without Spawn): the package is
    not wrapped at all (reason `chromium-own-sandbox`), so
    Chromium's sandbox works as on any desktop but the browser has your
    whole home directory and session; the report marks it `CHECK`.
    The detection signal is declared by the package and easy to forge, so
    any package can claim to be such a browser and stay unwrapped. Set
    `chromiumSandbox.browsers = "disabled"` to keep every detected browser
    wrapped (fail-closed) when Spawn is not available.

  `zypak` needs Spawn (evaluation error otherwise); without it the report
  and the Spawn-off warning say which apps this affects. Standalone Home
  Manager builds in zypak mode and, if activation finds a host Flatpak's
  portal, warns that those apps cannot start their sandboxed child
  processes. Detection uses no package or program names: Flathub base
  `org.chromium.Chromium.BaseApp` / `org.electronjs.Electron2.BaseApp`, or
  Chromium's setuid-sandbox host code in a program the app runs (Electron
  if it also reads `ELECTRON_DISABLE_SANDBOX`), found by the names that
  code reads (docs/spawn.md §6.5). Qt WebEngine apps are not affected
  (no setuid helper to stand in for). Firefox and other Gecko apps are
  not affected: they stay wrapped, and their own seccomp-bpf sandbox and
  file broker keep working inside flatnix (the report adds a `NOTE`).
  Their namespaces and chroot need `apps.<name>.allowUserNamespaces`
  ([Firefox-based browsers](#firefox-based-browsers)).
- **dconf defaults and locks** (`[X-DConf]`) are written to
  `/.flatpak-info`, but the dconf binds are not implemented (e.g.
  Calculator's `migrate-path` is not honoured).
- **No theme extensions.** Flatpak's `org.gtk.Gtk3theme.*` and Kvantum
  extensions have no equivalent; host theming mounts the host's themes and
  Qt theme plugins instead ([Theming](#theming)). A Qt plugin is only used
  when it was linked against the very qtbase build the app runs; with apps from
  another nixpkgs than your profiles' plugins, qt5ct, qt6ct, Kvantum and
  KDE's platform theme do not apply (the `gtk3` and `xdgdesktopportal`
  platform themes are part of qtbase and always work).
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
  shells, file managers, editors and IDEs, FHS game launchers (Lutris,
  Heroic, Bottles, steam-run, …; not Steam) and admin tools are left alone by default
  (`lib/data/excludes.json`). flatnix warns about installed editors,
  launchers and admin tools that this list excludes.
- **FHS mode** (`buildFHSEnv` packages such as `steam-run`): flatnix builds
  the package's FHS root inside its own sandbox instead of running the
  package's bubblewrap script, which cannot work inside flatnix. Multi-arch
  roots get the `multiarch` seccomp filter, so 32-bit programs run (tested
  with a 32-bit program in `vm-fhs-env`). As in Flatpak, that filter does
  **not filter socket families** (`AF_ALG`, `AF_VSOCK`, `AF_PACKET`, ...
  reach the kernel; `seccomp/README.md`), and here the package's metadata
  turns it on, so the report says `CHECK`;
  `apps.<name>.permissions = [ "--disallow=multiarch" ]` removes it. The
  package's own bubblewrap options (`extraBwrapArgs`, `extraPreBwrapCmds`)
  are **not applied**: a package does not pick its own sandbox grants;
  the report lists every one (`CHECK`) and `apps.<name>.extraBinds` or
  `permissions` grant what is needed. Each launcher of a package runs its
  own `runScript`; one whose program cannot be told apart fails the build.
  The other game launchers stay in the built-in excludes until each has
  its own VM test; `extraPackagesToWrap` sandboxes one anyway.
  `fhs.enable = false` passes every FHS package through unsandboxed
  instead.
- **Steam** (`programs.steam.enable`) runs sandboxed as
  `com.valvesoftware.Steam` with Flathub's permissions: all devices
  (controllers; the host still needs `hardware.steam-hardware`, which
  `programs.steam` enables), `/mnt`, `/media`, `/run/media` for extra
  libraries, network, X11/Wayland/sound. **Set
  `security.flatnix.apps.steam.spawn = "all";`**: Steam relaunches itself
  through Spawn for the Steam Linux Runtime (pressure-vessel, needed by
  Proton) and for its own start-up check, and flatnix allows relaunches
  only per app (see Spawn above); without it Steam's
  `steam-runtime-check-requirements` fails. **Also set
  `security.flatnix.apps.steam.x11 = "flatpak";`**: Flathub grants Steam
  both `wayland` and `x11`, so the default X11 policy
  (`wayland-preferred`, see "X11 policy" above) withholds X11 from it on a
  Wayland session, but the Steam client is an X11 program; without the
  setting its start-up check stops with "requires a correctly-configured
  desktop session, which must provide the DISPLAY environment variable"
  (the report marks Steam `CHECK: x11 -> fallback-x11`). Its data lives in
  `~/.var/app/com.valvesoftware.Steam` (shared with a Flathub Steam of
  the same ID); a library in `~/.local/share/Steam` is not visible until
  you move it there or grant it
  (`apps.steam.permissions = [ "--filesystem=~/.local/share/Steam" ]`).
  `apps.steam.spawn = "all"` needs Spawn to be available
  (`security.flatnix.spawn.available`, shown as `Spawn:` at the top of the
  report). It is by default, but not next to `services.flatpak.enable`:
  there set `security.flatnix.spawn.interceptFlatpakPortal = true;`
  (standalone Home Manager with a host Flatpak: also `spawn.realFlatpak`).
  Without Spawn, Steam is still sandboxed (flatnix never unwraps it for
  that), but every Spawn call of Steam fails: pressure-vessel cannot start
  games on the Steam Linux Runtime (every Proton game), and Steam's
  start-up check fails as without `spawn = "all"` (expected to stop Steam
  with its error message before the client starts; [unverified]). The
  report marks Steam with a `CHECK`. After turning Spawn on run
  `systemctl --user restart flatpak-portal` (or `flatnix-flatpak-portal`)
  once. Offline only Steam's bootstrap is tested; see the manual
  checklist in `tests/vm/README.md` before relying on it.
  A launch option `gamescope -- %command%` works: the game's container
  takes gamescope's `DISPLAY`/`WAYLAND_DISPLAY` from its caller and reaches
  gamescope's Xwayland through the shared network namespace (Flathub's
  `--share=network`; `docs/spawn.md` §5.12).
  More than one game per Steam session needs bubblewrap 0.12 or later
  (nixpkgs 26.05 and newer): each game container then gets its own loader
  cache; with an older bubblewrap flatnix-run warns and only the first
  game starts (`docs/spawn.md` §5.12 A).
  `exclude = [ "steam" ]` restores the unsandboxed Steam.
- **Gamescope with a sandboxed Steam.** Run gamescope inside Steam's
  sandbox, nested in your Wayland session: add it to Steam's FHS
  environment (`programs.steam.extraPackages = [ pkgs.gamescope ];`) and
  start a game with the launch option `gamescope <options> -- %command%`.
  Gamescope is then a Wayland client of your compositor like any window,
  and the game runs on gamescope's own Xwayland inside the same sandbox.
  Flathub's Steam does the same (its gamescope extension runs inside the
  Flatpak sandbox). This is not covered by a VM test (it needs a real GPU)
  [unverified]. `programs.gamescope.capSysNice` does not apply there: the
  capability is on a wrapper in `/run/wrappers`, which the sandbox
  neither contains nor could use (no new privileges), so gamescope runs
  without raising its own priority.
  Gamescope does not need your compositor's IPC socket when it is nested,
  and flatnix adds none for it: do not grant one (`$NIRI_SOCKET`,
  `$SWAYSOCK`, Hyprland's sockets below `$XDG_RUNTIME_DIR/hypr`). Their
  commands include starting programs (`niri msg action spawn`,
  `swaymsg exec`, `hyprctl dispatch exec`), which the compositor runs
  outside any sandbox with your full rights, so an app that can reach such
  a socket can leave the sandbox, also through a read-only grant
  (`connect()` works on a read-only bind). flatnix does not refuse such a
  grant: an `xdg-run/<x>` grant from Flathub is applied as it is, and one
  you add (`apps.<name>.permissions`, `extraBinds`) is applied and marked
  in the report (see "Sharing data with unsandboxed programs").
  A gamescope login session (`programs.steam.gamescopeSession.enable`) is
  something else: the display manager starts nixpkgs' `steam-gamescope`
  script by its store path, unsandboxed, and its gamescope is the session's
  compositor, unsandboxed like any compositor. The script starts `steam` by
  name from the session's `PATH`; in the nixpkgs flatnix is tested with
  that is the flatnix wrapper when `programs.steam` is sandboxed, but this
  session has no VM test either [unverified]: check with
  `flatpak ps` (flatnix instances are listed) whether Steam runs sandboxed
  there, and treat everything else that session starts as unsandboxed.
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
- **Imperative installs are not wrapped.** flatnix wraps the declarative
  package lists (`environment.systemPackages`,
  `users.users.<name>.packages`, Home Manager's `home.packages`, and on
  NixOS `services.dbus.packages` and `systemd.packages`). Apps installed
  or started with `nix profile install`, `nix-env -i`, `nix run` or
  `nix shell`, and packages set through other options
  (`programs.<x>.package`, `services.<x>.package`), run unsandboxed, and a
  copy in a profile that comes first on `PATH` wins over the wrapped one.
  Install GUI apps through the package lists, or wrap them with
  `config.security.flatnix.wrapPackage` ([Per-app overrides](#per-app-overrides)).
- **Same app ID as an installed Flatpak.** A Flathub-matched app and the
  installed Flatpak of the same app share `~/.var/app/<appid>` and the
  per-app runtime directories. This is intended: they have the same
  identity. An app ID that only the package claims (no corroborated Flathub
  match, no `appId` override) is refused while such a Flatpak is installed.
- **App IDs that only the package chose.** The app may own (and so talk
  to) `<appId>.*` on the session bus. Such an ID is never taken in the
  `org.freedesktop`, `org.a11y`, `org.mpris`, `org.gtk` or `org.flatnix`
  namespaces or above a Flathub ID, and the launch is refused while another
  program owns a bus name below it, or the session bus would start a host
  program for a name below it (architecture.md §5.2). Not covered: a
  service that starts after the app or whose D-Bus service file is outside
  `$XDG_DATA_HOME`/`$XDG_DATA_DIRS`/the system profile, and two unmatched
  packages with the same `pname`, which get the same
  `org.flatnix.<pname>` ID and share its data and portal permissions. Give
  unmatched apps you rely on an explicit `apps.<name>.appId`.
- **cli wrappers and per-user profiles.** NixOS installs
  `security.flatnix.cli.<name>` wrappers into the system profile with high
  priority, which wins only inside that profile. A copy of the same tool in
  a per-user profile (`users.users.<u>.packages`, Home Manager with
  `useUserPackages`, `~/.nix-profile`, `nix profile install`) or in
  `~/.local/bin` comes first on `PATH` and runs **unsandboxed**. Install the
  tool only through the cli entry, or use the Home Manager cli option for
  that user.
- **X11 policy: apps that declare Wayland but need X11.** Under Flatpak,
  `wayland` + `x11` without `fallback-x11` means "X11 even on Wayland", and
  `wayland-preferred` (the default) rewrites exactly that. Only an app the
  build can show to be an X11-only client keeps its X11
  ([`docs/wayland-only.md` 2.6](docs/wayland-only.md#26-x11-client-detection-owner-decision-2026-12-14)):
  X11-only programs (xterm, st, feh, emacs' Lucid build). The
  others that need X11 have no window on a Wayland session until
  `apps.<name>.x11 = "flatpak"` is set:
  apps whose X11 use the detection cannot see or tell apart (Python apps with Tk or an
  X11-only toolkit, the Steam client, which an FHS script starts by name,
  Java apps, whose JDK links GTK 3 (nixpkgs' OpenJDK) or puts it on
  `LD_LIBRARY_PATH` (Temurin), and with it GTK's Wayland code, and
  tigervnc's viewer), apps whose search a bound cut short, and apps whose
  toolkit has a Wayland backend that they do not use (they pick X11 in
  code, or with `GDK_BACKEND=x11`, `QT_QPA_PLATFORM=xcb` or
  `SDL_VIDEODRIVER=x11` in their own environment or Exec line, or link a
  library whose package ships a Wayland window backend they do not use).
  The detection reads only what is in the Nix store when the wrapper is
  built. A toolkit or native library that an app downloads at run time
  (for example a game launcher that fetches LWJGL and its GLFW natives for
  each game version, or a client that updates itself) is invisible to it,
  so such an app is judged by what it ships and usually loses X11; if the
  downloaded part needs X11, set `apps.<name>.x11 = "flatpak"`.
  Each is a report `CHECK` (`x11 -> fallback-x11` or `X11 removed`), and
  `apps.<name>.x11 = "flatpak"` gives it its X11 back (or unset the
  variable with `apps.<name>.environment`). flatnix sets no
  toolkit-specific variables, so an older Electron app that only uses
  Wayland when told to needs that variable or argument in its own
  `apps.<name>.environment` or `apps.<name>.permissions` (Electron 38 and
  Chromium 140 and later default to `--ozone-platform=auto`). The kept
  case is not a security boundary: a package that declares X11 and ships a
  program importing `XOpenDisplay` without xdg-shell code keeps the X11 it
  declared, as under Flatpak; `apps.<name>.x11 = "wayland-preferred"` takes
  it away. `x11 = "flatpak"` restores Flatpak's behaviour for all apps.
- **X11 policy: TCP X displays.** The policy and Landlock keep an app off
  the local X server's unix sockets (path and abstract), not off TCP. An X
  server that listens on TCP (Xorg or Xwayland with `-listen tcp`,
  `ssh -X`/`-Y` forwarding on `localhost:60<n>`, a remote display) stays
  reachable for every app with `--share=network`, under `x11 = "deny"` as
  well; Landlock cannot reasonably filter TCP ports here. The X server
  still asks for its cookie, so this is full X11 access only for an app
  that can also read the X authority file: one with
  `--filesystem=home` or `host` (`~/.Xauthority`, or wherever `$XAUTHORITY`
  points below the home directory), or an X server that accepts clients
  without a cookie (`xhost +`, `-ac`). The report marks such apps
  `CHECK: X11 withheld, but network + home access`. On a host that must
  not expose X11, do not let the X server listen on TCP (the default of
  current Xorg and Xwayland) and do not forward X11 over ssh; otherwise
  narrow the app's home access or its network.
- **Two instances of one network app** cannot reach each other's abstract
  sockets (each launch is its own Landlock domain). Path sockets, which
  apps normally use for single-instance handling, work.
  `apps.<name>.landlock = "off"` restores Flatpak's behaviour for an app.
- **Not yet exercised in tests:** pcsc, cups,
  `per-app-dev-shm`, an X11 session on a real Xorg server (X11 is tested
  under Xwayland), remote X11 displays (a local TCP X display is covered
  by `vm-landlock`), PulseAudio itself (sound is
  tested with PipeWire's pulse server), real GPU hardware and its drivers
  (the GPU path is tested with Mesa's software renderers; the 32-bit driver
  closure is only evaluated), Home Manager setups other than the tested
  ones (`useUserPackages = false`, `useGlobalPkgs = false` and
  `programs.gpg` are only evaluated), systemd scope naming, setuid bwrap,
  aarch64 hardware, and Steam beyond its offline bootstrap (the client
  update, steamwebhelper, login, games, Proton and a real Steam Linux
  Runtime need the network; `vm-steam-fhs` covers the bootstrap and
  pressure-vessel-shaped relaunches). Setuid bwrap is refused by the module.
  [`tests/vm/README.md`](tests/vm/README.md) lists what the VM tests cover.
- **Seccomp on i386:** only x86_64, aarch64 and their multiarch filters are
  pre-generated.

## Status and roadmap

- [`docs/flatpak-comparison.md`](docs/flatpak-comparison.md) compares
  flatnix with Flatpak feature by feature, including the security
  mechanisms. It lists where flatnix is stricter and where Flatpak is
  stronger.
- [`docs/security-tradeoffs.md`](docs/security-tradeoffs.md) lists every
  security trade-off, caveat and owner decision with its default and a
  recommended configuration.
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
or "NOT sandboxed by flatnix" for a browser left unwrapped, see Known gaps), an X11 app (`CHECK: X11 app`: it can read the input of
other X11 apps), an app that `x11 = "deny"` leaves without a display, an app
with X11 and the network that keeps the host's abstract sockets
(`CHECK: X11 + network`), an app whose X11 grant the policy rewrote
(`CHECK: x11 -> fallback-x11`, or `CHECK: X11 removed` when the build
found neither Wayland window code nor X11-only evidence: it has no X11 on
a Wayland session and may need it, see Known gaps), an app that declares
Wayland but keeps X11 because it is an X11-only client
(`CHECK: X11 kept: <program> uses X11 (imports <symbol>) and has no
Wayland client code`) or an app the policy withholds X11 from although
`landlock = "off"` leaves the X server's abstract socket reachable
(`CHECK: X11 withheld, but landlock = off`) or although it has the network
and the home directory, so that an X server on TCP stays usable to it
(`CHECK: X11 withheld, but network + home access`, see Known gaps). The sections `Unsandboxed: desktop components` and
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
| `apps.<name>.dynamicLauncher` | `false` | let the app call the DynamicLauncher portal (launchers in the menu, web apps); off: the D-Bus proxy refuses it, every other portal stays reachable ([Background apps, autostart and launchers](#background-apps-autostart-and-launchers)) |
| `exclude` | `[ ]` | never wrap these (pnames or packages) |
| `useBuiltinExcludes` | `true` | apply `lib/data/excludes.json` |
| `warnBroadGrants` | `false` | one informational warning listing apps that keep a Flathub home/host filesystem grant |
| `databaseMaxAgeDays` | `90` | warn when the Flathub database is this many days older than the nixpkgs you build with (impure evaluation: the current time); `null` = off ([Updates](#updates-and-permission-changes)) |
| `permissionChanges.onActivation` | `true` | print the sandboxes a new generation widens, narrows, adds or removes when it is activated |
| `permissionChanges.baseline` | `null` | a reviewed copy of `/etc/flatnix/permissions.json`: warn at evaluation time when an app's Flathub permissions differ from it |
| `permissionChanges.baselineCheck` | `"warn"` | `warn`, or `error` (a failed assertion) for a baseline difference |
| `extraPackagesToWrap` | `[ ]` | force-wrap (and install) these, ignoring heuristics and built-in excludes |
| `fhs.enable` | `true` | sandbox `buildFHSEnv` packages in FHS mode (`false`: pass them through) |
| `hardening.readOnlyRoot` | `true` | `--remount-ro /`, `$HOME` as a tmpfs |
| `wayland.securityContext` | `"auto"` | `auto`, `require` or `off` |
| `x11` | `"wayland-preferred"` | X11 policy: `flatpak` (as declared), `wayland-preferred` (no X11 for apps that declare Wayland while Wayland is available, unless the build shows them to be X11-only clients; breaks other apps that need X11, see Known gaps), `deny` (no X11 at all; apps with the network need Landlock) |
| `landlock` | `"auto"` | Landlock scoping of abstract unix sockets and signals: `auto`, `require` or `off` |
| `systemdScope` | `true` | one transient scope per app instance |
| `documentPortal` | `true` | document portal mount and file forwarding |
| `a11yBus` | `true` | proxy the accessibility bus |
| `runtimeOverrides` | `false` | experimental: read `flatpak override`-style files from `/etc/flatnix/overrides` and `$XDG_DATA_HOME/flatnix/overrides` at launch |
| `flatpakShim.enable` | `null` = on, unless `services.flatpak.enable` (standalone HM: a host `flatpak` takes every call) | the `flatpak` shim for portal-written `flatpak run` lines (autostart, app-installed launchers); `true`: also next to Flatpak, `false`: off without a warning ([Background apps, autostart and launchers](#background-apps-autostart-and-launchers)) |
| `flatpakShim.active` | read-only | whether the shim serves flatnix apps |
| `spawn.enable` | `true` | Spawn for flatnix apps (`org.freedesktop.portal.Flatpak`, sub-sandboxes, relaunches) through flatnix's own `flatnix-flatpak-portal.service`; Flatpak is not touched. With `services.flatpak.enable` and neither this nor `interceptFlatpakPortal` set: Spawn is off with a warning; `false` silences it, an explicit `true` is an error |
| `spawn.available`, `spawn.status` | read-only | whether Spawn is wired (`false` when flatnix gave way to Flatpak), and why, as in the report. `apps.<name>.spawn` (e.g. Steam's `"all"`) only works when this is `true` |
| `spawn.interceptFlatpakPortal` | `false` | opt-in: the system Flatpak's `flatpak-portal.service` starts `flatnix-spawn` instead (needs `services.flatpak.enable`; standalone HM: `spawn.realFlatpak`; ignored with a warning without it); real Flatpak apps' Spawn calls are passed to the real `flatpak` unchanged |
| `spawn.defaultAccess` | `"none"` | Spawn access of apps without `apps.<name>.spawn`: `none`, `sandbox` (sub-sandboxes, strictly narrower; zypak apps get it anyway) or `all` (also relaunches; Steam needs it, set it per app) |
| `spawn.maxInstances` | `256` | live sub-instances per app instance |
| `spawn.realFlatpak`, `spawn.flatpakPortalPackage` | from `services.flatpak` / `pkgs.flatpak` | pass-through target (only with `interceptFlatpakPortal`) and portal binary |
| `chromiumSandbox.browsers` | `null` = `zypak` with Spawn (`spawn.available`), else `unsandboxed-app` | Chromium-family browsers: `zypak`, `disabled` or `unsandboxed-app` (Known gaps) |
| `chromiumSandbox.electron` | `null` = `zypak` with Spawn (`spawn.available`), else `disabled` | Electron apps: same values |
| `zypakPackage` | `flatnix.packages.<system>.zypak` | zypak for apps in zypak mode |
| `hostTheming` | `true` | show the host's GTK themes, `~/.themes`, `~/.icons`, toolkit configuration and selected Qt theme plugins to apps, read-only ([Theming](#theming)); per app: `apps.<name>.hostTheming` |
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

  # may start sub-sandboxes (flatpak-spawn --sandbox, Spawn with SANDBOX)
  someotherapp.spawn = "sandbox";
  # may also relaunch itself through Spawn (Steam: pressure-vessel)
  steam.spawn = "all";

  # Chromium's own sandbox: zypak, disabled or unsandboxed-app
  brave.chromiumSandbox = "disabled";

  # Flatpak's behaviour: none of the host's themes or toolkit configuration
  someotherapp.hostTheming = false;

  # raw X11 next to Wayland for one app (any x11 grant in `permissions`
  # is rewritten by the X11 policy), or no X11 at all for another
  x11app.x11 = "flatpak";
  anotherapp.x11 = "deny";

  # an app that needs abstract unix sockets of the host or of its own
  # other instances (Flatpak's behaviour)
  legacyapp.landlock = "off";

  # may add launchers to the menu through the DynamicLauncher portal (web
  # apps, shortcuts); off by default
  webbrowser.dynamicLauncher = true;
  # a browser that builds its own namespace sandbox (more kernel attack
  # surface; see "Firefox-based browsers")
  librewolf.allowUserNamespaces = true;

  # don't wrap this one at all
  gimp.enable = false;
};
```

`permissions` accepts the context options of `flatpak override`:

- `--share`, `--socket`, `--device`, `--allow`, their negations
  (`--unshare`, `--nosocket`, `--nodevice`, `--disallow`) and their `-if`
  forms (`--share-if`, `--socket-if`, `--device-if`, `--allow-if`);
- `--filesystem`, `--nofilesystem` and `--persist`;
- `--env` and `--unset-env`;
- `--own-name`, `--talk-name` and `--no-talk-name`, plus the `--system-*`
  and `--a11y-own-name` forms;
- `--add-policy` and `--remove-policy`;
- `--usb`, `--nousb` and `--usb-list` (Flatpak's list syntax: `;`-separated
  queries, `!` for a hidden one, one or more lines);
- `--no-desktop`, which Flatpak ignores and flatnix ignores too.

Each value is one string `--<option>=<value>`. `--env-fd` and
`--usb-list-file` are refused: an fd number means nothing in a Nix
option (use `--env`), and instead of a list file write
`"--usb-list=${builtins.readFile ./usb-devices}"`. Anything else, an unknown
filesystem mode suffix (`:rwx`, `:RO`; only `:ro`, `:rw` and `:create`), or
a path that would expose flatnix's or Flatpak's bookkeeping, is rejected
when the configuration is evaluated or built. So are names that
`/.flatpak-info` cannot hold as written, which Flatpak accepts and then
leaves out of that file: an `--env`/`--unset-env` name that is empty or has
a control character, `[`, a leading `#` or a space at either end, and an
`--add-policy`/`--remove-policy` key whose subsystem or key is not a valid
key-file name.

Restrictions you made with `flatpak override` or Flatseal for the same app
ID (or globally) also apply to the flatnix app at launch; grants in those
files do not. If such a file is broken (GLib cannot parse it, or it holds
an invalid value) the launch stops with exit status 125 and names the file
and line, as `flatpak run` does: starting without it could drop a
restriction such as `!network`. flatnix also stops when the file exists but
cannot be read, where Flatpak would ignore it. Fix the file or remove it
with `flatpak override --reset <appId>` (`--user` for your own overrides).
See [architecture.md §6.11](docs/architecture.md#611-hardening-beyond-flatpak-all-)
for the trade-off.

To see what an app finally gets, after the Flathub entry, your Nix options
and all override files, see
[Inspecting the effective permissions](#inspecting-the-effective-permissions).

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

## Moving existing app data

A sandboxed app keeps its settings and data in `~/.var/app/<appId>`, as it
would under Flatpak: its `$XDG_CONFIG_HOME` is `~/.var/app/<appId>/config`,
`$XDG_DATA_HOME` is `.../data`, `$XDG_CACHE_HOME` is `.../cache` and
`$XDG_STATE_HOME` is `.../.local/state`. So every app starts empty the first
time it runs sandboxed: what it wrote to `~/.config/<x>` before is still
there, but the app no longer sees it. flatnix does not move or share that
data by itself. `flatnix-migrate`, installed with the module, copies the
parts you choose:

```sh
flatnix-migrate --list                         # the installed flatnix apps
flatnix-migrate example ~/.config/example      # shows the plan, asks before copying
flatnix-migrate --yes example ~/.config/example ~/.local/share/example
```

- **The app** is named by its app ID, its package name or one of its
  program names, looked up in the app index of your configuration
  (`/etc/flatnix/apps.json` on NixOS, with a section per user; standalone
  Home Manager installs its own index and also reads that file). An index
  or a profile that does not resolve into the Nix store is ignored, so a
  file planted in your home directory cannot redirect the copy.
- **Each path goes where the app looks for it**, below
  `~/.var/app/<appId>`: `$XDG_CONFIG_HOME/<x>` (`~/.config/<x>`) to
  `config/<x>`, `$XDG_DATA_HOME/<x>` (`~/.local/share/<x>`) to `data/<x>`,
  `$XDG_CACHE_HOME/<x>` to `cache/<x>`, `$XDG_STATE_HOME/<x>` to
  `.local/state/<x>`. Another path in your home directory (`~/.<x>`) is
  accepted only if the app's permissions persist it (`--persist=.<x>`,
  which keeps it in `~/.var/app/<appId>/.<x>`). `--to <dir>` chooses the
  destination below `~/.var/app/<appId>` yourself (one path at a time).
- **Paths the app does not read from its own directory are refused**: one
  covered by an `xdg-config/<x>` (`xdg-data`, `xdg-cache`) grant, which
  binds the host's directory over the app's own, and a persisted path of
  an app with `home` or `host` access, which sees the host's file itself.
- **It copies.** The host copy is not changed, moved or bound into the
  sandbox; later changes on either side stay on that side.
- **It asks.** It prints the plan (what goes where, the number of files,
  directories and links, the size, existing files) and copies only after
  you answer `y` on a terminal, or with `--yes`. Without a terminal, or
  with `--dry-run`, nothing is copied.
- **Existing files are kept.** The app may have written its own defaults
  on its first start: a file that exists in the app's directory is
  replaced only with `--force`, and without it nothing at all is copied.
  Directories are merged. The check happens before copying: if the copy
  fails part way (a full disk, or the app writing at the same time), what
  was copied until then stays, and nothing is rolled back.
- **Symbolic links are copied as links**, with the same target, and never
  followed. A link that points outside what is copied (an absolute path,
  `../..`, a dotfile manager's link into another directory) usually points
  to something the sandbox does not contain; the plan lists each one. To
  copy what such a link points to, name the target and choose the
  destination with `--to`. The app's directory is writable by the app, so
  nothing there is opened through a symbolic link: a link at
  `~/.var/app/<appId>` or at one of its `config`, `data`, `cache` or
  `.local/state` directories is refused; without `--force` a link anywhere
  in the destination is refused, and with `--force` a link inside the
  copied tree is replaced (by a directory or a file), never written
  through.
- **Close the app first**: copying under a running app can mix old and new
  files.
- **Copy from host locations**: the source's directories are resolved when
  the plan is made and opened without following links when copying, so one
  that became a symbolic link in between stops the copy. Still, a source
  that a sandboxed app can write (another app's directory, named with
  `--to`) holds what that app put there.
- **The permissions are those of the installed profile**: grants added
  only at launch (the experimental `runtimeOverrides`) are not seen, so
  such a path may be copied although the app reads the host's own.

`flatnix-migrate` knows nothing about particular apps: which paths an app
uses is up to you (its documentation, or what it wrote before).

## Sharing data with unsandboxed programs

A writable filesystem grant lets the sandboxed app change host files that
other programs, unsandboxed ones included, use as well. If such a program
trusts what it finds there, the app can change what that program does: a
script in a directory on your `PATH` (`~/.local/bin`), a plugin,
extension, theme or configuration that an unsandboxed program loads
(`~/.local/share/<x>`, `~/.config/<x>`), or a document it opens later. That
is a way out of the sandbox, under Flatpak as under flatnix.

flatnix leaves out of the Flathub permissions the grants of well-known
locations the host runs code from by itself (autostart, systemd user
units, shell start-up files: "Flathub grants of well-known host-run
locations" above). Flathub's other grants are applied, including narrow
ones that a particular host program may load code or commands from (a
desktop shell's extension directory, a compositor's configuration or IPC
socket); the report lists only the broad ones (`home`, `host`, ...) as
`NOTE`. Check the Flathub permissions of an app before you trust it, and
narrow them with `apps.<name>.permissions` (`--nofilesystem=...`). flatnix
also applies every grant you add yourself. Which unsandboxed program uses which
path is not known when the configuration is built, so the report marks
every writable grant into your home directory (`home`, `host`,
`host-root`, `~/...`, `xdg-*` except `xdg-run`) that
`apps.<name>.permissions` or `apps.<name>.extraBinds` add with
`CHECK: writable home grant added by apps.<name>...`, and lists them under
"Writable home grants added by this configuration" (`userHomeGrants` in
`report.json`). Read-only grants, grants revoked by a later entry and
grants outside the home directory are not marked; an absolute path into
the home directory (`--filesystem=/home/...`, an `extraBinds` source
`/home/...`) is not recognised as one, so spell home paths with `~/`.

Every grant into the runtime directory (`xdg-run/<x>`,
`/run/user/<uid>/<x>`, an `extraBinds` source in `$XDG_RUNTIME_DIR`) that
`apps.<name>.permissions` or `apps.<name>.extraBinds` add is marked as
well, read-only ones included, with `CHECK: runtime-directory grant added
by apps.<name>...` and listed under "Runtime-directory grants added by this
configuration" (`runtimeDirGrants` in `report.json`): the sockets there
belong to host services, a read-only bind does not keep the app from
connecting to them, and a service that starts programs on request (a
compositor's IPC socket) is a way out of the sandbox.
For each marked grant:

- prefer a read-only grant (`:ro`) or the file chooser portal (no grant);
- grant the narrowest directory the app needs, not its parent;
- do not grant a directory that an unsandboxed program loads code,
  plugins or settings from, or one on your `PATH`;
- to exchange files with another program, use a directory that holds only
  data, and open what the app wrote there with care.

## Firefox-based browsers

Firefox, LibreWolf, Thunderbird and other Gecko-based apps build a sandbox
of their own for web content. Inside flatnix, by default, only part of it
works, exactly as on Flathub. The per-app option
`apps.<name>.allowUserNamespaces` brings back the rest. It has a price:
more kernel attack surface, and a weaker app identity towards some host
services. This section describes both sides so that you can decide.
In short:

- **Off (default):** Gecko keeps its seccomp-bpf filter and its file
  broker. Its content processes share the browser's namespaces and root
  directory, so only the broker's policy stands between them and the
  files the browser sees. This is the Flathub setup.
- **On:** every content process also gets its own user, network and IPC
  namespace and a `chroot` into an empty directory, as on a desktop
  without any sandbox. The app can then create user namespaces (more
  kernel code reachable) and can `chroot`, which lets a compromised
  browser hide or forge its `/.flatpak-info` towards services that read
  that file to identify their clients.
- **Recommended if you turn it on:** take the direct PipeWire socket away
  ([Recommended configuration](#recommended-configuration)) and make sure
  your Wayland compositor supports the security context.

### Gecko's content sandbox

Gecko's sandbox for content processes (web pages, extensions, media
decoding) has these layers:

| Layer | What it does | Needs | Without flatnix | flatnix, default (as Flathub) | flatnix with `allowUserNamespaces` |
|---|---|---|---|---|---|
| seccomp-bpf filter | limits the system calls a content process can make | nothing special | yes | yes | yes |
| file broker | content processes ask the browser process to open files, which checks each request against a per-process policy | nothing special | yes | yes | yes |
| user namespace | a namespace of its own for each content process; the layers below need it | unprivileged user namespaces | yes | **no** | yes |
| network namespace | no network interfaces and no abstract Unix sockets of the rest of the system | a user namespace | yes | **no**: the browser's (for Flathub's Firefox, `shared=network`, the host's) | yes |
| IPC namespace | no System V IPC objects shared with other processes | a user namespace | yes | **no**: the browser's (for Flathub's Firefox, `shared=ipc`, the host's) | yes (not the media decoder, see below) |
| `chroot` | the process's root directory is an empty directory, so paths resolve to nothing | a user namespace | yes | **no**: the browser's root directory; only the broker's policy decides what it opens | yes |

The browser process itself runs in flatnix's sandbox in both flatnix
columns. Without flatnix it sees your whole home directory and session.

In flatnix's default the namespace layers are missing because the sandbox,
like Flatpak's, cannot create user namespaces: bwrap gets
`--disable-userns`, and the seccomp filter blocks `unshare`,
`clone(CLONE_NEWUSER)`, `mount`, `umount2`, `pivot_root` and `chroot`.
Gecko notices this and runs its content processes without these layers,
as it does on Flathub. The report adds a `NOTE` to every Gecko app saying
so ([Reading the report](#reading-the-report)).

**Evidence.** `vm-userns` runs Firefox from the binary cache with the
Flathub profile of `org.mozilla.firefox` and reads `/proc/<pid>/ns/*`,
`/proc/<pid>/root` and `Seccomp_filters` in `/proc/<pid>/status` of every
Firefox process. One run of each (namespace inode numbers differ from run
to run and can be reused between the two runs; only which ones are equal
within a run matters):

| Process | user ns | net ns | ipc ns | root directory | `Seccomp_filters` | `/.flatpak-info` under its root |
|---|---|---|---|---|---|---|
| *with the option* | | | | | | |
| browser (main) | 4026532445 | 4026531833 | 4026531839 | `/` | 1 | yes |
| Web Content | 4026532565 | 4026532567 | 4026532566 | `/proc/132/fdinfo` | 2 | no |
| Isolated Web Content | 4026532624 | 4026532626 | 4026532625 | `/proc/150/fdinfo` | 2 | no |
| WebExtensions | 4026532448 | 4026532450 | 4026532449 | `/proc/83/fdinfo` | 2 | no |
| RDD (media decoder) | 4026532507 | 4026532508 | 4026531839 | `/proc/93/fdinfo` | 2 | no |
| *without the option* | | | | | | |
| browser (main) | 4026532448 | 4026531833 | 4026531839 | `/` | 1 | yes |
| every content process | 4026532448 | 4026531833 | 4026531839 | `/` | 2 | yes |

How to read it:

- `4026531833` and `4026531839` are the host's initial network and IPC
  namespaces: Flathub's Firefox has `shared=network;ipc`. Without the
  option every content process is in them too.
- `Seccomp_filters` 1 is flatnix's filter. 2 is flatnix's filter plus
  Gecko's own, which content processes load in both runs.
- The root of a chrooted process is a directory in `/proc` of a Gecko
  helper thread that has exited: empty, and nothing can be created in it.
  That is also why `/.flatpak-info` is not there (see
  [What it costs](#what-it-costs)).
- The media decoder (RDD) gets its own user and network namespace but
  keeps the browser's IPC namespace. Gecko sets it up that way.
- The pid namespace stays the browser's in both runs.

### What the option changes

In the sandbox, two things change, nothing else:

1. bwrap still gets `--unshare-user` but not `--disable-userns`.
2. The seccomp filter is the flatnix-only `nsnomount` variant of the app's
   filter (`devel-nsnomount.bpf` for Flathub's Firefox, which has
   `features=devel`). This is Flatpak's filter without its rules for
   `unshare`, `chroot` and `clone(CLONE_NEWUSER)`.

`vm-userns` checks that the bwrap argument list with the option is the
same as without it, apart from `--disable-userns` and the filter file.

What the filters allow:

| System call | Flatpak's filter (flatnix's default) | `nsnomount` (`apps.<name>.allowUserNamespaces`) | `userns` (cli sandboxes' `allowUserNamespaces`) |
|---|---|---|---|
| `clone` with `CLONE_NEWUSER`, `unshare` | `EPERM` | allowed | allowed |
| `chroot` | `EPERM` | allowed | allowed |
| `mount`, `umount`, `umount2`, `pivot_root` | `EPERM` | **`EPERM`** | allowed |
| `setns` | `EPERM` | `EPERM` | `EPERM` |
| `clone3`, the new mount API (`open_tree`, `fsopen`, `mount_setattr`, ...) | `ENOSYS` | `ENOSYS` | `ENOSYS` |
| `TIOCSTI`, `TIOCLINUX`, socket families such as `AF_PACKET`, `AF_ALG`, `AF_VSOCK` | blocked | blocked | blocked |

That is what Gecko's sandbox calls. Traced in the VM: `clone` with
`CLONE_NEWUSER|CLONE_NEWNET|CLONE_NEWIPC` for each content process
(`CLONE_NEWUSER|CLONE_NEWNET` for the media decoder), a `clone` with
`CLONE_NEWUSER` and an `unshare(CLONE_NEWPID)` in the browser process to
probe for support, and `chroot` in Gecko's chroot helper. Gecko calls no
mount system call. `clone3` returns `ENOSYS`, and Gecko falls back to
`clone`. The cli sandbox's `allowUserNamespaces` uses the wider `userns`
variant, because a nested bubblewrap needs the mount calls. An app gets the
narrower one ([`seccomp/README.md`](seccomp/README.md)).

**Evidence.** The seccomp behaviour check runs 42 probes against each of
the 48 filters. Among them: under `nsnomount.bpf`,
`unshare -Ur chroot / true` works; under `devel-nsnomount.bpf`,
`unshare -Urm mount -t tmpfs none /tmp` is refused. `vm-userns` also runs
a generic test app (nothing Gecko-specific) with the option. Inside its
own new user and mount namespace, `chroot` and `unshare` of a user and pid
namespace work, while `mount` of a tmpfs, `umount2` of `/proc` and
`pivot_root` fail with `EPERM`. The same app without the option cannot
create a user namespace at all (`EPERM`).

What stays as it is:

- **The outer sandbox.** The mounts flatnix sets up are locked in a nested
  namespace, so they cannot be unmounted to show what they cover, and a
  read-only bind cannot be made writable. The filter blocks every mount
  system call there anyway. The seccomp filter, `NoNewPrivs` and the
  Landlock domain are inherited by every nested namespace and cannot be
  left. Landlock's scoping of abstract sockets and signals applies there
  too.
- **Privilege.** A nested user namespace gives no privilege outside it.
  The capabilities a process holds there apply only to its own namespaces.
  Outside, it is still your user.

### What it costs

#### 1. More kernel attack surface

With the option the app can create user namespaces and, in them, network,
IPC, UTS, cgroup, pid and mount namespaces. Inside its own namespaces it
holds capabilities, so it can reach kernel code that is otherwise closed
to it: network configuration, netfilter and more. Such code has been a
frequent source of local privilege escalation bugs. The mount system calls
stay blocked, so the mount code (tmpfs, overlayfs, `proc`, `pivot_root`)
is not part of this surface.

This is the same surface the browser has on a desktop without any sandbox
(if your distribution allows unprivileged user namespaces), minus the
mount calls and the other calls Flatpak's filter blocks. flatnix's
default, like Flatpak's, closes it. The surface belongs to the whole app,
including the browser process, not only to the content processes. A
compromised content process first has to get past Gecko's own filter.

#### 2. App identity towards services that read `/.flatpak-info`

Some host services decide what a sandboxed client may do by its app ID.
Some read it from `/.flatpak-info` under the client's root directory, that
is `/proc/<pid>/root/.flatpak-info` of the process that connected to their
socket. A process that has called `chroot` has a root directory of its own
choosing:

- If there is no `.flatpak-info` there, the service may take the process
  for a host app, which is not sandboxed.
- If the process put its own `.flatpak-info` there first, the service
  reads that file and believes the app ID in it.

No mount is needed for this. The sandbox's own `$XDG_RUNTIME_DIR` is
writable and also holds sockets, such as `pipewire-0` when it is granted,
so `unshare` and `chroot` into it are enough. A socket outside the new
root stays reachable as well: `chroot` does not change the working
directory or open directory file descriptors, so a process can still
connect to a socket by a path relative to one of them. Flatpak closed
this class of problem for its own sandbox by not allowing user namespaces
and `chroot` there at all. flatnix's default does the same. The option
reopens it for the apps you set it on.

Who can use this: the browser process, if it is compromised. Gecko's
content processes are not meant to connect to these sockets, so a
compromised content process would first have to get past Gecko's filter
and broker.

Which services are affected:

| Service and socket | How it identifies a sandboxed client | Affected |
|---|---|---|
| PipeWire, `$XDG_RUNTIME_DIR/pipewire-0` (needs a grant that reaches it: `xdg-run/pipewire-0`, or `host` or `host-root`, which carry the host's `/run` along under `/run/host/root`): cameras, microphones, screen-cast streams, all audio and video nodes | `/proc/<pid>/root/.flatpak-info` of the connecting process | **yes** (measured, below) |
| PipeWire's PulseAudio server (`pipewire-pulse`), `sockets=pulseaudio`: sound playback and recording | the same check, in the same code | the same mechanism, but it gains nothing there: any client of this socket can ask for full access (measured, below) |
| A Wayland compositor that is not given the security context, `sockets=wayland` | some compositors read the same file | **yes**, if the compositor does |
| A Wayland compositor with `wp_security_context_v1` (flatnix uses it when the compositor offers it, `wayland.securityContext`) | the launcher sets the app ID on the connection | no |
| X11 | the X server does not identify apps at all | nothing to hide: an app with X11 access has all of it, with or without the option |
| Portals and other D-Bus services | through xdg-dbus-proxy, which runs outside the app's namespaces with its own copy of `/.flatpak-info` | no |
| PipeWire connections opened by the Camera and ScreenCast portals | the portal opens the connection itself and labels it with the app ID it got over D-Bus | no |
| Spawn (`flatpak-spawn`) | flatnix-spawn checks the sandbox's first process through a pidfd; the app cannot move that process into another namespace | no |
| Host-side readers of the instance directory | they open it by its host path | no |

**What was measured (PipeWire).** In a VM test (not part of the test
suite), a generic test app with the option and the grants
`xdg-run/pipewire-0` and `pulseaudio` connected to `pipewire-0`. PipeWire
classified the connections like this:

| Root of the connecting process | PipeWire's `pipewire.access` | App ID PipeWire records |
|---|---|---|
| the sandbox's root (normal) | `flatpak` | the real app ID |
| a root without `.flatpak-info` | `unrestricted`: all permissions on every PipeWire object, as for a host app | none |
| a root with a forged `.flatpak-info` | `flatpak` | the forged one (`org.flatnix.Forged`) |

PipeWire's verdicts in this table were read for roots set up with mounts,
under an earlier and wider filter (the cli `userns` variant). The same
run also built both roots without any mount, with only `unshare -Ur` and
`chroot` into the sandbox's `$XDG_RUNTIME_DIR`: the chrooted process
connected to `pipewire-0`, and on the host
`/proc/<pid>/root/.flatpak-info` (the file PipeWire reads) was missing or
was the forged file. PipeWire's verdict for those connections was not
recorded. `nsnomount` allows exactly these two calls (`vm-userns`), so the
same roots can be built under it.

What this means:

- **A hidden identity** gives the process what PipeWire gives host apps:
  every camera, microphone and screen-cast stream, without a portal
  dialog.
- **A forged app ID** is believed. What it is worth depends on the session
  manager. WirePlumber 0.5 (read from its source) gives a direct
  `flatpak` client the same default permissions whatever its ID, and
  consults the camera permission store only for connections the Camera
  portal opened. A
  session manager or a policy that grants by app ID would hand the
  forging app the permissions of the app it claims to be.

**What was measured (PulseAudio).** `pipewire-pulse` runs the same
`/.flatpak-info` check on each client of the PulseAudio socket. The socket
is bound at `/run/flatpak/pulse/native`, outside the writable runtime
directory, but as described above that does not keep a chrooted process
away from it. `vm-sockets` connects to it from inside test apps with the
option, one with `devices=all` and one with `devices=dri`, and from an app
without the option. A process in the sandbox does `unshare` and `chroot`
into a directory under the sandbox's `$XDG_RUNTIME_DIR` (no mount), keeps
its working directory at `/run/flatpak/pulse` and connects to `native`.
On the host, PipeWire classifies the client, and the client tries to mute
the test's sink (a change to an object that is not its own) and to record
from the sink's monitor:

| Client | PipeWire's `pipewire.access`, app ID | `media.category` | Muting the sink | Recording |
|---|---|---|---|---|
| the sandbox's root, profile without `devices=all` | `flatpak`, the real app ID | none | refused | works |
| the sandbox's root, profile with `devices=all` | `flatpak`, the real app ID | `Manager` | allowed | works |
| the sandbox's root, the client sets `media.category=Manager` itself | `flatpak`, the real app ID | `Manager` | allowed | works |
| a root without `.flatpak-info` | `unrestricted`, none | none | allowed | works |
| a root with a forged `.flatpak-info` (`devices=all`) | `flatpak`, the forged ID | `Manager` | allowed | works |

`pipewire-pulse` sets `media.category=Manager` itself for a client whose
`.flatpak-info` says `devices=all`. The session manager, WirePlumber 0.5,
then gives a `Manager` client and a host client all permissions on every
PipeWire object, and any other Flatpak client read and execute
permissions only (from WirePlumber's source; the mute is the measured
difference).

What this means:

- **Hiding or forging gains nothing on this socket.** Any client of the
  PulseAudio socket can get full access by declaring itself a sound
  manager: it sets `media.category=Manager` in its client properties when
  it connects. Some Flathub apps do this on purpose, for example
  pavucontrol through `PULSE_PROP_media.category=Manager` in its profile.
  This holds under Flatpak too, and in flatnix with or without the option.
- **Full access** here means control over the sound objects of other apps
  and of the system: other apps' streams and volumes, the devices and
  which ones are the defaults (the test measures muting a sink).
- **Playing and recording** work for every client of the socket, whatever
  the verdict (the test records from a monitor source; a microphone is a
  source of the same kind). The microphone is protected only by not
  granting the socket.

**What it means for Flathub's Gecko profiles.** Flathub's Firefox,
LibreWolf and Thunderbird profiles grant neither `xdg-run/pipewire-0` nor
`host` nor `host-root`. So the PipeWire case does not apply unless you add
such a grant. They do have `pulseaudio`, where the option changes nothing
(see above), and `wayland`. The Wayland part does not apply when your
compositor supports the security context.

#### 3. Spawn requests that would join the app's namespaces are refused

A sub-sandbox with its own user namespace is not affected. This covers
`flatpak-spawn --sandbox` and Spawn without `EXPOSE_PIDS`. It gets
`--disable-userns` and a filter without `userns` or `nsnomount`, as
before. A request to join the app's pid namespace is refused with exit
125 and an error that names `allowUserNamespaces`. These are
`EXPOSE_PIDS` (zypak) and `SHARE_PIDS` (relaunches such as Steam's
pressure-vessel). The sub-instance would enter the app's user namespace,
where user namespaces cannot be disabled. For this reason
`allowUserNamespaces` together with `chromiumSandbox = "zypak"` is a
**build error**: neither setting wins, and you choose.

### Should you turn it on?

flatnix never turns it on by itself. Whether an app builds its own sandbox
is your call, not something flatnix guesses from what a package contains.

| Your situation | Recommendation |
|---|---|
| A Gecko browser (Firefox, LibreWolf, Floorp, Zen, Mullvad Browser, ...) or Thunderbird on a single-user desktop that allows unprivileged user namespaces anyway, with a Wayland compositor that supports the security context | **Turn it on**, with the [recommended configuration](#recommended-configuration). Web content gets back the layers it has without flatnix; the kernel surface is the one the browser has without flatnix. |
| You want the smallest kernel attack surface (a hardened kernel, a shared or multi-user machine) | **Leave it off.** Gecko's filter and broker still work, as on Flathub. |
| Your compositor does not support the security context, and you rely on its per-app restrictions | **Leave it off**, or accept that a compromised browser can claim another identity there. |
| The app has a direct PipeWire grant (`xdg-run/pipewire-0`, `host`, `host-root`) that you need | **Leave it off**, or remove the grant first. With the option, a compromised browser can get unrestricted PipeWire access. |
| A Chromium-family browser or an Electron app | **No.** zypak already keeps Chromium's sandbox, and the option is a build error with `chromiumSandbox = "zypak"`. With `chromiumSandbox = "disabled"` Chromium does not create namespaces anyway. |
| An app that relaunches itself through Spawn (Steam) | **No.** Its `SHARE_PIDS` requests would be refused. |
| Any app that does not build its own sandbox from user namespaces | **No.** It would get only the cost. |

### Recommended configuration

```nix
security.flatnix.apps.firefox = {
  allowUserNamespaces = true;
  # no direct connection to PipeWire: camera and screen sharing still
  # work through the portals, which hand over a connection of their own
  permissions = [ "--nofilesystem=xdg-run/pipewire-0" ];
};
```

The same works for `librewolf`, `thunderbird` and other Gecko-based apps.

**`--nofilesystem=xdg-run/pipewire-0`** keeps PipeWire's socket out of the
sandbox, whatever a profile layer grants. Flathub's Firefox and LibreWolf
do not grant it today. The line keeps it that way if a later Flathub
profile, or one of your own layers, adds it. It does not cut the socket
out of `host` or `host-root`, which carry the host's `/run` along under
`/run/host/root`. If the app has one of those, remove it too. The report's
`CHECK` lists them. (flatnix refuses grants of `/run`, `/run/user` or the
runtime directory itself, because they contain its instance state.)

Camera and screen sharing do not need that socket:

- **Screen sharing** (on Wayland) goes through the ScreenCast portal. The
  portal opens a PipeWire connection itself, labels it with the app ID it
  got over D-Bus, and hides every node except the streams you picked in
  the portal dialog. It then gives the app that connection as a file
  descriptor (`OpenPipeWireRemote`, used with `pw_context_connect_fd`).
- **The camera** goes through the Camera portal in the same way, when
  Firefox's PipeWire camera support (`media.webrtc.camera.allow-pipewire`)
  is on. The portal checks the camera permission in the permission store
  under the app ID it got over D-Bus. Otherwise Firefox opens
  `/dev/video*` directly (V4L2), which Flathub's profile allows with
  `devices=all`.

This follows from xdg-desktop-portal's design and source (1.22). flatnix
has not tested screen sharing or the camera end to end.

**The PulseAudio socket.** Keep it (`sockets=pulseaudio`, from the Flathub
profile): the browser plays sound through it, not through `pipewire-0`, so
`--nofilesystem=xdg-run/pipewire-0` does not affect sound. The option
changes nothing there ([measured above](#2-app-identity-towards-services-that-read-flatpak-info)):
any client of the socket can play, record and ask for full access, with
or without it, as under Flatpak. If the app needs neither sound nor the
microphone, add `"--nosocket=pulseaudio"`.

**Wayland.** Leave `security.flatnix.wayland.securityContext` at `"auto"`,
or set it to `"require"` so that apps refuse to start without the security
context. With it, the compositor gets the app ID from the launcher, not
from `/.flatpak-info`.

### Reading the report

The report puts these flags, each in parentheses, after the app's line.
For a Gecko app **without** the option:

```
NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay active inside flatnix; its chroot and user/network/IPC namespaces are unavailable (as on Flathub) unless apps.<name>.allowUserNamespaces is set (README: Firefox-based browsers)
```

**With** the option, for Flathub's Firefox:

```
NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay active inside flatnix, and with allowUserNamespaces also its chroot and user/network/IPC namespaces
CHECK: user namespaces allowed (allowUserNamespaces): more kernel attack surface; set only for apps that build their own sandbox, e.g. Gecko-based browsers; with chroot it can also hide or forge its /.flatpak-info towards services that identify a directly connected client by it (PipeWire and its PulseAudio server, Wayland compositors without the security context), reached through: pulseaudio wayland /run/.heim_org.h5l.kcm-socket /run/udev:ro xdg-run/speech-dispatcher:ro (README: Firefox-based browsers)
```

How to read the `CHECK`:

- Every app with the option gets the first part, up to `Gecko-based
  browsers`. It stands for [cost 1](#1-more-kernel-attack-surface). It is
  correct for any app that builds its own namespace sandbox. If the app
  does not, remove the option.
- The part from `with chroot` on appears only if the app has a grant
  through which it may reach such a service ([cost
  2](#2-app-identity-towards-services-that-read-flatpak-info)). The list
  after `reached through:` names those grants, taken from the profile.
  `pulseaudio` and `wayland` are the sockets of the table above
  (`pulseaudio` is listed because `pipewire-pulse` reads the file, though
  the option gains an app nothing there). Every
  filesystem grant at `host`, `host-root`, `xdg-run/...` or `/run/...` is
  listed too, because flatnix cannot tell which socket such a path holds.
  Firefox's three entries (the Kerberos KCM socket, the udev database,
  speech-dispatcher) are listed for that reason, not because those
  services are known to identify clients this way.
- If the list contains `xdg-run/pipewire-0`, `host` or `host-root`, the
  PipeWire case applies. That is what the
  [recommended configuration](#recommended-configuration) avoids. If it
  contains `wayland`, check that your compositor supports the security
  context.

The lines are in `report.txt` of `system.build.flatnixReport` (Home
Manager: `home.flatnixReport`), see [Quick start](#quick-start).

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
- Landlock IPC scoping as for apps (`security.flatnix.landlock`, Linux
  6.12+): the host's abstract Unix sockets and processes outside the
  sandbox are out of reach, also with `network`;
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
`allowNixDaemon` (the daemon, the whole store and the host's Nix
configuration, so `nix` inside uses your substituters and experimental
features), `allowUserNamespaces` and Flatpak finish-args in
`permissions`.

A bind can be writable with some paths inside it kept read-only, for a
tool's own state directory in which some files are run or loaded later by
programs on your host (hooks, plugins, a settings file that defines
commands):

```nix
binds = [ {
  src = "~/.config/some-tool";
  mode = "rw";
  readOnly = [ "hooks" "plugins" "settings.json" ];
} ];
```

They are protected like `projectReadOnly` (below): a missing path is
masked so the tool cannot create it (bubblewrap leaves an empty directory
there on the host; create the file first if a host program expects a
file), and a symbolic link on the way refuses the launch. Nothing is
read-only by default: flatnix does not know any tool's layout.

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
way, or a directory on the way that cannot be searched, refuses the
launch). When `.git` is a file (a linked worktree or a submodule
checkout), that file is read-only, so the tool cannot point it at a git
directory of its own. If that git directory lies **inside** the project
(a bare repository in `.bare` with a `.git` file saying `gitdir:
./.bare`, or `git init --separate-git-dir` into the project), its
configuration and hooks are not protected: add them to `projectReadOnly`
(e.g. `[ ".bare/config" ".bare/hooks" ]`). Commits still work: objects, refs and the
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
  services on your loopback, and abstract Unix sockets of the host where
  Landlock is not used (`security.flatnix.landlock`, below).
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

`system.build.flatnixReport` (NixOS) and `home.flatnixReport` (Home
Manager) list the entries and their grants in a section `cli sandboxes`;
`system.build.flatnixCliReport` is that section alone. Design,
threat model and tests: [`docs/cli-sandbox.md`](docs/cli-sandbox.md).

## Background apps, autostart and launchers

Two portals let an app arrange to be started later:

- **Background** (`RequestBackground` with `autostart`): xdg-desktop-portal
  writes `~/.config/autostart/<app id>.desktop` with
  `Exec=flatpak run --command=<cmd> <app id> <args>`. At the next login the
  session (or `systemd-xdg-autostart-generator`) runs it.
- **DynamicLauncher** (`PrepareInstall`/`Install`, used for web apps and
  shortcuts): a desktop entry in
  `~/.local/share/xdg-desktop-portal/applications/` with
  `Exec=flatpak run --command=<cmd> '<app id>' <args>`, shown in the menu.
  **Opt-in per app** (defence in depth): only apps with
  `apps.<name>.dynamicLauncher = true` can call it; for the others the
  D-Bus proxy answers `AccessDenied`. Every other portal stays reachable,
  and so does the portal's `version` property. The report marks an app
  that opts in with a `CHECK`. Who is affected: apps that add their own
  menu entries (browsers' "install as app", launchers for games or
  shortcuts); they report that the portal refused, and need the option.
  Without it, a session-bus `talk`/`own` grant that covers the portal's
  connection (`org.freedesktop.portal.Desktop`,
  `org.freedesktop.background.Monitor`, or a wildcard such as
  `org.freedesktop.portal.*`) is lowered to `see`, with a warning at
  launch: the proxy would otherwise let every call through to it. The
  other portals stay reachable; a wildcard loses `talk` to the other names
  it covers, which then need their own grant. No Flathub app has such a
  grant today. An app ID that covers those names (its implicit
  `--own=<app id>.*`) does not start without the option. Recommended:
  leave it off and set it only for an app whose launchers you want; an
  app with `--socket=session-bus` (never taken from Flathub) reaches the
  portal either way ([architecture §6.7](docs/architecture.md#67-d-bus-proxy)).

Both resolve the word `flatpak` through `PATH`. flatnix installs a `flatpak`
shim first in `PATH` (on NixOS in the system profile and in a profile of
its own ahead of all others, so the login shell, the systemd user manager
and xdg-desktop-portal all find it, also when a user's profile has a
`flatpak`): `flatpak run` of the app ID of an installed flatnix app starts
that app in its flatnix sandbox; every other call (`flatpak install`,
`flatpak run` of a real Flatpak app, ...) goes to the real `flatpak` with
its arguments unchanged. An app ID that is also installed as a real
Flatpak is the real one's: `flatpak run` starts it (its exported desktop
entries and `exports/bin` call `flatpak run`); flatnix's own desktop
entries start the flatnix app through `flatnix-run`.

| | no Flatpak (default) | `services.flatpak.enable` |
|---|---|---|
| `flatpakShim.enable = null` | on | off, with a warning |
| `flatpakShim.enable = true` | on | on, in front of the system's `flatpak` |
| `flatpakShim.enable = false` | off | off |

Standalone Home Manager installs the shim in `home.packages`; with the
default `null`, a host `flatpak` found at run time (in `PATH`,
`/run/current-system/sw/bin`, `/usr/local/bin`, `/usr/bin`, `/bin`) takes
every call and activation prints the warning (activation looks in those
directories, and in its own `PATH`); `true` serves flatnix apps next to it. The shim is
then in `~/.nix-profile/bin`, so it is used only where that directory is
in `PATH` before any other `flatpak`: the login shell (Nix's profile
script) usually has it; on many distributions the systemd user manager
(which `systemd-xdg-autostart-generator` and xdg-desktop-portal use) does
not, which `systemctl --user show-environment` shows. Activation then
warns (when the shim serves flatnix apps): the portal-written lines of
flatnix apps would reach the `flatpak` found there, or none. Put the
profile first, for example with
`~/.config/environment.d/50-nix-profile.conf` containing
`PATH=$HOME/.nix-profile/bin:$PATH`, and log in again. Inside NixOS the
NixOS setting decides, and the system's index includes each user's Home
Manager packages.

What the shim honours for a flatnix app:

- The app ID selects the app, and nothing else does. It is looked up in an
  index built from the installed packages (`/etc/flatnix/apps.json` on
  NixOS: system packages for everyone, `users.users.<name>.packages` and
  Home Manager packages for that user; standalone Home Manager: an index in
  the store). The index and every profile must resolve into `/nix/store`;
  an app ID that two packages provide is refused.
- `--command=<cmd>` must be a program name or an absolute path (no `.` or
  `..`), and it must be in the app's own closure, as for any flatnix launch.
  The arguments after the app ID are only the sandboxed command's
  arguments: they cannot choose another app, another profile or a host
  program.
- `--file-forwarding` is refused (exit status 125): no portal writes it,
  and flatnix's own desktop entries open files without it.
- When the shim was started from a desktop entry it can identify (GLib's
  launch, including the portal's `Launch`, `gio launch` and entries with
  `Terminal=true`, or a systemd-xdg-autostart-generator unit) and that
  entry names an app (`X-Flatpak`, `X-XDP-Autostart`, which the portals
  write), the invocation must be `flatpak run` of that app, whether or not
  it is a flatnix app: an app cannot use its autostart entry or its
  launchers to start another app, flatnix or Flatpak, or to reach the real
  `flatpak` otherwise. The entry is read exactly as GLib reads it; one
  with a key that only looks like `X-Flatpak` or `X-XDP-Autostart` is
  refused.
- Otherwise (launchers and autostart programs that give no such signal:
  rofi, fuzzel, Quickshell-based shells, dex, a shell), a
  command line of the form the portals write, `flatpak run --command=…`
  with `--command=` first, runs only if it is the line of an autostart
  entry (`~/.config/autostart/<app id>.desktop`) or launcher
  (`~/.local/share/xdg-desktop-portal/applications/<app id>.*.desktop`)
  the portals wrote for the requested app, word for word (field codes
  such as `%u` may be left out, empty or kept; a launcher that fills in a
  file there is refused), however the launcher splits it into words.
  This check applies to every app ID, real Flatpak apps included,
  whenever the shim is the `flatpak` that runs the line.
  To run such a command yourself, put another option
  first: `flatpak run --user --command=sh <app id>` (or `--system`;
  for a flatnix app both are ignored), or use the app's desktop entry.
- `--arch` (and `<id>/<arch>/<branch>`) must be the app's arch. `--branch`,
  `--user`, `--system` and `--installation` are accepted and ignored: a
  flatnix app has one build, from the configuration that installed it.
- `--no-a11y-bus`, `--a11y-bus` and `--no-documents-portal` are accepted
  only when the profile already says the same. Every other option
  (`--sandbox`, `--filesystem=`, `--devel`, `--env=`, `--cwd=`, ...) is
  refused with exit status 125, never ignored.

Without a real `flatpak` the shim answers `flatpak ps` and
`flatpak kill <app id|instance>` for flatnix instances itself (`kill`
checks that the process really is that instance's sandbox), and every other
call exits 127 with a message. With a real one, `ps`, `kill` and the
portal's background monitor see flatnix instances directly. The monitor
works in both cases: an app in the background without the permission is
killed, and its `SetStatus` message is shown.

## Theming

A Flatpak app sees the host's dark-mode preference, accent colour and
font settings through the Settings portal, but none of the host's theme
files or toolkit configuration. With `security.flatnix.hostTheming` (on by
default) flatnix also shows the sandbox, read-only, at every launch:

| host | in the sandbox | read by |
|---|---|---|
| GTK themes, KDE colour schemes and the theme directories of the selected Qt plugins of the system profile, `/etc/profiles/per-user/$USER` and `~/.nix-profile` (`share/{themes,color-schemes,<plugin key>}/<name>`) | `/run/host/share/<dir>/<name>`, `/run/host/profile-share/<n>/<dir>/<name>` | `gtk-theme-name`, `GTK_THEME`, KDE, Qt styles that search `$XDG_DATA_DIRS/<key>` |
| `$XDG_DATA_HOME/{themes,color-schemes,<plugin key>}/<name>` | `/run/host/user-share/<dir>/<name>` | GTK, KDE, Qt styles |
| `~/.themes/<name>`, `~/.icons/<name>` | `/run/host/user-home-share/{themes,icons}/<name>` | GTK, cursor themes (`~/.icons/default`) |
| `$XDG_CONFIG_HOME/gtk-3.0`, `gtk-4.0` (without `bookmarks` and `servers`) | the app's `$XDG_CONFIG_HOME/gtk-3.0`, `gtk-4.0` | `settings.ini`, `gtk.css` (libadwaita colours) |
| `$XDG_CONFIG_HOME/kdeglobals` | `/run/host/user-config/kdeglobals`, first in `XDG_CONFIG_DIRS` | KDE Frameworks (colour scheme) |
| `$XDG_CONFIG_HOME/<key>` for each key of the selected Qt plugins (case ignored) | the app's `$XDG_CONFIG_HOME/<key>` (absolute file paths in its top-level files rewritten to where the files are inside) | the selected platform theme / style |
| Qt platform-theme and style plugins the host selects, from `lib/qt-*/plugins` of the system profile, `/etc/profiles/per-user/$USER`, `~/.nix-profile` (and store entries of the host's `QT_PLUGIN_PATH`) | `/run/host/qt-plugins/<5\|6>/{platformthemes,styles}/<file>` (links to the plugin's store path, bound with its closure), last on `QT_PLUGIN_PATH` | Qt 5 / Qt 6 apps |

`XDG_DATA_DIRS` lists the new directories, and `XCURSOR_PATH` lists every
`icons` directory of `XDG_DATA_DIRS`, for clients that load cursor themes
themselves (GTK 3.24.50+ and GTK 4 ask the compositor through
`cursor-shape-v1` where it is supported).

What this means in practice:

- **GTK 3 themes** follow the host. On Wayland GTK 3 takes the theme name
  from the Settings portal, i.e. from dconf
  (`org.gnome.desktop.interface gtk-theme`; Home Manager's `gtk.theme` sets
  it as well as `settings.ini`); the theme itself must be installed in one of
  the places above, e.g. `home.packages = [ pkgs.adw-gtk3 ];`.
- **libadwaita / GTK 4** apps ignore GTK themes. Custom colours come from
  `~/.config/gtk-4.0/gtk.css`; libadwaita 1.6 and later read CSS variables:
  ```css
  :root { --headerbar-bg-color: #303030; --window-bg-color: #242424; }
  ```
  (the older `@define-color headerbar_bg_color …` names work with libadwaita
  before 1.6). Dark mode and the accent colour come from the Settings portal
  either way.
- **Qt** apps follow what the host's environment selects:
  `QT_QPA_PLATFORMTHEME` and `QT_STYLE_OVERRIDE` as the host sets them (an
  app's own `[Environment]` can only narrow that, never add a key), and the
  style the platform theme's configuration names (a value in its `~/.config/<key>` files or in
  `kdeglobals` that is the key of a style plugin you have). The launcher
  knows no plugin by name: it finds the plugin with that key (from the plugin's own Qt metadata, as Qt
  does) in your Nix profiles, takes the variant for the app's Qt major
  version (by the app's closure), binds its store path and closure
  read-only and links it into `/run/host/qt-plugins/<major>`, which comes
  last on `QT_PLUGIN_PATH` (the app's own plugins first). Plugins of the
  same package come along (a platform theme's own style plugin). A plugin's
  settings and themes are found by the keys in the chosen plugins' metadata:
  `~/.config/<key>` and `share/<key>` (case ignored), e.g. `~/.config/qt6ct`
  for the `qt6ct` platform theme; apps without Qt get none of them. Paths in
  a plugin's settings are rewritten to resolve inside; a path to a store
  file is bound with its closure, unless it belongs to a Nix profile, the
  system or `/etc`. A
  plugin is skipped (debug log) unless it was linked against the qtbase
  build in the app's closure: theme plugins use Qt's private API, so a mismatch could
  crash the app; with a mismatch Qt falls back to its default theme. NixOS's
  `qt.platformTheme`/`qt.style` and Home Manager's `qt` module install the
  plugins into these profiles. `gtk3` and `xdgdesktopportal` are part of
  qtbase and need nothing. Without a platform theme a Qt 6 app inside a
  sandbox uses `xdgdesktopportal` and follows the Settings portal's dark
  mode (Qt ≥ 6.5).
- **Links are resolved on the host.** Home Manager's links (also two hops
  through `home-manager-files`) are bound from their final store target; a
  link to a theme in `~/.themes`, `$XDG_DATA_HOME/themes` or `~/.icons` is
  followed too. A link anywhere else (for example a dotfile manager's link
  to `~/dotfiles/gtk-4.0`) is refused with a warning: grant that directory
  with `--filesystem=xdg-config/gtk-4.0:ro` instead. Entries outside the
  store are opened when they are checked, without following links, and
  bound by fd (`--ro-bind-fd`), so swapping one for a link afterwards
  mounts nothing; nothing from `$XDG_RUNTIME_DIR` is ever mounted.
- **The app's own `~/.var/app/<id>/config/gtk-3.0` and `gtk-4.0`** are
  hidden while host theming is on (read-only host files win; GTK's file
  chooser cannot save bookmarks there) and come back when it is off. They
  are never modified: the only write on the host is an empty mount-point
  directory when the app's directory has none (as Flatpak's
  `--filesystem=xdg-config/gtk-4.0:ro` grant creates). A directory that the
  app's permissions already grant (`xdg-config/gtk-3.0`) is left to the
  grant.

`hostTheming = false` (globally, or `apps.<name>.hostTheming` per app) gives
Flatpak's behaviour: `QT_QPA_PLATFORMTHEME`/`QT_STYLE_OVERRIDE` are still
passed through, but only plugins in the app's own closure can answer them. `flatnixReport` lists the apps with host theming on and
off at the end of `report.txt`.

## Debugging

Each wrapped binary is a two-line script that names its profile:

```sh
$ cat $(command -v gnome-text-editor)
#!/nix/store/…-bash-…/bin/bash
exec /nix/store/…-flatnix-run-…/bin/flatnix-run --profile /nix/store/…/share/flatnix/org.gnome.TextEditor.profile.json -- /nix/store/…-gnome-text-editor-…/bin/gnome-text-editor "$@"
```

Useful commands, with `P` set to that profile path. `flatnix-run` is the
launcher named on the `exec` line; it is not installed on `PATH`:

```sh
alias flatnix-run="$(awk '$1 == "exec" {print $2}' "$(command -v gnome-text-editor)")"
```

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

# The effective permissions, as `flatpak info --show-permissions` prints them
flatnix-run --show-permissions org.gnome.TextEditor

# Can the app reach a host path? (hidden, read-only or read-write)
flatnix-run --file-access ~/Documents org.gnome.TextEditor

# Why the build chose those permissions (Flathub match, layers, dropped grants)
jq '.match, .permissions' "$P"

# Running instances (flatnix instances are listed like Flatpak ones; the
# shim answers this itself when there is no real flatpak)
flatpak ps

# What the `flatpak` shim does with a command line (FLATNIX_DEBUG logs it)
FLATNIX_DEBUG=1 flatpak run --command=gnome-text-editor org.gnome.TextEditor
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

### Inspecting the effective permissions

`flatnix-run --show-permissions <appId>` prints the permissions a launch of
the app applies, in the format of `flatpak info --show-permissions`: the
Flathub entry (or the strict profile) with your `apps.<name>` options, then
the runtime overrides if `runtimeOverrides` is on, then the restrictions
of your `flatpak override` / Flatseal files, then the X11 policy. It uses
the launcher's own code, so a broken override file fails here as it fails a
launch, and restrictions taken from Flatpak's files are listed on stderr.

`flatnix-run --file-access <path> <appId>` answers like `flatpak info
--file-access`: `hidden`, `read-only` or `read-write` for a host path,
from those permissions, the app's own `~/.var/app/<appId>` and your
`extraBinds`, and, for an app Flathub renamed, its old `~/.var/app/<old ID>`
(which a launch exposes too, [`docs/updates.md`](docs/updates.md) §3.2;
Flatpak's `--file-access` leaves it out). It does not cover the read-only Nix store paths the app runs
from, nor files the app gets through the FileChooser portal. It is not
available for cli sandboxes.

The app ID is looked up as `flatnix/<appId>.profile.json` in
`$XDG_DATA_DIRS` and `/run/current-system/sw/share` (the NixOS module links
`share/flatnix` into the system and per-user profiles for this);
`--profile "$P"` names a profile directly, which you need when two
installed packages carry the same app ID. Both options only read files.

## Updates and permission changes

An update of nixpkgs, flatnix or its Flathub database can change an app's
sandbox. Flatpak asks "New permissions ... Proceed?"; flatnix shows the
change instead ([`docs/updates.md`](docs/updates.md)):

- The report starts with the database's generation date, and evaluation
  warns when the database is more than `databaseMaxAgeDays` (90) days older
  than the nixpkgs you build with.
- Every generation records its sandboxes in `/etc/flatnix/permissions.json`
  (Home Manager: `<generation>/flatnix-permissions.json`). Activation prints
  the apps whose sandbox widened, narrowed, appeared or disappeared, and
  `flatnix-permissions-diff` compares any two generations. It works before
  a switch too:

  ```sh
  nixos-rebuild build && flatnix-permissions-diff /run/current-system ./result
  ```

- Optionally, `permissionChanges.baseline = ./flatnix-permissions.json;`
  (a reviewed copy of the manifest) makes evaluation warn, or fail with
  `baselineCheck = "error"`, when an app's Flathub permissions changed.
- Apps that Flathub marks end-of-life or renames are marked in the report.
  A renamed app's data in `~/.var/app/<old ID>` moves to the new ID at its
  first launch, with a symlink left behind, as Flatpak does. The exception
  is data that belongs to an installed Flatpak of the old ID, which is left
  alone.

## Refreshing the Flathub database

`db/*.json` is a vendored snapshot of Flathub's built app metadata, taken
from the OSTree summary (about 10 requests, 18 MB). To refresh it, run this
in a writable checkout:

```sh
nix run .#flathub-db-update -- db            # scrape and swap in the new files
nix run .#flathub-db-update -- db --validate # also cross-check a sample against `flatpak remote-info`
```

Then review the diff, run `nix flake check`, and commit. The format, and
what is and is not verified about the download, are described in
[`db/README.md`](db/README.md). Wrappers read the DB at build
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
just check-changed                   # what the pre-push hook runs: the checks your changes need
just test-group session              # one CI group of VM tests (tests/vm/ci-groups.json)
just fuzz 60                         # every fuzz target of the launcher's parsers for 60 s (launcher/fuzz/README.md)
```

How to contribute (dev shell, git hooks, branches, commit messages, how CI
is laid out) is in [`CONTRIBUTING.md`](CONTRIBUTING.md); how to report a vulnerability is in
[`SECURITY.md`](SECURITY.md). Changes are listed in
[`CHANGELOG.md`](CHANGELOG.md).

Checks:

| check | what it covers |
|---|---|
| `launcher`, `launcher-probe` | the Rust launcher with `cargo test` |
| `seccomp-filters`, `seccomp-behaviour` | the 16 filters, each exercised under bwrap |
| `seccomp-sanitizers` | the generator under ASan and UBSan, for every filter and its error paths (weekly, `.github/workflows/fuzz.yml`) |
| `flathub-db`, `db-units`, `db-consistency` | the DB package; parser unit tests; cross-file consistency (alias and index targets exist) |
| `profile-schema` | the example profiles validate against `launcher/profile.schema.json` |
| `mkprofile`, `lib-tests` | the wrapper builder and its suite: real wrappers of several apps, every profile accepted by `flatnix-run --check-profile` |
| `eval-nixos`, `eval-nixos-disabled`, `eval-home-manager-stub`, `eval-broad-grants`, `eval-graphics-32bit` | module evaluation; with `enable = false` the system is unchanged; the `warnBroadGrants` warning; with `hardware.graphics.enable32Bit` the 32-bit driver root is in `/etc/flatnix/host.json` (x86_64 only) |
| `eval-home-manager-nixos`, `eval-home-manager-standalone`, `home-manager-standalone` | the real Home Manager: as a NixOS module (`useUserPackages`) each package is wrapped on its own and `home-manager-path` passes the NixOS hook untouched; a standalone configuration evaluates without warnings and its `activationPackage` builds |
| `consumer` | a minimal NixOS system that uses the module builds |
| `vm-basic`, `vm-sandbox` (alias `nixos-basic`), `vm-sandbox-dbus-daemon`, `vm-strict`, `vm-process`, `vm-wayland`, `vm-gpu`, `vm-dbus-precedence-*`, `vm-electron`, `vm-electron-inner-sandbox`, `vm-spawn`, `vm-zypak`, `vm-zypak-off`, `vm-userns`, `vm-home-manager-{nixos,standalone}` | NixOS VM tests: real launches (under a headless sway where the test needs a display), the probe inside the sandbox, the invariants of `docs/architecture.md` §1, signals and terminals, GPU devices and drivers, Electron and Chromium apps, Home Manager-installed apps (see [`tests/vm/README.md`](tests/vm/README.md)) |
| `vm-sockets` | the sound, X11 and accessibility sockets against real servers in the VM: PipeWire with pipewire-pulse (`sockets=pulseaudio`, `xdg-run/pipewire-0`), Xwayland with cookie authentication (`x11`, `fallback-x11`, the filtered Xauthority) and the at-spi bus proxy |
| `vm-theming` | host theming: grim screenshots of sandboxed GTK 3 and libadwaita apps take the host's GTK theme and `gtk.css` colours (and the defaults with `hostTheming = false`); symlink refusal, read-only config, cursors |
| `vm-theming-qt` | host theming for Qt: sandboxed Qt 5 and Qt 6 (PyQt) apps take the host's qt5ct/qt6ct colour schemes and a Kvantum theme from the host profiles' plugins (pixels), skip a plugin built for another Qt, use the default palette with `hostTheming = false` and follow the portal's dark mode without a platform theme |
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
  fuzz/                 cargo-fuzz targets for the parsers (launcher/fuzz/README.md)
lib/                    wrapPackage & co (Nix) and the wrapper builder flatnix-mkprofile (lib/mkprofile, Python)
  data/                 curated app-ID aliases, built-in excludes, nixpkgs-specific permission fixes
modules/                NixOS and Home Manager modules (shared options in common-options.nix), the app index
migrate/                flatnix-migrate (Python): copies existing app data into ~/.var/app/<appId>
seccomp/                Flatpak's setup_seccomp() ported to a generator; the 16 pre-generated filters
db/                     Flathub permission DB snapshot, scraper and refresh script
tests/vm/               NixOS VM tests
tests/probe/            sandbox probe and the flatnix-vs-Flatpak comparison
tests/flake-checks.nix  the other integration checks
nix/devshell.nix        the development shell (linters, formatters, test runners, git hooks)
nix/fuzzshell.nix       the fuzzing shell (`nix develop .#fuzz`: cargo-fuzz, GLib)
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
