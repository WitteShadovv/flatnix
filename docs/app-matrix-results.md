# App matrix: results

This page records which of Flathub's most popular apps started under flatnix
in one full run, and why the others failed. For a short list in plain words
with the current verdicts, see [`tested-apps.md`](tested-apps.md).

PASS and WARN mean that the app showed a window that is not blank and stayed up
for 10 s. The sandbox checks also held ([What a PASS
means](app-matrix.md#2-what-a-pass-means)). The test runs in a headless sway
session in a VM. It does not check that the app's features work.

The run of the app matrix ([`app-matrix.md`](app-matrix.md)) covered
Flathub's 100 most installed apps on 2026-12-18, on GitHub Actions:
<https://github.com/WitteShadovv/flatnix/actions/runs/50369698157>. It used:

- flatnix `8d0ba0c4ec84`, the feature branch of the matrix merged with
  `development`
- nixpkgs `a349d4b3ce42`, the flake lock
- the Flathub database of 2026-12-14

The weekly workflow keeps newer results in its `app-matrix-results`
artifact.

The tables below show the run as it was recorded. [The failures](#the-failures)
says what has changed since. These verdicts are confirmed by a later run and
recorded in `tests/apps/expected.json`:

- The Epic Games Launcher (`com.epicgames.launcher`) and Thunderbird ESR
  (`org.mozilla.thunderbird_esr`) get WARN `dbus-denials` in the
  [weekly run of 2026-12-20](https://github.com/WitteShadovv/flatnix/actions/runs/50600799874)
  ([#135](https://github.com/WitteShadovv/flatnix/pull/135)).
- PPSSPP (`org.ppsspp.PPSSPP`) and OrcaSlicer (`com.orcaslicer.OrcaSlicer`)
  get WARN `broad-grant` in the same weekly run. PPSSPP keeps the `x11` it
  declares and opens its window on Xwayland
  ([#136](https://github.com/WitteShadovv/flatnix/pull/136)). OrcaSlicer
  gets its Flathub ID from the desktop file ID it ships.
- ONLYOFFICE (`org.onlyoffice.desktopeditors`) opens its window in a
  targeted run of one app
  ([#132](https://github.com/WitteShadovv/flatnix/pull/132),
  [#178](https://github.com/WitteShadovv/flatnix/pull/178)). No full run has
  confirmed it yet.
- ONLYOFFICE, RetroArch (`org.libretro.RetroArch`) and PrimeHack
  (`io.github.shiiion.primehack`) PASS in a
  [targeted run of four apps](https://github.com/WitteShadovv/flatnix/actions/runs/50948070308).
  Broad Flathub grants need a confirmed app ID since
  [#203](https://github.com/WitteShadovv/flatnix/pull/203), so the grant
  they were flagged for is now withheld. ProtonUp-Qt
  (`net.davidotek.pupgui2`) starts in that run and gets WARN `dbus-denials`.
- A [later targeted run](https://github.com/WitteShadovv/flatnix/actions/runs/50991295256)
  gives ONLYOFFICE, PPSSPP, OrcaSlicer and ProtonUp-Qt the same verdicts.
- Proton VPN (`com.protonvpn.www`) gets PASS in a targeted run of seven
  apps. The test VM now has an unlocked keyring, NetworkManager and a camera
  ([#216](https://github.com/WitteShadovv/flatnix/pull/216)). In the same run
  the Chromium browsers lose WARN `foreign-window`, but their verdicts stay
  WARN.
- Zoom (`us.zoom.Zoom`) opens its window through Xwayland with the defaults
  in a targeted run of one app. It gets WARN `wider-than-flathub`,
  `dbus-denials` and `coredump`, because its web view helper aborted
  ([#218](https://github.com/WitteShadovv/flatnix/pull/218),
  [#133](https://github.com/WitteShadovv/flatnix/pull/133)). No full run has
  confirmed it yet.

Still FAIL in `expected.json` although a fix has landed since: none.

Earlier full runs, for comparison:

- [50285436696](https://github.com/WitteShadovv/flatnix/actions/runs/50285436696),
  the first full run, before the harness mistakes listed at the end were
  fixed
- [50295729347](https://github.com/WitteShadovv/flatnix/actions/runs/50295729347),
  the first full run of the finished harness, with 19 PASS, 49 WARN and
  12 FAIL

## Summary

- 80 of the 100 apps were tested: 15 PASS, 52 WARN, 13 FAIL, no ERROR.
- 20 were skipped. 7 have no nixpkgs package, 4 open no window and 2 would
  compile a library. flatnix does not sandbox the other 7 by default. These
  are its builtin excludes and one package the wrapper build passes through.
- Most WARNs are information:
  - 31 apps can see the canary files because their Flathub permissions grant
    `home` or `host` (`broad-grant`).
  - 27 make D-Bus calls their proxy filters (`dbus-denials`), such as
    RealtimeKit or the accessibility bus. Since this run, `dbus-denials`
    counts only calls Flatpak's proxy would let through
    ([`app-matrix.md`](app-matrix.md) 6, D3).
  - 7 had a window of another program open during the test (`foreign-window`).
    Examples are the keyring's password prompt for the Chromium browsers and a
    portal's "Open With" dialog.
- No sandbox check failed. For the 12 Chromium and Electron apps, two checks
  were inferred because their environment is unreadable. The D-Bus proxy check
  (X5) and the Wayland security-context check (X6) looked at the sockets at the
  standard paths in their root (`guessed`). They did not look at the ones the
  app connected to. The other checks were read directly: app ID, seccomp and
  no-new-privileges, namespaces and canary files. So were all checks for the
  other apps ([app-matrix.md §6](app-matrix.md#6-per-app-checks)).
- Steam and Protontricks passed in the run before and FAIL now. They had
  passed on a zenity or yad error dialog, which the harness no longer takes
  for the app's window. Minder is WARN `old-app-id`, because the harness now
  tests a kept old ID under that ID. RetroArch is WARN `flaky`.

## The failures

| app | verdict | caused by | today |
|---|---|---|---|
| Steam | FAIL window | flatnix (the default Spawn access) | needs two settings |
| ONLYOFFICE | FAIL launch | flatnix | fixed |
| PPSSPP | FAIL launch | flatnix (the default X11 policy) | fixed |
| Zoom | FAIL profile | flatnix | fixed |
| ProtonUp-Qt, Epic Games Launcher, OrcaSlicer | FAIL mapping | flatnix's alias table | fixed |
| Thunderbird ESR | FAIL mapping | flatnix's alias table | fixed |
| Protontricks | FAIL window | environment | the test VM has no Steam |
| Proton VPN | FAIL window | environment | passes, the test VM was extended |
| Snapshot (Camera) | FAIL blank | environment | still blank, also without flatnix |
| Warehouse | FAIL launch | the nixpkgs package | needs a fix in nixpkgs |
| chiaki-ng | FAIL build | the nixpkgs package | does not build at this nixpkgs revision |

**Steam.** Steam's bootstrap sees `/.flatpak-info`, takes the Flatpak path and
checks `flatpak-spawn -vv true`. The proxy refuses
`org.freedesktop.portal.Flatpak.Spawn` (in `dbusDenials`), because
`spawn.defaultAccess` is `none`. Steam then shows only the error box "The
unofficial Steam Flatpak app requires a working D-Bus session bus and
flatpak-portal service". Steam needs `apps.steam.spawn = "all"`
([`spawn.md`](spawn.md) D10) and `apps.steam.x11 = "flatpak"`
([`compatibility.md`](compatibility.md)). The matrix tests defaults. The
`vm-steam-fhs` test runs Steam with both settings. The recorded cause
`environment` is wrong. The control run could not start the package's inner
script outside its FHS root (`exec: steam: not found`, status 127). The harness
now records `unknown` in that case.

**ONLYOFFICE.** Both attempts failed with
`bwrap: execvp .../onlyoffice-desktopeditors-10.0.0/bin/onlyoffice-desktopeditors: No such file or directory`.
Without flatnix it opens its window. Two faults were fixed:

- The package is a `buildFHSEnv` launcher, and flatnix wraps it in FHS mode.
  The package's desktop entries name its own bubblewrap script by store
  path. flatnix ran that script inside the sandbox, where it is not
  available. The profile's default command named it too. Both now run the
  launcher's script (lib-test `fhs-absolute-exec`, `vm-fhs-env`).
- In the weekly run of 2026-12-20 it failed later with
  `QXcbConnection: Could not connect to display`. The `wayland-preferred`
  policy turned its `x11` into `fallback-x11`, but its Qt connects only
  through xcb. The X11 detection searched the package's bubblewrap script
  instead of its runScript, `/bin/onlyoffice-desktopeditors` inside the FHS
  root. That program's wrapper sets `QT_QPA_PLATFORM=xcb`. The detection now
  follows the runScript into the root, and ONLYOFFICE keeps its `x11`
  (report: `NOTE: X11 kept: ... sets QT_QPA_PLATFORM=xcb ...`, lib-test
  `x11-detect-forced-fhs`).

A targeted run then opened its window on Xwayland with WARN `broad-grant`.
It is PASS since its unconfirmed ID no longer gets the broad grants.

**PPSSPP.** Both attempts failed with
`Unable to initialize SDL: x11 not available`. Without flatnix it starts.
Its Flathub entry lists `x11` and `wayland`, the `wayland-preferred` policy
turned `x11` into `fallback-x11`, and this SDL build asks for X11. nixpkgs'
wrapper sets `SDL_VIDEODRIVER=x11`. The X11 detection now keeps the declared
X11 when a toolkit's backend variable selects X11 only (report:
`NOTE: X11 kept: ... sets SDL_VIDEODRIVER=x11 ...`, lib-test
`x11-detect-forced`). The weekly run of 2026-12-20 opened its window on
Xwayland, with WARN `broad-grant`.

**Zoom.** Two faults were fixed:

- flatnix-run rejected the profile flatnix-mkprofile wrote, with
  `unknown field kept` in `match.dropped`. That field records which tray
  names were kept from a dropped bus-name wildcard. The launcher and the
  profile schema now read `kept`, so the 16 apps in the database with such a
  wildcard start again (lib-test `escape-tray-names`).
- In the weekly run of 2026-12-20 Zoom exited with status 0 before a window
  after two segfaults, while it opened its window without flatnix. Its
  launcher picks Qt's `xcb` platform in its own code, although the package
  ships Qt's Wayland plugin. The build found no evidence for X11, and
  `wayland-preferred` turned its `x11` into `fallback-x11`. The build now
  reads the `QT_QPA_PLATFORM=xcb` that the launcher sets and keeps Zoom's
  declared X11 ([wayland-only.md 2.6](wayland-only.md#26-x11-client-detection),
  [Apps that need X11](apps.md#apps-that-need-x11)). A targeted run with the
  defaults opened its window through Xwayland (WARN).

**ProtonUp-Qt, Epic Games Launcher and OrcaSlicer.** The wrapper got a strict
profile with a made-up ID (`org.flatnix.protonup-qt` and so on). flatnix could
not confirm a Flathub ID, and `lib/data/aliases.json` had no entry. A user
would have got the strict profile instead of Flathub's permissions. ProtonUp-Qt
and OrcaSlicer do ship their Flathub ID. Now flatnix also corroborates a
shipped ID by the package's `meta.homepage` and by program names compared
without `-`, `_` and `.` ([trade-off
4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
The Epic Games Launcher has an alias now.

ProtonUp-Qt then failed at launch with status 127 in the weekly run of
2026-12-20, because `bin/protonup-qt` could not find `bin/.protonup-qt-wrapped`.
The package is an `appimageTools` FHS package whose launcher is wrapped again
with `wrapProgram`. The second script links to the package's bubblewrap script,
which FHS mode keeps out of the sandbox. The profile's `fhs.launcherInits` now
maps each bubblewrap script to its launcher's init, and the launcher links one
to the other in the sandbox. `vm-fhs-env` covers shell and binary wrappers. A
[targeted run](https://github.com/WitteShadovv/flatnix/actions/runs/50948070308)
opened its window (WARN `dbus-denials`).

**Thunderbird ESR.** `thunderbird-esr` has the pname of `thunderbird`, so it
got `org.mozilla.thunderbird`. Both have the same Flathub permissions, and
only the app ID differs. The alias lookup now tries `<pname>@<release line>`
first (`thunderbird@esr` for version `153.9.0esr`), which gives
`org.mozilla.thunderbird_esr`.

**Protontricks.** Its only window is a yad message box, "Steam installation
directory could not be found". The control run without flatnix shows the
same. The test VM has no Steam installation.

**Proton VPN.** It showed no window within 60 s on both attempts, with and
without flatnix. The test VM's keyring had no login collection, so the
keyring's password prompt opened, and there was no NetworkManager. The test
VM has both now, with the login keyring unlocked as after a desktop login
([#216](https://github.com/WitteShadovv/flatnix/pull/216)), and a targeted
run gives it PASS. The same prompt was the `foreign-window` warning of
Brave, Edge, Chromium and ungoogled-chromium, which is gone too.

**Snapshot (Camera).** The window shows only a spinner on a dark background
while it looks for a camera (99.8 % one colour). The control run without
flatnix is just as blank. The test VM had no camera. Since
[#216](https://github.com/WitteShadovv/flatnix/pull/216) it has a test
pattern that PipeWire offers as a video source. Snapshot stays blank with
and without flatnix and never asks the Camera portal in the test's time. The
reason is not known.

**Warehouse.** It fails with `ModuleNotFoundError: No module named 'gi'`,
with and without flatnix.

**chiaki-ng.** It is not in the binary cache. Its own build fails in nixpkgs at
this revision with a C compile error in a bundled library.

### RetroArch crashes now and then

RetroArch is WARN `flaky`. Its first attempt exited with status 139 (a
segmentation fault) before a window, while the control run without flatnix
passed. The retry in a fresh boot passed. In the run before it failed both
attempts the same way.

This is a crash in RetroArch, not in flatnix. It happens now and then before
the window opens, with and without flatnix:

- In the kernel logs of the runs named here, every crash is at the same
  instruction. It is offset `0x3a0f8f` of the RetroArch 1.22.2 binary of the
  nixpkgs lock. That is in `CheckBox::CheckBox(rarch_setting*, QWidget*)` of
  RetroArch's Qt settings window. It reads a setting's `bool` value through a
  pointer that is null or not valid yet. The fault addresses differ (`0`,
  `0x400000002`, `0xfffffffffffff000`), which looks like uninitialized state or
  a race. The function was found from the kernel's `segfault at` line and the
  binary's symbol table, because the VM collects no backtraces.
- Both control runs of the
  [v0.3.1 release run](https://github.com/WitteShadovv/flatnix/actions/runs/51371749993)
  crashed there without flatnix, so the matrix recorded cause `environment`.
- Releases 0.3.0 and 0.3.1 both crash there. The v0.3.1 fix
  ([#233](https://github.com/WitteShadovv/flatnix/pull/233), profile names of
  launcher entries) does not touch RetroArch. Its wrapper derivation is the
  same at both tags apart from the store paths of `flatnix-mkprofile` and
  `flatnix-run`. The matrix starts it with the same
  `org.libretro.RetroArch.profile.json`.
- In RetroArch-only runs (`apps=org.libretro.RetroArch`) on 2026-12-23,
  0.3.0 and `development` failed about as often. In five runs on the tag
  `v0.3.0`, 2 of 7 attempts crashed. In five runs on `development` (0.3.1
  and the 0.3.1 changelog), 1 of 6 attempts crashed and 1 showed no window
  within 60 s.
- The failures come in clusters, so a single run says little. Earlier the same
  day all 6 attempts of three runs of 0.3.1 failed: 5 crashed and 1 showed no
  window. One run of 0.3.0 crashed on its first attempt. The attempts without a
  window have no crash in their logs, and the reason is not known.

A FAIL of RetroArch counts as a flatnix failure only if its log shows a crash
somewhere else. It also counts if repeated runs fail with flatnix where the
control run passes.

### Notes on other apps

Minder runs as `com.github.phase1geo.minder`, the ID its package ships.
Flathub renamed the app to `io.github.phase1geo.minder`. flatnix keeps the
old ID with the old entry's permissions ([`updates.md`](updates.md)
section 3), so this is WARN `old-app-id`, not a failure.

The row `org.torproject.torbrowser-launcher` maps through the alias table
to `tor-browser`. The matrix tests Tor Browser itself, not the launcher
that downloads it.

### Harness mistakes fixed since

The full runs also showed mistakes of the harness, which are fixed:

- Apps flatnix does not sandbox were reported as FAIL profile. They are SKIP
  `not-sandboxed` now.
- flatnix-spawn, the host side of the Spawn portal, was reported as a
  process outside the sandbox.
- A kept old app ID was FAIL mapping.
- A message box counted as the app's window.
- The session bus and Wayland checks passed silently when the process's
  environment was unreadable.
- A process that exited while the sandbox checks read it looked like one
  outside the sandbox. In the run of the matrix's pull request
  ([50316473830](https://github.com/WitteShadovv/flatnix/actions/runs/50316473830))
  GIMP got WARN `outside-sandbox` for such a plug-in process (`file-tga`). Its
  status could still be read, but neither its executable nor a `/.flatpak-info`
  in its root. The harness now skips a process in two cases only. Either the
  kernel has dropped both its executable and its root link, or it is a zombie
  with no thread left.

## The matrix

flatnix `8d0ba0c4ec84`, nixpkgs `a349d4b3ce42`, Flathub database 2026-12-14T23:18:11Z.
Apps: Flathub's 100 most installed in the previous 30 days, from https://flathub.org/api/v2/collection/popular on 2026-12-18T10:25:50Z.
Build gate `repack`, 8 shard(s), started 2026-12-18T19:18:06Z, finished 2026-12-18T19:27:59Z.

| PASS | WARN | FAIL | ERROR | SKIP |
|---|---|---|---|---|
| 15 | 52 | 13 | 0 | 20 |

### Results

| # | app | attr | status | reason | cause | window (s) | display | warnings |
|---|---|---|---|---|---|---|---|---|
| 1 | Firefox<br>`org.mozilla.firefox` | firefox | **WARN** |  |  | 4.4 | Wayland | dbus-denials |
| 3 | Google Chrome<br>`com.google.Chrome` | google-chrome | **WARN** |  |  | 4.2 | Wayland | dbus-denials |
| 4 | Brave<br>`com.brave.Browser` | brave | **WARN** |  |  | 4.2 | Wayland | dbus-denials, foreign-window |
| 5 | Discord<br>`com.discordapp.Discord` | discord | **WARN** |  |  | 8.5 | Wayland | chromium-gpu-unusable, coredump, dbus-denials, foreign-window |
| 7 | Bazaar<br>`io.github.kolunmi.Bazaar` | bazaar | **WARN** |  |  | 2.1 | Wayland | dbus-denials |
| 8 | Spotify<br>`com.spotify.Client` | spotify | **WARN** |  |  | 3.0 | Wayland | dbus-denials |
| 9 | VLC<br>`org.videolan.VLC` | vlc | **WARN** |  |  | 0.7 | X11 | broad-grant |
| 11 | Steam<br>`com.valvesoftware.Steam` | steam | **FAIL** | window: no window within 60 s; only a message box: zenity 'Steam setup'; zenity 'Error'; ln: failed to create symbolic link '/etc/localtime': Read-only file system b... | environment |  |  | dbus-denials |
| 12 | OBS Studio<br>`com.obsproject.Studio` | obs-studio | **WARN** |  |  | 4.8 | Wayland | broad-grant, dbus-denials |
| 13 | Telegram<br>`org.telegram.desktop` | telegram-desktop | **WARN** |  |  | 3.4 | Wayland | dbus-denials |
| 15 | ONLYOFFICE Desktop Editors<br>`org.onlyoffice.desktopeditors` | onlyoffice-desktopeditors | **FAIL** | launch: exited before a window: exit-code, 1 status 1; bwrap: execvp /nix/store/m75c5mxyz4hah7sjbbghp6qpqcdx3gbw-onlyoffice-desktopeditors-10.0.0/bin/onlyoffice-desk... | flatnix |  |  | bwrap |
| 16 | Gear Lever<br>`it.mijorus.gearlever` | gearlever | **WARN** |  |  | 2.0 | Wayland | broad-grant |
| 17 | LocalSend<br>`org.localsend.localsend_app` | localsend | **WARN** |  |  | 1.8 | Wayland | gtk-critical |
| 18 | Extension Manager<br>`com.mattjakeman.ExtensionManager` | gnome-extension-manager | **PASS** |  |  | 1.4 | Wayland |  |
| 19 | KiCad<br>`org.kicad.KiCad` | kicad | **WARN** |  |  | 1.3 | X11 | broad-grant, wider-than-flathub |
| 20 | Minder<br>`io.github.phase1geo.minder` | minder | **WARN** |  |  | 2.0 | Wayland | broad-grant, old-app-id |
| 21 | Prism Launcher<br>`org.prismlauncher.PrismLauncher` | prismlauncher | **PASS** |  |  | 1.0 | Wayland |  |
| 22 | LibreOffice<br>`org.libreoffice.LibreOffice` | libreoffice | **WARN** |  |  | 4.3 | Wayland | broad-grant, dbus-denials |
| 23 | PPSSPP<br>`org.ppsspp.PPSSPP` | ppsspp | **FAIL** | launch: exited before a window: exit-code, 1 status 1; Unable to initialize SDL: x11 not available | flatnix |  |  | sdl-init |
| 25 | Obsidian<br>`md.obsidian.Obsidian` | obsidian | **WARN** |  |  | 2.0 | Wayland | broad-grant, dbus-denials |
| 26 | qBittorrent<br>`org.qbittorrent.qBittorrent` | qbittorrent | **WARN** |  |  | 1.2 | Wayland | broad-grant |
| 27 | ProtonUp-Qt<br>`net.davidotek.pupgui2` | protonup-qt | **FAIL** | mapping: matched org.flatnix.protonup-qt via synthesized (source strict), expected net.davidotek.pupgui2 from Flathub |  |  |  |  |
| 28 | GNU Image Manipulation Program<br>`org.gimp.GIMP` | gimp | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 29 | RetroArch<br>`org.libretro.RetroArch` | retroarch | **WARN (flaky)** |  |  | 2.1 | Wayland | broad-grant, flaky |
| 31 | LibreWolf<br>`io.gitlab.librewolf-community` | librewolf | **WARN** |  |  | 6.5 | Wayland | dbus-denials |
| 32 | Mission Center<br>`io.missioncenter.MissionCenter` | mission-center | **WARN** |  |  | 3.5 | Wayland | rust-panic |
| 33 | Dolphin Emulator<br>`org.DolphinEmu.dolphin-emu` | dolphin-emu | **WARN** |  |  | 1.4 | X11 | broad-grant |
| 34 | ProtonPlus<br>`com.vysp3r.ProtonPlus` | protonplus | **WARN** |  |  | 2.1 | Wayland | broad-grant, dbus-denials |
| 35 | Proton VPN<br>`com.protonvpn.www` | proton-vpn | **FAIL** | window: no window within 60 s; 2-18T19:26:18.342260+00:00 \| proton.vpn.backend.networkmanager.core.networkmanager:244 \| ERROR \| ProtunTLS: NetworkManager version is ... | environment |  |  | foreign-window, python-traceback |
| 36 | Chromium Web Browser<br>`org.chromium.Chromium` | chromium | **WARN** |  |  | 2.2 | Wayland | broad-grant, dbus-denials, foreign-window |
| 38 | Bitwarden Password Manager<br>`com.bitwarden.desktop` | bitwarden-desktop | **WARN** |  |  | 3.0 | Wayland | chromium-gpu-unusable, dbus-denials |
| 39 | Protontricks<br>`com.github.Matoking.protontricks` | protontricks | **FAIL** | window: no window within 60 s; only a message box: yad 'Protontricks';  (yad:3): Gtk-WARNING **: 19:25:09.877: Could not find the icon 'yad'. The 'hicolor' theme was... | environment |  |  |  |
| 40 | Stremio<br>`com.stremio.Stremio` | stremio-linux-shell | **WARN** |  |  | 2.7 | Wayland | dbus-denials |
| 41 | Kdenlive<br>`org.kde.kdenlive` | kdePackages.kdenlive | **WARN** |  |  | 2.1 | Wayland | broad-grant |
| 42 | FreeTube<br>`io.freetubeapp.FreeTube` | freetube | **WARN** |  |  | 3.8 | Wayland | dbus-denials |
| 44 | melonDS<br>`net.kuribo64.melonDS` | melonds | **WARN** |  |  | 1.8 | Wayland | broad-grant, dbus-denials |
| 45 | Whatsie<br>`com.ktechpit.whatsie` | whatsie | **PASS** |  |  | 2.1 | Wayland |  |
| 46 | Fedora Media Writer<br>`org.fedoraproject.MediaWriter` | mediawriter | **WARN** |  |  | 1.8 | Wayland | broad-grant |
| 48 | Vesktop<br>`dev.vencord.Vesktop` | vesktop | **WARN** |  |  | 2.3 | Wayland | dbus-denials |
| 49 | xemu<br>`app.xemu.xemu` | xemu | **WARN** |  |  | 4.0 | Wayland | broad-grant, dbus-denials |
| 50 | Epic Games Launcher<br>`com.epicgames.launcher` | epic-games-launcher | **FAIL** | mapping: matched org.flatnix.epic-games-launcher via synthesized (source strict), expected com.epicgames.launcher from Flathub |  |  |  |  |
| 51 | Krita<br>`org.kde.krita` | krita | **WARN** |  |  | 3.7 | X11 | broad-grant |
| 52 | Thunderbird<br>`org.mozilla.thunderbird` | thunderbird | **WARN** |  |  | 3.9 | Wayland | dbus-denials |
| 53 | Tor Browser Launcher<br>`org.torproject.torbrowser-launcher` | tor-browser | **WARN** |  |  | 5.9 | Wayland | dbus-denials |
| 54 | PeaZip<br>`io.github.peazip.PeaZip` | peazip | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 55 | FreeCAD<br>`org.freecad.FreeCAD` | freecad | **WARN** |  |  | 2.0 | X11 | broad-grant |
| 57 | Moonlight<br>`com.moonlight_stream.Moonlight` | moonlight-qt | **WARN** |  |  | 1.4 | Wayland | dbus-denials |
| 58 | Microsoft Edge<br>`com.microsoft.Edge` | microsoft-edge | **WARN** |  |  | 8.2 | Wayland | dbus-denials, foreign-window |
| 59 | chiaki-ng<br>`io.github.streetpea.Chiaki4deck` | chiaki-ng | **FAIL** | build: realise: f_complete.dir/gf-complete/src/gf_general.c.o        > [ 13%] Building C object third-party/CMakeFiles/gf_complete.dir/gf-complete/src/gf_cpu.c.o   ... |  |  |  |  |
| 60 | Easy Effects<br>`com.github.wwmm.easyeffects` | easyeffects | **PASS** |  |  | 3.3 | Wayland |  |
| 61 | OrcaSlicer<br>`com.orcaslicer.OrcaSlicer` | orca-slicer | **FAIL** | mapping: matched org.flatnix.orca-slicer via synthesized (source strict), expected com.orcaslicer.OrcaSlicer from Flathub |  |  |  |  |
| 62 | KeePassXC<br>`org.keepassxc.KeePassXC` | keepassxc | **WARN** |  |  | 0.9 | Wayland | broad-grant |
| 63 | Blender<br>`org.blender.Blender` | blender | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 64 | ScummVM<br>`org.scummvm.ScummVM` | scummvm | **WARN** |  |  | 1.4 | Wayland | broad-grant, dbus-denials, wider-than-flathub |
| 65 | ZapZap<br>`com.rtosta.zapzap` | zapzap | **WARN** |  |  | 2.1 | Wayland | foreign-window |
| 66 | PrimeHack<br>`io.github.shiiion.primehack` | dolphin-emu-primehack | **WARN** |  |  | 1.5 | X11 | broad-grant |
| 67 | Disk Usage Analyzer<br>`org.gnome.baobab` | baobab | **WARN** |  |  | 2.2 | Wayland | broad-grant |
| 68 | Image Viewer<br>`org.gnome.Loupe` | loupe | **WARN** |  |  | 2.2 | Wayland | broad-grant |
| 69 | Video Downloader<br>`com.github.unrud.VideoDownloader` | video-downloader | **PASS** |  |  | 3.2 | Wayland |  |
| 71 | Signal Desktop<br>`org.signal.Signal` | signal-desktop | **WARN** |  |  | 4.0 | Wayland | dbus-denials |
| 73 | Vinegar<br>`org.vinegarhq.Vinegar` | vinegar | **PASS** |  |  | 3.5 | Wayland |  |
| 74 | HandBrake<br>`fr.handbrake.ghb` | handbrake | **WARN** |  |  | 3.2 | Wayland | broad-grant |
| 76 | Zoom<br>`us.zoom.Zoom` | zoom-us | **FAIL** | profile: flatnix-run --check-profile: flatnix-run: /nix/store/dq1s497mas1bnlarg7bq3780mjrxpvy0-zoom-7.2.5.6661/share/flatnix/us.zoom.Zoom.profile.json: invalid profil... |  |  |  |  |
| 77 | Camera<br>`org.gnome.Snapshot` | snapshot | **FAIL** | blank: window blank: #222226 covers 99.8%, 81 colours | environment | 4.5 | Wayland |  |
| 78 | Calculator<br>`org.gnome.Calculator` | gnome-calculator | **PASS** |  |  | 2.0 | Wayland |  |
| 79 | Thunderbird ESR<br>`org.mozilla.thunderbird_esr` | thunderbird-esr | **FAIL** | mapping: matched org.mozilla.thunderbird via alias (source flathub), expected org.mozilla.thunderbird_esr from Flathub |  |  |  |  |
| 80 | Jellyfin Desktop<br>`org.jellyfin.JellyfinDesktop` | jellyfin-desktop | **PASS** |  |  | 2.3 | Wayland |  |
| 81 | Impression<br>`io.gitlab.adhami3310.Impression` | impression | **PASS** |  |  | 3.5 | Wayland |  |
| 83 | Pinta<br>`com.github.PintaProject.Pinta` | pinta | **PASS** |  |  | 5.2 | Wayland |  |
| 84 | Minecraft Bedrock Launcher<br>`io.mrarm.mcpelauncher` | mcpelauncher-ui-qt | **PASS** |  |  | 2.3 | Wayland |  |
| 85 | Document Viewer<br>`org.gnome.Papers` | papers | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 86 | Video Player<br>`org.gnome.Showtime` | showtime | **PASS** |  |  | 1.9 | Wayland |  |
| 87 | PCSX2<br>`net.pcsx2.PCSX2` | pcsx2 | **PASS** |  |  | 1.7 | Wayland |  |
| 88 | Audacity<br>`org.audacityteam.Audacity` | audacity | **WARN** |  |  | 1.3 | X11 | broad-grant |
| 90 | Warehouse<br>`io.github.flattool.Warehouse` | warehouse | **FAIL** | launch: exited before a window: exit-code, 1 status 1; Traceback (most recent call last):   File "/nix/store/lz5s1jrhwd4x1avkm0a3060z9q1hsdai-warehouse-2.2.0/bin/.wa... | environment |  |  | python-traceback |
| 91 | Inkscape<br>`org.inkscape.Inkscape` | inkscape | **WARN** |  |  | 2.0 | Wayland | broad-grant |
| 93 | Shortwave<br>`de.haeckerfelix.Shortwave` | shortwave | **PASS** |  |  | 3.9 | Wayland |  |
| 97 | Rufin<br>`app.rufin.rufin` | rufin | **PASS** |  |  | 5.2 | Wayland |  |
| 99 | PDF Arranger<br>`com.github.jeromerobert.pdfarranger` | pdfarranger | **WARN** |  |  | 1.6 | Wayland | broad-grant |
| 100 | Ungoogled Chromium<br>`io.github.ungoogled_software.ungoogled_chromium` | ungoogled-chromium | **WARN** |  |  | 2.1 | Wayland | dbus-denials, foreign-window |

### Skipped

**no-window** (4)

- 56. `org.fcitx.Fcitx5`: an input method daemon (nixpkgs fcitx5) that opens no window of its own
- 70. `com.supermodel3.Supermodel`: a command-line arcade emulator (nixpkgs supermodel) that opens a window only for a ROM set given as an argument
- 72. `org.winehq.Wine`: a compatibility layer (nixpkgs wine). `wine` alone opens no window, and it is a console application on Flathub.
- 89. `dev.lizardbyte.app.Sunshine`: a game streaming server (nixpkgs sunshine) that is configured through a web interface and opens no window

**not-in-binary-cache** (2)

- 43. `com.bambulab.BambuStudio`: would build wxwidgets-3.1.7
- 47. `com.rustdesk.RustDesk`: would build libsciter-4.4.8.23-bis

**not-in-nixpkgs** (7)

- 2. `org.vinegarhq.Sober`: no nixpkgs package (proprietary, distributed only on Flathub)
- 14. `com.github.tchx84.Flatseal`: no nixpkgs package (a Flatpak permission editor)
- 37. `app.zen_browser.zen`: no nixpkgs package (packaged in third-party flakes only)
- 82. `com.fightcade.Fightcade`: no nixpkgs package
- 94. `ru.linux_gaming.PortProton`: no nixpkgs package
- 95. `io.github.jeffshee.Hidamari`: no nixpkgs package
- 96. `com.mojang.Minecraft`: the nixpkgs launcher was removed (minecraft throws). Prism Launcher is tested instead under its own ID.

**not-sandboxed** (7)

- 6. `com.usebottles.bottles`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 10. `com.heroicgameslauncher.hgl`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 24. `com.visualstudio.code`: flatnix does not sandbox it by default (lib/data/excludes.json): editor/IDE used as a CLI or development tool: needs host toolchains and files
- 30. `net.lutris.Lutris`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 75. `net.nokyan.Resources`: the wrapper build passed it through unsandboxed: system-component:share/polkit-1/actions
- 92. `com.vscodium.codium`: flatnix does not sandbox it by default (lib/data/excludes.json): editor/IDE used as a CLI or development tool: needs host toolchains and files
- 98. `io.github.ilya_zlobintsev.LACT`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
