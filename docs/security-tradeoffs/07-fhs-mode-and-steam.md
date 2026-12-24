# 7. FHS mode and Steam

Part of [Security trade-offs](../security-tradeoffs.md), which explains
the fields of each entry.

## 7.1 FHS packages: their own sandbox options are not applied

- **What.** `buildFHSEnv` packages run in FHS mode (`fhs.enable`, on by
  default). flatnix builds the package's FHS root inside its own sandbox.
  The package's bubblewrap script never runs, and no host `/etc` or host
  directories are mounted. None of the package's own sandbox settings
  apply:
  - its bubblewrap options (`extraBwrapArgs`, `extraPreBwrapCmds`) are
    dropped, each with a report `CHECK`;
  - its `unshareUser`, `unshareIpc`, `unsharePid`, `unshareNet`,
    `unshareUts`, `unshareCgroup`, `privateTmp`, `dieWithParent` and
    `chdirToPwd` settings are not read. flatnix's own namespaces, per-app
    `/tmp` and working-directory rules apply, and the network comes from
    the app's profile. No nixpkgs package sets `unshareNet = true`, so no
    package loses a network restriction this way.

  With `fhs.enable = false`, flatnix passes every FHS package through
  unsandboxed (report reason `fhs-disabled`): the package runs its own
  bubblewrap script on the host, Steam included. The NixOS and Home
  Manager modules then warn at evaluation and name each such package in
  `environment.systemPackages`, `users.users.*.packages` and
  `home.packages`. An FHS package that reaches the system another way,
  propagated by another package (`propagatedUserEnvPkgs`) or wrapped with
  `security.flatnix.wrapPackage` for a service, also runs unsandboxed but
  is not named.
- **Why.** The package's bubblewrap script needs a user namespace, which
  flatnix does not give apps: with one, the app could rearrange its own
  mounts and replace `/.flatpak-info`. A package also does not pick its own
  sandbox grants.
- **Risk.** Breakage: an FHS app that needs a path its own script would
  have bound does not see it. Security: multi-arch roots get the
  `multiarch` seccomp filter (1.3). With the 32-bit syscall ABI allowed,
  any process in the sandbox can make 32-bit syscalls, 64-bit programs
  included. A 32-bit `socket()` can go through `socketcall`, whose
  arguments seccomp cannot inspect, so no socket-family filter holds while
  the 32-bit ABI is allowed. The only effective control is to remove
  `multiarch`. `fhs.enable = false` takes the sandbox away from every FHS
  package at once.
- **Default.** `fhs.enable = true`. The report lists every dropped option
  with a `CHECK`, and a multi-arch root with the `multiarch` `CHECK`
  (`granted by: nix-fhs:multiarch`). With `fhs.enable = false`, an
  evaluation warning lists the FHS packages in those package lists that
  run unsandboxed.
- **Who is affected.** Every `buildFHSEnv` package you install. The
  multi-arch ones in nixpkgs include `steam`, `lutris`, `bottles`,
  `immersed`, `am2rlauncher` and `quartus-prime-lite` (multi-arch in its
  default build), plus `steam-run`, which shares Steam's root. `lutris`,
  `bottles` and `steam-run` are built-in excludes (5.4) and are sandboxed
  only when you add them with `extraPackagesToWrap`. With
  `fhs.enable = false`, every FHS package is affected, your own
  `buildFHSEnv` environments included.
- **How to decide.** Read the dropped options in the report and decide
  which paths the app needs. For a multi-arch root, ask whether it runs
  32-bit programs (1.3). Removing `multiarch` from a root that needs it
  fails loudly: the 32-bit process is killed with `SIGSYS` (`Bad system
  call`, exit status 159), while the 64-bit `ldconfig` still builds the
  library cache, so 64-bit programs keep working. If one FHS package does
  not work in FHS mode at all, take only that package out of the sandbox.
- **Recommended.** Keep `fhs.enable = true`. Grant what an app needs with
  `apps.<name>.extraBinds` or `permissions`, and add
  `apps.<name>.permissions = [ "--disallow=multiarch" ]` for a multi-arch
  root that runs no 32-bit code. For a package that does not work in FHS
  mode, add only that package to `exclude`; the other FHS packages stay
  sandboxed. Do not set `fhs.enable = false`.
- **Evidence.** [buildFHSEnv packages](../apps.md#buildfhsenv-packages);
  [architecture.md §5.10, §6.14](../architecture.md#510-fhs-mode-buildfhsenv-packages);
  `fhsInfo` in `lib/wrapPackage.nix`, which takes from the package only
  its root, `multiArch` and the two bubblewrap options; none of the
  `unshare*`, `privateTmp`, `dieWithParent` or `chdirToPwd` settings
  reaches the builder. Checks: `vm-fhs-env` (a 32-bit program runs; with
  `--disallow=multiarch` it exits with status 159 and the 64-bit
  `ldconfig` still builds the cache), `vm-fhs-libs`; the lib check
  `fhs-disabled` (the report reason); `eval-fhs-disabled` (with
  `fhs.enable = false`, exactly one warning names the FHS packages, Steam
  through `programs.steam` included, in NixOS and in Home Manager; none
  for a package in `exclude` or with `flatnixSkip`, and none with FHS mode
  on).

## 7.2 Steam

- **What.** With `programs.steam.enable`, Steam runs sandboxed in FHS mode
  (7.1) as `com.valvesoftware.Steam`, with Flathub's permissions for that
  ID applied as in Flatpak:
  - features `devel` (`ptrace`, `perf_event_open`, any `personality`),
    `multiarch` (the 32-bit ABI, no socket-family filter, `modify_ldt`),
    `bluetooth` (no effect next to `multiarch`, which filters no socket
    family) and `per-app-dev-shm`;
  - all devices (`devices=all`), and `/run/udev` read-only;
  - the network, and SysV IPC shared with the host (`shared=ipc`);
  - Wayland, X11, the PulseAudio socket, and PipeWire directly
    (`xdg-run/pipewire-0`);
  - `/mnt`, `/media` and `/run/media` read-write; `xdg-pictures`,
    `xdg-music`, `xdg-config/MangoHud` and `xdg-run/speech-dispatcher`
    read-only; `xdg-run/app/com.discordapp.Discord` (created if missing);
  - on the session bus, ownership of `com.steampowered.*` and talk access
    to notifications, power management, the screen saver, GNOME's session
    manager and the status notifier watcher; on the system bus, talk
    access to UDisks2 and UPower.

  It needs two settings that widen the sandbox further: relaunches through
  Spawn (3.3) and X11 next to Wayland (2.1).
- **Why.** Steam relaunches itself through Spawn for the Steam Linux
  Runtime and its start-up check. The Steam client needs X11, and the X11
  policy cannot prove that it is an X11-only client (2.1). The grants
  above are what Flathub's Steam gets; flatnix does not narrow them by
  app name.
- **Risk.**
  - `spawn = "all"` lets Steam relaunch itself with a caller-chosen
    `/usr` (3.3).
  - `x11 = "flatpak"` gives it X11, with the input of the other X11
    clients. Together with the network, Landlock then scopes only signals,
    so every abstract Unix socket of the host stays reachable from the
    sandbox (1.2); the report says `NOTE: X11 + network: abstract-socket
    scoping off`.
  - `devel` and `multiarch` add kernel attack surface: `ptrace` and
    `perf_event_open` inside the sandbox, the 32-bit syscall ABI for
    every process, no socket-family filter and `modify_ldt` (1.3, 7.1).
  - `shared=ipc` shares SysV shared memory, semaphores and message queues
    with host processes.
  - Steam's data in `~/.var/app/com.valvesoftware.Steam` is shared with a
    Flathub Steam of the same ID (4.5).
  - A Steam library holds programs: the games and the Proton builds and
    Steam Linux Runtime in `steamapps/common`, and the Wine prefixes in
    `steamapps/compatdata`. The sandboxed Steam installs and updates them
    in every library it can write. A library that an unsandboxed Steam also
    uses (`exclude = [ "steam" ]` or a Steam outside Nix), or that you run
    programs from with `steam-run`, lets the sandbox change programs that
    later run outside it. This holds for a library under your home that you
    grant, and for one on `/mnt`, `/media` or `/run/media`, which Flathub's
    entry grants read-write. A grant of `~/.local/share/Steam/steamapps`
    takes the place of the sandboxed Steam's own default library at that
    path, so Proton, the runtime and new games are installed straight into
    it. A grant of the whole `~/.local/share/Steam` also hands the sandbox
    the host's Steam client.
- **Default.** Sandboxed, without the two settings. Steam's start-up check
  then fails. With the default Spawn access `none`, its Spawn calls get
  `org.freedesktop.DBus.Error.AccessDenied` from the D-Bus proxy (3.3).
  Steam's own library is in `~/.var/app/com.valvesoftware.Steam`; `/mnt`,
  `/media` and `/run/media` are writable, as in Flatpak.
- **Who is affected.** Steam users. `programs.steam` also installs
  `steam-run`, which is a built-in exclude and stays unsandboxed without a
  warning: whatever you start with `steam-run` runs outside any sandbox.
  An app with `allowUserNamespaces` (1.1) cannot serve Steam's
  pressure-vessel relaunches, which join the app's pid namespace
  (`SHARE_PIDS`); the report has a `CHECK` for that combination (3.3).
  Users who also run an unsandboxed Steam with a library on `/mnt`,
  `/media` or `/run/media` share it by default.
- **How to decide.** If you use Steam, set both. Without Spawn (next to
  Flatpak without `interceptFlatpakPortal`), Steam stays sandboxed but
  cannot start games on the Steam Linux Runtime. For a game library
  outside `~/.var/app/com.valvesoftware.Steam`, first ask whether an
  unsandboxed Steam uses it too, or whether you start programs from it
  with `steam-run`. If not, the sandboxed Steam can have it: a library on
  `/mnt`, `/media` or `/run/media` is already granted, and a library under your home
  needs a grant of its library folder. If so, any grant of it lets the
  sandbox change what runs outside the sandbox; a grant of the library
  folder only has less risk than a grant of the whole Steam directory, but
  it is not safe. Whether Steam runs without `devel` (`--disallow=devel`)
  is untested. The global `fhs.x11 = "declared"` (2.4) also keeps Steam's
  X11, but for every FHS app that declares it; `apps.steam.x11` limits
  the change to Steam.
- **Recommended.**

  ```nix
  security.flatnix.apps.steam = { spawn = "all"; x11 = "flatpak"; };
  ```

  Give the sandboxed Steam libraries that only it uses: the default one in
  `~/.var/app/com.valvesoftware.Steam`, or a folder or drive of its own.
  Do not share a library with an unsandboxed Steam. If one keeps its
  library under `/mnt`, `/media` or `/run/media`, remove that grant, for
  example `apps.steam.permissions = [ "--nofilesystem=/mnt" ];`. To hand
  over a library under your home that no unsandboxed Steam uses any more,
  grant only its library folder, for example
  `apps.steam.permissions = [ "--filesystem=~/.local/share/Steam/steamapps" ];`,
  never `~/.local/share/Steam` as a whole. Do not set
  `allowUserNamespaces` for Steam. Do not grant compositor IPC sockets for
  gamescope (6.3). `exclude = [ "steam" ]` restores the unsandboxed
  Steam.
- **Evidence.** [Steam](../apps.md#steam);
  [spawn.md §5.12, §7](../spawn.md); the Flathub entry in
  `db/flathub-permissions.json`. Check: `vm-steam-fhs` (the `devel`,
  `multiarch`, `bluetooth` and `per-app-dev-shm` features, `devices=all`
  and the `devel-multiarch-bluetooth` filter in effect). `landlock.rs`
  unit tests (X11 with the network gives the signal scope only). Only the
  offline bootstrap is tested. The client update, login, games, Proton, a
  host library through the `steamapps` grant and `--disallow=devel` are
  not; see the manual checklist in
  [`tests/vm/README.md`](../../tests/vm/README.md).

## 7.3 Apps already sandboxed by another bubblewrap wrapper

- **What.** A package whose desktop entries start bubblewrap themselves
  (made with nixpak or a similar tool) is still wrapped: flatnix sandboxes
  it like any other app, and the report marks it `CHECK`
  (`starts another tool's bubblewrap sandbox`), with a build warning. The
  builder detects this from the program each entry starts: bwrap itself,
  or a script that names a store path's `bin/bwrap`, directly or in a
  small text file it names (nixpak's launcher reads bwrap's path from such
  a JSON file). Compiled programs are not read, so an app that embeds
  bwrap's path for its own helper sandboxes (glycin's image loaders) gets
  no `CHECK`. FHS packages (`buildFHSEnv`, also nix-bwrapper's) are not
  concerned: FHS mode runs their root in flatnix's sandbox and does not
  apply their own bubblewrap options (7.1).
- **Why.** The signal comes from the package's own files. If it took the
  app out of flatnix's sandbox, any package could opt out by starting a
  bwrap with a loose policy (or with `--bind / /`). Only your configuration
  leaves a package unsandboxed.
- **Risk.** Without further configuration such an app does not start:
  bubblewrap cannot create its namespaces inside flatnix's sandbox
  (`--disable-userns` and the seccomp filter). This fails closed. If you
  leave the package alone with `apps.<name>.enable = false`, the app is
  only as confined as the other tool's policy makes it, which flatnix does
  not check: its file, D-Bus, device and network access can be wider than
  Flathub's.
- **Default.** Wrapped, with the report `CHECK` and a build warning. The
  same with `extraPackagesToWrap` and for library wrappers with `force`.
- **Who is affected.** Users who install apps through another bubblewrap
  wrapper.
- **How to decide.** For each such app, pick one sandbox:
  - install the plain package instead: flatnix's sandbox and Flathub's
    permissions, one sandbox;
  - `apps.<name>.enable = false`: the other tool's sandbox only, if you
    trust its policy for that app (the report then lists the package as
    not wrapped, and the `CHECK` goes away).

  `apps.<name>.allowUserNamespaces` is not a third choice: it allows user
  namespaces and `chroot`, but the mount calls bubblewrap needs
  (`mount`, `pivot_root`) stay blocked (1.1), so the other tool's
  bubblewrap still cannot start, and the app would take the extra kernel
  attack surface for nothing. There is no acknowledgement for this
  `CHECK`: a package that keeps it does not start, so each of the two
  choices above ends it.
- **Recommended.** One sandbox per app: remove the wrapper and install the
  plain package ([From nixpak or nix-bwrapper](../migrating.md#from-nixpak-or-nix-bwrapper)).
- **Evidence.** `lib/mkprofile/flatnix_mkprofile/wrap.py`
  (`bwrap_launcher`, `check_group_policy`); unit tests `OtherBubblewrap`
  (`test_detection_never_unsandboxes`); lib checks `other-bubblewrap` and
  `other-bubblewrap-wrapped`. Check: `vm-compat` (the detected package
  stays wrapped and its own bubblewrap does not start; with
  `enable = false` it runs in its own sandbox only).

## 7.4 FHS packages: engine and desktop-component detection read the program the runScript runs

- **What.** In FHS mode a package's launchers are bubblewrap scripts that
  never run in the sandbox (7.1). The build looks at the program each
  launcher's runScript runs inside the FHS root instead
  ([wayland-only.md](../wayland-only.md) §2.6, "Where it is searched"). The X11, FileChooser
  portal and 32-bit detections already did. The Chromium/Electron engine
  detection, which selects the `chromiumSandbox` handling (3.4), and the
  privileged-Wayland-client signal of the desktop-component detection
  (5.1) now do as well. The packages those programs are in count as the
  package's own outputs for the engine detection's large-program fallback
  ([spawn.md](../spawn.md) §6.5), because a vendor build's runScript is
  often a script of the vendor package that starts its binary by a
  relative path. The same engine detection also marks a Gecko program
  reached through the runScript; that only sets the manifest's `gecko`
  field and adds the Gecko note to the build report.
- **Why.** The same program should get the same handling whether nixpkgs
  ships it directly or behind a `buildFHSEnv` launcher. The bubblewrap
  script carries no signal of its own. Read alone, it would leave an FHS
  Electron app with no Flathub base app wrapped without zypak and without
  `ELECTRON_DISABLE_SANDBOX`, so it would die at start in Chromium's
  sandbox setup, and an FHS desktop component would be sandboxed and
  break.
- **Risk.** The signals are declared by the package, as outside FHS mode
  (3.4, 5.1). An FHS package whose runScript program carries them is now
  handled like that program outside FHS mode:
  - a Chromium-family browser is not wrapped under
    `chromiumSandbox.browsers = "unsandboxed-app"` (the default without
    Spawn, and the library default). Its own bubblewrap script then runs
    on the host;
  - a desktop component is not wrapped under
    `desktopComponents = "unsandboxed"` (not the default).

  This gives a malicious package nothing new: it could already carry the
  same signals without a `buildFHSEnv` launcher. With Spawn available (the
  module default), browsers and Electron apps get `zypak` and stay
  wrapped. A package whose engine lives in a shared library (CEF in
  `libcef`, Qt WebEngine) is still not detected by its programs, in FHS
  mode as outside it.
- **Default.** On: there is no option. The settings of 3.4 and 5.1 decide
  what a detection leads to.
- **Who is affected.** `buildFHSEnv` packages whose runScript runs a
  Chromium, Electron or privileged Wayland client program. The manifest's
  `engine` field and the report's desktop-component evidence name the
  program reached through the runScript.
- **How to decide.** As in 3.4 and 5.1. Without Spawn, set
  `chromiumSandbox.browsers = "disabled"` so that no package, FHS or not,
  stays unwrapped by claiming to be a browser. Keep the default
  `desktopComponents = "sandboxed"`, so that no package stays unwrapped by
  claiming to be a desktop component either.
- **Recommended.** Make Spawn available and keep the defaults; follow the
  recommendations of 3.4 and 5.1.
- **Evidence.** `lib/mkprofile/flatnix_mkprofile/wrap.py`
  (`Plan.fhs_followed`, `Plan.group_engine`, `Plan.component_signals`);
  unit tests `FhsMode` (`test_group_engine_follows_runscript`,
  `test_component_signals_follow_runscript`); lib checks
  `electron-fhs-runscript`, `chromium-zypak-fhs`,
  `chromium-fhs-default-unsandboxed`, `component-fhs-panel` and
  `flatnix-lib-components`. Check: `vm-zypak` (an element-desktop behind a
  `buildFHSEnv` launcher with no Flathub base app gets its kind from the
  program its runScript runs, runs with zypak, and its renderers are in
  Spawn sub-sandboxes).
