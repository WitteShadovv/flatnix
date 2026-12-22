# App guides

Most apps need no configuration: they get the permissions of their Flathub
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
of their own for web content. Inside flatnix, by default, only part of it
works, as on Flathub. The per-app option
`security.flatnix.apps.<name>.allowUserNamespaces` brings back the rest. It
has a price: more kernel attack surface, and a weaker app identity towards
some host services.

- **Off (the default).** Gecko keeps its seccomp-bpf filter and its file
  broker. Its content processes share the browser's namespaces and root
  directory, so only the broker's policy stands between them and the files
  the browser sees. This is the Flathub setup.

- **On.** Every content process also gets its own user, network and IPC
  namespace and a `chroot` into an empty directory, as on a desktop without
  any sandbox. The app can then create user namespaces (more kernel code
  reachable) and can `chroot`, which lets a compromised browser hide or
  forge its `/.flatpak-info` towards services that read that file to
  identify their clients.

If you turn it on, make sure your Wayland compositor supports the
security context ([Recommended configuration](#recommended-configuration));
if it does not, the launcher warns at every start of the app.
flatnix takes the direct PipeWire socket away by itself
([The PipeWire socket is withheld](#the-pipewire-socket-is-withheld)).

### Should you turn it on?

flatnix never turns the option on by itself. Whether an app builds its own
sandbox is your call, not something flatnix guesses from what a package
contains.

Every flatnix host allows unprivileged user namespaces: bubblewrap needs
them, and the NixOS module refuses to build with
`security.allowUserNamespaces = false` or with `user.max_user_namespaces`
or `kernel.unprivileged_userns_clone` set to 0. Standalone Home Manager
cannot check this, but without them no sandbox starts there either. Any
unsandboxed process of your user, including an unsandboxed browser, can
already reach this kernel surface. The option does not open it on the
host. It gives it back to one sandboxed app, so that the app's own sandbox
can isolate its content processes again. The choice is between that inner
isolation and more kernel surface for the whole app.

| Your situation | Recommendation |
|---|---|
| A Gecko browser (Firefox, LibreWolf, Floorp, Zen, Mullvad Browser and others) or Thunderbird whose content processes you want isolated again, with a Wayland compositor that supports the security context | Turn it on, with the [recommended configuration](#recommended-configuration). Web content gets back the layers it has without flatnix, and the kernel surface is the one the browser has without flatnix. |
| You treat the flatnix sandbox as your kernel-surface boundary (a hardened kernel, a shared or multi-user machine) | Leave it off. Gecko's filter and broker still work, as on Flathub. |
| Your compositor does not support the security context, and you rely on its per-app restrictions | Leave it off, or accept that a compromised browser can claim another identity there. |
| The app has a direct PipeWire grant (`xdg-run/pipewire-0`) | flatnix withholds it from an opted-in app by itself. Turn the option on only if the app works through the portals or the PulseAudio socket; granting the socket back is your explicit choice and lets a compromised app get unrestricted PipeWire access. |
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
No `--nofilesystem` line for PipeWire is needed: flatnix withholds the
socket by itself (below). Leave
`security.flatnix.wayland.securityContext` at `"auto"`, or set it to
`"require"` (see the end of this section).

#### The PipeWire socket is withheld

With the option, flatnix keeps PipeWire's sockets out of the sandbox when
the Flathub profile, flatnix's own nix-overrides or another generated
layer grant them: every PipeWire socket in the runtime directory
(`xdg-run/pipewire-*` or `/run/user/<uid>/pipewire-*`), in any mode. This
covers `pipewire-0`, read-only too (a read-only bind does not stop a
process from connecting to a socket), and `pipewire-0-manager`, which
PipeWire's configuration documents as `unrestricted`. The profile gets the
layer `nix-userns:pipewire` with a `--nofilesystem` for each of them, and
lists them in `match.dropped`. The layer comes after the Flathub,
nix-overrides, FHS and Chromium/Electron layers and before yours, and the
report says:

```text
NOTE: direct PipeWire socket withheld because of allowUserNamespaces (xdg-run/pipewire-0); re-grant in apps.<name>.permissions
```

Flathub's Firefox and LibreWolf do not grant the socket today; some
other Gecko browsers on Flathub do. If an app really needs a direct connection,
grant it back with `permissions = [ "--filesystem=xdg-run/pipewire-0" ]`.
Your layer comes last and wins, the `NOTE` goes away, and the identity
`CHECK` lists the socket again, with the cost described in
[Cost 2](#cost-2-app-identity-towards-services-that-read-flatpak-info).
Without such a grant in the lower layers, the layer is not added and the
profile is the same as before.

The layer does not cut the socket out of `host` or `host-root`, which
carry the host's `/run` along under `/run/host/root`. If the app has one
of those, remove it; the report's `CHECK` lists them. flatnix refuses
grants of `/run`, `/run/user` or the runtime directory itself, because
they contain its instance state. CLI sandboxes
([cli-sandbox.md](cli-sandbox.md)) have their own `allowUserNamespaces`;
their profiles start empty, so a PipeWire grant there is always your own
and is not withheld.

Camera and screen sharing do not need that socket:

- Screen sharing (on Wayland) goes through the ScreenCast portal. The
  portal opens a PipeWire connection itself, labels it with the app ID it
  got over D-Bus, and hides every node except the streams you picked in
  the portal dialog. It then gives the app that connection as a file
  descriptor (`OpenPipeWireRemote`, used with `pw_context_connect_fd`).
- The camera goes through the Camera portal in the same way, when
  Firefox's PipeWire camera support (`media.webrtc.camera.allow-pipewire`)
  is on. The portal checks the camera permission in the permission store
  under the app ID it got over D-Bus. Otherwise Firefox opens
  `/dev/video*` directly (V4L2), which Flathub's profile allows with
  `devices=all`.

This follows from xdg-desktop-portal's design and source (1.22). flatnix
has not tested screen sharing or the camera end to end.

Keep the PulseAudio socket (`sockets=pulseaudio`, from the Flathub
profile). The browser plays sound through it, not through `pipewire-0`, so
withholding `pipewire-0` does not affect sound. The option changes nothing
measurable on this socket (see
[Cost 2](#cost-2-app-identity-towards-services-that-read-flatpak-info)):
any client of it can play, record and ask for full access, with or without
the option, as under Flatpak. If the app needs neither sound nor the
microphone, add `"--nosocket=pulseaudio"`; the profile's `devices=all`
still gives it the sound cards' nodes (`/dev/snd`), so the microphone
goes only with that grant as well
([trade-off 6.7](security-tradeoffs/06-host-exposure.md#67-audio-is-not-isolated-the-pulseaudio-socket)).

**Wayland.** With the security context, the compositor gets the app ID
from the launcher, not from `/.flatpak-info`. Sway, Hyprland, KWin, niri,
labwc, river, COSMIC and phoc support the context; Mutter (GNOME), Weston,
Wayfire, Cage and gamescope do not. `"auto"`, the default of
`security.flatnix.wayland.securityContext`, uses the context only where
the compositor offers `wp_security_context_v1` and otherwise binds the raw
socket. `"require"` gives the guarantee: apps refuse to start without the
security context. The setting applies to every app, so `"require"` on a
compositor without the protocol stops every Wayland app, not only the
browser. Set `"require"` only if every session you use supports it.

When an app with `allowUserNamespaces` falls back to the raw socket under
`"auto"`, the launcher prints, to stderr or the journal:

```
flatnix-run[<app ID>]: warning: allowUserNamespaces: the compositor has no Wayland security context; a compromised app can hide or forge its app ID towards compositors that identify clients by /.flatpak-info; set wayland.securityContext = "require" to refuse
```

The app still starts. Many compositors without the protocol do not read
`/.flatpak-info` at all, so the warning names a possibility, not a
measured weakness of your compositor. Under `"off"` there is no such
warning: that setting already says that no app gets the security context.
On a compositor that offers privileged globals (screen capture,
clipboard, input injection and similar) on the raw socket, `"auto"` also
prints a warning that names them, for every app
([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).

### Gecko's content sandbox

Gecko's sandbox for content processes (web pages, extensions, media
decoding) has these layers:

| Layer | What it does | Needs | Without flatnix | flatnix default (as Flathub) | flatnix with `allowUserNamespaces` |
|---|---|---|---|---|---|
| seccomp-bpf filter | limits the system calls a content process can make | nothing special | yes | yes | yes |
| file broker | content processes ask the browser process to open files, and it checks each request against a per-process policy | nothing special | yes | yes | yes |
| user namespace | a namespace of its own for each content process; the layers below need it | unprivileged user namespaces | yes | no | yes |
| network namespace | no network interfaces and no abstract Unix sockets of the rest of the system | a user namespace | yes | no: the browser's (for Flathub's Firefox, `shared=network`, the host's) | yes |
| IPC namespace | no System V IPC objects shared with other processes | a user namespace | yes | no: the browser's (for Flathub's Firefox, `shared=ipc`, the host's) | yes (not the media decoder, see [Evidence](#evidence)) |
| `chroot` | the process's root directory is an empty directory, so paths resolve to nothing | a user namespace | yes | no: the browser's root directory; only the broker's policy decides what it opens | yes |

The browser process itself runs in flatnix's sandbox in both flatnix
columns. Without flatnix it sees your whole home directory and session.

In flatnix's default the namespace layers are missing because the sandbox,
like Flatpak's, cannot create user namespaces: `bwrap` gets
`--disable-userns`, and the seccomp filter blocks `unshare`,
`clone(CLONE_NEWUSER)`, `mount`, `umount2`, `pivot_root` and `chroot`.
Gecko notices this and runs its content processes without these layers, as
it does on Flathub. The report adds a `NOTE` to every Gecko app saying so
([Report lines for Gecko apps](#report-lines-for-gecko-apps)).

### What the option changes

Two things change in the sandbox, and nothing else:

1. `bwrap` still gets `--unshare-user`, but not `--disable-userns`.
2. The seccomp filter is the flatnix-only `nsnomount` variant of the app's
   filter (`devel-nsnomount.bpf` for Flathub's Firefox, which has
   `features=devel`). This is Flatpak's filter without its rules for
   `unshare`, `chroot` and `clone(CLONE_NEWUSER)`, and with rules that
   refuse the packet filter configuration interfaces and io_uring
   (below).

`vm-userns` checks that the `bwrap` argument list with the option is the
same as without it, apart from `--disable-userns` and the filter file.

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

With `multiarch` the `NETLINK_NETFILTER` and x_tables rows are allowed in
every filter: like Flatpak's socket family rules, libseccomp cannot
express them for the `socketcall()` ABI of the 32-bit architecture (i386
or 32-bit Arm) and leaves them out. The io_uring row holds with
`multiarch` too. seccomp does not see requests submitted through an
io_uring ring, which can open a socket and set socket options, so the
flatnix-only variants refuse io_uring itself; `ENOSYS` is what a kernel
without io_uring answers, and programs fall back to ordinary system
calls.

That is what Gecko's sandbox calls. Traced in the VM:

- `clone` with `CLONE_NEWUSER|CLONE_NEWNET|CLONE_NEWIPC` for each content
  process (`CLONE_NEWUSER|CLONE_NEWNET` for the media decoder);
- a `clone` with `CLONE_NEWUSER` and an `unshare(CLONE_NEWPID)` in the
  browser process, to probe for support;
- `chroot` in Gecko's chroot helper.

Gecko calls no mount system call. `clone3` returns `ENOSYS`, and Gecko
falls back to `clone`. The CLI sandbox's `allowUserNamespaces` uses the
wider `userns` variant, because a nested bubblewrap needs the mount calls.
An app gets the narrower one ([`seccomp/README.md`](../seccomp/README.md)).

What stays as it is:

- The outer sandbox. The mounts flatnix sets up are locked in a nested
  namespace, so they cannot be unmounted to show what they cover, and a
  read-only bind cannot be made writable. The filter blocks every mount
  system call there anyway. The seccomp filter, `NoNewPrivs` and the
  Landlock domain are inherited by every nested namespace and cannot be
  left. Landlock's scoping of abstract sockets and signals applies there
  too.
- Privilege. A nested user namespace gives no privilege outside it. The
  capabilities a process holds there apply only to its own namespaces.
  Outside, it is still your user.

### Cost 1: more kernel attack surface

With the option the app can create user namespaces and, in them, network,
IPC, UTS, cgroup, pid and mount namespaces. Inside its own namespaces it
holds capabilities, so it can reach kernel code that is otherwise closed to
it: network configuration and more. Such code has been a frequent source
of local privilege escalation bugs. The mount system calls stay blocked,
so the mount code (tmpfs, overlayfs, `proc`, `pivot_root`) is not part of
this surface. Packet filter configuration (nf_tables through
`NETLINK_NETFILTER`, and the x_tables replace and add-counters socket
options) is refused by the filter as well, directly and through io_uring.
Gecko's sandbox uses neither: `vm-userns` checks that the content
processes still get their own network namespaces. Routes, addresses,
links and traffic control through `NETLINK_ROUTE` stay reachable, as do
xfrm and the IPVS socket options.

This is the same surface the browser has on a desktop without any sandbox,
minus the mount calls, packet filter configuration, io_uring and the other
calls Flatpak's filter blocks. flatnix
itself needs unprivileged user namespaces on the host, so every
unsandboxed process of your user can reach it already. flatnix's
default, like Flatpak's, closes it. The surface belongs to the whole app,
including the browser process, not only to the content processes. A
compromised content process first has to get past Gecko's own filter.

### Cost 2: app identity towards services that read `/.flatpak-info`

Some host services decide what a sandboxed client may do by its app ID.
Some read it from `/.flatpak-info` under the client's root directory, that
is `/proc/<pid>/root/.flatpak-info` of the process that connected to their
socket. A process that has called `chroot` has a root directory of its own
choosing:

- If there is no `.flatpak-info` there, the service may take the process
  for a host app, which is not sandboxed.
- If the process put its own `.flatpak-info` there first, the service
  reads that file and believes the app ID in it.

No mount is needed for this. The sandbox's own `$XDG_RUNTIME_DIR` is
writable and also holds sockets, such as `pipewire-0` when it is granted,
so `unshare` and `chroot` into it are enough. A socket outside the new root
stays reachable as well: `chroot` does not change the working directory or
open directory file descriptors, so a process can still connect to a
socket by a path relative to one of them. Flatpak closed this class of
problem for its own sandbox by not allowing user namespaces and `chroot`
there at all. flatnix's default does the same. The option reopens it for
the apps you set it on.

Who can use this: the browser process, if it is compromised. Gecko's
content processes are not meant to connect to these sockets, so a
compromised content process would first have to get past Gecko's filter
and broker.

Which services are affected:

| Service and socket | How it identifies a sandboxed client | Affected |
|---|---|---|
| PipeWire, `$XDG_RUNTIME_DIR/pipewire-0` (needs a grant that reaches it: `xdg-run/pipewire-0`, or `host` or `host-root`, which carry the host's `/run` along under `/run/host/root`): cameras, microphones, screen-cast streams, all audio and video nodes | `/proc/<pid>/root/.flatpak-info` of the connecting process | yes (measured, below) |
| PipeWire's PulseAudio server (`pipewire-pulse`), `sockets=pulseaudio`: sound playback and recording | the same check, in the same code | the same mechanism, but it gains nothing there: any client of this socket can ask for full access (measured, below) |
| A Wayland compositor that is not given the security context, `sockets=wayland` | some compositors read the same file | yes, if the compositor does |
| A Wayland compositor with `wp_security_context_v1` (flatnix uses it when the compositor offers it, `wayland.securityContext`) | the launcher sets the app ID on the connection | no |
| X11 | the X server does not identify apps at all | nothing to hide: an app with X11 access has all of it, with or without the option |
| Portals and other D-Bus services | through xdg-dbus-proxy, which runs outside the app's namespaces with its own copy of `/.flatpak-info` | no |
| PipeWire connections opened by the Camera and ScreenCast portals | the portal opens the connection itself and labels it with the app ID it got over D-Bus | no |
| Spawn (`flatpak-spawn`) | `flatnix-spawn` checks the sandbox's first process through a pidfd; the app cannot move that process into another namespace | no |
| Host-side readers of the instance directory | they open it by its host path | no |

**What was measured: PipeWire.** In a VM test that is not part of the test
suite, a generic test app with the option and the grants
`xdg-run/pipewire-0` and `pulseaudio` connected to `pipewire-0`. PipeWire
classified the connections like this:

| Root of the connecting process | PipeWire's `pipewire.access` | App ID PipeWire records |
|---|---|---|
| the sandbox's root (normal) | `flatpak` | the real app ID |
| a root without `.flatpak-info` | `unrestricted`: all permissions on every PipeWire object, as for a host app | none |
| a root with a forged `.flatpak-info` | `flatpak` | the forged one (`org.flatnix.Forged`) |

PipeWire's verdicts in this table were read for roots set up with mounts,
under an earlier and wider filter (the CLI sandbox's `userns` variant). The
same run also built both roots without any mount, with only `unshare -Ur`
and `chroot` into the sandbox's `$XDG_RUNTIME_DIR`: the chrooted process
connected to `pipewire-0`, and on the host `/proc/<pid>/root/.flatpak-info`
(the file PipeWire reads) was missing or was the forged file. PipeWire's
verdict for those connections was not recorded. `nsnomount` allows exactly
these two calls (`vm-userns`), so the same roots can be built under it.

What this means:

- A hidden identity gives the process what PipeWire gives host apps: every
  camera, microphone and screen-cast stream, without a portal dialog.
- A forged app ID is believed. What it is worth depends on the session
  manager. WirePlumber 0.5 (read from its source) gives a direct `flatpak`
  client the same default permissions whatever its ID, and consults the
  camera permission store only for connections the Camera portal opened. A
  session manager or a policy that grants by app ID would hand the forging
  app the permissions of the app it claims to be.

**What was measured: PulseAudio.** `pipewire-pulse` runs the same
`/.flatpak-info` check on each client of the PulseAudio socket. The socket
is bound at `/run/flatpak/pulse/native`, outside the writable runtime
directory, but as described above that does not keep a chrooted process
away from it. `vm-sockets` connects to it from two test apps with the
option, one with `devices=all` and one with `devices=dri`, and from an app
without the option. A process in the sandbox runs `unshare` and `chroot`
into a directory under the sandbox's `$XDG_RUNTIME_DIR` (no mount), keeps
its working directory at `/run/flatpak/pulse` and connects to `native`.
On the host, PipeWire classifies the client. The client then tries to mute
the test's sink (a change to an object that is not its own) and to record
from the sink's monitor:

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
PipeWire object, and any other Flatpak client read and execute permissions
only. That part is read from WirePlumber's source; the mute is the measured
difference.

What this means:

- Hiding or forging gains nothing on this socket. Any client of the
  PulseAudio socket can get full access by declaring itself a sound
  manager: it sets `media.category=Manager` in its client properties when
  it connects. Some Flathub sound mixers do this on purpose, through
  `PULSE_PROP_media.category=Manager` in their profile.
  This holds under Flatpak too, and in flatnix with or without the option.
- Full access here means control over the sound objects of other apps and
  of the system: other apps' streams and volumes, the devices and which
  ones are the defaults. The test measures muting a sink.
- Playing and recording work for every client of the socket, whatever the
  verdict. The test records from a monitor source; a microphone is a source
  of the same kind. The microphone is protected only by not granting the
  socket.

**Flathub's Gecko profiles.** Flathub's Firefox, LibreWolf and Thunderbird
profiles grant neither `xdg-run/pipewire-0` nor `host` nor `host-root`.
Some other Gecko browsers on Flathub do grant `xdg-run/pipewire-0`; with
the option flatnix withholds it
([The PipeWire socket is withheld](#the-pipewire-socket-is-withheld)). So
the PipeWire case does not apply unless you grant the socket back yourself,
or add `host` or `host-root`. They do have `pulseaudio`, where the option
changes nothing measurable (see above), and `wayland`. The Wayland part
does not apply when your compositor supports the security context.

### Cost 3: Spawn requests that would join the app's namespaces are refused

A sub-sandbox with its own user namespace is not affected: this covers
`flatpak-spawn --sandbox` and Spawn without `EXPOSE_PIDS`. It gets
`--disable-userns` and a filter without `userns` or `nsnomount`, as
without the option.

A request to join the app's pid namespace is refused with exit status 125
and an error that names `allowUserNamespaces`. These are `EXPOSE_PIDS`
(zypak) and `SHARE_PIDS` (relaunches such as Steam's pressure-vessel). The
sub-instance would enter the app's user namespace, where user namespaces
cannot be disabled. For this reason `allowUserNamespaces` together with
`chromiumSandbox = "zypak"` is a build error: neither setting wins, and you
choose. An app with the option and Spawn access (`apps.<name>.spawn` or
`spawn.defaultAccess` set to `sandbox` or `all`) builds, because its other
Spawn requests work. The report marks it with `CHECK: Spawn with
allowUserNamespaces: requests that join the app's pid namespace
(EXPOSE_PIDS, SHARE_PIDS, e.g. pressure-vessel) are refused; requests with a
new pid namespace still work`. Steam needs `SHARE_PIDS`, so do not set the
option for Steam.

### Report lines for Gecko apps

The report puts each of these flags on its own line below the app's line.
For a Gecko app without the option:

```text
NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay active inside flatnix; its chroot and user/network/IPC namespaces are unavailable (as on Flathub) unless apps.<name>.allowUserNamespaces is set (docs/apps.md: Firefox-based browsers)
```

With the option, for Flathub's Firefox:

```text
NOTE: Gecko app: its own seccomp-bpf sandbox and file broker stay active inside flatnix, and with allowUserNamespaces also its chroot and user/network/IPC namespaces
CHECK: user namespaces allowed (allowUserNamespaces): more kernel attack surface; set only for apps that build their own sandbox, e.g. Gecko-based browsers; with chroot it can also hide or forge its /.flatpak-info towards services that identify a directly connected client by it (PipeWire and its PulseAudio server, Wayland compositors without the security context), reached through: pulseaudio wayland (only without the security context) (docs/apps.md: Firefox-based browsers)
```

How to read the `CHECK`:

- Every app with the option gets the first part, up to `Gecko-based
  browsers`. It stands for [Cost 1](#cost-1-more-kernel-attack-surface). It
  is correct for any app that builds its own namespace sandbox. If the app
  does not, remove the option.
- The part from `with chroot` on appears only if the app has a grant
  through which it may reach such a service
  ([Cost 2](#cost-2-app-identity-towards-services-that-read-flatpak-info)).
  The list after `reached through:` names those grants, taken from the
  profile:
  - the `pulseaudio` socket. `pipewire-pulse` reads the file too, though
    the option gains an app nothing there;
  - the `wayland` socket, shown as `wayland (only without the security
    context)`. With `wayland.securityContext = "require"` the app never
    gets the plain compositor socket, so the entry is left out;
  - filesystem grants that are, or contain, one of these sockets at its
    default name: `host` and `host-root`, the runtime directory
    (`xdg-run`, `/run/user/<uid>`, `/run`, `/run/user`), PipeWire's
    `pipewire-0` and `pipewire-0-manager`, PulseAudio's `pulse/native`
    (also as `xdg-run/pulse`), a Wayland socket `wayland-*` granted as a
    path (it bypasses the security context, so it counts in every mode),
    and a system-wide PulseAudio at `/run/pulse`.

  Other paths in the runtime directory or under `/run` are not listed.
  Firefox's Flathub profile also grants the Kerberos KCM socket, the udev
  database and speech-dispatcher; none of them holds such a socket.
- flatnix only knows the default socket names. If your host moves a
  socket, for example with `PULSE_SERVER`, a `PIPEWIRE_REMOTE` other than
  `pipewire-0`, or a `WAYLAND_DISPLAY` not named `wayland-*`, a grant of
  that path is not recognised. Check such grants yourself.
- If the list contains `xdg-run/pipewire-0`, the whole runtime directory,
  `host` or `host-root`, the PipeWire case applies. flatnix withholds the
  direct PipeWire sockets when the Flathub or nix-overrides layers grant
  them, so `xdg-run/pipewire-0` appears here only when your own
  `apps.<name>.permissions` grant it. If the list contains `wayland`, check
  that your compositor supports the security context.
- A `NOTE: direct PipeWire socket withheld ...` line means that flatnix
  took the socket away
  ([The PipeWire socket is withheld](#the-pipewire-socket-is-withheld)).

The lines are in `report.txt` of `system.build.flatnixReport` (Home
Manager: `home.flatnixReport`); see
[Reading the report](troubleshooting.md#reading-the-report).

### Evidence

`vm-userns` runs Firefox from the binary cache with the Flathub profile of
`org.mozilla.firefox` and reads `/proc/<pid>/ns/*`, `/proc/<pid>/root` and
`Seccomp_filters` in `/proc/<pid>/status` of every Firefox process. One run
of each follows. Namespace inode numbers differ from run to run and can be
reused between the two runs; only which ones are equal within a run
matters.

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
  namespaces: Flathub's Firefox has `shared=network;ipc`. Without the
  option every content process is in them too.
- `Seccomp_filters` 1 is flatnix's filter. 2 is flatnix's filter plus
  Gecko's own, which content processes load in both runs.
- The root of a chrooted process is a directory in `/proc` of a Gecko
  helper thread that has exited: empty, and nothing can be created in it.
  That is also why `/.flatpak-info` is not there (see
  [Cost 2](#cost-2-app-identity-towards-services-that-read-flatpak-info)).
- The media decoder (RDD) gets its own user and network namespace but
  keeps the browser's IPC namespace. Gecko sets it up that way.
- The pid namespace stays the browser's in both runs.

The seccomp behaviour check (`seccomp-behaviour`) runs 42 probes against
each of the 48 filters. Among them: under `nsnomount.bpf`,
`unshare -Ur chroot / true` works; under `devel-nsnomount.bpf`,
`unshare -Urm mount -t tmpfs none /tmp` is refused.

`vm-userns` also runs a generic test app (nothing Gecko-specific) with the
option. Inside its own new user and mount namespace, `chroot` and `unshare`
of a user and pid namespace work, while `mount` of a tmpfs, `umount2` of
`/proc` and `pivot_root` fail with `EPERM`. The same app without the option
cannot create a user namespace at all (`EPERM`).

For the PipeWire layer, `vm-userns` runs PipeWire in the test user's
session and three generic test apps whose Flathub profiles grant
`xdg-run/pipewire-0`. The opted-in app (a `:ro` grant) has no socket and
`pw-cli` reaches nothing. The same kind of app without the option reaches
PipeWire, and so does an opted-in app whose `apps.<name>.permissions`
grant the socket back read-only. The lib tests `userns-pipewire-withheld`,
`userns-pipewire-control`, `userns-pipewire-regrant` and
`userns-pipewire-report` check the profile, the manifest and the report.

## Chromium and Electron apps

Chromium-family browsers and Electron apps have a sandbox of their own.
Inside flatnix they cannot create user namespaces and there is no setuid
helper, so Chromium's sandbox cannot start by itself.
`security.flatnix.chromiumSandbox.browsers` and
`security.flatnix.chromiumSandbox.electron`, and per app
`apps.<name>.chromiumSandbox`, choose what happens
([`spawn.md`](spawn.md) §6).

- **`zypak`.** The default for both when Spawn is available
  (`spawn.available`). Spawn is on by default, but off next to
  `services.flatpak.enable` unless `spawn.interceptFlatpakPortal` is set.
  The app is wrapped and keeps Chromium's sandbox. flatnix starts it through
  zypak, which runs every sandboxed child process (renderers, sandboxed
  utilities) in a Spawn sub-sandbox: its own pid and network namespace, no
  home directory, no app data, no D-Bus, and Chromium's seccomp-bpf filter
  on top of flatnix's. `chrome://sandbox` says "You are adequately
  sandboxed". Electron windows that the app itself creates with
  `webPreferences.sandbox = false` (for example Signal's main window) stay
  unsandboxed by Chromium, as they are on the host. They are still inside
  the flatnix sandbox.

- **`disabled`.** The default for Electron apps without Spawn. The app is
  wrapped, and Chromium's sandbox is switched off
  (`ELECTRON_DISABLE_SANDBOX=1` for Electron apps, `--no-sandbox` for
  browsers). Renderers are then isolated only by the flatnix sandbox around
  the whole app. The report marks them `CHECK: Chromium's own sandbox is
  DISABLED`.

- **`unsandboxed-app`.** The default for browsers without Spawn. The package
  is not wrapped at all (reason `chromium-own-sandbox`), so Chromium's
  sandbox works as on any desktop, but the browser has your whole home
  directory and session. The report marks it with a `CHECK`. The detection
  signal is declared by the package and easy to forge, so any package can
  claim to be such a browser and stay unwrapped. Set
  `chromiumSandbox.browsers = "disabled"` to keep every detected browser
  wrapped (fail-closed) when Spawn is not available.

`zypak` needs Spawn; without it, choosing `zypak` is an evaluation error.
When Spawn is off, the report and the Spawn-off warning say which apps this
affects. Standalone Home Manager builds in zypak mode and, if activation
finds a host Flatpak's portal, warns that those apps cannot start their
sandboxed child processes.

Detection uses no package or program names. An app is a Chromium browser
or an Electron app when its Flathub base is
`org.chromium.Chromium.BaseApp` or `org.electronjs.Electron2.BaseApp`, or
when a program it runs carries Chromium's setuid-sandbox host code, found
by the names that code reads. It is an Electron app if that program also
reads `ELECTRON_DISABLE_SANDBOX` ([`spawn.md`](spawn.md) §6.5).

Not affected:

- Qt WebEngine apps: there is no setuid helper to stand in for.
- Firefox and other Gecko apps: they stay wrapped, and their own
  seccomp-bpf sandbox and file broker keep working inside flatnix (the
  report adds a `NOTE`). Their namespaces and `chroot` need
  `apps.<name>.allowUserNamespaces`
  ([Firefox-based browsers](#firefox-based-browsers)).

[Security trade-offs 3.4](security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)
has the risks of each mode.

## Steam

With `programs.steam.enable`, Steam runs sandboxed as
`com.valvesoftware.Steam` with Flathub's permissions: all devices (for
controllers; the host still needs `hardware.steam-hardware`, which
`programs.steam` enables), `/mnt`, `/media` and `/run/media` for extra
libraries, the network, X11, Wayland and sound. It needs two settings:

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
  check. flatnix allows relaunches only per app ([The Spawn
  portal](configuration.md#the-spawn-portal)). Without the setting, Steam's
  `steam-runtime-check-requirements` fails: with the default access `none`
  the D-Bus proxy refuses its Spawn calls with
  `org.freedesktop.DBus.Error.AccessDenied`, and Steam's first start stops
  at a dialog saying that it "requires a working D-Bus session bus and
  flatpak-portal service". Evaluation warns about this beforehand: the
  warning about multi-arch FHS environments with Spawn access `none` names
  `steam` until `apps.steam.spawn` is set. The report marks Steam with
  `NOTE: Spawn access all (apps.<name>.spawn)`, as every app with `all`:
  a relaunch can use a `/usr` of the caller's choosing. That line is
  expected for Steam.

- **`x11 = "flatpak"`.** Flathub grants Steam both `wayland` and `x11`, so
  the default X11 policy (`wayland-preferred`) withholds X11 from it on a
  Wayland session. The Steam client is an X11 program. Without the setting
  its start-up check stops with "requires a correctly-configured desktop
  session, which must provide the DISPLAY environment variable". The report
  marks Steam with `CHECK: X11 removed (wayland-preferred): no Wayland
  window code found, but no X11-only evidence either`.
  The global `fhs.x11 = "declared"` gives Steam its declared X11 as well,
  together with every other FHS app that declares X11
  ([`buildFHSEnv` packages](#buildfhsenv-packages)); the per-app setting
  keeps the change to Steam.

`apps.steam.spawn = "all"` needs Spawn to be available
(`security.flatnix.spawn.available`, shown in the Spawn line at the top of the
report). It is by default, but not next to `services.flatpak.enable`; there,
set `security.flatnix.spawn.interceptFlatpakPortal = true;` (standalone
Home Manager with a host Flatpak also needs `spawn.realFlatpak`). After
turning Spawn on, run `systemctl --user restart flatpak-portal` (or
`flatnix-flatpak-portal`) once.

Without Spawn, Steam is still sandboxed: flatnix never unwraps it for that.
But every Spawn call of Steam fails. pressure-vessel cannot start games on
the Steam Linux Runtime, which is every Proton game, and Steam's start-up
check fails as it does without `spawn = "all"`. That check is expected to
stop Steam with its error message before the client starts; no test covers
this case. The report marks Steam with a `CHECK`.

Steam's data lives in `~/.var/app/com.valvesoftware.Steam`, shared with a
Flathub Steam of the same app ID. Libraries on `/mnt`, `/media` and
`/run/media` are visible and writable. A library under your home is not
visible until you move it or grant its folder:

```nix
security.flatnix.apps.steam.permissions = [ "--filesystem=~/.local/share/Steam/steamapps" ];
```

A library holds programs: games, Proton, the Steam Linux Runtime and the
Wine prefixes, which the sandboxed Steam installs and updates. Share a
library only if no unsandboxed Steam uses it and you do not start programs
from it with `steam-run`; otherwise the sandbox can change programs that
then run outside it. That holds for a library on `/mnt` or `/media` too:
remove that grant (`--nofilesystem=/mnt`) if an unsandboxed Steam keeps
its library there. The `steamapps` grant above has less risk than a grant
of the whole `~/.local/share/Steam`, which also holds the host's Steam
client, but it is safe only for a library no unsandboxed Steam uses. Using
a host library through the `steamapps` grant is not tested.

Besides the two settings, Flathub's entry gives Steam the `devel` and
`multiarch` seccomp features, all devices, SysV IPC shared with the host
and several D-Bus names. `steam-run`, which `programs.steam` also
installs, stays unsandboxed (a built-in exclude).

More than one game per Steam session needs bubblewrap 0.12 or later
(nixpkgs 26.05 and newer): each game container then gets its own loader
cache. With an older bubblewrap, `flatnix-run` warns and only the first
game starts ([`spawn.md`](spawn.md) §5.12 A).

Offline, only Steam's bootstrap is tested (`vm-steam-fhs`). Before relying
on the sandboxed Steam, go through the
[manual checklist](../tests/vm/README.md#steam-manual-checklist). `exclude = [ "steam" ]`
restores the unsandboxed Steam.

[Security trade-offs 7.2](security-tradeoffs/07-fhs-mode-and-steam.md#72-steam) has the risks.

### Gamescope

A launch option `gamescope -- %command%` works: the game's container takes
gamescope's `DISPLAY` and `WAYLAND_DISPLAY` from its caller and reaches
gamescope's Xwayland through the shared network namespace (Flathub's
`--share=network`; [`spawn.md`](spawn.md) §5.12).

To run gamescope inside Steam's sandbox, nested in your Wayland session,
add it to Steam's FHS environment and start a game with the launch option
`gamescope <options> -- %command%`:

```nix
programs.steam.extraPackages = [ pkgs.gamescope ];
```

Gamescope is then a Wayland client of your compositor like any window, and
the game runs on gamescope's own Xwayland inside the same sandbox.
Flathub's Steam does the same: its gamescope extension runs inside the
Flatpak sandbox. No VM test covers this, because it needs a real GPU.

`programs.gamescope.capSysNice` does not apply there. The capability is on
a wrapper in `/run/wrappers`, which the sandbox neither contains nor could
use (no new privileges), so gamescope runs without raising its own
priority.

Nested gamescope does not need your compositor's IPC socket, and flatnix
adds none for it. Do not grant one (`$NIRI_SOCKET`, `$SWAYSOCK`, Hyprland's
sockets below `$XDG_RUNTIME_DIR/hypr`). Their commands include starting
programs (`niri msg action spawn`, `swaymsg exec`, `hyprctl dispatch
exec`), which the compositor runs outside any sandbox with your full
rights. An app that can reach such a socket can leave the sandbox, also
through a read-only grant, because `connect()` works on a read-only bind.
flatnix does not refuse such a grant: an `xdg-run/<x>` grant from Flathub
is applied as it is, and one you add (`apps.<name>.permissions`,
`extraBinds`) is applied and marked in the report (see
[Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs)).

### Gamescope session

A gamescope login session (`programs.steam.gamescopeSession.enable`) is
something else. The display manager starts nixpkgs' `steam-gamescope`
script by its store path, unsandboxed, and its gamescope is the session's
compositor, unsandboxed like any compositor. The script starts `steam` by
name from the session's `PATH`. In the nixpkgs flatnix is tested with, that
is the flatnix wrapper when `programs.steam` is sandboxed, but no VM test
covers this session. Check with `flatpak ps` (flatnix instances are listed)
whether Steam runs sandboxed there, and treat everything else that session
starts as unsandboxed.

## `buildFHSEnv` packages

`buildFHSEnv` packages, such as `steam-run`, normally run their own
bubblewrap script, which cannot work inside flatnix. In FHS mode
(`fhs.enable`, on by default) flatnix instead builds the package's FHS root
inside its own sandbox.

- Multi-arch roots get the `multiarch` seccomp filter, so 32-bit programs
  run (tested with a 32-bit program in `vm-fhs-env`). As in Flatpak, that
  filter does not filter socket families: `AF_ALG`, `AF_VSOCK`,
  `AF_PACKET` and others reach the kernel ([`seccomp/README.md`](../seccomp/README.md)).
  Here the package's metadata turns the filter on, so the report says
  `CHECK`. `apps.<name>.permissions = [ "--disallow=multiarch" ]` removes
  it.
- The same `CHECK` appears for any app whose profile turns the filter on,
  FHS or not, and names the layer that granted it. A nixpkgs package
  matched to a Flathub entry that declares `multiarch` (Steam, Lutris,
  RetroArch, PeaZip and others) gets the filter from Flathub, although
  the nixpkgs build may be 64-bit only
  ([Security trade-offs 1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)).
- The package's own bubblewrap options (`extraBwrapArgs`,
  `extraPreBwrapCmds`) are not applied: a package does not pick its own
  sandbox grants. The report lists every one with a `CHECK`, and
  `apps.<name>.extraBinds` or `permissions` grant what is needed.
- The package's `unshare*`, `privateTmp`, `dieWithParent` and
  `chdirToPwd` settings are not read: flatnix's own namespaces, per-app
  `/tmp` and working-directory rules apply, and the network comes from the
  app's profile.
- Each launcher of a package runs its own `runScript`. One whose program
  cannot be told apart fails the build. The package's desktop entries,
  D-Bus services and user units may name a launcher by its bare name or by
  its absolute path (`$out/bin/<name>`); both run the launcher's
  `runScript` inside the sandbox.

- Under the default X11 policy (`wayland-preferred`), an FHS app that
  declares Wayland and X11 keeps X11 only when the build shows that it is
  an X11-only client. Much of what an FHS app runs is downloaded at run
  time, so that proof is often impossible, and such an app may show no
  window on a Wayland session. `apps.<name>.x11 = "flatpak"` gives one app
  its X11 back. `fhs.x11 = "declared"` (off by default) does the same for
  every FHS app that declares X11; it never adds X11 to an app that did not
  declare it, and the report marks each such app with
  `NOTE: X11 kept (fhs.x11 = declared)`
  ([Security trade-offs 2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11)).

The other game launchers stay in the built-in excludes until each has its
own VM test; `extraPackagesToWrap` sandboxes one anyway.

If one FHS package does not work in FHS mode, add only that package to
`security.flatnix.exclude`. `fhs.enable = false` passes every FHS package
through unsandboxed, Steam included; the modules then warn at evaluation
and name each one in `environment.systemPackages`,
`users.users.*.packages` and `home.packages`.

[Security trade-offs 7.1](security-tradeoffs/07-fhs-mode-and-steam.md#71-fhs-packages-their-own-sandbox-options-are-not-applied)
and [1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)
have the risks.

## 32-bit programs outside FHS mode

Outside FHS mode, an app gets the `multiarch` seccomp filter only from its
Flathub metadata, from flatnix's own overrides
(`lib/data/nix-overrides.json`) or from your `permissions`. Without that
filter, seccomp kills a 32-bit program at its first system call, and the
program dies with `Bad system call`.

The build looks for dynamically linked 32-bit programs in what each app
runs: its programs, the programs their wrappers start, and the ELF files
of those programs' own packages. It counts only programs whose loader is
in the Nix store: a prebuilt program that expects `/lib/ld-linux.so.2`
cannot start outside FHS mode at all, with or without the filter. If it
finds some and the profile has no multiarch grant, the report says
`CHECK: <path> is a 32-bit program; without multiarch seccomp kills it
(Bad system call)` for each of them, up to eight. If the grant only holds
under a condition (`--allow-if=multiarch:<condition>`), the `CHECK` says
`multiarch is granted only if <condition>` instead. flatnix never adds
the grant itself. If those programs must run, grant it:

```nix
security.flatnix.apps.<name>.permissions = [ "--allow=multiarch" ];
```

The grant also turns off socket-family filtering and allows `modify_ldt`,
as in Flatpak. If no `CHECK` appears, that proves nothing: game launchers
and Wine front ends download their 32-bit code at run time, so the build
never says that a package needs no multiarch grant.
[Security trade-offs 1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)
has the details.

## Apps that need X11

Under Flatpak, an app that declares `wayland` and `x11` without
`fallback-x11` gets X11 even on a Wayland session. The default X11 policy,
`x11 = "wayland-preferred"`, rewrites exactly that: the app's `x11` grant
becomes `fallback-x11`, so it gets X11 only on a session without Wayland.

Only an app the build can show to be an X11-only client keeps its X11
([`wayland-only.md` 2.6](wayland-only.md#26-x11-client-detection)). That
covers X11-only programs such as xterm, st, feh and emacs' Lucid build. The
report then says
`NOTE: X11 kept: <program> uses X11 (imports <symbol>) and has no Wayland client code`.
So does an app whose wrapper, desktop entry `Exec` line or own environment
sets a toolkit's backend variable to X11 only (`SDL_VIDEODRIVER=x11`,
`GDK_BACKEND=x11`, `QT_QPA_PLATFORM=xcb`,
`ELECTRON_OZONE_PLATFORM_HINT=x11`), such as nixpkgs' ppsspp. The report
then says `NOTE: X11 kept: <wrapper> sets <NAME>=<value>, which selects
X11 whatever Wayland code the app has`.

Every other app that needs X11 has no window on a Wayland session until you
set:

```nix
security.flatnix.apps.<name>.x11 = "flatpak";
```

This applies to:

- apps whose X11 use the detection cannot see or tell apart: Python apps
  with Tk or another X11-only toolkit, the Steam client (which an FHS script
  starts by name), Java apps, and tigervnc's viewer. Java apps lose X11
  because nixpkgs' OpenJDK links GTK 3, and Temurin's wrapper puts it on
  `LD_LIBRARY_PATH`, which brings GTK's Wayland code along;
- apps whose search a bound cut short;
- apps whose toolkit has a Wayland backend that they do not use. They pick
  X11 in code, with a default only (`--set-default GDK_BACKEND x11`, which
  a value in your session overrides), or through `bwrap --setenv` inside a
  buildFHSEnv, or they link a library whose package ships a Wayland window
  backend they do not use.

Zoom (`zoom-us`, `us.zoom.Zoom`) is an example of the last kind. It ships
Qt's Wayland platform plugin, but its launcher picks Qt's `xcb` platform
in its own code, so on a Wayland session it runs only through Xwayland.
Nothing the build can read shows that choice. Under the default policy
Zoom gets no X11, its main process crashes, and the launcher exits with
status 0 before any window appears. To run it, give it back the X11 it
declares:

```nix
security.flatnix.apps.zoom.x11 = "flatpak";
```

The key is the package name, `zoom` (`lib.getName` of `zoom-us`); a
package-name key rebuilds only that wrapper, while an app-ID key such as
`"us.zoom.Zoom"` works too but rebuilds every wrapper
([Per-app overrides](configuration.md#per-app-overrides)). Zoom then keeps
X11 exactly as Flathub grants it, with the X11 risks of
[Security trade-offs 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence).

`fhs.x11 = "declared"` also gives Zoom its X11, because the nixpkgs
package is a `buildFHSEnv` package, but it is the broader option: it gives
the declared X11 back to every FHS-mode app, not only Zoom
([Security trade-offs 2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11)).

The regular app matrix runs Zoom only with the defaults, where it exits
before a window. A separate, targeted matrix run with
`fhs.x11 = "declared"` opened its window through Xwayland (WARN). That
option writes the same `x11 = "flatpak"` into the profile as the per-app
setting, but the per-app setting itself has not been run with Zoom.

The detection reads only what is in the Nix store when the wrapper is
built. A toolkit or native library that an app downloads at run time (for
example a game launcher that fetches LWJGL and its GLFW natives for each
game version, or a client that updates itself) is invisible to it. Such an
app is judged by what it ships and usually loses X11. If the downloaded part
needs X11, set `apps.<name>.x11 = "flatpak"`. For apps in FHS mode, which
are mostly of this kind, `fhs.x11 = "declared"` keeps the declared X11 of
all of them at once
([Security trade-offs 2.4](security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11)).

The report marks each rewritten app with a `CHECK`: `x11 -> fallback-x11`,
or `X11 removed` when the build found neither Wayland window code nor
X11-only evidence. `apps.<name>.x11 = "flatpak"` gives the app its X11
back.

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
sockets, not off TCP. An X server that listens on TCP stays reachable for
every app with `--share=network`, under `x11 = "deny"` as well. Examples are
Xorg or Xwayland with `-listen tcp`, `ssh -X` or `-Y` forwarding on
`localhost:60<n>`, and a remote display. Landlock cannot reasonably filter
TCP ports here.

The X server still asks for its cookie. So this is full X11 access only for
an app that can also read the X authority file: one with
`--filesystem=home` or `host` (`~/.Xauthority`, or wherever `$XAUTHORITY`
points below the home directory), or with an X server that accepts clients
without a cookie (`xhost +`, `-ac`). The report marks such apps
`NOTE: X11 withheld, but network + home access`.

The build cannot see whether an X server listens on TCP, but the launcher
can. At start it warns when the app has the network, is not granted X11,
and something listens on TCP ports 6000 to 6063:

```
flatnix-run: warning: X11 is not granted (x11 = deny), but an X server listens on TCP 0.0.0.0:6006, [::]:6006 (display :6); this app shares the host network and can reach it, and with home access it can read the X authority cookie (docs/security-tradeoffs.md 2.2)
```

If display n has no local socket and `$DISPLAY` does not name it, the
listener may be something else (TensorBoard uses 6006), and the warning
says "a service listens on TCP …; if it is an X server, …". The check runs
once at start and cannot see X servers on other hosts. A cli sandbox prints
the warning once per login session for the same listeners.

The NixOS module warns at evaluation when a host option opens such a
listener: `services.openssh.settings.X11Forwarding = true` (sshd listens on
`127.0.0.1:6010` and up during forwarded sessions and exposes the connecting
client's display on this host), or `-listen tcp` in
`services.xserver.displayManager.xserverArgs` that no later `-nolisten tcp`
turns off. NixOS adds its own `-nolisten tcp` after the user's arguments
unless `services.xserver.enableTCP = true`, so Xorg listens on TCP only
with both. `enableTCP` alone, `-listen tcp` alone and `ssh -X` as a client
open no listener here and do not warn.
`security.flatnix.warnHostX11Exposure = false` silences the warning. Home
Manager cannot see these host options.

On a host that must not expose X11, do not let the X server listen on TCP
(the default of current Xorg and Xwayland) and do not forward X11 over ssh.
Otherwise narrow the app's home access or its network.
[Security trade-offs 2.2](security-tradeoffs/02-display.md#22-x11-over-tcp) has the
full entry.

## Apps already sandboxed by another tool

A package that nixpak or a similar tool already wraps starts its own
bubblewrap from its desktop entries. flatnix still sandboxes it, and that
inner bubblewrap cannot start inside flatnix's sandbox, so the app fails at
start. The wrapper's build prints a warning, and the report marks the app with
`CHECK: starts another tool's bubblewrap sandbox`. flatnix never leaves
such a package unsandboxed on its own, because any package could start a
loose bubblewrap to opt out.

Choose one sandbox per app: install the plain package and let flatnix wrap
it, or set `apps.<name>.enable = false` to keep only the other tool's
sandbox. [Do not stack the two sandboxes](migrating.md#do-not-stack-the-two-sandboxes)
has the details, and
[Security trade-offs 7.3](security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper)
the risks.

## When the nixpkgs package itself fails

flatnix sandboxes the package that nixpkgs builds; it does not repair it.
A package that fails without flatnix fails with it too, and a package
that is not in the binary cache may not build at the nixpkgs revision you
use. Nothing in flatnix's configuration changes either case.

The app matrix records such apps as `not-flatnix` in
[`tests/apps/expected.json`](../tests/apps/expected.json): after a failed
start it runs the package's own command without flatnix (the control
run), and the category says the failure is the package's. At the time of
writing two of the tested apps are in that state:

- Warehouse exits at start with `ModuleNotFoundError: No module named
  'gi'`, with and without flatnix, at the nixpkgs revision of flatnix's
  `flake.lock` and on nixos-unstable alike: PyGObject is missing from the
  Python environment of its nixpkgs package. This needs a fix in nixpkgs.
- chiaki-ng is not in the binary cache at the nixpkgs revision of
  flatnix's `flake.lock`, and its build fails there in a C library it
  bundles. On a newer nixos-unstable it builds and passes the matrix, so
  it should clear with the next `flake.lock` update.

To tell such a failure from one that flatnix causes:

- Read the app's own lines on stderr, above flatnix-run's. After a failed
  start flatnix-run prints a guess at the cause from the exit status and
  the app's grants ([When an app fails at
  start](troubleshooting.md#when-an-app-fails-at-start)). The guess can
  name a cause, such as a missing X11 display, that has nothing to do
  with the app's own error, for example a Python `ModuleNotFoundError`.
- Start the package's program once without flatnix, for example with
  `nix run github:NixOS/nixpkgs/<rev>#<attribute>`, where `<rev>` is the
  nixpkgs revision your system is built from (its `flake.lock`). That run
  is not sandboxed, so do it only with a package you would trust
  unsandboxed. If it fails the same way, report the bug to nixpkgs, not
  to flatnix.
- A package missing from the binary cache shows during the system build,
  not at start: the build compiles it, and a build failure stops the
  switch. Take that package from another nixpkgs revision, or leave it
  out until nixpkgs fixes it.
