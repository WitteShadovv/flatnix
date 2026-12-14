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
  apps' Spawn calls to the real `flatpak` unchanged. With
  `services.flatpak.enable` the build fails until this or
  `spawn.enable = false` is chosen (both portals need the same bus name);
  standalone Home Manager checks for a host Flatpak's portal at activation.
  On NixOS a system or user package that brings its own
  `org.freedesktop.portal.Flatpak` service without
  `services.flatpak.enable` fails the build (`system.checks`).
- Options `spawn.{enable,interceptFlatpakPortal,defaultAccess,maxInstances,realFlatpak,flatpakPortalPackage}`
  and `apps.<name>.spawn`; profile `options.spawn`. `spawn.defaultAccess`
  is `sandbox`: every app may start sub-sandboxes, each strictly narrower
  than itself (Flatpak allows Spawn to every app). Relaunches need
  `apps.<name>.spawn = "all"`; nothing derives them from the app.
- Spawn needs flatpak-portal >= 1.18.6 (1.19.x: >= 1.19.4), the
  CVE-2026-133845 fix: older portals let a caller hand the portal's own fds
  to the spawned process.
- Tests: Spawn unit and CLI tests (check `spawn-units`), `vm-spawn`
  (flatnix's own portal), `vm-spawn-intercept` (the opt-in),
  `eval-spawn-modes` and `eval-spawn-portal-version`.

### Steam (v2, phase P3)

- Spawn relaunches (Spawn without `SANDBOX`, `flatpak-spawn` without
  `--sandbox`) for apps with `spawn = "all"`: the caller's own profile
  launched again, with pressure-vessel's `usr-fd` (a runtime tree at
  `/usr`, the caller's root at `/run/parent`), `app-fd`/`EMPTY_APP` and
  `SHARE_PIDS`. Every fd is checked against what the caller can see.
- Steam (`programs.steam.enable`) is sandboxed by default: it left the
  built-in excludes and runs in FHS mode as `com.valvesoftware.Steam` with
  Flathub's permissions (all devices for controllers, multiarch, devel,
  bluetooth, per-app `/dev/shm`, `persistent=.`), the 32-bit GPU closure,
  Set `apps.steam.spawn = "all"` so that the Steam Linux Runtime
  (pressure-vessel) can start its containers and Steam's start-up check
  passes; flatnix has no built-in per-app Spawn value. Steam's data is in
  `~/.var/app/com.valvesoftware.Steam` (shared with a Flathub Steam).
  `steam-run` stays excluded (sandboxed on request).
- Test: `vm-steam-fhs` (offline: Steam's bootstrap and runtime setup start
  inside the sandbox; pressure-vessel-shaped relaunches).

### Sandboxing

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
  autostart, systemd or shell start-up locations) are never taken from
  Flathub; the report lists them as `CHECK`.
- Flatpak parity: `/.flatpak-info`, instance directories shared with real
  Flatpak (`flatpak ps` lists flatnix apps), `xdg-dbus-proxy` in its own
  bwrap with Flatpak's filtering, the accessibility bus, the document portal
  and `--file-forwarding`, Wayland `wp_security_context_v1` (engine
  `org.flatpak`), and Flatpak's seccomp filter in all 16 variants,
  byte-identical to Flatpak 1.18.6 on x86_64.
- Hardening beyond Flatpak: an environment allowlist, a read-only root with
  `$HOME` as a tmpfs, only the app's store closure mounted, refusal of
  setuid bwrap, and a guard on Flatpak's and flatnix's runtime bookkeeping
  directories.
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
  applied. Steam is sandboxed (see Steam above); the other game launchers
  stay excluded for now; `steam-run` is sandboxed on request
  (`extraPackagesToWrap`).
- Restrictions from `flatpak override` and Flatseal files apply to the
  flatnix app of the same ID; their grants do not.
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

### Configuration

- Per-app overrides in `security.flatnix.apps.<name>`, keyed by package name
  or app ID: `permissions` (the `flatpak override` options),
  `replacePermissions`, `appId`, `environment`, `extraBinds`,
  `envPassthrough` and `enable`. Invalid permissions and unsafe binds are
  rejected at evaluation or build time; unknown package-name keys get a
  "did you mean" warning.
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

### Tooling

- `flatnix-run --print-bwrap-args[=json] [--with-proxy]`,
  `--check-profile`, `FLATNIX_DEBUG=1` and `FLATNIX_LOG_DBUS`.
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

### Prototypes (not wired into the modules)

- `flatpak-shim`, a `flatpak run <app-id>` dispatcher for flatnix apps
  (`docs/roadmap-v2.md` section 0). It is built with the launcher but not
  installed as `flatpak`.

### Licence

- Relicensed to GPL-3.0-or-later (previously LGPL-2.1-or-later). The code
  derived from Flatpak (LGPL-2.1-or-later) is distributed under
  GPL-3.0-or-later as section 3 of the LGPL-2.1 permits, and keeps
  Flatpak's copyright notices. The verbatim
  `seccomp/src/flatpak-syscalls-private.h` stays LGPL-2.1-or-later.
