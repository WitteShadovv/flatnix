# Security trade-offs

This page lists every point where flatnix accepts a risk, departs from
Flatpak in either direction, or leaves a choice to you. Each entry has
these fields:

- **What**: the behaviour, and the option that controls it.
- **Why**: the reason for the default, where there is one beyond the
  behaviour itself.
- **Risk**: what can go wrong, and for whom.
- **Default**: what you get without configuring anything.
- **Who is affected**: which setups and apps, and how to find them.
- **How to decide**: the question to ask.
- **Recommended**: the configuration to use.
- **Evidence**: the tests, code and design documents behind the entry,
  and what is not tested.

The details live in the guides and design documents, and each entry links
to them. If an entry disagrees with the code or with the feature's own
documentation, the code wins. Please report the mismatch.

Counts of Flathub apps come from the vendored database snapshot (4199
apps; `db/flathub-permissions.meta.json` records when it was generated).
They change with every refresh.

The threat model behind all of this is in
[flatnix and Flatpak](flatpak-comparison.md#threat-model) and in
[architecture.md §1](architecture.md#1-goal-and-threat-model). The app and
everything its package ships are untrusted. The launcher, `bwrap`,
xdg-dbus-proxy, the portals, your Nix configuration and every other process
running as your user are trusted.

## Contents

- [At a glance](#at-a-glance)
- [1. Kernel surface](#1-kernel-surface)
  - [1.1 `apps.<name>.allowUserNamespaces`](#11-appsnameallowusernamespaces)
  - [1.2 Landlock IPC scoping is best effort](#12-landlock-ipc-scoping-is-best-effort)
  - [1.3 Seccomp: the multiarch filter and i386](#13-seccomp-the-multiarch-filter-and-i386)
  - [1.4 Host requirement: unprivileged user namespaces](#14-host-requirement-unprivileged-user-namespaces)
  - [1.5 io_uring: `hardening.ioUring`](#15-io_uring-hardeningiouring)
- [2. Display](#2-display)
  - [2.1 X11 policy: Wayland preferred, X11 only on positive evidence](#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)
  - [2.2 X11 over TCP](#22-x11-over-tcp)
  - [2.3 Wayland security context falls back to the raw socket](#23-wayland-security-context-falls-back-to-the-raw-socket)
- [3. Portals and process creation](#3-portals-and-process-creation)
  - [3.1 DynamicLauncher is opt-in](#31-dynamiclauncher-is-opt-in)
  - [3.2 Spawn: on by default, and what happens next to Flatpak](#32-spawn-on-by-default-and-what-happens-next-to-flatpak)
  - [3.3 Spawn access: `none` by default, `all` for relaunches (Steam)](#33-spawn-access-none-by-default-all-for-relaunches-steam)
  - [3.4 Chromium and Electron: `chromiumSandbox`](#34-chromium-and-electron-chromiumsandbox)
  - [3.5 The `flatpak` shim](#35-the-flatpak-shim)
- [4. Identity, permissions and data](#4-identity-permissions-and-data)
  - [4.1 The Flathub database trust model](#41-the-flathub-database-trust-model)
  - [4.2 Flathub's broad grants and `warnBroadGrants`](#42-flathubs-broad-grants-and-warnbroadgrants)
  - [4.3 Host-escape grants are not taken from Flathub](#43-host-escape-grants-are-not-taken-from-flathub)
  - [4.4 App IDs that only the package chose](#44-app-ids-that-only-the-package-chose)
  - [4.5 Sharing `~/.var/app/<id>` with a real Flatpak of the same ID](#45-sharing-varappid-with-a-real-flatpak-of-the-same-id)
  - [4.6 Flatpak override files: restrictions only, fail closed](#46-flatpak-override-files-restrictions-only-fail-closed)
  - [4.7 `runtimeOverrides` (experimental)](#47-runtimeoverrides-experimental)
  - [4.8 Permission changes on update: shown, not prompted](#48-permission-changes-on-update-shown-not-prompted)
  - [4.9 Grants of names that share a desktop shell's connection are narrowed](#49-grants-of-names-that-share-a-desktop-shells-connection-are-narrowed)
  - [4.10 Apps that Flathub rebased: the package's ID wins](#410-apps-that-flathub-rebased-the-packages-id-wins)
  - [4.11 A Flathub ID the package ships: what corroborates it](#411-a-flathub-id-the-package-ships-what-corroborates-it)
- [5. What stays unsandboxed](#5-what-stays-unsandboxed)
  - [5.1 Desktop components, detected by package-controlled signals](#51-desktop-components-detected-by-package-controlled-signals)
  - [5.2 System components](#52-system-components)
  - [5.3 Launcher entries and `userLaunchers`](#53-launcher-entries-and-userlaunchers)
  - [5.4 Built-in excludes and `defaultPolicy`](#54-built-in-excludes-and-defaultpolicy)
  - [5.5 Imperative installs and raw store paths bypass flatnix](#55-imperative-installs-and-raw-store-paths-bypass-flatnix)
  - [5.6 Package attributes that skip wrapping](#56-package-attributes-that-skip-wrapping)
- [6. Host exposure](#6-host-exposure)
  - [6.1 Host theming](#61-host-theming)
  - [6.2 `filesystems=host` and `host-root`](#62-filesystemshost-and-host-root)
  - [6.3 Grants you add: writable home and runtime-directory grants](#63-grants-you-add-writable-home-and-runtime-directory-grants)
  - [6.4 The document portal asks the installed Flatpak](#64-the-document-portal-asks-the-installed-flatpak)
- [7. FHS mode and Steam](#7-fhs-mode-and-steam)
  - [7.1 FHS packages: their own sandbox options are not applied](#71-fhs-packages-their-own-sandbox-options-are-not-applied)
  - [7.2 Steam](#72-steam)
  - [7.3 Apps already sandboxed by another bubblewrap wrapper](#73-apps-already-sandboxed-by-another-bubblewrap-wrapper)
- [8. CLI sandboxes](#8-cli-sandboxes)
  - [8.1 The project is writable: `protectHostExecuted`](#81-the-project-is-writable-protecthostexecuted)
  - [8.2 `allowNixDaemon`](#82-allownixdaemon)
  - [8.3 Other cli grants](#83-other-cli-grants)
  - [8.4 An unsandboxed copy earlier on `PATH`](#84-an-unsandboxed-copy-earlier-on-path)
- [9. Smaller trade-offs](#9-smaller-trade-offs)

## At a glance

Options are under `security.flatnix`.

| Trade-off | Default | Change it with | Entry |
|---|---|---|---|
| user namespaces and `chroot` for an app | off | `apps.<name>.allowUserNamespaces` | [1.1](#11-appsnameallowusernamespaces) |
| Landlock IPC scoping | `auto` (used when the kernel has it) | `landlock`, `apps.<name>.landlock`, `cli.<name>.landlock` | [1.2](#12-landlock-ipc-scoping-is-best-effort) |
| unprivileged user namespaces on the host | required; flatnix changes no host setting | a host sysctl or an AppArmor profile (Ubuntu) | [1.4](#14-host-requirement-unprivileged-user-namespaces) |
| io_uring in the sandbox | `allow` (as Flatpak) | `hardening.ioUring`, `apps.<name>.ioUring`, `cli.<name>.ioUring` | [1.5](#15-io_uring-hardeningiouring) |
| X11 next to Wayland | `wayland-preferred` | `x11`, `apps.<name>.x11` | [2.1](#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence) |
| Wayland security context | `auto` (raw socket without it) | `wayland.securityContext` | [2.3](#23-wayland-security-context-falls-back-to-the-raw-socket) |
| DynamicLauncher portal | off per app | `apps.<name>.dynamicLauncher` | [3.1](#31-dynamiclauncher-is-opt-in) |
| Spawn for flatnix apps | on (flatnix's own portal); off next to `services.flatpak.enable` | `spawn.enable`, `spawn.interceptFlatpakPortal` | [3.2](#32-spawn-on-by-default-and-what-happens-next-to-flatpak) |
| Spawn access per app | `none` (zypak apps: `sandbox`) | `spawn.defaultAccess`, `apps.<name>.spawn` | [3.3](#33-spawn-access-none-by-default-all-for-relaunches-steam) |
| Chromium's own sandbox | `zypak` with Spawn; without Spawn, browsers unwrapped and Electron `disabled` | `chromiumSandbox.{browsers,electron}`, `apps.<name>.chromiumSandbox` | [3.4](#34-chromium-and-electron-chromiumsandbox) |
| the `flatpak` shim | on; off next to `services.flatpak.enable` | `flatpakShim.enable` | [3.5](#35-the-flatpak-shim) |
| broad Flathub grants | applied as in Flatpak | `apps.<name>.permissions`, `warnBroadGrants`, `broadGrantsCheck`, `apps.<name>.acknowledgedBroadGrants` | [4.2](#42-flathubs-broad-grants-and-warnbroadgrants) |
| host-escape grants from Flathub | dropped | `apps.<name>.permissions` | [4.3](#43-host-escape-grants-are-not-taken-from-flathub) |
| grants of names on a desktop shell's connection | narrowed to the service's objects | grant the shell's own name | [4.9](#49-grants-of-names-that-share-a-desktop-shells-connection-are-narrowed) |
| runtime override files | off | `runtimeOverrides` | [4.7](#47-runtimeoverrides-experimental) |
| permission changes on update | shown on activation, no baseline | `permissionChanges.{onActivation,baseline,baselineCheck}` | [4.8](#48-permission-changes-on-update-shown-not-prompted) |
| database age warning | older than 90 days | `databaseMaxAgeDays` | [4.8](#48-permission-changes-on-update-shown-not-prompted) |
| app ID of an app that Flathub rebased | the ID the package ships | `apps.<name>.appId` | [4.10](#410-apps-that-flathub-rebased-the-packages-id-wins) |
| a Flathub ID the package ships | adopted when a program name or `meta.homepage` agrees | `apps.<name>.appId` | [4.11](#411-a-flathub-id-the-package-ships-what-corroborates-it) |
| desktop components | unsandboxed | `desktopComponents`, `extraPackagesToWrap` | [5.1](#51-desktop-components-detected-by-package-controlled-signals) |
| unknown apps | strict profile | `defaultPolicy` | [5.4](#54-built-in-excludes-and-defaultpolicy) |
| built-in excludes | applied | `useBuiltinExcludes`, `extraPackagesToWrap` | [5.4](#54-built-in-excludes-and-defaultpolicy) |
| packages that opt out (`passthru.flatnixSkip`) | honoured, with a warning | `exclude` (acknowledge), `extraPackagesToWrap` (sandbox) | [5.6](#56-package-attributes-that-skip-wrapping) |
| packages with the shape of a flatnix wrapper that this configuration did not make | passed through, with a `CHECK` | `exclude` (acknowledge), `extraPackagesToWrap` (wrap) | [5.6](#56-package-attributes-that-skip-wrapping) |
| host theming | on | `hostTheming`, `apps.<name>.hostTheming` | [6.1](#61-host-theming) |
| FHS mode | on | `exclude` per package (`fhs.enable = false` unsandboxes every FHS package) | [7.1](#71-fhs-packages-their-own-sandbox-options-are-not-applied) |
| apps that start their own bubblewrap (nixpak and similar) | wrapped, report `CHECK` (the app fails to start) | install the plain package, or `apps.<name>.enable = false` (other sandbox only) | [7.3](#73-apps-already-sandboxed-by-another-bubblewrap-wrapper) |
| CLI sandbox: protected project paths | `.git/config`, `.git/config.worktree`, `.git/hooks`, `.envrc`, `.direnv` | `cli.<name>.protectHostExecuted`, `projectReadOnly` | [8.1](#81-the-project-is-writable-protecthostexecuted) |
| CLI sandbox: Nix daemon | off; untrusted client when on | `cli.<name>.allowNixDaemon`, `cli.<name>.nixDaemonTrust` | [8.2](#82-allownixdaemon) |

## 1. Kernel surface

### 1.1 `apps.<name>.allowUserNamespaces`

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

- **Evidence.** [Firefox-based browsers](apps.md#firefox-based-browsers)
  has all of the above, with measurements; the PulseAudio socket is in its
  "Cost 2" section. Invariant I4 in
  [architecture.md §1](architecture.md#1-goal-and-threat-model). Checks:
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

### 1.2 Landlock IPC scoping is best effort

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

  The report marks every app and every CLI sandbox that shares the
  network and has `landlock = "off"` with a `CHECK`. A conditional grant
  (`--share-if=network:<condition>`) counts when its condition can hold
  at a launch. For an app whose X11 the policy
  withheld, that `CHECK` names the X server's abstract socket. An app
  without the network gets no `CHECK`: it has its own network namespace,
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
  and the report's per-app `CHECK` lines for `landlock = "off"` remain.
- **Who is affected.** Hosts with kernels older than 6.12 or without
  Landlock enabled; 2593 Flathub apps share the network. On a 6.12 or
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
  with a `CHECK`. A CLI sandbox with `network`, such as a coding agent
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
  without it. `system.build.flatnixReport` lists the `CHECK` lines above.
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
- **Evidence.** [Landlock IPC scoping](flatpak-comparison.md#landlock-ipc-scoping)
  in the Flatpak comparison;
  [architecture.md §6.9](architecture.md#69-x11);
  [wayland-only.md §3](wayland-only.md). Checks: `vm-landlock` (abstract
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

### 1.3 Seccomp: the multiarch filter and i386

- **What.** flatnix passes Flatpak's seccomp filters, byte-identical on
  x86_64. Flatpak's `multiarch` filter (for 32-bit code) does not filter
  socket families: `AF_ALG`, `AF_VSOCK`, `AF_PACKET` and others reach the
  kernel. The filter also allows `modify_ldt`, which every other filter
  answers with `EPERM` (`seccomp/tests/run.sh` checks both cases). Four
  layers of an app's profile can turn the filter on:
  - the matched Flathub entry (50 entries declare `multiarch`, mostly game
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
  layer removes it. Whenever it is on, the report says `CHECK` once for the
  app and names the layers that granted it, for example `granted by:
  flathub:org.libretro.RetroArch` or `granted by:
  flathub:com.valvesoftware.Steam, nix-fhs:multiarch`. The manifest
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
  for every package that runs no 32-bit code, FHS or not. The `CHECK`
  then disappears. `apps.<name>.permissions = [ "--allow=multiarch" ]`
  only for a flagged package whose 32-bit programs you use.
- **Evidence.** [buildFHSEnv packages](apps.md#buildfhsenv-packages);
  [32-bit programs outside FHS mode](apps.md#32-bit-programs-outside-fhs-mode);
  [Status](../README.md#status) in the README;
  [`seccomp/README.md`](../seccomp/README.md);
  [architecture.md §5.10](architecture.md#510-fhs-mode-buildfhsenv-packages).
  Checks: `seccomp-filters`; `seccomp-behaviour` (`modify_ldt` returns
  `EPERM` without `multiarch` and follows the baseline with it);
  `vm-fhs-env`, which runs a 32-bit program and, with
  `--disallow=multiarch`, sees it exit with status 159 while the 64-bit
  `ldconfig` still builds the cache; the lib checks `multiarch-report` (a
  package matched to a Flathub entry with `multiarch` gets the `CHECK`
  with `flathub:<id>`, `--disallow=multiarch` removes it, single-arch
  packages get none), `compat32-report` (the `CHECK` names a dynamically
  linked 32-bit program, names the condition of `--allow-if=multiarch`,
  and does not appear with `--allow=multiarch`, for a Flathub app that
  declares multiarch, for a static 32-bit image, for a program whose
  loader is `/lib/ld-linux.so.2` or for a single-arch FHS root without
  32-bit programs, and the profile is unchanged) and `fhs-report`; the
  `MultiarchGrants` and `CompatPrograms` unit tests in
  `lib/tests/test_mkprofile.py`.

### 1.4 Host requirement: unprivileged user namespaces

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
  [architecture.md §1](architecture.md#1-goal-and-threat-model); the
  `tools.bwrap` check (`toolErrors` in `modules/common-options.nix`, used
  by `modules/wrap.nix`); `bwrap_unprivileged` in `launcher/src/run/mod.rs`, which detects a
  setuid bwrap;
  [`CONTRIBUTING.md`](../CONTRIBUTING.md) (the same sysctl for the
  seccomp unit tests). Not tested: no CI job runs on Ubuntu or with the
  restriction on.

### 1.5 io_uring: `hardening.ioUring`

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
- **Evidence.** [`seccomp/README.md`](../seccomp/README.md) (the stacked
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

## 2. Display

### 2.1 X11 policy: Wayland preferred, X11 only on positive evidence

- **What.** With the default `x11 = "wayland-preferred"`, an app that
  declares Wayland gets no X11 while the session has a Wayland display:
  its `x11` grant becomes `fallback-x11`. It keeps its declared X11 only
  when the build shows that it needs X11: either a complete search of
  what it runs finds no Wayland window code and finds an imported X11
  connection call, or its own environment, its desktop entry's `Exec`
  line or a wrapper it runs sets a toolkit's backend variable to X11 only
  (`SDL_VIDEODRIVER=x11`, `GDK_BACKEND=x11`, `QT_QPA_PLATFORM=xcb`,
  `ELECTRON_OZONE_PLATFORM_HINT=x11`). Every unclear case loses X11. The
  policy never adds a grant, and apps that declare only X11 keep it.
- **Why.** X11 gives an app the input and windows of every other X11
  client on the same server, including every app that runs on Xwayland.
  It can log their keystrokes, read their windows and inject input.
- **Risk.** Security: keeping X11 for an X11-only client is not a
  boundary. A package that declares X11 and ships an X11-only program keeps
  the X11 it declared, as under Flatpak. The same holds for a package or
  a Flathub manifest that sets a backend variable to X11: the app keeps
  the X11 it declared even if it carries Wayland code, and even if the
  variable belongs to a toolkit it does not use. For an app that shares the
  network, withholding X11 holds only while Landlock's abstract-socket
  scope applies (1.2): Linux 6.12 or later, Landlock in `lsm=`, and a
  `bwrap` that is not setuid. Without it the X server's abstract socket
  `@/tmp/.X11-unix/X<n>` stays reachable, and the launcher only warns. An
  X server that accepts local clients without a cookie (wlroots' Xwayland)
  then gives the app full X11 access. Only `x11 = "deny"` and
  `landlock = "require"` refuse to start in that case. An app that keeps
  X11 and shares the network gets only the signal scope, so none of its
  abstract sockets are scoped, as under Flatpak. That covers 584 of the
  908 X11-only Flathub apps, plus those of the 233 apps with `wayland` and
  `x11` that the build shows to be X11-only clients. Breakage: an app that
  declares Wayland but needs X11 has no window on a Wayland session.
  Examples are Java apps, Python apps with Tk, the Steam client, apps that
  select X11 in their own code or only as a default that the session's
  environment can override, and toolkits or native libraries downloaded at
  run time. Launch environment: "the session has a Wayland
  display" is Flatpak's test of `$WAYLAND_DISPLAY` (`wayland-0` when
  unset). An app started from an environment without the session's
  `WAYLAND_DISPLAY`, such as a D-Bus or systemd activation environment
  that imported only `DISPLAY`, on a compositor whose socket is
  `wayland-1`, gets X11 on a Wayland session (see "When the launch
  environment does not name the session's socket" below).
- **Default.** `wayland-preferred`. In the database snapshot, 1141 Flathub
  apps get X11 on a Wayland session under Flatpak. Under this policy the
  908 X11-only apps still do, plus those of the 233 apps with `wayland` and
  `x11` (without `fallback-x11`) that the build shows to be X11-only
  clients or forced to X11. Two of the 233 force X11 in their Flathub
  `environment` (`GDK_BACKEND=x11`, `ELECTRON_OZONE_PLATFORM_HINT=x11`);
  in nixpkgs a349d4b, the wrappers of ppsspp (`SDL_VIDEODRIVER=x11`) and
  viber (`QT_QPA_PLATFORM=xcb`) and the launch script of cura-appimage
  force it for three more. With `x11 = "deny"` none do; apps with the network then need
  Landlock (1.2). When X11 came only from `fallback-x11` while a
  `wayland-N` socket in `$XDG_RUNTIME_DIR` accepts a connection, the app
  keeps X11 and the launcher warns, naming the socket and how to import
  `WAYLAND_DISPLAY`; under `x11 = "flatpak"` or `XDG_SESSION_TYPE=x11` it
  only logs this with `FLATNIX_DEBUG=1`.
- **Who is affected.** The report marks every app whose X11 grant was
  rewritten with `CHECK: x11 -> fallback-x11` or `CHECK: X11 removed`. Apps
  that keep X11 are marked `CHECK: X11 app` or `CHECK: X11 kept`; the
  `CHECK: X11 kept` line names the X11 connection call or the backend
  setting and where it is set.
  Apps started from an activation environment without `WAYLAND_DISPLAY`
  on sway, Hyprland or another compositor that listens on `wayland-1`
  print `warning: a Wayland compositor is running (wayland-1) but
  WAYLAND_DISPLAY is not set in this launch environment, so the app gets
  X11 instead of Wayland ...` at each start. GNOME, KDE and other
  compositors on `wayland-0` are not affected, because Flatpak's test
  finds `wayland-0` without the variable.
- **How to decide.** Read the report. Give X11 back to an app that shows no
  window with `apps.<name>.x11 = "flatpak"`. Take it from an X11-only
  client you do not trust with `apps.<name>.x11 = "deny"`, or with
  `"wayland-preferred"`, which overrides the detection. An app kept on X11
  by a setting in its own environment may work on Wayland without it:
  `apps.<name>.environment.<NAME> = null` unsets it, and the detection
  then decides as for any other app. A wrapper's value cannot be unset
  this way: with `"wayland-preferred"` such an app has no window on a
  Wayland session. Set `x11 = "deny"`
  globally if you run no X11 app at all.
- **Recommended.** The default, plus `apps.<name>.x11 = "flatpak"` only for
  apps that need it (Steam, see 7.2). For apps with the network the policy
  also needs Landlock:

  ```nix
  security.flatnix = {
    x11 = "wayland-preferred";
    # needs Linux 6.12 or later with landlock in security.lsm (the NixOS default)
    landlock = "require";
    apps.steam.x11 = "flatpak"; # with the rest of 7.2
  };
  ```

  The default `landlock = "auto"` gives the same protection where the
  kernel supports Landlock. Where it does not, `auto` starts apps with a
  warning and `"require"` refuses to start any app (exit 126).
- **Evidence.** [X11 policy](flatpak-comparison.md#x11-policy) in the
  Flatpak comparison; [Apps that need X11](apps.md#apps-that-need-x11);
  [wayland-only.md §2.6](wayland-only.md#26-x11-client-detection);
  [Landlock IPC scoping](flatpak-comparison.md#landlock-ipc-scoping).
  Checks: `vm-x11-policy`, `lib/tests/test_mkprofile.py`; `lib-tests`
  (`x11-detect-forced*`: a wrapper script, a binary wrapper, the app's
  environment and an `Exec` line that force an X11 backend keep X11, a
  default or a list that names Wayland does not); `vm-landlock`
  (a network app without X11 gets `EPERM` on the X server's abstract
  socket, and the same app with `landlock = "off"` reaches it; an app
  granted X11 with the network gets only the signal scope, and X11 works;
  `x11 = "deny"` with `landlock = "off"` warns); `vm-landlock-unavailable`
  (without Landlock a network app under `wayland-preferred` with a local
  `DISPLAY` starts with the warning, and an `x11 = "deny"` app with the
  network exits 126); the unit test `withheld_x11_reachable` in
  `launcher/src/run/landlock.rs`. The launch-environment warning: the
  `run::fallback_x11` unit tests (a listening socket in a temporary
  runtime directory counts, a stale socket file does not) and
  `vm-x11-policy` ("X11 through fallback-x11 while sway runs: kept and
  reported").

**When the launch environment does not name the session's socket.** Whether
the session has a Wayland display is decided as Flatpak decides it:
`$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY` must be a socket, with `wayland-0` when
`WAYLAND_DISPLAY` is unset, or `WAYLAND_SOCKET` must be set. A launch from
an environment without `WAYLAND_DISPLAY` therefore gets X11 under
`wayland-preferred` when the compositor's socket is not `wayland-0`. That
happens, for example, when a D-Bus or systemd activation environment
imported `DISPLAY` but not `WAYLAND_DISPLAY`, on sway or Hyprland, whose
socket is usually `wayland-1`. The app then has the X11 access described
above although the session runs Wayland. flatnix keeps the grant, because
blocking it would leave the app with no display at all, and guessing a
socket could pick the wrong compositor (a nested one, for example). It
reports the case instead: when X11 was granted only through
`fallback-x11` and a `wayland-N` socket in `$XDG_RUNTIME_DIR` accepts a
connection, the launcher prints a warning that names the live sockets. A
stale socket file left by a compositor that exited does not count. Under
`x11 = "flatpak"`, and when `XDG_SESSION_TYPE=x11` (a nested compositor on
an X11 session), the message goes to the `FLATNIX_DEBUG=1` log only.
`XDG_SESSION_TYPE=tty` still warns: logind reports `tty` both for an X11
session started with `startx` and for a Wayland compositor started from a
virtual terminal, and the second is the case the warning is for. On an X11
session started with `startx` while a second Wayland compositor of yours
runs, the warning therefore appears, and its advice does not apply; set
`XDG_SESSION_TYPE=x11` in that session to move it to the debug log. To
fix the environment, start the app from the session, or import the
variable into the activation environment from the compositor's start-up:
`systemctl --user import-environment WAYLAND_DISPLAY` and
`dbus-update-activation-environment --systemd WAYLAND_DISPLAY`. The
check connects only to sockets in your own runtime directory, sends
nothing and closes the connection at once; launches that have a Wayland
display, or that did not get X11 through `fallback-x11`, do not scan.

### 2.2 X11 over TCP

- **What.** The X11 policy and Landlock keep an app off the local X
  server's Unix sockets, not off TCP.
- **Why.** Nothing in the sandbox can filter TCP by port without taking
  the network away. Seccomp cannot look at the address a `connect()` names.
  A network namespace of its own would remove the host network. Landlock's
  TCP rules (ABI 4) are an allow-list of ports with no ranges and no deny
  rules: keeping apps off ports 6000 to 6063 would take about 65,000 rules
  per sandbox, and would also block those ports on remote hosts. Whether an
  X server listens on TCP is a fact about the host, which the build cannot
  see. So flatnix does not filter TCP. The launcher checks the host at
  start and warns instead.
- **Risk.** An X server that listens on TCP (`-listen tcp`, `ssh -X` or
  `-Y` forwarding on `localhost:60<n>`, a remote display) stays reachable
  for every app with `--share=network`, also under `x11 = "deny"`. It gives
  full X11 access to an app that can also read the X authority file (home
  or host access), or to any such app when the server needs no cookie
  (`xhost +`, `-ac`).
- **Default.** Not filtered. flatnix warns twice: at start for the running
  host, and at evaluation for the host options that open such a listener.
  - At start the launcher reads the host's TCP tables (`/proc/net/tcp` and
    `/proc/net/tcp6`, in the host network namespace, before the sandbox
    exists). If something listens on an X11 port (6000 to 6063, display n
    on 6000 + n) and the app shares the network but is not granted X11, it
    prints one warning that names every such address. It warns under every
    `x11` mode and never refuses to start, also under `x11 = "deny"`: the
    listener may be another user's forwarded session whose cookie the app
    cannot read. A cli sandbox (`security.flatnix.cli.*`) prints the same
    warning once per login session for the same listeners, because tools
    such as `git` run many times; later starts log it with
    `FLATNIX_DEBUG=1`. The record is in `$XDG_RUNTIME_DIR/.flatnix/x11tcp`,
    which no sandbox can reach and which is cleared at logout.
  - The NixOS module warns at evaluation when sshd forwards X11
    (`services.openssh.settings.X11Forwarding = true` with
    `services.openssh.enable`) or `services.xserver.displayManager.xserverArgs`
    leave TCP on (with `services.xserver.enable`). Xorg applies `-listen`
    and `-nolisten` in order and the last one for a transport wins, so
    `-listen tcp` counts only when no later `-nolisten tcp` turns it off;
    `tcp` stands for `inet` and `inet6`. NixOS puts its own `-nolisten tcp`
    after the user's arguments unless `services.xserver.enableTCP = true`,
    so in practice the warning needs `-listen tcp` together with
    `enableTCP`, or `-listen tcp` added with `lib.mkAfter`. It warns when flatnix wraps GUI
    apps, Home Manager users' apps or cli sandboxes on the host.
    `security.flatnix.warnHostX11Exposure = false` silences that warning.
  - The build report still marks apps with the network and home or host
    access `CHECK: X11 withheld, but network + home access`, because the
    build cannot see the host; the CHECK points at the launch-time warning.
- **False positives.** A port in that range is weak evidence on its own:
  TensorBoard listens on 6006 by default and Go's pprof often on 6060. The
  launcher therefore says "an X server listens on TCP …" only when display
  n also has a local socket `/tmp/.X11-unix/X<n>` (Xorg or Xwayland with
  `-listen tcp`) or `$DISPLAY` names display n on this host over TCP
  (`ssh -X` sets `localhost:10`). For any other listener it says "a service
  listens on TCP …, the port of an X display (for example ssh -X
  forwarding); if it is an X server, …". The local socket shows that display
  n exists, not that its X server owns the port: an X server on `:1`
  without TCP and an unrelated service on 6001 still get "an X server".
  The launcher does not look up the process behind a socket, which would
  need access to other users' `/proc` entries.
- **Limits.** The launch-time check runs once, at start. A listener that
  appears later, such as an `ssh -X` login after the app started, is not
  reported. Sub-sandboxes that an app starts with
  `flatpak-spawn --sandbox` are not checked again; their home is an empty
  tmpfs with only the paths the app passes on, so they read the cookie in
  `~/.Xauthority` only when the app hands it to them. An X server on
  another host is not in the local tables and is not reported either. Only
  the registered X11 range 6000 to 6063 is scanned. sshd hands out displays
  from `X11DisplayOffset` (10) up to 999, so a forwarded session on display
  64 or higher (`X11DisplayOffset` of 64 or more, or more than 54 forwarded
  sessions at once) is not reported. If `/proc/net/tcp` cannot be read (a
  hardened `/proc`), the launcher says nothing. The evaluation warning reads only
  the options above. It does not see `X11Forwarding` set in a `Match` block
  through `services.openssh.extraConfig`, lightdm's own `xserver-allow-tcp`,
  Xwayland started with `-listen tcp` by a compositor, or an X server
  started outside NixOS options. Home Manager cannot see these host
  options, so a Home-Manager-only install gets only the launch-time
  warning; the NixOS module warns for its Home Manager users' apps too.
- **Who is affected.** Hosts whose X server listens on TCP, or that run
  sshd with X11 forwarding.
  - `services.xserver.enableTCP = true` alone opens no listener. It only
    drops `-nolisten tcp`, and Xorg 1.17 and later listen on TCP only with
    `-listen tcp`. `-listen tcp` in `xserverArgs` alone opens none either,
    because NixOS's `-nolisten tcp` comes after it. Xorg listens with both,
    or with `-listen tcp` added with `lib.mkAfter`.
  - sshd with `X11Forwarding` puts the risk on the host where sshd runs.
    While a forwarded session is open, sshd listens on `127.0.0.1:6010` and
    up on that host (on all addresses with `X11UseLocalhost no`) and writes
    the cookie to `~/.Xauthority` there. The
    display behind it is the ssh client's, so sandboxed apps on the sshd
    host can reach the X display of the machine the user connects from.
  - `ssh -X` or `-Y` as a client (`programs.ssh.forwardX11`) opens no
    listener on the client.
- **How to decide.** If neither warning appears, no X server listened on
  TCP when the app started and the host options open none. If the
  evaluation warning appears, decide whether this host needs to forward X11
  or serve X over TCP; if it does, set `warnHostX11Exposure = false` and
  rely on the launch-time warning. If an app prints the launch-time
  warning, stop the listener (see Recommended) or narrow that app's home
  access or network. The report's `CHECK` lists the apps that would get
  full X11 if a listener appeared.
- **Recommended.** Do not let the X server listen on TCP (the default of
  current Xorg and Xwayland), and do not forward X11 over ssh on a host
  that must not expose X11. Keep `-listen tcp` out of
  `services.xserver.displayManager.xserverArgs` and keep the warning on:

  ```nix
  services.openssh.settings.X11Forwarding = false; # the NixOS default
  security.flatnix.warnHostX11Exposure = true;     # the default
  ```

- **Evidence.** [X11 over TCP](apps.md#x11-over-tcp);
  [wayland-only.md §8.8](wayland-only.md#88-tcp-x-displays). Checks:
  `vm-landlock` ("a TCP X display stays reachable (documented gap)": the
  warning for an X server and for bare listeners on IPv4 and IPv6, none
  without a listener or for apps granted X11 or without the network);
  `vm-cli` (a networked cli sandbox warns at its first start in the session
  only, one without the network never); the table parser, the decision and
  the once-per-session record in `launcher/src/run/x11tcp.rs`;
  `eval-host-x11-tcp` (the warning for `X11Forwarding`, `-listen tcp`,
  `-nolisten tcp` followed by `-listen inet`, and with only cli sandboxes;
  `-listen tcp` added with `lib.mkAfter`; none for `enableTCP` alone,
  `-listen tcp` alone, `-listen unix`, `-listen tcp` followed by
  `-nolisten tcp`, `xserverArgs` without `services.xserver.enable`, sshd
  off, `programs.ssh.forwardX11`, `warnHostX11Exposure = false` or nothing
  that flatnix sandboxes).

### 2.3 Wayland security context falls back to the raw socket

- **What.** With `wayland.securityContext = "auto"`, flatnix gives the app
  a Wayland connection through `wp_security_context_v1` (engine
  `org.flatpak`, the app ID set by the launcher) when the compositor
  supports it. Otherwise it binds the raw Wayland socket, as Flatpak does.
  When the compositor offers the protocol but setting up the context
  fails, `auto` gives the app no Wayland socket, as Flatpak does, and no
  X11 either: the X11 fallback depends on whether the host has a Wayland
  display, not on whether the context was created. `"require"` refuses to
  start without the context, and `"off"` always binds the raw socket.
- **Why.** This is Flatpak's behaviour, so apps keep working on
  compositors without the protocol. `"require"` is not the default
  because with it every app with a Wayland grant refuses to start on a
  compositor without the protocol (GNOME, for example), inside gamescope
  or Cage, and in an X11 session, where there is no Wayland socket at all.
- **Risk.** On the raw socket the app sees every global the compositor
  offers unsandboxed clients, and the compositor gets no app ID from the
  launcher. In `vm-wayland` under sway these globals include screen
  capture, clipboard data control, virtual keyboard and pointer, and layer
  shell; the security context hides all of them. Compositors that identify
  such clients by `/proc/<pid>/root/.flatpak-info` can be misled by an app
  with `allowUserNamespaces` (1.1). That identity issue does not depend on
  the privileged globals the socket offers, so it applies on GNOME and
  Weston too.

  `--socket=inherit-wayland-socket` passes the compositor connection named
  by `WAYLAND_SOCKET` into the sandbox, as Flatpak does. That connection
  is a raw one, so the app holds it next to the restricted socket even
  when the security context exists. Without the grant the launcher closes
  that fd on exec and drops the variable, and Spawn sub-sandboxes never
  inherit it. On Flathub only `org.fcitx.Fcitx5` (1 of 4199 apps) has
  this grant.
- **Default.** `auto`. When `auto` falls back to the raw socket and that
  socket offers privileged globals, the launcher prints one warning per
  launch that names them. The warning goes to stderr, and so to the
  journal for apps started from the desktop:

  ```
  flatnix-run[<app ID>]: warning: compositor has no wp_security_context_v1: <app ID>
  gets the raw Wayland socket, with zwlr_screencopy_manager_v1, ...
  (see docs/security-tradeoffs.md 2.3)
  ```

  The launcher compares the globals with a fixed list of protocol names
  (`PRIVILEGED_GLOBALS` in `launcher/src/run/wayland.rs`). The list covers
  screen and window capture, clipboard access without focus, virtual
  keyboard and pointer, input methods, layer shell, session lock, listing
  and controlling other windows, and output configuration, power and
  gamma, with their KDE and Hyprland equivalents. Sway also hides some
  globals that give no such capability (`zxdg_output_manager_v1`,
  keyboard-shortcuts inhibit, transient seats, workspaces, DRM leases);
  the warning does not name them. `"require"` does not warn, because it
  refuses to start instead. `"off"` does not warn either: the launcher
  does not query the compositor, because you chose the raw socket.

  For an app with `allowUserNamespaces` (1.1), `auto` on the raw socket
  prints a second warning, whatever globals the compositor offers:

  ```
  flatnix-run[<app ID>]: warning: allowUserNamespaces: the compositor has
  no Wayland security context; a compromised app can hide or forge its app
  ID towards compositors that identify clients by /.flatpak-info; set
  wayland.securityContext = "require" to refuse
  ```

  It appears once per launch; a Spawn sub-sandbox of the app does not
  print it, because the sub-sandbox has no user namespaces of its own.
  Neither warning changes what the app gets.
- **Who is affected.** Users of compositors without
  `wp_security_context_v1`. The
  [wayland.app support table](https://wayland.app/protocols/security-context-v1)
  lists which compositors support it, and the list changes over time. It
  includes Sway, Hyprland, KWin (Plasma), niri, labwc, river, COSMIC and
  phoc, and not Mutter (GNOME), Weston, Wayfire, Cage or gamescope. On
  wlroots compositors without it (Cage and Wayfire, for example, offer
  `wlr-screencopy` and the virtual pointer), the warning appears on every
  launch of an app with Wayland access. GNOME's mutter and Weston offer
  none of the listed globals on the raw socket, so their users do not see
  the privileged-globals warning: there the raw socket gives the app
  nothing that a security context would have hidden. Screen capture on
  GNOME goes through the ScreenCast portal. Apps with
  `allowUserNamespaces` still print the second warning on every
  compositor without the protocol, mutter and Weston included (1.1).
  Spawn sub-sandboxes set up Wayland the same way and get the same
  privileged-globals warning, but not the `allowUserNamespaces` one.
- **How to decide.** Check whether your compositor supports the protocol:
  run `wayland-info | grep wp_security_context_manager_v1` on the host,
  or start an app with `FLATNIX_DEBUG=1` and look for
  `Created Wayland socket with security context` (the context was used)
  or `Using ordinary Wayland socket, without security context` (the raw
  socket). If it does, `auto` uses it, and `"require"` makes apps refuse
  to start without it. If you see the warning, the app can capture the
  screen, read the clipboard or inject input through the globals it
  names. Switch to a compositor with `wp_security_context_v1`, set
  `"require"` (the app then does not start on that compositor), or accept
  the exposure on that compositor. The warning stops by itself once the
  compositor supports the protocol. The `allowUserNamespaces` warning asks
  the same question for the app's identity: `"auto"` gives an opted-in
  app the protection only where the compositor offers the protocol, and
  `"require"` is a global switch that stops every Wayland app on a
  compositor without it.
- **Recommended.** A compositor that supports the protocol. If every
  session you use supports it:

  ```nix
  security.flatnix.wayland.securityContext = "require";
  ```

  Everywhere else, the default `auto`. With apps that have
  `allowUserNamespaces` (1.1), prefer `"require"` if every compositor you
  use supports the protocol, because only `"require"` guarantees those
  apps the security context.
- **Evidence.** [Same as Flatpak](flatpak-comparison.md#same-as-flatpak),
  except for the warning, which Flatpak does not print. Compositor
  support from the wayland.app pages for
  [security-context-v1](https://wayland.app/protocols/security-context-v1),
  [wlr-screencopy](https://wayland.app/protocols/wlr-screencopy-unstable-v1),
  [ext-image-copy-capture](https://wayland.app/protocols/ext-image-copy-capture-v1),
  [wlr-data-control](https://wayland.app/protocols/wlr-data-control-unstable-v1),
  [ext-data-control](https://wayland.app/protocols/ext-data-control-v1),
  [virtual-keyboard](https://wayland.app/protocols/virtual-keyboard-unstable-v1)
  and
  [wlr-virtual-pointer](https://wayland.app/protocols/wlr-virtual-pointer-unstable-v1).
  The `inherit-wayland-socket` count is from `db/flathub-permissions.json`.
  Check: `vm-wayland` ("sandboxed client: security context, privileged
  globals hidden", "control: the raw socket (waylandSecurityContext = off)
  shows everything", "auto under sway: security context, no raw-socket
  warning", "compositor without wp_security_context_v1 (cage): auto warns,
  naming the exposed globals"). Under headless cage, `auto` binds the raw
  socket and the warning names exactly the privileged globals that the
  sandboxed `wayland-info` sees; `"require"` refuses to start without the
  warning, and `"off"` prints nothing. "allowUserNamespaces on a
  compositor without wp_security_context_v1 (cage): auto warns" checks the
  second warning (1.1). Unit tests in
  `launcher/src/run/wayland.rs`: a sway-like global list produces the
  warning with its privileged globals, mutter-like and Weston lists do
  not, ordinary globals are never flagged, and the list covers every
  global that `vm-wayland` requires sway to hide;
  `inherit_wayland_socket_passes_the_fd_only_with_the_grant`,
  `wayland_socket_fd_closed_without_grant` and
  `require_refuses_without_a_wayland_socket` cover the inherited fd and
  `"require"` without a Wayland socket;
  `userns_raw_socket_warning_only_for_userns_auto` covers when the
  `allowUserNamespaces` warning is printed. Not tested: the globals Wayfire
  offers, which come from the wayland.app tables.

## 3. Portals and process creation

### 3.1 DynamicLauncher is opt-in

- **What.** Only apps with `apps.<name>.dynamicLauncher = true` can call
  the DynamicLauncher portal (menu launchers, web apps). For every other
  app the D-Bus proxy answers `AccessDenied`. Every other portal, and the
  portal's `version` property, stays reachable, including interfaces of a
  host portal newer than flatnix's list: the launcher reads them from the
  host's interface files at launch (never DynamicLauncher, and never the
  Flatpak portal's own interface, whose `Spawn` follows
  [3.3](#33-spawn-access-none-by-default-all-for-relaunches-steam)).
  Without the option, a session-bus `talk` or `own` grant that covers xdg-desktop-portal's
  connection (`org.freedesktop.portal.Desktop`,
  `org.freedesktop.background.Monitor`, or a wildcard over them) is lowered
  to `see` with a warning at launch. An app ID that covers one of those
  names does not start (exit 126). The rule composes with the Spawn rule
  of 3.3: the option opens the DynamicLauncher interface only, so an app
  with `dynamicLauncher = true` and Spawn access `none` reaches
  DynamicLauncher but still gets `AccessDenied` for `Spawn` and
  `SpawnSignal`.
- **Why.** Defence in depth: with the portal, an app can add menu entries
  that start it again later.
- **Risk.** With the option, the app can add menu entries that run
  `flatpak run` of itself. The `flatpak` shim serves them (3.5). Without
  the shim these lines reach the real `flatpak`: they do not start, or they
  run under an installed Flatpak of the same ID with that Flatpak's
  permissions (4.5). Those permissions can include grants that flatnix
  withholds (4.3). The build then warns and names the apps that have the
  option, also after an explicit `flatpakShim.enable = false`, and their
  report `CHECK` line says that the shim is off. Standalone Home Manager
  with `flatpakShim.enable = null` cannot see a host `flatpak` when the
  configuration is evaluated: the shim is built in and yields to a host
  `flatpak` found at run time. There `flatpakShim.active` and the report
  still say on, and the activation warning about that `flatpak` names the
  apps instead. The warning flags a
  configuration whose launchers do not work. It does not close the route:
  a compromised flatnix app reaches a same-ID Flatpak through the shared
  data directory anyway (4.5) and, while the shim is off, through the
  Background portal, which needs no flatnix option (3.5). An app with
  `--socket=session-bus` reaches the portal either way. flatnix never takes
  that grant from Flathub (4.3).

  The list of reachable portal interfaces is not fixed in flatnix. The
  launcher adds every `org.freedesktop.portal.<X>.xml` it finds in
  `dbus-1/interfaces` below `$XDG_DATA_DIRS` (default
  `/usr/local/share:/usr/share`) and `/run/current-system/sw/share`. Two
  risks follow. First, an interface that a future host portal adds becomes
  reachable at once, before anyone has looked at it. DynamicLauncher is
  withheld because it was looked at; a future interface with the same kind
  of effect would not be. Second, whoever can write to one of those
  directories (on a per-user profile such as `~/.nix-profile`, the user
  and any program running as the user outside a sandbox) decides which
  interface names get a `--call` rule. Such a file does not create a
  service: calls on an added interface still reach only the portal names,
  which answer only for interfaces the running portal implements, and the
  file can never add DynamicLauncher or `org.freedesktop.portal.Flatpak`
  (Spawn stays under 3.3). This matches Flatpak, whose proxy allows every
  interface on the portal names (`*`). Names are checked to be D-Bus
  interface names and to start with `org.freedesktop.portal.`, so a file
  cannot add a rule for another service or for a backend
  (`org.freedesktop.impl.portal.*`).
- **Default.** Off for every app. No Flathub app in the database has a
  grant that the rule above lowers. The host interface lookup is always
  on and has no option: without it, a portal newer than flatnix's list
  advertises an interface through its `version` property and then answers
  `AccessDenied`, which breaks apps that use it, and a fixed list would
  need a flatnix release for every portal release.
- **Who is affected.** Apps that add their own menu entries (a browser's
  "install as app", game or shortcut launchers): they report that the
  portal refused. A wildcard grant loses `talk` to the other names it
  covers, which then need their own grant.
- **How to decide.** Turn it on only for an app whose launchers you want,
  and only while the `flatpak` shim is on (3.5). For the host interface
  lookup there is nothing to choose: keep the directories in
  `$XDG_DATA_DIRS` writable only by their owner, as for any service or
  desktop file found there, and read the portal's release notes when the
  host's xdg-desktop-portal is updated.
- **Recommended.** Leave it off, and set it per app.
- **Evidence.** [The DynamicLauncher portal is opt-in](desktop-integration.md#the-dynamiclauncher-portal-is-opt-in);
  [architecture.md §6.7](architecture.md#67-d-bus-proxy). Unit tests in
  `launcher/src/run/proxy.rs` (`portal_rules_deny_dynamic_launcher`,
  `portal_rules_follow_the_hosts_portal_interfaces` and the grant tests)
  and `launcher/src/profile.rs`
  (`dynamic_launcher_default_off`). Checks: `vm-background`
  ("DynamicLauncher: not reachable without the opt-in, other portals are",
  "an installed launcher starts the app sandboxed"); `portal-interfaces`
  (every portal interface of the packaged xdg-desktop-portal but
  DynamicLauncher is in flatnix's fixed list, which a host without
  interface files gets); `proxy-parity` (the
  portal rules, with the Spawn rule of 3.3, are the only other difference
  from Flatpak's proxy rules across the database). `eval-flatpak-shim`
  checks the build warning with the shim off (unset next to Flatpak, and
  `false` with and without Flatpak), its absence with the shim on, and the
  Home Manager cases. `test_report_dynamic_launcher_shim_off` in
  `lib/tests/test_mkprofile.py` checks the report line.

### 3.2 Spawn: on by default, and what happens next to Flatpak

- **What.** The Spawn portal (`org.freedesktop.portal.Flatpak`) serves
  sub-sandboxes, `flatpak-spawn --sandbox`, zypak and relaunches. It is on
  by default (`spawn.enable = true`). flatnix runs its own copy of
  flatpak-portal (`flatnix-flatpak-portal.service`) with `FLATPAK` set to
  `flatnix-spawn`, and does not touch a Flatpak installation. Spawn calls
  from anything that is not a flatnix instance are refused. Only one
  program can own the bus name, so next to Flatpak:
  - With `services.flatpak.enable` and no explicit choice, flatnix gives
    way. Its service is not installed, Spawn for flatnix apps is off
    (`spawn.available = false`), and a warning says what that affects.
  - Standalone Home Manager cannot see a host Flatpak when the
    configuration is evaluated. When activation finds a host Flatpak's
    portal, it warns and takes flatnix's service file out again, so Spawn
    calls of flatnix apps reach the host's portal and fail. `spawn.available`
    and the report still say on, because the configuration was built with
    Spawn: apps are built in zypak mode, and their sandboxed child
    processes fail to start. Nothing is unwrapped automatically.
  - `spawn.interceptFlatpakPortal = true` makes the system Flatpak's portal
    start `flatnix-spawn`. It serves flatnix callers and `execv`s the real
    `flatpak` unchanged for everyone else.
  - An explicit `spawn.enable = true` next to Flatpak without the
    interception is an evaluation error (standalone Home Manager: an
    activation error).
- **Why.** Adding `services.flatpak.enable` to a working configuration must
  not break its build or activation, so flatnix gives way unless you choose
  otherwise. The interception is opt-in so that real Flatpak apps' Spawn
  calls never pass through `flatnix-spawn` unless you ask for it.
- **Risk.** Spawn is new attack surface: flatpak-portal's Spawn handler,
  `flatnix-spawn`'s request parser and its caller check run on the host
  for every request. Only apps with Spawn access `sandbox` or `all` (3.3)
  can send one. For an app with `none`, the default, the D-Bus proxy
  answers `Spawn` and `SpawnSignal` with `AccessDenied`, so none of that
  code sees the request. `flatnix-spawn` checks the access again, as a
  second layer. An app with `--socket=session-bus` has no proxy and can
  reach Spawn whatever its access; there only `flatnix-spawn`'s check
  applies, after it has parsed the request. flatnix never takes that grant
  from Flathub (4.3). With `interceptFlatpakPortal`, real Flatpak apps'
  Spawn calls pass through `flatnix-spawn` too, but they depend only on its
  argument parsing, its configuration load and its routing: a call without
  either flatnix marker is passed to the real `flatpak` with argv,
  environment and file descriptors unchanged, before any request parsing or
  caller check. A routing error refuses rather than widens: a call with only
  one of the two markers exits 125, and a real Flatpak app's call routed to
  flatnix's side is refused by the caller check, which accepts only a
  running flatnix instance of that app with flatnix's runtime. When flatnix
  gives way, flatnix apps that need Spawn lose it: zypak apps cannot start
  their renderers, Steam cannot start games, and on NixOS the Chromium
  defaults change (3.4).
- **Default.** On, with flatnix's own portal (mode A in
  [spawn.md](spawn.md)). Off with a warning next to
  `services.flatpak.enable`.
- **Who is affected.** Hosts with `services.flatpak.enable`, or a host
  Flatpak under standalone Home Manager. Apps that use Spawn: zypak apps,
  Steam, and users of `flatpak-spawn --sandbox`.
- **How to decide.** Without Flatpak, keep the default. With Flatpak, set
  `interceptFlatpakPortal = true` if flatnix apps need Spawn (zypak
  browsers and Electron apps, Steam) and you accept that real Flatpak
  apps' Spawn calls pass through `flatnix-spawn`. Set `spawn.enable =
  false` if they do not, to silence the warning. With `spawn.enable =
  false`, set `chromiumSandbox.browsers = "disabled"` too, or browsers left
  automatic are not wrapped (3.4).
- **Recommended.** The default. Next to Flatpak, with zypak or Steam in
  use, `spawn.interceptFlatpakPortal = true`. After a switch that changes
  the Spawn wiring, restart the portal unit once
  ([After changing the Spawn configuration](configuration.md#after-changing-the-spawn-configuration)).
- **Evidence.** [The Spawn portal](configuration.md#the-spawn-portal);
  [spawn.md §0, §2.2, §2.4](spawn.md#22-wiring-modules). Checks:
  `vm-spawn` ("a host process cannot use Spawn", "pass-through for
  non-flatnix callers is unchanged", identity checks),
  `vm-spawn-intercept`, `eval-spawn-modes`, `spawn-portal-conflict`,
  `spawn-host-portal-check`, `spawn-units`, `spawn-report`.

### 3.3 Spawn access: `none` by default, `all` for relaunches (Steam)

- **What.** flatnix gives each app a Spawn access level:
  - `none`: the app cannot call Spawn. The D-Bus proxy answers `Spawn` and
    `SpawnSignal` with `org.freedesktop.DBus.Error.AccessDenied`. The rest
    of the Flatpak portal stays reachable: its `version` and `supports`
    properties, which zypak and pressure-vessel read before they try
    Spawn, and `CreateUpdateMonitor`. A session-bus `talk` or
    `own` grant that covers `org.freedesktop.portal.Flatpak` (exactly or
    through a wildcard such as `org.freedesktop.portal.*`) is lowered to
    `see` with a warning at launch, and an app ID that covers the name
    does not start (exit 126). No app in the Flathub database has such a
    grant.
  - `sandbox`: sub-sandboxes, each strictly narrower than the caller: no
    home, no app data, no D-Bus, and only the display, sound and devices
    the caller has and asks for.
  - `all`: also relaunches, the same app with the same permissions,
    optionally with its own `/usr` and `/app`, optionally in the caller's
    pid namespace.

  zypak apps get `sandbox` automatically. Nothing else is derived from the
  app.
- **Why.** Flatpak lets every app call Spawn and checks no per-app
  permission. In flatnix, sub-sandboxes and relaunches run new code, so
  flatnix allows them only where needed. Flathub metadata has no permission
  for Spawn, so nothing in an app's metadata says which apps need it.
- **Risk.** `all` runs a second full instance from a caller-chosen `/usr`
  and reaches more new code. It also lets a process that confined itself
  (a renderer, a sub-process with its own seccomp filter) start an
  unconfined copy of the app. `sandbox` is safe by construction but
  exposes the sub-sandbox code, and with `sandbox` or `all` the request
  reaches flatpak-portal and `flatnix-spawn` before the access check.
  With `none` the request stops at the D-Bus proxy.
- **Default.** `spawn.defaultAccess = "none"`: an app without
  `apps.<name>.spawn` cannot reach Spawn or SpawnSignal through its D-Bus
  proxy. Every widening shows up where you look for it:
  - The report marks each app whose `apps.<name>.spawn` is `all` with
    `CHECK: Spawn access all (apps.<name>.spawn): the app can relaunch
    itself with a /usr and /app of its choosing; a sub-process that
    confined itself can start an unconfined copy`.
  - `spawn.defaultAccess = "all"` gives an evaluation warning that names
    the level and says that it applies to every app without its own
    `apps.<name>.spawn`. The report's `Spawn:` line then reads
    `Spawn: <status>, default access all (every app without
    apps.<name>.spawn)`, and the apps are not marked one by one, so the
    report stays readable. `"sandbox"` gives no warning, because a
    sub-sandbox is strictly narrower than its caller; the `Spawn:` line
    still names it.
  - An app with Spawn access (`sandbox` or `all`) and
    `allowUserNamespaces` (1.1) is marked with `CHECK: Spawn with
    allowUserNamespaces: requests that join the app's pid namespace
    (EXPOSE_PIDS, SHARE_PIDS, e.g. pressure-vessel) are refused; requests
    with a new pid namespace still work`. The launcher refuses these
    requests at run time (exit 125). The build does not fail, because
    `flatpak-spawn --sandbox` and relaunches without `SHARE_PIDS` keep
    working. Only zypak, which always needs `EXPOSE_PIDS`, is a build
    error next to `allowUserNamespaces`.
  - Access that `apps.<name>.spawn` sets while Spawn is off gets its own
    `CHECK` (3.2); the two lines above appear only while Spawn is on.
  - The default can also be too narrow. A sandboxed multi-arch FHS
    environment (`buildFHSEnv` with 32-bit libraries, the shape of Steam,
    Lutris and Heroic in nixpkgs) whose access is `none` only
    because neither `apps.<name>.spawn` nor `spawn.defaultAccess` set
    another gets an evaluation warning that names it. Such game launchers
    start their container runtime through Spawn, and Steam stops at its
    first start without it. The warning grants nothing; setting
    `apps.<name>.spawn` to any value, `"none"` included, silences it.
- **Who is affected.** Steam needs `all`: the Steam Linux Runtime,
  pressure-vessel and Steam's start-up check relaunch Steam. With
  `sandbox`, a refused relaunch exits 125 with an error that names
  `apps.<name>.spawn = "all"`. With `none` the request stops at the
  proxy, so the launcher cannot add a hint at run time. The app reports
  the refusal in its own words: a D-Bus error,
  `org.freedesktop.DBus.Error.AccessDenied` on
  `org.freedesktop.portal.Flatpak.Spawn`, or, for Steam, a dialog that it
  needs "a working D-Bus session bus and flatpak-portal service". Either
  means the app needs `apps.<name>.spawn`. The evaluation warning about
  multi-arch FHS environments (above) names Steam before its first start.
  With the recommended configuration Steam's report
  line has the `all` `CHECK`; that is expected. Apps that call
  `flatpak-spawn --sandbox` need `sandbox`.
- **How to decide.** Grant per app the lowest level that works.
  `defaultAccess = "sandbox"` or `"all"` moves every app towards Flatpak's
  behaviour. Read every `all` `CHECK` in the report as a list of the apps
  that can start an unconfined copy of themselves, and remove the ones that
  do not need it. Do not combine `allowUserNamespaces` with an app that
  needs `SHARE_PIDS` relaunches (Steam): those relaunches are refused.
- **Recommended.** `security.flatnix.apps.steam.spawn = "all";` and nothing
  else unless an app asks for it. Keep `spawn.defaultAccess = "none"`.
  Access needs Spawn (3.2: `interceptFlatpakPortal` next to Flatpak); see
  7.2 for Steam's full settings.
- **Evidence.** [spawn.md §5.1, §5.2](spawn.md#51-who-may-spawn-what);
  [architecture.md §6.7](architecture.md#67-d-bus-proxy). Checks:
  `vm-spawn` ("spawn = none: the proxy refuses Spawn and SpawnSignal;
  spawn = sandbox cannot relaunch", "sandbox mode: narrower than the
  caller", "a sub-sandbox record has spawn = none"), `vm-steam-fhs`. Unit
  tests in `launcher/src/spawn/policy.rs`, in `launcher/src/run/proxy.rs`
  (`spawn_none_denies_spawn_at_the_proxy`,
  `spawn_none_lowers_grants_covering_the_flatpak_portal`,
  `app_id_covering_the_flatpak_portal_is_refused_without_spawn`,
  `portal_grant_warning_names_every_option`) and in
  `launcher/src/profile.rs` (`spawn_access_absent_is_none`), and the
  dry-run launches of `launcher/tests/run_refusals_cli.rs`
  (`spawn_access_reaches_the_proxy`, `portal_grant_warning_names_every_option`).
  `proxy-parity` lists the Spawn rule as an intended difference from
  Flatpak's proxy rules for every app in the database; the
  pid-namespace refusal: `userns_apps_refuse_joined_sub_instances` in
  `launcher/src/run/sub.rs`.
  `test_report_spawn_access` and `test_report_spawn_header` in
  `lib/tests/test_mkprofile.py` check the report lines: the `all` `CHECK`
  only for `apps.<name>.spawn`, none for zypak apps, for `sandbox`, for
  `none` or for passthrough groups, the `allowUserNamespaces` `CHECK` for
  `sandbox` and `all`, and nothing new while Spawn is off.
  `spawn-report` checks the same lines in a built report.
  `eval-spawn-modes` and `eval-home-manager-stub` check that
  `spawn.defaultAccess = "all"` gives exactly one warning and that
  `"none"` and `"sandbox"` give none. `eval-home-manager-nixos` checks that
  Home Manager inside NixOS does not repeat the NixOS warning for an
  inherited value. `eval-warnings` checks the multi-arch FHS warning:
  exactly one for a multi-arch FHS environment and for Steam (NixOS and
  Home Manager), none once `apps.<name>.spawn` is set (under the pname or
  the app ID), `spawn.defaultAccess` is not `none` or Spawn is off.

### 3.4 Chromium and Electron: `chromiumSandbox`

- **What.** Inside flatnix, Chromium's own sandbox cannot start by itself:
  there are no user namespaces and no setuid helper. You choose one of
  three modes per kind (`chromiumSandbox.browsers`,
  `chromiumSandbox.electron`) or per app:
  - `zypak`: wrapped. zypak runs every sandboxed child process in a Spawn
    sub-sandbox with its own pid and network namespace, no home, no app
    data, no D-Bus, and Chromium's seccomp filter on top. chrome://sandbox
    reports "adequately sandboxed". Needs Spawn; without it, this mode is
    an evaluation error.
  - `disabled`: wrapped, with Chromium's sandbox off
    (`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`). Only the flatnix
    sandbox around the whole app isolates the renderers.
  - `unsandboxed-app`: not wrapped at all. Chromium's sandbox works as on
    any desktop, but the browser has your whole home and session.
- **Why.** `zypak` keeps both sandboxes: flatnix's around the app and
  Chromium's around each renderer. The two other modes each give one up,
  so they are the fallback where Spawn is not available.
- **Risk.**
  - `disabled`: a compromised renderer has everything the app has.
  - `unsandboxed-app`: flatnix does not sandbox the app. The signal that
    detects a Chromium-family browser is declared by the package and easy
    to forge, so under this mode any package can claim to be such a
    browser and stay unwrapped.
  - `zypak`: Electron windows that the app itself creates with
    `webPreferences.sandbox = false` are not sandboxed by Chromium, as on
    the host. They are still inside flatnix.
- **Default.** With Spawn available (`spawn.available`): `zypak` for both.
  Without Spawn (for example next to `services.flatpak.enable` without
  `interceptFlatpakPortal`): browsers `unsandboxed-app`, Electron
  `disabled`. Standalone Home Manager decides at activation (3.2): the apps
  are built in `zypak` mode and fail to start their child processes when a
  host Flatpak's portal is found. They stay wrapped, and the activation
  warning suggests `disabled` for both kinds. An explicit `spawn.enable =
  false` there makes `spawn.available` false, so browsers left automatic
  become `unsandboxed-app` on the next build.
- **Who is affected.** Chromium-family browsers and Electron apps. The
  report marks `disabled` with `CHECK: Chromium's own sandbox is DISABLED`
  and `unsandboxed-app` with `CHECK`. Qt WebEngine and Gecko apps are not
  affected.
- **How to decide.** Keep `zypak` where Spawn is available. Without Spawn,
  choose between keeping the browser wrapped without Chromium's sandbox
  (`disabled`, which fails closed against a forged signal) and running it
  unwrapped with Chromium's sandbox (`unsandboxed-app`).
- **Recommended.** Make Spawn available (3.2) and keep the default. If you
  cannot, set `chromiumSandbox.browsers = "disabled"` so that no package can
  stay unwrapped by claiming to be a browser. The Spawn-off warnings (the
  NixOS evaluation warning and the standalone Home Manager activation
  warning) suggest `"disabled"` first and name `"unsandboxed-app"` only as
  the alternative that unwraps browsers on a signal the package controls.
- **Evidence.** [Chromium and Electron apps](apps.md#chromium-and-electron-apps);
  [spawn.md §6](spawn.md);
  [architecture.md §1, §8 item 3, §9.2](architecture.md#92-chromium-and-electron-zypak).
  Checks: `vm-zypak`, `vm-zypak-off`, `vm-electron`,
  `vm-electron-inner-sandbox`, `eval-chromium-sandbox`. `eval-spawn-modes`
  checks the warning texts: the NixOS one names `browsers = "disabled"`,
  and the standalone Home Manager activation warning names
  `browsers = "disabled"` and `electron = "disabled"` before
  `"unsandboxed-app"` and says what `spawn.enable = false` does.

### 3.5 The `flatpak` shim

- **What.** The Background portal (autostart) and the DynamicLauncher
  portal write `flatpak run --command=<cmd> <appId> <args>` lines. The
  session, `systemd-xdg-autostart-generator` or the portal run them later
  through `PATH`. flatnix installs a `flatpak` shim first in `PATH`: on
  NixOS in the system profile, and in a profile of its own ahead of all
  others. `flatpak run` of an installed flatnix app's ID starts that app in
  its sandbox. Every other call goes to the real `flatpak` unchanged. As
  defence in depth:
  - a line runs only for the app of the entry it was started from;
  - a portal-shaped line runs only if it is word for word the line of an
    entry the portals wrote for that app;
  - `--file-forwarding` and every option that would change the sandbox are
    refused (exit 125).
- **Why.** Without the shim these lines reach a `flatpak` that does not
  know flatnix apps, so autostart entries and app-installed launchers do
  not start. Next to a real Flatpak the shim would handle every call to
  the system's `flatpak`, and it refuses some command lines of real Flatpak
  apps too (see Risk), so flatnix installs it there only when you ask.
- **Risk.**
  - The shim runs with your rights. An app that can write
    `~/.config/autostart` can already run any host command there.
  - A `flatpak` command exists on `PATH` even without Flatpak, and scripts
    that test for `flatpak` on `PATH` find it. Without a real `flatpak` the
    shim answers only `run` (flatnix apps), `ps` and `kill` (flatnix
    instances); every other call exits 127.
  - Your own `flatpak run --command=X <appId>` from a shell, with
    `--command=` as the first option, has the portals' form. The shim
    refuses it (exit 125, with a hint) unless it is the line of an entry
    the portals wrote for that app. This holds for every app ID, real
    Flatpak apps included, whenever the shim is the `flatpak` that runs it.
    Put another option first: `flatpak run --user --command=X <appId>`.
    For flatnix apps, `--devel`, `--sandbox`, `--filesystem=`, `--env=`,
    `--cwd=` and the other per-run options are refused too.
  - Next to a real Flatpak the shim is off by default. The portal-written
    lines of flatnix apps then reach the real `flatpak` and fail, or start
    a real Flatpak app of the same ID with that Flatpak's permissions and
    the command and arguments that the flatnix app chose. The real
    `flatpak` runs them without the shim's checks. The Background portal
    needs only the portal's own consent, not a flatnix option, and its
    permission store is shared with the same-ID Flatpak (4.5).
    DynamicLauncher needs `apps.<name>.dynamicLauncher` (3.1). While the
    shim is off, the build warns and names the apps that have it (standalone
    Home Manager with `null`: the activation warning, 3.1). The
    shim only binds these lines to the app they were written for. What
    removes the route is 4.5's recommendation: one installation per app,
    or another ID with `apps.<name>.appId`.
  - Standalone Home Manager: the shim is in `~/.nix-profile/bin`. Where the
    systemd user manager's `PATH` does not have it first, the lines reach
    another `flatpak`; activation warns.
  - DynamicLauncher entries get no `TryExec`, so they stay in the menu
    after the app is removed. Starting one then fails.
- **Default.** `flatpakShim.enable = null`: on without Flatpak, off with a
  warning next to `services.flatpak.enable`. Under standalone Home Manager,
  a host `flatpak` found at run time takes every call.
- **Who is affected.** Apps that use the Background portal or
  DynamicLauncher; users who type `flatpak run --command=...`; hosts with
  Flatpak.
- **How to decide.** Next to Flatpak, set `flatpakShim.enable = true` if the
  autostart entries and launchers of flatnix apps should work. Set it to
  `false` to silence the warning if they need not. With `false`, apps
  with `dynamicLauncher = true` still get a warning: remove the option from
  them too.
- **Recommended.** The default without Flatpak; `true` next to Flatpak.
  Standalone Home Manager on another distribution: put `~/.nix-profile/bin`
  first in the user manager's `PATH` (`~/.config/environment.d/`).
- **Evidence.** [The `flatpak` shim](desktop-integration.md#the-flatpak-shim);
  [architecture.md §6.15](architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix);
  [roadmap-v2.md §0](roadmap-v2.md). Checks: `vm-background` (wiring,
  binding, launchers without a signal, planted autostart entries),
  `vm-background-flatpak`, `eval-flatpak-shim`, `flatpak-shim-index`.
  Tests in `launcher/tests/shim_cli.rs`, and the `shim_argv` fuzz target.

## 4. Identity, permissions and data

### 4.1 The Flathub database trust model

- **What.** Permissions come from `db/*.json`, a vendored snapshot of
  Flathub's built app metadata. It is scraped over HTTPS from
  `dl.flathub.org`: the OSTree summary (`summary.idx`, the per-arch
  subsummaries) and the AppStream catalogue. The scraper verifies the
  summary's OpenPGP signature against Flathub's key, pinned in the
  repository (`db/flathub.gpg`). A scheduled workflow refreshes the
  database weekly, cross-checks every added or changed app with Flatpak,
  and opens a pull request against `development`, which a person reviews
  and merges. Wrappers read the database at build time.
- **Why.** Nix builds the wrappers, so the permissions must be in the
  flake at build time. Flathub publishes them in bulk in its OSTree
  repository summary, and the scraper reads them from there
  ([`db/README.md`](../db/README.md)).
- **Risk.**
  - Provenance of the permissions. The scraper verifies `summary.idx`
    against `summary.idx.sig` with `gpgv` and the pinned key, as OSTree
    does: it needs a good signature by that primary key or one of its
    subkeys, and stops on any signature that does not match (after
    downloading the pair again once). It refuses a summary signed earlier
    than the one the checked-in database came from, so an old signed
    summary cannot roll permissions back; for a database whose meta file
    predates the recorded signature, the bound is its generation time less
    three days. Each
    subsummary, which carries the per-app metadata, is checked against
    the sha256 in `summary.idx`. Every permission is therefore covered by
    Flathub's signature. A refresh that fails any of this writes nothing.
  - What the signature does not cover. The AppStream objects are not
    checksummed. They only feed the desktop-ID index, which maps a
    package's desktop and metainfo IDs to Flathub app IDs; a wrong mapping
    gives a package another app's entry. These rest on HTTPS to
    `dl.flathub.org` and on review: the refresh pull request lists every
    changed mapping.
  - Withheld updates. The rollback check cannot tell the newest summary
    from a later one that is not the newest: OSTree summaries carry no
    expiry. A server or network attacker can keep serving a validly
    signed summary from after the last refresh, and so hold back a
    narrowed permission or an end-of-life notice. The database stays at
    that state; it does not go back.
  - Trust in Flathub's key. A signature proves that Flathub published the
    data, not that the data is right. A compromised Flathub key or build
    infrastructure would sign whatever it publishes. The pin lives in the
    repository, so changing it is a reviewed change like any other.
  - The pinned copy of the key expires on 2027-06-14. From then on the
    weekly refresh fails and keeps the old database until a person
    updates the pin with Flathub's extended key; a new primary key or
    signing subkey fails it at once. The weekly workflow's `pinned-key`
    job fails from 60 days before the expiry, so the pin can be updated
    in time ([`db/README.md`](../db/README.md#the-signing-key)).
  - The refresh reads every app that was added, or whose entry changed
    (any field, or the commit), a second time with `flatpak remote-info`
    (plus 15 fixed
    and 20 random apps), in a throwaway Flatpak installation that adds
    Flathub with the pinned key. Flatpak reads each app's commit object,
    not the summary's copy of its metadata, so this catches parser errors
    and a summary that differs from the commits; it relies on the same key.
    An app that Flathub updates between the scrape and the
    check cannot be compared and is reported, not failed. More than 2000
    changed app refs fail the refresh (`--validate-max`).
  - Flathub's permissions were written for the Flathub build, not for the
    nixpkgs build that flatnix sandboxes with them.
  - Flatpak binds an app ID to the remote that signed the app. flatnix
    cannot, so it adopts an ID from metainfo and desktop IDs only when the
    package's own program names or homepage corroborate it (4.4, 4.11).
  - Only Flathub's stable branch is covered, not flathub-beta.
- **Default.** The vendored snapshot of the flatnix revision you use
  (`security.flatnix.database`).
- **Who is affected.** Everybody: the snapshot decides the permissions of
  every matched app.
- **How to decide.** Review database changes like code, because they
  change permissions (4.8). Pin flatnix to a revision you have reviewed.
  The signature check tells you the data came from Flathub; only review
  tells you an app should get it. Treat a change of `db/flathub.gpg` as a
  change of trust: check the new key against a source other than
  `dl.flathub.org`.
- **Recommended.** Use the database of a flatnix revision you have
  reviewed. Refresh it yourself only with
  `nix run .#flathub-db-update -- db --validate`, which verifies the
  signature and cross-checks every changed app, and review the diff.
- **Evidence.** [`db/README.md`](../db/README.md) (what is verified, the
  signing key and how to update the pin);
  [`db/scrape.py`](../db/scrape.py) (`verify_signature`, `fetch_verified`,
  `check_not_older`, `key_expiry`, `load_subsummary`, `fetch_appstream`);
  [`db/changes.py`](../db/changes.py) (the change set the pull request
  lists and `update.sh --validate` checks); `db/update.sh`;
  `db/tests/validate.py`; `.github/workflows/db-update.yml`.
  `db/tests/test_provenance.py` in the `db-units` check: with throwaway
  keys, a valid signature passes and a changed `summary.idx` (`BADSIG`,
  also after the second download), a missing signature, another key, an
  expired key, an older summary (also in `update.sh`'s `--prev-dir`, and
  against the generation time of a meta file without a signature) and a
  subsummary the signed index does not list write nothing; Flathub's real
  key verifies a real `summary.idx`; a key that expires within the
  warning period fails `--check-key-expiry`; the change set holds every
  added app and every app with a changed field or commit;
  `update.sh --validate` checks all of them in batches and refuses more
  than `--validate-max`; `validate.py` adds Flathub with the pinned key
  and fails a run with too many `STALE` apps. Checks: `db-units`,
  `db-consistency`.
  [Distribution and lifecycle](flatpak-comparison.md#4-distribution-and-lifecycle)
  in the Flatpak comparison. Open item in [`TODO.md`](../TODO.md): "Verify
  the AppStream objects".

### 4.2 Flathub's broad grants and `warnBroadGrants`

- **What.** flatnix applies Flathub's grants as Flatpak does, including
  `filesystems=home`, `host`, `host-os` and `host-root`, and grants of the
  whole `xdg-config` (`~/.config`), `xdg-data` (`~/.local/share`) or
  `~/.local`. In the database snapshot 1098 apps (about a quarter) have
  one of these. Two opt-in options help you find and stop them:
  `warnBroadGrants` (an evaluation warning) and `broadGrantsCheck`
  (a build-time check), with `apps.<name>.acknowledgedBroadGrants` to
  accept a grant you reviewed.
- **Why.** flatnix gives an app about the confinement it would have as
  the Flathub Flatpak, and these grants are part of it. Most apps use them
  to open arbitrary files.
- **Risk.** Every writable grant of this list lets the app change files
  that unsandboxed programs run. `home`, `host` and `host-root` reach
  shell start-up files, scripts on `PATH`, `~/.ssh` and git settings. The
  whole `xdg-config`, `xdg-data` or `~/.local` reaches autostart entries,
  systemd user units, D-Bus service files, `.desktop` files and
  `~/.local/bin`. That is equivalent to running code outside the sandbox,
  as under Flatpak (6.3). The host-escape filter (4.3) does not drop these
  grants: it drops a grant of one of those directories, not of the base
  directory that holds it. A read-only grant exposes every file in the
  tree, keys and tokens included, and a read-only `host` or `host-root`
  still reaches the sockets in your runtime directory (6.2). The app's
  sandbox is no stronger than those grants. Without
  `broadGrantsCheck`, an update that adds such a grant to an app you
  already use passes without stopping anything (4.8).
- **Default.** Applied. The report lists each such app under
  `broadGrants`. It marks `host` and `host-root`, in any mode, with
  `CHECK: not meaningfully sandboxed` (6.2). It marks a writable `home`,
  `xdg-config`, `xdg-data`, `~/.config`, `~/.local` or `~/.local/share`
  with `NOTE: write access to your home ... can run code outside the
  sandbox (as under Flatpak)`, and the other broad grants (read-only ones,
  `host-os`) with `NOTE: broad Flathub filesystem grant`.
  `warnBroadGrants = false`: no evaluation warning.
  `broadGrantsCheck = "off"`: no build-time check.
- **Who is affected.** Users of those apps. With `broadGrantsCheck =
  "error"`, every configuration that installs one of them, until each
  grant is narrowed or acknowledged.
- **How to decide.** Read the report's `CHECK` and `NOTE` lines and the
  `broadGrants` list, and narrow the apps you do not trust. If you want every broad grant to
  be a decision you made, and you rebuild where you can read a build
  error, set `broadGrantsCheck = "error"`. It runs in the builder after the
  app ID is known, so it covers every wrapped app, also those whose ID
  comes from their metainfo, desktop file or binary name, which
  `warnBroadGrants` cannot see. An unacknowledged broad grant of the
  Flathub entry that survives your `apps.<name>.permissions` stops the
  build. The error names the package, the app ID, the grant, and the two
  lines that resolve it: the narrowing one and the acknowledging one. A
  grant you add yourself is not checked, nor is an app that passes
  through unwrapped. A read-only grant still counts. `"home"` acknowledges
  `home` in any mode; `"home:ro"` only the read-only grant, so an update
  that makes it writable stops the build again. Where nobody reads the
  build output, such as an unattended upgrade, a failed build keeps the
  old generation running, and you miss the update rather than the grant.
  The report shows each failing package as `error` with the build's
  message and keeps its groups, so its `NOTE`, `CHECK` lines and
  `broadGrants` entry stay listed. An acknowledgement names a Flathub
  filesystem key: `"xdg-config"` and `"~/.config"` are separate keys, as
  in Flatpak, and one does not cover or revoke the other.
- **Recommended.** Narrow an app by revoking each grant that its `CHECK`
  or `NOTE` line lists, by name, then add back the directories it needs:
  `apps.<name>.permissions = [ "--nofilesystem=home" "--filesystem=xdg-documents" ];`
  for `home`, `"--nofilesystem=host"` for `host`. Each grant is revoked on
  its own: `--nofilesystem=host` leaves a separate `home` grant in place.
  `--nofilesystem=host:reset` is the blunt option: it revokes every
  filesystem grant of the Flathub entry, narrow ones included (for
  example the `xdg-run/gvfs` sockets that GNOME Text Editor uses), so add
  back everything the app needs and check the report afterwards. Set
  `warnBroadGrants = true` to see the apps at every evaluation; it only
  knows app IDs fixed at evaluation time (an `apps.<name>.appId` or a
  curated alias). If you review your updates, set
  `broadGrantsCheck = "error"` and narrow or acknowledge each app it
  names, for example `apps.gimp.acknowledgedBroadGrants = [ "host" ];`.
- **Evidence.** [Threat model](flatpak-comparison.md#threat-model);
  [Reading the report](troubleshooting.md#reading-the-report). Checks:
  `eval-broad-grants` (the warning, revocation, acknowledgement, and the
  options reaching the wrapper spec; the default leaves it unchanged),
  `lib-tests` `broad-grants-check` (a real build of GNOME Text Editor,
  whose app ID the builder takes from its metainfo: unacknowledged it
  fails with both lines, acknowledged by app ID, narrowed or passed
  through it builds; the report keeps its groups next to the error).
  Unit tests in `lib/tests/test_mkprofile.py`:
  `test_broad_filesystem_grants` (`--nofilesystem=host` leaves `home`,
  `host:reset` drops every grant), `HostGrants` and `BroadGrantsCheck`.

### 4.3 Host-escape grants are not taken from Flathub

- **What.** flatnix drops grants in the database that amount to running
  code on the host:
  - talking to `org.freedesktop.Flatpak` (`flatpak-spawn --host`) or
    `org.freedesktop.systemd1`;
  - desktop-shell and compositor services;
  - the unfiltered `session-bus` and `system-bus` sockets;
  - container and VM engine sockets;
  - compositor IPC sockets in any mode, read-only included, because
    `connect()` works on a read-only bind: Hyprland's
    (`xdg-run/hypr`), sway's (`xdg-run/sway-ipc.*`), niri's
    (`xdg-run/niri.*`) and i3's (`xdg-run/i3`), also spelled
    `/run/user/<uid>/...`. Each starts host programs on request;
  - write access to locations whose contents host programs run or load:
    autostart, systemd and D-Bus service directories, `~/.local/bin`,
    shell start-up files, browser native-messaging manifests, Steam's tree,
    or a directory between one of them and its base directory, such as
    `xdg-config/systemd`. A grant of a whole base directory (`home`,
    `xdg-config`, `xdg-data`, `~/.local`) is kept and reported as a broad
    grant instead (4.2).

  A dropped bus-name wildcard that covers the tray names leaves them in
  place, at most at the wildcard's policy: `org.kde.*=own` becomes
  `org.kde.StatusNotifierWatcher=talk` and
  `org.kde.StatusNotifierItem-2-1` to `-2-4` `=own`; `org.kde.*=talk`
  becomes the watcher alone. Qt, KStatusNotifierItem, Chromium, Electron
  and Avalonia name a tray item `org.kde.StatusNotifierItem-<pid>-<n>`,
  `<n>` counting the process's tray items from 1, and the app runs as PID 2
  in its sandbox, as under Flatpak. The proxy matches a wildcard only at a
  dot, so `org.kde.StatusNotifierItem-*` cannot be granted and the names
  are listed one by one.

  This is a denylist of known mechanisms, so it cannot be complete. Grants
  of the other names those desktop processes own on the same connection
  are narrowed at launch instead (4.9).
- **Why.** Each of these grants lets the app run code on the host, outside
  any sandbox. A package can claim a Flathub identity by naming its
  program after the entry's command (4.4), so whatever the database grants
  that identity would run on the host.
- **Risk.** Security: grants of other locations that a particular host
  program loads code from stay applied (4.2, 6.3). Breakage: apps lose
  features the Flathub build has, for example browser integration of
  password managers and GNOME extension managers. An app that granted its
  tray with `org.kde.*` keeps it only when the tray item comes from the
  app's first process and is among its first four. A tray item that
  another process registers, such as a helper the app starts, gets a
  different PID in its name and is refused. The kept names let the app
  pose as another sandboxed app's tray item of the same PID-based name;
  under Flatpak, `org.kde.*` allows the same.
- **Default.** Dropped. The wrapper's manifest
  (`nix-support/flatnix-manifest.json`) lists them as
  `escapeGrantsDropped`, and the report marks the app `CHECK`. The tray
  names kept are listed as `escapeTrayNamesKept`, with their own `CHECK`,
  and in the profile as `kept` of the wildcard's `match.dropped` entry.
- **Who is affected.** Counted on the database when the rules were added:
  82 apps lose a grant to the desktop-shell and compositor bus names and
  the main list of writable locations, and 60 more to the second list
  (native-messaging manifests, browser profiles, Steam's tree and others).
  This comes on top of the older Flatpak, container-socket and autostart,
  systemd and shell cases. Compositor IPC sockets: 2 apps grant Hyprland's
  (`xdg-run/hypr`, one read-only), none sway's, niri's or i3's. The loss
  matters only on Hyprland.
  [architecture.md §5.3](architecture.md#53-permission-merge-mkprofile)
  has both lists, with examples of affected apps. The report of your
  configuration lists the apps it affects.
- **How to decide.** Re-grant one only for a package you trust.
- **Recommended.** The default. For a tray icon that the kept names do not
  cover, grant only the tray item's name, for example
  `apps.<name>.permissions = [ "--own-name=org.kde.StatusNotifierItem-2-1" ]`
  ([troubleshooting.md](troubleshooting.md#an-app-fails-when-it-asks-for-a-bus-name)).
  Re-grant a whole namespace such as `--own-name=org.kde.*` only for a
  package you trust: it covers `org.kde.KWin`.
- **Evidence.** [architecture.md §5.3](architecture.md#53-permission-merge-mkprofile);
  [What a package can claim](flatpak-comparison.md#what-a-package-can-claim).
  Unit tests in `lib/tests/test_mkprofile.py` (`test_escape_grants`,
  `test_escape_grants_parent_directories`,
  `test_escape_grants_compositor_ipc`, `test_compositor_ipc_regrant`,
  `test_escape_grants_whole_database`,
  `test_escape_grants_keep_tray_names`,
  `test_flathub_escape_grants_cover_desktop_shells`). Check:
  `proxy-parity` (`tests/proxy_parity.py`: these drops, and the tray names
  kept from a dropped wildcard, are the only bus differences from Flatpak's
  proxy rules across the database, apart from 3.1 and 4.9; a dropped
  wildcard that does not leave its tray names fails the check).

### 4.4 App IDs that only the package chose

- **What.** A package names its own desktop and metainfo IDs. flatnix
  adopts a Flathub entry only when the package's program names or homepage
  corroborate it (4.11), and never takes a Flathub app's ID as a package's own ID. It never
  takes an own ID in the `org.freedesktop`, `org.a11y`, `org.mpris`,
  `org.gtk` or `org.flatnix` namespaces, or one above a Flathub ID. Nor
  does it take one whose subtree covers a desktop shell's or compositor's
  bus name, or that lies below one (`org.gnome.Shell`,
  `org.gnome.Shell.Foo`, `org.gnome.Mutter`, `org.kde.KWin`,
  `org.kde.plasmashell`; the list is `lib/data/escape-bus-names.json`,
  the one 4.3 uses). The package then gets its next own ID, or a
  synthesised `org.flatnix.<pname>` ID. `flatnix-run` refuses an older or
  hand-written profile with such an ID. Unmatched apps get the strict
  profile.
- **Why.** Flatpak ties an app ID to the remote that signed the app. A Nix
  package has no such binding, so its own claims need corroboration.
- **Risk.** The app may own (and so talk to) `<appId>.*` on the session
  bus. At launch, the ID is refused while another program owns a name
  below it, or while the bus would start a host service for one. The
  launcher finds the bus's service files where the bus does: the
  directories of the session bus configuration
  (`/usr/share/dbus-1/session.conf` or `/etc/dbus-1/session.conf` and
  what they include, on NixOS also the `services.dbus.packages`
  directories) and the standard ones, in the bus's order. A name below
  the ID that the bus can start but whose service file the launcher cannot
  find or read is refused too. The standard directories come from the
  launcher's environment (`XDG_DATA_DIRS`, `XDG_DATA_HOME`), not from the
  bus's (the systemd user manager's): if the two differ, the launcher can
  take a file for the one the bus uses when the bus uses another, and the
  bus's built-in data directory is taken to be `/usr/share`. A service that
  starts after the app, and that is not in the escape list, is not
  caught. Two unmatched packages
  with the same `pname` share one synthesised ID, its data and its portal
  permissions. Heuristic matches are never adopted.
- **Default.** As described; no switch. The launch-time checks fail
  closed: a session bus that takes the connection but does not complete it
  (authentication, `Hello`) or does not list its names (`ListNames`,
  `ListActivatableNames`) stops the launch. With no session bus to connect
  to (no address, no socket, nothing listening) the launch goes on without
  a session bus, so a bus that comes up later is out of the app's reach.
- **Who is affected.** Apps without a corroborated Flathub match; the
  report marks them `CHECK`. A package whose own ID lies at or below a
  desktop shell's name gets a synthesised ID, and so a new
  `~/.var/app/<id>`; such packages are desktop components, which 5.1
  normally leaves unsandboxed. A launch can be refused when the session
  bus is unresponsive, or when the host starts a name below the ID from a
  service file the launcher cannot read (or one an unreadable file or
  service directory earlier in the bus's order may shadow). An app
  launched while no session bus runs gets none for that run. The message
  names the bus name or the bus error.
- **How to decide.** Does an unmatched app hold data or portal permissions
  you rely on? Then give it a fixed ID.
- **Recommended.** An explicit `apps.<name>.appId` for unmatched apps you
  rely on. It also skips the launch-time bus checks, since the ID is then
  your choice.
- **Evidence.** [App IDs that only the package chose](flatpak-comparison.md#app-ids-that-only-the-package-chose);
  [architecture.md §5.2](architecture.md#52-app-id-resolution-per-group).
  Check: `vm-strict` ("a package-chosen app ID: foreign bus names below it
  are refused", including a name that only a `services.dbus.packages`
  directory provides). Unit tests: `lib/tests/test_mkprofile.py`
  (`test_own_id_not_over_or_under_escape_bus_names`),
  `launcher/src/profile_validate_tests.rs`
  (`own_ids_stay_clear_of_escape_bus_names`), `launcher/src/run/busconf.rs`
  (the configuration reader) and `launcher/src/run/portal_tests.rs` (a
  fake session bus: `launch_checks_fail_closed`,
  `bus_that_never_completes_the_handshake_refuses`,
  `launch_checks_without_a_bus`; the service-file order,
  `service_file_precedence`). `vm-strict` also checks that a launch with
  no session bus to connect to gets no bus.

### 4.5 Sharing `~/.var/app/<id>` with a real Flatpak of the same ID

- **What.** A flatnix app matched to a Flathub entry uses the Flathub app
  ID. It shares `~/.var/app/<appId>`, the per-app runtime directories and
  the portal permission store with an installed Flatpak of that ID. An ID
  that only the package claims (no corroborated match, no `appId` setting)
  is refused at launch while a Flatpak with that ID is installed. The
  `flatpak` shim sends `flatpak run <appId>` of such an ID to the real
  Flatpak.
- **Why.** The two have the same identity, so they share its data.
- **Risk.** Each side can read and change what the other wrote: a
  compromised flatnix build can affect the Flatpak's data, and the other
  way round. Permissions granted through portals to one apply to the
  other. The restrictions of Flatpak's override files for the ID apply to
  both. The document portal answers from the Flatpak's metadata (6.4).
  While the `flatpak` shim is off (3.5), the autostart entries and
  launchers that the portals write for the flatnix app start the Flatpak
  instead, with the Flatpak's permissions and the command and arguments
  the flatnix app chose. Those permissions can include grants that flatnix
  withholds (4.3). The shim binds these lines to the flatnix app; one
  installation per app, or another ID, removes the route, as it removes
  the shared data directory.
- **Default.** Shared for Flathub-matched apps and for an explicit `appId`
  that a Flatpak also uses. Each launch, `flatnix-run --show-permissions`,
  `--file-access` and `flatnix info` (and `flatpak info` through the shim)
  then print one warning on stderr that names the installation and what
  is shared. The output of `--show-permissions` itself is unchanged.
- **Who is affected.** Users who install the same app both through Nix and
  through Flatpak.
- **How to decide.** Install an app one way only. If you need both, give
  the flatnix one another ID with `apps.<name>.appId`. It then starts with
  an empty data directory. With an ID that Flathub does not know it gets
  the strict profile, so grant what it needs with
  `apps.<name>.permissions`.
- **Recommended.** One installation per app.
- **Evidence.** [Same app ID as an installed Flatpak](flatpak-comparison.md#same-app-id-as-an-installed-flatpak); the
  refusal and the warning are in `launcher/src/run/mod.rs`. Check:
  `vm-strict` ("an app ID of an installed Flatpak is refused"; "a
  Flathub-matched app next to an installed Flatpak of the same ID": it
  starts, uses the shared `~/.var/app/<id>` and warns once).
  `eval-flatpak-shim` checks the build warning that names DynamicLauncher
  apps while the shim is off. Unit tests:
  `launcher/tests/run_refusals_cli.rs`, `run_info_cli.rs` and
  `shim_cli.rs`. Open item in [`TODO.md`](../TODO.md): an isolation
  switch.

### 4.6 Flatpak override files: restrictions only, fail closed

- **What.** The launcher reads `flatpak override` and Flatseal files for
  the app ID, and the global one, at launch. Their restrictions apply,
  their grants do not. A conditional permission is narrowed by what it can
  evaluate to, not by how it is spelled: the override can drop conditions
  of the profile or make an unconditional grant conditional, but a
  condition the profile does not have is never adopted.
  `devices=!all;if:all:true;` over `if:all:!has-input-device` leaves `all`
  off, where Flatpak would grant it, and removing `fallback-x11` does not
  widen `x11`. The X11 policy (2.1) is applied before the override files
  as well as after them, so the files narrow what the launch would get
  without them: removing `wayland` does not turn the `fallback-x11` the
  policy made of a `runtimeOverrides` `x11` grant (4.7) back into `x11`.
  A broken file stops the launch (exit 125), as in Flatpak. An unreadable
  one also stops it, where Flatpak would ignore it.
- **Why.** An app with home access could write the user's override file
  and grant itself more.
- **Risk.** A launch can be refused because of a file you cannot fix
  without `flatpak override --reset` or root. Grants you made in Flatseal
  have no effect on flatnix apps. A file with grants, such as a global
  Flatseal theme grant (`filesystems=xdg-config/gtk-3.0:ro;`), adds one
  warning line to every launch of the apps it covers.
- **Default.** As described; no switch. Grants are not dropped silently:
  when the files ask for more than the launch gets, the launch prints one
  warning, `Flatpak overrides for <appId> grant <list>; flatnix applies
  only restrictions from these files, which an app that can write them may
  have changed: to grant on purpose, use apps.<name>.permissions`. The list
  names each permission, filesystem, persistent directory, bus name, USB
  query, generic policy value (`[Policy <subsystem>]`), `[X-DConf]` key and
  environment variable the files add, with at most ten entries and the
  number of the others. Environment and `[X-DConf]` values are not shown.
  Control characters, format characters such as bidirectional overrides,
  and other characters that are not graphic are escaped (`\u{202e}`), so
  the list shows what the file says. A filesystem grant that a broader grant
  of the launch already gives is not named: `home` and `~/` paths under
  `host`, `~/` paths under `home`, each at the broader grant's mode. An
  `xdg-*` grant is named even then, because where it points is only known
  at launch. `flatnix-run --show-permissions` lists them all after the
  permissions, as keyfile comments under
  `# Not applied: grants in Flatpak override files`, so that its output
  stays a keyfile.
- **Who is affected.** Users with Flatpak override files. Users with
  Flatseal grants see the warning on each launch until they move the grant
  into Nix or remove it from the file.
- **How to decide.** Keep override files readable, and make grants in Nix.
  A grant that the warning names and that you did not make came from an
  app that can write the file; do not copy it into Nix.
- **Recommended.** Check a restriction with
  `flatnix-run --show-permissions <appId>`, and make grants in
  `apps.<name>.permissions`. To silence the warning for a grant you want
  in Flatpak only, make it app-specific in Flatseal rather than global.
  That helps only when the Flatpak app has a different app ID from the
  flatnix app: when the same ID is installed both ways, its app-specific
  file applies to the flatnix app as well, and the warning stays.
- **Evidence.** [architecture.md §6.11](architecture.md#611-hardening-beyond-flatpak-all-).
  Tests in `launcher/tests/run_info_cli.rs`
  (`malformed_flatpak_override_fails_closed`,
  `flatpak_override_cannot_grant_through_a_conditional`,
  `flatpak_override_restriction_cannot_undo_the_x11_policy`,
  `flatpak_override_grants_are_named_not_applied`: the warning and the
  list for filesystem, bus-name, permission and environment grants, none
  for a file with restrictions only, exit 125 for a broken one;
  `flatpak_override_grants_warning_is_capped`: ten names and the number of
  the others in the warning, all of them in the list) and
  `launcher/src/context/tests.rs` (`ignored_grants_names_what_restrict_to_drops`,
  `ignored_grants_names_usb_a11y_policy_and_dconf`,
  `ignored_grants_escapes_format_characters`,
  `ignored_grants_skips_filesystems_a_broader_grant_gives`;
  `restrict_to_never_grants_*`: no
  permission bit is gained for any profile, override and outcome of the
  host conditions; `restrict_to_cannot_undo_the_x11_policy`: the same with
  runtime overrides and every X11 policy). Check: `vm-strict` ("Flatpak
  override files: restrictions apply, grants do not").

### 4.7 `runtimeOverrides` (experimental)

- **What.** With `runtimeOverrides = true` the launcher reads
  `flatpak override`-style files from `/etc/flatnix/overrides` and
  `$XDG_DATA_HOME/flatnix/overrides` at each launch. These can grant as
  well as restrict.
- **Why.** It lets you change an app's permissions without a rebuild, as
  `flatpak override` does. It is off by default because of the risk below.
- **Risk.** The user directory is hidden from every sandbox. But an app
  with read-write `home` or `xdg-data` can replace a parent directory and
  plant a file there that grants itself more at its next launch. This is
  no larger than the broad grant itself: with it the app can already write
  locations the host runs code from (4.2), such as shell start-up files
  under `home`, or `dbus-1/services`, `systemd/user` and `applications`
  under `xdg-data`.
  But grants from these files are made at launch, after the build, so they
  bypass the host-escape filter (4.3), the report and `warnBroadGrants`: a
  file can make grants that flatnix never takes from Flathub, such as
  write access to `xdg-config/autostart`, and nothing at build time shows
  them.
- **Default.** Off. When it is on, the report starts with
  `NOTE: runtimeOverrides is on: ...`: the files can grant at launch,
  including grants flatnix never takes from Flathub, the report shows the
  build-time permissions, and `flatnix-run --show-permissions <appId>`
  shows what a launch gets. Below the NOTE, a `CHECK` lists the wrapped
  apps whose read-write grants reach `$XDG_DATA_HOME/flatnix/overrides`
  (`home`, `host`, `host-root`, `~/.local`, `xdg-data`, `~/.local/share`,
  `xdg-data/flatnix` or its `overrides`, the same directories spelled as
  absolute paths in `/home/<user>`, `/var/home/<user>` or `/root`, the
  directories above them (`/home`, `/var/home`, `/var`), or a read-write
  `extraBinds` of one of them), since they can plant a file there.
  `report.json` has `runtimeOverrides` at the top level and
  `overrideDirGrants` per group. The `CHECK` cannot see a home directory
  outside these places, an `$XDG_DATA_HOME` other than
  `~/.local/share`, or a symlink that leads into the directory: these are
  only known on the running system. It covers sandboxed GUI apps. A CLI
  sandbox (`security.flatnix.cli`) with a read-write `binds` entry of one
  of these directories, or started with one of them as its project, can
  plant a file as well: the report's CLI section lists each `bind ... rw`.
- **Who is affected.** Only users who turn it on.
- **How to decide.** Turn it on only if no sandboxed app you distrust has
  read-write `home` or `xdg-data`. With it on, the report's `CHECK` lists
  those apps.
- **Recommended.** Leave it off. If you turn it on, narrow every app the
  `CHECK` lists that you do not trust (`apps.<name>.permissions = [
  "--nofilesystem=host" "--filesystem=home:ro" ]`, plus
  `--nofilesystem=host-root` for an app with `host-root`, or a narrower
  grant), do not give CLI sandboxes read-write binds of these
  directories, and check an app's effective permissions with
  `flatnix-run --show-permissions <appId>`.
- **Evidence.** [roadmap-v2.md §5](roadmap-v2.md) ("Limit of the mask").
  Check: `vm-strict` ("runtime overrides: user files apply, bad ones abort",
  "runtime overrides: a home app cannot see or write the directory");
  `report-runtime-overrides` (the NOTE and the `CHECK` with it on, neither
  with it off). Unit tests in `lib/tests/test_mkprofile.py`
  (`RuntimeOverridePlanters`).

### 4.8 Permission changes on update: shown, not prompted

- **What.** An app's permissions follow the vendored database and
  nixpkgs, so updating flatnix (a flake bump) can change them. flatnix
  shows the change instead of asking:
  - each generation records its sandboxes in a manifest, and activation
    prints the apps whose sandbox the new generation widens or narrows;
  - `flatnix-permissions-diff` compares any two generations;
  - an optional baseline (`permissionChanges.baseline`) warns, or fails
    the evaluation, when an app's Flathub permissions changed;
  - the optional `broadGrantsCheck = "error"` (4.2) fails the build of
    any app that gains a broad filesystem grant you have not
    acknowledged, however the builder found its app ID;
  - the report shows the database's generation date, and evaluation warns
    when it is more than `databaseMaxAgeDays` older than nixpkgs;
  - when Flathub renames an app (end-of-life rebase), `~/.var/app/<old>`
    moves to the new ID at the first launch, with a symlink left behind,
    unless a real Flatpak of the old ID is installed.
- **Why.** A declarative switch has no point at which to ask "Proceed?"
  as Flatpak does.
- **Risk.** The activation notice never stops a switch: an app can gain
  permissions if nobody reads it. The baseline covers only the Flathub
  layer of the apps it lists, not your own `apps.*` settings, new apps or
  flatnix's policy layers. `broadGrantsCheck` covers new apps too, but
  only broad filesystem grants: a new bus name, device or socket passes
  it. The manifest in `/etc` is world-readable, as
  are the profiles and the store. The age check needs a reference date: a
  non-flake nixpkgs evaluated purely gives none, and then nothing is
  checked. Two packages of one renamed app with different pinned IDs can
  end up sharing one data directory. An app that an update leaves
  unsandboxed (5.1, 5.6) drops out of the manifest: the notice and
  `flatnix-permissions-diff` show it as `removed`, and `--exit-code` does
  not count it. The report lists it. For 5.6 the report marks it `CHECK`,
  and evaluation warns when a package attribute is the cause.
- **Default.** `permissionChanges.onActivation = true` (a notice on every
  switch), no baseline, `broadGrantsCheck = "off"`,
  `databaseMaxAgeDays = 90`, migration on.
- **Who is affected.** Everybody who updates, and most of all
  configurations that update unattended (CI, auto-upgrade).
- **How to decide.** Do you read the activation output? If updates run
  unattended, set a baseline with `baselineCheck = "error"`, so that a
  Flathub permission change stops the update until someone reviews it.
  `broadGrantsCheck = "error"` stops it only for the most dangerous kind
  of change, a new broad filesystem grant, but for every app, also those
  you install later. If you pin flatnix on purpose,
  `databaseMaxAgeDays = null` turns off the age warning.
- **Recommended.** Keep the defaults and update the flatnix input together
  with nixpkgs. Before switching, compare with
  `nixos-rebuild build && flatnix-permissions-diff /run/current-system ./result`.
  For unattended updates, set `permissionChanges.baseline` with
  `baselineCheck = "error"`. If you review updates, also set
  `broadGrantsCheck = "error"` (4.2). To keep a renamed app's old ID and
  data, pin `apps.<name>.appId` to the old ID on every package that
  provides it.
- **Evidence.** [updates.md](updates.md) (§1 age, §2 permission changes,
  §3 end-of-life and data migration);
  [Distribution and lifecycle](flatpak-comparison.md#4-distribution-and-lifecycle)
  in the Flatpak comparison. Checks `eval-updates` and
  `permission-changes`; `launcher/src/permdiff.rs`,
  `launcher/tests/permissions_diff_cli.rs`, `launcher/src/run/appdata.rs`;
  `lib/tests/test_mkprofile.py` `UpdateTrust`. For `broadGrantsCheck`, the
  evidence listed under 4.2.

### 4.9 Grants of names that share a desktop shell's connection are narrowed

- **What.** Some desktop shells and compositors serve several well-known
  names on one D-Bus connection, including names that 4.3 never takes
  from Flathub. A session-bus `talk` or `own` grant of one of their other
  names is lowered to `see` plus call and signal rules for that service's
  own object paths. This covers gnome-shell with
  mutter, kwin_wayland, plasmashell and cinnamon with muffin, for example
  `org.gnome.Mutter.IdleMonitor`, `org.freedesktop.ScreenSaver` and
  `com.canonical.Unity` on Plasma, `org.freedesktop.Notifications` on
  Plasma and Cinnamon, `org.cinnamon.ScreenSaver` and
  `org.kde.kglobalaccel`. It applies whoever wrote the grant. The app's
  implicit `--own=<appId>.*` cannot be narrowed, so an app ID that covers
  one of these names, or lies below one of the shells' own names, is
  refused at launch. This is stricter than Flatpak, which passes the
  grant to the whole connection.
- **Why.** xdg-dbus-proxy applies talk rights per connection, not per
  name, so a grant of one name would cover the rest of the shell's
  connection. 4.3's filter only removes grants of the shell's own names,
  and only from Flathub.
- **Risk.** Security: the table lists known processes (versions read in
  architecture.md §6.7) and cannot be complete. Another shell, or a
  plugin that registers a name inside one of these processes, is not
  covered. Functionality: an app reaches only the service's objects, not
  other objects of the process. A grant of a wildcard above one of these
  names (`org.freedesktop.*`, `org.gtk.*`) is lowered as a whole and
  loses `talk` to every other name it covers, with a warning at launch.
  `own` of one of these names becomes `see`. An app whose ID covers one
  of these names (for example `org.kde.klipper`) does not start (exit
  status 126) until it gets another `apps.<name>.appId`.
- **Default.** On, for every app and whoever wrote the grant (Flathub,
  `apps.<name>.permissions`, override files), whichever process owns the
  name at run time.
- **Who is affected.** In the vendored database 494 apps have a grant
  that is narrowed, mostly `org.freedesktop.Notifications` (392) and
  `org.freedesktop.ScreenSaver` (115), then
  `org.gnome.Mutter.IdleMonitor` (30), `com.canonical.Unity` (17) and
  `org.cinnamon.ScreenSaver` (8). None has a wildcard above one of these
  names, and no Flathub app ID is refused. One app's `org.Cinnamon` grant
  is removed by 4.3. Notifications, idle inhibition, idle time, global
  shortcuts and the other services keep working, because their clients
  call the service's own objects. An app that used another interface of
  the shell through such a name stops working there (`AccessDenied`).
- **How to decide.** Keep the default. Grant the whole connection only
  to an app you trust as much as the shell itself, by granting the
  shell's own name, for example `apps.<name>.permissions = [
  "--talk-name=org.kde.plasmashell" ]`; this is a 4.3 host-escape grant.
  Replace a wildcard such as `org.freedesktop.*` with the names the app
  needs.
- **Recommended.** The default; no configuration.
- **Evidence.** [architecture.md §6.7](architecture.md#67-d-bus-proxy)
  (the table, with object paths and sources);
  `launcher/src/run/proxy.rs` `SHARED_CONNECTIONS` and its unit tests
  (`shared_connection_grants_reach_only_their_service`,
  `shared_connection_grants_keep_their_signals`,
  `shared_connection_explicit_and_unrelated_grants_unchanged`,
  `shared_connection_wildcards_lowered`, `shared_connection_table`,
  `app_id_covering_a_shared_connection_is_refused`); `vm-sockets`
  ("session bus: names on a desktop shell's connection reach only their
  objects": the launcher's proxy against a host process that owns such
  names on one connection, by the granted and by the unique name);
  `proxy-parity` accepts these narrowed grants, and no other change, as a
  difference from Flatpak's proxy rules. Runs
  of xdg-dbus-proxy 0.1.9 against the same kind of service also showed
  that the services' own signals still arrive and those of other objects
  do not.

### 4.10 Apps that Flathub rebased: the package's ID wins

- **What.** Flathub's `eolRebase` points an end-of-life app ID to another
  ID, both for renames and for apps that another program supersedes. A
  package that matches the old ID keeps it, with the old entry's
  permissions and `~/.var/app/<old>`; the report notes where Flathub
  points. A package that matches the new ID and itself declares the old
  one (metainfo `<replaces>` or `<provides>`, a launchable or a desktop
  file under the old name) is a rename: it gets the new ID, and its data
  in `~/.var/app/<old>` moves at its first launch. Pin either ID with
  `apps.<name>.appId`.
- **Why.** The database does not say whether a rebase is a rename. Taking
  the target would run a superseded program under its successor's ID,
  with the successor's permissions and data directory. A renamed app
  whose package still uses the old ID in its own code would lose its
  GApplication and MPRIS bus names, which the session-bus proxy allows
  only below the app ID.
- **Risk.** The old entry's permissions are frozen at end-of-life. When
  the program needs a grant that only the new entry has, the app misses
  it until it is added with `apps.<name>.permissions`; when the new entry
  dropped a grant, the app keeps it. A rename to a package version that
  does not declare its old ID moves no data: the app starts with an empty
  `~/.var/app/<new>`, and the old directory stays where it was.
- **Default.** As described; no switch.
- **Who is affected.** Packages whose Flathub match has an `eolRebase`;
  the report marks them `NOTE: Flathub moved <old> to <new>`. When a
  package update changes the ID, the permission-changes summary
  (4.8) lists it.
- **How to decide.** Is the new ID the same program, and does the package
  version you run use it? Then pin the new ID. A pinned ID does not move
  data, so move `~/.var/app/<old>` yourself if you want to keep it.
- **Recommended.** The default. Review the app's permissions when the
  report shows the note.
- **Evidence.** [updates.md §3](updates.md#3-end-of-life-apps-and-renamed-apps);
  `lib/mkprofile/flatnix_mkprofile/appid.py` `Database.eol_identity`;
  `lib/tests/test_mkprofile.py` `EolRebaseIdentity` (real database
  entries: superseded apps, renamed apps whose package still ships the old
  ID, a declared rename, and a successor that declares nothing).
  `launcher/src/run/appdata.rs` holds the migration tests. No VM test
  launches a rebased app.

### 4.11 A Flathub ID the package ships: what corroborates it

- **What.** A package that ships a Flathub app's desktop or metainfo ID
  gets that app's identity and Flathub permissions only when a second
  signal agrees (architecture.md §5.2, *Corroboration*). Either one of its
  program names is the app's command, a binary the desktop-ID index lists
  for it, or the last component of the ID, or its `meta.homepage` is the
  homepage Flathub lists for the app. Program names are compared without
  case, a leading `.`, wrapper and launcher suffixes, and word separators
  (`-`, `_`, `.`): `orca-slicer` is `OrcaSlicer`, `epic-games-launcher` is
  `EpicGamesLauncher`. A homepage alone, without the app's ID in the
  package, adopts nothing; it stays a candidate in the report.
- **Why.** The ID is the package's own claim. A program name that
  differs from the app's only in spelling, or a homepage that is the
  app's, shows that the package is that app. Without these, apps such as
  ProtonUp-Qt (`protonup-qt`, which ships `net.davidotek.pupgui2`) and
  OrcaSlicer got a synthesised ID and the strict profile instead of their
  Flathub permissions and `~/.var/app/<id>`.
- **Risk.** Both signals come from the package: its files and its Nix
  expression. A package can ship another app's desktop file and copy that
  app's homepage, and then gets its identity and Flathub permissions, as
  it already could by naming a program after the app's command.
  Corroboration only stops accidental matches: a plugin, a launcher or a
  fork that ships another app's desktop file under its own name and its
  own homepage. The grants that let an app run code on the host are never
  taken from Flathub (4.3), whatever the match.
- **Default.** As described; no switch.
- **Who is affected.** Packages that ship their Flathub ID while their
  programs are named after the project rather than the ID. They now get
  the Flathub entry, its permissions and its `~/.var/app/<id>`, where
  before they got `org.flatnix.<pname>` and the strict profile. Data in
  `~/.var/app/org.flatnix.<pname>` is not moved; copy it over if you
  used the app before.
- **How to decide.** Is the matched ID the app you installed? The report
  shows the ID and `method` for every group. Pin another ID, or the
  strict profile's synthesised one, with `apps.<name>.appId`.
- **Recommended.** The default.
- **Evidence.** `lib/mkprofile/flatnix_mkprofile/appid.py`
  `Database.corroborated`; `lib/tests/test_mkprofile.py`
  `test_corroboration_homepage_and_spelling` (another homepage, a
  homepage without the ID, near-miss names) and `RealPackageIdentity`
  (ProtonUp-Qt and OrcaSlicer with the real database). The app matrix
  (docs/app-matrix.md) checks the app IDs of the 100 most installed
  Flathub apps.

## 5. What stays unsandboxed

### 5.1 Desktop components, detected by package-controlled signals

- **What.** Bars, shells, launchers, notification daemons, lock screens and
  display tools stay unsandboxed. flatnix detects them without program
  names. A package is a desktop component when its programs carry client
  code of privileged Wayland protocols of at least two kinds (a library of
  another package counts for one kind at most). It is also one when it
  ships a user unit bound to `graphical-session.target` (other than the
  activation unit of one of its own D-Bus names), or a D-Bus service for a
  session-infrastructure name such as `org.freedesktop.Notifications`. The
  units and services must start the package's own programs.
- **Why.** These programs cannot work in a Flatpak-equivalent sandbox.
- **Risk.** The signals are declared by the package. Two interface names
  in a binary are easy to forge, so a malicious package can use them to
  stay unsandboxed. In the other direction, a component with only one
  protocol kind, or with protocols loaded at run time, is not detected: it
  is sandboxed and does not work until you exclude it.
- **Default.** `desktopComponents = "unsandboxed"`. The report lists every
  detected component with its evidence in the section
  `CHECK: Unsandboxed: desktop components`.
- **Who is affected.** Every configuration with desktop components, and
  anybody who installs packages from sources they do not trust.
- **How to decide.** Read the report's list after adding packages.
  `desktopComponents = "report-only"` sandboxes them all anyway;
  `extraPackagesToWrap` sandboxes one.
- **Recommended.** The default, with a look at the list. Use
  `extraPackagesToWrap` for a package that shows up there and should not.
  If you install packages from sources you do not fully trust (third-party
  flakes or overlays), set `desktopComponents = "report-only"` and list the
  components you use in `exclude`. A package then cannot become an
  unsandboxed desktop component by carrying these signals, and an update
  that adds signals to a package changes nothing. This covers desktop
  components only: system components (5.2) still stay unsandboxed, and
  `exclude` matches package names, so another package with the name of a
  listed component is left unsandboxed too. Inside NixOS the Home Manager
  module takes `desktopComponents` and `exclude` from the NixOS module; a
  standalone Home Manager configuration sets them itself. Permission
  changes on update are covered in 4.8.
- **Evidence.** [Desktop components](flatpak-comparison.md#desktop-components);
  [architecture.md §5.1.1](architecture.md#511-desktop-components). Check:
  `eval-desktop-components`. Unit tests in `lib/tests/test_mkprofile.py`
  (`test_package_opt_outs_report` for the section's `CHECK`).

### 5.2 System components

- **What.** A package that ships a session file, a portal backend, a system
  D-Bus service, a polkit action or a system unit that starts its own
  programs is not sandboxed.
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
- **Evidence.** [architecture.md §1, §5.1](architecture.md#51-what-gets-wrapped-classification);
  [`SECURITY.md`](../SECURITY.md) lists this as out of scope.

### 5.3 Launcher entries and `userLaunchers`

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
- **Evidence.** [Launcher entries](flatpak-comparison.md#launcher-entries);
  [architecture.md §5.1.2](architecture.md#512-launcher-only-packages).
  Unit tests in `lib/tests/test_mkprofile.py`.

### 5.4 Built-in excludes and `defaultPolicy`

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
- **Evidence.** [What is not sandboxed](../README.md#what-is-not-sandboxed)
  in the README; [Built-in excludes](configuration.md#built-in-excludes); [`SECURITY.md`](../SECURITY.md).

### 5.5 Imperative installs and raw store paths bypass flatnix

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
  install and on a machine you did not set up yourself.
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
  [Packages installed through other options](configuration.md#packages-installed-through-other-options);
  [Distribution and lifecycle](flatpak-comparison.md#4-distribution-and-lifecycle)
  in the Flatpak comparison.

### 5.6 Package attributes that skip wrapping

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
- **Evidence.** [architecture.md §5.1, §5.6](architecture.md#56-bundles-home-manager-and-opt-outs).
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

## 6. Host exposure

### 6.1 Host theming

- **What.** With `hostTheming` (on by default) every app can read, at every
  launch:
  - the GTK themes and KDE colour schemes of the system and of your Nix
    profiles;
  - `$XDG_DATA_HOME/themes`, `~/.themes` and `~/.icons`;
  - your `gtk-3.0` and `gtk-4.0` configuration (without `bookmarks` and
    `servers`) and `kdeglobals`;
  - the configuration and theme directories named like the selected Qt
    plugins.

  Qt apps also load the platform-theme and style plugins your environment
  selects, as code from your Nix profiles' store paths, and only when they
  are linked against the app's qtbase. Flatpak shows none of this without a
  `--filesystem` grant.
- **Why.** Sandboxed apps then look like the rest of your desktop: they use
  its themes and toolkit settings.
- **Risk.** This is read-only exposure that Flatpak does not have. What is
  in those files (theme names, colours, Qt tool configuration, which may
  contain paths) is visible to every app. Qt apps run plugin code that your
  environment, not the app's package, selects. Entries outside the store
  are opened without following links and bound by file descriptor. Links
  are followed only into the store or your theme directories, and nothing
  in `$XDG_RUNTIME_DIR` is mounted. An app that can write these locations
  (a `home` or `xdg-config` grant) can already change what your
  unsandboxed GTK and Qt apps load.
- **Default.** On.
- **Who is affected.** Every app. The report lists the apps with host
  theming on and off.
- **How to decide.** Turn it off where an app should see nothing of your
  desktop configuration.
- **Recommended.** The default. Set `apps.<name>.hostTheming = false` for
  the apps you distrust most, or `hostTheming = false` for Flatpak's
  behaviour.
- **Evidence.** [Theming](desktop-integration.md#theming);
  [architecture.md §6.13](architecture.md#613-host-theming-optionshosttheming-).
  Checks: `vm-theming` (what the sandbox sees with theming on and off, the
  host's `~/.var/app` unchanged), `vm-theming-qt`, `vm-cli` (no host
  theming in CLI sandboxes).

### 6.2 `filesystems=host` and `host-root`

- **What.** As in Flatpak, `host` and `host-root` bind the host's `/` at
  `/run/host/root`, and `host` implies `host-root`. Your runtime directory
  is part of that tree, with every socket in it: the raw session bus (and
  through it `org.freedesktop.Flatpak`, which runs host commands, and
  `org.freedesktop.systemd1`), the compositor's Wayland socket without the
  security context, the compositor's IPC socket (`$SWAYSOCK`,
  `$NIRI_SOCKET`, Hyprland's), PipeWire and PulseAudio. flatnix masks
  only its own and Flatpak's bookkeeping directories there, and `/nix`.
  `:ro` does not help: `connect()` works on a read-only bind, so
  `host:ro` reaches the same sockets. A writable `host` also covers your
  home directory with its shell start-up files.
- **Why.** flatnix applies Flathub's grants as Flatpak does (4.2), and
  dropping these would break the file managers, IDEs and other tools that
  use them. It does not mask the sockets under `/run/host/root` either.
  A mask is a list of known socket names and misses the next service.
  A writable `host` can change `~/.bashrc` anyway. What is left is to
  say so.
- **Risk.** An app with one of these grants, read-only included, is not
  meaningfully sandboxed: it can run commands on the host through the
  session bus or a compositor's IPC socket.
- **Default.** Applied as Flathub declares them. The report marks every
  group that keeps `host` or `host-root` in any mode, from Flathub, from
  `nix-overrides` or from `apps.<name>.permissions`, with
  `CHECK: not meaningfully sandboxed: <grant> reaches the raw session bus
  and the compositor, PipeWire and PulseAudio sockets in your runtime
  directory, even read-only`, and tells you to remove a grant you added
  or to revoke Flathub's with `--nofilesystem=`. The manifest and
  `report.json` list them as `hostGrants`. Flathub's grants are also in
  `broadGrants` (4.2), and grants you add are also listed as
  runtime-directory grants (6.3); their row shows this one `CHECK` for
  them, not three.
- **Who is affected.** In the database snapshot, 434 apps have `host` on
  x86_64: 375 read-write and 59 read-only. On aarch64 one more app has
  `host:ro`. None has `host-root` directly. Find
  yours with the report's `CHECK: not meaningfully sandboxed` lines or
  `hostGrants` in `report.json`.
- **How to decide.** Ask whether you would run the app unsandboxed. If
  not, replace the grant with the directories it needs. `host:ro` is no
  safer narrowing for this purpose.
- **Recommended.** `apps.<name>.permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ];`,
  with the directories the app needs in place of `xdg-documents`. Use
  `--nofilesystem=host-root` the same way for `host-root`. If the app also
  has a `home` grant, revoke it as well: `--nofilesystem=host` leaves it
  in place (4.2).
- **Evidence.** [`filesystems=host` and `host-root`](flatpak-comparison.md#filesystemshost-and-host-root);
  [architecture.md §7](architecture.md#7-parity-table-what-is-exact-and-what-is-different).
  The bind and its masks: `launcher/src/run/exports.rs` (`host_root`,
  unit test `host_root_masks_guarded_runtime_dirs`). Unit tests in
  `lib/tests/test_mkprofile.py` (`HostGrants`,
  `RuntimeDirGrants.test_host_grants`). Checks: `lib-tests` (the report of
  `gnome-text-editor`, whose Flathub entry has `host`) and
  `report-user-home-grants` (`host-root:ro` added by the configuration).

### 6.3 Grants you add: writable home and runtime-directory grants

- **What.** flatnix applies every grant you add. A writable grant into your
  home lets the app change files that unsandboxed programs load: scripts on
  `PATH`, plugins, extensions, configuration. A grant into
  `$XDG_RUNTIME_DIR` reaches host services' sockets, also when read-only,
  because `connect()` works on a read-only bind. A compositor's IPC socket
  (`$NIRI_SOCKET`, `$SWAYSOCK`, Hyprland's) can start programs outside any
  sandbox. Flathub's own narrow grants of such locations are applied too.
- **Why.** Your configuration is trusted.
- **Risk.** A way out of the sandbox, under Flatpak as under flatnix.
- **Default.** Applied. The report marks with a `CHECK` every writable home
  grant and every runtime-directory grant that your
  `apps.<name>.permissions` or `extraBinds` add (`userHomeGrants` and
  `runtimeDirGrants` in `report.json`). Absolute paths under `/home`,
  `/root` and `/var/home`, and `/var` itself, count as home grants,
  whoever's home they are in; `/homework` does not. `host` and `host-root` count as runtime-directory grants in
  any mode, because they carry the runtime directory under
  `/run/host/root` (6.2); their row shows the `CHECK: not meaningfully
  sandboxed` of 6.2 in place of the home and runtime-directory lines.
  `extraBinds` refuses the sources `/`, `/run` and `/run/user`: they hold
  the runtime directory with the bookkeeping directories that `host`
  masks and a bind does not. A compositor IPC socket (4.3) gets its own
  `CHECK: compositor IPC socket: runs programs outside any sandbox`.
  Flathub's own grants of compositor IPC sockets are dropped (4.3); its
  other narrow runtime-directory grants, such as `xdg-run/pipewire-0`, are
  applied without a mark.
- **Who is affected.** Configurations that add such grants.
- **How to decide.** Prefer read-only grants or the file chooser, and grant
  the narrowest directory. For the runtime directory, `:ro` changes
  nothing, and `host:ro` is no safe narrowing of `host` (6.2).
- **Recommended.** Never grant a directory an unsandboxed program loads
  code or settings from, or one on your `PATH`. Never grant a compositor
  IPC socket.
- **Evidence.** [Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs);
  [Gamescope](apps.md#gamescope). Check: `report-user-home-grants`
  (absolute home paths, an `extraBinds` source under `/home`,
  `host-root:ro`, `xdg-run/hypr`). Unit tests in
  `lib/tests/test_mkprofile.py` (`UserHomeGrants`, `RuntimeDirGrants`,
  `HostGrants.test_report_user_added`; the refused `extraBinds` sources in
  `test_bind_and_fs_canonicalization`).

### 6.4 The document portal asks the installed Flatpak

- **What.** For FileChooser exports, xdg-desktop-portal asks the installed
  Flatpak with the same app ID for its file access, not flatnix. Without
  such a Flatpak, the `flatpak` shim answers `flatpak info --file-access`
  from the flatnix profile, when the shim is the `flatpak` the portal
  runs.
- **Why.** xdg-desktop-portal makes this check, not flatnix. The shim
  leaves an app ID that is also an installed Flatpak to the real flatpak,
  as it does for `flatpak run`.
- **Risk.** With a broader Flathub copy installed, the portal may return a
  host path that the flatnix sandbox cannot open. It never happens the
  other way round. When the shim answers, a wrong answer has the same
  effect at worst: the answer grants nothing, and it comes from the
  export code a launch uses (`run/info.rs`).
- **Default.** No switch.
- **Who is affected.** Only users with the same app installed as a Flatpak
  (4.5).
- **How to decide.** Install an app one way only.
- **Recommended.** One installation per app.
- **Evidence.** [The document portal asks the installed Flatpak](flatpak-comparison.md#the-document-portal-asks-the-installed-flatpak).
  A positive answer only makes the portal return the host path instead of
  a document (`XDP:document-portal/document-portal.c`
  `app_has_file_access`). The shim's answer: `launcher/tests/shim_cli.rs`.
  Open item in [`TODO.md`](../TODO.md): "Document portal file access".

## 7. FHS mode and Steam

### 7.1 FHS packages: their own sandbox options are not applied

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
- **Evidence.** [buildFHSEnv packages](apps.md#buildfhsenv-packages);
  [architecture.md §5.10, §6.14](architecture.md#510-fhs-mode-buildfhsenv-packages);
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

### 7.2 Steam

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
    sandbox (1.2); the report says `CHECK: X11 + network: abstract-socket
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
  is untested.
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
- **Evidence.** [Steam](apps.md#steam);
  [spawn.md §5.12, §7](spawn.md); the Flathub entry in
  `db/flathub-permissions.json`. Check: `vm-steam-fhs` (the `devel`,
  `multiarch`, `bluetooth` and `per-app-dev-shm` features, `devices=all`
  and the `devel-multiarch-bluetooth` filter in effect). `landlock.rs`
  unit tests (X11 with the network gives the signal scope only). Only the
  offline bootstrap is tested. The client update, login, games, Proton, a
  host library through the `steamapps` grant and `--disallow=devel` are
  not; see the manual checklist in
  [`tests/vm/README.md`](../tests/vm/README.md).

### 7.3 Apps already sandboxed by another bubblewrap wrapper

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
  plain package ([From nixpak or nix-bwrapper](migrating.md#from-nixpak-or-nix-bwrapper)).
- **Evidence.** `lib/mkprofile/flatnix_mkprofile/wrap.py`
  (`bwrap_launcher`, `check_group_policy`); unit tests `OtherBubblewrap`
  (`test_detection_never_unsandboxes`); lib checks `other-bubblewrap` and
  `other-bubblewrap-wrapped`. Check: `vm-compat` (the detected package
  stays wrapped and its own bubblewrap does not start; with
  `enable = false` it runs in its own sandbox only).

## 8. CLI sandboxes

CLI sandboxes are opt-in sandboxes for command-line tools and coding
agents (`security.flatnix.cli.<name>`). The design and threat model are in
[cli-sandbox.md](cli-sandbox.md), the decisions in its
[§7](cli-sandbox.md#7-decisions-and-trade-offs).

### 8.1 The project is writable: `protectHostExecuted`

- **What.** The project directory is read-write. Some host programs run or
  obey project files by themselves: git's repository configuration,
  hooks and `commondir`, direnv's `.envrc` and `.direnv`.
  `protectHostExecuted` makes the well-known ones read-only when they exist
  at launch, at the project root and in up to 32 directories directly
  below it. When the sandbox exits, the launcher reports the ones that
  were missing at launch and appeared while the tool ran.
- **Why.** flatnix contains no knowledge of specific tools, and this
  built-in list is the one exception. It is allowed because these files
  are conventions of security-critical programs on the host, which the
  sandbox exists to protect, not configuration of the sandboxed tool.
  Missing paths are not masked: a mask leaves a mount point in the project
  on the host (an empty `.git` or `.envrc`), which changes how git and
  direnv see it.
- **Risk.** It is defence in depth, not a boundary. It does not protect:
  - paths missing at launch: the tool can create `.envrc`, a whole new
    `.git`, or `.git/commondir`, which makes git load the configuration
    and hooks of a directory the tool made. They are reported at exit, but
    a host program can run them before (a git-aware prompt in another
    terminal), and a launcher killed with `SIGKILL` reports nothing;
  - other files the tool adds: a nested repository recorded as a gitlink
    in the index (a plain `git status` then runs git in it, with its
    configuration), a `config.worktree` (when `extensions.worktreeConfig`
    is on), a half-finished rebase with `exec` lines;
  - the existing `commondir` of a linked worktree,
    `.git/worktrees/<name>/commondir`: a worktree outside the project then
    runs the configuration of a directory the tool made;
  - submodules' git directories (`.git/modules/*`) and their `.git` files
    inside a superproject;
  - repositories two or more levels below the root, and all of them when
    more than 32 directories below the root have something to protect
    (then the launcher prints a notice);
  - a directory below the root that the tool turns into a bare repository
    (`HEAD`, `objects`, `refs`, `config`, no `.git`): it is neither
    protected nor reported at exit, because the launcher looks for the
    names on the list only;
  - git directories inside the project that a `.git` file points to.

  The tool can read every project file, including untracked secrets, and
  with `network` send it anywhere. Commands that change the repository's
  configuration fail inside the sandbox, at the root and in the
  repositories directly below it, and setting an upstream fails quietly.
  The covered directories directly below the root are mount points: the
  tool cannot rename or delete them, and renaming a file between two of
  them, or between one of them and the rest of the project, fails with
  `EXDEV`. `git mv web/x api/x` fails inside the sandbox; `mv` copies
  instead. A symbolic link at one of the paths refuses the launch, at the
  root and one level down (`svc/.envrc -> ../.envrc`). A tool can create
  more than 32 directories with `.git` or `.envrc` below the root, so that
  later sessions cover none of them; the launcher then names them at every
  launch, and changes to their existing files are not reported at exit
  (the check covers paths that appear). A project root that cannot be
  listed (a tool can `chmod` it) refuses the launch, and at exit the
  launcher says that it could not list it.
- **Default.** `.git/config`, `.git/config.worktree`, `.git/hooks`,
  `.git/commondir`, `.envrc`, `.direnv`, at the root and in up to 32
  directories directly below it that have `.git`, `.envrc` or `.direnv`.
  The check at exit is always on while the list is not empty. Mercurial is
  not on the list.
- **Who is affected.** Every CLI sandbox. Tools started in a directory of
  checkouts cannot change those checkouts' git configuration. Tools
  started in a monorepo whose top-level directories have `.git`, `.envrc`
  or `.direnv` cannot move files between those directories with `git mv`,
  and a monorepo whose top-level directories link their `.envrc` to the
  root's does not start.
- **How to decide.** Add every file your host runs or loads from your
  projects to `projectReadOnly`. A missing `projectReadOnly` path is
  masked: bubblewrap leaves an empty directory at that path in the project
  on the host, so list only paths whose projects you want to carry it.
  Start the tool inside the repository you work on, not in a directory of
  checkouts. If `git mv` across top-level directories or `.envrc` links
  in them matter more than their protection, start the tool in the
  directory you work on, or set `protectHostExecuted = [ ]` for that entry
  and list the root's paths in `projectReadOnly`. If direnv's whitelist
  (`prefix` or `exact` in `direnv.toml`) covers a directory, a new
  `.envrc` there runs on the next `cd` without `direnv allow`: do not
  whitelist directories where sandboxed tools run.
- **Recommended.** Keep the default list and add `projectReadOnly` entries
  for your own hooks and tools. Read the lines the launcher prints at exit.
  Before you run git on the host after a session, run it inside a
  separate review entry without network, whose home is per project, so
  that code planted in one project cannot persist in that entry's home:

  ```nix
  security.flatnix.cli.review = {
    extraPackages = [ pkgs.git ];
    homePerProject = true;
  };
  ```

  Then run `flatnix-shell -s review -- git status` in the project. Do
  not use the tool's own entry for this: it usually has network and
  shares the tool's home.
- **Evidence.** [Files your host runs by itself](cli-sandbox.md#files-your-host-runs-by-itself-protecthostexecuted);
  [cli-sandbox.md §4.3, §5.4, §9](cli-sandbox.md); the list and its
  reasons in `lib/cli-host-executed.nix`. Checks: `launcher` unit tests
  `below_root_protection`, `below_root_cap`,
  `below_root_cap_root_has_all`, `below_root_non_utf8_root_repository`,
  `unprotected_below_notice`, `unreadable_root_refuses`,
  `refusal_messages_escape_names`, `notices_escape_names`,
  `session_watch`, `session_watch_fails_closed`,
  `session_watch_unreadable_root`, `session_watch_replaced_directory`
  (`launcher/src/run/cli.rs`); `vm-cli`
  ("protectHostExecuted: worktree and submodule in the project, missing
  paths, turned off", "protectHostExecuted: paths that appear while the
  tool runs are reported at exit", "projectReadOnly", "a planted link
  cannot choose the next project").

### 8.2 `allowNixDaemon`

- **What.** Binds a Nix daemon socket, the host's readable Nix
  configuration and the whole `/nix/store`, and puts Nix on `PATH`. By
  default (`nixDaemonTrust = "untrusted"`) the socket belongs to a proxy
  that the launcher starts for each launch: `nix daemon --force-untrusted`
  from the entry's Nix package, in a bubblewrap sandbox of its own, with a
  clean environment and the host's Nix configuration only (never the
  user's). The proxy treats the tool as
  an untrusted client and forwards its requests to the host's daemon. With
  `nixDaemonTrust = "inherit"` the sandbox gets the host daemon's socket
  directly, and the tool has your own trust.
- **Why.** Some tools must run `nix`. The option is off by default because
  of the risks below. The proxy exists because many users are in
  `trusted-users` (for remote deployment or extra caches), and a tool that
  connects with their trust is equivalent to root.
- **Risk.** The tool can build and realise arbitrary derivations, read the
  whole store and fill the disk. Without `network`, the daemon still
  downloads on its behalf. Through the proxy, the tool cannot pass
  restricted settings (`sandbox`, `builders`, substituters other than
  the host's `substituters` and `trusted-substituters`, and others),
  import paths without a trusted signature, or build input-addressed
  derivations directly, even if you are a trusted user. Two risks stay
  with the proxy:
  - with `nix.settings.sandbox = "relaxed"`, the daemon honours
    `__noChroot` for any client, untrusted ones included, and with
    `false` it builds everything unsandboxed;
  - fixed-output builds run in the host's network namespace, so the tool
    reaches loopback services and abstract sockets and reads their answers
    in the build log.

  With `"inherit"`, or when the proxy is unavailable, a trusted user gives
  the tool root-equivalent access. The proxy is one more process per
  launch. It parses the tool's requests outside the tool's sandbox, but
  runs the same daemon code that already parses them as root, inside a
  sandbox that has only the store, the host's readable Nix configuration,
  the host daemon's socket and its own socket, and that cannot create
  further user namespaces. It has no seccomp filter of its own. The
  proxy needs Nix's experimental feature
  `daemon-trust-override`, which may change between Nix versions and which
  other implementations may lack. The wrapper build checks it: it runs the
  handshake against `nix daemon --stdio --force-untrusted` and expects the
  answer "not trusted". If that Nix refuses the command or answers
  otherwise, the sandbox gets the host's socket directly and the build log
  says so; a check that hangs, crashes or cannot run the Nix package on
  the build machine fails the build instead. The
  report, made from the configuration, still reads "untrusted client if
  Nix supports it" for such an entry. A proxy that does not start, or that
  answers anything other than "not trusted", stops the launch instead.
  The proxy passes the settings of `/etc/nix` to the daemon as a trusted
  client: this assumes that the daemon runs with that configuration, as
  on NixOS.
- **Default.** Off. When on, `nixDaemonTrust = "untrusted"`. The module
  warns for every entry. It also warns for an entry without `network`,
  for a Nix sandbox setting other than `true`, and for a non-root trusted
  user when an entry uses `"inherit"`. The NixOS module reads
  `trusted-users`, `extra-trusted-users` and `sandbox` (with its other
  names `build-use-sandbox` and `build-use-chroot`) from `nix.settings`
  and `nix.extraOptions`, and names the `include` lines it cannot read.
  When the sandbox uses the host's socket directly, the launcher asks
  the daemon at each launch whether you are trusted and, if so, prints
  `allowNixDaemon: you are a trusted Nix user; this tool has
  root-equivalent access through the daemon`. This covers Home Manager
  and hosts other than NixOS, whose daemon settings the module cannot see.
  The report marks the entry `CHECK`.
- **Who is affected.** CLI sandboxes with `allowNixDaemon = true`. Tools
  that need a trusted client inside the sandbox stop working with the
  default: copying unsigned paths into the store, `--option substituters`
  or `builders`, and other trusted settings. The most common case is a
  flake whose `nixConfig` sets `extra-substituters` and
  `extra-trusted-public-keys` (a Cachix cache, accepted with
  `accept-flake-config`): through the proxy the daemon ignores them, and
  Nix builds from source what it would have downloaded. Add such caches
  to the host's `nix.settings.substituters` (or `trusted-substituters`)
  and `trusted-public-keys` instead. Commands that build from a
  derivation file, realise or substitute work as before.
- **How to decide.** Turn the option on only for tools that must run
  `nix`. Keep the default trust unless the tool needs one of the trusted
  operations above. Use `"inherit"` only when you are not a trusted user,
  or when you accept that the tool is equivalent to root.
- **Recommended.** `nixDaemonTrust = "untrusted"` (the default),
  `nix.settings.sandbox = true`, no unauthenticated services on loopback,
  and a Nix package that passes the build check (the launch then shows no
  trusted-user warning).

  ```nix
  nix.settings.sandbox = true;
  security.flatnix.cli.agent = {
    package = pkgs.my-agent;
    allowNixDaemon = true;
    # nixDaemonTrust = "untrusted";  # the default
  };
  ```
- **Evidence.** `launcher/src/run/nixdaemon.rs` (proxy, handshake, the
  choice between proxy and host socket, unit tests),
  `launcher/tests/run_refusals_cli.rs` (the dry run binds the proxy's
  socket directory, not the host's), the build check in
  `lib/mkprofile/flatnix_mkprofile/wrapcli.py`
  (`NixDaemonTrust` unit tests, and `lib-tests` with the pinned Nix),
  warnings in `modules/cli.nix` and `modules/nixos.nix` (`eval-cli`);
  [cli-sandbox.md §5.9](cli-sandbox.md). Check: `vm-cli-grants`
  ("allowNixDaemon": a trusted user's tool reports `trusted: false` in
  `nix store info` and the proxy ends with the sandbox; "allowNixDaemon,
  nixDaemonTrust = inherit": `trusted: true` and the launch warning).

### 8.3 Other cli grants

| Grant | Default | Risk |
|---|---|---|
| `network` | off | the host network namespace: anything reachable, loopback services included. Where Landlock is not used, also the host's abstract sockets, the X server's among them: with an X server that accepts local clients without a cookie that is X11 access to your desktop without any X11 grant. The launcher warns at each launch then (1.2). On a host whose kernel has Landlock, set `cli.<name>.landlock = "require"` for networked agents |
| `landlock` | `null`: the global `landlock` | `"off"` leaves a networked entry with the host's abstract sockets, without a launch warning; the report marks it `CHECK` (1.2) |
| `allowSshAgent` | off | every key in your agent can be used, for any host, while the tool runs: to authenticate and to sign, for example git commits and tags. The report marks it `CHECK` |
| `portals` | off | a session bus filtered to the desktop portals |
| `allowUserNamespaces` | off | the flatnix-only `userns` seccomp variant: namespaces, `chroot` and the mount calls a nested bubblewrap needs; more kernel attack surface than the GUI option (1.1). Packet filter configuration stays refused (`NETLINK_NETFILTER`, the x_tables socket options; not with `multiarch`), and so does io_uring (`ENOSYS`), so a tool that sets up a firewall in its own network namespace fails at that step and one that needs io_uring fails. Prefer turning the tool's own sandbox off |
| `binds`, `inheritPath`, `permissions` | none | what you grant. The main risk is code the host later runs from a read-write bind: a host program that runs or loads files from it (hooks, plugins, a settings file that defines commands) runs what the tool wrote ([cli-sandbox.md §4.3](cli-sandbox.md#43-residual-host-escape-code-you-run-later)); `readOnly` covers only the paths it names. A bound configuration file is readable with any token in it. Binds of the runtime directory, of a path in it or of a directory above it (`/run`, `/run/user`) and of `/nix` are refused, and so are binds at, under or above the paths `extraBinds` refuses (`/run/dbus`, `/run/systemd`, `/run/flatpak`, `/proc`, `/nix/var`, `/tmp/.X11-unix`; so also `/tmp`), of your home or above it, and of `~/.var`. The report marks the SSH agent socket and the network with `landlock = "off"`, whether an option or `permissions` grants them, and marks read-write binds into a home directory, host-escape grants (in `permissions` or as binds), runtime-directory grants in `permissions`, writable home grants in `permissions` (also as absolute paths such as `/home/<user>/…`), and user namespaces together with a socket of a service that identifies its clients by `/.flatpak-info`, each with a `CHECK` |

The report's `CHECK` lines for `binds` and `permissions` come from the
same generic classifiers as the GUI report's (4.3, 6.3); they name the
grant, not a tool. Review each one: keep binds into your home read-only
where the tool only reads, and drop a host-escape grant unless the tool
needs to run code on the host.

Evidence: [Using CLI sandboxes](cli-sandbox.md#using-cli-sandboxes),
[the report](cli-sandbox.md#report). Checks: `eval-cli`,
`vm-cli-grants` (with `allowUserNamespaces`: a nested bubblewrap, also
with `--unshare-net`, runs; `NETLINK_NETFILTER` and
`IPT_SO_SET_REPLACE` are refused in the tool's own network namespace, and
`io_uring_setup` fails with `ENOSYS`), `seccomp-behaviour`,
`vm-cli` (the report's `CHECK` for a read-write bind and for the SSH
agent), `test_report_checks`, `test_cli_report` and
`test_bind_source_above_runtime_dir`, `test_bind_source_refused_like_extra_binds`
and `test_report_checks_from_merged_grants` in `lib/tests/test_mkprofile.py`,
`user_binds`, `bind_sources_refused_like_extra_binds` and
`user_bind_refuses_before_create` in `launcher/src/run/cli.rs` (binds of
the runtime directory, above it, of `/nix` and of the `extraBinds`
refused paths refused, before `create`), `eval-cli` (the same at
evaluation), and for `network` without Landlock the checks in 1.2.

### 8.4 An unsandboxed copy earlier on `PATH`

- **What.** NixOS installs `cli.<name>` wrappers into the system profile
  with high priority, which wins only inside that profile. Home Manager
  installs its `cli.<name>` wrappers into `home.packages` the same way.
- **Why.** A package's priority only orders packages within one profile.
  The order of profiles on `PATH` is set by the session, not by flatnix.
- **Risk.** A copy of the same tool that comes first on `PATH` runs
  unsandboxed:
  - a per-user profile (`users.users.<name>.packages`, Home Manager's
    `home.packages`) or `~/.nix-profile` (`nix profile install`), which
    come before the system profile;
  - `~/.local/bin`;
  - `nix run`, `nix shell` and dev shells (`nix develop`, `devShells`),
    which put the unwrapped tool first on `PATH`;
  - with Home Manager's `useUserPackages`, `users.users.<name>.packages`
    next to a Home Manager cli wrapper: both are merged into one per-user
    profile at the same priority, and either can win.

  A copy bundled elsewhere, such as an editor extension that ships its own
  binary of the tool, runs unsandboxed whatever `PATH` says.
- **Default.** The NixOS module warns at evaluation time when
  `users.users.<name>.packages`, or `home-manager.users.<name>.home.packages`
  with the Home Manager NixOS module, holds a copy of a cli entry's
  package, and when with `useUserPackages` `users.users.<name>.packages`
  holds a copy of a Home Manager cli entry's package. A copy matches by
  `lib.getName` or `meta.mainProgram`, or by a name in the entry's
  `programs`. The warning names the entry, the copy, the profile and the
  user. A copy in the wrapper's own profile does not warn: there the
  wrapper's priority wins. `flatnix check` reports a copy earlier on `PATH`
  for the user who runs it, which covers `~/.nix-profile`, `~/.local/bin`
  and the shell it runs in.
- **Who is affected.** Users who also have the tool installed outside the
  CLI sandbox entry, or who start it from a dev shell or an editor.
- **How to decide.** Check where else the tool is installed for each user,
  and how your editor and dev shells start it.
- **Recommended.** Install the tool only through the CLI sandbox entry, or
  use the Home Manager `cli` option for that user, and remove the copies
  the warning or `flatnix check` names. Do not add the tool to a dev
  shell's packages.
- **Evidence.** [An unsandboxed copy earlier on `PATH`](cli-sandbox.md#an-unsandboxed-copy-earlier-on-path)
  in the CLI sandbox guide. The high priority is asserted in
  `lib/tests/default.nix` ("cli: not a hiPrio wrapper"). `eval-cli` (a
  copy in `users.users.alice.packages` warns, also when it matches only
  by `meta.mainProgram` or by the entry's `programs`; a copy in the system
  profile, a copy next to the cli wrapper in the same list, another
  package and no copy do not),
  `eval-home-manager-guards` (a NixOS entry with a copy in Home Manager's
  `home.packages` and a Home Manager entry with a copy in
  `users.users.alice.packages` warn; a Home Manager entry with the copy in
  its own `home.packages` does not) and `launcher/tests/flatnix_check_cli.rs`.
  Not covered: `nix run`, `nix shell`, dev shells and bundled copies are
  not visible at evaluation time.

## 9. Smaller trade-offs

These change behaviour more than risk. Each is documented where it is
implemented. Gaps that are not a choice (dconf binds, paths the tests do
not exercise) are listed under [Known gaps](../README.md#known-gaps) in the
README.

| What | Risk or cost | Default | Who is affected, how to choose | Recommended | Evidence |
|---|---|---|---|---|---|
| Export sanitisation: Flatpak's desktop-entry, action and D-Bus key allowlists, MIME rewriting, search providers disabled, KRunner filter. The other launch points (KDE service menus, file-manager actions, contractor files, kglobalaccel components) are key-filtered per format and fail closed: every such file of the package is checked (a link into another store path, any case of the suffix, every `*.desktop` and `*.protocol` file below `share/kservices5` at any depth, a file whose action starts a passthrough member's program), only actions that start the app stay, a file with none left is removed, and a kglobalaccel component must be named after the app ID or one of its desktop IDs | apps lose features that need dropped keys; service-menu and file-manager actions that run another program than the app are removed, and file-manager menus (`Type=Menu`) with them; KF5 service files in `share/kservices5` that are no service menu starting the app (KParts, KCMs, KIO worker descriptions, whose library KF5 programs load) are not exported, since whether KConfig reads a file there as a service menu depends on escapes and whitespace flatnix does not try to match; kglobalaccel components lose their default shortcut, and a component under another name is removed (otherwise it would receive the shortcuts the user gave the app of that name) | on | see the table in architecture.md §5.4.1; `match.dropped` in the report names every removed file and action; no switch, `exclude` gives up the sandbox | keep the default | [architecture.md §5.4.1](architecture.md#541-export-sanitisation-flatpaks-export-rules); lib checks `export-sanitisation`, `extra-launch-points`; `ExportPlan` and `LaunchDiscovery` unit tests |
| Links out of the store: in a sandboxed package's `bin/`, `sbin/`, `etc/`, `lib/` and `share/`, at any depth, every symlink that leaves the store on any hop is removed from the wrapper, a directory link with its contents. Links are resolved as the kernel resolves them (each link followed before the `..` after it), so a link through another link of the package that leads out of the store counts; a link loop counts as leaving | what such a link points at is chosen after the build, by the host or by the app itself (it may write `$XDG_RUNTIME_DIR/app/<appId>`), and host programs would read it with none of the export sanitising: a service-menu or autostart directory, a program on `PATH`. The cost: a package that links one of these paths to `/run`, `/etc` or `/var` lacks that link in your profile; the app itself runs from its store paths and keeps it | on | packages that ship such links (rare among GUI apps); `match.dropped` and the manifest's `exports` name each removed link. If a host program needs one, create the link in your own configuration, or `exclude` the package (it then runs unsandboxed) | keep the default | [architecture.md §5.4](architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart); lib check `export-links-outside-store`; `LaunchDiscovery.test_links_outside_the_store_are_removed`, `test_links_are_followed_before_dotdot`, `test_links_at_any_depth_and_in_loops` |
| User units: directives outside an allowlist (`Environment=`, `EnvironmentFile=` and others) removed; drop-ins for foreign units removed; socket paths removed | an app unit loses an environment variable or a path socket | on | set variables with `--env=`; define a needed socket unit yourself | keep the default | [architecture.md §5.4](architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart) |
| Code that host programs load is not exported: shell start-up and completion scripts; Qt, GTK, GIO-module, GStreamer and audio plugin directories (LADSPA, LV2, DSSI, VST, VST3, LXVST, CLAP); Mozilla plugins and PKCS#11 modules, p11-kit modules; Nautilus and GNOME Shell extensions; IBus components; systemd user generators and `environment.d`; Plasma `env` and `shutdown` scripts; Vulkan layers and drivers (`share/vulkan/{implicit_layer.d,explicit_layer.d,icd.d}`, `etc/xdg/vulkan`); KWin scripts and effects (`share/kwin`, `share/kwin-wayland`, `share/kwin-x11`) and Plasma packages (`share/plasma`); OpenXR API layers (`share/openxr/1/api_layers`, `etc/xdg/openxr`); Nemo actions, search helpers and extensions (`share/nemo`, `share/nemo-python`, `lib/nemo`); Cinnamon applets, desklets and extensions (`share/cinnamon`). Files linked from a store path no group claims (an app joined with a plugin package by `symlinkJoin`) count as the package's own and are removed too | packages lose shell completions, plugins, Vulkan and OpenXR layers and drivers, KWin scripts, Plasma widgets, Nemo actions and Cinnamon applets for host programs; the app itself keeps them | on | packages that ship such files for other programs (a Vulkan overlay layer, a KWin script, a Plasma widget, a Nemo action), also through a joined plugin package (for example a capture layer joined into a wrapped OBS Studio: install the layer as its own package for host programs); the manifest's `swept` names each removed tree. If a host program needs them, `exclude` the package (it then runs unsandboxed) | keep the default | [architecture.md §5.4](architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart); lib checks `host-code-removed`, `export-sanitisation`; `LaunchDiscovery.test_host_loaded_files_of_an_unclaimed_store_path`, `test_host_loaded_files_at_any_depth` |
| Extra outputs (`doc`, `dev` and others) are inert mirrors | a program outside the mirrored trees of a non-installed output is missing | on | `exclude` the package, or install that output unwrapped | keep the default | [architecture.md §5.7](architecture.md#57-wrapper-output-layout) |
| User font and icon directories: a symlink outside the store is not mounted | a link of your own (a synced folder) is ignored with a warning | on | use a real directory or `extraBinds` | keep the default | [architecture.md §6.3](architecture.md#63-bwrap-argv-canonical-order) (row K) |
| Read-only root (`--remount-ro /`, `$HOME` as tmpfs) | apps that write outside their directories fail | on (`hardening.readOnlyRoot`) | stricter than Flatpak | keep the default | [architecture.md §6.11](architecture.md#611-hardening-beyond-flatpak-all-) |
| Environment allowlist | host variables an app expects are missing | on | `apps.<name>.envPassthrough` | keep the default; pass a variable to the one app that needs it | [architecture.md §6.6](architecture.md#66-environment-allowlist-deliberately-stricter-than-flatpak) |
| ALSA configuration only with sound access | only ALSA's error message changes | on | no switch | keep the default | [architecture.md §7](architecture.md#7-parity-table-what-is-exact-and-what-is-different) |
| `documentPortal` and `a11yBus` are global | no per-app `no-documents-portal` or `no-a11y-bus` | on | global switch only | keep the default | [`TODO.md`](../TODO.md) |
