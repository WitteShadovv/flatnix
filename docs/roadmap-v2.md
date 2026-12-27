# Design: the `flatpak` shim, portals that write `flatpak run`, and runtime overrides

Some Flatpak features work by writing `flatpak run` command lines or by
reading Flatpak's own directories. This document describes how each one
works upstream and how flatnix provides it:

- section 0: the `flatpak` shim
- sections 1 and 2: the Background and DynamicLauncher portals, which
  depend on the shim
- section 3: Spawn
- section 4: `flatpak ps`, `kill` and `enter`
- section 5: per-user permission overrides
- section 6: design notes for further features

The normative descriptions are
[architecture.md §6.15](architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix)
for the shim and [spawn.md](spawn.md) for Spawn. Upstream references are to
flatpak at the commit pinned in architecture.md (`common/`, `portal/`,
`app/`) and to xdg-desktop-portal (`desktop-portal/`, `shared/`).
[`TODO.md`](../TODO.md) has the open work.
[`flatpak-comparison.md`](flatpak-comparison.md) compares the features with
Flatpak.

## Summary

| # | feature | state | missing |
|---|---|---|---|
| 0 | `flatpak` shim (`flatpak run <flatnix app ID>` dispatcher) | implemented, `security.flatnix.flatpakShim.enable`. On by default without Flatpak, opt-in next to it | |
| 1 | Background portal and autostart | works through the shim (`vm-background`) | |
| 2 | DynamicLauncher portal | works through the shim (`vm-background`) | `TryExec` |
| 3a | `flatpak-spawn --host` (session helper) | `flatpak-spawn` is on the sandbox `PATH`. The permission must be granted per app | a VM test with the permission |
| 3b | portal Spawn (sub-sandboxes, relaunches, zypak, Steam's pressure-vessel) | implemented ([spawn.md](spawn.md) §12, §13) | |
| 4 | `flatpak ps`, `kill`, `enter` | `ps` and `kill` tested with the real `flatpak` and natively in the shim | an `enter` test |
| 5 | per-user overrides (`flatpak override`, Flatseal) | opt-in with `security.flatnix.runtimeOverrides`, default `false` | `host.json` switch, the shim's `override` subcommand, the grants in Flatpak's own override files |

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
program name is the bare word `flatpak`. Whatever runs the entry looks it
up in the session's `PATH`. That is gnome-session,
systemd-xdg-autostart-generator or the shell's launcher. The portal does
not check that the app is installed.

The portal service `org.freedesktop.portal.Flatpak` (Spawn) is different.
It runs `$FLATPAK` if that is set, else the compiled-in
`FLATPAK_BINDIR/flatpak` (`portal/flatpak-portal.c:969-975`). flatnix uses
that variable to point it at another program (section 3b).

### Design

flatnix installs a program named `flatpak`, the shim, ahead of the real one
in `PATH`. The code is in `launcher/src/shim.rs`,
`launcher/src/bin/flatpak-shim.rs` and `modules/flatpak-shim.nix`.
`modules/app-index.nix` builds the index. For the user's side see
[Background apps, autostart and launchers](desktop-integration.md#background-apps-autostart-and-launchers).

1. **Dispatch.** `flatpak run [opts] APP[/arch/branch] args...`, where `APP`
   is the app ID of an installed flatnix app, becomes
   `exec flatnix-run --profile <P> -- [<command>] args...`.
2. **Pass-through.** `run` of any other app ID and every other subcommand
   (`install`, `override` and so on) go to the real `flatpak` with
   the argv unchanged. The real `flatpak` is `realFlatpak` in the shim's
   store configuration. If that is null, the shim searches `PATH`, then the
   usual system directories, for a `flatpak` that is not a flatnix shim. If
   there is none, it answers `list`, `ps` and `kill` itself (section 4) and
   exits with 127 for everything else. The shim also answers `info` for a
   flatnix app, unless a real Flatpak with the same ID is installed.
3. **Options.** Parsing follows `flatpak_builtin_run`. The first argument
   that does not start with `-` is the ref, and a separate `--command X`
   makes `X` the ref, as in Flatpak.
   - `--branch`, `--installation`, `--user` and `--system` are accepted and
     ignored.
   - `--arch` must match.
   - `--no-a11y-bus`, `--a11y-bus` and `--no-documents-portal` are accepted
     only when the profile already says the same.
   - Every other option that flatnix cannot honour for a flatnix app
     (`--sandbox`, `--devel`, `--filesystem=...`, fd options) makes the shim
     exit with status 125. Dropping `--sandbox` or `--nofilesystem=`
     silently would widen the sandbox.
4. **Profile index.** The shim maps an app ID to a profile through an index
   in the store that the modules generate, so it needs no Nix evaluation.
   NixOS writes `/etc/flatnix/apps.json`. `apps` comes from the system
   packages. `users.<name>` comes from `users.users.<name>.packages` and
   Home Manager's `home.packages`. Standalone Home Manager bakes a store
   index into its shim. The index and each profile it names must resolve
   into the store. An app ID that two packages provide is refused.

   The shim does not search `XDG_DATA_DIRS`, and it must never read
   `$XDG_DATA_HOME`. A sandbox with `xdg-data` access could plant a profile
   there that grants itself anything.
5. **Same app ID as a real Flatpak app.** If a real Flatpak installation
   has the ID too, `flatpak run <id>` starts the real Flatpak app, because
   its exported entries call that. flatnix's own entries call `flatnix-run`
   directly (architecture.md §6.15). There is no option to prefer one side.
6. **Next to a system Flatpak.** The shim is off by default there, and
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
  between two programs the user already trusts. The indexes named by the
  shim's own store configuration, and the profiles they name, must resolve
  into `/nix/store`.
- An app that can write `~/.config/autostart` or
  `~/.local/share/applications` can write any `Exec`, so it can run any
  host command. It needs `xdg-config/autostart` or `home` write access for
  that. This is the same as under Flatpak, and the shim adds nothing to it.
- For `--command=X`, `flatnix-run` applies its command acceptance rule
  ([profile-schema.md §2](profile-schema.md#command-acceptance-rule)). So
  `--command=` can only name something inside the closure. The shim passes
  `--` before the command, so an app argument can never become a
  `flatnix-run` option.
- The shim fails closed. A bad app ID, a missing or invalid profile or an
  unsupported option never leads to an unsandboxed start.
- The shim refuses `--file-forwarding`, which no portal writes.
- A process started from a desktop entry may only ask for that entry's app.
  The signals are GLib's `GIO_LAUNCHED_DESKTOP_FILE` (also inherited) or an
  `@autostart.service` unit. The requested app ID must then match the
  entry's `X-Flatpak` or `X-XDP-Autostart`. Without such a signal, a line of
  the portals' form runs only if the portals wrote it in an entry for the
  requested app (architecture.md §6.15).

## 1. Background portal and autostart

`RequestBackground(autostart, commandline, dbus-activatable)`
(`desktop-portal/background.c`) writes
`$XDG_CONFIG_HOME/autostart/<desktop-file-id>` (`enable_autostart_sync`,
background.c:779). `validate_autostart` (xdp-app-info-flatpak.c:327) sets
these keys:

- `Type`
- `Name`, from the `GDesktopAppInfo` found for the app ID
- `X-XDP-Autostart=<appId>`
- `Exec=flatpak run [--command=..] <appId>`
- `X-Flatpak=<appId>`
- `DBusActivatable=true` (optional)

The permission is a permission-store entry keyed by the app ID, plus a
dialog from the portal backend.

The background monitor (`background.c:360-640`) uses
`flatpak_instance_get_all()`, which reads `$XDG_RUNTIME_DIR/.flatpak/<id>/`
and `bwrapinfo.json`. `SetStatus` and the "apps running in the background"
notification work on the same files. So does the notification's kill button
(`flatpak_instance_get_child_pid()` at background.c:526).

flatnix creates those instance directories with numeric IDs, `.ref` locks,
`bwrapinfo.json` and `pid` (architecture.md §6.1). The portal finds the
app's desktop entry through the alias `<appId>.desktop` (architecture.md
§5.4). So the monitor, `SetStatus` and the kill button work unchanged. The
shim (section 0) runs the `flatpak run` line. The entry has the same
desktop ID as the package's own `etc/xdg/autostart` entry and shadows it by
file name, so the app does not start twice.

The portal validates the first element of the command line (no leading
space or hyphen, background.c:1034). As under Flatpak, the app can
autostart itself and nothing else.

`vm-background` covers `RequestBackground`. The portal writes the entry,
systemd-xdg-autostart-generator's unit and the login shell run it through
the shim, and the app runs sandboxed. The test also covers
`BackgroundApps`, `SetStatus`, the monitor's kill when the permission is
denied and `flatpak kill`.

## 2. Dynamic-launcher portal

`Install()` (`desktop-portal/dynamic-launcher.c`,
`validate_dynamic_launcher` in xdp-app-info-flatpak.c:360) stores the
desktop file in `$XDG_DATA_HOME/xdg-desktop-portal/applications/`, with a
symlink from `$XDG_DATA_HOME/applications/`. Icons go to
`xdg-desktop-portal/icons/`. The portal:

- rewrites `Exec` to
  `flatpak run [--command=<exec argv0>] '<appId>' <exec args...>`
- rejects `--file-forwarding` in the app's `Exec`
- adds `X-Flatpak=<appId>`
- removes `X-GNOME-Bugzilla-ExtraInfoScript`
- sets `TryExec` to `<installation>/exports/bin/<appId>` only if
  `app-path` or `original-app-path` of `.flatpak-info` contains
  `app/<appId>` and that file is executable (`get_tryexec_path`, line 278)

flatnix writes neither path key, so the portal writes no `TryExec`. Under
Flatpak, `TryExec` hides the entry once the app is uninstalled. Under
flatnix the entry stays in the menu after the app is removed, and starting
it fails. A fix would need an `original-app-path` shaped like
`<dir>/app/<appId>` with a `<dir>/exports/bin/<appId>` wrapper.

The app chooses the `--command` and arguments of future starts of itself,
as under Flatpak. With flatnix the app also controls a file that the host
later runs with `flatpak` from `PATH`. So the shim takes the profile only
from its index in the store (section 0), never from the desktop file.

In `vm-background`, `PrepareInstall` and `Install` write the launcher, and
the portal's `Launch` and `gio launch` start the app sandboxed.

## 3. `org.freedesktop.portal.Flatpak` Spawn and `flatpak-spawn`

Two different mechanisms share the name.

### 3a. `flatpak-spawn --host` (session helper)

`flatpak-spawn --host cmd` calls
`org.freedesktop.Flatpak.Development.HostCommand` on the session bus
(service `org.freedesktop.Flatpak`, process `flatpak-session-helper`,
`session-helper/flatpak-session-helper.c:205`). It needs two things:

- The sandbox may talk to that name
  (`--talk-name=org.freedesktop.Flatpak`).
- The host runs the helper, which `services.flatpak.enable` provides.

It does not depend on `/.flatpak-info` or on a Flatpak deploy.

This is a host escape by design, as in Flatpak. flatnix does not take
`--talk-name=org.freedesktop.Flatpak` from the Flathub database, even for
the IDEs Flathub grants it to. The report marks the app `CHECK` ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
You can grant it per app with `apps.<name>.permissions`.

`flatpak-xdg-utils` provides the `flatpak-spawn` program. Its `bin`
directory is part of every group's closure and `command.path`
(`closureRoots` and `extraPath` in `lib/wrapPackage.nix`). `vm-sandbox`
checks that an app without the permission cannot reach
`org.freedesktop.Flatpak`. No VM test covers an app with the permission.

### 3b. Portal `Spawn` (sub-sandboxes, zypak, Steam)

[spawn.md](spawn.md) describes flatnix's Spawn, with a summary in
architecture.md §9. It uses the upstream flatpak-portal with `FLATPAK`
pointing at a dedicated program, `flatnix-spawn`. Same-app relaunches
support `--usr-fd` and `--app-fd`, because Steam's pressure-vessel needs
them.

Spawn is on by default through flatnix's own portal unit. Next to a system
Flatpak it is off unless you choose (spawn.md §2.4). Routing the system
Flatpak's portal through `flatnix-spawn` is opt-in
(`spawn.interceptFlatpakPortal`, spawn.md D2a, §2.2).

The design relies on this upstream behaviour (`portal/flatpak-portal.c`,
handler near line 650). The service `org.freedesktop.portal.Flatpak` is
part of the flatpak package and started as `flatpak-portal.service`. It
receives `Spawn(cwd, argv, fds, envs, flags, options)` from the sandbox and
runs `$FLATPAK run [options] <app>/<arch>/<branch> ...`.

It reads this about the caller from `/.flatpak-info`, through the instance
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

It passes:

- `--clear-env`, `--sandbox`, `--devel`, `--cwd=` and `--command=`
- `--socket=`, `--device=`, `--share=`, `--session-bus`, `--a11y-bus` and
  `--a11y-own-name=`
- the caller's `extra-args` (environment) and `--env-fd`
- forwarded fds and `--bind-fd`/`--ro-bind-fd` (the `sandbox-expose*`
  options)
- `--app-fd`/`--usr-fd`/`--app-path=` (replace `/app` and `/usr`,
  `EMPTY_APP`)
- `--runtime=`, `--runtime-version=`, `--commit=` and `--runtime-commit=`
- `--parent-pid=`, `--parent-share-pids`, `--parent-expose-pids` and
  `--instance-id-fd=`

There are two kinds of request. Without `SANDBOX`, the portal relaunches
the same app with the same permissions in a new instance
(`flatpak-spawn cmd`). With `SANDBOX`, it starts a sub-sandbox whose
permissions come only from the call. zypak uses sub-sandboxes for
Chromium's renderers, and Steam's pressure-vessel uses them for nested
containers.

Security notes:

- A relaunch gives the caller a second instance with its own permissions.
  The portal chooses the argv.
- The fd options are the dangerous part. `--bind-fd` and `--app-fd` accept
  directory fds from the caller. Flatpak validates them in the portal
  (`flatpak-portal.c:1330-1390`).
  [spawn.md §5.7](spawn.md#57-file-descriptors-and-exposes) describes how
  `flatnix-spawn` handles them.
- If a real Flatpak's portal serves the call without `flatnix-spawn`, Spawn
  for a flatnix app runs the real `flatpak run --runtime=... app/arch/branch`.
  That fails with "not installed" and does not escalate.

## 4. `flatpak ps`, `kill`, `enter`

All three read the host's instance directory and `bwrapinfo.json`, never a
deploy:

- `ps` and `kill` use `flatpak_instance_get_all()`. It scans
  `$XDG_RUNTIME_DIR/.flatpak/<digits>`, requires `.ref` and treats an
  instance as alive if `kill(pid, 0)` works
  (`common/flatpak-instance.c:1202`, 1221). `kill` signals the child pid
  from `bwrapinfo.json` (`get_child_pid`).
- `enter` (`app/flatpak-builtins-enter.c`) finds the pid by instance ID or
  app ID, then calls `setns()` for the namespaces and
  `chroot(/proc/<pid>/root)`. For the user namespace it uses
  `/proc/<pid>/root/run/.userns`, which flatnix creates
  (`--ro-bind-try /proc/self/ns/user /run/.userns` in
  `launcher/src/run/mod.rs`). It needs root (`sudo flatpak enter`) and
  takes the environment from `/proc/<pid>/environ`.

With a real `flatpak` installed, all three work on flatnix instances.
Without one, the shim answers `ps` and `kill` itself, for flatnix instances
only. Its `kill` checks the sandbox's `/proc/<pid>/root/.flatpak-info`
first. It does not implement `enter`. Use `nsenter` as root with the
sandbox's child pid instead.

`vm-background-flatpak` tests `ps` and `kill` through the shim and the real
`flatpak`, and `vm-background` tests the shim's own. The VM helper
`hold_and_inspect` (`tests/vm/helpers.py`) checks that `flatpak ps` lists a
flatnix instance with its app ID. No test covers `enter`.

## 5. Per-user permission overrides (`flatpak override`, Flatseal)

### How Flatpak does it

From the Flatpak source:

- **Files.** `<installation>/overrides/global` and
  `<installation>/overrides/<appId>`. For the user installation that is
  `$XDG_DATA_HOME/flatpak/overrides/`. `FLATPAK_USER_DIR` replaces the base
  (`common/flatpak-dir.c:2743`). For the system installation it is
  `/var/lib/flatpak/overrides/` (`flatpak_dir_load_override`,
  flatpak-dir.c:3700).
- **Format.** A key file with the same groups as the app's `metadata`:
  `[Context]` (`shared`, `sockets`, `devices`, `features`, `filesystems`,
  `persistent`), `[Session Bus Policy]`, `[System Bus Policy]`,
  `[Environment]`, `[USB Devices]`, `[Policy <subsystem>]`.
  `flatpak_context_load_metadata()` loads it. `!x` negates.
- **Merge order** at every `flatpak run` (`flatpak_deploy_get_overrides`,
  flatpak-dir.c:1917, and `flatpak-run.c:2829`, 3377-3390): app metadata,
  system global, system app, user global, user app, command-line options.
  System overrides are loaded only for system-installed apps, user
  overrides always. A parse error aborts the launch.
- **Writers.** `flatpak override [--user|--system] [APP] --filesystem=...`
  (`flatpak_save_override_keyfile`, flatpak-dir.c:3780) only writes the
  file. The library function does not require the app to be installed. We
  have not checked whether the command-line tool does.
- **Protection.** `flatpak_context_get_exports_full` puts a tmpfs on the
  user Flatpak directory ("Hide the flatpak dir by default",
  flatpak-context.c:4125). So an app with `filesystem=home` cannot rewrite
  its own overrides.

Flatseal edits these files through GKeyFile, with
`--filesystem=xdg-data/flatpak/overrides:create` and read-only access to
the `app/` trees. It finds apps by listing those trees, so it cannot list
flatnix apps, which have no deploy. Its "All Applications" entry edits
`~/.local/share/flatpak/overrides/global`. This was not checked against
Flatseal's source.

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
profile's permissions and before anything else runs. Everything after it
sees the final context. The order is the same as in Flatpak: base, global,
app, user. The files use Flatpak's key-file format, so Flatpak's
documentation and any key-file editor work. As in Flatpak, a section
`[Accessibility Bus Policy]` in these files is ignored. To give an app a name
on that bus, set `--a11y-own-name=` in `apps.<name>.permissions`.

- **Trust and fail-closed rules.** An override file must be a regular file
  of at most 64 KiB. Symlinks are refused (`O_NOFOLLOW` after `lstat`). It
  must be owned by the user or root and not be group- or world-writable. The
  directory must be owned by the user or root and not writable by group or
  others. Each file is checked again after it is opened (no symbolic link,
  no FIFO). The app ID is validated before it is used in a path. Any error
  aborts the launch, because a restriction like `!network` must never be
  ignored silently.
- **The sandbox must not reach the directory.** Without protection, an app
  with `filesystems=home` could write `global` or its own overrides. It
  could then grant itself, or every flatnix app, more on the next start.
  Flatpak masks its own directory with a tmpfs when it grants `home`.
  flatnix does the same for `$XDG_DATA_HOME/flatpak`
  (`export_filesystems`), for `~/.local/share/flatpak` when that differs
  and for `~/.local/share/flatnix/overrides`. It creates the last one with
  mode 0700 at every launch. The tmpfs is added wherever an export would
  make the directory visible. This also happens while `runtimeOverrides` is
  off, so a file planted then cannot apply later.
- **The directory does not follow the environment.** It is below the home
  directory of the user database, whatever the launch's `$HOME` or
  `$XDG_DATA_HOME` say. A terminal whose shell sets `$XDG_DATA_HOME` still
  masks the directory that the next launch reads.
- **Grants of the directory are refused.** A grant of the directory or of
  anything inside it is refused with a warning, because the more specific
  export would undo the tmpfs. This covers
  `xdg-data/flatnix/overrides...`, `~/...` and absolute paths, also through
  symlinks. The check runs before a `:create` grant creates anything. A
  grant of a parent (`xdg-data/flatnix`) is allowed and still gets the
  tmpfs.
- **Mirrors of xdg-* subpath grants.** Flatpak binds an `xdg-data/<sub>`
  grant (likewise config and cache) a second time at the app's own
  `~/.var/app/<id>/data/<sub>`, which is the sandbox's `$XDG_DATA_HOME`.
  That second bind follows the same rules. A source in this directory or
  Flatpak's user directory is refused. For a parent (`xdg-data/flatnix`) a
  tmpfs covers the directory at the mirrored path too.
- **Parents are pinned.** A tmpfs covers only the directory it is mounted
  on, and a parent of a mount point can be renamed. An app with read-write
  `home` or `xdg-data` could rename `~/.local/share/flatnix` or `~/.local`.
  It could then create a new `overrides` directory on the host and plant a
  file that the next launch reads. So every parent that the sandbox can
  write is bound over itself before the mask. A mount point cannot be
  renamed or removed (`EBUSY`), and the sandbox cannot unmount it.
  - The same applies to `~/.var/app`, `~/.var/cli` and Flatpak's user
    directory (`$XDG_DATA_HOME/flatpak`), which holds the portal permission
    store and Flatpak's override files. The launcher creates these three
    when one is missing and the sandbox could create it.
  - A read-write `extraBinds` or cli `binds` entry of a parent gets the
    same binds and masks at its destination, for the override directory and
    for Flatpak's user directory.
  - An app sees Flatpak's user directory only if a grant or bind names it or
    something in it ([6.12](security-tradeoffs/06-host-exposure.md#612-flatpaks-directory-is-hidden-below-broader-grants)).
  - A cli project root at, in or above the override directory or Flatpak's
    user directory is refused, because the root is bound read-write after
    the masks.
  - An app with read-write `home` can no longer rename or remove
    `~/.local`, `~/.local/share`, `~/.local/share/flatnix` or `~/.var`.
- **`host-root`.** `filesystems=host-root` (and `host`, which implies it)
  binds the host's `/` at `/run/host/root`. These directories are masked
  there too. Where that bind is writable their parents are pinned the same
  way.
- **Limit of the mask.** These cases are not covered:
  - A component of `~/.local/share/flatnix/overrides` that is a symbolic
    link, for an app with read-write access to the whole home. The app can
    replace the link with a real directory, and the launcher would then read
    that. The launcher prints a warning. Any other read-write grant that holds
    the link becomes read-only, and such a bind is refused.
  - Programs outside flatnix. A real Flatpak app with `home` or `xdg-data`
    access and any unsandboxed program can write the directory. Both can
    already run code on the host through `~/.bashrc` or
    `~/.local/share/systemd/user`. A flatnix app with read-write `home` can
    do that too, so the risk in
    [4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)
    stays.
  - A Flatpak user directory below a `$XDG_DATA_HOME` that only other
    programs have. The one in `~/.local/share`, the one below the launch's
    `$XDG_DATA_HOME` and the one that `$FLATPAK_USER_DIR` names are all masked.
- **`.flatpak-info`** records the context with the overrides, because it is
  written from the merged context. `[Instance] extra-args` is not used for
  it, as in Flatpak.
- **What a runtime merge cannot change.** Some things are decided at build
  time: the profile's `options`, the closure and the filtering of
  `[Environment]` values that point into `/app`. A new
  `--filesystem=/nix/store/...` is refused by invariant I5 as always.
  `[Environment]` values from override files are not filtered. They are set
  inside the sandbox as written, as with `flatpak override --env=`.

`security.flatnix.runtimeOverrides` (profile `options.runtimeOverrides`)
switches both the admin and the user layer. It defaults to `false` until
more VM tests cover it. Turning it on means the same trust as
`flatpak override --user`. A separate switch for managed machines
(`allowUserOverrides`, written to `/etc/flatnix/host.json`) does not exist
yet.

### Interoperating with Flatpak tooling

Restrictions in Flatpak's own override files already apply to the flatnix app
with the same app ID
([4.6](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed)).
Their grants never do. Applying the grants and writing overrides through the
shim are not implemented.

`flatpak override --user org.gnome.TextEditor --nofilesystem=home` writes
`~/.local/share/flatpak/overrides/<appId>`. There are two ways to honour
it:

1. The shim intercepts `override` (and `--show`, `--reset`) for flatnix app
   IDs. It writes the flatnix file with the launcher's existing
   `parse_finish_args` and `Context::save_metadata`.
2. A module option
   `security.flatnix.userOverrides = "flatnix" | "flatpak-compat" | "off"`.
   `flatpak-compat` also reads `~/.local/share/flatpak/overrides`, below
   the flatnix layer. The default would be `flatnix`. The global Flatpak
   file often holds rules for real Flatpak apps, such as
   `--nosocket=x11` or `--filesystem=xdg-download`. Importing them silently
   would change every Nix app.

Flatseal does not fit without `flatpak-compat`, and even then only for the
app IDs it already knows. A fake deploy
(`app/<id>/current/active/metadata`) would make it list flatnix apps. But
the real `flatpak` would then see "installed" refs without a commit and
fail in `flatpak list`, `update` and `repair`. A flatnix GUI or a
`flatnix-override` CLI with `--show` is cleaner.

The modules could also generate an admin global layer from a
`security.flatnix.overrides` option.

### Implementation

The code is in `launcher/src/overrides.rs`, with unit tests.
`apply_overrides` in `launcher/src/run/mod.rs` calls it for a launch and
for `--show-permissions`, only when the profile has
`options.runtimeOverrides = true`. It merges `global` then `<appId>` from
`/etc/flatnix/overrides` and then from `~/.local/share/flatnix/overrides`.
Missing files are fine. Invalid ones abort the launch.

VM tests:

- `vm-basic` checks that a planted user `global` file has no effect by
  default.
- `vm-strict` (option on) checks that user `global` and `<appId>` files
  apply and that a group-writable file aborts the launch. An app with
  `home` and an explicit `xdg-data/flatnix/overrides:create` grant sees an
  empty directory and cannot rename it. Its writes do not reach the host.

Not implemented are the `host.json` switch, the shim's `override`
subcommand and applying the grants in Flatpak's own override files.

## 6. Further ideas (batch 2)

This section has the design notes for features beyond Flatpak. Many of them
are built now. Those subsections say what exists, why it was done that way
and what is left. The others are proposals.

None of them changes a default. Each is opt-in, only adds information to
the report or is a separate command. The established defaults stay: Spawn
on with `spawn.defaultAccess = "none"`, `interceptFlatpakPortal` opt-in,
DynamicLauncher blocked, `x11 = "wayland-preferred"` and
`allowUserNamespaces` opt-in.

Sizes are as in [`TODO.md`](../TODO.md): S is days, M is one to two weeks,
L is more.

No idea here relies on knowledge of single programs. Where a feature needs
data, it is a curated table in `lib/data/` validated by a test. Otherwise it
comes from generic signals of the package and its toolkit or engine.

### 6.1 Narrowing Flathub's broad grants (`strictness = "narrowed"`)

**Status: built, opt-in, with grant rules only**
([security-tradeoffs.md 4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed),
[Narrowing by rule](configuration.md#narrowing-by-rule-strictness--narrowed)).

About a quarter of the apps in the Flathub database have a broad filesystem
grant ([4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants)).
That is `home`, `host`, `host-os`, `host-root`, or the whole `xdg-config`,
`xdg-data` or `~/.local`. Most apps use it only to open files the user
picks. Without this option you narrow each app by hand with
`apps.<name>.permissions`.

- `security.flatnix.strictness` and `apps.<name>.strictness` take
  `"flathub"` (the default) and `"narrowed"`.
- `lib/data/narrowing.json` narrows `home`, `host` and `host-root` to
  `xdg-documents` and `xdg-download` in the grant's own mode, plus the
  FileChooser portal. It lists `host-os` and the `xdg-config`, `xdg-data`
  and `~/.local` family as kept, each with its reason. The table is keyed
  by grant and has no per-app exceptions.
- A grant is narrowed only when the app can use the FileChooser portal. The
  signal is the portal's interface name in the app's programs or the
  libraries and plugins they load (`ExecScanner.file_chooser_portal`). This
  is the search the X11 policy uses. For this signal it also follows the
  GObject introspection typelibs a wrapper puts on `GI_TYPELIB_PATH`, so
  Python and JavaScript GTK apps show it.
- User and acknowledged grants are never narrowed. A replacement never
  lowers a grant the entry already has. `broadGrantsCheck` treats a
  narrowed grant as resolved.
- The report says `NOTE: narrowed: <grant> -> <replacement>, FileChooser
  portal` or `NOTE: not narrowed: <grant> (<reason>)`.

Narrowing only removes access, so it cannot widen a sandbox. It can break
apps that scan directories on their own. Examples are photo and music
libraries, IDEs that open folders by path and recent-file lists that store
host paths. The document portal can export folders, but an app has to ask
for them.

Tests: the `Narrowing` and `FileChooserPortalDetection` unit tests,
`lib-tests` `narrowing` (with GNOME Text Editor) and `eval-narrowing` (the
default leaves every spec unchanged). The app matrix runs with the rules
through `scripts/app-matrix --strictness narrowed` (`appMatrixNarrowed`).
CI does not run that mode.

What remains:

- A full matrix run under `"narrowed"` compared with the default run. It
  decides whether the rules stay and whether `host-os` and the `xdg-config`
  family get rules.
- A VM test in which a narrowed app opens a file through the FileChooser
  portal. It depends on the portal end-to-end tests in `TODO.md`.
- The decision whether `"narrowed"` becomes a default later.

### 6.2 Learning and audit mode (`FLATNIX_AUDIT=1`)

**Status: a first version for D-Bus is built**
([troubleshooting.md](troubleshooting.md#audit-mode), trade-offs section 9).

`FLATNIX_AUDIT=1 <app>` passes `--log` to the session bus proxy, which
writes into a pipe that the launcher reads while the sandbox runs
(`launcher/src/run/audit.rs`). At exit the launcher prints the
`--talk-name` and `--own-name` lines that would have allowed what the proxy
refused, as a snippet for `apps.<name>.permissions`. It grants nothing and
writes no file.

- Host-escape names, portal names and portal backends are named with the
  reason and never offered as a line. Otherwise an app could ask for them
  on purpose to get the user to widen its sandbox.
- Calls refused by a visible name's call rules are listed without a line.
- The output says that it covers only what the run did.
- Lines and entries are bounded, names are validated, and the parser has a
  fuzz target (`audit_log`).

Tests: `run::audit` unit tests, two launcher CLI tests and `vm-audit`. The
CLI tests check that the app's bwrap arguments are unchanged and only the
session proxy gains `--log`. In `vm-audit` the printed lines, applied to a
second app, let the same run pass.

What remains:

- **System and accessibility buses.** The proxy writes one log for every
  bus without naming the bus. This needs one proxy per bus in audit mode or
  a bus tag in xdg-dbus-proxy's log.
- **Files**, see below. Size L.
- **Network.** Record whether the app opened any internet socket and to
  which addresses. This could use the same supervisor (`connect`, `sendto`)
  or the DNS log of a private network namespace (6.4). An app that never
  used the network gets `--unshare=network` suggested.
- **Narrowing suggestions** for broad grants, such as "`home` used only
  under `~/Documents`".
- **A command and a record.** `flatnix audit <app>` with a mode-0600 record
  under `$XDG_STATE_HOME/flatnix/audit/<appId>/`, because it holds the file
  paths and host names the app touched.

Design of the file recorder: a path the sandbox does not grant is not
mounted, so the app sees `ENOENT` and no permission error. Two kernel
mechanisms do not fit:

- Landlock's audit log (Linux 6.15, ABI 7) records only denials of Landlock
  rules. flatnix uses those for its IPC scopes and not for files. The
  records go to the kernel audit log, which an ordinary user often cannot
  read.
- fanotify on the host sees only files that exist in the sandbox, and its
  useful mark types need privileges.

So the recorder would be a seccomp user-notification supervisor in the
launcher. A stacked filter sends `openat`, `openat2`, `statx`,
`newfstatat`, `access`, `faccessat2`, `execve` and `readlink` to it. The
supervisor reads the path, records it and lets the call continue unchanged
(`SECCOMP_USER_NOTIF_FLAG_CONTINUE`). It decides nothing, so the known race
of reading paths from another process's memory does not matter. It reports
a path only when it names an existing host location that is not granted, or
falls inside a broad grant.

- bwrap loads filters with `--seccomp` and `--add-seccomp-fd`, which do not
  set `SECCOMP_FILTER_FLAG_NEW_LISTENER`. So a small helper inside the
  sandbox has to install the filter just before it executes the app. It
  passes the listener to the supervisor over a socket. The alternative is a
  new bwrap option.
- A recorded path is relative to the calling process's directory file
  descriptor or working directory, in the sandbox's mount namespace. The
  supervisor resolves it through `/proc/<pid>` and maps it back to a host
  path through the sandbox's binds.
- The supervisor parses data the app controls. It must bound its sizes and
  the log's total size, and the parser needs a fuzz target. It slows every
  path lookup.
- An app can open `~/.ssh` or `~/.gnupg` on purpose to have the snippet
  grant them. A grant that the report marks `CHECK` must be named with its
  trade-off and never offered as a line, as for host-escape names.

Open decisions: whether the supervisor lives in the launcher or a separate
helper, and whether a narrowing suggestion may also be written as a runtime
override file when `runtimeOverrides` is on.

### 6.3 Desktop notifications for blocked actions

**Status: built for D-Bus names, off by default**
([configuration.md](configuration.md#notifications-for-refused-d-bus-names),
`launcher/src/run/notify.rs`, trade-offs section 9). The options are
`security.flatnix.notifyBlocked` and `apps.<name>.notifyBlocked` (profile
`options.notifyBlocked`).

The session bus proxy runs with `--log` into a pipe the launcher polls
while it supervises the sandbox. The notification shows the whole
`apps."<appId>".permissions` line that grants what was refused.

- A refused `RequestName`, or another bus method with a name argument,
  gives `--own-name` or `--talk-name`. A call hidden from a name the app
  cannot see gives `--talk-name`. A call the call filter denied on a
  visible name gives nothing, because no single grant allows it.
- Host-escape names, portal names withheld by `dynamicLauncher` and
  `spawn`, and requests to own any portal name get an explanation without a
  line. The app chooses what it tries, so a line would let it talk the user
  into widening its sandbox.
- The notification has no action button and never writes anything.
- Names are checked as D-Bus bus names, escaped and shortened.
- There is one notification per name and kind, at most five per launch and
  at most one every five seconds.
- One wake of the supervisor reads a bounded amount of the log, so a chatty
  app cannot delay its signals. The proxy keeps SIGPIPE ignored and the
  pipe is non-blocking. A slow or dead launcher costs log lines and never
  the app's bus.
- While `FLATNIX_LOG_DBUS` is set the log goes to stdout and nothing is
  sent, because the log does not name the bus of a line.

Tests: `run::notify` unit tests, a proxy-start test of the log pipe and
`vm-dbus-names` with a notification daemon stub.

What remains:

- Spawn calls refused under `spawn = "none"`, with
  `apps.<name>.spawn = "all"` as the grant to add.
- Launches refused by policy, such as `landlock = "require"`, or
  `x11 = "deny"` with the network and no Landlock. The launcher exits
  before any app runs, so this needs its own opt-in path.
- The system and accessibility buses, which need a proxy log per bus.
- A limit per session instead of per launch.
- Offering a runtime override (only with `runtimeOverrides` on).
- A curated table of host-service names such as
  `org.freedesktop.Notifications` and `org.freedesktop.secrets`. Their
  `--own-name` line should be replaced by an explanation, as for the portal
  names. This is documented as a residual risk for now.
- A fuzz target for the log parser.

### 6.4 Per-app network control

**Status: first version built** (`apps.<name>.network`,
[configuration.md, "Network control"](configuration.md#network-control),
[security-tradeoffs.md 6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)).

Without it, an app has the host's network or none, as under Flatpak. With
the network it reaches services on the host's loopback, the LAN and every
abstract Unix socket of the host. Only Landlock's scope on Linux 6.12 and
later closes the last one
([1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
Abstract sockets belong to the network namespace, so a private one closes
them on older kernels too.

- `network = "no-loopback"` gives an app with the network a private
  namespace that `pasta` connects. By default `pasta` maps its gateway
  address to the host's loopback and forwards ports. So the launcher always
  passes `--map-host-loopback none` and `-t none -u none -T none -U none`,
  and a unit test checks this. DNS to two link-local and unique-local
  addresses is forwarded to the host's first resolver, also on the host's
  loopback.
- `network = "no-lan"` also refuses private, shared-address, link-local,
  unique-local and multicast destinations.
- Both modes refuse the host's own addresses known at launch. pasta would
  deliver those over the host's loopback, past its inbound firewall.
- Policy-routing rules and an nf_tables output chain refuse these
  addresses. A helper in the namespace's owning user namespace writes both
  over netlink before the app starts, without an extra tool. The rules give
  an ordinary socket `EACCES`. The chain is the barrier, because the rules
  don't hold an IPv4 socket that names its interface. Where only the chain
  applies, a UDP send gets `EPERM` and a TCP connect times out.
- bwrap waits on `--block-fd` until pasta and the rules are in place. A
  failure, or a launcher that dies during the set-up, kills the sandbox
  before the app runs.
- Spawn sub-sandboxes of such an app get no network, because they cannot
  join its namespace. Relaunches get their own namespace.
- Landlock is decided as for an app without the host network, so the
  abstract-socket scope applies.
- LAN discovery (mDNS, printers, casting) does not work in a private
  namespace. Each instance runs a `pasta` process, which costs memory and
  some throughput.
- The TCP X display warning is not given. The app cannot reach a TCP X
  server on all addresses through the host's addresses known at launch. It
  can through ones added later.

Tests: unit tests (pasta's arguments, the rule messages, the rules in a
real namespace, the option in the profile and the builder),
`eval-option-plumbing` and `vm-network`. The VM test uses two VMs. It
checks that the host's loopback listener and abstract socket are refused
and that the LAN is reachable or gives `EACCES`. It also checks an
internet-like address, DNS through a loopback resolver, that there is no
inbound port and that no pasta is left after the app.

What remains (size L):

- `"none"` as a value. Today that is `--unshare=network` in `permissions`.
- Name allowlists, `allow = [ "example.org:443" ]`. A resolver in the
  launcher answers only the listed names and adds their addresses to an
  nftables set in the namespace, which drops everything else. The rules are
  written while the launcher holds `CAP_NET_ADMIN` in the namespace. The
  app never has it. Several names share addresses on content delivery
  networks, so an allowed name can open more of the internet than it says.
- `dnsLog = true`, which records the names the app looked up. The log is
  personal data, so it is off by default.
- `forward = [ 8080 ]`, ports forwarded from the host's loopback for login
  callbacks to `127.0.0.1`. OAuth flows that redirect to the app's loopback
  port need it.
- `lan = "only"`, which allows only private, link-local and unique-local
  destinations.
- Routing one app through a SOCKS proxy, Tor or WireGuard with a userspace
  tunnel. This would come as a documented recipe first.
- The same base for the CLI sandboxes' `network = "isolated"`
  ([cli-sandbox.md §10](cli-sandbox.md#10-not-implemented)).

### 6.5 Sandboxing imperative runs (`flatnix run`)

**Status: built, behind `security.flatnix.imperativeRun.enable`** (default
`false`,
[configuration.md](configuration.md#running-a-package-imperatively),
[trade-off 5.7](security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation)).

`nix run`, `nix shell` and `nix profile install` bypass flatnix
([5.5](security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)),
so trying an app means running it unsandboxed. The command is
`flatnix run [--app-id ID] [--print-wrapper] <installable> [-- args]`.

- The modules install `/etc/flatnix/wrap.nix`, or
  `$XDG_DATA_HOME/flatnix/wrap.nix` in standalone Home Manager. It applies
  `lib/imperative-run.nix` to the configuration's store paths (including
  the sandbox's tools) and global settings. The command's configuration
  names its store path.
- The command evaluates the flake output in pure mode, as `nix run` does,
  and applies the file to it. Values are JSON data in a fixed expression.
  Without `--impure` the flake's code reads no environment variables and no
  file by its absolute path. nixpkgs overlays in the home directory do not
  reach the builder. A flake input can still name the user's files, as with
  `nix run`.
- It builds the wrapper of `lib.wrapImperative` and runs the program only
  if the wrapper sandboxes it.
- Runs get the strict profile and the app ID `org.flatnix.run.<pname>`.
  There is no Flathub match, alias or own ID from the package and no `apps`
  entry. Every program of the package is wrapped. A flake from an arbitrary source could otherwise claim a Flathub
  app's ID and get its broad grants. `home`, for example, lets an app write
  shell start-up files, which gives code execution on the host. The
  host-escape filter of 4.3 does not cover that. `--app-id` uses the
  Flathub entry's permissions.

Evaluating a flake runs its Nix code, and flatnix does not sandbox
evaluation. A run leaves no trace in the permissions manifest, so
`flatnix-permissions-diff` does not see it.

There is no shell integration. The configuration guide shows an optional
alias and how it is bypassed. `command nix run`, scripts and
non-interactive shells do not use it.

Tests: `vm-flatnix-run`, `eval-imperative-run`, `ImperativeRun` in
`lib/tests/test_mkprofile.py` and `launcher/tests/flatnix_run_cli.rs`.

What remains:

- `nix shell` and `nix-shell -p`, flake `apps` outputs, raw store paths and
  Nix files as installables
- `apps.<name>` entries for a run named with `--app-id`
- a GC root for the wrapper
- the `wrap` helper of `TODO.md`, which is a separate item
- `programs.flatnix.shellShim`, if the alias proves too weak. It would
  define `nix run`, `nix shell` and `nix-shell -p` wrappers for interactive
  shells. They route a package with GUI signals through `flatnix run` and
  leave everything else alone.

### 6.6 dconf binds and `migrate-path`

**Status: built, behind `dconf.enable`** (off,
[trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path)).

Without it, apps that use GLib's keyfile settings backend in the sandbox do
not see the system's dconf defaults and locks. An app with a
`migrate-path`, such as GNOME Calculator, does not take over its settings
from the host. `[X-DConf]` is still written to `/.flatpak-info`.

It is a port of Flatpak's `flatpak_run_add_dconf_args`. The launcher reads
the dconf profile and its databases with its own GVDB and GVariant readers
(`launcher/src/dconf.rs`, `gvdb.rs`, `gvariant.rs`).

- It binds the defaults and locks of the app's path and its `paths` at
  `/etc/glib-2.0/settings/`. As in Flatpak they do not come from the
  `migrate-path`.
- On the first start, when the app has no keyfile yet, it writes the user's
  values under `migrate-path` to the app's keyfile in `~/.var/app/<appId>`.
  Only a `migrate-path` that corresponds to the app ID is accepted, as in
  Flatpak.
- One thing differs from Flatpak. The user's value of a single key in
  `paths` is copied only below that checked `migrate-path`.
- The reader takes values in normal form only, counts each printed value
  against its output cap and stops at a fixed number of operations.

The launcher reads the user's whole dconf database, which holds settings of
every program. A hostile database or profile can still delay the launch and
use a lot of memory for a moment. Trade-off 4.17 lists what the limits do
not bound.

Tests: unit tests against a database `dconf compile` wrote, the fuzz
targets `gvdb` and `gvariant_glib` (the latter against GLib) and
`vm-dconf`.

What remains: whether to turn it on by default, as Flatpak does, and Spawn
sub-sandboxes (`flatpak-spawn --sandbox`), which do not get the files yet.

### 6.7 Steam and other FHS apps out of the box

**Status: partly built.** Steam needs two settings that widen its sandbox,
`spawn = "all"` and `x11 = "flatpak"`
([7.2](security-tradeoffs/07-fhs-mode-and-steam.md#72-steam)). Other FHS
game launchers are built-in excludes until each has a VM test. Under the
default `wayland-preferred` policy an FHS app loses X11 whenever the build
cannot prove that it is an X11-only client. For FHS apps that is often
impossible, because much of what they run is downloaded at run time.

There is no per-app preset, because the settings must follow from generic
signals. The defaults stay as they are.

- **X11 rule (built).** `fhs.x11 = "declared"`, off by default
  ([2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11)).
  Under `wayland-preferred` an FHS-mode app then keeps the X11 it declares.
  Non-FHS apps, per-app `x11` and a global `deny` are unchanged. It is a
  separate option because a new default would widen every FHS app, including
  those that are not games. X11 gives an app the input and windows of every
  X11 client. With the network it also turns Landlock's abstract-socket
  scope off
  ([2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)).
- **Notice for a refused Spawn call (not built).** It would name
  `spawn = "all"` at the first start. Under the default `spawn = "none"`
  the D-Bus proxy refuses the call before flatnix sees it. So it needs the
  proxy log of 6.2 and the notifications of 6.3. Until then an evaluation
  warning about multi-arch FHS environments with Spawn access `none` names
  the missing setting. Spawn stays `none` by default, because `"all"` lets
  the app relaunch itself with a `/usr` it chose
  ([3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)).
- **VM tests for the excluded launchers (not built).** Each launcher that
  gets a test of its offline start in FHS mode can leave `excludes.json`.
  Size M per launcher.

Tests of the X11 rule: `lib/tests/test_mkprofile.py`, `lib-tests`
(`fhs-x11-*`), `eval-option-plumbing` and `vm-x11-policy`. In the VM test an
FHS app keeps X11 on a Wayland session. One with
`apps.<name>.x11 = "wayland-preferred"` and a non-FHS app of the same shape
do not.

### 6.8 CVE report per app closure

**Status: built** ([cves.md](cves.md)). The option is
`security.flatnix.cves.enable` (off), with `cves.package`.

`flatnix cves [--json] [--mirror URL] [appId...]` runs vulnix (`--closure`)
once per package over the app's own outputs and groups the findings per
app. It prints them next to the broad filesystem grants, the network and
all devices, with a `NOTE` for an app that has both. The feed is downloaded
and matched locally, because an online query would leak the installed
software. The report only says that the command exists (a `CVEs:` line and
`report.json` `cves`).

Matching by name and version gives false positives when nixpkgs patches a
package without a version change. It misses vulnerabilities in vendored
code. The output says so.

vulnix's cache is a database of Python pickles, so no sandbox may write it.
The command keeps it in `$XDG_RUNTIME_DIR/.flatnix/vulnix`, which no
sandbox can reach whatever it was granted. It refuses a cache directory
that is a link or not the user's own with mode 0700. The cost is tmpfs
memory and a new download in each login session (trade-offs section 9). A
plain-http mirror gets a warning.

Tests: unit tests (`cves::tests`), the command with a fake vulnix
(`launcher/tests/cves_cli.rs`) and the flake check `cves-command`. The
check runs the real vulnix offline against a fixture feed served on the
loopback and fixture derivations in the build's own store database.

What remains:

- Scans fail for apps whose derivations are not in the local store, such as
  on a system deployed from another machine. A mode that maps outputs to
  derivations at build time would cover that.
- vulnix's whitelist files are not passed through yet.
- There is no choice of a cache directory outside the runtime directory
  that sandboxes still cannot reach, for machines with little memory.

### 6.9 Provenance in the report

**Status: built**
([security-tradeoffs 4.13](security-tradeoffs/04-identity-permissions-and-data.md#413-source-provenance-is-the-package-maintainers-claim)).
A binary app with a broad grant runs code nobody in nixpkgs built, with
wide access, and the report now shows that.

- Every app's report line has `provenance=source`, `binary` or `unknown`,
  from the package's `meta.sourceProvenance`. A binary app that keeps a
  broad Flathub grant or a `host`/`host-root` grant from any layer gets
  `NOTE: binary app (<types>) with broad grants: ...`.
- `report.json` has `provenance` and `sourceProvenance` per group. The
  profile (`match.sourceProvenance`) and the permissions manifest record
  the values only when the package sets them.
- Only the four `lib.sourceTypes` names are kept. The package controls the
  value, so any other counts as `unknown` and is never shown as text.
- `flatnix-permissions-diff` shows a recorded change as an other change,
  never a widening. It ignores the field when the baseline lacks it and
  shows `-> (unset)` when a package drops it.

`sourceProvenance` is set by package maintainers and not verified. A
missing value does not mean "from source".

What remains:

- Flathub's `verified` and FLOSS flags in the same column
- the provenance of apps from another member package of an aggregate, which
  show `unknown`
- CLI sandboxes (`wrapCli`), which do not record it yet
- an opt-in build check for binary apps with broad grants, if wanted

### 6.10 Per-app seccomp from observed syscalls

- **Problem.** Every app gets Flatpak's denylist filter with its features.
  A program that uses a few dozen syscalls can still make every other
  syscall the filter allows. That exposes more of the kernel than it needs.
- **Design.** A recording run, part of the audit mode of 6.2, logs the
  syscalls the app made through the same user-notification supervisor. The
  result is a list per architecture that you commit next to the
  configuration and set as
  `apps.<name>.seccomp.allow = ./app-syscalls.json`. The builder generates
  a stacked allowlist filter from it. It runs together with the Flatpak
  filter, as the stacked io_uring filter does today
  ([seccomp/README.md](../seccomp/README.md)). Stacked filters can only
  narrow.

  Syscalls outside the list fail with `ENOSYS`, so that libraries fall back
  as they do on an older kernel, and are logged. The syscalls an app uses
  to sandbox itself (`seccomp`, `prctl`, `landlock_*`, `unshare`) are
  always allowed, whatever the recording says. The recorder does not use
  `SECCOMP_RET_LOG`, because its records go to the kernel audit log or
  `dmesg`, which an ordinary user often cannot read.
- **Default.** Off.
- **Security trade-offs.** A recording misses code paths the run did not
  take. A library update can switch to a newer syscall (`clone3`, `statx`,
  `faccessat2`). So allowlisted apps break after updates in ways that are
  hard to trace. `ENOSYS` makes most fallbacks work but can turn a failure
  into a quiet behaviour change. An app with its own seccomp-bpf or
  Landlock sandbox, as browser engines have, could run without it if those
  calls got `ENOSYS`. The list of always-allowed calls prevents that and
  has to stay complete as kernels add such calls.
- **Decisions.** `ENOSYS` or `EPERM` for unlisted syscalls. Whether
  argument filtering is in scope, or only syscall numbers.
- **Tests.** Generator unit tests and a golden file for a fixed list. A VM
  test in which an app runs under its recorded list and an unlisted syscall
  returns `ENOSYS`. A check that the default filter set is byte for byte
  unchanged.
- **Size.** M.

### 6.11 Permissions viewer that writes Nix

**Status: the command line is built**
([configuration.md](configuration.md#where-a-permission-comes-from),
[security-tradeoffs.md 4.15](security-tradeoffs/04-identity-permissions-and-data.md#415-the-permissions-viewer-prints-nix-it-changes-nothing)).
Flatseal cannot list flatnix apps, and its grants are ignored
([Interoperating with Flatpak tooling](#interoperating-with-flatpak-tooling)).

- `flatnix permissions <appId>` lists an app's effective permissions as
  finish-args, each with the layer it comes from. The layers are the Flathub
  entry or the strict or empty base, curated overrides, generated layers
  such as the X11 policy and `apps.<name>` entries. An override file read at
  launch is one too. It also lists the grants an override file takes away at
  launch.
- `--nix` prints the `apps.<name>.permissions` list with the current
  entries. The finish-arg that revokes each other grant is commented out.
- It only prints and changes nothing.
- The sources come from `match.layerGrants`. The builder writes it only
  with `security.flatnix.permissionOrigins = true` (off by default).
  Without it, only apps with a single layer have a known source.

What remains:

- An interactive terminal UI over every app of the indexes (size M), and a
  GUI (size L). Toggling a permission would print the Nix line, for example
  `apps.gimp.permissions = [ "--nofilesystem=home" ];`.
- Writing runtime override files. This would be a way to widen sandboxes
  without a rebuild. It would have to refuse host-escape grants itself,
  because the override loader applies them
  ([4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)),
  and run outside every sandbox.
- Sources for CLI sandboxes, whose builder does not record layers yet.
- A VM test that applies a printed snippet, rebuilds and compares
  `--show-permissions` before and after. The unit test `snippet_applies`
  checks this on the merged context.

### 6.12 Permission diffs in dotfiles CI and team baselines

**Status: partly built**
([updates.md 2.4](updates.md#24-in-pull-requests-to-your-configuration-github-action-optional),
[4.16](security-tradeoffs/04-identity-permissions-and-data.md#416-permission-diffs-in-pull-requests-a-report-not-a-gate)).
`flatnix-permissions-diff` and the baseline
([updates.md §2](updates.md#2-permission-changes-between-generations)) work
on one machine. The GitHub actions show a permission change in a pull
request.

- `.github/actions/permissions-diff` builds the permissions manifest for
  the base and the head and posts the difference as a job summary. It has
  `fail-on-widen` and `upload-report`. For team baselines it takes a
  `baseline` file, read at the base commit.
- `.github/actions/permissions-diff-comment` is for a separate
  `workflow_run` job that comments on the pull request. It validates the
  untrusted report and checks its pull request and commit before it posts.

The actions live in this repository, so you pin one commit for flatnix and
the action.

Building a configuration from a pull request runs that pull request's Nix
code in CI. The action must run on the `pull_request` event with a
read-only token and no secrets, never on `pull_request_target`. The comment
job has a write token. It must treat the artifact as untrusted data, never
check out or run the pull request's content, and escape what it posts.
Building the manifest takes as long as building the configuration without a
binary cache.

Tests: unit tests of the action's scripts with a stub `nix` and `gh`, and a
workflow that runs the action on a two-commit fixture repository.

What remains:

- A `flatnix-permissions-diff --policy` mode and its policy file, with
  grants that are never allowed or only with an acknowledgement.
- A workflow that builds two real NixOS test configurations through the
  action. The fixture's "configuration" is a manifest file. The
  `permission-changes` check covers building real manifests.

### 6.13 aarch64 VM tests

- **Problem.** CI builds aarch64 but runs no VM tests on it, because
  GitHub's arm64 runners have no `/dev/kvm`. Cloud servers such as
  Hetzner's arm64 ones are virtual machines without nested KVM. So a runner
  with arm64 KVM means self-hosted arm64 hardware.
- **Design.** There are three options, and they can be combined:
  - A small group (`vm-basic`, `vm-strict`, `vm-fhs-env`) under QEMU's
    software emulation on the arm64 runner, with longer timeouts. It is
    many times slower than KVM, so it can only be a scheduled smoke test.
  - The existing groups, as soon as GitHub's arm64 runners offer
    `/dev/kvm`. The CI step already fails instead of skipping without it.
  - A self-hosted runner on arm64 hardware with KVM.

  The byte comparison of the aarch64 seccomp filters with Flatpak's needs
  no VM and already runs on the arm64 runner (`seccomp-flatpak-parity`).
- **Security.** A self-hosted runner that ran code from fork pull requests
  would give strangers a machine. It would be ephemeral and run only for
  pushes to `development` and `main`.
- **Decision.** Whether to run and pay for such hardware. The full VM tests
  need it. The QEMU smoke test does not.
- **Size.** M.

### 6.14 Tests for paths without one

**Status: built as two VM tests**
([`tests/vm/README.md`](../tests/vm/README.md)). Both run in existing CI
groups (`spawn-cli` and `display`).

- `vm-host-services` covers cups (a spool queue on a missing device), pcsc
  (vsmartcard's virtual reader), `per-app-dev-shm` and the USB portal (a
  QEMU `usb-serial` device). It also tests the USB portal's device
  acquisition (`AcquireDevices`) with a stand-in backend for the consent
  step.
- `vm-xorg` runs an Xorg session under lightdm. It checks X11 apps, the
  Xauthority filter and the abstract socket with and without Landlock.

Two things the tests showed:

- The portal decides what it enumerates from the `--usb`/`--nousb` lists
  alone. `--device=usb` only binds `/dev/bus/usb`. The test checks the two
  separately.
- The next launch after the last instance removes the per-app `/dev/shm`,
  as in Flatpak. It is not removed when that instance exits.

What remains: a desktop's own consent dialog, real printers and card
readers, and remote X11 displays. See
[Not covered](../tests/vm/README.md#not-covered).

### 6.15 Fuzzing the remaining parsers

**Status: built** ([`launcher/fuzz/README.md`](../launcher/fuzz/README.md)).
The first targets covered the key file, override, metadata, finish-args,
profile, shim, shell-quoting, D-Bus and Spawn request parsers. These were
added for other parsers that read files, the environment or data from the
sandbox:

- The targets `x11`, `x11_tcp`, `pulse_server`, `qt_plugin`, `qt_conf` and
  `permdiff`. The features of 6.2 and 6.6 brought `audit_log`, `gvdb` and
  `gvariant_glib`.
- Property tests on seeded random mutations for mkprofile's ELF and
  metainfo readers and the MIME rewriter (`PackageReaderProperties` in
  `lib/tests/test_mkprofile.py`). They use the standard library, so they
  need no new dependency and run with the other unit tests.
- A short run of every target in each pull request that changes the
  launcher. It takes 8 seconds each, from the seeds and the corpus the
  weekly run caches. It is not a required check.

`db/gvariant.py` has mutation tests against GLib (`db/tests/test_units.py`).
The targets found four bugs, each fixed with a regression test.

### 6.16 An outside security audit

No one outside the project has reviewed the launcher, the builder and the
module guards (listed in `TODO.md`).

[security-audit-scope.md](security-audit-scope.md) has what an auditor
needs. It covers the threat model, the scope, the entry points of untrusted
input and the known weaknesses. It also says how to build and run the tests,
what they and the fuzzing cover, and how findings and the report are
handled.

What remains:

- the choice of the release to audit
- funding, for example a grant from a programme that funds free-software
  security
- the choice of auditor
- whether the report is published in full
- the audit itself

Size L, most of it outside the project.

### 6.17 Follow-ups of the first batch

Small gaps left by ephemeral runs, resource limits, `flatnix doctor`, the
`vm-electron` restart subtest and the app matrix's expected verdicts. Built:

- Host theming in an ephemeral run mounts the host's toolkit configuration
  over the run's own `config` directory. It no longer resolves the real
  `~/.var/app/<appId>/config` on the host (`run_refusals_cli`
  `ephemeral_host_theming_ignores_the_real_data_directory`).
- The build report has a `NOTE` line for `apps.<name>.ephemeral` and
  `apps.<name>.limits`. `flatnix-run --show-permissions` ends with
  `# Ephemeral:` and `# Resource limits:` comments, so the output stays a
  keyfile. They appear only for apps that set the options.
- `flatnix doctor` reads the report's `spawn.yielded` (the read-only option
  `security.flatnix.spawn.yielded`, set by the NixOS module) instead of
  matching the text of the Spawn line.
- `vm-electron` fails when the window of the app restarted after SIGKILL
  never appears. It waits for the killed instance's window to go first,
  which makes the restarted window appear reliably.
- The scheduled weekly app-matrix run also compares with
  `tests/apps/expected.json`.

[app-matrix-results.md](app-matrix-results.md#the-failures) has the
verdicts of the app matrix and the open failures.

### 6.18 Audio isolation

**Status: option B below is built** as the opt-in
`apps.<name>.audio = "playback-only"`
([configuration.md, "Audio: playback only"](configuration.md#audio-playback-only)).
The other options are not.

**Problem.** An app with the PulseAudio socket can play and can record from
every source, microphones included. It can see other apps' streams and, by
declaring itself a sound manager, control them
([trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).
With the socket it also gets the sound cards' nodes (`/dev/snd`), as under
Flatpak. Through those it reaches a card past the sound server. Without the
opt-in the only choice is the whole socket or none.

**Threats.** An app that wants to:

1. record the microphone
2. record what other apps play (a call) through an output's monitor
3. learn what other apps play from their stream properties
4. mute, move, end or turn up other apps' streams and devices, or change
   the default devices
5. load modules that record or forward sound (loopback, RTP, tunnels)
6. do any of this past the sound server through `/dev/snd` (capture
   devices, the mixer)
7. reach the session's server another way: PipeWire's native socket, a
   grant of the runtime directory or a TCP listener

**What PipeWire offers.** This is for PipeWire 1.6 and WirePlumber 0.5:

- PipeWire keeps permissions per client and object (read, write, execute,
  metadata, link). The `access` module sets a client's access from the
  socket it connected to (`access.socket`). In the older legacy mode it
  uses `/.flatpak-info` or the client's own `pipewire.client.access`.
  Anything but `unrestricted` waits for the session manager. WirePlumber
  0.5 assigns permission managers from `access.rules`, matched on the
  client's properties. The managers' rules give permissions per object
  class.
- `pipewire-pulse` makes one PipeWire connection per PulseAudio client and
  passes the client's properties to it. It identifies a Flatpak client by
  the peer's `/.flatpak-info` (`pipewire.client.access = "flatpak"`, the
  app ID, `media.category = Manager` with `devices=all`). An app with user
  namespaces can hide or forge that
  ([1.1](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)).
- The `pulse.rules` of `pipewire-pulse` apply per client, after the
  client's own properties and also when the client changes them later. The
  command handlers check their quirks `block-record-stream`,
  `block-sink-volume` and `block-source-volume`.
  `pulse.allow-module-loading` turns module loading off for a server.
- PipeWire's security-context interface creates a listening socket whose
  clients carry properties the sandbox chose. Flatpak and `pw-container`
  use it for the native protocol. `pipewire-pulse` has no such interface.
  The peer's credentials (uid, pid) and cgroup do not identify the app
  either, because an unsandboxed process of the same user can share them.
  The socket it was given does.
- xdg-desktop-portal has a Camera portal that hands out a PipeWire remote
  restricted to cameras, after a dialog. It has no portal for the
  microphone or for playback. WirePlumber's portal permission manager knows
  only the camera role. Flatpak itself has no grant finer than the whole
  PulseAudio socket.

**Options.**

- **A. A filtering proxy** for the PulseAudio native protocol per app, like
  xdg-dbus-proxy. It works with any server. It needs a new parser of a
  large, versioned protocol for untrusted input, with fuzzing and its own
  sandbox. It also costs a process and a hop per audio packet. Not built.
  Size L.
- **B. A separate `pipewire-pulse` per user** whose every client is
  restricted. Its socket replaces the session's for the apps on the
  playback-only level. The identity is the socket, which the app cannot
  change. `pipewire-pulse` enforces it with quirks, no modules and no
  manager claim. WirePlumber enforces it with a permission manager that
  hides sources and capture streams and makes other objects read-only. The
  launcher and the profile builder withhold `/dev/snd` and PipeWire's
  socket. It needs PipeWire with WirePlumber and a NixOS module to run the
  server. Built.
- **C. Rules in the session's own server** keyed on the app ID that
  `pipewire-pulse` reads from `/.flatpak-info`. It needs no second server.
  But an app with user namespaces can defeat the identification, and the
  rules would also apply to a real Flatpak install of the same app.
  Rejected in favour of B.
- **D. A per-app security context** for PipeWire's native socket, for apps
  that need `pipewire-0`. The app's socket would carry a restricted access
  and its app ID. Not built, so such apps keep the full socket or none.
  Size M.
- **E. Recording through a portal** with a dialog, as the Camera portal
  does for cameras. It needs a new portal upstream and apps that use it.
  Not built.

**What B enforces.**

- 1, 2, 5 and 6 are refused.
- 7 is refused for the PulseAudio socket, PipeWire's socket and file
  grants. A TCP listener of the session's server stays reachable with the
  network.
- 4 is refused for devices and other apps' streams.
- 3 stays possible. The permission rules cannot tell the app's own stream
  from another's, and a hidden own stream cannot play. So other apps'
  playback streams remain visible.

**Default.** The socket as the profile says, as under Flatpak.
`"playback-only"` is opt-in per app, because Flathub's profiles assume the
full socket and recording apps would break.

**Security trade-offs.** B adds a second, socket-activated `pipewire-pulse`
per user. It has a read-only view of the system and the home directory, a
private `/tmp` and Unix sockets only. It parses untrusted input as the
session's server does. A playback-only app depends on it for sound. Without
its socket the app gets no sound server and never the session's.
Withholding `/dev/snd` breaks apps that use ALSA without a plugin. Entry
6.7 lists what B enforces and leaves open.

**Open decisions.** Whether to build D for native PipeWire clients, and
whether a global default level is wanted after a release cycle.

**Tests.** `vm-sockets`, subtest "audio = playback-only: plays; no
recording, no control, no /dev/snd". A restricted client can play. It
cannot:

- record from the virtual microphone or a monitor, also when the app claims
  to be an unrestricted sound manager or a Flatpak client
- change the volume of, mute or end a device or a host player's stream
- load modules or change the default output
- see a microphone in the list, `/dev/snd` under `devices=all` or
  `pipewire-0`

An app with the full socket behaves as before. There are also launcher and
profile builder unit tests and `eval-option-plumbing`.

## Open questions

1. Should flatnix also apply the grants in Flatpak's user override directory by
   default (`flatpak-compat`)? Restrictions there already apply. The suggestion
   is no.
2. Is a flatnix GUI for overrides wanted, or is the command line
   (`flatpak override` through the shim) enough?
3. Does `flatpak override` work for an app ID that is not installed? The
   path without the shim needs it.
