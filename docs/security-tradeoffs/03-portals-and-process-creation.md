# 3. Portals and process creation

Part of [Security trade-offs](../security-tradeoffs.md), which explains
the fields of each entry.

## 3.1 DynamicLauncher is opt-in

- **What.** Only apps with `apps.<name>.dynamicLauncher = true` can call
  the DynamicLauncher portal (menu launchers, web apps). For every other
  app the D-Bus proxy answers `AccessDenied`. Every other portal, and the
  portal's `version` property, stays reachable. Without the option, a
  session-bus `talk` or `own` grant that covers xdg-desktop-portal's
  connection (`org.freedesktop.portal.Desktop`,
  `org.freedesktop.background.Monitor`, or a wildcard over them) is lowered
  to `see` with a warning at launch. An app ID that covers one of those
  names does not start (exit 126). The rule composes with the Spawn rule
  of 3.3: the option opens the DynamicLauncher interface only, so an app
  with `dynamicLauncher = true` and Spawn access `none` reaches
  DynamicLauncher but still gets `AccessDenied` for `Spawn` and
  `SpawnSignal`.
- **Why.** Defence in depth: with the portal, an app can add menu entries
  that start it again later.
- **Risk.** With the option, the app can add menu entries that run
  `flatpak run` of itself, which the `flatpak` shim serves (3.5). An app
  with `--socket=session-bus` reaches the portal either way. flatnix never
  takes that grant from Flathub (4.3).
- **Default.** Off for every app. No Flathub app in the database has a
  grant that the rule above lowers.
- **Who is affected.** Apps that add their own menu entries (a browser's
  "install as app", game or shortcut launchers): they report that the
  portal refused. A wildcard grant loses `talk` to the other names it
  covers, which then need their own grant.
- **How to decide.** Turn it on only for an app whose launchers you want.
- **Recommended.** Leave it off, and set it per app.
- **Evidence.** [The DynamicLauncher portal is opt-in](../desktop-integration.md#the-dynamiclauncher-portal-is-opt-in);
  [architecture.md §6.7](../architecture.md#67-d-bus-proxy). Unit tests in
  `launcher/src/run/proxy.rs` (`portal_rules_deny_dynamic_launcher` and the
  grant tests) and `launcher/src/profile.rs`
  (`dynamic_launcher_default_off`). Checks: `vm-background`
  ("DynamicLauncher: not reachable without the opt-in, other portals are",
  "an installed launcher starts the app sandboxed"); `proxy-parity` (the
  portal rules, with the Spawn rule of 3.3, are the only other difference
  from Flatpak's proxy rules across the database).

## 3.2 Spawn: on by default, and what happens next to Flatpak

- **What.** The Spawn portal (`org.freedesktop.portal.Flatpak`) serves
  sub-sandboxes, `flatpak-spawn --sandbox`, zypak and relaunches. It is on
  by default (`spawn.enable = true`). flatnix runs its own copy of
  flatpak-portal (`flatnix-flatpak-portal.service`) with `FLATPAK` set to
  `flatnix-spawn`, and does not touch a Flatpak installation. Spawn calls
  from anything that is not a flatnix instance are refused. Only one
  program can own the bus name, so next to Flatpak:
  - With `services.flatpak.enable` and no explicit choice, flatnix gives
    way. Its service is not installed, Spawn for flatnix apps is off
    (`spawn.available = false`), and a warning says what that affects.
    Standalone Home Manager does the same when activation finds a host
    Flatpak's portal.
  - `spawn.interceptFlatpakPortal = true` makes the system Flatpak's portal
    start `flatnix-spawn`. It serves flatnix callers and `execv`s the real
    `flatpak` unchanged for everyone else.
  - An explicit `spawn.enable = true` next to Flatpak without the
    interception is an evaluation error (standalone Home Manager: an
    activation error).
- **Why.** Adding `services.flatpak.enable` to a working configuration must
  not break its build or activation, so flatnix gives way unless you choose
  otherwise. The interception is opt-in so that real Flatpak apps' Spawn
  calls never pass through `flatnix-spawn` unless you ask for it.
- **Risk.** Spawn is new attack surface: flatpak-portal's Spawn handler,
  `flatnix-spawn`'s request parser and its caller check run on the host
  for every request. Only apps with Spawn access `sandbox` or `all` (3.3)
  can send one. For an app with `none`, the default, the D-Bus proxy
  answers `Spawn` and `SpawnSignal` with `AccessDenied`, so none of that
  code sees the request. `flatnix-spawn` checks the access again, as a
  second layer. An app with `--socket=session-bus` has no proxy and can
  reach Spawn whatever its access; there only `flatnix-spawn`'s check
  applies, after it has parsed the request. flatnix never takes that grant
  from Flathub (4.3). With `interceptFlatpakPortal`, a bug in the caller
  check of `flatnix-spawn` would also affect real Flatpak apps' Spawn
  calls. When
  flatnix gives way, flatnix apps that need Spawn lose it: zypak apps
  cannot start their renderers, Steam cannot start games, and the Chromium
  defaults change (3.4).
- **Default.** On, with flatnix's own portal (mode A in
  [spawn.md](../spawn.md)). Off with a warning next to
  `services.flatpak.enable`.
- **Who is affected.** Hosts with `services.flatpak.enable`, or a host
  Flatpak under standalone Home Manager. Apps that use Spawn: zypak apps,
  Steam, and users of `flatpak-spawn --sandbox`.
- **How to decide.** Without Flatpak, keep the default. With Flatpak, set
  `interceptFlatpakPortal = true` if flatnix apps need Spawn (zypak
  browsers and Electron apps, Steam) and you accept that real Flatpak
  apps' Spawn calls pass through `flatnix-spawn`. Set `spawn.enable =
  false` if they do not, to silence the warning.
- **Recommended.** The default. Next to Flatpak, with zypak or Steam in
  use, `spawn.interceptFlatpakPortal = true`. After a switch that changes
  the Spawn wiring, restart the portal unit once
  ([After changing the Spawn configuration](../configuration.md#after-changing-the-spawn-configuration)).
- **Evidence.** [The Spawn portal](../configuration.md#the-spawn-portal);
  [spawn.md §0 (D2a), §2.2, §2.4](../spawn.md#22-wiring-modules). Checks:
  `vm-spawn` ("a host process cannot use Spawn", "pass-through for
  non-flatnix callers is unchanged", identity checks),
  `vm-spawn-intercept`, `eval-spawn-modes`, `spawn-portal-conflict`,
  `spawn-host-portal-check`, `spawn-units`, `spawn-report`.

## 3.3 Spawn access: `none` by default, `all` for relaunches (Steam)

- **What.** flatnix gives each app a Spawn access level:
  - `none`: the app cannot call Spawn. The D-Bus proxy answers `Spawn` and
    `SpawnSignal` with `org.freedesktop.DBus.Error.AccessDenied`. The rest
    of the Flatpak portal stays reachable: its `version` and `supports`
    properties, which zypak and pressure-vessel read before they try
    Spawn, and `CreateUpdateMonitor`. A session-bus `talk` or
    `own` grant that covers `org.freedesktop.portal.Flatpak` (exactly or
    through a wildcard such as `org.freedesktop.portal.*`) is lowered to
    `see` with a warning at launch, and an app ID that covers the name
    does not start (exit 126). No app in the Flathub database has such a
    grant.
  - `sandbox`: sub-sandboxes, each strictly narrower than the caller: no
    home, no app data, no D-Bus, and only the display, sound and devices
    the caller has and asks for.
  - `all`: also relaunches, the same app with the same permissions,
    optionally with its own `/usr` and `/app`, optionally in the caller's
    pid namespace.

  zypak apps get `sandbox` automatically. Nothing else is derived from the
  app.
- **Why.** Flatpak lets every app call Spawn and checks no per-app
  permission. In flatnix, sub-sandboxes and relaunches run new code, so
  flatnix allows them only where needed. Flathub metadata has no permission
  for Spawn, so nothing in an app's metadata says which apps need it.
- **Risk.** `all` runs a second full instance from a caller-chosen `/usr`
  and reaches more new code. It also lets a process that confined itself
  (a renderer, a sub-process with its own seccomp filter) start an
  unconfined copy of the app. `sandbox` is safe by construction but
  exposes the sub-sandbox code, and with `sandbox` or `all` the request
  reaches flatpak-portal and `flatnix-spawn` before the access check.
  With `none` the request stops at the D-Bus proxy.
- **Default.** `spawn.defaultAccess = "none"`: an app without
  `apps.<name>.spawn` cannot reach Spawn or SpawnSignal through its D-Bus
  proxy. Every widening shows up where you look for it:
  - The report marks each app whose `apps.<name>.spawn` is `all` with
    `CHECK: Spawn access all (apps.<name>.spawn): the app can relaunch
    itself with a /usr and /app of its choosing; a sub-process that
    confined itself can start an unconfined copy`.
  - `spawn.defaultAccess = "all"` gives an evaluation warning that names
    the level and says that it applies to every app without its own
    `apps.<name>.spawn`. The report's `Spawn:` line then reads
    `Spawn: <status>, default access all (every app without
    apps.<name>.spawn)`, and the apps are not marked one by one, so the
    report stays readable. `"sandbox"` gives no warning, because a
    sub-sandbox is strictly narrower than its caller; the `Spawn:` line
    still names it.
  - An app with Spawn access (`sandbox` or `all`) and
    `allowUserNamespaces` (1.1) is marked with `CHECK: Spawn with
    allowUserNamespaces: requests that join the app's pid namespace
    (EXPOSE_PIDS, SHARE_PIDS, e.g. pressure-vessel) are refused; requests
    with a new pid namespace still work`. The launcher refuses these
    requests at run time (exit 125). The build does not fail, because
    `flatpak-spawn --sandbox` and relaunches without `SHARE_PIDS` keep
    working. Only zypak, which always needs `EXPOSE_PIDS`, is a build
    error next to `allowUserNamespaces`.
  - Access that `apps.<name>.spawn` sets while Spawn is off gets its own
    `CHECK` (3.2); the two lines above appear only while Spawn is on.
  - The default can also be too narrow. A sandboxed multi-arch FHS
    environment (`buildFHSEnv` with 32-bit libraries, the shape of Steam,
    Lutris and Heroic in nixpkgs) whose access is `none` only
    because neither `apps.<name>.spawn` nor `spawn.defaultAccess` set
    another gets an evaluation warning that names it. Such game launchers
    start their container runtime through Spawn, and Steam stops at its
    first start without it. The warning grants nothing; setting
    `apps.<name>.spawn` to any value, `"none"` included, silences it.
- **Who is affected.** Steam needs `all`: the Steam Linux Runtime,
  pressure-vessel and Steam's start-up check relaunch Steam. With
  `sandbox`, a refused relaunch exits 125 with an error that names
  `apps.<name>.spawn = "all"`. With `none` the request stops at the
  proxy, so the launcher cannot add a hint at run time. The app reports
  the refusal in its own words: a D-Bus error,
  `org.freedesktop.DBus.Error.AccessDenied` on
  `org.freedesktop.portal.Flatpak.Spawn`, or, for Steam, a dialog that it
  needs "a working D-Bus session bus and flatpak-portal service". Either
  means the app needs `apps.<name>.spawn`. The evaluation warning about
  multi-arch FHS environments (above) names Steam before its first start.
  With the recommended configuration Steam's report
  line has the `all` `CHECK`; that is expected. Apps that call
  `flatpak-spawn --sandbox` need `sandbox`.
- **How to decide.** Grant per app the lowest level that works.
  `defaultAccess = "sandbox"` or `"all"` moves every app towards Flatpak's
  behaviour. Read every `all` `CHECK` in the report as a list of the apps
  that can start an unconfined copy of themselves, and remove the ones that
  do not need it. Do not combine `allowUserNamespaces` with an app that
  needs `SHARE_PIDS` relaunches (Steam): those relaunches are refused.
- **Recommended.** `security.flatnix.apps.steam.spawn = "all";` and nothing
  else unless an app asks for it. Keep `spawn.defaultAccess = "none"`.
- **Evidence.** [spawn.md §5.1, §5.2](../spawn.md#51-who-may-spawn-what);
  [architecture.md §6.7](../architecture.md#67-d-bus-proxy). Checks:
  `vm-spawn` ("spawn = none: the proxy refuses Spawn and SpawnSignal;
  spawn = sandbox cannot relaunch", "sandbox mode: narrower than the
  caller", "a sub-sandbox record has spawn = none"), `vm-steam-fhs`. Unit
  tests in `launcher/src/spawn/policy.rs`, in `launcher/src/run/proxy.rs`
  (`spawn_none_denies_spawn_at_the_proxy`,
  `spawn_none_lowers_grants_covering_the_flatpak_portal`,
  `app_id_covering_the_flatpak_portal_is_refused_without_spawn`,
  `portal_grant_warning_names_every_option`) and in
  `launcher/src/profile.rs` (`spawn_access_absent_is_none`), and the
  dry-run launches of `launcher/tests/run_refusals_cli.rs`
  (`spawn_access_reaches_the_proxy`, `portal_grant_warning_names_every_option`).
  `proxy-parity` lists the Spawn rule as an intended difference from
  Flatpak's proxy rules for every app in the database; the
  pid-namespace refusal: `userns_apps_refuse_joined_sub_instances` in
  `launcher/src/run/sub.rs`.
  `test_report_spawn_access` and `test_report_spawn_header` in
  `lib/tests/test_mkprofile.py` check the report lines: the `all` `CHECK`
  only for `apps.<name>.spawn`, none for zypak apps, for `sandbox`, for
  `none` or for passthrough groups, the `allowUserNamespaces` `CHECK` for
  `sandbox` and `all`, and nothing new while Spawn is off.
  `spawn-report` checks the same lines in a built report.
  `eval-spawn-modes` and `eval-home-manager-stub` check that
  `spawn.defaultAccess = "all"` gives exactly one warning and that
  `"none"` and `"sandbox"` give none. `eval-home-manager-nixos` checks that
  Home Manager inside NixOS does not repeat the NixOS warning for an
  inherited value. `eval-warnings` checks the multi-arch FHS warning:
  exactly one for a multi-arch FHS environment and for Steam (NixOS and
  Home Manager), none once `apps.<name>.spawn` is set (under the pname or
  the app ID), `spawn.defaultAccess` is not `none` or Spawn is off.

## 3.4 Chromium and Electron: `chromiumSandbox`

- **What.** Inside flatnix, Chromium's own sandbox cannot start by itself:
  there are no user namespaces and no setuid helper. You choose one of
  three modes per kind (`chromiumSandbox.browsers`,
  `chromiumSandbox.electron`) or per app:
  - `zypak`: wrapped. zypak runs every sandboxed child process in a Spawn
    sub-sandbox with its own pid and network namespace, no home, no app
    data, no D-Bus, and Chromium's seccomp filter on top. chrome://sandbox
    reports "adequately sandboxed". Needs Spawn; without it, this mode is
    an evaluation error.
  - `disabled`: wrapped, with Chromium's sandbox off
    (`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`). Only the flatnix
    sandbox around the whole app isolates the renderers.
  - `unsandboxed-app`: not wrapped at all. Chromium's sandbox works as on
    any desktop, but the browser has your whole home and session.
- **Why.** `zypak` keeps both sandboxes: flatnix's around the app and
  Chromium's around each renderer. The two other modes each give one up,
  so they are the fallback where Spawn is not available.
- **Risk.**
  - `disabled`: a compromised renderer has everything the app has.
  - `unsandboxed-app`: flatnix does not sandbox the app. The signal that
    detects a Chromium-family browser is declared by the package and easy
    to forge, so under this mode any package can claim to be such a
    browser and stay unwrapped.
  - `zypak`: Electron windows that the app itself creates with
    `webPreferences.sandbox = false` are not sandboxed by Chromium, as on
    the host. They are still inside flatnix.
- **Default.** With Spawn available (`spawn.available`): `zypak` for both.
  Without Spawn (for example next to `services.flatpak.enable` without
  `interceptFlatpakPortal`): browsers `unsandboxed-app`, Electron
  `disabled`.
- **Who is affected.** Chromium-family browsers and Electron apps. The
  report marks `disabled` with `CHECK: Chromium's own sandbox is DISABLED`
  and `unsandboxed-app` with `CHECK`. Qt WebEngine and Gecko apps are not
  affected.
- **How to decide.** Keep `zypak` where Spawn is available. Without Spawn,
  choose between keeping the browser wrapped without Chromium's sandbox
  (`disabled`, which fails closed against a forged signal) and running it
  unwrapped with Chromium's sandbox (`unsandboxed-app`).
- **Recommended.** Make Spawn available (3.2) and keep the default. If you
  cannot, set `chromiumSandbox.browsers = "disabled"` so that no package can
  stay unwrapped by claiming to be a browser.
- **Evidence.** [Chromium and Electron apps](../apps.md#chromium-and-electron-apps);
  [spawn.md §6](../spawn.md);
  [architecture.md §1, §8 item 3, §9.2](../architecture.md#92-chromium-and-electron-zypak).
  Checks: `vm-zypak`, `vm-zypak-off`, `vm-electron`,
  `vm-electron-inner-sandbox`, `eval-chromium-sandbox`.

## 3.5 The `flatpak` shim

- **What.** The Background portal (autostart) and the DynamicLauncher
  portal write `flatpak run --command=<cmd> <appId> <args>` lines. The
  session, `systemd-xdg-autostart-generator` or the portal run them later
  through `PATH`. flatnix installs a `flatpak` shim first in `PATH`: on
  NixOS in the system profile, and in a profile of its own ahead of all
  others. `flatpak run` of an installed flatnix app's ID starts that app in
  its sandbox. Every other call goes to the real `flatpak` unchanged. As
  defence in depth:
  - a line runs only for the app of the entry it was started from;
  - a portal-shaped line runs only if it is word for word the line of an
    entry the portals wrote for that app;
  - `--file-forwarding` and every option that would change the sandbox are
    refused (exit 125).
- **Why.** Without the shim these lines reach a `flatpak` that does not
  know flatnix apps, so autostart entries and app-installed launchers do
  not start. Next to a real Flatpak the shim would handle every call to
  the system's `flatpak`, and it refuses some command lines of real Flatpak
  apps too (see Risk), so flatnix installs it there only when you ask.
- **Risk.**
  - The shim runs with your rights. An app that can write
    `~/.config/autostart` can already run any host command there.
  - A `flatpak` command exists on `PATH` even without Flatpak, and scripts
    that test for `flatpak` on `PATH` find it. Without a real `flatpak` the
    shim answers only `run` (flatnix apps), `ps` and `kill` (flatnix
    instances); every other call exits 127.
  - Your own `flatpak run --command=X <appId>` from a shell, with
    `--command=` as the first option, has the portals' form. The shim
    refuses it (exit 125, with a hint) unless it is the line of an entry
    the portals wrote for that app. This holds for every app ID, real
    Flatpak apps included, whenever the shim is the `flatpak` that runs it.
    Put another option first: `flatpak run --user --command=X <appId>`.
    For flatnix apps, `--devel`, `--sandbox`, `--filesystem=`, `--env=`,
    `--cwd=` and the other per-run options are refused too.
  - Next to a real Flatpak the shim is off by default. The portal-written
    lines of flatnix apps then reach the real `flatpak` and fail, or start
    a real Flatpak app of the same ID, and the real `flatpak` runs them
    without the shim's checks.
  - Standalone Home Manager: the shim is in `~/.nix-profile/bin`. Where the
    systemd user manager's `PATH` does not have it first, the lines reach
    another `flatpak`; activation warns.
  - DynamicLauncher entries get no `TryExec`, so they stay in the menu
    after the app is removed. Starting one then fails.
- **Default.** `flatpakShim.enable = null`: on without Flatpak, off with a
  warning next to `services.flatpak.enable`. Under standalone Home Manager,
  a host `flatpak` found at run time takes every call.
- **Who is affected.** Apps that use the Background portal or
  DynamicLauncher; users who type `flatpak run --command=...`; hosts with
  Flatpak.
- **How to decide.** Next to Flatpak, set `flatpakShim.enable = true` if the
  autostart entries and launchers of flatnix apps should work. Set it to
  `false` to silence the warning if they need not.
- **Recommended.** The default without Flatpak; `true` next to Flatpak.
  Standalone Home Manager on another distribution: put `~/.nix-profile/bin`
  first in the user manager's `PATH` (`~/.config/environment.d/`).
- **Evidence.** [The `flatpak` shim](../desktop-integration.md#the-flatpak-shim);
  [architecture.md §6.15](../architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix);
  [roadmap-v2.md §0](../roadmap-v2.md). Checks: `vm-background` (wiring,
  binding, launchers without a signal, planted autostart entries),
  `vm-background-flatpak`, `eval-flatpak-shim`, `flatpak-shim-index`.
  Tests in `launcher/tests/shim_cli.rs`, and the `shim_argv` fuzz target.
