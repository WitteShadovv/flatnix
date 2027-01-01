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

The header comment of each test file says what the test checks and what it
does not cover. The subtests (`with subtest("...")`) and the comments in
them have the details. The sections below only say what to expect in which
file, and how to run a test that CI does not run.

Most tests share the assertions in [`helpers.py`](helpers.py).
`check_common_sandbox` holds for every sandbox, matched or strict.
`check_bwrap_argv` checks the invariants I3 to I6 of
[architecture.md §1](../../docs/architecture.md) on a dry run.

### `vm-basic`

[`basic.nix`](basic.nix) checks the wrapping decisions and the static
wrapper output, without a compositor. It covers the rewritten desktop files
and units, the dry run of a matched and a strict profile,
`hardening.ioUring`, `host.json` and the report.

### `vm-sandbox` (alias `nixos-basic`)

[`sandbox.nix`](sandbox.nix) with dbus-broker. A matched app runs the probe
and `checker.py` in a real session with many host variables set that must
not leak. The test also looks at the live instance from the host, plants
symbolic links, runs `flatnix-migrate` and compares the probe with
Flatpak's ([`tests/probe/README.md`](../probe/README.md)).

### `vm-sandbox-dbus-daemon`

The same file with `services.dbus.implementation = "dbus"`, because the two
bus implementations activate services differently (architecture.md §8.1).

### `vm-strict`

[`strict.nix`](strict.nix): an app without a Flathub entry gets the strict
profile. Also Flatpak override files, `runtimeOverrides`, a D-Bus proxy that
fails, and app IDs that a package picked itself.

### `vm-process`

[`process.nix`](process.nix): exit status, signals, the terminal and job
control (architecture.md §6.12). Also a D-Bus proxy that dies, many launches
at once, `apps.<name>.limits` and `flatnix-run --ephemeral`.

### `vm-wayland`

[`wayland.nix`](wayland.nix): `wp_security_context_v1` under headless sway,
which hides its privileged globals from sandboxed clients, and under cage,
which does not have the protocol. Also when the ALSA configuration is bound.

### `vm-gpu`

[`gpu.nix`](gpu.nix): `/dev/dri`, EGL and Vulkan through the host's driver
closure, with software rendering on a 2D virtio-gpu. The 32-bit closure is
only evaluated (`eval-graphics-32bit` in
[`tests/flake-checks.nix`](../flake-checks.nix)).

### `vm-sockets`

[`sockets.nix`](sockets.nix): sound with real PipeWire servers, including
`audio = "playback-only"` and the app identity that pipewire-pulse sees.
Also X11 under a standalone Xwayland with cookies, the accessibility bus,
and names on a desktop shell's session-bus connection.

### `vm-theming`

[`theming.nix`](theming.nix): host theming for GTK, by the colours in
screenshots and by what the sandbox sees of the host's themes.

### `vm-theming-qt`

[`theming-qt.nix`](theming-qt.nix): the same for Qt 5 and Qt 6 with qt5ct,
qt6ct and Kvantum, and which plugins are loaded.

### `vm-dconf`

[`dconf.nix`](dconf.nix): `dconf.enable` with defaults and locks of a system
database and the one-time copy from the `migrate-path`.

### `vm-dbus-precedence-broker`, `vm-dbus-precedence-dbus-daemon`

[`precedence.nix`](precedence.nix): with `wrapServicePackages = false` the
bus sees a wrapped and a raw copy of one service and must start the wrapped
one. The system also uses `onlyListedApps`.

### `vm-dbus-names`

[`dbusnames.nix`](dbusnames.nix): names an app asks for, as a tray icon
does, the grants that
[troubleshooting.md](../../docs/troubleshooting.md) recommends, and the
notifications for refused names.

### `vm-audit`

[`audit.nix`](audit.nix): the permission lines that
[audit mode](../../docs/troubleshooting.md#audit-mode) prints let the same
app pass in a second run.

### `vm-electron`

[`electron.nix`](electron.nix): element-desktop, signal-desktop and chromium
with `chromiumSandbox = "disabled"`, and a minimal X11-only Electron app in
a Wayland session. The screenshots of the three apps are in the test's
output. For the X11-only app, sway's view of the window is logged and not
asserted, because wlroots sometimes never makes one (`xe_mapped` in the
file).

### `vm-electron-inner-sandbox`

The same file with `innerSandbox = true`, the negative control: without
flatnix's rules all three apps must die in Chromium's sandbox setup.

### `vm-fhs-env`

[`fhs.nix`](fhs.nix): FHS mode for `buildFHSEnv` packages, with and without
`multiarch`, with two launchers of one root and with wrapped launchers.

### `vm-steam-fhs`

[`steam.nix`](steam.nix): Steam's profile and offline bootstrap, and
relaunches in the shape pressure-vessel asks for. The
[checklist](#steam-manual-checklist) has what needs the network.

### `vm-fhs-libs`

[`fhs-libs.nix`](fhs-libs.nix): 64-bit libraries of an FHS root, found with
`dlopen` and `dlmopen` through its `ld.so.cache`, also in relaunches and
with two runtimes at once.

### `vm-cli`

[`cli.nix`](cli.nix) with `part = "base"`: a stand-in agent in a CLI sandbox
with the defaults and the git example of
[cli-sandbox.md](../../docs/cli-sandbox.md). Project access,
`protectHostExecuted`, the private home, the terminal, and `portals`.

### `vm-cli-grants`

The same file with `part = "grants"`: what each option that grants more
opens, and what stays closed.

### `vm-x11-policy`

[`x11policy.nix`](x11policy.nix): `security.flatnix.x11`, the per-app key
and `fhs.x11` for apps of each kind, with and without a Wayland session.

### `vm-xorg`

[`xorg.nix`](xorg.nix): X11 on a real Xorg server in a session that a
display manager started.

### `vm-landlock`

[`landlock.nix`](landlock.nix): abstract sockets and signals under
Landlock's IPC scopes, X11 with the network, and X servers on TCP.

### `vm-landlock-unavailable`

The same file with `withLandlock = false`: the kernel boots without
Landlock, apps start with a warning, and `landlock = "require"` refuses.

### `vm-network`

[`network.nix`](network.nix), with `netcheck.py` in the sandboxes: the
`no-loopback` and `no-lan` modes of `apps.<name>.network` on two VMs, with
packet sniffers on both.

### `vm-host-services`

[`hostservices.nix`](hostservices.nix): CUPS, pcscd with a virtual reader,
`per-app-dev-shm`, and the USB portal with a stand-in for the consent
dialog (`usbbackend.py`).

### `vm-spawn`

[`spawn.nix`](spawn.nix): Spawn requests from a client in the sandbox
through the real flatpak-portal, which flatnix's own unit runs (mode A of
[spawn.md §2.2](../../docs/spawn.md)).

### `vm-spawn-intercept`

The same file with `intercept = true`: the system's `flatpak-portal.service`
runs flatnix-spawn (mode B).

### `vm-zypak`

[`zypak.nix`](zypak.nix): Chromium's and Electron's own sandbox through
zypak, by the processes in `/proc` and by `chrome://sandbox`.

### `vm-zypak-off`

The same file with `mode = "disabled"`, the negative control.

### `vm-background`

[`background.nix`](background.nix): the `flatpak` shim with the Background
and DynamicLauncher portals, planted autostart entries, launchers that give
the shim no signal, and `flatnix doctor`.

### `vm-background-flatpak`

The same file with `withFlatpak = true`: every call that is not for a
flatnix app reaches the real `flatpak`.

### `vm-userns`

[`userns.nix`](userns.nix): `allowUserNamespaces` with Firefox, what an
opted-in app can do itself, and the PipeWire socket it loses.

### `vm-compat`

[`compat.nix`](compat.nix): `programs.firefox` with its policies, and
packages that bring a bubblewrap sandbox of their own.

### `vm-compat-lib-disabled`, `vm-compat-lib-none`

[`compat-lib.nix`](compat-lib.nix): `flatnix.lib.wrapPackage` with the
module imported but disabled, and without the module.

### `vm-flatnix-run`

[`imperative-run.nix`](imperative-run.nix): `flatnix run` of a local flake
whose package claims a Flathub app's ID, built offline in the VM.

### `vm-bench`

[`bench.nix`](bench.nix) measures launch time and memory for
[performance.md](../../docs/performance.md) and takes the file chooser
screenshot. Its checks are loose bounds.

It is an on-demand test (`ondemand` in `ci-groups.json`): no CI group runs
it. `just bench`, `just test vm-bench` or `just ci-vm vm-bench` do.

### `vm-demo`

[`demo.nix`](demo.nix) records the README's demo
([`docs/media/README.md`](../../docs/media/README.md)) and checks that it
shows what its captions say.

It is an on-demand test (`ondemand` in `ci-groups.json`): no CI group runs
it. `just demo` (`scripts/media-demo`) runs it under a fresh derivation
name and copies the files to `docs/media`.

### `vm-try`

[`try.nix`](try.nix) runs the commands of the README's
[Try it in a VM](../../README.md#try-it-in-a-vm) on the system that
`nix run .#demo-vm` boots. It uses the demo's own session and none of the
harness below.

### `vm-home-manager-nixos`

[`home-manager.nix`](home-manager.nix) with `mode = "nixos"`: Home Manager's
NixOS module with `useUserPackages` and `useGlobalPkgs`.

### `vm-home-manager-standalone`

The same file with `mode = "standalone"`: no flatnix NixOS module. Also how
Spawn and the `flatpak` shim give way to a host Flatpak.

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

Other files in this directory are programs of single tests. The test file
that uses one names it.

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

### Adding a test, and when one fails

A new test is a file in this directory and an entry in `default.nix`. Its
header says what it checks and what it does not cover. Add it to one group in
`ci-groups.json` (`just hygiene` fails until it is in one) and to the table
and the sections of this README.

When a test fails, its log names the subtest. To look around in the VM, start
the interactive driver as above. If the test passes the next time, count how
often it fails with `scripts/ci-flake-rate <name>`.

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

[`tests/apps/vm.nix`](../apps/vm.nix) is the self-test of the app matrix.
Fixture apps go through the matrix's own steps, and each must get the
verdict it was built for
([app-matrix.md](../../docs/app-matrix.md) has the table).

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
   graphics-driver capture from `/run/parent` (docs/spawn.md §5.3). No test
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
