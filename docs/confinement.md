# How confined are the apps?

What flatnix's sandbox lets Flathub's most installed apps reach: the
network, the home directory and the host's files, host sockets, devices,
bus names, and what the report says about each app. The figures cover
the 100 apps of the [app matrix](app-matrix.md), with the default
settings and with `strictness = "narrowed"`
([security-tradeoffs.md 4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed)).

The figures are static. They are read from the profiles that flatnix
generates for each app and from the report of a configuration with only
those apps. No app is started. A grant says what an app can reach, not
what it uses.

## Summary

Rounded; the tables at the end have the exact counts. "Measured" are the
apps that flatnix sandboxes by default and whose wrapper built: about 80 of
the 100.

- **Not every app is sandboxed.** 80 of the 100 were measured, all sandboxed.
  7 are left unsandboxed by flatnix's defaults: FHS launchers (Bottles, Heroic,
  Lutris), editors used as development tools (Visual Studio Code,
  VSCodium), a system tool (LACT), and one package the wrapper build
  passes through (Resources). Each reason is in
  [`lib/data/excludes.json`](../lib/data/excludes.json) or the build log.
  For the other 13 it is unknown: they were not measured, because they
  have no nixpkgs package (7), no window of their own (4), or a build
  that failed (2).
- **Most apps have the network.** About 85 % of the measured apps share
  the host's network, as under Flatpak. None runs in a private network
  namespace, because `apps.<name>.network` is off by default
  ([security-tradeoffs.md 6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)).
- **Two in five measured apps get the whole home directory or more.**
  32 of the 80 measured apps (40 %) get `home` or `host`, most of them
  writable. About 20 get the whole host, and the
  report marks each of them `CHECK: not meaningfully sandboxed`: through
  `/run/host/root` they reach the raw session bus and other sockets in the
  runtime directory
  ([security-tradeoffs.md 6.2](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root)).
- **A few apps lose their broad grants for an unconfirmed app ID.** 4
  measured apps match their Flathub entry through two of the package's
  signals but not the three that its broad grants need
  ([security-tradeoffs.md 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)):
  3 lose `host` (one of them read-only) and 3 `devices=all`, which
  becomes `dri`. Each gets a `CHECK` with the `apps.<name>.appId` line
  that gives them back.
- **`strictness = "narrowed"` removes these grants.** With it, no
  measured app keeps the whole host or `home`. About two in five measured
  apps get `xdg-documents` and `xdg-download` instead. Two of them, PDF
  Arranger and Gear Lever, are Python GTK apps, which show the
  FileChooser portal's client code through the GObject introspection
  typelibs they load. The figures do not say whether those apps still
  work as before. The app matrix's narrowed run only shows that an app
  starts and shows its window; an app that manages files in a fixed
  folder of the home directory loses that folder.
- **Few apps reach no files.** About 1 in 10 measured apps has no grant
  in the home directory and none of the host's (`host`, `host-os`,
  `host-etc`) beyond its own data in `~/.var/app`. Only a handful have
  neither the network nor the whole home directory (4 by default, 11 with
  `narrowed`).
- **X11.** About 1 in 8 measured apps keeps X11 on a Wayland session:
  apps that declare no Wayland support, and two whose programs need X11.
  Each gets a report `NOTE`, and all of them have the network too. The others get X11 only on a session without Wayland
  ([wayland-only.md 2](wayland-only.md#2-x11-policy)).
- **Sockets and devices.** About two thirds reach PulseAudio, about 1 in 6
  the PipeWire socket, about 1 in 8 the printing (CUPS) and smart-card
  (PC/SC) sockets, and 2 apps the SSH agent. About half get every
  device node (`devices=all`, as under Flatpak); most others get only the
  GPU (`dri`), 2 the GPU and input devices, and 1 no device.
- **Bus names.** About three quarters talk to a session bus name beyond
  their own app ID (notifications, the tray, screen savers, media
  players), and about a third to a system bus name. No app gets the raw
  session or system bus.
- **Host-escape grants.** Flathub declares one for about a quarter of the
  measured apps: most often `org.freedesktop.Flatpak`, which runs commands
  on the host, then folders where a written file starts a program outside
  the sandbox (desktop entries, shell start-up files, browsers'
  native-messaging hosts). flatnix does not apply them
  ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
- **The report.** About 55 % of the measured apps have at least one
  `CHECK` line (about 40 % with `narrowed`), and about 1 in 5 has neither
  a `CHECK` nor a `NOTE`.

## What is counted

Each sandboxed app is counted once, by the profile of its own group (the
group with its Flathub ID).

- **Network**: `shared=network`. "In a private namespace": the profile's
  `options.network` (`no-loopback`, `no-lan`).
- **Files**: the profile's filesystem grants after flatnix's filters, plus
  `extraBinds`, by kind: the whole host (`host`, `host-root`), the host's
  system directories (`host-os`, `host-etc`), the whole home directory
  (`home`), part of it (`xdg-*` other than `xdg-run`, `~/...`), the
  runtime directory (`xdg-run/...`) and other paths (`/media`, `/tmp`,
  ...). Hidden paths (`!path`) are not grants. A grant without `:ro` is
  writable. The app's own data directory `~/.var/app/<id>`, which every
  app gets, is not counted; an explicit grant of it in the app's Flathub
  entry is. Absolute paths of home directories (`/home`, `/var/home`,
  `/home/<user>`) count as the whole home directory, paths below them as
  part of it.
- **Conditional grants** (`if:<perm>:<condition>`) are evaluated as the
  launcher evaluates them on a Wayland session: `has-input-device`,
  `has-usb-device` and `has-wayland` are true, `false` is false, and a
  grant that depends on `has-usb-portal` is counted as granted.
- **Sockets**: `pulseaudio`, `ssh-auth`, `gpg-agent`, `cups`, `pcsc`,
  `session-bus` and `system-bus` as the profile grants them, and PipeWire
  when an `xdg-run/pipewire-0` grant is there. `x11` counts an app that
  gets X11 on a Wayland session too. An app with `fallback-x11` gets X11
  only without Wayland, also when it lists `x11` as well, as in Flatpak.
- **Devices**: the profile's `devices`.
- **Bus names**: names the app may talk to or own beyond its own app ID
  and the names below it, which the D-Bus proxy lets every app own. `see`
  is not counted. The portals are reachable for every app and not listed.
- **Host-escape grants withheld**: grants of the app's Flathub entry that
  flatnix does not apply (`escapeGrantsDropped` in the manifest).
- **Report**: the `CHECK` and `NOTE` lines of the app's row in the report
  of a configuration that has only the measured apps, as `report.txt`
  prints them. The tables group the lines by their words before the first
  colon.

## Limits

- **Grants, not use.** An app with the network may never use it, and an
  app with `home` may open only the files the user picks. The figures
  cannot tell these apart. What an app reaches through the portals (files
  the user picks, the camera after a prompt) is not counted either.
- **"Part of the home directory" is not always small.** It holds narrow
  grants such as `xdg-download` next to wide ones: a writable
  `~/.var/app` reaches every other Flatpak-style app's data, and
  `xdg-config` or `xdg-data` reach other programs' settings and data.
  The per-app tables list each grant. The figures were generated before
  flatnix began to drop Flathub's writable grants of other apps' data
  (`~/.var/app`), so the tables still list those.
- **Not every name is a risk.** Talking to the notification service or
  the tray is routine. The bus figures count names, not what the services
  behind them allow.
- **Flathub's permissions, applied as Flatpak applies them.** flatnix
  takes the permissions from its snapshot of the Flathub database and
  changes them only where its documented filters and policies do: the
  host-escape grants, the X11 policy, the strict profile for unknown
  apps, the broad grants of apps whose ID is not confirmed and, when set,
  `narrowed`. Most figures therefore describe
  Flathub's declarations. Another snapshot or another nixpkgs gives other
  figures, which is why the generated part names both.
- **One configuration.** The figures are those of the app matrix's
  configuration: the flatnix module with its defaults, and Spawn wired. A
  configuration with `apps.<name>` settings gets other profiles.
- **Percentages are of the measured apps.** The 7 apps left unsandboxed
  have no sandbox at all under the defaults, and the 13 not measured are
  not in the totals.
- **flatnix's own code.** The profiles and the report come from the same
  code that builds the wrappers, so a mistake there would be repeated
  here. The app matrix's sandbox checks look at running apps from outside
  and are a separate test ([app-matrix.md 6](app-matrix.md#6-per-app-checks)).
  No one outside the project has reviewed these figures.

## Computing them again

```sh
just confinement                                   # all apps, rewrites the tables below
scripts/app-matrix confinement --apps org.gnome.Loupe --out /tmp/c   # a few apps, no doc change
```

`scripts/app-matrix confinement` evaluates the apps of
`tests/apps/apps.json`, builds each wrapper under both settings, builds
`appMatrix.reportFor` and `appMatrixNarrowed.reportFor` over the apps that
were sandboxed ([app-matrix.md 3.1](app-matrix.md#31-the-vm-image-testsappsvmnix)),
and counts. It writes `confinement.json` (every app's figures) and
`confinement.md` to `--out`; `--doc` replaces the part of this file between
the markers below. It needs no VM and no KVM, but it realises every
app's closure, tens of GiB, and compiles the few apps that the binary
cache does not have. The unit tests are `ConfinementTest` and
`ConfinementCommandTest` in `tests/apps/test_appmatrix.py`.

## Results

<!-- confinement:begin (generated by scripts/app-matrix confinement) -->

Generated from flatnix `ea0e6bf480fd`, nixpkgs `a349d4b3ce42` and the Flathub database of 2026-12-21, over the 100 apps of `tests/apps/popular.json`.

### Which apps were measured

| | `flathub` | `narrowed` |
|---|---|---|
| sandboxed by flatnix, measured | 80 | 80 |
| left unsandboxed by flatnix's defaults | 7 | 7 |
| not measured (no nixpkgs package, no window, did not build) | 13 | 13 |

### Totals over the sandboxed apps

| | `strictness = "flathub"` | `strictness = "narrowed"` |
|---|---|---|
| network | 69 (86 %) | 69 (86 %) |
| network, in a private namespace (`options.network`) | 0 (0 %) | 0 (0 %) |
| the whole home directory or more (`home`, `host`) | 32 (40 %) | 0 (0 %) |
| ... writable | 28 (35 %) | 0 (0 %) |
| the whole host (`host`, `host-root`) | 22 (28 %) | 0 (0 %) |
| the host's system directories (`host-os`, `host-etc`) | 4 (5 %) | 4 (5 %) |
| the whole home directory (`home`) | 10 (12 %) | 0 (0 %) |
| part of the home directory (`xdg-download`, `~/Games`, ...) | 55 (69 %) | 71 (89 %) |
| the runtime directory (`xdg-run/...`) | 44 (55 %) | 44 (55 %) |
| other host paths (`/media`, `/mnt`, ...) | 26 (32 %) | 26 (32 %) |
| no files of the home or the host (`host*`, `home`, `xdg-*`, `~/...`) | 9 (11 %) | 9 (11 %) |
| no network and not the whole home | 4 (5 %) | 11 (14 %) |
| X11, also on a Wayland session (`x11`) | 10 (12 %) | 10 (12 %) |
| X11 only without Wayland (`fallback-x11`) | 70 (88 %) | 70 (88 %) |
| socket `pulseaudio` | 52 (65 %) | 52 (65 %) |
| PipeWire (`xdg-run/pipewire-0`) | 14 (18 %) | 14 (18 %) |
| socket `ssh-auth` | 2 (2 %) | 2 (2 %) |
| socket `gpg-agent` | 0 (0 %) | 0 (0 %) |
| socket `cups` | 10 (12 %) | 10 (12 %) |
| socket `pcsc` | 10 (12 %) | 10 (12 %) |
| the raw session bus as a socket grant (`session-bus`; `host` reaches it through `/run/host/root` anyway) | 0 (0 %) | 0 (0 %) |
| the raw system bus as a socket grant (`system-bus`; `host` reaches it through `/run/host/root` anyway) | 0 (0 %) | 0 (0 %) |
| device `all` | 39 (49 %) | 39 (49 %) |
| device `dri` | 40 (50 %) | 40 (50 %) |
| device `input` | 2 (2 %) | 2 (2 %) |
| device `kvm` | 0 (0 %) | 0 (0 %) |
| device `shm` | 1 (1 %) | 1 (1 %) |
| device `usb` | 0 (0 %) | 0 (0 %) |
| no device | 1 (1 %) | 1 (1 %) |
| session bus: talks to names beyond its own ID | 62 (78 %) | 62 (78 %) |
| session bus: owns names beyond its own ID | 22 (28 %) | 22 (28 %) |
| system bus: talks to names | 28 (35 %) | 28 (35 %) |
| system bus: owns names | 0 (0 %) | 0 (0 %) |
| host-escape grants of Flathub withheld | 20 (25 %) | 20 (25 %) |
| broad grants narrowed to the FileChooser portal | 0 (0 %) | 32 (40 %) |
| report: at least one CHECK | 44 (55 %) | 31 (39 %) |
| report: at least one NOTE | 51 (64 %) | 55 (69 %) |
| report: neither | 18 (22 %) | 18 (22 %) |
| report: "not meaningfully sandboxed" | 22 (28 %) | 0 (0 %) |

### Report CHECK lines, by kind (apps with at least one)

| | `strictness = "flathub"` | `strictness = "narrowed"` |
|---|---|---|
| not meaningfully sandboxed | 22 | 0 |
| host-escape grants not applied | 20 | 20 |
| links a package, whose session D-Bus services its profile hides | 9 | 9 |
| app ID <name> not confirmed | 4 | 4 |
| X11 removed | 3 | 3 |
| FHS mode | 3 | 3 |
| FHS multi-arch root | 2 | 2 |
| the package declares the app ID <name> but runs as <name> | 1 | 1 |
| Chromium/Electron app | 1 | 1 |

### Report NOTE lines, by kind (apps with at least one)

| | `strictness = "flathub"` | `strictness = "narrowed"` |
|---|---|---|
| X11 withheld, but network + home access | 17 | 0 |
| x11 -> fallback-x11 | 13 | 13 |
| Chromium's own sandbox kept through zypak | 13 | 13 |
| X11 + network | 10 | 10 |
| write access to your home | 9 | 0 |
| X11 app | 8 | 8 |
| Gecko app | 5 | 5 |
| the multiarch seccomp filter is on | 3 | 3 |
| X11 kept | 2 | 2 |
| its Chromium asks for the tray name <name>-<pid>-<n>, which the profile does not | 2 | 2 |
| may own its own ID <name> | 2 | 2 |
| binary app | 1 | 0 |
| end-of-life on Flathub | 1 | 1 |
| Flathub renamed <name> to <name> | 1 | 1 |
| tray names kept from the dropped wildcards | 1 | 1 |
| Flathub moved <name> to <name> | 1 | 1 |
| broad Flathub filesystem grant | 1 | 0 |
| narrowed | 0 | 32 |

### Host-escape grants withheld, by name (apps)

| name | apps |
|---|---|
| `org.freedesktop.Flatpak=talk` | 8 |
| `~/.local/share/applications:create` | 3 |
| `~/.steam` | 3 |
| `~/.local/share/Steam` | 2 |
| `~/.gnupg` | 2 |
| `xdg-data/flatpak` | 1 |
| `~/.local/share/gnome-shell/extensions` | 1 |
| `org.gnome.Shell.Extensions=talk` | 1 |
| `~/.zshrc` | 1 |
| `~/.bashrc` | 1 |
| `~/.kshrc` | 1 |
| `~/.config/fish/fish_variables` | 1 |
| `org.gnome.Shell.Screenshot=talk` | 1 |
| `org.kde.kwin.Screenshot=talk` | 1 |
| `xdg-config/BraveSoftware/Brave-Browser/NativeMessagingHosts` | 1 |
| `xdg-config/microsoft-edge/NativeMessagingHosts` | 1 |
| `xdg-config/chromium/NativeMessagingHosts` | 1 |
| `~/.var/app/com.microsoft.Edge/config/microsoft-edge/NativeMessagingHosts` | 1 |
| `~/.var/app/org.chromium.Chromium/config/chromium/NativeMessagingHosts` | 1 |
| `xdg-config/vivaldi/NativeMessagingHosts` | 1 |
| `~/.mozilla` | 1 |
| `~/.var/app/com.vivaldi.Vivaldi/config/vivaldi/NativeMessagingHosts` | 1 |
| `xdg-config/BraveSoftware/Brave-Origin/NativeMessagingHosts` | 1 |
| `xdg-config/google-chrome/NativeMessagingHosts` | 1 |
| `~/.var/app/com.google.Chrome/config/google-chrome/NativeMessagingHosts` | 1 |
| `org.kde.*=own` | 1 |
| `xdg-config/gtk-3.0` | 1 |

### Per app, `strictness = "flathub"`

| app | network | home and host files | sockets | devices | bus names beyond its ID | CHECK | NOTE |
|---|---|---|---|---|---|---|---|
| Firefox | yes | `xdg-config/gtk-3.0:ro` `xdg-download` `/run/.heim_org.h5l.kcm-socket` `/run/udev:ro` | `fallback-x11` `pulseaudio` `cups` `pcsc` | `all` | 5 | - | 1 |
| Google Chrome | yes | `host-etc` `xdg-documents` `xdg-download` `xdg-music` `xdg-pictures` `xdg-videos` `~/.config/dconf:ro` `~/.config/kioslaverc` `/run/.heim_org.h5l.kcm-socket` | `fallback-x11` `pulseaudio` `pipewire` `cups` `pcsc` | `all` | 11 | - | 2 |
| Brave | yes | `host-etc` `xdg-desktop` `xdg-download` `~/.config/dconf:ro` `~/.config/kioslaverc` `~/.local/share/icons` `/run/.heim_org.h5l.kcm-socket` `/tmp` | `fallback-x11` `pulseaudio` `pipewire` `cups` `pcsc` | `all` | 18 | 1 | 2 |
| Discord | yes | - | `fallback-x11` `pulseaudio` `pipewire` `pcsc` | `all` | 5 | - | 3 |
| Bazaar | yes | `~/.var/app` `/var/lib/flatpak` `/var/tmp` | `fallback-x11` | `dri` | 2 | 2 | - |
| Spotify | yes | `xdg-music:ro` `xdg-pictures:ro` | `fallback-x11` `pulseaudio` `pipewire` | `dri` | 4 | - | - |
| VLC | yes | `host` `xdg-config/kdeglobals:ro` | `x11` `pulseaudio` | `all` | 11 | 1 | 2 |
| Steam | yes | `xdg-config/MangoHud:ro` `xdg-music:ro` `xdg-pictures:ro` `/media` `/mnt` `/run/media` `/run/udev:ro` | `fallback-x11` `pulseaudio` `pipewire` | `all` | 8 | 3 | - |
| OBS Studio | yes | `host` | `fallback-x11` `pulseaudio` `pipewire` | `all` | 3 | 3 | 1 |
| Telegram | yes | - | `fallback-x11` `pulseaudio` | `all` | 9 | - | - |
| ONLYOFFICE Desktop Editors | yes | `~/.local/share/gtk-3.0` `/tmp` | `x11` `pulseaudio` | `dri` | 1 | 1 | 3 |
| Gear Lever | yes | `host` `/tmp` | `fallback-x11` | `dri` | - | 2 | 1 |
| LocalSend | yes | `xdg-download` | `fallback-x11` | `dri` | 3 | - | - |
| Extension Manager | yes | - | `fallback-x11` | `dri` | 1 | 1 | - |
| KiCad | yes | `home` `/media` `/run/media` | `x11` | `dri` | 1 | 1 | 4 |
| Minder | no | `home` | `fallback-x11` | `dri` | - | - | 3 |
| Prism Launcher | yes | `xdg-config/kdeglobals:ro` `xdg-download:ro` `~/.ftba:ro` `/sys/kernel/mm/hugepages:ro` `/sys/kernel/mm/transparent_hugepage:ro` | `fallback-x11` `pulseaudio` | `all` | 3 | - | 1 |
| LibreOffice | yes | `host` `xdg-config/fontconfig:ro` `xdg-config/gtk-3.0:ro` | `fallback-x11` `pulseaudio` `cups` | `dri` | 2 | 1 | 2 |
| PPSSPP | yes | `host:ro` | `x11` `pulseaudio` | `all` | 1 | 1 | 2 |
| Obsidian | yes | `home` `~/.local/share/fonts:ro` `/media` `/mnt` `/run/media` | `fallback-x11` `pulseaudio` `ssh-auth` | `dri` | 4 | - | 3 |
| qBittorrent | yes | `host` `xdg-config/kdeglobals:ro` | `fallback-x11` | `dri` | 10 | 1 | 1 |
| ProtonUp-Qt | yes | `xdg-config/kdeglobals:ro` `~/.config/heroic` `~/.config/lutris` `~/.config/steamtinkerlaunch` `~/.local/share/lutris/pga.db:ro` `~/.local/share/lutris/runners` `~/.local/share/lutris/runtime/dxvk` `~/.local/share/lutris/runtime/vkd3d` `~/.var/app/com.heroicgameslauncher.hgl/config/heroic/GamesConfig` `~/.var/app/com.heroicgameslauncher.hgl/config/heroic/gog_store` `~/.var/app/com.heroicgameslauncher.hgl/config/heroic/sideload_apps` `~/.var/app/com.heroicgameslauncher.hgl/config/heroic/store_cache` `~/.var/app/com.heroicgameslauncher.hgl/config/heroic/tools` `~/.var/app/com.heroicgameslauncher.hgl/config/legendary` `~/.var/app/com.usebottles.bottles/data/bottles/runners` `~/.var/app/com.valvesoftware.Steam/data/Steam` `~/.var/app/net.lutris.Lutris/config/lutris:ro` `~/.var/app/net.lutris.Lutris/data/lutris/pga.db:ro` `~/.var/app/net.lutris.Lutris/data/lutris/runners` `~/.var/app/net.lutris.Lutris/data/lutris/runtime/dxvk` `~/.var/app/net.lutris.Lutris/data/lutris/runtime/vkd3d` `~/snap/steam` `~/stl` | `fallback-x11` | `dri` | 3 | 3 | - |
| GNU Image Manipulation Program | yes | `host` `xdg-config/GIMP` `xdg-config/gtk-3.0:ro` `/tmp` | `fallback-x11` | `all` | 3 | 2 | 1 |
| RetroArch | yes | `xdg-config/kdeglobals:ro` `/run/udev:ro` | `fallback-x11` `pulseaudio` `pipewire` | `dri` | 6 | 2 | 1 |
| LibreWolf | yes | `xdg-config/gtk-3.0:ro` `xdg-download` | `fallback-x11` `pulseaudio` `cups` `pcsc` | `dri` | 7 | - | 1 |
| Mission Center | yes | `xdg-data/flatpak/app:ro` `xdg-data/flatpak/exports/share:ro` `/snap:ro` `/var/lib/flatpak/app:ro` `/var/lib/flatpak/exports/share:ro` `/var/lib/snapd:ro` | `fallback-x11` | `all` `shm` | 3 | 1 | - |
| Dolphin Emulator | yes | `host:ro` `xdg-config/kdeglobals:ro` | `x11` `pulseaudio` | `all` | 6 | 2 | 2 |
| ProtonPlus | yes | `host` `~/.var/app/com.heroicgameslauncher.hgl/config/heroic` `~/.var/app/com.usebottles.bottles/data/bottles` `~/.var/app/com.valvesoftware.Steam/data/Steam` `~/.var/app/io.github.Faugus.faugus-launcher/config/faugus-launcher` `~/.var/app/io.github.Faugus.faugus-launcher/data/faugus-launcher` `~/.var/app/io.github.fastrizwaan.WineZGUI/data/winezgui` `~/.var/app/net.lutris.Lutris/config/lutris` `~/.var/app/net.lutris.Lutris/data/lutris` | `fallback-x11` | `dri` `input` | 1 | 2 | 1 |
| Proton VPN | yes | `~/.cert` `~/.cert/nm-openvpn` `/var/log/journal:ro` | `fallback-x11` | `all` | 5 | - | - |
| Chromium Web Browser | yes | `home` `/run/.heim_org.h5l.kcm-socket` | `fallback-x11` `pulseaudio` `cups` | `all` | 12 | - | 4 |
| Bitwarden Password Manager | yes | `xdg-download` `~/.var/app/org.mozilla.firefox/.mozilla` | `fallback-x11` | `all` | 8 | 1 | 3 |
| Protontricks | yes | `xdg-desktop` `xdg-documents` `xdg-download` `xdg-music` `xdg-pictures` `xdg-videos` `~/.snap/data/steam` `~/.var/app/com.valvesoftware.Steam` `~/snap/steam` | `fallback-x11` `pulseaudio` | `all` | 2 | 2 | 1 |
| Stremio | yes | `xdg-config/mpv:ro` `xdg-download` | `fallback-x11` `pulseaudio` `pipewire` | `all` | 2 | - | - |
| Kdenlive | yes | `host` `xdg-config/kdeglobals:ro` | `fallback-x11` `pulseaudio` `pipewire` | `all` | 4 | 5 | 1 |
| FreeTube | yes | - | `fallback-x11` `pulseaudio` | `dri` | 6 | - | 1 |
| melonDS | yes | `home` `xdg-config/kdeglobals:ro` | `fallback-x11` `pulseaudio` | `all` | 3 | - | 2 |
| Whatsie | yes | `xdg-config/kdeglobals:ro` `xdg-desktop` `xdg-documents` `xdg-download` `xdg-music` `xdg-pictures` `xdg-videos` | `fallback-x11` `pulseaudio` | `all` | 9 | - | - |
| Fedora Media Writer | yes | `host` `xdg-config/kdeglobals:ro` | `fallback-x11` | `all` | 5 | 1 | 1 |
| RustDesk | yes | `home` | `x11` `pulseaudio` | `dri` | - | - | 3 |
| Vesktop | yes | `xdg-download` `xdg-pictures:ro` `xdg-videos:ro` | `fallback-x11` `pulseaudio` `pipewire` | `all` | 2 | 1 | 1 |
| xemu | yes | `host:ro` | `fallback-x11` `pulseaudio` | `all` | - | 1 | 1 |
| Epic Games Launcher | yes | `xdg-data/umu` | `fallback-x11` `pulseaudio` | `dri` `input` | 1 | 2 | 1 |
| Krita | yes | `host` | `x11` `pulseaudio` | `dri` | 2 | 3 | 2 |
| Thunderbird | yes | `xdg-download` `/run/.heim_org.h5l.kcm-socket` | `fallback-x11` `pulseaudio` `cups` `pcsc` | `all` | 3 | 1 | 1 |
| Tor Browser Launcher | yes | `xdg-config/kdeglobals:ro` | `fallback-x11` `pulseaudio` | `dri` | 4 | - | 1 |
| PeaZip | no | `host` `xdg-config/kdeglobals:ro` | `fallback-x11` | `dri` | 5 | 1 | 1 |
| FreeCAD | yes | `host` `xdg-config/kdeglobals:ro` `/run/spnav.sock:ro` | `x11` | `dri` | 3 | 2 | 2 |
| Moonlight | yes | `xdg-config/kdeglobals:ro` | `fallback-x11` `pulseaudio` | `all` | 4 | - | - |
| Microsoft Edge | yes | `host-etc` `xdg-documents` `xdg-download` `xdg-music` `xdg-pictures` `xdg-videos` `~/.config/dconf:ro` `~/.config/kioslaverc` `~/.local/share/icons` `/run/.heim_org.h5l.kcm-socket` | `fallback-x11` `pulseaudio` `pipewire` `cups` `pcsc` | `all` | 14 | 1 | 2 |
| Easy Effects | no | `xdg-config/kdeglobals:ro` | `fallback-x11` `pipewire` | `dri` | 4 | 2 | - |
| OrcaSlicer | yes | `home` `~/.var/app/io.github.softfever.OrcaSlicer:ro` `/media` `/mnt` `/run/media` `/run/spnav.sock:ro` | `fallback-x11` | `all` | 1 | - | 2 |
| KeePassXC | yes | `host` `xdg-config/kdeglobals:ro` `/tmp` | `fallback-x11` `ssh-auth` `pcsc` | `all` | 12 | 1 | 2 |
| Blender | yes | `host` `/run/spnav.sock:ro` | `fallback-x11` `pulseaudio` | `dri` | - | 1 | 1 |
| ScummVM | yes | `home` | `fallback-x11` `pulseaudio` | `all` | 1 | - | 3 |
| ZapZap | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` `xdg-pictures` | `fallback-x11` `pulseaudio` | `all` | 5 | - | - |
| PrimeHack | yes | `xdg-config/kdeglobals:ro` | `x11` `pulseaudio` | `dri` | 4 | 2 | 2 |
| Disk Usage Analyzer | no | `host` `~/.var/app` | `fallback-x11` | `dri` | 2 | 1 | - |
| Image Viewer | no | `host` | `fallback-x11` | `dri` | 1 | 1 | - |
| Video Downloader | yes | `xdg-download/VideoDownloader` | `fallback-x11` | `dri` | - | - | - |
| Signal Desktop | yes | - | `fallback-x11` `pulseaudio` | `all` | 12 | - | 1 |
| Vinegar | yes | `xdg-documents` `xdg-pictures` | `fallback-x11` `pulseaudio` | `all` | - | - | 1 |
| HandBrake | no | `host` | `fallback-x11` `pulseaudio` | `all` | 3 | 1 | - |
| Zoom | yes | `xdg-documents/Zoom` | `fallback-x11` `pulseaudio` | `all` | 6 | 2 | 3 |
| Camera | no | `xdg-pictures/Camera` `xdg-videos/Camera` | `fallback-x11` `pulseaudio` | `dri` | - | - | - |
| Calculator | yes | - | `fallback-x11` | `dri` | - | - | - |
| Thunderbird ESR | yes | `xdg-download` `/run/.heim_org.h5l.kcm-socket` | `fallback-x11` `pulseaudio` `cups` `pcsc` | `all` | 4 | 1 | 1 |
| Jellyfin Desktop | yes | `xdg-config/kdeglobals:ro` | `fallback-x11` `pulseaudio` | `dri` | 5 | - | - |
| Impression | yes | - | `fallback-x11` | `dri` | 1 | - | - |
| Pinta | yes | `xdg-desktop` `xdg-documents` `xdg-download` `xdg-pictures` `xdg-public-share` `xdg-templates` `/run/media` | `fallback-x11` | `dri` | 1 | - | - |
| Minecraft Bedrock Launcher | yes | `xdg-config/kdeglobals:ro` | `fallback-x11` `pulseaudio` | `all` | 3 | - | - |
| Document Viewer | no | `home:ro` `/media:ro` `/run/media:ro` | `fallback-x11` `pulseaudio` | `dri` | 1 | 1 | 1 |
| Video Player | no | - | `fallback-x11` `pulseaudio` | `dri` | - | - | - |
| PCSX2 | yes | `xdg-config/kdeglobals:ro` | `fallback-x11` `pulseaudio` | `all` | 4 | - | - |
| Audacity | yes | `home` `xdg-config/kdeglobals:ro` | `x11` `pulseaudio` `pipewire` | `dri` | 3 | - | 3 |
| Warehouse | no | `host-etc` `~/.local/share/flatpak:ro` `~/.var/app` `/var/lib/flatpak:ro` | `fallback-x11` | `dri` | - | 2 | - |
| Inkscape | yes | `host` | `fallback-x11` | `dri` | 1 | 2 | 2 |
| Shortwave | yes | `xdg-music` | `fallback-x11` `pulseaudio` | `dri` | 1 | - | - |
| Rufin | yes | - | `fallback-x11` `pulseaudio` | `dri` | 2 | - | 1 |
| PDF Arranger | no | `host` | `fallback-x11` | - | - | 1 | - |
| Ungoogled Chromium | yes | `xdg-desktop` `xdg-download` `~/.config/dconf:ro` `~/.config/kioslaverc` `~/.local/share/icons` `/run/.heim_org.h5l.kcm-socket` `/tmp` | `fallback-x11` `pulseaudio` `pipewire` `cups` `pcsc` | `all` | 18 | 1 | 2 |

Not measured or not sandboxed:

- Sober (`org.vinegarhq.Sober`): not measured: not-in-nixpkgs: no nixpkgs package (proprietary, distributed only on Flathub)
- Bottles (`com.usebottles.bottles`): not sandboxed: builtin exclude: FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- Heroic (`com.heroicgameslauncher.hgl`): not sandboxed: builtin exclude: FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- Flatseal (`com.github.tchx84.Flatseal`): not measured: not-in-nixpkgs: no nixpkgs package (a Flatpak permission editor)
- Visual Studio Code (`com.visualstudio.code`): not sandboxed: builtin exclude: editor/IDE used as a CLI or development tool: needs host toolchains and files
- Lutris (`net.lutris.Lutris`): not sandboxed: builtin exclude: FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- Zen (`app.zen_browser.zen`): not measured: not-in-nixpkgs: no nixpkgs package (packaged in third-party flakes only)
- Bambu Studio (`com.bambulab.BambuStudio`): not measured: did not build (bambu-studio-02.08.00.50)
- Fcitx 5 (`org.fcitx.Fcitx5`): not measured: no-window: an input method daemon (nixpkgs fcitx5): it opens no window of its own
- chiaki-ng (`io.github.streetpea.Chiaki4deck`): not measured: did not build (chiaki-ng-1.10.1)
- Supermodel (`com.supermodel3.Supermodel`): not measured: no-window: a command-line arcade emulator (nixpkgs supermodel): it opens a window only for a ROM set given as an argument
- Wine (`org.winehq.Wine`): not measured: no-window: a compatibility layer (nixpkgs wine): `wine` alone opens no window; a console application on Flathub
- Resources (`net.nokyan.Resources`): not sandboxed: the wrapper build passed it through
- Fightcade (`com.fightcade.Fightcade`): not measured: not-in-nixpkgs: no nixpkgs package
- Sunshine (`dev.lizardbyte.app.Sunshine`): not measured: no-window: a game streaming server (nixpkgs sunshine) configured through a web interface: it opens no window
- VSCodium (`com.vscodium.codium`): not sandboxed: builtin exclude: editor/IDE used as a CLI or development tool: needs host toolchains and files
- PortProton (`ru.linux_gaming.PortProton`): not measured: not-in-nixpkgs: no nixpkgs package
- Hidamari (`io.github.jeffshee.Hidamari`): not measured: not-in-nixpkgs: no nixpkgs package
- Minecraft Launcher (`com.mojang.Minecraft`): not measured: not-in-nixpkgs: the nixpkgs launcher was removed (minecraft throws); Prism Launcher is tested instead under its own ID
- LACT (`io.github.ilya_zlobintsev.LACT`): not sandboxed: builtin exclude: system administration tool: needs host devices, polkit or the system bus

### Per app, `strictness = "narrowed"`: the apps that differ from the table above

| app | network | home and host files | sockets | devices | bus names beyond its ID | CHECK | NOTE |
|---|---|---|---|---|---|---|---|
| VLC | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` | `x11` `pulseaudio` | `all` | 11 | - | 3 |
| OBS Studio | yes | `xdg-documents` `xdg-download` | `fallback-x11` `pulseaudio` `pipewire` | `all` | 3 | 2 | 1 |
| Gear Lever | yes | `xdg-documents` `xdg-download` `/tmp` | `fallback-x11` | `dri` | - | 1 | 1 |
| KiCad | yes | `xdg-documents` `xdg-download` `/media` `/run/media` | `x11` | `dri` | 1 | 1 | 4 |
| Minder | no | `xdg-documents` `xdg-download` | `fallback-x11` | `dri` | - | - | 3 |
| LibreOffice | yes | `xdg-config/fontconfig:ro` `xdg-config/gtk-3.0:ro` `xdg-documents` `xdg-download` | `fallback-x11` `pulseaudio` `cups` | `dri` | 2 | - | 1 |
| PPSSPP | yes | `xdg-documents:ro` `xdg-download:ro` | `x11` `pulseaudio` | `all` | 1 | - | 3 |
| Obsidian | yes | `xdg-documents` `xdg-download` `~/.local/share/fonts:ro` `/media` `/mnt` `/run/media` | `fallback-x11` `pulseaudio` `ssh-auth` | `dri` | 4 | - | 2 |
| qBittorrent | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` | `fallback-x11` | `dri` | 10 | - | 1 |
| GNU Image Manipulation Program | yes | `xdg-config/GIMP` `xdg-config/gtk-3.0:ro` `xdg-documents` `xdg-download` `/tmp` | `fallback-x11` | `all` | 3 | 1 | 1 |
| Dolphin Emulator | yes | `xdg-config/kdeglobals:ro` `xdg-documents:ro` `xdg-download:ro` | `x11` `pulseaudio` | `all` | 6 | 1 | 3 |
| ProtonPlus | yes | `xdg-documents` `xdg-download` `~/.var/app/com.heroicgameslauncher.hgl/config/heroic` `~/.var/app/com.usebottles.bottles/data/bottles` `~/.var/app/com.valvesoftware.Steam/data/Steam` `~/.var/app/io.github.Faugus.faugus-launcher/config/faugus-launcher` `~/.var/app/io.github.Faugus.faugus-launcher/data/faugus-launcher` `~/.var/app/io.github.fastrizwaan.WineZGUI/data/winezgui` `~/.var/app/net.lutris.Lutris/config/lutris` `~/.var/app/net.lutris.Lutris/data/lutris` | `fallback-x11` | `dri` `input` | 1 | 1 | 1 |
| Chromium Web Browser | yes | `xdg-documents` `xdg-download` `/run/.heim_org.h5l.kcm-socket` | `fallback-x11` `pulseaudio` `cups` | `all` | 12 | - | 3 |
| Kdenlive | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` | `fallback-x11` `pulseaudio` `pipewire` | `all` | 4 | 4 | 1 |
| melonDS | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` | `fallback-x11` `pulseaudio` | `all` | 3 | - | 1 |
| Fedora Media Writer | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` | `fallback-x11` | `all` | 5 | - | 1 |
| RustDesk | yes | `xdg-documents` `xdg-download` | `x11` `pulseaudio` | `dri` | - | - | 3 |
| xemu | yes | `xdg-documents:ro` `xdg-download:ro` | `fallback-x11` `pulseaudio` | `all` | - | - | 1 |
| Krita | yes | `xdg-documents` `xdg-download` | `x11` `pulseaudio` | `dri` | 2 | 2 | 3 |
| PeaZip | no | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` | `fallback-x11` | `dri` | 5 | - | 2 |
| FreeCAD | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` `/run/spnav.sock:ro` | `x11` | `dri` | 3 | 1 | 3 |
| OrcaSlicer | yes | `xdg-documents` `xdg-download` `~/.var/app/io.github.softfever.OrcaSlicer:ro` `/media` `/mnt` `/run/media` `/run/spnav.sock:ro` | `fallback-x11` | `all` | 1 | - | 1 |
| KeePassXC | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` `/tmp` | `fallback-x11` `ssh-auth` `pcsc` | `all` | 12 | - | 2 |
| Blender | yes | `xdg-documents` `xdg-download` `/run/spnav.sock:ro` | `fallback-x11` `pulseaudio` | `dri` | - | - | 1 |
| ScummVM | yes | `xdg-documents` `xdg-download` | `fallback-x11` `pulseaudio` | `all` | 1 | - | 2 |
| Disk Usage Analyzer | no | `xdg-documents` `xdg-download` `~/.var/app` | `fallback-x11` | `dri` | 2 | - | 1 |
| Image Viewer | no | `xdg-documents` `xdg-download` | `fallback-x11` | `dri` | 1 | - | 1 |
| HandBrake | no | `xdg-documents` `xdg-download` | `fallback-x11` `pulseaudio` | `all` | 3 | - | 1 |
| Document Viewer | no | `xdg-documents:ro` `xdg-download:ro` `/media:ro` `/run/media:ro` | `fallback-x11` `pulseaudio` | `dri` | 1 | 1 | 1 |
| Audacity | yes | `xdg-config/kdeglobals:ro` `xdg-documents` `xdg-download` | `x11` `pulseaudio` `pipewire` | `dri` | 3 | - | 3 |
| Inkscape | yes | `xdg-documents` `xdg-download` | `fallback-x11` | `dri` | 1 | 1 | 2 |
| PDF Arranger | no | `xdg-documents` `xdg-download` | `fallback-x11` | - | - | - | 1 |

<!-- confinement:end -->
