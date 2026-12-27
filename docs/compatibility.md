# App compatibility

This page lists the platforms flatnix supports, apps that were checked by hand
or by a VM test, and known issues. An app that isn't listed may work fine.
[`tested-apps.md`](tested-apps.md) has a wider list of 100 popular apps from an
automated test.

To add or correct an entry, open an issue with the
[wrong app match or permissions template](../.github/ISSUE_TEMPLATE/app_profile.md)
or send a pull request for this page.

## Platforms and NixOS releases

flatnix supports `x86_64-linux` and `aarch64-linux`, on NixOS and with Home
Manager. Options and defaults may change in minor releases
[until 1.0](releasing.md#11-version-numbers).

CI tests nixos-unstable and nixos-26.11. The VM tests run on x86_64. On aarch64
CI builds the packages and runs the checks that need no VM. It doesn't start
apps there.

Other NixOS releases are best effort. The
[binary cache](configuration.md#binary-cache) only has the revisions CI uses,
so Nix builds flatnix locally for them.

## Status values

- **VM-tested**: a test in `tests/vm` installs the nixpkgs package and checks it.
  The notes say whether it also starts the app.
- **known issue**: the app needs a setting or part of it doesn't work.
- **excluded**: flatnix leaves it unsandboxed by design.

An entry can also say **reported working** if a user said so in the linked
issue.

## Apps

| nixpkgs attribute | Flathub ID matched | status | evidence | notes |
|---|---|---|---|---|
| `chromium` | `org.chromium.Chromium` | VM-tested | `vm-zypak`, `vm-electron` | Runs for 20 s with a window. It keeps Chromium's own sandbox through zypak, and chrome://sandbox says "You are adequately sandboxed". Without Spawn it is [not wrapped by default](apps.md#chromium-and-electron-apps). |
| `element-desktop` | `im.riot.Riot` | VM-tested | `vm-zypak`, `vm-electron` | Runs with a window on Wayland, without X11. Its renderers run in zypak sub-sandboxes. |
| `signal-desktop` | `org.signal.Signal` | VM-tested | `vm-zypak`, `vm-electron` | Runs with a window. Signal turns Chromium's sandbox off for its main window, as on the host. flatnix's sandbox still applies. |
| `mqttx` | `com.emqx.MQTTX`, only with `apps.mqttx.appId` | VM-tested | `vm-zypak` | Set `apps.mqttx.appId = "com.emqx.MQTTX"`. Without it the app gets the strict profile, because its desktop file doesn't name the Flathub ID. Its Electron is older than 38, so the test passes `--ozone-platform=wayland`. |
| `firefox` | `org.mozilla.firefox` | VM-tested | `vm-userns`, `vm-compat` | Runs headless. Its content sandbox is checked with and without [`allowUserNamespaces`](apps.md#firefox-based-browsers). `programs.firefox.policies` needs [one more setting](faq.md#does-it-work-with-programsfirefox). |
| `steam` (`programs.steam.enable`) | `com.valvesoftware.Steam` | known issue | `vm-steam-fhs` | Needs [`apps.steam.spawn = "all"` and `apps.steam.x11 = "flatpak"`](apps.md#steam), and Spawn must be available. The test covers Steam's offline bootstrap. Login, games and Proton are not in CI. |
| `steam-run-free` | none (`org.flatnix.steam-run`) | VM-tested | `vm-fhs-env` | Runs offline in FHS mode, including a 32-bit program. `steam-run` is a built-in exclude, so the test wraps it with `extraPackagesToWrap`. |
| `gnome-text-editor` | `org.gnome.TextEditor` | VM-tested | `vm-basic` | The test checks the wrapper, profile, desktop entry, D-Bus service and bwrap command line. It doesn't start the app. |
| `swayimg` | none (`org.flatnix.swayimg`, strict profile) | VM-tested | `vm-basic` | The test checks the wrapper and bwrap command line and doesn't start the app. It has no network and no host files with the strict profile. |
| `zoom-us` | `us.zoom.Zoom` (alias table) | known issue | app matrix | Starts with the defaults and [keeps its X11](apps.md#apps-that-need-x11). In an app matrix run its window opened, but its web view helper (`ZoomWebviewHost`) crashed. The cause is not known. |
| `bitwarden-desktop` | `com.bitwarden.desktop` (alias table) | known issue | [`architecture.md`](architecture.md) §5.3 | flatnix drops the Flathub grants that install its browser integration. No VM test. |
| `hello` | none | excluded | `vm-basic` | A terminal program. It runs as installed. |

The VM tests have no real GPU and start these apps with `--disable-gpu`.
`vm-gpu` tests the GPU path with Mesa's software renderers.

`vm-sandbox` and `vm-sandbox-dbus-daemon` use a test app
(`tests/vm/testapp.nix`) with the ID and permissions of
`org.gnome.Calculator`, not the real calculator. `tests/probe/PARITY.md`
compares the sandboxes of four apps with their Flathub builds. It doesn't check
whether the apps work.

## Known issues by kind

- **Apps that need X11 but also declare Wayland** get no X11 in a Wayland session
  unless the build can tell that they need it. It can't for Java apps, Python
  apps with Tk, tigervnc's viewer, the Steam client and some apps that pick X11
  in their own code. Set
  [`apps.<name>.x11 = "flatpak"`](apps.md#apps-that-need-x11).
- **Electron apps before version 38** start on X11 unless told otherwise, so
  they have no display. Give them their variable or argument for Wayland, or
  set `apps.<name>.x11 = "flatpak"`.
- **Apps from `nix profile`, `nix run` or `nix-env`** and apps started by store
  path are [not sandboxed](configuration.md#packages-installed-through-other-options).
- **Bars, launchers, notification daemons and similar** are sandboxed unless
  they are built-in excludes. They may not work until you list them in
  `exclude`. The report and `flatnix doctor` name the ones flatnix detects. It
  [misses some](flatpak-comparison.md#desktop-components), such as those that
  use only one privileged Wayland protocol.
- **Apps already sandboxed by nixpak or a similar tool** can't start their own
  bubblewrap inside flatnix. Install the plain package or set
  `apps.<name>.enable = false`
  ([more](apps.md#apps-already-sandboxed-by-another-tool)).
- **Apps with a grant that leads out of the sandbox** lose that grant. Examples
  are writing autostart entries, GNOME Shell extensions, KDE's `org.kde.*`
  names and native-messaging manifests
  ([What a package can claim](flatpak-comparison.md#what-a-package-can-claim)).

## Excluded by default

`lib/data/excludes.json` lists the packages flatnix leaves unsandboxed,
each with a reason. The kinds:

| kind | examples | why |
|---|---|---|
| terminal emulators | `alacritty`, `foot`, `kitty`, `wezterm` | their children are your shells |
| editors and IDEs | `vscode`, `emacs`, `neovim`, `android-studio` | they need your toolchains and files |
| file managers | `nautilus`, `dolphin`, `caja` | they need the whole filesystem and start other apps |
| desktop shells and session components | `gnome-shell`, `cosmic-panel`, `dunst` | they are part of the session |
| application launchers | `fuzzel`, `bemenu`, `albert` | they start other apps |
| FHS launchers | `lutris`, `heroic`, `bottles`, `steam-run` | game launchers stay excluded until each has its own VM test. |
| system administration tools | `gparted`, `gnome-disk-utility` | they need host devices, polkit or the system bus |
| desktop services | `evolution-data-server`, `gcr` | they provide session D-Bus services to other apps |
| screen lockers, input methods, Nix and Flatpak tooling | `gtklock`, `fcitx5`, `flatpak` | system-wide integration |

`useBuiltinExcludes = false` turns [the list](configuration.md#built-in-excludes)
off. `extraPackagesToWrap` sandboxes one listed package anyway. `steam-run`
is on the list because it runs any program. Steam itself is sandboxed.
