# flatnix profile format (schemaVersion 1)

A profile is the JSON file `$out/share/flatnix/<appId>.profile.json`. It
tells `flatnix-run` how to sandbox one app. Apart from the command line, it
is the only input a wrapper gives the launcher. Only
`flatnix-mkprofile wrap` writes profiles. `flatnix-run`,
`flatnix-mkprofile check-profile` and the report read them.

The normative schema is `launcher/profile.schema.json` (JSON Schema
2020-12). This document explains what the fields mean. Where the two
disagree, the schema wins for syntax and this document wins for meaning.

Rules that hold for every profile:

- Overrides are already merged, and the launcher applies no further
  permission layers from the profile. The layers are the Flathub database
  entry or the strict profile, `nix-overrides` and the module's `apps.*`.
  The build merges them with the semantics of Flatpak's
  `flatpak_context_merge` (architecture.md §5.3).
- Paths are resolved to absolute paths at build time. Only what depends on
  the host or the user is resolved at launch: `$HOME`, `$XDG_RUNTIME_DIR`,
  xdg-user-dirs, host closures and sockets.
- Unknown keys are an error (`additionalProperties: false`), so a launcher
  and a builder of different versions cannot silently disagree. The
  launcher refuses `schemaVersion != 1`.
- The profile references the store paths of the original package, the tools
  and the seccomp filters. Nix's reference scanning keeps them alive.

## Top-level fields

| field | type | meaning |
|---|---|---|
| `schemaVersion` | `1` | format version |
| `appId` | app ID | the identity in `/.flatpak-info [Application] name`, `FLATPAK_ID`, `~/.var/app/<appId>`, the proxy's implicit `--own=<appId>.*`, the Wayland security context, the document portal's `by-app/<appId>`, and the per-app `.flatpak/<appId>/` directory |
| `match` | object | provenance (§1). Informational for the launcher, except `eolRebasedFrom` |
| `command` | object | executables and search paths (§2) |
| `permissions` | object | the merged Flatpak permissions in normalised metadata form (§3) |
| `storeClosure` | path | file of store paths to `--ro-bind` (§4) |
| `hostClosures` | object | where to look up closures of host store roots (§5) |
| `seccomp` | object | `filtersDir`. The file name is derived from the features (§6) |
| `tools` | object | absolute paths of host-side tools (§7) |
| `flatpakInfo` | object | constant `.flatpak-info` values (§8) |
| `options` | object | flatnix behaviour switches (§9) |
| `cli` | object, optional | a sandbox for a command-line tool (§10). Only in profiles written by `flatnix-mkprofile wrap-cli` |
| `fhs` | object | targets of the `/bin/sh` and `/usr/bin/env` symlinks, and the FHS mode fields (§11) |

## 1. `match`

| field | meaning |
|---|---|
| `source` | the base layer: `flathub` (Flathub database entry), `strict` (the strict profile's context), `empty` (`replacePermissions = true`) or `cli` (§10) |
| `method` | the resolution step: `override`, `metainfo`, `launchable`, `desktop-id`, `alias`, `heuristic`, `own-id`, `synthesized` or `cli` (§10) |
| `dbRef`, `dbCommit`, `dbGenerated` | identify the Flathub database record |
| `eolRebasedFrom` | optional: the ID that Flathub renamed the app from (`eolRebase`), set only when the package itself declares that ID. This is the one `match` field the launcher acts on. It moves `~/.var/app/<eolRebasedFrom>` to `~/.var/app/<appId>` (`docs/updates.md` §3) |
| `heuristicCandidates` | optional: app IDs that were found but not adopted (see below) |
| `sourceProvenance` | optional: the package's `meta.sourceProvenance` as short names of `lib.sourceTypes` (`fromSource`, `binaryNativeCode`, `binaryBytecode`, `binaryFirmware`). Present only when the package sets it. A value that is not one of these names is recorded as `""`. The report and the permissions manifest show it. It is the package maintainers' metadata and not verified ([security-tradeoffs 4.13](security-tradeoffs/04-identity-permissions-and-data.md#413-source-provenance-is-the-package-maintainers-claim)) |
| `package` | the original `name`, `pname`, `version`, `outputs` and `owner` (the group owner's store path, which differs from `outputs.out` for aggregates) |
| `desktopFiles` | the desktop files that share the profile, primary first |
| `alias` | the name of the generated `<appId>.desktop`, or null |
| `layers` | the permission layers in the order they were applied, for example `flathub:<id>`, `strict`, `nix-overrides:<id>` and `module:apps.<name>`. Some are generated, such as `nix-fhs:multiarch`. `nix-unconfirmed-id` withholds the broad grants of a Flathub match whose app ID is not confirmed ([security-tradeoffs.md 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)). `nix-userns:pipewire` withholds the PipeWire sockets from apps with `allowUserNamespaces` ([apps.md](apps.md#the-pipewire-socket-is-withheld)) |
| `layerGrants` | only with `permissionOrigins` ([configuration.md](configuration.md#where-a-permission-comes-from)). One entry per layer that set something, in order. Each has `layer` (a `layers` name) and `permissions` (what the layer itself set, in the form of the profile's `permissions`). Entries of `module:apps.<name>` layers also have `option` (the option that set it) and `args` (its `permissions` as written). `flatnix permissions` attributes each effective permission to the last layer that set it. The launcher never applies it |
| `dropped` | everything the filters removed, as `{kind, value, reason}`. The entry of a dropped bus-name wildcard also has `kept`, the tray names it covered that stay granted, as `name=policy` |

The method `heuristic` is reserved, and the builder never produces it.
Heuristic and prefix matches are only listed in `heuristicCandidates`. So
are desktop ID, metainfo ID and alias hits that no second signal of the
package corroborates (architecture.md §5.2).

Examples of `dropped` entries:

- an `[Environment]` value pointing into `/app`
- a refused `xdg-run/.flatpak` filesystem
- a Flathub grant that lets the app run commands on the host. Its reason
  starts with `host-escape grant`. A wildcard such as `org.kde.*=own`
  lists the tray names it leaves in `kept`, for example
  `["org.kde.StatusNotifierWatcher=talk", "org.kde.StatusNotifierItem-2-1=own", ...]`.
- a PipeWire socket grant withheld from an app with `allowUserNamespaces`.
  Its reason starts with `withheld:`.
- a unit's `.wants` link
- host-loaded trees such as `share/fish`

## 2. `command`

- `default`: the argv run when `flatnix-run --profile P` has no command
  (the alias desktop file, D-Bus activation without arguments).
  `default[0]` must be in `storeClosure`.
- `path`: the sandbox `PATH`, in this order: the group's `bin`
  directories, `flatpak-xdg-utils/bin`, `coreutils/bin`, `bash/bin`.
- `xdgDataDirs` and `xdgConfigDirs`: leading entries. The launcher appends
  `/run/host/user-share`, `/run/host/profile-share/<n>...` and
  `/run/host/share` for data, and `/etc/xdg` for configuration.
- `binaries`: maps a `$out/bin` name to the original executable. It covers
  every executable entry in `bin/` and `sbin/`, including dotfiles such as
  `.foo-wrapped`. The wrapper scripts pass the original path explicitly.
  The launcher uses `binaries` only to decide where `extraArgs` and
  `wrapper` apply.
- `extraArgs` (optional, at most 16): long options (`--name` or
  `--name=value`, never a positional argument or a bare `--`). The launcher
  inserts them right after the command, before the caller's arguments,
  when the resolved command is exactly one of the `binaries` values. A
  shell or helper started in the same sandbox gets the caller's arguments
  unchanged. The builder writes `["--no-sandbox"]` for Chromium-family
  browsers with `chromiumSandbox = "disabled"` (layer `nix-chromium:*`,
  architecture.md 8.3). The command runs inside the flatnix sandbox either
  way.
- `wrapper` (optional, at most 4): store paths in `storeClosure` that the
  launcher puts in front of the command under the same rule as `extraArgs`
  (`wrapper[0] wrapper[1..] <command> <extraArgs> <args>`). The launcher
  refuses an entry outside the closure. The builder writes
  `["<zypak>/bin/flatnix-zypak-launch"]` for Chromium and Electron apps
  with `chromiumSandbox = "zypak"` (layer `nix-zypak:*`, spawn.md
  §6.2). Sub-instances started through Spawn never get it.

### Command acceptance rule

The launcher accepts a command after `--` only if it is an absolute path
whose store root (`/nix/store/<hash>-<name>`) is in `storeClosure`. Bare
names are looked up in `command.path`. Anything else is refused with exit
status 125. The only exception is the probe hook
([interfaces.md §2.4](interfaces.md#24-probe-hook-withprobehook--true-builds-only)).

## 3. `permissions`

```jsonc
{
  "context": {                    // Flatpak [Context] (flattened, Flatpak tokens verbatim)
    "shared":      ["ipc"],                       // network | ipc
    "sockets":     ["wayland", "fallback-x11"],   // x11 wayland pulseaudio session-bus system-bus fallback-x11 ssh-auth pcsc cups gpg-agent inherit-wayland-socket
    "devices":     ["dri"],                       // dri all kvm shm input usb
    "features":    [],                            // devel multiarch bluetooth canbus per-app-dev-shm
    "filesystems": ["host", "xdg-run/gvfs", "~/Music:ro", "!~/.ssh"],
    "persistent":  [".mozilla"]
  },
  "sessionBus": { "org.gtk.vfs.*": "talk" },      // see | talk | own  ("none" never appears after merging)
  "systemBus":  { },
  "a11yBus":    { },                              // [Accessibility Bus Policy]
  "environment": { "ELECTRON_TRASH": "gio", "GTK_MODULES": null },   // null = unset
  "policies":   { "Tracker3": { "dbus": ["Music"] } },               // [Policy <subsystem>] key=v1;v2;
  "usb":        { "enumerable-devices": ["all"] },                    // [USB Devices]; also "hidden-devices"
  "dconf":      { "migrate-path": "/org/gnome/foo/" },               // [X-DConf]
  "extraBinds": [ { "src": "~/Games", "dest": "~/Games", "mode": "rw", "optional": true } ]
}
```

The semantics are those of `flatpak-context.c` at the pinned commit. The
launcher contains a port of it and must not reinterpret them.

- **Conditional entries** `if:<perm>:<cond>` (`cond` optionally negated
  with `!`) are kept and evaluated at launch. `has-wayland` and
  `has-usb-portal` are checked live. `true`, `has-input-device` and
  `has-usb-device` are always true, and `false` never is. A permission is
  granted if it is listed without a condition or any of its conditions is
  true. `fallback-x11` is translated as Flatpak does (`x11` if
  `!has-wayland`).
- **Negations** do not appear after merging, except in `filesystems`.
  There `!path`, `!host:reset` and `host-reset` keep their hide and reset
  meaning (mode NONE becomes `--tmpfs` or `--dir`).
- **Refused filesystems** never appear:
  `xdg-run/{.flatpak,.flatpak-helper,.dbus-proxy,.flatnix,flatpak-info}...`.
  The schema enforces this. At launch, after realpath, the launcher also
  refuses any export that resolves under
  `$XDG_RUNTIME_DIR/{.flatpak,.flatpak-helper,.dbus-proxy,.flatnix}`.
- `environment`: the builder drops values from the Flathub layer that point
  at `/app`, `/usr`, `/lib*`, `/bin`, `/sbin` or `/run/host/` (recorded in
  `match.dropped`). Values from overrides are kept as given.
  `unset-environment` entries become `null`.

  Names are keys of `/.flatpak-info`'s `[Environment]` group. The builder,
  the schema and the launcher refuse a name that a key file cannot hold as
  written. Such a name is empty, contains `=`, `[`, `]` or a control
  character, starts with `#` or a space, or ends with a space. Flatpak would
  set the variable and leave it out of `/.flatpak-info`.
- `policies`, `usb` and `dconf` have no effect on bwrap. They are written
  to `/.flatpak-info` for portals and GLib, so policy subsystems, policy
  keys and dconf keys follow the same key-file rules.
- `extraBinds` is a flatnix extension and is not written to
  `/.flatpak-info`. Prefer `--filesystem` overrides, which portals can see.
  - `src` and `dest` accept `/abs`, `~/...` and `$XDG_RUNTIME_DIR/...`.
    `dest` defaults to `src`.
  - `mode` is `ro` (`--ro-bind`), `rw` (`--bind`) or `dev` (`--dev-bind`,
    only for `/dev/*`). `optional` selects the `-try` variants. `create`
    runs `mkdir -p` on `src` first.
  - architecture.md §6.11 lists the forbidden sources and destinations. The
    binds are emitted at step M of architecture.md §6.3.
  - A read-only bind whose symlinks lead into the store (a NixOS
    `environment.etc` directory) gets those store paths with their closures
    (architecture.md §6.11).

### Mapping to `/.flatpak-info`

| profile | `/.flatpak-info` |
|---|---|
| `context` | `[Context]` keys `shared`, `sockets`, `devices`, `features`, `filesystems` and `persistent`, plus `unset-environment` (the keys of `environment` with null values), each as an `a;b;` list in Flatpak's serialisation order (port of `flatpak_context_save_metadata(flatten=TRUE)`) |
| `sessionBus` | `[Session Bus Policy]` |
| `systemBus` | `[System Bus Policy]` |
| `a11yBus` | `[Accessibility Bus Policy]` |
| `environment` | `[Environment]` (null becomes `KEY=`) |
| `policies` | `[Policy <subsystem>]` |
| `usb` | `[USB Devices]` |
| `dconf` | `[X-DConf]` |

architecture.md §6.2 covers the instance keys.

## 4. `storeClosure`

An absolute path to a text file with one store path per line, sorted and
unique. It holds the closure of the group's outputs plus the providers of
`fhs.binSh` and `fhs.usrBinEnv`, and `flatpak-xdg-utils`. Each line becomes
`--ro-bind P P`, in sorted order, before any other mount.

The launcher checks each line against
`^/nix/store/[0-9a-df-np-sv-z]{32}-[^/]+$` and refuses the profile on any
mismatch. A path that is missing on disk is an error too, because a
garbage-collected closure means a broken install.

## 5. `hostClosures` and `host.json`

- `index`: a list of index files, tried in order. `~/` is expanded. Missing
  files are skipped.
- `fallback`: `nix-store` runs `tools.nixStore -qR <root>` and caches the
  result in `$XDG_RUNTIME_DIR/.flatnix/cache/v2/closures/<basename>`
  (architecture.md §6.4). `none` binds the root alone and prints a warning.

The NixOS module writes `/etc/flatnix/host.json`. Standalone Home Manager
sets `index = [ ]` and takes `fallback` from `hostClosureFallback` (default
`"nix-store"`).

`host.json` format (schemaVersion 1):

```json
{
  "schemaVersion": 1,
  "closures": {
    "/nix/store/vx7fysjxdwsa3q8jn773768r6c2h1y3w-graphics-drivers": "/nix/store/2q8k1m5c9w3x7r0v4n6z1y8h3j5g2l9d-closure-info/store-paths",
    "/nix/store/6c1x9w2k7m3r5q0v8n4z1y6h2j3g5l8d-fontconfig-etc": "/nix/store/8w3k1m5c9q2x7r0v4n6z1y8h3j5g2l9s-closure-info/store-paths"
  }
}
```

`closures` maps a store root to a closureInfo `store-paths` file. The store
root is what `realpath` of a host path such as `/run/opengl-driver` or
`/etc/fonts` reduces to. architecture.md §6.4 lists which paths the launcher
exposes and how.

## 6. `seccomp`

`filtersDir` is the output of `seccomp/filters.nix`. The launcher picks the
file `<name>.bpf` in it:

- `name` is `base` if no flag is set, otherwise the enabled flags in the
  fixed order `devel, multiarch, bluetooth, canbus`, joined by `-`. For
  example `devel.bpf` or `multiarch-bluetooth.bpf`. The flags come from the
  evaluated `context.features`.
- A CLI profile with `cli.userNamespaces` appends the flatnix-only flag
  `userns` (`userns.bpf`, `devel-userns.bpf`).
- Otherwise, a profile with `options.userNamespaces` appends the
  flatnix-only flag `nsnomount` (`nsnomount.bpf`, `devel-nsnomount.bpf`).
  It allows namespaces and `chroot` but no mount syscalls.

With `options.ioUring = "deny"` the launcher also opens
`<filtersDir>/stacked/no-io-uring.bpf` and stacks it on that file (see
[io_uring](#io_uring)).

A missing file is fatal. The filters are generated for `flatpakInfo.arch`.
The launcher does not check this. The modules and the library use matching
`pkgs`.

## 7. `tools`

| field | meaning |
|---|---|
| `bwrap` | the bwrap executable. If it is setuid, `--unshare-user --disable-userns` is left out (Flatpak's `flatpak_bwrap_is_unprivileged`) |
| `xdgDbusProxy` | the xdg-dbus-proxy executable |
| `waylandSecurityContext` | `"builtin"` |
| `nixStore` | used only for `hostClosures.fallback = "nix-store"`. May be null. The default is `/run/current-system/sw/bin/nix-store` on NixOS and a store path elsewhere. A user-set `tools.nixStore` can be any absolute path |
| `gpgconf` | used for the `gpg-agent` socket. May be null. The default is `/run/current-system/sw/bin/gpgconf` on NixOS and a store path elsewhere. A user-set `tools.gpgconf` can be any absolute path |
| `pasta` | [+] a store path of `pasta` (passt). Present only with `options.network`, which needs it |

A tool path that does not exist is treated like null. The launcher never
looks up a tool in `$PATH`.

## 8. `flatpakInfo`

Constant values for `/.flatpak-info`:

- `runtime`, for example `runtime/org.flatnix.Platform/x86_64/26.11`
- `branch`: `stable`
- `arch`: the Flatpak architecture name, which also selects the seccomp
  architecture
- `flatpakVersion`: `pkgs.flatpak.version` at build time, written as
  `[Instance] flatpak-version`

## 9. `options`

Options marked [+] are flatnix additions with no Flatpak equivalent.

| option | default | effect |
|---|---|---|
| `readOnlyRoot` | `true` | `--remount-ro /` last. `$HOME` is mounted as `--tmpfs` when it is not exported |
| `waylandSecurityContext` | `"auto"` | `auto`: use the security context if the compositor offers it, else bind the raw socket (as Flatpak does). `require`: error if it is missing. `off`: always the raw socket |
| `systemdScope` | `true` | run the app in `app-flatnix-<appId>-<id>.scope`. Skipped inside `.service` cgroups, except with `limits` |
| `documentPortal` | `true` | the document portal's `by-app` bind and file forwarding |
| `a11yBus` | `true` | proxy the accessibility bus. `false` gives `[Instance] no-a11y-bus=true` |
| `extraEnvPassthrough` | `[]` | host variables to copy in addition to the built-in allowlist |
| `hostTheming` | `true` (may be absent) | [+] see [Host theming](#host-theming). `false` behaves like Flatpak |
| `x11` | `"flatpak"` when absent. The builder writes the effective policy | X11 policy (wayland-only.md 2): `flatpak`, `wayland-preferred` or `deny`. See [X11 policy](#x11-policy) |
| `userNamespaces` | `false` (may be absent) | [+] allow user namespaces. See [User namespaces](#user-namespaces) |
| `landlock` | `"auto"` | Landlock IPC scoping (wayland-only.md 3). See [Landlock](#landlock) |
| `ioUring` | `"allow"` (absent when allow) | [+] `allow` or `deny`. See [io_uring](#io_uring) |
| `dynamicLauncher` | `false` (absent when false) | [+] the session-bus proxy lets the app call `org.freedesktop.portal.DynamicLauncher`. See [DynamicLauncher](#dynamiclauncher) |
| `runtimeOverrides` | `false` (may be absent) | merge permission override files at launch. See [Runtime overrides](#runtime-overrides) |
| `spawn` | `"none"` (may be absent) | which Spawn requests this app's instances may make. See [Spawn](#spawn) |
| `ephemeral` | `false` (absent when false) | [+] a fresh `~/.var/app/<appId>` per instance, in `<instance>-private/app-data` (a tmpfs), deleted at exit. See [configuration.md, "Ephemeral runs"](configuration.md#ephemeral-runs) |
| `notifyBlocked` | `false` (absent when false) | [+] the launcher sends a desktop notification for a D-Bus name the proxy refused, with the Nix line that grants it. There is no Nix line for host-escape names and withheld portal names. The session bus proxy runs with `--log` into a pipe the launcher reads. Off while `FLATNIX_LOG_DBUS` is set. See [configuration.md, "Notifications for refused D-Bus names"](configuration.md#notifications-for-refused-d-bus-names) |
| `dconf` | `false` (absent when false) | [+] mounts the host's dconf defaults and locks for the app's own path and its `[X-DConf] paths` at `/etc/glib-2.0/settings/{defaults,locks}`. On the first start it copies the user's values under a `migrate-path` that is the app's own to `~/.var/app/<appId>/config/glib-2.0/settings/keyfile` (`flatpak_run_add_dconf_args`). See [trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path) |
| `limits` | absent (no limits) | [+] `{ memoryMax?, cpuQuota?, ioWeight?, tasksMax? }`, see [Resource limits](#resource-limits) |
| `audio` | absent (the profile's sound access) | [+] `"playback-only"` (`apps.<name>.audio`), see [Audio](#audio) |
| `network` | absent (the host's network namespace) | [+] `"no-loopback"` or `"no-lan"`, see [Network](#network) |

### Resource limits

The fields of `limits` are integers, and at least one must be set. They
become properties of the app's systemd scope:

| field | unit | scope property |
|---|---|---|
| `memoryMax` | bytes | `MemoryMax` |
| `cpuQuota` | percent of one CPU | `CPUQuotaPerSecUSec` (`cpuQuota` × 10000) |
| `ioWeight` | 1-10000 | `IOWeight` |
| `tasksMax` | tasks | `TasksMax` |

`limits` needs `systemdScope`. The scope is then created inside `.service`
cgroups too, also for Spawn sub-sandboxes. A launch whose scope cannot be
created exits with 126
([configuration.md, "Resource limits"](configuration.md#resource-limits)).

### Audio

With `audio = "playback-only"` and `sockets=pulseaudio`, the launcher binds
the socket of flatnix's playback-only PulseAudio server
(`$XDG_RUNTIME_DIR/flatnix-pulse-playback/native`) at
`/run/flatpak/pulse/native`. The session's own socket is not bound. Without
the playback-only socket the app gets no sound server. The launcher never
binds `/dev/snd` and replaces it with an empty directory under
`devices=all`. The option is refused in cli profiles
([configuration.md, "Audio: playback only"](configuration.md#audio-playback-only)).

### Network

With `network` and `shared=network`, the app gets a private network
namespace (`--unshare-net`). The launcher connects it through `tools.pasta`
before the app starts. It has no access to the host's loopback, no port
forwarding and a synthesised `/etc/resolv.conf`.

Routing rules and an nf_tables filter refuse the host's own addresses. With
`no-lan` they also refuse private, link-local, shared-address and multicast
destinations and the host's networks. Without nf_tables in the kernel the
app does not start.

Spawn sub-sandboxes get no network. The option needs `tools.pasta`
([configuration.md, "Network control"](configuration.md#network-control)). In
a cli profile it comes from `cli.<name>.networkMode`.

### Host theming

`hostTheming` shows these host files to the app, read-only:

- the host's GTK themes (system and user profiles,
  `$XDG_DATA_HOME/themes`, `~/.themes`) and `~/.icons`
- `$XDG_CONFIG_HOME/{gtk-3.0,gtk-4.0}`, over the app's own, without
  `bookmarks` and `servers`
- `kdeglobals` and the Qt configuration that `QT_QPA_PLATFORMTHEME` and
  `QT_STYLE_OVERRIDE` select

It also sets `XCURSOR_PATH` (architecture.md 6.13).

### X11 policy

The builder writes the effective policy. By default that is
`wayland-preferred`. It writes `flatpak` for an app whose X11 it kept. That
is an X11-only client without Wayland window code, or an app that is forced
to an X11 backend (wayland-only.md 2.6).

The launcher refuses a profile whose `context.sockets` contradicts the
policy, with exit status 125 (also under `--check-profile`):

- under `wayland-preferred`: `x11` next to `wayland` (also a conditional
  `if:wayland:...`) without `fallback-x11`
- under `deny`: any X11 socket

The launcher applies the policy again after runtime overrides.

### User namespaces

`userNamespaces` comes from `apps.<name>.allowUserNamespaces`. The builder
never sets it on its own (see
[Firefox-based browsers](apps.md#firefox-based-browsers)). With it:

- bwrap runs without `--disable-userns`.
- The launcher uses the seccomp variant with the flatnix-only `nsnomount`
  flag (§6). This is an exception to invariant I4 (architecture.md §1). A CLI profile with
  `cli.userNamespaces` gets `userns` instead.
- Spawn requests that join the app's pid namespace (`EXPOSE_PIDS`,
  `SHARE_PIDS`) are refused with exit status 125.
- The builder refuses it together with zypak.
- The instance record's `seccomp` name records it.

### io_uring

`ioUring` comes from `security.flatnix.hardening.ioUring`, the app's
`apps.<name>.ioUring` or the CLI entry's `cli.<name>.ioUring`
([security-tradeoffs.md 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)).
With `deny`:

- The launcher passes the Flatpak filter of [§6](#6-seccomp) and the
  flatnix-only `stacked/no-io-uring.bpf` through two `--add-seccomp-fd`,
  in that order. It passes no `--seccomp`, because bwrap refuses the two
  options together. `io_uring_setup`, `io_uring_enter` and
  `io_uring_register` return `ENOSYS`. Flatpak's rules apply unchanged.
- Spawn sub-sandboxes of the app get the same stacked filter.
- A missing stacked filter is fatal, as a missing Flatpak filter is, and
  `--check-profile` reports it.

### Landlock

| value | effect |
|---|---|
| `auto` | scope abstract Unix sockets and signals when the kernel has Landlock ABI 6 or later |
| `require` | refuse to start without it (exit status 126) |
| `off` | never |

An app that keeps X11 with a local `DISPLAY` and has `shared=network` gets
signal scoping only. With `x11 = "deny"` and `shared=network`, `auto` acts
as `require`.

### DynamicLauncher

With `dynamicLauncher`, the session-bus proxy lets the app call
`org.freedesktop.portal.DynamicLauncher` (Flatpak's
`--call=org.freedesktop.portal.*=*`). Without it, that one interface is
refused with `AccessDenied`. The other portal interfaces and services and
the standard `Properties`, `Introspectable` and `Peer` interfaces stay
reachable (architecture.md 6.7). The builder sets it from
`apps.<name>.dynamicLauncher`.

### Runtime overrides

With `runtimeOverrides`, the launcher merges override files over
`permissions` at launch. It reads `global` then `<appId>`, first from
`/etc/flatnix/overrides` and then from `~/.local/share/flatnix/overrides`.
`~` is the home directory of the user database, whatever `$HOME` and
`$XDG_DATA_HOME` say. The files use the `flatpak override` key-file format.
A bad file aborts the launch, because a restriction in it would be lost
otherwise. Each file must be a regular file of at most 64 KiB and no symbolic
link. The files and the directory must be owned by the user or root and must
not be writable by group or others.

The files change permissions only. The profile's `options` and the store
closure are decided at build time. The values in `[Environment]` are set as
written. The builder's filter for Flathub's values does not apply to them.

`~/.local/share/flatnix/overrides` is hidden from every sandbox and never
exported, whatever this option says. So a file that an app plants while it is
off cannot apply later. Every launch creates the directory (mode 0700) if it
is missing. A filesystem grant of it or of something in it is refused with a
warning. A grant of a parent is allowed, and a tmpfs covers the directory
wherever an export would show it:

- below `/run/host/root`
- below an `extraBinds` or cli `binds` entry of a parent
- at the app's own `$XDG_DATA_HOME`, when an `xdg-data/<sub>` grant mirrors
  a parent of it there

A cli project root at, in or above it is refused. Each parent directory the
sandbox can write is bound over itself, so it cannot be renamed to plant a
fresh directory. The mask has limits, for example when a part of the path is a
symbolic link ([trade-off 4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental),
[6.12](security-tradeoffs/06-host-exposure.md#612-flatpaks-directory-is-hidden-below-broader-grants)).

### Spawn

`spawn` controls which `org.freedesktop.portal.Flatpak` Spawn requests this
app's instances may make (spawn.md 5.1, 5.3):

| value | allowed |
|---|---|
| `none` | nothing. The D-Bus proxy refuses `Spawn` and `SpawnSignal` with `AccessDenied` |
| `sandbox` | sub-sandboxes: `flatpak-spawn --sandbox`, zypak |
| `all` | also relaunches of the same app, with pressure-vessel's `usr-fd` and `app-fd` |

The builder takes the value from `apps.<name>.spawn`, else from
`security.flatnix.spawn.defaultAccess` (default `none`). Apps in zypak mode
get at least `sandbox`. It never derives `all` from the app, so Steam needs
`apps.steam.spawn = "all"`. The instance record has the value, and the
launcher builds the session-bus proxy rules from it.

## 10. `cli` (sandboxes for command-line tools)

The `cli` object switches `flatnix-run` into CLI mode (cli-sandbox.md §5).
Then `appId` must be `org.flatnix.cli.<cli.name>`. `match.source` and
`match.method` are `"cli"` in these profiles and in no others.
`permissions` is the empty base context plus the entry's grants. A launcher
that does not know the object refuses the profile (unknown key), so it
fails closed. See the example
[`docs/examples/org.flatnix.cli.my-agent.profile.json`](examples/org.flatnix.cli.my-agent.profile.json).

| field | type | meaning |
|---|---|---|
| `name` | `^[A-Za-z_][A-Za-z0-9_-]{0,63}$` | the entry. The private home is `~/.var/cli/<name>` |
| `home.perProject` | bool | one home per project: `~/.var/cli/<name>/by-project/<16 hex of sha256(root)>-<basename>` |
| `project.mode` | `cwd`, `path` | how the project root is found (`--project DIR` overrides it) |
| `project.path` | null or absolute path | the root for mode `path` |
| `project.rootMarkers` | list of file names | mode `cwd`: the nearest ancestor of the working directory with an entry of one of these names is the root. Empty means the working directory (cli-sandbox.md §5.3) |
| `project.readOnly` | list of project-relative paths | made read-only (the path, or the first component that is not a directory). A missing one becomes an empty read-only directory. A symbolic link on the way refuses the launch (cli-sandbox.md §5.4) |
| `project.readOnlyIfPresent` | list of project-relative paths, optional (default empty) | the same for paths that exist at launch. A missing one gets no mount (the module's `protectHostExecuted`, cli-sandbox.md §5.4) |
| `sessionBus` | bool | start the session-bus proxy (portals). `false` means no session bus at all |
| `nixStore` | `closure`, `all` | `all` binds `/nix/store` read-only as a whole (exception to invariant I5) |
| `nixDaemon` | bool | bind `/nix/var/nix/daemon-socket` and the files of `/etc/nix` that every user can read, with every directory above them open to all (each at its resolved target), and set `NIX_REMOTE=daemon` and, unless `permissions.environment` names it, `NIX_PATH`. Needs `nixStore = "all"` (cli-sandbox.md §5.9) |
| `nixDaemonTrust` | `untrusted`, `inherit`, optional | with `nixDaemon`: how the tool reaches the daemon. Absent means `inherit` (cli-sandbox.md §5.9) |
| `nixDaemonProxy` | store path, optional | with `nixDaemon` and `nixDaemonTrust = "untrusted"`: the `nix` that runs the per-launch proxy `nix daemon --force-untrusted`. The proxy's socket is bound at `/nix/var/nix/daemon-socket/socket` instead of the host's. The build sets this only when that `nix` passed its check. When it is absent, the host's socket directory is bound |
| `userNamespaces` | bool | no `--disable-userns`, seccomp variant `userns` (exception to invariant I4) |
| `inheritPath` | bool | keep the caller's `PATH` entries that are store directories and bind their closures |
| `shell` | store path | `$SHELL` inside the sandbox |
| `binds` | list of `{ src, dest?, mode (ro, rw), optional?, create?, readOnly? }` | `~/` in `src` is the real home, in `dest` the private home. `readOnly` (mode `rw`, a directory) lists paths relative to `src` that are kept read-only like `project.readOnly`. Below `/etc` a `dest` needs mode `ro` and a source that only root can change (cli-sandbox.md §5.5) |

## 11. `fhs`

`binSh` and `usrBinEnv` (required) are the targets of the `/bin/sh` and
`/usr/bin/env` symlinks. The other fields exist only for `buildFHSEnv`
packages (FHS mode, architecture.md §5.10 and §6.14). With them, the
launcher mounts the FHS root instead of the two symlinks.

| field | type | meaning |
|---|---|---|
| `rootfs` | store path root | the package's FHS root. Requires `init` |
| `init` | store path | the init script, which runs ldconfig into `/run/flatnix/fhs/ld.so.cache`. Requires `rootfs`. Each of the package's bubblewrap-script bins runs a script that sources it first and then runs that launcher's own `/init` (`/etc/profile`, `exec <runScript>`, see architecture.md §5.10) |
| `ldSoConf` | array of absolute paths (at most 64) | content of `/etc/ld.so.conf` |
| `glibcEtc` | array of `<store path>/etc` (at most 8) | glibc directories that get a read-only tmpfs with their own `rpc` and links for `ld.so.conf` and `ld.so.cache`. The links point to the running container's `/etc`, also in a relaunch with a caller-supplied `/usr` |
| `launcherInits` | object (at most 64 entries) | `{path of one of the package's bubblewrap scripts: the init script that launcher runs instead}`. The bubblewrap scripts are not in the sandbox. Each path becomes a symlink to its init. So a program that execs a launcher by its path (a `makeWrapper` or `makeBinaryWrapper` wrapper's `bin/.<name>-wrapped`) runs that launcher's init. Keys are store paths outside `storeClosure`. Values are store paths inside it, never in the key's own store path |
| `multiArch` | bool | the root has 32-bit libraries. Informational, because the seccomp variant follows `permissions` |
| `dropped` | array of strings | the package's own bubblewrap options, never applied, with the reason (informational) |

`rootfs`, `init`, the roots of `glibcEtc` and the values of `launcherInits`
must be in `storeClosure`. The keys of `launcherInits` must not be.

## Example 1: gnome-text-editor matched to `org.gnome.TextEditor`

The Flathub database entry (`db/flathub-permissions.json`) is
`shared=ipc; sockets=fallback-x11;wayland; devices=dri;
filesystems=xdg-run/gvfsd;host;xdg-run/gvfs;`, with session-bus talk access
to `org.freedesktop.FileManager1` and `org.gtk.vfs.*`. The match comes from
the metainfo `<id>org.gnome.TextEditor</id>`. The desktop file's basename
already equals the app ID, so no alias is generated. The package's
`org.gnome.TextEditor.service` is exported because its name equals the app
ID.

File: [`docs/examples/org.gnome.TextEditor.profile.json`](examples/org.gnome.TextEditor.profile.json).
The hashes of the wrapper, seccomp and closure paths are placeholders. The
package and tool paths are real (nixpkgs 1aa1414).

```json
{
  "schemaVersion": 1,
  "appId": "org.gnome.TextEditor",
  "match": {
    "source": "flathub",
    "method": "metainfo",
    "dbRef": "app/org.gnome.TextEditor/x86_64/stable",
    "dbCommit": "8effd3457368016ed2bcb2a7b7c5058938c7ad949050d282c4337951a91941a4",
    "dbGenerated": "2026-12-13T11:55:17Z",
    "package": {
      "name": "gnome-text-editor-51.0",
      "pname": "gnome-text-editor",
      "version": "51.0",
      "outputs": { "out": "/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0" },
      "owner": "/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0"
    },
    "desktopFiles": ["org.gnome.TextEditor.desktop"],
    "alias": null,
    "layers": ["flathub:org.gnome.TextEditor"],
    "dropped": []
  },
  "command": {
    "default": ["/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0/bin/gnome-text-editor"],
    "path": [
      "/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0/bin",
      "/nix/store/s0ryk2sncfk30pcg9div4pkqizsw2cb4-flatpak-xdg-utils-1.0.6/bin",
      "/nix/store/g57zg1bh6jvpzvzdpn0x6dlkcdfh55wm-coreutils-9.12/bin",
      "/nix/store/f2vx9dwv62pmwpz26nsv94kq5jb7b3gp-bash-interactive-5.3p20/bin"
    ],
    "xdgDataDirs": ["/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0/share"],
    "xdgConfigDirs": ["/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0/etc/xdg"],
    "binaries": {
      "gnome-text-editor": "/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0/bin/gnome-text-editor",
      ".gnome-text-editor-wrapped": "/nix/store/jg2c89wradf1xa600akq59mw8i78lwz3-gnome-text-editor-51.0/bin/.gnome-text-editor-wrapped"
    }
  },
  "permissions": {
    "context": {
      "shared": ["ipc"],
      "sockets": ["fallback-x11", "wayland"],
      "devices": ["dri"],
      "features": [],
      "filesystems": ["xdg-run/gvfsd", "host", "xdg-run/gvfs"],
      "persistent": []
    },
    "sessionBus": {
      "org.freedesktop.FileManager1": "talk",
      "org.gtk.vfs.*": "talk"
    },
    "systemBus": {},
    "a11yBus": {},
    "environment": {},
    "policies": {},
    "usb": {},
    "dconf": {},
    "extraBinds": []
  },
  "storeClosure": "/nix/store/b5jw2rw7w1w5g3k9x8q4z2n6m0p1c7vd-gnome-text-editor-51.0/share/flatnix/org.gnome.TextEditor.closure",
  "hostClosures": { "index": ["/etc/flatnix/host.json"], "fallback": "nix-store" },
  "seccomp": { "filtersDir": "/nix/store/7xq0m3c9d2l5k8r1v4n6w0z3y7h2g5pa-flatnix-seccomp-filters" },
  "tools": {
    "bwrap": "/nix/store/dk88liwfgr1c3zgv1ic54kd01x58if5q-bubblewrap-0.13.1/bin/bwrap",
    "xdgDbusProxy": "/nix/store/wq824bdv7knz4k2y8db8nf1hsdgz3q4y-xdg-dbus-proxy-0.1.9/bin/xdg-dbus-proxy",
    "waylandSecurityContext": "builtin",
    "nixStore": "/run/current-system/sw/bin/nix-store",
    "gpgconf": "/run/current-system/sw/bin/gpgconf"
  },
  "fhs": {
    "binSh": "/nix/store/f2vx9dwv62pmwpz26nsv94kq5jb7b3gp-bash-interactive-5.3p20/bin/sh",
    "usrBinEnv": "/nix/store/g57zg1bh6jvpzvzdpn0x6dlkcdfh55wm-coreutils-9.12/bin/env"
  },
  "flatpakInfo": {
    "runtime": "runtime/org.flatnix.Platform/x86_64/26.11",
    "branch": "stable",
    "arch": "x86_64",
    "flatpakVersion": "1.18.6"
  },
  "options": {
    "readOnlyRoot": true,
    "waylandSecurityContext": "auto",
    "systemdScope": true,
    "documentPortal": true,
    "a11yBus": true,
    "runtimeOverrides": false,
    "hostTheming": true,
    "x11": "wayland-preferred",
    "landlock": "auto",
    "extraEnvPassthrough": []
  }
}
```

## Example 2: swayimg (unmatched) with the strict profile

swayimg has no metainfo. `swayimg.desktop` qualifies, because it has
`MimeType=` next to `NoDisplay=true`. Its name is not a valid reverse-DNS
ID and is neither in the Flathub database nor in the alias table. So the
builder
synthesises the app ID `org.flatnix.swayimg`, applies the strict profile's
context and generates the hidden alias `org.flatnix.swayimg.desktop`.

With the strict profile the app sees no host files. Files passed through
`%F` reach it through the document portal (`--file-forwarding`).

File: [`docs/examples/org.flatnix.swayimg.profile.json`](examples/org.flatnix.swayimg.profile.json).

```json
{
  "schemaVersion": 1,
  "appId": "org.flatnix.swayimg",
  "match": {
    "source": "strict",
    "method": "synthesized",
    "package": {
      "name": "swayimg-5.7",
      "pname": "swayimg",
      "version": "5.7",
      "outputs": { "out": "/nix/store/ww1a1614pp4z7iq0lhbbxjf0cgpzzrgc-swayimg-5.7" },
      "owner": "/nix/store/ww1a1614pp4z7iq0lhbbxjf0cgpzzrgc-swayimg-5.7"
    },
    "desktopFiles": ["swayimg.desktop"],
    "alias": "org.flatnix.swayimg.desktop",
    "layers": ["strict"],
    "dropped": []
  },
  "command": {
    "default": ["/nix/store/ww1a1614pp4z7iq0lhbbxjf0cgpzzrgc-swayimg-5.7/bin/swayimg"],
    "path": [
      "/nix/store/ww1a1614pp4z7iq0lhbbxjf0cgpzzrgc-swayimg-5.7/bin",
      "/nix/store/s0ryk2sncfk30pcg9div4pkqizsw2cb4-flatpak-xdg-utils-1.0.6/bin",
      "/nix/store/g57zg1bh6jvpzvzdpn0x6dlkcdfh55wm-coreutils-9.12/bin",
      "/nix/store/f2vx9dwv62pmwpz26nsv94kq5jb7b3gp-bash-interactive-5.3p20/bin"
    ],
    "xdgDataDirs": ["/nix/store/ww1a1614pp4z7iq0lhbbxjf0cgpzzrgc-swayimg-5.7/share"],
    "xdgConfigDirs": ["/nix/store/ww1a1614pp4z7iq0lhbbxjf0cgpzzrgc-swayimg-5.7/etc/xdg"],
    "binaries": {
      "swayimg": "/nix/store/ww1a1614pp4z7iq0lhbbxjf0cgpzzrgc-swayimg-5.7/bin/swayimg"
    }
  },
  "permissions": {
    "context": {
      "shared": ["ipc"],
      "sockets": ["wayland", "fallback-x11"],
      "devices": ["dri"],
      "features": [],
      "filesystems": [],
      "persistent": []
    },
    "sessionBus": {},
    "systemBus": {},
    "a11yBus": {},
    "environment": {},
    "policies": {},
    "usb": {},
    "dconf": {},
    "extraBinds": []
  },
  "storeClosure": "/nix/store/3kd8w1zq9m2r7c4v6x0n5l1j8h3g2y4s-swayimg-5.7/share/flatnix/org.flatnix.swayimg.closure",
  "hostClosures": { "index": ["/etc/flatnix/host.json"], "fallback": "nix-store" },
  "seccomp": { "filtersDir": "/nix/store/7xq0m3c9d2l5k8r1v4n6w0z3y7h2g5pa-flatnix-seccomp-filters" },
  "tools": {
    "bwrap": "/nix/store/dk88liwfgr1c3zgv1ic54kd01x58if5q-bubblewrap-0.13.1/bin/bwrap",
    "xdgDbusProxy": "/nix/store/wq824bdv7knz4k2y8db8nf1hsdgz3q4y-xdg-dbus-proxy-0.1.9/bin/xdg-dbus-proxy",
    "waylandSecurityContext": "builtin",
    "nixStore": "/run/current-system/sw/bin/nix-store",
    "gpgconf": "/run/current-system/sw/bin/gpgconf"
  },
  "fhs": {
    "binSh": "/nix/store/f2vx9dwv62pmwpz26nsv94kq5jb7b3gp-bash-interactive-5.3p20/bin/sh",
    "usrBinEnv": "/nix/store/g57zg1bh6jvpzvzdpn0x6dlkcdfh55wm-coreutils-9.12/bin/env"
  },
  "flatpakInfo": {
    "runtime": "runtime/org.flatnix.Platform/x86_64/26.11",
    "branch": "stable",
    "arch": "x86_64",
    "flatpakVersion": "1.18.6"
  },
  "options": {
    "readOnlyRoot": true,
    "waylandSecurityContext": "auto",
    "systemdScope": true,
    "documentPortal": true,
    "a11yBus": true,
    "runtimeOverrides": false,
    "hostTheming": true,
    "x11": "wayland-preferred",
    "landlock": "auto",
    "extraEnvPassthrough": []
  }
}
```
