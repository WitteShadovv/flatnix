# App matrix: results of the first full run

The first run of the app matrix ([`app-matrix.md`](app-matrix.md)) over
Flathub's 100 most installed apps, on 2026-12-18, on GitHub Actions:
<https://github.com/WitteShadovv/flatnix/actions/runs/50295729347>
(flatnix `c66173905986`, the feature branch of the matrix; nixpkgs
`a349d4b3ce42`, the flake lock; the Flathub database of 2026-12-14). The
weekly workflow keeps the newer results in its `app-matrix-results`
artifact; this file is the record of where the matrix started.

## Summary

- 80 of the 100 apps were tested: 19 PASS, 49 WARN, 12 FAIL, no ERROR.
- 20 were skipped: 7 have no nixpkgs package, 4 open no window, 2 would
  compile a library, and 7 are apps flatnix does not sandbox by default
  (its builtin excludes, and one package the wrapper build passes
  through).
- Most WARNs are information: 29 apps can see the canary files because
  their Flathub permissions grant `home` or `host` (`broad-grant`), and
  25 make D-Bus calls their proxy filters (`dbus-denials`), such as
  RealtimeKit or the accessibility bus.

## The failures

| app | verdict | caused by | evidence |
|---|---|---|---|
| Zoom | FAIL profile | flatnix | flatnix-run rejects the profile flatnix-mkprofile wrote: `unknown field kept` in `match.dropped`. flatnix-mkprofile records there which tray names it kept from a bus-name wildcard it dropped; the launcher's profile reader does not know the field, so the app cannot start at all. |
| ONLYOFFICE | FAIL launch | flatnix | `bwrap: execvp .../onlyoffice-desktopeditors-10.0.0/bin/onlyoffice-desktopeditors: No such file or directory` on both attempts; the same command without flatnix opens its window. The package is a `buildFHSEnv` launcher, and the program the sandbox starts is not inside it. |
| PPSSPP | FAIL launch | flatnix (the default X11 policy) | `Unable to initialize SDL: x11 not available` on both attempts; without flatnix it starts. Its Flathub entry lists `x11` and `wayland`, the `wayland-preferred` policy turns `x11` into `fallback-x11`, and this SDL build tries X11 first. |
| RetroArch | FAIL launch | flatnix, not yet explained | exit status 139 (a segmentation fault, with a core dump) on both attempts of this run; without flatnix it starts. In the run before it passed. Needs a reproduction before it can be called a flatnix bug or an app bug. |
| ProtonUp-Qt, Epic Games Launcher, OrcaSlicer | FAIL mapping | flatnix's alias table | the wrapper got a strict profile with a synthesized ID (`org.flatnix.protonup-qt` and so on): nothing in the package names its Flathub ID, and `lib/data/aliases.json` has no entry for it. A user gets the strict profile instead of Flathub's permissions. |
| Minder | FAIL mapping | flatnix (an app renamed on Flathub) | the package's metainfo has the app's old ID `com.github.phase1geo.minder`, which is still in the Flathub database; Flathub's current ID is `io.github.phase1geo.minder`. |
| Thunderbird ESR | FAIL mapping | flatnix's alias table | `thunderbird-esr` has the pname of `thunderbird`, so it gets `org.mozilla.thunderbird`. Both have the same Flathub permissions; only the app ID differs. |
| Snapshot (Camera) | FAIL blank | environment | the window shows only a spinner on a dark background while it looks for a camera (99.8 % one colour); the control run without flatnix is just as blank. The test VM has no camera. |
| Warehouse | FAIL launch | the nixpkgs package | `ModuleNotFoundError: No module named 'gi'` with and without flatnix. |
| chiaki-ng | FAIL build | the nixpkgs package | not in the binary cache, and its own build fails in nixpkgs at this revision (a C compile error in a bundled library). |

The harness's own mistakes the first full run showed are fixed in the
same change: apps flatnix does not sandbox were reported as FAIL profile
(they are SKIP `not-sandboxed` now), and flatnix-spawn, the host side of
the Spawn portal, was reported as a process outside the sandbox.

## The matrix

flatnix `c66173905986`, nixpkgs `a349d4b3ce42`, Flathub database 2026-12-14T23:18:11Z.
Apps: Flathub's 100 most installed in the previous 30 days, from https://flathub.org/api/v2/collection/popular on 2026-12-18T10:25:50Z.
Build gate `repack`, 8 shard(s), started 2026-12-18T12:32:31Z, finished 2026-12-18T12:58:19Z.

| PASS | WARN | FAIL | ERROR | SKIP |
|---|---|---|---|---|
| 19 | 49 | 12 | 0 | 20 |

### Results

| # | app | attr | status | reason | cause | window (s) | display | warnings |
|---|---|---|---|---|---|---|---|---|
| 1 | Firefox<br>`org.mozilla.firefox` | firefox | **WARN** |  |  | 3.8 | Wayland | dbus-denials |
| 3 | Google Chrome<br>`com.google.Chrome` | google-chrome | **WARN** |  |  | 3.1 | Wayland | dbus-denials |
| 4 | Brave<br>`com.brave.Browser` | brave | **WARN** |  |  | 4.7 | Wayland | dbus-denials |
| 5 | Discord<br>`com.discordapp.Discord` | discord | **WARN** |  |  | 11.4 | Wayland | chromium-gpu-unusable, coredump, dbus-denials |
| 7 | Bazaar<br>`io.github.kolunmi.Bazaar` | bazaar | **WARN** |  |  | 2.0 | Wayland | dbus-denials |
| 8 | Spotify<br>`com.spotify.Client` | spotify | **WARN** |  |  | 2.9 | Wayland | dbus-denials |
| 9 | VLC<br>`org.videolan.VLC` | vlc | **WARN** |  |  | 0.7 | X11 | broad-grant |
| 11 | Steam<br>`com.valvesoftware.Steam` | steam | **PASS** |  |  | 4.3 | Wayland |  |
| 12 | OBS Studio<br>`com.obsproject.Studio` | obs-studio | **WARN** |  |  | 3.5 | Wayland | broad-grant, dbus-denials |
| 13 | Telegram<br>`org.telegram.desktop` | telegram-desktop | **WARN** |  |  | 4.2 | Wayland | dbus-denials |
| 15 | ONLYOFFICE Desktop Editors<br>`org.onlyoffice.desktopeditors` | onlyoffice-desktopeditors | **FAIL** | launch: exited before a window: exit-code, 1 status 1; bwrap: execvp /nix/store/m75c5mxyz4hah7sjbbghp6qpqcdx3gbw-onlyoffice-desktopeditors-10.0.0/bin/onlyoffice-desk... | flatnix |  |  | bwrap |
| 16 | Gear Lever<br>`it.mijorus.gearlever` | gearlever | **WARN** |  |  | 1.9 | Wayland | broad-grant |
| 17 | LocalSend<br>`org.localsend.localsend_app` | localsend | **WARN** |  |  | 0.8 | Wayland | gtk-critical |
| 18 | Extension Manager<br>`com.mattjakeman.ExtensionManager` | gnome-extension-manager | **PASS** |  |  | 2.2 | Wayland |  |
| 19 | KiCad<br>`org.kicad.KiCad` | kicad | **WARN** |  |  | 3.1 | X11 | broad-grant, wider-than-flathub |
| 20 | Minder<br>`io.github.phase1geo.minder` | minder | **FAIL** | mapping: matched com.github.phase1geo.minder via metainfo (source flathub), expected io.github.phase1geo.minder from Flathub |  |  |  |  |
| 21 | Prism Launcher<br>`org.prismlauncher.PrismLauncher` | prismlauncher | **PASS** |  |  | 1.5 | Wayland |  |
| 22 | LibreOffice<br>`org.libreoffice.LibreOffice` | libreoffice | **WARN** |  |  | 2.5 | Wayland | broad-grant, dbus-denials |
| 23 | PPSSPP<br>`org.ppsspp.PPSSPP` | ppsspp | **FAIL** | launch: exited before a window: exit-code, 1 status 1; BeAvailable: Calling vkCreateInstance 49:31:124 Vulkan/VulkanLoader.cpp:575 I[G3D]: VulkanMayBeAvailable: Vulk... | flatnix |  |  |  |
| 25 | Obsidian<br>`md.obsidian.Obsidian` | obsidian | **WARN** |  |  | 1.9 | Wayland | broad-grant, dbus-denials |
| 26 | qBittorrent<br>`org.qbittorrent.qBittorrent` | qbittorrent | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 27 | ProtonUp-Qt<br>`net.davidotek.pupgui2` | protonup-qt | **FAIL** | mapping: matched org.flatnix.protonup-qt via synthesized (source strict), expected net.davidotek.pupgui2 from Flathub |  |  |  |  |
| 28 | GNU Image Manipulation Program<br>`org.gimp.GIMP` | gimp | **WARN** |  |  | 1.6 | Wayland | broad-grant |
| 29 | RetroArch<br>`org.libretro.RetroArch` | retroarch | **FAIL** | launch: exited before a window: exit-code, 1 status 139; ALSA lib seq_hw.c:540:(snd_seq_hw_open) [error.sequencer] open /dev/snd/seq failed: Permission denied | flatnix |  |  | coredump |
| 31 | LibreWolf<br>`io.gitlab.librewolf-community` | librewolf | **WARN** |  |  | 5.1 | Wayland | dbus-denials |
| 32 | Mission Center<br>`io.missioncenter.MissionCenter` | mission-center | **WARN** |  |  | 2.5 | Wayland | rust-panic |
| 33 | Dolphin Emulator<br>`org.DolphinEmu.dolphin-emu` | dolphin-emu | **WARN** |  |  | 1.5 | X11 | broad-grant |
| 34 | ProtonPlus<br>`com.vysp3r.ProtonPlus` | protonplus | **WARN** |  |  | 1.9 | Wayland | broad-grant, dbus-denials |
| 35 | Proton VPN<br>`com.protonvpn.www` | proton-vpn | **WARN** |  |  | 3.3 | Wayland | python-traceback |
| 36 | Chromium Web Browser<br>`org.chromium.Chromium` | chromium | **WARN** |  |  | 2.6 | Wayland | broad-grant, dbus-denials |
| 38 | Bitwarden Password Manager<br>`com.bitwarden.desktop` | bitwarden-desktop | **WARN** |  |  | 3.8 | Wayland | dbus-denials |
| 39 | Protontricks<br>`com.github.Matoking.protontricks` | protontricks | **PASS** |  |  | 1.3 | Wayland |  |
| 40 | Stremio<br>`com.stremio.Stremio` | stremio-linux-shell | **PASS** |  |  | 4.4 | Wayland |  |
| 41 | Kdenlive<br>`org.kde.kdenlive` | kdePackages.kdenlive | **WARN** |  |  | 1.9 | Wayland | broad-grant |
| 42 | FreeTube<br>`io.freetubeapp.FreeTube` | freetube | **WARN** |  |  | 3.2 | Wayland | dbus-denials |
| 44 | melonDS<br>`net.kuribo64.melonDS` | melonds | **WARN** |  |  | 0.8 | Wayland | broad-grant, dbus-denials |
| 45 | Whatsie<br>`com.ktechpit.whatsie` | whatsie | **PASS** |  |  | 2.0 | Wayland |  |
| 46 | Fedora Media Writer<br>`org.fedoraproject.MediaWriter` | mediawriter | **WARN** |  |  | 1.5 | Wayland | broad-grant |
| 48 | Vesktop<br>`dev.vencord.Vesktop` | vesktop | **WARN** |  |  | 2.0 | Wayland | dbus-denials |
| 49 | xemu<br>`app.xemu.xemu` | xemu | **WARN** |  |  | 4.5 | Wayland | broad-grant, dbus-denials |
| 50 | Epic Games Launcher<br>`com.epicgames.launcher` | epic-games-launcher | **FAIL** | mapping: matched org.flatnix.epic-games-launcher via synthesized (source strict), expected com.epicgames.launcher from Flathub |  |  |  |  |
| 51 | Krita<br>`org.kde.krita` | krita | **WARN** |  |  | 2.9 | X11 | broad-grant |
| 52 | Thunderbird<br>`org.mozilla.thunderbird` | thunderbird | **WARN** |  |  | 3.8 | Wayland | dbus-denials |
| 53 | Tor Browser Launcher<br>`org.torproject.torbrowser-launcher` | tor-browser | **WARN** |  |  | 5.0 | Wayland | dbus-denials |
| 54 | PeaZip<br>`io.github.peazip.PeaZip` | peazip | **WARN** |  |  | 1.3 | Wayland | broad-grant |
| 55 | FreeCAD<br>`org.freecad.FreeCAD` | freecad | **WARN** |  |  | 2.0 | X11 | broad-grant |
| 57 | Moonlight<br>`com.moonlight_stream.Moonlight` | moonlight-qt | **WARN** |  |  | 1.3 | Wayland | dbus-denials |
| 58 | Microsoft Edge<br>`com.microsoft.Edge` | microsoft-edge | **WARN** |  |  | 8.9 | Wayland | dbus-denials |
| 59 | chiaki-ng<br>`io.github.streetpea.Chiaki4deck` | chiaki-ng | **FAIL** | build: realise: f_complete.dir/gf-complete/src/gf_general.c.o        > [ 13%] Building C object third-party/CMakeFiles/gf_complete.dir/gf-complete/src/gf_cpu.c.o   ... |  |  |  |  |
| 60 | Easy Effects<br>`com.github.wwmm.easyeffects` | easyeffects | **PASS** |  |  | 3.8 | Wayland |  |
| 61 | OrcaSlicer<br>`com.orcaslicer.OrcaSlicer` | orca-slicer | **FAIL** | mapping: matched org.flatnix.orca-slicer via synthesized (source strict), expected com.orcaslicer.OrcaSlicer from Flathub |  |  |  |  |
| 62 | KeePassXC<br>`org.keepassxc.KeePassXC` | keepassxc | **WARN** |  |  | 0.8 | Wayland | broad-grant |
| 63 | Blender<br>`org.blender.Blender` | blender | **WARN** |  |  | 1.3 | Wayland | broad-grant |
| 64 | ScummVM<br>`org.scummvm.ScummVM` | scummvm | **WARN** |  |  | 2.4 | Wayland | broad-grant, dbus-denials, wider-than-flathub |
| 65 | ZapZap<br>`com.rtosta.zapzap` | zapzap | **PASS** |  |  | 2.0 | Wayland |  |
| 66 | PrimeHack<br>`io.github.shiiion.primehack` | dolphin-emu-primehack | **WARN** |  |  | 1.6 | X11 | broad-grant |
| 67 | Disk Usage Analyzer<br>`org.gnome.baobab` | baobab | **WARN** |  |  | 1.3 | Wayland | broad-grant |
| 68 | Image Viewer<br>`org.gnome.Loupe` | loupe | **WARN** |  |  | 1.3 | Wayland | broad-grant |
| 69 | Video Downloader<br>`com.github.unrud.VideoDownloader` | video-downloader | **PASS** |  |  | 6.0 | Wayland |  |
| 71 | Signal Desktop<br>`org.signal.Signal` | signal-desktop | **WARN** |  |  | 5.1 | Wayland | dbus-denials |
| 73 | Vinegar<br>`org.vinegarhq.Vinegar` | vinegar | **PASS** |  |  | 2.0 | Wayland |  |
| 74 | HandBrake<br>`fr.handbrake.ghb` | handbrake | **WARN** |  |  | 6.6 | Wayland | broad-grant |
| 76 | Zoom<br>`us.zoom.Zoom` | zoom-us | **FAIL** | profile: flatnix-run --check-profile: flatnix-run: /nix/store/z4wm09rp7xgvdm3pch14350mcah4dafn-zoom-7.2.5.6661/share/flatnix/us.zoom.Zoom.profile.json: invalid profil... |  |  |  |  |
| 77 | Camera<br>`org.gnome.Snapshot` | snapshot | **FAIL** | blank: window blank: #222226 covers 99.8%, 82 colours | environment | 4.4 | Wayland |  |
| 78 | Calculator<br>`org.gnome.Calculator` | gnome-calculator | **PASS** |  |  | 1.9 | Wayland |  |
| 79 | Thunderbird ESR<br>`org.mozilla.thunderbird_esr` | thunderbird-esr | **FAIL** | mapping: matched org.mozilla.thunderbird via alias (source flathub), expected org.mozilla.thunderbird_esr from Flathub |  |  |  |  |
| 80 | Jellyfin Desktop<br>`org.jellyfin.JellyfinDesktop` | jellyfin-desktop | **PASS** |  |  | 3.0 | Wayland |  |
| 81 | Impression<br>`io.gitlab.adhami3310.Impression` | impression | **PASS** |  |  | 2.0 | Wayland |  |
| 83 | Pinta<br>`com.github.PintaProject.Pinta` | pinta | **PASS** |  |  | 5.3 | Wayland |  |
| 84 | Minecraft Bedrock Launcher<br>`io.mrarm.mcpelauncher` | mcpelauncher-ui-qt | **PASS** |  |  | 2.2 | Wayland |  |
| 85 | Document Viewer<br>`org.gnome.Papers` | papers | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 86 | Video Player<br>`org.gnome.Showtime` | showtime | **PASS** |  |  | 5.1 | Wayland |  |
| 87 | PCSX2<br>`net.pcsx2.PCSX2` | pcsx2 | **PASS** |  |  | 1.5 | Wayland |  |
| 88 | Audacity<br>`org.audacityteam.Audacity` | audacity | **WARN** |  |  | 1.3 | X11 | broad-grant |
| 90 | Warehouse<br>`io.github.flattool.Warehouse` | warehouse | **FAIL** | launch: exited before a window: exit-code, 1 status 1; Traceback (most recent call last):   File "/nix/store/lz5s1jrhwd4x1avkm0a3060z9q1hsdai-warehouse-2.2.0/bin/.wa... | environment |  |  | python-traceback |
| 91 | Inkscape<br>`org.inkscape.Inkscape` | inkscape | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 93 | Shortwave<br>`de.haeckerfelix.Shortwave` | shortwave | **PASS** |  |  | 4.0 | Wayland |  |
| 97 | Rufin<br>`app.rufin.rufin` | rufin | **PASS** |  |  | 5.1 | Wayland |  |
| 99 | PDF Arranger<br>`com.github.jeromerobert.pdfarranger` | pdfarranger | **WARN** |  |  | 1.4 | Wayland | broad-grant |
| 100 | Ungoogled Chromium<br>`io.github.ungoogled_software.ungoogled_chromium` | ungoogled-chromium | **WARN** |  |  | 1.9 | Wayland | dbus-denials |

### Skipped

**no-window** (4)

- 56. `org.fcitx.Fcitx5`: an input method daemon (nixpkgs fcitx5): it opens no window of its own
- 70. `com.supermodel3.Supermodel`: a command-line arcade emulator (nixpkgs supermodel): it opens a window only for a ROM set given as an argument
- 72. `org.winehq.Wine`: a compatibility layer (nixpkgs wine): `wine` alone opens no window; a console application on Flathub
- 89. `dev.lizardbyte.app.Sunshine`: a game streaming server (nixpkgs sunshine) configured through a web interface: it opens no window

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
- 96. `com.mojang.Minecraft`: the nixpkgs launcher was removed (minecraft throws); Prism Launcher is tested instead under its own ID

**not-sandboxed** (7)

- 6. `com.usebottles.bottles`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 10. `com.heroicgameslauncher.hgl`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 24. `com.visualstudio.code`: flatnix does not sandbox it by default (lib/data/excludes.json): editor/IDE used as a CLI or development tool: needs host toolchains and files
- 30. `net.lutris.Lutris`: flatnix does not sandbox it by default (lib/data/excludes.json): FHS environment launcher (buildFHSEnv): FHS mode can build its root, but it stays excluded until it has a profile check and a VM test (architecture.md 5.10)
- 75. `net.nokyan.Resources`: the wrapper build passed it through unsandboxed: system-component:share/polkit-1/actions
- 92. `com.vscodium.codium`: flatnix does not sandbox it by default (lib/data/excludes.json): editor/IDE used as a CLI or development tool: needs host toolchains and files
- 98. `io.github.ilya_zlobintsev.LACT`: flatnix does not sandbox it by default (lib/data/excludes.json): system administration tool: needs host devices, polkit or the system bus
