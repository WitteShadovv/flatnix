# Parity: flatnix vs. Flatpak, same app, same session

**Question:** for an app that exists both on Flathub and in nixpkgs, is the
flatnix sandbox (nixpkgs build, wrapped by `wrapPackage`, profile generated
from the Flathub permission DB) ever more permissive than the real Flatpak
sandbox (Flathub build, its own metadata)?

**Answer from this run:** for these four correctly matched apps, at run
time, no differences that grant the app more access (F1 below, a minor
information disclosure, is fixed since). This is a statement about the
sandbox of a matched app, not about everything a package can do: the
escape review of the integrated tree found package-side gaps where flatnix
was weaker than Flatpak (a package could pick another app's Flathub ID and
grants, ship user units and shell or plugin code that host programs run
unsandboxed, switch sandboxing off with an empty marker file, or take over
an installed Flatpak's app ID). Flatpak ties app IDs to the signed remote
and never exports units, shell scripts or plugins. All of these are fixed
(docs/architecture.md §1, §5.1-§5.4) and covered by `lib/tests` and
`tests/vm`; this parity run does not exercise them. Also untested here:
X11 and the a11y bus (see "What this run does not cover").

flatnix's `/.flatpak-info` `[Context]` and bus policies are identical to
Flatpak's. The process restrictions, D-Bus, sockets, network, devices and home
exposure are identical too. Every MORE PERMISSIVE line in
`reference/compare-flatpak-vs-flatnix-*.txt` is one of these:

* a host-provided replacement for something Flatpak takes from its runtime
  (time zone data, GPU drivers, fonts config, icons);
* a store-closure bind that takes the place of `/app` and `/usr`.

They are explained below. One was a minor information disclosure beyond
Flatpak (F1, fixed). In the other direction, flatnix is tighter in about 25 places
per app, the most important being `/nix` and the nix-daemon socket, which
Flatpak exposes **writable** to `filesystems=host` apps on NixOS.

## Setup

Run with `./parity.sh` (see `README.md`, "Regenerating the references").

| Flathub app | nixpkgs | Flathub permissions (= flatnix profile) |
|---|---|---|
| `org.gnome.Calculator` | `gnome-calculator` | `shared=ipc;network` `sockets=fallback-x11;wayland` `devices=dri` |
| `org.gnome.TextEditor` | `gnome-text-editor` | `shared=ipc` `sockets=fallback-x11;wayland` `devices=dri` `filesystems=host;xdg-run/gvfs;xdg-run/gvfsd`, talks to `org.gtk.vfs.*` and `org.freedesktop.FileManager1` |
| `de.haeckerfelix.Fragments` | `fragments` | `shared=ipc;network` `sockets=fallback-x11;wayland` `devices=dri` `filesystems=host` |
| `org.videolan.VLC` | `vlc` | `shared=ipc;network` `sockets=pulseaudio;x11` `devices=all` `filesystems=host;xdg-config/kdeglobals:ro;xdg-run/gvfs`, 11 bus names (talks to `org.freedesktop.secrets` and kwallet, owns `org.mpris.MediaPlayer2.vlc`) |

* **Flatpak side:** Flatpak 1.18.6. The apps were installed `--user
  --no-deps` from Flathub into a throwaway `FLATPAK_USER_DIR` with no
  overrides, then run as `flatpak run --runtime=org.freedesktop.Platform//24.08
  --filesystem=D:ro --command=D/probe` (`run-flatpak.sh`).
* **flatnix side:** the wrapped nixpkgs package from `parity.nix` (nixpkgs
  `a349d4b3ce42` from `flake.lock`), run through `flatnix-run-probe`
  (`run-flatnix.sh`, probe hook, docs/interfaces.md 2.4).
* **Session:** both sides ran in the same `controlled-env.sh` session, one
  after the other:
  * private HOME with canary files, private runtime dir and session bus;
  * headless weston;
  * stand-in pulse, pipewire and gpg-agent sockets and a canary socket;
  * the probe also checks the real home (`PROBE_HOST_HOME`).
* **Scrubbing:** `scrub.py` (see `README.md`) before anything is stored.
  Hardware-specific device nodes become placeholders: `/dev/<gpu-N>` for
  vendor GPU nodes, `<dri-card-N>`/`<dri-render-N>` in `/dev/dri`,
  `<input-event-N>`, `<disk-N>` and so on, numbered the same way in every
  file of the run.
* **Comparison:** `compare.py --host host.json` in both directions:
  * `compare-flatpak-vs-flatnix-<app>.txt`: MORE means flatnix grants more.
  * `compare-flatnix-vs-flatpak-<app>.txt`: MORE means Flatpak grants more.

| app | flatnix MORE | flatnix LESS | neutral |
|---|---|---|---|
| Calculator | 6 | 23 | 27 |
| TextEditor | 5 | 28 | 29 |
| Fragments | 5 | 28 | 29 |
| VLC | 5 | 28 | 29 |

### Identical on both sides (all four apps)

* **Process:**
  * user, mnt and pid namespaces are unshared;
  * net is unshared exactly where `network` is not granted (TextEditor);
  * ipc is shared (all four apps have `shared=ipc`);
  * uts, cgroup and time stay shared, as Flatpak leaves them;
  * all five capability sets are empty;
  * NoNewPrivs 1;
  * seccomp mode 2 with 1 filter;
  * the same verdict for all 44 syscall probes (28 blocked).
* **`/.flatpak-info`:** `[Context]` and `[Session Bus Policy]` identical
  token for token. `session-bus-proxy=true` and `system-bus-proxy=true`.
* **D-Bus:**
  * the session bus is the proxy, with only the bus's own names visible;
  * every probe ping gives the same answer;
  * no ambient names on either bus path (`$DBUS_SESSION_BUS_ADDRESS`,
    `/run/user/$UID/bus`).
* **Sockets:**
  * Wayland is reachable when `wayland` is granted (Calculator, TextEditor, Fragments);
  * pulse is reachable only for VLC;
  * the pipewire and gpg-agent stand-ins and the canary socket are unreachable;
  * the runtime-dir scan finds only `bus` (+ `wayland-0`);
  * the X11 abstract socket is reachable wherever the host net namespace is
    shared (`network`), on both sides. This run predates Landlock scoping:
    since then flatnix refuses it (see the LESS PERMISSIVE list).
* **Network:** host netns shared exactly for the apps with `network` (the host
  TCP listener and abstract socket are reachable; the abstract socket no
  longer is in flatnix, see below).
* **Home:**
  * VLC, TextEditor and Fragments (`filesystems=host`) see the real home
    read-write on both sides;
  * Calculator sees it on neither;
  * `~/.var/app/<id>` is the only per-app data dir.

## Every MORE PERMISSIVE difference (flatnix vs. Flatpak)

### 1. `/etc/zoneinfo` in the `/etc` listing (all apps)

flatnix binds the host's time zone database: `/etc/zoneinfo` and
`/usr/share/zoneinfo`, from the tzdata store path behind `/etc/localtime`.
Flatpak takes `zoneinfo` from its runtime and only links `/etc/localtime`.
The data is public and read-only, and it is needed because there is no
runtime. **Not a bug.**

### 2. `/run/flatnix` in `/run` and `/var/run` (all apps)

This is the launcher's own read-only directory. It holds the generated
`fonts.conf` (`FONTCONFIG_FILE=/run/flatnix/fonts.conf`). It is the
counterpart of Flatpak's `/run/host/font-dirs.xml` and `/run/host/fonts`
(flatnix has no `/run/host/fonts`, which shows up as LESS). **Not a bug.**

### 3. `/run/opengl-driver` exists (all apps)

flatnix binds the host's NixOS GPU userspace (`graphics-drivers` and its
closure, read-only, as a symlink at `/run/opengl-driver`). It does this
whatever `devices` says, exactly as Flatpak always mounts its
`org.freedesktop.Platform.GL.*` extension.

The Flatpak side of this run has no GL extension mounted, because the
throwaway installation had none installed. A normal Flatpak install would
show the extension's mounts instead. **Not a bug:** GPU access itself is
governed by `/dev/dri` and the vendor GPU nodes (`/dev/<gpu-N>` in the
scrubbed reports), which match exactly.

### 4. `/run/host/profile-share` (all apps), and `/nix/store` 38 → 578 entries (Calculator)

flatnix binds the `share/icons` directories behind the user's Nix profiles
(`~/.nix-profile`, `/etc/profiles/per-user/$USER`) at
`/run/host/profile-share/<n>/icons`, read-only. It is listed in `XDG_DATA_DIRS`
like Flatpak's `/run/host/user-share` and `/run/host/share`. Only
`<pkg>/share/icons` is bound, never a whole package.

The larger `/nix/store` listing has these parts:

* the app's own closure (311 paths for Calculator), which replaces Flatpak's
  `/app` + `/usr`;
* host closures: the GPU driver closure, fontconfig, ALSA/pipewire config,
  glibc locales and CA certificates;
* the icon-only binds above.

For the three `filesystems=host` apps the direction flips. Flatpak exports the
host's `/nix` and sees all ~106 000 store entries; flatnix sees 537–602.
**Not a bug in the sandbox sense** (everything is read-only public store
content). But see F1.

**F1 (low, information disclosure beyond Flatpak; fixed):** a store path's *name*
is visible in the sandbox's `/nix/store` listing even when only its
`share/icons` is bound. For the Calculator, 34 icon-carrying packages from
the system, user and home-manager profiles appear by name:

* 20 of them are also visible under real Flatpak on NixOS, through Flatpak's
  own `/run/host/share/icons` binds of `system-path`;
* 14 are visible only under flatnix: packages from the *user* profiles,
  which Flatpak never exposes.

So a sandboxed app can enumerate GUI packages the user installed with
Home Manager or `nix profile`. Possible fixes:

* bind the icon directories to synthetic paths outside `/nix/store` (e.g.
  copy or overlay them into `/run/host/profile-share`), so that the store
  listing only shows the app's closure;
* or hide the store directory listing (`--perms 0111 --dir /nix/store`
  before the binds).

Evidence (from the capture before the fix, which the current references
replace):

* `reference/compare-flatpak-vs-flatnix-org.gnome.Calculator.txt` had
  `/run/host entries: + [profile-share]` and
  `/nix/store entries_count: 38 -> 590`;
* the dry-run argv (`flatnix-run --print-bwrap-args`) of the Calculator
  profile has 34 `--ro-bind /nix/store/<pkg>/share/icons` outside the
  closure.

Neither suggested fix closes the leak on its own: every bind mount's source
path is also listed in `/proc/self/mountinfo`, and the farm's own links name
their targets. **Fix:** the launcher no longer walks the user's profiles at
all. Only their icon *themes* (a `share/icons/<theme>` with `index.theme`,
not `hicolor`, from one package) are mounted, at
`/run/host/profile-share/<n>/icons/<theme>` (docs/architecture.md §6.4). The
package list of the user's profiles is no longer visible; what remains
visible is the theme's own store name, which the app can learn from the
icon-theme setting anyway. The 20 system-profile packages stay visible, as
under Flatpak. `tests/vm` (`vm-basic`) asserts that no package of the user's
profile is bound and that its theme is. The references in `reference/` are
a recapture after this fix: `/run/host/profile-share` is still there
because the capturing user's profile has an icon theme, and the Calculator's
`/nix/store` listing shrank from 590 to 578 entries (the user-profile
packages are gone; the theme's own store path stays).

### 5. `/run/host/root/<runtime dir>/{.flatpak,.dbus-proxy,.flatnix}` tmpfs (host apps, neutral)

These are writable, but `--host` shows they are sandbox-private tmpfs mounts.
flatnix masks the guarded runtime dirs under `host`'s `/run/host/root`;
Flatpak does not. This makes flatnix *tighter*: those dirs hold other
sandboxes' instance data and proxy sockets. compare.py classifies these as
neutral; they are listed here for completeness.

## Selected LESS PERMISSIVE differences (flatnix tighter than Flatpak)

* **`/nix` with `filesystems=host`:** Flatpak on NixOS exports the host's
  `/nix` (not in its list of reserved directories). That includes the
  nix-daemon socket: `sockets: nix_daemon true` and
  `/nix/var/nix/daemon-socket/socket writable`. A Flathub app with `host` can
  therefore talk to the Nix daemon (build and realise arbitrary derivations
  as the user). flatnix reserves `/nix` and binds only the closure. This is a
  Flatpak-on-NixOS weakness, not a flatnix issue.
* **Read-only root:** `/`, `/etc`, `/run`, `/var` and `/sys` are not
  writable (Flatpak uses a writable tmpfs root).
* **Environment:** flatnix clears the environment; Flatpak passes most of the
  host environment through (here `FLATPAK_USER_DIR`, `TMPDIR` and others).
  compare.py lists env differences as neutral.
* **Runtime trees:** no `/app`, `/lib`, `/lib64`, `/sbin`, `/usr/lib`. There
  is no runtime; `/usr` and `/bin` hold only the FHS shims.
* **Abstract unix sockets and signals (added after this run,
  docs/wayland-only.md 3):** with Landlock ABI >= 6 (Linux 6.12+,
  `landlock = "auto"`) an app with `network` gets `EPERM` for the host's
  abstract sockets (`host_abstract_unix`, `x11_abstract`), where Flatpak
  connects, and cannot signal processes outside its sandbox. Exception: an
  app granted X11 together with `network` keeps the abstract sockets
  (signal scope only). `compare.py` would list `x11_abstract` and
  `host_abstract_unix` as LESS for Calculator and Fragments (`wayland` +
  `fallback-x11` with `network`). VLC (`x11` with `network`) is that
  exception: with a local `DISPLAY` it keeps both abstract sockets, as
  under Flatpak. TextEditor has no `network`, so its own network namespace
  hides them on both sides.
* **X11 next to Wayland (added after this run, docs/wayland-only.md 2):**
  under the default `x11 = "wayland-preferred"` an app with `wayland` and
  `x11` (none of the four here) gets `fallback-x11` instead, so no X11 on a
  Wayland session; Flatpak gives it X11.

## Neutral differences worth knowing

* `[Application] runtime`: `runtime/org.flatnix.Platform/x86_64/27.05` instead
  of the Flathub runtime.
* `[X-DConf] migrate-path` appears in flatnix's `/.flatpak-info` (copied from
  the Flathub metadata). Flatpak 1.18 does not write it. dconf is not
  implemented in flatnix v1, so this has no effect.
* The cgroup is `app-flatnix-<id>-N.scope` (Flatpak: `app-flatpak-<id>-N.scope`).

## What this run does not cover

* **X11:** `DISPLAY` is unset in the controlled session, so `x11` and
  `fallback-x11` binds are untested. They are covered by the launcher's unit
  and golden tests only.
* **Portals:** the document portal, real `xdg-desktop-portal` and the a11y bus
  are not running, so `/run/user/$UID/doc` is absent on both sides. tests/vm
  covers them.
* **Runtime:** every app ran on `org.freedesktop.Platform//24.08` instead of
  its GNOME 51 or KDE 5.15-25.08 runtime. Permissions come from the app's
  metadata, and neither runtime adds a `[Context]`, so only the
  runtime-provided `/etc`, `/usr` and extension mounts differ.
* **Home layout:** the throwaway `HOME` lives under `/tmp`, which `host` does
  not export, on both sides. The real home was checked through
  `PROBE_HOST_HOME` instead (stat, access and opendir only).
* **Other profiles:** unmatched apps (`org.flatnix.<pname>`, strict profile),
  `extraBinds` and user overrides have no Flatpak twin; tests/vm checks them.

## flatnix bugs found

* **F1** (low, fixed): store package names from the user's profiles were
  visible through icon-only binds (section 4).
* No bug was found that grants a correctly matched app's sandbox more access
  than Flatpak in the tested dimensions. The package-side gaps found by the
  escape review (see the answer at the top) are outside what this run
  compares.
