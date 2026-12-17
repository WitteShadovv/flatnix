# flatnix v2 roadmap: portals that generate `flatpak run`

Status: feasibility study, 2026-12-13; updated 2026-12-14. **Sections 0, 1,
2 and the native `ps`/`kill` of section 4 are implemented** (the `flatpak`
shim, `security.flatnix.flatpakShim.enable`, docs/architecture.md §6.15,
tests `vm-background` and `vm-background-flatpak`); the design text below is
kept, with the decisions noted where they differ. Runtime overrides
(section 5) are a prototype behind `security.flatnix.runtimeOverrides`,
default `false`. Upstream references are to the sources studied for this
study: flatpak @ the architecture.md pin (`common/`, `portal/`,
`app/`) and xdg-desktop-portal (`desktop-portal/`, `shared/`). Statements
marked **[unverified]** come from memory or inference and need a check before
anybody builds on them.

The full list of gaps compared with Flatpak, with priorities, is in
[`TODO.md`](../TODO.md); the comparison behind it is in
[`flatpak-comparison.md`](flatpak-comparison.md).

## Summary

| # | feature | v1 | what is missing | effort | recommendation |
|---|---|---|---|---|---|
| 0 | `flatpak` shim (`flatpak run <flatnix id>` dispatcher) | **done** | | | on by default without Flatpak, opt-in next to it |
| 1 | Background portal / autostart | **done** (through 0) | | | VM-tested with the generator and the background monitor |
| 2 | Dynamic-launcher portal | **done** (through 0) | no `TryExec` | | |
| 3a | `flatpak-spawn --host` (session helper) | probably works, untested | a test, `flatpak-spawn` in the closure | S | document, add a VM test |
| 3b | portal `Spawn` (same-app instance and `--sandbox` sub-sandbox; zypak, Steam pressure-vessel) | `--sandbox` sub-sandboxes, relaunches (`usr-fd`/`app-fd`) and Steam implemented (spawn.md §12, §13); zypak pending | portal service wired to the shim, launcher sub-sandbox mode, fd passing, more `.flatpak-info` keys | L (2-4 weeks) | defer; do only if Electron/Steam demand justifies it |
| 4 | `flatpak ps/kill/enter` | `ps`, `kill` tested (real and shim-native) | `enter` test | S | |
| 5 | per-user overrides (`flatpak override`, Flatseal) | build-time only | launcher reads override files | S (prototype exists) | do; keep flatnix's own directory, optional flatpak compatibility |

Order: 0, 5, 1+2 (they come for free with 0), 4 tests, 3a test, then decide on 3b.

---------------------------------------------------------------------------
## 0. The `flatpak run` shim

### Contract (what the portals emit)

xdg-desktop-portal never runs `flatpak`; it writes command lines that other
programs run later. The only function that builds them is
`rewrite_commandline()` in `shared/xdp-app-info-flatpak.c:233`:

```
flatpak run [--command=<argv0>] <appId> [argv1...]        # Background, quote_escape=FALSE
flatpak run [--command=<argv0>] '<appId>' [argv1...]      # DynamicLauncher, quote_escape=TRUE
```

plus, for DynamicLauncher, `TryExec=` and `X-Flatpak=<appId>` keys. The
program name is the bare word `flatpak`, so it is resolved through the
session's `PATH` by whatever runs the entry (gnome-session,
systemd-xdg-autostart-generator, the shell's launcher). The portal does not
check that the app is really installed.

The portal service `org.freedesktop.portal.Flatpak` (Spawn) instead runs
`$FLATPAK` if set, else the compiled-in `FLATPAK_BINDIR/flatpak`
(`portal/flatpak-portal.c:969-975`). The `FLATPAK` environment variable is an
existing hook for pointing it at a different binary (section 3b).

### Design

A binary named `flatpak` placed **before** the real one in `PATH`:

1. `flatpak run [opts] APP[/arch/branch] args...` where `APP` has a flatnix
   profile: `exec flatnix-run --profile <P> -- [<command>] args...`
   (`--file-forwarding` is refused: see Security).
2. `run` for a non-flatnix id, and every other subcommand
   (`install`, `list`, `override`, ...): `exec` the real flatpak
   (`FLATNIX_REAL_FLATPAK`, baked in by the module; else the next `flatpak`
   in `PATH`).
3. Options flatnix cannot honour for a flatnix app (`--sandbox`, `--devel`,
   `--filesystem=...`, `--no-a11y-bus`, fd options) exit 125 with a message.
   Silently dropping `--sandbox` or `--nofilesystem=` would widen the
   sandbox, so there is no "ignore unknown options" mode. For non-flatnix ids
   the argv is passed through untouched.
4. **Profile index.** The shim must map `appId` to a profile without a
   Nix evaluation. The wrapper already writes
   `<pkg>/share/flatnix/<appId>.profile.json`. If `/share/flatnix` is added to
   `environment.pathsToLink` (and to the HM profile), the files appear under
   `/run/current-system/sw/share/flatnix/` and
   `/etc/profiles/per-user/$USER/share/flatnix/`, and the shim searches the
   caller's `XDG_DATA_DIRS`. **`$XDG_DATA_HOME` must not be searched**: a
   sandbox with `xdg-data` access could plant a profile that grants itself
   anything. Alternative: the module writes `/etc/flatnix/apps.json`
   (`appId -> profile path`); this is also easier for aliases and for a
   conflict report.
5. **Name collision with a real Flatpak install** of the same id: pick one
   policy and expose it as a module option (suggested
   `security.flatnix.shim.prefer = "flatnix" | "flatpak"`, default `flatnix`
   because the user chose to install the Nix package). Today
   (architecture.md section 7) Background autostart starts the real
   Flatpak app in that case.
6. NixOS wiring: `services.flatpak.package` (when enabled) is replaced by a
   `symlinkJoin` of the real package where `bin/flatpak` is the shim with
   `FLATNIX_REAL_FLATPAK` set. If flatpak is not enabled the shim is
   installed alone (then `ps`/`kill`/`override` fall back to native
   implementations, sections 4 and 5, or fail with a clear message).

### Implementation (2026-12-14)

`launcher/src/shim.rs`, `launcher/src/bin/flatpak-shim.rs`,
`modules/flatpak-shim.nix` (the index: `modules/app-index.nix`); the binding
description is docs/architecture.md §6.15 and README "Background apps,
autostart and launchers". Decisions that differ from the design above:

* **Profile index:** a generated, store-backed index, not `XDG_DATA_DIRS`.
  NixOS writes `/etc/flatnix/apps.json` (`apps` from the system packages,
  `users.<name>` from `users.users.<name>.packages` and Home Manager's
  `home.packages`); standalone Home Manager bakes a store index into its
  shim. The index and each profile must resolve into the store; an app id
  two packages provide is refused (open question 2).
* **Option parsing** follows `flatpak_builtin_run`: the first argument not
  starting with `-` is the ref (a separate `--command X` makes `X` the
  ref, as in Flatpak). `--branch`/`--installation`/`--user`/`--system` are
  accepted and ignored (documented), `--arch` must match, `--no-a11y-bus`,
  `--a11y-bus`, `--no-documents-portal` only when the profile agrees.
* **Collision with a real Flatpak (item 5):** there is no `prefer` option.
  With the shim on, the app id of an installed flatnix app is the flatnix
  app, unless a real Flatpak installation also has that id: then
  `flatpak run <id>` is the real one's (its exported entries call it;
  flatnix's own entries call flatnix-run; architecture.md §6.15). The
  owner decision is that the shim is
  **opt-in** next to a system Flatpak (`flatpakShim.enable = true`), with
  a warning while no choice is made (open question 1).
* **NixOS wiring:** the shim package carries `meta.priority = -10` in
  `environment.systemPackages` instead of a `symlinkJoin` over
  `services.flatpak.package`; Flatpak's own units and exports keep their
  absolute `flatpak` path.
* **Native `ps`/`kill`** without a real flatpak (open question 7): yes,
  flatnix instances only; `kill` checks `/proc/<pid>/root/.flatpak-info`.

### Security

* The shim is host-side and runs with the caller's rights; it only chooses
  between two programs the user already trusts. The trust root is the
  store: the indexes named by the shim's own (store) configuration, and the
  profiles they name, must resolve into `/nix/store`.
* An app that can write `~/.config/autostart` or `~/.local/share/applications`
  (Flatpak's rules apply here as well: needs `xdg-config/autostart` or `home`)
  gets the same thing as in Flatpak: its own appid with its own permissions,
  `flatpak run` of **another** appid, or arbitrary host commands (it can write
  any `Exec`). So the shim adds no new capability; it must simply not take
  more than the profile gives.
* `--command=X`: flatnix-run applies its command acceptance rule (profile-schema
  section 2), so `--command=` can only name something inside the closure. The
  shim passes `--` before the command so an app argument can never become a
  flatnix-run option.
* Fail closed: a bad id, a missing profile for an id the user asked to prefer,
  or an unsupported option never falls through to an unsandboxed start.
* Defence in depth for portal-written lines: the shim refuses
  `--file-forwarding` (no portal writes it) and requires the app id to match the
  `X-Flatpak`/`X-XDP-Autostart` of the entry it was started from (GLib's
  `GIO_LAUNCHED_DESKTOP_FILE`, also inherited, an `@autostart.service`
  unit), for every invocation; architecture.md §6.15.

---------------------------------------------------------------------------
## 1. Background portal / autostart

**Contract** (`desktop-portal/background.c`): `RequestBackground(autostart,
commandline, dbus-activatable)` writes
`$XDG_CONFIG_HOME/autostart/<desktop-file-id>` (`enable_autostart_sync`,
background.c:779) with `Type`, `Name` (from the `GDesktopAppInfo` found for the
app id), `X-XDP-Autostart=<appId>`, `Exec=flatpak run [--command=..] <appId>`,
`X-Flatpak=<appId>`, optionally `DBusActivatable=true`
(`validate_autostart`, xdp-app-info-flatpak.c:327). Permissions are a
permission-store entry keyed by the app id plus a dialog from the portal
backend. The *background monitor* (`background.c:360-640`) uses
`flatpak_instance_get_all()`, i.e. it reads `$XDG_RUNTIME_DIR/.flatpak/<id>/`
and `bwrapinfo.json`; `SetStatus` and the "apps running in the background"
notification (with the **kill** button, `flatpak_instance_get_child_pid()` at
background.c:526) work on those same files.

**What already works.** flatnix creates exactly those instance directories
(architecture.md section 6.1: numeric ids, `.ref` locks, `bwrapinfo.json`,
`pid`), and the portal finds the app's desktop entry through the alias
`<appId>.desktop` (section 5.4). So the monitor, status and kill parts need no
change.

**What is missing.** Only the `flatpak run` Exec, so the shim (section 0)
completes it. The entry shadows the package's own `etc/xdg/autostart` entry
only by file name; the desktop id is the same, so there is no double start.

**Security.** The portal validates the commandline first element (no leading
space or hyphen, background.c:1034). The result is the same as in Flatpak: the
app can autostart itself, nothing else.

**Status: done** (`vm-background`: `RequestBackground` writes the entry,
systemd-xdg-autostart-generator's unit and the login shell run it through
the shim, the app runs sandboxed; `BackgroundApps`/`SetStatus`, the
monitor's kill without permission, `flatpak kill`).

---------------------------------------------------------------------------
## 2. Dynamic-launcher portal

**Contract** (`desktop-portal/dynamic-launcher.c`, `validate_dynamic_launcher`
xdp-app-info-flatpak.c:360): `Install()` stores the desktop file in
`$XDG_DATA_HOME/xdg-desktop-portal/applications/` with a symlink from
`$XDG_DATA_HOME/applications/`, icons in `xdg-desktop-portal/icons/`. The Exec is rewritten to
`flatpak run [--command=<exec argv0>] '<appId>' <exec args...>`; `--file-forwarding`
in the app's Exec is rejected; `X-Flatpak=<appId>` is added;
`X-GNOME-Bugzilla-ExtraInfoScript` is removed; `TryExec` is set to
`<installation>/exports/bin/<appId>` **only if** `app-path` or
`original-app-path` of `.flatpak-info` contains `app/<appId>` and the file is
executable (`get_tryexec_path`, line 278). flatnix writes neither key, so no
`TryExec` is emitted, which is harmless (the entry is shown even if the app
were uninstalled; Flatpak's TryExec is what hides it).

**What is missing:** the shim. Optional: write a TryExec equivalent by
setting `original-app-path` to something shaped `<dir>/app/<appId>` with a
`<dir>/exports/bin/<appId>` wrapper; not worth it. Instead the shim can
refuse to start a profile that no longer exists, and the launcher is already
"hidden" when the entry's Exec fails (exit 127).

**Security.** The app chooses the `--command` and arguments of future starts of
**itself**. Flatpak has the same property. One additional caveat for flatnix:
the app controls a file that is later executed by the host with
`flatpak` from `PATH`; the shim must therefore resolve the app id strictly from
the trusted profile dirs (section 0), never from the desktop file.

**Status: done** (`vm-background`: `PrepareInstall`/`Install` write the
launcher, the portal's `Launch` and `gio launch` start the app sandboxed).

---------------------------------------------------------------------------
## 3. `org.freedesktop.portal.Flatpak` Spawn and `flatpak-spawn`

Two different mechanisms share the name.

### 3a. `flatpak-spawn --host` (session helper)

`flatpak-spawn --host cmd` calls `org.freedesktop.Flatpak.Development.HostCommand`
on the session bus (service `org.freedesktop.Flatpak`, process
`flatpak-session-helper`, `session-helper/flatpak-session-helper.c:205`). It
needs the sandbox to be allowed to talk to that name (`--talk-name=org.freedesktop.Flatpak`,
which Flathub grants to IDEs and some others, so it is in the DB) and the host
to run the helper (provided by `services.flatpak.enable`; vm-sandbox already
runs it and asserts that an app without the permission cannot reach it).
There is no dependency on `/.flatpak-info` content or on a Flatpak deploy.
It therefore should work today for apps whose DB entry has the talk-name. Gaps:
the `flatpak-spawn` binary is not in the wrapper closure (the closure holds
`flatpak-xdg-utils` only); an app that calls it by name would fail. Fix: a
`nix-overrides` entry that adds a small package with `flatpak-spawn` (or
`pkgs.flatpak`'s `bin/flatpak-spawn` alone; **[unverified]** that the binary
does not need other store paths at run time).

This is an intentional host escape (as in Flatpak). Keep the DB-derived
permission and show it in `flatnixReport`.

**Effort S** (package + VM test with the session helper). **Do.**

### 3b. Portal `Spawn` (sub-sandboxes, zypak, Steam)

**Decided (2026-12-13):** implement it. The binding design is
[`docs/spawn.md`](spawn.md) (summary in architecture.md §9). It follows
option 1 below (upstream flatpak-portal with `FLATPAK` pointing at flatnix)
but with a dedicated binary, `flatnix-spawn`, instead of the shim, and with
`--usr-fd`/`--app-fd` supported for same-app relaunches (pressure-vessel
needs them). The study below is kept for its source references.
**Decided (2026-12-14):** Spawn is on by default through flatnix's own
portal unit; routing the system Flatpak's portal through `flatnix-spawn` is
an opt-in (`spawn.interceptFlatpakPortal`, spawn.md D2a, §2.2).
**Status:** sandbox-mode sub-sandboxes (P1, spawn.md §12), relaunches,
FHS mode and Steam (P3, spawn.md §13) are implemented; zypak is next.

**Contract** (`portal/flatpak-portal.c`, handler near line 650): the service
`org.freedesktop.portal.Flatpak` (from the flatpak package, started as
`flatpak-portal.service`) receives `Spawn(cwd, argv, fds, envs, flags, options)`
from the sandbox and runs
`$FLATPAK run [options] <app>/<arch>/<branch> ...`.

What it reads about the caller, from `/.flatpak-info` via the instance id:
`[Application] name`, `runtime` (must parse as `runtime/<id>/<arch>/<branch>`
because `--runtime=`/`--runtime-version=` are generated from it), `[Instance]`
`instance-id`, `instance-path`, `branch`, `arch`, `extra-args`, `app-commit`,
`runtime-commit`, `devel`, `session-bus-proxy`, `a11y-bus-proxy`,
`[Context]` `shared/sockets/devices`, and the host-side instance's
`run-environ` (used as the environment of the spawned `flatpak run`, line 930).

What it passes: `--clear-env`, `--sandbox`, `--socket=` `--device=` `--share=`
`--session-bus` `--a11y-bus` `--a11y-own-name=`, the caller's `extra-args`
(env), `--env-fd`, forwarded fds, `--bind-fd`/`--ro-bind-fd` (the
`sandbox-expose*` options), `--app-fd`/`--usr-fd`/`--app-path=` (replace /app
and /usr, `EMPTY_APP`), `--runtime=`, `--runtime-version=`, `--commit=`,
`--runtime-commit=`, `--parent-pid=`, `--parent-share-pids`,
`--parent-expose-pids`, `--instance-id-fd=`, `--devel`, `--cwd=`, `--command=`.

Two flavours: without `SANDBOX` it relaunches the **same app with the same
permissions** in a new instance (`flatpak-spawn cmd`); with `SANDBOX` it is a
sub-sandbox with permissions only from the call (zypak uses it for the
Chromium renderers, Steam's pressure-vessel for nested containers).

**How flatnix could satisfy it.**

1. Make the portal use the shim: a systemd user drop-in on
   `flatpak-portal.service` with `Environment=FLATPAK=<shim>`.
   (D-Bus-activated through `SystemdService=`, so the drop-in applies.)
2. Fill the missing `.flatpak-info` keys: `extra-args`, `app-commit`,
   `runtime-commit`, `[Instance] arch/branch` are present or constant;
   `extra-args` is absent. `runtime=` is the DB's runtime string (constant).
3. Launcher: a new mode `flatnix-run --profile P --sandbox [context args]
   [--parent-pid N] [--instance-id-fd N] [--env-fd N] [--forward-fd...]
   [--bind-fd N] [--ro-bind-fd N]`. The sub-sandbox is the **same closure**
   with an empty context (strict) plus the explicit flags; no per-app data
   dir; `[Instance] sandbox=true`; shared document-portal by-app dir not
   mounted. `--app-fd`, `--usr-fd`, `--app-path=`, `--commit` are refused
   (flatnix has no /app or /usr to replace; accepting a caller-supplied
   `--usr-fd` would be a way to run foreign code in the app's sandbox
   identity; refuse with a clear error).
4. Tests: a VM test with flatpak's portal service, plus a sandboxed caller that
   calls `Spawn` with and without `SANDBOX`. The probe already exists, so the
   assertion "sub-sandbox has fewer permissions than the parent" is cheap.

**Security implications.**

* A non-sandbox Spawn gives the caller a second instance with its own
  permissions; nothing new, but the portal (not the app) chooses the argv, so
  the shim must be strictly the only consumer of those options.
* Fd options are the dangerous surface: `--bind-fd` and `--app-fd` accept
  directory fds from the caller. Flatpak validates them in the portal
  (`flatpak-portal.c:1330-1390`); the shim passes them to the launcher, which
  must apply `--ro-bind-fd` as a bwrap `--ro-bind /proc/self/fd/N`
  (read-only unless `--bind-fd`). Never `--usr-fd`/`--app-fd`.
* `--parent-expose-pids`/`--share-pids` only matter with the flatnix PID
  namespace; support is optional (advertised in the portal's `supports`
  property; unsupported flags make Spawn fail cleanly).
* The portal service is part of the real flatpak package; if a real flatpak is
  installed and the drop-in is missing, Spawn for a flatnix app runs real
  `flatpak run --runtime=... app/arch/branch`, which fails with "not
  installed" (no escalation).

**Effort L** (2-4 weeks including the VM test, more if zypak/Steam
compatibility is verified with the real programs; whether nixpkgs ships
zypak-wrapped Electron at all is **[unverified]**). **Recommendation: defer.**
Electron/Chromium keep the v1 workaround in `nix-overrides.json`; IDEs use 3a;
Steam is excluded by default. Revisit when a concrete application needs it.

---------------------------------------------------------------------------
## 4. `flatpak ps`, `kill`, `enter`

All three read the host's instance directory and `bwrapinfo.json`, never a
deploy:

* `ps`/`kill`: `flatpak_instance_get_all()`, which scans
  `$XDG_RUNTIME_DIR/.flatpak/<digits>`, requires `.ref` and treats the instance
  as alive if `kill(pid, 0)` works (`common/flatpak-instance.c:1202`, 1221).
  `kill` signals the child pid from `bwrapinfo.json` (`get_child_pid`).
  `tests/vm/helpers.py:831` already asserts that `flatpak ps` lists a flatnix
  instance with its app id.
* `enter` (`app/flatpak-builtins-enter.c`): finds the pid via instance id or
  app id, then `setns()` into the namespaces and `chroot(/proc/<pid>/root)`;
  for the user namespace it uses `/proc/<pid>/root/run/.userns`, which flatnix
  creates (run/mod.rs, `--ro-bind-try /proc/self/ns/user /run/.userns`). It
  requires root (it is `sudo flatpak enter`), and takes the environment from
  `/proc/<pid>/environ`.

So with a real flatpak installed these work; `vm-background-flatpak`
asserts `ps` and `kill` through the shim and the real flatpak,
`vm-background` the shim's native `ps`/`kill` (implemented, flatnix
instances only). `enter` is still not asserted by a test. **Actions:** add `kill` and `enter` to the
VM test (S). If the shim is installed **without** a real flatpak, `ps` and
`kill` can be implemented natively in about 100 lines from `run/instance.rs`
(`ps`: scan, print instance/pid/app; `kill`: SIGKILL the child pid). `enter`
would stay a documented "use `nsenter` with the child pid" since it needs
privileges. **Effort S. Recommendation: tests now, native `ps`/`kill` with the
shim.**

---------------------------------------------------------------------------
## 5. Per-user permission overrides (`flatpak override`, Flatseal)

### How Flatpak does it (checked in source)

* Files: `<installation>/overrides/global` and `<installation>/overrides/<appId>`;
  for the user installation `$XDG_DATA_HOME/flatpak/overrides/`
  (`FLATPAK_USER_DIR` replaces the base, `common/flatpak-dir.c:2743`), for the
  system installation `/var/lib/flatpak/overrides/`
  (`flatpak_dir_load_override`, flatpak-dir.c:3700).
* Format: a keyfile with the same groups as the app's `metadata`:
  `[Context]` (`shared`, `sockets`, `devices`, `features`, `filesystems`,
  `persistent`), `[Session Bus Policy]`, `[System Bus Policy]`,
  `[Environment]`, `[USB Devices]`, `[Policy <subsystem>]`. Loaded by
  `flatpak_context_load_metadata()`. `!x` negates.
* Merge order at every `flatpak run` (`flatpak_deploy_get_overrides`,
  flatpak-dir.c:1917, and `flatpak-run.c:2829`, 3377-3390): app metadata,
  then system global, system app, user global, user app, then command-line
  options. System overrides are loaded only for system-installed apps; user
  overrides always. A parse error aborts the launch.
* Writers: `flatpak override [--user|--system] [APP] --filesystem=...`
  (`flatpak_save_override_keyfile`, flatpak-dir.c:3780) just writes the file; it does
  **not** require the app to be installed **[unverified for the CLI check; the
  library function does not]**.
* The sandbox hides the user flatpak directory by default: `flatpak_context_get_exports_full`
  puts a tmpfs on it ("Hide the flatpak dir by default",
  flatpak-context.c:4125), so a `filesystem=home` app cannot rewrite its own
  overrides.
* Flatseal (**[unverified], from memory; it is not installed on the study
  host**): edits exactly these files via GKeyFile with
  `--filesystem=xdg-data/flatpak/overrides:create` (and read-only access to the
  `app/` trees), and discovers apps by listing the installations' `app/` tree.
  Consequences: it **cannot list flatnix apps** (there is no deploy), but its
  "All Applications" entry edits `~/.local/share/flatpak/overrides/global`, and
  any app entry it can show maps to `overrides/<appId>`.

### flatnix design

* Read, at each launch, **in the launcher** (not at build time, so no rebuild):

  | layer | path | meaning |
  |---|---|---|
  | admin global | `/etc/flatnix/overrides/global` | like Flatpak's system overrides; the module can generate it from `security.flatnix.overrides` |
  | admin app | `/etc/flatnix/overrides/<appId>` | |
  | user global | `$XDG_DATA_HOME/flatnix/overrides/global` | `flatpak override --user` |
  | user app | `$XDG_DATA_HOME/flatnix/overrides/<appId>` | |

  merged, in that order, with `Context::merge` over the profile's already-merged
  permissions, before everything else runs (profile `permissions` is the
  launcher's only permission input today, so the whole downstream pipeline
  sees the final context). The merge order matches Flatpak's: base, global,
  app, user. Files use the same keyfile format, so Flatpak documentation and
  tooling (any keyfile editor) apply.
* **Trust and fail-closed rules** (implemented in the prototype): regular
  file only (no symlink, O_NOFOLLOW after lstat), owned by the user or root,
  not group/world-writable, at most 64 KiB, app id validated before it is used
  in a path, any error aborts the launch (a half-applied restriction like
  `!network` must never be silently ignored).
* **The sandbox must not reach the directory.** Flatpak masks its own dir with
  a tmpfs when giving `home`; flatnix already does the same for
  `$XDG_DATA_HOME/flatpak` (`export_filesystems`), and the prototype adds
  `$XDG_DATA_HOME/flatnix/overrides` (created 0700 at every launch; the
  tmpfs is added wherever an export would make it visible). **This is a
  required change, not an option**: without it a `filesystems=home` app can
  write `global` or its own overrides and grant itself (or every flatnix app)
  more on the next start. A grant of the directory or of anything inside it
  (`xdg-data/flatnix/overrides...`, `~/...`, an absolute path, also through
  symlinks; judged before a `:create` grant creates anything) is refused with a
  warning, because the more specific export would undo the tmpfs. A grant of a
  parent (`xdg-data/flatnix`) is allowed and still gets the tmpfs.
* **Interop with Flatpak tooling.**
  * `flatpak override --user org.gnome.TextEditor --nofilesystem=home` writes
    `~/.local/share/flatpak/overrides/<appId>`. Two ways to honour it:
    (a) the shim intercepts `override` for flatnix ids and calls the launcher's
    existing `parse_finish_args` / `Context::save_metadata` to write the flatnix
    file (and `--show`/`--reset` likewise); (b) module option
    `security.flatnix.userOverrides = "flatnix" | "flatpak-compat" | "off"`;
    `flatpak-compat` additionally reads `~/.local/share/flatpak/overrides` (below
    the flatnix layer). Default `flatnix`, because the Flatpak global file
    commonly holds rules written for real Flatpak apps (e.g. a global
    `--nosocket=x11` or `--filesystem=xdg-download`) and silently importing them
    changes every Nix app.
  * Flatseal edits the Flatpak directory, and cannot enumerate flatnix apps. It is
    therefore not a fit without `flatpak-compat`, and even then only for the
    app ids it already knows. **Faking a deploy** (`app/<id>/current/active/metadata`)
    so Flatseal lists flatnix apps is not recommended: real flatpak would see
    "installed" refs with no commit and fail in `flatpak list`/`update`/`repair`.
    A flatnix-specific GUI (or `flatnix-override` CLI with `--show`) is cleaner.
* **Policy**: implemented as `security.flatnix.runtimeOverrides` (profile
  `options.runtimeOverrides`), **default `false`** until the feature has
  more than the VM coverage below; it switches both the admin and the user
  layer. A later split (`allowUserOverrides`, written to
  `/etc/flatnix/host.json`, for managed machines) is still open.
  Enabling it is the same trust as `flatpak override --user`.
* **Mirrors of xdg-* subpath grants** (security audit 2026-12-16): Flatpak
  binds an `xdg-data/<sub>` (config, cache) grant a second time at the
  app's own `~/.var/app/<id>/data/<sub>`, which is the sandbox's
  `$XDG_DATA_HOME`. That second bind now follows the same rules: a source
  in or inside this directory (or Flatpak's user directory) is refused, and
  for a parent (`xdg-data/flatnix`) a tmpfs covers the directory at the
  mirrored path too. Before, the mirror showed the real directory there,
  read-write.
* **Limit of the mask**: an app with read-write `home` (or `xdg-data`) can
  still rename a *parent* of the directory (`~/.local/share/flatnix`; only
  the mount point itself is busy) and create a new `overrides` directory
  that the next launch reads. Flatpak has the same limit for
  `~/.local/share/flatpak`; such an app can equally write
  `~/.config/autostart` or `~/.bashrc`, so this is not a new escape, but it
  means the mask protects against reading and casual writes, not against a
  hostile app with home write access. Likewise `filesystems=host-root`
  (`/run/host/root`) is not masked. The mask only covers flatnix sandboxes:
  a real Flatpak app with `home` or `xdg-data` access (Flatpak does not know
  this directory) and any unsandboxed program can write it. Both can already
  reach host code execution through `~/.bashrc` or
  `~/.local/share/systemd/user`, so this is not a new escape either. The
  mask follows the launch's `$XDG_DATA_HOME`: a launch with a different
  value masks a different directory.
* `.flatpak-info` should record the override-derived context (it does, since
  it is written from the merged context) and `[Instance] extra-args` is not
  used for it (Flatpak does not either: overrides are not extra-args).
* Not covered by a runtime merge: anything that was decided at **build time**
  from permissions, e.g. wrapper-time filtering of `[Environment]` values that
  point into `/app`; profile `options`; the closure (a new
  `--filesystem=/nix/store/...` is refused by I5 as always). `[Environment]`
  values from override files are **not** filtered at launch (as in Flatpak,
  where `flatpak override --env=` is also unfiltered): they are set inside
  the sandbox as written.

### Prototype

`launcher/src/overrides.rs` (4 unit tests) and a call in
`launcher/src/run/mod.rs::prepare()`, taken only when the profile has
`options.runtimeOverrides = true`. Reads the two default dirs
(`/etc/flatnix/overrides`, `$XDG_DATA_HOME/flatnix/overrides`) and merges
`global` then `<appId>` from each. Missing files are fine, invalid ones abort.
Done: the module option (default off), the tmpfs mask (whenever an export
makes the directory visible, also with the option off, so a file planted
while it is off cannot apply later; the directory is created 0700 at every
launch so the mask has something to cover), the
refusal of grants that reach into the directory, and VM coverage: vm-basic
checks that a planted user `global` file has no effect by default; vm-strict
(option on) checks that user `global`/`<appId>` files apply, that a
group-writable file aborts, and that an app with `home` and an explicit
`xdg-data/flatnix/overrides:create` grant sees an empty directory, cannot
rename it, and that its writes do not reach the host. Not done:
`host.json` switch, the shim's `override` subcommand, Flatpak-directory
compatibility.

**Effort S** (about 2-3 days with masking, option, VM test: write an override
that drops `network`, assert the app has no network; assert a `home` app cannot
see/write the directory). **Recommendation: do.**

---------------------------------------------------------------------------
## Open questions

1. Prefer flatnix or the real Flatpak when both have the id? (suggested
   default flatnix, option to flip.)
2. Profile index: `pathsToLink = [ "/share/flatnix" ]` in NixOS and Home
   Manager, versus a generated `/etc/flatnix/apps.json`. Does Home Manager's
   `home.path` link `/share/flatnix` by default? **[unverified]**
3. Should the flatnix override files default to also reading Flatpak's user
   directory (`flatpak-compat`)? Suggested no.
4. Is a flatnix GUI for overrides wanted, or is the CLI (`flatpak override`
   through the shim) enough?
5. Spawn: which real programs must work (zypak Electron, Steam, IDE
   terminals)? That decides whether 3b is worth four weeks.
6. Does `flatpak override` work for a non-installed app id? (needed for the
   "without the shim" path.)
7. Should the shim implement `ps`/`kill` itself on systems without real
   flatpak, or require `services.flatpak.enable`?
