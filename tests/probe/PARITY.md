# Parity: flatnix and Flatpak, same app, same session

This experiment asks one question. For an app that exists both on Flathub
and in nixpkgs, is the flatnix sandbox ever more permissive than the real
Flatpak sandbox? The flatnix side is the nixpkgs build, wrapped by
`wrapPackage`, with a profile generated from the Flathub database. The
Flatpak side is the Flathub build with its own metadata.

## Result

The flatnix captures were taken with the launcher recorded in
`reference/launcher-src.sha256` (flatnix 0.3.0), and the launcher has
changed since. Only the Calculator is compared again on every run, by
`vm-sandbox`.

For the four correctly matched apps of this run, at run time, no
difference grants the app more access. F1 below, a minor information
disclosure, is fixed.

`/.flatpak-info` `[Context]` and the bus policies are identical to
Flatpak's. So are the process restrictions, D-Bus, sockets, network,
devices and home exposure. Every MORE PERMISSIVE line in
`reference/compare-flatpak-vs-flatnix-*.txt` is one of these:

- a host-provided replacement for something Flatpak takes from its
  runtime (time zone data, GPU drivers, fontconfig, icons);
- a store-closure bind that takes the place of `/app` and `/usr`.

They are explained below. In the other direction, flatnix is tighter in
about 25 places per app. The most important is `/nix` and the nix-daemon
socket, which Flatpak exposes writable to `filesystems=host` apps on
NixOS.

This result covers the sandbox of a matched app, not everything a package
can do. Without flatnix's package-side checks, a package could pick another
app's Flathub ID and grants, ship user units and shell or plugin code that host programs run
unsandboxed, switch sandboxing off with an empty marker file, or take over
an installed Flatpak's app ID. Flatpak ties app IDs to the signed remote
and never exports units, shell scripts or plugins. flatnix blocks each of
these (docs/architecture.md §1, §5.1-§5.4), and `lib/tests` and `tests/vm`
cover them; this run does not exercise them. It also does not test X11 and
the accessibility bus (see [What this run does not cover](#what-this-run-does-not-cover)).

## Setup

Run the experiment with `./parity.sh` (see `README.md`, "Regenerating the
references").

| Flathub app | nixpkgs | Flathub permissions (= flatnix profile) |
|---|---|---|
| `org.gnome.Calculator` | `gnome-calculator` | `shared=ipc;network` `sockets=fallback-x11;wayland` `devices=dri` |
| `org.gnome.TextEditor` | `gnome-text-editor` | `shared=ipc` `sockets=fallback-x11;wayland` `devices=dri` `filesystems=host;xdg-run/gvfs;xdg-run/gvfsd`, talks to `org.gtk.vfs.*` and `org.freedesktop.FileManager1` |
| `de.haeckerfelix.Fragments` | `fragments` | `shared=ipc;network` `sockets=fallback-x11;wayland` `devices=dri` `filesystems=host` |
| `org.videolan.VLC` | `vlc` | `shared=ipc;network` `sockets=pulseaudio;x11` `devices=all` `filesystems=host;xdg-config/kdeglobals:ro;xdg-run/gvfs`, 11 bus names (talks to `org.freedesktop.secrets` and kwallet, owns `org.mpris.MediaPlayer2.vlc`) |

- Flatpak side: Flatpak 1.18.6. The apps were installed with
  `--user --no-deps` from Flathub into a throwaway `FLATPAK_USER_DIR` with
  no overrides, then run as
  `flatpak run --runtime=org.freedesktop.Platform//24.08 --filesystem=D:ro --command=D/probe`
  (`run-flatpak.sh`).
- flatnix side: the wrapped nixpkgs package from `parity.nix` (nixpkgs
  `a349d4b3ce42` from `flake.lock`), run through `flatnix-run-probe`
  (`run-flatnix.sh`, probe hook, docs/interfaces.md 2.4).
- Session: both sides ran in the same `controlled-env.sh` session, one
  after the other. It has a private `HOME` with canary files, a private
  runtime directory and session bus, headless weston, stand-in pulse,
  PipeWire and gpg-agent sockets and a canary socket. The probe also checks
  the real home (`PROBE_HOST_HOME`).
- Scrubbing: `scrub.py` (see `README.md`) runs before anything is stored.
  Hardware-specific device nodes become placeholders: `/dev/<gpu-N>` for
  vendor GPU nodes, `<dri-card-N>` and `<dri-render-N>` in `/dev/dri`,
  `<input-event-N>`, `<disk-N>` and so on, numbered the same way in every
  file of the run.
- Comparison: `compare.py --host host.json` in both directions.
  In `compare-flatpak-vs-flatnix-<app>.txt`, MORE means flatnix grants
  more. In `compare-flatnix-vs-flatpak-<app>.txt`, MORE means Flatpak
  grants more.

| App | flatnix MORE | flatnix LESS | Neutral |
|---|---|---|---|
| Calculator | 6 | 23 | 27 |
| TextEditor | 5 | 28 | 29 |
| Fragments | 5 | 28 | 29 |
| VLC | 5 | 28 | 29 |

### Identical on both sides (all four apps)

- Process:
  - user, mnt and pid namespaces are unshared;
  - net is unshared exactly where `network` is not granted (TextEditor);
  - ipc is shared (all four apps have `shared=ipc`);
  - uts, cgroup and time stay shared, as Flatpak leaves them;
  - all five capability sets are empty;
  - NoNewPrivs is 1;
  - seccomp mode 2 with 1 filter;
  - the same verdict for all 44 syscall probes (28 blocked).
- `/.flatpak-info`: `[Context]` and `[Session Bus Policy]` are identical
  token for token. `session-bus-proxy=true` and `system-bus-proxy=true`.
- D-Bus:
  - the session bus is the proxy, with only the bus's own names visible;
  - every probe ping gives the same answer;
  - no ambient names on either bus path (`$DBUS_SESSION_BUS_ADDRESS`,
    `/run/user/$UID/bus`).
- Sockets:
  - Wayland is reachable when `wayland` is granted (Calculator, TextEditor,
    Fragments);
  - pulse is reachable only for VLC;
  - the PipeWire and gpg-agent stand-ins and the canary socket are
    unreachable;
  - the runtime-directory scan finds only `bus` (and `wayland-0`);
  - the X11 abstract socket is reachable wherever the host net namespace is
    shared (`network`), on both sides. This capture was taken without
    Landlock IPC scoping, which blocks it in flatnix (see
    [the LESS PERMISSIVE list](#selected-less-permissive-differences-flatnix-tighter-than-flatpak)).
- Network: the host network namespace is shared exactly for the apps with
  `network`, so the host TCP listener and abstract socket are reachable.
  With Landlock IPC scoping, flatnix blocks the abstract socket (see
  below).
- Home:
  - VLC, TextEditor and Fragments (`filesystems=host`) see the real home
    read-write on both sides;
  - Calculator sees it on neither;
  - `~/.var/app/<appId>` is the only per-app data directory.

## Every MORE PERMISSIVE difference (flatnix compared with Flatpak)

### 1. `/etc/zoneinfo` in the `/etc` listing (all apps)

flatnix binds the host's time zone database: `/etc/zoneinfo` and
`/usr/share/zoneinfo`, from the tzdata store path behind `/etc/localtime`.
Flatpak takes `zoneinfo` from its runtime and only links `/etc/localtime`.
The data is public and read-only, and flatnix needs it because there is no
runtime. Not a bug.

### 2. `/run/flatnix` in `/run` and `/var/run` (all apps)

This is the launcher's own read-only directory. It holds the generated
`fonts.conf` (`FONTCONFIG_FILE=/run/flatnix/fonts.conf`). It is the
counterpart of Flatpak's `/run/host/font-dirs.xml` and `/run/host/fonts`.
flatnix has no `/run/host/fonts`, which shows up as LESS. Not a bug.

### 3. `/run/opengl-driver` exists (all apps)

flatnix binds the host's NixOS GPU userspace (`graphics-drivers` and its
closure, read-only, as a symlink at `/run/opengl-driver`). It does this
whatever `devices` says, as Flatpak always mounts its
`org.freedesktop.Platform.GL.*` extension.

The Flatpak side of this run has no GL extension mounted, because the
throwaway installation had none installed. A normal Flatpak installation
would show the extension's mounts instead. Not a bug: GPU access itself is
governed by `/dev/dri` and the vendor GPU nodes (`/dev/<gpu-N>` in the
scrubbed reports), which match exactly.

### 4. `/run/host/profile-share` (all apps), and `/nix/store` with 578 instead of 38 entries (Calculator)

flatnix binds icon themes from the user's Nix profiles (`~/.nix-profile`,
`/etc/profiles/per-user/$USER`) at
`/run/host/profile-share/<n>/icons/<theme>`, read-only. The directory is
listed in `XDG_DATA_DIRS`, like Flatpak's `/run/host/user-share` and
`/run/host/share`. Only a theme directory is bound, never a whole package
(see F1 for how this was narrowed).

The larger `/nix/store` listing has these parts:

- the app's own closure (311 paths for Calculator), which replaces
  Flatpak's `/app` and `/usr`;
- host closures: the GPU driver closure, fontconfig, ALSA and PipeWire
  configuration, glibc locales and CA certificates;
- the icon binds above.

For the three `filesystems=host` apps the direction flips. Flatpak exports
the host's `/nix` and sees all of about 106 000 store entries; flatnix sees
537 to 602. Not a bug in the sandbox sense, because everything is
read-only public store content, but see F1.

#### F1: package names from the user's profiles (low, fixed)

This was an information disclosure beyond Flatpak. A store path's name is
visible in the sandbox's `/nix/store` listing even when only its
`share/icons` is bound. In the first capture, 34 icon-carrying packages
from the system, user and Home Manager profiles appeared by name for the
Calculator:

- 20 of them are also visible under real Flatpak on NixOS, through
  Flatpak's own `/run/host/share/icons` binds of `system-path`;
- 14 were visible only under flatnix: packages from the user profiles,
  which Flatpak never exposes.

A sandboxed app could therefore enumerate GUI packages the user installed
with Home Manager or `nix profile`. The evidence from that capture:

- `reference/compare-flatpak-vs-flatnix-org.gnome.Calculator.txt` had
  `/run/host entries: + [profile-share]` and
  `/nix/store entries_count: 38 -> 590`;
- the dry-run argv (`flatnix-run --print-bwrap-args`) of the Calculator
  profile had 34 `--ro-bind /nix/store/<pkg>/share/icons` outside the
  closure.

Two fixes were considered: binding the icon directories to synthetic paths
outside `/nix/store` (copying or overlaying them into
`/run/host/profile-share`), or hiding the store listing
(`--perms 0111 --dir /nix/store` before the binds). Neither closes the leak
on its own: every bind mount's source path is also listed in
`/proc/self/mountinfo`, and the farm's own links name their targets.

The fix: the launcher does not walk the user's profiles at all. It mounts
only their icon themes (a `share/icons/<theme>` with `index.theme`, not
`hicolor`, from one package) at
`/run/host/profile-share/<n>/icons/<theme>` (docs/architecture.md §6.4).
The package list of the user's profiles is not visible. What remains
visible is the theme's own store name, which the app can learn from the
icon-theme setting anyway. The 20 system-profile packages stay visible, as
under Flatpak. `vm-basic` asserts that no package of the user's profile is
bound and that its theme is.

The references in `reference/` are a recapture after this fix.
`/run/host/profile-share` is still there because the capturing user's
profile has an icon theme, and the Calculator's `/nix/store` listing shrank
from 590 to 578 entries: the user-profile packages are gone, and the
theme's own store path stays.

### 5. `/run/host/root/<runtime dir>/{.flatpak,.dbus-proxy,.flatnix}` tmpfs (host apps, neutral)

These are writable, but `--host` shows they are sandbox-private tmpfs
mounts. flatnix masks the guarded runtime directories under `host`'s
`/run/host/root`; Flatpak does not. This makes flatnix tighter: those
directories hold other sandboxes' instance data and proxy sockets.
`compare.py` classifies these as neutral; they are listed here for
completeness.

## Selected LESS PERMISSIVE differences (flatnix tighter than Flatpak)

- `/nix` with `filesystems=host`: Flatpak on NixOS exports the host's
  `/nix`, which is not in its list of reserved directories. That includes
  the nix-daemon socket: `sockets: nix_daemon true` and
  `/nix/var/nix/daemon-socket/socket writable`. A Flathub app with `host`
  can therefore talk to the Nix daemon and build and realise arbitrary
  derivations as the user. flatnix reserves `/nix` and binds only the
  closure. This is a weakness of Flatpak on NixOS, not a flatnix issue.
- Read-only root: `/`, `/etc`, `/run`, `/var` and `/sys` are not writable.
  Flatpak uses a writable tmpfs root.
- Environment: flatnix clears the environment; Flatpak passes most of the
  host environment through (here `FLATPAK_USER_DIR`, `TMPDIR` and others).
  `compare.py` lists environment differences as neutral.
- Runtime trees: there is no `/app`, `/lib`, `/lib64`, `/sbin` or
  `/usr/lib`, because there is no runtime. `/usr` and `/bin` hold only the
  FHS shims.
- Abstract unix sockets and signals (Landlock IPC scoping,
  docs/wayland-only.md 3; not in this capture): with Landlock ABI 6 or
  later (Linux 6.12 or later, `landlock = "auto"`), an app with `network`
  gets `EPERM` for the host's abstract sockets (`host_abstract_unix`,
  `x11_abstract`), where Flatpak connects, and cannot signal processes
  outside its sandbox. The exception is an app granted X11 together with
  `network`, which keeps the abstract sockets (signal scope only).
  `compare.py` would list `x11_abstract` and `host_abstract_unix` as LESS
  for Calculator and Fragments (`wayland` and `fallback-x11` with
  `network`). VLC (`x11` with `network`) is the exception: with a local
  `DISPLAY` it keeps both abstract sockets, as under Flatpak. TextEditor
  has no `network`, so its own network namespace hides them on both
  sides.
- X11 next to Wayland (the X11 policy, docs/wayland-only.md 2; not in this
  capture): under the default `x11 = "wayland-preferred"`, an app with
  `wayland` and `x11` (none of the four here) gets `fallback-x11` instead,
  so it has no X11 on a Wayland session. Flatpak gives it X11.

## Neutral differences worth knowing

- `[Application] runtime` is `runtime/org.flatnix.Platform/x86_64/27.05`
  instead of the Flathub runtime.
- `[X-DConf] migrate-path` appears in flatnix's `/.flatpak-info`, copied
  from the Flathub metadata. Flatpak 1.18 does not write it. The file has
  no effect: flatnix applies `migrate-path` only with `dconf.enable`
  (docs/security-tradeoffs/04-identity-permissions-and-data.md 4.17).
- The cgroup is `app-flatnix-<id>-N.scope` (Flatpak:
  `app-flatpak-<id>-N.scope`).

## What this run does not cover

- X11: `DISPLAY` is unset in the controlled session, so `x11` and
  `fallback-x11` binds are not tested here. The launcher's unit and golden
  tests and the VM tests (`vm-sockets`, `vm-x11-policy`) cover them.
- Portals: the document portal, a real `xdg-desktop-portal` and the
  accessibility bus are not running, so `/run/user/$UID/doc` is absent on
  both sides. The VM tests cover them.
- Runtime: every app ran on `org.freedesktop.Platform//24.08` instead of
  its GNOME 51 or KDE 5.15-25.08 runtime. Permissions come from the app's
  metadata, and neither runtime adds a `[Context]`, so only the
  runtime-provided `/etc`, `/usr` and extension mounts differ.
- Home layout: the throwaway `HOME` lives under `/tmp`, which `host` does
  not export, on both sides. The real home was checked through
  `PROBE_HOST_HOME` instead (stat, access and opendir only).
- Other profiles: unmatched apps (`org.flatnix.<pname>`, strict profile),
  `extraBinds` and user overrides have no Flatpak equivalent; the VM tests
  check them.

## flatnix bugs found

- F1 (low, fixed): store package names from the user's profiles were
  visible through icon-only binds ([section 4](#f1-package-names-from-the-users-profiles-low-fixed)).
- No bug was found that grants a correctly matched app's sandbox more
  access than Flatpak in the tested dimensions. The package-side gaps
  described under [Result](#result) are outside what this run compares.
