# 5. What stays unsandboxed

Part of [Security trade-offs](../security-tradeoffs.md), which explains the
fields of each entry.

## 5.1 Desktop components, detected by package-controlled signals

- **What.** flatnix detects bars, shells, launchers, notification daemons, lock
  screens and display tools without program names. A package is a desktop
  component in any of these cases:
  - Its programs carry client code of privileged Wayland protocols of at least
    two kinds. A library of another package counts for one kind at most.
  - It ships a user unit bound to `graphical-session.target`. The activation
    unit of one of its own D-Bus names does not count.
  - It ships a D-Bus service for a session-infrastructure name such as
    `org.freedesktop.Notifications`.

  The units and services must start the package's own programs. By default a
  detected component is sandboxed like any other app and only reported.
  `desktopComponents = "unsandboxed"` leaves every detected component
  unwrapped.
- **Why.** These programs need privileges that a Flatpak-style sandbox
  withholds, so a sandboxed component may not work. But the signals are the
  package's own claim, and a claim should not be enough to run without a
  sandbox.
- **Risk.** With `desktopComponents = "unsandboxed"`, any package can escape
  the sandbox. Two interface names in a binary, or a user unit bound to the
  graphical session, are easy to forge. An update can add them to a package you
  already use.

  With the default, a real component that is not among the built-in excludes
  (5.4) is sandboxed and may not work until you exclude it. A component with
  only one protocol kind, or with protocols loaded at run time, is not detected
  and is sandboxed either way.
- **Default.** `desktopComponents = "sandboxed"`. Before 0.3 the default was
  `"unsandboxed"`. `"sandboxed"` was then called `"report-only"`, a name that
  still works with a warning. The report lists every detected component in the
  section `CHECK: Sandboxed: desktop components`, with its evidence and the
  `exclude` entry that exempts it. The build output names it too, and `flatnix
  doctor` warns with the same `exclude` entry. Many common bars, shells,
  launchers and notification daemons are built-in excludes and stay unsandboxed
  by name (5.4).
- **Who is affected.** Configurations whose session runs a desktop component
  that is not a built-in exclude, and anybody who installs packages from
  sources they do not trust.
- **How to decide.** After a rebuild, read the report's section or the `desktop
  components` line of `flatnix doctor`. Add the package name of each component
  you use and trust to `exclude`. It then runs unsandboxed, like any excluded
  package. `desktopComponents = "unsandboxed"` restores the old behaviour for
  every detected component at once, and the modules warn while it is set.
- **Recommended.** The default, with the components you use in `exclude`. A
  package then can't become an unsandboxed desktop component by carrying these
  signals, and an update that adds them changes nothing. This has limits:
  - It covers desktop components only. System components (5.2) still stay
    unsandboxed.
  - `exclude` matches package names, so another package with the name of a
    listed component is left unsandboxed too.
  - Inside NixOS the Home Manager module takes `desktopComponents` and
    `exclude` from the NixOS module. A standalone Home Manager configuration
    sets them itself.

  Permission changes on update are covered in 4.8.
- **Evidence.** [Desktop
  components](../flatpak-comparison.md#desktop-components) and [architecture.md
  §5.1.1](../architecture.md#511-desktop-components).
  - `eval-desktop-components`: the default, and both values reach the wrappers.
  - `eval-warnings`: the warning for `"unsandboxed"`.
  - `lib-tests`: `component-panel` (sandboxed by default),
    `component-unsandboxed`, `component-excluded`, `components` and
    `report-components-sandboxed`.
  - Unit tests: `test_package_opt_outs_report` in `lib/tests/test_mkprofile.py`
    and `desktop_components_states` in `launcher/src/doctor_tests.rs`.

## 5.2 System components

- **What.** flatnix does not sandbox a package that ships a session file, a
  portal backend, a system D-Bus service or a polkit action. The same goes for
  a system unit that starts the package's own programs or names any other file
  of the package.
- **Why.** These packages are compositors, desktop shells, portal backends and
  privileged tools. They can't work inside a Flatpak-style sandbox.
- **Risk.** As in 5.1, the package author controls the signal. A package can
  ship such a file to stay unsandboxed.
- **Default.** Unsandboxed. The build log and the report flag such packages
  when they also have launcher entries.
- **Who is affected.** Packages that ship one of these files, and anybody who
  installs packages from sources they do not trust.
- **How to decide.** Look in the report for packages flagged as system
  components that you expected to be sandboxed.
- **Recommended.** Use `extraPackagesToWrap` to force such a package into the
  sandbox.
- **Evidence.** [architecture.md §1,
  §5.1](../architecture.md#51-what-gets-wrapped-classification).
  [`SECURITY.md`](../../SECURITY.md) lists this as out of scope.

## 5.3 Launcher entries and `userLaunchers`

- **What.** Some desktop entries hold nothing but a launcher. flatnix
  classifies them by the program they start. A package's own attributes never
  make it trusted. An entry your configuration wrote is trusted like your
  configuration. That means Home Manager's `xdg.desktopEntries` or a package in
  `userLaunchers`. Such an entry gets the identity of the app it starts. It
  stays unsandboxed when it starts a script of yours or a program from `PATH`.
- **Why.** Your configuration is trusted. What a package declares about itself
  is not.
- **Risk.** A package listed in `userLaunchers` that starts something
  unsandboxed runs it unsandboxed.
- **Default.** `userLaunchers = [ ]`. Other launcher entries run as the app
  they start, or as an unknown app with the strict profile. The report lists
  the entries left alone under `Unsandboxed: launcher entries`.
- **Who is affected.** Users with launcher-only packages or Home Manager
  `xdg.desktopEntries`.
- **How to decide.** Ask who wrote the package.
- **Recommended.** List only packages you wrote in `userLaunchers`.
- **Evidence.** [Launcher entries](../flatpak-comparison.md#launcher-entries)
  and [architecture.md §5.1.2](../architecture.md#512-launcher-only-packages).
  Unit tests in `lib/tests/test_mkprofile.py`.

## 5.4 Built-in excludes and `defaultPolicy`

- **What.** Some programs stay unsandboxed by default. The list is
  `lib/data/excludes.json`. It holds terminal emulators, desktop shells, file
  managers, editors and IDEs and admin tools. It also holds FHS game launchers
  other than Steam (Lutris, Heroic, Bottles, `steam-run` and others). Apps
  without a Flathub match get the strict profile (`defaultPolicy = "strict"`).
- **Why.** The excluded programs need the host to do their job.
  `lib/data/excludes.json` gives the reasons:
  - A terminal's children are your shells.
  - An IDE needs host toolchains and files.
  - A file manager needs the whole file system and starts other apps.
  - An admin tool needs host devices, polkit or the system bus.
  - Lutris, Heroic and Bottles stay excluded until each has a profile check and
    a VM test.
  - `steam-run` runs arbitrary host programs, so it is sandboxed only on
    request.
- **Risk.** Excluded programs run with your full rights. `defaultPolicy =
  "unsandboxed"` leaves every unknown app unsandboxed.
- **Default.** The excludes apply and `defaultPolicy` is `"strict"`. flatnix
  warns about installed editors, launchers and admin tools that the list
  excludes.
- **Who is affected.** Everybody who installs one of the excluded programs.
- **How to decide.** Use a CLI sandbox (8) for terminal tools and coding
  agents. `extraPackagesToWrap` sandboxes an excluded package.
  `useBuiltinExcludes = false` drops the list.
- **Recommended.** Keep `defaultPolicy = "strict"` and grant what an unknown
  app needs with `apps.<name>.permissions`.
- **Evidence.** [What stays
  unsandboxed](../flatpak-comparison.md#what-stays-unsandboxed) in the Flatpak
  comparison, [Built-in excludes](../configuration.md#built-in-excludes) and
  [`SECURITY.md`](../../SECURITY.md).

## 5.5 Imperative installs and raw store paths bypass flatnix

- **What.** flatnix wraps `environment.systemPackages`,
  `users.users.<name>.packages` and Home Manager's `home.packages`. On NixOS it
  also wraps `services.dbus.packages` and `systemd.packages` by default. It
  does not see:
  - **Imperative installs.** These are `nix profile install`, `nix-env -i`,
    `nix run` and `nix shell`. On NixOS the imperative profiles
    `~/.nix-profile` and `~/.local/state/nix/profile` come first.
    `/etc/profiles/per-user/<user>` follows, then `/run/current-system/sw`.
    `PATH` and `XDG_DATA_DIRS` both use this order. The programs of an
    unwrapped copy therefore shadow the wrapped ones on `PATH`. Its desktop
    entries and session D-Bus services with the same IDs shadow the wrapped
    ones in menus and in D-Bus activation.
  - **Other uses of a package set through an option.** Many modules add their
    `programs.<x>.package` to `environment.systemPackages`, which is wrapped
    (`programs.firefox`, `programs.thunderbird`). The module's other uses of
    the store path are not wrapped. Examples are a unit `ExecStart`, a
    generated script or a configuration file that names
    `${cfg.package}/bin/<x>`. A `services.<x>.package` that is not installed is
    not wrapped at all.
  - **Store paths in your own configuration.** Examples are a unit with
    `ExecStart=${pkgs.foo}/bin/foo`, a compositor key binding `exec
    ${pkgs.foo}/bin/foo` and a session variable such as `BROWSER`. So is an
    autostart entry that points into the unwrapped package.
- **Why.** flatnix wraps the packages in the lists it gets at evaluation time.
  It can't see what is installed or started outside them, and a store path in a
  string is the unwrapped package.
- **Risk.** Those programs run unsandboxed. A copy that comes first on `PATH`,
  in `XDG_DATA_DIRS` or among the session D-Bus services wins over the wrapped
  one. Nothing at launch shows the difference.
- **Default.** Not wrapped. flatnix warns at evaluation time about the
  store-path launches it can see.

  Where it looks on NixOS:
  - Every enabled user unit's `ExecStart`, other `Exec*` keys (`ExecStartPre`,
    `ExecStop` and the rest), `script`, `preStart`, `postStart`, `environment`
    (with the `PATH` that `path` builds) and `serviceConfig.Environment`.
  - Every `environment.etc` file.
  - `environment.sessionVariables`, `environment.variables` and
    `services.xserver.displayManager.sessionCommands`. A variable is reported
    once, under its own name. It is not reported again under
    `/etc/set-environment` or `/etc/pam/environment`, which are made from it.

  Where it looks in Home Manager:
  - Every user unit's `Service.Exec*` keys and `Service.Environment`.
  - Every `home.file` entry, `xdg.configFile` and `xdg.dataFile` included.
  - `home.sessionVariables`.

  For a file whose source is a derivation, it reads the `text` of a
  `pkgs.writeTextFile` and the `buildCommand` of a `pkgs.runCommand`. Home
  Manager's `sway` and `niri` modules and `xdg.autostart.entries` build their
  files this way. The build command is read as if it were the file. So a
  `runCommand` that runs a graphical program only to build the file warns as
  well.

  What counts as a launch:
  - In a unit's `ExecStart` and `script` and in an autostart entry, any
    reference to the package. An autostart entry is an `environment.etc` entry
    whose target is under `xdg/autostart/`.
  - Elsewhere, only a reference to a program. That is `<out>/bin`, `<out>/sbin`
    or `<out>/libexec`, followed by anything that can't continue a file name
    (`/`, a separator, a quote, `$`, a bracket, the end). An icon, a wallpaper
    or another data file of the package is not a launch.

  Which packages count:
  - A package that is installed sandboxed and whose name looks like a graphical
    app. That is the last part of a Flathub app ID, a curated alias or an
    `apps` key.
  - A nixpkgs package that is installed nowhere in the configuration and that
    the curated data names as a graphical app (`lib/data/aliases.json` or an
    `apps` key). It does not count if `exclude` or the built-in excludes leave
    it unsandboxed. The last parts of Flathub IDs also name many command-line
    tools and services (`pass`, `fuse`, `wine`), so they are not used here.
  - The wrapper itself (`config.security.flatnix.wrapPackage`) and an override
    of the package are other derivations and never warn.

  `flatnix check` covers what evaluation can't see. It is read-only and works
  for the user who runs it. It lists programs, desktop entries and session
  D-Bus services that have the name of a sandboxed copy and come before it, but
  do not start through `flatnix-run`. For programs it looks at `PATH`, for the
  others at `XDG_DATA_HOME` and `XDG_DATA_DIRS`. Only a `flatnix-run` in the
  Nix store counts as the sandbox. D-Bus services are matched by their `Name=`
  key, as the bus does. It does not report a hidden entry. It also leaves out a
  desktop entry that starts the sandboxed program by name, such as a menu
  editor's copy in `~/.local/share/applications`.
- **Who is affected.** Users who install or run GUI apps imperatively, name a
  program by store path in a configuration, or set packages through other
  options.
- **How to decide.** Install GUI apps through the declarative package lists.
  Where another option takes a package or a file names a program by store path,
  use the wrapper. To keep a program unsandboxed on purpose, list its package
  in `exclude`. The warning then goes away.
- **Recommended.** Use `config.security.flatnix.wrapPackage pkgs.foo`, for
  example in `programs.<x>.package`, in a unit's `ExecStart`, or as
  `"${config.security.flatnix.wrapPackage pkgs.foo}/bin/foo"` in a compositor
  configuration. Run `flatnix check` after an imperative install and on a
  machine you did not set up yourself. To try an app without installing it, use
  `flatnix run` instead of `nix run` (5.7).
- **Evidence.** [Packages installed through other
  options](../configuration.md#packages-installed-through-other-options) and
  [Distribution and
  lifecycle](../flatpak-comparison.md#4-distribution-and-lifecycle) in the
  Flatpak comparison.
  - `eval-warnings`: each of these warns: a compositor configuration in
    `environment.etc` and `home.file`, a `writeTextFile` source, an autostart
    directory and an autostart target, `ExecStartPre`, `preStart`, `postStart`,
    a unit's `path` and `Environment`, the session variables,
    `environment.variables`, the X session commands, a path followed by
    `${PATH}`, and an app that is not installed, also in `ExecStart`. These do
    not: a wallpaper path, the wrapper, a disabled unit, an excluded app and an
    app installed unwrapped. A variable is reported once.
  - `eval-home-manager-guards`: `xdg.configFile` with the real Home Manager.
    The app is installed by Home Manager, by NixOS for everyone or for the
    user, or not at all. NixOS counts a Home Manager user's `home.packages` as
    installed.
  - `eval-home-manager-nixos`: a real Home Manager configuration gives no
    warning.
  - `launcher/tests/flatnix_check_cli.rs`: `flatnix check` with a throwaway
    home, `PATH` and `XDG_DATA_DIRS`. The cases are a `flatnix-run` outside the
    store, a script without `#!`, a hidden entry and a D-Bus service under
    another file name. The last is an `Exec` that names a FIFO.

  Not covered:
  - flatnix does not follow a store path inside another derivation. Examples
    are a script built with `pkgs.writeShellScript` that a unit runs and a file
    built with `pkgs.replaceVars` or `pkgs.substituteAll`. So is a desktop
    entry built as a package (`pkgs.makeDesktopItem` in a package list, Home
    Manager's `xdg.desktopEntries`). With `onlyListedApps` the packages in the
    lists that your configuration builds are read as well (5.9).
  - A program outside `bin`, `sbin` and `libexec`, such as
    `<out>/lib/firefox/firefox` or an Electron app's own directory. A unit's
    `ExecStart` and `script` and autostart entries do cover it.
  - Apps that look like GUI apps only at build time.
  - `flatnix check` sees only the current user's session environment. For D-Bus
    services it reads `XDG_DATA_HOME` and `XDG_DATA_DIRS` of the shell that
    runs it. The bus uses its own environment and also reads
    `$XDG_RUNTIME_DIR/dbus-1/services`.

## 5.6 Package attributes that skip wrapping

- **What.** The hooks leave some packages unwrapped at evaluation time, before
  the builder looks at them:
  - **A package with `passthru.flatnixSkip = true`.** flatnix's own helper
    packages use it: the `flatpak` shim, `flatnix-migrate`, the `flatnix`
    command and `flatnix-permissions-diff`. `extraPackagesToWrap` overrides it.
  - **A flatnix wrapper (`flatnixWrapped`) that the same settings made.** The
    test is that wrapping its `unwrapped` package gives the same derivation and
    the same store path. Any other package that carries `flatnixWrapped` is
    wrapped like every package. The module's CLI sandboxes are recognised by
    store path.
  - **A wrapper of the other module.** Inside NixOS, Home Manager also leaves
    alone a wrapper that the NixOS module's settings made
    (`osConfig.security.flatnix.wrapPackage`). It uses the same test with the
    NixOS module's wrap function, so the system's configuration chose the
    sandbox, not the package. The NixOS module in turn leaves alone a wrapper
    that a Home Manager user's settings made
    (`config.home-manager.users.<name>.security.flatnix.wrapPackage`).
  - **Home Manager's environment** `home-manager-path` in
    `users.users.<name>.packages`. The NixOS module recognises it by store path
    (each user's `home.path`). The library without the module recognises it by
    its exact name.
  - **The system profile** `system-path` in `services.dbus.packages`,
    recognised by store path (`config.system.path`).

  A package that names a skipped or excluded package as its `unwrapped` is not
  taken for a wrapper of it.

  *Overrides and variants.* A wrapper's `override`, `overrideAttrs`,
  `overrideDerivation` and the package's own variant functions (`withAddons`,
  `withPackages`, ...) wrap their result again with the wrapper's settings. The
  rules above do not apply there. An overridden package that sets
  `passthru.flatnixSkip`, or takes an excluded name, is still wrapped. A
  variant with another name (`anki-with-addons`) keeps the `apps.<name>` entry
  of the original's name, so narrowing settings stay.

  The variant says which names' entries it holds (`passthru.flatnixVariant`).
  Evaluation treats that as a claim like any other. The variant counts as this
  configuration's own only when wrapping its `unwrapped` with those entries
  gives the same derivation (drvPath and outPath). The test accepts a wrapper
  with the entries of any names that have an `apps` entry, up to eight. To pass
  it, a package must be exactly the wrapper these settings make with those
  entries, so it is sandboxed with them. Such a variant is not wrapped again
  and gets no foreign-wrapper warning. Its original's `apps.<name>` entry is
  not reported as matching no package.

  One case is still reported as a wrapper this configuration did not make. It
  is a variant of the NixOS module's wrapper in `home.packages`, in Home
  Manager inside NixOS (`(osConfig.security.flatnix.wrapPackage
  pkgs.anki).withAddons [ ... ]`). Home Manager knows the NixOS module only by
  its wrap function and can't make the variant again. Use Home Manager's own
  `config.security.flatnix.wrapPackage` for it.

  *The builder's check.* The builder looks at the files of every package it
  gets. A package has the shape of a wrapper if it ships flatnix's build-time
  marker (`nix-support/flatnix-manifest.json`). Its own launch scripts, desktop
  entries and D-Bus services must also start a program named `flatnix-run` with
  a profile. The builder passes it through unchanged (`already-wrapped`), and
  leaves alone the entries of such a package inside another package.

  It checks only this shape. A package can ship files of the same shape with a
  `flatnix-run` of its own. It can also link desktop entries from another
  package, which are not checked. The builder can't tell that from a wrapper
  made by another flatnix configuration. Evaluation already leaves alone the
  wrappers that these settings made, so every package the builder passes
  through this way was made elsewhere or forged. The builder records it
  (`foreignWrappers`), and `extraPackagesToWrap` wraps it.
- **Why.** flatnix's helper packages have no desktop entries and need no
  wrapper. Wrapping a wrapper again would only add a derivation, and a wrapper
  made elsewhere would start its own launcher inside a second sandbox. Home
  Manager's environment and the system profile hold packages that their own
  hooks have already wrapped one by one. `passthru.flatnixSkip` stays because
  package authors were offered it as the way to opt out.
- **Risk.** A package from a source you do not trust can use two ways to run
  unsandboxed or with permissions of its own choosing. One is
  `passthru.flatnixSkip`. The other is files with the shape of a wrapper, which
  need no attribute at all. flatnix marks both and refuses neither.
  `flatnixWrapped` and the environment names do not let a package skip wrapping
  by themselves. The library without the modules still leaves alone a package
  named exactly `home-manager-path`, unless you pass `homeManagerPaths`.
- **Default.** `passthru.flatnixSkip` is honoured, and the builder passes
  through packages with the shape of a wrapper. These warnings and `CHECK`s
  show them:
  - Both modules warn about every package that sets `passthru.flatnixSkip` in a
    list their hooks wrap. They leave out packages that `exclude` lists and
    flatnix's own. The lists are `environment.systemPackages`,
    `users.users.<name>.packages` and Home Manager's `home.packages`.
    `services.dbus.packages` and `systemd.packages` count while
    `wrapServicePackages` and `wrapSystemdPackages` are on. The report covers
    system and user packages and marks the row `CHECK: opts itself out of
    sandboxing (passthru.flatnixSkip). List it in exclude to acknowledge`.
  - Both modules warn in the same way about every package in those lists that
    carries `flatnixWrapped` and that these settings did not make.
  - The report marks a package passed through as a wrapper `CHECK: passed
    through as a flatnix wrapper that this configuration did not make`.
  - It marks a package that holds or starts such a wrapper `CHECK: leaves alone
    flatnix wrappers that this configuration did not make: <names>`. This one
    is left out for a wrapper whose launch files all start this configuration's
    launcher.
  - The build log of the package warns as well.
- **Who is affected.** Users who install packages that set
  `passthru.flatnixSkip` or that ship files with the shape of a wrapper. Also
  anyone who puts a wrapper made with other settings into a hooked list:
  - A `wrapPackage` result with direct arguments is wrapped again. This adds
    one small derivation that the build passes through unchanged, with the
    warning and the `CHECK` above.
  - A NixOS wrapper in Home Manager's `home.packages` (inside NixOS) is
    installed as it is, with the system's settings and not the user's. The
    report lists it as already wrapped. Home Manager's diagnostics (broad
    grants, desktop components) do not cover it, and the NixOS ones do not read
    `home.packages`.
  - A Home Manager wrapper in `environment.systemPackages` is not wrapped again
    either. It is installed for every user with that Home Manager user's
    settings, and the NixOS report lists it as already wrapped.
- **How to decide.** Look at each package that a warning or a `CHECK` names. If
  you know why it opts out or where the wrapper comes from, and you want it as
  it is, list it in `exclude`. To sandbox it with your settings, list it (or
  the package that holds the wrapper) in `extraPackagesToWrap`. A real wrapper
  made by another flatnix configuration then starts its own launcher inside
  your sandbox and may not start.
- **Recommended.** Use `exclude` only for packages whose source you trust, and
  `extraPackagesToWrap` for the others. Build all your wrappers with one
  flatnix configuration, so that no package needs to be passed through as a
  wrapper.
- **Evidence.** [architecture.md §5.1,
  §5.6](../architecture.md#56-bundles-home-manager-and-opt-outs).
  - `lib-tests`: the `eval-rules` cases for forged wrappers, a package that is
    its own `unwrapped`, a cycle, a wrapper's `drvPath` with another store
    path, `home-manager-path-x`, `homeManagerPaths`, `isClaimedWrapper`, the
    report's `selfOptOut`, `knownWrapFns` and the wrapper's overrides.
    `forged-wrapper` and `foreign-wrapper` build the wrappers.
  - `eval-warnings`: both warnings for system, D-Bus service and unit packages
    and in Home Manager, and how `exclude` silences them. flatnix's own
    packages give no warning. An opt-out with forged wrapper attributes is
    named by its own name and kept out of the permissions manifest.
  - `eval-cli`: Home Manager leaves its CLI sandboxes alone.
  - `eval-systemd-packages`: a fake `system-path` is wrapped.
  - `eval-home-manager-nixos`: a fake `home-manager-path` is wrapped.
  - `eval-home-manager-wrappers`: a wrapper as a module's `package`, a NixOS
    wrapper in `home.packages`, a Home Manager wrapper in
    `environment.systemPackages`.
  - Unit tests in `lib/tests/test_mkprofile.py`: `test_package_opt_outs_report`
    and the `ForeignWrappers` class (a marker with a `flatnix-run` of the
    package's own, a marker with a linked desktop entry, wrappers inside
    another package, `extraPackagesToWrap`, the report lines).

## 5.7 `flatnix run` sandboxes the program, not the evaluation

- **What.** With `imperativeRun.enable`, `flatnix run <installable>` builds a
  flake's package with this configuration's builder and global settings and
  runs its program sandboxed. `nix run` would run it unsandboxed (5.5).

  The command evaluates a file that the configuration installs. It is
  `/etc/flatnix/wrap.nix`, or `$XDG_DATA_HOME/flatnix/wrap.nix` with standalone
  Home Manager. The command's configuration names the file's store path, and
  the command evaluates the file only if it resolves into the Nix store. It
  evaluates the flake output in pure mode, as `nix run` does, and applies the
  file to it. The flake reference, attribute path and app ID reach the
  evaluation as JSON data in one string, never as Nix code. Pure mode reads a
  store path only by its content hash. So the command first looks up the hashes
  of the file and the paths it refers to with `nix path-info`. The builder uses
  the configuration's own store paths of `bwrap`, `xdg-dbus-proxy`, the shell
  and core utilities. It imports nixpkgs without user configuration or
  overlays.

  The package may decide less than an installed app's package:
  - The app ID is `org.flatnix.run.<pname>`. Flathub matching, curated aliases
    and the package's own reverse-DNS ID (4.4, 4.11) are not used, and no
    `apps.<name>` entry applies. A synthesized ID of an installed package is
    never `org.flatnix.run` or below it. Of the IDs a package can bring, the
    launcher accepts `org.flatnix.run.<name>` only as a synthesized one.
  - Every program is sandboxed. The built-in excludes, the desktop-component
    and system-component detection (5.1, 5.2, 5.4) and the pass-through of
    packages with the shape of a wrapper (5.6) do not apply.
  - `--app-id <id>` is the user's choice of app ID, like `apps.<name>.appId`.
    If Flathub has an entry for it, the run gets that entry's permissions (4.2,
    4.3 apply) and the app's data directory.

  The command runs the program only if the wrapper's manifest says a sandboxed
  group holds it and `bin/<program>` resolves into the wrapper itself.
  Otherwise it refuses.
- **Why.** Trying an app should not mean running it unsandboxed. The identity
  rules are stricter than for installed apps because the package comes from any
  flake. A desktop entry, metainfo ID, program name or homepage that matches a
  Flathub app would otherwise give it that app's grants. A grant such as `home`
  allows writing shell start-up files or autostart entries, and so running code
  on the host. The host-escape filter of 4.3 does not drop such a broad grant.
  Installed apps keep the matching because your configuration chose the package.
- **Risk.** `flatnix run` does not sandbox the evaluation. Evaluating the flake
  runs its Nix code in the evaluator with your user's rights, as `nix run`
  does.
  - Pure mode stops the code from reading environment variables and from
    reading a file by its absolute path. It keeps nixpkgs overlays and
    `config.nix` in the home directory out of the builder.
  - It does not keep your files from the flake. A flake can name any file or
    directory you can read as an input, such as `~/.ssh`. It uses `path:`,
    `git+file:` or `tarball+file:` URLs for this. Nix copies that input into
    the Nix store, which every local user can read. The flake's code can read
    it and send it out, for example through a fixed-output derivation that
    fetches from the network. `nix run` does the same.
  - The code can also fetch from the network. Import-from-derivation can build
    and run builders inside the Nix build sandbox.
  - An evaluation with `--impure` would add environment variables and files by
    absolute path to this, so `flatnix run` never passes it.

  Other limits:
  - `--app-id` with a Flathub ID gives the package that app's broad grants and
    data, whatever the package really is.
  - With `broadGrantsCheck = "error"`, `--app-id` with a Flathub ID whose entry
    has a broad filesystem grant fails to build. No
    `apps.<name>.acknowledgedBroadGrants` applies to a run (4.2).
  - Runs that share a pname share `~/.var/app/org.flatnix.run.<pname>`, also
    when they come from different flakes.
  - A run leaves no trace in the permissions manifest, so
    `flatnix-permissions-diff` and the report do not see it.
  - The optional shell alias in the configuration guide is a convenience.
    `command nix run`, scripts, non-interactive shells and programs that start
    `nix` bypass it.
  - The file the command evaluates refers to the nixpkgs source, which the
    system keeps for it.
- **Default.** Off. The command exists with `security.flatnix.enable`, but
  `flatnix run` refuses until `imperativeRun.enable` is set. flatnix installs
  no shell integration.
- **Who is affected.** Users who try apps with `nix run`, or who enable
  `imperativeRun`.
- **How to decide.** Enable it if you try GUI apps from flakes and want them
  sandboxed. You still need to read a flake you do not trust, because it can
  read and send out any file you can read. Check its `inputs` and its
  `flake.lock` for local `path:`, `git+file:` or `file:` URLs before you run
  it. Use `--app-id` only for a package you trust to be the app with that ID.
- **Recommended.** Set `imperativeRun.enable = true` if you use `nix run` for
  GUI apps, and use `flatnix run` without `--app-id`. Install apps you keep
  through the package lists. Run `flatnix check` after imperative installs.
- **Evidence.** [Running a package
  imperatively](../configuration.md#running-a-package-imperatively). The code
  is `lib/imperative-run.nix`, `wrapImperative` in `lib/wrapPackage.nix` and
  `launcher/src/imperative.rs`.
  - `vm-flatnix-run`: a local flake's package claims a Flathub app's desktop ID
    and program name. It gets the strict profile, the run ID and the
    configuration's `x11` setting. It runs with `/.flatpak-info`, a live
    instance directory and no home directory. `--app-id` gives the Flathub
    entry. The test plants nixpkgs overlays and `config.nix` in the home
    directory, `NIXPKGS_CONFIG` and a `nixpkgs-overlays` entry in `NIX_PATH`.
    The configuration's `bwrap` and `xdg-dbus-proxy` stay in place. The flake's
    code reads neither an environment variable nor a home-directory file by its
    absolute path.
  - `eval-imperative-run`: off by default, and the file and the command's
    configuration when on. `wrapImperative` ignores `apps` entries, excludes
    and a policy.
  - `eval-home-manager-standalone`: the same for standalone Home Manager.
  - `ImperativeRun` in `lib/tests/test_mkprofile.py`: no Flathub or own ID from
    the package, `--app-id` as an override.
  - `launcher/tests/flatnix_run_cli.rs` with a fake `nix`: values are data in a
    pure evaluation. A file outside the store is not evaluated, and a
    passed-through or missing program is not run.
  - `unverified_app_ids_stay_out_of_reserved_namespaces` in
    `launcher/src/profile.rs`.

  Not covered are a test of the optional shell alias and builds with
  import-from-derivation. Nothing checks or blocks flake inputs that name the
  user's files, because `nix run` allows them.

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
  | udev rules in `lib/udev/rules.d` that start a program with `RUN`, `PROGRAM` or `IMPORT{program}` | They stay as they are, and the program runs outside the sandbox. The report lists them as `CHECK`. |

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
  names these files. For your own `exclude` or `enable = false` it is a `NOTE`,
  and also for a member on flatnix's own exclude list (`builtin-exclude`).

  A member can have programs but no app, such as a command-line helper. Its
  programs run outside the sandbox. The report names them in a `NOTE: programs
  of`.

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

  udev reads a rule only if you put the package into `services.udev.packages`.
  The same file often gives you access to a device, so it stays.

  A browser that is not sandboxed starts a native messaging host when an
  extension asks for it. The program would run with all your rights.
- **Risk.** A listed system unit runs with the rights its unit file gives it,
  often as root. udev runs the programs of a rule as root. As in 5.2, the
  package's author controls both.
- **Default.** As in the table. There is no option for it.
- **Who is affected.** Users who have a sandboxed app in `systemd.packages` or
  `services.udev.packages`, and users of an unsandboxed browser with an
  extension that talks to a program. NixOS reads units, generators and shutdown
  programs only from `systemd.packages`. It does not read `system-sleep` and
  `system-environment-generators` from packages. flatnix leaves them out too, in
  case your configuration links them.
- **How to decide.** Look for `system units`, `udev rules`,
  `left out of the wrapper`, `systemd can start`, `programs of` and
  `stays UNSANDBOXED` in the report. To accept a member that is a system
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
  `SystemFiles` in `lib/tests/test_mkprofile.py`, the random packages in
  `lib/tests/test_build_check.py`, and the lib checks `idle-markers-ignored`
  and `extra-launch-points`. No test runs these files in a real systemd or
  browser.

## 5.9 Only listed apps (`onlyListedApps`)

- **What.** With `onlyListedApps = true` flatnix sandboxes only the apps that
  have an `apps.<package name>` entry or are in `extraPackagesToWrap`. Every
  other package stays the same derivation as without flatnix. Only what a
  listed package installs along with itself (`propagatedUserEnvPkgs`) is
  sandboxed too.
- **Why.** Some people want to sandbox one browser and keep the rest of their
  system as it is. Without this option they had to list every other app in
  `exclude` or go without the module.
- **Risk.** An app that is not listed runs with all of your user's rights.
  That goes for each app you install later, and nothing reminds you. An
  unsandboxed app can also change files in your home directory that a sandboxed
  app or your shell reads.

  A listed app can run unsandboxed too. Evaluation warns about these cases and
  names the app:
  - The entry matches no installed package or its key is an app ID.
  - `exclude`, the built-in excludes or the package itself (`flatnixSkip`)
    leave it out.
  - It is installed as a plain package next to a sandboxed one. This happens if
    you wrap it by hand and a NixOS module installs it too. It also happens if
    only Home Manager lists it and NixOS installs it or has it in
    `services.dbus.packages` or `systemd.packages`.
  - It is in one of these two lists and `wrapServicePackages` or
    `wrapSystemdPackages` is off.
  - One of the places in 5.5 starts it by its store path, or a package that
    your configuration builds. That can be a launcher, an autostart item, a
    script, a `buildEnv` or a file for `services.dbus.packages` or
    `systemd.packages`. A copy of the app's desktop, autostart, D-Bus or unit
    files counts too.

  Evaluation doesn't warn about these:
  - A listed package without a desktop entry of an app. It has a `CHECK` in
    `flatnix report`.
  - A unit or script that runs another script (`pkgs.writeShellScript`), which
    starts the app. The same goes for the rest of what 5.5 lists as not covered.
  - Another build of the app, such as an override, that a unit or script starts.
  - A package with a `version` attribute, such as every package of nixpkgs, that
    starts the app by its store path. A `symlinkJoin` or `buildEnv` with a
    version does give a warning.
  - A Home Manager user who sets `security.flatnix.enable = false`. The listed
    apps in that user's `home.packages` stay plain.
- **Default.** `false`. flatnix sandboxes every GUI app in the package lists
  and you name the exceptions.
- **How to decide.** Use the default if you want new apps to be sandboxed
  without thinking of it. Use `onlyListedApps` to try flatnix with one app. It
  also suits you if you only care about a few apps that handle untrusted data,
  such as a browser or a mail client.
- **Recommended.** Keep the default. If you start with `onlyListedApps`, list
  the apps that open files or pages from others first. Turn it off when these
  work.
- **Evidence.** [Sandbox only some
  apps](../configuration.md#sandbox-only-some-apps). `eval-only-listed`
  compares every package list with the same system without flatnix, in NixOS and
  Home Manager. It also checks the warnings above and that a correct
  configuration has none.
