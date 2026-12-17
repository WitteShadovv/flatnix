# flatnix v2: Spawn, sub-sandboxes, zypak and FHS apps (binding design)

Status: **P1 sandbox mode implemented** (2026-12-13): instance records,
`FLATNIX_INSTANCE_ID`, `flatnix-spawn` with pass-through, identity checks,
sandbox-mode sub-instances and the module wiring (both modes: flatnix's
own portal by default, the Flatpak interception as an opt-in), tested by
unit tests, `vm-spawn` and `vm-spawn-intercept`. **P0 and P2 implemented**
(2026-12-13): `chromiumSandbox` policy, the zypak package and
`command.wrapper`, tested by `lib-tests`, `eval-chromium-sandbox`,
`vm-zypak` and `vm-zypak-off`. **P3 implemented** (2026-12-13): FHS mode
(architecture.md §6.14), relaunch mode with
`usr-fd`/`app-fd`/`EMPTY_APP`/`SHARE_PIDS` and `/run/parent`, Steam out of
the built-in excludes; tested by unit tests and `vm-steam-fhs` (offline).
§12 and §13 list where the code differs from this design. This document is binding
for the implementation of `org.freedesktop.portal.Flatpak` Spawn support,
Chromium/Electron sandboxing through zypak, and FHS-environment apps such
as Steam. `docs/architecture.md` §9 and `docs/interfaces.md` §6 summarise
it. Where this document and the code disagree once the code exists, fix
one of them.

Upstream sources read for this design (all pinned):

| source | pin | what was taken |
|---|---|---|
| flatpak (`portal/flatpak-portal.c`, `common/flatpak-run.c`, `common/flatpak-context.c`) | architecture.md pin `7f83d9ed` | Spawn contract, argv that the portal builds, sub-sandbox semantics |
| xdg-desktop-portal (`shared/xdp-app-info-flatpak.c`) | `68809391` | caller identification through the proxy, bwrapinfo and pidfds |
| zypak (github.com/refi64/zypak) | `693a71c5` (2025-09-02) | what zypak calls and with which flags |
| steam-runtime-tools (`pressure-vessel/wrap*.c`, `bin/launch-client.c`) | `3d111813` | what pressure-vessel calls inside a Flatpak |
| nixpkgs `pkgs/build-support/build-fhsenv-bubblewrap`, `pkgs/by-name/st/steam` | flake.lock nixpkgs | how a buildFHSEnv package builds its root |

Statements marked **[unverified]** were not checked against a running
program and need a test before anybody builds on them.

---------------------------------------------------------------------------
## 0. Decisions at a glance

| # | question | decision |
|---|---|---|
| D1 | Who owns `org.freedesktop.portal.Flatpak`? | **Upstream `flatpak-portal`**, always. flatnix does not own any portal bus name. |
| D2 | How does flatnix plug in? | flatpak-portal runs `$FLATPAK run …` for every Spawn. flatnix sets `FLATPAK` to its own Rust binary **`flatnix-spawn`**. For flatnix callers it starts the sub-sandbox itself; for every other caller it `execv`s the real `flatpak` with argv, envp and fds unchanged (§2). |
| D2a | Whose flatpak-portal? (owner decision, 2026-12-14) | **By default flatnix's own** (`flatnix-flatpak-portal.service`, mode A): Spawn is on for flatnix apps and the system's Flatpak is not touched. Routing the system Flatpak's `flatpak-portal.service` through `flatnix-spawn` (mode B) is an **opt-in**, `security.flatnix.spawn.interceptFlatpakPortal`. The two cannot share the bus name. With `services.flatpak.enable` (standalone Home Manager: a host Flatpak's portal found at activation) and neither `interceptFlatpakPortal` nor an explicit `spawn.enable` set, flatnix **gives way** (owner decision "option B", 2026-12-14): no error, its own service is not installed, Flatpak is untouched, Spawn for flatnix apps is off (`spawn.available = false`), and a warning says what that affects and names `interceptFlatpakPortal = true` (turn it on) and `spawn.enable = false` (silence it). An explicit `spawn.enable = true` there is an error (§2.2, §2.4). |
| D3 | Rust D-Bus service `flatnix-portal`? | **Rejected** (§2.3). Its role is split between flatpak-portal (D-Bus, caller lookup, fd validation, signals) and `flatnix-spawn` (policy and sandbox construction). |
| D4 | Caller identity | flatpak-portal's lookup (proxy pid → `/.flatpak-info`, the I2 model) plus flatnix's own checks: instance record, `.ref` lock, bwrapinfo child pid, pidfd and that process's `/.flatpak-info` (§3). |
| D5 | Sub-sandbox construction | in-process library entry `flatnix::spawn` of the launcher crate, the same code as `flatnix-run`. No new user-facing `flatnix-run` flag and no CLI re-serialisation of caller data (§5). |
| D6 | Who may call Spawn | per profile `spawn = "none" \| "sandbox" \| "all"`. Default `none`. zypak apps get at least `sandbox`; anything else only from `apps.<name>.spawn` (or `spawn.defaultAccess`), never from the app ID. Steam needs `all` (relaunches), which the user sets (§5.1). |
| D7 | Chromium/Electron | zypak, packaged by flatnix (BSD-3-Clause). Module option `security.flatnix.chromiumSandbox.{browsers,electron}` = `"zypak" \| "disabled" \| "unsandboxed-app"` (§6). |
| D8 | Defaults before zypak works | browsers `unsandboxed-app` (not wrapped), Electron `disabled` (wrapped, `ELECTRON_DISABLE_SANDBOX=1` as in v1). Firefox stays wrapped. After `vm-zypak` passes: both `zypak`. |
| D9 | buildFHSEnv apps (Steam) | **FHS mode**: flatnix builds the FHS root itself inside its one bwrap, from the package's `passthru.fhsenv`; the package's own bwrap script never runs (§7). |
| D10 | Steam | wrapped as `com.valvesoftware.Steam` (Flathub permissions) in FHS mode; pressure-vessel uses Spawn with `usr-fd`, so the user sets `apps.steam.spawn = "all"` (documented, §5.1); removed from the built-in excludes only when FHS mode and Spawn pass their VM tests (§7.8). |

---------------------------------------------------------------------------
## 1. What the clients need (from their source)

### 1.1 The interface

`org.freedesktop.portal.Flatpak` at `/org/freedesktop/portal/Flatpak`,
implemented by `flatpak-portal` (`portal/flatpak-portal.c`):

* properties `version` (u, 8 at the pin) and `supports` (u; bit 0
  `EXPOSE_PIDS`, set when bwrap is not setuid);
* `Spawn(ay cwd, aay argv, a{uh} fds, a{ss} envs, u flags, a{sv} options) → u pid`;
* `SpawnSignal(u pid, u signal, b to_process_group)`;
* signals `SpawnStarted(u pid, u relative_pid)` and
  `SpawnExited(u pid, u wait_status)`, sent to the caller only;
* `CreateUpdateMonitor` (not used by any client below).

Spawn flags: `CLEAR_ENV` 1, `LATEST_VERSION` 2, `SANDBOX` 4, `NO_NETWORK`
8, `WATCH_BUS` 16, `EXPOSE_PIDS` 32, `NOTIFY_START` 64, `SHARE_PIDS` 128,
`EMPTY_APP` 256. Sandbox flags (option `sandbox-flags`): `SHARE_DISPLAY` 1,
`SHARE_SOUND` 2, `SHARE_GPU` 4, `ALLOW_DBUS` 8, `ALLOW_A11Y` 16,
`SHARE_INPUT` 32, `SHARE_USB` 64, `SHARE_KVM` 128, `SHARE_SHM` 256,
`SHARE_DEVICES` 512. Other options: `sandbox-expose`, `sandbox-expose-ro`
(as), `sandbox-expose-fd`, `sandbox-expose-fd-ro` (ah),
`sandbox-a11y-own-names` (as), `unset-env` (as), `app-fd`, `usr-fd` (h).

### 1.2 zypak (spawn strategy)

`src/helper/main.cc` `DetermineZygoteStrategy`: needs `version >= 4` and
`supports & EXPOSE_PIDS`; otherwise zypak falls back to the "mimic"
strategy, which runs the `flatpak-spawn` binary.
`src/preload/host/spawn_strategy/spawn_launcher_delegate.cc` calls, for
every Chromium child process (renderer, GPU, utility):

| field | value |
|---|---|
| cwd | `/` |
| argv | `$ZYPAK_BIN/zypak-helper child <fd assignments> - <chromium argv with --type=…>` |
| fds | Chromium's fd map (IPC sockets, the zygote/supervisor fds) |
| envs | `ZYPAK_BIN`, `ZYPAK_LIB`, `SBX_CHROME_API_PRV=1`, `SBX_PID_NS=1`, `SBX_NET_NS=1`, optionally `ZYPAK_DEBUG`, `ZYPAK_LD_PRELOAD`, `XDG_CONFIG_HOME` |
| flags | `EXPOSE_PIDS \| NOTIFY_START \| NO_NETWORK \| WATCH_BUS`, plus `SANDBOX` unless `ZYPAK_DISABLE_SANDBOX` |
| options | `sandbox-flags` = `SHARE_GPU` for `--type=gpu-process` (or `ZYPAK_ALLOW_GPU`), else none; `sandbox-expose-fd-ro` for `ZYPAK_LD_PRELOAD` libraries and `ZYPAK_EXPOSE_WIDEVINE_PATH` |

It uses `SpawnSignal` (Chromium kills children, usually with SIGKILL),
`SpawnStarted` (to learn the child's pid in its own pid namespace) and
`SpawnExited`. `SpawnLatest` (`LATEST_VERSION`, no `SANDBOX`) is used only
with `ZYPAK_SPAWN_LATEST_ON_REEXEC=1`, which flatnix never sets. The bus
name is hard-coded (`kFlatpakPortalRef`).

### 1.3 pressure-vessel (Steam Linux Runtime)

`pressure-vessel/wrap-context.c`: `/.flatpak-info` present → Flatpak mode,
no bwrap of its own. `wrap-flatpak.c`: needs `[Instance] flatpak-version`
≥ 1.11.0 (flatnix writes `pkgs.flatpak.version`), warns without
`devices=shm` or `features=per-app-dev-shm`, and runs
`steam-runtime-launch-client --pass-env-matching=* --bus-name=org.freedesktop.portal.Flatpak`.
`wrap.c` adds `--app-path "" --share-pids --usr-path <mutable runtime copy>/usr --directory <cwd>`.
`bin/launch-client.c` turns that into one `Spawn` **without** `SANDBOX`:

| field | value |
|---|---|
| flags | `EMPTY_APP` (or option `app-fd`), `SHARE_PIDS` (needs `version >= 5` and `supports & EXPOSE_PIDS`), `CLEAR_ENV` only with `--clear-env` |
| options | `usr-fd` (O_PATH fd of the runtime copy's `usr`, needs `version >= 6`), `unset-env` (`version >= 5`) |
| envs | the whole environment (`--pass-env-matching=*`) minus the variables it edits |
| argv | pressure-vessel's adverb and the game command |

It also uses `SpawnSignal` and `SpawnExited`. Graphics drivers are taken
from the parent's root, which a sub-sandbox sees at `/run/parent`
(`graphics-provider.c` `pv_graphics_provider_choose_mount_point`). The bus
name is hard-coded as well, and the binary is downloaded by Steam at run
time, so it cannot be patched.

### 1.4 `flatpak-spawn` (in every closure via `flatpak-xdg-utils`)

`flatpak-spawn [--sandbox …] cmd` uses the same method; any flag
combination is possible. `flatpak-spawn --host` is a different service
(`org.freedesktop.Flatpak`, a host escape, filtered as today; architecture.md §5.3).

---------------------------------------------------------------------------
## 2. Architecture

```
 sandboxed app ──D-Bus (its xdg-dbus-proxy, "org.freedesktop.portal.*" is talkable)──▶ flatpak-portal (upstream, host)
                                                                                         │ identifies caller: proxy pid → /proc/<pid>/root/.flatpak-info
                                                                                         │ validates expose fds/paths, builds `$FLATPAK run …`,
                                                                                         │ envp = caller instance's run-environ, fds dup2'ed, setsid
                                                                                         ▼
                                                                       FLATPAK = flatnix-spawn-<config> (store script)
                                                                                         │
                                                  ┌──────────────────────────────────────┴───────────────────────────────┐
                              caller is a flatnix instance (§3)                                         caller is anything else
                                                  │                                                                      │
                         parse + validate request (§4), apply policy (§5)                 execv(<real flatpak>, argv) — byte-identical
                         build sub-instance with flatnix::run, supervise bwrap                                            │
                         (exit status → SpawnExited, signals forwarded)                                      real Flatpak behaviour
```

### 2.1 Why upstream flatpak-portal stays the D-Bus front end (D1)

There is exactly one owner of `org.freedesktop.portal.Flatpak` on a session
bus. Real Flatpak apps (zypak in Flathub's Chromium and Electron apps, Steam,
IDEs) and the two clients flatnix must support (zypak, pressure-vessel)
hard-code that name, and xdg-dbus-proxy cannot rename names. So the owner
must serve both real Flatpak callers and flatnix callers:

* Real flatpak-portal already does: it identifies flatnix sandboxes exactly
  like Flatpak sandboxes (flatnix replicates `/.flatpak-info`, the proxy in
  its own bwrap, the instance directory, `run-environ` and `bwrapinfo.json`),
  validates fds and expose paths, tracks children, emits the signals and
  implements `WATCH_BUS`. It execs `$FLATPAK` (`flatpak-portal.c:970`) with
  the caller's options rendered as a `flatpak run` command line. flatnix
  only has to implement that command line for its own callers.
* Real Flatpak apps keep their upstream portal. In the default mode (A,
  §2.2) nothing changes for them; with the opt-in
  `interceptFlatpakPortal` (mode B) the only change is one `execv`
  through `flatnix-spawn` (§4.1), covered by a test.
* flatnix needs no D-Bus server, no fd-passing D-Bus code and no
  GLib. Upstream fixes to the portal (CVE-2021-21261 and later) apply to
  flatnix callers too.

### 2.2 Wiring (modules)

Spawn for flatnix apps is on by default (`spawn.enable`). The default is
**mode A**: flatnix runs its own copy of flatpak-portal for flatnix apps
and leaves any Flatpak installation alone. **Mode B** (the system
Flatpak's portal starts `flatnix-spawn`) is an opt-in,
`spawn.interceptFlatpakPortal` (owner decision D2a).

| setup | what the module does |
|---|---|
| **NixOS, default** (mode A, no `services.flatpak.enable`) | runs the portal binary from `security.flatnix.spawn.flatpakPortalPackage` (default `pkgs.flatpak`): user unit `flatnix-flatpak-portal.service` (`Type=dbus`, `BusName=org.freedesktop.portal.Flatpak`, `ExecStart=<pkg>/libexec/flatpak-portal`, `Environment=FLATPAK=<script>`) and a D-Bus service file `org.freedesktop.portal.Flatpak.service` (`SystemdService=flatnix-flatpak-portal.service`) through `services.dbus.packages`. The script has no real flatpak (`realFlatpak` null): non-flatnix callers are refused with 125. The build fails if a system or user package brings another `org.freedesktop.portal.Flatpak.service` (§12). |
| **NixOS, `services.flatpak.enable`, default** (neither `interceptFlatpakPortal` nor `spawn.enable` set) | nothing is wired and Flatpak is untouched: the system's flatpak-portal already owns `org.freedesktop.portal.Flatpak` (§2.4). Spawn for flatnix apps is off (`spawn.available = false`, `spawn.status = "off (Flatpak enabled, see warning)"`), and a NixOS `warnings` entry (text in §2.4) says what that affects and names the two settings below. No error. |
| **NixOS, `services.flatpak.enable` + explicit `spawn.enable = true`** (no `interceptFlatpakPortal`) | evaluation error naming `interceptFlatpakPortal = true` and `spawn.enable = false` / removing the setting: flatnix's own service was asked for and cannot coexist. |
| **NixOS, `services.flatpak.enable` + `interceptFlatpakPortal = true`** (mode B, opt-in) | drop-in for the existing user unit: `systemd.user.services.flatpak-portal.environment.FLATPAK = <flatnix-spawn config script>`. The real flatpak path baked into the script is `spawn.realFlatpak`, by default `${config.services.flatpak.package}/bin/flatpak`. No unit or D-Bus file of flatnix's own. `interceptFlatpakPortal` without `services.flatpak.enable` is ignored with a warning (there is no unit to intercept): flatnix runs its own portal as in the default mode. |
| **NixOS, `services.flatpak.enable` + `spawn.enable = false`** | nothing; Flatpak untouched, no Spawn for flatnix apps, no warning. |
| **Home Manager inside NixOS** | nothing extra; the NixOS module did it. |
| **Home Manager standalone** | mode A as above: HM writes the unit to `~/.config/systemd/user/` and the service file to `$XDG_DATA_HOME/dbus-1/services/`. HM cannot see a host Flatpak at evaluation time, so an activation step (before `writeBoundary`) looks for another `org.freedesktop.portal.Flatpak.service` (the `<servicedir>`s of `/etc/dbus-1/session.conf` and `/usr/share/dbus-1/session.conf`, `$XDG_DATA_DIRS`, `/usr/local/share`, `/usr/share`, `/run/current-system/sw/share`; flatnix's own files are skipped), since flatnix's file in `$XDG_DATA_HOME` would shadow it. If it finds one, flatnix gives way as on NixOS: activation succeeds, prints the warning of §2.4 (with the file found), and a second step after `linkGeneration` removes flatnix's service-file link again (the unit has `ConditionPathExists=` on that file and is never started). The next activation links it and checks again, so removing the host Flatpak brings Spawn back. With an explicit `spawn.enable = true` a host portal fails the activation instead. If flatnix's portal is still running then, that step also stops it. With `interceptFlatpakPortal = true` and `spawn.realFlatpak` the check is skipped and flatnix's portal also serves real Flatpak apps through `realFlatpak`; `interceptFlatpakPortal` without `realFlatpak` is ignored with a warning (the check applies). `realFlatpak` where it is not used (without effective interception) is ignored with a warning on both platforms. |

How a flatnix app reaches the service in mode A: zypak, pressure-vessel
and `flatpak-spawn` call the well-known name
`org.freedesktop.portal.Flatpak` on the session bus. Inside the sandbox
that bus is the instance's xdg-dbus-proxy, which allows
calls to `org.freedesktop.portal.Flatpak` (`--call=org.freedesktop.portal.Flatpak=*`;
Flatpak's `--call=org.freedesktop.portal.*=*`, narrowed only for the
DynamicLauncher interface, architecture.md §6.7) and
`--broadcast=org.freedesktop.portal.*=@/org/freedesktop/portal/*`
(`launcher/src/run/proxy.rs`), so the call reaches the host bus. There D-Bus activation finds flatnix's service file and starts
`flatnix-flatpak-portal.service`; `SpawnStarted`/`SpawnExited` are
unicast signals to the caller's connection, which the proxy passes. The
portal identifies the caller through the proxy's pid exactly as in mode B
(§3.1). Nothing in the client or the proxy rules differs between the two
modes; only which unit owns the name does.

Why a store program: flatpak-portal starts `$FLATPAK` with **the caller
instance's `run-environ` as envp**, not with its own environment
(`flatpak-portal.c:950`), so configuration cannot travel in the unit's
environment. The program is a compiled `makeBinaryWrapper` wrapper (not a
shell script: `run-environ` is the user's launch environment and may carry
`BASH_ENV`/`ENV`) that runs
`<flatnix>/bin/flatnix-spawn --flatnix-config=<store json> -- "$@"`
(`modules/spawn.nix`); the JSON holds `schemaVersion`, `realFlatpak` (or
null) and `maxInstances`. Tools, seccomp filters and host-closure indexes
come from the caller's profile (a store path named in its instance
record), so they always match what the caller was started with.
`flatnix-spawn` removes exactly that prefix before any pass-through.

A running portal keeps its old `FLATPAK` until it exits. flatpak-portal
exits by itself when it has no children and no update monitors
(`idle_timeout_cb`), and D-Bus activation then starts it with the current
unit; the README also tells users to run `systemctl --user restart
flatnix-flatpak-portal` (NixOS mode B: `flatpak-portal`; standalone Home
Manager uses `flatnix-flatpak-portal` in both modes) once after a switch
that changes the script.

Assertions: flatpak-portal ≥ 1.18.6 (1.19.x: ≥ 1.19.4), which covers
portal `version` ≥ 6 (flatpak ≥ 1.12), the CVE-2021-21261 fix and the
CVE-2026-133845 fix (§9.4; checked by `eval-spawn-portal-version`);
bwrap of the portal package not setuid (else `supports` lacks
`EXPOSE_PIDS` and zypak falls back to the mimic strategy).

### 2.3 Rejected alternatives

1. **Own Rust D-Bus service owning `org.freedesktop.portal.Flatpak`.** It
   would have to serve real Flatpak apps too (same name), i.e. reimplement
   `flatpak run` invocation and the update monitor for them, or break them.
   It cannot coexist with a real flatpak-portal (the user's machine has real
   Flatpak apps).
2. **Own service under `org.flatnix.portal.Flatpak` + patched clients.**
   Works for zypak (flatnix builds it) but not for pressure-vessel, which
   Steam downloads at run time. Steam with Proton ≥ 5.13 would not work.
3. **Rename in the proxy** (patched xdg-dbus-proxy rewriting destinations,
   senders, `NameOwnerChanged` and match rules). A fork of a
   security-critical C program and a deviation from the "proxy identical to
   Flatpak" invariant (§7 parity), for no gain over D2.
4. **A private bus endpoint per sandbox.** The app's session bus is the
   proxy socket; a second bus would need a bus daemon or name multiplexer
   of our own.
5. **Shim between the portal and flatnix that re-parses into
   `flatnix-run --sub-sandbox …` arguments.** Rejected in favour of one
   in-process parser (D5): re-serialising caller strings into a command line
   is the CVE-2024-32462 bug class.

Revisit 1 only if flatpak-portal's command-line grammar becomes a
maintenance problem, or to drop the `pkgs.flatpak` dependency in mode A.

### 2.4 Mode A next to a system Flatpak

With `services.flatpak.enable`, mode A and the system's flatpak-portal
would both own `org.freedesktop.portal.Flatpak`. Ways to run both were
looked at; none keeps real Flatpak apps untouched and gives flatnix apps
Spawn:

* **Both service files installed.** A session bus has one owner per name;
  which file D-Bus activates depends on the order of its service
  directories, so one side silently loses Spawn (flatnix apps would reach
  the real `flatpak run`, which knows no `org.flatnix.Platform`).
* **flatnix's portal owns the name and passes other callers on.** That
  routes real Flatpak apps through `flatnix-spawn` too: mode B under
  another unit name, which the owner wants opt-in.
* **flatnix apps use another name.** zypak and pressure-vessel hard-code
  the name, pressure-vessel is downloaded by Steam, and xdg-dbus-proxy
  cannot rename (§2.3, 2 and 3).
* **A second bus for flatnix sandboxes.** The sandbox's session bus is its
  one proxy socket, which also carries every other portal (§2.3, 4).

So one side gives way, and unless the user chose, it is flatnix (D2a,
owner decision "option B"): adding `services.flatpak.enable` to a working
configuration must not break its build or activation. With
`services.flatpak.enable` (standalone Home Manager: a host portal found at
activation) and neither `spawn.interceptFlatpakPortal` nor `spawn.enable`
set explicitly:

* flatnix's own service (`flatnix-flatpak-portal`, its D-Bus service file)
  is not installed and Flatpak is not touched;
* the read-only `security.flatnix.spawn.available` is `false` and
  `spawn.status` is `off (Flatpak enabled, see warning)`. Everything that
  depends on Spawn reads `available`, not `spawn.enable` (the zypak
  phase chooses its defaults from it; Steam's wrapping does not depend on
  it, §7.8). The report
  (`system.build.flatnixReport`, `home.flatnixReport`) starts with
  `Spawn: <status>` and marks every app whose `apps.<name>.spawn` asks
  for Spawn (`sandbox` or `all`, e.g. Steam's `all`) with
  `CHECK: Spawn access <access> but Spawn is off (…); its Spawn calls fail`
  (access from `spawn.defaultAccess` alone, which applies to every app
  without its own setting, is covered by the `Spawn:` line); `report.json` has
  `spawn: { available, status }` and each group's `spawn` and
  `spawnPerApp`;
* NixOS adds this to `warnings` (standalone Home Manager prints the same
  text at activation, with the host's file named, the
  `interceptFlatpakPortal` lines adding `spawn.realFlatpak`, and its own
  first bullet: there the configuration was built with Spawn on, so the
  Spawn calls of flatnix apps reach the host's flatpak-portal, which does
  not know flatnix's runtime, and fail, while `spawn.available` and
  `home.flatnixReport` still say "on"). The bullets name only what flatnix
  does with Spawn off at that point; a phase that makes wrapping depend on
  `spawn.available` (zypak) adds its own bullet (zypak: one per
  `chromiumSandbox` kind left automatic, §6.4; standalone Home Manager:
  one for the apps built in zypak mode). Steam's wrapping does not depend
  on it, so Steam has no bullet of its own: with Spawn unavailable Steam
  still runs sandboxed, but pressure-vessel cannot start games on the
  Steam Linux Runtime (no Proton game starts) and Steam's start-up check
  fails (§7.8); the first bullet covers it, and the report marks Steam
  through its `apps.steam.spawn = "all"`:

```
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
    The flatnix report marks each such browser.
  - Electron apps run with Chromium's own sandbox off
    (chromiumSandbox "disabled", ELECTRON_DISABLE_SANDBOX=1): only the
    flatnix sandbox isolates their renderers. zypak needs Spawn. The
    flatnix report marks each such app.
  - Apps that do not use Spawn are unaffected; real Flatpak apps are
    untouched.
To turn Spawn for flatnix apps on, set
  security.flatnix.spawn.interceptFlatpakPortal = true;
The system's flatpak-portal then starts flatnix-spawn, which serves
flatnix apps and passes the Spawn calls of real Flatpak apps on to
flatpak unchanged.
To keep Spawn off and silence this warning, set
  security.flatnix.spawn.enable = false;
See docs/spawn.md section 2.4.
```

Standalone, if flatnix's portal is still running from before the host
Flatpak appeared, the step after `linkGeneration` also stops it
(`systemctl --user stop flatnix-flatpak-portal.service`), so it cannot keep
the name and refuse the Spawn calls of real Flatpak apps.

`spawn.enable = false` silences it (nothing is wired, no warning);
`interceptFlatpakPortal = true` is mode B (§2.2). "Set explicitly" means
any definition of `spawn.enable` above the option default (`mkDefault`
included). An explicit `spawn.enable = true` next to a system Flatpak
without `interceptFlatpakPortal` is an evaluation error (standalone Home
Manager: an activation error before `writeBoundary`): the user asked for
flatnix's own service, which cannot coexist. Without a system Flatpak
nothing changes (mode A, on by default), and with
`interceptFlatpakPortal = true` mode B is wired as before.

The reverse holds too: taking `services.flatpak.enable` out of a
configuration with `interceptFlatpakPortal = true` does not break it.
Without a system Flatpak the setting is ignored with a warning and flatnix
runs its own portal (mode A; `spawn.status` says so). Likewise standalone
Home Manager ignores `interceptFlatpakPortal` without `spawn.realFlatpak`
(warning; the activation check applies as without it), and both platforms
ignore `spawn.realFlatpak` with a warning where it is not used.

A Flatpak portal that comes from a package without
`services.flatpak.enable` is not covered by this: that still fails the
build (§12), since `interceptFlatpakPortal` needs `services.flatpak.enable`
and there is no Flatpak service for flatnix to give way to.

---------------------------------------------------------------------------
## 3. Caller identification and authentication

### 3.1 Chain of trust

1. **flatpak-portal → caller instance.** `GetConnectionCredentials`
   `ProcessID` of the D-Bus sender is the caller's xdg-dbus-proxy. The
   proxy runs in its own bwrap carrying the instance's `/.flatpak-info`
   (invariant I2), written by the launcher and not writable by the app (I3).
   The portal reads `[Instance] instance-id` from it and opens
   `$XDG_RUNTIME_DIR/.flatpak/<id>`; `run-environ` comes from
   `<id>-private/` (0700, never mounted into any sandbox).
2. **run-environ → flatnix-spawn.** `flatnix-run` appends
   `FLATNIX_INSTANCE_ID=<id>` to the `run-environ` it writes (any inherited
   `FLATNIX_INSTANCE_ID` is dropped first). Since the portal uses that file
   as `flatnix-spawn`'s envp, the variable names the instance the portal
   resolved from the caller. A sandbox cannot write `run-environ` or the
   info file.
3. **flatnix-spawn's own checks** (all must hold, else exit 125 and log;
   never pass a flatnix-looking call to the real flatpak):
   * `FLATNIX_INSTANCE_ID` is all digits; `--runtime=org.flatnix.Platform`
     is in argv. A call with only one of the two markers is refused.
   * `XDG_RUNTIME_DIR` from the envp is owned by the uid, mode 0700 and
     equals `/run/user/<uid>` after realpath.
   * `$XDG_RUNTIME_DIR/.flatpak/<id>/` exists (opened with `O_NOFOLLOW`
     along the way); its `.ref` is fcntl-locked by someone (`F_GETLK`), so the
     instance is alive; `info` parses, has `[Instance] flatnix-version`,
     `instance-id=<id>`, and `[Application] name` equals the app ID in the
     argv's ref, `[Instance] arch` and `branch` equal the ref's.
   * The **instance record** `$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`
     (§3.2) exists, is a regular file owned by the uid with mode 0600 in a
     0700 directory owned by the uid, opened `O_NOFOLLOW`, and its
     `instanceId`/`appId` agree with the above.
   * Mirror of xdg-desktop-portal's `get_bwrap_pidfd`: `bwrapinfo.json`
     `child-pid` → `pidfd_open`; `/proc/<pid>/root/.flatpak-info` (opened
     through a directory fd of `/proc/<pid>/root`) is a regular file whose
     `instance-id` is `<id>`; then `pidfd_send_signal(pidfd, 0)` succeeds
     (the process is still the one checked). If `--parent-pid=N` is in argv
     it must equal that `child-pid`.
   * The record's `spawn` permission allows the requested mode (§5.1).

The portal itself uses the proxy's `ProcessID` without a pidfd. The window
is the one Flatpak accepts: the proxy lives as long as the sandbox, and the
portal caches by unique bus name. flatnix adds the pidfd checks above on the
sandbox side.

### 3.2 Instance record

Written by `flatnix-run` for every instance it starts (normal launches and
sub-instances), before bwrap is exec'ed, atomically (`O_EXCL|O_NOFOLLOW`
temp file, rename) into `$XDG_RUNTIME_DIR/.flatnix/instances/` (0700; the
whole `.flatnix` tree is already hidden from every sandbox, architecture.md
§6.4). Removed when the launcher exits; stale records are removed by the
same GC pass as stale `.flatpak/<id>` directories.

```jsonc
{
  "schemaVersion": 1,
  "instanceId": "1234567890",
  "appId": "org.chromium.Chromium",
  "kind": "app",                     // app | sub-sandbox | relaunch
  "parent": null,                    // instance ID of the caller for sub-instances
  "root": "1234567890",              // top-level instance (for per-app limits)
  "profile": "/nix/store/…/share/flatnix/org.chromium.Chromium.profile.json",
  "spawn": "sandbox",                // none | sandbox | all (profile option after overrides)
  "context": { … },                  // the effective permissions of this instance (profile JSON form, after
                                     // runtime overrides and conditions; what /.flatpak-info [Context] says)
  "exports": [ { "path": "/home/alice/Downloads", "mode": "rw" }, … ],  // resolved host paths and modes, for expose checks
  "storeRoots": "closure",           // "closure" = the profile's storeClosure; sub-instances may only shrink it
  "hostClosures": [ "gpu", "gpu32", "fonts" ],   // which host closures were bound
  "seccomp": "devel-multiarch-bluetooth",
  "fhs": null,                       // or the FHS root description (§7)
  "usr": null                        // relaunch with usr-fd: "fd" (no path is stored)
}
```

As implemented (`launcher/src/spawn/record.rs`, schemaVersion 1, unknown
fields refused):

```jsonc
{
  "schemaVersion": 1,
  "instanceId": "1234567890",
  "appId": "org.chromium.Chromium",
  "kind": "app",                      // app | sub-sandbox | relaunch
  "parent": null,
  "root": "1234567890",
  "profile": "/nix/store/…/share/flatnix/org.chromium.Chromium.profile.json",  // "" for sub-sandboxes
  "spawn": "sandbox",                 // none | sandbox | all
  "allowed": { "shared": ["network"], "sockets": ["wayland"], "devices": ["dri"], "features": [] },
                                      // computed (condition-evaluated) permissions, x11 resolved from fallback-x11
  "exports": [ { "path": "/home/alice/Downloads", "mode": "rw" },
               { "path": "/home/alice/.local/share/flatpak", "mode": "hidden" }, … ],
                                      // ro | rw | hidden (a tmpfs over the host path: --nofilesystem,
                                      // ~/.var/app, the Flatpak user dir, the runtime override dir)
  "seccomp": "base",                  // the filter the instance runs under
  "home": "/home/alice"
}
```

`storeRoots`, `hostClosures`, `fhs` and `usr` of the layout above come with
relaunch and FHS mode (P3); a sub-sandbox recomputes the host closures it
needs (GPU, ALSA, fonts) from the launcher's cache.

The record is the only source of "what the caller has". The profile alone
is not enough: runtime overrides (architecture.md §6.11) and conditional
permissions are evaluated per launch, and sub-instances are narrower than
their profile.

---------------------------------------------------------------------------
## 4. The request

### 4.1 Pass-through for non-flatnix callers

If **neither** `FLATNIX_INSTANCE_ID` is in the environment **nor**
`--runtime=org.flatnix.Platform` is in argv, `flatnix-spawn` strips its own
`--flatnix-config=… --` prefix and `execv`s the configured real `flatpak`
with the remaining argv (argv[0] set to that path), the unchanged environ
and all inherited fds. It does not parse, log or open anything else first.
Without a configured real flatpak it exits 125. This is the only code path
real Flatpak apps go through.

### 4.2 Grammar (flatnix callers)

flatpak-portal builds `run [options…] <appId>/<arch>/<branch> [args…]`
(`flatpak-portal.c:977-1486`), each valued option as one `--name=value`
token. `flatnix-spawn` accepts exactly this closed set, in any order before
the ref; the first token not starting with `--` is the ref; everything
after it is argv[1..] verbatim:

| token | handling |
|---|---|
| `--clear-env` | `CLEAR_ENV` |
| `--sandbox` | sandbox mode (§5.2) |
| `--socket=wayland\|fallback-x11\|x11\|pulseaudio`, `--share=ipc`, `--device=dri\|input\|usb\|kvm\|shm\|all` | sandbox grants, re-checked against the record (§5.2) |
| `--share=network`, `--unshare=network` | network as computed by the portal; re-checked |
| `--session-bus`, `--a11y-bus`, `--a11y-own-name=…` | phase 1: **refused** (`ALLOW_DBUS`/`ALLOW_A11Y` unsupported, §5.2) |
| `--nosocket=session-bus`, `--no-session-bus`, `--no-a11y-bus` | only if the record says the same (flatnix never writes `no-session-bus`); else refused |
| `--env-fd=N` | caller environment (§5.6) |
| `--unset-env=NAME` | caller environment |
| `--parent-pid=N` | must equal the caller's child pid (§3.1) |
| `--parent-expose-pids`, `--parent-share-pids` | pid namespace (§5.8) |
| `--instance-id-fd=N` | `NOTIFY_START` (§5.9) |
| `--bind-fd=N`, `--ro-bind-fd=N` | expose (§5.7) |
| `--usr-fd=N`, `--app-fd=N`, `--app-path=` (empty value only) | relaunch mode only (§5.3) |
| `--runtime=org.flatnix.Platform`, `--runtime-version=<record's>` | markers, must match the info file |
| `--commit=…`, `--runtime-commit=…` | refused (flatnix writes no commits, so the portal never emits them) |
| `--devel` | refused (flatnix never writes `[Instance] devel`) |
| `--cwd=PATH` | §5.5 |
| `--command=ARGV0` | §5.5 |

Any other token, a repeated singleton, a malformed fd number, an fd that is
not open, or a ref that does not match the info file → exit 125. Limits:
argv ≤ 4096 entries and ≤ 1 MiB in total, one token ≤ 128 KiB.

New flatpak-portal versions that add options therefore fail closed for
flatnix callers (Spawn returns a pid, the child exits 125, `SpawnExited`
reports it) and keep working for real Flatpak callers.

---------------------------------------------------------------------------
## 5. Sub-instance semantics

### 5.1 Who may spawn what

Profile option `options.spawn` (module: `apps.<name>.spawn`, global default
`security.flatnix.spawn.defaultAccess`, default `"none"`):

| value | allows |
|---|---|
| `none` | nothing; every request exits 125 |
| `sandbox` | `SANDBOX` requests only |
| `all` | `SANDBOX` requests and relaunches (no `SANDBOX`), including `usr-fd`/`app-fd`/`EMPTY_APP` |

The builder takes the value from `apps.<name>.spawn` (app ID key, then
pname) or else `spawn.defaultAccess`, and raises it to `sandbox` for
groups with `chromiumSandbox = "zypak"` (§6.2; an explicit `none` there
is a build error); it has no per-app-ID values. A
relaunch keeps the caller's own value (it runs the caller's profile); a
`kind = sub-sandbox` instance always gets `none` (in phase 1 it has no
bus to call the portal anyway). A profile without `options.spawn` (older builds, `wrapPackage`
without the module) means `none`.

What Flatpak does (flatpak-portal 1.18.6, `handle_spawn`): every app may
call Spawn (`org.freedesktop.portal.*` is always reachable through the
proxy) and the portal checks no per-app permission, neither for `SANDBOX`
nor for relaunches with `usr-fd`/`app-fd`/`SHARE_PIDS`/`EMPTY_APP`; it only
refuses path exposes from callers without an `instance-path`. Flatpak
parity is therefore `all` for every app.

Policy (owner decision, 2026-12-14; it replaces a built-in `all` for
`com.valvesoftware.Steam`):

* **Default `none`.** Flatpak lets every app call Spawn, which is safe by
  construction for sub-sandboxes (each is strictly narrower than its
  caller, §5.2), but the request parser and the launcher are new attack
  surface; expose it where it is needed. zypak apps get `sandbox` from
  their `chromiumSandbox` mode; `flatpak-spawn --sandbox` needs
  `apps.<name>.spawn = "sandbox"`. `defaultAccess = "sandbox"` or `"all"`
  moves towards Flatpak parity.
* **`all` only on request** (`apps.<name>.spawn = "all"` or
  `defaultAccess = "all"`). A relaunch keeps the app's permissions, but it
  runs a second full instance from a caller-chosen `/usr` and `/app`, can
  join the caller's pid namespace and reaches much more new code
  (§5.3, §13), and it lets a process that confined itself (a renderer, a
  sub-process with its own seccomp filter) start an unconfined copy of the
  app. No app gets that without being named by the user.
* **No generic signal exists** for "this app relaunches itself": Flatpak
  needs no permission for it, so Flathub metadata cannot say it. Checked
  against the DB (4197 apps): the features `devel` + `multiarch` (Steam's)
  match 23 apps, game launchers and Wine front-ends but also an assembler
  IDE, and grant ptrace and 32-bit syscalls, not relaunches;
  `requiredFlatpak >= 1.12` (Spawn version 6, `usr-fd`) is set by a handful
  of apps for unrelated features. Deriving `all` from either would grant a
  capability on unrelated grounds, so the builder does not (rule: no
  per-app knowledge in code; a per-app-ID table was the previous
  implementation and is gone).
* Apps known to need `all` (documented, not built in): Steam (the Steam
  Linux Runtime, pressure-vessel, and `steam-runtime-check-requirements`'s
  start-up check relaunch Steam). A refused relaunch exits 125 and
  `flatnix-spawn`'s error, on the caller's stderr, names
  `apps.<name>.spawn = "all"`.

### 5.2 Sandbox mode (`SANDBOX`; zypak)

Port of `flatpak_context_make_sandboxed` + `flatpak-portal.c:984-1056`,
then intersected with the caller's record. Every row is "granted only if
the request asks for it **and** the caller's record has it":

| dimension | sub-sandbox gets |
|---|---|
| shares | `network` iff caller has it and not `NO_NETWORK`; `ipc` iff `SHARE_DISPLAY` and caller has `ipc` and an X11 socket (Flatpak's rule). Else `--unshare-net`/`--unshare-ipc` |
| sockets | `wayland`, `fallback-x11`, `x11` iff `SHARE_DISPLAY` and caller has that socket; `pulseaudio` iff `SHARE_SOUND`. Never `session-bus`, `system-bus`, `ssh-auth`, `pcsc`, `cups`, `gpg-agent` |
| devices | `dri` iff `SHARE_GPU` and caller has `dri` or `all`; `input`/`usb`/`kvm` likewise with `SHARE_INPUT`/`SHARE_USB`/`SHARE_KVM`; `shm` iff `SHARE_SHM` and caller has `shm`; `all` iff `SHARE_DEVICES` and caller has `all` |
| features | `multiarch` iff caller has it. Never `devel`, `bluetooth`, `canbus`, `per-app-dev-shm` |
| seccomp | variant from those features: `base` or `multiarch`, always ⊆ the caller's variant |
| filesystems, persist | none. `$HOME` is `--tmpfs`; no `~/.var/app/<appId>` binds, no `XDG_*_HOME` dirs, no xdg-user-dirs; `/tmp` is a private tmpfs (not the per-app tmp) |
| runtime dir | a fresh `/run/user/<uid>` (0700) with only the granted sockets; no per-app `xdg-run`, no document portal, no `doc` member |
| D-Bus | none (no session, system or a11y proxy). `ALLOW_DBUS`, `ALLOW_A11Y` and `sandbox-a11y-own-names` are refused in phase 1 (no known client needs them); phase 2 may add a proxy with the implicit portal rules only |
| store | the caller's `storeClosure` (never more); host closures only as needed by the grants: GPU (and 32-bit GPU) iff `dri` granted, ALSA iff sound granted; fonts always (read-only data, as Flatpak's runtime fonts) |
| FHS root | for a caller in FHS mode (§7), the same root as the caller's, from its closure: the root's top-level entries and `/etc` entries, `/etc/ld.so.conf`, the `<glibc>/etc` links and the time zone at `/etc/zoneinfo` (architecture.md §6.14), in place of the `/bin/sh` and `/usr/bin/env` shims; the caller's ld.so cache as read-only data (as an FHS relaunch, §5.3), because the command runs without the init script that builds one. Without the root the caller's unpatched programs (an AppImage's Electron binary started as the zygote) cannot be executed: their loader `/lib64/ld-linux-*.so.2` is missing (ENOENT) |
| `/etc` | flatnix's synthesized set (architecture.md §6.3 B) |
| Wayland | iff granted: a **new** security context (engine `org.flatpak`, the app ID, the new instance ID) |
| X11 | iff granted: the filtered Xauthority as in a normal launch |
| exposes | §5.7 |

Instance bookkeeping: a new numeric instance (§6.1 of architecture.md) with
`/.flatpak-info` carrying the narrowed `[Context]`, `[Instance]
sandbox=true`, `instance-id`, `arch`, `branch`, `flatpak-version`,
`flatnix-version`, **no** `instance-path` (so flatpak-portal refuses
path-based exposes from inside, as Flatpak does), and an instance record
with `kind = sub-sandbox`, `parent`, `root`.

### 5.3 Relaunch mode (no `SANDBOX`; pressure-vessel, `flatpak-spawn`)

"Same app, same permissions": the caller's profile launched again, with
runtime overrides re-applied, exactly as a new `flatnix-run --profile <P>`
would do, plus the request's modifiers:

* `NO_NETWORK` removes `network`; `CLEAR_ENV`, env and cwd as in §5.5-5.6;
* exposes as in §5.7; pid namespace as in §5.8;
* `usr-fd` (needs `spawn = all`): the fd must be an O_PATH directory that the
  caller can see (§5.7 check); it is mounted with `--ro-bind-fd` at `/usr`.
  The FHS top-level links `/lib`, `/lib32`, `/lib64`, `/bin`, `/sbin` → `usr/…`
  are created for those that exist in it (port of
  `flatpak_run_setup_usr_links`), replacing flatnix's `/bin/sh` and
  `/usr/bin/env` shims. `/etc`: flatnix's synthesized entries win; every
  other entry of `<usr>/etc` is linked from a read-only bind of that
  directory at `/run/flatnix/usr-etc`. The caller's own root is exposed
  as Flatpak does for a custom `/usr`: `/run/parent/usr` = the caller's
  `/usr` (the FHS root's `usr` for FHS apps; an empty directory otherwise),
  `/run/parent/etc`, `/run/parent/{lib,lib32,lib64,bin,sbin}` links, and
  in addition `/run/parent/nix → /nix` and
  `/run/parent/run/opengl-driver{,-32} → /run/opengl-driver{,-32}`, because
  on NixOS the parent's libraries resolve to store paths
  **[unverified: pressure-vessel's driver path translation must be checked
  with a real Steam Linux Runtime]**. No ld.so cache of flatnix's own is
  provided (Flatpak does not either with a custom `/usr`): `/etc/ld.so.cache`
  and `/etc/ld.so.conf` are the tree's. For an FHS caller every glibc of
  its root (`fhs.glibcEtc`, 64- and 32-bit) gets the same read-only
  `<glibc>/etc` with links to `/etc/ld.so.cache` and `/etc/ld.so.conf` as
  in FHS mode, so a Nix glibc that pressure-vessel takes over from
  `/run/parent` reads the runtime's cache (§5.3 notes);
* `app-fd`: mounted read-only at `/app` (same check); `EMPTY_APP`: an empty
  `/app`; `/run/parent/app` is an empty directory (flatnix apps have no
  `/app`);
* the store closure and the host closures stay mounted as in the parent;
* identity: same app ID, own instance, own D-Bus proxy (same policy),
  own Wayland security context, per-app `tmp`/`xdg-run` shared as for any
  instance of the app; record `kind = relaunch`;
* **[+] loader cache of a custom `/usr`** (deviation from Flatpak, §5.12):
  when `<usr>/etc/ld.so.cache` or `ld.so.conf` is a symlink to an absolute
  path in a subdirectory `D` of `/run/user/<uid>` (pressure-vessel in
  Flatpak mode: `D` = `pressure-vessel/ldso`), the relaunch gets a private
  copy of the caller's `D` (symlinks and regular files as the caller sees
  them at that moment) mounted read-write at `/run/user/<uid>/D`, over the
  shared runtime dir, if bubblewrap is 0.12 or later (otherwise a warning,
  and `D` stays shared). The cache the relaunch regenerates there stays
  its own; the rest of the runtime dir stays shared.

A relaunch is never wider than a fresh launch of the caller's profile. It
can be wider than a caller that was started under a since-removed runtime
restriction; that equals what any new launch gets (Flatpak parity).

### 5.4 Narrowing invariant (I9)

For a sandbox-mode sub-instance S of caller C, for every dimension D of
§5.2: `S.D ⊆ C.D`, where `C.D` is read from C's record, and
`mounts(S) ⊆ mounts(C) ∪ {tmpfs, synthesized read-only data, objects C can
reach (exposes, §5.7)}`. Nested sub-sandboxes narrow from their own record,
so the property is transitive. Tested in §10.

### 5.5 argv and cwd

* argv[0] comes from `--command=`; without it the profile's
  `command.default` is used. argv[0] must be non-empty and must not start
  with `-` (defence in depth for CVE-2024-32462). It may be any path: it is
  resolved by `execvp` **inside** the sub-instance, whose filesystem is a
  subset of the caller's, so running "foreign" code there gives nothing the
  caller does not have. The store-closure command rule of a normal launch
  (profile-schema.md §2) does not apply to sub-instances.
* argv goes after `--` into the sealed `--args` memfd of bwrap, never onto
  a command line that is parsed for options; the launcher never applies
  `--file-forwarding` (CVE-2021-21381 class) or `command.extraArgs` to a
  sub-instance. zypak's own wrapper/`--no-sandbox` logic (§6) does not
  apply either: zypak passes complete child argv.
* cwd: absolute, no NUL, ≤ `PATH_MAX`; becomes `--chdir`. It is resolved by
  bwrap inside the new namespace; if it does not exist there, bwrap fails
  and the request fails (Flatpak behaviour).

### 5.6 Environment

The host-side processes (`flatnix-spawn`, the launcher, bwrap, the proxy)
never receive caller data in their environment: flatpak-portal puts caller
variables into `--env-fd` (sealed memfd, CVE-2021-21261 fix), and
`flatnix-spawn` parses that memfd as data. bwrap is still exec'ed with an
empty envp (architecture.md §6.3).

Inside the sub-instance, in this order: the host allowlist from the envp
(architecture.md §6.6; empty with `CLEAR_ENV`), the context `[Environment]`
(relaunch: the profile's; sandbox: none), the caller's `--env-fd` variables
and `--unset-env` names, then flatnix's fixed variables (`FLATPAK_ID`,
`container`, `XDG_RUNTIME_DIR`, socket and bus addresses), which therefore
cannot be overridden. Caller variables are otherwise unrestricted inside
(`LD_PRELOAD` there is how zypak works).

**[+] Relaunch: the caller's display** (§5.12). After the socket set-up,
a relaunch takes the caller's `DISPLAY` from `--env-fd` if X11 is granted
to it and the value parses as a display, and the caller's
`WAYLAND_DISPLAY` if Wayland is granted to it and the value is a plain
socket name in `$XDG_RUNTIME_DIR` (no `/`, not hidden); a name the caller
also lists in `--unset-env` is not taken. `XAUTHORITY`
stays flatnix's filtered file, `WAYLAND_SOCKET` is never taken. Nothing is
mounted for it: the caller's server is reached the way the caller reaches
it, through what the relaunch already shares with the caller (the per-app
runtime dir; the host network namespace when both have `shared=network`).
Sandbox-mode sub-sandboxes are unchanged: their runtime dir is fresh, so a
caller's nested socket is not there anyway (Flatpak the same).

**[+] `XDG_SESSION_TYPE`** (architecture.md §6.6 step 6). After the
socket set-up, a sub-instance with exactly one display gets
`XDG_SESSION_TYPE` set to it (`x11` or `wayland`), in both modes. A
value the caller sets in `--env-fd` or names in `--unset-env` wins and
is not changed; on a relaunch, so does the profile's `[Environment]`.
Sandbox mode applies no `[Environment]`, so a per-app
`apps.<name>.environment.XDG_SESSION_TYPE` does not reach it unless the
caller passes the variable. Chromium child processes that zypak starts
this way get the browser's `--ozone-platform` on their command line, so
they do not depend on it.

env-fd limits: ≤ 1 MiB, ≤ 4096 entries; each entry `NAME=VALUE`, NAME
non-empty, without `=` or NUL, ≤ 4 KiB. A violation fails the request.

### 5.7 File descriptors and exposes

* **Inherited fds** (the `fds` map; the portal has `dup2`'ed them to their
  target numbers and set `TIOCSCTTY` for a tty on 0-2): passed through to
  the payload at the same numbers. At most 256. The launcher allocates its
  own fds with `O_CLOEXEC` and never interprets inherited ones, except that
  a tty on 0-2 is used for the terminal hand-over of architecture.md §6.12.
  TIOCSTI/TIOCLINUX on it are blocked by the seccomp filter.
* **Expose fds** (`--bind-fd`, `--ro-bind-fd`; from `sandbox-expose[-ro]`
  paths resolved by the portal beneath `<instance-path>/sandbox`, or from
  `sandbox-expose-fd[-ro]`): at most 64. Each must:
  1. be `O_PATH`, `fstat` to a directory or regular file (no symlink,
     socket, FIFO or device);
  2. have a caller-side path `D` = `readlink /proc/self/fd/N` that is
     absolute and normalised (no `.`, `..`, `//`);
  3. be reachable at `D` in the caller: `openat2(<dirfd of /proc/<child-pid>/root>, D,
     O_PATH|O_NOFOLLOW, RESOLVE_IN_ROOT|RESOLVE_NO_SYMLINKS|RESOLVE_NO_MAGICLINKS)`
     yields the same `(st_dev, st_ino)`, with the child pid verified by
     pidfd (§3.1);
  4. for read-write (`--bind-fd`): the most specific entry of the caller's
     record at or above `D` is `rw` (the caller's own `~/.var/app/<appId>`
     counts as one), so a `:ro` or hidden path below an rw grant stays
     what it is; and `D` is not on a read-only mount (`fstatvfs`
     `ST_RDONLY` of the fd, which is the caller's mount); otherwise
     refused;
  5. `D` is not `/` and is not at, under, or a parent of: `/.flatpak-info`,
     `/proc`, `/sys`, `/dev`, `/etc`, `/usr`, `/app`, `/run/flatpak`,
     `/run/host`, `/run/parent`, `/run/flatnix`, `/run/user`, `/tmp/.X11-unix`,
     `/nix` (store paths inside the caller's closure are skipped as already
     mounted; others refused), and the runtime-dir guard list
     (`.flatpak`, `.flatpak-helper`, `.dbus-proxy`, `.flatnix`);
  6. for a directory: the caller sees exactly the host's tree below `D`.
     bwrap mounts `--bind-fd` by the path of the fd (`realpath` of
     `/proc/self/fd/N` in flatnix-spawn's namespace) and recursively, so
     the sub-instance gets the **host's** subtree, not the caller's. `D`
     is refused when (a) the caller's record has a `hidden` entry strictly
     below it, or, for read-write, any entry below it that is not `rw`;
     or (b) any mount point of the caller's mount namespace
     (`/proc/<child-pid>/mountinfo`, read during identification before the
     final pidfd check) lies strictly below it. (b) also catches what the
     record cannot: Flatpak-style hides of paths a grant reaches, read-only
     sub-grants, and any other bind. It is stricter than needed (a host
     mount below an exported directory refuses that directory too); expose
     the directories below it instead. Without rule 6 a caller with
     `xdg-data` could expose `~/.local/share` and have its sub-sandbox write
     the runtime override directory, and any `--nofilesystem` below a grant
     was readable (security review, vm-spawn "exposes show the caller's
     view").
  Accepted exposes are mounted object-based (`--ro-bind-fd`/`--bind-fd` of
  the verified fd) at `D`, after the tmpfs `$HOME`, so the sub-instance sees
  them where the caller does. flatpak-portal's own check (same inode at the
  readlink path from the host) only ignores failures; flatnix's checks fail
  the request.
* `usr-fd`/`app-fd`: checks 1-3, 5 and 6 with "directory" required;
  mounted read-only.

### 5.8 Process and pid namespaces

* Without `EXPOSE_PIDS`/`SHARE_PIDS`: a new user and pid namespace as in a
  normal launch (`--unshare-user --disable-userns --unshare-pid`).
* `EXPOSE_PIDS` (zypak): `--userns <fd of /proc/<child-pid>/root/run/.userns>`,
  `--userns2 <fd of /proc/<child-pid>/ns/user>`, `--pidns <fd of
  /proc/<child-pid>/ns/pid>`, `--assert-userns-disabled`, `--unshare-pid`:
  the sub-sandbox's pid namespace is a child of the caller's, so the caller
  sees its pids and the sub-sandbox cannot see the caller's. Port of
  `flatpak-run.c:3879-3906`; the fds are opened from the pidfd-verified
  child pid. Only with an unprivileged bwrap (flatnix refuses setuid bwrap
  anyway).
* `SHARE_PIDS` (pressure-vessel): the same without `--unshare-pid`.
* [+] Callers whose profile allows user namespaces
  (`options.userNamespaces`, `cli.userNamespaces`): `EXPOSE_PIDS` and
  `SHARE_PIDS` are refused (exit 125, the error names
  `allowUserNamespaces`) before anything is set up. The sub-instance would
  enter the caller's user namespace, in which user namespaces are not
  disabled, so `--assert-userns-disabled` could not hold. Requests without
  them are unaffected (a new user namespace with `--disable-userns`, the
  sub-sandbox filter has neither the `userns` nor the `nsnomount` flag).
  For the same reason the
  builder refuses `allowUserNamespaces` together with
  `chromiumSandbox = "zypak"`.
* Always `--die-with-parent` for sub-instances (deviation from the normal
  launch, architecture.md §6.12): the portal tracks the launcher's pid, and
  Chromium kills children with `SpawnSignal(SIGKILL)`, which the launcher
  cannot forward; with `--die-with-parent` the kernel kills the payload
  when the launcher dies.
* The launcher keeps the supervision of architecture.md §6.12: bwrap in its
  own process group (flatpak-portal already made the launcher a session
  leader), signals forwarded, exit status passed through. `SpawnSignal`
  with `to_process_group` hits the launcher's group, which forwards it.
  `WATCH_BUS` makes the portal send SIGINT when the caller disconnects;
  forwarded likewise.
* systemd: sub-instances always get their own scope
  `app-flatnix-<appId>-<id>.scope` (deviation from the `.service` skip of
  architecture.md §6.10: the launcher is not the portal service's main
  process, and without a scope every sub-sandbox would run in the portal's
  cgroup).

### 5.9 Start notification and exit

`--instance-id-fd=N`: after `bwrapinfo.json` has been written by bwrap and
the `pid` file by the launcher, the launcher writes the decimal instance ID
to fd N and closes it (port of `finalize_instance_dir`). The portal then
reads `.flatpak/<id>/bwrapinfo.json` and computes the relative pid from
`NSpid` itself. `SpawnExited` carries the launcher's wait status, which is
the payload's (architecture.md §6.12).

### 5.10 Limits

Per top-level instance (`root` in the record): at most
`security.flatnix.spawn.maxInstances` (default 256) live sub-instances,
counted from the records; the request fails beyond that. Counting and
writing the new sub-instance's record are one step under an exclusive
`flock` on `$XDG_RUNTIME_DIR/.flatnix/instances/.lock` (held while the
sub-instance is prepared, released before its supervisor runs), so
back-to-back requests cannot all see the old count. Per request:
§4.2, §5.6 and §5.7 limits. The launcher's per-request work is bounded
(no unbounded directory walks on caller-supplied paths; expose checks are
`openat2` calls). Every sub-instance is accounted in its own scope.

### 5.11 Performance

Each Chromium child process is one sub-instance: one bwrap with the
caller's store closure (a few hundred to two thousand binds, about 50 µs
each, architecture.md §8.5), no proxy. The record carries the caller's
resolved bind list, so host closures are not recomputed. Flathub's zypak
pays a comparable `flatpak run` per child.

### 5.12 Relaunch deviations from Flatpak: loader cache and display (trade-offs)

Two deliberate deviations from `flatpak run` for relaunches (no `SANDBOX`),
both found with Steam (pins: flatpak `7f83d9ed`, steam-runtime-tools
`3d111813`). Neither is per-app: the first keys on what the caller's `/usr`
tree looks like, the second on two environment variables the caller
passes. Sandbox-mode sub-sandboxes are not affected.

**A. A private loader-cache directory for a custom `/usr`.**

*Problem.* Since the steamrt3c client container (srt
`bin/client-container.md`), Steam runs its client in a pressure-vessel
container and every game in another one, and both are relaunches of
Steam's sandbox: `srt-client-container` runs outside the container and
starts the client's `pressure-vessel-wrap` and the
`steam-runtime-launcher-service` (`LaunchAlongsideSteam.Instance<pid>`),
which runs each game's `pressure-vessel-wrap` (scout-on-soldier, soldier,
sniper), all in Steam's sandbox (`bin/client-container.c`
`launcher_service_manager_start`). In Flatpak mode pressure-vessel keeps a
container's loader cache at one fixed path, `$XDG_RUNTIME_DIR/
pressure-vessel/ldso` (`pressure-vessel/runtime.c`
`pv_runtime_adverb_regenerate_ld_so_cache`, `bind_runtime_ld_so`): the
runtime copy's `etc/ld.so.cache` is a symlink to `…/ldso/ld.so.cache`;
before each container `bind_runtime_ld_so` replaces `ld.so.cache` and
`runtime-ld.so.cache` there with links to the new runtime's cache
(`pv_runtime_symlinkat`: `rm -rf`, then `symlinkat`), and the container's
`pv-adverb --regenerate-ld.so-cache` renames a new cache over
`ld.so.cache` (`pressure-vessel/adverb.c` `regenerate_ld_so_cache`).
pressure-vessel assumes the runtime dir is shared between its own sandbox
and the sub-sandbox ("we can assume it's shared between our current
sandbox and the game's subsandbox", `bind_runtime_ld_so`), and in Flatpak
it is: every instance that is not `--sandbox` gets the per-app
`xdg-run` directory at `/run/user/<uid>` (`common/flatpak-run.c`
`flatpak_instance_ensure_per_app_xdg_runtime_dir`, the `--bind` after
`if (!sandboxed)`), and so does flatnix (§5.3). So all containers of one
Steam session share one `ld.so.cache` file. The first game's container
replaces the client container's cache with the game runtime's (soldier);
the next `steam-runtime-launch-client` that the client runs (in the
client container, with the client runtime's binaries) resolves its
libraries through the soldier cache and dies in the loader
(`libffi.so.7: cannot open shared object file`): only the first game of a
Steam session started, and any other instance of Steam's profile that ran
pressure-vessel (a second `flatnix-run --profile`) did the same. Outside
Flatpak pressure-vessel uses a per-container tmpfs (`/var/pressure-vessel/
ldso`, runtime.c `MUTABLE_LDSO_DIR_NORMAL`), so one cache per container is
its own model; the shared path is a consequence of the Flatpak mode.
Flatpak itself behaves exactly as flatnix did: a Flathub Steam that uses
the client container hits the same path (not verified with a real
Flathub Steam; the source says so).

*Change.* For a relaunch with `usr-fd`, when the tree's `etc/ld.so.cache`
or `etc/ld.so.conf` is a symlink to an absolute path strictly below a
subdirectory `D` of `/run/user/<uid>` (no empty, `.`, `..` or hidden
component, which also keeps out `.flatpak`, `.flatnix`, `.dbus-proxy`),
flatnix-spawn copies the caller's `D` as the caller sees it at that moment
(looked up in its root with `RESOLVE_IN_ROOT`, no links followed; its
symlinks and regular files, at most 64 entries and 16 MiB) into the new
instance's private directory (`$XDG_RUNTIME_DIR/.flatpak/<id>-private/
ldso-<n>`, removed with the instance) and binds it read-write at
`/run/user/<uid>/D`. The relaunch sees what the caller prepared for it,
its pv-adverb writes its own cache there, and later containers, the
caller or other instances cannot replace it. A missing `D` changes
nothing. When an entry vanishes or changes type during the copy, or an
entry the tree's links name (following links between entries of `D`,
`ld.so.cache` → `runtime-ld.so.cache`) is missing from it, the copy is
taken again, at most 3 times; this is another pressure-vessel resetting
the shared `D` for its own container at the same moment
(`pv_runtime_symlinkat`: `rm -rf`, then `symlinkat`), which Flatpak's
shared directory suffers from too. After the third try the last copy is
used, with a warning.

The bind is used only when bwrap is bubblewrap 0.12 or later and not
setuid (`bwrap --version`, run once per such relaunch); otherwise
flatnix-run warns ("bubblewrap 0.12 or later is needed to make it
private") and the relaunch shares `D` with its caller, as before this
change (bug: only the first game of a Steam session starts).

*Risk.* None to confinement with bubblewrap 0.12 or later: the relaunch
sees less shared state, not more (a private copy of data the caller could
already write into the shared directory, mounted only into the
relaunch). One fact needs care: this is the only mount whose
*destination* lies in a directory the caller can write (the shared
`xdg-run`; every other runtime-dir item is mounted under `/run/flatpak`
and linked). flatnix-spawn looks `D` up in the caller's view without
following links, but bwrap looks the destination up again later, and the
caller can replace `D` (or a parent) with a symlink in between, or simply
have done so already in the shared directory while seeing its own
private copy as a relaunch. bubblewrap 0.12 and later resolve every
destination inside the new root (`openat2` `RESOLVE_IN_ROOT`) and refuse
to mount on a symlink ("Can't mount on symlink destination"), so the
worst a caller gets is a failed relaunch of its own, or the copy at
another place inside the relaunch's own root. bubblewrap before 0.12
follows such a link from its setup root, where the host is at
`/oldroot` (GHSA-pxhw-h44j-8pfx): the copy, whose entries the caller
chose, would be mounted over a host path such as `/tmp/.X11-unix`, and a
later bind whose source is that host path (the X11 socket, the document
portal) would follow the caller's link: a sandbox escape. So the launcher
checks the version and refuses the bind on an older or setuid bwrap
(setuid builds exist only before 0.12, and the modules refuse a setuid
bwrap anyway). nixpkgs 26.05 ships 0.12.0, unstable 0.13.1; only an
end-of-life nixpkgs pin or a `bubblewrap` override is older.
Compatibility risk: a program that relies on a
relaunch and its caller (or two relaunches) writing to each other through
`D` after the start no longer sees those writes in `D`. Only a directory
that a custom `/usr` names as its loader-cache location is affected; the
rest of the runtime dir (sockets, `pressure-vessel` files other than
`ldso`, Wayland, PulseAudio, D-Bus) stays shared.

*Default, who is affected.* Always on, no option: it applies only to
relaunches with a `usr-fd` whose loader cache points into the runtime dir,
which in practice means pressure-vessel's containers (Steam with
`apps.steam.spawn = "all"`), and only with bubblewrap 0.12 or later.
Other apps and sandbox-mode sub-sandboxes see no change.

*How to decide, recommended configuration.* Nothing to configure. Use
bubblewrap 0.12 or later (the default of every supported nixpkgs); with
an older one Steam keeps the bug and flatnix-run says so. A user
who suspects it can see the private copy in the relaunch's
`/proc/<pid>/mountinfo` (a bind at `/run/user/<uid>/pressure-vessel/ldso`)
and `FLATNIX_DEBUG=1` logs "private loader-cache directory".

*Evidence.* `vm-fhs-libs` "two runtimes, one ld.so cache path": a
long-running relaunch (runtime a, the client container) regenerates its
`ld.so.conf` and cache with ldconfig as pv-adverb does; the caller resets
the directory as `bind_runtime_ld_so` does before each game; game 1
(runtime b) does the same and keeps running while game 2 (runtime a)
starts and regenerates; later programs in the client and in game 1 must
still `dlopen` and `dlmopen` their runtime's library through their own
cache with the FHS root's Nix glibc loader (as pressure-vessel runs it),
and the caller's shared directory must still hold only the links. It
failed before this change and passes with it. Unit tests:
`relaunch::tests::loader_cache_dirs_in_the_runtime_dir` (path rules,
copy, links not followed, missing directory, a copy lacking a named
entry taken again, a vanished entry) and `bwrap_version_gate`. The
bubblewrap behaviour: bubblewrap NEWS 0.12.0 (GHSA-pxhw-h44j-8pfx) and
`bubblewrap.c` 0.13.1 ("Can't mount on symlink destination").

**B. The caller's `DISPLAY` and `WAYLAND_DISPLAY` win in a relaunch.**

*Problem.* A launch option `gamescope -W 2560 -H 1440 -f -- %command%`
runs gamescope in Steam's sandbox; gamescope starts its own Xwayland on
`:1` (the session's is `:0`) and listens on its own Wayland socket in
`$XDG_RUNTIME_DIR`, and gives its child `DISPLAY=:1` and
`WAYLAND_DISPLAY=gamescope-0`. `%command%` is pressure-vessel, whose
`steam-runtime-launch-client --pass-env-matching=*` sends its whole
environment with the relaunch request (`pressure-vessel/wrap-flatpak.c`
`get_subsandbox_adverb`) and leaves `DISPLAY` to "inherit from the
sub-sandbox environment" (`wrap.c`, `_srt_env_overlay_inherit`).
flatnix treated `DISPLAY` and `WAYLAND_DISPLAY` as fixed variables and set
the session's after the caller's: the game opened on the session's X
server and gamescope stayed empty (no fullscreen, no cursor grab).

What Flatpak does (`flatpak run` for a relaunch): the portal puts the
caller's variables into `--env-fd` (`portal/flatpak-portal.c`
`handle_spawn`, "Let the environment variables given by the caller
override the ones from extra_args"), `flatpak run` applies them to the
payload environment (`flatpak_run_apply_env_vars`, `common/flatpak-run.c`
3592) and then sets up the sockets from its own environment (the
instance's `run-environ`): `flatpak_run_add_x11_args`
(`common/flatpak-run-x11.c` 262-270) **overwrites** `DISPLAY` with the
session's when the session's socket file exists (a local X server;
otherwise the caller's value stays), and `flatpak_run_add_wayland_args`
(`common/flatpak-run-wayland.c` 314-320) only replaces a `WAYLAND_DISPLAY`
when the *session's* name is unusual, so the caller's `gamescope-0`
**stays**, and its socket is in the shared per-app runtime dir. So Flatpak
keeps the caller's Wayland display but, with a local session X server,
not its X display; whether a Flathub Steam runs an X11 game inside a
nested gamescope therefore depends on the game using Wayland (not verified
with a real Flathub Steam).

flatnix also lost the session's `WAYLAND_DISPLAY` in every relaunch: the
fixed set was *removed* after the caller's variables, and the Wayland
set-up, like Flatpak's, leaves a usual name (`wayland-1`) to the inherited
value, so a relaunch had the Wayland socket but no variable naming it. The
fixed set now keeps the value it had before the caller's variables (the
host allowlist and the profile's `[Environment]`, as in a fresh launch).

*Change.* After the socket set-up, a relaunch takes the caller's
`WAYLAND_DISPLAY` when Wayland is granted to it (as Flatpak, which keeps
it also when the session has no Wayland socket, an X11 session, and
unsets it without the grant; a deviation only in that flatnix takes a
plain name in the runtime dir, no path or hidden name), and the caller's
`DISPLAY` (a deviation: Flatpak keeps it only when the session's display
has no socket file) when X11 is granted to it and the value parses. A
variable the caller also lists in `--unset-env` is not taken.
`XAUTHORITY` stays flatnix's filtered file (only the session display's
cookie; a nested Xwayland such as gamescope's needs none) and
`WAYLAND_SOCKET` is never taken. No mount, socket or namespace is added.

*Risk.* The variables only choose which server the payload tries; what it
can reach is unchanged and equals the caller's:
* a caller-supplied `DISPLAY` reaches no X server unless the relaunch's
  profile (which is the caller's own) has X11: without the X11 grant the
  value is dropped, and the relaunch's `/tmp/.X11-unix` is flatnix's tmpfs
  with at most the session's socket;
* an X server's abstract socket `@/tmp/.X11-unix/X<n>` is reachable only
  with `shared=network` (the host's network namespace, as for the caller)
  and only where Landlock's abstract-socket scope does not apply. The scope
  is decided as for a fresh launch from the session's `DISPLAY`
  (wayland-only.md §3.3), never from the caller's, so a caller cannot
  lift it; when it applies, the caller's nested X server (created in the
  caller's Landlock domain) is refused (`EPERM`), and so is any other
  host X server;
* a caller-supplied `WAYLAND_DISPLAY` names a socket in the per-app runtime
  dir that the caller and any instance of the app already share; hidden
  names (`.flatpak`, `.flatnix`, ...) and paths are refused, so it cannot
  name the raw host compositor socket, which no instance sees. The
  relaunch's own `wayland-0` stays its own security-context socket.
So a relaunch connects to the caller's nested server instead of the
session's only where the caller itself can; it never reaches a display the
caller cannot.

*Default, who is affected.* Always on for relaunches; only callers that
pass a `DISPLAY` or `WAYLAND_DISPLAY` that differ from the session's see a
difference (pressure-vessel under gamescope or another nested
compositor). `flatpak-spawn` without `--sandbox` passes no environment
unless asked (`--env=`), so its relaunches keep the session's display.

*How to decide, recommended configuration.* Nothing to configure. A
nested X server inside the app's sandbox (gamescope's Xwayland) reaches a
relaunch only through its abstract socket, so it needs `shared=network`
(Flathub's Steam has it) and no Landlock abstract-socket scope (Steam with
`apps.steam.x11 = "flatpak"` and a local session `DISPLAY` gets the
signal scope only). Without the network the relaunch gets `DISPLAY=:1` but
cannot connect: use the nested Wayland socket, or run gamescope outside
Steam (as a wrapper around Steam itself).

*Evidence.* `vm-steam-fhs` "relaunch under a nested display server":
Steam's sandbox runs fake servers (abstract and path X socket on `:43`, a
Wayland socket `vmtest-nested-0` in the runtime dir) and the host a fake X
server on `:42` as the session's; a relaunch whose caller passes `DISPLAY=:43`,
`WAYLAND_DISPLAY=vmtest-nested-0`, a foreign `XAUTHORITY` and
`WAYLAND_SOCKET` reaches both nested servers and keeps flatnix's
`XAUTHORITY`; a relaunch without them reaches `:42` and has the
session's `WAYLAND_DISPLAY`. It failed before this change (the relaunch
got `:42` and no `WAYLAND_DISPLAY` at all). Unit test:
`relaunch::tests::caller_display_wins_only_for_granted_sockets` (no X11
grant: no `DISPLAY`; no Wayland grant: the session's stays; Wayland
granted without a session socket: the caller's; unset by the caller:
not taken; unusable values ignored).

---------------------------------------------------------------------------
## 6. zypak: Chromium and Electron keep their own sandbox

### 6.1 Package

`packages.<system>.zypak` (`zypak/package.nix` in the flake): upstream zypak at
a pinned release, built with its Makefile against `dbus` and `libsystemd`
(C++20; the `nickle` submodule is fetched separately). Outputs
`bin/zypak-helper`, `bin/zypak-sandbox`, `bin/zypak-wrapper` (its
`#!/usr/bin/bash` patched to the store bash) and
`lib/libzypak-preload-*.so`, plus flatnix's entry into it (§6.2,
`zypak/flatnix-zypak-exec.c`, GPL-3.0-or-later): `bin/flatnix-zypak-launch`
and `lib/libflatnix-zypak-exec.so`. Two patches (§12) make zypak work
with binaries built against glibc ≥ 2.33 and with nixpkgs' Electron. Licence BSD-3-Clause: permissive and
compatible with GPL-3.0-or-later; flatnix copies no zypak code into its own
sources, and any patch flatnix carries is offered upstream under zypak's
licence. No zypak patch is needed for the bus name (D1).

### 6.2 Launch

For a group whose policy is `zypak` (§6.4) the builder:

* adds `zypak` to the group's closure (`exportReferencesGraph`);
* writes the profile field `command.wrapper = ["<zypak>/bin/flatnix-zypak-launch"]`
  (the design said `zypak-wrapper`; see below and §13): the launcher puts
  it in front of the command when the resolved command is one of the
  group's `binaries` (the same rule as `extraArgs`, profile-schema.md §2).
  `flatnix-zypak-launch` runs the command with flatnix's exec hook in
  `LD_PRELOAD`; when the wrapper script finally execs the Chromium binary,
  the hook turns that into `zypak-helper host - <binary> <args>` (with
  `ZYPAK_BIN`/`ZYPAK_LIB`), which sets `LD_PRELOAD` to zypak's host
  libraries and execs the binary;
* `ZYPAK_SANDBOX_FILENAME` names the package's setuid helper: the builder
  writes the file name of the helper it found (§6.5; recognised by its
  signature, whatever its name) into the profile unless it is zypak's
  default `chrome-sandbox`; without one the hook takes it from
  `CHROME_DEVEL_SANDBOX`, which nixpkgs' wrappers set. zypak's preload then reports
  that helper as setuid root and redirects its exec to `zypak-sandbox`,
  which turns each child launch into a `Spawn`;
* does **not** add `ELECTRON_DISABLE_SANDBOX` or `--no-sandbox` (layers
  `nix-electron:*`/`nix-chromium:*` are replaced by `nix-zypak:<why>`);
* sets `options.spawn = "sandbox"` (or keeps an explicit `"all"`); leaves
  `ZYPAK_SPAWN_LATEST_ON_REEXEC` unset.

zypak documents that it must be called on the ELF binary, while nixpkgs
starts Chromium and Electron through shell wrappers. Calling it on the
wrapper cannot work: zypak's host preload unsets `LD_PRELOAD` when the
wrapper shell starts, and element-desktop's wrapper overwrites
`LD_PRELOAD` itself. Rather than parse wrapper scripts at build time,
flatnix hooks the wrapper's final `exec` (§13).

### 6.3 What it looks like inside

The browser/Electron main process runs in the normal flatnix sandbox
(seccomp: Flatpak's filter only). Every renderer, utility and GPU process
runs in a sub-sandbox (§5.2): own pid namespace (child of the browser's),
own network namespace (`NO_NETWORK`; only `lo`), no `$HOME` content, no
`~/.var/app`, no D-Bus, no display socket, `/dev/dri` only for the GPU
process; and Chromium's own seccomp-bpf policy stacked on Flatpak's filter
(`Seccomp_filters: 2` in `/proc/<pid>/status`). Chromium believes it uses
the setuid sandbox with pid and network namespaces (`SBX_CHROME_API_PRV`,
`SBX_PID_NS`, `SBX_NET_NS`); zypak's stub chroot helper stands in for the
chroot, which the sub-sandbox's own mount namespace replaces.
`chrome://sandbox` shows Layer 1 "SUID Sandbox: Yes", PID and network
namespaces Yes, Layer 2 "Seccomp-BPF sandbox: Yes" (with TSYNC), and
"You are adequately sandboxed." (verified in `vm-zypak`, §13).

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
| `zypak` | flatnix sandbox + Chromium's sandbox through zypak and Spawn. Requires Spawn, `spawn.available` (evaluation error otherwise, e.g. with `services.flatpak.enable` and no `interceptFlatpakPortal`; never a silent downgrade) |
| `disabled` | flatnix sandbox, Chromium's sandbox switched off: v1 behaviour (`ELECTRON_DISABLE_SANDBOX=1` / `--no-sandbox`) |
| `unsandboxed-app` | the package is **not** wrapped (build-time passthrough, reason `chromium-own-sandbox`), so Chromium's namespace sandbox works on the host; the report marks it `CHECK` |

Defaults, per owner decision:

| phase | `browsers` | `electron` |
|---|---|---|
| until `vm-zypak` passes | `unsandboxed-app` | `disabled` |
| afterwards | `if spawn.available then "zypak" else "unsandboxed-app"` | `if spawn.available then "zypak" else "disabled"` |

`spawn.available`, not `spawn.enable` (§2.4): with `services.flatpak.enable`
and no `interceptFlatpakPortal` Spawn is off, so browsers are left
unwrapped and Electron apps run with Chromium's sandbox off, without an
error; the Spawn-off warning has a bullet for each kind left automatic,
and the report's `CHECK` lines say that zypak needs Spawn and what Spawn
is (`spawn.status`). Standalone Home Manager cannot see a host Flatpak
at evaluation time: apps there are built in zypak mode, and if activation
then finds a host portal, its warning says that they cannot start their
sandboxed child processes and how to switch them to `unsandboxed-app` /
`disabled`.

Firefox and other Gecko apps (§6.5) are not affected: they stay wrapped
(Firefox keeps its seccomp-bpf layer and file broker inside flatnix; it
loses its chroot and namespaces, as on Flathub, unless the user sets the
opt-in `apps.<name>.allowUserNamespaces`, README "Firefox-based browsers").
The report gets a `NOTE` for Gecko groups saying so. The engine detection
only words that `NOTE`: it never turns the option on.

### 6.5 Detection (build time, per group)

No package, program, helper or app names: the engine is recognised by
names its own code reads (`lib/mkprofile/flatnix_mkprofile/engine.py`),
found in the `.rodata` of the programs the group runs by the scanner that
also finds desktop components (architecture.md 5.1.1): the group's
executables and the `Exec` targets of its entries, the programs their
wrapper scripts and binary wrappers exec (bounded chain), and, when no
Chromium host is found that way, the programs of at least 16 MiB in the
group's own outputs whose file name a program of that chain names after a
`/` (vendor builds start their binary from a script by a relative path:
`"$HERE/brave"`, `"$VSCODE_PATH/codium"`). Shared libraries never count.

A wrapper script execs a store path that it has in command position: at
the start of a line or of a command, after `exec` and its options, quoted
or not. A path it only names (`export PUPPETEER_EXECUTABLE_PATH=/nix/store/…`,
`--browser /nix/store/…`) is not a program the group runs. A binary
wrapper execs the first argument of the `makeCWrapper` command that
makeBinaryWrapper embeds in it. Without that command, every store path
that is a C string of its own counts (the `execv` target), not the value in
a `NAME=value` string; the values it passes to `setenv()` look the same
and count as well. The setuid helper is
the exception: any program the chain names counts, because nixpkgs'
wrappers name it in `CHROME_DEVEL_SANDBOX` and a wrong file name only makes
Chromium stop. The signals can be forged; architecture.md §1 says what that
gives a malicious package.

| signature | meaning |
|---|---|
| `CHROME_DEVEL_SANDBOX` and `SBX_CHROME_API_PRV` in a program | Chromium's setuid-sandbox host: the code zypak stands in for. Kind `electron` if the program also reads `ELECTRON_DISABLE_SANDBOX`, else `chromium` (the `browsers` setting) |
| `SBX_CHROME_API_PRV` without `CHROME_DEVEL_SANDBOX` | the setuid helper itself: the first one the exec chain reaches (nixpkgs' wrappers name it in `CHROME_DEVEL_SANDBOX`), else one next to the host; its file name selects `ZYPAK_SANDBOX_FILENAME` |
| `XRE_GetBootstrap` in a program | Gecko (the entry point every Gecko program resolves in `libxul`, which it loads with `dlopen`): report `NOTE` only |

A Flathub `base` of `org.chromium.Chromium.BaseApp` or
`org.electronjs.Electron2.BaseApp` still decides the kind of a matched app
(layer reason `base`; otherwise `program`).

Checked against the pinned nixpkgs (programs as installed; vendor builds
from their `.deb`/tarball, which nixpkgs only repackages):

| package | detected | host program / helper |
|---|---|---|
| chromium 159, ungoogled-chromium 158 | chromium | `chromium-unwrapped/libexec/chromium/chromium` (exec chain) / `__chromium-suid-sandbox` |
| brave 1.100 | chromium | `opt/brave.com/brave/brave` (own outputs) / `chrome-sandbox` |
| google-chrome 159, microsoft-edge 158, vivaldi 8.3 (`.deb`) | chromium | `chrome`, `msedge`, `vivaldi-bin` / `chrome-sandbox`, `msedge-sandbox`, `vivaldi-sandbox` |
| electron 45, element-desktop, signal-desktop, obsidian, bitwarden-desktop | electron | `electron-unwrapped/libexec/electron/electron` (exec chain) / `chrome-sandbox` |
| vscodium 1.143; vscode 1.150, slack 4.53 (vendor archives) | electron | `lib/vscode/codium` (own outputs), `code`, `slack` / `chrome-sandbox` |
| firefox 162, firefox-esr 153, librewolf, thunderbird, tor-browser, mullvad-browser | gecko | the Gecko program (`lib/firefox/firefox`, ...) |
| Qt WebEngine (qtwebengine 6, angelfish, qutebrowser, calibre, anki, nextcloud-client) | no | host code in `libQt6WebEngineCore` only, no setuid helper |
| epiphany, webkitgtk, telegram-desktop, gnome-text-editor, gedit, nautilus, evince, gimp, inkscape, krita, blender, audacity, libreoffice, vlc, mpv, kate, dolphin, konsole, okular, keepassxc, alacritty, zed-editor, steam | no | |

Qt WebEngine apps are deliberately not Chromium apps here: their host code
is in a library (it never counts) and Qt WebEngine ships no setuid helper,
so zypak, which stands in for that helper, has nothing to replace. They
keep whatever Qt WebEngine does without user namespaces. The crashpad
handlers carry no signature. CEF apps (`libcef`, `ZYPAK_CEF_LIBRARY_PATH`)
are out of scope until one is needed.

The manifest's group field `engine` gives the evidence (signature, exec
chain, helper); `innerSandbox` per group is `"zypak"`, `"disabled"` or
absent; `chromiumKind` `"chromium"`, `"electron"` or absent; `gecko` `true`
or absent. The package-level field `chromiumSandbox` still lists the
`chrome-sandbox` files found (report `CHECK` when no group handles them).

---------------------------------------------------------------------------
## 7. FHS mode and Steam

### 7.1 Why the package's own launcher cannot run

`steam` (and every `buildFHSEnv` package) is a script that execs
**bubblewrap** with an FHS root. Inside flatnix bwrap cannot create a user
namespace (`--disable-userns`, seccomp), and allowing it would let the app
rearrange its own mounts and replace `/.flatpak-info` in a new namespace
(the reason Flatpak disables it). So flatnix builds the FHS root in its own,
single bwrap and never runs the package's script.

### 7.2 Detection and inputs (evaluation time, no IFD)

A package is an FHS package if it has `passthru.fhsenv` and `passthru.args`
(set by `build-fhsenv-bubblewrap/default.nix`), or `passthru.flatnixFhs`.
`mkWrapFn` passes into the wrapper spec:

```nix
fhs = {
  rootfs = "${pkg.fhsenv}";                   # the FHS tree (usr, lib*, bin, sbin, etc, …)
  runScript = toString (pkg.args.runScript or "bash");
  multiArch = pkg.fhsenv.isMultiBuild or false;
  privateTmp = pkg.args.privateTmp or false;
  extraBwrapArgs = pkg.args.extraBwrapArgs or [ ];   # translated, never applied verbatim (§7.4)
  extraPreBwrapCmds = pkg.args.extraPreBwrapCmds or "";  # never run; reported
};
```

and adds `rootfs` and `runScript` to `exportReferencesGraph`. The group's
closure is that of `rootfs` + `runScript` + the init script (§7.3) + the
usual tools; the package's own bwrap script and `bubblewrap` are not in
it. The wrapper's `bin/<name>` runs `flatnix-run --profile P -- <init> "$@"`.

### 7.3 The root (replaces nixpkgs' `bwrapCmd`)

Profile section `fhs` (interfaces.md §6.3); the launcher emits, in place of
step A's `/bin/sh` and `/usr/bin/env` shims (architecture.md §6.3):

| nixpkgs FHS bwrap | flatnix FHS mode |
|---|---|
| `--bind /nix /nix` | only the closure (I5 unchanged) |
| each top-level entry of `rootfs` except `etc`: `--ro-bind` or `--symlink` | same |
| `rootfs/etc/*` except `fonts`, `ssl`: `--ro-bind`/`--symlink` into `/etc` | same, except the names flatnix synthesizes (`passwd`, `group`, `nsswitch.conf`, `machine-id`, `hosts`, `resolv.conf`, `host.conf`, `gai.conf`, `localtime`, `timezone`, `os-release`, `fonts`, `ssl`, `pki`, `ca-certificates`, `asound.conf`, `alsa`, `ld.so.conf`, `ld.so.cache`), which keep flatnix's content |
| host `/etc` at `/.host-etc` and links for `static`, `nix`, `shadow`, `sudoers`, `pam.d`, `profiles`, … | **dropped**: no host `/etc` beyond flatnix's synthesized set (§6.3 B, I5) |
| every other host top-level directory `--bind` (`/home`, `/mnt`, …) | **dropped**: the profile's filesystems decide |
| `--dev-bind /dev /dev`, `--proc /proc` | flatnix's `/dev` per `devices`, its `/proc` |
| `--tmpfs /etc` (writable) + `container-init` writing `/etc/ld.so.conf` and running `ldconfig` | `/etc/ld.so.conf` by `--ro-bind-data` (container-init's list, which includes `/run/opengl-driver{,-32}/lib`); `--tmpfs /run/flatnix/fhs` (writable, stays writable after `--remount-ro /`); `/etc/ld.so.cache` → `/run/flatnix/fhs/ld.so.cache` |
| `--tmpfs <glibc>/etc`, links `ld.so.conf`/`ld.so.cache` → `/etc/…`, `--ro-bind <glibc>/etc/rpc`, `--remount-ro <glibc>/etc` (64- and 32-bit glibc) | same, for every `glibc-<ver>` store path in the closure that has `etc/rpc` (the builder lists them in `fhs.glibcEtc`). The only mounts onto store subpaths; read-only after setup; the VM invariant checker gets this exception |
| `--symlink <realInit> /init`; `container-init` → `/init` → `source /etc/profile; exec runScript` | init script in the wrapper output: `<glibc ldconfig> -f /etc/ld.so.conf -C /run/flatnix/fhs/ld.so.cache 2>/dev/null; . /etc/profile; exec <runScript> "$@"` (the 32-bit `ldconfig` when `multiArch`, as nixpkgs does). No static helper is needed: the environment is allowlisted, so no `LD_PRELOAD` can break the first dynamic exec (the reason nixpkgs uses a static `container-init`) |
| `--tmpfs /tmp` (privateTmp) | flatnix's per-app `/tmp` (Flatpak semantics) |
| `--chdir "$(pwd)"`, `--die-with-parent`, `unshare*` options | ignored; flatnix's namespaces and cwd rules apply |
| X11 socket and Xauthority guessing | flatnix's X11 handling (§6.9) |

`PATH`, `XDG_DATA_DIRS` and friends come from the root's `/etc/profile`,
sourced by the init script; flatnix's §6.6 defaults for them are not set in
FHS mode. Read-only root, `$HOME` handling, the instance, proxy, Wayland
and seccomp are unchanged.

### 7.4 `extraBwrapArgs`, `extraPreBwrapCmds`

They are Nix-configuration strings, but they were written for a sandbox
that binds the whole host. flatnix never applies them verbatim. Known
forms are translated: `--bind[-try]`/`--ro-bind[-try] SRC DEST` become
`extraBinds` entries subject to their validation (architecture.md §6.11),
except Steam's `--bind /etc/zoneinfo /usr/share/zoneinfo` (flatnix already
binds the zone database there) and `--bind-try /tmp/dumps /tmp/dumps`
(dropped: host `/tmp` is not shared). Everything else, and every
`extraPreBwrapCmds`, is dropped and listed in the manifest
(`fhs.dropped`); the report marks the group `CHECK`.

### 7.5 Steam's permissions

App ID `com.valvesoftware.Steam` (alias `steam` → that ID, corroborated by
the DB `command` `steam`). Flathub's entry, through the usual layers:

| Flathub | flatnix |
|---|---|
| `shared=ipc;network`, `sockets=x11;wayland;pulseaudio` | as is with the user's `apps.steam.x11 = "flatpak"`; under the default X11 policy (`wayland-preferred`, wayland-only.md §2) `x11` becomes `fallback-x11`, so on a Wayland session the X11-only Steam client gets no `DISPLAY` and its start-up check stops (seen in `vm-steam-fhs`) |
| `devices=all` | `--dev-bind /dev /dev` (controllers: `hidraw*`, `input/*`, `uinput` need `hardware.steam-hardware.enable`'s udev rules on the host, as for any Steam) |
| `features=bluetooth;devel;multiarch;per-app-dev-shm` | seccomp `devel-multiarch-bluetooth` (pre-generated); per-app `/dev/shm` (pressure-vessel wants it for the overlay) |
| `persistent=.` | `~/.var/app/com.valvesoftware.Steam` is the app's home: Steam's library starts there, as with Flathub's Steam |
| `filesystems=/mnt;/media;/run/media;/run/udev:ro;xdg-pictures:ro;xdg-music:ro;xdg-run/pipewire-0:ro;…` | as is (extra libraries on `/mnt`, `/media`, `/run/media`) |
| `[Environment]` values with `/app`, `/usr` (`PATH`, `PYTHONPATH`, `GST_PLUGIN_SYSTEM_PATH`, `XDG_*_DIRS`, `STEAM_EXTRA_COMPAT_TOOLS_PATHS`) | dropped by the layout filter; the FHS `/etc/profile` sets the real ones |
| `sessionBus` `com.steampowered.*: own`, notifications, power, screensaver; `systemBus` UDisks2, UPower | as is |
| extensions GL32, Compat.i386, codecs | host `/run/opengl-driver-32` and its closure (needs `hardware.graphics.enable32Bit`; the module warns if a multiarch FHS app is wrapped without it); the FHS root's 32-bit libraries |

Profile additions for Steam: `fhs` section; `spawn = "all"` (pressure-vessel
relaunches with `usr-fd`) comes from the user's `apps.steam.spawn` (§5.1),
raw `x11` from the user's `apps.steam.x11`. `nix-overrides.json` gets no Steam entry
unless a test shows one is needed.

Data and coexistence: a Flathub Steam installed next to it shares
`~/.var/app/com.valvesoftware.Steam` by design (same app ID, architecture.md
§7). A host Steam library in `~/.local/share/Steam` is not visible; users
move it or grant it (`apps.steam.permissions = [ "--filesystem=~/.local/share/Steam" ]`).
The README documents both.

### 7.6 Steam's helpers

* **pressure-vessel** (Steam Linux Runtime, needed by Proton ≥ 5.13 and
  native games that ask for it): Flatpak mode (§1.3), one relaunch Spawn
  per game with `usr-fd`, `EMPTY_APP`, `SHARE_PIDS` → §5.3. Untestable
  offline (the runtime is downloaded); see §10.4.
* **Legacy scout runtime** (`LD_LIBRARY_PATH` runtime, native games,
  older Proton): runs inside the Steam sandbox, no Spawn.
* **steamwebhelper** (Steam's CEF UI): Chromium-based and downloaded by
  Steam. Its own sandbox cannot use user namespaces inside flatnix. Whether
  Valve's launcher falls back by itself or needs Steam's `-no-cef-sandbox`
  option is **[unverified]**; if it needs the option, the builder adds it
  for `com.valvesoftware.Steam` through `command.extraArgs`, and the report
  says that the CEF sandbox is off. zypak cannot be applied to a binary
  that Steam launches itself.
* **Games and Proton** run in the Steam sandbox (or a relaunch instance)
  with Steam's permissions, as on Flathub.

### 7.7 `steam-run` and other FHS launchers

`steam-run` has no desktop entry (passthrough `no-gui-entry`) and its job
is to run arbitrary host binaries, which a sandbox without home access
cannot do usefully; it stays in the built-in excludes. It can be wrapped
explicitly (`extraPackagesToWrap` / `wrapPackage { force = true; … }`),
then runs in FHS mode with the strict profile plus what the caller grants
(used by `vm-steam-fhs`, §10.3). FHS mode is generic: an FHS GUI app that
is not excluded (previously it was wrapped and failed in the nested bwrap)
now works. `lutris`, `heroic`, `bottles`, `itch` stay excluded until each
has a profile check and a VM test; their excludes entries will say so.

### 7.8 Removing Steam from the excludes

`steam` (and `steam-fhsenv`) leave `lib/data/excludes.json` in the same
change that makes `vm-steam-fhs` and the relaunch tests of `vm-spawn` pass.
Until then the module's warning about excluded launchers stays.

Steam stays sandboxed whether Spawn is available or not: nothing about
its wrapping reads `spawn.available`, and no per-app Spawn value is built
in. Its relaunches (`apps.steam.spawn = "all"`, which the user sets) need
Spawn to be available. With `services.flatpak.enable` and neither
`interceptFlatpakPortal` nor `spawn.enable` set, Spawn is off (§2.4): Steam
is still wrapped and starts in its sandbox, but its Spawn calls fail, so
pressure-vessel cannot start its containers (no game on the Steam Linux
Runtime, i.e. no Proton game, starts) and `steam-runtime-check-requirements`
fails its Flatpak sub-sandbox check ("requires a working D-Bus session bus
and flatpak-portal service"). `steam.sh` stops on that check's
requirements-not-met status, so Steam is expected to show that message and
exit before the client starts [unverified: `vm-steam-fhs` runs with Spawn
on]. The report marks Steam
(`CHECK: Spawn access all but Spawn is off`) and §2.4's warning covers it
(apps that start processes through Spawn). The fix is
`security.flatnix.spawn.interceptFlatpakPortal = true`.

---------------------------------------------------------------------------
## 8. Interface changes (summary; details in interfaces.md §6)

* launcher crate: new binary `flatnix-spawn`; library module `spawn`
  (request parser, identity checks, narrowing, expose checks); `run` gains
  sub-instance construction, the FHS root, `command.wrapper`, instance
  records and `FLATNIX_INSTANCE_ID` in `run-environ`.
* profile (schemaVersion stays 1; new optional fields): `options.spawn`,
  `command.wrapper`, `fhs`.
* manifest: `innerSandbox` per group, `fhs` (dropped args), reason
  `chromium-own-sandbox`.
* module: `security.flatnix.spawn.{enable,interceptFlatpakPortal,defaultAccess,maxInstances,flatpakPortalPackage,realFlatpak}`,
  `security.flatnix.chromiumSandbox.{browsers,electron}`,
  `apps.<name>.{spawn,chromiumSandbox}`, `security.flatnix.fhs.enable`.
* flake: `packages.<system>.zypak`; checks `spawn-units`, `vm-spawn`,
  `vm-zypak`, `vm-steam-fhs`.

---------------------------------------------------------------------------
## 9. Threat model

### 9.1 Actors and boundaries

* **Caller**: a flatnix sandbox calling Spawn. Untrusted: every byte of the
  D-Bus call (cwd, argv, fds, envs, flags, options, fd contents and the
  objects they reference), and any file it can write.
* **Sub-instance payload**: untrusted (a compromised renderer, a game).
* **Trusted computing base** (host): flatpak-portal, `flatnix-spawn`, the
  launcher, bwrap, xdg-dbus-proxy, the Nix configuration, `run-environ`,
  instance directories and records (written by the launcher; not reachable
  from any sandbox).
* **Out of scope** (as in architecture.md §1): other host processes of the
  same user, and what a caller could already do with its own permissions.

### 9.2 Goals and invariants

| # | invariant |
|---|---|
| I9 | A sandbox-mode sub-instance is a subset of its caller's recorded permissions in every dimension (§5.4); a relaunch never exceeds a fresh launch of the caller's profile. |
| I10 | No host-side flatnix component runs a program the caller names. Host code runs only fixed store paths: the launcher's bwrap, the proxy, and (pass-through, non-flatnix callers only) the configured real `flatpak`. The caller's argv runs only inside a sub-instance. |
| I11 | Caller data never reaches a host process's environment, an option position of any command line, or a host path lookup that is not confined by `RESOLVE_IN_ROOT`/`RESOLVE_BENEATH` and `O_NOFOLLOW`. |
| I12 | Spawn fails closed: a failed check means no sub-instance and exit 125 (request) or 126 (setup). There is no fallback to broader permissions, to the real flatpak for a flatnix caller, or to unsandboxed execution. |
| I13 | Callers that are not flatnix instances are passed to the real flatpak with argv, envp and fds unchanged, or refused when none is configured. |
| I14 | A sub-instance never gets a D-Bus connection, a Wayland or X11 socket, a device or a filesystem that its caller does not have, and never the caller's identity files: its own `/.flatpak-info` (with `sandbox=true` in sandbox mode) is written by the launcher like any other (I1-I3 hold for it). |

### 9.3 Attacks considered

| attack | prevented by |
|---|---|
| impersonate another app's instance | the instance comes from the portal's proxy lookup (I2/I3); flatnix re-checks lock, info, record, pidfd and `/proc/<pid>/root/.flatpak-info` (§3.1) |
| make a real Flatpak call look like flatnix (or the reverse) | both markers required; info must carry `flatnix-version`; a record must exist; mismatches are refused, not passed through (§3.1, §4.1) |
| get more than the caller has via flags | §5.2 intersection with the record; seccomp variant only narrows; tests compare probes |
| expose host objects via crafted fds or paths | §5.7: O_PATH, type, caller-root reachability with `openat2`, rw only where the most specific record entry is rw and the mount is writable, reserved destinations |
| expose a directory to see the host's tree below it (hidden paths, `:ro` sub-grants, the override and Flatpak user directories) | §5.7 rule 6: no hidden or (rw) non-rw record entry and no caller mount below a directory |
| race the instance limit with concurrent requests | §5.10: count and record under one lock |
| shadow identity or runtime files in the sub-instance | reserved destination list; `/.flatpak-info` and `/run/flatpak` come last from the launcher |
| run code on the host via env (`LD_PRELOAD`, `GCONV_PATH`, …) | env-fd parsed as data; bwrap envp empty; launcher env from the allowlist (CVE-2021-21261 lesson) |
| option injection via argv/command/cwd | closed grammar; caller strings only as `--x=value` tokens from the portal and only after `--` in the memfd args; argv[0] must not start with `-` (CVE-2024-32462 lesson) |
| file-forwarding tricks (`@@`) | never enabled for sub-instances |
| escape the sub-sandbox's pid namespace or signal the caller | child pid namespace; the caller's pids are invisible; separate process group (CVE-2026-97029 lesson) |
| survive `SpawnSignal(SIGKILL)` | `--die-with-parent` |
| exhaust host resources | per-request limits, per-app instance cap, scope per sub-instance |
| abuse a nested user namespace to rewrite mounts | `--disable-userns` / `--assert-userns-disabled`; Flatpak's filter blocks the new mount API and `clone3` (CVE-2021-41133 lesson) |
| break real Flatpak apps | pass-through is one `execv`; `vm-spawn` checks byte-identical argv/env/fds with a recording stub |

### 9.4 Flatpak Spawn CVEs and how flatnix avoids each

| CVE | upstream bug | flatnix |
|---|---|---|
| CVE-2021-21261 | flatpak-portal passed caller-chosen environment variables to the host-side `flatpak run`, e.g. `LD_PRELOAD` → host code execution | upstream portal ≥ 1.8.5/1.10.0 uses `--env-fd`; `flatnix-spawn` never puts caller data into any process environment; bwrap gets an empty envp; module asserts a portal version with the fix |
| CVE-2021-41133 | the seccomp filter allowed the new mount API (`fsopen`, `fsmount`, `move_mount`, `open_tree`, …) and `clone3`, so a sandbox could replace or hide `/.flatpak-info` and be treated as a host process by portals | sub-instances use the same byte-identical filters (narrowed variant only), `--disable-userns`/`--assert-userns-disabled`, `/.flatpak-info` by `--ro-bind-data`; flatnix additionally checks the instance's `/.flatpak-info` through a pidfd |
| CVE-2024-32462 | `flatpak run --command=<x>` with `x` starting with `--` was parsed by bwrap as an option (desktop entries, portals) → host code execution | the command and its arguments always follow `--` in the sealed `--args` memfd; caller strings are never re-serialised into a command line; argv[0] starting with `-` is refused |
| CVE-2021-21381 | file forwarding (`@@`) in `flatpak run` could expose arbitrary files | sub-instances never use `--file-forwarding` |
| CVE-2024-42472 | `--persist` could follow a symlink out of the app dir | sub-sandboxes have no persist; relaunches use the existing hardened persist code |
| CVE-2023-28100 | TIOCLINUX on a passed virtual console | Flatpak's filter (blocks TIOCSTI/TIOCLINUX) applies to every sub-instance; passed ttys are the caller's own |
| CVE-2026-97029 | `kill(0, …)` from a sandbox reached the launcher's process group | bwrap of every sub-instance runs in its own process group (architecture.md §6.12) |
| CVE-2026-133845 | flatpak-portal accepted one fd handle several times in a Spawn call (fd map, exposes, `usr-fd`); the extra targets inherited the portal's own fds, among them its session bus connection, and a payload could call `HostCommand` on it | **flatnix relies on the portal here**: flatnix-spawn passes every inheritable fd it gets to the payload and cannot tell a caller's fd from a leaked portal fd. The modules assert flatpak-portal ≥ 1.18.6 (1.19.x: ≥ 1.19.4); 1.16.x and older are refused (`eval-spawn-portal-version`) |

---------------------------------------------------------------------------
## 10. Test plan

All tests run in NixOS VMs (headless compositor inside the VM) or in the
build sandbox; never against a desktop session. Browsers and Steam come
from the binary cache (Steam's `steam-unwrapped` is an unpacked archive;
the test enables `allowUnfreePredicate` for it).

### 10.1 Unit tests (`cargo test`, check `spawn-units`)

* grammar: fixtures of the argv that flatpak-portal 1.14, 1.16, 1.18 and the
  pin produce for zypak's, pressure-vessel's and `flatpak-spawn`'s calls
  (captured once with `FLATPAK_PORTAL_MOCK_FLATPAK` and checked in, scrubbed);
  every unknown/duplicate/malformed token fails; pass-through decision
  table (marker combinations);
* narrowing: property test over random contexts and flag sets: result ⊆
  record in every dimension; seccomp variant ⊆ caller's;
* env-fd parser: limits, malformed entries, fuzzed input;
* expose checks with a fake caller root: symlinks, `..`, sockets, FIFOs,
  reserved destinations, rw outside rw exports;
* record writer/reader: permissions, `O_NOFOLLOW`, stale GC;
* FHS root builder: argv for a small synthetic `fhsenv`, `/etc` precedence,
  dropped `extraBwrapArgs`.

### 10.2 `vm-spawn` (Spawn integration and hostile callers)

Real flatpak-portal, in mode A (`vm-spawn`, the default wiring) and in
mode B (`vm-spawn-intercept`: `services.flatpak.enable` and
`interceptFlatpakPortal`; the same checks),
test apps with `spawn = none|sandbox|all`, a Python Gio client
(`tests/vm/spawnclient.py`) that issues raw `Spawn` calls with fd lists and
options, and the existing probe and checker in caller and sub-instance.
The give-way configuration (§2.4: a system Flatpak, no choice) wires
nothing, so it has no VM run of its own: `eval-spawn-modes` and
`spawn-report` check it on NixOS, `eval-home-manager-stub` and
`vm-home-manager-standalone` (activation with and without a host portal
service file) in standalone Home Manager (§12).

1. `spawn = none`: every Spawn yields `SpawnExited` with 125; no new
   instance directory.
2. `sandbox`: `flatpak-spawn --sandbox probe`; the sub-instance passes the
   common sandbox checks, has `[Instance] sandbox=true`, no network, no
   `$HOME` content, no `~/.var/app`, no bus, no sockets, seccomp `base`.
3. Narrowing: caller with `network`, `pulseaudio`, `wayland`, `dri`,
   `devel`, `multiarch`, `home`; sub-sandbox requested with every sandbox
   flag: gets display, sound, GPU, multiarch only; `compare.py
   --fail-on-more-permissive` sub vs caller reports nothing; requests for
   flags the caller lacks give nothing.
4. Exposes: `sandbox-expose-fd-ro` of a caller-visible file works; refused:
   non-O_PATH fd, socket, FIFO, symlink, an object not visible in the
   caller, destination `/.flatpak-info`, `/run/user/<uid>`, `/`, `/etc`;
   rw expose outside an rw export refused, inside works. A directory with
   a `--nofilesystem` path or a `:ro` sub-grant below it, and
   `~/.local/share` of a caller with `xdg-data` (the Flatpak user dir and
   the runtime override dir are hidden below it), are refused read-only and
   read-write; a hostile payload neither reads the hidden file, writes the
   `:ro` one nor plants an override; a plain directory works read-write.
5. Env: `LD_PRELOAD`/`GCONV_PATH` pointing at a caller-written library that
   would create a host canary file: inside the sub-instance it is set; on
   the host no canary appears; malformed env names fail.
6. argv/cwd: argv[0] `--bind=/ /`, `-x`, args with `@@`, cwd `/proc/1/root`:
   literal inside or refused; the launcher's debug log shows them after
   `--`; nothing on the host changes.
7. Identity: a sandbox with forged `FLATNIX_INSTANCE_ID` in its own
   environment changes nothing (the portal uses `run-environ`); a request
   whose `--parent-pid` disagrees is refused (driven directly against
   `flatnix-spawn` with a crafted envp, which only the host can do).
8. Lifetime: `EXPOSE_PIDS` + `NOTIFY_START`: `SpawnStarted` relative pid is
   the payload's pid in the caller's namespace; the payload cannot see the
   caller's pids; `SpawnSignal(SIGKILL)` leaves no process of the
   sub-instance; caller exit with `WATCH_BUS` ends the sub-instance;
   `SpawnExited` carries the payload's status.
9. Limits: 300 concurrent sub-sandboxes → the 257th fails (as run: limit 3,
   with a gap between requests and as a burst of 8 back-to-back requests,
   of which exactly 3 run); all records and
   instance directories are gone after exit.
10. Relaunch (`spawn = all`): `flatpak-spawn probe` (no `--sandbox`) equals
    a normal launch (probe diff NEUTRAL only); with `usr-fd` of a small
    FHS tree in the caller's data dir, `EMPTY_APP`, `SHARE_PIDS`: `/usr` is
    that tree, `/run/parent/usr` the caller's, same pid namespace, same app
    ID; `spawn = sandbox` caller asking for a relaunch → 125.
11. Pass-through (both modes): `flatnix-spawn` invoked as flatpak-portal would
    for a non-flatnix caller, with `realFlatpak` pointing at a recording
    stub: argv, environ and open fds are identical to the input. (Real
    Flathub apps cannot be installed offline; no real Flatpak app of the
    developer's machine is used.)
12. Every sub-instance dry run passes `check_bwrap_argv` (I3-I6), extended
    with the FHS `glibc/etc` tmpfs exception.

### 10.3 `vm-zypak`

chromium (and, if the closure fits the disk budget, element-desktop) from
the cache with `chromiumSandbox = { browsers = "zypak"; electron = "zypak"; }`,
in headless sway with `--disable-gpu`:

* window mapped with `sandbox_engine org.flatpak` and the app ID;
* browser process: flatnix seccomp (`Seccomp_filters: 1`), no
  `--no-sandbox` in its cmdline, no `ELECTRON_DISABLE_SANDBOX`;
* every `--type=renderer` process: `Seccomp_filters: 2`, NoNewPrivs, its own
  pid namespace (child of the browser's), its own network namespace with
  only `lo`, its own mount namespace without `~/.var/app`, `/.flatpak-info`
  with `sandbox=true`;
* `chrome://sandbox` read through the DevTools protocol shows the expected
  layers and "adequately sandboxed";
* closing a tab: the renderer's sub-instance disappears (SpawnSignal);
* negative control: the same with `chromiumSandbox = "disabled"` shows
  `Seccomp_filters: 1` renderers in the browser's namespaces (v1).
* default-policy check (evaluation): with no setting, before the flip,
  chromium is passthrough (`chromium-own-sandbox`) and element-desktop has
  `ELECTRON_DISABLE_SANDBOX=1`.

### 10.4 `vm-steam-fhs`

`hardware.graphics.enable32Bit`, `programs.steam.enable` (package from the
cache, wrapped by flatnix in FHS mode), no network:

* the profile: app ID `com.valvesoftware.Steam`, `fhs` section, seccomp
  `devel-multiarch-bluetooth`, `spawn = all` (from `apps.steam.spawn`); dry run passes the invariants;
  no host `/etc` beyond the synthesized set, no `/.host-etc`;
* `steam-run` (wrapped explicitly) runs a 32-bit test binary whose
  interpreter is `/lib/ld-linux.so.2` and that has no RPATH: it finds its
  libraries through the in-sandbox `ld.so.cache` and prints its
  `uname`/`getpid` results (i386 syscalls pass the multiarch filter);
  the same binary under a non-multiarch profile dies of SIGSYS;
* a 32-bit EGL test (`eglinfo` from `pkgsi686Linux`, if in the cache) sees
  the 32-bit llvmpipe through `/run/opengl-driver-32`;
* `steam` starts offline: the bootstrap is unpacked into
  `~/.var/app/com.valvesoftware.Steam/.local/share/Steam`, the 32-bit
  `steam` process runs with the app's `/.flatpak-info`, seccomp and
  NoNewPrivs, and either its updater window or its "needs an internet
  connection" message appears in sway with the Steam app ID
  **[unverified: exact offline behaviour of the bootstrapper]**;
* a pressure-vessel-shaped relaunch through `spawnclient.py` with `usr-fd`
  from inside the Steam sandbox (the request pressure-vessel would send)
  starts and sees `/run/parent/usr` = the FHS root's `usr`;
* a nested display server in the Steam sandbox (fake Xwayland on `:1`, a
  Wayland socket in the runtime dir): a relaunch whose caller passes that
  `DISPLAY`/`WAYLAND_DISPLAY` reaches it, one without reaches the
  session's fake `:0` (§5.12 B);
* `vm-fhs-libs`: two runtimes behind pressure-vessel's cache path; a
  long-running relaunch (the client) and a running game keep loading
  through their own caches after a later game of another runtime
  regenerated its own, and the caller's directory keeps only the links
  (§5.12 A).

### 10.5 What stays untested offline (stated in the test README)

* The Steam client after its first update, steamwebhelper, logging in,
  downloading a game, Proton, and pressure-vessel with a real Steam Linux
  Runtime (all need the network). These need a manual check by the user on
  real hardware, with a checklist in `tests/vm/README.md`.
* Real GPU drivers and 32-bit hardware drivers (llvmpipe only).
* Controllers (`/dev/uinput`, hidraw) beyond the `/dev` bind.
* Real Flathub apps through the pass-through (only the recording stub).

---------------------------------------------------------------------------
## 11. Phasing

| phase | content | done when |
|---|---|---|
| P0 | `chromiumSandbox` options with the pre-zypak defaults (browsers `unsandboxed-app`, Electron `disabled`), passthrough reason, report | `vm-electron` updated (explicit `disabled` for its chromium case) and an evaluation check of the defaults — **done** |
| P1 | instance records, `FLATNIX_INSTANCE_ID`, `flatnix-spawn`, sub-instances (sandbox + relaunch without usr-fd), module wiring A/B | `spawn-units`, `vm-spawn` 1-9, 11, 12 |
| P2 | zypak package, `command.wrapper`, `nix-zypak` layer, flip the defaults | `vm-zypak` — **done** (§13) |
| P3 | FHS mode, `usr-fd`/`app-fd`/`/run/parent`, Steam profile, remove Steam from the excludes | `vm-spawn` 10, `vm-steam-fhs` |

P2 and P3 can proceed in parallel after P1.

Open items: `ALLOW_DBUS`/`ALLOW_A11Y` for sub-sandboxes (phase 2 of §5.2);
`steamwebhelper` (§7.6); pressure-vessel graphics translation (§5.3);
other FHS launchers (§7.7). (Relaunches need `apps.<name>.spawn = "all"`;
`spawn.defaultAccess` stays `none`, §5.1.)

---------------------------------------------------------------------------
## 12. Implementation notes (P1)

Code: `launcher/src/spawn/` (`request.rs` grammar, `envfd.rs`,
`identity.rs`, `policy.rs` narrowing, `expose.rs`, `record.rs`, `sys.rs`
openat2/pidfd helpers, `mod.rs` routing and request handling),
`launcher/src/run/sub.rs` (the sub-sandbox's bwrap argv),
`launcher/src/bin/flatnix-spawn.rs`, `modules/spawn.nix` and the Spawn parts
of `modules/{nixos,home-manager,common-options}.nix`.

Where P1 differs from, or narrows, the design above:

* **Relaunch mode** (no `SANDBOX`) was refused with 125 in P1; it is
  implemented with P3 (§13).
* `--parent-share-pids` is refused for sub-sandboxes: sharing the caller's
  pid namespace would let a compromised payload signal or inspect the
  caller's processes. It is accepted for relaunches only (same app, same
  permissions; pressure-vessel needs it).
* `--socket=`/`--device=`/`--share=ipc` without `--sandbox` and
  `--usr-fd`/`--app-fd`/`--app-path=` with `--sandbox` are refused (the
  portal never emits those combinations). A request without
  `--share=network`/`--unshare=network` is refused (the portal always emits
  one).
* Option fds must be distinct and > 2. The env fd, instance-id fd and expose
  fds are consumed (closed) before bwrap starts, so the payload inherits
  only the caller's `fds` map (at most 256 fds), plus, with
  `EXPOSE_PIDS`/`SHARE_PIDS`, the namespace fds bwrap gets for
  `--userns`/`--userns2`/`--pidns` (bwrap does not close them; upstream
  Flatpak is the same). They are not usable from the payload: `setns` is
  blocked by the seccomp filter and the payload has no capabilities.
* The xdg-dbus-proxy that a launch starts gets `/dev/null` as stdin and no
  fd but its own (as `g_spawn_async` in Flatpak): a relaunch's proxy is
  started while flatnix-spawn holds the caller's inheritable Spawn fds.
* The namespace fds of `EXPOSE_PIDS`/`SHARE_PIDS` are opened by pid; the
  caller's pidfd is checked again after they are opened.
* `SpawnSignal(SIGSTOP)` stops flatnix-spawn itself (it cannot be caught or
  forwarded); if the caller then exits, the stopped launcher and its
  sub-instance stay until they are continued or killed. Upstream
  flatpak-portal has the same behaviour; it is a denial of service of the
  caller's own sub-instances, not an escape.
* Environment variables and `--cwd` must be UTF-8 (bwrap's `--setenv` and
  `--chdir` take strings); non-UTF-8 values fail the request.
* Expose destinations: besides the list in §5.7, `/bin`, `/sbin`, `/lib*`,
  the home directory itself and `~/.var/app` (and anything above them) are
  reserved; paths below them are allowed. flatpak-portal drops expose fds it
  cannot validate itself (not `O_PATH`, a different inode at the same host
  path, no write access through a read-only mount); flatnix-spawn's checks
  then apply to what is left (e.g. a FIFO is refused with 125).
* The sub-sandbox has `/etc/resolv.conf` & co. only with network, as
  read-only binds of the host files (no flatpak-session-helper monitor).
* `--die-with-parent`, `--unshare-ipc`/`--unshare-net` as granted, a fresh
  `--tmpfs` runtime dir with the member links, `--tmpfs` `$HOME`, `/tmp` and
  `/var/tmp`, then `--remount-ro /`; no proxy, no document portal, no
  per-app directories. `[Instance]` carries `sandbox=true`,
  `no-a11y-bus=true` and no `instance-path`.
* Stale sub-instances of a launcher killed with SIGKILL (Chromium kills its
  children that way) leave their instance directory and record behind; both
  are removed by the GC that `flatnix-run` and `flatnix-spawn` run before
  each start (the same rule as Flatpak's instance directories).
* Signal forwarding for sub-instances (§5.8): the supervisor signals every
  process of the sandbox's process group **except the outer bwrap**. With
  `--die-with-parent`, a forwarded SIGTERM that killed the outer bwrap would
  make the kernel SIGKILL the payload before its handler ran; the
  sandbox's pid 1 ignores signals it has no handler for, so the payload
  gets the signal and its exit status reaches `SpawnExited`. SIGKILL (which
  cannot be forwarded) kills `flatnix-spawn`, and `--die-with-parent` takes
  the sandbox with it.
* `flatnix-spawn --print-bwrap-args` prints the sub-sandbox's argv after the
  full identity checks (debugging aid; `vm-spawn` uses it for the
  hostile-identity cases).
* Mode A is the default and what `vm-spawn` runs; mode B
  (`interceptFlatpakPortal`) runs as `vm-spawn-intercept`. The VM session
  module installs only flatpak-session-helper's D-Bus service file and
  unit (not flatpak's portal), unless the test enables
  `services.flatpak`. `eval-spawn-modes` checks the wiring of every row of
  §2.2's table, including the give-way row (no error, nothing wired,
  `spawn.available = false`, exactly one warning with every part of §2.4's
  text), the explicit `spawn.enable = true` error (`mkDefault true`
  included), `interceptFlatpakPortal` without `services.flatpak.enable`
  (warning, mode A) and `realFlatpak` where it is not used (warning);
  `spawn-report`
  builds the report of that row (the `Spawn:` line and one `CHECK` for the
  app with `apps.<name>.spawn = "sandbox"`); `eval-home-manager-stub`
  checks the two activation steps (warn, then remove the link; with an
  explicit `spawn.enable = true`: fail) and the ignored settings;
  `spawn-host-portal-check` runs the check step against a foreign and
  flatnix's own service file (path named verbatim, `&` included);
  `eval-home-manager-nixos` checks that Home Manager inside NixOS reports
  the NixOS module's `spawn.available`/`status`;
  `vm-home-manager-standalone` starts flatnix's portal, activates with a
  host portal service file in `$XDG_DATA_DIRS` (succeeds, warns, flatnix's
  file is gone, the running portal is stopped and cannot be started
  again) and without it again (file back).
* Give-way (§2.4) in standalone Home Manager works on Home Manager's own
  link: the step after `linkGeneration` deletes the link, and the next
  activation recreates it. If a later generation drops the file (e.g.
  `spawn.enable = false`) while the link is absent, Home Manager's cleanup
  prints "Path … does not link into a Home Manager generation. Skipping
  delete." once; nothing is left behind. A `flatnix-flatpak-portal` that
  was already running when the host portal appeared keeps the name until
  it exits on idle; activation says so and names
  `systemctl --user stop flatnix-flatpak-portal`.
* A NixOS system that installs a package with its own
  `org.freedesktop.portal.Flatpak.service` (e.g. `flatpak`) without
  `services.flatpak.enable` would get it next to flatnix's, and which one
  the bus activates is not defined. In mode A the module adds a
  `system.checks` derivation (`spawnWiring.portalConflictCheck`) that looks
  in `share/dbus-1/services` of every `services.dbus.packages` entry (which
  includes `system.path`) and every `users.users.*.packages` entry (Home
  Manager inside NixOS with `useUserPackages`) for that file with a
  `SystemdService=` other than `flatnix-flatpak-portal.service`, and fails
  the build with the choices (remove the package, or
  `services.flatpak.enable` plus `interceptFlatpakPortal`, or
  `spawn.enable = false`). Checked by `spawn-portal-conflict`. Not seen: a
  flatpak in `~/.nix-profile` (`nix profile`, Home Manager without
  `useUserPackages`), which the system build cannot see.

---------------------------------------------------------------------------
## 13. Implementation notes

What the implementation of the phases differs in from §1-§11, and what
the VM tests showed: §13.1 for P0 and P2 (zypak), §13.2 for P3 (relaunch
mode, Steam).

### 13.1 P0, P2: zypak

Code: `zypak/` (package, patches, `flatnix-zypak-exec.c`),
`lib/mkprofile/flatnix_mkprofile/wrap.py` (`inner_sandbox_kind`,
`inner_sandbox_policy`, the `nix-zypak` layer), `lib/wrapPackage.nix`
(`chromiumSandbox`, `zypak` in the spec), `modules/wrap.nix`
(`zypakByDefault`, the automatic values, `zypakRequests`),
`launcher/src/run/mod.rs` (`with_wrapper`), `launcher/src/spawn/expose.rs`
(`check_store`). Tests: `lib-tests` (`chromium-*`, `electron-*`, report),
`eval-chromium-sandbox`, `vm-zypak`, `vm-zypak-off`, `vm-electron`.

Where P0/P2 differ from, or narrow, §6:

* **Entry into zypak.** zypak must start on the ELF binary: its host
  preload unsets `LD_PRELOAD` when a process starts, and nixpkgs starts
  Chromium and Electron through shell wrappers, some of which overwrite
  `LD_PRELOAD` themselves (element-desktop: libsqlcipher). Putting
  `zypak-wrapper` in front of the wrapper script therefore loses zypak
  before the binary runs (read from zypak's
  `preload/host/spawn_strategy/initialize.cc` and element-desktop's
  wrapper; this variant was not run). Instead
  `command.wrapper = ["<zypak>/bin/flatnix-zypak-launch"]`, which runs the
  command with `libflatnix-zypak-exec.so` in `LD_PRELOAD`. That library
  interposes `execve`/`execv`/`execvp`/`execvpe` in the wrapper scripts:
  the exec of a Chromium binary (an ELF next to `icudtl.dat` and
  `resources.pak` or `chrome_100_percent.pak`, not the crashpad handler or
  a sandbox helper) becomes `zypak-helper host - <binary> <args>`, with the
  script's `LD_PRELOAD` moved to `ZYPAK_LD_PRELOAD` (zypak keeps it, in
  front of its own libraries) and `ZYPAK_SANDBOX_FILENAME` taken from the
  basename of `CHROME_DEVEL_SANDBOX`, which nixpkgs' wrappers set
  (chromium: `__chromium-suid-sandbox`); every other exec keeps the library
  in `LD_PRELOAD`, so chains of wrappers (element-desktop → electron →
  electron-unwrapped) are covered. The builder therefore does not parse
  wrapper scripts. If the detection misses a binary nothing gets weaker:
  without zypak and without `--no-sandbox` Chromium aborts with "SUID
  sandbox helper … not configured correctly" (fails closed).
  `ZYPAK_SANDBOX_FILENAME` is set in the profile when the setuid helper
  found at build time (§6.5) has another name than `chrome-sandbox`.
* **zypak patches** (`zypak/patches`, offered upstream):
  `0001` adds `stat`, `stat64`, `fstatat`, `fstatat64` overrides to the
  host preload (zypak only had `__xstat64`; nixpkgs' Chromium and Electron
  are built against glibc ≥ 2.33 and import `stat64@GLIBC_2.33`), and
  `open`, `__open64_2`, `__open_2` to the child's `/proc/self/exe` fake.
  `0002` makes every path with the helper's file name count as the helper:
  Chromium first probes `<exe dir>/chrome-sandbox`, which locked zypak onto
  that path, and nixpkgs' Electron then checks `CHROME_DEVEL_SANDBOX`, a
  different copy (FATAL "SUID sandbox helper … not configured correctly"
  for element-desktop before the patch).
* **Store-path exposes.** zypak exposes its `ZYPAK_LD_PRELOAD` libraries
  with `sandbox-expose-fd-ro`; these are store paths, which §5.7 reserves.
  A read-only expose under `/nix/store` is now checked (O_PATH, file or
  directory, same object at the same path in the caller, store root in the
  caller's `storeClosure`) and then skipped, because the sub-sandbox
  mounts the caller's closure anyway; anything else under `/nix` stays
  refused, and read-write store exposes are refused.
* **Detection** (§6.5) reads the programs the group runs, following the
  store paths its wrappers exec (nixpkgs' `chromium` execs
  `chromium-unwrapped-<ver>/libexec/chromium/chromium`, element-desktop
  execs `electron-<ver>/bin/electron`), not the closure, so
  `flatnixReport` (which has no reference graph) classifies them like the
  real build. The `chromium-own-sandbox` passthrough is decided before the
  group is wrapped (`check_group_policy`). The manifest's group fields are
  `innerSandbox` (`zypak` | `disabled`), `chromiumKind` (`chromium` |
  `electron`) and `gecko`; the package field `chromiumSandbox` keeps the
  file evidence of v1.
* **Defaults.** `chromiumSandbox.{browsers,electron}` are `null` =
  automatic in the modules; `modules/wrap.nix` resolves them with
  `zypakByDefault` (§6.4 table). Library users (`flatnix.lib.wrapPackage`)
  get the pre-zypak defaults unless they pass `chromiumSandbox` or
  `chromiumSandboxDefaults`. `spawn` for a zypak group is `sandbox` unless
  the app sets `all`; an explicit `apps.<name>.spawn = "none"` with zypak
  is a build error.
* **FHS callers.** An Electron app packaged from its AppImage
  (nixpkgs' `appimageTools.wrapType2`) runs in FHS mode: its binary stays
  unpatched in the `-extracted` store path and needs the FHS root's
  loader and libraries. The store path itself is in the caller's closure
  and mounted in the sub-sandbox; before the sub-sandbox got the root
  (§5.2 "FHS root"), zypak-helper's exec of the zygote failed with
  "exec failed for …-extracted/<bin> --type=zygote: No such file or
  directory", the missing ELF interpreter. `vm-zypak` covers it with
  mqttx (its Flathub ID set with `apps.mqttx.appId`, the Electron kind
  from the Flathub base), started with Electron's `--enable-sandbox` so
  that its renderer is forked from the zygote in the FHS sub-sandbox
  (`Seccomp_filters: 2`); the zygote's ld.so cache is checked to be the
  caller's.
* **What `vm-zypak` showed** (chromium 159, Electron 44/45, kernel in the
  VM, software rendering): the browser process has flatnix's filter only;
  Chromium's sandboxed zygote runs in a Spawn sub-sandbox (own pid, network
  and mount namespace, only `lo`, no `~/.var/app`, `sandbox=true`); the
  processes it forks (renderers, sandboxed utilities) have
  `Seccomp_filters: 2`; chrome://sandbox reads "Layer 1 Sandbox SUID, PID
  namespaces Yes, Network namespaces Yes, Seccomp-BPF sandbox Yes,
  Seccomp-BPF sandbox supports TSYNC Yes, Ptrace Protection with Yama LSM
  (Broker/Non-broker) Yes, You are adequately sandboxed." The process title
  of processes forked from the zygote may still read `--type=zygote`, so
  the test identifies them by parent, not by title. Processes Chromium
  starts without its sandbox (GPU, network service, and Electron renderers
  of windows with `webPreferences.sandbox = false`, e.g. Signal's main
  window) stay in the app's sandbox as on the host: Signal (no
  `app.enableSandbox()`) has its sandboxed zygote in a sub-sandbox but its
  main renderer runs unsandboxed by its own choice.

### 13.2 P3: relaunch mode, Steam

Code: `launcher/src/run/relaunch.rs` (custom `/usr`, `/run/parent`, `/app`,
caller environment), `run::prepare_relaunch` (the normal launch in
`run/mod.rs` with the relaunch modifiers), `spawn::handle_relaunch`
(`spawn/mod.rs`), `spawn::expose::check_tree` and `list_dir`. FHS mode
itself is `run/fhs.rs` (merged from `feat/fhs-env`, architecture.md
§6.14). Builder: `Plan.spawn_access` in `lib/mkprofile/flatnix_mkprofile/wrap.py`
(user option or global default only, §5.1).
Test: `tests/vm/steam.nix` (`vm-steam-fhs`) and one more case in
`vm-spawn` (a `spawn = sandbox` caller cannot relaunch).

How the relaunch is built, and where it differs from §5.3:

* **Same code as a launch.** `flatnix-spawn` calls the launcher's normal
  `prepare` with the caller's profile (the store path in its record;
  `appId` must match) and a `Relaunch` value. Runtime overrides, Flatpak
  overrides, condition evaluation, the D-Bus proxy, the Wayland security
  context, per-app directories and the instance are exactly those of a
  fresh launch; the request can only remove network (`--unshare=network`,
  also written into `[Context]`), add objects the caller already sees
  (exposes, `usr-fd`, `app-fd`), choose the pid namespace and set the
  command, cwd and environment. The probe hook (test builds) is never
  honoured in a relaunch.
* **Who may relaunch.** `options.spawn = "all"` and a caller of kind `app`
  or `relaunch`; a sandbox-mode sub-sandbox (kind `sub-sandbox`) is refused
  even if it could reach the bus. The record of a relaunch has kind
  `relaunch`, `parent` = the caller, `root` = the caller's root, so it
  counts towards `maxInstances`.
* **Command.** `--command` or the profile's `command.default`, never
  starting with `-`, after `--`; not resolved against the store closure
  (§5.5) and without `command.extraArgs` or file forwarding.
* **Environment.** Without `CLEAR_ENV` the host allowlist from the envp
  (the caller's `run-environ`), then the profile's `[Environment]`, then the
  caller's `--env-fd` variables and `--unset-env` names, except a fixed set
  the launcher owns, which keep the value a fresh launch has (`XDG_RUNTIME_DIR`, `container`, `FLATPAK_ID`,
  `FLATPAK_SANDBOX_DIR`, bus, Wayland, X11 and Pulse variables), which are
  set afterwards. `XDG_*_HOME` are set later in the launch and win too.
  Exception (§5.6, §5.12 B): after the socket set-up the caller's `DISPLAY`
  (X11 granted, a valid display) and `WAYLAND_DISPLAY` (Wayland granted, a
  plain name in the runtime dir), unless the caller also unsets them,
  replace the session's (`relaunch::apply_caller_display`).
* **`usr-fd`.** Checked like an expose (O_PATH, a directory, normalised
  path, the same inode at that path in the caller's root through
  `RESOLVE_IN_ROOT`, not a reserved destination; pressure-vessel's
  `path_to_handle` sends `~/.var/app/<id>/…`, which flatnix binds at the
  same path). Mounted with `--ro-bind-fd` at `/usr`; `/bin`, `/lib`,
  `/lib32`, `/lib64`, `/libx32`, `/sbin` → `usr/…` for those present in the
  tree (looked up beneath the fd, links not followed). The tree's `etc`
  directory is bound read-only (by fd, beneath the tree, no links) at
  `/run/flatnix/usr-etc` and each entry (at most 4096 plain names) is
  linked into `/etc`, except the names flatnix synthesizes (FHS mode's
  `RESERVED_ETC`) — but `ld.so.cache` and `ld.so.conf` **do** come from the
  tree: Flatpak has no ld.so cache of its own with a custom `/usr`, and
  pressure-vessel ships one in its runtime copy. For an FHS caller each
  `fhs.glibcEtc` directory gets a read-only tmpfs with `ld.so.cache` →
  `/etc/ld.so.cache`, `ld.so.conf` → `/etc/ld.so.conf` and its own `rpc`
  (FHS mode's mounts, architecture.md §6.14), never a copy of the caller's
  cache. Nix's glibc has its cache path compiled in as
  `<glibc>/etc/ld.so.cache`; pressure-vessel runs the container's programs
  with the glibc of the graphics provider (`/run/parent`, the FHS root) when
  it is newer than the runtime's, and without these links that glibc
  finds no cache at all and only its own `lib` directory (Steam's
  `steamrt64` client then fails to load `libXtst.so.6` from the runtime's
  `/usr/lib/x86_64-linux-gnu`). The links resolve in the relaunch, so
  pressure-vessel's Flatpak-mode chain works too: the runtime copy's
  `etc/ld.so.cache` → `$XDG_RUNTIME_DIR/pressure-vessel/ldso/ld.so.cache`
  (the per-app runtime directory, shared with the caller) → the cache its
  adverb regenerates in the relaunch, or `runtime-ld.so.cache` →
  `/etc/runtime-ld.so.cache`. That directory is the relaunch's own: a
  private copy of the caller's, bound over the shared runtime dir
  (`relaunch::usr_ld_cache_dirs`, `copy_caller_runtime_subdir`; §5.12 A),
  so the next container's cache cannot replace it (with bubblewrap 0.12
  or later, `relaunch::bwrap_mounts_in_root`; with an older or setuid
  bwrap a warning, and the directory stays shared). The time zone goes to
  `/etc/zoneinfo` as in FHS mode (the custom `/usr` is read-only). The FHS
  root (or the two shims of a non-FHS app) is not mounted.
* **`/run/parent`.** For an FHS caller: the root's `usr` and `etc`
  (read-only binds of the store paths) and its top-level links rewritten
  as relative `usr/…` links; for any other caller an empty `/run/parent/usr`.
  Always `/run/parent/nix` → `/nix` and `/run/parent/run/opengl-driver{,-32}`
  → the host driver links when the GPU closures are bound.
  **[unverified]** whether pressure-vessel's graphics-driver capture finds
  the NixOS drivers this way: it needs a real Steam Linux Runtime and GPU.
* **`app-fd`/`EMPTY_APP`.** `app-fd` (checked like `usr-fd`) at `/app`
  read-only, or an empty `/app`; `/run/parent/app` is an empty directory in
  both cases (flatnix apps have no `/app`).
* **FHS relaunch without `usr-fd`.** The command runs directly (not the
  init script), so the new instance reuses the caller's ld.so cache: the
  content of its `/run/flatnix/fhs/ld.so.cache`, read confined to the
  caller's root (regular file, no links, at most 16 MiB) and passed with
  `--ro-bind-data`. The cache only steers the library lookup of the same
  app. (A bind by fd does not work here: bwrap resolves
  `/proc/self/fd/N` of a bind source with `realpath` on the host, and the
  caller's tmpfs has no host path. The same holds for every expose,
  `usr-fd` and `app-fd`: an object that only exists in the caller's mount
  namespace fails with 126; pressure-vessel's runtime copy lives in
  `~/.var/app/<id>`, which has a host path. Flatpak has the same
  limitation.)
* **Pid namespace.** `--parent-share-pids` (pressure-vessel) joins the
  caller's user and pid namespaces (`--userns`/`--userns2`/`--pidns` from
  the pidfd-verified caller pid, `--assert-userns-disabled`, no
  `--unshare-pid`); `--parent-expose-pids` gives a child pid namespace;
  otherwise new namespaces as in a launch. A setuid bwrap is refused for
  the first two.
* **Lifetime.** `--die-with-parent`, signals forwarded to every process in
  the sandbox except the outer bwrap (as sub-sandboxes), and an own systemd
  scope even though `flatnix-spawn` runs in the portal's service cgroup.
* **cwd.** `--chdir` after `--remount-ro /`; a cwd that does not exist in
  the new instance fails in bwrap (Flatpak behaviour).

Steam (§7.5, §7.8):

* `steam` and `steam-fhsenv` left `lib/data/excludes.json`; `steam-run`
  stays excluded (§7.7: its job is running arbitrary host programs) and is
  sandboxed on request. The profile comes from the Flathub entry through
  the usual layers (`flathub:com.valvesoftware.Steam`, `nix-fhs:multiarch`);
  `options.spawn = "all"` comes from the user's `apps.steam.spawn` (§5.1;
  the builder has no per-app value, so without it Steam gets the default
  `none` and its Spawn requests exit 125). No `nix-overrides.json` entry was
  needed.
* Steam's two `extraBwrapArgs` are dropped and reported (`CHECK`): flatnix keeps no list of known options.
* Steam's data: Flatpak's layout, so with `persistent=.` the home
  directory inside is `~/.var/app/com.valvesoftware.Steam` and
  `XDG_DATA_HOME` is its `data/`; Steam's bootstrap puts the client in
  `~/.var/app/com.valvesoftware.Steam/data/Steam` (observed in
  `vm-steam-fhs`).
* Controllers: `devices=all` binds the host `/dev` (`/dev/input`,
  `/dev/uinput`, `hidraw*`), `/run/udev` is granted read-only by Flathub's
  entry; the host needs `hardware.steam-hardware` (udev rules, `uinput`),
  which `programs.steam` enables.
* 32-bit graphics: the root's `ld.so.conf` lists `/run/opengl-driver-32/lib`
  and the launcher binds the 32-bit driver closure;
  `hardware.graphics.enable32Bit` (set by `programs.steam`) is required,
  the module warns without it.
* Offline (`vm-steam-fhs`): the bootstrap unpacks into
  `~/.var/app/com.valvesoftware.Steam/data/Steam`, `steam.sh` detects
  Flatpak (`/.flatpak-info`), sets up the scout runtime, runs
  `steam-runtime-check-requirements`, whose Flatpak sub-sandbox check
  (`steam-runtime-launch-client --app-path= --share-pids -- /bin/sh -euc
  'echo "${DISPLAY+DISPLAY_is_set}"'`, a relaunch) passes, and starts the
  32-bit client, which stops with "Steam needs to be online to update".
  Steam needs `DISPLAY` in the environment it was launched with: the
  relaunch takes it from the caller's `run-environ` (Valve's
  steam-for-linux#10554), so a session must export `DISPLAY` to the
  systemd/D-Bus activation environment, as for Flathub's Steam.
* steamwebhelper (`-no-cef-sandbox`) is **still [unverified]**: offline the
  client never gets that far. Flathub's Steam runs under the same
  constraints (no user namespaces, Flatpak's seccomp filter, `/.flatpak-info`
  present), so Valve's Flatpak code path is the one taken; no extra
  argument is added.

Threats specific to relaunches (in addition to §9):

| threat | handled by |
|---|---|
| a relaunch wider than the app | the profile is re-read from the store and evaluated as a fresh launch; the request cannot add a permission, only drop network |
| `usr-fd`/`app-fd` exposing a host tree the app cannot see | `check_tree`: O_PATH directory, same inode at its path in the caller's root (`RESOLVE_IN_ROOT`, no links), reserved destinations (`/usr`, `/etc`, `/nix`, `/proc`, runtime dir, …) refused |
| a hostile `etc` in the runtime tree replacing identity files | flatnix's synthesized names always win; entries are plain names only, at most 4096, linked (not bound) from a read-only fd bind beneath the tree |
| caller variables steering the launcher | they go only into the sandbox's environment; the launcher and bwrap run with the portal-provided envp of the caller's `run-environ` (written by the launcher) and an empty bwrap envp; the fixed set cannot be overridden |
| sharing the caller's pid namespace | only for relaunches (same app, same permissions); sandbox-mode sub-sandboxes are refused |
| a caller steering the relaunch to another display | `DISPLAY` only with the X11 grant, `WAYLAND_DISPLAY` only as a plain name in the shared runtime dir with the Wayland grant; no mount or namespace is added and Landlock's scope is decided from the session's display, so only servers the caller reaches are reachable (§5.12 B) |
| a caller-prepared loader-cache directory | copied as data (links and files, bounded, no links followed on the host) into the relaunch's private directory, mounted only into it (§5.12 A) |
| a caller replacing the private loader-cache bind's destination (in the shared runtime dir) with a link | the bind is used only with bubblewrap 0.12 or later, which resolves destinations inside the new root and refuses to mount on a link; an older or setuid bwrap gets no bind (warning) (§5.12 A) |
