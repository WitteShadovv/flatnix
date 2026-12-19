# Design: the `flatpak` shim, portals that write `flatpak run`, and runtime overrides

Some Flatpak features work by writing `flatpak run` command lines or by
reading Flatpak's own directories. This document studies how each one works
upstream and how flatnix provides it: the `flatpak` shim (section 0), the
Background and DynamicLauncher portals that depend on it (1, 2), Spawn (3),
`flatpak ps`, `kill` and `enter` (4), and per-user permission overrides (5).

The normative descriptions are
[architecture.md §6.15](architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix)
for the shim and [spawn.md](spawn.md) for Spawn. Upstream references are to
flatpak at the commit pinned in architecture.md (`common/`, `portal/`,
`app/`) and to xdg-desktop-portal (`desktop-portal/`, `shared/`). Open work
is in [`TODO.md`](../TODO.md), and the feature comparison with Flatpak in
[`flatpak-comparison.md`](flatpak-comparison.md).

## Summary

| # | feature | state | missing |
|---|---|---|---|
| 0 | `flatpak` shim (`flatpak run <flatnix app ID>` dispatcher) | implemented, `security.flatnix.flatpakShim.enable`; on by default without Flatpak, opt-in next to it | |
| 1 | Background portal and autostart | works through the shim (`vm-background`) | |
| 2 | DynamicLauncher portal | works through the shim (`vm-background`) | `TryExec` |
| 3a | `flatpak-spawn --host` (session helper) | `flatpak-spawn` is on the sandbox `PATH`; the permission must be granted per app | a VM test with the permission |
| 3b | portal Spawn (sub-sandboxes, relaunches, zypak, Steam's pressure-vessel) | implemented ([spawn.md](spawn.md) §12, §13) | |
| 4 | `flatpak ps`, `kill`, `enter` | `ps` and `kill` tested with the real `flatpak` and natively in the shim | an `enter` test |
| 5 | per-user overrides (`flatpak override`, Flatseal) | prototype behind `security.flatnix.runtimeOverrides`, default `false` | `host.json` switch, the shim's `override` subcommand, Flatpak-directory compatibility |

## 0. The `flatpak run` shim

### What the portals write

xdg-desktop-portal never runs `flatpak` itself. It writes command lines that
other programs run later. The only function that builds them is
`rewrite_commandline()` in `shared/xdp-app-info-flatpak.c:233`:

```text
flatpak run [--command=<argv0>] <appId> [argv1...]        # Background, quote_escape=FALSE
flatpak run [--command=<argv0>] '<appId>' [argv1...]      # DynamicLauncher, quote_escape=TRUE
```

DynamicLauncher also writes `TryExec=` and `X-Flatpak=<appId>` keys. The
program name is the bare word `flatpak`, so whatever runs the entry
(gnome-session, systemd-xdg-autostart-generator, the shell's launcher)
looks it up in the session's `PATH`. The portal does not check that the app
is installed.

The portal service `org.freedesktop.portal.Flatpak` (Spawn) is different.
It runs `$FLATPAK` if that is set, else the compiled-in
`FLATPAK_BINDIR/flatpak` (`portal/flatpak-portal.c:969-975`). The `FLATPAK`
variable is an existing hook for pointing it at another program (section
3b).

### Design

flatnix installs a program named `flatpak`, the shim, ahead of the real one
in `PATH`. The implementation is `launcher/src/shim.rs`,
`launcher/src/bin/flatpak-shim.rs` and `modules/flatpak-shim.nix`, with the
index built by `modules/app-index.nix`.
[Background apps, autostart and launchers](desktop-integration.md#background-apps-autostart-and-launchers)
describes it from the user's side.

1. **Dispatch.** `flatpak run [opts] APP[/arch/branch] args...`, where `APP`
   is the app ID of an installed flatnix app, becomes
   `exec flatnix-run --profile <P> -- [<command>] args...`.
2. **Pass-through.** `run` of any other app ID, and every other subcommand
   (`install`, `list`, `override` and so on), goes to the real `flatpak`
   with its argv unchanged. The real `flatpak` is `realFlatpak` in the
   shim's store configuration. If that is null, the shim searches `PATH`,
   then the usual system directories, for a `flatpak` that is not a
   flatnix shim. If there is none, it answers
   `ps` and `kill` itself (section 4) and exits with 127 for everything
   else.
3. **Options.** Parsing follows `flatpak_builtin_run`: the first argument
   that does not start with `-` is the ref, and a separate `--command X`
   makes `X` the ref, as in Flatpak. `--branch`, `--installation`, `--user`
   and `--system` are accepted and ignored. `--arch` must match.
   `--no-a11y-bus`, `--a11y-bus` and `--no-documents-portal` are accepted
   only when the profile already says the same. Every other option that
   flatnix cannot honour for a flatnix app (`--sandbox`, `--devel`,
   `--filesystem=...`, fd options) exits with 125. Silently dropping
   `--sandbox` or `--nofilesystem=` would widen the sandbox, so there is no
   "ignore unknown options" mode.
4. **Profile index.** The shim maps an app ID to a profile without a Nix
   evaluation, through a store-backed index that the modules generate.
   NixOS writes `/etc/flatnix/apps.json`: `apps` from the system packages,
   `users.<name>` from `users.users.<name>.packages` and Home Manager's
   `home.packages`. Standalone Home Manager bakes a store index into its
   shim. The index and each profile it names must resolve into the store.
   An app ID that two packages provide is refused.

   The shim does not search `XDG_DATA_DIRS`. In particular it must never
   read `$XDG_DATA_HOME`: a sandbox with `xdg-data` access could plant a
   profile there that grants itself anything.
5. **Same app ID as a real Flatpak app.** There is no option to prefer one
   side. With the shim on, `flatpak run <id>` of an installed flatnix app
   starts the flatnix app, unless a real Flatpak installation also has that
   ID. Then `flatpak run <id>` is the real one's: its exported entries call
   it, and flatnix's own entries call `flatnix-run` directly
   (architecture.md §6.15).
6. **Next to a system Flatpak.** The shim is off by default there and
   `flatpakShim.enable = true` turns it on. While you have not chosen, a
   warning says what that costs. In front of the system's `flatpak` the
   shim would handle every call, and it refuses some command lines of real
   Flatpak apps too ([security-tradeoffs.md 3.5](security-tradeoffs/03-portals-and-process-creation.md#35-the-flatpak-shim)).
   Under standalone Home Manager with the default
   `flatpakShim.enable = null`, a host `flatpak` that the shim finds at run
   time gets every call unchanged.
7. **NixOS wiring.** The shim package is in `environment.systemPackages`
   with `meta.priority = -10`. flatnix does not replace
   `services.flatpak.package`, so Flatpak's own units and exports keep
   their absolute `flatpak` path.

### Security

- The shim runs on the host with the caller's rights. It only chooses
  between two programs the user already trusts. The trust root is the
  store: the indexes named by the shim's own store configuration, and the
  profiles they name, must resolve into `/nix/store`.
- An app that can write `~/.config/autostart` or
  `~/.local/share/applications` (it needs `xdg-config/autostart` or `home`
  write access) gets the same as under Flatpak: it can start its own app ID
  with its own permissions, `flatpak run` another app ID, or run any host
  command, since it can write any `Exec`. The shim adds no capability. It
  must only not take more than the profile gives.
- `--command=X`: `flatnix-run` applies its command acceptance rule
  ([profile-schema.md §2](profile-schema.md#command-acceptance-rule)), so
  `--command=` can only name something inside the closure. The shim passes
  `--` before the command, so an app argument can never become a
  `flatnix-run` option.
- The shim fails closed. A bad app ID, a missing or invalid profile, or an
  unsupported option never falls through to an unsandboxed start.
- Portal-written lines get defence in depth. The shim refuses
  `--file-forwarding` (no portal writes it). When the process was started
  from a desktop entry (GLib's `GIO_LAUNCHED_DESKTOP_FILE`, also inherited,
  or an `@autostart.service` unit), the requested app ID must match the
  entry's `X-Flatpak` or `X-XDP-Autostart`. Without such a signal, a line of
  the portals' form runs only if it is the line of an entry the portals
  wrote for the requested app. Details are in architecture.md §6.15.

## 1. Background portal and autostart

`RequestBackground(autostart, commandline, dbus-activatable)`
(`desktop-portal/background.c`) writes
`$XDG_CONFIG_HOME/autostart/<desktop-file-id>` (`enable_autostart_sync`,
background.c:779). The entry has `Type`, `Name` (from the `GDesktopAppInfo`
found for the app ID), `X-XDP-Autostart=<appId>`,
`Exec=flatpak run [--command=..] <appId>`, `X-Flatpak=<appId>` and
optionally `DBusActivatable=true` (`validate_autostart`,
xdp-app-info-flatpak.c:327). The permission is a permission-store entry
keyed by the app ID, plus a dialog from the portal backend.

The background monitor (`background.c:360-640`) uses
`flatpak_instance_get_all()`, which reads `$XDG_RUNTIME_DIR/.flatpak/<id>/`
and `bwrapinfo.json`. `SetStatus` and the "apps running in the background"
notification, with its kill button (`flatpak_instance_get_child_pid()` at
background.c:526), work on the same files.

flatnix creates those instance directories (architecture.md §6.1: numeric
IDs, `.ref` locks, `bwrapinfo.json`, `pid`), and the portal finds the app's
desktop entry through the alias `<appId>.desktop` (architecture.md §5.4). So
the monitor, `SetStatus` and the kill button work unchanged. The shim
(section 0) runs the `flatpak run` line. The entry shadows the package's own
`etc/xdg/autostart` entry only by file name; the desktop ID is the same, so
the app does not start twice.

The portal validates the first element of the command line (no leading
space or hyphen, background.c:1034). As under Flatpak, the app can
autostart itself and nothing else.

`vm-background` covers it: `RequestBackground` writes the entry,
systemd-xdg-autostart-generator's unit and the login shell run it through
the shim, and the app runs sandboxed. It also covers `BackgroundApps` and
`SetStatus`, the monitor's kill when the permission is denied, and
`flatpak kill`.

## 2. Dynamic-launcher portal

`Install()` (`desktop-portal/dynamic-launcher.c`,
`validate_dynamic_launcher` in xdp-app-info-flatpak.c:360) stores the
desktop file in `$XDG_DATA_HOME/xdg-desktop-portal/applications/`, with a
symlink from `$XDG_DATA_HOME/applications/`, and icons in
`xdg-desktop-portal/icons/`. The portal:

- rewrites `Exec` to
  `flatpak run [--command=<exec argv0>] '<appId>' <exec args...>`;
- rejects `--file-forwarding` in the app's `Exec`;
- adds `X-Flatpak=<appId>`;
- removes `X-GNOME-Bugzilla-ExtraInfoScript`;
- sets `TryExec` to `<installation>/exports/bin/<appId>` only if
  `app-path` or `original-app-path` of `.flatpak-info` contains
  `app/<appId>` and that file is executable (`get_tryexec_path`, line 278).

flatnix writes neither key, so the portal writes no `TryExec`. Under
Flatpak, `TryExec` hides the entry once the app is uninstalled. Under
flatnix the entry stays in the menu after the app is removed, and starting
it fails. A `TryExec` equivalent would need `original-app-path` shaped like
`<dir>/app/<appId>` with a `<dir>/exports/bin/<appId>` wrapper; flatnix
does not do this.

The app chooses the `--command` and arguments of future starts of itself.
Flatpak has the same property. One caveat is specific to flatnix: the app
controls a file that the host later runs with `flatpak` from `PATH`. So the
shim takes the profile only from its store-backed index (section 0), never
from the desktop file.

`vm-background` covers it: `PrepareInstall` and `Install` write the
launcher, and the portal's `Launch` and `gio launch` start the app
sandboxed.

## 3. `org.freedesktop.portal.Flatpak` Spawn and `flatpak-spawn`

Two different mechanisms share the name.

### 3a. `flatpak-spawn --host` (session helper)

`flatpak-spawn --host cmd` calls
`org.freedesktop.Flatpak.Development.HostCommand` on the session bus
(service `org.freedesktop.Flatpak`, process `flatpak-session-helper`,
`session-helper/flatpak-session-helper.c:205`). It needs two things: the
sandbox must be allowed to talk to that name
(`--talk-name=org.freedesktop.Flatpak`), and the host must run the helper,
which `services.flatpak.enable` provides. It does not depend on the content
of `/.flatpak-info` or on a Flatpak deploy.

This is a host escape by design, as in Flatpak. flatnix treats it as a
host-escape grant: it does not take `--talk-name=org.freedesktop.Flatpak`
from the Flathub database, even for the IDEs Flathub grants it to, and the
report marks the app `CHECK` ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
You can grant it per app with `apps.<name>.permissions`.

The `flatpak-spawn` program is already on the sandbox `PATH`:
`flatpak-xdg-utils` provides it, and its `bin` directory is part of every
group's closure and `command.path` (`closureRoots` and `extraPath` in
`lib/wrapPackage.nix`). `vm-sandbox` asserts that an app without the
permission cannot reach `org.freedesktop.Flatpak`. No VM test covers an app
with the permission.

### 3b. Portal `Spawn` (sub-sandboxes, zypak, Steam)

flatnix implements Spawn as designed in [spawn.md](spawn.md) (summary in
architecture.md §9). It uses the upstream flatpak-portal with `FLATPAK`
pointing at flatnix, through a dedicated program, `flatnix-spawn`, rather
than the shim. Same-app relaunches support `--usr-fd` and `--app-fd`,
because Steam's pressure-vessel needs them. Spawn is on by default through
flatnix's own portal unit; next to a system Flatpak it is off unless you
choose (spawn.md §2.4). Routing the system Flatpak's portal through
`flatnix-spawn` is opt-in (`spawn.interceptFlatpakPortal`, spawn.md D2a,
§2.2). Sub-sandboxes, relaunches, zypak, FHS mode and Steam are implemented
(spawn.md §12, §13).

The upstream behaviour the design relies on:

`portal/flatpak-portal.c` (handler near line 650): the service
`org.freedesktop.portal.Flatpak`, from the flatpak package and started as
`flatpak-portal.service`, receives `Spawn(cwd, argv, fds, envs, flags,
options)` from the sandbox and runs
`$FLATPAK run [options] <app>/<arch>/<branch> ...`.

What it reads about the caller, from `/.flatpak-info` through the instance
ID:

- `[Application] name` and `runtime`. `runtime` must parse as
  `runtime/<id>/<arch>/<branch>`, because `--runtime=` and
  `--runtime-version=` are generated from it.
- `[Instance]` `instance-id`, `instance-path`, `branch`, `arch`,
  `extra-args`, `app-commit`, `runtime-commit`, `devel`,
  `session-bus-proxy`, `a11y-bus-proxy`.
- `[Context]` `shared`, `sockets` and `devices`.
- The host-side instance's `run-environ`, used as the environment of the
  spawned `flatpak run` (line 930).

What it passes: `--clear-env`, `--sandbox`, `--socket=`, `--device=`,
`--share=`, `--session-bus`, `--a11y-bus`, `--a11y-own-name=`, the caller's
`extra-args` (environment), `--env-fd`, forwarded fds,
`--bind-fd`/`--ro-bind-fd` (the `sandbox-expose*` options),
`--app-fd`/`--usr-fd`/`--app-path=` (replace `/app` and `/usr`,
`EMPTY_APP`), `--runtime=`, `--runtime-version=`, `--commit=`,
`--runtime-commit=`, `--parent-pid=`, `--parent-share-pids`,
`--parent-expose-pids`, `--instance-id-fd=`, `--devel`, `--cwd=` and
`--command=`.

There are two kinds of request. Without `SANDBOX`, the portal relaunches the
same app with the same permissions in a new instance (`flatpak-spawn cmd`).
With `SANDBOX`, it starts a sub-sandbox whose permissions come only from the
call. zypak uses sub-sandboxes for Chromium's renderers, and Steam's
pressure-vessel for nested containers.

Security notes:

- A relaunch gives the caller a second instance with its own permissions.
  That is nothing new, but the portal, not the app, chooses the argv.
- The fd options are the dangerous surface: `--bind-fd` and `--app-fd`
  accept directory fds from the caller. Flatpak validates them in the
  portal (`flatpak-portal.c:1330-1390`).
  [spawn.md §5.7](spawn.md#57-file-descriptors-and-exposes) describes how
  `flatnix-spawn` handles them.
- If a real Flatpak's portal serves the call without `flatnix-spawn`, Spawn
  for a flatnix app runs the real `flatpak run --runtime=... app/arch/branch`.
  That fails with "not installed"; it does not escalate.

## 4. `flatpak ps`, `kill`, `enter`

All three read the host's instance directory and `bwrapinfo.json`, never a
deploy:

- `ps` and `kill` use `flatpak_instance_get_all()`, which scans
  `$XDG_RUNTIME_DIR/.flatpak/<digits>`, requires `.ref`, and treats an
  instance as alive if `kill(pid, 0)` works
  (`common/flatpak-instance.c:1202`, 1221). `kill` signals the child pid
  from `bwrapinfo.json` (`get_child_pid`).
- `enter` (`app/flatpak-builtins-enter.c`) finds the pid by instance ID or
  app ID, then calls `setns()` for the namespaces and
  `chroot(/proc/<pid>/root)`. For the user namespace it uses
  `/proc/<pid>/root/run/.userns`, which flatnix creates
  (`--ro-bind-try /proc/self/ns/user /run/.userns` in
  `launcher/src/run/mod.rs`). It requires root (`sudo flatpak enter`) and
  takes the environment from `/proc/<pid>/environ`.

With a real `flatpak` installed, all three work on flatnix instances.
Without one, the shim answers `ps` and `kill` itself, for flatnix instances
only; its `kill` checks the sandbox's `/proc/<pid>/root/.flatpak-info`. It
does not implement `enter`, which needs root; use `nsenter` with the
sandbox's child pid instead.

Tests: `vm-background-flatpak` checks `ps` and `kill` through the shim and
the real `flatpak`, and `vm-background` the shim's own `ps` and `kill`. The
VM helper `hold_and_inspect` (`tests/vm/helpers.py`) checks that
`flatpak ps` lists a flatnix instance with its app ID. No test covers
`enter`.

## 5. Per-user permission overrides (`flatpak override`, Flatseal)

### How Flatpak does it

Checked in the Flatpak source:

- Files: `<installation>/overrides/global` and
  `<installation>/overrides/<appId>`. For the user installation that is
  `$XDG_DATA_HOME/flatpak/overrides/` (`FLATPAK_USER_DIR` replaces the
  base, `common/flatpak-dir.c:2743`), for the system installation
  `/var/lib/flatpak/overrides/` (`flatpak_dir_load_override`,
  flatpak-dir.c:3700).
- Format: a key file with the same groups as the app's `metadata`:
  `[Context]` (`shared`, `sockets`, `devices`, `features`, `filesystems`,
  `persistent`), `[Session Bus Policy]`, `[System Bus Policy]`,
  `[Environment]`, `[USB Devices]`, `[Policy <subsystem>]`. Loaded by
  `flatpak_context_load_metadata()`. `!x` negates.
- Merge order at every `flatpak run` (`flatpak_deploy_get_overrides`,
  flatpak-dir.c:1917, and `flatpak-run.c:2829`, 3377-3390): app metadata,
  then system global, system app, user global, user app, then command-line
  options. System overrides are loaded only for system-installed apps, user
  overrides always. A parse error aborts the launch.
- Writers: `flatpak override [--user|--system] [APP] --filesystem=...`
  (`flatpak_save_override_keyfile`, flatpak-dir.c:3780) only writes the
  file. The library function does not require the app to be installed;
  whether the command-line tool checks it was not verified.
- The sandbox hides the user Flatpak directory by default:
  `flatpak_context_get_exports_full` puts a tmpfs on it ("Hide the flatpak
  dir by default", flatpak-context.c:4125), so an app with
  `filesystem=home` cannot rewrite its own overrides.

Flatseal (not checked against Flatseal's source) edits these files through
GKeyFile, with `--filesystem=xdg-data/flatpak/overrides:create` and
read-only access to the `app/` trees, and finds apps by listing the
installations' `app/` trees. So it cannot list flatnix apps, which have no
deploy. Its "All Applications" entry edits
`~/.local/share/flatpak/overrides/global`, and any app entry it can show
maps to `overrides/<appId>`.

### flatnix design

The launcher reads override files at each launch, so a change needs no
rebuild:

| layer | path | meaning |
|---|---|---|
| admin global | `/etc/flatnix/overrides/global` | like Flatpak's system overrides |
| admin app | `/etc/flatnix/overrides/<appId>` | |
| user global | `$XDG_DATA_HOME/flatnix/overrides/global` | like `flatpak override --user` |
| user app | `$XDG_DATA_HOME/flatnix/overrides/<appId>` | |

The layers are merged in that order with `Context::merge`, over the
profile's already merged permissions and before anything else runs. The
profile's `permissions` are the launcher's only permission input, so the
whole pipeline after it sees the final context. The order matches
Flatpak's: base, global, app, user. The files use Flatpak's key-file
format, so Flatpak's documentation and any key-file editor apply.

- **Trust and fail-closed rules.** An override file must be a regular file
  (no symlink: `O_NOFOLLOW` after `lstat`), owned by the user or root, not
  group- or world-writable, and at most 64 KiB. The app ID is validated
  before it is used in a path. Any error aborts the launch: a half-applied
  restriction like `!network` must never be silently ignored.
- **The sandbox must not reach the directory.** Flatpak masks its own
  directory with a tmpfs when it grants `home`. flatnix does the same for
  `$XDG_DATA_HOME/flatpak` (`export_filesystems`) and for
  `$XDG_DATA_HOME/flatnix/overrides`, which it creates with mode 0700 at
  every launch. The tmpfs is added wherever an export would make the
  directory visible, also while `runtimeOverrides` is off, so a file
  planted then cannot apply later. Without the mask, an app with
  `filesystems=home` could write `global` or its own overrides and grant
  itself, or every flatnix app, more on the next start.
- **Grants of the directory are refused.** A grant of the directory or of
  anything inside it (`xdg-data/flatnix/overrides...`, `~/...`, an
  absolute path, also through symlinks) is refused with a warning, because
  the more specific export would undo the tmpfs. The check runs before a
  `:create` grant creates anything. A grant of a parent
  (`xdg-data/flatnix`) is allowed and still gets the tmpfs.
- **Mirrors of xdg-* subpath grants.** Flatpak binds an `xdg-data/<sub>`
  grant (likewise config and cache) a second time at the app's own
  `~/.var/app/<id>/data/<sub>`, which is the sandbox's `$XDG_DATA_HOME`.
  That second bind follows the same rules: a source in or inside this
  directory, or Flatpak's user directory, is refused, and for a parent
  (`xdg-data/flatnix`) a tmpfs covers the directory at the mirrored path
  too.
- **Limit of the mask.** An app with read-write `home` (or `xdg-data`) can
  still rename a parent of the directory (`~/.local/share/flatnix`; only
  the mount point itself is busy) and create a new `overrides` directory
  that the next launch reads. Flatpak has the same limit for
  `~/.local/share/flatpak`. Such an app can equally write
  `~/.config/autostart` or `~/.bashrc`, so this is not a new escape, but it
  means the mask protects against reading and casual writes, not against a
  hostile app with home write access. `filesystems=host-root`
  (`/run/host/root`) is not masked either. The mask only covers flatnix
  sandboxes. A real Flatpak app with `home` or `xdg-data` access (Flatpak
  does not know this directory) and any unsandboxed program can write it.
  Both can already reach host code execution through `~/.bashrc` or
  `~/.local/share/systemd/user`, so this is not a new escape either. The
  mask follows the launch's `$XDG_DATA_HOME`: a launch with a different
  value masks a different directory.
- `.flatpak-info` records the context derived from the overrides, because
  it is written from the merged context. `[Instance] extra-args` is not
  used for it; Flatpak does not use it either, as overrides are not
  extra arguments.
- A runtime merge cannot change what was decided at build time from the
  permissions: the wrapper-time filtering of `[Environment]` values that
  point into `/app`, the profile's `options`, and the closure (a new
  `--filesystem=/nix/store/...` is refused by invariant I5 as always).
  `[Environment]` values from override files are not filtered at launch.
  They are set inside the sandbox as written, as in Flatpak, where
  `flatpak override --env=` is unfiltered too.

`security.flatnix.runtimeOverrides` (profile `options.runtimeOverrides`)
switches both the admin and the user layer. It defaults to `false` until
the feature has more VM coverage than listed below. Turning it on is the
same trust as `flatpak override --user`. A separate switch for managed
machines (`allowUserOverrides`, written to `/etc/flatnix/host.json`) does
not exist yet.

### Interoperating with Flatpak tooling

None of this is implemented. The options studied:

- `flatpak override --user org.gnome.TextEditor --nofilesystem=home`
  writes `~/.local/share/flatpak/overrides/<appId>`. Two ways to honour
  it:
  1. The shim intercepts `override` (and `--show`, `--reset`) for flatnix
     app IDs and writes the flatnix file with the launcher's existing
     `parse_finish_args` and `Context::save_metadata`.
  2. A module option
     `security.flatnix.userOverrides = "flatnix" | "flatpak-compat" | "off"`,
     where `flatpak-compat` also reads `~/.local/share/flatpak/overrides`,
     below the flatnix layer. The default would be `flatnix`: the global
     Flatpak file commonly holds rules written for real Flatpak apps (for
     example a global `--nosocket=x11` or `--filesystem=xdg-download`), and
     importing them silently would change every Nix app.
- Flatseal edits the Flatpak directory and cannot list flatnix apps. It
  does not fit without `flatpak-compat`, and even then only for the app IDs
  it already knows. Faking a deploy (`app/<id>/current/active/metadata`)
  so that Flatseal lists flatnix apps is not recommended: the real
  `flatpak` would see "installed" refs without a commit and fail in
  `flatpak list`, `update` and `repair`. A flatnix-specific GUI, or a
  `flatnix-override` CLI with `--show`, is cleaner.
- An admin global layer generated by the modules from a
  `security.flatnix.overrides` option.

### Implementation

`launcher/src/overrides.rs`, with unit tests, called from
`apply_overrides` in `launcher/src/run/mod.rs`. A launch and
`--show-permissions` share that function. It runs only when the profile
has `options.runtimeOverrides = true`. It reads the two default
directories, `/etc/flatnix/overrides` and
`$XDG_DATA_HOME/flatnix/overrides`, and merges `global` then `<appId>` from
each. Missing files are fine; invalid ones abort the launch.

Implemented: the module option (default off), the tmpfs mask, the refusal
of grants that reach into the directory, and VM coverage:

- `vm-basic` checks that a planted user `global` file has no effect by
  default.
- `vm-strict` (option on) checks that user `global` and `<appId>` files
  apply, that a group-writable file aborts the launch, and that an app with
  `home` and an explicit `xdg-data/flatnix/overrides:create` grant sees an
  empty directory, cannot rename it, and that its writes do not reach the
  host.

Not implemented: the `host.json` switch, the shim's `override`
subcommand, and Flatpak-directory compatibility.

## Open questions

1. Should the flatnix override files also read Flatpak's user directory by
   default (`flatpak-compat`)? The suggestion is no.
2. Is a flatnix GUI for overrides wanted, or is the command line
   (`flatpak override` through the shim) enough?
3. Does `flatpak override` work for an app ID that is not installed? The
   path without the shim needs it.
