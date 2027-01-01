# flatnix `lib/`: the wrapper library

This directory implements `docs/architecture.md` section 5 and
`docs/interfaces.md` section 4.

```nix
flatnix = import ./lib { inherit pkgs; };            # flatnix-run, seccomp filters, database: defaults from the repository
flatnix.wrapPackage { package = pkgs.gnome-text-editor; }
flatnix.mkWrapFn { overrides = { ... }; exclude = [ ... ]; }   # for `apply = map (...)` in the modules
```

| Attribute | What it is |
|---|---|
| `wrapPackage { package, appId?, permissions?, replacePermissions?, extraBinds?, environment?, envPassthrough?, spawn?, chromiumSandbox?, hostTheming?, x11?, landlock?, ioUring?, dynamicLauncher?, allowUserNamespaces?, acknowledgedBroadGrants?, strictness?, ephemeral?, limits?, network?, audio?, notifyBlocked?, policy?, desktopComponents?, force?, userLauncher?, overrides?, options?, hostClosures?, tools?, chromiumSandboxDefaults?, fhs?, broadGrantsCheck?, permissionOrigins? }` | the wrapper derivation, without the evaluation-time identity rules |
| `mkWrapFn cfg`, `wrapPackages cfg` | the evaluation-time identity rules (not a derivation, `flatnixSkip` unless in `extraPackagesToWrap`, a wrapper made with this `cfg` or listed in `cfg.knownWrappers`, Home Manager's environment by the exact name `home-manager-path` or with `cfg.homeManagerPaths` by a store path in that list, excludes, `apps.<pname>.enable = false`), then `wrapPackage`. Propagated user-environment packages are wrapped with the same function |
| `mkProfile args` | the arguments of `wrapPackage`, profiles only: `$out/<appId>.profile.json`, `<appId>.closure` and `manifest.json`, at the top of `$out` |
| `resolveAppId { package, appId?, overrides?, policy? }` | the classification as JSON: decision, groups, app IDs, match methods |
| `parseFinishArgs [ "--share=network" ... ]` | the parsed context layer as JSON. The build fails on invalid strings |
| `report cfg packages` | `report.json` and `report.txt`, which the modules expose as the report (`flatnixReport`) |
| `reportWithSections cfg packages sections` | the same, with other reports appended (the NixOS report uses it for each Home Manager user) |
| `wrapCli`, `mkCliShell` | CLI sandboxes ([`docs/cli-sandbox.md`](../docs/cli-sandbox.md)) |
| `defaultChromiumSandbox` | the Chromium sandbox defaults for library users: `browsers = "unsandboxed-app"`, `electron = "disabled"`. The modules pass their own ([`docs/spawn.md`](../docs/spawn.md) 6.4) |
| `strictContext`, `builtinExcludes` | data: the strict profile's context, the built-in excludes |
| `evalSkipReason cfg p` | why `cfg` leaves `p` unwrapped (`excluded`, `builtin-exclude`, `flatnixSkip`, `disabled`, ...), or null |
| `genuineWrapper cfg p`, `isClaimedWrapper cfg p`, `isSelfOptOut cfg p` | the rules behind the modules' warnings about packages that decide their own sandbox ([`docs/security-tradeoffs.md`](../docs/security-tradeoffs.md) 5.6) |
| `mkprofile`, `build-check`, `zypak` | the wrapper builder package, the check of a finished wrapper, the zypak package |

An unknown argument, setting, option or bind field is an error
([interfaces.md section 4](../docs/interfaces.md#4-nix-library-libdefaultnix)).

## Builder

`mkprofile/` is `flatnix-mkprofile`, written in Python with the standard
library only. The `builder` of every wrapper (`flatnix-checked-wrap`,
`__structuredAttrs = true`) runs `flatnix-mkprofile wrap` and then
`flatnix-build-check`. A wrapper build needs only python3 and bash.

`buildcheck/` is `flatnix-build-check`. It reads the finished wrapper without
the builder's code and warns about everything that would start outside the
sandbox ([security-core.md 3.10](../docs/security-core.md#310-the-check-of-a-finished-wrapper)).
`flatnix-build-check ATTRS MANIFEST --list` prints what it found.

| Module | What it does |
|---|---|
| `context.py` | a port of Flatpak's permission code (`flatpak-context.c` and `flatpak-usb.c` at 7f83d9ed): finish-args parsing, metadata loading, layer merge and serialisation. The unit tests include Flatpak's own permission test vectors |
| `appid.py` | app ID resolution against the Flathub database (architecture.md 5.2) |
| `untrusted.py` | reads, resolves and prints files, names and strings from packages, whatever bytes they hold |
| `keyfile.py` | a GKeyFile-compatible editor that keeps comments, order and translations, and Exec parsing and quoting (`g_shell_parse_argv` rules) |
| `wrap.py` | classification, grouping, permission merge, profiles, closures, rewriting, output mirroring (`cp -rs` semantics) |
| `component.py` | desktop-component detection (architecture.md 5.1.1) |
| `engine.py` | Chromium and Gecko engine detection from signatures in the programs a group runs (docs/spawn.md 6.5) |
| `exports.py` | export sanitisation with Flatpak's export rules (architecture.md 5.4.1) |
| `narrowing.py` | `strictness = "narrowed"`: the grant rules of `data/narrowing.json` and their validation (docs/security-tradeoffs.md 4.14) |
| `fhs.py` | FHS mode: which program each launcher of a `buildFHSEnv` package runs (architecture.md 5.10, 6.14) |
| `wrapcli.py` | the builder of a CLI sandbox wrapper (docs/cli-sandbox.md 6.4) |
| `cli.py` | the subcommands `wrap`, `wrap-cli`, `classify`, `parse-finish-args`, `check-profile`, `report`, `cli-report` and `fhs-launchers` |

## Data

- `data/aliases.json`: `{ byPname, byDesktopId, byBinary }`, mapping
  nixpkgs names to Flathub IDs (step 4 of app ID resolution). The
  `db-consistency` check requires every target to be in the Flathub
  database. `just check-aliases` (`db/check_aliases.py`) also checks that
  no target is end of life or renamed, that every key still names a
  package, desktop file or program at the locked nixpkgs, and that the
  packages behind a key are the Flathub app. The weekly database update
  pull request includes its report. See
  [Checking the alias table](../db/README.md#checking-the-alias-table).
  A `byBinary` key is the broadest: it matches every package that
  installs that program, forks included. It belongs in the table only
  when no pname, desktop file or metainfo ID resolves the package.
- `data/excludes.json`: `{ schemaVersion, excludes: { <pname>: <reason> } }`.
- `data/nix-overrides.json`: `{ <appId>: [ finish-args ] }`, merged
  after the Flathub layer of the nixpkgs build. `com.heroicgameslauncher.hgl`
  (Heroic) gets `~/.local/share/Steam`, where Steam keeps its library.
  Other entries withhold
  grants that a database refresh added to an aliased app and that were
  not accepted for the nixpkgs build:
  `io.github.CyberTimon.RapidRAW` (RapidRAW) loses the read-only colour
  profile directories (`/var/lib/colord/icc`, `xdg-data/icc`) and talk
  access to `org.freedesktop.ColorManager` on the system bus, so the
  editor falls back to its built-in colour profiles. Add them back in
  `apps.<name>.permissions` to use system colour profiles. See
  [Refresh](../db/README.md#refresh).
- `data/narrowing.json`: `{ schemaVersion, signals, rules, kept }`, the
  grant rules of `strictness = "narrowed"`
  ([security-tradeoffs.md 4.14](../docs/security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed)).
  `rules.<grant>` names the replacements and the signal they need,
  `kept.<grant>` why a broad grant has no rule. Keyed by grant, never by
  app. The builder package installs it next to the module, and its build
  fails when the table does not validate (`narrowing.validate`).
- `data/shared-lists.json`: the lists that the builder, the launcher and the
  modules decide by, such as refused names, bind sources that are never
  bound, broad filesystems and the accepted finish-args. The launcher embeds
  the file, and the comments on `SharedLists` in `launcher/src/profile.rs`
  say what each list is for.
- `data/flatpak-proxy-rules.json`: `{ buses, busDriver }`, the
  xdg-dbus-proxy rules Flatpak gives every app whatever its metadata says
  (its own and its MPRIS names, the portals, the accessibility bus) and
  how the proxy treats calls to the bus itself. Not read by the builder:
  the app matrix uses it to tell a D-Bus denial that Flatpak's proxy makes
  too from one that only flatnix makes
  ([app-matrix.md 6](../docs/app-matrix.md#6-per-app-checks), D3).
  `tests/apps/test_appmatrix.py` checks each rule against Flatpak's
  arguments in `tests/proxy_parity.py` and flatnix's port in
  `launcher/src/run/proxy.rs`.

The builder reads the Flathub database files at build time
(`share/flatnix/{flathub-permissions,desktop-id-index,flathub-permissions.meta}.json`,
schema version 2 as documented in [`db/README.md`](../db/README.md)).
`tests/fixtures/db/` is a small database in the same shape, used for edge
cases.

## Builder behaviour in detail

### Grouping and classification

- A desktop entry joins the group of its own owner and of the owner of its
  Exec program. Wrapper packages whose desktop file is a symlink into
  `-unwrapped`, while `bin/` holds the real wrapper script, therefore form
  one group.
- System-component markers are attributed per contained file, because
  `symlinkJoin` creates real directories.
  - `share/polkit-1/actions` counts only when a policy declares
    `org.freedesktop.policykit.exec.path` (a pkexec helper). Plain
    authentication actions, such as Signal's, do not.
  - A marker file counts only when it starts something of its owner: it
    names its store path, an `Exec*=` program is one of the package's
    executables, or a portal file's `DBusName=` is a D-Bus service the
    package ships. Other marker files are listed in the manifest's
    `ignoredMarkers`.
  - A system component with launcher entries gets a build-log warning and
    a `CHECK` in the report.
- Foreign-owned `bin/` entries of an aggregate that belong to no GUI group
  stay symlinks, recorded in the manifest's `unwrappedBins`. The
  aggregate's own files (programs, D-Bus services, units, desktop entries)
  that no GUI group claims form a synthesised group `org.flatnix.<pname>`.
  Its closure does not follow the aggregate's references to other groups'
  apps.
- The manifest (the classification JSON) is
  `nix-support/flatnix-manifest.json` of the primary output, not
  `share/flatnix/manifest.json`. `buildEnv` skips `nix-support/`, so two
  wrapped apps never collide in Home Manager's `home.path` (a `buildEnv`
  without `ignoreCollisions`).
- The manifest is also the build-time "already wrapped" marker, but it is
  trusted only after a check of the package's shape: every executable,
  desktop entry and D-Bus service that is a real file of that store path
  must start a program named `flatnix-run` with a profile. The check
  cannot tell a wrapper made elsewhere from a package that ships files of
  that shape (with a `flatnix-run` of its own, or desktop entries linked
  from another package). At evaluation time `flatnixWrapped` counts only
  for a wrapper that the same `cfg` made (`genuineWrapper`), so every
  package that the builder passes through as `already-wrapped` was made
  elsewhere or forged: the manifest and the report name it
  (`foreignWrappers`, a `CHECK`), and `extraPackagesToWrap` wraps it
  ([security-tradeoffs.md 5.6](../docs/security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).
- Without `cfg.homeManagerPaths`, `mkWrapFn` leaves alone any package
  named exactly `home-manager-path`. If you install packages you do not
  trust through `mkWrapFn` without the modules, pass the store paths of
  your Home Manager environments, or `homeManagerPaths = [ ]`.
- Only the first output and `outputsToInstall` are built and are inputs.
  The result's other outputs (`dev`, `devdoc`, `debug` and others) are the
  original package's, so wrapping never fetches them.

### App ID resolution

This deviates from architecture.md 5.2:

- Step 5 (a unique heuristic match) and the longest-dotted-prefix match are
  recorded in `match.heuristicCandidates` only, never adopted. The group
  then gets its own ID or a synthesised one, and the strict profile.
  Adopting them gave unrelated packages another app's identity and Flathub
  grants: a binary named `drive` got `io.kapsa.drive`'s `filesystems=host`
  and `talk` access to `org.freedesktop.Flatpak`. The report flags such
  groups with `CHECK`. To fix one, add an entry to `data/aliases.json` or
  set `appId`.
- Matches of steps 2 to 4 need corroboration: a second of the four signals
  (`appid.SIGNALS`: `id`, `program`, `pname`, `homepage`) must name the app
  besides the one that made the hit. A program name or the pname names it
  when it equals the database's `command`, a binary the index lists for the
  app, or the ID's last component (word separators aside: `orca-slicer` is
  `OrcaSlicer`), or is a curated alias of it. The homepage names it when it
  is the app's (`Database.names_match`, `Database.homepage_matches`). These
  signals come from the same package as the ID: they stop accidental
  matches, not a package built to look like another app. An uncorroborated
  hit is only a candidate, and a Flathub ID is never taken as the package's
  own ID (step 6a).
- A match is confirmed with three signals (`appid.CONFIRMING_SIGNALS`) or an
  explicit `appId`. An unconfirmed one keeps its Flathub permissions without
  the identity-gated ones (`context.IDENTITY_GATED_FILESYSTEMS`,
  `IDENTITY_GATED_DEVICES`), which the `nix-unconfirmed-id` layer withholds
  (`wrap.py` `unconfirmed_id_layer`, the report's `CHECK`,
  docs/security-tradeoffs.md 4.11).
- Alias lookups (step 4, `appid.alias_keys`) try `<pname>@<release line>`
  first: the letters the version ends with, so `thunderbird@esr` matches
  thunderbird-esr (pname `thunderbird`, version `153.9.0esr`) and not
  thunderbird.

### Permissions

- Host-escape grants of the Flathub entry are dropped with the reason
  `host-escape grant` (`context.strip_escape_grants`, docs/architecture.md
  5.3). `apps.<name>.permissions` can grant them back. They are:
  - `org.freedesktop.Flatpak` and `org.freedesktop.systemd1` on the session
    bus
  - the `session-bus` and `system-bus` sockets, and container and VM engine
    sockets
  - writable locations a host program runs or loads code from: start-up
    files, compositor, GTK, dconf, git, ssh and gpg configuration, shell
    extensions, browser profiles and native-messaging manifests, and the
    user's Flatpak and Steam client trees
- An unknown filesystem mode suffix in a user override is a build error.
  Flatpak only warns and grants read-write. The Flathub database layer keeps
  Flatpak's behaviour.
- `extraBinds` destinations and `--filesystem` paths are canonicalised
  (`//`, `/./`, `/var/run` to `/run`, `/run/user/<n>` to
  `$XDG_RUNTIME_DIR`) before the reserved-path checks.
- `/run`, `/run/user` and `/run/user/<n>` are refused as filesystems. The
  last two contain `.flatpak` and `.dbus-proxy`.

### Launch points and exports

- Systemd user units (`lib/systemd/user`, `share/systemd/user`,
  `etc/xdg/systemd/user`) and their drop-ins (`<unit>.d/*.conf`):
  - Every command line (`Exec*=` in any section) is routed through the
    launcher as a whole, including `sh -c "exec <app>"`, `env X=1 <app>` and
    inline host commands. Only `kill`, `true` and `false` from the host's
    bin directories stay unwrapped.
  - `ExecSearchPath=` into the group is removed, and a `|` (shell) command
    line drops the unit.
  - `<unit>.wants/`, `.requires/` and `.upholds/` links are removed.
  - Units with `Type=dbus` whose `BusName` the app may not own are dropped,
    like the matching D-Bus service files.
  - `ExecStart=@prog argv0 ...` loses the custom argv0.
- Code that unsandboxed host programs load (`HOST_LOADED_TREES` in
  `wrap.py`) is removed from the wrapper for sandboxed groups: shell
  start-up and completion scripts, Qt, GTK, GIO, GStreamer and audio
  plugins, file-manager and shell extensions, PKCS#11 modules, IBus
  components, systemd generators, Vulkan and OpenXR layers and drivers,
  KWin scripts and effects, Plasma packages, Nemo actions and extensions
  and Cinnamon applets. Files of excluded members of an aggregate stay.
- Links in `bin/`, `sbin/`, `etc/`, `lib/` and `share/` that leave the
  store are removed from the wrapper for sandboxed groups
  (`plan_outside_links`): what they point at is decided after the build.
- D-Bus services a group cannot own are removed with a build-log warning
  and listed in the report (`CHECK`). Desktop services such as
  evolution-data-server, GNOME Online Accounts, gcr and Rygel are on the
  exclude list for this reason.
- KDE service menus, file-manager actions, contractor files and
  kglobalaccel components keep the keys of their format and only the
  actions that start the app, rewritten through the launcher. A file with
  no such action left is removed, and so is a kglobalaccel component not
  named after the app ID or one of its desktop IDs. Every such file of the
  package is checked, links into store paths no group claims included.
- A final fail-closed sweep goes over small text files in `share/`, `etc/`
  and `lib/**/native-messaging-hosts`. It removes anything with an `Exec*=`
  or `TryExec=` line naming a sandboxed group's store path, such as
  thumbnailers with an absolute Exec. Browser native-messaging manifests
  whose `"path"` is one of the group's programs are pointed at the wrapper
  script. Others are removed. Everything removed is listed in the manifest's
  `swept` and the profile's `match.dropped`.
- Export sanitisation (architecture.md 5.4.1, `exports.py`) applies
  Flatpak's export rules to what a sandboxed group exports. Desktop
  entries, autostart entries and D-Bus services keep only Flatpak's allowed
  keys (strict GKeyFile parsing, canonical output). `Type` must be
  `Application` or `Service`. MIME packages lose `<magic>` and get glob
  weight 5. Search providers get `DefaultDisabled=true`. KRunner plugins
  are filtered by name and bus name. The changes are listed in the
  manifest's `exports`.
- `env` in Exec lines: options with a separate argument (`-u`, `-C`) are
  skipped when looking for the program. `env -S` is never resolved.

### Chromium and Electron

- The builder looks for a `chrome-sandbox` file in the package or in a
  store path that a `bin/` script runs. A hit gives a build-log warning,
  `chromiumSandbox` in the manifest and a `CHECK` in the report.
- Electron apps (architecture.md 8.3) with `chromiumSandbox = "disabled"`:
  a layer `nix-electron:<reason>` adds `ELECTRON_DISABLE_SANDBOX=1` after
  the nix-overrides layer. The reason is `base` when the Flathub `base` is
  `org.electronjs.Electron2.BaseApp`, and `program` when a program the
  group runs is a Chromium setuid-sandbox host that reads
  `ELECTRON_DISABLE_SANDBOX` (`engine.py`, docs/spawn.md 6.5: signatures,
  never names). Chromium's inner sandbox cannot start without user
  namespaces. User `environment` entries can unset the variable again.
- Chromium-family browsers (architecture.md 8.3) work the same way: a
  layer `nix-chromium:<reason>` writes `command.extraArgs =
  ["--no-sandbox"]` when the Flathub `base` is
  `org.chromium.Chromium.BaseApp` or a program the group runs is any other
  Chromium setuid-sandbox host.
- With `zypak`, the layer is `nix-zypak:<reason>` instead.
- The manifest's group fields `engine` (the evidence) and
  `innerSandboxDisabled`, and a report `CHECK`, show the effect of these
  rules.

### FHS mode

For a `buildFHSEnv` package (architecture.md 5.10), the spec carries
`fhsEnv`: the root, an evaluation-time init script, the `launchers`
derivation, `multiArch`, and the package's bwrap options.

- Each of the package's bubblewrap-script programs runs a script that
  sources the init and then runs its own `/init` instead, which is its own
  `runScript` (`launchers`, `mkprofile/flatnix_mkprofile/fhs.py`).
- The closure is the root's, without bubblewrap and without
  container-init.
- A multi-arch root adds the layer `nix-fhs:multiarch`. While it is in
  effect, the manifest's `fhs.multiarchFilter` and a report `CHECK` say so,
  because that filter has no socket-family filtering.
- The report's multiarch line is not limited to FHS mode
  (docs/security-tradeoffs.md 1.3). Whichever layer grants `multiarch` (the
  matched Flathub entry, nix-overrides, `nix-fhs:multiarch`,
  `apps.<name>.permissions`), the group's `multiarch.from` in the manifest
  lists the layers that granted it while it is in effect
  (`wrap.multiarch_granted_by`). A `--disallow=multiarch` drops the layers
  before it. The report has one line per group that names them. It is a
  `CHECK` when a `nix-` layer granted it and a `NOTE` otherwise.
- The profile's `fhs` object gets `rootfs`, `init`, `ldSoConf`, `glibcEtc`,
  `launcherInits`, `multiArch` and `dropped`. `dropped` holds the package's
  bwrap options, which are never applied. Any of them makes the report say
  `CHECK`. `launcherInits` maps the path of each of the package's bubblewrap
  scripts to the init script that launcher runs instead
  (`fhsmode.py`, `fhs_launcher_inits`), for programs that exec a launcher by its
  path, such as a `wrapProgram` wrapper around it.
- A launcher whose `/init` cannot be found (none or several in its
  bubblewrap command) fails the build (`BuildError`).
- `fhs.enable = false` gives the passthrough reason `fhs-disabled`.
- `fhs.x11 = "declared"` adds `x11 = "declared"` to `fhsEnv` (absent for
  the default `"policy"`, so no wrapper changes without it). Under
  `wayland-preferred` and without an `apps.<name>.x11`, the FHS-mode group
  then keeps the `x11` it declares next to `wayland` without the X11
  client detection: manifest action `kept-fhs-declared`, profile
  `options.x11 = "flatpak"`, report `NOTE: X11 kept (fhs.x11 = declared)`
  (docs/security-tradeoffs.md 2.4).

### Apps with user namespaces

For a group with `apps.<name>.allowUserNamespaces`
([Firefox-based browsers](../docs/apps.md#firefox-based-browsers)), the
layer `nix-userns:pipewire` comes after nix-overrides and the generated FHS
and Chromium/Electron layers. It withholds every PipeWire socket in the
runtime directory (`xdg-run/pipewire-*`, `/run/user/<uid>/pipewire-*`,
matched by `USERNS_PIPEWIRE_SOCKET_RE`) that the layers below grant, in any
mode. User `permissions` merge after it and can grant them again.
`match.dropped`, the manifest's `userNamespacesWithheld` and a report `NOTE`
list what stays withheld. Without such a grant the layer is not added and
the profile is unchanged. The PulseAudio socket, `host` and `host-root` are
not withheld. The identity `CHECK` names them.

### 32-bit programs

For a group whose final features have no unconditional multiarch grant
(after the user's overrides), the build looks for dynamically linked
32-bit programs (docs/security-tradeoffs.md 1.3). Groups of a multi-arch
FHS root are not searched: the root grants multiarch.

- `component.compat_program` matches an ELFCLASS32 file of the 32-bit
  machine of `flatpakInfo.arch` (`COMPAT_MACHINE`), of type `ET_EXEC` or
  `ET_DYN`, with a `PT_INTERP` in the store. A loader outside the store
  (`/lib/ld-linux.so.2`) does not exist in a non-FHS sandbox or in a
  single-arch FHS root, so such a program fails in `execve()`.
- `ExecScanner.compat_programs` searches the group's programs, the exec
  targets of its wrappers, and every ELF file of those programs' own
  packages.
- The manifest's `compatPrograms` lists up to eight of them, with `cut`
  when there may be more, and `onlyIf` (the conditions) when multiarch is
  granted only by `if:multiarch:<cond>`. It is `null` when no search ran.
- The report says `CHECK: <path> is a 32-bit program: ...` for each of them
  (`cli.compat_checks`), and one `NOTE` when the list is not empty and
  `cut` is set. The profile does not change, and nothing is said when the
  list is empty.
- The search uses the bounds of the other program scans: at most
  `MAX_WINDOW_FILES` files, `MAX_PLUGINS` files and `OWN_DEPTH`
  directories per package, `MAX_CHAIN` wrapper hops, and `FOLLOW_MAX`
  store paths per wrapper. Each bound sets `cut`.

## Tests

```sh
nix build --impure -L --expr \
  'import ./lib/tests { pkgs = (builtins.getFlake "github:NixOS/nixpkgs/<rev>").legacyPackages.x86_64-linux; }' all
python3 -I -B lib/tests/test_mkprofile.py lib/mkprofile lib/tests/fixtures/db db/flathub-permissions.json   # unit tests only (just unit-lib)
```

By default the suite uses a stub `flatnix-run` that exits with status 126,
so it tests only the wrapper builder. Pass `flatnix-run = ...` to use the
real launcher. The flake check `lib-tests` does.
