# 1. Kernel surface

Part of [Security trade-offs](../security-tradeoffs.md), which explains the
fields of each entry.

## 1.1 `apps.<name>.allowUserNamespaces`

- **What.** `security.flatnix.apps.<name>.allowUserNamespaces = true` lets one
  app create user namespaces and call `chroot`. Firefox, LibreWolf, Thunderbird
  and other Gecko-based apps build their own sandbox from these and get it back
  in full. `bwrap` gets no `--disable-userns`, and the app gets the
  flatnix-only seccomp filter variant `nsnomount`:
  - It allows `clone(CLONE_NEWUSER)`, `unshare` and `chroot`.
  - It still blocks `mount`, `umount`, `umount2`, `pivot_root`, `setns`,
    `clone3` and the new mount API.
  - It refuses two ways to configure packet filters that Flatpak's filter
    allows. A socket of netlink protocol `NETLINK_NETFILTER` (nf_tables and the
    other nfnetlink subsystems) fails with `EAFNOSUPPORT`. `setsockopt` of the
    x_tables replace and add-counters options (iptables, ip6tables, arptables,
    ebtables) fails with `EPERM`.
  - It refuses io_uring, because a ring can open the same socket and set the
    same options without seccomp seeing it. `io_uring_setup`, `io_uring_enter`
    and `io_uring_register` fail with `ENOSYS`, as `clone3` does, and callers
    fall back to ordinary system calls.

  A direct PipeWire socket grant is withheld (see Default). Nothing else in the
  sandbox changes.
- **Why.** Flatpak blocks nested user namespaces for every app. flatnix keeps
  that default. It never turns the option on by itself, because no package
  signal can decide it. The sandboxes the option is meant for don't configure
  packet filtering inside their namespaces and don't need io_uring, so the
  filter refuses both.
- **Risk.**
  1. **More kernel attack surface.** Inside its own namespaces the app holds
     capabilities and reaches kernel code that has often had local privilege
     escalation bugs. This holds for the whole app and all its processes.

     The filter refuses nfnetlink and the x_tables replace and add-counters
     options, directly and through io_uring. Everything behind those interfaces
     needs `CAP_NET_ADMIN`, which the app holds only in a network namespace of
     its own. The sandboxes the option is for (Gecko's, a nested bubblewrap)
     set up their network namespace through `NETLINK_ROUTE` alone.

     Other network configuration stays reachable: routes, addresses, links,
     traffic control, xfrm, the IPVS socket options and the read-only x_tables
     options. So does the rest of the namespaced kernel code.

     With `multiarch` the filter has no `NETLINK_NETFILTER` and x_tables rules.
     libseccomp can't express them for the `socketcall()` ABI of the 32-bit
     architecture (i386 on x86_64, 32-bit Arm on aarch64). As with Flatpak's
     socket family rules, it therefore leaves them out for every architecture
     (see 1.3). The io_uring rules stay.
  2. **App identity.** Some host services identify a directly connected client
     by `/proc/<pid>/root/.flatpak-info`. With `chroot`, a compromised app can
     hide or forge that file towards them.
     - PipeWire (`pipewire-0`), measured: an app with a hidden identity is
       treated like a host app. It gets every camera, microphone and
       screen-cast stream without a portal dialog. A forged identity is
       believed. flatnix withholds this socket (see Default). So the risk
       applies only when you grant it back or a broad grant (`host`,
       `host-root`) includes the runtime directory.
     - PipeWire's PulseAudio server (`pipewire-pulse`, `sockets=pulseaudio`),
       measured: it does the same check with the same results. The app gains
       nothing measurable there. Every client of that socket can play and
       record, with or without the option. Any client may also declare itself a
       sound manager (`media.category=Manager`) and get full access.
     - Some Wayland compositors read the same file for clients without the
       security context. Under `wayland.securityContext = "auto"` the app gets
       the raw socket whenever the compositor lacks `wp_security_context_v1`.
       The risk applies there, and the launcher warns at each start of the app
       (2.3).

     Portals, Spawn and compositors that use the security context are not
     affected.
  3. **Spawn.** Spawn requests that would join the app's namespaces are refused
     (`EXPOSE_PIDS` for zypak, `SHARE_PIDS` for relaunches such as Steam's).
     The option together with `chromiumSandbox = "zypak"` is a build error.
- **Default.** Off for every app. The netfilter and io_uring rules come with
  the option (GUI and CLI) and can't be turned off on their own.

  **PipeWire.** With the option on, flatnix withholds every generated grant of
  a PipeWire socket in the runtime directory, such as `pipewire-0` and
  `pipewire-0-manager`. That covers `xdg-run/pipewire-*` and
  `/run/user/<uid>/pipewire-*` from the Flathub profile, flatnix's
  nix-overrides or another generated layer. Read-only grants count too, because
  a read-only bind does not stop `connect()`. The profile layer for this is
  `nix-userns:pipewire`. The profile's `match.dropped`, the manifest
  (`userNamespacesWithheld`) and a report `NOTE` name each withheld socket.

  The layer comes before your `apps.<name>.permissions`, so an explicit
  `--filesystem=xdg-run/pipewire-0` there grants the socket again. The `NOTE`
  then goes away and the identity `CHECK` names the socket. The PulseAudio
  socket, `host` and `host-root` are never withheld.

  Gecko does not need the PipeWire socket. It plays sound through the
  PulseAudio socket, and screen sharing and the camera go through the portals
  (or `/dev/video*`). Flathub's Firefox, LibreWolf and Thunderbird do not grant
  it. Some other Gecko browsers on Flathub do.

  CLI sandboxes have their own `allowUserNamespaces`. Their profiles start
  empty, so a PipeWire grant there is your own and is not withheld.

  **The Wayland warning.** An opted-in app that starts under
  `wayland.securityContext = "auto"` on a compositor without
  `wp_security_context_v1` prints this to stderr or the journal:
  `flatnix-run[<app ID>]: warning: allowUserNamespaces: the compositor has no
  Wayland security context. A compromised app can hide or forge its app ID
  towards compositors that identify clients by /.flatpak-info. Set
  wayland.securityContext = "require" to refuse`. The app still starts. Under
  `"off"` there is no warning, because no app gets the security context then. A
  Spawn sub-sandbox of the app prints nothing. It has no user namespaces of its
  own and can't `chroot`.
- **Who is affected.**
  - Without the option, Gecko-based browsers and mail clients run without their
    namespace and `chroot` layers. Their seccomp filter and file broker still
    work, as on Flathub.
  - An opted-in app that talks to PipeWire directly, not through the portals or
    the PulseAudio socket, loses that connection until you grant the socket
    back.
  - Users of GNOME (mutter), Weston and other compositors without
    `wp_security_context_v1` see the warning at every start of an opted-in app.
    Many of these compositors don't read `/.flatpak-info` at all, so the
    warning names a possibility.
  - An opted-in app or CLI tool (8.3) that sets up packet filtering in a
    network namespace of its own fails at that step. A nested container runtime
    with its own firewall is an example.
  - An opted-in program that uses io_uring, for example through liburing or
    libuv, gets `ENOSYS` as on a kernel without io_uring and uses ordinary
    system calls. One that requires io_uring fails. Without the option io_uring
    stays available, as in Flatpak.
- **How to decide.** You choose between the app's own inner isolation and more
  kernel surface for the whole app. flatnix needs unprivileged user namespaces
  on the host, so any unsandboxed process of your user can already reach this
  kernel surface. An unsandboxed browser is one. The option gives it back to
  one sandboxed app, so that its own sandbox can isolate its content processes.
  - Turn it on for a Gecko browser or mail client when you want the inner
    isolation and your compositor supports the security context.
  - Leave it off if the flatnix sandbox is your kernel-surface boundary (a
    hardened kernel, a shared machine).
  - Leave it off for Chromium and Electron apps, apps that relaunch through
    Spawn, and any app that does not build its own namespace sandbox.
  - A tool that must configure netfilter in its own network namespace, or that
    needs io_uring, does not work with the option. Run it outside flatnix or
    without that step.
  - If you grant the PipeWire socket back in `apps.<name>.permissions`, a
    compromised app gets unrestricted PipeWire access.

  The report's `CHECK` for the option lists the grants through which the app
  reaches such a service: the `pulseaudio` socket and, unless
  `wayland.securityContext = "require"`, the `wayland` socket. It also lists
  filesystem grants that are or contain a PipeWire, PulseAudio or Wayland
  socket at its default name. It does not list other paths under `/run` or the
  runtime directory. It does not recognise a socket the host moved
  (`PULSE_SERVER`, `PIPEWIRE_REMOTE`, a `WAYLAND_DISPLAY` not named
  `wayland-*`), so check grants of such paths yourself.
- **Recommended.**

  ```nix
  security.flatnix.apps.firefox.allowUserNamespaces = true;
  # only for an app that needs neither sound nor the microphone:
  # security.flatnix.apps.firefox.permissions = [ "--nosocket=pulseaudio" ];
  # Only "require" guarantees the security context: apps refuse to start
  # without it, so the compositor always gets the app ID from the launcher.
  # Only if every compositor you use supports wp_security_context_v1:
  # on one without it, no Wayland app starts.
  # security.flatnix.wayland.securityContext = "require";
  ```

  `wayland.securityContext` is one setting for every app. On a compositor
  without the protocol, `"require"` stops every Wayland app from starting. Keep
  `"auto"` there and accept that the opted-in app can hide or forge its
  identity if the compositor reads `/.flatpak-info`, or leave the option off.

  Also remove `host` or `host-root` grants from such an app. They include the
  runtime directory and are not withheld. The report's `CHECK` lists them. If
  the app runs no 32-bit code, keep `multiarch` off (`--disallow=multiarch`,
  1.3). With it, the `NETLINK_NETFILTER` and x_tables rules are not in the
  filter.

- **Evidence.** [Firefox-based browsers](../apps.md#firefox-based-browsers) has
  the measurements, with the PulseAudio socket in its "Cost 2" section.
  Invariant I4 is in [architecture.md
  §1](../architecture.md#1-goal-and-threat-model).
  - `vm-userns`: namespace inodes and seccomp state of every Firefox process,
    the filter variant and the argv difference. It also runs the netfilter and
    io_uring probes in an opted-in app's sandbox.
  - `vm-userns`, PipeWire layer: PipeWire runs in the test user's session. An
    opted-in app whose Flathub-style profile grants `pipewire-0:ro` and
    `pipewire-0-manager` has neither socket and reaches no PipeWire. The same
    kind of app without the option reaches it, and so does an opted-in one
    whose `apps.<name>.permissions` grant the socket back read-only.
    `pipewire-0-manager` is withheld too because PipeWire's own `pipewire.conf`
    sets `access.socket` for it to `unrestricted`.
  - `vm-sockets`: PipeWire's verdict on a PulseAudio client and whether it may
    mute a sink and record. It tests a genuine, a self-declared manager, a
    hidden and a forged identity, with `devices=all` and `devices=dri`.
  - `seccomp-behaviour`: probes against every filter. In a new user and network
    namespace the `userns` and `nsnomount` variants refuse `NETLINK_NETFILTER`
    and the x_tables options. They also do so with the high bits of the int
    arguments set. `NETLINK_ROUTE`, bringing up loopback, other socket options
    and a nested `bwrap --unshare-net` still work. The three io_uring calls
    give `ENOSYS`, also with multiarch and through the i386 ABI, so a
    `NETLINK_NETFILTER` socket requested through a ring fails at
    `io_uring_setup`. The Flatpak variants are unchanged.
  - `seccomp-golden`: the 16 Flatpak filters keep their hashes.
  - `eval-allow-userns`, and `test_user_namespaces_opt_in`,
    `test_userns_identity_grants` and `UsernsPipewireLayer` in
    `lib/tests/test_mkprofile.py`.
  - The lib tests `userns-pipewire-withheld`, `userns-pipewire-control`,
    `userns-pipewire-regrant` and `userns-pipewire-report`: the profile,
    manifest and report.
  - The build error and `USERNS_PIPEWIRE_LAYER` are in
    `lib/mkprofile/flatnix_mkprofile/wrap.py`.
  - The raw-socket warning: `userns_raw_socket_warning_only_for_userns_auto` in
    `launcher/src/run/wayland.rs`, and `vm-wayland` ("allowUserNamespaces on a
    compositor without wp_security_context_v1 (cage): auto warns"). The VM test
    runs the app on headless cage, which lacks the protocol. The warning
    appears once with the option and `"auto"`, also without `FLATNIX_DEBUG`. It
    does not appear without the option, with `"off"`, or under sway, which has
    the protocol. With `"require"` the app refuses to start.
  - Every flatnix host allows unprivileged user namespaces: the
    `modules/nixos.nix` assertions on `security.allowUserNamespaces`,
    `user.max_user_namespaces` and `kernel.unprivileged_userns_clone`, checked
    by `eval-host-userns`.

## 1.2 Landlock IPC scoping is best effort

- **What.** With `landlock = "auto"` the launcher scopes abstract Unix sockets
  and signals to the sandbox (Landlock ABI 6, Linux 6.12 or later). Where that
  does not work (an older kernel, Landlock not in `lsm=`, a setuid `bwrap`),
  `auto` goes on without it.
- **Why.** Under Flatpak an app with `--share=network` shares every abstract
  socket of the host: the X server's `@/tmp/.X11-unix/X0`, other sandboxes'
  sockets, legacy D-Bus or IBus sockets. Taking X11 away from such an app would
  not keep it off the X server. Landlock closes this where the kernel supports
  it.
- **Risk.** Without Landlock a network app can reach the host's abstract
  sockets, as under Flatpak. That includes the X server's abstract socket, even
  when the X11 policy took X11 away from the app. An X server that accepts
  local clients without a cookie (wlroots' Xwayland) then gives it full X11
  access. The same holds for a CLI sandbox (`security.flatnix.cli.<name>`) with
  `network`, which has no X11 grant at all.

  With Landlock there are two exceptions. An app with a local X11 display and
  the network gets only the signal scope, because libxcb does not fall back to
  the path socket. And two instances of one network app can't reach each
  other's abstract sockets.
- **Default.** `auto`.

  **Launch warnings.** On Linux 6.12 or later without working Landlock, the
  launcher warns at each launch and names the cause:
  - Landlock is built in but not in `lsm=` (the probe returns `EOPNOTSUPP`).
  - The kernel has no Landlock syscalls (`ENOSYS`). It was built without
    `CONFIG_SECURITY_LANDLOCK`, or a seccomp filter of a container or outer
    sandbox blocks them.
  - The probe failed with another error.

  A setuid `bwrap` always warns. On older kernels the launcher only logs a
  debug line, because running without Landlock is Flatpak's behaviour.
  Sub-sandboxes started through Spawn also log at debug level, because the
  app's own launch already warned. `landlock = "off"` is silent.

  The launcher also warns at each launch when the X11 policy withheld X11, the
  app has the network, `DISPLAY` is local and no scope applies. A CLI sandbox
  has no X11 policy. One with `network` and no X11 grant gets the same warning
  while `DISPLAY` is local (`the sandbox shares the host network and Landlock
  is not used (<why>): host abstract sockets, including the X server's, are
  reachable`), except with `landlock = "off"`.

  A CLI sandbox takes `cli.<name>.landlock`, or the global `landlock` when that
  is `null` (the default). Under `x11 = "deny"` an app with the network refuses
  to start without Landlock. `auto` acts as `require` there (exit 126), and the
  errors name the same causes.

  **The report** marks every app that shares the network and has `landlock =
  "off"` with a `NOTE`, because Flatpak does the same. A CLI sandbox on the
  host's network with `landlock = "off"` gets a `CHECK`. A conditional grant
  (`--share-if=network:<condition>`) counts when its condition can hold at a
  launch. If the policy withheld the app's X11, the `NOTE` names the X server's
  abstract socket. An app without the network gets no such line. It has its own
  network namespace, so it can't reach the host's abstract sockets anyway.

  **The NixOS module** also looks at the configured kernel
  (`boot.kernelPackages`) and its kernel command line. It does so when some app
  or CLI sandbox uses Landlock and the system boots a kernel of its own. With
  `boot.isContainer`, which runs the host's kernel, and with
  `boot.kernel.enable = false` it does not. Home Manager users that load the
  flatnix module count. An `apps.<name>.landlock` entry counts even when no
  installed package matches it, because app-ID keys are only resolved when the
  wrappers are built.
  - Evaluation warns when the configured kernel is 6.12 or later and the
    effective `lsm=` leaves out `landlock`. The warning names the `lsm=` it
    read. Add `landlock` to `security.lsm`, or to your own `lsm=` when that
    comes last.
  - The effective `lsm=` is the last one in `boot.kernelParams`, because the
    kernel keeps the last value. NixOS renders `security.lsm` into one `lsm=`
    after the ones you add without `lib.mkAfter`, so it overrides them. One
    added with `lib.mkAfter` comes last and wins. Quotes around the list
    (`lsm="yama,landlock"`) are removed, as the kernel does.
  - With no `lsm=` at all (`security.lsm = [ ]`), the kernel's built-in list
    decides. The module can't see that list and gives no warning.
  - A configured kernel older than 6.12 gets no warning, because pinning an LTS
    kernel is a normal choice. The report starts with a `CHECK` line instead
    (`CHECK: configured kernel <version> is older than 6.12: ...`).

  Standalone Home Manager can't see the kernel. On a 6.12 or later kernel the
  launcher's warning tells you. On an older kernel only `FLATNIX_DEBUG=1` shows
  that Landlock is not in use.
- **Who is affected.** Hosts with kernels older than 6.12 or without Landlock
  enabled. About 2,600 Flathub apps share the network. On a 6.12 or later host
  without Landlock, every launch warns until Landlock is enabled or `landlock =
  "off"` is set. Apps that rely on abstract sockets of the host or of their own
  other instances need `apps.<name>.landlock = "off"`. CLI tools that need a
  host abstract socket need `cli.<name>.landlock = "off"`.
- **How to decide.**
  - If your kernel has Landlock ABI 6, keep `auto`, or set `require` to refuse
    launches without it. On an older kernel, `auto` gives Flatpak's behaviour.
  - `require` refuses to start any app (exit 126) on a kernel without Landlock
    ABI 6 or with a setuid `bwrap`. That includes an older or rescue kernel and
    a boot with Landlock left out of `lsm=`. A NixOS host keeps running its old
    kernel after `nixos-rebuild switch` until the reboot, so it applies there
    too.
  - If you left Landlock out of `lsm=` on purpose, `landlock = "off"` silences
    the warnings and accepts the risk above.
  - Otherwise set `apps.<name>.landlock = "off"` only for an app that needs the
    abstract sockets of the host or of its own other instances.
  - A reachable X server matters most for a CLI sandbox with `network`, such as
    a coding agent that runs commands from what it reads. On a host whose
    kernel has Landlock, set `cli.<name>.landlock = "require"` for it, so that
    it never runs without the scope. The setting changes only that entry.
- **How to verify.** `cat /sys/kernel/security/lsm` shows whether the running
  kernel has Landlock enabled (`landlock` in the list), and `uname -r` its
  version. `FLATNIX_DEBUG=1 <app>` prints `landlock: ABI N, scoped
  abstract-unix-socket,signal (...)` on stderr when Landlock is in use, and
  `landlock: not used (<reason>)` when it is not. The dry run (`flatnix-run
  --profile <profile> --print-bwrap-args=json -- true`) shows the plan as
  `"landlock": {"abi": N, "scoped": [...]}`, or `null` without it.
  `system.build.flatnixReport` lists the `NOTE` and `CHECK` lines above.
- **Recommended.** Linux 6.12 or later with Landlock enabled (on NixOS the
  default `security.lsm` includes it) and `landlock = "auto"`. Use `"require"`
  on hosts where you want a guarantee, and `cli.<name>.landlock = "require"`
  for CLI sandboxes with `network`:

  ```nix
  security.flatnix.cli.my-agent = {
    package = pkgs.my-agent;
    network = true;
    landlock = "require";
  };
  ```
- **Evidence.** [Landlock IPC
  scoping](../flatpak-comparison.md#landlock-ipc-scoping) in the Flatpak
  comparison, [architecture.md §6.9](../architecture.md#69-x11) and
  [wayland-only.md §3](../wayland-only.md).
  - `vm-landlock`: abstract sockets and signals are refused, an app with X11
    and network gets only the signal scope, a second instance, and no app
    warns.
  - `vm-landlock-unavailable`: a 6.12 or later kernel booted with `lsm=`
    without `landlock`. Each launch warns and names `lsm=`, `landlock = "off"`
    does not, and the errors of `require` and `x11 = "deny"` name it.
  - Both VM tests also run networked CLI entries. With Landlock the X server's
    abstract socket gives `EPERM` and nothing warns. Without it the entry
    reaches the socket and warns once per launch, `off` does not warn, and
    `require` refuses to start.
  - `eval-landlock-kernel`: the evaluation warning for a 6.12 or later kernel
    whose last `lsm=` lacks `landlock`, and for a global `"off"` with a
    `cli.<name>.landlock = "require"` entry. It checks that there is no warning
    without any `lsm=` or for a user `lsm=` that the module's own follows.
    There is also none with `landlock = "off"` or when every CLI sandbox has
    `"off"`. `linuxPackages_6_6` gets the report flag instead.
  - `eval-cli`: `cli.<name>.landlock` reaches the profile, `null` is the global
    value, and the report has its `CHECK`.
  - Unit tests in `launcher/src/run/landlock.rs`:
    `missing_cause_by_release_and_errno`, `unused_notice_and_refusal_cause` and
    `cli_networked_without_landlock_warns`.
  - `lib/tests/test_mkprofile.py`: `test_report_lines`,
    `test_landlock_off_network_report`, `test_landlock_kernel_report` and
    `test_landlock_per_entry`.

## 1.3 Seccomp: the multiarch filter and i386

- **What.** flatnix passes Flatpak's seccomp filters, byte-identical on x86_64
  and aarch64. Flatpak's `multiarch` filter (for 32-bit code) does not filter
  socket families, so `AF_ALG`, `AF_VSOCK`, `AF_PACKET` and others reach the
  kernel. It also allows `modify_ldt`, which every other filter answers with
  `EPERM` (`seccomp/tests/run.sh` checks both cases). Four layers of an app's
  profile can turn the filter on:
  - the matched Flathub entry (about 50 entries declare `multiarch`, mostly game
    launchers, Wine front-ends and emulators)
  - `lib/data/nix-overrides.json`
  - a multi-arch FHS root, so in FHS mode the package's metadata decides it
  - your own `apps.<name>.permissions`

  A Flathub entry's grant was written for the Flathub build of the app. The
  nixpkgs package that receives it is a different binary and may be 64-bit
  only. Filters for i386 hosts are not pre-generated.
- **Why.** 32-bit programs need the `multiarch` filter to run, as on Flathub.
  Without it, seccomp kills a process at its first 32-bit system call.
- **Risk.** With the filter on, any process in the sandbox can use every socket
  family, the 32-bit syscall ABI and `modify_ldt`, also a 64-bit-only one. This
  is the same as for a Flathub app with `multiarch`. A family filter can't be
  added back while the 32-bit ABI is allowed. A 32-bit `socket()` can go
  through `socketcall`, whose arguments seccomp can't inspect. For a package
  that runs no 32-bit code, the grant only adds kernel attack surface. Without
  the filter, a 32-bit program crashes.

  Together with `allowUserNamespaces` (1.1, 8.3), `multiarch` also drops the
  flatnix-only `NETLINK_NETFILTER` and x_tables rules for the app's own network
  namespace. The io_uring rules stay.
- **Default.** The filter is on when a layer above grants it and no later layer
  removes it. The report then has one line for the app that names the layers,
  for example `granted by: flathub:org.libretro.RetroArch` or `granted by:
  flathub:com.valvesoftware.Steam, nix-fhs:multiarch`. The line is a `CHECK`
  when flatnix's own data granted it (a `nix-` layer) and a `NOTE` otherwise.
  The manifest records the same list as the group's `multiarch.from`.

  When no layer grants the filter outright, the build looks for dynamically
  linked 32-bit programs in what the app runs. It looks at the app's programs,
  the programs their wrappers start, and every ELF file of those programs' own
  packages. The file and depth limits are those of the other program scans. It
  counts 32-bit ELF programs (`ET_EXEC` or `ET_DYN`) for the 32-bit companion
  of the profile's architecture (i386 on x86_64, 32-bit Arm on aarch64). Their
  program interpreter must be a loader in the Nix store, as in nixpkgs' i686
  and armv7l builds. These do not count:
  - Statically linked 32-bit images, such as boot ROMs and boot loader images,
    and relocatable objects, such as boot loader modules. The app does not run
    them as programs.
  - Programs whose interpreter is outside the store, such as
    `/lib/ld-linux.so.2` in a prebuilt program for another distribution. A
    sandbox outside FHS mode has no `/lib`, so they fail with `ENOENT` with or
    without the filter.

  For each one found, up to eight, the report says `CHECK: <path> is a 32-bit
  program: without multiarch seccomp kills it (Bad system call)`, and the
  manifest lists them in `compatPrograms`. The search never grants the filter
  and never removes it.

  A filter granted under conditions (`--allow-if=multiarch:<condition>`) is off
  wherever a condition is false at run time. The build searches then too. The
  `CHECK` says `multiarch is granted only if <conditions>`, and the manifest
  lists the conditions as `compatPrograms.onlyIf`.

  Packages with a multi-arch FHS root are not searched, because the root turns
  the filter on (`nix-fhs:multiarch`). A single-arch FHS root is searched. It
  has no 32-bit loader in `/lib`, but a program whose loader is in the store
  starts there and is killed without the filter.
- **Who is affected.**
  - Sandboxed nixpkgs packages matched to a Flathub entry with `multiarch`, for
    example Steam, Lutris, Bottles, Heroic, RetroArch, PeaZip, Adobe Reader,
    Android Studio, Bitwig Studio, Unity Hub, Wine and itch. Several game
    launchers are in the built-in excludes and are sandboxed only when you add
    them with `extraPackagesToWrap`.
  - FHS packages with 32-bit libraries. In nixpkgs these are `steam`,
    `steam-run` when you sandbox it with `extraPackagesToWrap`, `lutris`,
    `bottles`, `immersed` and `am2rlauncher`.
  - Packages that ship 32-bit programs and get no multiarch grant. The report
    names them.
  - i386-only systems are not supported.
- **How to decide.** Ask whether the package runs 32-bit programs.
  - Steam's client, Wine prefixes with 32-bit Windows programs and emulators
    with 32-bit cores do.
  - A 64-bit-only nixpkgs build of an archiver, a PDF reader or an IDE does
    not, even if its Flathub entry declares `multiarch`.
  - Lutris, itch and the Wine front-ends download 32-bit code at run time. The
    package's files don't answer the question then, and the build gives no
    hint.

  If nothing 32-bit runs, remove the grant with `--disallow=multiarch`. You can
  safely try this. If you guess wrong, the 32-bit program dies with `Bad system
  call` (`SIGSYS`, exit status 159), and you add the grant back. In FHS mode
  the root's 32-bit `ldconfig` then fails harmlessly. The 64-bit one builds the
  library cache (`mkFhsInit` in `lib/wrapPackage.nix`), so 64-bit programs keep
  working.

  If the report flags a package with `CHECK: <path> is a 32-bit program`, add
  `--allow=multiarch` only if that program must run. The grant also turns off
  socket-family filtering and allows `modify_ldt`.
- **Recommended.** `apps.<name>.permissions = [ "--disallow=multiarch" ]` for
  every package that runs no 32-bit code, FHS or not. The report line then
  disappears. `apps.<name>.permissions = [ "--allow=multiarch" ]` only for a
  flagged package whose 32-bit programs you use.
- **Evidence.** [buildFHSEnv packages](../apps.md#buildfhsenv-packages),
  [32-bit programs outside FHS
  mode](../apps.md#32-bit-programs-outside-fhs-mode), [Platforms and NixOS
  releases](../compatibility.md#platforms-and-nixos-releases),
  [`seccomp/README.md`](../../seccomp/README.md) and [architecture.md
  §5.10](../architecture.md#510-fhs-mode-buildfhsenv-packages).
  - `seccomp-filters`, and `seccomp-flatpak-parity` on x86_64 and aarch64. The
    16 filters, also the `multiarch` ones, are byte-identical to the ones
    nixpkgs' `flatpak run` builds with the same libseccomp ([what it
    compares](../../seccomp/README.md#comparison-with-flatpak)).
  - `seccomp-behaviour`: `modify_ldt` returns `EPERM` without `multiarch` and
    follows the baseline with it.
  - `vm-fhs-env`: runs a 32-bit program. With `--disallow=multiarch` it exits
    with status 159 while the 64-bit `ldconfig` still builds the cache.
  - The lib check `multiarch-report`: a package matched to a Flathub entry with
    `multiarch` gets the `NOTE` with `flathub:<id>`, `--disallow=multiarch`
    removes it, and single-arch packages get none.
  - The lib check `compat32-report`: the `CHECK` names a dynamically linked
    32-bit program and the condition of `--allow-if=multiarch`. It does not
    appear with `--allow=multiarch` or for a Flathub app that declares
    multiarch. It also does not appear for a static 32-bit image, a program
    whose loader is `/lib/ld-linux.so.2` or a single-arch FHS root without
    32-bit programs. The profile is unchanged.
  - The lib check `fhs-report`, and the `MultiarchGrants` and `CompatPrograms`
    unit tests in `lib/tests/test_mkprofile.py`.

## 1.4 Host requirement: unprivileged user namespaces

- **What.** flatnix runs `bwrap` from the Nix store as your user, without
  setuid. bwrap then needs unprivileged user namespaces to build the sandbox.
  NixOS allows them by default.

  Ubuntu 23.10 and later restrict them with AppArmor
  (`kernel.apparmor_restrict_unprivileged_userns = 1`). Only a program whose
  AppArmor profile allows `userns` gets a usable user namespace. The store
  `bwrap` has no such profile, so with standalone Home Manager on Ubuntu no
  flatnix app starts. There are two ways to allow it:
  1. Turn the restriction off for the whole system with `sysctl
     kernel.apparmor_restrict_unprivileged_userns=0`, and make it permanent in
     `/etc/sysctl.d/`.
  2. Give the store `bwrap` an AppArmor profile that allows `userns`. Its store
     path changes with most nixpkgs updates. The profile either names the
     current path and must be updated each time, or matches a glob such as
     `/nix/store/*/bin/bwrap`.
- **Why.** A setuid bwrap needs no user namespaces, but the modules do not use
  one. They accept only a `tools.bwrap` that is a plain store path, and the Nix
  store holds no setuid files. With a setuid bwrap the launcher can't pass
  `--disable-userns` (invariant I4), so only the seccomp filter would block
  nested user namespaces. A setuid binary is also attack surface for every
  local user.
- **Risk.** Option 1 gives every program on the machine unprivileged user
  namespaces again. NixOS and most other distributions ship that way, but
  Ubuntu's restriction exists to remove that kernel attack surface. Option 2
  keeps the restriction for everything else. A glob over `/nix/store` matches
  any program named `bwrap` that a local user adds to the store. With several
  users it is close to option 1. With either option, flatnix still blocks user
  namespaces inside the sandbox (`--disable-userns` and the seccomp filter).
- **Default.** flatnix changes no host setting. On NixOS nothing is needed.
- **Who is affected.** Standalone Home Manager on Ubuntu 23.10 and later. Other
  systems can turn unprivileged user namespaces off in other ways, for example
  with `user.max_user_namespaces = 0`. An AppArmor profile does not help there.
  Raise that setting above 0.
- **How to decide.** On a single-user desktop, option 1 is simple and matches
  NixOS. If other people use the machine, or you want to keep Ubuntu's
  restriction for other programs, use option 2 with the exact store path.
- **Recommended.** Option 2 with the exact path of the store `bwrap`. `jq -r
  .tools.bwrap` on the profile that a wrapped program's script names prints it.
  For example, in `/etc/apparmor.d/flatnix-bwrap`:

  ```
  abi <abi/4.0>,
  include <tunables/global>

  profile flatnix-bwrap /nix/store/<hash>-bubblewrap-<version>/bin/bwrap flags=(unconfined) {
    userns,
  }
  ```

  Load it with `sudo apparmor_parser -r /etc/apparmor.d/flatnix-bwrap`, and
  update the path after a Home Manager switch that changes it.
- **Evidence.** Invariant I4 in [architecture.md
  §1](../architecture.md#1-goal-and-threat-model). The `tools.bwrap` check is
  `toolErrors` in `modules/common-options.nix`, used by `modules/wrap.nix`.
  `bwrap_unprivileged` in `launcher/src/run/mod.rs` detects a setuid bwrap.
  [`CONTRIBUTING.md`](../../CONTRIBUTING.md) uses the same sysctl for the
  seccomp unit tests. No CI job runs on Ubuntu or with the restriction on.

## 1.5 io_uring: `hardening.ioUring`

- **What.** io_uring is a Linux interface for asynchronous I/O. A program sets
  up a ring with `io_uring_setup`, then submits operations through it, such as
  reading, writing, opening a file or connecting a socket. Flatpak's seccomp
  filter does not restrict it. With the default `hardening.ioUring = "allow"`
  flatnix does not either. The exception is the seccomp variants that
  `allowUserNamespaces` selects for apps and CLI sandboxes. They always refuse
  it ([1.1](#11-appsnameallowusernamespaces)).

  With `"deny"`, the launcher stacks a second, flatnix-only filter on top of
  Flatpak's. `io_uring_setup`, `io_uring_enter` and `io_uring_register` return
  `ENOSYS`, as on a kernel built without io_uring. Flatpak's filter stays
  byte-identical, and the second filter changes nothing else. It also covers
  the 32-bit syscall ABI that the `multiarch` filter allows
  ([1.3](#13-seccomp-the-multiarch-filter-and-i386)). Set it per app with
  `apps.<name>.ioUring` and per CLI sandbox with `cli.<name>.ioUring`. Spawn
  sub-sandboxes get the setting of the app that starts them.
- **Why.** seccomp does not see the operations a program submits through a
  ring, so the argument rules of Flatpak's filter do not apply to them.
  Landlock, the mount namespace and the network namespace still do, so io_uring
  can't open a file the sandbox does not see. io_uring is also a large and
  complex part of the kernel. Container runtimes (Docker, containerd, Podman),
  Android and ChromeOS block it by default. flatnix allows it by default
  because Flatpak does and some programs need it.
- **Risk.** With `allow`, an app can get around the argument rules of the
  seccomp filter through io_uring, and it can reach the kernel's io_uring code.
  With `deny`, programs that use io_uring must fall back to other I/O. Most do,
  because libraries treat `ENOSYS` as a kernel without io_uring. Programs
  without a fallback fail, for example QEMU with `aio=io_uring`, and some
  databases and storage tools built on io_uring-only runtimes.
- **Default.** `allow`. Every sandbox gets Flatpak's filter alone, through
  `bwrap --seccomp`. With `deny`, bwrap gets both filters through
  `--add-seccomp-fd`, because it refuses `--seccomp` together with that option.
  The report marks each sandbox with `NOTE: io_uring denied`.
- **Who is affected.** With `allow`, every sandbox, whatever the app's
  permissions. With `deny`, apps and tools that need io_uring. They fail with
  an error that names `io_uring_setup` or `ENOSYS`, or "function not
  implemented".
  - GUI apps rarely need it. GLib, Mesa, Wine and Steam are not known to. libuv
    (Node.js, Electron) is built to fall back, and Chromium's renderer sandbox
    already blocks it.
  - CLI tools are more likely to, such as virtual machines, databases, storage
    and benchmark tools.
- **How to decide.** If none of your sandboxed programs needs io_uring, deny
  it. If one does, deny it globally and allow it for that app or tool only.
- **Recommended.** `security.flatnix.hardening.ioUring = "deny"`, with
  `apps.<name>.ioUring = "allow"` or `cli.<name>.ioUring = "allow"` for a
  program that fails without it. You can also turn io_uring off for the whole
  machine with `boot.kernel.sysctl."kernel.io_uring_disabled" = 2` (Linux 6.6
  and later). That covers unsandboxed programs as well, and `io_uring_setup`
  then returns `EPERM`.
- **Evidence.** [`seccomp/README.md`](../../seccomp/README.md) describes the
  stacked filter. The code is `SeccompFilters` in `launcher/src/run/mod.rs`.
  - `seccomp-behaviour`: every one of the 48 filters, alone and with the
    stacked filter. io_uring returns `ENOSYS`, and every other probe gives what
    the filter alone gives, also for socket families and for the i386 ABI of
    the `multiarch` filters.
  - `seccomp-golden`: Flatpak's 16 filters are unchanged.
  - `seccomp/tests/cli-and-nix.sh`: the generator options.
  - Launcher tests: `io_uring_deny_stacks_the_seccomp_filters` checks the bwrap
    argv of apps and CLI sandboxes, and `sub_sandboxes_inherit_io_uring_deny`
    that of a Spawn sub-sandbox. `missing_stacked_filter_fails_closed` checks
    that a `deny` launch is refused without the stacked filter. The others are
    `check_profile_needs_the_stacked_filter_for_io_uring_deny` and
    `io_uring_option_round_trip`.
  - The lib checks `io-uring-*` and `cli`, and `eval-option-plumbing`.
  - `vm-basic`: an app's dry run, and a CLI sandbox that starts under both
    filters and probes them.

  No survey was made of which packaged apps need io_uring.
