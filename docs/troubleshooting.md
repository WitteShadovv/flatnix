# Troubleshooting

Read this page when an app does not start, cannot see a file or a device,
or behaves differently from its Flatpak, or when you want to know what
flatnix did with a package. Start with `flatnix doctor`, which checks the
host, then the report: it names most problems and the option that fixes
each one.

- [Run flatnix doctor first](#run-flatnix-doctor-first): the host checks
- [When an app misbehaves](#when-an-app-misbehaves): common symptoms and
  their fixes, refused bus names, services an app links
- [An `apps` or `exclude` entry matches no installed package](#an-apps-or-exclude-entry-matches-no-installed-package)
- [When an app fails at start](#when-an-app-fails-at-start): the hint
  the launcher prints, the log it keeps and the notices it shows
- [When the configuration does not build](#when-the-configuration-does-not-build):
  two packages with one app ID
- [Reading the report](#reading-the-report): every line of the report and
  what to do about it
- [Debugging commands](#debugging-commands)
- [Inspecting the effective permissions](#inspecting-the-effective-permissions)
- [Exit codes](#exit-codes)
- [Comparing with Flatpak](#comparing-with-flatpak)

## Run flatnix doctor first

`flatnix doctor` checks the host for what flatnix needs. Run it in your
desktop session, from a terminal, as the user whose apps misbehave:

```sh
flatnix doctor
```

It prints one line per item, `PASS`, `WARN`, `FAIL` or `SKIP`, and below each
`WARN` and `FAIL` the fix. It exits 1 when an item fails, else 0. It only
reads: sysctls and `/proc`, the security modules' files in `/sys`, the
session bus's list of names, the compositor's list of globals, the portal
configuration files and the installed report and permission manifests. It changes nothing and starts no
app. The one thing it runs is a probe for user namespaces: a child process
creates a user namespace, makes its mounts private, as bwrap does, and
exits.

```text
PASS  user namespaces: unprivileged user namespaces work
PASS  Landlock: ABI 7 (abstract-socket and signal scoping available)
PASS  xdg-desktop-portal: org.freedesktop.portal.Desktop is running
PASS  portal backend: /etc/xdg/xdg-desktop-portal/portals.conf for sway: default=gtk (installed: gtk)
WARN  Wayland security context: the compositor has no wp_security_context_manager_v1; apps get the raw socket, with zwlr_screencopy_manager_v1
      fix: use a compositor that implements wp_security_context_v1; security.flatnix.wayland.securityContext = "require" ...
...
```

| Item | Checks | `FAIL` or `WARN` means |
|---|---|---|
| `user namespaces` | A child process can create a user namespace and mount in it; the sysctls `user.max_user_namespaces`, `kernel.unprivileged_userns_clone` and `kernel.apparmor_restrict_unprivileged_userns`. | `FAIL`: bwrap cannot build a sandbox, so no app starts. `WARN`: AppArmor restricts user namespaces; apps start only if the store `bwrap` has an AppArmor profile that allows them ([trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)). |
| `Landlock` | The kernel's Landlock ABI, and `landlock` in the LSM list (`/sys/kernel/security/lsm`). | `WARN`: no abstract-socket and signal scoping, as under Flatpak ([trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)). The line says whether the kernel is older than 6.12, Landlock is left out of `lsm=`, or the syscalls are missing. |
| `Linux security modules` | The active LSMs (`/sys/kernel/security/lsm`), SELinux's mode (`/sys/fs/selinux/enforce`), the SELinux context `flatnix doctor` runs in (`/proc/self/attr/current`), and whether AppArmor is active and confines it. `SKIP` when none of these can be read. | `WARN`: SELinux is enforcing and your login runs in a confined domain, such as `staff_t` or `user_t`, so the policy may refuse steps of the sandbox ([SELinux and AppArmor](#selinux-and-apparmor)). |
| `xdg-desktop-portal` | `org.freedesktop.portal.Desktop` has an owner on the session bus, or can be activated. | `FAIL`: no portal, so no file chooser and no document portal; apps on the strict profile cannot open files. |
| `portal backend` | A `.portal` file is installed, and `<desktop>-portals.conf` or `portals.conf` names an installed default for `$XDG_CURRENT_DESKTOP` (or a backend lists the desktop in `UseIn=`). | `FAIL`: no backend. `WARN`: the configured default is not installed, or nothing picks a backend for your desktop. |
| `Wayland security context` | The compositor offers `wp_security_context_manager_v1`. `SKIP` outside a Wayland session. | `WARN`: apps get the raw Wayland socket; the line lists the privileged globals it offers, such as screen capture ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)). |
| `PipeWire socket`, `PulseAudio socket` | `$XDG_RUNTIME_DIR/pipewire-0` (or `$PIPEWIRE_REMOTE`) and `$XDG_RUNTIME_DIR/pulse/native` (or a `unix:` `$PULSE_SERVER`) are sockets. | `WARN`: no screen casting or camera through the portals, or no sound. |
| `X server on TCP` | A listener on ports 6000 to 6063 in `/proc/net/tcp` and `tcp6`. | `WARN`: every app with the network can reach that X server, whatever its `x11` policy ([X11 over TCP](apps.md#x11-over-tcp)). |
| `Flathub database` | The generation date of the database in the installed permission manifests (`/etc/flatnix/permissions.json`, the Home Manager generation's `flatnix-permissions.json`), else in the report. | `WARN`: older than `databaseMaxAgeDays` as the installed report records it, or 90 days (its default) without a report. `PASS` with no limit when it is `null`; `SKIP` for a custom database without a generation date ([Database age](updates.md#1-database-age)). |
| `Spawn portal` | The `spawn` field of the installed report (`yielded`: flatnix gave way to Flatpak). | `WARN`: `services.flatpak.enable` is on next to flatnix and nothing was chosen, so Spawn is off for flatnix apps ([Next to a real Flatpak](configuration.md#next-to-a-real-flatpak)). Spawn turned off with `spawn.enable = false` passes. |
| `desktop components` | The installed reports' desktop components (`sandboxedComponents` and `unsandboxedComponents`, Home Manager sections included). `SKIP` without a report. | `WARN`: detected components are sandboxed (the default) and may not work; the fix names the `exclude` entry that runs one you trust unsandboxed. Or `desktopComponents = "unsandboxed"` leaves them unwrapped, which any package can claim ([trade-off 5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals)). |
| `runtime override files` | Override files (`global`, `<appId>`) in `$XDG_DATA_HOME/flatnix/overrides`, or `~/.local/share/flatnix/overrides` below a `$HOME` other than your home directory in the user database (passwd). flatnix up to 0.3.1 read them there; it now reads only `<passwd home>/.local/share/flatnix/overrides`. | `WARN`: such files exist and are ignored, so an override there that restricts an app no longer applies; a launch says so only on stderr. Check that you wrote each file, then move it to the directory named ([trade-off 4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)). Only apps with `runtimeOverrides = true` read override files. |
| `unsandboxed copies` | The same as `flatnix check`. | `FAIL`: an unsandboxed copy of a sandboxed app or cli tool comes first on `PATH`, in `XDG_DATA_DIRS` or among the session D-Bus services, for example from `nix profile install`. `flatnix check` lists every copy. |

After the items, `flatnix doctor` lists the apps that failed to start
recently, newest first: each with the launcher's one-line advice, or how
it ended when there is none, and the path of the
[launcher log of that start](#the-launcher-log-of-a-failed-start). It
shows the last failed start of each app since you logged in and nothing
when there was none:

```text
Recent failed starts (the launcher's log of each app's last failed start; `journalctl -t flatnix-run` has the rest):
  org.example.Game, 2 min ago: try apps.<name>.permissions = [ "--allow=multiarch" ] if that program must run
      log: /run/user/1000/.flatnix/last-failure/org.example.Game.log
```

`SKIP` means the item does not apply here: no Wayland session, or no
flatnix report or manifest installed (a machine where only a cli sandbox or
a single `wrapPackage` is used).

What it does not check: GPU drivers ([FAQ](faq.md)), the apps' own
permissions (the report and `flatnix info --show-permissions`), and whether
a standalone Home Manager's Spawn portal gave way to a host Flatpak portal
at activation (the activation's warning says so).

## When an app misbehaves

1. Find the app's package in the report (`flatnix report`) and read its
   `CHECK` lines: each names the option that fixes it
   ([Reading the report](#reading-the-report)).
2. Grant one permission at a time with `apps.<name>.permissions`, and
   rebuild.
3. If that does not help, set `apps.<name>.enable = false` to confirm that
   the sandbox is the cause.
4. Run the app from a terminal with `FLATNIX_DEBUG=1` to see what the
   launcher does ([Debugging commands](#debugging-commands)).

Common symptoms and the grant that usually fixes them:

| Symptom | Grant or fix |
|---|---|
| A file you name on the command line is not found | `--filesystem=<dir>`, or open the file through the app's desktop entry or its file chooser. The `bin/` wrappers pass arguments unchanged; only desktop entries forward files through the document portal. |
| The app has no network, no sound and no host files, and the report says `CHECK: unknown app sandboxed with the strict profile` | flatnix did not find its Flathub entry. Set `apps.<name>.appId` to its Flathub ID if it has one, or grant what it needs with `apps.<name>.permissions`. |
| No network | `--share=network` |
| No sound | `--socket=pulseaudio` |
| No tray icon, or a missing D-Bus service | Run the app with `FLATNIX_AUDIT=1` ([Audit mode](#audit-mode)), or find the name with `FLATNIX_LOG_DBUS=session <app>`, then `--talk-name=<name>`. For an app you start from a menu, `apps.<name>.notifyBlocked = true` shows the refused name and the line to add as a desktop notification ([configuration.md](configuration.md#notifications-for-refused-d-bus-names)). |
| Cannot save to `~/Downloads` | `--filesystem=xdg-download` |
| `warning: a Wayland compositor is running (wayland-1) but WAYLAND_DISPLAY is not set in this launch environment, so the app gets X11 instead of Wayland` | The app was started from an environment (often the D-Bus or systemd activation environment) without the session's `WAYLAND_DISPLAY`. Run `systemctl --user import-environment WAYLAND_DISPLAY` and `dbus-update-activation-environment --systemd WAYLAND_DISPLAY` from the compositor's start-up. On an X11 session started with `startx` while a second Wayland compositor runs, set `XDG_SESSION_TYPE=x11` in that session instead ([trade-off 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)). |
| `warning: allowUserNamespaces: the compositor has no Wayland security context; ...` | The app has `allowUserNamespaces` and runs on the raw Wayland socket. Use a compositor with `wp_security_context_v1`, set `wayland.securityContext = "require"` if every session you use supports it, or accept the risk ([trade-off 1.1](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)). |
| The app fails at start with a bubblewrap or namespace error, and the report says `CHECK: starts another tool's bubblewrap sandbox` | The package is already wrapped by nixpak or a similar tool. Install the plain package instead ([Do not stack the two sandboxes](migrating.md#do-not-stack-the-two-sandboxes)). |
| `org.freedesktop.DBus.Error.AccessDenied` for `org.freedesktop.portal.Flatpak.Spawn`, or a message that the Flatpak portal refused to spawn | The app has Spawn access `none`, the default. Set `apps.<name>.spawn = "sandbox"` for sub-sandboxes (`flatpak-spawn --sandbox`), or `"all"` if it relaunches itself, as Steam does ([The Spawn portal](configuration.md#the-spawn-portal)). |
| The app stops at its first start with its own error that it needs "a working D-Bus session bus and flatpak-portal service" (Steam), or that `flatpak-spawn` does not work | The same cause: the app checks Spawn at start-up and gets Spawn access `none`. For Steam set `apps.steam.spawn = "all"` ([Steam](apps.md#steam)). The evaluation warning about multi-arch FHS environments with Spawn access `none` names such apps before the first start. If Spawn is off (`spawn.available = false`), turn it on first ([spawn.md §2.4](spawn.md#24-mode-a-next-to-a-system-flatpak)). |
| `warning: the D-Bus proxy exited while the app is running; the app has lost its bus connections (...)` | The process that filters the app's D-Bus traffic died (a crash, the out-of-memory killer, or a SIGKILL). The app keeps running without D-Bus, and nothing gives it the host's bus instead ([architecture.md §6.7](architecture.md#67-d-bus-proxy)). Restart the app to get its buses back. The same line is in the journal: `journalctl -t flatnix-run -t flatnix-spawn` (`flatnix-spawn` logs it for an app relaunched through Spawn). If it happens again without anyone killing the proxy, run `journalctl -b` for a crash or an out-of-memory kill of `xdg-dbus-proxy` and include it in a bug report. |

If none of this helps, open an issue with the
[bug report template](../.github/ISSUE_TEMPLATE/bug_report.md).

A single-instance app, such as Firefox, that is already running receives a
new launch's arguments over D-Bus. The new launch then exits 0 at once
while the first instance keeps running, as with Flatpak.

### An app fails when it asks for a bus name

On the session bus, an app may own the names under its app ID
(`<appId>.*`), its MPRIS name (`org.mpris.MediaPlayer2.<appId>.*`) and the
names its permissions grant with `--own-name`. The D-Bus proxy refuses a
request for any other name, exactly as under Flatpak:

- `org.freedesktop.DBus.Error.ServiceUnknown` if the app may not see the
  name (`NameHasNoOwner` for a call that may not start a service). The
  proxy hides the name and answers as if the bus had no such service.
- `org.freedesktop.DBus.Error.AccessDenied` if the app may see or talk to
  the name.

An app that does not handle the error can exit at startup. Tray icons are
the usual case. KDE's StatusNotifierItem specification names a tray item
`org.kde.StatusNotifierItem-<pid>-<n>`, and some apps put their own name in
place of the PID. Such an app often fails only when a tray is running,
because it first checks for a StatusNotifierWatcher on the bus. Flathub
builds of these apps either grant the name or are patched to use a name
under the app ID.

Some Flathub entries grant the tray with `--own-name=org.kde.*`. flatnix
does not take that grant, because `org.kde.*` covers KWin and Plasma, but
keeps the tray names it covers: `org.kde.StatusNotifierWatcher` (talk) and
`org.kde.StatusNotifierItem-2-1` to `org.kde.StatusNotifierItem-2-4`
(own). The report lists them. A tray item that a second process of the app
registers carries that process's PID and is still refused; grant its exact
name as below.

To find the name, run the app with the proxy's log and look for the refused
request:

```sh
FLATNIX_LOG_DBUS=session <program> 2>&1 | grep -A1 'Filtering message due to arg0'
```

```text
Filtering message due to arg0 org.kde.StatusNotifierItem-org.example.App-2, policy: 0 (required 3)
*HIDDEN* (ping)
```

`required 3` means the app asked to own the name; `policy: 0` means it
may not even see it.

Grant the narrowest name that covers it:

- The exact name: `--own-name=org.kde.StatusNotifierItem-2-1`. Inside its
  sandbox the app always runs as PID 2 (bwrap's init is PID 1), under
  Flatpak too, so a name built from the PID is the same at every start.
- A name and every name below it: `--own-name=<prefix>.*`. The prefix ends
  at a dot, so `--own-name=org.kde.StatusNotifierItem-org.example.*`
  covers `org.kde.StatusNotifierItem-org.example.App-2`. A wildcard only
  stands for whole name elements: `org.kde.StatusNotifierItem-*` is not a
  valid grant, and the build rejects it.

```nix
security.flatnix.apps.<name>.permissions = [
  "--own-name=org.kde.StatusNotifierItem-org.example.*"
];
```

Do not grant `--own-name=org.kde.*` or `--socket=session-bus` for a tray
icon. Owning a name also lets the app talk to it, and `org.kde.*` covers
KWin's and Plasma's scripting interfaces, which run code on the host.
`--socket=session-bus` removes the proxy altogether
([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).

Because sandboxed apps run as PID 2, two apps that ask for the same
PID-based name, such as `org.kde.StatusNotifierItem-2-1`, compete for it,
under Flatpak as well. Depending on the D-Bus library, the second request
fails or waits in the queue; either way only the first app's tray icon
shows. A name that contains the app's ID avoids this.

The lasting fix belongs in the app: handle the error, and use a name under
its app ID, or register the tray item by its unique connection name, which
needs no grant.

#### Electron tray icons

Electron 43 and 44 (Chromium 150 to 152) register a tray item as
`org.freedesktop.StatusNotifierItem-<pid>-<n>`, where `<n>` counts the
tray icons of the process from 1. No Flathub entry grants that name, so
the request is refused under Flatpak too, and flatnix grants nothing by
default. Most Electron apps handle the error and fall back to the older
XEmbed tray protocol, which Wayland desktops do not show. The report marks
such an app with `NOTE: its Chromium asks for the tray name ...` when its
profile lets it talk to the tray watcher but not own that name; the line
goes away once the name is granted, or when nixpkgs moves the app to
another Electron. If the tray icon is missing, grant the exact name for
the app. The Electron main process is PID 2 in its sandbox, so the first
tray icon is always the same name:

```nix
security.flatnix.apps.<name>.permissions = [
  "--talk-name=org.kde.StatusNotifierWatcher"
  "--own-name=org.freedesktop.StatusNotifierItem-2-1"
];
```

Check the name with `FLATNIX_LOG_DBUS=session` first: an app that starts
Electron through a helper process that stays alive has another PID, and an
app with two tray icons also needs `-2-2`. Do not grant
`--own-name=org.freedesktop.*`: it covers the portals, the notification
service and systemd.

### An app cannot reach a service it links

Some apps use a desktop service that comes from a library they link, such
as Evolution and evolution-data-server (calendars, contacts and accounts).
Flathub's build bundles evolution-data-server inside the app and renames
its bus names under the app ID (`org.gnome.Evolution.*`), which the app may
own. nixpkgs links the library instead, and the program talks to the host's
service under the library's names (`org.gnome.evolution.dataserver.*`). The
app's profile does not grant those names, so the app cannot reach its data.

flatnix does not grant these names on its own. The host's service runs
outside the sandbox and works on the host's data: granting it lets the app
read and change everything that service manages, for every program that
uses it. The report marks each such app with
`CHECK: links <package>, whose session D-Bus services its profile hides`,
built from the session D-Bus services of the packages the app links
directly (services in the `org.freedesktop`, `org.a11y`, `org.gtk` and
`org.mpris` namespaces are left out: the platform provides those). If the
app needs the host's service, grant the names the line lists:

```nix
security.flatnix.apps.evolution.permissions = [
  "--talk-name=org.gnome.evolution.dataserver.AddressBook10"
  "--talk-name=org.gnome.evolution.dataserver.Calendar8"
  "--talk-name=org.gnome.evolution.dataserver.Sources5"
  "--talk-name=org.gnome.evolution.dataserver.UserPrompter0"
];
```

The host must run the service: on NixOS, `services.gnome.evolution-data-server.enable = true`
for Evolution. The grant shares the host's data with the sandboxed app; the
alternative is to leave the app unsandboxed with
`apps.<name>.enable = false`, which shares everything else as well.

### A sandboxed app ignores my configuration

A sandboxed app does not read the configuration files of your home or of
the host's `/etc`, as under Flatpak:

- its `$XDG_CONFIG_HOME` and `$XDG_DATA_HOME` are
  `~/.var/app/<appId>/config` and `~/.var/app/<appId>/data`, so it does not
  read `~/.config/<app>` or `~/.local/share/<app>`;
- the persistent directories of its Flathub entry (`--persist`, such as
  Firefox's `.mozilla` and Thunderbird's `.thunderbird`) are under
  `~/.var/app/<appId>` too;
- its `/etc` is the sandbox's own small one, without the host's
  `/etc/<app>` ([Different from Flatpak](flatpak-comparison.md#different-from-flatpak)).

So the files that Home Manager's `programs.*` modules, `xdg.configFile`,
`xdg.dataFile` and `home.file` write, and the NixOS `environment.etc`
files (also the browser policies of `programs.chromium.extraOpts` and
`programs.firefox.policies`), have no effect on the sandboxed app.
Evaluation warns about such files:

```text
security.flatnix: this configuration writes files for these sandboxed apps
where they most likely do not read them:
  mpv-with-scripts: ~/.config/mpv/mpv.conf
```

The warning matches files by name only: the first directory below
`~/.config`, `~/.local/share`, `~` (`.<name>`) or `/etc` must be a name of
a wrapped app (its package name, `meta.mainProgram`, the last component of
an app ID known at evaluation time, or a persistent directory of its Flathub
entry). It misses a directory named otherwise, and it may name a file the
app does not read anyway. Each file is named once, also for an app listed
twice. Two kinds of file are left out because they are not settings and a
grant would not help: placeholders that only make Home Manager create a
directory (`.keep`, `.gitkeep`, such as the one in each Home Manager
Firefox profile), and native-messaging host manifests (any file in a
`native-messaging-hosts` or `NativeMessagingHosts` directory, such as the
browser connector manifests that GNOME and Plasma write to
`/etc/chromium`). A manifest names a host program for the browser to
start; a sandboxed browser would start it in its own sandbox, where a
desktop's host program does not work
([browser extensions that talk to native programs](faq.md#do-browser-extensions-that-talk-to-native-programs-work-such-as-password-managers)).

To have the app read a file, grant that file read-only where the app reads
it. Grant the file itself, not its directory: the files Home Manager writes
are links into the Nix store, and the sandbox does not show the store paths
behind the links of a granted directory. The file is shown only when its
directory exists in `~/.var/app/<appId>/config` (or `data`): an app usually
creates it on its first start, and until then the launcher skips the grant
with `warning: Unable to resolve bind mount destination parent directory
...`. Create it yourself (`mkdir -p ~/.var/app/<appId>/config/mpv`) if the
app needs the file on its first start.

```nix
# Home Manager: shown at ~/.var/app/<appId>/config/mpv/mpv.conf
security.flatnix.apps.mpv-with-scripts.permissions = [
  "--filesystem=xdg-config/mpv/mpv.conf:ro"
];

# NixOS: /etc/chromium (with the store files behind its links)
security.flatnix.apps.chromium.extraBinds = [
  { src = "/etc/chromium"; mode = "ro"; }
];
```

`vm-home-manager-standalone` checks the first form: of two files Home
Manager writes into a test app's configuration directory, the granted one
is in the app's `$XDG_CONFIG_HOME` once its directory exists there, and the
other is not. The second form is
how Firefox's policies are bound ([Does it work with
`programs.firefox`?](faq.md#does-it-work-with-programsfirefox), where
Firefox reads them from `/app/etc/firefox`); that Chromium reads its
policies from `/etc/chromium` in the sandbox is not tested. A read-only
grant does not suit files the app writes itself, such as a browser
profile: leave those to the app. `security.flatnix.warnIgnoredConfig =
false` turns the warning off. The trade-off is
[4.20](security-tradeoffs/04-identity-permissions-and-data.md#420-configuration-written-outside-the-sandbox-is-not-read).

## An `apps` or `exclude` entry matches no installed package

Evaluation compares each `apps.<name>` key without a dot, and each
`exclude` name, with the package names (`lib.getName`) of the package lists
flatnix wraps, and warns about those that match none:

```text
security.flatnix: these `apps.<name>` entries match no installed package
(keys without a dot are compared with `lib.getName` of each package):
  apps."gnome-calculatr" (did you mean "gnome-calculator"?)
```

Usually the name is a typo. Use the package name shown in the report, or
for `apps` the app ID.

The entry is not always unused: it also applies to a package of that name
that the configuration wraps with `security.flatnix.wrapPackage` outside
the package lists. There is no warning where evaluation can see the
wrapper: in an installed script or other package that refers to it
directly, and in the places searched for
[raw store paths](configuration.md#raw-store-paths). It cannot see the
wrapper of an override (`pkgs.foo.override { ... }`), one that is started
through a second script, or one in another option, such as a system
service. The settings apply there all the same. To avoid the warning, use
the app ID as the key (`apps."io.mpv.Mpv"`): keys with a dot are not
checked.

## When an app fails at start

When an app ends within 10 seconds of its start with a non-zero exit
status, or dies of a crash signal (SIGSYS, SIGSEGV, SIGBUS, SIGILL, SIGFPE,
SIGABRT or SIGTRAP), the launcher says so on stderr. Where the end matches
a known pattern, it adds the likely cause and the setting to try in one
line, for example:

```text
flatnix-run[org.example.Game]: the app exited with status 159 (SIGSYS, Bad system call) 0.3 s after the start. Likely cause: seccomp killed it, most likely in a 32-bit program it runs: 32-bit system calls need the multiarch filter. Try: apps.<name>.permissions = [ "--allow=multiarch" ] if that program must run.
flatnix-run[org.example.Game]: launcher log of this start: /run/user/1000/.flatnix/last-failure/org.example.Game.log
```

The guesses use only generic facts: the exit status, the app's own
grants and the first bytes of the program the sandbox runs. They never
depend on which app it is.

| What the launcher sees | Likely cause | What to try |
|---|---|---|
| SIGSYS (status 159), no multiarch filter | A 32-bit program: the default seccomp filter kills 32-bit system calls | `apps.<name>.permissions = [ "--allow=multiarch" ]` if that program must run ([32-bit programs outside FHS mode](apps.md#32-bit-programs-outside-fhs-mode)) |
| SIGSYS with the multiarch filter on | An x32 program, or a seccomp sandbox of the app's own | Run with `FLATNIX_DEBUG=1`; report it |
| The program is an ELF file whose loader is outside the Nix store (such as `/lib64/ld-linux-x86-64.so.2`) | A prebuilt program: the sandbox has only store paths | Package it with `autoPatchelfHook`, or run it from a `buildFHSEnv` package ([FHS mode](apps.md#buildfhsenv-packages)) |
| The program is a script whose `#!` interpreter is outside the store (other than `/bin/sh` and `/usr/bin/env`) | The interpreter does not exist in the sandbox | `patchShebangs`, or FHS mode |
| Status 127 | A program the app runs was not found: the shell's "command not found", or a missing loader | Add the program's package to the app's dependencies; in FHS mode, to the root's `targetPkgs` |
| Status 126 | A program the app runs could not be executed | Check that it is executable and built for this machine |
| Another non-zero status, no X11 display in the sandbox, and the X11 policy (`wayland-preferred`) turned the app's X11 grant into `fallback-x11` | If the app printed "cannot open display", it needs X11 | `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)) |
| Another non-zero status, neither Wayland nor X11 in the sandbox, and none in the launch environment | The launch environment had no display | Start the app from a graphical session (`WAYLAND_DISPLAY` or `DISPLAY` set) |
| Another non-zero status, neither Wayland nor X11 in the sandbox, but a display in the launch environment | If it is a graphical app, its grants gave it no display in this session | Check its socket grants in the report |
| Status 1, nothing above matched, SELinux enforcing and the launcher in a confined domain (or one it cannot read) | The policy refused bwrap a step of building the sandbox | `sudo ausearch -m avc -c bwrap` or `sudo selinux-why` ([SELinux and AppArmor](#selinux-and-apparmor)) |

Other failures get no guess, only the log. A status the app chose itself
can match a row by accident, so take the line as a hint, not a diagnosis.
The app's own error, printed above the launcher's lines, comes first: an
app whose nixpkgs package is broken fails the same way without flatnix
([When the nixpkgs package itself fails](apps.md#when-the-nixpkgs-package-itself-fails)).
This holds for CLI sandboxes too: a tool that passes on a child's status
of 129 or more (such as 139) is read as a crash. CLI sandboxes otherwise
report only crash signals: a non-zero status of a terminal tool is normal.
The same goes for a command you chose instead of the app's main program,
such as `flatpak run --command=sh org.example.App -c 'exit 3'`: its status
is passed through unchanged with no line of the launcher's (it printed its
own error), and only a crash signal is reported. A command line that names
the main program, by name or by path, counts as the app.
An app whose X11 grant you removed with `x11 = "deny"`, or that never asked
for X11, gets no X11 hint.

Nothing is said when the app ran longer than 10 seconds, for commands
that Spawn starts inside an app's sandbox, or when the launcher passed a
stop signal on to it (`kill` of the launcher). A ^C typed in the terminal
goes to the app directly: an app that dies of it stays quiet, but one that
catches it and exits with a non-zero status within 10 seconds is reported
like any other failure.

The checks read the first bytes of the command the profile starts. When
that command is a wrapper script in the store, they look at the wrapper,
not at the program it runs, so a prebuilt program behind such a wrapper
is not recognised.

### SELinux and AppArmor

flatnix reads the security modules' state and never changes it. It has
no SELinux policy of its own: what the sandbox may do under SELinux is
decided by the host's policy.

bwrap builds each sandbox in the calling login's own security context. It
creates a user namespace, mounts a `tmpfs`, `/proc` and bind mounts in
it, and, for `--disable-userns`, writes `/proc/sys/user/max_user_namespaces`
inside that namespace. An unconfined login (`unconfined_t`) may do all of
this. A confined one, such as `staff_t` or `user_t`, may be refused any of
these steps by the policy. bwrap then prints "Permission denied" or
"Operation not permitted" and exits with status 1, and the app fails at
start. `flatnix doctor` warns when SELinux is enforcing and your login is
confined. The failed-start advice names SELinux when nothing else matched.
To see what was refused:

```sh
sudo ausearch -m avc -c bwrap -ts recent   # the denials of bwrap
sudo selinux-why                           # nixos-selinux: label, boolean or policy
```

[nixos-selinux](https://github.com/WitteShadovv/nixos-selinux#confining-your-own-login)
documents a confined login on NixOS; its
[When something is denied](https://github.com/WitteShadovv/nixos-selinux#when-something-is-denied)
section explains how to read and report a denial. In permissive mode
nothing is refused, so apps start, and the denials are only logged.

AppArmor's restriction of unprivileged user namespaces is the
`user namespaces` item ([trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)).
The LSM item says only whether AppArmor is active and whether a profile
confines the login.

### The launcher log of a failed start

On such a failure the launcher also writes its own messages of that start,
including the debug lines that `FLATNIX_DEBUG=1` would have printed, to

```text
$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log
```

You can attach it to a bug report without starting the app again. The
file holds the launcher's messages, not the app's own output, which still
goes to the terminal or the journal. Each failed start of the same app
replaces the file; a start that works leaves it alone.

- **Where and why there.** `$XDG_RUNTIME_DIR` is private to you and
  emptied when you log out. Sandboxes never see
  `$XDG_RUNTIME_DIR/.flatnix`, so an app cannot change its own failure
  log. The app's data directory, `~/.var/app/<appId>`, was not used
  because the app can write there.
- **Permissions and size.** The directories are mode 0700 and the file
  0600; the launcher refuses a directory that is a symlink or not yours.
  The messages are capped at 256 KiB. Later lines are only counted.
- **What it contains.** The app ID, its grants, host paths such as your
  home directory and runtime directory, store paths, and the command line
  the app was started with, including the names of files you opened with
  it. Read it before you attach it to a public report.

Failures before the sandbox starts (a refused profile, a setup error) are
not logged this way; their message on stderr names the reason.

### First start and failed starts

Two notices help when you start apps from a menu, where nobody reads
stderr:

- **First start.** When the launcher creates an app's
  `~/.var/app/<appId>` for a start, the app begins with empty settings:
  flatnix does not read its old `~/.config`. The launcher says so once on
  stderr and, if a notification service runs, as a desktop notification,
  and names `flatnix-migrate <appId>`, which copies the existing settings
  ([Migrating](migrating.md)). The notification is sent after the sandbox
  has started and never delays the app.
- **Failed start.** When an app fails at start (above) and stderr is not
  a terminal, a desktop notification says "<appId> did not start in the
  sandbox" and points at `flatnix doctor`, which shows the advice. The
  advice line also goes to the journal: `journalctl -t flatnix-run`
  finds it. From a terminal you see the advice on stderr and get no
  notification. CLI sandboxes get none.

Each notice comes at most once per app and kind in 10 minutes, so an app
that keeps failing, or an autostart entry that retries it, does not flood
the desktop. The launcher keeps the time of the last notice in
`$XDG_RUNTIME_DIR/.flatnix/notices`, which sandboxes never see. Without a
notification service nothing is shown and the start is not affected.
Both notices are sent by the launcher on the host, through its own
session bus connection: they grant the app nothing, and their text holds
only the app ID and the log's path.

### Network control

An app with `apps.<name>.network` ([Network control](configuration.md#network-control))
does not start when its private network namespace cannot be connected.
The launcher then exits with 126 and a message that starts with
`Unable to start app: options.network:`, followed by the step that
failed:

| Message | Likely cause | What to try |
|---|---|---|
| `pasta could not connect the sandbox's network namespace` | pasta printed the reason just above: often `/dev/net/tun` missing or not usable, or no default route on the host | Check `ls -l /dev/net/tun` (it should be `crw-rw-rw-`) and that the host is online |
| `adding the routing rules failed: Address family not supported` or `Operation not supported` | The kernel lacks policy routing (`CONFIG_IP_MULTIPLE_TABLES`), which both modes need | Use a kernel with it, or keep the app on the host's namespace |
| `adding the routing rules failed: Operation not permitted` | A security module (for example AppArmor's `restrict_unprivileged_userns`) leaves the sandbox's user namespace without capabilities | Allow unprivileged user namespaces for bubblewrap, or keep the app on the host's namespace |
| `adding the packet filter failed: ...` | The kernel lacks nf_tables, or may not load its module (a module blacklist, `security.lockKernelModules`). `Operation not permitted`: as in the row above | `lsmod \| grep nf_tables`; load it at boot (`boot.kernelModules = [ "nf_tables" ]` on NixOS), or keep the app on the host's namespace |
| `NS_GET_USERNS ...` or `joining the sandbox's user namespace failed` | A kernel before 4.9, or a security module that forbids joining namespaces | Report it with `FLATNIX_DEBUG=1` output |
| `bwrap exited before it reported the sandbox's pid` | bubblewrap failed; its own message is above | As for any bubblewrap error |

When the app starts but cannot resolve names, check the host's
`/etc/resolv.conf`: pasta forwards to its first `nameserver`, and the
sandbox keeps its `search`, `domain` and `options` lines. When the app has
no IPv6, the kernel likely has IPv6 but no IPv6 policy routing
(`CONFIG_IPV6_MULTIPLE_TABLES`); the launcher then connects IPv4 only
(`FLATNIX_DEBUG=1` shows `Ipv4Only`). When the app cannot reach a service
on one of the host's own addresses, that is intended: those addresses are
refused in both modes. When the app
cannot reach something on your LAN or on the host, that is what the option
does; set `network = "host"` (or remove it) for that app.

## When the configuration does not build

### Two packages with one app ID

flatnix installs one package per app ID, as Flatpak does in one
installation. The app ID names the app's data directory
(`~/.var/app/<appId>`), its portal permissions, its desktop file and its
sandbox profile, so two packages with one ID would share all of them. On
NixOS one of their profiles would silently win the lookup by app ID in
the system profile, while the app index records the ID as ambiguous and
`flatpak run <appId>` refuses it. Since 0.4 the configuration does not
build then.

The most common case is one app installed twice, by a NixOS or Home
Manager option that installs a build of its own and again in a package
list, such as `programs.firefox.enable = true` (which installs Firefox
built with its policies) together with `pkgs.firefox` in
`environment.systemPackages`. The evaluation stops with:

```text
error: Failed assertions:
- security.flatnix: environment.systemPackages has more than one build of firefox, which would get one app ID:
  firefox-<version> (security.flatnix.apps.firefox), /nix/store/<hash>-firefox-<version>
  firefox-<version> (security.flatnix.apps.firefox), /nix/store/<hash>-firefox-<version>, installed by programs.firefox.enable
Like Flatpak, flatnix installs one package per app ID. ...
programs.firefox.enable installs a build of firefox of its own. Keep that one and remove firefox from environment.systemPackages; to install another build of it, set programs.firefox.package to that build instead of listing it.
See docs/troubleshooting.md, "Two packages with one app ID".
```

Remove `pkgs.firefox` from the list: `programs.firefox` already installs
Firefox. The same holds for any `programs.<name>` option that installs an
override of the package (with policies, plugins, scripts or extra
packages, such as `programs.steam`, or Home Manager's `programs.chromium`
with `commandLineArgs`) next to the plain package in the same list. An option that
installs the plain package itself (`programs.thunderbird`) is one package
listed twice and is fine. The evaluation finds these by the package name
alone (two different builds of one `lib.getName`), for names that are
probably an app's (a Flathub app, an alias or an `apps.<name>` entry); it
names an enabled `programs.<name>` option of that name and marks the build
it installs. For other names the build of the app index fails with the
message below, its lines told apart by the store path of each build.

For two different packages the message is:

```text
error: flatnix: the app ID org.example.Editor belongs to more than one installed package in environment.systemPackages:
  example-editor-2.1 (security.flatnix.apps.example-editor)
  example-editor-nightly-2.2 (security.flatnix.apps.example-editor-nightly)
Like Flatpak, flatnix installs one package per app ID. The app ID names the data directory (~/.var/app/org.example.Editor), the portal permissions, the desktop file and the sandbox profile, so these packages would share them and one profile would silently win.
Keep one of them, or give the others an app ID of their own:
  security.flatnix.apps.example-editor-nightly.appId = "org.example.Editor.nightly";
An app ID that is not in the Flathub database starts from the strict profile: add what the app needs with security.flatnix.apps.<name>.permissions.
See docs/troubleshooting.md, "Two packages with one app ID".
```

When an `apps.<name>.appId` (or a `wrapPackage` `appId`) gives two
packages one ID, the evaluation fails with the same text, starting with
`security.flatnix:`. An ID that flatnix found itself (a Flathub match, the
alias table, the package's desktop or metainfo ID) is known only when the
wrappers are built, so the build of the app index fails with it. The
system profile and Home Manager's profile depend on that index, so its
message comes before anything else that the two packages would break.

The list is one installation: `environment.systemPackages`, one user's
`users.users.<name>.packages` together with that user's Home Manager
`home.packages`, or a standalone Home Manager's `home.packages`. A package
in the system's list and another with the same app ID in a user's list
are allowed, as a Flatpak app installed both system-wide and per user.
Not counted: launcher entries that start an installed app under its
identity (they hold no app of their own), packages left unsandboxed
(`apps.<name>.enable = false`, `exclude`), and CLI sandboxes.

To fix it:

- **Keep one package.** Usually two builds of one app were installed by
  accident (two versions, a `-bin` and a source build). Two packages of
  one name are usually one app listed twice: by an option that installs
  it (`programs.firefox.enable` installs its own Firefox build) and again
  in `environment.systemPackages`, or in both `users.users.<name>.packages`
  and that user's `home.packages`. Remove the second listing.
- **Give the other its own app ID**, with the line the message prints.
  That app then has its own `~/.var/app/<new ID>`, which starts empty, and
  since such an ID is normally not on Flathub, the strict profile: grant
  what it needs with `apps.<name>.permissions`
  ([configuration.md](configuration.md#one-package-per-app-id)). Data the
  two used to share stays in `~/.var/app/<old ID>`; copy what the other
  build needs.
- **Two packages with one package name** (`lib.getName`) cannot be told
  apart by `apps.<name>`: in nixpkgs `firefox-esr` has the package name
  `firefox`, as `firefox` has. The message then says to install one of
  them under a package name of its own, for example
  `(pkgs.firefox-esr // { pname = "firefox-esr"; })`, which changes
  nothing about the package but its name in the configuration, and to
  give it an app ID with `security.flatnix.apps.firefox-esr.appId`. In
  Home Manager these two Firefox builds cannot be installed together
  anyway, with or without flatnix: they ship the same files under
  `lib/firefox`.

The trade-off is
[security-tradeoffs.md 4.19](security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id).

## Reading the report

The report says what flatnix did with each package: sandboxed or not, the
app ID, how it was matched and where the permissions come from. On an
installed system, print it with:

```sh
flatnix report          # report.txt of the running configuration
flatnix report --json   # report.json
```

To read it before you switch, build it:

```sh
nix build .#nixosConfigurations.myhost.config.system.build.flatnixReport
cat result/report.txt
```

| Setup | Attribute |
|---|---|
| NixOS | `system.build.flatnixReport` |
| Home Manager inside NixOS | `...config.home-manager.users.<user>.home.flatnixReport` |
| Standalone Home Manager | `.#homeConfigurations.<user>.config.home.flatnixReport` |

The NixOS report can be built with `security.flatnix.enable = false` too,
as a preview of what flatnix would do. `report.json`, next to
`report.txt`, has the same data in machine-readable form, with lists such
as `broadGrants`, `userHomeGrants` and `runtimeDirGrants`, and every
package without a GUI entry.

### What the report looks like

A shortened report of a system with five GUI packages:

```text
Summary: sandboxed 4 (2 need a look), not sandboxed 1, skipped 1 (no GUI entry)
Likely not to start: none
Spawn (apps starting sandboxed helper processes): on (flatnix-flatpak-portal.service)
Flathub database: generated 2026-12-14T23:18:11Z (4199 apps); 5 days older than 2026-12-19 (the date
  of the nixpkgs you build with)

Legend:
    wrapped      sandboxed by flatnix; the indented lines are its apps (app ID, how it was
                 matched, where its permissions come from)
    passthrough  installed as it is, without a sandbox; the reason says why
    not-wrapped  left out before classification (excluded, built-in exclude, flatnixSkip,
                 already wrapped, ...)
    error        the classification failed with the reason shown; the wrapper build fails
    method=synthesized  no Flathub entry, alias or override matched: the app ID is made up
                        from the package name (own-id: the package's own ID, not on Flathub)
    source=strict       the strict profile: no network, no bus names, no host files
    provenance=binary   meta.sourceProvenance: the package repackages binaries (source:
                        built from source; unknown: not set); not verified
    CHECK        may stop the app working, or weaker than under Flatpak: worth a decision
                 (grant, exclude or override)
    NOTE         worth knowing: the same as under Flatpak, or only possible

=== Need a look ===
(packages with CHECK lines, unsandboxed desktop components, and errors)
swayimg-4.5                              wrapped
    org.flatnix.swayimg                      method=synthesized source=strict provenance=unknown
        CHECK: unknown app sandboxed with the strict profile (no network, no bus names, no host
          files): grant permissions with apps.swayimg.permissions or exclude it
gimp-3.0.4                               wrapped
    org.gimp.GIMP                            method=alias       source=flathub provenance=unknown
        CHECK: not meaningfully sandboxed: host reaches the raw session bus and the compositor,
          PipeWire and PulseAudio sockets in your runtime directory, even read-only (as under
          Flatpak); replace it with the directories the app needs: remove it from
          apps.gimp.permissions if you added it there, else add --nofilesystem=host there, and
          --filesystem=<dir>; see docs/security-tradeoffs.md 6.2

=== Sandboxed ===
nixos-help                               wrapped
    org.flatnix.nixos-help                   method=synthesized source=strict provenance=unknown
        NOTE: unknown app on the strict profile, but it only hands links and files to your other
          apps through the OpenURI portal (bin/nixos-help is a shell script that hands its target to
          a URL opener ($BROWSER, xdg-open)); if it fails, grant permissions with
          apps.nixos-help.permissions
gnome-calculator-49.1                    wrapped
    org.gnome.Calculator                     method=desktop-id  source=flathub provenance=unknown

=== Not sandboxed ===
foot-1.24.0                              not-wrapped  builtin-exclude
1 packages without a GUI entry (passthrough no-gui-entry): not listed here, report.json lists them

=== Broad filesystem grants kept from Flathub ===
(filesystems=home/host*; informational)
    gimp                                     org.gimp.GIMP                            host
```

[`media/report-excerpt.txt`](media/report-excerpt.txt) is a longer
excerpt, from the report of the sample desktop in
`scripts/bench-desktop.nix` (`just media` regenerates it). It was taken
before the report gained the `provenance=` column and the current
`CHECK` and `NOTE` levels, so it still shows the old `Spawn:` first line
and more `CHECK` lines than a report of today.

Lines longer than 100 columns wrap onto continuation lines indented two
columns more. To search the report for a line, search for its first words,
or use `report.json`.

### The top of the report

The report opens with these lines, then a blank line:

- The summary line:
  `Summary: sandboxed <n> (<n> need a look), not sandboxed <n> (<n> need a look), skipped <n> (no GUI entry), errors <n>`.
  A `need a look` count or `errors` appears only when it is not zero. A
  package needs a look when it has a `CHECK` line, an unsandboxed desktop
  component or an error; `NOTE` lines alone do not count.
- `Likely not to start: <keys>`, or `Likely not to start: none`: the
  `apps.<key>` of every app with a `CHECK` that says it may not start or
  may show no window (no display, X11 removed from an app without Wayland
  window code, a refused or unowned app ID, a 32-bit program without
  multiarch, another tool's bubblewrap, a sandboxed desktop component,
  Chromium's sandbox without zypak). Start with these.
- `Spawn (apps starting sandboxed helper processes): <status>`: whether
  the Spawn portal, through which a sandboxed app starts sandboxed helper
  processes (Steam, zypak browsers), is wired for flatnix apps, for
  example `on (flatnix-flatpak-portal.service)` or
  `off (Flatpak enabled, see warning)`. When `spawn.defaultAccess` is not
  `none`, the line names it: `..., default access all (every app without
  apps.<name>.spawn)`.
- `CHECK: configured kernel <version> is older than 6.12: ...`, on NixOS
  only, when the configured kernel (`boot.kernelPackages`) has no Landlock
  ABI 6 and some app or CLI sandbox (a Home Manager user's included) uses
  Landlock (`host` in `report.json`). Apps then get no Landlock IPC scoping
  ([trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
- `Flathub database: generated <date> (<n> apps); <n> days older than
  <date> (<source>)`: the age of the Flathub snapshot. An indented
  `(CHECK: older than security.flatnix.databaseMaxAgeDays = <n>: ...)`
  follows when it is too old ([Database age](updates.md#1-database-age)).
- With `runtimeOverrides` on: `NOTE: runtimeOverrides is on: ...`, because
  override files read at launch can grant more than the report shows, and
  `NOTE: these apps can write ~/.local/share/flatnix/overrides ...` with
  one line per app that could plant such a file
  ([trade-off 4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)).

Then come:

1. The legend, which explains the decisions, `method=`, `source=` and the
   two markers.
2. The packages, in three groups:
   - `=== Need a look ===`: every package with a `CHECK` line, an
     unsandboxed desktop component or an error. Read this group first.
   - `=== Sandboxed ===`: the other sandboxed packages, with their `NOTE`
     lines.
   - `=== Not sandboxed ===`: the other packages, each with the reason it
     stays unsandboxed (`excluded`, `builtin-exclude`, `disabled`,
     `flatnixSkip`, `already-wrapped` and others). Packages without a GUI
     entry are only counted, in the group's last line; `report.json` lists them.
3. The summary sections, each only when it has entries:
   `Host theming`, `CHECK: one app ID for several packages`,
   `Broad filesystem grants kept from Flathub`,
   `Writable home grants added by this configuration`,
   `Runtime-directory grants added by this configuration`,
   `CHECK: Sandboxed: desktop components`,
   `CHECK: Unsandboxed: desktop components` and
   `Unsandboxed: launcher entries`.
4. The appended reports: `cli sandboxes (security.flatnix.cli)` when
   there are CLI sandboxes, and, on NixOS, one
   `Home Manager user <name> (...)` section per user that loads the
   flatnix Home Manager module. Each is that report as it is, without a
   second legend.

### A package and its apps

Each package has one line: its store name, the decision (`wrapped`,
`passthrough`, `not-wrapped` or `error`) and, unless it is wrapped, the
reason. Lines about the whole package follow in parentheses, indented four
columns. Each app of a sandboxed package then has a line indented four
columns: its app ID, `method=` (how the app ID was found: `alias`,
`desktop-id`, `metainfo`, `override`, `synthesized` and others) and
`source=` (where the permissions come from: `flathub`, `strict` and
others). Its `CHECK` and `NOTE` lines follow, indented eight columns.

`CHECK` lines are worth a decision: a grant, an exclude or an override.
A line is a `CHECK` when the app may not work as it is, or when flatnix
gives it more than Flatpak would. `NOTE` lines are worth knowing and
usually need nothing: what is the same as under Flatpak (a broad grant
Flathub declares, X11 an app keeps, no Landlock scoping), or what is only
possible. Every `CHECK` and `NOTE` names the `apps.<key>` your
configuration sets for that app: its package name (`lib.getName`), or
its app ID when the package name has a dot. The tables below
list every line, grouped by topic, with what to do.

### Packages that opt out, are wrapped elsewhere or fail

| Report line | Meaning | What to do |
|---|---|---|
| `(CHECK: opts itself out of sandboxing (passthru.flatnixSkip); ...)` | The package sets `passthru.flatnixSkip`, so it is not wrapped. The package decided this, not your configuration. | List it in `exclude` to accept this, or in `extraPackagesToWrap` to sandbox it ([Packages that opt themselves out](configuration.md#packages-that-opt-themselves-out)). |
| `(CHECK: passed through as a flatnix wrapper that this configuration did not make; ...)` | The package has the shape of a flatnix wrapper, made with other settings (for example with the library). Its own files decide its sandbox. | Install the plain package instead, or list it in `extraPackagesToWrap` to wrap it, or in `exclude` to accept it. |
| `(CHECK: leaves alone flatnix wrappers that this configuration did not make: <names>; ...)` | The same, for wrappers inside this package. | The same. |
| `(Home Manager's packages are wrapped by its own module: ...)` | The package is Home Manager's `home-manager-path`. | Read that user's Home Manager section at the end of the report. |
| `CHECK: starts another tool's bubblewrap sandbox (<evidence>); sandboxed by flatnix, where that bubblewrap cannot start: ...` | The package's desktop entries start a bubblewrap sandbox of their own (nixpak and similar tools). flatnix still sandboxes it, and the inner bubblewrap cannot start there, so the app fails. | Install the plain package, or set `apps.<name>.enable = false` to leave only the other tool's sandbox, which flatnix then does not sandbox ([Do not stack the two sandboxes](migrating.md#do-not-stack-the-two-sandboxes); [trade-off 7.3](security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper)). |
| `error` as the decision | The build of this package's wrapper fails, with the message shown, for example under `broadGrantsCheck = "error"`. | Follow the message; it names the lines that fix it. |

### Matching and permissions

| Report line | Meaning | What to do |
|---|---|---|
| `CHECK: unknown app sandboxed with the strict profile (no network, no bus names, no host files)` | No Flathub match, so the app has the strict profile. | Grant what it needs with `apps.<name>.permissions`, or exclude it. If your configuration wrote this launcher, list its package in `security.flatnix.userLaunchers`. |
| `NOTE: unknown app on the strict profile, but it only hands links and files to your other apps through the OpenURI portal (<evidence>)` | The same, for a package whose programs are only small shell scripts that hand their target to the desktop's URL opener (`xdg-open` or `$BROWSER`) and run no other program of their own package, such as NixOS's `nixos-help`. Inside the sandbox `xdg-open` asks the OpenURI portal, which the strict profile allows, so the link or file opens in your usual app. | Nothing, unless it fails: then grant what it needs with `apps.<name>.permissions`, or exclude it. |
| `NOTE: possible Flathub match <appIds>` | A Flathub entry may fit, but flatnix never adopts a guess. | Add an alias, or set `apps.<name>.appId`. |
| `CHECK: app ID <appId> not confirmed (...): broad grants withheld: <grants>` | Two signals of the package matched the Flathub app, but not the three its broad grants need, so the app runs without them. With `--device=all became --device=dri`, it has the GPU but no other device: game controllers and other input devices may not work. | If the package is that app, set the `apps.<name>.appId` line the report gives ([Confirming an app ID](configuration.md#confirming-an-app-id)); otherwise grant only the directories it needs. |
| `CHECK: host-escape grants not applied: <grants>` | Flathub grants that flatnix does not take from the database ([What a package can claim](flatpak-comparison.md#what-a-package-can-claim)). | Grant them with `apps.<name>.permissions` if you want Flatpak's behaviour for this app. |
| `NOTE: tray names kept from the dropped wildcards: <names>` | A dropped wildcard such as `org.kde.*=own` covered the tray names; flatnix keeps those ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)). | Nothing if the tray icon shows. Otherwise find the refused name ([An app fails when it asks for a bus name](#an-app-fails-when-it-asks-for-a-bus-name)) and grant that exact name. |
| `NOTE: may own its own ID <ID> (Flathub's ID differs only in case)` | The package's own ID differs from its Flathub ID only in case (meld: `org.gnome.Meld` and `org.gnome.meld`). The app may own `<ID>.*` as well, so its single-instance name works ([architecture.md 5.2](architecture.md#52-app-id-resolution-per-group)). | Nothing. |
| `CHECK: own ID <id> refused (<reason>); the app runs as <appId> ...` | The package's own ID lies in a reserved bus-name namespace, covers or lies below a desktop shell's name, or lies above a Flathub app's ID, so the app runs under another ID ([architecture.md 5.2](architecture.md#52-app-id-resolution-per-group)). A GApplication or KDBusService app still registers `<id>` and exits at start with `Failed to register`. | Nothing if the app starts. Otherwise set `apps.<name>.appId` to an ID that is not refused, or exclude the package. |
| `CHECK: the package declares the app ID <id> but runs as <appId> ...` | The package's own ID differs from the Flathub (or configured) app ID in more than case, so the implicit `--own=<appId>.*` does not cover it. An app that registers `<id>` on D-Bus exits at start with `Failed to register`. | Nothing if the app starts. Otherwise grant exactly that name: `apps.<name>.permissions = [ "--own-name=<id>" ]`. |
| `NOTE: its Chromium asks for the tray name org.freedesktop.StatusNotifierItem-<pid>-<n>, which the profile does not grant ...` | The app runs Chromium 150 to 152 (Electron 43 or 44), and its profile lets it see the tray watcher but not own that name. See [Electron tray icons](#electron-tray-icons). | Nothing if the tray icon shows. Otherwise grant the name the line gives. |
| `CHECK: links <package>, whose session D-Bus services its profile hides: <names>` | The app links a library whose package ships a session D-Bus service, and its profile does not let it reach that name. The app then talks to the host's instance of that service, if any. Flathub's build often bundles such a service inside the app and renames it under the app ID. See [An app cannot reach a service it links](#an-app-cannot-reach-a-service-it-links). | Nothing if the app works. Otherwise grant the names the line lists. |
| `CHECK: not meaningfully sandboxed: <grant> reaches the raw session bus and the compositor, PipeWire and PulseAudio sockets in your runtime directory, even read-only` | The app keeps a `host` or `host-root` grant, in any mode, from Flathub or from your configuration. It binds the host's `/` with your runtime directory at `/run/host/root` ([security-tradeoffs.md 6.2](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root)). | Replace it with the directories the app needs. Remove a grant you added; revoke Flathub's: `apps.<name>.permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ]`. `host:ro` is no safer. |
| `NOTE: write access to your home (<grants>): can run code outside the sandbox (as under Flatpak)` | The app keeps a writable `home`, `xdg-config` or `xdg-data` grant (or `~/.config`, `~/.local`, `~/.local/share`) of its Flathub entry. It can change shell start-up files, autostart entries and user units. | Narrow it with `apps.<name>.permissions = [ "--nofilesystem=<grant>" ]` (the grant the line names) and the directories the app needs. |
| `NOTE: broad Flathub filesystem grant: <grants>` | The app keeps another broad grant of its Flathub entry: a read-only `home`, `xdg-config` or `xdg-data`, or `host-os`. flatnix applies these as Flatpak does. | If the app does not need it, revoke each grant listed, by name (`apps.<name>.permissions = [ "--nofilesystem=home" ]` for `home`), and add back the directories it needs. See [security-tradeoffs.md 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants). |
| `NOTE: Secret Service access (<name>=talk): can read every password stored in your unlocked keyrings, not only its own (as under Flatpak)` | The app may talk to the Secret Service (`org.freedesktop.secrets`) or KWallet, from its Flathub entry or your configuration. These services do not keep one app's secrets from another's ([security-tradeoffs.md 4.18](security-tradeoffs/04-identity-permissions-and-data.md#418-secret-service-access-every-unlocked-password-as-under-flatpak)). | Nothing if you trust the app with your stored passwords. Otherwise add the `--no-talk-name=<name>` the line gives to `apps.<name>.permissions`; the app then keeps its own logins elsewhere or asks again. |
| `NOTE: provides the Secret Service (org.freedesktop.secrets=own)` | The app is a password manager that can serve the Secret Service: while it runs, other apps' stored passwords go to it. | Nothing, if that is why you installed it. |
| `NOTE: narrowed: <grant> -> <replacement>, FileChooser portal (...)` | With `strictness = "narrowed"`, a rule of `lib/data/narrowing.json` replaced this broad Flathub grant; the evidence names the program and the library that carry the FileChooser portal's client code. | If the app no longer finds files it opens by path, add the folders it needs with `apps.<name>.permissions`, or set `apps.<name>.strictness = "flathub"`. See [Narrowing by rule](configuration.md#narrowing-by-rule-strictness--narrowed). |
| `NOTE: not narrowed: <grant> (<reason>)` | With `strictness = "narrowed"`, this broad grant stays: no rule covers it, the app carries no FileChooser portal client code, you acknowledged it, or your `apps.<name>.permissions` grant it again or revoke it. | Nothing, or narrow it by hand as for `NOTE: broad Flathub filesystem grant`. |
| `NOTE: writable home grant added by security.flatnix.apps.<name>...` | A writable grant into your home directory that your configuration added. | See [Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs). |
| `NOTE: runtime-directory grant added by security.flatnix.apps.<name>...` | A grant into `$XDG_RUNTIME_DIR` that your configuration added, read-only ones included. A `host` or `host-root` grant carries it too, and gets the `not meaningfully sandboxed` line instead. | The same. |
| `NOTE: compositor IPC socket: runs programs outside any sandbox; added by security.flatnix.apps.<name>...` | Your configuration grants Hyprland's, sway's, niri's or i3's IPC socket. Flathub's own grants of them are dropped ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)). | Keep it only for a compositor tool you trust as much as an unsandboxed one. |
| `NOTE: Flathub renamed <old> to <new> ...`, `NOTE: Flathub moved <old> to <new> ...`, `NOTE: end-of-life on Flathub: ...` | Flathub marks the app end-of-life or renamed it. | Nothing, usually. [End-of-life apps and renamed apps](updates.md#3-end-of-life-apps-and-renamed-apps) explains which ID the app keeps and when its data moves. |
| `CHECK: one app ID for several packages` (a section at the end) | Packages of the report resolved to one app ID that is not a Flathub match. They share `~/.var/app/<appId>` and portal permissions. In one list the configuration does not build ([Two packages with one app ID](#two-packages-with-one-app-id)); the report also lists packages of different lists, such as a system package and a user's. | Give one of them an `apps.<name>.appId`. |

The section "Broad filesystem grants kept from Flathub" at the end lists
every app with a broad Flathub grant, `host` included.
`warnBroadGrants = true` also lists them in one evaluation warning, for the
app IDs that are known at evaluation time. With `broadGrantsCheck = "error"`
each of them that no `apps.<name>.acknowledgedBroadGrants` lists fails the
build instead; the report then shows the package as `error` with the
message, which names the lines that fix it.

### What stays unsandboxed

| Report line | Meaning | What to do |
|---|---|---|
| `CHECK: system component; desktop entries <files> stay UNSANDBOXED` | A system component whose launcher entries stay unsandboxed. | `extraPackagesToWrap` forces wrapping. |
| `CHECK: launcher entries <files> stay UNSANDBOXED (<reason>)` | Launcher entries that stay unsandboxed, such as a launcher script that starts an app by store path, or an entry your configuration did not write. The evidence says why. | Check the `Exec` lines in `Unsandboxed: launcher entries`. |
| `NOTE: D-Bus services removed: <names>` | The wrapper removed these D-Bus services. Their names are not under the app ID, so Flatpak would not export them either. | Exclude the package if it is a desktop service. |
| `UNSANDBOXED desktop component` | A detected desktop component, left unsandboxed because `desktopComponents = "unsandboxed"` is set, with its evidence. | Check the evidence. Removing the setting (the default `sandboxed`) or `extraPackagesToWrap` sandboxes it. |
| `CHECK: desktop component <package> is SANDBOXED` | A detected desktop component, sandboxed by default (`desktopComponents = sandboxed`) or by `extraPackagesToWrap`. | It may not work. If it is your panel, launcher or notification daemon and you trust it, add the `exclude` entry the line names; it then runs unsandboxed. |
| `(desktop component <name> stays UNSANDBOXED: <evidence>)` | A desktop component inside this package stays unsandboxed. | Check the evidence, as above. |
| `launcher entries <files> start an already sandboxed app: <evidence>` | Launcher entries that start an app which is already sandboxed, for example through its flatnix wrapper. | Nothing. |

The sections `Unsandboxed: desktop components` and
`Unsandboxed: launcher entries` at the end list what stays unsandboxed
because of what a package declares, with the evidence and all `Exec`
lines. The section `Sandboxed: desktop components` lists the detected
components that are sandboxed, each with the `exclude` entry that exempts
it. [What stays unsandboxed](flatpak-comparison.md#what-stays-unsandboxed)
explains the signals.

### Chromium, Electron and Gecko

| Report line | Meaning | What to do |
|---|---|---|
| `CHECK: Chromium-family app NOT sandboxed by flatnix (chromium-own-sandbox)` | `chromiumSandbox = "unsandboxed-app"`: the browser is not wrapped and has your files and session. | Set `chromiumSandbox.browsers = "disabled"`, or make Spawn available for `zypak`. |
| `CHECK: Chromium's own sandbox is DISABLED` | `chromiumSandbox = "disabled"`: renderers are isolated only by the flatnix sandbox. | `chromiumSandbox = "zypak"` keeps it; it needs Spawn. |
| `CHECK: Chromium/Electron app (...); its own sandbox cannot start in flatnix without zypak, it may need --no-sandbox` | The package carries Chromium's sandbox code, but none of its apps got a Chromium sandbox mode (`zypak` or `disabled`). | The program may need `--no-sandbox`. See [Chromium and Electron apps](apps.md#chromium-and-electron-apps). |
| `NOTE: Chromium's own sandbox kept through zypak` | Renderers run in Spawn sub-sandboxes. | Nothing. |
| `NOTE: Gecko app: ...` | Gecko's own sandbox works partly or fully. | See [Firefox-based browsers](apps.md#firefox-based-browsers). |
| `CHECK: user namespaces allowed (allowUserNamespaces)` | The app can create user namespaces and `chroot`. | See [Report lines for Gecko apps](apps.md#report-lines-for-gecko-apps). |
| `NOTE: direct PipeWire socket withheld because of allowUserNamespaces (...)` | The app's profile granted PipeWire's socket, and flatnix took it away because the app can `chroot`. | Nothing for Gecko browsers. If the app needs a direct connection, see [The PipeWire socket is withheld](apps.md#the-pipewire-socket-is-withheld). |

### Portals and Spawn

| Report line | Meaning | What to do |
|---|---|---|
| `NOTE: DynamicLauncher portal reachable (apps.<name>.dynamicLauncher)` | The app can add launchers to the menu, as every app can under Flatpak; flatnix makes the portal opt-in. | Keep it only for apps whose launchers you want ([The DynamicLauncher portal is opt-in](desktop-integration.md#the-dynamiclauncher-portal-is-opt-in)). |
| `CHECK: DynamicLauncher portal reachable ...; the flatpak shim is off: ...` | The app can add launchers to the menu, but the `flatpak` shim is off, so they do not start, or start an installed Flatpak of the same ID with that Flatpak's permissions. | Set `flatpakShim.enable = true`, or remove `dynamicLauncher` ([The `flatpak` shim](desktop-integration.md#the-flatpak-shim)). |
| `CHECK: Spawn access <access> but Spawn is <status>; its Spawn calls fail` | `apps.<name>.spawn` asks for Spawn, but Spawn is not wired. | See [Next to a real Flatpak](configuration.md#next-to-a-real-flatpak). |
| `NOTE: Spawn access all (apps.<name>.spawn): ...` | The app may relaunch itself through Spawn with a `/usr` and `/app` of its choosing, so a sub-process that confined itself can start an unconfined copy. | Keep `all` only for apps that relaunch themselves, such as Steam, where this line is expected ([security-tradeoffs.md §3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)). |
| `CHECK: Spawn with allowUserNamespaces: ...` | The app has Spawn access and `allowUserNamespaces`. Its Spawn requests that join its pid namespace (`EXPOSE_PIDS`, `SHARE_PIDS`) exit 125. | Remove `allowUserNamespaces` if the app needs such requests, for example Steam's pressure-vessel ([Cost 3](apps.md#cost-3-spawn-requests-that-would-join-the-apps-namespaces-are-refused)). |

### X11 and Landlock

| Report line | Meaning | What to do |
|---|---|---|
| `NOTE: X11 app: can read input of other X11 apps` | An app without Wayland keeps X11. | Consider a Wayland-capable alternative, or `x11 = "deny"`. |
| `NOTE: X11 kept: <program> uses X11 (imports <symbol>) and has no Wayland client code` | The app declares Wayland and X11, and keeps X11 because it is an X11-only client. | If it has a Wayland backend, set `apps.<name>.x11 = "wayland-preferred"`. |
| `NOTE: X11 kept: <wrapper> sets <NAME>=<value>, which selects X11 whatever Wayland code the app has` | The app declares Wayland and X11, and its wrapper, desktop entry or own environment selects the toolkit's X11 backend. | If the app works on Wayland without that setting, set `apps.<name>.x11 = "wayland-preferred"`; a value in its own environment can be unset with `apps.<name>.environment.<NAME> = null`. |
| `NOTE: x11 -> fallback-x11 (<mode>): ... (Wayland client support: <evidence>)` | The X11 policy rewrote the app's X11 grant: no X11 while Wayland is available. The build found Wayland client code, so the app most likely opens a Wayland window. | If the app shows no window, set `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)). |
| `CHECK: x11 -> fallback-x11 (<mode>)` | The same, without the build's search for Wayland client code. | If the app shows no window, set `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)). |
| `CHECK: X11 removed (<mode>)` | The same, and the build found neither Wayland window code nor X11-only evidence (or its search was incomplete), so the app may need X11. | The same. |
| `CHECK: fallback-x11 without wayland: no display on a Wayland session` | The app declares `fallback-x11` but not Wayland, so it has no display on a Wayland session. Flatpak behaves the same. | If the app supports Wayland, grant it with `apps.<name>.permissions = [ "--socket=wayland" ]`. |
| `CHECK: X11 denied and no Wayland socket: the app will not start` | `x11 = "deny"` leaves the app, which does not declare Wayland, without a display. | Set `apps.<name>.x11 = "wayland-preferred"` to give this app its X11 back. |
| `NOTE: X11 denied (x11 = deny)` | The app gets no X11. | Nothing. |
| `NOTE: X11 + network: abstract-socket scoping off (Landlock scopes signals only; Flatpak scopes neither)` | An app with X11 and the network keeps the host's abstract sockets. | See [Landlock IPC scoping](flatpak-comparison.md#landlock-ipc-scoping). |
| `NOTE: X11 withheld, but landlock = off with the network` | The policy withholds X11, but `landlock = "off"` leaves the X server's abstract socket reachable. | Turn Landlock on for the app. |
| `NOTE: landlock = off with the network` | The app shares the network (also through a `--share-if=network:` condition that can hold) and has `landlock = "off"`: no IPC scopes, so the host's abstract unix sockets (X server, other sandboxes, legacy D-Bus or IBus) stay reachable, as under Flatpak. | Remove `apps.<name>.landlock = "off"` unless the app needs those sockets ([trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)). |
| `CHECK: configured kernel <version> is older than 6.12` | The NixOS configuration boots a kernel without Landlock ABI 6. Every app with the network reaches the host's abstract unix sockets, as under Flatpak; `landlock = "require"` apps, and `x11 = "deny"` apps with the network, refuse to start. | Nothing, if you pin that kernel on purpose. Otherwise use a 6.12 or later kernel ([trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)). |
| `NOTE: X11 withheld, but network + home access` | An X server on TCP stays usable to an app that has the network and can read the X authority cookie. | See [X11 over TCP](apps.md#x11-over-tcp). |

### io_uring

| Report line | Meaning | What to do |
|---|---|---|
| `NOTE: io_uring denied (hardening.ioUring = deny): ...` | `hardening.ioUring` or `apps.<name>.ioUring` is `deny`, so `io_uring_setup` returns `ENOSYS` in this app. | Nothing, unless the app fails because of it; then set `apps.<name>.ioUring = "allow"` ([trade-off 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)). |
| `NOTE: ephemeral (apps.<name>.ephemeral): ...` | The app starts with a fresh, memory-backed `~/.var/app/<appId>` that is deleted when it exits. | Nothing; remove `ephemeral` to keep the app's data ([Ephemeral runs](configuration.md#ephemeral-runs)). |
| `NOTE: resource limits (apps.<name>.limits): ...` | The app's systemd scope, and each of its Spawn sub-sandboxes, have these limits. | Nothing, unless the app runs out of memory or processes; then raise the limit ([Resource limits](configuration.md#resource-limits)). |

### `buildFHSEnv` packages

| Report line | Meaning | What to do |
|---|---|---|
| `CHECK: FHS mode; the package's own bubblewrap options are not applied: <options>` | flatnix never applies a package's own sandbox options. | Grant what is needed with `apps.<name>.extraBinds` or `permissions` ([`buildFHSEnv` packages](apps.md#buildfhsenv-packages)). |
| `CHECK: FHS multi-arch root; the multiarch seccomp filter is on` | 32-bit system calls are allowed and socket families are not filtered. | `apps.<name>.permissions = [ "--disallow=multiarch" ]` if no 32-bit program runs. |

### 32-bit programs

| Report line | Meaning | What to do |
|---|---|---|
| `NOTE: the multiarch seccomp filter is on (granted by: <layers>; ...)` | The matched Flathub entry or your configuration turned on the filter for 32-bit code, as Flatpak does. A `CHECK` when one of the layers is flatnix's own data (`nix-overrides:`, `nix-fhs:`). It also stops socket-family filtering and allows `modify_ldt`. | If no 32-bit program runs, remove the multiarch grant with `apps.<name>.permissions = [ "--disallow=multiarch" ]`. A wrong guess shows up as `Bad system call` in the 32-bit program ([security-tradeoffs.md 1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)). |
| `CHECK: <path> is a 32-bit program; without multiarch seccomp kills it (Bad system call)` | The package ships a dynamically linked 32-bit program, and the profile has no multiarch grant. | Add `apps.<name>.permissions = [ "--allow=multiarch" ]` only if that program must run ([32-bit programs outside FHS mode](apps.md#32-bit-programs-outside-fhs-mode)). |
| `CHECK: <path> is a 32-bit program; multiarch is granted only if <conditions>, ...` | The same, but a `--allow-if=multiarch:<condition>` grant turns the filter on only where the condition holds at run time. | Add `--allow=multiarch` if the program must also run where the condition is false. |
| `NOTE: the search for 32-bit programs stopped at a bound` | The search found 32-bit programs and then stopped at one of its bounds, so there may be more than the ones named. It stops after eight programs, at the per-package file and depth limits, after four wrapper hops, or at a wrapper that names more store programs than it follows. It is only shown together with a named program. | The same. |

### Other sections

- `Host theming` lists the apps with host theming on and off.
- `cli sandboxes` lists the CLI sandboxes and their grants, with a `CHECK`
  for `allowNixDaemon`, `allowUserNamespaces`, the whole Nix store, and
  host-executed paths left writable ([Using CLI sandboxes](cli-sandbox.md#using-cli-sandboxes)).

## Debugging commands

Each wrapped program is a two-line script that names its profile:

```console
$ cat $(command -v gnome-text-editor)
#!/nix/store/...-bash-.../bin/bash
exec /nix/store/...-flatnix-run-.../bin/flatnix-run --profile /nix/store/.../share/flatnix/org.gnome.TextEditor.profile.json -- /nix/store/...-gnome-text-editor-.../bin/gnome-text-editor "$@"
```

The modules install the `flatnix` command for inspecting installed apps:

```sh
flatnix list                                         # the flatnix apps installed for you
flatnix info org.gnome.TextEditor                    # ref, package, profile path
flatnix info org.gnome.TextEditor --show-permissions # as flatpak info --show-permissions prints them
flatnix info org.gnome.TextEditor --file-access ~/Documents  # hidden, read-only or read-write
flatnix permissions org.gnome.TextEditor             # each permission and where it comes from
flatnix permissions org.gnome.TextEditor --nix       # the apps.<name>.permissions lines that change them
flatnix report                                       # the report of the installed configuration
flatnix check                                        # unsandboxed copies that come first for you
flatnix doctor                                       # the host: user namespaces, portals, Landlock, ...
flatnix cves                                         # known CVEs per app (opt-in, cves.md)
```

The launcher, `flatnix-run`, is the program named on the `exec` line. It is
not installed on `PATH`; for the commands below that call it, take it from
the script:

```sh
alias flatnix-run="$(awk '$1 == "exec" {print $2}' "$(command -v gnome-text-editor)")"
```

The commands below use `P` for the profile path on the `exec` line.

```sh
# the exact bwrap argv, without starting anything (dry run, no side effects)
flatnix-run --profile "$P" --print-bwrap-args
flatnix-run --profile "$P" --print-bwrap-args=json --with-proxy   # also the proxy's argv and environment

# log every launcher decision to stderr
FLATNIX_DEBUG=1 gnome-text-editor

# log the D-Bus traffic the proxy filters (like flatpak run --log-session-bus)
FLATNIX_LOG_DBUS=session,system,a11y gnome-text-editor

# at exit, the permission lines for what the session bus proxy refused
FLATNIX_AUDIT=1 gnome-text-editor

# validate a profile
flatnix-run --check-profile "$P"

# why the build chose those permissions (Flathub match, layers, dropped grants)
jq '.match, .permissions' "$P"

# running instances (listed like Flatpak ones; the shim answers this
# itself when there is no real flatpak)
flatpak ps

# what the flatpak shim does with a command line
FLATNIX_DEBUG=1 flatpak run --command=gnome-text-editor org.gnome.TextEditor
```

### Audit mode

`FLATNIX_AUDIT=1` runs the app with its normal sandbox and records what
the session bus proxy refused. When the app exits, the launcher prints on
stderr the permission lines that would have allowed it:

```console
$ FLATNIX_AUDIT=1 some-app
...
flatnix audit of org.example.App: what the session bus proxy refused in this run
Permission lines that would have allowed it (apps.<name>.permissions, keyed by the package name or the app ID; read each one before you add it, the app chose what it asked for):
  security.flatnix.apps."org.example.App".permissions = [
    "--talk-name=org.example.Service"  # org.example.Service.Frob refused 2 times
    "--own-name=org.example.App.Helper"  # RequestName refused once
  ];
Not suggested, on purpose:
  org.kde.KWin (--talk-name, refused once): host-escape name (...; docs/security-tradeoffs/04-identity-permissions-and-data.md, 4.3)
This covers only what this run did: a feature you did not use is missing. Not recorded: the system and accessibility buses, files, the network (docs/troubleshooting.md#audit-mode).
end of the flatnix audit of org.example.App (printed after the sandbox exited; text the app printed is above it)
```

What it records:

- A message to a name the app may not see, which the proxy hides (the
  app gets `ServiceUnknown`, or `NameHasNoOwner` for a call that may not
  start the service): `--talk-name=<name>`.
- A request to own a name the app may not own: `--own-name=<name>`. A
  name that is not the app ID or below it is marked `CHECK`: owning a
  name lets the app answer as that service to every program on the host
  that calls it, so a name such as `org.freedesktop.Notifications` or
  `org.freedesktop.secrets` lets it read what other programs send there.
- `StartServiceByName` of a name the app may not talk to:
  `--talk-name=<name>`.
- A message to a name the app can see that was refused: its call rules
  refused the method (the portal rules, for example), or the app has the
  name only with `--see-name`, which refuses every call. The log does not
  say which, so these are listed without a line. If the app has the name
  with `--see-name`, `--talk-name=<name>` would allow the call; check
  first why it was given only see access.

Read each line before you add it. The app chooses which names it asks for,
so a line is a record of what it tried, not a recommendation. Some names
are never offered as a line, only named with the reason:

- host-escape names, whose services run code or inject input on the host
  ([trade-off 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub));
- portal names (`org.freedesktop.portal.*`), which every app reaches
  already; which portal calls it may make comes from the portal options,
  such as `apps.<name>.spawn`;
- portal backends (`org.freedesktop.impl.portal.*`), which an app reaches
  only through the portal that asks the user.

That is the whole withheld set. Other names that give power over the host
are printed as lines: a settings service such as `ca.desrt.dconf` (an app
that can write settings can, for example, set a custom keyboard shortcut
command), a terminal's D-Bus interface, or any service that runs what it
is told. Look up every name you do not know before you add it.

The report goes to the same stderr as the app's own output, and the app
can print text that looks like a report. The real report is the last
block, printed after the sandbox has exited, and it ends with `end of the
flatnix audit of <app ID>`. A line that offers a host-escape name is never
real.

Audit mode never grants anything and writes no file: the app runs with the
same sandbox as without it, and the only change is `--log` on the session
bus proxy. It covers only what the run did. Use the features you need
while it runs; a feature you did not try is missing from the output.

Not covered in this version: the system bus and the accessibility bus (the
proxy writes one log for all buses and does not say which bus a line
belongs to, so audit mode logs the session bus only and ignores
`FLATNIX_LOG_DBUS=system` and `a11y` while it runs), files the app could
not find, and network use. An app with the whole session bus
(`--socket=session-bus`) or without one has nothing to audit; the launcher
says so at start. `FLATNIX_LOG_DBUS=session` still prints the proxy's log
on stdout. While audit mode runs, `notifyBlocked` sends no notifications
for that launch.

## Inspecting the effective permissions

`flatnix info <appId> --show-permissions` (or
`flatnix-run --show-permissions <appId>`) prints the permissions a launch of
the app applies, in the format of `flatpak info --show-permissions`;
`flatnix list` shows the app IDs. GNOME Calculator, for example, gets a
window, the GPU and the network, but no host files and no bus names
([`media/show-permissions.txt`](media/show-permissions.txt)):

```console
$ flatnix info org.gnome.Calculator --show-permissions
[Context]
shared=ipc;network;
sockets=fallback-x11;wayland;
devices=dri;

[X-DConf]
migrate-path=/org/gnome/calculator/
```

The `[X-DConf]` entry is applied only with `dconf.enable`
([trade-off 4.17](security-tradeoffs/04-identity-permissions-and-data.md#417-dconf-defaults-locks-and-migrate-path)).
The permissions are built in this order:

1. the Flathub entry (or the strict profile) with your `apps.<name>`
   options;
2. the runtime overrides, if `runtimeOverrides` is on;
3. the restrictions of your `flatpak override` and Flatseal files;
4. the X11 policy.

The command uses the launcher's own code, so a broken override file fails
here as it fails a launch, and restrictions taken from Flatpak's files are
listed on stderr. Grants in those files are not applied; the command lists
them after the permissions, as comments under `# Not applied: grants in
Flatpak override files`, and a launch names them in one warning
([security-tradeoffs.md 4.6](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed)).

`flatnix info <appId> --file-access <path>` (or
`flatnix-run --file-access <path> <appId>`) answers like
`flatpak info --file-access`: `hidden`, `read-only` or `read-write` for a
host path. It takes the answer from those permissions, the app's own
`~/.var/app/<appId>` and your `extraBinds`. For an app that Flathub
renamed, it also covers the old `~/.var/app/<old ID>`, which a launch
exposes too ([updates.md §3.2](updates.md)); Flatpak's `--file-access`
leaves it out. It does not cover the read-only
Nix store paths the app runs from, nor files the app gets through the
FileChooser portal. It is not available for CLI sandboxes.

Both commands look the app ID up as `flatnix/<appId>.profile.json` in
`$XDG_DATA_DIRS` and `/run/current-system/sw/share`. An app that is
installed only through desktop entries that start it (Home Manager's
`xdg.desktopEntries`) has a profile per entry,
`flatnix/<appId>@<entry>.profile.json`; the commands then take the first,
with a warning, if all hold the same sandbox, and otherwise ask for
`--profile`. The NixOS module links
`share/flatnix` into the system and per-user profiles for this.
`--profile "$P"` names a profile directly, which you need when two
installed packages carry the same app ID. Both commands only read files.

`flatnix info <appId> --show-permissions` and `--file-access <path>`, and
the `flatpak` shim's `flatpak info --show-permissions` and
`--file-access=<path>` for a flatnix app, print the same answers. They find
the app in the app index (`/etc/flatnix/apps.json`), as the shim's
`flatpak run` does; `flatnix info` then also looks in `$XDG_DATA_DIRS`.

## Exit codes

| Status | Meaning |
|---|---|
| `125` | A bad profile, a bad command line or a refused command. |
| `126` | Sandbox setup failed (D-Bus proxy, instance directory, `bwrap`). |
| `127` | The command was not found. |
| other | The app's own exit status (128+N when it died of signal N). |

The launcher waits for the sandbox and forwards signals to it, so
`timeout`, `kill <launcher pid>`, ^C and ^Z behave as for an unsandboxed
program, and terminal programs keep their terminal
([architecture.md §6.12](architecture.md#612-processes-signals-exit-status-and-the-terminal)).

## Comparing with Flatpak

The differential probe in [`tests/probe/`](../tests/probe/README.md)
compares what an app sees under flatnix and under real Flatpak.
