# Desktop integration

This page is about how sandboxed apps fit into your desktop. Read it if an
app's autostart entry or web-app launcher does not work or if apps do not
follow your theme. It also helps if you keep Flatpak installed next to flatnix.

- [Background apps, autostart and launchers](#background-apps-autostart-and-launchers)
- [Theming](#theming)

## Background apps, autostart and launchers

Two portals let an app arrange to be started later. Both write a
`flatpak run` command line that something else runs afterwards.

| Portal | What it writes | Who runs it |
|---|---|---|
| Background (`RequestBackground` with `autostart`) | `~/.config/autostart/<appId>.desktop` with `Exec=flatpak run --command=<cmd> <appId> <args>` | the session, or `systemd-xdg-autostart-generator`, at the next login |
| DynamicLauncher (`PrepareInstall`, `Install`, used for web apps and shortcuts) | a desktop entry in `~/.local/share/xdg-desktop-portal/applications/` with `Exec=flatpak run --command=<cmd> '<appId>' <args>` | you, from the menu |

flatnix serves these lines with its `flatpak` shim, described below.

### The DynamicLauncher portal is opt-in

Only apps with `security.flatnix.apps.<name>.dynamicLauncher = true` can call
the DynamicLauncher portal. With it, an app can add menu entries that run
`flatpak run` of itself. For every other app the D-Bus proxy answers
`AccessDenied`.

Apps that add their own menu entries need the option, such as browsers'
"install as app" and launchers for games or shortcuts. Without it they report
that the portal refused. Set it only for an app whose launchers you want. The
report marks that app with a `NOTE`.

Every other portal stays reachable, and so does the DynamicLauncher portal's
`version` property. This includes interfaces of a host portal newer than
flatnix. At each launch the launcher allows the `org.freedesktop.portal.<X>`
interfaces that the host's portal installs (`share/dbus-1/interfaces`), except
two: DynamicLauncher, and the Flatpak portal's own interface. That one carries
Spawn and follows the app's Spawn access
([The Spawn portal](configuration.md#the-spawn-portal)).

The launchers start the app only through the `flatpak` shim (below). While the
shim is off, they reach the real `flatpak`. They then don't start, or they start
an installed Flatpak of the same ID with that Flatpak's permissions
([security-tradeoffs.md §3.1](security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in)).
The build warns and names every app with the option, and the app's report line
becomes a `CHECK` that says that the shim is off. Turn the shim on or remove the
option to clear the warning.

Standalone Home Manager with the default `flatpakShim.enable = null` finds a
host `flatpak` only at run time. There the activation warning about a host
`flatpak` names these apps. The build does not warn and the report line stays a
`NOTE`.

Without the option, some session-bus `talk` or `own` grants are lowered to
`see`, with a warning at launch. These are the grants that cover the portal's
connection: `org.freedesktop.portal.Desktop`,
`org.freedesktop.background.Monitor`, or a wildcard such as
`org.freedesktop.portal.*`. The proxy would otherwise let every call through to
it. The other portals stay reachable. A wildcard loses `talk` to the other names
it covers, which then need their own grant. No Flathub app has such a grant
today. An app ID that covers those names (through its implicit
`--own=<appId>.*`) does not start without the option.

An app with `--socket=session-bus` reaches the portal either way. flatnix never
takes that grant from Flathub ([architecture.md §6.7](architecture.md#67-d-bus-proxy)).

Launchers installed through the DynamicLauncher portal get no `TryExec`, so they
stay in the menu after the app is removed. Starting one then fails.

### The `flatpak` shim

Both portals resolve the word `flatpak` through `PATH`. flatnix installs a
`flatpak` shim first in `PATH`. On NixOS it is in the system profile and in a
profile of its own ahead of all others. The login shell, the systemd user
manager and xdg-desktop-portal all find it, even when a user's profile has a
`flatpak`.

- `flatpak run` of the app ID of an installed flatnix app starts that app
  in its flatnix sandbox.
- Every other call (`flatpak install`, `flatpak run` of a real Flatpak app
  and others) goes to the real `flatpak` with its arguments unchanged.
- An app ID that is also installed as a real Flatpak belongs to the real one.
  `flatpak run` starts it, and so do its exported desktop entries and
  `exports/bin`. flatnix's own desktop entries start the flatnix app through
  `flatnix-run`.

Whether the shim is on depends on `flatpakShim.enable` and on whether
Flatpak is installed:

| | no Flatpak (default) | `services.flatpak.enable` |
|---|---|---|
| `flatpakShim.enable = null` | on | off, with a warning |
| `flatpakShim.enable = true` | on | on, in front of the system's `flatpak` |
| `flatpakShim.enable = false` | off | off |

Without a real `flatpak`, the shim answers `flatpak ps` and
`flatpak kill <appId|instance>` for flatnix instances itself. `kill` checks that
the process really is that instance's sandbox. Every other call exits 127 with a
message. With a real `flatpak`, `ps`, `kill` and the portal's background monitor
see flatnix instances directly.

The background monitor works in both cases. It kills an app that runs in the
background without the permission, and it shows the app's `SetStatus` message.

### Standalone Home Manager

Standalone Home Manager installs the shim in `home.packages`. With the default
`flatpakShim.enable = null`, a host `flatpak` found at run time takes every
call, and activation prints the warning. The shim looks in `PATH`,
`/run/current-system/sw/bin`, `/usr/local/bin`, `/usr/bin` and `/bin`.
Activation looks in those directories and in its own `PATH`.
`flatpakShim.enable = true` serves flatnix apps next to the host `flatpak`.

The shim is then in `~/.nix-profile/bin`. It is used only where that directory
comes before any other `flatpak` in `PATH`. The login shell usually has it,
through Nix's profile script. On many distributions the systemd user manager
does not, and `systemd-xdg-autostart-generator` and xdg-desktop-portal use that
one. `systemctl --user show-environment` shows its `PATH`.

If the shim serves flatnix apps but is not first there, activation warns. The
portal-written lines of flatnix apps would reach the `flatpak` found there, or
none. Put the profile first, for example with a file
`~/.config/environment.d/50-nix-profile.conf` containing:

```ini
PATH=$HOME/.nix-profile/bin:$PATH
```

Then log in again.

Inside NixOS, the NixOS setting decides, and the system's index includes
each user's Home Manager packages.

### What the shim accepts

The shim checks every `flatpak run` it serves for a flatnix app:

- **Only the app ID selects the app.** It is looked up in an index built from
  the installed packages. On NixOS that is `/etc/flatnix/apps.json`, with system
  packages for everyone, and `users.users.<name>.packages` and Home Manager
  packages for that user. Standalone Home Manager has an index in the store. The
  index and every profile must resolve into `/nix/store`. An app ID that only
  launcher entries with different sandboxes provide is refused. Two packages
  with one app ID in one list fail the build
  ([troubleshooting.md](troubleshooting.md#two-packages-with-one-app-id)).
- **An app of deferred-apps in recipe mode** counts as installed once its first
  start has made its sandbox. Before that, the shim starts nothing for it
  ([architecture.md §6.15](architecture.md)).
- `--command=<cmd>` must be a program name or an absolute path without `.` or
  `..`. It must be in the app's own closure, as for any flatnix launch. The
  arguments after the app ID go only to the sandboxed command. They can't choose
  another app, another profile or a host program.
- `--file-forwarding` is refused with exit status 125. No portal writes it, and
  flatnix's own desktop entries open files without it.
- `--arch` (and `<appId>/<arch>/<branch>`) must be the app's arch.
- `--branch`, `--user`, `--system` and `--installation` are accepted and
  ignored. A flatnix app has only the build that your configuration installed.
- `--no-a11y-bus`, `--a11y-bus` and `--no-documents-portal` are accepted only
  when the profile already says the same.
- Every other option (`--sandbox`, `--filesystem=`, `--devel`, `--env=`,
  `--cwd=` and others) is refused with exit status 125.

The shim also checks where the command line comes from. An app must not use its
autostart entry or its launchers to start another app, flatnix or Flatpak, or to
reach the real `flatpak`.

**When the shim can identify the desktop entry.** If the entry names an app, the
invocation must be `flatpak run` of that app, whether or not it is a flatnix
app. The shim can identify GLib's launch (including the portal's `Launch`,
`gio launch` and entries with `Terminal=true`) and a
`systemd-xdg-autostart-generator` unit. The entry names an app with `X-Flatpak`
or `X-XDP-Autostart`, which the portals write. The shim reads the entry as GLib
reads it. An entry with a key that only looks like one of these two is refused.

**When it can't.** Some launchers and autostart programs give no such signal
(rofi, fuzzel, Quickshell-based shells, dex, a shell). They get a stricter check
for command lines of the form the portals write, `flatpak run --command=...`
with `--command=` first. Such a line runs only if it is, word for word, the line
of an entry that the portals wrote for the requested app:

- an autostart entry (`~/.config/autostart/<appId>.desktop`)
- a launcher
  (`~/.local/share/xdg-desktop-portal/applications/<appId>.*.desktop`)

It does not matter how the launcher splits the line into words. Field codes such
as `%u` may be left out, empty or kept, but a launcher that fills in a file there
is refused. This check applies to every app ID, also those of real Flatpak apps,
whenever the shim is the `flatpak` that runs the line.

To run such a command yourself, put another option first, such as
`flatpak run --user --command=sh <appId>` or `--system`. Both are ignored for a
flatnix app. You can also use the app's desktop entry.

### Next to a real Flatpak

With `services.flatpak.enable` (standalone Home Manager: a host `flatpak`) the
shim is off unless you set `flatpakShim.enable = true`, and a warning says so.
The autostart entries and app-installed launchers of flatnix apps then reach
the real Flatpak. They fail or start a real Flatpak app of the same ID. The
real Flatpak also runs these lines without the shim's checks.

[Security trade-offs 3.5](security-tradeoffs/03-portals-and-process-creation.md#35-the-flatpak-shim) and
[3.1](security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in) have the risks.

## Theming

A Flatpak app sees the host's dark-mode preference, accent colour and font
settings through the Settings portal. It sees none of the host's theme files or
toolkit configuration. `security.flatnix.hostTheming` is on by default. It also
shows the sandbox the host's themes, toolkit configuration and selected Qt theme
plugins, read-only, at every launch.

Flatpak does not expose these. Every app can read:

- your GTK themes, KDE colour schemes, and the icon and cursor themes in your
  home directory
- your toolkit configuration: `~/.config/gtk-3.0` and `gtk-4.0` without GTK's
  `bookmarks`, `kdeglobals`, and the configuration and theme directories named
  like the selected Qt plugins

A Qt app also gets the Qt platform-theme and style plugins your environment
selects. They are code from your Nix profiles' store paths, never from a
writable directory. A symbolic link in the theme and configuration directories
is followed only into the store or into your theme directories.

An app that can write any of these directories (a `home` or `xdg-config` grant)
can already change what your unsandboxed GTK and Qt apps load.
`hostTheming = false` gives Flatpak's behaviour. See
[security trade-offs 6.1](security-tradeoffs/06-host-exposure.md#61-host-theming).

### What the sandbox sees

| Host | In the sandbox | Read by |
|---|---|---|
| GTK themes, KDE colour schemes and the theme directories of the selected Qt plugins of the system profile, `/etc/profiles/per-user/$USER` and `~/.nix-profile` (`share/{themes,color-schemes,<plugin key>}/<name>`) | `/run/host/share/<dir>/<name>`, `/run/host/profile-share/<n>/<dir>/<name>` | `gtk-theme-name`, `GTK_THEME`, KDE, Qt styles that search `$XDG_DATA_DIRS/<key>` |
| `$XDG_DATA_HOME/{themes,color-schemes,<plugin key>}/<name>` | `/run/host/user-share/<dir>/<name>` | GTK, KDE, Qt styles |
| `~/.themes/<name>`, `~/.icons/<name>` | `/run/host/user-home-share/{themes,icons}/<name>` | GTK, cursor themes (`~/.icons/default`) |
| `$XDG_CONFIG_HOME/gtk-3.0`, `gtk-4.0` (without `bookmarks` and `servers`) | the app's `$XDG_CONFIG_HOME/gtk-3.0`, `gtk-4.0` | `settings.ini`, `gtk.css` (libadwaita colours) |
| `$XDG_CONFIG_HOME/kdeglobals` | `/run/host/user-config/kdeglobals`, first in `XDG_CONFIG_DIRS` | KDE Frameworks (colour scheme) |
| `$XDG_CONFIG_HOME/<key>` for each key of the selected Qt plugins (case ignored) | the app's `$XDG_CONFIG_HOME/<key>` (absolute file paths in its top-level files rewritten to where the files are inside) | the selected platform theme or style |
| Qt platform-theme and style plugins the host selects, from `lib/qt-*/plugins` of the system profile, `/etc/profiles/per-user/$USER`, `~/.nix-profile` (and store entries of the host's `QT_PLUGIN_PATH`) | `/run/host/qt-plugins/<5\|6>/{platformthemes,styles}/<file>` (links to the plugin's store path, bound with its closure), last on `QT_PLUGIN_PATH` | Qt 5 and Qt 6 apps |

`XDG_DATA_DIRS` lists the new directories. `XCURSOR_PATH` lists every
`icons` directory of `XDG_DATA_DIRS`, for clients that load cursor themes
themselves. GTK 3.24.50 and later and GTK 4 ask the compositor through
`cursor-shape-v1` where it is supported.

`flatnixReport` lists the apps with host theming on and off at the end of
`report.txt`.

### GTK 3

GTK 3 themes follow the host. On Wayland GTK 3 takes the theme name from the
Settings portal, which reads it from dconf (`org.gnome.desktop.interface
gtk-theme`). Home Manager's `gtk.theme` sets that and `settings.ini`. The theme
itself must be installed in one of the places above, for example
`home.packages = [ pkgs.adw-gtk3 ];`.

### libadwaita and GTK 4

libadwaita and GTK 4 apps ignore GTK themes. Custom colours come from
`~/.config/gtk-4.0/gtk.css`. libadwaita 1.6 and later read CSS variables:

```css
:root { --headerbar-bg-color: #303030; --window-bg-color: #242424; }
```

libadwaita before 1.6 uses the older names, such as
`@define-color headerbar_bg_color ...`. Dark mode and the accent colour
come from the Settings portal either way.

### Qt

Qt apps follow what the host's environment selects. That is
`QT_QPA_PLATFORMTHEME` and `QT_STYLE_OVERRIDE` as the host sets them, and the
style that the platform theme's configuration names. The style is a value in its
`~/.config/<key>` files or in `kdeglobals` that is the key of a style plugin you
have. An app's own `[Environment]` can only narrow that, never add a key.

The launcher knows no plugin by name. It finds the plugin with that key in your
Nix profiles, from the plugin's own Qt metadata, as Qt does. It takes the variant
for the Qt major version in the app's closure and binds its store path and
closure read-only. It links the plugin into `/run/host/qt-plugins/<major>`, which
comes last on `QT_PLUGIN_PATH`, after the app's own plugins. Plugins of the same
package come along, such as a platform theme's own style plugin.

A plugin's settings and themes are found by the keys in the chosen plugins'
metadata: `~/.config/<key>` and `share/<key>` (case ignored). For the `qt6ct`
platform theme that is `~/.config/qt6ct`. Apps without Qt get none of them.
Paths in a plugin's settings are rewritten to resolve inside. A path to a store
file is bound with its closure, unless it belongs to a Nix profile, the system or
`/etc`.

A plugin is skipped (with a debug log line) unless it was linked against the
qtbase build in the app's closure. Theme plugins use Qt's private API, so a
mismatch could crash the app. Qt falls back to its default theme then.

NixOS's `qt.platformTheme` and `qt.style` and Home Manager's `qt` module install
the plugins into these profiles. `gtk3` and `xdgdesktopportal` are part of qtbase
and need nothing. Without a platform theme, a Qt 6 app inside a sandbox uses
`xdgdesktopportal` and follows the Settings portal's dark mode (Qt 6.5 and
later).

### Symbolic links

Links are resolved on the host. Home Manager's links (also two hops through
`home-manager-files`) are bound from their final store target. A link to a
theme in `~/.themes`, `$XDG_DATA_HOME/themes` or `~/.icons` is followed
too.

A link anywhere else, for example a dotfile manager's link to
`~/dotfiles/gtk-4.0`, is refused with a warning. Grant that directory with
`--filesystem=xdg-config/gtk-4.0:ro` instead.

Entries outside the store are opened without following links when they are
checked, and bound by fd (`--ro-bind-fd`). Swapping one for a link afterwards
mounts nothing. Nothing from `$XDG_RUNTIME_DIR` is ever mounted.

### The app's own GTK configuration

The app's own `~/.var/app/<appId>/config/gtk-3.0` and `gtk-4.0` are hidden while
host theming is on. The read-only host files are used instead, so GTK's file
chooser can't save bookmarks there. The app's files are never modified and come
back when host theming is off. The only write on the host is an empty mount-point
directory when the app's directory has none, as with Flatpak's
`--filesystem=xdg-config/gtk-4.0:ro` grant. A directory that the app's
permissions already grant (`xdg-config/gtk-3.0`) is left to the grant.

### Turning it off

`hostTheming = false`, globally or per app with `apps.<name>.hostTheming`,
gives Flatpak's behaviour. `QT_QPA_PLATFORMTHEME` and `QT_STYLE_OVERRIDE`
are still passed through, but only plugins in the app's own closure can
answer them.

### Limits

Flatpak's theme extensions (`org.gtk.Gtk3theme.*` and Kvantum) have no
equivalent in flatnix. Host theming mounts the host's themes and Qt theme
plugins instead.

A Qt plugin is used only when it was linked against the same qtbase build
that the app runs. With apps from another nixpkgs than your profiles'
plugins, qt5ct, qt6ct, Kvantum and KDE's platform theme do not apply. The
`gtk3` and `xdgdesktopportal` platform themes are part of qtbase and always
work.
