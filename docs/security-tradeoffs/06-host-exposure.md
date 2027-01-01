# 6. Host exposure

Part of [Security trade-offs](../security-tradeoffs.md), which explains the
fields of each entry.

## 6.1 Host theming

- **What.** With `hostTheming` (on by default) every app can read, at every
  launch:
  - the GTK themes and KDE colour schemes of the system and of your Nix
    profiles
  - `$XDG_DATA_HOME/themes`, `~/.themes` and `~/.icons`
  - your `gtk-3.0` and `gtk-4.0` configuration (without `bookmarks` and
    `servers`) and `kdeglobals`
  - the configuration and theme directories named like the selected Qt plugins

  Qt apps also load the platform-theme and style plugins your environment
  selects. These run as code from your Nix profiles' store paths, and load only
  when they are linked against the app's qtbase. Flatpak shows none of this
  without a `--filesystem` grant.
- **Why.** Sandboxed apps then look like the rest of your desktop.
- **Risk.** Flatpak does not have this read-only exposure.
  - Every app can see what is in those files: theme names, colours and Qt tool
    configuration, which may contain paths.
  - Qt apps run plugin code that your environment selects, not the app's
    package.
  - An app that can write these locations (a `home` or `xdg-config` grant) can
    already change what your unsandboxed GTK and Qt apps load.

  Entries outside the store are opened without following links and bound by
  file descriptor. Links are followed only into the store or your theme
  directories. Nothing in `$XDG_RUNTIME_DIR` is mounted.

  The theming mounts go below the resolved path of the app's own
  `~/.var/app/<appId>/config`, which the app can write. An app that replaces it
  with a link moves these read-only mounts to another place inside its own
  sandbox. That shows it nothing more, because the content is the same theme
  configuration. Missing directories are created only inside the app's own data
  directory. An ephemeral run does not look at the real `~/.var/app/<appId>` at
  all.
- **Default.** On.
- **Who is affected.** Every app. The report lists the apps with host theming
  on and off.
- **How to decide.** Turn it off where an app should see nothing of your
  desktop configuration.
- **Recommended.** The default. Set `apps.<name>.hostTheming = false` for the
  apps you distrust most, or `hostTheming = false` for Flatpak's behaviour.
- **Evidence.** [Theming](../desktop-integration.md#theming) and
  [architecture.md
  §6.13](../architecture.md#613-host-theming-optionshosttheming-).
  - `vm-theming`: what the sandbox sees with theming on and off, and that the
    host's `~/.var/app` is unchanged.
  - `vm-theming-qt`: the Qt plugins.
  - `vm-cli`: no host theming in CLI sandboxes.

## 6.2 `filesystems=host` and `host-root`

- **What.** As in Flatpak, `host` and `host-root` bind the host's `/` at
  `/run/host/root`, and `host` implies `host-root`. Your runtime directory is
  part of that tree, with every socket in it:
  - the raw session bus, and through it `org.freedesktop.systemd1` and
    `org.freedesktop.Flatpak`, which runs host commands
  - the compositor's Wayland socket without the security context
  - the compositor's IPC socket (`$SWAYSOCK`, `$NIRI_SOCKET`, Hyprland's)
  - PipeWire and PulseAudio

  The raw system bus socket (`/run/dbus/system_bus_socket`) is in that tree
  too, without the proxy's filter. flatnix masks only `/nix` and its own and
  Flatpak's bookkeeping directories there.

  `:ro` does not help. `connect()` works on a read-only bind, so `host:ro`
  reaches the same sockets. A writable `host` also covers your home directory
  with its shell start-up files.
- **Why.** flatnix applies Flathub's grants as Flatpak does (4.2). Dropping
  these would break the file managers, IDEs and other tools that use them.
  flatnix does not mask the sockets under `/run/host/root`. A mask is a list of
  known socket names and misses the next service. A writable `host` can change
  `~/.bashrc` anyway. So the report marks these apps instead.
- **Risk.** An app with one of these grants, read-only included, can run
  commands on the host through the session bus or a compositor's IPC socket.
  The sandbox does not contain it.
- **Default.** Applied as Flathub declares them. The report marks every group
  that keeps `host` or `host-root` in any mode, from Flathub, from
  `nix-overrides` or from `apps.<name>.permissions`. The mark is `CHECK: not
  meaningfully sandboxed: <grant> reaches the raw session bus and the
  compositor, PipeWire and PulseAudio sockets in your runtime directory, even
  read-only`. It tells you to remove a grant you added, or to revoke Flathub's
  with `--nofilesystem=`.

  The manifest and `report.json` list them as `hostGrants`. Flathub's grants
  are also in `broadGrants` (4.2). Grants you add are also listed as
  runtime-directory grants (6.3). Their row shows this one `CHECK` for them,
  not three.
- **Who is affected.** In the database snapshot, more than 430 apps have `host`
  on x86_64: about 375 read-write and about 60 read-only. On aarch64 one more
  app has `host:ro`. None has `host-root` directly. Find yours with the
  report's `CHECK: not meaningfully sandboxed` lines or `hostGrants` in
  `report.json`.
- **How to decide.** Ask whether you would run the app unsandboxed. If not,
  replace the grant with the directories it needs. Narrowing it to `host:ro` is
  no safer.
- **Recommended.** `apps.<name>.permissions = [ "--nofilesystem=host"
  "--filesystem=xdg-documents" ];`, with the directories the app needs in place
  of `xdg-documents`. Use `--nofilesystem=host-root` the same way for
  `host-root`. If the app also has a `home` grant, revoke it as well.
  `--nofilesystem=host` leaves it in place (4.2).
- **Evidence.** [`filesystems=host` and
  `host-root`](../flatpak-comparison.md#filesystemshost-and-host-root) and
  [architecture.md
  §7](../architecture.md#7-parity-table-what-is-exact-and-what-is-different).
  - The bind and its masks: `host_root` in `launcher/src/run/exports.rs`, unit
    test `host_root_masks_guarded_runtime_dirs`.
  - `HostGrants` and `RuntimeDirGrants.test_host_grants` in
    `lib/tests/test_mkprofile.py`.
  - `lib-tests`: the report of `gnome-text-editor`, whose Flathub entry has
    `host`.
  - `report-user-home-grants`: `host-root:ro` added by the configuration.

## 6.3 Grants you add: writable home and runtime-directory grants

- **What.** flatnix applies every grant you add.
  - A writable grant into your home lets the app change files that unsandboxed
    programs load, such as scripts on `PATH`, plugins, extensions and
    configuration.
  - A grant into `$XDG_RUNTIME_DIR` reaches host services' sockets, also when
    read-only, because `connect()` works on a read-only bind.
  - A compositor's IPC socket (`$NIRI_SOCKET`, `$SWAYSOCK`, Hyprland's) can
    start programs outside any sandbox.

  From Flathub's own grants, flatnix drops the sockets that lead out of the
  sandbox and writable places whose contents the host runs (4.3). Writable
  grants of the keyring's, GnuPG's and PulseAudio's runtime directories become
  read-only. It applies the other narrow ones.
- **Why.** Your configuration is trusted.
- **Risk.** A way out of the sandbox, under Flatpak as under flatnix.
- **Default.** Applied. The report marks with a `NOTE` every writable home
  grant and every runtime-directory grant that your `apps.<name>.permissions`
  or `extraBinds` add (`userHomeGrants` and `runtimeDirGrants` in
  `report.json`).
  - Absolute paths under `/home`, `/root` and `/var/home`, and `/var` itself,
    count as home grants, in any user's home. `/homework` does not.
  - `host` and `host-root` count as runtime-directory grants in any mode,
    because they carry the runtime directory under `/run/host/root`. Their row
    shows the `not meaningfully sandboxed` mark of 6.2 in place of the home and
    runtime-directory lines.
  - `extraBinds` refuses the sources `/`, `/run` and `/run/user`. They hold the
    runtime directory with the bookkeeping directories that `host` masks and a
    bind does not.
  - A compositor IPC socket (4.3) gets its own `NOTE: compositor IPC socket:
    runs programs outside any sandbox`. Flathub's own grants of these sockets
    are dropped (4.3).
  - Flathub's other narrow runtime-directory grants, such as
    `xdg-run/pipewire-0`, are applied without a mark.
- **Who is affected.** Configurations that add such grants.
- **How to decide.** Prefer read-only grants or the file chooser, and grant the
  narrowest directory. For the runtime directory `:ro` changes nothing, and
  `host:ro` is no safer than `host` (6.2).
- **Recommended.** Never grant a directory that an unsandboxed program loads
  code or settings from, or one on your `PATH`. Never grant a compositor IPC
  socket.
- **Evidence.** [Sharing data with unsandboxed
  programs](../configuration.md#sharing-data-with-unsandboxed-programs) and
  [Gamescope](../apps.md#gamescope).
  - `report-user-home-grants`: absolute home paths, an `extraBinds` source
    under `/home`, `host-root:ro`, `xdg-run/hypr`.
  - Unit tests in `lib/tests/test_mkprofile.py`: `UserHomeGrants`,
    `RuntimeDirGrants`, `HostGrants.test_report_user_added`, and
    `test_bind_and_fs_canonicalization` for the refused `extraBinds` sources.

## 6.4 The document portal asks the installed Flatpak

- **What.** For FileChooser exports, xdg-desktop-portal asks the installed
  Flatpak with the same app ID for its file access. It does not ask flatnix.
  Without such a Flatpak, the `flatpak` shim answers `flatpak info
  --file-access` from the flatnix profile, if the shim is the `flatpak` the
  portal runs.
- **Why.** xdg-desktop-portal makes this check, not flatnix. The shim leaves an
  app ID that is also an installed Flatpak to the real flatpak, as it does for
  `flatpak run`.
- **Risk.** With a broader Flathub copy installed, the portal may return a host
  path that the flatnix sandbox can't open. It never happens the other way
  round. A wrong answer from the shim has the same effect at worst. The answer
  grants nothing, and it comes from the export code a launch uses
  (`run/info.rs`).
- **Default.** No switch.
- **Who is affected.** Only users with the same app installed as a Flatpak
  (4.5).
- **How to decide.** Choose Flatpak or flatnix for each app.
- **Recommended.** One installation per app.
- **Evidence.** [The document portal asks the installed
  Flatpak](../flatpak-comparison.md#the-document-portal-asks-the-installed-flatpak).
  - A positive answer only makes the portal return the host path instead of a
    document (`XDP:document-portal/document-portal.c` `app_has_file_access`).
  - The shim's answer: `launcher/tests/shim_cli.rs`.
  - Open item in [`TODO.md`](../../TODO.md): "Document portal file access".

## 6.5 Network control: a private namespace through pasta

- **What.** Set `apps.<name>.network` to `"no-loopback"` or `"no-lan"` to give
  an app its own network namespace. The app must have the network
  (`--share=network`). For a CLI sandbox the option is
  `cli.<name>.networkMode`, with `network = true`. It uses the same code path.
  It is off by default, and every app then keeps the host's namespace, as under
  Flatpak.

  bubblewrap creates the namespace, and [pasta](https://passt.top/) (passt)
  connects it to the outside through ordinary sockets of the host. The launcher
  starts pasta with the host's loopback unmapped (`--map-host-loopback none`)
  and without port forwarding in either direction (`-t none -u none -T none -U
  none`). With both modes:
  - The app reaches neither services on `127.0.0.1` and `::1` of the host nor
    the host's abstract Unix sockets.
  - Nothing outside can connect to a port the app listens on.
  - DNS queries to the two addresses in the sandbox's `/etc/resolv.conf` (port
    53 only) go to the host's first resolver. That also works when it listens
    on the host's loopback. The other ports of the two addresses are refused.
  - Policy-routing rules in the namespace refuse every address the host's
    interfaces have at launch with `EACCES` (see Risk).
  - A packet filter in the namespace (an nf_tables output chain) drops the
    destinations the mode refuses, for every socket and protocol (see Risk).

  `"no-lan"` adds rules that refuse more destinations with `EACCES`, before any
  route is looked up:
  - Private (`10/8`, `172.16/12`, `192.168/16`), shared-address (`100.64/10`),
    link-local (`169.254/16`, `fe80::/10`), unique-local (`fc00::/7`),
    site-local (`fec0::/10`) and multicast destinations.
  - Every network the host's interfaces are on when the app starts, taken from
    the kernel's address list. This covers a global IPv6 prefix, usually the
    `/64` the router advertises, where home devices have public IPv6 addresses.
    It also covers a LAN with public IPv4 addresses. Prefixes shorter than `/8`
    (IPv4) or `/32` (IPv6) are left out. No local network is that large, and
    refusing one would cut the app off much of the internet.
- **Why.** Under Flatpak an app has the host's network or none. With the host's
  network it can talk to every device on the LAN and to every local service
  that trusts connections from the loopback (6.6). Such services are databases,
  development servers, printer and admin interfaces, other apps' local APIs and
  an X server on TCP. Abstract Unix sockets belong to the network namespace. A
  private namespace therefore also closes them on kernels without Landlock's
  abstract-socket scope
  ([1.2](01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
- **Risk.**
  - **DNS stays open.** The app can send any query to the host's resolver and
    reach whatever names it answers, LAN names included. It can't connect to a
    LAN address under `"no-lan"`. A resolver on the host's loopback
    (systemd-resolved, dnsmasq, a local cache) is reachable on port 53 only.
    Under `"no-lan"` the exemption for the two resolver addresses covers port
    53 over UDP and TCP only. With systemd-resolved the app can also use its
    Varlink socket, as under Flatpak. The host's `search`, `domain` and
    `options` lines are copied into the sandbox's `/etc/resolv.conf`.
  - **Addresses the host gets later.** pasta connects from the host. If the app
    connects to a host address that is not in the namespace, the connection
    arrives over the host's loopback interface. Firewalls usually accept
    everything there. The host's inbound firewall does not apply. Take a
    service that listens on all addresses (`0.0.0.0`, `::`) and is firewalled
    from the LAN. It would be reachable through any such address. That can be a
    public one or that of a second interface, a container or VM bridge or a
    VPN. Both modes therefore refuse every address the host's interfaces have
    when the app starts. The address pasta copies into the namespace names the
    namespace itself, not the host.

    An address the host gets later is not covered until the app is restarted.
    Examples are a new IPv6 temporary address after rotation, a VPN that comes
    up or a new DHCP lease. A long-running app can learn such an address, for
    example from a service on the internet that echoes the source address of
    its connections. It can then reach the host's wildcard services through it.
    Bind such services to the addresses that need them, or restart the app
    after the host's addresses change.

    The host's addresses are those its interfaces list, and the IPv6
    subnet-router address of each of their networks. An address that only a
    local route gives the host (`ip route add local ...`) is not covered.
  - **Routing rules alone would not hold.** They don't cover multicast and
    broadcast on the interface in every case. An IPv4 socket can also name its
    output interface (`SO_BINDTODEVICE`, `IP_PKTINFO`, `IP_UNICAST_IF`), which
    needs no privilege. Linux then ignores that a rule refused the destination
    and sends the packet on that interface. For multicast a bound source
    address is enough. The packet filter is therefore the barrier. The routing
    rules give ordinary sockets a clear error (`EACCES`) at once. Where only
    the filter applies, a UDP send fails with `EPERM` and a TCP connect times
    out.

    The filter also drops loopback addresses sent to pasta. It passes DNS (port
    53) to the two resolver addresses and whatever stays on the namespace's own
    loopback device. It also passes IPv6 neighbour discovery, which the kernel
    needs to reach the gateway and an app can't send.
  - **`"no-loopback"` allows the LAN**, and so multicast to it. The host
    receives what is sent to a group it joined, and it is always in
    `224.0.0.1`. Such a packet can reach any UDP service of the host that
    listens on all addresses, though no answer comes back. It arrives on the
    LAN interface, so the host's inbound firewall applies, as for any device on
    the LAN. Use `"no-lan"` where that matters.
  - **Host services act for the app.** The option restricts only the app's own
    sockets. Host services the app may use still reach the LAN and the host's
    loopback on its behalf. These are systemd-resolved's Varlink socket and
    gssproxy when the app has them. D-Bus names it may talk to also count, such
    as Avahi, printing (CUPS) and GVfs (`org.gtk.vfs.*`), which mounts `smb://`
    and `http://` shares. PipeWire or PulseAudio network modules on the host
    stream wherever they are configured to. Deny those names and sockets as
    well where they matter.
  - **Networks `"no-lan"` misses.** It covers the fixed private ranges and the
    networks of the host's interfaces at launch. A network the host joins later
    is not covered until the app is restarted. Examples are a VPN that connects
    after the app started, a new IPv6 prefix after the router renumbers or
    another Wi-Fi. It also does not cover a LAN the host is not itself on. That
    can be a second home subnet behind a router or a public-address network
    reached through a VPN route. A NAT64 gateway that maps into the LAN is not
    covered either. An IPv6 address that holds an IPv4 LAN address (NAT64's
    `64:ff9b::/96`, 6to4's `2002::/16`) passes under `"no-lan"`. It reaches
    that device if the network translates it. Name allowlists, VPN and Tor
    routing are not part of this version.
  - **pasta runs outside the sandbox** as your user. There is one process per
    instance, in the app's systemd scope when `systemdScope` is on. It exits
    about a second after the sandbox. A pid reused within that second keeps it
    until its next check, connected to nothing. It handles the app's traffic,
    so a flaw in it is reachable from the app. pasta isolates itself (its own
    namespaces, seccomp, no capabilities) to limit that. It costs some memory
    per instance and some throughput.
  - **Set-up.** The filter, the rules and pasta are set up after bubblewrap has
    made the namespace and before the app starts. The filter is in place before
    pasta connects the namespace. If a step fails, the launcher kills the
    sandbox before bubblewrap goes on. The app never starts on the host's
    network or without its rules. This also holds if the launcher itself is
    killed during the set-up, because bubblewrap goes on only when the launcher
    tells it to ([architecture.md
    §6.3](../architecture.md#63-bwrap-argv-canonical-order)).

    A short-lived helper that joins the namespace's owning user namespace
    writes the rules and the filter over netlink. The app holds no capability
    there, and a user namespace it creates gives it none. So it can't change
    them.
  - **Kernel support.** Both modes need policy routing
    (`CONFIG_IP_MULTIPLE_TABLES`) and nf_tables (`CONFIG_NF_TABLES`,
    `CONFIG_NF_TABLES_IPV4`, and `CONFIG_NF_TABLES_IPV6` with IPv6) in the
    kernel. Common distribution kernels and NixOS's have them. The kernel loads
    the nf_tables module by itself. Where that is prevented, an app with either
    mode does not start. A module blacklist does that, and so does
    `security.lockKernelModules` when the module is not loaded at boot. There
    is no fallback to the routing rules alone.

    A kernel with IPv6 but without `CONFIG_IPV6_MULTIPLE_TABLES` takes no IPv6
    rules. pasta then leaves IPv6 unconnected (`--ipv4-only`) and the app has
    IPv4 only.
  - **Spawn sub-sandboxes** of the app (`flatpak-spawn --sandbox`, zypak's
    renderer and utility processes) get no network. They can't join the app's
    namespace, and the host's would undo the setting. Chromium's and Electron's
    children already ask for none. A relaunch through Spawn (`spawn = "all"`)
    gets its own private namespace, as a new launch would.

  What breaks under either mode:
  - LAN discovery (mDNS, SSDP, printers, casting). `"no-lan"` refuses
    multicast. Under `"no-loopback"` it leaves, but no answer comes back
    through pasta.
  - Logins that redirect to a port the app listens on at `127.0.0.1`. The
    browser outside can't reach it.
  - Logins of host programs that open the app (a browser) on a callback at
    `http://127.0.0.1:<port>` on the host. The app can't reach it.
  - X11 or PulseAudio servers on TCP.
  - Anything on the host that the app should reach over the loopback, such as a
    local proxy or a local language model server.
- **Default.** Off (`null`). The app has the host's network namespace, as in
  Flatpak.
- **Who is affected.** Only apps with the option set and the network granted.
  An app without the network is unchanged, because its namespace has only a
  loopback. The option takes effect if a runtime override later grants the
  network. CLI sandboxes get it with `cli.<name>.networkMode` (off by default,
  needs `network = true`). See [cli-sandbox.md
  §5.7](../cli-sandbox.md#57-network).
- **How to decide.**
  - Use `"no-loopback"` for apps that need the internet but no local services.
    Examples are browsers you do not develop with, chat clients and media
    players that stream.
  - Use `"no-lan"` for apps that should not see your local network at all, such
    as untrusted or proprietary clients and apps that scan the network.
  - Keep the default for apps that cast, print through the network, discover
    devices, sync with a local server or log in through a loopback redirect.
  - For a CLI sandbox with the network, such as a coding agent, use `"no-lan"`
    when it needs only its vendor's API and package registries. A prompt
    injection then can't reach your local databases, development servers or
    home devices. Keep the default if it must reach a local service or log in
    through a callback on `127.0.0.1`.
- **Recommended.** The default for most apps. Use `"no-lan"` for networked
  coding agents and for the apps you trust least that need only the internet.
- **Evidence.** [Network control](../configuration.md#network-control). The
  code is `launcher/src/run/netns.rs`.
  - Its unit tests check pasta's arguments as an invariant. Another test adds
    the rules in a real namespace. It checks that private destinations, a host
    address and a device on the host's own network get `EACCES`. So does a
    resolver address on a port other than 53.
    `no_lan_refuses_the_hosts_own_networks` derives the host's networks from a
    fake address list. `filter_verdicts` runs the packet filter's rules on
    sample packets. `filter_stops_sockets_bound_to_the_interface` loads them
    into a real namespace. There bound sockets get past the routing rules but
    not past the filter, and a nested user namespace can't remove it. Others
    check that the sandbox never runs after a failed set-up or when the
    launcher dies during it. IPv6 without rules is never connected.
  - `vm-network` uses two VMs. The host's loopback listener and abstract socket
    are refused. A wildcard listener of the host is not reached through the
    host's addresses. The LAN works under `"no-loopback"` and gives `EACCES`
    under `"no-lan"`. So do IPv6 unique-local and site-local addresses and a
    neighbour on the host's own public IPv4 subnet and IPv6 /64. An
    internet-like address behind a router works, and so does DNS through a
    loopback resolver. The app can't delete or add routing rules or delete the
    packet filter. No port of the app is reachable from the host, and no pasta
    outlives its sandbox. With `rp_filter` 0 and 2, sockets that name their
    interface or source address are refused as well, and packet sniffers on the
    host and the LAN peer see nothing arrive. On a kernel without nf_tables
    both modes refuse to start.

## 6.6 Apps with the network reach services on the host's loopback

- **What.** An app with the network (`--share=network`) shares the host's
  network namespace by default, as under Flatpak. Like any unsandboxed program
  of yours, it can reach every TCP and UDP service that listens on the host's
  loopback (`127.0.0.1`, `::1`) or on all addresses. It needs no other grant
  for:
  - CUPS on `localhost:631`, without `--socket=cups`. cupsd's usual
    configuration accepts print jobs and queue queries from the loopback
    without a password.
  - A local database, cache or message broker (PostgreSQL, MySQL, Redis).
  - A development server, a local language model server, a local proxy or the
    web interface of a service you run.
  - The debugging port of an unsandboxed program (a browser started with remote
    debugging, a Node.js inspector), which runs code outside any sandbox.
  - An X server on TCP ([2.2](02-display.md#22-x11-over-tcp)).

  The app can also listen on a port of the host's loopback, where your
  unsandboxed programs connect to it as to any local service. It reaches the
  host's abstract Unix sockets where Landlock is not used
  ([1.2](01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
  Landlock's scoping covers abstract sockets and signals, not TCP or UDP.
  `apps.<name>.network = "no-loopback"` (6.5) takes all of this away from an
  app.
- **Why.** Flatpak behaves the same way, and Flathub's grants assume it. A
  private namespace costs one pasta process per instance (6.5) and breaks
  things some apps rely on. Examples are logins that redirect your browser to a
  port of the app, LAN discovery, casting and a proxy on the host's loopback.
  Inside a sandbox that shares the host's namespace, filtering TCP by port is
  not practical, and filtering by address is not possible (2.2 explains why).
  So the choice per app is the host's namespace or a private one.
- **Risk.** A local service that trusts every connection from the loopback (no
  password, or one stored nowhere else) trusts every app with the network. The
  app can read and change what such a service holds, or print. Through a
  debugging port it can run code on the host.

  A service that authenticates its clients is as safe from the app as from any
  other local program. Services reachable only over a Unix socket in a path the
  app can't see (CUPS's `/run/cups/cups.sock`, PostgreSQL's socket directory)
  are not reachable this way. CLI sandboxes with `network` share the host's
  namespace the same way ([8.3](08-cli-sandboxes.md#83-other-cli-grants)).
  `cli.<name>.networkMode` changes it (6.5).
- **Default.** The host's network namespace for every app with the network, as
  under Flatpak (`network = null`). An app without the network has its own
  namespace with only a loopback and reaches none of this.
- **Who is affected.** Every app with `--share=network`. In the database
  snapshot that is about 2,600 of 4,200 apps (about 60 %), plus any app you
  grant the network. `flatnix permissions <appId>` lists the grant. On the
  host, `ss -ltnu` lists the listeners. Those on `127.0.0.1`, `::1`, `0.0.0.0`,
  `::` or `*` are reachable.
- **How to decide.** Look at what listens on the host's loopback. Ask for each
  listener whether it lets in any local program without a password. If none
  does, the default costs little. If one does, make the service authenticate or
  let it listen on a Unix socket only. Or take the loopback away from the apps
  that do not need it.
- **Recommended.** Keep local services behind authentication or on Unix
  sockets. If a listener on the host's loopback lets in local programs without
  a password, set `apps.<name>.network = "no-loopback"`. Do that for apps that
  need the internet but nothing on the host. Otherwise keep the default. Use
  `"no-lan"` for the apps you trust least (6.5). A browser under
  `"no-loopback"` can't complete logins that send it to a callback on the
  host's loopback (6.5). Revoke the network with `apps.<name>.permissions = [
  "--unshare=network" ];` from apps that do not need it at all.
- **Evidence.** [Network control](../configuration.md#network-control).
  - `vm-network`, subtest "net (host namespace): loopback, abstract socket, LAN
    and internet": an app with the network, Wayland and IPC has Landlock off.
    It connects to a TCP listener on the host's `127.0.0.1` and to the host's
    abstract socket. Under `"no-loopback"` and `"no-lan"` both give
    `ECONNREFUSED` (subtests "nolo: no host loopback, no host abstract socket"
    and the same for `nolan`).
  - `vm-cli`, subtest "Landlock IPC scoping": a CLI sandbox with `network` and
    Landlock is kept off the host's abstract socket but still reaches TCP on
    the host's loopback.
  - `vm-host-services`: an app without `--socket=cups` gets no CUPS socket. No
    test connects to CUPS over TCP.

## 6.7 Audio is not isolated: the PulseAudio socket

- **What.** An app whose profile has `sockets=pulseaudio` gets the PulseAudio
  socket of your session, bound at `/run/flatpak/pulse/native`. It also gets
  the sound cards' device nodes (`/dev/snd`). Both are the same under Flatpak.
  flatnix puts nothing between the app and the sound server. The server decides
  what the app may do over the socket. On a PipeWire system that is
  `pipewire-pulse` and the session manager (WirePlumber). Over the socket the
  app can:
  - Play sound.
  - Record from every source, with no dialog and no indicator from flatnix.
    This includes every microphone and the monitor of every output, which
    carries what other apps play.
  - List the devices and the other apps' streams with their properties
    (application names, often the title of what is playing).
  - With full access, change what is not its own. It can mute or change the
    volume of other apps' streams and of devices, move streams and change the
    default devices. Any client can get full access by declaring itself a sound
    manager (`media.category=Manager`). `pipewire-pulse` gives it to an app
    whose profile has `devices=all` without asking. The measurements are in
    [Firefox-based browsers, Cost
    2](../apps.md#cost-2-app-identity-towards-services-that-read-flatpak-info).

  Through `/dev/snd` the app can bypass the sound server altogether. On a
  desktop, the login manager gives the user of the active seat access to the
  sound cards' nodes. The app runs as that user. It can open a card's capture
  device directly while the sound server does not hold it. PipeWire releases a
  device it is not using. The app can also change the card's mixer, which
  includes switching capture on and turning a muted microphone up. The sound
  server's permissions do not apply to this path. An app whose profile has
  `devices=all` gets all of `/dev`, so it has `/dev/snd` even without the
  socket.

  The socket comes from the app's Flathub entry or from your
  `apps.<name>.permissions`. Flathub declares it for most media players,
  browsers, chat and video-call apps and games. Apps on the strict profile
  (unknown apps under `defaultPolicy = "strict"`) do not get it and reach no
  sound server. A grant of PipeWire's own socket (`xdg-run/pipewire-0`) reaches
  the same sources and more
  ([1.1](01-kernel-surface.md#11-appsnameallowusernamespaces),
  [6.3](#63-grants-you-add-writable-home-and-runtime-directory-grants)).

  All of this is the default. The opt-in `apps.<name>.audio = "playback-only"`
  (NixOS with PipeWire and WirePlumber) narrows it to playback for one app. See
  **With `audio = "playback-only"`** below.
- **Why.** Flatpak behaves the same way, and Flathub's profiles assume it. The
  PulseAudio protocol has no separate permission for playback and recording,
  and Flatpak has no grant finer than the whole socket. The original PulseAudio
  server has no per-client permissions at all. Withholding the socket by
  default would break sound for nearly every media app. Flatpak binds
  `/dev/snd` with the socket (since 1.8) on the reasoning that ALSA and
  PulseAudio access amount to the same permission in practice.

  To separate playback from recording, a server must enforce it per client and
  `/dev/snd` must be withheld. The opt-in does both. It needs PipeWire and
  breaks apps that record, so it can't be the default.
- **Risk.** A compromised or malicious app with the socket can silently record
  your microphone for as long as it runs. It can also record the sound of other
  apps, such as a call. It learns what other apps play from their stream
  properties. With full access, which it can claim, it can mute or turn up
  other apps and devices and switch your default output or input.

  A microphone muted on the host is no protection against such an app, because
  it can unmute it. A hardware switch is. Some desktops show an indicator for
  any recording stream, but flatnix does not rely on that.

  Measured with PipeWire and WirePlumber, an app without `devices=all` that
  does not claim full access may record but may not mute the output device
  (sink). No test covers the original PulseAudio server, where every client
  that connects has full access. Through `/dev/snd` none of this applies. The
  kernel's device permissions are all that stands between the app and the card.
- **Default.** The socket as the profile says, as under Flatpak. The report has
  no `CHECK` or warning for it and lists the grant with the other sockets.
  `audio = "playback-only"` is off for every app.
- **Who is affected.** Every app with `sockets=pulseaudio`. In the database
  snapshot that is about 45 % of Flathub's apps, plus any app you grant it. For
  `/dev/snd`, also every app with `devices=all`. That is about a fifth of
  Flathub's apps, and most of them also declare the socket. `flatnix
  permissions <appId>` and `flatnix-run --show-permissions` list the grants.
  Look for `pulseaudio` in the `sockets=` line and `all` in the `devices=`
  line.
- **How to decide.** Ask for each app whether it needs sound or the microphone.
  - **Neither** (an editor, a viewer, an office or development tool, a game you
    play muted): remove the socket.
  - **Only playback** (a music or video player, a game, a viewer that plays
    sounds): set `audio = "playback-only"` on NixOS with PipeWire. Elsewhere
    the microphone comes with the socket. Decide whether you trust the app with
    it, or run it without sound.
  - **Recording** (calls, voice chat, recorders, a browser used for meetings):
    only the full socket works.

  Removing the socket takes the microphone away only if the app has no
  `devices=all`. If it has, ask whether it needs all devices, for example a
  game controller, a webcam or a hardware wallet. If it does not, remove that
  grant too.
- **Recommended.** Give apps that only play sound the playback-only server:

  ```nix
  security.flatnix.apps.<name>.audio = "playback-only";
  ```

  Remove the socket from every app that needs no audio:

  ```nix
  security.flatnix.apps.<name>.permissions = [ "--nosocket=pulseaudio" ];
  ```

  For an app with `devices=all` that needs neither sound nor all devices,
  remove both, and add back only the devices it needs:

  ```nix
  security.flatnix.apps.<name>.permissions = [
    "--nosocket=pulseaudio"
    "--nodevice=all"
    "--device=dri"
  ];
  ```

  Keep `defaultPolicy = "strict"`, so that unknown apps get no sound. Do not
  grant `xdg-run/pipewire-0` unless the app needs PipeWire directly. Where the
  microphone matters, use a hardware switch or unplug it. flatnix has nothing
  between playback-only and the full socket. There is no dialog before an app
  records and no microphone portal. [roadmap-v2.md
  §6.18](../roadmap-v2.md#618-audio-isolation) describes the design and the
  options that are left.
- **With `audio = "playback-only"`.** The app gets the socket of a second
  `pipewire-pulse` per user in place of the session's. The NixOS module runs it
  (`security.flatnix.audio.playbackOnlyServer`). The server knows its clients
  by the socket they connect to, not by what they declare or by
  `/.flatpak-info`. Every client of it is restricted. Rules for single apps in
  the session's own server would have to trust `/.flatpak-info`, which an app
  with user namespaces can hide or forge
  ([1.1](01-kernel-surface.md#11-appsnameallowusernamespaces)). They would also
  apply to a real Flatpak with the same ID.

  Enforced:
  - **No record stream, from any source.** `pipewire-pulse` refuses the
    command. A rule that matches every client sets the `block-record-stream`
    quirk. It is applied after the client's own properties, also when the
    client changes them later.
  - **No change of a device's volume** (`block-sink-volume`,
    `block-source-volume`), no module loading (`pulse.allow-module-loading =
    false`) and no sound-manager claim (the rule removes `media.category`).
  - **Restricted access in PipeWire.** The server's connection for the app is
    restricted, and a WirePlumber permission manager shipped by the module sets
    its rights. It gets read access only to devices, clients and playback
    streams. So it can't mute, move, end or change the volume of what is not
    its own. It gets nothing on sources, capture streams and video nodes, which
    are not listed. An output's monitor is still listed as part of the output,
    but the quirk refuses recording from it. It gets read and execute on
    everything else, as WirePlumber's own default for restricted clients.
  - **No `/dev/snd`.** The bind that comes with the socket is left out. Under
    `devices=all` an empty directory replaces it.
  - **No other way to the session's server.** Grants of PipeWire's sockets from
    the Flathub entry are withheld. A grant that reaches the session's server
    (`host`, `host-root`, the runtime directory, `xdg-run/pulse`) is a build
    error.
  - **No fallback.** Without the server's socket the app has no sound server at
    all. The socket is checked as in
    [6.9](#69-sound-print-and-agent-sockets-only-checked-sockets-are-bound). It
    must be the user's own socket in the real
    `$XDG_RUNTIME_DIR/flatnix-pulse-playback`, never a symlink in its place or
    in place of that directory.
  - **A confined server.** Its systemd unit sees the system and the home
    directory read-only, has a private `/tmp` and can use Unix sockets only.

  Left open:
  - The app still lists the output devices and other apps' playback streams
    with their properties (application names, often the title of what is
    playing). It also lists the other apps on the same playback-only server.
  - It can play as loud as its own stream allows, and on any output.
  - A PulseAudio or PipeWire server that you expose on TCP is reachable by any
    app with the network, as without the option.
  - The protection rests on `pipewire-pulse` and WirePlumber. A bug in either,
    or a WirePlumber without the module's fragment, weakens the second layer.
    The quirk in `pipewire-pulse` still refuses recording.
  - Apps that use PipeWire's native protocol need `xdg-run/pipewire-0`, which
    this option withholds. Native PipeWire clients get no playback-only path.
  - Runtime override files (`/etc/flatnix/overrides`,
    `~/.local/share/flatnix/overrides`, `options.runtimeOverrides`) are merged
    at launch and are not checked against this option. A grant of
    `xdg-run/pulse` or `xdg-run/pipewire-0` written there reaches the session's
    server. Only you or the administrator can write them. No sandbox can.
  - PipeWire's system-wide socket directory, `/run/pipewire`, is not withheld.
    It matters only on a host that runs a system-wide PipeWire.
- **Evidence.** [Firefox-based browsers, Cost
  2](../apps.md#cost-2-app-identity-towards-services-that-read-flatpak-info)
  shows what `pipewire-pulse` and WirePlumber grant to which client.
  `vm-sockets` runs PipeWire, `pipewire-pulse` and WirePlumber in a session.
  Its subtests are:
  - "sockets=pulseaudio: pactl info and paplay into the null sink": the app
    plays, and PipeWire identifies it as the Flatpak app.
  - "Flathub-style sockets=pulseaudio: recording and other apps' streams;
    --nosocket removes it": the profile comes from a Flathub-style database
    entry. The app records from a virtual source standing in for a microphone
    and lists a host player's stream. The same entry with
    `--nosocket=pulseaudio` in `apps.<name>.permissions` has no socket and no
    `PULSE_SERVER`. It reaches no server, also when it names the host's socket.
    With a sound card from `snd-dummy`, the first app has `/dev/snd` and opens
    the card's control device. The second has no `/dev/snd`.
  - "no sound permission: neither server is reachable": the strict profile.
  - "allowUserNamespaces: pipewire-pulse's verdict for a hidden or forged
    identity": recording from a monitor works for every client, muting the
    output device only with full access.
  - "audio = playback-only: plays; no recording, no control, no /dev/snd": the
    app's Flathub-style entry declares the socket, `devices=all` and
    `xdg-run/pipewire-0`. It plays into the null sink from a restricted client.
    It has no `pipewire-0` and an empty `/dev/snd`. Recording from the virtual
    microphone and from the sink's monitor gives no data. The app can't change
    the sink's volume or mute, load a module or change the default output. It
    can't mute, move, end or change the volume of a host player's stream. All
    this holds when it claims to be an unrestricted sound manager or a Flatpak
    client. It lists no microphone, and WirePlumber gives its client the
    flatnix-playback-only permissions. An app with the full socket still
    records and ends the host player's stream.

  Other tests:
  - The `/dev/snd` bind is the launcher's `add_pulseaudio_args` and its unit
    test.
  - Launcher unit test
    `playback_only_binds_its_own_socket_and_no_sound_devices`.
  - `lib/tests/test_mkprofile.py`: the withheld PipeWire grants and the build
    error.
  - `eval-option-plumbing`: the option reaches the spec. The server and the
    WirePlumber fragment exist only when an app sets it.

  Not covered by a test:
  - A real microphone. A virtual source stands in.
  - Recording or changing the mixer through `/dev/snd`. The test opens the
    control device only, with the access a seat would give set by hand.
  - `/dev/snd` through `devices=all`.
  - The original PulseAudio server, and session managers other than
    WirePlumber. What WirePlumber grants is read from its source and checked
    only through the mute.

## 6.8 What a sandboxed app exports to the host: an allowlist

- **What.** A sandboxed app's wrapper is what lands in your Nix profile.
  Programs outside any sandbox read its `etc/` and `share/` from there, because
  `XDG_CONFIG_DIRS` and `XDG_DATA_DIRS` list every profile. In those two trees
  the wrapper keeps only an allowlist, modelled on what Flatpak exports, and
  removes the rest:
  - **Kept and rewritten.** Desktop entries (`share/applications`, only
    `*.desktop`), autostart entries (`etc/xdg/autostart`), D-Bus services
    (`share/dbus-1/services`), MIME packages (`share/mime/packages`), GNOME
    Shell search providers and KRunner plugins. Also the other launch points
    flatnix routes through the launcher (KDE service menus, `share/kservices5`,
    file-manager actions, contractor files, kglobalaccel components). In these
    trees only the files flatnix rewrote and checked stay. Any other file there
    is removed, for example a file deeper than the scan reaches.
  - **Kept, checked.** systemd user units (`share/systemd/user`,
    `etc/xdg/systemd/user`), rewritten through the launcher.
  - **Kept, images only.** In `share/icons`, only icon images (`.png`, `.svg`,
    `.svgz`, `.xpm`) stay. Theme descriptions (`index.theme`), cursor themes
    and icon caches are removed. An `index.theme` in the profile can make a
    theme of the package's choice the host's default icon or cursor theme. The
    file is `share/icons/default/index.theme`, and its `Inherits=` names the
    cursor theme that libXcursor and most compositors use. Flatpak likewise
    exports only an app's icons from its icon directories.
  - **Kept as they are.** `share/pixmaps`, AppStream metadata
    (`share/metainfo`, `share/appdata`) and man pages (`share/man`).

  A kept file can be a link to one that is removed, such as an icon that is
  stored in `share/<app>`. The link then leads to the file in the original
  package. This is only done for plain data. A link to a program, a library, a
  launch file, a unit or a browser host of the original package is not
  repaired.

  Everything else in `etc/` and `share/` is removed. Some examples:
  - GTK settings (`etc/xdg/gtk-3.0/settings.ini` and `share/gtk-3.0`). Their
    `gtk-modules` names a library that every GTK 3 program loads.
  - GTK 2 themes. A `gtkrc` can name a module path.
  - Default-handler lists (`mimeapps.list`, `<desktop>-mimeapps.list` outside
    `share/applications`).
  - KDE's `kdeglobals` and `kioslaverc`, and portal preferences
    (`*portals.conf`).
  - GSettings schemas and their compiled defaults.
  - Thumbnailers (`share/thumbnailers`), XDG menus and editor runtime
    directories (`share/nvim/site`).
  - Fonts, sound themes, translations (`share/locale`) and help pages
    (`share/help`).

  Files of an excluded or passthrough member of an aggregate stay. `bin/` (the
  launch scripts) and `lib/` are not part of the allowlist. `lib/` keeps its
  list of removed host-loaded trees (Qt, GTK and GStreamer plugins and the
  like) and the sweep below.

  `libexec/` is removed whole. NixOS puts `<profile>/libexec` on
  `LIBEXEC_PATH`, so a host program that looks a helper up there would run the
  app's program outside the sandbox. The launch scripts and rewritten entries
  name the original store paths, not the wrapper's `libexec/`. The app itself
  runs from its original store paths and sees all of its files inside the
  sandbox.

  A last sweep removes every file of the app in `etc/` and `share/` that still
  has an `Exec=` or `TryExec=` line nothing rewrote. The program the line names
  does not matter. Every removal is in the manifest's `exports` or `swept` list
  and the profile's `match.dropped`.
- **Why.** The alternative is to mirror the whole package and remove a list of
  known-dangerous trees. That still exports every file a host program reads
  that the list does not name. A package could load code into every GTK program
  you run or make itself the default handler for a file type. It could change a
  portal backend or a KDE setting. It could have a thumbnailer run a command of
  its choice outside the sandbox. A list of what is dangerous is never
  complete, and a list of what is needed is short. Flatpak exports only a fixed
  set of directories for the same reason.
- **Risk.** What the allowlist keeps is still read on the host. Desktop
  entries, D-Bus services, launch points, units and search providers are
  rewritten so that whatever they start runs in the sandbox. Icon images,
  metainfo and man pages are passed unchanged and parsed by host programs
  (image loaders, AppStream readers, the man page formatter). Flatpak does the
  same for icons and metainfo. It does not export `share/pixmaps` and
  `share/man`. flatnix keeps them because many nixpkgs apps have their only
  icon in `share/pixmaps` and users expect `man <app>` to work.
- **What you lose.** Host programs no longer see what was removed. Inside the
  sandbox nothing changes.
  - Translations (`share/locale`). The app reads its own inside the sandbox,
    and host programs need only their own.
  - Local help, as under Flatpak. A GNOME app's Help menu opens `help:<app>` in
    the help viewer, which finds nothing.
  - Fonts, sound themes, GTK and KDE themes and colour schemes shipped inside
    an app package. Install them as their own package.
  - Icon and cursor themes shipped inside an app package, meaning their
    `index.theme` and cursors. Install a theme as its own package. The app's
    own icons in `hicolor` or another theme stay.
  - Thumbnails that an app's thumbnailer made for the file manager.
  - Polkit actions an app package ships, as under Flatpak. An app that asks
    polkit to authorise an action of its own finds it unknown.
  - GSettings schemas for host tools such as `gsettings` or dconf Editor.
  - Helpers in `libexec/` for host programs that look them up on
    `LIBEXEC_PATH`. On a default NixOS system only the dma mail agent reads it.
  - Shell completions and the other host-loaded trees.

  We built the wrappers of about 80 app matrix apps to see what they lose.
  About a third lose nothing and about a third lose translations. About a fifth
  lose GSettings schemas, about one in ten documentation, and about one in
  twenty help pages or polkit actions. About half lose a data directory of
  their own (`share/<app>`) that only the app itself reads. Every desktop
  entry, icon, D-Bus service, man page and metainfo file stayed. The two
  thumbnailers in the sample named the app's own program by its store path,
  which the sweep removes anyway.
- **Default.** On for every sandboxed app. There is no option to export more.
- **How to decide.** If a file an app ships must reach host programs, install
  the file as its own package (fonts, themes). Or leave the app unsandboxed
  with `apps.<name>.enable = false` or `exclude`, which exports the package as
  it is.
- **Recommended.** Keep the default.
- **Evidence.** [Architecture
  5.4.1](../architecture.md#541-export-sanitisation-flatpaks-export-rules). The
  code is `EXPORT_ALLOWLIST`, `plan_export_allowlist` and `sweep` in
  `lib/mkprofile/flatnix_mkprofile/wrap.py`.
  - Lib test `export-allowlist`: a fixture with GTK settings that name a
    module, a GTK 2 theme, default-handler lists, `kdeglobals`, `kioslaverc`,
    portal preferences and compiled GSettings schemas. It also has an editor
    plugin, thumbnailers, translations, an `index.theme` for the `default` and
    another theme, a cursor, an icon cache and a `libexec/` helper. None of
    them is in the wrapper. Its icon, metainfo and man page are.
  - Lib test `extra-launch-points`: no thumbnailer, whatever its `Exec`.
  - Every wrapper check (`check_wrapper.py`). Rule D4: no file of a group in
    `etc/` or `share/` outside the allowlist. D5: nothing but icon images of a
    group in `share/icons`. D3: no `libexec/` of a group.
  - Unit tests `ExportAllowlist` (`test_icons_only_images`,
    `test_libexec_is_not_exported`) in `lib/tests/test_mkprofile.py`: files of
    excluded members stay, and files linked from a store path no group claims
    go. The sweep removes an unrewritten `Exec` line whatever it names.
  - Lib test `launcher-mixed`: a launcher entry of an aggregate stays as it is.
  - Lib test `gnome-calculator`: the man page is exported.
  - `vm-basic`: a wrapped app's rewritten desktop entry and D-Bus service in
    the system profile, and the icon themes of the user profile.

## 6.9 Sound, print and agent sockets: only checked sockets are bound

- **What.** Flatpak binds the sound, print and agent sockets by path, after a
  check that the path exists. An app may be able to change that path in two
  ways:
  - **Client configuration.** `default-server` in `~/.config/pulse/client.conf`
    and the files it `.include`s, the legacy `~/.pulse` runtime link and
    `ServerName` in `~/.cups/client.conf`.
  - **A symlink planted where the socket is expected.** An app with a writable
    `xdg-run/keyring`, `xdg-run/gnupg` or `xdg-run/pulse` can replace the
    ssh-agent, gpg-agent or sound socket there with a link. That link can lead
    to another socket, such as the unfiltered session bus.

  Either way the next app with the same grant receives that socket. flatnix
  checks each of these sockets before binding it: the sound socket
  (`sockets=pulseaudio`), the print socket (`sockets=cups`), the ssh agent
  (`sockets=ssh-auth`), pcscd (`sockets=pcsc`) and gpg-agent
  (`sockets=gpg-agent`).
  - The directory part of the path is resolved (`/var/run` is `/run`). The last
    component is not. If it is a symlink, the socket is refused.
  - A path from a client configuration, the legacy `~/.pulse` link or
    `$XDG_RUNTIME_DIR/pulse` must be directly in a socket directory of its
    service. That is `$XDG_RUNTIME_DIR/pulse` or `/run/pulse` for sound and
    `/run/cups` for printing.
  - The file must be a Unix socket owned by you or root. In `/run/pulse`,
    `/run/cups` and `/run/pcscd` any owner is allowed. Only root creates those
    directories, and a system-wide PulseAudio runs as `pulse`.
  - It is opened with `O_PATH` and `O_NOFOLLOW`, component by component along
    the resolved path, and bound by that file descriptor (`--ro-bind-fd`). A
    component swapped for a symlink after the check makes the open fail, and
    bwrap mounts the socket that was checked.

  A socket that fails a check is not bound. The launcher warns and falls back
  to the default socket (`$XDG_RUNTIME_DIR/pulse/native`, `/run/pulse/native`,
  `/run/cups/cups.sock`), or binds nothing (ssh agent, pcscd, gpg-agent). It
  never binds what the refused path points to.

  `.include` is followed at most four levels deep and only to absolute paths of
  regular files owned by you or root. It is never followed into `~/.var` or the
  apps' runtime directories. A client configuration that is not such a file (a
  FIFO, a file of another user, more than 64 KiB) is ignored.

  These may still name a socket in any directory, with the symlink, type, owner
  and descriptor checks:
  - Your session's variables (`PULSE_SERVER`, `PULSE_RUNTIME_PATH`,
    `CUPS_SERVER`, `SSH_AUTH_SOCK`, `PCSCLITE_CSOCK_NAME`), which no app can
    set.
  - Root's own `/etc/pulse/client.conf` and `/etc/cups/client.conf`, but not
    the files they `.include`.
  - The gpg-agent socket `gpgconf` reports.

  These are still bound by path, as under Flatpak:
  - the X11 socket (`/tmp/.X11-unix/X<n>`, from `DISPLAY`)
  - the Wayland socket (from `WAYLAND_DISPLAY`, in the runtime directory)
  - `$XDG_RUNTIME_DIR/gssproxy`
  - the systemd journal and resolved sockets in `/run/systemd`

  Their paths come from the session or are fixed. Only root or a grant of the
  whole runtime directory
  ([6.3](#63-grants-you-add-writable-home-and-runtime-directory-grants)) can
  write in those directories.

  The Flathub filter treats the client configuration directories as host-escape
  locations. Writable Flathub grants of `xdg-config/pulse` (or
  `~/.config/pulse`), `~/.pulse` and `~/.cups` are dropped
  ([4.3](04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
  No Flathub app in the snapshot asks for them.

  Writable Flathub grants of `xdg-run/keyring`, `xdg-run/gnupg` and
  `xdg-run/pulse` (below or at them, also as `/run/user/<uid>/...`) are kept
  read-only. The app can still connect to the sockets there. This affects about
  35 apps (under 1 % of Flathub), nearly all of them through `xdg-run/keyring`.
  `match.dropped` lists each such grant with the reason `kept read-only`. It is
  not a report `CHECK`.
- **Why.** A socket that one app can redirect for another is a way out of the
  sandbox. Flatpak's threat model leaves this to the file permissions of the
  home and runtime directories. Under flatnix, apps often get home,
  configuration or runtime-directory grants from their Flathub entries or your
  `apps.<name>.permissions`. The launcher therefore does not trust what those
  files name or what a symlink there points to.
- **Risk.**
  - Your own client configuration may name a sound or print socket outside the
    directories above, such as one in your home directory. The sandbox then
    loses that socket. The launcher warns at each launch.
  - A session variable that names a symlink to the socket is refused the same
    way, for example `SSH_AUTH_SOCK=~/.ssh/agent.sock` linking to the real one.
    Name the socket itself.
  - An app whose Flathub entry wants to write `xdg-run/keyring` or
    `xdg-run/gnupg` (to start its own agent there) can't.
  - A remote sound server (`tcp:` in `default-server`) is passed on for apps
    with the network. An app that can write the file can send other apps' sound
    to a server of its choosing.
  - An app that may write one of the socket directories can still delete the
    socket there. It can also put its own listening socket in its place, which
    the next app then talks to. That gives it what the other app sends to the
    agent, not a way out of the sandbox.
- **Default.** On. There is no option.
- **Who is affected.** Apps with `sockets=pulseaudio`, `cups`, `ssh-auth`,
  `pcsc` or `gpg-agent` on a host whose configuration names a socket outside
  the directories above, or through a symlink. The launcher's warning names the
  socket and why it was refused. For the read-only grants, `flatnix permissions
  <appId>` shows `xdg-run/keyring:ro` and the like.
- **How to decide.** The usual setups need no decision. For a socket elsewhere,
  ask whether every app that can write your client configuration should choose
  the socket for the others.
- **Recommended.** Keep sound and print sockets in their standard directories.
  To use a socket elsewhere, name the socket itself and not a symlink to it. Do
  that in the session's environment (`PULSE_SERVER=unix:/path`,
  `CUPS_SERVER=/path`), which no app can change, or in root's
  `/etc/pulse/client.conf` or `/etc/cups/client.conf`. Grant a runtime socket
  directory writable (`--filesystem=xdg-run/gnupg`) only to an app you trust
  with every other app's agent.
- **Evidence.**
  - `launcher/src/run/sockets.rs` and its unit tests
    (`pulse_config_cannot_name_another_socket`,
    `pulse_runtime_symlink_is_not_followed`,
    `session_variable_symlink_is_not_followed`, `gpg_agent_socket_is_checked`,
    `pulse_legacy_runtime_link_is_checked`, `pulse_include_is_bounded`,
    `pulse_relative_include_is_not_followed`, `config_fifo_does_not_block`,
    `cups_config_cannot_name_another_socket`, `open_host_socket_checks`,
    `system_config_is_trusted`).
  - `vm-sockets`: with a `client.conf` naming the session bus, the app still
    reaches the sound server.
  - `vm-host-services`: the same for `~/.cups/client.conf`, and a `CUPS_SERVER`
    symlink is refused.
  - The Flathub filter: `test_host_socket_dirs_kept_read_only` in
    `lib/tests/test_mkprofile.py`.

  The descriptor bind closes the race between the check and the mount. No test
  swaps a component during a launch.

## 6.10 Host fonts: system fonts and your Nix profiles' fonts

- **What.** Every app with a display reads, read-only, at every launch:
  - The host's fontconfig configuration (`/etc/fonts`) and, on NixOS, the font
    packages it names (`fonts.packages`).
  - On other distributions, as Flatpak does, `/usr/share/fonts` at
    `/run/host/fonts`, `/usr/local/share/fonts` at `/run/host/local-fonts` and
    the system font cache (`/var/cache/fontconfig`) at `/run/host/fonts-cache`.
  - `~/.local/share/fonts` and `~/.fonts`, and your font cache, as Flatpak
    does.
  - The `share/fonts` directory of each of your Nix profiles
    (`/etc/profiles/per-user/<user>`, `~/.nix-profile`,
    `$XDG_STATE_HOME/nix/profile`) at `/run/host/profile-fonts/<n>`. The
    `share/fonts` directory of every font package it links to is mounted at
    that package's store path. Flatpak has no equivalent.

  Standalone Home Manager installs fonts in the profile (`home.packages`,
  `fonts.fontconfig`). Home Manager as a NixOS module with `useUserPackages`
  does not. NixOS links no `share/fonts` into the per-user profile, so those
  fonts stay in `home-manager-path`, which the launcher does not read. On
  NixOS, put fonts apps should see in `fonts.packages`.

  `/run/host/font-dirs.xml` lists them all for fontconfig, each under the path
  the host knows it by, so the host's font caches apply. Your own fontconfig
  settings are not shared, as in Flatpak. An app reads its own configuration
  directory. Home Manager writes `fonts.fontconfig.defaultFonts` to
  `~/.config/fontconfig`, so apps do not see it.
- **Why.** Apps show the fonts you installed. Without the system directories,
  an app on Ubuntu or Fedora has only the fonts of its own closure. Without the
  profile directories, fonts you installed with Home Manager (CJK, emoji, Nerd
  Fonts) are missing. An app on another distribution with standalone Home
  Manager can then show boxes or blank text.
- **Risk.** Every app can list and read these fonts. The list of installed
  fonts can help identify a machine. Browsers limit what web pages can measure,
  but the app itself is not limited. Flatpak exposes the same system and user
  fonts.

  The profile fonts add one thing Flatpak does not have. The store paths of the
  font packages in your profiles appear in the sandbox's `/nix/store` and in
  `/proc/self/mountinfo`, and with them their names and versions. Nothing else
  of the profile does:
  - Only the profile's `share/fonts` is mounted, at
    `/run/host/profile-fonts/<n>`. `mountinfo` names its source, so the
    profile's store path name is visible, but not its other packages.
  - Only links that lead into a store package's `share/fonts` are followed.
    Such a link can lead through another package, the flatnix wrapper of a font
    package. That package's links on the way are recreated, so its store path
    name is visible too.
  - A profile counts only when it and its `share/fonts` resolve into the store.

  An app that can write your home directory could point `~/.nix-profile` at
  another store path. Other apps would then see that store path's `share/fonts`
  and nothing more. Such an app can already change what your unsandboxed
  programs run. System font directories are root's and mounted as they are.
- **Default.** On. There is no option.
- **Who is affected.** Every app with a display, and its Spawn sub-sandboxes.
  CLI sandboxes without a display or GPU get none of the host fonts.
- **How to decide.** Nothing to switch. Do not install a font system-wide, in
  your font directories or in a Nix profile if apps must not know that you have
  it. Flatpak gives no way to hide it either.
- **Recommended.** The default.
- **Evidence.** System and user fonts are the [same as
  Flatpak](../flatpak-comparison.md#same-as-flatpak) (`add_font_path_args` in
  Flatpak's `flatpak-run.c`). For profile fonts see [architecture.md
  §6.4](../architecture.md#64-host-closures-etcflatnixhostjson) ("Font farms")
  and step K of §6.3. The code is `launcher/src/run/fonts.rs` and `Farm::Fonts`
  in `launcher/src/run/host.rs`.
  - Unit tests: `run::fonts::tests` (`system_fonts_at_flatpak_paths`,
    `profile_fonts_from_the_store_only`, `remap_dirs_of_host_fonts`),
    `run::host::tests::farm_dirs_only_fonts` and
    `run::tests::host_fonts_are_mounted_read_only`.
  - `vm-home-manager-standalone` ("fonts in the profile reach the sandbox, the
    profile does not"): a font from two font packages in `home.packages` is
    readable at `/run/host/profile-fonts/<n>` through the flatnix wrappers of
    the font packages. Neither the profile nor `home-manager-path` is in the
    sandbox's `/nix/store`.

  Not covered by a test are a non-NixOS host's `/usr/share/fonts` in a VM (unit
  tests only) and `fc-list` inside the sandbox.

## 6.11 Links on granted paths

- **What.** A granted path can be a symbolic link or lead through one. Then
  flatnix shares the target of the link. There are two kinds of links it
  does not follow:
  - A link that the app could have made itself. This is a link in a
    directory that the app can write through another grant, a read-write
    `extraBinds` or `binds` entry, a cli project or its data directory. The
    file `user-dirs.dirs` says where `xdg-documents` and the other user
    directories are. If the app can write that file, flatnix accepts only
    the standard places such as `~/Documents`.
  - A link into another app's `~/.var/app/<appId>`, into `~/.var/cli`, into
    Flatpak's user directory or into the permission override directory.
    The same goes for a link to a directory that contains the link, and
    for a bind mount that shows one of these at another path. To share an
    app's data, grant it by its own path. The permission override directory
    is never shared.

  flatnix leaves the grant out and prints a warning with the link and its
  target. The warning also has the setting that grants the target, unless
  that is your home directory or another app's data. There is no warning if
  another grant shows all of the target anyway. If the link is the source
  of an `extraBinds` or cli `binds` entry, the launch is refused. A cli
  `binds` source also cannot be a link that lies in the project and leads
  to another place in it.

  Links straight into the store are always followed. Home Manager makes
  such links. A link never brings in the host's system or a Nix profile.

  Grants and binds are opened when they are checked, and `bwrap` gets them as
  open files. `extraBinds` with `mode = "dev"` are the exception. `bwrap` gets
  their paths, and the launcher compares what it mounts with what it checked.

  A mount can lie inside another shared directory, for example a grant of
  `~/Documents/work` next to one of `~/Documents`. Another program that can write
  there could replace a directory during the start. So the launcher compares
  these mounts as well before the app runs ([architecture.md
  §6.3](../architecture.md#63-bwrap-argv-canonical-order)). If one is not in its
  place, the app does not start. On a system that mounts and unmounts file systems
  all the time this can happen by chance, and starting the app again helps. A file
  cannot be checked while the host has a mount on top of a mount of `/dev/null`.
  Then no start works, and the message names the mount to remove.

  If another program replaces a granted file or directory while the app starts,
  the launch can fail. Start the app again.

  The rule applies to every start of a sandbox. That includes D-Bus
  activation, link and file handlers, and new instances that a running app
  asks the portal for with `flatpak-spawn`. A sub-sandbox has no filesystem
  grants.
- **Why.** Your configuration decides what an app can see. A link that the
  app can change must not decide it.
- **Risk.** flatnix cannot tell your link from one the app made, because
  both belong to your user. It does not follow a link if in doubt. These
  cases remain:
  - A different app made the link or wrote `user-dirs.dirs`, or this app
    did when it had more grants. If the app cannot write there now, flatnix
    follows the link, except into the places listed above.
  - The app links straight to a store path whose name it knows. The store
    is readable by every user of the host.
  - bindfs, an overlay or two mounts of one network share can show one
    directory at two paths. flatnix does not see that they are the same.
    It does for bind mounts.
  - In a directory that ignores case, a denied or private path is only
    known by the spelling in the configuration.
  - An app with a writable home can make links for programs outside the
    sandbox. That grant is a way out in any case (6.3).
- **Default.** Always on. There is no option to trust an app's links.
- **Who is affected.** Apps that can write a directory such as `home` or
  `xdg-config` and have a second grant for a link of yours in it. An
  example is an app with `home` and `xdg-documents` when `~/Documents` is a
  link to another disk. These setups work as before:
  - the same link for an app that cannot write your home
  - `/home` as a link to `/var/home`
  - bind mounts, for example from impermanence
  - user directories that `user-dirs.dirs` puts elsewhere, if the app
    cannot write that file

  Icon and theme directories that link to `/run/current-system/sw/share`
  are no longer shared through a grant. Host theming (6.1) shows those
  files.
- **How to decide.** Read the warning. If you made the link, copy the
  setting that the warning prints. If you did not, delete the link.
- **Recommended.** Grant real paths:
  `apps.<name>.permissions = [ "--filesystem=/mnt/disk/Documents" ]`.
- **Evidence.** `launcher/src/run/linktrust.rs`,
  `launcher/src/run/places.rs`, `launcher/src/run/gate.rs`,
  `launcher/src/run/exports.rs`, `launcher/src/run/refusal_tests.rs`,
  `launcher/tests/run_refusals_cli.rs`, `vm-sandbox` and `vm-spawn`. The VM
  tests do not cover impermanence, automounts and directories that ignore
  case.

## 6.12 Flatpak's directory is hidden below broader grants

- **What.** `~/.local/share/flatpak` holds the portal permissions of all your
  apps, such as camera and location access. It also holds Flatpak's override
  files. An app that can access a directory above it, such as
  `~/.local/share`, sees it empty. This applies to filesystem grants,
  `extraBinds` and cli `binds`. The app also cannot rename the directories
  above it.
- **Why.** An app that can write there can give itself and other apps the
  camera or the location without asking you.
- **Risk.** An app that gets the directory by name can do that. With read-only
  access it can only see which permissions you gave. Programs outside a
  sandbox can write the directory as before.
- **Default.** Hidden, with the limits below. An app gets the directory only if
  you name it.
- **Limits.**
  - Only a directory can be hidden. An app could replace a symbolic link with a
    directory of its own. This matters if `~/.local/share/flatpak` or a directory
    above it is a link. A read-write bind that holds the link is refused. A
    read-write filesystem grant such as `xdg-data` becomes read-only. The message
    names the link. The same happens if the directory is missing and flatnix
    cannot create it, or if flatnix cannot read a directory above it. It also
    happens if a link leads through `..` out of a directory that the app could
    replace, or to a name that is not UTF-8. All of this also holds for
    `~/.local/share/flatnix/overrides`. Home Manager makes such a link if
    `xdg.dataFile` has a directory as its `source`. Set `recursive = true` there,
    then only the files in it are links.
  - A tool in cli mode does not start in a project that such a link leads into,
    even if the directory is missing there.
  - Filesystem grants and cli projects are checked the same way for links to
    `~/.var/app` and `~/.var/cli`, where the other apps and tools keep their data.
    `extraBinds` and cli `binds` are not. Do not bind a directory that such a link
    leads into.
  - A grant such as `xdg-data/foo` is mounted a second time in the app's own data
    directory. The hidden directories are empty there too.
  - The app's own data directory stays writable. If a link to a hidden directory
    leads into it, the app sees that directory empty and cannot move the
    directories above it. This also applies where the launcher shows the data a
    second time, in `/var` and in `--persist` directories. What the app saves in
    the empty directory is gone when it exits. An app that already runs when you
    make the link sees the directory until it exits. So may one that starts while
    another program replaces a directory above it.
  - An app does not start if such a link leads to its whole data directory or to
    one that every app has there, such as `data` or `config`. The same goes for a
    `--persist` directory. It also does not start if the link leads to a file or if
    the app could replace a part of the path, such as another link on the way.
  - An app that can write your whole home starts with a warning instead and may
    still reach the directory. A grant that the launcher does not share (6.11)
    does not count. The launcher does not hide it from this app if the
    link leads to the whole data directory, to `data`, `config`, `cache` or
    `.local/state` in it or to a `--persist` directory. Otherwise everything that
    the app saves there would be lost.
  - The hidden directories are also empty in your font, icon and theme
    directories. If such a link leads to a whole font, icon or theme directory,
    apps do not get that one and the launcher prints a warning.
  - A directory that belongs to you counts as writable even if its mode says
    otherwise, because the app could change the mode. This does not apply on a
    read-only mount. In a writable directory the app can also replace the
    directories of other users.
  - A grant of your whole home stays read-write, and the launcher prints a
    warning. An app with that access can already change what runs outside the
    sandbox (6.3), and many apps do not start without it. A second grant outside
    your home that holds such a link becomes read-only. A grant such as
    `xdg-music` never counts as your whole home, even if `user-dirs.dirs` says
    that your music is there.
  - If the directory is on another disk, use a bind mount and no link. Then it
    is hidden from every app:

    ```nix
    fileSystems."/home/alice/.local/share/flatpak" = {
      device = "/mnt/disk/flatpak";
      options = [ "bind" ];
    };
    ```

  - Only the usual path is hidden. The other end of a bind mount, such as
    `/mnt/disk/flatpak` here or a path in `/persist`, is a normal directory. Do
    not share it with an app.
  - A file or directory that you pick in the file chooser is shared with the
    app, wherever it is.
- **Who is affected.** Flatpak front ends and tools that manage portal
  permissions. flatnix also leaves out this grant when it comes from Flathub
  (4.3).
- **How to decide.** Name the directory only for a program that manages Flatpak
  apps or their permissions. Leave out `:ro` only if it has to change them.
- **Recommended.**
  `apps.<name>.permissions = [ "--filesystem=~/.local/share/flatpak:ro" ]`.
  In `extraBinds` and cli `binds` use `~/.local/share/flatpak` as `src`. List it
  after a bind of a directory above it, because a later bind covers an earlier
  one. `extraBinds` come after all filesystem grants.
- **Evidence.** `launcher/tests/run_refusals_cli.rs`
  (`a_bind_of_a_parent_masks_flatpaks_user_directory`,
  `a_linked_hidden_directory_is_not_left_to_the_app`,
  `a_link_in_a_directory_without_write_permission_is_not_left_to_the_app`,
  `a_whole_home_grant_does_not_keep_the_others_writable`,
  `a_grant_that_does_not_share_the_home_keeps_nothing_writable`,
  `a_read_only_mount_needs_no_limit`,
  `a_directory_of_another_user_in_a_writable_one_is_not_left_to_the_app`,
  `a_link_through_a_directory_of_the_app_is_not_left_to_the_app`,
  `a_directory_without_search_permission_is_not_left_to_the_app`,
  `a_mask_is_where_the_link_leads`,
  `a_dry_run_says_what_the_launch_cannot_create`,
  `a_dry_run_masks_only_what_the_launch_creates`,
  `a_project_that_a_link_leads_into_is_refused`,
  `a_directory_that_a_grant_creates_is_checked_too`,
  `links_to_the_data_of_other_apps_are_checked`,
  `the_second_mount_of_a_grant_hides_the_same_directories`,
  `a_link_into_the_apps_own_directory_is_hidden`,
  `a_link_into_fonts_icons_or_themes_is_hidden`,
  `a_directory_that_the_launch_creates_in_the_fonts_is_hidden`,
  `a_directory_above_a_hidden_one_is_mounted_as_it_was_checked`,
  `a_link_that_appears_above_a_hidden_directory_is_not_followed`,
  `a_directory_above_a_hidden_one_that_cannot_be_opened_refuses_the_start`,
  `a_grant_that_is_not_shared_is_not_the_whole_home`,
  `a_grant_that_is_not_shared_is_not_the_whole_home_of_a_tool`,
  `a_grant_that_is_not_shared_keeps_no_other_writable`,
  `a_grant_through_a_name_that_is_not_utf8_is_not_the_whole_home`,
  `a_grant_through_a_name_that_is_not_utf8_keeps_no_other_writable`,
  `a_grant_through_the_data_of_a_former_id_is_not_the_whole_home`,
  `an_app_with_the_whole_home_keeps_its_data`,
  `what_an_app_with_the_whole_home_saves_is_there_at_the_next_start`,
  `a_grant_through_a_link_is_checked_where_it_is_shared`,
  `a_hidden_directory_in_another_one_hides_both`,
  `a_link_to_a_name_that_is_not_utf8_is_not_left_to_the_app`,
  `both_flatpak_directories_are_hidden`,
  `host_root_hides_the_data_below_the_passwd_home`), `vm-sandbox` for `filesystems=host`
  and `vm-cli-grants` for cli `binds`.
