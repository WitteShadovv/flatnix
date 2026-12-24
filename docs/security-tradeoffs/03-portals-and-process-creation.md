# 3. Portals and process creation

Part of [Security trade-offs](../security-tradeoffs.md), which explains the
fields of each entry.

## 3.1 DynamicLauncher is opt-in

- **What.** Only apps with `apps.<name>.dynamicLauncher = true` can call the
  DynamicLauncher portal (menu launchers, web apps). For every other app the
  D-Bus proxy answers `AccessDenied`. Every other portal stays reachable, and
  so does this portal's `version` property.

  At launch the launcher reads the host's interface files, so a host portal
  newer than flatnix's list works too. It never adds DynamicLauncher or the
  Flatpak portal's own interface that way. `Spawn` on that interface follows
  [3.3](#33-spawn-access-none-by-default-all-for-relaunches-steam).

  Without the option:
  - A session-bus `talk` or `own` grant that covers xdg-desktop-portal's
    connection is lowered to `see` with a warning at launch. These are grants
    of `org.freedesktop.portal.Desktop`, `org.freedesktop.background.Monitor`
    or a wildcard over them.
  - An app ID that covers one of those names does not start (exit 126).

  An `own` grant of any name in `org.freedesktop.portal.*`, and an app ID in
  that namespace, are refused whatever the options say
  ([9](09-smaller-trade-offs.md#9-smaller-trade-offs)). The option opens only
  the DynamicLauncher interface. An app with `dynamicLauncher = true` and Spawn
  access `none` still gets `AccessDenied` for `Spawn` and `SpawnSignal`.
- **Why.** With the portal, an app can add menu entries that start it again
  later. Most apps don't need that.
- **Risk.** With the option, the app can add menu entries that run `flatpak
  run` of itself. The `flatpak` shim serves them (3.5). Without the shim these
  lines reach the real `flatpak`. They don't start, or they run under an
  installed Flatpak of the same ID with that Flatpak's permissions (4.5). These
  can include grants that flatnix withholds (4.3).

  While the shim is off, the build warns and names the apps that have the
  option, also after an explicit `flatpakShim.enable = false`. Their report
  `CHECK` line says that the shim is off. Standalone Home Manager with
  `flatpakShim.enable = null` can't see a host `flatpak` at evaluation. The
  shim is built in and yields to a host `flatpak` found at run time. There
  `flatpakShim.active` and the report still say on, and the activation warning
  about that `flatpak` names the apps.

  The warning tells you that these launchers do not work. It does not close the
  route. A compromised flatnix app reaches a same-ID Flatpak through the shared
  data directory anyway (4.5). While the shim is off, it also does so through
  the Background portal, which needs no flatnix option (3.5). An app with
  `--socket=session-bus` reaches the portal either way. flatnix never takes
  that grant from Flathub (4.3).

  **Interfaces from the host.** The launcher adds every
  `org.freedesktop.portal.<X>.xml` it finds in `dbus-1/interfaces` below
  `$XDG_DATA_DIRS` (default `/usr/local/share:/usr/share`) and
  `/run/current-system/sw/share`. This has two risks:
  - An interface that a future host portal adds becomes reachable before anyone
    has reviewed it. It could have the same kind of effect as DynamicLauncher.
  - Whoever can write to one of those directories decides which interface names
    get a `--call` rule. For a per-user profile such as `~/.nix-profile` that
    is the user and any program running as the user outside a sandbox.

  Such a file does not create a service. Calls on an added interface still
  reach only the portal names, which answer only for interfaces the running
  portal implements. Names must be D-Bus interface names that start with
  `org.freedesktop.portal.`, so a file can't add a rule for another service or
  for a backend (`org.freedesktop.impl.portal.*`). It can never add
  DynamicLauncher or `org.freedesktop.portal.Flatpak`. Flatpak's proxy allows
  every interface on the portal names (`*`).
- **Default.** Off for every app. No Flathub app in the database has a grant
  that the rule above lowers. The host interface lookup is always on and has no
  option. Without it, a portal newer than flatnix's list would advertise an
  interface through its `version` property and then answer `AccessDenied`,
  which breaks apps.
- **Who is affected.** Apps that add their own menu entries, such as a
  browser's "install as app" and game or shortcut launchers. They report that
  the portal refused. A wildcard grant loses `talk` to the other names it
  covers, which then need their own grant.
- **How to decide.** Turn it on only for an app whose launchers you want, and
  only while the `flatpak` shim is on (3.5). For the host interface lookup,
  keep the directories in `$XDG_DATA_DIRS` writable only by their owner. Read
  the release notes when you update the host's xdg-desktop-portal.
- **Recommended.** Leave it off, and set it per app.
- **Evidence.** [The DynamicLauncher portal is
  opt-in](../desktop-integration.md#the-dynamiclauncher-portal-is-opt-in) and
  [architecture.md §6.7](../architecture.md#67-d-bus-proxy).
  - Unit tests in `launcher/src/run/proxy.rs`
    (`portal_rules_deny_dynamic_launcher`,
    `portal_rules_follow_the_hosts_portal_interfaces` and the grant tests) and
    `launcher/src/profile.rs` (`dynamic_launcher_default_off`).
  - `vm-background`: "DynamicLauncher: not reachable without the opt-in, other
    portals are" and "an installed launcher starts the app sandboxed".
  - `portal-interfaces`: flatnix's fixed list has every portal interface of the
    packaged xdg-desktop-portal but DynamicLauncher. A host without interface
    files gets that list.
  - `proxy-parity`: the portal rules and the Spawn rule of 3.3 are the only
    other difference from Flatpak's proxy rules across the database.
  - `eval-flatpak-shim`: the build warning with the shim off (unset next to
    Flatpak, and `false` with and without Flatpak). It also covers its absence
    with the shim on and the Home Manager cases.
  - `test_report_dynamic_launcher_shim_off` in `lib/tests/test_mkprofile.py`:
    the report line.

## 3.2 Spawn: on by default, and what happens next to Flatpak

- **What.** The Spawn portal (`org.freedesktop.portal.Flatpak`) serves
  sub-sandboxes, `flatpak-spawn --sandbox`, zypak and relaunches. It is on by
  default (`spawn.enable = true`). flatnix runs its own copy of flatpak-portal
  (`flatnix-flatpak-portal.service`) with `FLATPAK` set to `flatnix-spawn`, and
  does not touch a Flatpak installation. Spawn calls from anything that is not
  a flatnix instance are refused. Only one program can own the bus name, so
  next to Flatpak:
  - With `services.flatpak.enable` and no explicit choice, flatnix gives way.
    Its service is not installed, Spawn for flatnix apps is off
    (`spawn.available = false`), and a warning says what that affects.
  - Standalone Home Manager can't see a host Flatpak at evaluation. When
    activation finds a host Flatpak's portal, it warns and takes flatnix's
    service file out again. Spawn calls of flatnix apps then reach the host's
    portal and fail. `spawn.available` and the report still say on, because the
    configuration was built with Spawn. Apps are built in zypak mode and their
    sandboxed child processes fail to start. Nothing is unwrapped
    automatically.
  - `spawn.interceptFlatpakPortal = true` makes the system Flatpak's portal
    start `flatnix-spawn`. It serves flatnix callers and `execv`s the real
    `flatpak` unchanged for everyone else.
  - An explicit `spawn.enable = true` next to Flatpak without the interception
    is an evaluation error (standalone Home Manager: an activation error).
- **Why.** Adding `services.flatpak.enable` to a working configuration must not
  break its build or activation, so flatnix gives way by default. The
  interception is opt-in so that real Flatpak apps' Spawn calls pass through
  `flatnix-spawn` only if you ask for it.
- **Risk.** Spawn is new attack surface. flatpak-portal's Spawn handler,
  `flatnix-spawn`'s request parser and its caller check run on the host for
  every request.
  - Only apps with Spawn access `sandbox` or `all` (3.3) can send one. For an
    app with `none`, the default, the D-Bus proxy answers `Spawn` and
    `SpawnSignal` with `AccessDenied`, and `flatnix-spawn` checks the access
    again.
  - An app with `--socket=session-bus` has no proxy and can reach Spawn
    whatever its access. Only `flatnix-spawn`'s check applies there, after it
    has parsed the request. flatnix never takes that grant from Flathub (4.3).
  - With `interceptFlatpakPortal`, real Flatpak apps' Spawn calls depend on
    `flatnix-spawn`'s argument parsing, its configuration load and its routing.
    A call without either flatnix marker goes to the real `flatpak` with argv,
    environment and file descriptors unchanged, before any request parsing or
    caller check. A routing error refuses the call. A call with only one of the
    two markers exits 125. The caller check accepts only a running flatnix
    instance of that app with flatnix's runtime. So it refuses a real Flatpak
    app's call routed to flatnix's side.
  - When flatnix gives way, flatnix apps that need Spawn lose it. zypak apps
    can't start their renderers, Steam can't start games, and on NixOS the
    Chromium defaults change (3.4).
- **Default.** On, with flatnix's own portal (mode A in
  [spawn.md](../spawn.md)). Off with a warning next to
  `services.flatpak.enable`.
- **Who is affected.** Hosts with `services.flatpak.enable`, or a host Flatpak
  under standalone Home Manager. Apps that use Spawn: zypak apps, Steam, and
  users of `flatpak-spawn --sandbox`.
- **How to decide.** Without Flatpak, keep the default. With Flatpak, set
  `interceptFlatpakPortal = true` if flatnix apps need Spawn, as zypak
  browsers, Electron apps and Steam do. You then accept that real Flatpak apps'
  Spawn calls pass through `flatnix-spawn`. If they do not need it, set
  `spawn.enable = false` to silence the warning. Then also set
  `chromiumSandbox.browsers = "disabled"`, or browsers left automatic are not
  wrapped (3.4).
- **Recommended.** The default. Next to Flatpak, with zypak or Steam in use,
  `spawn.interceptFlatpakPortal = true`. After a switch that changes the Spawn
  wiring, restart the portal unit once ([After changing the Spawn
  configuration](../configuration.md#after-changing-the-spawn-configuration)).
- **Evidence.** [The Spawn portal](../configuration.md#the-spawn-portal) and
  [spawn.md §0, §2.2, §2.4](../spawn.md#22-wiring-modules). Checks: `vm-spawn`
  ("a host process cannot use Spawn", "pass-through for non-flatnix callers is
  unchanged", identity checks), `vm-spawn-intercept`, `eval-spawn-modes`,
  `spawn-portal-conflict`, `spawn-host-portal-check`, `spawn-units` and
  `spawn-report`.

## 3.3 Spawn access: `none` by default, `all` for relaunches (Steam)

- **What.** flatnix gives each app a Spawn access level:
  - `none`: the app can't call Spawn. The D-Bus proxy answers `Spawn` and
    `SpawnSignal` with `org.freedesktop.DBus.Error.AccessDenied`. The rest of
    the Flatpak portal stays reachable: `CreateUpdateMonitor`, and the
    `version` and `supports` properties that zypak and pressure-vessel read
    before they try Spawn.
  - `sandbox`: sub-sandboxes that are strictly narrower than the caller. They
    have no home, no app data and no D-Bus, and only the display, sound and
    devices the caller has and asks for.
  - `all`: also relaunches. That is the same app with the same permissions,
    optionally with its own `/usr` and `/app` and in the caller's pid
    namespace.

  With `none`, a session-bus `talk` or `own` grant that covers
  `org.freedesktop.portal.Flatpak` is lowered to `see` with a warning at
  launch. That includes a wildcard such as `org.freedesktop.portal.*`. An app
  ID that covers the name does not start (exit 126). No app in the Flathub
  database has such a grant. An `own` grant of a portal name is refused with
  any Spawn access ([9](09-smaller-trade-offs.md#9-smaller-trade-offs)).

  zypak apps get `sandbox` automatically. Nothing else is derived from the app.
- **Why.** Flatpak lets every app call Spawn. In flatnix, sub-sandboxes and
  relaunches run new code, so flatnix allows them only where needed. Flathub
  metadata has no permission for Spawn, so it does not say which apps need it.
- **Risk.** `all` runs a second full instance from a caller-chosen `/usr` and
  reaches more new code. It also lets a process that confined itself (a
  renderer, a sub-process with its own seccomp filter) start an unconfined copy
  of the app. `sandbox` never widens access but exposes the sub-sandbox code.
  With `sandbox` or `all` the request reaches flatpak-portal and
  `flatnix-spawn` before the access check. With `none` it stops at the D-Bus
  proxy.
- **Default.** `spawn.defaultAccess = "none"`. An app without
  `apps.<name>.spawn` can't reach Spawn or SpawnSignal through its D-Bus proxy.
  Wider access shows up like this:
  - The report marks each app whose `apps.<name>.spawn` is `all` with `NOTE:
    Spawn access all (apps.<name>.spawn): the app can relaunch itself with a
    /usr and /app of its choosing; a sub-process that confined itself can start
    an unconfined copy`.
  - `spawn.defaultAccess = "all"` gives an evaluation warning that names the
    level and says that it applies to every app without its own
    `apps.<name>.spawn`. The report's Spawn line then reads `Spawn (apps
    starting sandboxed helper processes): <status>, default access all (every
    app without apps.<name>.spawn)`, and the apps are not marked one by one.
    `"sandbox"` gives no warning, but the Spawn line names it.
  - An app with Spawn access (`sandbox` or `all`) and `allowUserNamespaces`
    (1.1) is marked with `CHECK: Spawn with allowUserNamespaces: requests that
    join the app's pid namespace (EXPOSE_PIDS, SHARE_PIDS, e.g.
    pressure-vessel) are refused; requests with a new pid namespace still
    work`. The launcher refuses these requests at run time (exit 125).
    `flatpak-spawn --sandbox` and relaunches without `SHARE_PIDS` keep working,
    so the build does not fail. Only zypak, which always needs `EXPOSE_PIDS`,
    is a build error next to `allowUserNamespaces`.
  - Access that `apps.<name>.spawn` sets while Spawn is off gets its own
    `CHECK` (3.2). The per-app lines above appear only while Spawn is on.

  The default can also be too narrow. Steam, Lutris and Heroic are multi-arch
  FHS environments in nixpkgs (`buildFHSEnv` with 32-bit libraries). Such game
  launchers start their container runtime through Spawn, and Steam stops at its
  first start without it. A sandboxed one gets an evaluation warning when
  neither `apps.<name>.spawn` nor `spawn.defaultAccess` is set. The warning
  grants nothing. Setting `apps.<name>.spawn` to any value, `"none"` included,
  silences it.
- **Who is affected.** Steam needs `all`, because the Steam Linux Runtime,
  pressure-vessel and Steam's start-up check relaunch Steam. Apps that call
  `flatpak-spawn --sandbox` need `sandbox`.
  - With `sandbox`, a refused relaunch exits 125 with an error that names
    `apps.<name>.spawn = "all"`.
  - With `none` the request stops at the proxy, so the launcher can't add a
    hint. The app shows a D-Bus error,
    `org.freedesktop.DBus.Error.AccessDenied` on
    `org.freedesktop.portal.Flatpak.Spawn`. Steam shows a dialog that it needs
    "a working D-Bus session bus and flatpak-portal service". Either means the
    app needs `apps.<name>.spawn`.
  - With the recommended configuration Steam's report line has the `all`
    `NOTE`. That is expected.
- **How to decide.** Grant per app the lowest level that works. `defaultAccess =
  "sandbox"` or `"all"` moves every app towards Flatpak's behaviour. The `all`
  lines in the report show which apps can start an unconfined copy of
  themselves. Remove the access from those that do not need it. Do not combine
  `allowUserNamespaces` with an app that needs `SHARE_PIDS` relaunches (Steam).
- **Recommended.** `security.flatnix.apps.steam.spawn = "all";` and nothing
  else unless an app asks for it. Keep `spawn.defaultAccess = "none"`. Access
  needs Spawn (3.2: `interceptFlatpakPortal` next to Flatpak). See 7.2 for
  Steam's full settings.
- **Evidence.** [spawn.md §5.1, §5.2](../spawn.md#51-who-may-spawn-what) and
  [architecture.md §6.7](../architecture.md#67-d-bus-proxy).
  - `vm-spawn` ("spawn = none: the proxy refuses Spawn and SpawnSignal; spawn =
    sandbox cannot relaunch", "sandbox mode: narrower than the caller", "a
    sub-sandbox record has spawn = none") and `vm-steam-fhs`.
  - Unit tests in `launcher/src/spawn/policy.rs`, `launcher/src/run/proxy.rs`
    (`spawn_none_denies_spawn_at_the_proxy`,
    `spawn_none_lowers_grants_covering_the_flatpak_portal`,
    `app_id_covering_the_flatpak_portal_is_refused_without_spawn`,
    `portal_grant_warning_names_every_option`) and `launcher/src/profile.rs`
    (`spawn_access_absent_is_none`).
  - The dry-run launches of `launcher/tests/run_refusals_cli.rs`
    (`spawn_access_reaches_the_proxy`,
    `portal_grant_warning_names_every_option`).
  - `proxy-parity` lists the Spawn rule as an intended difference from
    Flatpak's proxy rules for every app in the database.
  - The pid-namespace refusal: `userns_apps_refuse_joined_sub_instances` in
    `launcher/src/run/sub.rs`.
  - `test_report_spawn_access` and `test_report_spawn_header` in
    `lib/tests/test_mkprofile.py`: the `all` line only for `apps.<name>.spawn`,
    none for zypak apps, `sandbox`, `none` or passthrough groups, the
    `allowUserNamespaces` `CHECK` for `sandbox` and `all`, and nothing new
    while Spawn is off. `spawn-report` checks the same lines in a built report.
  - `eval-spawn-modes` and `eval-home-manager-stub`: `spawn.defaultAccess =
    "all"` gives exactly one warning, `"none"` and `"sandbox"` give none.
    `eval-home-manager-nixos`: Home Manager inside NixOS does not repeat the
    warning for an inherited value.
  - `eval-warnings`: exactly one multi-arch FHS warning for a multi-arch FHS
    environment and for Steam (NixOS and Home Manager). There is none once
    `apps.<name>.spawn` is set (under the pname or the app ID),
    `spawn.defaultAccess` is not `none` or Spawn is off.

## 3.4 Chromium and Electron: `chromiumSandbox`

- **What.** Inside flatnix, Chromium's own sandbox can't start by itself,
  because there are no user namespaces and no setuid helper. You choose one of
  three modes per kind (`chromiumSandbox.browsers`, `chromiumSandbox.electron`)
  or per app:
  - `zypak`: wrapped. zypak runs every sandboxed child process in a Spawn
    sub-sandbox with its own pid and network namespace. It has no home, no app
    data and no D-Bus, and Chromium's seccomp filter comes on top.
    chrome://sandbox reports "adequately sandboxed". This mode needs Spawn.
    Without it, it is an evaluation error.
  - `disabled`: wrapped, with Chromium's sandbox off
    (`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`). Only the flatnix sandbox
    around the whole app isolates the renderers.
  - `unsandboxed-app`: not wrapped at all. Chromium's sandbox works as on any
    desktop, but the browser has your whole home and session.
- **Why.** `zypak` keeps both sandboxes, flatnix's around the app and
  Chromium's around each renderer. The two other modes each give one up. They
  are the fallback where Spawn is not available.
- **Risk.**
  - `disabled`: a compromised renderer has everything the app has.
  - `unsandboxed-app`: flatnix does not sandbox the app. The package declares
    the signal that detects a Chromium-family browser. So under this mode any
    package can claim to be such a browser and stay unwrapped.
  - `zypak`: Electron windows that the app itself creates with
    `webPreferences.sandbox = false` are not sandboxed by Chromium, as on the
    host. They are still inside flatnix.
- **Default.** With Spawn available (`spawn.available`): `zypak` for both.
  Without Spawn (for example next to `services.flatpak.enable` without
  `interceptFlatpakPortal`): browsers `unsandboxed-app`, Electron `disabled`.

  Standalone Home Manager decides at activation (3.2). The apps are built in
  `zypak` mode and fail to start their child processes when a host Flatpak's
  portal is found. They stay wrapped, and the activation warning suggests
  `disabled` for both kinds. An explicit `spawn.enable = false` there makes
  `spawn.available` false, so browsers left automatic become `unsandboxed-app`
  on the next build.
- **Who is affected.** Chromium-family browsers and Electron apps. The report
  marks `disabled` with `CHECK: Chromium's own sandbox is DISABLED` and
  `unsandboxed-app` with `CHECK`. Qt WebEngine and Gecko apps are not affected.
- **How to decide.** Keep `zypak` where Spawn is available. Without Spawn,
  choose between the browser wrapped without Chromium's sandbox (`disabled`)
  and unwrapped with Chromium's sandbox (`unsandboxed-app`). A forged signal
  gains a package nothing under `disabled`.
- **Recommended.** Make Spawn available (3.2) and keep the default. If you
  can't, set `chromiumSandbox.browsers = "disabled"` so that no package can
  stay unwrapped by claiming to be a browser. The warnings about Spawn being
  off (NixOS evaluation, standalone Home Manager activation) also suggest
  `"disabled"` first.
- **Evidence.** [Chromium and Electron
  apps](../apps.md#chromium-and-electron-apps), [spawn.md §6](../spawn.md) and
  [architecture.md §1, §8 item 3,
  §9.2](../architecture.md#92-chromium-and-electron-zypak). Checks: `vm-zypak`,
  `vm-zypak-off`, `vm-electron`, `vm-electron-inner-sandbox` and
  `eval-chromium-sandbox`. `eval-spawn-modes` checks the warning texts. The
  NixOS one names `browsers = "disabled"`. The standalone Home Manager one
  names `browsers = "disabled"` and `electron = "disabled"` before
  `"unsandboxed-app"` and says what `spawn.enable = false` does.

## 3.5 The `flatpak` shim

- **What.** The Background portal (autostart) and the DynamicLauncher portal
  write `flatpak run --command=<cmd> <appId> <args>` lines. The session,
  `systemd-xdg-autostart-generator` or the portal run them later through
  `PATH`. flatnix installs a `flatpak` shim first in `PATH`. On NixOS it is in
  the system profile, and in a profile of its own ahead of all others. `flatpak
  run` of an installed flatnix app's ID starts that app in its sandbox. Every
  other call goes to the real `flatpak` unchanged. The shim also checks the
  lines:
  - A line runs only for the app of the entry it was started from.
  - A portal-shaped line runs only if it is word for word the line of an entry
    the portals wrote for that app.
  - `--file-forwarding` and every option that would change the sandbox are
    refused (exit 125).
- **Why.** Without the shim these lines reach a `flatpak` that does not know
  flatnix apps, so autostart entries and app-installed launchers do not start.
  Next to a real Flatpak the shim would handle every call to the system's
  `flatpak`. It would refuse some command lines of real Flatpak apps (see
  Risk). So flatnix installs it there only when you ask.
- **Risk.**
  - The shim runs with your rights. An app that can write `~/.config/autostart`
    can already run any host command there.
  - A `flatpak` command exists on `PATH` even without Flatpak, and scripts that
    test for it find it. Without a real `flatpak` the shim answers only `run`
    (flatnix apps), `ps` and `kill` (flatnix instances). Every other call exits 127.
  - Your own `flatpak run --command=X <appId>` from a shell, with `--command=`
    as the first option, has the portals' form. The shim refuses it (exit 125,
    with a hint) unless it is the line of an entry the portals wrote for that
    app. This holds for every app ID, also of real Flatpak apps, whenever the
    shim is the `flatpak` that runs it. Put another option first: `flatpak run
    --user --command=X <appId>`. For flatnix apps, `--devel`, `--sandbox`,
    `--filesystem=`, `--env=`, `--cwd=` and the other per-run options are
    refused too.
  - Next to a real Flatpak the shim is off by default. The portal-written lines
    of flatnix apps then reach the real `flatpak` and fail, or start a real
    Flatpak app of the same ID. That app runs with that Flatpak's permissions
    and with the command and arguments that the flatnix app chose, without the
    shim's checks.
    - The Background portal needs only the portal's own consent, and its
      permission store is shared with the same-ID Flatpak (4.5).
    - DynamicLauncher needs `apps.<name>.dynamicLauncher` (3.1). While the shim
      is off, the build warns and names the apps that have it (standalone Home
      Manager with `null`: the activation warning, 3.1).
    - To close this route, follow 4.5: one installation per app, or another ID
      with `apps.<name>.appId`.
  - Standalone Home Manager has the shim in `~/.nix-profile/bin`. Where the
    systemd user manager's `PATH` does not have it first, the lines reach
    another `flatpak`, and activation warns.
  - DynamicLauncher entries get no `TryExec`, so they stay in the menu after
    the app is removed. Starting one then fails.
- **Default.** `flatpakShim.enable = null`: on without Flatpak, off with a
  warning next to `services.flatpak.enable`. Under standalone Home Manager, a
  host `flatpak` found at run time takes every call.
- **Who is affected.** Apps that use the Background portal or DynamicLauncher,
  users who type `flatpak run --command=...`, and hosts with Flatpak.
- **How to decide.** Next to Flatpak, set `flatpakShim.enable = true` if the
  autostart entries and launchers of flatnix apps should work. If you don't
  need them, set it to `false` to silence the warning. Apps with
  `dynamicLauncher = true` still get a warning then, so remove the option from
  them too.
- **Recommended.** The default without Flatpak, and `true` next to Flatpak.
  With standalone Home Manager on another distribution, put
  `~/.nix-profile/bin` first in the user manager's `PATH`
  (`~/.config/environment.d/`).
- **Evidence.** [The `flatpak`
  shim](../desktop-integration.md#the-flatpak-shim), [architecture.md
  §6.15](../architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix)
  and [roadmap-v2.md §0](../roadmap-v2.md). Checks: `vm-background` (wiring,
  binding, launchers without a signal, planted autostart entries),
  `vm-background-flatpak`, `eval-flatpak-shim` and `flatpak-shim-index`. Tests
  in `launcher/tests/shim_cli.rs`, and the `shim_argv` fuzz target.
