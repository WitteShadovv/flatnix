# 1. Kernel surface

Part of [Security trade-offs](../security-tradeoffs.md), which explains
the fields of each entry.

## 1.1 `apps.<name>.allowUserNamespaces`

- **What.** `security.flatnix.apps.<name>.allowUserNamespaces = true` lets
  one app create user namespaces and call `chroot`. Apps that build their
  own sandbox from these (Firefox, LibreWolf, Thunderbird and other
  Gecko-based apps) then get it back in full. `bwrap` gets no
  `--disable-userns`, and the app's seccomp filter is the flatnix-only
  `nsnomount` variant. It allows `clone(CLONE_NEWUSER)`, `unshare` and
  `chroot`, and keeps `mount`, `umount`, `umount2`, `pivot_root`, `setns`,
  `clone3` and the new mount API blocked. It also refuses the packet
  filter configuration interfaces, which Flatpak's filter does not: a
  socket of netlink protocol `NETLINK_NETFILTER` (nf_tables and the other
  nfnetlink subsystems) fails with `EAFNOSUPPORT`, and `setsockopt` of
  the x_tables replace and add-counters options (iptables, ip6tables,
  arptables, ebtables) fails with `EPERM`. seccomp does not see requests
  submitted through an io_uring ring, which can open the same socket and
  set the same options, so the variant also refuses io_uring:
  `io_uring_setup`, `io_uring_enter` and `io_uring_register` fail with
  `ENOSYS`, as `clone3` does, and callers fall back to ordinary system
  calls. A direct PipeWire socket grant is withheld (see Default);
  nothing else in the sandbox changes.
- **Why.** Flatpak blocks nested user namespaces for every app. flatnix
  keeps that default and never turns the option on by itself, because no
  package signal can decide it. The netfilter and io_uring rules narrow
  what the option opens to what the sandboxes it is meant for use: none
  of them configures packet filtering inside its namespaces or needs
  io_uring.
- **Risk.**
  1. More kernel attack surface. Inside its own namespaces the app holds
     capabilities and reaches kernel code that has been a frequent source
     of local privilege escalation bugs. The surface belongs to the whole
     app, not only to its content processes. The app's seccomp filter
     refuses nfnetlink and the x_tables replace and add-counters options
     (see What), directly and through io_uring. Every operation behind
     those interfaces needs `CAP_NET_ADMIN`, which the app holds only in a
     network namespace of its own, and the sandboxes the option is for
     (Gecko's, a nested bubblewrap) set up their network namespace
     through `NETLINK_ROUTE` alone. Other network configuration stays
     reachable: routes, addresses, links, traffic control, xfrm, the IPVS
     socket options and the read-only x_tables options, as does the rest
     of the namespaced kernel code. With `multiarch` the `NETLINK_NETFILTER`
     and x_tables rules are not in the filter: they are added like
     Flatpak's socket family rules, which libseccomp cannot express for
     the `socketcall()` ABI of the 32-bit architecture in the filter
     (i386 on x86_64, 32-bit Arm on aarch64) and so leaves out for every
     architecture (see 1.3). The io_uring rules stay.
  2. App identity. With `chroot`, a compromised app can hide or forge its
     `/.flatpak-info` towards host services that identify a directly
     connected client by `/proc/<pid>/root/.flatpak-info`. Measured for
     PipeWire (`pipewire-0`): a hidden identity is treated like a host app,
     which gets every camera, microphone and screen-cast stream without a
     portal dialog, and a forged identity is believed. PipeWire's PulseAudio
     server (`pipewire-pulse`, `sockets=pulseaudio`) uses the same check,
     also measured: a hidden identity is treated as a host client, and a
     forged one is believed. On that socket this gains nothing measurable:
     any client of it may declare itself a sound manager
     (`media.category=Manager`) and get full access, and every client can
     play and record, with or without the option. Some Wayland compositors
     read the same file for clients without the security context. Portals,
     Spawn and compositors that use the security context are not affected.
     Under `wayland.securityContext = "auto"` the app gets the raw socket
     whenever the compositor lacks `wp_security_context_v1`, so on such a
     compositor this risk applies even though the setting looks safe; the
     launcher prints a warning at each start of the app (2.3).
     flatnix withholds the direct PipeWire socket by itself (see Default),
     so this part of the risk applies to PipeWire only when you grant the
     socket back, or when a broad grant (`host`, `host-root`) carries the
     runtime directory along.
  3. Spawn requests that would join the app's namespaces (`EXPOSE_PIDS`
     for zypak, `SHARE_PIDS` for relaunches such as Steam's) are refused.
     The option together with `chromiumSandbox = "zypak"` is a build error.
- **Default.** Off for every app. The netfilter and io_uring rules come
  with the option (GUI and CLI) and cannot be turned off on their own.
  When you turn it on, flatnix withholds the direct PipeWire socket
  automatically: every grant of a PipeWire socket in the runtime
  directory (`xdg-run/pipewire-*` or `/run/user/<uid>/pipewire-*`, such as `pipewire-0` and
  `pipewire-0-manager`) that the Flathub profile, flatnix's nix-overrides
  or another generated layer makes, in any mode. A read-only grant counts
  too, because a read-only bind does not stop `connect()`. This is the
  generated profile layer `nix-userns:pipewire`. The profile's
  `match.dropped`, the manifest (`userNamespacesWithheld`) and a report
  `NOTE` name each withheld socket. The layer comes before your
  `apps.<name>.permissions`, so an explicit
  `--filesystem=xdg-run/pipewire-0` there grants the socket again; the
  `NOTE` then goes away and the identity `CHECK` names the socket. The
  PulseAudio socket is never withheld, and neither are `host` and
  `host-root`. Gecko does not need the PipeWire socket: it plays sound
  through the PulseAudio socket, and screen sharing and the camera go
  through the portals (or `/dev/video*`). Flathub's Firefox, LibreWolf and
  Thunderbird do not grant it; some other Gecko browsers on Flathub do.
  CLI sandboxes have their own `allowUserNamespaces`; their profiles start
  empty, so a PipeWire grant there is your own and is not withheld.
  For an app you opt in, a start on a compositor without
  `wp_security_context_v1` under `wayland.securityContext = "auto"`
  prints, to stderr or the journal: `flatnix-run[<app ID>]: warning:
  allowUserNamespaces: the compositor has no Wayland security context; a
  compromised app can hide or forge its app ID towards compositors that
  identify clients by /.flatpak-info; set wayland.securityContext =
  "require" to refuse`. The app still starts. Under `"off"` there is no
  warning, because that setting already says that no app gets the
  security context. A Spawn sub-sandbox of the app prints nothing: it has
  no user namespaces of its own and cannot `chroot`, and the app's own
  start already warned.
- **Who is affected.** By default, Gecko-based browsers and mail clients
  run without their namespace and `chroot` layers. Their seccomp filter and
  file broker still work, as on Flathub. Apps you opt in carry the risks
  above. An opted-in app that talks to PipeWire directly, instead of
  through the portals or the PulseAudio socket, loses that connection until
  you grant the socket back. Users of GNOME (mutter), Weston and other
  compositors without `wp_security_context_v1` see the Wayland warning
  above at every start of an opted-in app. Many of these compositors do
  not read `/.flatpak-info` at all, so the warning names a possibility, not
  a measured weakness of your compositor. An opted-in app (or CLI tool,
  8.3) that sets up packet filtering in a network namespace of its own,
  such as a nested container runtime with its own firewall, fails at that
  step; nothing turns the netfilter rules off. An opted-in program that
  uses io_uring where the kernel offers it (through liburing or libuv,
  for example) gets `ENOSYS`, the answer of a kernel without io_uring,
  and uses ordinary system calls instead; one that cannot work without
  io_uring, or is configured to require it, fails. Without the option
  io_uring stays available, as in Flatpak.
- **How to decide.** flatnix requires unprivileged user namespaces on the
  host (bubblewrap needs them, and the NixOS module refuses to build
  without them), so any unsandboxed process of your user, including an
  unsandboxed browser, can already reach this kernel surface. The option
  gives it back to one sandboxed app, so that the app's own sandbox can
  isolate its content processes again. The choice is between that inner
  isolation and more kernel surface for the whole app. Turn it on for a
  Gecko browser or mail client when you want the inner isolation, with a
  compositor that supports the security context. Leave it off if you treat
  the flatnix sandbox as your kernel-surface boundary (a hardened kernel, a
  shared machine). A tool that must configure netfilter in a network
  namespace of its own, or that needs io_uring, does not work with the
  option; run it outside flatnix or without that step. Also leave it off
  for Chromium and Electron apps, apps that relaunch through Spawn, and
  any app that does not build its own namespace sandbox. The option
  withholds a direct PipeWire socket grant by itself. Granting it back in
  `apps.<name>.permissions` is your explicit choice, and it gives a
  compromised app unrestricted PipeWire access.
  The report's `CHECK` for the option lists the grants through which the
  app reaches such a service: the `pulseaudio` socket, the `wayland`
  socket unless `wayland.securityContext = "require"`, and filesystem
  grants that are or contain a PipeWire, PulseAudio or Wayland socket at
  its default name. Other paths under `/run` or the runtime directory are
  not listed. A socket the host moved (`PULSE_SERVER`, `PIPEWIRE_REMOTE`,
  a `WAYLAND_DISPLAY` not named `wayland-*`) is not recognised, so check
  grants of such paths yourself.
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

  `"auto"` (the default) protects only where the compositor offers
  `wp_security_context_v1`; elsewhere it binds the raw socket and the
  launcher warns. `wayland.securityContext` is one setting for every app,
  not per app: on a compositor without the protocol, `"require"` stops
  every Wayland app from starting, not only this one. On such a compositor
  keep `"auto"` and accept that the opted-in app can hide or forge its
  identity towards it if the compositor reads `/.flatpak-info`, or leave
  the option off.

  Also remove `host` or `host-root` grants from such an app. They carry
  the runtime directory along and are not withheld; the report's `CHECK`
  lists them. Keep `multiarch` off for an opted-in app that runs no 32-bit
  code (`--disallow=multiarch`, 1.3): with it, the `NETLINK_NETFILTER`
  and x_tables rules are not in the filter.

- **Evidence.** [Firefox-based browsers](../apps.md#firefox-based-browsers)
  has all of the above, with measurements; the PulseAudio socket is in its
  "Cost 2" section. Invariant I4 in
  [architecture.md §1](../architecture.md#1-goal-and-threat-model). Checks:
  `vm-userns` (namespace inodes and seccomp state of every Firefox process,
  the filter variant, the argv difference), `vm-sockets` (PipeWire's
  verdict on a PulseAudio client and whether it may mute a sink and record,
  for a genuine, self-declared manager, hidden and forged identity, with
  `devices=all` and `devices=dri`), `seccomp-behaviour` (probes
  against every filter; in a new user and network namespace the
  `userns` and `nsnomount` variants refuse `NETLINK_NETFILTER` and the
  x_tables options, also with the high bits of the int arguments set,
  while `NETLINK_ROUTE`, bringing up loopback, other socket options and a
  nested `bwrap --unshare-net` still work; they refuse the three io_uring
  calls with `ENOSYS`, multiarch included and also through the i386 ABI,
  so a `NETLINK_NETFILTER` socket requested through an io_uring ring
  fails at `io_uring_setup`; the Flatpak variants are unchanged),
  `seccomp-golden` (the 16 Flatpak filters keep their hashes),
  `eval-allow-userns`. `vm-userns` also runs the netfilter and io_uring
  probes in an opted-in app's sandbox. Unit tests in
  `lib/tests/test_mkprofile.py` (`test_user_namespaces_opt_in`,
  `test_userns_identity_grants`, `UsernsPipewireLayer`). The build error
  and `USERNS_PIPEWIRE_LAYER` are in
  `lib/mkprofile/flatnix_mkprofile/wrap.py`. For the PipeWire layer,
  `vm-userns` runs PipeWire in the test user's session: an opted-in app
  whose Flathub-style profile grants `pipewire-0:ro` and
  `pipewire-0-manager` has neither socket and reaches no PipeWire, while
  the same kind of app without the option, and an opted-in one whose
  `apps.<name>.permissions` grant the socket back read-only, reach it. The
  lib tests `userns-pipewire-withheld`, `userns-pipewire-control`,
  `userns-pipewire-regrant` and `userns-pipewire-report` check the profile,
  manifest and report. PipeWire's own `pipewire.conf` sets
  `access.socket` for `pipewire-0-manager` to `unrestricted`, which is why
  that socket is withheld too. The raw-socket warning:
  `userns_raw_socket_warning_only_for_userns_auto` in
  `launcher/src/run/wayland.rs`, and `vm-wayland` ("allowUserNamespaces on
  a compositor without wp_security_context_v1 (cage): auto warns"), which
  runs the app on headless cage, a compositor without the protocol, and
  checks that the warning appears once with the option and `"auto"`, also
  without `FLATNIX_DEBUG`, and not without the option, with `"off"`, or
  under sway, which has the protocol; with `"require"` the app refuses to
  start. That every flatnix host allows unprivileged
  user namespaces: the `modules/nixos.nix` assertions on
  `security.allowUserNamespaces`, `user.max_user_namespaces` and
  `kernel.unprivileged_userns_clone`, checked by `eval-host-userns`.

## 1.2 Landlock IPC scoping is best effort

- **What.** With `landlock = "auto"` the launcher scopes abstract Unix
  sockets and signals to the sandbox (Landlock ABI 6, Linux 6.12 or
  later). Where the kernel lacks it (an older kernel, Landlock not in
  `lsm=`, a setuid `bwrap`), `auto` goes on without it. Whether it warns
  depends on whether the kernel should have had it (see Default).
- **Why.** Under Flatpak an app with `--share=network` shares every
  abstract socket of the host: the X server's `@/tmp/.X11-unix/X0`, other
  sandboxes' sockets, legacy D-Bus or IBus sockets. Taking X11 away from
  such an app would not keep it off the X server. Landlock closes this
  where the kernel supports it, and `auto` keeps Flatpak's behaviour where
  it does not.
- **Risk.** Without Landlock a network app can reach the host's abstract
  sockets, as under Flatpak. In particular it can reach the X server's
  abstract socket even when the X11 policy took X11 away from it. An X
  server that accepts local clients without a cookie (wlroots' Xwayland)
  then gives it full X11 access. The same holds for a CLI sandbox
  (`security.flatnix.cli.<name>`) with `network`, which has no X11 grant
  at all. With Landlock there are two exceptions:
  an app that is granted a local X11 display and the network gets only the
  signal scope, because libxcb does not fall back to the path socket. And
  two instances of one network app cannot reach each other's abstract
  sockets.
- **Default.** `auto`. On Linux 6.12 or later without working Landlock,
  the launcher warns at each launch and names the cause. Upstream,
  every such kernel has Landlock ABI 6, so something left it out: Landlock is built
  in but not in `lsm=` (the probe returns `EOPNOTSUPP`), the kernel has no
  Landlock syscalls (`ENOSYS`: built without `CONFIG_SECURITY_LANDLOCK`,
  or a seccomp filter of a container or outer sandbox blocks them), or
  the probe failed with another error. On older kernels, where running
  without Landlock is Flatpak's behaviour, the launcher logs a debug line
  only. A setuid `bwrap` always warns. The errors of `require` and of
  `x11 = "deny"` (below) name the same cause. `landlock = "off"` is
  silent. Sub-sandboxes started through Spawn log at debug level, because
  the app's own launch already warned. The launcher also warns at each
  launch when the X11 policy withheld X11, the app has the network,
  `DISPLAY` is local and no scope applies. A CLI sandbox has no X11
  policy; for one with `network` that is not granted X11, the launcher
  gives the same warning at each launch while `DISPLAY` is local and no
  scope applies (`the sandbox shares the host network and Landlock is not
  used (<why>): host abstract sockets, including the X server's, are
  reachable`), except with `landlock = "off"`. A CLI sandbox takes
  `cli.<name>.landlock`, or the global `landlock` when that is `null` (the
  default). Under `x11 = "deny"` an app
  with the network refuses to start without Landlock: `auto` acts as
  `require` (exit 126).

  The report marks every app that shares the network and has
  `landlock = "off"` with a `NOTE` (the same as under Flatpak), and every
  such CLI sandbox on the host's network namespace with a `CHECK`. A
  conditional grant
  (`--share-if=network:<condition>`) counts when its condition can hold
  at a launch. For an app whose X11 the policy
  withheld, that `NOTE` names the X server's abstract socket. An app
  without the network gets neither: it has its own network namespace,
  so the host's abstract sockets are out of its reach with or without
  Landlock.

  The NixOS module also looks at the configured kernel
  (`boot.kernelPackages`) and its kernel command line, as long as some
  app or CLI sandbox uses Landlock (`landlock` is not `"off"` everywhere,
  counting the Home Manager users that load the flatnix module; an
  enabled `cli.<name>` entry counts with its own `landlock`, or the
  global value when that is `null`) and the
  system boots a kernel of its own (not `boot.isContainer`, which runs
  the host's kernel, and not `boot.kernel.enable = false`). An
  `apps.<name>.landlock` entry counts even when no installed package
  matches it, because app-ID keys are only resolved when the wrappers
  are built.
  - Evaluation warns when the configured kernel is 6.12 or later and the
    effective `lsm=` leaves out `landlock`. The effective `lsm=` is the
    last one in `boot.kernelParams`, because the kernel keeps the last
    value. NixOS renders `security.lsm` into one `lsm=` that comes after
    the ones you add without `lib.mkAfter`, so such an `lsm=` of your
    own is overridden while `security.lsm` is set; one added with
    `lib.mkAfter` comes last and wins. The warning names the `lsm=` it
    read. The fix is `landlock` in `security.lsm`, or in your own `lsm=`
    when it comes last. Quotes around the list (`lsm="yama,landlock"`)
    are removed, as the kernel does. With no `lsm=` at all (`security.lsm = [ ]`),
    the kernel's built-in list decides, which the module cannot see, so
    there is no warning.
  - A configured kernel older than 6.12 gets no warning, because pinning
    an LTS kernel is a normal choice and the only way to silence a
    warning would be the weaker `landlock = "off"`. The report starts
    with a `CHECK` line instead
    (`CHECK: configured kernel <version> is older than 6.12: ...`).

  Standalone Home Manager cannot see the kernel. There the launcher's
  warning at each launch is the signal on a 6.12 or later kernel; on an
  older kernel only `FLATNIX_DEBUG=1` shows that Landlock is not in use,
  and the report's per-app `NOTE` lines for `landlock = "off"` remain.
- **Who is affected.** Hosts with kernels older than 6.12 or without
  Landlock enabled; about 2,600 Flathub apps share the network. On a 6.12 or
  later host without Landlock, every launch warns until Landlock is
  enabled or `landlock = "off"` is set. Apps that rely on
  abstract sockets of the host or of their own other instances need
  `apps.<name>.landlock = "off"`. CLI sandboxes with `network` warn on
  hosts without Landlock while `DISPLAY` is local, typically a terminal
  in a graphical session; a tool that needs a host abstract socket needs
  `cli.<name>.landlock = "off"`.
- **How to decide.** If your kernel has Landlock ABI 6, keep `auto`, or set
  `require` to refuse launches without it. On an older kernel, `auto` gives
  Flatpak's behaviour. `require` refuses to start any app (exit 126) on a
  kernel without Landlock ABI 6, such as an older or rescue kernel or a
  boot with Landlock left out of `lsm=`, and with a setuid `bwrap`. A
  NixOS host keeps running its old kernel after `nixos-rebuild switch`
  until the reboot, and you may boot an older generation, so this applies
  to a new 6.12 kernel too until it runs. If you left Landlock out of
  `lsm=` on purpose, set `landlock = "off"` to silence the warnings; that
  accepts the risk above. Otherwise set `apps.<name>.landlock = "off"`
  only for an app that needs the abstract sockets of the host or of its
  own other instances. If it shares the network, the report then lists it
  with a `NOTE`. A CLI sandbox with `network`, such as a coding agent
  that runs commands from what it reads, is where a reachable X server
  matters most: on a host whose kernel has Landlock, set
  `cli.<name>.landlock = "require"` for it, so that it never runs without
  the scope, also not on an older or rescue kernel. The per-entry value
  leaves GUI apps and other entries as they are, in both directions.
- **How to verify.** `cat /sys/kernel/security/lsm` shows whether the
  running kernel has Landlock enabled (`landlock` in the list), and
  `uname -r` its version. `FLATNIX_DEBUG=1 <app>` prints
  `landlock: ABI N, scoped abstract-unix-socket,signal (...)` on stderr
  when Landlock is in use, and `landlock: not used (<reason>)` when it is
  not. The dry run
  (`flatnix-run --profile <profile> --print-bwrap-args=json -- true`)
  shows the plan as `"landlock": {"abi": N, "scoped": [...]}`, or `null`
  without it. `system.build.flatnixReport` lists the lines above.
- **Recommended.** Linux 6.12 or later with Landlock enabled (on NixOS the
  default `security.lsm` includes it) and `landlock = "auto"`. Use
  `"require"` on hosts where you want a guarantee, and
  `cli.<name>.landlock = "require"` for CLI sandboxes with `network`:

  ```nix
  security.flatnix.cli.my-agent = {
    package = pkgs.my-agent;
    network = true;
    landlock = "require";
  };
  ```
- **Evidence.** [Landlock IPC scoping](../flatpak-comparison.md#landlock-ipc-scoping)
  in the Flatpak comparison;
  [architecture.md §6.9](../architecture.md#69-x11);
  [wayland-only.md §3](../wayland-only.md). Checks: `vm-landlock` (abstract
  sockets refused, signals refused, X11 and network get only the signal
  scope, a second instance; no app warns), `vm-landlock-unavailable` (a
  6.12 or later kernel booted with `lsm=` without `landlock`: each launch
  warns and names `lsm=`, `landlock = "off"` does not, and the errors of
  `require` and `x11 = "deny"` name it); `eval-landlock-kernel` (the
  evaluation warning for a 6.12 or later kernel whose last `lsm=` lacks
  `landlock`, none for a user `lsm=` that the module's own `lsm=`
  follows, none without any `lsm=`, none with `landlock = "off"`, one for
  a global `"off"` with a `cli.<name>.landlock = "require"` entry, none
  when every CLI sandbox has `"off"`, and the
  report flag instead of a warning for `linuxPackages_6_6`); the unit
  tests `missing_cause_by_release_and_errno` and
  `unused_notice_and_refusal_cause` in `launcher/src/run/landlock.rs`;
  the report lines in `lib/tests/test_mkprofile.py` (`test_report_lines`,
  `test_landlock_off_network_report`, `test_landlock_kernel_report`).
  CLI sandboxes: the unit test `cli_networked_without_landlock_warns`
  (`launcher/src/run/landlock.rs`: the warning with the network, no scope
  and a local `DISPLAY`; none without the network, with a remote display,
  with X11 granted or with `off`); `vm-landlock` and
  `vm-landlock-unavailable` with networked cli entries (with Landlock the
  X server's abstract socket gives `EPERM` and nothing warns; without it
  the entry reaches it and warns once per launch, `off` does not, and
  `require` refuses to start); `eval-cli` (`cli.<name>.landlock` reaches
  the profile, `null` is the global value, the report's `CHECK`);
  `test_landlock_per_entry` in `lib/tests/test_mkprofile.py`.

## 1.3 Seccomp: the multiarch filter and i386

- **What.** flatnix passes Flatpak's seccomp filters, byte-identical on
  x86_64 and aarch64. Flatpak's `multiarch` filter (for 32-bit code) does not filter
  socket families: `AF_ALG`, `AF_VSOCK`, `AF_PACKET` and others reach the
  kernel. The filter also allows `modify_ldt`, which every other filter
  answers with `EPERM` (`seccomp/tests/run.sh` checks both cases). Four
  layers of an app's profile can turn the filter on:
  - the matched Flathub entry (about 50 entries declare `multiarch`, mostly game
    launchers, Wine front-ends and emulators);
  - `lib/data/nix-overrides.json`;
  - a multi-arch FHS root, so in FHS mode the package's metadata decides
    it;
  - your own `apps.<name>.permissions`.

  A Flathub entry's grant was written for the Flathub build of the app.
  The nixpkgs package that receives it is a different binary and may be
  64-bit only. Filters for i386 hosts are not pre-generated.
- **Why.** 32-bit programs need the `multiarch` filter to run, as on
  Flathub. Without it, seccomp kills a process at its first 32-bit system
  call.
- **Risk.** With the filter on, no socket family is filtered, for 64-bit
  and 32-bit calls alike, and the 32-bit syscall ABI is allowed for any
  process in the sandbox, a 64-bit-only one included. Socket families that
  the default filter blocks reach the kernel, as for a Flathub app with
  `multiarch`. A family filter cannot be added back while the 32-bit ABI
  is allowed: a 32-bit `socket()` can go through `socketcall`, whose
  arguments seccomp cannot inspect. A process can also call `modify_ldt`
  and edit its own local descriptor table, a kernel interface that every
  other Flatpak filter blocks. For a package that runs no 32-bit code, the
  grant only adds kernel attack surface. The other way round, a 32-bit
  program that runs without the filter crashes. Together with
  `allowUserNamespaces` (1.1, 8.3), `multiarch` also drops the
  flatnix-only `NETLINK_NETFILTER` and x_tables rules for the app's own
  network namespace; the io_uring rules stay.
- **Default.** The filter is on when a layer above grants it and no later
  layer removes it. Whenever it is on, the report has one line for the
  app that names the layers that granted it, for example `granted by:
  flathub:org.libretro.RetroArch` or `granted by:
  flathub:com.valvesoftware.Steam, nix-fhs:multiarch`. It is a `NOTE` when
  only Flathub or your configuration granted it, and a `CHECK` when
  flatnix's own data did (a `nix-` layer). The manifest
  records the same list as the group's `multiarch.from`.

  When no layer grants the filter outright, the build looks for
  dynamically linked 32-bit programs in what the app runs: its programs,
  the programs their wrappers start, and every ELF file of those programs'
  own packages, within the same file and depth bounds as the other
  program scans. It counts 32-bit ELF programs (`ET_EXEC` or `ET_DYN`)
  for the 32-bit companion of the profile's architecture (i386 on x86_64,
  32-bit Arm on aarch64) whose program interpreter is a loader in the Nix
  store, as in nixpkgs' i686 and armv7l builds. These do not count:
  - statically linked 32-bit images, such as boot ROMs and boot loader
    images, and relocatable objects, such as boot loader modules, because
    the app does not run them as programs;
  - programs whose interpreter is outside the store, such as
    `/lib/ld-linux.so.2` in a prebuilt program for another distribution.
    A sandbox outside FHS mode has no `/lib`, so `execve()` fails with
    `ENOENT` before the program makes a system call. The multiarch filter
    would not make it run.

  For each one found, up to eight, the report says `CHECK: <path> is a
  32-bit program; without multiarch seccomp kills it (Bad system call)`,
  and the manifest lists them in `compatPrograms`. When the filter is
  granted only under conditions (`--allow-if=multiarch:<condition>`), it
  is off wherever a condition is false at run time. The build then
  searches too, the `CHECK` says `multiarch is granted only if
  <conditions>`, and the manifest lists the conditions as
  `compatPrograms.onlyIf`. The search never grants the filter and never
  removes it. Packages with a multi-arch FHS root are not searched,
  because the root turns the filter on (`nix-fhs:multiarch`). A
  single-arch FHS root is searched: it has no 32-bit loader in `/lib`, but
  a program whose loader is in the store starts there and is killed
  without the filter.
- **Who is affected.**
  - Sandboxed nixpkgs packages matched to a Flathub entry with `multiarch`,
    for example Steam, Lutris, Bottles, Heroic, RetroArch, PeaZip, Adobe
    Reader, Android Studio, Bitwig Studio, Unity Hub, Wine and itch.
    Several game launchers are in the built-in excludes and are sandboxed
    only when you add them with `extraPackagesToWrap`.
  - FHS packages with 32-bit libraries. In nixpkgs these are `steam`,
    `steam-run` when you sandbox it with `extraPackagesToWrap`, `lutris`,
    `bottles`, `immersed` and `am2rlauncher`.
  - Packages that ship 32-bit programs and get no multiarch grant. The
    report names them.
  - i386-only systems are not supported.
- **How to decide.** Ask whether the package runs 32-bit programs. Steam's
  client, Wine prefixes with 32-bit Windows programs and emulators with
  32-bit cores do. A 64-bit-only nixpkgs build of an archiver, a PDF
  reader or an IDE does not, even if its Flathub entry declares
  `multiarch`. Launchers such as itch, Lutris and the Wine front-ends
  download 32-bit code at run time, so the package's files alone do not
  answer the question for them, and the build gives no hint when it finds
  no 32-bit program. If nothing 32-bit runs, remove the multiarch grant
  with `--disallow=multiarch`. Trying this is safe, because a wrong guess
  fails loudly: the 32-bit program dies with `Bad system call` (`SIGSYS`,
  exit status 159), and you add the grant back. In FHS mode the root's
  32-bit `ldconfig` then fails harmlessly and the 64-bit one builds the
  library cache (`mkFhsInit` in `lib/wrapPackage.nix`), so 64-bit programs
  keep working. For a package that the report flags with `CHECK: <path>
  is a 32-bit program`, add `--allow=multiarch` only if that program must
  run, because the grant also turns off socket-family filtering and
  allows `modify_ldt`.
- **Recommended.** `apps.<name>.permissions = [ "--disallow=multiarch" ]`
  for every package that runs no 32-bit code, FHS or not. The line
  then disappears. `apps.<name>.permissions = [ "--allow=multiarch" ]`
  only for a flagged package whose 32-bit programs you use.
- **Evidence.** [buildFHSEnv packages](../apps.md#buildfhsenv-packages);
  [32-bit programs outside FHS mode](../apps.md#32-bit-programs-outside-fhs-mode);
  [Platforms and NixOS releases](../compatibility.md#platforms-and-nixos-releases);
  [`seccomp/README.md`](../../seccomp/README.md);
  [architecture.md §5.10](../architecture.md#510-fhs-mode-buildfhsenv-packages).
  Checks: `seccomp-filters`; `seccomp-flatpak-parity` (on x86_64 and
  aarch64, the 16 filters, `multiarch` ones included, are byte-identical
  to the ones nixpkgs' `flatpak run` builds with the same libseccomp;
  [what it compares](../../seccomp/README.md#comparison-with-flatpak));
  `seccomp-behaviour` (`modify_ldt` returns
  `EPERM` without `multiarch` and follows the baseline with it);
  `vm-fhs-env`, which runs a 32-bit program and, with
  `--disallow=multiarch`, sees it exit with status 159 while the 64-bit
  `ldconfig` still builds the cache; the lib checks `multiarch-report` (a
  package matched to a Flathub entry with `multiarch` gets the `NOTE`
  with `flathub:<id>`, `--disallow=multiarch` removes it, single-arch
  packages get none), `compat32-report` (the `CHECK` names a dynamically
  linked 32-bit program, names the condition of `--allow-if=multiarch`,
  and does not appear with `--allow=multiarch`, for a Flathub app that
  declares multiarch, for a static 32-bit image, for a program whose
  loader is `/lib/ld-linux.so.2` or for a single-arch FHS root without
  32-bit programs, and the profile is unchanged) and `fhs-report`; the
  `MultiarchGrants` and `CompatPrograms` unit tests in
  `lib/tests/test_mkprofile.py`.

## 1.4 Host requirement: unprivileged user namespaces

- **What.** flatnix runs `bwrap` from the Nix store as your user, without
  setuid. bwrap then needs unprivileged user namespaces to build the
  sandbox. NixOS allows them by default. Ubuntu 23.10 and later restrict
  them with AppArmor (`kernel.apparmor_restrict_unprivileged_userns = 1`):
  only a program whose AppArmor profile allows `userns` gets a usable user
  namespace. The store `bwrap` has no such profile, so with standalone
  Home Manager on Ubuntu no flatnix app starts. There are two ways to
  allow it:
  1. Turn the restriction off for the whole system with
     `sysctl kernel.apparmor_restrict_unprivileged_userns=0`, and make it
     permanent in `/etc/sysctl.d/`.
  2. Give the store `bwrap` an AppArmor profile that allows `userns`. Its
     store path changes with most nixpkgs updates, so the profile either
     names the current path and must be updated after such an update, or
     matches a glob such as `/nix/store/*/bin/bwrap`.
- **Why.** A setuid bwrap needs no user namespaces, but the modules do
  not use one: they accept only a `tools.bwrap` that is a plain store
  path, and the Nix store holds no setuid files. With a setuid bwrap the
  launcher cannot pass `--disable-userns` (invariant I4), so only the
  seccomp filter blocks nested user namespaces. A setuid binary is also
  attack surface for every local user.
- **Risk.** Option 1 gives every program on the machine, sandboxed or
  not, unprivileged user namespaces again. That is the kernel attack
  surface Ubuntu's restriction removes, and the state NixOS and most
  other distributions ship with. Option 2 keeps the restriction for
  everything else. A glob over `/nix/store` matches any program named
  `bwrap` that a local user adds to the store, so on a machine with
  several users it is close to option 1. With either option, flatnix
  still blocks user namespaces inside the sandbox (`--disable-userns` and
  the seccomp filter).
- **Default.** flatnix changes no host setting. On NixOS nothing is
  needed.
- **Who is affected.** Standalone Home Manager on Ubuntu 23.10 and later.
  Other systems can turn unprivileged user namespaces off in other ways,
  for example with `user.max_user_namespaces = 0`. An AppArmor profile does
  not help there: that setting must be raised above 0.
- **How to decide.** On a single-user desktop, option 1 is simple and
  matches NixOS. If other people use the machine, or you want to keep
  Ubuntu's restriction for other programs, use option 2 with the exact
  store path.
- **Recommended.** Option 2 with the exact path of the store `bwrap`.
  `jq -r .tools.bwrap` on the profile that a wrapped program's script
  names prints it. For example, in `/etc/apparmor.d/flatnix-bwrap`:

  ```
  abi <abi/4.0>,
  include <tunables/global>

  profile flatnix-bwrap /nix/store/<hash>-bubblewrap-<version>/bin/bwrap flags=(unconfined) {
    userns,
  }
  ```

  Load it with `sudo apparmor_parser -r /etc/apparmor.d/flatnix-bwrap`,
  and update the path after a Home Manager switch that changes it.
- **Evidence.** Invariant I4 in
  [architecture.md §1](../architecture.md#1-goal-and-threat-model); the
  `tools.bwrap` check (`toolErrors` in `modules/common-options.nix`, used
  by `modules/wrap.nix`); `bwrap_unprivileged` in `launcher/src/run/mod.rs`, which detects a
  setuid bwrap;
  [`CONTRIBUTING.md`](../../CONTRIBUTING.md) (the same sysctl for the
  seccomp unit tests). Not tested: no CI job runs on Ubuntu or with the
  restriction on.

## 1.5 io_uring: `hardening.ioUring`

- **What.** io_uring is a Linux interface for asynchronous I/O. A program
  sets up a ring with `io_uring_setup`, then submits operations through
  it (read, write, open a file, create or connect a socket, and more).
  Flatpak's seccomp filter does not restrict io_uring, and with the
  default `hardening.ioUring = "allow"` neither does flatnix, except in
  the seccomp variants that `allowUserNamespaces` selects for apps and
  CLI sandboxes, which always refuse it
  ([1.1](#11-appsnameallowusernamespaces)). With
  `"deny"`, the launcher stacks a second, flatnix-only filter on top of
  Flatpak's: `io_uring_setup`, `io_uring_enter` and `io_uring_register`
  return `ENOSYS`, as on a kernel built without io_uring. Flatpak's filter
  stays byte-identical, and the second filter changes nothing else. It
  also covers the 32-bit syscall ABI that the `multiarch` filter allows
  ([1.3](#13-seccomp-the-multiarch-filter-and-i386)). Per app:
  `apps.<name>.ioUring`; per CLI sandbox: `cli.<name>.ioUring`. Spawn
  sub-sandboxes get the setting of the app that starts them.
- **Why.** seccomp sees system calls and their arguments, not the
  operations a program submits through an io_uring ring, so the argument
  rules of Flatpak's filter do not apply to those operations. Landlock, the mount namespace and the
  network namespace still do: io_uring cannot open a file the sandbox
  does not see. io_uring is also a large and complex part of the kernel,
  which is attack surface in its own right. Container runtimes (Docker,
  containerd, Podman), Android and ChromeOS block it by default. It stays
  allowed by default here because Flatpak allows it, and because some
  programs need it.
- **Risk.** With `allow`, the argument rules of the seccomp filter do not
  apply to operations an app submits through io_uring, and the app can
  reach the io_uring code of the kernel. With `deny`, programs that use io_uring
  must fall back to other I/O. Most do: libraries treat `ENOSYS` as a
  kernel without io_uring. Programs that need io_uring and have no
  fallback fail, for example QEMU with `aio=io_uring`, and some databases
  and storage tools built on io_uring-only runtimes.
- **Default.** `allow`. Every sandbox gets Flatpak's filter alone,
  through `bwrap --seccomp`. With `deny`, bwrap gets both filters
  through `--add-seccomp-fd` (it refuses `--seccomp` together with
  `--add-seccomp-fd`), and the report marks each sandbox with
  `NOTE: io_uring denied`.
- **Who is affected.** With `allow`, every sandbox: the gap does not
  depend on the app's permissions. With `deny`, apps and tools that need
  io_uring. GUI apps rarely do: GLib, Mesa, Wine and Steam are not known
  to need it, libuv (Node.js, Electron) is built to fall back when
  io_uring is unavailable, and Chromium's renderer sandbox already blocks
  it. CLI tools are more likely to: virtual
  machines, databases, storage and benchmark tools. Such a program fails
  with an error that names `io_uring_setup` or `ENOSYS`, or "function not
  implemented".
- **How to decide.** Ask whether any of your sandboxed programs needs
  io_uring. If none does, deny it. If one does, deny it globally and
  allow it for that app or tool only.
- **Recommended.** `security.flatnix.hardening.ioUring = "deny"`, with
  `apps.<name>.ioUring = "allow"` or `cli.<name>.ioUring = "allow"` for a
  program that fails without it. Alternatively, turn io_uring off for the
  whole machine with `boot.kernel.sysctl."kernel.io_uring_disabled" = 2`
  (Linux 6.6 and later). That covers unsandboxed programs as well, and
  `io_uring_setup` then returns `EPERM`.
- **Evidence.** [`seccomp/README.md`](../../seccomp/README.md) (the stacked
  filter); `launcher/src/run/mod.rs` (`SeccompFilters`). Checks:
  `seccomp-behaviour` (every one of the 48 filters, alone and with the
  stacked filter: io_uring returns `ENOSYS`, every other probe, the
  socket families included, gives what the filter alone gives; the i386
  ABI of the `multiarch` filters as well), `seccomp-golden` (Flatpak's 16
  filters unchanged), `seccomp/tests/cli-and-nix.sh` (generator options);
  the launcher's `io_uring_deny_stacks_the_seccomp_filters` (bwrap argv of
  apps and CLI sandboxes), `sub_sandboxes_inherit_io_uring_deny` (bwrap
  argv of a Spawn sub-sandbox), `missing_stacked_filter_fails_closed` (a
  filters directory without the stacked filter refuses a `deny` launch),
  `check_profile_needs_the_stacked_filter_for_io_uring_deny` and
  `io_uring_option_round_trip`; the lib checks
  `io-uring-*` and `cli`; `eval-option-plumbing`; `vm-basic` (an app's dry
  run, and a CLI sandbox that starts under both filters and probes them).
  Not tested: which packaged apps need io_uring; no survey was made.
