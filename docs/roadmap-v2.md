# Design: the `flatpak` shim, portals that write `flatpak run`, and runtime overrides

Some Flatpak features work by writing `flatpak run` command lines or by
reading Flatpak's own directories. This document studies how each one works
upstream and how flatnix provides it: the `flatpak` shim (section 0), the
Background and DynamicLauncher portals that depend on it (1, 2), Spawn (3),
`flatpak ps`, `kill` and `enter` (4), and per-user permission overrides (5).
Section 6 holds design notes for further features: narrowing broad
grants, an audit mode, per-app network control and others.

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
| 5 | per-user overrides (`flatpak override`, Flatseal) | prototype behind `security.flatnix.runtimeOverrides`, default `false` | `host.json` switch, the shim's `override` subcommand, applying the grants in Flatpak's own override files |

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
   (`install`, `override` and so on), goes to the real `flatpak`
   with its argv unchanged. The real `flatpak` is `realFlatpak` in the
   shim's store configuration. If that is null, the shim searches `PATH`,
   then the usual system directories, for a `flatpak` that is not a
   flatnix shim. `info` of a flatnix app is answered by the shim. If there
   is no real `flatpak`, the shim also answers `list`, `ps` and `kill`
   itself (section 4) and exits with 127 for everything else.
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
| user global | `~/.local/share/flatnix/overrides/global` | like `flatpak override --user` |
| user app | `~/.local/share/flatnix/overrides/<appId>` | |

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
  `$XDG_DATA_HOME/flatpak` (`export_filesystems`), for
  `~/.local/share/flatpak` when that differs, and for
  `~/.local/share/flatnix/overrides`, which it creates with mode 0700 at
  every launch. The override directory is below the home directory of the
  user database, not below the launch's `$HOME` or `$XDG_DATA_HOME`: a
  launch whose environment differs (a terminal whose shell sets
  `$XDG_DATA_HOME`) still masks the directory that the next launch
  reads. The tmpfs is added wherever an export would make the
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
- **Parents are pinned.** A tmpfs covers only the directory it is
  mounted on, and a parent of a mount point can be renamed. So an app with
  read-write `home` (or `xdg-data`) could rename `~/.local/share/flatnix`
  (or `~/.local`), create a new `overrides` directory on the host and plant
  a file that the next launch reads. To stop this, every parent of the
  directory that the sandbox can write is bound over itself before the
  mask. A mount point cannot be renamed or removed (`EBUSY`), and the
  sandbox cannot unmount it. The same applies to Flatpak's user directory
  (`$XDG_DATA_HOME/flatpak`, which holds the portal permission store and
  Flatpak's override files) and to `~/.var/app` and `~/.var/cli`. The
  launcher also creates the Flatpak user directory, `~/.var/app` and
  `~/.var/cli` when one is missing and the sandbox could create it, so
  that the mask has something to cover. A read-write `extraBinds` entry or
  cli `binds` entry of a parent gets the same binds and mask at its
  destination. A cli project root at, in or above the override directory
  or Flatpak's user directory is refused, because the root is bound
  read-write after the masks. One visible effect: an app with read-write
  `home` can no longer rename or remove `~/.local`, `~/.local/share`,
  `~/.local/share/flatnix` or `~/.var` (they return `EBUSY`).
- **`host-root`.** `filesystems=host-root` (and `host`, which implies it)
  binds the host's `/` at `/run/host/root`. These directories are masked
  there too, and where that bind is writable their parents are pinned the
  same way.
- **Limit of the mask.** Pinning works on directories. If a component of
  `~/.local/share/flatnix/overrides` is a symbolic link inside a directory
  the app can write (for example, a user who made
  `~/.local/share/flatnix` a link), the app can replace the link with a
  real directory. The mask follows the link's target, and the launcher
  would then read the new directory. Keep these components real
  directories. An `extraBinds` or cli `binds` entry that covers Flatpak's
  user directory is not masked (it is the admin's choice, and Flatpak
  front ends may need it), and when that directory is missing the
  launcher does not create it for such a bind. The mask only covers
  flatnix sandboxes. A real Flatpak app
  with `home` or `xdg-data` access (Flatpak does not know this directory)
  and any unsandboxed program can write it. Both can already reach host
  code execution through `~/.bashrc` or `~/.local/share/systemd/user`, so
  this is not a new escape. An app with read-write `home` can do the same,
  so the risk in
  [4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)
  stays. The mask follows the launch's `$XDG_DATA_HOME`: a launch with a
  different value masks a different directory.
- **The reader checks the directory.** The override directory must be
  owned by the user or root and must not be writable by group or others,
  like the files in it. Each file is checked again after it is opened
  (no symbolic link, no FIFO).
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

Restrictions in Flatpak's own override files (`flatpak override`,
Flatseal) already apply to the same app ID; grants in them never do
([trade-off 4.6](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed)).
Not implemented: writing overrides through the shim, and applying the
grants in Flatpak's files. The options studied:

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
`~/.local/share/flatnix/overrides`, and merges `global` then `<appId>` from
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
subcommand, and applying the grants in Flatpak's own override files.

## 6. Further ideas (batch 2)

This section collects design notes for further features, and (6.17) the
follow-ups of the first batch. Many are built since: each subsection says
what exists and what remains. 6.18 is the design of audio isolation, of
which the opt-in playback-only level is built.
None changes a default as proposed: each is opt-in, or only adds
information to the report or a separate command. Options that would
change a default later are listed as decisions. The established defaults stay as
they are: Spawn on with `spawn.defaultAccess = "none"`,
`interceptFlatpakPortal` opt-in, DynamicLauncher blocked,
`x11 = "wayland-preferred"` and `allowUserNamespaces` opt-in.

Each subsection has the same parts:

- **Problem.** What is missing or weak today.
- **Design.** The proposed mechanism, in enough detail to estimate it.
- **Default.** What a user gets without setting anything.
- **Security trade-offs.** What the feature costs or exposes, and the
  section of [security-tradeoffs.md](security-tradeoffs.md) whose file
  gets an entry once the feature exists.
- **Decisions.** The choices the maintainers have to make before or while
  it is built.
- **Tests.** What would show that it works and that the default is
  unchanged.
- **Size.** S is days, M is one to two weeks, L is more, as in
  [`TODO.md`](../TODO.md).

No idea here relies on knowledge of single programs. Where a feature
needs data, the data is a curated table in `lib/data/`, validated by a
test, or comes from generic signals of the package and its toolkit or
engine.

### 6.1 Narrowing Flathub's broad grants (`strictness = "narrowed"`)

- **Status.** Built, opt-in, with grant rules only
  ([security-tradeoffs.md 4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed),
  [Narrowing by rule](configuration.md#narrowing-by-rule-strictness--narrowed)).
  `security.flatnix.strictness` and `apps.<name>.strictness` take
  `"flathub"` (the default) and `"narrowed"`. `lib/data/narrowing.json`
  narrows `home`, `host` and `host-root` to `xdg-documents` and
  `xdg-download` in the grant's own mode, plus the FileChooser portal, and
  names `host-os` and the `xdg-config`, `xdg-data` and `~/.local` family
  as kept, each with its reason. The signal is the FileChooser portal's
  interface name in the app's programs or the libraries and plugins they
  load (`ExecScanner.file_chooser_portal`, the search the X11 policy uses,
  which for this signal also follows the GObject introspection typelibs a
  wrapper puts on `GI_TYPELIB_PATH`, so Python and JavaScript GTK apps
  show it).
  The table holds no per-app exceptions. User and acknowledged grants are
  never narrowed, a replacement never lowers a grant the entry already
  has, `broadGrantsCheck` treats a narrowed grant as resolved, and the
  report says `NOTE: narrowed: <grant> -> <replacement>, FileChooser
  portal` or `NOTE: not narrowed: <grant> (<reason>)`. Tests: the
  `Narrowing` and `FileChooserPortalDetection` unit tests, `lib-tests`
  `narrowing` (GNOME Text Editor, GTK 4 as the evidence), `eval-narrowing`
  (the default leaves every spec unchanged). The app matrix runs with the
  rules through `scripts/app-matrix --strictness narrowed`
  (`appMatrixNarrowed`); CI does not run that mode.
- **What remains.** A full matrix
  run under `"narrowed"` compared with the
  default run, whose result decides whether the rules stay as they are
  and whether rules for `host-os` and the `xdg-config` family are worth
  having; a VM test in which a narrowed app opens a file through the
  FileChooser portal (it depends on the portal end-to-end tests in
  `TODO.md`); whether `"narrowed"` becomes a default later. The design
  notes below are the original proposal; where they differ, the status
  above is what was built.
- **Problem.** About a quarter of the apps in the Flathub database have a
  broad filesystem grant: `home`, `host`, `host-os`, `host-root`, or the
  whole `xdg-config`, `xdg-data` or `~/.local`
  ([4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants)).
  Most use it only to open files the user picks. Today you narrow each app
  by hand with `apps.<name>.permissions`, and `broadGrantsCheck` stops the
  build until you do.
- **Design.** A global `security.flatnix.strictness` and a per-app
  `apps.<name>.strictness`, with the values `"flathub"` (today's
  behaviour) and `"narrowed"`. Under `"narrowed"`, mkprofile replaces each
  broad grant of the Flathub entry by the replacement that a curated table,
  `lib/data/narrowing.json`, gives for that grant. The table is keyed by
  grant, not by app: for example `host` and `home` become
  `xdg-documents`, `xdg-download` and the FileChooser portal, which hands
  the app every other file the user picks through the document portal.
  The rule applies only when the build shows that the app can use the
  FileChooser portal: a toolkit or engine that calls it (GTK, Qt with the
  portal platform theme, Chromium and Electron with the portal enabled),
  found by the same engine detection the X11 policy uses. An app without
  that signal keeps its grant, and the report says why. Where the app
  matrix shows that the generic rule breaks an app, the table may carry a
  per-app-ID exception (keep the grant, or a different replacement), as
  `aliases.json` carries per-app data today; an exception is data with a
  matrix result as its evidence, not code. Grants you add yourself are
  never narrowed. The report marks each narrowed grant with
  `NOTE: narrowed: host -> xdg-documents, portal`, and
  `acknowledgedBroadGrants` keeps a grant you want.
- **Default.** `"flathub"`: no change. `broadGrantsCheck` treats a grant
  that `"narrowed"` removed as resolved.
- **Security trade-offs.** Narrowing only removes access, so it cannot
  widen a sandbox. The cost is breakage: apps that scan directories on
  their own (photo and music libraries, IDEs that open folders by path,
  recent-file lists that store host paths) lose files they could reach
  before. The document portal can export folders, but an app has to ask
  for them through the portal. A per-app exception in the table is a
  decision about an app's grants that users inherit; it has to be
  reviewable like the database itself. The entry belongs in section 4 of
  the trade-offs.
- **Decisions.** The replacement for each broad grant (`host-os` and the
  `xdg-config` family may need different rules from `home`); whether the
  table may hold per-app exceptions at all, or only grant rules; whether
  `"narrowed"` is a candidate for a later default once the matrix result
  is known.
- **Tests.** Unit tests in `lib/tests/test_mkprofile.py` for every table
  rule, the engine condition and that a user grant is never touched; an
  evaluation check that the default leaves every profile unchanged; a
  check that the table parses and names only known grants; a second app
  matrix column under `"narrowed"`, whose PASS rate decides which rules
  ship; a VM test in which a narrowed app opens a file through the
  FileChooser portal (it depends on the portal end-to-end tests in
  `TODO.md`).
- **Size.** M for the option and table, plus matrix runs.

### 6.2 Learning and audit mode (`FLATNIX_AUDIT=1`)

- **Status.** A first version, for D-Bus only, is built.
  `FLATNIX_AUDIT=1 <app>` passes `--log` to the session bus proxy, which
  writes into a pipe that the launcher reads while the sandbox runs
  (`launcher/src/run/audit.rs`). At exit the launcher prints on stderr the
  `--talk-name` and `--own-name` lines that would have allowed what the
  proxy refused, as a snippet for `apps.<name>.permissions`. Host-escape
  names, portal names and portal backends are named with the reason and
  never offered as a line; calls refused by a visible name's call rules
  are listed without a line; the output says that it covers only what the
  run did. The supervisor is part of the launcher, and the output is only
  printed: no override or audit file is written. Lines and entries are
  bounded, names are validated, and the parser has a fuzz target
  (`audit_log`). Tests: `run::audit` unit tests, two launcher CLI tests
  (the app's bwrap arguments are unchanged, only the session proxy gains
  `--log`) and `vm-audit`, whose printed lines, applied to a second app,
  let the same run pass. Documented in
  [troubleshooting.md](troubleshooting.md#audit-mode) and in section 9 of
  the trade-offs.

  What remains of the design below: the system and accessibility buses
  (the proxy writes one log for every bus without naming the bus, so this
  needs one proxy per bus in audit mode, or a bus tag in xdg-dbus-proxy's
  log); the file recorder (the seccomp user-notification supervisor, with
  the listener passed from an in-sandbox helper or a bwrap change); the
  network recorder; narrowing suggestions for broad grants; a mode-0600
  record under `$XDG_STATE_HOME/flatnix/audit/<appId>/`; a
  `flatnix audit <app>` command.

- **Problem.** When an app misbehaves, finding the missing permission
  means reading `FLATNIX_LOG_DBUS` output and guessing at files. The
  reverse question, which part of a broad grant an app actually uses, has
  no tool at all.
- **Design.** `FLATNIX_AUDIT=1 <app>`, or `flatnix audit <app>`, runs the
  app with its normal sandbox and records three kinds of event into
  `$XDG_STATE_HOME/flatnix/audit/<appId>/`. When the app exits, it prints
  the smallest set of permissions that would have allowed what it did, as
  a Nix snippet for `apps.<name>.permissions`.
  - D-Bus: the proxy already takes `--log` (`FLATNIX_LOG_DBUS`). Audit
    mode passes it for every bus and parses the log for calls the proxy
    refused and names it hid, which map to `--talk-name`,
    `--system-talk-name` and `--own-name`.
  - Files: a path the sandbox does not grant is not mounted, so the app
    sees `ENOENT`, not a permission error. Landlock's audit log
    (Linux 6.15, ABI 7) records only denials of Landlock rules, which
    flatnix uses for its IPC scopes and not for files, and those records
    go to the kernel audit log, which an ordinary user often cannot
    read. fanotify on the host sees only files that exist in the sandbox,
    and its useful mark types need privileges. So the file recorder is a
    seccomp user-notification supervisor in the launcher: a stacked filter
    sends `openat`, `openat2`, `statx`, `newfstatat`, `access`,
    `faccessat2`, `execve` and `readlink` to the launcher, which reads the
    path, records it and lets the call continue unchanged
    (`SECCOMP_USER_NOTIF_FLAG_CONTINUE`). It decides nothing, so the
    known race of reading paths from another process's memory does not
    matter. Paths are reported only when they name a host location that
    exists and is not granted, or when they fall inside a broad grant,
    which gives the narrowing suggestion ("`home` used only under
    `~/Documents`").
  - Two details shape the file recorder. bwrap loads filters with
    `--seccomp` and `--add-seccomp-fd`, which do not set
    `SECCOMP_FILTER_FLAG_NEW_LISTENER`, so the launcher cannot receive a
    listener through bwrap. A small helper inside the sandbox has to
    install the filter just before it executes the app and pass the
    listener over a socket to the supervisor outside, or bwrap needs a
    new option for it. And a recorded path is relative to the calling
    process's directory file descriptor or working directory, in the
    sandbox's mount namespace; the supervisor resolves it through
    `/proc/<pid>` and maps it back to a host path through the sandbox's
    binds before it applies the filter above.
  - Network: whether the app opened any internet socket, and to which
    addresses, from the same supervisor (`connect`, `sendto`), or from
    the DNS log of a private network namespace (6.4). An app that never
    used the network gets `--unshare=network` suggested.
- **Default.** Off. Audit mode never grants anything: the app runs with
  exactly the sandbox it has without it.
- **Security trade-offs.** The log holds file paths and host names the
  app touched, so it is written with mode 0600 and only on request. The
  supervisor parses data the app controls (paths, socket addresses); it
  must bound its sizes and the log's total size, and the parser gets a
  fuzz target. The suggestion covers only what the run exercised, so a
  feature the user did not try is missing from it; the output says so.
  The app chooses which paths and bus names it touches, so it can try
  `~/.ssh`, `~/.gnupg` or `org.freedesktop.secrets` on purpose to have
  the snippet grant them, which is a way to talk the user into widening
  its sandbox. As in 6.3, host-escape grants (4.3) and grants that the
  report marks `CHECK` are therefore never written into the snippet; the
  output names them and links the trade-off instead. Audit mode slows
  every path lookup. The entry belongs in section 9.
- **Decisions.** Whether the supervisor lives in the launcher or in a
  separate helper, and whether the listener comes from an in-sandbox
  helper or a bwrap change; whether a narrowing suggestion may also be written as
  a runtime override file when `runtimeOverrides` is on, or only printed.
- **Tests.** Unit tests for the proxy-log parser, the path filter and the
  snippet writer; a VM test with a test app that calls a denied bus name,
  opens an ungranted file under the home and connects to a local
  listener, and whose printed snippet, applied, lets the same run pass;
  a check that audit mode leaves the bwrap arguments unchanged apart from
  the stacked filter.
- **Size.** L.

### 6.3 Desktop notifications for blocked actions

- **Status.** Built for D-Bus names, off by default:
  `security.flatnix.notifyBlocked` and `apps.<name>.notifyBlocked`
  (profile `options.notifyBlocked`;
  [configuration.md](configuration.md#notifications-for-refused-d-bus-names),
  `launcher/src/run/notify.rs`). With it, the session bus proxy runs with
  `--log` into a pipe the launcher polls while it supervises the sandbox.
  A refused `RequestName` (or another bus method with a name argument)
  gives `--own-name` or `--talk-name`, a call hidden from a name the app
  cannot see gives `--talk-name`; a call the call filter denied on a
  visible name gives nothing, since no single grant allows it. The
  notification shows the whole `apps."<appId>".permissions` line; it has
  no action and never writes anything (the decision below). Host-escape
  names, portal names withheld by `dynamicLauncher` and `spawn`, and
  requests to own any portal name get an explanation without a line. Names are checked as D-Bus bus names before
  use, escaped and shortened. Once per name and kind, at most five per
  launch and at most one every five seconds. One wake of the supervisor
  reads a bounded amount of the log, so a chatty app cannot delay its
  signals. The proxy keeps SIGPIPE
  ignored and the pipe is non-blocking, so a launcher that is gone or
  slow costs log lines, never the app's bus. While `FLATNIX_LOG_DBUS` is
  set the log goes to stdout as before and nothing is sent, since the log
  does not name the bus of a line. The trade-off is a row in section 9.
  Tests: `run::notify` unit tests, a proxy-start test of the log pipe, and
  `vm-dbus-names` with a notification daemon stub.
  Remaining: Spawn calls refused under `spawn = "none"` (they are seen by
  `flatnix-spawn`, a separate process, not by the launcher); launches
  refused by policy (the launcher exits before any app runs, so a
  notification there would also need its own opt-in path); the system and
  accessibility buses (they need a proxy log per bus); a per-session
  rather than per-launch limit; offering a runtime override; a curated
  table of host-service names (`org.freedesktop.Notifications`,
  `org.freedesktop.secrets` and the like) whose `--own-name` line should
  be replaced by an explanation, as the portal names are (documented as a
  residual risk for now); a fuzz target for the log parser.
- **Problem.** A blocked action fails silently or with an error inside
  the app. The user has to know to look at the report or run the app from
  a terminal.
- **Design.** An option `notifyBlocked` (global and per app). The
  launcher, which runs outside the sandbox, sends a desktop notification
  through `org.freedesktop.Notifications` when it sees a block that it can
  attribute without guessing:
  - a bus call the proxy refused (from the proxy log, as in 6.2);
  - a Spawn call refused under `spawn.defaultAccess = "none"`, with
    `apps.<name>.spawn = "all"` as the grant to add;
  - a launch refused by policy (`landlock = "require"`, `x11 = "deny"`
    with the network and no Landlock), with the setting that refused it.

  The notification names the app, what was blocked and the Nix line that
  grants it. It is sent at most once per app, kind and name in a session.
- **Default.** Off.
- **Security trade-offs.** The app chooses what it tries, so it can make
  the notification suggest a grant of its choosing, which is a way to talk
  the user into widening its sandbox. Host-escape names (4.3) and grants
  that the report marks `CHECK` are therefore never offered as a line to
  copy; the notification names them and links the trade-off instead.
  Names from the app are escaped for notification markup and shortened.
  The notification never applies a grant. Frequent notifications train
  users to dismiss them, so they are rate-limited and opt-in. The entry
  belongs in section 9.
- **Decisions.** Whether a notification may offer to write a runtime
  override (only with `runtimeOverrides` on), or only show the Nix line;
  which blocks are worth a notification at all. Taken for now: only the
  Nix line, never an override or an action button; only refusals that
  map to exactly one grant.
- **Tests.** Unit tests for the message builder (escaping, length limits,
  no line for host-escape names, rate limit); a VM test with a
  notification daemon stub that records one notification for a refused
  bus call and none with the option off.
- **Size.** M.

### 6.4 Per-app network control

**Status: first version built** (`apps.<name>.network`;
[configuration.md, "Network control"](configuration.md#network-control),
[security-tradeoffs.md 6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)).
What exists:

- `network = "no-loopback"`: with the network, a private namespace that
  `pasta` connects (decision: `pasta`, from nixpkgs), always with
  `--map-host-loopback none` and `-t none -u none -T none -U none`, which
  a unit test checks as an invariant. DNS to two link-local and
  unique-local addresses is forwarded to the host's first resolver, also
  on the host's loopback.
- `network = "no-lan"`: in addition, policy-routing rules (not nftables)
  that refuse private, shared-address, link-local, unique-local and
  multicast destinations with `EACCES`, written by a helper in the
  namespace's owning user namespace before the app starts. Policy
  routing needs no nftables module in the namespace and no extra tool.
  Both modes also refuse the host's own addresses at launch (pasta would
  deliver them over the host's loopback, past its inbound firewall).
- bwrap waits on `--block-fd` until pasta and the rules are in place; a
  failure, or a launcher that dies during the set-up, kills the sandbox
  before the app runs.
- Spawn sub-sandboxes of such an app get no network (they cannot join its
  namespace); relaunches get their own namespace. Landlock is decided for
  the private namespace as for an app without the host network (the
  abstract-socket scope applies), and the TCP X display warning is not
  given (a TCP X server on all addresses is out of reach through the
  host's addresses known at launch, not through ones added later).
- Tests: unit tests (pasta's arguments, the rule messages, the rules in a
  real namespace, the option in the profile and the builder),
  `eval-option-plumbing`, and `vm-network` (two VMs: the host's loopback
  listener and abstract socket refused, LAN reachable or `EACCES`, an
  internet-like address and DNS through a loopback resolver, no inbound
  port, no pasta left after the app).

What remains of the design below: `"none"` as a value (today
`--unshare=network` in `permissions`), name allowlists with a resolver
and nftables sets, `dnsLog`, `forward` for loopback login callbacks,
`lan = "only"`, routing through a SOCKS proxy, Tor or WireGuard, and the
same base for the CLI sandboxes' `network = "isolated"`. Tor and VPN
routing would come as a documented recipe first. The original design
follows.


- **Problem.** An app has the host's network or none, as under Flatpak.
  With the network it shares the host's network namespace: it reaches
  services on the host's loopback, the LAN, and every abstract Unix
  socket of the host, which only Landlock's scope on Linux 6.12 and later
  closes ([1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
- **Design.** `apps.<name>.network` with `"host"` (today's
  `shared=network`), `"private"` and `"none"`. `"private"` gives the app
  its own network namespace connected through a user-mode stack, `pasta`
  (or `slirp4netns`), without access to the host's loopback. Neither stack
  does that by default: `pasta` maps its gateway address to the host's
  loopback and forwards ports automatically, and `slirp4netns` also
  reaches the host's loopback unless told not to. The launcher therefore
  always starts `pasta` with `--map-host-loopback none` (or `--no-map-gw`)
  and `-T none -U none`, or `slirp4netns` with `--disable-host-loopback`,
  and a test checks these arguments as an invariant. Abstract
  Unix sockets belong to the network namespace, so a private namespace
  also closes the X server's abstract socket on kernels without
  Landlock's scope. On top of `"private"`:
  - `allow = [ "example.org:443" ]`: a resolver in the launcher answers
    only the listed names and adds their addresses to an nftables set in
    the namespace, which drops everything else. The rules are written
    while the launcher still holds `CAP_NET_ADMIN` in the namespace; the
    app never has it.
  - `lan = false` or `lan = "only"`: drop or allow only private, link-local
    and unique-local destinations.
  - `via = "socks5://..."` or a WireGuard configuration: route the
    namespace through a userspace tunnel (a tun-to-SOCKS bridge to a
    local Tor or other proxy, or `wireguard-go`), so a single app uses a
    VPN or Tor without the rest of the session.
  - `dnsLog = true`: the resolver records the names the app looked up.
  - `forward = [ 8080 ]`: ports forwarded from the host's loopback, for
    login callbacks to `127.0.0.1`.

  The CLI sandbox design already plans the same base as
  `network = "isolated"` ([cli-sandbox.md §10](cli-sandbox.md#10-not-implemented));
  both would share one implementation.
- **Default.** `"host"` for apps whose entry shares the network, as now.
- **Security trade-offs.** A name allowlist is only as strong as the
  resolver: an app can connect to a literal address that the set does not
  hold (dropped), but several names share addresses on content delivery
  networks, so an allowed name can open more of the internet than it
  says. LAN discovery (mDNS, printers, casting) breaks in `"private"`.
  OAuth flows that redirect to the app's loopback port need `forward`.
  Each instance runs a `pasta` process, which costs memory and some
  throughput. The DNS log is personal data and is off by default. The
  entry belongs in section 6.
- **Decisions.** `pasta` or `slirp4netns` as the stack; whether name
  allowlists are in scope, or only address and port rules; whether Tor
  and VPN routing belong in flatnix or in a documented recipe.
- **Tests.** A VM test with a private app that cannot reach the host's
  loopback listener or a host abstract socket with Landlock off, reaches
  an allowed name on a second VM and not another one, and whose DNS log
  records the lookup; unit tests for the option parsing and the nftables
  rules; a check that `"host"` leaves the bwrap arguments unchanged.
- **Size.** L.

### 6.5 Sandboxing imperative runs (`flatnix run`)

- **Status.** Built, behind `security.flatnix.imperativeRun.enable`
  (default `false`):
  `flatnix run [--app-id ID] [--print-wrapper] <installable> [-- args]`
  ([configuration.md](configuration.md#running-a-package-imperatively),
  [trade-off 5.7](security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation)).
  The modules install `/etc/flatnix/wrap.nix` (standalone Home Manager:
  `$XDG_DATA_HOME/flatnix/wrap.nix`), which applies
  `lib/imperative-run.nix` to the configuration's store paths (including
  the sandbox's tools) and global settings, and name its store path in the
  command's configuration. The command evaluates the flake output and
  applies the file to it in pure mode as `nix run` does
  (values as JSON data in a fixed expression; no `--impure`, so the flake's code reads no
  environment variables and no file by its absolute path, and nixpkgs
  overlays in the home directory do not reach the builder; a flake input
  can still name the user's files, as with `nix run`), builds the wrapper of
  `lib.wrapImperative` and runs the program only if the wrapper sandboxes
  it. Runs get the strict profile
  and the app ID `org.flatnix.run.<pname>` (no Flathub match, alias or own
  ID from the package, no `apps` entries, every program wrapped);
  `--app-id` is an override with the Flathub entry's permissions. Tests:
  `vm-flatnix-run`, `eval-imperative-run`, `ImperativeRun` in
  `lib/tests/test_mkprofile.py`, `launcher/tests/flatnix_run_cli.rs`.
  Decisions taken: Flathub matching only with an explicit `--app-id`; no
  shell integration (the configuration guide shows an optional alias and
  its bypass); the `wrap` helper of `TODO.md` stays a separate item.
  What remains: `nix shell` and `nix-shell -p`, flake `apps` outputs,
  raw store paths and Nix files as installables, `apps.<name>` entries
  for a run named with `--app-id`, a GC root for the wrapper, and the
  `programs.flatnix.shellShim` below if the alias proves too weak.
- **Problem.** `nix run`, `nix shell` and `nix profile install` bypass
  flatnix ([5.5](security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)).
  Trying an app means running it unsandboxed.
- **Design.** `flatnix run <installable> [-- args]` builds the installable,
  wraps it with the same builder and the same global settings as the
  configuration, and runs the wrapper. The modules install a small Nix
  file (for example `/etc/flatnix/wrap.nix`) that holds the system's
  `wrapPackage` with its settings, so the command does not need to know
  the configuration; it calls
  `nix build` with that function and the installable. An
  optional shell integration (`programs.flatnix.shellShim`) defines
  `nix run`, `nix shell` and `nix-shell -p` wrappers for interactive shells
  that route a package with GUI signals (a desktop entry, the same signals
  the builder uses) through `flatnix run` and leave everything else alone.
  An arbitrary flake can ship a desktop entry, metainfo ID, program name
  or homepage that matches a Flathub app, and so claim that app's grants
  (4.4, 4.11). `flatnix run` therefore gives the installable the strict
  profile with a synthesised ID by default; it uses a Flathub entry only
  when the user names it with `--app-id`.
- **Default.** The command is installed with `security.flatnix.enable`;
  `flatnix run` is off until `imperativeRun.enable` is set; the shell
  integration is off; runs get the strict
  profile unless `--app-id` names a Flathub entry.
- **Security trade-offs.** Evaluating a flake runs its Nix code, as
  `nix run` does, and flatnix does not sandbox evaluation. The shell
  integration is a convenience, not a boundary: `command nix run`,
  scripts and non-interactive shells bypass it, and the documentation has
  to say so. A run that changes nothing on the system also leaves no trace
  in the permissions manifest, so `flatnix-permissions-diff` does not see
  it. Flathub matching uses what the package itself ships, so a flake
  from an arbitrary source could claim a Flathub app's ID and inherit its
  broad grants: `home`, for example, lets it write shell start-up files
  or autostart entries, which gives code execution on the host, and the
  host-escape filter of 4.3 covers only bus names. This is why matching
  is off for `flatnix run` unless `--app-id` is given. The entry belongs
  in section 5, next to 5.5.
- **Decisions.** Whether `flatnix run` replaces the `wrap` helper listed
  in `TODO.md`; whether the shell integration is worth its bypass caveat;
  whether Flathub matching for `flatnix run` stays limited to an explicit
  `--app-id`.
- **Tests.** A VM test that runs a local flake's test app through
  `flatnix run` and finds it sandboxed (`/.flatpak-info`, the instance
  directory) with the configuration's settings; a test that the shell
  integration leaves a command-line package unwrapped.
- **Size.** M.

### 6.6 dconf binds and `migrate-path`

- **Problem.** `[X-DConf]` is written to `/.flatpak-info`, but the binds
  of `flatpak_run_add_dconf_args` are missing
  ([flatpak-comparison.md, Not implemented](flatpak-comparison.md#not-implemented)).
  Apps that use GLib's keyfile settings backend in the sandbox do not see
  the system's dconf defaults and locks, and an app with a `migrate-path`,
  such as GNOME Calculator, does not take over its settings from the host.
- **Design.** A port of Flatpak's behaviour: read the host's dconf
  databases for the `paths` and `migrate-path` of the entry, write the
  defaults and locks under those paths as keyfiles that bwrap binds at
  `/etc/glib-2.0/settings/`, and, on the first start only, when the app has
  no keyfile yet, copy the user's values under `migrate-path` into the
  app's keyfile in `~/.var/app/<appId>`. Flatpak accepts only a
  `migrate-path` that corresponds to the app ID; the port keeps that
  check. The launcher needs a reader for dconf's GVDB files.
- **Default.** Off at first: one opt-in (`dconf.enable = false`) gates
  both the defaults and locks keyfiles bound at `/etc/glib-2.0/settings/`
  and the `migrate-path` copy, so no app gets new files until it is set,
  and the new parser and the copy can be tested before they run for
  everyone. Flatpak does
  this by default, so parity is the argument for turning it on later.
- **Security trade-offs.** The launcher reads the user's whole dconf
  database, which holds settings of every program, and copies the subtree
  the entry names into the app's data. The app-ID check limits that to
  the app's own path. The GVDB reader parses a file other programs write,
  so it needs a fuzz target. The entry belongs in section 4.
- **Decisions.** Whether to turn it on by default once tested, as under
  Flatpak.
- **Tests.** Unit tests for the GVDB reader against files written by
  dconf, and for the path check; a fuzz target; a VM test with a host
  dconf value under a test app's `migrate-path` that the sandboxed app
  reads once, and a lock that it cannot change.
- **Size.** M.
- **Status.** Built, behind `dconf.enable` (off). The launcher reads the
  dconf profile and its databases with its own GVDB and GVariant readers
  (`launcher/src/dconf.rs`, `gvdb.rs`, `gvariant.rs`), binds the defaults
  and locks of the app's path and its `paths` at
  `/etc/glib-2.0/settings/`, and on the first start writes the user's
  values under a checked `migrate-path` to the app's keyfile. One
  deviation from Flatpak: the user's value of a single key in `paths` is
  copied only below that checked `migrate-path`. The reader takes values
  in normal form only, counts each printed value against its output cap,
  and stops at a fixed work budget (a count of operations, not a time
  limit). A hostile database or profile can still delay the launch and
  use a lot of memory for a moment; trade-off 4.17 lists what the limits
  do not bound. As in Flatpak, defaults and locks come from the app ID's own
  path and `paths`, not from the `migrate-path`. The tests listed above exist: unit tests against a
  database `dconf compile` wrote, the fuzz targets `gvdb` and
  `gvariant_glib` (the latter against GLib), and `vm-dconf`. What
  remains: the decision to turn it on by default, and Spawn
  sub-sandboxes (`flatpak-spawn --sandbox`), which do not get the files
  yet. The entry is
  [trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path).

### 6.7 Steam and other FHS apps out of the box

- **Status.** Partly built. The X11 rule exists as the third option
  below: `fhs.x11 = "declared"`, off by default
  ([2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11)).
  Under `wayland-preferred` an FHS-mode app then keeps the X11 it
  declares; the default, non-FHS apps, per-app `x11` and a global `deny`
  are unchanged, and Steam still needs its two per-app settings. Tested in
  `lib/tests/test_mkprofile.py`, `lib-tests` (`fhs-x11-*`),
  `eval-option-plumbing` and `vm-x11-policy` (an FHS app keeps X11 on a
  Wayland session, one with `apps.<name>.x11 = "wayland-preferred"` and a
  non-FHS app of the same shape do not). Not built: the notice for a
  refused Spawn call, because under the default `spawn = "none"` the D-Bus
  proxy refuses the call before flatnix sees it, so the notice needs the
  proxy log of 6.2 and the notifications of 6.3; until then the
  evaluation warning about multi-arch FHS environments with Spawn access
  `none` names the missing setting. Not built either: the VM tests that
  take the other launchers out of `excludes.json`.
- **Problem.** Steam needs two settings that widen its sandbox,
  `spawn = "all"` and `x11 = "flatpak"`
  ([7.2](security-tradeoffs/07-fhs-mode-and-steam.md#72-steam)), and other
  FHS game launchers are built-in excludes until each has a VM test. Under
  the default `wayland-preferred` policy an FHS app loses X11 whenever the
  build cannot prove that it is an X11-only client, and for FHS apps the
  proof is often impossible: much of what they run is downloaded at run
  time.
- **Design.** No per-app preset: the settings must follow from generic
  signals. Three building blocks:
  - The notification of 6.3 for a refused Spawn call names
    `spawn = "all"`, so the missing setting is visible at the first start.
  - An X11 rule for FHS roots, chosen by the maintainers (below).
  - VM tests for the excluded launchers, one by one, after which each
    leaves `excludes.json`.
- **Default.** Unchanged: Steam needs the two settings, and the launchers
  stay excluded until tested.
- **Security trade-offs.** `spawn = "all"` lets the app relaunch itself
  with a caller-chosen `/usr`
  ([3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)).
  X11 gives the app the input and windows of every X11 client, and with
  the network it turns Landlock's abstract-socket scope off
  ([2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)).
  Any rule that gives FHS apps X11 by default widens every FHS app, not
  only games.
- **Decisions.** The open question is X11 for FHS apps. The options are:
  keep the current policy (an FHS app that declares Wayland loses X11
  unless the build proves it needs it); treat "FHS root with code
  downloaded at run time" as positive evidence, so such an app keeps the
  X11 it declares; or a separate global option, for example
  `fhs.x11 = "declared"`, off by default. The second changes a default
  and needs a trade-off entry in section 2; the third keeps the default
  and makes the choice explicit. Spawn stays `none` by default in every
  option.
- **Tests.** For each launcher that leaves the excludes: a VM test of its
  offline start in FHS mode. For the X11 rule: evaluation and VM checks of
  the chosen option, and that non-FHS apps are unaffected.
- **Size.** M for the X11 rule and the notification, M per launcher.

### 6.8 CVE report per app closure

- **Problem.** A sandbox limits what a vulnerable app can reach, but
  users do not see which of their apps carry known vulnerabilities.
- **Design.** `flatnix cves [app]`, a diagnostic command that runs
  `vulnix` (or a similar matcher) on each wrapped app's inner package
  closure, not the wrapper's, and prints the findings per app next to the
  app's broad grants, so that a vulnerable app with `home` stands out.
  The vulnerability feed is downloaded and matched locally. It runs on
  demand, never during a build, because builds have no network.
- **Default.** Not run; the command exists only on request
  (`security.flatnix.tools.cves = true`).
- **Security trade-offs.** No sandbox change. Matching by name and
  version gives false positives (nixpkgs patches without a version
  change) and misses vulnerabilities in vendored code; the output says
  so. Querying an online service would leak the installed software, so
  the design matches locally. The feed is a large download. No
  trade-off entry is needed; the limits go in the command's
  documentation.
- **Decisions.** `vulnix` or another matcher; whether the report links to
  the output or stays separate.
- **Tests.** A check with a small fixture feed and a closure with a known
  matching name and version; unit tests for the per-app grouping.
- **Size.** S.
- **Status: built** ([cves.md](cves.md)). `flatnix cves [--json]
  [--mirror URL] [appId...]` runs vulnix (`--closure`) once per package
  over the app's own outputs, groups the findings per app and prints them
  next to the broad filesystem grants, the network and all devices, with
  a `NOTE` for an app that has both. The option is
  `security.flatnix.cves.enable` (off), with `cves.package`, rather than
  `tools.cves`: `tools` holds the internal tool paths written into every
  profile. Decisions taken: vulnix as the matcher; the report only says
  that the command exists (a `CVEs:` line and `report.json` `cves`), never
  the findings. One thing the design did not foresee: vulnix's cache is a
  database of Python pickles, so the command keeps it in
  `$XDG_RUNTIME_DIR/.flatnix/vulnix`, which no sandbox can reach whatever
  it is or was granted, and refuses a cache directory that is a link or
  not the user's own 0700 (a check of which apps can write a cache in
  `~/.cache` was tried first and dropped: it missed symbolic links, IDs
  shared by two packages, IDs in two indexes and caches written earlier).
  The cost, documented in section 9 of the security trade-offs, is tmpfs
  memory and a new download in each login session. A plain-http mirror
  gets a warning. Tests: unit
  tests (`cves::tests`), the command with a fake vulnix
  (`launcher/tests/cves_cli.rs`), and the flake check `cves-command`,
  which runs the real vulnix offline against a fixture feed served on the
  loopback and fixture derivations registered in a store database of the
  build's own.
- **Remaining.** Scans fail for apps whose derivations are not in the
  local store (a system deployed from another machine); a mode that maps
  outputs to derivations at build time would cover that. vulnix's
  whitelist files are not passed through yet. A cache directory outside
  the runtime directory that is still out of every sandbox's reach (for
  machines with little memory) is not offered.

### 6.9 Provenance in the report

- **Status.** Built. The report line of every app shows
  `provenance=source`, `binary` or `unknown`; a binary app that keeps a
  broad Flathub grant or a `host`/`host-root` grant from any layer gets
  `NOTE: binary app (<types>) with broad grants: ...`. `report.json` has
  `provenance` and `sourceProvenance` per group; the profile
  (`match.sourceProvenance`) and the permissions manifest record the
  values only when the package sets them, so other profiles and
  permissions-manifest entries are unchanged. Only the four
  `lib.sourceTypes` names are kept: any other value, which the package
  controls, counts as `unknown` and is never shown as text.
  `flatnix-permissions-diff` shows a recorded change as an other change,
  never a widening; it ignores the field when the baseline lacks it and
  shows `-> (unset)` when a package drops it. There is no build check,
  and `unknown` is shown as it is
  ([security-tradeoffs 4.13](security-tradeoffs/04-identity-permissions-and-data.md#413-source-provenance-is-the-package-maintainers-claim)).
  Not done: Flathub's `verified` and FLOSS flags in the same column; the
  provenance of apps from another member package of an aggregate (they
  show `unknown`); CLI sandboxes (`wrapCli`) do not record it yet; an
  opt-in build check for binary apps with broad grants, if wanted later.
- **Problem.** The report does not say whether an app was built from
  source or repackages a binary. A binary app with a broad grant runs code
  nobody in nixpkgs built, with wide access.
- **Design.** The builder reads `meta.sourceProvenance` (`fromSource`,
  `binaryNativeCode`, `binaryBytecode`, `binaryFirmware`) at evaluation
  time and records it in the profile and the permissions manifest. The
  report shows `provenance=source`, `binary` or `unknown` (the attribute
  is not set), and adds
  `NOTE: binary app with broad grants` when a binary app keeps a broad
  grant or `host`. Flathub's `verified` and FLOSS flags, which the
  database already records, fit in the same column.
- **Default.** On as report information, since it only adds lines. An
  optional build check, like `broadGrantsCheck`, stays opt-in.
  `flatnix-permissions-diff` does not count a change of the provenance
  field as a widening, and an old baseline without the field compares
  cleanly, so the first update after it ships does not flag every app.
- **Security trade-offs.** `sourceProvenance` is metadata set by package
  maintainers. It is not verified, and a missing value does not mean
  "from source"; the report must not present it as a guarantee. The entry
  belongs in section 4.
- **Decisions.** Whether to add the opt-in build check; how to show
  `unknown`, which is common.
- **Tests.** Unit tests for the mapping of the provenance values; a
  `lib-tests` check with a test package marked `binaryNativeCode` and a
  broad grant that gets the `NOTE`; a `flatnix-permissions-diff` test
  with a baseline that lacks the field.
- **Size.** S.

### 6.10 Per-app seccomp from observed syscalls

- **Problem.** Every app gets Flatpak's denylist filter (with its
  features). A program that uses a few dozen syscalls can make every
  other syscall the kernel allows, which is the kernel's attack surface.
- **Design.** A recording run, part of the audit mode of 6.2, logs the
  syscalls the app made through the same user-notification supervisor.
  A filter that returns `SECCOMP_RET_LOG` is not used: its records go to
  the kernel audit log or `dmesg`, which an ordinary user often cannot
  read, the reason 6.2 does not use Landlock's audit log. The result is a
  list per architecture that you commit next to the configuration and set
  as `apps.<name>.seccomp.allow = ./app-syscalls.json`. The builder
  generates a stacked allowlist filter from it, which runs together with
  the Flatpak filter, as the stacked io_uring filter does today
  ([seccomp/README.md](../seccomp/README.md)). Stacked filters can only
  narrow. Syscalls outside the list fail with `ENOSYS`, so that libraries
  fall back as they do on an older kernel, and are logged. The syscalls an
  app uses to sandbox itself (`seccomp`, `prctl`, `landlock_*`,
  `unshare`) are always allowed, whatever the recording says.
- **Default.** Off.
- **Security trade-offs.** A recording misses code paths the run did not
  take, and a library update can switch to a newer syscall (`clone3`,
  `statx`, `faccessat2`), so allowlisted apps break after updates in ways
  that are hard to trace. `ENOSYS` makes most of these fallbacks work
  but can turn a failure into a quiet behaviour change. Worse, an app
  with its own in-process sandbox (a seccomp-bpf or Landlock sandbox, as
  browser engines have) that got `ENOSYS` for those calls could quietly
  run without it; the list of always-allowed calls above prevents that,
  and it has to stay complete as kernels add such calls. The list is
  architecture-specific. The entry belongs in section 1.
- **Decisions.** `ENOSYS` or `EPERM` for unlisted syscalls; whether
  argument filtering is in scope, or only syscall numbers.
- **Tests.** Generator unit tests and a golden file for a fixed list; a
  VM test in which an app runs under its recorded list and an unlisted
  syscall returns `ENOSYS`; a check that the default filter set is byte
  for byte unchanged.
- **Size.** M.

### 6.11 Permissions viewer that writes Nix

- **Built (command line).** `flatnix permissions <appId>` lists an app's
  effective permissions as finish-args, each with the layer it comes
  from (Flathub entry, strict or empty base, curated overrides, generated
  layers such as the X11 policy, `apps.<name>` entries, an override file
  read at launch), and the grants an override file takes away at launch.
  `--nix` prints the `apps.<name>.permissions` list: the current entries
  and, commented out, the finish-arg that revokes each other grant. It
  only prints. The sources come from `match.layerGrants`, which the
  builder writes into each profile only with
  `security.flatnix.permissionOrigins = true` (off by default; without
  it, only apps with a single layer have a known source). See
  [configuration.md](configuration.md#where-a-permission-comes-from) and
  [security-tradeoffs.md 4.15](security-tradeoffs/04-identity-permissions-and-data.md#415-the-permissions-viewer-prints-nix-it-changes-nothing).
- **Remaining.** The interactive terminal UI over every app of the
  indexes and a GUI (design only); writing runtime override files
  (not built: it would have to refuse host-escape grants and run outside
  every sandbox); sources for CLI sandboxes (their builder does not
  record layers yet); a VM test that applies a printed snippet,
  rebuilds and compares `--show-permissions` before and after (the unit
  test `snippet_applies` checks this on the merged context).
- **Problem.** Flatseal cannot list flatnix apps, and its grants are
  ignored ([Interoperating with Flatpak tooling](#interoperating-with-flatpak-tooling)).
  Reading `--show-permissions` output is not a substitute for a view of
  every app.
- **Design.** A viewer, first as a terminal UI and later perhaps a GUI,
  that lists the apps from the app indexes and shows each permission with
  its layer (Flathub entry, strict base, your `permissions`, overrides),
  using the data behind `flatnix info`. Toggling a permission does not
  change the system: it produces the Nix line, for example
  `apps.gimp.permissions = [ "--nofilesystem=home" ];`, to paste into the
  configuration. With `runtimeOverrides` on it could also write the
  override file.
- **Default.** Not installed; a separate package or `tools.viewer`.
- **Security trade-offs.** As long as it only prints Nix, it changes
  nothing. Writing override files makes it a way to widen sandboxes
  without a rebuild; it then has to refuse host-escape grants
  itself, because the override loader applies them
  ([4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)),
  and run outside every sandbox. The override directory is already masked
  inside sandboxes. The entry belongs in section 4.
- **Decisions.** Terminal UI, GUI or both; whether it may write override
  files.
- **Tests.** Unit tests for the snippet writer against the profile
  schema; a test that every snippet it writes, applied, gives the shown
  permissions (`--show-permissions` before and after).
- **Size.** M for a terminal UI, L for a GUI.

### 6.12 Permission diffs in dotfiles CI and team baselines

- **Problem.** `flatnix-permissions-diff` and the baseline
  ([updates.md §2](updates.md#2-permission-changes-between-generations))
  work on one machine. Users who keep their configuration in a repository
  cannot see a permission change in a pull request, and a team has no
  shared policy.
- **Design.** A GitHub Action in this repository that builds the
  permissions manifest of a configuration for the base and the head of a
  pull request, runs `flatnix-permissions-diff --json` on them, and posts
  the result as a job summary. With `--exit-code` it fails on an added or
  widened app. A team baseline is a manifest kept in a shared repository
  that several configurations import as `permissionChanges.baseline`. A
  policy file next to it (grants that are never allowed, such as `host`,
  or allowed only with an acknowledgement) is checked by a new
  `flatnix-permissions-diff --policy` mode.
- **Default.** Nothing changes for users who do not add the action.
- **Security trade-offs.** Building a configuration from a pull request
  runs that pull request's Nix code in CI. The action must run on the
  `pull_request` event with a read-only token and no secrets, never on
  `pull_request_target`. The design posts only a job summary. A comment on
  a fork's pull request would need a separate `workflow_run` job with a
  write token that reads an artifact the untrusted run produced; that job
  must treat the artifact as untrusted data, never check out or run the
  pull request's content, and escape what it posts. Building the manifest builds the wrappers and
  their profiles, which takes as long as building the configuration
  without a binary cache. The entry belongs in section 4, next to 4.8.
- **Decisions.** Whether the action lives in this repository; the policy
  file's format.
- **Tests.** A workflow in this repository that runs the action on two
  test configurations and checks its summary and exit status; unit tests
  for the policy mode.
- **Size.** M.
- **Status.** Partly built. Built: the action
  `.github/actions/permissions-diff` (job summary, `fail-on-widen`, a
  `baseline` file read at the base commit for team baselines,
  `upload-report`), the comment action
  `.github/actions/permissions-diff-comment` for a separate `workflow_run`
  job that validates the untrusted report and checks its pull request and
  commit before it posts, the documentation
  ([updates.md 2.4](updates.md#24-in-pull-requests-to-your-configuration-github-action-optional)),
  the trade-off
  ([4.16](security-tradeoffs/04-identity-permissions-and-data.md#416-permission-diffs-in-pull-requests-a-report-not-a-gate)),
  unit tests of the action's scripts with a stub `nix` and `gh`, and a
  workflow that runs the action on a two-commit fixture repository. The
  action lives in this repository, so a user pins one commit for flatnix
  and the action. Not built: the `flatnix-permissions-diff --policy` mode
  and its policy file (grants never allowed, or allowed only with an
  acknowledgement); a workflow that builds two real NixOS test
  configurations through the action (the fixture's "configuration" is a
  manifest file, and the `permission-changes` check covers building real
  manifests).

### 6.13 aarch64 VM tests

- **Problem.** aarch64 is built in CI but not tested: GitHub's arm64
  runners have no `/dev/kvm`, so the VM tests do not run there. Cloud
  servers such as Hetzner's arm64 ones are virtual machines without nested
  KVM either, so a runner with arm64 KVM means self-hosted arm64 hardware:
  a bare-metal server or a machine of a maintainer.
- **Design.** Three options, not exclusive:
  - a small group (`vm-basic`, `vm-strict`, `vm-fhs-env`) under QEMU's
    software emulation on the arm64 runner, with longer timeouts. It is
    many times slower than KVM, so it can only be a smoke test, run on a
    schedule;
  - adding the existing groups as soon as GitHub's arm64 runners offer
    `/dev/kvm`; the CI step already fails rather than skips without it;
  - a self-hosted runner on arm64 hardware with KVM, used only for
    pushes to `development` and `main`, never for pull requests from
    forks.

  The byte comparison of the aarch64 seccomp filters with Flatpak's
  needs no VM and already runs on the arm64 runner
  (`seccomp-flatpak-parity`).
- **Default.** Not applicable.
- **Security trade-offs.** A self-hosted runner that ran code from fork
  pull requests would give strangers a machine; hence pushes only, and
  ephemeral runners. No trade-off entry is needed.
- **Decisions.** The full VM tests need the self-hosted runner, so the
  remaining decision is whether to run and pay for such hardware. Until
  then, the QEMU smoke test is the only option that needs none.
- **Tests.** The point of the item.
- **Size.** M.

### 6.14 Tests for untested paths

- **Problem.** Several forwarding paths have no VM test
  ([`tests/vm/README.md`, Not covered](../tests/vm/README.md#not-covered)).
- **Design.** One test each:
  - cups: a CUPS daemon with a file backend in the VM; an app with
    `--socket=cups` prints, an app without it cannot reach the socket;
  - pcsc: `pcscd` with a virtual reader; the granted app lists the
    reader, an ungranted one cannot connect;
  - `per-app-dev-shm`: two instances of one app share `/dev/shm`, another
    app and the host do not see it, it is kept while an instance runs,
    and it is removed with the last instance;
  - real Xorg: a VM with an Xorg session instead of Xwayland; X11 apps,
    Xauthority filtering, and the abstract socket with and without
    Landlock;
  - USB portal: a QEMU USB device with a known vendor and product; the
    `--usb` and `--nousb` lists and `--device=usb` decide what the portal
    enumerates.
- **Default.** Not applicable.
- **Security trade-offs.** None; the tests check existing behaviour.
- **Decisions.** None beyond the CI time each test adds.
- **Tests.** The point of the item.
- **Size.** S each, M together.
- **Status.** Built as two VM tests
  ([`tests/vm/README.md`](../tests/vm/README.md)). `vm-host-services`
  covers cups (a spool queue on a missing device), pcsc (vsmartcard's
  virtual reader), `per-app-dev-shm` and the USB portal (a QEMU
  `usb-serial` device). `vm-xorg` runs an Xorg session under lightdm and
  checks X11 apps, the Xauthority filter and the abstract socket with and
  without Landlock. Both run in existing CI groups (`spawn-cli` and
  `display`). Two findings changed the design: the portal decides what it
  enumerates from the `--usb`/`--nousb` lists alone, and `--device=usb`
  only binds `/dev/bus/usb`, so the test checks the two separately; and
  per-app `/dev/shm` is removed by the next launch after the last
  instance, as in Flatpak, not when that instance exits. The USB portal's
  device acquisition (`AcquireDevices`) is tested as well, with a stand-in
  backend for the consent step. What remains: a desktop's own consent
  dialog, real printers and card readers, and remote X11 displays.

### 6.15 Fuzzing the remaining parsers

- **Problem.** The fuzz targets in `launcher/fuzz` cover the key file,
  override, metadata, finish-args, profile, shim, shell-quoting, D-Bus and
  Spawn request parsers (including the Spawn environment block and mount
  info) ([`launcher/fuzz/README.md`](../launcher/fuzz/README.md)). Other
  parsers read data from files, the environment or the sandbox without a
  target.
- **Design.** New targets, each with properties as the existing ones:
  - the launcher: Xauthority files and `DISPLAY` (`run/x11.rs`), X11 TCP
    addresses, `PULSE_SERVER`, Qt plugin metadata (`run/qttheme.rs`),
    the permissions manifest (`permdiff.rs`) and the
    proxy log parser of 6.2 (the GVDB and GVariant readers of 6.6 have
    the targets `gvdb` and `gvariant_glib`);
  - the Python side, with a Python fuzzer such as Atheris or property
    tests: mkprofile's readers of package files (ELF and metainfo), which
    read what a package ships, and `db/gvariant.py`, which reads data
    fetched from Flathub.

  They join the weekly workflow and the seed replay in every pull
  request.
- **Default.** Not applicable.
- **Security trade-offs.** None.
- **Decisions.** The Python fuzzer.
- **Tests.** The targets' properties, replayed over their seeds in
  `just unit-launcher`.
- **Size.** S per target, M together.
- **Status.** Built: the targets `x11`, `x11_tcp`, `pulse_server`,
  `qt_plugin`, `qt_conf` and `permdiff`; property tests on seeded random
  mutations for mkprofile's ELF and metainfo readers and the MIME
  rewriter (`PackageReaderProperties` in
  `lib/tests/test_mkprofile.py`); and a short run of every target in each
  pull request that changes the launcher (8 seconds each, from the seeds
  and the corpus the weekly run caches; not a required check). The Python
  side uses property tests with the standard library instead of Atheris,
  so it needs no new dependency and runs with the other unit tests.
  `db/gvariant.py` already had mutation tests against GLib
  (`db/tests/test_units.py`). The targets found four bugs, each fixed
  with a regression test ([`launcher/fuzz/README.md`](../launcher/fuzz/README.md)).
  The proxy log parser of 6.2 (`audit_log`) and the GVDB reader of 6.6
  (`gvdb`) have targets too.

### 6.16 An outside security audit

- **Problem.** No one outside the project has reviewed the launcher, the
  builder and the module guards (listed in `TODO.md`).
- **Design.** What an auditor needs:
  - a threat model: what flatnix protects against and what not, from
    [architecture.md §1](architecture.md#1-goal-and-threat-model) and the
    [Flatpak comparison](flatpak-comparison.md#threat-model), in one
    place;
  - the scope: the launcher (`launcher/src/run`, `spawn`, the shim), the
    seccomp generator and filters, the builder and mkprofile (which trust
    package-controlled signals), the modules' guards, the database
    pipeline and its signature check, and the CLI sandboxes. bubblewrap,
    xdg-dbus-proxy, the kernel and Flatpak are out of scope except where
    flatnix uses them;
  - a tagged release to audit, a guide to build and run the VM tests, the
    trade-off documents as the list of known weaknesses, the fuzzing and
    test coverage, and the past security fixes from the changelog;
  - a disclosure route for the findings, as in `SECURITY.md`, and a plan
    to publish the report.
- **Default.** Not applicable.
- **Security trade-offs.** None in code. Findings would get trade-off
  entries or fixes.
- **Decisions.** Funding (for example a grant from a programme that
  funds free-software security), the auditor, the scope, and whether the
  report is published in full.
- **Tests.** Not applicable.
- **Size.** L, most of it outside the project.
- **State.** Built: [security-audit-scope.md](security-audit-scope.md)
  collects the threat model, the scope and what is out of it, the entry
  points of untrusted input, how to build and run the tests, the test and
  fuzzing coverage, the known weaknesses, and how findings and the report
  are handled. Remaining: choosing the release to audit, funding,
  the choice of auditor, and the audit itself.

### 6.17 Follow-ups of the first batch

Small gaps left by ephemeral runs and resource limits, `flatnix doctor`,
the `vm-electron` restart subtest and the app matrix's expected verdicts.

- **Built.**
  - Host theming in an ephemeral run mounts the host's toolkit
    configuration over the run's own `config` directory and no longer
    resolves the real `~/.var/app/<appId>/config` on the host
    (`run_refusals_cli` `ephemeral_host_theming_ignores_the_real_data_directory`).
  - The build report has a `NOTE` line for `apps.<name>.ephemeral` and
    `apps.<name>.limits`, and `flatnix-run --show-permissions` ends with
    `# Ephemeral:` and `# Resource limits:` comments (the output stays a
    keyfile).
  - `flatnix doctor` reads the report's `spawn.yielded` (the read-only
    option `security.flatnix.spawn.yielded`, set by the NixOS module)
    instead of matching the text of the Spawn line.
  - `vm-electron` fails when the window of the app restarted after
    SIGKILL never appears. The wait for the killed instance's window to
    go makes the restarted window appear reliably.
  - The scheduled weekly app-matrix run compares with
    `tests/apps/expected.json` too. The entries of the Epic Games
    Launcher and Thunderbird ESR are WARN now, as the weekly run of
    2026-12-20 showed.
- **Default.** Unchanged. Nothing new is on: the report and
  `--show-permissions` lines appear only for apps that set the options.
- **Security trade-offs.** None. The theming change removes a case where
  an ephemeral run looked at the real data directory.
- **What remains.** ONLYOFFICE still fails in the weekly run at a later
  step: its Qt connects only through xcb, and `wayland-preferred` gives it
  no X11 (fixed since in
  [#178](https://github.com/WitteShadovv/flatnix/pull/178): the X11
  detection follows the FHS runScript). Zoom exits before a window after two segfaults. ProtonUp-Qt
  now gets its Flathub ID but fails at launch with status 127: its
  `bin/protonup-qt` script cannot find `bin/.protonup-qt-wrapped`, which
  looks like a fault in how flatnix wraps the package (fixed since: the
  profile's `fhs.launcherInits` links the bubblewrap script to its
  launcher's init in the sandbox). PPSSPP and OrcaSlicer do better than
  recorded. A
  [targeted run](https://github.com/WitteShadovv/flatnix/actions/runs/50942323744)
  gives WARN to ONLYOFFICE, PPSSPP, ProtonUp-Qt and OrcaSlicer, and a
  [later one](https://github.com/WitteShadovv/flatnix/actions/runs/50991295256), with the broad grants of
  unconfirmed IDs withheld, gives ONLYOFFICE PASS. `expected.json`
  records those verdicts, and Zoom with notes, as does
  [app-matrix-results.md](app-matrix-results.md#the-failures).

### 6.18 Audio isolation

Status: option B below is built as the opt-in `apps.<name>.audio =
"playback-only"` ([configuration.md, "Audio: playback only"](configuration.md#audio-playback-only));
the others are not.

- **Problem.** An app with the PulseAudio socket can play, record from
  every source (microphones included), see other apps' streams and, by
  declaring itself a sound manager, control them
  ([trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).
  With the socket it also gets the sound cards' nodes (`/dev/snd`), as
  under Flatpak, through which it reaches a card past the sound server.
  Without an opt-in the only choice is the whole socket or none.
- **Threats.** An app that wants to (1) record the microphone, (2) record
  what other apps play (a call) through an output's monitor, (3) learn
  what other apps play from their stream properties, (4) mute, move, end
  or turn up other apps' streams and devices, or change the default
  devices, (5) load modules that record or forward sound (loopback, RTP,
  tunnels), (6) do any of this past the sound server through `/dev/snd`
  (capture devices, the mixer), or (7) reach the session's server another
  way: PipeWire's native socket, a grant of the runtime directory, a TCP
  listener.
- **What the stack offers.** Researched against PipeWire 1.6 and
  WirePlumber 0.5:
  - PipeWire keeps permissions per client and object (read, write,
    execute, metadata, link). The `access` module sets a client's access
    from the socket it connected to (`access.socket`), or in the older
    legacy mode from `/.flatpak-info` or the client's own
    `pipewire.client.access`. Anything but `unrestricted` waits for the
    session manager. WirePlumber 0.5 assigns permission managers from
    `access.rules`, matched on the client's properties; the managers'
    rules give permissions per object class.
  - `pipewire-pulse` makes one PipeWire connection per PulseAudio client
    and passes the client's properties to it. It identifies a Flatpak
    client by the peer's `/.flatpak-info` (`pipewire.client.access =
    "flatpak"`, the app ID, `media.category = Manager` with
    `devices=all`), which an app with user namespaces can hide or forge
    ([1.1](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)).
    Its `pulse.rules` apply per client, after the client's own
    properties, and also when the client changes them later; their
    quirks `block-record-stream`, `block-sink-volume` and
    `block-source-volume` are checked in the command handlers.
    `pulse.allow-module-loading` turns module loading off for a server.
  - PipeWire's security-context interface creates a listening socket
    whose clients carry properties the sandbox chose, as Flatpak and
    `pw-container` do for the native protocol, and as the Wayland
    security context does for the display. `pipewire-pulse` has no such
    interface: its clients are identified only by credentials and
    `/.flatpak-info`. The peer's credentials (uid, pid) and cgroup say
    nothing a sandboxed app cannot share with an unsandboxed process of
    the same user, so they do not identify the app either; the socket it
    was given does.
  - xdg-desktop-portal has a Camera portal that hands out a PipeWire
    remote restricted to cameras, after a dialog. It has no portal for
    the microphone or for playback, and WirePlumber's portal permission
    manager knows only the camera role. Flatpak itself has no grant finer
    than the whole PulseAudio socket.
- **Options.**
  - A. A filtering proxy for the PulseAudio native protocol per app,
    like xdg-dbus-proxy. Works with any server; costs a new parser of a
    large, versioned protocol for untrusted input (fuzzing, its own
    sandbox), a process and a hop per audio packet. Not built.
  - B. A separate `pipewire-pulse` per user whose every client is
    restricted, and whose socket replaces the session's for the apps on
    the playback-only level. The identity is the socket, which the app
    cannot change. Built: enforced by `pipewire-pulse` (quirks, no
    modules, no manager claim) and by WirePlumber (a permission manager
    that hides sources and capture streams and makes other objects
    read-only), with `/dev/snd` and PipeWire's socket withheld by the
    launcher and the profile builder. Needs PipeWire with WirePlumber and
    a NixOS module to run the server.
  - C. Rules in the session's own server keyed on the app ID that
    `pipewire-pulse` reads from `/.flatpak-info`. No second server, but
    the identification can be defeated by an app with user namespaces,
    and the rules would also apply to a real Flatpak install of the same
    app. Rejected in favour of B.
  - D. A per-app security context for PipeWire's native socket, for apps
    that need `pipewire-0`: the app's socket would carry a restricted
    access and its app ID. Not built; with B such apps keep the full
    socket or none.
  - E. Recording through a portal with a dialog, as the Camera portal
    does for cameras. Needs a new portal upstream and apps that use it.
    Not built.
- **What is enforceable.** With B: (1), (2), (5), (6), (7) for the
  PulseAudio socket, PipeWire's socket and file grants are refused; (4)
  is refused for devices and other apps' streams. (3) stays: other
  apps' playback streams remain visible, because the permission rules
  cannot tell the app's own stream from another's, and a hidden own
  stream cannot play. A TCP listener of the session's server stays
  reachable with the network. Asking before recording (E) is not possible
  without upstream changes.
- **Default.** Unchanged: the socket as the profile says, as under
  Flatpak. `"playback-only"` is opt-in per app; Flathub's profiles
  assume the full socket and recording apps would break.
- **Security trade-offs.** B adds a second `pipewire-pulse` per user,
  socket-activated, with a read-only view of the system and the home
  directory, a private `/tmp` and Unix sockets only; it parses untrusted
  input as the session's server does. A playback-only app's sound depends on it:
  without its socket the app gets no sound server, never the session's.
  Withholding `/dev/snd` breaks apps that use ALSA without a plugin.
  Entry 6.7 lists what B enforces and leaves open.
- **Decisions.** Taken: B first; other apps' playback streams stay
  visible; recording apps keep the full socket; only PipeWire with
  WirePlumber, on NixOS. Open: whether to build D for native PipeWire
  clients, and whether a global default level is wanted after a release
  cycle.
- **Tests.** `vm-sockets`, subtest "audio = playback-only: plays; no
  recording, no control, no /dev/snd" (playback from a restricted client;
  no recording from the virtual microphone or a monitor, also when the
  app claims to be an unrestricted sound manager or a Flatpak client; no
  volume, mute or end of a device or a host player's stream; no module
  loading; no change of the default output; no microphone listed; no `/dev/snd` under `devices=all`; no
  `pipewire-0`; an app with the full socket behaves as before). Launcher
  and profile builder unit tests; `eval-option-plumbing`.
- **Size.** B: M, built. A: L. D: M. E: upstream.

## Open questions

1. Should flatnix also apply the grants in Flatpak's user override
   directory by default (`flatpak-compat`)? Restrictions already apply. The suggestion is no.
2. Is a flatnix GUI for overrides wanted, or is the command line
   (`flatpak override` through the shim) enough?
3. Does `flatpak override` work for an app ID that is not installed? The
   path without the shim needs it.
