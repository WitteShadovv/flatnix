# Changelog

All notable changes to flatnix are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); commit messages
follow [Conventional Commits](https://www.conventionalcommits.org/), so the
git history has the details.

## [Unreleased]

The first release (v1). Everything below is new.

### Spawn (v2, phase P1)

- `org.freedesktop.portal.Flatpak` Spawn for flatnix apps, on by default:
  sub-sandboxes (`flatpak-spawn --sandbox`, Spawn with `SANDBOX`). Upstream
  flatpak-portal stays the D-Bus front end; its `FLATPAK` program is the new
  `flatnix-spawn`, which builds sub-sandboxes for flatnix apps that are
  strictly narrower than the caller (docs/spawn.md). By default flatnix
  runs its own portal (`flatnix-flatpak-portal.service`) for flatnix apps
  and leaves Flatpak alone. Every launch writes an instance record
  (`$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`) and
  `FLATNIX_INSTANCE_ID` into `run-environ`.
- Opt-in `spawn.interceptFlatpakPortal`: the system Flatpak's
  `flatpak-portal.service` starts `flatnix-spawn`, which passes real Flatpak
  apps' Spawn calls to the real `flatpak` unchanged.
- With `services.flatpak.enable` and no choice, flatnix gives way (both
  portals need the same bus name; docs/spawn.md §2.4): no error, its own
  Spawn service is not installed, Flatpak is untouched, Spawn for flatnix
  apps is off, and a warning says what that affects (flatnix apps that
  use Spawn) and names `spawn.interceptFlatpakPortal = true` and
  `spawn.enable = false` (silences it). Standalone Home Manager does the
  same when activation finds a host Flatpak's portal: it prints the
  warning, succeeds, takes flatnix's D-Bus service file out again and
  stops flatnix's portal if it is running. An explicit
  `spawn.enable = true` there is an error. `interceptFlatpakPortal`
  without `services.flatpak.enable` (standalone Home Manager: without
  `spawn.realFlatpak`) and `spawn.realFlatpak` where it is not used are
  ignored with a warning, not an error. Read-only `spawn.available`
  and `spawn.status` give the effective state; the report starts with
  `Spawn: <status>` and marks apps that ask for Spawn while it is off.
  On NixOS a system or user package that brings its own
  `org.freedesktop.portal.Flatpak` service without
  `services.flatpak.enable` fails the build (`system.checks`).
- Options `spawn.{enable,interceptFlatpakPortal,defaultAccess,maxInstances,realFlatpak,flatpakPortalPackage}`,
  read-only `spawn.{available,status}`,
  and `apps.<name>.spawn`; profile `options.spawn` (default `none`;
  apps in zypak mode get at least `sandbox`). Nothing derives Spawn access
  from the app: relaunches need `apps.<name>.spawn = "all"`.
- Spawn needs flatpak-portal >= 1.18.6 (1.19.x: >= 1.19.4), the
  CVE-2026-133845 fix: older portals let a caller hand the portal's own fds
  to the spawned process.
- Tests: Spawn unit and CLI tests (check `spawn-units`), `vm-spawn`
  (flatnix's own portal), `vm-spawn-intercept` (the opt-in),
  `eval-spawn-modes`, `spawn-report` and `eval-spawn-portal-version`.

### Background portal, autostart and DynamicLauncher (v2)

- A `flatpak` shim (`security.flatnix.flatpakShim.enable`,
  docs/architecture.md §6.15) first in `PATH`: the `flatpak run` command
  lines that xdg-desktop-portal writes for the Background portal
  (autostart at login) and the DynamicLauncher portal (app-installed
  launchers) start flatnix apps in their sandbox; every other `flatpak`
  call reaches the real `flatpak` with its arguments unchanged.
- Profiles come only from store-backed app indexes
  (`/etc/flatnix/apps.json` on NixOS, with per-user sections for
  `users.users.<name>.packages` and Home Manager; a store index in
  standalone Home Manager); an index or profile outside `/nix/store` is
  refused, as is an app id two packages provide. The Exec line's arguments
  are only the sandboxed command's arguments; `--command` must be in the
  app's closure; options flatnix cannot honour (`--sandbox`,
  `--filesystem=`, ...) and `--file-forwarding` exit 125 instead of being
  ignored.
- Defence in depth, a portal-written line runs only for the app its entry
  names. The shim refuses `--file-forwarding` (no portal writes it) and, when it
  was started from a desktop entry it can identify (GLib's launch, a
  systemd-xdg-autostart-generator unit, also through a `Terminal=true`
  entry's terminal), requires the invocation to be `flatpak run` of the
  entry's `X-Flatpak`/`X-XDP-Autostart` app (no other flatnix or Flatpak
  app, no other subcommand). Without such an entry (launchers and
  autostart programs that set no signal), a line of the portals' form
  (`flatpak run --command=…`) runs only if it is exactly the line of an
  autostart entry or launcher the portals wrote for the requested app.
  Desktop entries are read exactly as GLib reads them (ASCII whitespace,
  group headers, `g_shell_parse_argv`); an entry with a key that only
  looks like `X-Flatpak`/`X-XDP-Autostart` is refused. An app id that is
  also an installed Flatpak is run by the real `flatpak`. Pass-through
  keeps the caller's SIGPIPE disposition and gives the real flatpak
  `flatpak` as argv[0].
- On by default without a system Flatpak; with `services.flatpak.enable`
  it is opt-in (`flatpakShim.enable = true` puts it in front of the
  system's `flatpak`), with a warning naming what happens without it (the
  lines reach the real Flatpak without the shim's checks). On NixOS its profile
  comes before every other one in `PATH` (also the systemd user
  manager's). Standalone Home Manager installs it but lets a host
  `flatpak` take every call unless `flatpakShim.enable = true`; activation
  warns, and also when the systemd user manager's `PATH` does not find the
  shim first.
- Without a real `flatpak`, the shim answers `flatpak ps` and
  `flatpak kill` for flatnix instances itself (`kill` checks that the
  process is that instance's sandbox).
- DynamicLauncher is opt-in per app (defence in depth):
  `apps.<name>.dynamicLauncher = true` (profile
  `options.dynamicLauncher`). The session-bus proxy replaces Flatpak's
  `--call=org.freedesktop.portal.*=*` with an allow-list of the portal
  interfaces without `org.freedesktop.portal.DynamicLauncher` (plus the
  standard `Properties`, `Introspectable` and `Peer` interfaces, so version
  discovery keeps working) and keeps `*` for the other portal services
  (documents, Flatpak, input methods, search); calls to that interface
  get `AccessDenied`. Without the option, a session-bus `talk`/`own`
  grant that covers a name of the portal's connection
  (`org.freedesktop.portal.Desktop`, `org.freedesktop.background.Monitor`,
  or a wildcard over them) is lowered to `see` with a warning, and an app
  ID that covers one does not start. The report marks apps that opt in
  with a `CHECK` (docs/architecture.md §6.7).
- Tests: `cargo test` (argv parsing, lines naming another app, store-backed
  lookup, pass-through), `eval-flatpak-shim`, `flatpak-shim-index`,
  `vm-background` and `vm-background-flatpak` (RequestBackground,
  systemd-xdg-autostart-generator, the background monitor and its kill,
  `flatpak ps`/`kill`, DynamicLauncher Install/Launch for an app that opts
  in and `AccessDenied` for one that does not while its other portal calls
  work, planted autostart entries, lines naming another app or carrying
  `--file-forwarding` through both portals).

### Chromium's own sandbox: zypak (v2, phases P0 and P2)

- `security.flatnix.chromiumSandbox.{browsers,electron}` and
  `apps.<name>.chromiumSandbox`: `zypak`, `disabled` or `unsandboxed-app`
  (docs/spawn.md §6). Default when Spawn is available (`spawn.available`;
  not with `services.flatpak.enable` unless `interceptFlatpakPortal`):
  `zypak` for both,
  so Chromium-family browsers and Electron apps keep Chromium's own sandbox:
  its sandboxed zygote and every renderer run in Spawn sub-sandboxes with
  Chromium's seccomp-bpf filter on top of flatnix's (chrome://sandbox:
  "adequately sandboxed"). Without Spawn: browsers are not wrapped
  (`chromium-own-sandbox`), Electron apps keep `ELECTRON_DISABLE_SANDBOX=1`;
  the report and the Spawn-off warning say so.
- The CLI sandboxes (`security.flatnix.cli`) detect Electron and Chromium
  runtimes by the same engine signatures instead of store names.
- `packages.<system>.zypak`: zypak with two patches (glibc ≥ 2.33 symbols,
  every sandbox-helper path) and flatnix's entry into it
  (`flatnix-zypak-launch`, an exec hook for nixpkgs' wrapper scripts).
- Profile field `command.wrapper`; Spawn accepts read-only exposes of store
  paths in the caller's closure.
- Report: `CHECK` for browsers left unwrapped, `NOTE` for zypak apps and for
  Gecko apps (their seccomp-bpf sandbox and broker stay active).
- Chromium, Electron and Gecko are recognised by names their engine code
  reads (`CHROME_DEVEL_SANDBOX`/`SBX_CHROME_API_PRV`,
  `ELECTRON_DISABLE_SANDBOX`, `XRE_GetBootstrap`) in the programs an app
  runs, never by package, program, helper or app names; the setuid
  helper's file name is found the same way. Qt WebEngine apps are not
  Chromium apps (manifest field `engine`; layer reason `program` replaces
  `closure`/`helper`).
- Sub-sandboxes of FHS-mode apps get the caller's FHS root and ld.so
  cache, so zypak works for Electron apps packaged from an AppImage
  (`appimageTools.wrapType2`), whose zygote exec failed with "No such file
  or directory" (missing ELF interpreter).
- The D-Bus proxy ignores SIGHUP, SIGINT and SIGTERM and exits with its
  sandbox, so stopping an app's service or scope (or logging out) no longer
  closes its buses before the app has shut down; Electron 33 aborted on the
  lost connection with SIGTRAP and a core dump.
- Tests: `vm-zypak`, `vm-zypak-off`, `eval-chromium-sandbox`, new
  `lib-tests` cases; `vm-electron` sets `chromiumSandbox = "disabled"`.

### Steam (v2, phase P3)

- Spawn relaunches (Spawn without `SANDBOX`, `flatpak-spawn` without
  `--sandbox`) for apps with `spawn = "all"`: the caller's own profile
  launched again, with pressure-vessel's `usr-fd` (a runtime tree at
  `/usr`, the caller's root at `/run/parent`), `app-fd`/`EMPTY_APP` and
  `SHARE_PIDS`. Every fd is checked against what the caller can see.
- Steam (`programs.steam.enable`) is sandboxed by default: it left the
  built-in excludes and runs in FHS mode as `com.valvesoftware.Steam` with
  Flathub's permissions (all devices for controllers, multiarch, devel,
  bluetooth, per-app `/dev/shm`, `persistent=.`), the 32-bit GPU closure.
  Set `apps.steam.spawn = "all"` so that the Steam Linux Runtime
  (pressure-vessel) can start its containers and Steam's start-up check
  passes, and `apps.steam.x11 = "flatpak"` so that the X11 policy keeps
  the X11 socket the Steam client needs (Flathub also grants `wayland`);
  flatnix has no built-in per-app value for either. The Spawn setting needs
  Spawn to be available (`spawn.available`; next to
  `services.flatpak.enable`: `spawn.interceptFlatpakPortal = true`).
  Without Spawn Steam stays sandboxed, but pressure-vessel cannot start
  games on the Steam Linux Runtime (every Proton game) and Steam's
  start-up check fails; the report marks Steam. Steam's data is in
  `~/.var/app/com.valvesoftware.Steam` (shared with a Flathub Steam).
  `steam-run` stays excluded (sandboxed on request).
- Test: `vm-steam-fhs` (offline: Steam's bootstrap and runtime setup start
  inside the sandbox; pressure-vessel-shaped relaunches).
- A relaunch with a caller-supplied `/usr` of an FHS app gives every glibc
  of the FHS root (`fhs.glibcEtc`) the same read-only `<glibc>/etc` links to
  `/etc/ld.so.cache` and `/etc/ld.so.conf` as FHS mode, so a Nix glibc that
  pressure-vessel takes over from `/run/parent` reads the runtime's cache
  (it found none before, and Steam's `steamrt64` client could not load
  `libXtst.so.6` from the runtime). Test: `vm-fhs-libs`.
- A relaunch with a custom `/usr` whose `etc/ld.so.cache` leads into the
  runtime dir (pressure-vessel in Flatpak mode:
  `$XDG_RUNTIME_DIR/pressure-vessel/ldso`) gets a private copy of that
  directory, so each container keeps its own regenerated cache. Before,
  Steam's client container and every game container shared one cache
  file, as under Flatpak, and only the first game of a Steam session
  started (`libffi.so.7: cannot open shared object file`). The copy is
  taken again (at most 3 times) when another pressure-vessel resets the
  directory during it. It needs bubblewrap 0.12 or later (its bind's
  destination is in a directory the caller can write; older bubblewrap
  follows links there): with an older or setuid bwrap the launcher warns
  and the directory stays shared. A deviation from Flatpak,
  docs/spawn.md §5.12 A. Test: `vm-fhs-libs`.
- A relaunch takes the caller's `DISPLAY` (with the X11 grant) and
  `WAYLAND_DISPLAY` (with the Wayland grant, a plain name in the runtime
  dir) instead of the session's, unless the caller also unsets them, so a
  game started by pressure-vessel under `gamescope -- %command%` opens in
  gamescope. Nothing else becomes reachable: `XAUTHORITY` stays flatnix's
  and Landlock's scope is decided from the session's display. `DISPLAY` is
  a deviation from Flatpak; `WAYLAND_DISPLAY` follows Flatpak except that
  paths and hidden names are refused; docs/spawn.md §5.12 B. A
  relaunch also keeps the session's `WAYLAND_DISPLAY` again (it had the
  Wayland socket but no variable naming it). Test: `vm-steam-fhs`.

### Sandboxing

- `XDG_SESSION_TYPE` inside the sandbox names the only display the app
  has: `x11` when it has X11 and no Wayland socket, `wayland` when it has
  Wayland and no X11; with both or neither it stays the host's value, and
  a value the app's own environment sets (`apps.<name>.environment`), or
  a Spawn or relaunch caller passes explicitly, wins. Chromium 140 to 156 (Electron 38 to 45) choose their display
  backend from this variable alone, so an x11-only Electron app on a
  Wayland session (Flathub's `--socket=x11` without Wayland, e.g. FTB)
  exited at start with "Failed to connect to Wayland display", and an app
  whose X11 the X11 policy withheld exited with "Missing X server" on a
  compositor started from a console (`XDG_SESSION_TYPE=tty`). Flatpak
  passes the host's value; Chromium 157 applies the same rule itself
  (architecture.md §6.6 step 6, `vm-x11-policy`, `vm-electron`).
  Chromium's process singleton needed no change: a stale `SingletonLock`
  after a crash is removed by Chromium on the next start, and a second
  launch reaches the running instance through the per-app `/tmp`, as in
  Flatpak (architecture.md §9.2, `vm-electron`).
- Opt-in `apps.<name>.allowUserNamespaces` for apps that build their own
  namespace sandbox, such as Gecko-based browsers (README "Firefox-based
  browsers"). It keeps `--unshare-user`, drops `--disable-userns` and uses
  the new flatnix-only `nsnomount` seccomp variant of the app's filter
  (profile `options.userNamespaces`): `unshare`, `chroot` and
  `clone(CLONE_NEWUSER)` are allowed, `mount`, `umount2` and `pivot_root`
  stay blocked (the cli sandbox's wider `userns` variant is unchanged).
  Firefox's content processes get their own
  user, network and IPC namespaces and chroot inside flatnix's sandbox
  (`vm-userns`). It is never set automatically. The report marks such
  apps with a `CHECK`, which also names the grants (`wayland`,
  `pulseaudio`, `xdg-run/pipewire-0`, ...) through which a chrooted
  process could hide or forge its `/.flatpak-info` towards services that
  identify clients by it. Spawn requests that join their pid namespace
  (`EXPOSE_PIDS`, `SHARE_PIDS`) are refused, and setting it together with
  `chromiumSandbox = "zypak"` is a build error.
- `security.flatnix.enable` for NixOS and Home Manager: every graphical app
  in `environment.systemPackages`, `users.users.<name>.packages` and
  `home.packages` starts in a bubblewrap sandbox built the way `flatpak run`
  builds one. Packages are not rebuilt; each gets a small wrapper
  derivation, and evaluation needs no import-from-derivation.
- Flathub permissions: a vendored snapshot of Flathub's built app metadata
  (`db/`), refreshed weekly by CI or with `nix run .#flathub-db-update`.
  Apps are matched by metainfo, desktop-file IDs, their program names and
  a curated alias table (`lib/data/aliases.json`). Unmatched apps get a strict
  default profile (a window and the GPU; no network, audio, host files or
  bus names).
- Grants that let an app run code on the host (`org.freedesktop.Flatpak`,
  `org.freedesktop.systemd1`, raw bus sockets, container sockets, writes to
  autostart, systemd, D-Bus service, `~/.local/bin` or shell and session
  start-up locations, or to a directory between them and `xdg-config`,
  `xdg-data` or the home directory (whole `xdg-config`, `xdg-data` and
  `~/.local` are broad grants, reported), and to other locations a host program runs or
  loads code from: compositor, GTK, dconf, git/ssh/gpg configs, shell
  extensions, browser profiles and native-messaging manifests, the user's
  Flatpak and Steam client trees) are never taken from Flathub; the report
  lists them as `CHECK`.
- Flatpak parity: `/.flatpak-info`, instance directories shared with real
  Flatpak (`flatpak ps` lists flatnix apps), `xdg-dbus-proxy` in its own
  bwrap with Flatpak's filtering, the accessibility bus, the document portal
  and `--file-forwarding`, Wayland `wp_security_context_v1` (engine
  `org.flatpak`), and Flatpak's seccomp filter in all 16 variants,
  byte-identical to Flatpak 1.18.6 on x86_64.
- Export sanitisation with Flatpak's export rules (architecture.md
  §5.4.1): desktop entries, autostart entries and D-Bus service files of a
  sandboxed app keep only Flatpak's allowed keys (`X-KDE-SubstituteUID`,
  `X-GNOME-Bugzilla-ExtraInfoScript`, `AutostartCondition` and the like are
  dropped), are parsed with GKeyFile's rules and written back in a
  canonical form, and must be `Type=Application` or `Service`; a D-Bus
  service file must be named `<Name>.service`; other files in
  `share/applications` (`mimeapps.list`, `defaults.list`) are not exported. Conditional or disabled
  autostart entries (and those tied to a GNOME session phase or hidden
  under systemd) become `Hidden=true` rather than starting at login.
  Exported MIME packages lose `<magic>`, `<root-XML>` and `<treemagic>`
  rules and get glob weight 5 (the
  generated MIME database is not exported); GNOME Shell search providers
  get `DefaultDisabled=true` and must name the app's own desktop ID and
  bus name; KRunner D-Bus plugins are filtered by name and bus name. The
  manifest lists every change in `exports`.
- Hardening beyond Flatpak: an environment allowlist, a read-only root with
  `$HOME` as a tmpfs, only the app's store closure mounted, refusal of
  setuid bwrap, and a guard on Flatpak's and flatnix's runtime bookkeeping
  directories.
- Read-only `extraBinds` and cli `binds` of a directory whose entries are
  symlinks into the store (a NixOS `environment.etc` directory such as a
  browser's managed policies) no longer show the app dangling links: the
  link targets' store paths are bound read-only with their closures and
  the directory is re-created with links to them. Links are only followed
  through root-owned paths and into the store; profile and system store
  paths stay out, and so does any store path whose closure holds one.
- X11 policy (`security.flatnix.x11`, per app `apps.<name>.x11`), default
  `wayland-preferred`: an app that declares Wayland (also conditionally)
  gets X11 only on a session without Wayland (its `x11` grant becomes
  `fallback-x11`). The policy only takes grants away; it adds no
  `wayland` and no toolkit-specific settings. `deny` removes the X11
  socket and `DISPLAY` everywhere (an X server that listens on TCP stays
  reachable for network apps; the report flags those that can also read
  the cookie), and
  `flatpak` keeps the declared permissions. The report marks X11 apps and
  every rewritten app `CHECK`. This changes what Flathub-matched apps with
  `wayland` and `x11` get on a Wayland session (234 Flathub apps): those
  that need X11 anyway have no window there until
  `apps.<name>.x11 = "flatpak"` is set, except X11-only clients, which keep
  their X11. The build keeps it only on positive evidence and removes it
  in every unclear case (fail-closed): no Wayland window code (xdg-shell,
  `xdg_wm_base`) in the programs the app runs (exec targets of its wrappers
  only; of a binary wrapper, the first argument of its embedded
  `makeCWrapper` command), the libraries they link or `dlopen()` through
  their `RUNPATH`, the ELF files of the app's own packages, the shared
  objects under `lib/` of the packages of those libraries and the shared
  objects in the library directories its wrappers name (`QT_PLUGIN_PATH`,
  `LD_LIBRARY_PATH`, whatever the variable); that search complete (no
  bound cut it short; a depth bound only when it hides a file to read);
  and a program the app runs, an ELF file of its package or a
  library directly in its `DT_NEEDED` list imports an X11 connection call
  (`XOpenDisplay`, `xcb_connect`, the X Toolkit's `XtOpenApplication` and
  kin) as an undefined dynamic symbol, which linking libX11 alone does not
  do (docs/wayland-only.md 2.6, with measurements: xterm, xeyes, st, feh,
  mupdf-x11, emacs' Lucid build and Octave keep X11; GTK, Qt 5 and 6, SDL,
  Electron/Chromium, Firefox, Wine, Python, Eclipse and Nyxt apps lose it,
  and so do apps that need X11 but that the detection cannot tell apart:
  Java apps, whose JDK links GTK 3 or puts it on `LD_LIBRARY_PATH`,
  tigervnc's viewer, the Steam client).
  The report says `CHECK: X11 kept: <program> uses X11 (imports <symbol>)
  and has no Wayland client code` or `CHECK: X11 removed
  (wayland-preferred): no Wayland window code found, but no X11-only
  evidence either`; the manifest's `x11.detection` has the evidence. An
  explicit `apps.<name>.x11` overrides the detection, and it never adds
  X11. Apps that have a Wayland backend but force X11 themselves
  (`GDK_BACKEND=x11`, SDL's x11 driver) need `apps.<name>.x11 = "flatpak"`
  as well.
- Landlock IPC scoping (`security.flatnix.landlock`, default `auto`, Linux
  6.12+): the sandbox cannot connect to abstract unix sockets created
  outside it (with `--share=network`: the X server's, other sandboxes',
  host services') nor signal processes outside it. Apps granted X11 and the
  network get the signal scope only. Stricter than Flatpak. Without
  Landlock, an app with the network refuses to start under `x11 = "deny"`
  (`apps.<name>.landlock = "off"` accepts the risk), and under `wayland-preferred` the launcher warns that the X server's
  abstract socket stays reachable.
- A launch without Landlock on Linux 6.12 or later, which always has
  Landlock ABI 6, now warns on stderr and names the cause: Landlock is
  built in but missing from `lsm=` (on NixOS: from `security.lsm`), the
  kernel has no Landlock syscalls (built without
  `CONFIG_SECURITY_LANDLOCK`, or a seccomp filter blocks them), or another
  probe error. Before, `auto` only logged a debug line, so the missing IPC
  scoping went unnoticed. On older kernels it stays a debug line; the
  errors of `require` and of `x11 = "deny"` with the network name the same
  cause; `landlock = "off"` silences it (security-tradeoffs.md 1.2,
  `vm-landlock-unavailable`).
- Launch points are rewritten: `bin/*`, desktop files, D-Bus services,
  systemd user units and autostart entries all go through the launcher.
  Shell start-up and completion scripts and plugin directories of sandboxed
  packages are not exported.
- Chromium- and Electron-based apps start with Chromium's own sandbox
  disabled (`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`), because it
  cannot work inside flatnix; the report marks them.
- FHS mode for `buildFHSEnv` packages (`fhs.enable`, default on): flatnix
  builds the package's FHS root inside its own sandbox instead of running
  the package's bubblewrap script, without the host `/etc` or host
  directories; multi-arch roots get the `multiarch` seccomp filter, so
  32-bit programs run. The package's own bubblewrap options are not
  applied. Each launcher of a package runs its own `runScript` (found from
  its bubblewrap script's `/init`); a launcher whose program cannot be
  told apart fails the build. Steam is sandboxed (see Steam above); the
  other game launchers stay excluded for now; `steam-run` is sandboxed on
  request (`extraPackagesToWrap`).
- Restrictions from `flatpak override` and Flatseal files apply to the
  flatnix app of the same ID; their grants do not. A broken override file
  (one GLib cannot parse, or with an invalid value) stops the launch with
  exit status 125 and names the file and line, as in Flatpak, instead of
  being ignored with a warning, so a restriction such as `!network` is
  never silently lost. A file that exists but cannot be read stops the
  launch too (Flatpak ignores it); the same applies to `runtimeOverrides`
  files.
- Desktop components (bars, shells, launchers, notification daemons, lock
  screens, display tools) are recognised from generic signals, not program
  names: client code of privileged Wayland protocols of two or more kinds
  in their programs (followed through wrappers and shared libraries; a
  library of another package counts for one kind at most), a user unit
  bound to `graphical-session.target` (not an app's own D-Bus activation
  unit), or a D-Bus service for a session-infrastructure name. They stay
  unsandboxed and the report lists them with the evidence;
  `desktopComponents = "report-only"` sandboxes them anyway.
- Launcher-only packages (`makeDesktopItem`, Home Manager's
  `xdg.desktopEntries`) follow the program they start: an entry that runs
  only an app's own commands gets that app's identity and permissions (or
  stays unsandboxed like an excluded target's own entry). Entries the
  configuration wrote (`xdg.desktopEntries`, recognised by name and by
  saying what is configured; the new `security.flatnix.userLaunchers`) are
  trusted like it: any arguments, and glue (a script or small helper)
  stays unsandboxed. Every other entry is sandboxed as an unknown app. An
  entry for a desktop component without desktop entries of its own (a
  shell its runtime starts) stays unsandboxed. The report lists the
  entries left alone with all their `Exec` lines, marking `CHECK` those
  the configuration did not write.
- The launcher supervises the sandbox: exit status, signals (`timeout`,
  `kill`, ^C, ^Z) and the controlling terminal behave as for an
  unsandboxed program.

- Opt-in sandboxes for command-line tools and coding agents:
  `security.flatnix.cli.<name>` (NixOS and Home Manager, independent of
  `enable`) wraps a tool's programs so they run with the project directory
  read-write, a private home `~/.var/cli/<name>` as `$HOME` (the tool keeps
  its configuration and login there; nothing is configured per tool or
  per project format), files that host programs run by themselves
  read-only when present (`protectHostExecuted`, by default a
  repository's `.git/config`, `.git/config.worktree` and `.git/hooks`,
  `.envrc` and `.direnv` at the project root: the one built-in list, a
  documented exception to the no-per-tool-knowledge rule; the launcher
  says when the root is a directory of repositories it does not cover,
  and refuses to start when a link was planted at one of the paths), the paths you
  list in `projectReadOnly` read-only, and no session bus, display, network, SSH agent or Nix daemon unless
  granted. The project directory is never a system directory, the home
  directory or one of its ancestors, or a directory every user can write
  (such as `/tmp`), and it is bound from the directory the launcher
  checked. `projectRootMarkers` makes the project the nearest directory
  with one of the names you list. `flatnix-shell [-s NAME] [DIR] [-- CMD]` runs a shell or
  command in the same sandbox. Grants: `network`, `portals`,
  `allowSshAgent`, `allowNixDaemon`, `allowUserNamespaces` (with
  flatnix-only `userns` seccomp variants), `binds`, `envPassthrough`,
  `inheritPath`, `homePerProject`. Landlock IPC scoping follows
  `security.flatnix.landlock` as for apps (host abstract sockets and
  signals out of reach, also with `network`); host theming is off (the
  launcher ignores `hostTheming` for cli profiles). See
  `docs/cli-sandbox.md`.
- cli sandboxes: `allowNixDaemon` binds the host's Nix configuration file
  by file at its resolved target (on NixOS `/etc/nix/*` link into
  `/etc/static`, so `nix` inside ran without `nix.conf`); files only some
  users can read, such as a `netrc`, stay out. `/etc/hostname` is
  synthesized (the host name, as `uname -n` shows it). The cli entries and
  their grants are a section of `system.build.flatnixReport` and
  `home.flatnixReport`. `binds` entries take `readOnly`: paths inside a
  read-write bind (a tool's hooks, plugins, settings) kept read-only like
  `projectReadOnly`, missing ones masked.

### Security audit 2026-12-16

- App IDs that only the package chose are never taken in the
  `org.freedesktop`, `org.a11y`, `org.mpris`, `org.gtk` or `org.flatnix`
  namespaces or above a Flathub ID (fall back to `org.flatnix.<pname>`);
  `flatnix-run` refuses such a profile and refuses the launch while another
  program owns a bus name below an unverified ID, or while the session bus
  would start a host program (an activatable name whose service file is not
  the app's own) for one. The report lists app IDs
  shared by several packages (`sharedAppIds`, CHECK).
- The Flatpak-compatible second bind of `xdg-*/<sub>` grants at the app's
  own XDG directories follows the export rules (override directory and
  Flatpak's user directory masked or refused, no runtime directory, no
  link out of the base directory); extraBinds keep the override directory
  masked too.
- RequestSession replies are used only for flatpak-session-helper's own
  `monitor` directory and `pkcs11-flatpak-<pid>` socket.
- Key files merge repeated groups as GKeyFile does; rewritten desktop files
  are read back and must start the launcher in every `Exec`.
- User units: systemd's own line rules, a directive allowlist, drop-ins
  only for the group's own units (no prefix or type-wide drop-ins, no
  in-package links naming another unit's drop-in directory), and socket
  units listen only on ports and abstract sockets (a socket path would
  replace a host file or another program's socket).
- Outputs the wrapper does not build (`doc`, `info`, `dev`, `debug`, ...)
  are inert mirrors: documentation, headers, build metadata and debug
  symbols only.
- cli: a path of `projectReadOnly`/`protectHostExecuted` that cannot be
  checked (`EACCES`) refuses the launch instead of counting as missing.
- Font, font-cache and icon directories are bound by fd, never through a
  link out of the store.
- More host-escape grants are not taken from Flathub (desktop-shell and
  compositor services, D-Bus activation, extension, Flatpak, `~/.ssh`,
  `~/.gnupg`, `~/.gitconfig` and further start-up locations); whole
  `xdg-config`/`xdg-data` grants are reported as broad.
- `WAYLAND_SOCKET`'s fd is closed on exec unless it is passed on on purpose.
- Warnings: Home Manager inside NixOS without the NixOS module (Chromium
  fallback), cli entries with `allowNixDaemon` when `nix.settings.sandbox`
  is not `true`; documented limits of cli wrappers in per-user profiles
  and of daemon builds on the host's loopback.

### Configuration

- Per-app overrides in `security.flatnix.apps.<name>`, keyed by package name
  or app ID: `permissions` (the `flatpak override` options),
  `replacePermissions`, `appId`, `environment`, `extraBinds`,
  `envPassthrough` and `enable`. Invalid permissions and unsafe binds are
  rejected at evaluation or build time; unknown package-name keys get a
  "did you mean" warning. `permissions` accepts every context option of
  `flatpak override`, including `--share-if` and the other `-if` forms,
  `--usb-list` and the ignored `--no-desktop`; `--env-fd` and
  `--usb-list-file` are refused (use `--env` and
  `--usb-list=${builtins.readFile ./file}`).
- `defaultPolicy`, `desktopComponents`, `userLaunchers`, `exclude`, `useBuiltinExcludes`,
  `extraPackagesToWrap`, `hardening.readOnlyRoot`, `wayland.securityContext`,
  `systemdScope`, `documentPortal`, `a11yBus`, `hostClosureFallback`, and on NixOS
  `wrapServicePackages`, `wrapSystemdPackages`, `homeManager.enable` and
  `extraHostClosureRoots`.
- `warnBroadGrants`: one evaluation warning listing apps that keep a Flathub
  `home` or `host` filesystem grant.
- `runtimeOverrides` (experimental, off by default): read `flatpak
  override`-style files from `/etc/flatnix/overrides` and
  `$XDG_DATA_HOME/flatnix/overrides` at launch.
- `hostTheming` (on by default; per app `apps.<name>.hostTheming`): sandboxed
  apps follow the host's theme. The host's GTK themes, `~/.themes`,
  `~/.icons`, `~/.config/gtk-3.0` and `gtk-4.0` (`settings.ini`, `gtk.css`),
  `kdeglobals` and the `~/.config/<key>` directories of the selected Qt
  plugins are mounted read-only, symlinks followed only into the store and
  the theme directories; `XCURSOR_PATH` covers the mounted icon
  directories. KDE colour schemes and the `share/<key>` theme directories
  of the selected Qt plugins are mounted like GTK themes. Qt apps get the
  platform-theme and style plugins the host selects (`QT_QPA_PLATFORMTHEME`,
  `QT_STYLE_OVERRIDE`, a style key in the platform theme's configuration)
  from the store paths behind the host's Nix profiles, with their closures,
  for the app's Qt major version and only when linked against the qtbase
  build in the app's closure; absolute paths in the plugins' configuration
  are rewritten to resolve inside (store files only, never of a profile,
  the system or `/etc`). No plugin is known by name: everything follows
  from the chosen plugins' metadata keys, and an app's own environment can
  only narrow the host's selection. Entries outside the store are bound by
  fd, opened without following links, so a swapped symlink mounts nothing. More permissive than Flatpak; `false` gives Flatpak's behaviour.
- `wrapPackage` (read-only) for packages installed through other options,
  and `flatnix.lib.wrapPackage` / `flatnix.lib.mkFlatnix` for use without
  the modules. The lib functions take `desktopComponents` and
  `userLauncher`; `reportWithSections` appends other reports.
- `system.build.flatnixReport` and `home.flatnixReport`: what happened to
  each package, its app ID, how it was matched and where its permissions
  came from. Unknown apps on the strict profile are marked `CHECK`; the
  NixOS report includes each Home Manager user's report.
- Warnings for missing xdg-desktop-portal, for excluded editors, launchers
  and admin tools, and for units that start a package by its raw store path.
- The report marks every writable home grant (`home`, `host`, `~/...`,
  `xdg-*` except `xdg-run`) that `apps.<name>.permissions` or `extraBinds`
  add with `CHECK: writable home grant added by ...` and lists them
  (`userHomeGrants`): unsandboxed programs that use the same paths share
  their data with the sandbox (README.md, "Sharing data with unsandboxed
  programs").
- The report marks every runtime-directory grant (`xdg-run/<x>`,
  `/run/user/<uid>/<x>`, `$XDG_RUNTIME_DIR` extraBinds), read-only ones
  included, that `apps.<name>.permissions` or `extraBinds` add with
  `CHECK: runtime-directory grant added by ...` and lists them
  (`runtimeDirGrants`): a host service's socket there (a compositor's IPC
  socket) can start programs outside the sandbox.

### Updates and the Flathub database

- The report starts with the Flathub database's generation date and its age
  against the date of the nixpkgs you build with. `databaseMaxAgeDays`
  (default 90, `null` = off) warns at evaluation time when the database is
  older than that. In an impure evaluation the current time counts too.
- Permission changes between generations: every generation records its
  sandboxes in `/etc/flatnix/permissions.json` (Home Manager:
  `<generation>/flatnix-permissions.json`, also
  `system.build.flatnixPermissions`). Activation, including `nixos-rebuild
  dry-activate`, lists the apps whose sandbox widened, narrowed, appeared or
  disappeared (`permissionChanges.onActivation`, on by default). The new
  `flatnix-permissions-diff OLD [NEW]` compares any two generations or a
  build result (`--json`, `--exit-code`). The optional
  `permissionChanges.baseline` (a reviewed manifest) warns, or with
  `baselineCheck = "error"` fails, at evaluation time when an app's Flathub
  permissions changed. It needs no network and no import-from-derivation.
- End-of-life apps: the report notes Flathub's EOL message and renames
  (eol-rebase). A renamed app's data in `~/.var/app/<old ID>` is moved to the
  new ID at its first launch and a symlink is left behind, as Flatpak does.
  Data of an installed Flatpak with the old ID is left alone.
- `db/README.md` no longer overstates what is verified about the downloaded
  Flathub data: `summary.idx` is not signature-checked and the AppStream
  objects are not checksummed.
- See `docs/updates.md`.

### Tooling

- `flatnix-migrate`, installed with the modules: copies chosen host data of
  an app (`~/.config/<x>`, `~/.local/share/<x>`, ...) into its
  `~/.var/app/<appId>` directory, mapped by XDG base directory; the app is
  found by app ID, package or program name in the new store-backed app
  index `/etc/flatnix/apps.json` (standalone Home Manager: its own). It
  copies (never moves or binds), shows the plan and asks, keeps existing
  files without `--force` and copies symbolic links as links without
  following any, on the source side too (README.md, "Moving existing app
  data").
- `flatnix-run --print-bwrap-args[=json] [--with-proxy]`,
  `--check-profile`, `FLATNIX_DEBUG=1` and `FLATNIX_LOG_DBUS`.
- `flatnix-run --show-permissions <appId>` and `--file-access <path>
  <appId>` (or `--profile <profile.json>`): the effective permissions after
  the Flathub entry, the Nix options, runtime overrides and Flatpak
  override files, in the output format of `flatpak info
  --show-permissions` and `--file-access`. On NixOS, `share/flatnix` is
  linked into the system and per-user profiles so the app ID is found.
- A static sandbox probe and a differential comparison against real Flatpak
  (`tests/probe/`).
- NixOS VM tests for the sandbox invariants, D-Bus activation with
  dbus-broker and dbus-daemon, the strict profile, Wayland security
  contexts, process and signal handling, GPU devices and the host's driver
  closure, sound (PipeWire and its pulse server), X11 under Xwayland, the
  accessibility bus, apps installed through Home Manager, and Electron and
  Chromium apps.
- Supported on `x86_64-linux` and `aarch64-linux`; the VM tests run on
  x86_64 only.
- cargo-fuzz targets for the launcher's parsers (key files, metadata and
  finish-args, filesystem tokens, profiles, the shim's and Spawn's argv,
  D-Bus messages and addresses), with round-trip properties and libglib
  as a differential oracle for key files (`launcher/fuzz/`, `just fuzz`),
  and the seccomp generator under ASan and UBSan (`just
  seccomp-sanitizers`); a weekly workflow runs both. What they found is
  fixed, each with a regression test: key-file escaping, list splitting
  and name checks now follow GLib (a name with a newline could add lines
  to `/.flatpak-info`), environment and policy names `/.flatpak-info`
  cannot hold are refused, metadata permission entries with control
  characters are dropped (one could read back from `/.flatpak-info` as
  another permission), a hidden path ending in `-reset` is written
  correctly, the override file check refuses the locale tags and the
  final `\r` GLib refuses, and the D-Bus reader bounds its recursion and
  refuses empty structs (`launcher/fuzz/README.md`).

### Licence

- Relicensed to GPL-3.0-or-later (previously LGPL-2.1-or-later). The code
  derived from Flatpak (LGPL-2.1-or-later) is distributed under
  GPL-3.0-or-later as section 3 of the LGPL-2.1 permits, and keeps
  Flatpak's copyright notices. The verbatim
  `seccomp/src/flatpak-syscalls-private.h` stays LGPL-2.1-or-later.
