# App compatibility

Which nixpkgs apps are known to work under flatnix, which have known
issues, and which flatnix leaves unsandboxed on purpose. The list is
curated by hand: an app that is not listed may work fine. For a wider,
automated view, [`app-matrix-results.md`](app-matrix-results.md) has a run
over Flathub's 100 most installed apps, with the cause of each failure.

To add an app or correct an entry, open an issue with the
[wrong app match or permissions template](../.github/ISSUE_TEMPLATE/app_profile.md)
or the bug report template, or a pull request that edits this page.

## Platforms and NixOS releases

flatnix supports `x86_64-linux` and `aarch64-linux`, on NixOS and with
Home Manager. Until 1.0, a minor release may still change options and
defaults ([releasing.md 1.1](releasing.md#11-version-numbers)).

CI tests nixos-unstable (the flake's `flake.lock`) and the NixOS release
named by `BRANCH` in
[`.github/workflows/ci.yml`](../.github/workflows/ci.yml), currently
nixos-26.11. The NixOS VM tests and the full check suite run on x86_64. On
aarch64 the flake evaluates and the seccomp filters are generated
natively, but flatnix has not been tested on aarch64 hardware. Other NixOS
releases are best effort, and flatnix is built locally for them (the
[binary cache](configuration.md#binary-cache) holds only the revisions CI
uses). A weekly [app matrix](app-matrix.md) starts the 100 most popular
Flathub apps in a VM ([latest results](app-matrix-results.md)).

## Status values

- **VM-tested**: a NixOS VM test in `tests/vm` installs the nixpkgs
  package and checks it. The notes say how far: some tests only check the
  wrapper and the bwrap command line, others run the app.
- **reported working**: a user reported that it works, in the linked
  issue.
- **known issue**: it needs a setting, or part of it does not work; the
  notes say what.
- **excluded**: flatnix leaves it unsandboxed by design.

## Apps

| nixpkgs attribute | Flathub ID matched | status | evidence | notes |
|---|---|---|---|---|
| `chromium` | `org.chromium.Chromium` | VM-tested | `vm-zypak`, `vm-electron` | Runs for 20 s with a window in headless sway, with `--disable-gpu`. With Spawn (the default) it keeps Chromium's own sandbox through zypak; chrome://sandbox says "You are adequately sandboxed". Without Spawn it is not wrapped by default ([Chromium and Electron apps](apps.md#chromium-and-electron-apps)). |
| `element-desktop` | `im.riot.Riot` | VM-tested | `vm-zypak`, `vm-electron` | Runs with a window, with `--disable-gpu`; native Wayland, no X11. Renderers in zypak sub-sandboxes. |
| `signal-desktop` | `org.signal.Signal` | VM-tested | `vm-zypak`, `vm-electron` | Runs with a window, with `--disable-gpu`. Its main window uses `webPreferences.sandbox = false`, so that renderer is not in Chromium's sandbox, as on the host; it is still inside flatnix's. |
| `mqttx` | `com.emqx.MQTTX`, only with `apps.mqttx.appId` | VM-tested | `vm-zypak` | The package's desktop file does not name the Flathub ID, so the test sets `apps.mqttx.appId = "com.emqx.MQTTX"`; without it the app gets the strict profile. It uses Electron older than 38, which starts on X11 unless told otherwise: the test passes `--ozone-platform=wayland`. |
| `firefox` | `org.mozilla.firefox` | VM-tested | `vm-userns`, `vm-compat` | Runs headless. Gecko's content sandbox is checked with and without `apps.firefox.allowUserNamespaces` ([Firefox-based browsers](apps.md#firefox-based-browsers)). For `programs.firefox.policies` see [`faq.md`](faq.md#does-it-work-with-programsfirefox). |
| `steam` (`programs.steam.enable`) | `com.valvesoftware.Steam` | known issue | `vm-steam-fhs` | Needs `apps.steam.spawn = "all"` and `apps.steam.x11 = "flatpak"`, and Spawn must be available. Only the offline bootstrap is tested: no login, no games, no Proton ([Steam](apps.md#steam)). |
| `steam-run-free` | none (`org.flatnix.steam-run`) | VM-tested | `vm-fhs-env` | FHS mode, offline. Its name, `steam-run`, is on the built-in exclude list; the test wraps it with `extraPackagesToWrap`. A 32-bit program runs in it. |
| `gnome-text-editor` | `org.gnome.TextEditor` | VM-tested | `vm-basic` | Wrapper, profile, desktop entry and D-Bus service, and the bwrap command line are checked; the app is not started. |
| `swayimg` | none (`org.flatnix.swayimg`, strict profile) | VM-tested | `vm-basic` | Installed through `users.users.<name>.packages`. Wrapper and bwrap command line only; not started. With the strict profile it has no network and no host files. |
| `zoom-us` | `us.zoom.Zoom` (alias table) | known issue | app matrix | Unfree. Needs `apps.zoom.x11 = "flatpak"` (or the broader `fhs.x11 = "declared"`, which covers every FHS-mode app): its launcher picks Qt's `xcb` platform in its own code, and without X11 it exits with status 0 before a window ([Apps that need X11](apps.md#apps-that-need-x11)). The app matrix runs it only with the defaults, where it fails; a separate targeted matrix run with `fhs.x11 = "declared"` opened its window through Xwayland. |
| `bitwarden-desktop` | `com.bitwarden.desktop` (alias table) | known issue | [`architecture.md`](architecture.md) §5.3 | Flathub's grants that install its browser integration (native-messaging manifests in browsers' directories) are not applied. Not tested in a VM. |
| `hello` | none | excluded | `vm-basic` | A terminal program: not wrapped, it runs as installed. |

The VM tests run on x86_64 without a real GPU. The apps above that show a
window are started with `--disable-gpu`; the GPU path itself is tested
with Mesa's software renderers in `vm-gpu`.

Two tests use a test app rather than a real nixpkgs app:
`vm-sandbox` (and `vm-sandbox-dbus-daemon`) give a test app
(`tests/vm/testapp.nix`) the Flathub ID `org.gnome.Calculator`, so it runs
with that app's Flathub permissions in a full session with portals. It is
not the real gnome-calculator.

`tests/probe/PARITY.md` compares gnome-calculator, gnome-text-editor,
fragments and vlc, wrapped with `wrapPackage`, against their Flathub
builds by running a probe in both sandboxes. That compares the sandboxes,
not whether the apps work.

## Known issues by kind

These affect groups of apps rather than one package. Each links to its full description; [security-tradeoffs.md](security-tradeoffs.md) has the risks.

- **Apps that need X11 but also declare Wayland** lose X11 on a Wayland
  session under the default X11 policy, unless the build shows them to be
  X11-only clients or forced to X11 by a toolkit backend setting: Java
  apps, Python apps with Tk, tigervnc's viewer, the Steam client, and apps
  that pick X11 in their own code. Fix:
  `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11); [`wayland-only.md`](wayland-only.md) §2.6).
- **Electron apps older than Electron 38** start on X11 unless told
  otherwise; with the X11 policy they then have no display. flatnix sets
  no toolkit variables, so they need their own variable or argument for
  Wayland ([Apps that need X11](apps.md#apps-that-need-x11)),
  or `apps.<name>.x11 = "flatpak"`.
- **Apps installed with `nix profile`, `nix run`, `nix-env`, or started by
  store path** are not sandboxed ([Packages installed through other options](configuration.md#packages-installed-through-other-options)).
- **Desktop components that are not built-in excludes** (bars, launchers,
  notification daemons, on-screen displays) are sandboxed by default and
  may not work until you list them in `exclude`. The report and
  `flatnix doctor` name the ones flatnix detects; a component that uses
  only one privileged Wayland protocol is not detected
  ([Desktop components](flatpak-comparison.md#desktop-components)).
- **Apps already sandboxed by nixpak or a similar tool** start their own
  bubblewrap, which cannot start inside flatnix's sandbox. Install the
  plain package instead, or set `apps.<name>.enable = false` to keep only
  the other sandbox ([Apps already sandboxed by another tool](apps.md#apps-already-sandboxed-by-another-tool)).
- **Apps that Flathub grants a host-escape location** (writing autostart
  entries, GNOME Shell extensions, KDE's `org.kde.*` names, native-messaging
  manifests and others) lose that grant ([What a package can claim](flatpak-comparison.md#what-a-package-can-claim);
  [`architecture.md`](architecture.md) §5.3 lists them and the number of
  apps affected).

## Excluded by default

`lib/data/excludes.json` lists the packages flatnix leaves unsandboxed,
each with a reason. On `development` it has 279 entries. The kinds:

| kind | examples | why |
|---|---|---|
| terminal emulators | `alacritty`, `foot`, `kitty`, `wezterm` | their children are your shells |
| editors and IDEs | `vscode`, `emacs`, `neovim`, `android-studio` | they need your toolchains and files |
| file managers | `nautilus`, `dolphin`, `caja` | they need the whole filesystem and start other apps |
| desktop shells and session components | `gnome-shell`, `cosmic-panel`, `dunst` | they are part of the session |
| application launchers | `fuzzel`, `bemenu`, `albert` | they start other apps |
| FHS launchers | `lutris`, `heroic`, `bottles`, `steam-run` | game launchers stay excluded until each has its own VM test; `steam-run` runs arbitrary programs and is sandboxed only on request (Steam itself is sandboxed) |
| system administration tools | `gparted`, `gnome-disk-utility` | they need host devices, polkit or the system bus |
| desktop services | `evolution-data-server`, `gcr` | they provide session D-Bus services to other apps |
| screen lockers, input methods, Nix and Flatpak tooling | `gtklock`, `fcitx5`, `flatpak` | system-wide integration |

`useBuiltinExcludes = false` turns the list off, and
`extraPackagesToWrap` sandboxes one listed package anyway ([Built-in excludes](configuration.md#built-in-excludes)).
