# flatnix profile format (schemaVersion 1)

The profile is the **only** input that a wrapper gives `flatnix-run`
(besides the command line). Only `flatnix-mkprofile wrap` writes it, to
`$out/share/flatnix/<appId>.profile.json`. `flatnix-run` reads it, and so do
`flatnix-mkprofile check-profile` and the report. The normative schema is
`launcher/profile.schema.json` (JSON Schema 2020-12). This document explains
the semantics, and where the two disagree, the schema wins for syntax and this
document wins for meaning.

Ground rules:

* **Overrides are already merged.** The launcher does not apply further
  permission layers. Every layer (Flathub DB or strict, nix-overrides,
  module `apps.*`) was merged at build time with Flatpak's
  `flatpak_context_merge` semantics (architecture.md §5.3).
* **Everything is resolved to absolute paths at build time**, except what
  depends on the host or the user and is resolved at launch: `$HOME`,
  `$XDG_RUNTIME_DIR`, xdg-user-dirs, host closures and sockets.
* Unknown keys are an error (`additionalProperties: false`). This protects
  against a launcher and generator that disagree in version. The launcher
  refuses `schemaVersion != 1`.
* The profile references store paths, and Nix's reference scanning keeps them
  alive: the original package, the tools and the seccomp filters.

## Top-level fields

| field | type | meaning |
|---|---|---|
| `schemaVersion` | `1` | format version |
| `appId` | app ID | the identity in `/.flatpak-info [Application] name`, `FLATPAK_ID`, `~/.var/app/<appId>`, the proxy's implicit `--own=<appId>.*`, the Wayland security context, the document portal `by-app/<appId>`, and the per-app `.flatpak/<appId>/` directory |
| `match` | object | provenance (§1). Informational for the launcher, except `eolRebasedFrom` |
| `command` | object | executables and search paths (§2) |
| `permissions` | object | the merged Flatpak permissions in normalized metadata form (§3) |
| `storeClosure` | path | file of store paths to `--ro-bind` (§4) |
| `hostClosures` | object | where to look up closures of host store roots (§5) |
| `seccomp` | object | `filtersDir`. The file name is derived from features (§6) |
| `tools` | object | absolute paths of host-side tools (§7) |
| `fhs` | object | targets of the `/bin/sh` and `/usr/bin/env` symlinks; FHS mode fields (§11) |
| `flatpakInfo` | object | constant `.flatpak-info` values (§8) |
| `options` | object | flatnix behaviour switches (§9) |
| `cli` | object, optional | a sandbox for a command-line tool (§10). Present only in profiles written by `flatnix-mkprofile wrap-cli` |

## 1. `match`

`source` is the base layer: `flathub` (DB entry), `strict` (strict default
context) or `empty` (`replacePermissions = true`). `method` is the resolution
step: `override | metainfo | launchable | desktop-id | alias | heuristic | own-id | synthesized`.
`heuristic` is reserved and never produced: heuristic and prefix matches,
and desktop/metainfo ID hits that the package's program names do not
corroborate, are only listed in `heuristicCandidates` (architecture.md §5.2).
`dbRef`, `dbCommit` and `dbGenerated` identify the DB record.
`eolRebasedFrom` is the ID that Flathub renamed the app from (`eolRebase`).
It is the one `match` field the launcher acts on: it moves
`~/.var/app/<eolRebasedFrom>` to `~/.var/app/<appId>` (docs/updates.md §3).
`package`
holds the original `name`, `pname`, `version`, `outputs` and `owner` (the
group owner store path, which differs from `outputs.out` for aggregates).
`desktopFiles` lists the desktop files sharing the profile, primary first.
`alias` is the name of the generated `<appId>.desktop`, or null. `layers` are
the permission layers in application order. `dropped` lists everything the
filters removed, as `{kind, value, reason}` (e.g. an `[Environment]` value
pointing into `/app`, a refused `xdg-run/.flatpak` filesystem, a Flathub
grant that lets the app run commands on the host, whose reason starts with
`host-escape grant`, or a unit's `.wants` link and host-loaded trees such as
`share/fish`).

## 2. `command`

* `default`: the argv run when `flatnix-run --profile P` has no command (the
  alias desktop file, D-Bus activation without args). `default[0]` must be in
  `storeClosure`.
* `path`: the sandbox `PATH`, in order: the group's `bin` dirs,
  `flatpak-xdg-utils/bin`, `coreutils/bin`, `bash/bin`.
* `xdgDataDirs` and `xdgConfigDirs`: leading entries. The launcher appends
  `/run/host/user-share`, `/run/host/profile-share/<n>…` and
  `/run/host/share` for data, and `/etc/xdg` for config.
* `binaries`: `$out/bin` name → original executable. This covers every
  executable entry in `bin/` and `sbin/`, including dotfiles such as
  `.foo-wrapped`. The wrapper scripts pass the original path explicitly;
  the launcher uses `binaries` only to decide where `extraArgs` apply.
* `extraArgs` (optional, at most 16): long options (`--name` or
  `--name=value`; never a positional argument or a bare `--`) that the
  launcher inserts right after the command, before the caller's arguments,
  when the resolved command is exactly one of the `binaries` values. A shell
  or helper started in the same sandbox gets the caller's arguments
  unchanged. The builder writes `["--no-sandbox"]` for Chromium-family
  browsers with `chromiumSandbox = "disabled"` (layer `nix-chromium:*`,
  architecture.md 8.3). They do not change the sandbox: the command runs
  inside it either way.
* `wrapper` (optional, at most 4): store paths in `storeClosure` that the
  launcher puts in front of the command under the same rule as `extraArgs`
  (`wrapper[0] wrapper[1..] <command> <extraArgs> <args>`); an entry
  outside the closure is refused at launch. The builder writes
  `["<zypak>/bin/flatnix-zypak-launch"]` for Chromium/Electron apps with
  `chromiumSandbox = "zypak"` (layer `nix-zypak:*`, docs/spawn.md §6.2,
  §13). Sub-instances started through Spawn never get it.

**Command acceptance rule (launcher):** the command after `--` must be an
absolute path whose store root (`/nix/store/<hash>-<name>`) is in
`storeClosure`. Bare names are resolved against `command.path`. Anything else
is refused (exit 125), except with the probe hook (interfaces.md §2.4).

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
  "sessionBus": { "org.gtk.vfs.*": "talk" },      // see | talk | own  ("none" never appears after merge)
  "systemBus":  { },
  "a11yBus":    { },                              // [Accessibility Bus Policy]
  "environment": { "ELECTRON_TRASH": "gio", "GTK_MODULES": null },   // null = unset
  "policies":   { "Tracker3": { "dbus": ["Music"] } },               // [Policy <subsystem>] key=v1;v2;
  "usb":        { "enumerable-devices": ["all"] },                    // [USB Devices]
  "dconf":      { "migrate-path": "/org/gnome/foo/" },               // [X-DConf]
  "extraBinds": [ { "src": "~/Games", "dest": "~/Games", "mode": "rw", "optional": true } ]
}
```

Semantics are those of `flatpak-context.c` at the pinned commit. The launcher
contains a port and must not reinterpret them:

* **Conditional entries** `if:<perm>:<cond>` (cond optionally `!`-negated) are
  kept and evaluated at launch: `true` true, `false` false,
  `has-input-device` true, `has-usb-device` true, `has-wayland` live check,
  `has-usb-portal` live check. A permission is granted if it is listed
  unconditionally or any of its conditions is true. `fallback-x11` is
  translated as Flatpak does (`x11` if `!has-wayland`).
* **Negations** do not appear after merging, except in `filesystems`, where
  `!path` (and `!host:reset`, `host-reset`) keep their hide/reset meaning
  (mode NONE → `--tmpfs`/`--dir`).
* **Refused filesystems** never appear: `xdg-run/{.flatpak,.flatpak-helper,.dbus-proxy,.flatnix,flatpak-info}…`
  (the schema enforces this). The launcher additionally refuses, at launch
  after realpath, any export resolving under
  `$XDG_RUNTIME_DIR/{.flatpak,.flatpak-helper,.dbus-proxy}`.
* `environment`: values from the Flathub layer that point at `/app`, `/usr`,
  `/lib*`, `/bin`, `/sbin` or `/run/host/` were dropped
  (`match.dropped`). Values from overrides are kept as given.
  `unset-environment` entries become `null`. Names are keys of
  `/.flatpak-info`'s `[Environment]`, so the launcher refuses a profile
  with a name a key file cannot hold as written (empty, `=`, `[`, `]`, a
  control character, `#` or a space at the start, a space at the end; the
  schema says the same). Flatpak would set such a variable and leave it out
  of `/.flatpak-info`; the builder refuses it already.
* `policies`, `usb` and `dconf` have no bwrap effect. They are written to
  `/.flatpak-info` for portals and GLib, so policy subsystems and keys and
  dconf keys follow the same key-file rules.
* `extraBinds` is a flatnix extension. It is not written to
  `/.flatpak-info`, so prefer `--filesystem` overrides, which portals can see.
  `src` and `dest` accept `/abs`, `~/…` and `$XDG_RUNTIME_DIR/…`. `dest`
  defaults to `src`. `mode` is `ro` (`--ro-bind`), `rw` (`--bind`) or `dev`
  (`--dev-bind`, only for `/dev/*`). `optional` selects the `-try` variants;
  `create` runs `mkdir -p` on `src` first. Forbidden destinations and
  sources are listed in architecture.md §6.11. Emitted at step M of
  architecture.md §6.3. A read-only bind whose symlinks lead into the store
  (a NixOS `environment.etc` directory) gets those store paths with their
  closures (architecture.md §6.11).

### Mapping to `/.flatpak-info`

`context` → `[Context]` keys `shared`, `sockets`, `devices`, `features`,
`filesystems` and `persistent`, plus `unset-environment` (keys of
`environment` with null values), each as `a;b;` lists in Flatpak's
serialization order (port of `flatpak_context_save_metadata(flatten=TRUE)`).
`sessionBus` → `[Session Bus Policy]`, `systemBus` → `[System Bus Policy]`,
`a11yBus` → `[Accessibility Bus Policy]`, `environment` → `[Environment]`
(null → `KEY=`), `policies` → `[Policy <s>]`, `usb` → `[USB Devices]`,
`dconf` → `[X-DConf]`. Instance keys are covered in architecture.md §6.2.

## 4. `storeClosure`

An absolute path to a text file with one store path per line, sorted and
unique. It holds the closure of the group's outputs plus the
`fhs.binSh` / `fhs.usrBinEnv` providers and `flatpak-xdg-utils`. Each line
becomes `--ro-bind P P` (in sorted order, before any other mount). The
launcher validates each line against `^/nix/store/[0-9a-df-np-sv-z]{32}-[^/]+$`
and refuses the profile on any mismatch. Paths that are missing on disk are
an error too: a garbage-collected closure means a broken install.

## 5. `hostClosures` and `host.json`

`index`: a list of index files tried in order. `~/` is expanded. Missing
files are skipped. `fallback`: `nix-store` (run `tools.nixStore -qR <root>`
and cache the result in `$XDG_RUNTIME_DIR/.flatnix/cache/v2/closures/<basename>`,
architecture.md §6.4) or
`none` (bind the root alone and warn). The NixOS module writes
`/etc/flatnix/host.json`. Home Manager standalone sets `index = [ ]` and
`fallback = "nix-store"`.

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

`closures` maps a store **root** (what `realpath` of a host path such as
`/run/opengl-driver` or `/etc/fonts` reduces to) to a closureInfo
`store-paths` file. The paths the launcher exposes, and how, are listed in
architecture.md §6.4.

## 6. `seccomp`

`filtersDir` is the output of `seccomp/filters.nix`. File name = `base` if
no flag is set, else the enabled flags in the fixed order
`devel, multiarch, bluetooth, canbus` joined by `-`, plus `.bpf`. Examples:
`devel.bpf`, `multiarch-bluetooth.bpf`. Flags come from the **evaluated**
`context.features`. A cli profile with `cli.userNamespaces` appends the
flatnix-only flag `userns` (`userns.bpf`, `devel-userns.bpf`); otherwise a
profile with `options.userNamespaces` appends the flatnix-only flag
`nsnomount` (`nsnomount.bpf`, `devel-nsnomount.bpf`: namespaces and
`chroot`, no mount syscalls). A missing file is fatal. The filters are generated for
`flatpakInfo.arch`. The launcher does not check this, but the module and lib
use matching `pkgs`.

## 7. `tools`

`bwrap`: the bwrap executable. If it is setuid, `--unshare-user --disable-userns`
is omitted (Flatpak's `flatpak_bwrap_is_unprivileged`).
`xdgDbusProxy`: the xdg-dbus-proxy executable.
`waylandSecurityContext`: `"builtin"` in v1.
`nixStore`: used only for `hostClosures.fallback = "nix-store"`; may be null.
`gpgconf`: used by the `gpg-agent` socket; may be null. A path that does not
exist is treated like null. No tool is ever looked up in `$PATH`.

## 8. `flatpakInfo`

Constant values for `/.flatpak-info`: `runtime` (e.g.
`runtime/org.flatnix.Platform/x86_64/26.11`), `branch` (`stable`), `arch`
(Flatpak arch name; also selects the seccomp arch) and `flatpakVersion`
(`pkgs.flatpak.version` at build time; written as `[Instance]
flatpak-version`).

## 9. `options`

| option | default | effect |
|---|---|---|
| `readOnlyRoot` | `true` | `--remount-ro /` last; `$HOME` mounted as `--tmpfs` when not exported |
| `waylandSecurityContext` | `"auto"` | `auto`: use it if the compositor offers it, else bind the raw socket (Flatpak). `require`: error if it is missing. `off`: always the raw socket |
| `systemdScope` | `true` | `app-flatnix-<appId>-<id>.scope`. Skipped inside `.service` cgroups |
| `documentPortal` | `true` | `by-app` doc bind and file forwarding |
| `a11yBus` | `true` | proxy the a11y bus. false gives `[Instance] no-a11y-bus=true` |
| `extraEnvPassthrough` | `[]` | host variables to copy in addition to the built-in allowlist |
| `hostTheming` | `true` (may be absent) | [+] show the host's GTK themes (system and user profiles, `$XDG_DATA_HOME/themes`, `~/.themes`), `~/.icons`, `$XDG_CONFIG_HOME/{gtk-3.0,gtk-4.0}` (over the app's own, without `bookmarks`/`servers`), `kdeglobals` and the Qt configuration that `QT_QPA_PLATFORMTHEME`/`QT_STYLE_OVERRIDE` select, read-only; sets `XCURSOR_PATH` (architecture.md 6.13). `false` = Flatpak |
| `x11` | `"flatpak"` when absent; the builder writes the effective policy (default `"wayland-preferred"`; `"flatpak"` for an app whose X11 it kept because it is an X11-only client without Wayland window code, docs/wayland-only.md 2.6) | X11 policy (docs/wayland-only.md 2): `flatpak`, `wayland-preferred` or `deny`. A profile whose `context.sockets` contradicts it (`x11` next to `wayland`, also a conditional `if:wayland:…`, without `fallback-x11` under `wayland-preferred`; any X11 under `deny`) is refused (exit 125, also `--check-profile`). The launcher applies the policy again after runtime overrides |
| `userNamespaces` | `false` (may be absent) | [+] allow user namespaces (`apps.<name>.allowUserNamespaces`, never set by the builder on its own; README "Firefox-based browsers"): no `--disable-userns`, the seccomp variant with the flatnix-only `nsnomount` flag (namespaces and `chroot`, no mount syscalls; I4 exception; `cli.userNamespaces` gets `userns` instead). Spawn requests that join the app's pid namespace (`EXPOSE_PIDS`, `SHARE_PIDS`) are refused (exit 125); the builder refuses it together with zypak. Recorded in the instance record's `seccomp` name |
| `landlock` | `"auto"` | Landlock IPC scoping (docs/wayland-only.md 3): `auto` scopes abstract unix sockets and signals when the kernel has Landlock ABI >= 6, `require` refuses to start without (exit 126), `off` never. X11 allowed with a local `DISPLAY` and `shared=network`: signals only. With `x11 = "deny"` and `shared=network`, `auto` acts as `require` |
| `dynamicLauncher` | `false` (absent when false) | [+] the session-bus proxy lets the app call `org.freedesktop.portal.DynamicLauncher` (Flatpak's `--call=org.freedesktop.portal.*=*`). `false`: every other portal interface, the standard `Properties`/`Introspectable`/`Peer` interfaces and the other portal services stay reachable, that one is refused with `AccessDenied` (architecture.md 6.7). The builder sets it from `apps.<name>.dynamicLauncher` |
| `runtimeOverrides` | `false` (may be absent) | experimental: merge `global` then `<appId>` from `/etc/flatnix/overrides` and then `$XDG_DATA_HOME/flatnix/overrides` over `permissions` at launch (`flatpak override` keyfile format; a bad file aborts). `$XDG_DATA_HOME/flatnix/overrides` is hidden from every sandbox (a tmpfs wherever an export would show it, also at the app's own `$XDG_DATA_HOME` when an `xdg-data/<sub>` grant mirrors a parent of it there) and never exported, whatever this says; an app with read-write `home` or `xdg-data` can still rename a parent and plant files (roadmap-v2.md §5, "Limit of the mask") |
| `spawn` | `"none"` (may be absent) | which `org.freedesktop.portal.Flatpak` Spawn requests this app's instances may make: `none` (every request exits 125), `sandbox` (sub-sandboxes, `flatpak-spawn --sandbox`, zypak) or `all` (also relaunches of the same app, with pressure-vessel's `usr-fd`/`app-fd`; docs/spawn.md 5.3). The builder takes it from `apps.<name>.spawn`, else `security.flatnix.spawn.defaultAccess` (default `none`), and gives apps in zypak mode at least `sandbox`; it never derives `all` from the app (Steam needs `apps.steam.spawn = "all"`). Recorded in the instance record; see docs/spawn.md 5.1 |

## 10. `cli` (sandboxes for command-line tools)

The object switches `flatnix-run` into cli mode (cli-sandbox.md §5). With
it, `appId` must be `org.flatnix.cli.<cli.name>` and `match.source` and
`match.method` are `"cli"`; without it they never are. `permissions` is the
empty base context plus the entry's grants. A launcher that does not know
the object refuses the profile (unknown key), which fails closed. Example:
[`docs/examples/org.flatnix.cli.my-agent.profile.json`](examples/org.flatnix.cli.my-agent.profile.json).

| field | type | meaning |
|---|---|---|
| `name` | `^[A-Za-z_][A-Za-z0-9_-]{0,63}$` | the entry; the private home is `~/.var/cli/<name>` |
| `home.perProject` | bool | one home per project: `~/.var/cli/<name>/by-project/<16 hex of sha256(root)>-<basename>` |
| `project.mode` | `cwd`, `path` | how the project root is found (`--project DIR` overrides) |
| `project.path` | null or absolute path | the root for mode `path` |
| `project.rootMarkers` | list of file names | mode `cwd`: the nearest ancestor of the working directory with an entry of one of these names is the root; empty = the working directory (cli-sandbox.md §5.3) |
| `project.readOnly` | list of project-relative paths | made read-only (the path, or the first component that is not a directory); a missing one becomes an empty read-only directory; a symbolic link on the way refuses the launch (cli-sandbox.md §5.4) |
| `project.readOnlyIfPresent` | list of project-relative paths, optional (default empty) | the same for paths that exist at launch; a missing one gets no mount (the module's `protectHostExecuted`, cli-sandbox.md §5.4) |
| `sessionBus` | bool | start the session-bus proxy (portals); false = no session bus at all |
| `nixStore` | `closure`, `all` | `all` binds `/nix/store` read-only as a whole (I5 exception) |
| `nixDaemon` | bool | bind `/nix/var/nix/daemon-socket` and the files of `/etc/nix` that every user can read (each at its resolved target), set `NIX_REMOTE=daemon`; needs `nixStore = "all"` (cli-sandbox.md §5.9) |
| `userNamespaces` | bool | no `--disable-userns`, seccomp variant `userns` (I4 exception) |
| `inheritPath` | bool | keep the caller's `PATH` entries that are store directories and bind their closures |
| `shell` | store path | `$SHELL` inside |
| `binds` | list of `{ src, dest?, mode (ro, rw), optional?, create?, readOnly? }` | `~/` in `src` is the real home, in `dest` the private home; `readOnly` (mode `rw`, a directory): paths relative to `src` kept read-only like `project.readOnly` (cli-sandbox.md §5.5) |

## 11. `fhs`

`binSh` and `usrBinEnv` (required) are the targets of the `/bin/sh` and
`/usr/bin/env` symlinks. The other fields exist only for `buildFHSEnv`
packages (FHS mode, architecture.md §5.10 and §6.14); with them the
launcher mounts the FHS root instead of the two symlinks:

| field | type | meaning |
|---|---|---|
| `rootfs` | store path root | the package's FHS root; requires `init` |
| `init` | store path | the init script (ldconfig into `/run/flatnix/fhs/ld.so.cache`), sourced first by the script each of the package's bubblewrap-script bins runs, which then runs that launcher's own `/init` (`/etc/profile`, `exec <runScript>`; architecture.md §5.10); requires `rootfs` |
| `ldSoConf` | array of absolute paths (≤ 64) | content of `/etc/ld.so.conf` |
| `glibcEtc` | array of `<store path>/etc` (≤ 8) | glibc directories that get a read-only tmpfs with `ld.so.conf`/`ld.so.cache` links (to the running container's `/etc`, also in a relaunch with a caller-supplied `/usr`) and their own `rpc` |
| `multiArch` | bool | the root has 32-bit libraries (informational; the seccomp variant follows `permissions`) |
| `dropped` | array of strings | the package's own bubblewrap options, never applied, with the reason (informational) |

`rootfs`, `init` and the roots of `glibcEtc` must be in `storeClosure`.

## Example 1: gnome-text-editor matched to `org.gnome.TextEditor`

The DB entry (`db/flathub-permissions.json`) is
`shared=ipc; sockets=fallback-x11;wayland; devices=dri;
filesystems=xdg-run/gvfsd;host;xdg-run/gvfs;` with session talk
`org.freedesktop.FileManager1` and `org.gtk.vfs.*`. The match comes from the
metainfo `<id>org.gnome.TextEditor</id>`. The desktop basename already equals
the app ID, so no alias is generated. The package's
`org.gnome.TextEditor.service` is exported (name == appId). File:
`docs/examples/org.gnome.TextEditor.profile.json`. The hashes of the wrapper,
seccomp and closure paths are placeholders; the package and tool paths are
real (nixpkgs 1aa1414).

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
    "x11": "wayland-preferred",
    "landlock": "auto",
    "extraEnvPassthrough": []
  }
}
```

## Example 2: swayimg (unmatched) with the strict profile

There is no metainfo. `swayimg.desktop` (`NoDisplay=true`, but it has
`MimeType=`, so it qualifies) is not a valid reverse-DNS ID and is not in the
DB or the alias table. The app ID is therefore synthesized as
`org.flatnix.swayimg`, the strict context applies, and the hidden alias
`org.flatnix.swayimg.desktop` is generated. With the strict profile the app
sees no host files. Files passed through `%F` reach it through the document
portal (`--file-forwarding`). File: `docs/examples/org.flatnix.swayimg.profile.json`.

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
    "x11": "wayland-preferred",
    "landlock": "auto",
    "extraEnvPassthrough": []
  }
}
```
