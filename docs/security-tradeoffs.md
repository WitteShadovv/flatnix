# Security trade-offs, caveats and owner decisions

This page lists, in one place, every point where flatnix accepts a risk,
deviates from Flatpak in either direction, or leaves a choice to you. Each
entry gives:

- **What**: the behaviour.
- **Risk**: what can go wrong, and for whom.
- **Default**: what you get without configuring anything.
- **Who is affected**: which setups and apps.
- **How to decide**: the question to ask yourself.
- **Recommended**: the configuration we suggest.
- **Evidence**: the tests, code and longer documentation behind the entry.

The details live next to the features. This page summarises them and
links there. If this page and a feature's documentation disagree, the
feature's documentation and the code win: please report the mismatch.

State: `development` as of 2026-12-17. Numbers about Flathub apps are from
the vendored database snapshot generated on 2026-12-14 (4199 apps,
`db/flathub-permissions.meta.json`); they change with every refresh.

The threat model behind all of this is in the README
([Threat model and comparison with Flatpak](../README.md#threat-model-and-comparison-with-flatpak))
and in [architecture.md §1](architecture.md#1-goal-and-threat-model): the
app and everything its package ships are untrusted; the launcher, bwrap,
xdg-dbus-proxy, the portals, your Nix configuration and every other
process running as your user are trusted.

## Contents

- [At a glance](#at-a-glance)
- [1. Kernel surface](#1-kernel-surface)
  - [1.1 `apps.<name>.allowUserNamespaces`](#11-appsnameallowusernamespaces)
  - [1.2 Landlock IPC scoping is best effort](#12-landlock-ipc-scoping-is-best-effort)
  - [1.3 Seccomp: the multiarch filter and i386](#13-seccomp-the-multiarch-filter-and-i386)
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
- [5. What stays unsandboxed](#5-what-stays-unsandboxed)
  - [5.1 Desktop components, detected by package-controlled signals](#51-desktop-components-detected-by-package-controlled-signals)
  - [5.2 System components](#52-system-components)
  - [5.3 Launcher entries and `userLaunchers`](#53-launcher-entries-and-userlaunchers)
  - [5.4 Built-in excludes and `defaultPolicy`](#54-built-in-excludes-and-defaultpolicy)
  - [5.5 Imperative installs and raw store paths bypass flatnix](#55-imperative-installs-and-raw-store-paths-bypass-flatnix)
- [6. Host exposure](#6-host-exposure)
  - [6.1 Host theming](#61-host-theming)
  - [6.2 `filesystems=host` and `host-root`](#62-filesystemshost-and-host-root)
  - [6.3 Grants you add: writable home and runtime-directory grants](#63-grants-you-add-writable-home-and-runtime-directory-grants)
  - [6.4 The document portal asks the installed Flatpak](#64-the-document-portal-asks-the-installed-flatpak)
- [7. FHS mode and Steam](#7-fhs-mode-and-steam)
  - [7.1 FHS packages: their own sandbox options are not applied](#71-fhs-packages-their-own-sandbox-options-are-not-applied)
  - [7.2 Steam](#72-steam)
- [8. CLI sandboxes](#8-cli-sandboxes)
  - [8.1 The project is writable: `protectHostExecuted`](#81-the-project-is-writable-protecthostexecuted)
  - [8.2 `allowNixDaemon`](#82-allownixdaemon)
  - [8.3 Other cli grants](#83-other-cli-grants)
  - [8.4 An unsandboxed copy earlier on `PATH`](#84-an-unsandboxed-copy-earlier-on-path)
- [9. Smaller trade-offs](#9-smaller-trade-offs)

## At a glance

| decision | default | change it with | entry |
|---|---|---|---|
| user namespaces and `chroot` for an app | off | `apps.<name>.allowUserNamespaces` | [1.1](#11-appsnameallowusernamespaces) |
| Landlock IPC scoping | `auto` (used when the kernel has it) | `landlock`, `apps.<name>.landlock` | [1.2](#12-landlock-ipc-scoping-is-best-effort) |
| X11 next to Wayland | `wayland-preferred` | `x11`, `apps.<name>.x11` | [2.1](#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence) |
| Wayland security context | `auto` (raw socket without it) | `wayland.securityContext` | [2.3](#23-wayland-security-context-falls-back-to-the-raw-socket) |
| DynamicLauncher portal | off per app | `apps.<name>.dynamicLauncher` | [3.1](#31-dynamiclauncher-is-opt-in) |
| Spawn for flatnix apps | on (flatnix's own portal); off next to `services.flatpak.enable` | `spawn.enable`, `spawn.interceptFlatpakPortal` | [3.2](#32-spawn-on-by-default-and-what-happens-next-to-flatpak) |
| Spawn access per app | `none` (zypak apps: `sandbox`) | `spawn.defaultAccess`, `apps.<name>.spawn` | [3.3](#33-spawn-access-none-by-default-all-for-relaunches-steam) |
| Chromium's own sandbox | `zypak` with Spawn; without Spawn browsers unwrapped, Electron `disabled` | `chromiumSandbox.{browsers,electron}`, `apps.<name>.chromiumSandbox` | [3.4](#34-chromium-and-electron-chromiumsandbox) |
| `flatpak` shim | on; off next to `services.flatpak.enable` | `flatpakShim.enable` | [3.5](#35-the-flatpak-shim) |
| broad Flathub grants | applied as in Flatpak | `apps.<name>.permissions`, `warnBroadGrants` | [4.2](#42-flathubs-broad-grants-and-warnbroadgrants) |
| host-escape grants from Flathub | dropped | `apps.<name>.permissions` | [4.3](#43-host-escape-grants-are-not-taken-from-flathub) |
| runtime override files | off | `runtimeOverrides` | [4.7](#47-runtimeoverrides-experimental) |
| permission changes on update | shown on activation, no baseline | `permissionChanges.{onActivation,baseline,baselineCheck}` | [4.8](#48-permission-changes-on-update-shown-not-prompted) |
| database age warning | older than 90 days | `databaseMaxAgeDays` | [4.8](#48-permission-changes-on-update-shown-not-prompted) |
| desktop components | unsandboxed | `desktopComponents`, `extraPackagesToWrap` | [5.1](#51-desktop-components-detected-by-package-controlled-signals) |
| unknown apps | strict profile | `defaultPolicy` | [5.4](#54-built-in-excludes-and-defaultpolicy) |
| built-in excludes | applied | `useBuiltinExcludes`, `extraPackagesToWrap` | [5.4](#54-built-in-excludes-and-defaultpolicy) |
| host theming | on | `hostTheming`, `apps.<name>.hostTheming` | [6.1](#61-host-theming) |
| FHS mode | on | `fhs.enable` | [7.1](#71-fhs-packages-their-own-sandbox-options-are-not-applied) |
| cli: protected project paths | `.git/config`, `.git/config.worktree`, `.git/hooks`, `.envrc`, `.direnv` | `cli.<name>.protectHostExecuted`, `projectReadOnly` | [8.1](#81-the-project-is-writable-protecthostexecuted) |
| cli: Nix daemon | off | `cli.<name>.allowNixDaemon` | [8.2](#82-allownixdaemon) |

---------------------------------------------------------------------------
## 1. Kernel surface

### 1.1 `apps.<name>.allowUserNamespaces`

- **What.** Lets one app create user namespaces and call `chroot`, so
  that apps that build their own sandbox from them (Firefox, LibreWolf,
  Thunderbird and other Gecko-based apps) get it back in full. bwrap then
  gets no `--disable-userns`, and the app's seccomp filter is the
  flatnix-only `nsnomount` variant: `clone(CLONE_NEWUSER)`, `unshare` and
  `chroot` are allowed; `mount`, `umount`, `umount2`, `pivot_root`,
  `setns`, `clone3` and the new mount API stay blocked. Nothing else of
  the sandbox changes.
- **Risk.**
  1. More kernel attack surface: inside its own namespaces the app holds
     capabilities and reaches kernel code (network configuration,
     netfilter, ...) that has been a frequent source of local privilege
     escalation bugs. The surface belongs to the whole app, not only its
     content processes.
  2. App identity: with `chroot` a compromised app can hide or forge its
     `/.flatpak-info` towards host services that identify a directly
     connected client by `/proc/<pid>/root/.flatpak-info`. Measured for
     PipeWire (`pipewire-0`): a hidden identity is treated like a host app
     (every camera, microphone and screen-cast stream without a portal
     dialog), a forged one is believed. PipeWire's PulseAudio server uses the
     same check (not measured), and so do some Wayland compositors for
     clients without the security context. Portals, Spawn and compositors with the
     security context are not affected.
  3. Spawn requests that would join the app's namespaces (`EXPOSE_PIDS`
     for zypak, `SHARE_PIDS` for relaunches such as Steam's) are refused,
     so the option and `chromiumSandbox = "zypak"` together are a build
     error.
- **Default.** Off for every app, as on Flathub. flatnix never turns it
  on by itself: no package signal decides it.
- **Who is affected.** Gecko-based browsers and mail clients run without
  their namespace and `chroot` layers by default (their seccomp filter and
  file broker still work, as on Flathub). Apps you opt in carry the costs
  above.
- **How to decide.** Turn it on for a Gecko browser on a single-user
  desktop that allows unprivileged user namespaces anyway, with a
  compositor that supports the security context. Leave it off for the
  smallest kernel surface (hardened kernel, shared machine), for apps with
  a direct PipeWire grant, for Chromium/Electron apps, for apps that
  relaunch through Spawn, and for any app that does not build its own
  namespace sandbox.
- **Recommended.**

  ```nix
  security.flatnix.apps.firefox = {
    allowUserNamespaces = true;
    permissions = [ "--nofilesystem=xdg-run/pipewire-0" ];
  };
  # and keep wayland.securityContext at "auto" (or "require")
  ```

- **Evidence.** README
  [Firefox-based browsers](../README.md#firefox-based-browsers) (all of
  the above, with measurements); invariant I4 in
  [architecture.md §1](architecture.md#1-goal-and-threat-model);
  `vm-userns` (namespace inodes and seccomp state of every Firefox
  process, the filter variant, the argv difference), `seccomp-behaviour`
  (probes against every filter), `eval-allow-userns`,
  `lib/tests/test_mkprofile.py` (`test_user_namespaces_opt_in`,
  `test_userns_identity_grants`), the build error in
  `lib/mkprofile/flatnix_mkprofile/wrap.py`.

### 1.2 Landlock IPC scoping is best effort

- **What.** With `landlock = "auto"` the launcher scopes abstract unix
  sockets and signals to the sandbox (Landlock ABI 6, Linux 6.12+). This is
  stricter than Flatpak, where an app with `--share=network` shares every
  abstract socket of the host (the X server's `@/tmp/.X11-unix/X0`, other
  sandboxes', legacy D-Bus or IBus sockets). Where the kernel lacks it
  (older kernel, Landlock not in `lsm=`, a setuid bwrap) `auto` silently
  goes without it (a debug log line; a warning for a setuid bwrap).
- **Risk.** Without Landlock a network app can reach the host's abstract
  sockets, as under Flatpak; in particular it can reach the X server's
  abstract socket even when the X11 policy took X11 away from it, and an X
  server that accepts local clients without a cookie (wlroots' Xwayland)
  then gives it full X11 access. Exceptions while Landlock works: an app
  that is granted a local X11 display and the network gets only the signal
  scope (libxcb does not fall back to the path socket), and two instances
  of one network app cannot reach each other's abstract sockets.
- **Default.** `auto`. The launcher warns at each launch when an X11
  policy withheld X11, the app has the network, `DISPLAY` is local and no
  scope applies. Under `x11 = "deny"` an app with the network refuses to
  start without Landlock (`auto` acts as `require`, exit 126). The report
  marks `landlock = "off"` with a `CHECK`.
- **Who is affected.** Hosts with kernels older than 6.12 or without
  Landlock enabled: 2593 Flathub apps share the network. Apps that rely on
  abstract sockets of the host or of their own other instances need
  `apps.<name>.landlock = "off"`.
- **How to decide.** If your kernel has Landlock ABI 6, keep `auto` or set
  `require` to refuse launches without it. On an older kernel, `auto`
  gives Flatpak's behaviour.
- **Recommended.** Linux 6.12 or later with Landlock enabled (on NixOS
  the default `security.lsm` includes it), `landlock = "auto"`;
  `"require"` on hosts where you want a guarantee.
- **Evidence.** README Threat model (Landlock IPC scoping) and Known gaps
  ("Two instances of one network app");
  [architecture.md §6.9](architecture.md#69-x11);
  [wayland-only.md §3](wayland-only.md); `vm-landlock` (abstract sockets
  refused, signals refused, X11 + network signal scope only, second
  instance), `vm-landlock-unavailable`.

### 1.3 Seccomp: the multiarch filter and i386

- **What.** flatnix passes Flatpak's seccomp filters, byte-identical on
  x86_64. Flatpak's `multiarch` filter (for 32-bit code) does not filter
  socket families (`AF_ALG`, `AF_VSOCK`, `AF_PACKET`, ... reach the
  kernel). In FHS mode a multi-arch root turns it on, so a package's
  metadata decides it. Filters for i386 hosts are not pre-generated.
- **Risk.** A package with a multi-arch FHS root reaches socket families
  that the default filter blocks, as a Flathub app with `multiarch` does.
- **Default.** Multi-arch FHS roots get the `multiarch` filter; the report
  says `CHECK`.
- **Who is affected.** FHS packages with 32-bit libraries (Steam, and
  `steam-run` when you sandbox it with `extraPackagesToWrap`); i386-only
  systems (not supported).
- **How to decide.** If the package does not need 32-bit programs, remove
  it.
- **Recommended.** `apps.<name>.permissions = [ "--disallow=multiarch" ]`
  for FHS packages that run no 32-bit code.
- **Evidence.** README Known gaps ("FHS mode", "Seccomp on i386");
  [`seccomp/README.md`](../seccomp/README.md); `seccomp-filters`,
  `seccomp-behaviour`, `vm-fhs-env` (a 32-bit program).

---------------------------------------------------------------------------
## 2. Display

### 2.1 X11 policy: Wayland preferred, X11 only on positive evidence

- **What.** X11 gives an app the input and windows of every other X11
  client on the same server: it can log their keystrokes, read their
  windows and inject input, and this includes every app that runs on
  Xwayland. Under `x11 = "wayland-preferred"` (owner decision 2026-12-14),
  an app that declares Wayland gets no X11 while the session has a Wayland
  display: its `x11` grant becomes `fallback-x11`. It keeps its declared X11
  only when the build shows that it is an X11-only client (no Wayland
  window code in a complete search of what it runs, and an X11 connection
  call imported). Every unclear case loses X11. The policy never adds a
  grant. Apps that declare only X11 keep it.
- **Risk.** Security: the kept case is not a boundary; a package that
  declares X11 and ships an X11-only program keeps the X11 it declared, as
  under Flatpak. Functionality: an app that declares Wayland but needs
  X11 (Java apps, Python apps with Tk, the Steam client, apps that select
  X11 in their own environment, toolkits or natives downloaded at run
  time) has no window on a Wayland session.
- **Default.** `wayland-preferred`. In the current snapshot 1141 Flathub
  apps get X11 on a Wayland session under Flatpak; under this policy the
  908 X11-only apps still do, plus those of the 233 `wayland` + `x11` apps
  that the build shows to be X11-only clients. `deny`: none (apps with the
  network then need Landlock, 1.2).
- **Who is affected.** Every app whose X11 grant was rewritten is marked
  `CHECK: x11 -> fallback-x11` or `CHECK: X11 removed`; apps that keep X11
  are marked `CHECK: X11 app` or `CHECK: X11 kept`.
- **How to decide.** Look at the report. Give X11 back to an app that
  shows no window with `apps.<name>.x11 = "flatpak"`; take it from an
  X11-only client you do not trust with `apps.<name>.x11 = "deny"` (or
  `"wayland-preferred"`, which overrides the detection). `x11 = "deny"`
  globally if you run no X11 app at all.
- **Recommended.** The default, plus `apps.<name>.x11 = "flatpak"` only
  for apps that need it (Steam, see 7.2).
- **Evidence.** README Threat model (X11 policy) and Known gaps ("X11
  policy: apps that declare Wayland but need X11");
  [wayland-only.md §2.6](wayland-only.md#26-x11-client-detection-owner-decision-2026-12-14);
  `vm-x11-policy`, `lib/tests/test_mkprofile.py`.

### 2.2 X11 over TCP

- **What.** The X11 policy and Landlock keep an app off the local X
  server's unix sockets, not off TCP.
- **Risk.** An X server that listens on TCP (`-listen tcp`, `ssh -X`/`-Y`
  forwarding on `localhost:60<n>`, a remote display) stays reachable for
  every app with `--share=network`, also under `x11 = "deny"`. It is full
  X11 access for an app that can also read the X authority file (home or
  host access) or when the server needs no cookie (`xhost +`, `-ac`).
- **Default.** Not filtered. The report marks such apps
  `CHECK: X11 withheld, but network + home access`.
- **Who is affected.** Hosts whose X server listens on TCP or that forward
  X11 over ssh.
- **How to decide / Recommended.** Do not let the X server listen on TCP
  (the default of current Xorg and Xwayland) and do not forward X11 over
  ssh on a host that must not expose X11; otherwise narrow the app's home
  access or its network.
- **Evidence.** README Known gaps ("X11 policy: TCP X displays");
  `vm-landlock` ("a TCP X display stays reachable (documented gap)").

### 2.3 Wayland security context falls back to the raw socket

- **What.** With `wayland.securityContext = "auto"` flatnix gives the app
  a Wayland connection through `wp_security_context_v1` (engine
  `org.flatpak`, the app ID set by the launcher) when the compositor
  supports it, and otherwise binds the raw Wayland socket, as Flatpak does.
  When the compositor offers the protocol but setting up the context
  fails, `auto` gives the app no Wayland socket at all, as Flatpak does,
  and no X11 instead: the X11 fallback depends on whether the host has a
  Wayland display, not on whether the context was created.
- **Risk.** On the raw socket the app sees every global the compositor
  offers unsandboxed clients, and the compositor gets no app ID from the
  launcher. What that exposes depends on the compositor:
  - Compositors that offer privileged globals to every client, which most
    wlroots-based ones do (Cage and Wayfire, for example, offer
    `wlr-screencopy` and the virtual pointer but not the security context):
    screen capture, clipboard control without focus, virtual keyboard and
    pointer (input injection into other windows), layer shell and the list
    of other windows (foreign toplevel). These are the globals sway hides
    behind the security context in `vm-wayland`.
  - Mutter (GNOME) does not support the protocol, and per the
    [wayland.app protocol tables](https://wayland.app/protocols/) it offers
    none of the wlr or ext screen-capture, data-control or virtual-input
    protocols to ordinary clients; screen capture goes through the
    ScreenCast portal. The extra exposure of the raw socket there is small.

  Compositors that identify clients without the context by
  `/proc/<pid>/root/.flatpak-info` can be misled by an app with
  `allowUserNamespaces` (1.1); that identity issue does not depend on the
  Wayland socket.
- **Inherited connections.** `--socket=inherit-wayland-socket` (on Flathub
  only `org.fcitx.Fcitx5`, 1 of 4199 apps) passes the compositor
  connection named by `WAYLAND_SOCKET` into the sandbox, as Flatpak does.
  That connection is a raw one: the app holds it next to the restricted
  socket even when the security context exists. Without the grant the fd
  is closed on exec and the variable is dropped. Spawn sub-sandboxes never
  inherit it.
- **Default.** `auto`.
- **Who is affected.** Users of compositors without
  `wp_security_context_v1`. The
  [wayland.app support table](https://wayland.app/protocols/security-context-v1)
  lists which compositors support it, and the list changes over time. It
  currently includes Sway, Hyprland, KWin (Plasma), niri, labwc, river,
  COSMIC and phoc, and not Mutter (GNOME), Weston, Wayfire, Cage or
  gamescope. To check your own session, run
  `wayland-info | grep wp_security_context_manager_v1` on the host, or
  start an app with `FLATNIX_DEBUG=1` and look for
  `Created Wayland socket with security context` (the context was used)
  or `Using ordinary Wayland socket, without security context` (the raw
  socket).
- **How to decide.** `require` makes every app with a Wayland grant refuse
  to start when no security context can be created: on a compositor
  without the protocol, inside gamescope or Cage, and in an X11 session
  (no Wayland socket at all). That is why it is not the default. It is
  worth it when you use only compositors that support the protocol: a
  later session on one that does not fails loudly instead of handing out
  the raw socket. With `auto` there is nothing to set on GNOME or Weston,
  and a failed setup on a supporting compositor already ends without
  Wayland rather than on the raw socket.
- **Recommended.** On a compositor that supports the protocol and is your
  only session:

  ```nix
  security.flatnix.wayland.securityContext = "require";
  ```

  Otherwise leave the default, `auto`.
- **Evidence.** README Identical to Flatpak; `vm-wayland` ("sandboxed
  client: security context, privileged globals hidden", "control: the raw
  socket (waylandSecurityContext = off) shows everything": the host's
  `wayland-info` under sway lists screencopy, image-copy-capture, wlr and
  ext data control, virtual keyboard and pointer, layer shell and foreign
  toplevel, the sandboxed one none of them). `add_wayland_args` in
  `launcher/src/run/wayland.rs` and its unit tests
  (`inherit_wayland_socket_passes_the_fd_only_with_the_grant`,
  `wayland_socket_fd_closed_without_grant`,
  `require_refuses_without_a_wayland_socket`). Compositor support: the
  wayland.app pages for
  [security-context-v1](https://wayland.app/protocols/security-context-v1),
  [wlr-screencopy](https://wayland.app/protocols/wlr-screencopy-unstable-v1),
  [ext-image-copy-capture](https://wayland.app/protocols/ext-image-copy-capture-v1),
  [ext-data-control](https://wayland.app/protocols/ext-data-control-v1),
  [wlr-data-control](https://wayland.app/protocols/wlr-data-control-unstable-v1),
  [virtual-keyboard](https://wayland.app/protocols/virtual-keyboard-unstable-v1)
  and
  [wlr-virtual-pointer](https://wayland.app/protocols/wlr-virtual-pointer-unstable-v1).
  The count of `inherit-wayland-socket` apps is from
  `db/flathub-permissions.json`.

---------------------------------------------------------------------------
## 3. Portals and process creation

### 3.1 DynamicLauncher is opt-in

- **What.** The DynamicLauncher portal (launchers in the menu, web apps)
  is opt-in by default, as defence in depth. Only apps with
  `apps.<name>.dynamicLauncher = true` can call it; for the others the
  D-Bus proxy answers `AccessDenied`. Every other portal, and the portal's
  `version` property, stays reachable. Without the option a session-bus
  `talk`/`own` grant that covers xdg-desktop-portal's connection
  (`org.freedesktop.portal.Desktop`, `org.freedesktop.background.Monitor`,
  or a wildcard over them) is lowered to `see` with a warning at launch,
  and an app ID that covers one of those names does not start (exit 126).
- **Risk.** With the option, the app can add menu entries that run
  `flatpak run` of itself (served by the `flatpak` shim, 3.5). An app with
  `--socket=session-bus` reaches the portal either way (flatnix never
  takes that grant from Flathub).
- **Default.** Off for every app. No Flathub app in the database has a
  grant that the rule above lowers.
- **Who is affected.** Apps that add their own menu entries (a browser's
  "install as app", game or shortcut launchers): they report that the
  portal refused. A wildcard grant loses `talk` to the other names it
  covers, which then need their own grant.
- **How to decide.** Turn it on only for an app whose launchers you want.
- **Recommended.** Leave it off; set it per app.
- **Evidence.** README
  [Background apps, autostart and launchers](../README.md#background-apps-autostart-and-launchers);
  [architecture.md §6.7](architecture.md#67-d-bus-proxy);
  `launcher/src/run/proxy.rs` unit tests (`portal_rules_deny_dynamic_launcher`
  and the grant tests), `launcher/src/profile.rs`
  (`dynamic_launcher_default_off`), `vm-background` ("DynamicLauncher: not
  reachable without the opt-in, other portals are", "an installed launcher
  starts the app sandboxed").

### 3.2 Spawn: on by default, and what happens next to Flatpak

- **What.** `org.freedesktop.portal.Flatpak` Spawn (sub-sandboxes,
  `flatpak-spawn --sandbox`, zypak, relaunches) is on by default
  (`spawn.enable = true`): flatnix runs its own copy of flatpak-portal
  (`flatnix-flatpak-portal.service`) with `FLATPAK` set to `flatnix-spawn`,
  and does not touch a Flatpak installation (owner decision D2a,
  2026-12-14). Spawn calls from anything that is not a flatnix instance
  are refused. Only one program can own the bus name, so:
  - with `services.flatpak.enable` (standalone Home Manager: a host
    Flatpak's portal found at activation) and no explicit choice, flatnix
    gives way: its service is not installed, Spawn for flatnix apps is off
    (`spawn.available = false`) and a warning says what that affects
    (owner decision "option B");
  - `spawn.interceptFlatpakPortal = true` (opt-in) makes the system
    Flatpak's portal start `flatnix-spawn`, which serves flatnix callers
    and `execv`s the real `flatpak` unchanged for everyone else;
  - an explicit `spawn.enable = true` next to Flatpak without the
    interception is an evaluation error (standalone Home Manager: an
    activation error).
- **Risk.** Spawn is new attack surface: every flatnix app can send a
  request, and `flatnix-spawn` parses it and identifies the caller before
  it checks the app's Spawn access (3.3), so that code is reachable from
  every sandbox. With `interceptFlatpakPortal`, a bug in flatnix-spawn's
  caller check would also affect real Flatpak apps' Spawn calls. When
  flatnix gives way, flatnix apps that need Spawn lose it: zypak apps
  cannot start their renderers, Steam cannot start games, and the
  Chromium defaults change (3.4).
- **Default.** On, in mode A (flatnix's own portal). Off with a warning
  next to `services.flatpak.enable`.
- **Who is affected.** Hosts with `services.flatpak.enable` or a host
  Flatpak (standalone Home Manager); apps that use Spawn (zypak apps,
  Steam, `flatpak-spawn --sandbox` users).
- **How to decide.** Without Flatpak, keep the default. With Flatpak:
  `interceptFlatpakPortal = true` if you need Spawn for flatnix apps (zypak
  browsers and Electron apps, Steam) and accept that real Flatpak apps'
  Spawn calls pass through flatnix-spawn; `spawn.enable = false` if you do
  not, to silence the warning.
- **Recommended.** The default. Next to Flatpak, with zypak or Steam in
  use: `spawn.interceptFlatpakPortal = true`. After a switch that changes
  the Spawn wiring, restart the portal unit once (README).
- **Evidence.** README Known gaps
  ("`org.freedesktop.portal.Flatpak` Spawn: only on request");
  [spawn.md §0 (D2a), §2.2, §2.4](spawn.md#22-wiring-modules);
  `vm-spawn` ("a host process cannot use Spawn", "pass-through for
  non-flatnix callers is unchanged", identity checks), `vm-spawn-intercept`,
  `eval-spawn-modes`, `spawn-portal-conflict`, `spawn-host-portal-check`,
  `spawn-units`, `spawn-report`.

### 3.3 Spawn access: `none` by default, `all` for relaunches (Steam)

- **What.** Flatpak lets every app call Spawn and checks no per-app
  permission. flatnix gives each app an access level (owner decision
  2026-12-14): `none` (requests exit 125), `sandbox` (sub-sandboxes, each
  strictly narrower than the caller: no home, no app data, no D-Bus, only
  the display, sound and devices the caller has and asks for) or `all`
  (also relaunches: the same app with the same permissions, optionally
  with its own `/usr` and `/app`, optionally in the caller's pid
  namespace). zypak apps get `sandbox` automatically; nothing else is
  derived from the app, because Flathub metadata has no permission for
  Spawn.
- **Risk.** `all` runs a second full instance from a caller-chosen `/usr`,
  reaches more new code, and lets a process that confined itself (a
  renderer, a sub-process with its own seccomp filter) start an
  unconfined copy of the app. `sandbox` is safe by construction but
  exposes the sub-sandbox code.
- **Default.** `spawn.defaultAccess = "none"`.
- **Who is affected.** Steam needs `all` (the Steam Linux Runtime,
  pressure-vessel, and its start-up check relaunch Steam); a refused
  relaunch exits 125 with an error naming `apps.<name>.spawn = "all"`.
  Apps that call `flatpak-spawn --sandbox` need `sandbox`.
- **How to decide.** Grant per app, the lowest level that works.
  `defaultAccess = "sandbox"` or `"all"` moves towards Flatpak parity for
  every app.
- **Recommended.** `security.flatnix.apps.steam.spawn = "all";` and
  nothing else unless an app asks for it.
- **Evidence.** [spawn.md §5.1, §5.2](spawn.md); `vm-spawn` ("spawn =
  none: refused with 125; spawn = sandbox cannot relaunch", "sandbox mode:
  narrower than the caller", "a sub-sandbox record has spawn = none"),
  `vm-steam-fhs`, `launcher/src/spawn/policy.rs` unit tests.

### 3.4 Chromium and Electron: `chromiumSandbox`

- **What.** Inside flatnix, Chromium's own sandbox cannot start by itself
  (no user namespaces, no setuid helper). Three modes, chosen per kind
  (`chromiumSandbox.browsers`, `chromiumSandbox.electron`) or per app:
  - `zypak`: wrapped; zypak runs every sandboxed child process in a Spawn
    sub-sandbox (own pid and network namespace, no home, no app data, no
    D-Bus, Chromium's seccomp filter on top). chrome://sandbox reports
    "adequately sandboxed". Needs Spawn (evaluation error otherwise).
  - `disabled`: wrapped, Chromium's sandbox off (`ELECTRON_DISABLE_SANDBOX=1`
    or `--no-sandbox`); renderers are isolated only by the flatnix sandbox
    around the whole app.
  - `unsandboxed-app`: not wrapped at all, so Chromium's sandbox works as
    on any desktop, but the browser has your whole home and session.
- **Risk.** `disabled`: a compromised renderer has everything the app has.
  `unsandboxed-app`: the app is not sandboxed by flatnix; and the signal
  that detects a Chromium-family browser is declared by the package and
  easy to forge, so under this mode any package can claim to be such a
  browser and stay unwrapped. `zypak`: Electron windows the app itself
  creates with `webPreferences.sandbox = false` stay unsandboxed by
  Chromium (as on the host), still inside flatnix.
- **Default.** With Spawn available (`spawn.available`): `zypak` for both.
  Without Spawn (for example next to `services.flatpak.enable` without
  `interceptFlatpakPortal`): browsers `unsandboxed-app`, Electron
  `disabled`.
- **Who is affected.** Chromium-family browsers and Electron apps; the
  report marks `disabled` with `CHECK: Chromium's own sandbox is DISABLED`
  and `unsandboxed-app` with `CHECK`. Qt WebEngine and Gecko apps are not
  affected.
- **How to decide.** Keep `zypak` where Spawn is available. Without Spawn,
  choose between keeping the browser wrapped without Chromium's sandbox
  (`disabled`, fail-closed against a forged signal) and running it
  unwrapped with Chromium's sandbox (`unsandboxed-app`).
- **Recommended.** Make Spawn available (3.2) and keep the default. If it
  cannot be, set `chromiumSandbox.browsers = "disabled"` so that no
  package can stay unwrapped by claiming to be a browser.
- **Evidence.** README Known gaps ("Chromium- and Electron-based apps");
  [spawn.md §6](spawn.md); [architecture.md §1, §8 item 3, §9.2](architecture.md#92-chromium-and-electron-zypak);
  `vm-zypak`, `vm-zypak-off`, `vm-electron`, `vm-electron-inner-sandbox`,
  `eval-chromium-sandbox`.

### 3.5 The `flatpak` shim

- **What.** The Background portal (autostart) and the DynamicLauncher
  portal write `flatpak run --command=<cmd> <app id> <args>` lines, which
  the session, `systemd-xdg-autostart-generator` or the portal run later
  through `PATH`. flatnix installs a `flatpak` shim first in `PATH` (on
  NixOS in the system profile and in a profile of its own ahead of all
  others). `flatpak run` of an installed flatnix app's ID starts that app
  in its sandbox; every other call goes to the real `flatpak` unchanged.
  As defence in depth a line runs only for the app of the entry it was
  started from, a portal-shaped line only if it is word for word the line
  of an entry the portals wrote for that app, and `--file-forwarding` and
  every option that would change the sandbox are refused (125).
- **Risk and cost.**
  - The shim runs with your rights; an app that can write
    `~/.config/autostart` can already run any host command there.
  - A `flatpak` command exists on `PATH` even without Flatpak. Without a
    real `flatpak` the shim answers only `run` (flatnix apps), `ps` and
    `kill` (flatnix instances); every other call exits 127. Scripts that
    test for `flatpak` on `PATH` find it.
  - Your own `flatpak run --command=X <id>` from a shell (with
    `--command=` as the first option) has the portals' form and is refused
    (125, with a hint) unless it is the line of an entry the portals wrote
    for that app. This holds for every app ID, real Flatpak apps included,
    whenever the shim is the `flatpak` that runs it. Put another option
    first (`flatpak run --user --command=X <id>`). For flatnix apps,
    `--devel`, `--sandbox`, `--filesystem=`, `--env=`, `--cwd=` and the
    other per-run options are refused too.
  - Next to a real Flatpak the shim is off by default (owner decision:
    opt-in there). The portal-written lines of flatnix apps then reach the
    real `flatpak` and fail, or start a real Flatpak app of the same ID,
    and the real `flatpak` runs them without the shim's checks.
  - Standalone Home Manager: the shim is in `~/.nix-profile/bin`; where
    the systemd user manager's `PATH` does not have it first, the lines
    reach another `flatpak` (activation warns).
  - DynamicLauncher entries get no `TryExec`, so they stay in the menu
    after the app is removed (starting one fails).
- **Default.** `flatpakShim.enable = null`: on without Flatpak, off with a
  warning next to `services.flatpak.enable` (standalone Home Manager: a
  host `flatpak` found at run time takes every call).
- **Who is affected.** Apps that use the Background portal or
  DynamicLauncher; users who type `flatpak run --command=...`; hosts with
  Flatpak.
- **How to decide.** Next to Flatpak, set `flatpakShim.enable = true` if
  flatnix apps' autostart entries and launchers should work;
  `false` to silence the warning if they need not.
- **Recommended.** The default without Flatpak; `true` next to Flatpak.
  Standalone Home Manager on another distribution: put
  `~/.nix-profile/bin` first in the user manager's `PATH`
  (`~/.config/environment.d/`).
- **Evidence.** README
  [Background apps, autostart and launchers](../README.md#background-apps-autostart-and-launchers);
  [architecture.md §6.15](architecture.md#615-the-flatpak-shim-launchersrcshimrs-modulesflatpak-shimnix);
  [roadmap-v2.md §0](roadmap-v2.md); `vm-background` (wiring, binding,
  launchers without a signal, planted autostart entries),
  `vm-background-flatpak`, `eval-flatpak-shim`, `flatpak-shim-index`,
  `launcher/tests/shim_cli.rs`, the `shim_argv` fuzz target.

---------------------------------------------------------------------------
## 4. Identity, permissions and data

### 4.1 The Flathub database trust model

- **What.** Permissions come from `db/*.json`, a vendored snapshot of
  Flathub's built app metadata, scraped from the OSTree summary
  (`summary.idx`, the per-arch subsummaries and the AppStream catalogue)
  over HTTPS from `dl.flathub.org`. A scheduled workflow refreshes it
  weekly and opens a pull request against `development`; a human reviews
  and merges it. Wrappers read the database at build time.
- **Risk.**
  - Provenance: the scraper checks each subsummary against the sha256 in
    `summary.idx`, but does not verify the signature of `summary.idx` and
    does not checksum the AppStream objects it fetches. Trust rests on
    HTTPS to `dl.flathub.org`, on the cross-check below and on review of
    the refresh pull request. Flatpak itself verifies the signatures of
    what it installs.
  - The scheduled refresh cross-checks only a sample (15 fixed and 20
    random apps) with `flatpak remote-info` in a throwaway Flatpak
    installation that adds Flathub from its `.flatpakrepo` file.
  - Flathub's permissions were written for the Flathub build, not for the
    nixpkgs build that flatnix sandboxes with them.
  - Flatpak binds an app ID to the remote that signed the app; flatnix
    cannot, so an ID is adopted from metainfo and desktop IDs only when
    the package's own program names corroborate it (4.4).
  - Only Flathub's stable branch is covered (no flathub-beta).
- **Default.** The vendored snapshot of the flatnix revision you use
  (`security.flatnix.database`).
- **Who is affected.** Everybody: the snapshot decides every matched
  app's permissions.
- **How to decide.** Review database changes like code: they change
  permissions (4.8). Pin flatnix to a reviewed revision.
- **Recommended.** Use the database of a flatnix revision you have
  reviewed; refresh it yourself only with
  `nix run .#flathub-db-update -- db --validate` and review the diff.
- **Evidence.** [`db/README.md`](../db/README.md);
  [`db/scrape.py`](../db/scrape.py) (`load_subsummary`, `fetch_appstream`);
  `.github/workflows/db-update.yml`; `db-units`, `db-consistency`;
  [flatpak-comparison.md §4](flatpak-comparison.md#4-distribution-and-lifecycle).
  Open items in [`TODO.md`](../TODO.md) ("Verify Flathub DB provenance").

### 4.2 Flathub's broad grants and `warnBroadGrants`

- **What.** flatnix applies Flathub's grants as Flatpak does, including
  `filesystems=home`, `host`, `host-os` and `host-root`. In the current
  snapshot 1094 apps (about a quarter) have one of these.
- **Risk.** Such an app can read and write your home directory, including
  shell start-up files, and so leave the sandbox, as under Flatpak. Its
  sandbox is no stronger than those grants.
- **Default.** Applied. The report marks each app with a `NOTE` and lists
  it under `broadGrants`. `warnBroadGrants = false`: no evaluation warning.
- **Who is affected.** Users of those apps.
- **How to decide.** Read the report's `NOTE` lines and `broadGrants`
  list. Narrow apps you do not trust.
- **Recommended.** `warnBroadGrants = true` to see them at every
  evaluation (it only knows app IDs fixed at evaluation time: an
  `apps.<name>.appId` or a curated alias), and for example
  `apps.<name>.permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ];`.
- **Evidence.** README Threat model and Quick start (report);
  `eval-broad-grants`, `lib/tests/test_mkprofile.py`
  (`test_broad_filesystem_grants`).

### 4.3 Host-escape grants are not taken from Flathub

- **What.** Grants in the database that amount to running code on the
  host are dropped: talking to `org.freedesktop.Flatpak`
  (`flatpak-spawn --host`) or `org.freedesktop.systemd1`, desktop-shell
  and compositor services, the unfiltered `session-bus`/`system-bus`
  sockets, container and VM engine sockets, and write access to locations
  whose contents host programs run or load (autostart, systemd and D-Bus
  service directories, `~/.local/bin`, shell start-up files, browser
  native-messaging manifests, Steam's tree, or a directory containing
  them such as `xdg-config`, `xdg-data`, `~/.local`). This is a denylist
  of known mechanisms, so it cannot be complete.
- **Risk.** Security: grants of other locations that a particular host
  program loads code from stay applied (4.2, 6.3). Functionality: apps
  lose features the Flathub build has (for example tray icons of KDE apps
  that own `org.kde.*`, browser integration of password managers, GNOME
  extension managers).
- **Default.** Dropped; the manifest lists them as `escapeGrantsDropped`
  and the report marks the app `CHECK`.
- **Who is affected.** Counted when the rules were added: 82 apps lost a
  grant to the names and locations of the 2026-12-16 audit, and 60 more to
  the locations added with the `flatpak` shim (architecture.md §5.3 lists
  examples), on top of the older Flatpak, container-socket and
  autostart/systemd/shell cases. The report of your configuration lists
  the apps it affects.
- **How to decide / Recommended.** Re-grant one only for a package you
  trust, e.g. `apps.<name>.permissions = [ "--own-name=org.kde.*" ]`.
- **Evidence.** [architecture.md §5.3](architecture.md#53-permission-merge-mkprofile);
  README Threat model; `lib/tests/test_mkprofile.py`
  (`test_escape_grants`, `test_escape_grants_parent_directories`,
  `test_escape_grants_whole_database`,
  `test_flathub_escape_grants_cover_desktop_shells`).

### 4.4 App IDs that only the package chose

- **What.** A package names its own desktop and metainfo IDs. flatnix
  adopts a Flathub entry only when the package's program names
  corroborate it, never takes a Flathub app's ID as a package's own, and
  never takes an own ID in the `org.freedesktop`, `org.a11y`,
  `org.mpris`, `org.gtk` or `org.flatnix` namespaces or above a Flathub
  ID. Unmatched apps get the strict profile under their own or a
  synthesized `org.flatnix.<pname>` ID.
- **Risk.** The app may own (and so talk to) `<appId>.*` on the session
  bus. The launch is refused while another program owns a name below it
  or the bus would start a host service for one, but not for a service
  that starts later or whose service file is outside the searched
  directories. Two unmatched packages with the same `pname` share one
  synthesized ID, its data and its portal permissions. Heuristic matches
  are never adopted.
- **Default.** As described.
- **Who is affected.** Apps without a corroborated Flathub match (report
  `CHECK`).
- **How to decide / Recommended.** Give unmatched apps you rely on an
  explicit `apps.<name>.appId`.
- **Evidence.** README Known gaps ("App IDs that only the package
  chose"); [architecture.md §5.2](architecture.md#52-app-id-resolution-per-group);
  `lib/tests/test_mkprofile.py`, `vm-strict`.

### 4.5 Sharing `~/.var/app/<id>` with a real Flatpak of the same ID

- **What.** A flatnix app matched to a Flathub entry uses the Flathub app
  ID, so it shares `~/.var/app/<appid>`, the per-app runtime directories
  and the portal permission store with an installed Flatpak of that ID.
  This is intended: they have the same identity. An ID that only the
  package claims (no corroborated match, no `appId` override) is refused
  at launch while a Flatpak with that ID is installed. The `flatpak` shim
  sends `flatpak run <id>` of such an ID to the real Flatpak.
- **Risk.** Each side can read and change what the other wrote: a
  compromised flatnix build can affect the Flatpak's data and vice versa.
  Permissions granted through portals to one apply to the other. The
  document portal answers from the Flatpak's metadata (6.4).
- **Default.** Shared for Flathub-matched apps.
- **Who is affected.** Users who install the same app both through Nix and
  through Flatpak.
- **How to decide.** Install an app one way only. If you need both, give
  the flatnix one another ID with `apps.<name>.appId`: it then starts with
  an empty data directory, and with an ID that Flathub does not know it
  gets the strict profile, so grant what it needs with
  `apps.<name>.permissions`.
- **Recommended.** One installation per app.
- **Evidence.** README Known gaps ("Same app ID as an installed
  Flatpak"); `launcher/src/run/mod.rs` (the refusal);
  `vm-strict` ("an app ID of an installed Flatpak is refused").
  Open: an isolation switch and a coexistence test ([`TODO.md`](../TODO.md)).

### 4.6 Flatpak override files: restrictions only, fail closed

- **What.** `flatpak override` and Flatseal files for the app ID (or
  global) are read at launch; their restrictions apply, their grants do
  not (an app with home access could write the user's file). A broken
  file stops the launch (exit 125), as in Flatpak; an unreadable one also
  stops it, where Flatpak would ignore it.
- **Risk.** A launch refused because of a file you cannot fix without
  `flatpak override --reset` or root. Grants you made in Flatseal have no
  effect on flatnix apps.
- **Default.** As described; no switch.
- **Who is affected.** Users with Flatpak override files.
- **How to decide / Recommended.** Keep override files readable; check a
  restriction with `flatnix-run --show-permissions <appId>`; make grants
  in `apps.<name>.permissions`.
- **Evidence.** [architecture.md §6.11](architecture.md#611-hardening-beyond-flatpak-all-);
  `launcher/tests/run_info_cli.rs`
  (`malformed_flatpak_override_fails_closed`), `vm-strict` ("Flatpak
  override files: restrictions apply, grants do not").

### 4.7 `runtimeOverrides` (experimental)

- **What.** Reads `flatpak override`-style files from
  `/etc/flatnix/overrides` and `$XDG_DATA_HOME/flatnix/overrides` at each
  launch. These can grant as well as restrict.
- **Risk.** The user directory is hidden from every sandbox, but an app
  with read-write `home` or `xdg-data` can replace a parent directory and
  plant a file there that grants itself more at its next launch.
- **Default.** Off.
- **Who is affected.** Only users who turn it on.
- **How to decide / Recommended.** Leave it off, or turn it on only if no
  sandboxed app you distrust has read-write `home` or `xdg-data`.
- **Evidence.** [roadmap-v2.md §5](roadmap-v2.md) ("Limit of the mask");
  `vm-strict` ("runtime overrides: ...").

### 4.8 Permission changes on update: shown, not prompted

- **What.** An app's permissions follow the vendored database and
  nixpkgs. Updating flatnix (a flake bump) can change them. There is no
  "new permissions" prompt as in Flatpak: a declarative switch has no point
  at which to ask. Instead, each generation records its sandboxes in a
  manifest, activation prints the apps whose sandbox a new generation
  widens or narrows, `flatnix-permissions-diff` compares any two
  generations, and an optional baseline (`permissionChanges.baseline`)
  warns or fails the evaluation when an app's Flathub permissions changed.
  The report shows the database's generation date and evaluation warns
  when it is older than `databaseMaxAgeDays` against the nixpkgs date.
  When Flathub renames an app (end-of-life rebase), `~/.var/app/<old>` is
  moved to the new ID at the first launch and a symlink is left behind,
  unless a real Flatpak of the old ID is installed.
- **Risk.** The activation notice never stops a switch: an app can gain
  permissions if nobody reads it. The baseline only covers the Flathub
  layer of the apps it lists, not your own `apps.*` settings, new apps or
  flatnix's policy layers. The manifest in `/etc` is world-readable (as
  are the profiles and the store). The age check needs a reference date: a
  non-flake nixpkgs evaluated purely gives none, and nothing is checked.
  Two packages of one renamed app with different pinned IDs can end up
  sharing one data directory.
- **Default.** `permissionChanges.onActivation = true` (notice on every
  switch), no baseline, `databaseMaxAgeDays = 90`, migration on.
- **Who is affected.** Everybody who updates; configurations that update
  unattended (CI, auto-upgrade) most.
- **How to decide.** Do you read activation output? If the update runs
  unattended, set a baseline with `baselineCheck = "error"` so that a
  Flathub permission change stops it until someone reviews it. If you pin
  flatnix on purpose, `databaseMaxAgeDays = null` silences the age warning.
- **Recommended.** Keep the defaults and update the flatnix input together
  with nixpkgs. Before switching, compare with
  `nixos-rebuild build && flatnix-permissions-diff /run/current-system ./result`.
  Unattended updates: `permissionChanges.baseline` with
  `baselineCheck = "error"`. To keep a renamed app's old ID and data, pin
  `apps.<name>.appId` to the old ID on every package that provides it.
- **Evidence.** [updates.md](updates.md) (§1 age, §2 permission changes,
  §3 end-of-life and data migration);
  [flatpak-comparison.md §4](flatpak-comparison.md#4-distribution-and-lifecycle);
  `eval-updates`, `permission-changes`; `launcher/src/permdiff.rs`,
  `launcher/tests/permissions_diff_cli.rs`, `launcher/src/run/appdata.rs`;
  `lib/tests/test_mkprofile.py` `UpdateTrust`.

---------------------------------------------------------------------------
## 5. What stays unsandboxed

### 5.1 Desktop components, detected by package-controlled signals

- **What.** Bars, shells, launchers, notification daemons, lock screens
  and display tools cannot work in a Flatpak-equivalent sandbox. flatnix
  detects them without program names: their programs carry client code of
  privileged Wayland protocols of at least two kinds (a library of another
  package counts for one at most), or they ship a user unit bound to
  `graphical-session.target` (other than the activation unit of one of
  their own D-Bus names), or a D-Bus service for a session-infrastructure
  name (`org.freedesktop.Notifications`, ...). The units and services must
  start the package's own programs.
- **Risk.** The signals are declared by the package: two interface names
  in a binary are easy to forge, so a malicious package can use them to
  stay unsandboxed. In the other direction, a component with only one
  protocol kind, or with protocols loaded at run time, is not detected:
  it is sandboxed and does not work until you exclude it.
- **Default.** `desktopComponents = "unsandboxed"`; every detected
  component is listed with its evidence in the report's
  `Unsandboxed: desktop components` section.
- **Who is affected.** Every configuration with desktop components;
  anybody installing packages from sources they do not trust.
- **How to decide.** Read the report's list after adding packages.
  `desktopComponents = "report-only"` sandboxes them all anyway;
  `extraPackagesToWrap` sandboxes one.
- **Recommended.** The default, with a look at the list; `extraPackagesToWrap`
  for a package that shows up there and should not.
- **Evidence.** README Threat model ("Some decisions rest on what a
  package declares") and Known gaps;
  [architecture.md §5.1.1](architecture.md#511-desktop-components);
  `eval-desktop-components`, `lib/tests/test_mkprofile.py`.

### 5.2 System components

- **What.** A package that ships a session file, a portal backend, a
  system D-Bus service, a polkit action or a system unit that starts its
  own programs is not sandboxed.
- **Risk.** Author-controlled, like 5.1: a package can ship such a file
  to stay unsandboxed.
- **Default.** Unsandboxed; the build log and the report flag such
  packages when they also have launcher entries.
- **How to decide / Recommended.** Check the report; `extraPackagesToWrap`
  forces a package into the sandbox.
- **Evidence.** [architecture.md §1, §5.1](architecture.md#51-what-gets-wrapped-classification);
  [`SECURITY.md`](../SECURITY.md) (out of scope).

### 5.3 Launcher entries and `userLaunchers`

- **What.** Desktop entries that hold nothing but a launcher are
  classified by the program they start. A package's own attributes never
  make it trusted. An entry your configuration wrote (Home Manager's
  `xdg.desktopEntries`, or a package in `userLaunchers`) is trusted like
  your configuration: it gets the identity of the app it starts, and stays
  unsandboxed when it starts a script of yours or a program from `PATH`.
- **Risk.** A package listed in `userLaunchers` that starts something
  unsandboxed runs it unsandboxed.
- **Default.** `userLaunchers = [ ]`; other launcher entries run as the
  app they start or as an unknown app with the strict profile. The report
  lists the entries left alone under `Unsandboxed: launcher entries`.
- **How to decide / Recommended.** List only packages you wrote.
- **Evidence.** README Threat model;
  [architecture.md §5.1.2](architecture.md#512-launcher-only-packages);
  `lib/tests/test_mkprofile.py`.

### 5.4 Built-in excludes and `defaultPolicy`

- **What.** Terminal emulators, desktop shells, file managers, editors and
  IDEs, FHS game launchers other than Steam (Lutris, Heroic, Bottles,
  `steam-run`, ...) and admin tools are left unsandboxed by default
  (`lib/data/excludes.json`). Apps without a Flathub match get the strict
  profile (`defaultPolicy = "strict"`).
- **Risk.** Excluded programs run with your full rights. `defaultPolicy =
  "unsandboxed"` leaves every unknown app unsandboxed.
- **Default.** Excludes applied; `strict`. flatnix warns about installed
  editors, launchers and admin tools that the list excludes.
- **How to decide.** Use the cli sandbox (8) for terminal tools and agents.
  `extraPackagesToWrap` sandboxes an excluded package;
  `useBuiltinExcludes = false` drops the list.
- **Recommended.** `defaultPolicy = "strict"` and grant what an unknown app
  needs with `apps.<name>.permissions`.
- **Evidence.** README Known gaps ("Built-in excludes run unsandboxed");
  [`SECURITY.md`](../SECURITY.md).

### 5.5 Imperative installs and raw store paths bypass flatnix

- **What.** flatnix wraps `environment.systemPackages`,
  `users.users.<name>.packages` and Home Manager's `home.packages` (and,
  by default on NixOS, `services.dbus.packages` and `systemd.packages`). It does
  not see `nix profile install`, `nix-env -i`, `nix run`, `nix shell`,
  packages set through other options (`programs.<x>.package`,
  `services.<x>.package`), or a program started by its store path (a
  unit with `ExecStart=${pkgs.foo}/bin/foo`, an autostart entry pointing
  into the unwrapped package).
- **Risk.** Those programs run unsandboxed, and a copy earlier on `PATH`
  wins over the wrapped one.
- **Default.** Not wrapped. flatnix warns about the raw-store-path cases
  it can see at evaluation time.
- **Who is affected.** Users who install or run GUI apps imperatively.
- **How to decide / Recommended.** Install GUI apps only through the
  declarative package lists. Elsewhere, use
  `config.security.flatnix.wrapPackage pkgs.foo` (for example in
  `programs.<x>.package` or a unit's `ExecStart`).
- **Evidence.** README Known gaps ("Launching by raw store path bypasses
  the wrapper") and [Per-app overrides](../README.md#per-app-overrides);
  [flatpak-comparison.md §4](flatpak-comparison.md#4-distribution-and-lifecycle).

---------------------------------------------------------------------------
## 6. Host exposure

### 6.1 Host theming

- **What.** With `hostTheming` (default on) every app can read, at every
  launch: the GTK themes and KDE colour schemes of the system and your Nix
  profiles, `$XDG_DATA_HOME/themes`, `~/.themes`, `~/.icons`, your
  `gtk-3.0` and `gtk-4.0` configuration (without `bookmarks` and
  `servers`), `kdeglobals`, and the configuration and theme directories
  named like the selected Qt plugins. Qt apps also load the platform-theme
  and style plugins your environment selects, as code from your Nix
  profiles' store paths (only when linked against the app's qtbase).
  Flatpak shows none of this without a `--filesystem` grant.
- **Risk.** Read-only exposure Flatpak does not have: what is in those
  files (theme names, colours, Qt tool configuration, which may contain
  paths) is visible to every app, and Qt apps run plugin code that your
  environment, not the app's package, selects. Entries outside the store
  are opened without following links and bound by fd; links are followed
  only into the store or your theme directories, and nothing in
  `$XDG_RUNTIME_DIR` is mounted. An app that can write these locations (a
  `home` or `xdg-config` grant) can already change what your unsandboxed
  GTK and Qt apps load.
- **Default.** On.
- **Who is affected.** Every app; the report lists apps with host theming
  on and off.
- **How to decide.** Turn it off where an app should see nothing of your
  desktop configuration.
- **Recommended.** The default; `apps.<name>.hostTheming = false` for apps
  you distrust most, or `hostTheming = false` for Flatpak's behaviour.
- **Evidence.** README [Theming](../README.md#theming) and Threat model;
  [architecture.md §6.13](architecture.md#613-host-theming-optionshosttheming-);
  `vm-theming` (what the sandbox sees with theming on and off, the host's
  `~/.var/app` unchanged), `vm-theming-qt`, `vm-cli` (no host theming in
  cli sandboxes).

### 6.2 `filesystems=host` and `host-root`

- **What.** As in Flatpak, these grants expose the raw session bus and
  Wayland sockets in your runtime directory (through `/run/host/root`).
  flatnix masks only its own and Flatpak's bookkeeping directories there.
- **Risk.** An app with these permissions is not meaningfully sandboxed.
- **Default.** Applied as Flathub declares; reported as broad grants (4.2).
- **How to decide / Recommended.** `apps.<name>.permissions = [
  "--nofilesystem=host" ]` plus the directories the app needs.
- **Evidence.** README Known gaps; [architecture.md §7](architecture.md#7-parity-table-what-is-exact-and-what-is-different).

### 6.3 Grants you add: writable home and runtime-directory grants

- **What.** flatnix applies every grant you add. A writable grant into your
  home lets the app change files that unsandboxed programs load (scripts on
  `PATH`, plugins, extensions, configuration). A grant into
  `$XDG_RUNTIME_DIR` reaches host services' sockets, also when read-only
  (`connect()` works on a read-only bind); a compositor's IPC socket
  (`$NIRI_SOCKET`, `$SWAYSOCK`, Hyprland's) can start programs outside any
  sandbox. Flathub's own narrow grants of such locations are applied too.
- **Risk.** A way out of the sandbox, under Flatpak as under flatnix.
- **Default.** Applied; the report marks every writable home grant and
  every runtime-directory grant that your `apps.<name>.permissions` or
  `extraBinds` add with a `CHECK` (`userHomeGrants`, `runtimeDirGrants`
  in `report.json`). Absolute `/home/...` spellings are not recognised.
- **How to decide / Recommended.** Prefer read-only grants or the file
  chooser; grant the narrowest directory; never a directory an unsandboxed
  program loads code or settings from, or one on your `PATH`; never a
  compositor IPC socket.
- **Evidence.** README
  [Sharing data with unsandboxed programs](../README.md#sharing-data-with-unsandboxed-programs)
  and Known gaps ("Gamescope with a sandboxed Steam");
  `report-user-home-grants`.

### 6.4 The document portal asks the installed Flatpak

- **What.** For FileChooser exports xdg-desktop-portal asks the installed
  Flatpak with the same app ID for its file access, not flatnix.
- **Risk.** With a broader Flathub copy installed, the portal may return a
  host path that the flatnix sandbox cannot open (never the reverse).
- **Default / Who is affected.** Only users with the same app installed as
  a Flatpak (4.5).
- **Recommended.** One installation per app.
- **Evidence.** README Known gaps ("Document portal checks the installed
  Flatpak").

---------------------------------------------------------------------------
## 7. FHS mode and Steam

### 7.1 FHS packages: their own sandbox options are not applied

- **What.** `buildFHSEnv` packages run in FHS mode: flatnix builds the
  package's FHS root inside its own sandbox; the package's bubblewrap
  script never runs, and no host `/etc` or host directories are mounted.
  The package's own bubblewrap options (`extraBwrapArgs`,
  `extraPreBwrapCmds`) are not applied: a package does not pick its own
  sandbox grants.
- **Risk.** Functionality: an FHS app that needs a path its own script
  would have bound does not see it. Security: multi-arch roots get the
  `multiarch` filter (1.3).
- **Default.** `fhs.enable = true`. The report lists every dropped option
  with a `CHECK`.
- **How to decide / Recommended.** Grant what is needed with
  `apps.<name>.extraBinds` or `permissions`. `fhs.enable = false` passes
  FHS packages through unsandboxed instead.
- **Evidence.** README Known gaps ("FHS mode");
  [architecture.md §5.10, §6.14](architecture.md#510-fhs-mode-buildfhsenv-packages);
  `vm-fhs-env`, `vm-fhs-libs`.

### 7.2 Steam

- **What.** With `programs.steam.enable`, Steam runs sandboxed as
  `com.valvesoftware.Steam` with Flathub's permissions (all devices,
  `/mnt`, `/media`, `/run/media`, network, display, sound). It needs two
  settings that widen it: relaunches through Spawn (3.3) and X11 next to
  Wayland (2.1).
- **Risk.** `spawn = "all"` lets Steam relaunch itself with a
  caller-chosen `/usr`; `x11 = "flatpak"` gives it X11 with the other X11
  clients' input. Only the offline bootstrap is tested; the client update,
  login, games and Proton are not.
- **Default.** Sandboxed, without the two settings: Steam's start-up check
  then fails.
- **Who is affected.** Steam users.
- **How to decide.** If you use Steam, set both. Without Spawn (next to
  Flatpak without `interceptFlatpakPortal`) Steam stays sandboxed but
  cannot start games on the Steam Linux Runtime.
- **Recommended.**

  ```nix
  security.flatnix.apps.steam = { spawn = "all"; x11 = "flatpak"; };
  ```

  Do not grant compositor IPC sockets for gamescope (6.3).
  `exclude = [ "steam" ]` restores the unsandboxed Steam.
- **Evidence.** README Known gaps ("Steam", "Gamescope with a sandboxed
  Steam"); [spawn.md §5.12, §7](spawn.md); `vm-steam-fhs`; the manual
  checklist in [`tests/vm/README.md`](../tests/vm/README.md).

---------------------------------------------------------------------------
## 8. CLI sandboxes

Opt-in sandboxes for command-line tools and coding agents
(`security.flatnix.cli.<name>`); design and threat model in
[cli-sandbox.md](cli-sandbox.md), decisions in its
[§7](cli-sandbox.md#7-decisions-and-trade-offs).

### 8.1 The project is writable: `protectHostExecuted`

- **What.** The project is read-write. Some host programs run or obey
  project files by themselves (git's repository configuration and hooks,
  direnv's `.envrc` and `.direnv`). `protectHostExecuted` makes the
  well-known ones read-only at the project root when they exist at launch.
  This built-in list is the one deliberate exception to flatnix's rule of
  no per-tool knowledge (owner decision): they are conventions of
  security-critical host tools, not configuration of the sandboxed tool.
- **Risk.** It is defence in depth, not a boundary. Files the tool adds
  are not covered (a `commondir` or `config.worktree`, a nested repository
  recorded as a submodule, a repository in a subdirectory, a half-finished
  rebase), nor repositories below the project root, nor missing paths,
  nor git directories inside the project that a `.git` file points to.
  The tool can read every project file (including untracked secrets) and,
  with `network`, send it anywhere. Commands that change the repository's
  configuration fail inside; setting an upstream fails quietly.
- **Default.** `.git/config`, `.git/config.worktree`, `.git/hooks`,
  `.envrc`, `.direnv`. Mercurial is not on the list.
- **Who is affected.** Every cli entry.
- **How to decide.** Add every file your host runs or loads from your
  projects to `projectReadOnly` (which also masks missing paths). Start
  the tool inside the repository you work on, not a directory of
  checkouts.
- **Recommended.** Keep the default list, add `projectReadOnly` for your
  own hooks and tools, and after a session run git on the project inside
  `flatnix-shell` or inspect `.git` before running git on the host.
- **Evidence.** README
  [Sandboxing CLI tools and coding agents](../README.md#sandboxing-cli-tools-and-coding-agents);
  [cli-sandbox.md §4, §11](cli-sandbox.md); `vm-cli`
  ("protectHostExecuted: worktree and submodule in the project, missing
  paths, turned off", "projectReadOnly", "a planted link cannot choose the
  next project").

### 8.2 `allowNixDaemon`

- **What.** Binds the Nix daemon socket, the host's readable Nix
  configuration and the whole `/nix/store`, and puts Nix on `PATH`.
- **Risk.** The tool can build and realise arbitrary derivations, read the
  whole store and fill the disk. Without `network` the daemon still
  downloads on its behalf, and fixed-output builds run in the host's
  network namespace (loopback services and abstract sockets, with the
  answers in the build log). If `nix.settings.sandbox` is not `true`, it
  can build without Nix's build sandbox. If your user is in
  `nix.settings.trusted-users`, it is equivalent to root.
- **Default.** Off. When it is on, the module warns, with extra warnings
  for an entry without `network`, for `nix.settings.sandbox` other than
  `true`, and for a non-root trusted user (Home Manager: always, since it
  cannot see the setting); the report marks it `CHECK`.
- **How to decide / Recommended.** Only for tools that must run `nix`;
  keep `nix.settings.sandbox = true` and run them as a user that is not in
  `trusted-users`.
- **Evidence.** `modules/cli.nix` (warnings);
  [cli-sandbox.md §5.9](cli-sandbox.md); `vm-cli-grants` ("allowNixDaemon").

### 8.3 Other cli grants

| grant | default | risk |
|---|---|---|
| `network` | off | the host network namespace: anything reachable, loopback services included; abstract sockets only where Landlock is not used |
| `allowSshAgent` | off | every key in your agent can be used, for any host, while the tool runs |
| `portals` | off | a session bus filtered to the desktop portals |
| `allowUserNamespaces` | off | the flatnix-only `userns` seccomp variant: namespaces, `chroot` and the mount calls a nested bubblewrap needs; more kernel attack surface than the GUI option (1.1). Prefer turning the tool's own sandbox off |
| `binds`, `inheritPath`, `permissions` | none | what you grant; a bound configuration file is readable with any token in it |

Evidence: `vm-cli-grants`, `eval-cli`; README (generic grants).

### 8.4 An unsandboxed copy earlier on `PATH`

- **What.** NixOS installs `cli.<name>` wrappers into the system profile
  with high priority, which wins only inside that profile.
- **Risk.** A copy of the same tool in a per-user profile
  (`users.users.<u>.packages`, Home Manager with `useUserPackages`,
  `~/.nix-profile`, `nix profile install`) or `~/.local/bin` comes first on
  `PATH` and runs unsandboxed.
- **Recommended.** Install the tool only through the cli entry, or use the
  Home Manager cli option for that user.
- **Evidence.** README Known gaps ("cli wrappers and per-user profiles").

---------------------------------------------------------------------------
## 9. Smaller trade-offs

These change behaviour more than risk; each is documented where it is
implemented.

| what | risk or cost | default | who is affected / how to choose | evidence |
|---|---|---|---|---|
| Export sanitisation: Flatpak's desktop-entry, action and D-Bus key allowlists, MIME rewriting, search providers disabled, KRunner filter | apps lose features that need dropped keys; other launch points (KDE service menus, file-manager actions, contractor files) are rewritten through the launcher but not key-filtered | on | see the table in architecture.md §5.4.1; no switch, `exclude` gives up the sandbox | [architecture.md §5.4.1](architecture.md#541-export-sanitisation-flatpaks-export-rules); lib check `export-sanitisation` |
| User units: directives outside an allowlist (`Environment=`, `EnvironmentFile=`, ...) removed; drop-ins for foreign units removed; socket paths removed | an app unit loses an environment variable or a path socket | on | set variables with `--env=`; define a needed socket unit yourself | [architecture.md §5.4](architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart) |
| Code that host programs load (shell start-up and completion scripts, Qt/GTK/GStreamer/audio plugin directories) is not exported | packages lose shell completions and plugins for host programs | on | if a host program needs them, `exclude` the package (it then runs unsandboxed) | [architecture.md §5.4](architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart) |
| Extra outputs (`doc`, `dev`, ...) are inert mirrors | a program outside the mirrored trees of a non-installed output is missing | on | `exclude` the package or install that output unwrapped | [architecture.md §5.7](architecture.md#57-wrapper-output-layout) |
| User font and icon directories: a symlink outside the store is not mounted | a user's own link (a synced folder) is ignored with a warning | on | use a real directory or `extraBinds` | [architecture.md §6.3](architecture.md#63-bwrap-argv-canonical-order) (row K) |
| Read-only root (`--remount-ro /`, `$HOME` as tmpfs) | apps that write outside their directories fail | on (`hardening.readOnlyRoot`) | stricter than Flatpak | [architecture.md §6.11](architecture.md#611-hardening-beyond-flatpak-all-) |
| Environment allowlist | host variables an app expects are missing | on | `apps.<name>.envPassthrough` | [architecture.md §6.6](architecture.md#66-environment-allowlist-deliberately-stricter-than-flatpak) |
| ALSA configuration only with sound access | only ALSA's error message changes | on | none | [architecture.md §7](architecture.md#7-parity-table-what-is-exact-and-what-is-different) |
| `documentPortal`, `a11yBus` are global | no per-app `no-documents-portal`/`no-a11y-bus` | on | global switch only | [`TODO.md`](../TODO.md) |
| dconf `[X-DConf]` binds not implemented | apps relying on `migrate-path` do not migrate settings | — | — | README Known gaps |
| Not exercised in tests: pcsc, cups, `per-app-dev-shm`, real Xorg, PulseAudio itself, real GPUs, systemd scope naming, aarch64 hardware | untested paths may differ from Flatpak | — | — | README Known gaps ("Not yet exercised in tests") |
