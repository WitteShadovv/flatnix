# 9. Smaller trade-offs

Part of [Security trade-offs](../security-tradeoffs.md), which explains the
fields of each entry.

These change behaviour more than risk. Unless an entry says otherwise, the
behaviour is on, it has no switch, and we recommend keeping it. Some gaps are
not a choice, such as dconf binds and paths the tests do not exercise. See
[Known gaps](../flatpak-comparison.md#known-gaps) and [Not
implemented](../flatpak-comparison.md#not-implemented) in the Flatpak
comparison.

## What a package exports to your profile

For the first four entries, `exclude` exports the package's files as they are.
The package then runs unsandboxed. Some entries name a narrower way.

### Export sanitisation

- **What.** flatnix applies Flatpak's allowlists for desktop-entry, action and
  D-Bus keys. It rewrites MIME files, disables search providers by default and
  filters KRunner plugins. The other launch points are KDE service menus,
  file-manager actions, contractor files and kglobalaccel components. They are
  key-filtered per format and fail closed:
  - Every such file of the package is checked. That includes a link into
    another store path, any case of the suffix and a file whose action starts a
    passthrough member's program. Below `share/kservices5` it covers every
    `*.desktop` and `*.protocol` file at any depth.
  - Only actions that start the app stay. A file with none left is removed.
  - A kglobalaccel component must be named after the app ID or one of its
    desktop IDs. Under another name it would receive the shortcuts you gave the
    app of that name.
- **Cost.**
  - Apps lose features that need dropped keys.
  - Service-menu and file-manager actions that run another program than the app
    are removed, and file-manager menus (`Type=Menu`) with them.
  - KF5 service files in `share/kservices5` that are no service menu starting
    the app are not exported. These are KParts, KCMs and KIO worker
    descriptions, whose library KF5 programs load. Whether KConfig reads a file
    there as a service menu depends on escapes and whitespace that flatnix does
    not try to match.
  - kglobalaccel components lose their default shortcut.
- **How to check.** `match.dropped` in the report names every removed file and
  action.
- **Evidence.** The table in [architecture.md
  §5.4.1](../architecture.md#541-export-sanitisation-flatpaks-export-rules),
  lib checks `export-sanitisation` and `extra-launch-points`, `ExportPlan` and
  `LaunchDiscovery` unit tests.

### Links out of the store

- **What.** flatnix removes every symlink that leaves the store on any hop from
  the wrapper, a directory link with its contents. This covers a sandboxed
  package's `bin/`, `sbin/`, `etc/`, `lib/` and `share/` at any depth. Links
  are resolved as the kernel resolves them, each link followed before the `..`
  after it. A link through another link of the package that leads out of the
  store therefore counts. A link loop counts as leaving.
- **Why.** The host or the app itself chooses after the build what such a link
  points at. The app may write `$XDG_RUNTIME_DIR/app/<appId>`. Host programs
  would read a service-menu or autostart directory or run a program on `PATH`
  with none of the export sanitising.
- **Cost.** A package that links one of these paths to `/run`, `/etc` or `/var`
  lacks that link in your profile. The app itself runs from its store paths and
  keeps it. Such links are rare among GUI apps.
- **How to check.** `match.dropped` and the manifest's `exports` name each
  removed link. If a host program needs one, create the link in your own
  configuration.
- **Evidence.** [architecture.md
  §5.4](../architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart),
  lib check `export-links-outside-store`,
  `LaunchDiscovery.test_links_outside_the_store_are_removed`,
  `test_links_are_followed_before_dotdot` and
  `test_links_at_any_depth_and_in_loops`.

### Code that host programs load

- **What.** These files are not exported:
  - shell start-up and completion scripts
  - Qt, GTK, GIO-module, GStreamer and audio plugin directories (LADSPA, LV2,
    DSSI, VST, VST3, LXVST, CLAP)
  - Mozilla plugins and PKCS#11 modules, p11-kit modules
  - Nautilus and GNOME Shell extensions, IBus components
  - systemd generators, sleep and shutdown hooks
    ([5.8](05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)),
    `environment.d`, Plasma `env` and `shutdown`
    scripts
  - Vulkan layers and drivers
    (`share/vulkan/{implicit_layer.d,explicit_layer.d,icd.d}`,
    `etc/xdg/vulkan`) and OpenXR API layers (`share/openxr/1/api_layers`,
    `etc/xdg/openxr`)
  - KWin scripts and effects (`share/kwin`, `share/kwin-wayland`,
    `share/kwin-x11`) and Plasma packages (`share/plasma`)
  - Nemo actions, search helpers and extensions (`share/nemo`,
    `share/nemo-python`, `lib/nemo`)
  - Cinnamon applets, desklets and extensions (`share/cinnamon`)

  Files linked from a store path no group claims count as the package's own and
  are removed too. That happens with an app joined with a plugin package by
  `symlinkJoin`.
- **Cost.** Host programs lose what a package ships for them, such as a Vulkan
  overlay layer, a KWin script, a Plasma widget or a Nemo action. The app
  itself keeps its files. This also hits a joined plugin package, for example a
  capture layer joined into a wrapped OBS Studio. Install the layer as its own
  package for host programs.
- **How to check.** The manifest's `swept` names each removed tree.
- **Evidence.** [architecture.md
  §5.4](../architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart),
  lib checks `host-code-removed` and `export-sanitisation`,
  `LaunchDiscovery.test_host_loaded_files_of_an_unclaimed_store_path` and
  `test_host_loaded_files_at_any_depth`.

### Extra outputs

- **What.** Extra outputs (`doc`, `dev` and others) are inert mirrors.
- **Cost.** A program outside the mirrored trees of a non-installed output is
  missing. Instead of `exclude` you can also install that output unwrapped.
- **Evidence.** [architecture.md
  §5.7](../architecture.md#57-wrapper-output-layout).

### User units

- **What.** flatnix removes directives outside an allowlist (`Environment=`,
  `EnvironmentFile=` and others), drop-ins for foreign units, and socket paths.
- **Cost.** An app unit loses an environment variable or a path socket. Set
  variables with `--env=` and define a needed socket unit yourself.
- **Evidence.** [architecture.md
  §5.4](../architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart).

## What the sandbox gives an app

### User font and icon directories

- **What.** flatnix does not mount a symlink outside the store.
- **Cost.** A link of your own, such as a synced folder, is ignored with a
  warning. Use a real directory or `extraBinds`.
- **Evidence.** [architecture.md
  §6.3](../architecture.md#63-bwrap-argv-canonical-order) (row K).

### Read-only root

- **What.** The root is read-only (`--remount-ro /`) and `$HOME` is a tmpfs.
  This is stricter than Flatpak. The option is `hardening.readOnlyRoot`.
- **Cost.** Apps that write outside their directories fail.
- **Evidence.** [architecture.md
  §6.11](../architecture.md#611-hardening-beyond-flatpak-all-).

### Environment allowlist

- **What.** Only allowed host variables reach the app.
- **Cost.** Host variables an app expects are missing. Pass a variable to the
  one app that needs it with `apps.<name>.envPassthrough`.
- **Evidence.** [architecture.md
  §6.6](../architecture.md#66-environment-allowlist-deliberately-stricter-than-flatpak).

### ALSA configuration

- **What.** An app gets the ALSA configuration only with sound access.
- **Cost.** Only ALSA's error message changes.
- **Evidence.** [architecture.md
  §7](../architecture.md#7-parity-table-what-is-exact-and-what-is-different).

### Resource limits

- **What.** `apps.<name>.limits` apply per systemd scope. The app's instance
  and each of its Spawn sub-sandboxes have their own scope with the same
  limits. With limits set, a launch whose scope can't be created is refused,
  also when started from a systemd service.
- **Cost.**
  - The sum over sub-sandboxes can exceed a limit, for example with a browser's
    renderers under zypak.
  - Without a systemd user session an app with limits does not start.
  - An app granted `org.freedesktop.systemd1` could change its limits. flatnix
    does not take that grant from Flathub.
- **Default.** No limits.
- **How to decide.** Set limits for an app whose memory or CPU use you want to
  bound, for example `memoryMax` for a heavy app. Check them with `systemctl
  --user show`.
- **Evidence.** [Resource limits](../configuration.md#resource-limits),
  `scope_properties_carry_the_limits` in `launcher/src/run/portal.rs` and
  `vm-process` ("resource limits reach the scope").

## D-Bus

### Portal and accessibility-bus names can't be owned

- **What.** flatnix refuses a session-bus `own` grant in
  `org.freedesktop.portal.*`, `org.freedesktop.impl.portal.*` or of
  `org.a11y.Bus`, from any layer. It also refuses an app ID whose implicit
  `--own=<appId>.*` covers one. It uses the document portal's mount point only
  when it is the user's FUSE mount at `$XDG_RUNTIME_DIR/doc`. It uses the
  accessibility bus's address only when it is a socket in
  `$XDG_RUNTIME_DIR/at-spi`.
- **Why.** The owner of one of these names would answer the launcher's queries
  and pick what is mounted into another app's sandbox.
- **Cost.** An app can't act as a portal or a portal backend. Flatpak allows
  the grant, but no Flathub app has one. On a host whose accessibility bus
  listens elsewhere, apps get no accessibility bus unless `AT_SPI_BUS_ADDRESS`
  is set. The launcher warns. This happens with an abstract socket when the
  runtime directory is missing.
- **Evidence.** [architecture.md §6.7](../architecture.md#67-d-bus-proxy),
  `own_grants_of_portal_and_a11y_names_are_refused` (launcher and `lib/tests`),
  `doc_mount_point_must_be_the_users_fuse_mount` and
  `a11y_address_must_be_the_launchers_socket`.

### `documentPortal` and `a11yBus` are global

- **What.** There is a global switch for each, but no per-app
  `no-documents-portal` or `no-a11y-bus`. Both are on by default. Per-app
  switches are listed in [`TODO.md`](../../TODO.md).

### An app outlives its D-Bus proxy

- **What.** An app whose proxy dies keeps running without bus access. The
  launcher reports it on stderr and in the journal and removes the stale
  sockets. It does not restart the proxy or stop the app. Flatpak behaves the
  same way, without the report.
- **Why.** Stopping the app would end apps that work without D-Bus. A restarted
  proxy would need the sandbox's binds changed.
- **Cost.** The app loses its D-Bus features until you restart it. Many GLib
  apps exit on their own when the bus goes. The app never reaches the host's
  bus, because its bus sockets only lead to the dead proxy.
- **Evidence.** [architecture.md §6.7](../architecture.md#67-d-bus-proxy),
  §6.12 item 8 and VM test `vm-process`.

### Audit mode

- **What.** With `FLATNIX_AUDIT=1` the session bus proxy logs into a pipe that
  the launcher reads. At exit the launcher prints on stderr the `--talk-name`
  and `--own-name` lines that would have allowed what the proxy refused. It
  never offers host-escape names (4.3), `org.freedesktop.portal.*` or
  `org.freedesktop.impl.portal.*` as a line and names them with the reason
  instead. An `--own-name` line for a name that is not the app ID or below it
  is marked `CHECK`. Nothing is granted or written.
- **Risk.**
  - The app chooses which names it asks for. It can try a name on purpose to
    have it suggested and talk you into a grant.
  - Only the host-escape and portal names are withheld. Other names with power
    over the host are offered as lines, such as a settings service or a
    terminal that 4.3 does not list.
  - An own-name lets the app answer as that service to every host program that
    calls it.
  - The report shares stderr with the app, which can print a fake one before it
    exits. The real one is the last block. It is printed after the sandbox
    exited and ends with `end of the flatnix audit of <app ID>`.
  - The output covers only the features the run used.
  - The proxy's log carries the names and methods of the app's calls, which
    reach the terminal.
  - The launcher parses data the app controls. Lines and entries are bounded,
    names are validated, and the parser has a fuzz target.
- **Default.** Off.
- **How to decide.** Use it for single runs from a terminal when an app misses
  a D-Bus service. Read every line before you add it to
  `apps.<name>.permissions`, and look up any name you do not know. A report
  that offers a host-escape or portal name as a line is not from flatnix.
- **Evidence.** [troubleshooting.md](../troubleshooting.md#audit-mode),
  `run::audit` unit tests, fuzz target `audit_log`,
  `audit_mode_adds_only_the_session_log_to_the_proxy` and VM test `vm-audit`.

### Notifications for refused D-Bus names

- **What.** With `notifyBlocked` or `apps.<name>.notifyBlocked` the session bus
  proxy logs what it filters into a pipe the launcher reads. If the app asks
  for a name it may not own or see, a desktop notification shows the Nix line
  that grants it.
- **Risk.** The app chooses which names it asks for. It can make a notification
  suggest a grant of its choosing, for example a secret-service or
  password-manager name. That way it can try to talk you into widening its
  sandbox. These limits apply:
  - The notification never applies anything and has no action button.
  - Host-escape names
    ([4.3](04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)),
    portal names that `dynamicLauncher` and `spawn` withhold, and requests to
    own any portal name get no line.
  - Names are checked as D-Bus bus names, escaped and shortened.
  - Each name is shown once, at most five per launch and one every five
    seconds.

  What remains:
  - An `--own-name` line for a name a host service holds (other than the
    portals) is offered like any other. If you grant it, the app can take that
    name over when the service restarts.
  - A refusal that needed only to see a name gets a `--talk-name` line, which
    grants more.
- **Cost.** The proxy formats a log line for every message of the app on the
  session bus, and the launcher reads them. That is a small CPU cost for chatty
  apps. A log line that does not fit the pipe is dropped so that it does not
  slow the app's bus. A refusal can then go unreported or, rarely, be put down
  to the name of the message before it.
- **Not covered.** Refused calls to names the app can see, the system and
  accessibility buses, files, Spawn and launch refusals.
- **Default.** Off.
- **How to decide.** Turn it on for an app that misbehaves while you look for a
  missing D-Bus grant, or globally while you set up a new system. Read each
  suggested name before you add it, and add only names you expect the app to
  need.
- **Evidence.**
  [configuration.md](../configuration.md#notifications-for-refused-d-bus-names),
  `run::notify` unit tests (parser, message, escaping, portal names, rate
  limit, pipe reader and its bounded reads),
  `proxy_log_goes_to_the_pipe_with_sigpipe_ignored` and VM test `vm-dbus-names`
  (subtests "notifyBlocked") with a notification daemon stub.

## Logs and tools

### Log of a failed start

- **What.** When an app ends within 10 seconds with a non-zero status or a
  crash signal, the launcher saves its own messages of that start. Debug lines
  are included. They go to
  `$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log`. This is what
  `FLATNIX_DEBUG=1` would have printed.
- **Risk.** The file keeps the app ID, its grants, host paths and the app's
  command line, which has the file names you opened with it. It stays until the
  next failed start of that app or the end of your login session. It is mode
  0600 in 0700 directories and capped at 256 KiB. No sandbox can see or change
  it.
- **How to decide.** Delete the file if you do not want to keep it. Read it
  before you attach it to a public report.
- **Evidence.**
  [troubleshooting.md](../troubleshooting.md#the-launcher-log-of-a-failed-start),
  `run::advice` unit tests and `vm-fhs-env` subtest "failed start".

### `flatnix cves`

- **What.** With `cves.enable`, `flatnix cves` runs vulnix, unsandboxed, as
  you. It matches each app's package closure against the NVD feed. The command
  starts no app and changes no sandbox. It downloads the feed whole, so the
  server never learns what is installed.
- **Risk.**
  - vulnix's cache is a database of Python pickles. If an app could write it,
    now or earlier, the app would run code outside its sandbox when you next
    run the command. So the command keeps the cache in
    `$XDG_RUNTIME_DIR/.flatnix/vulnix`. No sandbox can reach that directory
    whatever it is granted, as with flatnix's own sockets. The command opens it
    by its real path and refuses it when it or `.flatnix` is a link, someone
    else's or writable by others. Without `$XDG_RUNTIME_DIR` it scans nothing.
  - A `--mirror` over plain http can be altered on the way and hide findings.
    The command warns.
  - The matching gives false positives and misses bundled code. No finding does
    not mean safe.
- **Cost.** The runtime directory is usually a tmpfs, so the cache takes
  memory, about 500 MB after a first run. The directory's default limit is 10 %
  of RAM. A first run can fail on a machine with less than about 6 GB of RAM.
  The cache is gone when your login session ends, and the first run of each
  session downloads the feed again.
- **Default.** Off.
- **How to decide.** Turn it on if you want to know which apps carry known
  vulnerabilities and will read the list. Run it on the machine that builds the
  system, because it needs the derivations. Use the default mirror or an https
  one. Remove the cache afterwards if memory is short.
- **Evidence.** [cves.md](../cves.md), `launcher/tests/cves_cli.rs`
  (`the_cache_is_out_of_every_sandboxs_reach`,
  `refuses_a_cache_it_cannot_trust`) and flake check `cves-command`.
