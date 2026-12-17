# flatnix `lib/`: the wrapper library

Implements `docs/architecture.md` section 5 and `docs/interfaces.md` section 4.

```nix
flatnix = import ./lib { inherit pkgs; };            # flatnix-run, seccomp-filters, database: defaults from the repo
flatnix.wrapPackage { package = pkgs.gnome-text-editor; }
flatnix.mkWrapFn { overrides = { ... }; exclude = [ ... ]; }   # for `apply = map (...)` in the modules
```

| attribute | what it is |
|---|---|
| `wrapPackage { package, appId?, permissions?, replacePermissions?, extraBinds?, environment?, envPassthrough?, policy?, force?, overrides?, options?, hostClosures?, tools? }` | the wrapper derivation (no eval-time identity rules) |
| `mkWrapFn cfg` / `wrapPackages cfg` | eval-time identity rules (non-derivation, `flatnixSkip`, already wrapped, `home-manager-path`, excludes, `apps.<pname>.enable = false`), then `wrapPackage`; propagated user-env packages are wrapped with the same function |
| `mkProfile args` | profiles only: `$out/<appId>.profile.json`, `<appId>.closure`, `manifest.json` (here at the top of `$out`) |
| `resolveAppId { package, appId?, overrides?, policy? }` | classification JSON (decision, groups, app IDs, match methods) |
| `parseFinishArgs [ "--share=network" ... ]` | the parsed context layer as JSON; the build fails on invalid strings |
| `report cfg packages` | `report.json` + `report.txt` (what the modules expose as `flatnixReport`) |
| `strictContext`, `builtinExcludes`, `mkprofile` | data / the builder package |

## Builder

`mkprofile/` is `flatnix-mkprofile`, written in Python (stdlib only). It is the
`builder` of every wrapper (`__structuredAttrs = true`, `args = [ "wrap" ]`),
so a wrapper build needs only python3. It contains:

* `context.py`: a port of Flatpak's permission code (`flatpak-context.c`,
  `flatpak-usb.c` at 7f83d9ed): finish-args parsing, metadata loading, layer
  merge and serialization. The unit tests include Flatpak's own permission
  test vectors.
* `appid.py`: app-ID resolution against the DB (architecture.md 5.2).
* `keyfile.py`: a GKeyFile-compatible editor (keeps comments, order and
  translations) and Exec parsing/quoting (`g_shell_parse_argv` rules).
* `wrap.py`: classification, grouping, permission merge, profiles, closures,
  rewriting, output mirroring (`cp -rs` semantics).
* `cli.py`: `wrap`, `classify`, `parse-finish-args`, `check-profile`, `report`.

## Data

* `data/aliases.json`: `{ byPname, byDesktopId, byBinary }` mapping nixpkgs
  names to Flathub IDs (step 4). Every target was checked to exist in the DB.
* `data/excludes.json`: `{ schemaVersion, excludes: { <pname>: <reason> } }`.
* `data/nix-overrides.json`: `{ <appId>: [ finish-args ] }`. It is currently
  empty.

The builder reads the DB files from `db/` at build time
(`share/flatnix/{flathub-permissions,desktop-id-index,flathub-permissions.meta}.json`,
schemaVersion 2 as documented in `db/README.md`). `tests/fixtures/db/` is a
small DB in the same shape, used for edge cases.

## Behaviour that refines the contract

* Grouping key: a desktop entry joins the group of its own owner **and** of
  the owner of its Exec program. Wrapper packages whose desktop file is a
  symlink into `-unwrapped`, while `bin/` holds the real wrapper script, so
  form one group.
* System-component markers are attributed per contained file, because
  symlinkJoin creates real directories. `share/polkit-1/actions` counts only
  when a policy declares `org.freedesktop.policykit.exec.path` (a pkexec
  helper). Plain authentication actions, such as Signal's, do not. A marker
  file counts only when it starts something of its owner (names its store
  path, an `Exec*=` program is one of the package's executables, or a portal
  file's `DBusName=` is a D-Bus service the package ships); others are
  listed in the manifest's `ignoredMarkers`. A system component with
  launcher entries gets a build-log warning and a `CHECK` in the report.
* Foreign-owned `bin/` entries of an aggregate that belong to no GUI group
  stay symlinks. They are recorded in the manifest's `unwrappedBins`. The
  aggregate's *own* files (bins, D-Bus services, units, desktop entries) that
  no GUI group claims form a synthesized group `org.flatnix.<pname>`; its
  closure does not follow the aggregate's references to other groups' apps.
* The manifest (classification JSON) is `nix-support/flatnix-manifest.json`
  of the primary output, not `share/flatnix/manifest.json`: `buildEnv`
  skips `nix-support/`, so two wrapped apps never collide in Home Manager's
  `home.path` (buildEnv without `ignoreCollisions`). It is also the
  build-time "already wrapped" marker, but only trusted after verification:
  every executable, desktop entry and D-Bus service that is a real file of
  that store path must go through a `flatnix-run` launcher. The eval-time
  `passthru.flatnixWrapped` is the primary check.
* Only the first output and `outputsToInstall` are built (and are inputs);
  the result's other outputs (`dev`, `devdoc`, `debug`, ...) are the
  original package's, so wrapping never fetches them.
* App-ID resolution (architecture.md 5.2, **deviation**): step 5 (unique
  heuristic) and the longest-dotted-prefix match are recorded in
  `match.heuristicCandidates` only and never adopted; the group then gets
  its own ID or a synthesized one and the strict profile. Adopting them gave
  unrelated packages another app's identity and Flathub grants (e.g. a
  binary named `drive` got `io.kapsa.drive`'s `filesystems=host` and
  `org.freedesktop.Flatpak` talk). The report flags such groups with
  `CHECK`; add an entry to `data/aliases.json` or an `appId` override.
* Desktop/metainfo ID matches (steps 2-3) need corroboration: one of the
  group's program names must equal the DB `command`, a binary the index
  lists for the app, or the ID's last component (`Database.corroborated`).
  An uncorroborated hit is a candidate only, and a Flathub ID is never taken
  as the package's own ID (step 6a).
* Host-escape grants of the Flathub entry (`context.strip_escape_grants`:
  `org.freedesktop.Flatpak`/`systemd1` on the session bus, `session-bus` and
  `system-bus` sockets, container/VM engine sockets, writable locations a
  host program runs or loads code from: start-up files, compositor, GTK,
  dconf, git/ssh/gpg configs, shell extensions, browser profiles and
  native-messaging manifests, the user's Flatpak and Steam client trees;
  docs/architecture.md 5.3) are dropped with a
  `host-escape grant` reason; `apps.<name>.permissions` can grant them back.
* An unknown filesystem mode suffix in a user override is a build error
  (Flatpak only warns and grants read-write); the DB layer keeps Flatpak's
  behaviour.
* Systemd user units (`lib/systemd/user`, `share/systemd/user`,
  `etc/xdg/systemd/user`) and their drop-ins (`<unit>.d/*.conf`): every
  command line (`Exec*=` in any section) is routed through the launcher as a
  whole (`sh -c "exec <app>"`, `env X=1 <app>` and inline host commands
  included); only `kill`/`true`/`false` from the host's bin directories stay
  unwrapped. `ExecSearchPath=` into the group is removed. A `|` (shell)
  command line drops the unit. `<unit>.wants/`, `.requires/` and `.upholds/`
  links are removed.
* Code that unsandboxed host programs load (`HOST_LOADED_TREES` in
  `wrap.py`: shell start-up and completion scripts, Qt/GTK/GIO/GStreamer and
  audio plugins, file-manager and shell extensions, PKCS#11 modules, IBus
  components, systemd generators) is removed from the wrapper for sandboxed
  groups; files of excluded members of an aggregate stay.
* D-Bus services a group cannot own are removed with a build-log warning
  and listed in the report (`CHECK`): desktop services such as
  evolution-data-server, GNOME Online Accounts, gcr and Rygel are on the
  exclude list for this reason.
* Chromium/Electron detection (`chrome-sandbox` in the package or in a store
  path a `bin/` script runs): build-log warning, `chromiumSandbox` in the
  manifest, `CHECK` in the report.
* Other launch points: KDE service menus, file-manager actions and
  contractor files are rewritten through the launcher. A final fail-closed
  sweep over small text files in `share/`, `etc/` and
  `lib/**/native-messaging-hosts` removes anything with an `Exec*=`/`TryExec=`
  line naming a sandboxed group's store path (e.g. thumbnailers with an
  absolute Exec); browser native-messaging manifests whose `"path"` is one of
  the group's bins are pointed at the wrapper script, others are removed.
  Everything removed is listed in the manifest's `swept` and the profile's
  `match.dropped`.
* Export sanitisation (architecture.md 5.4.1, `exports.py`): Flatpak's
  export rules for what a sandboxed group exports. Desktop entries,
  autostart entries and D-Bus services keep only Flatpak's allowed keys
  (strict GKeyFile parsing, canonical output), `Type` must be Application
  or Service, MIME packages lose `<magic>` and get glob weight 5, search
  providers get `DefaultDisabled=true`, KRunner plugins are filtered by
  name and bus name. Listed in the manifest's `exports`.
* Electron apps (architecture.md 8.3), with `chromiumSandbox = "disabled"`:
  a layer `nix-electron:<reason>` adds `ELECTRON_DISABLE_SANDBOX=1` after
  nix-overrides when the Flathub `base` is
  `org.electronjs.Electron2.BaseApp` (reason `base`) or a program the group
  runs is a Chromium setuid-sandbox host that reads
  `ELECTRON_DISABLE_SANDBOX` (reason `program`; engine.py, docs/spawn.md
  6.5: signatures, never names). Chromium's inner sandbox cannot start
  without user namespaces; user `environment` entries can unset it again.
* Chromium-family browsers (architecture.md 8.3), likewise: a layer
  `nix-chromium:<reason>` writes `command.extraArgs = ["--no-sandbox"]` when
  the Flathub `base` is `org.chromium.Chromium.BaseApp` or a program the
  group runs is any other Chromium setuid-sandbox host. With `zypak` the
  layer is `nix-zypak:<reason>` instead. The manifest's group fields
  `engine` (the evidence) and `innerSandboxDisabled` and a report `CHECK`
  list the rules' effect.
* FHS mode (architecture.md 5.10): for a `buildFHSEnv` package the spec
  carries `fhsEnv` (root, an eval-time init script, the `launchers`
  derivation, multiArch, the package's bwrap options). Each of the
  package's bubblewrap-script bins runs a script that sources the init and
  then runs its own `/init` instead
  (its own `runScript`; `launchers`, `mkprofile/flatnix_mkprofile/fhs.py`), the closure is the root's (no bubblewrap, no
  container-init), a multi-arch root adds the layer `nix-fhs:multiarch`
  (the manifest's `fhs.multiarchFilter` and a report `CHECK` while it is in
  effect: no socket-family filtering), and the profile's `fhs` object gets
  `rootfs`, `init`, `ldSoConf`, `glibcEtc`, `multiArch` and `dropped` (the
  package's bwrap options, never applied; any of them makes the report say
  `CHECK`). A launcher whose `/init` cannot be found (none or several in
  its bubblewrap command) fails the build (`BuildError`). `fhs.enable = false` gives passthrough reason
  `fhs-disabled`.
* 32-bit programs (docs/security-tradeoffs.md 1.3): for a non-FHS group
  whose final features have no `multiarch` grant (after the user's
  overrides, `multiarch` and `if:multiarch:*` alike), the manifest's
  `compatPrograms` lists up to eight dynamically linked 32-bit programs
  (`component.compat_program`: ELFCLASS32 of the 32-bit machine of
  `flatpakInfo.arch`, `ET_EXEC` or `ET_DYN`, with a `PT_INTERP`) among
  what the group runs (`ExecScanner.compat_programs`: its programs, the
  exec targets of its wrappers, every ELF file of those programs' own
  packages), with `cut` when there may be more; `null` when not searched.
  The report says `CHECK` when the list is not empty. Report only: the
  profile does not change.
* `env` in Exec lines: options with a separate argument (`-u`, `-C`) are
  skipped when looking for the program; `env -S` is never resolved.
* `extraBinds` destinations and `--filesystem` paths are canonicalized
  (`//`, `/./`, `/var/run` -> `/run`, `/run/user/<n>` -> `$XDG_RUNTIME_DIR`)
  before the reserved-path checks; `/run` itself is refused as a filesystem.
* User units with `Type=dbus` whose `BusName` the app may not own are dropped,
  like the matching D-Bus service files. `ExecStart=@prog argv0 …` loses the
  custom argv0.
* `/run/user` and `/run/user/<n>` themselves are refused as filesystems,
  because they contain `.flatpak` and `.dbus-proxy`.

## Tests

```sh
nix build --impure -L --expr \
  'import ./lib/tests { pkgs = (builtins.getFlake "github:NixOS/nixpkgs/<rev>").legacyPackages.x86_64-linux; }' all
python3 -I -B lib/tests/test_mkprofile.py lib/mkprofile lib/tests/fixtures/db   # unit tests only
```

By default the tests use a stub `flatnix-run` (exit 126), so they test only
the wrapper builder. Pass `flatnix-run = …` to use the real launcher.
