# Troubleshooting

Read this page when an app doesn't start, can't see a file or a device, or
behaves differently from its Flatpak. It also shows what flatnix did with a
package. Start with `flatnix doctor`, which checks the host. Then read the
report. It names most problems and the option that fixes each one.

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

It prints one line per item: `PASS`, `WARN`, `FAIL` or `SKIP`. The fix is
below each `WARN` and `FAIL`. It exits 1 when an item fails, else 0.

It changes nothing and starts no app. It reads:

- sysctls, `/proc` and the security modules' files in `/sys`
- the session bus's list of names and the compositor's list of globals
- the portal configuration files
- the installed report and permission manifests
- `user-dirs.dirs` and the permissions of the installed apps

The one thing it runs is a probe for user namespaces. A child process
creates a user namespace, makes its mounts private, as bwrap does, and
exits.

```text
PASS  user namespaces: unprivileged user namespaces work
PASS  Landlock: ABI 7 (abstract-socket and signal scoping available)
PASS  xdg-desktop-portal: org.freedesktop.portal.Desktop is running
PASS  portal backend: /etc/xdg/xdg-desktop-portal/portals.conf for sway: default=gtk (installed: gtk)
WARN  Wayland security context: the compositor has no wp_security_context_manager_v1. Apps get the raw socket, with zwlr_screencopy_manager_v1
      fix: use a compositor that implements wp_security_context_v1. security.flatnix.wayland.securityContext = "require" ...
...
```

| Item | Checks | `FAIL` or `WARN` means |
|---|---|---|
| `user namespaces` | A child process can create a user namespace and mount in it. Also reads the sysctls `user.max_user_namespaces`, `kernel.unprivileged_userns_clone` and `kernel.apparmor_restrict_unprivileged_userns`. | `FAIL`: bwrap cannot build a sandbox, so no app starts. `WARN`: AppArmor restricts user namespaces. Apps then start only if the store `bwrap` has an AppArmor profile that allows them ([trade-off 1.4](security-tradeoffs/01-kernel-surface.md#14-host-requirement-unprivileged-user-namespaces)). |
| `Landlock` | The kernel's Landlock ABI, and `landlock` in the LSM list (`/sys/kernel/security/lsm`). | `WARN`: no abstract-socket and signal scoping, as under Flatpak ([trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)). The line says whether the kernel is older than 6.12, Landlock is left out of `lsm=`, or the syscalls are missing. |
| `Linux security modules` | The active LSMs (`/sys/kernel/security/lsm`), SELinux's mode (`/sys/fs/selinux/enforce`), the SELinux context `flatnix doctor` runs in (`/proc/self/attr/current`), and whether AppArmor is active and confines it. `SKIP` when none of these can be read. | `WARN`: SELinux is enforcing and your login runs in a confined domain, such as `staff_t` or `user_t`. The policy may refuse steps of the sandbox ([SELinux and AppArmor](#selinux-and-apparmor)). |
| `xdg-desktop-portal` | `org.freedesktop.portal.Desktop` has an owner on the session bus, or can be activated. | `FAIL`: no portal, so no file chooser and no document portal. Apps on the strict profile can't open files. |
| `portal backend` | A `.portal` file is installed, and `<desktop>-portals.conf` or `portals.conf` names an installed backend for `$XDG_CURRENT_DESKTOP` (or one lists the desktop in `UseIn=`). The portal finds a file chooser among them or in the gtk backend. | `FAIL`: no backend. `WARN`: the configured default is not installed, no file chooser is found, `default=none` turns the portals off, or nothing picks a backend for your desktop. |
| `Wayland security context` | The compositor offers `wp_security_context_manager_v1`. `SKIP` outside a Wayland session. | `WARN`: apps get the raw Wayland socket. The line lists the privileged globals it offers, such as screen capture ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)). |
| `PipeWire socket`, `PulseAudio socket` | `$XDG_RUNTIME_DIR/pipewire-0` (or `$PIPEWIRE_REMOTE`) and `$XDG_RUNTIME_DIR/pulse/native` (or a `unix:` `$PULSE_SERVER`) are sockets. | `WARN`: no screen casting or camera through the portals, or no sound. |
| `X server on TCP` | A listener on ports 6000 to 6063 in `/proc/net/tcp` and `tcp6`. | `WARN`: every app with the network can reach that X server, whatever its `x11` policy ([X11 over TCP](apps.md#x11-over-tcp)). |
| `Flathub database` | The generation date of the database in the installed permission manifests (`/etc/flatnix/permissions.json`, the Home Manager generation's `flatnix-permissions.json`), else in the report. | `WARN`: older than the `databaseMaxAgeDays` in the installed report. Without a report the limit is the default, 90 days. `PASS` with no limit when it is `null`. `SKIP` for a custom database without a generation date ([Database age](updates.md#1-database-age)). |
| `Spawn portal` | The `spawn` field of the installed report (`yielded`: flatnix gave way to Flatpak). | `WARN`: `services.flatpak.enable` is on next to flatnix and nothing was chosen, so Spawn is off for flatnix apps ([Next to a real Flatpak](configuration.md#next-to-a-real-flatpak)). Spawn turned off with `spawn.enable = false` passes. |
| `listed apps` | Only shown with [`onlyListedApps`](configuration.md#sandbox-only-some-apps): how many packages it leaves alone, Home Manager sections included. | It always passes. |
| `desktop components` | The installed reports' desktop components (`sandboxedComponents` and `unsandboxedComponents`, Home Manager sections included). `SKIP` without a report. | `WARN`: detected components are sandboxed (the default) and may not work. The fix names the `exclude` entry that runs one you trust unsandboxed. With `onlyListedApps` you take it off the list instead. `desktopComponents = "unsandboxed"` leaves them all unwrapped, but any package can claim to be one ([trade-off 5.1](security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals)). |
| `runtime override files` | Override files (`global`, `<appId>`) in `$XDG_DATA_HOME/flatnix/overrides`, or `~/.local/share/flatnix/overrides` below a `$HOME` other than your home directory in the user database (passwd). flatnix up to 0.3.1 read them there. It now reads only `<passwd home>/.local/share/flatnix/overrides`. | `WARN`: such files exist and are ignored. An override there that restricts an app no longer applies, and a launch says so only on stderr. Check that you wrote each file, then move it to the directory named ([trade-off 4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)). Override files are read only with `security.flatnix.runtimeOverrides = true`. |
| `user directories` | Whether the installed apps get the user directories that they may write to, such as `xdg-download`. | `WARN`: files that the listed apps save there are lost when they close ([Saved files are gone](#saved-files-are-gone)). |
| `unsandboxed copies` | The same as `flatnix check`. | `FAIL`: an unsandboxed copy of a sandboxed app or cli tool comes first on `PATH`, in `XDG_DATA_DIRS` or among the session D-Bus services. It can come from `nix profile install`, for example. `flatnix check` lists every copy. |

After the items, `flatnix doctor` lists the last failed start of each app
since you logged in, newest first. Each has the launcher's one-line advice,
or how the app ended when there is none. It also gives the path of the
[launcher log of that start](#the-launcher-log-of-a-failed-start):

```text
Recent failed starts (the launcher's log of each app's last failed start. `journalctl -t flatnix-run` has the rest):
  org.example.Game, 2 min ago: try apps.<name>.permissions = [ "--allow=multiarch" ] if that program must run
      log: /run/user/1000/.flatnix/last-failure/org.example.Game.log
```

`SKIP` means the item does not apply here. Either there is no Wayland
session, or no flatnix report or manifest is installed. That is the case on
a machine with only a cli sandbox or a single `wrapPackage`.

It does not check GPU drivers ([FAQ](faq.md)). For the apps' own permissions,
use the report and `flatnix info --show-permissions`. It also does not check
whether a standalone Home Manager's Spawn portal gave way to a host Flatpak
portal at activation. The activation prints a warning in that case.

## When an app misbehaves

1. Find the app's package in the report (`flatnix report`) and read its
   `CHECK` lines. Each names the option that fixes it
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
| A file you name on the command line is not found | `--filesystem=<dir>`, or open the file through the app's desktop entry or its file chooser. The `bin/` wrappers pass arguments unchanged. Only desktop entries forward files through the document portal. |
| The app has no network, no sound and no host files, and the report says `CHECK: unknown app sandboxed with the strict profile` | flatnix did not find its Flathub entry. Set `apps.<name>.appId` to its Flathub ID if it has one, or grant what it needs with `apps.<name>.permissions`. |
| No network | `--share=network` |
| No sound | `--socket=pulseaudio` |
| No tray icon, or a missing D-Bus service | Run the app with `FLATNIX_AUDIT=1` ([Audit mode](#audit-mode)), or find the name with `FLATNIX_LOG_DBUS=session <app>`, then `--talk-name=<name>`. For an app you start from a menu, `apps.<name>.notifyBlocked = true` shows the refused name and the line to add as a desktop notification ([configuration.md](configuration.md#notifications-for-refused-d-bus-names)). |
| Cannot save to `~/Downloads` | `--filesystem=xdg-download` |
| A file that the app saved is gone after the app closed | [Saved files are gone](#saved-files-are-gone) |
| `warning: a Wayland compositor is running (wayland-1) but WAYLAND_DISPLAY is not set in this launch environment, so the app gets X11 instead of Wayland` | The app was started from an environment (often the D-Bus or systemd activation environment) without the session's `WAYLAND_DISPLAY`. Run `systemctl --user import-environment WAYLAND_DISPLAY` and `dbus-update-activation-environment --systemd WAYLAND_DISPLAY` from the compositor's start-up. On an X11 session started with `startx` while a second Wayland compositor runs, set `XDG_SESSION_TYPE=x11` in that session instead ([trade-off 2.1](security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence)). |
| `warning: allowUserNamespaces: the compositor has no Wayland security context; ...` | The app has `allowUserNamespaces` and runs on the raw Wayland socket. Use a compositor with `wp_security_context_v1`, set `wayland.securityContext = "require"` if every session you use supports it, or accept the risk ([trade-off 1.1](security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces)). |
| The app fails at start with a bubblewrap or namespace error, and the report says `CHECK: starts another tool's bubblewrap sandbox` | The package is already wrapped by nixpak or a similar tool. Install the plain package instead ([Do not stack the two sandboxes](migrating.md#do-not-stack-the-two-sandboxes)). |
| `org.freedesktop.DBus.Error.AccessDenied` for `org.freedesktop.portal.Flatpak.Spawn`, or a message that the Flatpak portal refused to spawn | The app has Spawn access `none`, the default. Set `apps.<name>.spawn = "sandbox"` for sub-sandboxes (`flatpak-spawn --sandbox`), or `"all"` if it relaunches itself, as Steam does ([The Spawn portal](configuration.md#the-spawn-portal)). |
| The app stops at its first start with its own error that it needs "a working D-Bus session bus and flatpak-portal service" (Steam), or that `flatpak-spawn` does not work | The same cause. The app checks Spawn at start-up and has Spawn access `none`. For Steam set `apps.steam.spawn = "all"` ([Steam](apps.md#steam)). The evaluation warning about multi-arch FHS environments with Spawn access `none` names such apps before the first start. If Spawn is off (`spawn.available = false`), turn it on first ([spawn.md §2.4](spawn.md#24-mode-a-next-to-a-system-flatpak)). |
| `warning: the D-Bus proxy exited while the app is running. The app has lost its bus connections (...)` | The process that filters the app's D-Bus traffic died from a crash, the out-of-memory killer or a SIGKILL. The app keeps running without D-Bus and never gets the host's bus instead ([architecture.md §6.7](architecture.md#67-d-bus-proxy)). Restart the app to get its buses back. The same line is in the journal: `journalctl -t flatnix-run -t flatnix-spawn`. `flatnix-spawn` logs it for an app relaunched through Spawn. If it happens again without anyone killing the proxy, look in `journalctl -b` for a crash or an out-of-memory kill of `xdg-dbus-proxy`. Include it in a bug report. |

If none of this helps, open an issue with the
[bug report template](../.github/ISSUE_TEMPLATE/bug_report.md).

A single-instance app, such as Firefox, that is already running receives a
new launch's arguments over D-Bus. The new launch then exits 0 at once
while the first instance keeps running, as with Flatpak.

### Saved files are gone

The launcher warns when this can happen:

```text
flatnix-run[org.example.App]: warning: What the app saves in xdg-download is lost when it closes: /home/alice/.config/user-dirs.dirs does not name xdg-download. To fix this, ...
```

`xdg-download`, `xdg-documents` and the other user directories are the ones that
`~/.config/user-dirs.dirs` names. An app gets such a directory if the file names
it and it exists, as under Flatpak. Full desktops write the file at login. A
plain window manager often doesn't. The app can then still create a
`~/Downloads`, but in the sandbox's own home, which is deleted when it closes.

- If the file is missing or does not name the directory, run
  `xdg-user-dirs-update` once. The package is `xdg-user-dirs`. It writes the file
  and creates the directories. With Home Manager use this instead:

  ```nix
  xdg.userDirs = {
    enable = true;
    createDirectories = true;
  };
  ```

  While `~/.config/user-dirs.conf` has `enabled=False`, `xdg-user-dirs-update`
  changes nothing unless you use `--set`.

- If the directory does not exist, create it. Do that before you run
  `xdg-user-dirs-update`, because the tool turns off a directory that it does not
  find.
- If flatnix does not share the directory, a start prints a second warning,
  `Not sharing`, that says why. Often the app may write `user-dirs.dirs` itself,
  and then flatnix only accepts the standard name, such as `~/Downloads`. If you
  chose the directory, grant it by its path as that warning says and choose it in
  the app.
- If the `Not sharing` warning says that flatnix cannot create a directory, its
  disk may not be mounted or you may not write there. A permission with `:create`,
  such as `~/Games:create`, asks for that directory. Mount the disk or create the
  directory yourself.

Then start the app again.

The warning is on stderr at every start. Once per login a desktop notification
names the app and the permission. `flatnix info <appId>` prints the warning too,
and `flatnix doctor` lists the apps. It does not come when nothing is lost:

- The grant is read-only, or the app gets an error because it cannot create the
  directory.
- The app sees the directory through another permission, such as `home`, or keeps
  it in `~/.var/app/<appId>` (`--persist`).
- It is a CLI sandbox. Its home is kept.
- You turned the directory off. In `user-dirs.dirs` that is
  `XDG_DOWNLOAD_DIR="$HOME/"`. `xdg-user-dirs-update` also writes this line after
  you deleted the directory. To turn it on again, create the directory and run
  `xdg-user-dirs-update --set DOWNLOAD ~/Downloads`.
- You keep `user-dirs.dirs` by hand, with `enabled=False` in
  `~/.config/user-dirs.conf`, and it does not mention the directory. Home Manager
  writes both files, so `xdg.userDirs.templates = null` turns that directory off.

### An app has lost its settings

If an app starts as if it were new, a clean-up of Flatpak may have deleted its
directory `~/.var/app/<appId>`. [Flatpak can delete the
data](migrating.md#flatpak-can-delete-the-data) says which commands do that. Only
a backup brings the data back.

If you have just turned on flatnix, nothing is lost. The app has a new directory
and your old settings are where they were. `flatnix-migrate` can [copy them
over](configuration.md#moving-existing-app-data).

### An app fails when it asks for a bus name

On the session bus, an app may own the names under its app ID (`<appId>.*`) and
its MPRIS name (`org.mpris.MediaPlayer2.<appId>.*`). It may also own the names
its permissions grant with `--own-name`. The D-Bus proxy refuses a request for
any other name, exactly as under Flatpak. The app gets one of these errors:

- `org.freedesktop.DBus.Error.ServiceUnknown` if the app may not see the
  name. For a call that may not start a service it is `NameHasNoOwner`. The
  proxy hides the name and answers as if the bus had no such service.
- `org.freedesktop.DBus.Error.AccessDenied` if the app may see or talk to
  the name.

An app that does not handle the error can exit at startup. This mostly
happens with tray icons. KDE's StatusNotifierItem specification names a tray
item `org.kde.StatusNotifierItem-<pid>-<n>`. Some apps put their own name in
place of the PID. Such an app often fails only when a tray is running,
because it first checks for a StatusNotifierWatcher on the bus. Flathub
builds of these apps either grant the name or are patched to use a name
under the app ID.

Some Flathub entries grant the tray with `--own-name=org.kde.*`. flatnix
does not take that grant, because `org.kde.*` covers KWin and Plasma. It
keeps the tray names: `org.kde.StatusNotifierWatcher` (talk) and
`org.kde.StatusNotifierItem-2-1` to `org.kde.StatusNotifierItem-2-4`
(own). The report lists them. A tray item from a second process of the app
carries that process's PID and is still refused. Grant its exact name as
below.

To find the name, run the app with the proxy's log and look for the refused
request:

```sh
FLATNIX_LOG_DBUS=session <program> 2>&1 | grep -A1 'Filtering message due to arg0'
```

```text
Filtering message due to arg0 org.kde.StatusNotifierItem-org.example.App-2, policy: 0 (required 3)
*HIDDEN* (ping)
```

`required 3` means the app asked to own the name. `policy: 0` means it may
not even see it.

Grant the narrowest name that covers it:

- The exact name: `--own-name=org.kde.StatusNotifierItem-2-1`. Inside its
  sandbox the app always runs as PID 2, because bwrap's init is PID 1. That
  is so under Flatpak too. A name built from the PID is therefore the same
  at every start.
- A name and every name below it: `--own-name=<prefix>.*`. The prefix ends
  at a dot, so `--own-name=org.kde.StatusNotifierItem-org.example.*`
  covers `org.kde.StatusNotifierItem-org.example.App-2`. A wildcard only
  stands for whole name elements. The build rejects
  `org.kde.StatusNotifierItem-*`.

```nix
security.flatnix.apps.<name>.permissions = [
  "--own-name=org.kde.StatusNotifierItem-org.example.*"
];
```

Do not grant `--own-name=org.kde.*` or `--socket=session-bus` for a tray
icon. Owning a name also lets the app talk to it. `org.kde.*` covers KWin's
and Plasma's scripting interfaces, which run code on the host.
`--socket=session-bus` removes the proxy altogether
([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).

All sandboxed apps run as PID 2, under Flatpak as well. Two apps can
therefore ask for the same PID-based name, such as
`org.kde.StatusNotifierItem-2-1`. The second request fails or waits in the
queue, depending on the D-Bus library. Either way only the first app's tray
icon shows. A name that contains the app's ID avoids this.

The lasting fix belongs in the app. It should handle the error and use a
name under its app ID. It can also register the tray item by its unique
connection name, which needs no grant.

#### Electron tray icons

Electron 43 and 44 (Chromium 150 to 152) register a tray item as
`org.freedesktop.StatusNotifierItem-<pid>-<n>`, where `<n>` counts the
tray icons of the process from 1. No Flathub entry grants that name, so the
request is refused under Flatpak too, and flatnix grants nothing by default.
Most Electron apps handle the error and fall back to the older XEmbed tray
protocol, which Wayland desktops do not show.

The report marks such an app with
`NOTE: its Chromium asks for the tray name ...` when its profile lets it
talk to the tray watcher but not own that name. The line goes away once the
name is granted, or when nixpkgs moves the app to another Electron.

If the tray icon is missing, grant the exact name for the app. The Electron
main process is PID 2 in its sandbox, so the first tray icon always has the
same name:

```nix
security.flatnix.apps.<name>.permissions = [
  "--talk-name=org.kde.StatusNotifierWatcher"
  "--own-name=org.freedesktop.StatusNotifierItem-2-1"
];
```

Check the name with `FLATNIX_LOG_DBUS=session` first. An app that starts
Electron through a helper process that stays alive has another PID, and an
app with two tray icons also needs `-2-2`. Do not grant
`--own-name=org.freedesktop.*`. It covers the portals, the notification
service and systemd.

### A browser extension no longer finds its program

An extension can talk to a program through a native messaging host. If the
host's file comes from a sandboxed package and starts a program that is not the
app, the wrapper leaves it out. The report says
`NOTE: left out of the wrapper: native messaging hosts ...`. Install the host's
package on its own. If the program is a helper inside the app's own package,
make a small package that links the host's file from the original
([security-tradeoffs.md 5.8](security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)
has an example).

### An app cannot reach a service it links

Some apps use a desktop service that comes from a library they link. An
example is Evolution with evolution-data-server, which handles calendars,
contacts and accounts. Flathub's build bundles evolution-data-server inside
the app and renames its bus names under the app ID
(`org.gnome.Evolution.*`), which the app may own. nixpkgs links the library
instead, and the program talks to the host's service under the library's
names (`org.gnome.evolution.dataserver.*`). The app's profile does not grant
those names, so the app can't reach its data.

flatnix does not grant these names on its own. The host's service runs
outside the sandbox and works on the host's data. An app with the grant can
read and change everything that service manages, for every program that uses
it. The report marks each such app with
`CHECK: links <package>, whose session D-Bus services its profile hides`.
flatnix looks at the session D-Bus services of the packages the app links
directly. It leaves out services in the `org.freedesktop`, `org.a11y`,
`org.gtk` and `org.mpris` namespaces, because the platform provides those.
If the app needs the host's service, grant the names the line lists:

```nix
security.flatnix.apps.evolution.permissions = [
  "--talk-name=org.gnome.evolution.dataserver.AddressBook10"
  "--talk-name=org.gnome.evolution.dataserver.Calendar8"
  "--talk-name=org.gnome.evolution.dataserver.Sources5"
  "--talk-name=org.gnome.evolution.dataserver.UserPrompter0"
];
```

The host must run the service. For Evolution on NixOS that is
`services.gnome.evolution-data-server.enable = true`. The grant shares the
host's data with the sandboxed app. You can also leave the app unsandboxed
with `apps.<name>.enable = false`, but that shares everything else as well.

### A sandboxed app ignores my configuration

A sandboxed app does not read the configuration files of your home or of
the host's `/etc`, as under Flatpak:

- Its `$XDG_CONFIG_HOME` and `$XDG_DATA_HOME` are
  `~/.var/app/<appId>/config` and `~/.var/app/<appId>/data`. It does not
  read `~/.config/<app>` or `~/.local/share/<app>`.
- The persistent directories of its Flathub entry are under
  `~/.var/app/<appId>` too. These are its `--persist` paths, such as
  Firefox's `.mozilla` and Thunderbird's `.thunderbird`.
- Its `/etc` is the sandbox's own small one, without the host's
  `/etc/<app>` ([Different from Flatpak](flatpak-comparison.md#different-from-flatpak)).

So files written by your configuration have no effect on the sandboxed app.
This applies to Home Manager's `programs.*` modules, `xdg.configFile`,
`xdg.dataFile` and `home.file`. It also applies to NixOS `environment.etc`
files, including the browser policies of `programs.chromium.extraOpts` and
`programs.firefox.policies`. Evaluation warns about such files:

```text
security.flatnix: this configuration writes files for these sandboxed apps
where they most likely do not read them:
  mpv-with-scripts: ~/.config/mpv/mpv.conf
```

The warning matches files by name only. It looks at the first directory below
`~/.config`, `~/.local/share`, `~` (`.<name>`) or `/etc`. That must be a name
of a wrapped app: its package name, `meta.mainProgram` or the last component of
an app ID known at evaluation time. A persistent directory of its Flathub entry
also counts. The warning misses a directory with another name, and it may name
a file the app does not read anyway. Each file is named once, also for an app
listed twice.

Two kinds of file are left out, because they are not settings and a grant
would not help:

- Placeholders that only make Home Manager create a directory (`.keep`,
  `.gitkeep`), such as the one in each Home Manager Firefox profile.
- Native-messaging host manifests. That is any file in a
  `native-messaging-hosts` or `NativeMessagingHosts` directory, such as the
  browser connector manifests that GNOME and Plasma write to `/etc/chromium`.
  A manifest names a host program for the browser to start. A sandboxed
  browser would start it in its own sandbox, where a desktop's host program
  does not work
  ([browser extensions that talk to native programs](faq.md#do-browser-extensions-that-talk-to-native-programs-work-such-as-password-managers)).

To have the app read a file, grant that file read-only where the app reads it.
Grant the file itself, not its directory. The files Home Manager writes are
links into the Nix store. The sandbox does not show the store paths behind the
links of a granted directory.

The file is shown only when its directory exists in
`~/.var/app/<appId>/config` (or `data`). An app usually creates it on its
first start. Until then the launcher skips the grant with
`warning: Unable to resolve bind mount destination parent directory ...`. If
the app needs the file on its first start, create the directory yourself
(`mkdir -p ~/.var/app/<appId>/config/mpv`).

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

Leave files that the app writes itself, such as a browser profile, to the
app. A read-only grant does not suit them.

`vm-home-manager-standalone` tests the first form. Firefox's policies are
bound with the second form, at `/app/etc/firefox`
([Does it work with `programs.firefox`?](faq.md#does-it-work-with-programsfirefox)).
No test checks that Chromium reads its policies from `/etc/chromium` in the
sandbox.

`security.flatnix.warnIgnoredConfig = false` turns the warning off. The
trade-off is
[4.20](security-tradeoffs/04-identity-permissions-and-data.md#420-configuration-written-outside-the-sandbox-is-not-read).

## An `apps` or `exclude` entry matches no installed package

Evaluation compares each `apps.<name>` key without a dot, and each `exclude`
name, with the package names (`lib.getName`) of the package lists flatnix
wraps. It warns about those that match none:

```text
security.flatnix: these `apps.<name>` entries match no installed package
(keys without a dot are compared with `lib.getName` of each package):
  apps."gnome-calculatr" (did you mean "gnome-calculator"?)
```

Usually the name is a typo. Use the package name shown in the report, or
for `apps` the app ID.

Sometimes the entry is used anyway. It also applies to a package of that name
that you wrap with `security.flatnix.wrapPackage` outside the package lists.
There is no warning where evaluation can see that wrapper. That is in an
installed script or other package that refers to it directly, and in the places
searched for [raw store paths](configuration.md#raw-store-paths).

Evaluation can't see the wrapper of an override (`pkgs.foo.override { ... }`)
or one that a second script starts. It also can't see one in another option
such as a system service. The settings still apply there. To avoid the warning,
use the app ID as the key (`apps."io.mpv.Mpv"`). Keys with a dot are not
checked.

### An entry for a deferred app

A launcher of [deferred-apps](https://github.com/WitteShadovv/deferred-apps)
downloads its app at the first start. The package list has the launcher
`deferred-<name>` and not the app. Always use the package name of the app in
`apps.<name>`. An entry named `deferred-<name>` does not reach the app.

In recipe mode (`programs.deferredApps.flatnix.enable = true`) the launcher
starts the app in its flatnix sandbox. The entry applies and there is no
warning. Without recipe mode, and for the apps in
`programs.deferredApps.flatnix.ignore`, the entry has no effect on the app:

```text
security.flatnix: of the apps of these `apps.<name>` entries, only a launcher
is installed that fetches the app later and does not use the entry:
  apps."prismlauncher" (installed: "deferred-prismlauncher")
```

Turn on recipe mode for the app or install the app itself. If you want to run
it without flatnix, remove the entry.

An app that is given to deferred-apps by name (`apps`, `cliApps`, or `extraApps`
without `package`) can't use recipe mode, and its package name may be another
one. The warning then asks for the app as a package. Move it to `packages` or
`cliPackages`, or set `extraApps.<name>.package`, and use its package name in
the entry.

flatnix recognises such a launcher by its `passthru.deferred` attribute and
not by its name.

### `flatnix-migrate` asks to start the app first

```text
flatnix-migrate: vlc has no flatnix sandbox on this machine yet. Its launcher makes it when the app starts, also after an update or a garbage collection. Start the app once, close it and run this command again
```

The app comes from deferred-apps in recipe mode. Its permissions are known only
when the sandbox is there, and `flatnix-migrate` needs them to check the paths.
Start the app once in its sandbox, close it and try again
([configuration.md](configuration.md#choosing-the-app-and-the-paths)).

`flatnix list` shows such an app as `not-started`, and `flatnix info` prints what
your configuration says about it
([Inspecting the effective permissions](#inspecting-the-effective-permissions)).
The `flatpak` shim has the app once its sandbox is there.

## When an app fails at start

The launcher reports an app that ends within 10 seconds of its start with a
non-zero exit status. It also reports one that dies of a crash signal
(SIGSYS, SIGSEGV, SIGBUS, SIGILL, SIGFPE, SIGABRT or SIGTRAP). The message
goes to stderr. If the end matches a known pattern, it adds the likely cause
and the setting to try in one line, for example:

```text
flatnix-run[org.example.Game]: the app exited with status 159 (SIGSYS, Bad system call) 0.3 s after the start. Likely cause: seccomp killed it, most likely in a 32-bit program it runs: 32-bit system calls need the multiarch filter. Try: apps.<name>.permissions = [ "--allow=multiarch" ] if that program must run.
flatnix-run[org.example.Game]: launcher log of this start: /run/user/1000/.flatnix/last-failure/org.example.Game.log
```

The guesses use only the exit status, the app's own grants and the first
bytes of the program the sandbox runs. They never depend on which app it is.

| What the launcher sees | Likely cause | What to try |
|---|---|---|
| SIGSYS (status 159), no multiarch filter | A 32-bit program. The default seccomp filter kills 32-bit system calls. | `apps.<name>.permissions = [ "--allow=multiarch" ]` if that program must run ([32-bit programs outside FHS mode](apps.md#32-bit-programs-outside-fhs-mode)) |
| SIGSYS with the multiarch filter on | An x32 program, or a seccomp sandbox of the app's own | Run with `FLATNIX_DEBUG=1` and report it |
| The program is an ELF file whose loader is outside the Nix store (such as `/lib64/ld-linux-x86-64.so.2`) | A prebuilt program. The sandbox has only store paths. | Package it with `autoPatchelfHook`, or run it from a `buildFHSEnv` package ([FHS mode](apps.md#buildfhsenv-packages)) |
| The program is a script whose `#!` interpreter is outside the store (other than `/bin/sh` and `/usr/bin/env`) | The interpreter does not exist in the sandbox | `patchShebangs`, or FHS mode |
| Status 127 | A program the app runs was not found: the shell's "command not found", or a missing loader | Add the program's package to the app's dependencies. In FHS mode, add it to the root's `targetPkgs`. |
| Status 126 | A program the app runs could not be executed | Check that it is executable and built for this machine |
| Another non-zero status or a crash, no X11 display in the sandbox, and the X11 policy (`wayland-preferred`) turned the app's X11 grant into `fallback-x11` | If the app printed "cannot open display" or "Missing X server", it needs X11 | `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)) |
| The same, but the app's own permissions have `fallback-x11` | If the app printed one of these, it needs X11, and Flathub grants it only in a session without Wayland | `x11 = "flatpak"` and two permissions ([Apps that need X11](apps.md#apps-that-need-x11)) |
| Another non-zero status or a crash, neither Wayland nor X11 in the sandbox, and the compositor's Wayland security context failed | The app got no Wayland socket. The line names the error. | Check that the compositor works and that `$XDG_RUNTIME_DIR` is writable and not full. Or set `wayland.securityContext = "off"` to use the raw socket ([trade-off 2.3](security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)) |
| Another non-zero status or a crash, neither Wayland nor X11 in the sandbox, and none in the launch environment | The launch environment had no display | Start the app from a graphical session (`WAYLAND_DISPLAY` or `DISPLAY` set) |
| Another non-zero status or a crash, neither Wayland nor X11 in the sandbox, but a display in the launch environment | If it is a graphical app, its grants gave it no display in this session | Check its socket grants in the report |
| Status 1, nothing above matched, SELinux enforcing and the launcher in a confined domain (or one it cannot read) | The policy refused bwrap a step of building the sandbox | `sudo ausearch -m avc -c bwrap` or `sudo selinux-why` ([SELinux and AppArmor](#selinux-and-apparmor)) |

Other failures get no guess, only the log. An app can exit with one of these
statuses for its own reasons, so take the line as a hint. Read the app's own
error first, which is printed above the launcher's lines. An app whose
nixpkgs package is broken fails the same way without flatnix
([When the nixpkgs package itself fails](apps.md#when-the-nixpkgs-package-itself-fails)).

Some cases differ:

- CLI sandboxes report only crash signals, because a non-zero status of a
  terminal tool is normal. A tool that passes on a child's status of 129 or
  more, such as 139, is read as a crash.
- The same goes for a command you chose instead of the app's main program,
  such as `flatpak run --command=sh org.example.App -c 'exit 3'`. Its status
  is passed through without a line from the launcher. A command line that
  names the main program, by name or by path, counts as the app.
- An app whose X11 grant you removed with `x11 = "deny"`, or that never
  asked for X11, gets no X11 hint.
- Nothing is said when the app ran longer than 10 seconds, or for commands
  that Spawn starts inside an app's sandbox. The same goes when the launcher
  passed a stop signal on to the app (`kill` of the launcher).
- A ^C typed in the terminal goes to the app directly. An app that dies of
  it stays quiet. One that catches it and exits with a non-zero status
  within 10 seconds is reported like any other failure.
- The command the profile starts may be a wrapper script in the store. Then the
  checks look at the wrapper and not at the program it runs. A prebuilt program
  behind such a wrapper is not recognised.

### The sandbox needs too many bwrap arguments

`bwrap` takes at most 9000 arguments. Every store path in a package's
closure needs three, so a package with more than about 2,900 store paths
does not start. The arguments you pass to the program count too. The
launcher then prints `its sandbox needs ... bwrap arguments` with both
numbers. For a cli tool, set `nixStore = "all"`, which shows it the whole
store read-only. For a graphical app, use a package with fewer dependencies.

### SELinux and AppArmor

flatnix reads the security modules' state and never changes it. It has no
SELinux policy of its own. The host's policy decides what the sandbox may do.

bwrap builds each sandbox in the security context of your login. It creates
a user namespace and mounts a `tmpfs`, `/proc` and bind mounts in it. For
`--disable-userns` it writes `/proc/sys/user/max_user_namespaces` inside
that namespace. An unconfined login (`unconfined_t`) may do all of this. For
a confined one, such as `staff_t` or `user_t`, the policy may refuse any of
these steps. bwrap then prints "Permission denied" or "Operation not
permitted" and exits with status 1, and the app fails at start.
`flatnix doctor` warns when SELinux is enforcing and your login is confined.
The failed-start advice names SELinux when nothing else matched. To see what
was refused:

```sh
sudo ausearch -m avc -c bwrap -ts recent   # the denials of bwrap
sudo selinux-why                           # nixos-selinux: label, boolean or policy
```

[nixos-selinux](https://github.com/WitteShadovv/nixos-selinux#confining-your-own-login)
documents a confined login on NixOS. Its
[When something is denied](https://github.com/WitteShadovv/nixos-selinux#when-something-is-denied)
section explains how to read and report a denial. In permissive mode denials
are only logged, so apps start.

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

You can attach it to a bug report without starting the app again. The file
holds the launcher's messages. The app's own output still goes to the
terminal or the journal. Each failed start of the same app replaces the
file. A start that works leaves it alone.

- `$XDG_RUNTIME_DIR` is private to you and emptied when you log out.
  Sandboxes never see `$XDG_RUNTIME_DIR/.flatnix`, so an app can't change
  its own failure log. It could if the log were in `~/.var/app/<appId>`.
- The directories are mode 0700 and the file 0600. The launcher refuses a
  directory that is a symlink or not yours. The messages are capped at
  256 KiB. Later lines are only counted.
- The file contains the app ID, its grants, store paths and host paths such
  as your home directory and runtime directory. It also has the command line
  the app was started with, including the names of files you opened with it.
  Read it before you attach it to a public report.

Failures before the sandbox starts, such as a refused profile or a setup
error, are not logged this way. Their message on stderr names the reason.

### First start and failed starts

Three notices help when you start apps from a menu, where nobody reads stderr:

- **First start.** When the launcher creates an app's `~/.var/app/<appId>`,
  the app begins with empty settings, because flatnix does not read its old
  `~/.config`. The launcher says so once on stderr and, if a notification
  service runs, as a desktop notification. It names
  `flatnix-migrate <appId>`, which copies the existing settings
  ([Migrating](migrating.md)). Without the modules there is no such command, and
  it says that the old settings are unchanged and names the page with the steps
  ([Using the library without the modules](configuration.md#using-the-library-without-the-modules)).
  The notification is sent after the sandbox has started and never delays the
  app.
- **Failed start.** When an app fails at start and stderr is not a terminal, a
  desktop notification says "<appId> did not start in the sandbox". If
  `flatnix doctor` is installed it points there, because the command shows the
  advice. The advice line also goes to the journal, where
  `journalctl -t flatnix-run` finds it. From a terminal you see the advice on
  stderr and get no notification. CLI sandboxes get none.
- **Lost files.** The app may write to a user directory such as `xdg-download`
  and does not get it ([Saved files are gone](#saved-files-are-gone)). This
  notification comes once per app and login. If no notification service took it,
  the next start sends it again.

The other two come at most once per app and kind in 10 minutes. An app that
keeps failing, or an autostart entry that retries it, does not flood the
desktop. The launcher keeps the time of the last notice in
`$XDG_RUNTIME_DIR/.flatnix/notices`, which sandboxes never see. Without a
notification service nothing is shown and the start is not affected. The
launcher sends the notices on the host, through its own session bus
connection. They grant the app nothing, and their text holds only the app ID,
the log's path and the names of permissions.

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
| `adding the packet filter failed: ...` | The kernel lacks nf_tables, or may not load its module (a module blacklist, `security.lockKernelModules`). With `Operation not permitted` the cause is the one in the row above. | Check `lsmod \| grep nf_tables`. Load the module at boot (`boot.kernelModules = [ "nf_tables" ]` on NixOS), or keep the app on the host's namespace |
| `NS_GET_USERNS ...` or `joining the sandbox's user namespace failed` | A kernel before 4.9, or a security module that forbids joining namespaces | Report it with `FLATNIX_DEBUG=1` output |
| `bwrap exited before it reported the sandbox's pid` | bubblewrap failed. Its own message is above. | As for any bubblewrap error |

If the app starts but has a network problem:

- It can't resolve names. Check the host's `/etc/resolv.conf`. pasta
  forwards to its first `nameserver`, and the sandbox keeps its `search`,
  `domain` and `options` lines.
- It has no IPv6. The kernel likely has IPv6 but no IPv6 policy routing
  (`CONFIG_IPV6_MULTIPLE_TABLES`). The launcher then connects IPv4 only, and
  `FLATNIX_DEBUG=1` shows `Ipv4Only`.
- It can't reach a service on one of the host's own addresses. This is
  intended. Both modes refuse those addresses.
- It can't reach something on your LAN or on the host. That is what the
  option does. Set `network = "host"` or remove the option for that app.

## When the configuration does not build

### Two packages with one app ID

flatnix installs one package per app ID, as Flatpak does in one
installation. The app ID names the app's data directory
(`~/.var/app/<appId>`), its portal permissions, its desktop file and its
sandbox profile. Two packages with one ID would share all of them. On NixOS
one of their profiles would silently win the lookup by app ID, and
`flatpak run <appId>` would refuse the ID as ambiguous. Since 0.4 such a
configuration does not build.

Most often one app is installed twice: by a NixOS or Home Manager option
that installs its own build, and again in a package list. An example is
`programs.firefox.enable = true`, which installs Firefox built with its
policies, together with `pkgs.firefox` in `environment.systemPackages`. The
evaluation stops with:

```text
error: Failed assertions:
- security.flatnix: environment.systemPackages has more than one build of firefox, which would get one app ID:
  firefox-<version> (security.flatnix.apps.firefox), /nix/store/<hash>-firefox-<version>
  firefox-<version> (security.flatnix.apps.firefox), /nix/store/<hash>-firefox-<version>, installed by programs.firefox.enable
Like Flatpak, flatnix installs one package per app ID. ...
programs.firefox.enable installs a build of firefox of its own. Keep that one and remove firefox from environment.systemPackages. To install another build of it, set programs.firefox.package to that build instead of listing it.
See docs/troubleshooting.md, "Two packages with one app ID".
```

Remove `pkgs.firefox` from the list, because `programs.firefox` already
installs Firefox. The same holds for any `programs.<name>` option that
installs an override of the package next to the plain package in the same
list. Such an override has policies, plugins, scripts or extra packages.
Examples are `programs.steam` and Home Manager's `programs.chromium` with
`commandLineArgs`. An option that installs the plain package itself
(`programs.thunderbird`) is one package listed twice and is fine.

The evaluation finds these by the package name alone: two different builds
of one `lib.getName`. It only looks at names that are probably an app's,
meaning a Flathub app, an alias or an `apps.<name>` entry. It names an
enabled `programs.<name>` option of that name and marks the build it
installs. For other names the build of the app index fails with the message
below. Its lines differ in the store path of each build.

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

When an `apps.<name>.appId` or a `wrapPackage` `appId` gives two packages
one ID, the evaluation fails with the same text, starting with
`security.flatnix:`. An ID that flatnix found itself is known only when the
wrappers are built. It comes from a Flathub match, the alias table or the
package's desktop or metainfo ID. In that case the build of the app index
fails. The system profile and Home Manager's profile depend on that index,
so you see this message before anything else the two packages would break.

Each of these is one installation:

- `environment.systemPackages`
- one user's `users.users.<name>.packages` together with that user's Home
  Manager `home.packages`
- a standalone Home Manager's `home.packages`

A package in the system's list and another with the same app ID in a user's
list are allowed. Flatpak also allows an app installed both system-wide and per
user. Launcher entries that start an installed app under its identity don't
count. Neither do packages left unsandboxed (`apps.<name>.enable = false`,
`exclude`) and CLI sandboxes.

To fix it:

- **Keep one package.** Usually two builds of one app were installed by
  accident, such as two versions, or a `-bin` and a source build. One app may
  also be in both `users.users.<name>.packages` and that user's
  `home.packages`. Remove the second listing.
- **Give the other its own app ID**, with the line the message prints. That
  app then has its own `~/.var/app/<new ID>`, which starts empty. Such an ID
  is normally not on Flathub, so the app gets the strict profile. Grant what
  it needs with `apps.<name>.permissions`
  ([configuration.md](configuration.md#one-package-per-app-id)). Data the
  two used to share stays in `~/.var/app/<old ID>`. Copy what the other
  build needs.
- **Rename one of two packages with one package name** (`lib.getName`).
  `apps.<name>` can't tell them apart. In nixpkgs `firefox-esr` has the
  package name `firefox`, as `firefox` has. The message then says to install
  one of them under its own package name, for example
  `(pkgs.firefox-esr // { pname = "firefox-esr"; })`. This changes only the
  package's name in the configuration. Then give it an app ID with
  `security.flatnix.apps.firefox-esr.appId`. Home Manager can't install
  these two Firefox builds together anyway, with or without flatnix, because
  they ship the same files under `lib/firefox`.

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

You can also build the NixOS report with `security.flatnix.enable = false`,
to preview what flatnix would do. `report.json`, next to `report.txt`, has
the same data in machine-readable form. It has lists such as `broadGrants`,
`userHomeGrants` and `runtimeDirGrants`, and every package without a GUI
entry.

### What the report looks like

A shortened report of a system with five GUI packages:

```text
Summary: sandboxed 4 (2 need a look), not sandboxed 1, skipped 1 (no GUI entry)
Likely not to start: none
Spawn (apps starting sandboxed helper processes): on (flatnix-flatpak-portal.service)
Flathub database: generated 2026-12-14T23:18:11Z (4199 apps). 5 days older than 2026-12-19 (the date
  of the nixpkgs you build with)

Legend:
    wrapped      sandboxed by flatnix. The indented lines are its apps (app ID, how it was
                 matched, where its permissions come from)
    passthrough  installed as it is, without a sandbox. The reason says why
    not-wrapped  left out before classification (excluded, built-in exclude, flatnixSkip,
                 already wrapped, ...)
    error        the classification failed with the reason shown. The wrapper build fails
    method=synthesized  no Flathub entry, alias or override matched: the app ID is made up
                        from the package name (own-id: the package's own ID, not on Flathub)
    source=strict       the strict profile: no network, no bus names, no host files
    provenance=binary   meta.sourceProvenance: the package repackages binaries (source:
                        built from source, unknown: not set). Not verified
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
          Flatpak). Replace it with the directories the app needs: remove it from
          apps.gimp.permissions if you added it there, else add --nofilesystem=host there, and
          --filesystem=<dir>. See docs/security-tradeoffs.md 6.2

=== Sandboxed ===
nixos-help                               wrapped
    org.flatnix.nixos-help                   method=synthesized source=strict provenance=unknown
        NOTE: unknown app on the strict profile, but it only hands links and files to your other
          apps through the OpenURI portal (bin/nixos-help is a shell script that hands its target to
          a URL opener ($BROWSER, xdg-open)). If it fails, grant permissions with
          apps.nixos-help.permissions
gnome-calculator-49.1                    wrapped
    org.gnome.Calculator                     method=desktop-id  source=flathub provenance=unknown

=== Not sandboxed ===
foot-1.24.0                              not-wrapped  builtin-exclude
1 packages without a GUI entry (passthrough no-gui-entry): not listed here, report.json lists them

=== Broad filesystem grants kept from Flathub ===
(filesystems=home/host*, informational)
    gimp                                     org.gimp.GIMP                            host
```

[`media/report-excerpt.txt`](media/report-excerpt.txt) is a longer excerpt,
from the sample desktop in `scripts/bench-desktop.nix` (`just media`
regenerates it). It is older than the `provenance=` column and the current
`CHECK` and `NOTE` levels. It still shows the old `Spawn:` first line and
more `CHECK` lines than a report of today.

Lines longer than 100 columns wrap onto continuation lines indented two
columns more. To find a line, search for its first words or use
`report.json`.

### The top of the report

The report opens with these lines, then a blank line:

- The summary line:
  `Summary: sandboxed <n> (<n> need a look), not sandboxed <n> (<n> need a look), skipped <n> (no GUI entry), errors <n>`.
  A `need a look` count or `errors` appears only when it is not zero. A
  package needs a look when it has a `CHECK` line, an unsandboxed desktop
  component or an error. `NOTE` lines alone do not count.
- `Only listed apps are sandboxed (onlyListedApps): <n> other packages are left as they are, unsandboxed, ...`
  appears only [with that option](configuration.md#sandbox-only-some-apps). The
  report then has only the apps you listed and wrappers you made yourself.
- `Likely not to start: <keys>`, or `Likely not to start: none`. This lists
  the `apps.<key>` of every app with a `CHECK` that says it may not start or
  may show no window. Start with these. The causes are:
  - no display, or X11 removed from an app without Wayland window code
  - a refused or unowned app ID
  - a 32-bit program without multiarch
  - another tool's bubblewrap
  - a sandboxed desktop component
  - Chromium's sandbox without zypak
- `Spawn (apps starting sandboxed helper processes): <status>`. This says
  whether the Spawn portal is wired for flatnix apps, for example
  `on (flatnix-flatpak-portal.service)` or
  `off (Flatpak enabled, see warning)`. Steam and zypak browsers start
  sandboxed helper processes through it. When `spawn.defaultAccess` is not
  `none`, the line names it: `..., default access all (every app without
  apps.<name>.spawn)`.
- `CHECK: configured kernel <version> is older than 6.12: ...`, on NixOS
  only. The configured kernel (`boot.kernelPackages`) has no Landlock ABI 6,
  and some app or CLI sandbox uses Landlock, a Home Manager user's included
  (`host` in `report.json`). Apps then get no Landlock IPC scoping
  ([trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
- `Flathub database: generated <date> (<n> apps). <n> days older than
  <date> (<source>)`. This is the age of the Flathub snapshot. An indented
  `(CHECK: older than security.flatnix.databaseMaxAgeDays = <n>: ...)`
  follows when it is too old ([Database age](updates.md#1-database-age)).
- `CVEs: ...`, with `security.flatnix.cves.enable`. It names the command that
  lists known vulnerabilities per app ([cves.md](cves.md)).
- `NOTE: runtimeOverrides is on: ...`, when that option is on, because
  override files read at launch can grant more than the report shows.
  `NOTE: these apps can write ~/.local/share/flatnix/overrides ...` follows
  with one line per app that could plant such a file
  ([trade-off 4.7](security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)).

Then come:

1. The legend, which explains the decisions, `method=`, `source=` and the
   two markers.
2. The packages, in three groups:
   - `=== Need a look ===`: the packages that need a look. Read this group
     first.
   - `=== Sandboxed ===`: the other sandboxed packages, with their `NOTE`
     lines.
   - `=== Not sandboxed ===`: the other packages, each with the reason it
     stays unsandboxed (`excluded`, `builtin-exclude`, `disabled`,
     `flatnixSkip`, `already-wrapped` and others). Packages without a GUI
     entry are only counted, in the group's last line. `report.json` lists
     them.
3. The summary sections, each only when it has entries:
   `Host theming`, `CHECK: one app ID for several packages`,
   `Broad filesystem grants kept from Flathub`,
   `Writable home grants added by this configuration`,
   `Runtime-directory grants added by this configuration`,
   `CHECK: Sandboxed: desktop components`,
   `CHECK: Unsandboxed: desktop components` and
   `Unsandboxed: launcher entries`.
4. The appended reports. `cli sandboxes (security.flatnix.cli)` appears when
   there are CLI sandboxes. On NixOS there is one
   `Home Manager user <name> (...)` section per user that loads the flatnix
   Home Manager module. Each is that user's report without a second legend.

### A package and its apps

Each package has one line: its store name, the decision (`wrapped`,
`passthrough`, `not-wrapped` or `error`) and, unless it is wrapped, the
reason. Lines about the whole package follow in parentheses, indented four
columns.

Each app of a sandboxed package then has a line indented four columns, with
its app ID and three fields:

- `method=` is how the app ID was found: `alias`, `desktop-id`, `metainfo`,
  `override`, `synthesized` and others.
- `source=` is where the permissions come from: `flathub`, `strict` and
  others.
- `provenance=` is what the package's `meta.sourceProvenance` says: `source`,
  `binary` or `unknown`.

Its `CHECK` and `NOTE` lines follow, indented eight columns.

- `CHECK` means that the app may not work as it is, or that flatnix gives it
  more than Flatpak would. Decide on a grant, an exclude or an override.
- `NOTE` usually needs nothing. It marks what is only possible or the same as
  under Flatpak. Examples are a broad grant Flathub declares, X11 an app keeps
  or no Landlock scoping.

Every `CHECK` and `NOTE` names the `apps.<key>` your configuration sets for
that app. That is its package name (`lib.getName`), or its app ID when the
package name has a dot. The tables below list every line by topic.

### Packages that opt out, are wrapped elsewhere or fail

| Report line | Meaning | What to do |
|---|---|---|
| `(CHECK: opts itself out of sandboxing (passthru.flatnixSkip). ...)` | The package sets `passthru.flatnixSkip`, so it is not wrapped. The package decided this, not your configuration. | List it in `exclude` to accept this, or in `extraPackagesToWrap` to sandbox it ([Packages that opt themselves out](configuration.md#packages-that-opt-themselves-out)). |
| `(CHECK: passed through as a flatnix wrapper that this configuration did not make. ...)` | The package has the shape of a flatnix wrapper, made with other settings (for example with the library). Its own files decide its sandbox. | Install the plain package instead, or list it in `extraPackagesToWrap` to wrap it, or in `exclude` to accept it. |
| `(CHECK: leaves alone flatnix wrappers that this configuration did not make: <names>. ...)` | The same, for wrappers inside this package. | The same. |
| `(CHECK: no desktop entry of an app, so it runs UNSANDBOXED. ...)` | Only with [`onlyListedApps`](configuration.md#sandbox-only-some-apps): you listed a package that has no desktop entry of an app. | List it in `extraPackagesToWrap` to sandbox it, or use a [CLI sandbox](cli-sandbox.md) for a command-line tool. |
| `(Home Manager's packages are wrapped by its own module: ...)` | The package is Home Manager's `home-manager-path`. | Read that user's Home Manager section at the end of the report. |
| `CHECK: starts another tool's bubblewrap sandbox (<evidence>). Sandboxed by flatnix, where that bubblewrap cannot start: ...` | The package's desktop entries start a bubblewrap sandbox of their own (nixpak and similar tools). flatnix still sandboxes it. The inner bubblewrap can't start there, so the app fails. | Install the plain package, or set `apps.<name>.enable = false` to leave only the other tool's sandbox. See [Do not stack the two sandboxes](migrating.md#do-not-stack-the-two-sandboxes) and [trade-off 7.3](security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper). |
| `error` as the decision | The build of this package's wrapper fails, with the message shown, for example under `broadGrantsCheck = "error"`. | Follow the message. It names the lines that fix it. |

### Matching and permissions

| Report line | Meaning | What to do |
|---|---|---|
| `CHECK: unknown app sandboxed with the strict profile (no network, no bus names, no host files)` | No Flathub match, so the app has the strict profile. | Grant what it needs with `apps.<name>.permissions`, or exclude it. If your configuration wrote this launcher, list its package in `security.flatnix.userLaunchers`. |
| `NOTE: unknown app on the strict profile, but it only hands links and files to your other apps through the OpenURI portal (<evidence>)` | The same, for a package that only has small shell scripts such as NixOS's `nixos-help`. They hand their target to the desktop's URL opener (`xdg-open` or `$BROWSER`) and run no other program of the package. In the sandbox `xdg-open` asks the OpenURI portal, which the strict profile allows. The link or file opens in your usual app. | Usually nothing. If it fails, grant what it needs with `apps.<name>.permissions`, or exclude it. |
| `NOTE: possible Flathub match <appIds>` | A Flathub entry may fit, but flatnix never adopts a guess. | Add an alias, or set `apps.<name>.appId`. |
| `CHECK: app ID <appId> not confirmed (...): broad grants withheld: <grants>` | Two signals of the package matched the Flathub app. Its broad grants need three, so the app runs without them. With `--device=all became --device=dri`, it has the GPU but no other device. Game controllers and other input devices may not work. | If the package is that app, set the `apps.<name>.appId` line the report gives ([Confirming an app ID](configuration.md#confirming-an-app-id)). Otherwise grant only the directories it needs. |
| `CHECK: host-escape grants not applied: <grants>` | Flathub grants that flatnix does not take from the database ([What a package can claim](flatpak-comparison.md#what-a-package-can-claim)). | Grant them with `apps.<name>.permissions` if you want Flatpak's behaviour for this app. |
| `NOTE: tray names kept from the dropped wildcards: <names>` | A dropped wildcard such as `org.kde.*=own` covered the tray names. flatnix keeps those ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)). | Nothing if the tray icon shows. Otherwise find the refused name ([An app fails when it asks for a bus name](#an-app-fails-when-it-asks-for-a-bus-name)) and grant that exact name. |
| `NOTE: may own its own ID <ID> (Flathub's ID differs only in case)` | The package's own ID differs from its Flathub ID only in case (meld: `org.gnome.Meld` and `org.gnome.meld`). The app may own `<ID>.*` as well, so its single-instance name works ([architecture.md 5.2](architecture.md#52-app-id-resolution-per-group)). | Nothing. |
| `CHECK: own ID <id> refused (<reason>). The app runs as <appId> ...` | The package's own ID lies in a reserved bus-name namespace, covers or lies below a desktop shell's name, or lies above a Flathub app's ID. The app then runs under another ID ([architecture.md 5.2](architecture.md#52-app-id-resolution-per-group)). A GApplication or KDBusService app still registers `<id>` and exits at start with `Failed to register`. | Nothing if the app starts. Otherwise set `apps.<name>.appId` to an ID that is not refused, or exclude the package. |
| `CHECK: the package declares the app ID <id> but runs as <appId> ...` | The package's own ID differs from the Flathub (or configured) app ID in more than case, so the implicit `--own=<appId>.*` does not cover it. An app that registers `<id>` on D-Bus exits at start with `Failed to register`. | Nothing if the app starts. Otherwise grant exactly that name: `apps.<name>.permissions = [ "--own-name=<id>" ]`. |
| `NOTE: its Chromium asks for the tray name org.freedesktop.StatusNotifierItem-<pid>-<n>, which the profile does not grant ...` | The app runs Chromium 150 to 152 (Electron 43 or 44), and its profile lets it see the tray watcher but not own that name. See [Electron tray icons](#electron-tray-icons). | Nothing if the tray icon shows. Otherwise grant the name the line gives. |
| `CHECK: links <package>, whose session D-Bus services its profile hides: <names>` | The app links a library whose package ships a session D-Bus service, and its profile does not let it reach that name. The app then talks to the host's instance of that service, if any. Flathub's build often bundles such a service inside the app and renames it under the app ID. See [An app cannot reach a service it links](#an-app-cannot-reach-a-service-it-links). | Nothing if the app works. Otherwise grant the names the line lists. |
| `CHECK: not meaningfully sandboxed: <grant> reaches the raw session bus and the compositor, PipeWire and PulseAudio sockets in your runtime directory, even read-only` | The app keeps a `host` or `host-root` grant, in any mode, from Flathub or from your configuration. It binds the host's `/` with your runtime directory at `/run/host/root` ([security-tradeoffs.md 6.2](security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root)). | Replace it with the directories the app needs. Remove a grant you added. To revoke Flathub's, set `apps.<name>.permissions = [ "--nofilesystem=host" "--filesystem=xdg-documents" ]`. `host:ro` is no safer. |
| `NOTE: write access to your home (<grants>): can run code outside the sandbox (as under Flatpak)` | The app keeps a writable `home`, `xdg-config` or `xdg-data` grant (or `~/.config`, `~/.local`, `~/.local/share`) of its Flathub entry. It can change shell start-up files, autostart entries and user units. | Narrow it with `apps.<name>.permissions = [ "--nofilesystem=<grant>" ]` (the grant the line names) and the directories the app needs. |
| `NOTE: broad Flathub filesystem grant: <grants>` | The app keeps another broad grant of its Flathub entry: a read-only `home`, `xdg-config` or `xdg-data`, or `host-os`. flatnix applies these as Flatpak does. | If the app does not need it, revoke each grant listed, by name (`apps.<name>.permissions = [ "--nofilesystem=home" ]` for `home`), and add back the directories it needs. See [security-tradeoffs.md 4.2](security-tradeoffs/04-identity-permissions-and-data.md#42-flathubs-broad-grants-and-warnbroadgrants). |
| `NOTE: write access to files of other programs (<grants>): those programs may run code from there (as under Flatpak)` | The app keeps a writable grant of its Flathub entry. It reaches another app's data directory, a Snap app's home, a host tool's files such as `~/.kube` or a home directory by its absolute path ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)). | Nothing if you use the app for those files. A game launcher needs `xdg-data/umu` for its runtime. Otherwise revoke each grant listed, by name (`apps.<name>.permissions = [ "--nofilesystem=~/.kube" ]`). |
| `NOTE: binary app (<kind>) with broad grants: <grants>` | The package's `meta.sourceProvenance` says that it repackages binaries, and the app keeps broad grants ([security-tradeoffs.md 4.13](security-tradeoffs/04-identity-permissions-and-data.md#413-source-provenance-is-the-package-maintainers-claim)). | Nothing if you trust the vendor with these files. Otherwise revoke the grants as above. |
| `NOTE: Secret Service access (<name>=talk): can read every password stored in your unlocked keyrings, not only its own (as under Flatpak)` | The app may talk to the Secret Service (`org.freedesktop.secrets`) or KWallet, from its Flathub entry or your configuration. These services do not keep one app's secrets from another's ([security-tradeoffs.md 4.18](security-tradeoffs/04-identity-permissions-and-data.md#418-secret-service-access-every-unlocked-password-as-under-flatpak)). | Nothing if you trust the app with your stored passwords. Otherwise add the `--no-talk-name=<name>` the line gives to `apps.<name>.permissions`. The app then keeps its own logins elsewhere or asks again. |
| `NOTE: provides the Secret Service (org.freedesktop.secrets=own)` | The app is a password manager that can serve the Secret Service. While it runs, other apps' stored passwords go to it. | Nothing, if that is why you installed it. |
| `NOTE: narrowed: <grant> -> <replacement>, FileChooser portal (...)` | With `strictness = "narrowed"`, a rule of `lib/data/narrowing.json` replaced this broad Flathub grant. The evidence names the program and the library that carry the FileChooser portal's client code. | If the app no longer finds files it opens by path, add the folders it needs with `apps.<name>.permissions`, or set `apps.<name>.strictness = "flathub"`. See [Narrowing by rule](configuration.md#narrowing-by-rule-strictness--narrowed). |
| `NOTE: not narrowed: <grant> (<reason>)` | With `strictness = "narrowed"`, this broad grant stays. Either no rule covers it, the app has no FileChooser portal client code, you acknowledged it, or your `apps.<name>.permissions` grant or revoke it. | Nothing, or narrow it by hand as for `NOTE: broad Flathub filesystem grant`. |
| `NOTE: writable home grant added by security.flatnix.apps.<name>...` | A writable grant into your home directory that your configuration added. | See [Sharing data with unsandboxed programs](configuration.md#sharing-data-with-unsandboxed-programs). |
| `NOTE: runtime-directory grant added by security.flatnix.apps.<name>...` | A grant into `$XDG_RUNTIME_DIR` that your configuration added, read-only ones included. A `host` or `host-root` grant carries it too, and gets the `not meaningfully sandboxed` line instead. | The same. |
| `NOTE: compositor IPC socket: runs programs outside any sandbox. Added by security.flatnix.apps.<name>...` | Your configuration grants Hyprland's, sway's, niri's or i3's IPC socket. Flathub's own grants of them are dropped ([security-tradeoffs.md 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)). | Keep it only for a compositor tool you trust as much as an unsandboxed one. |
| `NOTE: Flathub renamed <old> to <new> ...`, `NOTE: Flathub moved <old> to <new> ...`, `NOTE: end-of-life on Flathub: ...` | Flathub marks the app end-of-life or renamed it. | Nothing, usually. [End-of-life apps and renamed apps](updates.md#3-end-of-life-apps-and-renamed-apps) explains which ID the app keeps and when its data moves. |
| `CHECK: one app ID for several packages` (a section at the end) | Packages of the report resolved to one app ID that is not a Flathub match. They share `~/.var/app/<appId>` and portal permissions. In one list the configuration does not build ([Two packages with one app ID](#two-packages-with-one-app-id)). The report also lists packages of different lists, such as a system package and a user's. | Give one of them an `apps.<name>.appId`. |

The section "Broad filesystem grants kept from Flathub" at the end lists
every app with a broad Flathub grant, `host` included.
`warnBroadGrants = true` also lists them in one evaluation warning, for the
app IDs that are known at evaluation time. With `broadGrantsCheck = "error"`
a grant that no `apps.<name>.acknowledgedBroadGrants` lists fails the build
instead. The report then shows the package as `error` with the message,
which names the lines that fix it.

### What stays unsandboxed

| Report line | Meaning | What to do |
|---|---|---|
| `CHECK: system component. Its desktop entries <files> stay UNSANDBOXED` | A system component whose launcher entries stay unsandboxed. | `extraPackagesToWrap` forces wrapping. |
| `CHECK: launcher entries <files> stay UNSANDBOXED (<reason>)` | Launcher entries that stay unsandboxed, such as a launcher script that starts an app by store path, or an entry your configuration did not write. The evidence says why. | Check the `Exec` lines in `Unsandboxed: launcher entries`. |
| `NOTE: D-Bus services removed: <names>` | The wrapper removed these D-Bus services. Their names are not under the app ID, so Flatpak would not export them either. | Exclude the package if it is a desktop service. |
| `UNSANDBOXED desktop component` | A detected desktop component, left unsandboxed because `desktopComponents = "unsandboxed"` is set, with its evidence. | Check the evidence. Removing the setting (the default `sandboxed`) or `extraPackagesToWrap` sandboxes it. |
| `CHECK: desktop component <package> is SANDBOXED` | A detected desktop component, sandboxed by default (`desktopComponents = sandboxed`) or by `extraPackagesToWrap`. | It may not work. If it is your panel, launcher or notification daemon and you trust it, add the `exclude` entry the line names. It then runs unsandboxed. |
| `(desktop component <name> stays UNSANDBOXED: <evidence>)` | A desktop component inside this package stays unsandboxed. | Check the evidence, as above. |
| `CHECK: udev rules <files> start programs outside the sandbox` | udev runs these programs as root if the package is in `services.udev.packages`. | Read the rules before you add the package there. |
| `CHECK: system units <files> run outside the sandbox` | systemd runs these units without the sandbox if the package is in `systemd.packages`. | Read the units before you add the package there. |
| `CHECK: left out of the wrapper: <files>. systemd would run them outside the sandbox` | The wrapper leaves out systemd files that would start the package's programs without the sandbox ([security-tradeoffs.md 5.8](security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)). | Nothing if you don't need them. Otherwise take the files from the original package, as that page shows. |
| `NOTE: left out of the wrapper: native messaging hosts <files>` | A browser would start the programs of these hosts without the sandbox. | See [A browser extension no longer finds its program](#a-browser-extension-no-longer-finds-its-program). |
| `CHECK: systemd can start these files of the flatnix wrapper <name> outside the sandbox: <files>` | A combined package holds an app that is already wrapped, with systemd files of it. | Keep the package out of `systemd.packages` if you don't need these units. |
| `NOTE: <name> stays UNSANDBOXED (<reason>)` | A package inside a combined package stays unsandboxed. You or flatnix's own list excludes it, or `onlyListedApps` is on and you did not list it. It is a `CHECK` for any other reason, such as a system component. | Nothing for your own `exclude` or `enable = false`. Otherwise list the package in `exclude` to accept it. |
| `NOTE: programs of <package>, which has no app, run outside the sandbox: <files>` | A combined package holds programs of a package without an app. | Wrap a program with a [CLI sandbox](cli-sandbox.md) if you want it confined. |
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
| `CHECK: Chromium's own sandbox is DISABLED` | `chromiumSandbox = "disabled"`: renderers are isolated only by the flatnix sandbox. | `chromiumSandbox = "zypak"` keeps it. It needs Spawn. |
| `CHECK: Chromium/Electron app (...). Its own sandbox cannot start in flatnix without zypak. It may need --no-sandbox` | The package carries Chromium's sandbox code, but none of its apps got a Chromium sandbox mode (`zypak` or `disabled`). | The program may need `--no-sandbox`. See [Chromium and Electron apps](apps.md#chromium-and-electron-apps). |
| `NOTE: Chromium's own sandbox kept through zypak` | The renderers share a Spawn sub-sandbox, where Chromium's own filter applies too. | Nothing. |
| `NOTE: Gecko app: ...` | Gecko's own sandbox works partly or fully. | See [Firefox-based browsers](apps.md#firefox-based-browsers). |
| `CHECK: user namespaces allowed (allowUserNamespaces)` | The app can create user namespaces and `chroot`. | See [Report lines for Gecko apps](apps.md#report-lines-for-gecko-apps). |
| `NOTE: direct PipeWire socket withheld because of allowUserNamespaces (...)` | The app's profile granted PipeWire's socket, and flatnix took it away because the app can `chroot`. | Nothing for Gecko browsers. If the app needs a direct connection, see [The PipeWire socket is withheld](apps.md#the-pipewire-socket-is-withheld). |

### Portals and Spawn

| Report line | Meaning | What to do |
|---|---|---|
| `NOTE: DynamicLauncher portal reachable (apps.<name>.dynamicLauncher)` | The app can add launchers to the menu, as every app can under Flatpak. In flatnix the portal is opt-in. | Keep it only for apps whose launchers you want ([The DynamicLauncher portal is opt-in](desktop-integration.md#the-dynamiclauncher-portal-is-opt-in)). |
| `CHECK: DynamicLauncher portal reachable .... The flatpak shim is off: ...` | The app can add launchers to the menu, but the `flatpak` shim is off. They don't start, or they start an installed Flatpak of the same ID with that Flatpak's permissions. | Set `flatpakShim.enable = true`, or remove `dynamicLauncher` ([The `flatpak` shim](desktop-integration.md#the-flatpak-shim)). |
| `CHECK: Spawn access <access> but Spawn is <status>. Its Spawn calls fail` | `apps.<name>.spawn` asks for Spawn, but Spawn is not wired. | See [Next to a real Flatpak](configuration.md#next-to-a-real-flatpak). |
| `NOTE: Spawn access all (apps.<name>.spawn): ...` | The app may relaunch itself through Spawn with a `/usr` and `/app` of its choosing. A sub-process that confined itself can start an unconfined copy that way. | Keep `all` only for apps that relaunch themselves, such as Steam, where this line is expected ([security-tradeoffs.md §3.3](security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)). |
| `CHECK: Spawn with allowUserNamespaces: ...` | The app has Spawn access and `allowUserNamespaces`. Its Spawn requests that join its pid namespace (`EXPOSE_PIDS`, `SHARE_PIDS`) exit 125. | Remove `allowUserNamespaces` if the app needs such requests, for example Steam's pressure-vessel ([Cost 3](apps.md#cost-3-spawn-requests-that-would-join-the-apps-namespaces-are-refused)). |

### X11 and Landlock

| Report line | Meaning | What to do |
|---|---|---|
| `NOTE: X11 app: can read input of other X11 apps` | An app without Wayland keeps X11. | Consider a Wayland-capable alternative, or `x11 = "deny"`. |
| `NOTE: X11 kept: <program> uses X11 (imports <symbol>) and has no Wayland client code` | The app declares Wayland and X11, and keeps X11 because it is an X11-only client. | If it has a Wayland backend, set `apps.<name>.x11 = "wayland-preferred"`. |
| `NOTE: X11 kept: <wrapper> sets <NAME>=<value>, which selects X11 whatever Wayland code the app has` | The app declares Wayland and X11, and its wrapper, desktop entry or own environment selects the toolkit's X11 backend. | If the app works on Wayland without that setting, set `apps.<name>.x11 = "wayland-preferred"`. A value in its own environment can be unset with `apps.<name>.environment.<NAME> = null`. |
| `NOTE: X11 kept (fhs.x11 = declared)` | An FHS-mode app that declares Wayland and X11 keeps X11, because your configuration sets [`fhs.x11 = "declared"`](apps.md#apps-that-need-x11). | If it works on Wayland, set `apps.<name>.x11 = "wayland-preferred"`. |
| `NOTE: x11 -> fallback-x11 (<mode>): ... (Wayland client support: <evidence>)` | The X11 policy rewrote the app's X11 grant: no X11 while Wayland is available. The build found Wayland client code, so the app most likely opens a Wayland window. | If the app shows no window, set `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)). |
| `CHECK: x11 -> fallback-x11 (<mode>)` | The same, without the build's search for Wayland client code. | If the app shows no window, set `apps.<name>.x11 = "flatpak"` ([Apps that need X11](apps.md#apps-that-need-x11)). |
| `CHECK: X11 removed (<mode>)` | The same, and the build found neither Wayland window code nor X11-only evidence (or its search was incomplete), so the app may need X11. | The same. |
| `CHECK: fallback-x11 without wayland: no display on a Wayland session` | The app declares `fallback-x11` but not Wayland, so it has no display on a Wayland session. Flatpak behaves the same. | If the app supports Wayland, grant it with `apps.<name>.permissions = [ "--socket=wayland" ]`. |
| `CHECK: X11 denied and no Wayland socket: the app will not start` | The app does not declare Wayland, so `x11 = "deny"` leaves it without a display. | Set `apps.<name>.x11 = "wayland-preferred"` to give this app its X11 back. |
| `NOTE: X11 denied (x11 = deny)` | The app gets no X11. | Nothing. |
| `NOTE: X11 + network: abstract-socket scoping off (Landlock scopes signals only, Flatpak scopes neither)` | An app with X11 and the network keeps the host's abstract sockets. | See [Landlock IPC scoping](flatpak-comparison.md#landlock-ipc-scoping). |
| `NOTE: X11 withheld, but landlock = off with the network` | The policy withholds X11, but `landlock = "off"` leaves the X server's abstract socket reachable. | Turn Landlock on for the app. |
| `NOTE: landlock = off with the network` | The app shares the network and has `landlock = "off"`. A `--share-if=network:` condition that can hold counts too. Without IPC scopes the host's abstract unix sockets stay reachable, as under Flatpak: the X server, other sandboxes, legacy D-Bus or IBus. | Remove `apps.<name>.landlock = "off"` unless the app needs those sockets ([trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)). |
| `CHECK: configured kernel <version> is older than 6.12` | The NixOS configuration boots a kernel without Landlock ABI 6. Every app with the network reaches the host's abstract unix sockets, as under Flatpak. Apps with `landlock = "require"` refuse to start, and so do `x11 = "deny"` apps with the network. | Nothing, if you pin that kernel on purpose. Otherwise use a 6.12 or later kernel ([trade-off 1.2](security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)). |
| `NOTE: X11 withheld, but network + home access` | An X server on TCP stays usable to an app that has the network and can read the X authority cookie. | See [X11 over TCP](apps.md#x11-over-tcp). |

### io_uring

| Report line | Meaning | What to do |
|---|---|---|
| `NOTE: io_uring denied (hardening.ioUring = deny): ...` | `hardening.ioUring` or `apps.<name>.ioUring` is `deny`, so `io_uring_setup` returns `ENOSYS` in this app. | Usually nothing. If the app fails because of it, set `apps.<name>.ioUring = "allow"` ([trade-off 1.5](security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)). |
| `NOTE: ephemeral (apps.<name>.ephemeral): ...` | The app starts with a fresh, memory-backed `~/.var/app/<appId>` that is deleted when it exits. | Nothing. Remove `ephemeral` to keep the app's data ([Ephemeral runs](configuration.md#ephemeral-runs)). |
| `NOTE: resource limits (apps.<name>.limits): ...` | The app's systemd scope, and each of its Spawn sub-sandboxes, have these limits. | Usually nothing. If the app runs out of memory or processes, raise the limit ([Resource limits](configuration.md#resource-limits)). |

### `buildFHSEnv` packages

| Report line | Meaning | What to do |
|---|---|---|
| `CHECK: FHS mode. The package's own bubblewrap options are not applied: <options>` | flatnix never applies a package's own sandbox options. | Grant what is needed with `apps.<name>.extraBinds` or `permissions` ([`buildFHSEnv` packages](apps.md#buildfhsenv-packages)). |
| `CHECK: FHS multi-arch root. The multiarch seccomp filter is on` | 32-bit system calls are allowed and socket families are not filtered. | `apps.<name>.permissions = [ "--disallow=multiarch" ]` if no 32-bit program runs. |

### 32-bit programs

| Report line | Meaning | What to do |
|---|---|---|
| `NOTE: the multiarch seccomp filter is on (granted by: <layers>, ...)` | The matched Flathub entry or your configuration turned on the filter for 32-bit code, as Flatpak does. A `CHECK` when one of the layers is flatnix's own data (`nix-overrides:`, `nix-fhs:`). It also stops socket-family filtering and allows `modify_ldt`. | If no 32-bit program runs, remove the multiarch grant with `apps.<name>.permissions = [ "--disallow=multiarch" ]`. A wrong guess shows up as `Bad system call` in the 32-bit program ([security-tradeoffs.md 1.3](security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)). |
| `CHECK: <path> is a 32-bit program: without multiarch seccomp kills it (Bad system call)` | The package ships a dynamically linked 32-bit program, and the profile has no multiarch grant. | Add `apps.<name>.permissions = [ "--allow=multiarch" ]` only if that program must run ([32-bit programs outside FHS mode](apps.md#32-bit-programs-outside-fhs-mode)). |
| `CHECK: <path> is a 32-bit program: multiarch is granted only if <conditions>, ...` | The same, but a `--allow-if=multiarch:<condition>` grant turns the filter on only where the condition holds at run time. | Add `--allow=multiarch` if the program must also run where the condition is false. |
| `NOTE: the search for 32-bit programs stopped at a bound` | The search stopped at a limit, so there may be more 32-bit programs than the ones named. It stops after eight programs, after four wrapper hops and at the per-package file and depth limits. It also stops at a wrapper that names more store programs than it follows. This line only appears together with a named program. | The same. |

### Other sections

- `Host theming` lists the apps with host theming on and off.
- `cli sandboxes` lists the CLI sandboxes and their grants. `allowNixDaemon`,
  `allowUserNamespaces`, the whole Nix store and host-executed paths left
  writable get a `CHECK` ([Using CLI
  sandboxes](cli-sandbox.md#using-cli-sandboxes)).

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
not on `PATH`. Take it from the script for the commands below that call it:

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
Permission lines that would have allowed it. Read each one before you add it, because the app chose what it asked for. The key can be the package name or the app ID (apps.<name>.permissions):
  security.flatnix.apps."org.example.App".permissions = [
    "--talk-name=org.example.Service"  # org.example.Service.Frob refused 2 times
    "--own-name=org.kde.StatusNotifierItem-2-1"  # RequestName refused once. CHECK: not under org.example.App, owning it lets the app answer as that service to every program that calls it
  ];
Not suggested, on purpose:
  org.kde.KWin (--talk-name, refused once): host-escape name (the service behind org.kde.KWin runs code or injects input on the host for its caller, see docs/security-tradeoffs/04-identity-permissions-and-data.md, 4.3)
This covers only what this run did: a feature you did not use is missing. Not recorded: the system and accessibility buses, files, the network (docs/troubleshooting.md#audit-mode).
end of the flatnix audit of org.example.App (printed after the sandbox exited, text the app printed is above it)
```

What it records:

- A message to a name the app may not see, which the proxy hides. The app
  gets `ServiceUnknown`, or `NameHasNoOwner` for a call that may not start
  the service. The line is `--talk-name=<name>`.
- A request to own a name the app may not own. The line is
  `--own-name=<name>`. It is marked `CHECK` when the name is not the app ID
  or below it. An app that owns a name can answer as that service to every
  program on the host that calls it. With `org.freedesktop.Notifications` or
  `org.freedesktop.secrets` it can read what other programs send there.
- `StartServiceByName` of a name the app may not talk to. The line is
  `--talk-name=<name>`.
- A refused message to a name the app can see. Either its call rules refused
  the method, such as the portal rules, or the app has the name only with
  `--see-name`, which refuses every call. The log does not say which, so
  these have no line. If the app has the name with `--see-name`,
  `--talk-name=<name>` would allow the call. First check why it was given
  only see access.

Read each line before you add it. The app chooses which names it asks for,
so a line only records what it tried. Some names are never offered as a
line, only named with the reason:

- host-escape names, whose services run code or inject input on the host
  ([trade-off 4.3](security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub))
- portal names (`org.freedesktop.portal.*`), which every app reaches
  already. The portal options, such as `apps.<name>.spawn`, decide which
  portal calls it may make.
- portal backends (`org.freedesktop.impl.portal.*`), which an app reaches
  only through the portal that asks the user

Other names that give power over the host are printed as lines. An app that
can write settings through `ca.desrt.dconf` can, for example, set a custom
keyboard shortcut command. The same goes for a terminal's D-Bus interface,
or any service that runs what it is told. Look up every name you do not know
before you add it.

The report goes to the same stderr as the app's own output, and the app can
print text that looks like a report. The real report is the last block. It
is printed after the sandbox has exited and ends with
`end of the flatnix audit of <app ID>`. A line that offers a host-escape
name is never real.

Audit mode grants nothing and writes no file. The app runs with the same
sandbox as without it. The only change is `--log` on the session bus proxy.
It covers only what the run did, so use the features you need while it runs.

Audit mode does not cover:

- The system bus and the accessibility bus. The proxy writes one log for all
  buses and does not say which bus a line belongs to. Audit mode therefore
  logs the session bus only and ignores `FLATNIX_LOG_DBUS=system` and `a11y`
  while it runs.
- Files the app could not find, and network use.
- An app with the whole session bus (`--socket=session-bus`) or without one.
  There is nothing to audit, and the launcher says so at start.

`FLATNIX_LOG_DBUS=session` still prints the proxy's log on stdout. While
audit mode runs, `notifyBlocked` sends no notifications for that launch.

## Inspecting the effective permissions

`flatnix info <appId> --show-permissions` prints the permissions a launch of
the app applies, in the format of `flatpak info --show-permissions`.
`flatnix-run --show-permissions <appId>` does the same. `flatnix list` shows
the app IDs. GNOME Calculator, for example, gets a window, the GPU and the
network, but no host files and no bus names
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
   options
2. the runtime overrides, if `runtimeOverrides` is on
3. the restrictions of your `flatpak override` and Flatseal files
4. the X11 policy

The command uses the launcher's own code, so a broken override file fails
here as it fails a launch. Restrictions taken from Flatpak's files are
listed on stderr. Grants in those files are not applied. The command lists
them after the permissions, as comments under
`# Not applied: grants in Flatpak override files`, and a launch names them
in one warning
([security-tradeoffs.md 4.6](security-tradeoffs/04-identity-permissions-and-data.md#46-flatpak-override-files-restrictions-only-fail-closed)).

`flatnix info <appId> --file-access <path>` answers like
`flatpak info --file-access`: `hidden`, `read-only` or `read-write` for a
host path. `flatnix-run --file-access <path> <appId>` does the same. The
answer comes from those permissions, the app's own `~/.var/app/<appId>` and
your `extraBinds`. For an app that Flathub renamed, it also covers the old
`~/.var/app/<old ID>`, which a launch exposes too
([updates.md §3.2](updates.md)). Flatpak's `--file-access` leaves that out.
It does not cover the read-only Nix store paths the app runs from, nor files
the app gets through the FileChooser portal. It is not available for CLI
sandboxes.

Both commands only read files. They look the app ID up as
`flatnix/<appId>.profile.json` in `$XDG_DATA_DIRS` and
`/run/current-system/sw/share`. The NixOS module links `share/flatnix` into
the system and per-user profiles for this. `flatnix info` and the `flatpak`
shim's `flatpak info --show-permissions` and `--file-access=<path>` print the
same answers. They look in the app index (`/etc/flatnix/apps.json`), as the
shim's `flatpak run` does. `flatnix info` then also looks in
`$XDG_DATA_DIRS`.

An app of [deferred-apps](https://github.com/WitteShadovv/deferred-apps) in
recipe mode gets its sandbox at its first start. From then on the `flatnix`
command and the shim answer as for an installed app. `flatnix-run` takes the
profile that `flatnix list --columns=application,profile` prints, with
`--profile`. Before the first start `flatnix list` shows the app with the word
`not-started` instead of `flatnix`:

```console
$ flatnix list
name	application	version	branch	installation
gnome-calculator	org.gnome.Calculator	50.0	stable	flatnix
vlc	org.videolan.VLC	3.0.21	-	not-started
```

The app ID is the one that flatnix expects from the configuration. A `-` stands
for what only the sandbox tells. `flatnix info vlc` prints the same facts with
exit status 0. The permissions, the ref, the location and the runtime are known
after the first start. Before it the options that ask for them exit with 1. An
update or a garbage collection can remove the sandbox until the next start. The
word `unknown` means that Nix could not look the app up, or that two launchers
have the app with different settings. A warning says why.
A script that wants only the apps with a sandbox takes the rows with `flatnix` in
the `installation` column. Nothing is built or downloaded for these answers.

An app that is installed only through desktop entries that start it, such as
Home Manager's `xdg.desktopEntries`, has a profile per entry,
`flatnix/<appId>@<entry>.profile.json`. The commands take the first, with a
warning, if all hold the same sandbox. Otherwise they ask for `--profile`.
`flatnix-run --profile "$P"` names a profile directly. `flatnix info` does not
have this option. You need it when two installed packages carry the same app
ID.

## Exit codes

| Status | Meaning |
|---|---|
| `125` | A bad profile, a bad command line or a refused command. |
| `126` | Sandbox setup failed (D-Bus proxy, instance directory, `bwrap`). |
| `127` | The command was not found. |
| other | The app's own exit status (128+N when it died of signal N). |

The launcher waits for the sandbox and forwards signals to it. `timeout`,
`kill <launcher pid>`, ^C and ^Z behave as for an unsandboxed program, and
terminal programs keep their terminal
([architecture.md §6.12](architecture.md#612-processes-signals-exit-status-and-the-terminal)).

## Comparing with Flatpak

The differential probe in [`tests/probe/`](../tests/probe/README.md)
compares what an app sees under flatnix and under real Flatpak.
