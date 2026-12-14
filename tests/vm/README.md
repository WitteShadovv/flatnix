# tests/vm: NixOS VM tests

These are end-to-end tests of `security.flatnix`. Each test boots a NixOS VM
(`pkgs.testers.runNixOSTest`) with the module enabled, then checks the
wrapping decisions and what a sandboxed app can actually do. They are written
against the contract in `docs/architecture.md`, `docs/interfaces.md` and
`docs/profile-schema.md`, so they can only pass once the launcher, `lib/` and
the modules are integrated.

| attribute | file | what it checks |
|---|---|---|
| `vm-basic` | `basic.nix` | Covers the static wrapper output; no compositor is needed. `hello` passes through (`sw/bin/hello` resolves into the original store path). `gnome-text-editor` is wrapped: there is a bin script, the profile is matched to Flathub `org.gnome.TextEditor`, `--check-profile` passes, the desktop `Exec=` is rewritten with `flatnix-run --file-forwarding` and `@@` markers, `X-Flatpak=` is set, and the D-Bus service is rewritten. `swayimg` in `users.users.alice.packages` gets the strict profile, the synthesized `org.flatnix.swayimg` ID and a hidden alias. The `--print-bwrap-args` output of both profiles goes through a full bwrap option parser (argument counts for every bwrap 0.13 option; unknown options fail) and `check_bwrap_argv` (I3-I6): seccomp, `--unshare-user --disable-userns`, `/.flatpak-info` as `--perms 0600 --file` + `--ro-bind-data`, two `--lock-file`, the instance dir only as `--ro-bind`, `--remount-ro /` as the last mount operation (only `--setenv` follows), exact `FLATPAK_ID`; no bind (including `--bind-fd`) onto `/`, `/nix`, `/nix/store`, `/nix/var/**`, `/run`, `/etc`, `/usr`, `/run/current-system`, `/run/wrappers`, `/etc/static`; `/` or `/nix` sources only with a later covering `--tmpfs`; identity store binds inside the closure and read-only (no store path is ever bound writable); `--dev-bind` only for device nodes the profile's `devices`/`sockets` grant (`/dev` only with `devices=all`); no `--symlink`/`--chmod` over `/.flatpak-info`, the instance dir or `/nix`; non-identity store sources only from the closure, the host files (CA bundles, zoneinfo, fonts, alsa) or, for profile icon farms, at `/run/host/*/icons`. `filesystems=host` must produce host-root with `/run/host/root/nix` hidden; the strict profile must `--unshare-net` and `--tmpfs $HOME`. Also checks `/etc/flatnix/host.json` (roots only from §6.4 host paths or `extraHostClosureRoots`, which the test sets and which must be listed; closure files equal `nix-store -qR`) and `system.build.flatnixReport`. Escape and integration regressions: a GUI package's user unit with an inline `/bin/sh -c` command and a `default.target.wants` link does not run at login, its command goes through `flatnix-run`, and started by hand it runs sandboxed (host `/tmp` untouched); its fish `vendor_conf.d` script is not exported; with `services.gnome.evolution-data-server` and `gnome-online-accounts` enabled their session services stay activatable and EDS activates; with the default `runtimeOverrides = false` profiles have `runtimeOverrides` false and a planted user `global` override file does not change the strict dry run; the swayimg dry run mounts the icon theme of alice's profile at `/run/host/profile-share/<n>/icons/<theme>` and binds no package of that profile. |
| `vm-sandbox` (alias `nixos-basic`) | `sandbox.nix` (dbus-broker) | Runs a real session: a lingering user, headless sway with `wp_security_context_v1`, and xdg-desktop-portal with the gtk backend and the document portal. The test app's ID is forced to the Flathub ID `org.gnome.Calculator`, so its profile is matched. The probe and `checker.py` run inside its sandbox with a set of host variables exported that must not leak (`LD_PRELOAD`, `LD_AUDIT`, `LD_LIBRARY_PATH`, `SSH_AUTH_SOCK`, `PYTHONPATH`, `GTK_MODULES`, `GIO_EXTRA_MODULES`, `NIX_PATH`, `GDK_BACKEND`, `XAUTHORITY`, `DISPLAY`, `BASH_ENV`/`ENV` (the host control run proves the hook fires), `GCONV_PATH`, `GTK_PATH`, `GST_PLUGIN_PATH`, `QT_PLUGIN_PATH`, `TMPDIR`, `MALLOC_*`); `PATH`, `XDG_DATA_DIRS` and `XDG_CONFIG_DIRS` inside hold no host profile entries (`/run/current-system`, `/etc/profiles`, `~/.nix-profile`, ...) and only closure store paths. Common checks (`check_common_sandbox`): `/.flatpak-info` content (§6.2), not writable (EROFS), not renamable/unlinkable, `$XDG_RUNTIME_DIR/flatpak-info` resolves to it; only the own instance dir under `/run/flatpak/.flatpak`, read-only; the probe's environment keys are a subset of the §6.6 allowlist; every syscall Flatpak's filter blocks is blocked with Flatpak's errno (from the Flatpak probe captures in `tests/probe/reference/`; `bpf`, `io_uring_setup`, `userfaultfd` are not filtered by Flatpak and are not asserted); user/pid/mnt namespaces, empty capabilities, few visible processes; read-only `/`; `~/.var/app` shows only the own app; `~/.ssh`, `~/secret.txt`, another app's data, host `/tmp`, `/etc/nixos`, `/etc/flatnix-vmtest` invisible; `/nix/store` holds only the closure, the §6.4 host closures, the system icon farm's symlink targets and the locale archive, and never the system-path / user-environment / `/etc/static` roots or a package of the user's profile; the host locale works inside (`setlocale` succeeds, `LOCALE_ARCHIVE` names the bound store path; the host control run proves a non-C locale); `ListNames` and `ListActivatableNames` show only policy names, `Ping` does not reach `org.flatnix.HostSecret` (by well-known or unique name), `org.freedesktop.systemd1` or `org.freedesktop.Flatpak` (flatpak-session-helper runs in the VM; the host control run reaches it); `BecomeMonitor` and `UpdateActivationEnvironment` are denied; `Documents.Lookup` returns `NotAllowed`; no system bus; pulse, pipewire, X11 (unless shared network makes the abstract socket Flatpak-reachable), nix-daemon, systemd private, gpg-agent, docker, podman sockets unreachable; `/dev` only std nodes plus dri. Live instance from the host: `.flatpak/<id>/info` equals `/.flatpak-info`; `bwrapinfo.json` child-pid carries that info and is in another pid namespace; `pid`, `run-environ`; instance and per-app `.ref` fcntl-locked; every `xdg-dbus-proxy` (exact process name) runs on a non-host root with a `/.flatpak-info`, one with the instance's; exactly one new `.flatpak/wl` socket, and it is the inode mounted at the sandbox's `$WAYLAND_DISPLAY` (not the raw compositor socket); `flatpak ps` lists it; a later launch 3 s on (GC) keeps it. A `Documents.Add` from inside is granted by the portal to exactly the app's ID (also in `vm-strict`, with the synthesized ID). The desktop entry's rewritten `Exec=` is run with a host file for `%F`: the app gets the full common sandbox, the file arrives only as a document-portal path with its content, the host path is invisible, and the document belongs to the app. Two concurrent launches get distinct, locked instances. A `filesystems=host` app keeps `/nix/store` closure-only, `/run/host/root/nix` empty, no `/nix/var`. A `persist=` app with `~/vmlink -> /nix` exported: the persist dir works, the store is not re-exposed; its `~/hmlink -> <store file>` grant (a Home Manager dotfile) is readable through the recreated link and adds only that store path; swapping the persist and cache dirs for symlinks to `~/.ssh` (CVE-2024-42472 class) must not expose `~/.ssh` (the launcher refuses with exit 126). Symlinks pre-planted at `$XDG_RUNTIME_DIR/.flatpak/<app>` or its `tmp`/`xdg-run` (planting needs code running on the host): the launcher either refuses (exit 126, target unchanged) or follows them exactly as Flatpak 1.18.6 does (only per-app dir members, runtime-dir member links and empty mount points appear in the target, nothing existing changes). D-Bus activation of `org.gnome.Calculator` starts the sandboxed copy; that copy has seccomp mode 2, NoNewPrivs, no capabilities, `unshare(CLONE_NEWUSER)` = EPERM, a closure-only `/nix/store`, no `~/.ssh`/home/host paths, and no activation-environment variables. The portal's `XDG_DATA_DIRS` (§8.2) and startup time with closure size (§8.5) are checked/logged. |
| `vm-sandbox-dbus-daemon` | `sandbox.nix` (dbus-daemon) | the same as `vm-sandbox`, with `services.dbus.implementation = "dbus"` (§8.1: "check both implementations") |
| `vm-strict` | `strict.nix` | An unmatched app (no metainfo, desktop ID not reverse-DNS, in `users.users.alice.packages`) gets the strict profile: source `strict`, method `synthesized`, `shared=ipc`, `sockets=wayland;fallback-x11`, `devices=dri`, nothing else. **No network**: only `lo`, and the host's 127.0.0.1 TCP listener and abstract socket are unreachable (a host control run reaches both). **No home**: `~/.ssh` and `~/secret.txt` are invisible, `$HOME` is an ephemeral tmpfs (writes never reach the real home), and `~/.var/app/<id>` persists. The common sandbox checks run as well. A Flatpak override file for the app (`shared=!ipc;network;`) narrows the dry run (`--unshare-ipc`) without granting the network, with a notice on stderr. An app with its own reverse-DNS ID (`own-id`) is refused (exit 126) once a Flatpak with that ID exists in `~/.local/share/flatpak/app`. With `runtimeOverrides = true` (roadmap-v2.md section 5): a user `<appId>` override granting the network and a user `global` override with `!ipc` both apply, a group-writable override file aborts the launch, and an app with `filesystems=home` plus an explicit `xdg-data/flatnix/overrides:create` grant (refused with a warning) sees `$XDG_DATA_HOME/flatnix/overrides` empty, cannot rename it, and its writes there never reach the host; the directory is 0700. |
| `vm-process` | `process.nix` | Process, signal and terminal handling (architecture.md §6.12) with a wrapped terminal program (`proc.py`, strict profile, no compositor). The app's exit code and 128+N for a signal death are the launcher's status; a child the launcher inherited across exec (`sleep & exec app`) is not waited for. SIGTERM, SIGHUP and SIGINT sent to the launcher's pid (launcher started from a non-job-control `sh -c`, as under `timeout`) run the app's handler, the launcher exits with the handler's status, and no process of the sandbox remains. `timeout 5 <app>` terminates the app (`GOT SIGTERM`, rc 124). On a pty (`script`, `sh -c` without job control) the app has a controlling terminal, is in its foreground process group and reads stdin without being stopped; the shell has the terminal back afterwards. An app that ignores a group-wide SIGINT (^C) keeps the launcher and the terminal until it exits. Stopping the sandbox's group stops the launcher, SIGCONT to the launcher resumes the app; the sandbox's process group differs from the launcher's (CVE-2026-97029). |
| `vm-wayland` | `wayland.nix` | `wp_security_context_v1` end to end, with `wayland.securityContext = "require"` and headless sway 1.12 (which hides its privileged globals, `sway/server.c` `is_privileged()`, from security-context clients). `wayland-info` on the host must see the privileged globals (screencopy, image-copy-capture, wlr and ext data-control, virtual keyboard and pointer, layer-shell, foreign-toplevel, the security-context manager); the same `wayland-info` as a wrapped app sees none of them but still `wl_compositor`/`wl_shm`/`wl_seat`/`xdg_wm_base`, the debug log says the context was created and exactly one new `.flatpak/wl` socket appeared. Control: the same profile with `waylandSecurityContext = "off"` (raw socket) sees exactly the host's globals. A sandboxed window (`weston-flower`) shows up in sway's IPC tree with `sandbox_engine = org.flatpak`, `sandbox_app_id` = the app ID and `sandbox_instance_id` = the live instance (whose `info` names the app). ALSA configuration (§6.4, stand-in `/etc/alsa` and `/etc/asound.conf` files in the store): the strict profile's dry run binds neither them nor their store paths; the same profile with `sockets=pulseaudio`, or with `xdg-run/pipewire-0`, binds both. The time from launch to exec inside the sandbox is logged. |
| `vm-gpu` | `gpu.nix` | GPU paths (architecture.md §6.3 K, §6.4) on a VM with a `virtio-gpu-pci` device (`-vga none`; 2D, the build sandbox has no virgl) and `hardware.graphics.enable`; no compositor. Host: a DRM render node exists, `/run/opengl-driver` resolves to `graphics-drivers`, and the unwrapped probe's `eglinfo` works (control). `/etc/flatnix/host.json` lists that root, its closure holds Mesa and equals `nix-store -qR`, and there is no 32-bit root without `enable32Bit`. A strict app (`devices=dri`): its dry run obeys the invariants of the other tests (store binds only from its closure and the host closures, device binds only as granted) and its device binds are exactly Flatpak's dri list present on the VM, `/dev/dri` and `/dev/udmabuf` (besides the unconditional `/dev/ntsync`); inside, `/dev/dri` has the render node and it opens read-write, `/dev/udmabuf` exists, `/run/opengl-driver` resolves to the host's root (`-32` absent), its EGL vendor file, lavapipe ICD and `libEGL_mesa` are readable, `eglinfo -B -p surfaceless` reports an llvmpipe OpenGL renderer and `vulkaninfo --summary` a llvmpipe (lavapipe) device. The app's closure has libglvnd, the Vulkan loader and libgbm but no Mesa driver package, and the dry run binds the host closure's Mesa, so this works only through the host closure. The same app with `--nodevice=dri`: its dry run obeys the invariants and binds no device besides `/dev/ntsync`, no `/dev/dri` or `/dev/udmabuf` inside, the driver closure still mounted, surfaceless EGL still works. The 32-bit path is the evaluation check `eval-graphics-32bit` (`tests/flake-checks.nix`: with `enable32Bit` both tmpfiles link targets, `graphics-drivers` and `graphics-drivers-32bit`, are `host.json` keys; without it no 32-bit key). |
| `vm-sockets` | `sockets.nix` | Sound, X11 and the a11y bus against real servers in the VM (architecture.md §6.3, §6.9, §6.10). **Sound:** PipeWire, pipewire-pulse and WirePlumber in alice's session, with a null sink loaded through the host's `pactl`. An app with `--socket=pulseaudio` sees `PULSE_SERVER=unix:/run/flatpak/pulse/native`, `PULSE_CLIENTCONFIG=/run/flatpak/pulse/config` (`enable-shm=no`) and `$XDG_RUNTIME_DIR/pulse/native`, but no `pipewire-0`; `pactl info` inside reaches "PulseAudio (on PipeWire)"; `paplay` plays an 8 s tone into the null sink and exits 0, and the host sees the stream on that sink with `pipewire.client.access = "flatpak"`, `pipewire.access.portal.app_id` = the app ID and a numeric instance ID (PipeWire reads the client's `/.flatpak-info`). An app with `--filesystem=xdg-run/pipewire-0` reaches PipeWire natively (`pw-cli info 0` shows the core) and sees no pulse socket. The strict profile sees none of `$XDG_RUNTIME_DIR/pulse`, `/run/flatpak/pulse`, `pipewire-0`, `pipewire-0-manager`, has no `PULSE_SERVER`, and `pactl info` fails, also with `PULSE_SERVER` naming the host socket. **X11:** a standalone Xwayland on `:5` under sway, started with `-auth` (the host's own `xdpyinfo` fails without the cookie and with only foreign cookies). The host Xauthority holds cookies for `:5`, `:6`, `otherhost/unix:5` and the TCP display `10.0.0.1:5`. An app with `--socket=x11` (Wayland socket present, no network) gets `DISPLAY=:5`, `XAUTHORITY=/run/flatpak/Xauthority` holding exactly `<hostname>/unix:5` with the `:5` cookie, `/tmp/.X11-unix` with only `X5`, and `xdpyinfo` works; with only the foreign cookies on the host the filtered file is empty and `xdpyinfo` fails. With `XAUTHORITY` unset `~/.Xauthority` is filtered; set but empty, no file is (libXau's `XauFileName`). The strict profile (`fallback-x11`) gets no `DISPLAY`, an empty `/tmp/.X11-unix` and no Xauthority while the Wayland socket exists, and exactly the `sockets=x11` result when `WAYLAND_DISPLAY` names no socket. **a11y:** at-spi2-core (`services.gnome.at-spi2-core`); a host process owns `org.flatnix.A11ySecret` on the a11y bus and the host control reaches it, the registry's `Introspect`/`Ping` and `RequestName`. The dry run's proxy argv for the a11y bus is exactly Flatpak 1.18.6's fixed rules (`--filter --sloppy-names`, the two `--broadcast` and seven `--call` rules, the second `--filter`, `--call=<appId>.Sandboxed.*=org.a11y.atspi.Socket.Embedded`) for an app with `--talk-name=org.flatnix.A11ySecret --own-name=org.flatnix.A11yOwn`, whose session rules do carry the grants. Inside that app and the strict one: `AT_SPI_BUS_ADDRESS=unix:path=/run/flatpak/at-spi-bus` (a socket), no host `$XDG_RUNTIME_DIR/at-spi`, `GetRegisteredEvents` works, `ListNames` shows no well-known name besides the bus and the registry, and Introspect/Ping on the registry, Ping of the secret (well-known and unique name) and `RequestName` are refused. With `options.a11yBus = false` no a11y socket and no `AT_SPI_BUS_ADDRESS`. |
| `vm-dbus-precedence-broker`, `vm-dbus-precedence-dbus-daemon` | `precedence.nix` | Verification item §8.1, with `wrapServicePackages = false`: the bus has a wrapped copy (sw/) and a raw copy (`services.dbus.packages`) of the same service. The test asserts that activation starts the sandboxed copy. If it fails, `wrapServicePackages = false` is unsafe with that bus implementation. |
| `vm-electron` | `electron.nix` | element-desktop, signal-desktop and chromium (architecture.md 8.3) from `systemPackages`: the Electron profiles carry the `nix-electron:base` layer and `ELECTRON_DISABLE_SANDBOX=1`, chromium's the `nix-chromium:base` layer and `command.extraArgs = ["--no-sandbox"]` (and no variable); each app, started as a user service in the headless sway (with `--disable-gpu`: the VM has no GPU, and Signal otherwise sometimes never maps its window after the GPU process fails on EGL), is still running after 20 s (Flathub's Chromium grants `home`, so the `~/.ssh` check is skipped for it), owns an `xdg_shell` window in `swaymsg -t get_tree` that came through its Wayland security context (`sandbox_engine` `org.flatpak`, `sandbox_app_id` = app ID), and that process has the app's `/.flatpak-info`, seccomp, NoNewPrivs and no capabilities. A `grim` screenshot of each window is copied to the test output (`element-desktop.png`, `signal-desktop.png`, `chromium.png`). Needs 4 GiB guest RAM. |
| `vm-electron-inner-sandbox` | `electron.nix` (`innerSandbox = true`) | Negative control: `apps.<n>.environment.ELECTRON_DISABLE_SANDBOX = null` removes the variable again, and chromium's own wrapper script is started through `flatnix-run` with chromium's profile as an argument of its interpreter (bash is not one of the group's programs, so the launcher adds no `--no-sandbox`; everything else is the same); all three must die at start in Chromium's sandbox setup, with the "SUID sandbox helper" (or "No usable sandbox") FATAL error in their output. They run without core dumps (`LimitCORE=0`, `ulimit -c 0`): systemd-coredump keeps an aborting process alive until its core is written, which on slow runners outlasts the checks' time limits and would count a dying app as running. |
| `vm-spawn` | `spawn.nix` | `org.freedesktop.portal.Flatpak` Spawn (docs/spawn.md §10.2) with the real flatpak-portal in the default mode A (no `services.flatpak`; D-Bus activation starts `flatnix-flatpak-portal.service`, whose `FLATPAK` is the flatnix-spawn program; `flatpak-portal.service` does not exist; the program refuses a non-flatnix call with 125 and runs nothing). A test client inside a flatnix sandbox (`spawnclient.py`, Gio, raw `Spawn`/`SpawnSignal` with fd lists and options) starts `spawnprobe.py` in sub-sandboxes. Caller: strict profile plus network, pulseaudio, `devel`, `~/spawnrw`, `~/spawnshared:ro`, no `apps.<name>.spawn` (its profile has the default `spawn = sandbox`). Checks: a host process gets "only works in a flatpak"; an app with `apps.<name>.spawn = "none"` gets `SpawnExited` 125; a `SANDBOX\|NO_NETWORK` sub-sandbox has its own instance with `sandbox=true` and no `instance-path`, only `lo`, an empty `$HOME`, no `~/.var/app`, granted dirs, `/run/flatpak/doc`, bus socket or `WAYLAND_DISPLAY`, seccomp mode 2 with NoNewPrivs and the base filter (`perf_event_open` and `personality(PER_LINUX32)` EPERM while the `devel` caller gets EFAULT), its own pid namespace, `FLATPAK_ID`, and `SpawnExited` carries exit 7; with every sandbox flag except D-Bus it gets Wayland (socket in its runtime dir), the caller's network, still no devel, no X11 (caller has only fallback-x11), no ``/dev/snd` only as the caller has it; `ALLOW_DBUS` is refused; ro and rw expose fds work where the caller has them, a FIFO is refused (125), a non-`O_PATH` fd is dropped, an rw expose of a read-only grant is never writable; caller variables (`LD_PRELOAD`, `BASH_ENV`, `ENV`, `GCONV_PATH`, `FLATNIX_INSTANCE_ID`, `XDG_RUNTIME_DIR`, `FLATPAK_ID`) reach only the payload, the fixed ones win, no host canary appears, an `=` in a name is refused; `argv[0]` `--bind=/ /`, `-x`, `--help` and a relative cwd give 125, `@@`/option-like payload args stay literal; host binaries and store paths outside the closure (`/run/current-system/sw/bin/touch`, `hello`, `/run/wrappers/bin/su`, `/proc/1/root/…`) do not run and leave no host file; `flatnix-spawn --print-bwrap-args` driven from the host succeeds for the live caller (`--die-with-parent`, `--unshare-net`, `--assert-userns-disabled`, a pid namespace fd) and is refused (125) with a wrong `--parent-pid`, a forged or non-numeric instance id, another app's ref, or the runtime marker alone; `run-environ` and the instance record name the instance; `EXPOSE_PIDS\|NOTIFY_START`: `SpawnStarted`'s relative pid is the payload's bwrap in the caller's namespace, `SpawnSignal(SIGTERM)` reaches the payload (exit 42), SIGKILL and `WATCH_BUS` leave no process; with `spawn.maxInstances = 3` the 4th concurrent sub-sandbox gets 125 and the records are gone after the GC; the pass-through reaches a recording stub with argv and environment unchanged. A caller with `spawn = sandbox` asking for a relaunch gets 125 and an error naming `spawn = "all"`. Not covered: relaunches (`vm-steam-fhs`), zypak. |
| `vm-spawn-intercept` | `spawn.nix` (`intercept = true`) | the same checks in the opt-in mode B: `services.flatpak.enable` and `spawn.interceptFlatpakPortal`; D-Bus activation starts the system's `flatpak-portal.service` with the flatnix-spawn program as `FLATPAK` (drop-in), `flatnix-flatpak-portal.service` does not exist. |
| `vm-fhs-env` | `fhs.nix` | FHS mode (architecture.md §5.10, §6.13), offline, x86_64 only. A steam-run-style multi-arch `buildFHSEnv` (runScript `exec "$@"`; 32-bit zlib; a 32-bit test program `hello32.c` with interpreter `/lib/ld-linux.so.2` and no RPATH or store references; the test app's checker and probe; a desktop entry, so it is wrapped from `systemPackages` without forcing; a package `extraBwrapArgs` entry `--bind /srv /srv`). Profile: `fhs.rootfs`/`init`, the wrapper and `command.default` run the init script, two `glibcEtc` entries, layer `nix-fhs:multiarch` and feature `multiarch`, the package's bubblewrap script, `bubblewrap` and `container-init` outside the closure, the `/srv` bind listed as dropped, the manifest's `fhs.check` and `fhs.multiarchFilter` set and both `CHECK`s in `system.build.flatnixReport`. The dry run passes `check_bwrap_argv` with the two FHS exceptions (root entries at `/usr`, `/lib*`, ...; a read-only `<glibc>/etc` tmpfs with its two links), has no `/.host-etc`, no host `/etc` entry beyond flatnix's set, no host directory bind and no `/srv`. Inside: the 32-bit program runs (`sizeof(void *) == 4`, `zlibVersion()`), so ld-linux, libc and libz come from the root's `ld.so.cache`, which holds 64- and 32-bit libz; `/.flatpak-info` of the app, seccomp, NoNewPrivs, no capabilities, no `/.host-etc`, no `/etc/static`; the checker passes `check_common_sandbox` from inside the root (strict profile: no network). The same root with `apps.<n>.permissions = [ "--disallow=multiarch" ]`: the 32-bit program dies of SIGSYS (exit 159), the 64-bit ldconfig still builds the cache, and the probe sees every Flatpak-blocked syscall blocked; its `fhs.multiarchFilter` is false and the report has no multiarch `CHECK`. nixpkgs' `steam-run-free` (forced with `extraPackagesToWrap`, app ID `org.flatnix.steam-run`, Steam's two bwrap options dropped and reported like any other, `fhs.check` and `fhs.multiarchFilter` set, both `CHECK`s in the report): runs the 32-bit program copied into `~/.var/app/org.flatnix.steam-run` (which cannot run on the host). Not covered: Steam itself (the package stays excluded; its bootstrapper needs the network), real games, Proton, the Steam Linux Runtime (pressure-vessel needs the Spawn portal), 32-bit GPU drivers. |
| `vm-steam-fhs` | `steam.nix` | Steam in FHS mode and pressure-vessel-shaped Spawn relaunches (docs/spawn.md §10.4, §13), offline, x86_64 only, 3 GiB guest RAM. `programs.steam.enable` with Steam (unfree) from a second nixpkgs instance with `allowUnfreePredicate`; a test-tools package (checker, probes, Spawn client) and a 32-bit test program in `programs.steam.extraPackages`; the real flatpak-portal run by flatnix's own `flatnix-flatpak-portal.service` (default mode A). Profile: app ID `com.valvesoftware.Steam` from Flathub, `fhs` root, features `devel`/`multiarch`/`bluetooth`/`per-app-dev-shm`, `devices=all`, `persistent=.`, `options.spawn = all` from the test's `apps.steam.spawn = "all"` (the documented setting; nothing is built in), Steam's two `extraBwrapArgs` dropped and reported (`CHECK`; the manifest's `fhs.check` and `fhs.multiarchFilter` are true), no bubblewrap or container-init in the closure. Dry run: invariants with the FHS exceptions, no `/.host-etc`, no host directory bind, `--dev-bind /dev /dev`. Inside (`flatnix-run --profile <Steam's> -- <tool>`): the common sandbox checks (Steam's `x11` socket gives `DISPLAY` and the launcher's own `XAUTHORITY`), `personality(PER_LINUX32)` and `perf_event_open` pass (the devel-multiarch-bluetooth filter), `$HOME` is Steam's data directory and the user's home is invisible, `/dev/input`, `/dev/vda`, `/dev/uinput`, `/run/udev`, `/run/opengl-driver-32/lib`; a 32-bit program runs through the root's `ld.so.cache`, which lists `/run/opengl-driver-32/lib`. Relaunch from inside Steam's sandbox (Spawn without `SANDBOX`, `usr-fd` of a runtime tree in Steam's data, `EMPTY_APP`, `SHARE_PIDS`, `NOTIFY_START`): `/usr` and `/bin` are the tree, the tree's `etc/ld.so.cache` and other entries are at `/etc` but its `passwd` is not, `/app` empty, `/run/parent/{usr,lib32,etc/profile,app,nix/store,run/opengl-driver-32/lib}`, same app ID and filter, own instance with `instance-path`, the caller's pid visible, cwd and caller variables applied, fixed variables win, `unset-env` works; `app-fd` at `/app`; a plain relaunch keeps the FHS root, network and Steam's home; `NO_NETWORK` gives only `lo` and no `network` in `[Context]`; a non-`O_PATH` `usr-fd`, a file, `/usr` or `/etc` as `usr-fd`, and option-like `argv[0]` give 125. Steam itself (user service in sway, Xwayland `:0`): `/usr/bin/steam` unpacks its bootstrap into `~/.var/app/com.valvesoftware.Steam/data/Steam`; every Steam process (bootstrap script, `steam.sh`, the runtime's `setup.sh`, `srt-logger`, zenity, the 32-bit `ubuntu12_32/steam` client) runs with the app's `/.flatpak-info`, seccomp and NoNewPrivs; Steam's own `steam-runtime-check-requirements` passes, including its Flatpak sub-sandbox check (`steam-runtime-launch-client --app-path= --share-pids`, a real relaunch through flatpak-portal and flatnix-spawn); the 32-bit client then stops with "Steam needs to be online to update" (logged as `OBSERVED:`, not asserted); nothing appears in `~/.local/share/Steam` or `~/.steam`. |
| `vm-home-manager-nixos` | `home-manager.nix` (`mode = "nixos"`) | Home Manager's NixOS module with `useUserPackages` and `useGlobalPkgs`; flatnix enabled in NixOS only (the HM module comes in through `sharedModules` and inherits `apps.*`). Two test apps in alice's `home.packages`: each has its own wrapper and profile (wrapped individually, never the aggregate), the bin/ entries of `/etc/profiles/per-user/alice` lead through `home-manager-path` (passed through by the NixOS hook) to those wrappers, profiles use `/etc/flatnix/host.json`, and the strict app runs with the full common sandbox checks (`/.flatpak-info`, seccomp, closure-only store, filtered D-Bus, no home, no network); neither the per-user profile nor `home-manager-path` is in its `/nix/store`; `/etc/fonts` (realpath and `fonts.conf`) is bound; the second app runs under its own app ID. Needs the `home-manager` flake input. |
| `vm-home-manager-standalone` | `home-manager.nix` (`mode = "standalone"`) | The same apps from a standalone `homeManagerConfiguration`, on a VM without the flatnix NixOS module (no `/etc/flatnix/host.json`). alice runs its `activationPackage` herself (packages land in `~/.nix-profile` through the daemon); profiles have no host index, `nix-store` fallback and a store-path `tools.nixStore`; the same sandbox checks pass, neither `~/.nix-profile` nor `home-manager-path` is visible inside, `/etc/fonts` arrives through the launcher's `nix-store -qR` fallback and its cache in `$XDG_RUNTIME_DIR/.flatnix/cache` is filled. |

Supporting files:

| file | purpose |
|---|---|
| `default.nix` | `{ pkgs, self, packages ? self.packages.<sys>, flatnixModule ? self.nixosModules.flatnix, preconditionsOnly ? false, home-manager ? null, flatnixHomeModule ? self.homeManagerModules.flatnix }` → attrset of the tests above (`vm-home-manager-*` only with `home-manager`) |
| `common.nix` | the test apps; the session module (user `alice` with linger, `vmtest-sway`, `vmtest-session.target`, `vmtest-hostsecret`, `vmtest-listener`, portals); and `CFG` for the test script |
| `testapp.nix` | builds a fake GUI app with `bin/<pname>-check` (`checker.py`), `bin/<pname>-probe` (`tests/probe` static probe, inside the app's closure) and `bin/<pname>-service` (`service.py`), plus a desktop file and optionally a D-Bus service or metainfo |
| `checker.py` | in-sandbox JSON report: env, `/.flatpak-info`, full `/nix/store` listing, paths, writes, `unshare`, network, file arguments, D-Bus `ListNames`, `Documents.Lookup`, `Ping`s (`--unique` adds a host unique name), `BecomeMonitor`, `UpdateActivationEnvironment`, `--doc-add` (`Documents.Add`); `--hold-file` keeps the sandbox alive for host-side inspection |
| `service.py` | activatable session service: owns a name and writes `$XDG_DATA_HOME/activated.json` (`/.flatpak-info`, env, and its confinement: seccomp, NoNewPrivs, `unshare`, `/nix/store`, home/host paths) |
| `proc.py` | `vm-process` test app: exit with a code, raise a signal, wait for signals (handlers print `GOT <SIG>` and exit 100+N), report and read the terminal |
| `listener.py` | host-netns TCP and abstract-socket listener |
| `a11ycheck.py` | `vm-sockets`: JSON report of what an a11y bus allows (inside: the proxied `$AT_SPI_BUS_ADDRESS`; host control: the real bus), and a host owner of a name on the a11y bus |
| `hostcheck.py` | host-side helpers: fcntl lock test, icon-farm symlink-target store roots, store roots of `realpath`, store roots of every symlink hop |
| `helpers.py` | test-script prelude: session start-up plus host control run, wrapper/profile parsing, and the shared assertions |
| `stub-module.nix` | an option-only stand-in for `modules/nixos.nix`, used to evaluate the tests and run their session preconditions before the real module works. **With it, nothing is sandboxed.** |

The probe hook (`flatnix-run-probe`, `FLATNIX_PROBE`) is not used. The probe
sits in each test app's closure and runs as a normal `bin/` entry with the
app's profile. It receives its `PROBE_*` variables through
`security.flatnix.apps.<pname>.envPassthrough`, so the VM tests exercise the
module-default launcher build.

## Running

The tests need KVM (`system-features` must include `kvm` and `nixos-test`).

`tests/default.nix` merges these attributes into `checks.<system>`
(`flake.nix` imports it when it exists). From the repository root:

```sh
# git-tracked flake: untracked files are invisible, so add them first
git add -N tests/vm
nix build -L .#checks.x86_64-linux.vm-basic
nix build -L .#checks.x86_64-linux.vm-sandbox
nix build -L .#checks.x86_64-linux.vm-strict
nix build -L .#checks.x86_64-linux.vm-wayland
nix build -L .#checks.x86_64-linux.vm-sockets
# or, without touching git:
nix build -L "path:$PWD#checks.x86_64-linux.vm-sandbox"
```

The same tests without the flake `checks` wiring:

```sh
nix build -L --impure --expr '
  let f = builtins.getFlake "path:'"$PWD"'";
      pkgs = f.inputs.nixpkgs.legacyPackages.x86_64-linux;
  in (import ./tests/vm { inherit pkgs; self = f; }).vm-sandbox'
```

Interactive debugging (Python REPL; for example `start_session()`, then
`res = run_checker("/run/current-system/sw/bin/flatnix-vmtest-app-check")`):

```sh
QEMU_OPTS="-nographic" nix run -L --impure --expr '...same expression....vm-sandbox.driverInteractive'
```

### Isolation from your desktop

Everything a test asserts happens inside the QEMU guest: its own headless
sway, user `alice`, session bus, portals, `/tmp` and `$XDG_RUNTIME_DIR`.
Nothing reads the host's session, sockets, windows or environment, so open
windows or running apps on your desktop cannot change a result. `nix build`
runs QEMU headless inside the Nix build sandbox. Only `driverInteractive`
runs QEMU on your machine directly; without `-nographic` it opens a QEMU
window on your display (it still sees nothing of your session).

The one input taken from a capture on a real machine is the
`FLATPAK_BLOCKED` errno table in `helpers.py` (seccomp verdicts of Flatpak
1.18.6 from the Flatpak probe captures in `tests/probe/reference/`). Syscall
verdicts do not depend on what is running. The probe captures themselves
are taken in a controlled environment (`tests/probe/controlled-env.sh`:
empty environment, throwaway home and runtime dir, private session bus,
headless weston) and scrubbed of everything ambient (`tests/probe/scrub.py`),
so they no longer record the desktop they ran on.

### Before the module works: evaluation and preconditions

The stub module lets the tests evaluate, lint and type-check (`ty` and
`ruff` run when the driver is built). It also lets you check the session
harness: sway, the portals, the host services and the host control run of
the checker.

```sh
STUB='flatnixModule = ./tests/vm/stub-module.nix;'
# evaluate a test driver
nix eval --raw --impure --expr '
  let f = builtins.getFlake "path:'"$PWD"'"; pkgs = f.inputs.nixpkgs.legacyPackages.x86_64-linux;
  in (import ./tests/vm { inherit pkgs; self = f; '"$STUB"' }).vm-sandbox.driver.drvPath'
# run only the session preconditions (passes without flatnix)
nix build -L --impure --expr '
  let f = builtins.getFlake "path:'"$PWD"'"; pkgs = f.inputs.nixpkgs.legacyPackages.x86_64-linux;
  in (import ./tests/vm { inherit pkgs; self = f; '"$STUB"' preconditionsOnly = true; }).vm-sandbox'
```

## Notes and assumptions

* The test user is `alice` (uid 1000). The user is lingering, so
  `user@1000.service`, the session bus and `/run/user/1000` exist without a
  login. Commands run through `as-alice` (`runuser -l`, plus `XDG_RUNTIME_DIR`,
  `DBUS_SESSION_BUS_ADDRESS` and `WAYLAND_DISPLAY` taken from
  `systemctl --user show-environment`). `runuser` creates no logind session,
  so `flatnix-run` lands in the root's cgroup. The scope step either fails
  (non-fatal, per §6.10) or is skipped. D-Bus-activated instances run inside a
  `.service` and skip the scope by design.
* `xdg-desktop-portal.service` is `Requisite=graphical-session.target`. The
  session module therefore has a `vmtest-session.target` that binds it, and
  the test starts that target after sway.
* The forced app ID `org.gnome.Calculator` is deliberate: its Flathub entry
  grants `shared=network` and no filesystems. The network control for
  `vm-strict` therefore lives in the same harness. The VM does not install
  the real gnome-calculator.
* The `/nix/store` upper bound is computed on the host, independently of the
  module: the profile's `storeClosure`, `nix-store -qR` of every store root
  on the symlink chains of `/run/opengl-driver{,-32}`, `/etc/fonts` and the
  alsa files (minus the `/etc/static` tree), the store roots of the icon-farm
  symlink *targets*, and `realpath(LOCALE_ARCHIVE)`. The roots of
  `/run/current-system`, `sw`, the per-user profile, the default profile and
  `/etc/static` are always forbidden. `/etc/flatnix/host.json` may only list
  roots from that independent set. This matches architecture.md §6.3 A and
  §6.4.
* Failures of a sandboxed run include the launcher's stderr.
* Startup cost: the `startup cost` line in the `vm-sandbox` log reports
  milliseconds for a `--quick` run together with the closure size. The only
  assertion is a generous upper bound of 20 s.

## Status (last run against the real module)

See the final report of the last run; summary:

* Every test in the table above runs against the module and launcher in
  this tree, with no instrumented copies. CI (`.github/workflows/ci.yml`)
  runs the same list as the `justfile`'s `vm_tests`; `just test-all` runs
  them locally.
* `vm-process` (added with the launcher's supervisor, architecture.md
  §6.12) passes together with `vm-basic` and `vm-sandbox`; against the
  previous exec-after-`setpgid` launcher only its exit-code subtest passed.
* §8.1: both dbus-broker and dbus-daemon activate the wrapped copy, also
  with `wrapServicePackages = false`, and that copy is confined like a
  direct launch.
* §8.2: the portal's `XDG_DATA_DIRS` contains the system and per-user
  profiles on stock NixOS.
* Pre-planted symlinks at `$XDG_RUNTIME_DIR/.flatpak/<app>` or its
  `tmp`/`xdg-run` are followed, as Flatpak 1.18.6 does. The test accepts
  that or a refusal (exit 126), and fails on anything beyond Flatpak's
  behaviour (see `sandbox.nix`).
* `vm-home-manager-nixos` and `vm-home-manager-standalone` pass against
  Home Manager master (2026-12-13) and nixos-unstable; the flatnix modules
  needed no change for either setup.
* `vm-sockets` (pulse/pipewire, X11 under Xwayland, the a11y bus) passes;
  the only launcher change it needed is that an empty `XAUTHORITY` names
  no file (as libXau does) instead of falling back to `~/.Xauthority`.
* `vm-fhs-env` passes (2026-12-13, nixos-unstable): steam-run's root
  (445 store binds) and the small test root run 32-bit programs through
  the in-sandbox `ld.so.cache`.
* `vm-steam-fhs` passes (2026-12-13, nixos-unstable). It found one bug:
  an FHS relaunch bound the caller's `ld.so.cache` by fd, which bwrap
  cannot resolve (the file lives in the caller's private tmpfs); the cache
  is now passed as data. Steam's own sub-sandbox check failed before that
  fix with "requires a working D-Bus session bus and flatpak-portal
  service". See the Steam checklist below for what it cannot cover.
* Not covered: the setuid-bwrap path, X11 on a real Xorg server and remote/TCP
  X11 displays, PulseAudio itself (only pipewire-pulse), eavesdropping
  match rules (dbus-broker has none; the proxy filters every inbound
  message, and `BecomeMonitor` is tested), real GPU hardware and a hardware Mesa driver (`vm-gpu` renders
  with llvmpipe/lavapipe on a 2D virtio-gpu), a booted 32-bit driver closure
  (`eval-graphics-32bit` only evaluates it), NVIDIA, Mali and `/dev/kfd`
  nodes, systemd scope naming (`runuser` creates no logind session).

## Steam: manual checklist (needs the network and real hardware)

`vm-steam-fhs` stops where Steam needs the network. Before relying on the
sandboxed Steam, check on a real machine (with `programs.steam.enable` and
flatnix's Spawn service on; run `systemctl --user restart flatpak-portal`
once after the switch):

1. Steam starts, updates itself and shows its UI (steamwebhelper; if the
   UI stays blank, check `~/.var/app/com.valvesoftware.Steam/data/Steam/logs`
   for CEF sandbox errors; `-no-cef-sandbox` is the documented fallback,
   docs/spawn.md §7.6).
2. Log in; a library on `/mnt`, `/media` or `/run/media` can be added; a
   library elsewhere needs a grant (`apps.steam.permissions`).
3. A native Linux game that uses the Steam Linux Runtime (soldier/sniper)
   starts: pressure-vessel logs "Flatpak subsandbox" and the game runs in a
   relaunch instance (while it runs,
   `$XDG_RUNTIME_DIR/.flatnix/instances/*.json` has a record of kind
   `relaunch`).
4. A Windows game through Proton (≥ 5.13, also pressure-vessel) starts and
   renders with the GPU (pressure-vessel's graphics-driver capture through
   `/run/parent`, docs/spawn.md §13 [unverified]).
5. A controller works in Steam Input (`/dev/uinput`, `hidraw*`; needs
   `hardware.steam-hardware`, set by `programs.steam`).
6. Sound, voice chat (pipewire/pulse), and Steam's screenshots in
   `~/.var/app/com.valvesoftware.Steam`.
