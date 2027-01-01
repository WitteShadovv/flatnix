# Changelog

All notable changes to flatnix are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Commit messages
follow [Conventional Commits](https://www.conventionalcommits.org/), and the
git history has the details.

## [Unreleased]

## [0.5.0] - 2027-01-01

Update from 0.4 and restart your apps afterwards, because fixes go only to the newest
release line. If you use Spotube, Jan, Proton Mail, Arduino IDE, Threema or Master PDF
Editor, read the first entry under Changed before you update. A rebuild can stop now at a
misspelled name in the Nix library or at `/run` as `dest` in a CLI sandbox.

### Added

- `security.flatnix.onlyListedApps = true` sandboxes only the apps you list, for example
  with `apps.firefox.enable = true`. Every other package stays as it is without flatnix
  and runs unsandboxed. `flatnix report` and `flatnix doctor` say how many those are
  ([how to use it](docs/configuration.md#sandbox-only-some-apps), #224).
- The report has a `NOTE` for apps that can write files from which other programs may run
  code. Examples are another app's data directory, `~/.kube` and `~/.wine`. About 30
  Flathub apps get it. Their permissions are the same as before
  ([why](docs/security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
- [Tested apps](docs/tested-apps.md) covers Flathub's 300 most installed apps. It was 100
  before.

### Changed

- Six apps have a new app ID and start with an empty data directory. Your old data stays
  in `~/.var/app/<old ID>`. Close the app and copy it with
  `flatnix-migrate --from-app-id <old ID> <new ID>`, or keep the old ID with
  `apps.<name>.appId`. If you have settings under Spotube's old ID, move them to
  `apps.spotube`. Settings in `apps` under the other five old IDs still apply, except
  `enable = false` ([updates](docs/updates.md#33-when-an-apps-id-changes)).

  | App | Old ID | New ID |
  |---|---|---|
  | Spotube | `com.github.KRTirtho.Spotube` | `org.spotube.spotube` |
  | Jan | `org.flatnix.jan` | `ai.jan.Jan` |
  | Proton Mail | `org.flatnix.protonmail-desktop` | `me.proton.Mail` |
  | Arduino IDE | `org.flatnix.arduino-ide` | `cc.arduino.IDE2` |
  | Threema | `org.flatnix.threema-desktop` | `ch.threema.threema-desktop` |
  | Master PDF Editor | `org.flatnix.masterpdfeditor` | `net.code_industry.MasterPDFEditor` |

  - Spotube follows its new ID on Flathub and keeps its permissions. The other five had
    the strict profile and now get what Flathub grants them, such as the network. Two
    broad permissions stay off until you set `apps.<name>.appId` to the new ID. These are
    your home directory for Arduino IDE and all devices for Arduino IDE, Proton Mail and
    Threema
    ([why](docs/security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)).
  - Jan also needs X11 in a Wayland session
    ([two settings](docs/apps.md#apps-that-need-x11)).
- Settings under `org.flatnix.<package name>` apply to that package even if the app got
  another ID long ago. Delete such an entry if you don't need it any more.
- The launcher and `flatnix-migrate` read only `/etc/nix` when they ask Nix for store
  paths. `NIX_CONF_DIR` of your session no longer has an effect there.
- With `security.flatnix.enable = false`, wrappers from
  `config.security.flatnix.wrapPackage` no longer cause a warning at every rebuild. The
  warning about wrappers of the library now suggests `onlyListedApps` (#224).

### Fixed

Apps:

- You get a warning when the files that an app saves would be lost. This happens if
  `~/.config/user-dirs.dirs` does not name the app's download directory or if that
  directory does not exist. The message says what to do. A notification, `flatnix info`
  and `flatnix doctor` say it too. There is also a warning if flatnix can't create the
  directory of a `:create` permission, for example because its disk is not mounted
  ([saved files are gone](docs/troubleshooting.md#saved-files-are-gone)).
- `extraBinds` or a `!path` permission can cover a file, directory or device that every
  sandbox has. Helper sandboxes no longer get it either. Chromium browsers and other apps
  start such sandboxes below their own
  ([spawn.md](docs/spawn.md#54-narrowing-invariant-i9)).
- Those helper sandboxes also get `/dev/ntsync` and the machine ID on hosts that keep it
  only in `/var/lib/dbus/machine-id`
  ([spawn.md](docs/spawn.md#52-sandbox-mode-sandbox-zypak)).
- Apps with `devices=all` can write to `/dev/shm` on a host where it is a link to
  `/run/shm`. The launcher warns if it links to another place, and `flatnix info
  --file-access` now agrees with a launch about `/dev/shm`.
- A launch warns about an unknown name in an override file, such as `shared=!netwrk`, and
  suggests the valid one. Override files are read only with
  `security.flatnix.runtimeOverrides = true`
  ([architecture](docs/architecture.md#611-hardening-beyond-flatpak-all-)).

Configuration:

- The Nix library refuses misspelled names and suggests the right one. This covers
  arguments, settings, `overrides` and the fields of a bind. Before,
  `overrides.swayimg.netwrok = "no-lan"` left the app on the host's network, and
  `readonly` instead of `readOnly` in a bind left the paths writable. NixOS and Home
  Manager options already refused such names
  ([interfaces](docs/interfaces.md#4-nix-library-libdefaultnix)).
- `binds` of a CLI sandbox no longer accept `/run`, `/run/user`, the runtime directory and
  flatnix's own files below them as `dest`. Choose a path of your own there, such as
  `/run/my-tool`. The build stops at a `dest` that the launcher would refuse. An `optional`
  entry is checked only at the start. The launcher also refuses these places for
  `extraBinds`, as the build did before
  ([cli-sandbox.md](docs/cli-sandbox.md#55-base-context-sockets-and-buses)).
- Brave, Vivaldi, Edge, Opera and other apps with a private `~/.pki` no longer cause a
  warning about `/etc/pki/tls/certs/ca-bundle.crt` at each rebuild. They can read that
  file.
- The message about a desktop component names the right entry for `exclude`. It was wrong
  for some packages whose `pname` is shorter than their name.

Tools:

- `flatnix list`, `flatnix info`, `flatnix cves` and the `flatpak` command know the apps of
  [deferred-apps](https://github.com/WitteShadovv/deferred-apps) in recipe mode. After its
  first start such an app counts like an installed one. Before that `flatnix list` shows it
  as `not-started`
  ([troubleshooting](docs/troubleshooting.md#inspecting-the-effective-permissions)).
- Messages name `flatnix-migrate`, `flatnix doctor` and `flatnix list` only if you have
  them. With the library alone you don't
  ([library](docs/configuration.md#using-the-library-without-the-modules)).

Documentation:

- If you also use Flatpak, don't run `flatpak uninstall --delete-data`. It can delete the
  data of your flatnix apps ([details](docs/migrating.md#flatpak-can-delete-the-data),
  #337).

## [0.4.2] - 2026-12-31

Update if you use browsers or Electron apps. Leftover processes of their helper sandboxes
could pile up. Restart your apps afterwards.

### Fixed

- A helper sandbox that an app such as a Chromium browser starts below its own
  no longer leaves `flatnix-spawn` and `bwrap` running for ever when it fails to
  start or is killed
  ([spawn.md](docs/spawn.md#58-process-and-pid-namespaces)).
- In rare cases a launch hung, or the app started all the same, when it was
  stopped in its very first moment. It now ends
  ([architecture](docs/architecture.md#612-processes-signals-exit-status-and-the-terminal)).

## [0.4.1] - 2026-12-29

Update if you share a directory with an app that lies inside another shared one, or
if you use Chromium or Electron apps. The security section says who is affected.
Restart your apps afterwards.

### Changed

- An app that crashes at its start because it finds no X11 display, as older
  Electron versions do, now gets the hint about its `x11` option that other
  failed starts already got.

### Fixed

- The hint after a failed start no longer says that an app had no display when
  it had an X11 display.
- An app whose own permissions have `fallback-x11` gets a hint that helps when
  it needs X11 on Wayland. `x11 = "flatpak"` alone changes nothing for it
  ([apps that need X11](docs/apps.md#apps-that-need-x11)).
- Apps whose desktop file starts them with `gapplication launch`, such as
  GNOME Weather, start from every launcher. Before, only desktops that start
  apps over D-Bus could open them and other launchers got "command not
  found" from the sandbox
  ([architecture](docs/architecture.md#54-desktop-files-d-bus-services-systemd-units-autostart)).
- Browsers that use Chromium's own Flatpak sandbox code, such as Vivaldi,
  start their sandboxed processes. They ask for the working directory
  `/app`, which flatnix apps do not have, and crashed at the start with
  "Can't chdir to /app" ([spawn.md](docs/spawn.md#55-argv-and-cwd)).
- ^Z works again after an app or tool has handled a ^C and gone on. The terminal
  stayed blocked before.

### Security

- If a directory that you share with an app lies inside another shared one, the
  launcher compares it with what it opened before the app runs. It does the same
  for `extraBinds` with `mode = "dev"`. Up to 0.4.0 another program that can write
  to the outer directory, such as a second sandboxed app, could replace a directory
  while the app started. The app could then get a different directory of yours. Now
  the app does not start in that case, and the message says to start it again
  ([links on granted paths](docs/security-tradeoffs/06-host-exposure.md#611-links-on-granted-paths)).
  You are affected if one of these is true:
  - An app has a grant or bind inside another one, such as `~/Documents` and
    `~/Documents/work`. It does not matter whether they are read-only.
  - An app has an `extraBinds` entry with `mode = "dev"` whose source is not in
    `/dev`.
  - An app may start sub-sandboxes (`apps.<name>.spawn`). Chromium and Electron
    apps in zypak mode may do that by default.
- An app with `apps.<name>.network = "no-loopback"` or `"no-lan"` never runs if the
  launcher is killed before it has connected the network.

## [0.4.0] - 2026-12-27

One change can stop your next rebuild: each app ID now belongs to one installed
package. The first section says what to do. Everything else works without changes.

### Upgrading from 0.3

- **Breaking: one installed package per app ID, as in Flatpak.** Two packages with
  one app ID in the same list shared `~/.var/app/<appId>`, the portal permissions
  and the desktop file. That is an error now, with a message that names both
  packages. There is no setting for the old behaviour.
  - The usual case is `programs.firefox.enable = true` together with `pkgs.firefox`
    in `environment.systemPackages`. Remove `pkgs.firefox` from the list. To use
    another build, set `programs.firefox.package`. The same goes for
    `programs.steam` and similar options.
  - To keep both packages, add the line from the message for one of them, for example
    `security.flatnix.apps.example-editor-nightly.appId = "org.example.Editor.nightly";`.
    It starts with an empty `~/.var/app/<new ID>`. If the new ID is not on Flathub, it
    also gets the strict profile. Grant what it needs with `apps.<name>.permissions`.
  - Two packages with the same package name, such as `firefox` and `firefox-esr`, need
    different names first: `(pkgs.firefox-esr // { pname = "firefox-esr"; })`.

  The system's list and a user's list may each have the app
  ([troubleshooting](docs/troubleshooting.md#two-packages-with-one-app-id),
  [reasons](docs/security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id)).
- If you come from 0.2, some apps have another ID since 0.3.0 and start with an empty
  data directory. The old data is still in `~/.var/app/<old ID>`. The activation
  summary now names both directories. Copy the data with
  `flatnix-migrate --from-app-id <old ID> <app>` or keep the old ID with
  `apps.<name>.appId` ([updates](docs/updates.md#33-when-an-apps-id-changes)).

### Security

- A coding agent in a CLI sandbox can no longer change the project files from which
  agents run commands on your host. Before, it could add a hook to
  `.claude/settings.json`, and the next agent without a sandbox ran it.
  `protectHostExecuted` now covers the settings, hooks, MCP servers and plugins of
  Claude Code, Codex, Gemini CLI, Grok Build, Cursor, Copilot CLI and opencode. They
  are read-only inside if they exist at the start. New ones are reported at exit.
  - Claude Code can't save "don't ask again" in an existing
    `.claude/settings.local.json`. It also can't write skills, subagents or commands
    in a project that already has some.
  - The tool does not start if one of these paths is a symbolic link. The message
    names the link and the entry to drop.
  - An entry with its own `protectHostExecuted` list keeps it
    ([the list and the reasons](docs/cli-sandbox.md#files-your-host-runs-by-itself-protecthostexecuted)).
- A CLI sandbox with `allowNixDaemon` gets a file of `/etc/nix` only if every user can
  reach it. If your `nix.conf` is a link into a private home, Nix inside runs without
  its settings and the launcher says so
  ([cli-sandbox.md](docs/cli-sandbox.md#the-hosts-nix-configuration)).

### Added

- `nix run github:WitteShadovv/flatnix#demo-vm` starts a throwaway VM with a few
  sandboxed apps and a list of things to try.
- [`examples/`](examples/README.md) has commented configurations to copy from, and
  `nix flake init -t github:WitteShadovv/flatnix#home-manager` makes a flake for
  standalone Home Manager.
- The new page [tested apps](docs/tested-apps.md) says for each of Flathub's 100 most
  installed apps whether it starts and what its warnings mean.
- You get a warning if NixOS or Home Manager writes a configuration file that the
  sandboxed app does not read. A read-only grant of the file silences it.
  `warnIgnoredConfig = false` turns it off
  ([why](docs/security-tradeoffs/04-identity-permissions-and-data.md#420-configuration-written-outside-the-sandbox-is-not-read)).
- You get a warning if a Home Manager `apps.<name>` entry replaces a NixOS entry and
  drops some of its settings
  ([why](docs/security-tradeoffs/04-identity-permissions-and-data.md#421-home-manager-apps-entries-replace-nixos-ones)).
- `binds` of a CLI sandbox can show files below `/etc`, for example the rules that an
  administrator set for a tool. They are read-only and only root may be able to change
  them ([cli-sandbox.md](docs/cli-sandbox.md#rules-of-an-administrator)).
- `flatnix doctor` shows the state of SELinux and AppArmor. It warns if a confined
  login may keep apps from starting. It also lists override files in places that
  flatnix no longer reads.
- A second program checks each wrapper after its build. It warns in the build log about
  anything that would start outside the sandbox and is not in the report
  ([how it works](docs/security-core.md#310-the-check-of-a-finished-wrapper)).

### Changed

- The README, the FAQ, the option descriptions and most messages are shorter and
  easier to read. A script that matches the exact text of a message may need an update.
- Apps started from a menu now write the launcher's warnings to the journal. Read them
  with `journalctl -t flatnix-run`.
- The templates use `stateVersion` 26.11.

### Fixed

Apps:

- Apps see the fonts in your Nix profiles. On other distributions they also see the
  system's fonts. Some apps showed boxes instead of text before. The names of your font
  packages are visible to apps now
  ([host fonts](docs/security-tradeoffs/06-host-exposure.md#610-host-fonts-system-fonts-and-your-nix-profiles-fonts)).
- Apps on other distributions with Home Manager use your language and no longer fall
  back to the C locale.
- A Flatseal or `flatpak override` file that grants X11 no longer removes the X11
  fallback of an app.
- A crafted value in a dconf database can no longer delay the start of an app for more
  than a minute.
- If the compositor's security context fails, the launcher names the reason. It blamed
  the app's permissions before.
- `flatpak run --command=<cmd> <appId>` no longer prints advice about a failed start if
  the command ends with an error.
- `flatpak` commands work again in a terminal whose desktop entry was removed while it
  was open.
- The message for a broken Flatpak override file has the full command that removes it.

CLI sandboxes:

- `nix-shell -p` and `<nixpkgs>` work inside with `allowNixDaemon`. `NIX_PATH` comes from
  the host. Set `env.NIX_PATH` to change it
  ([cli-sandbox.md](docs/cli-sandbox.md#the-search-path-nix_path)).
- If you remove a file from `binds`, no empty read-only file stays behind in the tool's
  home. Files that earlier versions left are still there
  ([how to find them](docs/cli-sandbox.md#94-mount-points-on-the-host)).
- The check at exit names the protected paths in a new directory and no longer reports
  directories without any.

Configuration:

- A wrapper from `wrapPackage` or `lib.wrapCli` works as the `package` of a module.
  `programs.firefox` of Home Manager no longer fails with "attribute 'override'
  missing", and Firefox policies are no longer lost.
- Wrappers that Home Manager and NixOS share are recognised. The same goes for variants
  such as `anki-with-addons`. They no longer cause warnings.
- The warning about `apps.<name>` entries that match no package is right in more cases.
  It knows wrapped packages in scripts and units, and the packages in
  `services.dbus.packages` and `systemd.packages`
  ([troubleshooting](docs/troubleshooting.md#an-apps-or-exclude-entry-matches-no-installed-package)).
- Standalone Home Manager warns again if `flatpak` in the `PATH` of systemd is missing or
  is not the one from flatnix.

Tools:

- `flatnix-migrate` knows the apps of
  [deferred-apps](https://github.com/WitteShadovv/deferred-apps) and apps that keep
  their whole home, such as Steam. It works with a linked `~/.var`, with file names that
  are not UTF-8 and below a directory that you can't list. If it can't read a file, it
  says so in the plan and copies nothing. A full disk leaves no cut-off files behind.
  Ctrl-C ends it without a traceback.
- `flatnix doctor` suggests a portal backend that has a file chooser and accepts
  `default=none` in `portals.conf`. It names the right option for runtime overrides.
- `flatnix check` and `flatnix doctor` accept desktop entries of yours that set
  variables with `env`.
- `flatnix info <package>` shows the app ID and ref. It showed the package name twice.
- The report has a `CHECK` for udev rules that start a program of a sandboxed package.
  `report.txt` also names programs in combined packages that run outside the sandbox. A
  file name can no longer look like a line of the report.
- The `permissions-diff-comment` GitHub Action works with the default `github.token`.

## [0.3.8] - 2026-12-27

Update if you use CLI sandboxes, or if Flatpak's directory, `~/.var` or a font, icon
or theme directory of yours is a symbolic link. Restart your apps afterwards. The
terminal no longer hangs when a tool in a CLI sandbox exits. A server that the tool
started ends with it. If you want to keep one, start it in a `flatnix-shell` of its
own.

### Fixed

- The terminal comes back when a tool in a CLI sandbox exits. Before, the
  launcher waited for every background process the tool had left, and ^C did
  not help. Now a process that still works gets up to five seconds. One that
  only waits, such as a server, is asked to exit after 0.3 seconds and killed
  two seconds later. The launcher names what it stops
  ([cli-sandbox.md](docs/cli-sandbox.md#513-processes-and-the-terminal)).
- `apps.<name>` entries for
  [deferred-apps](https://github.com/WitteShadovv/deferred-apps) in recipe
  mode no longer get the warning that they match no installed package. The
  entry of an app applies if its launcher starts the app in a sandbox of the
  same configuration. "Did you mean" now names the app and not the launcher
  (`deferred-<name>`), because an entry with the launcher's name loses its
  settings. An entry that already has the launcher's name gets the warning
  with the right name. The `exclude` warning follows the same rules
  ([troubleshooting](docs/troubleshooting.md#an-entry-for-a-deferred-app)).
- An `apps.<name>` entry for an app whose launcher does not use flatnix gets
  a warning of its own that says so and what to do.
- An app that can write your whole home no longer loses what it saves if
  `~/.local/share/flatpak` is a link to the app's data directory. It starts with a
  warning and can use that directory until you remove the link.
- An app now starts if one of its persistent directories is a link in your home and
  a grant leads through the link. An example is `--persist=.config` with
  `--filesystem=~/.config/foo` when `~/.config` is a link.

### Security

- An app with `host-root` can no longer read the data of other apps below
  `/run/host/root` if `$HOME` is not your home directory in the user database.
  Up to 0.3.7 `~/.var/app` and `~/.var/cli` of that directory were visible
  there, and writable without `:ro`. You are affected only if you start apps with
  another `$HOME`.
- An app can no longer read or change Flatpak's directory, flatnix's override files
  or the data of cli tools through a link that leads into the app's own data
  directory. Before, it could give itself more access that way. You are affected
  only if one of these directories is such a link. An app does not start if the
  link leads to its whole data directory or to `data` or `config` in it. It also
  does not start if it could replace a part of the path. The message names the
  link to remove. If the link leads to another directory in the app's data, the
  app sees that one empty and what it saves there is gone when it exits. Apps
  that can write your whole home start with a warning and may still reach the
  directory. An `extraBinds` entry of yours can still show the data of cli tools
  through such a link.
- Apps can no longer read these directories if a link to them leads into your font,
  icon or theme directories. If the link leads to a whole font, icon or theme
  directory, apps do not get that one and the launcher prints a warning.
- The launcher opens the directories in a read-write `extraBinds` entry when it
  checks them. Before, an app could easily get another directory of yours if a
  program replaced one in the entry during the start. You are affected only if the
  entry holds a directory that flatnix hides, such as Flatpak's.
- A filesystem grant that the launcher does not share no longer counts as access
  to your whole home. Flatpak's directory, flatnix's override files and the data
  of other apps and cli tools stay protected as without this grant.
  `flatnix-run --file-access` reports the same. You are affected only if you
  grant a link that leads to your home and that the app could have made, or that
  goes through the Nix store like the links of Home Manager. This includes a link
  in the data that an app kept before Flathub renamed it. The app may not start
  now, or its other grants become read-only. If you made the link yourself, grant
  your home by name.

## [0.3.7] - 2026-12-26

Update if a directory in your home is a symbolic link, if you list sandboxed
apps in `systemd.packages`, or if a browser without a sandbox uses extensions
that start programs. Restart your apps afterwards. Element and Tor Browser get
their icons back.

### Fixed

- An app that needs more arguments than `bwrap` accepts now fails with the
  real reason. Before, the launcher blamed a missing display. This affects
  packages with more than about 2,900 store paths and very long command
  lines. See
  [troubleshooting](docs/troubleshooting.md#the-sandbox-needs-too-many-bwrap-arguments).
- Element and Tor Browser have their icon in the app menu again. Since 0.3.0 the
  wrapper left out the files that their icon links lead to. This also fixes
  other apps that link icons, metainfo or man pages from their own directory.
- Apps with a nested persistent directory such as `.java/.userPrefs` keep
  their data there. Before, it was lost on exit if your home had no `.java`.
- A nested persistent directory such as `.config/foo` now keeps its data if
  `~/.config` is a link and the app has no access to where it leads. Before, the
  app wrote to a directory that was gone after it exited.
- Sandboxed programs work in pipes with a pager or a chooser, such as
  `app | less` and `x=$(app | fzf)`. Before, the launcher took the terminal
  and the other program stopped. The same happened to a script that starts an
  app with `&` and then reads from the terminal. The password prompt of
  `openssl` and similar programs works in `openssl ... <in >out`, but no
  longer in a pipe, in `$(...)` or with `/dev/null` as stdin.
- Open apps follow a change of name servers when flatpak-session-helper is
  not installed. Before, they could lose DNS after you changed the network
  until you restarted them.
- A slow app start no longer fails when another app starts at the same time.
  The second launch could delete the first one's instance directory.
- `report.json` now names every package inside a combined package that stays
  unsandboxed. One that had only an autostart entry was missing. `report.txt`
  has a line for such a package too. It names the system units, boot hooks and
  browser hosts that systemd or a browser can start from it. That includes the
  system units of a combined package's member that is a flatnix wrapper itself.
- A package with unusual bytes in a file name or a launch file no longer stops
  the build or the report. Line breaks and control characters in such names are
  escaped in the report.
- A package whose desktop entry names a store path that does not exist no
  longer stops the build.
- A KDE service menu of a sandboxed app no longer names the original program in
  `TryExec`.

### Security

- The check for a link in the way of Flatpak's directory now covers two more
  cases. One is a directory that belongs to you but has no write permission,
  since an app could change that. The other is a second read-write grant outside
  your home, next to a grant of your whole home. In 0.3.6 an app could replace
  the link there.
- A grant such as `xdg-music` no longer counts as a grant of your whole home if
  `user-dirs.dirs` sets it to `$HOME`. In 0.3.6 `xdg-data` stayed read-write
  next to it, and an app could replace a link at `~/.local/share/flatpak`.
- Flatpak's directory is now also hidden if a link to it has `..` in its target
  and passes another link before that. In 0.3.6 such a directory stayed visible.
- The same limits now apply if Flatpak's directory is missing and flatnix cannot
  create it. They also apply if the app could replace a directory above it that
  belongs to another user, or one that a link leaves again with `..`. The
  message says what to do.
- A cli tool no longer starts in a project if `~/.local/share/flatpak` or
  `~/.local/share/flatnix/overrides` is a link to a missing directory there. In
  0.3.6 the tool could create the directory and give other apps more access. If
  you have such a link, check the files that it leads to.
- Links to `~/.var/app` and `~/.var/cli` are now checked like those to Flatpak's
  directory. A grant that could replace one becomes read-only. In 0.3.6 an app
  could direct the data of other apps to a directory of its own. If you share
  your whole home and `~/.var` is a link, you now see a warning.
- `~/.var/cli` is now also hidden from GUI apps if it is a link to a directory
  that they can access. This and `~/.var/app` also stay hidden where a grant such
  as `xdg-data/foo` is mounted a second time in the app's own directory. In 0.3.6
  an app could read and change the data of others there.
- A cli tool no longer starts in a project that `~/.var/app` leads into. In 0.3.6
  it could read and change the data of your apps.
- `$FLATPAK_USER_DIR` now stays hidden if `~/.local/share/flatpak` leads to a
  directory in it. In 0.3.6 an app with access to the disk could write there.
- A `:create` grant no longer leaves Flatpak's directory to the app if a link
  leads to a missing directory in it. A link to a name that is not UTF-8 makes
  the grant read-only. A grant through a link with `..` is now checked at the
  directory that the app gets.
- Programs that a sandboxed package brings for a browser extension could start
  outside the sandbox. This happened if the package's native messaging host
  named a program of another package or `/bin/sh`, and a browser without a
  sandbox used it. Such hosts are now left out of the wrapper. If an extension
  needs one, install the host's package on its own. The security trade-offs show
  what to do if the program is part of the app's own package.
- A sandboxed package in `systemd.packages` could run its systemd generators
  and shutdown programs as root outside the sandbox, at boot and at shutdown.
  They are now left out of the wrapper. If you need one, take it from the
  original package.
- System units of a sandboxed package that start another package's program ran
  outside the sandbox, and the report did not say so. They still run there, so
  your services keep working, and the report now lists them. Links that enable
  such a unit and drop-ins for other units are left out. With
  `extraPackagesToWrap`, so are units that start the app by its bare name.
  [Security trade-offs 5.8](docs/security-tradeoffs/05-what-stays-unsandboxed.md#58-system-units-boot-hooks-and-browser-hosts-of-a-sandboxed-package)
  has the details.
- If you turn off the main app of a combined package with `enable = false`, the
  systemd user units of its helper packages no longer run outside the sandbox.
  They start in the sandbox of another app in the package.

## [0.3.6] - 2026-12-25

Update: this release closes security holes in 0.1.0 to 0.3.5. Restart your apps
and your user services afterwards.

### Fixed

- `flatnix-permissions-diff`, the activation summary and the
  `permissions-diff` GitHub Action now count more relaxed settings as widened.
  These are `network`, `audio`, `dynamicLauncher`, `ephemeral`, `limits`, the
  app's `dconf` paths and some CLI sandbox settings. In 0.1.0 to 0.3.5 they
  showed only as changed, so `--exit-code` and `fail-on-widen` passed. A change
  that flatnix cannot judge counts as widened too
  ([docs/updates.md 2.2](docs/updates.md#22-on-activation-and-on-demand)).

### Security

- A package that is only a link to another package now runs in the sandbox. An
  overlay that runs `ln -s ${pkgs.firefox} $out` makes one. In 0.1.0 to 0.3.5
  such an app ran without a sandbox, and flatnix gave no warning. If the link
  leads to nothing in the Nix store, the build now stops and says so.
- Every command of a sandboxed package's systemd user unit now runs in the
  sandbox. A unit can hold several commands in one `Exec` line, separated by
  `;`. In 0.1.0 to 0.3.5 only the first one ran in the sandbox. The others ran
  on the host when the unit was started. A unit file that is a link could run on
  the host as a whole.
- The paths of `protectHostExecuted` and `projectReadOnly` now stay read-only
  wherever a CLI sandbox shows the project. In 0.1.0 to 0.3.5 a read-write
  `binds` entry or `--filesystem` grant that held the project made them writable.
  An example is `~/src` for a tool started in `~/src/proj`. The tool could then
  change the git hooks that git runs on the host. Check the hooks of projects you
  used this way.
- The `readOnly` paths of a CLI bind stay read-only next to flatnix's override
  directory. In 0.3.0 to 0.3.5 a bind of `~/.local` left its `readOnly` paths
  below `share` writable.
- flatnix refuses your home directory and the app data in `~/.var` as the source
  of a bind and as a CLI project. It now does so also when `$HOME` is another
  directory. 0.1.0 to 0.3.5 checked only `$HOME`.
- An `extraBinds` or CLI `binds` entry for a directory above
  `~/.local/share/flatpak`, such as `~/.local/share`, now shows that directory
  empty. In 0.1.0 to 0.3.5 an app with such a read-write bind could change the
  portal permissions of all your apps. If an app needs the directory, bind
  `~/.local/share/flatpak` itself.
- flatnix can only hide a directory, and not a symbolic link. This matters if
  `~/.local/share/flatpak` or a directory above it is a link. A read-write bind
  or a CLI project that holds the link is now refused, and a read-write
  filesystem grant becomes read-only. The message says what to do, usually to
  use a bind mount instead of the link. A grant of your whole home stays
  read-write with a warning. The same holds for
  `~/.local/share/flatnix/overrides`.
- The Flatpak directory in `$XDG_DATA_HOME` stays hidden when
  `$FLATPAK_USER_DIR` names another one.
- `flatnix run --app-id` now follows the global `strictness = "narrowed"`. In
  0.1.0 to 0.3.5 the app got its broad Flathub grants, such as `home`, without a
  message. You are affected if you use that setting together with
  `imperativeRun.enable`.
- Runtime override files can no longer grant names on the accessibility bus.
  Flatpak ignores the `[Accessibility Bus Policy]` section in override files too.
  0.1.0 to 0.3.5 are affected, but only with `runtimeOverrides = true`. To give an
  app a name on that bus, add `--a11y-own-name=<name>` to
  `apps.<name>.permissions`.

## [0.3.5] - 2026-12-25

### Security

- flatnix followed symbolic links on granted paths even when the app could
  have made them. In 0.1.0 to 0.3.4 an app with certain combinations of
  grants could get access to files you did not grant. Update and restart
  your apps.
- **A grant can stop working** if it leads through a link of yours in a
  directory that the app can write. The same goes for a link into another
  app's data. It also goes for `xdg-documents` and the other user
  directories if you moved them and the app can write `user-dirs.dirs`. The
  app starts without the grant and the launcher prints a warning. If the
  link is yours, grant its target instead. If it is not, delete it. See
  [Links on granted paths](docs/security-tradeoffs/06-host-exposure.md#611-links-on-granted-paths).
- `extraBinds` and cli `binds` follow the same rule. If a source is such
  a link, the app does not start. Use the target as the source.
- Grants and binds are now mounted from the file that was checked. Before,
  the path could change between the check and the mount.
- A link on a granted path no longer brings the host's system or a Nix
  profile into the sandbox.
- The launcher escapes control characters in its messages. A file name can
  no longer change what your terminal shows.
- Heroic gets a grant for `~/.local/share/Steam`, where Steam keeps its
  library.

## [0.3.4] - 2026-12-25

### Security

- The `no-lan` and `no-loopback` network modes (`apps.<name>.network`,
  `cli.<name>.networkMode`) did not hold against an app that tried to get
  past them: it could reach addresses the mode refuses, on the LAN
  (`no-lan`) or of the host itself (both modes). Only apps and CLI
  sandboxes with one of these modes are affected, in 0.1.0 to 0.3.3. The
  modes are off by default. An nf_tables packet filter in the app's network
  namespace now enforces the addresses, in addition to the routing rules.
  **Both modes now need nf_tables in the kernel**, which NixOS's kernels
  have: an app with either mode does not start without it
  ([docs/troubleshooting.md](docs/troubleshooting.md#network-control)).

## [0.3.3] - 2026-12-24

### Security

- The launcher's `nix-store -qR` fallback for host store paths not in
  `/etc/flatnix/host.json` read the user's nix configuration
  (`~/.config/nix/nix.conf`, `$XDG_CONFIG_DIRS`, `NIX_CONFIG`) outside the
  sandbox. An app with write access to `~/.config/nix` (a `home` or
  `xdg-config` grant) could change what that command loads at the next
  launch. It now reads the system configuration only. Commands the user
  starts (`flatnix run`, `flatnix cves`) still read the user's
  configuration, as nix does.
- Writable grants of Nix's configuration and user profiles
  (`xdg-config/nix`, `xdg-config/nixpkgs`, `xdg-config/home-manager`,
  `~/.nix-profile`, `~/.local/state/nix`, `~/.nix-defexpr`, `~/.nix-channels`,
  `~/.nixpkgs`)
  now count as locations whose contents host programs run, and are dropped
  like `xdg-config/systemd` or `~/.bashrc`
  ([docs/security-tradeoffs/04-identity-permissions-and-data.md 4.3](docs/security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).

## [0.3.2] - 2026-12-24

### Fixed

- Two packages whose sandboxes get one app ID in one list
  (`environment.systemPackages`, a user's `users.users.<name>.packages`
  with that user's Home Manager `home.packages`, or a standalone Home
  Manager's `home.packages`) share `~/.var/app/<appId>`, the portal
  permissions and the desktop file, and on NixOS one of their profiles
  silently wins the lookup by app ID. flatnix now warns about it: at
  evaluation for an ID set with `apps.<name>.appId`, on activation for an
  ID that flatnix found itself. The warning names the packages and the
  `apps.<name>.appId` line that separates them
  ([docs/troubleshooting.md](docs/troubleshooting.md#two-packages-with-one-app-id),
  [docs/security-tradeoffs/04-identity-permissions-and-data.md 4.19](docs/security-tradeoffs/04-identity-permissions-and-data.md#419-one-package-per-app-id)).
  **flatnix 0.4 makes this an error**: such a configuration will no longer
  build. Keep one of the packages (an app listed twice, for example by
  `programs.firefox.enable` and again in `environment.systemPackages`, is
  the common case), or add the line the warning prints for the other.

### Security

- `runtimeOverrides`: the user's override directory is now
  `~/.local/share/flatnix/overrides` below the home directory of the user
  database (passwd), whatever `$HOME` and `$XDG_DATA_HOME` say. It used to
  follow the launch's `$XDG_DATA_HOME`. When a terminal set another
  `$XDG_DATA_HOME` than the desktop session (in a shell start-up file, for
  example), a terminal launch masked only its own directory. An app with
  home access could then write a file into the directory that the next
  desktop or portal launch read, and grant itself more. Every launch now
  masks the one directory that is read. Flatpak's user directory is now
  hidden below the passwd home as well as at `$XDG_DATA_HOME/flatpak`. So
  are `~/.var/app` and `~/.var/cli` below the passwd home when `$HOME`
  points elsewhere. Only configurations with `runtimeOverrides = true`
  read override files; the masks apply to every launch.
  **Migration:** if you keep override files under another
  `$XDG_DATA_HOME`, a launch now warns `runtime overrides: not applying
  <file>` and names the directory that is read. Check that you wrote each
  file, since an app may have written it, then move it there
  ([security-tradeoffs.md 4.7](docs/security-tradeoffs/04-identity-permissions-and-data.md#47-runtimeoverrides-experimental)).

## [0.3.1] - 2026-12-23

### Fixed

- Several desktop entries that start the same sandboxed app (for example
  two Home Manager `xdg.desktopEntries` with different arguments) no
  longer make `home-manager-path` fail with "two given paths contain a
  conflicting subpath: …/share/flatnix/<appId>.profile.json". A launcher
  entry that takes an app's identity now ships its profile and closure as
  `share/flatnix/<appId>@<desktop ID>.profile.json` and `.closure`. Next to
  the app itself, Home Manager's `hiPrio` had also let an entry's profile
  silently replace the app's own one in the profile directory, which the
  app index, `flatnix info` and the permission manifest read. `flatnix
  info <appId>` and the app index use the launcher entries' profiles when
  the app has none of its own and they all hold the same sandbox; the
  permission manifest lists an entry with another sandbox than the app's
  apart.

## [0.3.0] - 2026-12-22

### Added

- Opt-in `apps.<name>.audio = "playback-only"` (NixOS with PipeWire and
  WirePlumber): the app gets the socket of a second, restricted
  `pipewire-pulse` per user in place of the session's, on which it can
  play but not record from any microphone or monitor, see microphones,
  change device volumes, mute, move or end other apps' streams, load
  modules or claim to be a sound manager. It gets no `/dev/snd`, also
  with `devices=all`; Flathub grants of PipeWire's socket are withheld,
  and grants that reach the session's sound server another way are a
  build error. New NixOS option
  `security.flatnix.audio.playbackOnlyServer.enable`, on when an app uses
  the level. Its user unit sees the system and the home directory
  read-only and can use Unix sockets only; the launcher checks its socket
  as the other sound sockets (the user's own socket, never a symlink). Off by default; the full
  socket stays as under Flatpak.
- Docs: `docs/roadmap-v2.md` §6.18 is the audio-isolation design
  (threats, what PipeWire and WirePlumber can enforce, the options), and
  trade-off 6.7 describes what playback-only enforces and leaves open.
- Tests: `vm-sockets` checks that a playback-only app plays and is refused
  recording, control of other streams and devices, module loading and
  `/dev/snd`, also when it claims more access, and that an app without the
  option still records.
- The report has a section `CHECK: Sandboxed: desktop components`
  (`sandboxedComponents` in `report.json`) that lists each sandboxed
  desktop component with its evidence and the `exclude` entry that
  exempts it, and the build output names each one. `flatnix doctor` has a
  `desktop components` item that warns about them, and about components
  left unsandboxed by `desktopComponents = "unsandboxed"`
  ([Run flatnix doctor first](docs/troubleshooting.md#run-flatnix-doctor-first)).
- `docs/first-hour.md`: one page from installing flatnix to undoing it, with the report, `flatnix doctor`, the three most common fixes (a missing permission, X11, empty settings) and moving app data.
- The FAQ answers "Will it work for me?": a table of desktops (sway, other compositors, GNOME, KDE Plasma) and app kinds (Firefox, Chromium and Electron, Steam, X11 apps, NVIDIA, Ubuntu) with what is tested and the setting each needs.
- `docs/migrating.md` has an "Undoing flatnix" section: turning it off, where the data stays, copying settings back by hand, and the directory shared with a Flatpak of the same app ID.
- `docs/configuration.md` documents importing the NixOS module without flakes, and says when the binary cache hits and what is compiled on a first rebuild otherwise.
- A one-time notice on an app's first start (stderr, and a desktop
  notification when a notification service runs) says that the app starts
  with empty settings in `~/.var/app/<appId>` and names `flatnix-migrate`.
  An app started without a terminal that fails at start gets a desktop
  notification pointing at `flatnix doctor`, and its advice line goes to
  the journal (`journalctl -t flatnix-run`). Both are rate-limited and
  sent by the launcher on the host.
- `flatnix doctor` lists recent failed starts with the launcher's advice
  and the path of each log.
- `flatnix info`, `permissions` and `cves` take an installed app's package
  or program name as well as its app ID, and answer an unknown name with
  "did you mean <appId>?".
- `cli.<name>.networkMode` (`"no-loopback"` or `"no-lan"`, with
  `network = true`; off by default): a cli sandbox, such as a coding
  agent, gets a private network namespace through `pasta`, the code path
  of `apps.<name>.network`, so it no longer reaches services on the
  host's loopback and, with `"no-lan"`, the home network. The report
  shows the mode (`network (no-lan)`).
- CI now compares the 16 Flatpak seccomp filters byte for byte with the
  ones nixpkgs' own `flatpak run` hands to bubblewrap, built with the same
  libseccomp, on x86_64 and aarch64 (check `seccomp-flatpak-parity`). A
  flatpak or libseccomp update that makes them differ fails CI and names
  each filter that differs. Before, this comparison was a manual script
  that had been run once, on x86_64. `seccomp/README.md` describes what is
  compared and how.
- The report marks every app that may talk to the Secret Service
  (`org.freedesktop.secrets`) or KWallet with
  `NOTE: Secret Service access (...): can read every password stored in
  your unlocked keyrings, not only its own (as under Flatpak)`, and an app
  that owns the name with `NOTE: provides the Secret Service`. The grant
  itself is unchanged (Flatpak applies it too); about 230 Flathub entries
  and 13 of the app matrix's 100 apps have it. The manifest records it as
  `secretService`, `flatnix info --show-permissions` adds a comment, and
  `docs/security-tradeoffs.md` 4.18 explains the access and the opt-out
  (`--no-talk-name=org.freedesktop.secrets`).

### Changed

- The app matrix's VM has what a desktop has for apps that look for it:
  the login keyring unlocked as the default collection, NetworkManager and
  a test-pattern camera through PipeWire. The self-test checks all three.
  Proton VPN passes now (it failed with and without flatnix), and Brave,
  Edge, Chromium and ungoogled-chromium no longer open the keyring's
  password prompt. Snapshot stays blank with the camera too.
- **Broad Flathub grants need a confirmed app ID.** A package chose its
  Flathub identity, and with it that app's permissions, from strings it
  controls. flatnix now counts four signals of the package that can name a
  Flathub app, each once: its desktop or metainfo ID, its program names,
  its Nix package name and its `meta.homepage`. A match by the curated
  alias table now needs a second signal, like the matches by desktop and
  metainfo ID. A match that fewer than three signals name, and whose ID
  you did not set with `apps.<name>.appId`, keeps its Flathub permissions
  without the broad ones: `home`, `host`, `host-os`, `host-root`,
  `host-etc`, the whole `xdg-config`, `xdg-data`, `~/.config`, `~/.local`
  and `~/.local/share`, in any mode, and `--device=all`, which becomes
  `--device=dri`. The report marks such an app with
  `CHECK: app ID <id> not confirmed` and the line that confirms it; the
  manifest has `identitySignals`, `identityConfirmed` and
  `identityWithheld`
  ([docs/security-tradeoffs/04-identity-permissions-and-data.md 4.11](docs/security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it),
  [docs/configuration.md](docs/configuration.md#confirming-an-app-id)).
  **Migration:** build the report (`system.build.flatnixReport`, Home
  Manager: `home.flatnixReport`) and read its `CHECK: app ID ... not
  confirmed` lines. For each app that is the Flathub app it names and
  needs those grants, set the line the report gives, for example
  `security.flatnix.apps.example-editor.appId = "org.example.Editor";`;
  this restores the earlier permissions of that app. An app that an alias
  alone matched now gets the strict profile and
  `CHECK: possible Flathub match`; set its `appId` the same way.
- Launcher: the security-critical core is about 250 lines of code
  smaller (about 38,100 before, about 37,900 after). Usage and help
  text, the rendering of `--print-bwrap-args`, the wording of some
  warnings and the shim's `flatpak ps` moved out of core files, and
  three functions that only tests called left them. No sandbox changes:
  the new `just compare-bwrap-args` runs `flatnix-run` from the base
  branch and from the working tree over a set of profiles and requires
  the same dry-run arguments, permission output, refusals and messages
  ([docs/security-core.md §6](docs/security-core.md#6-shrinking-the-core)).
- **`desktopComponents` defaults to `"sandboxed"`** (was
  `"unsandboxed"`; `"sandboxed"` is the new name of `"report-only"`). A package that carries desktop-component signals
  (client code of two kinds of privileged Wayland protocols, a user unit
  bound to `graphical-session.target`, or a D-Bus service for a
  session-infrastructure name such as `org.freedesktop.Notifications`) is
  now sandboxed like any other app and only reported. The package declares
  these signals itself, so with the old default any package could use
  them to run without a sandbox. The library functions (`wrapPackage`,
  `mkWrapFn`, `mkProfile`, `resolveAppId`) take the same default.
  **Migration:** after the update, read the report's new section
  `CHECK: Sandboxed: desktop components`, the build output or the
  `desktop components` line of `flatnix doctor`. A bar, launcher or
  notification daemon that no longer works there is not a built-in
  exclude: list the ones you use and trust in `security.flatnix.exclude`
  (each line names the entry, such as `exclude = [ "mybar" ]`), and they
  run unsandboxed as before. `desktopComponents = "unsandboxed"` restores
  the old behaviour for every detected component, and the modules now
  warn while it is set
  ([security-tradeoffs.md 5.1](docs/security-tradeoffs/05-what-stays-unsandboxed.md#51-desktop-components-detected-by-package-controlled-signals)).
- The README warns above the quick start that sandboxed apps start with empty settings and points to `flatnix-migrate`, says what to run when an app does not start, and adds the binary cache to the quick-start snippet; the flake template does too. `docs/performance.md` no longer says that the launcher always comes from the binary cache.
- The bug report template asks for `flatnix doctor`, the launcher log of a failed start and `flatnix --version`.
- The documentation says precisely what is the same as Flatpak and what is not. The sandbox mechanics (bwrap namespaces and mounts, seccomp, the D-Bus proxy rules) are the same; the app ID comes from strings the package ships, the permissions were written for Flathub's build, and desktop components, the built-in excludes and apps installed outside the package lists stay unsandboxed. The host-escape grants that are withheld are a finite list, and the signals that corroborate an app ID come from the same package as the ID. The app-matrix results list only the fixes a later run confirmed (PPSSPP and OrcaSlicer now WARN in `tests/apps/expected.json`, as in the weekly run of 2026-12-20), say which two sandbox checks were inferred for Chromium and Electron apps, and say that PASS and WARN mean a window that is not blank in headless sway. The README, the flake and package descriptions no longer say "Flatpak-equivalent", and the Flatpak advisories for CVE-2026-97029 and CVE-2026-97027 are linked.
- `flatnix <command> --help` prints the help and exits 0 (it was a usage
  error, 125); `flatnix` without arguments prints the help.
- App matrix: a D-Bus call that the proxy refuses is a `dbus-denials`
  warning only when Flatpak's proxy would let it through under the app's
  Flathub permissions, that is, where flatnix is narrower than Flatpak.
  Each denial in `result.json` says what Flatpak's proxy would do
  (`flatpak`: `refuses`, `allows` or `unknown`), worked out from the
  app's Flathub bus policy and the rules Flatpak gives every app
  (`lib/data/flatpak-proxy-rules.json`), not from app names. The calls
  that Flatpak refuses as well, such as the accessibility bus's
  `org.a11y.Bus` properties, RealtimeKit or Mutter's idle monitor without
  a grant, are listed in the report for information. The sandbox does
  not change.
- `strictness = "narrowed"` now also narrows apps that load GTK through
  GObject introspection (Python and JavaScript GTK apps). The search for
  the FileChooser portal's client code follows the typelibs in the
  directories the app's wrapper names (`GI_TYPELIB_PATH`) to the library
  each one loads. In the app matrix, PDF Arranger and Gear Lever lose
  `host` under the option; no measured app of the matrix keeps the whole home
  directory or host any more. The X11 policy's search is unchanged, and the
  option stays off by default.
- **Tests that catch more.** vm-sandbox now fails when its fresh probe
  capture is more permissive than Flatpak's, past the differences
  `parity-allow.json` and the VM host's `parity-allow-vm.json` explain (it
  only logged them before), and checks that `~/.local/share/flatpak` is
  an empty tmpfs. A dry-run test covers the base of every sandbox (its own
  user namespace without nested ones, PID and IPC namespaces, a read-only
  `/.flatpak-info`) and the hiding of Flatpak's user installation; the
  document portal mount and the accessibility bus address are tested
  where the launcher uses them. The app matrix reports a sandbox whose bus
  or Wayland socket it could not check as WARN `sandbox-unverified`
  instead of PASS, an inspection without the host's bus or Wayland socket
  as ERROR, and a unit test shows its checks failing a real process
  outside any sandbox. CI warns while the committed probe references are
  older than `launcher/src` (`tests/probe/launcher_stamp.py`).
- Docs: `docs/releasing.md` lists the 0.2 release line and its branch
  `release-0.2.x`, and the README and the comparisons give the version
  as 0.2.
- The build report (`system.build.flatnixReport`, `home.flatnixReport`)
  now opens with the summary line, then `Likely not to start: <keys>` (the
  apps with a `CHECK` that says they may not start or show no window, or
  `none`), then the Spawn line, which now says what Spawn is:
  `Spawn (apps starting sandboxed helper processes): <status>`.
- `CHECK` is kept for what may stop an app working or is weaker than under
  Flatpak; what is the same as under Flatpak or only possible is now a
  `NOTE` (for example kept X11, no Landlock scoping, Spawn access `all`,
  the DynamicLauncher portal while the shim is on). `host` and
  `host-root` grants stay a `CHECK`: the app is not meaningfully
  sandboxed. Packages
  with only `NOTE` lines no longer count as needing a look
  (docs/troubleshooting.md, "What the report looks like").
- Every `CHECK` and `NOTE` line names the concrete `apps.<key>` of its app
  instead of the placeholder `apps.<name>`.
- A package whose programs are only small shell scripts that hand their
  target to `xdg-open` or `$BROWSER`, such as NixOS's `nixos-help`, gets a
  `NOTE` instead of the unknown app's `CHECK`, so a stock NixOS system's
  report has no `CHECK`.

### Deprecated

- `desktopComponents = "report-only"` is now called `"sandboxed"`, which
  says what it does: detected desktop components are sandboxed, and
  reported. The old name still works and warns; it will be removed after
  its deprecation window
  ([CONTRIBUTING.md, Deprecating options](CONTRIBUTING.md#deprecating-options)).
  Remove the setting (`"sandboxed"` is the default) or write the new name.

### Fixed

- The flake template's VM starts sway: it uses a virtio GPU and wlroots' software renderer, as NixOS's own sway test does, and its comment says how to open a terminal and the sample app.
- Host-escape filter: a writable Flathub grant of another app's data
  directory is no longer applied: all of them (`~/.var/app`, `~/.var`,
  `~/.var/cli`), one whole (`~/.var/app/<id>`, or a command-line
  sandbox's home `~/.var/cli/<name>`), or a location in one that runs code
  in that app's home, such as Steam's client in
  `~/.var/app/com.valvesoftware.Steam` or a Flatpak browser's profile.
  The filter also covers the configuration that editors, terminals,
  multiplexers, file managers, window managers and hotkey daemons run as
  code (`~/.config/nvim`, `~/.vim`, `~/.emacs.d`, `~/.config/Code`,
  `~/.config/VSCodium`, `~/.config/zed`, `~/.config/helix`,
  `~/.config/JetBrains`, `~/.tmux.conf`, `~/.config/kitty` and others),
  one of the Steam client's own directories such as `ubuntu12_32`, Python's
  user site-packages
  (`~/.local/lib`) and `~/.cargo`. The list of locations is now the
  curated table `lib/data/host-exec-locations.json`. About 50 Flathub apps
  lose a grant, among them backup and Flatpak management tools
  (`~/.var/app`) and Steam tools (Steam's data directory); the report
  marks each with `CHECK`, and `apps.<name>.permissions` re-grants it
  (security-tradeoffs 4.3).
- FHS mode: the Chromium/Electron/Gecko engine detection (which selects the
  `chromiumSandbox` handling) and the privileged-Wayland-client signal of
  the desktop-component detection now read the program each launcher's
  runScript runs inside the FHS root, as the X11 detection does, instead
  of the bubblewrap script that never runs in the sandbox. An FHS Electron
  app without a Flathub base app now gets the `chromiumSandbox.electron`
  handling (zypak when Spawn is available) instead of dying at start in
  Chromium's sandbox setup. Like the same programs outside FHS mode, an
  FHS Chromium browser is now passed through under
  `chromiumSandbox.browsers = "unsandboxed-app"`, and an FHS privileged
  Wayland client is a desktop component under
  `desktopComponents = "unsandboxed"`
  ([#183](https://github.com/WitteShadovv/flatnix/issues/183);
  [security-tradeoffs.md 7.4](docs/security-tradeoffs/07-fhs-mode-and-steam.md#74-fhs-packages-engine-and-desktop-component-detection-read-the-program-the-runscript-runs)).
- **Clearer report line for an unconfirmed app ID.** When the `CHECK: app
  ID <id> not confirmed` line withholds `--device=all`, it now says that
  `--device=all` became `--device=dri` and that game controllers and other
  input devices may stop working until the app ID is confirmed. For an app
  wrapped by a `flatnix.lib` call it names the function's argument as
  `the flatnix.lib.wrapPackage argument appId = "<id>";`.
  [docs/security-tradeoffs/04-identity-permissions-and-data.md 4.11](docs/security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it)
  now lists the sensitive grants an unconfirmed match still keeps (input
  devices, the SSH and GPG agent sockets, credential paths, other apps'
  data, mounted drives) and says that an `apps."<appId>"` entry also
  applies to a package that poses as that app.
- Host tools outside NixOS: the library's default `tools.nixStore` and
  `tools.gpgconf` were `/run/current-system/sw/bin/...`, which does not
  exist on a host without NixOS. They are now store paths from `pkgs`
  (`nix`, `gnupg`); standalone Home Manager keeps its `nix.package` and
  `programs.gpg.package` and otherwise uses `pkgs.gnupg`, so the
  `gpg-agent` socket works there. The NixOS module and Home Manager inside
  NixOS keep `/run/current-system/sw/bin`. Wrappers built by the library
  or standalone Home Manager now refer to `gnupg` (and, for the library,
  `nix`), which enlarges their closure.
- `databaseMaxAgeDays` no longer reads the clock in an impure evaluation:
  the warning compares the database with the date of the nixpkgs you build
  with, as the report already did, so a pure and an impure evaluation give
  the same result. `flatnix doctor` checks the age against the current
  date at run time. A new check, `eval-no-impure-builtins`, keeps
  `currentTime`, `getEnv` and `currentSystem` out of the modules and the
  library.
- App matrix: flatnix-run's first-start notice is no longer counted as a
  launcher warning. Every matrix start is a first start, so the notice
  turned every PASS into WARN (`stderr` `flatnix-run`) and failed the
  `vm-app-matrix` fixture check.
- App matrix: the FAIL reason of a failed start quotes the app's own
  error again. flatnix-run's lines after a failed start (its guess at the
  cause and the path of its log) are no longer scanned as app output: the
  guess quotes `cannot open display`, so it raised a `no-display` warning
  and became the reason, hiding errors such as Warehouse's
  `ModuleNotFoundError`. The stderr part of the reason is now its last
  240 characters, so the final error line survives the report's cut.
  Context lines (`bwrap:`, `flatnix-run:`, no display, SDL) no longer
  replace that tail: the ones it does not already show come first, cut
  to 100 characters, and the app's last error line still ends the
  reason. The
  `flatnix-run` signature also matches the launcher's lines that carry
  the app ID (`flatnix-run[<id>]:`); before, it matched only lines
  printed before the ID was known.
- Docs: "When the nixpkgs package itself fails" in docs/apps.md: how to
  tell a broken nixpkgs package from a flatnix failure, and the two
  tested apps in that state (Warehouse, chiaki-ng).
- App matrix: a full guest disk no longer turns the rest of a shard into
  ERROR. A shard of large browser and Electron apps filled the test VM's
  default 1 GiB disk within minutes, and because the driver rebooted onto
  the same disk image, every later app failed the session's first write.
  The matrix VM now has an 8 GiB sparse disk, stores no core dumps (crashes
  are still listed), resets alice's home to its state at boot between apps
  and between an app's run and its control run, and starts every boot on
  a new disk image. A disk short of space after an app is one ERROR
  `guest-disk-full` for that app, retried in a fresh boot; a FAIL already
  recorded, a sandbox violation above all, stays a FAIL. The self-test
  has a fixture that writes more than the old disk held and checks that a
  reboot gets a new disk.
- App matrix: `scripts/app-matrix run` keeps the test driver's state, with
  the guest's disk image, in a new directory under `--vm-dir` (default
  `/var/tmp`) and removes it afterwards. The driver would use
  `XDG_RUNTIME_DIR`, on a desktop a tmpfs of a few GiB, where the guest
  got I/O errors once its disk grew past that.
- X11 policy: a Qt program that sets `QT_QPA_PLATFORM=xcb` in its own code
  now keeps the X11 it declared under the default `x11 = "wayland-preferred"`,
  as a wrapper that sets the variable already did. The build reads it from
  the program's read-only data (the string `QT_QPA_PLATFORM=xcb`, or
  `QT_QPA_PLATFORM` with `xcb` next to it) and counts it only for a
  program, not a library, without Qt's own platform code linked in, and
  only when Qt's xcb platform plugin is in its package or in qtbase. Zoom's
  launcher is such a program: it got no X11 by default and exited before a
  window. The report says `NOTE: X11 kept: <program> sets
  QT_QPA_PLATFORM=xcb in its own code`, and the manifest records
  `"inCode": true` (docs/wayland-only.md 2.6, docs/security-tradeoffs
  2.1).

### Security

- Host-escape grants: file managers whose D-Bus API copies, moves or runs
  any file (Nautilus, Nemo, Thunar) and terminals whose D-Bus API runs
  commands (GNOME Terminal, Konsole, Yakuake, Ptyxis, GNOME Console,
  xfce4-terminal, Guake, Tilix) join the escape bus names, which Flathub
  grants no longer reach and block notifications never suggest. An entry
  now also covers its KDBusService instance names `<name>-<pid>`
  (Konsole's default). Filesystem grants of the raw session-bus, Wayland
  and accessibility-bus sockets (`xdg-run/bus`, `xdg-run/wayland-*`,
  `xdg-run/at-spi`, any mode) are dropped from the Flathub layer like
  `--socket=session-bus`. Affected in the current database: 4 apps.
- A grant of `org.freedesktop.FileManager1` reaches only
  `/org/freedesktop/FileManager1`: Nautilus, Nemo and Thunar serve it on
  the connection that also carries their file operations.
- No layer may own a name in `org.freedesktop.portal.*`,
  `org.freedesktop.impl.portal.*` or `org.a11y.Bus` (or an app ID whose
  implicit own covers one), and the launcher binds the document portal
  only when its mount point is the user's own FUSE mount at
  `$XDG_RUNTIME_DIR/doc`, and proxies the accessibility bus only at
  at-spi-bus-launcher's socket in `$XDG_RUNTIME_DIR/at-spi`.
- A sandboxed app's wrapper now exports only an allowlist from `etc/` and
  `share/`, modelled on Flatpak's exports: the desktop entries, D-Bus
  services, autostart entries, units and other launch points that flatnix
  rewrites, plus icons, AppStream metadata and man pages. Before, the
  wrapper exported everything a package shipped except a list of known
  host-loaded trees. Files that unsandboxed host programs read from
  `XDG_CONFIG_DIRS` and `XDG_DATA_DIRS` stayed exported: GTK settings that
  name a module to load, default-handler lists, KDE settings, portal
  preferences, compiled GSettings schemas, thumbnailers. Through these an
  app could run code or change settings outside its sandbox. Translations,
  help pages, fonts, themes and other data an app package ships are no
  longer visible to host programs; the app still sees them inside its
  sandbox. The final sweep also removes any `Exec=` line of a sandboxed
  app in `etc/` or `share/` that flatnix did not rewrite.
  ([security trade-offs 6.8](docs/security-tradeoffs/06-host-exposure.md#68-what-a-sandboxed-app-exports-to-the-host-an-allowlist))
- `no-lan` now also refuses every network the host's interfaces are on
  at launch, from the kernel's address list: the global IPv6 prefix of
  the home network (usually a `/64`, where devices have public IPv6
  addresses no fixed range names) and IPv4 subnets outside the private
  ranges. Prefixes shorter than `/8` (IPv4) or `/32` (IPv6) are left
  out; networks the host joins after the launch (a VPN) are not covered
  until the next launch.
- The launch error of a failed untrusted Nix daemon proxy (`allowNixDaemon`)
  no longer suggests `nixDaemonTrust = "inherit"`, which is
  root-equivalent for a user in `trusted-users`; it says what to check
  instead (the host's `nix-daemon`, bubblewrap's namespaces,
  `FLATNIX_DEBUG=1`). The build-time probe error no longer suggests it
  either.
- Runtime overrides: a sandboxed app with read-write `home` or `xdg-data`
  could rename a parent of `$XDG_DATA_HOME/flatnix/overrides` and plant a
  fresh override file on the host. An app with a writable `host-root` (or
  `host`) could write it directly through `/run/host/root`. The launcher
  now binds every parent directory the sandbox can write over itself
  before the mask, so it cannot be renamed. It also masks the directory
  below `/run/host/root`. The same applies to Flatpak's user directory
  (which holds the portal permission store), `~/.var/app` and
  `~/.var/cli`. The launcher creates Flatpak's user directory,
  `~/.var/app` and `~/.var/cli` when a sandbox could otherwise create
  them. A cli `binds` entry of a parent of the override directory gets the
  same pins and mask as an `extraBinds` entry, and a cli project root at,
  in or above the override directory or Flatpak's user directory is
  refused. The override reader also refuses an override directory that
  group or others can write.
- `flatnix-permissions-diff`, the activation notice and the
  permissions-diff GitHub Action now report an app whose sandbox
  disappears while its package stays installed (it was excluded, an
  update made flatnix pass it through unwrapped, or flatnix stopped
  wrapping it) as `SANDBOX REMOVED` (`unsandboxed` in `--json`), listed
  first and counted as a widening: `--exit-code` exits 1 and
  `fail-on-widen` fails the job. Before, it was only "removed", like an
  uninstalled app. The permissions manifest lists the installed packages
  that have no sandbox (`unsandboxed`) and each app's `pname`. Only the
  newer manifest needs the list: compared with a new manifest written by
  an older flatnix, a removal stays "removed".
- Host-escape bus names: Terminator (`net.tenshu.Terminator2`, also its
  per-display `<name><MD5 hex>` name) and elementary Terminal
  (`io.elementary.terminal`) run commands for their caller; Dolphin
  (`org.kde.dolphin`) and Kate (`org.kde.kate`) embed Konsole's terminal
  part, whose sessions serve `runCommand` on the app's own connection.
  No Flathub app loses a grant.
- A sandboxed app's wrapper exports only icon images in `share/icons`:
  no `index.theme` (which could change the host's default icon or cursor
  theme), cursor theme or icon cache. Its `libexec/` is no longer
  exported (NixOS puts `<profile>/libexec` on `LIBEXEC_PATH`).
- Documented: on GNOME, `org.freedesktop.FileManager1` `ShowFolders` and
  `ShowItems` can make Nautilus extract an archive the app names, outside
  the sandbox (security-tradeoffs 4.9).
- The sound, print, ssh-agent, pcscd and gpg-agent sockets are checked
  before they are bound: a symlink in their place is refused (an app
  with a writable `xdg-run/keyring`, `xdg-run/gnupg` or `xdg-run/pulse`
  could plant one pointing at the session bus), the file must be a
  socket owned by the user or root, and it is bound by file descriptor.
  A socket named by a client configuration in the home directory
  (`~/.config/pulse/client.conf` and its includes, the legacy `~/.pulse`
  runtime link, `~/.cups/client.conf`) must also be in
  `$XDG_RUNTIME_DIR/pulse`, `/run/pulse` or `/run/cups`; otherwise the
  launcher warns and binds the default socket. Before, as under Flatpak,
  an app that could write those files or directories could choose the
  socket other apps received. `.include` is bounded. Writable Flathub
  grants of `xdg-config/pulse`, `xdg-config/user-dirs.dirs`, `~/.pulse`
  and `~/.cups` are dropped as host-escape grants, and writable Flathub
  grants of `xdg-run/keyring`, `xdg-run/gnupg` and `xdg-run/pulse` are
  kept read-only (about 35 apps) (security-tradeoffs.md 6.9).

## [0.2.0] - 2026-12-22

### Added

- Docs: security trade-off 6.7 says that audio is not isolated: an app
  with the PulseAudio socket, which most media apps get from their Flathub
  profile, can play, record every source including microphones, and see
  and, by claiming to be a sound manager, control other apps' streams, as
  under Flatpak. The socket brings the sound cards' nodes (`/dev/snd`),
  through which an app reaches a card past the sound server, and
  `devices=all` brings them without the socket. It recommends
  `apps.<name>.permissions = [ "--nosocket=pulseaudio" ]` for apps that
  need no audio, and removing `devices=all` too where it is not needed.
  `docs/roadmap-v2.md` §6.18 and `TODO.md` list the options for isolation
  (a filtering proxy, a WirePlumber access policy, a portal for the
  microphone); none is built.
- Tests: `vm-sockets` records from a virtual microphone and lists another
  app's stream from an app whose Flathub-style profile grants
  `sockets=pulseaudio`, and checks that `--nosocket=pulseaudio` in
  `apps.<name>.permissions` removes the socket and `/dev/snd`. The VM tests share a
  `mkTestDb` helper for test database entries.
- Docs: `docs/comparison.md` compares flatnix with sandnix, sbox and
  microvm.nix, including where each is stronger, and has a section on
  nix-bwrapper's Flatpak manifest import (`flatpak.manifestFile`) next to
  flatnix's Flathub database.
- `docs/confinement.md`: how confined the app matrix's apps are under
  flatnix, with the default settings and with `strictness = "narrowed"`:
  how many get the network, the whole home directory or the host, which
  sockets, devices and bus names they reach, which host-escape grants
  flatnix withholds, and the report's `CHECK` and `NOTE` lines. The
  figures come from the apps' generated profiles and report; no app is
  started. `scripts/app-matrix confinement` (`just confinement`)
  computes them again.
- Docs: `docs/security-core.md` names the security-critical core, the
  files that decide what a sandboxed app can reach, with what each one
  decides, the invariants per area and the size in lines of code (about
  38,000 at the time of writing, generated Flathub data left out). `just
  security-core` prints the current sizes, and `just hygiene` fails when
  a file under `launcher/src/`, `lib/`, `modules/`, `seccomp/` or `db/`
  is not listed as core or outside it,
  or when the page's sizes drift far from the measured ones.

### Changed

- The README is under a third of its former length: the problem, the one line that turns flatnix on, a short comparison with other tools, the quick start, the status and limits, and links. What it held moved into the documentation: the binary cache and Home Manager setup to `docs/configuration.md`, the report and `--show-permissions` examples to `docs/troubleshooting.md`, the security model, what stays unsandboxed and the known gaps to `docs/flatpak-comparison.md`, the tested platforms and NixOS releases to `docs/compatibility.md`, how it works to `docs/architecture.md`, and the list of code derived from Flatpak to `CONTRIBUTING.md`.
- Tests: `vm-host-services` states what its USB checks guard: each app is
  asked and recorded under its own app id. It checks that the two apps
  with the same `--usb` list have different ids, and that a refused app
  has no entry in the permission store, whatever the store's output
  format. The test's portal client gives up after a few
  `FinishAcquireDevices` calls that do not finish.
- CI's unit-test step fails when a test prints `SKIPPED` and is not on the
  allow-list `scripts/ci-allowed-skips`, when a `SKIPPED` line does not
  name its test, or when a test on it no longer skips, unless the entry is marked as depending on the runner
  (`scripts/check-ci-skips.py`). CONTRIBUTING.md says what
  `scripts/check-test-skips.py` flags and what it does not see.
- The weekly fuzz run's cleanup of old corpus cache entries warns instead
  of failing when one delete fails.
- The version of every component (the launcher, `flatnix-mkprofile`,
  `flatnix-migrate`, `flatnix-seccomp-gen`) is the project's version, read
  from one file, `VERSION`; `just hygiene` and the flake check
  `eval-versions` fail when a copy differs. Release notes are printed by
  `just release-notes <version>`, with links to the documentation of the
  released tag ([docs/releasing.md](docs/releasing.md#11-version-numbers)).

### Fixed

- Alias table: the program-name aliases `Telegram` and `spotify` are gone.
  In nixos-26.11, 64Gram, a Telegram Desktop fork that is not on Flathub,
  installs `bin/Telegram` and got Telegram's app ID, permissions and
  `~/.var/app` directory. Telegram resolves through its pname and the
  Flathub ID it ships. Spotify resolves through its pname and
  `spotify.desktop`, which `spotifywm` (Spotify with a window-class fix)
  also ships. New key `ppsspp`: nixos-unstable merged `ppsspp-qt`,
  `ppsspp-sdl` and `ppsspp-sdl-wayland` into it, and the old keys stay
  for nixos-26.11. `check-aliases` reports a key that only newer nixpkgs
  releases have (`bruno-bin`, added after nixos-26.11) as info instead of
  a warning, still warns when a newer release lacks a key that an older
  one has, and lists a program-name collision for every release that has
  it, at the worst status. The weekly database update also checks the
  alias table against current nixos-unstable, so a package that
  disappears or is renamed there shows before a `flake.lock` update.
- Tests: `test_bounded.py` checks that a command under `bounded.py` reads
  `/dev/null`, also when the test run's own stdin is at end of file, and
  that it does not hold the caller's pipes. `bounded.py` also kills
  processes forked while it kills the timed-out command, and a failing
  `alice_launch_ok` shows what runuser and the session wrapper wrote.
  vm-wayland's checks for the sandboxed window match sway's tree in a
  variable instead of piping it to `grep -q`, so they would stay correct
  in a shell with `pipefail` set, where SIGPIPE on a tree larger than a
  pipe's buffer would turn the "window gone" check into a pass.
- Tests: the VM tests' waits for a released instance lock, an exited
  process, a released D-Bus name, a stopped unit, a closed port, a
  background app gone from `flatpak ps` and a closed window no longer
  pass when the command that looks fails (an unreadable lock file, a bad
  `pgrep` pattern, no bus, no compositor socket): they wait for the
  answer that says it is gone. `just hygiene` flags `wait_until_fails`,
  which ends on any failure, unless a comment says why that is meant.
- Tests: Python unit test skips print a line `SKIPPED <test>: <reason>`
  (`scripts/pyunit.py`, which `just unit` runs every Python test file
  through), so CI's skip allow-list covers them as it covers the
  launcher's; the CI check fails on a unittest run whose skips print no
  such line. The development shell has the `brotli` module, so the alias
  checker's brotli test runs instead of skipping.
- Tests: `bounded.py`'s kill loop is tested with a real process forked
  after its first snapshot.
- Tests: `bounded.py`, its unit test and the app matrix's sandbox check
  treat a process in the dead state (`X`), which a process is in for a
  moment while its parent reaps it, as exited, as they treat a zombie.
  `test_bounded.py`'s late-fork test failed now and then when it read the
  killed process's state in that moment.

## [0.1.0] - 2026-12-21

The first release. Everything below is new.

### Added

- App matrix: `tests/apps/expected.json` records the expected verdict of
  each app, with a reason category (not flatnix, the test environment, or
  a known issue with a link) for every FAIL and SKIP;
  `scripts/app-matrix report --expected` fails on a worse verdict (always
  on a new security FAIL) and lists the better ones. A new daily workflow
  runs the matrix against the head of nixos-unstable and compares it with
  the file; the weekly run stays on the locked nixpkgs.
- Audit mode, first version: `FLATNIX_AUDIT=1 <app>` records what the
  session bus proxy refused and, when the app exits, prints the
  `--talk-name` and `--own-name` lines that would have allowed it, as a
  snippet for `apps.<name>.permissions`. Host-escape names, portal names
  and portal backends are named with the reason and never offered as a
  line; an `--own-name` line for a name outside the app ID is marked
  `CHECK`; the report ends with a marker line, and the output says that it
  covers only what the run did. The app
  runs with the same sandbox; nothing is granted or written. Off by
  default. Files, the network and the system and accessibility buses are
  not recorded yet (docs/roadmap-v2.md 6.2).
- [docs/security-audit-scope.md](docs/security-audit-scope.md): what an
  outside security auditor needs in one place: the threat model, what is
  in and out of scope, where untrusted input enters, how to build and run
  the tests, the existing coverage and the known open items.
- `flatnix cves [appId...]` lists known vulnerabilities (CVEs) in each
  app's package closure next to the app's broad grants, with a `NOTE` for
  an app that has both. It runs vulnix on request, never during a build,
  and matches the downloaded NVD feed locally; `--json` and `--mirror URL`
  are supported. Off by default: turn it on with
  `security.flatnix.cves.enable = true`. The report then only says that
  the command exists. vulnix's cache is kept in `$XDG_RUNTIME_DIR/.flatnix`,
  out of every sandbox's reach. See [docs/cves.md](docs/cves.md).
- `dconf.enable`: each GUI app gets the host's dconf defaults and locks for its own settings path (and the `paths` of its `[X-DConf]` entry) at `/etc/glib-2.0/settings`, and on its first start a copy of the user's values under its `migrate-path`, as Flatpak's `flatpak_run_add_dconf_args` does. Off by default; the launcher reads dconf's databases with its own GVDB and GVariant readers, fuzzed against GLib (security-tradeoffs.md 4.17).
- Security trade-offs 6.6: an app with the network shares the host's network namespace by default, as under Flatpak, and so reaches services on the host's loopback (CUPS on `localhost:631` without `--socket=cups`, local databases, development servers, debugging ports); how to find them and when to set `apps.<name>.network = "no-loopback"`. Linked from the CLI sandbox entry (8.3) and from "Network control" in docs/configuration.md.
- `flatnix-run --ephemeral <appId>` and `apps.<name>.ephemeral`: the app starts with a fresh, memory-backed `~/.var/app/<appId>` that is deleted when it exits. Off by default; documents opened through the portal and filesystem grants stay real (docs/configuration.md, "Ephemeral runs"; security-tradeoffs.md 4.12).
- `apps.<name>.limits` (`memoryMax`, `cpuQuota`, `ioWeight`, `tasksMax`): resource limits of the app's systemd scope and of each of its Spawn sub-sandboxes. No limits by default (docs/configuration.md, "Resource limits").
- `security.flatnix.fhs.x11`, off by default (`"policy"`): with
  `"declared"`, apps in FHS mode (`buildFHSEnv` packages) that declare
  Wayland and X11 keep their X11 under `x11 = "wayland-preferred"`, as with
  `apps.<name>.x11 = "flatpak"` for each of them. It never adds X11, and
  per-app `x11`, a global `deny` and non-FHS apps are unaffected. The
  report marks each such app with `CHECK: X11 kept (fhs.x11 = declared)`.
  See [security trade-off 2.4](docs/security-tradeoffs/02-display.md#24-x11-for-fhs-apps-fhsx11).
- `flatnix doctor` checks the host for what flatnix needs and prints one `PASS`, `WARN`, `FAIL` or `SKIP` line per item with its fix: unprivileged user namespaces (with the AppArmor restriction of Ubuntu 23.10 and later), Landlock and the LSM list, xdg-desktop-portal and a backend for the desktop, the compositor's Wayland security context, the PipeWire and PulseAudio sockets, an X server on TCP, the Flathub database's age, Spawn turned off next to a system Flatpak, and the unsandboxed copies `flatnix check` finds. It only reads and exits 1 when an item fails. See [Run flatnix doctor first](docs/troubleshooting.md#run-flatnix-doctor-first).
- `flatnix run [--app-id ID] <installable> [-- args]`, off unless `security.flatnix.imperativeRun.enable` is set: builds a flake's package with the configuration's builder and global settings and runs it sandboxed where `nix run` would run it unsandboxed. Runs get the strict profile and the app ID `org.flatnix.run.<pname>`: no Flathub match, alias or own ID from the package's files and no `apps.<name>` entry; `--app-id` names the app ID (and with a Flathub entry its permissions). It refuses to run a program the wrapper does not sandbox, and evaluates only the store path of the file the configuration installs. It evaluates in pure mode, as `nix run` does, so the flake's code reads no environment variables and no file by its absolute path, and nixpkgs overlays in the home directory do not reach the builder, which uses the configuration's own sandbox tools. Evaluation itself is not sandboxed, as with `nix run`: a flake can still name any file the user can read as an input, which Nix copies into the store for the flake's code to read. See [Running a package imperatively](docs/configuration.md#running-a-package-imperatively) and [security-tradeoffs.md 5.7](docs/security-tradeoffs/05-what-stays-unsandboxed.md#57-flatnix-run-sandboxes-the-program-not-the-evaluation).
- Fuzz targets for the X11 (Xauthority, `DISPLAY`, `/proc/net/tcp`),
  `PULSE_SERVER`, Qt plugin metadata and configuration, and permissions
  manifest parsers, and property tests on random mutations for
  mkprofile's ELF and metainfo readers. A pull request that changes the
  launcher runs every fuzz target for a few seconds
  (`launcher/fuzz/README.md`).
- When an app fails within 10 seconds of its start (a non-zero status or a
  crash signal), the launcher names the likely cause and the setting to try
  where generic signals point to one (SIGSYS without the multiarch filter,
  status 126 or 127, a prebuilt program's loader or `#!` interpreter outside
  the store, no X11 display), and keeps its own messages of that start, debug
  lines included, in `$XDG_RUNTIME_DIR/.flatnix/last-failure/<appId>.log`
  (mode 0600, at most 256 KiB) for bug reports. See
  [troubleshooting.md](docs/troubleshooting.md#when-an-app-fails-at-start).
- `security.flatnix.strictness = "narrowed"` and `apps.<name>.strictness`: replace an app's broad Flathub filesystem grants by narrow ones, by grant rules in `lib/data/narrowing.json` (`home`, `host` and `host-root` become `xdg-documents` and `xdg-download` in the grant's mode, plus the FileChooser portal), when the app carries the FileChooser portal's client code. Grants you add or acknowledge are never narrowed; the report marks each narrowed and each kept grant. Off by default (docs/configuration.md, "Narrowing by rule"; security-tradeoffs.md 4.14).
- `scripts/app-matrix --strictness narrowed` runs the app matrix with those rules (`legacyPackages.<system>.appMatrixNarrowed`; docs/app-matrix.md 9).
- `apps.<name>.network = "no-loopback"` or `"no-lan"`: an app with the network gets a private network namespace connected through pasta, without the host's loopback services and abstract sockets, and with `"no-lan"` without private, link-local and multicast destinations; DNS goes to the host's resolver. Off by default; Spawn sub-sandboxes of such an app get no network (docs/configuration.md, "Network control"; security-tradeoffs.md 6.5).
- `notifyBlocked` and `apps.<name>.notifyBlocked` (off by default): a
  desktop notification when the session bus proxy refuses an app a D-Bus
  name it may not own or may not see, with the Nix line that would grant
  it. flatnix never adds the line itself; host-escape names and portal
  names withheld by `dynamicLauncher` and `spawn`, and requests to own
  any portal name, get an explanation instead of a line. Once per name,
  at most five per launch and one every five seconds; off while
  `FLATNIX_LOG_DBUS` is set. See docs/configuration.md, "Notifications
  for refused D-Bus names".
- `flatnix permissions <appId>` lists an app's effective permissions, each with where it comes from (the Flathub entry, flatnix's base, its curated overrides and generated layers such as the X11 policy, your `apps.<name>` entries, or an override file at launch); `--nix` prints the `apps.<name>.permissions` list with your current entries and, commented out, the line that revokes each other grant. It only prints. The sources are recorded at build time with the new option `security.flatnix.permissionOrigins` (off by default; the profiles are unchanged without it). See [Where a permission comes from](docs/configuration.md#where-a-permission-comes-from).
- An optional GitHub Action, `.github/actions/permissions-diff`, for
  repositories that hold a NixOS or Home Manager configuration: it builds
  the permissions manifest at a pull request's base and head and writes
  the `flatnix-permissions-diff` result to the job summary, can fail on a
  new or widened app (`fail-on-widen`) and can compare with a reviewed team
  baseline file instead (`baseline`). A companion action,
  `.github/actions/permissions-diff-comment`, posts the report as a pull
  request comment from a separate `workflow_run` job that treats the
  report as untrusted data. Nothing runs unless a repository adds them. See
  [updates.md 2.4](docs/updates.md#24-in-pull-requests-to-your-configuration-github-action-optional)
  and [security trade-off 4.16](docs/security-tradeoffs/04-identity-permissions-and-data.md#416-permission-diffs-in-pull-requests-a-report-not-a-gate).
- When the D-Bus proxy of a running app dies, the launcher now reports it
  on stderr and in the journal and removes the proxy's stale sockets. The
  app keeps running without bus access, as before and as under Flatpak; it
  never reaches the host's bus. `vm-process` kills the proxy of a running
  app and stress-tests 20 concurrent launches and 20 restarts for leaked
  proxies, sockets, instance records and directories.
- A release policy in [docs/releasing.md](docs/releasing.md): versions
  follow Semantic Versioning, starting at `v0.1.0`; a release line is
  `<major>.<minor>` with a `release-<major>.<minor>.x` branch. While the
  version is 0.x, a minor release may change options and defaults, with a
  changelog note and the deprecation mechanism, and the deprecation window
  is at least one minor release and at least one month. From 1.0 on,
  removed options and defaults that narrow or widen a sandbox need a new
  major version, and the window is at least two minor releases and at
  least three months. The move to 1.0 needs an outside security review
  and a stable option set. An opt-in feature becomes a default only after
  a release line as opt-in, VM tests, an app matrix run with it on, an
  updated trade-off entry, and a changelog note. An urgent security fix
  that narrows a sandbox, and Flathub database refreshes, may still ship
  in a patch release.
- `modules/deprecated-options.nix` refuses a `since` that is neither
  `"unreleased"` nor a version such as `"0.2.0"`
  (`eval-deprecated-options`).
- Rolling back an update: the whole generation, the flatnix input, or one
  app ([docs/updates.md](docs/updates.md#4-rolling-back)).
- An option deprecation policy: a renamed option keeps working with a
  warning, and an option whose feature is gone is still accepted with a
  warning, for its deprecation window (while the version is 0.x at least
  one minor release and at least one month; from 1.0 on at least two
  minor releases and at least three months, whichever is longer) before
  it becomes an error. The list is
  `modules/deprecated-options.json`, checked by `eval-deprecated-options`
  ([CONTRIBUTING.md](CONTRIBUTING.md#deprecating-options)).
- `scripts/check-reproducible` (`just reproducible`) builds a wrapper and
  its flatnix inputs a second time and fails if an output differs; CI runs
  it ([docs/releasing.md](docs/releasing.md)), which also describes release
  branches, tags and what a release must pass.
- Design notes for further features in `docs/roadmap-v2.md` §6: narrowing Flathub's broad grants with a curated table, an audit mode that prints minimal permissions, notifications for blocked actions, per-app network control, `flatnix run` for imperative runs, dconf binds and `migrate-path`, Steam and FHS apps, CVE and provenance reports, per-app seccomp allowlists, a permissions viewer, permission diffs in CI, aarch64 VM tests, tests for untested paths, more fuzz targets and an outside audit. Each note gives the problem, design, default, trade-offs, decisions, tests and size. Nothing is implemented and no default changes.
- The report shows where each app's code comes from, as `provenance=source`, `binary` or `unknown`, taken from the package's `meta.sourceProvenance`. A binary app that keeps a broad Flathub grant or a `host` grant gets a `NOTE`. `report.json` has `provenance` and `sourceProvenance` per group, and the profile (`match.sourceProvenance`) and the permissions manifest record the package's values. The field is the package maintainers' metadata and is not verified. `flatnix-permissions-diff` never counts a change of it as a widening and compares older manifests without it as before (security-tradeoffs.md 4.13).
- Tests: `vm-host-services` drives the USB portal's `AcquireDevices`
  end to end through xdg-desktop-portal, with a stand-in backend for the
  consent step. An approved app gets a read-only fd on the emulated
  device; a refused one, one asking for writable access the user does not
  have, and apps whose `--usb` lists do not cover the device get none. A second
  app with the same list does not inherit another app's approval.
- VM tests for paths that had none: `vm-host-services` (cups and pcsc with
  real daemons, `per-app-dev-shm`, and what the USB portal enumerates for
  `--usb`/`--nousb`, next to `--device=usb`) and `vm-xorg` (X11 apps, the
  Xauthority filter and the abstract X socket with and without Landlock on
  a real Xorg server). Both run in existing CI groups.

#### Sandboxing

- `security.flatnix.enable` for NixOS and Home Manager: every graphical app
  in `environment.systemPackages`, `users.users.<name>.packages` and
  `home.packages` starts in a bubblewrap sandbox built the way `flatpak run`
  builds one. Packages are not rebuilt. Each gets a small wrapper
  derivation, and evaluation needs no import-from-derivation.
- Flathub permissions: a vendored snapshot of Flathub's built app metadata
  (`db/`), refreshed weekly by CI or with `nix run .#flathub-db-update`.
  Apps are matched by metainfo, desktop-file IDs, their program names and a
  curated alias table (`lib/data/aliases.json`). Unmatched apps get a
  strict default profile: a window and the GPU, and no network, audio, host
  files or bus names.
- Grants that let an app run code on the host are never taken from
  Flathub, and the report lists them as `CHECK`. These are:
  - `org.freedesktop.Flatpak`, `org.freedesktop.systemd1`, raw bus sockets
    and container sockets;
  - writes to autostart, systemd, D-Bus service, `~/.local/bin` or shell
    and session start-up locations, or to a directory between them and
    `xdg-config`, `xdg-data` or the home directory (whole `xdg-config`,
    `xdg-data` and `~/.local` are broad grants, and reported);
  - writes to other locations a host program runs or loads code from:
    compositor, GTK, dconf, git, ssh and gpg configuration, shell
    extensions, browser profiles and native-messaging manifests, and the
    user's Flatpak and Steam client trees.
  A dropped bus-name wildcard such as `org.kde.*=own` leaves the tray
  names it covers (`org.kde.StatusNotifierWatcher` and
  `org.kde.StatusNotifierItem-2-1` to `-2-4`), so the app keeps its tray
  icon. The wildcard's `match.dropped` entry in the profile lists them as
  `kept`, and `flatnix-run` reads that field (profiles with it were
  refused, so such an app could not start).
- A package whose own ID differs from its Flathub ID only in case (meld:
  `org.gnome.Meld` and `org.gnome.meld`) may also own `<its ID>.*`, so its
  single-instance name works (layer `nix-own-id:<ID>`, report `NOTE`).
- The report marks an app with `CHECK` when the session proxy will refuse
  a bus name its program registers at start: an own ID that was refused
  (`refusedOwnIds`, with the reason), an ID the package declares next to
  the app ID it runs as (`declaredIdsNotOwned`), and the tray name an
  Electron 43 or 44 runtime asks for (`trayNameNotGranted`). Each line
  names the grant that fixes it; nothing is granted.
- Portal interfaces of a host xdg-desktop-portal newer than flatnix's list
  stay reachable: the launcher allows the `org.freedesktop.portal.*`
  interfaces it finds in the host's `dbus-1/interfaces` directories, never
  DynamicLauncher or the Flatpak portal's Spawn interface. The flake check
  `portal-interfaces` fails when nixpkgs' portal adds one the list lacks.
- The report marks an app with `CHECK` when it links a package whose
  session D-Bus services its profile hides (Evolution and
  evolution-data-server), with the grant that reaches the host's service
  ([troubleshooting.md](docs/troubleshooting.md#an-app-cannot-reach-a-service-it-links)).
  Nothing is granted.
- Flatpak parity: `/.flatpak-info`, instance directories shared with real
  Flatpak (`flatpak ps` lists flatnix apps), `xdg-dbus-proxy` in its own
  `bwrap` with Flatpak's filtering, the accessibility bus, the document
  portal and `--file-forwarding`, Wayland `wp_security_context_v1` (engine
  `org.flatpak`), and Flatpak's seccomp filter in all 16 variants,
  byte-identical to Flatpak 1.18.6 on x86_64.
- Export sanitisation with Flatpak's export rules
  ([architecture.md §5.4.1](docs/architecture.md#541-export-sanitisation-flatpaks-export-rules)).
  The manifest lists every change in `exports`.
  - Desktop entries, autostart entries and D-Bus service files of a
    sandboxed app keep only Flatpak's allowed keys (`X-KDE-SubstituteUID`,
    `X-GNOME-Bugzilla-ExtraInfoScript`, `AutostartCondition` and similar
    keys are dropped). They are parsed with GKeyFile's rules, written back
    in a canonical form, and must be `Type=Application` or `Service`.
  - A D-Bus service file must be named `<Name>.service`. Other files in
    `share/applications` (`mimeapps.list`, `defaults.list`) are not
    exported.
  - Conditional or disabled autostart entries, and those tied to a GNOME
    session phase or hidden under systemd, become `Hidden=true` instead of
    starting at login.
  - Exported MIME packages lose `<magic>`, `<root-XML>` and `<treemagic>`
    rules and get glob weight 5. The generated MIME database is not
    exported.
  - GNOME Shell search providers get `DefaultDisabled=true` and must name
    the app's own desktop ID and bus name. KRunner D-Bus plugins are
    filtered by name and bus name.
- Hardening beyond Flatpak: an environment allowlist, a read-only root with
  `$HOME` as a tmpfs, only the app's store closure mounted, refusal of a
  setuid `bwrap`, and a guard on Flatpak's and flatnix's runtime
  bookkeeping directories.
- Launch points are rewritten: `bin/*`, desktop files, D-Bus services,
  systemd user units and autostart entries all go through the launcher.
  Shell start-up and completion scripts and plugin directories of sandboxed
  packages are not exported.
- The launcher supervises the sandbox: exit status, signals (`timeout`,
  `kill`, ^C, ^Z) and the controlling terminal behave as for an
  unsandboxed program.
- The D-Bus proxy ignores SIGHUP, SIGINT and SIGTERM and exits with its
  sandbox. Stopping an app's service or scope, or logging out, therefore
  does not close its buses before the app has shut down. Electron 33
  aborts on a lost bus connection with SIGTRAP and a core dump.
- X11 policy (`security.flatnix.x11`, per app `apps.<name>.x11`), default
  `wayland-preferred`. An app that declares Wayland, also conditionally,
  gets X11 only on a session without Wayland: its `x11` grant becomes
  `fallback-x11`. The policy only takes grants away. It adds no `wayland`
  and no toolkit-specific settings.
  - `deny` removes the X11 socket and `DISPLAY` everywhere. An X server
    that listens on TCP stays reachable for network apps. The report
    flags those that can also read the cookie, and the launcher warns at
    start when something listens on TCP ports 6000 to 6063. `flatpak`
    keeps the declared permissions.
  - The report marks X11 apps and every rewritten app `CHECK`.
  - This changes what Flathub-matched apps with `wayland` and `x11` get on
    a Wayland session (234 Flathub apps). Those that need X11 anyway have
    no window there until `apps.<name>.x11 = "flatpak"` is set, except
    X11-only clients, which keep their X11.
  - The build keeps X11 only on positive evidence and removes it in every
    unclear case. It keeps X11 when there is no Wayland window code
    (xdg-shell, `xdg_wm_base`) in the files it searches, the search
    completed, and the app imports an X11 connection call. The files
    searched are the programs the app runs (exec targets of its wrappers
    only; for a binary wrapper, the first argument of its embedded
    `makeCWrapper` command), the libraries they link or `dlopen()` through
    their `RUNPATH`, the ELF files of the app's own packages, the shared
    objects under `lib/` of the packages of those libraries, and the
    shared objects in the library directories its wrappers name
    (`QT_PLUGIN_PATH`, `LD_LIBRARY_PATH`, whatever the variable). The
    search counts as complete when no bound cut it short; a depth bound
    counts only when it hides a file to read. The import must be an
    undefined dynamic symbol (`XOpenDisplay`, `xcb_connect`, the X
    Toolkit's `XtOpenApplication` and related calls) in a program the app
    runs, an ELF file of its package or a library directly in its
    `DT_NEEDED` list; linking libX11 alone does not count.
  - Measured in
    [wayland-only.md 2.6](docs/wayland-only.md#26-x11-client-detection):
    xterm, xeyes, st, feh, mupdf-x11, the Lucid build of Emacs and Octave
    keep X11. GTK, Qt 5 and 6, SDL, Electron and Chromium, Firefox, Wine,
    Python, Eclipse and Nyxt apps lose it. So do apps that need X11 but
    that the detection cannot tell apart: Java apps (the JDK links GTK 3
    or puts it on `LD_LIBRARY_PATH`), tigervnc's viewer and the Steam
    client.
  - The report says `CHECK: X11 kept: <program> uses X11 (imports
    <symbol>) and has no Wayland client code` or `CHECK: X11 removed
    (wayland-preferred): no Wayland window code found, but no X11-only
    evidence either`. The manifest's `x11.detection` holds the evidence.
  - An app whose own environment, desktop entry `Exec` line or wrapper
    sets a toolkit's backend variable to X11 only (`SDL_VIDEODRIVER=x11`,
    `SDL_VIDEO_DRIVER`, `GDK_BACKEND=x11`, `QT_QPA_PLATFORM=xcb`,
    `ELECTRON_OZONE_PLATFORM_HINT=x11`) keeps its declared X11 as well,
    whatever Wayland code it carries. nixpkgs' ppsspp, which sets
    `SDL_VIDEODRIVER=x11`, starts again on a Wayland session. A default
    that the session's environment can override (`--set-default`) does
    not count. The report says `CHECK: X11 kept: <wrapper> sets
    <NAME>=<value>`, and the manifest's `x11.detection.x11.setting` holds
    the value.
  - An explicit `apps.<name>.x11` overrides the detection, and the
    detection never adds X11. Apps that have a Wayland backend but select
    X11 in their own code need `apps.<name>.x11 = "flatpak"` as well.
- `XDG_SESSION_TYPE` inside the sandbox names the only display the app
  has: `x11` when it has X11 and no Wayland socket, `wayland` when it has
  Wayland and no X11. With both or neither it keeps the host's value. A
  value set by the app's own environment (`apps.<name>.environment`) or
  passed explicitly by a Spawn or relaunch caller wins. Flatpak passes the
  host's value.
  - Chromium 140 to 156 (Electron 38 to 45) choose their display backend
    from this variable alone. With the host's value, an x11-only Electron
    app on a Wayland session (Flathub's `--socket=x11` without Wayland, for
    example FTB) exits at start with "Failed to connect to Wayland
    display", and an app whose X11 the X11 policy withheld exits with
    "Missing X server" on a compositor started from a console
    (`XDG_SESSION_TYPE=tty`). Chromium 157 applies the same rule itself
    (architecture.md §6.6 step 6; `vm-x11-policy`, `vm-electron`).
  - Chromium's process singleton needs no change: Chromium removes a
    stale `SingletonLock` after a crash on the next start, and a second
    launch reaches the running instance through the per-app `/tmp`, as in
    Flatpak (architecture.md §9.2; `vm-electron`).
- Landlock IPC scoping (`security.flatnix.landlock`, default `auto`, Linux
  6.12 or later), stricter than Flatpak. The sandbox cannot connect to
  abstract unix sockets created outside it (with `--share=network`: the X
  server's, other sandboxes' and host services') and cannot signal
  processes outside it. Apps granted X11 and the network get the signal
  scope only. Without Landlock, an app with the network refuses to start
  under `x11 = "deny"` (`apps.<name>.landlock = "off"` accepts the risk),
  and under `wayland-preferred` the launcher warns that the X server's
  abstract socket stays reachable.
- On Linux 6.12 or later, where upstream Landlock has ABI 6, a launch
  without Landlock warns on stderr and names the cause: Landlock is built
  in but missing from `lsm=` (on NixOS, from `security.lsm`), the kernel
  has no Landlock syscalls (built without `CONFIG_SECURITY_LANDLOCK`, or
  a seccomp filter blocks them), or another probe error. On older
  kernels, where running without Landlock is the normal case, it is a
  debug line. The errors of `require` and of
  `x11 = "deny"` with the network name the same cause, and
  `landlock = "off"` silences the warning (security-tradeoffs.md 1.2;
  `vm-landlock-unavailable`).
- FHS mode for `buildFHSEnv` packages (`fhs.enable`, default on). flatnix
  builds the package's FHS root inside its own sandbox instead of running
  the package's bubblewrap script, without the host `/etc` or host
  directories. Multi-arch roots get the `multiarch` seccomp filter, so
  32-bit programs run. The package's own bubblewrap options are not
  applied. Each launcher of a package runs its own `runScript` (found from
  its bubblewrap script's `/init`), and a launcher whose program cannot be
  told apart fails the build. Steam is sandboxed (see [Steam](#steam)).
  The other game launchers stay excluded for now, and `steam-run` is
  sandboxed on request (`extraPackagesToWrap`).
- FHS mode: a desktop entry, D-Bus service or user unit that names a
  launcher by its absolute path (`$out/bin/<name>`, as `onlyoffice-desktopeditors`
  and other nixpkgs packages write it) runs that launcher's `runScript` in
  the sandbox, as the default command does. Before, the app failed to start
  with `bwrap: execvp ...: No such file or directory`: the path leads to the
  package's bubblewrap script, which is not in the sandbox. Tests:
  `lib-tests` `fhs-absolute-exec`, `vm-fhs-env`.
- The report says `CHECK` for every app whose profile turns on the
  `multiarch` seccomp filter (32-bit syscalls allowed, socket families not
  filtered), not only for multi-arch FHS roots. It names the layers that
  granted the filter: the matched Flathub entry, `nix-overrides`, the FHS
  root or `apps.<name>.permissions` (manifest: `multiarch.from`). A
  Flathub grant was written for Flathub's build, and the nixpkgs build may
  be 64-bit only. `apps.<name>.permissions = [ "--disallow=multiarch" ]`
  removes the filter and the `CHECK`
  ([security-tradeoffs.md 1.3](docs/security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)).
- The report flags packages (except multi-arch FHS roots) that ship
  dynamically linked 32-bit programs while their profile has no multiarch
  grant (`CHECK: <path> is a 32-bit program; without multiarch seccomp
  kills it (Bad system call)`), or only a conditional one
  (`--allow-if=multiarch:<condition>`; the `CHECK` names the condition).
  It counts 32-bit ELF programs whose program interpreter is in the Nix
  store, for the 32-bit machine the multiarch filter adds (i386 on x86_64,
  32-bit Arm on aarch64); static images, relocatable objects and programs
  that expect a loader such as `/lib/ld-linux.so.2`, which cannot start
  outside FHS mode, do not count. The manifest lists them in
  `compatPrograms`. Nothing is granted or removed
  automatically, and a missing `CHECK` proves nothing
  ([security-tradeoffs.md 1.3](docs/security-tradeoffs/01-kernel-surface.md#13-seccomp-the-multiarch-filter-and-i386)).
  1.3 now also says that the multiarch filter allows `modify_ldt`.
- `security.flatnix.hardening.ioUring` (`"allow"` by default, as Flatpak),
  with `apps.<name>.ioUring` and `cli.<name>.ioUring`. With `"deny"` a
  second, flatnix-only seccomp filter (`stacked/no-io-uring.bpf`) is
  stacked on Flatpak's unchanged one, so `io_uring_setup`,
  `io_uring_enter` and `io_uring_register` return `ENOSYS`, also for the
  32-bit ABI of the `multiarch` filter and in Spawn sub-sandboxes. seccomp
  cannot inspect operations submitted through io_uring, so argument rules
  do not apply to them. Programs that need
  io_uring and have no fallback fail; the report marks each sandbox with a
  `NOTE`
  ([security-tradeoffs.md 1.5](docs/security-tradeoffs/01-kernel-surface.md#15-io_uring-hardeningiouring)).
- Opt-in `apps.<name>.allowUserNamespaces` for apps that build their own
  namespace sandbox, such as Gecko-based browsers
  ([Firefox-based browsers](docs/apps.md#firefox-based-browsers)). It is
  never set automatically.
  - It keeps `--unshare-user`, drops `--disable-userns` and uses the
    flatnix-only `nsnomount` seccomp variant of the app's filter (profile
    `options.userNamespaces`). `unshare`, `chroot` and
    `clone(CLONE_NEWUSER)` are allowed; `mount`, `umount2` and
    `pivot_root` stay blocked. The wider `userns` variant of CLI sandboxes
    is unchanged.
  - Firefox's content processes get their own user, network and IPC
    namespaces and chroot inside flatnix's sandbox (`vm-userns`).
  - The report marks such apps with a `CHECK` that also names the grants
    (`wayland`, `pulseaudio`, `xdg-run/pipewire-0` and others) through
    which a chrooted process could hide or forge its `/.flatpak-info`
    towards services that identify clients by it. Only grants that reach
    PipeWire, its PulseAudio server or a plain Wayland socket at their
    default names are named; other paths under `/run` or the runtime
    directory, such as `/run/udev`, are not. The `wayland` socket is left
    out with `wayland.securityContext = "require"`.
  - On the PulseAudio socket this gains nothing (`vm-sockets`, for apps
    with `devices=all` and `devices=dri`). `pipewire-pulse` believes a
    hidden or forged identity, but any client of the socket can declare
    itself a sound manager and get full access, and every client can play
    and record. The recommended configuration names the socket:
    `--nosocket=pulseaudio` for apps that need neither sound nor the
    microphone.
  - Spawn requests that join the app's pid namespace (`EXPOSE_PIDS`,
    `SHARE_PIDS`) are refused, and setting it together with
    `chromiumSandbox = "zypak"` is a build error.
  - The decision advice (docs/apps.md, security-tradeoffs.md 1.1, the
    option description) does not hinge on whether the host allows
    unprivileged user namespaces: every flatnix host does, because the
    NixOS module refuses `security.allowUserNamespaces = false` and a zero
    `user.max_user_namespaces` or `kernel.unprivileged_userns_clone`. The
    choice is the app's own content-process isolation against more kernel
    surface for the whole app. The `eval-host-userns` check pins those
    assertions.
  - Every direct PipeWire socket grant that the Flathub profile,
    nix-overrides or another generated layer makes (`xdg-run/pipewire-*`
    or `/run/user/<uid>/pipewire-*`, such as `pipewire-0` and
    `pipewire-0-manager`, in any mode) is withheld from such an app,
    because a chrooted process could otherwise hide or forge its identity
    towards PipeWire. The profile gets the layer `nix-userns:pipewire` and
    a `match.dropped` entry per socket, the manifest
    `userNamespacesWithheld`, and the report a `NOTE`.
    `apps.<name>.permissions` merge later and can grant the socket back;
    the identity `CHECK` then names it. The PulseAudio socket, `host` and
    `host-root` are not withheld. The recommended configuration is
    `allowUserNamespaces = true` alone
    ([security trade-offs](docs/security-tradeoffs.md) 1.1; `vm-userns`,
    lib tests `userns-pipewire-*`).
  - The flatnix-only `nsnomount` and `userns` seccomp variants (GUI apps
    and CLI sandboxes with `allowUserNamespaces`) refuse netfilter
    configuration in the app's own network namespace:
    `socket(AF_NETLINK, *, NETLINK_NETFILTER)` fails with `EAFNOSUPPORT`,
    and `setsockopt` of the x_tables replace and add-counters options
    (iptables, ip6tables, arptables, ebtables) with `EPERM`. Arguments are
    compared on their low 32 bits. `NETLINK_ROUTE`, other socket options,
    Gecko's content-process namespaces and a nested
    `bwrap --unshare-net` keep working. A tool that sets up a firewall in
    a network namespace of its own fails at that step. With `multiarch`
    the rules are left out, like Flatpak's socket family rules. seccomp
    does not see requests submitted through an io_uring ring, so these
    variants also refuse `io_uring_setup`, `io_uring_enter` and
    `io_uring_register` with `ENOSYS`, also with `multiarch`; programs
    fall back to ordinary system calls, and one that requires io_uring
    fails. The 16
    Flatpak filters are unchanged ([security trade-offs](docs/security-tradeoffs.md)
    1.1 and 8.3, [seccomp/README.md](seccomp/README.md);
    `seccomp-behaviour`, `seccomp-golden`, `vm-userns`, `vm-cli-grants`).
- Restrictions from `flatpak override` and Flatseal files apply to the
  flatnix app of the same ID; their grants do not. A broken override file
  (one GLib cannot parse, or with an invalid value) stops the launch with
  exit status 125 and names the file and line, as in Flatpak, so a
  restriction such as `!network` is never silently lost. A file that exists
  but cannot be read stops the launch too, where Flatpak ignores it. The
  same applies to `runtimeOverrides` files. The grants such a file asks for
  are named, not applied: each launch prints one warning that lists them
  (environment and `[X-DConf]` values left out, characters that are not
  graphic escaped, filesystems that a broader grant of the launch already
  gives left out), and
  `flatnix-run --show-permissions` lists them after the permissions as
  keyfile comments (`# Not applied: ...`).
- Read-only `extraBinds` and CLI sandbox `binds` of a directory whose
  entries are symlinks into the store (a NixOS `environment.etc` directory
  such as a browser's managed policies) show the app working links. The
  link targets' store paths are bound read-only with their closures, and
  the directory is re-created with links to them. Links are followed only
  through root-owned paths and into the store. Profile and system store
  paths stay out, and so does any store path whose closure holds one.
- Desktop components (bars, shells, launchers, notification daemons, lock
  screens, display tools) are recognised from generic signals, not program
  names. They stay unsandboxed, and the report lists them with the
  evidence. `desktopComponents = "report-only"` sandboxes them anyway. The
  signals are:
  - client code of privileged Wayland protocols of two or more kinds in
    their programs, followed through wrappers and shared libraries (a
    library of another package counts for one kind at most);
  - a user unit bound to `graphical-session.target` (not an app's own
    D-Bus activation unit);
  - a D-Bus service for a session-infrastructure name.
- Launcher-only packages (`makeDesktopItem`, Home Manager's
  `xdg.desktopEntries`) follow the program they start.
  - An entry that runs only an app's own commands gets that app's identity
    and permissions, or stays unsandboxed like an excluded target's own
    entry.
  - Entries the configuration wrote are trusted like the configuration:
    any arguments, and glue (a script or small helper) stays unsandboxed.
    These are `xdg.desktopEntries`, recognised by name and by saying what
    is configured, and the new `security.flatnix.userLaunchers`.
  - Every other entry is sandboxed as an unknown app. An entry for a
    desktop component without desktop entries of its own (a shell that
    its runtime starts) stays unsandboxed.
  - The report lists the entries left alone with all their `Exec` lines,
    and marks `CHECK` those the configuration did not write.
- A package whose desktop entries start bubblewrap themselves (nixpak and
  similar tools) gets a report `CHECK` and a build warning: bubblewrap
  cannot run inside flatnix's sandbox, so such an app does not start until
  you install the plain package or leave it to the other tool with
  `apps.<name>.enable = false`. The
  detection never takes a package out of the sandbox on its own
  ([security-tradeoffs.md §7.3](docs/security-tradeoffs/07-fhs-mode-and-steam.md#73-apps-already-sandboxed-by-another-bubblewrap-wrapper)).

#### Configuration

- Per-app overrides in `security.flatnix.apps.<name>`, keyed by package
  name or app ID: `permissions` (the `flatpak override` options),
  `replacePermissions`, `appId`, `environment`, `extraBinds`,
  `envPassthrough` and `enable`. Invalid permissions and unsafe binds are
  rejected at evaluation or build time. Unknown package-name keys get a
  "did you mean" warning.
- `permissions` accepts every context option of `flatpak override`,
  including `--share-if` and the other `-if` forms, `--usb-list` and the
  ignored `--no-desktop`. `--env-fd` and `--usb-list-file` are refused; use
  `--env` and `--usb-list=${builtins.readFile ./file}`.
- Options `defaultPolicy`, `desktopComponents`, `userLaunchers`, `exclude`,
  `useBuiltinExcludes`, `extraPackagesToWrap`, `hardening.readOnlyRoot`,
  `wayland.securityContext`, `systemdScope`, `documentPortal`, `a11yBus`,
  `hostClosureFallback`, and on NixOS `wrapServicePackages`,
  `wrapSystemdPackages`, `homeManager.enable` and `extraHostClosureRoots`.
- `warnBroadGrants`: one evaluation warning that lists apps keeping a
  Flathub `home` or `host` filesystem grant.
- `broadGrantsCheck` (off by default) and `apps.<name>.acknowledgedBroadGrants`:
  with `broadGrantsCheck = "error"`, every app that keeps a broad Flathub
  filesystem grant (`home`, `host`, `host-os`, `host-root`, the whole
  `xdg-config`, `xdg-data` or `~/.local`) that you have not acknowledged
  fails its build. The error names the package, the app ID, the grant,
  and the lines that narrow or acknowledge it. The check runs after the
  builder has found the app ID, so it covers the apps that
  `warnBroadGrants` cannot see, and an update that adds a broad grant
  stops the build. `"home:ro"` acknowledges only the read-only grant.
  An acknowledged grant also drops out of the `warnBroadGrants` warning.
  The report lists a failing package as `error` and keeps its apps with
  their `NOTE` and `CHECK` lines.
- `runtimeOverrides` (experimental, off by default): read `flatpak
  override`-style files from `/etc/flatnix/overrides` and
  `$XDG_DATA_HOME/flatnix/overrides` at launch. While it is on, the report
  starts with a `NOTE` that these files can grant past what the report
  shows, and a `CHECK` lists the wrapped apps whose read-write grants reach
  the user directory, spelled with `~/`, `xdg-data` or an absolute path
  under `/home`, `/var/home` or `/root`, and so could plant such a file
  (`report.json`:
  `runtimeOverrides`, manifest `overrideDirGrants`).
- `hostTheming` (on by default; per app `apps.<name>.hostTheming`):
  sandboxed apps follow the host's theme. This is more permissive than
  Flatpak; `false` gives Flatpak's behaviour.
  - The host's GTK themes, `~/.themes`, `~/.icons`, `~/.config/gtk-3.0`
    and `gtk-4.0` (`settings.ini`, `gtk.css`), `kdeglobals` and the
    `~/.config/<key>` directories of the selected Qt plugins are mounted
    read-only. Symlinks are followed only into the store and the theme
    directories. `XCURSOR_PATH` covers the mounted icon directories.
  - KDE colour schemes and the `share/<key>` theme directories of the
    selected Qt plugins are mounted like GTK themes.
  - Qt apps get the platform-theme and style plugins the host selects
    (`QT_QPA_PLATFORMTHEME`, `QT_STYLE_OVERRIDE`, a style key in the
    platform theme's configuration). They come from the store paths behind
    the host's Nix profiles, with their closures, for the app's Qt major
    version, and only when linked against the qtbase build in the app's
    closure. Absolute paths in the plugins' configuration are rewritten to
    resolve inside the sandbox (store files only, never those of a
    profile, the system or `/etc`).
  - No plugin is known by name: everything follows from the chosen
    plugins' metadata keys, and an app's own environment can only narrow
    the host's selection.
  - Entries outside the store are bound by file descriptor, opened without
    following links, so a swapped symlink mounts nothing.
- `wrapPackage` (read-only) for packages installed through other options,
  and `flatnix.lib.wrapPackage` and `flatnix.lib.mkFlatnix` for use
  without the modules. The library functions take `desktopComponents` and
  `userLauncher`; `reportWithSections` appends other reports.
- The report, `system.build.flatnixReport` and `home.flatnixReport`: what
  happened to each package, its app ID, how it was matched and where its
  permissions came from. Unknown apps on the strict profile are marked
  `CHECK`. The NixOS report includes each Home Manager user's report.
  `report.txt` starts with a summary line and a legend, then lists the
  packages in `Need a look`, `Sandboxed` and `Not sandboxed` sections,
  with one line per `CHECK` or `NOTE` and lines wrapped at 100 columns.
  Grant labels name the option they came from
  (`security.flatnix.apps.<name>...` or the `flatnix.lib.wrapPackage`
  argument).
- The report marks every writable home grant (`home`, `host`, `~/...`,
  `xdg-*` except `xdg-run`) that `apps.<name>.permissions` or `extraBinds`
  add with `CHECK: writable home grant added by ...`, and lists them in
  `userHomeGrants`. Unsandboxed programs that use the same paths share
  their data with the sandbox
  ([Sharing data with unsandboxed programs](docs/configuration.md#sharing-data-with-unsandboxed-programs)).
- The report marks every runtime-directory grant (`xdg-run/<x>`,
  `/run/user/<uid>/<x>`, `$XDG_RUNTIME_DIR` in `extraBinds`), read-only
  ones included, that `apps.<name>.permissions` or `extraBinds` add with
  `CHECK: runtime-directory grant added by ...`, and lists them in
  `runtimeDirGrants`. A host service's socket there, such as a
  compositor's IPC socket, can start programs outside the sandbox.
- Warnings for a missing xdg-desktop-portal, for excluded editors,
  launchers and admin tools, and for programs started by their raw store
  path (see Security).

#### CLI sandboxes

- Opt-in sandboxes for command-line tools and coding agents:
  `security.flatnix.cli.<name>`, for NixOS and Home Manager, independent of
  `enable` ([`docs/cli-sandbox.md`](docs/cli-sandbox.md)). It wraps a
  tool's programs so that they run with:
  - the project directory read-write;
  - a private home `~/.var/cli/<name>` as `$HOME`, where the tool keeps its
    configuration and login (nothing is configured per tool or per project
    format);
  - files that host programs run by themselves read-only when present
    (`protectHostExecuted`). The default list is a repository's
    `.git/config`, `.git/config.worktree`, `.git/hooks` and
    `.git/commondir`, and `.envrc` and `.direnv`, at the project root and
    in up to 32 directories directly below it (a directory of checkouts).
    It is the one built-in list, a documented exception to the rule that
    flatnix has no per-tool knowledge. The launcher says when the root
    holds more repositories than it covers, refuses to start when a link
    was planted at one of the paths, and reports at exit the paths that
    were missing at launch and appeared while the tool ran (a new `.envrc`,
    `git init`, a `commondir`);
  - the paths you list in `projectReadOnly` read-only;
  - no session bus, display, network, SSH agent or Nix daemon unless
    granted.
- The project directory is never a system directory, the home directory
  or one of its ancestors, or a directory every user can write (such as
  `/tmp`), and it is bound from the directory the launcher checked.
  `projectRootMarkers` makes the project the nearest directory with one of
  the names you list.
- `flatnix-shell [-s NAME] [DIR] [-- CMD]` runs a shell or command in the
  same sandbox.
- Grants: `network`, `portals`, `allowSshAgent`, `allowNixDaemon`,
  `allowUserNamespaces` (with flatnix-only `userns` seccomp variants),
  `binds`, `envPassthrough`, `inheritPath`, `homePerProject`.
- Landlock IPC scoping follows `cli.<name>.landlock`, or
  `security.flatnix.landlock` when it is `null` (the default): host
  abstract sockets and signals are out of reach, also with `network`.
  `"require"` for a networked agent leaves GUI apps alone, and `"off"`
  for one tool that needs a host abstract socket leaves Landlock on for
  everything else. Host theming is off: the launcher ignores
  `hostTheming` for CLI profiles.
- `allowNixDaemon` binds the host's Nix configuration file by file at its
  resolved target. On NixOS the files in `/etc/nix/` link into
  `/etc/static`, and without this `nix` inside the sandbox runs without
  `nix.conf`. Files only some users can read, such as a `netrc`, stay out.
- `allowNixDaemon` makes the tool an untrusted client of the Nix daemon,
  also when you are in `trusted-users`. Each launch starts
  `nix daemon --force-untrusted` from the entry's Nix package in a
  bubblewrap sandbox of its own, without your user Nix configuration, and
  binds its socket at `/nix/var/nix/daemon-socket/socket`. The launcher
  kills it when the sandbox exits. The wrapper build checks that the Nix
  package supports this (experimental feature `daemon-trust-override`);
  without it the sandbox gets the host's socket and the build log says
  so. A check that hangs, crashes or cannot run the Nix package on the
  build machine fails the build. A proxy that does not start or does not
  answer "not trusted" stops the launch. Restricted settings,
  unsigned imports and other trusted-only operations then fail inside the
  sandbox; `cli.<name>.nixDaemonTrust = "inherit"` restores the direct
  socket with your own trust
  ([security-tradeoffs.md 8.2](docs/security-tradeoffs/08-cli-sandboxes.md#82-allownixdaemon)).
- When a CLI sandbox uses the host's daemon socket directly, the launcher
  asks the daemon at each launch whether you are trusted and warns if you
  are. Home Manager no longer prints an unconditional trusted-user
  warning. The NixOS module reads `extra-trusted-users` and the
  `trusted-users`, `extra-trusted-users` and `sandbox` (also
  `build-use-sandbox`, `build-use-chroot`) lines of `nix.extraOptions`,
  and names the `include` lines it cannot read.
- `/etc/hostname` is synthesised: the host name, as `uname -n` shows it.
- The CLI sandboxes and their grants are a section of
  `system.build.flatnixReport` and `home.flatnixReport`.
- `binds` entries take `readOnly`: paths inside a read-write bind (a
  tool's hooks, plugins, settings) are kept read-only like
  `projectReadOnly`, and missing ones are masked.

#### Spawn portal

- `org.freedesktop.portal.Flatpak` Spawn for flatnix apps, on by default:
  sub-sandboxes (`flatpak-spawn --sandbox`, Spawn with `SANDBOX`).
  Upstream flatpak-portal stays the D-Bus front end. Its `FLATPAK` program
  is the new `flatnix-spawn`, which builds sub-sandboxes for flatnix apps
  that are strictly narrower than the caller
  ([`docs/spawn.md`](docs/spawn.md)). By default flatnix runs its own
  portal (`flatnix-flatpak-portal.service`) for flatnix apps and leaves
  Flatpak alone.
- Every launch writes an instance record
  (`$XDG_RUNTIME_DIR/.flatnix/instances/<id>.json`) and
  `FLATNIX_INSTANCE_ID` into `run-environ`.
- Opt-in `spawn.interceptFlatpakPortal`: the system Flatpak's
  `flatpak-portal.service` starts `flatnix-spawn`, which passes real
  Flatpak apps' Spawn calls to the real `flatpak` unchanged.
- Both portals need the same bus name. With `services.flatpak.enable` and
  no choice made, flatnix gives way
  ([spawn.md §2.4](docs/spawn.md)):
  - There is no error. flatnix's own Spawn service is not installed,
    Flatpak is untouched, and Spawn for flatnix apps is off.
  - A warning says what that affects (flatnix apps that use Spawn) and
    names `spawn.interceptFlatpakPortal = true` and `spawn.enable = false`
    (which silences it).
  - Standalone Home Manager does the same when activation finds a host
    Flatpak's portal: it prints the warning, succeeds, removes flatnix's
    D-Bus service file and stops flatnix's portal if it is running.
    `spawn.available` and the report still say on there: apps are built
    in zypak mode, stay wrapped, and fail to start their sandboxed child
    processes.
  - An explicit `spawn.enable = true` there is an error.
- `interceptFlatpakPortal` without `services.flatpak.enable` (standalone
  Home Manager: without `spawn.realFlatpak`), and `spawn.realFlatpak`
  where it is not used, are ignored with a warning instead of an error.
- Read-only `spawn.available` and `spawn.status` give the effective state.
  The report starts with `Spawn: <status>` and marks apps that ask for
  Spawn while it is off.
- On NixOS, a system or user package that brings its own
  `org.freedesktop.portal.Flatpak` service without
  `services.flatpak.enable` fails the build (`system.checks`).
- Options
  `spawn.{enable,interceptFlatpakPortal,defaultAccess,maxInstances,realFlatpak,flatpakPortalPackage}`,
  read-only `spawn.{available,status}`, and `apps.<name>.spawn`; profile
  `options.spawn` (default `none`; apps in zypak mode get at least
  `sandbox`). Nothing derives Spawn access from the app: relaunches need
  `apps.<name>.spawn = "all"`.
- Spawn needs flatpak-portal 1.18.6 or later (1.19.x: 1.19.4 or later),
  which has the fix for CVE-2026-133845: older portals let a caller hand
  the portal's own file descriptors to the spawned process.
- Tests: Spawn unit and CLI tests (check `spawn-units`), `vm-spawn`
  (flatnix's own portal), `vm-spawn-intercept` (the opt-in),
  `eval-spawn-modes`, `spawn-report` and `eval-spawn-portal-version`.

#### Chromium and Electron: zypak

- `security.flatnix.chromiumSandbox.{browsers,electron}` and
  `apps.<name>.chromiumSandbox`: `zypak`, `disabled` or `unsandboxed-app`
  ([spawn.md §6](docs/spawn.md)).
  - `zypak` is the default for both when Spawn is available
    (`spawn.available`; not with `services.flatpak.enable` unless
    `interceptFlatpakPortal` is set). Chromium-family browsers and
    Electron apps keep Chromium's own sandbox: its sandboxed zygote and
    every renderer run in Spawn sub-sandboxes, with Chromium's seccomp-bpf
    filter on top of flatnix's (chrome://sandbox: "adequately
    sandboxed").
  - `disabled` wraps the app with Chromium's own sandbox switched off
    (`ELECTRON_DISABLE_SANDBOX=1` or `--no-sandbox`), so renderers are
    isolated only by the flatnix sandbox.
  - `unsandboxed-app` leaves the app unwrapped (reason
    `chromium-own-sandbox`).
  - Without Spawn, browsers are not wrapped and Electron apps run with
    `ELECTRON_DISABLE_SANDBOX=1`. The report and the Spawn-off warning say
    so.
  - The standalone Home Manager activation warning about a host Flatpak's
    portal suggests `chromiumSandbox.browsers = "disabled"` and
    `.electron = "disabled"` first, which keep the apps wrapped. It names
    `unsandboxed-app` only as the alternative that unwraps browsers on a
    signal the package controls, and says that `spawn.enable = false`
    makes browsers left automatic `unsandboxed-app` on the next build
    ([security-tradeoffs.md §3.4](docs/security-tradeoffs/03-portals-and-process-creation.md#34-chromium-and-electron-chromiumsandbox)).
- The CLI sandboxes (`security.flatnix.cli`) detect Electron and Chromium
  runtimes by the same engine signatures instead of store names.
- `packages.<system>.zypak`: zypak with two patches (glibc 2.33 symbols,
  every sandbox-helper path) and flatnix's entry into it
  (`flatnix-zypak-launch`, an exec hook for nixpkgs' wrapper scripts).
- Profile field `command.wrapper`. Spawn accepts read-only exposes of store
  paths in the caller's closure.
- Report: `CHECK` for browsers left unwrapped, `NOTE` for zypak apps and
  for Gecko apps (their seccomp-bpf sandbox and broker stay active).
- Chromium, Electron and Gecko are recognised by names their engine code
  reads (`CHROME_DEVEL_SANDBOX` and `SBX_CHROME_API_PRV`,
  `ELECTRON_DISABLE_SANDBOX`, `XRE_GetBootstrap`) in the programs an app
  runs, never by package, program, helper or app names. The setuid
  helper's file name is found the same way. Qt WebEngine apps are not
  Chromium apps (manifest field `engine`; layer reason `program` replaces
  `closure` and `helper`).
- Sub-sandboxes of FHS-mode apps get the caller's FHS root and ld.so
  cache, so zypak works for Electron apps packaged from an AppImage
  (`appimageTools.wrapType2`). Without them, the zygote's exec fails with
  "No such file or directory" (missing ELF interpreter).
- Tests: `vm-zypak`, `vm-zypak-off`, `eval-chromium-sandbox`, new
  `lib-tests` cases. `vm-electron` sets `chromiumSandbox = "disabled"`.

#### Steam

- Spawn relaunches (Spawn without `SANDBOX`, `flatpak-spawn` without
  `--sandbox`) for apps with `spawn = "all"`: the caller's own profile
  launched again, with pressure-vessel's `usr-fd` (a runtime tree at
  `/usr`, the caller's root at `/run/parent`), `app-fd`/`EMPTY_APP` and
  `SHARE_PIDS`. Every file descriptor is checked against what the caller
  can see.
- Steam (`programs.steam.enable`) is sandboxed by default. It is no longer
  in the built-in excludes and runs in FHS mode as
  `com.valvesoftware.Steam` with Flathub's permissions (all devices for
  controllers, multiarch, devel, bluetooth, per-app `/dev/shm`,
  `persistent=.`) and the 32-bit GPU closure. Steam's data is in
  `~/.var/app/com.valvesoftware.Steam`, shared with a Flathub Steam.
  `steam-run` stays excluded (sandboxed on request).
- flatnix has no built-in per-app value for Steam. Set:
  - `apps.steam.spawn = "all"`, so that the Steam Linux Runtime
    (pressure-vessel) can start its containers and Steam's start-up check
    passes. This needs Spawn to be available (`spawn.available`; next to
    `services.flatpak.enable`, set `spawn.interceptFlatpakPortal = true`).
    Without Spawn, Steam stays sandboxed, but pressure-vessel cannot start
    games on the Steam Linux Runtime (every Proton game) and Steam's
    start-up check fails. The report marks Steam.
  - `apps.steam.x11 = "flatpak"`, so that the X11 policy keeps the X11
    socket the Steam client needs (Flathub also grants `wayland`).
- An evaluation warning (NixOS and Home Manager) names every sandboxed
  multi-arch FHS environment, such as Steam, whose Spawn access is `none`
  only because nothing set another. Without `apps.<name>.spawn`, Steam's
  first start stopped at a dialog saying that it needs a working D-Bus
  session bus and flatpak-portal service, and nothing pointed at
  `apps.steam.spawn`. Setting `apps.<name>.spawn` to any value, `"none"`
  included, silences it. The default access stays `none`. Test:
  `eval-warnings`.
- A relaunch with a caller-supplied `/usr` of an FHS app gives every glibc
  of the FHS root (`fhs.glibcEtc`) the same read-only `<glibc>/etc` links
  to `/etc/ld.so.cache` and `/etc/ld.so.conf` as FHS mode. A Nix glibc
  that pressure-vessel takes over from `/run/parent` therefore reads the
  runtime's cache, and Steam's `steamrt64` client can load `libXtst.so.6`
  from the runtime. Test: `vm-fhs-libs`.
- A relaunch with a custom `/usr` whose `etc/ld.so.cache` leads into the
  runtime directory (pressure-vessel in Flatpak mode:
  `$XDG_RUNTIME_DIR/pressure-vessel/ldso`) gets a private copy of that
  directory, so that each container keeps its own regenerated cache.
  - With one shared cache file for Steam's client container and every game
    container, as under Flatpak, only the first game of a Steam session
    starts (`libffi.so.7: cannot open shared object file`).
  - The copy is taken again, at most 3 times, when another pressure-vessel
    resets the directory during the copy.
  - It needs bubblewrap 0.12 or later, because the bind's destination is
    in a directory the caller can write and older bubblewrap follows links
    there. With an older or setuid `bwrap`, the launcher warns and the
    directory stays shared.
  - This differs from Flatpak
    ([spawn.md §5.12](docs/spawn.md) A). Test: `vm-fhs-libs`.
- A relaunch takes the caller's `DISPLAY` (with the X11 grant) and
  `WAYLAND_DISPLAY` (with the Wayland grant, a plain name in the runtime
  directory) instead of the session's, unless the caller also unsets them.
  A game started by pressure-vessel under `gamescope -- %command%`
  therefore opens in gamescope.
  - Nothing else becomes reachable: `XAUTHORITY` stays flatnix's, and the
    Landlock scope is decided from the session's display.
  - `DISPLAY` differs from Flatpak. `WAYLAND_DISPLAY` follows Flatpak,
    except that paths and hidden names are refused
    ([spawn.md §5.12](docs/spawn.md) B).
  - Otherwise a relaunch keeps the session's `WAYLAND_DISPLAY`, so it has
    both the Wayland socket and the variable that names it.
- Test: `vm-steam-fhs` (offline: Steam's bootstrap and runtime setup start
  inside the sandbox; pressure-vessel-shaped relaunches, including the
  caller's display).

#### Background portal, autostart and DynamicLauncher

- A `flatpak` shim (`security.flatnix.flatpakShim.enable`,
  [architecture.md §6.15](docs/architecture.md)) first in `PATH`. The
  `flatpak run` command lines that xdg-desktop-portal writes for the
  Background portal (autostart at login) and the DynamicLauncher portal
  (launchers installed by apps) start flatnix apps in their sandbox. Every
  other `flatpak` call reaches the real `flatpak` with its arguments
  unchanged.
- Profiles come only from store-backed app indexes: `/etc/flatnix/apps.json`
  on NixOS, with per-user sections for `users.users.<name>.packages` and
  Home Manager, and a store index in standalone Home Manager. An index or
  profile outside `/nix/store` is refused, as is an app ID that two
  packages provide.
- The Exec line's arguments are only the sandboxed command's arguments, and
  `--command` must be in the app's closure. Options flatnix cannot honour
  (`--sandbox`, `--filesystem=` and others) and `--file-forwarding` exit
  with status 125 instead of being ignored.
- As defence in depth, a portal-written line runs only for the app its
  entry names.
  - The shim refuses `--file-forwarding`, which no portal writes.
  - When the shim was started from a desktop entry it can identify
    (GLib's launch, a systemd-xdg-autostart-generator unit, also through
    the terminal of a `Terminal=true` entry), the invocation must be
    `flatpak run` of the entry's `X-Flatpak` or `X-XDP-Autostart` app: no
    other flatnix or Flatpak app, and no other subcommand.
  - Without such an entry (launchers and autostart programs that set no
    signal), a line of the portals' form (`flatpak run --command=...`)
    runs only if it is exactly the line of an autostart entry or launcher
    that the portals wrote for the requested app.
  - Desktop entries are read exactly as GLib reads them (ASCII whitespace,
    group headers, `g_shell_parse_argv`). An entry with a key that only
    looks like `X-Flatpak` or `X-XDP-Autostart` is refused.
- An app ID that is also an installed Flatpak is run by the real
  `flatpak`. Pass-through keeps the caller's SIGPIPE disposition and gives
  the real `flatpak` `flatpak` as `argv[0]`.
- The shim is on by default without a system Flatpak.
  - With `services.flatpak.enable` it is opt-in:
    `flatpakShim.enable = true` puts it in front of the system's
    `flatpak`. Without it, a warning says that the lines reach the real
    Flatpak without the shim's checks.
  - On NixOS its profile comes before every other one in `PATH`, also in
    the systemd user manager's.
  - Standalone Home Manager installs it, but lets a host `flatpak` take
    every call unless `flatpakShim.enable = true`. Activation warns about
    this, and also when the systemd user manager's `PATH` does not find
    the shim first.
- Without a real `flatpak`, the shim answers `flatpak ps` and
  `flatpak kill` for flatnix instances itself. `kill` checks that the
  process is that instance's sandbox.
- DynamicLauncher is opt-in per app, as defence in depth:
  `apps.<name>.dynamicLauncher = true` (profile `options.dynamicLauncher`).
  - The session-bus proxy replaces Flatpak's
    `--call=org.freedesktop.portal.*=*` with an allowlist of the portal
    interfaces without `org.freedesktop.portal.DynamicLauncher`, plus the
    standard `Properties`, `Introspectable` and `Peer` interfaces so that
    version discovery keeps working. It keeps `*` for the other portal
    services (documents, input methods, search, and the Flatpak portal for
    apps with Spawn access). Calls to the DynamicLauncher interface get
    `AccessDenied`.
  - Without the option, a session-bus `talk` or `own` grant that covers a
    name of the portal's connection (`org.freedesktop.portal.Desktop`,
    `org.freedesktop.background.Monitor`, or a wildcard over them) is
    lowered to `see` with a warning, and an app ID that covers one does
    not start.
  - The report marks apps that opt in with a `CHECK`
    ([architecture.md §6.7](docs/architecture.md#67-d-bus-proxy)).
  - While the `flatpak` shim does not serve flatnix apps, the build warns
    and names every app with `dynamicLauncher = true`: its launchers do
    not start, or start an installed Flatpak of the same ID with that
    Flatpak's permissions. The warning also appears after an explicit
    `flatpakShim.enable = false`, and for Home Manager inside NixOS when
    the NixOS shim is off. Standalone Home Manager in yield mode names the
    apps in its activation warning. The report's `CHECK` line says that
    the shim is off, and `report.json` has `flatpakShim: { active }`
    ([security-tradeoffs.md §3.1](docs/security-tradeoffs/03-portals-and-process-creation.md#31-dynamiclauncher-is-opt-in)).
- Tests: `cargo test` (argv parsing, lines naming another app,
  store-backed lookup, pass-through), `eval-flatpak-shim`,
  `flatpak-shim-index`, `vm-background` and `vm-background-flatpak`.
  The VM tests cover RequestBackground, systemd-xdg-autostart-generator,
  the background monitor and its kill, `flatpak ps` and `kill`,
  DynamicLauncher Install and Launch for an app that opts in,
  `AccessDenied` for one that does not while its other portal calls work,
  planted autostart entries, and lines naming another app or carrying
  `--file-forwarding` through both portals.

#### Updates and the Flathub database

- The report starts with the Flathub database's generation date and its
  age against the date of the nixpkgs you build with.
  `databaseMaxAgeDays` (default 90, `null` turns it off) warns at
  evaluation time when the database is older than that. In an impure
  evaluation the current time counts too.
- Permission changes between generations. Every generation records its
  sandboxes in `/etc/flatnix/permissions.json` (Home Manager:
  `<generation>/flatnix-permissions.json`, also
  `system.build.flatnixPermissions`). Activation, including
  `nixos-rebuild dry-activate`, lists the apps whose sandbox widened,
  narrowed, appeared or disappeared (`permissionChanges.onActivation`, on
  by default). The new `flatnix-permissions-diff OLD [NEW]` compares any
  two generations or a build result (`--json`, `--exit-code`).
- The optional `permissionChanges.baseline`, a reviewed manifest, warns at
  evaluation time when an app's Flathub permissions changed, or fails with
  `baselineCheck = "error"`. It needs no network and no
  import-from-derivation.
- End-of-life apps: the report shows Flathub's EOL message and renames
  (eol-rebase). A package that still ships the old ID keeps it, since
  Flathub also uses eol-rebase for apps superseded by another program. A
  package that ships the new ID and declares the old one is a rename: its
  data in `~/.var/app/<old ID>` moves to the new ID at its first launch,
  with a symlink left behind, as Flatpak does.
  Data of an installed Flatpak with the old ID is left alone.
- The database refresh verifies Flathub's signature: `db/scrape.py` checks
  `summary.idx` against `summary.idx.sig` with `gpgv` and Flathub's key,
  pinned in `db/flathub.gpg`, and writes nothing unless a good signature by
  that key matches. A summary signed before the checked-in database's is
  refused. The subsummaries, which carry every app's permissions, are
  checked against their sha256 in the signed `summary.idx`. The pinned
  copy of the key expires on 2027-06-14; from then on the refresh fails
  until the pin is updated, and a new primary key or signing subkey fails
  it at once. The weekly workflow's `pinned-key` job fails from 60 days
  before the expiry (`db/README.md`, "The signing key").
- `db/update.sh --validate` cross-checks every app that was added, or whose
  entry changed in any field or commit, with `flatpak remote-info`, on top
  of the fixed and random sample, in a throwaway Flatpak installation that adds
  Flathub with the pinned key. More than `--validate-max` (default 2000)
  changed app refs fail the refresh. The refresh pull request and the
  validation take their list of changes from the same `db/changes.py`.
- `db/README.md` states what is verified about the downloaded Flathub
  data. The AppStream objects behind the desktop-ID index are not
  checksummed yet.
- `just check-aliases` (`db/check_aliases.py`) checks the alias table
  `lib/data/aliases.json` against Flathub (targets that are gone, end of
  life or renamed) and the locked nixpkgs (pnames, desktop files and
  programs that no longer exist, and unrelated packages behind a key). The
  weekly database update pull request includes its report. Its first run
  fixed 33 entries. Thunderbird now gets `org.mozilla.thunderbird`, the
  release app, instead of following the old ID's rename to
  `org.mozilla.thunderbird_esr`. Nheko gets `im.nheko.Nheko`, and `zoom`,
  a Z-machine interpreter, no longer gets the Zoom client's ID through
  `bin/zoom`. The `ark` pname alias is gone: it gave `ark`, posit-dev's
  Jupyter kernel, KDE Ark's ID, and `kdePackages.ark` gets `org.kde.ark`
  from its own AppStream file.
- App IDs found by the app matrix: a package that ships its Flathub ID
  gets it when its `meta.homepage` is the app's homepage, or when a
  program name differs from the app's only in word separators
  (ProtonUp-Qt, OrcaSlicer). Before, these got `org.flatnix.<pname>` and
  the strict profile. Alias keys can name a release line of the version:
  `thunderbird-esr` (pname `thunderbird`) gets
  `org.mozilla.thunderbird_esr`, not `org.mozilla.thunderbird`. The
  Epic Games Launcher has an alias. See
  [trade-off 4.11](docs/security-tradeoffs/04-identity-permissions-and-data.md#411-a-flathub-id-the-package-ships-what-corroborates-it).
- See [`docs/updates.md`](docs/updates.md).

#### Tooling

- `flatnix-mkprofile` and `flatnix-migrate` take `--help` and `--version`
  and exit with status 125 on a usage error. `flatnix-shell` prints its
  usage on `--help` to standard output and has bash and zsh completions.
- `flatnix-migrate`, installed with the modules, copies chosen host data of
  an app (`~/.config/<x>`, `~/.local/share/<x>` and others) into its
  `~/.var/app/<appId>` directory, mapped by XDG base directory. It finds
  the app by app ID, package or program name in the new store-backed app
  index `/etc/flatnix/apps.json` (standalone Home Manager has its own). It
  copies (never moves or binds), shows the plan and asks, keeps existing
  files without `--force`, and copies symbolic links as links without
  following any, on the source side too
  ([Moving existing app data](docs/configuration.md#moving-existing-app-data)).
- `flatnix-run --print-bwrap-args[=json] [--with-proxy]`,
  `--check-profile`, `FLATNIX_DEBUG=1` and `FLATNIX_LOG_DBUS`.
- `flatnix-run --show-permissions <appId>` and
  `--file-access <path> <appId>` (or `--profile <profile.json>`) print the
  effective permissions after the Flathub entry, the Nix options, runtime
  overrides and Flatpak override files, in the output format of
  `flatpak info --show-permissions` and `--file-access`. On NixOS,
  `share/flatnix` is linked into the system and per-user profiles so that
  the app ID is found.
- The launcher's tools exit with a status instead of aborting with a core
  dump when stdout is a closed pipe (141) or full (1), all have
  `--help` and `--version`, and `flatnix-run` names the app in its
  messages (`flatnix-run[<appId>]: `) and says when a file named on the
  command line is not visible in the sandbox, with the permission that
  would grant it.
- The `flatnix` command, installed by the modules: `flatnix list`,
  `flatnix info <appId> [--show-permissions] [--file-access <path>]`,
  `flatnix report` and `flatnix check`. The report is linked to `/etc/flatnix/report.txt` and
  `report.json` (standalone Home Manager: `~/.local/share/flatnix`). The
  `flatpak` shim answers `flatpak info` for flatnix apps, and `flatpak list`
  when there is no real flatpak.
- Unmatched string entries of `exclude` give a warning with did-you-mean
  hints, as unmatched `apps.<name>` keys do.
- A static sandbox probe and a differential comparison against real
  Flatpak (`tests/probe/`).
- A check that the D-Bus proxy rules of every Flathub app are Flatpak's,
  apart from the documented differences, by argv and against the real
  xdg-dbus-proxy (`proxy-parity`, `tests/proxy_parity.py`), and a VM test
  of bus names an app asks for from its sandbox (`vm-dbus-names`).
  [Troubleshooting](docs/troubleshooting.md#an-app-fails-when-it-asks-for-a-bus-name)
  explains the error an app gets for a name outside its grants, as under
  Flatpak, and how to grant a tray item's name narrowly.
- VM tests for the sandbox invariants, D-Bus activation with dbus-broker
  and dbus-daemon, the strict profile, Wayland security contexts, process
  and signal handling, GPU devices and the host's driver closure, sound
  (PipeWire and its pulse server), X11 under Xwayland, the accessibility
  bus, apps installed through Home Manager, and Electron and Chromium
  apps.
- A flake template, `nix flake init -t github:WitteShadovv/flatnix`: a
  NixOS system with flatnix, xdg-desktop-portal and one sample app that
  builds as a VM (`template-default` checks it).
- Compatibility checks: `programs.firefox` and `programs.thunderbird` (and
  Home Manager's `programs.firefox`) get their packages wrapped
  (`eval-programs-modules`, `eval-home-manager-firefox`); Firefox applies
  `programs.firefox` policies with an `extraBinds` entry of `/etc/firefox`
  at `/app/etc/firefox` (`vm-compat`); `flatnix.lib.wrapPackage` wrappers run sandboxed without
  the module (`vm-compat-lib-*`), and a disabled module warns about what
  it leaves out.
- The app matrix's harness ([`docs/app-matrix.md`](docs/app-matrix.md)):
  a NixOS VM image with no app installed, a driver script that starts
  wrapped apps one by one and checks the window, liveness, a non-blank
  screenshot and the sandbox from `/proc`, with a control run without
  flatnix and a retry in a fresh boot, and its self-test
  (`vm-app-matrix`, nine fixture apps, one per verdict). The build gate,
  shard packing, the proxy log parser and the comparison with a previous
  run have unit tests on recorded inputs (`just unit-apps`).
- Supported on `x86_64-linux` and `aarch64-linux`. The VM tests run on
  x86_64 only.
- cargo-fuzz targets for the launcher's parsers (key files, metadata and
  finish-args, filesystem tokens, profiles, the argv of the shim and of
  Spawn, D-Bus messages and addresses), with round-trip properties and
  libglib as a differential oracle for key files (`launcher/fuzz/`,
  `just fuzz`). The seccomp generator runs under ASan and UBSan
  (`just seccomp-sanitizers`). A weekly workflow runs both. Each bug they
  found is fixed and has a regression test
  ([`launcher/fuzz/README.md`](launcher/fuzz/README.md)):
  - key-file escaping, list splitting and name checks follow GLib (a name
    with a newline could add lines to `/.flatpak-info`);
  - environment and policy names that `/.flatpak-info` cannot hold are
    refused;
  - metadata permission entries with control characters are dropped (one
    could read back from `/.flatpak-info` as another permission);
  - a hidden path ending in `-reset` is written correctly;
  - the override file check refuses the locale tags and the final `\r`
    that GLib refuses;
  - the D-Bus reader bounds its recursion and refuses empty structs.

### Changed

- Relicensed to GPL-3.0-or-later (previously LGPL-2.1-or-later). The code
  derived from Flatpak (LGPL-2.1-or-later) is distributed under
  GPL-3.0-or-later, as section 3 of the LGPL-2.1 permits, and keeps
  Flatpak's copyright notices. The verbatim
  `seccomp/src/flatpak-syscalls-private.h` stays LGPL-2.1-or-later.
- REUSE-compliant: the licence texts are in `LICENSES/`, `REUSE.toml`
  gives the copyright and licence of files without a header (the Flathub
  data: `LicenseRef-Flathub-data`; the zypak patches: BSD-3-Clause), and
  `just hygiene` runs `reuse lint`.
- Several warnings, error messages and option descriptions name the
  documentation section they point to by its title instead of its number.
  `just hygiene` checks that every citation of the documentation in the
  code resolves, by number or by title.
- Docs: Zoom (`zoom-us`) is documented as an app that needs X11 under the
  default X11 policy. Its launcher picks Qt's `xcb` platform in its own
  code, so without X11 it exits before a window. The fix is
  `apps.zoom.x11 = "flatpak"`; the broader `fhs.x11 = "declared"` covers
  every FHS-mode app ([Apps that need X11](docs/apps.md#apps-that-need-x11)).
  `tests/apps/expected.json` records the reason.
- The build report has a `NOTE` line for apps with `apps.<name>.ephemeral`
  or `apps.<name>.limits`, and `flatnix-run --show-permissions` ends with
  `# Ephemeral:` and `# Resource limits:` comments for them (the output
  stays a keyfile).
- The `vm-electron` subtest "a stale SingletonLock does not block the next
  start" fails again when the restarted app's window never appears in
  sway, now that the wait for the killed instance's window makes it
  stable.
- The scheduled weekly app-matrix run compares with
  `tests/apps/expected.json` too (a worse verdict turns it red). The
  Epic Games Launcher and Thunderbird ESR are expected to WARN now, as the
  weekly run of 2026-12-20 showed; ONLYOFFICE and Zoom keep their FAIL
  with a note on how they fail now.
- Flathub permission database refreshed. The refresh added read-only colour-profile directories and system bus talk access to `org.freedesktop.ColorManager` to RapidRAW (`io.github.CyberTimon.RapidRAW`); `lib/data/nix-overrides.json` withholds them from the nixpkgs `rapidraw` build, and `apps.<name>.permissions` can add them back (lib/README.md; db/README.md, "Refresh"). Unit tests check that every revocation in `nix-overrides.json` still revokes a database grant.
- The user documentation: `docs/README.md` is a map in reading order (start here, configure, troubleshoot, security, internals); `docs/troubleshooting.md` describes the report as it is printed now (the top lines, the summary line, the `Need a look` group, wrapped lines, the appended sections) with an example, and lists the report lines it was missing (another tool's bubblewrap, `flatnixSkip`, wrappers made elsewhere, io_uring, end-of-life notices); `docs/configuration.md` starts with common tasks; `docs/apps.md` covers apps already sandboxed by another tool; `docs/faq.md` covers the NixOS template; `docs/app-matrix-results.md` marks the failures fixed since its run (Zoom, PPSSPP, ONLYOFFICE, the app-ID mapping gaps).
- The synthesized app ID of a package whose pname is exactly `run` is now `org.flatnix._run` (as `cli` already was), so that no installed app can own the bus names of `org.flatnix.run.*`.
- README: real report and `--show-permissions` output instead of the file chooser screenshot, a short statement of the problem flatnix solves, and the quick start earlier. `just media` no longer takes a screenshot.
- docs/performance.md and the FAQ give rounded figures instead of single-run measurements and no details of the machine they ran on; `just bench` writes no host details into bench.md.
- The NixOS template (`templates/default/`) is licensed MIT-0 instead of GPL-3.0-or-later, so configurations made from it carry no licence obligation.
- A test that cannot run in the current environment now says so: it prints
  `SKIPPED <test>: <reason>` even in a plain `cargo test`, instead of passing
  silently, and `just hygiene` flags a test that returns early without
  that line (`scripts/check-test-skips.py`). The dry-run launch tests that need
  `FLATNIX_TEST_SECCOMP_FILTERS` fail instead of skipping under CI (`CI`
  set), with `FLATNIX_TEST_REQUIRE_SECCOMP_FILTERS` set, and in the flake's
  launcher build.
- The launcher's and the builder's size formatters (`memoryMax` as 2G,
  1536M) are tested against one shared list of cases
  (`tests/fixtures/size-format.json`).
- The weekly fuzz run deletes its older corpus cache entries and keeps the
  newest of each target and of the merged corpus.

### Fixed

- Host theming in an ephemeral run no longer resolves the real
  `~/.var/app/<appId>/config` on the host: the toolkit configuration is
  mounted over the run's own, fresh `config` directory. Before, a real
  `config` that was a link sent the read-only mounts to wherever it
  pointed.
- `flatnix doctor` reads whether Spawn gave way to a system Flatpak from a
  structured field of the report (`spawn.yielded`, the new read-only
  option `security.flatnix.spawn.yielded`) instead of matching the text of
  the `Spawn:` line.
- In FHS mode the build-time detections (X11 client and forced X11
  backend, Wayland window code, FileChooser portal client, 32-bit
  programs) search the program each launcher's runScript runs inside the
  FHS root instead of the package's bubblewrap script, which never runs in
  the sandbox. A `buildFHSEnv` package with `runScript = "/bin/<name>"`
  whose program's wrapper sets `QT_QPA_PLATFORM=xcb` (ONLYOFFICE) now
  keeps the X11 it declares under `x11 = "wayland-preferred"` and opens
  its window on a Wayland session; before, the search saw only the
  bubblewrap script, found nothing, and the app lost X11
  (wayland-only.md 2.6).
- In FHS mode the Wayland window search also resolves a program's
  libraries in the FHS root's library directories, as the root's
  `ld.so.cache` does. A `DT_NEEDED` library it cannot find there makes the
  search incomplete, so an FHS program that imports `XOpenDisplay` keeps
  X11 only when no library it loads from the root carries Wayland window
  code.
- FHS mode: a `buildFHSEnv` launcher wrapped again with `wrapProgram`
  (makeWrapper or makeBinaryWrapper, as `appimageTools` packages that set
  or unset variables do, ProtonUp-Qt among them) no longer fails with
  status 127. The wrapper execs `bin/.<name>-wrapped`, a link to the
  package's bubblewrap script, which is not in the sandbox. The profile's
  new `fhs.launcherInits` maps each bubblewrap script to the init script
  its launcher runs instead, and the launcher puts a link to that init at
  the script's path. The link target is already in the closure; nothing
  else is exposed.
- A non-ASCII character in a `/proc/net/tcp6` address no longer makes the
  launcher's X11 TCP check panic.
- `flatnix-permissions-diff` reports a `cli` setting whose old and new
  values mean the same (an absent switch and its default) as neither
  widened nor narrowed.
- An AppStream metainfo or MIME file whose XML declaration names an
  encoding Python's XML parser cannot read no longer fails the wrapper's
  build: the metainfo gives no IDs and the MIME file is refused.
- `host-reset/` (or `host-reset/.`) as a filesystem in app metadata, an
  override or finish-args is refused like `host-reset` instead of
  granting `host` read-write; Flatpak grants nothing for it. The wrapper's
  build no longer fails on it.
- The README and configuration docs now show `flatnix info <appId> --show-permissions`, which is on `PATH`, instead of the launcher `flatnix-run`, which is not, and say how to reach `flatnix-run` for `--ephemeral`.
- The launcher's store expose tests no longer fail on a machine whose first
  `/nix/store` entry is a symlink: they pick a store path that is a
  directory or a regular file.
- The `vm-electron` subtest "a stale SingletonLock does not block the next start" no longer fails now and then: it starts the app again only once sway has dropped the killed instance's window, and it checks the restart by what the app itself reports (the lock, a new lock link, its window shown) instead of requiring sway to map the new X11 window.
- The VM test scripts wait on conditions instead of fixed sleeps where one exists (the sway window polls use the new `wait_for` helper; the instance garbage-collection check waits until the instance's `.ref` is older than the 3 s grace instead of sleeping 3 s), and `just hygiene` flags a new fixed sleep in a VM test unless it carries a `# sleep-ok: <reason>` comment (`scripts/check-vm-sleeps.py`, tests/vm/README.md "Waits, not sleeps").
- vm-wayland no longer hangs until the test's global timeout when a launch
  does not return: every launch and Wayland client in the test runs with a
  time limit of 2 minutes (`alice_launch` in `tests/vm/helpers.py`, built on
  the new `tests/vm/bounded.py`), and a launch that exceeds it fails the
  test with the state and kernel stack of each of its processes before
  they are killed. Each try of the sway IPC waits has a time limit too.

### Security

Hardening against hostile packages:

- App IDs that only the package chose are never taken in the
  `org.freedesktop`, `org.a11y`, `org.mpris`, `org.gtk` or `org.flatnix`
  namespaces or above a Flathub ID; such apps fall back to
  `org.flatnix.<pname>`. `flatnix-run` refuses such a profile. It also
  refuses the launch while another program owns a bus name below an
  unverified ID, or while the session bus would start a host program for
  one (an activatable name whose service file is not the app's own). The
  report lists app IDs shared by several packages (`sharedAppIds`,
  `CHECK`).
- App IDs that only the package chose also stay clear of the desktop
  shells' and compositors' bus names: an ID whose subtree covers
  `org.gnome.Shell`, `org.gnome.Mutter.RemoteDesktop`, `org.kde.KWin`,
  `org.kde.plasmashell` or another entry of
  `lib/data/escape-bus-names.json`, or that lies below one, falls back to
  the next own ID or `org.flatnix.<pname>`, and `flatnix-run` refuses
  such a profile. The list is the one the host-escape grant filter uses,
  read by the builder and the launcher from the same file. This also
  covers a shell that starts after the app
  ([security-tradeoffs.md 4.4](docs/security-tradeoffs/04-identity-permissions-and-data.md#44-app-ids-that-only-the-package-chose)).
- The launch-time bus checks of such IDs read the session bus's own
  service directories (`session.conf`, its includes and
  `<standard_session_servicedirs/>`, in the bus's order; on NixOS also
  `services.dbus.packages`), and fail closed: a name below the ID that the
  bus can start from a service file the launcher cannot find or read, or a
  bus that does not complete the connection (authentication, `Hello`) or
  does not answer `ListNames` or `ListActivatableNames`, refuses the
  launch. With no session bus to connect to (no address, no socket, nothing
  listening) the launch goes on without a session bus.
- A Flathub-matched app, or one with an explicit `appId`, whose ID is also
  an installed Flatpak's prints one warning per launch, and with
  `flatnix-run --show-permissions`, `--file-access` and `flatnix info`,
  naming what the two share (`~/.var/app/<id>`,
  `$XDG_RUNTIME_DIR/app/<id>`, portal permissions and Flatpak override
  restrictions). Sharing stays the default
  ([security-tradeoffs.md 4.5](docs/security-tradeoffs/04-identity-permissions-and-data.md#45-sharing-varappid-with-a-real-flatpak-of-the-same-id)).
- The Flatpak-compatible second bind of `xdg-*/<sub>` grants at the app's
  own XDG directories follows the export rules: the override directory and
  Flatpak's user directory are masked or refused, there is no runtime
  directory, and no link out of the base directory. `extraBinds` keep the
  override directory masked too.
- RequestSession replies are used only for flatpak-session-helper's own
  `monitor` directory and `pkcs11-flatpak-<pid>` socket.
- Key files merge repeated groups as GKeyFile does. Rewritten desktop
  files are read back and must start the launcher in every `Exec`.
- The other launch points of a sandboxed package fail closed: KDE service
  menus, file-manager actions, contractor files and, newly covered,
  kglobalaccel components (`share/kglobalaccel`). Only actions whose `Exec`
  starts the app stay, rewritten through the launcher; other actions are
  removed and listed in `match.dropped`, and a file with no action left is
  not exported. Each format keeps only its display and match keys, so
  `X-KDE-ShowIfDBusCall`, `X-KDE-SubstituteUID`, `ShowIfTrue`, `ExecuteAs`
  and kglobalaccel's default shortcuts are dropped. Every launch file of
  the package is checked: links into other store paths, any case of the
  suffix (`upper.DESKTOP`), every `*.desktop` and `*.protocol` file below
  `share/kservices5` at any depth (KConfig decodes escapes there, so a file
  is not judged by its text), and files whose action starts the program of
  an app left unsandboxed (`enable = false`). A kglobalaccel
  component must be named after the app ID or one of its desktop IDs
  ([architecture.md §5.4.1](docs/architecture.md#541-export-sanitisation-flatpaks-export-rules)).
- Links out of the store in a sandboxed package's `bin/`, `sbin/`, `etc/`,
  `lib/` and `share/` are removed from the wrapper, at any depth and
  resolved as the kernel resolves them: host programs would read whatever
  is there after the build, for example a service-menu or autostart
  directory linked to `$XDG_RUNTIME_DIR/app/<appId>`
  ([security-tradeoffs.md §9](docs/security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs)).
- Vulkan layer and driver manifests (`share/vulkan/{implicit_layer.d,explicit_layer.d,icd.d}`,
  `etc/xdg/vulkan`), OpenXR API layers (`share/openxr/1/api_layers`,
  `etc/xdg/openxr`), KWin scripts and effects (`share/kwin`,
  `share/kwin-wayland`, `share/kwin-x11`), Plasma packages
  (`share/plasma`), Nemo actions, search helpers and extensions
  (`share/nemo`, `share/nemo-python`, `lib/nemo`) and Cinnamon applets,
  desklets and extensions (`share/cinnamon`) of a sandboxed package are
  not exported, also when they are linked from a joined plugin package:
  host programs load them from every profile
  ([security-tradeoffs.md §9](docs/security-tradeoffs/09-smaller-trade-offs.md#9-smaller-trade-offs)).
- User units follow systemd's own line rules and a directive allowlist.
  Drop-ins are allowed only for the group's own units (no prefix or
  type-wide drop-ins, no in-package links naming another unit's drop-in
  directory). Socket units listen only on ports and abstract sockets,
  because a socket path would replace a host file or another program's
  socket.
- Outputs the wrapper does not build (`doc`, `info`, `dev`, `debug` and
  others) are inert mirrors: documentation, headers, build metadata and
  debug symbols only.
- CLI sandboxes: a path of `projectReadOnly` or `protectHostExecuted` that
  cannot be checked (`EACCES`) refuses the launch instead of counting as
  missing.
- CLI sandboxes: `protectHostExecuted` also covers the repositories
  directly below the project root (up to 32), so a tool started in a
  directory of checkouts cannot change their git configuration and hooks.
  Above that, none is covered and the launcher names every one of them,
  whatever the root has. `.git/commondir` is on the default list. When the
  sandbox exits, the launcher prints one line for each protected path that
  was missing at launch and appeared while the tool ran, or that it can no
  longer check, and for each new `.git` or `.envrc` directly below the
  root. A project root that cannot be listed refuses the launch and is
  named at exit. Names in these lines and in the refusals have their
  control characters escaped. Each
  covered directory is a mount point, so `git mv` between two of them
  fails with `EXDEV`
  ([security-tradeoffs.md 8.1](docs/security-tradeoffs/08-cli-sandboxes.md#81-the-project-is-writable-protecthostexecuted)).
- Font, font-cache and icon directories are bound by file descriptor,
  never through a link out of the store.
- More host-escape grants are not taken from Flathub: desktop-shell and
  compositor services, D-Bus activation, extension, Flatpak, `~/.ssh`,
  `~/.gnupg`, `~/.gitconfig` and further start-up locations. Whole
  `xdg-config` and `xdg-data` grants are reported as broad.
- A package's own attributes no longer leave it unwrapped by themselves.
  `flatnixWrapped` counts only for a wrapper that the same settings made
  (same derivation and store path), or one of the module's CLI sandboxes;
  any other element is wrapped, and both modules warn about it. A package
  that names itself or a cycle as its `unwrapped` is wrapped instead of
  stopping evaluation. Home Manager's `home-manager-path` and the
  `system-path` in `services.dbus.packages` are recognised by store path,
  and the library without the module takes only the exact name
  `home-manager-path`. The report and the warnings show such a package
  under its own name.
- The builder still passes through a package with the shape of a flatnix
  wrapper (its marker, and launch files that start a program named
  `flatnix-run`), and it cannot tell a wrapper made elsewhere from a
  package that ships such files. Every such package is now named in the
  manifest and the report (`foreignWrappers`, a `CHECK`) and in the build
  log, and `extraPackagesToWrap` wraps it, also inside another package.
- `passthru.flatnixSkip` is still honoured, but both modules warn about
  every package that sets it in a list their hooks wrap (with NixOS also
  `services.dbus.packages` and `systemd.packages`), unless `exclude`
  lists it or it is one of flatnix's own, and the report marks its row
  `CHECK`. `extraPackagesToWrap` now overrides it. The report's
  `Unsandboxed: desktop components` header starts with `CHECK`
  ([security-tradeoffs.md §5.6](docs/security-tradeoffs/05-what-stays-unsandboxed.md#56-package-attributes-that-skip-wrapping)).
- Spawn access is visible: the report marks every app with
  `apps.<name>.spawn = "all"` (`CHECK: Spawn access all`: it can relaunch
  itself with a `/usr` and `/app` of its choosing), and every app with
  Spawn access and `allowUserNamespaces` (`CHECK: Spawn with
  allowUserNamespaces`: requests that join its pid namespace, such as
  pressure-vessel's `SHARE_PIDS`, are refused at run time). The report's
  `Spawn:` line names a default access other than `none`, and
  `report.json` has `spawn.defaultAccess`. `spawn.defaultAccess = "all"`
  gives an evaluation warning on NixOS and in Home Manager
  ([security-tradeoffs.md §3.3](docs/security-tradeoffs/03-portals-and-process-creation.md#33-spawn-access-none-by-default-all-for-relaunches-steam)).
- Under `x11 = "wayland-preferred"`, the launcher warns when an app gets X11
  through `fallback-x11` although a Wayland compositor is running, because
  the launch environment does not set `WAYLAND_DISPLAY` (or names a socket
  that does not exist). Only `wayland-N` sockets in the runtime directory
  that accept a connection count, so a stale socket file does not. The
  message names the live sockets and how to import the variable into the
  systemd or D-Bus activation environment. Under `x11 = "flatpak"` or with
  `XDG_SESSION_TYPE=x11` it goes to the `FLATNIX_DEBUG=1` log only, and
  the `x11:` debug line gains `live-wayland=`. Grants are unchanged
  ([security-tradeoffs.md 2.1](docs/security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence);
  `run::fallback_x11` unit tests, `vm-x11-policy`).
- An app with `allowUserNamespaces` that falls back to the raw Wayland
  socket under `wayland.securityContext = "auto"`, because the compositor
  has no `wp_security_context_v1`, now starts with a warning: with
  `chroot` it can hide or forge its app ID towards compositors that
  identify clients by `/.flatpak-info`. The app still starts. `"require"`
  (refuse to start) and `"off"` (an explicit choice) print nothing, and so
  does a Spawn sub-sandbox, which has no user namespaces of its own. The
  documentation now says that `"auto"` protects only where the compositor
  supports the protocol and that `"require"`, which guarantees it, applies
  to every app
  ([security-tradeoffs.md 1.1](docs/security-tradeoffs/01-kernel-surface.md#11-appsnameallowusernamespaces),
  2.3; a launcher unit test and `vm-wayland` on headless cage).
- The file descriptor in `WAYLAND_SOCKET` is closed on exec on every path
  where the launcher does not pass it to the app, because `bwrap` hands
  every inherited file descriptor to the app and that connection has no
  security context.
- Some desktop shells serve several well-known names on one session-bus
  connection, and xdg-dbus-proxy applies talk rights per connection.
  Session-bus grants of these names are now narrowed to `see` plus call
  and signal rules on the named service's own object paths, whoever wrote
  the grant. This covers names of gnome-shell with mutter, kwin_wayland,
  plasmashell and cinnamon with muffin, for example
  `org.gnome.Mutter.IdleMonitor`, `org.freedesktop.ScreenSaver`,
  `org.freedesktop.Notifications`, `com.canonical.Unity` and
  `org.cinnamon.ScreenSaver`. An app ID whose implicit `--own=<appId>.*`
  covers one of these names is refused at launch. `org.Cinnamon` and
  `org.cinnamon.Muffin.RemoteDesktop` join the bus names that are not
  taken from Flathub.
- The X11 policy documentation
  ([security-tradeoffs.md 2.1](docs/security-tradeoffs/02-display.md#21-x11-policy-wayland-preferred-x11-only-on-positive-evidence),
  the configuration guide, the `x11` option description) says that
  withholding X11 from an app with the network depends on Landlock, that
  without it the launcher only warns, and that apps which keep X11 and
  have the network get only the signal scope. The recommended
  configuration adds `landlock = "require"` with its kernel requirement.
- The Wayland security context documentation
  ([security-tradeoffs.md 2.3](docs/security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket),
  the app and configuration guides, the option description) names the
  compositors with and without `wp_security_context_v1`, says what the raw
  socket exposes on each kind, shows how to check a session
  (`wayland-info`, `FLATNIX_DEBUG=1`), and recommends `"require"` when
  every session you use supports the protocol. It explains why
  `"require"` is not the default, and that `--socket=inherit-wayland-socket`
  passes a raw compositor connection even where the context exists. Unit
  tests pin that inherited connection (kept open across exec only with
  the grant) and `"require"` without a Wayland socket.
- The report marks every app that shares the network and has
  `landlock = "off"` (`CHECK: landlock = off with the network`), not only
  apps whose X11 the policy withheld, also for a conditional
  `--share-if=network:<condition>` whose condition can hold at a launch.
  The manifest's `x11` object gains `network`.
- CLI sandboxes with `network` warn at each launch when no abstract-socket
  scope applies (no Landlock, or a setuid `bwrap`) and `DISPLAY` is local:
  the X server's abstract socket is then reachable although a CLI entry
  has no X11 grant. Not when the entry's `landlock` (its own, or the
  global one when that is `null`) is `"off"`; the report marks that with
  `CHECK: landlock = off with the network`
  ([security-tradeoffs.md 1.2](docs/security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
- The CLI report marks grants with the GUI report's generic classifiers:
  host-escape and runtime-directory grants in `permissions` or binds,
  read-write binds into a home directory and writable home grants, user
  namespaces together with a socket of a service that identifies its
  clients by `/.flatpak-info`, and the SSH agent socket, each with a
  `CHECK`
  ([security-tradeoffs.md 8.3](docs/security-tradeoffs/08-cli-sandboxes.md#83-other-cli-grants)).
  The ssh-agent and `landlock = off with the network` `CHECK`s follow the
  grants the profile gets, so `--socket=ssh-auth` and `--share=network`
  in `permissions` are marked like `allowSshAgent` and `network`.
  Writable home grants in `permissions` count in their absolute spellings
  too (`/home/<user>/…`, `/root/…`, `/home`). The section is now built by
  `flatnix-mkprofile cli-report`: `system.build.flatnixCliReport` is still
  a text file, now the `txt` output of that derivation. It has no `.text`
  attribute any more; its content is known only once it is built.
- `cli.<name>.binds` refuses a `src` that is the runtime directory, in it
  or above it (`/run`, `/run/user`, in any spelling) and `/nix`, at
  evaluation, in the builder and in the launcher: such a bind showed
  every host socket in the runtime directory, flatnix's own state, or
  the Nix daemon's socket. It also refuses a `src` at, under or above a
  path that `extraBinds` refuses (`/run/dbus`, `/run/systemd`,
  `/run/flatpak`, `/proc`, `/nix/var`, `/tmp/.X11-unix`, so also `/tmp`),
  and `/`, `~/` and `~/.var`; such a bind of `/tmp/.X11-unix` gave the raw
  X11 sockets. The launcher checks a missing source before `create`
  makes it.
- NixOS: evaluation warns when the configured kernel is 6.12 or later and
  the last `lsm=` in `boot.kernelParams`, the one the kernel keeps, leaves
  out `landlock`, as long as some app or CLI sandbox (Home Manager users'
  included) uses Landlock and the system boots a kernel of its own (not a
  container, not `boot.kernel.enable = false`). Without any `lsm=` the
  kernel's built-in list decides and nothing is said. A configured kernel older than 6.12 gets no
  warning but a first report line,
  `CHECK: configured kernel <version> is older than 6.12`, and `host` in
  `report.json`; wrappers do not depend on it. Nothing switches to
  `landlock = "require"` on its own. Standalone Home Manager cannot see the
  kernel; the launcher's warning at each launch covers it on 6.12 or later
  ([security-tradeoffs.md 1.2](docs/security-tradeoffs/01-kernel-surface.md#12-landlock-ipc-scoping-is-best-effort)).
- New warnings: Home Manager inside NixOS without the NixOS module
  (Chromium fallback), and CLI sandboxes with `allowNixDaemon` when
  `nix.settings.sandbox` is not `true`. The limits of CLI wrappers in
  per-user profiles and of daemon builds on the host's loopback are
  documented.
- Wayland without `wp_security_context_v1`: with
  `wayland.securityContext = "auto"` the launcher still falls back to the
  raw compositor socket, as Flatpak does, but now warns once per launch
  when that socket offers privileged globals (screen capture, clipboard
  access without focus, virtual input, layer shell, window and output
  control) and names them. Compositors that offer none of them (GNOME,
  Weston) and `"off"` print nothing; `"require"` still refuses to start.
  The list holds protocol names only
  ([security-tradeoffs.md 2.3](docs/security-tradeoffs/02-display.md#23-wayland-security-context-falls-back-to-the-raw-socket)).
  Checks: unit tests in `run/wayland.rs` and `vm-wayland`, which runs a
  headless cage next to sway.
- Apps with Spawn access `none` (the default) cannot reach Spawn at all:
  the session-bus proxy answers `org.freedesktop.portal.Flatpak.Spawn` and
  `SpawnSignal` with `AccessDenied`, so neither flatpak-portal's Spawn
  handler nor `flatnix-spawn` sees their requests. The portal's `version`
  and `supports` properties and `CreateUpdateMonitor` stay reachable. A
  session-bus `talk` or `own` grant that covers the Flatpak portal's name
  is lowered to `see` for these apps, and an app ID that covers it is
  refused. Such an app now reports a D-Bus `AccessDenied` error instead of
  exit status 125 from `flatnix-spawn`; the fix is still
  `apps.<name>.spawn`. A grant or app ID that covers both the desktop
  portal and the Flatpak portal gets a warning or error that names both
  `dynamicLauncher` and `spawn`.
- TCP X displays: at start the launcher reads the host's TCP tables and
  warns when something listens on an X11 port (6000 to 6063) and the app
  shares the network but is not granted X11, under every `x11` mode. It
  says "an X server" only when the display also has a local socket or
  `$DISPLAY` names it over TCP, and "a service … if it is an X server"
  otherwise. It never refuses to start. A cli sandbox warns once per login
  session for the same listeners
  ([security-tradeoffs.md 2.2](docs/security-tradeoffs/02-display.md#22-x11-over-tcp)).
- `warnHostX11Exposure` (NixOS, on by default): one evaluation warning when
  sshd forwards X11 (`services.openssh.settings.X11Forwarding = true`) or
  `services.xserver.displayManager.xserverArgs` contain `-listen tcp` that
  no later `-nolisten tcp` turns off, also on hosts with only cli sandboxes.
  Sandboxed apps with the network reach such a display under every `x11`
  mode. NixOS puts its own `-nolisten tcp` after the user's arguments
  unless `services.xserver.enableTCP = true`, so `enableTCP` alone,
  `-listen tcp` alone and `ssh -X` as a client open no listener and do not
  warn. Home Manager cannot see these host options
  ([security-tradeoffs.md 2.2](docs/security-tradeoffs/02-display.md#22-x11-over-tcp)).
- Raw store-path launches: the evaluation warning now covers every enabled
  user unit's `Exec*` keys, `preStart`, `postStart`, `environment` (with
  the `PATH` of `path`) and `serviceConfig.Environment`, every
  `environment.etc` file, the session variables and the X session
  commands on NixOS, and every user unit `Service.Exec*` key,
  `Service.Environment`, `home.file` entry (`xdg.configFile`, the text of a
  `writeTextFile` source, `xdg.autostart.entries`) and
  `home.sessionVariables` in Home Manager. Outside unit `ExecStart`s and
  autostart entries only a path to a program (`bin`, `sbin`, `libexec`)
  counts. A second warning names graphical apps from the curated alias
  table that are started by store path and installed nowhere. Home Manager
  inside NixOS counts the system packages and the user's
  `users.users.<name>.packages` as installed
  ([security-tradeoffs.md 5.5](docs/security-tradeoffs/05-what-stays-unsandboxed.md#55-imperative-installs-and-raw-store-paths-bypass-flatnix)).
- Unsandboxed copies of cli tools: the NixOS module warns when
  `users.users.<name>.packages` or a Home Manager user's `home.packages`
  holds a copy of a cli entry's package, which comes first on `PATH`, and,
  with `useUserPackages`, when `users.users.<name>.packages` holds a copy
  of a Home Manager cli entry's package
  ([security-tradeoffs.md 8.4](docs/security-tradeoffs/08-cli-sandboxes.md#84-an-unsandboxed-copy-earlier-on-path)).
- `flatnix check`: a read-only command that lists, for the current user,
  the programs earlier on `PATH` and the desktop entries and session D-Bus
  services earlier in `XDG_DATA_HOME` and `XDG_DATA_DIRS` that share a name
  with a sandboxed app or cli tool but do not start through `flatnix-run`,
  such as an imperative install in `~/.nix-profile`. D-Bus services are
  matched by their `Name=` key. It exits with 1 when it finds one.
- Compositor IPC sockets are host-escape grants: a Flathub grant of
  Hyprland's (`xdg-run/hypr`), sway's (`xdg-run/sway-ipc.*`), niri's
  (`xdg-run/niri.*`) or i3's (`xdg-run/i3`) socket, read-only ones
  included, is dropped and
  reported with the other `escapeGrantsDropped`; `apps.<name>.permissions`
  can grant it again. Two Flathub apps grant Hyprland's. A grant you add
  gets `CHECK: compositor IPC socket: runs programs outside any sandbox`.
  An absolute `/var/run/user/<uid>/systemd` grant is now dropped as
  `xdg-run/systemd` is
  ([security-tradeoffs.md 4.3](docs/security-tradeoffs/04-identity-permissions-and-data.md#43-host-escape-grants-are-not-taken-from-flathub)).
- `host` and `host-root`, in any mode and from any layer, are marked
  `CHECK: not meaningfully sandboxed` in the report instead of the broad
  grant `NOTE`: they reach the raw session bus and the compositor,
  PipeWire and PulseAudio sockets under `/run/host/root`, read-only too.
  The manifest and `report.json` list them as `hostGrants`. A writable
  `home`, `xdg-config` or `xdg-data` gets `NOTE: write access to your
  home` ([security-tradeoffs.md 6.2](docs/security-tradeoffs/06-host-exposure.md#62-filesystemshost-and-host-root)).
- Grants you add: `host` and `host-root` in any mode count as
  runtime-directory grants, and absolute paths under `/home` and `/root`
  (`--filesystem=/home/alice/.local/bin`, an `rw` `extraBinds` source) as
  home grants, so the report marks them `CHECK`. A `host` grant you add
  gets the one `not meaningfully sandboxed` line, not the home and
  runtime-directory lines as well
  ([security-tradeoffs.md 6.3](docs/security-tradeoffs/06-host-exposure.md#63-grants-you-add-writable-home-and-runtime-directory-grants)).
- `extraBinds` refuses the sources `/`, `/run` and `/run/user` (any
  spelling): they hold the runtime directory's `.flatpak` and
  `.dbus-proxy` directories, which `--filesystem=host` masks and a bind
  does not. The documentation already listed `/` as refused
  ([configuration.md, Extra binds](docs/configuration.md#extra-binds)).
- `fhs.enable = false` gives an evaluation warning on NixOS and in Home
  Manager that names every FHS (`buildFHSEnv`) package in
  `environment.systemPackages`, `users.users.*.packages` or
  `home.packages` that it leaves unsandboxed, Steam included. Packages in `exclude` or with `flatnixSkip`
  are not named. The documentation recommends a per-package `exclude`
  instead ([security-tradeoffs.md 7.1](docs/security-tradeoffs/07-fhs-mode-and-steam.md#71-fhs-packages-their-own-sandbox-options-are-not-applied);
  check: `eval-fhs-disabled`).
- The FHS and Steam trade-offs are complete. 7.1 says which package
  settings FHS mode does not read (`unshare*`, `privateTmp`,
  `dieWithParent`, `chdirToPwd`), which nixpkgs packages are multi-arch
  (examples),
  why no socket-family filter holds while the 32-bit ABI is allowed, and
  that a wrongly removed `multiarch` shows as `SIGSYS`. 7.2 lists Steam's
  full Flathub grant set (`devel`, `multiarch`, `bluetooth`,
  `per-app-dev-shm`, `shared=ipc`, the filesystem and bus grants), the
  loss of Landlock's abstract-socket scope with `x11 = "flatpak"` and the
  network, and that `steam-run` stays unsandboxed. The library advice
  changed: a library the sandboxed Steam can write must not be used by an
  unsandboxed Steam, because the sandboxed Steam installs games, Proton
  and the Steam Linux Runtime into it, and that includes libraries on
  `/mnt` and `/media`. A library under your home that only the sandboxed
  Steam uses is granted by its folder, such as
  `~/.local/share/Steam/steamapps`, never the whole `~/.local/share/Steam`,
  which also holds the host's Steam client
  ([security-tradeoffs.md 7.2](docs/security-tradeoffs/07-fhs-mode-and-steam.md#72-steam)).
