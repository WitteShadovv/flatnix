# App matrix: results

This page records which of Flathub's most popular apps started under flatnix
in one full run, and why the others failed. For a short list in plain words
with the current verdicts, see [`tested-apps.md`](tested-apps.md).

PASS and WARN mean that the app showed a window that is not blank and stayed up
for 10 s. The sandbox checks also held ([What a PASS
means](app-matrix.md#2-what-a-pass-means)). The test runs in a headless sway
session in a VM. It does not check that the app's features work.

The run of the app matrix ([`app-matrix.md`](app-matrix.md)) covered
Flathub's 300 most installed apps on 2026-12-27, on GitHub Actions:
<https://github.com/WitteShadovv/flatnix/actions/runs/52186662074>. It used:

- flatnix `6d56049c5d95`, the branch that extends the matrix from 100 to 300
  apps
- nixpkgs `a349d4b3ce42`, the flake lock
- the Flathub database of 2026-12-21

The weekly workflow keeps newer results in its `app-matrix-results`
artifact.

The tables below show the run as it was recorded. [The failures](#the-failures)
says what has changed since. These verdicts are confirmed by a later run in
the same VM on 2026-12-28 and recorded in `tests/apps/expected.json`:

- Proton Mail (`me.proton.Mail`): FAIL to PASS, fixed in flatnix
- Solanum (`org.gnome.Solanum`): FAIL to PASS, the harness took its window for
  blank
- Text Pieces (`io.gitlab.liferooter.TextPieces`): FAIL to PASS, the harness
  took its window for blank
- Vivaldi (`com.vivaldi.Vivaldi`): FAIL to PASS, fixed in flatnix
- Weather (`org.gnome.Weather`): FAIL to PASS, fixed in flatnix
- Flameshot (`org.flameshot.Flameshot`): FAIL to SKIP, a tray program without
  a window. The harness now skips it, so no run was needed
- Arduino IDE v2 (`cc.arduino.IDE2`): FAIL to WARN, fixed in flatnix
- Mixxx DJ Software (`org.mixxx.Mixxx`): FAIL to WARN, the harness took its
  window for blank
- Text Editor (`org.gnome.TextEditor`): FAIL to WARN, the harness took its
  window for blank
- Threema Beta (`ch.threema.threema-desktop`): FAIL to WARN, fixed in flatnix
- Epic Games Launcher (`com.epicgames.launcher`): WARN to PASS, its warning
  was a mistake of the harness
- Moonlight (`com.moonlight_stream.Moonlight`): WARN to PASS, its warning was
  a mistake of the harness
- Telegram (`org.telegram.desktop`): WARN to PASS, its warning was a mistake
  of the harness

Still FAIL in `expected.json` although a fix has landed since: none.

Earlier full runs, for comparison:

- [50369698157](https://github.com/WitteShadovv/flatnix/actions/runs/50369698157),
  Flathub's 100 most installed apps on 2026-12-18, with 15 PASS, 52 WARN and
  13 FAIL. The failures that were flatnix's are fixed, except Steam's.
- [50295729347](https://github.com/WitteShadovv/flatnix/actions/runs/50295729347),
  the same apps before that, with 19 PASS, 49 WARN and 12 FAIL

## Summary

- 217 of the 300 apps were tested: 98 PASS, 91 WARN, 28 FAIL, no ERROR.
- 83 were skipped. 43 have no nixpkgs package and 5 open no window. 5 would
  compile a library or take too long to build, and nixpkgs marks 2 as
  insecure. flatnix does not sandbox the other 28 by default. These are its
  builtin excludes, packages that bring system services or polkit actions,
  and packages whose attribute names a command-line program.
- Most WARNs are information:
  - 70 apps can see the canary files because their Flathub permissions grant
    `home` or `host` (`broad-grant`).
  - 13 get something their Flathub entry does not have
    (`wider-than-flathub`). For most of them it is a variable that flatnix
    unsets, or the app's own bus name.
  - 11 make D-Bus calls that flatnix refuses and Flatpak would allow
    (`dbus-denials`). Most ask for a command on the host or for the Spawn
    portal, which flatnix withholds by default.
- No sandbox check failed. For 24 Chromium and Electron apps, the D-Bus proxy
  check (X5) and the Wayland security-context check (X6) looked at the sockets
  at the standard paths, because the environment of these apps is unreadable
  (`guessed`). The other checks were read directly
  ([app-matrix.md §6](app-matrix.md#6-per-app-checks)).
- 14 apps that were WARN in the run of 2026-12-18 are PASS, among them
  Firefox, Chrome, Brave, Spotify, Signal and Thunderbird. `dbus-denials` now
  counts only calls that Flatpak would let through.

## The failures

| app | verdict | caused by | today |
|---|---|---|---|
| Steam | FAIL window | flatnix (the default Spawn access) | needs two settings |
| Upscayl, Postman, GDevelop | FAIL launch | flatnix (the default X11 policy) | need one setting |
| GeoGebra | FAIL launch | flatnix (the default X11 policy) | needs one setting |
| Refine | FAIL launch | flatnix (host commands are withheld) | does not start |
| Ignition | FAIL launch | flatnix (writing autostart entries is withheld) | does not start |
| Weather | FAIL launch | flatnix | fixed |
| Vivaldi | FAIL window | flatnix | fixed |
| Arduino IDE, Proton Mail, Threema | FAIL mapping | flatnix's alias table | fixed |
| Jan | FAIL mapping | flatnix's alias table | mapped now, needs two settings |
| Logseq | FAIL mapping | the matrix tested another package | no window, also without flatnix |
| FurMark | FAIL launch | FurMark and the session type flatnix sets | needs one setting |
| PrusaSlicer | FAIL crashed | environment | crashes in the VM, also without flatnix |
| Text Editor, Solanum, Text Pieces, Mixxx | FAIL blank | the harness | pass or warn |
| Flameshot | FAIL window | the harness | a tray program, skipped |
| Protontricks | FAIL window | environment | the test VM has no Steam |
| Snapshot (Camera) | FAIL blank | environment | still blank, also without flatnix |
| Contacts | FAIL launch | environment | the test VM has no address book service |
| ytDownloader | FAIL window | environment | no window in time, also without flatnix |
| Warehouse | FAIL launch | the nixpkgs package | needs a fix in nixpkgs |
| chiaki-ng | FAIL build | the nixpkgs package | does not build at this nixpkgs revision |
| MakeMKV | FAIL build | the nixpkgs package | the vendor replaced its source file |

**Steam.** Steam's bootstrap sees `/.flatpak-info`, takes the Flatpak path and
checks `flatpak-spawn -vv true`. The proxy refuses
`org.freedesktop.portal.Flatpak.Spawn` (in `dbusDenials`), because
`spawn.defaultAccess` is `none`. Steam then shows only the error box "The
unofficial Steam Flatpak app requires a working D-Bus session bus and
flatpak-portal service". Steam needs `apps.steam.spawn = "all"`
([`spawn.md`](spawn.md) D10) and `apps.steam.x11 = "flatpak"`
([`compatibility.md`](compatibility.md)). The matrix tests defaults. The
`vm-steam-fhs` test runs Steam with both settings.

**Upscayl, Postman and GDevelop.** They bundle an Electron that uses X11
unless a variable or an argument says otherwise. Their Flathub entries list
`x11` and `wayland`, and the `wayland-preferred` policy gives them Wayland
only. Electron says `Missing X server or $DISPLAY` and crashes. With
`apps.<name>.x11 = "flatpak"` they get the X11 their entry declares
([Apps that need X11](apps.md#apps-that-need-x11)). flatnix's advice after the
crash now names that setting.

**GeoGebra.** It is a Java program, and Java's AWT draws through X11 only.
The `wayland-preferred` policy takes its X11 away for the same reason as
above, and the same setting gives it back. The recorded cause `environment`
is wrong.

**Refine.** It runs commands on the host with `flatpak-spawn --host` at its
start and stops when that fails. flatnix does not take the Flathub grant
behind it, because it lets an app run anything outside its sandbox
([trade-off 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).

**Ignition.** It edits `~/.config/autostart` and creates the folder at its
start. flatnix does not take that grant either, because the host runs what is
in there. The recorded cause `environment` is wrong. The test home had no
`~/.config`, so the app stopped at the same place without flatnix. The harness
now creates the folders every desktop session has.

**Weather.** Its desktop entry starts it with `gapplication launch
org.gnome.Weather`. `gapplication` is a GLib tool that asks the session bus
to start the app, and it is not in the app's package. flatnix ran the line in
the sandbox and found no such command. The wrapper now runs the program of
the app's own D-Bus service instead.

**Vivaldi.** Chromium has its own code for running inside Flatpak, and
Vivaldi's build uses it. It starts its sandboxed processes through the Spawn
portal and asks for the working directory `/app`, which every Flatpak has.
flatnix had no such folder, so bubblewrap stopped with `Can't chdir to /app`.
These processes now get an empty `/app`. The recorded cause `environment` is
wrong, because the test home had no `~/.config` and the control run failed for
that reason.

**Arduino IDE, Jan, Proton Mail and Threema.** The wrapper got a strict
profile with a made-up ID (`org.flatnix.jan` and so on). The alias table had
no entry for the package, or one that never took effect because nothing
else in the package confirmed it. The entries now name the desktop file or
the package name as well. The same check over the whole table found Master PDF
Editor. No other alias has this problem.

**Logseq.** `logseq` in nixpkgs is now Logseq OG, a separate app with its own
source. Flathub's Logseq is `logseq_2`, and the matrix tests that now. It
opens no window in the test VM, with and without flatnix. Its log ends with
`GPU process isn't usable`.

**Jan.** With the right profile it stops with `Failed to initialize GTK`.
nixpkgs takes the AppImage of the app, and its start script sets
`GDK_BACKEND=x11`. Flathub's entry has `wayland` and `fallback-x11`, so
Flatpak gives it no X11 on Wayland either. It needs X11 as an extra grant
([Apps that need X11](apps.md#apps-that-need-x11)).

**FurMark.** It crashes when `XDG_SESSION_TYPE` is `x11`, without flatnix too.
flatnix sets that value for an app that has X11 as its only display, because
Electron and Qt choose their display by it. With
`apps.<name>.environment.XDG_SESSION_TYPE = "wayland"` FurMark starts. The run
also showed that it calls `grep`, which the sandbox did not have. Every
graphical app now finds the basic tools.

**PrusaSlicer.** It shows its window and crashes when it sets up its 3D view. The
control run passed in the first run only because it stopped at an error dialog
about the missing `~/.config`. With that folder it crashes without flatnix as
well, at the same instruction. The test VM has no GPU.

**Text Editor, Solanum, Text Pieces and Mixxx.** They work. Their windows are
nearly empty, with over 99 % in one colour, and the harness took them for
blank. The four windows still have 100 to 187 colours. A window that
draws nothing has fewer than 95, and the harness now asks for both. Mixxx
shows the folder dialog of its first start.

**Flameshot.** It starts in the tray and opens no window until the user takes
a screenshot. It is SKIP `no-window` now.

**Protontricks.** Its only window is a yad message box, "Steam installation
directory could not be found". The control run without flatnix shows the
same.

**Snapshot (Camera).** The window shows only a spinner on a dark background
while it looks for a camera (99.8 % one colour). The control run without
flatnix is just as blank. The test VM offers a test pattern through PipeWire,
and Snapshot never asks the Camera portal in the test's time. The reason is
not known.

**Contacts.** It exits at once with and without flatnix, because the test VM
has no evolution-data-server.

**ytDownloader.** It opens no window within 90 s, with and without flatnix. The
reason is not known.

**Warehouse.** It fails with `ModuleNotFoundError: No module named 'gi'`,
with and without flatnix.

**chiaki-ng.** It is not in the binary cache. Its own build fails in nixpkgs at
this revision with a C compile error in a bundled library.

**MakeMKV.** The vendor replaced the source file of version 2.0.0, so its hash
no longer matches the one in nixpkgs.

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

### Notes on other apps

Minder runs as `com.github.phase1geo.minder`, the ID its package ships.
Flathub renamed the app to `io.github.phase1geo.minder`. flatnix keeps the
old ID with the old entry's permissions ([`updates.md`](updates.md)
section 3), so this is WARN `old-app-id`, not a failure.

The row `org.torproject.torbrowser-launcher` maps through the alias table
to `tor-browser`. The matrix tests Tor Browser itself, not the launcher
that downloads it.

XnView MP is SKIP `not-sandboxed`, because its nixpkgs package ships no
desktop entry and flatnix takes it for a command-line program.
`extraPackagesToWrap` overrides that ([`configuration.md`](configuration.md)).

GPU Screen Recorder, Cameractrls and Snes9x were skipped for the same reason.
Their rows in `apps.json` named the command-line package. They now name the one
with the window.

### Harness mistakes fixed since

The run also showed mistakes of the harness, which are fixed:

- A window with a lot of empty space counted as blank (Text Editor, Solanum,
  Text Pieces and Mixxx).
- The test home lacked `~/.config`, `~/.cache`, `~/.local/share` and
  `~/.local/state`, which every desktop session has. Apps that expect them
  failed in the control run too, so the cause `environment` was wrong.
- A variable that Flathub's entry unsets counted as `wider-than-flathub`,
  although flatnix unsets it too. The two files spell it differently. This was
  the only warning of Telegram, Moonlight and the Epic Games Launcher.

### Notes on other apps

Minder runs as `com.github.phase1geo.minder`, the ID its package ships.
Flathub renamed the app to `io.github.phase1geo.minder`. flatnix keeps the
old ID with the old entry's permissions ([`updates.md`](updates.md)
section 3), so this is WARN `old-app-id`, not a failure.

The row `org.torproject.torbrowser-launcher` maps through the alias table
to `tor-browser`. The matrix tests Tor Browser itself, not the launcher
that downloads it.

XnView MP is SKIP `not-sandboxed`, because its nixpkgs package ships no
desktop entry and flatnix takes it for a command-line program.
`extraPackagesToWrap` overrides that ([`configuration.md`](configuration.md)).

GPU Screen Recorder, Cameractrls and Snes9x were skipped for the same reason.
Their rows in `apps.json` named the command-line package. They now name the one
with the window. GPU Screen Recorder is WARN and Cameractrls is PASS.

Snes9x is FAIL `launch`. The nixpkgs package tells two of its three OpenGL
loaders where libGL is. The third finds it only if an X server is there, so
Snes9x crashes in a Wayland session without one, with and without flatnix.

### Harness mistakes fixed since

The run also showed mistakes of the harness, which are fixed:

- A window with a lot of empty space counted as blank (Text Editor, Solanum,
  Text Pieces and Mixxx).
- The test home lacked `~/.config`, `~/.cache`, `~/.local/share` and
  `~/.local/state`, which every desktop session has. Apps that expect them
  failed in the control run too, so the cause `environment` was wrong.
- A variable that Flathub's entry unsets counted as `wider-than-flathub`,
  although flatnix unsets it too. The two files spell it differently. This was
  the only warning of Telegram, Moonlight and the Epic Games Launcher.

### Notes on other apps

Minder runs as `com.github.phase1geo.minder`, the ID its package ships.
Flathub renamed the app to `io.github.phase1geo.minder`. flatnix keeps the
old ID with the old entry's permissions ([`updates.md`](updates.md)
section 3), so this is WARN `old-app-id`, not a failure.

The row `org.torproject.torbrowser-launcher` maps through the alias table
to `tor-browser`. The matrix tests Tor Browser itself, not the launcher
that downloads it.

XnView MP is SKIP `not-sandboxed`, because its nixpkgs package ships no
desktop entry and flatnix takes it for a command-line program.
`extraPackagesToWrap` overrides that ([`configuration.md`](configuration.md)).

GPU Screen Recorder, Cameractrls and Snes9x were skipped for the same reason.
Their rows in `apps.json` named the command-line package. They now name the one
with the window. GPU Screen Recorder is WARN and Cameractrls is PASS.

Snes9x is FAIL `launch`. The nixpkgs package tells two of its three OpenGL
loaders where libGL is. The third finds it only if the app can reach an X
server. Without one it crashes, with and without flatnix. Flathub's entry has
`wayland` and `fallback-x11`, so it needs the same extra grant as Jan.

### Harness mistakes fixed since

The run also showed mistakes of the harness, which are fixed:

- A window with a lot of empty space counted as blank (Text Editor, Solanum,
  Text Pieces and Mixxx).
- The test home lacked `~/.config`, `~/.cache`, `~/.local/share` and
  `~/.local/state`, which every desktop session has. Apps that expect them
  failed in the control run too, so the cause `environment` was wrong.
- A variable that Flathub's entry unsets counted as `wider-than-flathub`,
  although flatnix unsets it too. The two files spell it differently. This was
  the only warning of Telegram, Moonlight and the Epic Games Launcher.

## The matrix

### Results

| # | app | attr | status | reason | cause | window (s) | display | warnings |
|---|---|---|---|---|---|---|---|---|
| 1 | Firefox<br>`org.mozilla.firefox` | firefox | **PASS** |  |  | 3.4 | Wayland |  |
| 3 | Google Chrome<br>`com.google.Chrome` | google-chrome | **PASS** |  |  | 2.1 | Wayland |  |
| 4 | Discord<br>`com.discordapp.Discord` | discord | **WARN** |  |  | 9.9 | Wayland | chromium-gpu-unusable, coredump, dbus-denials, foreign-window |
| 5 | Brave<br>`com.brave.Browser` | brave | **PASS** |  |  | 4.0 | Wayland |  |
| 7 | Bazaar<br>`io.github.kolunmi.Bazaar` | bazaar | **PASS** |  |  | 2.1 | Wayland |  |
| 8 | Spotify<br>`com.spotify.Client` | spotify | **PASS** |  |  | 3.1 | Wayland |  |
| 9 | KiCad<br>`org.kicad.KiCad` | kicad | **WARN** |  |  | 1.3 | X11 | broad-grant, wider-than-flathub |
| 10 | VLC<br>`org.videolan.VLC` | vlc | **WARN** |  |  | 0.8 | X11 | broad-grant |
| 12 | Steam<br>`com.valvesoftware.Steam` | steam | **FAIL** | window: no window within 60 s; only a message box: zenity 'Steam setup'; zenity 'Error'; ln: failed to create symbolic link '/etc/localtime': Read-only file system \|... | environment |  |  | dbus-denials, wider-than-flathub |
| 13 | Telegram<br>`org.telegram.desktop` | telegram-desktop | **WARN** |  |  | 3.3 | Wayland | wider-than-flathub |
| 14 | OBS Studio<br>`com.obsproject.Studio` | obs-studio | **WARN** |  |  | 2.1 | Wayland | broad-grant |
| 16 | LocalSend<br>`org.localsend.localsend_app` | localsend | **WARN** |  |  | 1.7 | Wayland | gtk-critical |
| 17 | Gear Lever<br>`it.mijorus.gearlever` | gearlever | **WARN** |  |  | 2.0 | Wayland | broad-grant |
| 18 | ONLYOFFICE Desktop Editors<br>`org.onlyoffice.desktopeditors` | onlyoffice-desktopeditors | **PASS** |  |  | 1.4 | X11 |  |
| 19 | Extension Manager<br>`com.mattjakeman.ExtensionManager` | gnome-extension-manager | **PASS** |  |  | 1.5 | Wayland |  |
| 20 | Prism Launcher<br>`org.prismlauncher.PrismLauncher` | prismlauncher | **PASS** |  |  | 0.8 | Wayland |  |
| 21 | PPSSPP<br>`org.ppsspp.PPSSPP` | ppsspp | **WARN** |  |  | 1.3 | X11 | broad-grant |
| 22 | LibreOffice<br>`org.libreoffice.LibreOffice` | libreoffice | **WARN** |  |  | 3.5 | Wayland | broad-grant |
| 23 | qBittorrent<br>`org.qbittorrent.qBittorrent` | qbittorrent | **WARN** |  |  | 1.0 | Wayland | broad-grant |
| 24 | ProtonUp-Qt<br>`net.davidotek.pupgui2` | protonup-qt | **WARN** |  |  | 2.9 | Wayland | dbus-denials |
| 25 | Obsidian<br>`md.obsidian.Obsidian` | obsidian | **WARN** |  |  | 2.8 | Wayland | broad-grant |
| 26 | GNU Image Manipulation Program<br>`org.gimp.GIMP` | gimp | **WARN** |  |  | 1.7 | Wayland | broad-grant, wider-than-flathub |
| 27 | RetroArch<br>`org.libretro.RetroArch` | retroarch | **PASS** |  |  | 3.2 | Wayland |  |
| 30 | Bitwarden Password Manager<br>`com.bitwarden.desktop` | bitwarden-desktop | **WARN** |  |  | 2.1 | Wayland | chromium-gpu-unusable |
| 31 | LibreWolf<br>`io.gitlab.librewolf-community` | librewolf | **PASS** |  |  | 4.6 | Wayland |  |
| 32 | Dolphin Emulator<br>`org.DolphinEmu.dolphin-emu` | dolphin-emu | **WARN** |  |  | 0.7 | X11 | broad-grant |
| 33 | Minder<br>`io.github.phase1geo.minder` | minder | **WARN** |  |  | 2.0 | Wayland | broad-grant, old-app-id |
| 34 | Mission Center<br>`io.missioncenter.MissionCenter` | mission-center | **WARN** |  |  | 2.7 | Wayland | rust-panic |
| 35 | ProtonPlus<br>`com.vysp3r.ProtonPlus` | protonplus | **WARN** |  |  | 2.0 | Wayland | broad-grant, dbus-denials |
| 37 | Proton VPN<br>`com.protonvpn.www` | proton-vpn | **PASS** |  |  | 5.5 | Wayland |  |
| 38 | Chromium Web Browser<br>`org.chromium.Chromium` | chromium | **WARN** |  |  | 3.0 | Wayland | broad-grant |
| 39 | Stremio<br>`com.stremio.Stremio` | stremio-linux-shell | **WARN** |  |  | 4.9 | Wayland | dbus-denials |
| 40 | Protontricks<br>`com.github.Matoking.protontricks` | protontricks | **FAIL** | window: no window within 60 s; only a message box: yad 'Protontricks'; (yad:3): Gtk-WARNING **: 23:28:30.052: Could not find the icon 'yad'. The 'hicolor' theme \| wa... | environment |  |  | wider-than-flathub |
| 42 | FreeTube<br>`io.freetubeapp.FreeTube` | freetube | **PASS** |  |  | 3.2 | Wayland |  |
| 43 | Kdenlive<br>`org.kde.kdenlive` | kdePackages.kdenlive | **WARN** |  |  | 2.1 | Wayland | broad-grant |
| 44 | Whatsie<br>`com.ktechpit.whatsie` | whatsie | **PASS** |  |  | 2.3 | Wayland |  |
| 45 | melonDS<br>`net.kuribo64.melonDS` | melonds | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 46 | Fedora Media Writer<br>`org.fedoraproject.MediaWriter` | mediawriter | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 47 | Epic Games Launcher<br>`com.epicgames.launcher` | epic-games-launcher | **WARN** |  |  | 5.0 | Wayland | wider-than-flathub |
| 49 | xemu<br>`app.xemu.xemu` | xemu | **WARN** |  |  | 1.9 | Wayland | broad-grant, wider-than-flathub |
| 50 | Vesktop<br>`dev.vencord.Vesktop` | vesktop | **PASS** |  |  | 1.4 | Wayland |  |
| 51 | Krita<br>`org.kde.krita` | krita | **WARN** |  |  | 2.0 | X11 | broad-grant, wider-than-flathub |
| 52 | Moonlight<br>`com.moonlight_stream.Moonlight` | moonlight-qt | **WARN** |  |  | 2.2 | Wayland | wider-than-flathub |
| 53 | FreeCAD<br>`org.freecad.FreeCAD` | freecad | **WARN** |  |  | 3.3 | X11 | broad-grant |
| 54 | Tor Browser Launcher<br>`org.torproject.torbrowser-launcher` | tor-browser | **PASS** |  |  | 2.8 | Wayland |  |
| 55 | PeaZip<br>`io.github.peazip.PeaZip` | peazip | **WARN** |  |  | 2.4 | Wayland | broad-grant |
| 56 | KeePassXC<br>`org.keepassxc.KeePassXC` | keepassxc | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 57 | Thunderbird<br>`org.mozilla.thunderbird` | thunderbird | **PASS** |  |  | 3.3 | Wayland |  |
| 58 | Easy Effects<br>`com.github.wwmm.easyeffects` | easyeffects | **PASS** |  |  | 2.9 | Wayland |  |
| 59 | Disk Usage Analyzer<br>`org.gnome.baobab` | baobab | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 61 | Vinegar<br>`org.vinegarhq.Vinegar` | vinegar | **PASS** |  |  | 2.6 | Wayland |  |
| 62 | Blender<br>`org.blender.Blender` | blender | **WARN** |  |  | 3.0 | Wayland | broad-grant |
| 63 | Microsoft Edge<br>`com.microsoft.Edge` | microsoft-edge | **PASS** |  |  | 9.4 | Wayland |  |
| 64 | OrcaSlicer<br>`com.orcaslicer.OrcaSlicer` | orca-slicer | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 65 | ScummVM<br>`org.scummvm.ScummVM` | scummvm | **WARN** |  |  | 1.4 | Wayland | broad-grant, wider-than-flathub |
| 66 | Video Downloader<br>`com.github.unrud.VideoDownloader` | video-downloader | **PASS** |  |  | 2.0 | Wayland |  |
| 67 | PrimeHack<br>`io.github.shiiion.primehack` | dolphin-emu-primehack | **PASS** |  |  | 1.3 | X11 |  |
| 68 | Image Viewer<br>`org.gnome.Loupe` | loupe | **WARN** |  |  | 2.2 | Wayland | broad-grant |
| 70 | ZapZap<br>`com.rtosta.zapzap` | zapzap | **WARN** |  |  | 2.0 | Wayland | foreign-window |
| 72 | Minecraft Bedrock Launcher<br>`io.mrarm.mcpelauncher` | mcpelauncher-ui-qt | **PASS** |  |  | 1.7 | Wayland |  |
| 73 | HandBrake<br>`fr.handbrake.ghb` | handbrake | **WARN** |  |  | 4.9 | Wayland | broad-grant |
| 74 | Signal Desktop<br>`org.signal.Signal` | signal-desktop | **PASS** |  |  | 5.6 | Wayland |  |
| 75 | Calculator<br>`org.gnome.Calculator` | gnome-calculator | **PASS** |  |  | 2.0 | Wayland |  |
| 76 | Jellyfin Desktop<br>`org.jellyfin.JellyfinDesktop` | jellyfin-desktop | **PASS** |  |  | 1.5 | Wayland |  |
| 77 | Camera<br>`org.gnome.Snapshot` | snapshot | **FAIL** | blank: window blank: #222226 covers 99.8%, 82 colours | environment | 4.6 | Wayland |  |
| 78 | Audacity<br>`org.audacityteam.Audacity` | audacity | **WARN** |  |  | 1.3 | X11 | broad-grant |
| 79 | Ryujinx (Ryubing)<br>`app.ryujinx.Ryujinx` | ryubing | **WARN** |  |  | 5.7 | X11 | broad-grant |
| 80 | Pinta<br>`com.github.PintaProject.Pinta` | pinta | **PASS** |  |  | 3.4 | Wayland |  |
| 81 | Video Player<br>`org.gnome.Showtime` | showtime | **PASS** |  |  | 3.3 | Wayland |  |
| 82 | Document Viewer<br>`org.gnome.Papers` | papers | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 83 | Impression<br>`io.gitlab.adhami3310.Impression` | impression | **PASS** |  |  | 2.7 | Wayland |  |
| 84 | Zoom<br>`us.zoom.Zoom` | zoom-us | **WARN** |  |  | 7.1 | X11 | coredump, wider-than-flathub |
| 86 | Thunderbird ESR<br>`org.mozilla.thunderbird_esr` | thunderbird-esr | **PASS** |  |  | 3.3 | Wayland |  |
| 88 | Inkscape<br>`org.inkscape.Inkscape` | inkscape | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 90 | PCSX2<br>`net.pcsx2.PCSX2` | pcsx2 | **PASS** |  |  | 1.6 | Wayland |  |
| 91 | Shortwave<br>`de.haeckerfelix.Shortwave` | shortwave | **PASS** |  |  | 4.8 | Wayland |  |
| 94 | Warehouse<br>`io.github.flattool.Warehouse` | warehouse | **FAIL** | launch: exited before a window: exit-code, 1 status 1; Traceback (most recent call last): \| File "/nix/store/lz5s1jrhwd4x1avkm0a3060z9q1hsdai-warehouse-2.2.0/bin/.wa... | environment |  |  | python-traceback |
| 95 | PDF Arranger<br>`com.github.jeromerobert.pdfarranger` | pdfarranger | **WARN** |  |  | 1.5 | Wayland | broad-grant |
| 98 | chiaki-ng<br>`io.github.streetpea.Chiaki4deck` | chiaki-ng | **FAIL** | build: realise: f_complete.dir/gf-complete/src/gf_general.c.o        > [ 12%] Building C object third-party/CMakeFiles/gf_complete.dir/gf-complete/src/gf_cpu.c.o   ... | environment |  |  |  |
| 99 | Faugus<br>`io.github.Faugus.faugus-launcher` | faugus-launcher | **WARN** |  |  | 2.0 | Wayland | broad-grant, dbus-denials |
| 101 | Ungoogled Chromium<br>`io.github.ungoogled_software.ungoogled_chromium` | ungoogled-chromium | **PASS** |  |  | 2.3 | Wayland |  |
| 105 | WPS Office<br>`com.wps.Office` | wpsoffice | **PASS** |  |  | 1.5 | X11 |  |
| 107 | Parabolic<br>`org.nickvision.tubeconverter` | parabolic | **PASS** |  |  | 2.6 | Wayland |  |
| 108 | Text Editor<br>`org.gnome.TextEditor` | gnome-text-editor | **FAIL** | blank: window blank: #ffffff covers 99.0%, 146 colours | environment | 2.2 | Wayland | broad-grant |
| 109 | Remmina<br>`org.remmina.Remmina` | remmina | **WARN** |  |  | 0.8 | Wayland | broad-grant, dbus-denials, gtk-critical |
| 110 | VacuumTube<br>`rocks.shy.VacuumTube` | vacuum-tube | **PASS** |  |  | 2.3 | Wayland |  |
| 113 | Okular<br>`org.kde.okular` | kdePackages.okular | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 115 | Shotcut<br>`org.shotcut.Shotcut` | shotcut | **WARN** |  |  | 2.2 | Wayland | broad-grant |
| 116 | Vivaldi<br>`com.vivaldi.Vivaldi` | vivaldi | **FAIL** | window: no window within 90 s; ...er cURL nor Wget is installed; aborting \| bwrap: Can't chdir to /app: No such file or directory \| [1227/233032.924208:ERROR:chromiu... | environment |  |  | bwrap, coredump |
| 117 | Weather<br>`org.gnome.Weather` | gnome-weather | **FAIL** | launch: exited before a window: exit-code, 1 status 127; flatnix-run[org.gnome.Weather]: gapplication: command not found in command.path; control run failed: command... | unknown |  |  | flatnix-run |
| 118 | Clocks<br>`org.gnome.clocks` | gnome-clocks | **PASS** |  |  | 2.3 | Wayland |  |
| 120 | Logseq<br>`com.logseq.Logseq` | logseq | **FAIL** | mapping: matched org.flatnix.logseq-og via synthesized (source strict), expected com.logseq.Logseq from Flathub |  |  |  |  |
| 121 | Portal for Teams<br>`com.github.IsmaelMartinez.teams_for_linux` | teams-for-linux | **WARN** |  |  | 5.2 | Wayland | broad-grant, chromium-gpu-unusable, coredump |
| 122 | DistroShelf<br>`com.ranfdev.DistroShelf` | distroshelf | **WARN** |  |  | 2.7 | Wayland | dbus-denials |
| 123 | Foliate<br>`com.github.johnfactotum.Foliate` | foliate | **PASS** |  |  | 2.1 | Wayland |  |
| 125 | PrusaSlicer<br>`com.prusa3d.PrusaSlicer` | prusa-slicer | **FAIL** | crashed: the app exited (exit-code, 1 status 139) within 10 s of its window | flatnix | 2.6 | X11 | coredump, gobject-critical |
| 127 | Planify<br>`io.github.alainm23.planify` | planify | **WARN** |  |  | 2.7 | Wayland | gio-critical |
| 129 | Maps<br>`org.gnome.Maps` | gnome-maps | **PASS** |  |  | 3.3 | Wayland |  |
| 130 | Alpaca<br>`com.jeffser.Alpaca` | alpaca | **WARN** |  |  | 11.3 | Wayland | gtk-critical |
| 133 | Calendar<br>`org.gnome.Calendar` | gnome-calendar | **PASS** |  |  | 3.3 | Wayland |  |
| 134 | ISO Image Writer<br>`org.kde.isoimagewriter` | kdePackages.isoimagewriter | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 137 | Rufin<br>`app.rufin.rufin` | rufin | **PASS** |  |  | 3.3 | Wayland |  |
| 138 | LM Studio<br>`ai.lmstudio.lm-studio` | lmstudio | **PASS** |  |  | 16.1 | Wayland |  |
| 139 | GNOME Network Displays<br>`org.gnome.NetworkDisplays` | gnome-network-displays | **PASS** |  |  | 2.6 | Wayland |  |
| 140 | Gradia<br>`be.alexandervanhee.gradia` | gradia | **PASS** |  |  | 5.2 | Wayland |  |
| 141 | Deskflow<br>`org.deskflow.deskflow` | deskflow | **PASS** |  |  | 0.8 | Wayland |  |
| 142 | mpv<br>`io.mpv.Mpv` | mpv | **WARN** |  |  | 3.0 | Wayland | broad-grant, wider-than-flathub |
| 143 | Fonts<br>`org.gnome.font-viewer` | gnome-font-viewer | **PASS** |  |  | 1.4 | Wayland |  |
| 145 | Document Scanner<br>`org.gnome.SimpleScan` | simple-scan | **PASS** |  |  | 2.0 | Wayland |  |
| 146 | calibre<br>`com.calibre_ebook.calibre` | calibre | **WARN** |  |  | 2.0 | Wayland | broad-grant |
| 147 | Flameshot<br>`org.flameshot.Flameshot` | flameshot | **FAIL** | window: no window within 60 s | environment |  |  |  |
| 148 | Anki<br>`net.ankiweb.Anki` | anki | **PASS** |  |  | 2.0 | Wayland |  |
| 149 | ytDownloader<br>`io.github.aandrew_me.ytdn` | ytdownloader | **FAIL** | window: no window within 90 s; [2:1227/233136.278653:ERROR:content/browser/gpu/gpu_process_host.cc:1029] GPU process launch failed: error_code=1002 \| [2:1227/233136.... | environment |  |  | chromium-gpu-unusable, coredump |
| 151 | Proton Mail<br>`me.proton.Mail` | protonmail-desktop | **FAIL** | mapping: matched org.flatnix.protonmail-desktop via synthesized (source strict), expected me.proton.Mail from Flathub |  |  |  |  |
| 152 | Audio Player<br>`org.gnome.Decibels` | decibels | **PASS** |  |  | 2.0 | Wayland |  |
| 153 | Xournal++<br>`com.github.xournalpp.xournalpp` | xournalpp | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 155 | Characters<br>`org.gnome.Characters` | gnome-characters | **PASS** |  |  | 2.0 | Wayland |  |
| 156 | MakeMKV<br>`com.makemkv.MakeMKV` | makemkv | **FAIL** | build: realise: alrvn0qis284a055-makemkv-oss-2.0.0.tar.gz.drv':          specified: sha256-Q1MWstIZ60jIgFJlV63dB2tfXm3lFxQkx2UfnKyVsWE=             got:    sha256-N... | environment |  |  |  |
| 158 | Haruna<br>`org.kde.haruna` | haruna | **WARN** |  |  | 2.0 | Wayland | broad-grant |
| 159 | OpenCode<br>`ai.opencode.opencode` | opencode-desktop | **WARN** |  |  | 4.0 | Wayland | chromium-gpu-unusable, coredump |
| 164 | FileZilla<br>`org.filezillaproject.Filezilla` | filezilla | **WARN** |  |  | 1.8 | Wayland | broad-grant |
| 165 | DBeaver Community<br>`io.dbeaver.DBeaverCommunity` | dbeaver-bin | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 166 | Arduino IDE v2<br>`cc.arduino.IDE2` | arduino-ide | **FAIL** | mapping: matched org.flatnix.arduino-ide via synthesized (source strict), expected cc.arduino.IDE2 from Flathub |  |  |  |  |
| 167 | Azahar<br>`org.azahar_emu.Azahar` | azahar | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 168 | Déjà Dup Backups<br>`org.gnome.DejaDup` | deja-dup | **WARN** |  |  | 2.6 | Wayland | broad-grant |
| 169 | Contacts<br>`org.gnome.Contacts` | gnome-contacts | **FAIL** | launch: exited before a window: success, 0 status 0; flatnix-run[org.gnome.Contacts]: warning: Unable to resolve bind mount destination parent directo...; ...ulkan: ... | environment |  |  | flatnix-run |
| 172 | Podman Desktop<br>`io.podman_desktop.PodmanDesktop` | podman-desktop | **WARN** |  |  | 3.4 | X11 | broad-grant, dbus-denials, sandbox-unverified |
| 173 | Strawberry Music Player<br>`org.strawberrymusicplayer.strawberry` | strawberry | **PASS** |  |  | 2.8 | Wayland |  |
| 174 | Godot Engine<br>`org.godotengine.Godot` | godot | **WARN** |  |  | 1.3 | X11 | broad-grant |
| 176 | XClicker<br>`xyz.xclicker.xclicker` | xclicker | **PASS** |  |  | 0.7 | X11 |  |
| 179 | File Roller<br>`org.gnome.FileRoller` | file-roller | **WARN** |  |  | 2.0 | Wayland | broad-grant |
| 180 | Jan<br>`ai.jan.Jan` | jan | **FAIL** | mapping: matched org.flatnix.jan via synthesized (source strict), expected ai.jan.Jan from Flathub |  |  |  |  |
| 183 | Nextcloud Desktop Client<br>`com.nextcloud.desktopclient.nextcloud` | nextcloud-client | **WARN** |  |  | 1.9 | Wayland | broad-grant |
| 185 | Connections<br>`org.gnome.Connections` | gnome-connections | **PASS** |  |  | 1.8 | Wayland |  |
| 187 | Authenticator<br>`com.belmoussaoui.Authenticator` | authenticator | **PASS** |  |  | 6.4 | Wayland |  |
| 189 | Ignition<br>`io.github.flattool.Ignition` | ignition | **FAIL** | launch: exited before a window: exit-code, 1 status 1; flatnix-run[io.github.flattool.Ignition]: warning: Not sharing "/nix/store" with sandbox: Path "/...; ...5: Mo... | environment |  |  | flatnix-run |
| 190 | Proton Pass<br>`me.proton.Pass` | proton-pass | **PASS** |  |  | 2.0 | Wayland |  |
| 191 | Plex<br>`tv.plex.PlexDesktop` | plex-desktop | **PASS** |  |  | 2.2 | X11 |  |
| 192 | Gwenview<br>`org.kde.gwenview` | kdePackages.gwenview | **WARN** |  |  | 1.5 | Wayland | broad-grant |
| 193 | Space Cadet Pinball<br>`com.github.k4zmu2a.spacecadetpinball` | space-cadet-pinball | **PASS** |  |  | 1.7 | Wayland |  |
| 196 | Mullvad Browser<br>`net.mullvad.MullvadBrowser` | mullvad-browser | **PASS** |  |  | 3.4 | Wayland |  |
| 197 | Filelight<br>`org.kde.filelight` | kdePackages.filelight | **PASS** |  |  | 2.3 | Wayland |  |
| 198 | SuperTuxKart<br>`net.supertuxkart.SuperTuxKart` | supertuxkart | **PASS** |  |  | 1.0 | Wayland |  |
| 199 | Upscayl<br>`org.upscayl.Upscayl` | upscayl | **FAIL** | launch: exited before a window: exit-code, 1 status 139; ...vail/49-sansserif.conf", line 42: invalid constant used : math \| [2:1227/233315.845569:ERROR:ozone_platfo... | flatnix |  |  | coredump |
| 200 | Rosalie's Mupen GUI<br>`com.github.Rosalie241.RMG` | rmg | **PASS** |  |  | 0.7 | X11 |  |
| 201 | Slack<br>`com.slack.Slack` | slack | **PASS** |  |  | 2.7 | Wayland |  |
| 202 | Pika Backup<br>`org.gnome.World.PikaBackup` | pika-backup | **WARN** |  |  | 1.4 | Wayland | broad-grant, flatnix-run, wider-than-flathub |
| 204 | Kooha<br>`io.github.seadve.Kooha` | kooha | **PASS** |  |  | 3.0 | Wayland |  |
| 205 | Joplin<br>`net.cozic.joplin_desktop` | joplin-desktop | **PASS** |  |  | 10.6 | Wayland |  |
| 206 | Kate<br>`org.kde.kate` | kdePackages.kate | **WARN** |  |  | 1.3 | Wayland | broad-grant |
| 208 | osu!<br>`sh.ppy.osu` | osu-lazer | **PASS** |  |  | 4.7 | Wayland |  |
| 209 | Celluloid<br>`io.github.celluloid_player.Celluloid` | celluloid | **PASS** |  |  | 2.6 | Wayland |  |
| 211 | darktable<br>`org.darktable.Darktable` | darktable | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 212 | Flycast<br>`org.flycast.Flycast` | flycast | **WARN** |  |  | 1.0 | Wayland | broad-grant |
| 213 | Goverlay<br>`io.github.benjamimgois.goverlay` | goverlay | **PASS** |  |  | 2.6 | Wayland |  |
| 215 | LosslessCut<br>`no.mifi.losslesscut` | losslesscut | **PASS** |  |  | 3.5 | Wayland |  |
| 216 | Trayscale<br>`dev.deedles.Trayscale` | trayscale | **PASS** |  |  | 2.0 | Wayland |  |
| 217 | WiVRn server<br>`io.github.wivrn.wivrn` | wivrn | **PASS** |  |  | 1.5 | Wayland |  |
| 218 | Eden<br>`dev.eden_emu.eden` | eden | **PASS** |  |  | 1.4 | Wayland |  |
| 223 | Refine<br>`page.tesk.Refine` | refine | **FAIL** | launch: exited before a window: exit-code, 1 status 1; ...re/b27pfnr0b9d0xqjfasrh6nr0lwpfp4zl-python3-3.14.10/lib/python3.14/pathlib/__init__.py", line 490, in relat... | flatnix |  |  | dbus-denials, python-traceback |
| 224 | Raspberry Pi Imager<br>`org.raspberrypi.rpi-imager` | rpi-imager | **PASS** |  |  | 1.7 | Wayland |  |
| 225 | Greenlight<br>`io.github.unknownskl.greenlight` | greenlight-stream | **PASS** |  |  | 2.2 | Wayland |  |
| 226 | Element<br>`im.riot.Riot` | element-desktop | **WARN** |  |  | 2.0 | Wayland | wider-than-flathub |
| 230 | draw.io<br>`com.jgraph.drawio.desktop` | drawio | **PASS** |  |  | 3.0 | Wayland |  |
| 231 | KCalc<br>`org.kde.kcalc` | kdePackages.kcalc | **PASS** |  |  | 0.7 | Wayland |  |
| 232 | NAPS2<br>`com.naps2.Naps2` | naps2 | **PASS** |  |  | 2.1 | Wayland |  |
| 233 | Cine<br>`io.github.diegopvlk.Cine` | cine | **PASS** |  |  | 3.8 | Wayland |  |
| 234 | FurMark<br>`com.geeks3d.furmark` | furmark | **FAIL** | launch: exited before a window: exit-code, 1 status 139; sh: line 1: grep: command not found \| sh: line 1: grep: command not found \| sh: line 1: grep: command not fo... | flatnix |  |  | coredump |
| 235 | Railway<br>`de.schmidhuberj.DieBahn` | diebahn | **WARN** |  |  | 2.6 | Wayland | gtk-critical |
| 236 | Popsicle<br>`com.system76.Popsicle` | popsicle | **PASS** |  |  | 0.9 | Wayland |  |
| 237 | Apostrophe<br>`org.gnome.gitlab.somas.Apostrophe` | apostrophe | **WARN** |  |  | 4.0 | Wayland | broad-grant |
| 238 | Postman<br>`com.getpostman.Postman` | postman | **FAIL** | launch: exited before a window: exit-code, 1 status 139; ...Y \| [2:1227/233649.662401:ERROR:src/ui/aura/env.cc:257] The platform failed to initialize.  Exiting. \| [1... | flatnix |  |  | coredump |
| 240 | Luanti<br>`org.luanti.luanti` | luanti | **PASS** |  |  | 1.7 | Wayland |  |
| 241 | Blanket<br>`com.rafaelmardojai.Blanket` | blanket | **PASS** |  |  | 3.2 | Wayland |  |
| 242 | KolourPaint<br>`org.kde.kolourpaint` | kdePackages.kolourpaint | **WARN** |  |  | 1.5 | Wayland | broad-grant |
| 243 | Cemu<br>`info.cemu.Cemu` | cemu | **WARN** |  |  | 0.9 | Wayland | broad-grant |
| 245 | Czkawka<br>`com.github.qarmin.czkawka` | czkawka | **WARN** |  |  | 2.7 | Wayland | broad-grant |
| 247 | JamesDSP<br>`me.timschneeberger.jdsp4linux` | jamesdsp | **PASS** |  |  | 1.4 | Wayland |  |
| 250 | Text Pieces<br>`io.gitlab.liferooter.TextPieces` | textpieces | **FAIL** | blank: window blank: #ffffff covers 99.8%, 135 colours | environment | 3.6 | Wayland |  |
| 251 | mGBA<br>`io.mgba.mGBA` | mgba | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 252 | Tweaks<br>`dev.edfloreshz.CosmicTweaks` | cosmic-ext-tweaks | **PASS** |  |  | 1.6 | Wayland |  |
| 253 | OpenShot Video Editor<br>`org.openshot.OpenShot` | openshot-qt | **WARN** |  |  | 4.5 | Wayland | broad-grant |
| 254 | Extensions<br>`org.gnome.Extensions` | gnome-extensions-app | **WARN** |  |  | 1.4 | Wayland | dbus-denials |
| 256 | GeoGebra<br>`org.geogebra.GeoGebra` | geogebra | **FAIL** | launch: exited before a window: exit-code, 1 status 10; ...it>(Unknown Source) \| at org.geogebra.desktop.gui.a.c.b(Unknown Source) \| at org.geogebra.desktop.GeoGebra... | environment |  |  |  |
| 257 | Viber<br>`com.viber.Viber` | viber | **PASS** |  |  | 2.1 | Wayland |  |
| 258 | Threema Beta<br>`ch.threema.threema-desktop` | threema-desktop | **FAIL** | mapping: matched org.flatnix.threema-desktop via synthesized (source strict), expected ch.threema.threema-desktop from Flathub |  |  |  |  |
| 259 | Drawing<br>`com.github.maoschanz.drawing` | drawing | **PASS** |  |  | 1.5 | Wayland |  |
| 260 | Parsec<br>`com.parsecgaming.parsec` | parsec-bin | **PASS** |  |  | 2.2 | X11 |  |
| 262 | Cryptomator<br>`org.cryptomator.Cryptomator` | cryptomator | **WARN** |  |  | 4.5 | X11 | broad-grant |
| 264 | GCompris<br>`org.kde.gcompris` | gcompris | **PASS** |  |  | 2.1 | Wayland |  |
| 266 | KPatience<br>`org.kde.kpat` | kdePackages.kpat | **PASS** |  |  | 1.4 | Wayland |  |
| 269 | Karere<br>`io.github.tobagin.karere` | karere | **WARN** |  |  | 3.1 | Wayland | dbus-denials, foreign-window |
| 270 | Enroll<br>`org.cosmic_utils.enroll` | enroll | **PASS** |  |  | 0.8 | Wayland |  |
| 271 | Mousam<br>`io.github.amit9838.mousam` | mousam | **PASS** |  |  | 3.9 | Wayland |  |
| 272 | Upscaler<br>`io.gitlab.theevilskeleton.Upscaler` | upscaler | **PASS** |  |  | 3.5 | Wayland |  |
| 273 | Notepad Next<br>`com.github.dail8859.NotepadNext` | notepad-next | **WARN** |  |  | 1.0 | Wayland | broad-grant |
| 275 | KTailctl<br>`org.fkoehler.KTailctl` | ktailctl | **PASS** |  |  | 4.5 | Wayland |  |
| 279 | digiKam<br>`org.kde.digikam` | digikam | **WARN** |  |  | 2.2 | Wayland | broad-grant |
| 280 | Sticky Notes<br>`com.vixalien.sticky` | sticky-notes | **PASS** |  |  | 2.0 | Wayland |  |
| 281 | Video Trimmer<br>`org.gnome.gitlab.YaLTeR.VideoTrimmer` | video-trimmer | **PASS** |  |  | 2.9 | Wayland |  |
| 282 | Amberol<br>`io.bassi.Amberol` | amberol | **PASS** |  |  | 2.6 | Wayland |  |
| 283 | MusicBrainz Picard<br>`org.musicbrainz.Picard` | picard | **WARN** |  |  | 2.7 | Wayland | broad-grant |
| 284 | Mango Juice<br>`io.github.radiolamp.mangojuice` | mangojuice | **WARN** |  |  | 3.0 | Wayland | broad-grant |
| 285 | Ark<br>`org.kde.ark` | kdePackages.ark | **WARN** |  |  | 1.3 | Wayland | broad-grant |
| 286 | Evolution<br>`org.gnome.Evolution` | evolution | **PASS** |  |  | 1.6 | Wayland |  |
| 287 | Tauon<br>`com.github.taiko2k.tauonmb` | tauon | **PASS** |  |  | 0.8 | Wayland |  |
| 288 | Mixxx DJ Software<br>`org.mixxx.Mixxx` | mixxx | **FAIL** | blank: window blank: #202020 covers 99.5%, 100 colours; the control run could not start the command without flatnix (exit-code, 1 status 127) | unknown | 1.7 | Wayland | foreign-window |
| 289 | RazerGenie<br>`xyz.z3ntu.razergenie` | razergenie | **PASS** |  |  | 0.8 | Wayland |  |
| 290 | Solanum<br>`org.gnome.Solanum` | gnome-solanum | **FAIL** | blank: window blank: #fafafb covers 99.3%, 187 colours | environment | 5.0 | Wayland |  |
| 291 | Readest<br>`com.bilingify.readest` | readest | **WARN** |  |  | 3.3 | X11 | coredump |
| 292 | Newsflash<br>`io.gitlab.news_flash.NewsFlash` | newsflash | **PASS** |  |  | 4.9 | Wayland |  |
| 294 | MAME<br>`org.mamedev.MAME` | mame | **WARN** |  |  | 2.2 | Wayland | broad-grant |
| 295 | Collabora Office<br>`com.collaboraoffice.Office` | collabora-desktop | **WARN** |  |  | 3.4 | Wayland | dbus-denials |
| 296 | Aisleriot Solitaire<br>`org.gnome.Aisleriot` | aisleriot | **PASS** |  |  | 0.8 | Wayland |  |
| 297 | GDevelop<br>`io.gdevelop.ide` | gdevelop | **FAIL** | launch: exited before a window: exit-code, 1 status 139; ... socket /run/dbus/system_bus_socket: No such file or directory \| [2:1227/232329.736541:ERROR:ozone_platfo... | flatnix |  |  | coredump |
| 299 | Ardour<br>`org.ardour.Ardour` | ardour | **WARN** |  |  | 1.5 | X11 | broad-grant |
| 300 | Brasero<br>`org.gnome.Brasero` | brasero | **WARN** |  |  | 1.4 | Wayland | broad-grant, wider-than-flathub |

### Skipped

**attr-error** (2)

- 261. `org.zotero.Zotero`: does not evaluate (broken, insecure, or not supported on x86_64-linux)
- 277. `com.jetbrains.PyCharm-Community`: does not evaluate (broken, insecure, or not supported on x86_64-linux)

**build-budget-exceeded** (1)

- 188. `net.rpcs3.RPCS3`: building rpcs3-0.0.43-unstable-2026-11-25 took over 600 s

**no-window** (5)

- 60. `org.fcitx.Fcitx5`: an input method daemon (nixpkgs fcitx5): it opens no window of its own
- 69. `com.supermodel3.Supermodel`: a command-line arcade emulator (nixpkgs supermodel): it opens a window only for a ROM set given as an argument
- 71. `org.winehq.Wine`: a compatibility layer (nixpkgs wine): `wine` alone opens no window, and it is a console application on Flathub
- 89. `dev.lizardbyte.app.Sunshine`: a game streaming server (nixpkgs sunshine) configured through a web interface: it opens no window
- 203. `org.jellyfin.JellyfinServer`: a media server (nixpkgs jellyfin) with a web interface: it opens no window

**not-in-binary-cache** (4)

- 41. `com.bambulab.BambuStudio`: would build wxwidgets-3.1.7
- 48. `com.rustdesk.RustDesk`: would build libsciter-4.4.8.23-bis
- 102. `com.modrinth.ModrinthApp`: would build gradle-9.9.3
- 267. `org.freac.freac`: would build faac-1.50

**not-in-nixpkgs** (43)

- 2. `org.vinegarhq.Sober`: no nixpkgs package (proprietary, distributed only on Flathub)
- 15. `com.github.tchx84.Flatseal`: no nixpkgs package (a Flatpak permission editor)
- 36. `app.zen_browser.zen`: no nixpkgs package (packaged in third-party flakes only)
- 85. `io.github.linx_systems.ClamUI`: no nixpkgs package
- 92. `com.mojang.Minecraft`: the nixpkgs launcher was removed (minecraft throws), so Prism Launcher is tested instead under its own ID
- 97. `ru.linux_gaming.PortProton`: no nixpkgs package
- 100. `io.github.jeffshee.Hidamari`: no nixpkgs package
- 103. `com.fightcade.Fightcade`: no nixpkgs package
- 112. `org.jdownloader.JDownloader`: no nixpkgs package
- 119. `com.opera.opera-gx`: no nixpkgs package
- 131. `com.opera.Opera`: opera was removed from nixpkgs in May 2025
- 132. `net.retrodeck.retrodeck`: no nixpkgs package
- 135. `com.overwolf.curseforge`: no nixpkgs package
- 144. `net.waterfox.waterfox`: no nixpkgs package
- 150. `io.github.cosmic_utils.camera`: no nixpkgs package
- 157. `space.bigrat.mocktail`: no nixpkgs package
- 160. `org.freedownloadmanager.Manager`: no nixpkgs package
- 163. `eu.betterbird.Betterbird`: no nixpkgs package
- 170. `io.github.giantpinkrobots.bootqt`: no nixpkgs package
- 171. `com.ktechpit.ultimate-media-downloader`: no nixpkgs package
- 178. `org.quadrahq.Quadra`: no nixpkgs package
- 181. `com.valvesoftware.SteamLink`: no nixpkgs package
- 182. `org.duckstation.DuckStation`: duckstation was removed from nixpkgs in March 2026, as its authors asked
- 184. `com.warlordsoftwares.youtube-downloader-4ktube`: no nixpkgs package
- 186. `net.mkiol.SpeechNote`: no nixpkgs package
- 194. `com.surfshark.Surfshark`: no nixpkgs package
- 207. `app.fluxer.Fluxer`: no nixpkgs package
- 210. `one.ablaze.floorp`: floorp-bin was removed from nixpkgs in November 2026
- 214. `com.ktechpit.red`: no nixpkgs package (`red` there is a programming language)
- 219. `io.gitlab.secu_design.usb-imager`: no nixpkgs package
- 221. `ru.yandex.Browser`: no nixpkgs package
- 222. `org.desktop_plus.desktop-plus`: no nixpkgs package
- 227. `org.waywallen.waywallen`: no nixpkgs package
- 228. `com.play0ad.zeroad`: zeroad was removed from nixpkgs in November 2026
- 229. `ch.tlaun.TL`: no nixpkgs package
- 239. `com.adobe.Reader`: adobe-reader was removed from nixpkgs (`reader` there is another program)
- 246. `io.github.catpieleaf.Stud`: no nixpkgs package
- 249. `io.github.db_mobile.resonance`: no nixpkgs package (`resonance` there is a music player)
- 263. `org.dupot.easyflatpak`: no nixpkgs package
- 265. `org.turbowarp.TurboWarp`: no nixpkgs package
- 268. `io.github.wiiznokes.fan-control`: no nixpkgs package
- 276. `dev.fredol.open-tv`: no nixpkgs package
- 293. `io.github.heathcliff26.turbo-clicker`: no nixpkgs package

**not-sandboxed** (28)

- 6. `com.usebottles.bottles`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 11. `com.heroicgameslauncher.hgl`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 28. `net.lutris.Lutris`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 29. `com.visualstudio.code`: flatnix does not sandbox it by default (lib/data/excludes.json): editor/IDE used as a CLI or development tool: needs host toolchains and files
- 87. `net.nokyan.Resources`: the wrapper build passed it through unsandboxed: system-component:share/polkit-1/actions
- 93. `com.vscodium.codium`: flatnix does not sandbox it by default (lib/data/excludes.json): editor/IDE used as a CLI or development tool: needs host toolchains and files
- 96. `io.github.ilya_zlobintsev.LACT`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
- 104. `tv.kodi.Kodi`: the wrapper build passed it through unsandboxed: system-component:share/wayland-sessions
- 106. `com.dec05eba.gpu_screen_recorder`: the wrapper build passed it through unsandboxed: no-gui-entry
- 111. `org.gnome.Boxes`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
- 114. `org.gnome.Firmware`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
- 124. `org.openrgb.OpenRGB`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
- 126. `org.kde.konsole`: flatnix does not sandbox it by default (lib/data/excludes.json): terminal emulator: its children are the user's shells and must not inherit a sandbox
- 128. `com.anydesk.Anydesk`: the wrapper build passed it through unsandboxed: system-component:lib/systemd/system
- 136. `org.kde.dolphin`: flatnix does not sandbox it by default (lib/data/excludes.json): file manager: needs the whole host filesystem and launches other apps
- 154. `org.gnome.Logs`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
- 161. `io.github.thetumultuousunicornofdarkness.cpu-x`: the wrapper build passed it through unsandboxed: system-component:share/polkit-1/actions
- 162. `com.google.AndroidStudio`: flatnix does not sandbox it by default (lib/data/excludes.json): editor/IDE used as a CLI or development tool: needs host toolchains and files
- 175. `dev.zed.Zed`: flatnix does not sandbox it by default (lib/data/excludes.json): editor/IDE used as a CLI or development tool: needs host toolchains and files
- 177. `org.virt_manager.virt-manager`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
- 195. `com.xnview.XnViewMP`: the wrapper build passed it through unsandboxed: no-gui-entry
- 220. `com.transmissionbt.Transmission`: the wrapper build passed it through unsandboxed: system-component:lib/systemd/system
- 244. `io.github.pwr_solaar.solaar`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
- 248. `org.mozilla.vpn`: the wrapper build passed it through unsandboxed: system-component:share/dbus-1/system-services
- 255. `org.bleachbit.BleachBit`: the wrapper build passed it through unsandboxed: system-component:share/polkit-1/actions
- 274. `hu.irl.cameractrls`: the wrapper build passed it through unsandboxed: no-gui-entry
- 278. `org.x.Warpinator`: the wrapper build passed it through unsandboxed: system-component:share/polkit-1/actions
- 298. `com.snes9x.Snes9x`: the wrapper build passed it through unsandboxed: no-gui-entry
