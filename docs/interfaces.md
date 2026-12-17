# flatnix component interfaces (binding)

Companion to `docs/architecture.md` (decisions) and `docs/profile-schema.md`
(profile format). This file fixes the names, CLIs, file layouts and option
types that the components use to talk to each other. It describes the
implementation as it is (2026-12-13).

---------------------------------------------------------------------------
## 1. Files and ownership

```
flake.nix                         packages, lib, modules, overlay, checks, devShell, formatter
LICENSE                           GPL-3.0 full text (flatnix is GPL-3.0-or-later)
launcher/                         Cargo package, crate "flatnix"
  Cargo.toml  Cargo.lock          (Cargo.lock committed; package.nix uses cargoLock.lockFile)
  package.nix                     { lib, rustPlatform, withProbeHook ? false } -> bin/flatnix-run, bin/flatnix-spawn, bin/flatpak-shim, bin/flatnix-profile-tool
  profile.schema.json             normative profile schema
  src/lib.rs  src/dbus.rs  src/keyfile.rs  src/profile.rs  src/util.rs
  src/context/                    port of flatpak-context.c: parse/merge/evaluate/serialize, finish-args parser
  src/run/                        instance, bwrap argv, host closures, exports, proxy, wayland, x11, sockets, portal, env
  src/spawn/                      flatnix-spawn: request grammar, env-fd, identity, narrowing, exposes, instance records
  src/run/sub.rs                  sandbox-mode sub-instances (docs/spawn.md 5.2)
  src/bin/flatnix-run.rs
  src/bin/flatnix-spawn.rs        flatpak-portal's FLATPAK program (§6.1)
  tests/spawn_cli.rs              flatnix-spawn pass-through and refusals as a program
  src/shim.rs  src/bin/flatpak-shim.rs  the `flatpak` shim (architecture.md §6.15)
  tests/shim_cli.rs               the shim's dispatch, pass-through and refusals as a program
  src/bin/flatnix-profile-tool.rs debug: parse-finish-args / check-profile through the Rust code
lib/default.nix                   wrapPackage & co
lib/wrapPackage.nix               the wrapper derivation and the eval-time rules
lib/mkprofile/                    flatnix-mkprofile: the build-time wrapper builder (Python, stdlib only)
lib/data/aliases.json             curated nixpkgs -> Flathub id table
lib/data/excludes.json            built-in excluded pnames (with a reason each)
lib/data/nix-overrides.json       appId -> extra finish-args for nixpkgs builds
lib/tests/                        wrapper-builder test suite (flake check lib-tests)
modules/common-options.nix        option declarations (shared NixOS/HM)
modules/wrap.nix                  wrap function and warning helpers (shared NixOS/HM)
modules/spawn.nix                 Spawn wiring: config JSON, flatnix-spawn program, mode A unit/D-Bus file
modules/nixos.nix                 NixOS module
modules/home-manager.nix          Home Manager module
modules/options-doc.nix           rendered option docs (packages.options-doc)
seccomp/                          Flatpak seccomp filter generator and the 16 filters
db/                               Flathub permission DB, scraper, refresh script
tests/default.nix                 VM tests, merged into checks (tests/vm)
tests/flake-checks.nix            the other integration checks
tests/vm/                         NixOS VM tests
tests/probe/                      sandbox probe and the differential harness
```

---------------------------------------------------------------------------
## 2. `flatnix-run` CLI

```
flatnix-run --profile <profile.json> [--file-forwarding] [--project <dir>] [--] [<cmd> [<arg>...]]
flatnix-run --profile <profile.json> --print-bwrap-args[=lines|json] [--with-proxy] [--] [<cmd> [<arg>...]]
flatnix-run --show-permissions [--file-access <path>] (--profile <profile.json> | <appId>)
flatnix-run --file-access <path> (--profile <profile.json> | <appId>)
flatnix-run --check-profile <profile.json>...
flatnix-run --version | --help
```

* `--profile` is required, except with `--show-permissions` and
  `--file-access`. If no `<cmd>` is given, `profile.command.default`
  is used. A `<cmd>` without `/` is resolved against `command.path`. The
  command must pass the acceptance rule in profile-schema.md §2.
* `--file-forwarding` works as in `flatpak run --file-forwarding`. Arguments
  between `@@` and `@@` (local paths) or `@@u` and `@@` (URIs; `file://` only
  is forwarded) are exported through the document portal unless they are
  already visible in the sandbox. The markers are removed. Without the flag,
  `@@` arguments are passed through literally (as Flatpak does).
* `--project <dir>` is accepted only for cli profiles (a profile with a
  `cli` object, cli-sandbox.md §6.3); otherwise exit 125. It overrides the
  profile's project rule for this launch (relative to the cwd); the C1
  refusals still apply. `flatnix-shell DIR` passes it.
* `--show-permissions` prints the effective permissions in the format of
  `flatpak info --show-permissions` (a keyfile on stdout): the profile's,
  then the runtime overrides (when enabled), the restrictions of Flatpak's
  override files and the X11 policy, applied by the launch's own code.
  `--file-access <path>` prints `hidden`, `read-only` or `read-write` like
  `flatpak info --file-access` (relative paths from the cwd; refused for
  cli profiles). Both together print the permissions first. The app is
  given by `--profile` or by app ID, looked up as
  `flatnix/<appId>.profile.json` in `$XDG_DATA_DIRS` and
  `/run/current-system/sw/share` (it must resolve into the Nix store). No
  other option is accepted with them. Nothing is created on the host; a
  broken override file is exit 125 as for a launch (architecture.md §6.11,
  §6.16).
* Exit status: when the launch succeeds, the status is the sandboxed
  command's (bwrap passes it through; 128+N if it died of signal N). The
  launcher stays running as bwrap's parent, forwards SIGTERM, SIGINT,
  SIGHUP and the other job-control signals to the sandbox's process group,
  hands it the terminal, and returns only when the sandbox has exited
  (architecture.md §6.12). Launcher errors before exec: `125`
  for profile, CLI or validation errors (also refused commands), `126` for
  setup failures (proxy, instance dir, bwrap missing), `127` when the command
  is not found. Messages go to stderr, prefixed `flatnix-run: `, or
  `flatnix-run[<appId>]: ` once the profile is loaded. The modes that print
  to stdout (`--help`, `--version`, `--check-profile`, `--show-permissions`,
  `--file-access`, `--print-bwrap-args`) exit `141` (128 + SIGPIPE, without
  a message) when stdout is a closed pipe, and `1` with
  `flatnix-run: stdout: <error>` when another write error occurs (a full
  disk, for example). They never abort.
* File arguments from a terminal: before the launch, every argument after
  the command that names an existing host file or directory (absolute, or
  relative to the cwd) which the sandbox will not see gets one line on
  stderr: `flatnix-run[<appId>]: <path> is not visible in the sandbox; open
  it via the desktop entry or file chooser, or grant
  apps.<name>.permissions = [ "--filesystem=<dir>:ro" ]`. The launch goes
  on. There is no such line with `--file-forwarding`, for cli profiles, or
  for paths no permission can expose (`/usr`, `/etc`, the Nix store, ...).

### 2.1 Environment read by the launcher

`XDG_RUNTIME_DIR` (required), `HOME`, the host allowlist (architecture.md
§6.6), socket inputs (`WAYLAND_DISPLAY`, `WAYLAND_SOCKET`, `DISPLAY`,
`XAUTHORITY`, `PULSE_SERVER`, `PULSE_CLIENTCONFIG`, `PULSE_RUNTIME_PATH`,
`SSH_AUTH_SOCK`, `PCSCLITE_CSOCK_NAME`, `CUPS_SERVER`,
`DBUS_SESSION_BUS_ADDRESS`, `DBUS_SYSTEM_BUS_ADDRESS`, `AT_SPI_BUS_ADDRESS`),
`XDG_{DATA,CONFIG,CACHE,STATE}_HOME`, `TZ`, plus the flatnix switches below.

The launcher creates unix sockets under the resolved `XDG_RUNTIME_DIR`
with Flatpak's names: `.dbus-proxy/{session,system,a11y}-bus-proxy-XXXXXX`
and `.flatpak/wl/wayland-XXXXXX` (Wayland security context). Each path must
fit in `sun_path` (at most 107 bytes). If one would not, the launcher exits
with `126` and names the path before starting any proxy or listener, also
under `--print-bwrap-args`, instead of letting xdg-dbus-proxy truncate the
address. For Wayland this applies whenever a security context would be used
(`waylandSecurityContext` `auto` or `require` and the compositor offers the
manager), so `auto` does not silently drop Wayland.

| variable | effect |
|---|---|
| `FLATNIX_DEBUG=1` | log every decision and the final argv to stderr, each line with the milliseconds since start-up. Any value other than empty or `0` turns it on |
| `FLATNIX_LOG_DBUS=session,system,a11y` | add `--log` for those buses on the proxy (same as `flatpak run --log-*-bus`) |
| `FLATNIX_PROBE`, `FLATNIX_PROBE_DIR` | probe hook, only in `withProbeHook` builds (§2.4) |

No other `FLATNIX_*` variable changes behaviour. In particular there is no
environment switch that weakens the sandbox.

### 2.2 `--print-bwrap-args`

This is a dry run. It performs **read-only** host queries (stat, realpath,
reading the profile and closures, D-Bus `Documents.GetMountPoint` and
`RequestSession` lookups, the Wayland registry), and **creates nothing**: no
directories, files, processes, scope or security context. It prints the exact
app bwrap argv, `bwrap` (argv[0]) first and then every element of the
would-be `--args` memfd in order, then `--` and the command. Format `lines`
(default) prints one argument per line, the way a captured `flatpak run`
argv is usually listed. Format `json` prints
`{"bwrap": [...], "proxy": [...]|null, "env": {...}}`. Volatile values are
replaced by stable tokens:

| token | stands for |
|---|---|
| `{fd:<role>}` | an fd number. Roles: `args`, `seccomp`, `flatpak-info-file`, `flatpak-info-data`, `info`, `sync`, `passwd`, `group`, `pkcs11-conf`, `timezone`, `container-manager`, `nsswitch`, `xauthority`, `pulse-config`, `font-dirs`, `fonts-conf`, `user-dirs`, `persist:<path>`, `var-cache`, `var-data`, `var-config`, `var-tmp` |
| `{instance-id}` | the allocated numeric instance ID |
| `{wayland-socket}` | `$XDG_RUNTIME_DIR/.flatpak/wl/wayland-XXXXXX` |
| `{proxy:session}`, `{proxy:system}`, `{proxy:a11y}` | proxy socket paths |

`--with-proxy` also prints the proxy's bwrap argv after a line `----proxy----`.
The output is deterministic for a fixed host state, so it can be diffed
between two runs or two versions.

### 2.3 Files the launcher creates (host)

Under `realpath($XDG_RUNTIME_DIR)/.flatpak/`: `<id>/{.ref,info,bwrapinfo.json,pid}`,
`<id>-private/run-environ`, `<appId>/{.ref,tmp/,xdg-run/,dev-shm/}` and
`wl/wayland-XXXXXX`. Also `$XDG_RUNTIME_DIR/.dbus-proxy/*-bus-proxy-XXXXXX`,
`$XDG_RUNTIME_DIR/app/<appId>/`, the instance record
`$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json` (docs/spawn.md 3.2; removed
at exit, stale ones by the GC) and its lock file `.flatnix/instances/.lock`
(flatnix-spawn: count of live sub-instances),
`~/.var/app/<appId>/{data,cache,cache/fontconfig,cache/tmp,config,.local/state}`,
and the host-closure cache `$XDG_RUNTIME_DIR/.flatnix/cache/v2/{closures,farms}/*`
(architecture.md §6.4; dirs 0700, files 0600). Nothing else. The launcher never writes inside `~/.local/share/flatpak` or
any Flatpak installation, and never writes override files.

### 2.4 Probe hook (`withProbeHook = true` builds only)

The Cargo feature `probe-hook` is off in `packages.flatnix-run` and on in
`packages.flatnix-run-probe`. If it is compiled in and `FLATNIX_PROBE` is
set:
* `FLATNIX_PROBE` must be an absolute path to a regular executable file, and
  `FLATNIX_PROBE_DIR` must be its parent directory. Otherwise exit 125.
* `--ro-bind $FLATNIX_PROBE_DIR $FLATNIX_PROBE_DIR` is added at step M
  (architecture.md §6.3). It is **not** recorded in `/.flatpak-info`
  (`compare.py` normalizes `meta.probe_dir`).
* The command acceptance rule additionally accepts exactly `$FLATNIX_PROBE`.
* `PROBE_*` host variables are passed through.

Usage with the existing harness (tests/probe/README.md):
`FLATNIX_RUN=<flatnix-run-probe>/bin/flatnix-run tests/probe/run-flatnix.sh <wrapper> [<appId>] > flatnix-<appId>.json`
(`<wrapper>` is a `wrapPackage` output or a profile JSON; `--raw CMD…` keeps
the token mode with `{probe}`, `{probedir}`, `{hostns}`).

---------------------------------------------------------------------------
## 3. `flatnix-mkprofile` CLI (build time)

`flatnix-mkprofile` is the Python program in `lib/mkprofile`
(`packages.<system>.mkprofile`). It needs only `python3` (stdlib).

```
flatnix-mkprofile wrap            # reads $NIX_ATTRS_JSON_FILE (structured attrs), writes all outputs
flatnix-mkprofile wrap-cli        # builder of a cli sandbox wrapper (cli-sandbox.md 6.4), $NIX_ATTRS_JSON_FILE
flatnix-mkprofile classify  --attrs <attrs.json>        # prints the classification JSON (no outputs written)
flatnix-mkprofile parse-finish-args [--] <arg>...       # prints a context layer as JSON, exit 2 on invalid args
flatnix-mkprofile check-profile [--schema S] <profile.json>...   # semantic (+ JSON Schema if available) validation
flatnix-mkprofile report          # builder of the report derivation ($NIX_ATTRS_JSON_FILE)
flatnix-mkprofile fhs-launchers --rootfs R --init I --shell S --out O [--given-init G] -- <output>...
                                  # FHS mode: $out/bin/<name> per launcher and launchers.json (architecture.md 5.10)
```

The launcher package also ships `flatnix-profile-tool` with
`parse-finish-args` and `check-profile` implemented by the Rust code (the
latter also checks that every `command.path` entry is in the closure and
that every seccomp variant the profile can select exists). It never writes
profiles.

`wrap` is the **only** builder step of the wrapper derivation
(`builder = "${mkprofile}/bin/flatnix-mkprofile"; args = [ "wrap" ];`,
`__structuredAttrs = true`). It reads the derivation attributes in §4.1 from
`$NIX_ATTRS_JSON_FILE`, and writes every output directory, or symlink for
passthrough, itself. A passthrough decision makes every output a symlink to
the corresponding original output.

Classification JSON (`classify`, and also `nix-support/flatnix-manifest.json`
of the wrapper's primary output):

```jsonc
{
  "schemaVersion": 1,
  "package": "gnome-text-editor-51.0",
  "decision": "wrapped",              // wrapped | passthrough
  "reason": null,                     // passthrough: no-gui-entry | system-component:<marker> | desktop-component | unmatched (defaultPolicy=unsandboxed) | excluded | already-wrapped
                                      //   | user-launcher | fhs-disabled | launcher:<reason of the target> (launcher-only packages, architecture.md 5.1.2)
  "groups": [ {
      "appId": "org.gnome.TextEditor", "method": "metainfo", "source": "flathub",
      "owner": "/nix/store/…-gnome-text-editor-51.0",
      "profile": "share/flatnix/org.gnome.TextEditor.profile.json",
      "closure": "share/flatnix/org.gnome.TextEditor.closure",
      "desktopFiles": ["org.gnome.TextEditor.desktop"], "alias": null,
      "bins": ["gnome-text-editor", ".gnome-text-editor-wrapped"],
      "dbusServices": { "exported": ["org.gnome.TextEditor.service"], "removed": [] },
      "systemdUnits": [], "autostart": [],
      "heuristicCandidates": [],       // recorded only; never adopted (architecture.md 5.2),
                                       // including uncorroborated desktop/metainfo ID hits
      "escapeGrantsDropped": [],       // host-escape grants of the Flathub entry not applied (architecture.md 5.3)
      "broadGrants": ["host"],         // filesystems=home/host/host-os/host-root of the Flathub entry kept
                                       // after the overrides (informational, architecture.md 5.3)
      "innerSandboxDisabled": [],      // how the profile turns Chromium's own sandbox off: "ELECTRON_DISABLE_SANDBOX=1", "--no-sandbox" (architecture.md 8.3)
      "layers": ["flathub:org.gnome.TextEditor"],  // match.layers of the profile
      "launcher": false,               // entries of a launcher-only package (architecture.md 5.1.2)
      "launcherDefault": false,        // launcher entries that follow no app (the package's own identity)
      "launcherTrusted": null,         // launcher entries left alone: true if the configuration wrote them
      "launcherTargets": [],           // launcher entries left alone: store names of the packages they start
      "evidence": [],                  // launcher entries: what their Exec starts, all their Exec lines, and why
      "pname": "gnome-text-editor",    // the `apps.<pname>` key that applies to the group
      "spawn": "none",                 // profile options.spawn (spawn.md 5.1); null for passthrough groups
      "fhs": {                         // FHS mode only (architecture.md 5.10)
        "rootfs": "/nix/store/…-steam-run-1.0.0.87-fhsenv-rootfs", "multiArch": true,
        "dropped": ["extraBwrapArgs --bind /srv /srv: not applied: …"],   // the package's own bwrap options, never applied
        "check": true,                 // true: any bwrap option or extraPreBwrapCmds (report CHECK)
        "multiarchFilter": true        // the root's multiarch grant is in effect: no socket-family filtering (report CHECK)
      },
      "x11": {                         // the X11 policy of this group (docs/wayland-only.md 2.5)
        "mode": "wayland-preferred",   // the configured policy (apps.<name>.x11, else the global x11)
        "effective": "wayland-preferred", // options.x11 of the profile: "flatpak" when 2.6 kept X11
        "action": "fallback",          // none | fallback | kept-x11-only | kept-x11-client | denied | no-display
        "detection": {                 // only when the X11 client detection ran (docs/wayland-only.md 2.6)
          "found": true,               // Wayland window code (xdg_wm_base) in what the app runs
          "evidence": "gnome-text-editor-51.0/bin/.gnome-text-editor-wrapped -> gtk4-4.24.1/lib/libgtk-4.so.1.2400.1",
          "programs": ["bin/gnome-text-editor"],  // what was searched
          "complete": true,            // false: a bound of the Wayland search left something out (X11 removed)
          "x11": null                  // X11-only evidence (action kept-x11-client), searched only after a complete
                                       // search found no Wayland window code: {"evidence": "bin/xterm -> xterm-412/bin/.xterm-wrapped",
                                       //  "program": "xterm-412/bin/.xterm-wrapped", "symbol": "XtOpenApplication"}
        },
        "userGranted": false,          // the rewritten/denied X11 came from apps.<name>.permissions
        "withNetwork": false,          // X11 kept together with shared=network (signal scope only)
        "withheldWithNetwork": false,  // X11 withheld from an app with shared=network
        "tcpWithHome": false           // ... that can also read the X cookie (home/host): a TCP X server stays usable
      },
      "landlock": "auto",              // effective options.landlock
      "dynamicLauncher": false         // options.dynamicLauncher (null for passthrough groups)
      // "userNamespaces": true        // apps.<name>.allowUserNamespaces (absent: off)
      // "passthrough": "<reason>"     // a group left alone inside a wrapped package (appId null for launcher entries)
  } ],
  "unwrappedBins": [],                // foreign bins of an aggregate that belong to no GUI group
  "droppedPropagated": [],
  "swept": [],                        // launch points and host-loaded trees removed (architecture.md 5.4)
  "exports": [],                      // export sanitisation (architecture.md 5.4.1):
                                      //  [{ output, file, action: "sanitised"|"removed", appId, detail }]
  "ignoredMarkers": [],               // system-component marker files that start nothing of the package
  "unsandboxedGui": [],               // passthrough system or desktop component: its qualifying desktop entries
  "chromiumSandbox": [],              // where a Chromium/Electron sandbox helper was found
  "desktopComponents": {              // architecture.md 5.1.1
    "mode": "unsandboxed",            // or "report-only"
    "detected": []                    // [{ owner, evidence: [..], sandboxed }]
  },
  "launcherOnly": false               // architecture.md 5.1.2
}
```

---------------------------------------------------------------------------
## 4. Nix library (`lib/default.nix`)

```nix
{ pkgs
, lib ? pkgs.lib
, flatnix-run ? pkgs.callPackage ../launcher/package.nix { }
, seccomp-filters ? pkgs.callPackage ../seccomp/filters.nix { }
, database ? pkgs.callPackage ../db { }
, mkprofile ? pkgs.buildPackages.callPackage ./mkprofile/package.nix { }
}:
{
  # Wrap one package. Returns a derivation (wrapper) or `package` itself
  # (eval-time identity rules, architecture.md 5.1).
  wrapPackage =
    { package
    , appId ? null                # force the app id (resolution step 1)
    , permissions ? [ ]           # finish-args strings, `flatpak override` syntax (section 5.3)
    , replacePermissions ? false  # base layer = empty context instead of DB/strict
    , extraBinds ? [ ]            # [ { src; dest ? src; mode ? "ro"; optional ? false; create ? false; } ]
    , environment ? { }           # attrsOf (nullOr str); null = unset
    , envPassthrough ? [ ]        # extra host env names
    , hostTheming ? null          # null = options.hostTheming; bool overrides it for this package
    , x11 ? null                  # X11 policy of this app (null: options.x11)
    , landlock ? null             # Landlock scoping of this app (null: options.landlock)
    , dynamicLauncher ? false     # let this app reach the DynamicLauncher portal (architecture.md 6.7)
    , allowUserNamespaces ? false # profile options.userNamespaces (README "Firefox-based browsers"); opt-in only
    , policy ? "strict"           # "strict" | "unsandboxed": for unmatched apps
    , desktopComponents ? "unsandboxed"  # or "report-only" (architecture.md 5.1.1)
    , force ? false               # ignore no-gui/system-component/builtin-exclude passthrough
    , userLauncher ? false        # the caller wrote this launcher package (as security.flatnix.userLaunchers; architecture.md 5.1.2)
    , overrides ? { }             # module apps.* (attrsOf the same shape as above, keyed by pname or appId)
    , options ? { }               # { readOnlyRoot ? true; waylandSecurityContext ? "auto"; systemdScope ? true; documentPortal ? true; a11yBus ? true; runtimeOverrides ? false; hostTheming ? true; x11 ? "wayland-preferred"; landlock ? "auto"; dynamicLauncher ? false; }
    , hostClosures ? { index = [ "/etc/flatnix/host.json" ]; fallback = "nix-store"; }
    , tools ? { }                 # { nixStore ? "/run/current-system/sw/bin/nix-store"; gpgconf ? "/run/current-system/sw/bin/gpgconf"; bwrap ? …; xdgDbusProxy ? …; }
    , fhs ? { }                   # { enable ? true; }: FHS mode for buildFHSEnv packages (architecture.md 5.10)
    }: <derivation>;

  # What the modules use: a single-argument function suitable for `apply = map (mkWrapFn cfg)`.
  # Applies all eval-time identity rules (non-drv, flatnixSkip, flatnixWrapped, home-manager-path,
  # excludes, apps.<pname>.enable = false) and selects the relevant `overrides` (architecture.md 5.9).
  mkWrapFn =
    { overrides ? { }, policy ? "strict", desktopComponents ? "unsandboxed", exclude ? [ ]
    , useBuiltinExcludes ? true, extraPackagesToWrap ? [ ], options ? { }, hostClosures ? { … }
    , tools ? { }, fhs ? { }
    , userLaunchers ? { paths = [ /* store paths */ ];
                        # Home Manager: what each xdg.desktopEntries.<key> says (architecture.md 5.1.2)
                        desktopEntries = { "<key>.desktop" = { exec; name; icon; path; actions = { "<action>" = exec; }; }; }; } }:
    pkg: <pkg or wrapper>;

  wrapPackages = cfg: map (mkWrapFn cfg);
  # Profiles only ($out/<appId>.profile.json, <appId>.closure, manifest.json at the top of $out).
  mkProfile = args: <derivation>;
  resolveAppId = { package, appId ? null, overrides ? { }, policy ? "strict", desktopComponents ? "unsandboxed", userLauncher ? false }: <classification JSON derivation>;
  parseFinishArgs = [ "--share=network" ... ]: <context layer JSON derivation>;   # build fails on invalid strings
  strictContext = { shared = [ "ipc" ]; sockets = [ "fallback-x11" "wayland" ]; devices = [ "dri" ]; features = [ ]; filesystems = [ ]; persistent = [ ]; };
  builtinExcludes = [ /* pnames from lib/data/excludes.json */ ];
  # Report derivation (builder: `flatnix-mkprofile report`): report.json + report.txt.
  report = cfg: packages: <derivation>;
  # The same, with other reports appended as sections (the NixOS report
  # appends each Home Manager user's): sections = [ { label; report = <report derivation>; } ].
  reportWithSections = cfg: packages: sections: <derivation>;
  # A cli sandbox (cli-sandbox.md 6.1): arguments as the module entry
  # security.flatnix.cli.<name>, plus nixPackage (put on PATH with
  # allowNixDaemon), hostClosures, tools and options.systemdScope. Returns the
  # wrapper (hiPrio; passthru flatnixWrapped and
  # flatnixCli = { name; appId; profile; shellPath; }).
  wrapCli = { name, package ? null, programs ? null, ... }: <derivation>;
  # flatnix-shell for an attrset name -> wrapCli result.
  mkCliShell = { entries, default ? null }: <derivation>;
  mkprofile = <the builder package>;
}
```

The flake exposes this as `lib.mkFlatnix pkgs`, as `lib.<system>` (the
flake's nixpkgs) and as `lib.wrapPackage { pkgs, package, ... }`.

### 4.1 Wrapper derivation attributes (structured attrs, read by `mkprofile wrap`)

```nix
{
  name = package.name; pname = package.pname or …; version = package.version or …;
  outputs = package.outputs or [ "out" ];
  __structuredAttrs = true;
  builder = "${mkprofile}/bin/flatnix-mkprofile"; args = [ "wrap" ];
  outputs = [ first output ] ++ outputsToInstall;   # only these are built (see 4.2)
  allowSubstitutes = false; preferLocalBuild = true;
  exportReferencesGraph.closure = map (o: package.${o}) outputsToInstall
                                  ++ [ bash coreutils flatpak-xdg-utils ]
                                  ++ [ fhsEnv.rootfs fhsEnv.init ];   # FHS mode only
  flatnix = {
    specVersion = 1;
    package = { name; pname; version; mainProgram; homepage; outputs = { out = "/nix/store/…"; … };
                outputsToInstall = [ "out" ];
                # a launcher the configuration wrote, or null (architecture.md 5.1.2):
                # { desktopIds = null (all) | [ "<key>.desktop" ]; via = "security.flatnix.userLaunchers" | "xdg.desktopEntries.<key>";
                #   expect = null | { exec; name; icon; path; actions; } (Home Manager: what the entry must say) }
                userLauncher = null; };
    db = { permissions = "${database}/share/flatnix/flathub-permissions.json";
           runtimes = "…/flathub-runtimes.json"; desktopIndex = "…/desktop-id-index.json"; meta = "…/flathub-permissions.meta.json"; };
    data = { aliases = ./data/aliases.json; excludes = ./data/excludes.json; nixOverrides = ./data/nix-overrides.json; };
    policy = "strict"; force = false; appIdOverride = null;
    desktopComponents = "unsandboxed";   # or "report-only" (architecture.md 5.1.1)
    overrides = { "<pname or appId>" = { appId; enable; permissions; replacePermissions; extraBinds; environment; envPassthrough; hostTheming; x11; landlock; dynamicLauncher; }; };
    overrides = { "<pname or appId>" = { appId; enable; permissions; replacePermissions; extraBinds; environment; envPassthrough; hostTheming; x11; landlock; allowUserNamespaces; }; };
    # local-only packages and user launchers: the other packages' `apps.<pname>` entries,
    # for the targets of launcher entries (architecture.md 5.1.2); { } otherwise
    launcherOverrides = { "<pname>" = { … }; };
    launcher = "${flatnix-run}/bin/flatnix-run";
    shell = "${pkgs.runtimeShell}";       # shebang of bin/* scripts
    fhs = { binSh = "${bash}/bin/sh"; usrBinEnv = "${coreutils}/bin/env"; };
    # null, or for a buildFHSEnv package (architecture.md 5.10):
    fhsEnv = { disabled = false; rootfs = "${package.fhsenv}"; init = "<eval-time init script>";
               launchers = "<fhs-launchers derivation: bin/<name> per launcher, launchers.json>";
               multiArch; extraBwrapArgs = [ … ]; extraPreBwrapCmds = "…"; privateTmp;
               triplet = "x86_64-linux-gnu"; };   # or { disabled = true; }
    extraPath = [ "${flatpak-xdg-utils}/bin" "${coreutils}/bin" "${bash}/bin" ];
    propagated = [ /* wrapped propagatedUserEnvPkgs store paths (eval-time) */ ];
    profileDefaults = { hostClosures; seccomp.filtersDir = "${seccomp-filters}"; tools = { bwrap; xdgDbusProxy;
                        waylandSecurityContext = "builtin"; nixStore; gpgconf; };
                        flatpakInfo = { runtime = "runtime/org.flatnix.Platform/${arch}/${lib.trivial.release}";
                                        branch = "stable"; arch; flatpakVersion = pkgs.flatpak.version; };
                        options = { … }; };
  };
  passthru = (package.passthru or { }) // { unwrapped = package; flatnixWrapped = true; flatnixSpec = spec; };
  # (merged into the result's top-level attributes, as mkDerivation does)
  meta = package.meta or { };     # outputsToInstall, priority, mainProgram, license preserved
}
```

`exportReferencesGraph` with structured attrs gives `closure` in the attrs
JSON as a list of `{path, references, …}` objects. mkprofile computes each
group's sub-closure from it (architecture.md §5.1.4, §5.8).

### 4.2 Wrapped output layout

The wrapper derivation builds the package's first output and its
`outputsToInstall`. For each of those that contains `bin/`, `sbin/`,
`share/applications`, `share/dbus-1/services`, `lib/systemd/user`,
`share/systemd/user` or `etc/xdg/autostart`:

```
$out/
  bin/<x>, sbin/<x>                 sh script: exec <flatnix-run> --profile <P> -- <original bin/x> "$@"
                                    (every executable entry, dotfiles included; non-executables stay symlinks)
  share/applications/<orig>.desktop rewritten copy (Exec/TryExec/Actions, X-Flatpak=<appId>, DBusActivatable rule)
  share/applications/<appId>.desktop  hidden alias (only if the primary basename differs)
  share/dbus-1/services/<name>.service  rewritten (only names == appId, prefixed "<appId>.", or owned per policy)
  lib/systemd/user/*, share/systemd/user/*, etc/xdg/systemd/user/*
                                    rewritten: every Exec*= through the launcher; <unit>.wants/ etc. links removed
  share/fish, share/bash-completion, share/zsh, etc/profile.d, lib/qt-*, lib/gtk-*, lib/gstreamer-1.0, …
                                    removed (code that host programs load; architecture.md 5.4)
  etc/xdg/autostart/*.desktop       rewritten
  share/flatnix/<appId>.profile.json   one per group
  share/flatnix/<appId>.closure        one per group
  nix-support/flatnix-manifest.json    classification JSON (section 3), primary output only; also the
                                       "already wrapped" marker (trusted only after verification).
                                       Under nix-support/ so that buildEnv never links it (two wrapped
                                       apps in one profile do not collide)
  nix-support/propagated-user-env-packages   re-emitted (wrapped) list; omitted if empty
  everything else                   symlinks into the original output (cp -rs semantics; directories are real dirs)
```

The result's other outputs (`dev`, `debug`, `doc`, …) are inert mirrors of
the original package's outputs: links to their documentation, header,
build-metadata and debug-symbol trees only (architecture.md §5.7), built
only when a profile selects them, never by wrapping. The default profile path
used by D-Bus services, autostart entries and units is that of the group that
owns the file.

---------------------------------------------------------------------------
## 5. Module options

Declared once in `modules/common-options.nix`. NixOS and HM use the same
names under `security.flatnix`.

| option | type | default | meaning |
|---|---|---|---|
| `enable` | bool | `false` | turn on wrapping |
| `package` | package | `pkgs.callPackage ../launcher/package.nix { }` | provides `bin/flatnix-run`, `bin/flatnix-spawn` and `bin/flatpak-shim` |
| `database` | package | `pkgs.callPackage ../db { }` | Flathub DB (db/README.md) |
| `seccompFilters` | package | `pkgs.callPackage ../seccomp/filters.nix { }` | 16 Flatpak BPF filters plus 16 flatnix-only `userns` and 16 flatnix-only `nsnomount` variants |
| `defaultPolicy` | enum `"strict"` `"unsandboxed"` | `"strict"` | unmatched apps: strict profile, or pass through unwrapped |
| `desktopComponents` | enum `"unsandboxed"` `"report-only"` | `"unsandboxed"` | detected desktop components (architecture.md §5.1.1): pass through, or sandbox anyway; the report lists them either way |
| `userLaunchers` | list of packages | `[ ]` | launcher packages the configuration wrote (architecture.md §5.1.2), compared by store path; Home Manager adds its `xdg.desktopEntries` (in the Home Manager module the NixOS list comes first) |
| `apps` | attrsOf (submodule, below) | `{ }` | per-app overrides; key = pname (eval-time match) or app ID (build-time match) |
| `exclude` | listOf (either str package) | `[ ]` | never wrap (str = pname; package compared by `lib.getName`) |
| `useBuiltinExcludes` | bool | `true` | apply `lib/data/excludes.json` |
| `warnBroadGrants` | bool | `false` | one informational warning listing wrapped packages whose eval-time app ID (`apps.<pname>.appId` or a `byPname` alias) has a Flathub `filesystems=home`/`host`/`host-os`/`host-root` grant not revoked by overrides |
| `databaseMaxAgeDays` | nullOr positive int | `90` | warn when the Flathub DB is more than this many days older than the nixpkgs date (`lib.trivial.versionSuffix`; impure evaluation: the current time when later); `null` = off (updates.md §1) |
| `permissionChanges.onActivation` | bool | `true` | print the permission changes against the running generation on activation (updates.md §2.2) |
| `permissionChanges.baseline` | nullOr path | `null` | a permission manifest; evaluation compares its `flathub` sections with the current DB (updates.md §2.3) |
| `permissionChanges.baselineCheck` | enum `"warn"` `"error"` | `"warn"` | a baseline difference is a warning or a failed assertion |
| `extraPackagesToWrap` | listOf package | `[ ]` | force-wrap these (ignores no-gui, system-component and builtin excludes, but not `exclude`). On NixOS they are also added to `environment.systemPackages`; in HM, to `home.packages` |
| `fhs.enable` | bool | `true` | FHS mode for `buildFHSEnv` packages (architecture.md 5.10); `false` passes them through (reason `fhs-disabled`). NixOS warns when a wrapped multi-arch FHS package is installed without `hardware.graphics.enable32Bit` |
| `wrapServicePackages` | bool | `true` | NixOS only: also `apply` on `services.dbus.packages` (architecture.md §8.1) |
| `wrapSystemdPackages` | bool | `true` | NixOS only: also `apply` on `systemd.packages` (user units of GUI apps run sandboxed) |
| `extraHostClosureRoots` | listOf package | `[ ]` | NixOS only: extra roots precomputed into `/etc/flatnix/host.json` |
| `documentPortal` | bool | `true` | profile option: document portal mount and file forwarding |
| `a11yBus` | bool | `true` | profile option: proxy the accessibility bus (`false` = Flatpak's `no-a11y-bus`) |
| `runtimeOverrides` | bool | `false` | profile option, experimental: merge `/etc/flatnix/overrides` and `$XDG_DATA_HOME/flatnix/overrides` at launch (roadmap-v2.md section 5) |
| `hostTheming` | bool | `true` | profile option: show the host's GTK themes, `~/.themes`, `~/.icons` and toolkit configuration read-only (architecture.md 6.13) |
| `tools.{bwrap,xdgDbusProxy,nixStore,gpgconf}` | nullOr str | `null` | internal: host tool paths written into profiles; `bwrap` must be a plain store path (never setuid) |
| `homeManager.enable` | bool | `true` | NixOS only: inject the HM module into `home-manager.sharedModules` when HM's NixOS module is present |
| `hardening.readOnlyRoot` | bool | `true` | profile `options.readOnlyRoot` |
| `wayland.securityContext` | enum `"auto"` `"require"` `"off"` | `"auto"` | profile option |
| `x11` | enum `"flatpak"` `"wayland-preferred"` `"deny"` | `"wayland-preferred"` | profile `options.x11`: the X11 policy layer (architecture.md §5.3 item 5, docs/wayland-only.md) |
| `landlock` | enum `"auto"` `"require"` `"off"` | `"auto"` | profile `options.landlock`: Landlock IPC scoping (architecture.md §6.9) |
| `systemdScope` | bool | `true` | profile option |
| `hostClosureFallback` | enum `"nix-store"` `"none"` | `"nix-store"` | profile `hostClosures.fallback` |

| `cli` | attrsOf (submodule) | `{ }` | sandboxes for command-line tools; the submodule's options are listed in cli-sandbox.md §6.1. Independent of `enable` |
| `cliShell.default` | nullOr str | `null` | the `cli` entry `flatnix-shell` uses without `-s` |

`apps.<name>` submodule:

| option | type | default | meaning |
|---|---|---|---|
| `appId` | nullOr str | `null` | force the app ID (only meaningful when `<name>` is a pname) |
| `enable` | bool | `true` | `false` = do not wrap the package (pname key) or the app (appId key: passthrough at build time) |
| `permissions` | listOf str | `[ ]` | finish-args (§5.3), applied in order after the DB layer |
| `replacePermissions` | bool | `false` | start from an empty context instead of the DB entry or strict |
| `extraBinds` | listOf (submodule `{ src; dest ? null; mode ? "ro" (enum ro rw dev); optional ? false; create ? false; }`) | `[ ]` | profile `permissions.extraBinds` |
| `environment` | attrsOf (nullOr str) | `{ }` | like `--env=K=V` (null = `--unset-env=K`); not filtered |
| `envPassthrough` | listOf str | `[ ]` | profile `options.extraEnvPassthrough` |
| `hostTheming` | nullOr bool | `null` | profile `options.hostTheming` for this app (`null` = the global option) |
| `x11` | nullOr (enum `"flatpak"` `"wayland-preferred"` `"deny"`) | `null` | this app's X11 policy (null: the global `x11`); the only way to keep raw `x11` next to `wayland` under `wayland-preferred` |
| `landlock` | nullOr (enum `"auto"` `"require"` `"off"`) | `null` | this app's Landlock scoping (null: the global `landlock`) |
| `dynamicLauncher` | bool | `false` | profile `options.dynamicLauncher`: the app may call the DynamicLauncher portal (architecture.md §6.7); on when any entry of the app (pname or app ID key) sets it; the report marks it with a `CHECK` |
| `allowUserNamespaces` | bool | `false` | profile `options.userNamespaces`: no `--disable-userns`, the `nsnomount` seccomp variant (namespaces and `chroot`, no mount syscalls; README "Firefox-based browsers"); never set by flatnix; a build error with `chromiumSandbox = "zypak"`; report `CHECK` |

`system.build.flatnixCliReport` (NixOS) is a text file listing every
enabled `cli` entry with its grants (`CHECK` for the Nix daemon, user
namespaces and the whole store; each bind with its mode and the paths
kept read-only inside it). The same list is a section of
`system.build.flatnixReport` and of `home.flatnixReport` (label `cli
sandboxes (security.flatnix.cli)`, with the entries of that NixOS or Home
Manager configuration; `report.json` of the section:
`{ schemaVersion, cli: [ { name, appId, package, grants } ] }`).

Read-only results: `system.build.flatnixReport` (NixOS) and
`home.flatnixReport` (HM): a derivation with `report.json` and `report.txt`
listing every candidate package, its decision, reason, app ID, method and
source. `report.json` also has a top-level `broadGrants` list
(`[{ package, pname, appId, filesystems }]`): the groups of wrapped packages
whose manifest `broadGrants` is not empty; `report.txt` marks those groups
`NOTE` and repeats the list at the end. `sharedAppIds`
(`{ <appId>: [ package, ... ] }`) lists app IDs that sandboxed groups of
more than one package use without a Flathub match (two unmatched packages
with the same `pname`, or a package that claims another's own ID): they
share `~/.var/app/<appId>` and portal permissions, and `report.txt` marks
them `CHECK` (security audit 2026-12-16). `unsandboxedComponents`
(`[{ package, owner, evidence, desktopFiles? }]`; `desktopFiles` for a
component started by launcher entries of another package) and
`unsandboxedLaunchers`
(`[{ package, desktopFiles, reason, evidence }]`) list what stays
unsandboxed because of a package-level signal or a launcher entry
(architecture.md §5.1.1, §5.1.2; entries that start an already wrapped
program are not listed); `report.txt` repeats them in sections
`Unsandboxed: desktop components` and `Unsandboxed: launcher entries`. Groups on the strict
profile with an `own-id` or `synthesized` app ID and no `apps.*` layer are
marked `CHECK: unknown app sandboxed with the strict profile …` (for
launcher entries, with a pointer to `userLaunchers`). Launcher entries left
alone that the configuration did not write are marked `CHECK`. The
module's Spawn availability (`spawn.available`, `spawn.status`;
spawn.md §2.4) is `report.json`'s top-level `spawn`
(`{ available, status }`) and `report.txt`'s first line
(`Spawn: <status>`, e.g. `Spawn: off (Flatpak enabled, see warning)`);
each group carries its `spawn` access (manifest `spawn`; `spawnPerApp`:
whether it comes from `apps.<name>.spawn`), and while Spawn is off every
group whose `apps.<name>.spawn` is `sandbox` or `all` is marked
`CHECK: Spawn access <access> but Spawn is <status>; its Spawn calls fail`
(access from `spawn.defaultAccess` alone is not: the `Spawn:` line covers
every app).
`report.json`'s top-level `database` is `{ generated, age }` (`age`:
`{ generated, days, maxDays, reference, referenceSource, stale }` from the
modules, or null), and `report.txt` has a `Flathub database: generated …`
line after the `Spawn:` line, followed by a `CHECK` line when the database is
older than `databaseMaxAgeDays` (updates.md §1). Each group carries `eol`
(`{ message, rebasedFrom?, rebasedMessage? }` or null), marked `NOTE` in
`report.txt` (updates.md §3).
The NixOS report ends with one section per Home Manager user that loads the flatnix
module (`=== Home Manager user <name> (…) ===` in `report.txt`, `sections`
in `report.json`).

NixOS module behaviour:
* Re-declare `environment.systemPackages`, `users.users.<n>.packages`
  (through `attrsOf (submodule { options.packages = mkOption { apply = … }; })`)
  and, if `wrapServicePackages`, `services.dbus.packages`, with **only**
  `apply` (plus `type` for the submodule). The apply is the identity when
  `!enable`. Before adding the `apply` on `services.dbus.packages`, verify
  that nixpkgs declares none on it (`lib/modules.nix` throws on two
  applies).
* `environment.etc."flatnix/host.json".source`: generated with closureInfo
  roots as in architecture.md §6.4.
* With `enable`: `environment.etc."flatnix/permissions.json".source` (also
  `system.build.flatnixPermissions`), the permission manifest of the hooked
  package lists written by `flatnix-permissions-diff --write-manifest`; the
  activation script `flatnixPermissions` (`supportsDryActivation`) compares
  it with `/run/current-system`'s; `flatnix-permissions-diff` in
  `environment.systemPackages` (updates.md §2). Home Manager links the
  manifest as `<generation>/flatnix-permissions.json`
  (`home.extraBuilderCommands`) and compares `$oldGenPath` with
  `$newGenPath` after `linkGeneration`.
* `lib.optionalAttrs (options ? home-manager)` adds
  `home-manager.sharedModules = [ ../modules/home-manager.nix ]` with defaults
  taken from the NixOS config.
* Assertions and warnings: assert `security.allowUserNamespaces` and a
  non-zero `max_user_namespaces` (bwrap needs unprivileged userns), and
  that no tool path is setuid or outside the store. Warn when
  `!xdg.portal.enable` (no file access for strict apps), when HM is used
  with `useUserPackages` but `homeManager.enable = false`, and the
  diagnostics of architecture.md §4.4 (raw store-path launches, unmatched
  `apps` keys, built-in-excluded editors/launchers/admin tools).
* Must not read `config.environment.systemPackages`,
  `config.system.path` or `config.environment.etc` (except the specific
  `fonts`, `asound.conf` and `alsa` sources) anywhere `wrap` depends on.

HM module behaviour: re-declare `home.packages` with `apply` only. Defaults
come from `osConfig.security.flatnix` when `osConfig` is available. Then
`hostClosures.index = [ "/etc/flatnix/host.json" ]`; standalone it is `[ ]`
with fallback `nix-store` and `tools.nixStore = "${config.nix.package or pkgs.nix}/bin/nix-store"`.

### 5.3 Accepted finish-args (for `permissions`)

These are the `flatpak override` / `flatpak run` context options, parsed by
the port of Flatpak's option parser (`flatnix-mkprofile parse-finish-args`):
`--share=`, `--unshare=`, `--socket=`, `--nosocket=`, `--socket-if=`,
`--device=`, `--nodevice=`, `--device-if=`, `--allow=`, `--disallow=`,
`--allow-if=`, `--filesystem=`, `--nofilesystem=`, `--persist=`,
`--env=K=V`, `--unset-env=K`, `--own-name=`, `--talk-name=`,
`--no-talk-name=`, `--system-own-name=`, `--system-talk-name=`,
`--system-no-talk-name=`, `--a11y-own-name=`, `--add-policy=S.K=V`,
`--remove-policy=S.K=V`, `--usb=`, `--nousb=`, `--usb-list=`, and
`--share-if=`. Stricter than Flatpak, an `--env`/`--unset-env`
name or an `S.K` of `--add-policy`/`--remove-policy` must be a name
`/.flatpak-info` can hold as written (docs/profile-schema.md,
`environment`). `--usb-list=` takes Flatpak's list syntax (lines, `#`
comment lines, `;`-separated queries, `!` for a hidden one); an invalid
query in it is an error (Flatpak skips it), empty items are skipped.
`--no-desktop` (no value) is accepted and ignored, as Flatpak ignores it.
Anything else, including `--env-fd` (an fd number means nothing in a Nix
option; use `--env=`), `--usb-list-file` (read the file at evaluation
time instead: `"--usb-list=${builtins.readFile ./usb-devices}"`) and
`--require-version`, is refused: by the
module option type at evaluation time (`permissions` is a list of "Flatpak
finish-arg string"), and by the builder as a **build error** that names the
offending app and string (e.g. for direct `wrapPackage` calls). Refused filesystems (architecture.md
§5.3) are a build error for user overrides, and are only dropped for the DB
layer.

---------------------------------------------------------------------------
## 6. v2 interfaces: Spawn, zypak, FHS mode

**Status:** §6.1, §6.2 (records, `FLATNIX_INSTANCE_ID`), `options.spawn` of
§6.3, the `spawn.*` and `apps.<name>.spawn` options of §6.5 and the checks
`spawn-units` and `vm-spawn` of §6.6 are **implemented** (P1, sandbox mode;
docs/spawn.md §12), and so are relaunches with `usr-fd`/`app-fd`, `fhs`,
`fhs.enable` and `vm-steam-fhs` (P3, docs/spawn.md §13). `command.wrapper`,
the zypak package, the `chromiumSandbox` options, the manifest fields
`innerSandbox`/`chromiumKind`/`gecko`, the reason `chromium-own-sandbox` and
the checks `eval-chromium-sandbox`, `vm-zypak`, `vm-zypak-off` are
**implemented** too (P0, P2; docs/spawn.md §13). When a part lands, merge it into the section it
extends.

### 6.1 `flatnix-spawn` (new binary in the launcher crate)

```
flatnix-spawn --flatnix-config=<store json> -- run [options…] <appId>/<arch>/<branch> [args…]
```

Not for direct use: it is the `FLATPAK` program of flatpak-portal, started
through a generated store script (`exec <flatnix-spawn> --flatnix-config=<json> -- "$@"`)
with the caller instance's `run-environ` as its environment and the
caller's fds already in place.

* Config JSON (`schemaVersion` 1, unknown keys refused): `realFlatpak`
  (absolute path or null) and `maxInstances` (positive int). Tools, seccomp
  filters and host-closure settings come from the caller's profile, named in
  its instance record. The module builds the program flatpak-portal runs as
  a compiled wrapper, `<flatnix-spawn-program>/bin/flatnix-spawn-program`
  (`modules/spawn.nix`).
* No flatnix markers (`FLATNIX_INSTANCE_ID` unset and no
  `--runtime=org.flatnix.Platform`): `execv(realFlatpak, [realFlatpak, "run", …])`
  with environ and fds untouched; exit 125 if `realFlatpak` is null.
* Both markers: request grammar, identity checks and sub-instance
  construction of spawn.md §3-§5; the process then supervises bwrap like
  `flatnix-run` (signals, exit status, architecture.md §6.12).
* Both markers without `--sandbox` (a **relaunch**, spawn.md §5.3; needs
  `options.spawn = "all"` and a caller that is not itself a sub-sandbox):
  the caller's profile is launched again by `flatnix-run`'s own code
  (`run::prepare_relaunch`) with the request's environment, cwd, exposes,
  `--unshare=network`, pid namespace (`--parent-share-pids`,
  `--parent-expose-pids`) and `--usr-fd`/`--app-fd`/`--app-path=`.
* One marker only: exit 125.
* Exit codes as `flatnix-run`: 125 refused request, 126 setup failure,
  else the payload's status. Messages on stderr prefixed `flatnix-spawn: `
  (they reach the journal of the portal unit).
* `FLATNIX_DEBUG=1` in the caller instance's `run-environ` (i.e. set when
  the caller was launched) logs every decision.

### 6.2 Changes to `flatnix-run`

* `run-environ` gets `FLATNIX_INSTANCE_ID=<id>` (an inherited value is
  dropped first).
* Writes the instance record `$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`
  (directory 0700, file 0600, atomic, `O_NOFOLLOW`; layout in spawn.md
  §3.2) before exec'ing bwrap, and removes it on exit; the instance GC
  removes stale records. §2.3's list of created files gains this path.
* Profile fields `command.wrapper` and `fhs` (§6.3) are honoured.
* No new command-line option: sub-instances are built by the library entry
  `flatnix::spawn` (`run::sub` for the bwrap argv) that `flatnix-spawn`
  calls. `flatnix-spawn --flatnix-config=<json> --print-bwrap-args -- run …`
  (dry run, same tokens as §2.2 plus `{fd:expose:<n>}`, `{fd:userns}`,
  `{fd:userns2}`, `{fd:pidns}`; `{fd:usr}`, `{fd:app}` with relaunches) is
  the debugging aid; it still performs the identity checks and only reads
  the host.

### 6.3 Profile additions (schemaVersion stays 1; all optional)

| field | type | meaning |
|---|---|---|
| `options.spawn` | `"none"` \| `"sandbox"` \| `"all"` (absent: `"none"`) | what Spawn requests from this app's instances are accepted (spawn.md §5.1). The builder writes `apps.<name>.spawn`, else `spawn.defaultAccess` (default `none`); apps in zypak mode get at least `sandbox`; no per-app-ID value |
| `command.wrapper` | array of absolute closure paths (≤ 4) | prepended to the command when the resolved command is one of `command.binaries` (zypak: `["<zypak>/bin/flatnix-zypak-launch"]`); the launcher refuses an entry outside `storeClosure` |
| `fhs` | object or absent | FHS mode (spawn.md §7.3): `rootfs` (store path), `init` (store path of the init script; becomes `command.default[0]`), `ldSoConf` (array of directories), `glibcEtc` (array of `<glibc>/etc` store paths), `multiArch` (bool), `dropped` (array of strings, informational) |

Validation: `command.wrapper` entries and `fhs.rootfs`/`fhs.init` must be in
`storeClosure`; `fhs.glibcEtc` entries must be `<closure path>/etc`.
`profile.schema.json` and profile-schema.md gain these fields with the
implementation.

### 6.4 Manifest additions

* per group: `innerSandbox`: `"zypak"` \| `"disabled"` \| absent;
  `chromiumKind`: `"chromium"` \| `"electron"` \| absent; `gecko`: `true` \|
  absent (report `NOTE`); `userNamespaces`: `true` \| absent
  (`apps.<name>.allowUserNamespaces`, report `CHECK`); `engine`: the evidence of the engine detection
  (spawn.md §6.5) or absent;
  `fhs`: `{ "rootfs": …, "dropped": [ … ] }` or absent;
* new passthrough reason `chromium-own-sandbox` (policy
  `unsandboxed-app`);
* layer names in `match.layers`: `nix-zypak:<base|program>` (and
  `nix-electron:`/`nix-chromium:` with the same reasons),
  `nix-fhs:multiarch`.

### 6.5 Module options (NixOS and Home Manager, `security.flatnix.…`)

| option | type | default | meaning |
|---|---|---|---|
| `spawn.enable` | bool | `true`; HM in NixOS inherits | Spawn for flatnix apps through flatnix's own `flatnix-flatpak-portal.service` (mode A, spawn.md §2.2); with `services.flatpak.enable` (standalone HM: a host Flatpak's portal found at activation) and neither this nor `interceptFlatpakPortal` set, flatnix gives way: nothing wired, a warning (spawn.md §2.4); set explicitly to `true` there it is an evaluation (HM: activation) error |
| `spawn.available` | bool, read-only | NixOS: computed; HM in NixOS: the NixOS value; standalone HM: `enable && spawn.enable` | whether Spawn for flatnix apps is wired; what Spawn-dependent features read (spawn.md §2.4); `apps.<name>.spawn` (sub-sandboxes, relaunches such as Steam's `"all"`) only takes effect when it is `true` |
| `spawn.status` | str, read-only | as `available` | the reason as one line, e.g. `off (Flatpak enabled, see warning)`; the report's `Spawn:` line |
| `spawn.interceptFlatpakPortal` | bool | `false`; HM in NixOS inherits | opt-in mode B: NixOS: drop-in `FLATPAK=<flatnix-spawn>` on the system Flatpak's `flatpak-portal.service` (needs `services.flatpak.enable`, ignored with a warning without it); standalone HM: flatnix's portal also serves real Flatpak apps (needs `realFlatpak`, ignored with a warning without it) |
| `spawn.defaultAccess` | enum `none` `sandbox` `all` | `none` | `options.spawn` for apps without `apps.<name>.spawn` (zypak apps get at least `sandbox`; relaunches need `all`, set per app, spawn.md §5.1) |
| `spawn.maxInstances` | positive int | `256` | live sub-instances per top-level instance |
| `spawn.flatpakPortalPackage` | package | `pkgs.flatpak` | provides `libexec/flatpak-portal` in mode A (mode B on NixOS uses `services.flatpak.package`) |
| `spawn.realFlatpak` | nullOr str | `null` (NixOS mode B: `${services.flatpak.package}/bin/flatpak`) | pass-through target for non-flatnix callers; only with `interceptFlatpakPortal` (ignored with a warning otherwise) |
| `chromiumSandbox.browsers` | nullOr enum `zypak` `disabled` `unsandboxed-app` | `null` = automatic: `zypak` if `spawn.available` else `unsandboxed-app` (before `vm-zypak` passed: always `unsandboxed-app`; `zypakByDefault` in `modules/wrap.nix`) | Chromium-family browsers |
| `chromiumSandbox.electron` | same | `null` = automatic: `zypak` if `spawn.available` else `disabled` | Electron apps |
| `zypakPackage` | package | `flatnix.packages.<system>.zypak` | zypak and `flatnix-zypak-launch` |
| `fhs.enable` | bool | `true` | wrap `buildFHSEnv` packages in FHS mode (`false`: they are passed through with reason `fhs-disabled`) |
| `apps.<name>.spawn` | nullOr (enum `none` `sandbox` `all`) | `null` | per-app `options.spawn` |
| `apps.<name>.chromiumSandbox` | nullOr (same enum as above) | `null` | per-app policy |

`chromiumSandbox.* = "zypak"` (global or per app) while Spawn is not
available (`spawn.available = false`: `spawn.enable = false`, or
`services.flatpak.enable` without `interceptFlatpakPortal`) is an
evaluation error. A wrapped multiarch FHS package without
`hardware.graphics.enable32Bit` gives a warning (NixOS).

### 6.6 Flake additions

`packages.<system>.zypak`; checks `spawn-units` (cargo tests of the
`spawn` module), `vm-spawn`, `eval-chromium-sandbox`, `vm-zypak`,
`vm-zypak-off`, `vm-steam-fhs` (spawn.md §10). `flatnix.lib.<system>.zypak`
is the same package; `wrapPackage` takes `chromiumSandbox` (per app) and
`chromiumSandboxDefaults` (`{ browsers; electron; }`, default
`unsandboxed-app`/`disabled`).
