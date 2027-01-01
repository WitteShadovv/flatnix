# 7. FHS mode and Steam

Part of [Security trade-offs](../security-tradeoffs.md), which explains the
fields of each entry.

## 7.1 FHS packages: their own sandbox options are not applied

- **What.** `buildFHSEnv` packages run in FHS mode (`fhs.enable`, on by
  default). flatnix builds the package's FHS root inside its own sandbox. The
  package's bubblewrap script never runs, and no host `/etc` or host
  directories are mounted. None of the package's own sandbox settings apply:
  - Its bubblewrap options (`extraBwrapArgs`, `extraPreBwrapCmds`) are dropped,
    each with a report `CHECK`.
  - Its `unshareUser`, `unshareIpc`, `unsharePid`, `unshareNet`, `unshareUts`,
    `unshareCgroup`, `privateTmp`, `dieWithParent` and `chdirToPwd` settings
    are not read. flatnix's own namespaces, per-app `/tmp` and
    working-directory rules apply, and the network comes from the app's
    profile. No nixpkgs package sets `unshareNet = true`, so no package loses a
    network restriction this way.

  With `fhs.enable = false`, flatnix passes every FHS package through
  unsandboxed (report reason `fhs-disabled`), Steam included. The package then
  runs its own bubblewrap script on the host. The NixOS and Home Manager
  modules warn at evaluation and name each such package in
  `environment.systemPackages`, `users.users.*.packages` and `home.packages`.
  They do not name an FHS package that reaches the system another way, which
  also runs unsandboxed. That is one propagated by another package
  (`propagatedUserEnvPkgs`) or wrapped with `security.flatnix.wrapPackage` for
  a service.
- **Why.** The package's bubblewrap script needs a user namespace, which
  flatnix does not give apps. With one, the app could rearrange its own mounts
  and replace `/.flatpak-info`. A package also does not pick its own sandbox
  grants.
- **Risk.**
  - **Breakage.** An FHS app that needs a path its own script would have bound
    does not see it.
  - **32-bit syscalls.** Multi-arch roots get the `multiarch` seccomp filter
    (1.3). Any process in the sandbox can then make 32-bit syscalls, 64-bit
    programs included. A 32-bit `socket()` can go through `socketcall`, whose
    arguments seccomp can't inspect, so no socket-family filter holds while the
    32-bit ABI is allowed. The only effective control is to remove `multiarch`.
  - **`fhs.enable = false`** takes the sandbox away from every FHS package at
    once.
- **Default.** `fhs.enable = true`. The report lists every dropped option with
  a `CHECK`, and a multi-arch root with the `multiarch` `CHECK` (`granted by:
  nix-fhs:multiarch`). With `fhs.enable = false`, an evaluation warning lists
  the FHS packages in those package lists that run unsandboxed.
- **Who is affected.** Every `buildFHSEnv` package you install. The multi-arch
  ones in nixpkgs include `steam`, `lutris`, `bottles`, `immersed`,
  `am2rlauncher` and `quartus-prime-lite` (multi-arch in its default build),
  plus `steam-run`, which shares Steam's root. `lutris`, `bottles` and
  `steam-run` are built-in excludes (5.4) and are sandboxed only when you add
  them with `extraPackagesToWrap`. `fhs.enable = false` affects your own
  `buildFHSEnv` environments too.
- **How to decide.** Read the dropped options in the report and decide which
  paths the app needs. For a multi-arch root, ask whether it runs 32-bit
  programs (1.3). If you remove `multiarch` from a root that needs it, the
  32-bit process is killed with `SIGSYS` (`Bad system call`, exit status 159).
  The 64-bit `ldconfig` still builds the library cache, so 64-bit programs keep
  working. If one FHS package does not work in FHS mode at all, take only that
  package out of the sandbox.
- **Recommended.** Keep `fhs.enable = true`. Grant what an app needs with
  `apps.<name>.extraBinds` or `permissions`. Add `apps.<name>.permissions = [
  "--disallow=multiarch" ]` for a multi-arch root that runs no 32-bit code. For
  a package that does not work in FHS mode, add only that package to `exclude`.
  The other FHS packages stay sandboxed.
- **Evidence.** [buildFHSEnv packages](../apps.md#buildfhsenv-packages) and
  [architecture.md §5.10,
  §6.14](../architecture.md#510-fhs-mode-buildfhsenv-packages). `fhsInfo` in
  `lib/wrapPackage.nix` takes from the package only its root, `multiArch` and
  the two bubblewrap options. None of the `unshare*`, `privateTmp`,
  `dieWithParent` or `chdirToPwd` settings reaches the builder.
  - `vm-fhs-env`: a 32-bit program runs. With `--disallow=multiarch` it exits
    with status 159 and the 64-bit `ldconfig` still builds the cache.
  - `vm-fhs-libs`: programs find the root's 64-bit libraries through its
    `ld.so.cache`.
  - Lib check `fhs-disabled`: the report reason.
  - `eval-fhs-disabled`: with `fhs.enable = false`, exactly one warning names
    the FHS packages in NixOS and in Home Manager, Steam through
    `programs.steam` included. There is none for a package in `exclude` or with
    `flatnixSkip`, and none with FHS mode on.

## 7.2 Steam

- **What.** With `programs.steam.enable`, Steam runs sandboxed in FHS mode
  (7.1) as `com.valvesoftware.Steam`. It gets Flathub's permissions for that
  ID, as in Flatpak:
  - The features `devel` (`ptrace`, `perf_event_open`, any `personality`),
    `multiarch` (the 32-bit ABI, no socket-family filter, `modify_ldt`),
    `bluetooth` and `per-app-dev-shm`. `bluetooth` has no effect next to
    `multiarch`, which filters no socket family.
  - All devices (`devices=all`), and `/run/udev` read-only.
  - The network, and SysV IPC shared with the host (`shared=ipc`).
  - Wayland, X11, the PulseAudio socket, and PipeWire directly
    (`xdg-run/pipewire-0`).
  - `/mnt`, `/media` and `/run/media` read-write. `xdg-pictures`, `xdg-music`,
    `xdg-config/MangoHud` and `xdg-run/speech-dispatcher` read-only.
    `xdg-run/app/com.discordapp.Discord` (created if missing).
  - On the session bus, ownership of `com.steampowered.*` and talk access to
    notifications, power management, the screen saver, GNOME's session manager
    and the status notifier watcher. On the system bus, talk access to UDisks2
    and UPower.

  It needs two settings that widen the sandbox further: relaunches through
  Spawn (3.3) and X11 next to Wayland (2.1).
- **Why.** Steam relaunches itself through Spawn for the Steam Linux Runtime
  and its start-up check. The Steam client needs X11, and the X11 policy can't
  prove that it is an X11-only client (2.1). flatnix does not narrow Flathub's
  grants by app name.
- **Risk.**
  - `spawn = "all"` lets Steam relaunch itself with a caller-chosen `/usr`
    (3.3).
  - `x11 = "flatpak"` gives it X11, with the input of the other X11 clients.
    Together with the network, Landlock then scopes only signals, so every
    abstract Unix socket of the host stays reachable from the sandbox (1.2).
    The report says `NOTE: X11 + network: abstract-socket scoping off`.
  - `devel` and `multiarch` add kernel attack surface (1.3, 7.1). They allow
    `ptrace`, `perf_event_open` and `modify_ldt` inside the sandbox and the
    32-bit syscall ABI for every process, and there is no socket-family filter.
  - `shared=ipc` shares SysV shared memory, semaphores and message queues with
    host processes.
  - Steam's data in `~/.var/app/com.valvesoftware.Steam` is shared with a
    Flathub Steam of the same ID (4.5).
  - A shared Steam library lets the sandbox change programs that later run
    outside it. A library holds programs: the games, the Proton builds and
    Steam Linux Runtime in `steamapps/common`, and the Wine prefixes in
    `steamapps/compatdata`. The sandboxed Steam installs and updates them in
    every library it can write. This matters if an unsandboxed Steam uses the
    library too (`exclude = [ "steam" ]` or a Steam outside Nix), or if you run
    programs from it with `steam-run`. It holds for a library under your home
    that you grant, and for one on `/mnt`, `/media` or `/run/media`, which
    Flathub's entry grants read-write.
  - A grant of `~/.local/share/Steam/steamapps` takes the place of the
    sandboxed Steam's own default library at that path. Proton, the runtime and
    new games are then installed straight into it. A grant of the whole
    `~/.local/share/Steam` also hands the sandbox the host's Steam client.
- **Default.** Sandboxed, without the two settings. Steam's start-up check then
  fails. With the default Spawn access `none`, its Spawn calls get
  `org.freedesktop.DBus.Error.AccessDenied` from the D-Bus proxy (3.3). Steam's
  own library is in `~/.var/app/com.valvesoftware.Steam`. `/mnt`, `/media` and
  `/run/media` are writable, as in Flatpak.
- **Who is affected.** Steam users.
  - `programs.steam` also installs `steam-run`, a built-in exclude that stays
    unsandboxed without a warning. Whatever you start with `steam-run` runs
    outside any sandbox.
  - An app with `allowUserNamespaces` (1.1) can't serve Steam's pressure-vessel
    relaunches, which join the app's pid namespace (`SHARE_PIDS`). The report
    has a `CHECK` for that combination (3.3).
  - Users who also run an unsandboxed Steam with a library on `/mnt`, `/media`
    or `/run/media` share it by default.
- **How to decide.** If you use Steam, set both. Without Spawn (next to Flatpak
  without `interceptFlatpakPortal`), Steam stays sandboxed but can't start
  games on the Steam Linux Runtime. No test shows whether Steam runs without
  `devel` (`--disallow=devel`). The global `fhs.x11 = "declared"` (2.4) also
  keeps Steam's X11, but for every FHS app that declares it. `apps.steam.x11`
  limits the change to Steam.

  You may want to use a game library outside
  `~/.var/app/com.valvesoftware.Steam`. First ask whether an unsandboxed Steam
  uses it too, or whether you start programs from it with `steam-run`.
  - If not, the sandboxed Steam can have it. A library on `/mnt`, `/media` or
    `/run/media` is already granted. A library under your home needs a grant of
    its library folder.
  - If so, any grant of it lets the sandbox change what runs outside the
    sandbox. A grant of the library folder only has less risk than a grant of
    the whole Steam directory, but it is not safe.
- **Recommended.**

  ```nix
  security.flatnix.apps.steam = { spawn = "all"; x11 = "flatpak"; };
  ```

  - Give the sandboxed Steam libraries that only it uses: the default one in
    `~/.var/app/com.valvesoftware.Steam`, or a folder or drive of its own.
  - Do not share a library with an unsandboxed Steam. If one keeps its library
    under `/mnt`, `/media` or `/run/media`, remove that grant, for example
    `apps.steam.permissions = [ "--nofilesystem=/mnt" ];`.
  - To hand over a library under your home that no unsandboxed Steam uses any
    more, grant only its library folder, for example `apps.steam.permissions =
    [ "--filesystem=~/.local/share/Steam/steamapps" ];`. Never grant
    `~/.local/share/Steam` as a whole.
  - Do not set `allowUserNamespaces` for Steam, and do not grant compositor IPC
    sockets for gamescope (6.3).

  `exclude = [ "steam" ]` restores the unsandboxed Steam.
- **Evidence.** [Steam](../apps.md#steam), [spawn.md §5.12, §7](../spawn.md)
  and the Flathub entry in `db/flathub-permissions.json`.
  - `vm-steam-fhs`: the `devel`, `multiarch`, `bluetooth` and `per-app-dev-shm`
    features, `devices=all` and the `devel-multiarch-bluetooth` filter in
    effect.
  - `landlock.rs` unit tests: X11 with the network gives the signal scope only.

  Only the offline bootstrap is tested. The client update, login, games,
  Proton, a host library through the `steamapps` grant and `--disallow=devel`
  are not. See the manual checklist in
  [`tests/vm/README.md`](../../tests/vm/README.md).

## 7.3 Apps already sandboxed by another bubblewrap wrapper

- **What.** Some packages have desktop entries that start bubblewrap
  themselves, because they were made with nixpak or a similar tool. flatnix
  still sandboxes them like any other app. The report marks them `CHECK`
  (`starts another tool's bubblewrap sandbox`), and the build warns.

  The builder detects this from the program each entry starts. That is bwrap
  itself, or a script that names a store path's `bin/bwrap`, directly or in a
  small text file it names. nixpak's launcher reads bwrap's path from such a
  JSON file. Compiled programs are not read, so an app that embeds bwrap's path
  for its own helper sandboxes (glycin's image loaders) gets no `CHECK`.

  This does not concern FHS packages (`buildFHSEnv`, also nix-bwrapper's). FHS
  mode runs their root in flatnix's sandbox and does not apply their own
  bubblewrap options (7.1).
- **Why.** The signal comes from the package's own files. If it took the app
  out of flatnix's sandbox, any package could opt out by starting a bwrap with
  a loose policy (or with `--bind / /`). Only your configuration leaves a
  package unsandboxed.
- **Risk.** Without further configuration such an app does not start, because
  bubblewrap can't create its namespaces inside flatnix's sandbox
  (`--disable-userns` and the seccomp filter). If you leave the package alone
  with `apps.<name>.enable = false`, the app is only as confined as the other
  tool's policy makes it. flatnix does not check that policy. Its file, D-Bus,
  device and network access can be wider than Flathub's.
- **Default.** Wrapped, with the report `CHECK` and a build warning. The same
  holds with `extraPackagesToWrap` and for library wrappers with `force`.
- **Who is affected.** Users who install apps through another bubblewrap
  wrapper.
- **How to decide.** Pick one sandbox for each such app:
  - Install the plain package instead. You get flatnix's sandbox and Flathub's
    permissions.
  - Set `apps.<name>.enable = false` to use only the other tool's sandbox, if
    you trust its policy for that app. The report then lists the package as not
    wrapped, and the `CHECK` goes away.

  `apps.<name>.allowUserNamespaces` does not help. It allows user namespaces
  and `chroot`, but the mount calls bubblewrap needs (`mount`, `pivot_root`)
  stay blocked (1.1). The other tool's bubblewrap still can't start, and the
  app gets the extra kernel attack surface for nothing. You can't acknowledge
  this `CHECK`, because a package that keeps it does not start.
- **Recommended.** One sandbox per app. Remove the wrapper and install the
  plain package ([From nixpak or
  nix-bwrapper](../migrating.md#from-nixpak-or-nix-bwrapper)).
- **Evidence.** `bwrap_launcher` in
  `lib/mkprofile/flatnix_mkprofile/scripts.py` and `check_group_policy` in
  `wrap.py` next to it.
  - Unit tests `OtherBubblewrap` (`test_detection_never_unsandboxes`).
  - Lib checks `other-bubblewrap` and `other-bubblewrap-wrapped`.
  - `vm-compat`: the detected package stays wrapped and its own bubblewrap does
    not start. With `enable = false` it runs in its own sandbox only.

## 7.4 FHS packages: engine and desktop-component detection read the program the runScript runs

- **What.** In FHS mode a package's launchers are bubblewrap scripts that never
  run in the sandbox (7.1). The build looks at the program each launcher's
  runScript runs inside the FHS root instead
  ([wayland-only.md](../wayland-only.md) §2.6, "Where it is searched"). These
  detections do so:
  - X11, FileChooser portal and 32-bit programs.
  - The Chromium/Electron engine, which selects the `chromiumSandbox` handling
    (3.4). The packages those programs are in count as the package's own
    outputs for its large-program fallback ([spawn.md](../spawn.md) §6.5). A
    vendor build's runScript is often a script of the vendor package that
    starts its binary by a relative path.
  - Gecko programs. This only sets the manifest's `gecko` field and adds the
    Gecko note to the build report.
  - The privileged-Wayland-client signal of the desktop-component detection
    (5.1).
- **Why.** The same program should get the same handling whether nixpkgs ships
  it directly or behind a `buildFHSEnv` launcher. The bubblewrap script carries
  no signal of its own. If flatnix read only that script, an FHS Electron app
  with no Flathub base app would get neither zypak nor
  `ELECTRON_DISABLE_SANDBOX`. It would die at start in Chromium's sandbox
  setup. An FHS desktop component would be sandboxed and break.
- **Risk.** The package declares the signals, as outside FHS mode (3.4, 5.1).
  An FHS package whose runScript program carries them is handled like that
  program outside FHS mode:
  - A Chromium-family browser is not wrapped under `chromiumSandbox.browsers =
    "unsandboxed-app"` (the default without Spawn, and the library default).
    Its own bubblewrap script then runs on the host.
  - A desktop component is not wrapped under `desktopComponents =
    "unsandboxed"`.

  This gives a malicious package nothing new, because it could already carry
  the same signals without a `buildFHSEnv` launcher. With Spawn available (the
  module default), browsers and Electron apps get `zypak` and stay wrapped. A
  package whose engine is in a shared library (CEF in `libcef`, Qt WebEngine)
  is not detected by its programs. This is the same outside FHS mode.
- **Default.** On, without an option. The settings of 3.4 and 5.1 decide what a
  detection leads to.
- **Who is affected.** `buildFHSEnv` packages whose runScript runs a Chromium,
  Electron or privileged Wayland client program. The manifest's `engine` field
  and the report's desktop-component evidence name the program reached through
  the runScript.
- **How to decide.** As in 3.4 and 5.1. Without Spawn, set
  `chromiumSandbox.browsers = "disabled"` so that no package, FHS or not, stays
  unwrapped by claiming to be a browser. Keep the default `desktopComponents =
  "sandboxed"`, so that no package stays unwrapped by claiming to be a desktop
  component.
- **Recommended.** Make Spawn available, keep the defaults and follow the
  recommendations of 3.4 and 5.1.
- **Evidence.** `FhsMode.fhs_followed` in
  `lib/mkprofile/flatnix_mkprofile/fhsmode.py`, `Plan.group_engine` and
  `Plan.component_signals` in `wrap.py` next to it.
  - Unit tests `FhsMode` (`test_group_engine_follows_runscript`,
    `test_component_signals_follow_runscript`).
  - Lib checks `electron-fhs-runscript`, `chromium-zypak-fhs`,
    `chromium-fhs-default-unsandboxed`, `component-fhs-panel` and
    `flatnix-lib-components`.
  - `vm-zypak`: an element-desktop behind a `buildFHSEnv` launcher with no
    Flathub base app gets its kind from the program its runScript runs. It runs
    with zypak, and its renderers are in Spawn sub-sandboxes.
