# 2. Display

Part of [Security trade-offs](../security-tradeoffs.md), which explains
the fields of each entry.

## 2.1 X11 policy: Wayland preferred, X11 only on positive evidence

- **What.** With the default `x11 = "wayland-preferred"`, an app that
  declares Wayland gets no X11 while the session has a Wayland display:
  its `x11` grant becomes `fallback-x11`. It keeps its declared X11 only
  when the build shows that it needs X11: either a complete search of
  what it runs finds no Wayland window code and finds an imported X11
  connection call, or its own environment, its desktop entry's `Exec`
  line or a wrapper it runs sets a toolkit's backend variable to X11 only
  (`SDL_VIDEODRIVER=x11`, `GDK_BACKEND=x11`, `QT_QPA_PLATFORM=xcb`,
  `ELECTRON_OZONE_PLATFORM_HINT=x11`), or a Qt program it runs sets
  `QT_QPA_PLATFORM=xcb` in its own code and Qt's xcb platform plugin is
  there (the strings `QT_QPA_PLATFORM` and `xcb` next to each other in the
  program's read-only data). Every unclear case loses X11. The
  policy never adds a grant, and apps that declare only X11 keep it.
  The opt-in `fhs.x11 = "declared"` (2.4) lets FHS apps keep their
  declared X11 without this evidence.
- **Why.** X11 gives an app the input and windows of every other X11
  client on the same server, including every app that runs on Xwayland.
  It can log their keystrokes, read their windows and inject input.
- **Risk.** Security: keeping X11 for an X11-only client is not a
  boundary. A package that declares X11 and ships an X11-only program keeps
  the X11 it declared, as under Flatpak. The same holds for a package or
  a Flathub manifest that sets a backend variable to X11: the app keeps
  the X11 it declared even if it carries Wayland code, and even if the
  variable belongs to a toolkit it does not use. The in-code Qt rule is
  the weakest of these signals: it reads two strings next to each other,
  not the call that sets the variable, so it cannot see a condition around
  that call, and two strings that happen to be close together in a program
  that never sets the variable would count. It skips Qt libraries and
  programs with Qt linked in, whose own code keeps these strings together,
  and it needs Qt's xcb plugin. A false match keeps only the X11 the app
  declared, which Flatpak would give it. For an app that shares the
  network, withholding X11 holds only while Landlock's abstract-socket
  scope applies (1.2): Linux 6.12 or later, Landlock in `lsm=`, and a
  `bwrap` that is not setuid. Without it the X server's abstract socket
  `@/tmp/.X11-unix/X<n>` stays reachable, and the launcher only warns. An
  X server that accepts local clients without a cookie (wlroots' Xwayland)
  then gives the app full X11 access. Only `x11 = "deny"` and
  `landlock = "require"` refuse to start in that case. An app that keeps
  X11 and shares the network gets only the signal scope, so none of its
  abstract sockets are scoped, as under Flatpak. That covers about 590 of
  the roughly 900 X11-only Flathub apps, plus those of the about 230 apps with `wayland` and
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
- **Default.** `wayland-preferred`. In the database snapshot, about 1,140 Flathub
  apps get X11 on a Wayland session under Flatpak. Under this policy the
  roughly 900 X11-only apps still do, plus those of the about 230 apps with `wayland` and
  `x11` (without `fallback-x11`) that the build shows to be X11-only
  clients or forced to X11. Two of those 230 force X11 in their Flathub
  `environment` (`GDK_BACKEND=x11`, `ELECTRON_OZONE_PLATFORM_HINT=x11`);
  in nixpkgs a349d4b, the wrappers of ppsspp (`SDL_VIDEODRIVER=x11`) and
  viber (`QT_QPA_PLATFORM=xcb`) and the launch script of cura-appimage
  force it for three more, and Zoom's launcher sets `QT_QPA_PLATFORM=xcb`
  in its own code. With `x11 = "deny"` none do; apps with the network then need
  Landlock (1.2). When X11 came only from `fallback-x11` while a
  `wayland-N` socket in `$XDG_RUNTIME_DIR` accepts a connection, the app
  keeps X11 and the launcher warns, naming the socket and how to import
  `WAYLAND_DISPLAY`; under `x11 = "flatpak"` or `XDG_SESSION_TYPE=x11` it
  only logs this with `FLATNIX_DEBUG=1`.
- **Who is affected.** The report marks every app whose X11 grant was
  rewritten with `x11 -> fallback-x11` (a `NOTE` when the build found
  Wayland client code, else a `CHECK`) or `CHECK: X11 removed`. Apps
  that keep X11 are marked `NOTE: X11 app` or `NOTE: X11 kept`; the
  `NOTE: X11 kept` line names the X11 connection call or the backend
  setting and where it is set. Keeping the X11 an app declares is what
  Flatpak does, so these are `NOTE`s.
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
- **Evidence.** [X11 policy](../flatpak-comparison.md#x11-policy) in the
  Flatpak comparison; [Apps that need X11](../apps.md#apps-that-need-x11);
  [wayland-only.md §2.6](../wayland-only.md#26-x11-client-detection);
  [Landlock IPC scoping](../flatpak-comparison.md#landlock-ipc-scoping).
  Checks: `vm-x11-policy`, `lib/tests/test_mkprofile.py`; `lib-tests`
  (`x11-detect-forced*`: a wrapper script, a binary wrapper, the app's
  environment and an `Exec` line that force an X11 backend keep X11, also
  behind an FHS launcher whose runScript names the wrapper by its path in
  the root, a default or a list that names Wayland does not;
  `x11-detect-forced-in-code`: a program that calls
  `setenv("QT_QPA_PLATFORM", "xcb", 1)` keeps X11 when its package ships
  Qt's xcb plugin, and `x11-detect-forced-in-code-no-plugin`: not without
  it; `x11-detect-fhs-root-lib`: an FHS program that imports `XOpenDisplay`
  and links Wayland window code from the root's `/usr/lib` does not keep
  X11); `vm-landlock`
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

## 2.2 X11 over TCP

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
    access `NOTE: X11 withheld, but network + home access`, because the
    build cannot see the host; the NOTE points at the launch-time warning.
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
  access or network. The report's `NOTE` lists the apps that would get
  full X11 if a listener appeared.
- **Recommended.** Do not let the X server listen on TCP (the default of
  current Xorg and Xwayland), and do not forward X11 over ssh on a host
  that must not expose X11. Keep `-listen tcp` out of
  `services.xserver.displayManager.xserverArgs` and keep the warning on:

  ```nix
  services.openssh.settings.X11Forwarding = false; # the NixOS default
  security.flatnix.warnHostX11Exposure = true;     # the default
  ```

- **Evidence.** [X11 over TCP](../apps.md#x11-over-tcp);
  [wayland-only.md §8.8](../wayland-only.md#88-tcp-x-displays). Checks:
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

## 2.3 Wayland security context falls back to the raw socket

- **What.** With `wayland.securityContext = "auto"`, flatnix gives the app
  a Wayland connection through `wp_security_context_v1` (engine
  `org.flatpak`, the app ID set by the launcher) when the compositor
  supports it. Otherwise it binds the raw Wayland socket, as Flatpak does.
  When the compositor offers the protocol but setting up the context
  fails, `auto` gives the app no Wayland socket, as Flatpak does, and no
  X11 either: the X11 fallback depends on whether the host has a Wayland
  display, not on whether the context was created. flatnix keeps this
  rather than falling back to the raw socket or to X11, because either
  would hand the app more than it gets when the context works; it warns
  instead (below). `"require"` refuses to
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
  inherit it. On Flathub only `org.fcitx.Fcitx5` (1 of about 4,200 apps) has
  this grant.
- **Default.** `auto`. When `auto` falls back to the raw socket and that
  socket offers privileged globals, the launcher prints one warning per
  launch that names them. The warning goes to stderr, and also to the
  journal when stderr is neither a terminal nor the journal already (an
  app started from a menu, a portal or autostart; `journalctl -t
  flatnix-run`). The same holds for every other launcher warning:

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

  When the compositor offers the protocol but the context fails (the
  compositor refuses it, or `$XDG_RUNTIME_DIR` is full), `auto` warns with
  the reason, and the notice of a failed start names it instead of the
  app's grants:

  ```
  flatnix-run[<app ID>]: warning: Wayland security context failed (<reason>):
  <app ID> gets no Wayland socket, and a fallback-x11 grant gives it no X11
  either; check that the compositor works and that $XDG_RUNTIME_DIR is
  writable and not full, or set wayland.securityContext = "off" to use the
  raw socket (see docs/security-tradeoffs.md 2.3)
  ```

  `"off"` there is a trade: the app then always gets the raw socket, with
  the risk above.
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
- **Evidence.** [Same as Flatpak](../flatpak-comparison.md#same-as-flatpak),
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

## 2.4 X11 for FHS apps: `fhs.x11`

- **What.** `fhs.x11 = "declared"` lets every app in FHS mode (a
  `buildFHSEnv` package, 7.1) that declares both Wayland and X11 keep its
  X11 under `x11 = "wayland-preferred"`. Its profile then carries
  `x11 = "flatpak"`, as if `apps.<name>.x11 = "flatpak"` were set for it.
  It never adds an X11 grant the app did not declare. It does not apply
  to apps outside FHS mode, to an app whose `apps.<name>.x11` is set (that
  setting wins, also `"wayland-preferred"`), or when the global `x11` is
  `"flatpak"` or `"deny"`.
- **Why.** The X11 policy keeps an app's X11 only when the build shows that
  it is an X11-only client (2.1). For FHS apps that proof is often
  impossible: game launchers and similar clients download their toolkits,
  runtimes and games at run time. The build follows each launcher's
  runScript into the FHS root (`runScript = "/bin/<name>"` is the program
  the root links there), and resolves that program's libraries in the
  root's library directories as its `ld.so.cache` does, so a vendor build
  whose program, wrapper and libraries are in the store gets the same
  detection as any other app, a wrapper that sets `QT_QPA_PLATFORM=xcb`
  included. A library the program needs that the root does not hold
  makes the search incomplete, and then X11 is not kept on X11-client
  evidence alone (wayland-only.md 2.6). What is downloaded at run time
  stays unseen. Under the default such an app loses X11 and may show no
  window on a Wayland session. The option makes the choice explicit and
  global instead of one `apps.<name>.x11 = "flatpak"` per app.
- **Risk.** Security: each FHS app that keeps X11 gets the input and
  windows of every other X11 client on the same server, including every
  app that runs on Xwayland. It can log their keystrokes, read their
  windows and inject input. Together with the network, Landlock then
  scopes only signals, so the host's abstract Unix sockets stay reachable
  from that sandbox (1.2). The option widens every FHS app that declares
  X11, not only the one you had in mind; FHS apps are the ones that run
  code the build never saw. Breakage: none; the option only keeps grants.
- **Default.** `"policy"`: FHS apps follow the X11 policy like every other
  app, and the wrappers are the same as without the option. Steam still
  needs its own `apps.steam.x11 = "flatpak"` (7.2).
- **Who is affected.** Only configurations that set `fhs.x11 = "declared"`,
  and in them only FHS apps that declare `wayland` and `x11` without
  `fallback-x11`. The report marks each one with `NOTE: X11 kept
  (fhs.x11 = declared)`, and with `NOTE: X11 + network: abstract-socket
  scoping off` when it also has the network. The manifest's
  `x11.action` is `kept-fhs-declared`.
- **How to decide.** Count the FHS apps you run that declare X11 next to
  Wayland, and ask whether each of them needs X11. With one or two (Steam
  alone, for example), set `apps.<name>.x11 = "flatpak"` for those only.
  With several FHS launchers that all need X11, the global option saves
  the per-app lines, and `apps.<name>.x11 = "wayland-preferred"` takes X11
  back from one that works on Wayland.
- **Recommended.** Keep the default and give X11 per app:

  ```nix
  security.flatnix.apps.steam.x11 = "flatpak"; # with the rest of 7.2
  ```

  If you set the option, keep `landlock = "auto"` or `"require"` so that
  FHS apps without X11 still have the abstract-socket scope:

  ```nix
  security.flatnix = {
    fhs.x11 = "declared";
    landlock = "require"; # needs Linux 6.12 or later with landlock in security.lsm
  };
  ```
- **Evidence.** [Apps that need X11](../apps.md#apps-that-need-x11) and
  [`buildFHSEnv` packages](../apps.md#buildfhsenv-packages). Checks:
  `lib/tests/test_mkprofile.py` (`DisplayPolicyLayer`: an FHS app keeps
  its declared X11 whatever the detection would find; the default, a
  non-FHS package, a group of the package outside FHS mode, a per-app
  `x11`, a global `deny` and apps that declare no `x11` are unchanged; the
  report line); `lib-tests` (`fhs-x11-declared`, `fhs-x11-policy`,
  `fhs-x11-declared-non-fhs`, `fhs-x11-spec`: the setting is in the
  wrapper spec only when it is `"declared"`); `eval-option-plumbing` (the
  default and the setting reaching an FHS package's spec); `vm-x11-policy`
  (with the option set, an FHS app that declares Wayland and X11 gets
  `x11 = "flatpak"` in its profile, reaches X11 on a Wayland session and
  on one without Wayland, and its report line carries the `X11 kept
  (fhs.x11 = declared)` NOTE; an FHS app with
  `apps.<name>.x11 = "wayland-preferred"` and a non-FHS app of the same
  shape still lose X11 on a Wayland session).
