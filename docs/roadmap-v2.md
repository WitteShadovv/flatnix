# Open ideas

Design notes for features that flatnix does not have yet. What exists is
described in the [documentation](README.md). [`TODO.md`](../TODO.md) is the list
of open work with priorities, and it links here where a note helps.

Each idea stays opt-in, only adds information to the report or is a command of
its own. None relies on knowledge of single programs. A feature that needs data
gets a curated table in `lib/data/` with a test. Otherwise it uses signals of the
package and its toolkit.

- [Permission overrides](#permission-overrides)
- [Launchers of removed apps](#launchers-of-removed-apps)
- [Narrowed grants](#narrowed-grants)
- [Audit mode](#audit-mode)
- [Notifications for blocked actions](#notifications-for-blocked-actions)
- [Network control](#network-control)
- [Running packages imperatively](#running-packages-imperatively)
- [dconf](#dconf)
- [CVE report](#cve-report)
- [Provenance](#provenance)
- [Per-app seccomp from observed syscalls](#per-app-seccomp-from-observed-syscalls)
- [Permissions viewer](#permissions-viewer)
- [Permission diffs in pull requests](#permission-diffs-in-pull-requests)
- [aarch64 VM tests](#aarch64-vm-tests)
- [Audio isolation](#audio-isolation)

## Permission overrides

`runtimeOverrides`
([trade-off 4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental))
reads files that you write by hand. Missing are:

- **A command that writes them.** The shim could handle `flatpak override` with
  `--show` and `--reset` for the IDs of flatnix apps and write the flatnix file.
  The launcher already has the parser and the writer (`parse_finish_args`,
  `Context::save_metadata`). A command of its own (`flatnix-override`) or a GUI
  would also work. It has to refuse host-escape grants itself, because the
  loader applies them, and it must run outside every sandbox.
- **A switch for managed machines.** One option turns on the files of the
  administrator and those of the user. A setting in `/etc/flatnix/host.json`
  could turn off the user's only.
- **Permissions for all apps in Nix.** `security.flatnix.overrides` would
  generate `/etc/flatnix/overrides/global`.

Grants in Flatpak's own override files are not applied
([4.6](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed)).
An option could apply them, but not by default. Flatpak's global file often holds
rules for real Flatpak apps, such as `--filesystem=xdg-download`, and they would
change every Nix app.

Flatseal lists the apps that Flatpak has deployed, so it does not list flatnix
apps. flatnix does not fake a deploy for it. The real `flatpak` would then see
installed apps without a commit and fail in `flatpak list`, `update` and
`repair`.

Open questions:

- Is a GUI wanted, or is a command enough?
- Does `flatpak override` work for an app ID that is not installed? Without the
  shim a user depends on it.

## Launchers of removed apps

A launcher that an app added through the DynamicLauncher portal stays in the menu
after the app is removed
([trade-off 3.5](security-tradeoffs/03-portals-and-process-creation.md#35-the-flatpak-shim)).
The portal writes `TryExec`, which hides such an entry, only if `.flatpak-info`
names a path like `<dir>/app/<appId>` and `<dir>/exports/bin/<appId>` is
executable. flatnix would need an `original-app-path` of that form and a wrapper
there.

## Narrowed grants

For `strictness = "narrowed"`
([trade-off 4.14](security-tradeoffs/04-identity-permissions-and-data.md#414-narrowed-broad-grants-strictness--narrowed)):

- a full run of the app matrix with the rules, compared with a run without them.
  It decides whether the rules stay, whether `host-os` and the `xdg-config`
  family get rules and whether `"narrowed"` can become the default.
- a VM test in which a narrowed app opens a file through the FileChooser portal

## Audit mode

[`FLATNIX_AUDIT=1`](troubleshooting.md#audit-mode) covers the session bus. Ideas
for more:

- **The system and accessibility buses.** The proxy writes one log for all buses
  and does not name the bus. This needs one proxy per bus or a tag in the log of
  xdg-dbus-proxy.
- **Network.** Record whether the app opened an internet socket and to which
  addresses. An app that never did gets `--unshare=network` suggested.
- **Narrower grants**, such as "`home` was used only below `~/Documents`".
- **A command and a record.** `flatnix audit <app>` would keep a record below
  `$XDG_STATE_HOME/flatnix/audit/<appId>/`, with mode 0600 because it names the
  files and hosts the app used.
- **Files**, see below.

A path that the sandbox does not grant is not mounted, so the app sees `ENOENT`
and no permission error. Two kernel features do not help. Landlock's audit log
has only denials of Landlock rules, which flatnix does not use for files, and an
ordinary user often cannot read it. fanotify on the host sees only files that
exist in the sandbox.

So a recorder would be a seccomp user-notification supervisor. A stacked filter
sends it the syscalls that take a path. It records the path and lets the call go
on unchanged. It decides nothing, so a path that changes after it was read does
no harm.

- bwrap cannot load a filter with a listener. A small helper in the sandbox has
  to install it right before the app starts and pass the listener out over a
  socket. A new bwrap option would also do.
- The supervisor resolves each path through `/proc/<pid>` and maps it back to the
  host through the sandbox's binds. It reports only paths that exist on the host
  and are not granted, or that are in a broad grant.
- It parses data that the app controls, so it needs limits and a fuzz target. It
  also slows every path lookup.
- An app can open `~/.ssh` on purpose to have the grant suggested. Grants that
  the report marks `CHECK` are named with their risk and never offered as a line,
  as for host-escape names today.

## Notifications for blocked actions

[`notifyBlocked`](configuration.md#notifications-for-refused-d-bus-names) covers
names on the session bus. Ideas for more:

- Spawn calls that `spawn = "none"` refuses, with `apps.<name>.spawn` as the
  setting to change. Steam stops at its first start because of such a call.
- launches that a policy refuses, such as `landlock = "require"`. The launcher
  exits before the app runs, so this needs its own opt-in.
- the system and accessibility buses, as for the audit mode
- a limit per login session in place of the one per launch
- a curated table of names that a host service holds, such as
  `org.freedesktop.secrets`. They would get an explanation and no `--own-name`
  line, as the names of portals do.
- a fuzz target for the parser of the proxy's log

## Network control

For `apps.<name>.network`
([trade-off 6.5](security-tradeoffs/06-host-exposure.md#65-network-control-a-private-namespace-through-pasta)):

- **Allowed names**, `allow = [ "example.org:443" ]`. A resolver in the launcher
  answers only the listed names and adds their addresses to the packet filter of
  the namespace. Names on a content delivery network share addresses, so an
  allowed name can open more than it says.
- **A log of the names** the app looked up. It is personal data, so it would be
  off by default.
- **Forwarded ports** from the host's loopback, `forward = [ 8080 ]`. Logins that
  redirect to a port of the app need them.
- **Only the LAN**, without the internet.
- **`"none"`** as a value. Today that is `--unshare=network` in `permissions`.
- **One app through a SOCKS proxy, Tor or WireGuard.** This would start as a
  recipe in the documentation.

CLI sandboxes use the same code, so they would get these too.

## Running packages imperatively

For [`flatnix run`](configuration.md#running-a-package-imperatively):

- `nix shell`, flake `apps` outputs, store paths and Nix files as installables
- `apps.<name>` entries for a run with `--app-id`
- a garbage-collection root for the wrapper
- a shell integration, if the alias in the guide proves too weak. It would send
  packages with a desktop app through `flatnix run` and leave all others alone.

## dconf

`dconf.enable`
([trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path))
could become the default, as under Flatpak. Spawn sub-sandboxes do not get the
files yet.

## CVE report

For [`flatnix cves`](cves.md):

- a mode that maps outputs to derivations at build time, so that a system
  deployed from another machine can be scanned
- vulnix's whitelist files
- another place for the cache that no sandbox can reach, for machines with little
  memory

## Provenance

For the [provenance in the report](security-tradeoffs/04-identity-permissions-and-data.md#413-source-provenance-is-the-package-maintainers-claim):

- Flathub's `verified` and FLOSS flags next to it. The database has them.
- the provenance of an app that comes from another package of an aggregate, which
  shows `unknown`
- CLI sandboxes, which do not record it
- an opt-in build check for binary apps with broad grants

## Per-app seccomp from observed syscalls

Every app gets Flatpak's filter for its features. A program that needs a few
dozen syscalls can still make all others that the filter allows, which exposes
more of the kernel than necessary.

A recording run with the supervisor of the [audit mode](#audit-mode) could write
the list of syscalls that the app made. You commit it and set
`apps.<name>.seccomp.allow = ./app-syscalls.json`. The builder makes a stacked
filter from it that runs next to Flatpak's, as the
[io_uring filter](../seccomp/README.md#the-stacked-io_uring-filter) does. Stacked
filters can only narrow.

- Syscalls outside the list fail with `ENOSYS`, so that libraries fall back as on
  an older kernel.
- The syscalls that an app uses to sandbox itself (`seccomp`, `prctl`,
  `landlock_*`, `unshare`) are always allowed. A browser engine could otherwise
  run without its own sandbox. This list has to grow with the kernel.
- The cost is breakage that is hard to trace. A recording misses what the run did
  not do, and a library update can switch to a newer syscall.

Open are `ENOSYS` or `EPERM`, and whether arguments are filtered too.

## Permissions viewer

For [`flatnix permissions`](configuration.md#where-a-permission-comes-from):

- an interactive view over all apps, in the terminal or as a GUI. Changing a
  permission would print the Nix line for it.
- the sources of a CLI sandbox's permissions, which its builder does not record
- a VM test that applies a printed snippet and compares `--show-permissions`
  before and after

## Permission diffs in pull requests

For the [GitHub Action](updates.md#24-in-pull-requests-to-your-configuration-github-action-optional):

- a policy file for `flatnix-permissions-diff` with grants that are never allowed
  or only with an acknowledgement
- a workflow that builds two real NixOS configurations through the action. The
  test today uses finished manifests.

## aarch64 VM tests

CI builds aarch64 and runs no VM tests there, because GitHub's arm64 runners have
no `/dev/kvm`. There are three ways, and they can be combined:

- a few tests in QEMU's software emulation with longer timeouts. This is many
  times slower, so it can only be a scheduled smoke test.
- all tests, as soon as the runners have `/dev/kvm`
- a runner on arm64 hardware. Code from a fork's pull request would get that
  machine. So it has to be reset after each job and run only for pushes to
  `development` and `main`.

## Audio isolation

`audio = "playback-only"`
([trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket))
covers apps that use the PulseAudio protocol on a system with PipeWire. Ideas for
more:

- **Native PipeWire clients.** PipeWire's security context gives a sandbox a
  socket whose clients carry properties that the launcher chose. An app that
  needs `pipewire-0` could get a restricted one of its own. Today it gets the
  full socket or none.
- **Recording after a dialog**, as the Camera portal does it for cameras. This
  needs a new portal upstream and apps that use it.
- **Other apps' playback streams** stay visible. WirePlumber's rules cannot tell
  the app's own stream from another one, and a hidden stream of its own cannot
  play.
- **Systems with PulseAudio itself.** A filtering proxy for its protocol, like
  xdg-dbus-proxy, would work with any server. It needs a parser for a large
  protocol with untrusted input, one process per app and a hop for every audio
  packet.

Whether a global default level makes sense is also open.
