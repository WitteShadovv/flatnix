# flatnix component interfaces

This document lists the names, command lines, file layouts and option types
that flatnix's components use to talk to each other. See
[`architecture.md`](architecture.md) for the design decisions and
[`profile-schema.md`](profile-schema.md) for the profile format.

## 1. Files and ownership

```text
flake.nix                         packages, lib, modules, overlay, apps, checks, devShells, formatter
justfile                          development tasks (CONTRIBUTING.md)
LICENSE                           GPL-3.0 full text (flatnix is GPL-3.0-or-later)
launcher/                         Cargo package, crate "flatnix"
  Cargo.toml  Cargo.lock          (Cargo.lock committed; package.nix uses cargoLock.lockFile)
  package.nix                     { lib, rustPlatform, withProbeHook ? false } -> bin/flatnix-run, bin/flatnix-spawn, bin/flatpak-shim, bin/flatnix, bin/flatnix-permissions-diff, bin/flatnix-profile-tool
  profile.schema.json             normative profile schema
  src/lib.rs  src/dbus.rs  src/keyfile.rs  src/profile.rs  src/util.rs
  src/context/                    port of flatpak-context.c: parse, merge, evaluate, serialise; finish-args parser
  src/run/                        instance, bwrap argv, host closures, exports, proxy, Wayland, X11, sockets, portal, env
  src/run/base.rs                 what a launch and a sub-sandbox have in common
  src/run/sub.rs                  sandbox-mode sub-instances (spawn.md 5.2)
  src/run/covered.rs              what an app's settings cover is not in its sub-sandboxes (spawn.md 5.4)
  src/run/notice.rs               the first-start, failed-start and lost-files notices, rate-limited (troubleshooting.md)
  src/run/userdirs.rs             which user directories an app may write to and does not get (troubleshooting.md)
  src/spawn/                      flatnix-spawn: request grammar, env-fd, identity, narrowing, exposes, instance records
  src/overrides.rs                runtime permission overrides (roadmap-v2.md section 5)
  src/shim.rs  src/gshell.rs      the `flatpak` shim and its port of g_shell_parse_argv (architecture.md §6.15)
  src/deferred.rs                 apps that a launcher sandboxes at their first start, for the shim and `flatnix` (architecture.md §6.15)
  src/bin/flatnix-run.rs
  src/bin/flatnix-spawn.rs        flatpak-portal's FLATPAK program (§6.1)
  src/bin/flatpak-shim.rs
  src/inspect.rs  src/bin/flatnix.rs  `flatnix list/info/report/check`, and the shim's `flatpak list/info`; package and program names for app IDs, "did you mean"
  src/imperative.rs               `flatnix run`: the installable, the nix calls, the check that the program is sandboxed
  src/doctor.rs                   `flatnix doctor`: the host checks, each against a faked host in doctor_tests.rs
  src/cves.rs                     `flatnix cves`: vulnix per app closure, grouping and output (docs/cves.md)
  src/permview.rs                 `flatnix permissions`: each permission's layer, the revoking finish-args, the --nix list
  src/bin/flatnix-profile-tool.rs debugging: parse-finish-args and check-profile through the Rust code
  tests/spawn_cli.rs              flatnix-spawn pass-through and refusals, run as a program
  tests/shim_cli.rs               the shim's dispatch, pass-through and refusals, run as a program
  tests/deferred_cli.rs           `flatnix list/info` and the shim for an app before and after its first start, with a fake nix-instantiate
  tests/run_info_cli.rs           --show-permissions and --file-access, run as a program
  tests/flatnix_check_cli.rs      `flatnix check` with a fake store, PATH and XDG_DATA_DIRS
  tests/doctor_cli.rs             `flatnix doctor`'s arguments, output and exit status, without a session
  tests/cves_cli.rs               `flatnix cves` with a fake store and a fake vulnix
  tests/flatnix_run_cli.rs        `flatnix run` with a fake nix and a fake store
  tests/permissions_cli.rs        `flatnix permissions`: an indexed profile in a fake store, override files at launch
  tests/names_cli.rs              `flatnix` by package or program name, "did you mean", `<command> --help`
  fuzz/                           cargo-fuzz targets for the parsers (launcher/fuzz/README.md)
lib/default.nix                   the Nix library (section 4)
lib/wrapPackage.nix               the wrapper derivation and the eval-time rules
lib/app-options.nix               the options of an `apps.<name>` entry and how two entries merge
lib/unknown-names.nix             the messages for option names that the library does not know
lib/wrapCli.nix                   CLI sandbox wrappers (cli-sandbox.md)
lib/imperative-run.nix            what `flatnix run` evaluates (the modules apply it to their settings)
lib/cli-host-executed.nix         default of the CLI sandbox option protectHostExecuted
lib/mkprofile/                    flatnix-mkprofile, the build-time wrapper builder (Python, stdlib only)
lib/buildcheck/                   flatnix-build-check, the check of a finished wrapper (security-core.md 3.10)
lib/data/aliases.json             curated nixpkgs -> Flathub app ID table
lib/data/excludes.json            built-in excluded pnames, each with a reason
lib/data/nix-overrides.json       app ID -> extra finish-args for nixpkgs builds
lib/data/shared-lists.json        security lists that the builder, the launcher and the modules use
lib/tests/                        wrapper builder test suite (check lib-tests)
modules/common-options.nix        option declarations, shared by the NixOS and Home Manager modules
modules/wrap.nix                  wrap function, shared
modules/findings.nix              what the package lists say about a configuration, for the warnings
modules/updates.nix               age of the Flathub database and changes against a permission baseline
modules/diagnostics.nix           the warnings and assertions that both modules have in common
modules/spawn.nix                 Spawn wiring: config JSON, flatnix-spawn program, portal unit and D-Bus file
modules/flatpak-shim.nix          the `flatpak` shim, shared
modules/app-index.nix  app-index.py   the app index (app ID -> profile) for the shim and flatnix-migrate
                                  and the list of apps that a launcher fetches, for flatnix-migrate
modules/cli.nix                   security.flatnix.cli.* (CLI sandboxes), shared
modules/nixos.nix                 NixOS module
modules/home-manager.nix          Home Manager module
modules/options-doc.nix           rendered option documentation (packages.options-doc)
seccomp/                          Flatpak seccomp filter generator and the 16 filters
db/                               Flathub database, scraper, refresh script
zypak/                            zypak and flatnix's entry into it (spawn.md §6)
migrate/                          flatnix-migrate: copies existing app data into ~/.var/app/<appId>
nix/                              development shells
scripts/                          CI helper scripts
tests/default.nix                 VM tests and the Home Manager checks, merged into checks
tests/flake-checks.nix            the other integration checks
tests/home-manager.nix            checks with the real Home Manager
tests/vm/                         NixOS VM tests
tests/probe/                      sandbox probe and the differential harness
```

## 2. `flatnix-run` CLI

```text
flatnix-run --profile <profile.json> [--file-forwarding] [--project <dir>] [--ephemeral] [--] [<cmd> [<arg>...]]
flatnix-run --ephemeral [--] <appId> [<arg>...]
flatnix-run --profile <profile.json> --print-bwrap-args[=lines|json] [--with-proxy] [--] [<cmd> [<arg>...]]
flatnix-run --show-permissions [--file-access <path>] (--profile <profile.json> | <appId>)
flatnix-run --file-access <path> (--profile <profile.json> | <appId>)
flatnix-run --check-profile <profile.json>...
flatnix-run --version | --help
```

`--profile` is required, except with `--show-permissions`, `--file-access`
and `--ephemeral`. Without a `<cmd>`, the launcher runs
`profile.command.default`. A `<cmd>` without `/` is looked up in
`command.path`. The command must pass the acceptance rule in
[profile-schema.md §2](profile-schema.md#2-command).

`--file-forwarding` works as in `flatpak run --file-forwarding`. The
arguments between `@@` and `@@` are local paths. Those between `@@u` and
`@@` are URIs, and only `file://` URIs are forwarded. The launcher exports
them through the document portal unless the sandbox already sees them, and
removes the markers. Without the flag, `@@` arguments are passed through
literally, as Flatpak does.

`--project <dir>` overrides the profile's project rule for this launch
(relative to the working directory). The C1 refusals still apply.
`flatnix-shell DIR` passes it. It is accepted only for CLI profiles, which
have a `cli` object
([cli-sandbox.md §6.3](cli-sandbox.md#63-launcher-command-line)). For any
other profile the launcher exits with 125.

`--ephemeral` gives this launch a fresh, empty `~/.var/app/<appId>` that
is deleted when the instance exits. The profile option `options.ephemeral`
does the same for every launch
([configuration.md, "Ephemeral runs"](configuration.md#ephemeral-runs)).
Without `--profile`, the first argument is an app ID, looked up as for
`--show-permissions`. The remaining arguments follow the profile's
`command.default`. CLI profiles refuse it (125). An ephemeral and a normal
instance of the same app cannot run at the same time. The second launch
exits with 125.

`--show-permissions` prints the effective permissions on stdout as a key
file, in the format of `flatpak info --show-permissions`. The launcher
uses the same code as a launch. It applies the profile, then the runtime
overrides (when enabled), the restrictions of Flatpak's override files and
the X11 policy.

`--file-access <path>` prints `hidden`, `read-only` or `read-write` like
`flatpak info --file-access`. Relative paths start from the working
directory. CLI profiles are refused. With both options, the permissions
come first.

Both options take the app from `--profile` or from an app ID. The launcher
looks an app ID up as `flatnix/<appId>.profile.json` in `$XDG_DATA_DIRS`
and `/run/current-system/sw/share`. If no directory has one, it takes the
`flatnix/<appId>@*.profile.json` of the first directory that has any, when
they all hold the same sandbox. Those are the profiles of launcher entries
(architecture.md §5.1.2). The profile must resolve into the Nix store.

No other option is accepted with these two. They create nothing on the
host. A broken override file exits with 125, as it does for a launch
(architecture.md §6.11, §6.16).

### Exit status

When the launch succeeds, the exit status is the sandboxed command's.
bwrap passes it through, as 128+N if the command died of signal N. The
launcher stays running as bwrap's parent and returns only when the sandbox
has exited. It forwards SIGTERM, SIGINT, SIGHUP and the other job-control
signals to the sandbox's process group and hands it the terminal
(architecture.md §6.12).

Launcher errors before exec:

| status | meaning |
|---|---|
| 125 | profile, command-line or validation error, including a refused command |
| 126 | setup failure: D-Bus proxy, instance directory, bwrap missing |
| 127 | command not found |
| 141 | stdout is a closed pipe (128 + SIGPIPE, no message). Only for `--help`, `--version`, `--check-profile`, `--show-permissions`, `--file-access` and `--print-bwrap-args` |
| 1 | the same modes: another stdout write error, such as a full disk (message `stdout: <error>`) |

Messages go to stderr with the prefix `flatnix-run: `, or
`flatnix-run[<appId>]: ` once the profile is loaded.

Before the launch, the launcher checks the arguments after the command. An
existing host file or directory that the sandbox will not see gets one
line on stderr. The path may be absolute or relative to the working
directory:

`flatnix-run[<appId>]: <path> is not visible in the sandbox. Open it via
the desktop entry or file chooser, or grant apps.<name>.permissions = [
"--filesystem=<dir>:ro" ]`

`<dir>` is the file's directory, or the file itself when it is directly in
the home directory. The launch goes on. There is no such line with
`--file-forwarding`, for CLI profiles, or for paths no permission can
expose (`/usr`, `/etc`, the Nix store).

### 2.1 Environment read by the launcher

- `XDG_RUNTIME_DIR` (required), `HOME`, `TZ` and
  `XDG_{DATA,CONFIG,CACHE,STATE}_HOME`
- the host allowlist (architecture.md §6.6)
- socket inputs: `WAYLAND_DISPLAY`, `WAYLAND_SOCKET`, `DISPLAY`,
  `XAUTHORITY`, `PULSE_SERVER`, `PULSE_CLIENTCONFIG`, `PULSE_RUNTIME_PATH`,
  `SSH_AUTH_SOCK`, `PCSCLITE_CSOCK_NAME`, `CUPS_SERVER`,
  `DBUS_SESSION_BUS_ADDRESS`, `DBUS_SYSTEM_BUS_ADDRESS`,
  `AT_SPI_BUS_ADDRESS`
- the flatnix variables below

| variable | effect |
|---|---|
| `FLATNIX_DEBUG=1` | log every decision and the final argv to stderr, each line with the milliseconds since start-up. Any value other than empty, `0`, `false`, `no` or `off` turns it on |
| `FLATNIX_LOG_DBUS=session,system,a11y` | add `--log` for those buses on the proxy (as `flatpak run --log-*-bus`) |
| `FLATNIX_AUDIT=1` | audit mode. The session bus proxy logs into a pipe the launcher reads. At exit the launcher prints on stderr the permission lines that would have allowed what the proxy refused. It grants nothing and writes nothing. With it, `FLATNIX_LOG_DBUS` logs only the session bus ([troubleshooting.md](troubleshooting.md#audit-mode)) |
| `FLATNIX_PROBE`, `FLATNIX_PROBE_DIR` | probe hook, only in `withProbeHook` builds (§2.4) |

No other `FLATNIX_*` variable changes behaviour. No environment variable
weakens the sandbox.

The launcher creates Unix sockets under the resolved `XDG_RUNTIME_DIR` with
Flatpak's names: `.dbus-proxy/{session,system,a11y}-bus-proxy-XXXXXX` and
`.flatpak/wl/wayland-XXXXXX` (Wayland security context). Each path must fit
in `sun_path` (at most 107 bytes), because xdg-dbus-proxy would truncate a
longer one. If one does not fit, the launcher exits with 126 and names the
path before it starts any proxy or listener. `--print-bwrap-args` does the
same. For Wayland the check applies whenever a security context would be
used (`waylandSecurityContext` is `auto` or `require` and the compositor
offers the manager). So `auto` does not silently drop Wayland.

### 2.2 `--print-bwrap-args`

`--print-bwrap-args` is a dry run. It creates no directories, files,
processes, scope or security context. It only makes read-only host
queries: stat, realpath, reading the profile and closures, the Wayland
registry and the D-Bus lookups `Documents.GetMountPoint` and
`RequestSession`.

It prints the app's bwrap argv: `bwrap` (argv[0]) first, then every element
that would go into the `--args` memfd, in order, then `--` and the command.

- Format `lines` (the default) prints one argument per line, the way a
  captured `flatpak run` argv is usually listed.
- Format `json` prints
  `{"bwrap": [...], "proxy": [...]|null, "env": {...}, "landlock": {...}|null, "network": [...]|null}`.
  `network` is pasta's argv for an app with `options.network`
  ([configuration.md, "Network control"](configuration.md#network-control)),
  with `{userns-of-netns}` and `/proc/{child-pid}/ns/net` for the
  namespaces it joins.

If `bwrap` waits for the launcher after its last mount, the arguments have
`--file {fd:gate} /.flatnix-ready` ([architecture.md
§6.3](architecture.md#63-bwrap-argv-canonical-order)). That file is in the sandbox
then, and empty.

Values that change between runs are replaced by stable tokens:

| token | stands for |
|---|---|
| `{fd:<role>}` | an fd number, named by what it carries, for example `seccomp`, `sync`, `info`, `flatpak-info-file`, `flatpak-info-data`, `flatpak-info-proxy`, `passwd`, `group`, `hostname`, `nsswitch`, `timezone`, `container-manager`, `pkcs11-conf`, `p11-kit-trust`, `xauthority`, `pulse-config`, `font-dirs`, `fonts-conf`, `user-dirs`, `persist:<path>`, `var-cache`, `var-data`, `var-config`, `var-tmp`, `bind-<n>`, `project-ro-<n>`, `theme:<path>`, `host-theming:<name>`, `fhs-ld-so-conf`, `fhs-ld-cache`, `gate`, `resolv-conf` |
| `{instance-id}` | the allocated numeric instance ID |
| `{wayland-socket}` | `$XDG_RUNTIME_DIR/.flatpak/wl/wayland-XXXXXX` |
| `{proxy:session}`, `{proxy:system}`, `{proxy:a11y}` | proxy socket paths |

`--with-proxy` also prints the proxy's bwrap argv after a line
`----proxy----`. For a fixed host state the output is the same on every
run, so you can diff it between two runs or two versions.

### 2.3 Files the launcher creates on the host

Under `realpath($XDG_RUNTIME_DIR)/.flatpak/`:

- `<id>/{.ref,info,bwrapinfo.json,pid}`
- `<id>-private/run-environ`
- `<id>-private/app-data/` in an ephemeral run, in place of
  `~/.var/app/<appId>` (removed at exit or by the instance GC)
- `<id>-private/ldso-<n>/`, the private loader cache of a Spawn relaunch
- `<appId>/{.ref,tmp/,xdg-run/,dev-shm/}`
- `wl/wayland-XXXXXX`

Elsewhere:

- `$XDG_RUNTIME_DIR/.dbus-proxy/*-bus-proxy-XXXXXX`
- `$XDG_RUNTIME_DIR/app/<appId>/`
- the instance record `$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`
  ([spawn.md §3.2](spawn.md#32-instance-record)). It is removed at exit,
  and the instance GC removes stale ones.
- the lock file `$XDG_RUNTIME_DIR/.flatnix/instances/.lock`, which
  flatnix-spawn uses to count live sub-instances
- `~/.var/app/<appId>/{data,cache,cache/fontconfig,cache/tmp,config,.local/state}`
  (not in an ephemeral run)
- the host-closure cache `$XDG_RUNTIME_DIR/.flatnix/cache/v2/{closures,farms}/*`
  (architecture.md §6.4), with directories 0700 and files 0600
- the record of an app's last failed start,
  `$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log` (0600)
- `$XDG_RUNTIME_DIR/.flatnix/notices/`, which records when a notice was last
  shown
- `$XDG_RUNTIME_DIR/.flatnix/x11tcp/`, which records the warnings about X
  servers on TCP that CLI sandboxes showed in this session

`$XDG_STATE_HOME/flatnix/mount-points/<appId>` (0600) records the empty mount
points the launcher created in the app's own directory, so that a later launch
can remove them ([cli-sandbox.md §9.4](cli-sandbox.md#94-mount-points-on-the-host)).

`flatnix cves`, when turned on and run, has vulnix keep its cache in
`realpath($XDG_RUNTIME_DIR)/.flatnix/vulnix/` (0700, docs/cves.md).

A CLI sandbox has its private home in `~/.var/cli/<name>`, or below
`~/.var/cli/<name>/by-project/` with one home per project. The launcher also
creates the directories of grants and binds with `:create`.

The launcher creates nothing else. It never writes inside
`~/.local/share/flatpak` or any Flatpak installation, and it never writes
override files.

### 2.4 Probe hook (`withProbeHook = true` builds only)

The Cargo feature `probe-hook` is off in `packages.flatnix-run` and on in
`packages.flatnix-run-probe`. If it is compiled in and `FLATNIX_PROBE` is
set:

- `FLATNIX_PROBE` must be an absolute path to a regular executable file,
  and `FLATNIX_PROBE_DIR` must be its parent directory. Otherwise the
  launcher exits with 125.
- `--ro-bind $FLATNIX_PROBE_DIR $FLATNIX_PROBE_DIR` is added at step M
  (architecture.md §6.3). It is not recorded in `/.flatpak-info`
  (`compare.py` normalises `meta.probe_dir`).
- The command acceptance rule also accepts exactly `$FLATNIX_PROBE`.
- `PROBE_*` host variables are passed through.

Use it with the harness in [`tests/probe/README.md`](../tests/probe/README.md):

```sh
FLATNIX_RUN=<flatnix-run-probe>/bin/flatnix-run tests/probe/run-flatnix.sh <wrapper> [<appId>] > flatnix-<appId>.json
```

`<wrapper>` is a `wrapPackage` output or a profile JSON. `--raw CMD...`
keeps the token mode with `{probe}`, `{probedir}` and `{hostns}`.

## 3. `flatnix-mkprofile` CLI (build time)

`flatnix-mkprofile` is the Python program in `lib/mkprofile`
(`packages.<system>.mkprofile`). It needs only `python3` and its standard
library.

```text
flatnix-mkprofile wrap [--manifest FILE]   # reads $NIX_ATTRS_JSON_FILE (structured attrs), writes all outputs
                                  # and a copy of the manifest to FILE
flatnix-mkprofile wrap-cli        # builder of a CLI sandbox wrapper (cli-sandbox.md 6.4), $NIX_ATTRS_JSON_FILE
flatnix-mkprofile classify  --attrs <attrs.json>        # prints the classification JSON, writes no outputs
flatnix-mkprofile parse-finish-args [--] <arg>...       # prints a context layer as JSON, exit 2 on invalid args
flatnix-mkprofile check-profile [--schema S] <profile.json>...   # semantic validation, plus JSON Schema if available
flatnix-mkprofile report          # builder of the report derivation ($NIX_ATTRS_JSON_FILE)
flatnix-mkprofile cli-report      # builder of the CLI report section (cli-sandbox.md 6.1), $NIX_ATTRS_JSON_FILE
flatnix-mkprofile fhs-launchers --rootfs R --init I --shell S --out O [--given-init G] -- <output>...
                                  # FHS mode: $out/bin/<name> per launcher and launchers.json (architecture.md 5.10)
```

The launcher package also ships `flatnix-profile-tool`. It has
`parse-finish-args` and `check-profile` from the Rust code. Its
`check-profile` also checks that every `command.path` entry is in the
closure and that every seccomp variant the profile can select exists. It
never writes profiles.

`wrap` is the only step of the wrapper derivation that writes outputs. The
derivation's builder is the script `flatnix-checked-wrap`. It runs `wrap` and
then `flatnix-build-check`, which only reads
([security-core.md 3.10](security-core.md#310-the-check-of-a-finished-wrapper)).
`wrap` reads the derivation attributes of §4.1 from `$NIX_ATTRS_JSON_FILE`
and writes every output itself. An output is a directory. For a passthrough decision it is a symlink to the original
output.

A file name or string from a package can hold bytes that are not UTF-8. The
profile, the manifest and `report.json` have the text `\udcXX` for such a byte.
`report.txt` and the build log print it the same way, and they escape line
breaks and other control characters. They put a name with spaces or parentheses
in quotes.

### Classification JSON

`classify` prints this JSON. The wrapper's primary output has it as
`nix-support/flatnix-manifest.json`. §6.4 lists the fields that Spawn,
zypak and FHS mode add.

```jsonc
{
  "schemaVersion": 1,
  "package": "gnome-text-editor-51.0",
  "decision": "wrapped",              // wrapped | passthrough
  "reason": null,                     // passthrough: no-gui-entry | system-component:<marker> | desktop-component | unmatched (defaultPolicy=unsandboxed) | excluded | already-wrapped
                                      //   | user-launcher | fhs-disabled | launcher:<reason of the target> (launcher-only packages, architecture.md 5.1.2)
                                      // report rows (§5 flatnixReport) also: not-wrapped (left out at eval time; reason: not-a-derivation
                                      //   | flatnixSkip | already-wrapped | home-manager-path | excluded | builtin-exclude | disabled)
                                      //   | error (classification failed; reason: the build error)
  "groups": [ {
      "appId": "org.gnome.TextEditor", "method": "metainfo", "source": "flathub",
      "owner": "/nix/store/...-gnome-text-editor-51.0",
      "profile": "share/flatnix/org.gnome.TextEditor.profile.json",
      "closure": "share/flatnix/org.gnome.TextEditor.closure",
      "desktopFiles": ["org.gnome.TextEditor.desktop"], "alias": null,
      "bins": ["gnome-text-editor", ".gnome-text-editor-wrapped"],
      "dbusServices": { "exported": ["org.gnome.TextEditor.service"], "removed": [] },
      "systemdUnits": [], "autostart": [],
      "heuristicCandidates": [],       // recorded only, never adopted (architecture.md 5.2),
                                       // including uncorroborated desktop/metainfo ID hits
      "ownIdVariants": [],             // the package's own IDs that differ from appId only in case, granted
                                       // --own-name=<ID>.* (layer nix-own-id:<ID>, architecture.md 5.2)
      "refusedOwnIds": [],             // own IDs refused at step 6a, with the reason: [{ id, reason }]
                                       // (report CHECK, architecture.md 5.2)
      "declaredIdsNotOwned": [],       // the package's other IDs that the profile does not let it own
                                       // (report CHECK with the --own-name grant, architecture.md 5.2)
      // "trayNameNotGranted": "<name>", the tray name a Chromium 150-152 host asks for and the profile
                                       // refuses (report NOTE, troubleshooting.md); present only when
                                       // the NOTE applies, absent otherwise
      "dependencyServices": [],        // session D-Bus services of directly linked packages that the profile
                                       // hides: [{ name, package }] (report CHECK, troubleshooting.md); needs
                                       // the reference graph, so the classification without one lists none
      "escapeGrantsDropped": [],       // host-escape grants of the Flathub entry not applied (architecture.md 5.3)
      "escapeTrayNamesKept": [],       // tray names kept from a dropped wildcard, as NAME=POLICY (architecture.md 5.3)
      "escapeGrantsKept": [],          // writable grants of the Flathub entry kept after the overrides that reach
                                       // files other programs may run code from (report NOTE,
                                       // security-tradeoffs.md 4.3)
      "broadGrants": ["host"],         // broad filesystems of the Flathub entry kept (home, host, host-os,
                                       // host-root, whole xdg-config, xdg-data, ~/.local)
                                       // after the overrides (informational, architecture.md 5.3)
      "identitySignals": ["id", "program", "pname", "homepage"],
                                       // the signals that name the Flathub match (architecture.md 5.2)
      "identityConfirmed": true,       // three signals or an explicit appId
      "identityWithheld": [],          // identity-gated grants withheld for an unconfirmed ID, as finish-args
      "identityConfirmOption": null,   // the option that confirms it, when something was withheld
                                       // (report CHECK: app ID <id> not confirmed; security-tradeoffs.md 4.11)
      "hostGrants": ["host"],          // host and host-root grants of any layer, any mode, after the overrides
                                       // (report CHECK: not meaningfully sandboxed; security-tradeoffs.md 6.2)
      "secretService": [],             // talk or own grants that reach the Secret Service or KWallet, as
                                       // "<name>=<policy>" (report NOTE; security-tradeoffs.md 4.18)
      "provenance": "unknown",         // meta.sourceProvenance as the report shows it: source (every value
                                       // fromSource), binary (any binary type) or unknown (not set, or a group
                                       // of another member package); report NOTE for a binary app with a
                                       // broad or host grant (security-tradeoffs.md 4.13)
      "sourceProvenance": null,        // the package's meta.sourceProvenance short names, e.g.
                                       // ["binaryNativeCode"]; a value that is not a lib.sourceTypes
                                       // name is recorded as ""; null: not set
      "multiarch": null,               // multiarch seccomp filter on: {"from": [layers that granted it]}, e.g.
                                       // ["flathub:com.valvesoftware.Steam", "nix-fhs:multiarch"]; no socket-family
                                       // filtering (report NOTE, or CHECK when a nix- layer granted it,
                                       // docs/security-tradeoffs.md 1.3); null: off
      "userHomeGrants": [],            // writable home grants the configuration added: [{ grant, option }]
      "runtimeDirGrants": [],          // runtime-directory grants the configuration added, host and host-root
                                       // included: [{ grant, option }]. `option` names where the grant came
                                       // from: "security.flatnix.apps.<key>.<sub>" (NixOS and Home Manager
                                       // modules), "overrides.<key>.<sub>" or "flatnix.lib.wrapPackage argument
                                       // <sub>" (library callers), "apps.<key>.<sub>" without an origin
      "overrideDirGrants": [],         // read-write grants and extraBinds that reach ~/.local/share/flatnix/overrides
                                       // (report NOTE with runtimeOverrides on, security-tradeoffs.md 4.7)
      "innerSandboxDisabled": [],      // how the profile turns Chromium's own sandbox off: "ELECTRON_DISABLE_SANDBOX=1", "--no-sandbox" (architecture.md 8.3)
      "hostTheming": true,             // options.hostTheming of the profile (null for passthrough groups)
      "layers": ["flathub:org.gnome.TextEditor"],  // match.layers of the profile
      "launcher": false,               // entries of a launcher-only package (architecture.md 5.1.2)
      "launcherDefault": false,        // launcher entries that follow no app (the package's own identity)
      "launcherTrusted": null,         // launcher entries left alone: true if the configuration wrote them
      "launcherTargets": [],           // launcher entries left alone: store names of the packages they start
      "evidence": [],                  // launcher entries: what their Exec starts, all their Exec lines, and why
      "otherBubblewrap": [],           // entries that start another tool's bubblewrap (nixpak and similar): the
                                       // evidence; still sandboxed (report CHECK, security-tradeoffs.md 7.3)
      "urlOpener": null,               // every program is a small shell script that hands its target to xdg-open
                                       // or $BROWSER: the evidence (report NOTE instead of the unknown app's CHECK)
      "pname": "gnome-text-editor",    // the `apps.<pname>` key that applies to the group
      "spawn": "none",                 // profile options.spawn (spawn.md 5.1); null for passthrough groups
      "spawnPerApp": false,            // whether that access comes from apps.<name>.spawn
      "fhs": {                         // FHS mode only (architecture.md 5.10)
        "rootfs": "/nix/store/...-steam-run-1.0.0.87-fhsenv-rootfs", "multiArch": true,
        "dropped": ["extraBwrapArgs --bind /srv /srv: not applied: ..."],   // the package's own bwrap options, never applied
        "check": true,                 // true: any bwrap option or extraPreBwrapCmds (report CHECK)
        "multiarchFilter": true        // the root's multiarch grant is in effect: no socket-family filtering (report CHECK)
      },
      "x11": {                         // the X11 policy of this group (wayland-only.md 2.5)
        "mode": "wayland-preferred",   // the configured policy (apps.<name>.x11, else the global x11)
        "effective": "wayland-preferred", // options.x11 of the profile: "flatpak" when 2.6 or fhs.x11 kept X11
        "action": "fallback",          // none | fallback | kept-x11-only | kept-x11-client | kept-fhs-declared | denied | no-display
        "detection": {                 // only when the X11 client detection ran (wayland-only.md 2.6)
          "found": true,               // Wayland window code (xdg_wm_base) in what the app runs
          "evidence": "gnome-text-editor-51.0/bin/.gnome-text-editor-wrapped -> gtk4-4.24.1/lib/libgtk-4.so.1.2400.1",
          "programs": ["bin/gnome-text-editor"],  // what was searched
          "complete": true,            // false: a bound of the Wayland search left something out (X11 removed)
          "x11": null                  // X11-only evidence (action kept-x11-client): a wrapper that forces an X11
                                       // backend, whatever the search found: {"evidence": "bin/ppsspp -> ppsspp-sdl-1.20.4/share/ppsspp/bin/PPSSPPSDL",
                                       //  "program": "bin/ppsspp", "symbol": null, "setting": "SDL_VIDEODRIVER=x11"};
                                       // a program that sets QT_QPA_PLATFORM=xcb in its own code adds "inCode": true;
                                       // else, only after a complete search found no Wayland window code, an X11
                                       // connection call: {"evidence": "bin/xterm -> xterm-412/bin/.xterm-wrapped",
                                       //  "program": "xterm-412/bin/.xterm-wrapped", "symbol": "XtOpenApplication", "setting": null}
        },
        "userGranted": false,          // the rewritten or denied X11 came from apps.<name>.permissions
        "network": false,              // shared=network unconditionally; with landlock = off the report marks it (NOTE)
        "withNetwork": false,          // X11 kept together with shared=network (signal scope only)
        "withheldWithNetwork": false,  // X11 withheld from an app with shared=network
        "tcpWithHome": false           // ... that can also read the X cookie (home/host): a TCP X server stays usable
      },
      "compatPrograms": {              // groups without an unconditional multiarch grant, except multi-arch
        "programs": [],                // FHS roots (security-tradeoffs.md 1.3); null when not searched:
        "cut": false                   // dynamically linked 32-bit programs it runs whose loader is in the store
                                       // (at most 8; report CHECK); cut: there may be more
        // "onlyIf": ["has-wayland"]   // multiarch granted only under these conditions (--allow-if)
      },
      "landlock": "auto",              // effective options.landlock
      "ioUring": "allow",              // effective options.ioUring (null for passthrough groups)
      "dynamicLauncher": false,        // options.dynamicLauncher (null for passthrough groups)
      "ephemeral": false,              // options.ephemeral (null for passthrough groups)
      "limits": null                   // options.limits, memoryMax in bytes (null: none, or a passthrough group)
      // "passthrough": "<reason>"     // a group left alone inside a wrapped package (appId null for launcher entries)
  } ],
  "unwrappedBins": [],                // foreign bins of an aggregate that belong to no GUI group
  "unwrappedMembers": [],             // packages in this one that stay as they are: [{ package: <store path>,
                                      //  reason, files }] (excluded, already-wrapped, a passthrough group's, ...).
                                      //  files: system units, systemd hooks, native messaging hosts and
                                      //  udev rules that start a program.
                                      //  The package itself is listed if only its own app is passed through
  "systemUnits": [],                  // files in lib/systemd/system that stay and run outside the sandbox
  "udevRules": [],                    // files in lib/udev/rules.d that start a program, which runs outside the sandbox
  "leftOut": [],                      // [{ file, reason }]: system units, systemd hooks and native messaging
                                      // hosts that the wrapper does not have (security-tradeoffs.md 5.8)
  "droppedPropagated": [],
  "swept": [],                        // launch points and host-loaded trees removed (architecture.md 5.4)
  "exports": [],                      // export sanitisation (architecture.md 5.4.1):
                                      //  [{ output, file, action: "sanitised"|"removed", appId, detail }]
  "ignoredMarkers": [],               // system-component marker files that start nothing of the package
  "unsandboxedGui": [],               // passthrough system or desktop component: its qualifying desktop entries
  "chromiumSandbox": [],              // where a Chromium/Electron sandbox helper was found
  "desktopComponents": {              // architecture.md 5.1.1
    "mode": "sandboxed",            // or "unsandboxed"
    "detected": []                    // [{ owner, pname, evidence: [..], sandboxed }]; pname: the name `exclude` takes
  },
  "launcherOnly": false,              // architecture.md 5.1.2
  "foreignWrappers": []               // packages left alone as flatnix wrappers that this build did not
                                      // make: the package itself (decision passthrough, reason
                                      // already-wrapped) or members that do not start its launcher
                                      // (security-tradeoffs.md 5.6)
}
```

## 4. Nix library (`lib/default.nix`)

```nix
{ pkgs
, lib ? pkgs.lib
, flatnix-run ? pkgs.callPackage ../launcher/package.nix { }
, seccomp-filters ? pkgs.callPackage ../seccomp/filters.nix { }
, database ? pkgs.callPackage ../db { }
, mkprofile ? pkgs.buildPackages.callPackage ./mkprofile/package.nix { }
, build-check ? pkgs.buildPackages.callPackage ./buildcheck/package.nix { }
, zypak ? pkgs.callPackage ../zypak/package.nix { }
}:
{
  # Wrap one package. Returns a derivation (wrapper) or `package` itself
  # (eval-time identity rules, architecture.md 5.1).
  wrapPackage =
    { package
    , appId ? null                # force the app ID (resolution step 1)
    , permissions ? [ ]           # finish-args strings, `flatpak override` syntax (5.3)
    , replacePermissions ? false  # base layer = empty context instead of the Flathub entry or strict
    , extraBinds ? [ ]            # [ { src; dest ? src; mode ? "ro"; optional ? false; create ? false; } ]
    , environment ? { }           # attrsOf (nullOr str); null = unset
    , envPassthrough ? [ ]        # extra host variable names
    , spawn ? null                # options.spawn of this app (6.3); null: options.spawn, else none
    , chromiumSandbox ? null      # Chromium sandbox mode of this app (6.5); null: chromiumSandboxDefaults
    , hostTheming ? null          # null = options.hostTheming; bool overrides it for this package
    , x11 ? null                  # X11 policy of this app (null: options.x11)
    , landlock ? null             # Landlock scoping of this app (null: options.landlock)
    , ioUring ? null              # io_uring of this app, "allow" | "deny" (null: options.ioUring)
    , dynamicLauncher ? false     # let this app reach the DynamicLauncher portal (architecture.md 6.7)
    , allowUserNamespaces ? false # profile options.userNamespaces (docs/apps.md, "Firefox-based browsers"); opt-in only
    , acknowledgedBroadGrants ? [ ]  # broad Flathub grants accepted under broadGrantsCheck (5.2)
    , strictness ? null           # "flathub" | "narrowed" for this app (security-tradeoffs.md 4.14); opt-in only
    , ephemeral ? false           # profile options.ephemeral (configuration.md, "Ephemeral runs"); opt-in only
    , limits ? { }                # { memoryMax; cpuQuota; ioWeight; tasksMax; } -> options.limits (5.2)
    , network ? null              # "host" | "no-loopback" | "no-lan" (5.2)
    , audio ? null                # "full" | "playback-only" (5.2)
    , notifyBlocked ? null        # null: options.notifyBlocked (5.2)
    , policy ? "strict"           # "strict" | "unsandboxed": for unmatched apps
    , desktopComponents ? "sandboxed"  # or "unsandboxed" (architecture.md 5.1.1)
    , force ? false               # ignore no-gui/system-component/builtin-exclude passthrough
    , userLauncher ? false        # the caller wrote this launcher package (as security.flatnix.userLaunchers; architecture.md 5.1.2)
    , overrides ? { }             # module apps.* (attrsOf the same shape as above, keyed by pname or app ID)
    , options ? { }               # { readOnlyRoot ? true; waylandSecurityContext ? "auto"; systemdScope ? true;
                                  #   documentPortal ? true; a11yBus ? true; runtimeOverrides ? false; hostTheming ? true;
                                  #   x11 ? "wayland-preferred"; landlock ? "auto"; ioUring ? "allow"; extraEnvPassthrough ? [ ];
                                  #   dynamicLauncher ? false; spawn ? null; dconf ? false; notifyBlocked ? false; }
    , hostClosures ? { index = [ "/etc/flatnix/host.json" ]; fallback = "nix-store"; }
    , tools ? { }                 # { nixStore ? "${pkgs.nix}/bin/nix-store"; gpgconf ? "${pkgs.gnupg}/bin/gpgconf"; bwrap ? ...; xdgDbusProxy ? ...; }
    , chromiumSandboxDefaults ? { }  # { browsers ? "unsandboxed-app"; electron ? "disabled"; } (6.5)
    , fhs ? { }                   # { enable ? true; x11 ? "policy"; }: FHS mode for buildFHSEnv packages (architecture.md 5.10);
                                  #   x11 = "declared": FHS apps keep their declared X11 (security-tradeoffs.md 2.4)
    , broadGrantsCheck ? "off"    # "off" | "error" (5.1; security-tradeoffs.md 4.2)
    , permissionOrigins ? false   # record each layer's grants in the profile (security-tradeoffs.md 4.15)
    }: <derivation>;

  # What the modules use: a single-argument function suitable for `apply = map (mkWrapFn cfg)`.
  # Applies all eval-time identity rules (non-derivation, flatnixSkip, a wrapper made with this cfg,
  # home-manager-path, excludes, apps.<pname>.enable = false; architecture.md 5.1) and selects the
  # relevant `overrides` (architecture.md 5.9). Module-only keys: knownWrappers (store paths of wrappers
  # to leave alone), knownWrapFns (wrap functions whose wrappers to leave alone), homeManagerPaths (store paths of Home Manager environments; without it the exact
  # name), ownPackages (report: flatnix's own flatnixSkip packages, no selfOptOut CHECK).
  mkWrapFn =
    { overrides ? { }, policy ? "strict", desktopComponents ? "sandboxed", exclude ? [ ]
    , useBuiltinExcludes ? true, extraPackagesToWrap ? [ ], options ? { }, hostClosures ? { ... }
    , tools ? { }, fhs ? { }, chromiumSandbox ? { }, zypak ? <the zypak argument above>
    , broadGrantsCheck ? "off", strictness ? "flathub", permissionOrigins ? false
    , userLaunchers ? { paths = [ /* store paths */ ];
                        # Home Manager: what each xdg.desktopEntries.<key> says (architecture.md 5.1.2)
                        desktopEntries = { "<key>.desktop" = { exec; name; icon; path; actions = { "<action>" = exec; }; }; }; } }:
    pkg: <pkg or wrapper>;

  wrapPackages = cfg: map (mkWrapFn cfg);
  # `flatnix run` (security-tradeoffs.md 5.7): `package` wrapped with the global
  # `settings` only ({ chromiumSandbox; options; tools; hostClosures; fhs;
  # broadGrantsCheck; }, other keys ignored), no `apps` entries or excludes,
  # every program sandboxed (force), the strict policy and spec
  # `imperativeRun = true`: app ID org.flatnix.run.<pname> unless `appId`.
  wrapImperative = { package, appId ? null, settings ? { } }: <derivation>;
  # Profiles only ($out/<appId>.profile.json, <appId>.closure, manifest.json at the top of $out).
  # The arguments of wrapPackage.
  mkProfile = args: <derivation>;
  # It takes the other arguments of wrapPackage too, they change nothing here.
  resolveAppId = { package, appId ? null, overrides ? { }, policy ? "strict", desktopComponents ? "sandboxed", userLauncher ? false, force ? false }: <classification JSON derivation>;
  parseFinishArgs = [ "--share=network" ... ]: <context layer JSON derivation>;   # the build fails on invalid strings
  strictContext = { shared = [ "ipc" ]; sockets = [ "fallback-x11" "wayland" ]; devices = [ "dri" ]; features = [ ]; filesystems = [ ]; persistent = [ ]; };
  builtinExcludes = [ /* pnames from lib/data/excludes.json */ ];
  flatpakArch = "x86_64";   # Flatpak's name of the architecture, the keys of archOverrides
  defaultChromiumSandbox = { browsers = "unsandboxed-app"; electron = "disabled"; };   # library default; the modules pass their own (6.5)
  # Report derivation (builder: `flatnix-mkprofile report`): report.json and report.txt.
  report = cfg: packages: <derivation>;
  # The same, with other reports appended as sections (the NixOS report
  # appends each Home Manager user's): sections = [ { label; report = <report derivation>; } ].
  reportWithSections = cfg: packages: sections: <derivation>;
  # Why `cfg` leaves a package unwrapped: "excluded", "flatnixSkip", ...
  evalSkipReason = cfg: p: <string or null>;
  # The rules behind the modules' warnings (security-tradeoffs.md 5.6):
  # a wrapper that `cfg` made (or in cfg.knownWrappers, or made by one of
  # cfg.knownWrapFns); a package that
  # carries flatnixWrapped, is not one, and would reach the builder; a
  # flatnixSkip package that `exclude` does not list and that is not in
  # cfg.ownPackages.
  genuineWrapper = cfg: p: <bool>;
  isClaimedWrapper = cfg: p: <bool>;
  isSelfOptOut = cfg: p: <bool>;
  # A CLI sandbox (cli-sandbox.md 6.1): arguments as the module entry
  # security.flatnix.cli.<name>, plus nixPackage (put on PATH with
  # allowNixDaemon; it also runs the untrusted daemon proxy, so without it
  # the sandbox gets the host's daemon socket), hostClosures, tools and
  # options.systemdScope. Returns the
  # wrapper (hiPrio; passthru flatnixWrapped and
  # flatnixCli = { name; appId; profile; shellPath; }).
  # override / overrideAttrs / overrideDerivation (when the package has them) override the
  # original and wrap the result again with the same arguments (cli-sandbox.md, Outputs).
  wrapCli = { name, package ? null, programs ? null, ... }: <derivation>;
  # flatnix-shell for an attrset name -> wrapCli result.
  mkCliShell = { entries, default ? null }: <derivation>;
  mkprofile = <the builder package>;
  build-check = <the package that checks a finished wrapper>;
  zypak = <the zypak package>;
}
```

The flake exposes the library as `lib.mkFlatnix pkgs`, as `lib.<system>`
(instantiated with the flake's nixpkgs) and as
`lib.wrapPackage { pkgs, package, ... }`.

A name that the library does not know fails the evaluation, and the message
suggests the closest valid one. This covers arguments, the settings in `cfg`,
the options of an `overrides` entry that applies, the fields of a bind entry
and the names in `options`, `tools`, `hostClosures`, `fhs` and the Chromium
defaults. Three things are not checked:

* `wrapImperative` ignores the other `settings`, as described above.
* A key of `overrides` that matches no package is no error, because no function
  sees every package. The modules warn about such a key in `apps`.
* `wrapCli` takes every name of `options` but reads only `systemdScope`,
  `landlock` and `ioUring`.

### 4.1 Wrapper derivation attributes

The wrapper is a structured-attrs derivation that `flatnix-mkprofile wrap`
reads:

```nix
{
  name = package.name;
  pname = package.pname;           # only if the package has one
  version = package.version;       # only if the package has one
  system = pkgs.stdenv.buildPlatform.system;
  __structuredAttrs = true;
  builder = "${build-check}/bin/flatnix-checked-wrap";
  args = [ "${mkprofile}/bin/flatnix-mkprofile" "warning" ];   # or "error": what a finding of the check does
  outputs = [ first output ] ++ outputsToInstall;   # only these are built (see 4.2)
  allowSubstitutes = false; preferLocalBuild = true;
  exportReferencesGraph.closure = map (o: package.${o}) outputsToInstall
                                  ++ [ bash coreutils flatpak-xdg-utils ]
                                  ++ [ fhsEnv.rootfs fhsEnv.init fhsEnv.launchers ]   # FHS mode only
                                  ++ [ zypak ];                                       # only when an app may use zypak
  flatnix = {
    specVersion = 1;
    mode = "wrap";                 # "profile" for mkProfile, "classify" for resolveAppId and the report
    package = { name; pname; version; mainProgram; homepage;
                outputs = { out = "/nix/store/..."; ... };      # the built outputs
                otherOutputs = { dev = "/nix/store/..."; ... }; # paths only, to recognise the package's own files
                outputsToInstall = [ "out" ];
                # a launcher the configuration wrote, or null (architecture.md 5.1.2):
                # { desktopIds = null (all) | [ "<key>.desktop" ]; via = "security.flatnix.userLaunchers" | "xdg.desktopEntries.<key>";
                #   expect = null | { exec; name; icon; path; actions; } (Home Manager: what the entry must say) }
                userLauncher = null; };
    db = { permissions = "${database}/share/flatnix/flathub-permissions.json";
           runtimes = ".../flathub-runtimes.json"; desktopIndex = ".../desktop-id-index.json"; meta = ".../flathub-permissions.meta.json"; };
    data = { aliases = ./data/aliases.json; excludes = ./data/excludes.json; nixOverrides = ./data/nix-overrides.json; };
    policy = "strict"; force = false; appIdOverride = null; useBuiltinExcludes = true; exclude = [ ];
    desktopComponents = "sandboxed";   # or "unsandboxed" (architecture.md 5.1.1)
    broadGrantsCheck = "error";          # only when not "off" (security-tradeoffs.md 4.2)
    strictness = "narrowed";             # only when not "flathub" (security-tradeoffs.md 4.14)
    permissionOrigins = true;            # only when on: match.layerGrants (security-tradeoffs.md 4.15)
    overrides = { "<pname or appId>" = { appId; enable; permissions; replacePermissions; extraBinds; environment; envPassthrough;
                                         spawn; chromiumSandbox; hostTheming; x11; landlock; ioUring; dynamicLauncher; allowUserNamespaces;
                                         acknowledgedBroadGrants; strictness; ephemeral; limits; network; audio;
                                         notifyBlocked; /* these only when set */ }; };
    # local-only packages and user launchers: the other packages' `apps.<pname>` entries,
    # for the targets of launcher entries (architecture.md 5.1.2); { } otherwise
    launcherOverrides = { "<pname>" = { ... }; };
    launcher = "${flatnix-run}/bin/flatnix-run";
    shell = "${pkgs.runtimeShell}";       # shebang of bin/* scripts
    fhs = { binSh = "${bash}/bin/sh"; usrBinEnv = "${coreutils}/bin/env"; };
    # null, or for a buildFHSEnv package (architecture.md 5.10):
    fhsEnv = { disabled = false; rootfs = "${package.fhsenv}"; init = "<eval-time init script>";
               launchers = "<fhs-launchers derivation: bin/<name> per launcher, launchers.json>";
               multiArch; extraBwrapArgs = [ ... ]; extraPreBwrapCmds = "...";
               triplet = "x86_64-linux-gnu"; };   # or { disabled = true; }
    extraPath = [ "${flatpak-xdg-utils}/bin" "${coreutils}/bin" "${bash}/bin" ];
    closureRoots = [ bash coreutils flatpak-xdg-utils ];
    chromiumSandbox = { browsers; electron; };   # 6.5
    zypak = null;                                 # or { package; launch = "<zypak>/bin/flatnix-zypak-launch"; }
    propagated = [ { original; wrapped; } ];      # wrapped propagatedUserEnvPkgs (eval-time)
    profileDefaults = { hostClosures; seccomp.filtersDir = "${seccomp-filters}"; tools = { bwrap; xdgDbusProxy;
                        waylandSecurityContext = "builtin"; nixStore; gpgconf; };
                        flatpakInfo = { runtime = "runtime/org.flatnix.Platform/${arch}/${lib.trivial.release}";
                                        branch = "stable"; arch; flatpakVersion = pkgs.flatpak.version; };
                        options = { ... }; };
  };
  # merged into the result's top-level attributes, as mkDerivation does:
  # The package's passthru functions (withAddons, withPackages, ...) wrap a derivation they return again;
  # override / overrideAttrs / overrideDerivation (when the package has them) override the original and wrap
  # the result again with the same cfg, direct and force (override keeps lib.functionArgs of the original's).
  passthru = (package.passthru or { }) // <passthru functions, re-wrapping> // { unwrapped = package;
                                            flatnixWrapped = true; flatnixSpec = spec;
                                            meta = package.meta or { }; }    # outputsToInstall, priority, mainProgram, license preserved
             // { override; overrideAttrs; overrideDerivation; };
}
```


With structured attrs, `exportReferencesGraph` puts `closure` into the
attributes JSON as a list of `{path, references, ...}` objects. mkprofile
computes each group's sub-closure from it (architecture.md §5.1.4, §5.8).

### 4.2 Wrapped output layout

The wrapper derivation builds the package's first output and its
`outputsToInstall`. Each of those that contains `bin/`, `sbin/`,
`share/applications`, `share/dbus-1/services`, `lib/systemd/user`,
`share/systemd/user` or `etc/xdg/autostart` looks like this:

```text
$out/
  bin/<x>, sbin/<x>                 sh script: exec <flatnix-run> --profile <P> -- <original bin/x> "$@"
                                    (every executable entry, dotfiles included; non-executables stay symlinks)
  share/applications/<orig>.desktop rewritten copy (Exec/TryExec/Actions, X-Flatpak=<appId>, DBusActivatable rule)
  share/applications/<appId>.desktop  hidden alias (only if the primary basename differs)
  share/dbus-1/services/<name>.service  rewritten (only names == appId, prefixed "<appId>.", or owned per policy)
  lib/systemd/user/*, share/systemd/user/*, etc/xdg/systemd/user/*
                                    rewritten: every Exec*= through the launcher; <unit>.wants/ and similar links removed
  share/fish, share/bash-completion, share/zsh, etc/profile.d, lib/qt-*, lib/gtk-*, lib/gstreamer-1.0, ...
                                    removed (code that host programs load; architecture.md 5.4)
  etc/xdg/autostart/*.desktop       rewritten
  share/flatnix/<appId>.profile.json   one per group
  share/flatnix/<appId>.closure        one per group; a launcher entry that takes another app's
                                       identity: <appId>@<desktop ID>.{profile.json,closure}
                                       (architecture.md 5.1.2, rule 3)
  nix-support/flatnix-manifest.json    classification JSON (section 3), primary output only; also the
                                       "already wrapped" marker (trusted only after verification).
                                       Under nix-support/ so that buildEnv never links it (two wrapped
                                       apps in one profile do not collide)
  nix-support/propagated-user-env-packages   re-emitted (wrapped) list; omitted if empty
  everything else                   symlinks into the original output (cp -rs semantics; directories are real directories)
```

The result's other outputs (`dev`, `debug`, `doc` and so on) mirror the
original package's outputs and run nothing. They link only its
documentation, header, build-metadata and debug-symbol trees
(architecture.md §5.7). They are built only when a profile selects them.
D-Bus services, autostart entries and units use the profile of the group
that owns the file.

## 5. Module options

`modules/common-options.nix` declares the options once. The NixOS and Home
Manager modules use the same names under `security.flatnix`. §6.5 has the
options for Spawn and Chromium sandboxing.

### 5.1 Global options

| option | type | default | meaning |
|---|---|---|---|
| `enable` | bool | `false` | turn on wrapping |
| `onlyListedApps` | bool | `false` | the hooks wrap only packages whose `lib.getName` is a key of `apps` (with `enable`) or a name in `extraPackagesToWrap`. `wrapPackage` ignores it. The report has rows only for these packages and for wrappers (security-tradeoffs.md 5.9) |
| `package` | package | `pkgs.callPackage ../launcher/package.nix { }` | provides `bin/flatnix-run`, `bin/flatnix-spawn` and `bin/flatpak-shim` |
| `database` | package | `pkgs.callPackage ../db { }` | Flathub database ([`db/README.md`](../db/README.md)) |
| `seccompFilters` | package | `pkgs.callPackage ../seccomp/filters.nix { }` | the 16 Flatpak seccomp filters, plus 16 flatnix-only `userns` and 16 flatnix-only `nsnomount` variants |
| `defaultPolicy` | enum `"strict"` `"unsandboxed"` | `"strict"` | unmatched apps: strict profile, or pass through unwrapped |
| `desktopComponents` | enum `"sandboxed"` `"unsandboxed"` (`"report-only"`: deprecated name of `"sandboxed"`, warns) | `"sandboxed"` | detected desktop components (architecture.md §5.1.1): sandbox and report them, or pass them through. The report lists them either way. `exclude` exempts one |
| `userLaunchers` | list of packages | `[ ]` | launcher packages the configuration wrote (architecture.md §5.1.2), compared by store path. Home Manager adds its `xdg.desktopEntries`. In the Home Manager module the NixOS list comes first |
| `apps` | attrsOf (submodule, §5.2) | `{ }` | per-app overrides. The key is a pname (eval-time match) or an app ID (build-time match) |
| `exclude` | listOf (either str package) | `[ ]` | never wrap these. A string is a pname. A package is compared by `lib.getName` |
| `useBuiltinExcludes` | bool | `true` | apply `lib/data/excludes.json` |
| `warnBroadGrants` | bool | `false` | one informational warning that lists wrapped packages with a broad Flathub filesystem grant: `home`, `host`, `host-os`, `host-root`, or the whole `xdg-config`, `xdg-data` or `~/.local`. It uses the eval-time app ID (`apps.<pname>.appId` or a `byPname` alias) and leaves out grants that an override revokes or `acknowledgedBroadGrants` lists |
| `warnIgnoredConfig` | bool | `true` | one warning that lists configuration files a wrapped, graphical-looking app does not read. These are NixOS `environment.etc` targets below `<name>/` and Home Manager `home.file` targets below `$XDG_CONFIG_HOME/<name>/`, `$XDG_DATA_HOME/<name>/` or `.<name>/`. `<name>` is the package name, `meta.mainProgram`, the last component of an eval-time app ID or a persistent directory of its Flathub entry. A file is left out when `xdg-config/<path>`, `xdg-data/<path>`, `~/<path>` or an `extraBinds` source brings it to where the app reads it (security-tradeoffs.md 4.20) |
| `strictness` | enum `"flathub"` `"narrowed"` | `"flathub"` | `"narrowed"`: the builder replaces the broad Flathub filesystem grants that a rule of `lib/data/narrowing.json` covers. `home`, `host` and `host-root` become `xdg-documents` and `xdg-download` in the grant's mode. This applies only when the app carries the FileChooser portal's client code. It never replaces a grant of the overrides or one that `acknowledgedBroadGrants` lists (security-tradeoffs.md 4.14) |
| `broadGrantsCheck` | enum `"off"` `"error"` | `"off"` | `"error"`: the builder fails for a broad Flathub filesystem grant that survives the overrides and that no `apps.*.acknowledgedBroadGrants` of the group lists. It checks after build-time app ID resolution and skips passthrough groups (security-tradeoffs.md 4.2) |
| `permissionOrigins` | bool | `false` | record in each profile what every permission layer set (`match.layerGrants`), for `flatnix permissions`. The launcher never reads it. Changing it rebuilds every wrapper (security-tradeoffs.md 4.15) |
| `databaseMaxAgeDays` | nullOr positive int | `90` | warn when the Flathub database is more than this many days older than the nixpkgs date (`lib.trivial.versionSuffix`). It never uses the clock, even in an impure evaluation. `flatnix doctor` checks against the current date. `null` turns it off (updates.md §1) |
| `permissionChanges.onActivation` | bool | `true` | print the permission changes against the running generation on activation (updates.md §2.2) |
| `permissionChanges.baseline` | nullOr path | `null` | a permission manifest. Evaluation compares its `flathub` sections with the current database (updates.md §2.3) |
| `permissionChanges.baselineCheck` | enum `"warn"` `"error"` | `"warn"` | a difference from the baseline is a warning or a failed assertion |
| `extraPackagesToWrap` | listOf package | `[ ]` | force-wrap these and add them to `environment.systemPackages` (NixOS) or `home.packages` (Home Manager). Ignores no-gui, system-component and built-in excludes, but respects `exclude` |
| `fhs.enable` | bool | `true` | FHS mode for `buildFHSEnv` packages (architecture.md 5.10). `false` passes them through (reason `fhs-disabled`). NixOS warns when a wrapped multi-arch FHS package is installed without `hardware.graphics.enable32Bit` |
| `fhs.x11` | enum `"policy"` `"declared"` | `"policy"` | X11 for FHS-mode apps that declare both Wayland and X11. With `"declared"` they keep their X11 under `wayland-preferred` (security-tradeoffs.md 2.4) |
| `wrapServicePackages` | bool | `true` | NixOS only: also `apply` on `services.dbus.packages` (architecture.md §8.1) |
| `wrapSystemdPackages` | bool | `true` | NixOS only: also `apply` on `systemd.packages` (user units of GUI apps run sandboxed) |
| `extraHostClosureRoots` | listOf package | `[ ]` | NixOS only: extra roots precomputed into `/etc/flatnix/host.json` |
| `warnHostX11Exposure` | bool | `true` | NixOS only: one warning when the host offers X11 over TCP, which sandboxed apps with the network can reach (security-tradeoffs.md §2.2). That is `services.openssh.settings.X11Forwarding = true` with `services.openssh.enable`, or `-listen tcp` not followed by `-nolisten tcp` in `services.xserver.displayManager.xserverArgs` with `services.xserver.enable`. It appears only when flatnix wraps GUI apps, Home Manager users' apps or cli sandboxes |
| `homeManager.enable` | bool | `true` | NixOS only: add the Home Manager module to `home-manager.sharedModules` when Home Manager's NixOS module is present |
| `flatpakShim.enable` | nullOr bool | `null` | the `flatpak` shim (architecture.md §6.15). `null` means on, with two exceptions. Next to `services.flatpak.enable` on NixOS it is off. Next to a host `flatpak` under standalone Home Manager it passes every call to that `flatpak`. In both cases a warning says what that costs. Home Manager inside NixOS follows the NixOS setting |
| `flatpakShim.active` | bool, read-only | computed | whether the shim serves flatnix apps |
| `imperativeRun.enable` | bool | `false` | `flatnix run <installable>` ([configuration.md](configuration.md#running-a-package-imperatively)). NixOS then installs `/etc/flatnix/wrap.nix` and standalone Home Manager `$XDG_DATA_HOME/flatnix/wrap.nix`. The `flatnix` command's configuration names its store path as `imperativeRun`. Home Manager inside NixOS follows the NixOS setting |
| `wrapPackage` | function, read-only | the configured wrap function | for packages installed through other options, such as `services.foo.package = config.security.flatnix.wrapPackage pkgs.foo;` |
| `documentPortal` | bool | `true` | profile option: document portal mount and file forwarding |
| `a11yBus` | bool | `true` | profile option: proxy the accessibility bus (`false` = Flatpak's `no-a11y-bus`) |
| `notifyBlocked` | bool | `false` | profile `options.notifyBlocked`: a desktop notification for a refused D-Bus name ([configuration.md](configuration.md#notifications-for-refused-d-bus-names)) |
| `audio.playbackOnlyServer.enable` | bool | `true` when an app has `audio = "playback-only"` | NixOS only: the playback-only PulseAudio server ([configuration.md](configuration.md#audio-playback-only)) |
| `cves.enable` | bool | `false` | put vulnix into the `flatnix` command's configuration, which turns on `flatnix cves` (docs/cves.md). Its cache is `$XDG_RUNTIME_DIR/.flatnix/vulnix`. Home Manager inside NixOS follows the NixOS setting |
| `cves.package` | package | `pkgs.vulnix` | the vulnix `flatnix cves` runs |
| `runtimeOverrides` | bool | `false` | profile option: merge `/etc/flatnix/overrides` and `~/.local/share/flatnix/overrides` at launch ([roadmap-v2.md section 5](roadmap-v2.md#5-per-user-permission-overrides-flatpak-override-flatseal)) |
| `dconf.enable` | bool | `false` | profile `options.dconf` (absent when false): the host's dconf defaults and locks at `/etc/glib-2.0/settings` and the one-time `migrate-path` copy ([security-tradeoffs.md 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path)) |
| `hostTheming` | bool | `true` | profile option: show the host's GTK themes, `~/.themes`, `~/.icons` and toolkit configuration read-only (architecture.md 6.13) |
| `hardening.readOnlyRoot` | bool | `true` | profile `options.readOnlyRoot` |
| `hardening.ioUring` | enum `"allow"` `"deny"` | `"allow"` | profile `options.ioUring` (absent for `allow`): `deny` stacks `stacked/no-io-uring.bpf` on Flatpak's filter ([security-tradeoffs.md 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)). The report says `NOTE` |
| `wayland.securityContext` | enum `"auto"` `"require"` `"off"` | `"auto"` | profile `options.waylandSecurityContext` |
| `x11` | enum `"flatpak"` `"wayland-preferred"` `"deny"` | `"wayland-preferred"` | profile `options.x11`: the X11 policy layer (architecture.md §5.3 item 5, [wayland-only.md](wayland-only.md)) |
| `landlock` | enum `"auto"` `"require"` `"off"` | `"auto"` | profile `options.landlock`: Landlock IPC scoping (architecture.md §6.9) |
| `systemdScope` | bool | `true` | profile `options.systemdScope` |
| `hostClosureFallback` | enum `"nix-store"` `"none"` | `"nix-store"` | profile `hostClosures.fallback` |
| `tools.{bwrap,xdgDbusProxy,nixStore,gpgconf}` | nullOr str | `null` | internal: host tool paths written into profiles. `bwrap` must be a plain store path, never setuid |
| `cli` | attrsOf (submodule) | `{ }` | sandboxes for command-line tools. [cli-sandbox.md §6.1](cli-sandbox.md#61-module-options) lists the submodule's options. Independent of `enable` |
| `cliShell.default` | nullOr str | `null` | the `cli` entry that `flatnix-shell` uses without `-s` |

A wrapped multi-arch FHS package installed without
`hardware.graphics.enable32Bit` gives a warning on NixOS.

### 5.2 `apps.<name>` options

| option | type | default | meaning |
|---|---|---|---|
| `appId` | nullOr str | `null` | force the app ID (only useful when `<name>` is a pname) |
| `enable` | bool | `true` | `false` = do not wrap the package (pname key) or the app (app ID key: passthrough at build time) |
| `permissions` | listOf str | `[ ]` | finish-args (§5.3), applied in order after the Flathub database layer |
| `replacePermissions` | bool | `false` | start from an empty context instead of the Flathub entry or the strict profile |
| `extraBinds` | listOf (submodule `{ src; dest ? null; mode ? "ro" (enum ro rw dev); optional ? false; create ? false; }`) | `[ ]` | profile `permissions.extraBinds` |
| `environment` | attrsOf (nullOr str) | `{ }` | like `--env=K=V` (null = `--unset-env=K`), not filtered |
| `envPassthrough` | listOf str | `[ ]` | profile `options.extraEnvPassthrough` |
| `hostTheming` | nullOr bool | `null` | profile `options.hostTheming` for this app (`null` = the global option) |
| `x11` | nullOr (enum `"flatpak"` `"wayland-preferred"` `"deny"`) | `null` | this app's X11 policy (`null`: the global `x11`). The only way to keep raw `x11` next to `wayland` under `wayland-preferred` |
| `landlock` | nullOr (enum `"auto"` `"require"` `"off"`) | `null` | this app's Landlock scoping (`null`: the global `landlock`) |
| `ioUring` | nullOr (enum `"allow"` `"deny"`) | `null` | this app's `options.ioUring` (`null`: the global `hardening.ioUring`) |
| `dynamicLauncher` | bool | `false` | profile `options.dynamicLauncher`: the app may call the DynamicLauncher portal (architecture.md §6.7). It is on when any entry of the app (pname or app ID key) sets it. The report has a line for it (§5.4) |
| `allowUserNamespaces` | bool | `false` | profile `options.userNamespaces`: no `--disable-userns`, and the `nsnomount` seccomp variant, which allows namespaces and `chroot` but no mount syscalls ([Firefox-based browsers](apps.md#firefox-based-browsers)). flatnix never sets it itself. It is a build error with `chromiumSandbox = "zypak"`. The report marks it `CHECK` |
| `strictness` | null or enum `"flathub"` `"narrowed"` | `null` | this app's `strictness`. `null` uses the global one. The package-name entry wins (security-tradeoffs.md 4.14) |
| `acknowledgedBroadGrants` | listOf (enum of the broad filesystems, each also with `:ro`) | `[ ]` | broad Flathub filesystem grants accepted under `broadGrantsCheck = "error"`. `"home"` covers `home` in any mode, `"home:ro"` only the read-only grant. The entries of every key that matches the app add up. `warnBroadGrants` leaves them out too |
| `ephemeral` | bool | `false` | profile `options.ephemeral`: every instance gets a fresh `~/.var/app/<appId>` in its private instance directory, deleted at exit ([configuration.md, "Ephemeral runs"](configuration.md#ephemeral-runs)). It is on when any entry of the app sets it |
| `limits` | submodule: `memoryMax` (positive int or str `"<n>[KMGT]"`), `cpuQuota` (positive int, percent of one CPU), `ioWeight` (1-10000) and `tasksMax` (positive int), each `null` by default | `{ }` | profile `options.limits` (memoryMax in bytes): properties of the app's systemd scope. The app ID entry's fields apply first, then the pname entry's, and the later one wins. It is a build error with `systemdScope = false` ([configuration.md, "Resource limits"](configuration.md#resource-limits)) |
| `network` | nullOr (enum `"host"` `"no-loopback"` `"no-lan"`) | `null` | profile `options.network`: a private network namespace through pasta ([configuration.md](configuration.md#network-control)) |
| `audio` | nullOr (enum `"full"` `"playback-only"`) | `null` | profile `options.audio`: with `"playback-only"` the app can play sound but not record ([configuration.md](configuration.md#audio-playback-only)) |
| `notifyBlocked` | nullOr bool | `null` | this app's `options.notifyBlocked` (`null`: the global `notifyBlocked`) |
| `spawn`, `chromiumSandbox` | | | §6.5 |

### 5.3 Accepted finish-args (for `permissions`)

`permissions` takes the `flatpak override` and `flatpak run` context
options, parsed by the port of Flatpak's option parser
(`flatnix-mkprofile parse-finish-args`):

`--share=`, `--unshare=`, `--share-if=`, `--socket=`, `--nosocket=`,
`--socket-if=`, `--device=`, `--nodevice=`, `--device-if=`, `--allow=`,
`--disallow=`, `--allow-if=`, `--filesystem=`, `--nofilesystem=`,
`--persist=`, `--env=K=V`, `--unset-env=K`, `--own-name=`, `--talk-name=`,
`--no-talk-name=`, `--system-own-name=`, `--system-talk-name=`,
`--system-no-talk-name=`, `--a11y-own-name=`, `--add-policy=S.K=V`,
`--remove-policy=S.K=V`, `--usb=`, `--nousb=` and `--usb-list=`.

Differences from Flatpak:

- The name in `--env` and `--unset-env` must be a name that
  `/.flatpak-info` can hold as written
  ([profile-schema.md](profile-schema.md#3-permissions), `environment`).
  So must the `S.K` of `--add-policy` and `--remove-policy`. This is
  stricter than Flatpak.
- `--usb-list=` takes Flatpak's list syntax: lines, `#` comment lines,
  `;`-separated queries, `!` for a hidden one. Empty items are skipped. An
  invalid query is an error, where Flatpak skips it.
- `--no-desktop` (no value) is accepted and ignored, as Flatpak ignores it.

Everything else is refused, including:

- `--env-fd`: an fd number means nothing in a Nix option. Use `--env=`.
- `--usb-list-file`: read the file at evaluation time instead,
  `"--usb-list=${builtins.readFile ./usb-devices}"`.
- `--require-version`.

The module option type (a list of Flatpak finish-arg strings) refuses them
at evaluation time. The builder refuses them too, for direct `wrapPackage`
calls. Its build error names the app and the string. Refused filesystems
(architecture.md §5.3) are a build error in user overrides. In the Flathub
database layer they are dropped.

### 5.4 Reports

`system.build.flatnixReport` (NixOS) and `home.flatnixReport` (Home
Manager) are derivations with `report.json` and `report.txt`. They list
every candidate package with its decision, reason, app ID, match method
and source.

`report.txt` starts with these lines:

1. `Summary: sandboxed <n>, not sandboxed <n>, skipped <n> (no GUI
   entry)`, with how many need a look and the errors. With `onlyListedApps`
   a line with the number of packages left alone follows.
2. `Likely not to start: <keys>`: the `apps.<key>` of the apps with a
   `CHECK` that says they may not start or show no window, or `none`.
3. The Spawn, host, Flathub database, `CVEs:` and `runtimeOverrides` lines
   of the table below.
4. A blank line and a legend.

The packages follow in three sections:

- `=== Need a look ===`: packages with `CHECK` lines, unsandboxed desktop
  components and errors
- `=== Sandboxed ===`
- `=== Not sandboxed ===`. Packages without a GUI entry (`passthrough
  no-gui-entry`) are one count line there. `report.json` lists every
  package. With `onlyListedApps` each of them has a `CHECK` instead.

Every later section, appended reports included, has a `=== <title> ===`
header.

Each app of a package is one line with its app ID, match method and
permission source. It ends in `provenance=source`, `binary` or `unknown`,
from the package's `meta.sourceProvenance`. The app's `CHECK` and `NOTE`
lines are below it. `CHECK` marks what may stop an app working or is
weaker than under Flatpak. `NOTE` marks what is the same as under Flatpak
or only possible.

Every `CHECK` and `NOTE` line of an app names its `apps.<key>`. That is
the package name, quoted where Nix needs it, or the app ID when the
package name has a dot. Lines longer than 100 columns wrap onto
continuation lines indented two columns more. Identical rows are shown
once, so the summary counts can be lower than the number of entries in
`report.json`'s `packages`.

Two of the `NOTE` lines:

- A binary app that keeps a broad Flathub grant or a host grant gets
  `NOTE: binary app (<types>) with broad grants: ...`
  ([security-tradeoffs 4.13](security-tradeoffs/04-identity-permissions-and-data.md#413-source-provenance-is-the-package-maintainers-claim)).
- An app that may talk to the Secret Service or KWallet (the group's
  `secretService`) gets `NOTE: Secret Service access (<name>=talk): ...`.
  One that owns the name gets `NOTE: provides the Secret Service ...`
  ([security-tradeoffs 4.18](security-tradeoffs/04-identity-permissions-and-data.md#418-secret-service-access-every-unlocked-password-as-under-flatpak)).
  `flatnix info --show-permissions` adds the same as a
  `# Secret Service: ...` comment after the permissions.

Top-level keys of `report.json`:

| key | content | in `report.txt` |
|---|---|---|
| `schemaVersion` | `1` | |
| `spawn` | `{ available, status, defaultAccess, yielded }`: the module's Spawn availability (`spawn.available`, `spawn.status`, `spawn.yielded`, see spawn.md §2.4) | the Spawn line, `Spawn (apps starting sandboxed helper processes): <status>`, for example `Spawn (apps starting sandboxed helper processes): off (Flatpak enabled, see warning)` |
| `host` | `{ landlockOldKernel }` from the NixOS module, or null. It is the configured kernel's version when that is older than 6.12 and an app or CLI sandbox of the system or a Home Manager user uses Landlock (security-tradeoffs.md 1.2). No wrapper depends on it | `CHECK: configured kernel <version> is older than 6.12: ...`, after the Spawn line |
| `flatpakShim` | `{ active }`: whether the module's `flatpak` shim serves flatnix apps (`flatpakShim.active`), or null | the DynamicLauncher line of a group says when the shim is off (a `CHECK` then) |
| `database` | `{ generated, age }`. `age` is `{ generated, days, maxDays, reference, referenceSource, stale }` from the modules, or null | `Flathub database: generated ...` after the Spawn line, then a `CHECK` line when the database is older than `databaseMaxAgeDays` (updates.md §1) |
| `cves` | `{ command }` when `security.flatnix.cves.enable` is set, or null. It only says that `flatnix cves` is installed. Its findings are never part of the report (docs/cves.md) | a line starting `CVEs:` after the database lines |
| `onlyListedApps` | `{ leftAlone }` with `security.flatnix.onlyListedApps`, or null. `leftAlone` is the number of installed packages that are not in `packages` because nobody listed them | the line `Only listed apps are sandboxed (onlyListedApps): ...` below the summary |
| `runtimeOverrides` | `options.runtimeOverrides` of the configuration (security-tradeoffs.md 4.7) | when true: `NOTE: runtimeOverrides is on: ...` after the Spawn and database lines, then a `NOTE` listing the wrapped apps whose manifest `overrideDirGrants` is not empty |
| `packages` | one entry per candidate package, with its decision, reason and groups. A package whose build fails has `decision: "error"`, the error as `reason` and no groups. When `broadGrantsCheck` stops it, it keeps its groups and stays in the lists below, and `classified` holds the decision without the check (`"wrapped"`) | one block per package, in the sections above |
| `broadGrants` | `[{ package, pname, appId, filesystems }]`: groups of wrapped packages whose manifest `broadGrants` is not empty | `host` and `host-root` are marked `CHECK: not meaningfully sandboxed`. This uses the group's `hostGrants`, which also has those from other layers. Writable whole-home grants are `NOTE: write access to your home`, the others `NOTE`. The list is repeated at the end |
| `userHomeGrants` | `[{ package, pname, appId, grants }]`: writable home grants the configuration added | a section at the end, with a `NOTE` |
| `runtimeDirGrants` | `[{ package, pname, appId, grants }]`: runtime-directory grants the configuration added | a section at the end, with a `NOTE` |
| `sharedAppIds` | `{ <appId>: [ package, ... ] }`: app IDs that sandboxed groups of more than one package use without a Flathub match | section `CHECK: one app ID for several packages` |
| `unsandboxedComponents` | `[{ package, owner, evidence, desktopFiles? }]`: what stays unsandboxed because of a package-level signal (only with `desktopComponents = "unsandboxed"`). `desktopFiles` is for a component started by launcher entries of another package | section `CHECK: Unsandboxed: desktop components` |
| `sandboxedComponents` | `[{ package, owner, pname, evidence }]`: detected desktop components that are sandboxed (`desktopComponents = "sandboxed"`, the default). `pname` is the name for `exclude` that exempts one. `flatnix doctor` reads it | section `CHECK: Sandboxed: desktop components`, one line per component ending in `exempt: exclude = [ "<pname>" ]` |
| `unsandboxedLaunchers` | `[{ package, desktopFiles, reason, evidence }]`: launcher entries left unsandboxed (entries that start an already wrapped program are not listed) | section `Unsandboxed: launcher entries` |
| `sections` | `[{ label, report }]`: appended reports | `=== <label> ===` |

A package that evaluation leaves unwrapped has `decision = "not-wrapped"`
and its rule as `reason` (`flatnixSkip`, `already-wrapped`, `excluded`,
...). With `reason = "flatnixSkip"` it also has `selfOptOut: true`, unless
`exclude` lists it or it is one of flatnix's own packages. `report.txt`
then adds `CHECK: opts itself out of sandboxing (passthru.flatnixSkip)`
(security-tradeoffs.md 5.6).

A wrapped package's row has `foreignWrappers`, the builder's list from the
manifest above. When the package itself is in it, `report.txt` adds
`CHECK: passed through as a flatnix wrapper that this configuration did not make`.
For the others it adds
`CHECK: leaves alone flatnix wrappers that this configuration did not make: <names>`.

It also has `unwrappedMembers`, `systemUnits`, `udevRules` and `leftOut` from the
manifest.
`report.txt` adds `CHECK: <name> stays UNSANDBOXED (<reason>)` for a member,
with its `files`. It is a `NOTE` if the reason is `excluded`, `builtin-exclude`,
`disabled` or `unmatched`. Without `files` there is no such line for
`desktop-component` and
`chromium-own-sandbox`, which have a line of their own. A member that is a
flatnix wrapper itself (`already-wrapped`) has a line only if systemd can start
files of it:
`CHECK: systemd can start these files of the flatnix wrapper <name> outside the sandbox: <files>`.
It also adds `CHECK: system units <files> run outside the sandbox`,
`CHECK: udev rules <files> start programs outside the sandbox`,
`CHECK: left out of the wrapper: <files>` for systemd's files and
`NOTE: left out of the wrapper: native messaging hosts <files>`. The
`unwrappedBins` of a package without an app get
`NOTE: programs of <name>, which has no app, run outside the sandbox: <files>`.

App IDs land in `sharedAppIds` when two unmatched packages have the same
`pname`, or when a package claims another package's own ID. Such packages
share `~/.var/app/<appId>` and their portal permissions. Within one
package list the modules refuse any shared app ID, a Flathub match too
([architecture.md §6.15](architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix)).
The report spans all lists. So `sharedAppIds` names packages of different
lists, such as the system's and a user's, where one Flathub app is allowed
in each.

architecture.md §5.1.1 and §5.1.2 describe `unsandboxedComponents` and
`unsandboxedLaunchers`.

Other markings in `report.txt`:

- **Unknown apps.** Groups on the strict profile with an `own-id` or
  `synthesized` app ID and no `apps.*` layer are marked `CHECK: unknown app
  sandboxed with the strict profile ...`. For launcher entries the line
  points at `userLaunchers`. Some programs only hand a link or a file to
  the URL opener, such as NixOS's `nixos-help` (the group's `urlOpener`).
  Their line is `NOTE: unknown app on the strict profile, but it only
  hands links and files to your other apps through the OpenURI portal
  (...)`.
- **Launcher entries** left alone that the configuration did not write are
  marked `CHECK`.
- **Spawn.** Each group has its Spawn access (manifest `spawn`) and
  `spawnPerApp` (whether the access comes from `apps.<name>.spawn`). While
  Spawn is off, every group whose `apps.<name>.spawn` is `sandbox` or `all`
  is marked
  `CHECK: Spawn access <access> but Spawn is <status>. Its Spawn calls fail`.
  Access from `spawn.defaultAccess` alone is not marked, because the Spawn
  line covers every app.
- **DynamicLauncher.** Groups with `apps.<name>.dynamicLauncher` are marked
  `NOTE: DynamicLauncher portal reachable (apps.<name>.dynamicLauncher)`.
  While the `flatpak` shim does not serve flatnix apps
  (`flatpakShim.active` is false), the line is a `CHECK`. It adds that the
  launchers the app installs do not start, or start a Flatpak of the same
  ID (security-tradeoffs.md §3.1).
- **End of life.** Each group has `eol` (`{ message, rebasedFrom?,
  rebasedMessage?, rebasedTo?, unusedEntries? }` or null), marked `NOTE`
  (updates.md §3). `unusedEntries` are the keys of `apps` entries under an ID
  that Flathub moved to this one and that do not apply (marked `CHECK`).
  `rebasedTo` is the ID Flathub's `eolRebase` points to when the package
  kept its own ID.

The NixOS report ends with one section per Home Manager user that loads
the flatnix module: `=== Home Manager user <name> (...) ===` in
`report.txt`, `sections` in `report.json`.

`system.build.flatnixCliReport` (NixOS) is a text file that lists every
enabled `cli` entry with its grants. It has a `CHECK` for the Nix daemon,
user namespaces, the whole store, the SSH agent and `landlock = "off"` with
the network. It lists each bind with its mode and the paths kept read-only
inside it.

At build time, `flatnix-mkprofile cli-report` adds the `CHECK` lines of the
GUI report's classifiers for the entry's `permissions` and binds. These
cover host-escape grants, runtime-directory grants, writable home paths
and user namespaces with an identity-bearing socket (docs/cli-sandbox.md
§6.1).

The same list is a section of `system.build.flatnixReport` and of
`home.flatnixReport`, labelled `cli sandboxes (security.flatnix.cli)`, with
the entries of that NixOS or Home Manager configuration. Its `report.json`
is `{ schemaVersion, cli: [ { name, appId, package, grants } ] }`.

### 5.5 NixOS module behaviour

**Package lists.** The module re-declares these options with only an
`apply`, which is the identity when `enable` is false:

- `environment.systemPackages`
- `users.users.<n>.packages`, through
  `attrsOf (submodule { options.packages = mkOption { apply = ...; }; })`
  (this one also has a `type`)
- `services.dbus.packages` (with `wrapServicePackages`)
- `systemd.packages` (with `wrapSystemdPackages`)

`documentation.man.man-db.skipPackages` gets an internal `apply` that adds
the wrapped forms of the packages it lists. nixpkgs declares no `apply` on
these options (checked against the revision named in `modules/nixos.nix`).
`lib/modules.nix` throws if two modules declare one on the same option.

**Host closures.** `environment.etc."flatnix/host.json".source` is
generated with closureInfo roots as in architecture.md §6.4.

**Permission manifest.** With `enable`,
`environment.etc."flatnix/permissions.json".source` (also
`system.build.flatnixPermissions`) is the permission manifest of the
hooked package lists. `flatnix-permissions-diff --write-manifest` writes
it. Its `--installed` file names every installed package (`lib.getName`)
and, for a flatnix wrapper, its outputs. The manifest's `unsandboxed`
lists those with no profile. So an app whose sandbox disappears counts as
a widening and not as an uninstall (updates.md §2.2).

The activation script `flatnixPermissions` (`supportsDryActivation`)
compares it with `/run/current-system`'s. `flatnix-permissions-diff` is
added to `environment.systemPackages` (updates.md §2).

**Home Manager.** With `lib.optionalAttrs (options ? home-manager)` it adds
`home-manager.sharedModules = [ ../modules/home-manager.nix ]`, with
defaults taken from the NixOS configuration.

**Assertions:**

- `security.allowUserNamespaces` is on, and neither
  `user.max_user_namespaces` nor `kernel.unprivileged_userns_clone` is 0.
  bwrap needs unprivileged user namespaces (`eval-host-userns`).
- No tool path is setuid or outside the store.
- A `chromiumSandbox` of `zypak` needs Spawn.

**Warnings:**

- `xdg.portal.enable` is false, so strict apps get no file access.
- Home Manager is used with `useUserPackages`, but `homeManager.enable` is
  false.
- The diagnostics of architecture.md §4.4: raw store-path launches,
  unmatched `apps` keys and built-in-excluded editors, launchers and admin
  tools.

**No recursion.** Nothing that `wrap` depends on reads
`config.environment.systemPackages`, `config.system.path` or
`config.environment.etc`, except the specific `fonts`, `asound.conf` and
`alsa` sources.

### 5.6 Home Manager module behaviour

The Home Manager module re-declares `home.packages` with only an `apply`.

| | inside NixOS | standalone |
|---|---|---|
| defaults | from `osConfig.security.flatnix` | the module's own |
| `hostClosures.index` | `[ "/etc/flatnix/host.json" ]` | `[ ]`, with the fallback `hostClosureFallback` (default `nix-store`) |
| `tools.nixStore` | `/run/current-system/sw/bin/nix-store` | `"${config.nix.package or pkgs.nix}/bin/nix-store"` |
| `tools.gpgconf` | `/run/current-system/sw/bin/gpgconf` | from `programs.gpg.package` when `programs.gpg.enable` is set, else `"${pkgs.gnupg}/bin/gpgconf"` |

The NixOS module uses the same `/run/current-system` paths. A standalone
setup may not have `/run/current-system`.

The Home Manager module links the permission manifest as
`<generation>/flatnix-permissions.json` (`home.extraBuilderCommands`) and
compares `$oldGenPath` with `$newGenPath` after `linkGeneration`
(updates.md §2).

## 6. Spawn, zypak and FHS mode

These interfaces extend the sections above. [spawn.md](spawn.md) describes
Spawn.

### 6.1 `flatnix-spawn`

```text
flatnix-spawn --flatnix-config=<store json> -- run [options...] <appId>/<arch>/<branch> [args...]
```

`flatnix-spawn` is not for direct use. flatpak-portal starts it through its
`FLATPAK` program, `<flatnix-spawn-program>/bin/flatnix-spawn-program`. That
is a compiled wrapper from `modules/spawn.nix`, not a shell script (spawn.md
§2.2). It runs `flatnix-spawn --flatnix-config=<json> -- "$@"`. The
environment is the caller instance's `run-environ`, and the caller's fds are
already in place.

The config JSON (`schemaVersion` 1, unknown keys refused) holds
`realFlatpak` (absolute path or null) and `maxInstances` (positive
integer). Tools, seccomp filters and host-closure settings come from the
caller's profile, named in its instance record.

What it does depends on the two flatnix markers, `FLATNIX_INSTANCE_ID` and
`--runtime=org.flatnix.Platform`:

- **No marker.** It calls `execv(realFlatpak, [realFlatpak, "run", ...])`
  with environment and fds untouched, or exits with 125 if `realFlatpak`
  is null.
- **Both markers.** The request grammar, identity checks and sub-instance
  construction of spawn.md §3-§5 apply. The process then supervises bwrap
  like `flatnix-run` (signals, exit status, architecture.md §6.12).
- **Both markers without `--sandbox`** is a relaunch (spawn.md §5.3). It
  needs `options.spawn = "all"` and a caller that is not itself a
  sub-sandbox. `flatnix-run`'s own code (`run::prepare_relaunch`) launches
  the caller's profile again. It uses the request's environment, working
  directory, exposes, `--unshare=network`, pid namespace
  (`--parent-share-pids`, `--parent-expose-pids`) and
  `--usr-fd`/`--app-fd`/`--app-path=`.
- **One marker only.** Exit 125.

Exit codes are as for `flatnix-run`: 125 for a refused request, 126 for a
setup failure, otherwise the payload's status. Messages go to stderr with
the prefix `flatnix-spawn: ` and reach the journal of the portal unit.
`FLATNIX_DEBUG=1` in the caller instance's `run-environ` (set when the
caller was launched) logs every decision.

### 6.2 What Spawn adds to `flatnix-run`

- `run-environ` gets `FLATNIX_INSTANCE_ID=<id>`. An inherited value is
  dropped first.
- The launcher writes the instance record
  `$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json` before it execs bwrap and
  removes it on exit. The directory is 0700 and the file 0600, written
  atomically with `O_NOFOLLOW` (layout in spawn.md §3.2). The instance GC
  removes stale records. §2.3 lists this path.
- The profile fields `command.wrapper` and `fhs` (§6.3) are honoured.
- There is no new command-line option. The library entry `flatnix::spawn`
  (`run::sub` for the bwrap argv), called by `flatnix-spawn`, builds
  sub-instances.

For debugging, `flatnix-spawn --flatnix-config=<json> --print-bwrap-args --
run ...` is a dry run. It has the tokens of §2.2 plus `{fd:expose:<n>}`,
`{fd:userns}`, `{fd:userns2}` and `{fd:pidns}`, and `{fd:usr}` and
`{fd:app}` for relaunches. It still performs the identity checks and only
reads the host.

### 6.3 Profile fields for Spawn, zypak and FHS mode

All are optional, and `schemaVersion` stays 1.

| field | type | meaning |
|---|---|---|
| `options.spawn` | `"none"` \| `"sandbox"` \| `"all"` (absent: `"none"`) | which Spawn requests from this app's instances are accepted (spawn.md §5.1). The builder writes `apps.<name>.spawn`, else `spawn.defaultAccess` (default `none`). Apps in zypak mode get at least `sandbox`. There is no per-app-ID value |
| `command.wrapper` | array of absolute closure paths (at most 4) | put in front of the command when the resolved command is one of `command.binaries` (zypak: `["<zypak>/bin/flatnix-zypak-launch"]`). The launcher refuses an entry outside `storeClosure` |
| `fhs` | object or absent | FHS mode (spawn.md §7.3), with the fields below |

Fields of `fhs`:

| field | type | meaning |
|---|---|---|
| `rootfs` | store path | the FHS root |
| `init` | store path | the init script, which becomes `command.default[0]` |
| `ldSoConf` | array | directories |
| `glibcEtc` | array | `<glibc>/etc` store paths |
| `launcherInits` | object | path of a bubblewrap script outside the closure → its launcher's init in the closure. Each key becomes a symlink to its value |
| `multiArch` | bool | whether the root is multi-arch |
| `dropped` | array of strings | informational |

`command.wrapper` entries and `fhs.rootfs`/`fhs.init` must be in
`storeClosure`. `fhs.glibcEtc` entries must be `<closure path>/etc`.
[profile-schema.md](profile-schema.md) §2 and §11 and
`profile.schema.json` describe these fields.

### 6.4 Manifest fields for Spawn, zypak and FHS mode

Per group, each absent when it does not apply:

- `innerSandbox`: `"zypak"` or `"disabled"`.
- `chromiumKind`: `"chromium"` or `"electron"`.
- `gecko`: `true` (report `NOTE`).
- `userNamespaces`: `true` with `apps.<name>.allowUserNamespaces` (report
  `CHECK`). `userNamespacesIdentity` comes with it. It lists the grants
  through which the app reaches host services that may identify it by
  `/proc/<pid>/root/.flatpak-info`.
- `userNamespacesWithheld`: the PipeWire socket grants that the
  `nix-userns:pipewire` layer withheld and no later layer granted again
  (report `NOTE`). They are also in the profile's `match.dropped`.
- `engine`: the evidence of the engine detection (spawn.md §6.5).
- `fhs`: see §3.

The passthrough reason `chromium-own-sandbox` belongs to the policy
`unsandboxed-app`.

Layer names in `match.layers` are `nix-zypak:<base|program>` (and
`nix-electron:`/`nix-chromium:` with the same reasons),
`nix-fhs:multiarch` and `nix-userns:pipewire`.

### 6.5 Module options for Spawn and Chromium sandboxing

NixOS and Home Manager, under `security.flatnix`. Home Manager inside NixOS
takes the NixOS value of `spawn.enable`, `spawn.available`,
`spawn.yielded`, `spawn.status` and `spawn.interceptFlatpakPortal`.

| option | type | default | meaning |
|---|---|---|---|
| `spawn.enable` | bool | `true` | Spawn for flatnix apps through flatnix's own `flatnix-flatpak-portal.service` (mode A, spawn.md §2.2). It gives way to `services.flatpak.enable`, see below |
| `spawn.available` | bool, read-only | NixOS: computed. Standalone Home Manager: `enable && spawn.enable` | whether Spawn for flatnix apps is wired. Spawn-dependent features read this (spawn.md §2.4). `apps.<name>.spawn` (sub-sandboxes, relaunches such as Steam's `"all"`) takes effect only when it is `true` |
| `spawn.yielded` | bool, read-only | NixOS: computed. Standalone Home Manager: `false` | whether Spawn is off because flatnix gave way to `services.flatpak` (spawn.md §2.4). It is the report's `spawn.yielded`, which `flatnix doctor` reads |
| `spawn.status` | str, read-only | as `available` | the reason as one line, for example `off (Flatpak enabled, see warning)`. It is the report's Spawn line, and no tool parses it |
| `spawn.interceptFlatpakPortal` | bool | `false` | opt-in mode B. On NixOS it is a drop-in `FLATPAK=<flatnix-spawn>` on the system Flatpak's `flatpak-portal.service` and needs `services.flatpak.enable`. In standalone Home Manager flatnix's portal also serves real Flatpak apps and needs `realFlatpak`. Without what it needs, it is ignored with a warning |
| `spawn.defaultAccess` | enum `none` `sandbox` `all` | `none` | `options.spawn` for apps without `apps.<name>.spawn`. zypak apps get at least `sandbox`. Relaunches need `all`, set per app (spawn.md §5.1) |
| `spawn.maxInstances` | positive int | `256` | live sub-instances per top-level instance |
| `spawn.flatpakPortalPackage` | package | `pkgs.flatpak` | provides `libexec/flatpak-portal` in mode A (mode B on NixOS uses `services.flatpak.package`) |
| `spawn.realFlatpak` | nullOr str | `null` (NixOS mode B: `${services.flatpak.package}/bin/flatpak`) | pass-through target for callers that are not flatnix instances. Used only with `interceptFlatpakPortal` (ignored with a warning otherwise) |
| `chromiumSandbox.browsers` | nullOr enum `zypak` `disabled` `unsandboxed-app` | `null` = automatic: `zypak` if `spawn.available`, else `unsandboxed-app` | Chromium-family browsers |
| `chromiumSandbox.electron` | same | `null` = automatic: `zypak` if `spawn.available`, else `disabled` | Electron apps |
| `zypakPackage` | package | `flatnix.packages.<system>.zypak` | zypak and `flatnix-zypak-launch` |
| `apps.<name>.spawn` | nullOr (enum `none` `sandbox` `all`) | `null` | per-app `options.spawn` |
| `apps.<name>.chromiumSandbox` | nullOr (same enum as above) | `null` | per-app Chromium sandbox mode |

With `services.flatpak.enable` and neither `spawn.enable` nor
`spawn.interceptFlatpakPortal` set, flatnix gives way. Nothing is wired,
and a warning explains the effect (spawn.md §2.4). In standalone Home
Manager a host Flatpak's portal found at activation counts the same.
Setting `spawn.enable = true` explicitly there is an evaluation error, or
an activation error in Home Manager.

`chromiumSandbox.* = "zypak"`, globally or per app, while Spawn is not
available is an evaluation error. Spawn is not available when
`spawn.enable = false`, or with `services.flatpak.enable` and without
`interceptFlatpakPortal`.

### 6.6 Flake outputs for Spawn, zypak and FHS mode

`packages.<system>.zypak` is also available as
`flatnix.lib.<system>.zypak`. The checks are `spawn-units` (cargo tests of
the `spawn` module), `vm-spawn`, `eval-chromium-sandbox`, `vm-zypak`,
`vm-zypak-off` and `vm-steam-fhs` (spawn.md §10).

`wrapPackage` takes `chromiumSandbox` (per app) and
`chromiumSandboxDefaults` (`{ browsers; electron; }`, default
`unsandboxed-app` and `disabled`), as §4 shows.
