# 5. What stays unsandboxed

Part of [Security trade-offs](../security-tradeoffs.md), which explains
the fields of each entry.

## 5.1 Desktop components, detected by package-controlled signals

- **What.** flatnix detects bars, shells, launchers, notification daemons,
  lock screens and display tools without program names. A package is a
  desktop component when its programs carry client code of privileged
  Wayland protocols of at least two kinds (a library of another package
  counts for one kind at most). It is also one when it ships a user unit
  bound to `graphical-session.target` (other than the activation unit of
  one of its own D-Bus names), or a D-Bus service for a
  session-infrastructure name such as `org.freedesktop.Notifications`. The
  units and services must start the package's own programs. By default a
  detected component is sandboxed like any other app and only reported;
  `desktopComponents = "unsandboxed"` leaves every detected component
  unwrapped.
- **Why.** These programs need privileges that a Flatpak-style
  sandbox withholds, so a sandboxed component may not work. But the
  signals are the package's own claim, so they cannot decide on their own
  that a package runs without a sandbox.
- **Risk.** With `desktopComponents = "unsandboxed"`, any package can
  escape the sandbox: two interface names in a binary, or a user unit
  bound to the graphical session, are easy to forge, and an update can add
  them to a package you already use. With the default, the risk is the
  other way round: a real component that is not among the built-in
  excludes (5.4) is sandboxed and may not work until you exclude it. A
  component with only one protocol kind, or with protocols loaded at run
  time, is not detected at all and is sandboxed either way.
- **Default.** `desktopComponents = "sandboxed"` (before 0.3 the default
  was `"unsandboxed"`, and `"sandboxed"` was called `"report-only"`, a
  name that still works with a warning). Every detected component is sandboxed, and the report
  lists it with its evidence and the `exclude` entry that exempts it in
  the section `CHECK: Sandboxed: desktop components`. The build output
  names it too, and `flatnix doctor` warns with the same `exclude` entry.
  Many common bars, shells, launchers and notification daemons are
  built-in excludes and stay unsandboxed by name (5.4), so they are not
  affected.
- **Who is affected.** Configurations whose session runs a desktop
  component that is not a built-in exclude, and anybody who installs
  packages from sources they do not trust.
- **How to decide.** After a rebuild, read the report's section or the
  `desktop components` line of `flatnix doctor`. For each component you
  use and trust, add its package name to `exclude`; it then runs
  unsandboxed, like any excluded package. `desktopComponents =
  "unsandboxed"` restores the old behaviour for every detected component
  at once, and the modules warn while it is set.
- **Recommended.** The default, with the components you use in
  `exclude`. A package then cannot become an unsandboxed desktop
  component by carrying these signals, and an update that adds signals to
  a package changes nothing. This covers desktop components only: system
  components (5.2) still stay unsandboxed, and `exclude` matches package
  names, so another package with the name of a listed component is left
  unsandboxed too. Inside NixOS the Home Manager module takes
  `desktopComponents` and `exclude` from the NixOS module; a standalone
  Home Manager configuration sets them itself. Permission changes on
  update are covered in 4.8.
- **Evidence.** [Desktop components](../flatpak-comparison.md#desktop-components);
  [architecture.md §5.1.1](../architecture.md#511-desktop-components). Checks:
  `eval-desktop-components` (the default, and both values reach the
  wrappers), `eval-warnings` (the warning for `"unsandboxed"`), and in
  `lib-tests` `component-panel` (sandboxed by default),
  `component-unsandboxed`, `component-excluded`, `components` and
  `report-components-sandboxed`. Unit tests in
  `lib/tests/test_mkprofile.py` (`test_package_opt_outs_report`) and
  `launcher/src/doctor_tests.rs` (`desktop_components_states`).

## 5.2 System components

- **What.** A package that ships a session file, a portal backend, a system
  D-Bus service or a polkit action is not sandboxed. Neither is one with a
  system unit that starts its own programs or names any other file of the
  package.
- **Why.** These packages are compositors, desktop shells, portal backends
  and privileged tools, which cannot work inside a Flatpak-style sandbox.
- **Risk.** As in 5.1 the signal is controlled by the package author: a
  package can ship such a file to stay unsandboxed.
- **Default.** Unsandboxed. The build log and the report flag such packages
  when they also have launcher entries.
- **Who is affected.** Packages that ship one of these files, and anybody
  who installs packages from sources they do not trust.
- **How to decide.** Check the report for packages flagged as system
  components that you expected to be sandboxed.
- **Recommended.** `extraPackagesToWrap` forces a package into the sandbox.
- **Evidence.** [architecture.md §1, §5.1](../architecture.md#51-what-gets-wrapped-classification);
  [`SECURITY.md`](../../SECURITY.md) lists this as out of scope.

## 5.3 Launcher entries and `userLaunchers`

- **What.** flatnix classifies desktop entries that hold nothing but a
  launcher by the program they start. A package's own attributes never
  make it trusted. An entry your configuration wrote (Home Manager's
  `xdg.desktopEntries`, or a package in `userLaunchers`) is trusted like
  your configuration. It gets the identity of the app it starts, and stays
  unsandboxed when it starts a script of yours or a program from `PATH`.
- **Why.** Your configuration is trusted; what a package declares about
  itself is not.
- **Risk.** A package listed in `userLaunchers` that starts something
  unsandboxed runs it unsandboxed.
- **Default.** `userLaunchers = [ ]`. Other launcher entries run as the app
  they start, or as an unknown app with the strict profile. The report
  lists the entries left alone under `Unsandboxed: launcher entries`.
- **Who is affected.** Users with launcher-only packages or Home Manager
  `xdg.desktopEntries`.
- **How to decide.** List a package in `userLaunchers` only if you wrote
  it.
- **Recommended.** List only packages you wrote.
- **Evidence.** [Launcher entries](../flatpak-comparison.md#launcher-entries);
  [architecture.md §5.1.2](../architecture.md#512-launcher-only-packages).
  Unit tests in `lib/tests/test_mkprofile.py`.

## 5.4 Built-in excludes and `defaultPolicy`

- **What.** Terminal emulators, desktop shells, file managers, editors and
  IDEs, FHS game launchers other than Steam (Lutris, Heroic, Bottles,
  `steam-run` and others) and admin tools stay unsandboxed by default. The
  list is `lib/data/excludes.json`. Apps without a Flathub match get the
  strict profile (`defaultPolicy = "strict"`).
- **Why.** The excluded programs need the host to do their job. A
  terminal's children are your shells, an IDE needs host toolchains and
  files, a file manager needs the whole file system and starts other apps,
  and an admin tool needs host devices, polkit or the system bus (the
  reasons in `lib/data/excludes.json`). Lutris, Heroic and Bottles stay
  excluded until each has a profile check and a VM test. `steam-run` runs
  arbitrary host programs, so it is sandboxed only on request.
- **Risk.** Excluded programs run with your full rights.
  `defaultPolicy = "unsandboxed"` leaves every unknown app unsandboxed.
- **Default.** Excludes applied; `defaultPolicy = "strict"`. flatnix warns
  about installed editors, launchers and admin tools that the list
  excludes.
- **Who is affected.** Everybody who installs one of the excluded programs.
- **How to decide.** Use a CLI sandbox (8) for terminal tools and coding
  agents. `extraPackagesToWrap` sandboxes an excluded package, and
  `useBuiltinExcludes = false` drops the list.
- **Recommended.** `defaultPolicy = "strict"`, and grant what an unknown app
  needs with `apps.<name>.permissions`.
- **Evidence.** [What stays unsandboxed](../flatpak-comparison.md#what-stays-unsandboxed)
  in the Flatpak comparison; [Built-in excludes](../configuration.md#built-in-excludes); [`SECURITY.md`](../../SECURITY.md).

## 5.5 Imperative installs and raw store paths bypass flatnix

- **What.** flatnix wraps `environment.systemPackages`,
  `users.users.<name>.packages` and Home Manager's `home.packages`. On
  NixOS it also wraps `services.dbus.packages` and `systemd.packages` by
  default. It does not see:
  - `nix profile install`, `nix-env -i`, `nix run` and `nix shell`. On
    NixOS the imperative profiles come first: `~/.nix-profile` and
    `~/.local/state/nix/profile`, then `/etc/profiles/per-user/<user>`,
    then `/run/current-system/sw`. This order holds for `XDG_DATA_DIRS` as
    well as for `PATH`, so an unwrapped copy's desktop entries and session
    D-Bus services with the same IDs shadow the wrapped ones in menus and
    in D-Bus activation, and its programs shadow the wrapped programs on
    `PATH`;
  - the other store-path uses of a package set through an option. Many
    modules add their `programs.<x>.package` to
    `environment.systemPackages`, which is wrapped (`programs.firefox`,
    `programs.thunderbird`). What escapes is the module's other uses of
    the store path: a unit `ExecStart`, a generated script or a
    configuration file that names `${cfg.package}/bin/<x>`. A
    `services.<x>.package` that is not installed is not wrapped at all;
  - a program started by its store path in your own configuration: a
    unit with `ExecStart=${pkgs.foo}/bin/foo`, a compositor key binding
    `exec ${pkgs.foo}/bin/foo`, a session variable such as `BROWSER`, or
    an autostart entry that points into the unwrapped package.
- **Why.** flatnix wraps the packages in the lists it is given at
  evaluation time. It cannot see what is installed or started outside
  them, and a store path in a string is the unwrapped package.
- **Risk.** Those programs run unsandboxed. A copy that comes first on
  `PATH`, in `XDG_DATA_DIRS` or among the session D-Bus services wins over
  the wrapped one, and nothing at launch shows the difference.
- **Default.** Not wrapped. flatnix warns at evaluation time about the
  store-path launches it can see:
  - Where it looks. NixOS: every enabled user unit's `ExecStart`, other
    `Exec*` keys (`ExecStartPre`, `ExecStop` and the rest), `script`,
    `preStart`, `postStart`, `environment` (with the `PATH` that `path`
    builds) and `serviceConfig.Environment`, every `environment.etc` file,
    `environment.sessionVariables`, `environment.variables` and
    `services.xserver.displayManager.sessionCommands`. A variable is
    reported once, under its own name, not again under
    `/etc/set-environment` or `/etc/pam/environment`, which are made from
    it. Home Manager: every user unit's
    `Service.Exec*` keys and `Service.Environment`, every `home.file`
    entry (`xdg.configFile` and `xdg.dataFile` included) and
    `home.sessionVariables`. For a file whose source is a derivation, the
    `text` of a `pkgs.writeTextFile` and the `buildCommand` of a
    `pkgs.runCommand` are read; HM's `sway` and `niri` modules and
    `xdg.autostart.entries` build their files this way. The build command
    is read as if it were the file, so a `runCommand` that runs a
    graphical program only to build the file warns as well.
  - What counts. In a unit's `ExecStart` and `script` and in an autostart
    entry (an `environment.etc` entry whose target is under
    `xdg/autostart/`), any reference to the package. Elsewhere only a
    reference to a program: `<out>/bin`, `<out>/sbin` or `<out>/libexec`,
    followed by anything that cannot continue a file name (`/`, a
    separator, a quote, `$`, a bracket, the end). An icon, a wallpaper or
    another data file of the package is not a launch.
  - Which packages. A package that is installed sandboxed and whose name
    looks like a graphical app (the last part of a Flathub app ID, a
    curated alias or an `apps` key). And a nixpkgs package that is
    installed nowhere in the configuration and that the curated data names
    as a graphical app (`lib/data/aliases.json` or an `apps` key), unless
    `exclude` or the built-in excludes leave it unsandboxed. The last parts
    of Flathub IDs also name many command-line tools and services (`pass`,
    `fuse`, `wine`), so they are not used for packages that are not
    installed.
  - The wrapper itself (`config.security.flatnix.wrapPackage`) and an
    override of the package are other derivations and never warn.

  `flatnix check` covers what evaluation cannot see. It is read-only and
  lists, for the user who runs it, the programs earlier on `PATH` and the
  desktop entries and session D-Bus services earlier in `XDG_DATA_HOME`
  and `XDG_DATA_DIRS` that have the name of a sandboxed copy but do not
  start through `flatnix-run`. D-Bus services are matched by their
  `Name=` key, as the bus does. A desktop entry that starts the sandboxed
  program by name, such as a menu editor's copy in
  `~/.local/share/applications`, and a hidden entry are not reported.
  Only a `flatnix-run` in the Nix store counts as the sandbox.
- **Who is affected.** Users who install or run GUI apps imperatively,
  name a program by store path in a configuration, or set packages
  through other options.
- **How to decide.** Install GUI apps through the declarative package
  lists. Where another option takes a package or a file names a program
  by store path, use the wrapper. To keep a program unsandboxed on
  purpose, list its package in `exclude`: the warning then stays quiet for
  it.
- **Recommended.** Use `config.security.flatnix.wrapPackage pkgs.foo`, for
  example in `programs.<x>.package`, a unit's `ExecStart` or
  `"${config.security.flatnix.wrapPackage pkgs.foo}/bin/foo"` in a
  compositor configuration. Run `flatnix check` after an imperative
  install and on a machine you did not set up yourself. To try an app
  without installing it, use `flatnix run` instead of `nix run` (5.7).
- **Evidence.** `eval-warnings` (a compositor configuration in
  `environment.etc` and `home.file`, a `writeTextFile` source, an
  autostart directory and an autostart target, `ExecStartPre`,
  `preStart`, `postStart`, a unit's `path` and `Environment`, the session
  variables, `environment.variables`, the X session commands, a path
  followed by `${PATH}`, and an app that is not installed, also in
  `ExecStart`, each warn; a wallpaper path, the wrapper, a disabled unit,
  an excluded app and an app installed unwrapped do not; a variable is
  reported once), `eval-home-manager-guards` (`xdg.configFile` with the
  real Home Manager, the app installed by Home Manager, by NixOS for
  everyone or for the user, or not at all; NixOS counts a Home Manager
  user's `home.packages` as installed), `eval-home-manager-nixos` (a real
  Home Manager configuration gives no warning) and
  `launcher/tests/flatnix_check_cli.rs` (`flatnix check` with a throwaway
  home, `PATH` and `XDG_DATA_DIRS`: a `flatnix-run` outside the store, a
  script without `#!` and a hidden entry; a D-Bus service under another
  file name; an `Exec` that names a FIFO).
  Not covered:
  - a store path inside another derivation is not followed: a script
    built with `pkgs.writeShellScript` that a unit runs, a file built
    with `pkgs.replaceVars` or `pkgs.substituteAll`, a desktop entry built
    as a package (`pkgs.makeDesktopItem` in a package list, Home Manager's
    `xdg.desktopEntries`);
  - a program outside `bin`, `sbin` and `libexec`, such as
    `<out>/lib/firefox/firefox` or an Electron app's own directory,
    except in a unit's `ExecStart` and `script` and in autostart entries;
  - apps that look like GUI apps only at build time;
  - `flatnix check` sees only the current user's session environment. For
    D-Bus services it reads `XDG_DATA_HOME` and `XDG_DATA_DIRS` of the
    shell that runs it; the bus uses its own environment and also reads
    `$XDG_RUNTIME_DIR/dbus-1/services`.
  [Packages installed through other options](../configuration.md#packages-installed-through-other-options);
  [Distribution and lifecycle](../flatpak-comparison.md#4-distribution-and-lifecycle)
  in the Flatpak comparison.

## 5.6 Package attributes that skip wrapping

- **What.** The hooks leave some packages unwrapped at evaluation time,
  before the builder looks at them:
  - a package with `passthru.flatnixSkip = true`. flatnix's own helper
    packages use it: the `flatpak` shim, `flatnix-migrate`, the `flatnix`
    command and `flatnix-permissions-diff`;
  - a flatnix wrapper (`flatnixWrapped`), but only one that the same
    settings made: wrapping its `unwrapped` package gives the same
    derivation and the same store path. The module's CLI sandboxes are
    recognised by store path. Any other package that carries
    `flatnixWrapped` is wrapped like every package;
  - Home Manager's environment `home-manager-path` in
    `users.users.<name>.packages`. The NixOS module recognises it by store
    path (each user's `home.path`); the library without the module, by
    its exact name;
  - the system profile `system-path` in `services.dbus.packages`,
    recognised by store path (`config.system.path`).

  `extraPackagesToWrap` overrides `passthru.flatnixSkip`.

  The builder then looks at the files of every package it gets. A package
  that ships flatnix's build-time marker
  (`nix-support/flatnix-manifest.json`) and whose own launch scripts,
  desktop entries and D-Bus services start a program named `flatnix-run`
  with a profile has the shape of a wrapper. The builder passes it through
  unchanged (`already-wrapped`), and leaves alone the entries of such a
  package inside another package. It checks only this shape. It cannot
  tell a wrapper made by another flatnix configuration from a package
  that ships files of the same shape with a `flatnix-run` of its own, or
  with desktop entries linked from another package (those are not
  checked). Evaluation already leaves alone the wrappers that these
  settings made, so every package the builder passes through this way was
  made elsewhere or forged. The builder records it (`foreignWrappers`),
  and `extraPackagesToWrap` wraps it.
- **Why.** flatnix's helper packages have no desktop entries and need no
  wrapper. Wrapping a wrapper again would only add a derivation, and a
  wrapper made elsewhere would start its own launcher inside a second
  sandbox. Home Manager's environment and the system profile hold
  packages that their own hooks have already wrapped one by one.
  `passthru.flatnixSkip` is kept because package authors were offered it
  as the way to opt out.
- **Risk.** Both ways out are in the package's hands, so a package from a
  source you do not trust can use them to run unsandboxed or with
  permissions of its own choosing: `passthru.flatnixSkip`, or files with
  the shape of a wrapper, which need no attribute at all. flatnix marks
  both and refuses neither. `flatnixWrapped` and the environment names no
  longer let a package skip wrapping by themselves. The library without
  the modules still leaves alone a package named exactly
  `home-manager-path`, unless you pass `homeManagerPaths`.
- **Default.** `passthru.flatnixSkip` is honoured, and the builder passes
  through packages with the shape of a wrapper. The warnings and `CHECK`s:
  - Both modules warn about every package that sets
    `passthru.flatnixSkip` in a list their hooks wrap, unless `exclude`
    lists it or it is one of flatnix's own. The lists are
    `environment.systemPackages`, `users.users.<name>.packages`, and
    `services.dbus.packages` and `systemd.packages` while
    `wrapServicePackages` and `wrapSystemdPackages` are on, or Home
    Manager's `home.packages`. The report, which covers system and user
    packages, marks its row
    `CHECK: opts itself out of sandboxing (passthru.flatnixSkip); list it in exclude to acknowledge`.
  - Both modules warn in the same way about every package in those lists
    that carries `flatnixWrapped` and that these settings did not make.
  - The report marks a package passed through as a wrapper
    `CHECK: passed through as a flatnix wrapper that this configuration did not make`,
    and a package that holds or starts such a wrapper
    `CHECK: leaves alone flatnix wrappers that this configuration did not make: <names>`.
    The second is left out for a wrapper whose launch files all start
    this configuration's launcher. The build log of the package warns as
    well.
- **Who is affected.** Users who install packages that set
  `passthru.flatnixSkip`, or that ship files with the shape of a wrapper.
  Also anyone who puts a wrapper made with other settings into a hooked
  list, for example a `wrapPackage` result with direct arguments, or a
  NixOS wrapper in Home Manager's `home.packages`: it is wrapped again,
  which adds one small derivation that the build passes through
  unchanged, with the warning and the `CHECK` above.
- **How to decide.** For each package that a warning or a `CHECK` names:
  if you know why it opts out or where the wrapper comes from, and you
  want it as it is, list it in `exclude`. To sandbox it with your
  settings, list it (or the package that holds the wrapper) in
  `extraPackagesToWrap`. A real wrapper made by another flatnix
  configuration then starts its own launcher inside your sandbox and may
  not start.
- **Recommended.** Acknowledge with `exclude` only packages whose source
  you trust, and use `extraPackagesToWrap` for the others. Build all your
  wrappers with one flatnix configuration, so that no package needs to be
  passed through as a wrapper.
- **Evidence.** [architecture.md §5.1, §5.6](../architecture.md#56-bundles-home-manager-and-opt-outs).
  Checks: `lib-tests` (the `eval-rules` cases for forged wrappers, a
  package that is its own `unwrapped`, a cycle, a wrapper's `drvPath`
  with another store path, `home-manager-path-x`, `homeManagerPaths`,
  `isClaimedWrapper` and the report's `selfOptOut`; `forged-wrapper` and
  `foreign-wrapper` build the wrappers), `eval-warnings` (both warnings
  for system, D-Bus service and unit packages and in Home Manager, their
  silencing by `exclude`, no warning for flatnix's own packages, an
  opt-out with forged wrapper attributes named by its own name and kept
  out of the permissions manifest), `eval-cli` (Home Manager leaves its
  CLI sandboxes alone), `eval-systemd-packages` (a fake `system-path` is
  wrapped) and `eval-home-manager-nixos` (a fake `home-manager-path` is
  wrapped). Unit tests: `test_package_opt_outs_report` and the
  `ForeignWrappers` class in `lib/tests/test_mkprofile.py` (a marker with
  a `flatnix-run` of the package's own, a marker with a linked desktop
  entry, wrappers inside another package, `extraPackagesToWrap`, the
  report lines).

## 5.7 `flatnix run` sandboxes the program, not the evaluation

- **What.** With `imperativeRun.enable`, `flatnix run <installable>`
  builds a flake's package with this configuration's builder and global
  settings and runs its program sandboxed, where `nix run` would run it
  unsandboxed (5.5). It evaluates a file the configuration installs
  (`/etc/flatnix/wrap.nix`, or `$XDG_DATA_HOME/flatnix/wrap.nix` with
  standalone Home Manager; the command's configuration names the file's
  store path). It evaluates the flake output in pure mode, as `nix run`
  does, and applies the file to it. The
  flake reference, attribute path and app ID reach
  the evaluation as JSON data in one string, never as Nix code. Pure mode
  reads a store path only by its content hash, so the command looks up the
  hashes of the file and the paths it refers to with `nix path-info`
  first. The builder uses the configuration's own store paths
  of `bwrap`, `xdg-dbus-proxy`, the shell and core utilities, and imports
  nixpkgs without user configuration or overlays. The wrapper
  differs from an installed app's in what the package may decide:
  - the app ID is `org.flatnix.run.<pname>`. Flathub matching, curated
    aliases and the package's own reverse-DNS ID (4.4, 4.11) are not used,
    and no `apps.<name>` entry applies. A synthesized ID of an installed
    package is never `org.flatnix.run` or below it, and of the IDs a
    package can bring, the launcher accepts `org.flatnix.run.<name>` only
    as a synthesized one;
  - every program is sandboxed: the built-in excludes, the
    desktop-component and system-component detection (5.1, 5.2, 5.4) and
    the pass-through of packages with the shape of a wrapper (5.6) do not
    apply;
  - `--app-id <id>` is the user's choice of app ID, as
    `apps.<name>.appId`: with a Flathub entry for it, the run gets that
    entry's permissions (4.2, 4.3 apply) and the app's data directory.

  The command runs the program only if the wrapper's manifest says a
  sandboxed group holds it and `bin/<program>` resolves into the wrapper
  itself; otherwise it refuses. It evaluates the configured file only if
  that resolves into the Nix store.
- **Why.** Trying an app should not mean running it unsandboxed. The
  identity rules are stricter than for installed apps because the
  package comes from any flake: a desktop entry, metainfo ID, program name
  or homepage that matches a Flathub app would otherwise give it that
  app's grants, such as `home`, which allows writing shell start-up files
  or autostart entries and so running code on the host. The host-escape
  filter of 4.3 covers only bus names. Installed apps keep the matching
  because your configuration chose the package.
- **Risk.** What `flatnix run` does not cover:
  - evaluation. Evaluating the flake runs its Nix code in the evaluator
    with your user's rights, as `nix run` does. Pure mode stops the code
    from reading environment variables and from reading a file by its
    absolute path, and keeps nixpkgs overlays and `config.nix` in the home
    directory out of the builder. It does not keep the user's files from
    the flake: a flake can name any file or directory the user can read
    as an input (for example `path:`, `git+file:` or `tarball+file:` URLs
    under the home directory, such as `~/.ssh`). Nix copies that input
    into the Nix store, which every local user can read, and the flake's
    code can read it and send it out, for example through a fixed-output
    derivation that fetches from the network. `nix run` does the same.
    The code can also fetch from the network, and import-from-derivation
    can build and run builders (inside the Nix build sandbox). An
    evaluation with `--impure` would add environment variables and files
    by absolute path to this, so `flatnix run` never passes it;
  - with `broadGrantsCheck = "error"`, `--app-id` with a Flathub ID whose
    entry has a broad filesystem grant fails to build: no
    `apps.<name>.acknowledgedBroadGrants` applies to a run (4.2);
  - `--app-id` with a Flathub ID gives the package that app's broad
    grants and data, whatever the package really is;
  - runs that share a pname share `~/.var/app/org.flatnix.run.<pname>`,
    also when they come from different flakes;
  - a run leaves no trace in the permissions manifest, so
    `flatnix-permissions-diff` and the report do not see it;
  - the optional shell alias in the configuration guide is a convenience:
    `command nix run`, scripts, non-interactive shells and programs that
    start `nix` bypass it;
  - the file the command evaluates refers to the nixpkgs source, which
    the system keeps for it.
- **Default.** Off. The command exists with `security.flatnix.enable`,
  but `flatnix run` refuses until `imperativeRun.enable` is set. flatnix
  installs no shell integration.
- **Who is affected.** Users who try apps with `nix run`, or who enable
  `imperativeRun`.
- **How to decide.** Enable it if you try GUI apps from flakes and want
  them sandboxed. It does not replace reading a flake you do not trust:
  the evaluation has the same reach as `nix run`'s pure evaluation, so a
  flake can read any file you can read by naming it as an input, and can
  send it out. Check a flake's `inputs` (and its `flake.lock`) for local
  `path:`, `git+file:` or `file:` URLs before you run it. Use `--app-id`
  only for a package you trust to be the app with that ID.
- **Recommended.** `imperativeRun.enable = true` if you use `nix run` for
  GUI apps; `flatnix run` without `--app-id`; install apps you keep
  through the package lists; run `flatnix check` after imperative
  installs.
- **Evidence.** [Running a package imperatively](../configuration.md#running-a-package-imperatively);
  `lib/imperative-run.nix`, `lib/wrapPackage.nix` (`wrapImperative`),
  `launcher/src/imperative.rs`. Checks: `vm-flatnix-run` (a local
  flake's package that claims a Flathub app's desktop ID and program name
  gets the strict profile, the run ID and the configuration's `x11`
  setting, runs with `/.flatpak-info`, a live instance directory and no
  home directory, and `--app-id` gives the Flathub entry; nixpkgs
  overlays and `config.nix` planted in the home directory, `NIXPKGS_CONFIG`
  and a `nixpkgs-overlays` entry in `NIX_PATH` leave the configuration's
  `bwrap` and `xdg-dbus-proxy` in place; the flake's code reads neither an
  environment variable nor a home-directory file by its absolute path),
  `eval-imperative-run` (off by default, the file and the command's
  configuration when on, `wrapImperative` ignores `apps` entries,
  excludes and a policy), `eval-home-manager-standalone` (the same for
  standalone Home Manager), `ImperativeRun` in
  `lib/tests/test_mkprofile.py` (no Flathub or own ID from the package,
  `--app-id` as an override), `launcher/tests/flatnix_run_cli.rs` (with a
  fake `nix`: values as data in a pure evaluation, a file outside the store not
  evaluated, a passed-through or missing program not run) and
  `unverified_app_ids_stay_out_of_reserved_namespaces` in
  `launcher/src/profile.rs`. Not covered: a test of the optional shell
  alias, and builds with import-from-derivation. Nothing checks or blocks
  flake inputs that name the user's files, because `nix run` allows them.

## 5.8 System units, boot hooks and browser hosts of a sandboxed package

- **What.** A sandboxed package can ship files in `lib/` that systemd or a
  browser starts:

  | Files | In the wrapper |
  |---|---|
  | System units that start another package's program or `/bin/sh` and name no file of the app's package | They stay as they are and run outside the sandbox. The report lists them as `CHECK`. |
  | System units that start the app itself, with `extraPackagesToWrap` | left out |
  | `.wants`, `.requires` and `.upholds` links in `lib/systemd/system`, and drop-ins for units the package does not ship | left out |
  | `lib/systemd/system-generators`, `system-environment-generators`, `system-sleep` and `system-shutdown` | left out |
  | Native messaging hosts in `lib/*/native-messaging-hosts` that start the app | They start it in its sandbox. |
  | Other native messaging hosts there | left out |

  The report and the build log name each file that is left out. A package whose
  system unit starts its own program or names any of its files is a system
  component (5.2). `ExecStart=<other>/bin/x --config <app>/share/x.conf` is
  enough. The package is not sandboxed at all, unless `extraPackagesToWrap`
  lists it.

  A package that you joined from several others can have a member that stays
  unsandboxed. It may be in `exclude`, be a system component or have
  `enable = false`. The files of this member stay as they are, with its units,
  boot hooks and browser hosts. The report has a line for it, such as
  `CHECK: foo-1.0 stays UNSANDBOXED (system-component:lib/systemd/system)`, and
  names these files. For your own `exclude` or `enable = false` it is a `NOTE`.

  A member can also be a flatnix wrapper itself. Its programs and browser hosts
  start in its own sandbox. Its system units do not, so the report lists them
  as `CHECK: systemd can start these files of the flatnix wrapper`.
- **Why.** The launcher needs a user's session. A system service has none, so
  a system unit cannot start through it. If you put a package into
  `systemd.packages` for its service, that service should keep working. A
  service runs only if something starts it, and you can see it in the report.

  Generators and hooks are different. systemd runs them as root at boot, on
  sleep or at shutdown, and nobody has to enable them. The package may be in
  `systemd.packages` only for a user unit. Generators for the user manager were
  already left out.

  A browser that is not sandboxed starts a native messaging host when an
  extension asks for it. The program would run with all your rights.
- **Risk.** A listed system unit runs with the rights its unit file gives it,
  often as root. As in 5.2, the package's author controls it.
- **Default.** As in the table. There is no option for it.
- **Who is affected.** Users who have a sandboxed app in `systemd.packages`,
  and users of an unsandboxed browser with an extension that talks to a
  program. NixOS reads units, generators and shutdown programs only from
  `systemd.packages`. It does not read `system-sleep` and
  `system-environment-generators` from packages. flatnix leaves them out too, in
  case your configuration links them.
- **How to decide.** Look for `system units`, `left out of the wrapper`,
  `systemd can start` and `stays UNSANDBOXED` in the report. To accept a member that is a system
  component, list it in `exclude`. If you need a generator, take it from the
  original package. The app stays sandboxed:

  ```nix
  systemd.packages = [
    (pkgs.runCommand "foo-generators" { } ''
      mkdir -p $out/lib/systemd
      ln -s ${pkgs.foo}/lib/systemd/system-generators $out/lib/systemd/
    '')
  ];
  ```

  If you need a native messaging host, install its package on its own. In a
  package that you joined yourself, list the host's package in `exclude`. Its
  files then stay as they are.

  The host can also be a helper inside the app's own package, such as
  `lib/foo/host`. Then make a small package that links only the manifest from
  the original. The app stays sandboxed. The helper runs outside the sandbox:

  ```nix
  pkgs.runCommand "foo-browser-host" { } ''
    mkdir -p $out/lib/mozilla/native-messaging-hosts
    ln -s ${pkgs.foo}/lib/mozilla/native-messaging-hosts/foo.json \
      $out/lib/mozilla/native-messaging-hosts/
  ''
  ```

  With the app in `exclude` the host works too, but then the app is not
  sandboxed.
- **Recommended.** Keep a sandboxed app out of `systemd.packages` if you do not
  need its units.
- **Evidence.** [architecture.md
  §5.4](../architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart).
  `SystemFiles` in `lib/tests/test_mkprofile.py` and the lib checks
  `idle-markers-ignored` and `extra-launch-points`. No test runs these files in a real systemd or
  browser.
