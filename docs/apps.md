# App guides

Most apps need no configuration. They get the permissions of their Flathub
build. This page covers the kinds of apps that need a decision from you.

- [Firefox-based browsers](#firefox-based-browsers)
- [Chromium and Electron apps](#chromium-and-electron-apps)
- [Steam](#steam)
- [`buildFHSEnv` packages](#buildfhsenv-packages)
- [32-bit programs outside FHS mode](#32-bit-programs-outside-fhs-mode)
- [Apps that need X11](#apps-that-need-x11)
- [Apps already sandboxed by another tool](#apps-already-sandboxed-by-another-tool)
- [When the nixpkgs package itself fails](#when-the-nixpkgs-package-itself-fails)

## Firefox-based browsers

Firefox, LibreWolf, Thunderbird and other Gecko-based apps build a sandbox
of their own for web content. By default only part of it works inside
flatnix, as on Flathub. `security.flatnix.apps.<name>.allowUserNamespaces`
brings back the rest. In return the app gets more kernel attack surface and
a weaker app identity towards some host services.

- **Off (the default).** Gecko keeps its seccomp-bpf filter and its file
  broker. Its content processes share the browser's namespaces and root
  directory, so only the broker's policy stands between them and the files
  the browser sees. This is the Flathub setup.

- **On.** Every content process also gets its own user, network and IPC
  namespace and a `chroot` into an empty directory. It is the same on a desktop
  without any sandbox. The app can then create user namespaces, which reaches
  more kernel code. It can also `chroot`. A compromised browser can use that to
  hide or forge its `/.flatpak-info` towards services that read the file to
  identify their clients.

If you turn it on, make sure your Wayland compositor supports the security
context ([Recommended configuration](#recommended-configuration)). If it
does not, the launcher warns at every start of the app. flatnix takes the
direct PipeWire socket away by itself
([The PipeWire socket is withheld](#the-pipewire-socket-is-withheld)).

### Should you turn it on?

flatnix never turns the option on by itself. You decide whether an app
builds its own sandbox.

Every flatnix host allows unprivileged user namespaces, because bubblewrap
needs them. The NixOS module refuses to build with
`security.allowUserNamespaces = false` or with `user.max_user_namespaces`
or `kernel.unprivileged_userns_clone` set to 0. Standalone Home Manager
can't check this, but without them no sandbox starts there either.

So any unsandboxed process of your user can already reach this kernel
surface, including an unsandboxed browser. The option gives it back to one
sandboxed app, so that the app's own sandbox can isolate its content
processes again. You choose between that inner isolation and less kernel
surface for the whole app.

| Your situation | Recommendation |
|---|---|
| A Gecko browser (Firefox, LibreWolf, Floorp, Zen, Mullvad Browser and others) or Thunderbird, with a Wayland compositor that supports the security context. You want its content processes isolated again. | Turn it on, with the [recommended configuration](#recommended-configuration). Web content gets back the layers it has without flatnix. The kernel surface is also the one the browser has without flatnix. |
| You treat the flatnix sandbox as your kernel-surface boundary (a hardened kernel, a shared or multi-user machine) | Leave it off. Gecko's filter and broker still work, as on Flathub. |
| Your compositor does not support the security context, and you rely on its per-app restrictions | Leave it off, or accept that a compromised browser can claim another identity there. |
| The app has a direct PipeWire grant (`xdg-run/pipewire-0`) | flatnix withholds it from an app with this option. Turn the option on only if the app works through the portals or the PulseAudio socket. If you grant the socket back, a compromised app can get unrestricted PipeWire access. |
| The app has `host` or `host-root` | Leave it off, or remove the grant. They carry the runtime directory along and are not withheld. |
| A Chromium-family browser or an Electron app | No. zypak already keeps Chromium's sandbox, and the option is a build error with `chromiumSandbox = "zypak"`. With `chromiumSandbox = "disabled"` Chromium does not create namespaces anyway. |
| An app that relaunches itself through Spawn (Steam) | No. Its `SHARE_PIDS` requests would be refused. |
| Any app that does not build its own sandbox from user namespaces | No. It would get only the cost. |

### Recommended configuration

```nix
security.flatnix.apps.firefox = {
  allowUserNamespaces = true;
  # only for an app that needs neither sound nor the microphone:
  # permissions = [ "--nosocket=pulseaudio" ];
};
```

The same works for `librewolf`, `thunderbird` and other Gecko-based apps.
You need no `--nofilesystem` line for PipeWire, because flatnix withholds
the socket by itself (below). Leave
`security.flatnix.wayland.securityContext` at `"auto"`, or set it to
`"require"` (see the end of this section).

#### The PipeWire socket is withheld

With the option, flatnix keeps every PipeWire socket in the runtime
directory out of the sandbox (`xdg-run/pipewire-*` or
`/run/user/<uid>/pipewire-*`), in any mode. It does so when the Flathub
profile, flatnix's own nix-overrides or another generated layer grants them.
Read-only grants of `pipewire-0` count, because a read-only bind does not
stop a process from connecting to a socket. `pipewire-0-manager` counts too.
PipeWire's configuration documents it as `unrestricted`.

The profile gets the layer `nix-userns:pipewire` with a `--nofilesystem` for
each socket, and lists them in `match.dropped`. The layer comes after the
Flathub, nix-overrides, FHS and Chromium/Electron layers and before yours.
The report says:

```text
NOTE: direct PipeWire socket withheld because of allowUserNamespaces (xdg-run/pipewire-0). Grant it again in apps.<name>.permissions
```

Flathub's Firefox and LibreWolf do not grant the socket today. Some other
Gecko browsers on Flathub do. If an app really needs a direct connection,
grant it back with `permissions = [ "--filesystem=xdg-run/pipewire-0" ]`.
Your layer comes last and wins. The `NOTE` goes away and the identity
`CHECK` lists the socket again, with the cost described in
[Cost 2](#cost-2-app-identity-towards-services-that-read-flatpak-info).
If the lower layers don't grant the socket, the layer is not added and the
profile stays the same.

The layer does not cut the socket out of `host` or `host-root`, which carry
the host's `/run` along under `/run/host/root`. If the app has one of those,
remove it. The report's `CHECK` lists them. flatnix refuses grants of
`/run`, `/run/user` or the runtime directory itself, because they contain
its instance state.

CLI sandboxes ([cli-sandbox.md](cli-sandbox.md)) have their own
`allowUserNamespaces`. Their profiles start empty, so a PipeWire grant there
is always your own and is not withheld.

Camera and screen sharing do not need that socket:

- Screen sharing on Wayland goes through the ScreenCast portal. The portal
  opens a PipeWire connection itself and labels it with the app ID it got
  over D-Bus. It hides every node except the streams you picked in the
  portal dialog. It then gives the app that connection as a file descriptor
  (`OpenPipeWireRemote`, used with `pw_context_connect_fd`).
- The camera goes through the Camera portal in the same way, when Firefox's
  PipeWire camera support (`media.webrtc.camera.allow-pipewire`) is on. The
  portal checks the camera permission in the permission store under the app
  ID it got over D-Bus. Otherwise Firefox opens `/dev/video*` directly
  (V4L2), which Flathub's profile allows with `devices=all`.

This follows from the design and source of xdg-desktop-portal 1.22. No test
covers screen sharing or the camera end to end.

Keep the PulseAudio socket (`sockets=pulseaudio`, from the Flathub profile).
The browser plays sound through it, not through `pipewire-0`. The option
changes nothing measurable on this socket (see
[Cost 2](#cost-2-app-identity-towards-services-that-read-flatpak-info)). Any
client of it can play, record and ask for full access, with or without the
option, as under Flatpak. If the app needs neither sound nor the microphone,
add `"--nosocket=pulseaudio"`. The profile's `devices=all` still gives it
the sound cards' nodes (`/dev/snd`). To take the microphone away, remove
that grant as well
([trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).

**Wayland.** With the security context, the compositor gets the app ID from
the launcher, not from `/.flatpak-info`. Sway, Hyprland, KWin, niri, labwc,
river, COSMIC and phoc support the context. Mutter (GNOME), Weston, Wayfire,
Cage and gamescope do not. `security.flatnix.wayland.securityContext` has
two useful values:

- `"auto"`, the default, uses the context where the compositor offers
  `wp_security_context_v1`. Otherwise it binds the raw socket.
- With `"require"`, apps refuse to start without the security context. This
  applies to every app. On a compositor without the protocol it stops every
  Wayland app. Set it only if every session you use supports the protocol.

When an app with `allowUserNamespaces` falls back to the raw socket under
`"auto"`, the launcher prints this to stderr or the journal:

```
flatnix-run[<app ID>]: warning: allowUserNamespaces: the compositor has no Wayland security context. A compromised app can hide or forge its app ID towards compositors that identify clients by /.flatpak-info. Set wayland.securityContext = "require" to refuse
```

The app still starts. Many compositors without the protocol do not read
`/.flatpak-info` at all, so your compositor may not be affected. `"off"`
gives no such warning, because you already chose to use no security context.
Some compositors offer privileged globals on the raw socket, such as screen
capture, clipboard and input injection. There `"auto"` also prints a warning
that names them, for every app
([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).

### Gecko's content sandbox

Gecko's sandbox for content processes (web pages, extensions, media
decoding) has these layers:

| Layer | What it does | Needs | Without flatnix | flatnix default (as Flathub) | flatnix with `allowUserNamespaces` |
|---|---|---|---|---|---|
| seccomp-bpf filter | limits the system calls a content process can make | nothing special | yes | yes | yes |
| file broker | content processes ask the browser process to open files, and it checks each request against a per-process policy | nothing special | yes | yes | yes |
| user namespace | a separate namespace for each content process, which the layers below need | unprivileged user namespaces | yes | no | yes |
| network namespace | no network interfaces and no abstract Unix sockets of the rest of the system | a user namespace | yes | no, it has the browser's (for Flathub's Firefox, `shared=network`, the host's) | yes |
| IPC namespace | no System V IPC objects shared with other processes | a user namespace | yes | no, it has the browser's (for Flathub's Firefox, `shared=ipc`, the host's) | yes, except the media decoder (see [Evidence](#evidence)) |
| `chroot` | the process's root directory is an empty directory, so paths resolve to nothing | a user namespace | yes | no, it has the browser's root directory. Only the broker's policy decides what it opens. | yes |

The browser process itself runs in flatnix's sandbox in both flatnix
columns. Without flatnix it sees your whole home directory and session.

In flatnix's default the namespace layers are missing, because the sandbox
can't create user namespaces. Flatpak's can't either. `bwrap` gets
`--disable-userns`, and the seccomp filter blocks `unshare`,
`clone(CLONE_NEWUSER)`, `mount`, `umount2`, `pivot_root` and `chroot`. Gecko
notices this and runs its content processes without these layers. The report
adds a `NOTE` to every Gecko app saying so
([Report lines for Gecko apps](#report-lines-for-gecko-apps)).

### What the option changes

Two things change in the sandbox:

1. `bwrap` still gets `--unshare-user`, but not `--disable-userns`.
2. The app's seccomp filter is replaced by its `nsnomount` variant, which
   only flatnix has. For Flathub's Firefox, which has `features=devel`, that
   is `devel-nsnomount.bpf`. It is Flatpak's filter without the rules for
   `unshare`, `chroot` and `clone(CLONE_NEWUSER)`. It adds rules that refuse
   io_uring and the interfaces that configure the packet filter (below).

`vm-userns` checks that the rest of the `bwrap` argument list is the same as
without the option.

What the filters allow:

| System call | Flatpak's filter (flatnix's default) | `nsnomount` (`apps.<name>.allowUserNamespaces`) | `userns` (the CLI sandbox's `allowUserNamespaces`) |
|---|---|---|---|
| `clone` with `CLONE_NEWUSER`, `unshare` | `EPERM` | allowed | allowed |
| `chroot` | `EPERM` | allowed | allowed |
| `mount`, `umount`, `umount2`, `pivot_root` | `EPERM` | `EPERM` | allowed |
| `setns` | `EPERM` | `EPERM` | `EPERM` |
| `clone3`, the new mount API (`open_tree`, `fsopen`, `mount_setattr` and others) | `ENOSYS` | `ENOSYS` | `ENOSYS` |
| `TIOCSTI`, `TIOCLINUX`, socket families such as `AF_PACKET`, `AF_ALG`, `AF_VSOCK` | blocked | blocked | blocked |
| `socket(AF_NETLINK, *, NETLINK_NETFILTER)` | allowed | `EAFNOSUPPORT` | `EAFNOSUPPORT` |
| `setsockopt` of the x_tables replace and add-counters options (iptables, ip6tables, arptables, ebtables) | allowed | `EPERM` | `EPERM` |
| other netlink protocols (`NETLINK_ROUTE` and others), other socket options | allowed | allowed | allowed |
| `io_uring_setup`, `io_uring_enter`, `io_uring_register` | allowed | `ENOSYS` | `ENOSYS` |

With `multiarch` every filter allows the `NETLINK_NETFILTER` and x_tables
rows. libseccomp can't express these rules for the `socketcall()` ABI of the
32-bit architecture (i386 or 32-bit Arm) and leaves them out. Flatpak's
socket family rules have the same problem. The io_uring row holds with
`multiarch` too.

seccomp does not see requests submitted through an io_uring ring, which can
open a socket and set socket options. The flatnix-only variants therefore
refuse io_uring itself. A kernel without io_uring also answers `ENOSYS`, and
programs fall back to ordinary system calls.

These are the calls Gecko's sandbox makes, traced in the VM:

- `clone` with `CLONE_NEWUSER|CLONE_NEWNET|CLONE_NEWIPC` for each content
  process, and `CLONE_NEWUSER|CLONE_NEWNET` for the media decoder
- a `clone` with `CLONE_NEWUSER` and an `unshare(CLONE_NEWPID)` in the
  browser process, to probe for support
- `chroot` in Gecko's chroot helper

Gecko calls no mount system call. `clone3` returns `ENOSYS`, and Gecko
falls back to `clone`. The CLI sandbox's `allowUserNamespaces` uses the
wider `userns` variant, because a nested bubblewrap needs the mount calls.
An app gets the narrower one ([`seccomp/README.md`](../seccomp/README.md)).

What stays as it is:

- The outer sandbox. The mounts flatnix sets up are locked in a nested
  namespace. They can't be unmounted to show what they cover, and a
  read-only bind can't be made writable. The filter blocks every mount
  system call there anyway. Every nested namespace inherits the seccomp
  filter, `NoNewPrivs` and the Landlock domain and can't leave them.
  Landlock's scoping of abstract sockets and signals applies there too.
- Privilege. A nested user namespace gives no privilege outside it. The
  capabilities a process holds there apply only to its own namespaces.
  Outside, it is still your user.

### Cost 1: more kernel attack surface

With the option the app can create user namespaces and, in them, network,
IPC, UTS, cgroup, pid and mount namespaces. Inside its own namespaces it
holds capabilities. It can then reach kernel code that is otherwise closed
to it, such as network configuration. Such code has been a frequent source
of local privilege escalation bugs.

Some of it stays blocked:

- The mount system calls, so the mount code (tmpfs, overlayfs, `proc`,
  `pivot_root`) is not part of this surface.
- Packet filter configuration, directly and through io_uring. That is
  nf_tables through `NETLINK_NETFILTER`, and the x_tables replace and
  add-counters socket options. Gecko's sandbox uses neither. `vm-userns`
  checks that the content processes still get their own network namespaces.

Routes, addresses, links and traffic control through `NETLINK_ROUTE` stay
reachable, as do xfrm and the IPVS socket options.

The browser has this surface on a desktop without any sandbox too, plus the
calls that the filter blocks here. The host needs unprivileged user namespaces
for flatnix itself, so every unsandboxed process of your user can reach it
already. flatnix's default closes it for the app, like Flatpak's. The option
opens it for the whole app, including the browser process. A compromised
content process first has to get past Gecko's own filter.

### Cost 2: app identity towards services that read `/.flatpak-info`

Some host services decide what a sandboxed client may do by its app ID.
Some of them read it from `/.flatpak-info` under the client's root
directory. That is `/proc/<pid>/root/.flatpak-info` of the process that
connected to their socket. A process that has called `chroot` chooses its
own root directory:

- If there is no `.flatpak-info` there, the service may take the process
  for a host app, which is not sandboxed.
- If the process put its own `.flatpak-info` there first, the service
  reads that file and believes the app ID in it.

This needs no mount. The sandbox's own `$XDG_RUNTIME_DIR` is writable and also
holds sockets, such as `pipewire-0` when it is granted. `unshare` and `chroot`
into it are enough. A socket outside the new root stays reachable as well.
`chroot` does not change the working directory or open directory file
descriptors. A process can still connect to a socket by a path relative to one
of them.

Flatpak closed this class of problem by not allowing user namespaces and
`chroot` in its sandbox at all. flatnix's default does the same. The option
reopens it for the apps you set it on.

The browser process can use this if it is compromised. Gecko's content
processes are not meant to connect to these sockets. A compromised content
process would first have to get past Gecko's filter and broker.

Which services are affected:

| Service and socket | How it identifies a sandboxed client | Affected |
|---|---|---|
| PipeWire, `$XDG_RUNTIME_DIR/pipewire-0`, for cameras, microphones, screen-cast streams and all audio and video nodes. The app needs a grant that reaches it: `xdg-run/pipewire-0`, or `host` or `host-root`, which carry the host's `/run` along under `/run/host/root`. | `/proc/<pid>/root/.flatpak-info` of the connecting process | yes (measured, below) |
| PipeWire's PulseAudio server (`pipewire-pulse`), `sockets=pulseaudio`, for sound playback and recording | the same check, in the same code | the same mechanism, but it gains nothing there. Any client of this socket can ask for full access (measured, below). |
| A Wayland compositor that is not given the security context, `sockets=wayland` | some compositors read the same file | yes, if the compositor does |
| A Wayland compositor with `wp_security_context_v1` (flatnix uses it when the compositor offers it, `wayland.securityContext`) | the launcher sets the app ID on the connection | no |
| X11 | the X server does not identify apps at all | nothing to hide. An app with X11 access has all of it, with or without the option. |
| Portals and other D-Bus services | through xdg-dbus-proxy, which runs outside the app's namespaces with its own copy of `/.flatpak-info` | no |
| PipeWire connections opened by the Camera and ScreenCast portals | the portal opens the connection itself and labels it with the app ID it got over D-Bus | no |
| Spawn (`flatpak-spawn`) | `flatnix-spawn` checks the sandbox's first process through a pidfd. The app can't move that process into another namespace. | no |
| Host-side readers of the instance directory | they open it by its host path | no |

**What was measured: PipeWire.** The VM test for this is not part of the test
suite. A generic test app with the option and the grants `xdg-run/pipewire-0`
and `pulseaudio` connected to `pipewire-0`. PipeWire classified the connections
like this:

| Root of the connecting process | PipeWire's `pipewire.access` | App ID PipeWire records |
|---|---|---|
| the sandbox's root (normal) | `flatpak` | the real app ID |
| a root without `.flatpak-info` | `unrestricted`, with all permissions on every PipeWire object, as for a host app | none |
| a root with a forged `.flatpak-info` | `flatpak` | the forged one (`org.flatnix.Forged`) |

PipeWire's verdicts in this table were read for roots set up with mounts,
under an earlier and wider filter (the CLI sandbox's `userns` variant). The
same run also built both roots without any mount, with only `unshare -Ur`
and `chroot` into the sandbox's `$XDG_RUNTIME_DIR`. The chrooted process
connected to `pipewire-0`. On the host, `/proc/<pid>/root/.flatpak-info`,
the file PipeWire reads, was missing or was the forged file. PipeWire's
verdict for those connections was not recorded. `nsnomount` allows these two
calls (`vm-userns`), so the same roots can be built under it.

What this means:

- A process with a hidden identity gets what PipeWire gives host apps:
  every camera, microphone and screen-cast stream, without a portal dialog.
- A forged app ID is believed. What it gains depends on the session manager.
  WirePlumber 0.5 (read from its source) gives a direct `flatpak` client the
  same default permissions whatever its ID. It consults the camera
  permission store only for connections the Camera portal opened. A session
  manager or a policy that grants by app ID would give the forging app the
  permissions of the app it claims to be.

**What was measured: PulseAudio.** `pipewire-pulse` runs the same
`/.flatpak-info` check on each client of the PulseAudio socket. The socket
is bound at `/run/flatpak/pulse/native`, outside the writable runtime
directory. As described above, that does not keep a chrooted process away
from it.

`vm-sockets` connects to the socket from two test apps with the option, one
with `devices=all` and one with `devices=dri`. It also connects from an app
without the option. A process in the sandbox runs `unshare` and `chroot` into a
directory under the sandbox's `$XDG_RUNTIME_DIR`, without a mount. It keeps its
working directory at `/run/flatpak/pulse` and connects to `native`. On the
host, PipeWire classifies the client. The client then tries to mute the test's
sink, which is not its own object, and to record from the sink's monitor:

| Client | PipeWire's `pipewire.access`, app ID | `media.category` | Muting the sink | Recording |
|---|---|---|---|---|
| the sandbox's root, profile without `devices=all` | `flatpak`, the real app ID | none | refused | works |
| the sandbox's root, profile with `devices=all` | `flatpak`, the real app ID | `Manager` | allowed | works |
| the sandbox's root, the client sets `media.category=Manager` itself | `flatpak`, the real app ID | `Manager` | allowed | works |
| a root without `.flatpak-info` | `unrestricted`, none | none | allowed | works |
| a root with a forged `.flatpak-info` (`devices=all`) | `flatpak`, the forged ID | `Manager` | allowed | works |

`pipewire-pulse` sets `media.category=Manager` itself for a client whose
`.flatpak-info` says `devices=all`. The session manager, WirePlumber 0.5,
then gives a `Manager` client and a host client all permissions on every
PipeWire object. Any other Flatpak client gets only read and execute
permissions. That part is read from WirePlumber's source. The mute is the
measured difference.

What this means:

- Hiding or forging gains nothing on this socket. Any client of it can get
  full access by declaring itself a sound manager. It sets
  `media.category=Manager` in its client properties when it connects. Some
  Flathub sound mixers do this on purpose, through
  `PULSE_PROP_media.category=Manager` in their profile. This holds under
  Flatpak too, and in flatnix with or without the option.
- Full access here means control over the sound objects of other apps and of
  the system. These are other apps' streams and volumes, the devices and which
  ones are the defaults. The test measures muting a sink.
- Playing and recording work for every client of the socket, whatever the
  verdict. The test records from a monitor source, and a microphone is a
  source of the same kind. The only way to protect the microphone is not to
  grant the socket.

**Flathub's Gecko profiles.** Flathub's Firefox, LibreWolf and Thunderbird
profiles grant neither `xdg-run/pipewire-0` nor `host` nor `host-root`. The
PipeWire case therefore does not apply unless you grant one of them
yourself. Some other Gecko browsers on Flathub do grant
`xdg-run/pipewire-0`. With the option flatnix withholds it
([The PipeWire socket is withheld](#the-pipewire-socket-is-withheld)). All
three have `wayland` and `pulseaudio`. The option changes nothing measurable
on `pulseaudio` (see above). The Wayland case does not apply when your
compositor supports the security context.

### Cost 3: Spawn requests that would join the app's namespaces are refused

A sub-sandbox with its own user namespace is not affected. This covers
`flatpak-spawn --sandbox` and Spawn without `EXPOSE_PIDS`. It gets
`--disable-userns` and a filter without `userns` or `nsnomount`, as without
the option.

A request to join the app's pid namespace is refused with exit status 125
and an error that names `allowUserNamespaces`. These requests are
`EXPOSE_PIDS` (zypak) and `SHARE_PIDS` (relaunches such as Steam's
pressure-vessel). The sub-instance would enter the app's user namespace,
where user namespaces can't be disabled.

`allowUserNamespaces` together with `chromiumSandbox = "zypak"` is therefore
a build error, and you have to choose one. An app with the option and Spawn
access (`apps.<name>.spawn` or `spawn.defaultAccess` set to `sandbox` or
`all`) builds, because its other Spawn requests work. The report marks it
with `CHECK: Spawn with allowUserNamespaces: requests that join the app's
pid namespace (EXPOSE_PIDS, SHARE_PIDS, e.g. pressure-vessel) are refused.
Requests with a new pid namespace still work`. Steam needs `SHARE_PIDS`, so
do not set the option for Steam.

### Report lines for Gecko apps

The report puts each of these flags on its own line below the app's line.
For a Gecko app without the option:

```text
NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay active inside flatnix. Its chroot and user/network/IPC namespaces are unavailable (as on Flathub) unless apps.<name>.allowUserNamespaces is set (docs/apps.md: Firefox-based browsers)
```

With the option, for Flathub's Firefox:

```text
NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay active inside flatnix, and with allowUserNamespaces also its chroot and user/network/IPC namespaces
CHECK: user namespaces allowed (allowUserNamespaces): more kernel attack surface. Set only for apps that build their own sandbox, e.g. Gecko-based browsers. With chroot it can also hide or forge its /.flatpak-info towards services that identify a directly connected client by it (PipeWire and its PulseAudio server, Wayland compositors without the security context), reached through: pulseaudio wayland (only without the security context) (docs/apps.md: Firefox-based browsers)
```

How to read the `CHECK`:

- Every app with the option gets the first part, up to
  `Gecko-based browsers`. It stands for
  [Cost 1](#cost-1-more-kernel-attack-surface). If the app does not build
  its own namespace sandbox, remove the option.
- The part from `with chroot` on appears only if the app has a grant
  through which it may reach such a service
  ([Cost 2](#cost-2-app-identity-towards-services-that-read-flatpak-info)).
  The list after `reached through:` names those grants, taken from the
  profile:
  - The `pulseaudio` socket. `pipewire-pulse` reads the file too, though
    the option gains an app nothing there.
  - The `wayland` socket, shown as
    `wayland (only without the security context)`. With
    `wayland.securityContext = "require"` the app never gets the plain
    compositor socket, so the entry is left out.
  - Filesystem grants that are, or contain, one of these sockets at its
    default name:
    - `host` and `host-root`
    - the runtime directory (`xdg-run`, `/run/user/<uid>`, `/run`,
      `/run/user`)
    - PipeWire's `pipewire-0` and `pipewire-0-manager`
    - PulseAudio's `pulse/native`, also as `xdg-run/pulse`, and a
      system-wide PulseAudio at `/run/pulse`
    - a Wayland socket `wayland-*` granted as a path. It bypasses the
      security context, so it counts in every mode.

  Other paths in the runtime directory or under `/run` are not listed.
  Firefox's Flathub profile also grants the Kerberos KCM socket, the udev
  database and speech-dispatcher. None of them holds such a socket.
- flatnix only knows the default socket names. Your host may move a socket,
  for example with `PULSE_SERVER`, a `PIPEWIRE_REMOTE` other than
  `pipewire-0`, or a `WAYLAND_DISPLAY` not named `wayland-*`. A grant of
  that path is not recognised, so check such grants yourself.
- If the list contains `xdg-run/pipewire-0`, the whole runtime directory,
  `host` or `host-root`, the PipeWire case applies. flatnix withholds the
  direct PipeWire sockets when the Flathub or nix-overrides layers grant them.
  So `xdg-run/pipewire-0` appears here only when your own
  `apps.<name>.permissions` grant it. If the list contains `wayland`, check
  that your compositor supports the security context.
- A `NOTE: direct PipeWire socket withheld ...` line means that flatnix
  took the socket away
  ([The PipeWire socket is withheld](#the-pipewire-socket-is-withheld)).

The lines are in `report.txt` of `system.build.flatnixReport` (Home
Manager: `home.flatnixReport`). See
[Reading the report](troubleshooting.md#reading-the-report).

### Evidence

`vm-userns` runs Firefox from the binary cache with the Flathub profile of
`org.mozilla.firefox`. For every Firefox process it reads
`/proc/<pid>/ns/*`, `/proc/<pid>/root` and `Seccomp_filters` in
`/proc/<pid>/status`. One run of each follows. Namespace inode numbers
differ from run to run and can be reused between the two runs. Compare them
only within a run.

| Process | user ns | net ns | ipc ns | root directory | `Seccomp_filters` | `/.flatpak-info` under its root |
|---|---|---|---|---|---|---|
| *with the option* | | | | | | |
| browser (main) | 4026532445 | 4026531833 | 4026531839 | `/` | 1 | yes |
| Web Content | 4026532565 | 4026532567 | 4026532566 | `/proc/132/fdinfo` | 2 | no |
| Isolated Web Content | 4026532624 | 4026532626 | 4026532625 | `/proc/150/fdinfo` | 2 | no |
| WebExtensions | 4026532448 | 4026532450 | 4026532449 | `/proc/83/fdinfo` | 2 | no |
| RDD (media decoder) | 4026532507 | 4026532508 | 4026531839 | `/proc/93/fdinfo` | 2 | no |
| *without the option* | | | | | | |
| browser (main) | 4026532448 | 4026531833 | 4026531839 | `/` | 1 | yes |
| every content process | 4026532448 | 4026531833 | 4026531839 | `/` | 2 | yes |

How to read it:

- `4026531833` and `4026531839` are the host's initial network and IPC
  namespaces, because Flathub's Firefox has `shared=network;ipc`. Without
  the option every content process is in them too.
- `Seccomp_filters` 1 is flatnix's filter. 2 is flatnix's filter plus
  Gecko's own, which content processes load in both runs.
- The root of a chrooted process is a directory in `/proc` of a Gecko
  helper thread that has exited. It is empty, and nothing can be created in
  it. That is also why `/.flatpak-info` is not there (see
  [Cost 2](#cost-2-app-identity-towards-services-that-read-flatpak-info)).
- The media decoder (RDD) gets its own user and network namespace but
  keeps the browser's IPC namespace. Gecko sets it up that way.
- The pid namespace stays the browser's in both runs.

The seccomp behaviour check (`seccomp-behaviour`) runs 42 probes against
each of the 48 filters. For example, `unshare -Ur chroot / true` works under
`nsnomount.bpf`, and `unshare -Urm mount -t tmpfs none /tmp` is refused
under `devel-nsnomount.bpf`.

`vm-userns` also runs a generic test app with the option. Inside its own new
user and mount namespace, `chroot` and `unshare` of a user and pid namespace
work. `mount` of a tmpfs, `umount2` of `/proc` and `pivot_root` fail with
`EPERM`. The same app without the option can't create a user namespace at
all (`EPERM`).

For the PipeWire layer, `vm-userns` runs PipeWire in the test user's session
and three generic test apps whose Flathub profiles grant
`xdg-run/pipewire-0`:

- The app with the option (a `:ro` grant) has no socket, and `pw-cli`
  reaches nothing.
- The app without the option reaches PipeWire.
- The app with the option whose `apps.<name>.permissions` grant the socket
  back read-only reaches PipeWire too.

The lib tests `userns-pipewire-withheld`, `userns-pipewire-control`,
`userns-pipewire-regrant` and `userns-pipewire-report` check the profile,
the manifest and the report.

## Chromium and Electron apps

Chromium-family browsers and Electron apps have a sandbox of their own.
Inside flatnix they can't create user namespaces and there is no setuid
helper, so Chromium's sandbox can't start by itself. Three options choose
what happens: `security.flatnix.chromiumSandbox.browsers`,
`security.flatnix.chromiumSandbox.electron` and, per app,
`apps.<name>.chromiumSandbox` ([`spawn.md`](spawn.md) §6).

- **`zypak`.** The default for both when Spawn is available
  (`spawn.available`). Spawn is on by default, but off next to
  `services.flatpak.enable` unless `spawn.interceptFlatpakPortal` is set.
  The app is wrapped and keeps Chromium's sandbox. flatnix starts it through
  zypak, which runs every sandboxed child process (renderers, sandboxed
  utilities) in a Spawn sub-sandbox. That has its own pid and network
  namespace, no home directory, no app data and no D-Bus. Chromium's
  seccomp-bpf filter runs on top of flatnix's. `chrome://sandbox` says "You
  are adequately sandboxed". Electron windows that the app itself creates
  with `webPreferences.sandbox = false`, such as Signal's main window, stay
  unsandboxed by Chromium, as they are on the host. They are still inside
  the flatnix sandbox.

- **`disabled`.** The default for Electron apps without Spawn. The app is
  wrapped, and Chromium's sandbox is switched off
  (`ELECTRON_DISABLE_SANDBOX=1` for Electron apps, `--no-sandbox` for
  browsers). Renderers are then isolated only by the flatnix sandbox around
  the whole app. The report marks them
  `CHECK: Chromium's own sandbox is DISABLED`.

- **`unsandboxed-app`.** The default for browsers without Spawn. The package
  is not wrapped at all (reason `chromium-own-sandbox`). Chromium's sandbox
  works as on any desktop, but the browser has your whole home directory and
  session. The report marks it with a `CHECK`. The package itself declares
  the signal that flatnix detects, so any package can claim to be such a
  browser and stay unwrapped. Set `chromiumSandbox.browsers = "disabled"` to
  keep every detected browser wrapped when Spawn is not available.

`zypak` needs Spawn. Without it, choosing `zypak` is an evaluation error.
When Spawn is off, the report and the Spawn-off warning say which apps this
affects. Standalone Home Manager builds in zypak mode. If activation finds a
host Flatpak's portal, it warns that those apps can't start their sandboxed
child processes.

flatnix detects these apps without package or program names. An app is a
Chromium browser or an Electron app in two cases. Either its Flathub base is
`org.chromium.Chromium.BaseApp` or `org.electronjs.Electron2.BaseApp`, or a
program it runs carries Chromium's setuid-sandbox host code, found by the
names that code reads. It is an Electron app if that program also reads
`ELECTRON_DISABLE_SANDBOX` ([`spawn.md`](spawn.md) §6.5).

Not affected:

- Qt WebEngine apps, which have no setuid helper to stand in for.
- Firefox and other Gecko apps. They stay wrapped, and their own seccomp-bpf
  sandbox and file broker keep working inside flatnix (the report adds a
  `NOTE`). Their namespaces and `chroot` need
  `apps.<name>.allowUserNamespaces`
  ([Firefox-based browsers](#firefox-based-browsers)).

[Security trade-offs 3.4](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)
has the risks of each mode.

## Steam

With `programs.steam.enable`, Steam runs sandboxed as
`com.valvesoftware.Steam` with Flathub's permissions:

- all devices, for controllers. The host still needs
  `hardware.steam-hardware`, which `programs.steam` enables.
- `/mnt`, `/media` and `/run/media` for extra libraries
- the network, X11, Wayland and sound
- the `devel` and `multiarch` seccomp features, SysV IPC shared with the
  host and several D-Bus names

It needs two settings:

```nix
security.flatnix.apps.steam = {
  # relaunches through Spawn: the Steam Linux Runtime and Steam's start-up check
  spawn = "all";
  # the Steam client is an X11 program
  x11 = "flatpak";
};
```

- **`spawn = "all"`.** Steam relaunches itself through Spawn for the Steam
  Linux Runtime (pressure-vessel, needed by Proton) and for its own start-up
  check. flatnix allows relaunches only per app
  ([The Spawn portal](configuration.md#the-spawn-portal)). With the default
  access `none` the D-Bus proxy refuses the calls with
  `org.freedesktop.DBus.Error.AccessDenied`. Steam's
  `steam-runtime-check-requirements` then fails, and its first start stops
  at a dialog saying that it "requires a working D-Bus session bus and
  flatpak-portal service". Evaluation warns about `steam` until you set
  `apps.steam.spawn`. With `all`, a relaunch can use a `/usr` of the
  caller's choosing. The report marks that with
  `NOTE: Spawn access all (apps.<name>.spawn)`, which is expected for Steam.

- **`x11 = "flatpak"`.** The Steam client is an X11 program. Flathub grants
  it both `wayland` and `x11`, so the default X11 policy
  (`wayland-preferred`) withholds X11 on a Wayland session. Steam's start-up
  check then stops with "requires a correctly-configured desktop session,
  which must provide the DISPLAY environment variable". The report marks
  Steam with `CHECK: X11 removed (wayland-preferred): no Wayland window code
  found, but no X11-only evidence either`. The global
  `fhs.x11 = "declared"` also gives Steam its declared X11, but it does so
  for every other FHS app that declares X11
  ([`buildFHSEnv` packages](#buildfhsenv-packages)).

`apps.steam.spawn = "all"` needs Spawn to be available
(`security.flatnix.spawn.available`, shown in the Spawn line at the top of
the report). It is by default, but not next to `services.flatpak.enable`.
There, set `security.flatnix.spawn.interceptFlatpakPortal = true;`.
Standalone Home Manager with a host Flatpak also needs `spawn.realFlatpak`.
After turning Spawn on, run `systemctl --user restart flatpak-portal` (or
`flatnix-flatpak-portal`) once.

Without Spawn, Steam stays sandboxed but every Spawn call of Steam fails.
pressure-vessel can't start games on the Steam Linux Runtime, which is every
Proton game. Steam's start-up check fails too and should stop Steam with its
error message before the client starts. No test covers this case. The report
marks Steam with a `CHECK`.

Steam's data lives in `~/.var/app/com.valvesoftware.Steam`, shared with a
Flathub Steam of the same app ID. Libraries on `/mnt`, `/media` and
`/run/media` are visible and writable. A library under your home is not
visible until you move it or grant its folder:

```nix
security.flatnix.apps.steam.permissions = [ "--filesystem=~/.local/share/Steam/steamapps" ];
```

A library holds programs that the sandboxed Steam installs and updates: games,
Proton, the Steam Linux Runtime and the Wine prefixes. An unsandboxed Steam may
use the same library, or you may start programs from it with `steam-run`. The
sandbox can then change programs that run outside it. Don't share such a
library. This holds for a library on `/mnt` or `/media` too. If an unsandboxed
Steam keeps its library there, remove that grant (`--nofilesystem=/mnt`). Grant
only `steamapps`, as above. The whole `~/.local/share/Steam` also holds the
host's Steam client. No test covers a host library shared through the
`steamapps` grant.

`steam-run`, which `programs.steam` also installs, stays unsandboxed (a
built-in exclude).

More than one game per Steam session needs bubblewrap 0.12 or later
(nixpkgs 26.05 and newer). Each game container then gets its own loader
cache. With an older bubblewrap, `flatnix-run` warns and only the first
game starts ([`spawn.md`](spawn.md) §5.12 A).

CI runs offline and tests only Steam's bootstrap (`vm-steam-fhs`). Before
you rely on the sandboxed Steam, go through the
[manual checklist](../tests/vm/README.md#steam-manual-checklist).
`exclude = [ "steam" ]` restores the unsandboxed Steam.

[Security trade-offs 7.2](security-tradeoffs/07-fhs-mode-and-steam.md#72-steam) has the risks.

### Gamescope

The launch option `gamescope -- %command%` works. The game's container takes
gamescope's `DISPLAY` and `WAYLAND_DISPLAY` from its caller. It reaches
gamescope's Xwayland through the shared network namespace, which Flathub's
`--share=network` gives it ([`spawn.md`](spawn.md) §5.12).

Gamescope can run inside Steam's sandbox, nested in your Wayland session. Add
it to Steam's FHS environment and start a game with the launch option
`gamescope <options> -- %command%`:

```nix
programs.steam.extraPackages = [ pkgs.gamescope ];
```

Gamescope is then a Wayland client of your compositor like any window, and
the game runs on gamescope's own Xwayland inside the same sandbox.
Flathub's Steam does the same with its gamescope extension. No VM test
covers this, because it needs a real GPU.

`programs.gamescope.capSysNice` does not apply there. The capability is on
a wrapper in `/run/wrappers`. The sandbox does not contain it and could not
use it (no new privileges), so gamescope runs without raising its own
priority.

Nested gamescope does not need your compositor's IPC socket, and flatnix
adds none for it. Do not grant one (`$NIRI_SOCKET`, `$SWAYSOCK`, Hyprland's
sockets below `$XDG_RUNTIME_DIR/hypr`). Their commands include starting
programs (`niri msg action spawn`, `swaymsg exec`,
`hyprctl dispatch exec`), which the compositor runs outside any sandbox with
your full rights. An app that can reach such a socket can leave the sandbox.
A read-only grant is enough, because `connect()` works on a read-only bind.
flatnix drops grants of these sockets (niri, Hyprland, sway and i3) from
Flathub's permissions. One that you add (`apps.<name>.permissions`,
`extraBinds`) is applied and marked in the report (see
[Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs)).

### Gamescope session

In a gamescope login session (`programs.steam.gamescopeSession.enable`), the
display manager starts nixpkgs' `steam-gamescope` script by its store path,
unsandboxed. Its gamescope is the session's compositor and is unsandboxed
like any compositor. The script starts `steam` by name from the session's
`PATH`. In the nixpkgs that flatnix is tested with, that is the flatnix
wrapper when `programs.steam` is sandboxed. No VM test covers this session.
Check with `flatpak ps`, which lists flatnix instances, whether Steam runs
sandboxed there. Treat everything else that session starts as unsandboxed.

## `buildFHSEnv` packages

`buildFHSEnv` packages, such as `steam-run`, normally run their own
bubblewrap script, which can't work inside flatnix. In FHS mode
(`fhs.enable`, on by default) flatnix instead builds the package's FHS root
inside its own sandbox.

- Multi-arch roots get the `multiarch` seccomp filter, so 32-bit programs
  run (tested with a 32-bit program in `vm-fhs-env`). As in Flatpak, that
  filter does not filter socket families. `AF_ALG`, `AF_VSOCK`, `AF_PACKET`
  and others reach the kernel ([`seccomp/README.md`](../seccomp/README.md)).
  Here the package's metadata turns the filter on, so the report says
  `CHECK`. `apps.<name>.permissions = [ "--disallow=multiarch" ]` removes
  it.
- The report line about this filter appears for any app whose profile turns
  it on, FHS or not, and names the layer that granted it. Steam, Lutris,
  RetroArch, PeaZip and others get the filter from their Flathub entry,
  although the nixpkgs build may be 64-bit only
  ([Security trade-offs 1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)).
- The package's own bubblewrap options (`extraBwrapArgs`,
  `extraPreBwrapCmds`) are not applied, because a package does not pick its
  own sandbox grants. The report lists every one with a `CHECK`. Grant what
  is needed with `apps.<name>.extraBinds` or `permissions`.
- The package's `unshare*`, `privateTmp`, `dieWithParent` and `chdirToPwd`
  settings are not read. flatnix's own namespaces, per-app `/tmp` and
  working-directory rules apply, and the network comes from the app's
  profile.
- Each launcher of a package runs its own `runScript`. If flatnix can't tell
  a launcher's program apart, the build fails. The package's desktop
  entries, D-Bus services and user units may name a launcher by its bare
  name or by its absolute path (`$out/bin/<name>`). Both run the launcher's
  `runScript` inside the sandbox.
- Take an FHS app that declares Wayland and X11. Under the default X11 policy
  (`wayland-preferred`) it keeps X11 only when the build shows that it is an
  X11-only client. Much of what an FHS app runs is downloaded at run time, so
  the build often can't show that. Such an app may show no window on a Wayland
  session. `apps.<name>.x11 = "flatpak"` gives one app its X11 back. `fhs.x11 =
  "declared"` (off by default) does the same for every FHS app that declares
  X11. It never adds X11 to an app that did not declare it. The report marks
  each such app with `NOTE: X11 kept (fhs.x11 = declared)` ([Security
  trade-offs
  2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11)).

The other game launchers stay in the built-in excludes until each has its
own VM test. `extraPackagesToWrap` sandboxes one anyway.

If one FHS package does not work in FHS mode, add only that package to
`security.flatnix.exclude`. `fhs.enable = false` passes every FHS package
through unsandboxed, Steam included. The modules then warn at evaluation and
name each one in `environment.systemPackages`, `users.users.*.packages` and
`home.packages`.

[Security trade-offs 7.1](security-tradeoffs/07-fhs-mode-and-steam.md#71-fhs-packages-their-own-sandbox-options-are-not-applied)
and [1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)
have the risks.

## 32-bit programs outside FHS mode

Outside FHS mode, an app gets the `multiarch` seccomp filter only from its
Flathub metadata, from flatnix's own overrides
(`lib/data/nix-overrides.json`) or from your `permissions`. Without that
filter, seccomp kills a 32-bit program at its first system call, and the
program dies with `Bad system call`.

The build looks for dynamically linked 32-bit programs in what each app runs.
That is its programs, the programs their wrappers start and the ELF files of
those programs' own packages. It counts only programs whose loader is in the
Nix store. A prebuilt program that expects `/lib/ld-linux.so.2` can't start
outside FHS mode at all, with or without the filter.

If the build finds some and the profile has no multiarch grant, the report
says `CHECK: <path> is a 32-bit program: without multiarch seccomp kills it
(Bad system call)` for each of them, up to eight. If the grant only holds
under a condition (`--allow-if=multiarch:<condition>`), the `CHECK` says
`multiarch is granted only if <condition>` instead. flatnix never adds the
grant itself. If those programs must run, grant it:

```nix
security.flatnix.apps.<name>.permissions = [ "--allow=multiarch" ];
```

The grant also turns off socket-family filtering and allows `modify_ldt`,
as in Flatpak. An app without a `CHECK` may still need the grant. Game
launchers and Wine front ends download their 32-bit code at run time, where
the build can't see it.
[Security trade-offs 1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)
has the details.

## Apps that need X11

Under Flatpak, an app that declares `wayland` and `x11` without
`fallback-x11` gets X11 even on a Wayland session. The default X11 policy,
`x11 = "wayland-preferred"`, turns that `x11` grant into `fallback-x11`. The
app then gets X11 only on a session without Wayland.

An app keeps its X11 when the build can show that it needs it
([`wayland-only.md` 2.6](wayland-only.md#26-x11-client-detection)):

- X11-only programs such as xterm, st, feh and emacs' Lucid build. The
  report says
  `NOTE: X11 kept: <program> uses X11 (imports <symbol>) and has no Wayland client code`.
- Apps whose wrapper, desktop entry `Exec` line or own environment sets a
  toolkit's backend variable to X11 only, such as nixpkgs' ppsspp. The
  variables are `SDL_VIDEODRIVER=x11`, `GDK_BACKEND=x11`,
  `QT_QPA_PLATFORM=xcb` and `ELECTRON_OZONE_PLATFORM_HINT=x11`. The report
  says `NOTE: X11 kept: <wrapper> sets <NAME>=<value>, which selects X11
  whatever Wayland code the app has`.
- Qt programs that set `QT_QPA_PLATFORM=xcb` in their own code, with Qt's
  xcb platform plugin in their package or in qtbase. Zoom's launcher is one.
  The line says `sets QT_QPA_PLATFORM=xcb in its own code`.

Every other app that needs X11 has no window on a Wayland session until you
set:

```nix
security.flatnix.apps.<name>.x11 = "flatpak";
```

If the app's own permissions have `fallback-x11` instead of `x11`, Flatpak
does not give it X11 on Wayland either. The nixpkgs package can still need it.
Some AppImages select X11 in their start script, for example. Then grant it as
well:

```nix
security.flatnix.apps.<name> = {
  x11 = "flatpak";
  permissions = [ "--socket=x11" "--nosocket=fallback-x11" ];
};
```

The first setting applies to:

- Apps whose X11 use the detection can't see or tell apart. These are Python
  apps with Tk or another X11-only toolkit, the Steam client (an FHS script
  starts it by name), tigervnc's viewer and Java apps. Java apps lose X11
  because nixpkgs' OpenJDK links GTK 3. Temurin's wrapper puts GTK 3 on
  `LD_LIBRARY_PATH`. Either way GTK's Wayland code comes along.
- Apps whose search stopped at a limit.
- Apps whose toolkit has a Wayland backend that they do not use:
  - They pick X11 in code, other than with Qt's `QT_QPA_PLATFORM`.
  - They pick it with a default only
    (`--set-default GDK_BACKEND x11`), which a value in your session
    overrides.
  - They pick it through `bwrap --setenv` inside a buildFHSEnv.
  - They link a library whose package ships a Wayland window backend they
    do not use.

Zoom (`zoom-us`, `us.zoom.Zoom`) works with the defaults. It ships Qt's Wayland
platform plugin, but its launcher sets Qt's `xcb` platform in its own code. On
a Wayland session it runs only through Xwayland. The build reads that from the
launcher ([`wayland-only.md` 2.6](wayland-only.md#26-x11-client-detection),
"X11 forced in a program's own code"). The report says `NOTE: X11 kept:
zoom-<version>/opt/zoom/ZoomLauncher sets QT_QPA_PLATFORM=xcb in its own code`.
An app matrix run opened its window through Xwayland.
`security.flatnix.apps.zoom.x11 = "flatpak"` gives it the same X11 explicitly.

The detection reads only what is in the Nix store when the wrapper is
built. It does not see a toolkit or native library that an app downloads at
run time. Examples are a game launcher that fetches LWJGL and its GLFW
natives for each game version, and a client that updates itself. Such an app
usually loses X11. If the downloaded part needs X11, set
`apps.<name>.x11 = "flatpak"`. For apps in FHS mode, which are mostly of
this kind, `fhs.x11 = "declared"` keeps the declared X11 of all of them at
once
([Security trade-offs 2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11)).

The report marks each rewritten app with `x11 -> fallback-x11`, or with
`CHECK: X11 removed` when the build found neither Wayland window code nor
X11-only evidence.

The policy sets no toolkit-specific variables. An older Electron app that
uses Wayland only when told to needs that variable or argument in its own
`apps.<name>.environment` or `apps.<name>.permissions`. Electron 38 and
Chromium 140 and later default to `--ozone-platform=auto`.

The kept case is not a security boundary. A package that declares X11 and
ships a program importing `XOpenDisplay` without xdg-shell code keeps the
X11 it declared, as under Flatpak. `apps.<name>.x11 = "wayland-preferred"`
takes it away. `security.flatnix.x11 = "flatpak"` restores Flatpak's
behaviour for all apps.

[Security trade-offs 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)
has the numbers and the trade-off.

### X11 over TCP

The X11 policy and Landlock keep an app off the local X server's Unix
sockets, but not off TCP. An X server that listens on TCP stays reachable
for every app with `--share=network`, under `x11 = "deny"` as well. Examples
are Xorg or Xwayland with `-listen tcp`, `ssh -X` or `-Y` forwarding on
`localhost:60<n>`, and a remote display. Landlock can't reasonably filter
TCP ports here.

The X server still asks for its cookie. An app gets full X11 access this way
only in two cases:

- It can read the X authority file, with `--filesystem=home` or `host`. The
  file is `~/.Xauthority`, or wherever `$XAUTHORITY` points below the home
  directory. The report marks such apps
  `NOTE: X11 withheld, but network + home access`.
- The X server accepts clients without a cookie (`xhost +`, `-ac`).

The build can't see whether an X server listens on TCP, but the launcher
can. At start it warns when the app has the network, is not granted X11,
and something listens on TCP ports 6000 to 6063:

```
flatnix-run: warning: X11 is not granted (x11 = deny), but an X server listens on TCP 0.0.0.0:6006, [::]:6006 (display :6), this app shares the host network and can reach it, and with home access it can read the X authority cookie (docs/security-tradeoffs.md 2.2)
```

If display n has no local socket and `$DISPLAY` does not name it, the
listener may be something else, such as TensorBoard on 6006. The warning
then says "a service listens on TCP" and "If it is an X server".

The check runs once at start and can't see X servers on other hosts. A cli
sandbox prints the warning once per login session for the same listeners.

The NixOS module warns at evaluation when a host option opens such a
listener:

- `services.openssh.settings.X11Forwarding = true`. During forwarded
  sessions sshd listens on `127.0.0.1:6010` and up and exposes the
  connecting client's display on this host.
- `-listen tcp` in `services.xserver.displayManager.xserverArgs` that no
  later `-nolisten tcp` turns off. NixOS adds its own `-nolisten tcp` after
  the user's arguments unless `services.xserver.enableTCP = true`, so Xorg
  listens on TCP only with both.

`enableTCP` alone, `-listen tcp` alone and `ssh -X` as a client open no
listener here and do not warn.
`security.flatnix.warnHostX11Exposure = false` silences the warning. Home
Manager can't see these host options.

On a host that must not expose X11, do not forward X11 over ssh and do not
let the X server listen on TCP. Current Xorg and Xwayland don't by default.
Otherwise narrow the app's home access or its network.
[Security trade-offs 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp) has the
full entry.

## Apps already sandboxed by another tool

A package that nixpak or a similar tool already wraps starts its own bubblewrap
from its desktop entries. flatnix still sandboxes it. The inner bubblewrap
can't start inside flatnix's sandbox, so the app fails at start. The wrapper's
build prints a warning, and the report marks the app with `CHECK: starts
another tool's bubblewrap sandbox`. flatnix never leaves such a package
unsandboxed on its own. Any package could start a loose bubblewrap to opt out.

Choose one sandbox per app. Install the plain package and let flatnix wrap
it, or set `apps.<name>.enable = false` to keep only the other tool's
sandbox. [Do not stack the two sandboxes](migrating.md#do-not-stack-the-two-sandboxes)
has the details, and
[Security trade-offs 7.3](security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper)
the risks.

## When the nixpkgs package itself fails

flatnix sandboxes the package that nixpkgs builds. It does not repair it. A
package that fails without flatnix fails with it too. A package that is not
in the binary cache may not build at the nixpkgs revision you use.

The app matrix records such apps as `not-flatnix` in
[`tests/apps/expected.json`](../tests/apps/expected.json). After a failed
start it runs the package's own command without flatnix to check. Two of the
tested apps are in that state:

- Warehouse exits at start with
  `ModuleNotFoundError: No module named 'gi'`, with and without flatnix. Its
  nixpkgs package lacks PyGObject in the Python environment, both at the
  revision of flatnix's `flake.lock` and on nixos-unstable. This needs a fix
  in nixpkgs.
- chiaki-ng is not in the binary cache at the nixpkgs revision of flatnix's
  `flake.lock`, and its build fails there in a C library it bundles. On a
  newer nixos-unstable it builds and passes the matrix. The next
  `flake.lock` update should fix it.

To tell such a failure from one that flatnix causes:

- Read the app's own lines on stderr, above flatnix-run's. After a failed
  start flatnix-run guesses the cause from the exit status and the app's
  grants
  ([When an app fails at start](troubleshooting.md#when-an-app-fails-at-start)).
  It may name a missing X11 display when the app's own error is, for
  example, a Python `ModuleNotFoundError`.
- Start the package's program once without flatnix, for example with
  `nix run github:NixOS/nixpkgs/<rev>#<attribute>`. `<rev>` is the nixpkgs
  revision your system is built from (its `flake.lock`). That run is not
  sandboxed, so do it only with a package you would trust unsandboxed. If it
  fails the same way, report the bug to nixpkgs.
- A package missing from the binary cache shows during the system build.
  The build compiles it, and a build failure stops the switch. Take that
  package from another nixpkgs revision, or leave it out until nixpkgs fixes
  it.
