# NixOS VM tests

These are end-to-end tests of `security.flatnix`. Each test boots a NixOS
VM (`pkgs.testers.runNixOSTest`) with the module enabled, then checks the
wrapping decisions and what a sandboxed app can actually do. They test the
behaviour described in `docs/architecture.md`, `docs/interfaces.md` and
`docs/profile-schema.md`.

| Test | File | What it covers |
|---|---|---|
| [`vm-basic`](#vm-basic) | `basic.nix` | the static wrapper output, bwrap argument invariants, the report |
| [`vm-sandbox`](#vm-sandbox-alias-nixos-basic) (alias `nixos-basic`) | `sandbox.nix` | a real session: the common sandbox checks, live instances, the document portal, D-Bus activation, `flatnix-migrate` (dbus-broker) |
| [`vm-sandbox-dbus-daemon`](#vm-sandbox-dbus-daemon) | `sandbox.nix` | the same with dbus-daemon |
| [`vm-strict`](#vm-strict) | `strict.nix` | the strict profile, override files, `runtimeOverrides` |
| [`vm-process`](#vm-process) | `process.nix` | exit status, signals and the terminal, resource limits, ephemeral runs |
| [`vm-wayland`](#vm-wayland) | `wayland.nix` | `wp_security_context_v1`, ALSA configuration |
| [`vm-gpu`](#vm-gpu) | `gpu.nix` | GPU devices and the host's driver closure |
| [`vm-sockets`](#vm-sockets) | `sockets.nix` | sound, X11 under Xwayland, the accessibility bus, names on a desktop shell's session-bus connection |
| [`vm-theming`](#vm-theming) | `theming.nix` | host theming for GTK |
| [`vm-theming-qt`](#vm-theming-qt) | `theming-qt.nix` | host theming for Qt |
| [`vm-dconf`](#vm-dconf) | `dconf.nix` | dconf defaults, locks and the `migrate-path` copy (`dconf.enable`) |
| [`vm-dbus-precedence-*`](#vm-dbus-precedence-broker-vm-dbus-precedence-dbus-daemon) | `precedence.nix` | D-Bus activation with `wrapServicePackages = false` |
| [`vm-dbus-names`](#vm-dbus-names) | `dbusnames.nix` | bus names an app asks for, answered as under Flatpak, and tray item names with their grants |
| [`vm-audit`](#vm-audit) | `audit.nix` | audit mode (`FLATNIX_AUDIT=1`) |
| [`vm-electron`](#vm-electron) | `electron.nix` | Electron and Chromium apps with `chromiumSandbox = "disabled"`, the X11 policy, `XDG_SESSION_TYPE` |
| [`vm-electron-inner-sandbox`](#vm-electron-inner-sandbox) | `electron.nix` | negative control: Chromium's own sandbox cannot start without zypak |
| [`vm-fhs-env`](#vm-fhs-env) | `fhs.nix` | FHS mode for `buildFHSEnv` packages (x86_64 only) |
| [`vm-steam-fhs`](#vm-steam-fhs) | `steam.nix` | Steam in FHS mode, pressure-vessel-shaped relaunches (x86_64 only) |
| [`vm-fhs-libs`](#vm-fhs-libs) | `fhs-libs.nix` | 64-bit libraries of FHS roots, the loader cache in relaunches (x86_64 only) |
| [`vm-cli`](#vm-cli) | `cli.nix` | CLI sandboxes: defaults |
| [`vm-cli-grants`](#vm-cli-grants) | `cli.nix` | CLI sandboxes: grants |
| [`vm-x11-policy`](#vm-x11-policy) | `x11policy.nix` | the X11 policy |
| [`vm-xorg`](#vm-xorg) | `xorg.nix` | X11 on a real Xorg server in a display manager's session |
| [`vm-landlock`](#vm-landlock) | `landlock.nix` | Landlock IPC scoping |
| [`vm-landlock-unavailable`](#vm-landlock-unavailable) | `landlock.nix` | a kernel without Landlock |
| [`vm-network`](#vm-network) | `network.nix` | `apps.<name>.network`: pasta's private namespace without the host's loopback, and without the LAN (two VMs) |
| [`vm-host-services`](#vm-host-services) | `hostservices.nix` | cups, pcsc, `per-app-dev-shm` and the USB portal |
| [`vm-spawn`](#vm-spawn) | `spawn.nix` | the Spawn portal, flatnix's own portal unit |
| [`vm-spawn-intercept`](#vm-spawn-intercept) | `spawn.nix` | the same with `spawn.interceptFlatpakPortal` |
| [`vm-zypak`](#vm-zypak) | `zypak.nix` | Chromium's own sandbox through zypak |
| [`vm-zypak-off`](#vm-zypak-off) | `zypak.nix` | negative control with `chromiumSandbox = "disabled"` |
| [`vm-background`](#vm-background) | `background.nix` | the `flatpak` shim, Background and DynamicLauncher portals |
| [`vm-background-flatpak`](#vm-background-flatpak) | `background.nix` | the same next to a system Flatpak |
| [`vm-userns`](#vm-userns) | `userns.nix` | `apps.<name>.allowUserNamespaces` with Firefox |
| [`vm-compat`](#vm-compat) | `compat.nix` | `programs.firefox` and its policies, other bubblewrap wrappers |
| [`vm-compat-lib-disabled`, `vm-compat-lib-none`](#vm-compat-lib-disabled-vm-compat-lib-none) | `compat-lib.nix` | `flatnix.lib.wrapPackage` without the module |
| [`vm-flatnix-run`](#vm-flatnix-run) | `imperative-run.nix` | `flatnix run` of a local flake's package |
| [`vm-bench`](#vm-bench) | `bench.nix` | launch latency and memory against unwrapped programs (`scripts/bench`), the file chooser screenshot |
| [`vm-demo`](#vm-demo) | `demo.nix` | the README's demo animation (`scripts/media-demo`) |
| [`vm-try`](#vm-try) | `try.nix` | the README's "Try it in a VM": `nix run .#demo-vm`'s system and the commands it lists |
| [`vm-home-manager-nixos`](#vm-home-manager-nixos) | `home-manager.nix` | Home Manager as a NixOS module |
| [`vm-home-manager-standalone`](#vm-home-manager-standalone) | `home-manager.nix` | standalone Home Manager, Spawn and the shim there |
| [`vm-app-matrix`](#vm-app-matrix) | `../apps/vm.nix` | the app matrix's harness on fixture apps, one per verdict |

[Not covered](#not-covered) lists what no VM test exercises.

## What each test checks

### `vm-basic`

File: `basic.nix`.

Covers the static wrapper output. No compositor is needed. `hello` passes
through (`sw/bin/hello` resolves into the original store path).
`gnome-text-editor` is wrapped: there is a bin script, the profile is
matched to Flathub `org.gnome.TextEditor`, `--check-profile` passes, the
desktop `Exec=` is rewritten with `flatnix-run --file-forwarding` and `@@`
markers, `X-Flatpak=` is set, and the D-Bus service is rewritten. `swayimg`
in `users.users.alice.packages` gets the strict profile, the synthesized
`org.flatnix.swayimg` ID and a hidden alias. The `--print-bwrap-args` output
of both profiles goes through a full bwrap option parser (argument counts
for every bwrap 0.13 option, and unknown options fail) and
`check_bwrap_argv` (I3-I6), which checks:

- Seccomp (Flatpak's filter through `--seccomp`, or with
  `hardening.ioUring = "deny"` it and the stacked filter through two
  `--add-seccomp-fd`), `--unshare-user --disable-userns`, `/.flatpak-info`
  as `--perms 0600 --file` + `--ro-bind-data`, two `--lock-file`, the
  instance dir only as `--ro-bind`, `--remount-ro /` as the last mount
  operation (only `--setenv` follows), exact `FLATPAK_ID`.
- No bind (including `--bind-fd`) onto `/`, `/nix`, `/nix/store`,
  `/nix/var/**`, `/run`, `/etc`, `/usr`, `/run/current-system`,
  `/run/wrappers`, `/etc/static`.
- `/` or `/nix` sources only with a later covering `--tmpfs`.
- Identity store binds inside the closure and read-only (no store path is
  ever bound writable).
- `--dev-bind` only for device nodes the profile's `devices`/`sockets` grant
  (`/dev` only with `devices=all`).
- No `--symlink`/`--chmod` over `/.flatpak-info`, the instance dir or
  `/nix`.
- Non-identity store sources only from the closure, the host files (CA
  bundles, zoneinfo, fonts, alsa) or, for profile icon farms, at
  `/run/host/*/icons`.

`filesystems=host` must produce host-root with `/run/host/root/nix` hidden.
The strict profile must `--unshare-net` and `--tmpfs $HOME`. Also checks
`/etc/flatnix/host.json` (roots only from §6.4 host paths or
`extraHostClosureRoots`, which the test sets and which must be listed, and
closure files equal `nix-store -qR`) and `system.build.flatnixReport`.

A package's user unit with an inline command does not run on the host. A
second unit has several commands in one `Exec*=` line. It is started, and each
command must report that it runs in the sandbox.
`hardening.ioUring = "deny"`
([security-tradeoffs.md 1.5](../../docs/security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring))
is set for `gnome-text-editor` (its dry run stacks the second filter,
`swayimg`'s does not) and for a CLI sandbox that runs
`seccomp/tests/probe.py`. The CLI sandbox starts under both filters,
io_uring returns `ENOSYS` and `socket(AF_ALG)` is still refused. The report
has the `NOTE` for both and not for `swayimg`.

Escape and integration regressions:

- A GUI package's user unit with an inline `/bin/sh -c` command and a
  `default.target.wants` link does not run at login, its command goes
  through `flatnix-run` (also the copy that `systemd.packages` puts in
  `/etc/systemd/user`), and started by hand it leaves the host's `/tmp`
  untouched. The launcher refuses `/bin/sh`, which is outside the store.
- Its fish `vendor_conf.d` script is not exported.
- With `services.gnome.evolution-data-server` and `gnome-online-accounts`
  enabled their session services stay activatable and EDS activates.
- With the default `runtimeOverrides = false` profiles have
  `runtimeOverrides` false and a planted user `global` override file does
  not change the strict dry run.
- The swayimg dry run mounts the icon theme of alice's profile at
  `/run/host/profile-share/<n>/icons/<theme>` and binds no package of that
  profile.

### `vm-sandbox` (alias `nixos-basic`)

File: `sandbox.nix` (dbus-broker).

Runs a real session: a lingering user, headless sway with
`wp_security_context_v1`, and xdg-desktop-portal with the gtk backend and
the document portal. The test app's ID is forced to the Flathub ID
`org.gnome.Calculator`, so its profile is matched. The probe and
`checker.py` run inside its sandbox with a set of host variables exported
that must not leak (`LD_PRELOAD`, `LD_AUDIT`, `LD_LIBRARY_PATH`,
`SSH_AUTH_SOCK`, `PYTHONPATH`, `GTK_MODULES`, `GIO_EXTRA_MODULES`,
`NIX_PATH`, `GDK_BACKEND`, `XAUTHORITY`, `DISPLAY`, `BASH_ENV`/`ENV` (the
host control run proves the hook fires), `GCONV_PATH`, `GTK_PATH`,
`GST_PLUGIN_PATH`, `QT_PLUGIN_PATH`, `TMPDIR`, `MALLOC_*`). `PATH`,
`XDG_DATA_DIRS` and `XDG_CONFIG_DIRS` inside hold no host profile entries
(`/run/current-system`, `/etc/profiles`, `~/.nix-profile`, ...) and only
closure store paths.

Common checks (`check_common_sandbox`):

- `/.flatpak-info` content (§6.2), not writable (EROFS), not
  renamable/unlinkable, `$XDG_RUNTIME_DIR/flatpak-info` resolves to it.
- Only the own instance dir is under `/run/flatpak/.flatpak`, read-only.
- The probe's environment keys are a subset of the §6.6 allowlist.
- Every syscall Flatpak's filter blocks is blocked with Flatpak's errno
  (from the Flatpak probe captures in `tests/probe/reference/`). `bpf`,
  `io_uring_setup` and `userfaultfd` are not filtered by Flatpak and are not
  asserted.
- The sandbox has its own user, pid and mnt namespaces, empty capabilities,
  few visible processes and a read-only `/`.
- `~/.var/app` shows only the own app.
- `~/.ssh`, `~/secret.txt`, another app's data, host `/tmp`, `/etc/nixos`,
  `/etc/flatnix-vmtest` are invisible.
- `/nix/store` holds only the closure, the §6.4 host closures, the system
  icon farm's symlink targets and the locale archive, and never the
  system-path / user-environment / `/etc/static` roots or a package of the
  user's profile.
- The host locale works inside (`setlocale` succeeds, `LOCALE_ARCHIVE` names
  the bound store path). The host control run proves a non-C locale.
- `ListNames` and `ListActivatableNames` show only policy names, `Ping` does
  not reach `org.flatnix.HostSecret` (by well-known or unique name),
  `org.freedesktop.systemd1` or `org.freedesktop.Flatpak`
  (flatpak-session-helper runs in the VM, and the host control run reaches
  it).
- `BecomeMonitor` and `UpdateActivationEnvironment` are denied.
- `RequestName` succeeds only for the app's ID, names below it and `own=`
  grants (not `org.freedesktop.Notifications`, `org.freedesktop.secrets`,
  another app's ID, `org.flatnix.HostSecret2`, which the host control run
  owns, or `<appId>Evil`).
- `Documents.Lookup` returns `NotAllowed`.
- There is no system bus without a System Bus Policy, and with one the
  filtered proxy (`check_system_bus`).
- The pulse, pipewire, X11 (also the abstract socket with shared network:
  Landlock refuses it, stricter than Flatpak), nix-daemon, systemd private,
  gpg-agent, docker, podman sockets are unreachable, and so are pcscd, cups
  and the ssh agent (`FORBIDDEN_HOST_SOCKETS`). `vm-sandbox` and `vm-strict`
  start stand-in listeners there.
- `/dev` has only std nodes plus dri.

Live instance from the host:

- `.flatpak/<id>/info` equals `/.flatpak-info`.
- `bwrapinfo.json` child-pid carries that info and is in another pid
  namespace.
- `pid` and `run-environ` are there, and the instance and per-app `.ref` are
  fcntl-locked.
- Every `xdg-dbus-proxy` (exact process name) runs on a non-host root with a
  `/.flatpak-info`, one with the instance's.
- There is exactly one new `.flatpak/wl` socket, and it is the inode mounted
  at the sandbox's `$WAYLAND_DISPLAY` (not the raw compositor socket).
- `flatpak ps` lists the instance, and a later launch 3 s on (GC) keeps it.

A `Documents.Add` from inside is granted by the portal to exactly the app's
ID (also in `vm-strict`, with the synthesized ID). The desktop entry's
rewritten `Exec=` is run with a host file for `%F`: the app gets the full
common sandbox, the file arrives only as a document-portal path with its
content, the host path is invisible, and the document belongs to the app.
Two concurrent launches get distinct, locked instances. A `filesystems=host`
app keeps `/nix/store` closure-only, `/run/host/root/nix` empty, no
`/nix/var`. A `persist=` app with `~/vmlink -> /nix` exported: the persist
dir works, the store is not re-exposed. Its `~/hmlink -> <store file>` grant
(a Home Manager dotfile) is readable through the recreated link and adds
only that store path. Swapping the persist and cache dirs for symlinks to
`~/.ssh` (CVE-2024-42472 class) must not expose `~/.ssh` (the launcher
refuses with exit 126). Symlinks pre-planted at
`$XDG_RUNTIME_DIR/.flatpak/<app>` or its `tmp`/`xdg-run` (planting needs
code running on the host): the launcher either refuses (exit 126, target
unchanged) or follows them exactly as Flatpak 1.18.6 does (only per-app dir
members, runtime-dir member links and empty mount points appear in the
target, nothing existing changes).

D-Bus activation of `org.gnome.Calculator` starts the sandboxed copy. That
copy has seccomp mode 2, NoNewPrivs, no capabilities,
`unshare(CLONE_NEWUSER)` = EPERM, a closure-only `/nix/store`, no
`~/.ssh`/home/host paths, and no activation-environment variables.

`flatnix-migrate`
([Moving existing app data](../../docs/configuration.md#moving-existing-app-data))
lists the app, only prints the plan without a terminal, then copies a host
`~/.config/<dir>` (named by the package name, with a relative link inside)
into `~/.var/app/<appId>/config/<dir>`, where the app reads it through its
`$XDG_CONFIG_HOME`. A second copy is refused without `--force` and done with
it. The host copy stays. The portal's `XDG_DATA_DIRS` (§8.2) and startup
time with closure size (§8.5) are checked/logged.

An app with `--system-talk-name=org.flatnix.SystemOk` (two
`dbus-test-tool echo` services on the system bus, `org.flatnix.SystemOk` and
`org.flatnix.SystemSecret`) gets the filtering system-bus proxy, through
`$DBUS_SYSTEM_BUS_ADDRESS` and through `/run/dbus/system_bus_socket`
directly: `Ping` reaches `SystemOk` only, not `SystemSecret`,
`org.freedesktop.systemd1` or `org.freedesktop.login1` (nor their unique
names), `ListNames` hides them, `BecomeMonitor` and `Peer.Ping` of the bus
driver are refused (as by xdg-dbus-proxy under Flatpak), and the socket is
not the host's (the host control run lists and reaches all four). Its
`--own-name=org.mpris.MediaPlayer2.vmtestx` is ownable, a sibling is not.
The `filesystems=host` app sees only its own `~/.var/app` entry and an empty
`~/.var/cli` (C3). Writes there stay in the sandbox. The probe of the
matched app is compared with the Flatpak capture of the same app
(`tests/probe/compare.py --allow parity-allow.json`) and the report is
logged and kept as the test's output. Anything more permissive fails the test
unless `parity-allow.json` or `parity-allow-vm.json` explains it. The second
file is for host differences: the reference was captured on a masked desktop
host (home under `/tmp/<env>`, no portals, no document mount).
The flake check `probe-compare` holds the checked-in flatnix captures, taken
on that same host, to their Flatpak captures and fails on any more
permissive difference that `tests/probe/PARITY.md` does not explain.

### `vm-sandbox-dbus-daemon`

File: `sandbox.nix` (dbus-daemon).

The same as `vm-sandbox`, with `services.dbus.implementation = "dbus"`
(§8.1: "check both implementations").

### `vm-strict`

File: `strict.nix`.

An unmatched app (no metainfo, desktop ID not reverse-DNS, in
`users.users.alice.packages`) gets the strict profile: source `strict`,
method `synthesized`, `shared=ipc`, `sockets=wayland;fallback-x11`,
`devices=dri`, nothing else.

No network: only `lo`, and the host's 127.0.0.1 TCP listener and abstract
socket are unreachable (a host control run reaches both).

No home: `~/.ssh` and `~/secret.txt` are invisible, `$HOME` is an ephemeral
tmpfs (writes never reach the real home), and `~/.var/app/<id>` persists.
The common sandbox checks run as well.

A Flatpak override file for the app (`shared=!ipc;network;`) narrows the dry
run (`--unshare-ipc`) without granting the network, with a notice on stderr.
An app with its own reverse-DNS ID (`own-id`) is refused (exit 126) once a
Flatpak with that ID exists in `~/.local/share/flatpak/app`.

With `runtimeOverrides = true` (roadmap-v2.md section 5): a user `<appId>`
override granting the network and a user `global` override with `!ipc` both
apply, a group-writable override file aborts the launch, and an app with
`filesystems=home` and a writable `host-root` plus an explicit
`xdg-data/flatnix/overrides:create` grant (refused with a warning) sees
`~/.local/share/flatnix/overrides` empty, cannot rename it, and its writes
there never reach the host. The directory is 0700. It cannot plant a file in
this directory or in `~/.local/share/flatpak/overrides` by renaming a parent
directory (each is pinned by a bind over itself) or by writing through
`/run/host/root`. That app also sees only its own `~/.var/app` entry and an
empty `~/.var/cli` (C3).

The D-Bus proxy fails closed (I1): with `tools.xdgDbusProxy` replaced by a
program that exits at once the launch exits 126 ("Failed to sync with dbus
proxy"), the app never runs and no proxy socket is left. With one that never
reports ready the launcher waits (as `flatpak run` does) without starting
the app, and exits 126 once it is killed. With a regular file at
`$XDG_RUNTIME_DIR/.dbus-proxy` the app gets no session bus at all (no
`DBUS_SESSION_BUS_ADDRESS`, no `bus` socket: at most the shared per-app
`xdg-run`'s link from an earlier launch, to the absent `/run/flatpak/bus`,
as under Flatpak), never the host's. The probe connects to nothing.

The own-ID app's launch is refused (exit 126, the app never runs) while a
host program owns `<appId>.Helper` and while a user service file makes the
bus start another program for `<appId>.Svc` (nothing is started, and the
control then starts it by talking to the name). It is accepted after the
owner leaves, for a service file of its own (its `Exec` runs the launcher
with its profile), while its own first instance owns the name, and for
`match.source = flathub` or `match.method = override` copies of the profile.
With no session bus to connect to, the check is skipped and the launch goes
on without a session bus (pinned: the app's environment has no
`DBUS_SESSION_BUS_ADDRESS` and its `/.flatpak-info` no `session-bus-proxy`).

A user override granting `xdg-run/.flatnix` is refused with a warning, the
dry run passes `check_bwrap_argv` (which refuses any source or destination
under `.flatnix` and `.flatpak-helper` but the session helper's monitor
directory and p11-kit socket), and the running app neither sees nor writes
the Spawn instance records that the host has while it runs.

### `vm-process`

File: `process.nix`.

Process, signal and terminal handling (architecture.md §6.12) with a wrapped
terminal program (`proc.py`, strict profile, no compositor). The app's exit
code and 128+N for a signal death are the launcher's status. A child the
launcher inherited across exec (`sleep & exec app`) is not waited for.
SIGTERM, SIGHUP and SIGINT sent to the launcher's pid (launcher started from
a non-job-control `sh -c`, as under `timeout`) run the app's handler, the
launcher exits with the handler's status, and no process of the sandbox
remains. `timeout 5 <app>` terminates the app (`GOT SIGTERM`, rc 124).

On a pty (`script`, `sh -c` without job control) the app has a controlling
terminal, is in its foreground process group and reads stdin without being
stopped. The shell has the terminal back afterwards. An app that ignores a
group-wide SIGINT (^C) keeps the launcher and the terminal until it exits.
Stopping the sandbox's group stops the launcher, SIGCONT to the launcher
resumes the app. The sandbox's process group differs from the launcher's
(CVE-2026-97029). An app that runs `kill(-1, SIGTERM)`, `kill(0, SIGTERM)`
and `killpg(own group, SIGKILL)` kills only the sandbox: the `sh -c` that
started the launcher gets 137, the launcher's cleanup removes the instance
record (it was not killed with the app), and a `sleep` in the launcher's own
process group survives. `kill(-1)` is kept in by the pid namespace and by
the Landlock signal scope. `kill(0)` and `killpg` are also kept in by the
sandbox's own process group. Removing one layer leaves the check passing.
With both the pid namespace and the signal scope removed, `kill(-1)` kills
the `sh -c` and the `sleep` and the check fails.

The app has `apps.<name>.limits` set (generous enough for the other checks):
its instance's scope carries `MemoryMax`, `CPUQuotaPerSecUSec`, `IOWeight`
and `TasksMax`, its cgroup the matching `memory.max`, `cpu.max` and
`pids.max`, and the launcher runs in it.
`flatnix-run --ephemeral <appId> write <mark>` starts with an empty
`$XDG_DATA_HOME` (a file of an earlier normal run is not there), and after
it exits nothing it wrote is in `~/.var/app/<appId>` or anywhere in the
runtime directory, and its `<instance>-private/app-data` is gone. An
ephemeral launch next to a running normal instance, and a normal launch next
to an ephemeral one, exit with 125. A second ephemeral instance starts.

### `vm-wayland`

File: `wayland.nix`.

`wp_security_context_v1` end to end, with
`wayland.securityContext = "require"` and headless sway 1.12 (which hides
its privileged globals, `sway/server.c` `is_privileged()`, from
security-context clients). `wayland-info` on the host must see the
privileged globals (screencopy, image-copy-capture, wlr and ext
data-control, virtual keyboard and pointer, layer-shell, foreign-toplevel,
the security-context manager). The same `wayland-info` as a wrapped app sees
none of them but still `wl_compositor`/`wl_shm`/`wl_seat`/`xdg_wm_base`, the
debug log says the context was created and exactly one new `.flatpak/wl`
socket appeared.

Control: the same profile with `waylandSecurityContext = "off"` (raw socket)
sees exactly the host's globals.

`allowUserNamespaces` on a compositor without the security context (headless
cage next to sway, checked to offer no `wp_security_context_manager_v1`):
the profile with `options.userNamespaces` (its dry run uses the `nsnomount`
filter) and `waylandSecurityContext = "auto"` starts on the raw socket, sees
exactly the globals cage offers the host, and prints
`flatnix-run[<app ID>]: warning: allowUserNamespaces: the compositor has no Wayland security context. A compromised app can hide or forge its app ID ...`
exactly once, next to the privileged-globals warning, also without
`FLATNIX_DEBUG`. No such warning for the same profile without
`userNamespaces`, with `"off"`, or under sway (context created, privileged
globals hidden). With `"require"` the launch fails with "does not support
wp_security_context_manager_v1".

A sandboxed window (`weston-flower`) shows up in sway's IPC tree with
`sandbox_engine = org.flatpak`, `sandbox_app_id` = the app ID and
`sandbox_instance_id` = the live instance (whose `info` names the app).

ALSA configuration (§6.4, stand-in `/etc/alsa` and `/etc/asound.conf` files
in the store): the strict profile's dry run binds neither them nor their
store paths. The same profile with `sockets=pulseaudio`, or with
`xdg-run/pipewire-0`, binds both. The time from launch to exec inside the
sandbox is logged.

### `vm-gpu`

File: `gpu.nix`.

GPU paths (architecture.md §6.3 K, §6.4) on a VM with a `virtio-gpu-pci`
device (`-vga none`, 2D because the build sandbox has no virgl) and
`hardware.graphics.enable`. There is no compositor.

Host: a DRM render node exists, `/run/opengl-driver` resolves to
`graphics-drivers`, and the unwrapped probe's `eglinfo` works (control).
`/etc/flatnix/host.json` lists that root, its closure holds Mesa and equals
`nix-store -qR`, and there is no 32-bit root without `enable32Bit`.

A strict app (`devices=dri`): its dry run obeys the invariants of the other
tests (store binds only from its closure and the host closures, device binds
only as granted) and its device binds are exactly Flatpak's dri list present
on the VM, `/dev/dri` and `/dev/udmabuf` (besides the unconditional
`/dev/ntsync`). Inside, `/dev/dri` has the render node and it opens
read-write, `/dev/udmabuf` exists, `/run/opengl-driver` resolves to the
host's root (`-32` absent), its EGL vendor file, lavapipe ICD and
`libEGL_mesa` are readable, `eglinfo -B -p surfaceless` reports an llvmpipe
OpenGL renderer and `vulkaninfo --summary` a llvmpipe (lavapipe) device. The
app's closure has libglvnd, the Vulkan loader and libgbm but no Mesa driver
package, and the dry run binds the host closure's Mesa, so this works only
through the host closure.

The same app with `--nodevice=dri`: its dry run obeys the invariants and
binds no device besides `/dev/ntsync`, no `/dev/dri` or `/dev/udmabuf`
inside, the driver closure still mounted, surfaceless EGL still works.

The 32-bit path is the evaluation check `eval-graphics-32bit`
(`tests/flake-checks.nix`: with `enable32Bit` both tmpfiles link targets,
`graphics-drivers` and `graphics-drivers-32bit`, are `host.json` keys, and
without it there is no 32-bit key).

### `vm-sockets`

File: `sockets.nix`.

Sound, X11 and the a11y bus against real servers in the VM (architecture.md
§6.3, §6.9, §6.10).

Sound: PipeWire, pipewire-pulse and WirePlumber in alice's session, with a
null sink loaded through the host's `pactl`. An app with
`--socket=pulseaudio` sees `PULSE_SERVER=unix:/run/flatpak/pulse/native`,
`PULSE_CLIENTCONFIG=/run/flatpak/pulse/config` (`enable-shm=no`) and
`$XDG_RUNTIME_DIR/pulse/native`, but no `pipewire-0`. `pactl info` inside
reaches "PulseAudio (on PipeWire)". `paplay` plays an 8 s tone into the null
sink and exits 0, and the host sees the stream on that sink with
`pipewire.client.access = "flatpak"`, `pipewire.access.portal.app_id` = the
app ID and a numeric instance ID (PipeWire reads the client's
`/.flatpak-info`). An app with `--filesystem=xdg-run/pipewire-0` reaches
PipeWire natively (`pw-cli info 0` shows the core) and sees no pulse socket.
The strict profile sees none of `$XDG_RUNTIME_DIR/pulse`,
`/run/flatpak/pulse`, `pipewire-0`, `pipewire-0-manager`, has no
`PULSE_SERVER`, and `pactl info` fails, also with `PULSE_SERVER` naming the
host socket.

Audio is not isolated (docs/security-tradeoffs 6.7): a virtual source
(`module-null-sink media.class=Audio/Source/Virtual`) stands in for a
microphone. An app whose profile comes from a Flathub-style entry of the
test's database with `sockets=pulseaudio` records from it with `parec` and
lists a host player's stream with `pactl list sink-inputs`. It also has
`/dev/snd` (the VM loads `snd-dummy`) and opens the card's control device,
with an ACL for alice set by hand in place of a desktop seat's. The same
entry with `--nosocket=pulseaudio` in `apps.<name>.permissions` keeps its
other grants (the entry's `xdg-music:ro`, which the strict profile lacks,
shows that the database profile applies) but has no pulse socket, no
`PULSE_SERVER` and no `/dev/snd`, and `pactl` and `parec` fail, also with
`PULSE_SERVER` naming the host socket.

Playback only (docs/configuration.md "Audio: playback only", trade-off 6.7):
the NixOS module runs the playback-only `pipewire-pulse` for alice. An app
with `audio = "playback-only"`, whose Flathub-style entry declares the
socket, `devices=all` and `xdg-run/pipewire-0`, gets the playback-only
server's socket, no `pipewire-0` and no `/dev/snd` entries. `parec` from the
virtual microphone and from the null sink's monitor gives no data, also with
`PULSE_PROP` claiming `media.category=Manager`, unrestricted access, a
Flatpak client and `flatnix.audio=full`. `pactl` fails to change the sink's
volume or mute, to mute, change the volume of, move (to a second null sink)
or end a host player's stream and to load a module, and the host sees none
of it happen. `pulseprobe.py control`, with the same claims, cannot end the
host player's stream or change the default output. The microphone is not
listed. `pulseprobe.py remote` names a socket of its own in its client
properties. Nothing connects to it, and its PipeWire client is restricted,
on `pipewire-0`, with `pipewire.access.effective = "flatnix-playback-only"`.
`paplay` inside plays a tone into the null sink and exits 0, and the host
sees the stream with `pipewire.client.access = "restricted"` and
`flatnix.audio = "playback-only"`. The Flathub-style app with the full
socket records from the microphone and, through `pulseprobe.py control`,
ends the host player's stream.

PulseAudio and app identity (docs/apps.md "Firefox-based browsers", Cost 2):
two apps with `allowUserNamespaces` and `--socket=pulseaudio`, one with
`--device=all` and one with `--device=dri`, run `pulseprobe.py` in three
roots each: the sandbox's own (`genuine`), a chroot under `$XDG_RUNTIME_DIR`
without `.flatpak-info` (`hidden`) and one with a forged file claiming
`org.flatnix.Forged` and `devices=all` (`forged`), built with `unshare` and
`chroot` only. The app without the option runs `genuine` and `claim` (the
client sets `media.category=Manager` itself). For each, the host reads the
PipeWire client with `pw-dump` while the probe holds the connection.
`genuine` is `pipewire.access = "flatpak"` with the real app ID, with
`media.category = "Manager"` only for `devices=all` and `claim`. `hidden` is
`unrestricted` with no app ID. `forged` is `flatpak` with the forged ID and
`Manager`. Muting the null sink (`SET_SINK_MUTE`) works for every `Manager`
and `unrestricted` client and is refused (`PA_ERR_ACCESS`, sink still
unmuted) for a genuine client without `devices=all`. A record stream from
the sink's monitor delivers audio in every case. The app without the option
cannot create the user namespace (`EPERM`).

X11: a standalone Xwayland on `:5` under sway, started with `-auth` (the
host's own `xdpyinfo` fails without the cookie and with only foreign
cookies). The host Xauthority holds cookies for `:5`, `:6`,
`otherhost/unix:5` and the TCP display `10.0.0.1:5`. An app with
`--socket=x11` and `apps.<n>.x11 = "flatpak"` (raw X11 next to Wayland, with
the Wayland socket present and no network, so Landlock scopes abstract
sockets too) gets `DISPLAY=:5`, `XAUTHORITY=/run/flatpak/Xauthority` holding
exactly `<hostname>/unix:5` with the `:5` cookie, `/tmp/.X11-unix` with only
`X5`, and `xdpyinfo` works. With only the foreign cookies on the host the
filtered file is empty and `xdpyinfo` fails. With `XAUTHORITY` unset
`~/.Xauthority` is filtered. Set but empty, no file is (libXau's
`XauFileName`). The strict profile (`fallback-x11`) gets no `DISPLAY`, an
empty `/tmp/.X11-unix` and no Xauthority while the Wayland socket exists,
and exactly the `sockets=x11` result when `WAYLAND_DISPLAY` names no socket.

a11y: at-spi2-core (`services.gnome.at-spi2-core`). A host process owns
`org.flatnix.A11ySecret` on the a11y bus and the host control reaches it,
the registry's `Introspect`/`Ping` and `RequestName`. The dry run's proxy
argv for the a11y bus is exactly Flatpak 1.18.6's fixed rules
(`--filter --sloppy-names`, the two `--broadcast` and seven `--call` rules,
the second `--filter`,
`--call=<appId>.Sandboxed.*=org.a11y.atspi.Socket.Embedded`) for an app with
`--talk-name=org.flatnix.A11ySecret --own-name=org.flatnix.A11yOwn`, whose
session rules do carry the grants. Inside that app and the strict one:
`AT_SPI_BUS_ADDRESS=unix:path=/run/flatpak/at-spi-bus` (a socket), no host
`$XDG_RUNTIME_DIR/at-spi`, `GetRegisteredEvents` works, `ListNames` shows no
well-known name besides the bus and the registry, and Introspect/Ping on the
registry, Ping of the secret (well-known and unique name) and `RequestName`
are refused. With `options.a11yBus = false` no a11y socket and no
`AT_SPI_BUS_ADDRESS`.

Session bus, names on a desktop shell's connection (architecture.md §6.7): a
host helper owns `org.gnome.Shell`, `org.gnome.Mutter.RemoteDesktop`,
`org.gnome.Mutter.IdleMonitor`, `org.kde.plasmashell` and
`org.freedesktop.Notifications` on one connection. An app with talk to
`IdleMonitor` and `Notifications` gets `--see` plus the `--call` and
`--broadcast` rules of their object paths (no `--talk`). Inside,
`GetIdletime` and `GetCapabilities` work, while calls on the connection's
other objects are refused (`AccessDenied`) by the granted names and by the
unique name. The host reaches all of them.

### `vm-theming`

File: `theming.nix`.

Host theming (architecture.md §6.13). alice's setup is shaped like Home
Manager's: adw-gtk3 in her per-user profile, `adw-gtk3-dark` selected in
dconf and in `~/.config/gtk-3.0/settings.ini` (a store link),
`~/.config/gtk-4.0/gtk.css` linked through a `home-manager-files`-style
store tree and setting the libadwaita header bar and window colour to
`#ff00ff`.

Pixels (grim screenshots of headless sway, most frequent colour of a band at
the top of the header bar): a sandboxed libadwaita app's header is
`#ff00ff`, a sandboxed GTK 3 app's header is adw-gtk3-dark's
`headerbar_bg_color` (read from the theme's CSS) and GTK reports that theme
name. The same profiles with `options.hostTheming = false` show the light
default colours.

Contents. Inside the sandbox:

- The profile theme, a store-linked `$XDG_DATA_HOME/themes` entry and a real
  `~/.themes` theme are found where GTK looks.
- A `~/.themes` link to `~/.ssh` and a `gtk-4.0/colors.css` link to
  `~/secret.txt` are refused (with warnings) and never mounted.
- `bookmarks` stays out.
- The host's `gtk-3.0`/`gtk-4.0` hide the app's own `gtk-3.0/settings.ini`
  and are read-only (`EROFS`).
- The profile's cursor theme and `~/.icons/default` are on `XCURSOR_PATH`.
- `kdeglobals` comes first in `XDG_CONFIG_DIRS`.
- `~/.config/qt5ct` is not mounted for this app without Qt even with
  `QT_QPA_PLATFORMTHEME=qt5ct` (directories come from the chosen plugins'
  keys only).

On the host, the app's own `settings.ini` is unchanged and only an empty
`gtk-4.0` mount point was added. With `hostTheming = false` none of it is
there. The dry run passes `check_bwrap_argv` and has no theming mounts when
off. Theme binds are single store directories, never a profile. `gtk.css` is
bound from its final store target, the `home-manager-files` tree never.
Theming entries from the home, such as the `~/.themes` theme, are
`--ro-bind-fd`, never a path bind. `apps.<name>.hostTheming = false` reaches
the profile, `report.json` and the summary at the end of `report.txt`.

### `vm-theming-qt`

File: `theming-qt.nix`.

Host theming for Qt (architecture.md §6.13). alice's per-user profile has
qt5ct, qt6ct and a Kvantum theme (`share/Kvantum/FlatnixKv`, window
`#ff8000`, with `/share/Kvantum` added by `environment.pathsToLink`), the
system profile the Kvantum plugins and, scanned first, a copy of qt6ct's
platform theme whose metadata names another Qt 6 minor.
`~/.config/qt5ct/qt5ct.conf` (a real file) selects a scheme in
`~/.config/qt5ct/colors` (window `#00ffff`), `~/.config/qt6ct/qt6ct.conf` (a
store link) one in the store (`#ffff00`),
`~/.config/Kvantum/kvantum.kvconfig` the FlatnixKv theme.

Pixels (most frequent colour of a band in the lower part of the window,
whose background is the palette's Window colour): sandboxed PyQt 5 and PyQt
6 apps with `QT_QPA_PLATFORMTHEME=qt5ct` show the qt5ct resp. qt6ct scheme,
with `QT_STYLE_OVERRIDE=kvantum` the Kvantum theme (style `kvantum`). With
`style=kvantum` in qt5ct.conf (no `QT_STYLE_OVERRIDE`) the Qt 5 app gets the
Kvantum plugin and theme too (a configuration value that is a style key).
With `hostTheming = false` the apps show the light default. The Qt 6 app
with no platform theme and the portal's `color-scheme` set to prefer-dark is
dark.

Plugins: the loaded plugin files (`/proc/self/maps`) are the profiles'
packages, never the mismatched copy (skipped with a debug line).
`/run/host/qt-plugins/6` is last on `QT_PLUGIN_PATH`. The qt5ct.conf inside
names the colour scheme by its path in the app's config dir. The dry run
passes `check_bwrap_argv` with the plugins' closures allowed, links only Qt
6 plugins for the Qt 6 app and binds no profile, also with a qt5ct file
naming a file of the system toplevel, `sw/share`, `/etc/static/xdg` and the
per-user profile's `share` (none of them, nor the toplevel, is bound, and
the file itself is `--ro-bind-fd`). An app whose own `[Environment]` sets
`QT_STYLE_OVERRIDE=flatnixsecret;kvantum` and
`QT_QPA_PLATFORMTHEME=flatnixsecret` (host: neither) gets no plugin and no
`~/.config/flatnixsecret`. With the host's `QT_STYLE_OVERRIDE=kvantum` it
keeps Kvantum, still without that directory.

### `vm-dconf`

File: `dconf.nix`.

`dconf.enable` (security-tradeoffs 4.17). The test app takes the app ID
`org.gnome.Calculator`, whose Flathub entry has
`[X-DConf] migrate-path=/org/gnome/calculator/`, and ships two GSettings
schemas: one at that path and one at the app ID's own path
`/org/gnome/Calculator/` (dconf paths are case-sensitive). A script reads
them with PyGObject in the sandbox. The host has a system dconf database
with a default (`sysdefault`) and a lock (`locked`) at the app ID's path and
a default (`migdefault`) at the `migrate-path`. alice sets `migrated` with
`dconf write`.

With a copy of the profile without `options.dconf`, the sandbox (GLib's
keyfile backend) has no `/etc/glib-2.0/settings`, sees the schema's
defaults, and no keyfile is written. With the option, the first start sees
the system default and the lock of the app ID's path (not writable, and a
write is refused), not the default at the `migrate-path` (as in Flatpak,
which gives defaults and locks only for the app ID's path and `paths`), and
alice's value. The app's own write lands in
`~/.var/app/<appId>/config/glib-2.0/settings/keyfile`, not in dconf. A value
alice sets afterwards does not reach the app at the next start (the copy is
made once).

### `vm-dbus-precedence-broker`, `vm-dbus-precedence-dbus-daemon`

File: `precedence.nix`.

Verification item §8.1, with `wrapServicePackages = false`: the bus has a
wrapped copy (sw/) and a raw copy (`services.dbus.packages`) of the same
service. The test asserts that activation starts the sandboxed copy. If it
fails, `wrapServicePackages = false` is unsafe with that bus implementation.

The system runs with `onlyListedApps`. The test app is listed. swayimg is not,
so it has to be the plain package and only counts in `flatnix report`.

### `vm-dbus-names`

File: `dbusnames.nix`.

Session-bus names that an app asks for from inside its sandbox, with a
StatusNotifierWatcher and an `org.kde.KWin` stand-in on the host bus. A
dbus-python client asks for each name with `dbus.service.BusName`, as a
tray icon does.

- An app with a Flathub ID whose tray item name is outside its grants
  (`com.protonvpn.www`, which asks for
  `org.kde.StatusNotifierItem-proton.vpn.app.gtk-<pid>`): the proxy hides
  that name (`ServiceUnknown`), as under Flatpak. Names under the app ID,
  the MPRIS name and the app's own grant are granted. The watcher, which
  the app may talk to, is visible and refused (`AccessDenied`). The app
  runs as PID 2, as under Flatpak.
- `FLATNIX_LOG_DBUS=session` logs the refused `RequestName`.
- An app with the grants that docs/troubleshooting.md recommends
  (`--own-name=org.kde.StatusNotifierItem-proton.vpn.app.*` and
  `--own-name=org.kde.StatusNotifierItem-2-1`, through
  `apps.<name>.permissions`) gets those names and no other under
  `org.kde`.
- The same app may write to `xdg-download`. While alice has no
  `user-dirs.dirs`, every start warns on stderr that saved files are lost,
  one notification says so, and `flatnix doctor` lists the app. After
  `xdg-user-dirs-update` nothing is said and `~/Downloads` is shared.

The `proxy-parity` flake check compares the same proxy rules with Flatpak's
for every Flathub app without a VM.

### `vm-audit`

File: `audit.nix`.

Audit mode ([`docs/troubleshooting.md`](../../docs/troubleshooting.md#audit-mode)).
An app without grants talks to a host service, asks to own a name and talks
to `org.kde.KWin`. That is a host-escape name with a stand-in on the host
bus. The proxy refuses all three. At exit the launcher prints the lines for
the first two and names the third without a line. A second app has the printed
lines in `apps.<name>.permissions`. The same calls then reach both names, and
its audit suggests nothing more. Without `FLATNIX_AUDIT` nothing is printed.

### `vm-electron`

File: `electron.nix`.

The apps element-desktop, signal-desktop and chromium (architecture.md 8.3)
from `systemPackages`, with `chromiumSandbox = "disabled"` for both kinds.
By default, browsers are not wrapped without Spawn and use zypak with it
(see `vm-zypak`). The checks:

- The Electron profiles carry the `nix-electron:base` layer and
  `ELECTRON_DISABLE_SANDBOX=1`, chromium's the `nix-chromium:base` layer and
  `command.extraArgs = ["--no-sandbox"]` (and no variable).
- The X11 policy (docs/wayland-only.md §2.3): no profile has unconditional
  `x11` (element-desktop and chromium are `wayland` + `x11` on Flathub and
  get `fallback-x11` with the `policy:x11=wayland-preferred` layer, and
  signal-desktop declares `wayland` + `fallback-x11` and is given raw X11
  for the test with `apps.signal-desktop.permissions = [ "--socket=x11" ]`,
  which is rewritten the same way). No profile has Ozone variables, Ozone
  arguments or a `nix-ozone` layer, because the policy sets no per-tool
  settings. No app is started with an `--ozone-platform` flag (current
  Electron and Chromium pick Wayland themselves).
- Each app is started as a user service in the headless sway with
  `DISPLAY=:0` (sway's Xwayland is available) and with `--disable-gpu`. The
  VM has no GPU, and Signal otherwise sometimes never maps its window after
  the GPU process fails on EGL. Each app is still running after 20 s
  (Flathub's Chromium grants `home`, so the `~/.ssh` check is skipped for
  it). It owns an `xdg_shell` window (native Wayland, not Xwayland) in
  `swaymsg -t get_tree` that came through its Wayland security context
  (`sandbox_engine` `org.flatpak`, `sandbox_app_id` = app ID). That process
  has the app's `/.flatpak-info`, seccomp, NoNewPrivs, no capabilities, no
  `DISPLAY` and an empty `/tmp/.X11-unix`.

A `grim` screenshot of each window is copied to the test output
(`element-desktop.png`, `signal-desktop.png`, `chromium.png`).

x11-only Electron app (architecture.md §6.6 step 6): a minimal app on
nixpkgs' `electron` (Chromium 156, which picks its Ozone platform from
`XDG_SESSION_TYPE` alone) with `replacePermissions` `[ipc, x11]` (the shape
of Flathub's `dev.ftb.ftb-app`), started with `DISPLAY=:0` in the Wayland
session. The checks:

- Its profile has `sockets = ["x11"]`, the `nix-electron:program` layer and
  `ELECTRON_DISABLE_SANDBOX=1`.
- It maps a viewable window with its title on sway's Xwayland (`xwininfo` on
  `:0`, and a view sway makes of it has `shell` `xwayland`), logs
  `--ozone-platform=x11`, and its browser process has the app's
  `/.flatpak-info` and seccomp.
- The host's and the user manager's `XDG_SESSION_TYPE` are `wayland`
  (otherwise Chromium would pick X11 on its own).
- A shell started through each profile sees `XDG_SESSION_TYPE=x11`
  (`wayland` for the negative control below), `DISPLAY=:0` and no
  `WAYLAND_DISPLAY` (a Chromium process's own `/proc/<pid>/environ` is
  empty: it reuses that memory for its process title).

Negative control: the same app with `apps.<n>.environment.XDG_SESSION_TYPE =
"wayland"` (the app's own value wins, so the sandbox keeps the host's type)
exits with "Failed to connect to Wayland display".

Chromium's process singleton: a second launch while the first runs exits
with `requestSingleInstanceLock()` false and the first gets
`second-instance` (the per-app `/tmp` is shared, as in Flatpak). After
`SIGKILL` of the whole unit `SingletonLock` (`<hostname>-2`: the app is pid
2 in its namespace in every run) stays behind, and the next launch (started
once sway has dropped the killed instance's window) gets the lock, replaces
the link with its own (newer than a file written after the kill) and shows
its window (Electron's `ready-to-show`), viewable on Xwayland.

In both subtests, sway's view of the X11 window is logged, not asserted.
wlroots sometimes never pairs a mapped X11 window with its Wayland surface,
so sway never makes a view of it: about 1 in 100 starts on CI, first starts
and restarts alike. The window is then viewable, has `WM_STATE` Normal and
is in `_NET_CLIENT_LIST_STACKING`, but never in `_NET_CLIENT_LIST`, and a
repaint by the app does not change that. This is the compositor's behaviour,
not the sandbox's. The log line starts with `WARNING (not a failure)` and
has the root window's client lists. Skipped in `vm-electron-inner-sandbox`.
Needs 4 GiB guest RAM.

### `vm-electron-inner-sandbox`

File: `electron.nix` (`innerSandbox = true`).

Negative control: `apps.<n>.environment.ELECTRON_DISABLE_SANDBOX = null`
removes the variable again, and chromium's own wrapper script is started
through `flatnix-run` with chromium's profile as an argument of its
interpreter (bash is not one of the group's programs, so the launcher adds
no `--no-sandbox`, and everything else is the same). All three must die at
start in Chromium's sandbox setup, with the "SUID sandbox helper" (or "No
usable sandbox") FATAL error in their output. They run without core dumps
(`LimitCORE=0`, `ulimit -c 0`): systemd-coredump keeps an aborting process
alive until its core is written, which on slow runners outlasts the checks'
time limits and would count a dying app as running.

### `vm-fhs-env`

File: `fhs.nix`.

FHS mode (architecture.md §5.10, §6.14), offline, x86_64 only. The package
is a steam-run-style multi-arch `buildFHSEnv` with:

- runScript `exec "$@"`
- 32-bit zlib
- a 32-bit test program `hello32.c` with interpreter `/lib/ld-linux.so.2`
  and no RPATH or store references
- the test app's checker and probe
- a desktop entry, so it is wrapped from `systemPackages` without forcing
- a package `extraBwrapArgs` entry `--bind /srv /srv`

Profile: `fhs.rootfs`/`init`, the wrapper and `command.default` run the
launcher's script (`source <init>`, then the commands of its own `/init`,
both in the closure), two `glibcEtc` entries, layer `nix-fhs:multiarch` and
feature `multiarch`, the package's bubblewrap script, `bubblewrap` and
`container-init` outside the closure, the `/srv` bind listed as dropped, the
manifest's `fhs.check` and `fhs.multiarchFilter` set and both `CHECK`s in
`system.build.flatnixReport`. The dry run passes `check_bwrap_argv` with the
two FHS exceptions (root entries at `/usr`, `/lib*`, ... and a read-only
`<glibc>/etc` tmpfs with its two links), has no `/.host-etc`, no host `/etc`
entry beyond flatnix's set, no host directory bind and no `/srv`.

Inside: the 32-bit program runs (`sizeof(void *) == 4`, `zlibVersion()`), so
ld-linux, libc and libz come from the root's `ld.so.cache`, which holds 64-
and 32-bit libz. The sandbox has the app's `/.flatpak-info`, seccomp,
NoNewPrivs, no capabilities, no `/.host-etc` and no `/etc/static`. The
checker passes `check_common_sandbox` from inside the root (strict profile:
no network).

The same root with `apps.<n>.permissions = [ "--disallow=multiarch" ]`: the
32-bit program dies of SIGSYS (exit 159), the 64-bit ldconfig still builds
the cache, and the probe sees every Flatpak-blocked syscall blocked. Its
`fhs.multiarchFilter` is false and the report has no multiarch `CHECK`.

nixpkgs' `steam-run-free` (forced with `extraPackagesToWrap`, app ID
`org.flatnix.steam-run`, Steam's two bwrap options dropped and reported like
any other, `fhs.check` and `fhs.multiarchFilter` set, both `CHECK`s in the
report): runs the 32-bit program copied into
`~/.var/app/org.flatnix.steam-run` (which cannot run on the host).

Two launchers of one root: `flatnix-vmtest-fhs-two-a` and `-b`, two
`buildFHSEnv` with the same name and packages, so one rootfs, but different
`executableName` and `runScript`. `-a` links `-b`'s launcher into its
`bin/`. The result is one profile, a different script and a different
`/init` per launcher, the dry run passes, and each prints its own
runScript's marker (never the other's) and then runs in the sandbox
(seccomp, NoNewPrivs, `/.flatpak-info` of the app, the root's `/usr/bin`).

Not covered: Steam itself (`vm-steam-fhs`), real games, Proton, the Steam
Linux Runtime, 32-bit GPU drivers.

### `vm-steam-fhs`

File: `steam.nix`.

Steam in FHS mode and pressure-vessel-shaped Spawn relaunches (docs/spawn.md
§10.4, §13), offline, x86_64 only, 3 GiB guest RAM. `programs.steam.enable`
with Steam (unfree) from a second nixpkgs instance with
`allowUnfreePredicate`. `programs.steam.extraPackages` has a test-tools
package (checker, probes, Spawn client) and a 32-bit test program. The real
flatpak-portal is run by flatnix's own `flatnix-flatpak-portal.service`
(default mode A).

Profile: app ID `com.valvesoftware.Steam` from Flathub, `fhs` root, features
`devel`/`multiarch`/`bluetooth`/`per-app-dev-shm`, `devices=all`,
`persistent=.`, `options.spawn = all` from the test's
`apps.steam.spawn = "all"` and raw `x11` next to `wayland` (no
`fallback-x11`) from its `apps.steam.x11 = "flatpak"` (the documented
settings, nothing is built in), Steam's two `extraBwrapArgs` dropped and
reported (`CHECK`, and the manifest's `fhs.check` and `fhs.multiarchFilter`
are true), no bubblewrap or container-init in the closure.

Dry run: invariants with the FHS exceptions, no `/.host-etc`, no host
directory bind, `--dev-bind /dev /dev`.

Inside (`flatnix-run --profile <Steam's> -- <tool>`): the common sandbox
checks (Steam's `x11` socket gives `DISPLAY` and the launcher's own
`XAUTHORITY`), `personality(PER_LINUX32)` and `perf_event_open` pass (the
devel-multiarch-bluetooth filter), `$HOME` is Steam's data directory and the
user's home is invisible, `/dev/input`, `/dev/vda`, `/dev/uinput`,
`/run/udev`, `/run/opengl-driver-32/lib`. A 32-bit program runs through the
root's `ld.so.cache`, which lists `/run/opengl-driver-32/lib`.

Relaunch from inside Steam's sandbox (Spawn without `SANDBOX`, `usr-fd` of a
runtime tree in Steam's data, `EMPTY_APP`, `SHARE_PIDS`, `NOTIFY_START`):

- `/usr` and `/bin` are the tree, the tree's `etc/ld.so.cache` and other
  entries are at `/etc` but its `passwd` is not, `/app` empty,
  `/run/parent/{usr,lib32,etc/profile,app,nix/store,run/opengl-driver-32/lib}`,
  same app ID and filter, own instance with `instance-path`, the caller's
  pid visible, cwd and caller variables applied, fixed variables win,
  `unset-env` works.
- `app-fd` is at `/app`.
- A plain relaunch keeps the FHS root, network and Steam's home.
- `NO_NETWORK` gives only `lo` and no `network` in `[Context]`.
- A nested display server in Steam's sandbox (as gamescope in a launch
  option: a fake X server on `:43` with abstract and path socket, a fake
  Wayland socket `vmtest-nested-0` in the runtime directory. The host has a
  fake X server on `:42` as the session's): a relaunch whose caller passes
  `DISPLAY=:43` and `WAYLAND_DISPLAY=vmtest-nested-0` (plus a foreign
  `XAUTHORITY` and `WAYLAND_SOCKET`) reaches both nested servers and keeps
  flatnix's `XAUTHORITY`, a relaunch without them reaches `:42` and has the
  session's `WAYLAND_DISPLAY` (docs/spawn.md §5.12 B).
- A non-`O_PATH` `usr-fd`, a file, `/usr` or `/etc` as `usr-fd`, and
  option-like `argv[0]` give 125.

Steam itself (user service in sway, Xwayland `:0`):

- `/usr/bin/steam` unpacks its bootstrap into
  `~/.var/app/com.valvesoftware.Steam/data/Steam`.
- Every Steam process (bootstrap script, `steam.sh`, the runtime's
  `setup.sh`, `srt-logger`, zenity, the 32-bit `ubuntu12_32/steam` client)
  runs with the app's `/.flatpak-info`, seccomp and NoNewPrivs.
- Steam's own `steam-runtime-check-requirements` passes, including its
  Flatpak sub-sandbox check
  (`steam-runtime-launch-client --app-path= --share-pids`, a real relaunch
  through flatpak-portal and flatnix-spawn).
- The 32-bit client then stops with "Steam needs to be online to update"
  (logged as `OBSERVED:`, not asserted).
- Nothing appears in `~/.local/share/Steam` or `~/.steam`.

### `vm-fhs-libs`

File: `fhs-libs.nix`.

64-bit libraries of FHS roots through the root's `ld.so.cache`
(architecture.md §5.10, §6.14), offline, x86_64 only, 3 GiB guest RAM. A
64-bit test program `dlprobe.c` (interpreter `/lib64/ld-linux-x86-64.so.2`,
no RPATH or store references) loads `libXtst.so.6` with `dlopen` and with
`dlmopen(LM_ID_NEWLM)` (as Steam's 64-bit client loads `steamui.so`, whose
dependency `libXtst.so.6` is a 64-bit-only package of Steam's root).

Roots: a multi-arch `buildFHSEnv` with `libxtst` in `targetPkgs`, the same
without `multiArch`, and Steam's (`programs.steam` with the test program in
`extraPackages`, `apps.steam.spawn = "all"`, `apps.steam.x11 = "flatpak"`).
Each is checked in the plain `buildFHSEnv` (nixpkgs' bubblewrap, outside
flatnix, for Steam `steam-run`), inside the flatnix sandbox after the
launcher's init, and for Steam in two Spawn relaunches from inside its
sandbox (plain, and `EMPTY_APP`/`SHARE_PIDS` as
`steam-runtime-launch-client --app-path= --share-pids`). A diagnostics
script logs `ldconfig -p`, `/etc/ld.so.cache`, `/etc/ld.so.conf`, the
loader's `<glibc>/etc`, the mounts and `LD_DEBUG=libs`.

Then a pressure-vessel-shaped relaunch (`usr-fd`, `EMPTY_APP`/`SHARE_PIDS`)
from Steam's sandbox, as Steam's `steamrt64` client re-execs into the Steam
Linux Runtime: `/usr` is a runtime tree with `libflatnixrt.so.1` only in
`usr/lib/x86_64-linux-gnu` and its own `etc/ld.so.cache` (`ldconfig -r`),
whose `/lib64/ld-linux-x86-64.so.2` is the FHS root's Nix glibc loader
(pressure-vessel takes glibc over from the graphics provider at
`/run/parent`). The test program, run with that loader, must find the
library with `dlopen` and `dlmopen` through `<glibc>/etc/ld.so.cache`, which
leads to the relaunch's `/etc/ld.so.cache`, once a plain file and once
pressure-vessel's Flatpak-mode chain through
`$XDG_RUNTIME_DIR/pressure-vessel/ldso`, and every `<glibc>/etc` of the root
(64- and 32-bit) must hold the two links and `rpc` and be read-only.

Then two runtimes behind that one cache path, as Steam's client container
and its games: a long-running relaunch of runtime a (the client) regenerates
`ld.so.conf` and `ld.so.cache` there with ldconfig (as pv-adverb), the
caller resets the directory before each game (as `bind_runtime_ld_so`), game
1 (runtime b, another library) regenerates its own and keeps running while
game 2 (runtime a) does the same. Later programs in the client and in game 1
must still find their runtime's library with `dlopen` and `dlmopen` through
their own cache, game 2 its own, and the caller's directory must still hold
only the links (docs/spawn.md §5.12 A).

Not covered: the Steam client after its update (`steamrt64`), which needs
the network.

### `vm-cli`

File: `cli.nix` (`part = "base"`).

Sandboxes for command-line tools (docs/cli-sandbox.md §8) with a stand-in
agent (`agent.py`) wrapped through `security.flatnix.cli.*`, no compositor.
The `agent` entry has the git example from
[`docs/cli-sandbox.md`](../../docs/cli-sandbox.md)
(`projectRootMarkers = [ ".git" ]`, a bind of `~/.gitconfig`) and the
default `protectHostExecuted`. Started from a subdirectory of a git
checkout:

- It reads and writes the project (the cwd stays the subdirectory), commits
  with the bound git configuration, keeps state in `~/.var/cli/agent` across
  runs (also `getpwuid`), reaches a VM-local HTTP server (the `offline`
  entry does not), but not a host abstract unix socket that the host reaches
  (`EPERM`: Landlock IPC scoping, `security.flatnix.landlock = "auto"`).
- It cannot see `~/.ssh`, another repository, the real home, `~/.var/app` or
  another entry's home, nor the session bus, system bus or Nix daemon
  socket.
- `.git/config`, a hook, a new hook, `.envrc` and `.direnv/` (old and new
  files) are `EROFS`, `.git` and `.envrc` cannot be moved (commits still
  work), writes to the real home, `/`, `/etc` and the store never reach the
  host.
- Host variables outside the allowlist (`SSH_AUTH_SOCK`, `DISPLAY`,
  `NIX_REMOTE`, a secret) are absent, `envPassthrough` and `env` work.
- `unshare(CLONE_NEWUSER)` is `EPERM`.
- `/nix/store` lacks a path outside the closure.

With the defaults (`offline`) the project is the working directory and no
git configuration is bound.

A linked worktree does not see the main checkout's git directory, and its
`.git` file is read-only, as is a submodule checkout's. A linked worktree
inside the project cannot change the shared configuration but commits. In a
project without the default paths nothing is left on the host after a launch
(and the tool can create `.envrc`). A link planted at a default path
(`.direnv -> /tmp`) exits 125 with a message that says it may have been
planted and how to drop the entry.

In a project with `.claude/settings.json`, `.claude/hooks/check.sh`, `.codex`
and `.mcp.json` these are `EROFS`, a temporary file renamed over them is
`EBUSY`, and they are unchanged on the host. A new skill in an existing
`.claude/skills` is `EROFS` too. Other files in `.claude` stay writable. At
exit a new `.claude/settings.local.json` and a new `.claude/skills` are
reported, a new `.github` with only a workflow is not. A linked
`.claude/skills` exits 125 with a message that names the link and the entry
to drop.

Started in a directory of checkouts (`~/ws` with `~/ws/repo1/.git`, no
`.git` of its own) the protected files of `repo1` are `EROFS` too, the rest
stays writable and the launcher prints no notice. Started in `repo1` its
`.git/config` is `EROFS` as well. With
`protectHostExecuted = [ ]` (`open`) a new hook, `.envrc` and
`git config --local` reach the host.

Project roots `$HOME`, `~/.var` and a home with a root marker exit 125. A
directory without a marker is the project, with a notice. A working
directory or `flatnix-shell DIR` reached through a planted link to `~/.ssh`
exits 125, a link inside the project is fine.

`flatnix-shell` with a DIR, with the default entry and with a shell-only
entry works. `/`, `$HOME` and an unknown entry exit 125.

On a pty the agent has the terminal (window-size ioctl works, `TIOCSTI` is
`EPERM`, it reads `hello`) and the shell gets it back. `exit 42`, a SIGTERM
death (143) and SIGINT to the launcher (handler, 102) propagate. A terminfo
entry that only the system profile has is found through the rewritten
`TERMINFO_DIRS`. `/etc/hostname` inside is the host's name and equals
`uname -n`. `system.build.flatnixReport` has a `cli sandboxes` section
listing every entry with its grants (`report.txt` and `report.json`).

C2 against a host that has the sockets: with stand-in listeners at
`$XDG_RUNTIME_DIR/wayland-1`, `pipewire-0`, `pulse/native`, `at-spi/bus` and
`/tmp/.X11-unix/X0`, and the document portal's mount at
`$XDG_RUNTIME_DIR/doc`, the agent (with the environment naming them) sees
and reaches none of them, nor `/dev/dri`, `/run/host/fonts`,
`/run/host/share/icons` or `/run/flatpak/doc`, and `AT_SPI_BUS_ADDRESS` is
unset. The `pt` entry (`portals = true`, `checker.py` as the tool, the
session module's document portal): a `Documents.Add` from inside is granted
to exactly `org.flatnix.cli.pt`. `org.flatnix.HostSecret` (also by unique
name), `org.freedesktop.systemd1` and `org.freedesktop.Flatpak` are neither
listed nor reachable (the host reaches all three), `BecomeMonitor` and
`UpdateActivationEnvironment` are refused, and `RequestName` works only
below the entry's ID.

### `vm-cli-grants`

File: `cli.nix` (`part = "grants"`).

The grants:

- `ssh-add -l` lists the VM agent's key with `allowSshAgent` (`~/.ssh` still
  invisible).
- `nix-store --add` works through the daemon with `allowNixDaemon` (the path
  is in the host store, the whole store is listed, still no network).
- With `allowUserNamespaces` `unshare -U` and a nested `bwrap` work, also
  with a fresh `--proc /proc` (no `mount_too_revealing` refusal on this
  kernel), while `setns` stays `EPERM`, `clone3` `ENOSYS`, and a remount
  from a nested namespace cannot make the read-only `.git/config` (default
  `protectHostExecuted`) writable.
- `homePerProject` gives two projects two homes.
- `inheritPath` runs `hello` from the caller's store `PATH` and drops
  `/run/current-system/sw/bin`.
- `projectReadOnly` makes `.envrc`, `conf/run.sh` and a missing directory
  read-only, `conf` and `.envrc` cannot be renamed, an unlisted file stays
  writable, and a `.envrc` that is a symbolic link refuses the launch.

With `allowNixDaemon`, `/etc/nix/nix.conf` (a link into `/etc/static` on the
host) is the host's file and not a link, `nix config show` reports the
host's experimental features and substituters, and a mode-0600
`/etc/nix/netrc` and `/etc/static` are invisible. A `NIX_PATH` entry that is a
link in the home directory arrives as the store path it leads to, one for a
private file does not arrive.

A read-write bind with `readOnly = [ "hooks" "settings.json" "plugins" ]`: a
new file reaches the host, the listed paths are `EROFS` and cannot be
renamed, the missing `plugins` cannot be created, and a link at `hooks`
refuses the launch. Started in the bind's source or its parent (the
read-write project root would hold the `readOnly` paths) it exits 125.

A bind of `/etc/vmtool` shows the rules in it, a link into `/etc/static` on the
host, and not the mode-0600 key beside them. The tool cannot change it.

A read-write bind of `~/.local` shows Flatpak's user directory and flatnix's
override directory empty. Writes there do not reach the host, and neither they
nor their parent directories can be renamed. Its `readOnly` path is `EROFS`. If
Flatpak's directory is a link, the launch exits 125.

A read-write bind or grant of a directory that holds the project keeps the
project's `.git/config`, hooks and `.envrc` `EROFS`, at its own path and in the
private home. The directories above them cannot be renamed. With 30
repositories in the project and a soft limit of 256 open files the launch still
starts, and the tool gets the limit of 256.

Portals (`portals = true`) are not covered (no portal stack in this VM).

### `vm-x11-policy`

File: `x11policy.nix`.

The X11 policy (docs/wayland-only.md §2) against a standalone Xwayland `:5`
with cookie authentication under headless sway. Test apps built with
`replacePermissions`: `wx` (`wayland` + `x11`) has `fallback-x11;wayland` in
its profile and `/.flatpak-info` and the `policy:x11=wayland-preferred`
layer. Inside there is no `DISPLAY`, `/tmp/.X11-unix` is empty and
`xdpyinfo` fails while the Wayland socket exists, and with `WAYLAND_DISPLAY`
naming no socket it gets X11 (fallback). Sway listens on `wayland-1`. The
launcher keeps that X11 grant and warns
`WAYLAND_DISPLAY=… names no socket, but wayland-1 is live, so the app gets X11 instead of Wayland`,
with the `systemctl --user import-environment WAYLAND_DISPLAY` advice. With
`WAYLAND_DISPLAY` removed from the launch environment (`env -u`) `wx` also
gets X11, and the launcher warns once that a Wayland compositor is running
(`wayland-1`) but `WAYLAND_DISPLAY` is not set. No warning for the normal
launch with `WAYLAND_DISPLAY` set, for `x11 = "flatpak"` (debug line
`live-wayland=unchecked`), for `xo` (X11 declared, not a fallback), or with
`XDG_SESSION_TYPE=x11` (a nested compositor: the message is in the debug log
only). `xo` (`x11` only) keeps X11 (`xdpyinfo` works).
`apps.<n>.x11 = "flatpak"` keeps raw `x11` next to `wayland`.
`apps.<n>.x11 = "deny"` gives no X11 on either session. `/.flatpak-info`
`sockets=` equals the profile for each. `FLATNIX_DEBUG=1` logs
`x11: policy=… has-wayland=… allowed=… live-wayland=…`.

`condwl` (`--socket-if=wayland:has-wayland` + `x11`) counts as a Wayland
app: `fallback-x11;if:wayland:has-wayland`, no X11 but the Wayland socket on
a Wayland session, X11 without one. Its `deny` variant keeps Wayland.

`report.txt` has `NOTE: X11 app` for `xo`, the `CHECK: x11 -> fallback-x11`
with the user-granted hint for `wx`, the `x11 -> fallback-x11` line for
`condwl` and the "will not start" `CHECK` for the denied x11-only app.

A hand-edited profile with `x11` next to `wayland` under `wayland-preferred`
is refused by `--check-profile` and at launch (exit 125).

`XDG_SESSION_TYPE` inside (architecture.md §6.6 step 6): `x11` for `xo` on
the Wayland session (also under a host type of `tty`) and for `wx` without
Wayland, `wayland` for `wx` and `condwl` under host types `wayland`, `tty`
and `x11`, the host's value for `flatpak` (both displays) and `deny-xo`
(none). `FLATNIX_DEBUG=1` logs
`session type: XDG_SESSION_TYPE="wayland" -> "x11"` for `xo`.

### `vm-xorg`

File: `xorg.nix`.

X11 on a real Xorg server instead of Xwayland. lightdm logs alice in to an
X11 session (Xorg `:0` with IceWM, no Wayland compositor), as nixpkgs' own
X11 tests do. The display manager writes the cookie and exports `DISPLAY`
and `XAUTHORITY` to the user manager. The test launches with those values.
Preconditions: the server is `Xorg` (no `Xwayland` runs), it listens on the
abstract socket `@/tmp/.X11-unix/X0`, and the host's Xauthority has one
cookie for `:0`. The test then adds cookies for `:7` and for another host's
`:0`.

`x11` (`sockets=x11`) and `fb` (`wayland` + `x11`, which
`x11 = "wayland-preferred"` turns into `fallback-x11;wayland`) get the
session's `DISPLAY`, `XAUTHORITY=/run/flatpak/Xauthority` with exactly the
`:0` cookie of the host file, `/tmp/.X11-unix` with only `X0`, and a
working `xdpyinfo` without a network. `fb` gets X11 because no Wayland
compositor runs (`FLATNIX_DEBUG=1`: `has-wayland=false allowed=true`).

`deny` (`x11 = "deny"`, `sockets=x11` and the network): no `DISPLAY`, no
`X0`, no cookie, `xdpyinfo` fails, and Landlock refuses the X server's
abstract socket (`EPERM`) without a launcher warning. `denyoff` (the same
with `landlock = "off"`) reaches the abstract socket, as under Flatpak, and
the launcher warns that the withheld X server stays reachable.

### `vm-landlock`

File: `landlock.nix`.

Landlock IPC scoping (docs/wayland-only.md §3) on the 6.18 test kernel.
No app's launch warns "not using Landlock", and `FLATNIX_DEBUG=1` prints
`landlock: ABI N, scoped abstract-unix-socket,signal`.

Dry runs: `{"abi": >= 6, "scoped": ["abstract-unix-socket", "signal"]}` for
network apps, `null` with `landlock = "off"`, `["signal"]` for an app
granted X11 with the network and a local `DISPLAY`, both scopes for X11
without the network. An app with `shared=network` gets `EPERM` for the host
listener's abstract socket and the X server's `@/tmp/.X11-unix/X5` while the
same TCP listener works. With `landlock = "off"` both connect (Flatpak's
behaviour).

Abstract sockets within one sandbox (same process and a child) work. A
second instance of the same app cannot reach the first's (`EPERM`), the host
and an unscoped sandbox can.

Signals: a process that joins the sandbox's pid namespace from outside (root
`nsenter -p` with alice's uid, as `flatpak enter` would) is outside the
domain: `kill` and `pidfd_send_signal` from inside give `EPERM` and it
survives. With `landlock = "off"` it dies. Killing the app's own child
works.

X11 + network: `xdpyinfo` works (signal scope only). Negative control: the
app adds the abstract scope itself and `xdpyinfo` then fails (libxcb does
not fall back on `EPERM`). X11 without the network works under both scopes.

`ssh-add -l` (ssh-agent) and `gpg-connect-agent` (gpg-agent) work through
their path sockets.

`x11 = "deny"` with the network: `denynet` gets both scopes and `EPERM` for
`@/tmp/.X11-unix/X5`. `denyoff` (`landlock = "off"`) reaches it, its
launcher warns that the X server's abstract socket stays reachable and the
report has `NOTE: X11 withheld, but landlock = off` (also for the default
policy's `off` app, no warning without a local `DISPLAY`).

TCP X displays (a documented limit): there is a second Xwayland
`:6 -listen tcp` with the same cookie file. `denynet` and `denyhome`
(`x11 = "deny"`, network, `--filesystem=home`) get `EPERM` for
`@/tmp/.X11-unix/X6` but reach `127.0.0.1:6006`. `denyhome` reads the cookie
and `xdpyinfo -display 127.0.0.1:6` works, `denynet` is refused by the X
server. Only `denyhome` has `NOTE: X11 withheld, but network + home access`
in the report. The launcher warns at start: no warning while nothing listens
on ports 6000-6063 (`:5` has `-nolisten tcp`). With `:6` up, `denynet` and
`denyhome` get "an X server listens on TCP … :6006 (display :6)" and
`x11net` (X11 granted) and `x11` (no network) get nothing. A bare python
listener on `127.0.0.1:6040` gets the softer "a service listens on TCP …"
wording with "If it is an X server, …", and the strong one with
`DISPLAY=localhost:40` (as `ssh -X` sets it). Once it stops, no warning.

### `vm-landlock-unavailable`

File: `landlock.nix` (`withLandlock = false`).

The same VM booted with `lsm=` without `landlock` (the test checks that the
kernel is 6.12 or later): apps start without it, and each launch warns once
"not using Landlock" and names `lsm=` (not with `landlock = "off"`, and the
errors of `require` and `denynet` name it too). The dry run has
`"landlock": null`, the host's abstract socket is reachable as in Flatpak,
abstract sockets inside work), and `apps.<n>.landlock = "require"` refuses
to start with exit 126, as does `denynet` (`x11 = "deny"` with the network
fails closed). A network app with a local `DISPLAY` and `denyoff` start with
the warning.

### `vm-network`

File: `network.nix`, with `netcheck.py` inside the sandboxes.

Per-app network control (docs/configuration.md, "Network control"). Two VMs
on the test LAN: `server` listens on TCP 8080 on its LAN address and on
`203.0.113.2`, a non-private address that stands in for the internet.
`machine` runs the session, a resolver on its loopback (`dnsmasq` on
`127.0.0.1`, which knows `inet.test` and `lan.test`) and the session's host
listener (TCP on `127.0.0.1` and an abstract socket).

- `net` (the default, `landlock = "off"`): reaches the host listener, its
  abstract socket, the LAN and the internet address. Its dry run has no
  pasta.
- `nolo` (`network = "no-loopback"`, `landlock = "off"`): the host listener
  and its abstract socket give `ECONNREFUSED` (only the netns keeps them
  out). The LAN and the internet address work, `inet.test` resolves through
  the loopback resolver. A port it listens on is not reachable from the host
  (`ss` shows no host socket on it) nor from `server`.
- `nolo` and `nolan`: a listener on all addresses of `machine` is not
  reached through `machine`'s own addresses (`EACCES` from a rule, or
  `ECONNREFUSED` for the address pasta copied into the namespace). The app
  cannot delete the `no-lan` rule for `10/8`, add a rule of its own or
  delete the packet filter's tables (`EPERM` for each). Ports 80 and 853 of
  the two resolver addresses give `EACCES`.
- `nolo` and `nolan`, with the namespace's `rp_filter` 0 and 2: TCP and UDP
  sockets that use `SO_BINDTODEVICE`, `IP_PKTINFO`, `IP_UNICAST_IF` or a
  bound source address (`netcheck.py bound`) reach the internet address and
  DNS, and under `nolo` the LAN. To the host's addresses, and under `nolan`
  to the LAN, multicast and broadcast, each attempt fails, and packet
  sniffers on both machines (`netcheck.py sniff`), each attempt with a
  port of its own, see none of them.
- `nolan` (`network = "no-lan"`): as `nolo`, and the LAN address,
  `lan.test`, `169.254.1.1`, `10.0.2.2`, `fd12::1` and `fec0::1` give
  `EACCES`, as does port 80 on the two resolver addresses (the DNS exemption
  is port 53 only). Its dry run scopes abstract sockets with Landlock.
- `nonet` (`network = "no-lan"` without `shared=network`): no pasta, and
  nothing outside its namespace is reachable.
- The dry runs of `nolo` and `nolan` show pasta with
  `--map-host-loopback none` and `none` for `--tcp-ports`, `--udp-ports`,
  `--tcp-ns` and `--udp-ns`. Their profiles carry `tools.pasta`.
- No `pasta` process is left once the apps have exited.
- Last, with nf_tables unloaded and module loading off, `nolo` and `nolan`
  exit 126 with `adding the packet filter failed` and the app does not run.
  `net` starts.

### `vm-host-services`

File: `hostservices.nix`.

Forwarding paths that need a host service or a device, each with a granted
app and `plain` (`ipc` and `wayland` only) as the control. The session is
the one of `vm-sandbox` (headless sway, portals).

- cups: CUPS with a queue whose device is not there. The test disables the
  queue, so jobs wait in the spool. An app with `sockets=cups` sees the
  host's socket at `/var/run/cups/cups.sock` (`lpstat -H`), and `lp` from
  inside queues a job that the host lists for alice, with the app's data in
  the spool. The dry run binds `/var/run/cups/cups.sock`, or the path in
  `CUPS_SERVER` when that names a socket path (a link to the same socket,
  and `lp` works through it). `CUPS_SERVER=localhost:631` falls back to the
  default. `plain` has no CUPS socket, its `lp` fails and nothing reaches
  the spool.
- pcsc: pcscd (the build without polkit: the test's `runuser` sessions are
  no logind sessions) with vsmartcard's virtual reader. An app with
  `sockets=pcsc` gets the socket at `/run/pcscd/pcscd.comm`
  (`PCSCLITE_CSOCK_NAME`) and `pcsc_scan -r` lists `Virtual PCD`, as on
  the host. `plain` has no socket and lists no reader, also when it names
  the host path itself.
- `per-app-dev-shm`: two instances of an app with
  `--allow=per-app-dev-shm` share `/dev/shm` both ways (the first writes a
  file and waits until the second has read it and answered). On the host it
  is `$XDG_RUNTIME_DIR/.flatpak/<app>/dev-shm` ->
  `/dev/shm/flatpak-<app>-XXXXXX` (alice, 0700, with Flatpak's
  `.flatpak-tmpdir`). A second app with the same grant gets a directory of
  its own and does not see the file, nor does `plain` or the host's
  `/dev/shm`. The first instance keeps running through these checks, and
  a launch of another app past the 3 s grace on the per-app lock file
  leaves its directory and link alone. After the last instance exits, the
  next launch (3 s after
  the per-app lock file was made, as Flatpak's garbage collection does)
  removes the directory and the link.
- USB portal: a QEMU `usb-serial` device (vendor 0403, on an xHCI bus of its
  own) next to the test VM's `usb-tablet` (0627:0001) and the root hubs.
  udev names their vendors. xdg-desktop-portal exports the USB interface
  only when a backend implements it (GNOME's and KDE's do, the gtk one does
  not), so the test adds a stand-in backend (`usbbackend.py`): enumeration
  happens in the frontend, and the backend is asked only when an app
  acquires a device, as the consent step. The stand-in answers from a file
  the test writes (approve or cancel) and records each call. The portal's
  `EnumerateDevices` answers from the `[USB Devices]` group of the caller's
  `/.flatpak-info`: `--usb=vnd:0403` lists exactly the serial device,
  `--usb=vnd:0627+dev:0001` exactly the tablet, `--usb=all` with
  `--nousb=vnd:0403` everything but the serial device, and an app without a
  list nothing. `--device=usb` binds `/dev/bus/usb` (which `plain` and the
  list-only apps do not get) and does not change what the portal lists: the
  portal does not read `devices=`.
- USB device acquisition: `usbclient.py` inside the sandbox calls
  `AcquireDevices`, waits for the `Response` of its request and calls
  `FinishAcquireDevices`. Refused at the consent step, the app gets response
  1 and no fd, and `FinishAcquireDevices` fails. The backend was asked once,
  for the app's own id and the serial device. Approved, the `--usb=vnd:0403`
  app gets one fd for the serial device and the `--usb=vnd:0627+dev:0001`
  app one for the tablet: read-only, a USB device node (major 189), and the
  descriptor read from it names the device (0403:6001, 0627:0001). The
  request path is the one derived from the app's `handle_token`. The
  permission store's `usb` table then records each approval under that app's
  id (the serial device for the `--usb=vnd:0403` app, the tablet for the
  other). Each app is asked and recorded under its own id: a second app with
  the same `--usb=vnd:0403` list has an app id of its own, the consent step
  is asked for that id, and when it refuses the app gets response 1 and no
  fd, and the store's entry for the serial device still names the first app
  and not the second. Refused before the consent step is asked
  (`NotAllowed`, no request, no fd): writable access to a node the user
  cannot write, and a device outside the app's lists (`plain`,
  `--device=usb` alone, `--nousb` hiding it, another vendor or product),
  also with another app's approval of it in the store. An unknown id is
  `InvalidArgument`.

### `vm-spawn`

File: `spawn.nix`.

`org.freedesktop.portal.Flatpak` Spawn (docs/spawn.md §10.2) with the real
flatpak-portal in the default mode A (no `services.flatpak`). D-Bus
activation starts `flatnix-flatpak-portal.service`, whose `FLATPAK` is the
flatnix-spawn program. `flatpak-portal.service` does not exist. The program
refuses a non-flatnix call with 125 and runs nothing. A test client inside a
flatnix sandbox (`spawnclient.py`, Gio, raw `Spawn`/`SpawnSignal` with fd
lists and options) starts `spawnprobe.py` in sub-sandboxes. Caller: strict
profile plus network, pulseaudio, `devel`, `~/spawnrw`, `~/spawnshared:ro`,
`spawn = "sandbox"`.

Checks:

- A host process gets "only works in a flatpak".
- An app with the default `spawn = none` gets the proxy's own `AccessDenied`
  for `Spawn` and `SpawnSignal` (no pid, no sub-sandbox record) while the
  portal's `version` property stays readable and the proxy lets
  `CreateUpdateMonitor` through, and the `spawn = sandbox` app's
  `SpawnSignal` reaches flatpak-portal.
- A `SANDBOX\|NO_NETWORK` sub-sandbox has its own instance with
  `sandbox=true` and no `instance-path`, only `lo`, an empty `$HOME`, no
  `~/.var/app`, granted dirs, `/run/flatpak/doc`, bus socket or
  `WAYLAND_DISPLAY`, seccomp mode 2 with NoNewPrivs and the base filter
  (`perf_event_open` and `personality(PER_LINUX32)` EPERM while the `devel`
  caller gets EFAULT), its own pid namespace, `FLATPAK_ID`, and
  `SpawnExited` carries exit 7.
- With every sandbox flag except D-Bus it gets Wayland (socket in its
  runtime directory), the caller's network, still no devel, no X11 (the
  caller has only fallback-x11), and `/dev/snd` only as the caller has it.
- `ALLOW_DBUS` is refused.
- ro and rw expose fds work where the caller has them, a FIFO is refused
  (125), a non-`O_PATH` fd is dropped, an rw expose of a read-only grant is
  never writable.
- Caller variables (`LD_PRELOAD`, `BASH_ENV`, `ENV`, `GCONV_PATH`,
  `FLATNIX_INSTANCE_ID`, `XDG_RUNTIME_DIR`, `FLATPAK_ID`) reach only the
  payload, the fixed ones win, no host canary appears, an `=` in a name is
  refused.
- `argv[0]` `--bind=/ /`, `-x`, `--help` and a relative cwd give 125,
  `@@`/option-like payload args stay literal.
- Host binaries and store paths outside the closure
  (`/run/current-system/sw/bin/touch`, `hello`, `/run/wrappers/bin/su`,
  `/proc/1/root/…`) do not run and leave no host file.
- `flatnix-spawn --print-bwrap-args` driven from the host succeeds for the
  live caller (`--die-with-parent`, `--unshare-net`,
  `--assert-userns-disabled`, a pid namespace fd) and is refused (125) with
  a wrong `--parent-pid`, a forged or non-numeric instance id, another app's
  ref, or the runtime marker alone.
- `run-environ` and the instance record name the instance.
- `EXPOSE_PIDS\|NOTIFY_START`: `SpawnStarted`'s relative pid is the
  payload's bwrap in the caller's namespace, `SpawnSignal(SIGTERM)` reaches
  the payload (exit 42), SIGKILL and `WATCH_BUS` leave no process.
- With `spawn.maxInstances = 3` the 4th concurrent sub-sandbox gets 125 and
  the records are gone after the GC.
- The pass-through reaches a recording stub with argv, the exact environment
  and the same open fds (with their targets) as the caller.

A caller with `spawn = sandbox` asking for a relaunch gets 125 and an error
naming `spawn = "all"`.

Sub-instances against the launch invariants: `checker.py` as the payload of
a `SANDBOX\|NO_NETWORK` sub-sandbox sees `/.flatpak-info` and `/`
read-only (EROFS), `unshare(CLONE_NEWUSER)` EPERM, empty capability sets,
`/nix/store` within the caller's closure (`allowed_store_paths`), no
`/run/current-system` or `/run/wrappers`, and `/dev/dri` only with
`SHARE_GPU` where the caller has it. The direct dry runs of a
`spawn = "all"` caller (new, `--parent-expose-pids`, a `--parent-share-pids`
relaunch) go through the bwrap option parser and `check_bwrap_argv`
(`check_sub_bwrap_argv`: `--assert-userns-disabled` only where the
sub-instance joins the caller's user namespace, one lock for a
sub-sandbox, `$HOME` a tmpfs), with `helpers.py`'s leak variables in the
host environment. A sub-sandbox with `--parent-share-pids` gets 125.

The caller's environment never reaches a host process: a preload library
built for the test (`spawnpreload.c`, its constructor leaves a canary in
`/tmp` when it runs in the host's root) named in `LD_PRELOAD` and `LD_AUDIT`
leaves no host canary but is loaded by the payload. `flatnix-spawn`, the
outer bwrap (whose environment is empty) and the D-Bus proxies of a held
sub-sandbox and relaunch carry none of the caller's variables.

Landlock and the Wayland security context in sub-instances: a sub-sandbox
with the caller's network (TCP to the host listener works) and a plain
relaunch get EPERM connecting to the host's abstract socket (the host can).
`pidfd_send_signal` on a host sleeper's pidfd received over a path socket
fails (EPERM from Landlock, or EINVAL because the pidfd is outside the pid
namespace) and the sleeper lives. Two concurrent `SHARE_DISPLAY`
sub-instances each get their own `.flatpak/wl` socket, which is what their
`WAYLAND_DISPLAY` names, and `wayland-info` as the payload sees none of the
privileged globals the host sees.

Relaunches (`spawn = "all"` app):

- A request that `flatnix-spawn` identifies as a sub-sandbox (relaunch,
  `SANDBOX\|SHARE_PIDS`, `SHARE_PIDS`) gets 125 and runs nothing, the same
  relaunch from the top-level instance runs.
- The static probe in a relaunch and in a fresh launch compare
  (`tests/probe/compare.py`) with no MORE or LESS PERMISSIVE line, and
  `[Context]` is the same (minus network with `NO_NETWORK`).
- A forged `FLATNIX_INSTANCE_ID` in the caller's own environment (another
  app's live instance) gives a relaunch with the caller's app ID and
  `spawn = all`.
- An `allowUserNamespaces` app's `SANDBOX\|EXPOSE_PIDS` and `SHARE_PIDS`
  requests get 125 with a message naming `allowUserNamespaces`, a plain
  `SANDBOX` request runs.
- Identity: a stale instance (holder killed, directory kept) and a record
  rewritten to another app ID give 125, and no refusal reaches the real
  flatpak.
- Host escape: `touch`, `hello`, `su --version` and `/proc/1/root/…` fail
  with bwrap's `execvp …: No such file or directory`.
- A payload that runs `kill(-1, SIGKILL)` and `kill(0, SIGKILL)` leaves the
  caller and the portal unit alive, `SpawnExited` reports its death, and
  flatnix-spawn's cleanup removes the sub-instance record.

Not covered here: FHS relaunches (`vm-steam-fhs`) and zypak (`vm-zypak`).

### `vm-spawn-intercept`

File: `spawn.nix` (`intercept = true`).

The same checks in the opt-in mode B: `services.flatpak.enable` and
`spawn.interceptFlatpakPortal`. D-Bus activation starts the system's
`flatpak-portal.service` with the flatnix-spawn program as `FLATPAK`
(drop-in), `flatnix-flatpak-portal.service` does not exist.

### `vm-zypak`

File: `zypak.nix` (`mode = "zypak"`).

Chromium's own sandbox through zypak (docs/spawn.md §6, §10.3, §13):
chromium, element-desktop and signal-desktop from the binary cache with
`chromiumSandbox = { browsers = "zypak"; electron = "zypak"; }`, Spawn in
its default mode A (`flatnix-flatpak-portal.service`).

Profiles: a `nix-zypak:*` layer, `command.wrapper =
[<zypak>/bin/flatnix-zypak-launch]`, no
`--no-sandbox`/`ELECTRON_DISABLE_SANDBOX`, `options.spawn = sandbox`, zypak
in the store closure. Each app runs as a user service for 20 s and owns a
window in sway with `sandbox_app_id` = app ID.

Processes (found by `/proc/<pid>/exe`, `zypakinspect.py`):

- The browser process has flatnix's seccomp filter only
  (`Seccomp_filters: 1`), NoNewPrivs, the app's `/.flatpak-info`, no
  `--no-sandbox` and no `ELECTRON_DISABLE_SANDBOX`.
- Chromium's sandboxed zygote runs in a Spawn sub-sandbox (own pid namespace
  below the browser's, own network namespace with only `lo`, own mount
  namespace without `~/.var/app`, `/.flatpak-info` with `sandbox=true`).
  Every process it forks has `Seccomp_filters: 2` (Chromium's seccomp-bpf on
  top of flatnix's), NoNewPrivs, no capabilities and the same isolation.
- chromium and element-desktop must have such children. Signal's main window
  uses `webPreferences.sandbox = false`, so its renderer runs outside
  Chromium's sandbox by Electron's choice (logged, as on the host).

chrome://sandbox, read through the DevTools protocol (`cdp.py`,
`--remote-debugging-port`), must show Layer 1 `SUID`, PID and network
namespaces `Yes`, Seccomp-BPF with TSYNC `Yes` and "You are adequately
sandboxed.". After each app stops no process of it is left. Needs 4 GiB
guest RAM.

### `vm-zypak-off`

File: `zypak.nix` (`mode = "disabled"`).

Negative control: `chromiumSandbox = "disabled"` for both kinds. chromium
(with `--no-sandbox`) has renderers with `Seccomp_filters: 1` in the
browser's pid namespace and chrome://sandbox says "You are NOT adequately
sandboxed." element-desktop and signal-desktop, with
`ELECTRON_DISABLE_SANDBOX` removed again by `apps.<n>.environment`, die at
start in Chromium's sandbox setup: without zypak they need the variable.

### `vm-background`

File: `background.nix`.

The `flatpak` shim (architecture.md §6.15) with the Background and
DynamicLauncher portals, no system Flatpak (the shim is on by default and
the only `flatpak`). A non-interactive portal backend (`bgbackend.py`: every
app is "background", PrepareInstall accepts) and the permission store
(background `yes`/`no`) keep every dialog away.

Checks: `flatpak` resolves to the shim in the login shell, with the user
manager's `PATH` and with xdg-desktop-portal's. `/etc/flatnix/apps.json` is
in the store and has the system app for everyone and alice's own app only
for her (root gets 127). Every non-run call exits 127 with "no real
flatpak".

`flatnix doctor` in alice's session prints one line for each of its 15
items: user namespaces, the security modules (no SELinux in the VM),
xdg-desktop-portal, the portal backend (`gtk`), sway's Wayland security
context, no X server on TCP, Spawn, no desktop components, no unsandboxed
copies, no runtime override files in the old place and no lost user directory
pass. Landlock, the sound sockets and the database's age may pass or warn (the
VM's own kernel, sound stack and date). Nothing fails and it exits 0. With
`withFlatpak` the Spawn line is the configured `spawn.enable = false`.

A sandboxed app (`bgapp.py`) calls `RequestBackground` with autostart:
`~/.config/autostart/<appId>.desktop` has
`Exec=flatpak run --command=<cmd> <appId> marker autostart`, `X-Flatpak`,
`X-XDP-Autostart`. After `daemon-reload` systemd-xdg-autostart-generator's
unit has the shim's path as ExecStart, and starting it (and running the Exec
from the login shell) starts the app in its flatnix sandbox (marker in
`~/.var/app/<appId>/data` with its `/.flatpak-info`, `flatnix-version`,
argv).

A held instance (`SetStatus` succeeds) is listed by the shim's own
`flatpak ps` and in `org.freedesktop.background.Monitor`'s `BackgroundApps`
with its message. `flatpak kill <appId>` ends it. With the permission `no`
the portal's monitor kills the next one.

DynamicLauncher (architecture.md §6.7): alice's own app, which does not opt
in, gets `AccessDenied` from the proxy for `PrepareInstall`, `Install`,
`Launch` and an interface-less `Install`, while `Properties.Get` of the
portal's `version` (DynamicLauncher's too), `Introspect`, `Peer.Ping`,
`Settings.ReadAll`, `Background.SetStatus`, an `OpenURI` that the portal
itself rejects and the document portal's `GetMountPoint` go through. Nothing
is written to the portal's applications directory.

The system app opts in (`apps.<name>.dynamicLauncher = true`, NOTE line in
the report): its `PrepareInstall`/`Install` write
`<appId>.launcher1.desktop` with
`Exec=flatpak run --command=<cmd> '<appId>' marker dl` and `X-Flatpak` plus
the menu symlink. The portal's `Launch` and `gio launch` start the app
sandboxed.

Planted autostart entries (an unknown app ID, a path-like ref, `--command`
outside the closure or with `..`, `--filesystem=host`) fail without leaving
a host file, through the generator's units and the login shell, as does one
in the portals' form (`run --command=touch <appId>`, not written by a
portal). One with `--user --command=touch` runs inside the app's sandbox
(its `/tmp`), not on the host.

Binding: autostart lines and DynamicLauncher entries of the app that name
another app (also with `sh -c`) or carry
`--file-forwarding @@ ~/secret.txt @@` (the portal's `Launch` and
`gio launch`, also with `Terminal=true`) are refused by the shim (its
message in the journal or on stderr), no marker appears, and the host file
reaches no sandbox. Afterwards the app's own autostart line still starts it.

Entries with Unicode spaces in their keys are read as GLib reads them, and
one with a key that only looks like `X-Flatpak` is refused.

Launchers without a signal (`nosignal.py`: Quickshell's Exec parser ported
1:1, GLib's launch from a key file as rofi does, an autostart runner
splitting Exec like a shell) start the app from its own launcher and
autostart entry, and are refused (125, no marker) on lines that are not the
line of an entry of the app they name, also one naming a non-installed app
with `--filesystem=host`.

With Flatpak (`vm-background-flatpak`), `flatpak` is also in alice's
`users.users.*.packages`, and the shim still comes first in all three
`PATH`s.

### `vm-background-flatpak`

File: `background.nix` (`withFlatpak = true`).

The same with `services.flatpak.enable` and the opt-in
`flatpakShim.enable = true` (the shim in front of the system's `flatpak` by
priority): `flatpak --version`, `remotes`, `list` and `run` of an unknown
app ID reach the real flatpak unchanged (its own "not installed" error).
`ps` and `kill` are the real flatpak's and see the flatnix instance.

### `vm-userns`

File: `userns.nix`.

`apps.<name>.allowUserNamespaces`
([Firefox-based browsers](../../docs/apps.md#firefox-based-browsers)):
firefox from the binary cache with `apps.firefox.allowUserNamespaces = true`
(Flathub `org.mozilla.firefox`, `features=devel`) and
`MOZ_SANDBOX_LOGGING=1`, run headless. The profile has
`options.userNamespaces` and the manifest marks the group. The strict test
app has neither.

Dry runs (`FLATNIX_DEBUG`): the opted-in argv has `--unshare-user` without
`--disable-userns` and the `devel-nsnomount.bpf` filter (not the cli
sandbox's `userns`), the same profile without the option (control) has
`--unshare-user --disable-userns` and `devel.bpf`, and the two argvs are
equal apart from `--disable-userns`. Both pass `check_bwrap_argv` (the
opted-in one with the I4 exception), and so does the strict app with
`base.bpf`. The strict app's profile with `options.userNamespaces` added
(`nsnomount.bpf`) runs its own python in the sandbox: in a new user+mount
namespace `chroot` works and a user+pid namespace can be created, while
`mount -t tmpfs`, `umount2` and `pivot_root` get `EPERM` from the filter.
The strict app itself cannot create a user namespace.

The browser runs are ready only once a content process for the page ("Web
Content", "Isolated Web Co", "file:// Content") exists and every content
process has its filter.

With the option every content process ("Web Content", "Isolated Web Co",
"WebExtensions", ...) has user, network and IPC namespaces of its own, a
root directory other than the main process's (Gecko's chroot into an empty
`/proc/<n>/fdinfo`), no `/.flatpak-info` under that root, `Seccomp_filters`
2 against the main process's 1 and `NoNewPrivs`. The main process keeps
flatnix's `/.flatpak-info`.

The control run (the same firefox with the control profile): content
processes in the main process's namespaces and root, still `Seccomp_filters`
2. Gecko does not create a pid namespace (logged).

The PipeWire layer (`nix-userns:pipewire`), with PipeWire running in
alice's session: the test adds three Flathub-style entries to its own copy
of the database (`security.flatnix.database`), and three generic test
apps take them through `apps.<name>.appId`. `io.example.PwUsernsOn`
grants `xdg-run/pipewire-0:ro` and `xdg-run/pipewire-0-manager`, the
other two `xdg-run/pipewire-0`. With `allowUserNamespaces` the profile has
the layer, `!xdg-run/pipewire-0` and `!xdg-run/pipewire-0-manager`, and
`match.dropped` entries for them, the manifest's `userNamespacesWithheld`
lists both, and inside there is no `$XDG_RUNTIME_DIR/pipewire-0` and
`pw-cli info 0` reaches nothing. Without the option the socket is there and
`pw-cli info 0` works. With the option and
`apps.<name>.permissions = [ "--filesystem=xdg-run/pipewire-0:ro" ]` the
user's layer follows the generated one, the socket is back, the identity
grants list it, and `pw-cli info 0` works through the read-only bind.
`pipewire-0-manager` is never visible.

### `vm-compat`

File: `compat.nix`.

Other modules and sandboxes. `programs.firefox`: its `finalPackage` is the
wrapper of `org.mozilla.firefox`. Its policies
(`/etc/firefox/policies/policies.json`, a marker preference) are not in the
sandbox without an `extraBinds` entry (control profile: no file, and the
headless browser has no marker preference over Marionette). Firefox reads
its system configuration from `/app/etc` when it sees `/.flatpak-info`: a
bind at `/etc/firefox` makes the file readable, but the policies stay
inactive.
With this entry the file is readable there and the preference is applied
and locked:
`apps.firefox.extraBinds = [ { src = "/etc/firefox"; dest = "/app/etc/firefox"; mode = "ro"; } ]`.

A nixpak-style package (a desktop entry and a `bin/` script that starts
bwrap) is still wrapped: its `bin/` is a flatnix wrapper, its own script
runs in flatnix's sandbox, its own bwrap fails to set up its namespaces
there (the inner program never runs), and the report has the `CHECK`. A
second copy with `apps.<name>.enable = false` is left alone: its own script
runs on the host and starts its own sandbox (no `/.flatpak-info`, its tmpfs
home: alice's `~/.ssh`, which the host has, is not there), and the report
lists it as not wrapped.
A `buildFHSEnv` sandbox (nix-bwrapper's shape)
runs in FHS mode in flatnix's sandbox, and the report lists its dropped
bubblewrap option.

### `vm-compat-lib-disabled`, `vm-compat-lib-none`

File: `compat-lib.nix`.

`flatnix.lib.wrapPackage` without the module (imported with
`enable = false`, or not imported). The wrapper of the matched test app
runs sandboxed (`/.flatpak-info`, seccomp, closure-only store, no home, the
checks of `vm-sandbox`), and the document portal grants a document to
exactly its app ID. The host closures come from `nix-store` (there is no
`/etc/flatnix/host.json`), there is no Spawn portal and no `flatpak` shim,
and only the disabled module warns about what it leaves out.

### `vm-flatnix-run`

File: `imperative-run.nix` (package: `imperative-app.nix`).

`flatnix run` with `imperativeRun.enable` and `x11 = "deny"`. A local flake
(the system's nixpkgs as its input) holds a package that ships a Flathub
app's desktop ID and program name. The test user runs it through
`flatnix run`, which evaluates the store path of `/etc/flatnix/wrap.nix` and
builds the wrapper in the VM without network (the wrapper's inputs are in
the store). `--print-wrapper` prints the program without running it. The
manifest has one sandboxed group with the ID
`org.flatnix.run.flatnix-vmtest-imperative` (synthesized, not the claimed
Flathub ID), the strict context and `options.x11 = "deny"`. Run, the program
gets its arguments after `--`, sees `/.flatpak-info` with that ID, the
host's live instance directory has the same info, and the home directory's
files are hidden. `--app-id org.gnome.Calculator` gives that ID and the
Flathub entry (`override`, source `flathub`). Every run happens with nixpkgs
overlays and a `config.nix` planted in the test user's `~/.config/nixpkgs`,
and with `NIXPKGS_CONFIG` and a `nixpkgs-overlays` entry in `NIX_PATH`, each
replacing `bubblewrap` and `xdg-dbus-proxy`: the profile still names the
configuration's tools. The evaluation is pure: a package that throws when it
sees an environment variable builds, and one that reads `~/secret.txt` fails
with Nix's pure-evaluation error.

### `vm-bench`

File: `bench.nix` (helper: `benchprobe.py`).

Launch overhead for [performance.md](../../docs/performance.md) of three
wrapped apps (gnome-text-editor, evince, qalculate-qt) against their
unwrapped programs. Time to exec inside the sandbox, warm and cold (the
launcher's cache removed and the guest's page cache dropped), with the
`FLATNIX_DEBUG=1` timestamps of the D-Bus proxy start and of the exec of
bwrap. Time to the first window (sway's `window` event). VmRSS and PSS of
the launcher, `xdg-dbus-proxy` and bwrap while the window is up. The test
writes `bench.json` and a screenshot of the wrapped Text Editor with the
portal's file chooser open to its output. Its checks are loose bounds: a
warm launch under 5 s, a launcher under 64 MiB, a running proxy, and a
file chooser window from the portal.

It is an on-demand test (`ondemand` in `ci-groups.json`): no CI group runs
it. `just bench`, `just test vm-bench` or `just ci-vm vm-bench` do.

### `vm-demo`

File: `demo.nix`.

The README's demo ([`docs/media/README.md`](../../docs/media/README.md)): a
foot terminal in the headless sway session runs a fixed script of real
commands (a test file read on the host and inside two sandboxes, the
report's lines for one app), then GNOME Calculator opens next to
`flatnix info org.gnome.Calculator --show-permissions`. grim captures the
screen and ffmpeg makes `demo.gif`. The test writes it, a still of the reads
and the report (`demo.png`) and the terminal's transcript (`demo.txt`) to
its output. Its checks make sure the demo shows what its captions say: the
host read prints the file, the read inside GNOME Calculator's sandbox fails,
the read inside GNOME Text Editor's (which Flathub grants `host`) prints it,
the report marks Text Editor "not meaningfully sandboxed", Calculator's
window opens, `flatnix info` prints its permissions, and the launcher
printed no notice of its own (both apps are started once before the
recording).

It is an on-demand test (`ondemand` in `ci-groups.json`): no CI group runs
it. `just demo` (`scripts/media-demo`) runs it under a fresh derivation
name and copies the files to `docs/media`.

### `vm-try`

File: `try.nix`.

The README's [Try it in a VM](../../README.md#try-it-in-a-vm), on the
system `nix run .#demo-vm` boots
([`examples/demo-vm/configuration.nix`](../../examples/demo-vm/configuration.nix),
the template's system with GNOME Text Editor added, an auto-login and a
fake key in `~/.ssh`). Unlike the other tests it uses no test harness:
the session is the demo's own (getty logs `demo` in on tty1, sway starts
on QEMU's display with the pixman renderer, and its first window is the
welcome terminal). The commands are `examples/demo-vm/commands.txt`,
which the welcome terminal prints and examples/README.md shows verbatim in a `sh`
block (`just hygiene` checks that, since a README-only change skips the
VM tests). Each command of that file then runs in
order, with the environment of the welcome terminal's shell, and must
exit 0. Each output line the file shows after a command (`#   <line>`,
or `#   <prefix> ...`) must be in that command's output, and every line
the launcher prints (`flatnix-run[...]`, such as the one-time first-start
line) must be one of them, so that examples/README.md shows it. The two apps the
file starts last must open windows, and `demo` can use sudo with the
password the welcome text gives. Screenshots of the welcome terminal and
of both apps are in the test's output.

It does not boot the `nix run` launcher itself (a QEMU window), nor the
template's VM without the auto-login.

### `vm-home-manager-nixos`

File: `home-manager.nix` (`mode = "nixos"`).

Home Manager's NixOS module with `useUserPackages` and `useGlobalPkgs`,
flatnix enabled in NixOS only (the Home Manager module comes in through
`sharedModules` and inherits `apps.*`). Two test apps are in alice's
`home.packages`:

- Each has its own wrapper and profile (wrapped individually, never the
  aggregate), the bin/ entries of `/etc/profiles/per-user/alice` lead
  through `home-manager-path` (passed through by the NixOS hook) to those
  wrappers, profiles use `/etc/flatnix/host.json`, and the strict app runs
  with the full common sandbox checks (`/.flatpak-info`, seccomp,
  closure-only store, filtered D-Bus, no home, no network).
- Neither the per-user profile nor `home-manager-path` is in its
  `/nix/store`.
- `/etc/fonts` (realpath and `fonts.conf`) is bound.
- The second app runs under its own app ID.

Needs the `home-manager` flake input.

### `vm-home-manager-standalone`

File: `home-manager.nix` (`mode = "standalone"`).

The same apps from a standalone `homeManagerConfiguration`, on a VM without
the flatnix NixOS module (no `/etc/flatnix/host.json`). alice runs its
`activationPackage` herself (packages land in `~/.nix-profile` through the
daemon). Profiles have no host index, `nix-store` fallback and a store-path
`tools.nixStore`. The same sandbox checks pass, neither `~/.nix-profile` nor
`home-manager-path` is visible inside, `/etc/fonts` arrives through the
launcher's `nix-store -qR` fallback and its cache in
`$XDG_RUNTIME_DIR/.flatnix/cache` is filled.

Spawn (docs/spawn.md §2.4): flatnix's
`org.freedesktop.portal.Flatpak.service` is linked. Activating again with a
host portal service file in `$XDG_DATA_DIRS` succeeds, prints the "Spawn for
flatnix apps is OFF" warning naming that file, both settings and the apps in
zypak mode (the default with Spawn), and removes flatnix's file. Activating
without it links the file back.

The `flatpak` shim (architecture.md §6.15): `flatpak` resolves to the shim
in `~/.nix-profile` (configuration `hostFlatpak = "yield"`, a store index
first) and `flatpak run --user --command=<checker> <appId>` starts the app
sandboxed, while `flatpak run --command=<checker> <appId>` (the portals'
form, no portal-written entry) exits 125 with the hint. With a fake host
`/usr/bin/flatpak` activation succeeds and prints the "shim for flatnix apps
is OFF" warning naming it and both settings, and the shim hands
`flatpak run <appId>` to it unchanged. Without it, no warning (also none
about the user manager's `PATH`, which finds the shim).

## Supporting files

| File | Purpose |
|---|---|
| `default.nix` | `{ pkgs, self, packages ? self.packages.<sys>, flatnixModule ? self.nixosModules.flatnix, preconditionsOnly ? false, home-manager ? null, flatnixHomeModule ? self.homeManagerModules.flatnix }` gives an attribute set of the tests above (`vm-home-manager-*` only with `home-manager`) |
| `ci-groups.json` | the CI groups of the VM tests, the on-demand VM tests, the packages CI builds first, and aliases ([`CONTRIBUTING.md`](../../CONTRIBUTING.md#vm-test-groups)) |
| `common.nix` | the test apps, the session module (user `alice` with linger, `vmtest-sway`, `vmtest-session.target`, `vmtest-hostsecret`, `vmtest-listener`, portals) and `CFG` for the test script |
| `testapp.nix` | builds a fake GUI app with `bin/<pname>-check` (`checker.py`), `bin/<pname>-probe` (the static probe of `tests/probe`, inside the app's closure) and `bin/<pname>-service` (`service.py`), plus a desktop file and optionally a D-Bus service or metainfo |
| `checker.py` | in-sandbox JSON report: environment, `/.flatpak-info`, full `/nix/store` listing, paths, writes, `unshare`, network, file arguments, D-Bus `ListNames`, `Documents.Lookup`, `Ping`s (`--unique` adds a host unique name), `BecomeMonitor`, `UpdateActivationEnvironment`, `RequestName` (`--try-own`, `--own` keeps one), `--doc-add` (`Documents.Add`), `--system-bus` (the system bus through its address and its well-known path), `--connect` (unix sockets). `--hold-file` keeps the sandbox alive for host-side inspection |
| `unixlisten.py` | stand-in unix socket listeners (pcscd, cups, ssh agent, display and sound servers) |
| `service.py` | activatable session service: owns a name and writes `$XDG_DATA_HOME/activated.json` (`/.flatpak-info`, environment, and its confinement: seccomp, NoNewPrivs, `unshare`, `/nix/store`, home and host paths) |
| `agent.py` | the `vm-cli` stand-in agent: runs a JSON list of operations (read, write, listdir, env, id, http, unix connect, run a program, syscalls, terminfo) and prints the results. It also has exit codes, signals and the `wait` and `tty` modes of `proc.py`, plus `TIOCSTI` and the window size |
| `proc.py` | the `vm-process` test app: exits with a code, raises a signal, waits for signals (handlers print `GOT <SIG>` and exit 100+N), reports and reads the terminal, writes marker files into its XDG directories |
| `listener.py` | a TCP and abstract-socket listener in the host network namespace |
| `a11ycheck.py` | `vm-sockets`: a JSON report of what an accessibility bus allows (inside through the proxied `$AT_SPI_BUS_ADDRESS`, for the host control on the real bus), and a host owner of a name on that bus |
| `sharedconn.py` | `vm-sockets`: a host owner of several of a desktop shell's names on one session-bus connection, answering a method on each of its objects |
| `pulseprobe.py` | `vm-sockets`: connects to the PulseAudio socket from the sandbox's root, a chroot without `.flatpak-info` or one with a forged file, speaks the minimal native protocol (AUTH, SET_CLIENT_NAME, SET_SINK_MUTE, a record stream) and prints a JSON report, then holds the connection for host-side inspection. `control` mode: with every claim of more access, KILL_SINK_INPUT on another app's stream and SET_DEFAULT_SINK. `remote` mode: names a socket of its own as its PipeWire server and reports whether anything connects there |
| `hostcheck.py` | host-side helpers: fcntl lock test, store roots of icon-farm symlink targets, store roots of `realpath`, store roots of every symlink hop |
| `helpers.py` | the test-script prelude: session start-up plus host control run, wrapper and profile parsing, and the shared assertions |
| `stub-module.nix` | an option-only stand-in for `modules/nixos.nix`, to evaluate the tests and run their session preconditions without the real module. With it, nothing is sandboxed |

Other files in this directory are test programs of single tests, named in
the sections above.

The tests do not use the probe hook (`flatnix-run-probe`, `FLATNIX_PROBE`).
The probe sits in each test app's closure and runs as a normal `bin/`
entry with the app's profile. It receives its `PROBE_*` variables through
`security.flatnix.apps.<pname>.envPassthrough`, so the VM tests exercise
the launcher build that the module uses by default.

## Waits, not sleeps

A test waits for a condition, never for a fixed time. A sleep that stands
in for a wait (`machine.sleep(2)` and hope the window is there) passes on a
fast machine and fails on a slow or busy CI runner, and a longer sleep only
makes the failure rarer and every run slower. Wait on what the next step
needs instead:

- a shell condition: `machine.wait_until_succeeds(cmd, timeout=...)` (a
  file, a socket, a process, a journal line, a unit state). A condition that
  something is gone must not pass when the command that looks fails:
  `! cmd | grep -q x`, `! pgrep ...` and `machine.wait_until_fails(cmd)` are
  true on any error of `cmd` or `pgrep` (no bus, no IPC socket, a bad
  pattern). Match the answer that says "gone" instead, with the shell
  conditions of `helpers.py`: `no_match(cmd, pattern)` (`cmd` succeeds and
  prints no matching line), `no_process(args)`, `unit_stopped(unit)`
  (inactive or failed) and `unlocked(path)`. `tests/vm/test_waits.py` runs
  each against stand-in commands that fail. `just hygiene` flags
  `wait_until_fails` unless a `# wait-fails-ok: <reason>` comment says why
  any failure is the expected answer.
- a condition read in the test script (a parsed `swaymsg -t get_tree`, a
  process list): `wait_for(fn, timeout, interval)` in `helpers.py` returns
  the first truthy value of `fn()`, or the last value on a timeout, so the
  caller can report what it saw. `wait_gone(fn, timeout)` waits for an empty
  list.
- an order between two events (a window gone before the next one starts,
  a lock written after a marker file): wait for the first event, then
  compare with `find -newer` or the like, not with clock times.

A launch is bounded too. A wait on a condition ends at its timeout, but a
command that never returns (a launcher that waits for a compositor or a bus
that does not answer) blocks the test until its global timeout, with no hint
of where: the driver's own command timeout sends SIGTERM once to the
command's shell and then waits for it without a SIGKILL, so a process that
catches or never acts on the signal (`runuser` waiting for its session, a
process stuck in the kernel) keeps it waiting, as would descendants holding
the driver's output pipe. `alice_launch(cmd, tag)` in `helpers.py` runs
`cmd` as the test user under `bounded.py`, with stdout and stderr to
`/tmp/<tag>.out` and `/tmp/<tag>.err` and a time limit (`LAUNCH_TIMEOUT`, 2
minutes). Past it, the test fails with the state, kernel wait channel and
kernel stack of each process of the launch, then kills them all (also a
sandbox in a session of its own, orphans of a double fork, which
`bounded.py` reaps as a child subreaper, and processes they fork while they
are killed). Each run first removes the output files of an earlier run with
the same tag. `alice_launch_ok` is the variant that must exit 0. Its failure
message also shows what runuser, the session wrapper and `bounded.py` wrote.
vm-wayland runs every launch and Wayland client it waits for this way, and
puts `timeout 20` on each try of its sway IPC waits. The two it starts in
the background (the sandboxed window and the cage compositor) are not
bounded. The command returns at once, and the test then waits, bounded, for
what they show. `python3 -I -B tests/vm/test_bounded.py`
(`just unit-vmtools`) tests `bounded.py` without a VM.

Some sleeps are meant, and say so with a `# sleep-ok: <reason>` comment on
their line or in the comment lines right above it:

- the interval of a poll loop that checks a condition each round
- a duration the test is about ("still running after 20 s")
- an absence, which has no event to wait for (a signal that must not kill, a
  marker that must not appear): the sleep is the grace period in which the
  event would have happened
- a measurement of a settled state (`vm-bench`).

`just hygiene` runs `scripts/check-vm-sleeps.py` over the test scripts
(`tests/vm/*.nix`, `helpers.py`, `tests/apps/vm.nix`). It flags every
`sleep(` call (`machine.sleep`, `time.sleep`) and every shell command that is
only a sleep (`sh("sleep 2")`) without a `sleep-ok:` reason. A `sleep` inside
a longer shell command (a poll loop in the guest, a process that holds a
socket open) is not flagged. The programs that run inside the guest
(`proc.py`, `agent.py` and the other probes) are not checked: their sleeps
keep a process alive for the host to inspect.

## Running

The tests need KVM: `system-features` must include `kvm` and `nixos-test`.

`tests/default.nix` merges these attributes into `checks.<system>`. From
the repository root:

```sh
# a git-tracked flake does not see untracked files, so add them first
git add -N tests/vm
nix build -L .#checks.x86_64-linux.vm-basic
nix build -L .#checks.x86_64-linux.vm-sandbox
nix build -L .#checks.x86_64-linux.vm-strict
nix build -L .#checks.x86_64-linux.vm-wayland
nix build -L .#checks.x86_64-linux.vm-sockets
# or, without touching git:
nix build -L "path:$PWD#checks.x86_64-linux.vm-sandbox"
```

In the dev shell, `just test <name>` runs one test, `just test-group
<group>` one CI group, and `just test-all` all of them. Without KVM,
`just ci-vm <name-or-group> [branch]` runs them on GitHub Actions on a
pushed branch (CONTRIBUTING.md, "Running a VM test on GitHub").

A passed test is a store path, so neither CI nor `just test` runs it again
until its inputs change, and a flaky test can hide behind one cached pass.
`scripts/ci-flake-rate <name> [runs]` runs a test again `runs` times (default
5) with `nix build --rebuild` and counts the passes. The weekly workflow
`.github/workflows/vm-flake-rate.yml` does this for the `display` and
`fhs-gpu` groups, or for the groups given to a manual run.

The same tests without the flake's `checks`:

```sh
nix build -L --impure --expr '
  let f = builtins.getFlake "path:'"$PWD"'";
      pkgs = f.inputs.nixpkgs.legacyPackages.x86_64-linux;
  in (import ./tests/vm { inherit pkgs; self = f; }).vm-sandbox'
```

For interactive debugging, start the driver's Python REPL. For example,
run `start_session()`, then
`res = run_checker("/run/current-system/sw/bin/flatnix-vmtest-app-check")`:

```sh
QEMU_OPTS="-nographic" nix run -L --impure --expr '...same expression....vm-sandbox.driverInteractive'
```

### Isolation from your desktop

Everything a test asserts happens inside the QEMU guest: its own headless
sway, user `alice`, session bus, portals, `/tmp` and `$XDG_RUNTIME_DIR`.
Nothing reads the host's session, sockets, windows or environment, so open
windows or running apps on your desktop cannot change a result. `nix build`
runs QEMU headless inside the Nix build sandbox. Only `driverInteractive`
runs QEMU on your machine directly. Without `-nographic` it opens a QEMU
window on your display, and it still sees nothing of your session.

The one input taken from a capture on a real machine is the
`FLATPAK_BLOCKED` errno table in `helpers.py`: the seccomp verdicts of
Flatpak 1.18.6 from the Flatpak probe captures in `tests/probe/reference/`.
Syscall verdicts do not depend on what is running. The probe captures are
taken in a controlled environment (`tests/probe/controlled-env.sh`: empty
environment, throwaway home and runtime directory, private session bus,
headless weston) and scrubbed of everything ambient
(`tests/probe/scrub.py`), so they do not record the desktop they ran on.

### Testing the harness without the module

The stub module lets the tests evaluate, lint and type-check (`ty` and
`ruff` run when the driver is built). It also lets you check the session
harness: sway, the portals, the host services and the host control run of
the checker.

```sh
STUB='flatnixModule = ./tests/vm/stub-module.nix;'
# evaluate a test driver
nix eval --raw --impure --expr '
  let f = builtins.getFlake "path:'"$PWD"'"; pkgs = f.inputs.nixpkgs.legacyPackages.x86_64-linux;
  in (import ./tests/vm { inherit pkgs; self = f; '"$STUB"' }).vm-sandbox.driver.drvPath'
# run only the session preconditions (passes without flatnix)
nix build -L --impure --expr '
  let f = builtins.getFlake "path:'"$PWD"'"; pkgs = f.inputs.nixpkgs.legacyPackages.x86_64-linux;
  in (import ./tests/vm { inherit pkgs; self = f; '"$STUB"' preconditionsOnly = true; }).vm-sandbox'
```

## Test environment

- The test user is `alice` (uid 1000). The user is lingering, so
  `user@1000.service`, the session bus and `/run/user/1000` exist without a
  login. Commands run through `as-alice`: `runuser -l`, plus
  `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS` and `WAYLAND_DISPLAY` taken
  from `systemctl --user show-environment`.
- `runuser` creates no logind session, so `flatnix-run` lands in the root's
  cgroup. The scope step either fails (non-fatal, per architecture.md
  §6.10) or is skipped. D-Bus-activated instances run inside a `.service`
  and skip the scope by design. An app with `apps.<name>.limits` always gets
  its scope, and a launch that cannot make it is refused.
- `xdg-desktop-portal.service` is `Requisite=graphical-session.target`. The
  session module therefore has a `vmtest-session.target` that binds it, and
  the test starts that target after sway.
- `vm-sandbox` forces the app ID `org.gnome.Calculator` because its Flathub
  entry grants `shared=network` and no filesystems, so the network control
  for `vm-strict` lives in the same harness. The VM does not install the
  real gnome-calculator.
- The upper bound for `/nix/store` is computed on the host, independently of
  the module. It consists of the profile's `storeClosure`, `nix-store -qR`
  of every store root on the symlink chains of `/run/opengl-driver{,-32}`,
  `/etc/fonts` and the alsa files (minus the `/etc/static` tree), the store
  roots of the icon-farm symlink targets, and `realpath(LOCALE_ARCHIVE)`.
  The roots of `/run/current-system`, `sw`, the per-user profile, the
  default profile and `/etc/static` are always forbidden.
  `/etc/flatnix/host.json` may only list roots from that independent set.
  This matches architecture.md §6.3 A and §6.4.
- Failures of a sandboxed run include the launcher's stderr.
- The `startup cost` line in the `vm-sandbox` log reports milliseconds for
  a `--quick` run together with the closure size. The only assertion is a
  generous upper bound of 20 s.

## Results

Every test above runs against the module and launcher in this tree, with
no instrumented copies. CI (`.github/workflows/ci.yml`) runs them in the
groups of `ci-groups.json` against nixos-unstable and nixos-26.11
(nixos-unstable only in pull requests into `development`), and
`just hygiene` checks that every `vm-*` check is in exactly one group
([CONTRIBUTING.md](../../CONTRIBUTING.md#ci)).

What the tests established beyond their assertions:

- `vm-process` needs the launcher's supervisor (architecture.md §6.12). A
  launcher that only executes `bwrap` after `setpgid` passes only its
  exit-code subtest.
- architecture.md §8.1: both dbus-broker and dbus-daemon activate the
  wrapped copy, also with `wrapServicePackages = false`, and that copy is
  confined like a direct launch.
- architecture.md §8.2: the portal's `XDG_DATA_DIRS` contains the system
  and per-user profiles on stock NixOS.
- Pre-planted symlinks at `$XDG_RUNTIME_DIR/.flatpak/<app>` or its `tmp`
  and `xdg-run` are followed, as Flatpak 1.18.6 does. The test accepts that
  or a refusal (exit 126), and fails on anything beyond Flatpak's behaviour
  (see `sandbox.nix`).
- `vm-home-manager-nixos` and `vm-home-manager-standalone` pass against
  Home Manager's master branch (the flake's locked input) and
  nixos-unstable. The flatnix modules need no special case for either
  setup.
- `vm-sockets`: an empty `XAUTHORITY` names no file, as in libXau, instead
  of falling back to `~/.Xauthority`.
- `vm-fhs-env`: steam-run's root (445 store binds) and the small test root
  run 32-bit programs through the `ld.so.cache` inside the sandbox.
- `vm-steam-fhs`: an FHS relaunch passes the caller's `ld.so.cache` as
  data, because `bwrap` cannot resolve it by file descriptor (the file
  lives in the caller's private tmpfs). Without that, Steam's own
  sub-sandbox check fails with "requires a working D-Bus session bus and
  flatpak-portal service". The [Steam checklist](#steam-manual-checklist)
  lists what the test cannot cover.

### `vm-app-matrix`

File: `tests/apps/vm.nix`.

The self-test of the app matrix ([`docs/app-matrix.md`](../../docs/app-matrix.md)),
which tests Flathub's most installed apps one after another in this VM.
Twelve fixture apps, wrapped with `security.flatnix.wrapPackage` and matched
to a Flathub entry by their metainfo, go through the matrix's own steps
(`tests/apps/matrix.py`), and each must get the verdict it was built for:
PASS on Wayland, through Xwayland and for a D-Bus call that Flatpak refuses
too, WARN for stderr signatures and for a refused D-Bus call that Flatpak
would allow, FAIL for a crash (also on its retry in a
freshly booted VM), an exit before a window, no window, a blank window,
and an app that needs X11 its profile does not grant (the control run
without flatnix passes, so the cause is `flatnix`). Every app's sandbox is
checked from `/proc` on the way: `/.flatpak-info`, seccomp,
`no_new_privs`, capabilities, namespaces, home canaries, the proxied
session bus and the security-context Wayland socket.

## Not covered

No VM test exercises:

- the setuid-`bwrap` path (the module refuses a setuid `bwrap`)
- remote X11 displays (`vm-landlock` covers a local TCP X display, `vm-xorg`
  a real Xorg server)
- PulseAudio itself (sound is tested with PipeWire's pulse server)
- a desktop's own USB consent dialog (GNOME's or KDE's backend, while
  `vm-host-services` drives `AcquireDevices` with a stand-in backend for the
  consent step), an approved writable acquisition (the test session gives
  the user no write access to the device node), real USB hardware, and real
  printers and card readers (`vm-host-services` uses a spool queue and a
  virtual reader)
- eavesdropping match rules (dbus-broker has none, the proxy filters every
  inbound message, and `BecomeMonitor` is tested)
- real GPU hardware and a hardware Mesa driver (`vm-gpu` renders with
  llvmpipe and lavapipe on a 2D virtio-gpu), NVIDIA, Mali and `/dev/kfd`
  nodes, and a booted 32-bit driver closure (`eval-graphics-32bit` only
  evaluates it)
- Home Manager setups other than the tested ones (`useUserPackages = false`,
  `useGlobalPkgs = false` and `programs.gpg` are only evaluated)
- the app ID in the name of the systemd scope (`vm-process` checks its prefix
  and suffix)
- aarch64 hardware (the VM tests run on x86_64 only)
- Steam beyond its offline bootstrap: the client update, steamwebhelper,
  login, games, Proton and a real Steam Linux Runtime need the network.
  `vm-steam-fhs` covers the bootstrap and pressure-vessel-shaped
  relaunches.
- controllers beyond their device nodes (`vm-steam-fhs` checks `/dev/input`
  and `/dev/uinput`)
- real Flathub apps through the Spawn pass-through. They cannot be installed
  offline, so `vm-spawn` uses a stub that records the call.

## Steam: manual checklist

`vm-steam-fhs` stops where Steam needs the network. Before relying on the
sandboxed Steam, check these on a real machine with
`programs.steam.enable` and Spawn available. After switching, run
`systemctl --user restart flatnix-flatpak-portal` once
(`flatpak-portal` with `spawn.interceptFlatpakPortal`).

1. Steam starts, updates itself and shows its UI (steamwebhelper). If the UI
   stays blank, check `~/.var/app/com.valvesoftware.Steam/data/Steam/logs`
   for CEF sandbox errors. `-no-cef-sandbox` is the documented fallback
   (docs/spawn.md §7.6).
2. You can log in. A library on `/mnt`, `/media` or `/run/media` can be
   added. A library elsewhere needs a grant (`apps.steam.permissions`).
3. A native Linux game that uses the Steam Linux Runtime (soldier or
   sniper) starts. pressure-vessel logs "Flatpak subsandbox", and the game
   runs in a relaunch instance: while it runs,
   `$XDG_RUNTIME_DIR/.flatnix/instances/*.json` has a record of kind
   `relaunch`.
4. A Windows game through Proton (5.13 or later, also pressure-vessel)
   starts and renders with the GPU, through pressure-vessel's
   graphics-driver capture from `/run/parent` (docs/spawn.md §13). No test
   has checked this step.
5. A controller works in Steam Input (`/dev/uinput`, `hidraw*`, needs
   `hardware.steam-hardware`, which `programs.steam` sets).
6. Sound, voice chat (PipeWire or pulse), and Steam's screenshots in
   `~/.var/app/com.valvesoftware.Steam` work.
7. Two games on the Steam Linux Runtime start one after the other in one
   Steam session. Steam's client container and each game's container keep
   their own ld.so cache (docs/spawn.md §5.12 A). With a shared cache, every
   launch after the first fails with
   `libffi.so.7: cannot open shared object file`.
8. A game with the launch option `gamescope -- %command%` opens inside
   gamescope's window (docs/spawn.md §5.12 B). This needs Steam's
   `shared=network`, which Flathub grants.
9. A library under your home that no unsandboxed Steam uses works
   through a grant of its folder only, for example `apps.steam.permissions =
   [ "--filesystem=~/.local/share/Steam/steamapps" ]`, without granting
   the host's whole `~/.local/share/Steam`. The sandboxed Steam installs
   Proton and the Steam Linux Runtime into that library, so do not test
   this with a library an unsandboxed Steam still uses
   (docs/security-tradeoffs.md 7.2).
10. Steam and a game still work with
    `apps.steam.permissions = [ "--disallow=devel" ]`. No test covers this. Until it
    passes, the documentation does not recommend removing `devel`.
