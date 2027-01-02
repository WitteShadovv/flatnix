# flatnix and Flatpak

flatnix builds each app's sandbox the way `flatpak run` does, from the
permissions of the app's Flathub build. The first part of this page
compares the security model of the two. The second part is a
feature-by-feature audit.

[`security-tradeoffs.md`](security-tradeoffs.md) lists every trade-off
with its risk, its default and a recommended configuration.
[`TODO.md`](../TODO.md) lists the open gaps.

## Contents

- [Summary](#summary)
- [Threat model](#threat-model)
- [Same as Flatpak](#same-as-flatpak)
- [Stricter than Flatpak](#stricter-than-flatpak)
- [Different from Flatpak](#different-from-flatpak)
- [What a package can claim](#what-a-package-can-claim)
- [What stays unsandboxed](#what-stays-unsandboxed)
- [App identity](#app-identity)
- [Not implemented](#not-implemented)
- [Known gaps](#known-gaps)
- [Feature-by-feature audit](#feature-by-feature-audit)
  - [1. Sandbox mechanisms](#1-sandbox-mechanisms)
  - [2. Permissions and policy](#2-permissions-and-policy)
  - [3. Desktop integration and runtime UX](#3-desktop-integration-and-runtime-ux)
  - [4. Distribution and lifecycle](#4-distribution-and-lifecycle)
  - [5. Tooling, testing and project](#5-tooling-testing-and-project)
  - [Security capabilities side by side](#security-capabilities-side-by-side)

## Summary

flatnix uses the same sandbox mechanisms as Flatpak and is stricter in
several places. The namespaces, mounts, D-Bus proxy rules, Wayland
security context, X11 cookie filtering, instance layout and portal
identity (`/.flatpak-info`) all work as in Flatpak.

- The seccomp filters are byte-identical to Flatpak 1.18.6 for all 16
  variants on x86_64 and aarch64. CI checks this.
- The D-Bus rules are Flatpak's and fail closed. A few are narrower: names of
  desktop shells, Spawn and DynamicLauncher.
- Portals identify flatnix apps by their app ID, as they do for Flatpak
  apps.

What goes into the sandbox is different:

- The app ID comes from strings the package itself ships: metainfo and
  desktop IDs, program names, the package name and `meta.homepage`. Some
  go through a curated alias table. See [App identity](#app-identity).
- The permissions were written for Flathub's build of the app. flatnix
  applies them to the nixpkgs build, which is a different binary.
- Some programs run unsandboxed by default. These are system components such
  as portal backends, the built-in excludes such as terminals and editors,
  and anything installed or started outside the package lists. See
  [What stays unsandboxed](#what-stays-unsandboxed).

[Stricter than Flatpak](#stricter-than-flatpak) lists where flatnix
confines more. Flatpak is stronger in these places:

- **App identity.** Flatpak binds an app ID to a GPG-signed remote and the
  app's own metadata. flatnix derives it from what the package says about
  itself and then applies Flathub's permissions to the nixpkgs build. Two
  signals must match a Flathub app. Its broad grants need three signals or
  your `apps.<name>.appId`. The package ships all of these signals itself
  ([What a package can claim](#what-a-package-can-claim)).
  [App identity](#app-identity) lists the controls that limit this.
- **Coverage.** Every app installed as a Flatpak is sandboxed. flatnix
  misses imperative Nix installs, packages that modules reference
  directly, raw store paths, built-in excludes and the desktop components
  you exclude ([What stays unsandboxed](#what-stays-unsandboxed)).
- **Export filtering.** flatnix applies Flatpak's key allowlists, MIME
  rewriting and search-provider rules. It does not filter exported icons,
  MIME packages and metainfo by app-ID prefix. It also exports KDE service
  menus, file-manager actions, contractor files and kglobalaccel
  components, which Flatpak never does. These are key-filtered and keep
  only the actions that start the app. From the rest of `etc/` and
  `share/` it exports only icons (also `share/pixmaps`), metainfo and man
  pages
  ([trade-off 6.8](security-tradeoffs/06-host-exposure.md#68-what-a-sandboxed-app-exports-to-the-host-an-allowlist)).
- **Spawn next to a system Flatpak.** With `services.flatpak.enable`,
  Spawn for flatnix apps is off unless you set
  `spawn.interceptFlatpakPortal`. Without Spawn, Chromium's own sandbox
  and Steam's games do not work inside flatnix.
- **Updates.** Flatpak asks before an update adds permissions. flatnix
  lists the changes on activation and with `flatnix-permissions-diff` but
  never stops a switch ([trade-off 4.8](security-tradeoffs/04-identity-permissions-and-data.md#48-permission-changes-on-update-shown-not-prompted)).
- **32-bit apps on 64-bit hosts.** flatnix has no `PER_LINUX32`
  personality and does not select multiarch by app architecture. Some
  32-bit apps may not work because of this. It does not weaken seccomp.
- **Parental controls.** flatnix has no equivalent of malcontent.
- **Per-run options.** `flatpak run` has `--devel`, `--sandbox`, the
  context options and the fd and parent options.
- **Maturity.** Flatpak has years of field use, a private security list and
  a CVE process with a supported-versions table. Its NEWS lists 35 handled
  CVEs, most of them reported by outside researchers. It is tested on many
  architectures and much hardware. flatnix's first release came out in
  December 2026 ([status](../README.md#status-and-limits)). CI starts no
  apps on aarch64. [Known gaps](#known-gaps) lists the paths without a
  test.

"Identical" on this page means identical by code reading and by the probe
and VM tests cited. It describes the mechanism. It says nothing about the
app ID or the permissions the mechanism is given.

## Threat model

The app is untrusted. Everything outside the sandbox is trusted:

- the launcher, `bwrap`, xdg-dbus-proxy and the portals
- your Nix configuration
- other processes running as your user

flatnix gives an app roughly the confinement it would have as a Flathub
Flatpak. It protects against an app:

- reading or writing host files it has no filesystem grant for
- using the network, audio, devices or D-Bus names it has no grant for
- seeing or signalling processes outside its sandbox
- reading the Nix store beyond its own closure or reaching the Nix daemon
- taking the listed host-escape grants, such as `flatpak-spawn --host`,
  from its Flathub entry. The list is finite
  ([What a package can claim](#what-a-package-can-claim)).

It does not protect against:

- kernel exploits. The sandbox shares the host kernel, as Flatpak does.
- apps that keep a `home` or `host` grant (see below).
- X11 apps reading each other's input and windows.
- malicious code in nixpkgs itself. flatnix sandboxes what nixpkgs builds
  and does not review it.
- programs that run unsandboxed. These include imperative installs, system
  components such as shells and portal backends, desktop components you
  exclude and the rest of
  [What stays unsandboxed](#what-stays-unsandboxed).
- an app you opt in with `allowUserNamespaces` hiding or forging its app
  ID. This works towards a compositor without the Wayland security context
  that reads `/.flatpak-info` instead. Under the default
  `wayland.securityContext = "auto"` the launcher warns each time such an
  app starts. `"require"` refuses to start it
  ([trade-off 1.1](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)).

The sandbox is only as strong as the app's permissions. An app that
Flathub grants `--filesystem=home` or `--socket=x11` can read your home
directory or log your X11 keystrokes, as it can under Flatpak. For example
`gnome-text-editor` has `filesystems=host` and can write `~/.ssh`.

A writable grant like that equals running code outside the sandbox. So
does a writable grant of the whole `~/.config` or `~/.local`. The report
adds a `NOTE` to each. `host` reaches the raw session bus even when it is
read-only, and the report marks it `CHECK`.

Broad grants pass through by default. These opt-in settings deal with them:

- `security.flatnix.warnBroadGrants = true` lists them.
- `security.flatnix.broadGrantsCheck = "error"` makes each one a build
  error until you narrow or acknowledge it.
- `strictness = "narrowed"` narrows some of them by rule.

See [Narrowing broad grants](configuration.md#narrowing-broad-grants) and
[trade-off 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants).

An app whose Flathub build grants the PulseAudio socket can play sound and
also record from the microphone, as under Flatpak. Any client of that
socket can ask for full access
([App guides](apps.md#cost-2-app-identity-towards-services-that-read-flatpak-info),
[trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).
Use `--nosocket=pulseaudio` for an app that needs neither.

A wrapped app without a Flathub match gets the strict profile:
`--share=ipc --socket=wayland --socket=fallback-x11 --device=dri`. That
gives it a window and the GPU. It gets no network, audio, host files or
bus names. Files reach it only through the FileChooser and Documents
portals. A package flatnix does not wrap runs unsandboxed
([What stays unsandboxed](#what-stays-unsandboxed)).

What a sandboxed package ships is untrusted too. Flatpak ties an app ID to
the remote that signed the app. A Nix package names its own desktop and
metainfo IDs, so flatnix checks them
([What a package can claim](#what-a-package-can-claim)).

[architecture.md §1](architecture.md#1-goal-and-threat-model) has the full
model and its invariants.

## Same as Flatpak

- The namespaces: a user namespace with `--disable-userns` plus pid, IPC
  and network namespaces. The mount order is the same and the root is a
  tmpfs.
- The 16 seccomp filters, byte for byte. CI compares them with the BPF
  that nixpkgs' `flatpak run` passes to `bwrap` on x86_64 and aarch64
  (`seccomp-flatpak-parity`). flatnix adds the `userns` and `nsnomount`
  variants for CLI sandboxes and apps with `allowUserNamespaces`.
- `/.flatpak-info`, the instance directories, the `.ref` locks,
  `bwrapinfo.json`, the per-app `tmp` and `xdg-run` directories and
  Flatpak's instance garbage collection. Instance IDs are numeric and
  shared with real Flatpak.
- The D-Bus proxy. It runs in its own `bwrap` with the same filtering
  rules, implicit own-names and accessibility bus handling.
- The meaning of sockets, devices, filesystems, `persist`, the `xdg-*`
  directories, `~/.var/app/<appId>`, the document portal and
  `--file-forwarding`.
- The Wayland security context (`wp_security_context_v1`, engine
  `org.flatpak`). Some compositors lack it: Mutter in GNOME, Weston,
  Wayfire, Cage and gamescope. There flatnix falls back to the raw socket,
  as Flatpak does. It warns when that socket offers privileged globals such
  as screen capture or input injection.
  `wayland.securityContext = "require"` refuses to start instead
  ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
- `--socket=inherit-wayland-socket`. It passes a raw compositor connection
  from `WAYLAND_SOCKET` into the sandbox.
- Broad grants. `filesystems=host` and `host-root` expose the raw session
  bus and the compositor, PipeWire and PulseAudio sockets, even when they
  are read-only ([below](#filesystemshost-and-host-root)).

## Stricter than Flatpak

The two largest differences are new defaults. The next two sections
describe them and [`wayland-only.md`](wayland-only.md) has their design.

- **X11 policy.** An app that declares Wayland gets no X11 while the
  session has a Wayland display ([X11 policy](#x11-policy)).
- **Landlock IPC scoping.** The sandbox cannot reach abstract Unix sockets
  or signal processes outside it
  ([Landlock IPC scoping](#landlock-ipc-scoping)).

The others:

- The root is remounted read-only. `$HOME` is a tmpfs when it is not
  exported (`hardening.readOnlyRoot`,
  [architecture.md §6.11](architecture.md#611-hardening-beyond-flatpak-all-),
  `vm-basic`, `vm-strict`).
- The environment is an allowlist. Flatpak passes everything except an
  unset list
  ([architecture.md §6.6](architecture.md#66-environment-allowlist-deliberately-stricter-than-flatpak),
  PARITY).
- Only the app's closure of `/nix/store` is visible. `/nix` and the
  nix-daemon socket stay hidden even under `filesystems=host`. Flatpak
  exposes them writable on NixOS (PARITY, `vm-sandbox`).
- A guard refuses to export `.flatpak`, `.flatpak-helper`, `.dbus-proxy`
  and `.flatnix` in your runtime directory. It masks them under `host`
  (architecture.md §6.3, row H).
- A finite list of host-escape grants is not taken from Flathub metadata.
  Other grants that let a host program load code are applied
  ([What a package can claim](#what-a-package-can-claim)).
- Some desktop shells serve several well-known names on one session-bus
  connection. A grant of one of those names reaches only that service's
  own objects ([architecture §6.7](architecture.md#67-d-bus-proxy)).
- A wrapped package without a Flathub match gets the strict profile
  instead of running unsandboxed (`defaultPolicy`, `vm-strict`). The
  profile is in [Different from Flatpak](#different-from-flatpak).
  Packages flatnix does not wrap still run unsandboxed.
- Spawn is per app. Flatpak lets every app call Spawn. flatnix gives each
  app an access level, which is `none` by default
  ([trade-off 3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)).
- The DynamicLauncher portal is per app. Only apps with
  `apps.<name>.dynamicLauncher = true` can reach it
  ([trade-off 3.1](security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in)).
- Flatpak override files can only narrow permissions. A file that cannot
  be read aborts the launch, where Flatpak ignores it
  ([trade-off 4.6](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed)).
- Runtime-override files are checked for owner, mode, type and size and
  read with `O_NOFOLLOW`. They fail closed and are masked from every
  sandbox (`launcher/src/overrides.rs`).
- The sound, print, ssh-agent, pcscd and gpg-agent sockets are checked
  before they are bound. A symlink in their place is refused. The file
  must be a socket owned by you or root, and it is bound by file
  descriptor. A socket named by a client configuration in the home
  directory must also be in its service's socket directory. Flatpak binds
  whatever path the configuration or a planted symlink names
  ([trade-off 6.9](security-tradeoffs/06-host-exposure.md#69-sound-print-and-agent-sockets-only-checked-sockets-are-bound)).
- Writable Flathub grants of `xdg-run/keyring`, `xdg-run/gnupg` and
  `xdg-run/pulse` are kept read-only.
- `command` must resolve into the app's closure
  ([architecture.md §6.11](architecture.md#611-hardening-beyond-flatpak-all-)).
- The seccomp generator rejects unknown `--arch` values
  ([`seccomp/README.md`](../seccomp/README.md)).
- Permission updates roll back atomically with the system generation.
- `flatnix-run --print-bwrap-args` prints the sandbox argv without side
  effects.

### X11 policy

`x11 = "wayland-preferred"` is the default. An app that declares Wayland
(`--socket=wayland`, also as a conditional permission) then never gets X11
while the session has a Wayland display. Its `x11` grant becomes
`fallback-x11`, so it still gets X11 on a session without Wayland.

The exception is an app whose programs are X11-only clients. The build
keeps its X11 when all three of these hold:

1. Nothing the app runs carries Wayland window code (xdg-shell client
   code). The search covers the programs, the libraries they link or
   `dlopen()`, the app's own packages and its toolkits' plugins. It also
   covers the library directories its wrappers name, such as a Qt 5 app's
   `QT_PLUGIN_PATH`.
2. That search was complete.
3. A program the app runs, a file of that program's package or a library
   it links directly imports an X11 connection call. Examples are
   `XOpenDisplay`, `xcb_connect` and the X Toolkit's `XtOpenApplication`.

xterm, xeyes, st, feh, mupdf-x11, the default Lucid build of Emacs and
Octave keep X11 this way. The report says:

```text
NOTE: X11 kept: <program> uses X11 (imports <symbol>) and has no Wayland client code
```

An app also keeps its X11 when something sets a toolkit's backend variable
to X11 only, whatever Wayland code the app carries. The variables are
`SDL_VIDEODRIVER=x11`, `GDK_BACKEND=x11`, `QT_QPA_PLATFORM=xcb` and
`ELECTRON_OZONE_PLATFORM_HINT=x11`. They count in the app's own
environment, its desktop entry's `Exec` line or a wrapper it runs:

```text
NOTE: X11 kept: <wrapper> sets <NAME>=<value>, which selects X11 whatever Wayland code the app has
```

Every unclear case loses X11, so the policy fails closed. That includes
Python apps, toolkits loaded at run time, an incomplete search and the
Steam client. It also includes Java apps, because nixpkgs' OpenJDK links
GTK 3 into every JVM and Temurin's wrapper puts it on `LD_LIBRARY_PATH`.
The report then says:

```text
CHECK: X11 removed (wayland-preferred): no Wayland window code found, but no X11-only evidence either
```

The policy only takes grants away. It never adds X11 or `wayland` to an
app that did not ask for it, and it sets no toolkit-specific variables or
arguments. An X11-only app gets Wayland only through
`apps.<name>.permissions = [ "--socket=wayland" ]`.

A package that declares X11 and carries an X11-only client or forces an
X11 backend keeps X11, as under Flatpak. To enforce the rule for such an
app, set `apps.<name>.x11 = "wayland-preferred"` or `"deny"`. Apps without
Wayland keep X11 and the report marks them `NOTE: X11 app`. With
`x11 = "deny"` no app gets X11.

**The policy breaks apps that need X11 although they declare Wayland**
whenever the detection cannot prove it. In Flatpak, `wayland` plus `x11`
without `fallback-x11` means such an app. The report has a line for every
rewritten app. Set `apps.<name>.x11 = "flatpak"` to give it its X11
back. See [Apps that need X11](apps.md#apps-that-need-x11).

For apps that share the network, removing X11 is effective only where
Landlock is in effect ([Landlock IPC scoping](#landlock-ipc-scoping)).

"Has a Wayland display" is Flatpak's test of `WAYLAND_DISPLAY`. An app
started from an environment without it gets X11 if the compositor does not
listen on `wayland-0`. The launcher warns and names the live socket.

[Trade-off 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)
has the numbers from the Flathub database.
[wayland-only.md §2.6](wayland-only.md#26-x11-client-detection) has the
rule and the measurements.

### Landlock IPC scoping

`landlock = "auto"` is the default. On Linux 6.12 and later the sandbox
then cannot connect to abstract Unix sockets created outside it and cannot
signal processes outside it.

Under Flatpak, an app with `--share=network` shares the host's network
namespace and every abstract socket in it. That includes the X server's
`@/tmp/.X11-unix/X0`, legacy abstract D-Bus and IBus sockets and other
sandboxes' sockets. Taking the X11 socket away would not stop such an app
from talking to the X server. About 2,600 Flathub apps share the network.

The scoping does not affect path sockets. Wayland, PipeWire, PulseAudio,
the D-Bus proxy, the ssh and gpg agents and Chromium's singleton socket
all use those.

There are two exceptions:

- An app that is granted a local X11 display and the network gets only the
  signal scope. libxcb does not fall back from a refused abstract X socket
  to the path one. The report says
  `NOTE: X11 + network: abstract-socket scoping off (Landlock scopes signals only, Flatpak scopes neither)`.
- Two instances of one network app cannot reach each other's abstract
  sockets, because each launch is its own Landlock domain. Path sockets
  work, and apps normally use those for single-instance handling.
  `apps.<name>.landlock = "off"` restores Flatpak's behaviour for an app.

Landlock is missing on an older kernel, when it is not in `lsm=` or with
`landlock = "off"`. The X11 policy still removes the X11 socket and
`DISPLAY` then. But an app with `--share=network` can still reach the X
server's abstract socket, as under Flatpak. X servers that accept local
clients without a cookie, such as wlroots' Xwayland, then give it full X11
access. The launcher warns on every such launch when `DISPLAY` names a
local display. The report has a `NOTE` for every app with the network and
`landlock = "off"`.

What happens without Landlock depends on the X11 policy:

- The default `wayland-preferred` warns and starts the app.
- Under `x11 = "deny"`, an app with the network fails closed.
  `landlock = "auto"` then acts like `"require"` and refuses to start
  (exit status 126). On a kernel older than 6.12 that is every network app
  under `x11 = "deny"`. `apps.<name>.landlock = "off"` accepts the risk for
  one app, and the error says so.
- `landlock = "require"` refuses for every app.

Upstream Landlock has ABI 6 from Linux 6.12. A launch without it on such a
kernel warns and names the cause, for example Landlock missing from
`lsm=`. `landlock = "off"` silences that.

[Trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)
has the risk and the recommended setup.
[Trade-off 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp) covers X servers
that listen on TCP. Neither mechanism blocks those.

## Different from Flatpak

| Area | flatnix | Flatpak |
|---|---|---|
| `/usr`, `/app` | only the app's store closure at its own `/nix/store` paths, plus `/bin/sh` and `/usr/bin/env` | runtime and app trees |
| `buildFHSEnv` apps (FHS mode) | the package's FHS root (`/usr`, `/lib*`, `/bin`, its own `/etc` entries) inside the one flatnix sandbox. Its own bubblewrap script never runs. No host `/etc` or host directories are mounted. `ld.so.cache` is on a small writable tmpfs | none (Flathub apps ship their own runtime) |
| `/etc` | a small synthesised set: passwd, group, nsswitch, fonts, CA bundles, ALSA, timezone, machine-id | the runtime's `/etc` |
| host environment | an allowlist of variables | everything except an unset list |
| root filesystem | remounted read-only, with `$HOME` as a tmpfs (`hardening.readOnlyRoot`) | writable tmpfs |
| GPU, fonts, icons | the host's `/run/opengl-driver` and NixOS fontconfig, and the icon themes from your profiles | GL extensions, runtime fonts |
| themes | the host's GTK themes, `~/.themes`, `~/.icons`, toolkit configuration and the selected Qt theme plugins from your Nix profiles, read-only (`hostTheming`, [trade-off 6.1](security-tradeoffs/06-host-exposure.md#61-host-theming)) | theme extensions. Your files only with a `--filesystem` grant |
| runtime-directory guard | refuses `.flatpak`, `.flatpak-helper`, `.dbus-proxy` and `.flatnix` paths, even under `host` | none |
| app ID | from metainfo and desktop IDs and an alias table. A second signal of the package (program names, package name, homepage) must agree. It is never guessed. Broad grants need three signals or your `appId`. Unknown apps get the strict profile | the manifest, bound to the signed remote |
| Flathub grants of well-known host-run locations (the Flatpak and systemd bus names, container sockets, writes to autostart, systemd user units, shell start-up files) | not applied unless you grant them per app. Flathub's other grants are applied, including ones a host program may load code from ([Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs)) | applied |
| `flatpak override` and Flatseal files | their restrictions apply and their grants do not. A broken or unreadable file stops the launch | both apply. A broken file stops the launch and an unreadable one is ignored |
| systemd scope | `app-flatnix-<appId>-<id>.scope`, and none inside a `.service` | `app-flatpak-...` |
| X11 next to Wayland | `x11` becomes `fallback-x11` (`x11 = "wayland-preferred"`) | as declared |
| `XDG_SESSION_TYPE` | names the only display in the sandbox: `x11` for an app without Wayland, `wayland` for one without X11. Chromium and Electron up to Chromium 156 need this to pick a display they can reach. An app's own `environment` value wins | the host's value |
| abstract Unix sockets, signals | Landlock scopes both to the sandbox (`landlock = "auto"`, Linux 6.12 and later) | shared with the host's network namespace (`--share=network`). Only the pid namespace limits signals |
| DynamicLauncher portal | not reachable unless `apps.<name>.dynamicLauncher = true`. Every other portal as in Flatpak | reachable by every app |
| Spawn portal | per-app access, `none` by default | every app |
| document portal exports | the portal asks the installed Flatpak of the same app ID, not flatnix ([below](#the-document-portal-asks-the-installed-flatpak)) | the portal asks Flatpak |

Wrapped apps without a Flathub match get the strict profile described in
the [threat model](#threat-model).

### The document portal asks the installed Flatpak

For FileChooser exports, xdg-desktop-portal asks the installed Flatpak
with the same app ID for its file access. It does not ask flatnix. If you
have a Flathub copy with broader access, the portal may return a host path
that the flatnix sandbox cannot open. The reverse does not happen. Without
such a Flatpak, the `flatpak` shim answers from the flatnix profile. See
[trade-off 6.4](security-tradeoffs/06-host-exposure.md#64-the-document-portal-asks-the-installed-flatpak).

### `filesystems=host` and `host-root`

These grants expose your runtime directory under `/run/host/root`, as in
Flatpak. That includes the raw session bus and the compositor's Wayland
and IPC, PipeWire and PulseAudio sockets. `:ro` does not help, because
`connect()` works on a read-only bind. Don't rely on the sandbox for an
app with these permissions. The report marks it with a `CHECK`. flatnix
masks only its own and Flatpak's bookkeeping directories there. See
[trade-off 6.2](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root).

## What a package can claim

A Nix package names its own app IDs and declares its own metadata, so
flatnix limits what a package can get that way.

**Flathub matches.** flatnix adopts a match only when a second signal of
the package agrees with it. The signals are its IDs, program names,
package name and `meta.homepage`. An alias table entry counts as the
signal it is keyed by. The match's broad grants need three signals or your
`apps.<name>.appId`
([trade-off 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
The ID and the signals come from the same package. This stops accidental
matches but not a package built to look like another app.

flatnix never takes a Flathub app's ID as a package's own ID. At launch it
refuses an ID that only the package claims while a real Flatpak with that
ID is installed ([App identity](#app-identity)).

**Host-escape grants.** flatnix does not take these grants from the
Flathub database:

- talking to `org.freedesktop.Flatpak` (`flatpak-spawn --host`) or
  `org.freedesktop.systemd1` on the session bus
- the unfiltered `session-bus` and `system-bus` sockets
- docker, podman and libvirt sockets
- Hyprland's, sway's, niri's and i3's IPC sockets, read-only ones too
- write access to autostart, systemd, D-Bus service, `~/.local/bin` or
  shell and session start-up locations, or to a directory between one of
  them and its base directory (such as `xdg-config/systemd`)

The report lists them as `CHECK`. Grant one with
`apps.<name>.permissions` if you want Flatpak's behaviour for that app.

The list is finite. Host programs also load code or configuration from
other places, such as an editor's configuration directory. A write grant
to one of those is applied as Flathub declares it.
[Trade-off 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)
has the full list.

**Other files.** flatnix routes every command of a sandboxed package's
user units through the launcher and drops the links that would enable them
at login. It leaves out shell start-up and completion scripts. It also
leaves out the plugin directories that unsandboxed programs load, such as
those of Qt, GTK, GStreamer and audio plugins.

`filesystems=home` or `host` with write access is as powerful as under
Flatpak. Such an app can edit your shell start-up files. So can an app
with the whole `xdg-config` (`~/.config`) or `xdg-data`
(`~/.local/share`). flatnix keeps these grants and reports them as broad
grants
([trade-off 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants)).

## What stays unsandboxed

A package that is part of the desktop session may not work sandboxed.
flatnix leaves *system components* unsandboxed. These are packages that
ship a session file, a portal backend or a system service.

A *desktop component* is a bar, shell, launcher, notification daemon, lock
screen or display tool. flatnix detects and reports these but sandboxes
them unless you exclude them ([Desktop components](#desktop-components)).

These programs also run unsandboxed:

- The built-in excludes: terminal emulators, desktop shells, file
  managers, editors and IDEs, FHS game launchers other than Steam, and
  admin tools
  ([trade-off 5.4](security-tradeoffs/05-what-stays-unsandboxed.md#54-built-in-excludes-and-defaultpolicy)).
- Every `buildFHSEnv` package, Steam included, with `fhs.enable = false`.
  The modules warn and name each one in the system's, the users' and Home
  Manager's package lists. To take a single FHS package out of the
  sandbox, add it to `exclude` instead
  ([trade-off 7.1](security-tradeoffs/07-fhs-mode-and-steam.md#71-fhs-packages-their-own-sandbox-options-are-not-applied)).
- Imperative installs (`nix profile install`, `nix-env -i`, `nix run`,
  `nix shell`). `flatnix check` lists the copies that shadow a sandboxed
  app or CLI tool for your user. With `imperativeRun.enable` you can use
  `flatnix run` instead of `nix run` to run a flake's package sandboxed
  ([Running a package imperatively](configuration.md#running-a-package-imperatively)).
- Programs started by their raw store path, such as
  `ExecStart=${pkgs.foo}/bin/foo` or a compositor key binding
  `exec ${pkgs.foo}/bin/foo`. flatnix warns about the ones it can see.
- Packages set through other options, such as `services.<x>.package`,
  unless you wrap them yourself. The same goes for store-path uses of a
  `programs.<x>.package` beyond the installed copy
  ([trade-off 5.5](security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)).
- Chromium-family browsers when Spawn is not available, for example next
  to `services.flatpak.enable`. Set `chromiumSandbox.browsers = "disabled"`
  to run them in flatnix without Chromium's own sandbox.

[What stays unsandboxed](security-tradeoffs/05-what-stays-unsandboxed.md#5-what-stays-unsandboxed)
in the security trade-offs says how to close each gap.

### Desktop components

flatnix recognises desktop components by capabilities, never by program
names. A package is a desktop component if any of these holds:

- Its programs carry the client code of privileged Wayland protocols of at
  least two kinds. The kinds are layer shell, session lock, window
  management, screen capture, output control and input injection.
- It ships a user unit bound to `graphical-session.target`.
- It ships a D-Bus service for a session-infrastructure name, such as
  `org.freedesktop.Notifications`.

A malicious package could declare these to escape the sandbox. So by
default (`desktopComponents = "sandboxed"`) a detected component is
sandboxed like any other app and may not work.

The report lists each component in the section
`CHECK: Sandboxed: desktop components`, with its evidence and the
`exclude` entry that exempts it. The build output and `flatnix doctor`
name it too. The units and D-Bus services must start the package's own
programs. The Wayland signal is read from the programs the package runs.
That can be another package's program named by one of its scripts, and the
evidence shows that chain.

To run a component you use and trust unsandboxed, list its package in
`exclude`. Many common bars, shells, launchers and notification daemons
are built-in excludes already.

`desktopComponents = "unsandboxed"` leaves every detected component
unwrapped, as before 0.3. Two interface names in a binary are easy to
forge, so any package can then escape the sandbox. The modules warn while
it is set. The report lists the components in
`CHECK: Unsandboxed: desktop components`.

The detection misses some components. They are sandboxed and do not work
until you exclude them:

- A component that uses only one privileged Wayland protocol and ships no
  session unit or session D-Bus service. An example is a launcher or
  on-screen display with only the layer shell.
- A component whose second protocol comes only from a toolkit library of
  another package. Such a library counts for one protocol kind only.
  gtk-layer-shell carries both the layer shell and the session lock, and
  ordinary GTK apps link it.
- A component whose protocols are loaded at run time, by `dlopen` or by
  Python programs through GObject introspection.

[architecture.md §5.1.1](architecture.md#511-desktop-components) has the
detection rules. See also
[trade-off 5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals).

### Launcher entries

Some packages hold nothing but a desktop entry, for example from
`makeDesktopItem` or Home Manager's `xdg.desktopEntries`. flatnix
classifies them by the program they start. It never trusts what a launcher
package declares about itself.

- **An app's own commands.** The entry gets an app's identity and
  permissions when each of its commands is also a command in that app's own
  entries. This covers the main `Exec` and every action. For example, an
  entry that starts `gnome-calculator` as its own entry does runs as
  `org.gnome.Calculator` from Flathub. The same entry for an excluded
  program such as a terminal is as unsandboxed as that program's own entry.
- **Entries your configuration wrote.** These are trusted like the
  configuration itself. They come from Home Manager's `xdg.desktopEntries`
  or a package you list in `security.flatnix.userLaunchers`. A Home
  Manager entry counts only if the installed entry says what you
  configured. A package of the same name with other commands is not yours.
  The entry gets the identity of the app it starts, whatever its
  arguments. It stays unsandboxed when it starts a program from `PATH` or
  a script or small helper of yours that has no app identity.
- **Entries for a desktop component** without desktop entries of its own,
  such as a shell or bar that its runtime starts. With
  `desktopComponents = "unsandboxed"` the entry stays unsandboxed like the
  component if your configuration wrote it or it starts the component's
  program without arguments. With the default it is sandboxed.
- **Every other entry** is sandboxed as an unknown app with the strict
  profile. That includes an entry with its own action, other arguments, an
  `env` prefix or a shell. It also includes field codes such as `%c` or
  `%i` that pass the entry's own name or icon.

The report lists the entries left alone under
`Unsandboxed: launcher entries`, with all their `Exec` lines. See
[trade-off 5.3](security-tradeoffs/05-what-stays-unsandboxed.md#53-launcher-entries-and-userlaunchers).

## App identity

### Which Flathub app a package is

Flatpak knows an app's ID because the remote that signed the app says so.
flatnix has only the package. It looks at four signals: the desktop and
metainfo IDs, the program names, the Nix package name and `meta.homepage`.
Each counts once.

With two signals flatnix adopts a Flathub match, and the app gets that
entry's permissions. The broad ones need three signals or an
`apps.<name>.appId` you set. Broad means `home`, `host`, `host-os`,
`host-root`, `host-etc`, the whole configuration and data directories and
`--device=all`. Without them the app runs with the rest of the entry, and
the report says which line confirms it.

All four signals come from the package, so a package written to pose as an
app can still pass. The check proves nothing about the program. It does
stop a fork, plugin or launcher that ships another app's desktop file from
getting that app's home access by accident. It also puts a false claim
into the Nix expression, where review sees it. See
[trade-off 4.11](security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it).

### Same app ID as an installed Flatpak

A Flathub-matched app and the installed Flatpak of the same app share
`~/.var/app/<appId>` and the per-app runtime directories. This is intended
because they have the same identity. Each launch, `flatnix-run
--show-permissions` and `flatnix info` then print one warning on stderr.
It names the installation and what the two share. The same happens when
your `appId` setting names an installed Flatpak's ID.

An app ID that only the package claims has no corroborated Flathub match
and no `appId` setting. It is refused while such a Flatpak is installed.
See
[trade-off 4.5](security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id).

### App IDs that only the package chose

An app may own `<appId>.*` on the session bus and so talk to it. flatnix
never takes such an ID in these places:

- in the `org.freedesktop`, `org.a11y`, `org.mpris`, `org.gtk` or
  `org.flatnix` namespaces
- above a Flathub ID
- at or below a desktop shell's or compositor's bus name, such as
  `org.gnome.Shell`, `org.kde.KWin`, `org.kde.plasmashell` and the rest of
  `lib/data/escape-bus-names.json`

The launch is refused while another program owns a bus name below the ID.
It is also refused if the session bus would start a host program for a
name below it. The launcher reads the bus's own service directories for
that (`session.conf` and what it includes). A name without a readable
service file is refused too. A session bus that does not answer these
questions stops the launch
([architecture.md §5.2](architecture.md#52-app-id-resolution-per-group)).

Not covered:

- a service outside that list that starts after the app
- two unmatched packages with the same `pname`, which get the same
  `org.flatnix.<pname>` ID and share its data and portal permissions

Give unmatched apps you rely on an explicit `apps.<name>.appId`. See
[trade-off 4.4](security-tradeoffs/04-identity-permissions-and-data.md#44-app-ids-that-only-the-package-chose).

## Not implemented

- dconf defaults, locks and `migrate-path` (`[X-DConf]`) without
  `dconf.enable = true`, which is off by default. GNOME Calculator's
  `migrate-path`, for example, is ignored without it
  ([trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path)).
- Theme extensions. Flatpak's `org.gtk.Gtk3theme.*` and Kvantum extensions
  have no equivalent. Host theming mounts the host's themes and Qt theme
  plugins instead ([Theming](desktop-integration.md#theming)).
- The Background and DynamicLauncher portals next to a system Flatpak,
  unless you turn the `flatpak` shim on there (`flatpakShim.enable = true`,
  [trade-off 3.5](security-tradeoffs/03-portals-and-process-creation.md#35-the-flatpak-shim)).
- The per-launch options of `flatpak run`, and `--devel`.
- Permission-change prompts on update. flatnix shows the changes on
  activation and with `flatnix-permissions-diff` instead
  ([trade-off 4.8](security-tradeoffs/04-identity-permissions-and-data.md#48-permission-changes-on-update-shown-not-prompted)).
- Parental controls.

Many lifecycle features work differently with Nix or do not apply. These
include remotes, install, update, rollback, signatures and deltas. The
audit below has the details.

## Known gaps

These gaps are not a choice. [Not implemented](#not-implemented) has the
missing features.

- Imperative installs (`nix profile install`, `nix-env -i`) cannot be seen
  at evaluation time. Their desktop entries, D-Bus services and programs
  come first and shadow the sandboxed ones. `flatnix check` lists them for
  your user
  ([trade-off 5.5](security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)).
- There are no seccomp filters for i386. Only the x86_64 and aarch64
  filters and their multiarch variants are pre-generated. Outside FHS mode
  an app gets the multiarch filter only from its Flathub entry, flatnix's
  own overrides (`lib/data/nix-overrides.json`) or your `permissions`.
  Without it, seccomp kills 32-bit programs (`Bad system call`). The report
  names the 32-bit programs it finds in a package without the grant. It
  does not see 32-bit code that a launcher downloads at run time
  ([trade-off 1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)).
- No test covers some paths, and they may differ from Flatpak:
  - PulseAudio itself (the tests use pipewire-pulse)
  - real GPUs
  - real printers and card readers (the tests use a spool queue and a
    virtual reader)
  - a desktop's own USB consent dialog (a stand-in answers it in the tests)
  - systemd scope naming
  - aarch64 hardware

  [`tests/vm/README.md`](../tests/vm/README.md) lists what the VM tests
  cover.

## Feature-by-feature audit

The tables below are for someone choosing between the Flathub build and
the nixpkgs build sandboxed with flatnix.

Versions compared:

- flatnix: the `development` branch. Line numbers in the Evidence column
  (such as `run/mod.rs:508`) were taken at commit `dbcd602` and may have
  moved since. The file and function names are current.
- Flatpak 1.18.6: the installed binary, used for `flatpak --help` and the
  probe runs in [`tests/probe/PARITY.md`](../tests/probe/PARITY.md).
  Source line numbers refer to a Flatpak 1.19.5-dev checkout
  (`meson.build:7`, commit `7f83d9e`) and may differ slightly in 1.18.6.
- xdg-desktop-portal and xdg-dbus-proxy: their upstream `main` branches.

The Flatpak side was read from source and from
<https://docs.flatpak.org>. It was run only where PARITY.md says so.
flatnix test claims cite the test files. The tests were not run again for
this page.

Related documents:

- [`docs/architecture.md`](architecture.md) §7 (parity table) and §6.11
  (hardening beyond Flatpak)
- [`tests/probe/PARITY.md`](../tests/probe/PARITY.md): measured
  differences for four apps
- [`docs/roadmap-v2.md`](roadmap-v2.md): design notes for open ideas
- [`TODO.md`](../TODO.md): every open gap below as a checklist

Status words for flatnix:

| Status | Meaning |
|---|---|
| HAVE | equivalent to Flatpak |
| PARTIAL | partly there. The detail says what is missing |
| MISSING | not there |
| BY DESIGN via Nix | Nix provides it in another form (mechanism named) |
| NOT APPLICABLE | the concept does not exist for flatnix |
| BETTER | stricter than Flatpak (the detail says how) |

Abbreviations in the Evidence column:

| Abbreviation | Meaning |
|---|---|
| `arch` | `docs/architecture.md` |
| `PARITY` | `tests/probe/PARITY.md` |
| `run/` | `launcher/src/run/` |
| `ctx/` | `launcher/src/context/` |
| `mkp/` | `lib/mkprofile/flatnix_mkprofile/` |
| `opts` | `modules/common-options.nix` |
| `FP:` | a path in the Flatpak source tree |
| `XDP:` | a path in the xdg-desktop-portal source tree |

### 1. Sandbox mechanisms

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| user, mount and pid namespaces | `--unshare-pid`, and `--unshare-user --disable-userns` with an unprivileged `bwrap`. `--assert-userns-disabled` only when joining a parent sandbox with `--parent-*`. With a setuid `bwrap` seccomp alone blocks nested user namespaces | HAVE | Same argv with a non-setuid `bwrap`. The modules refuse a setuid `bwrap` at evaluation. Direct `wrapPackage` use with one relies on seccomp alone, as Flatpak does. `apps.<name>.allowUserNamespaces` drops `--disable-userns` for one app (opt-in, [trade-off 1.1](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)). | `run/mod.rs:508,667-671`, `opts:355-372`, `modules/wrap.nix` `toolErrors`, `FP:common/flatpak-run.c:2388-2405` |
| ipc, network namespaces | unshared unless `shared=` | HAVE | Network isolation is tested in `vm-strict`. | `run/mod.rs:898-903`, PARITY |
| uts, cgroup, time namespaces | not unshared | HAVE (same) | | arch §7, PARITY |
| NoNewPrivs, capabilities | `bwrap` | HAVE | All five capability sets empty. | PARITY |
| seccomp filter | `setup_seccomp()` with devel, multiarch, bluetooth and canbus variants, socket allowlist, TIOCSTI/TIOCLINUX | HAVE | Ported generator. The filters are byte-identical to 1.18.6 for all 16 variants on x86_64 and aarch64, checked in CI. A missing filter is a hard error. `personality(PER_LINUX)` is called before exec. | `seccomp/README.md`, `seccomp/tests/compare-with-flatpak.sh`, check `seccomp-flatpak-parity`, `run/supervise.rs:199`, `FP:common/flatpak-run.c:1988` |
| seccomp on other architectures, 32-bit apps | filter for the app arch (default action allow), `PER_LINUX32` for 32-bit apps | HAVE (filters), PARTIAL (32-bit compatibility) | Filters are built for x86_64-linux and aarch64-linux. The x86_64 multiarch filter is the same as Flatpak's and also covers i386 syscalls. Without multiarch a foreign-arch syscall is killed, so this fails closed. 32-bit apps get no `PER_LINUX32` personality and need `features=multiarch`. CI compares the bytes on x86_64 and aarch64 but runs no apps on aarch64. | `seccomp/filters.nix:41-61`, [Platforms](compatibility.md#platforms-and-nixos-releases) |
| devel filter, `run --devel` | `--allow=devel`, `-d` | PARTIAL | `features=devel` selects the devel filter. There is no run-time `--devel`. Debug outputs and tools cannot enter the closure. | `mkp/context.py:34`, arch §6.5, `FP:app/flatpak-builtins-run.c:162` |
| process-group signals ([CVE-2026-97029](https://github.com/flatpak/flatpak/security/advisories/GHSA-f3p8-vr7v-gxf2)) | `setpgid` before `bwrap` | HAVE (same, plus a supervisor) | The same `setpgid(0, 0)` in the child and a supervising launcher. Tested in `vm-process`. | `run/supervise.rs:195`, `FP:common/flatpak-bwrap.c:518-523` |
| root filesystem layout | tmpfs root, runtime at `/usr`, app at `/app` | BY DESIGN via Nix | The store closure is bound at its own paths. There is no `/app` and no `/usr/lib`. Only `/bin/sh` and `/usr/bin/env` shims exist. | arch §6.3, PARITY |
| writable root | the root tmpfs stays writable | BETTER | `--remount-ro /` is the last mount. `$HOME` is a tmpfs when not exported. | `run/mod.rs:1240-1242`, `opts:738-747`, `vm-basic`, `vm-strict` |
| `/etc` | the runtime's `/etc` | BY DESIGN | A minimal synthesised set (passwd, group, fonts, CA, timezone and others). | arch §6.3 B |
| `/proc`, `/sys`, `/dev`, devices (dri, input, usb, kvm, shm, all) | `--proc`, `--dev`, specific dev-binds | HAVE | `dri` is VM-tested (`vm-gpu`), `usb` (`/dev/bus/usb`) in `vm-host-services`. | `run/base.rs` (`add_devices`), `FP:common/flatpak-run.c:412-540` |
| `per-app-dev-shm` | per-app `/dev/shm` | HAVE | Shared between instances of one app, removed by the next launch after the last one (`vm-host-services`). | `run/instance.rs:285` |
| conditional permissions (`-if`) | true, false, has-input-device, has-usb-device, has-wayland, has-usb-portal | HAVE | Same constants and the same always-true set. | `ctx/mod.rs:45-94`, `FP:common/flatpak-context.c:101-115` |
| D-Bus proxy (session, system, a11y) | xdg-dbus-proxy in a `bwrap` with `/.flatpak-info` | HAVE | Fails closed. The implicit own rule, the portal call and broadcast rules and the a11y rules are ported. flatnix is stricter for a name that a desktop shell serves on a shared connection. A grant of it reaches only that service's objects (security-tradeoffs.md 4.9). | arch §1 I1-I2, §6.7, `run/proxy.rs`, `vm-sandbox`, `vm-sockets` |
| Wayland security context | `wp_security_context_v1` | HAVE | In-process, engine `org.flatpak`. Can be made mandatory. Without it, a warning names the privileged globals of the raw socket (Flatpak prints none). | `run/wayland.rs`, `opts:749-763`, `vm-wayland` |
| X11 | filtered Xauthority | BETTER (Xwayland and Xorg tested) | Same cookie filtering. The [X11 policy](#x11-policy) withholds X11 from apps that declare Wayland. With Landlock (Linux 6.12 and later) network apps cannot reach the abstract X socket. Without it they can (`shared=network`), as under Flatpak. | `run/x11.rs`, `run/landlock.rs`, PARITY, `vm-x11-policy`, `vm-landlock`, `vm-xorg` |
| abstract sockets, signals | shared with the host's network namespace. The pid namespace limits signals | BETTER (Linux 6.12 and later) | [Landlock IPC scoping](#landlock-ipc-scoping). | `run/landlock.rs`, `vm-landlock`, `vm-landlock-unavailable` |
| PulseAudio, PipeWire | pulse socket, `xdg-run/pipewire-0` | HAVE | Tested with pipewire-pulse and native PipeWire. No test uses PulseAudio itself. | `run/sockets.rs:121`, `tests/vm/sockets.nix:205-293` |
| ssh-auth, pcsc, cups, gpg-agent | sockets | HAVE | pcsc and cups with real daemons (`vm-host-services`), ssh-auth and gpg-agent with real agents (`vm-landlock`). | `run/sockets.rs:187-260` |
| environment | host environment minus an unset list | BETTER | Allowlist. | arch §1 I7, §6.6, PARITY |
| `persist`, symlink-swap protection (CVE-2024-42472 class) | `--persist` | HAVE | `O_PATH` and `O_NOFOLLOW`. | `run/exports.rs:389`, `vm-sandbox` |
| filesystem tokens | host, host-root, home, xdg-*, host-os, host-etc, `:create`, `host:reset` | HAVE, stricter | Also refuses `/nix`, the store, the daemon socket and the runtime-directory guard. | `run/exports.rs:430-475`, arch §6.11 |
| `/.flatpak-info` | `--file`, read-only | HAVE | `--ro-bind-data`. Some keys (app-path, runtime-path, commits, extra-args, sandbox, devel) are omitted. | `run/mod.rs:868-870`, arch §6.2 |
| network monitor, p11-kit | session helper | HAVE / PARTIAL | Without it flatnix binds the monitor files itself and keeps a copy of `resolv.conf` up to date. p11-kit only with a running session helper. | `run/mod.rs:755-772` |
| dconf `[X-DConf]` | dconf binds | HAVE, opt-in | `dconf.enable` (off by default). A `paths` key's user value is copied only below the checked `migrate-path`. Values not in normal form are skipped. | `dconf.rs`, `vm-dconf`, [trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path) |
| parental controls (malcontent) | checked at `flatpak run` | MISSING | | `FP:common/flatpak-run.c:3051,3340` |

### 2. Permissions and policy

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| permission source | the app's signed `metadata` | BY DESIGN via Nix | A vendored Flathub snapshot (about 4,200 apps), then curated nixpkgs fixes, then a strict default. The permissions were written for Flathub's build. | `db/`, `lib/data/nix-overrides.json`, arch §5.3 |
| finish-arg parser | the `flatpak-context.c` option table | HAVE (two refused by design) | Every context option, including the `-if` forms, `--usb-list` and the ignored `--no-desktop`. `--env-fd` is refused because an fd has no meaning in a Nix option. Use `--env`. `--usb-list-file` is refused too. Use `--usb-list=${builtins.readFile ./file}`. An invalid `--usb-list` item is an error, where Flatpak skips it. | `ctx/finish_args.rs`, `mkp/context.py`, `opts:44-90`, `FP:common/flatpak-context.c:2696-2713`, `FP:common/flatpak-usb.c:302-360` |
| per-app overrides at build time | not applicable | BETTER (declarative) | `security.flatnix.apps.<name>` is checked at evaluation and build. | `opts:409-500`, [Per-app overrides](configuration.md#per-app-overrides) |
| global (all-app) permissions | `overrides/global` | PARTIAL | No Nix option. The planned `security.flatnix.overrides` is not implemented. | [roadmap-v2.md](roadmap-v2.md#permission-overrides) |
| Flatpak override files, Flatseal | grants and restrictions, merged at every run | BETTER | Read for every flatnix app ID. Only restrictions apply. A malformed file aborts the launch, as in Flatpak. So does an unreadable one, which Flatpak treats as absent. | `run/mod.rs` `apply_overrides`, `apply_flatpak_overrides`, `launcher/tests/run_info_cli.rs`, `tests/vm/strict.nix:135-145`, arch §6.11 |
| flatnix runtime overrides | not applicable | PARTIAL (default off) | `runtimeOverrides` grants and restricts from `/etc/flatnix/overrides` and `~/.local/share/flatnix/overrides`. The file and directory checks fail closed. The directory is masked in every flatnix sandbox, also below `/run/host/root` and below `extraBinds` and cli `binds` of a parent. Its writable parent directories are pinned so that they cannot be renamed. A symbolic link on the path inside a writable directory can still be replaced. There is no writer CLI. | `launcher/src/overrides.rs`, `opts:790-803`, [trade-off 4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental) |
| `flatpak override --show/--reset` | yes | MISSING | | `launcher/src/shim.rs:34-38` |
| per-launch options (`--filesystem`, `--socket`, `--env`, `--sandbox` and others) | `flatpak run` | MISSING (mostly by design) | Permissions are declarative. The `flatpak` shim refuses these options (exit 125). | `launcher/src/bin/flatnix-run.rs:12-23`, `shim.rs` `parse_run_options` |
| portal permission store | XDP keyed by the app ID from `/.flatpak-info` | HAVE (host portal) | The `Documents.Lookup` and `Add` checks prove the identity. No test covers the camera, location and screencast portals. | `XDP:shared/xdp-app-info-flatpak.c:664-701`, `tests/vm/helpers.py:1027-1035` |
| host-escape grants from Flathub | applied | BETTER (named grants only) | Stripped and reported as `CHECK` (arch §5.3): `org.freedesktop.Flatpak`, `systemd1`, raw buses, container and VM sockets, and desktop-shell and compositor services (gnome-shell, Mutter remote desktop, KWin, Plasma shell, Cinnamon, Muffin remote desktop, KLauncher, KRunner). Also writable locations whose contents host programs run or load: autostart, units, D-Bus activation files, shell, extension and Flatpak directories, `~/.ssh`, `~/.gnupg`, `~/.gitconfig`, the configuration of editors, terminals and file managers that flatnix leaves unsandboxed, other apps' data directories in `~/.var/app` and the command-line sandboxes' homes in `~/.var/cli`. A stripped wildcard keeps the tray names below it. `org.kde.*` keeps `org.kde.StatusNotifierWatcher` and `org.kde.StatusNotifierItem-2-1` to `-2-4` ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)). The denylist covers known mechanisms and is not complete. Read-write `home` and `host` and the whole `xdg-config` (`~/.config`) or `xdg-data` (`~/.local/share`) allow the same escape by writing autostart entries, user units or shell rc files. They are kept and only reported as broad grants. In the vendored database, about 600 apps have `home` read-write and about 375 have `host`. | `mkp/context.py:953-1052`, [What a package can claim](#what-a-package-can-claim) |
| unknown apps | not applicable (they run unsandboxed on the host) | BETTER | `defaultPolicy = "strict"`. | `opts:634-648`, `vm-strict` |
| app identity | bound to a GPG-signed remote | PARTIAL (compensating control) | A Flathub match needs two of the package's signals (IDs, program names, package name, homepage). Its broad grants need three or your `appId`. All four are the package's own claims. A package-only ID is never in a reserved bus-name namespace (`org.freedesktop` and others) or above a Flathub ID. It is refused at launch while a Flatpak with that ID is installed or another program owns a bus name below it. The same goes when the bus would start a host program for such a name (arch §5.2). | `run/mod.rs:459-473`, `vm-strict` ("an app ID of an installed Flatpak is refused"), `FP:common/flatpak-dir.c:4667-4690` |
| effective-permission view | `flatpak info --show-permissions`, `--file-access` | HAVE | `flatnix-run --show-permissions` and `--file-access <path>` (by app ID or `--profile`) use Flatpak's output format and apply runtime and Flatpak overrides with the launch's own code. `flatnix info <appId>` and the shim's `flatpak info` show the same. At build time there is `flatnixReport`. | `run/info.rs`, `inspect.rs`, `launcher/tests/run_info_cli.rs`, `shim_cli.rs`, arch §6.16 |
| document portal file-access check | XDP asks `flatpak info --file-access` | PARTIAL | It asks the installed Flatpak of the same ID. Without one, the shim answers from the profile. It never grants more than the profile mounts. | [The document portal asks the installed Flatpak](#the-document-portal-asks-the-installed-flatpak) |
| USB (`--usb`, `--nousb`, USB portal) | `[USB Devices]`, `check_usb_portal` | HAVE | Parsed and written to `.flatpak-info`. The portal enumerates by these lists. In `vm-host-services`, `AcquireDevices` hands a granted app a read-only fd on an emulated device once a stand-in backend approves the consent step. It hands out nothing when the step is refused or the device is outside the lists. No test uses a desktop's own consent dialog. | `ctx/mod.rs:1153-1159`, `run/portal.rs:43-55` |

### 3. Desktop integration and runtime UX

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| desktop-file export (Exec rewrite, `@@` file forwarding, `X-Flatpak`) | `export_desktop_file()` | HAVE | Original file names are kept. A hidden `<appId>.desktop` alias is added for the portal. | `mkp/wrap.py:1678-1684,1715-1806`, `vm-basic` |
| desktop-entry key allowlist | `allowed_desktop_entry_keys`, `Type` Application or Service | HAVE (slightly stricter) | Flatpak's key lists for `[Desktop Entry]`, `[Desktop Action *]` and D-Bus services. Other types and groups are removed. The D-Bus file name must be `<Name>.service`. flatnix is stricter in three ways. It allows localised variants only for display keys, removes files GKeyFile would refuse and turns autostart conditions into `Hidden=true`. Flatpak's allowlist is new in 1.18.4 and is its fix for [CVE-2026-97027](https://github.com/flatpak/flatpak/security/advisories/GHSA-v64f-hrwr-j4vh). | arch §5.4.1, `mkp/exports.py`, check `export-sanitisation`, `FP:common/flatpak-dir.c:313-483,8684-8985` |
| export name filter (app-ID prefix) | yes | PARTIAL | Desktop IDs are kept so that favourites keep working. Icons, MIME packages and metainfo are mirrored without a name filter. Every shipped Exec still runs sandboxed. | arch §5.4, `wrap.py:140-151` |
| MIME package sanitisation | `rewrite_mime_xml` drops `<magic>` and forces glob weight 5 | HAVE (slightly stricter) | Also drops `<root-XML>`, `<treemagic>`, `<magic-deleteall/>`, `<glob-deleteall/>`, foreign elements and DTDs. The generated database is not exported. | arch §5.4.1, `mkp/exports.py`, `FP:common/flatpak-dir.c:8560-8615` |
| search providers, KRunner plugins | `DefaultDisabled=true` forced for GNOME Shell search providers. KRunner D-Bus plugins filtered by name prefix and a key allowlist | HAVE (slightly stricter) | Search providers must also name one of the app's desktop IDs and a bus name it may own. KRunner plugins may also be named after an owned name. They lose `Exec` and must point at a bus name the app may own. | arch §5.4.1, `mkp/exports.py`, `FP:common/flatpak-dir.c:8500-8550,9098-9104`, `FP:common/flatpak-context.c:4380-4387` |
| other launch points (KDE service menus, file-manager actions, contractor files, kglobalaccel components) | not exported | PARTIAL | Exported key-filtered. Only actions that start the app stay, rewritten through the launcher. | arch §5.4.1, [trade-off 9](security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs) |
| D-Bus session services | `<appId>`, `<appId>.*` | HAVE (slightly wider) | Also names the context may own. Exec goes through the launcher. | `wrap.py:1627-1656`, `vm-sandbox` |
| systemd user units, package autostart | not exported | NOT APPLICABLE (made safe) | Units and autostart entries are rewritten through the launcher. `.wants` links are dropped. | arch §5.4, `vm-basic` |
| shell, plugin and extension code | not exported | HAVE | Swept and listed. | arch §5.4, `vm-basic` |
| exported directories | a fixed set (`flatpak_export_dir`) | HAVE | In `etc/` and `share/` an allowlist: Flatpak's set, the launch points flatnix rewrites, systemd user units, `share/pixmaps` and `share/man`. Everything else is left out, such as thumbnailers, toolkit settings, default-handler lists, portal preferences, GSettings schemas, translations and help. | arch §5.4, [trade-off 6.8](security-tradeoffs/06-host-exposure.md#68-what-a-sandboxed-app-exports-to-the-host-an-allowlist), check `export-allowlist` |
| `flatpak run <appId>`, `--command` | yes | HAVE | Wrapped `bin/*` scripts and the `flatpak` shim. In the shim, `--command` must be in the app's closure and `--file-forwarding` is refused. The app ID must be the launching portal entry's (arch §6.15). Next to a system Flatpak only with `flatpakShim.enable = true`. | `shim.rs`, arch §6.15, `vm-background` |
| run options `--cwd`, `--die-with-parent`, `--parent-*`, `--instance-id-fd`, `--app-path`, `--usr-path`, fd binds | yes | MISSING | The environment allowlist acts like a permanent `--clear-env`. Spawn requests have their own `usr-fd`, `app-fd` and instance ID fd ([spawn.md](spawn.md)). | `flatnix-run.rs:38-95`, `FP:app/flatpak-builtins-run.c:160-186` |
| bus toggles (`--no-a11y-bus`, `--no-documents-portal`, `--log-*-bus`) | per run | PARTIAL | Global options `a11yBus` and `documentPortal`, and `FLATNIX_LOG_DBUS`. | `opts:774-788` |
| `flatpak ps` | instance directories | HAVE | With a real `flatpak` (`vm-sandbox`, `vm-background-flatpak`), and natively in the shim without one (`vm-background`). | `inspect.rs` `ps`, `tests/vm/helpers.py` |
| `flatpak kill` | yes | HAVE | The real `flatpak`, or the shim's own, which checks the sandbox's `/.flatpak-info` first (`vm-background`, `vm-background-flatpak`). | `shim.rs` `kill` |
| `flatpak enter` | yes | PARTIAL (no test) | `/run/.userns`, which it needs, is bound. The shim has no `enter`, so it takes a real `flatpak`. | `run/mod.rs:688`, `shim.rs` |
| `flatpak info`, `list` | yes | PARTIAL | `flatnix info` and `flatnix list`. The shim answers `flatpak info` for flatnix apps, and `flatpak list` when there is no real flatpak. There is no deploy, so no commit, size or metadata. | `inspect.rs`, `shim_cli.rs`, vm-background |
| Background portal (autostart) | writes `Exec=flatpak run ...` | HAVE | Through the `flatpak` shim. Next to a system Flatpak only with `flatpakShim.enable = true`. | arch §6.15, `vm-background` |
| background monitor | instance list | HAVE | `BackgroundApps`, `SetStatus`, kill without permission. | `vm-background` |
| DynamicLauncher portal | `Exec=flatpak run` | HAVE (opt-in) | Through the shim, without `TryExec`. The proxy refuses it unless `apps.<name>.dynamicLauncher = true`. Every other portal stays reachable. | arch §6.7, §6.15, `vm-background` |
| Spawn portal (`org.freedesktop.portal.Flatpak`) | `flatpak-portal` | HAVE (per app) | flatnix's own flatpak-portal (`flatnix-flatpak-portal.service`) runs `flatnix-spawn`. It supports sub-sandboxes and, only for `spawn = "all"`, relaunches with `usr-fd` and `app-fd`. Access is per app and `none` by default. With `none` the D-Bus proxy refuses `Spawn` and `SpawnSignal` ([trade-off 3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)). A check asserts the portal version that has the CVE-2026-133845 fix. Next to a system Flatpak only with `spawn.interceptFlatpakPortal = true`. | [spawn.md](spawn.md), `launcher/src/spawn/`, `vm-spawn`, `vm-spawn-intercept`, `eval-spawn-portal-version`, `FP:portal/flatpak-portal.c:650` |
| `flatpak-spawn --host` | session helper HostCommand | PARTIAL | `flatpak-spawn` is on the sandbox `PATH` (from `flatpak-xdg-utils`). The talk-name is never taken from Flathub. Only the blocked-by-default case is tested. | `lib/wrapPackage.nix:44,236`, `mkp/context.py:963-964`, `helpers.py:649-653,1013` |
| Chromium and Electron inner sandbox (zypak) | zypak via Spawn | HAVE (needs Spawn) | `chromiumSandbox = "zypak"` is the default where Spawn is available. Without Spawn, browsers stay unwrapped and Electron apps run with the inner sandbox disabled (`ELECTRON_DISABLE_SANDBOX=1`). Browsers set to `disabled` get `--no-sandbox`. The report marks this as `CHECK` ([trade-off 3.4](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)). | [Chromium and Electron apps](apps.md#chromium-and-electron-apps), spawn.md §6, `vm-zypak`, `vm-zypak-off`, `vm-electron-inner-sandbox` |
| Steam and pressure-vessel | Spawn sub-sandboxes | HAVE (offline bootstrap tested) | Steam runs sandboxed in FHS mode with Spawn relaunches. It needs `apps.steam.spawn = "all"` and `apps.steam.x11 = "flatpak"`. No test covers the client update, login, games and Proton. | [Steam](apps.md#steam), `vm-steam-fhs` |
| other buildFHSEnv apps and game launchers | none (Flathub builds are ordinary apps) | PARTIAL | FHS mode builds the package's FHS root inside the flatnix sandbox. Lutris, Heroic, Bottles and other FHS launchers stay in the built-in excludes, unsandboxed, until each has a profile check and a VM test. `steam-run` stays excluded because it runs arbitrary host programs. `extraPackagesToWrap` sandboxes one. | arch §5.10, §6.14, `lib/data/excludes.json`, `vm-fhs-env`, `vm-fhs-libs` |
| desktop components, terminals, IDEs | not applicable | PARTIAL | Desktop components are detected from package signals, never program names. They are reported, and sandboxed unless you exclude them ([Desktop components](#desktop-components)). Terminals, editors and IDEs are built-in excludes by package name and run unsandboxed. | arch §5.1, §5.1.1, `lib/data/excludes.json`, `eval-desktop-components` |
| portals in general | identity by `/.flatpak-info` | HAVE (identity proven) | Only Documents and file forwarding are exercised end to end. | `vm-sandbox` |
| PipeWire portals (ScreenCast, Camera) | PipeWire tags clients | PARTIAL | The client is tagged `access=flatpak` (`vm-sockets`). No portal call is tested. | `vm-sockets` |
| MPRIS, tray, notifications | bus policy | HAVE (rules only, no end-to-end test) | | `run/proxy.rs:96-98`, PARITY |
| window mapping, startup notification | `X-Flatpak`, security context, activation token | HAVE | | `vm-wayland`, `vm-electron` |
| themes | GTK theme extensions | PARTIAL | Host theming (`hostTheming`, on by default) mounts the host's GTK themes, `~/.themes`, `~/.icons`, toolkit configuration and the selected Qt theme plugins, read-only. There are no theme extensions. | arch §6.13, [Theming](desktop-integration.md#theming), `vm-theming`, `vm-theming-qt` |
| fonts, locales, GPU drivers | runtime and extensions | HAVE / BY DESIGN via Nix | Host fonts with a generated fonts.conf (system fonts at `/run/host/fonts` as in Flatpak, plus the fonts of your Nix profiles), `LOCALE_ARCHIVE` and its versioned names, `/run/opengl-driver`. Only Mesa software rendering is tested. | `run/mod.rs:576,1671-1715`, `vm-gpu` |
| 32-bit (multiarch) | feature, GL32 | PARTIAL | FHS mode runs 32-bit programs with the `multiarch` filter (`vm-fhs-env`). The 32-bit driver closure is only evaluated. | [`tests/vm/README.md`](../tests/vm/README.md) |

### 4. Distribution and lifecycle

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| remotes | OSTree remotes | BY DESIGN via Nix | Substituters, flake inputs. flatnix contacts Flathub only when the database is refreshed. | `db/README.md` |
| install, uninstall | `flatpak install` | BY DESIGN via Nix, partial coverage | Only `environment.systemPackages`, `users.users.*.packages` and `home.packages`. Store-path uses of a package outside these lists need `wrapPackage` (evaluation warnings name the ones flatnix sees). Imperative `nix profile`, `nix run`, `nix shell` and `nix-env` are not wrapped. `flatnix check` lists the copies that shadow a sandboxed app. | `modules/wrap.nix` `apply`, [trade-off 5.5](security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix) |
| `uninstall --delete-data` | removes `~/.var/app/<appId>` | MISSING | Remove the directory by hand. Flatpak's own command takes the data of flatnix apps for leftovers and [deletes it](migrating.md#flatpak-can-delete-the-data). | |
| `--unused`, `pin`, `mask` | yes | BY DESIGN via Nix | Garbage collection, GC roots, pinning a nixpkgs version. | |
| update one app | `flatpak update <ref>` | MISSING (Nix limitation) | Apps update with nixpkgs. | |
| permission diff on update | "New permissions ... Proceed?" | PARTIAL | Upstream, the weekly database pull request lists changed apps for review. On your system, activation lists the sandboxes a new generation widens or narrows. `flatnix-permissions-diff` compares any two generations. An optional evaluation-time baseline (`permissionChanges.baseline`) warns or fails on Flathub permission changes. There is no interactive prompt. | `launcher/src/permdiff.rs`, [updates.md §2](updates.md#2-permission-changes-between-generations), `FP:app/flatpak-cli-transaction.c:1264,1522` |
| rollback | `update --commit` per ref | BETTER (atomic) | NixOS and Home Manager generations roll back apps, wrappers and the database together. | |
| payload signatures | GPG on commits and summary | BY DESIGN via Nix | narinfo signatures, `trusted-public-keys`. | [Binary cache](configuration.md#binary-cache) |
| integrity of the Flathub database | not applicable | PARTIAL | `summary.idx` is verified against its signature and Flathub's pinned key (`db/flathub.gpg`), and subsummaries against their sha256 in it. AppStream objects are not checked against their checksum. A person reviews each refresh pull request. | `db/scrape.py` (`verify_signature`, `load_subsummary`), [db/README.md](../db/README.md#what-is-verified-and-what-is-not), [trade-off 4.1](security-tradeoffs/04-identity-permissions-and-data.md#41-the-flathub-database-trust-model) |
| freshness | live | PARTIAL | A weekly reviewed snapshot. The report shows its generation date, and evaluation warns when it is more than `databaseMaxAgeDays` (90) days older than nixpkgs. | `modules/updates.nix` `databaseAge`, [updates.md §1](updates.md#1-database-age) |
| EOL, eol-rebase | warns, rebases, migrates `~/.var/app` data | EXACT (migration), DIFFERENT (notices, which ID) | A package that ships the old ID keeps it. A package that ships the new ID and declares the old one is a rename (`docs/updates.md` §3). The report shows EOL and rename notices. On a rename `~/.var/app/<old>` is moved and symlinked at launch. An installed Flatpak of the old ID is left alone. | `launcher/src/run/appdata.rs`, `FP:common/flatpak-run.c:3436-3512` |
| verified and FLOSS flags | shown by software centres | PARTIAL | Stored, unused. | `db/scrape.py:583` |
| extensions (GL, codecs, locale, Debug, themes) | runtime extensions | PARTIAL | Nix closures cover most. There are no theme or Debug extensions. | arch §7 |
| software centres, libflatpak | GNOME Software, Discover | MISSING | Flatseal and software centres cannot see flatnix apps. | [roadmap-v2.md](roadmap-v2.md#permission-overrides) |
| size reporting, static deltas, bundles | yes | MISSING / Nix-level | `nix path-info -S`, `nix copy`, `nix bundle`. | |
| parental controls at install | yes | MISSING | | `FP:common/flatpak-dir.c:9869` |

### 5. Tooling, testing and project

| Feature | Flatpak | flatnix | Detail | Evidence |
|---|---|---|---|---|
| build tooling | flatpak-builder, SDKs | BY DESIGN via Nix | flatnix wraps built packages. | `lib/wrapPackage.nix` |
| debug logging | `-v`, `--log-*-bus` | HAVE | `FLATNIX_DEBUG=1`, `FLATNIX_LOG_DBUS`. | [Debugging commands](troubleshooting.md#debugging-commands) |
| dry run of the `bwrap` argv | none (`-v` prints it while launching) | BETTER | `--print-bwrap-args[=json] [--with-proxy]`. | `flatnix-run.rs:14,73-75` |
| crash dumps | `flatpak-coredumpctl` | PARTIAL | systemd-coredump works. There is no helper with the closure and symbols. | |
| testing | 42 shell tests, C unit tests, ASAN | HAVE (different shape) | Cargo, Python and Nix checks, plus about 40 NixOS VM tests on x86_64. On aarch64 everything but the VM tests runs. The seccomp comparison runs in CI on x86_64 and aarch64. A VM test compares one app with a recorded Flatpak run. New recordings are made by hand. CI does not enforce freedom from import-from-derivation. | `.github/workflows/ci.yml`, `tests/vm/default.nix`, [`tests/vm/README.md`](../tests/vm/README.md) |
| differential testing | not applicable | BETTER (flatnix only) | `tests/probe` diffs flatnix against Flatpak 1.18.6. | PARITY |
| fuzzing, sanitizers, audits | ASAN/LSAN, many external reporters | PARTIAL | cargo-fuzz targets cover the key-file, profile, override, finish-args, D-Bus, Spawn-request, shim, X11, PulseAudio, Qt plugin and permissions-manifest parsers. They run weekly and briefly in every pull request that changes the launcher. The seccomp generator runs under sanitizers (`seccomp-sanitizers`). The GVariant decoder of the database scraper and mkprofile's ELF and metainfo readers are mutation-tested. There is no third-party review. | `launcher/fuzz/`, `.github/workflows/fuzz.yml`, `db/tests/test_units.py:135-160`, `lib/tests/test_mkprofile.py` (`PackageReaderProperties`) |
| security policy | supported-versions table, private list, CVE history | PARTIAL | [`SECURITY.md`](../SECURITY.md) with private reports. `main` and the newest release line get fixes. | `SECURITY.md` |
| documentation | about 51 man pages, docs.flatpak.org | PARTIAL | The README, the user guides and the design documents in [`docs/`](README.md). No man pages, no tutorial. | `docs/` |
| shell completion, i18n | yes | MISSING | | |
| governance | organisation, code of conduct, stable branch | PARTIAL (one maintainer) | | `CONTRIBUTING.md` |

### Security capabilities side by side

The verdicts compare mechanisms. "identical" does not cover the app ID,
the permissions written for Flathub's build or the programs left
unsandboxed. Those are in the last rows and in the [Summary](#summary).

| Mechanism | Flatpak 1.18.6 | flatnix | Verdict |
|---|---|---|---|
| namespaces (user, mnt, pid, ipc, net) | yes | yes, same argv | identical |
| nested user namespaces blocked | `--disable-userns` with an unprivileged `bwrap`, seccomp only with a setuid `bwrap` | `--disable-userns`. Setuid `bwrap` refused at module evaluation. Per-app opt-out with `allowUserNamespaces` | identical in supported setups |
| NoNewPrivs, no capabilities | yes | yes | identical |
| seccomp | generated per app arch | pre-generated per host arch, byte-identical on x86_64 and aarch64 | identical. Fails closed for foreign arches. 32-bit app compatibility is a separate gap |
| TIOCSTI/TIOCLINUX, socket families, personality | yes | yes | identical |
| process-group isolation | `setpgid` | same `setpgid`, plus a supervisor | identical (tested) |
| root filesystem | writable tmpfs | read-only, `$HOME` tmpfs | flatnix stricter |
| visible software | runtime and app | the app's store closure only. `/nix` and the daemon socket hidden even under `host` | flatnix stricter |
| environment | passthrough minus an unset list | allowlist | flatnix stricter |
| D-Bus filtering | xdg-dbus-proxy | xdg-dbus-proxy in its own `bwrap`, fails closed, Flatpak's rules with a few narrower ones | flatnix slightly stricter |
| Wayland | security context | security context (can be required) | identical |
| X11 | cookie filtering. Abstract socket reachable with network | same cookie filtering. X11 withheld from apps that declare Wayland. Abstract socket out of reach with Landlock | flatnix stricter (same weakness without Landlock) |
| abstract sockets, signals | shared with the host's network namespace | scoped to the sandbox with Landlock (Linux 6.12 and later) | flatnix stricter |
| runtime-directory isolation | other sandboxes' instance data visible under `host` | guard directories masked and refused | flatnix stricter |
| symlink-swap protection (persist, exports) | yes | yes | identical |
| portal identity | `/.flatpak-info` | `/.flatpak-info` (ro-bind-data) | identical |
| permission metadata | signed with the app | vendored Flathub snapshot for a different build, strict default | weaker binding, stricter defaults |
| host-escape grants in metadata | honoured | named grants stripped and reported as `CHECK`. Read-write `home`, `host` and whole `xdg-config` or `xdg-data` kept and reported | flatnix stricter for named grants only |
| override files | grant and restrict | Flatpak's files restrict only. Runtime overrides are hardened and opt-in. A malformed or unreadable file aborts the launch | flatnix stricter |
| app identity | bound to a GPG-signed remote | heuristic, with a same-ID refusal | Flatpak stronger |
| exported desktop and service files | key allowlist, name prefix, MIME rewrite, `DefaultDisabled` search providers | Flatpak's key allowlists, MIME rewrite and search-provider rules. No name-prefix filter for icons, MIME and metainfo. Other launch points exported key-filtered, with only the actions that start the app. Units, scripts and plugins neutralised | Flatpak stronger on name filtering, otherwise at parity or stricter |
| sub-sandboxes (Spawn, zypak) | every app | per-app access (default `none`). Off next to a system Flatpak unless intercepted | identical where Spawn is available, flatnix stricter per app |
| game launchers, FHS environments | Flathub builds are ordinary sandboxed apps. Steam games use Spawn sub-sandboxes | Steam sandboxed in FHS mode with Spawn relaunches. Other FHS game launchers excluded and unsandboxed | Flatpak stronger for launchers other than Steam |
| what is sandboxed | everything installed as a Flatpak | declared packages only, minus system components, the built-in excludes and the desktop components you exclude. Imperative Nix installs and store-path launches bypass it | Flatpak stronger |
| parental controls | yes | no | Flatpak stronger |
| update visibility | permission prompt | reviewed database pull request upstream. Changes listed on activation and by `flatnix-permissions-diff`, no prompt | Flatpak stronger for users |
| maturity and review | long history, external reports, CVE process | 0.5, first release December 2026, no outside review | Flatpak stronger |
