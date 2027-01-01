# Spawn, sub-sandboxes, zypak and FHS apps

This page describes how flatnix implements the Spawn method of
`org.freedesktop.portal.Flatpak`. It also covers how Chromium and Electron
apps keep their own sandbox through zypak, and how flatnix runs
`buildFHSEnv` apps such as Steam. `docs/architecture.md` §9 and
`docs/interfaces.md` §6 summarise it. §12 and §13 list where the code
differs from the design and what the VM tests showed. If this document and
the code disagree, fix one of them.

The design is based on these upstream sources, all pinned:

| source | pin | what was taken |
|---|---|---|
| flatpak (`portal/flatpak-portal.c`, `common/flatpak-run.c`, `common/flatpak-context.c`) | architecture.md pin `7f83d9ed` | Spawn contract, argv that the portal builds, sub-sandbox semantics |
| xdg-desktop-portal (`shared/xdp-app-info-flatpak.c`) | `68809391` | caller identification through the proxy, bwrapinfo and pidfds |
| zypak (github.com/refi64/zypak) | `693a71c5` (2025-09-02) | what zypak calls and with which flags |
| steam-runtime-tools (`pressure-vessel/wrap*.c`, `bin/launch-client.c`) | `3d111813` | what pressure-vessel calls inside a Flatpak |
| nixpkgs `pkgs/build-support/build-fhsenv-bubblewrap`, `pkgs/by-name/st/steam` | flake.lock nixpkgs | how a buildFHSEnv package builds its root |

Claims that no test covers say so where they are made. §10.5 lists what
the offline tests cannot reach, and §11 lists the open items.

## 0. Decisions at a glance

| # | question | decision |
|---|---|---|
| D1 | Who owns `org.freedesktop.portal.Flatpak`? | Upstream `flatpak-portal`, always. flatnix owns no portal bus name. |
| D2 | How does flatnix plug in? | flatpak-portal runs `$FLATPAK run ...` for every Spawn. flatnix sets `FLATPAK` to its own Rust binary `flatnix-spawn`. For flatnix callers it starts the sub-sandbox itself. For every other caller it `execv`s the real `flatpak` with argv, envp and fds unchanged (§2). |
| D2a | Whose flatpak-portal? | By default flatnix's own (`flatnix-flatpak-portal.service`, mode A). Spawn is on for flatnix apps and the system's Flatpak is not touched. Mode B routes the system Flatpak's `flatpak-portal.service` through `flatnix-spawn`. It is opt-in: `security.flatnix.spawn.interceptFlatpakPortal`. The two cannot share the bus name, so by default flatnix gives way to a system Flatpak and warns (§2.2, §2.4). |
| D3 | A Rust D-Bus service `flatnix-portal`? | Rejected (§2.3). Its role is split between flatpak-portal (D-Bus, caller lookup, fd validation, signals) and `flatnix-spawn` (policy and sandbox construction). |
| D4 | Caller identity | flatpak-portal's lookup (from the proxy's pid to `/.flatpak-info`, the I2 model) plus flatnix's own checks: instance record, `.ref` lock, bwrapinfo child pid, pidfd and that process's `/.flatpak-info` (§3). |
| D5 | Sub-sandbox construction | In-process library entry `flatnix::spawn` of the launcher crate, the same code as `flatnix-run`. There is no new user-facing `flatnix-run` flag, and caller data is not serialised into a command line again (§5). |
| D6 | Who may call Spawn | Per profile: `spawn = "none" \| "sandbox" \| "all"`, default `none`. For `none` the D-Bus proxy already refuses `Spawn` and `SpawnSignal`. zypak apps get at least `sandbox`. Anything else comes only from `apps.<name>.spawn` (or `spawn.defaultAccess`), never from the app ID. Steam needs `all` (relaunches), which you set (§5.1). |
| D7 | Chromium and Electron | zypak, packaged by flatnix (BSD-3-Clause). Option `security.flatnix.chromiumSandbox.{browsers,electron}` = `"zypak" \| "disabled" \| "unsandboxed-app"` (§6). |
| D8 | Chromium defaults | `zypak` for both kinds where Spawn is available. Without Spawn: browsers `unsandboxed-app` (not wrapped), Electron `disabled` (wrapped, `ELECTRON_DISABLE_SANDBOX=1`). Firefox stays wrapped (§6.4). |
| D9 | buildFHSEnv apps (Steam) | FHS mode: flatnix builds the FHS root itself inside its one bwrap, from the package's `passthru.fhsenv`. The package's own bwrap script never runs (§7). |
| D10 | Steam | Wrapped as `com.valvesoftware.Steam` (Flathub permissions) in FHS mode. pressure-vessel uses Spawn with `usr-fd`, so you set `apps.steam.spawn = "all"` (§5.1). Steam is not in the built-in excludes (§7.8). |

## 1. What the clients need (from their source)

### 1.1 The interface

`flatpak-portal` (`portal/flatpak-portal.c`) implements
`org.freedesktop.portal.Flatpak` at `/org/freedesktop/portal/Flatpak`:

* The property `version` (u) is 8 at the pin. In the property `supports`
  (u), bit 0 is `EXPOSE_PIDS`, set when bwrap is not setuid.
* `Spawn(ay cwd, aay argv, a{uh} fds, a{ss} envs, u flags, a{sv} options) → u pid`
* `SpawnSignal(u pid, u signal, b to_process_group)`
* The signals `SpawnStarted(u pid, u relative_pid)` and
  `SpawnExited(u pid, u wait_status)` are sent to the caller only.
* `CreateUpdateMonitor` is not used by any client below.

Spawn flags: `CLEAR_ENV` 1, `LATEST_VERSION` 2, `SANDBOX` 4, `NO_NETWORK`
8, `WATCH_BUS` 16, `EXPOSE_PIDS` 32, `NOTIFY_START` 64, `SHARE_PIDS` 128,
`EMPTY_APP` 256.

Sandbox flags (option `sandbox-flags`): `SHARE_DISPLAY` 1, `SHARE_SOUND` 2,
`SHARE_GPU` 4, `ALLOW_DBUS` 8, `ALLOW_A11Y` 16, `SHARE_INPUT` 32,
`SHARE_USB` 64, `SHARE_KVM` 128, `SHARE_SHM` 256, `SHARE_DEVICES` 512.

Other options: `sandbox-expose`, `sandbox-expose-ro` (as),
`sandbox-expose-fd`, `sandbox-expose-fd-ro` (ah),
`sandbox-a11y-own-names` (as), `unset-env` (as), `app-fd`, `usr-fd` (h).

### 1.2 zypak (spawn strategy)

`src/helper/main.cc` `DetermineZygoteStrategy` needs `version >= 4` and
`supports & EXPOSE_PIDS`. Otherwise zypak falls back to the "mimic"
strategy, which runs the `flatpak-spawn` binary.
`src/preload/host/spawn_strategy/spawn_launcher_delegate.cc` makes this
call for every Chromium child process (renderer, GPU, utility):

| field | value |
|---|---|
| cwd | `/` |
| argv | `$ZYPAK_BIN/zypak-helper child <fd assignments> - <chromium argv with --type=...>` |
| fds | Chromium's fd map (IPC sockets, the zygote/supervisor fds) |
| envs | `ZYPAK_BIN`, `ZYPAK_LIB`, `SBX_CHROME_API_PRV=1`, `SBX_PID_NS=1`, `SBX_NET_NS=1`, optionally `ZYPAK_DEBUG`, `ZYPAK_LD_PRELOAD`, `XDG_CONFIG_HOME` |
| flags | `EXPOSE_PIDS \| NOTIFY_START \| NO_NETWORK \| WATCH_BUS`, plus `SANDBOX` unless `ZYPAK_DISABLE_SANDBOX` |
| options | `sandbox-flags` = `SHARE_GPU` for `--type=gpu-process` (or `ZYPAK_ALLOW_GPU`), else none. `sandbox-expose-fd-ro` for `ZYPAK_LD_PRELOAD` libraries and `ZYPAK_EXPOSE_WIDEVINE_PATH` |

zypak uses `SpawnSignal` (Chromium kills children, usually with SIGKILL),
`SpawnStarted` (to learn the child's pid in its own pid namespace) and
`SpawnExited`. It uses `SpawnLatest` (`LATEST_VERSION`, no `SANDBOX`) only
with `ZYPAK_SPAWN_LATEST_ON_REEXEC=1`, which flatnix never sets. The bus
name is hard-coded (`kFlatpakPortalRef`).

### 1.3 pressure-vessel (Steam Linux Runtime)

If `/.flatpak-info` exists, pressure-vessel runs in Flatpak mode and
starts no bwrap of its own (`pressure-vessel/wrap-context.c`).
`wrap-flatpak.c` needs `[Instance] flatpak-version` ≥ 1.11.0 (flatnix
writes `pkgs.flatpak.version`) and warns without `devices=shm` or
`features=per-app-dev-shm`. It runs
`steam-runtime-launch-client --pass-env-matching=* --bus-name=org.freedesktop.portal.Flatpak`.
`wrap.c` adds `--app-path "" --share-pids --usr-path <mutable runtime copy>/usr --directory <cwd>`.
`bin/launch-client.c` turns that into one `Spawn` without `SANDBOX`:

| field | value |
|---|---|
| flags | `EMPTY_APP` (or option `app-fd`), `SHARE_PIDS` (needs `version >= 5` and `supports & EXPOSE_PIDS`), `CLEAR_ENV` only with `--clear-env` |
| options | `usr-fd` (O_PATH fd of the runtime copy's `usr`, needs `version >= 6`), `unset-env` (`version >= 5`) |
| envs | the whole environment (`--pass-env-matching=*`) minus the variables it edits |
| argv | pressure-vessel's adverb and the game command |

It also uses `SpawnSignal` and `SpawnExited`. It takes graphics drivers
from the parent's root, which a sub-sandbox sees at `/run/parent`
(`graphics-provider.c` `pv_graphics_provider_choose_mount_point`). The bus
name is hard-coded here too. Steam downloads the binary at run time, so it
cannot be patched.

### 1.4 `flatpak-spawn` (in every closure via `flatpak-xdg-utils`)

`flatpak-spawn [--sandbox ...] cmd` uses the same method, with any flag
combination. `flatpak-spawn --host` uses a different service
(`org.freedesktop.Flatpak`, a host escape), which the proxy filters
(architecture.md §5.3).

## 2. Architecture

```text
 sandboxed app ──D-Bus (its xdg-dbus-proxy, "org.freedesktop.portal.*" is talkable)──▶ flatpak-portal (upstream, host)
                                                                                         │ identifies caller: proxy pid → /proc/<pid>/root/.flatpak-info
                                                                                         │ validates expose fds/paths, builds `$FLATPAK run ...`,
                                                                                         │ envp = caller instance's run-environ, fds dup2'ed, setsid
                                                                                         ▼
                                                                       FLATPAK = flatnix-spawn-<config> (store program)
                                                                                         │
                                                  ┌──────────────────────────────────────┴───────────────────────────────┐
                              caller is a flatnix instance (§3)                                         caller is anything else
                                                  │                                                                      │
                         parse + validate request (§4), apply policy (§5)                 execv(<real flatpak>, argv), byte-identical
                         build sub-instance with flatnix::run, supervise bwrap                                            │
                         (exit status → SpawnExited, signals forwarded)                                      real Flatpak behaviour
```

### 2.1 Why upstream flatpak-portal stays the D-Bus front end (D1)

A session bus has exactly one owner of `org.freedesktop.portal.Flatpak`.
Real Flatpak apps hard-code that name: zypak in Flathub's Chromium and
Electron apps, Steam, IDEs. So do the two clients flatnix must support,
zypak and pressure-vessel. xdg-dbus-proxy cannot rename names. Whoever owns
the name must serve both real Flatpak callers and flatnix callers.

The real flatpak-portal already does:

* It identifies flatnix sandboxes the same way as Flatpak sandboxes.
  flatnix replicates `/.flatpak-info`, the proxy in its own bwrap, the
  instance directory, `run-environ` and `bwrapinfo.json`.
* It validates fds and expose paths, tracks children, emits the signals and
  implements `WATCH_BUS`.
* It execs `$FLATPAK` (`flatpak-portal.c:970`) with the caller's options
  rendered as a `flatpak run` command line. flatnix only has to implement
  that command line for its own callers.

Real Flatpak apps keep their upstream portal. In the default mode (A,
§2.2) nothing changes for them. With the opt-in `interceptFlatpakPortal`
(mode B) the only change is one `execv` through `flatnix-spawn` (§4.1),
covered by a test.

flatnix needs no D-Bus server, no fd-passing D-Bus code and no GLib.
Upstream fixes to the portal (CVE-2021-21261 and later) apply to flatnix
callers too.

### 2.2 Wiring (modules)

Spawn for flatnix apps is on by default (`spawn.enable`). The default is
mode A. flatnix runs its own copy of flatpak-portal for flatnix apps and
leaves any Flatpak installation alone. In mode B the system Flatpak's
portal starts `flatnix-spawn`. Mode B is opt-in through
`spawn.interceptFlatpakPortal` (D2a), so the Spawn calls of real Flatpak
apps never pass through `flatnix-spawn` unless you ask for it.

| setup | what the module does |
|---|---|
| NixOS, default (mode A, no `services.flatpak.enable`) | Runs the portal binary from `security.flatnix.spawn.flatpakPortalPackage` (default `pkgs.flatpak`). The user unit is `flatnix-flatpak-portal.service` (`Type=dbus`, `BusName=org.freedesktop.portal.Flatpak`, `ExecStart=<pkg>/libexec/flatpak-portal`, `Environment=FLATPAK=<program>`). The D-Bus service file `org.freedesktop.portal.Flatpak.service` (`SystemdService=flatnix-flatpak-portal.service`) comes through `services.dbus.packages`. The program has no real flatpak (`realFlatpak` null), so it refuses non-flatnix callers with 125. The build fails if a system or user package brings another `org.freedesktop.portal.Flatpak.service` (§12). |
| NixOS, `services.flatpak.enable`, neither `interceptFlatpakPortal` nor `spawn.enable` set | Nothing is wired and Flatpak is untouched, because the system's flatpak-portal already owns the name (§2.4). Spawn for flatnix apps is off (`spawn.available = false`, `spawn.status = "off (Flatpak enabled, see warning)"`). There is no error. A NixOS `warnings` entry (text in §2.4) says what that affects and names the two settings below. |
| NixOS, `services.flatpak.enable` and an explicit `spawn.enable = true`, no `interceptFlatpakPortal` | Evaluation error naming `interceptFlatpakPortal = true` and `spawn.enable = false` (or removing the setting). You asked for flatnix's own service, which cannot coexist with Flatpak's. |
| NixOS, `services.flatpak.enable` and `interceptFlatpakPortal = true` (mode B) | A drop-in for the existing user unit: `systemd.user.services.flatpak-portal.environment.FLATPAK = <flatnix-spawn program>`. The real flatpak path baked into the program is `spawn.realFlatpak`, by default `${config.services.flatpak.package}/bin/flatpak`. flatnix installs no unit or D-Bus file of its own. |
| NixOS, `interceptFlatpakPortal = true` without `services.flatpak.enable` | There is no unit to intercept. The setting is ignored with a warning and flatnix runs its own portal as in mode A. |
| NixOS, `services.flatpak.enable` and `spawn.enable = false` | Nothing. Flatpak is untouched, flatnix apps have no Spawn, no warning. |
| Home Manager inside NixOS | Nothing extra. The NixOS module did it. |
| Standalone Home Manager | Mode A, with a check at activation (below). |

#### Standalone Home Manager

Home Manager writes the unit to `~/.config/systemd/user/` and the service
file to `$XDG_DATA_HOME/dbus-1/services/`. flatnix's file in
`$XDG_DATA_HOME` would shadow a host Flatpak's, and Home Manager cannot see
a host Flatpak at evaluation time. So an activation step before
`writeBoundary` looks for another `org.freedesktop.portal.Flatpak.service`
in:

* the `<servicedir>`s of `/etc/dbus-1/session.conf` and
  `/usr/share/dbus-1/session.conf`
* `$XDG_DATA_DIRS`, `/usr/local/share`, `/usr/share` and
  `/run/current-system/sw/share`

flatnix's own files are skipped. If the step finds one, flatnix gives way
as on NixOS. Activation succeeds and prints the warning of §2.4 with the
file it found. A second step after `linkGeneration` removes the link to
flatnix's service file again. The unit has `ConditionPathExists=` on that
file and is never started. If flatnix's portal is still running, that step
also stops it. The next activation links the file and checks again, so
removing the host Flatpak brings Spawn back.

* With an explicit `spawn.enable = true`, a host portal fails the
  activation instead.
* With `interceptFlatpakPortal = true` and `spawn.realFlatpak` the check is
  skipped, and flatnix's portal also serves real Flatpak apps through
  `realFlatpak`.
* `interceptFlatpakPortal` without `realFlatpak` is ignored with a warning,
  and the check applies.

On both platforms, `realFlatpak` without effective interception is
ignored with a warning.

#### How a flatnix app reaches the service

zypak, pressure-vessel and `flatpak-spawn` call the well-known name
`org.freedesktop.portal.Flatpak` on the session bus. Inside the sandbox
that bus is the instance's xdg-dbus-proxy. The proxy allows two things
(`launcher/src/run/proxy.rs`), so the call reaches the host bus:

* Calls to `org.freedesktop.portal.Flatpak`
  (`--call=org.freedesktop.portal.Flatpak=*`). This is Flatpak's
  `--call=org.freedesktop.portal.*=*`, narrowed only for the
  DynamicLauncher interface (architecture.md §6.7).
* `--broadcast=org.freedesktop.portal.*=@/org/freedesktop/portal/*`

In mode A, D-Bus activation there finds flatnix's service file and starts
`flatnix-flatpak-portal.service`. `SpawnStarted` and `SpawnExited` are
unicast signals to the caller's connection, which the proxy passes. The
portal identifies the caller through the proxy's pid as in mode B (§3.1).
The client and the proxy rules are the same in both modes. Only the unit
that owns the name differs.

#### The `FLATPAK` program

flatpak-portal starts `$FLATPAK` with the caller instance's `run-environ`
as envp and not with its own environment (`flatpak-portal.c:950`). So
configuration cannot travel in the unit's environment. `FLATPAK` points to
a compiled `makeBinaryWrapper` wrapper. A shell script would be unsafe,
because `run-environ` is the user's launch environment and may carry
`BASH_ENV` or `ENV`. The wrapper runs
`<flatnix>/bin/flatnix-spawn --flatnix-config=<store json> -- "$@"`
(`modules/spawn.nix`). The JSON holds `schemaVersion`, `realFlatpak` (or
null) and `maxInstances`. Tools, seccomp filters and host-closure indexes
come from the caller's profile, a store path named in its instance record.
They always match what the caller was started with. `flatnix-spawn` removes
exactly that prefix before any pass-through.

A running portal keeps its old `FLATPAK` until it exits. flatpak-portal
exits by itself when it has no children and no update monitors
(`idle_timeout_cb`). D-Bus activation then starts it with the current unit.
After a switch that changes the program, restart it once with
`systemctl --user restart flatnix-flatpak-portal`. In NixOS mode B the unit
is `flatpak-portal`. Standalone Home Manager uses `flatnix-flatpak-portal`
in both modes. See also [After changing the Spawn
configuration](configuration.md#after-changing-the-spawn-configuration) in
the configuration guide.

The modules assert flatpak-portal ≥ 1.18.6 (1.19.x: ≥ 1.19.4), checked by
`eval-spawn-portal-version`. This covers portal `version` ≥ 6 (flatpak ≥
1.12), the CVE-2021-21261 fix and the CVE-2026-133845 fix (§9.4).

The portal package's bwrap must not be setuid. Otherwise `supports` lacks
`EXPOSE_PIDS` and zypak falls back to the mimic strategy. No module
assertion checks the portal package's bwrap. The setuid guard covers only
flatnix's own `tools.bwrap`.

### 2.3 Rejected alternatives

1. **Own Rust D-Bus service owning `org.freedesktop.portal.Flatpak`.** It
   would have to serve real Flatpak apps too, because the name is the same.
   It would reimplement the `flatpak run` invocation and the update monitor
   for them, or break them. It cannot coexist with a real flatpak-portal,
   and the user's machine may have real Flatpak apps.
2. **Own service under `org.flatnix.portal.Flatpak` and patched clients.**
   This works for zypak, which flatnix builds. It does not work for
   pressure-vessel, which Steam downloads at run time. Steam with Proton ≥
   5.13 would not work.
3. **Rename in the proxy.** A patched xdg-dbus-proxy would rewrite
   destinations, senders, `NameOwnerChanged` and match rules. That is a
   fork of a security-critical C program and departs from the "proxy
   identical to Flatpak" invariant (§7 parity). It gains nothing over D2.
4. **A private bus endpoint per sandbox.** The app's session bus is the
   proxy socket. A second bus would need a bus daemon or name multiplexer
   of flatnix's own.
5. **A shim between the portal and flatnix that re-parses into
   `flatnix-run --sub-sandbox ...` arguments.** Serialising caller strings
   into a command line again is the CVE-2024-32462 bug class. One
   in-process parser (D5) avoids it.

Revisit 1 only if flatpak-portal's command-line grammar becomes a
maintenance problem, or to drop the `pkgs.flatpak` dependency in mode A.

### 2.4 Mode A next to a system Flatpak

With `services.flatpak.enable`, mode A and the system's flatpak-portal
would both own `org.freedesktop.portal.Flatpak`. None of the ways to run
both keeps real Flatpak apps untouched and gives flatnix apps Spawn:

* **Both service files installed.** A session bus has one owner per name.
  Which file D-Bus activates depends on the order of its service
  directories, so one side silently loses Spawn. flatnix apps would reach
  the real `flatpak run`, which knows no `org.flatnix.Platform`.
* **flatnix's portal owns the name and passes other callers on.** That
  routes real Flatpak apps through `flatnix-spawn` too. It is mode B under
  another unit name, which flatnix keeps opt-in (§2.2).
* **flatnix apps use another name.** zypak and pressure-vessel hard-code
  the name, Steam downloads pressure-vessel, and xdg-dbus-proxy cannot
  rename (§2.3, items 2 and 3).
* **A second bus for flatnix sandboxes.** The sandbox's session bus is its
  one proxy socket, which also carries every other portal (§2.3, item 4).

So one side gives way. Unless you choose otherwise, flatnix does (D2a),
because adding `services.flatpak.enable` to a working configuration must
not break its build or activation.

This applies with `services.flatpak.enable` when neither
`spawn.interceptFlatpakPortal` nor `spawn.enable` is set explicitly. In
standalone Home Manager it applies when a host portal is found at
activation. "Set explicitly" means any definition of `spawn.enable` above
the option default, `mkDefault` included. Then:

* flatnix's own service (`flatnix-flatpak-portal` and its D-Bus service
  file) is not installed, and Flatpak is not touched.
* The read-only `security.flatnix.spawn.available` is `false` and
  `spawn.status` is `off (Flatpak enabled, see warning)`. Standalone Home
  Manager decides at activation, so there both still say on (see below).
* Everything that depends on Spawn reads `available`, not `spawn.enable`.
  The zypak defaults are chosen from it (§6.4). Steam's wrapping does not
  depend on it (§7.8).
* NixOS adds the warning below to `warnings`.

The report (`system.build.flatnixReport`, `home.flatnixReport`) has a
`Spawn (apps starting sandboxed helper processes): <status>` line below its
summary line. It marks every app whose `apps.<name>.spawn` asks for Spawn
(`sandbox` or `all`, for example Steam's `all`) with
`CHECK: Spawn access <access> but Spawn is off (...). Its Spawn calls fail`.
`spawn.defaultAccess` applies to every app without its own setting. Access
that comes only from it is covered by the Spawn line. While Spawn is on,
the report marks Spawn access instead (§5.1).

`report.json` has `spawn: { available, status, defaultAccess, yielded }`
and each group's `spawn` and `spawnPerApp`. `yielded` means that Spawn is
off because flatnix gave way to the system Flatpak. `flatnix doctor` warns
from it.

The warning names only what flatnix does with Spawn off. Each part whose
wrapping depends on `spawn.available` adds its own bullet. zypak adds one
per `chromiumSandbox` kind left automatic (§6.4). Steam has no bullet of
its own because its wrapping does not depend on Spawn. Without Spawn, Steam
still runs sandboxed, but pressure-vessel cannot start games on the Steam
Linux Runtime. No Proton game starts, and Steam's start-up check fails
(§7.8). The first bullet covers it, and the report marks Steam through its
`apps.steam.spawn = "all"`.

```text
security.flatnix: Spawn for flatnix apps is OFF: services.flatpak.enable is on.
Flatpak owns org.freedesktop.portal.Flatpak, the D-Bus name every Spawn
client (zypak, Steam's pressure-vessel, flatpak-spawn) hard-codes, so
flatnix's own Spawn service (flatnix-flatpak-portal) is not installed
and Flatpak is left untouched. What this affects:
  - flatnix apps that start processes through Spawn (flatpak-spawn;
    `apps.<name>.spawn` or `spawn.defaultAccess` "sandbox"/"all") cannot:
    their Spawn calls fail. The flatnix report marks each app that sets
    `apps.<name>.spawn`.
  - Chromium-family browsers are not wrapped (chromiumSandbox "unsandboxed-app"):
    they keep only Chromium's own sandbox and have your whole home and
    session. zypak, which keeps that sandbox inside flatnix, needs Spawn.
    The flatnix report marks each such browser. The detection reads names
    the package's programs contain, which any package can forge: set
    security.flatnix.chromiumSandbox.browsers = "disabled" to keep every
    detected browser wrapped.
  - Electron apps run with Chromium's own sandbox off
    (chromiumSandbox "disabled", ELECTRON_DISABLE_SANDBOX=1): only the
    flatnix sandbox isolates their renderers. zypak needs Spawn. The
    flatnix report marks each such app.
  - Apps that do not use Spawn are unaffected. Real Flatpak apps are
    untouched.
To turn Spawn for flatnix apps on, set
  security.flatnix.spawn.interceptFlatpakPortal = true;
The system's flatpak-portal then starts flatnix-spawn, which serves
flatnix apps and passes the Spawn calls of real Flatpak apps on to
flatpak unchanged.
To keep Spawn off and silence this warning, set
  security.flatnix.spawn.enable = false;
See "Mode A next to a system Flatpak" in docs/spawn.md.
```

Standalone Home Manager prints the same text at activation, with these
differences:

* The first line names the host's service file.
* The `interceptFlatpakPortal` lines add `spawn.realFlatpak`.
* The first bullet differs. The configuration was built with Spawn on, so
  the Spawn calls of flatnix apps reach the host's flatpak-portal. It does
  not know flatnix's runtime, and they fail. `spawn.available` and
  `home.flatnixReport` still say "on".
* The zypak bullet covers the apps built in zypak mode (§6.4). They stay
  wrapped, and their sandboxed child processes fail to start. Nothing is
  unwrapped automatically. The bullet names the settings that resolve to
  zypak. It suggests `chromiumSandbox.browsers = "disabled"` and
  `.electron = "disabled"` first, which keep the apps wrapped. The
  alternative it names is `unsandboxed-app`, which unwraps browsers and
  trusts names the package's programs contain. It also says what
  `spawn.enable = false` does to browsers left automatic (below).

In standalone Home Manager, flatnix's portal may still be running from
before the host Flatpak appeared. The step after `linkGeneration` then
also stops it (`systemctl --user stop flatnix-flatpak-portal.service`), so
it cannot keep the name and refuse the Spawn calls of real Flatpak apps.

The two settings in the warning:

* `spawn.enable = false` silences it. Nothing is wired and no warning is
  given. `spawn.available` is then `false` on NixOS and in standalone Home
  Manager alike. On the next build, browsers left automatic become
  `unsandboxed-app` (not wrapped) and Electron apps `disabled` (§6.4),
  without a warning. Only the report marks them. Set
  `chromiumSandbox.browsers = "disabled"` with it to keep every detected
  browser wrapped.
* `interceptFlatpakPortal = true` selects mode B (§2.2).

An explicit `spawn.enable = true` next to a system Flatpak without
`interceptFlatpakPortal` is an evaluation error. In standalone Home Manager
it is an activation error before `writeBoundary`. You asked for flatnix's
own service, which cannot coexist. Without a system Flatpak nothing changes
(mode A, on by default). With `interceptFlatpakPortal = true`, mode B is
wired.

Removing `services.flatpak.enable` from a configuration with
`interceptFlatpakPortal = true` does not break it either. Without a system
Flatpak the setting is ignored with a warning and flatnix runs its own
portal (mode A, and `spawn.status` says so). Standalone Home Manager
ignores `interceptFlatpakPortal` without `spawn.realFlatpak`, also with a
warning, and the activation check applies as without it. Both platforms
ignore `spawn.realFlatpak` with a warning where it is not used.

A Flatpak portal that comes from a package without
`services.flatpak.enable` is not covered by this. It still fails the build
(§12). `interceptFlatpakPortal` needs `services.flatpak.enable`, and there
is no Flatpak service for flatnix to give way to.

## 3. Caller identification and authentication

### 3.1 Chain of trust

1. **From the portal to the caller instance.** The `ProcessID` from
   `GetConnectionCredentials` of the D-Bus sender is the caller's
   xdg-dbus-proxy. The proxy runs in its own bwrap carrying the instance's
   `/.flatpak-info` (invariant I2). The launcher writes that file and the
   app cannot (I3). The portal reads `[Instance] instance-id` from it and
   opens `$XDG_RUNTIME_DIR/.flatpak/<id>`. `run-environ` comes from
   `<id>-private/` (0700, never mounted into any sandbox).
2. **From `run-environ` to flatnix-spawn.** `flatnix-run` appends
   `FLATNIX_INSTANCE_ID=<id>` to the `run-environ` it writes, after
   dropping any inherited `FLATNIX_INSTANCE_ID`. The portal uses that file
   as `flatnix-spawn`'s envp, so the variable names the instance the portal
   resolved from the caller. A sandbox cannot write `run-environ` or the
   info file.
3. **flatnix-spawn's own checks.** All must hold. Otherwise flatnix-spawn
   exits 125 and logs. It never passes a flatnix-looking call to the real
   flatpak.
   * `FLATNIX_INSTANCE_ID` is all digits, and `--runtime=org.flatnix.Platform`
     is in argv. A call with only one of the two markers is refused.
   * `XDG_RUNTIME_DIR` from the envp is owned by the uid, has mode 0700 and
     equals `/run/user/<uid>` after realpath.
   * `$XDG_RUNTIME_DIR/.flatpak/<id>/` exists (opened with `O_NOFOLLOW`
     along the way). Its `.ref` is fcntl-locked by someone (`F_GETLK`), so
     the instance is alive. `info` is a regular file owned by the uid,
     parses, and has `[Instance] flatnix-version` and `instance-id=<id>`.
     Its `[Application] name` equals the app ID in the argv's ref, and
     `[Instance] arch` and `branch` equal the ref's.
   * The instance record `$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`
     (§3.2) exists. It is a regular file owned by the uid with mode 0600,
     in a 0700 directory owned by the uid, opened `O_NOFOLLOW`. Its
     `instanceId` and `appId` agree with the above.
   * A mirror of xdg-desktop-portal's `get_bwrap_pidfd` succeeds.
     `bwrapinfo.json` is a regular file owned by the uid, and its
     `child-pid` goes to `pidfd_open`. `/proc/<pid>/root/.flatpak-info`
     (opened through a directory fd of `/proc/<pid>/root`) is a regular
     file whose `instance-id` is `<id>` and whose `[Application] name` is
     the app ID. Then `pidfd_send_signal(pidfd, 0)` succeeds, so the
     process is still the one checked. If `--parent-pid=N` is in argv it
     must equal that `child-pid`.
   * `info`, `bwrapinfo.json`, the record and `/.flatpak-info` are opened
     `O_NONBLOCK`. A FIFO put in place of one is opened at once and
     refused by its type, so it cannot make flatnix-spawn wait forever.
   * The record's `spawn` permission allows the requested mode (§5.1).

The portal itself uses the proxy's `ProcessID` without a pidfd. Flatpak
accepts the same window. The proxy lives as long as the sandbox, and the
portal caches by unique bus name. flatnix adds the pidfd checks above on
the sandbox side.

### 3.2 Instance record

`flatnix-run` writes a record for every instance it starts (normal
launches and sub-instances) before it execs bwrap. It writes it atomically
(`O_EXCL|O_NOFOLLOW` temp file, then rename) into
`$XDG_RUNTIME_DIR/.flatnix/instances/` (0700). The whole `.flatnix` tree is
hidden from every sandbox (architecture.md §6.4). The launcher removes the
record when it exits. The garbage collection pass that removes stale
`.flatpak/<id>` directories also removes stale records.

The format is defined in `launcher/src/spawn/record.rs` (schemaVersion 1,
unknown fields refused):

```jsonc
{
  "schemaVersion": 1,
  "instanceId": "1234567890",
  "appId": "org.chromium.Chromium",
  "kind": "app",                      // app | sub-sandbox | relaunch
  "parent": null,                     // instance ID of the caller for sub-instances
  "root": "1234567890",               // top-level instance (for per-app limits)
  "profile": "/nix/store/…/share/flatnix/org.chromium.Chromium.profile.json",  // "" for sub-sandboxes
  "spawn": "sandbox",                 // none | sandbox | all (profile option after overrides)
  "allowed": { "shared": ["network"], "sockets": ["wayland"], "devices": ["dri"], "features": [] },
                                      // computed (condition-evaluated) permissions, x11 resolved from fallback-x11
  "exports": [ { "path": "/home/alice/Downloads", "mode": "rw" },
               { "path": "/home/alice/.local/share/flatpak", "mode": "hidden" }, … ],
                                      // resolved host paths for expose checks: ro | rw | hidden (a tmpfs over
                                      // the host path: --nofilesystem, ~/.var/app, the Flatpak user dir,
                                      // the runtime override dir)
  "seccomp": "base",                  // the filter the instance runs under
  "home": "/home/alice"
}
```

The record holds no store closure, host closures, FHS root or custom
`/usr`. A sub-sandbox reads the store closure from the caller's profile and
takes the host closures it needs (GPU, ALSA, fonts) from the launcher's
cache. A relaunch runs the caller's profile again (§5.3).

The record is the only source of "what the caller has". The profile alone
is not enough. Runtime overrides (architecture.md §6.11) and conditional
permissions are evaluated per launch, and sub-instances are narrower than
their profile.

## 4. The request

### 4.1 Pass-through for non-flatnix callers

A call is passed through if `FLATNIX_INSTANCE_ID` is not in the environment
and `--runtime=org.flatnix.Platform` is not in argv. `flatnix-spawn` then
strips its own `--flatnix-config=... --` prefix and `execv`s the configured
real `flatpak`. It passes the remaining argv (argv[0] set to that path),
the unchanged environ and all inherited fds. It does not parse, log or open
anything else first. Without a configured real flatpak it exits 125. This
is the only code path real Flatpak apps go through.

### 4.2 Grammar (flatnix callers)

flatpak-portal builds `run [options...] <appId>/<arch>/<branch> [args...]`
(`flatpak-portal.c:977-1486`), with each valued option as one
`--name=value` token. `flatnix-spawn` accepts exactly this closed set, in
any order before the ref. The first token not starting with `--` is the
ref. Everything after it is argv[1..] verbatim.

| token | handling |
|---|---|
| `--clear-env` | `CLEAR_ENV` |
| `--sandbox` | sandbox mode (§5.2) |
| `--socket=wayland\|fallback-x11\|x11\|pulseaudio`, `--share=ipc`, `--device=dri\|input\|usb\|kvm\|shm\|all` | sandbox grants, re-checked against the record (§5.2) |
| `--share=network`, `--unshare=network` | network as computed by the portal, re-checked |
| `--session-bus`, `--a11y-bus`, `--a11y-own-name=...` | refused, because `ALLOW_DBUS` and `ALLOW_A11Y` are not supported (§5.2) |
| `--nosocket=session-bus`, `--no-session-bus`, `--no-a11y-bus` | accepted only if the record says the same (flatnix never writes `no-session-bus`), else refused |
| `--env-fd=N` | caller environment (§5.6) |
| `--unset-env=NAME` | caller environment |
| `--parent-pid=N` | must equal the caller's child pid (§3.1) |
| `--parent-expose-pids`, `--parent-share-pids` | pid namespace (§5.8) |
| `--instance-id-fd=N` | `NOTIFY_START` (§5.9) |
| `--bind-fd=N`, `--ro-bind-fd=N` | expose (§5.7) |
| `--usr-fd=N`, `--app-fd=N`, `--app-path=` (empty value only) | relaunch mode only (§5.3) |
| `--runtime=org.flatnix.Platform`, `--runtime-version=<record's>` | markers that must match the info file |
| `--commit=...`, `--runtime-commit=...` | refused (flatnix writes no commits, so the portal never emits them) |
| `--devel` | refused (flatnix never writes `[Instance] devel`) |
| `--cwd=PATH` | §5.5 |
| `--command=ARGV0` | §5.5 |

flatnix-spawn exits 125 on any other token or a repeated singleton. The
same goes for a malformed fd number, an fd that is not open, or a ref that
does not match the info file. argv has at most 4096 entries and 1 MiB in
total. One token is at most 128 KiB.

New flatpak-portal versions that add options therefore fail closed for
flatnix callers. Spawn returns a pid, the child exits 125 and
`SpawnExited` reports it. Real Flatpak callers keep working.

## 5. Sub-instance semantics

### 5.1 Who may spawn what

The profile option is `options.spawn`. The module sets it from
`apps.<name>.spawn`, with the global default
`security.flatnix.spawn.defaultAccess` (default `"none"`):

| value | allows |
|---|---|
| `none` | nothing. The D-Bus proxy answers `Spawn` and `SpawnSignal` with `AccessDenied`, and nothing reaches flatpak-portal or `flatnix-spawn` |
| `sandbox` | `SANDBOX` requests only. A relaunch exits 125 |
| `all` | `SANDBOX` requests and relaunches (no `SANDBOX`), including `usr-fd`, `app-fd` and `EMPTY_APP` |

The wrapper builder takes the value from `apps.<name>.spawn` (app ID key,
then pname), or else from `spawn.defaultAccess`. It raises the value to
`sandbox` for groups with `chromiumSandbox = "zypak"` (§6.2). An explicit
`none` there is a build error. It has no per-app-ID values. A relaunch
keeps the caller's own value, because it runs the caller's profile. An
instance of kind `sub-sandbox` always gets `none`. It has no bus to call
the portal anyway. A profile without `options.spawn` (older builds,
`wrapPackage` without the module) means `none`.

The access is enforced twice. The launcher builds the session-bus proxy
rules from the same `options.spawn` that it writes to the instance record
(`Access::of_profile`), so the two cannot disagree. With `none`
(`launcher/src/run/proxy.rs` `portal_call_rules`, architecture.md §6.7):

* On `org.freedesktop.portal.Flatpak` the proxy allows only
  `CreateUpdateMonitor`, the update monitor objects and the standard
  interfaces (`Properties`, `Introspectable`, `Peer`). `Spawn` and
  `SpawnSignal` get `org.freedesktop.DBus.Error.AccessDenied` from
  xdg-dbus-proxy. flatpak-portal's Spawn handler, the request parser (§4.2)
  and the caller identification (§3) never see the request.
* The `version` and `supports` properties stay readable. A client that
  checks them first (zypak §1.2, pressure-vessel §1.3) behaves as it does
  when a Spawn call fails.
* A session-bus `talk` or `own` grant that covers the name (exactly or as
  `NAME.*`, such as `org.freedesktop.portal.*`) is lowered to `see` with a
  warning at launch. An app ID whose implicit `--own=<appId>.*` covers it
  is refused (exit 126). Either would let every call through.

`flatnix-spawn` still checks the access from the instance record (§3.2)
for every request, and refuses relaunches for `sandbox`. An app with
`--socket=session-bus` has no proxy, so that check is its only one. With
`sandbox` or `all` the proxy rules are Flatpak's.

Flatpak (flatpak-portal 1.18.6, `handle_spawn`) lets every app call Spawn,
because `org.freedesktop.portal.*` is always reachable through the proxy.
The portal checks no per-app permission, neither for `SANDBOX` nor for
relaunches with `usr-fd`, `app-fd`, `SHARE_PIDS` or `EMPTY_APP`. It only
refuses path exposes from callers without an `instance-path`. Flatpak
parity is therefore `all` for every app.

**The default is `none`.** Sub-sandboxes are safe by construction, because
each is strictly narrower than its caller (§5.2). But the request parser
and the launcher are new attack surface, so flatnix exposes them only where
needed. zypak apps get `sandbox` from their `chromiumSandbox` mode.
`flatpak-spawn --sandbox` needs `apps.<name>.spawn = "sandbox"`.
`defaultAccess = "sandbox"` or `"all"` moves towards Flatpak parity.

**`all` only on request** (`apps.<name>.spawn = "all"` or `defaultAccess =
"all"`). A relaunch keeps the app's permissions, but it:

* runs a second full instance from a caller-chosen `/usr` and `/app`
* can join the caller's pid namespace
* reaches much more new code (§5.3, §13.2)
* lets a process that confined itself (a renderer, a sub-process with its
  own seccomp filter) start an unconfined copy of the app

No app gets that unless you name it.

**No generic signal says "this app relaunches itself".** Flatpak needs no
permission for it, so Flathub metadata cannot say it. flatnix encodes no
knowledge of specific apps either (cli-sandbox.md §2). Two signals come
close, but both would grant a capability on unrelated grounds, so the
builder derives `all` from neither:

* The features `devel` and `multiarch` (Steam's) match 23 apps in the
  Flathub database (4197 apps when this was checked). These are game
  launchers and Wine front-ends, but also an assembler IDE. The features
  grant ptrace and 32-bit syscalls, not relaunches.
* `requiredFlatpak >= 1.12` (Spawn version 6, `usr-fd`) is set by a handful
  of apps for unrelated features.

**Steam is known to need `all`.** This is documented and not built in. The
Steam Linux Runtime, pressure-vessel and the start-up check of
`steam-runtime-check-requirements` relaunch Steam.

* With `sandbox`, a refused relaunch exits 125. `flatnix-spawn`'s error on
  the caller's stderr names `apps.<name>.spawn = "all"`.
* With `none` the request never reaches `flatnix-spawn`, so there is no
  such hint at run time. The app reports the refusal in its own words. A
  client that shows the D-Bus error names
  `org.freedesktop.DBus.Error.AccessDenied` for
  `org.freedesktop.portal.Flatpak.Spawn`. Steam's start-up check stops its
  first start with a dialog that it "requires a working D-Bus session bus
  and flatpak-portal service". Either means it needs `apps.<name>.spawn`.

**Multi-arch FHS environments get a warning.** The NixOS and Home Manager
modules warn about a sandboxed `buildFHSEnv` package when all of these are
true (`glue.fhsSpawnNoneApps` in `modules/wrap.nix`, check
`eval-warnings`):

* It has 32-bit libraries (`fhsEnv.multiArch`, FHS mode on, §7.2).
* Spawn is available.
* Its access is `none` only because neither `apps.<name>.spawn` (pname or
  app ID key) nor `spawn.defaultAccess` sets another.

That is the shape of game launchers, whose container runtimes use Spawn
inside a Flatpak sandbox. Steam is one. Lutris and Heroic are others, and
they are built-in excludes. The signal is too weak for a grant (see
`multiarch` above), so it only names the apps before their first start. Any
`apps.<name>.spawn` value, `"none"` included, acknowledges an app and
silences the warning.

**Every widening is visible** (security-tradeoffs.md §3.3). With Spawn on,
the report (`system.build.flatnixReport`, `home.flatnixReport`) shows:

| where | when | text |
|---|---|---|
| the Spawn line | `spawn.defaultAccess` is not `none` | `Spawn (apps starting sandboxed helper processes): <status>, default access <level> (every app without apps.<name>.spawn)` |
| the app's line | `apps.<name>.spawn = "all"` | `NOTE: Spawn access all (apps.<name>.spawn): the app can relaunch itself with a /usr and /app of its choosing. A sub-process that confined itself can start an unconfined copy` |
| the app's line | access `sandbox` or `all` (from either option) and `allowUserNamespaces` | `CHECK: Spawn with allowUserNamespaces: requests that join the app's pid namespace (EXPOSE_PIDS, SHARE_PIDS, e.g. pressure-vessel) are refused. Requests with a new pid namespace still work` |

* Access `all` that comes only from `spawn.defaultAccess` is not marked on
  each app. The Spawn line and an evaluation warning name it once.
* The NixOS and Home Manager modules warn when `spawn.defaultAccess =
  "all"`. The warning says that every app without its own
  `apps.<name>.spawn` may relaunch itself with a `/usr` and `/app` of its
  choosing, and recommends per-app grants. Home Manager inside NixOS does
  not repeat the NixOS module's warning when it inherits the value.
* `"sandbox"` gives no warning, because a sub-sandbox is strictly narrower
  than its caller (§5.2). zypak apps that get `sandbox` from their
  `chromiumSandbox` mode get no Spawn line.
* The `allowUserNamespaces` line is a `CHECK` and not a build error,
  because only requests that join the app's pid namespace are refused
  (§5.8). zypak always joins it, so there it is a build error.
* While Spawn is off, `CHECK: Spawn access <access> but Spawn is off`
  replaces these lines (§2.4).

### 5.2 Sandbox mode (`SANDBOX`, zypak)

This is a port of `flatpak_context_make_sandboxed` and
`flatpak-portal.c:984-1056`, then intersected with the caller's record.
Every row is "granted only if the request asks for it and the caller's
record has it":

| dimension | sub-sandbox gets |
|---|---|
| shares | `network` if the caller has it and `NO_NETWORK` is not set. `ipc` if `SHARE_DISPLAY` and the caller has `ipc` and an X11 socket (Flatpak's rule). Otherwise `--unshare-net`/`--unshare-ipc`. [+] A caller with `options.network` (configuration.md, "Network control") never gets `network`. The sub-sandbox cannot join the caller's private namespace, and the host's would undo the option. It gets its own with only a loopback (the caller's record lists no `network`) |
| sockets | `wayland`, `fallback-x11`, `x11` if `SHARE_DISPLAY` and the caller has that socket. `pulseaudio` if `SHARE_SOUND`. Never `session-bus`, `system-bus`, `ssh-auth`, `pcsc`, `cups`, `gpg-agent` |
| devices | `dri` if `SHARE_GPU` and the caller has `dri` or `all`. `input`/`usb`/`kvm` likewise with `SHARE_INPUT`/`SHARE_USB`/`SHARE_KVM`. `shm` if `SHARE_SHM` and the caller has `shm`. `all` if `SHARE_DEVICES` and the caller has `all`. `/dev/ntsync` always, as in a launch |
| features | `multiarch` if the caller has it. Never `devel`, `bluetooth`, `canbus`, `per-app-dev-shm` |
| seccomp | the variant for those features: `base` or `multiarch`, always ⊆ the caller's variant |
| filesystems, persist | none. `$HOME` is `--tmpfs`. There are no `~/.var/app/<appId>` binds, no `XDG_*_HOME` directories and no xdg-user-dirs. `/tmp` is a private tmpfs (not the per-app tmp) |
| runtime directory | a fresh `/run/user/<uid>` (0700) with only the granted sockets. No per-app `xdg-run`, no document portal, no `doc` member |
| D-Bus | none (no session, system or a11y proxy). `ALLOW_DBUS`, `ALLOW_A11Y` and `sandbox-a11y-own-names` are refused, because no known client needs them (§11) |
| store | the caller's `storeClosure`, never more. Host closures come only as the grants need them: GPU (and 32-bit GPU) if `dri` is granted, ALSA if sound is granted. Fonts always come (read-only data, like Flatpak's runtime fonts) |
| FHS root | for a caller in FHS mode (§7), the same root as the caller's, from its closure, in place of the `/bin/sh` and `/usr/bin/env` shims. That is the root's top-level entries and `/etc` entries, `/etc/ld.so.conf`, the `<glibc>/etc` links and the time zone at `/etc/zoneinfo` (architecture.md §6.14). The caller's ld.so cache comes as read-only data (as in an FHS relaunch, §5.3), because the command runs without the init script that builds one. Without the root the caller's unpatched programs cannot run. An AppImage's Electron binary started as the zygote fails with ENOENT because its loader `/lib64/ld-linux-*.so.2` is missing |
| `/etc` | flatnix's synthesised set (architecture.md §6.3 B) |
| covered places | nothing. What `extraBinds` or a `!path` grant covers in the caller is missing here, or empty if it lies inside a bound directory (§5.4) |
| Wayland | if granted, a new security context (engine `org.flatpak`, the app ID, the new instance ID) |
| X11 | if granted, the filtered Xauthority, as in a normal launch |
| exposes | §5.7 |

The sub-sandbox is a new numeric instance (architecture.md §6.1). Its
`/.flatpak-info` carries the narrowed `[Context]`, `[Instance]
sandbox=true`, `instance-id`, `arch`, `branch`, `flatpak-version` and
`flatnix-version`. It has no `instance-path`, so flatpak-portal refuses
path-based exposes from inside, as Flatpak does. The instance record has
`kind = sub-sandbox`, `parent` and `root`.

### 5.3 Relaunch mode (no `SANDBOX`: pressure-vessel, `flatpak-spawn`)

A relaunch is "the same app with the same permissions". It launches the
caller's profile again with runtime overrides re-applied, as a new
`flatnix-run --profile <P>` would do, plus the request's modifiers:

* `NO_NETWORK` removes `network`. `CLEAR_ENV`, the environment and cwd work
  as in §5.5 and §5.6. [+] With `options.network` the relaunch gets a
  private namespace of its own through pasta, as a fresh launch would
  (configuration.md, "Network control").
* Exposes work as in §5.7, the pid namespace as in §5.8.
* `app-fd` is mounted read-only at `/app` (same checks as `usr-fd`).
  `EMPTY_APP` gives an empty `/app`. `/run/parent/app` is an empty
  directory, because flatnix apps have no `/app`.
* The store closure and the host closures stay mounted as in the parent.
* It has the same app ID, its own instance, its own D-Bus proxy (same
  policy) and its own Wayland security context. The per-app `tmp` and
  `xdg-run` are shared as for any instance of the app. The record has
  `kind = relaunch`.

**`usr-fd`** needs `spawn = all`. The fd must be an O_PATH directory that
the caller can see (§5.7 checks). It is mounted with `--ro-bind-fd` at
`/usr`.

* The FHS top-level links `/lib`, `/lib32`, `/lib64`, `/bin` and `/sbin`
  to `usr/...` are created for those that exist in the tree (a port of
  `flatpak_run_setup_usr_links`). They replace flatnix's `/bin/sh` and
  `/usr/bin/env` shims.
* In `/etc`, flatnix's synthesised entries win. Every other entry of
  `<usr>/etc` is linked from a read-only bind of that directory at
  `/run/flatnix/usr-etc`.
* The caller's own root is exposed as Flatpak does for a custom `/usr`.
  `/run/parent/usr` is the caller's `/usr` (the FHS root's `usr` for FHS
  apps, an empty directory otherwise). `/run/parent/etc` and the
  `/run/parent/{lib,lib32,lib64,bin,sbin}` links are there too.
* `/run/parent/nix` links to `/nix` and `/run/parent/run/opengl-driver{,-32}`
  to `/run/opengl-driver{,-32}`, because on NixOS the parent's libraries
  resolve to store paths. No test checks whether pressure-vessel's driver
  path translation works this way. That needs a real Steam Linux Runtime
  (§11).
* flatnix provides no ld.so cache of its own, as Flatpak does not with a
  custom `/usr`. `/etc/ld.so.cache` and `/etc/ld.so.conf` are the tree's.
  For an FHS caller, every glibc of its root (`fhs.glibcEtc`, 64- and
  32-bit) gets the same read-only `<glibc>/etc` with links to
  `/etc/ld.so.cache` and `/etc/ld.so.conf` as in FHS mode. So a Nix glibc
  that pressure-vessel takes over from `/run/parent` reads the runtime's
  cache (§13.2).

**Loader cache of a custom `/usr`** (a departure from Flatpak, §5.12 A).
`<usr>/etc/ld.so.cache` or `ld.so.conf` may be a symlink to an absolute
path in a subdirectory `D` of `/run/user/<uid>`. For pressure-vessel in
Flatpak mode, `D` = `pressure-vessel/ldso`. The relaunch then gets a
private copy of the caller's `D`, mounted read-write at `/run/user/<uid>/D`
over the shared runtime directory. The copy holds the symlinks and regular
files as the caller sees them at that moment. The cache the relaunch
regenerates there stays its own. The rest of the runtime directory stays
shared. This needs bubblewrap 0.12 or later. Otherwise flatnix warns and
`D` stays shared.

A relaunch is never wider than a fresh launch of the caller's profile. It
can be wider than a caller that was started under a runtime restriction
that has since been removed. Any new launch gets the same (Flatpak parity).

### 5.4 Narrowing invariant (I9)

For a sandbox-mode sub-instance S of caller C, for every dimension D of
§5.2: `S.D ⊆ C.D`, where `C.D` is read from C's record, and
`mounts(S) ⊆ mounts(C) ∪ {tmpfs, synthesised read-only data, objects C can
reach (exposes, §5.7)}`. Nested sub-sandboxes narrow from their own record,
so the property is transitive. §10 lists the tests.

`extraBinds` and `!path` grants can cover a path that every sandbox has, such
as `/etc/machine-id` or a device. S then leaves this path out
(`launcher/src/run/covered.rs`). If the path lies inside a directory that S
binds from the host, S has an empty file or directory there. The rule compares
everything S would mount with the caller's profile and record. It has no list
of paths.

* The order is that of a launch. An extra bind covers everything. A `!path`
  covers only what a launch mounts before the grants. Sockets and fonts come
  after them. So an app with `!/tmp` keeps its X11 socket, and so does S.
* S does not show what the user put there instead. S has none of the user's
  files, and the replacement is one of them. So a program in S that needs the
  file has to do without it. If it fails, remove the bind or give the app the
  file at another path.
* Only the covered name is gone. With a bind over
  `/etc/ssl/certs/ca-bundle.crt`, S still has the host's CA bundle under its
  other names.
* A link into the store stays, such as `/bin/sh`. It shows only what both have
  in their store.
* A bind of the host's own path to the same place covers nothing if it allows
  as much as S would get. With `mode = "ro"` on a device S does not get the
  device.
* An `optional` bind always counts, also when its source is missing.
* Without the host's `/dev` S gets the minimal one of bwrap.
* Exposes stay (§5.7), because the caller sees them itself.

### 5.5 argv and cwd

* argv[0] comes from `--command=`. Without it the profile's
  `command.default` is used. argv[0] must be non-empty and must not start
  with `-` (defence in depth for CVE-2024-32462). It may be any path.
  `execvp` resolves it inside the sub-instance, whose filesystem is a
  subset of the caller's. Running "foreign" code there gives nothing the
  caller does not have. The store-closure command rule of a normal launch
  (profile-schema.md §2) does not apply to sub-instances.
* argv goes after `--` into the sealed `--args` memfd of bwrap, never onto
  a command line that is parsed for options. The launcher never applies
  `--file-forwarding` (CVE-2021-21381 class) or `command.extraArgs` to a
  sub-instance. zypak's own wrapper and `--no-sandbox` logic (§6) does not
  apply either, because zypak passes complete child argv.
* cwd must be absolute, contain no NUL and be at most `PATH_MAX`. It
  becomes `--chdir`. bwrap resolves it inside the new namespace. If it
  does not exist there, bwrap fails and the request fails (Flatpak
  behaviour). [+] A cwd of `/app` always works, because every Flatpak
  sandbox has that directory and Chromium's own Flatpak sandbox code relies
  on it. flatnix apps have no `/app`, so the new sandbox gets an empty one.

### 5.6 Environment

The host-side processes (`flatnix-spawn`, the launcher, bwrap, the proxy)
never receive caller data in their environment. flatpak-portal puts caller
variables into `--env-fd` (a sealed memfd, the CVE-2021-21261 fix), and
`flatnix-spawn` parses that memfd as data. bwrap is still exec'ed with an
empty envp (architecture.md §6.3).

Inside the sub-instance the environment is built in this order:

1. The host allowlist from the envp (architecture.md §6.6, empty with
   `CLEAR_ENV`).
2. The context's `[Environment]`. A relaunch uses the profile's. Sandbox
   mode has none.
3. The caller's `--env-fd` variables and `--unset-env` names.
4. flatnix's fixed variables (`FLATPAK_ID`, `container`, `XDG_RUNTIME_DIR`,
   socket and bus addresses). They come last, so they cannot be overridden.

Caller variables are otherwise unrestricted inside. `LD_PRELOAD` there is
how zypak works.

**The caller's display in a relaunch** (a departure from Flatpak, §5.12
B). After the socket set-up, a relaunch takes two variables from the caller
in `--env-fd`:

* `DISPLAY`, if X11 is granted to it and the value parses as a display.
* `WAYLAND_DISPLAY`, if Wayland is granted to it and the value is a plain
  socket name in `$XDG_RUNTIME_DIR` (no `/`, not hidden).

A name the caller also lists in `--unset-env` is not taken. `XAUTHORITY`
stays flatnix's filtered file, and `WAYLAND_SOCKET` is never taken. Nothing
is mounted for it. The relaunch reaches the caller's server the way the
caller does, through what they already share. That is the per-app runtime
directory, and the host network namespace when both have `shared=network`.
Sandbox-mode sub-sandboxes are unchanged. Their runtime directory is fresh,
so a caller's nested socket is not there anyway (Flatpak is the same).

**`XDG_SESSION_TYPE`** (flatnix only, architecture.md §6.6 step 6). After
the socket set-up, a sub-instance with exactly one display gets
`XDG_SESSION_TYPE` set to it (`x11` or `wayland`), in both modes. A value
the caller sets in `--env-fd` or names in `--unset-env` wins and is not
changed. On a relaunch, so does the profile's `[Environment]`. Sandbox mode
applies no `[Environment]`, so a per-app
`apps.<name>.environment.XDG_SESSION_TYPE` does not reach it unless the
caller passes the variable. Chromium child processes that zypak starts this
way do not depend on it. They get the browser's `--ozone-platform` on their
command line.

The env-fd holds at most 1 MiB and 4096 entries. Each entry is
`NAME=VALUE`, with NAME non-empty, without `=` or NUL, and at most 4 KiB.
A violation fails the request.

### 5.7 File descriptors and exposes

**Inherited fds** (the `fds` map). The portal has `dup2`'ed them to their
target numbers and set `TIOCSCTTY` for a tty on 0-2. They are passed to
the payload at the same numbers, at most 256. The launcher allocates its
own fds with `O_CLOEXEC` and does not interpret inherited ones. The one
exception is a tty on 0-2, used for the terminal hand-over of
architecture.md §6.12. The seccomp filter blocks TIOCSTI and TIOCLINUX on
it.

**Expose fds** (`--bind-fd`, `--ro-bind-fd`). They come from
`sandbox-expose[-ro]` paths that the portal resolved beneath
`<instance-path>/sandbox`, or from `sandbox-expose-fd[-ro]`. There can be
at most 64. Each must pass these checks:

1. It is `O_PATH` and `fstat`s to a directory or regular file (no symlink,
   socket, FIFO or device).
2. Its caller-side path `D` = `readlink /proc/self/fd/N` is absolute and
   normalised (no `.`, `..` or `//`).
3. It is reachable at `D` in the caller.
   `openat2(<dirfd of /proc/<child-pid>/root>, D, O_PATH|O_NOFOLLOW, RESOLVE_IN_ROOT|RESOLVE_NO_SYMLINKS|RESOLVE_NO_MAGICLINKS)`
   yields the same `(st_dev, st_ino)`. The child pid is verified by pidfd
   (§3.1).
4. For read-write (`--bind-fd`) both of these must hold, otherwise it is
   refused:
   * The most specific entry of the caller's record at or above `D` is
     `rw`. The caller's own `~/.var/app/<appId>` counts as one. So a `:ro`
     or hidden path below an rw grant stays what it is.
   * `D` is not on a read-only mount (`fstatvfs` `ST_RDONLY` of the fd,
     which is the caller's mount).
5. `D` is not `/` and is not at, under, or a parent of these:
   `/.flatpak-info`, `/proc`, `/sys`, `/dev`, `/etc`, `/usr`, `/app`,
   `/run/flatpak`, `/run/host`, `/run/parent`, `/run/flatnix`,
   `/run/user`, `/tmp/.X11-unix`, `/nix`, and the runtime-directory guard
   list (`.flatpak`, `.flatpak-helper`, `.dbus-proxy`, `.flatnix`). Store
   paths inside the caller's closure are skipped as already mounted. Other
   `/nix` paths are refused. §12 lists more reserved destinations.
6. For a directory, the caller sees exactly the host's tree below `D`.
   bwrap mounts `--bind-fd` recursively and by the path of the fd
   (`realpath` of `/proc/self/fd/N` in flatnix-spawn's namespace). The
   sub-instance would get the host's subtree and not the caller's. `D` is
   refused in these cases:
   * (a) The caller's record has a `hidden` entry strictly below it. For
     read-write, any entry below it that is not `rw` counts.
   * (b) Any mount point of the caller's mount namespace lies strictly
     below it. This comes from `/proc/<child-pid>/mountinfo`, read during
     identification before the final pidfd check.

Rule 6 (b) also catches what the record cannot: Flatpak-style hides of
paths a grant reaches, read-only sub-grants, and any other bind. It is
stricter than needed. A host mount below an exported directory refuses that
directory too, so expose the directories below it instead. Without rule 6,
a caller with `xdg-data` could expose `~/.local/share` and have its
sub-sandbox write the runtime override directory. Any `--nofilesystem` path
below a grant would be readable (`vm-spawn`, "exposes show the caller's
view").

Accepted exposes are mounted by object (`--ro-bind-fd`/`--bind-fd` of the
verified fd) at `D`, after the tmpfs `$HOME`. The sub-instance sees them where
the caller does. An expose that a later one covers, such as the first of two
for the same directory, is not mounted. If one expose is inside another, the
launcher also checks that each mount is in its place before the command runs
([architecture.md §6.3](architecture.md#63-bwrap-argv-canonical-order)). This
also applies to a relaunch. flatpak-portal's own check (same inode at the
readlink path from the host) only ignores failures. flatnix's checks fail the
request.

**`usr-fd` and `app-fd`** go through checks 1-3, 5 and 6, with "directory"
required. They are mounted read-only.

### 5.8 Process and pid namespaces

* Without `EXPOSE_PIDS` or `SHARE_PIDS` the sub-instance gets a new user
  and pid namespace as in a normal launch
  (`--unshare-user --disable-userns --unshare-pid`).
* `EXPOSE_PIDS` (zypak) uses `--userns <fd of /proc/<child-pid>/root/run/.userns>`,
  `--userns2 <fd of /proc/<child-pid>/ns/user>`,
  `--pidns <fd of /proc/<child-pid>/ns/pid>`, `--assert-userns-disabled`,
  `--unshare-pid`. This is a port of `flatpak-run.c:3879-3906`. The
  sub-sandbox's pid namespace is a child of the caller's. The caller sees
  its pids, and the sub-sandbox cannot see the caller's. The fds are opened
  from the pidfd-verified child pid. This works only with an unprivileged
  bwrap, and flatnix refuses a setuid bwrap anyway. The sub-sandbox's pid 1 is
  a child of the caller's pid 1, so `bwrap` does not hear of its end and would
  wait for ever if the start fails or that pid 1 is killed. [+] The launcher sees
  that end through the `--sync-fd` pipe, which it shares with the D-Bus proxy
  and the compositor. It then ends `bwrap` and exits with 1.
* `SHARE_PIDS` (pressure-vessel) is the same without `--unshare-pid`.
* Sub-instances always get `--die-with-parent`, unlike a normal launch
  (architecture.md §6.12). The portal tracks the launcher's pid, and
  Chromium kills children with `SpawnSignal(SIGKILL)`, which the launcher
  cannot forward. With `--die-with-parent` the kernel kills the payload
  when the launcher dies. That ends the whole sub-sandbox only if it has a pid
  namespace apart from the caller's. With `EXPOSE_PIDS` its pid 1 is a child of
  the caller's, so it runs until it exits or the caller ends. With `SHARE_PIDS`
  the payload is killed, but processes that it has started can go on until the
  caller ends. [+] If only `bwrap` is killed, the launcher ends what is left
  of the sub-sandbox's process group. With `EXPOSE_PIDS` it leaves a signal
  that asks for the end to the payload, such as the SIGTERM of a `kill 0`.
* The launcher keeps the supervision of architecture.md §6.12. bwrap runs
  in its own process group (flatpak-portal already made the launcher a
  session leader), signals are forwarded, and the exit status is passed
  through. `SpawnSignal` with `to_process_group` hits the launcher's
  group, which forwards it. `WATCH_BUS` makes the portal send SIGINT when
  the caller disconnects, which is forwarded likewise.
* Sub-instances always get their own systemd scope
  `app-flatnix-<appId>-<id>.scope`, unlike the `.service` skip of
  architecture.md §6.10. The launcher is not the portal service's main
  process. Without a scope every sub-sandbox would run in the portal's
  cgroup.

**Callers whose profile allows user namespaces** (`options.userNamespaces`,
`cli.userNamespaces`). `EXPOSE_PIDS` and `SHARE_PIDS` are refused before
anything is set up (exit 125, the error names `allowUserNamespaces`). The
sub-instance would enter the caller's user namespace. User namespaces are
not disabled there, so `--assert-userns-disabled` could not hold. This
refusal is flatnix's own, because `allowUserNamespaces` has no Flatpak
equivalent. For the same reason the builder refuses `allowUserNamespaces`
together with `chromiumSandbox = "zypak"`. Requests without these flags are
unaffected. They get a new user namespace with `--disable-userns`, and the
sub-sandbox filter has neither the `userns` nor the `nsnomount` flag.

### 5.9 Start notification and exit

With `--instance-id-fd=N`, the launcher writes the decimal instance ID to
fd N and closes it (a port of `finalize_instance_dir`). It does so after
bwrap has written `bwrapinfo.json` and the launcher has written the `pid`
file. The portal then reads `.flatpak/<id>/bwrapinfo.json` and computes the
relative pid from `NSpid` itself. `SpawnExited` carries the launcher's wait
status, which is the payload's (architecture.md §6.12).

### 5.10 Limits

At most `security.flatnix.spawn.maxInstances` (default 256) sub-instances
can be alive per top-level instance (`root` in the record), counted from
the records. The request fails beyond that. Counting and writing the new
sub-instance's record are one step under an exclusive `flock` on
`$XDG_RUNTIME_DIR/.flatnix/instances/.lock`. The lock is held while the
sub-instance is prepared and released before its supervisor runs, so
back-to-back requests cannot all see the old count.

Per request, the limits of §4.2, §5.6 and §5.7 apply. The launcher's
per-request work is bounded. It does no unbounded directory walks on
caller-supplied paths, and expose checks are `openat2` calls. Every
sub-instance is accounted in its own scope.

### 5.11 Performance

Each Chromium child process is one sub-instance. It has one bwrap with the
caller's store closure and no proxy. That is a few hundred to two thousand
binds, about 50 µs each (architecture.md §8.5). The sub-sandbox takes the
host closures from the launcher's cache (§3.2), so they are not computed
again per child. Flathub's zypak pays a comparable `flatpak run` per child.

### 5.12 Relaunch deviations from Flatpak: loader cache and display (trade-offs)

flatnix departs from `flatpak run` in two ways for relaunches (no
`SANDBOX`). Both were found with Steam (pins: flatpak `7f83d9ed`,
steam-runtime-tools `3d111813`). Neither is per app. The first depends on
what the caller's `/usr` tree looks like, the second on two environment
variables the caller passes. Sandbox-mode sub-sandboxes are not affected.

#### A. A private loader-cache directory for a custom `/usr`

**What.** For a relaunch with `usr-fd`, flatnix-spawn checks whether the
tree's `etc/ld.so.cache` or `etc/ld.so.conf` is a symlink to an absolute
path strictly below a subdirectory `D` of `/run/user/<uid>`. Path
components must not be empty, `.`, `..` or hidden, which also keeps out
`.flatpak`, `.flatnix` and `.dbus-proxy`. If so, flatnix-spawn copies the
caller's `D` as the caller sees it at that moment. The copy goes into the
new instance's private directory
(`$XDG_RUNTIME_DIR/.flatpak/<id>-private/ldso-<n>`, removed with the
instance) and is bound read-write at `/run/user/<uid>/D`.

* `D` is looked up in the caller's root with `RESOLVE_IN_ROOT`, without
  following links. The copy holds its symlinks and regular files, at most
  64 entries and 16 MiB.
* A missing `D` changes nothing.
* The copy is taken again, at most 3 times, when an entry vanishes or
  changes type during the copy. The same happens when an entry the tree's
  links name is missing from it, following links between entries of `D`
  such as `ld.so.cache` to `runtime-ld.so.cache`. The cause is another
  pressure-vessel that resets the shared `D` for its own container at the
  same moment (`pv_runtime_symlinkat`: `rm -rf`, then `symlinkat`).
  Flatpak's shared directory suffers from this too. After the third try the
  last copy is used, with a warning.

The relaunch sees what the caller prepared for it, and its pv-adverb writes
its own cache there. Later containers, the caller or other instances cannot
replace it.

The bind is used only when bwrap is bubblewrap 0.12 or later and not setuid
(`bwrap --version`, run once per such relaunch). Otherwise flatnix-run
warns ("bubblewrap 0.12 or later is needed to make it private") and the
relaunch shares `D` with its caller. Then only the first game of a Steam
session starts.

**Why.** Since the steamrt3c client container (srt
`bin/client-container.md`), Steam runs its client in a pressure-vessel
container and every game in another one. Both are relaunches of Steam's
sandbox. `srt-client-container` runs outside the container and starts the
client's `pressure-vessel-wrap` and the `steam-runtime-launcher-service`
(`LaunchAlongsideSteam.Instance<pid>`). The launcher service runs each
game's `pressure-vessel-wrap` (scout-on-soldier, soldier, sniper). All of
them run in Steam's sandbox (`bin/client-container.c`
`launcher_service_manager_start`).

In Flatpak mode pressure-vessel keeps a container's loader cache at one
fixed path, `$XDG_RUNTIME_DIR/pressure-vessel/ldso`
(`pressure-vessel/runtime.c` `pv_runtime_adverb_regenerate_ld_so_cache`,
`bind_runtime_ld_so`):

* The runtime copy's `etc/ld.so.cache` is a symlink to
  `.../ldso/ld.so.cache`.
* Before each container, `bind_runtime_ld_so` replaces `ld.so.cache` and
  `runtime-ld.so.cache` there with links to the new runtime's cache
  (`pv_runtime_symlinkat`: `rm -rf`, then `symlinkat`).
* The container's `pv-adverb --regenerate-ld.so-cache` renames a new cache
  over `ld.so.cache` (`pressure-vessel/adverb.c` `regenerate_ld_so_cache`).

pressure-vessel assumes the runtime directory is shared between its own
sandbox and the sub-sandbox ("we can assume it's shared between our
current sandbox and the game's subsandbox", `bind_runtime_ld_so`). In
Flatpak it is. Every instance that is not `--sandbox` gets the per-app
`xdg-run` directory at `/run/user/<uid>` (`common/flatpak-run.c`
`flatpak_instance_ensure_per_app_xdg_runtime_dir`, the `--bind` after
`if (!sandboxed)`). flatnix does the same (§5.3). So all containers of one
Steam session share one `ld.so.cache` file.

The first game's container replaces the client container's cache with the
game runtime's (soldier). The client then runs the next
`steam-runtime-launch-client` in the client container, with the client
runtime's binaries. It resolves its libraries through the soldier cache and
dies in the loader (`libffi.so.7: cannot open shared object file`). Only
the first game of a Steam session starts. Any other instance of Steam's
profile that runs pressure-vessel (a second `flatnix-run --profile`) fails
the same way.

Outside Flatpak, pressure-vessel uses a per-container tmpfs
(`/var/pressure-vessel/ldso`, runtime.c `MUTABLE_LDSO_DIR_NORMAL`). One
cache per container is its own model, and the shared path comes from the
Flatpak mode. According to the source, a Flathub Steam that uses the client
container hits the same path in Flatpak itself. This was not checked with a
real Flathub Steam.

**Risk.** There is none to confinement with bubblewrap 0.12 or later. The
relaunch sees less shared state. It gets a private copy of data the caller
could already write into the shared directory, mounted only into the
relaunch.

This is the only mount whose destination lies in a directory the caller can
write (the shared `xdg-run`). Every other runtime-directory item is mounted
under `/run/flatpak` and linked. flatnix-spawn looks `D` up in the caller's
view without following links, but bwrap looks the destination up again
later. In between, the caller can replace `D` or a parent with a symlink.
It can also have done so already in the shared directory while seeing its
own private copy as a relaunch.

* bubblewrap 0.12 and later resolve every destination inside the new root
  (`openat2` `RESOLVE_IN_ROOT`) and refuse to mount on a symlink ("Can't
  mount on symlink destination"). The worst a caller gets is a failed
  relaunch of its own, or the copy at another place inside the relaunch's
  own root.
* bubblewrap before 0.12 follows such a link from its setup root, where
  the host is at `/oldroot` (GHSA-pxhw-h44j-8pfx). The copy, whose entries
  the caller chose, would be mounted over a host path such as
  `/tmp/.X11-unix`. A later bind whose source is that host path (the X11
  socket, the document portal) would follow the caller's link. That is a
  sandbox escape.

So the launcher checks the version and refuses the bind on an older or
setuid bwrap. Setuid builds exist only before 0.12, and the modules refuse
a setuid bwrap anyway. nixpkgs 26.05 ships 0.12.0 and unstable ships
0.13.1. Only an end-of-life nixpkgs pin or a `bubblewrap` override is
older.

There is one compatibility risk. A program may rely on a relaunch and its
caller (or two relaunches) writing to each other through `D` after the
start. It no longer sees those writes in `D`. Only a directory that a
custom `/usr` names as its loader-cache location is affected. The rest of
the runtime directory (sockets, `pressure-vessel` files other than `ldso`,
Wayland, PulseAudio, D-Bus) stays shared.

**Default.** Always on. There is no option.

**Who is affected.** Relaunches with a `usr-fd` whose loader cache points
into the runtime directory, with bubblewrap 0.12 or later. In practice
these are pressure-vessel's containers (Steam with `apps.steam.spawn =
"all"`). Other apps and sandbox-mode sub-sandboxes see no change.

**How to decide.** There is nothing to decide. With bubblewrap older than
0.12 Steam keeps the bug and flatnix-run says so. To see whether the
private copy is in use, look for a bind at
`/run/user/<uid>/pressure-vessel/ldso` in the relaunch's
`/proc/<pid>/mountinfo`. With `FLATNIX_DEBUG=1` the launcher logs "private
loader-cache directory".

**Recommended.** Use bubblewrap 0.12 or later, the default of every
supported nixpkgs.

**Evidence.** `vm-fhs-libs`, "two runtimes, one ld.so cache path":

* A long-running relaunch (runtime a, the client container) regenerates
  its `ld.so.conf` and cache with ldconfig, as pv-adverb does.
* The caller resets the directory, as `bind_runtime_ld_so` does before
  each game.
* Game 1 (runtime b) does the same and keeps running while game 2
  (runtime a) starts and regenerates.
* Later programs in the client and in game 1 must still `dlopen` and
  `dlmopen` their runtime's library through their own cache. They use the
  FHS root's Nix glibc loader, as pressure-vessel does.
* The caller's shared directory must still hold only the links.

The test fails without the private copy. The unit tests are
`relaunch::tests::loader_cache_dirs_in_the_runtime_dir` (path rules, copy,
links not followed, missing directory, a copy lacking a named entry taken
again, a vanished entry) and `bwrap_version_gate`. The bubblewrap behaviour
is in bubblewrap NEWS 0.12.0 (GHSA-pxhw-h44j-8pfx) and `bubblewrap.c`
0.13.1 ("Can't mount on symlink destination").

#### B. The caller's `DISPLAY` and `WAYLAND_DISPLAY` win in a relaunch

**What.** After the socket set-up, a relaunch takes two variables from the
caller:

* `WAYLAND_DISPLAY`, when Wayland is granted to it. Flatpak does the same.
  It keeps the value even when the session has no Wayland socket (an X11
  session) and unsets it without the grant. The only difference is that
  flatnix takes only a plain name in the runtime directory, no path or
  hidden name.
* `DISPLAY`, when X11 is granted to it and the value parses. This is a
  departure. Flatpak keeps it only when the session's display has no socket
  file.

A variable the caller also lists in `--unset-env` is not taken.
`XAUTHORITY` stays flatnix's filtered file with only the session display's
cookie. A nested Xwayland such as gamescope's needs none. `WAYLAND_SOCKET`
is never taken. No mount, socket or namespace is added.

The caller's variables cannot change the fixed variables (§13.2,
"Environment"). Those keep the value they had before the caller's variables
were applied: the host allowlist and the profile's `[Environment]`, as in a
fresh launch. Only the step above replaces `DISPLAY` and `WAYLAND_DISPLAY`.
The earlier values are kept and not removed because of `WAYLAND_DISPLAY`.
The Wayland set-up, like Flatpak's, leaves a usual name (`wayland-1`) to
the inherited value. Without it a relaunch would have the Wayland socket
but no variable naming it.

**Why.** A launch option `gamescope -W 2560 -H 1440 -f -- %command%` runs
gamescope in Steam's sandbox. gamescope starts its own Xwayland on `:1`
(the session's is `:0`) and listens on its own Wayland socket in
`$XDG_RUNTIME_DIR`. It gives its child `DISPLAY=:1` and
`WAYLAND_DISPLAY=gamescope-0`. `%command%` is pressure-vessel, whose
`steam-runtime-launch-client --pass-env-matching=*` sends its whole
environment with the relaunch request (`pressure-vessel/wrap-flatpak.c`
`get_subsandbox_adverb`). It leaves `DISPLAY` to "inherit from the
sub-sandbox environment" (`wrap.c`, `_srt_env_overlay_inherit`). If
flatnix set the session's `DISPLAY` and `WAYLAND_DISPLAY` after the
caller's, the game would open on the session's X server. gamescope would
stay empty (no fullscreen, no cursor grab).

What Flatpak does for a relaunch (`flatpak run`):

* The portal puts the caller's variables into `--env-fd`
  (`portal/flatpak-portal.c` `handle_spawn`, "Let the environment
  variables given by the caller override the ones from extra_args").
* `flatpak run` applies them to the payload environment
  (`flatpak_run_apply_env_vars`, `common/flatpak-run.c` 3592). It then sets
  up the sockets from its own environment (the instance's `run-environ`).
* `flatpak_run_add_x11_args` (`common/flatpak-run-x11.c` 262-270)
  overwrites `DISPLAY` with the session's when the session's socket file
  exists (a local X server). Otherwise the caller's value stays.
* `flatpak_run_add_wayland_args` (`common/flatpak-run-wayland.c` 314-320)
  replaces `WAYLAND_DISPLAY` only when the session's name is unusual. So
  the caller's `gamescope-0` stays, and its socket is in the shared per-app
  runtime directory.

So Flatpak keeps the caller's Wayland display. With a local session X
server it does not keep the caller's X display. Whether a Flathub Steam
runs an X11 game inside a nested gamescope therefore depends on the game
using Wayland. This was not checked with a real Flathub Steam.

**Risk.** The variables only choose which server the payload tries. What
it can reach is unchanged and equals the caller's:

* A caller-supplied `DISPLAY` reaches no X server unless the relaunch's
  profile (which is the caller's own) has X11. Without the X11 grant the
  value is dropped, and the relaunch's `/tmp/.X11-unix` is flatnix's tmpfs
  with at most the session's socket.
* An X server's abstract socket `@/tmp/.X11-unix/X<n>` is reachable only
  with `shared=network` (the host's network namespace, as for the caller).
  Landlock's abstract-socket scope must also not apply. The scope is
  decided as for a fresh launch from the session's `DISPLAY`
  (wayland-only.md §3.3). The caller's value is never used, so a caller
  cannot lift it. When it applies, the caller's nested X server (created in
  the caller's Landlock domain) is refused (`EPERM`). So is any other host
  X server.
* A caller-supplied `WAYLAND_DISPLAY` names a socket in the per-app runtime
  directory that the caller and any instance of the app already share.
  Hidden names (`.flatpak`, `.flatnix` and others) and paths are refused,
  so it cannot name the raw host compositor socket, which no instance sees.
  The relaunch's own `wayland-0` stays its own security-context socket.

So a relaunch connects to the caller's nested server only where the caller
itself can. It never reaches a display the caller cannot.

**Default.** Always on for relaunches. There is no option.

**Who is affected.** Only callers that pass a `DISPLAY` or
`WAYLAND_DISPLAY` different from the session's, such as pressure-vessel
under gamescope or another nested compositor. `flatpak-spawn` without
`--sandbox` passes no environment unless asked (`--env=`), so its
relaunches keep the session's display.

**How to decide.** A nested X server inside the app's sandbox (gamescope's
Xwayland) reaches a relaunch only through its abstract socket. So it needs
`shared=network` (Flathub's Steam has it) and no Landlock abstract-socket
scope. Steam with `apps.steam.x11 = "flatpak"` and a local session
`DISPLAY` gets the signal scope only. Without the network the relaunch gets
`DISPLAY=:1` but cannot connect.

**Recommended.** There is nothing to configure. If the relaunch cannot
reach the nested X server, use the nested Wayland socket, or run gamescope
outside Steam (as a wrapper around Steam itself).

**Evidence.** `vm-steam-fhs`, "relaunch under a nested display server".
Steam's sandbox runs fake servers: an abstract and a path X socket on
`:43`, and a Wayland socket `vmtest-nested-0` in the runtime directory. The
host runs a fake X server on `:42` as the session's.

* A relaunch whose caller passes `DISPLAY=:43`,
  `WAYLAND_DISPLAY=vmtest-nested-0`, a foreign `XAUTHORITY` and
  `WAYLAND_SOCKET` reaches both nested servers. It keeps flatnix's
  `XAUTHORITY`.
* A relaunch without them reaches `:42` and has the session's
  `WAYLAND_DISPLAY`.

Without this rule the test fails, because the relaunch gets `:42` and no
`WAYLAND_DISPLAY` at all. The unit test
`relaunch::tests::caller_display_wins_only_for_granted_sockets` covers:

* There is no `DISPLAY` without the X11 grant.
* Without the Wayland grant the session's value stays.
* With Wayland granted and no session socket, the caller's value is taken.
* A variable the caller unsets is not taken, and unusable values are
  ignored.

## 6. zypak: Chromium and Electron keep their own sandbox

### 6.1 Package

`packages.<system>.zypak` (`zypak/package.nix` in the flake) is upstream
zypak at a pinned release. It is built with its Makefile against `dbus` and
`libsystemd` (C++20). The `nickle` submodule is fetched separately. The
package contains:

* `bin/zypak-helper`, `bin/zypak-sandbox` and `lib/libzypak-preload-*.so`.
* `bin/zypak-wrapper`, with its `#!/usr/bin/bash` patched to the store
  bash.
* flatnix's entry into zypak (§6.2, `zypak/flatnix-zypak-exec.c`,
  GPL-3.0-or-later): `bin/flatnix-zypak-launch` and
  `lib/libflatnix-zypak-exec.so`.

Two patches (§13.1) make zypak work with binaries built against glibc ≥
2.33 and with nixpkgs' Electron.

zypak's licence is BSD-3-Clause, which is permissive and compatible with
GPL-3.0-or-later. flatnix copies no zypak code into its own sources, and
offers any patch it carries upstream under zypak's licence. No zypak patch
is needed for the bus name (D1).

### 6.2 Launch

For a group whose policy is `zypak` (§6.4) the builder does the following.

* It adds `zypak` to the group's closure (`exportReferencesGraph`).
* It writes the profile field
  `command.wrapper = ["<zypak>/bin/flatnix-zypak-launch"]` and does not use
  `zypak-wrapper` (see below and §13.1). The launcher puts it in front of
  the command when the resolved command is one of the group's `binaries`
  (the same rule as `extraArgs`, profile-schema.md §2).
* It sets `ZYPAK_SANDBOX_FILENAME` to name the package's setuid helper. The
  builder writes the file name of the helper it found into the profile,
  unless it is zypak's default `chrome-sandbox`. The helper is recognised
  by its signature, whatever its name (§6.5). Without one, the hook takes
  it from `CHROME_DEVEL_SANDBOX`, which nixpkgs' wrappers set. zypak's
  preload then reports that helper as setuid root and redirects its exec to
  `zypak-sandbox`, which turns each child launch into a `Spawn`.
* It does not add `ELECTRON_DISABLE_SANDBOX` or `--no-sandbox`. The layers
  `nix-electron:*` and `nix-chromium:*` are replaced by `nix-zypak:<why>`.
* It sets `options.spawn = "sandbox"` (or keeps an explicit `"all"`), and
  leaves `ZYPAK_SPAWN_LATEST_ON_REEXEC` unset.

`flatnix-zypak-launch` runs the command with flatnix's exec hook in
`LD_PRELOAD`. When the wrapper script finally execs the Chromium binary,
the hook turns that into `zypak-helper host - <binary> <args>` (with
`ZYPAK_BIN` and `ZYPAK_LIB`). That sets `LD_PRELOAD` to zypak's host
libraries and execs the binary.

zypak documents that it must be called on the ELF binary, while nixpkgs
starts Chromium and Electron through shell wrappers. Calling it on the
wrapper cannot work. zypak's host preload unsets `LD_PRELOAD` when the
wrapper shell starts, and element-desktop's wrapper overwrites `LD_PRELOAD`
itself. So flatnix hooks the wrapper's final `exec` and parses no wrapper
scripts at build time (§13.1).

### 6.3 What it looks like inside

The browser or Electron main process runs in the normal flatnix sandbox
(seccomp: Flatpak's filter only). Every renderer, utility and GPU process
runs in a sub-sandbox (§5.2) with:

* its own pid namespace (a child of the browser's)
* its own network namespace (`NO_NETWORK`, only `lo`)
* no `$HOME` content, no `~/.var/app`, no D-Bus, no display socket
* `/dev/dri` only for the GPU process
* Chromium's own seccomp-bpf policy stacked on Flatpak's filter
  (`Seccomp_filters: 2` in `/proc/<pid>/status`)

Chromium believes it uses the setuid sandbox with pid and network
namespaces (`SBX_CHROME_API_PRV`, `SBX_PID_NS`, `SBX_NET_NS`). The
sub-sandbox's own mount namespace replaces the chroot, and zypak's stub
chroot helper stands in for it. `chrome://sandbox` shows Layer 1 "SUID
Sandbox: Yes", PID and network namespaces Yes, Layer 2 "Seccomp-BPF
sandbox: Yes" (with TSYNC), and "You are adequately sandboxed."
(`vm-zypak`, §13.1).

### 6.4 Policy and option

```nix
security.flatnix.chromiumSandbox = {
  browsers = "zypak" | "disabled" | "unsandboxed-app";
  electron = "zypak" | "disabled" | "unsandboxed-app";
};
security.flatnix.apps.<name>.chromiumSandbox = null | "zypak" | "disabled" | "unsandboxed-app";
```

| value | meaning |
|---|---|
| `zypak` | the flatnix sandbox plus Chromium's sandbox, through zypak and Spawn. It requires `spawn.available`. Otherwise evaluation fails, for example with `services.flatpak.enable` and no `interceptFlatpakPortal`. flatnix never silently downgrades it |
| `disabled` | the flatnix sandbox, with Chromium's sandbox switched off (`ELECTRON_DISABLE_SANDBOX=1` / `--no-sandbox`) |
| `unsandboxed-app` | the package is not wrapped (build-time passthrough, reason `chromium-own-sandbox`), so Chromium's namespace sandbox works on the host. The report marks it `CHECK` |

Defaults in the modules (`modules/wrap.nix`):

| `spawn.available` | `browsers` | `electron` |
|---|---|---|
| `true` | `zypak` | `zypak` |
| `false` | `unsandboxed-app` | `disabled` |

The defaults follow `spawn.available`, not `spawn.enable` (§2.4). With
`services.flatpak.enable` and no `interceptFlatpakPortal`, Spawn is off.
Browsers are then left unwrapped and Electron apps run with Chromium's
sandbox off, without an error. The Spawn-off warning has a bullet for each
kind left automatic. The report's `CHECK` lines say that zypak needs Spawn
and what Spawn is (`spawn.status`).

Standalone Home Manager cannot see a host Flatpak at evaluation time.
`spawn.available` stays `true` there, so apps are built in zypak mode. If
activation then finds a host portal, they stay wrapped and cannot start
their sandboxed child processes. Nothing is unwrapped automatically. The
activation warning suggests `browsers = "disabled"` and
`electron = "disabled"`, which keep them wrapped. It names
`unsandboxed-app` only as the alternative that unwraps browsers on a
signal the package controls. `spawn.enable = false` makes
`spawn.available` false, so browsers left automatic then become
`unsandboxed-app` (§2.4).

Library users (`flatnix.lib.wrapPackage`) get `unsandboxed-app` and
`disabled` unless they pass `chromiumSandbox` or `chromiumSandboxDefaults`.

Firefox and other Gecko apps (§6.5) are not affected. They stay wrapped.
Firefox keeps its seccomp-bpf layer and file broker inside flatnix. It
loses its chroot and namespaces, as on Flathub, unless you set the opt-in
`apps.<name>.allowUserNamespaces` (see
[Firefox-based browsers](apps.md#firefox-based-browsers)). The report gets
a `NOTE` for Gecko groups saying so. The engine detection only words that
`NOTE`. It never turns the option on.

### 6.5 Detection (build time, per group)

flatnix uses no package, program, helper or app names. It recognises the
engine by names its own code reads (`lib/mkprofile/flatnix_mkprofile/engine.py`),
found in the `.rodata` of the programs the group runs. The scanner is the
one that also finds desktop components (architecture.md 5.1.1). It reads:

* the group's executables and the `Exec` targets of its entries
* the programs their wrapper scripts and binary wrappers exec (a bounded
  chain)
* large programs in the group's own outputs, only when no Chromium host is
  found that way. They must be at least 16 MiB, and a program of that chain
  must name their file name after a `/`. Vendor builds start their binary
  from a script by a relative path: `"$HERE/brave"`, `"$VSCODE_PATH/codium"`

In FHS mode (§7) the package's launchers are bubblewrap scripts that never
run in the sandbox. The scanner reads the programs that each launcher's
runScript runs inside the FHS root instead. They are found as for the X11
detection ([wayland-only.md](wayland-only.md) §2.6). The packages those
programs are in count as the group's own outputs for the large-program
fallback. The reason is that `runScript = "/bin/<name>"` of a vendor build
is often a script of the vendor package. It starts its binary by a relative
path. A launcher whose runScript cannot be followed stays as it is and
gives no evidence. The bubblewrap script itself carries no signal
([security-tradeoffs.md
7.4](security-tradeoffs/07-fhs-mode-and-steam.md#74-fhs-packages-engine-and-desktop-component-detection-read-the-program-the-runscript-runs)).

These rules decide what counts:

* Shared libraries never count.
* A wrapper script execs a store path that it has in command position: at
  the start of a line or of a command, after `exec` and its options, quoted
  or not. A path it only names
  (`export PUPPETEER_EXECUTABLE_PATH=/nix/store/...`,
  `--browser /nix/store/...`) is not a program the group runs.
* A binary wrapper execs the first argument of the `makeCWrapper` command
  that makeBinaryWrapper embeds in it. Without that command, every store
  path that is a C string of its own counts (the `execv` target), but not
  the value in a `NAME=value` string. The values it passes to `setenv()`
  look the same and count as well.
* For the setuid helper, any program the chain names counts. nixpkgs'
  wrappers name it in `CHROME_DEVEL_SANDBOX`, and a wrong file name only
  makes Chromium stop.

The signals can be forged. architecture.md §1 says what that gives a
malicious package.

| signature | meaning |
|---|---|
| `CHROME_DEVEL_SANDBOX` and `SBX_CHROME_API_PRV` in a program | Chromium's setuid-sandbox host, the code zypak stands in for. The kind is `electron` if the program also reads `ELECTRON_DISABLE_SANDBOX`, else `chromium` (the `browsers` setting) |
| `SBX_CHROME_API_PRV` without `CHROME_DEVEL_SANDBOX` | the setuid helper itself. It is the first one the exec chain reaches (nixpkgs' wrappers name it in `CHROME_DEVEL_SANDBOX`), else one next to the host. Its file name selects `ZYPAK_SANDBOX_FILENAME` |
| `XRE_GetBootstrap` in a program | Gecko. Every Gecko program resolves this entry point in `libxul`, which it loads with `dlopen`. It gives a report `NOTE` only |

A Flathub `base` of `org.chromium.Chromium.BaseApp` or
`org.electronjs.Electron2.BaseApp` still decides the kind of a matched app
(layer reason `base`, otherwise `program`).

This was checked against the pinned nixpkgs. Programs are as installed.
Vendor builds come from their `.deb` or tarball, which nixpkgs only
repackages:

| package | detected | host program / helper |
|---|---|---|
| chromium 159, ungoogled-chromium 158 | chromium | `chromium-unwrapped/libexec/chromium/chromium` (exec chain) / `__chromium-suid-sandbox` |
| brave 1.100 | chromium | `opt/brave.com/brave/brave` (own outputs) / `chrome-sandbox` |
| google-chrome 159, microsoft-edge 158, vivaldi 8.3 (`.deb`) | chromium | `chrome`, `msedge`, `vivaldi-bin` / `chrome-sandbox`, `msedge-sandbox`, `vivaldi-sandbox` |
| electron 45, element-desktop, signal-desktop, obsidian, bitwarden-desktop | electron | `electron-unwrapped/libexec/electron/electron` (exec chain) / `chrome-sandbox` |
| vscodium 1.143, vscode 1.150 and slack 4.53 (the last two from vendor archives) | electron | `lib/vscode/codium` (own outputs), `code`, `slack` / `chrome-sandbox` |
| firefox 162, firefox-esr 153, librewolf, thunderbird, tor-browser, mullvad-browser | gecko | the Gecko program (`lib/firefox/firefox` and others) |
| Qt WebEngine (qtwebengine 6, angelfish, qutebrowser, calibre, anki, nextcloud-client) | no | host code in `libQt6WebEngineCore` only, no setuid helper |
| epiphany, webkitgtk, telegram-desktop, gnome-text-editor, gedit, nautilus, evince, gimp, inkscape, krita, blender, audacity, libreoffice, vlc, mpv, kate, dolphin, konsole, okular, keepassxc, alacritty, zed-editor, steam | no | |

Qt WebEngine apps do not count as Chromium apps here. Their host code is in
a library, which never counts. Qt WebEngine ships no setuid helper, so
zypak has nothing to replace. They keep whatever Qt WebEngine does without
user namespaces. The crashpad handlers carry no signature. CEF apps
(`libcef`, `ZYPAK_CEF_LIBRARY_PATH`) are out of scope until one is needed.

The manifest's group field `engine` gives the evidence (signature, exec
chain, helper). The other group fields are:

* `innerSandbox`: `"zypak"`, `"disabled"` or absent
* `chromiumKind`: `"chromium"`, `"electron"` or absent
* `gecko`: `true` or absent

The package-level field `chromiumSandbox` still lists the `chrome-sandbox`
files found (report `CHECK` when no group handles them).

## 7. FHS mode and Steam

### 7.1 Why the package's own launcher cannot run

`steam`, like every `buildFHSEnv` package, is a script that execs
bubblewrap with an FHS root. Inside flatnix, bwrap cannot create a user
namespace (`--disable-userns`, seccomp). Allowing it would let the app
rearrange its own mounts and replace `/.flatpak-info` in a new namespace,
which is why Flatpak disables it. So flatnix builds the FHS root in its
own, single bwrap and never runs the package's script.

### 7.2 Detection and inputs (evaluation time, no IFD)

A package is an FHS package if it has `passthru.fhsenv` and `passthru.args`
(set by `build-fhsenv-bubblewrap/default.nix`), or `passthru.flatnixFhs`.
`mkWrapFn` passes this into the wrapper spec (`fhsInfo` in
`lib/wrapPackage.nix`):

```nix
fhsEnv = {
  disabled = false;
  rootfs = "${pkg.fhsenv}";                   # the FHS tree (usr, lib*, bin, sbin, etc, ...)
  init = "<init script>";                     # §7.3
  launchers = "<launcher scripts>";           # one per program, with its runScript
  multiArch = pkg.fhsenv.isMultiBuild or false;
  extraBwrapArgs = pkg.args.extraBwrapArgs or [ ];       # never applied; reported (§7.4)
  extraPreBwrapCmds = pkg.args.extraPreBwrapCmds or "";  # never run; reported
  triplet = "x86_64-linux-gnu";               # of the host platform
};
```

When `fhs.x11` is not `"policy"`, the spec also has `x11`. With
`fhs.enable = false` it is `{ disabled = true; }`.

`mkWrapFn` also adds `rootfs`, `init` and `launchers` to
`exportReferencesGraph`. The group's closure is that of these three and the
usual tools. The package's own bwrap script and `bubblewrap` are
not in it. The wrapper's `bin/<name>` runs
`flatnix-run --profile P -- <init> "$@"`.

### 7.3 The root (replaces nixpkgs' `bwrapCmd`)

The profile section is `fhs` (interfaces.md §6.3). The launcher emits the
following in place of step A's `/bin/sh` and `/usr/bin/env` shims
(architecture.md §6.3):

| nixpkgs FHS bwrap | flatnix FHS mode |
|---|---|
| `--bind /nix /nix` | only the closure (I5 unchanged) |
| each top-level entry of `rootfs` except `etc`: `--ro-bind` or `--symlink` | same |
| `rootfs/etc/*` except `fonts`, `ssl`: `--ro-bind`/`--symlink` into `/etc` | same, except the names flatnix synthesises (`RESERVED_ETC` in `launcher/src/run/fhs.rs`: `passwd`, `group`, `nsswitch.conf`, `machine-id`, `hosts`, `resolv.conf`, `host.conf`, `gai.conf`, `localtime`, `timezone`, `zoneinfo`, `os-release`, `fonts`, `ssl`, `pki`, `pkcs11`, `ca-certificates`, `asound.conf`, `alsa`, `ld.so.conf`, `ld.so.cache`), which keep flatnix's content |
| host `/etc` at `/.host-etc` and links for `static`, `nix`, `shadow`, `sudoers`, `pam.d`, `profiles` and others | dropped. There is no host `/etc` beyond flatnix's synthesised set (§6.3 B, I5) |
| every other host top-level directory `--bind` (`/home`, `/mnt` and others) | dropped. The profile's filesystems decide |
| `--dev-bind /dev /dev`, `--proc /proc` | flatnix's `/dev` per `devices`, its `/proc` |
| `--tmpfs /etc` (writable) and `container-init` writing `/etc/ld.so.conf` and running `ldconfig` | `/etc/ld.so.conf` comes by `--ro-bind-data` (container-init's list, which includes `/run/opengl-driver{,-32}/lib`). `--tmpfs /run/flatnix/fhs` is writable and stays so after `--remount-ro /`. `/etc/ld.so.cache` → `/run/flatnix/fhs/ld.so.cache` |
| `--tmpfs <glibc>/etc`, links `ld.so.conf`/`ld.so.cache` → `/etc/...`, `--ro-bind <glibc>/etc/rpc`, `--remount-ro <glibc>/etc` (64- and 32-bit glibc) | same, for every `glibc-<ver>` store path in the closure that has `etc/rpc` (the builder lists them in `fhs.glibcEtc`). These are the only mounts onto store subpaths, read-only after setup. The VM invariant checker has an exception for them |
| `--symlink <realInit> /init`, then `container-init` → `/init` → `source /etc/profile; exec runScript` | init script in the wrapper output: `<glibc ldconfig> -f /etc/ld.so.conf -C /run/flatnix/fhs/ld.so.cache 2>/dev/null; . /etc/profile; exec <runScript> "$@"` (the 32-bit `ldconfig` when `multiArch`, as nixpkgs does). nixpkgs uses a static `container-init` because `LD_PRELOAD` could break the first dynamic exec. flatnix needs no static helper, because the environment is allowlisted |
| `--tmpfs /tmp` (privateTmp) | flatnix's per-app `/tmp` (Flatpak semantics) |
| `--chdir "$(pwd)"`, `--die-with-parent`, `unshare*` options | ignored. flatnix's namespaces and cwd rules apply |
| the bubblewrap script itself, at its store path | not in the closure. Each `fhs.launcherInits` path is a `--symlink` to its launcher's init, so a wrapper that execs the launcher by its path (`wrapProgram`'s `bin/.<name>-wrapped`) runs the init |
| X11 socket and Xauthority guessing | flatnix's X11 handling (§6.9) |

`PATH`, `XDG_DATA_DIRS` and similar variables come from the root's
`/etc/profile`, sourced by the init script. flatnix's §6.6 defaults for
them are not set in FHS mode. The read-only root, `$HOME` handling, the
instance, the proxy, Wayland and seccomp are unchanged.

### 7.4 `extraBwrapArgs`, `extraPreBwrapCmds`

flatnix never applies these. They are Nix-configuration strings, but they
were written for a sandbox that binds the whole host. A package does not
pick its own sandbox grants.

* Every `extraBwrapArgs` entry is dropped, whatever it is. Which options a
  package sets is package knowledge, so flatnix keeps no list of known or
  harmless ones.
* `extraPreBwrapCmds` is never run, because it is host commands outside the
  sandbox.

Both are listed in the manifest (`fhs.dropped`), and the report marks the
group `CHECK`. Use `apps.<name>.extraBinds` or `apps.<name>.permissions`
for what the app needs (architecture.md §6.11). Steam sets two options, for
example. flatnix does not need `--bind /etc/zoneinfo /usr/share/zoneinfo`,
because it already binds the time zone database. `--bind-try /tmp/dumps
/tmp/dumps` has no effect, because host `/tmp` is not shared.

### 7.5 Steam's permissions

The app ID is `com.valvesoftware.Steam` (alias `steam`, corroborated by the
Flathub database's `command` `steam`). Flathub's entry goes through the
usual layers:

| Flathub | flatnix |
|---|---|
| `shared=ipc;network`, `sockets=x11;wayland;pulseaudio` | as is with `apps.steam.x11 = "flatpak"`. Under the default X11 policy (`wayland-preferred`, wayland-only.md §2), `x11` becomes `fallback-x11`. On a Wayland session the X11-only Steam client then gets no `DISPLAY` and its start-up check stops (seen in `vm-steam-fhs`) |
| `devices=all` | `--dev-bind /dev /dev`. Controllers (`hidraw*`, `input/*`, `uinput`) need the udev rules of `hardware.steam-hardware.enable` on the host, as for any Steam |
| `features=bluetooth;devel;multiarch;per-app-dev-shm` | seccomp `devel-multiarch-bluetooth` (pre-generated), and a per-app `/dev/shm` (pressure-vessel wants it for the overlay) |
| `persistent=.` | `~/.var/app/com.valvesoftware.Steam` is the app's home. Steam's library starts there, as with Flathub's Steam |
| `filesystems=/mnt;/media;/run/media;/run/udev:ro;xdg-pictures:ro;xdg-music:ro;xdg-run/pipewire-0:ro;...` | as is (extra libraries on `/mnt`, `/media`, `/run/media`) |
| `[Environment]` values with `/app`, `/usr` (`PATH`, `PYTHONPATH`, `GST_PLUGIN_SYSTEM_PATH`, `XDG_*_DIRS`, `STEAM_EXTRA_COMPAT_TOOLS_PATHS`) | dropped by the layout filter. The FHS `/etc/profile` sets the real ones |
| `sessionBus` (`com.steampowered.*: own`, notifications, power, screensaver) and `systemBus` (UDisks2, UPower) | as is |
| extensions GL32, Compat.i386, codecs | host `/run/opengl-driver-32` and its closure, and the FHS root's 32-bit libraries. This needs `hardware.graphics.enable32Bit`. The module warns if a multiarch FHS app is wrapped without it |

The profile adds an `fhs` section for Steam. `spawn = "all"`
(pressure-vessel relaunches with `usr-fd`) comes from your
`apps.steam.spawn` (§5.1), and raw `x11` from your `apps.steam.x11`.
`nix-overrides.json` has no Steam entry.

A Flathub Steam installed next to it shares
`~/.var/app/com.valvesoftware.Steam`, because it has the same app ID
(architecture.md §7). A host Steam library in `~/.local/share/Steam` is not
visible. Move it, or grant its library folder with
`apps.steam.permissions = [ "--filesystem=~/.local/share/Steam/steamapps" ]`.
Only do that for a library that no unsandboxed Steam uses. The sandboxed
Steam installs games, Proton and the Steam Linux Runtime into it, and an
unsandboxed Steam would run them. A grant of all of `~/.local/share/Steam`
would also hand the sandbox the host's Steam client (security-tradeoffs.md
7.2). [Steam](apps.md#steam) in the app guide documents both.

### 7.6 Steam's helpers

* pressure-vessel (Steam Linux Runtime, needed by Proton ≥ 5.13 and native
  games that ask for it) uses Flatpak mode (§1.3). There is one relaunch
  Spawn per game with `usr-fd`, `EMPTY_APP` and `SHARE_PIDS` (§5.3). It
  cannot be tested offline, because Steam downloads the runtime (§10.4).
* The legacy scout runtime (`LD_LIBRARY_PATH` runtime, native games, older
  Proton) runs inside the Steam sandbox, without Spawn.
* steamwebhelper (Steam's CEF UI) is Chromium-based and downloaded by
  Steam. Its own sandbox cannot use user namespaces inside flatnix. flatnix
  adds no argument for it, such as `-no-cef-sandbox`. Flathub's Steam runs
  under the same constraints (no user namespaces, Flatpak's seccomp filter,
  `/.flatpak-info` present), so Valve's Flatpak code path is the one taken.
  No test covers it, because offline the client never gets that far
  (§13.2). zypak cannot be applied to a binary that Steam launches itself.
* Games and Proton run in the Steam sandbox (or a relaunch instance) with
  Steam's permissions, as on Flathub.

### 7.7 `steam-run` and other FHS launchers

`steam-run` has no desktop entry (passthrough `no-gui-entry`). Its job is
to run arbitrary host binaries, which a sandbox without home access cannot
do usefully. It stays in the built-in excludes. You can wrap it explicitly
(`extraPackagesToWrap` or `wrapPackage { force = true; ... }`). It then
runs in FHS mode with the strict profile plus what you grant (`vm-fhs-env`
does this, §10.4).

FHS mode is generic. An FHS GUI app that is not excluded runs in FHS mode.
`lutris`, `heroic`, `bottles` and `itch` stay excluded until each has a
profile check and a VM test. Their entries in `lib/data/excludes.json` say
so.

### 7.8 Steam and the built-in excludes

`steam` and `steam-fhsenv` are not in `lib/data/excludes.json`. They are
wrapped in FHS mode, covered by `vm-steam-fhs` and the relaunch tests
(§10.4).

Steam stays sandboxed whether Spawn is available or not. Nothing about its
wrapping reads `spawn.available`, and no per-app Spawn value is built in.
Its relaunches (`apps.steam.spawn = "all"`, which you set) need Spawn to be
available. With `services.flatpak.enable` and neither
`interceptFlatpakPortal` nor `spawn.enable` set, Spawn is off (§2.4). Steam
is still wrapped and starts in its sandbox, but its Spawn calls fail:

* pressure-vessel cannot start its containers. No game on the Steam Linux
  Runtime starts, which includes every Proton game.
* `steam-runtime-check-requirements` fails its Flatpak sub-sandbox check
  ("requires a working D-Bus session bus and flatpak-portal service").

`steam.sh` stops on that check's requirements-not-met status, so Steam is
expected to show that message and exit before the client starts. No VM
test covers this, because `vm-steam-fhs` runs with Spawn on. The report
marks Steam (`CHECK: Spawn access all but Spawn is off`), and the first
bullet of §2.4's warning covers it. To fix it, set
`security.flatnix.spawn.interceptFlatpakPortal = true`.

The same happens with Spawn on and no `apps.steam.spawn`. The default
access `none` refuses the check's Spawn call at the proxy (§5.1). The app
matrix showed that dialog on Steam's first start. The evaluation warning
about multi-arch FHS environments with access `none` (§5.1) names Steam
then. With `apps.steam.spawn = "all"` and Spawn on, the report shows the
`all` `NOTE` of §5.1.

## 8. Interfaces (summary, details in interfaces.md §6)

* Launcher crate: the binary `flatnix-spawn` and the library module `spawn`
  (request parser, identity checks, narrowing, expose checks). `run` has
  sub-instance construction, the FHS root, `command.wrapper`, instance
  records and `FLATNIX_INSTANCE_ID` in `run-environ`.
* Profile (schemaVersion 1, optional fields): `options.spawn`,
  `command.wrapper`, `fhs`.
* Manifest: `innerSandbox` per group, `fhs` (dropped arguments), reason
  `chromium-own-sandbox`.
* Module: `security.flatnix.spawn.{enable,interceptFlatpakPortal,defaultAccess,maxInstances,flatpakPortalPackage,realFlatpak}`,
  `security.flatnix.chromiumSandbox.{browsers,electron}`,
  `apps.<name>.{spawn,chromiumSandbox}`, `security.flatnix.fhs.enable`.
* Flake: `packages.<system>.zypak`, and the checks `spawn-units`,
  `vm-spawn`, `vm-zypak`, `vm-steam-fhs` and the others named in §10.

## 9. Threat model

### 9.1 Actors and boundaries

* The caller is a flatnix sandbox calling Spawn. It is untrusted, and so is
  any file it can write. Every byte of the D-Bus call is untrusted too:
  cwd, argv, fds, envs, flags, options, fd contents and the objects they
  reference.
* The sub-instance payload is untrusted. It may be a compromised renderer
  or a game.
* The trusted computing base on the host: flatpak-portal, `flatnix-spawn`,
  the launcher, bwrap, xdg-dbus-proxy, the Nix configuration,
  `run-environ`, instance directories and records. The launcher writes the
  records, and no sandbox can reach them.
* Out of scope (as in architecture.md §1): other host processes of the same
  user, and what a caller could already do with its own permissions.

### 9.2 Goals and invariants

| # | invariant |
|---|---|
| I9 | A sandbox-mode sub-instance is a subset of its caller's recorded permissions in every dimension (§5.4). A relaunch never exceeds a fresh launch of the caller's profile. |
| I10 | No host-side flatnix component runs a program the caller names. Host code runs only fixed store paths: the launcher's bwrap, the proxy, and (pass-through, non-flatnix callers only) the configured real `flatpak`. The caller's argv runs only inside a sub-instance. |
| I11 | Caller data never reaches a host process's environment, an option position of any command line, or a host path lookup that is not confined by `RESOLVE_IN_ROOT`/`RESOLVE_BENEATH` and `O_NOFOLLOW`. |
| I12 | Spawn fails closed. A failed check means no sub-instance and exit 125 (request) or 126 (setup). For `spawn = none` the D-Bus proxy refuses the call before that (§5.1). There is no fallback to broader permissions, to the real flatpak for a flatnix caller, or to unsandboxed execution. |
| I13 | Callers that are not flatnix instances are passed to the real flatpak with argv, envp and fds unchanged, or refused when none is configured. |
| I14 | A sub-instance never gets a D-Bus connection, a Wayland or X11 socket, a device or a filesystem that its caller does not have. It never gets the caller's identity files. The launcher writes its own `/.flatpak-info` (with `sandbox=true` in sandbox mode) like any other (I1-I3 hold for it). |

### 9.3 Attacks considered

| attack | prevented by |
|---|---|
| reach flatpak-portal's Spawn handler or `flatnix-spawn` from an app without Spawn access | The D-Bus proxy refuses `Spawn` and `SpawnSignal` for `spawn = none` (§5.1). A grant or app ID that would cover the portal's name is lowered or refused. `flatnix-spawn` checks the access again from the record. |
| impersonate another app's instance | The instance comes from the portal's proxy lookup (I2/I3). flatnix re-checks lock, info, record, pidfd and `/proc/<pid>/root/.flatpak-info` (§3.1). |
| make a real Flatpak call look like flatnix (or the reverse) | Both markers are required, info must carry `flatnix-version`, and a record must exist. Mismatches are refused, not passed through (§3.1, §4.1). |
| get more than the caller has via flags | The request is intersected with the record (§5.2), and the seccomp variant only narrows. Tests compare probes. |
| expose host objects via crafted fds or paths | The checks of §5.7: O_PATH, type, caller-root reachability with `openat2`, rw only where the most specific record entry is rw and the mount is writable, reserved destinations. |
| expose a directory to see the host's tree below it (hidden paths, `:ro` sub-grants, the override and Flatpak user directories) | §5.7 rule 6 allows no hidden or (rw) non-rw record entry and no caller mount below a directory. |
| race the instance limit with concurrent requests | Count and record are under one lock (§5.10). |
| shadow identity or runtime files in the sub-instance | There is a reserved destination list. `/.flatpak-info` and `/run/flatpak` come last from the launcher. |
| run code on the host via env (`LD_PRELOAD`, `GCONV_PATH` and others) | The env-fd is parsed as data, bwrap's envp is empty, and the launcher's env comes from the allowlist (CVE-2021-21261 lesson). |
| option injection via argv, command or cwd | The grammar is closed. Caller strings appear only as `--x=value` tokens from the portal and only after `--` in the memfd args. argv[0] must not start with `-` (CVE-2024-32462 lesson). |
| file-forwarding tricks (`@@`) | never enabled for sub-instances |
| escape the sub-sandbox's pid namespace or signal the caller | It has a child pid namespace, where the caller's pids are invisible, and a separate process group (CVE-2026-97029 lesson). |
| survive `SpawnSignal(SIGKILL)` | `--die-with-parent`. With `EXPOSE_PIDS` or `SHARE_PIDS` the end of the caller is the limit (§5.8). |
| exhaust host resources | per-request limits, per-app instance cap, a scope per sub-instance |
| abuse a nested user namespace to rewrite mounts | `--disable-userns` / `--assert-userns-disabled`. Flatpak's filter blocks the new mount API and `clone3` (CVE-2021-41133 lesson). |
| break real Flatpak apps | Pass-through is one `execv`. A recording stub checks that argv and environment arrive unchanged (`vm-spawn`), and fds too (`launcher/tests/spawn_cli.rs`). |

### 9.4 Flatpak Spawn CVEs and how flatnix avoids each

| CVE | upstream bug | flatnix |
|---|---|---|
| CVE-2021-21261 | flatpak-portal passed caller-chosen environment variables to the host-side `flatpak run`, for example `LD_PRELOAD`, leading to host code execution | Upstream portal ≥ 1.8.5/1.10.0 uses `--env-fd`. `flatnix-spawn` never puts caller data into any process environment. bwrap gets an empty envp. The modules assert a portal version with the fix. |
| CVE-2021-41133 | The seccomp filter allowed the new mount API (`fsopen`, `fsmount`, `move_mount`, `open_tree` and others) and `clone3`. A sandbox could replace or hide `/.flatpak-info` and be treated as a host process by portals. | Sub-instances use the same filters as the app, Flatpak's (byte-identical, checked in CI, narrowed variant only). They get `--disable-userns`/`--assert-userns-disabled`, and `/.flatpak-info` by `--ro-bind-data`. flatnix also checks the instance's `/.flatpak-info` through a pidfd. |
| CVE-2024-32462 | `flatpak run --command=<x>` with `x` starting with `--` was parsed by bwrap as an option (desktop entries, portals), leading to host code execution | The command and its arguments always follow `--` in the sealed `--args` memfd. Caller strings are never re-serialised into a command line. An argv[0] starting with `-` is refused. |
| CVE-2021-21381 | file forwarding (`@@`) in `flatpak run` could expose arbitrary files | Sub-instances never use `--file-forwarding`. |
| CVE-2024-42472 | `--persist` could follow a symlink out of the app directory | Sub-sandboxes have no persist. Relaunches use the existing hardened persist code. |
| CVE-2023-28100 | TIOCLINUX on a passed virtual console | Flatpak's filter (blocks TIOCSTI/TIOCLINUX) applies to every sub-instance. Passed ttys are the caller's own. |
| [CVE-2026-97029](https://github.com/flatpak/flatpak/security/advisories/GHSA-f3p8-vr7v-gxf2) | `kill(0, ...)` from a sandbox reached the launcher's process group | bwrap of every sub-instance runs in its own process group (architecture.md §6.12). |
| CVE-2026-133845 | flatpak-portal accepted one fd handle several times in a Spawn call (fd map, exposes, `usr-fd`). The extra targets inherited the portal's own fds, among them its session bus connection, and a payload could call `HostCommand` on it | flatnix relies on the portal here. flatnix-spawn passes every inheritable fd it gets to the payload and cannot tell a caller's fd from a leaked portal fd. The modules assert flatpak-portal ≥ 1.18.6 (1.19.x: ≥ 1.19.4) and refuse 1.16.x and older (`eval-spawn-portal-version`). |

## 10. Tests

All tests run in NixOS VMs (headless compositor inside the VM) or in the
build sandbox, never against a desktop session. Browsers and Steam come
from the binary cache. Steam's `steam-unwrapped` is an unpacked archive,
and the test enables `allowUnfreePredicate` for it.

### 10.1 Unit tests (`cargo test`, check `spawn-units`)

* Grammar (`spawn::request`): the argv that flatpak-portal 1.18 builds for
  zypak's and pressure-vessel's calls, and hostile tokens (unknown,
  duplicate, malformed), which fail. The fuzz target `spawn_request`
  (`launcher/fuzz`) covers the parser.
* Pass-through (`launcher/tests/spawn_cli.rs`): the decision for each
  combination of markers. A non-flatnix call reaches the real flatpak with
  argv, environment and fds unchanged. A call with only one marker, or
  naming an instance that does not exist, exits 125 without running
  anything.
* Narrowing (`spawn::policy`): a property test over 5000 random callers
  and requests. The result is a subset of the caller in every dimension,
  and its seccomp variant is no wider than the caller's.
* Covered places (`run::sub`): each path that a sub-sandbox binds, and each
  directory above it, is covered once with `extraBinds`. Exactly this part is
  gone from the sub-sandbox then. A new path is in the test by itself. Another
  test compares the order of the mounts with that of a launch.
* env-fd parser: limits, malformed entries, random input.
* Expose checks with a fake caller root: symlinks, `..`, sockets, FIFOs,
  reserved destinations, rw outside rw exports, directories with hidden
  entries or mounts below them, store paths.
* Record writer and reader: permissions, `O_NOFOLLOW`, stale record
  removal, the lock.
* FHS root (`run::fhs`): the argv for a small synthetic root and the
  `/etc` precedence. The builder's handling of `extraBwrapArgs` is tested
  in `lib-tests`.

### 10.2 `vm-spawn` (Spawn integration and hostile callers)

`vm-spawn` runs the real flatpak-portal in mode A (the default wiring).
`vm-spawn-intercept` runs the same checks in mode B
(`services.flatpak.enable` and `interceptFlatpakPortal`). Test apps have
`spawn = none` and `sandbox`. A Python Gio client (`tests/vm/spawnclient.py`)
issues raw `Spawn` calls with fd lists and options. The payload
(`tests/vm/spawnprobe.py`) reports what the sub-instance allows.

The give-way configuration (§2.4: a system Flatpak, no choice) wires
nothing, so it has no VM run of its own. `eval-spawn-modes` and
`spawn-report` check it on NixOS. `eval-home-manager-stub` and
`vm-home-manager-standalone` (activation with and without a host portal
service file) check it in standalone Home Manager (§12).

<!-- Test code cites these item numbers ("10.2 item 11"): do not renumber. -->

1. `spawn = none`: `Spawn` and `SpawnSignal` fail with the proxy's own
   `AccessDenied`. There is no pid, so flatpak-portal never started
   `flatnix-spawn`, and no sub-sandbox record appears. The portal's
   `version` property is readable, and the proxy lets
   `CreateUpdateMonitor` through to flatpak-portal. The same
   `SpawnSignal` from the `spawn = sandbox` app reaches flatpak-portal. A
   relaunch from the `sandbox` app exits 125 with an error naming
   `spawn = "all"`.
2. Sandbox mode: the sub-instance passes the common sandbox checks. It has
   `[Instance] sandbox=true` and its own instance, no network, an empty
   `$HOME`, no `~/.var/app`, no granted filesystem, no bus and no sockets
   unless asked. Its seccomp filter is narrower than the caller's (devel
   becomes base: `perf_event_open` and `personality(PER_LINUX32)` give
   EPERM). It has its own pid namespace.
3. Narrowing: with every sandbox flag, the sub-sandbox gets only what the
   caller has (Wayland, sound). D-Bus requests are refused.
4. Exposes: read-only and read-write fds work where the caller has them.
   A rw expose outside an rw grant, FIFOs and non-O_PATH fds are refused
   or dropped. These directories are refused read-only and read-write:
   * one with a `--nofilesystem` path or a `:ro` sub-grant below it
   * `~/.local/share` of a caller with `xdg-data` (the Flatpak user
     directory and the runtime override directory are hidden below it)

   A hostile payload neither reads the hidden file, writes the `:ro` one
   nor plants an override. A plain directory works read-write.
5. Environment: caller variables (`LD_PRELOAD`, `BASH_ENV`,
   `FLATNIX_INSTANCE_ID`, `XDG_RUNTIME_DIR`, `FLATPAK_ID`) reach only the
   payload, the fixed variables win, and nothing runs on the host.
6. argv and cwd: option-looking commands are refused, and payload
   arguments stay literal.
7. Identity: `flatnix-spawn`, driven directly from the host with a crafted
   envp, refuses a wrong `--parent-pid`, a forged instance ID and another
   app's ref. A sandbox that sets `FLATNIX_INSTANCE_ID` in its own
   environment changes nothing, because the portal uses `run-environ`.
8. Lifetime: `SpawnStarted`'s relative pid is the payload's pid in the
   caller's namespace. `SpawnSignal` with SIGTERM reaches the payload.
   SIGKILL leaves no process of the sub-instance. `WATCH_BUS` ends the
   sub-instance when the caller goes. `SpawnExited` carries the payload's
   status.
9. Limits, with `maxInstances = 3`: the next sub-instance exits 125. This
   is tested with a gap between requests and as a burst of 8 back-to-back
   requests, of which exactly 3 run. After the next launch's clean-up, no
   record or instance directory is left.
10. Relaunch: a `spawn = sandbox` caller asking for a relaunch gets 125,
    and the error says that relaunches need `spawn = "all"`. Relaunches
    with `usr-fd`, `app-fd`, `EMPTY_APP` and `SHARE_PIDS` are tested in
    `vm-steam-fhs` (§10.4).
11. Pass-through (both modes): a non-flatnix call reaches the real flatpak
    (a recording stub, `realFlatpak`) with argv and environment unchanged.
    Real Flathub apps cannot be installed offline, and no real Flatpak app
    of the developer's machine is used.
12. Invariant checker: `vm-spawn` does not run `check_bwrap_argv` (I3-I6)
    on sub-instance dry runs. `vm-steam-fhs` runs it on Steam's dry run,
    with the FHS `<glibc>/etc` tmpfs exception.

Further cases:

* Wiring: the portal unit of the mode is the one D-Bus activates, and it
  runs with `FLATPAK` set to the flatnix-spawn program. Mode A's program
  refuses non-flatnix callers. `run-environ` names the instance.
* A host process (no sandbox, no proxy) cannot use Spawn.
* Host escape: host binaries and store paths outside the closure do not
  run.
* A sub-sandbox's record has `spawn = none`.
* Covered places (§5.4): the caller's settings cover a file in `/etc` and two
  directories below `/sys`. Its sub-sandbox has none of them. A relaunch has
  what the binds show.

### 10.3 `vm-zypak`

The apps come from the binary cache:

* chromium, element-desktop and signal-desktop.
* element-desktop behind a `buildFHSEnv` launcher whose runScript is its
  path in the FHS root. It has no Flathub base app, so its kind comes from
  the program the runScript runs (§6.5).
* mqttx, an Electron AppImage in FHS mode, in zypak mode only.

They run in headless sway with software rendering, Spawn in mode A, and
`chromiumSandbox = { browsers = "zypak"; electron = "zypak"; }`. The test
checks:

* The profiles have the layer `nix-zypak:<why>`,
  `command.wrapper = flatnix-zypak-launch`, no `--no-sandbox`, no
  `ELECTRON_DISABLE_SANDBOX`, `options.spawn = sandbox` and zypak in the
  store closure. They have `ZYPAK_SANDBOX_FILENAME` where the helper's name
  is not zypak's default. The manifest's engine evidence agrees with the
  Flathub base.
* Each app's window is mapped in sway through its Wayland security context
  (`sandbox_app_id` is the app ID).
* The browser process has flatnix's seccomp filter only
  (`Seccomp_filters: 1`), the app's `/.flatpak-info` and no `--no-sandbox`
  in its cmdline.
* Every renderer has `Seccomp_filters: 2` and NoNewPrivs. It has its own
  pid namespace (a child of the browser's), its own network namespace with
  only `lo`, and its own mount namespace without `~/.var/app`. Its
  `/.flatpak-info` has `sandbox=true`.
* `chrome://sandbox`, read through the DevTools protocol, shows the
  expected layers and "adequately sandboxed".
* `systemctl --user stop` does not close an app's bus before the app has
  exited, and no sub-instance record is left after the apps stop.

`vm-zypak-off` is the negative control. It runs the same apps (without
mqttx) with `chromiumSandbox = "disabled"`. chromium (`--no-sandbox`) runs
with `Seccomp_filters: 1` renderers in the browser's namespaces, and
`chrome://sandbox` says "NOT adequately sandboxed". For the Electron apps
the user layer removes `ELECTRON_DISABLE_SANDBOX` again. They die at start
in Chromium's sandbox setup, because without zypak they need the variable.

`eval-chromium-sandbox` checks the defaults at evaluation. With Spawn on it
is zypak for both kinds. It is `unsandboxed-app` and `disabled` with a
system Flatpak and no `interceptFlatpakPortal`, or with `spawn.enable =
false`. An explicit `zypak` there is an error.

### 10.4 `vm-steam-fhs`

The configuration has `hardware.graphics.enable32Bit`,
`programs.steam.enable` (package from the cache, wrapped by flatnix in FHS
mode), `apps.steam.spawn = "all"`, `apps.steam.x11 = "flatpak"` and no
network. The test checks:

* The profile has app ID `com.valvesoftware.Steam`, an `fhs` section,
  seccomp `devel-multiarch-bluetooth` and `spawn = all` (from
  `apps.steam.spawn`). Steam's two bwrap options are dropped and reported.
  The dry run passes the invariant checker (`check_bwrap_argv`, with the
  FHS exceptions): no host `/etc` beyond the synthesised set, no
  `/.host-etc`, `/dev` bound.
* Inside Steam's sandbox the app's `/.flatpak-info` is there, the common
  sandbox checks pass and the `devel-multiarch-bluetooth` filter is in
  effect. `/dev/input`, `/dev/uinput`, the 32-bit GPU closure and the
  root's `ld.so.cache` with 32-bit entries are there. The home directory is
  Steam's data directory and nothing else of the user's.
* A 32-bit program whose interpreter is `/lib/ld-linux.so.2` and that has
  no RPATH runs through the root's `ld.so.cache`.
* Steam starts offline. The bootstrap is unpacked into
  `~/.var/app/com.valvesoftware.Steam/data/Steam`, and every Steam process
  runs in the sandbox with the app ID, seccomp and NoNewPrivs. Steam's
  `steam-runtime-check-requirements` passes its sub-sandbox check (a
  relaunch), and the 32-bit client runs and stops at its update without the
  network. How far the client gets is logged, not asserted.
* `spawnclient.py` asks for relaunches from inside the Steam sandbox. The
  request is the one pressure-vessel would send: `usr-fd` of a runtime tree
  in Steam's data, `EMPTY_APP`, `SHARE_PIDS`.
  * `/usr` is that tree and `/run/parent/usr` is the FHS root's `usr`. The
    tree's `etc` entries are at `/etc`, but never flatnix's own.
  * The relaunch has the same app ID with its own instance and the same pid
    namespace.
  * A plain relaunch equals a fresh launch, and `NO_NETWORK` removes the
    network.
  * Bad `usr-fd`s exit 125. So do a `usr-fd` and an `app-fd` of a tree with
    a path below it that Steam's sandbox hides.
* The Steam sandbox runs a nested display server (a fake Xwayland on `:43`
  and a Wayland socket in the runtime directory). A relaunch whose caller
  passes that `DISPLAY` and `WAYLAND_DISPLAY` reaches it. One without
  reaches the session's fake `:42` (§5.12 B).

`vm-fhs-env` covers FHS mode without Steam, in a steam-run-style test
package. A 32-bit program whose interpreter is `/lib/ld-linux.so.2` and
that has no RPATH finds its libraries through the in-sandbox `ld.so.cache`.
Its i386 syscalls pass the multiarch filter. The same root without
multiarch makes it die of SIGSYS. `steam-run` (`steam-run-free`), wrapped
explicitly with `extraPackagesToWrap`, runs the 32-bit program from the
app's data directory.

`vm-fhs-libs` runs two runtimes behind pressure-vessel's cache path. A
later game of another runtime regenerates its own cache. A long-running
relaunch (the client) and a running game keep loading through theirs, and
the caller's directory keeps only the links (§5.12 A).

### 10.5 What no offline test covers

`tests/vm/README.md` lists these too:

* The Steam client after its first update, steamwebhelper, logging in,
  downloading a game, Proton, and pressure-vessel with a real Steam Linux
  Runtime. All of them need the network. They need a manual check on real
  hardware, with a checklist in `tests/vm/README.md`.
* Real GPU drivers and 32-bit hardware drivers (the tests use llvmpipe
  only).
* Controllers (`/dev/uinput`, hidraw) beyond the `/dev` bind.
* Real Flathub apps through the pass-through (only the recording stub).

## 11. Open items

* `ALLOW_DBUS` and `ALLOW_A11Y` for sub-sandboxes are refused today (§5.2).
  A later version may add a proxy with only the implicit portal rules.
* No test shows whether steamwebhelper's sandbox works without user
  namespaces (§7.6).
* No test covers pressure-vessel's graphics-driver translation through
  `/run/parent` (§5.3).
* Other FHS launchers (Lutris, Heroic, Bottles, itch) stay excluded (§7.7).

## 12. Implementation notes: Spawn and sub-sandboxes

The code is in:

* `launcher/src/spawn/`: `request.rs` (grammar), `envfd.rs`, `identity.rs`,
  `policy.rs` (narrowing), `expose.rs`, `record.rs`, `sys.rs` (openat2 and
  pidfd helpers), `mod.rs` (routing and request handling)
* `launcher/src/run/sub.rs` (the sub-sandbox's bwrap argv),
  `launcher/src/run/base.rs` (what it has in common with a launch) and
  `launcher/src/run/covered.rs` (what the caller's settings cover)
* `launcher/src/bin/flatnix-spawn.rs`
* `modules/spawn.nix` and the Spawn parts of
  `modules/{nixos,home-manager,common-options}.nix`

Where the code differs from, or narrows, the design above:

* `--parent-share-pids` is refused for sub-sandboxes. Sharing the caller's
  pid namespace would let a compromised payload signal or inspect the
  caller's processes. It is accepted for relaunches only. They are the same
  app with the same permissions, and pressure-vessel needs it.
* `--socket=`, `--device=` and `--share=ipc` without `--sandbox` are
  refused. So are `--usr-fd`, `--app-fd` and `--app-path=` with
  `--sandbox`. The portal never emits those combinations. A request without
  `--share=network` or `--unshare=network` is refused, because the portal
  always emits one.
* Option fds must be distinct and greater than 2. The env fd, the
  instance-id fd and the expose fds are consumed (closed) before bwrap
  starts. So the payload inherits only the caller's `fds` map (at most 256
  fds). With `EXPOSE_PIDS` or `SHARE_PIDS` it also inherits the namespace
  fds bwrap gets for `--userns`, `--userns2` and `--pidns`. bwrap does not
  close them, and upstream Flatpak is the same. The payload cannot use
  them, because the seccomp filter blocks `setns` and the payload has no
  capabilities.
* The xdg-dbus-proxy that a launch starts gets `/dev/null` as stdin and no
  fd but its own (as `g_spawn_async` in Flatpak). A relaunch's proxy is
  started while flatnix-spawn holds the caller's inheritable Spawn fds.
* The namespace fds of `EXPOSE_PIDS` and `SHARE_PIDS` are opened by pid.
  The caller's pidfd is checked again after they are opened.
* `SpawnSignal(SIGSTOP)` stops flatnix-spawn itself, because SIGSTOP cannot
  be caught or forwarded. If the caller then exits, the stopped launcher
  and its sub-instance stay until they are continued or killed. Upstream
  flatpak-portal behaves the same. This is a denial of service of the
  caller's own sub-instances and no escape.
* Environment variables and `--cwd` must be UTF-8, because bwrap's
  `--setenv` and `--chdir` take strings. Non-UTF-8 values fail the request.
* More expose destinations are reserved than §5.7 lists: `/bin`, `/sbin`,
  `/lib*`, the home directory itself and `~/.var/app` (and anything above
  them). Paths below them are allowed. flatpak-portal drops expose fds it
  cannot validate itself (not `O_PATH`, a different inode at the same host
  path, no write access through a read-only mount). flatnix-spawn's checks
  then apply to what is left. For example, a FIFO is refused with 125.
* The sub-sandbox has `/etc/resolv.conf` and the related files only with
  network. `resolv.conf` is a copy that its launcher keeps up to date, as in a
  launch without flatpak-session-helper (architecture.md §6.3 B). The others
  are read-only binds of the host files.
* The sub-sandbox's bwrap argv has `--die-with-parent`,
  `--unshare-ipc`/`--unshare-net` as granted, a fresh `--tmpfs` runtime
  directory with the member links, `--tmpfs` for `$HOME`, `/tmp` and
  `/var/tmp`, then `--remount-ro /`. There is no proxy, no document portal
  and no per-app directories. `[Instance]` carries `sandbox=true` and
  `no-a11y-bus=true`, and no `instance-path`.
* Sub-instances of a launcher killed with SIGKILL (Chromium kills its
  children that way) leave their instance directory and record behind. The
  garbage collection that `flatnix-run` and `flatnix-spawn` run before each
  start removes both, with the same rule as Flatpak's instance
  directories. A process of `bwrap` can stay as well if the kill comes right
  after `bwrap` has started its child. That child has mounted nothing and runs
  no app.
* Signal forwarding for sub-instances (§5.8): the supervisor signals every
  process of the sandbox's process group except the outer bwrap. With
  `--die-with-parent`, a forwarded SIGTERM that killed the outer bwrap
  would make the kernel SIGKILL the payload before its handler ran. In a pid
  namespace of its own the sandbox's pid 1 ignores signals it has no handler
  for, so the payload gets the signal and its exit status reaches
  `SpawnExited`. Before the payload has started, a stop signal ends the
  sandbox at once. SIGKILL cannot be forwarded. It kills `flatnix-spawn`.
  §5.8 says what that ends.
* `flatnix-spawn --print-bwrap-args` prints the sub-sandbox's argv after
  the full identity checks. It is a debugging aid. `vm-spawn` uses it for
  the hostile-identity cases.
* In standalone Home Manager, giving way (§2.4) works on Home Manager's own
  link. The step after `linkGeneration` deletes the link, and the next
  activation recreates it. A later generation may drop the file while the
  link is absent, for example with `spawn.enable = false`. Home Manager's
  cleanup then prints "Path … does not link into a Home Manager
  generation. Skipping delete." once. Nothing is left behind. Activation also
  stops a `flatnix-flatpak-portal` that was already running when the host
  portal appeared. If that fails, it prints the command
  `systemctl --user stop flatnix-flatpak-portal`.

**A second portal from a package.** A NixOS system may install a package
with its own `org.freedesktop.portal.Flatpak.service` (for example
`flatpak`) without `services.flatpak.enable`. It would sit next to
flatnix's, and which one the bus activates is not defined. In mode A the
module adds a `system.checks` derivation
(`spawnWiring.portalConflictCheck`). It looks for that file with a
`SystemdService=` other than `flatnix-flatpak-portal.service` in
`share/dbus-1/services` of:

* every `services.dbus.packages` entry (which includes `system.path`)
* every `users.users.*.packages` entry (Home Manager inside NixOS with
  `useUserPackages`)

If it finds one, it fails the build with the choices: remove the package,
set `services.flatpak.enable` plus `interceptFlatpakPortal`, or set
`spawn.enable = false`. A flatpak in `~/.nix-profile` (`nix profile`, Home
Manager without `useUserPackages`) is not seen, because the system build
cannot see it.

The VM session module installs only flatpak-session-helper's D-Bus service
file and unit (not flatpak's portal), unless the test enables
`services.flatpak`. These checks cover the wiring:

| check | what it checks |
|---|---|
| `vm-spawn` | mode A, the default (§10.2) |
| `vm-spawn-intercept` | mode B (`interceptFlatpakPortal`) |
| `eval-spawn-modes` | Every row of §2.2's table. The give-way row has no error, nothing wired, `spawn.available = false` and exactly one warning with every part of §2.4's text. The explicit `spawn.enable = true` is an error (`mkDefault true` included). `interceptFlatpakPortal` without `services.flatpak.enable` warns and gives mode A. `realFlatpak` where it is not used warns. The `spawn.defaultAccess` warning comes exactly once for `"all"` and never for `"none"` or `"sandbox"`, and the report gets the level. |
| `spawn-report` | The report of the give-way row has the Spawn line and one `CHECK` for the app with `apps.<name>.spawn = "sandbox"`. With Spawn on and `spawn.defaultAccess = "sandbox"` it has the default access on the Spawn line. It has exactly one `all` `NOTE` and one `allowUserNamespaces` `CHECK`, both on the app that sets them (§5.1). |
| `eval-home-manager-stub` | the two activation steps (warn, then remove the link, or fail with an explicit `spawn.enable = true`), the ignored settings and the `spawn.defaultAccess = "all"` warning |
| `lib-tests` (`test_report_spawn_access`, `test_report_spawn_header`) | the report lines of §5.1: the `all` `NOTE` only from `apps.<name>.spawn`, the `allowUserNamespaces` `CHECK`, none for zypak, passthrough groups or Spawn off, and the default access on the Spawn line |
| `spawn-host-portal-check` | the check step against a foreign service file and flatnix's own (path named verbatim, `&` included) |
| `eval-home-manager-nixos` | Home Manager inside NixOS reports the NixOS module's `spawn.available` and `status` |
| `vm-home-manager-standalone` | Starts flatnix's portal, then activates with a host portal service file in `$XDG_DATA_DIRS`. That succeeds and warns, flatnix's file is gone, and the running portal is stopped and cannot be started again. Activating without the host file brings flatnix's file back. |
| `spawn-portal-conflict` | `spawnWiring.portalConflictCheck` |

## 13. Implementation notes: zypak, relaunches and Steam

§13.1 (zypak) and §13.2 (relaunch mode and Steam) list where the code
differs from §1-§11 and what the VM tests showed.

### 13.1 zypak

The code is in:

* `zypak/` (package, patches, `flatnix-zypak-exec.c`)
* `lib/mkprofile/flatnix_mkprofile/wrap.py` (`inner_sandbox_kind`,
  `inner_sandbox_policy`, the `nix-zypak` layer)
* `lib/wrapPackage.nix` (`chromiumSandbox`, `zypak` in the spec)
* `modules/wrap.nix` (`zypakByDefault`, the automatic values,
  `zypakRequests`)
* `launcher/src/run/mod.rs` (`with_wrapper`)
* `launcher/src/spawn/expose.rs` (`check_store`)

The tests are `lib-tests` (`chromium-*`, `electron-*`, report),
`eval-chromium-sandbox`, `vm-zypak`, `vm-zypak-off` and `vm-electron`.

**Entry into zypak.** zypak must start on the ELF binary, because its host
preload unsets `LD_PRELOAD` when a process starts. nixpkgs starts Chromium
and Electron through shell wrappers, some of which overwrite `LD_PRELOAD`
themselves (element-desktop: libsqlcipher). With `zypak-wrapper` in front
of the wrapper script, zypak is lost before the binary runs. This was read
from zypak's `preload/host/spawn_strategy/initialize.cc` and
element-desktop's wrapper. That variant was not run.

Instead, `command.wrapper = ["<zypak>/bin/flatnix-zypak-launch"]` runs the
command with `libflatnix-zypak-exec.so` in `LD_PRELOAD`. That library
interposes `execve`, `execv`, `execvp` and `execvpe` in the wrapper
scripts. It looks for a Chromium binary: an ELF next to `icudtl.dat` and
`resources.pak` or `chrome_100_percent.pak`, not the crashpad handler or a
sandbox helper. The exec of one becomes `zypak-helper host - <binary>
<args>`:

* The script's `LD_PRELOAD` moves to `ZYPAK_LD_PRELOAD`, which zypak keeps
  in front of its own libraries.
* `ZYPAK_SANDBOX_FILENAME` is taken from the basename of
  `CHROME_DEVEL_SANDBOX`, which nixpkgs' wrappers set (chromium:
  `__chromium-suid-sandbox`). The profile sets it when the setuid helper
  found at build time (§6.5) has another name than `chrome-sandbox`.

Every other exec keeps the library in `LD_PRELOAD`. That covers chains of
wrappers (element-desktop, then electron, then electron-unwrapped), so the
builder does not parse wrapper scripts. If the detection misses a binary,
nothing gets weaker. Without zypak and without `--no-sandbox`, Chromium
aborts with "SUID sandbox helper … not configured correctly" (fails
closed).

**zypak patches** (`zypak/patches`, offered upstream).

* `0001` adds `stat`, `stat64`, `fstatat` and `fstatat64` overrides to the
  host preload, and `open`, `__open64_2` and `__open_2` to the child's
  `/proc/self/exe` fake. zypak only had `__xstat64`. nixpkgs' Chromium and
  Electron are built against glibc ≥ 2.33 and import `stat64@GLIBC_2.33`.
* `0002` makes every path with the helper's file name count as the helper.
  Chromium first probes `<exe dir>/chrome-sandbox`, which locked zypak onto
  that path. nixpkgs' Electron then checks `CHROME_DEVEL_SANDBOX`, a
  different copy. Without the patch, element-desktop fails with FATAL "SUID
  sandbox helper … not configured correctly".

**Store-path exposes.** zypak exposes its `ZYPAK_LD_PRELOAD` libraries with
`sandbox-expose-fd-ro`. These are store paths, which §5.7 reserves. A
read-only expose under `/nix/store` is checked: O_PATH, a file or
directory, the same object at the same path in the caller, its store root
in the caller's `storeClosure`. It is then skipped, because the sub-sandbox
mounts the caller's closure anyway. Anything else under `/nix` stays
refused, and read-write store exposes are refused.

**Detection** (§6.5) reads the programs the group runs, following the store
paths its wrappers exec, and not the closure. nixpkgs' `chromium` execs
`chromium-unwrapped-<ver>/libexec/chromium/chromium`, and element-desktop
execs `electron-<ver>/bin/electron`. So `flatnixReport`, which has no
reference graph, classifies them like the real build. The
`chromium-own-sandbox` passthrough is decided before the group is wrapped
(`check_group_policy`).

**Defaults.** `chromiumSandbox.{browsers,electron}` are `null` (automatic)
in the modules, and `modules/wrap.nix` resolves them with `zypakByDefault`
(§6.4 table). `spawn` for a zypak group is `sandbox` unless the app sets
`all`. An explicit `apps.<name>.spawn = "none"` with zypak is a build
error.

**FHS callers.** An Electron app packaged from its AppImage (nixpkgs'
`appimageTools.wrapType2`) runs in FHS mode. Its binary stays unpatched in
the `-extracted` store path and needs the FHS root's loader and libraries.
The store path itself is in the caller's closure and mounted in the
sub-sandbox. Without the root in the sub-sandbox (§5.2, "FHS root"), the
ELF interpreter is missing. zypak-helper's exec of the zygote then fails
with "exec failed for …-extracted/<bin> --type=zygote: No such file or
directory".

`vm-zypak` covers this with mqttx. Its Flathub ID is set with
`apps.mqttx.appId`, and the Electron kind comes from the Flathub base. It
is started with Electron's `--enable-sandbox` so that its renderer is
forked from the zygote in the FHS sub-sandbox (`Seccomp_filters: 2`). The
test also checks that the zygote's ld.so cache is the caller's.

**What `vm-zypak` showed** (chromium 159, Electron 44 and 45, the VM's
kernel, software rendering):

* The browser process has flatnix's filter only.
* Chromium's sandboxed zygote runs in a Spawn sub-sandbox (its own pid,
  network and mount namespace, only `lo`, no `~/.var/app`,
  `sandbox=true`).
* The processes it forks (renderers, sandboxed utilities) have
  `Seccomp_filters: 2`.
* chrome://sandbox reads "Layer 1 Sandbox SUID, PID namespaces Yes,
  Network namespaces Yes, Seccomp-BPF sandbox Yes, Seccomp-BPF sandbox
  supports TSYNC Yes, Ptrace Protection with Yama LSM (Broker/Non-broker)
  Yes, You are adequately sandboxed."
* The process title of processes forked from the zygote may still read
  `--type=zygote`, so the test identifies them by parent, not by title.
* Processes Chromium starts without its sandbox stay in the app's sandbox,
  as on the host. These are the GPU process, the network service, and
  Electron renderers of windows with `webPreferences.sandbox = false` (for
  example Signal's main window). Signal (no `app.enableSandbox()`) has its
  sandboxed zygote in a sub-sandbox, but its main renderer runs unsandboxed
  by its own choice.

### 13.2 Relaunch mode and Steam

The code is in:

* `launcher/src/run/relaunch.rs` (custom `/usr`, `/run/parent`, `/app`,
  caller environment)
* `run::prepare_relaunch` (the normal launch in `run/mod.rs` with the
  relaunch modifiers)
* `spawn::handle_relaunch` (`spawn/mod.rs`)
* `spawn::expose::check_tree` and `list_dir`
* `run/fhs.rs` for FHS mode itself (architecture.md §6.14)
* `Plan.spawn_access` in `lib/mkprofile/flatnix_mkprofile/wrap.py`, the
  builder's part (your option or the global default only, §5.1)

The tests are `tests/vm/steam.nix` (`vm-steam-fhs`),
`tests/vm/fhs-libs.nix` (`vm-fhs-libs`) and one case in `vm-spawn` (a
`spawn = sandbox` caller cannot relaunch).

How the relaunch is built, and where it differs from §5.3:

* **Same code as a launch.** `flatnix-spawn` calls the launcher's normal
  `prepare` with the caller's profile (the store path in its record, where
  `appId` must match) and a `Relaunch` value. Runtime overrides, Flatpak
  overrides, condition evaluation, the D-Bus proxy, the Wayland security
  context, per-app directories and the instance are exactly those of a
  fresh launch. The probe hook (test builds) is never honoured in a
  relaunch. The request can only:
  * remove network (`--unshare=network`, also written into `[Context]`)
  * add objects the caller already sees (exposes, `usr-fd`, `app-fd`)
  * choose the pid namespace
  * set the command, cwd and environment
* **Who may relaunch.** A caller with `options.spawn = "all"` and of kind
  `app` or `relaunch`. A sandbox-mode sub-sandbox (kind `sub-sandbox`) is
  refused even if it could reach the bus. The record of a relaunch has
  kind `relaunch`, `parent` = the caller and `root` = the caller's root, so
  it counts towards `maxInstances`.
* **Command.** It is `--command` or the profile's `command.default`, never
  starting with `-`, after `--`. It is not resolved against the store
  closure (§5.5) and gets no `command.extraArgs` or file forwarding.
* **Environment.** Without `CLEAR_ENV` it is the host allowlist from the
  envp (the caller's `run-environ`), then the profile's `[Environment]`,
  then the caller's `--env-fd` variables and `--unset-env` names. The
  launcher owns a fixed set that keeps the value a fresh launch has and is
  set afterwards: `XDG_RUNTIME_DIR`, `container`, `FLATPAK_ID`,
  `FLATPAK_SANDBOX_DIR`, and the bus, Wayland, X11 and Pulse variables.
  `XDG_*_HOME` are set later in the launch and win too. The caller's
  `DISPLAY` and `WAYLAND_DISPLAY` are the exception (§5.6, §5.12 B). They
  replace the session's after the socket set-up, unless the caller also
  unsets them (`relaunch::apply_caller_display`). `DISPLAY` needs the X11
  grant and a valid display. `WAYLAND_DISPLAY` needs the Wayland grant and
  a plain name in the runtime directory.
* **`/run/parent`.** For an FHS caller it has the root's `usr` and `etc`
  (read-only binds of the store paths), and its top-level links rewritten
  as relative `usr/...` links. Any other caller gets an empty
  `/run/parent/usr`. `/run/parent/nix` always links to `/nix`.
  `/run/parent/run/opengl-driver{,-32}` link to the host driver links when
  the GPU closures are bound.
* **`app-fd` and `EMPTY_APP`.** `app-fd` (checked like `usr-fd`) is
  mounted read-only at `/app`, or `/app` is empty. `/run/parent/app` is an
  empty directory in both cases, because flatnix apps have no `/app`.
* **FHS relaunch without `usr-fd`.** The command runs directly and not
  through the init script, so the new instance reuses the caller's ld.so
  cache. That is the content of its `/run/flatnix/fhs/ld.so.cache`, read
  confined to the caller's root (a regular file, no links, at most 16 MiB)
  and passed with `--ro-bind-data`. The cache only steers the library
  lookup of the same app. A bind by fd does not work here. bwrap resolves
  `/proc/self/fd/N` of a bind source with `realpath` on the host, and the
  caller's tmpfs has no host path. The same holds for every expose,
  `usr-fd` and `app-fd`. An object that exists only in the caller's mount
  namespace fails with 126. pressure-vessel's runtime copy lives in
  `~/.var/app/<appId>`, which has a host path. Flatpak has the same
  limitation.
* **Pid namespace.** `--parent-share-pids` (pressure-vessel) joins the
  caller's user and pid namespaces (`--userns`, `--userns2` and `--pidns`
  from the pidfd-verified caller pid, `--assert-userns-disabled`, no
  `--unshare-pid`). `--parent-expose-pids` gives a child pid namespace.
  Otherwise the relaunch gets new namespaces, as in a launch. A setuid
  bwrap is refused for the first two.
* **Lifetime.** It has `--die-with-parent`, and signals are forwarded to
  every process in the sandbox except the outer bwrap (as for
  sub-sandboxes). It has its own systemd scope even though `flatnix-spawn`
  runs in the portal's service cgroup.
* **cwd.** It is set with `--chdir` after `--remount-ro /`. A cwd that does
  not exist in the new instance fails in bwrap (Flatpak behaviour).

**The `usr-fd` tree** is checked like an expose: O_PATH, a directory, a
normalised path, the same inode at that path in the caller's root through
`RESOLVE_IN_ROOT`, not a reserved destination. pressure-vessel's
`path_to_handle` sends `~/.var/app/<appId>/...`, which flatnix binds at the
same path. The tree is mounted with `--ro-bind-fd` at `/usr`. `/bin`,
`/lib`, `/lib32`, `/lib64`, `/libx32` and `/sbin` link to `usr/...` for
those present in the tree (looked up beneath the fd, links not followed).

The tree's `etc` directory is bound read-only (by fd, beneath the tree, no
links) at `/run/flatnix/usr-etc`. Each entry (at most 4096 plain names) is
linked into `/etc`, except the names flatnix synthesises (FHS mode's
`RESERVED_ETC`). Of those names, `ld.so.cache` and `ld.so.conf` still come
from the tree. Flatpak has no ld.so cache of its own with a custom `/usr`,
and pressure-vessel ships one in its runtime copy.

For an FHS caller, each `fhs.glibcEtc` directory gets a read-only tmpfs
with `ld.so.cache` linking to `/etc/ld.so.cache`, `ld.so.conf` linking to
`/etc/ld.so.conf`, and its own `rpc` (FHS mode's mounts, architecture.md
§6.14). It never gets a copy of the caller's cache. Nix's glibc has its
cache path compiled in as `<glibc>/etc/ld.so.cache`. pressure-vessel runs
the container's programs with the glibc of the graphics provider
(`/run/parent`, the FHS root) when it is newer than the runtime's. Without
these links that glibc finds no cache at all and only its own `lib`
directory. Steam's `steamrt64` client then fails to load `libXtst.so.6`
from the runtime's `/usr/lib/x86_64-linux-gnu`.

The links resolve in the relaunch, so pressure-vessel's Flatpak-mode chain
works too:

1. The runtime copy's `etc/ld.so.cache` links to
   `$XDG_RUNTIME_DIR/pressure-vessel/ldso/ld.so.cache`, in the per-app
   runtime directory shared with the caller.
2. That links to the cache its adverb regenerates in the relaunch, or to
   `runtime-ld.so.cache`, which links to `/etc/runtime-ld.so.cache`.

The `ldso` directory is the relaunch's own. It is a private copy of the
caller's, bound over the shared runtime directory
(`relaunch::usr_ld_cache_dirs`, `copy_caller_runtime_subdir`, §5.12 A). The
next container's cache cannot replace it. This needs bubblewrap 0.12 or
later (`relaunch::bwrap_mounts_in_root`). With an older or setuid bwrap,
flatnix warns and the directory stays shared.

The time zone goes to `/etc/zoneinfo` as in FHS mode, because the custom
`/usr` is read-only. The FHS root (or the two shims of a non-FHS app) is
not mounted.

Steam (§7.5, §7.8):

* `steam` and `steam-fhsenv` are not in `lib/data/excludes.json`.
  `steam-run` stays excluded, because its job is running arbitrary host
  programs (§7.7), and is sandboxed on request. The profile comes from the
  Flathub entry through the usual layers (`flathub:com.valvesoftware.Steam`,
  `nix-fhs:multiarch`). `options.spawn = "all"` comes from your
  `apps.steam.spawn` (§5.1). The builder has no per-app value. Without your
  setting Steam gets the default `none` and the D-Bus proxy refuses its
  Spawn requests with `AccessDenied`. Steam needs no `nix-overrides.json`
  entry.
* Steam's data follows Flatpak's layout. With `persistent=.` the home
  directory inside is `~/.var/app/com.valvesoftware.Steam`, and
  `XDG_DATA_HOME` is its `data/`. Steam's bootstrap puts the client in
  `~/.var/app/com.valvesoftware.Steam/data/Steam` (observed in
  `vm-steam-fhs`).
* For controllers, `devices=all` binds the host `/dev` (`/dev/input`,
  `/dev/uinput`, `hidraw*`), and Flathub's entry grants `/run/udev`
  read-only. The host needs `hardware.steam-hardware` (udev rules,
  `uinput`), which `programs.steam` enables.
* For 32-bit graphics, the root's `ld.so.conf` lists
  `/run/opengl-driver-32/lib` and the launcher binds the 32-bit driver
  closure. `hardware.graphics.enable32Bit` (set by `programs.steam`) is
  required. The module warns without it.
* Offline (`vm-steam-fhs`), the bootstrap unpacks into
  `~/.var/app/com.valvesoftware.Steam/data/Steam`. `steam.sh` detects
  Flatpak (`/.flatpak-info`), sets up the scout runtime and runs
  `steam-runtime-check-requirements`. Its Flatpak sub-sandbox check
  (`steam-runtime-launch-client --app-path= --share-pids -- /bin/sh -euc
  'echo "${DISPLAY+DISPLAY_is_set}"'`, a relaunch) passes. Steam starts the
  32-bit client, which stops with "Steam needs to be online to update".
* Steam needs `DISPLAY` in the environment it was launched with. The
  relaunch takes it from the caller's `run-environ` (Valve's
  steam-for-linux#10554). A session must export `DISPLAY` to the systemd
  and D-Bus activation environment, as for Flathub's Steam.

Threats specific to relaunches (in addition to §9):

| threat | handled by |
|---|---|
| a relaunch wider than the app | The profile is re-read from the store and evaluated as a fresh launch. The request cannot add a permission, only drop network. |
| `usr-fd`/`app-fd` exposing a host tree the app cannot see | `check_tree` requires an O_PATH directory with the same inode at its path in the caller's root (`RESOLVE_IN_ROOT`, no links). Reserved destinations (`/usr`, `/etc`, `/nix`, `/proc`, runtime directory and others) are refused. |
| a hostile `etc` in the runtime tree replacing identity files | flatnix's synthesised names always win. Entries are plain names only, at most 4096, linked (not bound) from a read-only fd bind beneath the tree. |
| caller variables steering the launcher | They go only into the sandbox's environment. The launcher runs with the portal-provided envp of the caller's `run-environ` (written by the launcher), and bwrap with an empty envp. The fixed set cannot be overridden. |
| sharing the caller's pid namespace | Only for relaunches (same app, same permissions). Sandbox-mode sub-sandboxes are refused. |
| a caller steering the relaunch to another display | `DISPLAY` needs the X11 grant. `WAYLAND_DISPLAY` needs the Wayland grant and must be a plain name in the shared runtime directory. No mount or namespace is added, and Landlock's scope is decided from the session's display. Only servers the caller reaches are reachable (§5.12 B). |
| a caller-prepared loader-cache directory | It is copied as data (links and files, bounded, no links followed on the host) into the relaunch's private directory, mounted only into it (§5.12 A). |
| a caller replacing the private loader-cache bind's destination (in the shared runtime directory) with a link | The bind is used only with bubblewrap 0.12 or later, which resolves destinations inside the new root and refuses to mount on a link. An older or setuid bwrap gets no bind (warning) (§5.12 A). |
